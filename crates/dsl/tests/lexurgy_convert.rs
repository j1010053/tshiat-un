use tshiatun_dsl::lexurgy::{
    convert_lsc, ConversionOptions, DeferredHandling, DeferredKind, DiagnosticSeverity,
};
use tshiatun_dsl::{build_word, compile, run_program};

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
        "    a => $1\n",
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
    assert!(!converted.output.contains("    a => $1\n"));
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
    compile(&converted.output).expect("supported conversion must compile as qy");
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
    );
    let converted = convert_lsc(source, ConversionOptions::default()).unwrap();

    assert!(converted.output.contains("Symbol pʰ [stop aspir]"));
    assert!(!converted.output.contains("Symbol ˈp"));
    assert_eq!(converted.diagnostics.len(), 2);
    assert!(converted
        .diagnostics
        .iter()
        .all(|diagnostic| diagnostic.kind == DeferredKind::Stress));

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
fn comments_out_full_deferred_blocks_and_keeps_following_rules_live() {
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

    assert!(converted
        .output
        .contains("/* lexurgy-deferred romanization at 1:1 | Deromanizer: */\n"));
    assert!(converted
        .output
        .contains("/* lexurgy-deferred |     c => x */\n"));
    assert!(converted
        .output
        .contains("ordinary-rule:\n    x => h / # _ #\n"));
    assert!(converted
        .output
        .contains("/* lexurgy-deferred diacritic at 7:1 | Diacritic ʼ [eject] */"));

    assert_eq!(converted.diagnostics.len(), 2);
    assert_eq!(converted.diagnostics[0].kind, DeferredKind::Romanization);
    assert_eq!(
        converted.diagnostics[0].severity,
        DiagnosticSeverity::Warning
    );
    assert_eq!(converted.diagnostics[0].span.start.line, 1);
    assert_eq!(converted.diagnostics[0].span.start.column, 1);
    assert_eq!(converted.diagnostics[0].span.end.line, 3);
    assert_eq!(converted.diagnostics[1].kind, DeferredKind::Diacritic);
    assert_eq!(converted.warnings().count(), 2);
}

#[test]
fn defers_syllables_and_stress_declarations_and_rules_explicitly() {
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

    assert_eq!(
        kinds,
        vec![
            DeferredKind::Syllables,
            DeferredKind::Stress,
            DeferredKind::Stress,
            DeferredKind::Stress,
        ]
    );
    assert!(converted.output.contains("plain:\n    p => b\n"));
    assert!(!converted.output.contains("    [] => [str] / #"));
}

#[test]
fn strict_options_report_original_utf8_byte_span_line_and_column() {
    let source = "Symbol ü [vowel]\n  Feature Stress(*unstr, str)\nRomanizer:\n  ü => u\n";
    let error = convert_lsc(source, ConversionOptions::strict()).unwrap_err();

    assert_eq!(error.diagnostics.len(), 2);
    let stress = &error.diagnostics[0];
    assert_eq!(stress.severity, DiagnosticSeverity::Error);
    assert_eq!(stress.kind, DeferredKind::Stress);
    assert_eq!(stress.span.start.line, 2);
    assert_eq!(stress.span.start.column, 3);
    assert_eq!(
        stress.span.start.offset,
        source.find("Feature Stress").unwrap()
    );
    assert_eq!(
        &source[stress.span.start.offset..stress.span.end.offset],
        "Feature Stress(*unstr, str)"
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
