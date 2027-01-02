//! What a run answers, held to what everything that carries an answer
//! takes (#1599).
//!
//! An answer over the bound isn't lost: its beginning is given, and a line
//! of Hatchling's own says that it was cut and how long it was. The agent
//! cuts it, as it knows all of it. The broker cuts one that comes too long
//! all the same.
//!
//! An answer is checked for secrets after it's cut, so the cut never falls
//! inside an unbroken run of ASCII characters, as keys and tokens are: part
//! of one would pass for none.

use std::borrow::Cow;
use std::ops::Range;

use crate::conversation::in_json;

/// The most bytes of an answer.
///
/// It's the least of what carries one. A result that's kept for review takes
/// this much, and the memory loop at most this much, less with a small
/// window. A chat's history at the smallest window leaves less too, when the
/// owner's message is long.
pub const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// The room for the end of a code block that a cut answer closes, in bytes:
/// its marks, and the start of their line, two bytes as JSON writes it.
const FENCE: usize = 16;

/// The most bytes left out of a piece of a text for it to end, or start, with
/// a whole line. A paragraph can be one long line, and the shortest piece
/// cut like this is 2 KiB: no more than half of it goes for that.
const MOST_OF_A_LINE: usize = 1024;

/// `answer`, as it's given: whole up to [`MAX_ANSWER_BYTES`], else its
/// beginning and how long it was.
#[must_use]
pub fn given(answer: &str) -> Cow<'_, str> {
    fitted(answer, MAX_ANSWER_BYTES, char::len_utf8)
}

/// `answer`, as [`given`], in at most `most` bytes as JSON writes it.
#[must_use]
pub fn given_in_json(answer: &str, most: usize) -> Cow<'_, str> {
    fitted(answer, most, in_json)
}

/// The beginning of an answer that came longer than [`MAX_ANSWER_BYTES`],
/// of which only `read` was read.
#[must_use]
pub fn longer_than_read(read: &str) -> String {
    let over = format!("longer than {} KB", MAX_ANSWER_BYTES / 1024);
    beginning(read, &over, MAX_ANSWER_BYTES, char::len_utf8)
}

/// `answer` in `most` bytes, each letter as long as `size` says.
fn fitted(answer: &str, most: usize, size: fn(char) -> usize) -> Cow<'_, str> {
    let answer = answer.trim();
    if up_to(answer, most, size) == answer {
        return Cow::Borrowed(answer);
    }
    let long = format!("{} KB long", answer.len().div_ceil(1024));
    Cow::Owned(beginning(answer, &long, most, size))
}

/// The beginning of `answer`, with a code block it was cut in closed, and the
/// line that says it was cut and that it was `long`: `most` bytes at most.
/// That line alone, where the first word is cut already.
fn beginning(answer: &str, long: &str, most: usize, size: fn(char) -> usize) -> String {
    let cut = format!("[Cut here by Hatchling: this answer was {long}, too long to show whole.");
    let line = format!("\n\n{cut} Only its beginning is above.]");
    let said = line.chars().map(size).fold(0, usize::saturating_add);
    let room = most.saturating_sub(said).saturating_sub(FENCE);
    let end = up_to(answer, room, size).len();
    let end = whole_lines(answer.as_bytes(), 0..end).len();
    let kept = answer.get(..end).unwrap_or_default().trim_end();
    if kept.is_empty() {
        return format!("{cut}]");
    }
    let fence = open_fence(kept);
    let close = if fence.is_empty() { "" } else { "\n" };
    format!("{kept}{close}{fence}{line}")
}

/// The `piece` of `text`, without the line it starts or ends in a part of.
///
/// Where that would leave out more than [`MOST_OF_A_LINE`], or the piece is of
/// one line, only the ASCII characters next to the cut go, back to a space or
/// to a character that isn't ASCII. So of a word like “Schlüssel” a part may
/// stay. What's left of UTF-8 text is that too.
#[must_use]
pub fn whole_lines(text: &[u8], piece: Range<usize>) -> &[u8] {
    let before = piece.start.checked_sub(1).and_then(|at| text.get(at));
    let after = text.get(piece.end);
    let kept = text.get(piece).unwrap_or_default();
    let first = part_of_line(before, kept.iter());
    let kept = kept.get(first..).unwrap_or_default();
    let last = part_of_line(after, kept.iter().rev());
    kept.get(..kept.len() - last).unwrap_or_default()
}

/// How many bytes of `kept`, read from a cut on, are left out at it. `beside`
/// is what's on its other side: where there's nothing, it's no cut.
fn part_of_line<'a>(beside: Option<&u8>, mut kept: impl Iterator<Item = &'a u8> + Clone) -> usize {
    let in_a_run = |byte: &u8| byte.is_ascii() && !char::from(*byte).is_whitespace();
    let Some(beside) = beside.filter(|byte| **byte != b'\n') else {
        return 0;
    };
    let run = kept.clone().take_while(|byte| in_a_run(byte)).count();
    let run = if beside.is_ascii() && !in_a_run(beside) {
        0
    } else {
        run
    };
    let line = kept.position(|byte| *byte == b'\n');
    line.filter(|line| *line <= MOST_OF_A_LINE).unwrap_or(run)
}

/// The beginning of `text` that takes at most `room` bytes, each letter as
/// long as `size` says.
pub(crate) fn up_to(text: &str, room: usize, size: fn(char) -> usize) -> &str {
    let mut taken = 0_usize;
    let end = text.char_indices().find_map(|(at, letter)| {
        taken = taken.saturating_add(size(letter));
        (taken > room).then_some(at)
    });
    end.and_then(|end| text.get(..end)).unwrap_or(text)
}

/// The marks of the code block that's open where `text` ends, or nothing:
/// also for one whose marks there's no room to write again.
fn open_fence(text: &str) -> &str {
    let mut open = "";
    for line in text.lines().map(str::trim_start) {
        let marks = ['`', '~']
            .iter()
            .map(|mark| line.len() - line.trim_start_matches(*mark).len())
            .max()
            .and_then(|marks| line.split_at_checked(marks));
        let Some((marks, rest)) = marks else { continue };
        if open.is_empty() {
            if marks.len() >= 3 && !rest.contains('`') {
                open = marks;
            }
        } else if marks.starts_with(open) && rest.trim().is_empty() {
            open = "";
        }
    }
    if open.len() < FENCE - 1 { open } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "too long to show whole. Only its beginning is above.]";

    /// An answer of exactly the bound is whole. One byte more, and its
    /// beginning is given in as many, with how long it was.
    #[test]
    fn an_answer_over_the_bound_is_its_beginning_and_how_long_it_was() {
        let whole = "w".repeat(MAX_ANSWER_BYTES);
        assert!(given(&whole) == whole, "the bound itself is whole");
        assert_eq!(given("  short\n"), "short");
        assert!(
            given(&format!("{whole}\n")) == whole,
            "its end isn't counted"
        );
        for (bytes, long) in [
            (MAX_ANSWER_BYTES + 1, "17 KB"),
            (20 * 1024, "20 KB"),
            (200 * 1024, "200 KB"),
        ] {
            let answer = "wo ".repeat(bytes);
            let answer = answer.get(..bytes).unwrap();
            let cut = given(answer);
            let (kept, line) = cut.split_once("\n\n").unwrap();
            assert_eq!(
                line,
                format!("[Cut here by Hatchling: this answer was {long} long, {LINE}")
            );
            assert!(answer.starts_with(kept));
            assert!(cut.len() <= MAX_ANSWER_BYTES);
            assert!(cut.len() > MAX_ANSWER_BYTES - FENCE - 3, "{}", cut.len());
        }
        assert_eq!(MAX_ANSWER_BYTES, 16_384);
    }

    /// The cut falls between characters, wherever it comes.
    #[test]
    fn an_answer_is_cut_between_characters() {
        for before in 0..4 {
            let answer = format!("{}{}", "a".repeat(before), "\u{1f980}".repeat(5000));
            let cut = given(&answer);
            let (kept, _) = cut.split_once("\n\n").unwrap();
            assert!(answer.starts_with(kept), "{before}");
            assert!(kept.len() > MAX_ANSWER_BYTES - 200, "{before}");
        }
        assert_eq!(up_to("a\u{e9}b", 2, char::len_utf8), "a");
        assert_eq!(up_to("a\u{e9}b", 3, char::len_utf8), "a\u{e9}");
        assert_eq!(up_to("a\u{e9}b", 4, char::len_utf8), "a\u{e9}b");
    }

    /// What looks for a secret looks after the cut, and for a whole one: a
    /// token is there whole or not at all, wherever the cut comes. One that
    /// ends just where it comes is whole.
    #[test]
    fn a_token_the_cut_falls_in_is_left_out_whole() {
        type Cutting = (fn(&str) -> String, fn(char) -> usize);
        let token = "sk-Zk3yZk3yZk3yZk3yZk3yZk3yZk3yZk3yZk3yZ";
        let ways: [Cutting; 3] = [
            (|text| given(text).into_owned(), char::len_utf8),
            (
                |text| longer_than_read(text.get(..MAX_ANSWER_BYTES + 2).unwrap()),
                char::len_utf8,
            ),
            (
                |text| given_in_json(text, MAX_ANSWER_BYTES).into_owned(),
                in_json,
            ),
        ];
        for (way, (cut, size)) in ways.into_iter().enumerate() {
            let mut last_whole = 0;
            for start in MAX_ANSWER_BYTES - 300..MAX_ANSWER_BYTES {
                let before = format!("{}{}", "b".repeat(start % 2), "a ".repeat(start / 2));
                let given = cut(&format!("{before}{token} and {before}"));
                if given.contains(token) {
                    last_whole = given.chars().map(size).sum();
                }
                let (kept, _) = given.split_once("\n\n").unwrap();
                let last = kept.rsplit(' ').next().unwrap();
                assert!(
                    last == token || !token.starts_with(last),
                    "{way}, {start}: {last}"
                );
            }
            assert_eq!(last_whole, MAX_ANSWER_BYTES - FENCE, "{way}");
        }
    }

    /// However long the word is that the cut falls in, none of it is given.
    /// Chinese has no spaces, and each of its characters ends a word.
    #[test]
    fn a_word_is_never_cut_however_long_it_is() {
        let long = "k3y".repeat(20 * 1024);
        let alone = "[Cut here by Hatchling: this answer was 60 KB long, too long to show whole.]";
        assert!(given(&long) == alone, "the agent's cut");
        let report = given_in_json(&long, MAX_ANSWER_BYTES);
        assert!(report == alone, "a subagent's");
        let alone = alone.replace("60 KB long", "longer than 16 KB");
        assert!(longer_than_read(&long) == alone, "the broker's");
        for before in ["Here it is:".to_owned(), "\u{6587}".repeat(5000)] {
            let cut = given(&format!(
                "{before}{}{long}",
                if before.is_ascii() { " " } else { "" }
            ))
            .into_owned();
            let (kept, _) = cut.split_once("\n\n").unwrap();
            assert!(kept == before, "{}", kept.len());
        }
    }

    /// A piece is left without the line it was cut in at either end, or without
    /// the word, where that line doesn't end in it. Uncut, it's as it is.
    #[test]
    fn a_piece_is_left_with_whole_lines_or_words() {
        for (before, kept, after, want) in [
            ("x", "ab cd ef", "y", " cd "),
            (" ", "ab cd ef", " ", "ab cd ef"),
            ("x", " ab ", "y", " ab "),
            // The last byte of the one before it would be a space by itself.
            ("\u{e0}", "ab cd ef", "\u{e9}", " cd "),
            ("x", "a\u{e9}b", "y", "\u{e9}"),
            ("x", "a\u{b}b\tc", "y", "\u{b}b\t"),
            ("\u{6587}", "\u{6587}", "\u{6587}", "\u{6587}"),
            ("x", "word", "y", ""),
            ("x", "", "y", ""),
            ("x", "a b\nc d\ne f", "y", "\nc d\n"),
            (" ", "a b\nc d\ne f", " ", "\nc d\n"),
            ("\n", "a b\nc d", "\n", "a b\nc d"),
            ("x", "\nc d\n", "y", "\nc d\n"),
            ("x", "a b\nc d", "y", "\n"),
            ("", "ab cd ef", "", "ab cd ef"),
            ("", "ab cd ef", "y", "ab cd "),
            ("x", "ab cd ef", "", " cd ef"),
        ] {
            let text = format!("{before}{kept}{after}");
            let piece = before.len()..before.len() + kept.len();
            let left = whole_lines(text.as_bytes(), piece);
            assert_eq!(left, want.as_bytes(), "{text:?}");
        }
    }

    /// As much of a line as [`MOST_OF_A_LINE`] is left out. Of one with more
    /// of it in the piece, the word.
    #[test]
    fn a_long_line_is_cut_between_words() {
        for (long, left) in [(MOST_OF_A_LINE, 0), (MOST_OF_A_LINE + 1, MOST_OF_A_LINE)] {
            let line: String = "b".repeat(long % 2) + &" a".repeat(long / 2);
            let text = format!("all\n{line}aa");
            let kept = whole_lines(text.as_bytes(), 0..4 + long);
            assert_eq!(kept.len(), 4 + left, "{long} at the end");
            let line: String = "a ".repeat(long / 2) + &"b".repeat(long % 2);
            let text = format!("aa{line}\nall");
            let kept = whole_lines(text.as_bytes(), 2..text.len());
            assert_eq!(kept.len(), 4 + left, "{long} at the start");
        }
    }

    /// Of a list or a block of code, the last line that's given is a whole
    /// one, wherever the cut comes.
    #[test]
    fn a_list_or_code_is_cut_at_the_end_of_a_line() {
        let item = "- two eggs, one cup of milk";
        let code = "let eggs = bake(2, milk);";
        for (start, line, close) in [("Buy:\n\n", item, ""), ("```rust\n", code, "\n```")] {
            for pad in 0..=item.len() {
                let lines = format!("{line}\n").repeat(1000);
                let cut = given(&format!("{}\n{start}{lines}", "p".repeat(pad))).into_owned();
                let (kept, _) = cut.split_once(&format!("{close}\n\n[Cut here")).unwrap();
                assert_eq!(kept.lines().last(), Some(line), "{pad}");
                assert!(cut.len() > MAX_ANSWER_BYTES - 50, "{pad}: {}", cut.len());
            }
        }
    }

    /// A code block the cut falls in is closed, so the line isn't in it.
    #[test]
    fn a_code_block_the_cut_falls_in_is_closed() {
        let code = "let a = 1;\n".repeat(3000);
        for (start, fence) in [("```rust", "```"), ("  ~~~~", "~~~~")] {
            let cut = given(&format!("Here:\n{start}\n{code}")).into_owned();
            let closed = format!("\n{fence}\n\n[Cut here by Hatchling: ");
            assert!(cut.contains(&closed), "{start}");
            assert!(cut.len() <= MAX_ANSWER_BYTES);
        }
        for (text, open) in [
            ("```\na\n```\nb", ""),
            ("```\na\n``` b", "```"),
            ("````\na\n```\nb", "````"),
            ("```\na\n~~~\nb", "```"),
            ("```\na\n`````", ""),
            ("```a``` b", ""),
            ("``a", ""),
            ("a", ""),
        ] {
            assert_eq!(open_fence(text), open, "{text:?}");
        }
        assert_eq!(open_fence(&"`".repeat(FENCE - 2)).len(), FENCE - 2);
        assert_eq!(open_fence(&"`".repeat(FENCE - 1)), "");
    }

    /// Closing the longest fence that's closed takes the room kept for it to
    /// the last byte, as JSON writes it. A longer one isn't closed.
    #[test]
    fn the_longest_fence_thats_closed_fits_as_json() {
        for (marks, closed) in [(FENCE - 2, true), (FENCE - 1, false)] {
            let fence = "`".repeat(marks);
            let answer = format!("{fence}\n{}", "a\n".repeat(1000));
            let mut full = false;
            for most in 1000..1003 {
                let cut = given_in_json(&answer, most);
                let sent: usize = cut.chars().map(in_json).sum();
                assert!(sent <= most, "{marks} marks: {sent} of {most}");
                assert_eq!(cut.contains(&format!("a\n{fence}\n\n[Cut")), closed);
                full |= sent == most;
            }
            assert!(full || !closed, "no answer took all there is");
        }
    }

    /// Measured as JSON writes it, an answer is cut to fit that.
    #[test]
    fn an_answer_is_held_to_its_size_as_json() {
        let quotes = "\" ".repeat(334);
        assert_eq!(given_in_json(&quotes, 1001), quotes.trim());
        let cut = given_in_json(&quotes, 1000);
        assert!(cut.ends_with(LINE), "{cut}");
        assert!(cut.contains("this answer was 1 KB long"), "{cut}");
        let sent = serde_json::to_string(&cut).unwrap().len() - 2;
        assert!((980..=1000).contains(&sent), "{sent}");
    }

    /// One that wasn't all read says no more than that it was longer.
    #[test]
    fn an_answer_that_wasnt_all_read_says_so_much() {
        let cut = longer_than_read(&"r ".repeat(MAX_ANSWER_BYTES));
        assert!(cut.len() <= MAX_ANSWER_BYTES);
        assert!(
            cut.ends_with(&format!(
                "r\n\n[Cut here by Hatchling: this answer was longer than 16 KB, {LINE}"
            )),
            "{}",
            cut.len()
        );
    }
}
