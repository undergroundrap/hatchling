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
fn its_rules_for_what_it_depends_on_are_the_roots() {
    // Of these, only the root's list of licences is longer.
    for part in ["[bans]", "[sources]", "[licenses.private]"] {
        let root = section("../deny.toml", part);
        assert!(!root.is_empty(), "{part}");
        assert_eq!(section("deny.toml", part), root, "{part}");
    }
    let root = section("../deny.toml", "[licenses]");
    for licence in section("deny.toml", "[licenses]") {
        let more = licence.starts_with("\"Zlib\"");
        assert!(more || root.contains(&licence), "{licence}");
    }
}

/// The broker speaks to it in the pieces it speaks in.
#[test]
fn its_pieces_are_the_brokers() {
    let text = |path: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        std::fs::read_to_string(path).unwrap_or_default()
    };
    for file in ["wire.rs", "wire_tests.rs"] {
        let own = text(&format!("src/{file}"));
        assert!(own.len() > 500, "{file}");
        let brokers = text(&format!("../crates/hatchling-broker/src/speech/{file}"));
        assert!(own == brokers, "{file} isn't the broker's");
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
