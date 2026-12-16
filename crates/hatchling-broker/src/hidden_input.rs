//! A line typed at a prompt that doesn't show it: an API key, a security
//! key's PIN, a backup code.
//!
//! It's read a key at a time from a terminal held by
//! [`hatchling_sys::KeyByKey`], which echoes nothing and puts the terminal
//! back when it's dropped. Ctrl-C comes as a key, so nothing ends the
//! process while the terminal is held. What's shown for what's typed is
//! the caller's to choose ([`Mark`]).

use std::io::{BufRead, Read as _, Write};

use zeroize::Zeroizing;

/// The control keys a prompt answers.
const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const BACKSPACE: u8 = 0x08;
const CTRL_U: u8 = 0x15;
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
    const fn is_empty(&self) -> bool {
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

/// The line typed at `input`, a key at a time, its `mark` shown on `shown`
/// as it arrives, so a paste is seen to land; none when it's cancelled.
///
/// Enter (or a pasted line break) ends it; Backspace takes back the last
/// character and Ctrl-U all of them; Ctrl-C, or Ctrl-D with nothing typed,
/// cancels. An escape sequence (an arrow key) and any other control key
/// are passed over. Read into a buffer sized up front and wiped after:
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
    let mut keys = input.bytes();
    let mut next = || keys.next().transpose();
    while let Some(byte) = next()? {
        match byte {
            b'\r' | b'\n' => break,
            CTRL_C => return Ok(None),
            CTRL_D if typed.is_empty() => return Ok(None),
            CTRL_D => break,
            BACKSPACE | DELETE => typed.take_back(shown),
            CTRL_U => typed.take_all_back(shown),
            ESCAPE => {
                // CSI (`ESC [`) or SS3 (`ESC O`), up to its final byte.
                if matches!(next()?, Some(b'[' | b'O')) {
                    while next()?.is_some_and(|part| !(0x40..=0x7e).contains(&part)) {}
                }
            }
            control if control < 0x20 => {}
            character => typed.add(character, shown),
        }
        let _ = shown.flush();
    }
    Ok(Some(typed.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "(typed)";

    /// What `keys` come to with `room` for them, and what's shown.
    fn type_in(keys: &[u8], room: usize, mark: Mark) -> (Option<Vec<u8>>, String) {
        let mut shown = Vec::new();
        let typed = line(&mut &keys[..], &mut shown, room, mark).unwrap();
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

    #[test]
    fn an_input_that_cannot_be_read_is_an_error() {
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("gone"))
            }
        }
        let mut broken = std::io::BufReader::new(Broken);
        assert!(line(&mut broken, &mut Vec::new(), 64, Mark::Each).is_err());
    }
}
