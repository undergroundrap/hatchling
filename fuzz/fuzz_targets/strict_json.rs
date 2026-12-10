//! The strict reading every frame from a cell passes before it's read
//! (`hatchling-core/src/strict_json.rs`).
//!
//! Checked: no panic; what it passes is one JSON value with no key twice in
//! an object, and every number in it an integer within the safe range; and
//! a session request it passes serializes and reads back the same.
#![no_main]

use hatchling_core::SessionRequest;
use hatchling_core::action::MAX_SAFE_INTEGER;
use hatchling_core::strict_json;
use hatchling_fuzz::json_once;
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

/// Whether every number in `value` is an integer within the safe range.
fn safe_numbers(value: &Value) -> bool {
    match value {
        Value::Number(number) => number
            .as_i64()
            .is_some_and(|n| (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&n)),
        Value::Array(values) => values.iter().all(safe_numbers),
        Value::Object(fields) => fields.values().all(safe_numbers),
        Value::Null | Value::Bool(_) | Value::String(_) => true,
    }
}

fuzz_target!(|data: &[u8]| {
    let passed = strict_json::check(data).is_ok();
    assert_eq!(passed, strict_json::check(data).is_ok());
    if !passed {
        return;
    }
    assert!(json_once(data), "a value read two ways passed");
    let value: Value = serde_json::from_slice(data).expect("passed, so JSON");
    assert!(safe_numbers(&value), "a number past the safe range passed");
    if let Ok(request) = serde_json::from_slice::<SessionRequest>(data) {
        let again = serde_json::to_vec(&request).expect("serializes");
        assert!(strict_json::check(&again).is_ok(), "written back, refused");
        let read: SessionRequest = serde_json::from_slice(&again).expect("reads back");
        assert_eq!(read, request);
    }
});
