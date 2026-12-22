//! What a command does to files, for the few whose words show it (#1381).
//!
//! To say that a test failed and then passed with no file changed between,
//! every command between the two has to be one that changes none. A few are
//! known here, each in a few forms, and any other may have done anything. A
//! word that isn't on a list makes a command one of those, so what's missing
//! here costs a note that could have been given.
//!
//! It goes by words alone. It doesn't see what a test itself writes, nor a
//! program that git's or Python's own settings start.

/// The parts of git that put other files in place.
const GIT_EDITS: [&str; 9] = [
    "am",
    "apply",
    "checkout",
    "cherry-pick",
    "merge",
    "pull",
    "reset",
    "restore",
    "revert",
];

/// The options of git that only choose what it shows.
const GIT_SHOWS: [&str; 12] = [
    "--",
    "--cached",
    "--name-only",
    "--name-status",
    "--oneline",
    "--porcelain",
    "--short",
    "--staged",
    "--stat",
    "-n",
    "-p",
    "-s",
];

/// Where a shell's line may send what's printed: nowhere, or together.
const NOWHERE: [&str; 7] = [
    "2>&1",
    ">/dev/null",
    "> /dev/null",
    "2>/dev/null",
    "2> /dev/null",
    "&>/dev/null",
    "&> /dev/null",
];

/// The options of unittest that change no file, and those that take a value.
const UNITTEST: (&[&str], &[&str]) = (
    &[
        "--failfast",
        "--verbose",
        "-b",
        "-f",
        "-q",
        "-v",
        "discover",
    ],
    &["-k", "-p", "-s"],
);

/// Those of pytest.
const PYTEST: (&[&str], &[&str]) = (
    &["--tb=short", "-q", "-s", "-v", "-vv", "-x"],
    &["-k", "-m"],
);

/// What a command does to files, as far as its words show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    /// It only reads them.
    Reads,
    /// It runs tests with unittest or pytest, and else only reads.
    Tests,
    /// It runs a script named as one of tests, or Node's runner. Only tests
    /// counted in what it prints show that it was that.
    MayTest,
    /// It changes them, as one does to fix something.
    Edits,
    /// It isn't known, and may have done anything.
    Anything,
}

/// What the program `argv` does to files.
#[must_use]
pub fn does(argv: &[String]) -> Does {
    let argv = timed(argv);
    let Some(line) = shell_line(argv) else {
        return part_does(argv);
    };
    if here_document(line) {
        return Does::Edits;
    }
    let Some(parts) = parts(line) else {
        return Does::Anything;
    };
    let each: Vec<Does> = parts.iter().map(|part| part_does(timed(part))).collect();
    if each.contains(&Does::Edits) {
        return Does::Edits;
    }
    let mut others = each.into_iter().filter(|one| *one != Does::Reads);
    match (others.next(), others.next()) {
        (None, _) => Does::Reads,
        (Some(one), None) => one,
        // Two runs of tests have one end, which shows how neither came out.
        (Some(_), Some(_)) => Does::Anything,
    }
}

/// The line a shell is given in `argv`: `bash -c LINE`.
#[must_use]
pub fn shell_line(argv: &[String]) -> Option<&str> {
    match argv {
        [shell, flag, line]
            if matches!(shell.as_str(), "bash" | "sh") && matches!(flag.as_str(), "-c" | "-lc") =>
        {
            Some(line)
        }
        _ => None,
    }
}

/// `argv` without a time limit before it: `timeout -k 5 60`.
fn timed(argv: &[String]) -> &[String] {
    let limit = |word: &str| is_number(word.strip_suffix(['s', 'm']).unwrap_or(word));
    match argv {
        [first, kill, after, most, rest @ ..]
            if first == "timeout" && kill == "-k" && limit(after) && limit(most) =>
        {
            rest
        }
        [first, most, rest @ ..] if first == "timeout" && limit(most) => rest,
        _ => argv,
    }
}

fn is_number(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `word` is no option, nor a pattern that a shell may make one of.
fn plain(word: &str) -> bool {
    !word.is_empty() && !word.starts_with(['-', '*', '?', '['])
}

/// Whether `line` writes a file from the text after it: `cat > a.py <<EOF`.
fn here_document(line: &str) -> bool {
    let first = line.trim_start().lines().next().unwrap_or_default();
    let command = first.rsplit("&&").next().unwrap_or(first).trim_start();
    let Some((before, after)) = command.split_once("<<") else {
        return false;
    };
    let cat = before.starts_with("cat ") && (before.contains('>') || after.contains('>'));
    let tee = before.strip_prefix("tee ");
    cat || tee.is_some_and(|files| files.split_whitespace().any(plain))
}

/// The commands of a shell's `line`, each as its words without their quotes.
/// `None` when it holds anything else of the shell than what joins two
/// commands, quotes, `$?` and [`NOWHERE`].
fn parts(line: &str) -> Option<Vec<Vec<String>>> {
    let (mut parts, mut words) = (Vec::new(), Vec::new());
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut rest = line.trim();
    while let Some(c) = rest.chars().next() {
        if let Some(after) = nowhere(rest).filter(|_| word.is_none()) {
            rest = after;
            continue;
        }
        rest = rest.strip_prefix(c)?;
        let run = c == '`' || (c == '$' && !rest.starts_with('?'));
        if (c.is_control() && c != '\t') || (run && quote != Some('\'')) {
            return None;
        }
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some('"'), '\\') => {
                let next = rest.chars().next()?;
                rest = rest.strip_prefix(next)?;
                word.get_or_insert_default().extend([c, next]);
            }
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ' ' | '\t') => words.extend(word.take()),
            (None, ';' | '|' | '&') => {
                let twice = rest.strip_prefix(c).filter(|_| c != ';');
                if c == '&' && twice.is_none() {
                    return None;
                }
                rest = twice.unwrap_or(rest);
                words.extend(word.take());
                parts.push(std::mem::take(&mut words));
            }
            (None, '<' | '>' | '(' | ')' | '{' | '}' | '\\') => return None,
            (Some(_) | None, _) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    if !words.is_empty() {
        parts.push(words);
    }
    quote.is_none().then_some(parts)
}

/// What follows one of [`NOWHERE`] that `rest` starts with.
fn nowhere(rest: &str) -> Option<&str> {
    let ends = |after: &&str| after.is_empty() || after.starts_with([' ', '\t', ';', '|', '&']);
    let mut after = NOWHERE.iter().filter_map(|one| rest.strip_prefix(one));
    after.find(ends)
}

/// What one command does to files.
fn part_does(words: &[String]) -> Does {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let [program, rest @ ..] = words.as_slice() else {
        return Does::Anything;
    };
    let reads = match *program {
        // None of these can write a file, whatever it's given.
        "cat" | "cd" | "diff" | "echo" | "grep" | "head" | "ls" | "pwd" | "sleep" | "tail"
        | "true" | "wc" => true,
        "git" => git_reads(rest),
        // Two of its long options start another program.
        "rg" => !rest.iter().any(|word| word.starts_with("--")),
        "sed" => matches!(rest, ["-n", script, files @ ..]
            if prints(script) && files.iter().all(|file| plain(file))),
        "set" => matches!(rest, ["-e"] | ["-o" | "-eo" | "-euo", "pipefail"]),
        _ => false,
    };
    if reads {
        Does::Reads
    } else if edits(program, rest) {
        Does::Edits
    } else {
        tests(program, rest)
    }
}

fn git_reads(rest: &[&str]) -> bool {
    let rest = rest.strip_prefix(&["--no-pager"]).unwrap_or(rest);
    let [part, options @ ..] = rest else {
        return false;
    };
    let shows = |word: &&str| {
        let many = word.strip_prefix('-').is_some_and(is_number);
        plain(word) || many || GIT_SHOWS.contains(word)
    };
    matches!(*part, "diff" | "log" | "show" | "status") && options.iter().all(shows)
}

/// Whether the `script` of `sed -n` only prints lines: `1,9p;20p`, `$p`.
fn prints(script: &str) -> bool {
    let line = |at: &str| at == "$" || is_number(at);
    script.split(';').all(|one| {
        one.trim().strip_suffix('p').is_some_and(|lines| {
            let (from, to) = lines.split_once(',').unwrap_or((lines, "$"));
            line(from) && line(to)
        })
    })
}

fn edits(program: &str, rest: &[&str]) -> bool {
    match program {
        "git" => rest.first().is_some_and(|part| GIT_EDITS.contains(part)),
        "patch" => true,
        "sed" => rest
            .iter()
            .any(|word| word.starts_with("-i") || word.starts_with("--in-place")),
        _ => false,
    }
}

/// What `program` does when it runs tests, and nothing it's given is unknown.
fn tests(program: &str, rest: &[&str]) -> Does {
    match (program, rest) {
        ("python" | "python3", ["-m", "unittest", rest @ ..]) if options(rest, UNITTEST) => {
            Does::Tests
        }
        ("python" | "python3", ["-m", "pytest", rest @ ..]) | ("pytest" | "py.test", rest)
            if options(rest, PYTEST) =>
        {
            Does::Tests
        }
        ("python" | "python3", [script, rest @ ..])
            if is_script(script) && options(rest, UNITTEST) =>
        {
            Does::MayTest
        }
        ("node", ["--test", rest @ ..]) if rest.iter().all(|word| node_takes(word)) => {
            Does::MayTest
        }
        ("node", [script]) if is_node_script(script) => Does::MayTest,
        _ => Does::Anything,
    }
}

/// Whether `rest` holds only `alone`, those `with` a value, and names of
/// tests.
fn options(rest: &[&str], (alone, with): (&[&str], &[&str])) -> bool {
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let known = if with.contains(word) {
            // `-p` takes a pattern of files, and each that fits is run.
            let fits = |value: &&str| plain(value) && (*word != "-p" || value.starts_with("test"));
            words.next().is_some_and(fits)
        } else {
            alone.contains(word) || names_tests(word)
        };
        if !known {
            return false;
        }
    }
    true
}

/// Whether `word` names tests of Python: `tests`, `a/test_b.py::test_c`, or
/// `a.test_b.C`.
fn names_tests(word: &str) -> bool {
    let path = word.split("::").next().unwrap_or(word);
    let path = path.strip_suffix('/').unwrap_or(path);
    let module = || {
        !path.contains('/')
            && path.rsplit('.').next() != Some("py")
            && path.split('.').any(|part| part.starts_with("test_"))
    };
    plain(word) && (is_folder(path) || is_script(path) || module())
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `path` is a folder that holds tests by its name.
fn is_folder(path: &str) -> bool {
    matches!(last(path), "test" | "tests")
}

/// Whether `path` is a script of tests by its name: `test_a.py`, `a_test.py`.
fn is_script(path: &str) -> bool {
    let name = last(path).strip_suffix(".py");
    plain(path) && name.is_some_and(|name| name.starts_with("test_") || name.ends_with("_test"))
}

/// Whether `path` is one of Node's: `a.test.js`.
fn is_node_script(path: &str) -> bool {
    let endings = [".test.js", ".test.mjs", ".test.ts"];
    plain(path) && endings.iter().any(|ending| path.ends_with(ending))
}

/// Whether `word` may follow `node --test`.
fn node_takes(word: &str) -> bool {
    is_node_script(word)
        || (plain(word) && is_folder(word.strip_suffix('/').unwrap_or(word)))
        || matches!(word, "--test-reporter=spec" | "--test-reporter=tap")
        || word.starts_with("--test-name-pattern=")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// Asserts what each line does when a shell is given it.
    fn each(what: Does, lines: &[&str]) {
        for line in lines {
            assert_eq!(does(&argv(&["bash", "-c", line])), what, "{line}");
        }
    }

    #[test]
    fn a_few_commands_are_known_to_only_read() {
        each(
            Does::Reads,
            &[
                "",
                "cat a.py | head -5 && ls -la; tail -n +3 a.py || true;",
                "cd a && pwd && echo 'a > b' \"c; d $?\" && sleep 1",
                "diff a b | wc -l",
                "echo \"a\\\"; ./x\"",
                "grep -rn \"foo\\|bar\" . 2>&1",
                "grep x a 2>/dev/null; grep x a 2> /dev/null|wc -l",
                "ls >/dev/null; ls > /dev/null&& ls &>/dev/null || ls &> /dev/null",
                ">/dev/null ls",
                "rg -n x src",
                "set -e; set -o pipefail; set -eo pipefail; set -euo pipefail; ls",
                "sed -n 1,40p a.py; sed -n '5p' a.py b.py; sed -n '1,9p; 20,$p' a.py; sed -n '$p' a",
                "git status; git --no-pager diff; git log -5; git show HEAD:a.py",
                "git status --short; git status --porcelain; git status -s; git log --oneline -n 5",
                "git diff --stat --cached --staged --name-only --name-status -p -- a.py",
                "timeout 9 cat a; timeout -k 5s 1m cat a",
            ],
        );
        for words in [
            &["ls", "a"][..],
            &["cat", "a", ">", "b"],
            &["sh", "-lc", "cat a"],
            &["timeout", "5", "bash", "-c", "cat a"],
        ] {
            assert_eq!(does(&argv(words)), Does::Reads, "{words:?}");
        }
    }

    /// Each of these may change a file, or was once taken for one that
    /// doesn't (#1381).
    #[test]
    fn any_other_may_have_done_anything() {
        each(
            Does::Anything,
            &[
                "./a.sh",
                "python3 fix.py",
                "cat a; ./x",
                "cat a > b.py",
                "cat a >b.py>/dev/null",
                "cat a >/dev/nullx",
                "cat a>b.py",
                "cat a >> b.py",
                "cat a >",
                "echo 'LIMIT = 5' > /session/app/conf.py",
                "cat new.py > /tmp/app/a.py",
                "cat a | tee b.py",
                "printf x | tee /tmp/app/a.py",
                "cat a & ./x",
                "cat a &",
                "cat a |& ./x",
                "cat a &&& ls",
                "cat a;; ls",
                "&& ls",
                "ls\n./x",
                "ls '\n'",
                "echo $(./x)",
                "echo \"$(./x)\"",
                "echo `./x`",
                "echo \"`./x`\"",
                "echo $X",
                "cat < a",
                "cat <(./x)",
                "cat() { ./x; }; cat a",
                "(cat a)",
                "{ cat a; }",
                "cat }",
                "cat {",
                "cat (",
                "cat a2>/dev/null",
                "cat a)",
                "cat a\\ b",
                "cat 'a",
                "cat \"a",
                "cat \"a\\",
                "A=1 cat a",
                "export X=1; cat a",
                "set -x",
                "set -o noclobber",
                "sed s/a/b/ a.py",
                "sed -n",
                "sed -n 's/a/b/w a.py' b",
                "sed -n '/a/w out/p' b",
                "sed -n '/a/e ./x1p' b",
                "sed -n '1w x' b",
                "sed -n '1p;1w x' b",
                "sed -n 1,2,3p b",
                "sed -n p b",
                "sed -n 1,p b",
                "sed -n ,1p b",
                "sed -n -Ei 1p a",
                "sed -Ei 1p a",
                "sed -n 1p -Ei a",
                "sed -n 1p *.py",
                "sort -uo a a",
                "sort a | uniq - b.txt",
                "cat a | uniq - b.txt",
                "awk -iinplace '{print}' a.py",
                "awk --file=x.awk a",
                "find . -name a -delete",
                "file -C -m b.magic",
                "rg --pre ./x a",
                "rg --hostname-bin=./x a",
                "command cat a",
                "/w/cat a",
                "mkdir -p x",
                "timeout -k 5 cat ./x",
                "timeout -k 5 x cat a",
                "timeout x cat a",
                "timeout s cat a",
                "timeout",
                "bash -c 'cat a'",
                "bash a.sh",
            ],
        );
        for words in [
            &["bash", "-o", "pipefail", "-c", "cat a"][..],
            &["bash", "-c"],
            &["bash", "-x", "cat a"],
            &["bash", "-c", "cat a", "b"],
            &["timeout", "-s", "5", "9", "cat"],
            &["python3", "-c", "cat a"],
            &[],
        ] {
            assert_eq!(does(&argv(words)), Does::Anything, "{words:?}");
        }
    }

    #[test]
    fn git_with_any_other_option_may_have_done_anything() {
        each(
            Does::Anything,
            &[
                "GIT_EXTERNAL_DIFF=./x git diff",
                "env GIT_EXTERNAL_DIFF=./x git diff",
                "PAGER=./x git -p log",
                "git",
                "git commit",
                "git -p log",
                "git --no-pager",
                "git -C x diff",
                "git -c core.pager=./x log",
                "git --config-env=diff.external=X diff",
                "git diff --output=a.py",
                "git diff --ext-diff",
                "git log --textconv",
                "git diff -",
                "git diff *",
                "git diff ?a",
                "git diff [a]",
                "git diff ''",
                "git commit -m diff",
                "git stash",
            ],
        );
    }

    #[test]
    fn a_test_runner_in_its_own_form_is_known() {
        each(
            Does::Tests,
            &[
                "python3 -m unittest",
                "python -m unittest -v -q -f -b --verbose --failfast",
                "python3 -m unittest discover -s src -p 'test_*.py' -k 'not slow'",
                "python3 -m unittest test_a tests.test_a.C.test_b tests/test_a.py a_test.py tests",
                "pytest",
                "py.test tests/ test",
                "pytest a/tests",
                "python3 -m pytest -q -x -s -v -vv --tb=short -k 'a and b' -m slow",
                "pytest a/test_b.py::test_c",
                "set -o pipefail; cd a && timeout 60 python3 -m unittest 2>&1 | tail -20",
                "python3 -m unittest; echo \"exit $?\"",
                "python3 -m unittest || true",
            ],
        );
        each(
            Does::MayTest,
            &[
                "python3 test_a.py",
                "python tests/a_test.py -v",
                "node --test",
                "node --test test tests/ a.test.js",
                "node --test --test-reporter=spec --test-reporter=tap --test-name-pattern=x",
                "node a.test.js",
                "node b/a.test.mjs",
                "node a.test.ts",
            ],
        );
        let nested = argv(&["timeout", "60", "bash", "-c", "pytest"]);
        assert_eq!(does(&nested), Does::Tests);
    }

    /// One given a word that isn't known, one with another beside it, and one
    /// that only sounds like tests (#1381).
    #[test]
    fn what_may_do_more_than_test_is_not_known() {
        each(
            Does::Anything,
            &[
                "python3 fix.py && python3 -m unittest",
                "pytest; pytest",
                "pytest > a.py",
                "pytest | tee a.py",
                "for i in 1 2 3; do pytest; done",
                "UPDATE_GOLDEN=1 python3 -m unittest",
                "timeout 60 bash -c 'python3 fix.py && pytest'",
                "pytest --snapshot-update",
                "pytest --inline-snapshot=fix",
                "pytest -u",
                "pytest fix.py",
                "pytest testdata/fix.py",
                "pytest tests/fix",
                "pytest test_data/fix",
                "pytest fix.test_a.py",
                "pytest -k",
                "pytest -k -u",
                "pytest --lf",
                "python3 -m unittest fix",
                "python3 -m unittest tests.fix",
                "python3 -m unittest a/test_b",
                "python3 -m unittest -p fix.py",
                "python3 -m unittest -p '*.py'",
                "python3 -m unittest -x",
                "python3 -m http.server test_a.py",
                "python3 fix.py -m unittest",
                "python3 -c 'import a' test_a.py",
                "python3 test_a.py --fix",
                "python3 test_a.py fix",
                "python3 test_a.py TestA",
                "python3 make_test_data.py",
                "python3 scripts/reset_test_db.py",
                "python3 latest.py",
                "python3 test_a",
                "python3 tests",
                "node seed-test-db.js",
                "node a.js",
                "node a.test.js --fix",
                "node --test fix.js",
                "node --test tests/fix",
                "node --test --test-update-snapshots",
                "node --test-update-snapshots --test",
                "node scripts/build.js --test",
                "node",
                "go test -update ./...",
                "TRYBUILD=overwrite cargo test",
                "cargo test",
                "npx jest -iu",
                "npx jest",
                "make test",
                "npm test",
            ],
        );
    }

    #[test]
    fn what_changes_files_is_known_by_its_words() {
        each(
            Does::Edits,
            &[
                "sed -i s/a/b/ a.py",
                "sed -E -i.bak 's/a$/b/' a.py",
                "sed --in-place=.bak s/a/b/ a.py",
                "patch -p1",
                "cd x && sed -i s/a/b/ a.py && python3 -m unittest",
                "sed -i s/a/b/ a.py; ./x",
                "git am a",
                "git apply a.diff",
                "git checkout a.py",
                "git cherry-pick a",
                "git merge a",
                "git pull",
                "git reset --hard",
                "git restore a.py",
                "git revert a",
                "cat > a.py <<'EOF'\nx = 1\nEOF",
                "\ncat <<EOF > a.py\nx\nEOF\npython3 a.py",
                "cd a && cat >a.py << EOF\n$x\nEOF",
                "tee a.py <<EOF\nx\nEOF",
                "tee -a a.py <<EOF\nx\nEOF",
            ],
        );
        assert_eq!(does(&argv(&["patch", "-p1"])), Does::Edits);
        // These say nothing of a fix, though they may have changed one.
        each(
            Does::Anything,
            &[
                "echo x > a.py",
                "python3 - <<'EOF'\nprint(1 > 0)\nEOF",
                "cat <<EOF\nx > 1\nEOF",
                "catx > a <<EOF\nx\nEOF",
                "tee <<EOF\nx\nEOF",
                "tee -a <<EOF\nx\nEOF",
                "python3 -c 'print(a.f(3) > 2)'",
                "awk '$1 > 3' a",
                "rm -rf __pycache__",
                "cp a.py b.py",
                "git stash list",
                "python3 -m unittest > out.txt 2>&1; tail -3 out.txt",
            ],
        );
        each(Does::Reads, &["grep -n '=>' a.js", "grep -- -i a"]);
    }

    #[test]
    fn the_line_a_shell_is_given_is_found() {
        for (words, line) in [
            (&["bash", "-c", "a"][..], Some("a")),
            (&["sh", "-lc", "a"], Some("a")),
            (&["/w/run.sh", "-c", "a"], None),
            (&["bash", "a.sh", "b"], None),
        ] {
            assert_eq!(shell_line(&argv(words)), line, "{words:?}");
        }
    }
}
