//! Captures: `X%1` / `(…)%1` / `{…}%1` define, `%1` copies or requires an
//! exact copy, `%1<tier>` also compares tiers.

use tshiatun_core::repr::word::Word;
use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions};
use tshiatun_dsl::{build_word, compile, run_program, Program};

const INVENTORY: &str = r#"
Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol i [vowel]
Symbol p [cons]
Symbol t [cons]
Symbol k [cons]
Symbol s [cons]
Symbol r [cons]
Class vowel {a, i}
Class cons {p, t, k, s, r}
Class sib {s}
"#;

fn program(rule: &str) -> Program {
    compile(&format!("{INVENTORY}\n{rule}\n")).expect("rules should compile")
}

fn render(program: &Program, word: &Word) -> String {
    word.skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect()
}

fn run(program: &Program, input: &str) -> String {
    let word = build_word(program, input).expect("word should build");
    let steps = run_program(program, word).expect("derivation should run");
    render(program, &steps.last().expect("one rule ran").word)
}

fn change(rule: &str, input: &str) -> String {
    run(&program(rule), input)
}

fn compile_error(rule: &str) -> String {
    compile(&format!("{INVENTORY}\n{rule}\n"))
        .expect_err("rule should be rejected")
        .to_string()
}

#[test]
fn copies_into_an_inserted_gap() {
    let rule = "gem:\n    * => %1 / @cons%1 _ @vowel";
    assert_eq!(change(rule, "pata"), "ppatta");
    assert_eq!(change(rule, "asa"), "assa");
}

#[test]
fn reference_on_the_matcher_requires_an_identical_segment() {
    let rule = "degem:\n    @cons%1 %1 => %1 *";
    assert_eq!(change(rule, "akka"), "aka");
    assert_eq!(change(rule, "akta"), "akta");
}

#[test]
fn swaps_read_the_frozen_snapshot() {
    let rule = "meta:\n    @cons%1 @vowel%2 => %2 %1";
    assert_eq!(change(rule, "pata"), "apat");
    let three = "swap3:\n    @vowel%1 @cons%2 @vowel%3 => %3 %2 %1";
    assert_eq!(change(three, "apika"), "ipaka");
}

#[test]
fn reduplicates_a_grouped_capture_from_the_environment() {
    let rule = "redup:\n    * => %1 / # _ (@cons @vowel)%1";
    assert_eq!(change(rule, "pata"), "papata");
    assert_eq!(change(rule, "kat"), "kakat");
    assert_eq!(change(rule, "akka"), "akka");
}

#[test]
fn recognizes_a_geminate_in_the_environment() {
    // Lexurgy tutorial: `* => e / _ @consonant$1 $1`.
    let rule = "epenthesis:\n    * => i / _ @cons%1 %1";
    assert_eq!(change(rule, "akka"), "aikka");
    assert_eq!(change(rule, "akta"), "akta");
}

#[test]
fn a_reference_may_precede_its_definition() {
    // The left environment refers to a capture the right environment defines.
    let rule = "split:\n    * => i / %1 _ @cons%1";
    assert_eq!(change(rule, "akka"), "akika");
    assert_eq!(change(rule, "akta"), "akta");
    // Inside one pattern, scanned left to right.
    let degem = "degem:\n    %1 @cons%1 => * %1";
    assert_eq!(change(degem, "akka"), "aka");
}

#[test]
fn a_repeated_group_captures_the_whole_run() {
    let rule = "cluster:\n    * => %1 / # (@cons+)%1 _ @vowel";
    assert_eq!(change(rule, "stra"), "strstra");
    assert_eq!(change(rule, "pa"), "ppa");
}

#[test]
fn an_absent_optional_capture_is_empty() {
    let rule = "opt:\n    * => %1 / # @vowel _ (@sib?)%1 @cons";
    assert_eq!(change(rule, "astra"), "asstra");
    assert_eq!(change(rule, "akka"), "akka");
}

#[test]
fn a_capture_after_alternatives_covers_the_chosen_one() {
    // The capture binds whichever alternative matched.
    let rule = "alt:\n    {p, t}%1 => k / _ @vowel %1";
    assert_eq!(change(rule, "papa"), "kapa");
    assert_eq!(change(rule, "tata"), "kata");
    assert_eq!(change(rule, "pata"), "pata");
}

#[test]
fn rejects_malformed_captures() {
    let cases = [
        ("bare:\n    @cons+%1 => *", "needs parentheses"),
        (
            "twice:\n    @cons%1 @vowel%1 => * *",
            "defined more than once",
        ),
        (
            "undefined:\n    @cons => %2",
            "not defined in every alternative",
        ),
        (
            "partial:\n    {p%1, t} => %1",
            "not defined in every alternative",
        ),
        ("on-output:\n    @cons => @cons%1", "defined on the output"),
        (
            "repeated-ref:\n    @cons%1 %1+ => * *",
            "repeater cannot apply",
        ),
        (
            "conjoined:\n    @cons%1 %1&@cons => * *",
            "cannot be combined",
        ),
        ("tier-copy:\n    @cons%1 => %1<tone>", "copying tiers"),
    ];
    for (rule, expected) in cases {
        let error = compile_error(rule);
        assert!(error.contains(expected), "{rule}: {error}");
    }
}

#[test]
fn a_tier_list_also_compares_linked_values() {
    let rules = |reference: &str| {
        format!(
            r#"
Feature voice(+voice, -voice)
Symbol p [-voice]
Symbol b [+voice]
Symbol a
Symbol i
Class vowel {{a, i}}
Class cons {{p, b}}
Melody tone {{H, L}} anchor mora

tonogenesis:
    insert H floating near mora / onset&[-voice] _
    insert L floating near mora / onset&[+voice] _

dock-tone: dock tone&floating strategy nearest

mark:
    @vowel%1 => i / _ @cons {reference}
"#
        )
    };
    let with_tone = compile(&rules("%1<tone>")).expect("compiles");
    assert_eq!(run(&with_tone, "papa"), "pipa");
    assert_eq!(run(&with_tone, "paba"), "paba");
    let segments_only = compile(&rules("%1")).expect("compiles");
    assert_eq!(run(&segments_only, "paba"), "piba");
}

#[test]
fn old_tier_and_loose_spellings_are_rejected() {
    // `<…>` names layers; `(` after a reference no longer opens a tier list,
    // and `~` is reserved for association.
    for rule in [
        "paren:\n    @cons%1 => i / _ %1(tone)",
        "loose:\n    @cons%1 ~%1 => %1 *",
    ] {
        compile_error(rule);
    }
    // The same rules in the current spelling compile.
    program("plain:\n    @cons%1 %1 => %1 *");
}

#[test]
fn growing_propagation_stops_with_an_error() {
    let program = program("grow propagate:\n    * => %1 / # _ (@cons @vowel)%1");
    let word = build_word(&program, "pa").expect("word should build");
    assert!(run_program(&program, word).is_err());
}

fn convert(source: &str, strict: bool) -> Result<String, String> {
    let options = if strict {
        ConversionOptions::strict()
    } else {
        ConversionOptions::default()
    };
    convert_lsc(source, options)
        .map(|conversion| conversion.output)
        .map_err(|error| error.to_string())
}

#[test]
fn lexurgy_captures_convert_to_percent() {
    let source = "Class cons {p, t, k}\nClass vowel {a}\n\n\
                  degem:\n    @cons$1 $1 => $1 *\n\
                  loose:\n    @cons$1 ~$1 => $1 *\n\
                  redup:\n    * => $1 / $ _ (@cons @vowel)$1\n";
    let qy = convert(source, true).expect("captures convert");
    assert!(qy.contains("@cons%1 %1 => %1 *"), "{qy}");
    // `~$1` ignores floating diacritics; qy `%1` copies segments only.
    assert_eq!(qy.matches("@cons%1 %1 => %1 *").count(), 2, "{qy}");
    assert!(!qy.contains('~'), "{qy}");
    assert!(qy.contains("* => %1 / # _ (@cons @vowel)%1"), "{qy}");
    let program = compile(&qy).expect("converted qy compiles");
    assert_eq!(run(&program, "pat"), "papat");
}

#[test]
fn lexurgy_syllable_captures_and_other_groups_stay_deferred() {
    for rule in [
        "syl:\n    @cons$1 => $.1",
        "nested:\n    ((@cons) @vowel)$1 => *",
        "uncaptured:\n    (@cons @vowel) => *",
    ] {
        let source = format!("Class cons {{p, t}}\nClass vowel {{a}}\n\n{rule}\n");
        assert!(convert(&source, true).is_err(), "{rule}");
    }
}
