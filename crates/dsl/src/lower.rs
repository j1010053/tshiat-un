//! lowering:AST(字串)→ `Program`(id/bits,executor 可直接執行)。
//!
//! 名稱消歧靠宣告:特徵值名 → 原子位、符號 → Inventory、tier 名/旋律值 →
//! interned id。M0 步驟 4 只降低 8.1 所需的語句形;超出者回報
//! `LowerError::Unsupported`(明確指出,不靜默容忍)。

use std::collections::HashMap;

use tshiatun_core::lifecycle::reparse::ParseSpec;
use tshiatun_core::repr::feature::FeatBits;
use tshiatun_core::repr::intern::{SymId, ValId};
use tshiatun_core::repr::melody::MelodyTier;
use tshiatun_core::repr::prosody::Level;
use tshiatun_core::repr::Env;
use tshiatun_core::scan::{Enumerate, ScanDir, TickSel};
use tshiatun_core::spellout::{FloatingPolicy, SpelloutSpec};
use tshiatun_core::strategy::{Pick, Strategy, TieBreak};
use tshiatun_core::verbs::{
    CaptureRef, CaptureSpan, Domain, FeatureVariable, FieldValue, InsertProbe, OnConflict, SegPos,
    SegPredicate, SegRepeat, SeqEnv, SeqEnvBranch, SeqOut, SeqPattern, SeqRewriteClause,
    SeqRewriteExpression, SeqTerm, SeqTermKind, Ward,
};

use crate::ast::*;
use crate::tier_edit::{TierContext, TierContextBranch, TierEditRule, TierNeighbor};

/// 規則的執行域：逐 stem、逐 prosodic word，或整個 phonological phrase。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    Stem,
    #[default]
    Word,
    Phrase,
}

/// 降低後語句(executor 的直接輸入)。
#[derive(Debug, Clone, PartialEq)]
pub enum LoweredStmt {
    InsertFloatingNear {
        tier: SymId,
        val: ValId,
        test: FeatBits,
        probe: InsertProbe,
    },
    Dock {
        tier: SymId,
        strategy: Strategy,
    },
    Fill {
        tier: SymId,
        val: ValId,
    },
    TierEdit(TierEditRule),
    MergeAdjacentEqual {
        tier: SymId,
    },
    /// Rebuild moras and syllables now, stale or not (D23).
    Reparse,
    Spread {
        tier: SymId,
        val: ValId,
        ward: Ward,
        blocked_by: Option<FeatBits>,
        within: Domain,
        through: bool,
        on_conflict: OnConflict,
    },
    Shift {
        tier: SymId,
        n: u32,
        ward: Ward,
    },
    DominateEmpty {
        level: Level,
        class: Vec<SymId>,
        ward: Ward,
    },
    SequenceRewrite {
        expressions: Vec<SeqRewriteExpression>,
        filter: Option<SegPredicate>,
    },
    ScanAssoc {
        tier: SymId,
        along: Level,
        dir: ScanDir,
        over: Enumerate,
        val: ValId,
        sel: TickSel,
    },
    ScanValueRewrite {
        tier: SymId,
        along: Level,
        dir: ScanDir,
        over: Enumerate,
        from: ValId,
        to: ValId,
        pre: Option<ValId>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoweredRule {
    pub name: String,
    pub stage: Stage,
    pub propagate: bool,
    pub body: RuleBlock<LoweredStmt>,
}

/// 可執行程式:環境(interner/特徵/音素庫)+ tier 模板 + 規則序列。
#[derive(Debug, Clone)]
pub struct Program {
    pub env: Env,
    /// 每個 Melody 宣告一個模板;造詞時 clone 進 `Word::melodies`。
    pub tiers: Vec<MelodyTier>,
    pub deromanizer: Vec<LoweredRule>,
    pub rules: Vec<LoweredRule>,
    pub romanizer: Vec<LoweredRule>,
    /// 類別(如 `vowel`,暫定音節化會用)。
    pub classes: HashMap<String, Vec<SymId>>,
    /// Spell-out 宣告(C10);None = 檔內未宣告(CLI 不拼讀)。
    pub spellout: Option<SpelloutSpec>,
    /// Parse 宣告子集(D24):音節化設定;None = 暫定 CV 音節化。
    pub parse_cfg: Option<ParseCfg>,
}

/// Parse 宣告降低結果(M0 子集:onset?::nucleus::coda? + WBP 莫拉)。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseCfg {
    pub nucleus: Vec<SymId>,
    /// 音節首類(`?` = 至多一個);None = 全部輔音歸下一音節(舊行為)。
    pub onset: Option<Vec<SymId>>,
    pub coda: Option<Vec<SymId>>,
    /// weight-by-position:`Parse mora: @vowel | @vowel :: @X` 之 X 類 coda 自帶莫拉。
    pub wbp_coda: Option<Vec<SymId>>,
}

impl Program {
    /// The `Parse` declarations as core data; without `Parse mora`/`syllable`
    /// the nucleus falls back to the `vowel` class.
    pub fn parse_spec(&self) -> ParseSpec {
        let config = self.parse_cfg.clone().unwrap_or_default();
        let nucleus = if config.nucleus.is_empty() {
            self.classes.get("vowel").cloned().unwrap_or_default()
        } else {
            config.nucleus
        };
        ParseSpec {
            nucleus,
            onset: config.onset,
            wbp_coda: config.wbp_coda,
        }
    }

    /// 依名稱找 tier 的 SymId(測試/CLI 便利)。
    pub fn tier_named(&self, name: &str) -> Option<SymId> {
        self.tiers
            .iter()
            .map(|t| t.name)
            .find(|&t| self.env.syms.resolve(t) == Some(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LowerError {
    #[error("unknown name {0:?} (not a declared feature value / symbol / tier / class)")]
    UnknownName(String),
    #[error("melody value {0:?} not found in any declared tier alphabet")]
    UnknownMelodyValue(String),
    #[error("melody value {value:?} is not declared on tier {tier:?}")]
    UnknownTierValue { tier: String, value: String },
    #[error("rule {rule:?}: {what}")]
    InvalidTierEdit { rule: String, what: String },
    #[error("rule {rule:?}: {what} is not supported in M0 step 4")]
    Unsupported { rule: String, what: String },
    /// 規則本身寫錯(而非功能未實作),故不套「尚未支援」的外層句。
    /// 對齊 Lexurgy:長度不符丟 `InvalidTransformation`,不是 unsupported。
    #[error("rule {rule:?}: {what}")]
    InvalidRewrite { rule: String, what: String },
    #[error("feature space exhausted while declaring {0:?}")]
    FeatureSpace(String),
    #[error("invalid stage {0:?} (expected stem|word|phrase)")]
    BadStage(String),
    #[error("invalid anchor level {0:?}")]
    BadAnchor(String),
}

fn level_of(name: &str) -> Option<Level> {
    match name {
        "segment" => Some(Level::Segment),
        "mora" => Some(Level::Mora),
        "syllable" => Some(Level::Syllable),
        "foot" => Some(Level::Foot),
        "pword" => Some(Level::Pword),
        _ => None,
    }
}

fn ward_of(name: &str) -> Option<Ward> {
    match name {
        "leftward" => Some(Ward::Leftward),
        "rightward" => Some(Ward::Rightward),
        "bidirectional" => Some(Ward::Bidirectional),
        _ => None,
    }
}

/// 值名拆解:`+voice` → ("voice","+");`labial` 需查它屬哪個特徵。
struct FeatNames {
    /// 值名(宣告原文,如 "+voice"、"labial")→ 單原子位集
    atoms: HashMap<String, FeatBits>,
    /// 值名 → 所屬特徵的欄位遮罩
    masks: HashMap<String, FeatBits>,
    /// 特徵名（`Place`）→ 欄位遮罩，供 `[αPlace]` 使用。
    fields: HashMap<String, FeatBits>,
    /// 每個欄位的 `*default` 值。
    defaults: HashMap<String, FeatBits>,
}

fn literal(env: &Env, name: &str) -> Option<SymId> {
    (0..env.syms.len() as u32)
        .map(SymId)
        .find(|&s| env.syms.resolve(s) == Some(name) && env.inv.feats_of(s).is_some())
}

fn longest_literal_symbol(env: &Env, text: &str) -> Option<(SymId, usize)> {
    (0..env.syms.len() as u32)
        .map(SymId)
        .filter_map(|symbol| {
            let name = env.syms.resolve(symbol)?;
            (env.inv.feats_of(symbol).is_some() && text.starts_with(name))
                .then_some((symbol, name.len()))
        })
        .max_by_key(|(_, len)| *len)
}

/// Parse a Lexurgy literal with the same declared-symbol-first, greedy strategy used
/// for input words. Unknown Unicode scalars are registered separately before lowering.
fn literal_sequence(env: &Env, text: &str) -> Option<Vec<SymId>> {
    let mut result = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (symbol, len) = longest_literal_symbol(env, rest)?;
        result.push(symbol);
        rest = &rest[len..];
    }
    Some(result)
}

fn register_opaque_literal_parts(env: &mut Env, text: &str, features: FeatBits) {
    let mut rest = text;
    while !rest.is_empty() {
        if let Some((_, len)) = longest_literal_symbol(env, rest) {
            rest = &rest[len..];
            continue;
        }
        let ch = rest
            .chars()
            .next()
            .expect("nonempty literal has a Unicode scalar");
        let len = ch.len_utf8();
        let symbol = env.syms.intern(&rest[..len]);
        if env.inv.feats_of(symbol).is_none() {
            env.inv.register(symbol, features);
        }
        rest = &rest[len..];
    }
}

/// Split qy's feature-variable prefix from its feature-field name. Traditional
/// Greek variables are accepted directly. ASCII `\a\`, `\b\`, and `\g\`
/// canonicalize to α, β, and γ; every other `\<letter>\` remains an independent
/// identity so the notation can grow without another grammar change.
fn feature_variable(raw: &str) -> Option<(char, &str)> {
    let bytes = raw.as_bytes();
    if bytes.len() > 3 && bytes[0] == b'\\' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'\\' {
        let ascii = (bytes[1] as char).to_ascii_lowercase();
        let id = match ascii {
            'a' => 'α',
            'b' => 'β',
            'g' => 'γ',
            other => other,
        };
        return Some((id, &raw[3..]));
    }

    let mut chars = raw.chars();
    let id = chars.next()?;
    (('\u{03b1}'..='\u{03c9}').contains(&id) && !chars.as_str().is_empty())
        .then_some((id, chars.as_str()))
}

fn lower_predicate(
    env: &Env,
    names: &FeatNames,
    classes: &HashMap<String, Vec<SymId>>,
    selector: &Selector,
    rule: &str,
) -> Result<SegPredicate, LowerError> {
    let unsupported = |what: String| LowerError::Unsupported {
        rule: rule.to_owned(),
        what,
    };
    let mut pred = SegPredicate::default();
    for element in &selector.0 {
        match element {
            Element::Matrix(atoms) => {
                for raw in atoms {
                    if let Some((id, field)) = feature_variable(raw) {
                        let mask = *names
                            .fields
                            .get(field)
                            .ok_or_else(|| LowerError::UnknownName(field.to_owned()))?;
                        pred.vars.push(FeatureVariable { id, mask });
                        continue;
                    }
                    let (negated, name) = raw
                        .strip_prefix('!')
                        .map(|n| (true, n))
                        .unwrap_or((false, raw.as_str()));
                    let bits = *names
                        .atoms
                        .get(name)
                        .ok_or_else(|| LowerError::UnknownName(name.to_owned()))?;
                    if negated {
                        pred.forbidden = pred.forbidden.union(bits);
                    } else {
                        pred.required = pred.required.union(bits);
                    }
                }
            }
            Element::Named(name) if name == "onset" => pred.pos = Some(SegPos::Onset),
            Element::Named(name) if name == "coda" => pred.pos = Some(SegPos::Coda),
            Element::ClassRef(name) if name == "onset" => pred.pos = Some(SegPos::Onset),
            Element::ClassRef(name) if name == "coda" => pred.pos = Some(SegPos::Coda),
            Element::Named(name) if literal(env, name).is_some() => {
                let value = vec![literal(env, name).expect("checked above")];
                pred.class = Some(match pred.class.take() {
                    None => value,
                    Some(prev) => prev.into_iter().filter(|s| value.contains(s)).collect(),
                });
            }
            Element::ClassRef(name) => {
                let value = classes
                    .get(name)
                    .cloned()
                    .ok_or_else(|| LowerError::UnknownName(name.clone()))?;
                pred.class = Some(match pred.class.take() {
                    None => value,
                    Some(prev) => prev.into_iter().filter(|s| value.contains(s)).collect(),
                });
            }
            other => return Err(unsupported(format!("segment selector {other:?}"))),
        }
    }
    Ok(pred)
}

fn capture_id(id: u32, rule: &str) -> Result<u16, LowerError> {
    u16::try_from(id).map_err(|_| LowerError::InvalidRewrite {
        rule: rule.to_owned(),
        what: format!("capture number %{id} is too large"),
    })
}

fn lower_capture_ref(
    env: &Env,
    melody: &[MelodyTier],
    id: u32,
    tiers: &[String],
    rule: &str,
) -> Result<CaptureRef, LowerError> {
    let tiers = tiers
        .iter()
        .map(|name| {
            melody
                .iter()
                .map(|tier| tier.name)
                .find(|&tier| env.syms.resolve(tier) == Some(name.as_str()))
                .ok_or_else(|| LowerError::UnknownName(name.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CaptureRef {
        id: capture_id(id, rule)?,
        tiers,
    })
}

fn lower_seq_pattern(
    env: &Env,
    melody: &[MelodyTier],
    names: &FeatNames,
    classes: &HashMap<String, Vec<SymId>>,
    pattern: &Pattern,
    rule: &str,
) -> Result<SeqPattern, LowerError> {
    let invalid = |what: String| LowerError::InvalidRewrite {
        rule: rule.to_owned(),
        what,
    };
    let mut result = Vec::new();
    for term in &pattern.0 {
        let repeat = SegRepeat {
            min: term.repeat.min,
            max: term.repeat.max,
        };
        if term.selector.0.len() > 1
            && term
                .selector
                .0
                .iter()
                .any(|element| matches!(element, Element::CaptureRef { .. }))
        {
            return Err(invalid(
                "a capture reference cannot be combined with `&`".to_owned(),
            ));
        }
        let kind = match term.selector.0.as_slice() {
            [Element::CaptureRef { id, tiers }] => {
                if term.repeat != Repeat::ONE {
                    return Err(invalid(format!("a repeater cannot apply to capture %{id}")));
                }
                SeqTermKind::Capture(lower_capture_ref(env, melody, *id, tiers, rule)?)
            }
            // `*` on the matcher side is Lexurgy's empty element: the gap an
            // insertion fills. On the emitter side the same glyph deletes.
            [Element::Star] => SeqTermKind::Empty,
            [Element::Boundary] => SeqTermKind::Boundary,
            [Element::InterWordBoundary] => SeqTermKind::InterWordBoundary,
            [Element::StemBoundary] => SeqTermKind::StemBoundary,
            [Element::PhraseBoundary] => SeqTermKind::PhraseBoundary,
            [Element::SylBoundary] => SeqTermKind::SylBoundary,
            [Element::Named(name)] if name != "onset" && name != "coda" => {
                let symbols = literal_sequence(env, name)
                    .ok_or_else(|| LowerError::UnknownName(name.clone()))?;
                if symbols.len() > 1 {
                    SeqTermKind::Literal(symbols)
                } else {
                    SeqTermKind::Segment(lower_predicate(
                        env,
                        names,
                        classes,
                        &term.selector,
                        rule,
                    )?)
                }
            }
            _ => SeqTermKind::Segment(lower_predicate(env, names, classes, &term.selector, rule)?),
        };
        if !matches!(
            kind,
            SeqTermKind::Segment(_) | SeqTermKind::Literal(_) | SeqTermKind::Capture(_)
        ) && repeat
            != (SegRepeat {
                min: 1,
                max: Some(1),
            })
        {
            return Err(LowerError::Unsupported {
                rule: rule.to_owned(),
                what: "repeated zero-width boundary".to_owned(),
            });
        }
        let mut captures = Vec::new();
        for close in &term.captures {
            if !close.grouped {
                if term.repeat != Repeat::ONE {
                    return Err(invalid(format!(
                        "capture %{0} on a repeated element needs parentheses: \
                         write `(…)%{0}` around the repeated element",
                        close.id
                    )));
                }
                if !matches!(kind, SeqTermKind::Segment(_) | SeqTermKind::Literal(_)) {
                    return Err(invalid(format!(
                        "capture %{} must follow a segment, class, matrix or group",
                        close.id
                    )));
                }
            }
            captures.push(CaptureSpan {
                id: capture_id(close.id, rule)?,
                terms: close.terms,
            });
        }
        result.push(SeqTerm {
            kind,
            repeat,
            captures,
        });
    }
    Ok(SeqPattern(result))
}

fn capture_definitions(pattern: &SeqPattern) -> Vec<u16> {
    pattern
        .0
        .iter()
        .flat_map(|term| term.captures.iter().map(|span| span.id))
        .collect()
}

fn capture_references(pattern: &SeqPattern) -> Vec<u16> {
    pattern
        .0
        .iter()
        .filter_map(|term| match &term.kind {
            SeqTermKind::Capture(reference) => Some(reference.id),
            _ => None,
        })
        .collect()
}

fn branch_patterns(branch: &SeqEnvBranch) -> impl Iterator<Item = &SeqPattern> {
    branch.pre.iter().chain(branch.post.iter())
}

/// Capture rules for one expanded clause: each capture is defined once, and
/// every reference has a definition that is matched whenever it is used —
/// in the input or in every positive environment branch.
fn check_captures(
    input: &SeqPattern,
    output: &[SeqOut],
    env: &SeqEnv,
    rule: &str,
) -> Result<(), LowerError> {
    let invalid = |what: String| LowerError::InvalidRewrite {
        rule: rule.to_owned(),
        what,
    };
    let defined_once = |defs: &[u16]| -> Result<(), LowerError> {
        for (index, id) in defs.iter().enumerate() {
            if defs[..index].contains(id) {
                return Err(invalid(format!(
                    "capture %{id} is defined more than once; \
                     use `%{id}` to require the same content again"
                )));
            }
        }
        Ok(())
    };
    let input_defs = capture_definitions(input);
    defined_once(&input_defs)?;
    let branch_defs = |branch: &SeqEnvBranch| -> Vec<u16> {
        let mut defs = input_defs.clone();
        defs.extend(branch_patterns(branch).flat_map(capture_definitions));
        defs
    };
    let output_refs: Vec<u16> = output
        .iter()
        .filter_map(|out| match out {
            SeqOut::Capture(reference) => Some(reference.id),
            _ => None,
        })
        .collect();
    let mut used = capture_references(input);
    used.extend(&output_refs);
    let undefined = |id: u16| {
        invalid(format!(
            "capture %{id} is used but not defined in every alternative or \
             environment branch that can match"
        ))
    };

    let positive_defs: Vec<Vec<u16>> = env.positive.iter().map(branch_defs).collect();
    if env.positive.is_empty() {
        if let Some(&id) = used.iter().find(|id| !input_defs.contains(id)) {
            return Err(undefined(id));
        }
    }
    for (branch, defs) in env.positive.iter().zip(&positive_defs) {
        defined_once(defs)?;
        let refs = used
            .iter()
            .copied()
            .chain(branch_patterns(branch).flat_map(capture_references));
        for id in refs {
            if !defs.contains(&id) {
                return Err(undefined(id));
            }
        }
    }
    // A negative branch is tried after some positive branch matched, so it may
    // rely only on captures every positive branch (or the input) defines.
    let always: Vec<u16> = match positive_defs.split_first() {
        None => input_defs.clone(),
        Some((first, rest)) => first
            .iter()
            .copied()
            .filter(|id| rest.iter().all(|defs| defs.contains(id)))
            .collect(),
    };
    for branch in &env.negative {
        let mut defs = always.clone();
        let own: Vec<u16> = branch_patterns(branch)
            .flat_map(capture_definitions)
            .collect();
        for id in &own {
            if defs.contains(id) {
                return Err(invalid(format!(
                    "capture %{id} is defined more than once; \
                     use `%{id}` to require the same content again"
                )));
            }
        }
        defs.extend(own);
        defined_once(&defs)?;
        for id in branch_patterns(branch).flat_map(capture_references) {
            if !defs.contains(&id) {
                return Err(undefined(id));
            }
        }
    }
    Ok(())
}

fn lower_seq_output(
    env: &Env,
    melody: &[MelodyTier],
    names: &FeatNames,
    pattern: &Pattern,
    rule: &str,
) -> Result<Vec<SeqOut>, LowerError> {
    let mut result = Vec::new();
    for term in &pattern.0 {
        if term.repeat != Repeat::ONE {
            return Err(LowerError::Unsupported {
                rule: rule.to_owned(),
                what: "repeater on rewrite output".to_owned(),
            });
        }
        if let Some(close) = term.captures.first() {
            return Err(LowerError::InvalidRewrite {
                rule: rule.to_owned(),
                what: format!(
                    "capture %{} is defined on the output; define it in the input \
                     or environment",
                    close.id
                ),
            });
        }
        let out = match term.selector.0.as_slice() {
            [Element::Star] => SeqOut::Delete,
            [Element::CaptureRef { id, tiers }] => {
                if !tiers.is_empty() {
                    return Err(LowerError::Unsupported {
                        rule: rule.to_owned(),
                        what: format!("copying tiers with `%{id}<…>` on rewrite output"),
                    });
                }
                SeqOut::Capture(lower_capture_ref(env, melody, *id, tiers, rule)?)
            }
            [Element::Named(name)] => match literal_sequence(env, name) {
                Some(symbols) if symbols.len() == 1 => SeqOut::Symbol(symbols[0]),
                Some(symbols) => SeqOut::Symbols(symbols),
                None => {
                    return Err(LowerError::UnknownName(name.clone()));
                }
            },
            [Element::Matrix(atoms)] => {
                let mut fields = Vec::new();
                for raw in atoms {
                    if let Some((id, field)) = feature_variable(raw) {
                        let mask = *names
                            .fields
                            .get(field)
                            .ok_or_else(|| LowerError::UnknownName(field.to_owned()))?;
                        fields.push(FieldValue::Variable(FeatureVariable { id, mask }));
                    } else if raw.starts_with('!') {
                        return Err(LowerError::Unsupported {
                            rule: rule.to_owned(),
                            what: format!("negative output feature {raw:?}"),
                        });
                    } else {
                        let value = *names
                            .atoms
                            .get(raw)
                            .ok_or_else(|| LowerError::UnknownName(raw.clone()))?;
                        let mask = *names.masks.get(raw).unwrap_or(&value);
                        fields.push(FieldValue::Constant { mask, value });
                    }
                }
                SeqOut::Subs(fields)
            }
            other => {
                return Err(LowerError::Unsupported {
                    rule: rule.to_owned(),
                    what: format!("rewrite output {other:?}"),
                })
            }
        };
        result.push(out);
    }
    Ok(result)
}

fn lower_env_branch(
    env: &Env,
    melody: &[MelodyTier],
    names: &FeatNames,
    classes: &HashMap<String, Vec<SymId>>,
    branch: &EnvBranch,
    rule: &str,
) -> Result<SeqEnvBranch, LowerError> {
    let peripheral_pre = branch
        .pre
        .as_ref()
        .and_then(|pattern| pattern.0.first())
        .is_some_and(|term| term.repeat != Repeat::ONE);
    let peripheral_post = branch
        .post
        .as_ref()
        .and_then(|pattern| pattern.0.last())
        .is_some_and(|term| term.repeat != Repeat::ONE);
    if peripheral_pre || peripheral_post {
        return Err(LowerError::Unsupported {
            rule: rule.to_owned(),
            what: "variable repeater at the outer edge of an environment".to_owned(),
        });
    }
    Ok(SeqEnvBranch {
        pre: branch
            .pre
            .as_ref()
            .map(|p| lower_seq_pattern(env, melody, names, classes, p, rule))
            .transpose()?,
        post: branch
            .post
            .as_ref()
            .map(|p| lower_seq_pattern(env, melody, names, classes, p, rule))
            .transpose()?,
    })
}

fn lower_seq_env(
    env: &Env,
    melody: &[MelodyTier],
    names: &FeatNames,
    classes: &HashMap<String, Vec<SymId>>,
    source: Option<&RuleEnv>,
    rule: &str,
) -> Result<SeqEnv, LowerError> {
    let lower_branch =
        |branch: &EnvBranch| lower_env_branch(env, melody, names, classes, branch, rule);
    match source {
        None => Ok(SeqEnv::default()),
        Some(source) => Ok(SeqEnv {
            positive: source
                .positive
                .iter()
                .map(|branch| lower_branch(branch))
                .collect::<Result<_, _>>()?,
            negative: source
                .negative
                .iter()
                .map(|branch| lower_branch(branch))
                .collect::<Result<_, _>>()?,
        }),
    }
}

fn single_selector(pattern: &PatternAlternatives) -> Option<&Selector> {
    let [alternative] = pattern.0.as_slice() else {
        return None;
    };
    let [term] = alternative.0.as_slice() else {
        return None;
    };
    (term.repeat == Repeat::ONE).then_some(&term.selector)
}

fn collect_pattern_literals(pattern: &Pattern, names: &mut Vec<String>) {
    for term in &pattern.0 {
        for element in &term.selector.0 {
            if let Element::Named(name) = element {
                if name != "onset" && name != "coda" && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
    }
}

fn collect_alternative_literals(pattern: &PatternAlternatives, names: &mut Vec<String>) {
    for alternative in &pattern.0 {
        collect_pattern_literals(alternative, names);
    }
}

fn collect_environment_literals(environment: &RuleEnv, names: &mut Vec<String>) {
    for branch in environment
        .positive
        .iter()
        .chain(environment.negative.iter())
    {
        if let Some(pattern) = &branch.pre {
            collect_pattern_literals(pattern, names);
        }
        if let Some(pattern) = &branch.post {
            collect_pattern_literals(pattern, names);
        }
    }
}

fn tier_value_id(env: &Env, tier: &MelodyTier, value: &str) -> Option<ValId> {
    tier.alphabet
        .iter()
        .copied()
        .find(|candidate| env.vals.resolve(*candidate) == Some(value))
}

fn resolve_value_in_tier(
    env: &Env,
    tiers: &[MelodyTier],
    tier: SymId,
    value: &str,
) -> Result<ValId, LowerError> {
    tiers
        .iter()
        .find(|t| t.name == tier)
        .and_then(|t| tier_value_id(env, t, value))
        .ok_or_else(|| LowerError::UnknownTierValue {
            tier: env.syms.resolve(tier).unwrap_or("?").to_owned(),
            value: value.to_owned(),
        })
}

/// Read one side from the hole outwards. A sequence of qualified values walks
/// the melody tier, while ordinary literals, classes and boundaries walk segments.
fn lower_tier_side(
    env: &Env,
    tiers: &[MelodyTier],
    primary: SymId,
    side: Option<&Pattern>,
    left: bool,
    rule: &str,
) -> Result<(Option<Pattern>, Vec<TierNeighbor>), LowerError> {
    let Some(pattern) = side else {
        return Ok((None, Vec::new()));
    };
    if !pattern.0.iter().any(|term| {
        term.selector
            .0
            .iter()
            .any(|el| matches!(el, Element::TierValue { .. }))
    }) {
        return Ok((Some(pattern.clone()), Vec::new()));
    }
    let invalid = |what: &str| LowerError::Unsupported {
        rule: rule.to_owned(),
        what: what.to_owned(),
    };
    let mut neighbors = Vec::new();
    let mut seams = 0;
    for i in 0..pattern.0.len() {
        let term = &pattern.0[if left { pattern.0.len() - 1 - i } else { i }];
        if term.repeat != Repeat::ONE {
            return Err(invalid("quantifier on a melody neighbor"));
        }
        match term.selector.0.as_slice() {
            [Element::InterWordBoundary] => seams += 1,
            [Element::TierValue { tier, value }] => {
                if env.syms.resolve(primary) != Some(tier.as_str()) {
                    return Err(invalid("melody adjacency requires the target tier; use _~<tier>value for a shared anchor"));
                }
                neighbors.push(TierNeighbor {
                    value: resolve_value_in_tier(env, tiers, primary, value)?,
                    seams,
                });
                seams = 0;
            }
            _ => {
                return Err(invalid(
                    "mixed segment and melody terms on one side of the target",
                ))
            }
        }
    }
    if seams != 0 {
        return Err(invalid("## without a following melody neighbor"));
    }
    Ok((None, neighbors))
}

#[allow(clippy::too_many_arguments)]
fn lower_tier_context(
    env: &Env,
    names: &FeatNames,
    classes: &HashMap<String, Vec<SymId>>,
    tiers: &[MelodyTier],
    primary: SymId,
    source: Option<&RuleEnv<TierEnvBranch>>,
    filter: Option<&SegPredicate>,
    rule: &str,
) -> Result<Option<Box<TierContext>>, LowerError> {
    if source.is_none() && filter.is_none() {
        return Ok(None);
    }
    let mut context = TierContext {
        filter: filter.cloned(),
        ..TierContext::default()
    };
    let lower = |branch: &TierEnvBranch| -> Result<TierContextBranch, LowerError> {
        let (pre, before) =
            lower_tier_side(env, tiers, primary, branch.sides.pre.as_ref(), true, rule)?;
        let (post, after) =
            lower_tier_side(env, tiers, primary, branch.sides.post.as_ref(), false, rule)?;
        let linked = branch
            .linked
            .as_ref()
            .map(|(qualifier, value)| {
                let mut matching = tiers.iter().filter(|t| match qualifier {
                    Some(name) => env.syms.resolve(t.name) == Some(name.as_str()),
                    None => tier_value_id(env, t, value).is_some(),
                });
                let tier = matching.next().ok_or_else(|| match qualifier {
                    Some(name) => LowerError::UnknownName(name.clone()),
                    None => LowerError::UnknownMelodyValue(value.clone()),
                })?;
                if matching.next().is_some() {
                    return Err(LowerError::Unsupported {
                        rule: rule.to_owned(),
                        what: format!(
                            "ambiguous association to {value:?}; qualify it as _~<tier>{value}"
                        ),
                    });
                }
                Ok((
                    tier.name,
                    resolve_value_in_tier(env, tiers, tier.name, value)?,
                ))
            })
            .transpose()?;
        let segments =
            lower_env_branch(env, tiers, names, classes, &EnvBranch { pre, post }, rule)?;
        Ok(TierContextBranch {
            segments,
            before,
            after,
            linked,
        })
    };
    if let Some(source) = source {
        context.positive = source
            .positive
            .iter()
            .map(lower)
            .collect::<Result<_, _>>()?;
        context.negative = source
            .negative
            .iter()
            .map(lower)
            .collect::<Result<_, _>>()?;
    }
    Ok(Some(Box::new(context)))
}

fn lower_tier_target(
    env: &Env,
    tiers: &[MelodyTier],
    target: &TierEditTarget,
    rule: &str,
) -> Result<(SymId, Option<ValId>, bool), LowerError> {
    let invalid = |what| LowerError::InvalidTierEdit {
        rule: rule.to_owned(),
        what,
    };
    let name = target.name.as_str();
    if name == "Ø" || (name == "floating" && target.tier.is_none()) {
        return Err(invalid("expected a tier name or <tier>value".into()));
    }
    let named_tier = |name| {
        tiers
            .iter()
            .find(|tier| env.syms.resolve(tier.name) == Some(name))
    };
    let (tier, val) = if let Some(qualifier) = target.tier.as_deref() {
        let tier =
            named_tier(qualifier).ok_or_else(|| LowerError::UnknownName(qualifier.to_owned()))?;
        (
            tier,
            Some(resolve_value_in_tier(env, tiers, tier.name, name)?),
        )
    } else if let Some(tier) = named_tier(name) {
        (tier, None)
    } else {
        let mut matches = tiers
            .iter()
            .filter_map(|tier| tier_value_id(env, tier, name).map(|val| (tier, Some(val))));
        let matched = matches
            .next()
            .ok_or_else(|| LowerError::UnknownName(name.to_owned()))?;
        if matches.next().is_some() {
            return Err(invalid(format!(
                "melody value {name:?} is declared on multiple tiers; qualify it as <tier>{name}"
            )));
        }
        matched
    };
    if tiers
        .iter()
        .filter(|candidate| candidate.name == tier.name)
        .nth(1)
        .is_some()
    {
        let tier_name = env.syms.resolve(tier.name).unwrap_or("?");
        return Err(invalid(format!(
            "melody tier {tier_name:?} is declared more than once"
        )));
    }
    Ok((tier.name, val, target.floating))
}

pub fn lower(file: &FileAst) -> Result<Program, LowerError> {
    let mut env = Env::new();
    let mut names = FeatNames {
        atoms: HashMap::new(),
        masks: HashMap::new(),
        fields: HashMap::new(),
        defaults: HashMap::new(),
    };
    let mut tiers: Vec<MelodyTier> = Vec::new();
    let mut classes: HashMap<String, Vec<SymId>> = HashMap::new();

    // ── 宣告 ──
    for d in &file.decls {
        match d {
            Decl::Feature { name, values } => {
                for raw in values {
                    let v = raw.strip_prefix('*').unwrap_or(raw);
                    let (feat, val) = match v.strip_prefix(['+', '-']) {
                        // `+voice`/`-voice`:特徵名 = 去號誌,值 = 號誌
                        Some(base) => (base.to_owned(), v[..1].to_owned()),
                        None => (name.clone(), v.to_owned()),
                    };
                    let bit = env
                        .feats
                        .register(&feat, &val)
                        .map_err(|_| LowerError::FeatureSpace(v.to_owned()))?;
                    let mut fb = FeatBits::EMPTY;
                    fb.insert(bit);
                    names.atoms.insert(v.to_owned(), fb);
                }
                // 欄位遮罩註冊完值後才完整,回填
                for raw in values {
                    let v = raw.strip_prefix('*').unwrap_or(raw);
                    let feat = v
                        .strip_prefix(['+', '-'])
                        .map(str::to_owned)
                        .unwrap_or_else(|| name.clone());
                    let mask = env.feats.mask_of(&feat).unwrap_or(FeatBits::EMPTY);
                    names.masks.insert(v.to_owned(), mask);
                    names.fields.insert(feat.clone(), mask);
                    if raw.starts_with('*') {
                        let value = *names.atoms.get(v).expect("feature atom registered above");
                        names.defaults.insert(feat, value);
                    }
                }
            }
            Decl::Symbol { name, atoms } => {
                let sym = env.syms.intern(name);
                let mut fb = names
                    .defaults
                    .values()
                    .copied()
                    .fold(FeatBits::EMPTY, FeatBits::union);
                for a in atoms {
                    let bits = *names
                        .atoms
                        .get(a)
                        .ok_or_else(|| LowerError::UnknownName(a.clone()))?;
                    let mask = *names.masks.get(a).unwrap_or(&bits);
                    fb = fb.set_field(mask, bits);
                }
                env.inv.register(sym, fb);
            }
            Decl::Class { name, members } => {
                let ids = members.iter().map(|m| env.syms.intern(m)).collect();
                classes.insert(name.clone(), ids);
            }
            Decl::Parse { .. } => {} // 第二輪(classes 齊備後)處理
            Decl::Prosody { chain } => {
                for name in chain {
                    if env.domains.by_name(name).is_none() {
                        env.domains.register_named(name); // 自定域(I14)
                    }
                }
            }
            Decl::Melody {
                name,
                values,
                anchor,
            } => {
                let tname = env.syms.intern(name);
                let vals: Vec<ValId> = values.iter().map(|v| env.vals.intern(v)).collect();
                let lvl = level_of(anchor)
                    .or_else(|| env.domains.by_name(anchor))
                    .ok_or_else(|| LowerError::BadAnchor(anchor.clone()))?;
                tiers.push(MelodyTier::new(tname, lvl, vals));
            }
        }
    }

    // Lexurgy permits literal symbols without an explicit `Symbol` declaration. Register
    // those as opaque segments with feature defaults, after explicit symbols so they never
    // steal feature-bundle precedence. This is intentionally limited to segmental rules;
    // named values inside Scan blocks belong to melody tiers instead.
    let default_features = names
        .defaults
        .values()
        .copied()
        .fold(FeatBits::EMPTY, FeatBits::union);
    for class in classes.values() {
        for &symbol in class {
            if env.inv.feats_of(symbol).is_none() {
                env.inv.register(symbol, default_features);
            }
        }
    }
    let mut opaque_literals = Vec::new();
    let all_segmental_rules = file
        .deromanizer
        .iter()
        .chain(file.rules.iter())
        .chain(file.romanizer.iter())
        .filter(|rule| rule.scan.is_none());
    for rule in all_segmental_rules {
        for statement in rule.body.statements() {
            if let Stmt::TierEdit {
                env: Some(environment),
                ..
            } = statement
            {
                for branch in environment.positive.iter().chain(&environment.negative) {
                    for side in [&branch.sides.pre, &branch.sides.post]
                        .into_iter()
                        .flatten()
                    {
                        collect_pattern_literals(side, &mut opaque_literals);
                    }
                }
            }
            if let Stmt::Rewrite {
                from,
                to,
                env: environment,
            } = statement
            {
                collect_alternative_literals(from, &mut opaque_literals);
                collect_alternative_literals(to, &mut opaque_literals);
                if let Some(environment) = environment {
                    collect_environment_literals(environment, &mut opaque_literals);
                }
            }
        }
    }
    for name in opaque_literals {
        register_opaque_literal_parts(&mut env, &name, default_features);
    }

    // Lexurgy 通常以 `[vowel]` feature filter 表示元音，不另宣告 `Class vowel`。
    // 造詞器仍需要 nucleus 集，因此在無顯式 class 時由 inventory 合成。
    if !classes.contains_key("vowel") {
        if let Some(&vowel) = names.atoms.get("vowel") {
            let members = (0..env.syms.len() as u32)
                .map(SymId)
                .filter(|&sym| env.inv.feats_of(sym).is_some_and(|f| f.contains(vowel)))
                .collect::<Vec<_>>();
            if !members.is_empty() {
                classes.insert("vowel".to_owned(), members);
            }
        }
    }

    // 旋律值 → (tier, val) 反查
    let find_val = |env: &Env, tiers: &[MelodyTier], name: &str| -> Option<(SymId, ValId)> {
        let vid = tiers.iter().find_map(|t| {
            t.alphabet
                .iter()
                .copied()
                .find(|v| env.vals.resolve(*v) == Some(name))
        })?;
        let tier = tiers
            .iter()
            .find(|t| t.alphabet.contains(&vid))
            .map(|t| t.name)?;
        Some((tier, vid))
    };
    let find_tier = |env: &Env, tiers: &[MelodyTier], name: &str| -> Option<SymId> {
        tiers
            .iter()
            .map(|t| t.name)
            .find(|&t| env.syms.resolve(t) == Some(name))
    };

    // 矩陣 → (合併位集, [(mask, value)] 逐原子)
    let matrix_bits = |names: &FeatNames,
                       atoms: &[String]|
     -> Result<(FeatBits, Vec<(FeatBits, FeatBits)>), LowerError> {
        let mut all = FeatBits::EMPTY;
        let mut subs = Vec::new();
        for a in atoms {
            let bits = *names
                .atoms
                .get(a)
                .ok_or_else(|| LowerError::UnknownName(a.clone()))?;
            let mask = *names.masks.get(a).unwrap_or(&bits);
            all = all.union(bits);
            subs.push((mask, bits));
        }
        Ok((all, subs))
    };

    // ── 規則 ──
    let mut deromanizer_rules = Vec::new();
    let mut rules = Vec::new();
    let mut romanizer_rules = Vec::new();

    #[derive(Clone, Copy)]
    enum RuleSection {
        Deromanizer,
        Main,
        Romanizer,
    }
    let sections = file
        .deromanizer
        .iter()
        .map(|r| (RuleSection::Deromanizer, r))
        .chain(file.rules.iter().map(|r| (RuleSection::Main, r)))
        .chain(file.romanizer.iter().map(|r| (RuleSection::Romanizer, r)));
    macro_rules! push_rule {
        ($section:expr, $rule:expr) => {
            match $section {
                RuleSection::Deromanizer => deromanizer_rules.push($rule),
                RuleSection::Main => rules.push($rule),
                RuleSection::Romanizer => romanizer_rules.push($rule),
            }
        };
    }
    for (rule_section, r) in sections {
        let unsupported = |what: &str| LowerError::Unsupported {
            rule: r.name.clone(),
            what: what.to_owned(),
        };
        // Scan 塊:塊內每條語句各為一條規則(各自 commit)
        if let Some(head) = &r.scan {
            let tier = find_tier(&env, &tiers, &head.tier)
                .ok_or_else(|| LowerError::UnknownName(head.tier.clone()))?;
            let along = level_of(&head.along)
                .or_else(|| env.domains.by_name(&head.along))
                .ok_or_else(|| LowerError::BadAnchor(head.along.clone()))?;
            if let Some(wb) = &head.within {
                if wb != "pword" {
                    return Err(unsupported("Scan within other than pword"));
                }
            }
            let dir = match head.from.as_deref() {
                None | Some("left") => ScanDir::FromLeft,
                Some("right") => ScanDir::FromRight,
                Some(o) => return Err(unsupported(&format!("Scan from {o:?}"))),
            };
            let over = match head.over.as_deref() {
                None | Some("linked-only") => Enumerate::LinkedOnly,
                Some("all") => Enumerate::All,
                Some(o) => return Err(unsupported(&format!("Scan over {o:?}"))),
            };
            for (k, st) in r.body.statements().enumerate() {
                let lowered = match st {
                    Stmt::ScanAssociate {
                        val,
                        target,
                        ordinal,
                    } => {
                        let (vt, vid) = find_val(&env, &tiers, val)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(val.clone()))?;
                        if vt != tier {
                            return Err(unsupported("scan associate value not in tier"));
                        }
                        let has_empty = target.0.iter().any(|e| matches!(e, Element::Empty));
                        let sel = match (ordinal, has_empty) {
                            (Some(OrdinalAst::Nth(n)), false) => TickSel::Nth(*n),
                            (Some(OrdinalAst::First), true) | (None, true) => TickSel::FirstEmpty,
                            _ => return Err(unsupported("scan associate target form")),
                        };
                        LoweredStmt::ScanAssoc {
                            tier,
                            along,
                            dir,
                            over,
                            val: vid,
                            sel,
                        }
                    }
                    Stmt::Rewrite { from, to, env: e } => {
                        let single = |sel: &Selector| -> Option<String> {
                            match sel.0.as_slice() {
                                [Element::Named(n)] => Some(n.clone()),
                                _ => None,
                            }
                        };
                        let f = single(
                            single_selector(from)
                                .ok_or_else(|| unsupported("scan rewrite from"))?,
                        )
                        .ok_or_else(|| unsupported("scan rewrite from"))?;
                        let t2 = single(
                            single_selector(to).ok_or_else(|| unsupported("scan rewrite to"))?,
                        )
                        .ok_or_else(|| unsupported("scan rewrite to"))?;
                        let (ft, fv) = find_val(&env, &tiers, &f)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(f.clone()))?;
                        let (_, tv) = find_val(&env, &tiers, &t2)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(t2.clone()))?;
                        if ft != tier {
                            return Err(unsupported("scan rewrite tier mismatch"));
                        }
                        let pre = match e {
                            None => None,
                            Some(RuleEnv { positive, negative })
                                if negative.is_empty() && positive.len() == 1 =>
                            {
                                let branch = &positive[0];
                                let p = branch
                                    .pre
                                    .as_ref()
                                    .filter(|_| branch.post.is_none())
                                    .ok_or_else(|| unsupported("scan env form"))?;
                                let [term] = p.0.as_slice() else {
                                    return Err(unsupported("scan env form"));
                                };
                                let pn = single(&term.selector)
                                    .ok_or_else(|| unsupported("scan env form"))?;
                                Some(
                                    find_val(&env, &tiers, &pn)
                                        .ok_or_else(|| LowerError::UnknownMelodyValue(pn.clone()))?
                                        .1,
                                )
                            }
                            Some(_) => return Err(unsupported("scan env shape")),
                        };
                        LoweredStmt::ScanValueRewrite {
                            tier,
                            along,
                            dir,
                            over,
                            from: fv,
                            to: tv,
                            pre,
                        }
                    }
                    other => return Err(unsupported(&format!("in Scan block: {other:?}"))),
                };
                push_rule!(
                    rule_section,
                    LoweredRule {
                        name: format!("{}#{}", r.name, k + 1),
                        stage: Stage::default(),
                        propagate: false,
                        body: RuleBlock::first(vec![lowered]),
                    }
                );
            }
            continue;
        }
        let mut declared_stage = None;
        for statement in r.body.statements() {
            let Stmt::Stage(level) = statement else {
                continue;
            };
            let next = match level.as_str() {
                "stem" => Stage::Stem,
                "word" => Stage::Word,
                "phrase" => Stage::Phrase,
                other => return Err(LowerError::BadStage(other.to_owned())),
            };
            if declared_stage.is_some_and(|stage| stage != next) {
                return Err(unsupported("conflicting stage markers in one rule block"));
            }
            declared_stage = Some(next);
        }
        let stage = declared_stage.unwrap_or_default();
        let rule_filter = r
            .filter
            .as_ref()
            .map(|selector| lower_predicate(&env, &names, &classes, selector, &r.name))
            .transpose()?;
        let mut lower_leaf = |source_statements: &[Stmt]| {
            let mut stmts = Vec::new();
            let mut sequence_expressions = Vec::new();
            for s in source_statements {
                match s {
                    Stmt::Stage(_) => {}
                    Stmt::Insert { val, near, env: e } => {
                        let (tier, vid) = find_val(&env, &tiers, val)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(val.clone()))?;
                        if let Some(n) = near {
                            let anchor = tiers.iter().find(|t| t.name == tier).map(|t| t.anchor);
                            if level_of(n) != anchor {
                                return Err(unsupported("`near` level differing from tier anchor"));
                            }
                        }
                        // 環境:`/ onset&[矩陣] _`(Onset 探測)或 `/ [矩陣] _`(錨點內容探測)
                        let mut test = FeatBits::EMPTY;
                        let mut probe = InsertProbe::AnchorContent;
                        match e {
                            None => {}
                            Some(RuleEnv { positive, negative })
                                if negative.is_empty() && positive.len() == 1 =>
                            {
                                let branch = &positive[0];
                                let pre = branch
                                    .pre
                                    .as_ref()
                                    .filter(|_| branch.post.is_none())
                                    .ok_or_else(|| unsupported("insert env shape"))?;
                                let [term] = pre.0.as_slice() else {
                                    return Err(unsupported("insert env shape"));
                                };
                                if term.repeat != Repeat::ONE {
                                    return Err(unsupported("insert env repeater"));
                                }
                                for el in &term.selector.0 {
                                    match el {
                                        Element::Named(n) if n == "onset" => {
                                            probe = InsertProbe::Onset
                                        }
                                        Element::Matrix(atoms) => {
                                            test = test.union(matrix_bits(&names, atoms)?.0)
                                        }
                                        other => {
                                            return Err(unsupported(&format!(
                                                "insert env element {other:?}"
                                            )))
                                        }
                                    }
                                }
                            }
                            Some(_) => return Err(unsupported("insert env shape")),
                        }
                        stmts.push(LoweredStmt::InsertFloatingNear {
                            tier,
                            val: vid,
                            test,
                            probe,
                        });
                    }
                    Stmt::Dock {
                        sel,
                        strategy,
                        tiebreak,
                    } => {
                        // sel 必須形如 `tier&floating`
                        let mut tier = None;
                        for el in &sel.0 {
                            match el {
                                Element::Named(n) => {
                                    tier = find_tier(&env, &tiers, n);
                                }
                                Element::Floating => {}
                                other => {
                                    return Err(unsupported(&format!("dock selector {other:?}")))
                                }
                            }
                        }
                        let tier = tier.ok_or_else(|| unsupported("dock without tier name"))?;
                        let pick = match strategy.as_str() {
                            "nearest" => Pick::Nearest,
                            "leftmost" => Pick::Leftmost,
                            "rightmost" => Pick::Rightmost,
                            other => return Err(unsupported(&format!("strategy {other:?}"))), // 自定義註冊:步驟 5+
                        };
                        let tb = match tiebreak.as_deref() {
                            None | Some("prefer-left") => TieBreak::PreferLeft,
                            Some("prefer-right") => TieBreak::PreferRight,
                            Some(other) => return Err(unsupported(&format!("tiebreak {other:?}"))),
                        };
                        stmts.push(LoweredStmt::Dock {
                            tier,
                            strategy: Strategy { pick, tiebreak: tb },
                        });
                    }
                    Stmt::Fill { tier, val, within } => {
                        if let Some(wb) = within {
                            if wb != "pword" {
                                return Err(unsupported("fill within other than pword"));
                            }
                        }
                        let t = find_tier(&env, &tiers, tier)
                            .ok_or_else(|| LowerError::UnknownName(tier.clone()))?;
                        let (vt, vid) = find_val(&env, &tiers, val)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(val.clone()))?;
                        if vt != t {
                            return Err(unsupported("fill value not in tier alphabet"));
                        }
                        stmts.push(LoweredStmt::Fill { tier: t, val: vid });
                    }
                    Stmt::TierEdit {
                        target,
                        edit,
                        env: context,
                    } => {
                        let (tier, val, floating) =
                            lower_tier_target(&env, &tiers, target, &r.name)?;
                        let edit = match edit {
                            TierEdit::Delete => TierEdit::Delete,
                            TierEdit::Delink => TierEdit::Delink,
                            TierEdit::Replace(to) => {
                                TierEdit::Replace(resolve_value_in_tier(&env, &tiers, tier, to)?)
                            }
                        };
                        let context = lower_tier_context(
                            &env,
                            &names,
                            &classes,
                            &tiers,
                            tier,
                            context.as_ref(),
                            rule_filter.as_ref(),
                            &r.name,
                        )?;
                        stmts.push(LoweredStmt::TierEdit(TierEditRule {
                            tier,
                            val,
                            floating,
                            edit,
                            context,
                        }));
                    }
                    Stmt::MergeAdjacentEqual => {
                        // M0:單 tier 檔案;多 tier 時需受詞消歧(D26),暫取唯一 tier
                        let t = tiers
                            .first()
                            .map(|t| t.name)
                            .ok_or_else(|| unsupported("merge without any melody tier"))?;
                        if tiers.len() > 1 {
                            return Err(unsupported("merge with multiple tiers (needs selector)"));
                        }
                        stmts.push(LoweredStmt::MergeAdjacentEqual { tier: t });
                    }
                    Stmt::Reparse { level } => {
                        // Moras and syllables are parsed together (weight by
                        // position reads the syllable), so either level
                        // rebuilds both.
                        if !matches!(level.as_str(), "mora" | "syllable") {
                            return Err(unsupported(&format!("reparse {level}")));
                        }
                        stmts.push(LoweredStmt::Reparse);
                    }
                    Stmt::Spread {
                        val,
                        ward,
                        blocked_by,
                        within,
                        through,
                        on_conflict,
                    } => {
                        let (tier, vid) = find_val(&env, &tiers, val)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(val.clone()))?;
                        let ward = ward_of(ward).ok_or_else(|| unsupported("spread ward"))?;
                        let blocked = match blocked_by {
                            None => None,
                            Some(sel) => match sel.0.as_slice() {
                                [Element::Matrix(atoms)] => Some(matrix_bits(&names, atoms)?.0),
                                other => return Err(unsupported(&format!("blocked-by {other:?}"))),
                            },
                        };
                        let within = match within.as_deref() {
                            None | Some("pword") => Domain::Pword,
                            Some("stem") => Domain::Stem,
                            Some(other) => return Err(unsupported(&format!("within {other:?}"))),
                        };
                        let on_conflict = match on_conflict.as_deref() {
                            None | Some("stop") => OnConflict::Stop,
                            Some(v) => {
                                let (vt, vv) = find_val(&env, &tiers, v)
                                    .ok_or_else(|| LowerError::UnknownMelodyValue(v.to_owned()))?;
                                if vt != tier {
                                    return Err(unsupported("on-conflict value not in tier"));
                                }
                                OnConflict::Value(vv)
                            }
                        };
                        stmts.push(LoweredStmt::Spread {
                            tier,
                            val: vid,
                            ward,
                            blocked_by: blocked,
                            within,
                            through: *through,
                            on_conflict,
                        });
                    }
                    Stmt::Shift { n, unit, ward } => {
                        let t = tiers
                            .first()
                            .ok_or_else(|| unsupported("shift without tier"))?;
                        if tiers.len() > 1 {
                            return Err(unsupported("shift with multiple tiers (needs selector)"));
                        }
                        if level_of(unit) != Some(t.anchor) {
                            return Err(unsupported("shift unit differing from tier anchor"));
                        }
                        let ward = match ward_of(ward) {
                            Some(w @ (Ward::Leftward | Ward::Rightward)) => w,
                            _ => return Err(unsupported("shift ward (leftward|rightward only)")),
                        };
                        stmts.push(LoweredStmt::Shift {
                            tier: t.name,
                            n: *n,
                            ward,
                        });
                    }
                    Stmt::Dominate { sel, target, ward } => {
                        // sel 形:`<level>&empty`
                        let mut lvl = None;
                        let mut saw_empty = false;
                        for el in &sel.0 {
                            match el {
                                Element::LevelRef(l) => lvl = level_of(l),
                                Element::Named(n) if n == "empty" => saw_empty = true,
                                other => {
                                    return Err(unsupported(&format!(
                                        "dominate selector {other:?}"
                                    )))
                                }
                            }
                        }
                        let level = lvl.ok_or_else(|| unsupported("dominate without <level>"))?;
                        if !saw_empty {
                            return Err(unsupported("dominate without &empty (M0 repair form)"));
                        }
                        // target 形:`@class`
                        let class = match target.0.as_slice() {
                            [Element::ClassRef(c)] => classes
                                .get(c)
                                .cloned()
                                .ok_or_else(|| LowerError::UnknownName(c.clone()))?,
                            other => {
                                return Err(unsupported(&format!("dominate target {other:?}")))
                            }
                        };
                        let ward = match ward_of(ward) {
                            Some(w @ (Ward::Leftward | Ward::Rightward)) => w,
                            _ => {
                                return Err(unsupported("dominate ward (leftward|rightward only)"))
                            }
                        };
                        stmts.push(LoweredStmt::DominateEmpty { level, class, ward });
                    }
                    Stmt::ScanAssociate { .. } => {
                        return Err(unsupported(
                            "associate with ordinal outside Scan block (D16)",
                        ))
                    }
                    Stmt::Rewrite { from, to, env: e } => {
                        let pairs: Vec<(&Pattern, &Pattern)> = if from.0.len() == to.0.len() {
                            from.0.iter().zip(&to.0).collect()
                        } else if to.0.len() == 1 {
                            from.0.iter().map(|input| (input, &to.0[0])).collect()
                        } else {
                            return Err(unsupported("mismatched rewrite alternative counts"));
                        };
                        let seq_env =
                            lower_seq_env(&env, &tiers, &names, &classes, e.as_ref(), &r.name)?;
                        let mut alternatives = Vec::new();
                        for (input, output) in pairs {
                            let input =
                                lower_seq_pattern(&env, &tiers, &names, &classes, input, &r.name)?;
                            // Boundaries assert something about a position, so
                            // they only mean anything relative to the target —
                            // i.e. in the environment, where the side they sit
                            // on picks the domain end they refer to.
                            if let Some(name) =
                                input.0.iter().find_map(|term| term.kind.boundary_name())
                            {
                                return Err(LowerError::Unsupported {
                                    rule: r.name.clone(),
                                    what: format!(
                                        "boundary {name} in rewrite input \
                                         (write it in the environment)"
                                    ),
                                });
                            }
                            let output = lower_seq_output(&env, &tiers, &names, output, &r.name)?;
                            if input.0.len() != output.len() {
                                let has_empty =
                                    input.0.iter().any(|t| matches!(t.kind, SeqTermKind::Empty));
                                let what = if has_empty && output.len() > input.0.len() {
                                    format!(
                                        "input has {} element(s) but output has {}; \
                                         to insert multiple segments, write them as one \
                                         token (e.g. `* => er`, not `* => e r`)",
                                        input.0.len(),
                                        output.len(),
                                    )
                                } else {
                                    format!(
                                        "input has {} element(s) but output has {} \
                                         — both sides of `=>` must have equal length",
                                        input.0.len(),
                                        output.len(),
                                    )
                                };
                                return Err(LowerError::InvalidRewrite {
                                    rule: r.name.clone(),
                                    what,
                                });
                            }
                            if rule_filter.is_some()
                                && input
                                    .0
                                    .iter()
                                    .any(|term| matches!(term.kind, SeqTermKind::Literal(_)))
                            {
                                return Err(unsupported(
                                    "multi-segment literal in filtered rule input",
                                ));
                            }
                            if input.0.iter().zip(&output).any(|(term, out)| {
                                matches!(term.kind, SeqTermKind::Empty)
                                    && matches!(out, SeqOut::Subs(_))
                            }) {
                                return Err(unsupported(
                                    "feature matrix output paired with an empty element                                      (nothing to modify)",
                                ));
                            }
                            check_captures(&input, &output, &seq_env, &r.name)?;
                            alternatives.push(SeqRewriteClause {
                                input,
                                output,
                                env: seq_env.clone(),
                            });
                        }
                        sequence_expressions.push(SeqRewriteExpression { alternatives });
                    }
                }
            }
            if !sequence_expressions.is_empty() {
                stmts.push(LoweredStmt::SequenceRewrite {
                    expressions: sequence_expressions,
                    filter: rule_filter.clone(),
                });
            }
            if stmts.is_empty() {
                return Err(unsupported("block contains no executable expressions"));
            }
            Ok(stmts)
        };
        let body = r.body.try_map(&mut lower_leaf)?;
        push_rule!(
            rule_section,
            LoweredRule {
                name: r.name.clone(),
                stage,
                propagate: r.propagate,
                body,
            }
        );
    }

    // ── Parse 宣告(D24 子集;需 classes 已齊)──
    let mut parse_cfg: Option<ParseCfg> = None;
    for d in &file.decls {
        let Decl::Parse { level, alts } = d else {
            continue;
        };
        let cfg = parse_cfg.get_or_insert_with(ParseCfg::default);
        let cls = |name: &str| -> Result<Vec<SymId>, LowerError> {
            classes
                .get(name)
                .cloned()
                .ok_or_else(|| LowerError::UnknownName(name.to_owned()))
        };
        match level.as_str() {
            "mora" => {
                // 子集:`@V` 與 `@V :: @X`(後者 = WBP)
                for alt in alts {
                    match alt.as_slice() {
                        [n] => cfg.nucleus = cls(&n.class)?,
                        [n, c] => {
                            cfg.nucleus = cls(&n.class)?;
                            cfg.wbp_coda = Some(cls(&c.class)?);
                        }
                        _ => {
                            return Err(LowerError::Unsupported {
                                rule: "Parse mora".into(),
                                what: "alternative with >2 terms".into(),
                            })
                        }
                    }
                }
            }
            "syllable" => {
                // 子集:單一擇一 `@ons? :: @nuc :: @coda?`(1–3 項)
                let alt = &alts[0];
                match alt.as_slice() {
                    [n] => cfg.nucleus = cls(&n.class)?,
                    [o, n] => {
                        cfg.onset = Some(cls(&o.class)?);
                        cfg.nucleus = cls(&n.class)?;
                    }
                    [o, n, c] => {
                        cfg.onset = Some(cls(&o.class)?);
                        cfg.nucleus = cls(&n.class)?;
                        cfg.coda = Some(cls(&c.class)?);
                    }
                    _ => {
                        return Err(LowerError::Unsupported {
                            rule: "Parse syllable".into(),
                            what: "more than 3 terms".into(),
                        })
                    }
                }
            }
            other => {
                return Err(LowerError::Unsupported {
                    rule: format!("Parse {other}"),
                    what: "level not in M0 subset (mora|syllable)".into(),
                })
            }
        }
    }

    // ── Spell-out 區塊(C10)──
    let spellout = match &file.spellout {
        None => None,
        Some(sp) => {
            let mut spec = SpelloutSpec::default();
            for name in &sp.order {
                spec.order.push(
                    find_tier(&env, &tiers, name)
                        .ok_or_else(|| LowerError::UnknownName(name.clone()))?,
                );
            }
            for (tname, v) in &sp.empty {
                let t = find_tier(&env, &tiers, tname)
                    .ok_or_else(|| LowerError::UnknownName(tname.clone()))?;
                let val = if v == "bare" {
                    None
                } else {
                    Some(
                        find_val(&env, &tiers, v)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(v.clone()))?
                            .1,
                    )
                };
                spec.empty.push((t, val));
            }
            spec.floating = match sp.floating.as_deref() {
                None | Some("drop") => FloatingPolicy::Drop,
                Some("error") => FloatingPolicy::Error,
                Some(o) => {
                    return Err(LowerError::Unsupported {
                        rule: "Spell-out".into(),
                        what: format!("floating policy {o:?}"),
                    })
                }
            };
            for (tname, vals, surf) in &sp.contour {
                let t = find_tier(&env, &tiers, tname)
                    .ok_or_else(|| LowerError::UnknownName(tname.clone()))?;
                let mut vids = Vec::new();
                for v in vals {
                    vids.push(
                        find_val(&env, &tiers, v)
                            .ok_or_else(|| LowerError::UnknownMelodyValue(v.clone()))?
                            .1,
                    );
                }
                spec.contour.push((t, vids, surf.clone()));
            }
            Some(spec)
        }
    };

    Ok(Program {
        env,
        tiers,
        deromanizer: deromanizer_rules,
        rules,
        romanizer: romanizer_rules,
        classes,
        spellout,
        parse_cfg,
    })
}
