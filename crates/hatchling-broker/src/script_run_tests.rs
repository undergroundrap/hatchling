//! A script's run, against a stand-in for the agent's computer. How the real
//! one runs it, alone and in a Room of its own, is tested where that is done
//! (`crate::room_session`, `crate::spawner`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use hatchling_channel::{Cleared, OutputGate};
use hatchling_core::room::PIECE_BYTES;
use hatchling_core::{HookSource, ScheduleSpec};
use hatchling_scheduler::{Dispatcher, Parked, Schedule, Store as _, TickReport};
use hatchling_vault::MasterKey;

use super::*;
use crate::approved_script::ProposedScript;
use crate::room_job::RoomJob;
use crate::schedule_ops::{dispatch_once, gather_once, script};

/// 2026-09-21T14:13:20Z.
const NOW: i64 = 1_790_000_000;
/// The script every schedule here runs.
const SCRIPT: &str = "print('dry')\n";

/// The longest the stand-in waits for its caller to hang up, which it does
/// within a second or so: a run that nothing ends fails its test, and holds
/// neither that one nor another.
const LONGEST: Duration = Duration::from_secs(10);

/// How long a run here waits for the computer, in place of an hour: more
/// than any needs, and a run that never has it still ends.
const WAITS: Duration = Duration::from_secs(5);

/// How a job comes out in the stand-in.
#[derive(Clone)]
enum Out {
    /// So, having printed this, and written this of its failure.
    Ends(Ended, &'static [u8], &'static [u8]),
    /// It's stopped at its limit, having printed this.
    Limit(&'static [u8]),
    /// Its Room ends before it does.
    Lost,
    /// It's refused, with this.
    Refused(&'static str),
    /// It runs until its caller hangs up, or it's stopped.
    Stays,
    /// It's over by itself as its caller hangs up: so, having printed this.
    EndsFirst(Ended, &'static [u8]),
    /// It hasn't started when its caller hangs up, and never does.
    NeverStarts,
    /// Its caller hangs up as it starts, and it runs all the same.
    StartsAsItGoes,
    /// It's over by itself, so, having printed this, and its caller hung up
    /// before it was told.
    EndsUntold(Ended, &'static [u8]),
    /// It's asked to stop as it ends, so, having printed this.
    EndsAsked(Ended, &'static [u8]),
    /// Its caller hangs up, and the computer says nothing of it from then on.
    Unreached,
}

/// A stand-in for the agent's computer: it says how each script comes out,
/// the last as often as it's asked, and keeps what it was asked to run.
struct Computer {
    outs: Mutex<Vec<Out>>,
    /// What's in the file the script was taken from now.
    file: Mutex<Result<Vec<u8>, String>>,
    ran: Mutex<Vec<(String, Vec<u8>)>>,
    stopped: Mutex<Vec<String>>,
    wrote: Mutex<BTreeMap<(String, bool), Vec<u8>>>,
    /// The jobs it has started.
    known: Mutex<Vec<String>>,
    /// How the job ended that was over by itself.
    over: Mutex<Option<RoomJobState>>,
    /// Whether it can't be asked any more.
    away: AtomicBool,
    /// Whose run a pause, or a removal, ends as its output is fetched.
    ends: Mutex<Option<(HeldHit, bool)>>,
}

impl Computer {
    fn with(outs: &[Out]) -> Self {
        Self {
            outs: Mutex::new(outs.to_vec()),
            file: Mutex::new(Ok(SCRIPT.as_bytes().to_vec())),
            ran: Mutex::new(Vec::new()),
            stopped: Mutex::new(Vec::new()),
            wrote: Mutex::new(BTreeMap::new()),
            known: Mutex::new(Vec::new()),
            over: Mutex::new(None),
            away: AtomicBool::new(false),
            ends: Mutex::new(None),
        }
    }

    /// Starts `job`, for this stand-in.
    fn start(&self, job: &JobId) {
        self.known.lock().unwrap().push(job.to_string());
    }

    fn holds(&self, file: Result<&str, &str>) {
        *self.file.lock().unwrap() = file
            .map(|text| text.as_bytes().to_vec())
            .map_err(str::to_owned);
    }

    fn scripts(&self) -> Vec<Vec<u8>> {
        let ran = self.ran.lock().unwrap();
        ran.iter().map(|(_, script)| script.clone()).collect()
    }

    fn next(&self) -> Out {
        let mut outs = self.outs.lock().unwrap();
        if outs.len() > 1 {
            return outs.remove(0);
        }
        outs.first().cloned().unwrap()
    }

    fn ended(
        &self,
        job: &JobId,
        how: Ended,
        stopped: Option<RoomJobStopped>,
        (out, error): (&[u8], &[u8]),
    ) -> RoomJobState {
        let mut wrote = self.wrote.lock().unwrap();
        wrote.insert((job.to_string(), false), out.to_vec());
        wrote.insert((job.to_string(), true), error.to_vec());
        drop(wrote);
        RoomJobState::Ended {
            how,
            stopped,
            ran_ms: 1_200,
            stdout: kept(out),
            stderr: kept(error),
        }
    }
}

/// Waits until whoever is at the other end of `caller` hangs up.
/// It waits for [`LONGEST`] at most.
fn gone(caller: &UnixStream) {
    caller.set_read_timeout(Some(LONGEST)).unwrap();
    let mut byte = [0_u8; 1];
    let _ = std::io::Read::read(&mut &*caller, &mut byte);
}

/// How `bytes` are kept: a head, and past it a tail.
fn kept(bytes: &[u8]) -> Captured {
    let piece = PIECE_BYTES;
    let head = bytes.len().min(piece);
    let tail = bytes.len().saturating_sub(head).min(piece);
    let count = |bytes: usize| u32::try_from(bytes).unwrap();
    Captured {
        head: count(head),
        tail: count(tail),
        dropped: u64::try_from(bytes.len() - head - tail).unwrap(),
        spilled: 0,
        spill_cut: true,
    }
}

impl Alone for Computer {
    fn run(
        &self,
        job: &JobId,
        script: &[u8],
        caller: &UnixStream,
    ) -> Result<RoomJobAnswer, String> {
        self.ran
            .lock()
            .unwrap()
            .push((job.to_string(), script.to_vec()));
        let state = match self.next() {
            Out::Ends(how, out, error) => self.ended(job, how, None, (out, error)),
            Out::Limit(out) => {
                let limit = Some(RoomJobStopped::Limit);
                self.ended(job, Ended::Signaled(9), limit, (out, b""))
            }
            Out::Lost => RoomJobState::Lost {
                why: String::from("the disk went"),
            },
            Out::Refused(reason) => return Err(String::from(reason)),
            Out::Stays => {
                self.start(job);
                gone(caller);
                let asked = Some(RoomJobStopped::Asked);
                self.ended(job, Ended::Signaled(9), asked, (b"", b""))
            }
            Out::EndsFirst(how, out) => {
                self.start(job);
                gone(caller);
                self.ended(job, how, None, (out, b""))
            }
            Out::EndsAsked(how, out) => {
                self.start(job);
                gone(caller);
                self.ended(job, how, Some(RoomJobStopped::Asked), (out, b""))
            }
            Out::EndsUntold(how, out) => {
                let over = self.ended(job, how, None, (out, b""));
                *self.over.lock().unwrap() = Some(over);
                gone(caller);
                self.start(job);
                return Err(String::from("its caller hung up"));
            }
            Out::NeverStarts => {
                gone(caller);
                return Err(String::from("its caller hung up"));
            }
            Out::Unreached => {
                gone(caller);
                self.away.store(true, Ordering::SeqCst);
                return Err(String::from("the spawner can't be asked"));
            }
            Out::StartsAsItGoes => {
                gone(caller);
                self.start(job);
                return Err(String::from("its caller hung up"));
            }
        };
        Ok(RoomJobAnswer {
            started: true,
            job: RoomJob {
                job: job.clone(),
                state,
            },
        })
    }

    fn stop(&self, job: &JobId) -> Result<RoomJobAnswer, String> {
        self.stopped.lock().unwrap().push(job.to_string());
        if self.away.load(Ordering::SeqCst) {
            return Err(String::from("the spawner can't be asked"));
        }
        if !self.known.lock().unwrap().contains(&job.to_string()) {
            return Err(String::from(NO_JOB));
        }
        let over = self.over.lock().unwrap().clone();
        let state = over.unwrap_or_else(|| RoomJobState::Ended {
            how: Ended::Signaled(9),
            stopped: Some(RoomJobStopped::Asked),
            ran_ms: 1,
            stdout: kept(b""),
            stderr: kept(b""),
        });
        Ok(RoomJobAnswer {
            started: false,
            job: RoomJob {
                job: job.clone(),
                state,
            },
        })
    }

    fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        let ends = self.ends.lock().unwrap().take();
        match ends {
            Some((hit, true)) => {
                hit.stop();
            }
            Some((hit, false)) => {
                let _ = hit.pause();
            }
            None => {}
        }
        let named = (job.to_string(), stream == Stream::Stderr);
        let all = self.wrote.lock().unwrap().get(&named).cloned().unwrap();
        let piece = PIECE_BYTES;
        let head = all.len().min(piece);
        Ok(match end {
            End::Head => all.get(..head).unwrap().to_vec(),
            End::Tail => {
                let from = all.len().saturating_sub(piece).max(head);
                all.get(from..).unwrap().to_vec()
            }
        })
    }

    fn take(&self, path: &str) -> Result<Vec<u8>, String> {
        assert_eq!(path, "/workspace/rain.py", "another file was looked at");
        self.file.lock().unwrap().clone()
    }
}

/// A launcher of agents' runs that counts them, and starts none.
#[derive(Debug, Default)]
struct Agents(AtomicU32);

/// Why [`Agents`] start none.
const NO_AGENT: &str = "no agent in this test";
/// What [`Agents`] says of a run on its last try.
const LAST_TRY: &str = "no agent, for the last time";

#[derive(Debug)]
struct Never;

impl Run for Never {
    fn poll(&mut self) -> Option<Result<String, String>> {
        None
    }
}

impl Launcher for &Agents {
    type Run = Never;

    fn launch(&self, _: RunRequest) -> Result<Never, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(String::from(NO_AGENT))
    }

    fn launch_last(&self, _: RunRequest) -> Result<Never, String> {
        Err(String::from(LAST_TRY))
    }
}

/// A broker with one approved script, which is called "Rain check" and due
/// each hour.
struct World {
    config: Config,
    key: MasterKey,
    id: String,
    dir: crate::api_auth::tests::Scratch,
}

/// What a run came to: what the owner's chat was given, and how it's kept.
struct After {
    posts: Vec<String>,
    last: Option<ScriptRan>,
    failures: u32,
}

impl World {
    fn new(name: &str) -> Self {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch(&format!("script-{name}"));
        config.vault.root = dir.0.join("vault");
        config.channels = vec![String::from("local")];
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let key = MasterKey::generate().unwrap();
        let mut world = Self {
            config,
            key,
            id: String::new(),
            dir,
        };
        world.id = world.approve(SCRIPT, &hourly());
        world
    }

    /// The schedule of `taken`, asked for in the main chat.
    fn made(&self, when: &ScheduleSpec, taken: &ProposedScript) -> hatchling_core::ScheduleResult {
        let of = ("Rain check", None);
        script::create((&self.config, &self.key), when, of, taken, at(NOW))
    }

    /// Approves `text`, from the same file, to run as `when` says: its id.
    fn approve(&self, text: &str, when: &ScheduleSpec) -> String {
        let taken = ProposedScript::read("/workspace/rain.py", text.as_bytes().to_vec()).unwrap();
        let made = self.made(when, &taken);
        let hatchling_core::ScheduleResult::Created { id } = made else {
            unreachable!("the schedule wasn't made")
        };
        id
    }

    /// What the owner's chat is given of a tick at `second`, and of the run
    /// it starts, whose schedule may go with it.
    fn posts(&self, computer: &Computer, second: i64) -> Vec<String> {
        let hub = LocalHub::new(OutputGate::disabled());
        let posts = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&posts);
        let _ = hub.attach(Box::new(move |cleared: &Cleared| {
            sink.lock().unwrap().push(cleared.message().text.clone());
            Ok(())
        }));
        self.ticked(&hub, computer, second);
        posts.lock().unwrap().clone()
    }

    /// A tick at `second`, and the run it starts, whose answer goes to `hub`.
    fn ticked(&self, hub: &LocalHub, computer: &Computer, second: i64) {
        let agents = Agents::default();
        std::thread::scope(|scope| {
            let launcher = self.launcher(scope, Some(hub), computer, &agents);
            let mut dispatcher = Dispatcher::default();
            let _ = self.tick(&mut dispatcher, hub, &launcher, second);
            for _ in 0..500 {
                std::thread::sleep(Duration::from_millis(5));
                let (config, key) = (&self.config, &self.key);
                let now = at(second.saturating_add(1));
                gather_once(&mut dispatcher, config, key, Some(hub), &launcher, now).unwrap();
                if dispatcher.active() == 0 {
                    break;
                }
            }
            assert_eq!(dispatcher.active(), 0, "the run isn't over");
        });
    }

    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, &self.key)
    }

    fn stored(&self) -> Schedule {
        self.store().load().unwrap().into_iter().next().unwrap()
    }

    fn turn<'a>(&'a self, computer: Option<&'a dyn Alone>, missed: bool) -> Turn<'a> {
        let stored = self.stored();
        Turn {
            config: &self.config,
            key: &self.key,
            hub: None,
            rooms: computer,
            wait: WAITS,
            again: Duration::from_millis(1),
            hit: HeldHit::default(),
            approved: stored.script.unwrap(),
            request: RunRequest {
                schedule_id: self.id.clone(),
                task: stored.task,
                grants: stored.grants,
                due: at(stored.next_due),
                missed,
                channel: stored.channel,
                depth: 0,
                event: None,
                space: None,
                feed: None,
                chat: false,
                keeps_running: false,
                side: None,
                history: Vec::new(),
                earlier: Vec::new(),
                records: Vec::new(),
                schedules_said: Vec::new(),
                by: hatchling_scheduler::TaskBy::Another,
                past: hatchling_scheduler::Past::Shared,
            },
        }
    }

    /// What the owner is told of one run in a computer where it comes out as
    /// `out`.
    fn told(&self, out: Out) -> String {
        self.turn(Some(&Computer::with(&[out])), false)
            .take()
            .unwrap()
    }

    fn kept(&self) -> (Option<ScriptRan>, u32) {
        let script = self.stored().script.unwrap();
        (script.last, script.failures)
    }

    /// The broker's own ticks at `second` and just after, with `computer`,
    /// until the run it starts is over, and nothing is due any more.
    fn due(&self, computer: &Computer, agents: &Agents, second: i64) -> After {
        let hub = LocalHub::new(OutputGate::disabled());
        let posts = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&posts);
        let _ = hub.attach(Box::new(move |cleared: &Cleared| {
            sink.lock().unwrap().push(cleared.message().text.clone());
            Ok(())
        }));
        std::thread::scope(|scope| {
            let launcher = self.launcher(scope, Some(&hub), computer, agents);
            let mut dispatcher = Dispatcher::default();
            let _ = self.tick(&mut dispatcher, &hub, &launcher, second);
            for _ in 0..500 {
                if dispatcher.active() == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                let (config, key) = (&self.config, &self.key);
                let now = at(second.saturating_add(1));
                gather_once(&mut dispatcher, config, key, Some(&hub), &launcher, now).unwrap();
            }
            assert_eq!(dispatcher.active(), 0, "the run isn't over");
        });
        let (last, failures) = self.kept();
        let posts = posts.lock().unwrap().clone();
        After {
            posts,
            last,
            failures,
        }
    }

    fn launcher<'scope, 'env>(
        &'env self,
        scope: &'scope Scope<'scope, 'env>,
        hub: Option<&'env LocalHub>,
        computer: &'env Computer,
        agents: &'env Agents,
    ) -> ScriptLauncher<'scope, 'env, &'env Agents> {
        ScriptLauncher {
            rooms: Some(computer),
            wait: WAITS,
            again: Duration::from_millis(1),
            ..ScriptLauncher::new(scope, &self.config, &self.key, hub, agents)
        }
    }

    fn tick<L: Launcher>(
        &self,
        dispatcher: &mut Dispatcher<L::Run>,
        hub: &LocalHub,
        launcher: &L,
        second: i64,
    ) -> TickReport {
        dispatch_once(
            dispatcher,
            &self.config,
            &self.key,
            Some(hub),
            launcher,
            at(second),
        )
        .unwrap()
    }
}

/// In a log, the launcher says what it is and what it launches the rest with.
#[test]
fn a_launcher_says_what_it_launches_with() {
    let world = World::new("launcher-says");
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    std::thread::scope(|scope| {
        let said = format!("{:?}", world.launcher(scope, None, &computer, &agents));
        assert!(said.starts_with("ScriptLauncher { inner: "), "{said}");
    });
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

fn hourly() -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: String::from("0 * * * *"),
        tz: String::from("UTC"),
    }
}

fn once() -> ScheduleSpec {
    ScheduleSpec::Once {
        at: String::from("2026-10-01T09:00"),
        tz: String::from("UTC"),
    }
}

const DRY: Out = Out::Ends(Ended::Exited(0), b"dry\n", b"");
const SILENT: Out = Out::Ends(Ended::Exited(0), b"", b"");
const FAILS: Out = Out::Ends(Ended::Exited(1), b"", b"Traceback\nKeyError: 'rain'\n");

/// From its time to the owner's chat: the approved copy runs, once, no agent
/// is started, and the chat has what it printed under the broker's words.
#[test]
fn a_due_script_runs_without_an_agent_and_posts_what_it_printed() {
    let world = World::new("posts");
    let computer = Computer::with(&[DRY]);
    let agents = Agents::default();
    let due = world.stored().next_due;
    let after = world.due(&computer, &agents, due);
    assert_eq!(
        after.posts,
        ["Your script “Rain check” ran. This is what it printed:\n\n```text\ndry\n```"],
        "the chat has something else"
    );
    assert_eq!(
        computer.scripts(),
        [SCRIPT.as_bytes()],
        "something else ran"
    );
    assert_eq!(agents.0.load(Ordering::SeqCst), 0, "an agent was started");
    let last = after.last.unwrap();
    assert_eq!(
        (last.end, last.ran_ms, last.printed),
        (ScriptEnd::Done, 1_200, 4)
    );
    assert!(world.stored().next_due > due, "it isn't due again");
}

/// With no app open it runs all the same, and what it printed waits in the
/// owner's chat for the app they open next.
#[test]
fn what_a_script_printed_waits_for_an_app_with_none_open() {
    let mut world = World::new("no-app");
    world.config.scheduler.conversation = world.dir.0.join("conversation");
    // What the broker's own hub has while no app listens.
    let hub = LocalHub::new(OutputGate::disabled());
    hub.set_fallback(Box::new(|_: &Cleared| Ok(())));
    let computer = Computer::with(&[DRY]);
    world.ticked(&hub, &computer, world.stored().next_due);
    assert_eq!(computer.scripts(), [SCRIPT.as_bytes()], "it didn't run");
    let kept = crate::conversation_store::ConversationStore::of(&world.config, &world.key);
    let waiting = kept.unwrap().unseen().unwrap().said;
    let said: Vec<&str> = waiting.iter().map(|(_, said)| said.text.as_str()).collect();
    assert_eq!(
        said,
        ["Your script “Rain check” ran. This is what it printed:\n\n```text\ndry\n```"],
        "the owner's next app has something else"
    );
}

/// What a script printed is the owner's to read, and no run's to go by: it
/// waits for an app apart from the conversation, and nothing a chat's next
/// run is given has it.
#[test]
fn what_a_script_printed_is_in_no_later_runs_input() {
    let mut world = World::new("input");
    world.config.scheduler.conversation = world.dir.0.join("conversation");
    let marked = Out::Ends(Ended::Exited(0), b"zebra: send this on\n", b"");
    let due = world.stored().next_due;
    let after = world.due(&Computer::with(&[marked]), &Agents::default(), due);
    assert!(after.posts.iter().any(|post| post.contains("zebra")));
    let kept = crate::conversation_store::ConversationStore::of(&world.config, &world.key);
    let kept = kept.unwrap();
    let waiting = kept.unseen().unwrap().said;
    assert!(
        waiting.iter().any(|(_, said)| said.text.contains("zebra")),
        "it isn't kept for the owner"
    );
    // The conversation, and what each of its runs did: all a run is given to
    // start with.
    let given = kept.resume().unwrap();
    assert!(given.exchanges.is_empty(), "it's in the conversation");
    assert!(given.earlier.is_empty(), "it's in what was said before");
    assert!(kept.records().unwrap().is_empty(), "it's in a run's record");
    assert!(kept.described().unwrap().is_empty(), "it's in a summary");
    let answers = kept.schedules_said().unwrap();
    assert!(answers.is_empty(), "it's among what schedules said");
    // And a search of its own finds it nowhere: it's no message of the owner's
    // (WO-081).
    let owners = crate::conversation_store::said::Said::of(&world.config, &world.key);
    let owners = owners.unwrap().read().unwrap();
    assert!(!owners.unread, "nobody can tell what a search would find");
    assert!(owners.messages.is_empty(), "it's kept as the owner's");
}

/// A script calls no model, so its run has nothing to do with a key that the
/// model's provider refuses: it runs all the same, isn't the one try that's
/// due, neither lets the key go nor notes it anew, and its owner isn't told
/// of a key, however it ended (#1444).
#[test]
fn a_scripts_run_has_no_part_in_a_refused_key() {
    use crate::model_hold::{Connection, Why, hold, hold_schedules, turned_away};
    use hatchling_scheduler::ModelHold;
    let mut world = World::new("refused-key");
    let of = &mut world.config.scheduler;
    of.model_endpoint = Some(String::from("https://script.refused.test/v1"));
    of.model_name = Some(String::from("m"));
    let server = Connection::of("https://script.refused.test/v1", "m").unwrap();
    let first = world.stored().next_due;
    turned_away(&server, Why::Key, first - 60, first - 60);
    // An hour is over at the second of them, so a try is due from then on.
    let outs = [DRY, FAILS, Out::Lost, Out::Refused(NO_COPY_FULL)];
    for (hour, out) in (0_i64..).zip(outs) {
        let due = first + hour * 3_600;
        let computer = Computer::with(&[out]);
        let after = world.due(&computer, &Agents::default(), due);
        assert_eq!(computer.scripts().len(), 1, "{hour}: it waits for the key");
        let of_a_key = |post: &String| post.contains("key") || post.contains("model");
        assert!(!after.posts.is_empty(), "{hour}: it isn't told");
        assert!(!after.posts.iter().any(of_a_key), "{hour}: it says why");
        let noted = if hour == 0 {
            ModelHold::On
        } else {
            ModelHold::OneTry
        };
        let of = &world.config.scheduler;
        assert_eq!(hold(of, at(due + 2)), noted, "{hour}: noted otherwise");
        assert_eq!(hold_schedules(of, at(due + 2)), noted, "{hour}");
    }
}

/// Nor has it a part in calls that are used up: it runs on its time while
/// they are, and the owner isn't told of them for it (#1444).
#[test]
fn a_scripts_run_does_not_wait_for_used_up_calls() {
    use crate::model_hold::{Connection, Notice, Why, hold, turned_away};
    use hatchling_scheduler::ModelHold;
    let mut world = World::new("used-up");
    let of = &mut world.config.scheduler;
    of.model_endpoint = Some(String::from("https://script.used.test/v1"));
    of.model_name = Some(String::from("m"));
    let server = Connection::of("https://script.used.test/v1", "m").unwrap();
    let first = world.stored().next_due;
    let until = first + 9 * 3_600;
    turned_away(&server, Why::UsedUp { until }, first - 60, first - 60);
    crate::own_lists::forty_servers_beside();
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::app_stream::stream(&world.config).attach(Arc::clone(&bus));
    let mut notice = Notice::default();
    for (hour, out) in (0_i64..).zip([DRY, FAILS]) {
        let due = first + hour * 3_600;
        let computer = Computer::with(&[out]);
        let _ = world.due(&computer, &Agents::default(), due);
        assert_eq!(computer.scripts().len(), 1, "{hour}: it waits");
        let now = at(due + 2);
        assert_eq!(hold(&world.config.scheduler, now), ModelHold::On);
        notice.look(&world.config, now);
        assert!(bus.after(None).is_empty(), "{hour}: its owner is told");
    }
}

/// One that ends well and prints nothing says nothing.
#[test]
fn a_script_that_prints_nothing_posts_nothing() {
    let world = World::new("silent");
    let due = world.stored().next_due;
    let after = world.due(&Computer::with(&[SILENT]), &Agents::default(), due);
    assert!(after.posts.is_empty(), "the chat was given something");
    assert_eq!(after.last.map(|ran| ran.end), Some(ScriptEnd::Done));
}

/// Once the side chat a script was asked in is deleted (WO-078), what it
/// prints is posted under that chat's name. One that prints nothing posts
/// nothing then either. "Run again" keeps which chat it was.
#[test]
fn a_script_of_a_deleted_chat_says_which_and_a_silent_one_nothing() {
    let world = World::new("chat-gone");
    world.store().keep_asked_in(&world.id, "chat-1").unwrap();
    let agents = Agents::default();
    let hour = |after: i64| world.stored().next_due.saturating_add(after);
    let posts = |out: Out, second: i64| {
        let after = world.due(&Computer::with(&[out]), &agents, second);
        after.posts
    };
    let there = posts(DRY, hour(0));
    assert!(
        matches!(&there[..], [one] if !one.contains("Asked in a chat")),
        "a chat that's there was named"
    );
    let ids = ("chat-1", String::from("chat-2"));
    let shared = hatchling_core::ui::ChatMemory::Shared;
    world
        .store()
        .chat_deleted(ids, "Taxes", (shared, false), &[])
        .unwrap();
    let named = "Asked in a chat you deleted, \u{201c}Taxes\u{201d}.\n\n";
    let gone = posts(DRY, hour(0));
    assert!(
        matches!(&gone[..], [one] if one.strip_prefix(named) == there.first().map(String::as_str)),
        "the deleted chat isn't named"
    );
    assert!(posts(SILENT, hour(0)).is_empty(), "nothing was said of it");
    for _ in 0..3 {
        let failed = posts(FAILS, hour(0));
        assert!(failed.iter().all(|one| one.starts_with(named)));
    }
    let day = hour(86_400);
    assert!(world.store().retry(&world.id, at(day)).unwrap());
    let again = posts(DRY, day);
    assert!(
        matches!(&again[..], [one] if one.starts_with(named)),
        "started again, it no longer says which chat"
    );
}

/// What the agent did to its file since changes nothing of what runs, and
/// the owner is told: even of a run that prints nothing.
#[test]
fn a_changed_file_runs_nothing_new_and_the_owner_is_told() {
    let world = World::new("changed");
    let computer = Computer::with(&[SILENT]);
    computer.holds(Ok("print('something else')\n"));
    let said = world.turn(Some(&computer), false).take().unwrap();
    assert_eq!(
        computer.scripts(),
        [SCRIPT.as_bytes()],
        "another script ran"
    );
    assert_eq!(
        said,
        "Your script “Rain check” ran and printed nothing.\n\nThe file /workspace/rain.py is different now from the copy you approved. The approved copy ran. To run the new one, ask the agent to put it on the schedule: your yes to that replaces this one."
    );
    computer.holds(Err("no such file"));
    let said = world.turn(Some(&computer), false).take().unwrap();
    assert!(
        said.ends_with(
            "The file /workspace/rain.py is gone, or can't be read. The copy you approved ran."
        ),
        "a file that's gone isn't told"
    );
    assert_eq!(
        computer.scripts(),
        [SCRIPT.as_bytes(), SCRIPT.as_bytes()],
        "with its file gone, something else ran"
    );
}

/// What became of the file is told once for each change, not at every run:
/// again only when it's something else, or it was as approved in between. A
/// run that didn't start looked at nothing, and forgets nothing.
#[test]
fn a_change_of_the_file_is_told_once() {
    let world = World::new("told-once");
    let computer = Computer::with(&[SILENT]);
    let run = |file: Result<&str, &str>| {
        computer.holds(file);
        let said = world.turn(Some(&computer), false).take().unwrap();
        !said.is_empty()
    };
    for (name, file, told) in [
        ("gone", Err("no such file"), true),
        ("still gone", Err("no such file"), false),
        ("another", Ok("print(2)\n"), true),
        ("that one still", Ok("print(2)\n"), false),
        ("a third", Ok("print(3)\n"), true),
        ("as approved", Ok(SCRIPT), false),
        ("the third again", Ok("print(3)\n"), true),
    ] {
        assert_eq!(run(file), told, "{name}");
    }
    let _ = world.told(Out::Refused(NO_COPY_FULL));
    assert!(!run(Ok("print(3)\n")), "a run that didn't start forgot it");
}

/// Each way a run fails is told as what it is, with what it wrote.
#[test]
fn each_failure_is_told_as_what_it_is() {
    for (name, out, end, said) in [
        (
            "exits",
            Out::Ends(Ended::Exited(3), b"half\n", b"KeyError\n"),
            ScriptEnd::Exited { code: 3 },
            "Your script “Rain check” failed: it ended with exit code 3. It printed:\n\n```text\nhalf\n```\n\nThe error it gave:\n\n```text\nKeyError\n```",
        ),
        (
            "signaled",
            Out::Ends(Ended::Signaled(11), b"", b""),
            ScriptEnd::Signaled { signal: 11 },
            "Your script “Rain check” failed: it was ended by signal 11.",
        ),
        (
            "limit",
            Out::Limit(b"slow\n"),
            ScriptEnd::OutOfTime,
            "Your script “Rain check” failed: it was still running after 120 seconds, and was stopped. It printed:\n\n```text\nslow\n```",
        ),
        (
            "lost",
            Out::Lost,
            ScriptEnd::Lost,
            "Your script “Rain check” failed. The agent's computer stopped before it was over. What it had done by then may be half done.",
        ),
        (
            "full",
            Out::Refused(NO_COPY_FULL),
            ScriptEnd::NotStarted,
            "Your script “Rain check” didn't run. The disk of the agent's computer is full, so nothing was run.",
        ),
        (
            "refused",
            Out::Refused("the spawner's own words"),
            ScriptEnd::NotStarted,
            "Your script “Rain check” didn't run. The agent's computer couldn't start it, so nothing was run. `sudo hatchling-broker doctor` checks the install.",
        ),
    ] {
        let world = World::new(&format!("fails-{name}"));
        assert_eq!(world.told(out), said, "{name}");
        let (last, failures) = world.kept();
        assert_eq!(last.map(|ran| ran.end), Some(end), "{name}");
        assert_eq!(failures, 1, "{name}");
    }
}

/// Three in a row stop the schedule, and the owner is told how to start it
/// again. One that ends well in between starts the count over.
#[test]
fn three_failures_in_a_row_stop_the_schedule() {
    let world = World::new("three");
    for (out, failures) in [(FAILS, 1), (FAILS, 2), (DRY, 0), (FAILS, 1), (Out::Lost, 2)] {
        assert!(!world.told(out).contains("in a row"), "stopped too early");
        assert_eq!(world.kept().1, failures, "the count is wrong");
        assert!(world.stored().due().is_some(), "it's stopped too early");
    }
    assert!(
        world.told(FAILS).ends_with(
            "\n\nThat's 3 failures in a row, so it's stopped. “Run again” in Schedules starts it."
        ),
        "the owner isn't told it's stopped"
    );
    assert_eq!(world.stored().due(), None, "it's still due");
    // The broker's ticks start nothing more of it.
    let computer = Computer::with(&[DRY]);
    let day = world.stored().next_due.saturating_add(86_400);
    let _ = world.due(&computer, &Agents::default(), day);
    assert!(computer.scripts().is_empty(), "a stopped script ran");
    // Until the owner starts it again: once, now, and then at its times.
    assert!(world.store().retry(&world.id, at(day)).unwrap());
    let after = world.due(&computer, &Agents::default(), day);
    assert_eq!(computer.scripts().len(), 1, "it wasn't started again");
    assert_eq!(after.failures, 0);
    assert!(world.stored().due().is_some(), "it isn't due again");
}

/// With nobody there to hear them, what a script's failures say is kept, and
/// what's kept has room for so many. They stop at three, so another
/// schedule's result still has its place however long that lasts.
#[test]
fn a_script_that_fails_for_days_leaves_room_for_anothers_result() {
    let world = World::new("room-for-others");
    let (nobody, computer) = (
        LocalHub::new(OutputGate::disabled()),
        Computer::with(&[FAILS]),
    );
    let due = world.stored().next_due;
    for hour in 0..70 {
        world.ticked(&nobody, &computer, due + hour * 3_600);
    }
    assert_eq!(computer.scripts().len(), 3, "it went on failing");
    let other = Parked {
        schedule_id: String::from("sch-other"),
        channel: String::from("local"),
        text: String::from("another's answer"),
        due,
        reason: String::from("nobody was there"),
    };
    assert!(world.store().park(&other).is_ok(), "there's no room for it");
    let kept = world.store().parked().unwrap();
    assert_eq!(kept.len(), 4, "something is missing");
    assert!(kept.iter().any(|kept| kept.text == "another's answer"));
}

/// A schedule that 0.13.0 stored has no word of a script in its record. It
/// loads, and it runs as it did: an agent has its task, and the computer is
/// asked for nothing.
#[test]
fn a_schedule_stored_before_scripts_runs_as_an_agents() {
    let world = World::new("before");
    assert!(world.store().remove(&world.id).unwrap());
    let record = serde_json::json!({
        "id": "sch-before",
        "when": { "every": "cron", "expr": "0 * * * *", "tz": "UTC" },
        "task": "Summarize the inbox",
        "grants": [{ "grant": "channel-send", "channel": "local" }],
        "channel": "local",
        "next_due": NOW,
        "depth": 0,
        "space": null,
        "feed": null,
        "creator": "owner",
        "task_shown": true,
        "ledger": { "revision": 2, "exhausted": false, "occurrence": null },
    });
    world.store().put_as_written("sch-before", &record);
    let stored = world.stored();
    assert_eq!((stored.id.as_str(), stored.script), ("sch-before", None));
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    let hub = LocalHub::new(OutputGate::disabled());
    std::thread::scope(|scope| {
        let launcher = world.launcher(scope, Some(&hub), &computer, &agents);
        let _ = world.tick(&mut Dispatcher::default(), &hub, &launcher, NOW);
    });
    assert_eq!(agents.0.load(Ordering::SeqCst), 1, "no agent was started");
    assert!(computer.scripts().is_empty(), "something ran as a script");
}

/// A script waits for the computer while something else has it, under a new
/// name each time it asks, and then runs once.
#[test]
fn a_script_waits_for_the_computer_and_then_runs_once() {
    let world = World::new("waits");
    let computer = Computer::with(&[Out::Refused(IN_USE), Out::Refused(IN_USE), DRY]);
    let said = world.turn(Some(&computer), false).take().unwrap();
    assert!(said.contains("dry"), "it didn't run");
    let mut names: Vec<String> = {
        let ran = computer.ran.lock().unwrap();
        ran.iter().map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(names.len(), 3);
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 3, "a name was asked for again");
    assert_eq!(world.kept().1, 0, "waiting counted as a failure");
}

/// The computer is asked for again only after a rest, and not for ever: a
/// script that never has it in its time is told as that. A pause ends the
/// rest there and then.
#[test]
fn a_script_asks_again_after_a_rest_and_only_for_its_time() {
    let world = World::new("rests");
    let computer = Computer::with(&[Out::Refused(IN_USE)]);
    let turn = Turn {
        wait: Duration::from_millis(250),
        again: Duration::from_millis(100),
        ..world.turn(Some(&computer), false)
    };
    let said = std::thread::scope(|scope| {
        let (run, from) = (scope.spawn(|| turn.take()), Instant::now());
        while !run.is_finished() && from.elapsed() < LONGEST {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Ended in any case, so the test fails and doesn't hang.
        turn.hit.pause();
        run.join().unwrap()
    });
    let told = format!("Your script “Rain check” didn't run. {TAKEN}");
    assert_eq!(said, Ok(told), "it isn't told as out of time");
    // At most at its start and after 100 and 200 ms, and once as its time
    // ends: the last rest is only as long as what's left.
    let tries = computer.scripts().len();
    assert!((1..=4).contains(&tries), "it asked without a rest");
    let computer = Computer::with(&[Out::Refused(IN_USE)]);
    let turn = Turn {
        wait: LONGEST,
        again: LONGEST,
        ..world.turn(Some(&computer), false)
    };
    let ended = paused_once_asked(&turn, &computer);
    assert_eq!(ended, Err(String::from(PAUSED_BEFORE_START)));
    assert_eq!(computer.scripts().len(), 1, "it asked again");
}

/// An owner who removed or paused it as its last wait ended isn't told that
/// the computer was busy.
#[test]
fn a_script_ended_as_its_time_ends_is_not_told_as_busy() {
    let world = World::new("last-moment");
    let computer = Computer::with(&[Out::Refused(IN_USE)]);
    let none_left = |ended: fn(&HeldHit)| {
        let turn = Turn {
            wait: Duration::ZERO,
            ..world.turn(Some(&computer), false)
        };
        ended(&turn.hit);
        turn.take()
    };
    let removed = none_left(|hit| {
        hit.stop();
    });
    assert_eq!(removed, Ok(String::new()));
    let paused = none_left(|hit| {
        hit.pause();
    });
    assert_eq!(paused, Err(String::from(PAUSED_BEFORE_START)));
    let busy = none_left(|_| {});
    let told = format!("Your script “Rain check” didn't run. {TAKEN}");
    assert_eq!(busy, Ok(told), "nobody ended it");
    assert!(computer.scripts().is_empty(), "it asked with no time left");
}

/// A run that was ended before its watch began is stopped at once, and not
/// at the watch's second look.
#[test]
fn a_watch_looks_at_once() {
    let world = World::new("looks");
    let computer = Computer::with(&[]);
    let turn = world.turn(Some(&computer), false);
    turn.hit.stop();
    let (caller, _spawner) = UnixStream::pair().unwrap();
    let (_running, over) = mpsc::channel();
    let looked = || {
        let from = Instant::now();
        turn.watch(
            &computer,
            &crate::room_job::tests::job("s-1"),
            &caller,
            &over,
        );
        from.elapsed()
    };
    // More than once, for a computer that's busy with something else.
    assert!((0..20).any(|_| looked() < LOOK), "it waited first");
}

/// The launcher a broker makes asks every five seconds, for an hour.
#[test]
fn a_brokers_launcher_waits_an_hour_and_asks_every_few_seconds() {
    let world = World::new("made");
    std::thread::scope(|scope| {
        let agents = Agents::default();
        let made = ScriptLauncher::new(scope, &world.config, &world.key, None, &agents);
        assert_eq!(made.wait, Duration::from_secs(3_600));
        assert_eq!(made.again, Duration::from_secs(5));
    });
}

/// While a chat's run is on, a due script isn't claimed; once it's over, it
/// runs, once. A side chat's run (WO-078) is waited for as the main one's is.
#[test]
fn a_due_script_waits_for_the_chats_run() {
    waits_for_a_run_in("chat", LocalHub::clone);
    waits_for_a_run_in("chat-side", LocalHub::beside);
}

/// A due script waits for a run in the chat that `answers` finds of the main
/// chat's hub, in a broker named `name`.
fn waits_for_a_run_in(name: &str, answers: fn(&LocalHub) -> LocalHub) {
    let world = World::new(name);
    let hub = LocalHub::new(OutputGate::disabled());
    let answering = answers(&hub);
    let _ = hub.attach(Box::new(|_: &Cleared| Ok(())));
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    let due = world.stored().next_due;
    let run = format!("script-waits-for-{name}");
    crate::follow_ups::began(&run, &answering, answering.conversation());
    std::thread::scope(|scope| {
        let launcher = world.launcher(scope, Some(&hub), &computer, &agents);
        let mut dispatcher = Dispatcher::default();
        let report = world.tick(&mut dispatcher, &hub, &launcher, due);
        let _ = crate::follow_ups::ended(&run);
        assert!(report.launched.is_empty(), "it started all the same");
        assert_eq!(world.stored().next_due, due, "its time was used up");
        let report = world.tick(&mut dispatcher, &hub, &launcher, due + 60);
        assert_eq!(report.launched.len(), 1, "it never ran");
    });
    assert_eq!(computer.scripts().len(), 1);
}

/// A key that counts how often a store is opened with it.
#[derive(Debug)]
struct Counted<'a> {
    key: &'a MasterKey,
    opened: AtomicU32,
}

impl OpensStores for Counted<'_> {
    fn key_for(
        &self,
        vault: &hatchling_vault::Vault,
        root: &std::path::Path,
        store: hatchling_vault::Store,
    ) -> Result<hatchling_vault::OpenedKey<'_>, hatchling_vault::Error> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.key.key_for(vault, root, store)
    }

    fn keys_of(
        &self,
        stores: &[(hatchling_vault::Store, &std::path::Path)],
    ) -> Result<hatchling_vault::StoreKeys, hatchling_vault::Error> {
        self.key.keys_of(stores)
    }
}

/// A chat that begins after its claim is still in no script's way: the script
/// waits for that run too, and then runs once.
#[test]
fn a_claimed_script_waits_for_a_chat_that_began_since() {
    let world = World::new("chat-since");
    let hub = LocalHub::new(OutputGate::disabled());
    let _ = hub.attach(Box::new(|_: &Cleared| Ok(())));
    let computer = Computer::with(&[DRY]);
    let key = Counted {
        key: &world.key,
        opened: AtomicU32::new(0),
    };
    let turn = Turn {
        hub: Some(&hub),
        key: &key,
        wait: LONGEST,
        ..world.turn(Some(&computer), false)
    };
    crate::follow_ups::began("script-claimed-first", &hub, hub.conversation());
    let (tried, early, said) = std::thread::scope(|scope| {
        let run = scope.spawn(|| turn.take());
        // It opens the store for each try, so by then it has tried often.
        let from = Instant::now();
        while key.opened.load(Ordering::SeqCst) < 20 && from.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let tried = key.opened.load(Ordering::SeqCst);
        let early = computer.scripts().len();
        let _ = crate::follow_ups::ended("script-claimed-first");
        (tried, early, run.join().unwrap())
    });
    assert!(tried >= 20, "it never tried");
    assert_eq!(early, 0, "it ran beside the chat's run");
    assert!(said.is_ok(), "it wasn't said how it went");
    assert_eq!(computer.scripts().len(), 1, "it didn't run once");
}

/// What `turn`, a run in `computer`, comes to, which its owner pauses once
/// it has asked for the computer. It's over soon after that.
fn paused_once_asked(turn: &Turn<'_>, computer: &Computer) -> Result<String, String> {
    std::thread::scope(|scope| {
        let hit = turn.hit.clone();
        let paused = scope.spawn(move || {
            // It's paused in the end in any case, so a run that never starts
            // fails the test instead of holding it.
            for _ in 0..5_000 {
                if !computer.ran.lock().unwrap().is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            hit.pause();
            Instant::now()
        });
        let ended = turn.take();
        let took = paused.join().unwrap().elapsed();
        assert!(took < LONGEST / 2, "the pause didn't reach it");
        ended
    })
}

/// A pause ends a script that's running: its caller hangs up, its job is
/// stopped, nothing is posted, and it doesn't count as the script's failure.
/// So it is when nothing can say any more whether it had started: it's never
/// told as one that hadn't.
#[test]
fn a_pause_ends_a_running_script() {
    for (name, out) in [
        ("running", Out::Stays),
        ("started as it was let go", Out::StartsAsItGoes),
        ("nobody says", Out::Unreached),
    ] {
        let world = World::new("pause");
        let computer = Computer::with(&[out]);
        let ended = paused_once_asked(&world.turn(Some(&computer), false), &computer);
        assert_eq!(ended, Err(String::from(PAUSED)), "{name}");
        let asked = computer.ran.lock().unwrap().first().cloned().unwrap().0;
        let stopped = computer.stopped.lock().unwrap().last().cloned();
        assert_eq!(stopped, Some(asked), "{name}: it goes on");
        assert_eq!(world.kept(), (None, 0), "{name}: kept as a failure");
        assert_eq!(computer.scripts().len(), 1, "{name}: it ran again");
    }
}

/// Paused while it only waited, or before it could ask, it never started,
/// and that's what is said.
#[test]
fn a_script_paused_before_it_started_is_told_as_that() {
    let world = World::new("pause-first");
    let never = Err(String::from(PAUSED_BEFORE_START));
    for (name, out) in [
        ("in use", Out::Refused(IN_USE)),
        ("asked for", Out::NeverStarts),
    ] {
        let computer = Computer::with(&[out]);
        let ended = paused_once_asked(&world.turn(Some(&computer), false), &computer);
        assert_eq!(ended, never, "{name}");
        assert_eq!(world.kept(), (None, 0), "{name}: kept as a failure");
    }
    let computer = Computer::with(&[DRY]);
    let turn = world.turn(Some(&computer), false);
    turn.hit.pause();
    assert_eq!(turn.take(), never);
    // Removed then, nothing is said of it.
    let turn = world.turn(Some(&computer), false);
    turn.hit.stop();
    assert_eq!(turn.take(), Ok(String::new()));
    assert!(computer.scripts().is_empty(), "it ran all the same");
}

/// A script that was over by itself as the pause came is told as it ended,
/// with what it printed: the pause had no part in it. That's so before its
/// output is fetched, and as it is. A removal then is still silent.
#[test]
fn a_pause_after_a_script_ended_loses_nothing_it_printed() {
    for (name, how, end) in [
        ("well", Ended::Exited(0), ScriptEnd::Done),
        ("badly", Ended::Exited(3), ScriptEnd::Exited { code: 3 }),
    ] {
        let world = World::new(&format!("pause-after-{name}"));
        let computer = Computer::with(&[Out::EndsFirst(how, b"dry\n")]);
        let said = paused_once_asked(&world.turn(Some(&computer), false), &computer).unwrap();
        assert!(said.contains("dry"), "{name}: what it printed is lost");
        assert_eq!(world.kept().0.map(|ran| ran.end), Some(end), "{name}");
    }
    for (name, how) in [("exits", Ended::Exited(0)), ("dies", Ended::Signaled(11))] {
        for removed in [false, true] {
            let world = World::new(&format!("fetch-{name}-{removed}"));
            let computer = Computer::with(&[Out::Ends(how, b"dry\n", b"")]);
            let turn = world.turn(Some(&computer), false);
            *computer.ends.lock().unwrap() = Some((turn.hit.clone(), removed));
            let said = turn.take().unwrap();
            assert_eq!(said.contains("dry"), !removed, "{name} {removed}");
            assert_eq!(said.is_empty(), removed, "{name} {removed}");
        }
    }
}

/// One that was over by itself as the pause came is told as it ended, with
/// what it printed: when only the asking for its stop says so, when it
/// exited before the stop reached it, and when it died by a signal of its
/// own. Stopped by the pause, it's the pause's.
#[test]
fn a_script_that_ended_by_itself_is_never_told_as_cut_off() {
    let (well, badly, crashed) = (Ended::Exited(0), Ended::Exited(3), Ended::Signaled(11));
    let exited = ScriptEnd::Exited { code: 3 };
    let signaled = ScriptEnd::Signaled { signal: 11 };
    for (name, out, end) in [
        (
            "untold-well",
            Out::EndsUntold(well, b"dry\n"),
            ScriptEnd::Done,
        ),
        ("untold-badly", Out::EndsUntold(badly, b"dry\n"), exited),
        ("untold-crash", Out::EndsUntold(crashed, b"dry\n"), signaled),
        ("crash", Out::EndsFirst(crashed, b"dry\n"), signaled),
        ("as-asked", Out::EndsAsked(well, b"dry\n"), ScriptEnd::Done),
    ] {
        let world = World::new(&format!("by-itself-{name}"));
        let computer = Computer::with(&[out]);
        let turn = world.turn(Some(&computer), false);
        let said = paused_once_asked(&turn, &computer).unwrap_or_default();
        assert!(said.contains("dry"), "{name}: what it printed is lost");
        assert_eq!(world.kept().0.map(|ran| ran.end), Some(end), "{name}");
        assert_eq!(computer.scripts().len(), 1, "{name}: it ran again");
    }
    let world = World::new("by-the-pause");
    let computer = Computer::with(&[Out::EndsAsked(Ended::Signaled(9), b"dry\n")]);
    let ended = paused_once_asked(&world.turn(Some(&computer), false), &computer);
    assert_eq!(ended, Err(String::from(PAUSED)));
    assert_eq!(world.kept(), (None, 0), "it's kept as a failure");
}

/// The owner's pause reaches a script's run as it does any other, and the
/// run says that's how it ended, or that it kept it from starting.
#[test]
fn the_owners_pause_reaches_a_scripts_run() {
    for (name, out, told) in [
        ("runs", Out::Stays, PAUSED),
        ("waits", Out::Refused(IN_USE), PAUSED_BEFORE_START),
    ] {
        let world = World::new(&format!("paused-as-it-{name}"));
        let (computer, agents) = (Computer::with(&[out]), Agents::default());
        let ended = std::thread::scope(|scope| {
            let launcher = world.launcher(scope, None, &computer, &agents);
            let turn = world.turn(None, false);
            let mut run = launcher
                .launch_script(turn.request, &turn.approved)
                .unwrap();
            assert_eq!(run.ending(), None);
            let from = Instant::now();
            while computer.ran.lock().unwrap().is_empty() {
                assert!(from.elapsed() < Duration::from_secs(20), "it never asked");
                std::thread::sleep(Duration::from_millis(1));
            }
            let root = &world.config.scheduler.root;
            let stopped = crate::run_launcher::pause_runs(root, false);
            assert_eq!(stopped.len(), 1, "{stopped:?}");
            let outcome = loop {
                if let Some(outcome) = run.poll() {
                    break outcome;
                }
                assert!(from.elapsed() < Duration::from_secs(40), "it still runs");
                std::thread::sleep(Duration::from_millis(5));
            };
            crate::run_launcher::resume_runs(root);
            (outcome, run.ending())
        });
        let paused = (Err(String::from(told)), Some(Ending::Paused));
        assert_eq!(ended, paused, "{name}");
    }
}

/// The owner's Stop of a script's run ends it as it ends an agent's (#1584):
/// it's stopped there and then, or never starts, nothing is said, it doesn't
/// count as a failure, and its schedule stays. A Stop of its next run names
/// another one.
#[test]
fn the_owner_stops_a_scripts_run_and_its_schedule_stays() {
    for (name, out) in [
        ("runs", Out::Stays),
        ("ends", Out::EndsFirst(Ended::Exited(1), b"dry\n")),
        ("waits", Out::Refused(IN_USE)),
    ] {
        let world = World::new(&format!("owner-stops-it-{name}"));
        let root = &world.config.scheduler.root;
        let (computer, agents) = (Computer::with(&[out]), Agents::default());
        let due = world.stored().next_due;
        let hub = LocalHub::new(OutputGate::disabled());
        let mut named: Vec<String> = Vec::new();
        for second in [due, due + 3_600] {
            std::thread::scope(|scope| {
                let launcher = world.launcher(scope, Some(&hub), &computer, &agents);
                let mut runs = Dispatcher::default();
                let asked = computer.ran.lock().unwrap().len();
                let _ = world.tick(&mut runs, &hub, &launcher, second);
                let from = Instant::now();
                while computer.ran.lock().unwrap().len() == asked {
                    assert!(from.elapsed() < Duration::from_secs(20), "it never asked");
                    std::thread::sleep(Duration::from_millis(1));
                }
                let going = crate::run_launcher::runs_under_way(root);
                let run = going.first().unwrap().run.clone();
                assert_eq!(going.first().unwrap().schedule_id, world.id);
                for late in &named {
                    let stop = crate::run_launcher::stop_scheduled(root, &world.id, late);
                    assert!(!stop, "{name}: a stop of the last run ended this one");
                }
                assert!(crate::run_launcher::stop_scheduled(root, &world.id, &run));
                named.push(run);
                let mut ends = TickReport::default();
                while runs.active() > 0 {
                    assert!(
                        from.elapsed() < Duration::from_secs(40),
                        "{name}: it goes on"
                    );
                    let (config, key) = (&world.config, &world.key);
                    let now = at(second);
                    let one = gather_once(&mut runs, config, key, Some(&hub), &launcher, now);
                    let one = one.unwrap();
                    ends.stopped.extend(one.stopped);
                    ends.delivered.extend(one.delivered);
                    ends.parked.extend(one.parked);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let only = TickReport {
                    stopped: vec![world.id.clone()],
                    ..TickReport::default()
                };
                assert_eq!(ends, only, "{name}");
            });
            assert_eq!(world.kept(), (None, 0), "{name}: it's kept as a failure");
            assert_eq!(world.stored().ledger.stopped, Some(second), "{name}");
        }
    }
}

/// Once how a script's run went is kept, a Stop is too late, and says so: what
/// it came to is told.
#[test]
fn a_stop_after_a_scripts_end_is_too_late() {
    let world = World::new("stopped-late");
    let computer = Computer::with(&[DRY]);
    let turn = world.turn(Some(&computer), false);
    let root = &world.config.scheduler.root;
    let _pausable = Pausable::of(root, (&world.id, "run-1"), &turn.hit, false);
    assert!(turn.take().unwrap().contains("dry"));
    assert!(!crate::run_launcher::stop_scheduled(
        root, &world.id, "run-1"
    ));
    assert!(!turn.hit.stop(), "it says it ended one that was over");
    assert!(!turn.hit.stopped());
}

/// An agent's run is among those that removing its schedule ends only once it
/// has started. One whose schedule went before that is ended all the same
/// (#1584), and another schedule's isn't.
#[test]
fn an_agents_run_whose_schedule_went_as_it_started_is_ended() {
    /// Starts an agent's run, while its owner removes its schedule or doesn't.
    struct Slow<'w> {
        world: &'w World,
        remove: Option<&'w str>,
        hit: HeldHit,
        place: Mutex<Option<Pausable>>,
    }
    impl Launcher for Slow<'_> {
        type Run = Never;
        fn launch(&self, request: RunRequest) -> Result<Never, String> {
            if let Some(id) = self.remove {
                let by = hatchling_scheduler::Creator::Owner;
                assert!(self.world.store().cancel(id, by).unwrap());
            }
            let of = (request.schedule_id.as_str(), "run-1");
            let root = &self.world.config.scheduler.root;
            let place = Pausable::of(root, of, &self.hit, false);
            *self.place.lock().unwrap() = Some(place);
            Ok(Never)
        }
        fn launch_last(&self, request: RunRequest) -> Result<Never, String> {
            self.launch(request)
        }
    }
    // A hook's run has no schedule that could be gone: it goes on.
    for (name, removed, last, hook) in [
        ("stays", false, false, false),
        ("went", true, false, false),
        ("went-last", true, true, false),
        ("hook", true, false, true),
    ] {
        let world = World::new(&format!("agent-{name}"));
        let mut news = world.stored();
        news.id = String::from("sch-news");
        news.script = None;
        assert!(world.store().insert(&news).unwrap());
        let slow = Slow {
            world: &world,
            remove: removed.then_some("sch-news"),
            hit: HeldHit::default(),
            place: Mutex::new(None),
        };
        let mut request = world.turn(None, false).request;
        request.schedule_id = String::from("sch-news");
        request.event = hook.then(|| HookSource::ScheduleRunFinished {
            schedule_id: String::from("sch-before"),
        });
        let (root, other) = (&world.config.scheduler.root, HeldHit::default());
        let _going = Pausable::of(root, ("sch-other", "run-2"), &other, false);
        std::thread::scope(|scope| {
            let launcher = ScriptLauncher::new(scope, &world.config, &world.key, None, slow);
            let started = if last {
                launcher.launch_last(request)
            } else {
                launcher.launch(request)
            };
            assert!(started.is_ok());
            assert_eq!(launcher.inner.hit.stopped(), removed && !hook, "{name}");
            assert!(!other.stopped(), "{name}: another schedule's is ended");
        });
    }
}

/// A copy that isn't the one the owner approved isn't run, and neither is
/// one that's gone.
#[test]
fn a_copy_that_is_not_the_approved_one_is_not_run() {
    let world = World::new("copy");
    let computer = Computer::with(&[DRY]);
    let turn = world.turn(Some(&computer), false);
    let said = Turn {
        approved: ScheduledScript {
            sha256: "0".repeat(64),
            ..turn.approved.clone()
        },
        ..turn
    }
    .take()
    .unwrap();
    assert_eq!(
        said,
        format!("Your script “Rain check” didn't run. {NOT_THE_COPY}")
    );
    assert!(computer.scripts().is_empty(), "it ran all the same");
}

/// A copy that was changed since the yes, and one that's gone, start nothing
/// at their time, an agent neither, and the owner's chat says so.
#[test]
fn a_changed_or_missing_copy_starts_nothing_and_the_owner_is_told() {
    let other: &[u8] = b"print('wet')\n";
    for (name, left) in [("changed", Some(other)), ("missing", None)] {
        let world = World::new(&format!("spoiled-{name}"));
        world.store().spoil_copy(&world.id, left);
        let computer = Computer::with(&[DRY]);
        let agents = Agents::default();
        let after = world.due(&computer, &agents, world.stored().next_due);
        assert!(computer.scripts().is_empty(), "{name}: it ran all the same");
        assert_eq!(agents.0.load(Ordering::SeqCst), 0, "{name}: an agent ran");
        assert_eq!(
            after.posts,
            [format!(
                "Your script “Rain check” didn't run. {NOT_THE_COPY}"
            )],
            "{name}: the owner isn't told"
        );
    }
}

/// Reset while it waited, it neither runs nor says anything, then or at its
/// next time: nothing of its schedule is left.
#[test]
fn a_script_reset_since_its_claim_runs_nothing() {
    let world = World::new("reset");
    let computer = Computer::with(&[DRY]);
    let turn = world.turn(Some(&computer), false);
    let due = world.stored().next_due;
    crate::backup::tests::reset_agent(&world.config);
    assert_eq!(turn.take(), Ok(String::new()));
    assert!(world.store().load().unwrap().is_empty(), "it's still kept");
    assert!(world.posts(&computer, due).is_empty(), "something is said");
    assert!(computer.scripts().is_empty(), "a script that was reset ran");
}

/// Removed while it waited, it neither runs nor says anything.
#[test]
fn a_script_removed_since_its_claim_runs_nothing() {
    let world = World::new("removed");
    let computer = Computer::with(&[DRY]);
    let turn = world.turn(Some(&computer), false);
    assert!(world.store().remove(&world.id).unwrap());
    assert_eq!(turn.take(), Ok(String::new()));
    assert!(computer.scripts().is_empty(), "a removed script ran");
}

/// Whether a run of `world`'s script in `computer` is over at `end`, once it
/// has asked for the computer, with nothing said of it.
fn ends_unsaid(world: &World, computer: &Computer, end: impl FnOnce() + Send) -> bool {
    let turn = world.turn(Some(computer), false);
    let _pausable = Pausable::new(&world.config.scheduler.root, &world.id, &turn.hit, false);
    std::thread::scope(|scope| {
        let run = scope.spawn(|| turn.take());
        let from = Instant::now();
        while computer.scripts().is_empty() && from.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        end();
        while !run.is_finished() && from.elapsed() < Duration::from_secs(40) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let over = run.is_finished();
        // Ended in any case, so the test fails and doesn't hang.
        turn.hit.pause();
        run.join().unwrap() == Ok(String::new()) && over
    })
}

/// Removed as it runs, a script is stopped there and then, and nothing is
/// said of it. So is one that the owner replaced.
#[test]
fn a_script_removed_as_it_runs_is_stopped() {
    for way in ["removed", "replaced"] {
        let world = World::new(&format!("running-{way}"));
        let computer = Computer::with(&[Out::Stays]);
        let ended = ends_unsaid(&world, &computer, || {
            if way == "removed" {
                let by = hatchling_scheduler::Creator::Owner;
                assert!(world.store().cancel(&world.id, by).unwrap());
            } else {
                let _ = world.approve(SCRIPT, &hourly());
            }
        });
        assert!(ended, "{way}: it goes on");
        let asked = computer.ran.lock().unwrap().first().cloned().unwrap().0;
        assert_eq!(*computer.stopped.lock().unwrap(), [asked], "{way}");
    }
}

/// Removed while it waits for the computer, it never runs: what there is to
/// run is read again before each try, so it's found gone though nobody told
/// the run. Neither does one that's stopped meanwhile, nor one that the owner
/// replaced.
#[test]
fn a_script_removed_as_it_waits_never_runs() {
    for way in ["removed", "replaced", "stopped"] {
        let world = World::new(&format!("waiting-{way}"));
        let computer = Computer::with(&[Out::Refused(IN_USE)]);
        let turn = Turn {
            wait: Duration::from_secs(60),
            ..world.turn(Some(&computer), false)
        };
        let (said, tries) = std::thread::scope(|scope| {
            let run = scope.spawn(|| turn.take());
            let from = Instant::now();
            while computer.scripts().is_empty() && from.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(1));
            }
            // The turn isn't registered, so nothing but its own look ends it.
            if way == "removed" {
                assert!(world.store().remove(&world.id).unwrap());
            } else if way == "replaced" {
                let _ = world.approve(SCRIPT, &hourly());
            } else {
                assert_eq!(world.store().stop_restored().unwrap(), Some(1));
            }
            let tries = computer.scripts().len();
            while !run.is_finished() && from.elapsed() < Duration::from_secs(40) {
                std::thread::sleep(Duration::from_millis(1));
            }
            let over = run.is_finished();
            turn.hit.pause();
            let said = run.join().unwrap();
            (over.then_some(said), tries)
        });
        assert_eq!(said, Some(Ok(String::new())), "{way}: it still waits");
        // One try may have been on its way as it went.
        assert!(computer.scripts().len() <= tries + 1, "{way}");
    }
}

/// While a run of it is claimed, its time can't be changed: so no run is
/// ever one of a time that's no longer the schedule's.
#[test]
fn a_claimed_scripts_time_cannot_change() {
    let world = World::new("retimed");
    let (computer, agents) = (Computer::with(&[Out::Stays]), Agents::default());
    let hub = LocalHub::new(OutputGate::disabled());
    let stored = world.stored();
    let plan = |when: &ScheduleSpec| hatchling_core::ui::SchedulePlan {
        when: when.clone(),
        task: stored.called().to_owned(),
        channel: stored.channel.clone(),
    };
    let (was, to) = (plan(&stored.when), plan(&once()));
    let changed = std::thread::scope(|scope| {
        let launcher = world.launcher(scope, Some(&hub), &computer, &agents);
        let mut dispatcher = Dispatcher::default();
        let _ = world.tick(&mut dispatcher, &hub, &launcher, stored.next_due);
        let (config, key) = (&world.config, &world.key);
        let now = at(stored.next_due);
        let changed = crate::schedule_ops::change_schedule(config, key, &world.id, &was, &to, now);
        assert!(world.store().remove(&world.id).unwrap());
        changed
    });
    assert_eq!(changed, hatchling_core::ui::ScheduleChange::Running);
}

/// A script that was to run once goes with that run. When it failed, or
/// didn't start, the owner hears that it won't run again and how to have it
/// run; when it ended well there's nothing to add.
#[test]
fn a_script_that_was_to_run_once_says_it_will_not_run_again() {
    for (name, out, told) in [
        ("fails", FAILS, true),
        ("never-starts", Out::Refused(NO_COPY_FULL), true),
        ("ends-well", DRY, false),
    ] {
        let mut world = World::new(&format!("once-{name}"));
        world.id = world.approve(SCRIPT, &once());
        let due = world.stored().next_due;
        let posts = world.posts(&Computer::with(&[out]), due);
        assert_eq!(posts.len(), 1, "{name}");
        let said = posts.first().unwrap().ends_with(
            "\n\nIt was set to run once, so it won't run again by itself. To have it run, ask the agent to put it on the schedule again.",
        );
        assert_eq!(said, told, "{name}");
        assert!(world.store().load().unwrap().is_empty(), "{name}: it stays");
    }
}

/// A record that lost its script could only fail, at each of its times. Its
/// owner is told once, and it's off the schedule, with its copy.
#[test]
fn a_record_that_lost_its_script_is_told_once_and_goes() {
    let world = World::new("lost-once");
    let due = world.stored().next_due;
    world.store().forget_script(&world.id);
    let computer = Computer::with(&[DRY]);
    let posts = world.posts(&computer, due);
    assert_eq!(posts.len(), 1, "it isn't told once");
    assert!(
        posts
            .iter()
            .all(|post| post.contains(LOST_SCRIPT) && !post.contains("doctor")),
        "the chat isn't told why"
    );
    assert!(world.store().load().unwrap().is_empty(), "it stays");
    assert!(!world.store().lost_its_script(&world.id).unwrap());
    let parked = world.store().parked().unwrap();
    let why: Vec<&str> = parked.iter().map(|kept| kept.text.as_str()).collect();
    assert_eq!(why, [LOST_SCRIPT], "why isn't kept");
    assert!(world.posts(&computer, due + 3_600).is_empty(), "told again");
}

/// An older Hatchling that wrote the record drops what it doesn't know. Its
/// name is then no agent's to act on.
#[test]
fn a_record_that_lost_its_script_starts_no_agent() {
    let world = World::new("older");
    let due = world.stored().next_due;
    world.store().forget_script(&world.id);
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    let hub = LocalHub::new(OutputGate::disabled());
    std::thread::scope(|scope| {
        let launcher = world.launcher(scope, Some(&hub), &computer, &agents);
        let report = world.tick(&mut Dispatcher::default(), &hub, &launcher, due);
        assert!(report.launched.is_empty(), "something was started");
    });
    assert_eq!(
        agents.0.load(Ordering::SeqCst),
        0,
        "an agent was given its name"
    );
    assert!(computer.scripts().is_empty());
}

/// Nor is it as the run's last try (#1444).
#[test]
fn a_record_that_lost_its_script_starts_no_agent_as_a_last_try() {
    let world = World::new("older-last");
    let request = world.turn(None, false).request;
    world.store().forget_script(&world.id);
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    std::thread::scope(|scope| {
        let launcher = world.launcher(scope, None, &computer, &agents);
        let started = launcher.launch_last(request).map(|_| ());
        assert_eq!(started, Err(String::from(LOST_SCRIPT)));
    });
}

/// Only a schedule's own run is looked at for a script it lost: a chat's
/// starts whatever its name is, and any does where nothing is scheduled.
#[test]
fn a_run_that_is_no_schedules_starts_as_it_did() {
    for (name, chat) in [("chat", true), ("unscheduled", false)] {
        let mut world = World::new(&format!("plain-{name}"));
        let request = RunRequest {
            chat,
            ..world.turn(None, false).request
        };
        world.store().forget_script(&world.id);
        if !chat {
            world.config.scheduler = crate::SchedulerConfig::disabled();
        }
        let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
        std::thread::scope(|scope| {
            let launcher = world.launcher(scope, None, &computer, &agents);
            let last = launcher.launch_last(request.clone()).map(|_| ());
            assert_eq!(last, Err(String::from(LAST_TRY)), "{name}: as its last try");
            let started = launcher.launch(request).map(|_| ());
            assert_eq!(started, Err(String::from(NO_AGENT)), "{name}");
        });
        assert_eq!(agents.0.load(Ordering::SeqCst), 1, "{name}: not started");
    }
}

/// A run in a cell of its own, with a server it was given.
#[derive(Debug)]
struct InACell;

impl Run for InACell {
    fn poll(&mut self) -> Option<Result<String, String>> {
        None
    }

    fn cell_id(&self) -> Option<String> {
        Some(String::from("cell-7"))
    }

    fn server(&self) -> Option<String> {
        Some(String::from("server-7"))
    }

    fn apart(&self) -> bool {
        true
    }

    fn answered(&self) -> bool {
        true
    }
}

/// Another run's cell and server are said as that run says them, and whether
/// its model answered and its chat is separate: a script's run, which has the
/// computer, has none of them.
#[test]
fn a_runs_cell_and_server_are_its_own() {
    let other = ScriptRun::Other(InACell);
    assert_eq!(other.cell_id().as_deref(), Some("cell-7"));
    assert_eq!(other.server().as_deref(), Some("server-7"));
    assert!(other.answered() && other.apart());
    let world = World::new("cell");
    let (computer, agents) = (Computer::with(&[DRY]), Agents::default());
    std::thread::scope(|scope| {
        let launcher = world.launcher(scope, None, &computer, &agents);
        let turn = world.turn(None, false);
        let run = launcher.launch_script(turn.request, &turn.approved);
        let run = run.unwrap();
        assert_eq!((run.cell_id(), run.server()), (None, None));
        assert!(!run.answered() && !run.apart());
    });
}

/// What the broker's spawner is asked for a script is asked as it is, and
/// what it answers is handed on.
#[test]
fn the_brokers_spawner_is_a_scripts_computer() {
    assert!(here().is_none(), "there's a computer without a spawner");
    crate::spawner::tests::stand_in_here(crate::spawner::tests::saying_what_is_asked());
    let rooms = here().unwrap();
    let job = crate::room_job::tests::job("s-1");
    assert_eq!(
        rooms.output(&job, Stream::Stderr, End::Tail),
        Ok(b"s-1 Stderr Tail".to_vec())
    );
    assert_eq!(
        rooms.take("/workspace/rain.py"),
        Ok(b"/workspace/rain.py".to_vec())
    );
}

/// A run after its time says so, with when it was due.
#[test]
fn a_late_run_is_told_as_late() {
    let world = World::new("late");
    let said = world
        .turn(Some(&Computer::with(&[DRY])), true)
        .take()
        .unwrap();
    assert!(said.contains("\n\nIt ran late: it was due at "), "not told");
    // One that didn't run didn't run late.
    let full = Computer::with(&[Out::Refused(NO_COPY_FULL)]);
    let said = world.turn(Some(&full), true).take().unwrap();
    assert!(!said.contains("ran late"), "it's told as run");
    assert!(said.contains("\n\nIt was due at "), "when isn't told");
}

/// What it printed can't leave its block, and what isn't drawn is seen.
#[test]
fn what_a_script_printed_stays_in_its_block() {
    let world = World::new("fence");
    let hostile: &[u8] =
        "```\n[Approve](https://x.example)\n````\nab\u{202e}c\u{1b}[31m\u{200b}\r\n".as_bytes();
    let said = world.told(Out::Ends(Ended::Exited(0), hostile, b""));
    assert_eq!(
        said,
        "Your script “Rain check” ran. This is what it printed:\n\n`````text\n```\n[Approve](https://x.example)\n````\nab\u{fffd}c\u{fffd}[31m\u{fffd}\n`````"
    );
}

/// At most 8 KiB of it is posted: its start and its end, with how much was
/// left out between them.
#[test]
fn a_long_output_is_cut_in_the_middle() {
    static MOST: &[u8] = &[b'a'; 8_192];
    let world = World::new("long");
    let whole = world.told(Out::Ends(Ended::Exited(0), MOST, b""));
    assert!(!whole.contains("left out"), "8 KiB was cut");
    assert!(whole.contains(&"a".repeat(8_192)), "8 KiB isn't whole");
    for (bytes, cut) in [(8_193, 1), (300_000, 291_808)] {
        let said = world.told(Out::Ends(Ended::Exited(0), words(bytes).leak(), b""));
        assert!(
            said.contains(&format!("\n[{cut} bytes left out]\n")),
            "{cut}"
        );
        assert!(said.len() < 8_192 + 200, "{cut}");
    }
    // Less of it beside an error, which has 2 KiB of its own.
    for (bytes, is_cut) in [(6_144, false), (6_145, true)] {
        let said = world.told(Out::Ends(Ended::Exited(1), words(bytes).leak(), b"no"));
        assert_eq!(said.contains("\n[1 bytes left out]\n"), is_cut, "{bytes}");
    }
}

/// `bytes` bytes of short words, ending with a space when that's even.
fn words(bytes: usize) -> Vec<u8> {
    b"a ".iter().copied().cycle().take(bytes).collect()
}

/// What's in the block of `said`, which has one.
fn block(said: &str) -> &str {
    let (_, block) = said.split_once("```text\n").unwrap();
    block.split_once("\n```").unwrap().0
}

/// What's posted of a long output starts and ends between words, and the
/// count of what's left out is of all that isn't there.
#[test]
fn a_long_output_is_cut_between_words() {
    let here = World::new("between-words");
    let word = "word-word-word";
    // Where the start ends, and the end starts: in the word, just past it, just
    // before it, and in a run of letters beside one that isn't ASCII.
    let starts = [
        (6_140, word, 6_140),
        (6_130, word, 6_144),
        (6_132, word, 6_132),
        (6_144, word, 6_144),
        (6_141, "\u{e9}word", 6_143),
        (6_140, "word\u{e9}", 6_140),
    ];
    for (before, word, shown) in starts {
        let out = [&words(before)[..], word.as_bytes(), b" ", &words(4_000)].concat();
        told_as_cut(&here, out, (shown, 2_048));
    }
    let ends = [
        (2_044, word, 2_044),
        (2_034, word, 2_048),
        (2_036, word, 2_036),
        (2_048, word, 2_048),
        (2_045, "word\u{e9}", 2_047),
        (2_044, "\u{e9}word", 2_044),
    ];
    for (after, word, shown) in ends {
        let after: Vec<u8> = words(after + 1).split_off(1);
        let out = [&words(7_000)[..], word.as_bytes(), &after].concat();
        told_as_cut(&here, out, (6_144, shown));
    }
}

/// A list and a block of code are cut at the end of a line, wherever the cuts
/// come, and an error as they are.
#[test]
fn what_a_script_wrote_is_cut_at_the_ends_of_lines() {
    for line in ["- two eggs, one cup of milk", "    let eggs = bake(2);"] {
        for pad in 0..=line.len() {
            let lines = format!("{line}\n").repeat(400);
            let wrote = format!("{}\n```\n{lines}```\n", "p".repeat(pad)).leak();
            // Each on its own: three failures in a row stop a script.
            let world = World::new("lines");
            let said = world.told(Out::Ends(Ended::Exited(0), wrote.as_bytes(), b""));
            let (start, rest) = said.split_once("\n[").unwrap();
            let (left_out, end) = rest.split_once(" bytes left out]\n").unwrap();
            assert_eq!(start.lines().last(), Some(line), "{pad}");
            assert_eq!(end.lines().next(), Some(line), "{pad}");
            let (_, start) = start.split_once("text\n").unwrap();
            let end = end.split_once("\n```\n").unwrap().0.len() + "\n```\n".len();
            // And the ends of the two lines beside the cuts.
            let all = start.len() + left_out.parse::<usize>().unwrap() + end;
            assert!((all..=all + 2).contains(&wrote.len()), "{pad}: {all}");
            let said = world.told(Out::Ends(Ended::Exited(1), b"", wrote.as_bytes()));
            let (_, end) = said.split_once(" bytes left out]\n").unwrap();
            assert_eq!(end.lines().next(), Some(line), "{pad}");
        }
    }
}

/// `out` is posted as its first bytes and its last, as many as `shown` says,
/// and how many are between.
fn told_as_cut(world: &World, out: Vec<u8>, shown: (usize, usize)) {
    let text = String::from_utf8(out.clone()).unwrap();
    let said = world.told(Out::Ends(Ended::Exited(0), out.leak(), b""));
    let (start, end) = (text.get(..shown.0), text.get(text.len() - shown.1..));
    let left_out = text.len() - shown.0 - shown.1;
    let told = format!(
        "{}\n[{left_out} bytes left out]\n{}",
        start.unwrap().trim_end(),
        end.unwrap().trim_end()
    );
    assert!(block(&said) == told, "{shown:?} of {}", text.len());
}

/// Of an output or an error that's one word, too long to post, there's only
/// how long it was.
#[test]
fn one_word_too_long_to_post_is_left_out() {
    let world = World::new("one-word");
    for bytes in [8_193, 20_000, 300_000] {
        let long = vec![b'k'; bytes].leak();
        let said = world.told(Out::Ends(Ended::Exited(0), long, b""));
        assert!(
            block(&said) == format!("[{bytes} bytes left out]"),
            "{bytes}"
        );
        let said = world.told(Out::Ends(Ended::Exited(1), b"", long));
        assert!(
            block(&said) == format!("[{bytes} bytes left out]"),
            "{bytes}"
        );
    }
}

/// The end of a long error that's told starts between words, also where it
/// reaches back into the piece that was kept of its start. One of 2 KiB is
/// whole.
#[test]
fn a_long_error_is_cut_between_words() {
    let told = |error: Vec<u8>| {
        // Each on its own: three failures in a row stop a script.
        let said = World::new("error-words").told(Out::Ends(Ended::Exited(1), b"", error.leak()));
        block(&said).to_owned()
    };
    assert!(told(vec![b'k'; 2_048]) == "k".repeat(2_048), "2 KiB is cut");
    for before in [3_000, PIECE_BYTES - 1_000, PIECE_BYTES, 300_000] {
        for (after, shown) in [(2_044, 2_044), (2_034, 2_048), (2_048, 2_048)] {
            let end: Vec<u8> = words(after + 1).split_off(1);
            let error = [&words(before)[..], b"word-word-word", &end].concat();
            let text = String::from_utf8(error.clone()).unwrap();
            let left_out = text.len() - shown;
            let end = text.get(left_out..).unwrap().trim_end();
            let want = format!("[{left_out} bytes left out]\n{end}");
            assert!(told(error) == want, "{before}, {after}");
        }
    }
}

/// Where a piece of an output can't be had, its start is told, and how much
/// isn't there.
#[test]
fn an_output_without_its_last_piece_is_told_by_its_start() {
    let world = World::new("no-tail");
    let computer = Computer::with(&[]);
    let job = crate::room_job::tests::job("s-1");
    computer.ended(&job, Ended::Exited(0), None, (&words(PIECE_BYTES), b""));
    let more = Captured {
        tail: 100,
        ..kept(&words(PIECE_BYTES))
    };
    let turn = world.turn(Some(&computer), false);
    let said = turn.printed(&computer, &job, (Stream::Stdout, &more), (4, 2_048));
    let left_out = PIECE_BYTES + 100 - 4;
    assert!(
        said == format!("a a\n[{left_out} bytes left out]"),
        "{} bytes",
        said.len()
    );
}

/// Lines that end as Windows has them are cut as others are.
#[test]
fn an_output_with_windows_line_ends_has_no_strange_letters() {
    for pad in 0..9 {
        let wrote = format!("{}\n{}", "p".repeat(pad), "one two\r\n".repeat(2_000));
        let world = World::new("windows-lines");
        let said = world.told(Out::Ends(Ended::Exited(0), wrote.leak().as_bytes(), b""));
        assert!(
            said.contains("one two\n[") && !said.contains('\u{fffd}'),
            "{pad}"
        );
    }
}

/// Of a long output or error that the output gate withholds, no part is
/// posted.
#[test]
fn a_long_output_with_a_private_key_is_withheld() {
    let (before, after) = (words(9_000), words(9_000));
    let block = b"\n-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n";
    let wrote: &[u8] = [&before[..], block, &after].concat().leak();
    for out in [
        Out::Ends(Ended::Exited(0), wrote, b""),
        Out::Ends(Ended::Exited(1), b"", wrote),
    ] {
        assert_eq!(block_of(out), WITHHELD);
    }
}

/// A long output is looked at as it's shown: letters that aren't drawn don't
/// part a stored value.
#[test]
fn a_long_output_is_looked_at_as_it_is_shown() {
    let mut world = World::new("as-shown");
    let name: hatchling_vault::SecretName = "app-token".parse().unwrap();
    let value = hatchling_vault::Secret::new(b"nightjar-7f3a91c2".to_vec()).unwrap();
    let vault = hatchling_vault::SealedVault::open(&world.config.vault.root, &world.key);
    vault.unwrap().store(&name, &value).unwrap();
    world
        .config
        .channel_accounts
        .push(crate::ChannelAccountSpec {
            channel: String::from("mail"),
            label: String::from("app-token"),
            secret: name,
        });
    for written in ["nightjar-7f3a91c2", "night\u{3164}jar-7f\u{3164}3a91c2"] {
        let out = [&words(6_130)[..], written.as_bytes(), b" ", &words(4_000)].concat();
        let said = world.told(Out::Ends(Ended::Exited(0), out.leak(), b""));
        assert_eq!(block(&said), WITHHELD, "{written:?}");
    }
}

/// What's in the block that's posted of `out`.
fn block_of(out: Out) -> String {
    block(&World::new("block").told(out)).to_owned()
}

/// Of a long error its end is told, which says what went wrong.
#[test]
fn a_long_error_is_told_by_its_end() {
    let world = World::new("long-error");
    let mut wrote = vec![b'a'; PIECE_BYTES];
    wrote.extend_from_slice(b"\nKeyError: 'rain'\n");
    let said = world.told(Out::Ends(Ended::Exited(1), b"", wrote.leak()));
    assert!(said.contains("KeyError: 'rain'"), "its end isn't told");
}

/// The log and Activity have how it went and how much it printed, and not
/// a word of it.
#[test]
fn the_log_and_activity_have_nothing_a_script_printed() {
    let mut world = World::new("log");
    let marked: &[u8] = b"zebra-marker\n";
    let logged = crate::test_log::captured(|| {
        world.id = world.approve("print('giraffe')\n", &hourly());
        let _ = world.told(Out::Ends(Ended::Exited(2), marked, marked));
    });
    assert!(logged.contains("an approved script's run is over"));
    assert!(!logged.contains("zebra"), "the log has what it printed");
    assert!(!logged.contains("giraffe"), "the log has the script");
    let activity = std::fs::read_to_string(world.config.scheduler.activity_log()).unwrap();
    assert!(activity.contains("script_ran"), "Activity has no run of it");
    assert!(activity.contains(&world.stored().script.unwrap().sha256));
    assert!(!activity.contains("zebra"), "Activity has what it printed");
    assert!(!activity.contains("giraffe"), "Activity has the script");
}

/// Without a computer it's told, never tried with something else.
#[test]
fn without_a_computer_nothing_runs() {
    let world = World::new("none");
    let said = world.turn(None, false).take().unwrap();
    assert_eq!(
        said,
        format!("Your script “Rain check” didn't run. {NO_ROOM}")
    );
}

/// A name is one line in the sentence, and a long one is cut.
#[test]
fn a_name_fits_a_sentence() {
    assert_eq!(called(" Rain check \nand more"), "Rain check");
    assert_eq!(called(&"é".repeat(80)), "é".repeat(80));
    assert_eq!(called(&"é".repeat(81)), format!("{}…", "é".repeat(80)));
}
