//! What becomes of the broker when a process it can't do without is killed
//! (#1239, #1240): it ends, to be started again. And of the run in flight
//! when the real spawner is (WO-044): the start makes it a receipt. A test
//! binary of its own, since a process has one spawner, and this one's is
//! killed.

use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[allow(
    dead_code,
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use common::{TestDir, broker_config, guard_cell_available, mapped_agent_uid, test_dir};
use hatchling_broker::chat_run::{CHAT_FAILED, Chat, Step};
use hatchling_broker::conversation_store::{ConversationStore, SealedConversation};
use hatchling_broker::egress_authority::EGRESS_AUTHORITY_SUBCOMMAND;
use hatchling_broker::keeper::VAULT_KEEPER_SUBCOMMAND;
use hatchling_broker::own_processes::ENDED_EXIT;
use hatchling_broker::schedule_ops::HubDelivery;
use hatchling_broker::spawner::{SPAWNER_SUBCOMMAND, Spawner};
use hatchling_broker::{CellLauncher, RunEnv};
use hatchling_channel::{ChannelId, Cleared, LocalHub, Message, OutputGate, SenderId};
use hatchling_core::conversation::Conversation;
use hatchling_core::run_record::{Effect, JobState};
use hatchling_core::{PeerUid, ScheduleGrant, SubagentEvent};
use hatchling_isolation::PROGRAM;
use hatchling_scheduler::Timestamp;
use hatchling_vault::MasterKey;

/// A broker's socket, under its test's directory.
const SOCKET: &str = "sock/broker.sock";

/// How long anything here is waited for: far past what it takes.
const BOUND: Duration = Duration::from_secs(30);

/// A process: its pid, its parent's, and its arguments.
struct Process {
    pid: u32,
    parent: u32,
    args: Vec<Vec<u8>>,
}

/// Every process there is, as `/proc` says. One that goes meanwhile isn't
/// among them.
fn processes() -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // The parent is the second field after the name's closing paren.
            let after = stat.rsplit_once(')')?.1;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            Some(Process {
                pid,
                parent: after.split_whitespace().nth(1)?.parse().ok()?,
                args: line.split(|byte| *byte == 0).map(<[u8]>::to_vec).collect(),
            })
        })
        .collect()
}

/// The pid of the process `broker` started as `subcommand`, if it has one.
fn child_of(broker: u32, subcommand: &str) -> Option<u32> {
    processes()
        .into_iter()
        .find(|process| {
            process.parent == broker
                && process.args.get(1).map(Vec::as_slice) == Some(subcommand.as_bytes())
        })
        .map(|process| process.pid)
}

/// Waits until this process's spawner can be seen. A program's arguments
/// aren't in `/proc` until a moment after its start is told: not at the
/// first look in one try of three.
fn own_spawner_seen() -> Result<(), String> {
    until("the spawner's arguments", || {
        child_of(std::process::id(), SPAWNER_SUBCOMMAND).map(|_| ())
    })
}

/// What the owner said: the run hangs on its first word, and the rest is
/// found anywhere in an argument, inside a spec or after a flag too.
const SAID: &str = "hang only-mine-to-read";

/// The arguments of every process that came of `spawner`, once a cell
/// started through it has its agent running: the cell's program,
/// [`PROGRAM`], among them.
fn agent_runs_under(spawner: u32) -> Option<Vec<Vec<Vec<u8>>>> {
    let all = processes();
    let mut family = vec![spawner];
    let mut args = Vec::new();
    let mut looked = 0;
    while let Some(parent) = family.get(looked).copied() {
        looked += 1;
        for process in all.iter().filter(|process| process.parent == parent) {
            family.push(process.pid);
            args.push(process.args.clone());
        }
    }
    args.iter()
        .any(|given| given.first().map(Vec::as_slice) == Some(PROGRAM.as_bytes()))
        .then_some(args)
}

/// Kills the process `pid`, as the kernel's OOM killer would.
fn kill(pid: u32) -> Result<(), String> {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .ok_or("not a pid")?;
    rustix::process::kill_process(pid, rustix::process::Signal::Kill).map_err(|e| e.to_string())
}

/// What `found` gives, asked again until it gives something, or [`BOUND`].
fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> Result<T, String> {
    let started = Instant::now();
    loop {
        if let Some(it) = found() {
            return Ok(it);
        }
        if started.elapsed() > BOUND {
            return Err(format!("not in time: {what}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A broker's settings under `dir`, its socket in a folder of its own,
/// [`SOCKET`]'s: a cell mounts that one, so nothing else may be in it.
fn settings(dir: &TestDir, agent_uid: u32) -> Vec<(&'static str, String)> {
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    vec![
        ("HATCHLING_BROKER_SOCKET", path(SOCKET)),
        ("HATCHLING_AGENT_UID", agent_uid.to_string()),
        ("HATCHLING_LOG_LEVEL", String::from("error")),
        ("HATCHLING_VAULT_DIR", path("vault")),
    ]
}

/// The owner's chat, and what it has shown them.
fn owners_chat() -> (LocalHub, Arc<Mutex<Vec<String>>>) {
    let hub = LocalHub::new(OutputGate::disabled());
    let shown: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&shown);
    let _ = hub.attach(Box::new(move |cleared: &Cleared| {
        if let Ok(mut seen) = seen.lock() {
            seen.push(cleared.message().text.clone());
        }
        Ok(())
    }));
    (hub, shown)
}

/// A broker process, killed if the test fails before it ends.
struct Broker(Child);

impl Drop for Broker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The real broker, serving, ends once its spawner, its vault keeper or its
/// egress authority is killed, with the status that has the service
/// manager start it again, and says which. One that didn't watch them
/// would serve on without it.
#[test]
fn a_broker_whose_own_process_is_killed_ends_too() -> Result<(), String> {
    for (subcommand, why) in [
        (SPAWNER_SUBCOMMAND, "the spawner ended"),
        (VAULT_KEEPER_SUBCOMMAND, "the vault keeper ended"),
        (EGRESS_AUTHORITY_SUBCOMMAND, "the egress authority ended"),
    ] {
        ends_with(subcommand, why).map_err(|e| format!("{subcommand}: {e}"))?;
    }
    Ok(())
}

/// Starts the real broker and kills its process `subcommand`: the broker
/// ends with [`ENDED_EXIT`], and its log says `why`.
fn ends_with(subcommand: &str, why: &str) -> Result<(), String> {
    let dir = test_dir(&format!("{subcommand}-ends"));
    let tmp = dir.join("tmp");
    for made in [&tmp, &dir.join("sock")] {
        std::fs::create_dir_all(made).map_err(|e| e.to_string())?;
    }
    let log = dir.join("log");
    let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    let child = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .envs(settings(&dir, mapped_agent_uid()))
        .env("TMPDIR", &tmp)
        .env_remove("HATCHLING_AGENT_BIN")
        .stdin(Stdio::null())
        .stderr(out.try_clone().map_err(|e| e.to_string())?)
        .stdout(out)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut broker = Broker(child);
    let told = || std::fs::read_to_string(&log).unwrap_or_default();
    let socket = dir.join(SOCKET);
    let killed = until("the broker serving, with the process", || {
        UnixStream::connect(&socket).ok()?;
        child_of(broker.0.id(), subcommand)
    })
    .map_err(|e| format!("{e}: {}", told()))?;
    kill(killed)?;
    let status = until("the broker's end", || broker.0.try_wait().ok().flatten())
        .map_err(|e| format!("{e}: {}", told()))?;
    if status.code() != Some(ENDED_EXIT) || !told().contains(why) {
        return Err(format!("{status}: {}", told()));
    }
    Ok(())
}

/// End to end, up to the Room itself, which takes root: a chat run in a
/// real cell, through the real spawner, its message in no process's
/// arguments, keeping its note in the sealed store, with a Room command noted as its session notes one. The spawner
/// is killed as the run works. The owner is told the run failed, and its
/// note is left; the start then makes it a receipt: the command asked
/// after by name is lost, and why, and Activity counts it.
#[test]
fn a_run_cut_off_by_its_killed_spawner_is_a_receipt_at_the_next_start() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("spawner-ends-run");
    std::fs::create_dir_all(dir.join("sock")).map_err(|e| e.to_string())?;
    let agent_bin = common::run_fixture_binary()?;
    let mut config = broker_config(&dir.join(SOCKET), mapped_agent_uid())?;
    config.agent_uid = PeerUid::from_kernel(mapped_agent_uid());
    config.scheduler.root = dir.join("schedules");
    config.scheduler.conversation = dir.join("conversation");
    config.channels = vec![String::from("local")];
    let mut program = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    program
        .envs(settings(&dir, mapped_agent_uid()))
        .env("HATCHLING_SCHEDULER_DIR", &config.scheduler.root)
        .env("HATCHLING_AGENT_BIN", &agent_bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let started = Spawner::start_with(program, None).map_err(|e| e.to_string())?;
    hatchling_broker::spawner::install(started).map_err(|e| e.to_string())?;
    own_spawner_seen()?;
    // This process's only spawner: the other test's is its broker's child.
    let spawner = child_of(std::process::id(), SPAWNER_SUBCOMMAND).ok_or("no spawner")?;

    let key = MasterKey::generate().map_err(|e| e.to_string())?;
    let store = || ConversationStore::of(&config, &key).ok_or("no conversation store");
    let runs = RunEnv {
        spawner: common::spawner(),
        agent_bin,
        run_root: config.scheduler.run_root(),
        timeout: Duration::from_secs(120),
        chat_timeout: Duration::from_secs(120),
    };
    let (hub, shown) = owners_chat();
    let delivery = HubDelivery::new(Some(&hub));
    let run = std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, runs.clone());
        let mut chat = Chat::resuming(
            vec![ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            }],
            0,
            Conversation::default(),
            SealedConversation::new(store()?, &hub, &config),
        );
        let mut message = Some((
            Message {
                sender: SenderId(String::from("api")),
                channel: ChannelId::local(),
                text: String::from(SAID),
            },
            0,
        ));
        let mut step = || chat.step(|| message.take(), 0, &launcher, &delivery, Timestamp::now());
        assert_eq!(step(), Step::Started);
        let args = until("the run's agent", || agent_runs_under(spawner))?;
        // Any account on the machine can read these, as `ps` does.
        let words = b"only-mine-to-read";
        let shown = args
            .iter()
            .flatten()
            .any(|arg| arg.windows(words.len()).any(|part| part == words));
        assert!(!shown, "the owner's message is in a process's arguments");
        assert_eq!(step(), Step::Running);
        let note = store()?.in_flight()?.ok_or("the run has no note")?;
        store()?.update_in_flight(&note.run, |noted| {
            noted.record.note(
                1,
                Effect::RoomJob {
                    job: String::from("j1-1"),
                    command: String::from("make"),
                    state: JobState::Running,
                },
            );
        })?;
        assert!(!hatchling_broker::spawner::ended());
        kill(spawner)?;
        until("the run's end", || (step() == Step::Answered).then_some(()))?;
        Ok::<_, String>(note.run)
    })?;
    assert!(hatchling_broker::spawner::ended());
    let told = shown.lock().map_err(|e| e.to_string())?.clone();
    assert_eq!(told, [CHAT_FAILED], "the owner is told once, and what");

    // As the start does, the broker back.
    let mut activity = Vec::new();
    let receipt = store()?
        .hold_interrupted(50, |made| activity.push(made.activity()))?
        .ok_or("the run left no receipt")?;
    assert_eq!((receipt.said.as_str(), receipt.lost), (SAID, 1));
    assert_eq!(
        store()?.job_states(false)?.get("j1-1"),
        Some(&JobState::Lost {
            why: String::from(hatchling_broker::in_flight::STOPPED),
        })
    );
    let events: Vec<_> = activity
        .iter()
        .map(|event| (event.run_id.as_str(), &event.kind))
        .collect();
    assert_eq!(
        events,
        [(run.as_str(), &SubagentEvent::RunInterrupted { lost: 1 })]
    );
    Ok(())
}
