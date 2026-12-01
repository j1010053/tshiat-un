//! chumsky parser(I6):行導向——lexer 已依行分組,每行以小型 parser 解析為
//! [`Line`],再以分組後處理把語句掛回所屬規則。錯誤以行號回報。
//!
//! 規則頭與語句同行合法(`dock-tone: dock …`);`stage:` 為保留語句頭,
//! 不會被誤認為規則名(P3/I14)。

use chumsky::prelude::*;

use crate::ast::*;
use crate::lexer::Tok;

/// 一行解析結果。
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Decl(Decl),
    RuleHeader {
        name: String,
        filter: Option<Selector>,
        propagate: bool,
        inline: Option<Stmt>,
    },
    ScanHeader(ScanHead),
    DeromanizeHeader,
    RomanizeHeader,
    SpelloutHeader,
    SpelloutEntry(SpelloutEntry),
    BlockBoundary {
        kind: BlockBoundary,
        propagate: bool,
        inline: Option<Stmt>,
        /// `Else: {` — an inline `{` opens a group for the following element.
        open_group: bool,
    },
    Stmt(Stmt),
    /// `{` / `}` on their own line: brace grouping for nested Then:/Else: blocks.
    GroupOpen,
    GroupClose,
}

/// A brace-block builder frame (grouped `Then:`/`Else:` via `{ }`, one frame per
/// brace depth). `leaf` accumulates the current Simultaneous element; `pending`
/// holds a just-closed group awaiting a boundary or finalize; `elements` are the
/// completed blockElements; `kind` fixes the whole level to Sequential or
/// FirstMatching (mixing is rejected, exactly like Lexurgy without grouping).
struct BlockFrame {
    elements: Vec<RuleBlock<Stmt>>,
    kind: Option<BlockBoundary>,
    leaf: Vec<Stmt>,
    pending: Option<RuleBlock<Stmt>>,
    propagate_next: bool,
}

impl BlockFrame {
    fn new(inline: Option<Stmt>) -> Self {
        BlockFrame {
            elements: Vec::new(),
            kind: None,
            leaf: inline.into_iter().collect(),
            pending: None,
            propagate_next: false,
        }
    }

    fn flush_element(&mut self) {
        let el = if let Some(group) = self.pending.take() {
            group
        } else if !self.leaf.is_empty() {
            RuleBlock::Simultaneous(std::mem::take(&mut self.leaf))
        } else {
            return;
        };
        let el = if std::mem::take(&mut self.propagate_next) {
            RuleBlock::Propagate(Box::new(el))
        } else {
            el
        };
        self.elements.push(el);
    }

    fn push_stmt(&mut self, statement: Stmt) -> Result<(), &'static str> {
        if self.pending.is_some() {
            return Err("statement cannot follow a `}` group without a Then:/Else: boundary");
        }
        self.leaf.push(statement);
        Ok(())
    }

    fn boundary(
        &mut self,
        kind: BlockBoundary,
        propagate: bool,
        inline: Option<Stmt>,
    ) -> Result<(), &'static str> {
        self.flush_element();
        if self.elements.is_empty() {
            return Err("Then:/Else: must follow a non-empty block");
        }
        match self.kind {
            None => self.kind = Some(kind),
            Some(existing) if existing == kind => {}
            Some(_) => return Err("cannot mix Then: and Else: at one ungrouped block level"),
        }
        self.propagate_next = propagate;
        if let Some(statement) = inline {
            self.leaf.push(statement);
        }
        Ok(())
    }

    fn can_open_group(&self) -> Result<(), &'static str> {
        if !self.leaf.is_empty() || self.pending.is_some() {
            Err("`{` group must start a fresh block element (after `{`, a boundary, or nothing)")
        } else {
            Ok(())
        }
    }

    fn finalize(mut self) -> Result<RuleBlock<Stmt>, &'static str> {
        self.flush_element();
        if self.elements.is_empty() {
            return Err("empty block");
        }
        Ok(match self.kind {
            None => self
                .elements
                .into_iter()
                .next()
                .expect("one element checked"),
            Some(BlockBoundary::Then) => RuleBlock::Sequential(self.elements),
            Some(BlockBoundary::Else) => RuleBlock::FirstMatching(self.elements),
        })
    }
}

/// Finalize the current rule's brace-block stack into its body. `stack` must be
/// a single frame (all `{` closed); a deeper stack means an unclosed `{`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Deromanizer,
    Main,
    Romanizer,
}

/// Top-level statement kinds that must appear in a fixed order: declarations,
/// then the deromanizer, then the change rules, then the final romanizer.
///
/// The order is not a style rule — each block's pipeline position is fixed, so
/// a block written out of order would run somewhere other than where it reads.
/// Rejecting is the only honest answer; silently re-filing it would change the
/// derivation. Mirrors Lexurgy's `validateOrder` (`sc/Parser.kt`), which ranks
/// the same kinds and refuses any statement that moves backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Decl,
    Deromanizer,
    Rule,
    Romanizer,
}

impl Rank {
    fn label(self) -> &'static str {
        match self {
            Self::Decl => "declarations",
            Self::Deromanizer => "the deromanizer",
            Self::Rule => "change rules",
            Self::Romanizer => "the final romanizer",
        }
    }
}

/// Move to `next`, or report the statement that would move the file backwards.
fn advance(rank: &mut Rank, next: Rank, lineno: usize) -> Result<(), ParseError> {
    if next < *rank {
        return Err(ParseError {
            line: lineno,
            msg: format!("{} must come before {}", next.label(), rank.label()),
        });
    }
    *rank = next;
    Ok(())
}

/// Refuse a second `Deromanizer:`/`Romanizer:` block.
///
/// Both name a single fixed pipeline position, so two of them are not two
/// stages — they are two claims on one slot, and nothing in the source says
/// which wins. Lexurgy resolves this the same way, with `singleOrNullOrThrow`
/// raising a duplicate-name error (`sc/Parser.kt`).
fn only_one(existing: &[RuleAst], block: &str, lineno: usize) -> Result<(), ParseError> {
    if existing.is_empty() {
        return Ok(());
    }
    Err(ParseError {
        line: lineno,
        msg: format!(
            "duplicate `{block}:` block; a file has at most one \
             (put every {block} rule in the first block)"
        ),
    })
}

fn section_rules(file: &mut FileAst, section: Section) -> &mut Vec<RuleAst> {
    match section {
        Section::Deromanizer => &mut file.deromanizer,
        Section::Main => &mut file.rules,
        Section::Romanizer => &mut file.romanizer,
    }
}

fn finalize_block(
    file: &mut FileAst,
    stack: &mut Vec<BlockFrame>,
    section: Section,
    lineno: usize,
) -> Result<(), ParseError> {
    if stack.is_empty() {
        return Ok(());
    }
    if stack.len() != 1 {
        return Err(ParseError {
            line: lineno,
            msg: "unclosed `{` group".into(),
        });
    }
    let block = stack
        .pop()
        .expect("len == 1")
        .finalize()
        .map_err(|msg| ParseError {
            line: lineno,
            msg: msg.into(),
        })?;
    if let Some(rule) = section_rules(file, section).last_mut() {
        rule.body = block;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockBoundary {
    Then,
    Else,
}

/// Spell-out 區塊內的一行。
#[derive(Debug, Clone, PartialEq)]
enum SpelloutEntry {
    Order(Vec<String>),
    Empty(String, String),
    Floating(String, String),
    Contour(String, Vec<String>, String),
}

/// 解析錯誤:行號(1 起算)+ 訊息。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("parse error at line {line}: {msg}")]
pub struct ParseError {
    pub line: usize,
    pub msg: String,
}

// ── 小工具 ──

fn ident() -> impl Parser<Tok, String, Error = Simple<Tok>> + Clone {
    select! { Tok::Ident(s) => s }
}

fn kw(s: &'static str) -> impl Parser<Tok, (), Error = Simple<Tok>> + Clone {
    select! { Tok::Ident(x) if x == s => () }
}

/// 特徵原子名:`+voice` / `-voice` / `labial`(號誌併入值名字串,lowering 拆解)。
fn atom() -> impl Parser<Tok, String, Error = Simple<Tok>> + Clone {
    just(Tok::Plus)
        .to("+")
        .or(just(Tok::Minus).to("-"))
        .or_not()
        .then(ident())
        .map(|(sign, name)| format!("{}{}", sign.unwrap_or(""), name))
}

/// 矩陣原子另容許 Lexurgy 式否定值 `!glot`。
fn matrix_atom() -> impl Parser<Tok, String, Error = Simple<Tok>> + Clone {
    just(Tok::Bang).or_not().then(atom()).map(|(neg, atom)| {
        if neg.is_some() {
            format!("!{atom}")
        } else {
            atom
        }
    })
}

/// `[atom atom …]`
fn matrix() -> impl Parser<Tok, Vec<String>, Error = Simple<Tok>> + Clone {
    matrix_atom()
        .repeated()
        .delimited_by(just(Tok::LBrack), just(Tok::RBrack))
}

fn int() -> impl Parser<Tok, u32, Error = Simple<Tok>> + Clone {
    select! { Tok::Int(n) => n }
}

/// `%1`、`%1<tone, nasal>`。
fn capture_ref() -> impl Parser<Tok, Element, Error = Simple<Tok>> + Clone {
    just(Tok::Percent)
        .ignore_then(int())
        .then(
            just(Tok::TierOpen)
                .ignore_then(ident().separated_by(just(Tok::Comma)).at_least(1))
                .then_ignore(just(Tok::Gt))
                .or_not(),
        )
        .map(|(id, tiers)| Element::CaptureRef {
            id,
            tiers: tiers.unwrap_or_default(),
        })
}

/// 緊貼 term 的 `%1`(capture 定義)。
fn capture_mark() -> impl Parser<Tok, u32, Error = Simple<Tok>> + Clone {
    just(Tok::CaptureMark).ignore_then(int())
}

fn element() -> impl Parser<Tok, Element, Error = Simple<Tok>> + Clone {
    choice((
        capture_ref(),
        matrix().map(Element::Matrix),
        just(Tok::DoubleHash).to(Element::InterWordBoundary),
        just(Tok::Hash).to(Element::Boundary),
        just(Tok::Plus).to(Element::StemBoundary),
        just(Tok::DoublePipe).to(Element::PhraseBoundary),
        just(Tok::Dot).to(Element::SylBoundary),
        just(Tok::Star).to(Element::Star),
        just(Tok::At).ignore_then(ident()).map(Element::ClassRef),
        ident()
            .delimited_by(just(Tok::Lt), just(Tok::Gt))
            .map(Element::LevelRef),
        ident().map(|s| match s.as_str() {
            "Ø" => Element::Empty,
            "floating" => Element::Floating,
            _ => Element::Named(s),
        }),
    ))
}

fn selector() -> impl Parser<Tok, Selector, Error = Simple<Tok>> + Clone {
    element()
        .separated_by(just(Tok::Amp))
        .at_least(1)
        .map(Selector)
}

fn repeat() -> impl Parser<Tok, Repeat, Error = Simple<Tok>> + Clone {
    choice((
        just(Tok::RepeatQuestion).to(Repeat::OPTIONAL),
        just(Tok::RepeatPlus).to(Repeat::ONE_OR_MORE),
        just(Tok::RepeatStar).to(Repeat::ZERO_OR_MORE),
    ))
}

fn pattern() -> impl Parser<Tok, Pattern, Error = Simple<Tok>> + Clone {
    pattern_with(selector())
}

fn pattern_with(
    term: impl Parser<Tok, Selector, Error = Simple<Tok>> + Clone + 'static,
) -> impl Parser<Tok, Pattern, Error = Simple<Tok>> + Clone {
    let term = term
        .then(repeat().or_not())
        .then(capture_mark().or_not())
        .map(|((selector, repeat), capture)| PatternTerm {
            selector,
            repeat: repeat.unwrap_or(Repeat::ONE),
            captures: capture
                .map(|id| {
                    vec![CaptureClose {
                        id,
                        terms: 1,
                        grouped: false,
                    }]
                })
                .unwrap_or_default(),
        });
    // `(…)%1`:括號只用來界定 capture 範圍，必須緊接 capture 編號。
    let group = term
        .clone()
        .repeated()
        .at_least(1)
        .delimited_by(just(Tok::LParen), just(Tok::RParen))
        .then(capture_mark())
        .map(|(mut terms, id)| {
            let count = terms.len();
            if let Some(last) = terms.last_mut() {
                last.captures.push(CaptureClose {
                    id,
                    terms: count,
                    grouped: true,
                });
            }
            terms
        });
    group
        .or(term.map(|term| vec![term]))
        .repeated()
        .at_least(1)
        .map(|items| Pattern(items.into_iter().flatten().collect()))
        .boxed()
}

fn pattern_alternatives() -> impl Parser<Tok, PatternAlternatives, Error = Simple<Tok>> + Clone {
    // `{p, t}%1`:capture 涵蓋每個 alternative 的全部 term。
    pattern()
        .separated_by(just(Tok::Comma))
        .at_least(1)
        .delimited_by(just(Tok::LBrace), just(Tok::RBrace))
        .then(capture_mark().or_not())
        .map(|(mut alternatives, capture)| {
            if let Some(id) = capture {
                for pattern in &mut alternatives {
                    let terms = pattern.0.len();
                    if let Some(last) = pattern.0.last_mut() {
                        last.captures.push(CaptureClose {
                            id,
                            terms,
                            grouped: true,
                        });
                    }
                }
            }
            alternatives
        })
        .or(pattern().map(|p| vec![p]))
        .map(PatternAlternatives)
}

fn env_branch() -> impl Parser<Tok, EnvBranch, Error = Simple<Tok>> + Clone {
    pattern()
        .or_not()
        .then_ignore(just(Tok::Underscore))
        .then(pattern().or_not())
        .map(|(pre, post)| EnvBranch { pre, post })
}

fn tier_env_branch() -> impl Parser<Tok, TierEnvBranch, Error = Simple<Tok>> + Clone {
    let qualifier = ident().delimited_by(just(Tok::Lt), just(Tok::Gt));
    let qualified = qualifier
        .clone()
        .then(atom())
        .map(|(tier, value)| Selector(vec![Element::TierValue { tier, value }]));
    let side = pattern_with(qualified.or(selector())).or_not();
    let linked = just(Tok::Tilde).ignore_then(qualifier.or_not().then(atom()));
    side.clone()
        .then_ignore(just(Tok::Underscore))
        .then(linked.or_not())
        .then(side)
        .map(|((pre, linked), post)| TierEnvBranch {
            sides: EnvBranch { pre, post },
            linked,
        })
}

/// `/ positive [// negative]`；positive/negative 均可為環境 alternatives。
fn rule_env() -> impl Parser<Tok, RuleEnv, Error = Simple<Tok>> + Clone {
    rule_env_with(env_branch())
}

fn rule_env_with<B: Clone>(
    branch: impl Parser<Tok, B, Error = Simple<Tok>> + Clone,
) -> impl Parser<Tok, RuleEnv<B>, Error = Simple<Tok>> + Clone {
    let branches = branch
        .clone()
        .separated_by(just(Tok::Comma))
        .at_least(1)
        .delimited_by(just(Tok::LBrace), just(Tok::RBrace))
        .or(branch.map(|e| vec![e]));
    let positive = just(Tok::Slash)
        .ignore_then(branches.clone())
        .then(
            just(Tok::DoubleSlash)
                .ignore_then(branches.clone())
                .or_not(),
        )
        .map(|(positive, negative)| RuleEnv {
            positive,
            negative: negative.unwrap_or_default(),
        });
    let exclusion_only = just(Tok::DoubleSlash)
        .ignore_then(branches)
        .map(|negative| RuleEnv {
            positive: Vec::new(),
            negative,
        });
    positive.or(exclusion_only)
}

// ── 語句 ──

fn stmt() -> impl Parser<Tok, Stmt, Error = Simple<Tok>> + Clone {
    let insert = kw("insert")
        .ignore_then(atom())
        .then_ignore(kw("floating"))
        .then(kw("near").ignore_then(ident()).or_not())
        .then(rule_env().or_not())
        .map(|((val, near), env)| Stmt::Insert { val, near, env });

    let dock = kw("dock")
        .ignore_then(selector())
        .then_ignore(kw("strategy"))
        .then(ident())
        .then(ident().or_not())
        .map(|((sel, strategy), tiebreak)| Stmt::Dock {
            sel,
            strategy,
            tiebreak,
        });

    let fill = kw("fill")
        .ignore_then(ident())
        .then_ignore(kw("Ø"))
        .then_ignore(just(Tok::Arrow))
        .then(atom())
        .then(kw("within").ignore_then(ident()).or_not())
        .map(|((tier, val), within)| Stmt::Fill { tier, val, within });

    let named_target = ident()
        .delimited_by(just(Tok::Lt), just(Tok::Gt))
        .or_not()
        .then(atom());
    let floating_first = kw("floating")
        .then_ignore(just(Tok::Amp))
        .ignore_then(named_target.clone())
        .map(|(tier, name)| TierEditTarget {
            tier,
            name,
            floating: true,
        });
    let edit_target = floating_first
        .or(named_target
            .then(just(Tok::Amp).ignore_then(kw("floating")).or_not())
            .map(|((tier, name), floating)| TierEditTarget {
                tier,
                name,
                floating: floating.is_some(),
            }))
        .boxed();
    // Require a complete verb statement so the names can still be segment symbols.
    let remove = kw("delete")
        .to(TierEdit::Delete)
        .or(kw("delink").to(TierEdit::Delink))
        .then(edit_target.clone());
    let replace = kw("replace")
        .ignore_then(edit_target)
        .then_ignore(just(Tok::Arrow))
        .then(atom())
        .map(|(target, value)| (TierEdit::Replace(value), target));
    let tier_edit = remove
        .or(replace)
        .then(rule_env_with(tier_env_branch()).or_not())
        .then_ignore(end())
        .map(|((edit, target), env)| Stmt::TierEdit { target, edit, env })
        .boxed();

    let merge = kw("merge")
        .then(kw("adjacent-equal"))
        .to(Stmt::MergeAdjacentEqual);

    // A complete statement, so `reparse` can still name a segment symbol.
    let reparse = kw("reparse")
        .ignore_then(ident())
        .then_ignore(end())
        .map(|level| Stmt::Reparse { level });

    let spread = kw("spread")
        .ignore_then(atom())
        .then(ident())
        .then(kw("blocked-by").ignore_then(selector()).or_not())
        .then(kw("within").ignore_then(ident()).or_not())
        .then(kw("through").or_not().map(|t| t.is_some()))
        .then(kw("on-conflict").ignore_then(atom()).or_not())
        .map(
            |(((((val, ward), blocked_by), within), through), on_conflict)| Stmt::Spread {
                val,
                ward,
                blocked_by,
                within,
                through,
                on_conflict,
            },
        );

    let shift = kw("shift")
        .ignore_then(select! { Tok::Int(n) => n })
        .then(ident())
        .then(ident())
        .map(|((n, unit), ward)| Stmt::Shift { n, unit, ward });

    let dominate = kw("dominate")
        .ignore_then(selector())
        .then_ignore(just(Tok::ThinArrow))
        .then(selector())
        .then(ident())
        .map(|((sel, target), ward)| Stmt::Dominate { sel, target, ward });

    let stage = kw("stage")
        .then(just(Tok::Colon))
        .ignore_then(ident())
        .map(Stmt::Stage);

    let ordinal = just(Tok::LBrack)
        .ignore_then(
            select! { Tok::Int(n) => OrdinalAst::Nth(n) }.or(kw("first").to(OrdinalAst::First)),
        )
        .then_ignore(just(Tok::RBrack));

    let scan_assoc = kw("associate")
        .ignore_then(atom())
        .then_ignore(just(Tok::ThinArrow))
        .then(selector())
        .then(ordinal.or_not())
        .map(|((val, target), ordinal)| Stmt::ScanAssociate {
            val,
            target,
            ordinal,
        });

    let rewrite = pattern_alternatives()
        .then_ignore(just(Tok::Arrow))
        .then(pattern_alternatives())
        .then(rule_env().or_not())
        .map(|((from, to), env)| Stmt::Rewrite { from, to, env });

    choice((
        stage, insert, dock, fill, tier_edit, merge, reparse, spread, shift, dominate, scan_assoc,
        rewrite,
    ))
}

// ── 宣告 ──

fn decl() -> impl Parser<Tok, Decl, Error = Simple<Tok>> + Clone {
    let feature_value = just(Tok::Star)
        .or_not()
        .then(atom())
        .map(|(default, value)| {
            if default.is_some() {
                format!("*{value}")
            } else {
                value
            }
        });

    let feature = kw("Feature")
        .ignore_then(ident())
        .then(
            feature_value
                .separated_by(just(Tok::Comma))
                .at_least(1)
                .delimited_by(just(Tok::LParen), just(Tok::RParen)),
        )
        .map(|(name, values)| Decl::Feature { name, values });

    let symbol = kw("Symbol")
        .ignore_then(ident())
        .then(matrix().or_not())
        .map(|(name, atoms)| Decl::Symbol {
            name,
            atoms: atoms.unwrap_or_default(),
        });

    let class = kw("Class")
        .ignore_then(ident())
        .then(
            ident()
                .separated_by(just(Tok::Comma))
                .at_least(1)
                .delimited_by(just(Tok::LBrace), just(Tok::RBrace)),
        )
        .map(|(name, members)| Decl::Class { name, members });

    let parse_term = just(Tok::At)
        .ignore_then(ident())
        .then(just(Tok::RepeatQuestion).or_not().map(|q| q.is_some()))
        .map(|(class, optional)| ParseTerm { class, optional });
    let parse_alt = parse_term
        .separated_by(just(Tok::Colon).then(just(Tok::Colon)))
        .at_least(1);
    let parse_decl = kw("Parse")
        .ignore_then(ident())
        .then_ignore(just(Tok::Colon))
        .then(parse_alt.separated_by(just(Tok::Pipe)).at_least(1))
        .map(|(level, alts)| Decl::Parse { level, alts });

    let prosody = kw("Prosody")
        .ignore_then(ident().separated_by(just(Tok::Lt)).at_least(1))
        .map(|chain| Decl::Prosody { chain });

    let melody = kw("Melody")
        .ignore_then(ident())
        .then(
            atom()
                .separated_by(just(Tok::Comma))
                .at_least(1)
                .delimited_by(just(Tok::LBrace), just(Tok::RBrace)),
        )
        .then_ignore(kw("anchor"))
        .then(ident())
        .map(|((name, values), anchor)| Decl::Melody {
            name,
            values,
            anchor,
        });

    choice((feature, symbol, class, parse_decl, prosody, melody))
}

// ── 行 → 檔 ──

fn scan_head() -> impl Parser<Tok, ScanHead, Error = Simple<Tok>> {
    kw("Scan")
        .ignore_then(ident())
        .then_ignore(kw("along"))
        .then(ident())
        .then(kw("within").ignore_then(ident()).or_not())
        .then(kw("from").ignore_then(ident()).or_not())
        .then(kw("over").ignore_then(ident()).or_not())
        .then_ignore(just(Tok::Colon))
        .map(|((((tier, along), within), from), over)| ScanHead {
            tier,
            along,
            within,
            from,
            over,
        })
}

fn spellout_entry() -> impl Parser<Tok, SpelloutEntry, Error = Simple<Tok>> {
    let order = kw("order")
        .ignore_then(ident().separated_by(just(Tok::Comma)).at_least(1))
        .map(SpelloutEntry::Order);
    let empty = kw("empty")
        .ignore_then(ident())
        .then_ignore(just(Tok::Arrow))
        .then(atom())
        .map(|(t, v)| SpelloutEntry::Empty(t, v));
    let floating = kw("floating")
        .ignore_then(ident())
        .then_ignore(just(Tok::Arrow))
        .then(ident())
        .then_ignore(ident().or_not()) // `drop warn` 的尾註容忍
        .map(|(t, p)| SpelloutEntry::Floating(t, p));
    let contour = kw("contour")
        .ignore_then(ident())
        .then_ignore(just(Tok::Colon))
        .then(
            atom()
                .repeated()
                .at_least(1)
                .delimited_by(just(Tok::LBrace), just(Tok::RBrace)),
        )
        .then_ignore(just(Tok::Arrow))
        .then(ident())
        .map(|((t, vals), name)| SpelloutEntry::Contour(t, vals, name));
    choice((order, empty, floating, contour))
}

fn line_parser() -> impl Parser<Tok, Line, Error = Simple<Tok>> {
    #[derive(Clone)]
    enum HeaderModifier {
        Filter(Selector),
        Propagate,
    }

    let header_modifier = matrix()
        .map(|m| HeaderModifier::Filter(Selector(vec![Element::Matrix(m)])))
        .or(choice((kw("propagate"), kw("Propagate"))).to(HeaderModifier::Propagate));

    // Reuse the statement parser for standalone statements and inline blocks.
    let statement = stmt().boxed();
    let header = ident()
        .try_map(|s, span| {
            if s == "stage" {
                Err(Simple::custom(span, "'stage' is a reserved statement head"))
            } else {
                Ok(s)
            }
        })
        .then(header_modifier.repeated())
        .then_ignore(just(Tok::Colon))
        .then(statement.clone().or_not())
        .map(|((name, modifiers), inline)| {
            let mut filter = None;
            let mut propagate = false;
            for modifier in modifiers {
                match modifier {
                    HeaderModifier::Filter(sel) => filter = Some(sel),
                    HeaderModifier::Propagate => propagate = true,
                }
            }
            Line::RuleHeader {
                name,
                filter,
                propagate,
                inline,
            }
        });

    let spellout_header = kw("Spell-out")
        .then(just(Tok::Colon))
        .to(Line::SpelloutHeader);

    let deromanize_header = kw("Deromanizer")
        .then(just(Tok::Colon))
        .to(Line::DeromanizeHeader);

    let romanize_header = kw("Romanizer")
        .then(just(Tok::Colon))
        .to(Line::RomanizeHeader);

    let block_boundary = choice((
        choice((kw("Then"), kw("then"))).to(BlockBoundary::Then),
        choice((kw("Else"), kw("else"))).to(BlockBoundary::Else),
    ))
    .then(
        choice((kw("propagate"), kw("Propagate")))
            .or_not()
            .map(|modifier| modifier.is_some()),
    )
    .then_ignore(just(Tok::Colon))
    .then(choice((
        just(Tok::LBrace)
            .then_ignore(end())
            .map(|_| (None::<Stmt>, true)),
        statement.clone().or_not().map(|inline| (inline, false)),
    )))
    .map(
        |((kind, propagate), (inline, open_group))| Line::BlockBoundary {
            kind,
            propagate,
            inline,
            open_group,
        },
    );

    // A block-group delimiter is a line that is *only* `{` or `}` (require end()
    // inside so a set like `{i, e}` cleanly falls through to `stmt`).
    let group_open = just(Tok::LBrace).then_ignore(end()).to(Line::GroupOpen);
    let group_close = just(Tok::RBrace).then_ignore(end()).to(Line::GroupClose);

    choice((
        decl().map(Line::Decl),
        scan_head().map(Line::ScanHeader),
        deromanize_header,
        romanize_header,
        spellout_header,
        spellout_entry().map(Line::SpelloutEntry),
        block_boundary,
        group_open,
        group_close,
        statement.map(Line::Stmt),
        header,
    ))
    .then_ignore(end())
}

/// 解析整檔(lexer 已行分組)。
pub fn parse_lines(lines: &[Vec<Tok>]) -> Result<FileAst, ParseError> {
    let mut file = FileAst::default();
    let p = line_parser();
    let mut stack: Vec<BlockFrame> = Vec::new();
    let mut section = Section::Main;
    let mut rank = Rank::Decl;
    for (i, toks) in lines.iter().enumerate() {
        let lineno = i + 1; // 空行已濾除,此為邏輯行號
        let parsed = p.parse(toks.clone()).map_err(|errs| ParseError {
            line: lineno,
            msg: errs
                .first()
                .map(|e| format!("{e:?}"))
                .unwrap_or_else(|| "unknown".into()),
        })?;
        match parsed {
            Line::Decl(d) => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                if rank > Rank::Decl {
                    return Err(ParseError {
                        line: lineno,
                        msg: format!("declarations must come before {}", rank.label()),
                    });
                }
                file.decls.push(d);
            }
            Line::RuleHeader {
                name,
                filter,
                propagate,
                inline,
            } => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                advance(&mut rank, Rank::Rule, lineno)?;
                if section == Section::Deromanizer {
                    section = Section::Main;
                }
                section_rules(&mut file, section).push(RuleAst {
                    name,
                    scan: None,
                    filter,
                    propagate,
                    body: RuleBlock::default(),
                });
                stack = vec![BlockFrame::new(inline)];
            }
            Line::DeromanizeHeader => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                // Duplicate before order: a second block is not fixed by moving
                // it, so reporting the position first would only send the
                // reader back for a second error.
                only_one(&file.deromanizer, "Deromanizer", lineno)?;
                advance(&mut rank, Rank::Deromanizer, lineno)?;
                section = Section::Deromanizer;
                file.deromanizer.push(RuleAst {
                    name: "Deromanizer".into(),
                    scan: None,
                    filter: None,
                    propagate: false,
                    body: RuleBlock::default(),
                });
                stack = vec![BlockFrame::new(None)];
            }
            Line::RomanizeHeader => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                only_one(&file.romanizer, "Romanizer", lineno)?;
                advance(&mut rank, Rank::Romanizer, lineno)?;
                section = Section::Romanizer;
                file.romanizer.push(RuleAst {
                    name: "Romanizer".into(),
                    scan: None,
                    filter: None,
                    propagate: false,
                    body: RuleBlock::default(),
                });
                stack = vec![BlockFrame::new(None)];
            }
            Line::SpelloutHeader => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                file.spellout = Some(SpelloutAst::default());
            }
            Line::SpelloutEntry(e) => match file.spellout.as_mut() {
                None => {
                    return Err(ParseError {
                        line: lineno,
                        msg: "spell-out entry outside `Spell-out:` block".into(),
                    })
                }
                Some(sp) => match e {
                    SpelloutEntry::Order(v) => sp.order = v,
                    SpelloutEntry::Empty(t, v) => sp.empty.push((t, v)),
                    SpelloutEntry::Floating(_t, p) => sp.floating = Some(p),
                    SpelloutEntry::Contour(t, vals, name) => sp.contour.push((t, vals, name)),
                },
            },
            Line::ScanHeader(head) => {
                finalize_block(&mut file, &mut stack, section, lineno)?;
                advance(&mut rank, Rank::Rule, lineno)?;
                let name = format!("Scan({} along {})", head.tier, head.along);
                section_rules(&mut file, section).push(RuleAst {
                    name,
                    scan: Some(head),
                    filter: None,
                    propagate: false,
                    body: RuleBlock::first(Vec::new()),
                });
            }
            Line::BlockBoundary {
                kind,
                propagate,
                inline,
                open_group,
            } => {
                if section_rules(&mut file, section)
                    .last()
                    .is_some_and(|rule| rule.scan.is_some())
                {
                    return Err(ParseError {
                        line: lineno,
                        msg: format!("{kind:?} is not valid inside a Scan block"),
                    });
                }
                {
                    let Some(frame) = stack.last_mut() else {
                        return Err(ParseError {
                            line: lineno,
                            msg: format!("{kind:?} outside of any rule"),
                        });
                    };
                    frame
                        .boundary(kind, propagate, inline)
                        .map_err(|msg| ParseError {
                            line: lineno,
                            msg: msg.into(),
                        })?;
                }
                if open_group {
                    stack
                        .last()
                        .expect("frame present")
                        .can_open_group()
                        .map_err(|msg| ParseError {
                            line: lineno,
                            msg: msg.into(),
                        })?;
                    stack.push(BlockFrame::new(None));
                }
            }
            Line::GroupOpen => {
                let Some(frame) = stack.last() else {
                    return Err(ParseError {
                        line: lineno,
                        msg: "`{` outside of a rule block".into(),
                    });
                };
                frame.can_open_group().map_err(|msg| ParseError {
                    line: lineno,
                    msg: msg.into(),
                })?;
                stack.push(BlockFrame::new(None));
            }
            Line::GroupClose => {
                if stack.len() < 2 {
                    return Err(ParseError {
                        line: lineno,
                        msg: "unmatched `}`".into(),
                    });
                }
                let sub = stack
                    .pop()
                    .expect("len >= 2")
                    .finalize()
                    .map_err(|msg| ParseError {
                        line: lineno,
                        msg: msg.into(),
                    })?;
                stack.last_mut().expect("parent frame").pending = Some(sub);
            }
            Line::Stmt(s) => {
                if let Some(rule) = section_rules(&mut file, section).last_mut() {
                    if rule.scan.is_some() {
                        rule.body.push_statement(s);
                    } else if let Some(frame) = stack.last_mut() {
                        frame.push_stmt(s).map_err(|msg| ParseError {
                            line: lineno,
                            msg: msg.into(),
                        })?;
                    } else {
                        return Err(ParseError {
                            line: lineno,
                            msg: "statement outside of a rule block".into(),
                        });
                    }
                } else {
                    return Err(ParseError {
                        line: lineno,
                        msg: "statement outside of any rule".into(),
                    });
                }
            }
        }
    }
    finalize_block(&mut file, &mut stack, section, lines.len().max(1))?;
    let all_rules = file
        .deromanizer
        .iter()
        .chain(file.rules.iter())
        .chain(file.romanizer.iter());
    if let Some(rule) = all_rules
        .into_iter()
        .find(|rule| !rule.body.is_well_formed())
    {
        return Err(ParseError {
            line: lines.len().max(1),
            msg: format!("rule {:?} ends with an empty Then:/Else: block", rule.name),
        });
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex_lines;

    fn parse(src: &str) -> FileAst {
        parse_lines(&lex_lines(src).unwrap()).unwrap()
    }

    fn simultaneous(rule: &RuleAst) -> &[Stmt] {
        match &rule.body {
            RuleBlock::Simultaneous(statements) => statements,
            other => panic!("expected simultaneous rule body, got {other:?}"),
        }
    }

    #[test]
    fn parses_declarations() {
        let f = parse("Feature voice(+voice, -voice)\nSymbol p [-voice]\nSymbol a\nClass vowel {a}\nMelody tone {H, M, L} anchor mora\n");
        assert_eq!(f.decls.len(), 5);
        assert_eq!(
            f.decls[0],
            Decl::Feature {
                name: "voice".into(),
                values: vec!["+voice".into(), "-voice".into()]
            }
        );
        assert_eq!(
            f.decls[4],
            Decl::Melody {
                name: "tone".into(),
                values: vec!["H".into(), "M".into(), "L".into()],
                anchor: "mora".into()
            }
        );
    }

    #[test]
    fn parses_rule_with_inline_and_following_stmts() {
        let f = parse(
            "tonogenesis:\n    insert H floating near mora / onset&[-voice] _\n    insert L floating near mora / onset&[+voice] _\ndock-tone: dock tone&floating strategy nearest\n",
        );
        assert_eq!(f.rules.len(), 2);
        assert_eq!(simultaneous(&f.rules[0]).len(), 2);
        assert!(matches!(simultaneous(&f.rules[0])[0], Stmt::Insert { .. }));
        assert!(matches!(simultaneous(&f.rules[1])[0], Stmt::Dock { .. }));
    }

    #[test]
    fn parses_rewrite_and_stage_marker_p3_i14() {
        let f = parse("devoicing:\n    stage: word\n    [+voice]&onset => [-voice]\n");
        assert_eq!(simultaneous(&f.rules[0])[0], Stmt::Stage("word".into()));
        match &simultaneous(&f.rules[0])[1] {
            Stmt::Rewrite { from, to, env } => {
                assert_eq!(
                    from.0[0].0[0].selector.0,
                    vec![
                        Element::Matrix(vec!["+voice".into()]),
                        Element::Named("onset".into())
                    ]
                );
                assert_eq!(
                    to.0[0].0[0].selector.0,
                    vec![Element::Matrix(vec!["-voice".into()])]
                );
                assert!(env.is_none());
            }
            other => panic!("expected rewrite, got {other:?}"),
        }
    }

    #[test]
    fn parses_env_with_boundary() {
        let f = parse("final: [+voice] => [-voice] / _ #\n");
        match &simultaneous(&f.rules[0])[0] {
            Stmt::Rewrite { env: Some(e), .. } => {
                assert!(e.negative.is_empty());
                assert_eq!(e.positive.len(), 1);
                assert!(e.positive[0].pre.is_none());
                assert_eq!(
                    e.positive[0].post.as_ref().unwrap().0[0].selector.0,
                    vec![Element::Boundary]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_spaced_deletion_and_exclusion_only_environment() {
        let f = parse("reduce:\n  [stop] [fric] => [aspir] * // _ #\n");
        match &simultaneous(&f.rules[0])[0] {
            Stmt::Rewrite { from, to, env } => {
                assert_eq!(from.0[0].0.len(), 2);
                assert_eq!(to.0[0].0.len(), 2);
                assert_eq!(to.0[0].0[1].selector.0, vec![Element::Star]);
                assert_eq!(to.0[0].0[1].repeat, Repeat::ONE);
                let env = env.as_ref().expect("exclusion environment");
                assert!(env.positive.is_empty());
                assert_eq!(env.negative.len(), 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_then_as_sequential_blocks_and_keeps_local_propagate() {
        let file = parse("chain: a => b\nThen propagate:\n    b => c\nThen: c => d\n");
        let RuleBlock::Sequential(steps) = &file.rules[0].body else {
            panic!("expected sequential block")
        };
        assert_eq!(steps.len(), 3);
        assert!(matches!(steps[0], RuleBlock::Simultaneous(_)));
        assert!(matches!(steps[1], RuleBlock::Propagate(_)));
        assert!(matches!(steps[2], RuleBlock::Simultaneous(_)));
    }

    #[test]
    fn parses_else_as_first_matching_blocks() {
        let file = parse("choice: a => b\nElse: u => o\nElse:\n    e => i\n");
        let RuleBlock::FirstMatching(alternatives) = &file.rules[0].body else {
            panic!("expected first-matching block")
        };
        assert_eq!(alternatives.len(), 3);
        assert!(alternatives
            .iter()
            .all(|block| matches!(block, RuleBlock::Simultaneous(_))));
    }

    #[test]
    fn rejects_flat_then_else_mixture_and_empty_tail() {
        let mixed = lex_lines("bad: a => b\nThen: b => c\nElse: c => d\n").unwrap();
        let error = parse_lines(&mixed).unwrap_err();
        assert!(error.msg.contains("cannot mix Then: and Else:"));

        let empty = lex_lines("bad: a => b\nElse:\n").unwrap();
        let error = parse_lines(&empty).unwrap_err();
        assert!(error.msg.contains("empty Then:/Else: block"));
    }

    #[test]
    fn statement_outside_rule_is_error() {
        let lines = lex_lines("merge adjacent-equal\n").unwrap();
        assert!(parse_lines(&lines).is_err());
    }
}
