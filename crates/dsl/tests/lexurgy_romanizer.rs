//! Romanizer/Deromanizer: input spelling ↔ IPA, bracketing regular rules.

use tshiatun_dsl::{build_word, compile, run_program, Program};
use tshiatun_core::repr::word::Word;

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Feature Breath(*unvcd, vcd)
Symbol a [vowel]
Symbol e [vowel]
Symbol i [vowel]
Symbol p [cons]
Symbol b [cons vcd]
Symbol t [cons]
Symbol k [cons]
Symbol s [cons]
Symbol r [cons]
Symbol x [cons]
Class vowel {a, e, i}
Class cons {p, b, t, k, s, r, x}
"#;

fn program(source: &str) -> Program {
    compile(&format!("{INVENTORY}\n{source}\n")).expect("program should compile")
}

fn render(program: &Program, word: &Word) -> String {
    word.skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect()
}

fn derive(source: &str, input: &str) -> String {
    let p = program(source);
    let word = build_word(&p, input).expect("word should build");
    let steps = run_program(&p, word).expect("derivation should run");
    let last = steps.last().map(|step| &step.word).expect("rules ran");
    render(&p, last)
}

#[test]
fn deromanizer_runs_before_regular_rules() {
    let source = "\
Deromanizer:
    x => k
voicing:
    k => b / a _ a";
    assert_eq!(derive(source, "axa"), "aba");
}

#[test]
fn romanizer_runs_after_regular_rules() {
    let source = "\
voicing:
    k => b / a _ a
Romanizer:
    b => x";
    assert_eq!(derive(source, "aka"), "axa");
}

#[test]
fn deromanizer_and_romanizer_bracket_regular_rules() {
    let source = "\
Deromanizer:
    x => k
voicing:
    k => b / a _ a
Romanizer:
    b => p";
    assert_eq!(derive(source, "axa"), "apa");
}

#[test]
fn deromanizer_body_applies_simultaneously() {
    let source = "\
Deromanizer:
    x => k
    k => t
keep:
    a => a";
    // If x=>k and k=>t were sequential, "axa" would become "ata".
    // But they apply simultaneously: x→k and k→t are independent.
    assert_eq!(derive(source, "axa"), "aka");
    assert_eq!(derive(source, "aka"), "ata");
}

#[test]
fn romanizer_body_applies_simultaneously() {
    let source = "\
keep:
    a => a
Romanizer:
    k => x
    x => s";
    assert_eq!(derive(source, "aka"), "axa");
    assert_eq!(derive(source, "axa"), "asa");
}

/// One block holds as many spelling correspondences as the language needs;
/// what a file may not have is a *second* block (see
/// `a_second_romanizer_or_deromanizer_block_is_rejected`).
#[test]
fn one_deromanizer_block_carries_many_correspondences() {
    let source = "\
Deromanizer:
    x => k
    s => t
keep:
    a => a";
    let p = program(source);
    let word = build_word(&p, "axa").unwrap();
    let steps = run_program(&p, word).unwrap();
    let last = &steps.last().unwrap().word;
    assert_eq!(render(&p, last), "aka");

    let word2 = build_word(&p, "asa").unwrap();
    let steps2 = run_program(&p, word2).unwrap();
    assert_eq!(render(&p, &steps2.last().unwrap().word), "ata");
}

#[test]
fn step_records_include_deromanizer_and_romanizer_names() {
    let source = "\
Deromanizer:
    x => k
voicing:
    k => b / a _ a
Romanizer:
    b => p";
    let p = program(source);
    let word = build_word(&p, "axa").unwrap();
    let steps = run_program(&p, word).unwrap();
    let names: Vec<&str> = steps.iter().map(|s| s.rule.as_str()).collect();
    assert_eq!(names, vec!["Deromanizer", "voicing", "Romanizer"]);
}

#[test]
fn a_lexurgy_source_with_romanizer_converts_and_runs() {
    use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions};

    let source = format!(
        "{INVENTORY}\n\
         Deromanizer:\n    x => k\n\
         voicing:\n    k => b / a _ a\n\
         Romanizer:\n    b => p\n"
    );
    let converted = convert_lsc(&source, ConversionOptions::strict()).expect("strict conversion");
    assert!(converted.output.contains("Deromanizer:\n"));
    assert!(converted.output.contains("Romanizer:\n"));

    let p = compile(&converted.output).expect("converted source should compile");
    let word = build_word(&p, "axa").unwrap();
    let steps = run_program(&p, word).unwrap();
    assert_eq!(render(&p, &steps.last().unwrap().word), "apa");
}

#[test]
fn intermediate_romanizer_is_still_deferred() {
    use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions};

    let source = format!(
        "{INVENTORY}\nRomanizer-mid:\n    k => x\n"
    );
    let converted = convert_lsc(&source, ConversionOptions::default()).unwrap();
    assert!(
        converted.output.contains("lexurgy-deferred"),
        "Romanizer-mid should be deferred: {:?}",
        converted.output
    );
    assert_eq!(converted.diagnostics.len(), 1);
}

#[test]
fn one_to_many_expansion_in_romanizer() {
    let source = "\
keep:
    a => a
Romanizer:
    k => ts";
    assert_eq!(derive(source, "aka"), "atsa");
}

#[test]
fn one_to_many_in_deromanizer() {
    let source = "\
Deromanizer:
    x => ts
keep:
    a => a";
    assert_eq!(derive(source, "axa"), "atsa");
}

#[test]
fn many_to_one_contraction_still_works() {
    let source = "\
Deromanizer:
    ts => k
keep:
    a => a";
    assert_eq!(derive(source, "atsa"), "aka");
}

#[test]
fn one_to_many_with_regular_rule() {
    let source = "\
expand:
    k => ts";
    assert_eq!(derive(source, "aka"), "atsa");
}

/// Each block's pipeline position is fixed, so a block written out of order
/// would run somewhere other than where it reads. Rejecting is the only honest
/// answer — silently re-filing it would change the derivation. Lexurgy ranks
/// the same kinds and refuses the same regressions (`sc/Parser.kt` validateOrder).
#[test]
fn a_block_that_would_move_backwards_is_rejected() {
    for (source, expected) in [
        // A change rule after the final romanizer would otherwise be swept into
        // the romanizer phase and run *after* it, inverting the two.
        (
            "Romanizer:\n    b => k\nlater:\n    k => t",
            "change rules must come before the final romanizer",
        ),
        // A deromanizer after the change rules would be hoisted to run first.
        (
            "first:\n    x => k\nDeromanizer:\n    s => t",
            "the deromanizer must come before change rules",
        ),
        // Declarations are only in scope if they precede every rule section.
        (
            "Deromanizer:\n    x => k\nSymbol zz [cons]",
            "declarations must come before the deromanizer",
        ),
        (
            "Romanizer:\n    b => k\nSymbol zz [cons]",
            "declarations must come before the final romanizer",
        ),
        (
            "first:\n    x => k\nSymbol zz [cons]",
            "declarations must come before change rules",
        ),
    ] {
        let error = compile(&format!("{INVENTORY}\n{source}\n"))
            .expect_err("an out-of-order block should be rejected");
        assert!(
            error.to_string().contains(expected),
            "expected {expected:?} for {source:?}, got: {error}"
        );
    }
}

/// Each names a single fixed pipeline position, so a second block is not a
/// second stage — it is a second claim on one slot, with nothing in the source
/// to say which wins. Lexurgy rejects the same shape (`singleOrNullOrThrow`).
#[test]
fn a_second_romanizer_or_deromanizer_block_is_rejected() {
    for (source, block) in [
        ("Deromanizer:\n    x => k\nDeromanizer:\n    s => t", "Deromanizer"),
        ("Romanizer:\n    b => k\nRomanizer:\n    k => t", "Romanizer"),
        // Still caught with change rules sitting between the two.
        (
            "Deromanizer:\n    x => k\nmid:\n    k => t\nDeromanizer:\n    s => b",
            "Deromanizer",
        ),
    ] {
        let error = compile(&format!("{INVENTORY}\n{source}\n"))
            .expect_err("a duplicate block should be rejected");
        let message = error.to_string();
        assert!(
            message.contains(&format!("duplicate `{block}:` block")),
            "expected a duplicate-{block} error for {source:?}, got: {error}"
        );
    }
}

/// The orders that do read the way they run stay legal.
#[test]
fn the_canonical_block_order_is_accepted() {
    let program = program(
        "Deromanizer:\n    x => k\nfirst:\n    k => t / a _\nsecond:\n    t => s\nRomanizer:\n    s => b",
    );
    assert_eq!(program.deromanizer.len(), 1);
    assert_eq!(program.rules.len(), 2);
    assert_eq!(program.romanizer.len(), 1);
}

#[test]
fn named_rule_after_deromanizer_goes_to_main_section() {
    let source = "\
Deromanizer:
    x => k
first:
    k => t / # _
second:
    t => s";
    let p = program(source);
    assert_eq!(p.deromanizer.len(), 1);
    assert_eq!(p.rules.len(), 2);
    assert_eq!(p.romanizer.len(), 0);
}
