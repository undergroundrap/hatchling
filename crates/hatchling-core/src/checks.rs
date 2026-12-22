//! What a command may leave behind, as far as its words say (#1381).
//!
//! To say that nothing was changed between two runs of the same tests, every
//! command between them has to be known: one that only reads, or a known test
//! runner by itself, not told to write what it expects. Anything else may
//! have changed a file, and is taken to have. So a word too many here says
//! less, and never something false.

use crate::unrun::{commands, sets};

/// The most shells and helpers looked into, one inside another.
const DEEP: usize = 4;

/// The programs that leave every file as it was, whatever they're given.
const READS: [&str; 30] = [
    "[", "[[", "cat", "cd", "cmp", "cut", "date", "diff", "du", "echo", "exit", "export", "false",
    "file", "grep", "head", "jq", "ls", "nl", "printf", "pwd", "set", "sleep", "stat", "tail",
    "test", "tr", "true", "wc", "which",
];

/// The parts of git that only show.
const GIT_READS: [&str; 9] = [
    "blame",
    "describe",
    "diff",
    "grep",
    "log",
    "ls-files",
    "rev-parse",
    "show",
    "status",
];

/// The parts of git that put other files in place.
const GIT_EDITS: [&str; 10] = [
    "am",
    "apply",
    "checkout",
    "cherry-pick",
    "merge",
    "pull",
    "reset",
    "restore",
    "revert",
    "stash",
];

/// What a command that runs tests may do beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tests {
    /// It's a known test runner, and nothing else.
    Only,
    /// It's a project's own command for its tests, which may build first:
    /// `make test`.
    Builds,
}

/// Whether the program `argv` only reads files: what it leaves behind is as
/// it was.
#[must_use]
pub fn reads(argv: &[String]) -> bool {
    parts(argv, 0).is_some_and(|parts| parts.iter().all(|one| only_reads(one)))
}

/// What the program `argv` is, when it runs tests and does nothing else but
/// read; `None` when it may do more.
#[must_use]
pub fn tests(argv: &[String]) -> Option<Tests> {
    if argv.iter().any(|word| rewrites(word)) {
        return None;
    }
    let parts = parts(argv, 0)?;
    let mut others = parts.iter().filter(|one| !only_reads(one));
    let one = others.next().filter(|one| !writes(one))?;
    let words: Vec<&str> = one.iter().map(String::as_str).collect();
    others.next().map_or_else(|| runner(&words), |_| None)
}

/// Whether the program `argv` changes files, by its words: one it doesn't
/// know isn't said to.
#[must_use]
pub fn edits(argv: &[String]) -> bool {
    parts(argv, 0).is_some_and(|parts| {
        parts.iter().any(|one| {
            let words: Vec<&str> = one.iter().map(String::as_str).collect();
            let [program, rest @ ..] = words.as_slice() else {
                return false;
            };
            let edits = match tool(program) {
                "cp" | "mv" | "patch" | "rm" => true,
                "git" => git(rest).is_some_and(|part| GIT_EDITS.contains(&part)),
                "sed" | "perl" => rest.iter().any(|word| {
                    word.starts_with("--in-place") || (short(word) && word.contains('i'))
                }),
                _ => false,
            };
            edits || writes(one)
        })
    })
}

/// The line a shell is given in `argv`, as in `bash -o pipefail -c LINE`.
#[must_use]
pub fn shell_line(argv: &[String]) -> Option<&str> {
    let mut words = argv.iter().map(String::as_str);
    let shell = words.next()?;
    if !matches!(shell.rsplit('/').next()?, "sh" | "bash") {
        return None;
    }
    let mut line = false;
    while let Some(word) = words.next() {
        if !short(word) {
            return line.then_some(word);
        }
        line |= word.contains('c');
        if word.contains('o') {
            words.next();
        }
    }
    None
}

/// Whether `word` is short options: `-lc`.
fn short(word: &str) -> bool {
    word.starts_with('-') && !word.starts_with("--")
}

/// A program by its name alone, where the system keeps its own. A project's
/// `./test` is another program than `test`.
fn tool(program: &str) -> &str {
    ["/usr/bin/", "/bin/"]
        .iter()
        .find_map(|folder| program.strip_prefix(folder))
        .unwrap_or(program)
}

/// The commands of the program `argv`, those of every shell in it too.
/// `None` when they can't all be told.
fn parts(argv: &[String], deep: usize) -> Option<Vec<Vec<String>>> {
    let argv = bare(argv);
    let Some(line) = shell_line(argv) else {
        return Some(vec![argv.to_vec()]);
    };
    if deep == DEEP {
        return None;
    }
    let mut all = Vec::new();
    for one in commands(line)? {
        all.extend(parts(&one, deep + 1)?);
    }
    Some(all)
}

/// `argv` without what only times it, limits it, or sets a variable for it.
fn bare(mut argv: &[String]) -> &[String] {
    while let [first, rest @ ..] = argv {
        argv = match tool(first) {
            "env" | "time" => rest,
            "timeout" => {
                let options = rest.iter().take_while(|word| word.starts_with('-')).count();
                rest.get(options + 1..).unwrap_or_default()
            }
            word if sets(word) => rest,
            _ => break,
        };
    }
    argv
}

/// Whether `word` tells a test runner to write down what it gets as what's
/// expected: `-u`, `--update-snapshots`, `UPDATE_GOLDEN=1`. In a shell's
/// line too.
fn rewrites(word: &str) -> bool {
    const WORDS: [&str; 9] = [
        "accept",
        "bless",
        "fix",
        "golden",
        "overwrite",
        "record",
        "regen",
        "update",
        "write",
    ];
    word.split_whitespace().any(|word| {
        let word = word.trim_matches(['"', '\'']);
        let name = word.split('=').next().unwrap_or(word);
        let told = name.starts_with("--") || name.len() < word.len();
        let name = name.to_ascii_lowercase();
        name == "-u" || (told && WORDS.iter().any(|what| name.contains(what)))
    })
}

/// Whether what's written to `path` is no file of the project: nowhere,
/// another stream, or the system's own place for what's soon gone.
fn aside(path: &str) -> bool {
    matches!(path, "/dev/null" | "&1" | "&2")
        || ((path.starts_with("/tmp/") || path.starts_with("/session/")) && !path.contains(".."))
}

/// Whether `command` writes to a file by a `>` or as `tee`. A `>` that's
/// only text counts too.
fn writes(command: &[String]) -> bool {
    let words = || command.iter().map(String::as_str);
    let sent = words()
        .zip(words().skip(1).chain([""]))
        .any(|(word, next)| {
            word.rsplit_once('>')
                .is_some_and(|(_, to)| !aside(if to.is_empty() { next } else { to }))
        });
    let mut rest = words().skip_while(|word| tool(word) != "tee");
    let tee = rest.next().is_some() && rest.any(|word| !word.starts_with('-') && !aside(word));
    sent || tee
}

/// The part of git that `rest` names, past the options before it.
fn git<'a>(rest: &[&'a str]) -> Option<&'a str> {
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match *word {
            "-C" | "-c" => {
                words.next();
            }
            word if word.starts_with('-') => {}
            word => return Some(word),
        }
    }
    None
}

/// Whether `command` is a program that only reads, and writes to no file.
fn only_reads(command: &[String]) -> bool {
    let words: Vec<&str> = command.iter().map(String::as_str).collect();
    // Between the two signs of `&&` there is none.
    let [program, rest @ ..] = words.as_slice() else {
        return true;
    };
    let has = |flags: &[&str]| {
        rest.iter()
            .any(|word| flags.iter().any(|flag| word.starts_with(flag)))
    };
    let reads = match tool(program) {
        "." | "source" => {
            matches!(rest, [one] if *one == "bin/activate" || one.ends_with("/bin/activate"))
        }
        "awk" => !rest.iter().any(|word| {
            word.contains("system") || word.contains('|') || word.starts_with("-f") || *word == "-i"
        }),
        "find" => !has(&["-delete", "-exec", "-ok", "-fprint", "-fls"]),
        "git" => {
            git(rest).is_some_and(|part| GIT_READS.contains(&part))
                && !has(&["--output", "--ext-diff", "-c", "-O"])
        }
        "rg" => !has(&["--pre"]),
        "sed" => matches!(rest, ["-n", script, files @ ..]
            if prints(script) && !files.iter().any(|file| file.starts_with('-'))),
        "sort" => !rest
            .iter()
            .any(|word| word.starts_with("--") || (short(word) && word.contains('o'))),
        "tee" => true,
        "uniq" => rest.iter().filter(|word| !word.starts_with('-')).count() < 2,
        program => {
            let asked = rest.first() == Some(&"--version") && !program.contains('/');
            READS.contains(&program) || asked
        }
    };
    reads && !writes(command)
}

/// Whether the `script` of `sed -n` only prints lines: `1,9p`, `/a/,$p`.
fn prints(script: &str) -> bool {
    script.strip_suffix('p').is_some_and(|lines| {
        !lines.contains([';', '\n', '{'])
            && lines.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '/' | '$'))
            && lines.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '/' | '$'))
    })
}

/// Whether `path` names a file of tests: `tests/test_a.py`, `a.test.js`.
fn names_tests(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.contains('.') && file.split(['.', '_', '-']).any(|part| part == "test")
}

/// The test runner that `words` start.
fn runner(words: &[&str]) -> Option<Tests> {
    let [program, rest @ ..] = words else {
        return None;
    };
    let mut named = rest.iter().filter(|word| !word.starts_with(['-', '+']));
    let first = named.next().copied();
    let program = program.rsplit('/').next()?;
    if program.starts_with("python") {
        let at = rest.iter().position(|word| *word == "-m");
        let module = at.and_then(|at| rest.get(at + 1));
        let script = !rest.contains(&"-c") && first.is_some_and(names_tests);
        let known = module.map_or(script, |name| matches!(*name, "pytest" | "unittest"));
        return known.then_some(Tests::Only);
    }
    let known = match program {
        "jest" | "pytest" | "vitest" => true,
        "cargo" => matches!(first, Some("nextest" | "t" | "test")),
        "go" => first == Some("test"),
        "node" => rest.contains(&"--test") || first.is_some_and(names_tests),
        "npx" => matches!(first, Some("jest" | "vitest")),
        "just" | "make" | "npm" | "pnpm" | "yarn" => {
            let test = rest.iter().any(|word| word.contains("test"));
            return test.then_some(Tests::Builds);
        }
        _ => false,
    };
    known.then_some(Tests::Only)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// `line` as a shell is given it.
    fn line(line: &str) -> Vec<String> {
        argv(&["bash", "-c", line])
    }

    #[test]
    fn reading_leaves_files_as_they_were() {
        for one in [
            "cat a.py | head -5 && ls; git diff 2>&1 | wc -l",
            "sed -n 1,40p a.py; sed -n '/def a/,$p' a.py b.py; sed -n '$p' a.py",
            "sort -u a.txt | uniq -c | tr a b",
            "find . -name '*.py'",
            "grep x a.py 2>/dev/null; grep x a.py 2> /dev/null; echo no >&2",
            "ls >/dev/null; ls &> /dev/null; ls > /tmp/out; ls | tee -a /session/a.log",
            "git -C x diff; git --no-pager log -3; git rev-parse HEAD",
            "set -euo pipefail; cd x; sleep 1; source venv/bin/activate; . bin/activate",
            "awk '{print $2}' a.txt; rg x; python3 --version; python3 --version 2>&1",
            "timeout 9 cat a; env A=1 cat a; time ls; A=1 ls",
            "bash -c 'cat a'",
            "",
        ] {
            assert!(reads(&line(one)), "{one}");
        }
        assert!(reads(&argv(&["/usr/bin/cat", "a"])));
        assert!(reads(&argv(&["/bin/sh", "-o", "pipefail", "-c", "cat a"])));
    }

    #[test]
    fn what_may_change_a_file_does_not_only_read() {
        for one in [
            "cat a; ./a.sh",
            "cat a > b.py",
            "cat a >b.py",
            "cat a >> b.py",
            "cat a >",
            "cat a > /tmp/../b.py",
            "cat a > /tmpx",
            "cat a | tee b.py",
            "tee -a b.py",
            "ls 2>&1 > b.py",
            "sed -i s/a/b/ a.py",
            "sed -n 's/a/b/w a.py' b",
            "sed -n '/a/w ap' b",
            "sed -n '1w b;1p' b",
            "sed -n '1{w b' -e '1p'",
            "sed -n 1p a.py -i",
            "sed -n p a.py",
            "sed -n -Ei s/a/b/p a.py",
            "sed a",
            "sort -uo a a",
            "sort --output=a a",
            "sort --compress-program=./x a",
            "find . -delete",
            "find . -exec ./x ;",
            "git diff --output=a.py",
            "git -C diff checkout",
            "git -c core.pager=./x log",
            "git commit -m diff",
            "git",
            "git --no-pager",
            "awk '{system(\"x\")}'",
            "awk '{print | \"x\"}'",
            "awk -f a.awk",
            "uniq a b",
            "./x --version",
            "awk -i inplace x a",
            "rg --pre ./x a",
            "source a.sh",
            "source venv/bin/activate x",
            "./test a",
            "bin/cat a",
            "python3 a.py --version",
            "bash a.sh",
            "echo $(./x)",
            "bash -c 'cat a; ./x'",
            "timeout 5 ./x",
            "A=1 ./x",
            "env ./x",
        ] {
            assert!(!reads(&line(one)), "{one}");
        }
    }

    /// A known runner by itself, however it's started.
    #[test]
    fn a_test_runner_by_itself_is_known() {
        for one in [
            "python3 -m unittest",
            "python3 -W error -m pytest -q tests/test_update.py",
            "/usr/bin/python3.12 tests/test_a.py",
            "venv/bin/pytest -k 'not slow'",
            "cd a && RUST_BACKTRACE=1 cargo +stable test --offline 2>&1 | tail -20",
            "cargo nextest run",
            "cargo t",
            "go test ./...",
            "node --test",
            "node --experimental-x a.test.js",
            "npx --yes jest a",
            "npx vitest run",
            "set -o pipefail; timeout -v 60 pytest | tee /tmp/log",
            "set -e; pytest > /tmp/log 2>&1; cat /tmp/log",
            "bash -euo pipefail -c 'pytest'",
        ] {
            assert_eq!(tests(&line(one)), Some(Tests::Only), "{one}");
        }
        for one in [
            "make test",
            "npm test",
            "npm run test:unit",
            "just tests",
            "pnpm test",
            "yarn test",
        ] {
            assert_eq!(tests(&line(one)), Some(Tests::Builds), "{one}");
        }
        assert_eq!(tests(&argv(&["pytest", "a; b"])), Some(Tests::Only));
        assert_eq!(
            tests(&argv(&["timeout", "60", "bash", "-c", "pytest"])),
            Some(Tests::Only)
        );
    }

    /// Two in a line, one that isn't known, and one that writes what it
    /// expects.
    #[test]
    fn what_may_do_more_than_test_is_not_known() {
        for one in [
            "python3 fix.py && python3 -m unittest",
            "timeout 60 bash -c 'python3 fix.py && python3 -m unittest'",
            "sed -i s/a/b/ a.py; pytest",
            "pytest; pytest",
            "for i in 1 2 3; do pytest; done",
            "pytest > a.py",
            "pytest | tee a.py",
            "python3 a.py",
            "python3 -c 'import a' test_a.py",
            "python3 -m http.server test_a.py",
            "python3 latest.py",
            "python3 test",
            "bash run_test.sh",
            "cargo build",
            "cargo run test",
            "go build test",
            "node a.js",
            "npx tsc",
            "make",
            "ls",
            "",
            "npx jest -u",
            "npx jest --updateSnapshot",
            "node --test --test-update-snapshots",
            "UPDATE_GOLDEN=1 python3 -m unittest",
            "env update_golden=1 pytest",
            "pytest --snapshot-update",
            "bash -c \"bash -c 'jest -u'\"",
            "pytest \"-u\"",
        ] {
            assert_eq!(tests(&line(one)), None, "{one}");
        }
        assert_eq!(tests(&argv(&["pytest", "--fix"])), None);
        assert_eq!(tests(&[]), None);
    }

    /// Shells inside shells are looked into, to an end.
    #[test]
    fn shells_are_looked_into_so_deep() {
        let deep = argv(&["bash", "-c", "bash -c 'bash -c \"bash -c pytest\"'"]);
        assert_eq!(tests(&deep), Some(Tests::Only));
        let deeper = argv(&[
            "bash",
            "-c",
            "bash -c 'bash -c \"bash -c \\\"bash -c pytest\\\"\"'",
        ]);
        assert_eq!(tests(&deeper), None);
    }

    #[test]
    fn the_line_a_shell_is_given_is_found() {
        for (words, line) in [
            (&["bash", "-c", "a"][..], Some("a")),
            (&["/bin/sh", "-lc", "a", "b"], Some("a")),
            (&["bash", "-o", "pipefail", "-c", "a"], Some("a")),
            (&["bash", "-euo", "pipefail", "-c", "a"], Some("a")),
            (&["bash", "-c", "-e", "a"], Some("a")),
            (&["bash", "a.sh", "-c", "b"], None),
            (&["bash", "-e", "a.sh"], None),
            (&["bash", "-c"], None),
            (&["bash"], None),
            (&["/w/run.sh", "-c", "a"], None),
            (&["python3", "-c", "a"], None),
            (&[], None),
        ] {
            assert_eq!(shell_line(&argv(words)), line, "{words:?}");
        }
    }

    /// What is known to change files is told from what may have.
    #[test]
    fn what_changes_files_is_known_by_its_words() {
        for one in [
            "cp a b",
            "mv a b",
            "rm a",
            "patch -p1",
            "git apply a.diff",
            "git -C x stash",
            "sed -i s/a/b/ a.py",
            "sed -Ei s/a/b/ a.py",
            "sed --in-place=.bak s/a/b/ a.py",
            "perl -pi -e s/a/b/ a.py",
            "echo x > a.py",
            "cat <<E | tee a.py",
            "cd x && sed -i s/a/b/ a.py && pytest",
        ] {
            assert!(edits(&line(one)), "{one}");
        }
        for one in [
            "python3 fix.py",
            "mkdir -p x",
            "git --no-pager diff",
            "git commit -m stash",
            "sed -n --posix 1p a",
            "for i in 1 2; do pytest; done",
            "pytest > /tmp/a",
            "echo $(rm a)",
            "",
        ] {
            assert!(!edits(&line(one)), "{one}");
        }
    }
}
