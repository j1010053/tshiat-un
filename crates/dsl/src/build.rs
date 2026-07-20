//! Input builders for single words and structured phrases.

use tshiatun_core::repr::prosody::{AnchorRef, Level, Span};
use tshiatun_core::repr::word::{Bracket, MorphUnit, Seg, Word};
use unicode_normalization::UnicodeNormalization;

use crate::lower::Program;
use crate::DslError;

/// Build one legacy, unstructured prosodic word.
pub fn build_word(p: &Program, text: &str) -> Result<Word, DslError> {
    let text: String = text.trim().nfc().collect();
    let seg_ids = tokenize_symbols(p, &text)?;
    build_word_from_ids(p, seg_ids, text)
}

/// Build one phonological phrase.
///
/// Whitespace separates prosodic words and `+` separates explicit stem-stage
/// domains. These markers are structural and never enter the segment skeleton.
pub fn build_phrase(p: &Program, text: &str) -> Result<Word, DslError> {
    let text: String = text.trim().nfc().collect();
    if text.is_empty() || text.contains('|') {
        return Err(DslError::InvalidPhrase {
            phrase: text,
            reason: "expected one non-empty phrase without `||`".to_owned(),
        });
    }

    let mut phrase = Word::new();
    for pword in text.split_whitespace() {
        let components: Vec<&str> = pword.split('+').collect();
        if components.iter().any(|component| component.is_empty()) {
            return Err(DslError::InvalidPhrase {
                phrase: text.clone(),
                reason: format!("empty stem domain in {pword:?}"),
            });
        }

        // Tokenize each component independently so `t+s` cannot be swallowed
        // by a declared multi-codepoint symbol `ts`. Syllabification still runs
        // once over the complete pword, so `+` is not a syllable boundary.
        let mut ids = Vec::new();
        let mut component_lengths = Vec::with_capacity(components.len());
        for component in components {
            let component_ids = tokenize_symbols(p, component)?;
            component_lengths.push(component_ids.len() as u32);
            ids.extend(component_ids);
        }

        let word = build_word_from_ids(p, ids, pword.to_owned())?;
        let word_lo = phrase.skeleton.len() as u32;
        append_word(p, &mut phrase, word);
        let word_hi = phrase.skeleton.len() as u32;
        phrase.morph.push(Bracket {
            unit: MorphUnit::Word,
            lo: word_lo,
            hi: word_hi,
        });
        let mut stem_lo = word_lo;
        for length in component_lengths {
            let stem_hi = stem_lo + length;
            phrase.morph.push(Bracket {
                unit: MorphUnit::Stem,
                lo: stem_lo,
                hi: stem_hi,
            });
            stem_lo = stem_hi;
        }
    }
    Ok(phrase)
}

/// Build all `||`-delimited phrases on one input line.
///
/// Phrase-stage rules run independently on each returned representation, so
/// they cannot cross the phrase boundary.
pub fn build_phrases(p: &Program, text: &str) -> Result<Vec<Word>, DslError> {
    let text: String = text.trim().nfc().collect();
    if text.is_empty() {
        return Err(DslError::InvalidPhrase {
            phrase: text,
            reason: "empty phrase input".to_owned(),
        });
    }
    let parts: Vec<&str> = text.split("||").collect();
    if parts.iter().any(|part| part.trim().is_empty()) {
        return Err(DslError::InvalidPhrase {
            phrase: text,
            reason: "empty phrase next to `||`".to_owned(),
        });
    }
    parts
        .into_iter()
        .map(|part| build_phrase(p, part.trim()))
        .collect()
}

fn tokenize_symbols(
    p: &Program,
    text: &str,
) -> Result<Vec<tshiatun_core::repr::intern::SymId>, DslError> {
    let mut ids = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut best: Option<(&str, usize)> = None;
        for candidate in all_symbol_names(p) {
            if rest.starts_with(candidate)
                && best.map_or(true, |(_, length)| candidate.len() > length)
            {
                best = Some((candidate, candidate.len()));
            }
        }
        match best {
            Some((name, length)) => {
                ids.push(resolve_symbol(p, name)?);
                rest = &rest[length..];
            }
            None => {
                return Err(DslError::UnknownSegment {
                    word: text.to_owned(),
                    at: text.len() - rest.len(),
                });
            }
        }
    }
    Ok(ids)
}

fn build_word_from_ids(
    p: &Program,
    seg_ids: Vec<tshiatun_core::repr::intern::SymId>,
    source: String,
) -> Result<Word, DslError> {
    let nucleus_ids: Vec<tshiatun_core::repr::intern::SymId> = p
        .parse_cfg
        .as_ref()
        .filter(|config| !config.nucleus.is_empty())
        .map(|config| config.nucleus.clone())
        .or_else(|| p.classes.get("vowel").cloned())
        .unwrap_or_default();

    let mut word = Word::new();
    for &sym in &seg_ids {
        let feats = p.env.inv.feats_of(sym).unwrap_or_default();
        word.skeleton.push(Seg::new(sym, feats));
    }
    let length = word.skeleton.len() as u32;
    let nuclei: Vec<u32> = (0..length)
        .filter(|&index| nucleus_ids.contains(&seg_ids[index as usize]))
        .collect();
    if nuclei.is_empty() && length > 0 {
        return Err(DslError::NoNucleus { word: source });
    }

    let onset_take = |last_in_gap: u32| -> u32 {
        match p
            .parse_cfg
            .as_ref()
            .and_then(|config| config.onset.as_ref())
        {
            None => u32::MAX,
            Some(class) => u32::from(class.contains(&seg_ids[last_in_gap as usize])),
        }
    };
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
        word.prosody
            .syllables
            .push(Span::new(syllable_start, boundary));
        syllable_start = boundary;
    }
    if length > 0 {
        word.prosody
            .syllables
            .push(Span::new(syllable_start, length));
    }

    let weight_by_position = p
        .parse_cfg
        .as_ref()
        .and_then(|config| config.wbp_coda.as_ref());
    for index in 0..length {
        if nuclei.contains(&index) {
            word.prosody.moras.push(Span::new(index, index + 1));
        } else if let Some(class) = weight_by_position {
            let coda_after_nucleus = word.prosody.syllables.iter().any(|syllable| {
                syllable.contains_idx(index)
                    && nuclei
                        .iter()
                        .any(|&nucleus| syllable.contains_idx(nucleus) && nucleus < index)
            });
            if class.contains(&seg_ids[index as usize]) && coda_after_nucleus {
                word.prosody.moras.push(Span::new(index, index + 1));
            }
        }
    }

    for tier in &p.tiers {
        word.melodies.push(tier.clone());
    }
    Ok(word)
}

fn append_word(p: &Program, phrase: &mut Word, mut word: Word) {
    let segment_offset = phrase.skeleton.len() as u32;
    let syllable_offset = phrase.prosody.syllables.len() as u32;
    let foot_offset = phrase.prosody.feet.len() as u32;
    let anchor_offset =
        |level: Level, representation: &Word| -> u32 { representation.anchor_count(level) as u32 };

    for span in &mut word.prosody.moras {
        span.lo += segment_offset;
        span.hi += segment_offset;
    }
    for span in &mut word.prosody.syllables {
        span.lo += segment_offset;
        span.hi += segment_offset;
    }
    for span in &mut word.prosody.feet {
        span.lo += syllable_offset;
        span.hi += syllable_offset;
    }
    for span in &mut word.prosody.pwords {
        span.lo += foot_offset;
        span.hi += foot_offset;
    }
    for (id, spans) in &mut word.prosody.extra {
        let lower = p
            .env
            .domains
            .get(*id)
            .map(|definition| definition.lower)
            .unwrap_or(Level::Segment);
        let offset = anchor_offset(lower, phrase);
        for span in spans {
            span.lo += offset;
            span.hi += offset;
        }
    }

    for tier in &mut word.melodies {
        let offset = anchor_offset(tier.anchor, phrase);
        for autoseg in &mut tier.seq {
            for link in autoseg.links.iter_mut() {
                let link_offset = anchor_offset(link.level, phrase);
                *link = AnchorRef::new(link.level, link.index + link_offset);
            }
            if let Some(origin) = autoseg.origin.as_mut() {
                *origin += offset;
            }
        }
    }
    for bracket in &mut word.morph {
        bracket.lo += segment_offset;
        bracket.hi += segment_offset;
    }

    phrase.skeleton.append(&mut word.skeleton);
    phrase.prosody.moras.append(&mut word.prosody.moras);
    phrase.prosody.syllables.append(&mut word.prosody.syllables);
    phrase.prosody.feet.append(&mut word.prosody.feet);
    phrase.prosody.pwords.append(&mut word.prosody.pwords);
    for (id, mut spans) in word.prosody.extra {
        match phrase
            .prosody
            .extra
            .iter_mut()
            .find(|(other, _)| *other == id)
        {
            Some((_, existing)) => existing.append(&mut spans),
            None => phrase.prosody.extra.push((id, spans)),
        }
    }
    for mut tier in word.melodies {
        match phrase
            .melodies
            .iter_mut()
            .find(|existing| existing.name == tier.name)
        {
            Some(existing) => existing.seq.append(&mut tier.seq),
            None => phrase.melodies.push(tier),
        }
    }
    phrase.morph.append(&mut word.morph);
    if word.stale.any() {
        phrase.stale.mark_all();
    }
}

fn all_symbol_names<'a>(p: &'a Program) -> impl Iterator<Item = &'a str> {
    (0..p.env.syms.len() as u32).filter_map(|index| {
        let symbol = tshiatun_core::repr::intern::SymId(index);
        p.env.inv.feats_of(symbol)?;
        p.env.syms.resolve(symbol)
    })
}

fn resolve_symbol(p: &Program, name: &str) -> Result<tshiatun_core::repr::intern::SymId, DslError> {
    (0..p.env.syms.len() as u32)
        .map(tshiatun_core::repr::intern::SymId)
        .find(|&symbol| p.env.syms.resolve(symbol) == Some(name))
        .ok_or_else(|| DslError::UnknownSegment {
            word: name.to_owned(),
            at: 0,
        })
}
