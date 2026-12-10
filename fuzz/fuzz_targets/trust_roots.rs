//! The trust-roots file (`hatchling-broker/src/trust_roots.rs`).
//!
//! Checked: no panic; read the same way twice; only the strict format
//! parses: UTF-8 whose first line is the header, and at most a primary key
//! and a previous one.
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
    let keys = roots.keys();
    assert!(keys.len() <= 2, "{keys:?}");
});
