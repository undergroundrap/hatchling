//! What the limits' check finds, and what it lets by.

use std::path::PathBuf;

use super::*;

/// A tree of crates, removed when it's over.
struct Tree(PathBuf);

impl Tree {
    /// The crates `one` and `two`, with these files of `crates/` in them.
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "hatchling-dev-limits-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let tree = Self(root);
        for of in ["one", "two"] {
            let manifest = format!("[package]\nname = \"hatchling-{of}\"\n");
            tree.write(&format!("{of}/Cargo.toml"), &manifest);
        }
        for (path, text) in files {
            tree.write(path, text);
        }
        tree
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join("crates").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// What's found, by its words.
    fn found(&self) -> Vec<String> {
        let findings = run(&self.0).unwrap();
        findings.into_iter().map(|found| found.message).collect()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What's found of a tree whose crate `one` has `text` alone.
fn found_in(name: &str, text: &str) -> Vec<String> {
    Tree::new(name, &[("one/src/a.rs", text)]).found()
}

const FREE: &str = "crates/hatchling-dev/limits.txt";

#[test]
fn a_limit_tied_to_nothing_is_found_where_it_stands() {
    let text = "/// Words.\npub const MAX_BYTES: usize = 16\n    * 1024;\nconst SHOWN_CHARS: u32 = 9; // so\n";
    let found = found_in("untied", text);
    let [first, second] = found.as_slice() else {
        unreachable!("two limits, and these were found: {found:?}");
    };
    assert_eq!(
        *first,
        format!(
            "crates/one/src/a.rs:2: MAX_BYTES = 16 * 1024 is a size limit tied to nothing: {WAYS}"
        )
    );
    assert!(
        second.starts_with("crates/one/src/a.rs:4: SHOWN_CHARS = 9 is a size limit"),
        "{second}"
    );
}

#[test]
fn a_limit_in_a_module_is_found_too() {
    let text = "mod sent {\n    const MAX_BYTES: usize = 4;\n}";
    let found = found_in("in-a-module", text);
    assert_eq!(found.len(), 1, "{found:?}");
}

#[test]
fn a_list_that_cant_be_read_is_an_error() {
    let tree = Tree::new("unreadable-list", &[("one/src/a.rs", "fn one() {}")]);
    assert!(run(&tree.0).unwrap().is_empty(), "no list is an empty one");
    std::fs::create_dir_all(tree.0.join(LIST)).unwrap();
    assert!(matches!(run(&tree.0), Err(crate::Error::Io(_))));
}

#[test]
fn what_is_no_size_limit_or_a_tests_own_is_let_by() {
    for text in [
        "const MAX_ITEMS: usize = 4;",
        "const HEAD_BYTES: &[u8] = b\"x\";",
        "const BYTES_A_SECOND: f64 = 2.0;",
        "#[cfg(test)]\nmod tests {\n    const MAX_BYTES: usize = 4;\n}",
        "#[cfg(test)]\nconst MAX_BYTES: usize = 4;",
        "#[test]\nfn one() {\n    const MAX_BYTES: usize = 4;\n}",
        "#[cfg(test)]\nimpl One {\n    const MAX_BYTES: usize = 4;\n}",
        "impl One {\n    #[cfg(test)]\n    const MAX_BYTES: usize = 4;\n}",
    ] {
        assert_eq!(found_in("others", text), Vec::<String>::new(), "{text}");
    }
    let text = "const MAX_BYTES: usize = 4;";
    let tree = Tree::new(
        "tests-files",
        &[
            ("one/src/tests.rs", text),
            ("one/src/a_tests.rs", text),
            ("one/tests/a.rs", text),
        ],
    );
    assert_eq!(tree.found(), Vec::<String>::new());
    // Within a function or an `impl`, it's as much a limit.
    for text in [
        "fn one() {\n    const MAX_BYTES: u64 = 4;\n}",
        "impl One {\n    const MAX_BYTES: u16 = 4;\n}",
    ] {
        assert_eq!(found_in("inside", text).len(), 1, "{text}");
    }
}

#[test]
fn a_limit_is_tied_by_what_stands_there() {
    for text in [
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(MAX_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(fits(json(MAX_BYTES), 9), \"so\");",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(9 >= 2 * MAX_BYTES);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(1 < 2 && MAX_BYTES <= 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(carried::fits(1, 2 * MAX_BYTES, 9));",
        "const MAX_BYTES: usize = 4;\nconst _: () = {\n    assert!(1 < 2);\n    assert!(MAX_BYTES < 9);\n};",
        "impl One {\n    const MAX_BYTES: usize = 4;\n}\nconst _: () = assert!(One::MAX_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!((MAX_BYTES <= 9) && (1 < 2));",
        "const MAX_BYTES: usize = crate::b::MOST_BYTES / 2;",
        "/// Words.\n// only-read: a file of the owner's.\n#[allow(x)]\nconst MAX_BYTES: usize = 4;",
        "// carried-by: the_longest_goes, as it's sent\nconst MAX_BYTES: usize = 4;\nfn the_longest_goes() {}",
        "// carried-by: `the_longest_goes`\nconst MAX_BYTES: usize = 4;\nfn the_longest_goes() {}",
    ] {
        assert_eq!(found_in("tied", text), Vec::<String>::new(), "{text}");
    }
    for text in [
        // Nothing is said after it, or it's another's, or it isn't asserted,
        // or it's what another is held to.
        "// only-read:\nconst MAX_BYTES: usize = 4;",
        "// only-read: so\n\nconst MAX_BYTES: usize = 4;",
        "// only-read: so\nconst MAX_ITEMS: usize = 4;\nconst MAX_BYTES: usize = 4;",
        "const MAX_BYTES: usize = 4;\nconst _: () = check(MAX_BYTES);",
        "const MAX_BYTES: usize = 4;\nconst _: () = debug_assert!(MAX_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(true, \"{}\", MAX_BYTES);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(OTHER_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(crate::b::MAX_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(One::MOST_BYTES < 9);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(MAX_BYTES > 0);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(1 <= MAX_BYTES);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(fits(1, 2, MAX_BYTES));",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(MAX_BYTES != 5);",
        "const MAX_BYTES: usize = 4;\nconst _: () = assert!(holds(MAX_BYTES, 9));",
        "const MAX_BYTES: usize = 4;\n#[cfg(test)]\nconst _: () = assert!(MAX_BYTES < 9);",
    ] {
        assert_eq!(found_in("not-tied", text).len(), 1, "{text}");
    }
}

#[test]
fn a_test_said_to_carry_it_is_there() {
    let text = "// carried-by: the_longest_goes\nconst MAX_BYTES: usize = 4;";
    assert_eq!(
        found_in("no-test", text),
        [
            "crates/one/src/a.rs:2: MAX_BYTES says it's carried by `the_longest_goes`, and nothing has that name"
        ]
    );
    let tree = Tree::new(
        "test-elsewhere",
        &[
            ("one/src/a.rs", text),
            ("two/tests/b.rs", "#[test]\nfn the_longest_goes() {}"),
        ],
    );
    assert_eq!(tree.found(), Vec::<String>::new());
}

/// An assertion holds the limits of its own file: one of that name somewhere
/// else isn't known to be the one it means.
#[test]
fn an_assertion_ties_a_limit_of_its_own_file_alone() {
    let limit = "pub const MAX_BYTES: usize = 4;";
    let how = "use crate::a::MAX_BYTES;\nconst _: () = assert!(MAX_BYTES < 9);";
    let tree = Tree::new("apart", &[("one/src/a.rs", limit), ("one/src/b.rs", how)]);
    assert_eq!(tree.found().len(), 1);
}

#[test]
fn a_listed_limit_keeps_its_value_or_is_tied() {
    let list = format!("../{FREE}");
    let line = "crates/one/src/a.rs MAX_BYTES = 16 * 1024\n";
    let with =
        |name: &str, text: &str| Tree::new(name, &[("one/src/a.rs", text), (&list, line)]).found();
    assert_eq!(
        with("kept", "const MAX_BYTES: usize = 16 * 1024;"),
        Vec::<String>::new()
    );
    assert_eq!(
        with("raised", "const MAX_BYTES: usize = 32 * 1024;"),
        [format!(
            "crates/one/src/a.rs:1: MAX_BYTES was 16 * 1024 and is 32 * 1024: {WAYS}, and take its line out of {FREE}"
        )]
    );
    let over = [format!(
        "{FREE} names `crates/one/src/a.rs MAX_BYTES`, which is tied now, or gone: take its line out"
    )];
    assert_eq!(with("gone", "const OTHER: usize = 1;"), over);
    assert_eq!(
        with(
            "tied-now",
            "// only-read: a file.\nconst MAX_BYTES: usize = 16 * 1024;"
        ),
        over
    );
}

#[test]
fn a_source_that_isnt_rust_is_an_error() {
    let tree = Tree::new("not-rust", &[("one/src/a.rs", "const MAX_BYTES fn (")]);
    assert!(run(&tree.0).is_err());
}
