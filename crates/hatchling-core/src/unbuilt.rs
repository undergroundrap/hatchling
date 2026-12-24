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
//! one off: what became of a file can't be told from a command's words, so
//! what's said is only that it was written or changed.

use crate::run_record::{Effect, RunRecord, plain};

/// The most files of each kind that are told apart.
pub const MAX_FILES: usize = 256;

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

/// Files of one kind that were changed, each once, with its language.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    files: Vec<(String, &'static str)>,
    more: bool,
}

impl Files {
    /// None.
    const fn new() -> Self {
        Self {
            files: Vec::new(),
            more: false,
        }
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Keeps the file at `path`, once.
    fn keep(&mut self, path: &str, language: &'static str) {
        if self.files.iter().any(|(kept, _)| kept == path) {
            return;
        }
        if self.files.len() < MAX_FILES {
            self.files.push((path.to_owned(), language));
        } else {
            self.more = true;
        }
    }

    /// Keeps those of `others` too.
    fn add(&mut self, others: &Self) {
        for (path, language) in &others.files {
            self.keep(path, language);
        }
        self.more |= others.more;
    }

    /// The files, counted by language: `2 Rust files and 1 C++ file`. At
    /// least that many once there are more than are known apart.
    #[must_use]
    pub fn counted(&self) -> String {
        counted(&[self])
    }

    /// Their languages, one or the other: `Rust or C++`.
    #[must_use]
    pub fn languages(&self) -> String {
        listed(&self.each(), "or")
    }

    /// Their languages, each once, in the order they came.
    fn each(&self) -> Vec<&'static str> {
        let mut each = Vec::new();
        for (_, language) in &self.files {
            if !each.contains(language) {
                each.push(*language);
            }
        }
        each
    }
}

/// The files a run changed that the Room can't run as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unbuilt {
    never: Files,
    only_built: Files,
}

impl Unbuilt {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            never: Files::new(),
            only_built: Files::new(),
        }
    }

    /// Those that `records` say were changed: at least that many when one
    /// had no room for all that was.
    #[must_use]
    pub fn of(records: &[RunRecord]) -> Self {
        let mut unbuilt = Self::new();
        for record in records {
            for entry in &record.entries {
                if let Effect::RoomWrote { path, .. } | Effect::RoomEdited { path, .. } =
                    &entry.effect
                {
                    unbuilt.changed(path);
                }
            }
            let uncounted = ["room_wrote", "room_edited"];
            if uncounted.iter().any(|kind| record.more.contains_key(*kind)) {
                unbuilt.never.more = true;
                unbuilt.only_built.more = true;
            }
        }
        unbuilt
    }

    /// Whether there are none to tell of.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.never.is_empty() && self.only_built.is_empty()
    }

    /// Notes that the file at `path` was changed, if it's one of those.
    pub fn changed(&mut self, path: &str) {
        let root = if path.starts_with('/') { "/" } else { "" };
        let whole = format!("{root}{}", plain(path));
        if let Some(language) = language(path, &NEVER) {
            self.never.keep(&whole, language);
        } else if let Some(language) = language(path, &ONLY_BUILT) {
            self.only_built.keep(&whole, language);
        }
    }

    /// Notes those of `others` too: one in both counts once.
    pub fn add(&mut self, others: &Self) {
        self.never.add(&others.never);
        self.only_built.add(&others.only_built);
    }

    /// Those that the Room can't build, run or test at all.
    #[must_use]
    pub const fn never(&self) -> &Files {
        &self.never
    }

    /// Those whose own syntax its Node can't run, though it can what a tool
    /// of the project's own makes of them.
    #[must_use]
    pub const fn only_built(&self) -> &Files {
        &self.only_built
    }

    /// All of them, as [`Files::counted`] counts them.
    #[must_use]
    pub fn counted(&self) -> String {
        counted(&[&self.never, &self.only_built])
    }
}

/// The language in `kinds` of the file at `path`, by its ending.
fn language(path: &str, kinds: &[(&str, &'static str)]) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    let (_, ending) = name.rsplit_once('.')?;
    let (_, language) = kinds.iter().find(|(one, _)| *one == ending)?;
    (name != BUILD_FILE).then_some(*language)
}

/// The files in `lists`, counted by language.
fn counted(lists: &[&Files]) -> String {
    let least = lists.iter().any(|list| list.more && !list.is_empty());
    let least = if least { "at least " } else { "" };
    let mut counts = Vec::new();
    for list in lists {
        for language in list.each() {
            let many = list.files.iter().filter(|(_, one)| *one == language);
            let many = many.count();
            let files = if many == 1 { "file" } else { "files" };
            counts.push(format!("{many} {language} {files}"));
        }
    }
    format!("{least}{}", listed(&counts, "and"))
}

/// `words` as a sentence lists them, with `last` before the last.
fn listed<T: AsRef<str>>(words: &[T], last: &str) -> String {
    let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
    match words.split_last() {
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
            assert!(
                one.counted() == format!("1 {name} file"),
                "a file is told of by its language"
            );
            assert!(
                one.never().languages() == name && one.only_built().is_empty(),
                "the Room can't run it at all"
            );
        }
        for (path, name) in [("a.jsx", "JSX"), ("a.tsx", "TSX")] {
            let one = of(&[path]);
            assert!(
                one.counted() == format!("1 {name} file"),
                "a file is told of by its kind"
            );
            assert!(
                one.only_built().languages() == name && one.never().is_empty(),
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
            assert!(one.counted().is_empty(), "nothing is named for it");
        }
    }

    /// A file counts once, however its path is put, and each language once.
    #[test]
    fn files_are_counted_by_language() {
        let some = of(&[
            "/w/a.rs",
            "/w/x/../a.rs",
            "/w/a.tsx",
            "/w/a.c",
            "/w/a.cc",
            "/w/b.rs",
            "/w/b.cpp",
            "/w/a.jsx",
            "w/a.rs",
        ]);
        assert!(!some.is_empty(), "there are some");
        assert!(
            some.counted() == "3 Rust files, 1 C file, 2 C++ files, 1 TSX file and 1 JSX file",
            "each language is counted once"
        );
        assert!(
            some.never().counted() == "3 Rust files, 1 C file and 2 C++ files",
            "those that can't be run are counted alone"
        );
        assert!(
            some.never().languages() == "Rust, C or C++",
            "those that can't be run are named"
        );
        assert!(
            some.only_built().languages() == "TSX or JSX",
            "those that a tool may build are named"
        );
    }

    /// Those of two runs are added up, one changed in both counted once.
    #[test]
    fn two_runs_are_added_up() {
        let mut both = of(&["/w/a.rs", "/w/a.tsx"]);
        both.add(&of(&["/w/./a.rs", "/w/b.rs", "/w/a.tsx", "/w/b.go"]));
        assert!(
            both.counted() == "2 Rust files, 1 Go file and 1 TSX file",
            "one changed in both counts once"
        );
        both.add(&Unbuilt::new());
        assert!(
            both.counted() == "2 Rust files, 1 Go file and 1 TSX file",
            "none adds none"
        );
    }

    /// Past what is told apart it says there are at least that many.
    #[test]
    fn more_than_are_told_apart_is_said() {
        let mut many = Unbuilt::new();
        for n in 0..MAX_FILES {
            many.changed(&format!("{n}.rs"));
        }
        many.changed("0.rs");
        many.changed("a.md");
        many.changed("a.tsx");
        assert!(
            many.counted() == "256 Rust files and 1 TSX file",
            "all are told apart"
        );
        many.changed("a.rs");
        assert!(
            many.never().counted() == "at least 256 Rust files",
            "there is one more"
        );
        assert!(
            many.only_built().counted() == "1 TSX file",
            "of the other kind there isn't"
        );
        // None are past the bound here: that there are more is theirs to say.
        let mut sum = of(&["0.rs"]);
        sum.add(&many);
        assert!(
            sum.counted() == "at least 256 Rust files and 1 TSX file",
            "it's said of the sum too"
        );
    }

    /// Runs' records name what they had room for, and say when they hadn't.
    #[test]
    fn records_say_what_was_changed() {
        let wrote = |path: &str| Effect::RoomWrote {
            path: path.to_owned(),
            bytes: 1,
            replaced: false,
        };
        let mut first = RunRecord::new("run-1");
        first.note(1, wrote("/w/a.rs"));
        first.note(2, wrote("/w/a.md"));
        let mut second = RunRecord::new("run-2");
        second.note(
            1,
            Effect::RoomEdited {
                path: String::from("/w/a.rs"),
                bytes: 1,
                replaced: 1,
            },
        );
        second.note(2, wrote("/w/b.rs"));
        second.note(
            3,
            Effect::RoomEdited {
                path: String::from("/w/c.rs"),
                bytes: 1,
                replaced: 1,
            },
        );
        assert!(Unbuilt::of(&[]).is_empty(), "no run changed none");
        let mut both = [first, second];
        assert!(
            Unbuilt::of(&both).counted() == "3 Rust files",
            "what each wrote or edited counts once"
        );
        if let Some(second) = both.last_mut() {
            second.more.insert(String::from("refused"), 1);
        }
        assert!(
            Unbuilt::of(&both).counted() == "3 Rust files",
            "what was refused changed no file"
        );
        if let Some(second) = both.last_mut() {
            second.more.insert(String::from("room_edited"), 1);
        }
        assert!(
            Unbuilt::of(&both).counted() == "at least 3 Rust files",
            "one it had no room for may be another"
        );
    }
}
