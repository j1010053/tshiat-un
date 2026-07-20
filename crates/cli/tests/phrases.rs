use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn cli_runs_phrase_stage_and_preserves_word_spaces() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("tshiatun-stage-{}-{nonce}", std::process::id()));
    let rules = base.with_extension("qy");
    let words = base.with_extension("txt");
    fs::write(
        &rules,
        r#"Feature Type(*cons, vowel)
Symbol a [vowel]
Symbol p [cons]
Symbol b [cons]
Class vowel {a}
sandhi:
    stage: phrase
    p => b / _ ## a
"#,
    )
    .unwrap();
    fs::write(&words, "ap ap\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_tshiatun"))
        .arg(&rules)
        .arg(&words)
        .output()
        .unwrap();
    let _ = fs::remove_file(&rules);
    let _ = fs::remove_file(&words);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "ab ap\n");
}
