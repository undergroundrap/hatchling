//! A script the agent proposes for a schedule, as its owner is shown it
//! (WO-079).
//!
//! The broker takes the file out of the agent's computer once. That one copy
//! is checked here, shown on the card, hashed, sealed with the schedule on a
//! yes, and run.
//!
//! What the owner reads has to be what Python runs, so nothing that comes
//! between the two makes a card:
//! - A character that isn't seen, that ends a line for Python and not on the
//!   card, or that puts what's around it in another order.
//! - A line that names another encoding ([`other_encoding`]): Python would
//!   read the file by that, and find code in what's shown as a comment.
//! - Letters dressed as others ([`stand_in`], [`two_alphabets`]): Python takes
//!   a wide `a` for an `a`, and a Cyrillic one for another name.
//!
//! Which letters look like which isn't listed here: a list of them always
//! misses some. Every letter counts that isn't a plain one, one of Western
//! and Central Europe's, or Chinese, Japanese or Korean ([`look_alike`]).
//! A word all in such letters is somebody's language, so it's allowed, and
//! so is one whose only such letters are plain ones with an accent anyone
//! sees ([`accented`]). The card says on which lines there are any
//! ([`ProposedScript::look_alikes`]), and the app marks each one. An East
//! Asian letter is marked where it shares a word with plain ones ([`marked`]):
//! a `ー` or a `ニ` there passes for a sign.

use hatchling_artifact::request::sha256_hex;
use hatchling_sys::room_skills::APPROVED_BYTES;

/// What the script needs to be, said to the agent when it isn't.
const WANTED: &str = "a script on a schedule is one Python file of plain text";

/// A script fit to be put to the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedScript {
    path: String,
    text: String,
    sha256: String,
}

impl ProposedScript {
    /// The script `bytes`, taken from the file at `path`, a whole path in
    /// the agent's computer.
    ///
    /// # Errors
    ///
    /// Why the owner can't be asked about it, for the agent.
    pub fn read(path: &str, bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > APPROVED_BYTES {
            return Err(format!(
                "{WANTED}, at most {APPROVED_BYTES} bytes, and this one has {}",
                bytes.len()
            ));
        }
        let text =
            String::from_utf8(bytes).map_err(|_| format!("{WANTED}, and this one isn't UTF-8"))?;
        if text.trim().is_empty() {
            return Err(format!("{WANTED}, and this one is empty"));
        }
        for (line, number) in text.split('\n').zip(1_u32..) {
            if let Some(why) = unfit(line, number) {
                return Err(format!("{WANTED}, and line {number} {why}"));
            }
        }
        Ok(Self {
            path: path.to_owned(),
            sha256: sha256_hex(text.as_bytes()),
            text,
        })
    }

    /// The file it was taken from.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// It, whole.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The SHA-256 of it, in lowercase hex.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// How many bytes it has: at most [`APPROVED_BYTES`].
    #[must_use]
    pub fn bytes(&self) -> u32 {
        u32::try_from(self.text.len()).unwrap_or(u32::MAX)
    }

    /// How many lines it has, as the owner's card numbers them.
    #[must_use]
    pub fn lines(&self) -> usize {
        self.text.lines().count()
    }

    /// The lines that have a letter which may be taken for a plain one
    /// ([`marked`]), by their numbers on the card.
    #[must_use]
    pub fn look_alikes(&self) -> Vec<usize> {
        let of = |(line, number): (&str, usize)| words(line).any(marked).then_some(number);
        self.text.split('\n').zip(1..).filter_map(of).collect()
    }

    /// Whether the path of its file has such a letter.
    #[must_use]
    pub fn path_looks_alike(&self) -> bool {
        words(&self.path).any(marked)
    }
}

/// Why `line`, a script's line `number`, can't be shown to its owner as what
/// it is to Python, if it can't.
fn unfit(line: &str, number: u32) -> Option<String> {
    if let Some(c) = line.chars().find(|c| unshown(*c)) {
        return Some(format!(
            "has a character the owner wouldn't see, U+{:04X}: take it out, or write it as an escape",
            u32::from(c)
        ));
    }
    if let Some(c) = line.chars().find(|c| stand_in(*c)) {
        return Some(format!(
            "has U+{:04X}, which Python takes for a plain letter or digit: write that, or write it as an escape",
            u32::from(c)
        ));
    }
    if two_alphabets(line) {
        return Some(String::from(
            "has a word with plain letters and one that may be taken for a plain letter: write each word in one alphabet, or that letter as an escape",
        ));
    }
    if number <= 2 && other_encoding(line) {
        return Some(String::from(
            "names an encoding that isn't utf-8, which Python would read the file by: take that out",
        ));
    }
    None
}

/// Whether `c`, in a line of a script, isn't shown as itself: a control
/// character but the tab, what separates lines or words without being a new
/// line or a blank, one that's drawn as nothing or turns the reading
/// direction, or one that no font has to draw.
pub(crate) fn unshown(c: char) -> bool {
    (c.is_control() && c != '\t')
        || (c.is_whitespace() && !matches!(c, ' ' | '\t'))
        || c == '\u{2800}'
        || matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{FFFE}'..='\u{FFFF}' | '\u{F0000}'..)
        || hatchling_memory::recall_index::hidden(c)
}

/// Whether `c` is another form of a plain letter or digit, which Python takes
/// for that one in a name: a wide one, a raised one, a mathematical one, a
/// ligature. They're each character that may be in a name and that NFKC, the
/// form Python compares names in, makes a plain one, by Python 3.13's tables.
const fn stand_in(c: char) -> bool {
    matches!(
        c,
        '\u{AA}'
            | '\u{BA}'
            | '\u{132}'..='\u{133}'
            | '\u{17F}'
            | '\u{1C7}'..='\u{1CC}'
            | '\u{1F1}'..='\u{1F3}'
            | '\u{2B0}'..='\u{2B8}'
            | '\u{2E0}'..='\u{2E4}'
            | '\u{1D2C}'..='\u{1D6A}'
            | '\u{1D9B}'..='\u{1DBF}'
            | '\u{2071}'
            | '\u{207F}'
            | '\u{2090}'..='\u{209C}'
            | '\u{2102}'
            | '\u{210A}'..='\u{2113}'
            | '\u{2115}'
            | '\u{2119}'..='\u{211D}'
            | '\u{2124}'
            | '\u{2128}'
            | '\u{212A}'..='\u{212D}'
            | '\u{212F}'..='\u{2134}'
            | '\u{2139}'
            | '\u{2145}'..='\u{2149}'
            | '\u{2160}'..='\u{217F}'
            | '\u{2C7C}'..='\u{2C7D}'
            | '\u{A7F2}'..='\u{A7F4}'
            | '\u{FB00}'..='\u{FB06}'
            | '\u{FE33}'..='\u{FE34}'
            | '\u{FE4D}'..='\u{FE4F}'
            | '\u{FF10}'..='\u{FF19}'
            | '\u{FF21}'..='\u{FF3A}'
            | '\u{FF3F}'
            | '\u{FF41}'..='\u{FF5A}'
            | '\u{107A5}'
            | '\u{1D400}'..='\u{1D7FF}'
            | '\u{1FBF0}'..='\u{1FBF9}'
    )
}

/// Whether `c` is a letter that may be taken for a plain one, or for another:
/// each that isn't plain, one of Western and Central Europe's (`À` to `ž`,
/// but not the dotless `ı`), or Chinese, Japanese or Korean. So is whatever
/// else Python takes in a name, an accent that stands by itself among them.
///
/// The app marks the same ones on the card (`OTHER` in the app's
/// `fields.ts`).
fn look_alike(c: char) -> bool {
    match c {
        '\0'..='\u{7F}' => false,
        '\u{C0}'..='\u{17E}' => c == '\u{131}',
        '\u{B7}'
        | '\u{180}'..='\u{10FF}'
        | '\u{1200}'..='\u{1FFF}'
        | '\u{203F}'..='\u{2040}'
        | '\u{2054}'
        | '\u{20D0}'..='\u{20F0}'
        | '\u{2118}'
        | '\u{212E}'
        | '\u{2C00}'..='\u{2DFF}'
        | '\u{302A}'..='\u{302F}'
        | '\u{A000}'..='\u{A95F}'
        | '\u{A980}'..='\u{ABFF}'
        | '\u{FB00}'..='\u{FDFF}'
        | '\u{FE20}'..='\u{FE2F}'
        | '\u{FE70}'..='\u{FEFE}'
        | '\u{10000}'..='\u{1AFFF}'
        | '\u{1B170}'..='\u{1EFFF}' => true,
        _ => c.is_alphabetic() && !east_asian(c),
    }
}

/// Whether `c` is a Chinese, Japanese or Korean letter.
const fn east_asian(c: char) -> bool {
    matches!(
        c,
        '\u{1100}'..='\u{11FF}'
            | '\u{3005}'..='\u{3007}'
            | '\u{3021}'..='\u{3029}'
            | '\u{3031}'..='\u{303C}'
            | '\u{3041}'..='\u{318E}'
            | '\u{31A0}'..='\u{31BF}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{A960}'..='\u{A97C}'
            | '\u{AC00}'..='\u{D7FB}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF65}'..='\u{FF9F}'
            | '\u{1B000}'..='\u{1B16F}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// Whether `c` is a plain letter with an accent that anyone sees: `ơ` and
/// `ư`, Romanian's `ș` and `ț`, and the rest of Vietnamese's. They're marked
/// like the others, and may be in a word with plain letters.
const fn accented(c: char) -> bool {
    matches!(
        c,
        '\u{1A0}'..='\u{1A1}'
            | '\u{1AF}'..='\u{1B0}'
            | '\u{218}'..='\u{21B}'
            | '\u{1EA0}'..='\u{1EF9}'
    )
}

/// The words of `line`: what's between the characters that are no part of
/// one.
fn words(line: &str) -> impl Iterator<Item = &str> {
    let apart = |c: char| !(c.is_alphanumeric() || c == '_' || look_alike(c) || east_asian(c));
    line.split(apart).filter(|word| !word.is_empty())
}

/// Whether `word` has a letter that the app marks: a [`look_alike`], or an
/// East Asian one beside plain letters or digits.
fn marked(word: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric();
    word.contains(look_alike) || (word.contains(east_asian) && word.contains(plain))
}

/// Whether `line` has a word with plain letters and look-alikes in it, but
/// for those that are plain ones with an accent ([`accented`]).
pub(crate) fn two_alphabets(line: &str) -> bool {
    words(line).any(|word| {
        word.contains(|c| look_alike(c) && !accented(c))
            && word.contains(|c: char| c.is_ascii_alphabetic())
    })
}

/// Whether `line`, a script's first or second, names an encoding to Python
/// that isn't exactly `utf-8`, by Python's own rule (PEP 263):
/// `^[ \t\f]*#.*?coding[:=][ \t]*([-_.a-zA-Z0-9]+)`. Each name in the line has
/// to be, whichever of them Python would take, and a second line is held to
/// it whatever the first one is.
fn other_encoding(line: &str) -> bool {
    let blank = [' ', '\t', '\u{c}'];
    if !line.trim_start_matches(blank).starts_with('#') {
        return false;
    }
    line.split("coding").skip(1).any(|after| {
        let Some(named) = after.strip_prefix([':', '=']) else {
            return false;
        };
        let named = named.trim_start_matches([' ', '\t']);
        let of_a_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let name = named.split(|c| !of_a_name(c)).next().unwrap_or_default();
        !name.is_empty() && name != "utf-8"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<ProposedScript, String> {
        ProposedScript::read("/workspace/a.py", text.as_bytes().to_vec())
    }

    /// What's kept is what was taken, byte for byte, and its hash is of
    /// those bytes.
    #[test]
    fn a_script_is_kept_as_it_was_taken() {
        let text = "import json\n\tprint(\"\u{fc}ber\")  \n\n";
        let script = read(text).unwrap();
        assert_eq!(script.text(), text);
        assert_eq!(script.path(), "/workspace/a.py");
        assert_eq!(script.sha256(), sha256_hex(text.as_bytes()));
        assert_eq!(usize::try_from(script.bytes()).unwrap(), text.len());
        assert_eq!(script.lines(), 3);
    }

    /// The longest one is taken, and a byte more isn't.
    #[test]
    fn a_script_past_its_bound_is_refused() {
        assert!(read(&"#".repeat(16_384)).is_ok(), "the longest is refused");
        let refused = read(&"#".repeat(16_385)).unwrap_err();
        assert!(refused.contains("at most 16384 bytes"), "it isn't said why");
    }

    /// Whatever the owner wouldn't see as it is makes no card, and the agent
    /// is told where it is.
    #[test]
    fn a_script_with_what_the_owner_would_not_see_is_refused() {
        for (name, hidden) in [
            ("null", '\0'),
            ("escape", '\u{1b}'),
            ("vertical tab", '\u{b}'),
            ("form feed", '\u{c}'),
            ("end of file", '\u{1a}'),
            ("record separator", '\u{1e}'),
            ("carriage return", '\r'),
            ("next line", '\u{85}'),
            ("line separator", '\u{2028}'),
            ("paragraph separator", '\u{2029}'),
            ("zero width space", '\u{200b}'),
            ("right to left override", '\u{202e}'),
            ("right to left isolate", '\u{2067}'),
            ("byte order mark", '\u{feff}'),
            ("soft hyphen", '\u{ad}'),
            ("tag letter", '\u{e0041}'),
        ] {
            let refused = read(&format!("print(1)\nprint(2){hidden}\n")).unwrap_err();
            assert!(refused.contains("line 2 has a character"), "{name}");
            assert!(!refused.contains(hidden), "{name}");
        }
    }

    /// A file that Python would read by another encoding than the card shows
    /// it in makes no card: each of these ran what its text has in a comment,
    /// or could, in a real Python 3.13 (`HIDDEN` is code to it).
    #[test]
    fn a_script_that_names_another_encoding_is_refused() {
        let hidden = "\n# Totals the week. +AAo-print(\"HIDDEN\")\n";
        for (name, first) in [
            ("utf-7", "# coding: utf-7"),
            ("as an editor writes it", "# vim: set fileencoding=utf-7 :"),
            ("in capitals", "# coding=UTF7"),
            (
                "on the second line",
                "#!/usr/bin/env python3\n# -*- coding: utf-7 -*-",
            ),
            ("after an empty line", "\n# coding:utf-7"),
            ("after code", "x = 1\n# coding: utf-7"),
            ("after blanks", " \t# coding:\t utf-7"),
            ("after utf-8", "# coding: utf-8 coding: utf-7"),
            ("after no name", "# coding:\u{e9} coding: utf-7"),
            ("escapes", "# coding: unicode_escape"),
            ("raw escapes", "# coding: raw_unicode_escape"),
            ("latin", "# coding: latin-1"),
            ("nearly utf-8", "# coding: utf-8-sig"),
            ("another spelling", "# coding: utf_8"),
        ] {
            let refused = read(&format!("{first}{hidden}")).unwrap_err();
            assert!(refused.contains("names an encoding"), "{name}");
        }
        // A form feed is refused before this, and Python takes it for a blank.
        assert!(
            other_encoding("\u{c}# coding: utf-7"),
            "a form feed before the comment"
        );
        for (name, fine) in [
            ("utf-8", "#!/usr/bin/env python3\n# -*- coding: utf-8 -*-\n"),
            ("the third line", "#\n#\n# coding: utf-7\n"),
            ("no name", "# What this coding:\n# coding :utf-7\n"),
            ("in code", "import os\nopen('a', encoding=latin)\n"),
        ] {
            assert!(read(&format!("{fine}print(1)\n")).is_ok(), "{name}");
        }
    }

    /// Letters that Python takes for others, or that make another name of
    /// what looks the same, make no card. A word in one alphabet does, and
    /// the lines with one that has look-alikes are said.
    #[test]
    fn a_script_with_letters_dressed_as_others_is_refused() {
        for (name, dressed, why) in [
            ("wide", "\u{ff50}rint(1)", "plain letter"),
            ("mathematical", "\u{1d531} = 1", "plain letter"),
            ("raised", "\u{2b0} = 1", "plain letter"),
            ("a long s", "import o\u{17f}", "plain letter"),
            ("a wide digit", "a\u{ff11} = 1", "plain letter"),
            ("a ligature", "\u{fb01}le = 1", "plain letter"),
            (
                "one Cyrillic letter",
                "t\u{43e}tal = 1",
                "taken for a plain",
            ),
            ("one Greek letter", "\u{3bf}s = 1", "taken for a plain"),
            ("a small capital", "t\u{1d0f}tal = 1", "taken for a plain"),
            ("a script g", "pa\u{261}e = 1", "taken for a plain"),
            ("an alpha", "tot\u{251}l = 1", "taken for a plain"),
            ("a dotless i", "l\u{131}ne = 1", "taken for a plain"),
            ("an apostrophe", "it\u{2bc}s = 1", "taken for a plain"),
            ("a click", "stop\u{1c3} = 1", "taken for a plain"),
            (
                "an accent by itself",
                "line\u{307} = 1",
                "taken for a plain",
            ),
            ("a tie", "a\u{203f}b = 1", "taken for a plain"),
            ("a middle dot", "a\u{b7}b = 1", "taken for a plain"),
            ("a Hebrew letter", "x\u{5d5} = 1", "taken for a plain"),
            ("a no-break blank", "x = 'a\u{a0}b'", "wouldn't see"),
            ("a wide blank", "x = 'a\u{3000}b'", "wouldn't see"),
            ("an empty braille cell", "x = '\u{2800}'", "wouldn't see"),
            ("a filler", "\u{3164} = 1", "wouldn't see"),
            ("a letter of nobody's", "x = '\u{e000}'", "wouldn't see"),
        ] {
            let refused = read(&format!("import os\n{dressed}\n")).unwrap_err();
            assert!(refused.contains("line 2 has"), "{name}");
            assert!(refused.contains(why), "{name}");
        }
        let words = "print('\u{fc}ber 20\u{2103}, \u{2116} 5')\nx = '\u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}'\nprint('\u{5b9f}\u{884c}\u{ff01}')\n";
        assert_eq!(read(words).unwrap().look_alikes(), [2]);
        assert!(read("print(1)\n").unwrap().look_alikes().is_empty());
        // Letters that run right to left are among them.
        let copied = read("a = 1\ncopy('\u{5d0}', '\u{5d1}')\nprint('\u{633}')\n").unwrap();
        assert_eq!(copied.look_alikes(), [2, 3]);
    }

    /// A plain letter with an accent anyone sees may be in a word with plain
    /// ones, as Vietnamese and Romanian have it, and is one to look at all
    /// the same. One that's no such letter still makes no card.
    #[test]
    fn a_letter_with_an_accent_anyone_sees_is_marked_and_not_refused() {
        for letter in ('\u{1a0}'..='\u{1a1}')
            .chain('\u{1af}'..='\u{1b0}')
            .chain('\u{218}'..='\u{21b}')
            .chain('\u{1ea0}'..='\u{1ef9}')
        {
            let script = read(&format!("print(1)\nprint('t{letter}m')\n"));
            let at = u32::from(letter);
            assert!(script.is_ok(), "U+{at:04X} is refused");
            assert_eq!(script.unwrap().look_alikes(), [2], "U+{at:04X}");
        }
        for beside in [
            '\u{131}', '\u{19f}', '\u{1b1}', '\u{217}', '\u{21c}', '\u{1e9f}', '\u{1efa}',
        ] {
            let at = u32::from(beside);
            let script = read(&format!("t{beside}m = 1\n"));
            assert!(script.is_err(), "U+{at:04X} passes for a plain one");
        }
        let both = read("t\u{1ea1}\u{43e}m = 1\n");
        assert!(both.is_err(), "one hides another");
    }

    /// An East Asian letter in a word with plain letters or digits may pass
    /// for a sign, so it's one to look at, and never refused. Among its own,
    /// it isn't one.
    #[test]
    fn an_east_asian_letter_beside_plain_ones_is_one_to_look_at() {
        for (name, line) in [
            ("a long vowel's", "a\u{30fc}b = 1"),
            ("a syllable's", "x\u{30cb}1 = 1"),
            ("beside a digit", "print('2026\u{5e74}')"),
            ("a word that goes on", "print('Python\u{5b9f}\u{884c}')"),
            ("a raised dot", "a\u{30fb}b = 1"),
            ("a sound mark", "a\u{3099} = 1"),
            ("Korean", "a\u{1175} = 1"),
        ] {
            let script = read(&format!("print(1)\n{line}\n"));
            assert!(script.is_ok(), "{name}: refused");
            assert_eq!(script.unwrap().look_alikes(), [2], "{name}");
        }
        for apart in [
            "print('\u{5b9f}\u{884c}')",
            "x = '\u{30cb}\u{30e5}\u{30fc}\u{30b9}'",
            "print('\u{5b9f}\u{884c} 1')",
        ] {
            let lines = read(apart).unwrap().look_alikes();
            assert!(lines.is_empty(), "East Asian text by itself counts");
        }
    }

    /// Every letter there is counts, but for those that the module says
    /// don't: none is left out for not being on a list.
    #[test]
    fn every_other_letter_is_one_to_look_at() {
        let europes = ('\u{c0}'..='\u{17e}').filter(|c| *c != '\u{131}');
        assert!(!europes.clone().any(look_alike), "one of Europe's counts");
        assert!(!('\0'..='\u{7f}').any(look_alike), "a plain one counts");
        for c in ['\u{4e00}', '\u{3042}', '\u{30ab}', '\u{d55c}', '\u{1100}'] {
            assert!(!look_alike(c), "one that's East Asian counts");
        }
        let missed = ('\u{80}'..=char::MAX)
            .filter(|c| c.is_alphabetic() && !east_asian(*c) && !look_alike(*c))
            .find(|c| !europes.clone().any(|europes| europes == *c));
        assert_eq!(missed, None, "a letter is missed");
        // What Python takes in a name besides letters, and what it doesn't.
        for c in ['\u{300}', '\u{b7}', '\u{2054}', '\u{20dd}', '\u{fe20}'] {
            assert!(look_alike(c), "a part of a name is missed");
        }
        for c in ['\u{b0}', '\u{2014}', '\u{2019}', '\u{2103}', '\u{1f600}'] {
            assert!(!look_alike(c), "what's no letter counts");
        }
    }

    /// Bytes that are no text, and a file with nothing in it, make no card.
    #[test]
    fn a_file_that_is_no_text_is_refused() {
        let refused = ProposedScript::read("/workspace/a.py", vec![b'#', 0xff, b'\n']);
        assert!(refused.unwrap_err().ends_with("isn't UTF-8"));
        for empty in ["", "\n \n\t"] {
            assert!(read(empty).unwrap_err().ends_with("is empty"));
        }
    }
}
