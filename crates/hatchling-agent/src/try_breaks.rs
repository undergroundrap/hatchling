//! Whether tests notice when the code is broken (#922).
//!
//! A test can look right and pass whatever the code does. The agent names a
//! few small breaks of the code, and a script tries each: it copies the
//! project within the Room, runs the tests on a copy as it is, and then on
//! one with each break in it. It's an ordinary command to the broker, and
//! the project itself is never changed.

use std::os::unix::net::UnixStream;

use hatchling_core::RoomOp;
use hatchling_loop::{Error as LoopError, Tool, ToolOutput};
use serde_json::{Value, json};

use crate::room::Running;
use crate::tools::{command_of, job_answer, optional_seconds, optional_string};

/// The script the Room's Python runs.
const SCRIPT: &str = include_str!("try_breaks.py");

/// The most breaks tried at once.
const MOST: usize = 10;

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

/// What the script reads: itself, and the line that starts it. A JSON string
/// is one of Python's too.
fn script(folder: &str, breaks: &[Value], seconds: u32) -> String {
    let given = json!([folder, breaks, seconds]).to_string();
    format!(
        "{SCRIPT}\n\nimport json\n\nmain(*json.loads({}))\n",
        json!(given)
    )
}

/// The breaks in `arguments`, each with a file, what to take out and what to
/// put there.
fn breaks_of(arguments: &Value) -> Option<Vec<Value>> {
    let breaks = arguments.get("breaks")?.as_array()?;
    let whole = |one: &Value| {
        let text = |key| one.get(key).and_then(Value::as_str);
        Some(json!({ "path": text("path")?, "old": text("old")?, "new": text("new")? }))
    };
    let breaks = breaks.iter().map(whole).collect::<Option<Vec<_>>>()?;
    (1..=MOST).contains(&breaks.len()).then_some(breaks)
}

impl Tool for TryBreaksTool<'_> {
    fn name(&self) -> &'static str {
        "try_breaks"
    }

    fn description(&self) -> &'static str {
        "Find out whether your tests can fail. A test that passes whatever the code does shows nothing. Name the command that runs the tests you wrote, and a few small breaks of the code they are for: take out the line a test is about, turn a comparison round, move a limit by one, return early. Each break is put into a copy of the folder, and the tests are run there; your files are not changed. You are told for each whether the tests caught it. One that is not caught means that no test checks that line: fix the test and try the same break again. Read what the tests said last: a break counts only if they failed for what it broke, not for a missing name or a wrong import."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "folder": {
                    "type": "string",
                    "description": "The project's folder, with the code and its tests, for example \"/workspace/app\". It is copied, at most 200 MB, and the command starts in it."
                },
                "command": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "The program that runs the tests and its arguments, one string each, for example [\"python3\", \"-m\", \"unittest\", \"test_app\"]. Use paths inside the folder, not whole ones."
                },
                "breaks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "The file with the code, by its path in the folder." },
                            "old": { "type": "string", "description": "The text to take out, exactly as it is in the file, where it must occur once." },
                            "new": { "type": "string", "description": "What to put there: the code, broken, that can still run." }
                        },
                        "required": ["path", "old", "new"],
                        "additionalProperties": false
                    },
                    "description": "The breaks, 1 to 10. Each is tried by itself."
                },
                "takes_seconds": {
                    "type": "integer",
                    "description": "How long you think all of it takes: the tests run once for each break, and once more."
                }
            },
            "required": ["folder", "command", "breaks"],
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
        let breaks = breaks_of(&arguments).ok_or_else(|| {
            failed("'breaks' must be a list of 1 to 10, each with 'path', 'old' and 'new'")
        })?;
        let takes = optional_seconds(self.name(), &arguments, "takes_seconds")?;
        let stdin = script(&folder, &breaks, OWN_LIMIT);
        if stdin.len() > hatchling_core::room::STDIN_BYTES {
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
        if self.running.started(&argv, &result) {
            self.running.unrun.tried();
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
            let folder = self.app();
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
            let script = script(folder.to_str().unwrap(), breaks, seconds);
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
            "\n4. a.py: caught, as the tests didn't end.",
            "\n2 of 4 caught, 1 not caught, 1 showing nothing, 0 not tried",
        ] {
            assert!(said.contains(told), "{told}: {said}");
        }
        assert_eq!(code, 1);
        assert_eq!(
            std::fs::read_to_string(project.app().join("a.py")).unwrap(),
            before
        );
        assert_eq!(names(&project.0), ["app", "outside.py"], "no copy is left");
        let (said, code) = project.tried(&[change("a.py", "n > 3", "n > 2")], 60, &TESTS);
        assert!(said.contains("1 of 1 caught, 0 not"), "{said}");
        assert_eq!(code, 0);
    }

    /// What can't be used is told of all at once, and nothing is tried.
    #[test]
    fn breaks_that_cant_be_used_are_told_before_any_is_tried() {
        let project = Project::new("unusable");
        std::os::unix::fs::symlink("../outside.py", project.app().join("link.py")).unwrap();
        std::fs::write(project.app().join("b.bin"), [0xff, 0xfe]).unwrap();
        let (said, code) = project.tried(
            &[
                change("a.py", "n > 3", "n > 4"),
                change("no.py", "x", "y"),
                change("../outside.py", "x", "y"),
                change("link.py", "x", "y"),
                change("b.bin", "x", "y"),
                change("a.py", "return", "y"),
                change("a.py", "", "y"),
                change("a.py", "n > 3", "n > 3"),
            ],
            60,
            &["touch", "../../ran"],
        );
        assert_eq!(
            said,
            "Nothing was tried. These can't be used:\n2. no.py: no such text file in the folder.\n3. ../outside.py: no such text file in the folder.\n4. link.py: no such text file in the folder.\n5. b.bin: no such text file in the folder.\n6. a.py: 'old' is in it 2 times, not once.\n7. a.py: 'old' is in it 0 times, not once.\n8. a.py: 'new' is the same as 'old'.\n"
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
            (&["sleep", "9"], 1, "they didn't end in time.", 2),
            (&["./none"], 60, "The tests' command didn't start", 2),
            (
                &["sleep", "0.6"],
                2,
                "0 of 1 caught, 0 not caught, 0 showing nothing, 1 not tried",
                1,
            ),
        ] {
            let (said, code) = project.tried(&one, seconds, tests);
            assert!(said.contains(told), "{told}: {said}");
            assert_eq!(code, ended, "{told}");
        }
        let script = [change("a.sh", "true", "if")];
        project.put("app/a.sh", "true\n");
        let (said, _) = project.tried(&script, 60, &["bash", "a.sh"]);
        assert!(said.contains("1. a.sh: SHOWS NOTHING."), "{said}");
    }

    /// What the tests leave going is ended before the next break is tried.
    #[test]
    fn what_the_tests_leave_going_is_ended() {
        let project = Project::new("going");
        let line = "test ! -e ../../going || exit 0; (sleep 1; touch ../../late) & true";
        let (said, _) = project.tried(
            &[change("a.py", "return 2", "return 3")],
            60,
            &["sh", "-c", line],
        );
        assert!(said.contains("1. a.py: NOT CAUGHT."), "{said}");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(names(&project.0), ["app", "outside.py"]);
    }

    /// The tool has the Room run the script on the agent's breaks, as one
    /// command that names the tests, and refuses what it can't use.
    #[test]
    fn the_tool_runs_the_script_in_the_room() {
        use crate::tools::tests::room_broker;
        use hatchling_core::{RoomResult, SessionRequest};

        let going = || RoomResult::Running {
            job: String::from("j-1"),
            ran_ms: 60_000,
        };
        let refused = RoomResult::Refused {
            reason: String::from("not now"),
        };
        let (agent, serve) = room_broker(vec![refused, going()]);
        let running = Running::new();
        let tool = TryBreaksTool::new(&agent, &running);
        let given = json!({
            "folder": "app",
            "command": ["python3", "t.py"],
            "breaks": [{ "path": "a.py", "old": "\"a\"\n", "new": "\\" }],
            "takes_seconds": 9,
        });
        running.unrun.changed("test_a.py");
        assert!(matches!(
            tool.execute(given.clone()),
            Ok(ToolOutput::Err(_))
        ));
        assert!(running.unrun.told().unwrap().contains("test_a.py"));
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
            ("breaks", json!([{ "path": "a.py", "old": "x" }])),
            ("breaks", json!(vec![change("a", "b", "c"); 11])),
            ("breaks", json!([change("a", &"b".repeat(32 * 1024), "c")])),
        ] {
            let mut bad = given.clone();
            bad.as_object_mut().unwrap().insert(key.to_owned(), wrong);
            assert!(tool.execute(bad).is_err(), "{key}");
        }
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
            stdin.contains("\nmain(*json.loads(\"[\\\"app\\\",[{"),
            "{stdin}"
        );
        assert!(stdin.ends_with(",580]\"))\n"), "{stdin}");
    }
}
