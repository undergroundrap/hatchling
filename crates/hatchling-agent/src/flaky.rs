//! A check that fails and passes on the same files (#1381).
//!
//! The easy answer to a test that failed once is to run it again. It passes,
//! and the fault stays. Whether anything was changed between is known from
//! the order of what the run did, so it's code that says it: with the
//! result, and once more before the answer is taken.
//!
//! It speaks only of a known test runner, given word for word again, whose
//! output counts tests that ran. Between the two there may be other such
//! runs, and commands that only read: anything else could have changed a
//! file ([`hatchling_core::checks`]).

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::RoomResult;
use hatchling_core::checks::{Tests, edits, reads, shell_line, tests};

use crate::no_tests;

/// The most commands kept apart: the first is forgotten for one more.
const MOST: usize = 32;

/// The most of a command that is quoted, in characters.
const QUOTED: usize = 120;

/// A program as it was started: the same again is the same command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The program and its arguments.
    pub argv: Vec<String>,
    /// Where it ran, if that was said.
    pub dir: Option<String>,
    /// What it was given to read.
    pub stdin: Option<String>,
}

/// A command whose tests both failed and passed.
#[derive(Debug)]
struct Both {
    command: Command,
    /// Whether anything was changed since.
    changed: bool,
}

/// A program started and not seen to end.
#[derive(Debug)]
struct Going {
    /// `None` when it runs on copies, and changes nothing here.
    command: Option<Command>,
    /// Whether something may have changed a file since it was started.
    stale: bool,
}

#[derive(Debug, Default)]
struct Kept {
    /// The programs started and not seen to end, by job.
    going: BTreeMap<String, Going>,
    /// The last jobs seen to end: one may be asked after again.
    over: Vec<String>,
    /// Whether each command's tests passed, on the files as they are now.
    tried: Vec<(Command, bool)>,
    /// Those that did both, and what the agent did about it isn't known.
    both: Vec<Both>,
}

impl Kept {
    /// Notes that a file may have been changed: what came out before, or
    /// comes out of what is running, is of other files.
    fn may_have_changed(&mut self) {
        self.tried.clear();
        for one in self.going.values_mut() {
            one.stale = true;
        }
    }

    /// Notes that `command` ended, which may do more than test. Only what a
    /// project's own test command said itself goes for the files as it left
    /// them.
    fn ended_with_more(&mut self, command: &Command, kind: Option<Tests>) {
        let own = self.tried.iter().find(|(one, _)| one == command).cloned();
        self.may_have_changed();
        self.tried.extend(own.filter(|_| kind.is_some()));
    }

    /// Notes that the agent changed a file, as it does to fix something.
    fn changed(&mut self) {
        self.may_have_changed();
        for one in &mut self.both {
            one.changed = true;
        }
    }

    /// Takes `job`, which ended, out of what is going, with whether it was
    /// alone at its end, but for programs that only read. One this run
    /// didn't start may have done anything.
    fn ended(&mut self, job: &str) -> Option<(Going, bool)> {
        let Some(going) = self.going.remove(job) else {
            if !self.over.iter().any(|one| one == job) {
                self.may_have_changed();
            }
            return None;
        };
        if self.over.len() == MOST {
            self.over.remove(0);
        }
        self.over.push(job.to_owned());
        let quiet = |one: &Going| one.command.as_ref().is_none_or(|one| reads(&one.argv));
        let alone = self.going.values().all(quiet);
        Some((going, alone))
    }

    /// Notes how the tests of `command` came out, and gives back whether the
    /// same command came out the other way on the same files.
    fn came_out(&mut self, command: Command, passed: bool) -> bool {
        if passed {
            self.both
                .retain(|one| !(one.changed && one.command == command));
        }
        if let Some((_, before)) = self.tried.iter_mut().find(|(one, _)| *one == command) {
            if std::mem::replace(before, passed) == passed {
                return false;
            }
            self.both.retain(|one| one.command != command);
            self.both.push(Both {
                command,
                changed: false,
            });
            return true;
        }
        if self.tried.len() == MOST {
            self.tried.remove(0);
        }
        self.tried.push((command, passed));
        false
    }
}

/// How the checks of a run came out, on the files as they are.
#[derive(Debug, Default)]
pub struct Flaky(Mutex<Kept>);

impl Flaky {
    /// Nothing run.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Kept {
            going: BTreeMap::new(),
            over: Vec::new(),
            tried: Vec::new(),
            both: Vec::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the agent changed a file.
    pub fn changed(&self) {
        self.lock().changed();
    }

    /// Notes that `command` was started as `job`.
    pub fn started(&self, job: &str, command: Command) {
        self.start(job, Some(command));
    }

    /// Notes that what was started as `job` runs on copies of the files.
    pub fn started_apart(&self, job: &str) {
        self.start(job, None);
    }

    fn start(&self, job: &str, command: Option<Command>) {
        let going = Going {
            command,
            stale: false,
        };
        self.lock().going.insert(job.to_owned(), going);
    }

    /// What the model is told with `result`, when it's the end of a command
    /// whose tests came out the other way before, on the same files.
    pub fn saw(&self, result: &RoomResult) -> Option<String> {
        let mut kept = self.lock();
        let (job, passed) = if let RoomResult::Ended {
            job,
            exit,
            stopped: None,
            stdout,
            stderr,
            ..
        } = result
        {
            (job, no_tests::passed(*exit, [stdout, stderr]))
        } else if let RoomResult::Ended { job, .. }
        | RoomResult::Unknown { job }
        | RoomResult::Failed { job: Some(job), .. } = result
        {
            (job, None)
        } else {
            if matches!(result, RoomResult::Lost { .. }) {
                kept.going.clear();
                kept.may_have_changed();
            }
            return None;
        };
        let (going, alone) = kept.ended(job)?;
        let command = going.command.filter(|one| !reads(&one.argv))?;
        let kind = tests(&command.argv);
        if edits(&command.argv) {
            kept.changed();
        } else if kind != Some(Tests::Only) {
            kept.ended_with_more(&command, kind);
        }
        let passed = passed.filter(|_| kind.is_some() && alone && !going.stale)?;
        let other_way = kept.came_out(command, passed);
        drop(kept);
        let (before, now) = if passed {
            ("failed", "passes")
        } else {
            ("passed", "fails")
        };
        other_way.then(|| format!(
            "This same command {before} before and {now} now, and you changed nothing between. So neither result can be relied on yet. Don't just run it again: find what differs from one run to the next, such as the order of the tests, threads, timing, a random value, or a file that an earlier run left. Then look for the same fault in other places."
        ))
    }

    /// What's told before the answer is taken: the commands that came out
    /// both ways, with nothing changed and passing since. Each once.
    pub fn told(&self) -> Option<String> {
        let both = std::mem::take(&mut self.lock().both);
        let named: Vec<String> = both.iter().map(|one| quoted(&one.command)).collect();
        (!named.is_empty()).then(|| format!(
            "{} both failed and passed on the same files. If you found why and fixed it, run it again. If you haven't, look for why now, or say in your answer that it fails now and then and that you don't know why. Don't say that it simply passes.",
            named.join(", ")
        ))
    }
}

/// `command` as it's named to the model: a shell's own line, in one line.
fn quoted(command: &Command) -> String {
    let words = shell_line(&command.argv).map_or_else(|| command.argv.join(" "), str::to_owned);
    let line: String = words
        .chars()
        .map(|c| if c.is_control() || c == '`' { ' ' } else { c })
        .take(QUOTED)
        .collect();
    let more = if words.chars().nth(QUOTED).is_some() {
        "…"
    } else {
        ""
    };
    format!("`{}{more}`", line.trim())
}

#[cfg(test)]
mod tests {
    use hatchling_core::{RoomStopped, RoomText};

    use super::*;

    const PASS: &str = "Ran 3 tests in 0.1s\n\nOK\n";
    const FAIL: &str = "Ran 3 tests in 0.1s\n\nFAILED (failures=1)\n";

    fn command(argv: &[&str]) -> Command {
        Command {
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            dir: None,
            stdin: None,
        }
    }

    fn tests() -> Command {
        command(&["python3", "-m", "unittest"])
    }

    fn text(said: &str) -> RoomText {
        RoomText {
            head: said.to_owned(),
            tail: String::new(),
            left_out: 0,
            total: 0,
            file: String::from("/session/jobs/j.out"),
            file_cut: false,
        }
    }

    fn ended(job: &str, exit: u8, said: &str) -> RoomResult {
        RoomResult::Ended {
            job: job.to_owned(),
            exit: Some(exit),
            signal: None,
            stopped: None,
            ran_ms: 5,
            stdout: text(""),
            stderr: text(said),
        }
    }

    /// Runs `one`, which ends saying `said`.
    fn run(flaky: &Flaky, one: &Command, exit: u8, said: &str) -> Option<String> {
        flaky.started("j", one.clone());
        flaky.saw(&ended("j", exit, said))
    }

    /// Whether it's told that the tests came out both ways, after `between`.
    fn told_after(between: impl FnOnce(&Flaky)) -> bool {
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        between(&flaky);
        run(&flaky, &tests(), 0, PASS).is_some()
    }

    /// The same command, first failing and then passing, or the other way,
    /// with nothing changed: told, with how it came out.
    #[test]
    fn a_check_that_comes_out_both_ways_is_told() {
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        let told = run(&flaky, &tests(), 0, PASS).unwrap();
        assert!(told.contains("failed before and passes now"), "{told}");
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        let told = run(&flaky, &tests(), 1, FAIL).unwrap();
        assert!(told.contains("passed before and fails now"), "{told}");
    }

    /// Looking at files between changes nothing, and nor do other tests. A
    /// file changed, or a program that may have changed one, does.
    #[test]
    fn it_is_told_only_when_nothing_was_changed_between() {
        assert!(told_after(|_| ()));
        for look in ["cat a.py", "git diff | head -5"] {
            let look = command(&["bash", "-c", look]);
            assert!(told_after(|flaky| assert_eq!(
                run(flaky, &look, 0, ""),
                None
            )));
        }
        let others = command(&["python3", "-m", "unittest", "test_b"]);
        assert!(told_after(|flaky| assert_eq!(
            run(flaky, &others, 0, PASS),
            None
        )));
        assert!(!told_after(Flaky::changed));
        for may in ["python3 make.py", "sed -i s/a/b/ a.py", "echo 1 > a.txt"] {
            let may = command(&["bash", "-c", may]);
            assert!(!told_after(|flaky| assert_eq!(
                run(flaky, &may, 0, ""),
                None
            )));
        }
        assert!(!told_after(|flaky| {
            let lost = RoomResult::Lost {
                job: String::from("x"),
                why: String::from("it was closed"),
            };
            assert_eq!(flaky.saw(&lost), None);
        }));
    }

    /// The same words elsewhere, or given something else to read, are
    /// another command.
    #[test]
    fn another_command_is_not_compared() {
        for other in [
            Command {
                dir: Some(String::from("b")),
                ..tests()
            },
            Command {
                stdin: Some(String::from("b")),
                ..tests()
            },
            command(&["python3", "-m", "unittest", "-v"]),
        ] {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert_eq!(run(&flaky, &other, 0, PASS), None);
        }
    }

    /// A line that also changes a file isn't judged, and nor is a run of no
    /// test, one stopped, or one with another program beside it.
    #[test]
    fn what_cannot_be_compared_is_not() {
        let both = command(&["bash", "-c", "sed -i s/a/b/ a.py && python3 -m unittest"]);
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &both, 1, FAIL), None);
        assert_eq!(run(&flaky, &both, 0, PASS), None);
        for said in ["", "Ran 0 tests in 0.0s\n\nOK\n"] {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert_eq!(run(&flaky, &tests(), 0, said), None, "{said}");
        }
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        flaky.started("j", tests());
        let mut stopped = ended("j", 1, FAIL);
        if let RoomResult::Ended { stopped, .. } = &mut stopped {
            *stopped = Some(RoomStopped::Limit);
        }
        assert_eq!(flaky.saw(&stopped), None);
        assert!(!told_after(|flaky| {
            flaky.started("k", tests());
        }));
    }

    /// A file changed, or a program that may have changed one, while the
    /// tests run: what comes out is of neither the old files nor the new.
    #[test]
    fn a_change_while_the_tests_run_counts() {
        let during = |change: &dyn Fn(&Flaky)| {
            let flaky = Flaky::new();
            flaky.started("t", tests());
            change(&flaky);
            assert_eq!(flaky.saw(&ended("t", 1, FAIL)), None);
            run(&flaky, &tests(), 0, PASS).is_some()
        };
        assert!(during(&|_| ()));
        assert!(!during(&Flaky::changed));
        let fix = command(&["python3", "fix.py"]);
        assert!(!during(&|flaky| assert_eq!(run(flaky, &fix, 0, ""), None)));
        // One that only reads, or runs on copies, is still going at its end.
        let follow = command(&["tail", "-f", "/session/jobs/t.out"]);
        assert!(during(&|flaky| flaky.started("k", follow.clone())));
        assert!(during(&|flaky| flaky.started_apart("k")));
        assert!(!during(&|flaky| flaky.started("k", fix.clone())));
    }

    /// What runs on copies changes nothing here when it ends, and a job seen
    /// to end is asked after again.
    #[test]
    fn the_end_of_what_is_known_changes_nothing() {
        assert!(told_after(|flaky| {
            flaky.started_apart("b");
            assert_eq!(flaky.saw(&ended("b", 1, FAIL)), None);
        }));
        for again in [
            ended("j", 1, FAIL),
            RoomResult::Unknown {
                job: String::from("j"),
            },
        ] {
            assert!(told_after(|flaky| assert_eq!(flaky.saw(&again), None)));
        }
        // One nothing is known of may have done anything, whatever's said.
        for other in [
            ended("k", 0, PASS),
            RoomResult::Unknown {
                job: String::from("k"),
            },
            RoomResult::Failed {
                reason: String::from("it was lost"),
                job: Some(String::from("k")),
            },
        ] {
            assert!(!told_after(|flaky| assert_eq!(flaky.saw(&other), None)));
        }
        let refused = RoomResult::Failed {
            reason: String::from("no"),
            job: None,
        };
        assert!(told_after(|flaky| assert_eq!(flaky.saw(&refused), None)));
        // The last jobs are remembered, and no more.
        for (others, told) in [(MOST - 1, true), (MOST, false)] {
            assert_eq!(
                told_after(|flaky| {
                    for n in 0..others {
                        let job = format!("a{n}");
                        flaky.started_apart(&job);
                        assert_eq!(flaky.saw(&ended(&job, 0, "")), None);
                    }
                    assert_eq!(flaky.saw(&ended("j", 0, "")), None);
                }),
                told,
                "{others}"
            );
        }
    }

    /// A project's own test command may build: it's compared with itself,
    /// and what others said before it goes for other files.
    #[test]
    fn a_test_command_that_builds_is_compared_with_itself() {
        let make = command(&["make", "test"]);
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &make, 1, FAIL), None);
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        assert!(run(&flaky, &make, 0, PASS).is_some());
        // Stopped, it may have built half of it.
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &make, 0, ""), None);
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
    }

    /// One that ran on in the background is judged when it's seen to end.
    #[test]
    fn a_program_seen_to_end_later_is_judged_then() {
        let flaky = Flaky::new();
        flaky.started("j1", tests());
        let running = RoomResult::Running {
            job: String::from("j1"),
            ran_ms: 5,
        };
        assert_eq!(flaky.saw(&running), None);
        assert_eq!(flaky.saw(&ended("j1", 1, FAIL)), None);
        assert!(run(&flaky, &tests(), 0, PASS).is_some());
    }

    /// Before the answer it's told once, by its command. One that passes
    /// after something was changed isn't: its cause was looked for.
    #[test]
    fn it_is_told_again_before_the_answer() {
        let line = command(&["bash", "-c", "cd a &&\npython3 -m unittest 2>&1 | tail -5"]);
        let flaky = Flaky::new();
        assert_eq!(flaky.told(), None);
        assert_eq!(run(&flaky, &line, 0, FAIL), None);
        assert!(run(&flaky, &line, 0, PASS).is_some());
        let told = flaky.told().unwrap();
        let named = "`cd a && python3 -m unittest 2>&1 | tail -5` both failed and passed";
        assert!(told.starts_with(named), "{told}");
        assert_eq!(flaky.told(), None);

        let mixed = |last: &dyn Fn(&Flaky)| {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert!(run(&flaky, &tests(), 0, PASS).is_some());
            last(&flaky);
            flaky.told().is_some()
        };
        let passes = |flaky: &Flaky| assert_eq!(run(flaky, &tests(), 0, PASS), None);
        assert!(mixed(&passes), "passing once more shows nothing");
        assert!(mixed(&Flaky::changed), "changed, and not run since");
        assert!(!mixed(&|flaky| {
            flaky.changed();
            passes(flaky);
        }));
        assert!(mixed(&|flaky| {
            flaky.changed();
            assert_eq!(run(flaky, &tests(), 1, FAIL), None);
        }));
        let fix = command(&["sed", "-i", "s/a/b/", "a.py"]);
        assert!(!mixed(&|flaky| {
            assert_eq!(run(flaky, &fix, 0, ""), None);
            passes(flaky);
        }));
        // A program that isn't known to change files is no fix.
        for unknown in [&["mkdir", "-p", "x"][..], &["python3", "-c", "print(1)"]] {
            assert!(mixed(&|flaky| {
                assert_eq!(run(flaky, &command(unknown), 0, ""), None);
                passes(flaky);
            }));
        }
        let other = command(&["python3", "-m", "unittest", "test_b"]);
        assert!(mixed(&|flaky| {
            flaky.changed();
            assert_eq!(run(flaky, &other, 0, PASS), None);
        }));
    }

    /// The first of many commands is forgotten, and a long one is cut.
    #[test]
    fn what_is_kept_has_a_limit() {
        for (others, told) in [(MOST - 1, true), (MOST, false)] {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            for n in 0..others {
                let other = command(&["python3", "-m", "unittest", &format!("t{n}")]);
                assert_eq!(run(&flaky, &other, 0, PASS), None);
            }
            assert_eq!(run(&flaky, &tests(), 0, PASS).is_some(), told, "{others}");
        }
        for (length, more) in [(QUOTED, false), (QUOTED + 1, true)] {
            let long = quoted(&command(&["é".repeat(length).as_str()]));
            assert_eq!(long.matches('é').count(), QUOTED);
            assert_eq!(long.ends_with("…`"), more, "{length}");
        }
        assert_eq!(quoted(&command(&["a`b\nc", "d"])), "`a b c d`");
        assert_eq!(
            quoted(&command(&["/w/run.sh", "-c", "foo"])),
            "`/w/run.sh -c foo`"
        );
    }
}
