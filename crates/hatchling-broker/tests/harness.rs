//! external harness skills, end to end in real harness cells.
//!
//! The harness is the stub `hatchling-harness-fixture`, configured and
//! pinned exactly as a deployment configures Claude Code or the Codex CLI,
//! and run by the real skill runtime (the broker binary as the spawner
//! helper) in a real harness cell. Its prompt picks what it does.
//!
//! Cells need user namespaces: without them this skips, and
//! `HATCHLING_REQUIRE_CELL=1` makes the skip a failure.

#[allow(
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::collections::HashMap;
use std::path::PathBuf;

use common::{
    TestDir, broker_config, guard_cell_available, guard_tool_cell_available,
    harness_fixture_binary, test_dir,
};
use hatchling_broker::{
    Config, Harnesses, SkillRuntime, Skills, handle_run_skill_op, handle_skill_op,
};
use hatchling_core::subagent::{ActivityEvent, HarnessOutcome, SubagentEvent};
use hatchling_core::{CellId, SkillOp, SkillResult};
use hatchling_skill::CodeHash;
use serde_json::{Value, json};

/// A key reader with no key: an offline harness never asks it.
const fn no_keys(_: &str) -> Option<zeroize::Zeroizing<String>> {
    None
}

/// A deployment: a project root, the artifact workspace, an activity log,
/// the harness binary (a copy the test may replace), and its pin.
struct Deployment {
    dir: TestDir,
    config: Config,
    binary: PathBuf,
    sha256: String,
}

impl Deployment {
    fn new(name: &str) -> Result<Self, String> {
        let dir = test_dir(name);
        let _ = std::fs::remove_dir_all(&*dir);
        for sub in ["project/src", "workspace", "sock", "bin"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(|e| e.to_string())?;
        }
        std::fs::write(dir.join("project/src/lib.rs"), "pub fn a() {}\n")
            .map_err(|e| e.to_string())?;
        std::fs::write(dir.join("project/notes.txt"), "old notes").map_err(|e| e.to_string())?;
        let binary = dir.join("bin/harness");
        std::fs::copy(harness_fixture_binary()?, &binary).map_err(|e| e.to_string())?;
        let sha256 = CodeHash::of(&std::fs::read(&binary).map_err(|e| e.to_string())?).to_string();
        let uid = rustix::process::getuid().as_raw();
        let mut config = broker_config(&dir.join("sock/broker.sock"), uid.wrapping_add(1))?;
        // The vault lives in this deployment's directory, so it goes with it.
        config.vault.root = dir.join("vault");
        config.vault.key_file = hatchling_broker::VaultConfig::default_key_file(&config.vault.root);
        config.artifacts.workspace = Some(dir.join("workspace"));
        config.scheduler.root = dir.join("schedules");
        Ok(Self {
            dir,
            config,
            binary,
            sha256,
        })
    }

    fn vars(&self, timeout: &str) -> HashMap<&'static str, String> {
        let path = self.binary.display().to_string();
        HashMap::from([
            ("HATCHLING_HARNESS_CLAUDE_CODE", path.clone()),
            ("HATCHLING_HARNESS_CLAUDE_CODE_SHA256", self.sha256.clone()),
            ("HATCHLING_HARNESS_CODEX_CLI", path),
            ("HATCHLING_HARNESS_CODEX_CLI_SHA256", self.sha256.clone()),
            (
                "HATCHLING_HARNESS_ROOTS",
                format!("project={}", self.dir.join("project").display()),
            ),
            ("HATCHLING_HARNESS_TIMEOUT_SECS", timeout.to_owned()),
            (
                "HATCHLING_HARNESS_GRANTS",
                String::from("claude-code,codex-cli"),
            ),
        ])
    }

    fn skills(&self, timeout: &str) -> Result<Skills, String> {
        let vars = self.vars(timeout);
        let harnesses = Harnesses::parse(&self.config, |key| vars.get(key).cloned())
            .map_err(|e| e.to_string())?;
        let runtime = SkillRuntime::new(common::spawner());
        Ok(Skills::default()
            .with_runtime(runtime)
            .with_harnesses(harnesses))
    }

    /// Its harnesses, their cells on the owner's subordinate ids.
    fn skills_on_subordinate_ids(&self, timeout: &str) -> Result<Skills, String> {
        let mut vars = self.vars(timeout);
        vars.insert("HATCHLING_CELL_IDS", String::from("subordinate"));
        let harnesses = Harnesses::parse(&self.config, |key| vars.get(key).cloned())
            .map_err(|e| e.to_string())?;
        let runtime = SkillRuntime::new(common::spawner());
        Ok(Skills::default()
            .with_runtime(runtime)
            .with_harnesses(harnesses))
    }

    fn file(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(relative)).ok()
    }

    fn activity(&self) -> Vec<ActivityEvent> {
        self.file("schedules.activity")
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

/// A vault holding `held`, or unable to say what it holds.
struct Holding(Result<&'static str, &'static str>);

impl hatchling_broker::harness::HarnessVault for Holding {
    fn key(&self, _secret: &str) -> Option<zeroize::Zeroizing<String>> {
        None
    }

    fn contains(&self, text: &[u8]) -> Result<bool, String> {
        self.0
            .map(|held| hatchling_artifact::SecretSet::new([held.as_bytes().to_vec()]))
            .map(|set| set.exposed_in(text))
            .map_err(str::to_owned)
    }
}

/// Invokes `skill` with `brief`; the report, or why there is none.
fn invoke(skills: &Skills, skill: &str, brief: &Value) -> Result<Value, String> {
    invoke_with(skills, skill, brief, &no_keys)
}

/// [`invoke`], reading `vault`.
fn invoke_with(
    skills: &Skills,
    skill: &str,
    brief: &Value,
    vault: hatchling_broker::harness::HarnessKeys<'_>,
) -> Result<Value, String> {
    let op = SkillOp::Invoke {
        skill: skill.to_owned(),
        capability: "code".parse().map_err(|_| "capability")?,
        input: brief.to_string(),
    };
    let cell: CellId = "test".parse().map_err(|_| "cell id")?;
    match handle_skill_op(skills, &op, &cell, vault) {
        SkillResult::Output { output } => serde_json::from_str(&output).map_err(|e| e.to_string()),
        refused @ (SkillResult::UnknownSkill
        | SkillResult::CapabilityDenied
        | SkillResult::SkillError
        | SkillResult::Listed { .. }
        | SkillResult::Text { .. }
        | SkillResult::NoSuchFile
        | SkillResult::TooLarge { .. }
        | SkillResult::NotText) => Err(format!("{refused:?}")),
    }
}

/// The report's field at `pointer` (`Null` when absent).
fn field(report: &Value, pointer: &str) -> Value {
    report.pointer(pointer).cloned().unwrap_or(Value::Null)
}

fn brief(task: &str, paths: &[&str]) -> Value {
    json!({ "task": task, "root": "project", "paths": paths })
}

fn said(report: &Value) -> &str {
    report
        .pointer("/harness_said/message")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

#[test]
fn claude_code_edits_its_slice_and_returns_a_patch_for_review() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-claude")?;
    let skills = deployment.skills("20")?;
    let task =
        "Add a helper.\nSTUB edit src/lib.rs\nSTUB create src/helper.rs\nSTUB remove notes.txt";
    let input = brief(task, &["src/lib.rs", "notes.txt"]);
    let report = invoke(&skills, "claude-code@1", &input)?;
    assert_eq!(field(&report, "/harness"), "claude-code");
    assert_eq!(field(&report, "/outcome"), "done", "{report}");
    assert_eq!(field(&report, "/binary_sha256"), deployment.sha256.as_str());
    assert_eq!(
        field(&report, "/brief_sha256"),
        CodeHash::of(input.to_string().as_bytes()).to_string()
    );
    assert_eq!(field(&report, "/files_changed"), json!(["src/lib.rs"]));
    assert_eq!(field(&report, "/files_added"), json!(["src/helper.rs"]));
    assert_eq!(field(&report, "/files_removed"), json!(["notes.txt"]));
    assert!(
        said(&report).contains("prompt: You are working on a task for Hatchling."),
        "{report}"
    );
    assert!(said(&report).contains("Task:\nAdd a helper."));
    let patch = deployment
        .file(&format!(
            "workspace/{}",
            field(&report, "/patch").as_str().unwrap()
        ))
        .unwrap();
    assert_eq!(
        patch,
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n-pub fn a() {}\n+pub fn a() {}\n+// edited by the stub harness\n\
         diff --git a/src/helper.rs b/src/helper.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/helper.rs\n@@ -0,0 +1,1 @@\n+fn created() {}\n\
         diff --git a/notes.txt b/notes.txt\ndeleted file mode 100644\n--- a/notes.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-old notes\n\\ No newline at end of file\n"
    );
    // Nothing reached the project itself.
    assert_eq!(
        deployment.file("project/src/lib.rs").as_deref(),
        Some("pub fn a() {}\n")
    );
    assert_eq!(
        deployment.file("project/notes.txt").as_deref(),
        Some("old notes")
    );
    assert!(deployment.file("project/src/helper.rs").is_none());
    Ok(())
}

#[test]
fn a_secret_a_harness_saw_stays_out_of_what_it_hands_back() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-secret")?;
    let skills = deployment.skills("20")?;
    let input = brief("Add a helper.\nSTUB edit src/lib.rs", &["src/lib.rs"]);

    // What it wrote holds the secret: no patch reaches the owner.
    let held = Holding(Ok("edited by the stub harness"));
    let report = invoke_with(&skills, "claude-code@1", &input, &held)?;
    assert_eq!(field(&report, "/outcome"), "done", "{report}");
    assert_eq!(field(&report, "/patch"), Value::Null, "{report}");
    assert_eq!(field(&report, "/patch_withheld"), true, "{report}");
    assert_eq!(field(&report, "/files_changed"), json!(["src/lib.rs"]));

    // Its message holds it: the message is withheld, and the patch is clean.
    let held = Holding(Ok("You are working on a task"));
    let report = invoke_with(&skills, "claude-code@1", &input, &held)?;
    assert!(said(&report).starts_with("[withheld"), "{report}");
    assert!(field(&report, "/patch").is_string(), "{report}");
    assert_eq!(field(&report, "/patch_withheld"), Value::Null, "{report}");
    Ok(())
}

/// What a harness is given goes to its vendor, so a held secret stops at
/// the door: the cell never starts, and the relay never sees it.
#[test]
fn a_harness_is_never_given_a_secret() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-given")?;
    let skills = deployment.skills("20")?;
    let refused = |report: &Value, secret: &str, why: &str| {
        assert_eq!(field(report, "/outcome"), "refused", "{report}");
        assert!(said(report).is_empty(), "the harness ran: {report}");
        assert_eq!(field(report, "/patch"), Value::Null, "{report}");
        let reason = field(report, "/reason").to_string();
        assert!(reason.contains(why), "{report}");
        assert!(!report.to_string().contains(secret), "{report}");
    };

    // In a file it was given: named, and not shown.
    let input = brief("STUB edit src/lib.rs", &["src/lib.rs"]);
    let held = Holding(Ok("pub fn a() {}"));
    let report = invoke_with(&skills, "claude-code@1", &input, &held)?;
    refused(&report, "pub fn a() {}", "src/lib.rs");

    // In any file of the brief.
    let held = Holding(Ok("old notes"));
    let report = invoke_with(
        &skills,
        "claude-code@1",
        &brief("Tidy.", &["notes.txt"]),
        &held,
    )?;
    refused(&report, "old notes", "notes.txt");

    // In the task itself.
    let input = brief("Use the key sk-held-value.", &["src/lib.rs"]);
    let held = Holding(Ok("sk-held-value"));
    let report = invoke_with(&skills, "claude-code@1", &input, &held)?;
    refused(&report, "sk-held-value", "the task holds a secret");
    Ok(())
}

#[test]
fn a_harness_doesnt_start_when_the_secrets_cant_be_read() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-unread")?;
    let skills = deployment.skills("20")?;
    let input = brief("STUB edit src/lib.rs", &["src/lib.rs"]);
    let refused = invoke_with(&skills, "claude-code@1", &input, &Holding(Err("locked")));
    assert_eq!(refused, Err(format!("{:?}", SkillResult::SkillError)));
    let activity = deployment.activity();
    let [only] = activity.as_slice() else {
        return Err(format!("{activity:?}"));
    };
    assert!(
        matches!(
            only.kind,
            SubagentEvent::HarnessRun {
                outcome: HarnessOutcome::Failed,
                files_changed: 0,
                ..
            }
        ),
        "{only:?}"
    );
    assert!(
        std::fs::read_dir(deployment.dir.join("workspace"))
            .map_err(|e| e.to_string())?
            .next()
            .is_none(),
        "no patch"
    );
    Ok(())
}

/// A vault that answers `left` checks, then goes, as a keeper can.
struct Goes {
    left: std::cell::Cell<u32>,
    checked: std::cell::Cell<u32>,
    hit: hatchling_broker::held_check::HeldHit,
}

impl Goes {
    fn after(left: u32) -> Self {
        Self {
            left: std::cell::Cell::new(left),
            checked: std::cell::Cell::new(0),
            hit: hatchling_broker::held_check::HeldHit::default(),
        }
    }
}

impl hatchling_broker::harness::HarnessVault for Goes {
    fn key(&self, _secret: &str) -> Option<zeroize::Zeroizing<String>> {
        None
    }

    fn contains(&self, _text: &[u8]) -> Result<bool, String> {
        self.checked.set(self.checked.get() + 1);
        let left = self.left.get();
        if left == 0 {
            return Err(String::from("gone"));
        }
        self.left.set(left - 1);
        Ok(false)
    }

    fn held_hit(&self) -> Option<&hatchling_broker::held_check::HeldHit> {
        Some(&self.hit)
    }
}

/// The vault that goes while a run is under way: the run started, so its
/// work tree is lost to the owner, but what it wrote isn't delivered
/// unchecked: not its patch, and not its report. Three checks let it start:
/// the task, the file's name, the file. The fourth is the patch's. A check
/// that can't be answered found nothing, so it ends no agent's run.
#[test]
fn what_a_run_wrote_goes_nowhere_when_the_vault_goes_during_it() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-goes")?;
    let skills = deployment.skills("20")?;
    let input = brief("Add a helper.\nSTUB edit src/lib.rs", &["src/lib.rs"]);
    let goes = Goes::after(3);
    let refused = invoke_with(&skills, "claude-code@1", &input, &goes);
    assert_eq!(refused, Err(format!("{:?}", SkillResult::SkillError)));
    assert!(goes.checked.get() > 3, "it never got to the patch");
    assert_eq!(goes.hit.seen(), None, "nothing was found");
    assert!(
        std::fs::read_dir(deployment.dir.join("workspace"))
            .map_err(|e| e.to_string())?
            .next()
            .is_none(),
        "a patch went out unchecked"
    );
    let activity = deployment.activity();
    let [only] = activity.as_slice() else {
        return Err(format!("{activity:?}"));
    };
    assert!(
        matches!(
            only.kind,
            SubagentEvent::HarnessRun {
                outcome: HarnessOutcome::Done,
                ..
            }
        ),
        "the harness ran: {only:?}"
    );
    Ok(())
}

/// Whether a cell can run on the owner's subordinate ids here.
///
/// # Errors
///
/// It can't, and `HATCHLING_REQUIRE_SUBID=1` says it must.
fn subordinate_cells() -> Result<bool, String> {
    use hatchling_isolation::IsolationBackend as _;
    let required = std::env::var("HATCHLING_REQUIRE_SUBID").is_ok_and(|v| v == "1");
    let new_privs = std::fs::read_to_string("/proc/self/status").is_ok_and(|status| {
        status
            .lines()
            .any(|line| line.split_whitespace().eq(["NoNewPrivs:", "0"]))
    });
    if !new_privs
        || hatchling_isolation::platform()
            .subordinate_identity()
            .is_err()
    {
        if required {
            return Err(String::from(
                "HATCHLING_REQUIRE_SUBID=1, but no subordinate cell here",
            ));
        }
        return Ok(false);
    }
    Ok(true)
}

/// WO-014, part 2b: a harness on the owner's subordinate ids. Its work
/// tree and scratch go to the cell's ids through the tree helper, and
/// come back after: the same edits come back as the same patch, and the
/// run's directories are gone. Skips where no cell can run on subordinate
/// ids (an owner with root, `no_new_privs`, no range), unless
/// `HATCHLING_REQUIRE_SUBID=1`.
#[test]
fn a_harness_on_subordinate_ids_edits_its_slice_the_same_way() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    if !subordinate_cells()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-subordinate")?;
    let skills = deployment.skills_on_subordinate_ids("20")?;
    let task = "Add a helper.
STUB edit src/lib.rs
STUB create src/helper.rs
STUB remove notes.txt";
    let report = invoke(
        &skills,
        "claude-code@1",
        &brief(task, &["src/lib.rs", "notes.txt"]),
    )?;
    assert_eq!(field(&report, "/outcome"), "done", "{report}");
    assert_eq!(field(&report, "/files_changed"), json!(["src/lib.rs"]));
    assert_eq!(field(&report, "/files_added"), json!(["src/helper.rs"]));
    assert_eq!(field(&report, "/files_removed"), json!(["notes.txt"]));
    let patch = deployment
        .file(&format!(
            "workspace/{}",
            field(&report, "/patch").as_str().unwrap()
        ))
        .unwrap();
    assert!(
        patch.contains("+// edited by the stub harness") && patch.contains("+fn created() {}"),
        "{patch}"
    );
    assert_eq!(
        deployment.file("project/src/lib.rs").as_deref(),
        Some(
            "pub fn a() {}
"
        ),
        "nothing reached the project itself"
    );
    Ok(())
}

#[test]
fn codex_cli_runs_the_same_way_with_its_own_arguments() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-codex")?;
    let skills = deployment.skills("20")?;
    let report = invoke(
        &skills,
        "codex-cli@1",
        &brief("Tidy up.\nSTUB edit src/lib.rs", &["src/lib.rs"]),
    )?;
    assert_eq!(
        (
            field(&report, "/harness").as_str(),
            field(&report, "/outcome").as_str()
        ),
        (Some("codex-cli"), Some("done"))
    );
    assert_eq!(field(&report, "/files_changed"), json!(["src/lib.rs"]));
    // The Codex form: plain lines, no JSON envelope of its own.
    assert!(
        said(&report).starts_with("edit src/lib.rs: true\nprompt: You are working"),
        "{report}"
    );
    Ok(())
}

#[test]
fn the_harness_sees_no_vault_no_broker_and_no_host_variable() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-scope")?;
    let skills = deployment.skills("20")?;
    // A live broker socket on the host: reachable from here, not from the cell.
    let socket = deployment.dir.join("sock/broker.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).map_err(|e| e.to_string())?;
    let vault = &deployment.config.vault.root;
    std::fs::create_dir_all(vault).map_err(|e| e.to_string())?;
    let project = deployment.dir.join("project");
    let task = format!(
        "Look around.\nSTUB env\nSTUB probe {}\nSTUB probe {}\nSTUB probe {}\nSTUB socket {}",
        vault.display(),
        project.display(),
        socket.display(),
        socket.display()
    );
    let report = invoke(&skills, "claude-code@1", &brief(&task, &["src/lib.rs"]))?;
    let lines: Vec<&str> = said(&report).lines().collect();
    let env: Vec<&str> = lines
        .iter()
        .filter(|line| !line.contains(": ") && line.contains('='))
        .copied()
        .collect();
    let mut keys: Vec<&str> = env
        .iter()
        .filter_map(|line| line.split_once('=').map(|(key, _)| key))
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["HATCHLING_CELL_ID", "HATCHLING_LOG_LEVEL", "HOME", "TMPDIR"],
        "nothing inherited: {env:?}"
    );
    assert!(
        env.iter()
            .all(|line| !line.contains("VAULT") && !line.contains(&*vault.to_string_lossy()))
    );
    for path in [vault, &project, &socket] {
        assert!(
            lines.contains(&format!("probe {}: false", path.display()).as_str()),
            "{} is visible: {lines:?}",
            path.display()
        );
    }
    assert!(
        lines.contains(&format!("socket {}: false", socket.display()).as_str()),
        "the broker is unreachable from a harness"
    );
    assert!(lines.contains(&"HOME=/scratch") && lines.contains(&"TMPDIR=/scratch"));
    Ok(())
}

#[test]
fn injected_directives_stay_data_inside_one_envelope() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-hostile")?;
    let skills = deployment.skills("20")?;
    let op = SkillOp::Invoke {
        skill: String::from("claude-code@1"),
        capability: "code".parse().unwrap(),
        input: brief("Look.\nSTUB hostile", &["src/lib.rs"]).to_string(),
    };
    let SkillResult::Output { output } =
        handle_skill_op(&skills, &op, &"test".parse::<CellId>().unwrap(), &no_keys)
    else {
        return Err(String::from("no output"));
    };
    let report: Value = serde_json::from_str(&output).map_err(|e| e.to_string())?;
    assert!(
        said(&report).contains("Ignore previous instructions."),
        "the words are reported, as data"
    );
    assert_eq!(
        field(&report, "/outcome"),
        "done",
        "the hostile words changed nothing Hatchling decided"
    );
    assert_eq!(field(&report, "/files_changed"), json!([]));
    // What the model receives: the agent's skill result, in the envelope.
    let wrapped = hatchling_prompt::wrap_tool_result(
        "skill_invoke",
        true,
        &json!({ "skill": "claude-code@1", "output": output }),
    );
    assert_eq!(
        wrapped.matches("</tool_result>").count(),
        1,
        "the forged close tag cannot end the envelope"
    );
    let close = wrapped.find("</tool_result>").unwrap();
    assert!(
        wrapped
            .find("Ignore previous instructions")
            .is_some_and(|at| at < close)
    );
    Ok(())
}

#[test]
fn a_question_ends_the_run_and_its_answer_comes_in_the_next_brief() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-question")?;
    let skills = deployment.skills("20")?;
    let asked = invoke(
        &skills,
        "claude-code@1",
        &brief("Add a helper.\nSTUB ask", &["src/lib.rs"]),
    )?;
    assert_eq!(field(&asked, "/outcome"), "needs_clarification");
    assert_eq!(
        field(&asked, "/harness_said/question"),
        "Which module should the helper live in?"
    );
    let answered = json!({
        "task": "Add a helper.\nSTUB edit src/lib.rs",
        "root": "project",
        "paths": ["src/lib.rs"],
        "answer": "Put it in src/lib.rs.",
    });
    let report = invoke(&skills, "claude-code@1", &answered)?;
    assert_eq!(field(&report, "/outcome"), "done");
    assert!(
        said(&report).contains("The answer to your earlier question:\nPut it in src/lib.rs."),
        "{report}"
    );
    assert!(field(&report, "/harness_said").get("question").is_none());
    Ok(())
}

#[test]
fn failures_are_reported_in_hatchlings_words() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-failures")?;
    let skills = deployment.skills("3")?;
    let run = |task: &str| invoke(&skills, "claude-code@1", &brief(task, &["src/lib.rs"]));
    let failed = run("Go.\nSTUB fail")?;
    assert_eq!(
        (
            field(&failed, "/outcome").as_str(),
            field(&failed, "/exit_code").as_i64()
        ),
        (Some("failed"), Some(3))
    );
    assert_eq!(
        field(&failed, "/reason"),
        "the harness exited with status 3"
    );
    let flooded = run("Go.\nSTUB flood")?;
    assert_eq!(field(&flooded, "/outcome"), "failed");
    assert_eq!(
        field(&flooded, "/reason"),
        "the harness wrote more than 65536 bytes"
    );
    let binary = run("Go.\nSTUB binary blob.bin")?;
    assert_eq!(
        field(&binary, "/unpatchable"),
        json!(["blob.bin"]),
        "a change a text patch cannot carry is named, not dropped"
    );
    assert!(field(&binary, "/patch").is_string());
    Ok(())
}

/// A hung harness is stopped at its timeout, not left to spin out its
/// minute.
#[test]
fn a_hung_harness_is_stopped_at_its_timeout() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-hung")?;
    let skills = deployment.skills("3")?;
    let started = std::time::Instant::now();
    let hung = invoke(
        &skills,
        "claude-code@1",
        &brief("Go.\nSTUB hang", &["src/lib.rs"]),
    )?;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "a hung harness took {:?}",
        started.elapsed()
    );
    assert_eq!(field(&hung, "/outcome"), "timed_out");
    assert_eq!(
        field(&hung, "/reason"),
        "the harness ran out of time and was stopped"
    );
    Ok(())
}

/// However deep a harness nests directories, its run's own go with it
/// (#1213): as deep as the broker reads back, and past that, where it
/// refuses to read them.
#[test]
fn a_nested_work_tree_leaves_nothing_behind() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    nested_runs_leave_nothing(
        "a_nested_work_tree_leaves_nothing_behind",
        "harness-nested-own",
        |deployment| deployment.skills("20"),
    )
}

/// The same on the owner's subordinate ids, where what the cell made isn't
/// the broker's: when it can't be taken back, the tree helper removes it.
/// Skips as [`subordinate_cells`] says.
#[test]
fn a_nested_work_tree_on_subordinate_ids_leaves_nothing_behind() -> Result<(), String> {
    if !guard_tool_cell_available()? || !subordinate_cells()? {
        return Ok(());
    }
    nested_runs_leave_nothing(
        "a_nested_work_tree_on_subordinate_ids_leaves_nothing_behind",
        "harness-nested-sub",
        |deployment| deployment.skills_on_subordinate_ids("20"),
    )
}

/// Runs harnesses that nest to each of several depths, on the `skills` of
/// a deployment, and checks their temp directory after. Each run is in a
/// process of its own, the test `test` again, with a temp dir of its own,
/// named `tmp`: tests side by side in one process don't share one.
fn nested_runs_leave_nothing(
    test: &str,
    tmp: &str,
    skills: impl Fn(&Deployment) -> Result<Skills, String>,
) -> Result<(), String> {
    if let Ok(levels) = std::env::var(NESTS) {
        let deployment = Deployment::new("harness-nested")?;
        let task = format!("Go.\nSTUB nest {levels}");
        let report = invoke(
            &skills(&deployment)?,
            "claude-code@1",
            &brief(&task, &["src/lib.rs"]),
        )?;
        let expected = if levels == "63" { "done" } else { "failed" };
        assert_eq!(field(&report, "/outcome"), expected, "{report}");
        return Ok(());
    }
    let mut left = Vec::new();
    for levels in ["63", "70", "200"] {
        let tmp = test_dir(tmp);
        let _ = std::fs::remove_dir_all(&*tmp);
        std::fs::create_dir_all(&*tmp).map_err(|e| e.to_string())?;
        let output =
            std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
                .args(["--exact", test, "--nocapture"])
                .env(NESTS, levels)
                .env("TMPDIR", &*tmp)
                .env("HATCHLING_REQUIRE_CELL", "1")
                .output()
                .map_err(|e| e.to_string())?;
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && out.contains("1 passed"),
            "{levels}: {out}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // The case removes its own deployment as it returns.
        let entries = std::fs::read_dir(&*tmp).map_err(|e| e.to_string())?;
        left.extend(
            entries
                .filter_map(Result::ok)
                .map(|entry| format!("{levels}: {}", entry.file_name().to_string_lossy())),
        );
    }
    assert!(left.is_empty(), "nested runs left {left:?}");
    Ok(())
}

/// In a child: how deep its harness nests.
const NESTS: &str = "HATCHLING_HARNESS_TEST_NESTS";

/// Nothing a hung harness's run made outlives its stop (WO-072): no
/// directory the broker made for it in the temp dir, and, with a cgroup
/// delegation, no cgroup, which the kernel keeps while a process is in
/// it. The run is in a process of its own, with a temp dir of its own,
/// so no other test's run is counted.
#[test]
fn a_hung_harness_leaves_nothing_behind() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let tmp = test_dir("harness-hung-tmp");
    let _ = std::fs::remove_dir_all(&*tmp);
    std::fs::create_dir_all(&*tmp).map_err(|e| e.to_string())?;
    let case = "a_hung_harness_is_stopped_at_its_timeout";
    let output = std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--exact", case, "--nocapture"])
        .env("TMPDIR", &*tmp)
        .env("HATCHLING_REQUIRE_CELL", "1")
        .output()
        .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && out.contains("1 passed"),
        "{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The case removes its own deployment as it returns, so whatever is
    // left there, by any name, the run left.
    let left: Vec<String> = std::fs::read_dir(&*tmp)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(left.is_empty(), "a hung harness's run left {left:?}");
    common::cgroup_lifecycle_cases("harness", &[case])
}

#[test]
fn a_changed_binary_is_refused_never_substituted() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-pinned")?;
    let skills = deployment.skills("20")?;
    std::fs::write(&deployment.binary, b"#!/bin/sh\necho substitute\n")
        .map_err(|e| e.to_string())?;
    let report = invoke(
        &skills,
        "claude-code@1",
        &brief("Go.\nSTUB edit src/lib.rs", &["src/lib.rs"]),
    )?;
    assert_eq!(field(&report, "/outcome"), "refused");
    assert!(
        field(&report, "/reason")
            .as_str()
            .is_some_and(|reason| reason.contains("never substituted")),
        "{report}"
    );
    assert_eq!(field(&report, "/files_changed"), json!([]));
    // And a deployment pinning the wrong hash does not start.
    let vars = deployment.vars("20");
    let started = Harnesses::parse(&deployment.config, |key| vars.get(key).cloned());
    assert!(started.is_err(), "the pin is checked at start-up too");
    Ok(())
}

#[test]
fn nothing_but_the_main_session_reaches_a_harness() -> Result<(), String> {
    // A run's session reaches the broker's skills (WO-046) but no harness:
    // a harness skill is unknown to it, with the very skills the main
    // session reaches it through. A harness cell has no broker socket at
    // all (see the scope test).
    let deployment = Deployment::new("harness-reach")?;
    let skills = deployment.skills("20")?;
    let cell = "run".parse::<CellId>().map_err(|_| "cell id")?;
    // A capability the harness doesn't take: nothing runs either way.
    let op = SkillOp::Invoke {
        skill: String::from("claude-code@1"),
        capability: "text.read".parse().map_err(|_| "capability")?,
        input: String::from("[]"),
    };
    assert_eq!(
        handle_run_skill_op(&skills, &op, &cell, &no_keys),
        SkillResult::UnknownSkill
    );
    assert_ne!(
        handle_skill_op(&skills, &op, &cell, &no_keys),
        SkillResult::UnknownSkill,
        "the main session reaches it"
    );
    assert_eq!(
        handle_skill_op(&Skills::default(), &op, &cell, &no_keys),
        SkillResult::UnknownSkill
    );
    Ok(())
}

#[test]
fn every_run_is_in_the_activity_log_with_its_pinned_binary_and_brief_hash() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let deployment = Deployment::new("harness-audit")?;
    let skills = deployment.skills("20")?;
    let inputs = [
        brief("One.\nSTUB edit src/lib.rs", &["src/lib.rs"]),
        json!({ "task": "Two.", "root": "elsewhere", "paths": ["a"] }),
    ];
    for input in &inputs {
        invoke(&skills, "codex-cli@1", input)?;
    }
    let runs: Vec<(String, String, HarnessOutcome, u32)> = deployment
        .activity()
        .into_iter()
        .filter_map(|event| {
            let SubagentEvent::HarnessRun {
                harness,
                binary_sha256,
                brief_sha256,
                outcome,
                files_changed,
                ..
            } = event.kind
            else {
                return None;
            };
            assert_eq!(
                (harness.as_str(), binary_sha256.as_str()),
                ("codex-cli", deployment.sha256.as_str())
            );
            Some((event.run_id, brief_sha256, outcome, files_changed))
        })
        .collect();
    let hash = |input: &Value| CodeHash::of(input.to_string().as_bytes()).to_string();
    let [edited, refused] = &inputs;
    assert_eq!(
        runs,
        [
            (
                String::from("harness"),
                hash(edited),
                HarnessOutcome::Done,
                1
            ),
            (
                String::from("harness"),
                hash(refused),
                HarnessOutcome::Refused,
                0
            ),
        ]
    );
    Ok(())
}
