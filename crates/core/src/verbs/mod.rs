//! verbs:具名動詞第一批(M0 步驟 3)——insert / dock / fill / merge。
//!
//! **全部組合六原語,不得另闢狀態**(M0 §1.1 原則 2):
//! - `insert_floating_near` = 環境匹配 + 原語 insert(浮游)
//! - `dock` = **條件 associate**(候選挑選一律經 `strategy::resolve`,D28)
//! - `fill` = **逐 Ø 的 insert+associate**(每個 Ø 錨點一個獨立自體段,D22)
//! - `merge_adjacent_equal` = **delete+associate**(OCP 合併,以前狀態一次判斷)
//!
//! 每個動詞實作執行語意 §1 的步驟 1–2:在**凍結** `Word` 上 Parallel Match、
//! 產出 `Vec<Action>`;步驟 3–5 由呼叫端交 `lifecycle::run`。皆為 parallel 語意
//! (執行語意 §2);無適用目標 = 空 Action 清單(B8 noop)。
//!
//! 環境選擇子在本步驟為最小內容定址(8.1 所需的 `onset&[特徵]`);
//! 一般 selector 由 DSL AST 驅動(步驟 4+),屆時本模組函數改吃 AST 參數。

use crate::lifecycle::{Action, EngineError, InsertAffinity};
use crate::primitives;
use crate::repr::feature::FeatBits;
use crate::repr::intern::{SymId, ValId};
use crate::repr::inventory::Inventory;
use crate::repr::melody::MelodyTier;
use crate::repr::prosody::AnchorRef;
use crate::repr::word::{MorphUnit, Word};
use crate::strategy::{self, Strategy};

/// 序列 matcher 的重複範圍。`max=None` 表示無上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegRepeat {
    pub min: usize,
    pub max: Option<usize>,
}

/// A contiguous segment-axis domain visible to one stage evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionScope {
    pub lo: u32,
    pub hi: u32,
}

impl ExecutionScope {
    pub fn whole(word: &Word) -> Self {
        Self {
            lo: 0,
            hi: word.skeleton.len() as u32,
        }
    }
}

/// A feature-variable reference. Identity and field are deliberately separate:
/// `[αPlace]` and `[βPlace]` bind independently, while two `[αPlace]`
/// references share one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeatureVariable {
    pub id: char,
    pub mask: FeatBits,
}

/// 一個音段 selector。`vars` 中每個變數首次命中時綁定，後續同 identity + field
/// 的引用要求同值。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegPredicate {
    pub required: FeatBits,
    pub forbidden: FeatBits,
    pub vars: Vec<FeatureVariable>,
    pub class: Option<Vec<SymId>>,
    pub pos: Option<SegPos>,
}

/// 序列 pattern 的一個 term。`Literal` 對應 Lexurgy 的單一 text element：
/// 它可一次消耗多個已解析音段，且 repeater 作用於整個 literal。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeqTermKind {
    Segment(SegPredicate),
    Literal(Vec<SymId>),
    /// Lexurgy's empty element (`*`) on the matcher side: the point between two
    /// adjacent segments. Zero width, matches everywhere, and pairs with a
    /// non-empty emitter to *insert*.
    Empty,
    /// Edge of a prosodic word (`#`).
    Boundary,
    /// Actual seam between adjacent prosodic words (`##`).
    InterWordBoundary,
    /// Seam between adjacent explicit stem domains (`+`).
    StemBoundary,
    /// Edge of the complete phrase (`||`).
    PhraseBoundary,
    SylBoundary,
    /// A capture reference (`%1`) on the matcher side: an exact copy of what the
    /// capture holds. Unbound when reached, it binds tentatively and the
    /// capture's definition must later match the same content.
    Capture(CaptureRef),
}

/// A capture reference (`%1`, `%1<tone>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRef {
    pub id: u16,
    /// Melody tiers whose linked values must also be equal (matcher side).
    pub tiers: Vec<SymId>,
}

/// A capture defined by `X%1` or `(…)%1`: it closes on the term that carries it
/// and spans `terms` consecutive terms ending there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureSpan {
    pub id: u16,
    pub terms: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqTerm {
    pub kind: SeqTermKind,
    pub repeat: SegRepeat,
    pub captures: Vec<CaptureSpan>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeqPattern(pub Vec<SeqTerm>);

impl SeqTermKind {
    /// Source spelling if this term is a structural assertion — a domain *edge*
    /// (`#`/`||`/`.`) or a *seam* between two domains (`##`/`+`). All five are
    /// zero-width: they assert something about the position rather than
    /// consuming segments, which is why they only belong in an environment.
    pub fn boundary_name(&self) -> Option<&'static str> {
        match self {
            Self::Boundary => Some("#"),
            Self::InterWordBoundary => Some("##"),
            Self::StemBoundary => Some("+"),
            Self::PhraseBoundary => Some("||"),
            Self::SylBoundary => Some("."),
            Self::Segment(_) | Self::Literal(_) | Self::Empty | Self::Capture(_) => None,
        }
    }
}

impl SeqPattern {
    /// Whether this pattern carries an empty element, i.e. whether a zero-width
    /// overall match is meaningful (an insertion) rather than a no-op.
    pub fn inserts(&self) -> bool {
        self.0
            .iter()
            .any(|term| matches!(term.kind, SeqTermKind::Empty))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqEnvBranch {
    pub pre: Option<SeqPattern>,
    pub post: Option<SeqPattern>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeqEnv {
    pub positive: Vec<SeqEnvBranch>,
    pub negative: Vec<SeqEnvBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    Constant { mask: FeatBits, value: FeatBits },
    Variable(FeatureVariable),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeqOut {
    Subs(Vec<FieldValue>),
    Symbol(SymId),
    /// 一個 Lexurgy literal emitter 解析出的多音段序列。
    Symbols(Vec<SymId>),
    Delete,
    /// `%1` on the emitter side: a copy of the captured segments, read from the
    /// frozen snapshot.
    Capture(CaptureRef),
}

/// 一個已展開 alternatives 的序列改寫 expression。`order` 由 Vec 順序決定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqRewriteClause {
    pub input: SeqPattern,
    pub output: Vec<SeqOut>,
    pub env: SeqEnv,
}

/// One source rule expression. Alternatives remain grouped so precedence is
/// expression → word position → alternative, matching Lexurgy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeqRewriteExpression {
    pub alternatives: Vec<SeqRewriteClause>,
}

// ── 唯讀導航(沿支配/聯結的條件讀取,D1 純度:只讀不寫)──

fn tier_of<'w>(w: &'w Word, tier: SymId) -> Result<&'w MelodyTier, EngineError> {
    w.tier(tier).ok_or(EngineError::TierNotFound(tier))
}

/// 音節的 onset 音段索引(I8:onset = 音節內不入任何莫拉的前緣音段)。
fn onset_segs(w: &Word, syl_idx: usize) -> Vec<u32> {
    let syl = &w.prosody.syllables[syl_idx];
    (syl.lo..syl.hi)
        .take_while(|&i| !w.prosody.moras.iter().any(|m| m.contains_idx(i)))
        .collect()
}

/// 音節內第一個莫拉的錨點索引。
fn first_mora_in(w: &Word, syl_idx: usize) -> Option<u32> {
    let syl = &w.prosody.syllables[syl_idx];
    w.prosody
        .moras
        .iter()
        .position(|m| !m.is_empty_node() && m.within(syl))
        .map(|i| i as u32)
}

/// 該 tier 錨定層上的 Ø 錨點(無任何承載者)。
fn empty_anchors(w: &Word, tier: &MelodyTier) -> Vec<u32> {
    let n = w.anchor_count(tier.anchor) as u32;
    (0..n)
        .filter(|&i| tier.bearers_of(AnchorRef::new(tier.anchor, i)).is_empty())
        .collect()
}

/// 浮游者的**原位投影**(I11):左鄰最近已聯結者的最大錨點 +1;
/// 無則右鄰最近已聯結者的最小錨點 −1(飽和);全浮游時 seq 索引即投影。
fn projected_anchor(tier: &MelodyTier, i: usize) -> u32 {
    if let Some(o) = tier.seq[i].origin {
        return o; // 原位記憶優先(I11 v2)
    }
    for j in (0..i).rev() {
        if let Some(a) = tier.seq[j].links.iter().map(|l| l.index).max() {
            return a + 1;
        }
    }
    for j in (i + 1)..tier.seq.len() {
        if let Some(a) = tier.seq[j].links.iter().map(|l| l.index).min() {
            return a.saturating_sub(1);
        }
    }
    i as u32
}

/// 維持 seq 依錨點次序的插入位置:插在第一個「最小錨點 > anchor」的已聯結者之前;
/// 無此者則追加尾端(浮游者位置中立)。避免 fill/insert 產生跨越邊(NCC)。
fn insert_pos(tier: &MelodyTier, anchor: u32) -> Option<usize> {
    tier.seq.iter().position(|a| {
        a.links
            .iter()
            .map(|l| l.index)
            .min()
            .is_some_and(|m| m > anchor)
    })
}

// ── 動詞 ──

/// insert-near 的環境探測方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertProbe {
    /// `/ onset&[test] _`:錨點所屬音節的 onset 匹配(僅 mora 錨;8.1)。
    Onset,
    /// `/ [test] _`:錨點自身內容匹配(segment 錨=該音段;mora 錨=核心音段;8.2/8.5)。
    AnchorContent,
}

/// `insert <值> floating near <錨層> / <env> _`:對每個環境匹配的錨點,
/// insert 浮游 `val` 並寫入原位記憶(I11 v2)。VerbClass::Query。
pub fn insert_floating_near(
    w: &Word,
    tier: SymId,
    val: ValId,
    test: FeatBits,
    probe: InsertProbe,
) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    let level = t.anchor;
    let mut out = Vec::new();
    match probe {
        InsertProbe::Onset => {
            for syl_idx in 0..w.prosody.syllables.len() {
                let onset_hit = onset_segs(w, syl_idx)
                    .iter()
                    .any(|&i| w.skeleton[i as usize].feats.contains(test));
                if !onset_hit {
                    continue;
                }
                let Some(mora) = first_mora_in(w, syl_idx) else {
                    continue; // 無莫拉可停靠:B8 noop
                };
                out.push(primitives::insert_floating_at(
                    tier,
                    insert_pos(t, mora),
                    val,
                    mora,
                ));
            }
        }
        InsertProbe::AnchorContent => {
            let n = w.anchor_count(level) as u32;
            for a in 0..n {
                if anchor_matches(w, level, a, test) {
                    out.push(primitives::insert_floating_at(
                        tier,
                        insert_pos(t, a),
                        val,
                        a,
                    ));
                }
            }
        }
    }
    Ok(out)
}

/// `dock <tier>&floating strategy …` = 條件 associate。
/// 一次媒合所有浮游者(parallel):每個浮游者以**原位投影**(I11)為參考,
/// 經 `strategy::resolve` 自 Ø 錨點中挑一個;多者同拍選中同一錨點 → 全部接上(D27)。
/// VerbClass::Query。
pub fn dock(w: &Word, tier: SymId, s: Strategy) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    let cands = empty_anchors(w, t);
    let mut out = Vec::new();
    for i in t.floating_indices() {
        let reference = projected_anchor(t, i);
        if let Some(c) = strategy::resolve(&cands, reference, s) {
            out.push(primitives::associate(tier, i, AnchorRef::new(t.anchor, c)));
        }
    }
    Ok(out)
}

/// `fill <tier> Ø => <值> [within pword]` = 逐 Ø 的 insert+associate(D22)。
/// 對每個 Ø 錨點建立**獨立**自體段(生成即掛),不延展。
/// M0 的 Word 即單一 pword,`within pword` 為全詞。VerbClass::Query。
pub fn fill(w: &Word, tier: SymId, val: ValId) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    Ok(empty_anchors(w, t)
        .into_iter()
        .map(|c| {
            let links = std::iter::once(AnchorRef::new(t.anchor, c)).collect();
            primitives::insert(tier, insert_pos(t, c), val, links)
        })
        .collect())
}

/// 音段 rewrite 規則的環境項(`/ pre _ post`;皆可省略)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegPat {
    /// 特徵矩陣(自然類超集測試)。
    Feats(FeatBits),
    /// 類別(符號集,`@vowel`)。
    Class(Vec<SymId>),
    /// 詞界 `#`。
    Boundary,
    /// 音節界 `.`(相鄰位置跨音節或為詞緣)。
    SylBoundary,
}

/// 音段 rewrite 規則的環境(骨架相鄰一格;語法貼合 Lexurgy 的 `/ C _ D`)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegEnv {
    pub pre: Option<SegPat>,
    pub post: Option<SegPat>,
}

/// idx_a 與 idx_a+1 之間是否為音節界(不同音節或詞緣)。
fn syl_boundary_after(w: &Word, idx: usize) -> bool {
    let a = idx as u32;
    let b = a + 1;
    if b >= w.skeleton.len() as u32 {
        return true; // 詞緣視同音節界
    }
    let syl_of = |i: u32| w.prosody.syllables.iter().position(|s| s.contains_idx(i));
    syl_of(a) != syl_of(b)
}

impl SegEnv {
    fn side_matches(w: &Word, pat: &SegPat, neighbor: Option<usize>) -> bool {
        match pat {
            SegPat::Boundary => neighbor.is_none(),
            SegPat::Feats(f) => neighbor
                .and_then(|i| w.skeleton.get(i))
                .is_some_and(|s| s.feats.contains(*f)),
            SegPat::Class(syms) => neighbor
                .and_then(|i| w.skeleton.get(i))
                .is_some_and(|s| syms.contains(&s.sym)),
            SegPat::SylBoundary => unreachable!("handled in matches()"),
        }
    }

    fn matches(&self, w: &Word, idx: usize) -> bool {
        let pre_ok = match &self.pre {
            None => true,
            Some(SegPat::SylBoundary) => idx == 0 || syl_boundary_after(w, idx - 1),
            Some(p) => Self::side_matches(w, p, idx.checked_sub(1)),
        };
        let post_ok = match &self.post {
            None => true,
            Some(SegPat::SylBoundary) => syl_boundary_after(w, idx),
            Some(p) => {
                let next = (idx + 1 < w.skeleton.len()).then_some(idx + 1);
                Self::side_matches(w, p, next)
            }
        };
        pre_ok && post_ok
    }
}

/// 音段是否為 onset(I8:落在某音節內、不入任何莫拉的前緣音段)。
fn is_onset(w: &Word, idx: u32) -> bool {
    (0..w.prosody.syllables.len()).any(|s| onset_segs(w, s).contains(&idx))
}

/// 音段是否為 coda:音節內、非 onset、且不屬核心(= 該音節第一個非空莫拉)。
/// 注意 coda 可自帶莫拉(weight-by-position),不能以「不入莫拉」判定。
fn is_coda(w: &Word, idx: u32) -> bool {
    let Some(syl) = w.prosody.syllables.iter().find(|s| s.contains_idx(idx)) else {
        return false;
    };
    if is_onset(w, idx) {
        return false;
    }
    let nucleus = w
        .prosody
        .moras
        .iter()
        .filter(|m| !m.is_empty_node() && m.within(syl))
        .min_by_key(|m| m.lo);
    nucleus.is_some_and(|n| !n.contains_idx(idx))
}

/// 音段規則的匹配側(交集語意:全部條件須同時成立)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegMatch {
    /// 特徵矩陣(空 = 不設限)。
    pub feats: FeatBits,
    /// 類別成員(`@vowel`;None = 不設限)。
    pub class: Option<Vec<SymId>>,
    /// 位置述語(onset / coda;None = 不設限)。
    pub pos: Option<SegPos>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegPos {
    Onset,
    Coda,
}

impl SegMatch {
    fn matches(&self, w: &Word, idx: usize) -> bool {
        let seg = &w.skeleton[idx];
        seg.feats.contains(self.feats)
            && self.class.as_ref().is_none_or(|c| c.contains(&seg.sym))
            && match self.pos {
                None => true,
                Some(SegPos::Onset) => is_onset(w, idx as u32),
                Some(SegPos::Coda) => is_coda(w, idx as u32),
            }
    }
}

/// 音段規則的輸出側。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegOut {
    /// `=> [矩陣]`:逐特徵欄位 set_field 改寫((遮罩, 新值位) 序列)。
    Subs(Vec<(FeatBits, FeatBits)>),
    /// `=> y`:整段替換為指定符號(特徵束由 Inventory 查得;字面規則 `x => h`)。
    Symbol(SymId),
    /// `=> *`:刪除(I13 連鎖)。
    Delete,
}

/// 音段層規則:`<match> => <out> / pre _ post`(I12/I13;語法貼合 Lexurgy)。
/// 改寫:新特徵束由 Inventory 反查符號(無對應 = error)→ `SegRewrite`;
/// 刪除:→ `SegDelete`(commit 跑 I13 跨層連鎖)。VerbClass::Query(位置述語讀韻律)。
pub fn rewrite(
    w: &Word,
    inv: &Inventory,
    m: &SegMatch,
    out: &SegOut,
    env: &SegEnv,
) -> Result<Vec<Action>, EngineError> {
    let mut actions = Vec::new();
    for idx in 0..w.skeleton.len() {
        if !m.matches(w, idx) || !env.matches(w, idx) {
            continue;
        }
        match out {
            SegOut::Delete => actions.push(Action::SegDelete { idx }),
            SegOut::Symbol(sym) => {
                let feats = inv.feats_of(*sym).unwrap_or_default();
                actions.push(Action::SegRewrite {
                    idx,
                    sym: *sym,
                    feats,
                });
            }
            SegOut::Subs(subs) => {
                let mut feats = w.skeleton[idx].feats;
                for &(mask, value) in subs {
                    feats = feats.set_field(mask, value);
                }
                let sym = inv
                    .sym_for(feats)
                    .ok_or(EngineError::NoSymbolForBundle { idx })?;
                actions.push(Action::SegRewrite { idx, sym, feats });
            }
        }
    }
    Ok(actions)
}

/// What one capture holds during a match: skeleton indices in the frozen
/// snapshot. A reference reached before the definition binds tentatively,
/// remembering the tiers it compared, so the definition can be checked later.
#[derive(Debug, Clone)]
struct CaptureBinding {
    indices: Vec<usize>,
    defined: bool,
    tiers: Vec<SymId>,
}

#[derive(Debug, Clone, Default)]
struct MatchBindings {
    features: Vec<(FeatureVariable, FeatBits)>,
    captures: Vec<(u16, CaptureBinding)>,
}

impl MatchBindings {
    fn match_or_bind(&mut self, variable: FeatureVariable, value: FeatBits) -> bool {
        if let Some((_, bound)) = self
            .features
            .iter()
            .find(|(candidate, _)| *candidate == variable)
        {
            *bound == value
        } else {
            self.features.push((variable, value));
            true
        }
    }

    fn get(&self, variable: FeatureVariable) -> Option<FeatBits> {
        self.features
            .iter()
            .find(|(candidate, _)| *candidate == variable)
            .map(|(_, value)| *value)
    }

    fn capture(&self, id: u16) -> Option<&CaptureBinding> {
        self.captures
            .iter()
            .find(|(candidate, _)| *candidate == id)
            .map(|(_, binding)| binding)
    }

    /// Bind a capture's definition. If a reference already bound it, the
    /// defined content must equal what that reference matched.
    fn define(&mut self, w: &Word, id: u16, indices: Vec<usize>) -> bool {
        match self
            .captures
            .iter_mut()
            .find(|(candidate, _)| *candidate == id)
        {
            Some((_, binding)) => {
                if !same_content(w, &binding.indices, &indices, &binding.tiers) {
                    return false;
                }
                binding.indices = indices;
                binding.defined = true;
                true
            }
            None => {
                self.captures.push((
                    id,
                    CaptureBinding {
                        indices,
                        defined: true,
                        tiers: Vec::new(),
                    },
                ));
                true
            }
        }
    }

    fn bind_tentative(&mut self, reference: &CaptureRef, indices: Vec<usize>) {
        self.captures.push((
            reference.id,
            CaptureBinding {
                indices,
                defined: false,
                tiers: reference.tiers.clone(),
            },
        ));
    }
}

/// Values on `tier` whose links cover segment `idx`, in tier order.
fn tier_values(w: &Word, tier: SymId, idx: usize) -> smallvec::SmallVec<[ValId; 2]> {
    let Some(tier) = w.tier(tier) else {
        return smallvec::SmallVec::new();
    };
    tier.seq
        .iter()
        .filter(|autoseg| {
            autoseg.links.iter().any(|&anchor| {
                w.anchor_segment_span(anchor, None)
                    .is_some_and(|(lo, hi)| lo as usize <= idx && idx < hi as usize)
            })
        })
        .map(|autoseg| autoseg.val)
        .collect()
}

/// Capture equality: same symbol and feature bundle at every position, plus
/// equal linked values on each requested tier.
fn same_content(w: &Word, a: &[usize], b: &[usize], tiers: &[SymId]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(&x, &y)| {
            let (left, right) = (&w.skeleton[x], &w.skeleton[y]);
            left.sym == right.sym
                && left.feats == right.feats
                && tiers
                    .iter()
                    .all(|&tier| tier_values(w, tier, x) == tier_values(w, tier, y))
        })
}

/// Bind every capture that closes on `term` (forward matching). `covered(n)`
/// returns the indices of the last `n` matched terms, in word order.
fn close_captures(
    w: &Word,
    term: &SeqTerm,
    covered: impl Fn(usize) -> Vec<usize>,
    bindings: &mut MatchBindings,
) -> bool {
    term.captures
        .iter()
        .all(|span| bindings.define(w, span.id, covered(span.terms)))
}

impl SegPredicate {
    fn matches_with_bindings(&self, w: &Word, idx: usize, bindings: &mut MatchBindings) -> bool {
        let Some(seg) = w.skeleton.get(idx) else {
            return false;
        };
        if !seg.feats.contains(self.required)
            || !seg.feats.intersect(self.forbidden).is_empty()
            || self.class.as_ref().is_some_and(|c| !c.contains(&seg.sym))
            || !match self.pos {
                None => true,
                Some(SegPos::Onset) => is_onset(w, idx as u32),
                Some(SegPos::Coda) => is_coda(w, idx as u32),
            }
        {
            return false;
        }
        self.vars
            .iter()
            .all(|&variable| bindings.match_or_bind(variable, seg.feats.intersect(variable.mask)))
    }
}

#[derive(Debug, Clone)]
struct SeqMatch {
    end: usize,
    groups: Vec<Vec<usize>>,
    /// Skeleton coordinate each term started at, parallel to `groups`. Only a
    /// zero-width term needs it: it is where an empty element would insert.
    points: Vec<usize>,
    bindings: MatchBindings,
}

/// Skeleton coordinate an empty element matched at axis position `pos` inserts
/// before. Under a rule filter the axis is sparse, so the coordinate is pinned
/// to the *following* axis segment (the end of the scope past the last one).
fn insertion_coordinate(scope: ExecutionScope, axis: &[usize], pos: usize) -> usize {
    axis.get(pos).copied().unwrap_or(scope.hi as usize)
}

fn boundary_interval(scope: ExecutionScope, axis: &[usize], pos: usize) -> Option<(u32, u32)> {
    if pos > axis.len() {
        return None;
    }
    let lo = if pos == 0 {
        scope.lo
    } else {
        axis[pos - 1] as u32 + 1
    };
    let hi = if pos == axis.len() {
        scope.hi
    } else {
        axis[pos] as u32
    };
    (lo <= hi).then_some((lo, hi))
}

fn coordinate_matches(
    scope: ExecutionScope,
    axis: &[usize],
    pos: usize,
    coordinates: impl IntoIterator<Item = u32>,
) -> bool {
    let Some((lo, hi)) = boundary_interval(scope, axis, pos) else {
        return false;
    };
    coordinates
        .into_iter()
        .any(|coordinate| lo <= coordinate && coordinate <= hi)
}

fn word_brackets(w: &Word) -> Vec<(u32, u32)> {
    let mut words: Vec<_> = w
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Word)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    if words.is_empty() {
        words.push((0, w.skeleton.len() as u32));
    }
    words.sort_unstable();
    words
}

/// Coordinates of actual seams between adjacent word brackets.
pub fn inter_word_boundaries(w: &Word) -> Vec<u32> {
    word_brackets(w)
        .windows(2)
        .filter_map(|pair| (pair[0].1 == pair[1].0).then_some(pair[0].1))
        .collect()
}

#[derive(Debug, Clone, Default)]
struct MatchCursor {
    neighboring_segment: Option<usize>,
    inter_word_permissions: Vec<(u32, u32)>,
}

impl MatchCursor {
    fn next_to(segment: Option<usize>) -> Self {
        Self {
            neighboring_segment: segment,
            inter_word_permissions: Vec::new(),
        }
    }

    fn authorize_inter_word(
        &mut self,
        w: &Word,
        scope: ExecutionScope,
        axis: &[usize],
        pos: usize,
    ) {
        if let Some(interval) = boundary_interval(scope, axis, pos) {
            debug_assert!(inter_word_boundaries(w)
                .into_iter()
                .any(|coordinate| interval.0 <= coordinate && coordinate <= interval.1));
            // One `##` is one permission token even when a filtered axis hides
            // an entire intervening word and the interval contains two seams.
            self.inter_word_permissions.push(interval);
        }
    }

    fn authorize_transition(&mut self, w: &Word, left: usize, right: usize) -> bool {
        for coordinate in inter_word_boundaries(w)
            .into_iter()
            .filter(|coordinate| left < *coordinate as usize && *coordinate as usize <= right)
        {
            let Some(permission) = self
                .inter_word_permissions
                .iter()
                .position(|(lo, hi)| *lo <= coordinate && coordinate <= *hi)
            else {
                return false;
            };
            self.inter_word_permissions.remove(permission);
        }
        true
    }

    fn consume_forward(&mut self, w: &Word, indices: &[usize]) -> bool {
        if indices.is_empty() {
            return true;
        }
        let mut previous = self.neighboring_segment;
        for &index in indices {
            if previous.is_some_and(|left| !self.authorize_transition(w, left, index)) {
                return false;
            }
            previous = Some(index);
        }
        self.neighboring_segment = previous;
        self.inter_word_permissions.clear();
        true
    }

    fn consume_backward(&mut self, w: &Word, indices: &[usize]) -> bool {
        if indices.is_empty() {
            return true;
        }
        let mut next = self.neighboring_segment;
        for &index in indices.iter().rev() {
            if next.is_some_and(|right| !self.authorize_transition(w, index, right)) {
                return false;
            }
            next = Some(index);
        }
        self.neighboring_segment = next;
        self.inter_word_permissions.clear();
        true
    }
}

/// Which side of a domain an edge assertion refers to.
///
/// A domain edge is a single coordinate, so position alone cannot say whether
/// it opens or closes the domain — and for a zero-width match (an insertion)
/// there is no target geometry to settle it either. The environment supplies
/// the side instead: what precedes the target is a left edge, what follows it
/// is a right edge. `* => er / _ #` therefore appends only word-finally.
/// A *seam* (`##`, `+`) is a single coordinate shared by the domain that ends
/// and the one that begins, so both sides select it and only the insertion
/// affinity distinguishes them. An *edge* (`#`, `||`, `.`) picks one end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeSide {
    Left,
    Right,
    /// No side implied. Lowering keeps boundaries out of the target pattern, so
    /// this is only reachable from a hand-built IR.
    Any,
}

impl EdgeSide {
    /// Pick the edges of `[lo, hi)` this side admits.
    fn edges(self, lo: u32, hi: u32) -> smallvec::SmallVec<[u32; 2]> {
        match self {
            EdgeSide::Left => smallvec::smallvec![lo],
            EdgeSide::Right => smallvec::smallvec![hi],
            EdgeSide::Any => smallvec::smallvec![lo, hi],
        }
    }
}

fn zero_width_matches(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    pos: usize,
    kind: &SeqTermKind,
    side: EdgeSide,
) -> bool {
    match kind {
        SeqTermKind::Boundary => {
            let coordinates = word_brackets(w)
                .into_iter()
                .flat_map(|(lo, hi)| side.edges(lo, hi));
            coordinate_matches(scope, axis, pos, coordinates)
        }
        SeqTermKind::InterWordBoundary => {
            coordinate_matches(scope, axis, pos, inter_word_boundaries(w))
        }
        SeqTermKind::StemBoundary => {
            let words = word_brackets(w);
            let mut stems: Vec<_> = w
                .morph
                .iter()
                .filter(|bracket| bracket.unit == MorphUnit::Stem)
                .map(|bracket| (bracket.lo, bracket.hi))
                .collect();
            stems.sort_unstable();
            let coordinates = stems.windows(2).filter_map(|pair| {
                let seam = pair[0].1;
                let inside_one_word = words
                    .iter()
                    .any(|word| word.0 <= pair[0].0 && pair[1].1 <= word.1);
                (seam == pair[1].0 && inside_one_word).then_some(seam)
            });
            coordinate_matches(scope, axis, pos, coordinates)
        }
        SeqTermKind::PhraseBoundary => {
            let coordinates = side.edges(0, w.skeleton.len() as u32);
            coordinate_matches(scope, axis, pos, coordinates)
        }
        SeqTermKind::SylBoundary => {
            let coordinates = w
                .prosody
                .syllables
                .iter()
                .flat_map(|syllable| side.edges(syllable.lo, syllable.hi));
            coordinate_matches(scope, axis, pos, coordinates)
        }
        // An empty element sits between any two adjacent segments, so it holds at
        // every coordinate on the axis (including both outer edges).
        SeqTermKind::Empty => true,
        SeqTermKind::Segment(_) | SeqTermKind::Literal(_) | SeqTermKind::Capture(_) => false,
    }
}

/// Every way a capture reference can match next to axis position `pos`.
/// Forward options consume `axis[pos..end]`; backward ones `axis[start..pos]`.
/// A bound capture has one candidate length; an unbound one tries every
/// length, longest first, and binds tentatively.
fn capture_options(
    w: &Word,
    axis: &[usize],
    reference: &CaptureRef,
    pos: usize,
    bindings: &MatchBindings,
    forward: bool,
) -> Vec<(usize, Vec<usize>, MatchBindings)> {
    let span = |len: usize| -> Option<(usize, &[usize])> {
        if forward {
            let end = pos.checked_add(len)?;
            Some((end, axis.get(pos..end)?))
        } else {
            let start = pos.checked_sub(len)?;
            Some((start, axis.get(start..pos)?))
        }
    };
    if let Some(binding) = bindings.capture(reference.id) {
        let Some((next, indices)) = span(binding.indices.len()) else {
            return Vec::new();
        };
        if !same_content(w, &binding.indices, indices, &reference.tiers) {
            return Vec::new();
        }
        let mut next_bindings = bindings.clone();
        if let Some((_, existing)) = next_bindings
            .captures
            .iter_mut()
            .find(|(id, _)| *id == reference.id)
        {
            // Later definitions must also satisfy this reference's tiers.
            for &tier in &reference.tiers {
                if !existing.tiers.contains(&tier) {
                    existing.tiers.push(tier);
                }
            }
        }
        return vec![(next, indices.to_vec(), next_bindings)];
    }
    let room = if forward {
        axis.len().saturating_sub(pos)
    } else {
        pos
    };
    (0..=room)
        .rev()
        .filter_map(|len| {
            let (next, indices) = span(len)?;
            let mut next_bindings = bindings.clone();
            next_bindings.bind_tentative(reference, indices.to_vec());
            Some((next, indices.to_vec(), next_bindings))
        })
        .collect()
}

fn match_term_once(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    term: &SeqTerm,
    pos: usize,
    bindings: &MatchBindings,
    side: EdgeSide,
) -> Option<(usize, MatchBindings, Vec<usize>)> {
    match &term.kind {
        SeqTermKind::Empty
        | SeqTermKind::Boundary
        | SeqTermKind::InterWordBoundary
        | SeqTermKind::StemBoundary
        | SeqTermKind::PhraseBoundary
        | SeqTermKind::SylBoundary => zero_width_matches(w, scope, axis, pos, &term.kind, side)
            .then(|| (pos, bindings.clone(), Vec::new())),
        SeqTermKind::Segment(pred) => {
            let idx = *axis.get(pos)?;
            let mut next_bindings = bindings.clone();
            pred.matches_with_bindings(w, idx, &mut next_bindings)
                .then(|| (pos + 1, next_bindings, vec![idx]))
        }
        SeqTermKind::Literal(symbols) => {
            let end = pos.checked_add(symbols.len())?;
            let indices = axis.get(pos..end)?;
            indices
                .iter()
                .zip(symbols)
                .all(|(&idx, &symbol)| w.skeleton[idx].sym == symbol)
                .then(|| (end, bindings.clone(), indices.to_vec()))
        }
        // Capture references can match several lengths; the collectors handle
        // them through `capture_options`.
        SeqTermKind::Capture(_) => None,
    }
}

const MATCH_STATE_LIMIT: usize = 65_536;

fn charge_match_state(states: &mut usize) -> Result<(), EngineError> {
    if *states >= MATCH_STATE_LIMIT {
        Err(EngineError::MatchStateLimit {
            limit: MATCH_STATE_LIMIT,
        })
    } else {
        *states += 1;
        Ok(())
    }
}

fn collect_pattern_terms(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    pattern: &SeqPattern,
    term_idx: usize,
    pos: usize,
    bindings: MatchBindings,
    groups: Vec<Vec<usize>>,
    points: Vec<usize>,
    cursor: MatchCursor,
    side: EdgeSide,
    states: &mut usize,
    results: &mut Vec<SeqMatch>,
) -> Result<(), EngineError> {
    charge_match_state(states)?;
    if term_idx == pattern.0.len() {
        results.push(SeqMatch {
            end: pos,
            groups,
            points,
            bindings,
        });
        return Ok(());
    }
    let term = &pattern.0[term_idx];
    let point = insertion_coordinate(scope, axis, pos);
    let mut outcomes = Vec::new();
    if let SeqTermKind::Capture(reference) = &term.kind {
        // The lowering keeps repeaters off capture references.
        for (next, indices, next_bindings) in
            capture_options(w, axis, reference, pos, &bindings, true)
        {
            let mut next_cursor = cursor.clone();
            if next_cursor.consume_forward(w, &indices) {
                outcomes.push((next, next_bindings, next_cursor, indices));
            }
        }
    } else {
        let remaining = axis.len().saturating_sub(pos);
        let capacity = match &term.kind {
            SeqTermKind::Segment(_) => remaining,
            SeqTermKind::Literal(symbols) if !symbols.is_empty() => remaining / symbols.len(),
            SeqTermKind::Literal(_) => 0,
            _ => 1,
        };
        let configured_max = term.repeat.max.unwrap_or(capacity);
        let max = configured_max.min(capacity);
        if max < term.repeat.min {
            return Ok(());
        }

        // Lexurgy 的 repeater 是 greedy，但其餘序列失敗時必須回溯。
        for count in (term.repeat.min..=max).rev() {
            let mut at = pos;
            let mut next_bindings = bindings.clone();
            let mut next_cursor = cursor.clone();
            let mut matched = Vec::new();
            let mut ok = true;
            for _ in 0..count {
                let Some((next, b, indices)) =
                    match_term_once(w, scope, axis, term, at, &next_bindings, side)
                else {
                    ok = false;
                    break;
                };
                // 零寬 term 不可被重複，避免無限匹配。
                if next == at && count > 1 {
                    ok = false;
                    break;
                }
                if matches!(&term.kind, SeqTermKind::InterWordBoundary) {
                    next_cursor.authorize_inter_word(w, scope, axis, at);
                }
                if !next_cursor.consume_forward(w, &indices) {
                    ok = false;
                    break;
                }
                at = next;
                next_bindings = b;
                matched.extend(indices);
            }
            if ok {
                outcomes.push((at, next_bindings, next_cursor, matched));
            }
        }
    }

    for (at, mut next_bindings, next_cursor, matched) in outcomes {
        let mut next_groups = groups.clone();
        next_groups.push(matched);
        let covered = |terms: usize| next_groups[next_groups.len() - terms..].concat();
        if !close_captures(w, term, covered, &mut next_bindings) {
            continue;
        }
        let mut next_points = points.clone();
        next_points.push(point);
        collect_pattern_terms(
            w,
            scope,
            axis,
            pattern,
            term_idx + 1,
            at,
            next_bindings,
            next_groups,
            next_points,
            next_cursor,
            side,
            states,
            results,
        )?;
    }
    Ok(())
}

fn match_pattern(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    pattern: &SeqPattern,
    start: usize,
    bindings: MatchBindings,
    neighboring_segment: Option<usize>,
    side: EdgeSide,
) -> Result<Vec<SeqMatch>, EngineError> {
    let mut states = 0;
    let mut results = Vec::new();
    collect_pattern_terms(
        w,
        scope,
        axis,
        pattern,
        0,
        start,
        bindings,
        Vec::new(),
        Vec::new(),
        MatchCursor::next_to(neighboring_segment),
        side,
        &mut states,
        &mut results,
    )?;
    Ok(results)
}

fn match_term_once_backward(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    term: &SeqTerm,
    pos: usize,
    bindings: &MatchBindings,
    side: EdgeSide,
) -> Option<(usize, MatchBindings, Vec<usize>)> {
    match &term.kind {
        SeqTermKind::Empty
        | SeqTermKind::Boundary
        | SeqTermKind::InterWordBoundary
        | SeqTermKind::StemBoundary
        | SeqTermKind::PhraseBoundary
        | SeqTermKind::SylBoundary => zero_width_matches(w, scope, axis, pos, &term.kind, side)
            .then(|| (pos, bindings.clone(), Vec::new())),
        SeqTermKind::Segment(pred) => {
            let previous = pos.checked_sub(1)?;
            let idx = *axis.get(previous)?;
            let mut next_bindings = bindings.clone();
            pred.matches_with_bindings(w, idx, &mut next_bindings)
                .then_some((previous, next_bindings, vec![idx]))
        }
        SeqTermKind::Literal(symbols) => {
            let start = pos.checked_sub(symbols.len())?;
            let indices = axis.get(start..pos)?;
            indices
                .iter()
                .zip(symbols)
                .all(|(&idx, &symbol)| w.skeleton[idx].sym == symbol)
                .then(|| (start, bindings.clone(), indices.to_vec()))
        }
        // Handled by `collect_pattern_terms_backward` through `capture_options`.
        SeqTermKind::Capture(_) => None,
    }
}

fn collect_pattern_terms_backward(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    pattern: &SeqPattern,
    term_count: usize,
    pos: usize,
    bindings: MatchBindings,
    groups: Vec<Vec<usize>>,
    cursor: MatchCursor,
    side: EdgeSide,
    states: &mut usize,
    results: &mut Vec<MatchBindings>,
) -> Result<(), EngineError> {
    charge_match_state(states)?;
    if term_count == 0 {
        results.push(bindings);
        return Ok(());
    }
    let term_idx = term_count - 1;
    let term = &pattern.0[term_idx];
    let mut outcomes = Vec::new();
    if let SeqTermKind::Capture(reference) = &term.kind {
        for (next, indices, next_bindings) in
            capture_options(w, axis, reference, pos, &bindings, false)
        {
            let mut next_cursor = cursor.clone();
            if next_cursor.consume_backward(w, &indices) {
                outcomes.push((next, next_bindings, next_cursor, indices));
            }
        }
    } else {
        let capacity = match &term.kind {
            SeqTermKind::Segment(_) => pos,
            SeqTermKind::Literal(symbols) if !symbols.is_empty() => pos / symbols.len(),
            SeqTermKind::Literal(_) => 0,
            _ => 1,
        };
        let configured_max = term.repeat.max.unwrap_or(capacity);
        let max = configured_max.min(capacity);
        if max < term.repeat.min {
            return Ok(());
        }

        for count in (term.repeat.min..=max).rev() {
            let mut at = pos;
            let mut next_bindings = bindings.clone();
            let mut next_cursor = cursor.clone();
            let mut matched: Vec<usize> = Vec::new();
            let mut ok = true;
            for _ in 0..count {
                let Some((next, updated, indices)) =
                    match_term_once_backward(w, scope, axis, term, at, &next_bindings, side)
                else {
                    ok = false;
                    break;
                };
                if next == at && count > 1 {
                    ok = false;
                    break;
                }
                if matches!(&term.kind, SeqTermKind::InterWordBoundary) {
                    next_cursor.authorize_inter_word(w, scope, axis, at);
                }
                if !next_cursor.consume_backward(w, &indices) {
                    ok = false;
                    break;
                }
                at = next;
                next_bindings = updated;
                // Matching runs right to left; keep the indices in word order.
                matched.splice(0..0, indices);
            }
            if ok {
                outcomes.push((at, next_bindings, next_cursor, matched));
            }
        }
    }

    for (at, mut next_bindings, next_cursor, matched) in outcomes {
        // `groups` holds the already-matched terms to the right, nearest first.
        let mut next_groups = groups.clone();
        next_groups.insert(0, matched);
        // A capture closes on its last term but covers terms to its left, so it
        // is bound once its first term has been matched.
        let mut ok = true;
        for (offset, closing) in pattern.0[term_idx..].iter().enumerate() {
            for span in &closing.captures {
                if span.terms == offset + 1 {
                    let indices = next_groups[..=offset].concat();
                    if !next_bindings.define(w, span.id, indices) {
                        ok = false;
                    }
                }
            }
        }
        if !ok {
            continue;
        }
        collect_pattern_terms_backward(
            w,
            scope,
            axis,
            pattern,
            term_idx,
            at,
            next_bindings,
            next_groups,
            next_cursor,
            side,
            states,
            results,
        )?;
    }
    Ok(())
}

fn match_pattern_ending(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    pattern: &SeqPattern,
    end: usize,
    bindings: MatchBindings,
    neighboring_segment: Option<usize>,
    side: EdgeSide,
) -> Result<Vec<MatchBindings>, EngineError> {
    let mut states = 0;
    let mut results = Vec::new();
    collect_pattern_terms_backward(
        w,
        scope,
        axis,
        pattern,
        pattern.0.len(),
        end,
        bindings,
        Vec::new(),
        MatchCursor::next_to(neighboring_segment),
        side,
        &mut states,
        &mut results,
    )?;
    Ok(results)
}

/// Which side's domains an insertion licensed by this branch joins.
///
/// A left-edge assertion immediately before the target (`# _`, `a ## _`) says
/// the gap *opens* the domain that follows, so the new segment belongs to it.
/// Everything else leaves the gap closing the domain on its left.
fn branch_affinity(branch: &SeqEnvBranch) -> InsertAffinity {
    let opens_a_domain = branch
        .pre
        .as_ref()
        .and_then(|pre| pre.0.last())
        .is_some_and(|term| {
            matches!(
                term.kind,
                SeqTermKind::Boundary
                    | SeqTermKind::InterWordBoundary
                    | SeqTermKind::StemBoundary
                    | SeqTermKind::PhraseBoundary
                    | SeqTermKind::SylBoundary
            )
        });
    if opens_a_domain {
        InsertAffinity::Right
    } else {
        InsertAffinity::Left
    }
}

fn env_branch_matches(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    branch: &SeqEnvBranch,
    start: usize,
    end: usize,
    bindings: MatchBindings,
    first_target: Option<usize>,
    last_target: Option<usize>,
) -> Result<Option<MatchBindings>, EngineError> {
    let pre_bindings = match &branch.pre {
        None => vec![bindings],
        Some(pre) => match_pattern_ending(
            w,
            scope,
            axis,
            pre,
            start,
            bindings,
            first_target,
            EdgeSide::Left,
        )?,
    };
    for bindings in pre_bindings {
        match &branch.post {
            None => return Ok(Some(bindings)),
            Some(post) => {
                if let Some(matched) = match_pattern(
                    w,
                    scope,
                    axis,
                    post,
                    end,
                    bindings,
                    last_target,
                    EdgeSide::Right,
                )?
                .into_iter()
                .next()
                {
                    return Ok(Some(matched.bindings));
                }
            }
        }
    }
    Ok(None)
}

/// A rule's filtered segment axis in original phrase coordinates. Tier rules
/// use the same environment matcher and structural boundaries as rewrites.
#[derive(Debug)]
pub struct SegmentContext<'w> {
    word: &'w Word,
    scope: ExecutionScope,
    axis: Vec<usize>,
    filtered: bool,
}

impl<'w> SegmentContext<'w> {
    pub fn new(word: &'w Word, scope: ExecutionScope, filter: Option<&SegPredicate>) -> Self {
        let axis = (scope.lo as usize..scope.hi as usize)
            .filter(|&index| {
                filter.is_none_or(|p| {
                    p.matches_with_bindings(word, index, &mut MatchBindings::default())
                })
            })
            .collect();
        Self {
            word,
            scope,
            axis,
            filtered: filter.is_some(),
        }
    }

    /// `None` means there is no positive clause. An empty filtered iterator
    /// means positive clauses were present but their melody conditions failed.
    pub fn matches<'a>(
        &self,
        span: Option<(u32, u32)>,
        positive: Option<impl Iterator<Item = &'a SeqEnvBranch>>,
        mut negative: impl Iterator<Item = &'a SeqEnvBranch>,
    ) -> Result<bool, EngineError> {
        let Some((lo, hi)) = span
            .map(|(lo, hi)| (lo.max(self.scope.lo), hi.min(self.scope.hi)))
            .filter(|(lo, hi)| lo <= hi)
        else {
            // A floating node without a surviving location can still match
            // purely melodic conditions. It has no segment environment.
            let empty = |b: &SeqEnvBranch| b.pre.is_none() && b.post.is_none();
            return Ok(!self.filtered
                && positive.is_none_or(|mut branches| branches.any(empty))
                && !negative.any(empty));
        };
        let start = self.axis.partition_point(|&index| index < lo as usize);
        let end = self.axis.partition_point(|&index| index < hi as usize);
        if self.filtered && start == end {
            return Ok(false);
        }
        let target = &self.axis[start..end];
        Ok(environment_matches(
            self.word,
            self.scope,
            &self.axis,
            positive,
            negative,
            start,
            end,
            MatchBindings::default(),
            target.first().copied(),
            target.last().copied(),
        )?
        .is_some())
    }
}

fn environment_matches<'a>(
    w: &Word,
    scope: ExecutionScope,
    axis: &[usize],
    positive: Option<impl Iterator<Item = &'a SeqEnvBranch>>,
    negative: impl Iterator<Item = &'a SeqEnvBranch>,
    start: usize,
    end: usize,
    bindings: MatchBindings,
    first_target: Option<usize>,
    last_target: Option<usize>,
) -> Result<Option<(MatchBindings, InsertAffinity)>, EngineError> {
    let positive = if positive.is_none() {
        Some((bindings, InsertAffinity::Left))
    } else {
        let mut found = None;
        for branch in positive.into_iter().flatten() {
            if let Some(bindings) = env_branch_matches(
                w,
                scope,
                axis,
                branch,
                start,
                end,
                bindings.clone(),
                first_target,
                last_target,
            )? {
                found = Some((bindings, branch_affinity(branch)));
                break;
            }
        }
        found
    };
    let Some((positive, affinity)) = positive else {
        return Ok(None);
    };
    for branch in negative {
        if env_branch_matches(
            w,
            scope,
            axis,
            branch,
            start,
            end,
            positive.clone(),
            first_target,
            last_target,
        )?
        .is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some((positive, affinity)))
}

#[derive(Debug, Clone)]
struct RewriteCandidate<'a> {
    input: &'a SeqPattern,
    affinity: InsertAffinity,
    groups: Vec<Vec<usize>>,
    points: Vec<usize>,
    bindings: MatchBindings,
    output: &'a [SeqOut],
    claimed: Vec<usize>,
    /// Skeleton coordinates this candidate inserts at; claimed independently of
    /// `claimed` so two rules cannot fill the same gap twice.
    claimed_points: Vec<usize>,
}

/// Segments a captured copy emits: symbol and feature bundle from the frozen
/// snapshot, so simultaneous swaps such as `%2 %1` read the original word.
fn captured_segments(
    w: &Word,
    bindings: &MatchBindings,
    reference: &CaptureRef,
) -> Result<Vec<(SymId, FeatBits)>, EngineError> {
    if !reference.tiers.is_empty() {
        return Err(EngineError::CaptureTierCopyUnsupported { id: reference.id });
    }
    let binding = bindings
        .capture(reference.id)
        .ok_or(EngineError::UnboundCapture { id: reference.id })?;
    Ok(binding
        .indices
        .iter()
        .map(|&idx| (w.skeleton[idx].sym, w.skeleton[idx].feats))
        .collect())
}

/// Segments an empty element emits, in order, at one insertion point.
fn insertion_segments(
    w: &Word,
    inv: &Inventory,
    bindings: &MatchBindings,
    out: &SeqOut,
) -> Result<Vec<(SymId, FeatBits)>, EngineError> {
    let with_feats = |sym: SymId| (sym, inv.feats_of(sym).unwrap_or_default());
    match out {
        SeqOut::Symbol(sym) => Ok(vec![with_feats(*sym)]),
        SeqOut::Symbols(symbols) => Ok(symbols.iter().copied().map(with_feats).collect()),
        SeqOut::Capture(reference) => captured_segments(w, bindings, reference),
        // `* => *` matches a gap and emits nothing: a deliberate no-op.
        SeqOut::Delete => Ok(Vec::new()),
        // Feature substitution needs a segment to modify; the lowering rejects
        // this pairing, so reaching here means the IR was built by hand.
        SeqOut::Subs(_) => Err(EngineError::EmptyElementSubstitution),
    }
}

/// Replace a matched group by `segments`: rewrite in place, then insert any
/// surplus after the group or delete the leftover matched segments.
fn replace_group(
    group: &[usize],
    segments: &[(SymId, FeatBits)],
    affinity: InsertAffinity,
    actions: &mut Vec<Action>,
) {
    let Some(&last) = group.last() else {
        // Conditional output paired with a zero-occurrence optional target.
        return;
    };
    for (&idx, &(sym, feats)) in group.iter().zip(segments) {
        actions.push(Action::SegRewrite { idx, sym, feats });
    }
    if segments.len() > group.len() {
        for &(sym, feats) in &segments[group.len()..] {
            actions.push(Action::SegInsert {
                at: last + 1,
                sym,
                feats,
                affinity,
            });
        }
    } else {
        actions.extend(
            group[segments.len()..]
                .iter()
                .copied()
                .map(|idx| Action::SegDelete { idx }),
        );
    }
}

fn candidate_actions(
    w: &Word,
    inv: &Inventory,
    candidate: &RewriteCandidate<'_>,
) -> Result<Vec<Action>, EngineError> {
    let mut actions = Vec::new();
    for (index, (group, out)) in candidate.groups.iter().zip(candidate.output).enumerate() {
        if matches!(
            candidate.input.0.get(index).map(|term| &term.kind),
            Some(SeqTermKind::Empty)
        ) {
            let at = candidate.points[index];
            for (sym, feats) in insertion_segments(w, inv, &candidate.bindings, out)? {
                actions.push(Action::SegInsert {
                    at,
                    sym,
                    feats,
                    affinity: candidate.affinity,
                });
            }
            continue;
        }
        match out {
            SeqOut::Delete => {
                actions.extend(group.iter().copied().map(|idx| Action::SegDelete { idx }));
            }
            SeqOut::Symbol(sym) => {
                let feats = inv.feats_of(*sym).unwrap_or_default();
                if let Some((&first, rest)) = group.split_first() {
                    actions.push(Action::SegRewrite {
                        idx: first,
                        sym: *sym,
                        feats,
                    });
                    // literal output applied to a repeated input collapses it to one segment.
                    actions.extend(rest.iter().copied().map(|idx| Action::SegDelete { idx }));
                }
            }
            SeqOut::Symbols(symbols) => {
                let segments: Vec<_> = symbols
                    .iter()
                    .map(|&sym| (sym, inv.feats_of(sym).unwrap_or_default()))
                    .collect();
                replace_group(group, &segments, candidate.affinity, &mut actions);
            }
            SeqOut::Capture(reference) => {
                if group.is_empty() {
                    continue;
                }
                let segments = captured_segments(w, &candidate.bindings, reference)?;
                replace_group(group, &segments, candidate.affinity, &mut actions);
            }
            SeqOut::Subs(fields) => {
                for &idx in group {
                    let mut feats = w.skeleton[idx].feats;
                    for field in fields {
                        match *field {
                            FieldValue::Constant { mask, value } => {
                                feats = feats.set_field(mask, value)
                            }
                            FieldValue::Variable(variable) => {
                                let value = candidate
                                    .bindings
                                    .get(variable)
                                    .ok_or(EngineError::UnboundFeatureVariable { idx })?;
                                feats = feats.set_field(variable.mask, value);
                            }
                        }
                    }
                    let sym = if feats == w.skeleton[idx].feats {
                        w.skeleton[idx].sym
                    } else {
                        inv.sym_for(feats)
                            .ok_or(EngineError::NoSymbolForBundle { idx })?
                    };
                    actions.push(Action::SegRewrite { idx, sym, feats });
                }
            }
        }
    }
    Ok(actions)
}

/// Lexurgy-compatible 序列改寫子集：固定／重複 pattern、正負環境、α 特徵綁定、
/// rule filter，以及同規則 expression precedence。所有 match 都讀同一凍結快照。
pub fn rewrite_sequence(
    w: &Word,
    inv: &Inventory,
    expressions: &[SeqRewriteExpression],
    filter: Option<&SegPredicate>,
) -> Result<Vec<Action>, EngineError> {
    rewrite_sequence_scoped(w, inv, expressions, filter, &[ExecutionScope::whole(w)])
}

/// Sequence rewrite constrained to one or more disjoint stage domains.
/// Matching and environments cannot cross a scope edge, while structural
/// boundary assertions continue to refer to the original phrase structure.
pub fn rewrite_sequence_scoped(
    w: &Word,
    inv: &Inventory,
    expressions: &[SeqRewriteExpression],
    filter: Option<&SegPredicate>,
    scopes: &[ExecutionScope],
) -> Result<Vec<Action>, EngineError> {
    let filtered_axis: Vec<usize> = (0..w.skeleton.len())
        .filter(|&idx| {
            filter.is_none_or(|predicate| {
                predicate.matches_with_bindings(w, idx, &mut MatchBindings::default())
            })
        })
        .collect();

    let mut candidates = Vec::new();
    for expression in expressions {
        for &scope in scopes {
            if scope.lo > scope.hi || scope.hi as usize > w.skeleton.len() {
                continue;
            }
            let axis: Vec<usize> = filtered_axis
                .iter()
                .copied()
                .filter(|&index| scope.lo <= index as u32 && (index as u32) < scope.hi)
                .collect();
            for start in 0..=axis.len() {
                for clause in &expression.alternatives {
                    let matches = match_pattern(
                        w,
                        scope,
                        &axis,
                        &clause.input,
                        start,
                        MatchBindings::default(),
                        None,
                        EdgeSide::Any,
                    )?;
                    let inserts = clause.input.inserts();
                    for matched in matches {
                        // A zero-width match is a no-op unless an empty element
                        // asked for one, in which case it is the insertion point.
                        if (matched.end == start && !inserts)
                            || matched.groups.len() != clause.output.len()
                        {
                            continue;
                        }
                        let first_target = matched.groups.iter().flatten().copied().min();
                        let last_target = matched.groups.iter().flatten().copied().max();
                        let Some((bindings, affinity)) = environment_matches(
                            w,
                            scope,
                            &axis,
                            (!clause.env.positive.is_empty()).then(|| clause.env.positive.iter()),
                            clause.env.negative.iter(),
                            start,
                            matched.end,
                            matched.bindings,
                            first_target,
                            last_target,
                        )?
                        else {
                            continue;
                        };
                        let mut claimed: Vec<usize> =
                            matched.groups.iter().flatten().copied().collect();
                        claimed.sort_unstable();
                        claimed.dedup();
                        let mut claimed_points: Vec<usize> = clause
                            .input
                            .0
                            .iter()
                            .enumerate()
                            .filter(|(_, term)| matches!(term.kind, SeqTermKind::Empty))
                            .filter_map(|(index, _)| matched.points.get(index).copied())
                            .collect();
                        claimed_points.sort_unstable();
                        claimed_points.dedup();
                        candidates.push(RewriteCandidate {
                            input: &clause.input,
                            affinity,
                            groups: matched.groups,
                            points: matched.points,
                            bindings,
                            output: &clause.output,
                            claimed,
                            claimed_points,
                        });
                    }
                }
            }
        }
    }

    // candidates 已按 expression 順序、再按詞內起點排序。較早 expression 的 claim
    // 會吃掉重疊者；先裁決再 materialize，避免被遮蔽的錯誤 RHS 提前報錯。
    let mut claimed = vec![false; w.skeleton.len()];
    // One gap takes at most one insertion, so an earlier expression wins there
    // too. Coordinates run 0..=len, hence the extra slot.
    let mut claimed_points = vec![false; w.skeleton.len() + 1];
    let mut actions = Vec::new();
    for candidate in candidates {
        if candidate.claimed.iter().any(|&idx| claimed[idx])
            || candidate
                .claimed_points
                .iter()
                .any(|&at| claimed_points.get(at).copied().unwrap_or(true))
        {
            continue;
        }
        actions.extend(candidate_actions(w, inv, &candidate)?);
        for idx in candidate.claimed {
            claimed[idx] = true;
        }
        for at in candidate.claimed_points {
            if let Some(slot) = claimed_points.get_mut(at) {
                *slot = true;
            }
        }
    }
    Ok(actions)
}

/// `merge adjacent-equal` = delete+associate(OCP 合併)。
/// 以前狀態一次判斷(parallel):seq 上相鄰同值的極大連段,保留首者、
/// 其餘刪除並把其聯結併給首者(冪等:重複邊由 commit 去重)。VerbClass::Melodic。
pub fn merge_adjacent_equal(w: &Word, tier: SymId) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.seq.len() {
        let mut j = i + 1;
        while j < t.seq.len() && t.seq[j].val == t.seq[i].val {
            for &link in &t.seq[j].links {
                out.push(primitives::associate(tier, i, link));
            }
            out.push(primitives::delete(tier, j));
            j += 1;
        }
        i = j;
    }
    Ok(out)
}

// ── 步驟 5:第二批動詞 ──

/// 擴散/位移方向(D10:一律顯式)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ward {
    Leftward,
    Rightward,
    Bidirectional,
}

/// `within` 疆界(M0:pword = 全詞;stem = 型態括號,§4)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Pword,
    Stem,
}

/// 雙向同拍衝突的處置(D11)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    /// 錨點保持 Ø,前沿停止(8.5 用)。
    Stop,
    /// 以指定值建新自體段掛上。
    Value(ValId),
}

/// 錨點(level, idx)的內容是否匹配特徵測試(Segment=該音段;Mora/Syl=區間內任一音段)。
fn anchor_matches(w: &Word, level: crate::repr::prosody::Level, idx: u32, test: FeatBits) -> bool {
    use crate::repr::prosody::Level;
    match level {
        Level::Segment => w
            .skeleton
            .get(idx as usize)
            .is_some_and(|s| s.feats.contains(test)),
        _ => w
            .prosody
            .level(level)
            .and_then(|v| v.get(idx as usize))
            .is_some_and(|span| {
                (span.lo..span.hi).any(|i| w.skeleton[i as usize].feats.contains(test))
            }),
    }
}

/// 錨點的骨架範圍(疆界判定用)。
fn anchor_seg_range(w: &Word, level: crate::repr::prosody::Level, idx: u32) -> (u32, u32) {
    use crate::repr::prosody::Level;
    match level {
        Level::Segment => (idx, idx + 1),
        _ => w
            .prosody
            .level(level)
            .and_then(|v| v.get(idx as usize))
            .map(|s| (s.lo, s.hi))
            .unwrap_or((0, 0)),
    }
}

/// 錨點是否落在疆界內。
fn in_domain(w: &Word, level: crate::repr::prosody::Level, idx: u32, dom: &(u32, u32)) -> bool {
    let (lo, hi) = anchor_seg_range(w, level, idx);
    dom.0 <= lo && hi <= dom.1
}

/// `spread <值> <方向> [blocked-by …] [within …] [through] [on-conflict …]`
/// = 迭代 associate(iterative,執行語意 §2):自每個已聯結的 `val` 源沿方向逐格展開,
/// 以規則內部中間狀態判斷下一格(不外洩,commit 一次);只填 Ø,遇非 Ø 停(D8,
/// `through` 才穿越)、遇 blocker 停、出疆界停;bidirectional 先到先佔,
/// 同拍衝突 → 錨點保持 Ø + on-conflict(D11)。VerbClass::Query。
#[allow(clippy::too_many_arguments)]
pub fn spread(
    w: &Word,
    tier: SymId,
    val: ValId,
    ward: Ward,
    blocked_by: Option<FeatBits>,
    within: Domain,
    through: bool,
    on_conflict: OnConflict,
) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    let level = t.anchor;
    let n = w.anchor_count(level) as u32;
    // 內部佔用表(iterative 中間狀態;初始 = 前狀態的承載)
    let mut occupied: Vec<bool> = (0..n)
        .map(|i| !t.bearers_of(AnchorRef::new(level, i)).is_empty())
        .collect();

    // 前沿:(seq_idx, 當前位置, 步進方向, 疆界)
    struct Front {
        seq: usize,
        cur: u32,
        dir: i64,
        dom: (u32, u32),
    }
    let mut fronts: Vec<Front> = Vec::new();
    for (si, a) in t.seq.iter().enumerate() {
        if a.val != val || a.is_floating() {
            continue;
        }
        let min = a.links.iter().map(|l| l.index).min().unwrap_or(0);
        let max = a.links.iter().map(|l| l.index).max().unwrap_or(0);
        let (source_lo, source_hi) = anchor_seg_range(w, level, min);
        let containing_word = || {
            w.morph
                .iter()
                .find(|bracket| {
                    bracket.unit == MorphUnit::Word
                        && bracket.lo <= source_lo
                        && source_hi <= bracket.hi
                })
                .map(|bracket| (bracket.lo, bracket.hi))
                .unwrap_or((0, w.skeleton.len() as u32))
        };
        let dom = match within {
            Domain::Pword => containing_word(),
            Domain::Stem => {
                w.morph
                    .iter()
                    .find(|b| b.unit == MorphUnit::Stem && b.lo <= source_lo && source_hi <= b.hi)
                    .map(|b| (b.lo, b.hi))
                    // 缺括號:M0 以全詞續跑(相應 warn 屬 diag,步驟 6+)
                    .unwrap_or_else(containing_word)
            }
        };
        match ward {
            Ward::Rightward => fronts.push(Front {
                seq: si,
                cur: max,
                dir: 1,
                dom,
            }),
            Ward::Leftward => fronts.push(Front {
                seq: si,
                cur: min,
                dir: -1,
                dom,
            }),
            Ward::Bidirectional => {
                fronts.push(Front {
                    seq: si,
                    cur: max,
                    dir: 1,
                    dom,
                });
                fronts.push(Front {
                    seq: si,
                    cur: min,
                    dir: -1,
                    dom,
                });
            }
        }
    }

    let mut actions = Vec::new();
    let mut active: Vec<bool> = fronts.iter().map(|_| true).collect();
    while active.iter().any(|&a| a) {
        // 同拍:所有活前沿各提一個 claim
        let mut claims: Vec<(usize, u32)> = Vec::new();
        for (fi, f) in fronts.iter_mut().enumerate() {
            if !active[fi] {
                continue;
            }
            loop {
                let next_i = f.cur as i64 + f.dir;
                if next_i < 0 || next_i >= n as i64 {
                    active[fi] = false;
                    break;
                }
                let next = next_i as u32;
                if !in_domain(w, level, next, &f.dom) {
                    active[fi] = false;
                    break;
                }
                if let Some(b) = blocked_by {
                    if anchor_matches(w, level, next, b) {
                        active[fi] = false;
                        break;
                    }
                }
                if occupied[next as usize] {
                    if through {
                        f.cur = next; // 穿越:跨過佔用格續走(交叉由 NCC 於 validation 回報,D7)
                        continue;
                    }
                    active[fi] = false;
                    break;
                }
                claims.push((fi, next));
                break;
            }
        }
        // 同拍衝突偵測(D11):同一目標多前沿 → 錨點保持 Ø + on-conflict
        let mut resolved: Vec<(usize, u32)> = Vec::new();
        while let Some((fi, target)) = claims.pop() {
            let mut conflicted = false;
            claims.retain(|&(fj, t2)| {
                if t2 == target {
                    active[fj] = false;
                    conflicted = true;
                    false
                } else {
                    true
                }
            });
            if conflicted {
                active[fi] = false;
                if let OnConflict::Value(v) = on_conflict {
                    let links = std::iter::once(AnchorRef::new(level, target)).collect();
                    actions.push(primitives::insert(tier, None, v, links));
                    occupied[target as usize] = true;
                }
            } else {
                resolved.push((fi, target));
            }
        }
        // 套用本拍 claims(先到先佔)
        for (fi, target) in resolved.into_iter().rev() {
            actions.push(primitives::associate(
                tier,
                fronts[fi].seq,
                AnchorRef::new(level, target),
            ));
            occupied[target as usize] = true;
            fronts[fi].cur = target;
        }
    }
    Ok(actions)
}

/// `shift <n> <軌道單位> <方向>` = 每條邊同步平移(delink+associate,邊集在前狀態
/// 一次定案)。平移出界的邊只 delink → 自體段可致浮游(D14 stability)。VerbClass::Query。
pub fn shift(w: &Word, tier: SymId, n: u32, ward: Ward) -> Result<Vec<Action>, EngineError> {
    let t = tier_of(w, tier)?;
    let level = t.anchor;
    let count = w.anchor_count(level) as i64;
    let delta = match ward {
        Ward::Rightward => n as i64,
        Ward::Leftward => -(n as i64),
        Ward::Bidirectional => return Err(EngineError::TierNotFound(tier)), // 語法層已擋;防衛
    };
    let mut actions = Vec::new();
    for (si, a) in t.seq.iter().enumerate() {
        // Remove all frozen source edges before adding destinations. A
        // destination may coincide with another edge's source.
        actions.extend(a.links.iter().map(|&old| primitives::delink(tier, si, old)));
        for l in &a.links {
            let ni = l.index as i64 + delta;
            if (0..count).contains(&ni) {
                actions.push(primitives::associate(
                    tier,
                    si,
                    AnchorRef::new(level, ni as u32),
                ));
            }
        }
    }
    Ok(actions)
}

/// `dominate <level>&empty -> @class <方向>`(8.4 repair):每個空節點沿方向找
/// 第一個匹配類別的音段 → `Dominate`。repair 類:不觸發 reparse(A3)。
pub fn dominate_empty(
    w: &Word,
    level: crate::repr::prosody::Level,
    target_class: &[SymId],
    ward: Ward,
) -> Result<Vec<Action>, EngineError> {
    let spans = w
        .prosody
        .level(level)
        .ok_or(EngineError::NotAProsodyLevel(level))?;
    let n = w.skeleton.len() as i64;
    let mut actions = Vec::new();
    for (node, s) in spans.iter().enumerate() {
        if !s.is_empty_node() {
            continue;
        }
        let (start, dir): (i64, i64) = match ward {
            Ward::Leftward => (s.lo as i64 - 1, -1),
            Ward::Rightward => (s.lo as i64, 1),
            Ward::Bidirectional => return Err(EngineError::NotAProsodyLevel(level)), // 語法層已擋
        };
        let mut i = start;
        while (0..n).contains(&i) {
            if target_class.contains(&w.skeleton[i as usize].sym) {
                actions.push(primitives::dominate(level, node, i as u32));
                break;
            }
            i += dir;
        }
    }
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::commit;
    use crate::repr::melody::Autoseg;
    use crate::repr::prosody::{Level, Span};
    use crate::repr::word::Seg;

    const TONE: SymId = SymId(100);
    const H: ValId = ValId(0);
    const M: ValId = ValId(2);

    /// CV.CV 詞(音段 0,2=onset、1,3=核心;μ0=[1,2) μ1=[3,4))+ tone tier。
    fn cvcv(onset_feats: [FeatBits; 2]) -> Word {
        let mut w = Word::new();
        for i in 0..4u32 {
            let feats = if i % 2 == 0 {
                onset_feats[(i / 2) as usize]
            } else {
                FeatBits::EMPTY
            };
            w.skeleton.push(Seg::new(SymId(i), feats));
        }
        w.prosody.syllables.push(Span::new(0, 2));
        w.prosody.syllables.push(Span::new(2, 4));
        w.prosody.moras.push(Span::new(1, 2));
        w.prosody.moras.push(Span::new(3, 4));
        w.melodies.push(MelodyTier::new(
            TONE,
            Level::Mora,
            vec![ValId(0), ValId(1), ValId(2)],
        ));
        w
    }

    fn voiced() -> FeatBits {
        FeatBits(1) // 測試約定:bit0 = (voice,+)
    }

    #[test]
    fn insert_matches_onset_class_per_syllable() {
        // 兩音節 onset 皆 [+voice] → 兩個浮游;皆不匹配 → noop(B8)
        let w = cvcv([voiced(), voiced()]);
        let acts = insert_floating_near(&w, TONE, H, voiced(), InsertProbe::Onset).unwrap();
        assert_eq!(acts.len(), 2);
        let w2 = commit(&w, &acts).unwrap();
        assert_eq!(w2.tier(TONE).unwrap().floating_indices().len(), 2);

        let none = insert_floating_near(&w, TONE, H, FeatBits(2), InsertProbe::Onset).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn dock_uses_projection_i11_and_colands_d27() {
        // 兩浮游、兩 Ø 錨點:投影 0→μ0、1→μ1,各自著陸
        let mut w = cvcv([voiced(), voiced()]);
        w.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(H));
        w.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(M));
        let acts = dock(&w, TONE, Strategy::NEAREST).unwrap();
        let w2 = commit(&w, &acts).unwrap();
        let t = w2.tier(TONE).unwrap();
        assert!(t.seq[0].links.contains(&AnchorRef::new(Level::Mora, 0)));
        assert!(t.seq[1].links.contains(&AnchorRef::new(Level::Mora, 1)));

        // 單一 Ø 錨點、兩浮游 → 共同著陸(D27 全部接上)
        let mut w3 = cvcv([voiced(), voiced()]);
        w3.prosody.moras.pop();
        w3.prosody.syllables[1].hi = 3; // 縮到無第二莫拉的形(僅測著陸)
        w3.skeleton.pop();
        w3.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(H));
        w3.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(M));
        let acts3 = dock(&w3, TONE, Strategy::NEAREST).unwrap();
        let w4 = commit(&w3, &acts3).unwrap();
        let m0 = AnchorRef::new(Level::Mora, 0);
        assert_eq!(w4.tier(TONE).unwrap().bearers_of(m0).len(), 2); // 輪廓
    }

    #[test]
    fn fill_creates_independent_autosegs_d22() {
        let w = cvcv([FeatBits::EMPTY, FeatBits::EMPTY]);
        let acts = fill(&w, TONE, M).unwrap();
        assert_eq!(acts.len(), 2); // 每 Ø 一個
        let w2 = commit(&w, &acts).unwrap();
        let t = w2.tier(TONE).unwrap();
        assert_eq!(t.seq.len(), 2);
        assert!(t.seq.iter().all(|a| a.val == M && a.links.len() == 1)); // 獨立,非延展
    }

    #[test]
    fn rewrite_devoices_onsets_via_inventory_i12() {
        // b=[+voice](bit0)、p=[-voice](bit1);devoicing: [+voice]&onset => [-voice]
        let vplus = FeatBits(0b01);
        let vminus = FeatBits(0b10);
        let mask = FeatBits(0b11); // voice 欄位遮罩
        let mut inv = Inventory::new();
        inv.register(SymId(0), vplus); // 骨架偶數位 = onset b
        let p_sym = SymId(77);
        inv.register(p_sym, vminus);

        let w = cvcv([vplus, vplus]);
        let m = SegMatch {
            feats: vplus,
            class: None,
            pos: Some(SegPos::Onset),
        };
        let out = SegOut::Subs(vec![(mask, vminus)]);
        let acts = rewrite(&w, &inv, &m, &out, &SegEnv::default()).unwrap();
        assert_eq!(acts.len(), 2); // 兩個濁 onset 皆改寫
        let w2 = commit(&w, &acts).unwrap();
        assert_eq!(w2.skeleton[0].sym, p_sym);
        assert_eq!(w2.skeleton[0].feats, vminus);
        assert_eq!(w2.skeleton[2].sym, p_sym);
        // 核心元音(非 onset)不動
        assert_eq!(w2.skeleton[1].sym, SymId(1));
        // 旋律/韻律完全不受影響(長度不變,I12)
        assert_eq!(w2.prosody, w.prosody);

        // 無對應符號 → error(Inventory 缺 [-voice] 時)
        let empty_inv = Inventory::new();
        let err = rewrite(&w, &empty_inv, &m, &out, &SegEnv::default());
        assert!(matches!(
            err.unwrap_err(),
            EngineError::NoSymbolForBundle { .. }
        ));
    }

    #[test]
    fn rewrite_env_boundary_and_neighbor() {
        // 只在詞首:/ # _
        let vplus = FeatBits(0b01);
        let vminus = FeatBits(0b10);
        let mask = FeatBits(0b11);
        let mut inv = Inventory::new();
        inv.register(SymId(50), vminus);
        let w = cvcv([vplus, vplus]);
        let env = SegEnv {
            pre: Some(SegPat::Boundary),
            post: None,
        };
        let m = SegMatch {
            feats: vplus,
            class: None,
            pos: None,
        };
        let out = SegOut::Subs(vec![(mask, vminus)]);
        let acts = rewrite(&w, &inv, &m, &out, &env).unwrap();
        assert_eq!(acts.len(), 1); // 僅 idx 0(詞首);idx 2 前有音段
        assert!(matches!(acts[0], Action::SegRewrite { idx: 0, .. }));
    }

    /// 8.2 形:spread rightward 只填 Ø、遇 blocker 停(D8)。anchor = Segment。
    #[test]
    fn spread_rightward_fills_until_blocker_8_2() {
        // m a t a:nasal tier anchor segment;+nasal 掛 seg0;t 帶 [-son](bit1)
        let mut w = Word::new();
        let son_minus = FeatBits(0b10);
        for (i, f) in [FeatBits::EMPTY, FeatBits::EMPTY, son_minus, FeatBits::EMPTY]
            .iter()
            .enumerate()
        {
            w.skeleton.push(Seg::new(SymId(i as u32), *f));
        }
        w.prosody.syllables.push(Span::new(0, 2));
        w.prosody.syllables.push(Span::new(2, 4));
        w.prosody.moras.push(Span::new(1, 2));
        w.prosody.moras.push(Span::new(3, 4));
        let nasal = SymId(200);
        let plus = ValId(9);
        let mut t = MelodyTier::new(nasal, Level::Segment, vec![plus]);
        t.seq.push(Autoseg::linked(
            plus,
            vec![AnchorRef::new(Level::Segment, 0)],
        ));
        w.melodies.push(t);

        let acts = spread(
            &w,
            nasal,
            plus,
            Ward::Rightward,
            Some(son_minus),
            Domain::Pword,
            false,
            OnConflict::Stop,
        )
        .unwrap();
        let w2 = commit(&w, &acts).unwrap();
        let links = &w2.tier(nasal).unwrap().seq[0].links;
        // 掛 seg0(源)+ seg1(a);seg2 是 blocker 停下,seg3 不達
        assert_eq!(links.len(), 2);
        assert!(links.contains(&AnchorRef::new(Level::Segment, 1)));
        assert!(!links.contains(&AnchorRef::new(Level::Segment, 3)));
    }

    /// 8.5 形:bidirectional 同拍衝突 → 錨點保持 Ø(on-conflict stop,D11);within stem。
    #[test]
    fn spread_bidirectional_conflict_keeps_empty_8_5() {
        // 五莫拉,+ATR 源掛 μ0 與 μ4(兩源相向),中點 μ2 同拍衝突
        let mut w = Word::new();
        for i in 0..5u32 {
            w.skeleton.push(Seg::new(SymId(i), FeatBits::EMPTY));
        }
        w.prosody.syllables.push(Span::new(0, 5));
        for i in 0..5u32 {
            w.prosody.moras.push(Span::new(i, i + 1));
        }
        let atr = SymId(300);
        let plus = ValId(7);
        let mut t = MelodyTier::new(atr, Level::Mora, vec![plus]);
        t.seq
            .push(Autoseg::linked(plus, vec![AnchorRef::new(Level::Mora, 0)]));
        t.seq
            .push(Autoseg::linked(plus, vec![AnchorRef::new(Level::Mora, 4)]));
        w.melodies.push(t);

        let acts = spread(
            &w,
            atr,
            plus,
            Ward::Bidirectional,
            None,
            Domain::Stem, // 無括號:M0 以全詞續跑
            false,
            OnConflict::Stop,
        )
        .unwrap();
        let w2 = commit(&w, &acts).unwrap();
        let t2 = w2.tier(atr).unwrap();
        let m2 = AnchorRef::new(Level::Mora, 2);
        assert!(t2.bearers_of(m2).is_empty(), "同拍衝突錨點保持 Ø(D11)");
        assert!(t2.seq[0].links.contains(&AnchorRef::new(Level::Mora, 1)));
        assert!(t2.seq[1].links.contains(&AnchorRef::new(Level::Mora, 3)));
    }

    /// 8.3 形:shift 右移一莫拉;末端邊掉出 → 浮游(D14)。
    #[test]
    fn shift_moves_edges_and_floats_at_edge_8_3() {
        let mut w = cvcv([FeatBits::EMPTY, FeatBits::EMPTY]);
        {
            let t = w.tier_mut(TONE).unwrap();
            t.seq
                .push(Autoseg::linked(H, vec![AnchorRef::new(Level::Mora, 0)]));
            t.seq
                .push(Autoseg::linked(M, vec![AnchorRef::new(Level::Mora, 1)]));
        }
        let acts = shift(&w, TONE, 1, Ward::Rightward).unwrap();
        let w2 = commit(&w, &acts).unwrap();
        let t = w2.tier(TONE).unwrap();
        assert!(t.seq[0].links.contains(&AnchorRef::new(Level::Mora, 1))); // H → μ1
        assert!(t.seq[1].is_floating()); // M 掉出右緣 → 浮游
    }

    /// 8.4 形:dominate_empty 空莫拉向左找 @vowel 重掛。
    #[test]
    fn dominate_empty_finds_vowel_leftward_8_4() {
        let mut w = Word::new();
        let a_sym = SymId(0);
        w.skeleton.push(Seg::new(a_sym, FeatBits::EMPTY));
        w.prosody.syllables.push(Span::new(0, 1));
        w.prosody.moras.push(Span::new(0, 1));
        w.prosody.moras.push(Span::new(1, 1)); // 空莫拉(coda 脫落後)
        let acts = dominate_empty(&w, Level::Mora, &[a_sym], Ward::Leftward).unwrap();
        assert_eq!(acts.len(), 1);
        let w2 = commit(&w, &acts).unwrap();
        assert_eq!(w2.prosody.moras[1], Span::new(0, 1)); // 長元音
    }

    #[test]
    fn merge_folds_adjacent_runs_into_spread() {
        // L~μ0 L~μ1 → L~μ0~μ1(delete+associate)
        let mut w = cvcv([FeatBits::EMPTY, FeatBits::EMPTY]);
        {
            let t = w.tier_mut(TONE).unwrap();
            t.seq.push(Autoseg::linked(
                ValId(1),
                vec![AnchorRef::new(Level::Mora, 0)],
            ));
            t.seq.push(Autoseg::linked(
                ValId(1),
                vec![AnchorRef::new(Level::Mora, 1)],
            ));
        }
        let acts = merge_adjacent_equal(&w, TONE).unwrap();
        let w2 = commit(&w, &acts).unwrap();
        let t = w2.tier(TONE).unwrap();
        assert_eq!(t.seq.len(), 1);
        assert!(t.seq[0].is_spread());
        // 不同值不合併
        let mut w3 = cvcv([FeatBits::EMPTY, FeatBits::EMPTY]);
        w3.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(H));
        w3.tier_mut(TONE).unwrap().seq.push(Autoseg::floating(M));
        assert!(merge_adjacent_equal(&w3, TONE).unwrap().is_empty());
    }
}
