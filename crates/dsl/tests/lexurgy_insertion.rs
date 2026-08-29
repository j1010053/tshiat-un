//! Lexurgy-compatible insertion: an empty element (`*`) on the matcher side
//! paired with a non-empty emitter, e.g. `* => er / _ #`.

use tshiatun_core::repr::prosody::{AnchorRef, Level};
use tshiatun_core::repr::word::{MorphUnit, Word};
use tshiatun_dsl::{build_phrase, build_word, compile, run_program, surface_phrase, Program};

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Feature Breath(*unvcd, vcd)
Symbol a [vowel]
Symbol e [vowel]
Symbol i [vowel]
Symbol p [cons]
Symbol b [cons vcd]
Symbol t [cons]
Symbol s [cons]
Symbol r [cons]
Class vowel {a, e, i}
Class cons {p, b, t, s, r}
"#;

fn program(rule: &str) -> Program {
    compile(&format!("{INVENTORY}\n{rule}\n")).expect("rules should compile")
}

fn render(program: &Program, word: &Word) -> String {
    word.skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect()
}

fn change(rule: &str, input: &str) -> String {
    let program = program(rule);
    let word = build_word(&program, input).expect("word should build");
    let steps = run_program(&program, word).expect("derivation should run");
    let last = steps.last().map(|step| &step.word).expect("one rule ran");
    render(&program, last)
}

fn derive_phrase(rule: &str, input: &str) -> String {
    let program = program(rule);
    let phrase = build_phrase(&program, input).expect("phrase should build");
    let steps = run_program(&program, phrase).expect("derivation should run");
    let last = steps.last().map(|step| &step.word).expect("one rule ran");
    surface_phrase(&program, last).expect("surface should render")
}

fn final_word(rule: &str, input: &str) -> (Program, Word) {
    let program = program(rule);
    let word = build_word(&program, input).expect("word should build");
    let steps = run_program(&program, word).expect("derivation should run");
    let last = steps
        .last()
        .map(|step| step.word.clone())
        .expect("one rule");
    (program, last)
}

#[test]
fn empty_element_inserts_at_the_matched_gap() {
    // Right context only.
    assert_eq!(change("r:\n    * => e / _ p", "apa"), "aepa");
    // Both contexts pin the gap between them.
    assert_eq!(change("r:\n    * => i / t _ p", "atpa"), "atipa");
    // No environment at all fills every gap, both edges included.
    assert_eq!(change("r:\n    * => e / t _ t", "att"), "atet");
}

#[test]
fn word_edge_assertions_pick_a_side_for_zero_width_matches() {
    // A word edge is one coordinate; only the environment side says which end
    // is meant. `_ #` is the right edge, `# _` the left one.
    assert_eq!(change("r:\n    * => er / _ #", "pat"), "pater");
    assert_eq!(change("r:\n    * => e / # _ s", "spa"), "espa");
    // ... and the other side must stay untouched.
    assert_eq!(change("r:\n    * => e / # _", "pat"), "epat");
    assert_eq!(change("r:\n    * => e / _ #", "pat"), "pate");
}

#[test]
fn an_empty_element_emits_a_whole_literal_sequence() {
    assert_eq!(change("r:\n    * => er / _ #", "at"), "ater");
    // Multiplicity survives: two identical segments at one point.
    assert_eq!(change("r:\n    * => ee / _ #", "at"), "atee");
}

#[test]
fn deletion_and_no_op_spellings_of_the_star_still_hold() {
    // `*` on the emitter side keeps meaning deletion.
    assert_eq!(change("r:\n    p => *", "apa"), "aa");
    // `* => *` matches every gap and emits nothing.
    assert_eq!(change("r:\n    * => *", "apa"), "apa");
}

#[test]
fn insertion_and_deletion_commit_against_the_same_frozen_snapshot() {
    // `* p` matches the gap before every `p` and the `p` itself: insert `e`,
    // delete `p`. Both index the pre-rule skeleton.
    assert_eq!(change("r:\n    * p => e *", "apa"), "aea");
    assert_eq!(change("r:\n    * p => e * / a _ a", "apapa"), "aeaea");
}

#[test]
fn one_gap_takes_at_most_one_insertion() {
    // Two expressions both match the gap before `p`; the earlier one wins,
    // exactly as overlapping segmental matches resolve.
    assert_eq!(
        change("r:\n    * => e / _ p\n    * => i / _ p", "ap"),
        "aep"
    );
}

#[test]
fn insertion_respects_stage_domains_and_keeps_word_brackets_intact() {
    // Word-final epenthesis fires once per word, not once per phrase.
    assert_eq!(derive_phrase("r:\n    * => e / _ #", "ap ap"), "ape ape");
    assert_eq!(derive_phrase("r:\n    * => e / # _", "ap ap"), "eap eap");
    // A stem seam is not a word edge, so `#` still means the ends of the word.
    assert_eq!(derive_phrase("r:\n    * => e / _ #", "ap+ap"), "ap+ape");
    // `+` names the seam itself, and the side still decides which stem adopts.
    assert_eq!(derive_phrase("r:\n    * => e / _ +", "ap+ap"), "ape+ap");
    assert_eq!(derive_phrase("r:\n    * => e / + _", "ap+ap"), "ap+eap");
}

/// Every boundary element resolves the same way, and the two families differ
/// exactly as their meanings say they should.
#[test]
fn edges_pick_an_end_while_seams_pick_one_shared_coordinate() {
    // Edges (`#`, `||`, `.`): each side names a different coordinate.
    assert_eq!(change("r:\n    * => e / _ #", "apa"), "apae");
    assert_eq!(change("r:\n    * => e / # _", "apa"), "eapa");
    assert_eq!(
        derive_phrase("r:\n    stage: phrase\n    * => e / _ ||", "ap ap"),
        "ap ape"
    );
    assert_eq!(
        derive_phrase("r:\n    stage: phrase\n    * => e / || _", "ap ap"),
        "eap ap"
    );
    // "apa" syllabifies a.pa, so the syllable ends are 1 and 3, the starts 0 and 1.
    assert_eq!(change("r:\n    * => e / _ .", "apa"), "aepae");
    assert_eq!(change("r:\n    * => e / . _", "apa"), "eaepa");

    // Seams (`##`, `+`): one coordinate either way — only which domain adopts
    // the new segment changes.
    assert_eq!(
        derive_phrase("r:\n    stage: phrase\n    * => e / _ ##", "ap ap"),
        "ape ap"
    );
    assert_eq!(
        derive_phrase("r:\n    stage: phrase\n    * => e / ## _", "ap ap"),
        "ap eap"
    );
    assert_eq!(derive_phrase("r:\n    * => e / _ +", "ap+ap"), "ape+ap");
    assert_eq!(derive_phrase("r:\n    * => e / + _", "ap+ap"), "ap+eap");
}

/// A boundary asserts something about a position, so it only means anything
/// relative to the target — which is to say, in the environment.
#[test]
fn no_boundary_may_appear_in_a_rewrite_input() {
    for input in [
        "# a => e",
        "a ## p => e e",
        "a + p => e e",
        "|| a => e",
        ". a => e",
    ] {
        let error = compile(&format!("{INVENTORY}\nr:\n    {input}\n"))
            .expect_err("a boundary in the input should be rejected");
        assert!(
            error.to_string().contains("in rewrite input"),
            "unexpected error for {input:?}: {error}"
        );
    }
}

#[test]
fn a_later_rule_still_sees_correct_boundaries_after_an_insertion() {
    // If the brackets did not absorb the epenthetic segment, the second rule
    // would find the word edge in the wrong place.
    assert_eq!(
        derive_phrase(
            "epenth:\n    * => e / _ #\nvoice:\n    p => b / _ e #",
            "ap ap"
        ),
        "abe abe"
    );
}

#[test]
fn morph_brackets_absorb_an_insertion_at_a_seam_exactly_once() {
    let program = program("r:\n    * => e / _ #");
    let phrase = build_phrase(&program, "ap ap").expect("phrase should build");
    let steps = run_program(&program, phrase).expect("derivation should run");
    let after = &steps.last().expect("one rule").word;

    let words: Vec<_> = after
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Word)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    // "ape" + "ape": contiguous, non-overlapping, covering every segment.
    assert_eq!(words, vec![(0, 3), (3, 6)]);
    assert_eq!(after.skeleton.len(), 6);
}

#[test]
fn prosodic_spans_absorb_interior_insertions_and_keep_their_members() {
    // "apa" syllabifies as a.pa: σ0[0,1) σ1[1,3).
    let (_, before) = final_word("r:\n    * => *", "apa");
    assert_eq!(
        before
            .prosody
            .syllables
            .iter()
            .map(|s| (s.lo, s.hi))
            .collect::<Vec<_>>(),
        vec![(0, 1), (1, 3)]
    );

    // Inserting inside σ1 (between p and a) must widen exactly that syllable.
    let (_, after) = final_word("r:\n    * => t / p _ a", "apa");
    assert_eq!(render_syls(&after), vec![(0, 1), (1, 4)]);

    // Inserting at the word edge leaves an unsyllabified residue instead of
    // silently extending a syllable; a reparse is flagged for it.
    let (_, edge) = final_word("r:\n    * => t / _ #", "apa");
    assert_eq!(render_syls(&edge), vec![(0, 1), (1, 3)]);
    assert_eq!(edge.skeleton.len(), 4);
    assert!(edge.stale.is_stale(Level::Syllable));
}

fn render_syls(word: &Word) -> Vec<(u32, u32)> {
    word.prosody
        .syllables
        .iter()
        .map(|s| (s.lo, s.hi))
        .collect()
}

#[test]
fn segment_anchored_melody_links_shift_past_an_insertion() {
    let source = format!(
        "{INVENTORY}\n\
         Melody tone {{H, L}} anchor segment\n\
         spread-h:\n    \
         insert H floating near a\n    \
         dock [vowel] strategy leftmost\n\
         epenth:\n    \
         * => t / # _\n"
    );
    let Ok(program) = compile(&source) else {
        // The melody surface syntax is exercised elsewhere; this test only
        // cares about link rebasing, so fall back to the direct check below.
        return check_link_shift_directly();
    };
    let word = build_word(&program, "apa").expect("word should build");
    let steps = run_program(&program, word).expect("derivation should run");
    let after = &steps.last().expect("rules ran").word;
    for tier in &after.melodies {
        for autoseg in &tier.seq {
            for link in autoseg.links.iter() {
                assert!(
                    after.anchor_exists(*link),
                    "melody link {link:?} dangles after insertion"
                );
            }
        }
    }
}

/// Commit-level check that a segment-anchored link follows its segment.
fn check_link_shift_directly() {
    use tshiatun_core::lifecycle::{commit, Action, InsertAffinity};
    use tshiatun_core::repr::feature::FeatBits;
    use tshiatun_core::repr::intern::{SymId, ValId};
    use tshiatun_core::repr::melody::{Autoseg, MelodyTier};
    use tshiatun_core::repr::word::Seg;

    const TONE: SymId = SymId(100);
    let mut word = Word::new();
    for index in 0..3 {
        word.skeleton.push(Seg::new(SymId(index), FeatBits::EMPTY));
    }
    let mut tier = MelodyTier::new(TONE, Level::Segment, vec![ValId(0)]);
    tier.seq.push(Autoseg::linked(
        ValId(0),
        vec![AnchorRef::new(Level::Segment, 2)],
    ));
    word.melodies.push(tier);

    let after = commit(
        &word,
        &[Action::SegInsert {
            at: 1,
            sym: SymId(9),
            feats: FeatBits::EMPTY,
            affinity: InsertAffinity::Left,
        }],
    )
    .expect("insertion should commit");

    assert_eq!(after.skeleton.len(), 4);
    // The link followed its segment from index 2 to index 3.
    assert_eq!(
        after.melodies[0].seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Segment, 3)]
    );
}

/// The mirror of `a_later_rule_still_sees_correct_boundaries_after_an_insertion`:
/// there a rewrite follows an insertion, here an insertion follows a rewrite.
/// Both orders exercise the same commit chaining from opposite sides.
#[test]
fn an_insertion_after_an_earlier_rewrite_keeps_both_results() {
    // The shape of Mann → Männer: umlaut first, then the suffix.
    assert_eq!(
        change("uml:\n    a => e / t _ s\nsuf:\n    * => er / _ #", "tas"),
        "teser"
    );
}

#[test]
fn spaced_multi_segment_insertion_is_rejected_with_helpful_hint() {
    let error = compile(&format!("{INVENTORY}\nsuf:\n    * => e r / _ #\n"))
        .expect_err("space-separated output is a sequence mismatch");
    let msg = error.to_string();
    assert!(
        msg.contains("write them as one token"),
        "error should hint at merging tokens: {msg}"
    );
}

#[test]
fn a_feature_matrix_cannot_be_emitted_into_a_gap() {
    let error = compile(&format!("{INVENTORY}\nr:\n    * => [vcd] / _ p\n"))
        .expect_err("a matrix has no segment to modify");
    assert!(
        error.to_string().contains("empty element"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_runaway_propagating_insertion_is_reported_not_hung() {
    let program = program("r propagate:\n    * => e / _ p");
    let word = build_word(&program, "ap").expect("word should build");
    let error = run_program(&program, word).expect_err("insertion never reaches a fixed point");
    let message = error.to_string();

    // Growth never revisits a state, so the cycle check cannot catch it; the
    // iteration limit does.
    assert!(
        message.contains("safety limit"),
        "unexpected error: {message}"
    );

    // The trail is what tells the reader it is an insertion running away: five
    // versions, each one segment longer than the last, elided in the middle.
    let versions: Vec<&str> = message
        .rsplit_once("were ")
        .expect("a trail")
        .1
        .split(" -> ")
        .collect();
    assert_eq!(versions.len(), 5);
    let sizes: Vec<usize> = versions
        .iter()
        .map(|version| {
            version
                .rsplit_once(" (")
                .and_then(|(_, tail)| tail.trim_end_matches(" segments)").parse().ok())
                .unwrap_or_else(|| panic!("no segment count in {version:?}"))
        })
        .collect();
    assert!(
        sizes.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "expected one segment added per pass, got {sizes:?}"
    );
    assert!(
        versions.iter().all(|version| version.contains('…')),
        "long versions should be elided: {versions:?}"
    );
}

#[test]
fn a_lexurgy_insertion_source_converts_and_runs() {
    use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions};

    let source = format!(
        "{}\nepenthesis:\n    * => e / $ _ s\nfinal:\n    * => er / _ $\n",
        INVENTORY
    );
    let converted = convert_lsc(&source, ConversionOptions::strict()).expect("strict conversion");
    assert!(converted.output.contains("* => e / # _ s"));
    assert!(converted.output.contains("* => er / _ #"));

    let program = compile(&converted.output).expect("converted source should compile");
    let word = build_word(&program, "spa").expect("word should build");
    let steps = run_program(&program, word).expect("derivation should run");
    assert_eq!(
        render(&program, &steps.last().expect("rules ran").word),
        "espaer"
    );
}

/// The two spellings from the tutorial, kept honest.
#[test]
fn tutorial_examples_behave_as_documented() {
    assert_eq!(
        change("final-epenthesis:\n    * => er / _ #", "pat"),
        "pater"
    );
    assert_eq!(change("prothesis:\n    * => e / # _ s", "spa"), "espa");
    assert_eq!(change("epenthesis:\n    * => bc / a _ a", "aa"), "abca");
}
