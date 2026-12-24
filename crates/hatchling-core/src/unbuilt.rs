//! What a run changed that the Room can't build or run (#1452).
//!
//! The Room has Python, Node and a shell, and no compilers. An agent that
//! changes a file of Rust there can't build it or test it, and may say that
//! it works all the same. That it was changed is a fact that needs no
//! judging, so the agent keeps it and is told before its answer is taken, and
//! the broker keeps it and tells the owner whatever the answer says.
//!
//! It goes by the endings of files that were written or edited. A header, a
//! build file or a text is none of them: nobody would call it code to run. A
//! file changed by a program isn't known of. Nothing the run does after takes
//! one off: what became of a file can't be told from a command's words.
//!
//! Only the languages are kept, and never how many files: a program may have
//! changed more, so any number would read as all there were.

use std::collections::BTreeSet;

use crate::run_record::{Effect, RunRecord};

/// Languages none of the Room's programs can build or run, by the endings of
/// their files. An ending that others use too, as `.m` and `.fs` are, isn't
/// here: its language would be a guess.
const NEVER: [(&str, &str); 14] = [
    ("rs", "Rust"),
    ("go", "Go"),
    ("c", "C"),
    ("cc", "C++"),
    ("cpp", "C++"),
    ("cxx", "C++"),
    ("java", "Java"),
    ("cs", "C#"),
    ("kt", "Kotlin"),
    ("swift", "Swift"),
    ("scala", "Scala"),
    ("dart", "Dart"),
    ("rb", "Ruby"),
    ("php", "PHP"),
];

/// What the Room's Node runs only as far as it's plain JavaScript. It takes
/// the types out of `.ts` and leaves these alone, but a project may bring a
/// tool, itself of JavaScript, that turns them into what Node runs.
const ONLY_BUILT: [(&str, &str); 2] = [("jsx", "JSX"), ("tsx", "TSX")];

/// The file that says how a Swift package is built, though it ends as code.
const BUILD_FILE: &str = "Package.swift";

/// Languages that code was changed in, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Languages(BTreeSet<&'static str>);

impl Languages {
    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// All of them: `C++ and Rust`.
    #[must_use]
    pub fn all(&self) -> String {
        listed(self.0.iter(), "and")
    }

    /// One or the other: `C++ or Rust`.
    #[must_use]
    pub fn any(&self) -> String {
        listed(self.0.iter(), "or")
    }
}

/// The code a run changed that the Room can't run as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unbuilt {
    never: Languages,
    only_built: Languages,
}

impl Unbuilt {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            never: Languages(BTreeSet::new()),
            only_built: Languages(BTreeSet::new()),
        }
    }

    /// What `record` names that was changed: nothing of what it had no room
    /// for, or had withheld.
    #[must_use]
    pub fn of(record: &RunRecord) -> Self {
        let mut unbuilt = Self::new();
        for entry in &record.entries {
            if let Effect::RoomWrote { path, .. } | Effect::RoomEdited { path, .. } = &entry.effect
            {
                unbuilt.changed(path);
            }
        }
        unbuilt
    }

    /// Whether there is none to tell of.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.never.is_empty() && self.only_built.is_empty()
    }

    /// Notes that the file at `path` was changed, if it's such code.
    pub fn changed(&mut self, path: &str) {
        self.never.0.extend(language(path, &NEVER));
        self.only_built.0.extend(language(path, &ONLY_BUILT));
    }

    /// Notes what `others` has too.
    pub fn add(&mut self, others: &Self) {
        self.never.0.extend(&others.never.0);
        self.only_built.0.extend(&others.only_built.0);
    }

    /// What the Room can't build, run or test at all.
    #[must_use]
    pub const fn never(&self) -> &Languages {
        &self.never
    }

    /// What its Node can't run the syntax of, though it can what a tool of
    /// the project's own makes of it.
    #[must_use]
    pub const fn only_built(&self) -> &Languages {
        &self.only_built
    }

    /// All of it: `Go, Rust and TSX`.
    #[must_use]
    pub fn all(&self) -> String {
        listed(self.never.0.iter().chain(&self.only_built.0), "and")
    }
}

/// The language in `kinds` of the file at `path`, by its ending.
fn language(path: &str, kinds: &[(&str, &'static str)]) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    let (_, ending) = name.rsplit_once('.')?;
    let (_, language) = kinds.iter().find(|(one, _)| *one == ending)?;
    (name != BUILD_FILE).then_some(*language)
}

/// `names` as a sentence lists them, with `last` before the last.
fn listed<'a>(names: impl Iterator<Item = &'a &'static str>, last: &str) -> String {
    let names: Vec<&str> = names.copied().collect();
    match names.split_last() {
        Some((end, [])) => (*end).to_owned(),
        Some((end, before)) => format!("{} {last} {end}", before.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(paths: &[&str]) -> Unbuilt {
        let mut unbuilt = Unbuilt::new();
        for path in paths {
            unbuilt.changed(path);
        }
        unbuilt
    }

    /// Each ending is told of by its language, and by whether a project's own
    /// tool may make something of it that runs.
    #[test]
    fn each_language_goes_by_its_endings() {
        for (path, name) in [
            ("a.rs", "Rust"),
            ("a.go", "Go"),
            ("a.c", "C"),
            ("a.cc", "C++"),
            ("a.cpp", "C++"),
            ("a.cxx", "C++"),
            ("A.java", "Java"),
            ("a.cs", "C#"),
            ("a.kt", "Kotlin"),
            ("a.swift", "Swift"),
            ("a.scala", "Scala"),
            ("a.dart", "Dart"),
            ("a.rb", "Ruby"),
            ("a.php", "PHP"),
        ] {
            let one = of(&[path]);
            assert!(one.all() == name, "a file is told of by its language");
            assert!(!one.is_empty(), "one kind alone is something to tell");
            assert!(
                one.never().any() == name && one.only_built().is_empty(),
                "the Room can't run it at all"
            );
        }
        for (path, name) in [("a.jsx", "JSX"), ("a.tsx", "TSX")] {
            let one = of(&[path]);
            assert!(one.all() == name, "a file is told of by its kind");
            assert!(!one.is_empty(), "the other kind alone is, too");
            assert!(
                one.only_built().any() == name && one.never().is_empty(),
                "a project's own tool may make something of it that runs"
            );
        }
    }

    /// What the Room runs, and what nobody would call code to run, is none.
    #[test]
    fn what_runs_here_and_what_isnt_code_is_not_told() {
        for path in [
            "a.py",
            "a.js",
            "a.ts",
            "a.mts",
            "a.sh",
            "a.h",
            "a.hh",
            "a.hpp",
            "a.hxx",
            "Cargo.toml",
            "Cargo.lock",
            "go.mod",
            "CMakeLists.txt",
            "Makefile",
            "pom.xml",
            "build.gradle",
            "build.gradle.kts",
            "a.csproj",
            "x/Package.swift",
            "a.md",
            "a.txt",
            "a.json",
            "a.css",
            "a.html",
            "a.sql",
            "a.m",
            "rs",
            "x.rs/readme",
            "",
        ] {
            let one = of(&[path]);
            assert!(one.is_empty(), "it isn't code that can't be run here");
            assert!(one.all().is_empty(), "nothing is named for it");
        }
    }

    /// Each language is named once, however many files are of it, and what
    /// two runs changed is told of together.
    #[test]
    fn each_language_is_named_once() {
        let mut some = of(&["/w/a.rs", "/w/a.tsx", "/w/b.rs", "/w/a.cc", "/w/b.cpp"]);
        assert!(!some.is_empty(), "there is some");
        assert!(some.all() == "C++, Rust and TSX", "each is named once");
        assert!(some.never().all() == "C++ and Rust", "both are named");
        some.add(&of(&["/w/a.rs", "/w/a.go", "/w/a.jsx"]));
        some.add(&Unbuilt::new());
        assert!(
            some.all() == "C++, Go, Rust, JSX and TSX",
            "the other's are there too"
        );
        assert!(
            some.never().any() == "C++, Go or Rust",
            "what can't be run is named alone"
        );
        assert!(
            some.only_built().any() == "JSX or TSX",
            "and so is what a tool may build"
        );
    }

    /// A run's record names what it wrote and what it edited.
    #[test]
    fn a_record_says_what_was_changed() {
        let mut record = RunRecord::new("run-1");
        assert!(Unbuilt::of(&record).is_empty(), "it changed none");
        record.note(
            1,
            Effect::RoomWrote {
                path: String::from("/w/a.rs"),
                bytes: 1,
                replaced: false,
            },
        );
        record.note(
            2,
            Effect::RoomEdited {
                path: String::from("/w/a.go"),
                bytes: 1,
                replaced: 1,
            },
        );
        assert!(
            Unbuilt::of(&record).all() == "Go and Rust",
            "both are changes"
        );
    }
}
