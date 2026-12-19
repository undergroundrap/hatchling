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
//! Jest, Vitest and Node's runner. It says nothing when any test ran, when
//! it doesn't know the runner, or when part of the output was left out: a
//! test may have run there, and a run of no tests prints little.

use hatchling_core::RoomText;

/// What the model is told when no test ran.
pub const NONE_RAN: &str = "By what it printed, no test ran, so this is not a pass and shows nothing about the code. Usually a name, filter or path matched no test, or the ones it matched are skipped. Find out which, and run it again so that tests run.";

/// What the model is told when Node's runner passed files and named no
/// test in them. A file of plain checks looks the same, so it says "if".
pub const FILES_ONLY: &str = "Node counted whole files as passed and named no test inside them. It does that when a name filter matches no test. If these files have named tests, none of them ran, so this is not a pass: check the name, and run it again.";

/// Endings of the files Node's runner names when it counts a whole file.
const SCRIPTS: [&str; 6] = [".js", ".cjs", ".mjs", ".ts", ".cts", ".mts"];

/// What the runners' own lines add up to.
#[derive(Default)]
struct Count {
    /// Whether any line was a runner's.
    seen: bool,
    /// Tests that ran, whatever came of them.
    ran: u64,
    /// Tests unittest counts as run though it skipped them.
    skipped: u64,
    /// Those of `ran` that Node's runner passed.
    node_passed: u64,
    /// Whole files Node's runner named as passed.
    node_files: u64,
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
    if !count.seen {
        None
    } else if count.ran <= count.skipped {
        Some(NONE_RAN)
    } else if count.ran == count.node_passed && count.node_files >= count.node_passed {
        Some(FILES_ONLY)
    } else {
        None
    }
}

impl Count {
    fn line(&mut self, line: &str) {
        if passed_file(line) {
            self.node_files = self.node_files.saturating_add(1);
        }
        let line = line.trim();
        if let Some(skipped) = unittest_skipped(line) {
            self.skipped = self.skipped.saturating_add(skipped);
        }
        if let Some((passed, ran)) = node(line) {
            self.seen = true;
            self.ran = self.ran.saturating_add(ran);
            if passed {
                self.node_passed = self.node_passed.saturating_add(ran);
            }
        }
        let ran = libtest(line)
            .or_else(|| nextest(line))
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

/// `test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; …`
fn libtest(line: &str) -> Option<u64> {
    let (_, counts) = line.strip_prefix("test result: ")?.split_once(". ")?;
    let (counts, _) = counts.split_once("; finished in ").unwrap_or((counts, ""));
    counted(counts, ';', &["passed", "failed", "measured"])
}

/// `Summary [   0.000s] 0 tests run: 0 passed, 2 skipped`
fn nextest(line: &str) -> Option<u64> {
    let (_, counts) = line.strip_prefix("Summary [")?.split_once("] ")?;
    leading(counts)
}

/// `Ran 0 tests in 0.000s`
fn unittest(line: &str) -> Option<u64> {
    let (count, rest) = line.strip_prefix("Ran ")?.split_once(' ')?;
    if rest.starts_with("test in ") || rest.starts_with("tests in ") {
        count.parse().ok()
    } else {
        None
    }
}

/// `OK (skipped=1)`: tests unittest counted as run.
fn unittest_skipped(line: &str) -> Option<u64> {
    let (_, skipped) = line.strip_prefix("OK (")?.split_once("skipped=")?;
    leading(skipped)
}

/// `=== no tests ran in 0.00s ===`, or `2 deselected in 0.00s`
fn pytest(line: &str) -> Option<u64> {
    let (counts, took) = line
        .trim_matches(|c| c == '=' || c == ' ')
        .rsplit_once(" in ")?;
    leading(took)?;
    if counts == "no tests ran" {
        return Some(0);
    }
    // "3 files in 2 folders" is no runner's: pytest names how tests ended.
    let ended = [
        "passed",
        "failed",
        "error",
        "errors",
        "xfailed",
        "xpassed",
        "skipped",
        "deselected",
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

/// `Tests:       2 skipped, 2 total`, or that it found none.
fn jest(line: &str) -> Option<u64> {
    if line.starts_with("No tests found, exiting with code ") {
        return Some(0);
    }
    let counts = line.strip_prefix("Tests:")?;
    counted(counts, ',', &["passed", "failed"])
}

/// `Tests  2 skipped (2)`, or that it found none.
fn vitest(line: &str) -> Option<u64> {
    if line.starts_with("No test files found, exiting with code ") {
        return Some(0);
    }
    let counts = line.strip_prefix("Tests ")?.trim();
    if counts == "no tests" {
        return Some(0);
    }
    let (counts, _) = counts.rsplit_once(" (")?;
    counted(counts, '|', &["passed", "failed", "expected fail"])
}

/// `ℹ pass 1`, or `# pass 1`: whether they passed, and how many. One line
/// each for those that passed, failed and were cancelled.
fn node(line: &str) -> Option<(bool, u64)> {
    let (how, count) = line
        .strip_prefix("ℹ ")
        .or_else(|| line.strip_prefix("# "))?
        .split_once(' ')?;
    let count = count.parse().ok()?;
    matches!(how, "pass" | "fail" | "cancelled").then_some((how == "pass", count))
}

/// `✔ a.test.js (27.04ms)`, or `ok 1 - a.test.js`: a whole file that Node's
/// runner counts as one test. A test inside a file or suite is indented or
/// has a name of its own.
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
        .is_some_and(|name| SCRIPTS.iter().any(|ending| name.ends_with(ending)))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let note_of = note(&whole(stdout), &whole(""));
        assert_eq!(
            note(&whole(""), &whole(stdout)),
            note_of,
            "either stream is read: {stdout}"
        );
        note_of
    }

    /// What each runner really printed when nothing it was given ran:
    /// libtest, nextest 0.9.152, unittest (3.13), pytest 9.1.1 and Node 24
    /// from their own runs; Go, Jest and Vitest from their source.
    #[test]
    fn a_run_of_no_tests_is_said_in_every_runners_words() {
        for printed in [
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n",
            "running 1 test\ntest beta ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 1 filtered out; finished in 0.00s\n",
            "    Starting 0 tests across 1 binary (2 tests skipped)\n     Summary [   0.000s] 0 tests run: 0 passed, 2 skipped\n",
            "\n----------------------------------------------------------------------\nRan 0 tests in 0.000s\n\nOK\n",
            "\n----------------------------------------------------------------------\nRan 0 tests in 0.000s\n\nNO TESTS RAN\n",
            "s\n----------------------------------------------------------------------\nRan 1 test in 0.000s\n\nOK (skipped=1)\n",
            "collected 0 items\n\n============================ no tests ran in 0.00s ============================\n",
            "no tests ran in 0.00s\n",
            "collected 2 items / 2 deselected / 0 selected\n\n============================ 2 deselected in 0.00s ============================\n",
            "====================== 1 skipped, 1 deselected in 0.00s =======================\n",
            "testing: warning: no tests to run\nPASS\nok  \texample.com/a\t0.002s [no tests to run]\n",
            "testing: warning: no tests to run\nPASS\n",
            "?   \texample.com/a\t[no test files]\n",
            "No tests found, exiting with code 0\nIn /workspace\n",
            "Test Suites: 1 skipped, 0 of 1 total\nTests:       2 skipped, 2 total\nSnapshots:   0 total\n",
            "Tests:       0 total\n",
            "No test files found, exiting with code 0\n",
            " Test Files  1 skipped (1)\n      Tests  2 skipped (2)\n",
            "      Tests  no tests\n",
            "ℹ tests 0\nℹ suites 0\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 0\nℹ todo 0\n",
            "﹣ alpha (0.365692ms) # SKIP\nℹ tests 1\nℹ suites 0\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 1\n",
            "TAP version 13\n1..0\n# tests 0\n# suites 0\n# pass 0\n# fail 0\n",
        ] {
            assert_eq!(told(printed), Some(NONE_RAN), "{printed}");
        }
    }

    /// The same runners when a test ran, whatever came of it.
    #[test]
    fn a_run_of_tests_is_left_alone() {
        for printed in [
            "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 1 measured; 0 filtered out; finished in 0.00s\n",
            "     Summary [   0.002s] 1 test run: 1 passed, 1 skipped\n",
            "     Summary [   0.002s] 2/5 tests run: 1 passed, 1 failed, 0 skipped\n",
            "Ran 2 tests in 0.000s\n\nOK (skipped=1)\n",
            "Ran 1 test in 0.000s\n\nFAILED (failures=1)\n",
            "======================== 1 passed, 1 skipped in 0.00s =========================\n",
            "1 failed in 0.02s\n",
            "1 error in 0.02s\n",
            "2 errors in 0.02s\n",
            "1 xfailed in 0.02s\n",
            "1 xpassed in 0.02s\n",
            "1 passed, 2 warnings in 65.10s (0:01:05)\n",
            "ok  \texample.com/a\t0.002s\n",
            "--- FAIL: TestA (0.00s)\nFAIL\nFAIL\texample.com/a\t0.002s\n",
            "Tests:       1 skipped, 1 passed, 2 total\n",
            "Tests:       1 failed, 1 total\n",
            "      Tests  1 passed | 1 skipped (2)\n",
            "      Tests  1 failed (1)\n",
            "      Tests  1 expected fail (1)\n",
            "✔ alpha (0.369005ms)\nℹ tests 1\nℹ suites 0\nℹ pass 1\nℹ fail 0\nℹ cancelled 0\nℹ skipped 0\n",
            "ℹ tests 1\nℹ pass 0\nℹ fail 1\nℹ cancelled 0\n",
            "ℹ tests 1\nℹ pass 0\nℹ fail 0\nℹ cancelled 1\n",
            "ok 1 - alpha\n# tests 1\n# pass 1\n# fail 0\n",
        ] {
            assert_eq!(told(printed), None, "{printed}");
        }
    }

    /// Several runs in one command are taken together: one empty binary or
    /// package among others is ordinary, and nothing is said of it.
    #[test]
    fn one_test_anywhere_is_enough() {
        let none = "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        let one = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        assert_eq!(told(&format!("{none}{none}")), Some(NONE_RAN));
        assert_eq!(told(&format!("{one}{none}")), None);
        assert_eq!(told(&format!("{none}{one}")), None);
        // One on each stream, as unittest and a Node runner would be.
        let python = whole("Ran 0 tests in 0.000s\n\nOK\n");
        let by_node = |passed| whole(&format!("ℹ pass {passed}\nℹ fail 0\n"));
        assert_eq!(note(&by_node(0), &python), Some(NONE_RAN));
        assert_eq!(note(&by_node(1), &python), None);
    }

    /// Node's runner, given a name that matches nothing, passes the files.
    #[test]
    fn files_node_passed_with_no_test_named_are_said() {
        let spec = "✔ a.test.js (27.244202ms)\n✔ tests/b.test.mjs (25.68936ms)\nℹ tests 2\nℹ suites 0\nℹ pass 2\nℹ fail 0\nℹ cancelled 0\nℹ skipped 0\n";
        assert_eq!(told(spec), Some(FILES_ONLY));
        let tap = "TAP version 13\n1..0\n# Subtest: b.test.ts\nok 1 - b.test.ts\n1..1\n# tests 1\n# suites 0\n# pass 1\n# fail 0\n";
        assert_eq!(told(tap), Some(FILES_ONLY));
        // A test named in one of them, or a file that failed.
        let one = "✔ a.test.js (28.1603ms)\n▶ s\n  ✔ beta (0.449496ms)\n✔ s (1.005706ms)\nℹ tests 2\nℹ suites 1\nℹ pass 2\nℹ fail 0\nℹ cancelled 0\n";
        assert_eq!(told(one), None);
        let failed = "✔ a.test.js (28.1603ms)\n✖ b.test.js (20.1ms)\nℹ tests 2\nℹ pass 1\nℹ fail 1\nℹ cancelled 0\n";
        assert_eq!(told(failed), None);
        // Another runner's tests beside them.
        assert_eq!(told(&format!("{spec}Ran 1 test in 0.000s\n\nOK\n")), None);
    }

    /// With part of the output left out, a test may have run there.
    #[test]
    fn cut_output_is_not_judged() {
        let empty = "Ran 0 tests in 0.000s\n\nOK\n";
        let mut cut = whole(empty);
        cut.left_out = 1;
        assert_eq!(note(&cut, &whole("")), None);
        assert_eq!(note(&whole(empty), &cut), None);
        let mut split = whole(empty);
        split.tail = String::from("more");
        assert_eq!(note(&split, &whole("")), None);
    }

    /// Output that is no test runner's closing words.
    #[test]
    fn other_output_is_left_alone() {
        for printed in [
            "",
            "hello\n",
            "Ran 0 jobs in 3s\n",
            "Ran out of tests in here\n",
            "0 files in 2 folders\n",
            "nothing skipped in 1 file\n",
            "test result: good\n",
            "Tests are in tests/\n",
            "Tests: see tests/\n",
            "Summary [draft] none\n",
            "# pass the salt\n",
            "# tests 0\n",
            "ok then\n",
            "✔ built app.js (3ms)\n",
            "OK (skipped=1)\n",
            "FAILURE\n",
        ] {
            assert_eq!(told(printed), None, "{printed}");
        }
    }
}
