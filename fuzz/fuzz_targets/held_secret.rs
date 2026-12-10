//! The output gate's held-secret matcher (`hatchling-broker/src/output_gate.rs`):
//! the input's first byte is the secret's length, its second the form the
//! secret is written in, the secret follows, and the rest is the text it's
//! written into, at a place the text chooses.
//!
//! Checked: no panic; a held secret written anywhere in a text is found in
//! each form the gate promises: as it is, as hex (lower, upper, or upper
//! with colons), with each byte `%`-escaped, as base64 or URL-safe base64,
//! and, when its letters and digits are long enough to tell apart from
//! words, with punctuation between its characters.
#![no_main]

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use hatchling_broker::output_gate::fuzz_holds_secret;
use libfuzzer_sys::fuzz_target;
use zeroize::Zeroizing;

/// The shortest secret looked for: shorter ones are refused when held.
const SHORTEST: usize = 8;

/// The shortest a secret's letters and digits are for its punctuated form
/// to be looked for (`MIN_BLOCK_CHARS`).
const BLOCK: usize = 8;

/// `secret` written in the form `form` names, or none when that form isn't
/// one the gate promises for it.
fn written_as(secret: &str, form: u8) -> Option<String> {
    let bytes = secret.as_bytes();
    let hex = |upper: bool, between: &str| {
        bytes
            .iter()
            .map(|byte| {
                if upper {
                    format!("{byte:02X}")
                } else {
                    format!("{byte:02x}")
                }
            })
            .collect::<Vec<_>>()
            .join(between)
    };
    Some(match form % 8 {
        0 => secret.to_owned(),
        1 => hex(false, ""),
        2 => hex(true, ""),
        3 => hex(true, ":"),
        4 => bytes.iter().map(|byte| format!("%{byte:02X}")).collect(),
        5 => STANDARD_NO_PAD.encode(bytes),
        6 => URL_SAFE_NO_PAD.encode(bytes),
        _ => {
            let letters = secret
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .count();
            if letters < BLOCK {
                return None;
            }
            secret
                .chars()
                .map(String::from)
                .collect::<Vec<_>>()
                .join("-")
        }
    })
}

fuzz_target!(|data: &[u8]| {
    let [length, form, rest @ ..] = data else {
        return;
    };
    let length = SHORTEST + usize::from(length % 56);
    let Some((secret, text)) = rest.split_at_checked(length) else {
        return;
    };
    let (Ok(secret), Ok(text)) = (std::str::from_utf8(secret), std::str::from_utf8(text)) else {
        return;
    };
    let Some(shown) = written_as(secret, *form) else {
        return;
    };
    // Where in the text it's written: a place its first bytes name.
    let at = text
        .bytes()
        .take(2)
        .fold(0usize, |at, byte| at * 256 + usize::from(byte))
        % (text.len() + 1);
    let at = (0..=at)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    let written = format!("{}{shown}{}", &text[..at], &text[at..]);
    let held = [Zeroizing::new(secret.as_bytes().to_vec())];
    assert!(
        fuzz_holds_secret(&written, &held),
        "a held secret written in form {} wasn't found",
        form % 8
    );
});
