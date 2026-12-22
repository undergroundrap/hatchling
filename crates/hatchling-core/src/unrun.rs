//! What a run changed and hasn't run since (#917).
//!
//! An agent runs its tests, edits once more, and says that they pass. They
//! did, on files that aren't there any more. The order of what it did is a
//! fact that needs no judging, so it's kept: by the agent, which is told
//! before its answer is taken, and by the broker, which tells the owner
//! whatever the answer says (WO-073).
//!
//! It says what was started, never that something was tested: any program
//! that might have used the files counts as one that did. Only git and
//! simple ones that look at files or move them, such as `cat`, don't. They
//! are known by their words, and git may still run a hook, so what's told
//! says that these were left out. A script changed by a program isn't known
//! of, and nor are files the Room can't run.

use crate::run_record::plain;

/// The most scripts told apart: past it, there are at least as many.
pub const MAX_SCRIPTS: usize = 256;

/// The endings of the scripts the Room can run.
const SCRIPTS: [&str; 9] = ["bash", "cjs", "cts", "js", "mjs", "mts", "py", "sh", "ts"];

/// The programs that only look at files, keep them, or sort what others
/// print.
const LOOKS: [&str; 45] = [
    "[", "[[", "awk", "cat", "cd", "chmod", "cmp", "cp", "cut", "date", "diff", "du", "echo",
    "exit", "export", "false", "file", "find", "git", "grep", "head", "jq", "less", "ls", "mkdir",
    "mv", "nl", "printf", "pwd", "rg", "rm", "sed", "set", "sort", "stat", "tail", "tee", "test",
    "touch", "tr", "tree", "true", "uniq", "wc", "which",
];

/// Those of them that leave every file as it was.
const READS: [&str; 27] = [
    "[", "[[", "cat", "cd", "cmp", "cut", "date", "diff", "du", "echo", "exit", "export", "false",
    "file", "grep", "head", "jq", "ls", "nl", "printf", "pwd", "rg", "stat", "tail", "true", "wc",
    "which",
];

/// The parts of git that only show.
const GIT_READS: [&str; 7] = ["blame", "diff", "grep", "log", "ls-files", "show", "status"];

/// The scripts a run changed since it last started a program that could have
/// used them, in the order they were changed.
#[derive(Debug, Clone, Default)]
pub struct Unrun {
    files: Vec<String>,
    more: bool,
}

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            files: Vec::new(),
            more: false,
        }
    }

    /// The scripts, by path.
    #[must_use]
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// Whether there are more than are told apart.
    #[must_use]
    pub const fn more(&self) -> bool {
        self.more
    }

    /// Notes that the file at `path` was changed, if it's one that runs.
    pub fn changed(&mut self, path: &str) {
        let runs = is_script(path);
        let path = short(path);
        if !runs || self.files.contains(&path) {
            return;
        }
        if self.files.len() < MAX_SCRIPTS {
            self.files.push(path);
        } else {
            self.more = true;
        }
    }

    /// Notes that the program `argv` was started. What was changed before
    /// it has been run, unless it only looks. A file it takes away or puts
    /// back isn't the one that was changed any more.
    pub fn started(&mut self, argv: &[String]) {
        let Some(commands) = looks(argv) else {
            *self = Self::new();
            return;
        };
        for command in &commands {
            self.files.retain(|file| !undoes(command, file));
        }
    }
}

/// Whether the program `argv` takes the file at `path` away, or puts back
/// what it was, as far as its words say.
#[must_use]
pub fn undone(argv: &[String], path: &str) -> bool {
    looks(argv).is_some_and(|commands| commands.iter().any(|one| undoes(one, path)))
}

/// Whether the file at `path` is a script the Room can run, by its ending.
#[must_use]
pub fn is_script(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ending)| SCRIPTS.contains(&ending))
}

/// The last part of a path.
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `path` without what names the same file another way.
fn short(path: &str) -> String {
    let root = if path.starts_with('/') { "/" } else { "" };
    format!("{root}{}", plain(path))
}

/// Whether `command` takes the file at `path` away, or puts back what it was.
fn undoes(command: &[String], path: &str) -> bool {
    let mut words = command.iter().map(String::as_str);
    let takes = match words.next().map(name) {
        Some("rm") => true,
        Some("git") => matches!(words.next(), Some("checkout" | "restore" | "rm")),
        _ => false,
    };
    let is_it = |word: &str| {
        path.strip_suffix(short(word).as_str())
            .is_some_and(|folder| folder.is_empty() || folder.ends_with('/'))
    };
    // These only change what git is about to keep.
    let staged = |word: &str| matches!(word, "--staged" | "--cached" | "-S");
    takes && !words.clone().any(staged) && words.any(is_it)
}

/// The commands of the program `argv`, each as its words, when it only looks
/// at files; `None` when it may run one. A shell's line only looks when each
/// of its commands does.
fn looks(argv: &[String]) -> Option<Vec<Vec<String>>> {
    let commands = match argv {
        [shell, flag, line, ..]
            if matches!(name(shell), "sh" | "bash")
                && flag.starts_with('-')
                && flag.ends_with('c') =>
        {
            commands(line)?
        }
        _ => vec![argv.to_vec()],
    };
    let runs = |command: &Vec<String>| {
        let Some(program) = command.first() else {
            return false;
        };
        // A project's own `./test` is another program than `test`.
        let program = ["/usr/bin/", "/bin/"]
            .iter()
            .find_map(|folder| program.strip_prefix(folder))
            .unwrap_or(program);
        !LOOKS.contains(&program) || command.iter().any(|word| names_one(program, word))
    };
    (!commands.iter().any(runs)).then_some(commands)
}

/// Whether the program `argv` only reads files, as far as its words say:
/// what it leaves behind is as it was.
#[must_use]
pub fn reads(argv: &[String]) -> bool {
    looks(argv).is_some_and(|commands| commands.iter().all(|one| only_reads(one)))
}

/// Whether at most one command of the program `argv` does more than read:
/// a shell's line that builds or changes something, and then tests it, has
/// two.
#[must_use]
pub fn runs_one(argv: &[String]) -> bool {
    let commands = match argv {
        [shell, flag, line, ..]
            if matches!(name(shell), "sh" | "bash")
                && flag.starts_with('-')
                && flag.ends_with('c') =>
        {
            commands(line)
        }
        _ => Some(vec![argv.to_vec()]),
    };
    let more = |one: &&Vec<String>| !only_reads(one);
    commands.is_some_and(|commands| commands.iter().filter(more).count() < 2)
}

/// Whether `command` is a program that only reads, and writes nothing to a
/// file: a `>` in its words may do so, wherever it is.
fn only_reads(command: &[String]) -> bool {
    let nowhere =
        |word: &str| matches!(word, "2>&1" | "2>/dev/null" | ">/dev/null" | "&>/dev/null");
    let mut words = command.iter().map(String::as_str);
    // Between the two signs of `&&` there is none.
    let Some(program) = words.next().map(name) else {
        return true;
    };
    let rest: Vec<&str> = words.collect();
    let has = |flags: &[&str]| {
        rest.iter()
            .any(|word| flags.iter().any(|flag| word.starts_with(flag)))
    };
    if rest.iter().any(|word| word.contains('>') && !nowhere(word)) {
        return false;
    }
    match program {
        "git" => rest.first().is_some_and(|word| GIT_READS.contains(word)),
        "sed" => rest.first() == Some(&"-n") && !has(&["-i", "--in-place"]),
        "sort" => !has(&["-o", "--output"]),
        "find" => !has(&["-delete", "-exec", "-ok", "-fprint", "-fls"]),
        _ => READS.contains(&program),
    }
}

/// Whether `word` has `program`, which only looks by itself, run another.
fn names_one(program: &str, word: &str) -> bool {
    let flags = ["-exec", "--exec", "-ok", "--pre=", "--compress-program"];
    let its_own = match program {
        "awk" => word.contains("system") || word.contains('|'),
        "git" => matches!(word, "-x" | "bisect") || word.starts_with("alias."),
        "rg" => word == "--pre",
        _ => false,
    };
    its_own || flags.iter().any(|flag| word.starts_with(flag))
}

/// The commands of a shell's `line`, each as its words, without its quotes,
/// its comments and what's set for it alone. `None` when one is run inside
/// another, as in `echo "$(./a.sh)"`, or a quote never ends.
fn commands(line: &str) -> Option<Vec<Vec<String>>> {
    let mut commands = vec![vec![String::new()]];
    let mut quote = None;
    let mut before = ' ';
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let inside = c == '`' || (c == '$' && next == Some('('));
        let feeds = quote.is_none() && matches!(c, '<' | '>') && next == Some('(');
        if (inside && quote != Some('\'')) || feeds {
            return None;
        }
        let command = commands.last_mut()?;
        // `2>&1` and `&>` join streams, and end nothing.
        let joins = c == '&' && (before == '>' || next == Some('>'));
        if quote == Some(c) {
            quote = None;
        } else if c == '\\' && quote != Some('\'') {
            // One at a line's end goes on to the next line.
            command
                .last_mut()?
                .extend(chars.next().filter(|next| *next != '\n'));
        } else if quote.is_none() && c == '#' && command.last()?.is_empty() {
            while chars.next_if(|next| *next != '\n').is_some() {}
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
        } else if quote.is_none() && !joins && matches!(c, '\n' | ';' | '|' | '&') {
            commands.push(vec![String::new()]);
        } else if quote.is_none() && (c.is_whitespace() || matches!(c, '(' | ')')) {
            command.push(String::new());
        } else {
            command.last_mut()?.push(c);
        }
        before = c;
    }
    for command in &mut commands {
        command.retain(|word| !word.is_empty());
        let set = command.iter().take_while(|word| sets(word)).count();
        command.drain(..set);
    }
    quote.is_none().then_some(commands)
}

/// Whether `word` sets a variable, as in `CI=1 git diff`.
fn sets(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// What is left of `files`, changed one after another, once `argv` ran.
    fn after(files: &[&str], run: &[&str]) -> Vec<String> {
        let mut unrun = Unrun::new();
        for file in files {
            unrun.changed(file);
        }
        unrun.started(&argv(run));
        unrun.files().to_vec()
    }

    /// A script is kept once, by its plain path, until a program ran.
    #[test]
    fn a_changed_script_is_kept_until_a_program_starts() {
        let mut unrun = Unrun::new();
        for path in ["/w/a.py", "/w/./a.py", "/w/x/../a.py", "b.sh", "./b.sh"] {
            unrun.changed(path);
        }
        assert_eq!(unrun.files(), ["/w/a.py", "b.sh"]);
        unrun.started(&argv(&["python3", "a.py"]));
        assert_eq!(unrun.files(), [""; 0]);
    }

    /// Past what is told apart it says there are more, until a program ran.
    #[test]
    fn more_than_are_told_apart_is_said() {
        let mut unrun = Unrun::new();
        for n in 0..MAX_SCRIPTS {
            unrun.changed(&format!("{n}.py"));
        }
        unrun.changed("0.py");
        unrun.changed("a.md");
        assert_eq!((unrun.files().len(), unrun.more()), (MAX_SCRIPTS, false));
        unrun.changed("a.py");
        assert_eq!((unrun.files().len(), unrun.more()), (MAX_SCRIPTS, true));
        unrun.started(&argv(&["make"]));
        assert_eq!((unrun.files().len(), unrun.more()), (0, false));
    }

    /// A file that the Room doesn't run is none to run.
    #[test]
    fn only_what_runs_here_is_told() {
        for path in [
            "notes.md",
            "a.rs",
            "a.tsx",
            "a.jsx",
            "py",
            "sh",
            "x.py/readme",
        ] {
            assert_eq!(after(&[path], &["ls"]), [""; 0], "{path}");
        }
        for path in [
            "a.bash", "a.cjs", "a.cts", "a.js", "a.mjs", "a.mts", "a.py", "a.sh", "a.ts",
        ] {
            assert_eq!(after(&[path], &["ls"]), [path], "{path}");
        }
    }

    /// Looking at a file doesn't run it, by itself or in a shell's line.
    #[test]
    fn looking_is_not_running() {
        for looks in [
            &["cat", "a.py"][..],
            &["/usr/bin/git", "diff"],
            &["bash", "-c", "cd x && git diff | head; ls\nwc -l a.py &"],
            &["bash", "-c", "git diff 2>&1 | head"],
            &["bash", "-c", "git diff &> /tmp/d"],
            &["bash", "-c", "grep -n 'a\\|b' a.py"],
            &["bash", "-c", "grep -E \"def |class \" a.py || true"],
            &["bash", "-c", "grep \"a\\\"; ./b\" a.py"],
            &["bash", "-c", "echo '$(./a.py)' '`./a.py`' '<(./a.py)'"],
            &["bash", "-c", "echo \"<(./a.py)\" a\\;./b.sh"],
            &["bash", "-c", "(cd x; [ -f a.py ])"],
            &["bash", "-c", "echo 'a\\'; cat a.py"],
            &["/bin/sh", "-lc", "cat a.py"],
            &["/bin/cat", "a.py"],
            &["bash", "-c", "# it's shown; ./b\nset -e; git diff # ./c; d"],
            &["bash", "-c", "cd x && \\\ngit diff"],
            &["bash", "-c", "GIT_PAGER=cat LC_ALL=C git diff"],
            &["bash", "-c", "A_1=2"],
            &["bash", "-c", "grep '# a' a.py"],
            &["bash", "-c", "grep '#' a.py"],
            &["awk", "{print $1}", "a.py"],
            &["git", "commit", "-m", "Say what the system does"],
            &["git", "log", "--pretty=oneline"],
            &["grep", "-x", "--", "--pre", "a.py"],
            &["grep", "-r", "bisect", "alias.t"],
            &["rg", "a|b", "a.py"],
            &["sh", "-c", ""],
            &[],
        ] {
            assert_eq!(after(&["a.py"], looks), ["a.py"], "{looks:?}");
        }
    }

    /// Anything else may have run it, wherever in the line it is.
    #[test]
    fn what_may_have_run_it_counts() {
        for runs in [
            &["python3", "a.py"][..],
            &["./a.sh"],
            &["bash", "a.sh"],
            &["bash", "-x", "cat"],
            &["bash", "c", "cat"],
            &["make", "-c", "cat"],
            &["./test"],
            &["bash", "-c", "cd x && ./bin/test"],
            &["bash", "-c", "CI=1 ./a.sh"],
            &["bash", "-c", "./a=1.sh"],
            &["bash", "-c", "=1"],
            &["bash", "-c", "cat a#b; ./a.sh"],
            &["bash", "-c", "echo '#'; ./a.sh"],
            &["bash", "-c", "ls # all\n./a.sh"],
            &["bash", "-c", "echo 'a\n./a.sh"],
            &["git", "rebase", "--exec", "./a.sh"],
            &["bash", "-c", "cd x && python3 -m pytest | tail"],
            &["sh", "-c", "cat a.py; ./a.sh"],
            &["sh", "-c", "cat a.py & ./a.sh"],
            &["bash", "-c", "ls > x & ./a.sh"],
            &["bash", "-c", "'./a.sh'"],
            &["bash", "-c", "echo 'x'; ./a.sh"],
            &["bash", "-c", "echo 'a\\'; ./a.sh"],
            &["bash", "-c", "diff <(python3 a.py) want.txt"],
            &["bash", "-c", "ls | tee >(./a.sh)"],
            &["bash", "-c", "echo \"got $(python3 a.py)\""],
            &["bash", "-c", "echo \"got `python3 a.py`\""],
            &["find", "tests", "-name", "*.sh", "-exec", "bash", "{}", ";"],
            &["bash", "-c", "find . -name a.sh -ok bash {} \\;"],
            &["awk", "BEGIN{system(\"python3 a.py\")}"],
            &["awk", "{print | \"./a.sh\"}", "x"],
            &["git", "rebase", "-x", "./a.sh", "main"],
            &["git", "bisect", "run", "python3", "a.py"],
            &["git", "-c", "alias.t=!./a.sh", "t"],
            &["rg", "--pre", "./a.sh", "x"],
            &["rg", "--pre=./a.sh", "x"],
            &["sort", "--compress-program=./a.sh", "x"],
        ] {
            assert_eq!(after(&["a.py"], runs), [""; 0], "{runs:?}");
        }
    }

    /// A file that was taken away or put back isn't told of; the others still
    /// are.
    #[test]
    fn a_file_that_is_gone_is_not_told() {
        for takes in [
            &["rm", "-f", "x/a.py"][..],
            &["/bin/rm", "/workspace/x/a.py"],
            &["bash", "-c", "cd x; rm './a.py'"],
            &["git", "checkout", "--", "a.py"],
            &["git", "restore", "a.py"],
            &["git", "rm", "-f", "a.py"],
            &["rm", "/workspace/y/../x/a.py"],
            &["rm", "x//a.py"],
        ] {
            assert_eq!(
                after(&["/workspace/x/a.py", "b.py"], takes),
                ["b.py"],
                "{takes:?}"
            );
        }
        for keeps in [
            &["cat", "a.py"][..],
            &["git", "diff", "a.py"],
            &["git", "reset", "a.py"],
            &["git", "restore", "--staged", "a.py"],
            &["git", "restore", "-S", "a.py"],
            &["git", "rm", "--cached", "a.py"],
            &["mv", "x/a.py", "c.py"],
            &["rm", "aa.py"],
            &["rm", "y/a.py"],
            &["rm", "/x/a.py"],
            &["rm", ".py"],
            &["bash", "-c", "rm b.txt; cat a.py"],
        ] {
            assert_eq!(after(&["x/a.py"], keeps), ["x/a.py"], "{keeps:?}");
        }
    }

    /// What only reads is told from what may change a file, by its words.
    #[test]
    fn reading_leaves_files_as_they_were() {
        for line in [
            "cat a.py",
            "/usr/bin/cat a.py",
            "cd a && git diff | head -5",
            "git status 2>&1",
            "sed -n 1,9p a.py",
            "find . -name a.py 2>/dev/null",
            "sort a | wc -l >/dev/null",
            "git log &>/dev/null",
        ] {
            assert!(reads(&argv(&["bash", "-c", line])), "{line}");
        }
        for line in [
            "cat a.py > b.py",
            "cat a >b",
            "grep x a 2>errors",
            "git checkout a.py",
            "git",
            "sed -i s/a/b/ a.py",
            "sed -n -i 1p a.py",
            "sed -n --in-place 1p a.py",
            "sed s/a/b/w a.py",
            "find . -delete",
            "find . -fprint a.py",
            "sort -o a.py a.py",
            "sort --output=a.py a.py",
            "rm a.py",
            "cat a.py; python3 a.py",
            "tee a.py",
            "echo $(python3 a.py)",
        ] {
            assert!(!reads(&argv(&["bash", "-c", line])), "{line}");
        }
        assert!(reads(&argv(&["ls", "a"])));
        assert!(!reads(&argv(&["python3", "a.py"])));
    }

    /// A line with one program that does more than read has its result to
    /// itself. One with two hasn't.
    #[test]
    fn a_line_that_runs_two_is_told_from_one() {
        for line in [
            "python3 -m unittest",
            "cd a && python3 -m unittest 2>&1 | tail -5",
            "CI=1 npm test; echo $?",
            "cat a.py",
        ] {
            for flag in ["-c", "-lc"] {
                assert!(runs_one(&argv(&["bash", flag, line])), "{line}");
            }
        }
        for line in [
            "npm run build && npm test",
            "sed -i s/a/b/ a.py; python3 -m unittest",
            "echo 1 > a; python3 -m unittest",
            "python3 -m unittest $(ls)",
        ] {
            assert!(!runs_one(&argv(&["bash", "-c", line])), "{line}");
            assert!(!runs_one(&argv(&["/bin/sh", "-c", line])), "{line}");
        }
        assert!(runs_one(&argv(&["python3", "-m", "unittest", "a && b"])));
        assert!(runs_one(&argv(&["python3", "-c", "a; b"])));
        assert!(runs_one(&argv(&["bash", "a.sh", "b && c; d"])));
    }
}
