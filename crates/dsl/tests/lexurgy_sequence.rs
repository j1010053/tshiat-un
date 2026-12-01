use tshiatun_dsl::{build_word, compile, run_program, Program};

fn change(source: &str, input: &str) -> String {
    let program = compile(source).expect("rule file should compile");
    let word = build_word(&program, input).expect("word should build");
    let steps = run_program(&program, word).expect("rules should run");
    let final_word = steps.last().map(|s| &s.word).expect("at least one rule");
    render(&program, final_word)
}

fn render(program: &Program, word: &tshiatun_core::repr::word::Word) -> String {
    word.skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect()
}

#[test]
fn defaults_negative_features_and_sequence_coalescence() {
    let source = r#"
Feature Type(*cons, vowel)
Feature Manner(stop, fric)
Feature Breath(*unvcd, vcd)
Symbol p [stop]
Symbol b [stop vcd]
Symbol f [fric]
Symbol a [vowel]

coalesce:
    [stop !vcd] [fric] => [vcd] *
"#;
    assert_eq!(change(source, "pfa"), "ba");
}

#[test]
fn paired_alternatives_and_expression_precedence() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol p
Symbol f
Symbol b
Symbol x
Symbol a [vowel]
Symbol i [vowel]

precedence:
    p f => b *
    f => x
swap:
    {a, i} => {i, a}
"#;
    assert_eq!(change(source, "pfai"), "bia");
}

/// A propagating rule that never settles reports the trail that got it there —
/// the shape of the divergence is only visible in the trajectory.
#[test]
fn a_propagation_cycle_reports_the_last_few_versions() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol p
Symbol a [vowel]
Symbol e [vowel]

swap propagate:
    {a, e} => {e, a}
"#;
    let program = compile(source).expect("rule file should compile");
    let word = build_word(&program, "apa").expect("word should build");
    let error = run_program(&program, word).expect_err("swapping never settles");

    let message = error.to_string();
    assert!(message.contains("entered a cycle"), "unexpected: {message}");
    assert!(
        message.ends_with("apa -> epe -> apa"),
        "unexpected: {message}"
    );
}

#[test]
fn alpha_feature_copy_filter_and_propagation_reach_fixed_point() {
    let source = r#"
Feature Type(*cons, vowel)
Feature Height(high, low)
Symbol p
Symbol i [vowel high]
Symbol a [vowel low]

harmony [vowel] propagate:
    [vowel] => [αHeight] / [vowel αHeight] _
"#;
    assert_eq!(change(source, "ipaa"), "ipii");
}

#[test]
fn quantified_context_and_negative_environment() {
    let source = r#"
Feature Type(*cons, vowel)
Feature Manner(*stop, sonor)
Symbol p
Symbol l [sonor]
Symbol a [vowel]
Symbol i [vowel]

raise-final:
    a => i / i [cons]* _ // _ [sonor]
"#;
    assert_eq!(change(source, "ippa"), "ippi");
    assert_eq!(change(source, "ipal"), "ipal");
}

#[test]
fn target_repeater_backtracks_into_the_following_environment() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol x

backtrack:
    a+ => x / _ a
"#;
    assert_eq!(change(source, "aaa"), "xa");
}

#[test]
fn alternatives_are_ordered_by_expression_then_position_then_branch() {
    let source = r#"
Symbol a
Symbol b
Symbol x
Symbol y
Class vowel {a, b, x, y}

ordered:
    {b, a b} => {x, y *}
"#;
    assert_eq!(change(source, "ab"), "y");
}

#[test]
fn left_environment_matches_backward_from_the_target() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol i [vowel]
Symbol p
Symbol x

backward:
    p => x / i [cons]* p _
"#;
    assert_eq!(change(source, "ippp"), "ipxx");
}

#[test]
fn undeclared_literals_are_registered_as_opaque_symbols() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]

opaque:
    a => ɨ
"#;
    assert_eq!(change(source, "a"), "ɨ");
}

#[test]
fn literal_sequences_do_not_shadow_their_declared_segments() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol b [cons]
Symbol x [vowel]
Symbol z [vowel]
Class vowel {a, x, z}

first:
    a => x
second:
    ab => z
"#;
    assert_eq!(change(source, "ab"), "xb");
}

#[test]
fn multisegment_literal_can_contract_to_one_segment() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol b [cons]
Symbol z [vowel]
Class vowel {a, z}

contract:
    ab => z
"#;
    assert_eq!(change(source, "ab"), "z");
}

#[test]
fn matrix_output_applies_to_every_segment_of_a_literal() {
    let source = r#"
Feature Type(*cons, vowel)
Feature Quality(iq, eq)
Feature Tone(*low, high)
Symbol i [vowel iq]
Symbol e [vowel eq]
Symbol í [vowel iq high]
Symbol é [vowel eq high]
Class vowel {i, e, í, é}

raise:
    ie => [high]
"#;
    assert_eq!(change(source, "ie"), "íé");
}

#[test]
fn explicitly_declared_multichar_symbol_wins_longest_match() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol t [cons]
Symbol s [cons]
Symbol ts [vowel]
Symbol x [vowel]
Class vowel {ts, x}

first:
    t => x
second:
    ts => x
"#;
    assert_eq!(change(source, "ts"), "x");
}

#[test]
fn segment_increasing_literal_replacement_expands_via_insert() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol b [cons]
Symbol c [cons]
Class vowel {a}

expand:
    a => bc
"#;
    let program = compile(source).expect("1-to-N expansion should compile");
    let word = build_word(&program, "a").expect("word should build");
    let steps = run_program(&program, word).expect("derivation should run");
    let last = &steps.last().expect("one rule").word;
    let result: String = last
        .skeleton
        .iter()
        .filter_map(|seg| program.env.syms.resolve(seg.sym))
        .collect();
    assert_eq!(result, "bc");
}
