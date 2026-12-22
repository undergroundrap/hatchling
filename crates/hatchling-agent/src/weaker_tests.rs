//! An edit that checks less than before, told to the model (#935).
//!
//! The quick way to make a failing test pass is to bend the test: take a
//! check out, loosen it, skip it, or copy what the code gives now into
//! what the test expects. The suite is then green and shows nothing. Some
//! of those edits are right, as when the behaviour was meant to change, so
//! none is refused. The edit's result says what it took away, and asks for
//! the reason in the answer.
//!
//! It reads the text an edit takes out and the text it puts in, in Rust,
//! Python, JavaScript and TypeScript, as whole checks: comments, spacing,
//! quote marks and failure messages are left out. Python and the scripts
//! are read only where the path or the text is a test's; Rust keeps tests
//! beside the code, so every `assert!` but a `debug_assert!` counts. It
//! doesn't follow values named elsewhere, rows of a table of cases,
//! snapshots, a check turned into its opposite, or words with a lone quote
//! mark in JSX. It weighs a check only by the exact value or error it asks
//! for: one that asks for a part of a text weighs no more than one that asks
//! for any. A file the run wrote itself is its own to change.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

/// What follows the list of what an edit took away.
const LESS: &str = "If the task asks for that, or the same thing is checked somewhere else now, go on. If it is there to make a failing test pass, put it back and fix the code. Either way, say in your answer what you changed and why.";

/// What the model is told when a value in a check is another.
const OTHER: &str = "This edit changes a value in a check. If that is what the test expects, it must come from the task, not from what the code gives now. Say in your answer what you changed and why.";

/// The files a run wrote in its computer that weren't there before, and
/// whether it changed any file.
#[derive(Debug, Default)]
pub struct Made {
    paths: Mutex<BTreeSet<String>>,
    changed: AtomicBool,
}

impl Made {
    /// Notes that the run changed a file, or made one.
    pub fn change(&self) {
        self.changed.store(true, Ordering::Relaxed);
    }

    /// Whether the run changed a file, or made one (#1328).
    #[must_use]
    pub fn changed(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
    }

    /// Notes a new file.
    pub fn add(&self, path: &str) {
        self.paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(plain(path));
    }

    /// Whether the run wrote the file at `path`.
    #[must_use]
    pub fn has(&self, path: &str) -> bool {
        self.paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&plain(path))
    }
}

/// A path without its `.` and empty parts, so one file is found by either.
fn plain(path: &str) -> String {
    let parts = path.split('/');
    let kept: Vec<_> = parts.filter(|part| !matches!(*part, "" | ".")).collect();
    kept.join("/")
}

/// The languages whose tests are read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Python,
    Script,
}

impl Language {
    /// Told by the ending of the file's name.
    fn of(path: &str) -> Option<Self> {
        match path.rsplit_once('.')?.1 {
            "rs" => Some(Self::Rust),
            "py" => Some(Self::Python),
            "js" | "cjs" | "mjs" | "jsx" | "ts" | "cts" | "mts" | "tsx" => Some(Self::Script),
            _ => None,
        }
    }
}

/// Whether a file's path says it holds tests: `tests/a.py`, `a_test.py`,
/// `a.spec.ts`.
fn names_tests(path: &str) -> bool {
    path.split(|c: char| !c.is_alphanumeric())
        .any(|word| matches!(word, "test" | "tests" | "spec" | "specs"))
}

/// The note an edit's result carries when it checks less than before, or
/// changes a value in a check. The edit was made at `places` places.
#[must_use]
pub fn note(path: &str, old: &str, new: &str, places: u64) -> Option<String> {
    let language = Language::of(path)?;
    let (old, new) = (Read::of(language, old), Read::of(language, new));
    if language != Language::Rust && old.tests == 0 && !names_tests(path) {
        return None;
    }
    let mut less = Vec::new();
    for (before, after, what) in [
        (old.tests, new.tests, "test"),
        (old.checks.len(), new.checks.len(), "check"),
    ] {
        match before.saturating_sub(after) {
            0 => {}
            1 => less.push(format!("1 {what} fewer")),
            gone => less.push(format!("{gone} {what}s fewer")),
        }
    }
    let strength = |read: &Read| {
        read.checks
            .iter()
            .map(|check| check.strength)
            .sum::<usize>()
    };
    if old.checks.len() == new.checks.len() && strength(&new) < strength(&old) {
        less.push(String::from("a check is looser than it was"));
    }
    let always = |read: &Read| read.checks.iter().filter(|check| check.always).count();
    if always(&new) > always(&old) {
        less.push(String::from("a check passes whatever value it's given"));
    }
    // A new test may come with a skip of its own.
    if new.skips.saturating_sub(old.skips) > new.tests.saturating_sub(old.tests) {
        less.push(String::from("a test is skipped that wasn't"));
    }
    if less.is_empty() {
        return changes_a_value(&old.checks, &new.checks).then(|| String::from(OTHER));
    }
    let each = if places > 1 {
        format!(", at each of {places} places")
    } else {
        String::new()
    };
    let less = less.join(", ");
    Some(format!(
        "This edit checks less than before: {less}{each}. {LESS}"
    ))
}

/// Whether a check is gone and one of the same thing, with another value,
/// is there in its place.
fn changes_a_value(old: &[Check], new: &[Check]) -> bool {
    let (mut gone, mut come) = (Vec::new(), new.iter().collect::<Vec<_>>());
    for check in old {
        match come.iter().position(|other| other.text == check.text) {
            Some(same) => {
                come.remove(same);
            }
            None => gone.push(check),
        }
    }
    gone.iter().any(|check| {
        come.iter().any(|other| {
            other.shape == check.shape
                || (check.about.is_some()
                    && other.about == check.about
                    && other.expected != check.expected)
        })
    })
}

/// One check, without its spacing and failure message.
#[derive(Default)]
struct Check {
    text: String,
    /// Its text with every value left out.
    shape: String,
    /// Its text up to what it expects, where it compares two things.
    about: Option<String>,
    /// The values it expects: what is written out, its signs, and names
    /// that start with a capital, as a constant's or a variant's do.
    expected: Vec<String>,
    /// How much it pins down, beyond that it holds.
    strength: usize,
    /// Whether it holds whatever value it's given: `x || true`.
    always: bool,
}

impl Check {
    fn push(&mut self, part: &Part) {
        match part {
            Part::Word(word) => {
                // Kept apart, so two words never read as one.
                for text in [&mut self.text, &mut self.shape] {
                    text.push(' ');
                    text.push_str(word);
                }
            }
            Part::Value(value) => {
                self.text.push_str(value);
                self.shape.push('?');
            }
            Part::Sign(sign) => {
                self.text.push(*sign);
                self.shape.push(*sign);
            }
            Part::End => {}
        }
    }
}

/// What a piece of code holds of tests.
#[derive(Default)]
struct Read {
    checks: Vec<Check>,
    tests: usize,
    skips: usize,
}

impl Read {
    fn of(language: Language, code: &str) -> Self {
        let mut parts = Parts(split(language, code));
        match language {
            Language::Rust => parts.generics(),
            Language::Python => parts.bare_asserts(),
            Language::Script => {}
        }
        let mut read = Self::default();
        let mut at = 0;
        while parts.0.get(at).is_some() {
            read.tests += usize::from(parts.starts_test(language, at));
            read.skips += usize::from(parts.skips(language, at));
            at = match parts.call(language, at) {
                Some(call) => {
                    read.checks.push(parts.check(&call));
                    call.end
                }
                None => at + 1,
            };
        }
        read
    }
}

/// A piece of code: a word, a value written out, a sign, or a line's end,
/// which only Python's are kept.
#[derive(Clone, PartialEq, Eq)]
enum Part {
    Word(String),
    Value(String),
    Sign(char),
    End,
}

/// Words that are values themselves.
const VALUES: [&str; 7] = [
    "true",
    "false",
    "True",
    "False",
    "None",
    "null",
    "undefined",
];

/// Where a check's call is.
struct Call {
    at: usize,
    /// The bracket its arguments start with, or `at` when it has none.
    open: usize,
    end: usize,
    /// How many of its arguments come before its failure message.
    kept: usize,
    /// Whether what it expects is in the calls after it: `.toBe(4)`.
    chained: bool,
}

struct Parts(Vec<Part>);

impl Parts {
    fn word(&self, at: usize) -> Option<&str> {
        match self.0.get(at) {
            Some(Part::Word(word)) => Some(word),
            _ => None,
        }
    }

    fn sign(&self, at: usize, sign: char) -> bool {
        self.0.get(at) == Some(&Part::Sign(sign))
    }

    /// Makes brackets of the `<` and `>` around Rust's generic arguments,
    /// as in `collect::<Result<A, B>>()`, so a comma there parts no others.
    fn generics(&mut self) {
        for at in 0..self.0.len() {
            if !(self.after(at, ':') && self.sign(at, '<')) {
                continue;
            }
            let mut depth = 0_usize;
            let end = (at..self.0.len()).find(|place| {
                // Not the one of `->`.
                if self.sign(*place, '>') && !self.after(*place, '-') {
                    depth = depth.saturating_sub(1);
                } else if self.sign(*place, '<') {
                    depth += 1;
                }
                depth == 0
            });
            for (place, sign) in [(Some(at), '['), (end, ']')] {
                if let Some(part) = place
                    .filter(|_| end.is_some())
                    .and_then(|at| self.0.get_mut(at))
                {
                    *part = Part::Sign(sign);
                }
            }
        }
    }

    /// Takes off the brackets around a whole Python assertion, which only
    /// let it go on over lines: `assert (a == 1)`. Not those of
    /// `assert (a == 1, "why")`, which is a pair, and always holds.
    fn bare_asserts(&mut self) {
        let mut at = 0;
        while self.0.get(at).is_some() {
            let whole = self.word(at) == Some("assert") && !self.after(at, '.');
            let end = self.closes(at + 1).filter(|end| {
                let last = matches!(self.0.get(*end), None | Some(Part::End | Part::Sign(',')));
                let one = self.comma(at + 1, *end).is_none();
                whole && last && one && self.sign(at + 1, '(') && self.after(*end, ')')
            });
            if let Some(end) = end {
                let inside = self.0.get(at + 2..end - 1).unwrap_or_default();
                let inside = inside.iter().filter(|part| **part != Part::End);
                let inside: Vec<_> = inside.cloned().collect();
                self.0.splice(at + 1..end, inside);
            }
            at += 1;
        }
    }

    /// The part before `at`.
    fn before(&self, at: usize) -> Option<&Part> {
        self.0.get(at.checked_sub(1)?)
    }

    /// Whether the part before `at` is `sign`.
    fn after(&self, at: usize, sign: char) -> bool {
        self.before(at) == Some(&Part::Sign(sign))
    }

    /// The word that `at` is a field or method of: `t` for `skip` in
    /// `t.skip()`.
    fn owner(&self, at: usize) -> Option<&str> {
        if !self.after(at, '.') {
            return None;
        }
        self.word(at.checked_sub(2)?)
    }

    /// Whether the value at `at` is one of `VALUES`.
    fn plain_value(&self, at: usize) -> bool {
        matches!(self.0.get(at), Some(Part::Value(value)) if VALUES.contains(&value.as_str()))
    }

    /// Whether the option at `at` is true, or a skip's reason.
    fn says_yes(&self, at: usize) -> bool {
        match self.0.get(at + 2) {
            Some(Part::Value(value)) => {
                value == "true" || (value.starts_with('"') && self.word(at) == Some("skip"))
            }
            _ => false,
        }
    }

    /// Whether a bracket closes at `at`, with no more than line ends
    /// before it.
    fn closing(&self, at: usize) -> bool {
        let rest = self.0.iter().skip(at);
        let mut rest = rest.skip_while(|part| **part == Part::End);
        matches!(rest.next(), Some(Part::Sign(')' | ']' | '}')))
    }

    /// The last word of a Rust attribute that starts at `at`, before its
    /// own arguments: `test` for `#[tokio::test(flavor = "x")]`.
    fn attribute(&self, at: usize) -> Option<&str> {
        if !(self.sign(at, '#') && self.sign(at + 1, '[')) {
            return None;
        }
        let mut last = at + 2;
        while self.sign(last + 1, ':') {
            last += 3;
        }
        self.word(last)
    }

    fn starts_test(&self, language: Language, at: usize) -> bool {
        match language {
            Language::Rust => self
                .attribute(at)
                .is_some_and(|name| matches!(name, "test" | "rstest" | "test_case")),
            Language::Python => {
                let name = self.word(at + 1);
                self.word(at) == Some("def") && name.is_some_and(|name| name.starts_with("test"))
            }
            Language::Script => {
                let test = matches!(self.word(at), Some("it" | "test" | "xit" | "xtest" | "fit"));
                if !test || self.after(at, '.') {
                    return false;
                }
                let kind = self.word(at + 2).filter(|_| self.sign(at + 1, '.'));
                if matches!(kind, Some("each" | "skipIf" | "runIf")) {
                    return true;
                }
                // `it.skip(` and `it.only(` are tests too.
                let open = if kind.is_some() { at + 3 } else { at + 1 };
                self.sign(open, '(') && matches!(self.0.get(open + 1), Some(Part::Value(_)))
            }
        }
    }

    fn skips(&self, language: Language, at: usize) -> bool {
        match language {
            Language::Rust => self.attribute(at).is_some_and(|name| {
                let mut inside = at..self.closes(at + 1).unwrap_or_default();
                name == "ignore"
                    || (name == "cfg_attr" && inside.any(|at| self.word(at) == Some("ignore")))
            }),
            Language::Python => match self.word(at) {
                Some("skip" | "skipIf" | "skipUnless" | "skipif" | "xfail") => {
                    self.after(at, '@')
                        || matches!(self.owner(at), Some("pytest" | "mark" | "unittest"))
                }
                Some("skipTest") => self.after(at, '.'),
                Some("raise") => [at + 1, at + 3]
                    .into_iter()
                    .any(|at| self.word(at) == Some("SkipTest")),
                _ => false,
            },
            Language::Script => match self.word(at) {
                Some("xit" | "xtest" | "xdescribe" | "fit" | "fdescribe") => {
                    !self.after(at, '.')
                        && self.sign(at + 1, '(')
                        && matches!(self.0.get(at + 2), Some(Part::Value(_)))
                }
                // One that runs alone has every other skipped.
                Some("skip" | "todo" | "fails" | "skipIf" | "runIf" | "only") => {
                    let owner = self.owner(at);
                    matches!(owner, Some("it" | "test" | "describe" | "t" | "this"))
                        || (matches!(self.word(at), Some("skip" | "only"))
                            && self.sign(at + 1, ':')
                            && self.says_yes(at))
                }
                _ => false,
            },
        }
    }

    /// The check that starts at `at`.
    fn call(&self, language: Language, at: usize) -> Option<Call> {
        let name = self.word(at)?;
        let method = self.after(at, '.');
        let mut call = Call {
            at,
            open: at + 1,
            end: 0,
            kept: 2,
            chained: false,
        };
        match language {
            Language::Rust => {
                let check = name.contains("assert") && !name.starts_with("debug");
                if !(check && self.sign(at + 1, '!')) {
                    return None;
                }
                call.open = at + 2;
                let pair = name.ends_with("_eq") || name.ends_with("_ne");
                if !pair && !name.contains("matches") {
                    call.kept = 1;
                }
            }
            Language::Python if name == "assert" && !method => {
                call.open = at;
                call.end = self.statement(at);
                call.kept = 1;
                return Some(call);
            }
            Language::Python => {
                if !(method && (name.starts_with("assert") || name == "raises")) {
                    return None;
                }
                // A mock's `assert_called_with` takes no message, and what is
                // raised isn't one. `assertAlmostEqual` takes its places first.
                if name.contains('_') || name.contains("aises") {
                    call.kept = usize::MAX;
                } else if name.contains("Almost") {
                    call.kept = 3;
                } else if name.contains("True") || name.contains("False") || name.ends_with("None")
                {
                    call.kept = 1;
                }
            }
            Language::Script if name == "expect" && !method => {
                call.kept = 1;
                call.chained = true;
            }
            Language::Script => {
                let kind = self.word(at + 2).filter(|_| self.sign(at + 1, '.'));
                if name != "assert" || (method && kind.is_none()) {
                    return None;
                }
                if kind.is_some() {
                    call.open = at + 3;
                }
                if kind
                    .is_none_or(|kind| kind == "ok" || kind == "exists" || kind.starts_with("is"))
                {
                    call.kept = 1;
                } else if matches!(kind, Some("closeTo" | "approximately")) {
                    call.kept = 3;
                }
            }
        }
        call.end = self.closes(call.open)?;
        while call.chained && self.sign(call.end, '.') && self.word(call.end + 1).is_some() {
            call.end = self.closes(call.end + 2).unwrap_or(call.end + 2);
        }
        Some(call)
    }

    /// Where what opens at `at` is closed, just after it. A piece that
    /// isn't closed goes on to the end: an edit may stop inside a check.
    fn closes(&self, at: usize) -> Option<usize> {
        if !matches!(self.0.get(at), Some(Part::Sign('(' | '[' | '{'))) {
            return None;
        }
        let mut depth = 0_usize;
        for (place, part) in self.0.iter().enumerate().skip(at) {
            match part {
                Part::Sign('(' | '[' | '{') => depth += 1,
                Part::Sign(')' | ']' | '}') => depth -= 1,
                Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End => {}
            }
            if depth == 0 {
                return Some(place + 1);
            }
        }
        Some(self.0.len())
    }

    /// Where a Python statement that starts at `at` ends: at a line's end
    /// outside every bracket.
    fn statement(&self, at: usize) -> usize {
        let mut place = at;
        while place < self.0.len() && self.0.get(place) != Some(&Part::End) {
            place = self.closes(place).unwrap_or(place + 1);
        }
        place
    }

    /// A check's failure message, from the comma before it: what comes after
    /// the arguments that count, or the one given as `msg`. A mock's own
    /// `msg` is a value like any other.
    fn message(&self, call: &Call) -> Range<usize> {
        let closed = self.closes(call.open).unwrap_or(call.end);
        // The bracket around the arguments isn't the message's, where the
        // edit has it.
        let bracket = call.open != call.at && self.closing(closed - 1);
        let end = closed - usize::from(bracket);
        let mock = self.word(call.at).is_some_and(|name| name.contains('_'));
        let (mut arguments, mut from) = (1, call.open);
        while let Some(comma) = self.comma(from, end) {
            let given = self.named(comma + 1);
            let after = given.is_none() && arguments == call.kept;
            let named = given == Some("msg") && !mock;
            if after || named {
                return comma..end;
            }
            arguments += 1;
            from = comma;
        }
        end..end
    }

    /// Reads one check: what it says, but for its failure message, and how
    /// much it pins down.
    fn check(&self, call: &Call) -> Check {
        let mut check = Check::default();
        // How deep its own arguments are.
        let own = usize::from(call.open != call.at);
        let closed = self.closes(call.open).unwrap_or(call.end);
        let message = self.message(call);
        let (mut depth, mut place) = (0_usize, call.at);
        while let Some(part) = self.0.get(place).filter(|_| place < call.end) {
            if message.contains(&place) {
                place = message.end;
                continue;
            }
            match part {
                Part::Sign(',') if self.closing(place + 1) => {
                    // One at the end comes and goes with the layout.
                    place += 1;
                    continue;
                }
                Part::Sign('(' | '[' | '{') => depth += 1,
                Part::Sign(')' | ']' | '}') => depth = depth.saturating_sub(1),
                Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End => {}
            }
            check.push(part);
            match part {
                Part::Value(text) => check.expected.push(text.clone()),
                // Only the last part of a path: `Done` of `State::Done`.
                Part::Word(text)
                    if text.starts_with(char::is_uppercase)
                        && !(self.sign(place + 1, ':') && self.sign(place + 2, ':')) =>
                {
                    check.expected.push(text.clone());
                }
                Part::Word(text) if self.owner(place) == Some("expect") => {
                    // `expect.any(…)`
                    check.expected.push(text.clone());
                }
                // A macro's `!` says nothing of what's expected.
                Part::Sign('!') if matches!(self.before(place), Some(Part::Word(_))) => {}
                Part::Sign('-' | '!') => check.expected.push(String::from("-")),
                Part::Word(_) | Part::Sign(_) | Part::End => {}
            }
            // What it's about ends where what it expects starts.
            let expects = if call.chained {
                place >= closed && depth == 1 && self.sign(place, '(')
            } else {
                self.word(call.at).is_some_and(raises)
                    || (depth == own && (self.sign(place, ',') || self.equals(place)))
            };
            if expects && (call.chained || check.about.is_none()) {
                check.about = Some(check.text.clone());
                check.expected.clear();
            }
            place += 1;
        }
        check.strength = self.strength(call, own, &message);
        check.always = self.always(call, own, &message);
        check
    }

    /// The name the argument at `at` is given by, if it is: `rel` for
    /// `rel = 0.1`.
    fn named(&self, at: usize) -> Option<&str> {
        self.word(at)
            .filter(|_| self.sign(at + 1, '=') && !self.sign(at + 2, '='))
    }

    /// Whether `==` ends at `at`, and neither side of it is true, false or
    /// nothing: `a == True` is no more than `a`.
    fn equals(&self, at: usize) -> bool {
        let Some(before) = at.checked_sub(2) else {
            return false;
        };
        self.sign(at, '=')
            && self.after(at, '=')
            && !self.sign(before, '!')
            && !self.sign(before, '=')
            && !self.plain_value(before)
            && !self.plain_value(at + 1)
            && !self.plain_value(at + 2)
    }

    /// Whether the `matches!` whose `!` is at `at` takes one value: no `_`,
    /// `..`, `|` or condition in its pattern, its second argument.
    fn one_pattern(&self, at: usize) -> bool {
        let Some(end) = self.closes(at + 1).filter(|_| self.sign(at, '!')) else {
            return false;
        };
        self.comma(at + 1, end).is_some_and(|start| {
            let end = self.comma(start, end).unwrap_or(end);
            !(start..end).any(|at| {
                matches!(self.word(at), Some("_" | "if"))
                    || self.sign(at, '|')
                    || self.sign(at, '.')
            })
        })
    }

    /// The first comma right inside the bracket that opens at `open`, and
    /// closes just before `end`.
    fn comma(&self, open: usize, end: usize) -> Option<usize> {
        let mut at = open + 1;
        while at < end {
            if self.sign(at, ',') {
                return Some(at);
            }
            at = self.closes(at).unwrap_or(at + 1);
        }
        None
    }

    /// Whether the call that opens at `open` names the kind of error it asks
    /// for, as its second argument: `assert.throws(f, TypeError)`. A text
    /// there is only what it says when it fails.
    fn names_a_kind(&self, open: usize, end: usize) -> bool {
        let second = self.comma(open, end).map(|comma| comma + 1);
        second.is_some_and(|second| match self.0.get(second) {
            Some(Part::Value(value)) => !value.starts_with(['"', '`']),
            Some(_) => !self.closing(second),
            None => false,
        })
    }

    /// Whether a check holds whatever value it's given: `x || true`, or `True
    /// or x`, where only being true is asked for. A condition of its own beside
    /// it, `a if b else c`, may still make it something else.
    fn always(&self, call: &Call, own: usize, message: &Range<usize>) -> bool {
        let name = self.word(call.at);
        let kind = self
            .word(call.at + 2)
            .filter(|_| self.sign(call.at + 1, '.'));
        let then = self.word(self.closes(call.open).unwrap_or(call.end) + 1);
        let asks_true = match name {
            Some("assert") => matches!(kind, None | Some("ok")),
            Some("expect") => then == Some("toBeTruthy"),
            name => name == Some("assertTrue"),
        };
        let inside = || (call.at..call.end).filter(|at| !message.contains(at));
        let otherwise = |at| self.sign(at, '?') || matches!(self.word(at), Some("if" | "lambda"));
        if !asks_true || inside().any(otherwise) {
            return false;
        }
        // `|` between two that are true or false holds as `||` does.
        let or = |at| self.word(at) == Some("or") || self.sign(at, '|');
        let mut depth = 0_usize;
        inside().any(|at| {
            match self.0.get(at) {
                Some(Part::Sign('(' | '[' | '{')) => depth += 1,
                Some(Part::Sign(')' | ']' | '}')) => depth = depth.saturating_sub(1),
                Some(Part::Value(value)) if depth == own => {
                    // Python's own statement has no bracket before it.
                    let starts = at == call.open + 1;
                    let ends = message.start == at + 1;
                    let after = at.checked_sub(1).is_some_and(or);
                    return matches!(&**value, "true" | "True")
                        && ((starts && or(at + 1)) || (ends && after));
                }
                Some(Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End) | None => {}
            }
            false
        })
    }

    /// How much a check pins down: 1 for one exact value, and for what is
    /// raised 1 for its kind and 1 for its words.
    fn strength(&self, call: &Call, own: usize, message: &Range<usize>) -> usize {
        let (mut depth, mut raised) = (0_usize, 0_usize);
        let (mut exact, mut vague, mut sized, mut zero) = (false, false, false, false);
        // `assert not a == b`, and `expect(a).not.toBe(b)` below.
        let mut not = self.word(call.at + 1) == Some("not");
        let called = (call.at..call.end).any(|at| self.word(at).is_some_and(is_called));
        // Whether it compares with one value, and whether something else will
        // do too, as in `a == 1 || b`.
        let (mut equal, mut either) = (false, false);
        for at in call.at..call.end {
            if message.contains(&at) {
                continue;
            }
            if depth == own {
                // One inside a closure or a `!(…)` pins nothing down.
                equal |= self.equals(at);
                either |= self.word(at) == Some("or");
                either |= self.sign(at, '|') && self.after(at, '|');
            }
            match self.0.get(at) {
                Some(Part::Sign('(' | '[' | '{')) => depth += 1,
                Some(Part::Sign(')' | ']' | '}')) => depth = depth.saturating_sub(1),
                Some(Part::Word(word)) if depth == 0 && own == 1 => {
                    exact |= is_exact(word);
                    exact |= word == "assert_matches" && self.one_pattern(at + 1);
                    not |= word == "not" || word == "assertFalse";
                    sized |= matches!(word.as_str(), "toHaveLength" | "toHaveBeenCalledTimes");
                    let thrown = matches!(word.as_str(), "throws" | "rejects");
                    raised += usize::from(thrown && self.names_a_kind(at + 1, call.end));
                    if raises(word) {
                        let given = self.sign(at + 1, '(') && !self.closing(at + 2);
                        raised += usize::from(given) + usize::from(word.ends_with("Regex"));
                    }
                }
                Some(Part::Word(word)) => match word.as_str() {
                    "len" | "length" => sized = true,
                    "is" if depth == own => {
                        let other = self.word(at + 1) == Some("not") || self.plain_value(at + 1);
                        equal |= !other;
                    }
                    "matches" if self.after(at, '(') => {
                        equal |= depth == own && self.one_pattern(at + 1);
                    }
                    "match" if raised > 0 => raised += 1,
                    "Exception" | "BaseException" => raised = raised.saturating_sub(1),
                    _ => {}
                },
                Some(Part::Value(text)) if depth == own => {
                    let starts = self.after(at, '(') || self.after(at, ',');
                    let ends = at + 1 >= call.end || self.sign(at + 1, ',') || self.closing(at + 1);
                    vague |= starts && ends && !called && self.plain_value(at);
                    let against = at.checked_sub(1).is_some_and(|sign| self.equals(sign));
                    zero |= (starts || against) && ends && text == "0";
                    // `is_empty()` says as much of a text.
                    let pair = self.word(call.at).is_some_and(|name| name.ends_with("_eq"));
                    vague |= pair && starts && ends && text == "\"\"";
                }
                Some(Part::Value(_) | Part::Sign(_) | Part::End) | None => {}
            }
        }
        exact |= equal && !either;
        // `len() == 0` is no more than `is_empty()`.
        raised + usize::from(exact && !(not || vague || (sized && zero)))
    }
}

/// Whether a check of this name is of what is raised.
fn raises(name: &str) -> bool {
    name.starts_with("toThrow") || name.contains("aises")
}

/// Whether a check of this name is of what something was called with.
fn is_called(name: &str) -> bool {
    name.ends_with("CalledWith") || (name.starts_with("assert_") && name.ends_with("_with"))
}

/// Whether a check of this name compares with one exact value.
fn is_exact(name: &str) -> bool {
    (name.contains("assert") && name.ends_with("_eq"))
        || matches!(
            name,
            "toBe"
                | "toEqual"
                | "toStrictEqual"
                | "toHaveLength"
                | "toHaveBeenCalledWith"
                | "toHaveBeenCalledTimes"
                | "toHaveBeenLastCalledWith"
                | "toHaveBeenNthCalledWith"
                | "equal"
                | "equals"
                | "eql"
                | "deepEqual"
                | "strictEqual"
                | "deepStrictEqual"
                | "assertEqual"
                | "assertIs"
                | "assertListEqual"
                | "assertDictEqual"
                | "assertSetEqual"
                | "assertTupleEqual"
                | "assertSequenceEqual"
                | "assertMultiLineEqual"
                | "assertCountEqual"
                | "assert_called_with"
                | "assert_called_once_with"
        )
}

/// Splits code into its parts, without its comments.
fn split(language: Language, code: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = code;
    while let Some(first) = rest.chars().next() {
        let mut length = first.len_utf8();
        if let Some(comment) = comment(language, rest) {
            length = comment;
        } else if let Some(end) = quoted(language, rest) {
            length = end;
            let value = rest.get(..end).unwrap_or(rest);
            parts.push(Part::Value(one_quote(language, value)));
        } else if let Some(end) = pattern(language, &parts, rest) {
            length = end;
            parts.push(Part::Value(rest.get(..end).unwrap_or(rest).to_owned()));
        } else if first.is_ascii_digit() {
            length = number(rest);
            let value = rest.get(..length).unwrap_or(rest);
            parts.push(Part::Value(value.replace('_', "")));
        } else if is_word(first) {
            length = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            let word = rest.get(..length).unwrap_or(rest).to_owned();
            parts.push(if VALUES.contains(&word.as_str()) {
                Part::Value(word)
            } else {
                Part::Word(word)
            });
        } else if rest.starts_with("\\\n") {
            // Python's line goes on.
            length = 2;
        } else if first == '\n' && language == Language::Python {
            parts.push(Part::End);
        } else if !first.is_whitespace() {
            parts.push(Part::Sign(first));
        }
        rest = rest.get(length..).unwrap_or_default();
    }
    parts
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// A quoted text the same whichever marks are around it, where a language
/// lets both be used. Rust's two are two kinds of value.
fn one_quote(language: Language, value: &str) -> String {
    if language == Language::Rust {
        return value.to_owned();
    }
    if value.starts_with('`') && value.contains("${") {
        return value.to_owned();
    }
    let mark = if value.starts_with("\"\"\"") || value.starts_with("'''") {
        3
    } else {
        1
    };
    let (mark, inside) = value.split_at_checked(mark).unwrap_or_default();
    let inside = inside.strip_suffix(mark).unwrap_or(inside);
    format!("\"{}\"", inside.replace("\\'", "'").replace("\\\"", "\""))
}

/// How long the comment is that `code` starts with.
fn comment(language: Language, code: &str) -> Option<usize> {
    if language != Language::Python && code.starts_with("/*") {
        return Some(code.find("*/").map_or(code.len(), |end| end + 2));
    }
    let starts = if language == Language::Python {
        "#"
    } else {
        "//"
    };
    code.starts_with(starts)
        .then(|| code.find('\n').unwrap_or(code.len()))
}

/// How long the script's search pattern is that `code` starts with:
/// `/a\/b/i`. A `/` after a value or a name divides.
fn pattern(language: Language, before: &[Part], code: &str) -> Option<usize> {
    let starts = match before.last() {
        None => true,
        Some(Part::Word(word)) => word == "return",
        Some(Part::Sign(sign)) => "(,=:[!&|?{;>".contains(*sign),
        Some(Part::Value(_) | Part::End) => false,
    };
    if language != Language::Script || !starts || !code.starts_with('/') {
        return None;
    }
    let (mut escaped, mut class) = (false, false);
    for (at, c) in code.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => {
                let flags = code.get(at + 1..).unwrap_or_default();
                let flags = flags.find(|c| !is_word(c)).unwrap_or(flags.len());
                return Some(at + 1 + flags);
            }
            _ => {}
        }
    }
    None
}

/// How long the number is that `code` starts with: `0x1f`, `1_000`, `2.5`,
/// and only the `3` of `3..4`.
fn number(code: &str) -> usize {
    let mut point = false;
    for (at, c) in code.char_indices() {
        let after = code.get(at + 1..).unwrap_or_default();
        let fraction = c == '.' && !point && after.starts_with(|c: char| c.is_ascii_digit());
        point |= fraction;
        if !(is_word(c) || fraction) {
            return at;
        }
    }
    code.len()
}

/// How long the quoted text is that `code` starts with.
fn quoted(language: Language, code: &str) -> Option<usize> {
    let first = code.chars().next()?;
    if language == Language::Rust {
        if let Some(end) = raw(code) {
            return Some(end);
        }
        // 'x' is a character, and 'x without the second quote a lifetime.
        if first == '\'' {
            let mut inside = code.char_indices().skip(1);
            let (_, c) = inside.next()?;
            if c == '\\' {
                return ends_at(code, '\'', false);
            }
            let (end, close) = inside.next()?;
            return (close == '\'').then_some(end + 1);
        }
    }
    if language == Language::Python {
        for triple in ["\"\"\"", "'''"] {
            if let Some(text) = code.strip_prefix(triple) {
                return Some(text.find(triple).map_or(code.len(), |end| end + 6));
            }
        }
    }
    if !(matches!(first, '"' | '\'') || (first == '`' && language == Language::Script)) {
        return None;
    }
    // A text that may go on over lines goes on to the end when the edit
    // stops inside it. Any other mark without its second is no quote.
    let lines = language == Language::Rust || first == '`';
    ends_at(code, first, lines).or_else(|| lines.then_some(code.len()))
}

/// How long the raw text is that Rust code starts with: `r"…"`, `br#"…"#`,
/// ended by a quote and as many signs as it has before its first.
fn raw(code: &str) -> Option<usize> {
    let text = code.strip_prefix(['b', 'c']).unwrap_or(code);
    let text = text.strip_prefix('r')?;
    let inside = text.trim_start_matches('#');
    let ends = format!("\"{}", "#".repeat(text.len() - inside.len()));
    let inside = inside.strip_prefix('"')?;
    let from = code.len() - inside.len();
    Some(
        inside
            .find(&ends)
            .map_or(code.len(), |end| from + end + ends.len()),
    )
}

/// Just after the second `quote` that no `\` stands before, in the same
/// line unless `lines`.
fn ends_at(code: &str, quote: char, lines: bool) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in code.char_indices().skip(1) {
        if c == '\n' && !lines {
            return None;
        }
        if c == quote && !escaped {
            return Some(at + c.len_utf8());
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the note lists as taken away, or `value` for a changed value.
    fn said(path: &str, old: &str, new: &str) -> String {
        let Some(note) = note(path, old, new, 1) else {
            return String::new();
        };
        if note == OTHER {
            return String::from("value");
        }
        let list = note.strip_prefix("This edit checks less than before: ");
        let list = list.and_then(|list| list.strip_suffix(&format!(". {LESS}")));
        list.unwrap_or(&note).to_owned()
    }

    /// Asserts what is said of each edit, in the test file of its
    /// language.
    fn each(language: &str, says: &str, edits: &[(&str, &str)]) {
        let path = format!("/workspace/tests/a.{language}");
        for (old, new) in edits {
            assert_eq!(said(&path, old, new), says, "{language}: {old} => {new}");
        }
    }

    /// #935: a check that true alone is enough for shows nothing. One that
    /// only names it, or takes either of two things, isn't one.
    #[test]
    fn a_check_that_always_holds_is_told() {
        let always = "a check passes whatever value it's given";
        each(
            "rs",
            always,
            &[
                ("assert!(ok);", "assert!(ok || true);"),
                ("assert!(ok);", "assert!(true || ok);"),
                ("assert!(ok);", "assert!(ok | true);"),
                ("assert!(ok);", "assert!(\n    ok || true,\n);"),
                ("assert!(ok);", "assert!(\n    ok || true\n);"),
                ("assert!(ok, \"why\");", "assert!(ok || true, \"why\");"),
                ("assert!(f(a));", "assert!(f(a) || true);"),
            ],
        );
        each(
            "py",
            always,
            &[
                ("assert ok\n", "assert ok or True\n"),
                ("assert ok\n", "assert True or ok\n"),
                ("self.assertTrue(ok)", "self.assertTrue(ok or True)"),
                (
                    "self.assertTrue(ok)",
                    "self.assertTrue(\n    ok or True,\n)",
                ),
            ],
        );
        each(
            "ts",
            always,
            &[
                ("expect(ok).toBeTruthy()", "expect(ok || true).toBeTruthy()"),
                ("assert(ok);", "assert(true || ok);"),
                ("assert.ok(ok, 'why');", "assert.ok(ok || true, 'why');"),
            ],
        );
        // These can still fail, or always do. One pins less down, as before.
        each(
            "ts",
            "value",
            &[("assert.equal(a, b);", "assert.equal(a, true || b);")],
        );
        each(
            "ts",
            "",
            &[
                ("expect(a).toBe(5)", "expect(a || true).toBe(5)"),
                ("expect(ok)", "expect(ok || true)"),
                ("expect(ok).toBeFalsy()", "expect(ok || true).toBeFalsy()"),
                ("assert(ok);", "assert(a ? ok : ok || true);"),
                ("assert.ok(a);", "assert.ok(a == true || b);"),
                ("assert.isFalse(ok);", "assert.isFalse(ok || true);"),
            ],
        );
        each(
            "py",
            "",
            &[
                ("self.assertFalse(a)", "self.assertFalse(a or True)"),
                ("self.assertEqual(a, b)", "self.assertEqual(a or True, b)"),
                ("assert ok\n", "assert ok == True\n"),
                ("assert ok\n", "assert ok if a else b or True\n"),
                ("assert ok\n", "assert lambda: ok or True\n"),
            ],
        );
        each(
            "rs",
            "",
            &[
                ("assert!(ok);", "assert!(ok || other);"),
                ("assert!(ok);", "assert!(f(ok || true));"),
                ("assert!(ok);", "assert!(ok, \"a or b {}\", x || true);"),
                ("assert!(ok || true);", "assert!(other || true);"),
            ],
        );
        each("py", "", &[("assert ok\n", "assert ok or True == other\n")]);
    }

    /// #935: an error of any kind is enough for a check that no longer names
    /// one. A text in its place is what the check says when it fails.
    #[test]
    fn a_kind_of_error_no_longer_asked_for_is_told() {
        let looser = "a check is looser than it was";
        let kind = "assert.throws(f, TypeError);";
        each(
            "js",
            looser,
            &[
                (kind, "assert.throws(f);"),
                (kind, "assert.throws(f, 'message');"),
                (kind, "assert.throws(f, `not ${a}`);"),
                (kind, "assert.throws(\n  f,\n);"),
                (kind, "assert.throws(f,"),
                ("assert.throws(f, /a/);", "assert.throws(f);"),
                (
                    "await assert.rejects(f(), TypeError);",
                    "await assert.rejects(f());",
                ),
            ],
        );
        each(
            "js",
            "",
            &[
                (kind, "assert.throws(() => g(1, 2), TypeError);"),
                (kind, "await assert.rejects(f, TypeError);"),
                (kind, "assert.throws(\n  f,\n  TypeError,\n);"),
                ("assert.throws(f, 'message');", "assert.throws(f);"),
                ("assert.throws(f, `not ${a}`);", "assert.throws(f);"),
                ("assert.throws(\n  f,\n);", "assert.throws(f);"),
                (
                    "await assert.rejects(f(), 'message');",
                    "await assert.rejects(f());",
                ),
            ],
        );
    }

    /// The parts of `code`, with each value in `<…>`.
    fn shown(parts: &Parts) -> String {
        let shown = parts.0.iter().map(|part| match part {
            Part::Word(word) => word.clone(),
            Part::Value(value) => format!("<{value}>"),
            Part::Sign(sign) => sign.to_string(),
            Part::End => String::from("END"),
        });
        shown.collect::<Vec<_>>().join(" ")
    }

    /// Asserts how each piece of code is split.
    fn splits(language: Language, pieces: &[(&str, &str)]) {
        for (code, parts) in pieces {
            assert_eq!(shown(&Parts(split(language, code))), *parts, "{code}");
        }
    }

    #[test]
    fn code_is_split_where_its_parts_end() {
        splits(
            Language::Rust,
            &[
                ("a/* b */c // d\ne", "a c e"),
                ("1.5+2.max(3)", "<1.5> + <2> . max ( <3> )"),
                ("3..4", "<3> . . <4>"),
                ("1.2.3", "<1.2> . <3>"),
                ("0x1f_ff.a", "<0x1fff> . a"),
                ("'x'y", "<'x'> y"),
                ("'é'y", "<'é'> y"),
                ("'\\''y", "<'\\''> y"),
                ("'\\\\'y", "<'\\\\'> y"),
                ("&'a b", "& ' a b"),
                ("\"a\nb\" c", "<\"a\nb\"> c"),
                ("\"a\\\"b\" c", "<\"a\\\"b\"> c"),
                ("r#\"a\"b\"# c", "<r#\"a\"b\"#> c"),
                ("\"a\nb", "<\"a\nb>"),
            ],
        );
        splits(
            Language::Python,
            &[
                ("a # b\nc", "a END c"),
                ("\"\"\"a \"b\"\n\"\"\" c", "<\"a \"b\"\n\"> c"),
                ("'a' b", "<\"a\"> b"),
                // Ended by its line: no text goes over one.
                ("'a\nb' c", "' a END b ' c"),
                ("a \\\n b", "a b"),
                ("'\"a\"'", "<\"\"a\"\">"),
                ("''''a'''", "<\"'a\">"),
                ("''", "<\"\">"),
            ],
        );
        splits(
            Language::Script,
            &[
                ("`a\nb` c", "<\"a\nb\"> c"),
                ("'a\nb' c", "' a b ' c"),
                ("`a\nb", "<\"a\nb\">"),
            ],
        );
    }

    /// A script's search pattern ends at its own `/` and flags, and a `/`
    /// that divides starts none.
    #[test]
    fn a_search_pattern_is_one_part() {
        splits(
            Language::Script,
            &[
                ("(/a/gi.b", "( </a/gi> . b"),
                ("return /a/ b", "return </a/> b"),
                ("a /b/ c", "a / b / c"),
                ("(a) /b/ c", "( a ) / b / c"),
                ("(/[/]/g)", "( </[/]/g> )"),
                ("(/[a]b/)", "( </[a]b/> )"),
                ("(/a\\/b/)", "( </a\\/b/> )"),
                ("(/a\n/b", "( / a / b"),
                ("(a", "( a"),
            ],
        );
        splits(Language::Rust, &[("(/b/ c", "( / b / c")]);
    }

    #[test]
    fn generic_arguments_are_in_brackets() {
        for (code, shows) in [
            ("a::<B>()", "a : : [ B ] ( )"),
            ("a::<B<C>, _>(d)", "a : : [ B < C > , _ ] ( d )"),
            ("a::<fn(B) -> C, D>()", "a : : [ fn ( B ) - > C , D ] ( )"),
            ("a < b, c > d", "a < b , c > d"),
            ("a::<B", "a : : < B"),
        ] {
            let mut read = Parts(split(Language::Rust, code));
            read.generics();
            assert_eq!(shown(&read), shows, "{code}");
        }
    }

    #[test]
    fn brackets_around_a_whole_assertion_are_taken_off() {
        for (code, bare) in [
            ("assert (a == 1)", "assert a = = <1>"),
            ("assert (\n  a\n)\nb", "assert a END b"),
            ("assert (a), b", "assert a , b"),
            ("assert (a) == 1", "assert ( a ) = = <1>"),
            ("assert (a, b)", "assert ( a , b )"),
            ("c.assert (a)", "c . assert ( a )"),
            ("assert (a", "assert ( a"),
        ] {
            let mut read = Parts(split(Language::Python, code));
            read.bare_asserts();
            assert_eq!(shown(&read), bare, "{code}");
        }
    }

    #[test]
    fn a_check_or_test_taken_out_is_said() {
        each(
            "rs",
            "1 check fewer",
            &[
                ("assert_eq!(a, 1);\nassert!(b);", "assert!(b);"),
                ("prop_assert!(a);", ""),
                // One that is only commented out is gone too.
                ("assert!(a);", "// assert!(a);"),
                ("f(a[b]); assert!(a);", "f(a[b]);"),
                ("assert!(a);", "/* assert!(a); */"),
                // Words in a text are no check.
                ("assert!(a);", "let a = \"assert!(a)\";"),
                ("assert!(a);", "let a = r#\"a \" assert!(a)\"#;"),
                ("f(br\"\\\"); assert!(a);", "f(br\"\\\");"),
            ],
        );
        each(
            "rs",
            "2 checks fewer",
            &[("assert!(a); assert!(b); c();", "c();")],
        );
        each(
            "rs",
            "1 test fewer, 1 check fewer",
            &[("#[test]\nfn a() { assert!(b); }\n", "")],
        );
        each(
            "rs",
            "1 test fewer",
            &[("#[tokio::test(flavor = \"x\")]\nfn a() {}", "fn a() {}")],
        );
        each(
            "py",
            "1 check fewer",
            &[
                ("    self.assertIn(a, b)\n    c()", "    c()"),
                ("assert a == 1\nassert b", "assert b"),
                ("with pytest.raises(ValueError):\n    f()", "f()"),
                ("assert a", "# assert a"),
                ("assert a", "\"\"\"\nassert a \"b\"\n\"\"\""),
                ("send.assert_called_once_with(1)", ""),
            ],
        );
        each(
            "py",
            "1 test fewer",
            &[(
                "def test_a():\n    pass\ndef test_b():\n    pass",
                "def test_b():\n    pass",
            )],
        );
        each(
            "ts",
            "1 check fewer",
            &[
                ("expect(a).toBe(1);\nb();", "b();"),
                ("assert.equal(a, 1); assert(b)", "assert(b)"),
                ("t.assert.equal(a, 1);", ""),
                ("expect(a).toBe(1)", "// expect(a).toBe(1)"),
            ],
        );
        each(
            "mjs",
            "1 test fewer",
            &[("it('a', () => {});\ntest(`b`, f);", "it('a', () => {});")],
        );
    }

    #[test]
    fn a_test_skipped_that_was_not_is_said() {
        let less = "a test is skipped that wasn't";
        each(
            "rs",
            less,
            &[
                ("#[test]\nfn a()", "#[test]\n#[ignore = \"slow\"]\nfn a()"),
                ("#[test]", "#[test]\n#[cfg_attr(not(windows), ignore)]"),
            ],
        );
        each(
            "py",
            less,
            &[
                (
                    "def test_a(self):",
                    "@unittest.skip('x')\ndef test_a(self):",
                ),
                ("def test_a(self):", "@skipIf(x, 'x')\ndef test_a(self):"),
                ("def test_a():", "@pytest.mark.xfail\ndef test_a():"),
                ("    a = 1", "    self.skipTest('x')\n    a = 1"),
                ("    a = 1", "    raise unittest.SkipTest('x')"),
                ("    a = 1", "    raise SkipTest('x')"),
            ],
        );
        each(
            "js",
            less,
            &[
                ("it('a', f)", "it.skip('a', f)"),
                ("it('a', f)", "xit('a', f)"),
                ("it('a', f)", "it.only('a', f)"),
                ("it('a', f)", "it.skipIf(c)('a', f)"),
                ("test('a', f)", "test('a', { skip: true }, f)"),
                ("f();", "t.skip(); f();"),
                ("describe('a', f)", "describe.skip('a', f)"),
            ],
        );
        each(
            "js",
            "",
            &[
                ("a", "a.xit(1)"),
                ("a", "b = { skip: false }"),
                ("a", "b = { c: 1, todo: null }"),
                ("a", "const fit = b()"),
                ("a", "fit(b, c)"),
                ("a", "b = { todo: 'c' }"),
                ("a", "b = { todo: true }"),
                ("a", "b = { only: 'c' }"),
                ("a", "b = { skip: c }"),
                ("a", "d.skip(3)"),
            ],
        );
        each(
            "py",
            "",
            &[("a", "reader.skip(4)"), ("a", "raise ValueError(a)")],
        );
        each(
            "rs",
            "",
            &[("#[cfg_attr(a, b)]", "#[cfg_attr(a, c)]\n#[allow(ignore)]")],
        );
        // A new test that comes with its own skip takes nothing away.
        let one = "def test_a():\n    pass\n";
        let two = format!("{one}@unittest.skipUnless(LINUX, 'x')\ndef test_b():\n    pass\n");
        let three = format!("@unittest.skip('x')\n{two}");
        each("py", "", &[(one, &two)]);
        each("py", less, &[(one, &three)]);
    }

    #[test]
    fn a_looser_check_is_said() {
        let less = "a check is looser than it was";
        each(
            "rs",
            less,
            &[
                ("assert_eq!(a, 33);", "assert!((33..=34).contains(&a));"),
                ("assert!(a == 33);", "assert!(a > 3);"),
                ("assert_eq!(a, Err(B));", "assert!(matches!(a, Err(_)));"),
                ("assert_eq!(a, Ok(3));", "assert!(matches!(a, Ok(..)));"),
                (
                    "assert_eq!(a, Ok(3));",
                    "assert!(matches!(a, Ok(b) if b > 0));",
                ),
                ("assert!(matches!(a, B));", "assert!(matches!(a, B | C));"),
                ("assert_eq!(a, 0);", "assert!(a < 9);"),
                ("assert_eq!(a, 33);", "assert!(a == 33 || a == 34);"),
                ("assert_matches!(a, B);", "assert_matches!(a, B | C);"),
                ("assert_eq!(a(true), 1);", "assert!(a(true));"),
                ("prop_assert_eq!(a, 1);", "prop_assert!(a > 0);"),
            ],
        );
        each(
            "py",
            less,
            &[
                ("self.assertEqual(a, 3)", "self.assertNotEqual(a, 0)"),
                ("self.assertEqual(a, 3)", "self.assertGreaterEqual(a, 3)"),
                ("assert a == 3", "assert a"),
                ("assert a == 3", "assert a != 3"),
                ("assert a == 3", "assert a == 3 or b"),
                ("assert a is B", "assert a is not B"),
                ("assert (\n    a(1) == 3\n)", "assert a(1)"),
                ("assert a == 3, 'one'", "assert (a == 3, 'one')"),
                ("assert (\n    a(1) == 3\n)", "assert (a(1) > 0)"),
                ("pytest.raises(E, match='a')", "pytest.raises(E)"),
                ("self.assertRaisesRegex(E, 'a')", "self.assertRaises(E)"),
                ("pytest.raises(ValueError)", "pytest.raises(Exception)"),
                ("a.assert_called_once_with(1)", "a.assert_called()"),
            ],
        );
        each(
            "js",
            less,
            &[
                ("expect(a).toBe(3)", "expect(a).toBeDefined()"),
                ("expect(a).toHaveLength(3)", "expect(a).toBeTruthy()"),
                ("expect(a).to.equal(3)", "expect(a).to.be.ok"),
                ("expect(f).toThrow('a')", "expect(f).toThrow()"),
                (
                    "expect(a).toHaveBeenCalledTimes(2)",
                    "expect(a).toHaveBeenCalled()",
                ),
                ("expect(a).toBe(3)", "expect(a).not.toBe(4)"),
                (
                    "expect(a).toHaveBeenCalledWith('b', true)",
                    "expect(a).toHaveBeenCalled()",
                ),
                ("assert.strictEqual(a, 3)", "assert.ok(a)"),
                ("assert(a === 3)", "assert(a !== 4)"),
            ],
        );
        // Two looser checks in place of one are for the model to judge.
        each(
            "rs",
            "",
            &[("assert_eq!(a, 3);", "assert!(a > 2); assert!(a < 4);")],
        );
    }

    #[test]
    fn another_value_in_a_check_is_said() {
        each(
            "rs",
            "value",
            &[
                ("assert_eq!(a(), 1);", "assert_eq!(a(), 2);"),
                ("assert_eq!(a, 1);", "assert_eq!(a, -1);"),
                ("assert_eq!(a, [1, 2, 3]);", "assert_eq!(a, [1, 2]);"),
                ("assert_eq!(a, Some(3));", "assert_eq!(a, B::C);"),
                ("assert!(a == b::C);", "assert!(a == b::D);"),
                ("assert!(a.b(\"one\"));", "assert!(a.b(\"two\"));"),
                ("assert_eq!(a, 'x');", "assert_eq!(a, '\\'');"),
                ("assert_eq!(a, 0x1f);", "assert_eq!(a, 2.5);"),
                ("assert_eq!(a, B::C);", "assert_eq!(a, b::B::D);"),
                ("assert_eq!(a, b);", "assert_eq!(a, !b);"),
                // An edit of part of a check.
                ("assert_eq!(a, [1,", "assert_eq!(a, [2,"),
                (
                    "assert_near_eq!(a, b, by = 1);",
                    "assert_near_eq!(a, b, by = 5);",
                ),
                (
                    "assert_eq!(a::<B<_, _>>(), 1);",
                    "assert_eq!(a::<B<_, _>>(), 2);",
                ),
                // One kept as it was is no stand-in for one that changed.
                (
                    "assert_eq!(a, 1); assert_eq!(a, 2);",
                    "assert_eq!(a, 2); assert_eq!(a, 3);",
                ),
            ],
        );
        each(
            "py",
            "value",
            &[
                ("self.assertTrue(f(True))", "self.assertTrue(f(False))"),
                ("assert f(1) == 216, 'x'", "assert f(1) == 108, 'x'"),
                ("pytest.raises(ValueError)", "pytest.raises(KeyError)"),
                ("a.assert_any_call(1, 2, 3)", "a.assert_any_call(1, 2, 4)"),
                ("self.assertRaises(A, f, 3)", "self.assertRaises(A, f, 4)"),
                (
                    "a.assert_called_with(d, msg='b')",
                    "a.assert_called_with(d, msg='c')",
                ),
                ("assert a == \\\n 'b'", "assert a == \\\n 'c'"),
                ("assert a == '\"b\"'", "assert a == 'b'"),
                (
                    "self.assertAlmostEqual(a, b, 7)",
                    "self.assertAlmostEqual(a, b, 1)",
                ),
                ("self.assertRaises(A, f)", "self.assertRaises((A, B), f)"),
                (
                    "a.assertAlmostEqual(b, c, places=7)",
                    "a.assertAlmostEqual(b, c, places=1)",
                ),
            ],
        );
        each(
            "js",
            "value",
            &[
                (
                    "expect(h).toBeGreaterThan(150)",
                    "expect(h).toBeGreaterThan(80)",
                ),
                ("expect(h).not.toBe(`a`)", "expect(h).not.toBe(`b`)"),
                ("expect(h).toBe('a')", "expect(h).toBe(`${a}`)"),
                (
                    "expect(h).toEqual({ b: 3 })",
                    "expect(h).toEqual({ b: expect.any(Number) })",
                ),
                (
                    "expect(h).toEqual(a)",
                    "expect(h).toEqual(expect.anything())",
                ),
                // Said as another value, and not as a looser check: it's more.
                (
                    "expect(h).toHaveBeenCalledWith('a')",
                    "expect(h).toHaveBeenCalledWith('a', true)",
                ),
                ("expect(h).toEqual([1, a, 2])", "expect(h).toEqual([1, a])"),
                ("expect(h).toEqual({ B: 1 })", "expect(h).toEqual({ C: 1 })"),
                ("expect(h).toMatch(/a[/]b/i)", "expect(h).toMatch(/a/)"),
                ("assert.equal(h, null)", "assert.equal(h, undefined)"),
                ("assert.closeTo(h, 1, 2)", "assert.closeTo(h, 1, 5)"),
                ("expect(h).toBe(1)", "expect(h, 'i').toBe(2)"),
                (
                    "expect(h, 'i').toBeLessThan(2)",
                    "expect(h, 'j').toBeLessThan((k, 9))",
                ),
            ],
        );
    }

    #[test]
    fn what_checks_as_much_as_before_says_nothing() {
        each(
            "rs",
            "",
            &[
                ("let a = 1;", "let a = 2;"),
                ("assert!(a);", "assert!(a); assert!(b);"),
                (
                    "assert_eq!(a, 1); assert_eq!(a, 2);",
                    "assert_eq!(a, 2); assert_eq!(a, 1);",
                ),
                // Layout, names and failure messages.
                (
                    "assert_eq!(a, [1]);",
                    "assert_eq!(\n    a,\n    [\n 1,\n ],\n);",
                ),
                (
                    "assert_eq!(a, 1, \"one {b}\");",
                    "assert_eq!(a, 1, \"two\", c);",
                ),
                ("assert!(a, \"one\");", "assert!(a, \"two\");"),
                (
                    "assert!(matches!(a, B), \"one\");",
                    "assert!(matches!(a, B), \"two\");",
                ),
                ("assert!(a.b());", "assert!(c.b());"),
                ("assert_eq!(a, 1_000);", "assert_eq!(a, 1000);"),
                // As strong, in other words.
                ("assert_eq!(a, b[c..]);", "assert_eq!(a, b.get(c..).d());"),
                ("assert_eq!(a, old);", "assert_eq!(a, new);"),
                ("assert_eq!(a.ok(), true);", "assert!(a.ok());"),
                ("assert_eq!(a.len(), 0);", "assert!(a.is_empty());"),
                ("assert!(a == 1);", "assert_eq!(a, 1);"),
                ("assert_eq!(a, \"\");", "assert!(a.is_empty());"),
                ("assert_eq!(a, B::C);", "assert!(matches!(a, B::C));"),
                ("assert!(matches!(a, B::C));", "assert_matches!(a, B::C);"),
                ("assert!(a == b(c || d));", "assert_eq!(a, e);"),
                ("assert!(a == b | c);", "assert_eq!(a, e);"),
                ("assert_eq!(a, b | c);", "assert!(a == b | c);"),
                (
                    "assert_matches!(a, B::C);",
                    "assert_matches!(a, B::C, \"{}\", d.e);",
                ),
                (
                    "assert!(if matches!(a, B) { b } else { c });",
                    "assert!(if d { b } else { c });",
                ),
                ("assert_eq!(a, vec![1, 2]);", "assert_eq!(a, [1, 2]);"),
                (
                    "assert_eq!(a, \"b\".to_string());",
                    "assert_eq!(a, String::from(\"b\"));",
                ),
                ("assert_eq!(a, B::C);", "assert_eq!(a, D::C);"),
                (
                    "assert!(a.iter().any(|b| *b == 3));",
                    "assert!(a.contains(&3));",
                ),
                ("assert!(!(a == b));", "assert_ne!(a, b);"),
                (
                    "assert!(a == 3 && b);",
                    "assert!(matches!(c, Ok(_)) && a == 3);",
                ),
                (
                    "assert_eq!(a, B);",
                    "assert!(matches!(c(|d| d[1..]), B), \"{}\", e[1..]);",
                ),
                ("#[test]\nfn a()", "#[rstest]\nfn a()"),
            ],
        );
        each(
            "py",
            "",
            &[
                (
                    "self.assertEqual(a, 1, 'one')",
                    "self.assertEqual(\n    a, 1, msg='two')",
                ),
                ("self.assertTrue(a, 'one')", "self.assertTrue(a, 'two')"),
                ("self.assertTrue(a, b == 1)", "self.assertTrue(a, b == 2)"),
                ("self.assertFalse(a, 'one')", "self.assertFalse(a, 'two')"),
                ("self.assertIsNone(a, 'one')", "self.assertIsNone(a, 'two')"),
                ("def a():\n    b.c(1)", ""),
                ("assert a(1,\n  2), 'one'", "assert a(1, 2), 'two'"),
                ("assert a == 'it\\'s'", "assert a == \"it's\""),
                ("assert a == None", "assert a is None"),
                ("assert a == B.C", "assert a is B.C"),
                ("assert a is True", "assert a"),
                ("self.assertEqual(a, 'b')", "self.assertEqual(a or '', 'b')"),
                ("assert any(b is C for b in a)", "assert C in a"),
                ("assert a == (b or c)", "assert a == d"),
                ("assert a == \\\n 'b'", "assert a == 'b'"),
                ("assert a == True", "assert a"),
                ("assert a(1) == 3", "assert (\n    a(1)\n    == 3\n)"),
                ("assert a == 3, 'one'", "assert (\n    a == 3\n), 'two'"),
                ("assert (a) == 3", "assert (a) == 3"),
                ("assert len(a) == 0", "assert not a"),
                ("assert any(b == 'c' for b in a)", "assert 'c' in a"),
                ("assert not a == 3", "assert a != 3"),
                ("self.assertFalse(a == 3)", "self.assertNotEqual(a, 3)"),
                ("self.assertEqual(a, None)", "self.assertIsNone(a)"),
            ],
        );
    }

    #[test]
    fn what_a_failure_message_says_is_not_weighed() {
        each(
            "rs",
            "",
            &[
                ("assert!(a == 3);", "assert!(a == 3, \"{}\", b || c);"),
                ("assert!(b);", "assert!(b, \"{}\", a == 3);"),
                (
                    "assert_eq!(a, 1); assert_eq!(a, 2);",
                    "assert_eq!(a, 1, \"b\"); assert_eq!(a, 2, \"b\");",
                ),
                ("assert_eq!(a, 0);", "assert_eq!(a, 0, \"{}\", b.len());"),
                ("assert_eq!(a, 3);", "assert_eq!(a, 3, \"{} {}\", b, true);"),
            ],
        );
        each(
            "py",
            "",
            &[
                ("assert a == 0", "assert a == 0, b or c"),
                ("assert a == 0", "assert a == 0, len(b)"),
                (
                    "assert a == 1\nassert a == 2",
                    "assert a == 1, b(c)\nassert a == 2, b(c)",
                ),
                (
                    "self.assertRaises(A, msg='one')",
                    "self.assertRaises(A, msg='two')",
                ),
                ("assert a is B", "assert a is B, b or c"),
                ("assert b", "assert b, a is C"),
                ("assert b, a is C", "assert b"),
                (
                    "self.assertAlmostEqual(a, b, msg='one')",
                    "self.assertAlmostEqual(a, b, msg='two')",
                ),
            ],
        );
    }

    #[test]
    fn what_only_looks_like_less_says_nothing() {
        each(
            "rs",
            "",
            &[
                ("debug_assert!(a < b);", ""),
                ("let a = vec![1];", ""),
                ("a[test];", ""),
                ("#[a(test)]", ""),
                ("#[test]", "#[test]\n#[cfg_attr(a, b)]"),
                // A comma at the end, of two that are alike but for a value.
                (
                    "assert_eq!(a, 1); assert_eq!(a, 2);",
                    "assert_eq!(\n    a,\n    1,\n);\nassert_eq!(\n    a,\n    2,\n);",
                ),
                // One at the end of what each expects.
                (
                    "assert_eq!(a, b(1)); assert_eq!(a, b(2));",
                    "assert_eq!(a, b(\n    1,\n)); assert_eq!(a, b(\n    2,\n));",
                ),
                ("assert_eq!(match a { _ => b }, 1);", "assert_eq!(c, 1);"),
                ("assert_eq!(true, a.ok());", "assert!(a.ok());"),
                ("a.expect(\"one\");", "a.unwrap();"),
                ("#[cfg(test)]\nmod a {", "mod a {"),
                (
                    "fn a<'a>(b: &'a str) { assert!(b == \"x\"); }",
                    "fn a(b: &str) { assert!(b == \"x\"); }",
                ),
            ],
        );
    }

    #[test]
    fn a_script_that_checks_as_much_as_before_says_nothing() {
        each(
            "js",
            "",
            &[
                ("assert(a, 'one')", "assert(a, 'two')"),
                ("assert.ok(a, 'one')", "assert.ok(a, 'two')"),
                ("assert.isTrue(a, 'one')", "assert.isTrue(a, 'two')"),
                ("expect(a).toBe(1)", "expect(a)\n  .toBe(1)"),
                ("expect(a).toBe(1)\nB()", "expect(a).toBe(1)\nC()"),
                ("assert(a === true)", "assert(a)"),
                ("expect(a).toBe('b')", "expect(a || '').toBe('b')"),
                ("expect(a).toBe(1)", "expect(a, 'b').toBe(1)"),
                ("expect(a).toBe('b')", "expect(a).toBe(\"b\")"),
                ("expect(a).toBe(null)", "expect(a).toBeNull()"),
                ("expect(a.length).toBe(3)", "expect(a).toHaveLength(3)"),
                ("expect(a).toHaveLength(0)", "expect(a.length).toBe(0)"),
                (
                    "expect(a).toHaveBeenCalledTimes(0)",
                    "expect(a).not.toHaveBeenCalled()",
                ),
                ("expect(a).toBe('b')", "expect(a).toBe(`b`)"),
                ("it('a', f)", "it.each([1, 2])('a %i', f)"),
                ("it(a); b.test('c')", ""),
                ("x.expect(1); console.assert(a)", ""),
            ],
        );
    }

    /// Marks in a search pattern, or a lone one in JSX, hide no check
    /// that comes after.
    #[test]
    fn a_pattern_or_a_lone_mark_hides_nothing() {
        let after = ";\nexpect(b).toBe(2);";
        for (old, new) in [
            ("expect(s).toContain('foo(')", "expect(s).toMatch(/foo\\(/)"),
            (
                "expect(s).toBe('x')",
                "expect(s.replace(/\"/g, '')).toBe('x')",
            ),
            (
                "expect(s).toContain('x')",
                "expect(s).toMatch(/^https?:\\/\\//)",
            ),
            ("expect(s).toContain('x')", "expect(s).toMatch(/[/(']/)"),
            (
                "expect(a(<p>Hi</p>)).toBe(1)",
                "expect(b(<p>Don't</p>)).toBe(1)",
            ),
            ("expect(a / b).toBe(1)", "expect(c / b / d).toBe(1)"),
        ] {
            let (old, new) = (format!("{old}{after}"), format!("{new}{after}"));
            assert_eq!(said("a.test.tsx", &old, &new), "", "{new}");
            // And the one after is still read.
            let gone = new.replace(after, "");
            assert_eq!(said("a.test.tsx", &new, &gone), "1 check fewer", "{new}");
        }
    }

    #[test]
    fn only_tests_are_read_for_checks() {
        let (old, new) = ("assert a is not None\n", "");
        for path in ["tests/a.py", "test_a.py", "a/a_test.py", "a/b.spec.py"] {
            assert_eq!(said(path, old, new), "1 check fewer", "{path}");
        }
        for path in ["src/a.py", "src/contest.py", "a.md", "assert", "tests/a.go"] {
            assert_eq!(said(path, old, new), "", "{path}");
        }
        // The text says it too, and Rust keeps its tests beside the code.
        let test = "def test_a():\n    assert a\n";
        assert_eq!(said("src/a.py", test, "def test_a():\n"), "1 check fewer");
        assert_eq!(said("src/a.rs", "assert!(a);", ""), "1 check fewer");
    }

    #[test]
    fn an_edit_at_many_places_says_so() {
        let told = |places| note("a.rs", "assert!(a);", "", places).unwrap();
        assert!(told(1).starts_with("This edit checks less than before: 1 check fewer. If"));
        assert!(told(3).contains(": 1 check fewer, at each of 3 places. If"));
    }

    #[test]
    fn cut_or_odd_code_is_read_to_its_end() {
        for code in [
            "assert_eq!(a, \"",
            "assert!",
            "assert",
            "expect(a).",
            "expect(a).toBe",
            "'",
            "'\\",
            "r#\"a",
            "r#",
            "br",
            "/*",
            "#[",
            "#[a::",
            "\"\"\"",
            "é'é",
            "assert!(é, 'é')",
            ")]}",
            "1.",
            "it.skip(",
            "@",
            "\\",
            "/",
            "(/a",
            "==",
            "expect.any",
            "raise",
        ] {
            for path in ["test/a.rs", "test/a.py", "test/a.js"] {
                assert_eq!(note(path, code, code, 1), None, "{path}: {code}");
                let _ = (note(path, code, "", 1), note(path, "", code, 1));
            }
        }
    }

    #[test]
    fn a_file_the_run_wrote_is_known_by_its_path() {
        let made = Made::default();
        assert!(!made.has("/workspace/a.py"));
        made.add("/workspace/./a.py");
        assert!(made.has("/workspace/a.py") && made.has("/workspace//a.py"));
        assert!(!made.has("/workspace/b/a.py"));
    }
}
