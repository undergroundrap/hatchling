//! A script the agent proposes for a schedule, as its owner is shown it
//! (WO-079).
//!
//! The broker takes the file out of the agent's computer once. That one copy
//! is checked here, shown on the card, hashed, sealed with the schedule on a
//! yes, and run. A character that isn't seen, or that puts what's around it
//! in another order, makes no card: the owner would approve something other
//! than what they read.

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
            if let Some(c) = line.chars().find(|c| unshown(*c)) {
                return Err(format!(
                    "{WANTED}, and line {number} has a character the owner wouldn't see, U+{:04X}: take it out, or write it as an escape",
                    u32::from(c)
                ));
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
}

/// Whether `c`, in a line of a script, isn't shown as itself: a control
/// character but the tab, a separator of lines that isn't the end of one, or
/// one that's drawn as nothing or turns the reading direction.
fn unshown(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c, '\u{2028}' | '\u{2029}')
        || hatchling_memory::recall_index::hidden(c)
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
