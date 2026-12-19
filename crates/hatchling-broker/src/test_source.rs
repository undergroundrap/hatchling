//! What a test that reads this crate's source takes as shipped code.
#![allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: test modules across the crate read source through it"
)]

/// `source` without its plain `mod tests {` modules, whatever their name:
/// everything else is kept, any other test-only item among it, so nothing
/// that ships goes unread. (Cut at the
/// first `#[cfg(test)]`, a file with a test helper halfway was read only
/// that far.)
pub(crate) fn shipped(source: &str) -> String {
    let mut kept = String::new();
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        let module = |next: &&str| next.starts_with("mod ") && next.ends_with('{');
        if line == "#[cfg(test)]" && lines.peek().is_some_and(module) {
            // As rustfmt leaves it, a module ends at the next brace that
            // stands at the line's start.
            lines.by_ref().find(|line| *line == "}");
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

#[test]
fn shipped_code_past_a_test_helper_is_still_read() {
    let source = "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() {}\n#[cfg(test)]\nmod tests {\n    fn c() {\n    }\n}\nfn d() {}\n#[cfg(test)]\nmod more;\nfn e() {}\n";
    assert_eq!(
        shipped(source),
        "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() {}\nfn d() {}\n#[cfg(test)]\nmod more;\nfn e() {}\n"
    );
}
