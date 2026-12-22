//! A test command that ran no test, told from what it printed (#1302).
//!
//! A name, filter or path that matches nothing often ends like a pass:
//! `cargo test` with a wrong name exits 0 and says `ok`, and `node --test`
//! with a wrong name even counts each file as a test that passed. A model
//! that reads the exit code, or skims for `ok`, takes that as proof its
//! change works. So code reads the runner's own closing words, and the
//! result carries a note saying that no test ran.
//!
//! It knows the words of libtest, nextest, unittest, pytest, go test,
//! Jest, Vitest and Node's runner. Taking a real pass for none would be
//! worse than saying nothing, so it speaks only of a summary it can see
//! whole: never when any test ran or failed to load, when a program was cut
//! short, or when part of the output or of a summary is missing.

use std::collections::BTreeMap;

use hatchling_core::RoomText;

/// What the model is told when no test ran.
pub const NONE_RAN: &str = "The test summary printed here counts no test that ran. If that is all of it, this is not a pass and shows nothing about the code: a name, filter or path matched no test, or the ones it matched are skipped. Find out which, and run it again so that tests run. If you cut the output short, look at all of it.";

/// What the model is told when Node's runner passed files and named no
/// test in them. A file of plain checks looks the same, so it says "if".
pub const FILES_ONLY: &str = "Node counted whole files as passed and named no test inside them. If these files have named tests, none of them ran, so this is not a pass: Node does this when a name filter matches no test. Check the name, and run it again. If they are plain scripts with no named tests, they did run.";

/// Endings of the files Node's runner names when it counts a whole file.
const SCRIPTS: [&str; 6] = [".js", ".cjs", ".mjs", ".ts", ".cts", ".mts"];

/// The lines of Node's closing summary that are read. It prints them all,
/// so a summary with one missing was cut or is another program's.
const NODE: [&str; 6] = ["tests", "suites", "pass", "fail", "cancelled", "todo"];

/// What the runners' own lines add up to.
#[derive(Default)]
struct Count {
    /// Whether any line was a runner's summary.
    seen: bool,
    /// Tests that ran, whatever came of them, but for Node's.
    ran: u64,
    /// Tests unittest skipped, and parts of tests. Only [`passed`] asks.
    skipped: u64,
    /// Whether a summary counts one that failed. Only [`passed`] asks.
    bad: bool,
    /// Tests libtest said it was starting.
    started: u64,
    /// Tests libtest's results account for.
    ended: u64,
    /// The lines of Node's summaries: how many of each, and their sum.
    node: BTreeMap<&'static str, (u64, u64)>,
    /// Whole files Node's runner named as passed.
    node_files: u64,
    /// Whether anything else was named as passed, as Node names a test.
    node_named: bool,
}

/// The note a result carries when its output says that no test ran.
#[must_use]
pub fn note(stdout: &RoomText, stderr: &RoomText) -> Option<&'static str> {
    let mut count = Count::default();
    for text in [stdout, stderr] {
        if text.left_out > 0 || !text.tail.is_empty() {
            return None;
        }
        for line in text.head.lines() {
            count.line(line);
        }
    }
    count.judged()
}

/// Whether the tests that ran passed, by the runners' own closing words and
/// the code the program ended with.
///
/// `None` when no test is seen to have run, or the two don't agree: a code
/// alone may be a time limit's.
///
/// A line such as `npm test | tail` ends with `tail`'s code, so a summary
/// that names a failure says so whatever the code. One whose middle was left
/// out could have named one there: only a failure is sure then.
#[must_use]
pub fn passed(exit: Option<u8>, said: [&RoomText; 2]) -> Option<bool> {
    let mut count = Count::default();
    for text in said {
        for line in text.head.lines().chain(text.tail.lines()) {
            count.line(line);
            count.bad |= failed(line.trim());
            let skipped = line.strip_prefix("OK (skipped=").and_then(leading);
            count.skipped = count.skipped.saturating_add(skipped.unwrap_or_default());
        }
    }
    let node = |name| count.node.get(name).is_some_and(|(_, sum)| *sum > 0);
    if count.bad || node("fail") || node("cancelled") {
        return exit.map(|_| false);
    }
    let whole = said.iter().all(|text| text.left_out == 0);
    let ran = count.ran > count.skipped || node("pass");
    (exit == Some(0) && whole && ran).then_some(true)
}

/// Whether `line` is a runner's summary that counts a test that failed.
fn failed(line: &str) -> bool {
    if line == "FAIL"
        || line.starts_with("FAILED (")
        || line.starts_with("FAIL\t")
        || (line.starts_with("Errors ") && line.ends_with(['r', 's']))
    {
        return true;
    }
    let summary = libtest(line).is_some()
        || nextest(line).is_some()
        || pytest(line).is_some()
        || jest(line).is_some()
        || vitest(line).is_some();
    let words = || {
        line.split([' ', ',', ';', '|'])
            .filter(|word| !word.is_empty())
    };
    summary
        && words().zip(words().skip(1)).any(|(count, word)| {
            count.parse::<u64>().is_ok_and(|count| count > 0)
                && ["fail", "error", "timed", "exec"]
                    .iter()
                    .any(|bad| word.starts_with(bad))
        })
}

impl Count {
    fn line(&mut self, line: &str) {
        if passed_file(line) {
            self.node_files = self.node_files.saturating_add(1);
        }
        self.node_named |= passed_named(line);
        let line = line.trim();
        if let Some((name, count)) = node(line) {
            let (lines, sum) = self.node.entry(name).or_default();
            *lines = lines.saturating_add(1);
            *sum = sum.saturating_add(count);
        }
        if let Some(started) = libtest_started(line) {
            self.started = self.started.saturating_add(started);
        }
        if let Some((ran, ignored)) = libtest(line) {
            self.seen = true;
            self.ran = self.ran.saturating_add(ran);
            self.ended = self.ended.saturating_add(ran).saturating_add(ignored);
        }
        let ran = nextest(line)
            .or_else(|| unittest(line))
            .or_else(|| pytest(line))
            .or_else(|| go(line))
            .or_else(|| jest(line))
            .or_else(|| vitest(line));
        if let Some(ran) = ran {
            self.seen = true;
            self.ran = self.ran.saturating_add(ran);
        }
    }

    fn judged(&self) -> Option<&'static str> {
        let node = |name| self.node.get(name).copied().unwrap_or_default();
        let (summaries, _) = node("tests");
        if NODE.iter().any(|name| node(name).0 != summaries)
            || self.ran > 0
            || self.started > self.ended
            || ["fail", "cancelled", "todo"]
                .iter()
                .any(|name| node(name).1 > 0)
        {
            return None;
        }
        let (_, passed) = node("pass");
        if passed == 0 {
            return (self.seen || summaries > 0).then_some(NONE_RAN);
        }
        let files_only = self.node_files >= passed && node("suites").1 == 0 && !self.node_named;
        files_only.then_some(FILES_ONLY)
    }
}

/// The number `text` starts with.
fn leading(text: &str) -> Option<u64> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text.get(..end)?.parse().ok()
}

/// The sum of the counts in a list such as "1 passed, 2 skipped" whose
/// word is one of `words`. `None` when an item isn't a count and a word.
fn counted(list: &str, between: char, words: &[&str]) -> Option<u64> {
    list.split(between).try_fold(0_u64, |sum, item| {
        let (number, word) = item.trim().split_once(' ')?;
        let number: u64 = number.parse().ok()?;
        Some(if words.contains(&word) {
            sum.saturating_add(number)
        } else {
            sum
        })
    })
}

/// `running 2 tests`
fn libtest_started(line: &str) -> Option<u64> {
    let (count, rest) = line.strip_prefix("running ")?.split_once(' ')?;
    matches!(rest, "test" | "tests")
        .then(|| count.parse().ok())
        .flatten()
}

/// `test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; …`: how
/// many ran, and how many were ignored.
fn libtest(line: &str) -> Option<(u64, u64)> {
    let (_, counts) = line.strip_prefix("test result: ")?.split_once(". ")?;
    let (counts, _) = counts.split_once("; finished in ").unwrap_or((counts, ""));
    Some((
        counted(counts, ';', &["passed", "failed", "measured"])?,
        counted(counts, ';', &["ignored"])?,
    ))
}

/// `Summary [   0.000s] 0 tests run: 0 passed, 2 skipped`
fn nextest(line: &str) -> Option<u64> {
    let (_, counts) = line.strip_prefix("Summary [")?.split_once("] ")?;
    leading(counts)
}

/// `Ran 0 tests in 0.000s`. One it skipped counts as run: unittest counts
/// skipped parts of a test beside skipped tests, so they can't be taken
/// off. `FAILED (errors=1)` after none is tests that couldn't be set up.
fn unittest(line: &str) -> Option<u64> {
    if line.starts_with("FAILED (") {
        return Some(1);
    }
    let (count, rest) = line.strip_prefix("Ran ")?.split_once(' ')?;
    if rest.starts_with("test in ") || rest.starts_with("tests in ") {
        count.parse().ok()
    } else {
        None
    }
}

/// `=== no tests ran in 0.00s ===`, or `2 deselected in 0.00s`
fn pytest(line: &str) -> Option<u64> {
    let (counts, took) = line
        .trim_matches(|c| c == '=' || c == ' ')
        .rsplit_once(" in ")?;
    if !pytest_took(took) {
        return None;
    }
    if counts == "no tests ran" {
        return Some(0);
    }
    // "1 warning" alone is what it says of none that came with a warning.
    let ended = [
        "passed",
        "failed",
        "error",
        "errors",
        "xfailed",
        "xpassed",
        "skipped",
        "deselected",
        "warning",
        "warnings",
    ];
    if !counts
        .split(", ")
        .any(|item| ended.iter().any(|word| item.ends_with(word)))
    {
        return None;
    }
    counted(
        counts,
        ',',
        &["passed", "failed", "error", "errors", "xfailed", "xpassed"],
    )
}

/// `0.00s`, or `65.10s (0:01:05)`: how pytest gives the time it took, which
/// tells its words from those of "0 errors in 3 files".
fn pytest_took(took: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    took.split_once('s').is_some_and(|(seconds, rest)| {
        (rest.is_empty() || rest.starts_with(" ("))
            && seconds
                .split_once('.')
                .is_some_and(|(whole, part)| digits(whole) && digits(part))
    })
}

/// `ok pkg 0.002s [no tests to run]`, with tabs between: a line a package.
fn go(line: &str) -> Option<u64> {
    if line == "testing: warning: no tests to run"
        || (line.starts_with("?   \t") && line.ends_with("[no test files]"))
    {
        return Some(0);
    }
    if line.starts_with("ok  \t") {
        return Some(u64::from(!line.ends_with("[no tests to run]")));
    }
    line.starts_with("FAIL\t").then_some(1)
}

/// `Tests:       2 skipped, 2 total`, or that it found none. A file that
/// failed to load has tests that aren't counted.
fn jest(line: &str) -> Option<u64> {
    if line.starts_with("No tests found, exiting with code ")
        || line.starts_with("No tests found related to files changed")
    {
        return Some(0);
    }
    if let Some(files) = line.strip_prefix("Test Suites:") {
        return counted(files, ',', &["failed"]).filter(|failed| *failed > 0);
    }
    let counts = line.strip_prefix("Tests:")?;
    counted(counts, ',', &["passed", "failed"])
}

/// `Tests  2 skipped (2)`, or that it found none, as [`jest`].
fn vitest(line: &str) -> Option<u64> {
    if line.starts_with("No test files found, exiting with code ") {
        return Some(0);
    }
    if let Some(files) = line.strip_prefix("Test Files ") {
        let (files, _) = files.rsplit_once(" (")?;
        return counted(files, '|', &["failed"]).filter(|failed| *failed > 0);
    }
    let counts = line.strip_prefix("Tests ")?.trim();
    if counts == "no tests" {
        return Some(0);
    }
    let (counts, _) = counts.rsplit_once(" (")?;
    counted(counts, '|', &["passed", "failed", "expected fail"])
}

/// `ℹ pass 1`, or `# pass 1`: which line of Node's summary, and its count.
fn node(line: &str) -> Option<(&'static str, u64)> {
    let (name, count) = line
        .strip_prefix("ℹ ")
        .or_else(|| line.strip_prefix("# "))?
        .split_once(' ')?;
    let name = NODE.into_iter().find(|known| *known == name)?;
    Some((name, count.parse().ok()?))
}

/// `✔ a.test.js (27.04ms)`, or `ok 1 - a.test.js`: a whole file that Node's
/// runner counts as one test. A test has a name of its own, which may hold
/// a file's name among other words.
fn passed_file(line: &str) -> bool {
    let spec = line
        .strip_prefix("✔ ")
        .and_then(|rest| rest.rsplit_once(" ("))
        .map(|(name, _)| name);
    let tap = line
        .strip_prefix("ok ")
        .and_then(|rest| rest.split_once(" - "))
        .map(|(_, name)| name);
    spec.or(tap)
        .is_some_and(|name| !name.contains(' ') && SCRIPTS.iter().any(|end| name.ends_with(end)))
}

/// Anything else named as passed: a test of its own name, or one inside a
/// suite or another test, which Node's runner indents.
fn passed_named(line: &str) -> bool {
    let inner = line.trim_start();
    (inner.starts_with("✔ ") || inner.starts_with("ok ")) && !passed_file(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run of no tests, to put beside what's tried: what is read as a
    /// test that ran silences it, and what isn't a runner's doesn't.
    const NONE: &str = "Ran 0 tests in 0.000s\n\nOK\n";

    fn whole(text: &str) -> RoomText {
        RoomText {
            head: text.to_owned(),
            tail: String::new(),
            left_out: 0,
            total: 0,
            file: String::from("/session/jobs/j-1.stdout"),
            file_cut: false,
        }
    }

    fn told(stdout: &str) -> Option<&'static str> {
        let said = note(&whole(stdout), &whole(""));
        assert_eq!(
            note(&whole(""), &whole(stdout)),
            said,
            "either stream is read: {stdout}"
        );
        said
    }

    /// Node 24's closing summary, as its spec reporter prints it.
    fn summary(suites: u8, passed: u8, failed: u8, cancelled: u8, todo: u8) -> String {
        format!(
            "ℹ tests 9\nℹ suites {suites}\nℹ pass {passed}\nℹ fail {failed}\nℹ cancelled {cancelled}\nℹ skipped 0\nℹ todo {todo}\nℹ duration_ms 31.3\n"
        )
    }

    /// What each runner prints when nothing it was given ran: libtest,
    /// nextest 0.9.152, unittest, pytest 9.1.1 and Node 24 from their own
    /// runs; Go, Jest and Vitest from their source.
    #[test]
    fn a_run_of_no_tests_is_said_in_every_runners_words() {
        for printed in [
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n",
            "running 1 test\ntest beta ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 1 filtered out; finished in 0.00s\n",
            "    Starting 0 tests across 1 binary (2 tests skipped)\n     Summary [   0.000s] 0 tests run: 0 passed, 2 skipped\n",
            NONE,
            "\n----------------------------------------------------------------------\nRan 0 tests in 0.000s\n\nNO TESTS RAN\n",
            "collected 0 items\n\n============================ no tests ran in 0.00s ============================\n",
            "no tests ran in 0.00s\n",
            "collected 2 items / 2 deselected / 0 selected\n\n============================ 2 deselected in 0.00s ============================\n",
            "====================== 1 skipped, 1 deselected in 0.00s =======================\n",
            "1 warning in 0.00s\n",
            "2 warnings in 65.10s (0:01:05)\n",
            "testing: warning: no tests to run\nPASS\nok  \texample.com/a\t0.002s [no tests to run]\n",
            "testing: warning: no tests to run\nPASS\n",
            "ok  \texample.com/a\t0.002s [no tests to run]\n",
            "?   \texample.com/a\t[no test files]\n",
            "No tests found, exiting with code 0\nIn /workspace\n",
            "No tests found related to files changed since last commit.\n",
            "Test Suites: 1 skipped, 0 of 1 total\nTests:       2 skipped, 2 total\nSnapshots:   0 total\n",
            "Tests:       0 total\n",
            "No test files found, exiting with code 0\n",
            " Test Files  1 skipped (1)\n      Tests  2 skipped (2)\n",
            "      Tests  no tests\n",
            &summary(0, 0, 0, 0, 0),
            "TAP version 13\n1..0\n# tests 0\n# suites 0\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n",
        ] {
            assert_eq!(told(printed), Some(NONE_RAN), "{printed}");
        }
    }

    /// The same runners when a test ran, whatever came of it, or when tests
    /// failed to load. Each is tried beside a run of none, which alone
    /// would be told, so a line that isn't read shows.
    #[test]
    fn a_run_of_tests_is_left_alone() {
        assert_eq!(told(NONE), Some(NONE_RAN));
        for printed in [
            "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 1 measured; 0 filtered out; finished in 0.00s\n",
            "     Summary [   0.002s] 1 test run: 1 passed, 1 skipped\n",
            "     Summary [   0.002s] 2/5 tests run: 1 passed, 1 failed, 0 skipped\n",
            "Ran 2 tests in 0.000s\n\nOK (skipped=1)\n",
            "Ran 1 test in 0.000s\n\nOK (skipped=2)\n",
            "Ran 0 tests in 0.000s\n\nFAILED (errors=1)\n",
            "======================== 1 passed, 1 skipped in 0.00s =========================\n",
            "1 failed in 0.02s\n",
            "1 error in 0.02s\n",
            "2 errors in 0.02s\n",
            "1 xfailed in 0.02s\n",
            "1 xpassed in 0.02s\n",
            "1 passed, 2 warnings in 65.10s (0:01:05)\n",
            "ok  \texample.com/a\t0.002s\n",
            "FAIL\texample.com/a\t0.002s\n",
            "Tests:       1 skipped, 1 passed, 2 total\n",
            "Tests:       1 failed, 1 total\n",
            "Test Suites: 1 failed, 1 total\nTests:       0 total\n",
            "      Tests  1 passed | 1 skipped (2)\n",
            "      Tests  1 failed (1)\n",
            "      Tests  1 expected fail (1)\n",
            " Test Files  1 failed (1)\n      Tests  no tests\n",
            &format!("✔ alpha (0.369005ms)\n{}", summary(0, 1, 0, 0, 0)),
            &summary(0, 0, 1, 0, 0),
            &summary(0, 0, 0, 1, 0),
            &summary(0, 0, 0, 0, 1),
        ] {
            assert_eq!(told(&format!("{NONE}{printed}")), None, "{printed}");
            assert_eq!(told(&format!("{printed}{NONE}")), None, "{printed}");
        }
    }

    /// A summary that isn't all there: a program cut short, or an output
    /// shortened with `tail` or `grep`.
    #[test]
    fn a_summary_with_a_part_missing_is_not_judged() {
        let all = summary(0, 0, 0, 0, 0);
        assert_eq!(told(&all), Some(NONE_RAN));
        let missing = NODE.map(|name| {
            all.lines()
                .filter(|line| !line.contains(name))
                .collect::<Vec<_>>()
                .join("\n")
        });
        for part in &missing {
            assert_eq!(told(part), None, "{part}");
        }
        let empty = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        for started in ["running 1 test\n", "running 2 tests\ntest a ... ok\n"] {
            assert_eq!(told(&format!("{empty}{started}")), None, "{started}");
        }
    }

    /// Several runs in one command are taken together: one empty binary or
    /// package among others is ordinary, and nothing is said of it.
    #[test]
    fn one_test_anywhere_is_enough() {
        let python = whole(NONE);
        let by_node = |passed| whole(&summary(0, passed, 0, 0, 0));
        assert_eq!(note(&by_node(0), &python), Some(NONE_RAN));
        assert_eq!(note(&by_node(1), &python), None);
        let twice = |passed| format!("{}{}", summary(0, 0, 0, 0, 0), summary(0, passed, 0, 0, 0));
        assert_eq!(told(&twice(0)), Some(NONE_RAN));
        assert_eq!(told(&twice(1)), None);
        let ran = whole("Ran 1 test in 0.000s\n\nOK\n");
        assert_eq!(note(&by_node(0), &ran), None);
    }

    /// Node's runner, given a name that matches nothing, passes the files.
    #[test]
    fn files_node_passed_with_no_test_named_are_said() {
        let files = "✔ a.test.js (27.244202ms)\n✔ tests/b.test.mjs (25.68936ms)\n";
        let spec = format!("{files}{}", summary(0, 2, 0, 0, 0));
        assert_eq!(told(&spec), Some(FILES_ONLY));
        let tap = "TAP version 13\n1..0\n# Subtest: b.test.ts\nok 1 - b.test.ts\n1..1\n# tests 1\n# suites 0\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n";
        assert_eq!(told(tap), Some(FILES_ONLY));
        for (why, printed) in [
            (
                "a test of its own name beside a file",
                format!(
                    "✔ a.test.js (2.1ms)\n✔ beta (0.4ms)\n{}",
                    summary(0, 2, 0, 0, 0)
                ),
            ),
            (
                "a test beside a file that a build step named",
                format!(
                    "✔ dist/app.js (3ms)\n✔ alpha (0.4ms)\n{}",
                    summary(0, 1, 0, 0, 0)
                ),
            ),
            (
                "a list of what passed with a line cut away",
                format!("✔ a.test.js (2.1ms)\n{}", summary(0, 2, 0, 0, 0)),
            ),
            (
                "a suite named after a file",
                format!("▶ math.js\n✔ math.js (0.8ms)\n{}", summary(1, 1, 0, 0, 0)),
            ),
            (
                "a test inside one named after a file",
                format!(
                    "✔ math.js (0.8ms)\n✔ b.js (1ms)\n  ✔ adds (0.3ms)\n{}",
                    summary(0, 2, 0, 0, 0)
                ),
            ),
            (
                "the same in TAP",
                format!(
                    "    ok 1 - adds\nok 1 - math.js\nok 2 - b.js\n{}",
                    summary(0, 2, 0, 0, 0)
                ),
            ),
            (
                "a test whose name ends in a file's",
                format!("✔ loads config.js (0.4ms)\n{}", summary(0, 1, 0, 0, 0)),
            ),
            (
                "a file that failed",
                format!("{files}{}", summary(0, 2, 1, 0, 0)),
            ),
            (
                "another runner's test",
                format!("{spec}Ran 1 test in 0.000s\n\nOK\n"),
            ),
        ] {
            assert_eq!(told(&printed), None, "{why}: {printed}");
        }
    }

    /// With part of the output left out, a test may have run there.
    #[test]
    fn cut_output_is_not_judged() {
        let mut cut = whole(NONE);
        cut.left_out = 1;
        assert_eq!(note(&cut, &whole("")), None);
        assert_eq!(note(&whole(NONE), &cut), None);
        let mut split = whole(NONE);
        split.tail = String::from("more");
        assert_eq!(note(&split, &whole("")), None);
    }

    /// Output that is no test runner's closing words: nothing is said of
    /// it, and beside a run of no tests it changes nothing.
    #[test]
    fn other_output_is_left_alone() {
        for printed in [
            "",
            "hello\n",
            "Ran 3 jobs in 3s\n",
            "Ran out of tests in here\n",
            "3 files in 2 folders\n",
            "3 passed the gate in 2 hours\n",
            "nothing skipped in 1 file\n",
            "0 errors in 3 files\n",
            "0 errors in 3.x files\n",
            "0 errors in .5s\n",
            "0 errors in 1.s\n",
            "0 errors in 1.5seconds\n",
            "2 skipped in 5 folders\n",
            "0 failed in 12 checks\n",
            "Test Suites: 1 passed, 1 total\n",
            " Test Files  1 passed (1)\n",
            "test result: good\n",
            "running 3 jobs\n",
            "Tests are in tests/\n",
            "Tests: see tests/\n",
            "Summary [draft] none\n",
            "# pass the salt\n",
            "ok then\n",
            "✔ built app.js (3ms)\n",
            "OK (skipped=1)\n",
            "?   \texample.com/a\n",
            "these have [no test files]\n",
            "FAILURE\n",
            "FAILED\n",
        ] {
            assert_eq!(told(printed), None, "{printed}");
            assert_eq!(
                told(&format!("{printed}{NONE}")),
                Some(NONE_RAN),
                "{printed}"
            );
        }
    }

    /// How the tests came out, by each runner's own summary, whatever code a
    /// shell's line ended with.
    #[test]
    fn a_summary_says_whether_its_tests_passed() {
        let node = |pass: u8, fail: u8, cancelled: u8| {
            let tests = pass + fail + cancelled;
            format!(
                "ℹ tests {tests}\nℹ suites 0\nℹ pass {pass}\nℹ fail {fail}\nℹ cancelled {cancelled}\nℹ todo 0\n"
            )
        };
        let good = [
            "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s",
            "     Summary [   0.010s] 3 tests run: 3 passed, 2 skipped",
            "Ran 3 tests in 0.001s\n\nOK",
            "=== 3 passed, 1 xfailed, 1 warning in 0.10s ===",
            "ok  \tpkg\t0.002s",
            "Tests:       3 passed, 3 total",
            "      Tests  3 passed | 1 expected fail (4)",
        ];
        for line in good.map(String::from).into_iter().chain([node(3, 0, 0)]) {
            let text = whole(&line);
            assert_eq!(passed(Some(0), [&text, &whole("")]), Some(true), "{line}");
            // Another code may be a time limit's, or that of what came after.
            assert_eq!(passed(Some(124), [&whole(""), &text]), None, "{line}");
        }
        let bad = [
            "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s",
            "     Summary [   0.010s] 3 tests run: 2 passed, 1 failed, 0 skipped",
            "     Summary [   0.010s] 3 tests run: 2 passed, 1 timed out, 0 skipped",
            "Ran 3 tests in 0.001s\n\nFAILED (failures=1)",
            "=== 1 failed, 2 passed in 0.10s ===",
            "=== 2 passed, 1 error in 0.10s ===",
            "FAIL\tpkg\t0.002s",
            "ok  \tpkg\t0.002s\nFAIL",
            "      Tests  3 passed (3)\n     Errors  1 error",
            "     Summary [   0.010s] 3 tests run: 2 passed, 1 exec failed, 0 skipped",
            "Tests:       1 failed, 2 passed, 3 total",
            "      Tests  1 failed | 2 passed (3)",
        ];
        for line in bad
            .map(String::from)
            .into_iter()
            .chain([node(2, 1, 0), node(2, 0, 1)])
        {
            assert_eq!(
                passed(Some(0), [&whole(&line), &whole("")]),
                Some(false),
                "{line}"
            );
        }
    }

    /// No test, no code or a summary with a part left out says nothing,
    /// but for a failure that is seen.
    #[test]
    fn what_shows_no_result_is_none() {
        let good = "Ran 3 tests in 0.001s\n\nOK";
        for said in [
            "",
            "Ran 0 tests in 0.000s",
            "3 failed",
            "1 error in 2 files",
            "Ran 3 tests in 0.001s\n\nOK (skipped=3)",
            "ℹ tests 3\nℹ pass 0\nℹ fail 0\nℹ skipped 3",
        ] {
            for exit in [0, 1] {
                assert_eq!(
                    passed(Some(exit), [&whole(said), &whole("")]),
                    None,
                    "{said}"
                );
            }
        }
        let one = "Ran 3 tests in 0.001s\n\nOK (skipped=2)";
        assert_eq!(passed(Some(0), [&whole(one), &whole("")]), Some(true));
        assert_eq!(passed(None, [&whole(good), &whole("")]), None);
        let cut = RoomText {
            tail: good.to_owned(),
            left_out: 9,
            ..whole("a\n")
        };
        assert_eq!(passed(Some(0), [&cut, &whole("")]), None);
        assert_eq!(passed(Some(0), [&whole(""), &cut]), None);
        assert_eq!(passed(Some(1), [&cut, &whole("")]), None);
        let bad = RoomText {
            tail: String::from("Ran 3 tests in 0.001s\n\nFAILED (failures=1)"),
            ..cut
        };
        assert_eq!(passed(Some(1), [&bad, &whole("")]), Some(false));
    }
}
