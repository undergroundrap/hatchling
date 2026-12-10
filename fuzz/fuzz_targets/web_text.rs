//! A web page read as text (`hatchling-egress/src/web.rs`, `html_text`).
//!
//! Checked: no panic, and no hang (libFuzzer's `-timeout`); read the same
//! way twice; the text is never longer than the page, so a page's size
//! bounds what the agent is given.
#![no_main]

use hatchling_egress::web::html_text;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let page = String::from_utf8_lossy(data);
    let text = html_text(&page);
    assert_eq!(text, html_text(&page));
    assert!(
        text.len() <= page.len(),
        "{} bytes of text from {}",
        text.len(),
        page.len()
    );
});
