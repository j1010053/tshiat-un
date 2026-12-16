//! executor:`Program` × `Word` → 推導(每規則一 commit,執行語意 §1)。
//!
//! 同一 simultaneous leaf 的多語句共享一次 Parallel Match(B5):全部在凍結前
//! 狀態上求 Action,合為一個 commit。`Then:` 串接 leaf，`Else:` 依 match 選支。
//! `stage` 決定每個 block domain 的可見域；named rules 仍依來源順序執行。

use std::collections::{BTreeMap, HashMap, HashSet};

use tshiatun_core::diag::{self, Diag};
use tshiatun_core::lifecycle::reparse;
use tshiatun_core::lifecycle::{run, validate, Action, EngineError, VerbClass};
use tshiatun_core::primitives;
use tshiatun_core::repr::intern::{SymId, ValId};
use tshiatun_core::repr::invariant::InvariantIssue;
use tshiatun_core::repr::melody::Links;
use tshiatun_core::repr::prosody::{AnchorRef, Level, Span};
use tshiatun_core::repr::word::{MorphUnit, Word};
use tshiatun_core::verbs;

use crate::ast::{RuleBlock, TierEdit};
use crate::lower::{LoweredRule, LoweredStmt, Program, Stage};

const PROPAGATION_LIMIT: usize = 1_024;

/// 一條規則 commit 後的紀錄(快照序列的一格)。
#[derive(Debug, Clone)]
pub struct StepRecord {
    pub rule: String,
    pub word: Word,
    pub issues: Vec<InvariantIssue>,
    /// 分級診斷(B9):Validation 映射 + 規則層事件(B8 noop、lazy 重剖標記)。
    pub diags: Vec<Diag>,
}

fn local_stmt_fragments(
    p: &Program,
    w: &Word,
    s: &LoweredStmt,
    projection: Option<&ScopeProjection>,
) -> Result<Vec<RemappedAction>, EngineError> {
    let phrase = w;
    let w = projection.map_or(w, |projection| &projection.word);
    let actions = match s {
        LoweredStmt::InsertFloatingNear {
            tier,
            val,
            test,
            probe,
        } => verbs::insert_floating_near(w, *tier, *val, *test, *probe),
        LoweredStmt::Dock { tier, strategy } => verbs::dock(w, *tier, *strategy),
        LoweredStmt::Fill { tier, val } => verbs::fill(w, *tier, *val),
        LoweredStmt::TierEdit(rule) => {
            let melody = w
                .tier(rule.tier)
                .ok_or(EngineError::TierNotFound(rule.tier))?;
            let scope =
                projection.map_or_else(|| verbs::ExecutionScope::whole(phrase), |p| p.scope);
            let remap = |link| match projection {
                Some(p) => p.remap_anchor(link),
                None => Some(link),
            };
            let tier_projection = projection.and_then(|p| p.tier(rule.tier));
            return Ok(rule
                .select(p, phrase, melody, scope, remap)?
                .into_iter()
                .map(|(index, links)| RemappedAction::TierEdit {
                    tier: rule.tier,
                    seq_idx: tier_projection.map_or(index, |tier| tier.seq_map[index]),
                    links,
                    edit: rule.edit,
                })
                .collect());
        }
        LoweredStmt::MergeAdjacentEqual { tier } => verbs::merge_adjacent_equal(w, *tier),
        // Handled before matching (see `read_fresh`).
        LoweredStmt::Reparse => Ok(Vec::new()),
        LoweredStmt::Spread {
            tier,
            val,
            ward,
            blocked_by,
            within,
            through,
            on_conflict,
        } => verbs::spread(
            w,
            *tier,
            *val,
            *ward,
            *blocked_by,
            *within,
            *through,
            *on_conflict,
        ),
        LoweredStmt::Shift { tier, n, ward } => verbs::shift(w, *tier, *n, *ward),
        LoweredStmt::DominateEmpty { level, class, ward } => {
            verbs::dominate_empty(w, *level, class, *ward)
        }
        LoweredStmt::SequenceRewrite {
            expressions,
            filter,
        } => verbs::rewrite_sequence(w, &p.env.inv, expressions, filter.as_ref()),
        LoweredStmt::ScanAssoc {
            tier,
            along,
            dir,
            over,
            val,
            sel,
        } => tshiatun_core::scan::assoc_at(w, *tier, *along, *dir, *over, *val, *sel),
        LoweredStmt::ScanValueRewrite {
            tier,
            along,
            dir,
            over,
            from,
            to,
            pre,
        } => tshiatun_core::scan::value_rewrite(w, *tier, *along, *dir, *over, *from, *to, *pre),
    }?;
    Ok(match projection {
        Some(projection) => actions
            .into_iter()
            .filter_map(|action| projection.remap_action(p, action))
            .flatten()
            .collect(),
        None => actions.into_iter().map(RemappedAction::Concrete).collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DomainSource {
    Whole,
    Morph(usize),
}

/// Stable identity for one stage domain. Morph brackets are rebased but never
/// removed by segment deletion, so their vector slot remains valid across
/// Then:/propagate commits even when the domain itself becomes empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct DomainHandle {
    source: DomainSource,
    include_unlocated_floating: bool,
}

impl DomainHandle {
    fn scope(self, word: &Word) -> Option<verbs::ExecutionScope> {
        match self.source {
            DomainSource::Whole => Some(verbs::ExecutionScope::whole(word)),
            DomainSource::Morph(index) => {
                word.morph.get(index).map(|bracket| verbs::ExecutionScope {
                    lo: bracket.lo,
                    hi: bracket.hi,
                })
            }
        }
    }
}

fn stage_domains(word: &Word, stage: Stage) -> Vec<DomainHandle> {
    let mut words: Vec<_> = word
        .morph
        .iter()
        .enumerate()
        .filter(|(_, bracket)| bracket.unit == MorphUnit::Word)
        .map(|(index, bracket)| {
            (
                index,
                verbs::ExecutionScope {
                    lo: bracket.lo,
                    hi: bracket.hi,
                },
            )
        })
        .collect();
    words.sort_by_key(|(index, scope)| (scope.lo, scope.hi, *index));

    let mut stems: Vec<_> = word
        .morph
        .iter()
        .enumerate()
        .filter(|(_, bracket)| bracket.unit == MorphUnit::Stem)
        .map(|(index, bracket)| {
            (
                index,
                verbs::ExecutionScope {
                    lo: bracket.lo,
                    hi: bracket.hi,
                },
            )
        })
        .collect();
    stems.sort_by_key(|(index, scope)| (scope.lo, scope.hi, *index));

    let sources = match stage {
        Stage::Phrase => vec![DomainSource::Whole],
        Stage::Word if words.is_empty() => vec![DomainSource::Whole],
        Stage::Word => words
            .into_iter()
            .map(|(index, _)| DomainSource::Morph(index))
            .collect(),
        Stage::Stem if words.is_empty() && stems.is_empty() => vec![DomainSource::Whole],
        Stage::Stem if words.is_empty() => stems
            .into_iter()
            .map(|(index, _)| DomainSource::Morph(index))
            .collect(),
        Stage::Stem => {
            let word_slots: Vec<_> = words.iter().map(|(index, _)| *index).collect();
            let mut claimed_stems = Vec::new();
            let mut sources = Vec::new();
            for (word_index, word_scope) in words {
                let contained: Vec<_> = stems
                    .iter()
                    .filter(|(stem_index, stem)| {
                        if claimed_stems.contains(stem_index) {
                            return false;
                        }
                        if stem.lo < stem.hi {
                            return word_scope.lo <= stem.lo && stem.hi <= word_scope.hi;
                        }
                        // A deleted stem at an inter-word seam is spatially
                        // contained by both neighbours. Builder order is
                        // `Word, Stem*, Word, Stem*`, so the nearest preceding
                        // word slot preserves its original parent unambiguously.
                        word_slots
                            .iter()
                            .copied()
                            .filter(|candidate| *candidate < *stem_index)
                            .max()
                            == Some(word_index)
                    })
                    .map(|(index, _)| DomainSource::Morph(*index))
                    .collect();
                if contained.is_empty() {
                    sources.push(DomainSource::Morph(word_index));
                } else {
                    claimed_stems.extend(contained.iter().filter_map(|source| match source {
                        DomainSource::Morph(index) => Some(*index),
                        DomainSource::Whole => None,
                    }));
                    sources.extend(contained);
                }
            }
            sources
        }
    };

    sources
        .into_iter()
        .enumerate()
        .map(|(index, source)| DomainHandle {
            source,
            include_unlocated_floating: index == 0,
        })
        .collect()
}

#[derive(Debug, Clone)]
struct TierProjection {
    name: tshiatun_core::repr::intern::SymId,
    seq_map: Vec<usize>,
    shared: Vec<bool>,
    insert_slots: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
enum RemappedAction {
    Concrete(Action),
    ScopedDelete {
        tier: tshiatun_core::repr::intern::SymId,
        seq_idx: usize,
        links: Links,
        includes_origin: bool,
    },
    TierEdit {
        tier: SymId,
        seq_idx: usize,
        links: Links,
        edit: TierEdit<ValId>,
    },
}

#[derive(Debug, Clone)]
struct ScopeProjection {
    scope: verbs::ExecutionScope,
    word: Word,
    anchor_maps: Vec<(Level, Vec<u32>)>,
    tiers: Vec<TierProjection>,
}

impl ScopeProjection {
    fn anchor_map(&self, level: Level) -> Option<&[u32]> {
        self.anchor_maps
            .iter()
            .find(|(candidate, _)| *candidate == level)
            .map(|(_, map)| map.as_slice())
    }

    fn remap_anchor(&self, anchor: AnchorRef) -> Option<AnchorRef> {
        self.anchor_map(anchor.level)
            .and_then(|map| map.get(anchor.index as usize))
            .copied()
            .map(|index| AnchorRef::new(anchor.level, index))
    }

    fn tier(&self, name: tshiatun_core::repr::intern::SymId) -> Option<&TierProjection> {
        self.tiers.iter().find(|tier| tier.name == name)
    }

    fn remap_action(&self, p: &Program, action: Action) -> Option<Vec<RemappedAction>> {
        match action {
            Action::Associate {
                tier,
                seq_idx,
                anchor,
            } => Some(vec![RemappedAction::Concrete(Action::Associate {
                tier,
                seq_idx: *self.tier(tier)?.seq_map.get(seq_idx)?,
                anchor: self.remap_anchor(anchor)?,
            })]),
            Action::Delink {
                tier,
                seq_idx,
                anchor,
                ..
            } => Some(vec![RemappedAction::Concrete(primitives::delink(
                tier,
                *self.tier(tier)?.seq_map.get(seq_idx)?,
                self.remap_anchor(anchor)?,
            ))]),
            Action::Insert {
                tier,
                at,
                val,
                links,
                origin,
                ..
            } => {
                let projection = self.tier(tier)?;
                let local_slot = at.unwrap_or(projection.seq_map.len());
                let at = Some(*projection.insert_slots.get(local_slot)?);
                let mut mapped_links = Links::new();
                for link in links {
                    mapped_links.push(self.remap_anchor(link)?);
                }
                let origin = match origin {
                    Some(index) => Some(
                        *self
                            .anchor_map(self.word.tier(tier)?.anchor)?
                            .get(index as usize)?,
                    ),
                    None => None,
                };
                Some(vec![RemappedAction::Concrete(Action::Insert {
                    tier,
                    at,
                    val,
                    links: mapped_links,
                    origin,
                    inherit_from: None,
                })])
            }
            Action::Delete { tier, seq_idx } => {
                let projection = self.tier(tier)?;
                let global_seq_idx = *projection.seq_map.get(seq_idx)?;
                if *projection.shared.get(seq_idx)? {
                    let local = self.word.tier(tier)?.seq.get(seq_idx)?;
                    let mut links = Links::new();
                    for &anchor in &local.links {
                        links.push(self.remap_anchor(anchor)?);
                    }
                    Some(vec![RemappedAction::ScopedDelete {
                        tier,
                        seq_idx: global_seq_idx,
                        links,
                        includes_origin: local.origin.is_some(),
                    }])
                } else {
                    Some(vec![RemappedAction::Concrete(Action::Delete {
                        tier,
                        seq_idx: global_seq_idx,
                    })])
                }
            }
            Action::Dominate {
                level,
                node,
                target,
            } => {
                let lower = lower_level(p, level)?;
                Some(vec![RemappedAction::Concrete(Action::Dominate {
                    level,
                    node: *self.anchor_map(level)?.get(node)? as usize,
                    target: *self.anchor_map(lower)?.get(target as usize)?,
                })])
            }
            Action::Release {
                level,
                node,
                target,
            } => {
                let lower = lower_level(p, level)?;
                Some(vec![RemappedAction::Concrete(Action::Release {
                    level,
                    node: *self.anchor_map(level)?.get(node)? as usize,
                    target: *self.anchor_map(lower)?.get(target as usize)?,
                })])
            }
            Action::SegRewrite { idx, sym, feats } => {
                Some(vec![RemappedAction::Concrete(Action::SegRewrite {
                    idx: *self.anchor_map(Level::Segment)?.get(idx)? as usize,
                    sym,
                    feats,
                })])
            }
            Action::SegDelete { idx } => Some(vec![RemappedAction::Concrete(Action::SegDelete {
                idx: *self.anchor_map(Level::Segment)?.get(idx)? as usize,
            })]),
            Action::SegInsert {
                at,
                sym,
                feats,
                affinity,
            } => {
                // Insertion points run 0..=len, so the past-the-end coordinate
                // maps to just after the scope's last segment.
                let map = self.anchor_map(Level::Segment)?;
                let at = match map.get(at) {
                    Some(&index) => index as usize,
                    None if at == map.len() => map.last().map_or(0, |&last| last as usize + 1),
                    None => return None,
                };
                Some(vec![RemappedAction::Concrete(Action::SegInsert {
                    at,
                    sym,
                    feats,
                    affinity,
                })])
            }
        }
    }
}

fn lower_level(p: &Program, level: Level) -> Option<Level> {
    level.lower().or_else(|| match level {
        Level::Custom(id) => p.env.domains.get(id).map(|definition| definition.lower),
        _ => None,
    })
}

fn project_segment_layer(spans: &[Span], scope: verbs::ExecutionScope) -> (Vec<Span>, Vec<u32>) {
    let mut projected = Vec::new();
    let mut map = Vec::new();
    for (index, span) in spans.iter().enumerate() {
        let lo = span.lo.max(scope.lo);
        let hi = span.hi.min(scope.hi);
        let empty_inside = span.lo == span.hi && scope.lo <= span.lo && span.lo <= scope.hi;
        if lo < hi || empty_inside {
            let mut local = *span;
            local.lo = lo - scope.lo;
            local.hi = hi - scope.lo;
            projected.push(local);
            map.push(index as u32);
        }
    }
    (projected, map)
}

fn project_upper_layer(spans: &[Span], lower_map: &[u32]) -> (Vec<Span>, Vec<u32>) {
    let Some(&first) = lower_map.first() else {
        return (Vec::new(), Vec::new());
    };
    let end = lower_map.last().copied().unwrap_or(first) + 1;
    let mut projected = Vec::new();
    let mut map = Vec::new();
    for (index, span) in spans.iter().enumerate() {
        if first <= span.lo && span.hi <= end {
            let covers_only_visible =
                (span.lo..span.hi).all(|daughter| lower_map.binary_search(&daughter).is_ok());
            if covers_only_visible || span.lo == span.hi {
                let mut local = *span;
                local.lo -= first;
                local.hi -= first;
                projected.push(local);
                map.push(index as u32);
            }
        }
    }
    (projected, map)
}

fn project_scope(
    p: &Program,
    source: &Word,
    scope: verbs::ExecutionScope,
    domain: DomainHandle,
) -> ScopeProjection {
    let mut word = Word::new();
    word.skeleton = source.skeleton[scope.lo as usize..scope.hi as usize].to_vec();
    word.stale = source.stale;

    let segment_map: Vec<u32> = (scope.lo..scope.hi).collect();
    let (moras, mora_map) = project_segment_layer(&source.prosody.moras, scope);
    let (syllables, syllable_map) = project_segment_layer(&source.prosody.syllables, scope);
    let (feet, foot_map) = project_upper_layer(&source.prosody.feet, &syllable_map);
    let (pwords, pword_map) = project_upper_layer(&source.prosody.pwords, &foot_map);
    word.prosody.moras = moras;
    word.prosody.syllables = syllables;
    word.prosody.feet = feet;
    word.prosody.pwords = pwords;

    let mut anchor_maps = vec![
        (Level::Segment, segment_map),
        (Level::Mora, mora_map),
        (Level::Syllable, syllable_map),
        (Level::Foot, foot_map),
        (Level::Pword, pword_map),
    ];

    // Custom domains form a declared lower-to-upper chain. Iterate until every
    // level whose lower map is available has been projected.
    let mut pending: Vec<_> = source.prosody.extra.iter().collect();
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|(id, spans)| {
            let level = Level::Custom(*id);
            let Some(lower) = lower_level(p, level) else {
                return false;
            };
            let Some(lower_map) = anchor_maps
                .iter()
                .find(|(candidate, _)| *candidate == lower)
                .map(|(_, map)| map.as_slice())
            else {
                return true;
            };
            let (local, map) = project_upper_layer(spans, lower_map);
            word.prosody.extra.push((*id, local));
            anchor_maps.push((level, map));
            false
        });
        if pending.len() == before {
            break;
        }
    }

    for bracket in &source.morph {
        let lo = bracket.lo.max(scope.lo);
        let hi = bracket.hi.min(scope.hi);
        if lo < hi || (bracket.lo == bracket.hi && scope.lo <= lo && lo <= scope.hi) {
            word.morph.push(tshiatun_core::repr::word::Bracket {
                unit: bracket.unit,
                lo: lo - scope.lo,
                hi: hi - scope.lo,
            });
        }
    }

    let mut tier_projections = Vec::new();
    for tier in &source.melodies {
        let anchor_map = anchor_maps
            .iter()
            .find(|(level, _)| *level == tier.anchor)
            .map(|(_, map)| map.as_slice())
            .unwrap_or(&[]);
        let mut local_tier = tier.clone();
        local_tier.seq.clear();
        let mut seq_map = Vec::new();
        let mut shared = Vec::new();
        for (seq_index, autoseg) in tier.seq.iter().enumerate() {
            let mut local = autoseg.clone();
            local.links.clear();
            for link in &autoseg.links {
                if let Some(local_index) = anchor_maps
                    .iter()
                    .find(|(level, _)| *level == link.level)
                    .and_then(|(_, map)| map.iter().position(|global| *global == link.index))
                {
                    local
                        .links
                        .push(AnchorRef::new(link.level, local_index as u32));
                }
            }
            let origin_is_owned = match domain.source {
                DomainSource::Whole => true,
                DomainSource::Morph(index) if !autoseg.origin_morphs.is_empty() => {
                    autoseg.origin_morphs.contains(&index)
                }
                DomainSource::Morph(_) => autoseg
                    .origin
                    .is_some_and(|origin| anchor_map.contains(&origin)),
            };
            // `origin` locates a floating autosegment. A linked autosegment is
            // visible only through its actual links; retaining a stale origin
            // must not expose it to a second word.
            local.origin = (autoseg.links.is_empty() && origin_is_owned)
                .then(|| {
                    autoseg.origin.map(|origin| {
                        anchor_map.iter().filter(|global| **global < origin).count() as u32
                    })
                })
                .flatten();
            let unlocated = autoseg.links.is_empty() && autoseg.origin.is_none();
            if !local.links.is_empty()
                || local.origin.is_some()
                || (domain.include_unlocated_floating && unlocated)
            {
                shared.push(local.links.len() != autoseg.links.len());
                seq_map.push(seq_index);
                local_tier.seq.push(local);
            }
        }
        let mut insert_slots = Vec::with_capacity(seq_map.len() + 1);
        let empty_slot = anchor_map
            .first()
            .and_then(|scope_start| {
                tier.seq.iter().position(|autoseg| {
                    let first_link = autoseg
                        .links
                        .iter()
                        .filter(|link| link.level == tier.anchor)
                        .map(|link| link.index)
                        .min();
                    first_link
                        .or(autoseg.origin)
                        .is_some_and(|coordinate| coordinate >= *scope_start)
                })
            })
            .unwrap_or(tier.seq.len());
        for local_index in 0..=seq_map.len() {
            let global = if local_index < seq_map.len() {
                seq_map[local_index]
            } else {
                seq_map.last().map(|index| index + 1).unwrap_or(empty_slot)
            };
            insert_slots.push(global);
        }
        tier_projections.push(TierProjection {
            name: tier.name,
            seq_map,
            shared,
            insert_slots,
        });
        word.melodies.push(local_tier);
    }

    ScopeProjection {
        scope,
        word,
        anchor_maps,
        tiers: tier_projections,
    }
}

fn statement_fragments(
    p: &Program,
    w: &Word,
    statement: &LoweredStmt,
    domains: &[DomainHandle],
) -> Result<Vec<RemappedAction>, EngineError> {
    let scopes: Vec<_> = domains
        .iter()
        .filter_map(|domain| domain.scope(w))
        .collect();
    if scopes.is_empty() {
        return Ok(Vec::new());
    }

    if let LoweredStmt::SequenceRewrite {
        expressions,
        filter,
    } = statement
    {
        return verbs::rewrite_sequence_scoped(
            w,
            &p.env.inv,
            expressions,
            filter.as_ref(),
            &scopes,
        )
        .map(|actions| actions.into_iter().map(RemappedAction::Concrete).collect());
    }

    if domains.len() == 1 && domains[0].source == DomainSource::Whole {
        return local_stmt_fragments(p, w, statement, None);
    }

    let mut remapped = Vec::new();
    for domain in domains {
        let Some(scope) = domain.scope(w) else {
            continue;
        };
        let projection = project_scope(p, w, scope, *domain);
        for global in local_stmt_fragments(p, w, statement, Some(&projection))? {
            match &global {
                RemappedAction::TierEdit { .. }
                | RemappedAction::Concrete(Action::Insert { .. } | Action::SegInsert { .. }) => {
                    remapped.push(global);
                }
                _ if !remapped.contains(&global) => remapped.push(global),
                _ => {}
            }
        }
    }
    Ok(remapped)
}

fn finish_fragments(p: &Program, w: &Word, remapped: Vec<RemappedAction>) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut scoped_deletes: Vec<(tshiatun_core::repr::intern::SymId, usize, Links, bool)> =
        Vec::new();
    let mut tier_edits = BTreeMap::<_, HashMap<_, _>>::new();
    for remapped_action in remapped {
        match remapped_action {
            RemappedAction::Concrete(action) => {
                if matches!(&action, Action::Insert { .. } | Action::SegInsert { .. })
                    || !actions.contains(&action)
                {
                    actions.push(action);
                }
            }
            RemappedAction::ScopedDelete {
                tier,
                seq_idx,
                links,
                includes_origin,
            } => {
                if let Some((_, _, covered, origin_covered)) = scoped_deletes
                    .iter_mut()
                    .find(|(candidate, index, _, _)| *candidate == tier && *index == seq_idx)
                {
                    for link in links {
                        if !covered.contains(&link) {
                            covered.push(link);
                        }
                    }
                    *origin_covered |= includes_origin;
                } else {
                    scoped_deletes.push((tier, seq_idx, links, includes_origin));
                }
            }
            RemappedAction::TierEdit {
                tier,
                seq_idx,
                links,
                edit,
            } => {
                // Each link (or the floating node) is claimed in source order.
                let claims = tier_edits.entry((tier, seq_idx)).or_default();
                if links.is_empty() {
                    claims.entry(None).or_insert(edit);
                } else {
                    for link in links {
                        claims.entry(Some(link)).or_insert(edit);
                    }
                }
            }
        }
    }

    let mut deleted: HashSet<_> = actions
        .iter()
        .filter_map(|action| match *action {
            Action::Delete { tier, seq_idx } => Some((tier, seq_idx)),
            _ => None,
        })
        .collect();
    for (tier, seq_idx, covered, origin_covered) in scoped_deletes {
        if deleted.contains(&(tier, seq_idx)) {
            continue;
        }
        let Some(autoseg) = w.tier(tier).and_then(|tier| tier.seq.get(seq_idx)) else {
            continue;
        };
        let complete = autoseg.links.iter().all(|link| covered.contains(link))
            && (!autoseg.links.is_empty() || autoseg.origin.is_none() || origin_covered);
        if complete {
            deleted.insert((tier, seq_idx));
            actions.push(Action::Delete { tier, seq_idx });
        } else if let Some(claims) = tier_edits.get_mut(&(tier, seq_idx)) {
            // A shared node can be removed by a structural verb in one
            // domain and by an explicit edit in another domain.
            claims.extend(
                covered
                    .into_iter()
                    .map(|anchor| (Some(anchor), TierEdit::Delete)),
            );
        } else {
            for anchor in covered {
                let action = primitives::delink(tier, seq_idx, anchor);
                if !actions.contains(&action) {
                    actions.push(action);
                }
            }
        }
    }
    for ((tier, seq_idx), claims) in tier_edits {
        if !deleted.contains(&(tier, seq_idx)) {
            finish_tier_edit(p, w, tier, seq_idx, &claims, &mut actions);
        }
    }
    normalize_insert_order(&mut actions);
    actions
}

fn finish_tier_edit(
    p: &Program,
    w: &Word,
    tier: SymId,
    seq_idx: usize,
    claims: &HashMap<Option<AnchorRef>, TierEdit<ValId>>,
    actions: &mut Vec<Action>,
) {
    let Some(source) = w.tier(tier).and_then(|tier| tier.seq.get(seq_idx)) else {
        return;
    };
    let all_same = if source.is_floating() {
        claims.get(&None)
    } else {
        claims.get(&Some(source.links[0])).filter(|edit| {
            source
                .links
                .iter()
                .all(|link| claims.get(&Some(*link)) == Some(*edit))
        })
    };
    match all_same {
        Some(TierEdit::Delete) => {
            actions.push(primitives::delete(tier, seq_idx));
            return;
        }
        Some(TierEdit::Replace(val)) => {
            if *val != source.val {
                actions.push(primitives::delete(tier, seq_idx));
                actions.push(Action::Insert {
                    tier,
                    at: Some(seq_idx),
                    val: *val,
                    links: source.links.clone(),
                    origin: source.origin,
                    inherit_from: Some(seq_idx),
                });
            }
            return;
        }
        _ => {}
    }

    let links =
        tshiatun_core::lifecycle::commit::links_after_edits(tier, seq_idx, &source.links, actions);
    let changes_value = links.iter().any(|link| {
        matches!(
            claims.get(&Some(*link)), Some(TierEdit::Replace(val)) if *val != source.val
        )
    });
    if !changes_value {
        // The leftmost explicitly detached link supplies the location if the
        // last association disappears. Partial detachment keeps the node intact.
        let origin = source
            .links
            .iter()
            .find(|link| claims.get(&Some(**link)) == Some(&TierEdit::Delink));
        for &anchor in &source.links {
            if matches!(
                claims.get(&Some(anchor)),
                Some(TierEdit::Delete | TierEdit::Delink)
            ) {
                let floating_origin = (origin == Some(&anchor))
                    .then(|| w.anchor_morphs(anchor, Some(&p.env.domains)));
                actions.push(Action::Delink {
                    tier,
                    seq_idx,
                    anchor,
                    floating_origin,
                });
            }
        }
        return;
    }

    // Only a partial relabel splits a node. Edges introduced by a sibling
    // verb retain the source value and removed edges stay absent.
    let mut runs: Vec<(ValId, Links)> = Vec::new();
    for link in links {
        let val = match claims.get(&Some(link)) {
            Some(TierEdit::Delete | TierEdit::Delink) => continue,
            Some(TierEdit::Replace(val)) => *val,
            None => source.val,
        };
        if let Some((_, group)) = runs.last_mut().filter(|(last, _)| *last == val) {
            group.push(link);
        } else {
            runs.push((val, std::iter::once(link).collect()));
        }
    }
    actions.push(primitives::delete(tier, seq_idx));
    for (val, links) in runs {
        actions.push(Action::Insert {
            tier,
            at: Some(seq_idx),
            val,
            links,
            origin: None,
            inherit_from: None,
        });
    }
}

fn normalize_insert_order(actions: &mut [Action]) {
    let mut inserts: Vec<_> = actions
        .iter()
        .filter(|action| matches!(action, Action::Insert { .. }))
        .cloned()
        .collect();
    inserts.sort_by_key(|action| match action {
        Action::Insert {
            tier,
            at,
            links,
            origin,
            ..
        } => {
            let coordinate = links
                .iter()
                .map(|anchor| anchor.index)
                .min()
                .or(*origin)
                .unwrap_or(u32::MAX);
            (tier.0, at.unwrap_or(usize::MAX), coordinate)
        }
        _ => unreachable!("only insert actions were collected"),
    });

    let mut inserts = inserts.into_iter();
    for action in actions {
        if matches!(action, Action::Insert { .. }) {
            *action = inserts.next().expect("insert count is unchanged");
        }
    }
}

fn plan_statements(
    p: &Program,
    w: &Word,
    statements: &[LoweredStmt],
    domains: &[DomainHandle],
) -> Result<Vec<RemappedAction>, EngineError> {
    let mut fragments = Vec::new();
    for statement in statements {
        fragments.extend(statement_fragments(p, w, statement, domains)?);
    }
    Ok(fragments)
}

fn matched_domains(
    p: &Program,
    w: &Word,
    statements: &[LoweredStmt],
    domains: &[DomainHandle],
) -> Result<Vec<DomainHandle>, EngineError> {
    let mut matched = Vec::new();
    for &domain in domains {
        if !plan_statements(p, w, statements, &[domain])?.is_empty() {
            matched.push(domain);
        }
    }
    Ok(matched)
}

fn class_of(statements: &[LoweredStmt]) -> VerbClass {
    class_of_groups(&[statements])
}

fn class_of_groups(groups: &[&[LoweredStmt]]) -> VerbClass {
    // repair 類(dominate/release)不觸發 reparse(A3);全 repair 規則 → Repair
    let statement_count = groups.iter().map(|group| group.len()).sum::<usize>();
    if statement_count > 0
        && groups
            .iter()
            .flat_map(|group| (*group).iter())
            .all(|statement| matches!(statement, LoweredStmt::DominateEmpty { .. }))
    {
        return VerbClass::Repair;
    }
    let reads_prosody = groups.iter().flat_map(|group| (*group).iter()).any(|s| {
        matches!(s, LoweredStmt::TierEdit(rule) if rule.context.is_some())
            || matches!(
                s,
                LoweredStmt::InsertFloatingNear { .. }
                    | LoweredStmt::Dock { .. }
                    | LoweredStmt::Fill { .. }
                    | LoweredStmt::Spread { .. }
                    | LoweredStmt::Shift { .. }
                    | LoweredStmt::SequenceRewrite { .. }
                    | LoweredStmt::ScanAssoc { .. }
                    | LoweredStmt::ScanValueRewrite { .. }
            )
    });
    if reads_prosody {
        VerbClass::Query
    } else {
        VerbClass::Melodic
    }
}

#[derive(Debug)]
struct BlockOutcome {
    word: Word,
    matched: bool,
    reparse: Reparse,
}

/// Lazy reparses a rule triggered (D23), reported as info.
#[derive(Debug, Clone, Copy, Default)]
struct Reparse {
    triggered: bool,
    floated: usize,
}

impl Reparse {
    fn absorb(&mut self, other: Reparse) {
        self.triggered |= other.triggered;
        self.floated += other.floated;
    }
}

/// D23: a query rule reads fresh prosody, so stale moras and syllables are
/// reparsed right before it matches. Repair and melody-only rules read the
/// stale structure; lifecycle step 5 only marks it. An explicit `reparse`
/// statement always reparses.
fn read_fresh(
    p: &Program,
    word: &Word,
    groups: &[&[LoweredStmt]],
    note: &mut Reparse,
) -> Option<Word> {
    let explicit = groups
        .iter()
        .any(|group| group.contains(&LoweredStmt::Reparse));
    let implicit = class_of_groups(groups) == VerbClass::Query && reparse::is_stale(word);
    if !explicit && !implicit {
        return None;
    }
    let (fresh, report) = reparse::reparse(word, &p.parse_spec());
    note.triggered = true;
    note.floated += report.floated;
    Some(fresh)
}

fn run_simultaneous_in_domains(
    p: &Program,
    statements: &[LoweredStmt],
    before: &Word,
    domains: &[DomainHandle],
) -> Result<BlockOutcome, EngineError> {
    let mut reparse = Reparse::default();
    let fresh = read_fresh(p, before, &[statements], &mut reparse);
    let before = fresh.as_ref().unwrap_or(before);
    let fragments = plan_statements(p, before, statements, domains)?;
    if fragments.is_empty() {
        return Ok(BlockOutcome {
            word: before.clone(),
            matched: statements.contains(&LoweredStmt::Reparse),
            reparse,
        });
    }

    let actions = finish_fragments(p, before, fragments);
    let outcome = run(before, &actions, class_of(statements))?;
    Ok(BlockOutcome {
        word: outcome.word,
        matched: true,
        reparse,
    })
}

fn stage_one_leaf(block: &RuleBlock<LoweredStmt>) -> Option<(&[LoweredStmt], bool)> {
    match block {
        RuleBlock::Simultaneous(statements) => Some((statements, false)),
        RuleBlock::Propagate(inner) => match inner.as_ref() {
            RuleBlock::Simultaneous(statements) => Some((statements, true)),
            _ => None,
        },
        _ => None,
    }
}

struct SelectedLeaf<'a> {
    statements: &'a [LoweredStmt],
    domains: Vec<DomainHandle>,
    propagate: bool,
}

fn run_selected_leaves(
    p: &Program,
    rule_name: &str,
    before: &Word,
    mut selected: Vec<SelectedLeaf<'_>>,
) -> Result<BlockOutcome, EngineError> {
    if selected.is_empty() {
        return Ok(BlockOutcome {
            word: before.clone(),
            matched: false,
            reparse: Reparse::default(),
        });
    }

    let mut word = before.clone();
    let mut seen = vec![word.clone()];
    let mut reparse = Reparse::default();
    let mut iteration = 0usize;
    let mut first_round = true;

    loop {
        let reading: Vec<&[LoweredStmt]> = selected
            .iter()
            .filter(|leaf| first_round || leaf.propagate)
            .map(|leaf| leaf.statements)
            .collect();
        if let Some(fresh) = read_fresh(p, &word, &reading, &mut reparse) {
            word = fresh;
        }
        let mut fragments = Vec::new();
        let mut active = Vec::new();
        let mut groups = Vec::new();
        for leaf in selected {
            if !first_round && !leaf.propagate {
                continue;
            }
            let domains = matched_domains(p, &word, leaf.statements, &leaf.domains)?;
            if domains.is_empty() {
                continue;
            }
            fragments.extend(plan_statements(p, &word, leaf.statements, &domains)?);
            groups.push(leaf.statements);
            if leaf.propagate {
                active.push(SelectedLeaf {
                    statements: leaf.statements,
                    domains,
                    propagate: true,
                });
            }
        }

        if fragments.is_empty() {
            return Ok(BlockOutcome {
                word,
                matched: true,
                reparse,
            });
        }

        let actions = finish_fragments(p, &word, fragments);
        let outcome = run(&word, &actions, class_of_groups(&groups))?;
        iteration += 1;
        let next = outcome.word;
        if active.is_empty() || next == word {
            return Ok(BlockOutcome {
                word: next,
                matched: true,
                reparse,
            });
        }
        if let Some(error) = propagation_guard(p, rule_name, iteration, &seen, &next) {
            return Err(error);
        }
        seen.push(next.clone());
        word = next;
        selected = active;
        first_round = false;
    }
}

fn run_first_matching_stage_one(
    p: &Program,
    rule_name: &str,
    blocks: &[RuleBlock<LoweredStmt>],
    before: &Word,
    domains: &[DomainHandle],
) -> Result<BlockOutcome, EngineError> {
    let leaves: Vec<&[LoweredStmt]> = blocks
        .iter()
        .filter_map(|block| stage_one_leaf(block).map(|(statements, _)| statements))
        .collect();
    let mut reparse = Reparse::default();
    let fresh = read_fresh(p, before, &leaves, &mut reparse);
    let before = fresh.as_ref().unwrap_or(before);
    let mut remaining = domains.to_vec();
    let mut selected = Vec::new();
    for block in blocks {
        let (statements, propagate) =
            stage_one_leaf(block).expect("caller checked Stage 1 alternative shape");
        let matched = matched_domains(p, before, statements, &remaining)?;
        if matched.is_empty() {
            continue;
        }
        remaining.retain(|domain| !matched.contains(domain));
        selected.push(SelectedLeaf {
            statements,
            domains: matched,
            propagate,
        });
        if remaining.is_empty() {
            break;
        }
    }
    let mut outcome = run_selected_leaves(p, rule_name, before, selected)?;
    reparse.absorb(outcome.reparse);
    outcome.reparse = reparse;
    Ok(outcome)
}

fn run_first_matching_fallback(
    p: &Program,
    rule_name: &str,
    blocks: &[RuleBlock<LoweredStmt>],
    before: &Word,
    domains: &[DomainHandle],
) -> Result<BlockOutcome, EngineError> {
    let mut word = before.clone();
    let mut matched = false;
    let mut reparse = Reparse::default();
    for &domain in domains.iter().rev() {
        let domain_before = word.clone();
        for block in blocks {
            let outcome = run_block_in_domains(p, rule_name, block, &domain_before, &[domain])?;
            if outcome.matched {
                word = outcome.word;
                matched = true;
                reparse.absorb(outcome.reparse);
                break;
            }
        }
    }
    Ok(BlockOutcome {
        word,
        matched,
        reparse,
    })
}

fn run_block_in_domains(
    p: &Program,
    rule_name: &str,
    block: &RuleBlock<LoweredStmt>,
    before: &Word,
    domains: &[DomainHandle],
) -> Result<BlockOutcome, EngineError> {
    match block {
        RuleBlock::Simultaneous(statements) => {
            run_simultaneous_in_domains(p, statements, before, domains)
        }
        RuleBlock::Sequential(blocks) => {
            let mut word = before.clone();
            let mut matched = false;
            let mut reparse = Reparse::default();
            for block in blocks {
                let outcome = run_block_in_domains(p, rule_name, block, &word, domains)?;
                word = outcome.word;
                matched |= outcome.matched;
                reparse.absorb(outcome.reparse);
            }
            Ok(BlockOutcome {
                word,
                matched,
                reparse,
            })
        }
        RuleBlock::FirstMatching(blocks) => {
            if blocks.iter().all(|block| stage_one_leaf(block).is_some()) {
                run_first_matching_stage_one(p, rule_name, blocks, before, domains)
            } else {
                // Grouped/nested surface syntax is not part of Stage 1. Keep
                // recursive IR executable without weakening the flat fast path.
                run_first_matching_fallback(p, rule_name, blocks, before, domains)
            }
        }
        RuleBlock::Propagate(block) => {
            let mut word = before.clone();
            let mut seen = vec![word.clone()];
            let mut matched = false;
            let mut reparse = Reparse::default();
            let mut iteration = 0usize;
            loop {
                let outcome = run_block_in_domains(p, rule_name, block, &word, domains)?;
                reparse.absorb(outcome.reparse);
                if !outcome.matched {
                    return Ok(BlockOutcome {
                        word,
                        matched,
                        reparse,
                    });
                }
                matched = true;
                iteration += 1;
                let next = outcome.word;
                if next == word {
                    return Ok(BlockOutcome {
                        word: next,
                        matched,
                        reparse,
                    });
                }
                if let Some(error) = propagation_guard(p, rule_name, iteration, &seen, &next) {
                    return Err(error);
                }
                seen.push(next.clone());
                word = next;
            }
        }
    }
}

fn run_block_once(
    p: &Program,
    rule: &LoweredRule,
    before: &Word,
) -> Result<BlockOutcome, EngineError> {
    let domains = stage_domains(before, rule.stage);
    run_block_in_domains(p, &rule.name, &rule.body, before, &domains)
}

/// 末端拼讀(檔內有 `Spell-out:` 宣告時;C11 純函數)。
pub fn surface(p: &Program, w: &Word) -> Option<Result<String, EngineError>> {
    p.spellout
        .as_ref()
        .map(|spec| tshiatun_core::spellout::spell_out(w, &p.env, spec))
}

/// Render a structured phrase, preserving word spaces and explicit `+` stem
/// seams while still using the configured spell-out policy for each segment.
pub fn surface_phrase(p: &Program, w: &Word) -> Result<String, EngineError> {
    let tokens: Vec<String> = match surface(p, w) {
        Some(result) => result?.split(' ').map(str::to_owned).collect(),
        None => plain_tokens(p, w),
    };
    Ok(join_with_seams(w, &tokens))
}

/// One token per skeleton segment, no spell-out. `?` for a symbol the table
/// cannot resolve, so this never fails.
fn plain_tokens(p: &Program, w: &Word) -> Vec<String> {
    w.skeleton
        .iter()
        .map(|segment| p.env.syms.resolve(segment.sym).unwrap_or("?").to_owned())
        .collect()
}

/// Join per-segment tokens, restoring word spaces and explicit `+` stem seams.
fn join_with_seams(w: &Word, tokens: &[String]) -> String {
    let mut words: Vec<_> = w
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Word)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    words.sort_unstable();
    let word_seams: Vec<u32> = words
        .windows(2)
        .filter_map(|pair| (pair[0].1 == pair[1].0).then_some(pair[0].1))
        .collect();

    let mut stems: Vec<_> = w
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Stem)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    stems.sort_unstable();
    let stem_seams: Vec<u32> = stems
        .windows(2)
        .filter_map(|pair| {
            let seam = pair[0].1;
            let inside_one_word = words
                .iter()
                .any(|word| word.0 <= pair[0].0 && pair[1].1 <= word.1);
            (seam == pair[1].0 && inside_one_word).then_some(seam)
        })
        .collect();

    let mut output = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 {
            let coordinate = index as u32;
            if word_seams.contains(&coordinate) {
                output.push(' ');
            } else if stem_seams.contains(&coordinate) {
                output.push('+');
            }
        }
        output.push_str(token);
    }
    output
}

/// How many versions of the word a divergence report carries.
const DIVERGENCE_TRAIL: usize = 5;

/// How wide one version may print before its middle is elided.
const DIVERGENCE_WIDTH: usize = 40;

/// The tail of a propagation's history, ending at the version that tripped the
/// guard. Spell-out is deliberately skipped: a divergence report must not be
/// able to fail on its way out.
fn divergence_trail(p: &Program, seen: &[Word], next: &Word) -> Vec<String> {
    let history: Vec<&Word> = seen.iter().chain(std::iter::once(next)).collect();
    history[history.len().saturating_sub(DIVERGENCE_TRAIL)..]
        .iter()
        .map(|word| abbreviate(&join_with_seams(word, &plain_tokens(p, word)), word))
        .collect()
}

/// One version of the word, elided in the middle once it stops being readable.
/// A rule that diverges by growing reaches hundreds of segments per pass, and
/// five of those unabridged is not a report anyone can read — past that width
/// the segment count is the part that actually shows the growth.
fn abbreviate(rendered: &str, word: &Word) -> String {
    let chars: Vec<char> = rendered.chars().collect();
    if chars.len() <= DIVERGENCE_WIDTH {
        return rendered.to_owned();
    }
    let edge = DIVERGENCE_WIDTH / 2;
    let head: String = chars[..edge].iter().collect();
    let tail: String = chars[chars.len() - edge..].iter().collect();
    format!("{head}…{tail} ({} segments)", word.skeleton.len())
}

/// Both propagation guards, in the order they must fire. `None` = keep going.
///
/// A cycle is caught exactly, by having seen the state before. Monotonic growth
/// (`* => e / _ p`) never repeats a state, so only the iteration limit stops it.
fn propagation_guard(
    p: &Program,
    rule: &str,
    iteration: usize,
    seen: &[Word],
    next: &Word,
) -> Option<EngineError> {
    if iteration >= PROPAGATION_LIMIT {
        return Some(EngineError::PropagationLimit {
            rule: rule.to_owned(),
            limit: PROPAGATION_LIMIT,
            trail: divergence_trail(p, seen, next),
        });
    }
    seen.contains(next).then(|| EngineError::PropagationCycle {
        rule: rule.to_owned(),
        steps: iteration,
        trail: divergence_trail(p, seen, next),
    })
}

/// 對 Word/phrase 跑整個規則序列；每個 named block 回傳一筆最終快照。
pub fn run_program(p: &Program, input: Word) -> Result<Vec<StepRecord>, EngineError> {
    let mut w = input;
    let all_rules = p
        .deromanizer
        .iter()
        .chain(p.rules.iter())
        .chain(p.romanizer.iter());
    let mut records = Vec::with_capacity(p.deromanizer.len() + p.rules.len() + p.romanizer.len());
    for rule in all_rules {
        let mut seen = vec![w.clone()];
        let mut iteration = 0usize;
        let mut matched = false;
        let mut reparse = Reparse::default();
        loop {
            let outcome = run_block_once(p, rule, &w)?;
            matched |= outcome.matched;
            reparse.absorb(outcome.reparse);
            let next = outcome.word;
            iteration += 1;
            if !rule.propagate || next == w {
                w = next;
                break;
            }
            if let Some(error) = propagation_guard(p, &rule.name, iteration, &seen, &next) {
                return Err(error);
            }
            seen.push(next.clone());
            w = next;
        }
        let final_issues = validate(&w);
        let mut diags = diag::from_issues(&final_issues);
        if !matched {
            diags.push(Diag::info(format!(
                "rule {}: no applicable target (noop)",
                rule.name
            ))); // B8
        }
        if reparse.triggered {
            let floated = match reparse.floated {
                0 => String::new(),
                n => format!("; {n} autosegment(s) lost their anchors and float"),
            };
            diags.push(Diag::info(format!(
                "rule {}: lazy reparse triggered{floated}",
                rule.name
            )));
        }
        records.push(StepRecord {
            rule: rule.name.clone(),
            word: w.clone(),
            issues: final_issues,
            diags,
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tshiatun_core::repr::word::Bracket;

    #[test]
    fn empty_stem_at_word_seam_keeps_its_structural_parent() {
        // Equivalent to deleting the second stem from `a+b c`: the empty
        // bracket at coordinate 1 belongs only to the first word even though
        // both neighbouring word spans contain that boundary numerically.
        let mut word = Word::new();
        word.morph = vec![
            Bracket {
                unit: MorphUnit::Word,
                lo: 0,
                hi: 1,
            },
            Bracket {
                unit: MorphUnit::Stem,
                lo: 0,
                hi: 1,
            },
            Bracket {
                unit: MorphUnit::Stem,
                lo: 1,
                hi: 1,
            },
            Bracket {
                unit: MorphUnit::Word,
                lo: 1,
                hi: 2,
            },
            Bracket {
                unit: MorphUnit::Stem,
                lo: 1,
                hi: 2,
            },
        ];

        let sources: Vec<_> = stage_domains(&word, Stage::Stem)
            .into_iter()
            .map(|domain| domain.source)
            .collect();
        assert_eq!(
            sources,
            vec![
                DomainSource::Morph(1),
                DomainSource::Morph(2),
                DomainSource::Morph(4),
            ]
        );
    }
}
