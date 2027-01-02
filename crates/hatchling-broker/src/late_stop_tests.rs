//! A run that's over ends at once, whatever its session waits for.
//!
//! Each run here is served as the broker serves one, over the connection that
//! its helper holds the other end of: a program that only lingers, killed as a
//! cell is. So what's timed is the run's whole end, as whoever started it
//! waits for it.

use std::os::unix::fs::PermissionsExt as _;

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::ui::{ConfirmationClosure, UiEventBody};
use hatchling_core::{AgentMessage, PROTOCOL_VERSION, RoomOp, SessionRequest, WebOp};
use hatchling_vault::MasterKey;

use super::tests::{helper_dir, helper_holding};
use super::*;
use crate::api_stream::Bus;
use crate::spawner::Spawner;
use crate::spawner::tests::{asked_of_a_job, no_such_job, stand_in_here, still_running};

/// Long enough for any machine to end a run whose session isn't waited for.
/// Each wait here goes on for a minute or two, and is ended by the test at
/// twice this if nothing did, too late to pass.
const SOON: Duration = Duration::from_secs(10);

/// The cell each run here is in.
const CELL: &str = "run-0000000000000000000000ad";

/// How a run ends as its session waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// Its owner stops it, in the chat or on the Schedule page.
    Stopped,
    /// Its owner pauses Hatchling.
    Paused,
    /// Its time is up.
    TimeUp,
    /// Its cell dies.
    CellDies,
}

impl Ends {
    const ALL: [Self; 4] = [Self::Stopped, Self::Paused, Self::TimeUp, Self::CellDies];

    fn end(self, run: &mut CellRun<'_>) {
        match self {
            Self::Stopped => assert!(run.hit.stop()),
            Self::Paused => assert!(run.hit.pause()),
            Self::TimeUp => run.timeout = Duration::ZERO,
            Self::CellDies => run.child.terminate().unwrap(),
        }
    }

    /// Whether the run's session hears of it before the run is looked at.
    const fn is_told(self) -> bool {
        matches!(self, Self::Stopped | Self::Paused)
    }

    const fn is(self, end: &RunEnd) -> bool {
        match self {
            Self::Stopped => matches!(end, RunEnd::OwnerStopped),
            Self::Paused => matches!(end, RunEnd::Paused),
            Self::TimeUp => matches!(end, RunEnd::TimedOut),
            Self::CellDies => matches!(end, RunEnd::Exited { .. }),
        }
    }
}

/// Serves a run under `config`, its spawner `spawner`, until `waits` is done
/// with its agent's end and its session waits; then ends it as `ends` says,
/// with `beside` on a thread of its own, given what says that it's over.
fn ends_as_it_waits(
    name: &str,
    config: &Config,
    spawner: Option<Spawner>,
    ends: Ends,
    waits: impl FnOnce(&UnixStream),
    beside: impl FnOnce(&mpsc::Receiver<()>) + Send,
) {
    let dir = helper_dir(&format!("late-{name}-{ends:?}"));
    let script = dir.join("lingers");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 600\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let key = MasterKey::generate().unwrap();
    let (agent, connection) = UnixStream::pair().unwrap();
    agent.set_read_timeout(Some(SOON)).unwrap();
    std::thread::scope(|scope| {
        let long = Duration::from_secs(600);
        let mut run = helper_holding(&script, &dir, long, agent.try_clone().unwrap());
        run.hit.hold(&run.child);
        let cell = AgentCell {
            connection,
            cell_id: CELL.parse().unwrap(),
            pid: 0,
            hit: run.hit.clone(),
        };
        let (key, cut) = (&key, run.egress_cut.clone());
        run.session = Some(scope.spawn(move || {
            if let Some(spawner) = spawner {
                stand_in_here(spawner);
            }
            let _ = crate::serve::serve_run_connection(&cell, config, key, &NO_SKILLS, &cut);
        }));
        let hello = AgentMessage::Hello {
            v: PROTOCOL_VERSION,
            cell_id: String::from(CELL),
        };
        write_frame(&agent, &serde_json::to_vec(&hello).unwrap()).unwrap();
        read_frame(&agent).unwrap();
        waits(&agent);
        // Its helper alone holds it now, as a cell does.
        drop(agent);
        let (told, over) = mpsc::channel();
        let beside = scope.spawn(move || beside(&over));
        let started = Instant::now();
        ends.end(&mut run);
        let waiting = |run: &CellRun<'_>| run.session.as_ref().is_some_and(|on| !on.is_finished());
        while ends.is_told() && waiting(&run) && started.elapsed() < SOON {
            std::thread::sleep(Duration::from_millis(1));
        }
        let end = loop {
            if let Some(end) = run.poll_end() {
                break end;
            }
            assert!(started.elapsed() < SOON, "{name}, {ends:?}: it runs on");
            std::thread::sleep(Duration::from_millis(1));
        };
        let took = started.elapsed();
        let _ = told.send(());
        beside.join().unwrap();
        assert!(took < SOON, "{name}, {ends:?}: over after {took:?}");
        assert!(ends.is(&end), "{name}, {ends:?}: {end:?}");
    });
}

/// The settings of a run that answers the chat, its stores under `dir`.
fn in_a_chat(dir: &Path) -> Config {
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.web.attended = true;
    config.scheduler.followup = Some(FollowupScope {
        root: dir.join("schedules"),
        run: String::from(CELL),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: String::new(),
    });
    config
}

fn says(agent: &UnixStream, request: &SessionRequest) {
    write_frame(agent, &serde_json::to_vec(request).unwrap()).unwrap();
}

/// How many cards `bus` told the app of, and how each that closed did.
fn cards(bus: &Bus) -> (usize, Vec<ConfirmationClosure>) {
    let (mut asked, mut closed) = (0, Vec::new());
    for event in bus.after(None) {
        if let UiEventBody::ConfirmationClosed { reason, .. } = event.body {
            closed.push(reason);
        } else if let UiEventBody::Confirmation(_) = event.body {
            asked += 1;
        }
    }
    (asked, closed)
}

/// A run that waits for its owner's word on a site is over as soon as it's
/// ended, however that is, and its card is taken back: neither a yes nor a no.
#[test]
fn a_run_that_asks_for_a_site_ends_at_once() {
    for ends in Ends::ALL {
        let dir = crate::api_auth::tests::scratch(&format!("late-site-{ends:?}"));
        let mut config = in_a_chat(&dir.0);
        config.web.enabled = true;
        config.web.grants = dir.0.join("grants");
        let board = crate::approval_board::board(&config);
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let reads = SessionRequest::Web(WebOp::Fetch {
            url: String::from("https://a.invalid/x"),
            reason: String::from("to read it"),
        });
        ends_as_it_waits(
            "a site",
            &config,
            None,
            ends,
            |agent| {
                says(agent, &reads);
                let started = Instant::now();
                while cards(&bus).0 == 0 {
                    assert!(started.elapsed() < SOON, "no card");
                    std::thread::sleep(Duration::from_millis(1));
                }
            },
            |over| {
                if over.recv_timeout(SOON * 2).is_err() {
                    board.sweep(Timestamp::now().as_second() + 1_000_000);
                }
            },
        );
        // As the board's worker does, every second.
        board.sweep(Timestamp::now().as_second());
        assert_eq!(cards(&bus), (1, vec![ConfirmationClosure::Withdrawn]));
    }
}

/// A run that waits for a command in the agent's computer, as it starts it or
/// as it asks after it, is over as soon as it's ended, however that is. What
/// becomes of the command is asked as ever: one that goes on is stopped.
#[test]
fn a_run_that_waits_for_its_command_ends_at_once() {
    for (ends, asks_after) in Ends::ALL.into_iter().flat_map(|e| [(e, false), (e, true)]) {
        let dir = crate::api_auth::tests::scratch(&format!("late-job-{ends:?}-{asks_after}"));
        let config = in_a_chat(&dir.0);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (keep, kept) = mpsc::channel();
        let theirs = &theirs;
        ends_as_it_waits(
            if asks_after { "a check" } else { "a command" },
            &config,
            Some(Spawner::over(ours)),
            ends,
            |agent| {
                let starts = RoomOp::Run {
                    argv: vec![String::from("make")],
                    dir: None,
                    stdin: None,
                    wait_secs: Some(60),
                    limit_secs: None,
                };
                says(agent, &SessionRequest::Room(starts));
                let mut asked = asked_of_a_job(theirs);
                if asks_after {
                    still_running(&asked.0, &asked.2);
                    read_frame(agent).unwrap();
                    let (job, wait_secs) = (asked.2, Some(60));
                    says(agent, &SessionRequest::Room(RoomOp::Job { job, wait_secs }));
                    asked = asked_of_a_job(theirs);
                }
                assert_eq!(asked.1, if asks_after { "job" } else { "run" });
                keep.send(asked).unwrap();
            },
            move |_| {
                let (waited_on, _, job) = kept.recv().unwrap();
                let next = [theirs.as_fd()];
                if hatchling_sys::wait_readable_for(&next, SOON * 2).unwrap() == [false] {
                    drop(waited_on);
                }
                let (stream, what, named) = asked_of_a_job(theirs);
                no_such_job(&stream);
                let asks = if asks_after { "stop" } else { "job" };
                assert_eq!((what, named), (asks, job), "asked as it ended");
            },
        );
    }
}
