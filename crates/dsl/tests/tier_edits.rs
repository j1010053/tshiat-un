use tshiatun_core::repr::melody::{Autoseg, MelodyTier};
use tshiatun_core::repr::notation::render_tier;
use tshiatun_core::repr::prosody::{AnchorRef, Level};
use tshiatun_core::repr::Word;
use tshiatun_dsl::{build_phrase, compile, run_program, surface_phrase, Program};

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Symbol p [cons]
Symbol b [cons]
Symbol a [vowel]
Class vowel {a}
Melody tone {H, L, M} anchor mora
"#;

const REGISTER_TIER: &str = "Melody register {H, D} anchor mora";

fn program(rules: &str) -> Program {
    compile(&format!("{INVENTORY}\n{rules}")).unwrap()
}

fn link(program: &Program, word: &mut Word, name: &str, value: &str, moras: &[u32]) {
    let tier = word.tier_mut(program.tier_named(name).unwrap()).unwrap();
    let val = tier
        .alphabet
        .iter()
        .copied()
        .find(|&val| program.env.vals.resolve(val) == Some(value))
        .unwrap();
    tier.seq.push(Autoseg::linked(
        val,
        moras
            .iter()
            .map(|&index| AnchorRef::new(Level::Mora, index)),
    ));
}

fn tone<'w>(program: &Program, word: &'w Word) -> &'w MelodyTier {
    word.tier(program.tier_named("tone").unwrap()).unwrap()
}

#[test]
fn edits_preserve_tier_order_and_spread_links_and_leave_other_tiers_alone() {
    let program = program(&format!(
        "{REGISTER_TIER}\nlower: replace <tone>H => L\nremove: delete <tone>L"
    ));
    let mut word = build_phrase(&program, "pa ba").unwrap();
    link(&program, &mut word, "tone", "H", &[0, 1]);
    link(&program, &mut word, "tone", "M", &[1]);
    link(&program, &mut word, "register", "H", &[0]);
    let register = program.tier_named("register").unwrap();

    let steps = run_program(&program, word.clone()).unwrap();
    assert_eq!(steps[0].rule, "lower");
    assert_eq!(
        render_tier(tone(&program, &steps[0].word), &program.env.vals),
        "L~μ0~μ1 M~μ1"
    );
    assert_eq!(
        render_tier(tone(&program, &steps[1].word), &program.env.vals),
        "M~μ1"
    );
    for step in &steps {
        assert_eq!(step.word.skeleton, word.skeleton);
        assert_eq!(step.word.morph, word.morph);
        assert_eq!(step.word.tier(register), word.tier(register));
        assert!(step.issues.is_empty(), "{:?}", step.issues);
    }
}

#[test]
fn floating_replacement_keeps_origin_in_the_word_that_lost_its_anchor() {
    let program = program(
        "anchor-loss: a => * / # _ #\n\
         floating-change: replace <tone>H&floating => L\n\
         linked-only: delete <tone>L\n\
         floating-loss: delete tone&floating\n",
    );
    let mut word = build_phrase(&program, "a pa").unwrap();
    link(&program, &mut word, "tone", "H", &[0]);
    link(&program, &mut word, "tone", "H", &[1]);

    let steps = run_program(&program, word).unwrap();
    let source = &tone(&program, &steps[0].word).seq[0];
    assert_eq!(source.origin, Some(0));
    assert!(source.origin_morphs.contains(&0));
    let replaced = &tone(&program, &steps[1].word).seq[0];
    assert!(replaced.is_floating());
    assert_eq!(program.env.vals.resolve(replaced.val), Some("L"));
    assert_eq!(replaced.origin, source.origin);
    assert_eq!(replaced.origin_morphs, source.origin_morphs);
    assert_eq!(steps[2].word, steps[1].word);
    assert_eq!(
        render_tier(tone(&program, &steps[3].word), &program.env.vals),
        "H~μ0"
    );
}

#[test]
fn replacement_composes_with_docking_in_the_same_leaf() {
    let program = program(
        "seed: insert M floating near mora\n\
         relabel-and-dock:\n    replace M&floating => L\n    dock tone&floating strategy nearest\n",
    );
    let word = build_phrase(&program, "pa").unwrap();
    let steps = run_program(&program, word).unwrap();
    assert_eq!(
        render_tier(tone(&program, &steps[1].word), &program.env.vals),
        "L~μ0"
    );
    assert_eq!(tone(&program, &steps[1].word).seq[0].origin, Some(0));
}

#[test]
fn signed_values_work_with_and_without_a_tier_qualifier() {
    let program = program(
        "Melody nasal {+nasal, -nasal} anchor mora\n\
         seed: fill nasal Ø => +nasal\n\
         oral: replace +nasal => -nasal\n\
         clear: delete <nasal>-nasal\n",
    );
    let tier = program.tier_named("nasal").unwrap();
    let steps = run_program(&program, build_phrase(&program, "pa").unwrap()).unwrap();
    assert_eq!(
        render_tier(steps[1].word.tier(tier).unwrap(), &program.env.vals),
        "-nasal~μ0"
    );
    assert!(steps[2].word.tier(tier).unwrap().seq.is_empty());
}

#[test]
fn editing_one_word_only_changes_its_links_on_a_shared_autosegment() {
    for (edit, expected) in [
        ("replace <tone>H => L", "H~μ0 L~μ1"),
        ("delete <tone>H", "H~μ0"),
    ] {
        let program = program(&format!("choose: p => p\n    Else: {edit}"));
        let mut word = build_phrase(&program, "pa ba").unwrap();
        link(&program, &mut word, "tone", "H", &[0, 1]);
        let steps = run_program(&program, word).unwrap();
        assert_eq!(
            render_tier(tone(&program, &steps[0].word), &program.env.vals),
            expected
        );
        assert!(steps[0].issues.is_empty(), "{:?}", steps[0].issues);
    }
}

#[test]
fn merge_and_delete_can_remove_separate_parts_of_the_same_shared_node() {
    let program = program("cleanup: merge adjacent-equal\n    Else: delete <tone>H");
    let mut word = build_phrase(&program, "pa ba").unwrap();
    link(&program, &mut word, "tone", "H", &[0]);
    link(&program, &mut word, "tone", "H", &[0, 1]);

    let steps = run_program(&program, word).unwrap();
    assert_eq!(
        render_tier(tone(&program, &steps[0].word), &program.env.vals),
        "H~μ0"
    );
}

#[test]
fn simultaneous_edits_use_source_precedence_and_then_reads_the_new_value() {
    let program = program(
        "parallel:\n    replace <tone>H => L\n    delete <tone>H\n    delete <tone>L\n\
         sequential:\n    replace <tone>L => H\n    Then: delete <tone>H\n",
    );
    let mut word = build_phrase(&program, "pa").unwrap();
    link(&program, &mut word, "tone", "H", &[0]);
    let steps = run_program(&program, word).unwrap();
    assert_eq!(
        render_tier(tone(&program, &steps[0].word), &program.env.vals),
        "L~μ0"
    );
    assert!(tone(&program, &steps[1].word).seq.is_empty());
}

#[test]
fn identity_replacement_matches_only_the_word_with_a_target() {
    let program = program("choose: replace <tone>H => H\n    Else: p => b");
    let mut word = build_phrase(&program, "pa pa").unwrap();
    link(&program, &mut word, "tone", "H", &[0]);
    let steps = run_program(&program, word.clone()).unwrap();
    assert_eq!(surface_phrase(&program, &steps[0].word).unwrap(), "pa ba");
    assert_eq!(tone(&program, &steps[0].word), tone(&program, &word));
}

#[test]
fn compile_rejects_ambiguous_and_cross_tier_edits() {
    for (statement, diagnostic) in [
        ("delete H", "declared on multiple tiers"),
        ("replace <tone>H => D", r#"not declared on tier "tone""#),
        ("delete <missing>H", r#"unknown name "missing""#),
        ("delete <tone>Ø", "expected a tier name or <tier>value"),
    ] {
        let error = compile(&format!("{INVENTORY}\n{REGISTER_TIER}\nedit: {statement}"))
            .unwrap_err()
            .to_string();
        assert!(error.contains(diagnostic), "{statement}: {error}");
    }
}

#[test]
fn edit_keywords_can_still_be_segment_symbols() {
    let program = program(
        "Symbol delete [cons]\nSymbol replace [cons]\n\
         segmental:\n    delete a => p a\n    replace a => b a\n",
    );
    let word = build_phrase(&program, "deletea replacea").unwrap();
    let steps = run_program(&program, word).unwrap();
    assert_eq!(surface_phrase(&program, &steps[0].word).unwrap(), "pa ba");
}

#[test]
fn delink_records_the_last_host_and_redocks_in_the_same_word() {
    let program =
        program("release: delink <tone>H / b _\nrestore: dock tone&floating strategy nearest");
    let mut input = build_phrase(&program, "pa baba").unwrap();
    link(&program, &mut input, "tone", "H", &[0]);
    link(&program, &mut input, "tone", "H", &[2]);
    let steps = run_program(&program, input.clone()).unwrap();
    let released = &tone(&program, &steps[0].word).seq[1];
    assert!(released.is_floating());
    assert_eq!(released.origin, Some(2));
    let owners: Vec<_> = released
        .origin_morphs
        .iter()
        .map(|&index| input.morph[index])
        .collect();
    assert_eq!(owners.len(), 2);
    assert!(owners
        .iter()
        .all(|bracket| (bracket.lo, bracket.hi) == (2, 6)));
    assert!(owners
        .iter()
        .any(|b| b.unit == tshiatun_core::repr::word::MorphUnit::Word));
    assert!(owners
        .iter()
        .any(|b| b.unit == tshiatun_core::repr::word::MorphUnit::Stem));
    assert_eq!(
        tone(&program, &steps[1].word).seq[1].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 2)]
    );
    assert_eq!(
        tone(&program, &steps[0].word).seq[0],
        tone(&program, &input).seq[0]
    );
}

#[test]
fn conditions_select_individual_links_with_alternatives_and_exclusions() {
    for (statement, expected) in [
        ("delink <tone>H", "H~μ0~μ2"),
        ("delete <tone>H", "H~μ0~μ2"),
        ("replace <tone>H => L", "H~μ0 L~μ1 H~μ2"),
    ] {
        let program = program(&format!(
            "edit: {statement} / {{p _, b _}} // {{# p _, _ #}}"
        ));
        let mut input = build_phrase(&program, "papaba").unwrap();
        link(&program, &mut input, "tone", "H", &[0, 1, 2]);
        let steps = run_program(&program, input).unwrap();
        assert_eq!(
            render_tier(tone(&program, &steps[0].word), &program.env.vals),
            expected
        );
        assert!(steps[0].issues.is_empty(), "{:?}", steps[0].issues);
    }
}

#[test]
fn scope_edges_do_not_create_phrase_boundaries_or_allow_implicit_crossings() {
    for (stage, env, expected) in [
        ("word", "_ ||", "H~μ0 L~μ1"),
        ("stem", "_ #", "H~μ0 L~μ1"),
        ("phrase", "_ b", "H~μ0 H~μ1"),
        ("word", "_ ## b", "H~μ0 H~μ1"),
        ("phrase", "_ ## b", "L~μ0 H~μ1"),
    ] {
        let program = program(&format!(
            "edit:\n    stage: {stage}\n    replace <tone>H => L / {env}"
        ));
        let input = if stage == "stem" { "pa+ba" } else { "pa ba" };
        let mut input = build_phrase(&program, input).unwrap();
        for index in [0, 1] {
            link(&program, &mut input, "tone", "H", &[index]);
        }
        let steps = run_program(&program, input).unwrap();
        assert_eq!(
            render_tier(tone(&program, &steps[0].word), &program.env.vals),
            expected,
            "{stage} {env}"
        );
    }
}

#[test]
fn melody_neighbors_follow_node_order_including_contours_and_require_word_seams() {
    let program = program("sandwich: replace <tone>M => L / <tone>H _ <tone>H");
    let mut input = build_phrase(&program, "papa").unwrap();
    link(&program, &mut input, "tone", "H", &[0]);
    link(&program, &mut input, "tone", "M", &[0]);
    let low = tone(&program, &input).alphabet[1];
    input
        .tier_mut(program.tier_named("tone").unwrap())
        .unwrap()
        .seq
        .push(Autoseg::floating(low));
    link(&program, &mut input, "tone", "H", &[1]);
    link(&program, &mut input, "tone", "M", &[1]);
    let steps = run_program(&program, input).unwrap();
    let seq = &tone(&program, &steps[0].word).seq;
    assert_eq!(program.env.vals.resolve(seq[1].val), Some("L"));
    assert_eq!(program.env.vals.resolve(seq[4].val), Some("M"));

    for (stage, env, matches) in [
        ("phrase", "_ <tone>L", false),
        ("phrase", "_ ## <tone>L", true),
        ("word", "_ ## <tone>L", false),
    ] {
        let program = compile(&format!(
            "{INVENTORY}\nrelease:\n    stage: {stage}\n    delink <tone>H / {env}"
        ))
        .unwrap();
        let mut input = build_phrase(&program, "pa ba").unwrap();
        link(&program, &mut input, "tone", "H", &[0]);
        link(&program, &mut input, "tone", "L", &[1]);
        let steps = run_program(&program, input).unwrap();
        assert_eq!(tone(&program, &steps[0].word).seq[0].is_floating(), matches);
    }
}

#[test]
fn direct_association_checks_the_exact_anchor_and_does_not_match_a_floating_origin() {
    let program = program(&format!(
        "{REGISTER_TIER}\nrelease: delink <tone>H / _~<register>D\n\
         floating: replace <tone>H&floating => L / _~<register>D"
    ));
    let mut input = build_phrase(&program, "papa").unwrap();
    link(&program, &mut input, "tone", "H", &[0, 1]);
    link(&program, &mut input, "tone", "H", &[1]);
    link(&program, &mut input, "register", "D", &[1]);
    let steps = run_program(&program, input).unwrap();
    let seq = &tone(&program, &steps[1].word).seq;
    assert_eq!(seq[0].links.as_slice(), &[AnchorRef::new(Level::Mora, 0)]);
    assert!(seq[1].is_floating());
    assert_eq!(seq[1].origin, Some(1));
    assert_eq!(program.env.vals.resolve(seq[1].val), Some("H"));
    assert_eq!(steps[0].word, steps[1].word);
}

#[test]
fn floating_segment_context_uses_provenance_and_delink_on_a_float_falls_through() {
    let program = program(
        "choose: delink tone&floating\n    Else: replace H&floating => L / b _\n\
         final: delete L&floating // _ #",
    );
    let mut input = build_phrase(&program, "paba").unwrap();
    let high = tone(&program, &input).alphabet[0];
    let tier = input.tier_mut(program.tier_named("tone").unwrap()).unwrap();
    for origin in [None, Some(0), Some(1)] {
        let mut node = Autoseg::floating(high);
        node.origin = origin;
        tier.seq.push(node);
    }
    let steps = run_program(&program, input).unwrap();
    let tier = tone(&program, &steps[1].word);
    let values: Vec<_> = tier
        .seq
        .iter()
        .map(|n| program.env.vals.resolve(n.val).unwrap())
        .collect();
    assert_eq!(values, ["H", "H", "L"]);
    assert_eq!(tier.seq[2].origin, Some(1));
}

#[test]
fn filtered_environment_and_feature_variables_use_the_segment_matcher() {
    let program = program(
        "filtered [vowel]: replace H => L / a _ a\n\
                           agree: delink <tone>L / [αType] _ [αType]",
    );
    let mut input = build_phrase(&program, "apabapa").unwrap();
    for index in 0..4 {
        link(&program, &mut input, "tone", "H", &[index]);
    }
    let steps = run_program(&program, input).unwrap();
    let filtered = tone(&program, &steps[0].word);
    assert_eq!(
        render_tier(filtered, &program.env.vals),
        "H~μ0 L~μ1 L~μ2 H~μ3"
    );
    let seq = &tone(&program, &steps[1].word).seq;
    assert!(seq[1].is_floating() && seq[2].is_floating());
}

#[test]
fn parallel_edits_claim_links_once_and_read_the_frozen_environment() {
    let program = program(
        "first:\n    delink <tone>H / b _\n    replace <tone>H => L\n\
         sequential: delink <tone>L\n    Then: replace <tone>L&floating => M / p _",
    );
    let mut input = build_phrase(&program, "paba").unwrap();
    link(&program, &mut input, "tone", "H", &[0]);
    link(&program, &mut input, "tone", "H", &[1]);
    let steps = run_program(&program, input).unwrap();
    let first = &tone(&program, &steps[0].word).seq;
    assert!(first[1].is_floating());
    assert_eq!(program.env.vals.resolve(first[1].val), Some("H"));
    let last = &tone(&program, &steps[1].word).seq;
    assert!(last[0].is_floating());
    assert_eq!(program.env.vals.resolve(last[0].val), Some("M"));
}

#[test]
fn context_diagnostics_and_keyword_segment_symbols() {
    for (rule, error) in [
        ("delete <tone>H / <tone>Q _", "not declared on tier"),
        ("delink <tone>H / _~H", "ambiguous association"),
        (
            "replace <tone>H => M / <register>D _",
            "adjacency requires the target tier",
        ),
    ] {
        let error_text = compile(&format!("{INVENTORY}\n{REGISTER_TIER}\nedit: {rule}"))
            .unwrap_err()
            .to_string();
        assert!(error_text.contains(error), "{error_text}");
    }
    let program = program("Symbol delink [cons]\nedit: delink a => b a / _ #");
    let input = build_phrase(&program, "delinka").unwrap();
    let steps = run_program(&program, input).unwrap();
    assert_eq!(surface_phrase(&program, &steps[0].word).unwrap(), "ba");
}

#[test]
fn splitting_a_spread_node_keeps_edges_created_or_removed_in_the_same_leaf() {
    for (verb, expected) in [
        ("spread H rightward within pword", "H~μ0 L~μ1 H~μ2"),
        ("shift 1 mora rightward", "L~μ1 H~μ2"),
    ] {
        let program = program(&format!("edit:\n    replace H => L / b _\n    {verb}"));
        let mut input = build_phrase(&program, "pabapa").unwrap();
        link(&program, &mut input, "tone", "H", &[0, 1]);
        let steps = run_program(&program, input).unwrap();
        assert_eq!(
            render_tier(tone(&program, &steps[0].word), &program.env.vals),
            expected,
            "{verb}"
        );
        assert!(steps[0].issues.is_empty());
    }
}

#[test]
fn an_environment_reads_the_snapshot_and_then_sees_the_new_association_state() {
    let program = program(
        "detach:\n    delink H\n    replace M => L / _~H\n\
                           later: replace L => M / _~H",
    );
    let mut input = build_phrase(&program, "pa").unwrap();
    link(&program, &mut input, "tone", "H", &[0]);
    link(&program, &mut input, "tone", "M", &[0]);
    let steps = run_program(&program, input).unwrap();
    let seq = &tone(&program, &steps[0].word).seq;
    assert!(seq[0].is_floating());
    assert_eq!(program.env.vals.resolve(seq[1].val), Some("L"));
    assert_eq!(steps[0].word, steps[1].word);
}

#[test]
fn a_syllable_anchor_uses_the_full_host_span_for_environment_matching() {
    let program = program(
        "Melody stress {S, W} anchor syllable\n\
                           seed: fill stress Ø => S\n\
                           weaken: replace <stress>S => W / # _ b",
    );
    let input = build_phrase(&program, "paba papa").unwrap();
    let steps = run_program(&program, input).unwrap();
    let stress = steps[1]
        .word
        .tier(program.tier_named("stress").unwrap())
        .unwrap();
    assert_eq!(
        render_tier(stress, &program.env.vals),
        "W~σ0 S~σ1 S~σ2 S~σ3"
    );
}

#[test]
fn delinking_and_losing_a_host_in_one_leaf_keeps_the_empty_domains_ownership() {
    let program = program(
        "release:\n    delink <tone>H / # _ #\n    a => * / # _ #\n\
                           probe: replace H&floating => L / b _\n\
                           clean: delete H&floating",
    );
    let mut input = build_phrase(&program, "a ba").unwrap();
    link(&program, &mut input, "tone", "H", &[0]);
    link(&program, &mut input, "tone", "H", &[1]);
    let steps = run_program(&program, input).unwrap();
    let node = &tone(&program, &steps[0].word).seq[0];
    assert!(node.is_floating());
    assert_eq!(node.origin, Some(0));
    assert!(node.origin_morphs.contains(&0));
    // `probe` matches nothing; as a query rule it only reparses (I38), which
    // clears the stale flags and leaves the structure as it was.
    let mut unchanged = steps[0].word.clone();
    unchanged.stale = steps[1].word.stale;
    assert_eq!(steps[1].word, unchanged);
    assert_eq!(
        render_tier(tone(&program, &steps[2].word), &program.env.vals),
        "H~μ0"
    );
}

#[test]
fn crossing_links_still_require_an_explicit_seam_for_a_melody_neighbor() {
    let program = program(
        "no-seam:\n    stage: phrase\n    replace L => M / _ <tone>H\n\
                           seam:\n    stage: phrase\n    replace L => M / _ ## <tone>H",
    );
    let mut input = build_phrase(&program, "pa ba").unwrap();
    link(&program, &mut input, "tone", "L", &[1]);
    link(&program, &mut input, "tone", "H", &[0]);
    let steps = run_program(&program, input.clone()).unwrap();
    assert_eq!(steps[0].word, input);
    assert_eq!(
        program
            .env
            .vals
            .resolve(tone(&program, &steps[1].word).seq[0].val),
        Some("M")
    );
}
