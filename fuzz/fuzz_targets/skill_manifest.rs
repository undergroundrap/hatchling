//! A skill's manifest (`hatchling-skill/src/manifest.rs`), as a package
//! carries it.
//!
//! Checked: no panic; what parses either validates or is refused, read the
//! same way twice; what parses writes out and reads back to the same
//! signed bytes and signature, so a signature checked once holds the next
//! time it's read.
#![no_main]

use hatchling_skill::SignedManifest;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(read) = SignedManifest::from_json(data) else {
        return;
    };
    let valid = read.manifest.validate().is_ok();
    let written = read.to_json().expect("a manifest that parses writes out");
    let again = SignedManifest::from_json(&written).expect("a manifest written parses");
    assert_eq!(valid, again.manifest.validate().is_ok());
    assert_eq!(read.signature, again.signature);
    assert_eq!(
        read.manifest.canonical_bytes().ok(),
        again.manifest.canonical_bytes().ok(),
        "the signed bytes change across a round trip"
    );
});
