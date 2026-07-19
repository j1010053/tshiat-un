use tshiatun_dsl::{build_word, compile, run_program, surface};

#[test]
fn lexical_accent_transfers_to_tone_and_nasal_assimilates_across_word_marker() {
    let program = compile(include_str!("../../../examples/japanese_standard_pitch_mixed.qy"))
        .expect("Japanese mixed example should compile");
    let word = build_word(&program, "kaáNBka").expect("deep form should build");
    let steps = run_program(&program, word).expect("example should execute");
    let surface = surface(&program, &steps.last().expect("rules exist").word)
        .expect("Spell-out is declared")
        .expect("Spell-out should succeed");

    assert_eq!(surface, "k a[L] a[H] ŋ B k a[L]");
}
