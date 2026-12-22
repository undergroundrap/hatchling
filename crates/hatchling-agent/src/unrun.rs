//! What the agent changed and hasn't run since (#917).
//!
//! An agent runs its tests, edits once more, and says that they pass. They
//! did, on files that aren't there any more. The order of what it did is a
//! fact that needs no judging, so it's kept here: an answer given with a
//! script changed after the last program was started is held once, and the
//! model is told which.
//!
//! It says that nothing was run, never that something was tested: any
//! program that might have used the files counts as one that did. Only what
//! looks at them, such as `cat` or `git diff`, doesn't. A script changed by
//! a program isn't known of, and nor are files this computer can't run.

use std::sync::{Mutex, PoisonError};

/// How many files are named.
const MOST: usize = 5;

/// The endings of the scripts this computer can run.
const SCRIPTS: [&str; 9] = ["bash", "cjs", "cts", "js", "mjs", "mts", "py", "sh", "ts"];

/// The programs that only look at files, keep them, or sort what others
/// print.
const LOOKS: [&str; 45] = [
    "[", "[[", "awk", "cat", "cd", "chmod", "cmp", "cp", "cut", "date", "diff", "du", "echo",
    "exit", "export", "false", "file", "find", "git", "grep", "head", "jq", "less", "ls", "mkdir",
    "mv", "nl", "printf", "pwd", "rg", "rm", "sed", "set", "sort", "stat", "tail", "tee", "test",
    "touch", "tr", "tree", "true", "uniq", "wc", "which",
];

/// The scripts a run changed since a program was last started.
#[derive(Debug, Default)]
pub struct Unrun(Mutex<Vec<String>>);

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Notes that the file at `path` was changed, if it's one that runs.
    pub fn changed(&self, path: &str) {
        let runs = path
            .rsplit_once('.')
            .is_some_and(|(_, ending)| SCRIPTS.contains(&ending));
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if runs && !files.iter().any(|file| file == path) {
            files.push(path.to_owned());
        }
    }

    /// Notes that the program `argv` was started. What was changed before
    /// it has been run, unless it only looks. A file it takes away or puts
    /// back isn't the one that was changed any more.
    pub fn started(&self, argv: &[String]) {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(commands) = looks(argv) else {
            files.clear();
            return;
        };
        for command in &commands {
            files.retain(|file| !undoes(command, file));
        }
    }

    /// What is left unrun, in words for the model, each file once until it
    /// is changed again; `None` when nothing is.
    pub fn told(&self) -> Option<String> {
        let files = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let named: Vec<&str> = files.iter().take(MOST).map(String::as_str).collect();
        let named = named.join(", ");
        let more = match files.len().saturating_sub(MOST) {
            0 if files.is_empty() => return None,
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Some(format!(
            "You changed {named}{more}, and have run nothing since that could have used it. Looking at a file, as with cat or git diff, doesn't run it, and what you ran before ran without the change. Run it, or the tests that use it, and read what comes out. If something is wrong, fix it and run it again. If it can't be run here, or the owner asked you not to run it, say in your answer that it wasn't run."
        ))
    }

    /// What a model that answers now is told; `None` when nothing it
    /// changed is left unrun.
    pub fn note(&self) -> Option<String> {
        let told = self.told()?;
        Some(format!(
            "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. {told} Then give your answer again, whole, and don't mention this check."
        ))
    }
}

/// The last part of a path.
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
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
        let word = word.strip_prefix("./").unwrap_or(word);
        path.strip_suffix(word)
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
        // A project's own `./test` is another program than `test`.
        let looks = command.first().is_none_or(|program| {
            let program = ["/usr/bin/", "/bin/"]
                .iter()
                .find_map(|folder| program.strip_prefix(folder))
                .unwrap_or(program);
            LOOKS.contains(&program)
        });
        // find and git run what these name.
        let named = |word: &String| {
            ["-exec", "--exec", "-ok"]
                .iter()
                .any(|flag| word.starts_with(flag))
        };
        !looks || command.iter().any(named)
    };
    (!commands.iter().any(runs)).then_some(commands)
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

    /// What is told of `files`, changed one after another, then `argv` run.
    fn after(files: &[&str], run: &[&str]) -> Option<String> {
        let unrun = Unrun::new();
        for file in files {
            unrun.changed(file);
        }
        unrun.started(&argv(run));
        unrun.told()
    }

    /// A script changed after the last program was started is told of once,
    /// by name, until it's changed again.
    #[test]
    fn what_was_changed_since_the_last_program_is_told() {
        let unrun = Unrun::new();
        assert_eq!(unrun.note(), None);
        unrun.changed("a.py");
        let note = unrun.note().unwrap();
        assert!(note.contains("You changed a.py, and"), "{note}");
        assert!(note.starts_with("This is Hatchling's own check"), "{note}");
        assert_eq!(unrun.note(), None, "it's told once");
        for path in ["a.py", "b.sh", "b.sh", "c.d/e.mjs"] {
            unrun.changed(path);
        }
        let told = unrun.told().unwrap();
        assert!(
            told.contains("changed a.py, b.sh, c.d/e.mjs, and"),
            "{told}"
        );
        let many = ["1.js", "2.js", "3.js", "4.js", "5.js", "6.js", "7.js"];
        for (files, named) in [(5, ", 5.js, and"), (7, ", 5.js and 2 more, and")] {
            for path in many.iter().take(files) {
                unrun.changed(path);
            }
            assert!(unrun.told().unwrap().contains(named), "{files}");
        }
    }

    /// A file that this computer doesn't run is none to run.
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
            assert_eq!(after(&[path], &["ls"]), None, "{path}");
        }
        for path in [
            "a.bash", "a.cjs", "a.cts", "a.js", "a.mjs", "a.mts", "a.py", "a.sh", "a.ts",
        ] {
            assert!(after(&[path], &["ls"]).is_some(), "{path}");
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
            &["sh", "-c", ""],
            &[],
        ] {
            assert!(after(&["a.py"], looks).is_some(), "{looks:?}");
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
        ] {
            assert_eq!(after(&["a.py"], runs), None, "{runs:?}");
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
        ] {
            let told = after(&["/workspace/x/a.py", "b.py"], takes).unwrap();
            assert!(told.contains("changed b.py, and"), "{takes:?}: {told}");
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
            &["rm", ".py"],
            &["bash", "-c", "rm b.txt; cat a.py"],
        ] {
            assert!(after(&["x/a.py"], keeps).is_some(), "{keeps:?}");
        }
    }
}
