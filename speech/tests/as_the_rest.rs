//! A workspace of its own keeps the rules of the one beside it: they're written
//! twice, so this holds the two the same.

use std::path::Path;

/// The lines of `section` in the Cargo.toml at `path`, under the speech
/// workspace's directory, without its notes. None, if it can't be read.
fn section(path: &str, section: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != section)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(String::from)
        .collect()
}

#[test]
fn its_lints_are_the_roots() {
    for tool in ["rust", "clippy"] {
        let root = section("../Cargo.toml", &format!("[workspace.lints.{tool}]"));
        assert!(root.len() > 3, "{tool}: {root:?}");
        assert_eq!(section("Cargo.toml", &format!("[lints.{tool}]")), root);
    }
}

#[test]
fn its_version_and_author_are_the_roots() {
    let root = section("../Cargo.toml", "[workspace.package]");
    let own = section("Cargo.toml", "[package]");
    for field in ["version", "edition", "license", "authors", "repository"] {
        let of = |lines: &[String]| {
            let start = format!("{field} = ");
            lines.iter().find(|line| line.starts_with(&start)).cloned()
        };
        assert!(of(&root).is_some(), "{field}");
        assert_eq!(of(&own), of(&root));
    }
}
