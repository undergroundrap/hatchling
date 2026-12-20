use super::*;

/// What's said of `answer`, given whole.
fn said(answer: &str) -> Vec<String> {
    let mut reader = Reader::default();
    let mut said = reader.push(answer);
    said.extend(reader.finish());
    said
}

/// An answer with some of everything.
const ANSWER: &str = "## What I **found**\n\nThe build took 3.5 seconds, down from 12. It's *fine* now! \
Dr. Lee asked: is `cargo test` green? Yes.\n\n- See [the notes. All of them](https://example.com/a(b) for more\n\
- It's in crates/hatchling-broker/src/voice.rs, e.g. line 4\n1. First\n\n```rust\nlet a = 1. ;\n\n| x |\n```\n\
Then:\n\n| a | b |\n|---|---|\n| 1. x | 2 |\n\nAll done \u{1f389}\u{fe0f}";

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
    assert!(
        reader
            .push("It's ready. ")
            .contains(&String::from("It's ready."))
    );
    assert!(reader.push("It costs 3.").is_empty());
    assert!(reader.push("5 now").is_empty());
    assert_eq!(reader.push("! So").len(), 1);
    // Code is told of when it's over, or the line that opens it is.
    assert_eq!(reader.push("\n```\n"), ["So", CODE]);
    assert!(reader.push("a. b. c.\n").is_empty());
    assert!(reader.finish().is_empty());
    assert_eq!(
        reader.push("New. "),
        ["New."],
        "the next answer starts afresh"
    );
}

#[test]
fn a_long_piece_is_said_in_parts() {
    let long = "word and, ".repeat(100);
    let parts = said(&long);
    assert!(parts.len() > 3, "{}", parts.len());
    assert!(parts.iter().all(|part| part.chars().count() <= LONGEST));
    assert_eq!(parts.join(" "), long.trim());
    // And with nowhere to cut.
    let solid = "\u{e9}".repeat(2 * LONGEST + 5);
    assert_eq!(said(&solid).concat(), solid);
}

#[test]
fn short_forms_and_numbers_dont_end_a_sentence() {
    for whole in [
        "Ask Mr. Smith or Prof. Jones.",
        "J. Smith wrote it.",
        "Mostly (approx. 5) of them.",
        "Wait for it... then go.",
    ] {
        let parts = said(whole);
        let wanted = if whole.contains("...") { 2 } else { 1 };
        assert_eq!(parts.len(), wanted, "{parts:?}");
    }
    assert_eq!(
        said("He said \"go.\" She went."),
        ["He said \"go.\"", "She went."]
    );
    assert_eq!(said("**Done.** Next."), ["Done.", "Next."]);
}

#[test]
fn what_the_voice_misreads_is_written_out() {
    for (written, wanted) in [
        ("It's on Dec 23.", "It's on December 23."),
        ("It's on Dec. 23, at noon", "It's on December 23, at noon"),
        ("the 5 Jan meeting", "the 5 January meeting"),
        ("Jan met Mar", "Jan met Mar"),
        ("due in Nov.", "due in November."),
        ("May 5 is fine", "May 5 is fine"),
        (
            "from 2026-12-23 at 14:05",
            "from December 23, 2026 at 2:05 PM",
        ),
        (
            "not 2026-13-23 or 2026-12-40",
            "not 2026-13-23 or 2026-12-40",
        ),
        ("00:15, 09:30 and 23:59", "12:15 AM, 9:30 AM and 11:59 PM"),
        ("9:30 or 10:30 or 12:00", "9:30 or 10:30 or 12:00"),
        ("at 09:30 AM or 02:15 p.m.", "at 09:30 AM or 02:15 p.m."),
        ("24:00 and 1:234", "24:00 and 1:234"),
        (
            "new, e.g. a flag (i.e. one)",
            "new, for example a flag (that is one)",
        ),
        ("1/2 or 3/4", "one half or 3/4"),
        ("about ~5 of ~them", "about about 5 of ~them"),
        ("3 * 4 -> 12", "3 times 4 to 12"),
    ] {
        assert_eq!(said(written), [wanted]);
    }
}

#[test]
fn a_path_is_said_by_its_last_name() {
    for (written, wanted) in [
        ("in src/main.rs.", "in main.rs."),
        ("in /etc/hosts", "in hosts"),
        ("in ~/notes", "in notes"),
        (r"in C:\Users\me\a.txt", "in a.txt"),
        ("a .env in app/.env", "a .env in .env"),
        ("and/or 5 km/h", "and/or 5 km/h"),
        ("on 12/23/2026", "on 12/23/2026"),
        ("report_final.pdf", "report_final.pdf"),
        ("https://example.com/x?y=1", LINK),
        ("<https://example.com>.", "the link on your screen."),
    ] {
        assert_eq!(said(written), [wanted]);
    }
}

#[test]
fn links_and_pictures_are_said_by_their_words() {
    assert_eq!(said("See [this](a) and [that](b)."), ["See this and that."]);
    assert_eq!(said("![A cat](cat.png) sat"), ["A cat sat"]);
    assert_eq!(said("[1] says [so"), ["1 says so"]);
}

#[test]
fn nothing_to_say_is_not_said() {
    for nothing in ["", "\n\n", "---\n", "***", "- \n", "\u{1f389}", "\u{2014}"] {
        assert!(said(nothing).is_empty(), "{nothing:?}");
    }
}

#[test]
fn code_left_open_is_told_of_once() {
    assert_eq!(said("~~~\na. b\nc. d"), [CODE]);
    assert_eq!(said("| a |\n| b |"), [TABLE]);
    assert_eq!(said("| a |\nand\n| b |"), [TABLE, "and", TABLE]);
}
