use tshiatun_core::lifecycle::EngineError;
use tshiatun_dsl::{build_word, compile, run_program, surface_phrase};

const INVENTORY: &str = r#"
Feature Place(lab, apic, vel)
Symbol p [lab]
Symbol t [apic]
Symbol k [vel]
Class vowel {p, t, k}
"#;

fn change(rule: &str, input: &str) -> String {
    let program =
        compile(&format!("{INVENTORY}\n{rule}")).expect("feature-variable rule should compile");
    let word = build_word(&program, input).expect("input should parse");
    let steps = run_program(&program, word).expect("rule should execute");
    surface_phrase(&program, &steps.last().expect("one rule").word)
        .expect("surface rendering should succeed")
}

#[test]
fn greek_feature_variable_identities_bind_independently() {
    assert_eq!(
        change("swap: [αPlace] [βPlace] => [βPlace] [αPlace]\n", "pt",),
        "tp"
    );
    assert_eq!(
        change(
            "rotate: [αPlace] [βPlace] [γPlace] => [γPlace] [αPlace] [βPlace]\n",
            "ptk",
        ),
        "kpt"
    );
}

#[test]
fn ascii_aliases_canonicalize_and_can_mix_with_greek_variables() {
    assert_eq!(
        change(
            r"swap: [αPlace] [\b\Place] => [\b\Place] [\a\Place]
",
            "pt",
        ),
        "tp"
    );
    assert_eq!(
        change(
            r"rotate: [\a\Place] [\b\Place] [\g\Place] => [\g\Place] [\a\Place] [\b\Place]
",
            "ptk",
        ),
        "kpt"
    );
}

#[test]
fn arbitrary_ascii_letter_aliases_remain_distinct_identities() {
    assert_eq!(
        change(
            r"swap: [\c\Place] [\d\Place] => [\d\Place] [\c\Place]
",
            "pt",
        ),
        "tp"
    );
}

#[test]
fn repeated_variable_identity_requires_the_same_field_value() {
    let rule = "same: [αPlace] [αPlace] => k k\n";

    assert_eq!(change(rule, "pp"), "kk");
    assert_eq!(change(rule, "pt"), "pt");
}

#[test]
fn the_same_identity_does_not_cross_feature_fields() {
    let source = r#"
Feature Place(lab, apic)
Feature Height(high, low)
Symbol p [lab high]
Symbol t [apic low]
Class vowel {p, t}

cross-field: [αPlace] => [αHeight]
"#;
    let program = compile(source).expect("cross-field variable rule should compile");
    let word = build_word(&program, "p").expect("input should parse");

    assert!(matches!(
        run_program(&program, word),
        Err(EngineError::UnboundFeatureVariable { idx: 0 })
    ));
}
