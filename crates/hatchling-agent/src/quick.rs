//! A long program isn't started on a script that nothing short has tried
//! (#1391).
//!
//! An agent changes a script and starts it on ten minutes of work. A run of a
//! few seconds would have shown the fault. Both the change and what ran since
//! are known from what the run did, so code asks for the short one first.
//!
//! It's strict about what it holds: a program whose words say that it runs a
//! script the agent changed. Of a shell's line only the plain part says so:
//! where a program starts, or whether it does, isn't guessed past a branch.
//! It's loose about what tries one: any program that isn't known to do
//! something else, since a script may be used by another, by `make`, or by a
//! loop. So it misses some, and seldom holds honest work. A run that goes on until it's stopped has tried it too: a
//! server never ends by itself. The agent can always start it by saying why
//! nothing short would help. No permission depends on this.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::unrun::{MAX_SCRIPTS, commands, full_path, given_line, is_script, only_looks};
use hatchling_core::{RoomResult, RoomText};

use crate::flaky::{TIMED_OUT, quoted};
use crate::hidden::{check, may_show_others, parts};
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
const IDLE: [&str; 20] = [
    ":", "df", "env", "free", "id", "kill", "ln", "nproc", "pip", "pip3", "pkill", "ps", "sleep",
    "tar", "trap", "umask", "uname", "unset", "wait", "whoami",
];

/// Python's modules that run no script, though they may be given one.
const IDLE_MODULES: [&str; 4] = ["compileall", "json.tool", "pip", "py_compile"];

/// The signals that ask a program to end: SIGINT and SIGTERM.
const ASKED: [u8; 2] = [2, 15];

/// The one that ends it without asking: SIGKILL.
const KILLED: u8 = 9;

/// The longest path that's followed, as Linux has it.
const MAX_PATH: usize = 4096;

/// Words before a program that start it, or go on with a shell's own.
const BEFORE: [&str; 10] = [
    "!", "do", "env", "exec", "if", "nice", "nohup", "stdbuf", "time", "timeout",
];

/// Words that start a part of a shell's line that may not run.
const BRANCHES: [&str; 5] = ["[[", "case", "elif", "else", "then"];

/// Programs that are asked something: what comes after an `&&` hangs on it.
const ASKS: [&str; 9] = [
    "[", "cmp", "command", "diff", "false", "grep", "pgrep", "test", "which",
];

/// Words that change the folder of what comes after them.
const MOVES: [&str; 3] = ["cd", "popd", "pushd"];

/// How a script did when something last tried it as it is.
#[derive(Debug)]
enum Tried {
    /// Nothing is known to have.
    Never,
    Well,
    /// A program that names it, and ended with exit 0, which may hide how that
    /// part of it ended (#829). As it's named to the model.
    Hidden(String),
    /// The run of it that ended badly, as it's named to the model.
    Badly(String),
}

/// Whether the agent said why nothing short would help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Excused {
    No,
    /// For the next changes too, until a run of the script ends badly.
    Yes,
    /// It was told of a bad end and said so all the same: a check may say
    /// what it found with its code. Until the script is changed.
    BadEndsToo,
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
    excused: Excused,
    /// The number of the last program that ended well on it as it is.
    good: u64,
}

/// A program started and not seen to end.
#[derive(Debug)]
struct Going {
    /// As it's named to the model.
    name: String,
    /// How many changes there had been.
    at: u64,
    /// Its own number, in the order they were started.
    start: u64,
    line: Line,
}

#[derive(Debug, Default)]
struct Kept {
    scripts: Vec<Script>,
    changes: u64,
    starts: u64,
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
            starts: 0,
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
            if script.excused == Excused::BadEndsToo {
                script.excused = Excused::Yes;
            }
        } else if kept.scripts.len() < MAX_SCRIPTS {
            kept.scripts.push(Script {
                path: path.to_owned(),
                full,
                at,
                tried: Tried::Never,
                excused: Excused::No,
                good: 0,
            });
        }
    }

    /// Notes that the program `argv` was started in `dir` as `job`.
    pub fn started(&self, job: &str, argv: &[String], dir: Option<&str>) {
        let line = Line::new(argv, dir);
        let mut kept = self.lock();
        kept.scripts.retain_mut(|one| {
            // One that was put back isn't spoken of until it's changed again.
            // Why it was excused holds for that too.
            if line.puts_back(&one.full) {
                one.at = u64::MAX;
                one.tried = Tried::Well;
            }
            one.at != u64::MAX || one.excused != Excused::No
        });
        if line.tries {
            kept.goes(job, quoted(argv), line);
        }
    }

    /// Notes that `try_breaks` was started as `job`. It ends well only when
    /// the tests passed on the files as they are.
    pub fn started_breaks(&self, job: &str) {
        let line = Line {
            zero: Zero {
                shown: true,
                ..Zero::default()
            },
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
            signal,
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
        let Some(ended) = kept.going.remove(job) else {
            return;
        };
        let Going {
            name,
            at,
            start,
            line,
        } = ended;
        let said = [stdout, stderr];
        // It shows how the tests failed on each break that they caught.
        let tests = (name != BREAKS)
            .then_some(said)
            .and_then(|said| no_tests::passed(*exit, said))
            .filter(|passed| !*passed || !line.zero.others);
        // A shell says a signal as a code above 128.
        let by = |ends: u8| *signal == Some(ends) || *exit == Some(128 + ends);
        let went_on = stopped.is_some() || *exit == Some(TIMED_OUT) || ASKED.into_iter().any(by);
        let fine = (went_on || *exit == Some(0)) && !(line.several && crashed(said));
        let bad = !went_on && !line.several && !by(KILLED) && *exit != Some(0);
        for script in kept.scripts.iter_mut().filter(|one| one.at <= at) {
            let shown = went_on || line.shows(&script.full);
            if tests.unwrap_or(fine && shown) {
                // One that doesn't name it doesn't mend a bad run of it.
                let mends = line.names(&script.full) || tests == Some(true) || name == BREAKS;
                if mends || !matches!(script.tried, Tried::Badly(_)) {
                    script.tried = Tried::Well;
                    script.good = start.max(script.good);
                }
            } else if tests.is_none() && fine {
                if matches!(script.tried, Tried::Never) && line.names(&script.full) {
                    script.tried = Tried::Hidden(name.clone());
                }
            } else if bad && start > script.good && line.runs.contains(&script.full) {
                script.tried = Tried::Badly(name.clone());
                if script.excused == Excused::Yes {
                    script.excused = Excused::No;
                }
            }
        }
    }

    /// Whether the agent changed the script at `path`, from whatever folder
    /// that's named.
    pub fn wrote(&self, path: &str) -> bool {
        let path = full_path("/", path);
        let kept = self.lock();
        kept.scripts.iter().any(|one| one.full.ends_with(&path))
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
        let (mut held, mut full) = (Vec::new(), Vec::new());
        let mut since = 0;
        let mut last = None;
        for script in scripts {
            if !line.runs.contains(&script.full) || line.puts_back(&script.full) {
                continue;
            }
            if excused && matches!(script.tried, Tried::Badly(_)) {
                script.excused = Excused::BadEndsToo;
            } else if excused && script.excused == Excused::No {
                script.excused = Excused::Yes;
            }
            if script.excused != Excused::No || matches!(script.tried, Tried::Well) {
                continue;
            }
            held.push(script.path.clone());
            full.push(script.full.clone());
            since = script.at.max(since);
            if let Tried::Badly(name) = &script.tried {
                last = Some(format!(
                    "{name} ended badly, and no run of {} is known to have ended well since: look at that first.",
                    script.path
                ));
            } else if let (None, Tried::Hidden(name)) = (&last, &script.tried) {
                last = Some(format!(
                    "{name} ended with exit 0, but it isn't clear from that line how the part that tried it ended: run that part alone."
                ));
            }
        }
        let still = going.iter().find(|(_, one)| {
            let names = || full.iter().any(|script| one.line.names(script));
            one.at >= since && (one.name == BREAKS || names())
        });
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
            self.starts += 1;
            let going = Going {
                name,
                at: self.changes,
                start: self.starts,
                line,
            };
            self.going.insert(job.to_owned(), going);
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
    /// Whether git may put files back in it. Which ones isn't known.
    git: bool,
    /// What it copies or moves another over, from the root. One that ends in
    /// `/` is a folder, whose files may all be.
    written: Vec<String>,
    /// All its words.
    words: String,
    /// Whose its exit 0 is.
    zero: Zero,
}

/// Whose the exit 0 of a program is, and whose end it hides (#829).
#[derive(Debug, Default)]
struct Zero {
    /// Whether it's of one that may try a script.
    shown: bool,
    /// The files that it runs by name whose end it shows, and those whose end
    /// it hides. From the root, if they're named from `/workspace`.
    ends: Vec<String>,
    hides: Vec<String>,
    /// Whether the closing words of tests in what it prints may leave out
    /// some of its tests.
    others: bool,
    /// Whether it hides how some of its tests ended.
    tests: bool,
}

impl Zero {
    fn new(argv: &[String]) -> Self {
        let mut zero = Self {
            others: may_show_others(argv, |_| false),
            ..Self::default()
        };
        for part in parts(argv).unwrap_or_default() {
            let file = run_by(&part.words).map(|file| full_path("/", &file));
            if part.shown() {
                zero.shown |= !is_idle(&part.words);
                zero.ends.extend(file);
            } else {
                let check = check(&part.words, |_| false);
                zero.tests |= check.is_some_and(|name| name.contains("test"));
                zero.hides.extend(file);
            }
        }
        zero
    }
}

impl Line {
    fn new(argv: &[String], dir: Option<&str>) -> Self {
        let words = argv.join(" ");
        let zero = Zero::new(argv);
        let given = given_line(argv).map(without_texts);
        let all = given
            .as_deref()
            .map_or_else(|| commands(argv), |line| commands(&as_given(line)));
        let Some(all) = all else {
            // One runs inside another.
            let known = given.as_deref().and_then(with_inner);
            return Self {
                tries: !known.iter().flatten().all(|one| is_idle(one)) || known.is_none(),
                several: true,
                git: known.iter().flatten().any(|one| puts_back(one)),
                words,
                zero,
                ..Self::default()
            };
        };
        let mut line = Self {
            tries: all.iter().any(|one| !is_idle(one)),
            git: all.iter().any(|one| puts_back(one)),
            words,
            zero,
            ..Self::default()
        };
        let plain = match given.as_deref() {
            Some(given) if given.contains(['&', '|']) => {
                let sure = that_runs(given);
                line.several = sure.len() < given.len();
                commands(&as_given(sure)).unwrap_or_default()
            }
            _ => all,
        };
        let strays = given.as_deref().is_some_and(strays);
        line.follow(&plain, full_path(HOME, dir.unwrap_or(HOME)), strays);
        line
    }

    /// Notes what `commands` run and write, one after another from the folder
    /// `dir`, for as long as that's known. `strays` is whether a `cd` may say
    /// nothing of what comes after it.
    fn follow(&mut self, commands: &[Vec<String>], mut dir: String, strays: bool) {
        let mut programs = 0;
        for command in commands {
            let Some(first) = command.first() else {
                continue;
            };
            let moves = |word: &String| MOVES.contains(&word.as_str());
            if BRANCHES.contains(&first.as_str()) || command.iter().skip(1).any(moves) {
                self.several = true;
                break;
            }
            if moves(first) {
                let to = command.get(1).filter(|to| is_plain(to));
                dir = to.map_or_else(String::new, |to| full_path(&dir, to));
                if strays || dir.is_empty() || dir.len() > MAX_PATH {
                    self.several = true;
                    break;
                }
                continue;
            }
            programs += 1;
            // A shell in it may run more than one.
            self.several |= command.iter().skip(1).any(|word| word == "-c")
                && command
                    .iter()
                    .any(|word| matches!(name_of(word), "bash" | "sh"));
            self.written.extend(copied_over(command, &dir));
            let file = run_by(command);
            self.runs.extend(file.map(|file| full_path(&dir, &file)));
        }
        self.several |= programs > 1;
    }

    /// Whether its exit 0 shows how a program that may have tried the script
    /// at `path` ended.
    fn shows(&self, path: &str) -> bool {
        let is_it = |files: &[String]| files.iter().any(|file| path.ends_with(file.as_str()));
        // What runs inside another isn't looked at: `echo $(./a.py)`.
        let inside = self.words.contains(['`']) || self.words.contains("$(");
        let hidden = self.zero.tests || is_it(&self.zero.hides) || (inside && self.names(path));
        is_it(&self.zero.ends) || (self.zero.shown && !hidden)
    }

    /// Whether it may put the script at `path` back, or another over it.
    fn puts_back(&self, path: &String) -> bool {
        let over = |one: &String| one == path || (one.ends_with('/') && path.starts_with(one));
        self.git || self.written.iter().any(over)
    }

    /// Whether its words name the script at `path`, as a file or a module:
    /// `test_sim` does, and `simulate` doesn't.
    fn names(&self, path: &str) -> bool {
        let file = name_of(path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let ends = |c: Option<char>| !c.is_some_and(char::is_alphabetic);
        self.words.match_indices(stem).any(|(at, _)| {
            let before = self.words.get(..at).and_then(|text| text.chars().last());
            let after = self.words.get(at + stem.len()..);
            ends(before) && ends(after.and_then(|text| text.chars().next()))
        })
    }
}

/// `line` as a shell is given it.
fn as_given(line: &str) -> [String; 3] {
    ["sh", "-c", line].map(str::to_owned)
}

/// Whether `folder` is named as it is, and not by what a shell makes of it.
fn is_plain(folder: &str) -> bool {
    !folder.starts_with(['-', '+', '~']) && !folder.contains(['$', '*', '?'])
}

/// The start of a shell's `line` whose programs all run, unless one fails that
/// isn't there to be asked: not what comes after `[ -f a ] &&`, nor after an
/// `||` that does more than end the line or pass over it.
fn that_runs(line: &str) -> &str {
    for (at, _) in line.match_indices(['&', '|']) {
        let before = line.get(..at).unwrap_or_default();
        let asked = || {
            let last = before.rsplit([';', '|', '&', '\n', '(', '{']).next();
            let mut words = last.unwrap_or_default().split_whitespace();
            let program = words.find(|word| !BEFORE.contains(word));
            program.is_some_and(|word| ASKS.contains(&name_of(word)))
        };
        let after = line.get(at + 2..).unwrap_or_default().trim_start();
        let runs = match line.get(at..at + 2) {
            Some("&&") => !asked(),
            Some("||") => match after.split([' ', '\n', ';', '&', '|', ')']).next() {
                Some("true" | ":") => true,
                Some("exit" | "return") => !asked(),
                _ => false,
            },
            _ => true,
        };
        if !runs {
            return before;
        }
    }
    line
}

/// The commands of a shell's `line` with those that run inside another, as in
/// `git commit -m "$(cat a.md)"`. `None` when they can't be told apart.
fn with_inner(line: &str) -> Option<Vec<Vec<String>>> {
    let mut all = commands(&as_given(&line.replace("$(", "(")))?;
    for inner in line.split("$(").skip(1) {
        let inner = inner.split(')').next().unwrap_or(inner);
        for one in inner.split(['|', ';', '&', '\n']) {
            all.push(one.split_whitespace().map(str::to_owned).collect());
        }
    }
    Some(all)
}

/// A shell's `line` without the texts that it gives its programs to read, as
/// `cat > a.md <<END` does. One that never ends is left as it is.
pub(crate) fn without_texts(line: &str) -> String {
    let lines: Vec<&str> = line.split('\n').collect();
    let mut rest = lines.as_slice();
    let mut kept = Vec::new();
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        let mut first = (*first).to_owned();
        while let Some((before, end, on)) = text_in(&first) {
            let ends = |one: &&str| one.trim_start_matches('\t') == end;
            let Some(at) = rest.iter().position(ends) else {
                break;
            };
            rest = rest.get(at + 1..).unwrap_or_default();
            first = format!("{before} {on}");
        }
        kept.push(first);
    }
    kept.join("\n")
}

/// What stands before the mark of a text to read in `line`, the word that
/// ends the text, and what stands after the mark.
fn text_in(line: &str) -> Option<(&str, String, &str)> {
    let (before, mark) = line.split_once("<<")?;
    let mark = mark.strip_prefix('-').unwrap_or(mark).trim_start();
    let ends = |c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | ')');
    let (word, on) = mark.split_at(mark.find(ends).unwrap_or(mark.len()));
    let word = word.replace(['\'', '"', '\\'], "");
    (!word.is_empty()).then_some((before, word, on))
}

/// What `command`, started in `dir`, copies or moves another over.
fn copied_over(command: &[String], dir: &str) -> Vec<String> {
    let mut words = command.iter().map(String::as_str);
    if !words
        .next()
        .is_some_and(|word| matches!(name_of(word), "cp" | "mv"))
    {
        return Vec::new();
    }
    let (mut into, mut files) = (None, Vec::new());
    while let Some(word) = words.next() {
        if matches!(word, "-t" | "--target-directory") {
            into = words.next();
        } else if word.ends_with(['>', '<']) {
            // Where its output goes.
            words.next();
        } else if !word.starts_with('-') && !word.contains(['>', '<']) {
            files.push(word);
        }
    }
    let mut over = Vec::new();
    if into.is_none() {
        into = files.pop();
        over.extend(
            into.filter(|_| !files.is_empty())
                .map(|to| full_path(dir, to)),
        );
    }
    let to = into.unwrap_or(".");
    for file in files {
        // Which files these are isn't known.
        if file.contains(['*', '?', '{', '$']) {
            over.push(format!("{}/", full_path(dir, to)));
        }
        // Of `bak/.` that's the whole folder `to`.
        let inside = full_path(dir, &format!("{to}/{}", name_of(file)));
        over.push(format!("{inside}/"));
        over.push(inside);
    }
    over
}

/// Whether a `cd` in the shell's `line` may be one of brackets, or of a part
/// that goes on beside the rest, and so say nothing of what comes after.
fn strays(line: &str) -> bool {
    let line = line.replace("&&", "").replace(">&", "").replace("&>", "");
    line.contains(['(', '&'])
}

/// The last part of a path.
pub(crate) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The script that `command` says it runs: by its path, or as the first file
/// that a runner is given, or as its module.
pub(crate) fn run_by(command: &[String]) -> Option<String> {
    let mut words = command.iter().map(String::as_str);
    let mut program = words.next()?;
    let mut started = false;
    let option = |word: &str| {
        word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) || word.contains('=')
    };
    while BEFORE.contains(&name_of(program)) || (started && option(program)) {
        // These take a value: `timeout -s INT`, `env -u N`.
        if matches!(program, "-k" | "-s" | "-u") {
            words.next();
        }
        started = true;
        program = words.next()?;
    }
    let name = name_of(program);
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
pub(crate) fn is_idle(command: &[String]) -> bool {
    let Some(program) = command.first() else {
        return true;
    };
    let asks = |word: &String| matches!(word.as_str(), "--help" | "--version");
    let idle = IDLE.contains(&program.as_str()) && run_by(command).is_none();
    let module = command.iter().skip_while(|word| *word != "-m").nth(1);
    let idle = idle || module.is_some_and(|name| IDLE_MODULES.contains(&name.as_str()));
    let version = command.get(1).is_some_and(|word| word == "-V");
    idle || version || only_looks(command) || command.iter().any(asks)
}

/// Whether `command` is one of git's that may change files.
fn puts_back(command: &[String]) -> bool {
    let mut words = command.iter().map(String::as_str);
    let git = words.next().map(name_of) == Some("git");
    let mut does = words.next();
    // `git -C folder --no-pager reset`
    while let Some(option) = does.filter(|word| word.starts_with('-')) {
        if matches!(option, "-C" | "-c") {
            words.next();
        }
        does = words.next();
    }
    let Some(does) = does.filter(|_| git) else {
        return false;
    };
    let rest: Vec<&str> = words.collect();
    let has = |some: &[&str]| rest.iter().any(|word| some.contains(word));
    match does {
        "apply" => !has(&["--check", "--stat"]),
        "checkout" => !has(&["-b"]),
        "clean" => !has(&["-n", "--dry-run"]),
        "reset" => has(&["--hard", "--keep", "--merge"]),
        "restore" => !has(&["--staged"]) || has(&["--worktree"]),
        "stash" => !matches!(rest.first(), Some(&("list" | "show"))),
        "switch" => !has(&["-c"]),
        does => matches!(
            does,
            "am" | "cherry-pick" | "merge" | "pull" | "rebase" | "revert"
        ),
    }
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

    /// Whether a long run of `line` in `dir` is held, with `lib/sim.py` changed.
    fn holds(line: &str, dir: Option<&str>) -> bool {
        let quick = Quick::new();
        quick.changed("lib/sim.py");
        held(&quick, &shell(line), dir).is_some()
    }

    /// Only a program that says it runs the changed script is held.
    #[test]
    fn a_program_that_runs_it_is_held() {
        for (line, dir) in [
            ("python3 lib/sim.py", None),
            ("/usr/bin/python3.13 -u ./lib/sim.py --n 5", None),
            ("python3 -W ignore /workspace/lib/sim.py", None),
            ("python3 sim.py", Some("lib")),
            ("python3 sim.py", Some("/workspace/lib/")),
            ("python3 ../lib/sim.py", Some("other")),
            ("./lib/sim.py", None),
            ("lib/sim.py", None),
            ("timeout -k 5 900 python3 lib/sim.py", None),
            ("env N=5 nice ./lib/sim.py", None),
            ("python3 -m lib.sim", None),
            ("cd lib && N=5 python3 sim.py | tail -5", None),
            ("cd lib; if ./sim.py > a; then echo ok; fi", None),
            ("for n in 1; do python3 lib/sim.py $n; done", None),
            ("python3 lib/sim.py <<EOF\n5\nEOF", None),
            ("cd lib && python3 sim.py > a 2>&1", None),
            ("cd lib && python3 sim.py &> a", None),
            ("python3 lib/sim.py & python3 b.py", None),
            ("bash -x -o pipefail lib/sim.py", None),
            ("bash --norc lib/sim.py", None),
            ("timeout -s INT 900 python3 lib/sim.py", None),
            ("/usr/bin/env -u N python3 lib/sim.py", None),
            ("cat > a.md <<'END'\n(cd b)\nEND\npython3 lib/sim.py", None),
            ("cat <<-A; cat <<B\nx\n\tA\ny\nB\n./lib/sim.py", None),
            ("cat <<<x; python3 lib/sim.py", None),
            ("if python3 lib/sim.py; then echo ok; fi", None),
            ("python3 lib/sim.py || echo no", None),
            ("cd lib || exit 1; python3 sim.py", None),
            ("cd lib || return; python3 sim.py", None),
            ("mkdir -p a || true; python3 lib/sim.py", None),
            ("grep a b || :; python3 lib/sim.py", None),
            ("make && python3 lib/sim.py", None),
            ("grep a b; python3 lib/sim.py", None),
            ("grep a b & python3 lib/sim.py", None),
            ("pushd lib && ./sim.py", None),
        ] {
            assert!(holds(line, dir), "{line} in {dir:?}");
        }
        let program = argv("timeout 900 python3 sim.py");
        assert!(held(&changed(), &program, None).is_some(), "with no shell");
    }

    /// Where it is not known that a program runs the script, it starts.
    #[test]
    fn one_that_may_not_run_it_is_not_held() {
        for (line, dir) in [
            // It runs another, or doesn't run it.
            ("python3 sim.py", None),
            ("python3 lib/sim.py", Some("other")),
            ("cd other && python3 sim.py", None),
            ("python3 other.py lib/sim.py", None),
            ("python3 other.py --like=lib/sim.py", None),
            ("python3 other.py # after lib/sim.py", None),
            ("python3 other.py; tar czf b.tgz lib/sim.py", None),
            ("python3 'my lib/sim.py'", None),
            ("python3 -m http.server", None),
            ("python3 -c lib/sim.py", None),
            ("python3 - lib/sim.py", None),
            ("node -e 1 lib/sim.py", None),
            ("node -e lib/sim.py", None),
            ("bash -euc 'sleep 200' lib/sim.py", None),
            ("python3 - <<EOF\n./lib/sim.py\nEOF", None),
            ("cat >a.md<<EOF\npython3 lib/sim.py\nEOF", None),
            // Which folder it starts in isn't known.
            ("(cd lib && make) && python3 sim.py", None),
            ("cd lib & python3 sim.py", None),
            ("for d in a b; do cd $d; ./lib/sim.py; cd ..; done", None),
            ("for d in a b; do (cd $d && ./lib/sim.py); done", None),
            ("if cd web; then python3 lib/sim.py; fi", None),
            ("{ cd web; npm run build; }; python3 lib/sim.py", None),
            ("time (cd web && python3 lib/sim.py)", None),
            ("pushd web && ./lib/sim.py", None),
            ("cd $D; cd ..; ./lib/sim.py", None),
            ("cd ~; ./lib/sim.py", None),
            ("cd -; ./lib/sim.py", None),
            ("cd; ./lib/sim.py", None),
            ("cd; cd workspace; ./lib/sim.py", None),
            // Nor whether it starts.
            ("[ -f a ] || python3 lib/sim.py", None),
            ("make || python3 lib/sim.py", None),
            ("make || true_too; python3 lib/sim.py", None),
            ("[ -f a ] && python3 lib/sim.py", None),
            ("make; ! /bin/grep -q a b && ./lib/sim.py", None),
            ("cat a | grep -q b && ./lib/sim.py", None),
            ("test -f a || exit 1; ./lib/sim.py", None),
            ("pushd +1 && ./lib/sim.py", None),
            ("if test -f a; then python3 lib/sim.py; fi", None),
            ("[[ a =~ (b|./lib/sim.py) ]]", None),
            // It isn't what the agent changed by then.
            ("git stash && python3 lib/sim.py", None),
            ("cp a.py lib/sim.py && python3 lib/sim.py", None),
            ("tail -f ./lib/sim.py", None),
            ("cp -a ./lib/sim.py bak/ && sleep 300", None),
            ("python3", None),
            ("python3 -m", None),
            ("timeout 5", None),
        ] {
            assert!(!holds(line, dir), "{line} in {dir:?}");
        }
        let quick = changed();
        for flag in ["-c", "-ec"] {
            let line = ["/bin/bash", flag, "(cd web && make) && python3 sim.py"];
            let line = line.map(str::to_owned);
            assert_eq!(held(&quick, &line, Some("web")), None, "{flag}");
        }
        // Of these a shell makes another folder, even where one has that name.
        for folder in ["-", "+1", "~"] {
            let quick = Quick::new();
            quick.changed(&format!("{folder}/sim.py"));
            let line = format!("pushd {folder} && ./sim.py");
            assert_eq!(held(&quick, &shell(&line), None), None, "{line}");
        }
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
            ("echo \"$(python3 sim.py)\"", true),
            ("echo \"$(cat a; python3 sim.py)\"", true),
            ("make \"$(cat a)\"", true),
            ("echo `./sim.py`", true),
            ("python3 sim.py -V", true),
            ("echo \"$(date)\"", false),
            (
                "git add -A && git commit -m \"$(cat <<'END'\nfix: a (b)\nEND\n)\"",
                false,
            ),
            ("cat > a.py <<EOF\nx\nEOF\npython3 a.py", true),
            ("cat > a.py <<EOF\npython3 sim.py", true),
            ("cat > a.md <<EOF\npython3 sim.py\nEOF", false),
            ("cat > a.md <<-EOF\n\tpython3 sim.py\n\tEOF", false),
            ("cat > a.md <<EOF; ls\npython3 sim.py\nEOF", false),
            ("cat <<EOF; python3 sim.py\nx\nEOF", true),
            ("cat <<< a\npython3 sim.py\n\nls", true),
            ("python3 -m py_compile sim.py", false),
            ("python3 -m pip install numpy", false),
            ("python3 sim.py --help", false),
            ("pkill -f sim.py", false),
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
            assert!(tries || long(&quick).is_some(), "{line}");
            assert_eq!(Line::new(&shell(line), None).tries, tries, "{line}");
        }
    }

    /// Exit 0 of a line that hides how the script ended is no good end of it
    /// (#829).
    #[test]
    fn a_hidden_end_is_no_good_end() {
        let hides = "exit 0, but it isn't clear from that line how the part that tried it ended";
        for (line, well) in [
            ("python3 sim.py | tail -5", false),
            ("python3 sim.py; echo done", false),
            ("python3 sim.py || true", false),
            ("python3 sim.py & sleep 1", false),
            ("python3 sim.py; python3 other.py", false),
            ("python3 sim.py || false; echo done", false),
            ("python3 sim.py; echo \"exit=$?\"", false),
            ("echo $(python3 sim.py); node b.js", false),
            ("find . -name sim.py -exec python3 {} \\;", false),
            ("python3 sim.py | tail; exit ${PIPESTATUS[0]}", false),
            ("python3 sim.py > o; rc=$?; tail o; exit \"$rc\"", false),
            ("bash -c \"python3 sim.py; exit $?\"", false),
            ("python3 sim.py &> o", true),
            ("python3 sim.py | tail; node b.js", false),
            ("(python3 sim.py; ls)", false),
            ("python3 sim.py || false || ls", false),
            ("set -e & python3 sim.py; echo done", false),
            ("python3 sim.py || exit 1; echo done", true),
            ("set -e; cd . && python3 sim.py; echo done", true),
            ("bash -o pipefail -c 'python3 sim.py | tail'", true),
            ("set -e; python3 sim.py; echo done", true),
            ("python3 sim.py && echo done", true),
            ("cd . ; python3 sim.py", true),
            ("cat a | python3 sim.py", true),
            ("python3 sim.py | tail; python3 sim.py", true),
            ("python3 -m unittest", true),
        ] {
            let quick = changed();
            ran(&quick, line, 0, "");
            let told = long(&quick);
            assert_eq!(told.is_none(), well, "{line}");
            assert!(told.is_none_or(|told| told.contains(hides)), "{line}");
        }
        // Nothing in these names it. The words of a pass may be of another.
        let old = "Ran 2 tests in 0.1s\n\nOK";
        for (line, said) in [
            ("npm ci | tail", ""),
            ("curl a | jq .", ""),
            ("python3 -m unittest 2>&1 | tail", ""),
            ("python3 -m unittest; tail old.log", old),
            (
                "python3 -m unittest a > log 2>&1; python3 -m unittest b",
                old,
            ),
        ] {
            let quick = changed();
            ran(&quick, line, 0, said);
            let told = long(&quick).unwrap();
            assert!(told.contains("Nothing that could have tried"), "{line}");
        }
        let quick = changed();
        ran(&quick, "mypy .; python3 -m unittest", 0, old);
        assert_eq!(long(&quick), None, "the tests ended well");
        let quick = changed();
        quick.started(
            "j-1",
            &["sh", "-c", "python3 sim.py &> o"].map(str::to_owned),
            None,
        );
        quick.saw(&ended(Some(0), None, ""));
        assert!(long(&quick).is_some(), "sh leaves it beside");
        // One that ended badly is what to look at first.
        let quick = changed();
        ran(&quick, "python3 sim.py", 1, "");
        ran(&quick, "python3 sim.py | tail", 0, "");
        assert!(long(&quick).unwrap().contains("badly"));
        ran(&quick, "python3 sim.py", 0, "");
        ran(&quick, "python3 sim.py | tail", 0, "");
        assert_eq!(long(&quick), None, "it had ended well");
        // The agent wrote it, wherever it's named from.
        assert!(quick.wrote("sim.py") && quick.wrote("./sim.py"));
        assert!(!quick.wrote("im.py") && !quick.wrote("other.py"));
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
        for line in [
            "timeout -s KILL 30 python3 sim.py --n 5",
            "python3 -m cProfile sim.py --n 5",
            "ls sim.py | xargs python3",
            "S=sim.py; python3 $S --n 5",
            "python3 -c 'import sim; sim.main(5)'",
            "python3 test_sim.py",
            "python3 -m sim",
        ] {
            bad();
            ran(&quick, line, 0, "");
            assert_eq!(long(&quick), None, "{line}");
        }
        for line in ["python3 simple.py", "npm run simulate", "python3 mysim.py"] {
            bad();
            ran(&quick, line, 0, "");
            assert!(long(&quick).unwrap().contains("badly"), "{line}");
        }
        bad();
        quick.started_breaks("j-1");
        quick.saw(&ended(Some(0), None, "FAILED (failures=1)"));
        assert_eq!(long(&quick), None, "tests passed before the breaks");
        bad();
        quick.changed("sim.py");
        assert!(!long(&quick).unwrap().contains("badly"));
        // A shell that's given a script runs one program.
        quick.changed("a.sh");
        ran(&quick, "bash a.sh", 1, "");
        let told = self::held(&quick, &shell("bash a.sh"), None).unwrap();
        assert!(told.contains("`bash a.sh` ended badly"), "{told}");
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
            ("bash -e -c './a; b'", Some(0), None, crash, false),
            ("python3 sim.py || true", Some(0), None, crash, false),
            ("python3 sim.py || exit 0", Some(0), None, crash, false),
            ("python3 sim.py || echo no", Some(0), None, crash, false),
            ("node a.js | tail", Some(0), None, node, false),
            ("python3 sim.py | tail -5", Some(0), None, "done", false),
            ("python3 sim.py | tail -5", None, limit, crash, false),
            // It said so itself, and ended well.
            ("cd . && python3 sim.py", Some(0), None, crash, true),
            ("python3 -c 'a; b'", Some(0), None, crash, true),
            ("python3 - <<EOF\na\nb\nEOF", Some(0), None, crash, true),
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
        // Nor does its code 0 say that it ended badly.
        let quick = changed();
        ran(&quick, "python3 sim.py", 0, failed);
        assert!(!long(&quick).unwrap().contains("badly"));
        // One that was stopped didn't end badly.
        let quick = changed();
        quick.started("j-1", &argv("python3 sim.py"), None);
        quick.saw(&ended(Some(1), limit, failed));
        assert!(!long(&quick).unwrap().contains("badly"));
    }

    /// One that was asked to end went on until then. One that was killed says
    /// nothing, and one that crashed ended badly.
    #[test]
    fn one_ended_by_another_did_not_end_badly() {
        for (exit, signal, well, bad) in [
            (None, Some(15), true, false),
            (None, Some(2), true, false),
            (Some(143), None, true, false),
            (Some(130), None, true, false),
            (None, Some(9), false, false),
            (Some(137), None, false, false),
            (None, Some(11), false, true),
            (Some(139), None, false, true),
            // These are codes, not signals.
            (Some(2), None, false, true),
            (Some(9), None, false, true),
            (Some(15), None, false, true),
        ] {
            let quick = changed();
            quick.started("j-1", &argv("python3 sim.py"), None);
            let mut end = ended(exit, None, "");
            if let RoomResult::Ended { signal: by, .. } = &mut end {
                *by = signal;
            }
            quick.saw(&end);
            let told = long(&quick);
            assert_eq!(told.is_none(), well, "{exit:?} {signal:?}");
            let told = told.unwrap_or_default();
            assert_eq!(told.contains("badly"), bad, "{exit:?} {signal:?}");
        }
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
            ("/usr/bin/git --no-pager checkout sim.py", false),
            ("cp sim.py.bak sim.py", false),
            ("cd /tmp; /bin/mv -f a.py /workspace/./sim.py", false),
            ("git clean -fd", false),
            ("git reset --keep HEAD~1", false),
            ("git restore --staged --worktree sim.py", false),
            ("git cherry-pick a1", false),
            ("cp bak/sim.py .", false),
            ("mv old/sim.py ./", false),
            ("cp a.py bak/sim.py /workspace", false),
            ("cp -t . bak/sim.py", false),
            ("cp x sim.py 2>/dev/null", false),
            ("cp x sim.py > log", false),
            ("cp x sim.py -f", false),
            ("cp bak/*.py .", false),
            ("cp -r bak/. .", false),
            ("cp -r bak/ .", false),
            ("cp bak/{sim,a}.py .", false),
            ("cp \"$B\" .", false),
            ("git checkout $(cat a) sim.py", false),
            ("cp -r bak/* lib/", true),
            ("cp *.py bak/", true),
            ("cp -t bak sim.py", true),
            ("cp sim.py bak > sim.py.log", true),
            ("cp sim.py bak.py", true),
            ("cp a.py lib/sim.py", true),
            ("cd lib && cp a.py sim.py", true),
            ("cd lib && cp a.py ../sim.py", false),
            ("cp sim.py", true),
            ("git --no-pager diff", true),
            ("git diff", true),
            ("git log stash", true),
            ("git checkout -b fix", true),
            ("git switch -c fix", true),
            ("git stash list", true),
            ("git reset HEAD sim.py", true),
            ("git restore --staged sim.py", true),
            ("git apply --check a.diff", true),
            ("git clean -n", true),
            ("cat > a.md <<EOF\ngit stash\nEOF", true),
            ("echo stash", true),
        ] {
            let quick = changed();
            quick.started("j-1", &shell(line), None);
            assert_eq!(long(&quick).is_some(), is_held, "{line}");
        }
    }

    /// A folder that's copied over another takes the files in it along.
    #[test]
    fn a_folder_put_back_is_not_spoken_of() {
        for (line, is_held) in [
            ("cp -r bak/lib .", false),
            ("mv bak/lib .", false),
            ("cp -r bak/* lib/", false),
            ("cp -r bak/li .", true),
            ("cp a.py lib", true),
        ] {
            let quick = Quick::new();
            quick.changed("lib/sim.py");
            quick.started("j-1", &shell(line), None);
            let told = held(&quick, &shell("python3 lib/sim.py"), None);
            assert_eq!(told.is_some(), is_held, "{line}");
        }
    }

    /// The end of the job `j-2`, with code 1.
    fn other_ended_badly() -> RoomResult {
        let mut end = ended(Some(1), None, "");
        if let RoomResult::Ended { job, .. } = &mut end {
            *job = String::from("j-2");
        }
        end
    }

    /// What was put back is spoken of again once it's changed, and no run of
    /// it from before says how it is. Why it was excused holds.
    #[test]
    fn one_put_back_and_changed_again_is_as_new() {
        let quick = changed();
        let reason = Some("it's a server");
        let sim = argv("python3 sim.py");
        assert_eq!(quick.hold(&sim, None, Some(300), None, reason), None);
        quick.changed("b.py");
        quick.started("j-2", &sim, None);
        quick.started("j-1", &argv("git pull"), None);
        quick.saw(&other_ended_badly());
        assert_eq!(long(&quick), None, "it isn't as it was");
        quick.changed("sim.py");
        assert_eq!(long(&quick), None, "the reason was given");
        let b = argv("python3 b.py");
        assert_eq!(held(&quick, &b, None), None);
        quick.changed("b.py");
        assert!(held(&quick, &b, None).is_some());
    }

    /// A bad end that's seen late doesn't undo a good one that started after
    /// it.
    #[test]
    fn a_bad_end_seen_late_undoes_nothing() {
        for (first, second, is_held) in [("j-2", "j-1", false), ("j-1", "j-2", true)] {
            let quick = changed();
            quick.started(first, &argv("python3 sim.py"), None);
            quick.started(second, &argv("python3 sim.py --n 5"), None);
            quick.saw(&ended(Some(0), None, ""));
            quick.saw(&other_ended_badly());
            assert_eq!(long(&quick).is_some(), is_held, "{first} came first");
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
        let quick = changed();
        quick.started("j-1", &argv("python3 -m http.server"), None);
        let told = long(&quick).unwrap();
        assert!(told.contains("sim.py. Nothing that could"), "{told}");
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
        let bad = || ran(&quick, "python3 sim.py", 1, "");
        bad();
        assert!(long(&quick).unwrap().contains("badly"));
        // Said again of one that ended badly: that's how it ends.
        assert_eq!(with("it exits 1 when it finds something"), None);
        for _ in 0..2 {
            bad();
            assert_eq!(long(&quick), None);
            assert_eq!(with("as before"), None);
        }
        ran(&quick, "python3 sim.py", 0, "");
        assert_eq!(with("as before"), None);
        bad();
        assert_eq!(long(&quick), None, "a good run between changes nothing");
        quick.changed("sim.py");
        assert_eq!(long(&quick), None);
        bad();
        assert!(long(&quick).is_some(), "it's another script now");
    }

    /// A path isn't followed further than Linux would.
    #[test]
    fn a_line_of_many_folders_costs_little() {
        // Of the first, one folder's path is as long as may be.
        for (folder, longest) in [("aa", MAX_PATH), ("aaa", MAX_PATH - 2)] {
            let each = format!("cd {folder};./b;");
            let line = Line::new(&shell(&each.repeat(5000)), None);
            assert!(line.several);
            let long = line.runs.iter().map(String::len).max();
            assert_eq!(long, Some(longest + 2), "{folder}");
        }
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
