//! An edit that checks less than before, told to the model (#935).
//!
//! The quick way to make a failing test pass is to bend the test: take a
//! check out, loosen it, skip it, or copy what the code gives now into
//! what the test expects. The suite is then green and shows nothing. Some
//! of those edits are right, as when the behaviour was meant to change, so
//! none is refused. The edit's result says what it took away, and asks for
//! the reason in the answer.
//!
//! It reads the text an edit takes out and the text it puts in, or a whole
//! file and what's written over it, in Rust, Python, JavaScript and
//! TypeScript, as whole checks: comments, spacing, quote marks and failure
//! messages are left out. Python and the scripts are read only where the
//! path or the text is a test's; Rust keeps tests beside the code, so every
//! `assert!` but a `debug_assert!` counts. It doesn't follow values named
//! elsewhere, a table of cases that isn't written out where it's used,
//! snapshots, or words with a lone quote mark in JSX. It weighs a check only
//! by the exact value or error it asks for: one that asks for a part of
//! something weighs more only than one that asks for anything of the same
//! thing. A file the run wrote itself is its own to change.
//!
//! A wrong word here teaches a model to pass over the right ones, so where
//! it isn't sure it says nothing. What became of a check is told only inside
//! one test, by its name.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use claims::Claim;

mod claims;

/// What follows the list of what an edit took away.
const LESS: &str = "If the task asks for that, or the same thing is checked somewhere else now, go on. If it is there to make a failing test pass, put it back and fix the code. Either way, say in your answer what you changed and why.";

/// What the model is told when a value in a check is another.
const OTHER: &str = "This edit changes a value in a check. If that is what the test expects, it must come from the task, not from what the code gives now. Say in your answer what you changed and why.";

/// What the model is told when a check asks for what it used to rule out.
const OPPOSITE: &str = "This edit turns a check into its opposite. If that is what the test expects, it must come from the task, not from what the code does now. Say in your answer what you changed and why.";

/// The files a run wrote in its computer that weren't there before, those it
/// found there, and whether it changed any file.
#[derive(Debug, Default)]
pub struct Made {
    paths: Mutex<BTreeSet<String>>,
    seen: Mutex<BTreeSet<String>>,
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
        put(&self.paths, path);
    }

    /// Whether the run wrote the file at `path`.
    #[must_use]
    pub fn has(&self, path: &str) -> bool {
        holds(&self.paths, path)
    }

    /// Notes a file that the run found there: it read it, or changed it.
    pub fn see(&self, path: &str) {
        put(&self.seen, path);
    }

    /// Whether the run found a file at `path`.
    #[must_use]
    pub fn saw(&self, path: &str) -> bool {
        holds(&self.seen, path)
    }
}

fn put(paths: &Mutex<BTreeSet<String>>, path: &str) {
    let mut paths = paths.lock().unwrap_or_else(PoisonError::into_inner);
    paths.insert(plain(path));
}

fn holds(paths: &Mutex<BTreeSet<String>>, path: &str) -> bool {
    let paths = paths.lock().unwrap_or_else(PoisonError::into_inner);
    paths.contains(&plain(path))
}

/// A path without its `.` and empty parts, so one file is found by either.
/// One that doesn't start at the root is under the workspace.
fn plain(path: &str) -> String {
    let start = if path.starts_with('/') {
        ""
    } else {
        "/workspace"
    };
    let parts = start.split('/').chain(path.split('/'));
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

/// Whether a file's checks can be read, by its path.
#[must_use]
pub fn reads(path: &str) -> bool {
    Language::of(path).is_some()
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
    let changed = Changed::of(&old, &new);
    if let Some(gone) = changed.cases_fewer() {
        less.push(match gone {
            1 => String::from("1 case fewer"),
            _ => format!("{gone} cases fewer"),
        });
    }
    if changed.is_looser() || changed.panics(Some(true), Some(false)) {
        less.push(String::from("a check is looser than it was"));
    }
    let always = |read: &Read| read.checks.iter().filter(|check| check.always).count();
    if always(&new) > always(&old) {
        less.push(String::from("a check passes whatever value it's given"));
    }
    if changed.panics(None, Some(true)) || changed.panics(None, Some(false)) {
        less.push(String::from("a test passes now only if it panics"));
    }
    // A new test may come with a skip of its own.
    if new.skips.saturating_sub(old.skips) > new.tests.saturating_sub(old.tests) {
        less.push(String::from("a test is skipped that wasn't"));
    }
    if less.is_empty() {
        let said = if changed.opposite {
            OPPOSITE
        } else if changed.has_another_value() {
            OTHER
        } else {
            return None;
        };
        return Some(String::from(said));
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

/// The checks an edit took out and those it put in, without the ones that
/// are there before and after.
struct Changed<'r> {
    old: &'r Read,
    new: &'r Read,
    /// Each with how many before it, in its test, are there before and after.
    gone: Vec<(usize, &'r Check)>,
    come: Vec<(usize, &'r Check)>,
    /// Whether one was turned into its opposite. The two are in neither list.
    opposite: bool,
}

impl<'r> Changed<'r> {
    fn of(old: &'r Read, new: &'r Read) -> Self {
        let mut was = vec![false; old.checks.len()];
        let mut stays = vec![false; new.checks.len()];
        // The one in the same test first: many tests check `r.ok`.
        for anywhere in [false, true] {
            for (check, was) in old.checks.iter().zip(&mut was).filter(|(_, was)| !**was) {
                let left = new.checks.iter().zip(&mut stays);
                let mut left = left.filter(|(other, stays)| {
                    !**stays && other.text == check.text && (anywhere || other.test == check.test)
                });
                if let Some((_, stays)) = left.next() {
                    *stays = true;
                    *was = true;
                }
            }
        }
        let mut changed = Self {
            old,
            new,
            gone: placed(&old.checks, &was),
            come: placed(&new.checks, &stays),
            opposite: false,
        };
        changed.turn();
        changed
    }

    /// Takes out each check that was turned into its opposite: in one test,
    /// at one place in it, with the rest of the test as it was. Anywhere else
    /// it's of something new, and `toBe(true)` to `toBe(false)` is another
    /// value.
    fn turn(&mut self) {
        let (mut gone, mut come) = (std::mem::take(&mut self.gone), self.come.clone());
        let before = gone.len();
        gone.retain(|(place, check)| {
            let turned = come.iter().position(|(other_place, other)| {
                (place, &check.test, check.at) == (other_place, &other.test, other.at)
                    && other.shape != check.shape
                    && other.claim.is_opposite_of(&check.claim)
                    && self.is_set_up_the_same(&check.test)
            });
            if let Some(turned) = turned {
                come.remove(turned);
            }
            turned.is_none()
        });
        self.opposite = gone.len() < before;
        (self.gone, self.come) = (gone, come);
    }

    /// Whether all of a test but its checks is as it was.
    fn is_set_up_the_same(&self, test: &str) -> bool {
        let rest = |read: &'r Read| read.tests_by_name.get(test).map(|test| &test.rest);
        rest(self.old) == rest(self.new)
    }

    /// Whether what came asks for less than what's gone from the same test.
    /// Two in place of one are for the model to judge, and so is one that may
    /// have gone to another test.
    fn is_looser(&self) -> bool {
        let tests: BTreeSet<_> = self.gone.iter().map(|(_, check)| &check.test).collect();
        self.old.checks.len() == self.new.checks.len()
            && tests.into_iter().any(|test| {
                let of = |checks: &[(usize, &'r Check)]| -> Vec<&'r Check> {
                    let checks = checks.iter().map(|(_, check)| *check);
                    checks.filter(|check| check.test == *test).collect()
                };
                let (gone, come) = (of(&self.gone), of(&self.come));
                let any = || gone.iter().any(|check| self.asks_for_any(check, &come));
                gone.len() == come.len() && (weighs_less(&gone, come.clone()) || any())
            })
    }

    /// Whether `check` asked for a part of something, and one that came asks
    /// only for something to be there: `assert 'full' in out` to `assert out`.
    /// Not where the part, or a check of the same thing, is still in the test.
    fn asks_for_any(&self, check: &Check, come: &[&Check]) -> bool {
        let Some(part) = check.claim.part() else {
            return false;
        };
        let (any, others): (Vec<&Check>, Vec<&Check>) =
            (come.iter().copied()).partition(|other| other.claim.asks_for_any_of(&check.claim));
        let here = self.new.checks.iter();
        let mut here = here.filter(|other| other.test == check.test);
        let rest = self.new.tests_by_name.get(&check.test);
        !any.is_empty()
            && self.is_set_up_the_same(&check.test)
            && !others
                .iter()
                .any(|other| other.text.contains(check.claim.thing()))
            && !here.any(|other| other.text.contains(part))
            && !rest.is_some_and(|test| test.rest.contains(part))
    }

    /// Whether a check is gone and one of the same thing, with another value,
    /// is there in its test in its place. With more checks than before, one
    /// further on is new, and not this one.
    fn has_another_value(&self) -> bool {
        self.gone.iter().any(|(place, check)| {
            let of = |checks: &[(usize, &Check)]| {
                let same = checks.iter().filter(|(_, other)| other.test == check.test);
                same.count()
            };
            let as_many = of(&self.gone) == of(&self.come);
            self.come.iter().any(|(other_place, other)| {
                other.test == check.test
                    && (as_many || place == other_place)
                    && other.has_another_value_than(check)
            })
        })
    }

    /// How many cases a test no longer runs. Only where each has one table
    /// before and after, all else is the same, and no row came: any of those
    /// may be where a case went. Two tables in one test are multiplied, and
    /// so is one around tests that have their own.
    fn cases_fewer(&self) -> Option<usize> {
        let (old, new) = (self.old.rows()?, self.new.rows()?);
        let tables = |rows: &BTreeSet<(&str, Option<&str>)>| {
            rows.iter().filter(|(_, row)| row.is_none()).count()
        };
        let gone = old.difference(&new).count();
        let same = old.is_superset(&new)
            && tables(&old) == tables(&new)
            && self.old.tests == self.new.tests
            && self.gone.is_empty()
            && self.come.is_empty();
        (same && gone > 0).then_some(gone)
    }

    /// Whether a test that's there before and after asked for a panic as
    /// `before`, and asks for one as `after` now: by its words, or any.
    fn panics(&self, before: Option<bool>, after: Option<bool>) -> bool {
        self.old.tests_by_name.iter().any(|(name, test)| {
            let now = self.new.tests_by_name.get(name);
            test.panics == before && now.is_some_and(|now| now.panics == after)
        })
    }
}

/// The checks that don't stay, each with how many before it in its test do.
fn placed<'r>(checks: &'r [Check], stays: &[bool]) -> Vec<(usize, &'r Check)> {
    let (mut before, mut test) = (0_usize, "");
    let mut placed = Vec::new();
    for (check, stays) in checks.iter().zip(stays) {
        if check.test != test {
            (before, test) = (0, &check.test);
        }
        if *stays {
            before += 1;
        } else {
            placed.push((before, check));
        }
    }
    placed
}

/// Whether the checks that came pin less down than those that are gone.
fn weighs_less(gone: &[&Check], mut come: Vec<&Check>) -> bool {
    let mut lost = 0_usize;
    for check in gone {
        let same = come.iter().position(|other| {
            other.shape == check.shape
                || other.claim.is_one_value()
                || other.claim.is_as_exact_as(&check.claim)
        });
        match same {
            Some(same) => {
                come.remove(same);
            }
            None => lost += check.strength,
        }
    }
    come.iter().map(|check| check.strength).sum::<usize>() < lost
}

/// One check, without its spacing and failure message.
#[derive(Default)]
struct Check {
    /// The name of the test it's in, and how much of the test's other code
    /// is before it.
    test: String,
    at: usize,
    text: String,
    /// Its text with every value left out, and those values.
    shape: String,
    values: Vec<String>,
    /// Its text up to what it expects, where it compares two things.
    about: Option<String>,
    /// The values it expects: what is written out, its signs, and names
    /// that start with a capital, as a type's or a variant's do. A back quote
    /// stands for what isn't known.
    expected: Vec<String>,
    /// The other names in what it expects: what they stand for isn't known.
    names: Vec<String>,
    /// How much it pins down, beyond that it holds.
    strength: usize,
    /// Whether it holds whatever value it's given: `x || true`.
    always: bool,
    claim: Claim,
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
                self.values.push(value.clone());
            }
            Part::Sign(sign) => {
                self.text.push(*sign);
                self.shape.push(*sign);
            }
            Part::End => {}
        }
    }

    /// Whether this one compares the same thing as `old` with a value that's
    /// surely another.
    fn has_another_value_than(&self, old: &Self) -> bool {
        if self.shape == old.shape {
            let mut values = self.values.iter().zip(&old.values);
            return values.any(|(value, old)| {
                value != old && !value.starts_with('`') && !old.starts_with('`')
            });
        }
        let known = |check: &Self| !check.expected.iter().any(|value| value.starts_with('`'));
        let names = |check: &Self, other: &Self| {
            let mut names = check.names.iter();
            names.all(|name| other.text.contains(&format!(" {name}")))
        };
        // `raises(E)` to `raises(E, match='a')` asks for more, and the other
        // way round it's looser, if the words aren't checked after.
        let more = |check: &Self, other: &Self| {
            check.is_of_a_raise() && other.text.starts_with(check.text.trim_end_matches(')'))
        };
        self.claim.counts_other_than(&old.claim)
            || (old.about.is_some()
                && self.about == old.about
                && self.expected != old.expected
                && known(self)
                && known(old)
                && names(self, old)
                && (names(old, self) || self.text.contains(" expect. any"))
                && !more(self, old)
                && !more(old, self))
    }

    /// Whether what it expects is raised.
    fn is_of_a_raise(&self) -> bool {
        let about = self.about.as_deref().unwrap_or_default();
        about.rsplit(' ').next().is_some_and(raises)
    }
}

/// A test, or the code outside every test.
#[derive(Default)]
struct Test {
    /// Its code, but for its checks and the signs that end a line.
    rest: String,
    /// Whether it's one test, and not what's around some.
    one: bool,
    /// Whether it has to panic, and then whether in given words.
    panics: Option<bool>,
    /// How many tables it's run with, and their rows. Rows that are a line
    /// each, `#[case(1)]`, are one table.
    tables: usize,
    lines: bool,
    rows: BTreeSet<String>,
}

/// What a piece of code holds of tests.
#[derive(Default)]
struct Read {
    checks: Vec<Check>,
    tests: usize,
    skips: usize,
    tests_by_name: BTreeMap<String, Test>,
    /// Whether a test uses a table that isn't written out where it's used, or
    /// can't be counted.
    elsewhere: bool,
}

impl Read {
    fn of(language: Language, code: &str) -> Self {
        let mut parts = Parts::of(split(language, code));
        match language {
            Language::Rust => parts.generics(),
            Language::Python => parts.bare_asserts(),
            Language::Script => parts.types(),
        }
        parts.pair();
        let mut read = Self::default();
        // The names of all that it's in, each with where it ends.
        let mut inside: Vec<(String, usize)> = Vec::new();
        // Nothing is looked for inside a test or a table but its checks, nor
        // twice in what stands before one.
        let (mut past, mut test_end, mut table_end) = (0, 0, 0);
        for at in 0..parts.0.len() {
            // One in a check is read with it.
            if at < past {
                continue;
            }
            while inside.last().is_some_and(|(_, end)| *end <= at) {
                inside.pop();
            }
            let mut one = false;
            if at >= test_end {
                let start = parts.past_attributes(language, at);
                test_end = start;
                if let Some((name, end, test)) = parts.opens(language, at, start) {
                    let around = inside.last().map_or("", |(name, _)| name);
                    inside.push((format!("{around}{name}\n"), end));
                    one = test;
                    test_end = if one { end } else { start };
                }
            }
            let name = inside.last().map_or("", |(name, _)| name);
            let test = read.tests_by_name.entry(name.to_owned()).or_default();
            test.one |= one;
            read.tests += usize::from(parts.starts_test(language, at));
            read.skips += usize::from(parts.skips(language, at));
            if language == Language::Rust && parts.attribute(at) == Some("should_panic") {
                test.panics = Some(parts.sign(at + 3, '('));
            }
            match (at >= table_end)
                .then(|| parts.cases(language, at))
                .flatten()
            {
                Some(Cases::Line(row)) => {
                    test.lines = true;
                    test.rows.insert(row);
                }
                Some(Cases::Table(rows)) => {
                    table_end = parts.closes(at + 1).unwrap_or(at);
                    test.tables += 1;
                    test.rows.extend(rows);
                }
                Some(Cases::Elsewhere) => read.elsewhere = true,
                None => {}
            }
            if let Some(call) = parts.call(language, at) {
                // What it's a method of is its own: `m` of `m.assert_called()`.
                let owner = parts.text(parts.owned_by(at).start..at);
                if let Some(rest) = test.rest.strip_suffix(&owner) {
                    test.rest.truncate(rest.len());
                }
                let mut check = parts.check(language, &call);
                (check.test, check.at) = (name.to_owned(), test.rest.len());
                read.checks.push(check);
                past = call.end;
            } else if !parts.sign(at, ';') {
                let next = at + 1;
                test.rest.push_str(&parts.text(at..next));
            }
        }
        read
    }

    /// Each test that has a table, by itself and with each of its rows. None
    /// where the rows aren't all its cases.
    fn rows(&self) -> Option<BTreeSet<(&str, Option<&str>)>> {
        let count = |test: &Test| test.tables + usize::from(test.lines);
        let tests = || (self.tests_by_name.iter()).filter(|(_, test)| count(test) > 0);
        let around = tests().any(|(_, test)| !test.one) && tests().count() > 1;
        if self.elsewhere || around || tests().any(|(_, test)| count(test) > 1) {
            return None;
        }
        let rows = tests().flat_map(|(name, test)| {
            let rows = test.rows.iter().map(|row| Some(row.as_str()));
            rows.chain([None]).map(|row| (name.as_str(), row))
        });
        Some(rows.collect())
    }
}

/// Cases a test is run with.
enum Cases {
    /// One row, on a line of its own.
    Line(String),
    Table(Vec<String>),
    Elsewhere,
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

/// How many parts are looked at for where type arguments or a loop's first
/// line end: further, and it's something else.
const TYPES: usize = 1000;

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

/// A piece's parts, where the bracket that opens at each is closed, and where
/// the one that closes at each was opened.
struct Parts(Vec<Part>, Vec<Option<usize>>, Vec<Option<usize>>);

impl Parts {
    fn of(parts: Vec<Part>) -> Self {
        let mut parts = Self(parts, Vec::new(), Vec::new());
        parts.pair();
        parts
    }

    /// Notes where each bracket is closed, once for all that ask.
    fn pair(&mut self) {
        self.1 = vec![None; self.0.len()];
        self.2 = self.1.clone();
        let mut open = Vec::new();
        for (at, part) in self.0.iter().enumerate() {
            match part {
                Part::Sign('(' | '[' | '{') => {
                    open.push(at);
                    // One that isn't closed goes on to the end: an edit may
                    // stop inside a check.
                    if let Some(end) = self.1.get_mut(at) {
                        *end = Some(self.0.len());
                    }
                }
                Part::Sign(')' | ']' | '}') => {
                    let open = open.pop();
                    if let Some(end) = open.and_then(|open| self.1.get_mut(open)) {
                        *end = Some(at + 1);
                    }
                    if let Some(start) = self.2.get_mut(at) {
                        *start = open;
                    }
                }
                Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End => {}
            }
        }
    }

    fn word(&self, at: usize) -> Option<&str> {
        match self.0.get(at) {
            Some(Part::Word(word)) => Some(word),
            _ => None,
        }
    }

    /// The word at `at`, unless it's a method's or a field's name: `or` of
    /// `a or b`, and not that of `a.or(b)`.
    fn operator(&self, at: usize) -> Option<&str> {
        self.word(at).filter(|_| !self.after(at, '.'))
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
            let end = (at..self.0.len()).take(TYPES).find(|place| {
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

    /// Takes TypeScript's type arguments out, as in `toEqual<Foo>(a)`. They
    /// check nothing when the test runs.
    fn types(&mut self) {
        let mut kept = Vec::with_capacity(self.0.len());
        let mut past = 0;
        for (at, part) in self.0.iter().enumerate() {
            if at < past {
                continue;
            }
            let typed = self.sign(at, '<') && matches!(self.before(at), Some(Part::Word(_)));
            match typed.then(|| self.types_end(at)).flatten() {
                Some(end) => past = end,
                None => kept.push(part.clone()),
            }
        }
        self.0 = kept;
    }

    /// Just after the `>` of the type arguments that start at `at`, where a
    /// call's `(` is next. A comparison has none.
    fn types_end(&self, at: usize) -> Option<usize> {
        let mut depth = 0_usize;
        for place in (at..).take(TYPES) {
            match self.0.get(place)? {
                Part::Sign('<') => depth += 1,
                // Not the one of `=>`.
                Part::Sign('>') if !self.after(place, '=') => depth -= 1,
                Part::Sign(sign @ ('&' | '|')) if self.after(place, *sign) => return None,
                Part::Sign('!' | '+' | '-' | '*' | '/' | '%' | '#' | '@') => return None,
                Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End => {}
            }
            if depth == 0 {
                return Some(place + 1).filter(|end| self.sign(*end, '('));
            }
        }
        None
    }

    /// Takes off the brackets around a whole Python assertion, which only
    /// let it go on over lines: `assert (a == 1)`. Not those of
    /// `assert (a == 1, "why")`, which is a pair, and always holds.
    fn bare_asserts(&mut self) {
        let mut kept = Vec::with_capacity(self.0.len());
        let mut past = 0;
        for (at, part) in self.0.iter().enumerate() {
            if at < past {
                continue;
            }
            kept.push(part.clone());
            let whole = self.word(at) == Some("assert") && !self.after(at, '.');
            let open = at + 1;
            let end = self.closes(open).filter(|end| {
                let last = matches!(self.0.get(*end), None | Some(Part::End | Part::Sign(',')));
                let one = self.comma(open, *end).is_none();
                whole && last && one && self.sign(open, '(') && self.after(*end, ')')
            });
            if let Some(end) = end {
                let inside = self.0.get(open + 1..end - 1).unwrap_or_default();
                kept.extend(inside.iter().filter(|part| **part != Part::End).cloned());
                past = end;
            }
        }
        self.0 = kept;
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
                value == "true" || (value.starts_with(['"', '`']) && self.word(at) == Some("skip"))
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
        let last = self.onward(at + 2, |at| self.sign(at + 1, ':').then_some(at + 3));
        self.word(last)
    }

    /// Where the attributes or decorators end that start at `at`.
    fn past_attributes(&self, language: Language, at: usize) -> usize {
        match language {
            Language::Rust => self.onward(at, |at| {
                let one = self.sign(at, '#') && self.sign(at + 1, '[');
                self.closes(at + 1).filter(|_| one)
            }),
            Language::Python if matches!(self.before(at), None | Some(Part::End)) => {
                self.onward(at, |at| {
                    let one = self.sign(at, '@');
                    one.then(|| self.past_ends(self.statement(at)))
                })
            }
            Language::Python | Language::Script => at,
        }
    }

    /// The test that starts at `at`, or what some tests are kept in: its
    /// name, where it ends, and whether it's one test. In Rust each function
    /// counts as one. Its attributes end at `start`.
    fn opens(
        &self,
        language: Language,
        at: usize,
        mut start: usize,
    ) -> Option<(String, usize, bool)> {
        match language {
            Language::Rust => {
                if self.word(at) == Some("mod") && self.sign(at + 2, '{') {
                    return Some((self.text(at..at + 2), self.closes(at + 2)?, false));
                }
                // `pub(crate) async`, after its attributes.
                let before = |at| {
                    self.sign(at, '(')
                        || matches!(self.word(at), Some("pub" | "async" | "unsafe" | "const"))
                };
                if start != at {
                    start = self.onward(start, |at| before(at).then(|| self.beyond(at)));
                }
                if self.word(start) != Some("fn") {
                    return None;
                }
                self.word(start + 1)?;
                let body = self.next(start, TYPES, |at| self.sign(at, '{'));
                let end = body.and_then(|body| self.closes(body));
                let name = self.text(start..start + 2);
                Some((name, end.unwrap_or(start + 2), true))
            }
            Language::Python => {
                let line = matches!(self.before(at), None | Some(Part::End));
                let class = self.word(at) == Some("class");
                start += usize::from(self.word(start) == Some("async"));
                if !(line && (class || self.starts_test(language, start))) {
                    return None;
                }
                // Up to the next one, whatever comes between.
                let end = self.onward(self.statement(start), |end| {
                    self.0.get(end)?;
                    let next = self.past_ends(end);
                    let test = next + usize::from(self.word(next) == Some("async"));
                    let other = self.word(next) == Some("class")
                        || (!class && (self.sign(next, '@') || self.starts_test(language, test)));
                    (!other).then(|| self.statement(next))
                });
                Some((self.text(start..start + 2), end, !class))
            }
            Language::Script => {
                let around = matches!(self.word(at), Some("describe" | "fdescribe" | "xdescribe"));
                if !(self.starts_test(language, at) || (around && !self.after(at, '.'))) {
                    return None;
                }
                // Past `.each([…])` or `.skipIf(a)` to what has its title.
                let mut open = at + 1;
                for _ in 0..4 {
                    if self.sign(open, '.') {
                        open += 2;
                    } else if let Some(Part::Value(title)) = self.0.get(open + 1) {
                        return Some((title.clone(), self.closes(open)?, !around));
                    } else {
                        open = self.beyond(open);
                    }
                }
                None
            }
        }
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
                let inside = || at..self.closes(at + 1).unwrap_or_default();
                name == "ignore"
                    || (name == "cfg_attr" && inside().any(|at| self.word(at) == Some("ignore")))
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

    /// The cases that `at` starts, where a test is run with them.
    fn cases(&self, language: Language, at: usize) -> Option<Cases> {
        match (language, self.word(at)) {
            (Language::Rust, Some("case")) => {
                let attribute =
                    self.after(at, '[') && at.checked_sub(2).is_some_and(|at| self.sign(at, '#'));
                // `#[case::name(1)]`, but not the `#[case]` of an argument.
                let open = if self.sign(at + 1, ':') {
                    at + 4
                } else {
                    at + 1
                };
                let row = attribute.then(|| self.closes(open))??;
                Some(Cases::Line(self.text(open..row)))
            }
            // Each of these runs every row once more.
            (Language::Rust, Some("values")) => {
                (self.after(at, '[') && self.sign(at + 1, '(')).then_some(Cases::Elsewhere)
            }
            (Language::Python, Some("parametrize")) => {
                let end = self.closes(at + 1)?;
                let table = self.comma(at + 1, end)?;
                let end = self.comma(table, end).unwrap_or(end);
                Some(self.table(self.unnamed(table + 1)..end))
            }
            (Language::Script, Some("each")) => {
                let mut owner = self.owner(at);
                if matches!(owner, Some("only" | "skip" | "concurrent")) {
                    owner = self.owner(at.checked_sub(2)?);
                }
                if !matches!(owner, Some("it" | "test" | "describe")) {
                    return None;
                }
                if !self.sign(at + 1, '(') {
                    return Some(Cases::Elsewhere);
                }
                let end = self.closes(at + 1)?;
                Some(self.table(at + 2..end - usize::from(self.after(end, ')'))))
            }
            (_, Some("for")) => self.looped(language, at),
            (Language::Script, Some("forEach")) => Some(Cases::Elsewhere),
            _ => None,
        }
    }

    /// The first part from `at` that is no line's end.
    fn past_ends(&self, at: usize) -> usize {
        let mut rest = at..self.0.len();
        rest.find(|at| self.0.get(*at) != Some(&Part::End))
            .unwrap_or(self.0.len())
    }

    /// Where the argument at `at` starts, past the name it's given by.
    fn unnamed(&self, at: usize) -> usize {
        let at = self.past_ends(at);
        at + if self.named(at).is_some() { 2 } else { 0 }
    }

    /// The table a loop goes through, where its body checks something.
    fn looped(&self, language: Language, at: usize) -> Option<Cases> {
        // What it names each row comes first, and it's short.
        let from = at + 1 + usize::from(language == Language::Script);
        let start = self.next(from, 40, |at| matches!(self.word(at), Some("in" | "of")))?;
        let mut start = self.onward(start + 1, |at| {
            let named = self.sign(at, '&') || self.word(at) == Some("mut");
            named.then_some(at + 1)
        });
        if self.word(start) == Some("vec") {
            start += 2;
        }
        let opens = if language == Language::Python {
            ':'
        } else {
            '{'
        };
        let body = self.next(start, TYPES, |at| self.sign(at, opens))?;
        let end = if language == Language::Python {
            // Its first line alone: where the rest ends isn't known.
            self.statement(self.past_ends(body + 1))
        } else {
            self.closes(body)?
        };
        let checks = |at| self.word(at) == Some("subTest") || self.call(language, at).is_some();
        let mut inside = (body..end).take(TYPES);
        inside.any(checks).then(|| self.table(start..body))
    }

    /// The first part from `at` that `is` so, in no bracket that opens after
    /// `at`, and at most so many steps away.
    fn next(&self, at: usize, steps: usize, is: impl Fn(usize) -> bool) -> Option<usize> {
        let mut at = at;
        for _ in 0..steps {
            if is(at) {
                return Some(at);
            }
            if self.sign(at, ';') || self.0.get(at).is_none() {
                return None;
            }
            at = self.beyond(at);
        }
        None
    }

    /// The table that a piece is, with nothing around it: the rows it has
    /// written out.
    fn table(&self, range: Range<usize>) -> Cases {
        let mut before = range.start;
        let Some(end) = self.closes(before).filter(|_| !self.sign(before, '{')) else {
            return Cases::Elsewhere;
        };
        let rest = self.text(end..range.end);
        if !matches!(rest.as_str(), "" | ")" | ". iter()" | ". into_iter()") {
            return Cases::Elsewhere;
        }
        let end = end - usize::from(self.closing(end - 1));
        let mut rows = Vec::new();
        let inside = before + 1..end;
        let commas = self.top(&inside).filter(|at| self.sign(*at, ','));
        for next in commas.chain([end]) {
            let row = self.past_ends(before + 1);
            if row >= end {
                break;
            }
            // One of these is many rows, or none.
            let many = self.top(&(row..next)).any(|at| {
                (at == row && (self.sign(at, '*') || self.sign(at, '.')))
                    || self.sign(at, ';')
                    || self.word(at) == Some("for")
            });
            if many {
                return Cases::Elsewhere;
            }
            rows.push(self.text(row..next));
            before = next;
        }
        Cases::Table(rows)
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
                // `expect.poll(…)` and `expect.soft(…)`
                if matches!(self.word(at + 2), Some("poll" | "soft")) && self.sign(at + 1, '.') {
                    call.open = at + 3;
                }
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
        if call.chained {
            call.end = self.onward(call.end, |at| {
                let more = self.sign(at, '.') && self.word(at + 1).is_some();
                more.then(|| self.closes(at + 2).unwrap_or(at + 2))
            });
        }
        Some(call)
    }

    /// Where what opens at `at` is closed, just after it.
    fn closes(&self, at: usize) -> Option<usize> {
        self.1.get(at).copied().flatten()
    }

    /// The next part after the one at `at` and all that's in its bracket.
    fn beyond(&self, at: usize) -> usize {
        self.closes(at).unwrap_or(at + 1)
    }

    /// Where it ends that goes on from `at` to each place `next` gives. Each
    /// is further on, so there are no more of them than parts: with that for
    /// its bound, a mistake in one can't keep it going.
    fn onward(&self, at: usize, mut next: impl FnMut(usize) -> Option<usize>) -> usize {
        let mut last = at;
        for _ in &self.0 {
            let Some(place) = next(last) else {
                break;
            };
            last = place;
        }
        last
    }

    /// Where a Python statement that starts at `at` ends: at a line's end
    /// outside every bracket.
    fn statement(&self, at: usize) -> usize {
        let ends = |at: &usize| self.0.get(*at) == Some(&Part::End);
        let line = at..self.0.len();
        self.top(&line).find(ends).unwrap_or(self.0.len())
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
        let inside = call.open + 1..end;
        let commas = self.top(&inside).filter(|at| self.sign(*at, ','));
        let mut arguments = (1..).zip(commas);
        let message = arguments.find(|(arguments, comma)| {
            let given = self.named(comma + 1);
            let after = given.is_none() && *arguments == call.kept;
            after || (given == Some("msg") && !mock)
        });
        message.map_or(end, |(_, comma)| comma)..end
    }

    /// Reads one check: what it says, but for its failure message, and how
    /// much it pins down.
    fn check(&self, language: Language, call: &Call) -> Check {
        let mut check = Check::default();
        // How deep its own arguments are.
        let own = usize::from(call.open != call.at);
        let closed = self.closes(call.open).unwrap_or(call.end);
        let message = self.message(call);
        let mut depth = 0_usize;
        for (place, part) in self.0.iter().enumerate().take(call.end).skip(call.at) {
            // A comma at the end comes and goes with the layout.
            let last = *part == Part::Sign(',') && self.closing(place + 1);
            if last || message.contains(&place) {
                continue;
            }
            match part {
                Part::Sign('(' | '[' | '{') => depth += 1,
                Part::Sign(')' | ']' | '}') => depth = depth.saturating_sub(1),
                Part::Word(_) | Part::Value(_) | Part::Sign(_) | Part::End => {}
            }
            check.push(part);
            self.expects(place, &mut check);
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
                check.names.clear();
            }
        }
        check.strength = self.strength(call, own, &message);
        check.always = self.always(call, &message);
        check.claim = self.claim(language, call, &message);
        check
    }

    /// Notes what the part at `place` says of what a check expects.
    fn expects(&self, place: usize, check: &mut Check) {
        let path = self.sign(place + 1, ':');
        let unknown = String::from('`');
        match self.0.get(place) {
            Some(Part::Value(text)) => {
                // Python makes one text of two that stand side by side.
                let mut before = self.0.iter().take(place).rev();
                let before = before.find(|part| **part != Part::End);
                if matches!(before, Some(Part::Value(_))) {
                    check.expected.push(unknown);
                }
                check.expected.push(text.clone());
            }
            // Only the last part of a path: `Done` of `State::Done`. One all in
            // capitals by itself is a constant.
            Some(Part::Word(text)) if text.starts_with(char::is_uppercase) => {
                let owned = self.after(place, '.') || self.after(place, ':');
                if text.len() > 1 && !owned && !text.contains(char::is_lowercase) {
                    check.names.push(text.clone());
                } else if !(path && self.sign(place + 2, ':')) {
                    check.expected.push(text.clone());
                }
            }
            // `expect.any(…)`
            Some(Part::Word(text)) if self.owner(place) == Some("expect") => {
                check.expected.push(text.clone());
            }
            // Not the name of a field or an argument, or of a module.
            Some(Part::Word(text)) if !(path || self.named(place).is_some() || text == "vec") => {
                check.names.push(text.clone());
            }
            Some(Part::Sign('+' | '*' | '/' | '%' | '<')) => check.expected.push(unknown),
            Some(Part::Sign('-')) => {
                let sum = matches!(
                    self.before(place),
                    Some(Part::Word(_) | Part::Value(_) | Part::Sign(')' | ']'))
                );
                let minus = if sum { unknown } else { String::from('-') };
                check.expected.push(minus);
            }
            // A macro's `!` says nothing of what's expected, nor that of `!=`.
            Some(Part::Sign('!'))
                if !(self.sign(place + 1, '=')
                    || matches!(self.before(place), Some(Part::Word(_)))) =>
            {
                check.expected.push(String::from('!'));
            }
            Some(Part::Word(_) | Part::Sign(_) | Part::End) | None => {}
        }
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
            // `Some(n) if n == 3` takes one value too.
            let given = (start..end).find(|at| self.word(*at) == Some("if"));
            let either = |at| self.sign(at, '|');
            let one = given.is_none_or(|given| {
                (given..end).any(|at| self.equals(at)) && !(given..end).any(either)
            });
            one && !(start..given.unwrap_or(end))
                .any(|at| self.word(at) == Some("_") || self.sign(at, '.') || either(at))
        })
    }

    /// The first comma right inside the bracket that opens at `open`, and
    /// closes just before `end`.
    fn comma(&self, open: usize, end: usize) -> Option<usize> {
        self.top(&(open + 1..end)).find(|at| self.sign(*at, ','))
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
    fn always(&self, call: &Call, message: &Range<usize>) -> bool {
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
        let holds = |at| {
            matches!(
                self.0.get(at),
                Some(Part::Value(value)) if matches!(&**value, "true" | "True")
            )
        };
        // Python's own statement has no bracket before what it asks for.
        let first = call.open + 1;
        let last = message.start.saturating_sub(1);
        (holds(first) && or(first + 1)) || (holds(last) && last.checked_sub(1).is_some_and(or))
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
                either |= self.operator(at) == Some("or");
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
                    "is" if depth == own && !self.after(at, '.') => {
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
    name.ends_with("CalledWith")
        || name == "assert_has_calls"
        || (name.starts_with("assert_") && name.ends_with("_with"))
}

/// Whether a check of this name compares with one exact value. What a
/// snapshot holds is one too.
fn is_exact(name: &str) -> bool {
    (name.contains("assert") && (name.ends_with("_eq") || name.ends_with("_snapshot")))
        || matches!(
            name,
            "toBe"
                | "toEqual"
                | "toStrictEqual"
                | "toHaveLength"
                | "toHaveBeenCalledWith"
                | "toHaveBeenCalledTimes"
                | "toHaveBeenCalledOnce"
                | "toHaveBeenLastCalledWith"
                | "toHaveBeenNthCalledWith"
                | "toMatchSnapshot"
                | "toMatchInlineSnapshot"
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
                | "assert_has_calls"
        )
}

/// Splits code into its parts, without its comments.
fn split(language: Language, code: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    // The signs in this line so far. A mark that has no second one on it is
    // one of them, and the next marks like it have none either.
    let mut lone = BTreeSet::new();
    let mut past = 0;
    for (at, first) in code.char_indices() {
        // It's in the part before it.
        if at < past {
            continue;
        }
        let rest = code.get(at..).unwrap_or_default();
        let mut length = first.len_utf8();
        let known = lone.contains(&first);
        if let Some(comment) = comment(language, rest) {
            length = comment;
        } else if let Some(end) = (!known).then(|| quoted(language, rest)).flatten() {
            length = end;
            let value = rest.get(..end).unwrap_or(rest);
            parts.push(Part::Value(says(language, value)));
        } else if let Some(end) = pattern(language, &parts, rest) {
            length = end;
            parts.push(Part::Value(rest.get(..end).unwrap_or(rest).to_owned()));
        } else if first.is_ascii_digit() {
            length = number(rest);
            let value = rest.get(..length).unwrap_or(rest);
            parts.push(Part::Value(amounts_to(value)));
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
            // The mark of Rust's `'a` says nothing of a `'b'` after it.
            if language != Language::Rust {
                lone.insert(first);
            }
        }
        if rest.get(..length).is_some_and(|read| read.contains('\n')) {
            lone.clear();
        }
        past = at + length;
    }
    parts
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// What a quoted text says, with one kind of mark around it, so it's the same
/// however it's written: `"a\\b"` and `r"a\b"`. One that isn't known, as with a
/// value put in, starts with a back quote. A character of Rust's is another
/// kind of value.
fn says(language: Language, quoted: &str) -> String {
    let first = quoted.find(['"', '\'', '`']).unwrap_or_default();
    let (kind, text) = quoted.split_at_checked(first).unwrap_or_default();
    let triple =
        language == Language::Python && (text.starts_with("\"\"\"") || text.starts_with("'''"));
    let marks = if triple { 3 } else { 1 };
    let (mark, inside) = text.split_at_checked(marks).unwrap_or_default();
    let mark = format!("{mark}{}", "#".repeat(kind.matches('#').count()));
    let inside = inside.strip_suffix(&mark).unwrap_or(inside);
    let filled = (kind.contains(['f', 'F']) && inside.contains('{'))
        || (mark == "`" && inside.contains("${"));
    let said = if kind.contains(['r', 'R']) {
        Some(inside.to_owned())
    } else {
        unescaped(inside)
    };
    let mark = if language == Language::Rust && mark == "'" {
        '\''
    } else {
        '"'
    };
    said.filter(|_| !filled).map_or_else(
        || format!("`{inside}"),
        |said| format!("{mark}{said}{mark}"),
    )
}

/// A text with what each `\` in it stands for, where that's known.
fn unescaped(text: &str) -> Option<String> {
    let mut said = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('\\') {
        said.push_str(before);
        let mark = after.chars().next()?;
        rest = after.get(mark.len_utf8()..)?;
        said.push(match mark {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '\\' | '\'' | '"' | '`' => mark,
            'x' | 'u' => {
                let long = if mark == 'x' { 2 } else { 4 };
                let (digits, after) = match rest.strip_prefix('{') {
                    Some(inside) => inside.split_once('}')?,
                    None => rest.split_at_checked(long)?,
                };
                rest = after;
                char::from_u32(u32::from_str_radix(digits, 16).ok()?)?
            }
            _ => return None,
        });
    }
    said.push_str(rest);
    Some(said)
}

/// What a number comes to, so it's the same however it's written: `1024` for
/// `0x400`, `1_024` and `1024u64`.
fn amounts_to(number: &str) -> String {
    let number = number.replace('_', "").to_lowercase();
    let based = [("0x", 16), ("0o", 8), ("0b", 2)]
        .into_iter()
        .find_map(|(start, base)| Some((number.strip_prefix(start)?, base)));
    let (digits, base) = based.unwrap_or((&number, 10));
    // Without its kind: `u8`, `f32`, or a script's `n`.
    let kind: &[char] = if base == 16 {
        &['u', 'i', 'n']
    } else {
        &['u', 'i', 'n', 'f']
    };
    let digits = digits.split(kind).next().unwrap_or_default();
    if let Ok(whole) = u128::from_str_radix(digits, base) {
        return whole.to_string();
    }
    match digits.parse::<f64>() {
        Ok(value) if base == 10 => value.to_string(),
        _ => number,
    }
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
    // One this long is nobody's.
    for (at, c) in code.char_indices().skip(1).take(1000) {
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
        let digit = after.starts_with(|c: char| c.is_ascii_digit());
        let fraction = c == '.' && !point && digit;
        point |= fraction;
        // `1e-9`
        let before = code.get(..at).unwrap_or_default();
        let power = matches!(c, '-' | '+')
            && digit
            && before.ends_with(['e', 'E'])
            && !before.starts_with("0x");
        if !(is_word(c) || fraction || power) {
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
                // The longest is `'\u{10ffff}'`.
                let most = code.char_indices().nth(12).map_or(code.len(), |(at, _)| at);
                return ends_at(code.get(..most)?, '\'', false);
            }
            let (end, close) = inside.next()?;
            return (close == '\'').then_some(end + 1);
        }
    }
    if language == Language::Python {
        // The letters before it say how it's read: `rb'a'`.
        let text = code.trim_start_matches(['r', 'R', 'b', 'B', 'f', 'F', 'u', 'U']);
        let kind = code.len() - text.len();
        for triple in ["\"\"\"", "'''"] {
            if let Some(inside) = text.strip_prefix(triple) {
                return Some(inside.find(triple).map_or(code.len(), |end| kind + end + 6));
            }
        }
        let mark = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        return Some(kind + ends_at(text, mark, false)?);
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
            return String::from("nothing");
        };
        if note == OTHER {
            return String::from("value");
        }
        if note == OPPOSITE {
            return String::from("opposite");
        }
        let list = note.strip_prefix("This edit checks less than before: ");
        let list = list.and_then(|list| list.strip_suffix(&format!(". {LESS}")));
        list.unwrap_or(&note).to_owned()
    }

    /// What's said of each edit in `pairs.txt`, in the test file of its
    /// language (#935).
    #[test]
    fn each_edit_is_told_as_it_should_be() {
        let (mut says, mut count, mut wrong) = ("", 0, Vec::new());
        for line in include_str!("weaker_tests/pairs.txt").lines() {
            if let Some(line) = line.strip_prefix("= ") {
                says = line;
            }
            let Some((edit, new)) = line.split_once(" -->") else {
                continue;
            };
            let (language, old) = edit.split_once(' ').unwrap();
            let (old, new) = (old.replace('¶', "\n"), new.replace('¶', "\n"));
            let new = new.strip_prefix(' ').unwrap_or(&new);
            let said = said(&format!("/workspace/tests/a.{language}"), &old, new);
            if said != says {
                wrong.push(format!("{line}\n   said: {said}, and not: {says}"));
            }
            count += 1;
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(count > 600, "{count} were read");
    }

    /// TypeScript's type arguments check nothing when the test runs, and hide
    /// nothing either.
    #[test]
    fn type_arguments_are_left_out() {
        for (code, shows) in [
            ("a.b<C>(d)", "a . b ( d )"),
            ("a<B<C>, D[]>(d)", "a ( d )"),
            ("a<(b: C) => D>(d)", "a ( d )"),
            ("a<{ b: 'c' | 'd' }>(d)", "a ( d )"),
            ("a < b && c > (d)", "a < b & & c > ( d )"),
            ("a < b || c > (d)", "a < b | | c > ( d )"),
            ("a < b + 1 > (d)", "a < b + <1> > ( d )"),
            ("a < b > c", "a < b > c"),
            ("(<b>(c)", "( < b > ( c )"),
            ("a<b", "a < b"),
        ] {
            let mut read = Parts::of(split(Language::Script, code));
            read.types();
            assert_eq!(shown(&read), shows, "{code}");
        }
    }

    /// A file written to be slow to read is read all the same, and soon: what
    /// took a minute here is far under a second.
    #[test]
    fn a_long_and_odd_file_is_read_soon() {
        for unit in [
            "(",
            "\\'",
            "'\\",
            "(/[",
            "a::<",
            "a<",
            "for a in [",
            "#[cfg_attr(",
            "#[a]",
            "@a\n",
            "().assert_a",
            "it.each([",
            "describe('a',()=>{",
            "def test_a():\n",
        ] {
            let code = unit.repeat(65_536 / unit.len());
            for path in ["test/a.rs", "test/a.py", "test/a.js"] {
                let began = std::time::Instant::now();
                let _ = note(path, &code, "", 1);
                let took = began.elapsed();
                assert!(took.as_secs() < 8, "{path}: {unit}: {took:?}");
            }
        }
        // A name that goes on for this long is nobody's.
        for (names, says) in [(50, "opposite"), (200, "nothing")] {
            let mock = "a.".repeat(names);
            let (was, is) = ("assert_called()", "assert_not_called()");
            let said = said("test_a.py", &format!("{mock}{was}"), &format!("{mock}{is}"));
            assert_eq!(said, says, "{names}");
        }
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
            assert_eq!(shown(&Parts::of(split(language, code))), *parts, "{code}");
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
                ("0x1f_ff.a", "<8191> . a"),
                ("1e-9 0x1e-3", "<0.000000001> <30> - <3>"),
                ("\"\\x41\\u{e9}\\t\\r\\n\\\\\"", "<\"A\u{e9}\t\r\n\\\">"),
                ("'x'y", "<'x'> y"),
                ("'é'y", "<'é'> y"),
                ("'\\''y", "<'''> y"),
                ("'\\\\'y", "<'\\'> y"),
                ("&'a b", "& ' a b"),
                ("\"a\nb\" c", "<\"a\nb\"> c"),
                ("\"a\\\"b\" c", "<\"a\"b\"> c"),
                ("r#\"a\"b\"# c", "<\"a\"b\"> c"),
                ("\"a\nb", "<\"a\nb\">"),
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
            let mut read = Parts::of(split(Language::Rust, code));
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
            let mut read = Parts::of(split(Language::Python, code));
            read.bare_asserts();
            assert_eq!(shown(&read), bare, "{code}");
        }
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
            assert_eq!(said("a.test.tsx", &old, &new), "nothing", "{new}");
            // And the one after is still read.
            let gone = new.replace(after, "");
            assert_eq!(said("a.test.tsx", &new, &gone), "1 check fewer", "{new}");
        }
        let lone = "a(<p>Don't</p>);\nexpect(b).toBe('c');";
        let other = lone.replace("'c'", "'d'");
        assert_eq!(said("a.test.tsx", lone, &other), "value");
    }

    #[test]
    fn only_tests_are_read_for_checks() {
        let (old, new) = ("assert a is not None\n", "");
        for path in ["tests/a.py", "test_a.py", "a/a_test.py", "a/b.spec.py"] {
            assert_eq!(said(path, old, new), "1 check fewer", "{path}");
        }
        for path in ["src/a.py", "src/contest.py", "a.md", "assert", "tests/a.go"] {
            assert_eq!(said(path, old, new), "nothing", "{path}");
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
        assert!(made.has("a.py") && made.has("./a.py") && !made.has("/a.py"));
        assert!(!made.has("/workspace/b/a.py"));
        // One it found there is another matter.
        assert!(!made.saw("a.py"));
        made.see("/workspace/b.py");
        assert!(made.saw("./b.py") && !made.saw("b/b.py") && !made.has("b.py"));
    }
}
