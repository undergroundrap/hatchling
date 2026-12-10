//! The output gate's held-secret matcher (`hatchling-broker/src/output_gate.rs`):
//! the input's first byte is the secret's length, the secret follows, and
//! the rest is the text it's written into, at a place the text chooses.
//!
//! Checked: no panic; a held secret written anywhere in a text, as it is,
//! is found.
#![no_main]

use hatchling_broker::output_gate::fuzz_holds_secret;
use libfuzzer_sys::fuzz_target;
use zeroize::Zeroizing;

/// The shortest secret looked for: shorter ones are refused when held.
const SHORTEST: usize = 8;

fuzz_target!(|data: &[u8]| {
    let Some((&length, rest)) = data.split_first() else {
        return;
    };
    let length = SHORTEST + usize::from(length % 56);
    let Some((secret, text)) = rest.split_at_checked(length) else {
        return;
    };
    let (Ok(secret), Ok(text)) = (std::str::from_utf8(secret), std::str::from_utf8(text)) else {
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
    let written = format!("{}{secret}{}", &text[..at], &text[at..]);
    let held = [Zeroizing::new(secret.as_bytes().to_vec())];
    assert!(
        fuzz_holds_secret(&written, &held),
        "a held secret written as it is wasn't found"
    );
});
