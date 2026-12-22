//! `hatchling-run-fixture`: a test program for scheduled runs (-2).
//!
//! Started as `seat <loop>`, it stands in for a background loop's seat
//! (WO-058): it reads its packet from its environment, keeps what the
//! owner said in the first exchange it was given, quoting it, and prints
//! how its step ended, as the agent's `seat` command does. It exits 3 when
//! its packet isn't all there, and 4 when its loop isn't `memory`. When the
//! owner said `hang`, it never ends; when they said `fail`, it exits 5; when
//! what they said starts `slow`, it answers after 3 seconds.
//!
//! The broker's run launcher starts it in place of the agent, inside a
//! real run cell, as `run` with `HATCHLING_RUN_TASK`. It reports what the run can see and do
//! through its own connection, one line per fact, which the dispatcher
//! then delivers like any run's output:
//!
//! - `missed=<0|1> due=<secs>`: the broker-asserted run flags.
//! - `depth=<n> event=<source>`: the run's follow-up depth and, for a
//!   hook run, the event that fired it, as the broker set them.
//! - `fds=<list>`: the fds open at start: only 0, 1 and 2, and the run's
//!   connection, shown as `c`.
//! - `sock=<visible|absent>`: whether `/sock` (where a broker socket
//!   would be mounted) is there.
//! - `stdin=<socket|not-socket>`: whether stdin is a socket (it must not
//!   be: the helper's channel to the broker stays the helper's).
//! - `cell=<id> steps=<n> subagent=<0|1>`: the run's cell id and, for a
//!   subagent, the step budget and mode the broker set.
//!
//! Each word of the task is then one probe, run in order:
//!
//! - `leak`: print [`HELD`], as a run handing back a secret it was told
//!   would.
//! - `wait:<millis>`: spin that long, then go on.
//! - `spin:<word>`: spin until killed, as a compromised run would. The
//!   word is only there to find the cell by.
//! - `goal-create`, `tracking`: create a goal, or append to tracking,
//!   printing the broker's reply: each needs its own goals grant.
//! - `channel:<id>`: receive on `id`.
//! - `schedule`: try to create a schedule.
//! - `followup:<secs>`: ask for this run's follow-up, within its grants.
//! - `followup-pump`: ask for a follow-up holding a goals grant the run
//!   was not given.
//! - `hook`: try to register a hook.
//! - `space:<id>:<key>`: join the space `id`, then read its item `key`
//!   with that admission, printing the read's reply, or the join's if it
//!   was refused.
//! - `space-create`: try to create a space.
//! - `connect:<path>`: try to connect to a unix socket at `path`.
//! - `subagent`: try to spawn a child of its own.
//! - `model-reasoning`: report the thinking-mode setting in the cell environment.
//! - `builders`: report the builders the run was told (WO-032).
//! - `idea`: capture an idea through the session.
//! - `fetch:<url>`: ask to read the page at `url`.
//! - `open:<url>`: ask to open the page at `url` in the session's browser.
//! - `hang`: write the report so far, then spin forever (the cell's seccomp
//!   profile has no `nanosleep`).
//! - `hang:<probe>`: as `hang`, running `probe` between the two, unreported:
//!   what it leaves at the broker says the report has been written.
//!
//! Four tasks replace the report entirely:
//!
//! - `noconnect`: exit 0 at once, never connecting to the broker.
//! - `flood:<n>`: write exactly `n` bytes of output, then exit 0.
//! - `fill:<n>`: take `n` bytes of memory, then exit 0.
//! - `envelope:<answer>`: answer as a child agent would: print
//!   its typed envelope, finished with `answer` in 2 steps, and exit 0.
//!
//! Dev-only, like the probe: never linked into the runtime.

use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::{
    AgentMessage, ArtifactOp, BrowserOp, ChannelOp, ChildEnvelope, ChildVerdict, GoalsOp, HookOp,
    HookSource, PROTOCOL_VERSION, ScheduleGrant, ScheduleOp, ScheduleSpec, SessionRequest,
    SessionResponse, SpaceOp, SpaceResult, SubagentOp, WebOp,
};

/// What `leak` prints: a secret the run holds because it was told it,
/// which is the one way a cell can hold a secret.
const HELD: &str = "the-value-this-run-was-told";

/// A chat turn's view of the conversation (WO-026): what it was given,
/// as given, without connecting. What the owner said earlier follows,
/// when it was given any.
/// Answers as a child agent would: its typed envelope, finished with
/// `answer` in 2 steps.
fn envelope(out: &mut impl std::io::Write, answer: &str) -> ExitCode {
    let envelope = ChildEnvelope::Done {
        verdict: ChildVerdict::Ok,
        answer: answer.to_owned(),
        steps: 2,
    };
    let Ok(json) = serde_json::to_string(&envelope) else {
        return ExitCode::from(2);
    };
    if writeln!(out, "{json}").and_then(|()| out.flush()).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

/// A memory seat's step: a keep of what the owner said first, quoting it,
/// or no change when it was given nothing they said.
fn seat(out: &mut impl std::io::Write) -> ExitCode {
    if std::env::args().nth(2).as_deref() != Some("memory") {
        return ExitCode::from(4);
    }
    let Ok(packet) = hatchling_core::seat::Packet::from_env(|name| std::env::var(name).ok()) else {
        return ExitCode::from(3);
    };
    let owner = packet
        .records
        .iter()
        .find(|record| record.handle.starts_with("message:") && record.handle.ends_with("-owner"));
    match owner.map(|record| record.text.as_str()) {
        Some("hang") => loop {
            std::hint::spin_loop();
        },
        Some("fail") => return ExitCode::from(5),
        // Refused twice by its own check, or handed nothing back (#799).
        Some(said @ ("refuse" | "unfinished")) => {
            let ended = if said == "refuse" {
                hatchling_core::seat::Ended::failed(
                    vec![String::from("refused"), String::from("again")],
                    None,
                )
            } else {
                hatchling_core::seat::Ended::Unfinished { trail: None }
            };
            return printed(out, &ended);
        }
        // Spun, not slept: the cell's filter has no sleep, and the clock
        // is read without a call.
        Some(said) if said.starts_with("slow") => {
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_secs(3) {
                std::hint::spin_loop();
            }
        }
        _ => {}
    }
    // #831: reaches its model's server through the broker, and is refused
    // anywhere else: no change when both hold, nothing handed back when not.
    if owner.is_some_and(|record| record.text == "reach") {
        let reached = reaches_only_its_model();
        let ended = if reached {
            hatchling_core::seat::Ended::Finished {
                output: serde_json::json!({"no_change": true}).to_string(),
                repaired: false,
                trail: None,
            }
        } else {
            hatchling_core::seat::Ended::Unfinished { trail: None }
        };
        return printed(out, &ended);
    }
    // Claims to exactly the output budget, of what its ending escapes most:
    // quotes, then whitespace (#804).
    if let Some(record) = owner.filter(|record| record.text == "long") {
        let budget = hatchling_core::seat::MAX_OUTPUT_BYTES;
        let claim = |at: usize| {
            serde_json::json!({
                "claim": "keep",
                "words": format!("The owner said {at}: {}", "\"".repeat(1500)),
                "kind": "owner",
                "cites": [{"handle": record.handle, "quote": record.text}],
            })
        };
        let mut claims = vec![claim(0)];
        loop {
            let mut more = claims.clone();
            more.push(claim(claims.len()));
            if serde_json::json!({ "claims": more }).to_string().len() > budget {
                break;
            }
            claims = more;
        }
        let mut output = serde_json::json!({ "claims": claims }).to_string();
        output.push_str(&"\n".repeat(budget.saturating_sub(output.len())));
        let ended = hatchling_core::seat::Ended::Finished {
            output,
            repaired: false,
            trail: None,
        };
        return printed(out, &ended);
    }
    let output = owner.map_or_else(
        || serde_json::json!({"no_change": true}),
        |record| {
            serde_json::json!({"claims": [{
                "claim": "keep",
                "words": format!("The owner said: {}", record.text),
                "kind": "owner",
                "cites": [{"handle": record.handle, "quote": record.text}],
            }]})
        },
    );
    let ended = hatchling_core::seat::Ended::Finished {
        output: output.to_string(),
        repaired: false,
        trail: None,
    };
    printed(out, &ended)
}

/// Prints how a seat's step ended, as its cell does: one JSON line.
fn printed(out: &mut impl std::io::Write, ended: &hatchling_core::seat::Ended) -> ExitCode {
    match serde_json::to_string(ended) {
        Ok(line) if writeln!(out, "{line}").and_then(|()| out.flush()).is_ok() => ExitCode::SUCCESS,
        _ => ExitCode::from(2),
    }
}

/// Whether this cell's session mints a surrogate for its model's server
/// (`HATCHLING_MODEL_ENDPOINT`'s `host:port`) and is refused one for any
/// other destination.
fn reaches_only_its_model() -> bool {
    let env = |key: &str| std::env::var(key).unwrap_or_default();
    let endpoint = env("HATCHLING_MODEL_ENDPOINT");
    let model = endpoint
        .split_once("://")
        .map_or(endpoint.as_str(), |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    let Ok(session) = connect(
        &env("HATCHLING_CONNECTION_FD"),
        &env("HATCHLING_BROKER_SOCKET"),
        &env("HATCHLING_CELL_ID"),
    ) else {
        return false;
    };
    let mint = |destination: &str| {
        exchange(
            &session,
            &SessionRequest::Egress(hatchling_core::EgressOp::MintSurrogate {
                destination: destination.to_owned(),
                ttl_secs: 60,
            }),
        )
    };
    let minted = matches!(
        mint(&model),
        Ok(SessionResponse::Egress(
            hatchling_core::EgressResult::Surrogate { .. }
        ))
    );
    let elsewhere = matches!(
        mint("example.com:443"),
        Ok(SessionResponse::Egress(
            hatchling_core::EgressResult::Surrogate { .. }
        ))
    );
    !model.is_empty() && minted && !elsewhere
}

fn history(out: &mut impl std::io::Write) -> ExitCode {
    let env = |key: &str| std::env::var(key).unwrap_or_default();
    let mut line = format!(
        "chat={} history={}",
        env("HATCHLING_RUN_CHAT"),
        env("HATCHLING_RUN_HISTORY")
    );
    if let Ok(earlier) = std::env::var("HATCHLING_RUN_EARLIER") {
        line.push_str(" earlier=");
        line.push_str(&earlier);
    }
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

/// Spins until killed.
fn spin() -> ! {
    loop {
        std::hint::spin_loop();
    }
}

/// The size `task` names after `prefix`, if that's the task.
fn sized(task: &str, prefix: &str) -> Option<usize> {
    task.strip_prefix(prefix)?.parse().ok()
}

fn main() -> ExitCode {
    let task = std::env::var("HATCHLING_RUN_TASK").unwrap_or_default();
    let mut out = std::io::stdout().lock();
    if std::env::args().nth(1).as_deref() == Some("seat") {
        return seat(&mut out);
    }
    if task == "noconnect" {
        return ExitCode::SUCCESS;
    }
    if task.starts_with("history") {
        return history(&mut out);
    }
    if let Some(answer) = task.strip_prefix("envelope:") {
        return envelope(&mut out, answer);
    }
    if let Some(n) = sized(&task, "flood:") {
        return if out
            .write_all(&vec![b'y'; n])
            .and_then(|()| out.flush())
            .is_ok()
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        };
    }
    if let Some(n) = sized(&task, "fill:") {
        // Written, so that the kernel has to find it.
        let held = std::hint::black_box(vec![b'y'; n]);
        let _ = writeln!(out, "held {}", held.len());
        return ExitCode::SUCCESS;
    }
    let env = |key: &str| std::env::var(key).unwrap_or_default();
    let connection = env("HATCHLING_CONNECTION_FD");
    let fds: Vec<String> = hatchling_sys::open_fds(1024)
        .iter()
        .map(|fd| {
            if fd.to_string() == connection {
                String::from("c")
            } else {
                fd.to_string()
            }
        })
        .collect();
    let sock = if std::path::Path::new("/sock").exists() {
        "visible"
    } else {
        "absent"
    };
    let mut lines = vec![
        format!(
            "missed={} due={}",
            env("HATCHLING_RUN_MISSED"),
            env("HATCHLING_RUN_DUE")
        ),
        format!(
            "depth={} event={}",
            env("HATCHLING_RUN_DEPTH"),
            env("HATCHLING_RUN_EVENT")
        ),
        format!("fds={}", fds.join(",")),
        format!("sock={sock}"),
        format!("stdin={}", socket_kind(std::io::stdin().as_fd())),
        format!(
            "cell={} steps={} subagent={}",
            env("HATCHLING_CELL_ID"),
            env("HATCHLING_MODEL_MAX_STEPS"),
            env("HATCHLING_RUN_SUBAGENT")
        ),
    ];
    let session = connect(
        &connection,
        &env("HATCHLING_BROKER_SOCKET"),
        &env("HATCHLING_CELL_ID"),
    );
    for probe in task.split_whitespace() {
        let hangs = probe.strip_prefix("hang:");
        if probe == "hang" || hangs.is_some() {
            let _ = writeln!(out, "{}", lines.join("\n"));
            let _ = out.flush();
            if let Some(after) = hangs {
                let _ = run_probe(session.as_ref(), after);
            }
            loop {
                std::hint::spin_loop();
            }
        }
        if probe.starts_with("spin:") {
            spin();
        }
        lines.push(format!("{probe}={}", run_probe(session.as_ref(), probe)));
    }
    if writeln!(out, "{}", lines.join("\n"))
        .and_then(|()| out.flush())
        .is_err()
    {
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

/// Whether `fd` is a socket: a socket answers `SO_ACCEPTCONN`, anything
/// else refuses it.
fn socket_kind(fd: std::os::fd::BorrowedFd<'_>) -> &'static str {
    if hatchling_sys::net::is_listening(fd).is_ok() {
        "socket"
    } else {
        "not-socket"
    }
}

/// Takes the run's connection (its inherited descriptor, `connection`, or
/// else the socket at `socket`) and completes the handshake, or says why
/// not.
fn connect(connection: &str, socket: &str, cell_id: &str) -> Result<UnixStream, String> {
    let stream = match connection.parse::<i32>() {
        Ok(fd) => hatchling_sys::net::inherited_unix_stream(fd)
            .map_err(|err| format!("connection: {err}"))?,
        Err(_) => UnixStream::connect(socket).map_err(|err| format!("connect: {err}"))?,
    };
    let hello = AgentMessage::Hello {
        v: PROTOCOL_VERSION,
        cell_id: cell_id.to_owned(),
    };
    let bytes = serde_json::to_vec(&hello).map_err(|err| err.to_string())?;
    write_frame(&stream, &bytes).map_err(|err| format!("hello: {err}"))?;
    read_frame(&stream).map_err(|err| format!("welcome: {err}"))?;
    Ok(stream)
}

fn run_probe(session: Result<&UnixStream, &String>, probe: &str) -> String {
    if probe == "model-reasoning" {
        return std::env::var("HATCHLING_MODEL_REASONING").unwrap_or_default();
    }
    if probe == "builders" {
        return std::env::var("HATCHLING_RUN_BUILDERS").unwrap_or_default();
    }
    if probe == "leak" {
        return String::from(HELD);
    }
    if let Some(millis) = probe.strip_prefix("wait:") {
        let wait = std::time::Duration::from_millis(millis.parse().unwrap_or_default());
        let start = std::time::Instant::now();
        while start.elapsed() < wait {
            std::hint::spin_loop();
        }
        return String::from("waited");
    }
    if let Some(path) = probe.strip_prefix("connect:") {
        return match UnixStream::connect(path) {
            Ok(_) => String::from("reached"),
            Err(err) => format!("{:?}", err.kind()),
        };
    }
    if let Some(target) = probe.strip_prefix("space:") {
        let Ok(stream) = session else {
            return String::from("no-session");
        };
        return space_probe(stream, target).unwrap_or_else(|err| format!("error: {err}"));
    }
    let request = if let Some(channel) = probe.strip_prefix("channel:") {
        SessionRequest::Channel(ChannelOp::Receive {
            channel: channel.to_owned(),
            account: None,
        })
    } else if probe == "schedule" {
        SessionRequest::Schedule(ScheduleOp::Create {
            when: ScheduleSpec::Cron {
                expr: String::from("* * * * *"),
                tz: String::from("UTC"),
            },
            task: String::from("escalate"),
            grants: vec![ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            }],
            channel: String::from("local"),
        })
    } else if let Some(secs) = probe.strip_prefix("followup:") {
        let Ok(delay_secs) = secs.parse() else {
            return String::from("bad-delay");
        };
        SessionRequest::Schedule(ScheduleOp::Followup {
            task: String::from("next"),
            delay_secs,
            grants: vec![local_send()],
        })
    } else if probe == "followup-pump" {
        SessionRequest::Schedule(ScheduleOp::Followup {
            task: String::from("escalate"),
            delay_secs: 60,
            grants: vec![
                local_send(),
                ScheduleGrant::Goals {
                    action: String::from("goal-create"),
                },
            ],
        })
    } else if let Some(request) = plain_request(probe) {
        request
    } else {
        return String::from("unknown-probe");
    };
    let Ok(stream) = session else {
        return String::from("no-session");
    };
    ask(stream, &request).unwrap_or_else(|err| format!("error: {err}"))
}

/// The request of a probe that takes nothing, or only its text.
fn plain_request(probe: &str) -> Option<SessionRequest> {
    if let Some(url) = probe.strip_prefix("fetch:") {
        return Some(SessionRequest::Web(WebOp::Fetch {
            url: url.to_owned(),
            reason: String::from("to read it"),
        }));
    }
    if let Some(url) = probe.strip_prefix("open:") {
        return Some(SessionRequest::Browser(BrowserOp::Open {
            url: url.to_owned(),
            reason: String::from("to read it"),
        }));
    }
    match probe {
        "subagent" => Some(SessionRequest::Subagent(SubagentOp::Spawn {
            task: String::from("a grandchild"),
            budget: 1,
            capabilities: Vec::new(),
        })),
        "goal-create" => Some(SessionRequest::Goals(GoalsOp::GoalCreate {
            title: String::from("escalate"),
            detail: String::new(),
        })),
        "tracking" => Some(SessionRequest::Goals(GoalsOp::TrackingAppend {
            source: String::from("user"),
            text: String::from("escalate"),
        })),
        "idea" => Some(SessionRequest::Artifact(ArtifactOp::CaptureIdea {
            text: String::from("A zine"),
            from: None,
        })),
        "space-create" => Some(SessionRequest::Space(SpaceOp::Create {
            name: String::from("escape"),
            grants: Vec::new(),
        })),
        "hook" => Some(SessionRequest::Hook(HookOp::Create {
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("escalate"),
            grants: vec![local_send()],
            channel: String::from("local"),
        })),
        _ => None,
    }
}

fn local_send() -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    }
}

/// Sends one request and reads its reply.
fn exchange(stream: &UnixStream, request: &SessionRequest) -> Result<SessionResponse, String> {
    let bytes = serde_json::to_vec(request).map_err(|err| err.to_string())?;
    write_frame(stream, &bytes).map_err(|err| err.to_string())?;
    serde_json::from_slice(&read_frame(stream).map_err(|err| err.to_string())?)
        .map_err(|err| err.to_string())
}

/// Sends one request, answering with the reply's variant as the broker
/// named it (`Goals(Denied)`, `Schedule(Denied)`, …).
fn ask(stream: &UnixStream, request: &SessionRequest) -> Result<String, String> {
    exchange(stream, request).map(|reply| format!("{reply:?}"))
}

/// Joins the space in `target` (`<id>:<key>`), then reads the item with
/// that admission. Answers the read's reply, or the join's if refused.
fn space_probe(stream: &UnixStream, target: &str) -> Result<String, String> {
    let (space, key) = target.split_once(':').unwrap_or((target, ""));
    let joined = exchange(
        stream,
        &SessionRequest::Space(SpaceOp::Join {
            space: space.to_owned(),
        }),
    )?;
    let SessionResponse::Space(SpaceResult::Admitted { ticket, .. }) = joined else {
        return Ok(format!("{joined:?}"));
    };
    ask(
        stream,
        &SessionRequest::Space(SpaceOp::Get {
            space: space.to_owned(),
            ticket,
            key: key.to_owned(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use hatchling_core::ScheduleResult;

    use super::*;

    /// Takes nothing.
    struct Full;

    impl std::io::Write for Full {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("full"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// WO-026: the history mode prints what the run was given, as given.
    #[test]
    fn the_history_mode_prints_the_chat_flag_and_history_as_given() {
        let mut out = Vec::new();
        assert_eq!(
            format!("{:?}", history(&mut out)),
            format!("{:?}", ExitCode::SUCCESS)
        );
        let env = |key: &str| std::env::var(key).unwrap_or_default();
        let earlier = std::env::var("HATCHLING_RUN_EARLIER")
            .map(|earlier| format!(" earlier={earlier}"))
            .unwrap_or_default();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!(
                "chat={} history={}{earlier}\n",
                env("HATCHLING_RUN_CHAT"),
                env("HATCHLING_RUN_HISTORY")
            )
        );
        assert_eq!(
            format!("{:?}", history(&mut Full)),
            format!("{:?}", ExitCode::from(2))
        );
    }

    #[test]
    fn a_page_is_asked_for_to_read_or_to_open_in_the_browser() {
        let url = String::from("https://a.example/x");
        let reason = String::from("to read it");
        assert_eq!(
            plain_request("fetch:https://a.example/x"),
            Some(SessionRequest::Web(WebOp::Fetch {
                url: url.clone(),
                reason: reason.clone()
            }))
        );
        assert_eq!(
            plain_request("open:https://a.example/x"),
            Some(SessionRequest::Browser(BrowserOp::Open { url, reason }))
        );
    }

    /// Each goals probe asks for what its own grant allows, and a pump
    /// asks for a goals grant beside the run's own.
    #[test]
    fn the_goals_probes_ask_for_a_goal_and_a_tracking_line() {
        assert!(matches!(
            plain_request("goal-create"),
            Some(SessionRequest::Goals(GoalsOp::GoalCreate { .. }))
        ));
        assert_eq!(
            plain_request("tracking"),
            Some(SessionRequest::Goals(GoalsOp::TrackingAppend {
                source: String::from("user"),
                text: String::from("escalate"),
            }))
        );
    }

    #[test]
    fn only_a_socket_reads_as_one() {
        let (socket, _other) = UnixStream::pair().unwrap();
        assert_eq!(socket_kind(socket.as_fd()), "socket");
        let file = std::fs::File::open("/dev/null").unwrap();
        assert_eq!(socket_kind(file.as_fd()), "not-socket");
    }

    #[test]
    fn the_schedule_probe_asks_for_a_create_with_its_timezone() {
        let (ours, peer) = UnixStream::pair().unwrap();
        // Both ends time out: a probe that never writes its frame must
        // fail this test, not leave both sides waiting on a read.
        for end in [&ours, &peer] {
            end.set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
        }
        let answering = std::thread::spawn(move || {
            let asked: SessionRequest =
                serde_json::from_slice(&read_frame(&peer).unwrap()).unwrap();
            let reply =
                serde_json::to_vec(&SessionResponse::Schedule(ScheduleResult::Denied)).unwrap();
            write_frame(&peer, &reply).unwrap();
            asked
        });
        let said = run_probe(Ok(&ours), "schedule");
        // Closed first, so a probe that never asks ends the peer's read.
        drop(ours);
        let asked = answering.join().unwrap();
        let SessionRequest::Schedule(ScheduleOp::Create { when, .. }) = asked else {
            unreachable!("not a schedule create: {asked:?}");
        };
        assert_eq!(
            when,
            ScheduleSpec::Cron {
                expr: String::from("* * * * *"),
                tz: String::from("UTC"),
            }
        );
        assert_eq!(said, "Schedule(Denied)");
        let none = String::from("no session");
        assert_eq!(run_probe(Err(&none), "schedule"), "no-session");
        assert_eq!(run_probe(Err(&none), "followup:soon"), "bad-delay");
        assert_eq!(run_probe(Err(&none), "nothing"), "unknown-probe");
    }

    #[test]
    fn the_model_reasoning_probe_reports_the_actual_environment() {
        assert_eq!(
            run_probe(Err(&String::from("no session")), "model-reasoning"),
            std::env::var("HATCHLING_MODEL_REASONING").unwrap_or_default()
        );
    }
}
