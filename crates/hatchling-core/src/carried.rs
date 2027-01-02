//! What a size limit comes to once it's sent, and whether that fits what
//! carries it (#1602).
//!
//! A limit on what's said and the limit of the frame that says it are two
//! numbers, often in two crates. Raise the first alone, and the longest
//! thing allowed can no longer be sent. So a limit is tied to its carrier
//! right where it stands, as the crate is built:
//!
//! ```
//! use hatchling_core::MAX_FRAME_BYTES;
//! use hatchling_core::carried::{base64, fits};
//!
//! const PART_BYTES: usize = 32 * 1024;
//! const _: () = assert!(fits(base64(PART_BYTES), 1024, MAX_FRAME_BYTES));
//! ```
//!
//! An assertion is for what fits at its worst. Text JSON may make six times
//! as long often doesn't: that is measured as it's sent
//! ([`fits_one_frame`](crate::fits_one_frame)), and refused or cut in words.

/// The most `bytes` of text take as a JSON string.
///
/// A control character, one byte, is written in six, and the string has two
/// quotes. No character takes more than six, so it's also the most that many
/// characters take.
#[must_use]
pub const fn json(bytes: usize) -> usize {
    bytes.saturating_mul(6).saturating_add(2)
}

/// What `bytes` take as base64, its padding included.
#[must_use]
pub const fn base64(bytes: usize) -> usize {
    bytes.div_ceil(3).saturating_mul(4)
}

/// Whether what takes `sent` bytes as it's sent, with at most `around` bytes
/// of message around it, fits a carrier of `carrier` bytes.
#[must_use]
pub const fn fits(sent: usize, around: usize, carrier: usize) -> bool {
    sent.saturating_add(around) <= carrier
}

/// The most a message has around what it carries, where that's its tag, its
/// fields' names, ids, numbers and a name or two.
#[allow(
    dead_code,
    reason = "Rust 1.85 doesn't count a use in `const _` as one"
)]
pub(crate) const AROUND: usize = 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_FRAME_BYTES, MAX_SECRET_BYTES};

    /// `json` is what the longest escape makes of that many bytes, and of
    /// that many characters, and no character makes it longer.
    #[test]
    fn json_is_the_most_text_takes() {
        let taken = |text: &str| serde_json::to_string(text).unwrap().len();
        for count in [0, 1, 7, 1000] {
            assert_eq!(taken(&"\u{1}".repeat(count)), json(count));
            for letter in ["x", "\"", "\n", "\u{7f}", "\u{4e2d}", "\u{1f600}"] {
                let text = letter.repeat(count);
                assert!(taken(&text) <= json(count), "{letter:?} {count} characters");
                assert!(taken(&text) <= json(text.len()), "{letter:?} {count}");
            }
        }
    }

    /// `base64` is what the codec writes, its padding included.
    #[test]
    fn base64_is_what_the_codec_writes() {
        for count in [0, 1, 2, 3, 4, 255, MAX_SECRET_BYTES] {
            let written = crate::encode_secret(&vec![0xAB; count]).len();
            assert_eq!(written, base64(count), "{count} bytes");
        }
    }

    /// What fills its carrier fits, and one byte more doesn't.
    #[test]
    fn what_fills_its_carrier_fits_and_no_more() {
        assert!(fits(60, 4, 64));
        assert!(!fits(61, 4, 64));
        assert!(!fits(60, 5, 64));
        assert!(fits(0, 0, 0));
        // A sum too large to hold is too large to send.
        assert!(!fits(usize::MAX, 1, 64));
        assert!(!fits(json(usize::MAX), 0, 64));
        assert!(!fits(base64(usize::MAX), 0, 64));
    }

    /// The parts the app is sent, and sends: their limits are in the types
    /// its messages have, so they're held here rather than where they stand.
    #[test]
    fn a_part_the_app_is_sent_fits_a_frame() {
        for part in [
            crate::ui::FILE_IN_PART_BYTES,
            crate::ui::TRACE_PART_BYTES,
            crate::ui::CALL_SOUND_BYTES,
        ] {
            let part = usize::try_from(part).unwrap();
            assert!(fits(base64(part), AROUND, MAX_FRAME_BYTES), "{part} bytes");
        }
    }
}
