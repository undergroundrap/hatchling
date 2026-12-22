//! What the agent is told before its answer is taken.
//!
//! The scripts it changed and hasn't run since (#917), and the tests it
//! wrote and never saw fail (#922), and the checks that came out both ways
//! ([`crate::flaky`]): an answer given with one left is held once. What counts as run is [`hatchling_core::unrun`]'s.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::unrun;

use crate::flaky::Flaky;
use crate::try_breaks::is_test;

/// How many files are named.
const MOST: usize = 5;

/// The scripts a run changed since it last started a program that could have
/// used them, and the tests among them since it last tried any.
#[derive(Debug, Default)]
pub struct Unrun {
    left: Mutex<Left>,
    /// The checks that failed and passed on the same files (#1381).
    pub flaky: Flaky,
}

/// What is left to do before an answer.
#[derive(Debug, Default)]
struct Left {
    unrun: unrun::Unrun,
    untried: Vec<String>,
}

/// The first of `files`, by name, and how many more there are.
fn named(files: &[String], more: bool) -> Option<String> {
    let first: Vec<&str> = files.iter().take(MOST).map(String::as_str).collect();
    let first = first.join(", ");
    match files.len().saturating_sub(MOST) {
        0 if files.is_empty() => None,
        0 => Some(first),
        rest if more => Some(format!("{first} and at least {rest} more")),
        rest => Some(format!("{first} and {rest} more")),
    }
}

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            left: Mutex::new(Left {
                unrun: unrun::Unrun::new(),
                untried: Vec::new(),
            }),
            flaky: Flaky::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the file at `path` was changed.
    pub fn changed(&self, path: &str) {
        self.flaky.changed();
        let mut left = self.lock();
        left.unrun.changed(path);
        let tests = is_test(path);
        if tests
            && left.untried.len() < unrun::MAX_SCRIPTS
            && !left.untried.iter().any(|one| one == path)
        {
            left.untried.push(path.to_owned());
        }
    }

    /// Notes that breaks of the code were tried on the tests.
    pub fn tried(&self) {
        self.lock().untried.clear();
    }

    /// Notes that the program `argv` was started.
    pub fn started(&self, argv: &[String]) {
        let mut left = self.lock();
        left.unrun.started(argv);
        left.untried.retain(|path| !unrun::undone(argv, path));
    }

    /// What is left, in words for the model, each file once until it is
    /// changed again; `None` when nothing is.
    pub fn told(&self) -> Option<String> {
        let left = std::mem::take(&mut *self.lock());
        let unrun = named(left.unrun.files(), left.unrun.more()).map(|files| format!(
            "You changed {files}, and have run nothing since that could have used it. Looking at a file, as with cat or git diff, doesn't run it, and what you ran before ran without the change. Run it, or the tests that use it, and read what comes out. If something is wrong, fix it and run it again. If it can't be run here, or the owner asked you not to run it, say in your answer that it wasn't run."
        ));
        let untried = named(&left.untried, false).map(|files| format!(
            "You wrote or changed tests in {files}, and nothing shows yet that they fail when the code is wrong. Try a few small breaks of the code they are for with try_breaks, which picks them itself for Python. Fix a test that a break gets past, and try that break again. If it can't be done here, say in your answer that the tests weren't tried on broken code."
        ));
        let told: Vec<String> = unrun
            .into_iter()
            .chain(untried)
            .chain(self.flaky.told())
            .collect();
        (!told.is_empty()).then(|| told.join(" "))
    }

    /// What a model that answers now is told; `None` when nothing it
    /// changed is left unrun.
    pub fn note(&self) -> Option<String> {
        let told = self.told()?;
        Some(format!(
            "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. {told} Then give your answer again, whole, and don't mention this check."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script changed after the last program was started is told of once,
    /// by name, until it's changed again.
    #[test]
    fn what_was_changed_since_the_last_program_is_told() {
        let unrun = Unrun::new();
        assert_eq!(unrun.note(), None);
        unrun.changed("a.py");
        let note = unrun.note().unwrap();
        assert!(note.contains("You changed a.py, and"), "{note}");
        assert!(note.starts_with("This is Hatchling's own check"), "{note}");
        assert_eq!(unrun.note(), None, "it's told once");
        for path in ["a.py", "b.sh", "b.sh", "c.d/e.mjs"] {
            unrun.changed(path);
        }
        let told = unrun.told().unwrap();
        assert!(
            told.contains("changed a.py, b.sh, c.d/e.mjs, and"),
            "{told}"
        );
        // What came out before a change is of other files (#1381).
        let checks = |between: &dyn Fn(&Unrun)| {
            let unrun = Unrun::new();
            let check = crate::flaky::Command {
                argv: vec![String::from("pytest")],
                dir: None,
                stdin: None,
            };
            let ended = |exit, said: &str| hatchling_core::RoomResult::Ended {
                job: String::from("j"),
                exit: Some(exit),
                signal: None,
                stopped: None,
                ran_ms: 1,
                stdout: hatchling_core::RoomText {
                    head: said.to_owned(),
                    tail: String::new(),
                    left_out: 0,
                    total: 0,
                    file: String::new(),
                    file_cut: false,
                },
                stderr: hatchling_core::RoomText {
                    head: String::new(),
                    tail: String::new(),
                    left_out: 0,
                    total: 0,
                    file: String::new(),
                    file_cut: false,
                },
            };
            unrun.flaky.started("j", check.clone());
            assert_eq!(unrun.flaky.saw(&ended(1, "1 failed in 0.1s")), None);
            between(&unrun);
            unrun.flaky.started("j", check);
            unrun.flaky.saw(&ended(0, "1 passed in 0.1s")).is_some()
        };
        assert!(checks(&|_| ()));
        assert!(!checks(&|unrun| unrun.changed("notes.md")));
        let many = ["1.js", "2.js", "3.js", "4.js", "5.js", "6.js", "7.js"];
        for (files, named) in [(5, ", 5.js, and"), (7, ", 5.js and 2 more, and")] {
            for path in many.iter().take(files) {
                unrun.changed(path);
            }
            assert!(unrun.told().unwrap().contains(named), "{files}");
        }
        for n in 0..=unrun::MAX_SCRIPTS {
            unrun.changed(&format!("{n}.py"));
        }
        let told = unrun.told().unwrap();
        assert!(told.contains(" and at least 251 more, and"), "{told}");
    }

    /// Tests that were written are told of until breaks are tried on them,
    /// whether they were run or not.
    #[test]
    fn tests_never_seen_to_fail_are_told() {
        let unrun = Unrun::new();
        for path in ["a.py", "tests/b.md", "tests/a.rs", "test_a.py", "test_a.py"] {
            unrun.changed(path);
        }
        let told = unrun.told().unwrap();
        assert!(told.contains("You changed a.py, test_a.py, and"), "{told}");
        assert!(told.contains("tests in test_a.py, and nothing"), "{told}");
        assert_eq!(unrun.told(), None, "it's told once");
        unrun.changed("a.spec.js");
        unrun.started(&[String::from("node")]);
        let told = unrun.told().unwrap();
        assert!(
            told.starts_with("You wrote or changed tests in a.spec.js,"),
            "{told}"
        );
        unrun.changed("a.spec.js");
        unrun.started(&[String::from("node")]);
        unrun.tried();
        assert_eq!(unrun.told(), None);
        // One that's gone needs no try, and what only helps tests is none.
        unrun.changed("tests/conftest.py");
        unrun.changed("speed-test.sh");
        unrun.changed("tests/test_b.py");
        unrun.changed("test_c.py");
        unrun.started(&[String::from("node")]);
        unrun.started(&["rm", "tests/test_b.py"].map(String::from));
        let told = unrun.told().unwrap();
        assert!(told.contains("tests in test_c.py, and nothing"), "{told}");
        for n in 0..=unrun::MAX_SCRIPTS {
            unrun.changed(&format!("{n}.test.js"));
        }
        assert_eq!(unrun.lock().untried.len(), unrun::MAX_SCRIPTS);
    }
}
