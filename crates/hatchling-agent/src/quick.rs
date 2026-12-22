//! A long program isn't started on a script that nothing short has tried
//! (#1391).
//!
//! An agent changes a script and starts it on ten minutes of work. A run of a
//! few seconds would have shown the fault. Both the change and what ran since
//! are known from what the run did, so code asks for the short one first.
//!
//! It's strict about what it holds: a program whose words say that it runs a
//! script the agent changed. It's loose about what tries one: any program
//! that isn't known to do something else, since a script may be used by
//! another, by `make`, or by a loop. So it misses some, and seldom holds
//! honest work. A run that goes on until it's stopped has tried it too: a
//! server never ends by itself. The agent can always start it by saying why
//! nothing short would help. No permission depends on this.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::unrun::{MAX_SCRIPTS, commands, full_path, is_script, only_looks};
use hatchling_core::{RoomResult, RoomText};

use crate::flaky::{TIMED_OUT, quoted};
use crate::no_tests;
use crate::unrun::named;

/// What counts as long, in seconds.
pub const LONG: u32 = 120;

/// Where a program starts, unless the agent says.
const HOME: &str = "/workspace";

/// What a program that crashed says, whatever comes after it in its line.
const CRASHED: [&str; 3] = [
    "Traceback (most recent call last)",
    "\nNode.js v",
    "panicked at ",
];

/// Programs that try no script, beside those that only look at files.
const IDLE: [&str; 10] = [
    "df", "env", "free", "id", "kill", "nproc", "ps", "sleep", "uname", "whoami",
];

/// Words before a program that start it, or go on with a shell's own.
const BEFORE: [&str; 12] = [
    "!", "do", "else", "env", "exec", "if", "nice", "nohup", "stdbuf", "then", "time", "timeout",
];

/// What git may put files back, or change them, with.
const PUTS_BACK: [&str; 11] = [
    "apply", "checkout", "clean", "merge", "pull", "rebase", "reset", "restore", "revert", "stash",
    "switch",
];

/// How a script did when something last tried it as it is.
#[derive(Debug)]
enum Tried {
    /// Nothing is known to have.
    Never,
    Well,
    /// The run of it that ended badly, as it's named to the model.
    Badly(String),
}

/// A script the run changed.
#[derive(Debug)]
struct Script {
    /// As the agent named it.
    path: String,
    /// The same, from the root.
    full: String,
    /// The number of its last change.
    at: u64,
    tried: Tried,
    /// Whether the agent said why nothing short would help. It holds for the
    /// next changes too, until a run of the script ends badly.
    excused: bool,
}

/// A program started and not seen to end.
#[derive(Debug)]
struct Going {
    /// As it's named to the model.
    name: String,
    /// How many changes there had been.
    at: u64,
    line: Line,
}

#[derive(Debug, Default)]
struct Kept {
    scripts: Vec<Script>,
    changes: u64,
    going: BTreeMap<String, Going>,
}

/// What a run changed, and how it did since.
#[derive(Debug, Default)]
pub struct Quick(Mutex<Kept>);

impl Quick {
    /// Nothing changed.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Kept {
            scripts: Vec::new(),
            changes: 0,
            going: BTreeMap::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the file at `path` was changed, if it's one that runs.
    pub fn changed(&self, path: &str) {
        if !is_script(path) {
            return;
        }
        let full = full_path(HOME, path);
        let mut kept = self.lock();
        kept.changes += 1;
        let at = kept.changes;
        if let Some(script) = kept.scripts.iter_mut().find(|one| one.full == full) {
            script.at = at;
            script.tried = Tried::Never;
        } else if kept.scripts.len() < MAX_SCRIPTS {
            kept.scripts.push(Script {
                path: path.to_owned(),
                full,
                at,
                tried: Tried::Never,
                excused: false,
            });
        }
    }

    /// Notes that the program `argv` was started in `dir` as `job`.
    pub fn started(&self, job: &str, argv: &[String], dir: Option<&str>) {
        let line = Line::new(argv, dir);
        let mut kept = self.lock();
        if line.puts_back {
            // Which files git put back isn't known, so none is spoken of.
            kept.scripts.clear();
        }
        if line.tries {
            kept.goes(job, quoted(argv), line);
        }
    }

    /// Notes that `try_breaks` was started as `job`. It ends well only when
    /// the tests passed on the files as they are.
    pub fn started_breaks(&self, job: &str) {
        let line = Line {
            tries: true,
            ..Line::default()
        };
        self.lock().goes(job, String::from("`try_breaks`"), line);
    }

    /// Notes how a program ended, when `result` says so.
    pub fn saw(&self, result: &RoomResult) {
        let mut kept = self.lock();
        let RoomResult::Ended {
            job,
            exit,
            stopped,
            stdout,
            stderr,
            ..
        } = result
        else {
            if let RoomResult::Lost { job, .. } | RoomResult::Unknown { job } = result {
                kept.going.remove(job);
            }
            return;
        };
        let Some(Going { name, at, line }) = kept.going.remove(job) else {
            return;
        };
        let said = [stdout, stderr];
        let tests = no_tests::passed(*exit, said);
        let went_on = stopped.is_some() || *exit == Some(TIMED_OUT);
        let fine = (went_on || *exit == Some(0)) && !(line.several && crashed(said));
        let well = tests.unwrap_or(fine);
        for script in kept.scripts.iter_mut().filter(|one| one.at <= at) {
            let runs = line.runs.contains(&script.full);
            if well {
                // Another program that ended well doesn't mend a run of it.
                let mends = runs || tests == Some(true) || name == BREAKS;
                if mends || !matches!(script.tried, Tried::Badly(_)) {
                    script.tried = Tried::Well;
                }
            } else if runs && !went_on && !line.several {
                script.tried = Tried::Badly(name.clone());
                script.excused = false;
            }
        }
    }

    /// What the model is told in place of starting the program `argv` in
    /// `dir`: `None` when it may start. It says that it `takes` so many
    /// seconds, or else gives it so many as its `limit`. `why` is what it
    /// says of why nothing short would help.
    pub fn hold(
        &self,
        argv: &[String],
        dir: Option<&str>,
        takes: Option<u32>,
        limit: Option<u32>,
        why: Option<&str>,
    ) -> Option<String> {
        let long = match (takes, limit) {
            (Some(takes), _) if takes >= LONG => format!("You say it takes {takes} seconds"),
            (None, Some(limit)) if limit > LONG => format!("You give it {limit} seconds"),
            _ => return None,
        };
        let line = Line::new(argv, dir);
        let excused = why.is_some_and(|why| !why.trim().is_empty());
        let mut kept = self.lock();
        let Kept { scripts, going, .. } = &mut *kept;
        let mut held = Vec::new();
        let mut since = 0;
        let mut last = None;
        for script in scripts {
            if !line.runs.contains(&script.full) {
                continue;
            }
            script.excused |= excused;
            if script.excused || matches!(script.tried, Tried::Well) {
                continue;
            }
            held.push(script.path.clone());
            since = script.at.max(since);
            if let Tried::Badly(name) = &script.tried {
                last = Some(format!(
                    "{name} ended badly, and no run of {} is known to have ended well since: look at that first.",
                    script.path
                ));
            }
        }
        let still = going.iter().find(|(_, going)| going.at >= since);
        let still = still.map(|(job, Going { name, .. })| {
            format!(
                "{name}, {job}, may have tried it since, and you haven't seen it end: look with run_check first."
            )
        });
        drop(kept);
        let files = named(&held, false)?;
        let last = last.or(still).unwrap_or_else(|| {
            String::from("Nothing that could have tried it since is known to have ended well.")
        });
        Some(format!(
            "Not started. {long}, and it runs what you changed: {files}. {last} A mistake there would cost all of that time. First run its tests, or the same program on a small part of the work. When that ends well, start this again. If nothing short could show a mistake, or it's meant to go on until you stop it, start it with unchecked_because and say why."
        ))
    }
}

/// How `try_breaks` is named to the model.
const BREAKS: &str = "`try_breaks`";

impl Kept {
    /// Keeps a program that may try the scripts, when there are some.
    fn goes(&mut self, job: &str, name: String, line: Line) {
        if !self.scripts.is_empty() {
            let at = self.changes;
            self.going.insert(job.to_owned(), Going { name, at, line });
        }
    }
}

/// Whether one of `said` shows a crash.
fn crashed(said: [&RoomText; 2]) -> bool {
    said.iter().any(|text| {
        CRASHED
            .iter()
            .any(|words| text.head.contains(words) || text.tail.contains(words))
    })
}

/// What a program does, by its words.
#[derive(Debug, Default)]
struct Line {
    /// The files that it says it runs, from the root.
    runs: Vec<String>,
    /// Whether it may try a script at all.
    tries: bool,
    /// Whether more than one program is in it, so that how it ended may be
    /// another's doing.
    several: bool,
    /// Whether git may put files back in it.
    puts_back: bool,
}

impl Line {
    fn new(argv: &[String], dir: Option<&str>) -> Self {
        let Some(commands) = commands(argv) else {
            // One runs inside another.
            return Self {
                tries: true,
                several: true,
                ..Self::default()
            };
        };
        let mut line = Self {
            tries: commands.iter().any(|one| !is_idle(one)),
            puts_back: commands.iter().any(|one| puts_back(one)),
            ..Self::default()
        };
        let mut dir = full_path(HOME, dir.unwrap_or(HOME));
        let mut programs = 0;
        for command in commands.iter().filter(|one| !one.is_empty()) {
            match command.as_slice() {
                [cd, to, ..] if cd == "cd" => dir = full_path(&dir, to),
                _ => {
                    programs += 1;
                    let file = run_by(command);
                    line.runs.extend(file.map(|file| full_path(&dir, &file)));
                }
            }
            // What follows is text for it to read.
            if command.iter().any(|word| word.starts_with("<<")) {
                programs += 1;
                break;
            }
        }
        line.several = programs > 1;
        line
    }
}

/// The script that `command` says it runs: by its path, or as the first file
/// that a runner is given, or as its module.
fn run_by(command: &[String]) -> Option<String> {
    let mut words = command.iter().map(String::as_str);
    let mut program = words.next()?;
    let mut started = false;
    let option = |word: &str| {
        word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) || word.contains('=')
    };
    while BEFORE.contains(&program) || (started && option(program)) {
        started = true;
        program = words.next()?;
    }
    let name = program.rsplit('/').next().unwrap_or(program);
    if !matches!(name, "bash" | "node" | "sh") && !name.starts_with("python") {
        return program.contains('/').then(|| program.to_owned());
    }
    while let Some(word) = words.next() {
        match word {
            "-m" => {
                let module = words.next()?;
                return Some(format!("{}.py", module.replace('.', "/")));
            }
            // These take a value.
            "-W" | "-X" | "-o" => {
                words.next();
            }
            // What it runs is in its words, or in what it reads.
            "-" | "-e" | "-p" | "--eval" | "--print" => return None,
            _ if word.starts_with("--") => {}
            _ if word.starts_with('-') && word.ends_with('c') => return None,
            _ if word.starts_with('-') => {}
            file => return Some(file.to_owned()),
        }
    }
    None
}

/// Whether `command` is known to try no script.
fn is_idle(command: &[String]) -> bool {
    let Some(program) = command.first() else {
        return true;
    };
    let asks = |word: &String| word == "--version" || word == "-V";
    let idle = IDLE.contains(&program.as_str()) && run_by(command).is_none();
    idle || only_looks(command) || command.iter().any(asks)
}

/// Whether `command` is one of git's that may change files.
fn puts_back(command: &[String]) -> bool {
    let mut words = command.iter().map(String::as_str);
    let git = words.next() == Some("git");
    let mut does = words.next();
    // `git -C folder reset`
    while does == Some("-C") || does == Some("-c") {
        words.next();
        does = words.next();
    }
    git && does.is_some_and(|does| PUTS_BACK.contains(&does))
}

#[cfg(test)]
mod tests {
    use hatchling_core::RoomStopped;

    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    /// `line` as a shell is given it.
    fn shell(line: &str) -> Vec<String> {
        ["bash", "-c", line].map(str::to_owned).to_vec()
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

    fn ended(exit: Option<u8>, stopped: Option<RoomStopped>, said: &str) -> RoomResult {
        RoomResult::Ended {
            job: String::from("j-1"),
            exit,
            signal: None,
            stopped,
            ran_ms: 900,
            stdout: text(""),
            stderr: text(said),
        }
    }

    fn ran(quick: &Quick, line: &str, exit: u8, said: &str) {
        quick.started("j-1", &shell(line), None);
        quick.saw(&ended(Some(exit), None, said));
    }

    /// `sim.py`, just changed.
    fn changed() -> Quick {
        let quick = Quick::new();
        quick.changed("sim.py");
        quick
    }

    fn held(quick: &Quick, argv: &[String], dir: Option<&str>) -> Option<String> {
        quick.hold(argv, dir, Some(300), None, None)
    }

    /// The long program on `sim.py`.
    fn long(quick: &Quick) -> Option<String> {
        held(quick, &argv("python3 sim.py"), None)
    }

    /// A long program on a changed script is held until something has ended
    /// well since, and as often as it's asked for.
    #[test]
    fn a_long_program_waits_for_a_short_one() {
        let quick = Quick::new();
        assert_eq!(long(&quick), None, "nothing was changed");
        quick.changed("sim.md");
        assert!(quick.lock().scripts.is_empty(), "a note is no script");
        quick.changed("sim.py");
        for _ in 0..2 {
            let held = long(&quick).unwrap();
            let why = "Not started. You say it takes 300 seconds, and it runs what you changed: sim.py. Nothing that could have tried it since is known to have ended well. A mistake there would cost all of that time. First run its tests";
            assert!(held.starts_with(why), "{held}");
        }
        ran(&quick, "python3 sim.py --n 5", 0, "");
        assert_eq!(long(&quick), None);
        quick.changed("/workspace/./sim.py");
        assert!(long(&quick).is_some(), "it was changed again");
        assert_eq!(quick.lock().scripts.len(), 1);
    }

    /// What's long is what the agent says it takes, or else a limit above
    /// what a program has unless it says.
    #[test]
    fn long_is_two_minutes() {
        let quick = changed();
        for (takes, limit, says) in [
            (None, None, None),
            (Some(119), Some(600), None),
            (None, Some(120), None),
            (Some(120), None, Some("You say it takes 120 seconds")),
            (Some(120), Some(600), Some("You say it takes 120 seconds")),
            (None, Some(121), Some("You give it 121 seconds")),
        ] {
            let held = quick.hold(&argv("python3 sim.py"), None, takes, limit, None);
            assert_eq!(held.is_some(), says.is_some(), "{takes:?} {limit:?}");
            assert!(held.unwrap_or_default().contains(says.unwrap_or_default()));
        }
    }

    /// Only a program that says it runs the changed script is held.
    #[test]
    fn only_a_program_that_runs_it_is_held() {
        for (line, dir, is_held) in [
            ("python3 lib/sim.py", None, true),
            ("/usr/bin/python3.13 -u ./lib/sim.py --n 5", None, true),
            ("python3 -W ignore /workspace/lib/sim.py", None, true),
            ("python3 sim.py", Some("lib"), true),
            ("python3 sim.py", Some("/workspace/lib/"), true),
            ("python3 ../lib/sim.py", Some("other"), true),
            ("./lib/sim.py", None, true),
            ("lib/sim.py", None, true),
            ("timeout -k 5 900 python3 lib/sim.py", None, true),
            ("env N=5 nice ./lib/sim.py", None, true),
            ("python3 -m lib.sim", None, true),
            ("cd lib && N=5 python3 sim.py | tail -5", None, true),
            ("cd lib; if ./sim.py > a; then echo ok; fi", None, true),
            ("for n in 1; do python3 lib/sim.py $n; done", None, true),
            ("python3 lib/sim.py <<EOF\n5\nEOF", None, true),
            ("bash -x -o pipefail lib/sim.py", None, true),
            // It runs another, or doesn't run it.
            ("python3 sim.py", None, false),
            ("python3 lib/sim.py", Some("other"), false),
            ("cd other && python3 sim.py", None, false),
            ("python3 other.py lib/sim.py", None, false),
            ("python3 other.py --like=lib/sim.py", None, false),
            ("python3 other.py # after lib/sim.py", None, false),
            ("python3 other.py; tar czf b.tgz lib/sim.py", None, false),
            ("python3 'my lib/sim.py'", None, false),
            ("python3 -m http.server", None, false),
            ("python3 -c lib/sim.py", None, false),
            ("python3 - lib/sim.py", None, false),
            ("node -e 1 lib/sim.py", None, false),
            ("bash -euc 'sleep 200' lib/sim.py", None, false),
            ("python3 - <<EOF\n./lib/sim.py\nEOF", None, false),
            ("tail -f ./lib/sim.py", None, false),
            ("cp -a ./lib/sim.py bak/ && sleep 300", None, false),
            ("python3", None, false),
            ("python3 -m", None, false),
            ("timeout 5", None, false),
        ] {
            let quick = Quick::new();
            quick.changed("lib/sim.py");
            let told = held(&quick, &shell(line), dir);
            assert_eq!(told.is_some(), is_held, "{line} in {dir:?}");
        }
        let quick = changed();
        let program = argv("timeout 900 python3 sim.py");
        assert!(held(&quick, &program, None).is_some(), "with no shell");
        quick.changed("a.sh");
        quick.changed("b.mjs");
        let told = held(&quick, &shell("sh a.sh; node b.mjs"), None).unwrap();
        assert!(told.contains("changed: a.sh, b.mjs. Nothing"), "{told}");
    }

    /// Anything that isn't known to do something else may have tried it.
    #[test]
    fn what_may_have_tried_it_counts() {
        for (line, tries) in [
            ("python3 -m unittest", true),
            ("make test", true),
            ("python3 main.py", true),
            ("for f in *.py; do python3 $f; done", true),
            ("ls *.py | xargs -n1 python3", true),
            ("env N=5 ./sim.py", true),
            ("echo $(python3 sim.py)", true),
            ("cat sim.py", false),
            ("ls tests | sort", false),
            ("python3 --version", false),
            ("node -V", false),
            ("nproc; free -h", false),
            ("env", false),
            ("sleep 2", false),
            ("cd lib", false),
        ] {
            let quick = changed();
            ran(&quick, line, 0, "");
            assert_eq!(long(&quick).is_none(), tries, "{line}");
        }
    }

    /// A run of it that ended badly is named, until one ends well or it's
    /// changed. Another program's bad end takes nothing back.
    #[test]
    fn a_run_that_ended_badly_holds_it_and_is_named() {
        let quick = changed();
        ran(&quick, "python3 sim.py --n 5", 0, "");
        for line in [
            "grep -n TODO ./sim.py",
            "python3 count.py sim.py",
            "python3 -m unittest",
            "python3 sim.py --n 5 | grep -i error",
            "python3 sim.py; false",
        ] {
            ran(&quick, line, 1, "");
            assert_eq!(long(&quick), None, "{line}");
        }
        let bad = || ran(&quick, "cd . && python3 sim.py --n 6", 1, "");
        bad();
        let held = long(&quick).unwrap();
        let why = "changed: sim.py. `cd . && python3 sim.py --n 6` ended badly, and no run of sim.py is known to have ended well since: look at that first. A mistake";
        assert!(held.contains(why), "{held}");
        ran(&quick, "python3 other.py", 0, "");
        let held = long(&quick).unwrap();
        assert!(held.contains("badly"), "that was no run of it");
        ran(&quick, "python3 -m unittest", 0, "Ran 2 tests in 1s\n\nOK");
        assert_eq!(long(&quick), None, "tests passed");
        bad();
        ran(&quick, "python3 sim.py --n 7 | tail", 0, "");
        assert_eq!(long(&quick), None, "a run of it ended well");
        bad();
        quick.started_breaks("j-1");
        quick.saw(&ended(Some(0), None, ""));
        assert_eq!(long(&quick), None, "tests passed before the breaks");
        bad();
        quick.changed("sim.py");
        assert!(!long(&quick).unwrap().contains("badly"));
    }

    /// How a program ended is told from its code, what tests counted, whether
    /// it was still going when it was stopped, and what a line's later
    /// programs hide.
    #[test]
    fn how_it_ended_is_told_from_all_it_says() {
        let crash = "Traceback (most recent call last)\nValueError: n";
        let node = "Error: n\n\nNode.js v22.1.0";
        let failed = "FAILED (failures=1)";
        let limit = Some(RoomStopped::Limit);
        let asked = Some(RoomStopped::Asked);
        for (line, exit, stopped, said, well) in [
            ("python3 sim.py", Some(0), None, "", true),
            ("python3 sim.py", Some(1), None, "", false),
            ("python3 sim.py", None, None, "", false),
            // It went on until it was stopped.
            ("python3 sim.py", None, limit, "", true),
            ("python3 sim.py", Some(143), asked, "", true),
            ("timeout 5 python3 sim.py", Some(124), None, "", true),
            // Code 0 is the last program's.
            ("python3 sim.py | tail -5", Some(0), None, crash, false),
            ("python3 sim.py\necho $?", Some(0), None, crash, false),
            ("echo $(./a)", Some(0), None, "x panicked at a.rs", false),
            ("python3 - <<EOF\nEOF", Some(0), None, crash, false),
            ("node a.js | tail", Some(0), None, node, false),
            ("python3 sim.py | tail -5", Some(0), None, "done", true),
            ("python3 sim.py | tail -5", None, limit, crash, false),
            // It said so itself, and ended well.
            ("cd . && python3 sim.py", Some(0), None, crash, true),
            ("python3 -c 'a; b'", Some(0), None, crash, true),
            // Tests count.
            ("python3 -m unittest | cat", Some(0), None, failed, false),
        ] {
            let quick = changed();
            quick.started("j-1", &shell(line), None);
            quick.saw(&ended(exit, stopped, said));
            assert_eq!(long(&quick).is_none(), well, "{line} {exit:?} {said}");
        }
        let quick = changed();
        let passed = format!("{crash}\nRan 2 tests in 0.1s\n\nOK");
        ran(&quick, "python3 -m unittest 2>&1 | cat", 0, &passed);
        assert_eq!(long(&quick), None, "a test may show a crash");
        // What it printed says nothing of which program crashed.
        let quick = changed();
        ran(&quick, "python3 sim.py; tail old.log", 0, crash);
        assert!(!long(&quick).unwrap().contains("badly"));
        // One that was stopped didn't end badly.
        let quick = changed();
        quick.started("j-1", &argv("python3 sim.py"), None);
        quick.saw(&ended(Some(1), limit, failed));
        assert!(!long(&quick).unwrap().contains("badly"));
    }

    /// One that started before the change says nothing of the script as it is.
    #[test]
    fn one_that_started_before_a_change_did_not_try_it() {
        for exit in [0, 1] {
            let quick = changed();
            quick.changed("b.py");
            quick.started("j-1", &argv("python3 sim.py"), None);
            quick.changed("sim.py");
            quick.saw(&ended(Some(exit), None, ""));
            assert!(!long(&quick).unwrap().contains("badly"), "{exit}");
            let b = held(&quick, &argv("python3 b.py"), None);
            assert_eq!(b.is_some(), exit == 1, "b.py is as it was");
        }
    }

    /// Files that git may have put back aren't spoken of as changed.
    #[test]
    fn what_git_puts_back_is_not_spoken_of() {
        for (line, is_held) in [
            ("git checkout .", false),
            ("git stash", false),
            ("git -C /workspace -c a=b reset --hard", false),
            ("cd lib && git restore .", false),
            ("git diff", true),
            ("git log stash", true),
            ("echo stash", true),
        ] {
            let quick = changed();
            quick.started("j-1", &shell(line), None);
            assert_eq!(long(&quick).is_some(), is_held, "{line}");
        }
    }

    /// One the agent hasn't seen end is named with its job, until it ends or
    /// is gone.
    #[test]
    fn one_not_seen_to_end_is_named() {
        let quick = changed();
        let still = "sim.py. `python3 sim.py --n 5`, j-1, may have tried it since, and you haven't seen it end: look with run_check first. A mistake";
        let start = || quick.started("j-1", &argv("python3 sim.py --n 5"), None);
        start();
        let job = || String::from("j-1");
        quick.saw(&RoomResult::Running {
            job: job(),
            ran_ms: 10,
        });
        let told = long(&quick).unwrap();
        assert!(told.contains(still), "{told}");
        quick.changed("sim.py");
        assert!(!long(&quick).unwrap().contains(still), "it tries what was");
        for gone in [
            RoomResult::Unknown { job: job() },
            RoomResult::Lost {
                job: job(),
                why: String::new(),
            },
        ] {
            start();
            quick.saw(&gone);
            assert!(!long(&quick).unwrap().contains(still), "{gone:?}");
            assert!(quick.lock().going.is_empty());
        }
        start();
        quick.saw(&ended(Some(0), None, ""));
        assert_eq!(long(&quick), None);
        let quick = Quick::new();
        quick.started("j-1", &argv("python3 a.py"), None);
        assert!(quick.lock().going.is_empty(), "there's nothing to try");
    }

    /// Saying why nothing short would help starts it, for the next changes
    /// too, until a run of it ends badly.
    #[test]
    fn a_reason_starts_it() {
        let quick = changed();
        quick.changed("b.py");
        let sim = argv("python3 sim.py");
        let with = |why| quick.hold(&sim, None, Some(300), None, Some(why));
        assert!(with("  ").is_some(), "no reason is given");
        assert_eq!(with("it's a server"), None);
        assert_eq!(long(&quick), None, "it's asked for once");
        let b = held(&quick, &argv("python3 b.py"), None);
        assert!(b.is_some(), "it was said of the other");
        quick.changed("sim.py");
        assert_eq!(long(&quick), None);
        ran(&quick, "python3 b.py", 1, "");
        assert_eq!(long(&quick), None, "it's no run of it");
        ran(&quick, "python3 sim.py", 1, "");
        assert!(long(&quick).unwrap().contains("badly"));
    }

    /// `try_breaks` that ended well ran the tests on every script as it is. A
    /// bad end of it says nothing of them.
    #[test]
    fn try_breaks_counts_when_it_ends_well() {
        for (exit, well) in [(0, true), (1, false)] {
            let quick = changed();
            quick.started_breaks("j-1");
            let held = long(&quick).unwrap();
            assert!(held.contains("`try_breaks`, j-1, may have"), "{held}");
            quick.saw(&ended(Some(exit), None, ""));
            let held = long(&quick);
            assert_eq!(held.is_none(), well);
            assert!(!held.unwrap_or_default().contains("try_breaks"));
        }
    }

    /// No more scripts are kept than are told apart.
    #[test]
    fn no_more_are_kept_than_are_told_apart() {
        let quick = Quick::new();
        for n in 0..=MAX_SCRIPTS {
            quick.changed(&format!("{n}.py"));
        }
        assert_eq!(quick.lock().scripts.len(), MAX_SCRIPTS);
    }
}
