//! Whether tests notice when the code is broken (#922).
//!
//! A test can look right and pass whatever the code does. The agent names a
//! few small breaks of the code, and a script tries each: it copies the
//! project within the Room, runs the tests on a copy as it is, and then on
//! one with each break in it. It's an ordinary command to the broker, and
//! the project itself is never changed.

use std::os::unix::net::UnixStream;

use hatchling_core::{RoomOp, RoomResult};
use hatchling_loop::{Error as LoopError, Tool, ToolOutput};
use serde_json::{Value, json};

use crate::hidden::hides_tests;
use crate::room::Running;
use crate::tools::{command_of, job_answer, optional_seconds, optional_string};

/// The script the Room's Python runs.
const SCRIPT: &str = include_str!("try_breaks.py");

/// The most breaks tried at once.
const MOST: usize = 10;

/// The words that name tests, in the name of a file or a folder.
const TESTS: [&str; 5] = ["test", "tests", "spec", "specs", "__tests__"];

/// How long all of it may take, in seconds: the longest the Room runs a
/// command.
const LIMIT: u32 = 600;

/// How long the script gives itself: it stops before the Room stops it, to
/// say what it didn't try.
const OWN_LIMIT: u32 = LIMIT - 20;

/// How long the first answer is waited for, in seconds.
const WAIT: u32 = 60;

/// Tries breaks of the code on its tests.
pub struct TryBreaksTool<'s> {
    stream: &'s UnixStream,
    running: &'s Running,
}

impl<'s> TryBreaksTool<'s> {
    /// Build over the broker session, noting in `running` what it starts.
    #[must_use]
    pub const fn new(stream: &'s UnixStream, running: &'s Running) -> Self {
        Self { stream, running }
    }
}

/// The script without its comments, and a tab for each four spaces a line
/// begins with: what's left of what a command may be given is for the breaks.
fn lean() -> String {
    let mut lean = String::with_capacity(SCRIPT.len());
    for line in SCRIPT.lines() {
        let code = line.trim_start_matches(' ');
        if code.starts_with('#') {
            continue;
        }
        let spaces = line.len() - code.len();
        lean.extend(std::iter::repeat_n('\t', spaces / 4));
        lean.extend(std::iter::repeat_n(' ', spaces % 4));
        lean.push_str(code);
        lean.push('\n');
    }
    lean
}

/// What the script reads: itself, and the line that starts it. A JSON string
/// is one of Python's too.
fn script(folder: &str, breaks: &[Value], files: &[String], seconds: u32) -> String {
    let given = json!([folder, breaks, seconds, files]).to_string();
    format!("{}\n\nmain(*json.loads({}))\n", lean(), json!(given))
}

/// Whether the file at `path` holds tests by its own name, as `test_a.py`,
/// `a_test.py` and `a.spec.ts` do, or, of JavaScript, by its folder's, as
/// Node has it. What else is in a folder of tests may only help them.
pub(crate) fn is_test(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let ending = name.rsplit('.').next().unwrap_or_default();
    let script = hatchling_core::unrun::is_script(name) && !matches!(ending, "sh" | "bash");
    let of_node = matches!(ending, "js" | "cjs" | "mjs" | "ts" | "cts" | "mts");
    let named = |text: &str, at: char| text.split([at, '.']).any(|word| TESTS.contains(&word));
    script && (named(name, '_') || of_node && named(folder, '/'))
}

/// `path` as the project in `folder` has it: the folder's own name says
/// nothing of the files in it.
fn within<'p>(folder: &str, path: &'p str) -> &'p str {
    path.strip_prefix(folder.trim_end_matches('/'))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
}

/// The breaks in `arguments`, each with a file, what to take out and what to
/// put there.
fn breaks_of(breaks: &Value) -> Option<Vec<Value>> {
    let breaks = breaks.as_array()?;
    let whole = |one: &Value| {
        let text = |key| one.get(key).and_then(Value::as_str);
        Some(json!({ "path": text("path")?, "old": text("old")?, "new": text("new")? }))
    };
    let breaks = breaks.iter().map(whole).collect::<Option<Vec<_>>>()?;
    (breaks.len() <= MOST).then_some(breaks)
}

/// The files in `arguments` for which the script picks the breaks.
fn files_of(files: &Value) -> Option<Vec<String>> {
    let files = files.as_array()?.iter();
    let files = files
        .map(|one| one.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    (files.len() <= MOST).then_some(files)
}

/// What to break in `arguments`: breaks, or files to pick them for. In words
/// what's wrong with them, when they can't be used.
fn what_to_break(folder: &str, arguments: &Value) -> Result<(Vec<Value>, Vec<String>), String> {
    // An empty list is how some models leave one out.
    let empty = |value: &Value| value.as_array().is_some_and(Vec::is_empty);
    let given = |key| {
        let value = arguments.get(key)?;
        (!value.is_null() && !empty(value)).then_some(value)
    };
    let (breaks, files) = match (given("breaks"), given("files")) {
        (Some(breaks), None) => (breaks_of(breaks), Some(Vec::new())),
        (None, Some(files)) => (Some(Vec::new()), files_of(files)),
        (Some(_), Some(_)) => {
            return Err(String::from("give 'breaks' or 'files', not both"));
        }
        (None, None) => {
            return Err(String::from(
                "give 'breaks', what to break, or 'files', to have the breaks picked",
            ));
        }
    };
    let breaks =
        breaks.ok_or("'breaks' must be a list of 1 to 10, each with 'path', 'old' and 'new'")?;
    let files = files.ok_or("'files' must be a list of 1 to 10 files of Python")?;
    let paths = breaks.iter().filter_map(|one| one["path"].as_str());
    let names = files.iter().filter_map(|one| one.split("::").next());
    let test = paths
        .chain(names)
        .find(|path| is_test(within(folder, path)))
        .map(|test| format!("{test} is a test: break the code it is for"));
    test.map_or(Ok((breaks, files)), Err)
}

/// Whether the script gives the command `tests` a `pipefail`, as it does to a
/// shell with a line.
fn gets_pipefail(tests: &[String]) -> bool {
    let line = |flag: &str| {
        let letters = flag
            .strip_prefix('-')
            .and_then(|flag| flag.strip_suffix('c'));
        letters.is_some_and(|letters| letters.chars().all(|c| c.is_ascii_lowercase()))
    };
    matches!(tests, [shell, flag, ..] if matches!(shell.as_str(), "bash" | "sh") && line(flag))
}

/// Whether a program can be given `script` to read.
const fn fits(script: &str) -> bool {
    script.len() <= hatchling_core::room::STDIN_BYTES
}

impl Tool for TryBreaksTool<'_> {
    fn name(&self) -> &'static str {
        "try_breaks"
    }

    fn description(&self) -> &'static str {
        "Find out whether your tests can fail. A test that passes whatever the code does shows nothing. Name the command that runs the tests you wrote, and what to break. For Python, name the files with the code in 'files', and small breaks are picked for you. For anything else, or to try one of your own, give them in 'breaks': take out the line a test is about, turn a comparison round, move a limit by one, return early. Each break is put into a copy of the folder, and the tests are run there; your files are not changed. You are told for each whether the tests caught it, and what they said last. The command must end with another code than 0 when a test fails: one that hides it makes every break look missed. If a break is not caught though the tests use that file, no test checks that line: fix the test and try the same break again. It is kept, and tried again by itself when you next break that file. Only a break that no one could ever notice may stay. A break counts only if they failed for what it broke, not for a missing name or a wrong import."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "folder": {
                    "type": "string",
                    "description": "The project's folder, with the code and its tests, for example \"/workspace/app\". It is copied, at most 150 MB, and the command starts in the copy."
                },
                "command": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "The program that runs the tests and its arguments, one string each, for example [\"python3\", \"-m\", \"unittest\", \"test_app\"]."
                },
                "breaks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "The file with the code to break, not a test, by its path in the folder." },
                            "old": { "type": "string", "description": "The text to take out, exactly as it is in the file, where it must occur once." },
                            "new": { "type": "string", "description": "What to put there: the code, broken, that can still run." }
                        },
                        "required": ["path", "old", "new"],
                        "additionalProperties": false
                    },
                    "description": "Breaks of your own, 1 to 10, instead of 'files'. Each is tried by itself."
                },
                "files": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Files of Python, by their paths in the folder, for which up to 10 breaks are picked, for example [\"app/prices.py\"]. For one function, class or method: \"app/prices.py::total\", \"app/prices.py::Cart.total\"."
                },
                "takes_seconds": {
                    "type": "integer",
                    "description": "How long you think all of it takes: the tests run once for each break, and twice without one."
                }
            },
            "required": ["folder", "command"],
            "additionalProperties": false
        })
    }

    fn meant(&self, arguments: &Value) -> Option<Value> {
        crate::tools::RunTool::new(self.stream, self.running).meant(arguments)
    }

    fn execute(&self, arguments: Value) -> Result<ToolOutput, LoopError> {
        let failed = |reason: &str| LoopError::ToolFailed {
            tool: self.name().to_owned(),
            reason: reason.to_owned(),
        };
        let tests = command_of(self.name(), &arguments)?;
        let folder = optional_string(self.name(), &arguments, "folder")?
            .ok_or_else(|| failed("'folder' must name the project's folder"))?;
        let (breaks, files) =
            what_to_break(&folder, &arguments).map_err(|reason| failed(&reason))?;
        if let Some(hidden) = hides_tests(&tests, gets_pipefail(&tests)) {
            return Err(failed(&format!(
                "the command ends with exit 0 even when `{hidden}` fails, so every break would look missed: give a command that ends as the tests do"
            )));
        }
        let takes = optional_seconds(self.name(), &arguments, "takes_seconds")?;
        let stdin = script(&folder, &breaks, &files, OWN_LIMIT);
        if !fits(&stdin) {
            return Err(failed(
                "the breaks are too long: name fewer, or shorter ones",
            ));
        }
        let mut argv: Vec<String> = ["python3", "-I", "-", "try-breaks"]
            .map(str::to_owned)
            .to_vec();
        argv.extend(tests);
        let op = RoomOp::Run {
            argv: argv.clone(),
            dir: None,
            stdin: Some(stdin),
            wait_secs: Some(WAIT),
            limit_secs: Some(LIMIT),
        };
        let result = crate::room::ask(self.stream, op);
        self.running.started(&argv, &result);
        if let Ok(RoomResult::Running { job, .. } | RoomResult::Ended { job, .. }) = &result {
            self.running.unrun.flaky.started_apart(job);
            self.running.unrun.quick.started_breaks(job);
        }
        // What it ends with says whether the tests caught any. One that may
        // have started is asked after like the others.
        if let Ok(
            RoomResult::Running { job, .. }
            | RoomResult::Ended { job, .. }
            | RoomResult::Failed { job: Some(job), .. },
        ) = &result
        {
            self.running.unrun.trying(job);
        }
        Ok(job_answer(self.running, takes, result))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::*;

    /// Whether what the script `said` shows that the tests can fail.
    fn shows(said: &str) -> bool {
        crate::unrun::caught_any(&crate::tools::tests::room_text(said))
    }

    #[test]
    fn the_tool_says_what_it_is_and_what_it_takes() {
        let (stream, _other) = UnixStream::pair().unwrap();
        let running = Running::new();
        let tool = TryBreaksTool::new(&stream, &running);
        assert_eq!(tool.name(), "try_breaks");
        let said = tool.description();
        assert!(said.starts_with("Find out whether your tests can fail."));
        assert!(said.contains("your files are not changed"));
        let schema = tool.parameters_schema();
        assert_eq!(schema.get("required"), Some(&json!(["folder", "command"])));
        assert_eq!(schema.get("additionalProperties"), Some(&json!(false)));
        let takes = schema.get("properties").and_then(Value::as_object);
        let names: Vec<_> = takes.unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["breaks", "command", "files", "folder", "takes_seconds"]
        );
    }

    /// Neither given and both given are each told as what they are. An empty
    /// list is one left out.
    #[test]
    fn neither_and_both_are_told_apart() {
        let said = |arguments: Value| what_to_break("/work", &arguments).unwrap_err();
        let one = json!([{ "path": "a.py", "old": "1", "new": "2" }]);
        let both = said(json!({ "breaks": one, "files": ["a.py"] }));
        assert_eq!(both, "give 'breaks' or 'files', not both");
        for neither in [
            json!({}),
            json!({ "breaks": [], "files": null }),
            json!({ "files": [] }),
        ] {
            assert_eq!(
                said(neither),
                "give 'breaks', what to break, or 'files', to have the breaks picked"
            );
        }
    }

    #[test]
    fn a_script_as_long_as_a_program_may_read_fits() {
        let most = hatchling_core::room::STDIN_BYTES;
        assert!(fits(&"x".repeat(most)));
        assert!(!fits(&"x".repeat(most + 1)));
    }

    /// A project in a folder of its own, taken away with it.
    struct Project(PathBuf);

    impl Project {
        /// One whose test checks `big` at its limit, and nothing of `two`.
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("try-breaks-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("app")).unwrap();
            let project = Self(folder);
            project.put("outside.py", "x = 1\n");
            project.put(
                "app/a.py",
                "def big(n):\n    return n > 3\n\ndef two():\n    return 2\n",
            );
            project.put(
                "app/t.py",
                "import a\nassert a.big(4), 'four is big'\nassert not a.big(3), 'three is not'\n",
            );
            project
        }

        fn put(&self, path: &str, text: &str) {
            std::fs::write(self.0.join(path), text).unwrap();
        }

        fn app(&self) -> PathBuf {
            self.0.join("app")
        }

        /// Runs the script on `breaks` as the Room does: what it said, and
        /// how it ended.
        fn tried(&self, breaks: &[Value], seconds: u32, tests: &[&str]) -> (String, i32) {
            self.tried_in(self.app().to_str().unwrap(), breaks, seconds, tests)
        }

        /// As [`Self::tried`], with what got past the tests before.
        fn again(&self, breaks: &[Value], seconds: u32, tests: &[&str]) -> (String, i32) {
            self.again_in(self.app().to_str().unwrap(), breaks, seconds, tests)
        }

        fn again_in(
            &self,
            folder: &str,
            breaks: &[Value],
            seconds: u32,
            tests: &[&str],
        ) -> (String, i32) {
            self.run(&script(folder, breaks, &[], seconds), tests)
        }

        /// Has the script pick the breaks for `files`.
        fn picked(&self, files: &[&str], tests: &[&str]) -> (String, i32) {
            let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
            self.run_once(
                &script(self.app().to_str().unwrap(), &[], &files, 60),
                tests,
            )
        }

        fn tried_in(
            &self,
            folder: &str,
            breaks: &[Value],
            seconds: u32,
            tests: &[&str],
        ) -> (String, i32) {
            self.run_once(&script(folder, breaks, &[], seconds), tests)
        }

        /// Runs the script with nothing kept from before, nor for later.
        fn run_once(&self, script: &str, tests: &[&str]) -> (String, i32) {
            let ended = self.run(script, tests);
            let _ = std::fs::remove_dir_all(self.0.join(".hatchling"));
            ended
        }

        fn run(&self, script: &str, tests: &[&str]) -> (String, i32) {
            let mut child = Command::new("python3")
                .args(["-I", "-", "try-breaks"])
                .args(tests)
                .process_group(0)
                .env("TMPDIR", &self.0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(script.as_bytes()).unwrap();
            drop(stdin);
            let out = child.wait_with_output().unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            (said, out.status.code().unwrap())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn change(path: &str, old: &str, new: &str) -> Value {
        json!({ "path": path, "old": old, "new": new })
    }

    const TESTS: [&str; 2] = ["python3", "t.py"];

    /// What the folder at `path` holds, by name.
    fn names(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Each break is told by what the tests did with it, and the project is
    /// as it was. A break of the same size is seen though Python kept what
    /// it had compiled.
    #[test]
    fn each_break_is_told_by_what_the_tests_did() {
        let project = Project::new("each");
        let compiled = Command::new("python3")
            .args(["-c", "import a"])
            .current_dir(project.app())
            .status();
        assert!(compiled.unwrap().success());
        let before = std::fs::read_to_string(project.app().join("a.py")).unwrap();
        let (said, code) = project.tried(
            &[
                change("a.py", "n > 3", "n > 4"),
                change("a.py", "return 2", "return 3"),
                change("a.py", "return 2", "return ("),
                change("a.py", "n > 3", "[0 for _ in iter(int, 1)]"),
            ],
            60,
            &TESTS,
        );
        assert!(said.starts_with("Without a break the tests pass"), "{said}");
        for told in [
            "\n1. a.py: caught. The tests said last:\n",
            "AssertionError: four is big\n",
            "\n2. a.py: NOT CAUGHT.",
            "\n3. a.py: SHOWS NOTHING.",
            "\n4. a.py: caught, as the tests didn't end in ",
            "\n2 of 4 caught, 1 not caught, 1 showing nothing, 0 not tried",
        ] {
            assert!(said.contains(told), "{told}: {said}");
        }
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            std::fs::read_to_string(project.app().join("a.py")).unwrap(),
            before
        );
        assert_eq!(names(&project.0), ["app", "outside.py"], "no copy is left");
        let (said, code) = project.tried(&[change("a.py", "n > 3", "n > 2")], 60, &TESTS);
        assert!(said.contains("1 of 1 caught, 0 not"), "{said}");
        assert!(shows(&said), "{said}");
        assert_eq!(code, 0);
    }

    /// What got past the tests is tried again by itself when its file is
    /// broken next, before the others while it still gets past, and after them
    /// once it was caught.
    #[test]
    fn what_got_past_the_tests_is_tried_again() {
        let project = Project::new("again");
        let limit = change("a.py", "n > 3", "n > 4");
        let two = change("a.py", "return 2", "return 3");
        let (said, _) = project.again(&[limit.clone(), two.clone()], 60, &TESTS);
        assert!(said.contains("\n2. a.py: NOT CAUGHT."), "{said}");
        // Another project's, and another file's, are left for those.
        std::fs::create_dir(project.0.join("other")).unwrap();
        for file in ["a.py", "t.py"] {
            std::fs::copy(project.app().join(file), project.0.join("other").join(file)).unwrap();
        }
        let other = project.0.join("other");
        let (said, _) = project.again_in(
            other.to_str().unwrap(),
            std::slice::from_ref(&limit),
            60,
            &TESTS,
        );
        assert!(said.contains("\n1 of 1 caught, 0 not"), "{said}");
        project.put("app/b.py", "x = 1\n");
        let (said, _) = project.again(&[change("b.py", "1", "2")], 60, &TESTS);
        assert!(said.contains("\n0 of 1 caught, 1 not"), "{said}");
        assert!(!shows(&said), "{said}");
        // Its place in the file moved, and it's found.
        let code = project.app().join("a.py");
        let was = std::fs::read_to_string(&code).unwrap();
        project.put("app/a.py", &format!("# more\n{was}"));
        let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
        let before = "\n1. a.py, which got past the tests before: `return 3`: ";
        assert!(said.contains(&format!("{before}NOT CAUGHT.")), "{said}");
        assert!(said.contains("\n2. a.py: caught."), "{said}");
        // Named, it's tried once.
        project.put(
            "app/t.py",
            "import a\nassert a.big(4)\nassert a.two() == 2\n",
        );
        let (said, _) = project.again(&[two, limit.clone()], 60, &TESTS);
        assert!(said.contains("\n2 of 2 caught, 0 not"), "{said}");
        // Caught, it's still tried when the file is broken later.
        project.put("app/t.py", "import a\nassert a.big(4)\n");
        let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
        assert!(said.contains("\n1. a.py: caught."), "{said}");
        let after = before.replace("1.", "2.");
        assert!(said.contains(&format!("{after}NOT CAUGHT.")), "{said}");
        // One that names the project's own folder is led to the copy.
        let here = format!("HERE = '{}'\n", project.app().display());
        project.put("app/a.py", &format!("{was}{here}"));
        let named = change(
            "a.py",
            here.trim(),
            &here.trim().replace("/app'", "/app/x'"),
        );
        let (said, _) = project.again(&[named], 60, &TESTS);
        assert!(said.contains("\n0 of 2 caught, 2 not"), "{said}");
        let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
        assert!(said.contains("\n1 of 3 caught, 2 not"), "{said}");
    }

    /// One is known by its place: it's dropped once its code is gone, also
    /// when that code comes back, and two of the same line are two.
    #[test]
    fn what_is_tried_again_is_known_by_its_place() {
        let project = Project::new("again-place");
        let two = change("a.py", "return 2", "return 3");
        let limit = change("a.py", "n > 3", "n > 4");
        let (said, _) = project.again(&[two], 60, &TESTS);
        assert!(said.contains("\n0 of 1 caught, 1 not"), "{said}");
        let code = project.app().join("a.py");
        let was = std::fs::read_to_string(&code).unwrap();
        for now in [was.replace("return 2", "return 1 + 1"), was] {
            std::fs::write(&code, now).unwrap();
            let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
            assert!(said.contains("\n1 of 1 caught, 0 not"), "{said}");
        }
        project.put(
            "app/a.py",
            "def f(n):\n    return n + 1\n\ndef g(n):\n    return n + 1\n\nONE = 1\n",
        );
        project.put("app/t.py", "import a\nassert a.ONE == 1\n");
        let app = project.app();
        let files = [String::from("a.py::f"), String::from("a.py::g")];
        let picked = script(app.to_str().unwrap(), &[], &files, 60);
        let (said, _) = project.run(&picked, &TESTS);
        let missed = said.matches("NOT CAUGHT.").count();
        assert!((2..=5).contains(&missed), "{said}");
        let one = change("a.py", "ONE = 1", "ONE = 2");
        let (said, _) = project.again(&[one], 60, &TESTS);
        assert_eq!(said.matches("which got past").count(), missed, "{said}");
    }

    /// A break nobody can notice isn't tried for ever, no more than a few are
    /// tried again at a time, and what can't be read is as none kept.
    #[test]
    fn what_is_tried_again_has_an_end() {
        let project = Project::new("again-end");
        let two = change("a.py", "return 2", "return 3");
        let limit = change("a.py", "n > 3", "n > 4");
        for time in 1..=3 {
            let (said, _) = project.again(std::slice::from_ref(&two), 60, &TESTS);
            let given_up = said.contains("\n1 got past the tests 3 times now, and won't");
            assert_eq!(given_up, time == 3, "{time}: {said}");
        }
        let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
        assert!(said.contains("\n1 of 1 caught, 0 not"), "{said}");
        // The same line at two places is told apart by the lines before it.
        let many = (0..7).fold(String::new(), |code, n| {
            format!("{code}def f{n}():\n    return 2\n\n")
        });
        project.put(
            "app/a.py",
            &format!("def big(n):\n    return n > 3\n\n{many}"),
        );
        let breaks: Vec<Value> = (0..7)
            .map(|n| {
                let old = format!("f{n}():\n    return 2\n");
                change("a.py", &old, &old.replace('2', "3"))
            })
            .collect();
        let (said, _) = project.again(&breaks, 60, &TESTS);
        assert!(said.contains("\n0 of 7 caught, 7 not"), "{said}");
        let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
        assert!(said.contains("\n1 of 6 caught, 5 not"), "{said}");
        let kept = project.0.join(".hatchling/breaks-that-got-past.json");
        for text in ["[", "1", r#"[1, {"folder": "x", "past": 1}, {"past": 1}]"#] {
            std::fs::write(&kept, text).unwrap();
            let (said, _) = project.again(std::slice::from_ref(&limit), 60, &TESTS);
            assert!(said.contains("\n1 of 1 caught, 0 not"), "{text}: {said}");
            assert_eq!(std::fs::read_to_string(&kept).unwrap(), "[]");
        }
        assert_eq!(names(kept.parent().unwrap()), ["breaks-that-got-past.json"]);
        // Where it can't be kept, that's said.
        std::fs::remove_dir_all(kept.parent().unwrap()).unwrap();
        project.put(".hatchling", "");
        let (said, code) = project.again(std::slice::from_ref(breaks.first().unwrap()), 60, &TESTS);
        assert!(
            said.contains("\nThe breaks that got past couldn't be kept"),
            "{said}"
        );
        assert_eq!(code, 0, "{said}");
    }

    /// A test here can't see what only another machine does, and that's told
    /// of a break it missed in code that asks which one it's on.
    #[test]
    fn code_that_asks_for_the_machine_is_told() {
        let project = Project::new("machine");
        project.put(
            "app/a.py",
            "import os, platform

def held():
    def asked():
        return os.environ['A']
    if platform.machine() == 'none':
        return asked()
    return 1

def two():
    return 2

GOES = os.name
",
        );
        project.put("app/t.py", "import a\nassert a.held() == 1\n");
        let breaks = [
            change("a.py", "os.environ['A']", "'A'"),
            change("a.py", "'none'", "'other'"),
            change("a.py", "return 2", "return 3"),
            change("a.py", "GOES = os.name", "GOES = 1"),
            change("a.py", "return 1", "return 0"),
        ];
        let (said, _) = project.tried(&breaks, 60, &TESTS);
        assert_eq!(said.matches("That code asks for").count(), 2, "{said}");
        for (number, asked) in [(1, "os.environ"), (2, "os.environ, platform.machine")] {
            let missed = format!("\n{number}. a.py: NOT CAUGHT");
            let (_, rest) = said.split_once(&missed).unwrap();
            let told = format!("That code asks for {asked}, so a test here");
            let (between, _) = rest.split_once(&told).unwrap();
            assert!(!between.contains("NOT CAUGHT"), "{said}");
        }
    }

    /// What's sent is the script without its comments, and leaves breaks a
    /// good part of what a command may be given.
    #[test]
    fn the_script_is_sent_lean() {
        let lean = lean();
        assert!(lean.contains("\n\ttotal = 0\n"), "{lean}");
        assert!(lean.contains("\n\t\treturn None\n"), "{lean}");
        assert!(!lean.lines().any(|line| line.trim_start().starts_with('#')));
        assert!(lean.len() + 8 * 1024 < hatchling_core::room::STDIN_BYTES);
    }

    /// What can't be used is told of all at once, and nothing is tried.
    #[test]
    fn breaks_that_cant_be_used_are_told_before_any_is_tried() {
        let project = Project::new("unusable");
        let outside = project.0.join("outside.py");
        std::os::unix::fs::symlink(&outside, project.app().join("link.py")).unwrap();
        let outside = outside.to_str().unwrap();
        std::fs::write(project.app().join("b.bin"), [0xff, 0xfe]).unwrap();
        let (said, code) = project.tried(
            &[
                change("a.py", "n > 3", "n > 4"),
                change("no.py", "x", "y"),
                change(outside, "x", "y"),
                change("link.py", "x", "y"),
                change("b.bin", "x", "y"),
                change("a.py", "return", "y"),
                change("a.py", "", "y"),
                change("a.py", "n > 3", "n > 3"),
            ],
            60,
            &["touch", "../../../ran"],
        );
        assert_eq!(
            said,
            format!(
                "Nothing was tried. These can't be used:\n2. no.py: no such text file in the folder.\n3. {outside}: no such text file in the folder.\n4. link.py: no such text file in the folder.\n5. b.bin: no such text file in the folder.\n6. a.py: 'old' is in it 2 times, not once.\n7. a.py: 'old' is in it 0 times, not once.\n8. a.py: 'new' is the same as 'old'.\n"
            )
        );
        assert_eq!(code, 2);
        assert_eq!(names(&project.0), ["app", "outside.py"]);
    }

    /// Tests that fail as they are show nothing, and what there's no time
    /// for is said not to have been tried.
    #[test]
    fn what_shows_nothing_is_not_told_as_caught() {
        let project = Project::new("nothing");
        let one = [change("a.py", "n > 3", "n > 4")];
        for (tests, seconds, told, ended) in [
            (
                &["sh", "-c", "echo no; exit 3"][..],
                60,
                "they ended with 3. No break was tried.\nno\n",
                2,
            ),
            // As the kernel ends one for a call the Room's profile lacks.
            (
                &["sh", "-c", "kill -31 $$"],
                60,
                "they ended with -31, most likely for asking the system for something this computer doesn't allow, so again they'd end the same way. No break was tried.",
                2,
            ),
            (&["sleep", "9"], 1, "they didn't end in time.", 2),
            (&["./none"], 60, "The tests' command didn't start", 2),
            (
                &["sleep", "0.9"],
                3,
                "0 of 1 caught, 0 not caught, 0 showing nothing, 1 not tried",
                2,
            ),
            // One that takes longer with a break in it, and has no time to.
            (
                &["sh", "-c", "grep -q 'n > 3' a.py || sleep 9"],
                8,
                "0 of 1 caught, 0 not caught, 0 showing nothing, 1 not tried",
                2,
            ),
            // One caught, and no time to see that they pass without it: the
            // second time they pass, they take longer.
            (
                &[
                    "sh",
                    "-c",
                    "grep -q 'n > 3' a.py || exit 1; ls ../../../ran && sleep 9; touch ../../../ran",
                ],
                8,
                "There was no time to see that the tests still pass without a break.\n1 of 1 caught",
                0,
            ),
            // What it leaves behind makes it fail, and not the break.
            (
                &["sh", "-c", "mkdir ../../../left"],
                60,
                "NONE OF THIS COUNTS: without any break the tests now fail too",
                2,
            ),
            // What it leaves in the folder for passing things goes with it.
            (
                &["sh", "-c", "mkdir $TMPDIR/left"],
                60,
                "0 of 1 caught, 1 not caught",
                0,
            ),
            // Nor does what they made unwritable stay.
            (
                &["sh", "-c", "mkdir -p b/c && chmod 500 b"],
                60,
                "0 of 1 caught, 1 not caught",
                0,
            ),
        ] {
            let (said, code) = project.tried(&one, seconds, tests);
            assert!(said.contains(told), "{told}: {said}");
            assert_eq!(code, ended, "{told}");
        }
        std::fs::remove_dir(project.0.join("left")).unwrap();
        std::fs::remove_file(project.0.join("ran")).unwrap();
        assert_eq!(names(&project.0), ["app", "outside.py"]);
        for (name, text, broken) in [("a.sh", "true\n", "if"), ("a.json", "[true]\n", "[")] {
            project.put(&format!("app/{name}"), text);
            let script = [change(name, "true", broken)];
            let (said, _) = project.tried(&script, 60, &["sh", "-c", "bash a.sh"]);
            assert!(
                said.contains(&format!("1. {name}: SHOWS NOTHING.")),
                "{said}"
            );
        }
        // One that can't be read as it is says nothing of the break.
        project.put("app/a.json", "// true\n");
        let odd = [change("a.json", "true", "no")];
        let (said, _) = project.tried(&odd, 60, &["grep", "-q", "true", "a.json"]);
        assert!(said.contains("1. a.json: caught. "), "{said}");
    }

    /// A line whose last program hides that a test failed still fails, and a
    /// command that hides it itself is said to.
    #[test]
    fn a_command_that_hides_a_failure_is_no_pass() {
        let project = Project::new("hides");
        let one = [change("a.py", "n > 3", "n > 4")];
        for shell in [["bash", "-c"], ["sh", "-c"], ["bash", "-lc"]] {
            let line = [shell[0], shell[1], "python3 t.py 2>&1 | tail -20"];
            let (said, _) = project.tried(&one, 60, &line);
            assert!(said.contains("1. a.py: caught. "), "{shell:?}: {said}");
        }
        let (said, _) = project.tried(&one, 60, &["bash", "-c", "python3 t.py 2>&1; true"]);
        assert!(
            said.contains("1. a.py: NOT CAUGHT. The tests pass with it. They said last:\n"),
            "{said}"
        );
        assert!(
            said.contains("AssertionError: four is big\nThey pass with the whole file taken away too. So the command ends with 0"),
            "{said}"
        );
    }

    /// A command that ends with 0 whatever its tests do is refused before
    /// anything is copied (#829). A pipe's end counts, as the script gives a
    /// shell's line `pipefail`.
    #[test]
    fn a_command_that_cant_fail_is_refused() {
        use crate::tools::tests::room_broker;

        let going = || RoomResult::Running {
            job: String::from("j-1"),
            ran_ms: 60_000,
        };
        let (agent, serve) = room_broker(vec![going(), going()]);
        let running = Running::new();
        let tool = TryBreaksTool::new(&agent, &running);
        let run = |command: Value| {
            tool.execute(json!({
                "folder": "tests",
                "command": command,
                "breaks": [{ "path": "tests/a.js", "old": "a", "new": "b" }],
            }))
        };
        for command in [
            json!(["sh", "-c", "python3 t.py; echo done"]),
            json!(["sh", "-c", "node --test || true"]),
            // The script gives it to no shell behind another word.
            json!(["timeout", "60", "bash", "-c", "node --test | tail"]),
        ] {
            let refused = format!("{:?}", run(command).unwrap_err());
            assert!(
                refused.contains("every break would look missed"),
                "{refused}"
            );
        }
        assert!(run(json!(["bash", "-lc", "node --test | tail"])).is_ok());
        assert!(run(json!(["node", "--test"])).is_ok());
        assert_eq!(serve.join().unwrap().len(), 2);
    }

    /// Tests that name the project by its whole path test the copy with the
    /// break all the same, and write there.
    #[test]
    fn a_whole_path_leads_to_the_copy() {
        let project = Project::new("whole");
        let app = project.app();
        let at = app.to_str().unwrap();
        let text = format!(
            "import sys\nsys.path[0] = '{at}'\nopen('{at}/made', 'w')\nopen('{at}-2', 'a')\nimport a\nassert a.big(4)\n"
        );
        project.put("app/t.py", &text);
        std::os::unix::fs::symlink(app.join("a.py"), app.join("same.py")).unwrap();
        let before = names(&app);
        let breaks = [
            change(&format!("{at}/a.py"), "n > 3", "n > 4"),
            change("same.py", "n > 3", "n > 5"),
        ];
        let (said, _) = project.tried(&breaks, 60, &["python3", &format!("{at}/t.py")]);
        assert!(said.contains("\n1. a.py: caught. "), "{said}");
        assert!(said.contains("\n2 of 2 caught, "), "{said}");
        // A break may name it too, and leads nowhere else.
        let named = [change(
            "t.py",
            &format!("'{at}/made'"),
            &format!("'{at}/no/made'"),
        )];
        let (said, _) = project.tried(&named, 60, &["python3", "t.py"]);
        assert!(said.contains("/work/app/no/made"), "{said}");
        assert_eq!(names(&app), before);
        assert_eq!(names(&project.0), ["app", "app-2", "outside.py"]);
    }

    /// Tests that get to the project's own files another way are said to,
    /// once for a file, and those that use the copy's aren't.
    #[test]
    fn tests_that_never_use_the_file_are_told() {
        let project = Project::new("round");
        let line = format!("cd {} && python3 app/t.py", project.0.display());
        let breaks = [
            change("a.py", "n > 3", "n > 4"),
            change("a.py", "return 2", "return 3"),
        ];
        let away = "They pass with the whole file taken away too.";
        let (said, code) = project.tried(&breaks, 60, &["sh", "-c", &line]);
        assert_eq!(said.matches("NOT CAUGHT").count(), 2, "{said}");
        assert_eq!(said.matches(away).count(), 2, "{said}");
        assert_eq!(code, 0);
        let (said, _) = project.tried(&breaks[1..], 60, &TESTS);
        assert!(
            said.contains("NOT CAUGHT") && !said.contains(away),
            "{said}"
        );
        // That look isn't taken when it would leave too little for the rest.
        let (said, _) = project.tried(&breaks[1..], 9, &["sh", "-c", &line]);
        assert!(
            said.contains("NOT CAUGHT") && !said.contains(away),
            "{said}"
        );
    }

    /// The script finds breaks in Python itself: of each kind, in each
    /// function, the most telling first.
    #[test]
    fn breaks_are_picked_in_python() {
        let project = Project::new("picked");
        project.put(
            "app/pay.py",
            "\"\"\"é: a < b\"\"\"\nimport sys\n\nclass Refused(Exception):\n    pass\n\ndef pay(balance, cents, day):\n    # é <\n    if 'é' and day + cents > 50:\n        raise Refused(\n            cents)\n    if cents > balance:\n        raise Refused\n    return balance - cents\n\ndef kind(a, b):\n    assert a < 9\n    if a:\n        return f'{a + b}'\n    return b not  in (1, 2) or a is not b\n\nif __name__ == '__main__':\n    sys.exit(3)\n",
        );
        project.put(
            "app/t.py",
            "from pay import *\nassert pay(9, 4, 1) == 5\nassert pay(60, 49, 1) == 11\ntry:\n    pay(9, 20, 0)\n    assert 0\nexcept Refused:\n    pass\n",
        );
        let (said, code) = project.picked(&["pay.py"], &TESTS);
        for told in [
            "10 of the 14 breaks found are tried.",
            "\n1. pay.py, line 9: `if 'é' and day + cents > 50:` made `if 'é' and day + cents >= 50:`: caught",
            "\n2. pay.py, line 20: `return b not in (1, 2) or a is not b` made `return b not in (1, 2) and a is not b`: NOT CAUGHT",
            "\n3. pay.py, line 12: `if cents > balance:` made `if cents >= balance:`: NOT CAUGHT",
            "made `return b in (1, 2) or a is not b`: NOT CAUGHT",
            "\n5. pay.py, line 10: `raise Refused( cents)` made `pass`: NOT CAUGHT",
            "made `return b not in (1, 2) or a is b`: NOT CAUGHT",
            "`raise Refused` made `pass`: caught",
            "`return b not in (1, 2) or a is not b` made `return None`: NOT CAUGHT",
        ] {
            assert!(said.contains(told), "{told}: {said}");
        }
        assert_eq!(code, 0);
        let (said, _) = project.picked(&["pay.py::kind"], &TESTS);
        assert!(
            said.contains("line 18: `if a:` made `if not (a):`"),
            "{said}"
        );
        assert!(said.contains("0 of 6 caught, 6 not caught"), "{said}");
        let whole = format!("{}/pay.py::pay", project.app().display());
        let (said, _) = project.picked(&[whole.as_str()], &TESTS);
        assert!(
            said.contains("line 9: `if 'é' and day + cents > 50:` made `if 'é' or day"),
            "{said}"
        );
        assert!(
            said.contains("made `if 'é' and day - cents > 50:`"),
            "{said}"
        );
        assert!(
            said.contains("`return balance - cents` made `return balance + cents`: caught"),
            "{said}"
        );
        assert!(!said.contains("line 18"), "{said}");
    }

    /// Code with each kind of break, and with some no test could notice.
    const OPS: &str = r"import sys
from typing import TYPE_CHECKING

Z = 1 < 2
if TYPE_CHECKING:
    X = 1 < 2
if sys.version_info >= (3, 1):
    Y = 1 < 2

class Shelf:
    async def first(self, a):
        return 2 if a else 3
    def two(self):
        return 2

def limits(a, b):
    a <= b
    a >= b
    a < b
    a > b
    a < b < 3

def turns(a, b):
    a == b
    a != b
    a in b
    a not in b
    a is b
    a is not b
    a + b
    a - b

def quiet(a, b):
    d = 'x' + a + b
    e = [1] + b
    f = (a  # day or night
         or b)
    raise NotImplementedError

def picks(a, b):
    if a < 0:
        a = 0
    elif a > 9:
        a = 9
    c = a if a > b else b
    if a != b: a = b

def where(a, order):
    if sys.platform == 'win32':
        a < 1
    else:
        a < 2
    if order.platform == 'ios':
        a < 3
    if a.startswith('#'):
        a = 4

def more(a, b, c):
    if a < b:
        a = c
    if a < 5:
        a = 5
    else:
        c = 1
    if a > 6:
        a = 6
        b = 1

def long(a, b):
    d = {'one': 1, 'two': 2, 'three': 3, 'four': 4, 'five': 5, 'six': 6, 'seven': 7, 'eight': 8, 'nine': 9, 'ten': 10, 'eleven': 11, 'twelve': a + b}

if __name__ == '__main__':
    sys.exit(len(sys.argv) < 2)
";

    /// Each kind of break is what it says, and those no test could notice
    /// aren't picked.
    #[test]
    fn each_kind_of_break_is_picked() {
        let project = Project::new("kinds");
        project.put("app/ops.py", OPS);
        project.put("app/mark.py", "\u{feff}A = 1 < 2\n");
        project.put("app/t.py", "import mark, ops\n");
        let says = |files: &[&str], every: &[&str]| {
            let (said, _) = project.picked(files, &TESTS);
            for told in every {
                assert!(said.contains(told), "{told}: {said}");
            }
            let count = format!("0 of {} caught", every.len());
            assert!(said.contains(&count), "{count}: {said}");
        };
        says(
            &["ops.py::limits"],
            &[
                ", line 17: `a <= b` made `a < b`:",
                ", line 18: `a >= b` made `a > b`:",
                ", line 19: `a < b` made `a <= b`:",
                ", line 20: `a > b` made `a >= b`:",
                ", line 21: `a < b < 3` made `a <= b < 3`:",
            ],
        );
        says(
            &["ops.py::turns"],
            &[
                "`a == b` made `a != b`:",
                "`a != b` made `a == b`:",
                "`a in b` made `a not in b`:",
                "`a not in b` made `a in b`:",
                "`a is b` made `a is not b`:",
                "`a is not b` made `a is b`:",
                "`a + b` made `a - b`:",
                "`a - b` made `a + b`:",
            ],
        );
        says(
            &["ops.py::more"],
            &[
                "`if a < b:` made `if a <= b:`:",
                "`if a < 5:` made `if a <= 5:`:",
                "`if a > 6:` made `if a >= 6:`:",
            ],
        );
        says(
            &[
                "ops.py::Shelf",
                "ops.py::Shelf.first",
                "ops.py::Shelf::first",
            ],
            &[
                "`return 2 if a else 3` made `return 2 if not (a) else 3`:",
                "`return 2 if a else 3` made `return None`:",
            ],
        );
        // One that only picks is turned whole: at its limit both give the same.
        says(
            &["ops.py::picks"],
            &[
                "`if a < 0:` made `if not (a < 0):`:",
                "`elif a > 9:` made `elif not (a > 9):`:",
                "`c = a if a > b else b` made `c = a if not (a > b) else b`:",
                "`if a != b: a = b` made `if a == b: a = b`:",
            ],
        );
        says(
            &["ops.py::where"],
            &[
                "`a < 2` made `a <= 2`:",
                "`if order.platform == 'ios':` made",
                "`a < 3` made `a <= 3`:",
                "`if a.startswith('#'):` made `if not (a.startswith('#')):`:",
            ],
        );
        says(&["ops.py::long"], &["'eleven': 11, 'twelve': a - b}`:"]);
        says(&["mark.py"], &["A = 1 < 2` made `"]);
        let (said, _) = project.picked(&["ops.py::quiet"], &TESTS);
        assert!(
            said.starts_with("Nothing was tried: no comparison"),
            "{said}"
        );
        let (said, _) = project.picked(&["ops.py"], &TESTS);
        assert!(
            said.contains("10 of the 28 breaks found are tried. For others, name one function")
                && said.contains("\n0 of 10 caught"),
            "{said}"
        );
        assert!(
            said.contains("\n8. ops.py, line 4: `Z = 1 < 2` made `Z = 1 <= 2`:"),
            "{said}"
        );
        let (said, _) = project.picked(&["ops.py::limits", "ops.py::turns"], &TESTS);
        assert!(
            said.contains(
                "10 of the 13 breaks found are tried. For others, name the breaks yourself"
            ),
            "{said}"
        );
    }

    /// Files for which no break can be picked are told of at once.
    #[test]
    fn files_that_cant_be_broken_are_told() {
        let project = Project::new("unpicked");
        project.put("app/b.js", "1 < 2\n");
        project.put("app/c.py", "def (\n");
        project.put("app/d.py", "X = 1\n");
        let (said, code) = project.picked(
            &["a.py::no", "b.js", "c.py", "no.py", "../outside.py", "a.py"],
            &["touch", "../../../ran"],
        );
        assert_eq!(
            said,
            "Nothing was tried. These can't be used:\na.py: there's no function or class no in it.\nb.js: no such file of Python in the folder. For another language, name the breaks yourself.\nc.py: Python can't read it.\nno.py: no such file of Python in the folder. For another language, name the breaks yourself.\n../outside.py: no such file of Python in the folder. For another language, name the breaks yourself.\n"
        );
        assert_eq!(code, 2);
        let (said, code) = project.picked(&["d.py"], &TESTS);
        assert!(
            said.starts_with("Nothing was tried: no comparison"),
            "{said}"
        );
        assert_eq!(code, 2);
        assert_eq!(names(&project.0), ["app", "outside.py"]);
    }

    /// What is a test by its name, and what isn't.
    #[test]
    fn a_test_is_known_by_its_name() {
        for path in [
            "test_a.py",
            "tests/a_test.py",
            "src/a.spec.ts",
            "test/limits.js",
            "src/__tests__/a.mjs",
        ] {
            assert!(is_test(path), "{path}");
        }
        for path in [
            "a.py",
            "tests/conftest.py",
            "openapi-spec.js",
            "test_all.sh",
            "tests/test_a.md",
            "latest/a.js",
            "contest.py",
        ] {
            assert!(!is_test(path), "{path}");
        }
        for (path, name) in [
            ("/workspace/test/app.js", "app.js"),
            ("/workspace/tests/app.js", "/workspace/tests/app.js"),
            ("test/app.js", "test/app.js"),
        ] {
            assert_eq!(within("/workspace/test/", path), name);
        }
    }

    /// The copies of a script that was stopped are taken away by the next
    /// one, and those of one that goes on aren't.
    #[test]
    fn what_a_stopped_one_left_is_taken_away() {
        let project = Project::new("stopped");
        let mut going = Command::new("sleep")
            .args(["60"])
            .arg0("try-breaks")
            .spawn()
            .unwrap();
        // A process that has ended, and one that's something else.
        let mut over = Command::new("true").spawn().unwrap();
        over.wait().unwrap();
        for owner in [going.id(), over.id(), std::process::id()] {
            std::fs::create_dir_all(project.0.join(format!("breaks-{owner}-a/clean"))).unwrap();
        }
        std::fs::create_dir_all(project.0.join("breaks-mine")).unwrap();
        let (said, _) = project.tried(&[change("a.py", "n > 3", "n > 4")], 60, &TESTS);
        assert!(said.contains("1 of 1 caught"), "{said}");
        let left = names(&project.0);
        let kept = format!("breaks-{}-a", going.id());
        going.kill().unwrap();
        going.wait().unwrap();
        assert_eq!(left, ["app", kept.as_str(), "breaks-mine", "outside.py"]);
    }

    /// A folder that can't be copied is said to be too large, and one that
    /// holds the copies' own place is refused.
    #[test]
    fn a_folder_that_cant_be_copied_is_refused() {
        let project = Project::new("large");
        let file = std::fs::File::create(project.app().join("large")).unwrap();
        let one = [change("a.py", "n > 3", "n > 4")];
        for (size, told) in [
            (151 * 1024 * 1024, "The folder is too large to copy"),
            (1, "1 of 1 caught"),
        ] {
            file.set_len(size).unwrap();
            let (said, _) = project.tried(&one, 60, &TESTS);
            assert!(said.contains(told), "{told}: {said}");
        }
        let at = project.0.to_str().unwrap();
        for (folder, told) in [
            (at, "Name the project's own folder"),
            ("/nowhere", "There is no such folder."),
        ] {
            let (said, code) = project.tried_in(folder, &one, 60, &TESTS);
            assert!(said.contains(told), "{told}: {said}");
            assert_eq!(code, 2);
        }
        assert_eq!(names(&project.0), ["app", "outside.py"]);
    }

    /// What the tests leave going is ended before the next break is tried.
    #[test]
    fn what_the_tests_leave_going_is_ended() {
        let project = Project::new("going");
        let line = "(sleep 1; touch ../../../late) & true";
        let (said, _) = project.tried(
            &[change("a.py", "return 2", "return 3")],
            60,
            &["sh", "-c", line],
        );
        assert!(said.contains("1. a.py: NOT CAUGHT."), "{said}");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(names(&project.0), ["app", "outside.py"]);
    }

    /// Breaks are tried on copies, so tests that came out both ways around
    /// it did so on the same files (#1381).
    #[test]
    fn trying_breaks_leaves_the_files_as_they_are() {
        use crate::tools::tests::{room_broker, room_text};

        let ended = |job: &str, exit, said| RoomResult::Ended {
            job: job.to_owned(),
            exit: Some(exit),
            signal: None,
            stopped: None,
            ran_ms: 9,
            stdout: room_text(said),
            stderr: room_text(""),
        };
        let (agent, serve) = room_broker(vec![ended("j-0", 0, "1 of 1 caught.")]);
        let running = Running::new();
        let check = |exit, said| {
            let command = crate::flaky::Command {
                argv: ["python3", "-m", "unittest"].map(String::from).to_vec(),
                dir: None,
                stdin: None,
            };
            running.unrun.flaky.started("j-9", command);
            running.unrun.flaky.saw(&ended("j-9", exit, said))
        };
        assert_eq!(check(1, "Ran 1 test in 0.1s\n\nFAILED (failures=1)"), None);
        let tried = TryBreaksTool::new(&agent, &running).execute(json!({
            "folder": "tests",
            "command": ["python3", "-m", "unittest"],
            "breaks": [{ "path": "a.py", "old": "a", "new": "b" }],
        }));
        assert!(tried.is_ok(), "{tried:?}");
        assert!(check(0, "Ran 1 test in 0.1s\n\nOK").is_some());
        assert_eq!(serve.join().unwrap().len(), 1);
    }

    /// A try that may have started counts by how it ended, like one that did.
    #[test]
    fn a_try_that_may_have_started_is_asked_after() {
        use crate::tools::tests::{room_broker, room_text};

        for (said, told) in [("1 of 1 caught", false), ("0 of 1 caught", true)] {
            let halfway = RoomResult::Failed {
                reason: String::from("it may have started"),
                job: Some(String::from("j-3")),
            };
            let (agent, serve) = room_broker(vec![halfway]);
            let running = Running::new();
            running.unrun.changed("test_a.py");
            let tried = TryBreaksTool::new(&agent, &running).execute(json!({
                "folder": "tests",
                "command": ["python3", "t.py"],
                "breaks": [{ "path": "a.py", "old": "a", "new": "b" }],
            }));
            assert!(tried.is_ok(), "{tried:?}");
            assert_eq!(running.unrun.told(), None, "it may be going on");
            let ended = RoomResult::Ended {
                job: String::from("j-3"),
                exit: Some(0),
                signal: None,
                stopped: None,
                ran_ms: 9,
                stdout: room_text(said),
                stderr: room_text(""),
            };
            job_answer(&running, None, Ok(ended));
            assert_eq!(running.unrun.told().is_some(), told, "{said}");
            assert_eq!(serve.join().unwrap().len(), 1);
        }
    }

    /// The tool has the Room run the script on the agent's breaks, as one
    /// command that names the tests, and refuses what it can't use.
    #[test]
    fn the_tool_runs_the_script_in_the_room() {
        use crate::tools::tests::{room_broker, room_text};
        use hatchling_core::SessionRequest;

        let going = || RoomResult::Running {
            job: String::from("j-1"),
            ran_ms: 60_000,
        };
        let refused = RoomResult::Refused {
            reason: String::from("not now"),
        };
        let none = RoomResult::Ended {
            job: String::from("j-0"),
            exit: Some(2),
            signal: None,
            stopped: None,
            ran_ms: 9,
            stdout: room_text("Nothing was tried."),
            stderr: room_text(""),
        };
        let (agent, serve) = room_broker(vec![refused, none, going()]);
        let running = Running::new();
        let tool = TryBreaksTool::new(&agent, &running);
        let given = json!({
            "folder": "tests",
            "command": ["python3", "t.py"],
            "breaks": [{ "path": "tests/a.js", "old": "\"a\"\n", "new": "\\" }],
            "takes_seconds": 9,
        });
        running.unrun.changed("test_a.py");
        assert!(matches!(
            tool.execute(given.clone()),
            Ok(ToolOutput::Err(_))
        ));
        assert!(running.unrun.told().unwrap().contains("tests in test_a.py"));
        // One that tried no break saw no test fail.
        running.unrun.changed("test_a.py");
        assert!(tool.execute(given.clone()).is_ok());
        assert!(running.unrun.told().unwrap().contains("tests in test_a.py"));
        running.unrun.changed("test_a.py");
        let Ok(ToolOutput::Ok(told)) = tool.execute(given.clone()) else {
            unreachable!("it goes on");
        };
        assert!(told.to_string().contains("overdue"), "{told}");
        assert_eq!(running.unrun.told(), None, "it was started");
        for (key, wrong) in [
            ("command", json!([])),
            ("folder", Value::Null),
            ("breaks", json!([])),
            ("breaks", Value::Null),
            ("files", json!(["tests/a.py"])),
            ("breaks", json!([{ "path": "a.py", "old": "x" }])),
            ("breaks", json!([change("app/test_a.py", "a", "b")])),
            ("breaks", json!(vec![change("a", "b", "c"); 11])),
            ("breaks", json!([change("a", &"b".repeat(32 * 1024), "c")])),
        ] {
            let mut bad = given.clone();
            bad.as_object_mut().unwrap().insert(key.to_owned(), wrong);
            assert!(tool.execute(bad).is_err(), "{key}");
        }
        for (files, usable) in [
            (json!(["tests/a.py", "tests/b.py::two"]), true),
            (json!(["tests/a.py", "tests/test_a.py::two"]), false),
            (json!(["a.py", 1]), false),
            (json!("a.py"), false),
            (json!([]), false),
            (json!(vec!["a.py"; 11]), false),
        ] {
            for breaks in [json!(null), json!([])] {
                let asked = json!({ "breaks": breaks, "files": files });
                let found = what_to_break("tests", &asked);
                assert_eq!(found.is_ok(), usable, "{found:?}");
            }
        }
        let picked = script("app", &[], &[String::from("a.py")], 9);
        assert!(picked.ends_with(",[],9,[\\\"a.py\\\"]]\"))\n"), "{picked}");
        let meant = tool.meant(&json!({ "command": "python3 t.py" })).unwrap();
        assert_eq!(meant, json!({ "command": ["bash", "-c", "python3 t.py"] }));
        drop(agent);
        let asked = serve.join().unwrap();
        let Some(SessionRequest::Room(RoomOp::Run {
            argv,
            dir,
            stdin,
            wait_secs,
            limit_secs,
        })) = asked.last()
        else {
            unreachable!("it ran a command");
        };
        assert_eq!(
            argv,
            &["python3", "-I", "-", "try-breaks", "python3", "t.py"]
        );
        assert_eq!((dir, *wait_secs, *limit_secs), (&None, Some(60), Some(600)));
        let stdin = stdin.as_deref().unwrap();
        assert!(stdin.starts_with("\"\"\"Shows whether tests notice"));
        assert!(
            stdin.contains("\nmain(*json.loads(\"[\\\"tests\\\",[{"),
            "{stdin}"
        );
        assert!(stdin.ends_with(",580,[]]\"))\n"), "{stdin}");
    }
}
