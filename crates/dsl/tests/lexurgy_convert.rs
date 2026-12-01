use tshiatun_dsl::lexurgy::{
    convert_lsc, ConversionOptions, DeferredHandling, DeferredKind, DiagnosticSeverity,
};
use tshiatun_dsl::lower::Stage;
use tshiatun_dsl::{build_phrase, build_word, compile, run_program, surface_phrase};

#[test]
fn converts_word_edges_and_matrix_feature_variables_lexically() {
    let source = "assimilation:\n    [nas] => [$Place] / $ _ [cons $Place]\n";
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(
        converted.output,
        "assimilation:\n    [nas] => [αPlace] / # _ [cons αPlace]\n"
    );
    assert!(converted.diagnostics.is_empty());
}

#[test]
fn converts_between_word_environment_to_double_hash() {
    let source = "sandhi:\n    n => m / _ $$ p\n";
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(
        converted.output,
        "sandhi:\n    stage: phrase\n    n => m / _ ## p\n"
    );
    assert!(converted.diagnostics.is_empty());
    assert_eq!(
        compile(&converted.output).unwrap().rules[0].stage,
        Stage::Phrase
    );
}

#[test]
fn converted_between_word_environment_runs_end_to_end() {
    let source = concat!(
        "Symbol a\n",
        "Symbol n\n",
        "Symbol m\n",
        "Symbol p\n",
        "Class vowel {a}\n",
        "sandhi:\n",
        "    n => m / _ $$ p\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();
    let program = compile(&converted.output).unwrap();
    let phrase = build_phrase(&program, "an pa").unwrap();
    let steps = run_program(&program, phrase).unwrap();

    assert_eq!(
        surface_phrase(&program, &steps.last().unwrap().word).unwrap(),
        "am pa"
    );
}

#[test]
fn injects_phrase_stage_only_once_for_a_multi_expression_rule() {
    let source = concat!(
        "Symbol a\n",
        "Symbol n\n",
        "Symbol m\n",
        "Symbol p\n",
        "Symbol b\n",
        "Class vowel {a}\n",
        "sandhi:\n",
        "    n p => b p\n",
        "    n => m / _ $$ p\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(converted.output.matches("stage: phrase").count(), 1);
    assert!(converted
        .output
        .contains("sandhi:\n    stage: phrase\n    n p => b p\n    n => m / _ ## p\n"));

    let program = compile(&converted.output).unwrap();
    assert_eq!(program.rules.len(), 1);
    let phrase = build_phrase(&program, "an pa").unwrap();
    let steps = run_program(&program, phrase).unwrap();
    assert_eq!(
        surface_phrase(&program, &steps.last().unwrap().word).unwrap(),
        "am pa",
        "the ordinary expression must not cross the word seam"
    );
}

#[test]
fn defers_repeated_between_word_environment_until_zero_width_repeat_is_supported() {
    let source = "optional-sandhi:\n    n => m / _ $$? p\n";
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(converted.diagnostics.len(), 1);
    assert_eq!(
        converted.diagnostics[0].kind,
        DeferredKind::UnsupportedSyntax
    );
    assert!(!converted.output.contains("stage: phrase"));
    assert!(!converted.output.contains("##?"));
    assert!(converted
        .output
        .contains("lexurgy-deferred unsupported syntax"));
}

#[test]
fn converts_line_comments_without_touching_comment_contents() {
    let source = "a => b / $ _ $ # $Place and */ stay comment text\nc => x # second\n";
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(
        converted.output,
        "a => b / # _ # /* $Place and * / stay comment text */\nc => x /* second */\n"
    );
}

#[test]
fn defers_capture_multiword_escape_and_then_else_as_whole_rule_blocks() {
    let source = concat!(
        "capture-rule:\n",
        "    a => $.1\n",
        "    Then:\n",
        "        b => c\n",
        "plain:\n",
        "    a => b\n",
        "escaped-rule:\n",
        "    \\# => x\n",
        "multiword-rule:\n",
        "    a $$ b => c\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(converted.diagnostics.len(), 3);
    assert!(converted
        .diagnostics
        .iter()
        .all(|diagnostic| diagnostic.kind == DeferredKind::UnsupportedSyntax));
    assert!(converted.output.contains("plain:\n    a => b\n"));
    assert!(!converted.output.contains("\n    Then:\n"));
    assert!(!converted.output.contains("    a => $.1\n"));
    assert!(!converted.output.contains("    a $$ b => c\n"));
}

#[test]
fn supported_conversion_is_valid_qy() {
    let source = concat!(
        "Feature Type(*cons, vowel)\n",
        "Feature Place(lab, apic)\n",
        "Symbol p [lab]\n",
        "Symbol t [apic]\n",
        "Symbol a [vowel]\n",
        "assimilation:\n",
        "    [cons] => [$Place] / _ [cons $Place]\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert!(converted.diagnostics.is_empty());
    let program = compile(&converted.output).expect("supported conversion must compile as qy");
    let word = build_word(&program, "pta").expect("converted inventory should parse the input");
    let steps = run_program(&program, word).expect("converted rule should execute");

    assert_eq!(
        surface_phrase(&program, &steps.last().expect("one rule").word).unwrap(),
        "tta"
    );
}

#[test]
fn defers_all_unsupported_top_level_modifiers_case_insensitively() {
    let source = concat!(
        "Symbol a\n",
        "Class vowel {a}\n",
        "sweep-one LTR:\n",
        "    a => a\n",
        "sweep-two Rtl:\n",
        "    a => a\n",
        "saved Defer:\n",
        "    a => a\n",
        "persistent Cleanup:\n",
        "    a => a\n",
        "element-filter @vowel:\n",
        "    a => a\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert_eq!(converted.diagnostics.len(), 5);
    assert!(converted
        .diagnostics
        .iter()
        .all(|diagnostic| diagnostic.kind == DeferredKind::UnsupportedSyntax));
    for header in [
        "sweep-one LTR:",
        "sweep-two Rtl:",
        "saved Defer:",
        "persistent Cleanup:",
        "element-filter @vowel:",
    ] {
        assert!(!converted.output.lines().any(|line| line == header));
    }
    compile(&converted.output).unwrap_or_else(|error| {
        panic!(
            "deferred modifiers must leave valid qy output: {error}\n{}",
            converted.output
        )
    });
}

#[test]
fn expands_simple_segmental_diacritics_but_defers_stress_diacritics() {
    let source = concat!(
        "Feature Type(*cons, vowel)\n",
        "Feature Manner(stop, sonor)\n",
        "Feature Breath(*unvcd, vcd, aspir)\n",
        "Feature Stress(*unstr, str)\n",
        "Diacritic ʰ [aspir]\n",
        "Diacritic ˈ (before) [str]\n",
        "Symbol p [stop]\n",
        "Symbol a [vowel]\n",
        "aspirate:\n",
        "    p => [aspir]\n",
        "mark-stress:\n",
        "    a => ˈa\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert!(converted.output.contains("Symbol pʰ [stop aspir]"));
    assert!(!converted.output.contains("Symbol ˈp"));

    // The stress diacritic defers, and so does the rule that spells its mark:
    // `ˈa` would otherwise convert to an opaque symbol carrying no stress at
    // all. The ordinary `Feature Stress` declaration is *not* affected — qy
    // models it as a plain segment feature, exactly as Lexurgy does here.
    let kinds: Vec<_> = converted
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.kind)
        .collect();
    assert_eq!(kinds, vec![DeferredKind::Stress, DeferredKind::Stress]);
    assert!(converted.output.contains("Feature Stress(*unstr, str)"));
    assert!(!converted.output.contains("    a => ˈa\n"));

    let program = compile(&converted.output).expect("expanded diacritic output should compile");
    let word = build_word(&program, "pa").unwrap();
    let steps = run_program(&program, word).unwrap();
    let result: String = steps
        .last()
        .unwrap()
        .word
        .skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect();
    assert_eq!(result, "pʰa");
}

#[test]
fn passes_through_deromanizer_and_romanizer_blocks() {
    let source = concat!(
        "Deromanizer:\n",
        "    c => x\n",
        "    ' => ʔ # input spelling\n",
        "\n",
        "ordinary-rule:\n",
        "    x => h / $ _ $\n",
        "Diacritic ʼ [eject]\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert!(
        converted.output.contains("Deromanizer:\n"),
        "Deromanizer header should pass through: {:?}",
        converted.output
    );
    assert!(
        converted.output.contains("    c => x\n"),
        "Deromanizer body should pass through"
    );
    assert!(converted
        .output
        .contains("ordinary-rule:\n    x => h / # _ #\n"));
    assert!(converted
        .output
        .contains("/* lexurgy-deferred diacritic at 7:1 | Diacritic ʼ [eject] */"));

    assert_eq!(converted.diagnostics.len(), 1);
    assert_eq!(converted.diagnostics[0].kind, DeferredKind::Diacritic);
    assert_eq!(converted.warnings().count(), 1);
}

#[test]
fn defers_syllables_but_keeps_ordinary_stress_features_live() {
    let source = concat!(
        "Syllables:\n",
        "    [cons]* [vowel] [cons]*\n",
        "Feature Stress(*unstr, str)\n",
        "Symbol a [vowel unstr]\n",
        "first-syllable-stress [vowel]:\n",
        "    [] => [str] / $ _ [unstr]+ $\n",
        "plain:\n",
        "    p => b\n",
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();
    let kinds: Vec<_> = converted
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.kind)
        .collect();

    // A feature named "stress" is still just a feature. Nothing here is
    // suprasegmental, so only the syllabifier defers.
    assert_eq!(kinds, vec![DeferredKind::Syllables]);
    assert!(converted.output.contains("plain:\n    p => b\n"));
    assert!(converted.output.contains("Feature Stress(*unstr, str)"));
    assert!(converted.output.contains("Symbol a [vowel unstr]"));
    assert!(converted
        .output
        .contains("    [] => [str] / # _ [unstr]+ #"));
}

#[test]
fn strict_options_report_original_utf8_byte_span_line_and_column() {
    let source =
        "Symbol ü [vowel]\n  Diacritic ˈ (before) [str]\nRomanizer-mid:\n  ü => u\n";
    let error = convert_lsc(source, ConversionOptions::strict()).unwrap_err();

    assert_eq!(error.diagnostics.len(), 2);
    let stress = &error.diagnostics[0];
    assert_eq!(stress.severity, DiagnosticSeverity::Error);
    assert_eq!(stress.kind, DeferredKind::Stress);
    assert_eq!(stress.span.start.line, 2);
    assert_eq!(stress.span.start.column, 3);
    assert_eq!(stress.span.start.offset, source.find("Diacritic").unwrap());
    assert_eq!(
        &source[stress.span.start.offset..stress.span.end.offset],
        "Diacritic ˈ (before) [str]"
    );

    let romanizer = &error.diagnostics[1];
    assert_eq!(romanizer.kind, DeferredKind::Romanization);
    assert_eq!(romanizer.span.start.line, 3);
    assert_eq!(romanizer.span.end.line, 4);
}

#[test]
fn individual_deferred_policies_can_be_mixed() {
    let source = "Diacritic ʼ [eject]\nSyllables:\n  [vowel]\n";
    let options = ConversionOptions {
        diacritics: DeferredHandling::Reject,
        ..ConversionOptions::default()
    };
    let error = convert_lsc(source, options).unwrap_err();

    assert_eq!(error.diagnostics.len(), 1);
    assert_eq!(error.diagnostics[0].kind, DeferredKind::Diacritic);
}

#[test]
fn converts_muipidan_segmental_pipeline_end_to_end() {
    let source_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/lexurgy/cli/test/muipidan.lsc");
    let Ok(source) = std::fs::read_to_string(&source_path) else {
        eprintln!("Lexurgy corpus submodule is not checked out; skipping Muipidan acceptance test");
        return;
    };

    let converted = convert_lsc(&source, ConversionOptions::default()).unwrap();
    assert!(converted.diagnostics.iter().all(|diagnostic| matches!(
        diagnostic.kind,
        DeferredKind::Romanization | DeferredKind::Stress
    )));

    let program = compile(&converted.output).expect("converted Muipidan rules should compile");
    let word = build_word(&program, "xukxaku").unwrap();
    let steps = run_program(&program, word).unwrap();
    let result: String = steps
        .last()
        .unwrap()
        .word
        .skeleton
        .iter()
        .filter_map(|segment| program.env.syms.resolve(segment.sym))
        .collect();

    assert_eq!(result, "hukʰɨgo");
}
