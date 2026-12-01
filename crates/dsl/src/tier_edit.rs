//! Match named tier edits against one frozen stage domain.

use tshiatun_core::lifecycle::EngineError;
use tshiatun_core::repr::intern::{SymId, ValId};
use tshiatun_core::repr::melody::{Autoseg, Links, MelodyTier, Visibility};
use tshiatun_core::repr::prosody::AnchorRef;
use tshiatun_core::repr::Word;
use tshiatun_core::verbs::{self, ExecutionScope, SegPredicate, SegmentContext, SeqEnvBranch};

use crate::ast::TierEdit;
use crate::lower::Program;

#[derive(Debug, Clone, PartialEq)]
pub struct TierEditRule {
    pub tier: SymId,
    pub val: Option<ValId>,
    pub floating: bool,
    pub edit: TierEdit<ValId>,
    pub context: Option<Box<TierContext>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TierContext {
    pub filter: Option<SegPredicate>,
    pub positive: Vec<TierContextBranch>,
    pub negative: Vec<TierContextBranch>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TierContextBranch {
    pub segments: SeqEnvBranch,
    pub before: Vec<TierNeighbor>,
    pub after: Vec<TierNeighbor>,
    pub linked: Option<(SymId, ValId)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TierNeighbor {
    pub value: ValId,
    pub seams: usize,
}

type Bounds = (u32, u32);

/// The projected tier determines which nodes belong to the domain. Anchor
/// locations and boundary assertions always refer to the original phrase.
struct MelodyContext<'a, F> {
    word: &'a Word,
    tier: &'a MelodyTier,
    locate: F,
    seams: Vec<u32>,
}

impl<F: Fn(AnchorRef) -> Option<Bounds>> MelodyContext<'_, F> {
    fn neighbors<'a>(
        &self,
        steps: &[TierNeighbor],
        nodes: impl Iterator<Item = &'a Autoseg>,
        mut span: Option<Bounds>,
        left: bool,
    ) -> bool {
        let mut visible =
            nodes.filter(|node| !node.is_floating() || self.tier.visible == Visibility::All);
        for step in steps {
            let Some(node) = visible.next() else {
                return false;
            };
            if node.val != step.value {
                return false;
            }
            let origin = node.origin.map(|i| AnchorRef::new(self.tier.anchor, i));
            let first = node
                .links
                .first()
                .copied()
                .or(origin)
                .and_then(&self.locate);
            let last = node.links.last().copied().or(origin).and_then(&self.locate);
            let (from, to) = if left { (last, span) } else { (span, first) };
            let crossed = match (from, to) {
                (Some(a), Some(b)) => {
                    let (lo, hi) = (a.1.min(b.1), a.0.max(b.0));
                    self.seams
                        .iter()
                        .filter(|&&seam| lo <= seam && seam <= hi)
                        .count()
                }
                _ if self.seams.is_empty() => 0,
                _ => return false,
            };
            if crossed != step.seams {
                return false;
            }
            span = if left { first } else { last };
        }
        true
    }

    fn branch(
        &self,
        branch: &TierContextBranch,
        index: usize,
        link: Option<AnchorRef>,
        span: Option<Bounds>,
    ) -> bool {
        if let Some((tier, value)) = branch.linked {
            let associated = link.is_some_and(|link| {
                self.word.tier(tier).is_some_and(|t| {
                    t.seq
                        .iter()
                        .any(|node| node.val == value && node.links.contains(&link))
                })
            });
            if !associated {
                return false;
            }
        }
        self.neighbors(
            &branch.before,
            self.tier.seq[..index].iter().rev(),
            span,
            true,
        ) && self.neighbors(
            &branch.after,
            self.tier.seq[index + 1..].iter(),
            span,
            false,
        )
    }
}

impl TierEditRule {
    pub(crate) fn select(
        &self,
        program: &Program,
        word: &Word,
        tier: &MelodyTier,
        scope: ExecutionScope,
        remap: impl Fn(AnchorRef) -> Option<AnchorRef>,
    ) -> Result<Vec<(usize, Links)>, EngineError> {
        let locate = |anchor| word.anchor_segment_span(remap(anchor)?, Some(&program.env.domains));
        let context = self.context.as_ref().map(|c| {
            let melody = MelodyContext {
                word,
                tier,
                locate,
                seams: verbs::inter_word_boundaries(word)
                    .into_iter()
                    .filter(|&seam| scope.lo < seam && seam < scope.hi)
                    .collect(),
            };
            (
                c,
                melody,
                SegmentContext::new(word, scope, c.filter.as_ref()),
            )
        });
        let matches = |index, link, location: Option<AnchorRef>| -> Result<bool, EngineError> {
            let Some((context, melody, segments)) = &context else {
                return Ok(true);
            };
            let span = location.and_then(&locate);
            let eligible = |branch: &&TierContextBranch| melody.branch(branch, index, link, span);
            let positive = (!context.positive.is_empty()).then(|| {
                context
                    .positive
                    .iter()
                    .filter(eligible)
                    .map(|b| &b.segments)
            });
            let negative = context
                .negative
                .iter()
                .filter(eligible)
                .map(|b| &b.segments);
            segments.matches(span, positive, negative)
        };

        let mut edits = Vec::new();
        for (index, node) in tier.seq.iter().enumerate() {
            if self.val.is_some_and(|value| value != node.val) {
                continue;
            }
            if node.is_floating() {
                if self.edit == TierEdit::Delink
                    || (!self.floating && tier.visible == Visibility::LinkedOnly)
                {
                    continue;
                }
                let origin = node.origin.map(|i| AnchorRef::new(tier.anchor, i));
                if matches(index, None, origin)? {
                    edits.push((index, Links::new()));
                }
            } else if !self.floating {
                let mut links = Links::new();
                for &local in &node.links {
                    if let Some(global) = remap(local) {
                        if matches(index, Some(global), Some(local))? {
                            links.push(global);
                        }
                    }
                }
                if !links.is_empty() {
                    edits.push((index, links));
                }
            }
        }
        Ok(edits)
    }
}
