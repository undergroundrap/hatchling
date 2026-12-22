use super::*;

/// A model's file, with `vocab` after the one that stands for nothing.
fn file(kind: &str, bytes: bool, vocab: &[(&str, f64)]) -> Vec<u8> {
    let vocab: Vec<_> = std::iter::once(&("<unk>", 0.0)).chain(vocab).collect();
    serde_json::to_vec(&serde_json::json!({
        "model": {"type": kind, "unk_id": 0, "byte_fallback": bytes, "vocab": vocab},
    }))
    .unwrap()
}

/// Numbers 1 to 9, then the two bytes of "é".
fn some() -> Pieces {
    let vocab = [
        ("\u{2581}", -3.0),
        ("\u{2581}a", -2.0),
        ("b", -4.0),
        ("c", -4.0),
        ("bc", -5.0),
        ("\u{2581}ab", -3.0),
        ("a", -6.0),
        ("\u{2581}abcd", -1.0),
        ("d", -4.0),
        ("<0xC3>", -9.0),
        ("<0xA9>", -9.0),
    ];
    Pieces::read(&file("Unigram", true, &vocab)).unwrap()
}

#[test]
fn a_word_is_cut_the_likeliest_way() {
    let pieces = some();
    // "▁ab" and "c" come to -7, as "▁a" and "bc" do; the first found is kept.
    assert_eq!(pieces.numbers("abc"), [2, 5]);
    // The whole word at -1 beats every way to cut it.
    assert_eq!(pieces.numbers("abcd"), [8]);
    assert_eq!(pieces.numbers("ab"), [6]);
    // A later word starts as the first does, and a space with nothing after
    // it is a word too.
    assert_eq!(pieces.numbers("ab b"), [6, 1, 3]);
    assert_eq!(pieces.numbers("ab  b "), [6, 1, 1, 3, 1]);
    assert!(pieces.numbers("").is_empty());
}

#[test]
fn what_no_piece_has_goes_as_its_bytes() {
    let pieces = some();
    assert_eq!(pieces.numbers("ab\u{e9}c"), [6, 10, 11, 4]);
    // A byte the file has no name for is the one that stands for nothing.
    assert_eq!(pieces.numbers("b!"), [1, 3, 0]);
    // A whole word of them has its start still.
    assert_eq!(pieces.numbers("!!"), [1, 0, 0]);
}

#[test]
fn numbers_are_text_again() {
    let pieces = some();
    assert_eq!(pieces.text(&[6, 5, 1, 3]), "abbc b");
    assert_eq!(pieces.text(&[99]), "");
    // A character that went as its bytes is itself again, and half of one is
    // nothing: it's never said as the name of a byte.
    assert_eq!(
        pieces.text(&pieces.numbers("ab\u{e9}c \u{e9}")),
        "ab\u{e9}c \u{e9}"
    );
    assert_eq!(pieces.text(&[6, 10, 4, 11]), "abc");
}

#[test]
fn another_kind_of_file_is_refused() {
    let refused = |file: Vec<u8>| Pieces::read(&file).err().unwrap();
    let one = [("a", -1.0)];
    assert!(refused(file("BPE", true, &one)).contains("BPE"));
    assert!(refused(file("Unigram", false, &one)).contains("not known"));
    assert!(refused(b"{}".to_vec()).contains("model"));
}
