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
