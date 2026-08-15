use tshiatun_dsl::{build_word, compile, run_program, surface};

#[test]
fn unidic_subset_transfers_all_lexical_accents() {
    let program = compile(include_str!(
        "../../../examples/japanese_standard_pitch_corpus.qy"
    ))
    .expect("Japanese corpus example should compile");
    let corpus = include_str!("../../../corpus/japanese_standard_pitch/unidic_2_1_2_prefix.tsv");
    let mut total = 0;
    let mut accented = 0;
    let mut unaccented = 0;
    for line in corpus.lines().skip(1) {
        let columns: Vec<_> = line.split('\t').collect();
        assert_eq!(columns.len(), 5, "malformed corpus row: {line}");
        let accent: usize = columns[2].parse().expect("numeric UniDic aType");
        let word = build_word(&program, columns[3]).expect("corpus deep form should build");
        let steps = run_program(&program, word).expect("corpus form should execute");
        let actual = surface(&program, &steps.last().expect("rules exist").word)
            .expect("Spell-out is declared")
            .expect("Spell-out should succeed");
        assert_eq!(actual, columns[4], "{} / {}", columns[0], columns[1]);
        total += 1;
        if accent == 0 {
            unaccented += 1;
        } else {
            accented += 1;
        }
    }
    assert_eq!(total, 512, "fixed imported subset size");
    assert!(accented > 0, "subset must exercise lexical accent transfer");
    assert!(unaccented > 0, "subset must exercise default low filling");
}
