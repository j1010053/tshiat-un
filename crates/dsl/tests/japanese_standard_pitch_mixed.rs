use tshiatun_dsl::{build_phrase, compile, run_program, surface_phrase};

#[test]
fn lexical_accent_transfers_to_tone_and_nasal_assimilates_across_words() {
    let program = compile(include_str!(
        "../../../examples/japanese_standard_pitch_mixed.qy"
    ))
    .expect("Japanese mixed example should compile");
    let phrase = build_phrase(&program, "kaáN ka").expect("deep form should build");
    let steps = run_program(&program, phrase).expect("example should execute");
    let surface = surface_phrase(&program, &steps.last().expect("rules exist").word)
        .expect("Spell-out should succeed");

    assert_eq!(surface, "ka[L]a[H]ŋ ka[L]");
}
