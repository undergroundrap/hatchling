//! A line typed at a prompt that doesn't show it: an API key, a security
//! key's PIN, a backup code.
//!
//! It's read a key at a time from a terminal held by
//! [`hatchling_sys::KeyByKey`], which echoes nothing and puts the terminal
//! back when it's dropped. Ctrl-C comes as a key, not a signal, so it
//! can't end the process with the terminal still held. What's shown for
//! what's typed is the caller's to choose ([`Mark`]).

use std::io::{BufRead, Write};

use zeroize::Zeroizing;

/// The control keys a prompt answers.
const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const BACKSPACE: u8 = 0x08;
const CTRL_U: u8 = 0x15;
const CTRL_W: u8 = 0x17;
const ESCAPE: u8 = 0x1b;
const DELETE: u8 = 0x7f;

/// What's shown for what's typed, never the thing itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// A `*` for each character: for a key long enough that its length
    /// tells nothing.
    Each,
    /// These ASCII words, once anything is typed, and gone when all of it
    /// is taken back: for a PIN, whose length is worth knowing (#1155).
    Once(&'static str),
}

/// A line as it's typed, at most `room` bytes of it kept.
struct Line {
    bytes: Zeroizing<Vec<u8>>,
    room: usize,
    /// Characters past the room: counted, not kept.
    past: usize,
    mark: Mark,
}

/// Whether `byte` starts a character: it doesn't continue one before it.
const fn starts(byte: u8) -> bool {
    byte & 0xc0 != 0x80
}

impl Line {
    fn is_empty(&self) -> bool {
        self.bytes.is_empty() && self.past == 0
    }

    /// Takes `byte` in, and shows its mark on `shown`.
    fn add(&mut self, byte: u8, shown: &mut impl Write) {
        let first = self.is_empty();
        if self.bytes.len() < self.room {
            self.bytes.push(byte);
        } else if starts(byte) {
            self.past = self.past.saturating_add(1);
        }
        match self.mark {
            Mark::Each if starts(byte) => {
                let _ = shown.write_all(b"*");
            }
            Mark::Once(words) if first => {
                let _ = shown.write_all(words.as_bytes());
            }
            Mark::Each | Mark::Once(_) => {}
        }
    }

    /// Takes the last character back, if there is one, and its mark off
    /// `shown`.
    fn take_back(&mut self, shown: &mut impl Write) {
        if self.is_empty() {
            return;
        }
        if self.past > 0 {
            self.past = self.past.saturating_sub(1);
        } else {
            while self.bytes.pop().is_some_and(|byte| !starts(byte)) {}
        }
        let marks = match self.mark {
            Mark::Each => 1,
            Mark::Once(words) if self.is_empty() => words.len(),
            Mark::Once(_) => 0,
        };
        for _ in 0..marks {
            let _ = shown.write_all(b"\x08 \x08");
        }
    }

    /// Takes all of it back: at most a character for each byte.
    fn take_all_back(&mut self, shown: &mut impl Write) {
        for _ in 0..self.bytes.len().saturating_add(self.past) {
            self.take_back(shown);
        }
    }
}

/// How far into an escape sequence (an arrow key) the keys are: CSI
/// (`ESC [`) or SS3 (`ESC O`), up to its final byte.
#[derive(Clone, Copy)]
enum Sequence {
    No,
    Begun,
    Inside,
}

impl Sequence {
    /// Whether `byte` belongs to a sequence, and isn't a key of its own. A
    /// control key never does, so a stray Esc can't swallow Enter or Ctrl-C.
    const fn takes(&mut self, byte: u8) -> bool {
        let (now, taken) = match (*self, byte) {
            (_, ESCAPE) => (Self::Begun, true),
            (Self::Begun, b'[' | b'O') | (Self::Inside, 0x20..=0x3f) => (Self::Inside, true),
            (Self::Inside, 0x40..=0x7e) => (Self::No, true),
            _ => (Self::No, false),
        };
        *self = now;
        taken
    }
}

/// The line typed at `input`, a key at a time, its `mark` shown on `shown`
/// as it arrives, so a paste is seen to land; none when it's cancelled.
///
/// Enter (or a pasted line break) ends it; Backspace takes back the last
/// character, Ctrl-U or Ctrl-W all of them; Ctrl-C, or Ctrl-D with nothing typed,
/// cancels. An escape sequence (an arrow key) and any other control key
/// are passed over. What arrived with what ended it, the rest of a paste,
/// is dropped, never taken for the next answer. Read into a buffer sized up front and wiped after:
/// past `room` bytes, characters are counted, not kept.
///
/// # Errors
///
/// When `input` can't be read.
pub(crate) fn line(
    input: &mut impl BufRead,
    shown: &mut impl Write,
    room: usize,
    mark: Mark,
) -> std::io::Result<Option<Zeroizing<Vec<u8>>>> {
    let mut typed = Line {
        bytes: Zeroizing::new(Vec::with_capacity(room)),
        room,
        past: 0,
        mark,
    };
    let mut sequence = Sequence::No;
    loop {
        let arrived = match input.fill_buf() {
            Ok(arrived) => arrived,
            // retry-unbounded: it waits for the owner's keys, however long that takes.
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let all = arrived.len();
        let mut end = (all == 0).then_some(End::Entered);
        for byte in arrived {
            end = key(*byte, &mut typed, &mut sequence, shown);
            if end.is_some() {
                break;
            }
        }
        input.consume(all);
        let _ = shown.flush();
        match end {
            None => {}
            Some(End::Entered) => return Ok(Some(typed.bytes)),
            Some(End::Cancelled) => return Ok(None),
        }
    }
}

/// How a line ends.
#[derive(Clone, Copy)]
enum End {
    Entered,
    Cancelled,
}

/// Answers the key `byte`: how the line ends, if that ends it.
fn key(byte: u8, typed: &mut Line, sequence: &mut Sequence, shown: &mut impl Write) -> Option<End> {
    match byte {
        part if sequence.takes(part) => {}
        b'\r' | b'\n' => return Some(End::Entered),
        CTRL_C => return Some(End::Cancelled),
        CTRL_D if typed.is_empty() => return Some(End::Cancelled),
        CTRL_D => return Some(End::Entered),
        BACKSPACE | DELETE => typed.take_back(shown),
        CTRL_U | CTRL_W => typed.take_all_back(shown),
        control if control < 0x20 => {}
        character => typed.add(character, shown),
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "(typed)";

    /// An input whose reads come to what it lists, in turn, and then to its
    /// end: once, as one read past that would be read for ever.
    struct Reads(std::collections::VecDeque<std::io::Result<Vec<u8>>>, bool);

    impl Reads {
        fn of<const N: usize>(reads: [std::io::Result<Vec<u8>>; N]) -> std::io::BufReader<Self> {
            std::io::BufReader::new(Self(reads.into(), false))
        }
    }

    impl std::io::Read for Reads {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(read) = self.0.pop_front() else {
                assert!(!self.1, "read again past its end");
                self.1 = true;
                return Ok(0);
            };
            let read = read?;
            buf.get_mut(..read.len()).unwrap().copy_from_slice(&read);
            Ok(read.len())
        }
    }

    /// What `keys` come to with `room` for them, and what's shown.
    fn type_in(keys: &[u8], room: usize, mark: Mark) -> (Option<Vec<u8>>, String) {
        let mut shown = Vec::new();
        let mut input = Reads::of([Ok(keys.to_vec())]);
        let typed = line(&mut input, &mut shown, room, mark).unwrap();
        (
            typed.map(|bytes| bytes.to_vec()),
            String::from_utf8(shown).unwrap(),
        )
    }

    /// What's on the screen once `shown` is written to it.
    fn screen(shown: &str) -> String {
        let mut cells: Vec<char> = Vec::new();
        let mut at = 0_usize;
        for character in shown.chars() {
            if character == '\x08' {
                at = at.saturating_sub(1);
                continue;
            }
            if at == cells.len() {
                cells.push(character);
            } else {
                *cells.get_mut(at).unwrap() = character;
            }
            at += 1;
        }
        String::from(cells.into_iter().collect::<String>().trim_end())
    }

    /// What came with what ended the line is dropped, so the rest of a
    /// paste is never the next prompt's answer.
    #[test]
    fn the_rest_of_a_paste_is_dropped() {
        for (keys, typed) in [
            (&b"1357\r\n"[..], Some(&b"1357"[..])),
            (b"1357\rnext\n", Some(b"1357")),
            (b"13\x03next\n", None),
        ] {
            let mut input = keys;
            let read = line(&mut input, &mut Vec::new(), 64, Mark::Each).unwrap();
            assert_eq!(read.as_ref().map(|bytes| bytes.as_slice()), typed);
            assert!(input.is_empty(), "{keys:?}: something is left");
        }
    }

    /// A PIN's mark is the same whatever its length, and shown once.
    #[test]
    fn one_mark_is_shown_whatever_is_typed() {
        for keys in [
            &b"1\r"[..],
            b"135790\r",
            b"12345678901234567890\n",
            b"12\x7f3\r",
        ] {
            let (typed, shown) = type_in(keys, 64, Mark::Once(WORDS));
            assert!(typed.is_some_and(|bytes| !bytes.is_empty()));
            assert_eq!(shown, WORDS, "{keys:?}");
        }
        let (typed, shown) = type_in(b"\r", 64, Mark::Once(WORDS));
        assert_eq!(typed, Some(Vec::new()), "nothing typed is an answer");
        assert_eq!(shown, "", "and shows as nothing");
        // Past the room nothing is kept, and nothing more is shown.
        let (typed, shown) = type_in(b"123456\r", 4, Mark::Once(WORDS));
        assert_eq!(typed.unwrap(), b"1234");
        assert_eq!(shown, WORDS);
    }

    /// The mark goes when all of it is taken back, so a paste can be
    /// undone and seen to be, and it's back with what's typed next.
    #[test]
    fn the_one_mark_is_there_exactly_while_something_is_typed() {
        let on_screen = |keys: &[u8]| screen(&type_in(keys, 64, Mark::Once(WORDS)).1);
        assert_eq!(on_screen(b"12\x7f"), WORDS);
        assert_eq!(on_screen(b"12\x7f\x7f"), "");
        assert_eq!(
            on_screen(b"12\x7f\x7f\x7f"),
            "",
            "nothing left to take back"
        );
        assert_eq!(on_screen(b"135790\x15"), "");
        assert_eq!(on_screen(b"135790\x17"), "");
        assert_eq!(on_screen(b"135790\x15135790"), WORDS);
        let (typed, _) = type_in(b"135790\x15246\r", 64, Mark::Once(WORDS));
        assert_eq!(typed.unwrap(), b"246");
    }

    /// Backspace takes back a whole character, and so does its mark.
    #[test]
    fn a_character_of_several_bytes_is_one_character() {
        let (typed, shown) = type_in("aé漢\x7fb\r".as_bytes(), 64, Mark::Each);
        assert_eq!(typed.unwrap(), "aéb".as_bytes());
        assert_eq!(shown, "***\x08 \x08*");
        let (typed, shown) = type_in("é\x7f\r".as_bytes(), 64, Mark::Once(WORDS));
        assert_eq!(typed.unwrap(), b"");
        assert_eq!(screen(&shown), "");
    }

    /// Past the room, Backspace takes back what wasn't kept first: what's
    /// left is always the start of what's on the screen.
    #[test]
    fn what_is_past_the_room_is_taken_back_first() {
        let (typed, shown) = type_in(b"123456\x7f\r", 4, Mark::Each);
        assert_eq!(typed.unwrap(), b"1234");
        assert_eq!(screen(&shown), "*****");
        let (typed, shown) = type_in(b"123456\x7f\x7f\x7f\r", 4, Mark::Each);
        assert_eq!(typed.unwrap(), b"123");
        assert_eq!(screen(&shown), "***");
        let (typed, shown) = type_in(b"123456\x15\r", 4, Mark::Each);
        assert_eq!(typed.unwrap(), b"");
        assert_eq!(screen(&shown), "");
    }

    #[test]
    fn ctrl_c_cancels_whatever_was_typed() {
        for keys in [&b"\x03"[..], b"135790\x03", b"\x04", b"1\x7f\x04"] {
            assert_eq!(type_in(keys, 64, Mark::Once(WORDS)).0, None, "{keys:?}");
        }
        let (typed, _) = type_in(b"135790\x04", 64, Mark::Once(WORDS));
        assert_eq!(typed.unwrap(), b"135790", "Ctrl-D ends what's typed");
    }

    /// A space is typed like any other character, so a passphrase keeps its
    /// own; the control key just below it is passed over.
    #[test]
    fn a_space_is_kept() {
        for (mark, shown) in [(Mark::Each, "*******"), (Mark::Once(WORDS), WORDS)] {
            assert_eq!(
                type_in(b"two \x1fwds\r", 64, mark),
                (Some(b"two wds".to_vec()), String::from(shown))
            );
        }
    }

    /// An arrow key and a terminal's marks around a paste are passed over,
    /// and nothing else is: a stray Esc takes no digit of a PIN, and Enter
    /// and Ctrl-C work after one.
    #[test]
    fn an_escape_sequence_takes_only_its_own_keys() {
        for (keys, typed) in [
            (&b"1\x1b[A2\r"[..], Some(&b"12"[..])),
            (b"1\x1bOB2\r", Some(b"12")),
            (b"1\x1b[1;5C2\r", Some(b"12")),
            (b"\x1b[200~135790\x1b[201~\r", Some(b"135790")),
            (b"\x1b135790\r", Some(b"135790")),
            (b"1\x1b\r2", Some(b"1")),
            (b"1\x1b[\r2", Some(b"1")),
            (b"1\x1b[12\x15\r", Some(b"")),
            (b"12\x1b[\x7f3\r", Some(b"13")),
            (b"1\x1b\x03", None),
            (b"1\x1b[\x03", None),
            (b"1\x1bO\x03", None),
        ] {
            let found = type_in(keys, 64, Mark::Once(WORDS)).0;
            assert_eq!(found.as_deref(), typed, "{keys:?}");
        }
    }

    #[test]
    fn an_input_that_cannot_be_read_is_an_error() {
        let mut broken = Reads::of([Ok(b"12".to_vec()), Err(std::io::Error::other("gone"))]);
        assert!(line(&mut broken, &mut Vec::new(), 64, Mark::Each).is_err());
    }

    /// A signal that lands while it waits for a key ends nothing.
    #[test]
    fn a_read_a_signal_cut_short_is_read_again() {
        let mut input = Reads::of([
            Ok(b"12".to_vec()),
            Err(std::io::ErrorKind::Interrupted.into()),
            Ok(b"34\r".to_vec()),
        ]);
        let typed = line(&mut input, &mut Vec::new(), 64, Mark::Each).unwrap();
        assert_eq!(typed.unwrap().as_slice(), b"1234");
    }
}
