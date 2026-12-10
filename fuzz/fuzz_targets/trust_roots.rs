//! The trust-roots file (`hatchling-broker/src/trust_roots.rs`).
//!
//! Checked: no panic; read the same way twice; only the strict format
//! parses: UTF-8 whose first line is the header and whose last is `end`, a
//! previous key only beside a primary one, and never one key as both.
#![no_main]

use hatchling_broker::trust_roots::{TRUST_ROOTS_HEADER, TrustRoots};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let read = TrustRoots::parse(data);
    assert_eq!(read, TrustRoots::parse(data));
    let Ok(roots) = read else {
        return;
    };
    let text = std::str::from_utf8(data).expect("only UTF-8 parses");
    assert_eq!(text.split('\n').next(), Some(TRUST_ROOTS_HEADER));
    let body = text.strip_suffix('\n').unwrap_or(text);
    assert_eq!(body.rsplit('\n').next(), Some("end"), "{text:?}");
    let keys = roots.keys();
    let roles: Vec<&str> = keys.iter().map(|(role, _)| *role).collect();
    assert!(
        matches!(roles.as_slice(), [] | ["primary"] | ["primary", "previous"]),
        "{roles:?}"
    );
    if let [(_, primary), (_, previous)] = keys.as_slice() {
        assert_ne!(primary, previous, "one key as both");
    }
});
