//! The egress request policy (`hatchling-egress/src/policy.rs`): a request's
//! destination, method and path on the input's first three lines, its body
//! after.
//!
//! Checked: no panic; each check reads a request the same way twice; and a
//! body a check allows is one JSON value with no key twice, so the server
//! reads the request the policy read: the harness's and a relayed one's,
//! and a model call's to a server on this machine.
#![no_main]

use hatchling_egress::policy;
use hatchling_fuzz::{json_once, lines};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let ([destination, method, path], body) = lines::<3>(data);
    let sent = policy::check(&destination, &method, &path, body);
    assert_eq!(sent, policy::check(&destination, &method, &path, body));
    let local = policy::check_local(&method, &path, body);
    assert_eq!(local, policy::check_local(&method, &path, body));
    let harness = policy::check_body(body);
    assert_eq!(harness, policy::check_body(body));
    let relayed = policy::check_local_body(body);
    assert_eq!(relayed, policy::check_local_body(body));
    // A POST the local check allows is a model call: its body was read.
    let local_call = local.is_ok() && method == "POST";
    if !body.is_empty() && (harness.is_ok() || relayed.is_ok() || local_call) {
        assert!(json_once(body), "an allowed body is read two ways");
    }
});
