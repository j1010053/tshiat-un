//! Lazy reparse (D23): rebuild moras and syllables from the `Parse` spec.
//!
//! Callers decide *when* (a query rule reparses stale structure right before
//! it reads; repair rules never do). This module decides *how*. It is a local
//! reparse: moras that still sit on a nucleus or a coda survive, so derived
//! length (two moras on one vowel after `dominate`) is kept, while moras left
//! empty or on an onset are removed and their links float (D14).

use super::commit::{origin_morphs_for_anchor, remap_upper_layer};
use crate::repr::intern::SymId;
use crate::repr::melody::Links;
use crate::repr::prosody::{AnchorRef, Level, Span};
use crate::repr::word::{MorphUnit, Word};

/// The `Parse` declarations as data (M0 subset: onset? :: nucleus :: coda?
/// syllables, weight-by-position moras).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseSpec {
    pub nucleus: Vec<SymId>,
    /// At most one onset segment from this class; `None` gives every consonant
    /// between two nuclei to the following syllable.
    pub onset: Option<Vec<SymId>>,
    /// Coda segments of this class carry their own mora.
    pub wbp_coda: Option<Vec<SymId>>,
}

/// Syllables and moras of one prosodic word, relative to its first segment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub syllables: Vec<Span>,
    pub moras: Vec<Span>,
}

/// Parse one prosodic word. `None` when it has segments but no nucleus.
pub fn syllabify(syms: &[SymId], spec: &ParseSpec) -> Option<Parsed> {
    let length = syms.len() as u32;
    let nuclei: Vec<u32> = (0..length)
        .filter(|&index| spec.nucleus.contains(&syms[index as usize]))
        .collect();
    if nuclei.is_empty() {
        return (length == 0).then(Parsed::default);
    }

    let onset_take = |last_in_gap: u32| -> u32 {
        match &spec.onset {
            None => u32::MAX,
            Some(class) => u32::from(class.contains(&syms[last_in_gap as usize])),
        }
    };
    let mut parsed = Parsed::default();
    let mut syllable_start = 0;
    for pair in nuclei.windows(2) {
        let (previous, next) = (pair[0], pair[1]);
        let gap_length = next - previous - 1;
        let take = if gap_length == 0 {
            0
        } else {
            onset_take(next - 1).min(gap_length)
        };
        let boundary = next - take;
        parsed.syllables.push(Span::new(syllable_start, boundary));
        syllable_start = boundary;
    }
    parsed.syllables.push(Span::new(syllable_start, length));

    for index in 0..length {
        let moraic = nuclei.contains(&index)
            || spec.wbp_coda.as_ref().is_some_and(|class| {
                class.contains(&syms[index as usize]) && is_coda(&parsed, &nuclei, index)
            });
        if moraic {
            parsed.moras.push(Span::new(index, index + 1));
        }
    }
    Some(parsed)
}

fn is_coda(parsed: &Parsed, nuclei: &[u32], index: u32) -> bool {
    !nuclei.contains(&index)
        && parsed.syllables.iter().any(|syllable| {
            syllable.contains_idx(index)
                && nuclei
                    .iter()
                    .any(|&nucleus| syllable.contains_idx(nucleus) && nucleus < index)
        })
}

/// What a reparse changed beyond the structure itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReparseReport {
    /// Autosegments that lost every link and now float.
    pub floated: usize,
}

/// Whether moras or syllables are stale (feet are not parsed in M0).
pub fn is_stale(word: &Word) -> bool {
    word.stale.is_stale(Level::Mora) || word.stale.is_stale(Level::Syllable)
}

/// Reparse moras and syllables of every prosodic word, remap melody links,
/// and clear the mora and syllable stale flags.
pub fn reparse(before: &Word, spec: &ParseSpec) -> (Word, ReparseReport) {
    let mut word = before.clone();
    let syms: Vec<SymId> = word.skeleton.iter().map(|seg| seg.sym).collect();

    let mut ranges: Vec<(u32, u32)> = word
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Word)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    ranges.sort_unstable();
    if ranges.is_empty() {
        ranges.push((0, syms.len() as u32));
    }

    // Fresh parse; `on_rhyme[s]` marks nuclei and codas, the only places a
    // mora may stay.
    let mut syllables = Vec::new();
    let mut required = Vec::new();
    let mut on_rhyme = vec![false; syms.len()];
    for (lo, hi) in ranges {
        let Some(parsed) = syms
            .get(lo as usize..hi as usize)
            .and_then(|segments| syllabify(segments, spec))
        else {
            continue;
        };
        for syllable in &parsed.syllables {
            let nucleus = (syllable.lo..syllable.hi)
                .find(|&index| spec.nucleus.contains(&syms[(lo + index) as usize]));
            if let Some(nucleus) = nucleus {
                for index in nucleus..syllable.hi {
                    on_rhyme[(lo + index) as usize] = true;
                }
            }
            syllables.push(Span::new(lo + syllable.lo, lo + syllable.hi));
        }
        required.extend(
            parsed
                .moras
                .iter()
                .map(|mora| Span::new(lo + mora.lo, lo + mora.hi)),
        );
    }

    // Moras: keep those on a rhyme, add one wherever the parse needs it.
    let mut moras: Vec<(Span, Option<usize>)> = before
        .prosody
        .moras
        .iter()
        .enumerate()
        .filter(|(_, mora)| {
            !mora.is_empty_node()
                && (mora.lo..mora.hi).any(|s| on_rhyme.get(s as usize) == Some(&true))
        })
        .map(|(index, &mora)| (mora, Some(index)))
        .collect();
    for needed in required {
        if !moras.iter().any(|(mora, _)| mora.overlaps(&needed)) {
            moras.push((needed, None));
        }
    }
    moras.sort_by_key(|(mora, _)| (mora.lo, mora.hi));
    let mut mora_map = vec![None; before.prosody.moras.len()];
    for (new, (_, old)) in moras.iter().enumerate() {
        if let Some(old) = old {
            mora_map[*old] = Some(new as u32);
        }
    }
    word.prosody.moras = moras.into_iter().map(|(mora, _)| mora).collect();

    // Syllables follow their nucleus.
    let syllable_map: Vec<Option<u32>> = before
        .prosody
        .syllables
        .iter()
        .map(|old| {
            let nucleus = (old.lo..old.hi).find(|&index| {
                syms.get(index as usize)
                    .is_some_and(|sym| spec.nucleus.contains(sym))
            })?;
            syllables
                .iter()
                .position(|new| new.contains_idx(nucleus))
                .map(|new| new as u32)
        })
        .collect();
    for (old, new) in before.prosody.syllables.iter().zip(&syllable_map) {
        if let Some(new) = new {
            let target = &mut syllables[*new as usize];
            if target.feats.is_empty() {
                target.feats = old.feats;
            }
        }
    }
    word.prosody.syllables = syllables;

    remap_upper_layer(&mut word.prosody.feet, &syllable_map);
    let foot_map = surviving(&word.prosody.feet);
    word.prosody.feet.retain(|foot| !foot.is_empty_node());
    remap_upper_layer(&mut word.prosody.pwords, &foot_map);
    word.prosody.pwords.retain(|pword| !pword.is_empty_node());

    let mut report = ReparseReport::default();
    for tier in &mut word.melodies {
        let map = |index: u32| -> Option<u32> {
            match tier.anchor {
                Level::Mora => mora_map.get(index as usize).copied().flatten(),
                Level::Syllable => syllable_map.get(index as usize).copied().flatten(),
                Level::Foot => foot_map.get(index as usize).copied().flatten(),
                Level::Segment | Level::Pword | Level::Custom(_) => Some(index),
            }
        };
        // An old anchor's coordinate on the new axis: how many new anchors
        // start before it.
        let coordinate = |index: u32| -> u32 {
            let (old, new) = match tier.anchor {
                Level::Mora => (&before.prosody.moras, &word.prosody.moras),
                Level::Syllable => (&before.prosody.syllables, &word.prosody.syllables),
                _ => return (0..index).filter(|&i| map(i).is_some()).count() as u32,
            };
            let start = old.get(index as usize).map_or(u32::MAX, |span| span.lo);
            new.iter().filter(|span| span.lo < start).count() as u32
        };
        for autoseg in &mut tier.seq {
            let mut links = Links::new();
            let mut dropped = None;
            for link in &autoseg.links {
                match map(link.index) {
                    Some(index) => {
                        if !links.iter().any(|kept: &AnchorRef| kept.index == index) {
                            links.push(AnchorRef::new(link.level, index));
                        }
                    }
                    None => {
                        dropped.get_or_insert(*link);
                    }
                }
            }
            if let (true, Some(lost)) = (links.is_empty(), dropped) {
                autoseg.origin = Some(coordinate(lost.index));
                autoseg.origin_morphs = origin_morphs_for_anchor(before, lost);
                report.floated += 1;
            } else if let Some(origin) = autoseg.origin {
                autoseg.origin = Some(coordinate(origin));
            }
            links.sort_by_key(|link| link.index);
            autoseg.links = links;
        }
    }

    word.stale.clear(Level::Mora);
    word.stale.clear(Level::Syllable);
    (word, report)
}

fn surviving(spans: &[Span]) -> Vec<Option<u32>> {
    let mut next = 0u32;
    spans
        .iter()
        .map(|span| {
            (!span.is_empty_node()).then(|| {
                next += 1;
                next - 1
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repr::feature::FeatBits;
    use crate::repr::intern::ValId;
    use crate::repr::melody::{Autoseg, MelodyTier};
    use crate::repr::word::{Bracket, Seg};

    const P: SymId = SymId(0);
    const A: SymId = SymId(1);
    const M: SymId = SymId(2);

    fn spec() -> ParseSpec {
        ParseSpec {
            nucleus: vec![A],
            onset: Some(vec![P, M]),
            wbp_coda: Some(vec![M]),
        }
    }

    fn word(syms: &[SymId]) -> Word {
        let mut word = Word::new();
        word.skeleton = syms
            .iter()
            .map(|&sym| Seg::new(sym, FeatBits::EMPTY))
            .collect();
        let parsed = syllabify(syms, &spec()).unwrap();
        word.prosody.syllables = parsed.syllables;
        word.prosody.moras = parsed.moras;
        word.morph.push(Bracket {
            unit: MorphUnit::Word,
            lo: 0,
            hi: syms.len() as u32,
        });
        word
    }

    fn spans(spans: &[Span]) -> Vec<(u32, u32)> {
        spans.iter().map(|span| (span.lo, span.hi)).collect()
    }

    fn tone(links: &[&[u32]]) -> MelodyTier {
        let mut tier = MelodyTier::new(SymId(9), Level::Mora, vec![ValId(0), ValId(1)]);
        for (value, anchors) in links.iter().enumerate() {
            tier.seq.push(Autoseg::linked(
                ValId(value as u32),
                anchors.iter().map(|&i| AnchorRef::new(Level::Mora, i)),
            ));
        }
        tier
    }

    #[test]
    fn syllabify_matches_onset_and_weight_by_position() {
        // am.pa: only one onset is taken, so m stays a moraic coda.
        let parsed = syllabify(&[A, M, P, A], &spec()).unwrap();
        assert_eq!(spans(&parsed.syllables), vec![(0, 2), (2, 4)]);
        assert_eq!(spans(&parsed.moras), vec![(0, 1), (1, 2), (3, 4)]);
        assert_eq!(syllabify(&[P, M], &spec()), None);
        assert_eq!(syllabify(&[], &spec()), Some(Parsed::default()));
    }

    #[test]
    fn a_coda_that_becomes_an_onset_loses_its_mora_and_the_tone_floats() {
        // `âm` with H on a and L on m; appending `a` makes m the onset of `ma`.
        let mut before = word(&[A, M]);
        before.melodies.push(tone(&[&[0], &[1]]));
        before.skeleton.push(Seg::new(A, FeatBits::EMPTY));
        before.morph[0].hi = 3;
        before.stale.mark_all();

        let (after, report) = reparse(&before, &spec());
        assert_eq!(spans(&after.prosody.syllables), vec![(0, 1), (1, 3)]);
        assert_eq!(spans(&after.prosody.moras), vec![(0, 1), (2, 3)]);
        let tier = &after.melodies[0];
        assert_eq!(
            tier.seq[0].links.as_slice(),
            &[AnchorRef::new(Level::Mora, 0)]
        );
        assert!(tier.seq[1].is_floating());
        assert_eq!(tier.seq[1].origin, Some(1));
        assert_eq!(report.floated, 1);
        assert!(!is_stale(&after));
    }

    #[test]
    fn derived_length_survives_and_empty_moras_go() {
        // a with two moras (dominate made it long) plus one empty mora.
        let mut before = word(&[P, A]);
        before.prosody.moras = vec![Span::new(1, 2), Span::new(1, 2), Span::new(2, 2)];
        before.melodies.push(tone(&[&[0], &[1], &[2]]));
        before.stale.mark_all();

        let (after, report) = reparse(&before, &spec());
        assert_eq!(spans(&after.prosody.moras), vec![(1, 2), (1, 2)]);
        let tier = &after.melodies[0];
        assert_eq!(tier.seq[0].links[0].index, 0);
        assert_eq!(tier.seq[1].links[0].index, 1);
        assert!(tier.seq[2].is_floating());
        assert_eq!(report.floated, 1);
    }

    #[test]
    fn inserted_material_gets_syllables_and_moras_without_moving_old_links() {
        // pa + edge insertion `pa` before it: the old mora keeps its tone.
        let mut before = word(&[P, A]);
        before.melodies.push(tone(&[&[0]]));
        before.skeleton.insert(0, Seg::new(A, FeatBits::EMPTY));
        before.skeleton.insert(0, Seg::new(P, FeatBits::EMPTY));
        for span in &mut before.prosody.moras {
            span.lo += 2;
            span.hi += 2;
        }
        before.prosody.syllables = vec![Span::new(2, 4)];
        before.morph[0].hi = 4;
        before.stale.mark_all();

        let (after, report) = reparse(&before, &spec());
        assert_eq!(spans(&after.prosody.syllables), vec![(0, 2), (2, 4)]);
        assert_eq!(spans(&after.prosody.moras), vec![(1, 2), (3, 4)]);
        assert_eq!(after.melodies[0].seq[0].links[0].index, 1);
        assert_eq!(report.floated, 0);
    }
}
