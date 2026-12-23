//! Tests that fail and then pass with nothing changed between (#1381).
//!
//! The easy answer to a test that failed once is to run it again. It passes,
//! and the fault stays. Whether anything was changed between is known from
//! the order of what the run did, so it's code that says it: with the
//! result, and once more before the answer is taken.
//!
//! It speaks only of a command given word for word again, whose output
//! counts tests that ran. Between the two there may be other runs of tests,
//! and commands that only read. Any other may have changed a file
//! ([`hatchling_core::checks`]), and so may one that was running at the same
//! time. What a test writes itself isn't seen.
//!
//! What came out both ways is forgotten once a file may have been changed:
//! the agent was told with the result, and may well have fixed it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::RoomResult;
use hatchling_core::checks::{Does, does, shell_line};

use crate::hidden::may_show_others;
use crate::no_tests;

/// The most commands kept apart: the first is forgotten for one more.
const MOST: usize = 32;

/// The most of a command that is quoted, in characters.
const QUOTED: usize = 120;

/// The code `timeout` ends with when it stopped what it ran.
pub(crate) const TIMED_OUT: u8 = 124;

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

/// A program started and not seen to end.
#[derive(Debug)]
struct Going {
    /// `None` when it isn't known, or runs tests on copies of the files.
    command: Option<Command>,
    does: Does,
    /// Whether a file may have been changed while it ran, or something else
    /// that doesn't only read ran beside it.
    mixed: bool,
}

#[derive(Debug, Default)]
struct Kept {
    /// The programs started and not seen to end, by job.
    going: BTreeMap<String, Going>,
    /// The jobs seen to end: one may be asked after again.
    over: BTreeSet<String>,
    /// Whether each command's tests passed, on the files as they are now.
    tried: Vec<(Command, bool)>,
    /// Those that did both, on the files as they are now.
    both: Vec<Command>,
    /// Whether the agent was told of one: the next time it's told in short.
    told: bool,
}

impl Kept {
    /// Notes that a file may have been changed: what came out before, or
    /// comes out of what is running, is of other files.
    fn changed(&mut self) {
        self.tried.clear();
        self.both.clear();
        for one in self.going.values_mut() {
            one.mixed = true;
        }
    }

    /// Notes that `job` was started. Any two that run at the same time may
    /// each have changed what the other used, or slowed it down, but for one
    /// that only reads.
    fn start(&mut self, job: &str, command: Option<Command>, does: Does) {
        let mut mixed = false;
        if does != Does::Reads {
            for other in self.going.values_mut() {
                if other.does != Does::Reads {
                    other.mixed = true;
                    mixed = true;
                }
            }
        }
        let going = Going {
            command,
            does,
            mixed,
        };
        self.going.insert(job.to_owned(), going);
    }

    /// Notes how the tests of `command` came out, and gives back whether the
    /// same command came out the other way on the same files.
    fn came_out(&mut self, command: Command, passed: bool) -> bool {
        if let Some((_, before)) = self.tried.iter_mut().find(|(one, _)| *one == command) {
            if std::mem::replace(before, passed) == passed {
                return false;
            }
            if !self.both.contains(&command) {
                self.both.push(command);
            }
            return true;
        }
        if self.tried.len() == MOST {
            self.tried.remove(0);
        }
        self.tried.push((command, passed));
        false
    }
}

/// How the tests of a run came out, on the files as they are.
#[derive(Debug, Default)]
pub struct Flaky(Mutex<Kept>);

impl Flaky {
    /// Nothing run.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Kept {
            going: BTreeMap::new(),
            over: BTreeSet::new(),
            tried: Vec::new(),
            both: Vec::new(),
            told: false,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the agent wrote or edited a file, or may have.
    pub fn changed(&self) {
        self.lock().changed();
    }

    /// Notes that `command` was started as `job`.
    pub fn started(&self, job: &str, command: Command) {
        let does = does(&command.argv);
        self.lock().start(job, Some(command), does);
    }

    /// Notes that what was started as `job` runs tests on copies of the
    /// files. It leaves the agent's own as they are, but tests that run at the
    /// same time may come out otherwise: both may use one port.
    pub fn started_apart(&self, job: &str) {
        self.lock().start(job, None, Does::Tests);
    }

    /// What the model is told with `result`, when it's the end of a command
    /// whose tests came out the other way before, on the same files.
    pub fn saw(&self, result: &RoomResult) -> Option<String> {
        let mut kept = self.lock();
        if matches!(result, RoomResult::Lost { .. }) {
            kept.going.clear();
            kept.changed();
        }
        if let RoomResult::Running { job, .. } | RoomResult::Failed { job: Some(job), .. } = result
        {
            // One that may have been started, or whose start wasn't seen.
            if !kept.going.contains_key(job) && !kept.over.contains(job) {
                kept.start(job, None, Does::Anything);
            }
        }
        let (RoomResult::Ended { job, .. } | RoomResult::Unknown { job }) = result else {
            return None;
        };
        let again = !kept.over.insert(job.clone());
        let Some(going) = kept.going.remove(job) else {
            if !again {
                kept.changed();
            }
            return None;
        };
        let passed = match (going.does, &going.command) {
            // Tests on copies say nothing of the agent's own files.
            (Does::Reads, _) | (Does::Tests, None) => return None,
            (Does::Tests, Some(command)) => passed(result)
                .filter(|passed| !*passed || !may_show_others(&command.argv, |_| false)),
            (Does::Anything, _) => None,
        };
        let Some(passed) = passed else {
            kept.changed();
            return None;
        };
        let command = going.command.filter(|_| !going.mixed)?;
        if !kept.came_out(command, passed) {
            return None;
        }
        let in_short = std::mem::replace(&mut kept.told, true);
        drop(kept);
        let (before, now) = if passed {
            ("failed", "passes")
        } else {
            ("passed", "fails")
        };
        if in_short {
            return Some(format!(
                "This same command {before} before and {now} now, and your commands show no change of a file between: it can't be relied on yet."
            ));
        }
        Some(format!(
            "This same command {before} before and {now} now, and as far as your commands show, you changed no file between. So neither result can be relied on yet. Don't just run it again: find what differs from one run to the next, such as the order of the tests, threads, timing, a random value, or a file that an earlier run left. Then look for the same fault in other places."
        ))
    }

    /// What's told before the answer is taken: the commands that came out
    /// both ways, and no file was changed since. Each once.
    pub fn told(&self) -> Option<String> {
        let both = std::mem::take(&mut self.lock().both);
        let named: Vec<String> = both.iter().map(|one| quoted(&one.argv)).collect();
        (!named.is_empty()).then(|| format!(
            "{} came out both ways: the tests failed, and they passed, and as far as your commands show, you changed no file between. If you found why and fixed it, run it again. If not, look for why now, or say in your answer that it fails now and then, and why if you know. Don't say that it simply passes.",
            named.join(", ")
        ))
    }
}

/// Whether the tests of a program that ended passed, if that's known. It
/// isn't of one that was stopped, which may also have left files behind.
fn passed(result: &RoomResult) -> Option<bool> {
    let RoomResult::Ended {
        exit,
        stopped,
        stdout,
        stderr,
        ..
    } = result
    else {
        return None;
    };
    if stopped.is_some() || *exit == Some(TIMED_OUT) {
        return None;
    }
    no_tests::passed(*exit, [stdout, stderr])
}

/// `argv` as it's named to the model: a shell's own line, in one line.
pub(crate) fn quoted(argv: &[String]) -> String {
    let words = shell_line(argv).map_or_else(|| argv.join(" "), str::to_owned);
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

    fn line(line: &str) -> Command {
        command(&["bash", "-c", line])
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

    fn stopped(job: &str, said: &str) -> RoomResult {
        let mut result = ended(job, 1, said);
        if let RoomResult::Ended { stopped, .. } = &mut result {
            *stopped = Some(RoomStopped::Limit);
        }
        result
    }

    fn running(job: &str) -> RoomResult {
        RoomResult::Running {
            job: job.to_owned(),
            ran_ms: 5,
        }
    }

    fn failed(job: &str) -> RoomResult {
        RoomResult::Failed {
            reason: String::from("no answer"),
            job: Some(job.to_owned()),
        }
    }

    fn unknown(job: &str) -> RoomResult {
        RoomResult::Unknown {
            job: job.to_owned(),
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
    fn tests_that_come_out_both_ways_are_told() {
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        let first = run(&flaky, &tests(), 0, PASS).unwrap();
        assert!(first.contains("failed before and passes now"), "{first}");
        assert!(first.contains("find what differs"), "{first}");
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        let told = run(&flaky, &tests(), 1, FAIL).unwrap();
        assert!(told.contains("passed before and fails now"), "{told}");
        // What to do about it was said the first time.
        assert!(told.len() < first.len() / 2, "{told}");
        // It came out the other way twice, and is named once.
        let held = flaky.told().unwrap();
        assert_eq!(held.matches("unittest").count(), 1, "{held}");
        assert!(told_after(|_| ()));
    }

    /// Commands that only read change nothing, and nor do other tests.
    #[test]
    fn looking_and_other_tests_change_nothing() {
        for (between, said) in [
            ("cat a.py; git diff | head -5", ""),
            ("python3 -m unittest test_b 2>&1 | tail -3", PASS),
            ("python3 test_b.py", FAIL),
            ("node --test", "ℹ pass 1\nℹ fail 0\nℹ cancelled 0"),
        ] {
            let told = told_after(|flaky| assert_eq!(run(flaky, &line(between), 0, said), None));
            assert!(told, "{between}");
        }
        // What runs on copies does nothing to the files, whatever it says.
        assert!(told_after(|flaky| {
            flaky.started_apart("b");
            assert_eq!(flaky.saw(&ended("b", 0, "1 of 1 caught.")), None);
        }));
    }

    /// A line that shows a log after its tests may show an old pass, but tests
    /// that fail there only ran: what others came out as before them counts.
    #[test]
    fn a_failure_among_other_tests_changes_nothing() {
        let shown = line("python3 -m unittest test_b; cat old.log");
        assert!(told_after(|flaky| {
            assert_eq!(run(flaky, &shown, 0, FAIL), None);
        }));
    }

    /// Each of these may have changed a file, whatever it says of tests. Most
    /// were once told as having changed none.
    #[test]
    fn it_is_not_told_after_what_may_have_changed_a_file() {
        assert!(!told_after(Flaky::changed));
        for between in [
            "python3 fix.py",
            "sed -i s/a/b/ a.py",
            "echo 1 > a.txt",
            "echo 'LIMIT = 5' > /session/app/conf.py",
            "cat new.py > /tmp/app/a.py",
            "printf x | tee /tmp/app/a.py",
            "cat a >b.py>/dev/null",
            "cat > a.py <<'EOF'\nx = 1\nEOF",
            "sed -n 's/a/b/w a.py' b",
            "sed -n '/a/w out/p' b",
            "sed -n '/a/e ./x1p' b",
            "sed -n -Ei 1p a",
            "sort -uo a a",
            "sort a | uniq - b.txt",
            "awk -iinplace '{print}' a.py",
            "awk --include=inplace '{print}' a.py",
            "awk --file=x.awk a",
            "file -C -m b.magic",
            "git diff --output=a.py",
            "git --config-env=diff.external=X diff",
            "GIT_EXTERNAL_DIFF=./x git diff",
            "timeout -k 5 cat ./x",
            "make test",
            "npm test",
            "npx jest -u",
            "npx jest -iu",
            "go test ./... -update",
            "TRYBUILD=overwrite cargo test",
            "SNAPSHOTS=overwrite cargo test",
            "UPDATE_GOLDEN=1 python3 -m unittest",
            "pytest",
            "cat a.py &> /dev/null ./x",
            "timeout 9 node --test | tail",
            "node --test --test-update-snapshots",
            "node scripts/build.js --test",
            "node seed-test-db.js",
            "python3 make_test_data.py",
            "python3 scripts/reset_test_db.py",
            "python3 fix.py -m unittest",
            "python3 fix.py && python3 -m unittest",
            "timeout 60 bash -c 'python3 fix.py && python3 -m unittest'",
            "bash -o pipefail -c 'sed -i s/a/b/ a.py; python3 -m unittest'",
        ] {
            for said in ["", PASS] {
                let told =
                    told_after(|flaky| assert_eq!(run(flaky, &line(between), 0, said), None));
                assert!(!told, "{between}");
            }
        }
        // Named as one of tests, and no test is seen to have run.
        for between in [
            "python3 test_setup.py",
            "node --test",
            "python3 -m unittest",
        ] {
            let told = told_after(|flaky| assert_eq!(run(flaky, &line(between), 0, ""), None));
            assert!(!told, "{between}");
        }
        // Stopped, tests may have left files they'd have taken away.
        assert!(!told_after(|flaky| {
            flaky.started("k", line("python3 -m unittest test_b"));
            assert_eq!(flaky.saw(&stopped("k", FAIL)), None);
        }));
        let limited = line("timeout 9 python3 -m unittest test_b");
        assert!(!told_after(|flaky| assert_eq!(
            run(flaky, &limited, 124, FAIL),
            None
        )));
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

    /// One stopped, and one that isn't known, are of no use to compare with,
    /// whatever they say of tests.
    #[test]
    fn what_cannot_be_compared_is_not() {
        for one in ["make test", "sed -i s/a/b/ a.py && python3 -m unittest"] {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &line(one), 1, FAIL), None);
            assert_eq!(run(&flaky, &line(one), 0, PASS), None);
        }
        let flaky = Flaky::new();
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        flaky.started("j", tests());
        assert_eq!(flaky.saw(&stopped("j", FAIL)), None);
        assert_eq!(flaky.told(), None);
    }

    /// A file changed, or another program running, while the tests run: what
    /// comes out may be of neither the old files nor the new.
    #[test]
    fn what_happens_while_the_tests_run_counts() {
        let during = |act: &dyn Fn(&Flaky)| {
            let flaky = Flaky::new();
            flaky.started("t", tests());
            act(&flaky);
            assert_eq!(flaky.saw(&ended("t", 1, FAIL)), None);
            run(&flaky, &tests(), 0, PASS).is_some()
        };
        assert!(during(&|_| ()));
        assert!(!during(&Flaky::changed));
        let fix = command(&["python3", "fix.py"]);
        assert!(!during(&|flaky| assert_eq!(run(flaky, &fix, 0, ""), None)));
        assert!(!during(&|flaky| flaky.started("k", fix.clone())));
        // Other tests, over before these are or not.
        let other = line("python3 -m unittest test_b");
        assert!(!during(&|flaky| assert_eq!(
            run(flaky, &other, 0, PASS),
            None
        )));
        assert!(!during(&|flaky| flaky.started("k", other.clone())));
        // The same tests on copies, for the same reason.
        assert!(!during(&|flaky| flaky.started_apart("k")));
        assert!(!during(&|flaky| {
            flaky.started_apart("k");
            assert_eq!(flaky.saw(&ended("k", 0, "")), None);
        }));
        let flaky = Flaky::new();
        flaky.started_apart("k");
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        // One that only reads.
        let follow = command(&["tail", "-f", "/session/jobs/t.out"]);
        assert!(during(&|flaky| flaky.started("k", follow.clone())));
        // One that was running before.
        for (before, told) in [(&fix, false), (&other, false), (&follow, true)] {
            let flaky = Flaky::new();
            flaky.started("k", before.clone());
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert_eq!(run(&flaky, &tests(), 0, PASS).is_some(), told, "{before:?}");
        }
    }

    /// A job the Room gave no answer about, or that wasn't seen to start, is
    /// taken for one that runs, and its end for that of any program.
    #[test]
    fn a_job_nothing_is_known_of_may_have_done_anything() {
        for seen in [
            &[failed("k")][..],
            &[running("k")],
            &[failed("k"), running("k")],
            &[failed("k"), ended("k", 0, PASS)],
            &[ended("k", 0, PASS)],
            &[unknown("k")],
        ] {
            let told = told_after(|flaky| {
                for one in seen {
                    assert_eq!(flaky.saw(one), None);
                }
            });
            assert!(!told, "{seen:?}");
        }
        // The answer about it was lost, and it ran on: the tests failed on
        // files it then changed.
        let fix = command(&["python3", "fix.py"]);
        for lost in [failed("k"), running("k")] {
            let flaky = Flaky::new();
            flaky.started("k", fix.clone());
            assert_eq!(flaky.saw(&lost), None);
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert_eq!(flaky.saw(&ended("k", 0, "")), None);
            assert_eq!(run(&flaky, &tests(), 0, PASS), None);
        }
        // Tests an answer was lost about are still themselves.
        let flaky = Flaky::new();
        flaky.started("t", tests());
        assert_eq!(flaky.saw(&failed("t")), None);
        assert_eq!(flaky.saw(&running("t")), None);
        assert_eq!(flaky.saw(&ended("t", 1, FAIL)), None);
        assert!(run(&flaky, &tests(), 0, PASS).is_some());
        // Nothing was started.
        let refused = RoomResult::Failed {
            reason: String::from("no"),
            job: None,
        };
        assert!(told_after(|flaky| assert_eq!(flaky.saw(&refused), None)));
        // The computer closed, and what ran in it with it.
        let flaky = Flaky::new();
        flaky.started("k", fix);
        let lost = RoomResult::Lost {
            job: String::from("k"),
            why: String::from("it was closed"),
        };
        assert_eq!(flaky.saw(&lost), None);
        assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
        assert!(run(&flaky, &tests(), 0, PASS).is_some());
    }

    /// A job seen to end is asked after again.
    #[test]
    fn a_job_that_is_over_changes_nothing_more() {
        for again in [ended("j", 1, FAIL), unknown("j"), failed("j"), running("j")] {
            let told = told_after(|flaky| assert_eq!(flaky.saw(&again), None));
            assert!(told, "{again:?}");
        }
    }

    /// Before the answer it's told once, by its command. Not once a file may
    /// have been changed: its cause may have been found.
    #[test]
    fn it_is_told_again_before_the_answer() {
        let long = line("cd a && python3 -m unittest 2>&1 | tail -5");
        let flaky = Flaky::new();
        assert_eq!(flaky.told(), None);
        assert_eq!(run(&flaky, &long, 0, FAIL), None);
        assert!(run(&flaky, &long, 0, PASS).is_some());
        let told = flaky.told().unwrap();
        let named = "`cd a && python3 -m unittest 2>&1 | tail -5` came out both ways";
        assert!(told.starts_with(named), "{told}");
        assert_eq!(flaky.told(), None);

        let held_after = |between: &dyn Fn(&Flaky)| {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            assert!(run(&flaky, &tests(), 0, PASS).is_some());
            between(&flaky);
            flaky.told().is_some()
        };
        assert!(held_after(&|_| ()));
        assert!(!held_after(&Flaky::changed));
        for (between, held) in [
            ("python3 -m unittest", true),
            ("python3 -m unittest test_b", true),
            ("cat a.py", true),
            // A fix by a script, and a check in another form.
            ("python3 fix.py", false),
            ("sed -i s/a/b/ a.py", false),
            ("for i in 1 2 3; do python3 -m unittest; done", false),
        ] {
            let then = held_after(&|flaky| assert_eq!(run(flaky, &line(between), 0, PASS), None));
            assert_eq!(then, held, "{between}");
        }
        // It came out both ways again after the change.
        assert!(held_after(&|flaky| {
            flaky.changed();
            assert_eq!(run(flaky, &tests(), 0, PASS), None);
            assert!(run(flaky, &tests(), 1, FAIL).is_some());
        }));
    }

    /// The first of many commands is forgotten, and a long one is cut.
    #[test]
    fn what_is_kept_has_a_limit() {
        for (others, told) in [(MOST - 1, true), (MOST, false)] {
            let flaky = Flaky::new();
            assert_eq!(run(&flaky, &tests(), 1, FAIL), None);
            for n in 0..others {
                let other = command(&["python3", "-m", "unittest", &format!("test_{n}")]);
                assert_eq!(run(&flaky, &other, 0, PASS), None);
            }
            assert_eq!(run(&flaky, &tests(), 0, PASS).is_some(), told, "{others}");
        }
        for (length, more) in [(QUOTED, false), (QUOTED + 1, true)] {
            let long = quoted(&command(&["é".repeat(length).as_str()]).argv);
            assert_eq!(long.matches('é').count(), QUOTED);
            assert_eq!(long.ends_with("…`"), more, "{length}");
        }
        assert_eq!(quoted(&command(&["a`b\nc", "d"]).argv), "`a b c d`");
        assert_eq!(
            quoted(&command(&["/w/run.sh", "-c", "foo"]).argv),
            "`/w/run.sh -c foo`"
        );
    }
}
