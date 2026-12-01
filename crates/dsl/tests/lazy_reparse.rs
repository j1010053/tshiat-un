//! D23 lazy reparse: stale moras and syllables are rebuilt right before a
//! query rule reads them; repair and melody-only rules see them stale.

use tshiatun_core::repr::melody::Autoseg;
use tshiatun_core::repr::notation::render_prosody;
use tshiatun_core::repr::prosody::{AnchorRef, Level};
use tshiatun_core::repr::word::Word;
use tshiatun_dsl::{build_word, compile, run_program, Program, StepRecord};

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol p [cons]
Symbol m [cons]
Class vowel {a}
Class cons {p, m}
Parse mora: @vowel | @vowel :: @cons
Parse syllable: @cons? :: @vowel :: @cons?
Melody tone {H, L} anchor mora
"#;

fn program(rules: &str) -> Program {
    compile(&format!("{INVENTORY}\n{rules}\n")).expect("rules should compile")
}

fn steps(program: &Program, word: Word) -> Vec<StepRecord> {
    run_program(program, word).expect("derivation should run")
}

fn reparsed(step: &StepRecord) -> bool {
    step.diags
        .iter()
        .any(|diag| diag.message.contains("lazy reparse triggered"))
}

fn stale(word: &Word) -> bool {
    word.stale.is_stale(Level::Syllable)
}

/// Link one tone value to the given moras of a freshly built word.
fn link(program: &Program, word: &mut Word, value: &str, moras: &[u32]) {
    let tier = word.tier_mut(program.tier_named("tone").unwrap()).unwrap();
    let val = *tier
        .alphabet
        .iter()
        .find(|&&val| program.env.vals.resolve(val) == Some(value))
        .unwrap();
    tier.seq.push(Autoseg::linked(
        val,
        moras.iter().map(|&mora| AnchorRef::new(Level::Mora, mora)),
    ));
}

#[test]
fn the_next_query_rule_reads_rebuilt_syllables() {
    let program = program("grow: * => a / _ #\nread: p => p");
    let word = build_word(&program, "pam").unwrap();
    assert_eq!(render_prosody(&word), "σ0[0,3) μ0[1,2) μ1[2,3)");

    let steps = steps(&program, word);
    // The insertion only marks; nothing has read the structure yet.
    assert!(stale(&steps[0].word));
    assert!(!reparsed(&steps[0]));
    // `read` is a query rule: pa.ma, and the old coda m is now an onset.
    assert!(reparsed(&steps[1]));
    assert!(!stale(&steps[1].word));
    assert_eq!(
        render_prosody(&steps[1].word),
        "σ0[0,2) σ1[2,4) μ0[1,2) μ1[3,4)"
    );
}

#[test]
fn a_tone_on_a_lost_mora_floats_with_its_origin() {
    let program = program("grow: * => a / _ #\nread: p => p");
    let mut word = build_word(&program, "pam").unwrap();
    link(&program, &mut word, "H", &[0]);
    link(&program, &mut word, "L", &[1]);

    let steps = steps(&program, word);
    let tone = steps[1]
        .word
        .tier(program.tier_named("tone").unwrap())
        .unwrap();
    assert_eq!(
        tone.seq[0].links.as_slice(),
        &[AnchorRef::new(Level::Mora, 0)]
    );
    assert!(tone.seq[1].is_floating());
    assert_eq!(tone.seq[1].origin, Some(1));
    assert!(steps[1]
        .diags
        .iter()
        .any(|diag| diag.message.contains("1 autosegment(s) lost their anchors")));
}

#[test]
fn melody_only_rules_read_the_stale_structure() {
    let program = program("grow: * => a / _ #\nocp: merge adjacent-equal\nread: p => p");
    let steps = steps(&program, build_word(&program, "pam").unwrap());
    assert!(stale(&steps[1].word));
    assert!(!reparsed(&steps[1]));
    assert!(reparsed(&steps[2]));
}

#[test]
fn repair_keeps_the_empty_mora_and_derived_length_survives_a_reparse() {
    let source = format!(
        "{}\nread: a => a\n",
        include_str!("../../../examples/8_4_compensatory.qy")
    );
    let program = compile(&source).unwrap();
    let steps = steps(&program, build_word(&program, "ak").unwrap());
    // coda-loss and repair-mora: no reparse, so dominate finds the empty mora.
    assert!(!reparsed(&steps[0]) && !reparsed(&steps[1]));
    assert_eq!(render_prosody(&steps[1].word), "σ0[0,1) μ0[0,1) μ1[0,1)");
    // The later query rule reparses; both moras of the long vowel stay.
    assert!(reparsed(&steps[2]));
    assert_eq!(render_prosody(&steps[2].word), "σ0[0,1) μ0[0,1) μ1[0,1)");
}

#[test]
fn a_then_leaf_reads_what_the_previous_leaf_committed() {
    let program = program("r:\n    * => a / _ #\n    Then: p => p");
    let steps = steps(&program, build_word(&program, "pam").unwrap());
    assert!(reparsed(&steps[0]));
    assert!(!stale(&steps[0].word));
}

#[test]
fn explicit_reparse_always_runs() {
    let program = program("grow: * => a / _ #\nagain: reparse syllable");
    let steps = steps(&program, build_word(&program, "pam").unwrap());
    assert!(reparsed(&steps[1]));
    assert!(!stale(&steps[1].word));
    assert!(!steps[1]
        .diags
        .iter()
        .any(|diag| diag.message.contains("no applicable target")));

    let error = compile(&format!("{INVENTORY}\nr: reparse foot\n")).unwrap_err();
    assert!(error.to_string().contains("reparse foot"), "{error}");
}
