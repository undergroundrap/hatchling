//! What the agent is told before its answer is taken.
//!
//! The scripts it changed and hasn't run since (#917), the code it changed
//! that its computer can't run (#1452), the tests it wrote and never saw fail
//! (#922), and the tests that came out both ways ([`crate::flaky`]): an answer
//! given with one left is held once. Code that can't be run here has holds of
//! its own, one for each kind, so that being told of it doesn't use up the
//! others'. What counts as run is
//! [`hatchling_core::unrun`]'s, and what can't be is
//! [`hatchling_core::unbuilt`]'s.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::unbuilt::Unbuilt;
use hatchling_core::unrun;
use hatchling_core::{RoomResult, RoomText};

use crate::flaky::Flaky;
use crate::quick::Quick;
use crate::try_breaks::is_test;

/// How many files are named.
const MOST: usize = 5;

/// The scripts a run changed since it last started a program that could have
/// used them, and the tests among them since it last tried any.
#[derive(Debug, Default)]
pub struct Unrun {
    left: Mutex<Left>,
    code: Mutex<Code>,
    /// The tests that came out both ways with no change between (#1381).
    pub flaky: Flaky,
    /// What nothing short has tried yet (#1391).
    pub quick: Quick,
}

/// The code a run changed that its computer can't run, and which of its two
/// kinds the model was told of. Nothing the run does here changes that it
/// can't be run, so each is told once.
#[derive(Debug, Default)]
struct Code {
    changed: Unbuilt,
    never_told: bool,
    only_built_told: bool,
}

impl Code {
    /// What the model is told of the kinds it wasn't told of yet; `None`
    /// when there is none. In few words: every such run pays for them.
    fn told(&mut self) -> Option<String> {
        let mut told = Vec::new();
        let never = self.changed.never();
        if !never.is_empty() && !self.never_told {
            self.never_told = true;
            told.push(format!(
                "You changed {} code. Your computer can't build, run or test {}. If your answer rests on that code, say in it that it wasn't built or tested.",
                never.all(),
                never.any()
            ));
        }
        let only_built = self.changed.only_built();
        if !only_built.is_empty() && !self.only_built_told {
            self.only_built_told = true;
            told.push(format!(
                "You changed {} code. {} syntax runs here only through a build tool the project brings. If your answer rests on that code and you didn't run it that way, say in it that it wasn't run.",
                only_built.all(),
                only_built.any()
            ));
        }
        (!told.is_empty()).then(|| told.join(" "))
    }
}

/// What is left to do before an answer.
#[derive(Debug, Default)]
struct Left {
    unrun: unrun::Unrun,
    untried: Vec<String>,
    /// The jobs that try breaks now, each with those of the tests it began with
    /// that weren't changed since.
    trying: Vec<(String, Vec<String>)>,
}

/// Whether `try_breaks` says, in its last line, that a break was caught.
pub(crate) fn caught_any(stdout: &RoomText) -> bool {
    let end = if stdout.tail.is_empty() {
        &stdout.head
    } else {
        &stdout.tail
    };
    let last = end.trim_end().lines().next_back().unwrap_or_default();
    let caught = last
        .split_once(" of ")
        .filter(|(_, more)| more.contains(" caught"));
    caught.is_some_and(|(caught, _)| caught.parse::<u32>().is_ok_and(|caught| caught > 0))
}

/// The first of `files`, by name, and how many more there are.
pub(crate) fn named(files: &[String], more: bool) -> Option<String> {
    let first: Vec<&str> = files.iter().take(MOST).map(String::as_str).collect();
    let first = first.join(", ");
    match files.len().saturating_sub(MOST) {
        0 if files.is_empty() => None,
        0 => Some(first),
        rest if more => Some(format!("{first} and at least {rest} more")),
        rest => Some(format!("{first} and {rest} more")),
    }
}

/// `told` as Hatchling's own check, for a model that answered.
fn check(told: &str) -> String {
    format!(
        "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. {told} Then give your answer again, whole, and don't mention this check."
    )
}

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            left: Mutex::new(Left {
                unrun: unrun::Unrun::new(),
                untried: Vec::new(),
                trying: Vec::new(),
            }),
            code: Mutex::new(Code {
                changed: Unbuilt::new(),
                never_told: false,
                only_built_told: false,
            }),
            flaky: Flaky::new(),
            quick: Quick::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn code(&self) -> MutexGuard<'_, Code> {
        self.code.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the file at `path` was changed.
    pub fn changed(&self, path: &str) {
        self.quick.changed(path);
        self.code().changed.changed(path);
        let mut left = self.lock();
        left.unrun.changed(path);
        // A try that began before says nothing of it as it is now.
        for (_, tests) in &mut left.trying {
            tests.retain(|one| one != path);
        }
        let tests = is_test(path);
        if tests
            && left.untried.len() < unrun::MAX_SCRIPTS
            && !left.untried.iter().any(|one| one == path)
        {
            left.untried.push(path.to_owned());
        }
    }

    /// Notes that `job` tries breaks of the code on the tests changed so far.
    /// They count as tried once it has ended and one was caught.
    pub fn trying(&self, job: &str) {
        let mut left = self.lock();
        let tests = left.untried.clone();
        left.trying.push((job.to_owned(), tests));
    }

    /// Notes how a job that tried breaks ended, when `result` says so: with
    /// none caught, nothing shows yet that the tests can fail.
    pub fn saw(&self, result: &RoomResult) {
        let mut left = self.lock();
        if let RoomResult::Lost { .. } = result {
            // The Room ended, and every job in it.
            left.trying.clear();
            return;
        }
        let (job, shown) = if let RoomResult::Ended {
            job, exit, stdout, ..
        } = result
        {
            (job, *exit == Some(0) && caught_any(stdout))
        } else if let RoomResult::Unknown { job } = result {
            (job, false)
        } else {
            return;
        };
        let Some(at) = left.trying.iter().position(|(one, _)| one == job) else {
            return;
        };
        let (_, tests) = left.trying.remove(at);
        if shown {
            left.untried.retain(|path| !tests.contains(path));
        }
    }

    /// Notes that the program `argv` was started.
    pub fn started(&self, argv: &[String]) {
        let mut left = self.lock();
        left.unrun.started(argv);
        left.untried.retain(|path| !unrun::undone(argv, path));
    }

    /// What is left, in words for the model, each file once until it is
    /// changed again; `None` when nothing is.
    fn left_undone(&self) -> Option<String> {
        let left = {
            let mut left = self.lock();
            // What is being tried isn't left undone, and isn't forgotten.
            let going = std::mem::take(&mut left.trying);
            let (trying, untried) = std::mem::take(&mut left.untried)
                .into_iter()
                .partition(|path| going.iter().any(|(_, tests)| tests.contains(path)));
            let gone = Left {
                unrun: std::mem::take(&mut left.unrun),
                untried,
                trying: Vec::new(),
            };
            left.trying = going;
            left.untried = trying;
            gone
        };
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

    /// What is left, and the code that can't be run here, each kind once;
    /// `None` when there is neither.
    pub fn told(&self) -> Option<String> {
        let told: Vec<String> = self
            .left_undone()
            .into_iter()
            .chain(self.code().told())
            .collect();
        (!told.is_empty()).then(|| told.join(" "))
    }

    /// What a model that answers now is told; `None` when nothing it
    /// changed is left unrun. Code that can't be run here is told with it,
    /// which saves a hold, but is no reason for this one: see
    /// [`code_note`](Self::code_note).
    pub fn note(&self) -> Option<String> {
        let mut told = self.left_undone()?;
        let code = self.code().told();
        if let Some(code) = code {
            told.push(' ');
            told.push_str(&code);
        }
        Some(check(&told))
    }

    /// What a model that answers now is told of code that can't be run
    /// here, if it wasn't told yet: at most twice in a run, once for each
    /// kind.
    pub fn code_note(&self) -> Option<String> {
        self.code().told().map(|told| check(&told))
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

    /// #1452: code that this computer can't build is told of once, however
    /// much of it is changed after and whatever was run, and it never takes
    /// the place of a script that wasn't run.
    #[test]
    fn code_that_cant_be_built_here_is_told_once() {
        let unrun = Unrun::new();
        for path in ["src/a.rs", "src/b.rs", "Cargo.toml", "a.h"] {
            unrun.changed(path);
        }
        for line in [&["rm", "src/a.rs"][..], &["git", "checkout", "."]] {
            let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            unrun.started(&line);
        }
        assert!(unrun.note().is_none(), "no script is left unrun");
        let words = "You changed Rust code. Your computer can't build, run or test Rust. If your answer rests on that code, say in it that it wasn't built or tested. Then give your answer again";
        let note = unrun.code_note().unwrap_or_default();
        assert!(note.contains(words), "it's told before its answer");
        unrun.changed("src/a.rs");
        unrun.changed("b.go");
        assert!(unrun.code_note().is_none(), "it's told once");
        unrun.changed("a.py");
        let note = unrun.note().unwrap_or_default();
        assert!(
            note.contains("You changed a.py, and"),
            "a script is still told of"
        );
        assert!(!note.contains("Rust"), "the code isn't told of again");
    }

    /// #1452: each of the two kinds is told of once, whichever comes first
    /// and whichever note has it.
    #[test]
    fn each_kind_of_code_is_told_once() {
        let tsx = "You changed TSX code. TSX syntax runs here only through a build tool the project brings. If your answer rests on that code and you didn't run it that way, say in it that it wasn't run.";
        for (first, then, had, has) in [
            ("a.tsx", "a.rs", tsx, "changed Rust code. "),
            ("a.rs", "a.tsx", "changed Rust code. ", tsx),
        ] {
            let unrun = Unrun::new();
            unrun.changed(first);
            let note = unrun.code_note().unwrap_or_default();
            assert!(note.contains(had), "the first is told");
            assert!(!note.contains(has), "the other isn't there yet");
            unrun.changed(then);
            let note = unrun.code_note().unwrap_or_default();
            assert!(note.contains(has), "the other is told once it's there");
            assert!(!note.contains(had), "the first isn't told again");
            unrun.changed("b.rs");
            unrun.changed("b.tsx");
            assert!(unrun.told().is_none(), "each is told once");
        }
        let both = Unrun::new();
        for path in ["a.py", "a.rs", "a.tsx"] {
            both.changed(path);
        }
        let note = both.note().unwrap_or_default();
        assert!(
            ["a.py, and", "changed Rust code. ", tsx]
                .iter()
                .all(|words| note.contains(words)),
            "one note has them all"
        );
        assert!(both.code_note().is_none(), "and none is told again");
    }

    /// What `try_breaks` ends with.
    fn ended(job: &str, exit: u8, said: &str) -> RoomResult {
        RoomResult::Ended {
            job: job.to_owned(),
            exit: Some(exit),
            signal: None,
            stopped: None,
            ran_ms: 9,
            stdout: RoomText {
                head: said.to_owned(),
                ..RoomText::default()
            },
            stderr: RoomText::default(),
        }
    }

    /// Breaks that were all missed, that tried nothing, or whose job was lost
    /// show nothing of the tests, so these are told of still. While they are
    /// being tried nothing is said.
    #[test]
    fn tests_that_caught_no_break_are_told() {
        let lost = RoomResult::Lost {
            job: String::from("j-1"),
            why: String::from("it ended"),
        };
        let unknown = RoomResult::Unknown {
            job: String::from("j-1"),
        };
        let far = {
            let mut far = ended("j-1", 0, "1 of 9 caught, by the tests' own words");
            if let RoomResult::Ended { stdout, .. } = &mut far {
                stdout.tail = String::from("x\n0 of 9 caught, 9 not caught\n");
            }
            far
        };
        for (how, told) in [
            (
                ended("j-1", 0, "said\n0 of 2 caught, 2 not caught, 0 \n"),
                true,
            ),
            (
                ended("j-1", 0, "0 of 2 said\n1 of 2 caught, 1 not caught"),
                false,
            ),
            (ended("j-1", 0, "10 of 10 caught, 0 not caught"), false),
            (ended("j-1", 2, "2 of 2 caught"), true),
            (ended("j-1", 0, ""), true),
            (ended("j-1", 0, "1 of 2 lines"), true),
            (far, true),
            (lost, true),
            (unknown, true),
        ] {
            let unrun = Unrun::new();
            unrun.changed("test_a.py");
            unrun.changed("test_gone.py");
            unrun.started(&[String::from("python3")]);
            unrun.trying("j-1");
            assert_eq!(unrun.told(), None, "it's being tried");
            // One changed since isn't among them, and one twice is told once.
            unrun.changed("test_b.py");
            unrun.started(&["rm", "test_gone.py"].map(String::from));
            unrun.saw(&how);
            let said = unrun.told().unwrap();
            assert_eq!(said.contains("test_a.py"), told, "{how:?}: {said}");
            assert!(said.contains("test_b.py"), "{said}");
            assert!(!said.contains("test_gone.py"), "{said}");
            unrun.saw(&how);
            assert_eq!(unrun.told(), None, "it's told once");
        }
    }

    /// Two tries at once: one that caught a break is enough, whichever ends
    /// first. A test changed since a try began isn't shown by it, and when the
    /// Room ends every try has.
    #[test]
    fn each_try_shows_the_tests_it_began_with() {
        let good = |job: &str| ended(job, 0, "1 of 1 caught, 0 not caught");
        let none = |job: &str| ended(job, 0, "0 of 1 caught, 1 not caught");
        for (first, second, told) in [
            (good("j-1"), none("j-2"), false),
            (none("j-2"), good("j-1"), false),
            (none("j-1"), none("j-2"), true),
        ] {
            let unrun = Unrun::new();
            unrun.changed("test_a.py");
            unrun.started(&[String::from("python3")]);
            unrun.trying("j-1");
            unrun.trying("j-2");
            unrun.saw(&first);
            unrun.saw(&second);
            assert_eq!(unrun.told().is_some(), told, "{first:?} {second:?}");
        }
        let unrun = Unrun::new();
        unrun.changed("test_a.py");
        unrun.changed("test_b.py");
        unrun.trying("j-1");
        unrun.changed("test_a.py");
        unrun.saw(&good("j-9"));
        assert_eq!(unrun.lock().trying.len(), 1, "it's another's");
        unrun.saw(&good("j-1"));
        assert_eq!(unrun.lock().untried, ["test_a.py"]);
        unrun.started(&[String::from("python3")]);
        unrun.trying("j-2");
        assert_eq!(unrun.told(), None, "it's being tried");
        unrun.saw(&RoomResult::Lost {
            job: String::from("j-7"),
            why: String::from("it ended"),
        });
        assert!(unrun.told().unwrap().contains("test_a.py"));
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
        unrun.trying("j-1");
        unrun.saw(&ended("j-1", 0, "2 of 3 caught, 1 not caught"));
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
