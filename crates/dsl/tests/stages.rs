use tshiatun_core::repr::melody::Autoseg;
use tshiatun_core::repr::prosody::{AnchorRef, Level};
use tshiatun_core::repr::word::MorphUnit;
use tshiatun_dsl::{build_phrase, build_phrases, compile, run_program, surface_phrase, Program};

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol p [cons]
Symbol b [cons]
Symbol x [cons]
Class vowel {a}
"#;

fn program(rule: &str) -> Program {
    compile(&format!("{INVENTORY}\n{rule}\n")).expect("rules should compile")
}

fn derive(rule: &str, input: &str) -> String {
    let program = program(rule);
    let phrase = build_phrase(&program, input).expect("phrase should build");
    let fallback = phrase.clone();
    let steps = run_program(&program, phrase).expect("derivation should run");
    let output = steps.last().map(|step| &step.word).unwrap_or(&fallback);
    surface_phrase(&program, output).expect("surface should render")
}

#[test]
fn stem_stage_blocks_cross_stem_matches_but_word_stage_does_not() {
    assert_eq!(
        derive("r:\n    stage: stem\n    p a => b a", "ap+ap"),
        "ap+ap"
    );
    assert_eq!(
        derive("r:\n    stage: word\n    p a => b a", "ap+ap"),
        "ab+ap"
    );
}

#[test]
fn stage_edges_do_not_create_fake_word_or_syllable_boundaries() {
    assert_eq!(
        derive("r:\n    stage: stem\n    p => b / _ #", "ap+ap"),
        "ap+ab"
    );
    assert_eq!(
        derive("r:\n    stage: stem\n    p => b / _ .", "ap+pa"),
        "ap+pa"
    );
}

#[test]
fn phrase_stage_crosses_words_only_when_the_rule_says_so() {
    let expression = "p => b / _ ## a";
    assert_eq!(
        derive(&format!("r:\n    stage: word\n    {expression}"), "ap ap"),
        "ap ap"
    );
    assert_eq!(
        derive(&format!("r:\n    stage: phrase\n    {expression}"), "ap ap"),
        "ab ap"
    );
    assert_eq!(
        derive("r:\n    stage: phrase\n    p => b / _ a", "ap ap"),
        "ap ap"
    );
    assert_eq!(
        derive("r:\n    stage: phrase\n    p a => b a", "ap ap"),
        "ap ap"
    );
    assert_eq!(
        derive("r:\n    stage: phrase\n    p => b / a _", "a pa"),
        "a pa"
    );
    assert_eq!(
        derive("r:\n    stage: phrase\n    p => b / a ## _", "a pa"),
        "a ba"
    );
}

#[test]
fn syllable_boundaries_do_not_block_ordinary_segment_adjacency() {
    assert_eq!(derive("r:\n    stage: word\n    a a => b a", "aa"), "ba");
}

#[test]
fn one_interword_marker_cannot_cross_two_seams_hidden_by_a_filter() {
    let source = r#"
Feature Type(*cons, vowel)
Feature Mark(*plain, mark)
Symbol a [vowel mark]
Symbol b [vowel mark]
Symbol i [vowel]
Class vowel {a, b, i}

r [mark]:
    stage: phrase
    a => b / _ ## a
"#;
    let program = compile(source).unwrap();
    let phrase = build_phrase(&program, "a i a").unwrap();
    let steps = run_program(&program, phrase).unwrap();
    assert_eq!(
        surface_phrase(&program, &steps.last().unwrap().word).unwrap(),
        "a i a"
    );
}

#[test]
fn word_and_phrase_boundaries_keep_distinct_meanings() {
    assert_eq!(
        derive("r:\n    stage: phrase\n    p => b / _ #", "ap ap"),
        "ab ab"
    );
    assert_eq!(
        derive("r:\n    stage: phrase\n    p => b / _ ||", "ap ap"),
        "ap ab"
    );
    assert_eq!(
        derive("r:\n    stage: word\n    p => b / _ + a", "ap+ap"),
        "ab+ap"
    );
}

#[test]
fn deletion_rebases_later_stage_domains() {
    let program = program("r:\n    stage: stem\n    p => * / _ a");
    let phrase = build_phrase(&program, "pa+pa").unwrap();
    let steps = run_program(&program, phrase).unwrap();
    let output = &steps.last().unwrap().word;
    assert_eq!(surface_phrase(&program, output).unwrap(), "a+a");

    let mut stems: Vec<_> = output
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Stem)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    stems.sort_unstable();
    assert_eq!(stems, vec![(0, 1), (1, 2)]);
}

#[test]
fn source_order_is_not_regrouped_by_stage() {
    let rules = r#"
sandhi:
    stage: phrase
    p => b / _ ## a
final:
    stage: word
    b => x / _ #
"#;
    assert_eq!(derive(rules, "ap ap"), "ax ap");
}

#[test]
fn default_word_and_legacy_single_word_fallback_remain_compatible() {
    assert_eq!(derive("r:\n    p a => b a", "ap+ap"), "ab+ap");
    assert_eq!(derive("r:\n    stage: stem\n    p a => b a", "apa"), "aba");
}

#[test]
fn phrase_builder_keeps_all_structural_markers_out_of_the_skeleton() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol p [cons]
Symbol t [cons]
Symbol s [cons]
Symbol ts [cons]
Class vowel {a}
"#;
    let program = compile(source).unwrap();
    let phrase = build_phrase(&program, "at+sa pa").unwrap();
    let symbols: String = phrase
        .skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect();
    assert_eq!(symbols, "atsapa", "`t+s` must not become the symbol `ts`");

    let words: Vec<_> = phrase
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Word)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    let stems: Vec<_> = phrase
        .morph
        .iter()
        .filter(|bracket| bracket.unit == MorphUnit::Stem)
        .map(|bracket| (bracket.lo, bracket.hi))
        .collect();
    assert_eq!(words, vec![(0, 4), (4, 6)]);
    assert_eq!(stems, vec![(0, 2), (2, 4), (4, 6)]);

    assert_eq!(build_phrases(&program, "pa ta || pa").unwrap().len(), 2);
    assert!(build_phrases(&program, "pa || || ta").is_err());
}

#[test]
fn melodic_shift_obeys_word_vs_phrase_stage() {
    fn shifted(stage: &str) -> tshiatun_core::repr::word::Word {
        let source = format!(
            "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
             move:\n    stage: {stage}\n    shift 1 mora rightward\n"
        );
        let program = compile(&source).unwrap();
        let mut phrase = build_phrase(&program, "pa pa").unwrap();
        let tone = program.tier_named("tone").unwrap();
        let high = program.tiers[0].alphabet[0];
        phrase
            .tier_mut(tone)
            .unwrap()
            .seq
            .push(Autoseg::linked(high, [AnchorRef::new(Level::Mora, 0)]));
        run_program(&program, phrase)
            .unwrap()
            .last()
            .unwrap()
            .word
            .clone()
    }

    let word_scoped = shifted("word");
    assert!(word_scoped.melodies[0].seq[0].links.is_empty());

    let phrase_scoped = shifted("phrase");
    assert_eq!(
        phrase_scoped.melodies[0].seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 1)]
    );
}

#[test]
fn word_stage_inserts_before_a_later_words_melody() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H, L}} anchor mora\n\
         fill-first:\n    stage: word\n    fill tone Ø => H\n"
    );
    let program = compile(&source).unwrap();
    let mut phrase = build_phrase(&program, "pa pa").unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];
    let low = program.tiers[0].alphabet[1];
    phrase
        .tier_mut(tone)
        .unwrap()
        .seq
        .push(Autoseg::linked(low, [AnchorRef::new(Level::Mora, 1)]));

    let steps = run_program(&program, phrase).unwrap();
    let output = &steps.last().unwrap().word;
    let tier = output.tier(tone).unwrap();
    assert_eq!(
        tier.seq
            .iter()
            .map(|autoseg| autoseg.val)
            .collect::<Vec<_>>(),
        vec![high, low]
    );
    assert_eq!(
        tier.seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
    assert_eq!(
        tier.seq[1].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 1)]
    );
}

#[test]
fn word_stage_exposes_unlocated_floating_melody_only_to_the_first_domain() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
         dock-first:\n    stage: word\n    dock tone&floating strategy nearest\n"
    );
    let program = compile(&source).unwrap();
    let mut phrase = build_phrase(&program, "pa pa").unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];
    phrase
        .tier_mut(tone)
        .unwrap()
        .seq
        .push(Autoseg::floating(high));

    let steps = run_program(&program, phrase).unwrap();
    assert_eq!(
        steps.last().unwrap().word.tier(tone).unwrap().seq[0]
            .links
            .as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
}

#[test]
fn word_stage_delete_delinks_only_the_scoped_part_of_a_shared_autosegment() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
         merge-first:\n    stage: word\n    merge adjacent-equal\n"
    );
    let program = compile(&source).unwrap();
    let mut phrase = build_phrase(&program, "pa pa").unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];
    let tier = phrase.tier_mut(tone).unwrap();
    tier.seq
        .push(Autoseg::linked(high, [AnchorRef::new(Level::Mora, 0)]));
    tier.seq.push(Autoseg::linked(
        high,
        [
            AnchorRef::new(Level::Mora, 0),
            AnchorRef::new(Level::Mora, 1),
        ],
    ));

    let steps = run_program(&program, phrase).unwrap();
    let output = &steps.last().unwrap().word;
    let tier = output.tier(tone).unwrap();
    assert_eq!(
        tier.seq.len(),
        2,
        "the second word still owns the shared tone"
    );
    assert_eq!(
        tier.seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
    assert_eq!(
        tier.seq[1].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 1)]
    );
}

#[test]
fn combined_word_scopes_delete_a_shared_autosegment_without_leaving_a_float() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
         merge-each-word:\n    stage: word\n    merge adjacent-equal\n"
    );
    let program = compile(&source).unwrap();
    let mut phrase = build_phrase(&program, "pa pa").unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];
    let tier = phrase.tier_mut(tone).unwrap();
    tier.seq
        .push(Autoseg::linked(high, [AnchorRef::new(Level::Mora, 0)]));
    tier.seq
        .push(Autoseg::linked(high, [AnchorRef::new(Level::Mora, 1)]));
    tier.seq.push(Autoseg::linked(
        high,
        [
            AnchorRef::new(Level::Mora, 0),
            AnchorRef::new(Level::Mora, 1),
        ],
    ));

    let steps = run_program(&program, phrase).unwrap();
    let tier = steps.last().unwrap().word.tier(tone).unwrap();
    assert_eq!(tier.seq.len(), 2);
    assert!(tier.seq.iter().all(|autoseg| !autoseg.links.is_empty()));
    assert_eq!(
        tier.seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
    assert_eq!(
        tier.seq[1].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 1)]
    );
}

#[test]
fn delete_then_dock_keeps_floating_melody_in_its_original_word() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
         stability:\n    stage: word\n    a => * / _ #\n    Then:\n        dock tone&floating strategy nearest prefer-left\n"
    );
    let program = compile(&source).unwrap();
    let mut phrase = build_phrase(&program, "apa apa").unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];
    phrase
        .tier_mut(tone)
        .unwrap()
        .seq
        .push(Autoseg::linked(high, [AnchorRef::new(Level::Mora, 1)]));

    let steps = run_program(&program, phrase).unwrap();
    let output = &steps.last().unwrap().word;
    assert_eq!(surface_phrase(&program, output).unwrap(), "ap ap");
    assert_eq!(
        output.tier(tone).unwrap().seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
}

#[test]
fn emptied_morph_domain_still_runs_then_melody_actions() {
    let source = format!(
        "{INVENTORY}\nMelody tone {{H}} anchor mora\n\
         cleanup:\n    stage: word\n    a => *\n    Then:\n        merge adjacent-equal\n"
    );
    let program = compile(&source).unwrap();
    let tone = program.tier_named("tone").unwrap();
    let high = program.tiers[0].alphabet[0];

    let derive = |mut input: tshiatun_core::repr::word::Word| {
        let tier = input.tier_mut(tone).unwrap();
        tier.seq.push(Autoseg::floating(high));
        tier.seq.push(Autoseg::floating(high));
        run_program(&program, input)
            .unwrap()
            .last()
            .unwrap()
            .word
            .clone()
    };

    let legacy = derive(tshiatun_dsl::build_word(&program, "a").unwrap());
    let structured = derive(build_phrase(&program, "a").unwrap());
    assert!(legacy.skeleton.is_empty());
    assert!(structured.skeleton.is_empty());
    assert_eq!(legacy.tier(tone).unwrap().seq.len(), 1);
    assert_eq!(structured.tier(tone).unwrap().seq.len(), 1);
}
