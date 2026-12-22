//! What the agent changed and hasn't run since (#917).
//!
//! An agent runs its tests, edits once more, and says that they pass. They
//! did, on files that aren't there any more. The order of what it did is a
//! fact that needs no judging, so it's kept here: an answer given with a
//! script changed after the last program ran is held once, and the model is
//! told which.
//!
//! It says that nothing ran, never that something was tested: any program
//! that might have used the files counts as one that did. Only what looks at
//! them, such as `cat` or `git diff`, doesn't. A script changed by a program
//! isn't known of, and nor are files this computer can't run.

use std::sync::{Mutex, PoisonError};

/// How many files are named.
const MOST: usize = 5;

/// The endings of the files this computer can run.
const SCRIPTS: [&str; 9] = ["bash", "cjs", "js", "jsx", "mjs", "py", "sh", "ts", "tsx"];

/// The programs that only look at files, or keep them.
const LOOKS: [&str; 24] = [
    "awk", "cat", "cd", "chmod", "cmp", "cp", "diff", "echo", "file", "find", "git", "grep",
    "head", "ls", "mkdir", "mv", "pwd", "rg", "rm", "sed", "stat", "tail", "tree", "wc",
];

/// The scripts a run changed since a program last ran.
#[derive(Debug, Default)]
pub struct Unrun(Mutex<Vec<String>>);

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Notes that the file at `path` was changed, if it's one that runs.
    pub fn changed(&self, path: &str) {
        let runs = path
            .rsplit_once('.')
            .is_some_and(|(_, ending)| SCRIPTS.contains(&ending));
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if runs && !files.iter().any(|file| file == path) {
            files.push(path.to_owned());
        }
    }

    /// Notes that the program `argv` was started. What was changed before
    /// it has been run, unless it only looks.
    pub fn started(&self, argv: &[String]) {
        if !only_looks(argv) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }

    /// What a model that answers now is told; `None` when nothing it
    /// changed is left unrun.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let files = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let named = files
            .iter()
            .take(MOST)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let more = match files.len().saturating_sub(MOST) {
            0 if files.is_empty() => return None,
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Some(format!(
            "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. No program has run since you changed {named}{more}: what you ran before that ran on other files than the ones you leave. Run what you changed, or the tests that use it, and read what comes out. If something is wrong, fix it and run it again. If it can't be run here, or the owner asked you not to run it, say in your answer that it wasn't run. Then give your answer again, whole, and don't mention this check."
        ))
    }
}

/// Whether the program `argv` only looks at files. A shell's line does when
/// each of its commands does.
fn only_looks(argv: &[String]) -> bool {
    let looks = |program: &str| {
        let name = program.rsplit('/').next().unwrap_or(program);
        LOOKS.contains(&name)
    };
    let shell = |program: &str| matches!(program.rsplit('/').next(), Some("sh" | "bash"));
    match argv {
        [program, flag, line, ..]
            if shell(program) && flag.starts_with('-') && flag.ends_with('c') =>
        {
            line.split(['\n', ';', '|', '&'])
                .filter_map(|command| command.split_whitespace().next())
                .all(looks)
        }
        [program, ..] => looks(program),
        [] => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// A script changed after the last program ran is told of, by name.
    #[test]
    fn what_was_changed_since_the_last_program_is_told() {
        let unrun = Unrun::new();
        assert_eq!(unrun.note(), None);
        unrun.changed("a.py");
        assert!(unrun.note().unwrap().contains("since you changed a.py: "));
        unrun.started(&argv(&["python3", "a.py"]));
        assert_eq!(unrun.note(), None, "it ran as it is");
        for path in ["b.sh", "b.sh", "c.d/e.mjs"] {
            unrun.changed(path);
        }
        assert!(unrun.note().unwrap().contains("changed b.sh, c.d/e.mjs: "));
        for path in ["1.js", "2.js", "3.js"] {
            unrun.changed(path);
        }
        assert!(unrun.note().unwrap().contains(", 3.js: "), "five are named");
        unrun.changed("4.js");
        unrun.changed("5.js");
        assert!(unrun.note().unwrap().contains(", 3.js and 2 more: "));
    }

    /// A file that this computer doesn't run is none to run.
    #[test]
    fn only_what_runs_here_is_told() {
        let unrun = Unrun::new();
        for path in ["notes.md", "a.rs", "py", "sh", "data.json", "x.py/readme"] {
            unrun.changed(path);
        }
        assert_eq!(unrun.note(), None);
        for path in [
            "a.bash", "a.cjs", "a.js", "a.jsx", "a.mjs", "a.py", "a.sh", "a.ts", "a.tsx",
        ] {
            let unrun = Unrun::new();
            unrun.changed(path);
            assert!(unrun.note().is_some(), "{path}");
        }
    }

    /// Looking at a file doesn't run it, by itself or in a shell's line.
    /// Anything else may have.
    #[test]
    fn looking_is_not_running() {
        for looks in [
            &["cat", "a.py"][..],
            &["/usr/bin/git", "diff"],
            &["bash", "-c", "cd x && git diff | head; ls\nwc -l a.py &"],
            &["/bin/sh", "-lc", "cat a.py"],
            &["sh", "-c", ""],
            &[],
        ] {
            assert!(only_looks(&argv(looks)), "{looks:?}");
        }
        for runs in [
            &["python3", "a.py"][..],
            &["./a.sh"],
            &["bash", "a.sh"],
            &["bash", "-x", "cat"],
            &["make", "-c", "cat"],
            &["bash", "-c", "cd x && python3 -m pytest | tail"],
            &["sh", "-c", "cat a.py; ./a.sh"],
        ] {
            assert!(!only_looks(&argv(runs)), "{runs:?}");
        }
    }

    /// Each of the programs named is one that looks.
    #[test]
    fn every_named_program_looks() {
        let named = "awk cat cd chmod cmp cp diff echo file find git grep head ls mkdir mv pwd rg rm sed stat tail tree wc";
        assert!(named.split(' ').all(|name| only_looks(&argv(&[name]))));
        assert_eq!(named.split(' ').count(), LOOKS.len());
    }
}
