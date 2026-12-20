use super::*;

/// What's said of `answer`, given whole.
fn said(answer: &str) -> Vec<String> {
    let mut reader = Reader::default();
    let mut said = reader.push(answer);
    said.extend(reader.finish());
    said
}

/// Each answer with what's said of it.
fn all_said(cases: &[(&str, &[&str])]) {
    for (answer, wanted) in cases {
        assert_eq!(said(answer), *wanted, "{answer:?}");
    }
}

/// An answer with some of everything.
const ANSWER: &str = "## What I **found**\n\nThe build took 3.5 seconds, down from 12. It's *fine* now! \
Dr. Lee asked: is `cargo test` green? Yes.\n\n- See [the notes. All of them](https://example.com/a(b)) for more\n\
- It's in crates/hatchling-broker/src/voice.rs, e.g. line 4\n1. First\n\n```rust\nlet a = 1. ;\n\n| x |\n```\n\
Then:\n\n| a | b |\n|---|---|\n| 1. x | 2 |\n\n$$\nx = 1. 2\n$$\nAll done \u{1f389}\u{fe0f}";

#[test]
fn an_answer_is_said_a_sentence_at_a_time() {
    assert_eq!(
        said(ANSWER),
        [
            "What I found",
            "The build took 3.5 seconds, down from 12.",
            "It's fine now!",
            "Dr. Lee asked: is cargo test green?",
            "Yes.",
            "See the notes. All of them for more",
            "It's in voice.rs, for example line 4",
            "1. First",
            CODE,
            "Then:",
            TABLE,
            FORMULA,
            "All done",
        ]
    );
}

#[test]
fn however_it_was_cut_the_same_is_said() {
    let whole = said(ANSWER);
    for size in [1, 2, 3, 7, 50] {
        let mut reader = Reader::default();
        let mut pieces = Vec::new();
        let letters: Vec<char> = ANSWER.chars().collect();
        for piece in letters.chunks(size) {
            pieces.extend(reader.push(&piece.iter().collect::<String>()));
        }
        pieces.extend(reader.finish());
        assert_eq!(pieces, whole, "in pieces of {size}");
    }
}

#[test]
fn a_sentence_is_said_as_soon_as_its_over() {
    let mut reader = Reader::default();
    assert_eq!(reader.push("It's ready. "), ["It's ready."]);
    assert!(reader.push("It costs 3.").is_empty());
    assert!(reader.push("5 now").is_empty());
    assert_eq!(reader.push("! So"), ["It costs 3.5 now!"]);
    // Code is told of when the line that opens it is over.
    assert_eq!(reader.push("\n```\n"), ["So", CODE]);
    assert!(reader.push("a. b. c.\n").is_empty());
    assert!(reader.finish().is_empty());
    // The next answer starts afresh. One word is enough.
    assert!(reader.push("No. ").is_empty());
    assert_eq!(reader.push("T"), ["No."]);
    // A line that's a whole sentence doesn't wait for the next.
    assert_eq!(reader.push("he build broke.\n"), ["The build broke."]);
    assert_eq!(reader.push("# Why\n"), ["Why"], "nor does a heading");
}

#[test]
fn what_follows_code_is_never_lost() {
    all_said(&[
        // Marks alone on their line, but not a fence.
        (
            "```npm i``` adds it.\n\nThen go.",
            &["npm i adds it.", "Then go."],
        ),
        ("- ```sh\n  rm a\n  ```\n- Go on.", &[CODE, "Go on."]),
        ("1. ```sh\n   rm a\n   ```\n2. Go on.", &[CODE, "2. Go on."]),
        ("> ```sh\n> rm a\n> ```\n> Go on.", &[CODE, "Go on."]),
        ("> ```sh\n> rm a\n\nGo on.", &[CODE, "Go on."]),
        // A longer fence, and another kind, hold the usual one.
        (
            "````md\n```sh\nrm a\n```\nb\n````\nGo on.",
            &[CODE, "Go on."],
        ),
        ("~~~\n```\nrm a\n~~~\nGo on.", &[CODE, "Go on."]),
        ("```\nrm a\n``` sh\nb\n`````\nGo on.", &[CODE, "Go on."]),
        // Opened at the end of a line of text.
        ("Run: ```sh\nrm a\n```\nGo on.", &["Run:", CODE, "Go on."]),
        (
            "Run: ````\nrm a\n```\nb\n````\nGo on.",
            &["Run:", CODE, "Go on."],
        ),
        (
            "It's ```a``` and ```b```\nand so on",
            &["It's a and b and so on"],
        ),
        ("~~~\na. b\nc. d", &[CODE]),
    ]);
}

#[test]
fn a_table_is_told_by_the_rule_under_its_first_row() {
    all_said(&[
        (
            "| a. b | c |\n| --- | :-: |\n| 1 | 2 |\nGo on.",
            &[TABLE, "Go on."],
        ),
        ("a | b\n--- | ---\n1 | 2\n\nGo | on", &[TABLE, "Go | on"]),
        ("> | a |\n> |---|\n> | 1 |", &[TABLE]),
        ("These:\na | b\n-|-\n1 | 2", &["These:", TABLE]),
        (
            "|x| is its size. It's never less than 0.\nGo on.",
            &["|x| is its size. It's never less than 0.", "Go on."],
        ),
        ("a | b\n\n---\n\nc", &["a | b", "c"]),
        ("a\n---\nb", &["a", "b"]),
    ]);
}

#[test]
fn a_formula_on_its_own_is_told_of() {
    all_said(&[
        ("So:\n$$x = 1. 2$$\nGo on.", &["So:", FORMULA, "Go on."]),
        ("\\[\nx = 1. 2\n\\]\nGo on.", &[FORMULA, "Go on."]),
        ("\\[ x \\]\nGo on.", &[FORMULA, "Go on."]),
    ]);
}

#[test]
fn lines_cut_to_a_width_are_one_sentence() {
    let wide = "This line is as wide as they get, and goes on after";
    assert!(wide.len() >= WIDE);
    all_said(&[
        (
            &format!("{wide}\nMr Lee's name. Yes."),
            &[&format!("{wide} Mr Lee's name."), "Yes."],
        ),
        ("It's cut\nhere.", &["It's cut here."]),
        (
            "See [the\nNotes](https://example.com).",
            &["See the Notes."],
        ),
        ("> It's\n> quoted", &["It's quoted"]),
        // And these aren't.
        ("**Name:** Mia\n**Age:** 9", &["Name: Mia", "Age: 9"]),
        ("It's cut  \nhere", &["It's cut", "here"]),
        ("It's cut\\\nhere", &["It's cut\\", "here"]),
        ("- one\n- two\n\nthree", &["one", "two", "three"]),
        ("> one\ntwo", &["one", "two"]),
        (&format!("# {wide}\nand this"), &[wide, "and this"]),
    ]);
}

#[test]
fn a_long_piece_is_said_in_parts() {
    let long = "word and, ".repeat(100);
    let parts = said(&long);
    assert!(parts.iter().all(|part| part.chars().count() <= LONGEST));
    assert!(parts.iter().all(|part| part.ends_with(',')), "{parts:?}");
    assert_eq!(parts.len(), 4);
    assert_eq!(parts.join(" "), long.trim());
    // A comma near its start is no place to cut.
    let parts = said(&format!("So, {}", "word ".repeat(80)));
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().all(|part| part.len() > 50), "{parts:?}");
    // With nowhere to cut, it's cut where it must be.
    let solid = "\u{e9}".repeat(2 * LONGEST + 5);
    let parts = said(&solid);
    assert_eq!(parts.len(), 3);
    assert_eq!(parts.concat(), solid);
    // Written out, it may be longer than it came.
    let parts = said(&"\u{221a}4 ".repeat(90));
    assert!(parts.iter().all(|part| part.chars().count() <= LONGEST));
    assert_eq!(parts.join(" ").matches("root of 4").count(), 90);
}

#[test]
fn an_address_is_never_cut_and_read() {
    let long = format!("https://example.com/?{}", "q=1&".repeat(60));
    let link = "the link on your screen";
    let before = "word ".repeat(30);
    let words = before.trim();
    assert_eq!(
        said(&format!("{before}{long} after")).join(" "),
        format!("{words} {link} after")
    );
    assert_eq!(
        said(&format!("{before}[my page]({long}) after")).join(" "),
        format!("{words} my page after")
    );
    // Nor is one too long to keep.
    let endless = long.repeat(9);
    assert!(endless.len() > MOST);
    assert_eq!(
        said(&format!("{endless} after")).join(" "),
        format!("{link} after")
    );
}

#[test]
fn short_forms_and_numbers_dont_end_a_sentence() {
    for whole in [
        "Ask Mr. Smith or Prof. Jones.",
        "J. Smith wrote it.",
        "Mostly (approx. 5) of them.",
        "Wait for it... then go.",
        "At 9 a.m. on Monday the U.S. team left.",
        "Acme Inc. said no. 5 is on Dec. 24, etc. (and more).",
        "\"Really?\" she said.",
        "**1. Install** it.",
        "**2. Run it.**",
        "Use `a. b` here.",
        r"So \(a. b\) holds.",
    ] {
        assert_eq!(said(whole).len(), 1, "{:?}", said(whole));
    }
    all_said(&[
        (
            "It shipped in Dec. We left.",
            &["It shipped in December.", "We left."],
        ),
        (
            "We left at 9 a.m. Then rain.",
            &["We left at 9 a.m.", "Then rain."],
        ),
        (
            "He said \"go.\" She went.",
            &["He said \"go.\"", "She went."],
        ),
        ("**Done.** Next.", &["Done.", "Next."]),
        ("It's in main.rs. then go", &["It's in main.rs.", "then go"]),
        // A bracket left open isn't waited for for ever.
        (
            &format!("From [0, 1). {}Go. On.", "So it is. ".repeat(25)),
            &[
                format!("From 0, 1). {}", "So it is. ".repeat(20)).trim(),
                "So it is.",
                "So it is.",
                "So it is.",
                "So it is.",
                "So it is.",
                "Go.",
                "On.",
            ],
        ),
    ]);
}

#[test]
fn marks_at_the_start_of_a_line_arent_said() {
    all_said(&[
        (
            "- [x] a\n* [ ] b\n+ [X] c\n\u{2022} d",
            &["a", "b", "c", "d"],
        ),
        ("> - # a", &["a"]),
        ("3) a\n12. b", &["3. a", "12. b"]),
        ("#5 is a", &["number 5 is a"]),
        ("3.5 is a", &["3.5 is a"]),
        ("[1]: https://example.com\n[^2]: A note.", &["A note."]),
        ("[this]: that", &["this: that"]),
        ("    It's indented.", &["It's indented."]),
        (&format!("{}far in", " ".repeat(2 * MOST)), &["far in"]),
    ]);
}

#[test]
fn nothing_to_say_is_not_said() {
    for nothing in [
        "",
        "\n\n",
        "---\n",
        "***",
        "- \n",
        "\u{1f389}",
        "\u{2014}",
        ".",
    ] {
        assert!(said(nothing).is_empty(), "{nothing:?}");
    }
}

/// Each would take minutes if every letter looked again at all before it.
#[test]
fn a_long_answer_takes_no_longer_by_the_letter() {
    let start = std::time::Instant::now();
    for (first, unit) in [
        ("```\n", "x"),
        ("```\n", " "),
        ("", "["),
        ("", "| a "),
        ("", "`a "),
        ("", "a. "),
        ("", "-"),
        ("", "$a"),
        ("", "<a"),
        ("", "\\("),
        ("$$\n", "x"),
    ] {
        said(&format!("{first}{}", unit.repeat(200_000 / unit.len())));
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
