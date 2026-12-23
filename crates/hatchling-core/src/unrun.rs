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

/// Whether the program `argv` only looks at files, as far as its words say.
#[must_use]
pub fn only_looks(argv: &[String]) -> bool {
    looks(argv).is_some()
}

/// The file at `path`, as named from the folder `dir`, from the root: without
/// `.`, `..` and a doubled `/`. A link isn't followed.
#[must_use]
pub fn full_path(dir: &str, path: &str) -> String {
    let folder = if path.starts_with('/') { "" } else { dir };
    format!("/{}", plain(&format!("{folder}/{path}")))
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

/// The commands of the program `argv`, each as its words: more than one when
/// a shell is given a line of them. `None` when one is run inside another.
#[must_use]
pub fn commands(argv: &[String]) -> Option<Vec<Vec<String>>> {
    given_line(argv).map_or_else(|| Some(vec![argv.to_vec()]), split)
}

/// The line that `argv` gives a shell, as in `bash -lc LINE` or
/// `bash -o pipefail -c LINE`.
#[must_use]
pub fn given_line(argv: &[String]) -> Option<&str> {
    let (shell, rest) = argv.split_first()?;
    let rest = match rest {
        [set, _, after @ ..] if matches!(set.as_str(), "-o" | "-eo") => after,
        _ => rest,
    };
    match rest {
        [flag, line, ..]
            if matches!(name(shell), "sh" | "bash")
                && flag.starts_with('-')
                && flag.ends_with('c') =>
        {
            Some(line)
        }
        _ => None,
    }
}

/// The commands of the program `argv`, each as its words, when it only looks
/// at files; `None` when it may run one. A shell's line only looks when each
/// of its commands does.
fn looks(argv: &[String]) -> Option<Vec<Vec<String>>> {
    let commands = commands(argv)?;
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

/// What stands after a command in a shell's line, before the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// `;`, a new line, or nothing.
    Next,
    /// `&`: it's left to run beside the rest.
    Beside,
    /// `|`
    Pipe,
    /// `&&`
    And,
    /// `||`
    Or,
}

/// The commands of a shell's `line` in order, with what stands after each.
///
/// Each is its words, with what's set for it among them. `None` when one is
/// run inside another, some are in round brackets, or a quote never ends.
#[must_use]
pub fn steps(line: &str) -> Option<Vec<(Vec<String>, Then)>> {
    let read = read(line).filter(|read| !read.brackets)?;
    let mut steps: Vec<(Vec<String>, Then)> = Vec::new();
    let marks = read.marks.into_iter().map(Some).chain([None]);
    for (words, mark) in read.commands.into_iter().zip(marks) {
        let then = match mark {
            Some('|') => Then::Pipe,
            Some('&') => Then::Beside,
            _ => Then::Next,
        };
        if !words.is_empty() {
            steps.push((words, then));
        } else if let Some((_, before)) = steps.last_mut() {
            // Two marks with nothing between: `&&`, or an end of a line
            // after one, where the command goes on.
            *before = match (*before, then) {
                (Then::Pipe, Then::Pipe) => Then::Or,
                (Then::Beside, Then::Beside) => Then::And,
                (before, _) => before,
            };
        }
    }
    Some(steps)
}

/// The commands of a shell's `line`, each as its words, without its quotes,
/// its comments and what's set for it alone. `None` when one is run inside
/// another, as in `echo "$(./a.sh)"`, or a quote never ends.
fn split(line: &str) -> Option<Vec<Vec<String>>> {
    let mut commands = read(line)?.commands;
    for command in &mut commands {
        let set = command.iter().take_while(|word| sets(word)).count();
        command.drain(..set);
    }
    Some(commands)
}

/// A shell's line, taken apart.
struct Read {
    /// The words of each command. Between the two marks of `&&` is one with
    /// none.
    commands: Vec<Vec<String>>,
    /// What stands between each two of them.
    marks: Vec<char>,
    /// Whether any are in round brackets.
    brackets: bool,
}

/// Takes a shell's `line` apart, as [`split`] says.
fn read(line: &str) -> Option<Read> {
    let mut commands = vec![vec![String::new()]];
    let mut marks = Vec::new();
    let mut brackets = false;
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
        // `2>&1`, `<&-` and `&>` join streams, and end nothing.
        let joins = c == '&' && (matches!(before, '<' | '>') || next == Some('>'));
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
            marks.push(c);
        } else if quote.is_none() && (c.is_whitespace() || matches!(c, '(' | ')')) {
            brackets |= !c.is_whitespace();
            command.push(String::new());
        } else {
            command.last_mut()?.push(c);
        }
        before = c;
    }
    for command in &mut commands {
        command.retain(|word| !word.is_empty());
    }
    quote.is_none().then_some(Read {
        commands,
        marks,
        brackets,
    })
}

/// Whether `word` sets a variable, as in `CI=1 git diff`.
#[must_use]
pub fn sets(word: &str) -> bool {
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

    /// A path is named from the root, whichever way it was given.
    #[test]
    fn a_path_is_named_from_the_root() {
        for (dir, path, full) in [
            ("/w", "a.py", "/w/a.py"),
            ("/w", "/a.py", "/a.py"),
            ("/w/", "./b//a.py", "/w/b/a.py"),
            ("/w/b", "../a.py", "/w/a.py"),
            ("/w", ".", "/w"),
        ] {
            assert_eq!(full_path(dir, path), full, "{path} in {dir}");
        }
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
            &["bash", "-o", "pipefail", "-c", "cat a.py | tail"][..],
            &["cat", "a.py"],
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
            &["bash", "-c", "cat \"$1\"", "sh", "a.py"],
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
            assert!(only_looks(&argv(looks)), "{looks:?}");
        }
    }

    /// The steps of a line are told apart, with what stands between them.
    #[test]
    fn the_steps_of_a_line_are_told_apart() {
        use Then::{And, Beside, Next, Or, Pipe};
        for (line, told) in [
            ("a", Some(&[("a", Next)][..])),
            ("a b | c", Some(&[("a b", Pipe), ("c", Next)])),
            ("a |& c", Some(&[("a", Pipe), ("c", Next)])),
            ("a 2>&1 |\n\n c", Some(&[("a 2>&1", Pipe), ("c", Next)])),
            ("a <&- ; c", Some(&[("a <&-", Next), ("c", Next)])),
            ("a && b", Some(&[("a", And), ("b", Next)])),
            ("a &&\nb", Some(&[("a", And), ("b", Next)])),
            ("a || b", Some(&[("a", Or), ("b", Next)])),
            ("a ||\nb;", Some(&[("a", Or), ("b", Next)])),
            ("a &", Some(&[("a", Beside)])),
            ("a &\nb", Some(&[("a", Beside), ("b", Next)])),
            ("a;\n\nb # c", Some(&[("a", Next), ("b", Next)])),
            ("N=1 a; r=$?", Some(&[("N=1 a", Next), ("r=$?", Next)])),
            ("a 'x|y' \"(\"", Some(&[("a x|y (", Next)])),
            ("\n", Some(&[])),
            ("(a; b) | c", None),
            ("a $(b)", None),
            ("a 'b", None),
        ] {
            let steps = steps(line).map(|steps| {
                let joined = steps
                    .into_iter()
                    .map(|(words, then)| (words.join(" "), then));
                joined.collect::<Vec<_>>()
            });
            let told = told.map(|told| {
                let owned = told
                    .iter()
                    .map(|(words, then)| ((*words).to_owned(), *then));
                owned.collect::<Vec<_>>()
            });
            assert_eq!(steps, told, "{line}");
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
            &["bash", "-o", "pipefail", "-c", "./a.sh | tail"],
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
            assert!(!only_looks(&argv(runs)), "{runs:?}");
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
            assert!(undone(&argv(takes), "/workspace/x/a.py"), "{takes:?}");
            assert!(!undone(&argv(takes), "b.py"), "{takes:?}");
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
            assert!(!undone(&argv(keeps), "x/a.py"), "{keeps:?}");
        }
    }
}
