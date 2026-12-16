//! 型別化 AST(parser 產物;名稱尚未解析——lowering 才把字串換成 id/bits)。
//!
//! 宣告貼合 Lexurgy 形(`Feature`/`Symbol`/`Class`;M0 §4 沿用欄);
//! `Melody` 為本 DSL 擴充。規則 = 具名 + 語句序列(語法規格 §5–§6、§11)。

/// 頂層宣告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decl {
    /// `Feature voice(+voice, -voice)` / `Feature place(labial, alveolar)`
    Feature { name: String, values: Vec<String> },
    /// `Symbol p [-voice]`;矩陣可省(無特徵符號)。
    Symbol { name: String, atoms: Vec<String> },
    /// `Class vowel {a, e}`
    Class { name: String, members: Vec<String> },
    /// `Prosody mora < syllable < foot < pword`(鏈中未知名 → 註冊自定域,I14)
    Prosody { chain: Vec<String> },
    /// `Parse mora: @vowel | @vowel :: @cons`(WBP)/ `Parse syllable: @cons? :: @vowel :: @cons?`
    Parse {
        level: String,
        /// 擇一(`|`)→ 各為 `::` 分節的 term 序列。
        alts: Vec<Vec<ParseTerm>>,
    },
    /// `Melody tone {H, M, L} anchor mora`
    Melody {
        name: String,
        values: Vec<String>,
        anchor: String,
    },
}

/// Parse pattern 的一個 term(`@class` + 可選 `?`;D24 有限 pattern language 子集)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseTerm {
    pub class: String,
    pub optional: bool,
}

/// selector 的 element(D15:一切皆 element,`&` 交集)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    /// `[+voice -nasal]`:原子以值名列出(`+voice`、`labial`)。
    Matrix(Vec<String>),
    /// 識別字 element:類名/層名/tier 名/旋律值/文字音段——lowering 依宣告消歧。
    Named(String),
    /// `@vowel`(類別引用)
    ClassRef(String),
    /// `<mora>`(韻律層引用)
    LevelRef(String),
    /// Qualified melody value in a tier-edit environment.
    TierValue { tier: String, value: String },
    /// `floating`
    Floating,
    /// `Ø`(零特徵)
    Empty,
    /// `#`(詞界)
    Boundary,
    /// `##`: an actual seam between two prosodic words.
    InterWordBoundary,
    /// `+`: an explicit stem-domain seam.
    StemBoundary,
    /// `||`: the outer edge of the current phonological phrase.
    PhraseBoundary,
    /// `.`(音節界;僅環境內)
    SylBoundary,
    /// `*`(刪除;僅改寫輸出側)
    Star,
    /// `%1` / `%1<tone, nasal>`:capture 引用。
    CaptureRef { id: u32, tiers: Vec<String> },
}

/// `X%1` 或 `(…)%1`:capture 收在帶它的 term 上,涵蓋往左 `terms` 個 term。
/// `grouped` 記錄是否以括號寫成,`[cons]+%1` 這種裸寫在 lowering 報錯。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureClose {
    pub id: u32,
    pub terms: usize,
    pub grouped: bool,
}

/// selector = element (`&` element)*(序數尾槽步驟 6 才需要)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector(pub Vec<Element>);

/// 序列 pattern 的重複範圍。`max=None` 表示無上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeat {
    pub min: usize,
    pub max: Option<usize>,
}

impl Repeat {
    pub const ONE: Self = Self {
        min: 1,
        max: Some(1),
    };
    pub const OPTIONAL: Self = Self {
        min: 0,
        max: Some(1),
    };
    pub const ZERO_OR_MORE: Self = Self { min: 0, max: None };
    pub const ONE_OR_MORE: Self = Self { min: 1, max: None };
}

/// pattern 中一個會消耗音段（或斷言邊界）的項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternTerm {
    pub selector: Selector,
    pub repeat: Repeat,
    pub captures: Vec<CaptureClose>,
}

/// 一個 pattern alternative；空白分隔的 term 是序列。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pattern(pub Vec<PatternTerm>);

/// `{a, e}` 這類 alternatives。沒有大括號時只有一個 alternative。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatternAlternatives(pub Vec<Pattern>);

/// 規則環境的一個分支；左右都是可變長 pattern。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvBranch {
    pub pre: Option<Pattern>,
    pub post: Option<Pattern>,
}

/// 規則環境 `/ positive // negative`；兩側皆可用 `{...}` 列出分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEnv<B = EnvBranch> {
    pub positive: Vec<B>,
    pub negative: Vec<B>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierEnvBranch {
    pub sides: EnvBranch,
    /// A direct association on the target anchor, as in `_~H` or `_~<register>D`.
    pub linked: Option<(Option<String>, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierEdit<V> {
    Delete,
    Delink,
    Replace(V),
}

/// A tier name, a bare melody value, or a value qualified by its tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierEditTarget {
    pub tier: Option<String>,
    pub name: String,
    pub floating: bool,
}

/// 規則內語句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    /// `stage: stem|word|phrase`(P3/I14;預設 word)
    Stage(String),
    /// `insert <值> floating [near <層>] [/ env]`
    Insert {
        val: String,
        near: Option<String>,
        env: Option<RuleEnv>,
    },
    /// `dock <sel> strategy <名> [prefer-left|prefer-right]`
    Dock {
        sel: Selector,
        strategy: String,
        tiebreak: Option<String>,
    },
    /// `fill <tier> Ø => <值> [within <疆界>]`
    Fill {
        tier: String,
        val: String,
        within: Option<String>,
    },
    /// Edit a melody node or its selected associations in the given environment.
    TierEdit {
        target: TierEditTarget,
        edit: TierEdit<String>,
        env: Option<RuleEnv<TierEnvBranch>>,
    },
    /// `merge adjacent-equal`
    MergeAdjacentEqual,
    /// `reparse mora|syllable`:立即依 Parse 宣告重剖(D23 顯式形)
    Reparse { level: String },
    /// `spread <值> <方向> [blocked-by <sel>] [within <單位>] [through] [on-conflict <值|stop>]`
    Spread {
        val: String,
        ward: String,
        blocked_by: Option<Selector>,
        within: Option<String>,
        through: bool,
        on_conflict: Option<String>,
    },
    /// `shift <n> <軌道單位> <方向>`
    Shift { n: u32, unit: String, ward: String },
    /// `dominate <sel> -> <sel> <方向>`(結構修復)
    Dominate {
        sel: Selector,
        target: Selector,
        ward: String,
    },
    /// Scan 塊內:`associate <值> -> <目標>[序數]`(D16)
    ScanAssociate {
        val: String,
        target: Selector,
        ordinal: Option<OrdinalAst>,
    },
    /// 音段 rewrite:`<sel> => <sel|*> [/ env]`(貼合 Lexurgy);Scan 塊內同形 = 值改寫
    Rewrite {
        from: PatternAlternatives,
        to: PatternAlternatives,
        env: Option<RuleEnv>,
    },
}

/// Scan 塊頭(D3 三道鎖)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanHead {
    pub tier: String,
    pub along: String,
    pub within: Option<String>,
    pub from: Option<String>,
    pub over: Option<String>,
}

/// 序數尾槽(D16;僅 Scan 內)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrdinalAst {
    Nth(u32),
    First,
}

/// Lexurgy-compatible rule-block IR.
///
/// Ordinary expressions form a `Simultaneous` leaf. `Then:` and `Else:` build
/// `Sequential` and `FirstMatching` nodes respectively; unparenthesized source
/// may not mix those two node kinds. `Propagate` modifies the block immediately
/// following a boundary. Brace-grouped source is parsed recursively into this
/// shape; indentation remains presentation-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleBlock<T> {
    Simultaneous(Vec<T>),
    Sequential(Vec<RuleBlock<T>>),
    FirstMatching(Vec<RuleBlock<T>>),
    Propagate(Box<RuleBlock<T>>),
}

impl<T> Default for RuleBlock<T> {
    fn default() -> Self {
        Self::Simultaneous(Vec::new())
    }
}

impl<T> RuleBlock<T> {
    pub fn first(statements: Vec<T>) -> Self {
        Self::Simultaneous(statements)
    }

    pub fn statements(&self) -> Box<dyn Iterator<Item = &T> + '_> {
        match self {
            Self::Simultaneous(statements) => Box::new(statements.iter()),
            Self::Sequential(blocks) | Self::FirstMatching(blocks) => {
                Box::new(blocks.iter().flat_map(Self::statements))
            }
            Self::Propagate(block) => block.statements(),
        }
    }

    pub fn push_statement(&mut self, statement: T) {
        match self {
            Self::Simultaneous(statements) => statements.push(statement),
            Self::Sequential(blocks) | Self::FirstMatching(blocks) => {
                if let Some(block) = blocks.last_mut() {
                    block.push_statement(statement);
                } else {
                    blocks.push(Self::first(vec![statement]));
                }
            }
            Self::Propagate(block) => block.push_statement(statement),
        }
    }

    fn following(statement: Option<T>, propagate: bool) -> Self {
        let block = Self::first(statement.into_iter().collect());
        if propagate {
            Self::Propagate(Box::new(block))
        } else {
            block
        }
    }

    /// Start a `Then:` step. Returns false for an empty predecessor or a flat
    /// `Then:`/`Else:` mixture.
    pub fn start_then(&mut self, inline: Option<T>, propagate: bool) -> bool {
        match self {
            Self::Simultaneous(statements) if !statements.is_empty() => {
                let first = Self::Simultaneous(std::mem::take(statements));
                *self = Self::Sequential(vec![first, Self::following(inline, propagate)]);
                true
            }
            Self::Sequential(blocks) if blocks.last().is_some_and(RuleBlock::is_well_formed) => {
                blocks.push(Self::following(inline, propagate));
                true
            }
            _ => false,
        }
    }

    /// Start an `Else:` alternative. Returns false for an empty predecessor or
    /// a flat `Then:`/`Else:` mixture.
    pub fn start_else(&mut self, inline: Option<T>, propagate: bool) -> bool {
        match self {
            Self::Simultaneous(statements) if !statements.is_empty() => {
                let first = Self::Simultaneous(std::mem::take(statements));
                *self = Self::FirstMatching(vec![first, Self::following(inline, propagate)]);
                true
            }
            Self::FirstMatching(blocks) if blocks.last().is_some_and(RuleBlock::is_well_formed) => {
                blocks.push(Self::following(inline, propagate));
                true
            }
            _ => false,
        }
    }

    pub fn is_well_formed(&self) -> bool {
        match self {
            Self::Simultaneous(statements) => !statements.is_empty(),
            Self::Sequential(blocks) | Self::FirstMatching(blocks) => {
                blocks.len() >= 2 && blocks.iter().all(Self::is_well_formed)
            }
            Self::Propagate(block) => block.is_well_formed(),
        }
    }

    pub fn try_map<U, E>(
        &self,
        map_leaf: &mut impl FnMut(&[T]) -> Result<Vec<U>, E>,
    ) -> Result<RuleBlock<U>, E> {
        match self {
            Self::Simultaneous(statements) => map_leaf(statements).map(RuleBlock::Simultaneous),
            Self::Sequential(blocks) => blocks
                .iter()
                .map(|block| block.try_map(map_leaf))
                .collect::<Result<Vec<_>, _>>()
                .map(RuleBlock::Sequential),
            Self::FirstMatching(blocks) => blocks
                .iter()
                .map(|block| block.try_map(map_leaf))
                .collect::<Result<Vec<_>, _>>()
                .map(RuleBlock::FirstMatching),
            Self::Propagate(block) => block
                .try_map(map_leaf)
                .map(|block| RuleBlock::Propagate(Box::new(block))),
        }
    }
}

/// 具名規則(`scan` 有值 = Scan 塊;塊內每條語句各為一條規則)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleAst {
    pub name: String,
    pub scan: Option<ScanHead>,
    /// Lexurgy-compatible rule filter (`rule [vowel]:`)。
    pub filter: Option<Selector>,
    /// 反覆套用到固定點；循環會是 error。
    pub propagate: bool,
    pub body: RuleBlock<Stmt>,
}

/// Spell-out 宣告區塊(C10;語意權威=執行語意 §6)。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpelloutAst {
    /// `order tone, nasal`
    pub order: Vec<String>,
    /// `empty tone => M`(值 "bare" = 不帶)
    pub empty: Vec<(String, String)>,
    /// `floating tone => drop|error`
    pub floating: Option<String>,
    /// `contour tone:{H L} => falling`
    pub contour: Vec<(String, Vec<String>, String)>,
}

/// 整個規則檔。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileAst {
    pub decls: Vec<Decl>,
    pub deromanizer: Vec<RuleAst>,
    pub rules: Vec<RuleAst>,
    pub romanizer: Vec<RuleAst>,
    pub spellout: Option<SpelloutAst>,
}
