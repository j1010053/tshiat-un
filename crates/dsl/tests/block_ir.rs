use tshiatun_core::repr::prosody::{AnchorRef, Level};
use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions, DeferredKind};
use tshiatun_dsl::{build_phrase, build_word, compile, run_program, surface_phrase};

const INVENTORY: &str = r#"
Symbol a
Symbol b
Symbol c
Symbol u
Symbol o
Class vowel {a, b, c, u, o}
"#;

fn program(rule: &str) -> tshiatun_dsl::Program {
    compile(&format!("{INVENTORY}\n{rule}")).expect("block rule should compile")
}

fn change_word(rule: &str, input: &str) -> String {
    let program = program(rule);
    let word = build_word(&program, input).expect("word should parse");
    let steps = run_program(&program, word).expect("block should run");
    surface_phrase(&program, &steps.last().expect("one named rule").word)
        .expect("surface should render")
}

#[test]
fn ordinary_expressions_are_simultaneous_but_then_reads_the_commit() {
    assert_eq!(change_word("chain:\n    a => b\n    b => c\n", "a"), "b");
    assert_eq!(
        change_word("chain:\n    a => b\n    Then: b => c\n", "a"),
        "c"
    );
}

#[test]
fn else_uses_match_not_structural_change() {
    let program = program("choice:\n    a => a\n    Else: a => b\n");
    let word = build_word(&program, "a").unwrap();
    let steps = run_program(&program, word).unwrap();

    assert_eq!(surface_phrase(&program, &steps[0].word).unwrap(), "a");
    assert!(steps[0]
        .diags
        .iter()
        .all(|diag| !diag.message.contains("noop")));
}

#[test]
fn word_stage_selects_else_per_word_while_phrase_stage_selects_once() {
    let word_program = program("choice:\n    stage: word\n    a => b\n    Else: u => o\n");
    let phrase = build_phrase(&word_program, "a u").unwrap();
    let steps = run_program(&word_program, phrase).unwrap();
    assert_eq!(
        surface_phrase(&word_program, &steps[0].word).unwrap(),
        "b o"
    );

    let phrase_program = program("choice:\n    stage: phrase\n    a => b\n    Else: u => o\n");
    let phrase = build_phrase(&phrase_program, "a u").unwrap();
    let steps = run_program(&phrase_program, phrase).unwrap();
    assert_eq!(
        surface_phrase(&phrase_program, &steps[0].word).unwrap(),
        "b u"
    );
}

#[test]
fn then_keeps_stable_word_and_stem_domains_after_deletion() {
    let word_program = program(
        "stable:\n    stage: word\n    a => *\n    Then:\n        u => o\n        o => c\n",
    );
    let phrase = build_phrase(&word_program, "u a u").unwrap();
    let steps = run_program(&word_program, phrase).unwrap();
    assert_eq!(
        surface_phrase(&word_program, &steps[0].word).unwrap(),
        "o o"
    );

    let stem_program = program(
        "stable:\n    stage: stem\n    a => *\n    Then:\n        u => o\n        o => c\n",
    );
    let word = build_phrase(&stem_program, "u+a+u").unwrap();
    let steps = run_program(&stem_program, word).unwrap();
    assert_eq!(
        surface_phrase(&stem_program, &steps[0].word).unwrap(),
        "o+o"
    );
}

#[test]
fn local_propagate_does_not_escape_a_deleted_else_domain() {
    let program = program(
        "stable:\n    stage: word\n    u => u\n    Else propagate:\n        a => *\n        u => o\n        o => c\n",
    );
    let phrase = build_phrase(&program, "a u").unwrap();
    let steps = run_program(&program, phrase).unwrap();

    assert_eq!(surface_phrase(&program, &steps[0].word).unwrap(), "u");
}

#[test]
fn local_and_named_propagate_repeat_the_block_they_modify() {
    assert_eq!(
        change_word(
            "local:\n    a => b / # _\n    Then propagate: a => b / b _\n",
            "aaa",
        ),
        "bbb"
    );
    assert_eq!(
        change_word(
            "outer propagate:\n    a => b / # _\n    Else: a => b / b _\n",
            "aaa",
        ),
        "bbb"
    );
}

#[test]
fn named_rule_has_one_record_and_only_true_misses_report_noop() {
    let chain = program("chain:\n    a => b\n    Then: b => c\n");
    let steps = run_program(&chain, build_word(&chain, "a").unwrap()).unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].rule, "chain");

    let miss = program("miss:\n    u => o\n");
    let steps = run_program(&miss, build_word(&miss, "a").unwrap()).unwrap();
    assert!(steps[0]
        .diags
        .iter()
        .any(|diag| diag.message.contains("noop")));
}

#[test]
fn lexurgy_converter_keeps_supported_then_and_else_blocks() {
    let source = concat!(
        "Symbol a\nSymbol b\nSymbol c\nClass vowel {a, b, c}\n",
        "chain:\n    a => b\n    Then: b => c\n",
        "choice:\n    c => b\n    Else: a => c\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();
    assert!(converted.diagnostics.is_empty());
    assert!(converted.output.contains("Then: b => c"));
    assert!(converted.output.contains("Else: a => c"));
    let program = compile(&converted.output).expect("converted block source should compile");
    let word = build_word(&program, "a").unwrap();
    let steps = run_program(&program, word).unwrap();
    assert_eq!(
        surface_phrase(&program, &steps.last().unwrap().word).unwrap(),
        "b"
    );
}

#[test]
fn converter_defers_block_local_modifiers_that_are_not_in_stage_one() {
    let source = "filtered:\n    a => b\n    Then [vowel]: b => c\n";
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();
    assert_eq!(converted.diagnostics.len(), 1);
    assert_eq!(
        converted.diagnostics[0].kind,
        DeferredKind::UnsupportedSyntax
    );
    assert!(converted.output.contains("deferred"));
}

#[test]
fn first_matching_melody_inserts_keep_domain_order() {
    let source = r#"
Feature voice(+voice, -voice)
Symbol p [-voice]
Symbol b [+voice]
Symbol a
Class vowel {a}
Melody tone {H, L} anchor mora

choose-tone:
    stage: word
    insert H floating near mora / onset&[-voice] _
    Else:
        insert L floating near mora / onset&[+voice] _

dock-tone:
    stage: word
    dock tone&floating strategy nearest
"#;
    let program = compile(source).unwrap();
    let steps = run_program(&program, build_phrase(&program, "ba pa").unwrap()).unwrap();
    let tone = program.tier_named("tone").unwrap();
    let tier = steps.last().unwrap().word.tier(tone).unwrap();
    let low = program.tiers[0].alphabet[1];
    let high = program.tiers[0].alphabet[0];

    assert_eq!(
        tier.seq
            .iter()
            .map(|autoseg| autoseg.val)
            .collect::<Vec<_>>(),
        vec![low, high]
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
fn identical_simultaneous_inserts_preserve_multiplicity() {
    let source = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Class vowel {a}
Melody tone {H} anchor mora

two-sources:
    stage: word
    insert H floating near mora / [vowel] _
    insert H floating near mora / [vowel] _
"#;
    let program = compile(source).unwrap();
    let steps = run_program(&program, build_phrase(&program, "a").unwrap()).unwrap();
    let tone = program.tier_named("tone").unwrap();
    let tier = steps.last().unwrap().word.tier(tone).unwrap();

    assert_eq!(tier.seq.len(), 2);
    assert_eq!(
        tier.seq
            .iter()
            .map(|autoseg| autoseg.origin)
            .collect::<Vec<_>>(),
        vec![Some(0), Some(0)]
    );
}

// --- brace grouping (nested Then:/Else:) ---

#[test]
fn braces_group_a_then_seq_inside_an_else() {
    // FirstMatching[ Sequential[a=>b, b=>c], Sequential[u=>o, o=>a] ] — the
    // engine analogue of Lexurgy's parenthesised TestBlocks case, using `{ }`.
    let rule = "foo:\n    {\n        a => b\n        Then: b => c\n    }\n    Else: {\n        u => o\n        Then: o => a\n    }\n";
    assert_eq!(change_word(rule, "ababa"), "ccccc"); // group 1 matches -> its whole Then-seq
    assert_eq!(change_word(rule, "uou"), "aaa"); // group 1 no match -> Else group 2
    assert_eq!(change_word(rule, "cc"), "cc"); // neither matches -> unchanged
}

#[test]
fn first_block_element_can_be_a_brace_group() {
    // `{ Then-seq } Else: leaf` — first element is itself a group (impossible in
    // a flat/ungrouped block).
    let rule = "foo:\n    {\n        a => b\n        Then: b => c\n    }\n    Else: u => o\n";
    assert_eq!(change_word(rule, "aaa"), "ccc"); // group matches -> Sequential
    assert_eq!(change_word(rule, "uu"), "oo"); // group no match -> Else leaf
}

#[test]
fn unmatched_braces_are_rejected() {
    assert!(compile(&format!("{INVENTORY}\nfoo:\n    {{\n        a => b\n")).is_err());
    assert!(compile(&format!("{INVENTORY}\nfoo:\n    a => b\n    }}\n")).is_err());
}

#[test]
fn set_braces_still_parse_as_sets_not_groups() {
    // `{a, b}` on a statement line is a set, not a block group.
    assert_eq!(change_word("foo:\n    {a, b} => c\n", "abab"), "cccc");
}
