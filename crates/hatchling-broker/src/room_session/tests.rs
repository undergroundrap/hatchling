use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as Atomic};

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::room::{Entry, Kind, LIST_PAGE, NotStarted, PAGE_BYTES, TAKE_BYTES};

use super::*;
use crate::room_job::tests::{job, run as a_run};

/// Longer than any test takes, and short enough that a session that
/// fails to end on what a test does to it ends on this, with its reason.
const LONG: Duration = Duration::from_secs(10);

/// Long enough to be told from no wait at all, and short enough to wait
/// out.
const SHORT: Duration = Duration::from_millis(300);

const fn limits() -> Limits {
    Limits {
        cap: LONG,
        idle: LONG,
        ready: LONG,
        answer: LONG,
        stop: LONG,
        retry: LONG,
    }
}

type Disk = Box<dyn FnMut(RoomDiskOp) -> DiskReply + Send>;
type Put = Box<dyn FnMut(&InboxOp) -> InboxReply + Send>;
/// Each op done to the inbox.
type Puts = Arc<Mutex<Vec<InboxOp>>>;

/// The far ends of everything a session watches.
struct Rig {
    door: Door,
    /// The supervisor's own end of its socket.
    room: UnixStream,
    /// The spawner's end of it.
    supervisor: UnixStream,
    /// Readable once `alive` is dropped, as a pidfd is once its process ends.
    launcher: OwnedFd,
    alive: OwnedFd,
    /// What the session did to the disk while it held it.
    ops: Arc<Mutex<Vec<RoomDiskOp>>>,
    /// What it did to the disk's inbox while it held it.
    puts: Puts,
    ledger: Arc<Mutex<Ledger>>,
}

fn new_rig(limits: Limits) -> (Rig, Kept<Disk, Put>) {
    let (door, seat) = Door::pair().unwrap();
    let (supervisor, room) = UnixStream::pair().unwrap();
    room.set_read_timeout(Some(LONG)).unwrap();
    let (launcher, alive) = hatchling_sys::pipe().unwrap();
    let ops = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&ops);
    let disk: Disk = Box::new(move |op| {
        seen.lock().unwrap().push(op);
        Ok(None)
    });
    let puts: Puts = Arc::default();
    let put_seen = Arc::clone(&puts);
    let put: Put = Box::new(move |op| {
        let count = {
            let mut puts = put_seen.lock().unwrap();
            puts.push(op.clone());
            puts.len()
        };
        Ok(match op {
            InboxOp::Put { stem, .. } => InboxAnswer::Placed(format!("{count:04}-{stem}")),
            InboxOp::List => InboxAnswer::Listed(Vec::new()),
            InboxOp::Remove { .. }
            | InboxOp::SkillPut { .. }
            | InboxOp::SkillRemove { .. }
            | InboxOp::ApprovedPut { .. }
            | InboxOp::ApprovedRemove => InboxAnswer::Removed,
            InboxOp::SkillsHeld => InboxAnswer::SkillsHeld(Vec::new()),
        })
    });
    let ledger: Arc<Mutex<Ledger>> = Arc::default();
    (
        Rig {
            door,
            room,
            supervisor,
            launcher,
            alive,
            ops,
            puts,
            ledger: Arc::clone(&ledger),
        },
        Kept::new(seat, limits, ledger, disk, put),
    )
}

/// What a job that the ordinary limits hold is held to.
fn ordinary() -> Checked {
    Checked {
        dir: String::from("/workspace"),
        limit: LONG,
        wait: LONG,
    }
}

/// Asks the session for a job, held to `checked`: the broker's end of the
/// connection it is asked on, and where its answer comes.
fn ask_held(door: &Door, name: &str, checked: Checked) -> (UnixStream, Receiver<JobReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let asked = Instant::now();
    let until = asked + checked.wait;
    let sent = door.send(Message::Run {
        run: Box::new(a_run(name, &["true"])),
        checked,
        requester,
        asked,
        until,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

fn ask_run(door: &Door, name: &str) -> (UnixStream, Receiver<JobReply>) {
    ask_held(door, name, ordinary())
}

fn ask_job(door: &Door, name: &str, wait: Duration) -> (UnixStream, Receiver<JobReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Job {
        job: job(name),
        wait,
        requester,
        received: Instant::now(),
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

fn ask_stop(door: &Door, name: &str) -> (UnixStream, Receiver<JobReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Stop {
        job: job(name),
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Asks the session for a page of the file at `path`: the broker's end of
/// the connection it is asked on, and where its answer comes.
fn ask_page(door: &Door, path: &str, from: u64, lines: u32) -> (UnixStream, Receiver<PageReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Page {
        path: path.to_owned(),
        from,
        lines,
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Takes the ask for a page as the supervisor hears it: its nonce, and
/// what it asks for.
fn page_asked(room: &UnixStream) -> (String, (String, u64, u32)) {
    let ask = hears(room);
    let Ask::Page {
        nonce,
        path,
        from,
        lines,
    } = ask
    else {
        unreachable!("asked {ask:?}, not for a page");
    };
    (nonce, (path, from, lines))
}

/// A page of `text`, with more of its file after it.
fn page_of(text: &[u8]) -> Page {
    Page {
        bytes: text.to_vec(),
        more: true,
        cut: false,
        size: 99,
    }
}

/// A search for `pattern` under `path`, with nothing else asked of it.
fn search_for(pattern: &str, path: &str) -> Search {
    Search {
        pattern: pattern.to_owned(),
        path: path.to_owned(),
        glob: None,
        ignore_case: false,
        literal: false,
    }
}

/// Asks the session to search: the broker's end of the connection it is
/// asked on, and where its answer comes.
fn ask_search(door: &Door, search: Search) -> (UnixStream, Receiver<SearchReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Search {
        search,
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Takes the ask for a search as the supervisor hears it: its nonce, and
/// what it asks for.
fn search_asked(room: &UnixStream) -> (String, Search) {
    let ask = hears(room);
    let Ask::Search {
        nonce,
        pattern,
        path,
        glob,
        ignore_case,
        literal,
    } = ask
    else {
        unreachable!("asked {ask:?}, not to search");
    };
    let search = Search {
        pattern,
        path,
        glob,
        ignore_case,
        literal,
    };
    (nonce, search)
}

/// What a search found: `text`, with more left.
fn found_of(text: &[u8]) -> Found {
    Found {
        bytes: text.to_vec(),
        more: true,
    }
}

fn ask_inbox(door: &Door, op: InboxOp) -> Receiver<InboxReply> {
    let (reply, answer) = mpsc::channel();
    let taken = Arc::default();
    assert!(door.send(Message::Inbox { op, taken, reply }).is_ok());
    answer
}

/// Asks for `op`, and waits till the session says that it took it, which it
/// has to before it's done: nothing is, while this holds what `puts` counts by.
fn taken_before_it_is_done(door: &Door, puts: &Puts, op: InboxOp) {
    let (reply, answer) = mpsc::channel();
    let taken = Arc::new(AtomicBool::new(false));
    let mark = Arc::clone(&taken);
    let held = puts.lock().unwrap();
    assert!(door.send(Message::Inbox { op, taken, reply }).is_ok());
    let asked = Instant::now();
    while !mark.load(Atomic::SeqCst) {
        assert!(asked.elapsed() < LONG, "it doesn't say that it took it");
        std::thread::yield_now();
    }
    drop(held);
    assert!(wait(&answer).is_ok());
}

/// A put of `bytes` named for `stem`.
fn put_op(stem: &str, bytes: &[u8]) -> InboxOp {
    InboxOp::Put {
        stem: stem.to_owned(),
        bytes: bytes.to_vec(),
    }
}

/// An inbox op, as a stand-in session says it.
fn op_said(op: &InboxOp) -> String {
    match op {
        InboxOp::Put { stem, bytes } => format!("put {stem} {}", bytes.len()),
        InboxOp::List => String::from("list"),
        InboxOp::Remove { name } => format!("remove {name}"),
        InboxOp::SkillsHeld => String::from("skills held"),
        InboxOp::SkillPut { name, files, .. } => format!("put skill {name} {}", files.len()),
        InboxOp::SkillRemove { name } => format!("remove skill {name}"),
        InboxOp::ApprovedPut { script } => format!("put a script of {}", script.len()),
        InboxOp::ApprovedRemove => String::from("remove the script"),
    }
}

fn ask_disk(door: &Door, op: RoomDiskOp) -> Receiver<DiskReply> {
    let (reply, answer) = mpsc::channel();
    assert!(door.send(Message::Disk { op, reply }).is_ok());
    answer
}

fn ask_probe(door: &Door) -> Receiver<Result<(), String>> {
    let (reply, answer) = mpsc::channel();
    assert!(door.send(Message::Probe { reply }).is_ok());
    answer
}

fn wait<T>(answer: &Receiver<T>) -> T {
    answer.recv_timeout(LONG).expect("no answer came")
}

/// Whether nothing comes for `answer` in a moment.
fn unanswered<T>(answer: &Receiver<T>) -> bool {
    answer.recv_timeout(SHORT).is_err()
}

/// What every supervisor said when it was ready, before supervisors
/// named what they know: an image older than the broker says it still.
const READY: &[u8] = b"ready";

fn say_ready(room: &UnixStream) {
    write_frame(room, READY).unwrap();
}

/// What the supervisor is asked next.
fn hears(room: &UnixStream) -> Ask {
    let ask: Ask = serde_json::from_slice(&read_frame(room).unwrap()).unwrap();
    assert_eq!(ask.nonce().len(), 64);
    ask
}

fn says(room: &UnixStream, said: &Say) {
    write_frame(room, &serde_json::to_vec(said).unwrap()).unwrap();
}

/// Whether the supervisor is asked nothing for `time`.
fn unasked(room: &UnixStream, time: Duration) -> bool {
    hatchling_sys::wait_readable_for(&[room.as_fd()], time).unwrap() == [false]
}

/// Takes the start of the job `name` as the supervisor is asked for it,
/// and says it started.
fn starts(room: &UnixStream, name: &str) -> Ask {
    let ask = hears(room);
    let Ask::Start {
        nonce, job: asked, ..
    } = &ask
    else {
        unreachable!("asked {ask:?}, not to start {name}");
    };
    assert_eq!(*asked, job(name));
    says(
        room,
        &Say::Started {
            nonce: nonce.clone(),
        },
    );
    ask
}

/// What was kept of a short stream.
fn short(out: &[u8]) -> Captured {
    let length = u32::try_from(out.len()).unwrap();
    Captured {
        head: length,
        spilled: u64::from(length),
        ..Captured::default()
    }
}

/// Says the job `name` ended, having written `out`, and hands over what
/// was kept of it when asked.
fn ends(room: &UnixStream, name: &str, how: Ended, out: &[u8]) {
    says(
        room,
        &Say::Ended {
            job: job(name),
            how,
            stdout: short(out),
            stderr: Captured::default(),
        },
    );
    if out.is_empty() {
        return;
    }
    let ask = hears(room);
    let Ask::Piece {
        nonce,
        job: asked,
        stream,
        end,
    } = ask
    else {
        unreachable!("asked {ask:?}, not for a piece of {name}");
    };
    assert_eq!((asked, stream, end), (job(name), Stream::Stdout, End::Head));
    says(
        room,
        &Say::Piece {
            nonce,
            bytes: out.to_vec(),
        },
    );
}

/// A whole job, as the supervisor serves it.
fn serves(room: &UnixStream, name: &str, code: u8, out: &[u8]) {
    starts(room, name);
    ends(room, name, Ended::Exited(code), out);
}

/// How a job that ended came out: how, why it was stopped, and what was
/// kept of its standard output.
fn outcome(state: &RoomJobState) -> (Ended, Option<RoomJobStopped>, Captured) {
    let RoomJobState::Ended {
        how,
        stopped,
        stdout,
        ..
    } = state
    else {
        unreachable!("{state:?} isn't an end");
    };
    (*how, *stopped, *stdout)
}

/// The answer to an ask: whether it started the job, and how the job is.
fn answered(answer: &Receiver<JobReply>) -> (bool, RoomJobState) {
    let told = wait(answer).unwrap();
    (told.started, told.job.state)
}

/// The ends of a session's Room that a test may close: each stays open
/// until the session has ended unless the test takes it.
struct Far {
    room: Option<UnixStream>,
    alive: Option<OwnedFd>,
}

impl Far {
    const fn room(&self) -> &UnixStream {
        self.room.as_ref().unwrap()
    }
}

/// Ends `stream` for its other end now. Dropping it alone doesn't where
/// the end must be seen at once: another test's forked child may hold a
/// copy of it for a moment, and the socket closes only with the last.
fn gone(stream: &UnixStream) {
    stream.shutdown(std::net::Shutdown::Both).unwrap();
}

fn send(mut room: &UnixStream, bytes: &[u8]) {
    room.write_all(bytes).unwrap();
}

/// Closes a session's supervisor socket when a test leaves, however it
/// leaves: a test that fails must not wait on a session nothing ends.
struct ClosedAtEnd(UnixStream);

impl Drop for ClosedAtEnd {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

/// Waits for a session to end by itself, for longer than any of its
/// waits, then closes its supervisor's socket, so that the thread that
/// holds it can be joined either way.
fn seen_out<T>(held: std::thread::ScopedJoinHandle<'_, T>, room: &UnixStream) -> T {
    let until = Instant::now() + LONG * 2;
    while !held.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = room.shutdown(std::net::Shutdown::Both);
    held.join().unwrap()
}

/// Why a session ended that `script` was the supervisor of, with a first
/// job, `first`, asked for when `asked`. Nothing else ends it: its owner,
/// its requester and whatever `script` left open outlive it.
fn ended_with(limits: Limits, asked: bool, script: impl FnOnce(&mut Far)) -> String {
    let (rig, mut kept) = new_rig(limits);
    let Rig {
        door,
        room,
        supervisor,
        launcher,
        alive,
        ..
    } = rig;
    let _asked = asked.then(|| ask_run(&door, "first"));
    let closer = room.try_clone().unwrap();
    let mut far = Far {
        room: Some(room),
        alive: Some(alive),
    };
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(closer.try_clone().unwrap());
        let held = scope.spawn(|| kept.keep(&supervisor, launcher.as_fd()).unwrap_err());
        script(&mut far);
        seen_out(held, &closer)
    })
}

fn ended_by(asked: bool, script: impl FnOnce(&mut Far)) -> String {
    ended_with(limits(), asked, script)
}

#[test]
fn an_installed_session_lives_an_hour_and_idles_fifteen_minutes() {
    assert_eq!(
        Limits::INSTALLED,
        Limits {
            cap: Duration::from_secs(3600),
            idle: Duration::from_secs(900),
            ready: Duration::from_secs(30),
            answer: Duration::from_secs(10),
            stop: Duration::from_secs(5),
            retry: Duration::from_secs(5),
        }
    );
}

/// Which of a session's own waits ends it first: readiness until the
/// supervisor is ready, then idleness unless it has something in hand,
/// and the time limit over all of them. A tie goes to the wait itself.
#[test]
fn the_next_wait_to_run_out_follows_what_the_session_is_doing() {
    let limits = Limits {
        cap: Duration::from_secs(100),
        idle: Duration::from_secs(10),
        ready: Duration::from_secs(5),
        ..limits()
    };
    let started = Instant::now();
    let at = |seconds| started + Duration::from_secs(seconds);
    let clock = |used, ready: bool| Clock {
        started,
        used: at(used),
        ready: ready.then_some(Known::Unnamed),
    };
    let unready = clock(0, false);
    assert_eq!(unready.due(&limits, false), (at(5), Due::Unready));
    assert_eq!(unready.due(&limits, true), (at(5), Due::Unready));

    let idle = clock(20, true);
    assert_eq!(idle.due(&limits, false), (at(30), Due::Idle));
    assert_eq!(idle.due(&limits, true), (at(100), Due::Cap));

    assert_eq!(clock(95, true).due(&limits, false), (at(100), Due::Cap));
    assert_eq!(clock(90, true).due(&limits, false), (at(100), Due::Idle));
    let short = Limits {
        cap: Duration::from_secs(3),
        ..limits
    };
    assert_eq!(unready.due(&short, false), (at(3), Due::Cap));
    let even = Limits {
        cap: Duration::from_secs(5),
        ..limits
    };
    assert_eq!(unready.due(&even, false), (at(5), Due::Unready));

    assert_eq!(Due::Unready.reason(), UNREADY);
    assert_eq!(Due::Cap.reason(), CAPPED);
    assert_eq!(Due::Idle.reason(), IDLE);
}

/// A frame is taken only when it is whole, none longer than its limit is
/// taken at all, and what follows a frame stays for the next taking.
#[test]
fn a_frame_is_taken_whole_and_the_next_stays() {
    let mut heard = b"\0\0\0".to_vec();
    assert_eq!(frame(&mut heard, 5), Ok(None));
    assert_eq!(heard, b"\0\0\0");
    let mut heard = b"\0\0\0\x05read".to_vec();
    assert_eq!(frame(&mut heard, 5), Ok(None));
    heard.push(b'y');
    assert_eq!(frame(&mut heard, 5), Ok(Some(b"ready".to_vec())));
    assert!(heard.is_empty(), "a taken frame stayed");
    let mut heard = b"\0\0\0\x02ab\0\0\0\x01c\0\0".to_vec();
    assert_eq!(frame(&mut heard, 5), Ok(Some(b"ab".to_vec())));
    assert_eq!(frame(&mut heard, 5), Ok(Some(b"c".to_vec())));
    assert_eq!(frame(&mut heard, 5), Ok(None));
    assert_eq!(heard, b"\0\0", "the start of the next frame was lost");
    let mut heard = b"\0\0\0\x06".to_vec();
    assert!(frame(&mut heard, 5).unwrap_err().contains("oversized"));
    let mut heard = b"\0\0\0\0".to_vec();
    assert_eq!(frame(&mut heard, 0), Ok(Some(Vec::new())));
    assert!(heard.is_empty());
}

/// Listening takes what is there and stops; it never holds more than a
/// frame of its limit with its length, and it says a closed socket is
/// closed.
#[test]
fn listening_is_bounded_by_the_frame_it_is_for() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut heard = Vec::new();
    assert_eq!(listen(&stream, &mut heard, 10, "closed"), Ok(()));
    assert!(heard.is_empty());
    peer.write_all(&[7; 9000]).unwrap();
    assert_eq!(listen(&stream, &mut heard, 8200, "closed"), Ok(()));
    assert_eq!(heard.len(), 8204, "the bound is a frame and its length");
    assert_eq!(listen(&stream, &mut heard, 8200, "closed"), Ok(()));
    assert_eq!(heard.len(), 8204, "a full buffer took more");
    heard.clear();
    assert_eq!(listen(&stream, &mut heard, 8200, "closed"), Ok(()));
    assert_eq!(heard, vec![7; 796], "what was left was lost");
    heard.clear();
    peer.write_all(b"last").unwrap();
    gone(&peer);
    drop(peer);
    assert_eq!(listen(&stream, &mut heard, 10, "closed"), Ok(()));
    assert_eq!(heard, b"last", "what came before the close was dropped");
    assert_eq!(
        listen(&stream, &mut heard, 10, "closed"),
        Err(String::from("closed"))
    );
    assert_eq!(heard, b"last");
}

/// A read that fails is an end, not silence to wait through. A socket
/// that was never connected fails every read.
#[test]
fn a_failed_read_from_the_supervisor_is_not_silence() {
    use rustix::net::{AddressFamily, SocketType, socket};
    let stream = UnixStream::from(socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap());
    stream.set_nonblocking(true).unwrap();
    let mut heard = Vec::new();
    let said = listen(&stream, &mut heard, 10, "closed").unwrap_err();
    assert!(
        said.starts_with("cannot read from the Room supervisor"),
        "{said}"
    );
    assert!(heard.is_empty());
}

/// An ask is with the supervisor only when all of it went at once. One
/// the socket took part of isn't sent, and awaits no answer.
#[test]
fn an_ask_the_supervisor_cannot_take_whole_is_not_sent() {
    let (rig, mut kept) = new_rig(limits());
    rig.supervisor.set_nonblocking(true).unwrap();
    // As small as the kernel allows: far less than the start below.
    rustix::net::sockopt::set_socket_send_buffer_size(&rig.supervisor, 1).unwrap();
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, _answer) = mpsc::channel();
    let mut large = a_run("large", &["true"]);
    large.stdin = vec![0; crate::room_job::STDIN_BYTES];
    let asked = Instant::now();
    kept.run(large, ordinary(), requester, asked, asked + LONG, reply);
    assert_eq!(
        kept.ask(&rig.supervisor, &Known::Unnamed, Instant::now()),
        Err(String::from(UNSENT))
    );
    assert!(kept.asked.is_none(), "an unsent ask awaits an answer");

    let (rig, mut kept) = new_rig(limits());
    rig.supervisor.set_nonblocking(true).unwrap();
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, _answer) = mpsc::channel();
    kept.run(
        a_run("small", &["true"]),
        ordinary(),
        requester,
        asked,
        asked + LONG,
        reply,
    );
    assert_eq!(
        kept.ask(&rig.supervisor, &Known::Unnamed, Instant::now()),
        Ok(())
    );
    let asked = hears(&rig.room);
    assert_eq!(
        kept.asked.as_ref().map(|(nonce, ..)| nonce.as_str()),
        Some(asked.nonce())
    );
    // One at a time: nothing more goes until that is answered.
    assert_eq!(
        kept.ask(&rig.supervisor, &Known::Unnamed, Instant::now()),
        Ok(())
    );
    assert!(unasked(&rig.room, Duration::ZERO));
}

#[test]
fn the_wake_socket_is_emptied_and_says_when_its_owner_is_gone() {
    let (door, seat) = Door::pair().unwrap();
    assert!(rested(&seat.wake), "an empty wake socket is still owned");
    for _ in 0..200 {
        assert!(door.send(Message::End { reason: "x" }).is_ok());
    }
    assert!(rested(&seat.wake));
    let quiet = hatchling_sys::wait_readable_for(&[seat.wake.as_fd()], Duration::ZERO).unwrap();
    assert_eq!(quiet, [false], "wake bytes were left behind");
    gone(&door.wake);
    drop(door);
    assert!(!rested(&seat.wake));
}

#[test]
fn a_length_of_time_is_told_in_whole_milliseconds() {
    assert_eq!(millis(Duration::from_millis(1500)), 1500);
    assert_eq!(millis(Duration::from_micros(2999)), 2);
    assert_eq!(millis(Duration::ZERO), 0);
    assert_eq!(millis(Duration::MAX), u64::MAX);
}

/// When the session next has something to do: the earliest of its own
/// wait, an ask the supervisor hasn't answered, each running job's limit
/// or the end of its grace once it is stopped, and the wait of each
/// caller whose job runs.
#[test]
fn the_next_thing_due_is_the_earliest_in_hand() {
    let limits = Limits {
        cap: Duration::from_secs(100),
        idle: Duration::from_secs(50),
        ready: Duration::from_secs(5),
        answer: Duration::from_secs(7),
        stop: Duration::from_secs(3),
        retry: LONG,
    };
    let (_rig, mut kept) = new_rig(limits);
    let began = Instant::now();
    let at = |seconds: u64| began + Duration::from_secs(seconds);
    let clock = Clock {
        started: began,
        used: began,
        ready: Some(Known::Unnamed),
    };
    assert_eq!(kept.next(&clock), at(50), "idle, with nothing in hand");
    kept.flights.insert(
        job("a"),
        Flight {
            argv: Vec::new(),
            dir: String::new(),
            stdin: Vec::new(),
            placed: began,
            limit: at(20),
            sent: true,
            started: true,
            stopping: None,
            landed: None,
        },
    );
    assert_eq!(kept.next(&clock), at(20), "a running job's limit");
    kept.asked = Some((String::from("n"), Asking::Stop(job("a")), at(1)));
    assert_eq!(kept.next(&clock), at(8), "an ask's answer");
    kept.asked = None;
    let stopped = Some((at(2), RoomJobStopped::Limit));
    kept.flights.get_mut(&job("a")).unwrap().stopping = stopped;
    assert_eq!(kept.next(&clock), at(5), "a stopped job's grace");
    // A caller's wait counts only while its job runs.
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, _answer) = mpsc::channel();
    kept.waiters.push(Waiter {
        job: job("a"),
        requester,
        reply,
        until: at(1),
        started: true,
        longer: false,
    });
    assert_eq!(kept.next(&clock), at(5), "a wait on a job being stopped");
    kept.flights.get_mut(&job("a")).unwrap().stopping = None;
    assert_eq!(kept.next(&clock), at(1), "a wait on a running job");
    kept.flights.get_mut(&job("a")).unwrap().started = false;
    assert_eq!(kept.next(&clock), at(20), "a wait on a job not started");
    // A job that has ended has no limit left to reach, and isn't running.
    let flight = kept.flights.get_mut(&job("a")).unwrap();
    flight.started = true;
    flight.landed = Some(Landed {
        state: RoomJobState::Lost { why: String::new() },
        pieces: Default::default(),
        wanted: 1,
    });
    assert_eq!(kept.next(&clock), at(100), "an ended job");
}

/// A job that is running keeps its session from idling, though nobody
/// waits for it and nothing is asked of the supervisor.
#[test]
fn a_running_job_keeps_its_session_from_idling() {
    let (rig, mut kept) = new_rig(Limits {
        idle: SHORT,
        ..limits()
    });
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let impatient = Checked {
            wait: Duration::ZERO,
            ..ordinary()
        };
        let (_broker, answer) = ask_held(&rig.door, "quiet", impatient);
        starts(&rig.room, "quiet");
        assert!(matches!(answered(&answer).1, RoomJobState::Running { .. }));
        std::thread::sleep(SHORT * 3);
        assert!(!held.is_finished(), "a session with a job running idled");
        ends(&rig.room, "quiet", Ended::Exited(0), b"");
        assert_eq!(seen_out(held, &rig.room), IDLE);
    });
}

/// The ledger keeps only so many jobs that are over: the oldest goes.
#[test]
fn the_ledger_lets_its_oldest_job_go() {
    let mut ledger = Ledger::default();
    for number in 0..=LEDGER_MAX {
        ledger.put(job(&format!("job-{number}")), Over::lost("then"));
    }
    assert!(ledger.get(&job("job-0")).is_none());
    assert_eq!(ledger.get(&job("job-1")), Some(&Over::lost("then")));
    assert!(ledger.get(&job(&format!("job-{LEDGER_MAX}"))).is_some());
    assert_eq!(ledger.over.len(), LEDGER_MAX);
}

/// A second job runs in the Room the first one started: the session is
/// still held between them, each is asked of the supervisor as it was
/// asked for, and each answer is its own job's, with what it wrote.
#[test]
fn a_session_runs_one_job_after_another_in_the_same_room() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (_first_broker, first) = ask_run(&rig.door, "one");
        say_ready(&rig.room);
        let asked = starts(&rig.room, "one");
        let Ask::Start {
            argv, dir, stdin, ..
        } = asked
        else {
            unreachable!()
        };
        assert_eq!(
            (argv.as_slice(), dir.as_str()),
            (&[String::from("true")][..], "/workspace")
        );
        assert!(stdin.is_empty());
        ends(&rig.room, "one", Ended::Exited(23), b"out\n");
        let (started, state) = answered(&first);
        assert!(started);
        assert_eq!(outcome(&state), (Ended::Exited(23), None, short(b"out\n")));

        let (_second_broker, second) = ask_run(&rig.door, "two");
        serves(&rig.room, "two", 0, b"");
        assert_eq!(outcome(&answered(&second).1).0, Ended::Exited(0));
        assert!(!held.is_finished(), "the session ended between jobs");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert!(opened(&rig.ledger).get(&job("two")).is_some());
    let kept = opened(&rig.ledger).get(&job("one")).cloned().unwrap();
    assert_eq!(kept.piece(Stream::Stdout, End::Head), Ok(b"out\n".to_vec()));
    assert_eq!(kept.piece(Stream::Stdout, End::Tail), Ok(Vec::new()));
    assert_eq!(kept.piece(Stream::Stderr, End::Head), Ok(Vec::new()));
}

/// A job asked for before the supervisor is ready waits for it, and what
/// the supervisor says may come in parts, or several things at once.
#[test]
fn a_job_waits_for_readiness_and_what_is_said_may_come_in_parts() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (_broker, answer) = ask_run(&rig.door, "early");
        assert!(unasked(&rig.room, SHORT), "asked before readiness");
        send(&rig.room, b"\0\0\0\x05rea");
        assert!(unasked(&rig.room, SHORT), "asked on part of readiness");
        send(&rig.room, b"dy");
        let Ask::Start { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        // Its start and its end, in one write cut in two.
        let mut both = Vec::new();
        for said in [
            Say::Started { nonce },
            Say::Ended {
                job: job("early"),
                how: Ended::Exited(4),
                stdout: Captured::default(),
                stderr: Captured::default(),
            },
        ] {
            let body = serde_json::to_vec(&said).unwrap();
            both.extend(u32::try_from(body.len()).unwrap().to_be_bytes());
            both.extend(body);
        }
        let (first, rest) = both.split_at(both.len() - 7);
        send(&rig.room, first);
        assert!(unanswered(&answer), "answered on part of an end");
        send(&rig.room, rest);
        assert_eq!(outcome(&answered(&answer).1).0, Ended::Exited(4));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// Jobs run side by side, each ends as itself, and only so many run at
/// once: one more waits, and starts as soon as another has ended.
#[test]
fn only_so_many_jobs_run_at_once_and_each_ends_as_itself() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let names = ["a", "b", "c", "d"];
        assert_eq!(names.len(), RUNNING_MAX);
        let mut asked = Vec::new();
        for name in names {
            asked.push(ask_run(&rig.door, name));
            starts(&rig.room, name);
        }
        asked.push(ask_run(&rig.door, "e"));
        assert!(unasked(&rig.room, SHORT), "one too many was started");
        // The last to start is the first to end, and the fifth has its
        // place without being asked for again.
        ends(&rig.room, "d", Ended::Exited(1), b"d");
        starts(&rig.room, "e");
        for (code, name) in (2_u8..).zip(["c", "b", "a", "e"]) {
            ends(&rig.room, name, Ended::Exited(code), name.as_bytes());
        }
        for ((_, answer), code) in asked.iter().zip([4_u8, 3, 2, 1, 5]) {
            let (started, state) = answered(answer);
            assert!(started);
            assert_eq!(outcome(&state).0, Ended::Exited(code));
        }
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// Takes every place in the Room with a job of each of `names`.
fn takes_every_place(
    door: &Door,
    room: &UnixStream,
    names: [&str; 4],
) -> Vec<(UnixStream, Receiver<JobReply>)> {
    names
        .into_iter()
        .map(|name| {
            let asked = ask_run(door, name);
            starts(room, name);
            asked
        })
        .collect()
}

/// A job to wait in line, as `run` puts it there.
fn queued(name: &str) -> Queued {
    Queued {
        job: job(name),
        argv: Vec::new(),
        dir: String::new(),
        stdin: Vec::new(),
        limit: LONG,
    }
}

/// Gives the job `name` a place at `now`, as the supervisor has it once it
/// was sent.
fn has_a_place<D, P>(kept: &mut Kept<D, P>, name: &str, now: Instant)
where
    D: FnMut(RoomDiskOp) -> DiskReply,
    P: FnMut(&InboxOp) -> InboxReply,
{
    kept.place(queued(name), now);
    kept.flights.get_mut(&job(name)).unwrap().sent = true;
    kept.asks.clear();
}

/// Puts the job `name` in line for a caller that waits `until` then: the
/// broker's end of its connection, and where its answer comes.
fn waits_in_line<D, P>(
    kept: &mut Kept<D, P>,
    name: &str,
    until: Instant,
) -> (UnixStream, Receiver<JobReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    kept.line.push_back(queued(name));
    kept.waiters.push(Waiter {
        job: job(name),
        requester,
        reply,
        until,
        started: true,
        longer: true,
    });
    (broker, answer)
}

/// The jobs that wait in line, the first first.
fn in_line<D, P>(kept: &Kept<D, P>) -> Vec<&str> {
    kept.line.iter().map(|queued| queued.job.as_str()).collect()
}

/// Jobs that wait start in the order they were asked for, whatever their
/// names, one for each place that comes free.
#[test]
fn jobs_that_wait_start_in_the_order_they_were_asked_for() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
        let waiting = ["z", "y", "x"].map(|name| ask_run(&rig.door, name));
        for (ending, next) in [("a", "z"), ("b", "y"), ("c", "x")] {
            assert!(unasked(&rig.room, SHORT), "{next} started without a place");
            ends(&rig.room, ending, Ended::Exited(0), b"");
            starts(&rig.room, next);
        }
        for ((_, answer), name) in waiting.iter().zip(["z", "y", "x"]) {
            assert!(answer.try_recv().is_err(), "answered as it started");
            ends(&rig.room, name, Ended::Exited(0), b"");
            assert!(answered(answer).0, "{name} says another ask started it");
        }
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job that has no place by the end of its caller's wait never starts.
/// Its caller is told how many run and how many of them are its own run's,
/// and its name is free.
#[test]
fn a_wait_for_a_place_that_runs_out_says_whose_the_places_are() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["ja-1", "jb-1", "ja-2", "jc-1"]);
        let asked = Instant::now();
        for (name, time, own) in [
            ("ja-3", SHORT, 2),
            ("jb-2", Duration::ZERO, 1),
            ("jd-1", Duration::ZERO, 0),
        ] {
            let held_to = Checked {
                wait: time,
                ..ordinary()
            };
            let (_broker, answer) = ask_held(&rig.door, name, held_to);
            assert_eq!(wait(&answer), Err(no_place(NONE_FREE, own, true)), "{name}");
            assert!(asked.elapsed() >= time, "{name} wasn't waited for");
            let (_known_broker, known) = ask_job(&rig.door, name, LONG);
            assert_eq!(wait(&known), Err(String::from(NO_JOB)), "{name}");
        }
        ends(&rig.room, "jb-1", Ended::Exited(0), b"");
        assert!(unasked(&rig.room, SHORT), "one that was refused started");
        let (_again_broker, again) = ask_run(&rig.door, "ja-3");
        serves(&rig.room, "ja-3", 0, b"");
        assert!(answered(&again).0, "its name wasn't free");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A caller that goes while its job waits takes it out of the line: it
/// never starts, and the next in line has its place.
#[test]
fn a_job_whose_caller_goes_while_it_waits_never_starts() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
        let (broker, left) = ask_run(&rig.door, "left");
        let (_stays_broker, stays) = ask_run(&rig.door, "stays");
        gone(&broker);
        assert_eq!(wait(&left), Err(String::from(REQUESTER_GONE)));
        ends(&rig.room, "a", Ended::Exited(0), b"");
        serves(&rig.room, "stays", 0, b"");
        assert!(answered(&stays).0);
        assert!(unasked(&rig.room, SHORT), "started for a caller that went");
        let (_none_broker, none) = ask_job(&rig.door, "left", LONG);
        assert_eq!(wait(&none), Err(String::from(NO_JOB)));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// The time a job may run, and how long it is said to have run, count from
/// when it has its place, not from when it was asked for.
#[test]
fn a_job_that_waited_has_its_whole_time_once_it_starts() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
        let brief = Checked {
            limit: SHORT,
            ..ordinary()
        };
        let (_broker, answer) = ask_held(&rig.door, "brief", brief);
        // It waits for longer than it may run.
        assert!(unasked(&rig.room, SHORT * 2), "started without a place");
        assert!(answer.try_recv().is_err(), "its limit passed as it waited");
        let freed = Instant::now();
        ends(&rig.room, "a", Ended::Exited(0), b"");
        starts(&rig.room, "brief");
        let Ask::Stop { nonce, job: late } = hears(&rig.room) else {
            unreachable!()
        };
        assert!(freed.elapsed() >= SHORT, "stopped before its limit");
        assert_eq!(late, job("brief"));
        says(&rig.room, &Say::Stopping { nonce });
        ends(&rig.room, "brief", Ended::Signaled(9), b"");
        let (_, state) = answered(&answer);
        assert_eq!(outcome(&state).1, Some(RoomJobStopped::Limit));
        let RoomJobState::Ended { ran_ms, .. } = state else {
            unreachable!()
        };
        assert!(ran_ms <= millis(freed.elapsed()), "its wait counts as run");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job in line doesn't keep its session past its time limit. Its caller
/// is let go without an answer, once the Room is down, to ask again of the
/// next session: nothing of the job is lost, because nothing of it ran.
/// Whoever only asked after it hears why the session ended.
#[test]
fn a_job_that_waits_keeps_no_session_from_its_time_limit() {
    let (rig, mut kept) = new_rig(Limits {
        cap: LONG / 2,
        ..limits()
    });
    let names = ["a", "b", "c", "d"];
    let _running = names.map(|name| ask_run(&rig.door, name));
    let (_broker, waiting) = ask_run(&rig.door, "waits");
    let (_after_broker, after) = ask_job(&rig.door, "waits", LONG);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        for name in names {
            starts(&rig.room, name);
        }
        seen_out(held, &rig.room);
    });
    assert_eq!(in_line(&kept), [""; 0], "a session that is over has a line");
    assert_eq!(
        waiting.try_recv(),
        Err(mpsc::TryRecvError::Empty),
        "let go before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(waiting.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(wait(&after), Err(String::from(CAPPED)));
    assert!(opened(&rig.ledger).get(&job("waits")).is_none());
    assert!(opened(&rig.ledger).get(&job("a")).is_some());
}

/// So is the caller of a job that had a place and was never given to the
/// supervisor, as when its place came free just before the time limit.
#[test]
fn a_job_with_a_place_and_no_start_goes_on_at_the_time_limit() {
    let (rig, mut kept) = new_rig(Limits {
        cap: SHORT,
        ..limits()
    });
    let (_broker, placed) = ask_run(&rig.door, "placed");
    let (_after_broker, after) = ask_job(&rig.door, "placed", LONG);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        // It is never ready, so nothing is sent to it.
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        seen_out(held, &rig.room);
    });
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(placed.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(wait(&after), Err(String::from(CAPPED)));
    assert!(opened(&rig.ledger).get(&job("placed")).is_none());
}

/// A job that waited in line as its session reached its time limit is
/// asked for again of the next one, for the same caller.
#[test]
fn a_job_in_line_goes_on_to_the_next_session() {
    let started = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&started);
    let sessions = Sessions::new(Arc::default(), move |seat: Seat| {
        let generation = count.fetch_add(1, Atomic::SeqCst) + 1;
        std::thread::Builder::new().spawn(move || {
            if generation > 1 {
                stand_in(generation, &seat);
                return;
            }
            let brief = Limits {
                cap: SHORT,
                ..limits()
            };
            let mut kept = Kept::new(
                seat,
                brief,
                Arc::default(),
                |_: RoomDiskOp| -> DiskReply { unreachable!() },
                |_: &InboxOp| -> InboxReply { unreachable!() },
            );
            for name in ["a", "b", "c", "d"] {
                has_a_place(&mut kept, name, Instant::now());
            }
            let (supervisor, _room) = UnixStream::pair().unwrap();
            let (launcher, _alive) = hatchling_sys::pipe().unwrap();
            kept.hold(&supervisor, launcher.as_fd());
            assert_eq!(kept.owed.len(), 1, "the job wasn't in line");
            kept.finish(Ok(()), |_| unreachable!());
        })
    });
    assert_eq!(run(&sessions, "waits"), Ok(stood_in(2, "waits")));
    assert_eq!(started.load(Atomic::SeqCst), 2);
}

/// A session that ends for any other reason tells whoever waits in line
/// why, as it tells the rest: its supervisor stopped answering, or its disk
/// is being closed. The job never ran, so it isn't kept as lost.
#[test]
fn a_line_hears_why_its_session_ended() {
    for (quiet, why) in [(true, UNANSWERED), (false, DISK_CLOSING)] {
        let (rig, mut kept) = new_rig(Limits {
            answer: if quiet { LONG / 5 } else { LONG },
            ..limits()
        });
        let mut closed = None;
        let (_running, (_broker, waiting)) = std::thread::scope(|scope| {
            let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
            let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
            say_ready(&rig.room);
            let running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
            let waits = ask_run(&rig.door, "waits");
            if quiet {
                let _stopping = ask_stop(&rig.door, "a");
                assert!(matches!(hears(&rig.room), Ask::Stop { .. }));
            } else {
                closed = Some(ask_disk(&rig.door, RoomDiskOp::Close));
            }
            seen_out(held, &rig.room);
            (running, waits)
        });
        kept.finish(Ok(()), |_| Ok(None));
        assert_eq!(wait(&waiting), Err(String::from(why)));
        assert!(opened(&rig.ledger).get(&job("waits")).is_none(), "{why}");
        assert!(opened(&rig.ledger).get(&job("a")).is_some(), "{why}");
        assert!(closed.is_none_or(|closed| wait(&closed) == Ok(None)));
    }
}

/// The line has an end: one more job than may wait is refused as it is
/// asked for, and those in line are left as they were.
#[test]
fn only_so_many_jobs_wait_in_line() {
    let (rig, mut kept) = new_rig(limits());
    let asked: Vec<_> = (0..RUNNING_MAX + LINE_MAX)
        .map(|count| ask_run(&rig.door, &format!("ja-{count}")))
        .collect();
    assert_eq!(kept.intake(), Ok(()));
    assert_eq!((kept.taken(), kept.line.len()), (4, 16));
    for (name, own) in [("ja-over", 4), ("jb-1", 0)] {
        let (_broker, refused) = ask_run(&rig.door, name);
        assert_eq!(kept.intake(), Ok(()));
        assert_eq!(wait(&refused), Err(no_place(LINE_FULL, own, false)));
    }
    assert_eq!(kept.line.len(), LINE_MAX);
    assert!(asked.iter().all(|(_, answer)| answer.try_recv().is_err()));
}

/// A free place goes to whoever has waited longest, one job to a place,
/// and a job asked for meanwhile doesn't go before them. One that has
/// ended has given its place up, and isn't counted as running.
#[test]
fn a_free_place_goes_to_the_first_in_line() {
    let (_rig, mut kept) = new_rig(limits());
    let now = Instant::now();
    for name in ["ja-1", "ja-2", "jb-1", "jc-1"] {
        has_a_place(&mut kept, name, now);
    }
    let _waits = waits_in_line(&mut kept, "jz-1", now + LONG);
    kept.fill(now);
    assert_eq!(in_line(&kept), ["jz-1"], "it had a place none had left");
    assert_eq!((kept.taken(), kept.own(&job("ja-9"))), (4, 2));

    kept.flights.get_mut(&job("ja-1")).unwrap().landed = Some(Landed {
        state: RoomJobState::Lost { why: String::new() },
        pieces: Default::default(),
        wanted: 1,
    });
    assert_eq!((kept.taken(), kept.own(&job("ja-9"))), (3, 1));
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, _answer) = mpsc::channel();
    let late = a_run("jy-1", &["true"]);
    kept.run(late, ordinary(), requester, now, now + LONG, reply);
    assert_eq!(in_line(&kept), ["jz-1", "jy-1"], "it went before another");
    kept.fill(now);
    assert_eq!(in_line(&kept), ["jy-1"]);
    assert_eq!(kept.asks, [Asking::Start(job("jz-1"))]);
}

/// A place that comes free is given to nobody who has gone, though the
/// session hasn't been told yet that they have: the next in line has it.
#[test]
fn a_free_place_is_not_given_to_a_caller_that_has_gone() {
    let (_rig, mut kept) = new_rig(limits());
    let now = Instant::now();
    for name in ["a", "b", "c"] {
        has_a_place(&mut kept, name, now);
    }
    let (broker, left) = waits_in_line(&mut kept, "left", now + LONG);
    let (_stays_broker, stays) = waits_in_line(&mut kept, "stays", now + LONG);
    gone(&broker);
    kept.fill(now);
    assert_eq!(left.try_recv(), Ok(Err(String::from(REQUESTER_GONE))));
    assert_eq!(kept.asks, [Asking::Start(job("stays"))]);
    assert_eq!((kept.taken(), kept.line.len()), (4, 0));
    assert!(stays.try_recv().is_err(), "told before it started");
}

/// A caller that has gone before its ask is taken in starts nothing, though
/// a place is free. The broker asks after its job on another connection,
/// and may be told first that there is none: nothing would stop it then.
#[test]
fn a_job_asked_for_by_a_caller_that_has_gone_never_starts() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        assert_eq!(wait(&ask_probe(&rig.door)), Ok(()), "it isn't ready");
        let (_first_broker, first) = ask_job(&rig.door, "left", LONG);
        assert_eq!(wait(&first), Err(String::from(NO_JOB)));
        let (broker, requester) = UnixStream::pair().unwrap();
        gone(&broker);
        let (reply, left) = mpsc::channel();
        let sent = rig.door.send(Message::Run {
            run: Box::new(a_run("left", &["true"])),
            checked: ordinary(),
            requester,
            asked: Instant::now(),
            until: Instant::now() + LONG,
            reply,
        });
        assert!(sent.is_ok(), "the session had ended");
        assert_eq!(wait(&left), Err(String::from(REQUESTER_GONE)));
        assert!(unasked(&rig.room, SHORT), "started for a caller that went");
        let (_none_broker, none) = ask_job(&rig.door, "left", LONG);
        assert_eq!(wait(&none), Err(String::from(NO_JOB)));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// Nor when it would take the last place: with none left to give, nobody
/// looks again for callers that have gone before the job is sent.
#[test]
fn a_caller_that_has_gone_does_not_take_the_last_place() {
    let (_rig, mut kept) = new_rig(limits());
    let now = Instant::now();
    for name in ["a", "b", "c"] {
        has_a_place(&mut kept, name, now);
    }
    let (broker, requester) = UnixStream::pair().unwrap();
    gone(&broker);
    let (reply, left) = mpsc::channel();
    let run = a_run("left", &["true"]);
    kept.run(run, ordinary(), requester, now, now + LONG, reply);
    assert_eq!(left.try_recv(), Ok(Err(String::from(REQUESTER_GONE))));
    assert!(kept.asks.is_empty(), "it was given the last place");
    assert_eq!((kept.taken(), kept.line.len()), (3, 0));
}

/// The limit of a job that has a place at once counts from when its session
/// was asked, not from when the thread came to it: its caller may wait
/// exactly as long, and is told how it came out.
#[test]
fn a_limit_counts_from_the_ask_of_this_session() {
    let (_rig, mut kept) = new_rig(limits());
    let asked = Instant::now();
    let until = asked + SHORT;
    std::thread::sleep(Duration::from_millis(20));
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, _answer) = mpsc::channel();
    kept.run(
        a_run("j", &["true"]),
        ordinary(),
        requester,
        asked,
        until,
        reply,
    );
    let flight = kept.flights.get(&job("j")).unwrap();
    assert_eq!((flight.placed, flight.limit), (asked, asked + LONG));
    assert_eq!(kept.waiters.first().unwrap().until, until);
}

/// Asked first, a job's limit and its caller's wait count from one moment.
/// Asked again of the next session, its limit counts from then, and its
/// caller waits no longer than it said.
#[test]
fn a_job_asked_for_again_has_its_whole_limit_and_what_is_left_of_the_wait() {
    let (seen, saw) = mpsc::channel();
    let sessions = Sessions::new(Arc::default(), move |seat: Seat| {
        let seen = seen.clone();
        std::thread::Builder::new().spawn(move || {
            if let Ok(Message::Run {
                asked,
                until,
                reply,
                ..
            }) = seat.inbox.try_recv()
            {
                // The first session ends without an answer, 20 ms on.
                let _ = seen.send((asked, until));
                if asked + Duration::from_secs(2) == until {
                    std::thread::sleep(Duration::from_millis(20));
                } else {
                    let _ = reply.send(Ok(stood_in(1, "again")));
                }
            }
        })
    });
    let (_broker, requester) = UnixStream::pair().unwrap();
    let brief = RoomRun {
        wait_secs: 2,
        ..a_run("again", &["true"])
    };
    assert_eq!(sessions.run(&brief, &requester), Ok(stood_in(1, "again")));
    let (first, second) = (wait(&saw), wait(&saw));
    assert_eq!(first.1, first.0 + Duration::from_secs(2));
    assert!(second.0 >= first.0 + Duration::from_millis(20));
    assert_eq!(second.1, first.1, "its caller waits longer than it said");
}

/// A job in line is in hand: its session isn't idle, and the end of its
/// caller's wait is looked for. Its caller is told there was no place only
/// then, and only while there is none.
#[test]
fn a_job_in_line_is_in_hand_until_its_callers_wait_is_over() {
    let (_rig, mut kept) = new_rig(Limits {
        cap: Duration::from_secs(100),
        idle: Duration::from_secs(50),
        ..limits()
    });
    let began = Instant::now();
    let at = |seconds: u64| began + Duration::from_secs(seconds);
    let clock = Clock {
        started: began,
        used: began,
        ready: Some(Known::Unnamed),
    };
    kept.line.push_back(queued("waits"));
    assert!(kept.wanted());
    assert_eq!(kept.next(&clock), at(100), "a session with a line idles");
    let (_broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    kept.waiters.push(Waiter {
        job: job("waits"),
        requester,
        reply,
        until: at(8),
        started: true,
        longer: true,
    });
    assert_eq!(kept.next(&clock), at(8), "a wait for a place");
    kept.waited(at(8));
    assert!(answer.try_recv().is_err(), "refused with places free");
    for name in ["a", "b", "c", "d"] {
        kept.place(queued(name), at(1));
        // As sent: only what is unsent and unwanted is let go.
        kept.flights.get_mut(&job(name)).unwrap().sent = true;
    }
    // Nor is one whose job has a place and hasn't started told anything.
    let (_other_broker, requester) = UnixStream::pair().unwrap();
    let (reply, unstarted) = mpsc::channel();
    kept.waiters.push(Waiter {
        job: job("a"),
        requester,
        reply,
        until: at(8),
        started: true,
        longer: true,
    });
    kept.waited(at(7));
    assert!(
        answer.try_recv().is_err(),
        "refused before its wait was over"
    );
    kept.waited(at(8));
    assert_eq!(answer.try_recv(), Ok(Err(no_place(NONE_FREE, 0, true))));
    assert!(unstarted.try_recv().is_err(), "told of a job not started");
    assert_eq!(in_line(&kept), [""; 0], "it may still start");
    assert_eq!(kept.taken(), 4, "another job was let go with it");
}

/// A job in line has its name: asked for again it isn't put in line twice,
/// whoever asks after it hears of it, and it goes only when the last who
/// waits for it has.
#[test]
fn a_name_in_line_is_known() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
        let (_first_broker, first) = ask_run(&rig.door, "once");
        let (_again_broker, again) = ask_run(&rig.door, "once");
        let (_now_broker, now) = ask_job(&rig.door, "once", Duration::ZERO);
        assert_eq!(wait(&now), Err(no_place(NONE_FREE, 0, false)));
        ends(&rig.room, "a", Ended::Exited(0), b"");
        starts(&rig.room, "once");
        ends(&rig.room, "b", Ended::Exited(0), b"");
        assert!(unasked(&rig.room, SHORT), "it was in line twice");
        ends(&rig.room, "once", Ended::Exited(7), b"");
        let (started, state) = answered(&first);
        assert!(started);
        assert_eq!(answered(&again), (false, state));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job stopped while it waits leaves the line: whoever waited for it
/// hears why, and there is no such job.
#[test]
fn a_job_stopped_in_line_never_starts() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let _running = takes_every_place(&rig.door, &rig.room, ["a", "b", "c", "d"]);
        let (_broker, waiting) = ask_run(&rig.door, "waits");
        let (_stop_broker, stop) = ask_stop(&rig.door, "waits");
        assert_eq!(wait(&waiting), Err(String::from(UNPLACED)));
        assert_eq!(wait(&stop), Err(String::from(NO_JOB)));
        ends(&rig.room, "a", Ended::Exited(0), b"");
        assert!(unasked(&rig.room, SHORT), "a job that was stopped started");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// Before anything is launched, a job in line is reason enough to launch,
/// when all that were before it have been let go.
#[test]
fn a_room_is_launched_for_a_job_in_line() {
    let (rig, mut kept) = new_rig(limits());
    let before = ["a", "b", "c", "d"].map(|name| ask_run(&rig.door, name));
    let (_broker, _waiting) = ask_run(&rig.door, "waits");
    assert_eq!(kept.intake(), Ok(()));
    assert_eq!(kept.taken(), 4);
    assert_eq!(in_line(&kept), ["waits"]);
    for (broker, _) in &before {
        gone(broker);
    }
    assert_eq!(kept.begin(), Ok(()));
    assert_eq!(kept.taken(), 0);
    assert_eq!(in_line(&kept), ["waits"]);
}

/// What a caller that got no place is told: how many run, how many of them
/// are its own, and what to do.
#[test]
fn a_caller_that_gets_no_place_is_told_what_to_do() {
    assert_eq!(
        no_place(NONE_FREE, 0, true),
        "the Room runs 4 programs at once, and no place came free in time. None of those running is yours: ask again later, or wait longer"
    );
    assert_eq!(
        no_place(NONE_FREE, 0, false),
        "the Room runs 4 programs at once, and no place came free in time. None of those running is yours: ask again later"
    );
    assert_eq!(
        no_place(NONE_FREE, 1, true),
        "the Room runs 4 programs at once, and no place came free in time. 1 of those running is yours: wait for it to end or stop it, or ask again later"
    );
    assert_eq!(
        no_place(LINE_FULL, 3, false),
        "the Room runs 4 programs at once, and as many as may wait for a place already do. 3 of those running are yours: wait for one to end or stop one, or ask again later"
    );
}

/// Only a caller that could have waited longer is told to: an agent waits
/// a minute at most.
#[test]
fn a_caller_that_waited_as_long_as_it_may_is_not_told_to_wait_longer() {
    let (rig, mut kept) = new_rig(limits());
    let _asked = [("ja-1", 59), ("jb-1", 60)].map(|(name, secs)| {
        let wait = Duration::from_secs(secs);
        ask_held(&rig.door, name, Checked { wait, ..ordinary() })
    });
    assert_eq!(kept.intake(), Ok(()));
    let longer: Vec<bool> = kept.waiters.iter().map(|waiter| waiter.longer).collect();
    assert_eq!(longer, [true, false]);
}

/// A name the session knows starts nothing: whoever asks by it again is
/// told of the job that has it, while it runs and once it is over.
#[test]
fn a_name_that_is_known_is_never_run_again() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let (_first_broker, first) = ask_run(&rig.door, "once");
        starts(&rig.room, "once");
        let (_again_broker, again) = ask_run(&rig.door, "once");
        assert!(unasked(&rig.room, SHORT), "a known name was started again");
        ends(&rig.room, "once", Ended::Exited(9), b"");
        let (started, state) = answered(&first);
        assert!(started);
        let (restarted, same) = answered(&again);
        assert!(!restarted, "the second ask says it started the job");
        assert_eq!(same, state);
        // Over, it is answered from the ledger.
        let (_later_broker, later) = ask_run(&rig.door, "once");
        assert_eq!(answered(&later), (false, state));
        assert!(unasked(&rig.room, SHORT), "a job that was over was started");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A caller waits for its job only as long as it said: then it is told
/// the job is running, once the supervisor has said it started. The job
/// runs on, and whoever asks by its name is told how it came out.
#[test]
fn a_caller_waits_only_so_long_and_its_job_runs_on() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let impatient = Checked {
            wait: Duration::ZERO,
            ..ordinary()
        };
        let (_broker, answer) = ask_held(&rig.door, "slow", impatient);
        let Ask::Start { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        assert!(unanswered(&answer), "told it runs before it started");
        says(&rig.room, &Say::Started { nonce });
        let (started, state) = answered(&answer);
        assert!(started);
        assert!(matches!(state, RoomJobState::Running { .. }), "{state:?}");

        let (_now_broker, now) = ask_job(&rig.door, "slow", Duration::ZERO);
        assert!(matches!(
            answered(&now),
            (false, RoomJobState::Running { .. })
        ));
        let (_wait_broker, waiting) = ask_job(&rig.door, "slow", LONG);
        assert!(unanswered(&waiting), "a wait was answered while it runs");
        ends(&rig.room, "slow", Ended::Exited(0), b"done\n");
        let (started, state) = answered(&waiting);
        assert!(!started);
        assert_eq!(outcome(&state).2, short(b"done\n"));
        let (_after_broker, after) = ask_job(&rig.door, "slow", LONG);
        assert_eq!(answered(&after), (false, state));
        let (_none_broker, none) = ask_job(&rig.door, "never", LONG);
        assert_eq!(wait(&none), Err(String::from(NO_JOB)));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job still running at its limit is stopped, and says so. The session
/// goes on: the next job runs in the same Room.
#[test]
fn a_job_past_its_limit_is_stopped_and_the_session_goes_on() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let brief = Checked {
            limit: SHORT,
            ..ordinary()
        };
        let asked = Instant::now();
        let (_broker, answer) = ask_held(&rig.door, "long", brief);
        starts(&rig.room, "long");
        let Ask::Stop {
            nonce,
            job: stopped,
        } = hears(&rig.room)
        else {
            unreachable!()
        };
        assert!(asked.elapsed() >= SHORT, "stopped before its limit");
        assert_eq!(stopped, job("long"));
        says(&rig.room, &Say::Stopping { nonce });
        assert!(unasked(&rig.room, SHORT), "stopped twice");
        ends(&rig.room, "long", Ended::Signaled(9), b"");
        let (how, why, _) = outcome(&answered(&answer).1);
        assert_eq!(
            (how, why),
            (Ended::Signaled(9), Some(RoomJobStopped::Limit))
        );

        let (_next_broker, next) = ask_run(&rig.door, "next");
        serves(&rig.room, "next", 0, b"");
        assert_eq!(outcome(&answered(&next).1).1, None);
        assert!(!held.is_finished(), "a limit ended the session");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A caller that waits as long as its job may run is told how the job
/// came out when it is stopped at its limit, not that it is running.
#[test]
fn a_caller_that_waits_out_the_limit_is_told_how_the_job_came_out() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let brief = Checked {
            limit: SHORT,
            wait: SHORT,
            ..ordinary()
        };
        let (_broker, answer) = ask_held(&rig.door, "long", brief);
        starts(&rig.room, "long");
        let Ask::Stop { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        // Its wait is over, and it is being stopped: nothing is said
        // until it has ended.
        let (_also_broker, also) = ask_job(&rig.door, "long", Duration::ZERO);
        assert!(unanswered(&answer), "told it runs as it was being stopped");
        assert!(unanswered(&also), "told it runs as it was being stopped");
        says(&rig.room, &Say::Stopping { nonce });
        ends(&rig.room, "long", Ended::Signaled(9), b"");
        let (started, state) = answered(&answer);
        assert!(started);
        assert_eq!(outcome(&state).1, Some(RoomJobStopped::Limit));
        assert_eq!(answered(&also), (false, state));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A stop that is asked for is asked of the supervisor once, and whoever
/// asked it and whoever ran the job are told how the job came out. A job
/// that is over is told as it is, and one that isn't known is said so.
#[test]
fn a_stop_is_asked_once_and_says_how_the_job_came_out() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let (_broker, ran) = ask_run(&rig.door, "stopped");
        starts(&rig.room, "stopped");
        let (_stop_broker, stop) = ask_stop(&rig.door, "stopped");
        let (_twice_broker, twice) = ask_stop(&rig.door, "stopped");
        let Ask::Stop { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        says(&rig.room, &Say::Stopping { nonce });
        assert!(unasked(&rig.room, SHORT), "stopped twice");
        ends(&rig.room, "stopped", Ended::Signaled(9), b"");
        let (started, state) = answered(&ran);
        assert!(started);
        assert_eq!(outcome(&state).1, Some(RoomJobStopped::Asked));
        assert_eq!(answered(&stop), (false, state.clone()));
        assert_eq!(answered(&twice), (false, state.clone()));
        let (_over_broker, over) = ask_stop(&rig.door, "stopped");
        assert_eq!(answered(&over), (false, state));
        assert!(unasked(&rig.room, SHORT), "a job that was over was stopped");
        let (_none_broker, none) = ask_stop(&rig.door, "never");
        assert_eq!(wait(&none), Err(String::from(NO_JOB)));

        // A stop that crosses its job's end: the supervisor has no such
        // job by then, and that is no fault.
        let (_cross_broker, crossed) = ask_run(&rig.door, "crossed");
        starts(&rig.room, "crossed");
        let (_cross_stop_broker, cross_stop) = ask_stop(&rig.door, "crossed");
        let Ask::Stop { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        ends(&rig.room, "crossed", Ended::Exited(0), b"");
        says(&rig.room, &Say::NoJob { nonce });
        assert_eq!(outcome(&answered(&crossed).1).0, Ended::Exited(0));
        assert!(wait(&cross_stop).is_ok());
        assert!(!held.is_finished(), "a crossed stop ended the session");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job that doesn't end within its grace after it was stopped ends the
/// session: it is lost with its Room, and is said to be, once the Room is
/// down.
#[test]
fn a_job_that_does_not_end_when_stopped_ends_the_session() {
    let (rig, mut kept) = new_rig(Limits {
        stop: SHORT,
        ..limits()
    });
    let (_broker, ran) = ask_run(&rig.door, "stuck");
    let (stop, stopped_at) = std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        starts(&rig.room, "stuck");
        // The clock starts before the stop is asked for: the session's
        // own starts when it takes the stop in, which is no earlier.
        let stopped_at = Instant::now();
        let (_stop_broker, stop) = ask_stop(&rig.door, "stuck");
        let Ask::Stop { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        says(&rig.room, &Say::Stopping { nonce });
        seen_out(held, &rig.room);
        (stop, stopped_at)
    });
    assert!(stopped_at.elapsed() >= SHORT, "its grace wasn't waited out");
    assert!(ran.try_recv().is_err(), "answered before the Room was down");
    kept.finish(Ok(()), |_| unreachable!());
    let lost = RoomJobState::Lost {
        why: String::from(UNSTOPPED),
    };
    assert_eq!(answered(&ran), (true, lost.clone()));
    assert_eq!(answered(&stop), (false, lost));
    let kept = opened(&rig.ledger).get(&job("stuck")).cloned().unwrap();
    assert_eq!(
        kept.piece(Stream::Stdout, End::Head),
        Err(String::from(LOST))
    );
}

/// A session with nothing in hand ends at its idle limit, counted from
/// when it last had something.
#[test]
fn an_idle_session_ends_at_its_idle_limit_counted_from_its_last_job() {
    let idle = Limits {
        idle: SHORT * 2,
        ..limits()
    };
    let started = Instant::now();
    let said = ended_with(idle, false, |far| say_ready(far.room()));
    assert_eq!(said, IDLE);
    assert!(started.elapsed() >= SHORT * 2);

    let mut finished = None;
    let said = ended_with(idle, true, |far| {
        say_ready(far.room());
        starts(far.room(), "first");
        std::thread::sleep(SHORT * 3);
        // The clock starts before the end is said: the session's own
        // starts when it hears it, which is no earlier.
        finished = Some(Instant::now());
        ends(far.room(), "first", Ended::Exited(0), b"");
    });
    assert_eq!(said, IDLE, "a session with a job in hand isn't idle");
    assert!(
        finished.unwrap().elapsed() >= SHORT * 2,
        "idleness was counted from before its last job ended"
    );
}

/// The time limit holds whatever the session is doing, and a job running
/// then is lost with it.
#[test]
fn a_session_ends_at_its_time_limit_whatever_it_is_doing() {
    let capped = Limits {
        cap: SHORT * 2,
        ..limits()
    };
    let said = ended_with(capped, true, |far| {
        say_ready(far.room());
        starts(far.room(), "first");
    });
    assert_eq!(said, CAPPED);

    let (rig, mut kept) = new_rig(capped);
    let (_broker, ran) = ask_run(&rig.door, "cut");
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        starts(&rig.room, "cut");
        seen_out(held, &rig.room);
    });
    kept.finish(Ok(()), |_| unreachable!());
    let lost = RoomJobState::Lost {
        why: String::from(CAPPED),
    };
    assert_eq!(answered(&ran), (true, lost));
}

/// A supervisor that is never ready, or stops answering, ends the
/// session.
#[test]
fn a_supervisor_that_goes_quiet_ends_the_session() {
    let unready = Limits {
        ready: SHORT,
        ..limits()
    };
    assert_eq!(ended_with(unready, true, |_| {}), UNREADY);
    let unanswering = Limits {
        answer: SHORT,
        ..limits()
    };
    let said = ended_with(unanswering, true, |far| {
        say_ready(far.room());
        let _unanswered = hears(far.room());
    });
    assert_eq!(said, UNANSWERED);
}

/// A job whose limit passes before the Room could start it is let go:
/// its caller hears why, nothing is asked of the supervisor for it, and
/// its name is free.
#[test]
fn a_job_whose_limit_passes_before_it_is_sent_is_let_go() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let brief = Checked {
            limit: SHORT,
            ..ordinary()
        };
        let (_broker, answer) = ask_held(&rig.door, "late", brief);
        let (_other_broker, other) = ask_run(&rig.door, "other");
        assert_eq!(wait(&answer), Err(String::from(EXPIRED)));
        say_ready(&rig.room);
        // What else was waiting to be asked still is.
        serves(&rig.room, "other", 0, b"");
        assert!(answered(&other).0);
        assert!(unasked(&rig.room, SHORT), "a job let go was started");
        let (_again_broker, again) = ask_run(&rig.door, "late");
        serves(&rig.room, "late", 0, b"");
        assert!(answered(&again).0, "its name wasn't free");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
    assert!(opened(&rig.ledger).get(&job("late")).is_some());
}

/// A job the supervisor says it didn't start is let go with why, and its
/// name is free.
#[test]
fn a_job_the_supervisor_does_not_start_is_let_go_with_why() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        // Both are asked before the supervisor is ready, so the session has
        // taken both in before it asks the supervisor anything: the second
        // must be waiting when the job is let go.
        let (_broker, answer) = ask_run(&rig.door, "absent");
        let (_also_broker, also) = ask_job(&rig.door, "absent", LONG);
        say_ready(&rig.room);
        let Ask::Start { nonce, .. } = hears(&rig.room) else {
            unreachable!()
        };
        let why = NotStarted::NoSuchProgram;
        says(&rig.room, &Say::NotStarted { nonce, why });
        let said = String::from(not_started(why));
        assert_eq!(wait(&answer), Err(said.clone()));
        assert_eq!(wait(&also), Err(said));
        let (_again_broker, again) = ask_run(&rig.door, "absent");
        serves(&rig.room, "absent", 0, b"");
        assert!(answered(&again).0, "its name wasn't free");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A caller that goes, or says more, is let go. Its job, once the
/// supervisor has it, runs on and is kept; one the supervisor never had
/// is let go with its caller.
#[test]
fn a_caller_that_goes_leaves_its_started_job_running() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        // Asked before readiness, and gone before it: never started.
        let (broker, _answer) = ask_run(&rig.door, "unsent");
        gone(&broker);
        std::thread::sleep(SHORT);
        say_ready(&rig.room);
        assert!(unasked(&rig.room, SHORT), "started for a caller that went");

        let (broker, _answer) = ask_run(&rig.door, "sent");
        starts(&rig.room, "sent");
        gone(&broker);
        let (mut talker, _talking) = ask_job(&rig.door, "sent", LONG);
        talker.write_all(b"more").unwrap();
        std::thread::sleep(SHORT);
        assert!(!held.is_finished(), "a caller that went ended the session");
        ends(&rig.room, "sent", Ended::Exited(5), b"");
        let (_later_broker, later) = ask_job(&rig.door, "sent", LONG);
        assert_eq!(outcome(&answered(&later).1).0, Ended::Exited(5));
        let (_none_broker, none) = ask_job(&rig.door, "unsent", LONG);
        assert_eq!(wait(&none), Err(String::from(NO_JOB)));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// What ends a session from outside it: its owner going, the Room's first
/// process ending, and the supervisor closing, before or after readiness.
#[test]
fn a_session_ends_with_its_owner_its_room_or_its_supervisor() {
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            far.alive = None;
        }),
        LAUNCHER_ENDED
    );
    assert_eq!(
        ended_by(false, |far| {
            let room = far.room.take().unwrap();
            gone(&room);
        }),
        CLOSED_EARLY
    );
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            let room = far.room.take().unwrap();
            gone(&room);
        }),
        CLOSED
    );
    assert_eq!(
        ended_by(false, |far| send(far.room(), b"\0\0\0\x05readx")),
        BAD_READY
    );
    assert_eq!(
        ended_by(false, |far| send(far.room(), b"\0\0\0\x06ready!")),
        BAD_READY
    );
    let mut long = u32::try_from(READINESS_BYTES + 1)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    long.extend_from_slice(b"ready");
    long.resize(READINESS_BYTES + 5, b'a');
    assert!(
        ended_by(false, |far| send(far.room(), &long)).contains("oversized"),
        "readiness is at most its bytes"
    );
}

/// The supervisor may answer only what it was asked, and say of a job
/// only that it ended, once, after saying it started. Anything else ends
/// the session.
#[test]
fn a_supervisor_out_of_step_ends_the_session() {
    let ended = |name: &str| Say::Ended {
        job: job(name),
        how: Ended::Exited(0),
        stdout: Captured::default(),
        stderr: Captured::default(),
    };
    let nonce = || "0".repeat(64);
    // Something that can't be read, and something too long to be one.
    assert_eq!(
        ended_by(false, |far| {
            say_ready(far.room());
            write_frame(far.room(), b"{\"say\":\"done\"}").unwrap();
        }),
        BAD_SAY
    );
    assert!(
        ended_by(false, |far| {
            say_ready(far.room());
            send(far.room(), &u32::MAX.to_be_bytes());
        })
        .contains("oversized")
    );
    // An answer when nothing was asked, and one to something else.
    assert_eq!(
        ended_by(false, |far| {
            say_ready(far.room());
            says(far.room(), &Say::Started { nonce: nonce() });
        }),
        OUT_OF_TURN
    );
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            let _asked = hears(far.room());
            says(far.room(), &Say::Started { nonce: nonce() });
        }),
        OUT_OF_TURN
    );
    // The wrong answer to what was asked.
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            let nonce = asked.nonce().to_owned();
            says(far.room(), &Say::Stopping { nonce });
        }),
        OUT_OF_TURN
    );
    // An end of a job it was never given, of one it hasn't said started,
    // and of one that ended already.
    assert_eq!(
        ended_by(false, |far| {
            say_ready(far.room());
            says(far.room(), &ended("never"));
        }),
        OUT_OF_TURN
    );
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            let _asked = hears(far.room());
            says(far.room(), &ended("first"));
        }),
        OUT_OF_TURN
    );
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            says(far.room(), &ended("first"));
            says(far.room(), &ended("first"));
        }),
        OUT_OF_TURN
    );
    // And of one whose end was said, while what it wrote is being fetched.
    assert_eq!(
        ended_by(true, |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            let loud = Say::Ended {
                job: job("first"),
                how: Ended::Exited(0),
                stdout: short(b"four"),
                stderr: Captured::default(),
            };
            says(far.room(), &loud);
            says(far.room(), &loud);
        }),
        OUT_OF_TURN
    );
}

/// What the supervisor says of a job's end is checked before it is an
/// answer: an end no process can have, counts that can't be true
/// together, a piece that isn't the length it said, or no piece at all,
/// end the session.
#[test]
fn a_jobs_end_is_checked_before_it_is_an_answer() {
    let with = |how: Ended, stdout: Captured| {
        ended_by(true, move |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            says(
                far.room(),
                &Say::Ended {
                    job: job("first"),
                    how,
                    stdout,
                    stderr: Captured::default(),
                },
            );
        })
    };
    assert_eq!(with(Ended::Signaled(0), Captured::default()), BAD_END);
    let tail_alone = Captured {
        tail: 1,
        spilled: 1,
        ..Captured::default()
    };
    assert_eq!(with(Ended::Exited(0), tail_alone), BAD_END);
    let stderr_wrong = ended_by(true, |far| {
        say_ready(far.room());
        starts(far.room(), "first");
        says(
            far.room(),
            &Say::Ended {
                job: job("first"),
                how: Ended::Exited(0),
                stdout: Captured::default(),
                stderr: tail_alone,
            },
        );
    });
    assert_eq!(stderr_wrong, BAD_END);

    let piece = |answer: fn(String) -> Say| {
        ended_by(true, move |far| {
            say_ready(far.room());
            starts(far.room(), "first");
            says(
                far.room(),
                &Say::Ended {
                    job: job("first"),
                    how: Ended::Exited(0),
                    stdout: short(b"four"),
                    stderr: Captured::default(),
                },
            );
            let asked = hears(far.room());
            says(far.room(), &answer(asked.nonce().to_owned()));
        })
    };
    let longer = |nonce| Say::Piece {
        nonce,
        bytes: b"fives".to_vec(),
    };
    let shorter = |nonce| Say::Piece {
        nonce,
        bytes: b"thr".to_vec(),
    };
    assert_eq!(piece(longer), BAD_PIECE);
    assert_eq!(piece(shorter), BAD_PIECE);
    assert_eq!(piece(|nonce| Say::NoJob { nonce }), OUT_OF_TURN);
}

/// Both pieces of both streams are fetched, each where it belongs.
#[test]
fn every_kept_piece_of_a_jobs_output_is_fetched() {
    let full = u32::try_from(hatchling_core::room::PIECE_BYTES).unwrap();
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        let (_broker, answer) = ask_run(&rig.door, "loud");
        starts(&rig.room, "loud");
        let long = Captured {
            head: full,
            tail: 3,
            dropped: 0,
            spilled: u64::from(full) + 3,
            spill_cut: false,
        };
        says(
            &rig.room,
            &Say::Ended {
                job: job("loud"),
                how: Ended::Exited(0),
                stdout: long,
                stderr: short(b"err"),
            },
        );
        let mut also = None;
        for (stream, end, fill) in [
            (
                Stream::Stdout,
                End::Head,
                vec![b'h'; hatchling_core::room::PIECE_BYTES],
            ),
            (Stream::Stdout, End::Tail, b"end".to_vec()),
            (Stream::Stderr, End::Head, b"err".to_vec()),
        ] {
            assert!(unanswered(&answer), "answered before its output was whole");
            let Ask::Piece {
                nonce,
                stream: asked,
                end: which,
                ..
            } = hears(&rig.room)
            else {
                unreachable!()
            };
            assert_eq!((asked, which), (stream, end));
            // Its end has been heard: a wait that runs out from here on
            // is told how it came out, once its output is whole.
            let (_, late) = also.get_or_insert_with(|| ask_job(&rig.door, "loud", Duration::ZERO));
            assert!(unanswered(late), "told it runs when it had ended");
            says(&rig.room, &Say::Piece { nonce, bytes: fill });
        }
        let (_, _, stdout) = outcome(&answered(&answer).1);
        assert_eq!(stdout, long);
        let (_, late) = also.unwrap();
        assert_eq!(outcome(&answered(&late).1).2, long);
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
    let kept = opened(&rig.ledger).get(&job("loud")).cloned().unwrap();
    assert_eq!(
        kept.piece(Stream::Stdout, End::Head).unwrap().len(),
        hatchling_core::room::PIECE_BYTES
    );
    assert_eq!(kept.piece(Stream::Stdout, End::Tail), Ok(b"end".to_vec()));
    assert_eq!(kept.piece(Stream::Stderr, End::Head), Ok(b"err".to_vec()));
    assert_eq!(kept.piece(Stream::Stderr, End::Tail), Ok(Vec::new()));
}

/// A live session answers a check that the Room works, once its
/// supervisor is ready, and not before.
#[test]
fn a_live_session_says_the_room_works_once_it_is_ready() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let early = ask_probe(&rig.door);
        assert!(unanswered(&early), "an unready Room was said to work");
        say_ready(&rig.room);
        assert_eq!(wait(&early), Ok(()));
        assert_eq!(wait(&ask_probe(&rig.door)), Ok(()));
        assert!(!held.is_finished(), "a check ended the session");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// The disk under a session: what leaves it open is done by the session,
/// in its own hold on the disk, even while a job runs: a file put in its
/// inbox among them. A close or a wipe
/// ends the session, and is done only once the Room is down; the job that
/// was running is lost with it.
#[test]
fn closing_or_wiping_the_disk_ends_the_session_first() {
    for closing in [RoomDiskOp::Close, RoomDiskOp::Wipe] {
        let (rig, mut kept) = new_rig(limits());
        let (_broker, answer) = ask_run(&rig.door, "running");
        let closed = std::thread::scope(|scope| {
            let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
            let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
            say_ready(&rig.room);
            starts(&rig.room, "running");
            for op in [RoomDiskOp::Status, RoomDiskOp::Open, RoomDiskOp::Create] {
                assert_eq!(wait(&ask_disk(&rig.door, op)), Ok(None));
            }
            let put = ask_inbox(&rig.door, put_op("notes.txt", b"from the owner"));
            assert_eq!(
                wait(&put),
                Ok(InboxAnswer::Placed(String::from("0001-notes.txt")))
            );
            taken_before_it_is_done(&rig.door, &rig.puts, InboxOp::List);
            let removed = ask_inbox(
                &rig.door,
                InboxOp::Remove {
                    name: String::from("0001-notes.txt"),
                },
            );
            assert_eq!(wait(&removed), Ok(InboxAnswer::Removed));
            assert!(
                !held.is_finished(),
                "a status or an inbox op ended the session"
            );
            let closed = ask_disk(&rig.door, closing);
            held.join().unwrap();
            closed
        });
        assert_eq!(
            *rig.ops.lock().unwrap(),
            [RoomDiskOp::Status, RoomDiskOp::Open, RoomDiskOp::Create],
            "the session did more to the disk it holds than it may"
        );
        assert_eq!(
            *rig.puts.lock().unwrap(),
            [
                put_op("notes.txt", b"from the owner"),
                InboxOp::List,
                InboxOp::Remove {
                    name: String::from("0001-notes.txt")
                },
            ]
        );
        assert!(
            answer.try_recv().is_err(),
            "answered before the Room was down"
        );
        assert!(closed.try_recv().is_err(), "closed under a live Room");
        let mut direct = Vec::new();
        kept.finish(Ok(()), |op| {
            direct.push(op);
            Err(String::from("done directly"))
        });
        assert_eq!(direct, [closing]);
        assert_eq!(wait(&closed), Err(String::from("done directly")));
        let lost = RoomJobState::Lost {
            why: String::from(DISK_CLOSING),
        };
        assert_eq!(answered(&answer), (true, lost));
    }
}

/// A session that ends before the supervisor was given a job says why to
/// whoever asked for it, and its name is free: nothing of it is lost,
/// because nothing of it ran.
#[test]
fn a_job_never_given_to_the_supervisor_is_not_lost() {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_run(&rig.door, "ungiven");
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        std::thread::sleep(SHORT);
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("gone")));
    assert!(opened(&rig.ledger).get(&job("ungiven")).is_none());
}

/// A spawner that was killed under a script left its copy on the disk. It's
/// taken out before another Room starts; one that can't be stops no Room.
#[test]
fn a_copy_left_by_a_crash_is_gone_before_the_next_room() {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, _answer) = ask_run(&rig.door, "c-1");
    assert_eq!(kept.begin(), Ok(()));
    assert_eq!(*rig.puts.lock().unwrap(), [InboxOp::ApprovedRemove]);
    let refuse: Put = Box::new(|_| Err(String::from("stuck")));
    let mut kept = Kept {
        inbox: refuse,
        ..kept
    };
    assert_eq!(kept.begin(), Ok(()), "a copy left behind stops the Room");
}

/// Before anything is launched: a job whose caller has already gone
/// launches nothing, and hears why the launch didn't happen; so does a
/// session whose disk is being closed.
#[test]
fn nothing_is_launched_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert_eq!(kept.begin(), Ok(()), "nothing asked is nothing against it");
    let (_broker, answer) = ask_run(&rig.door, "wanted");
    assert_eq!(kept.begin(), Ok(()));
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_run(&rig.door, "unwanted");
    let (_staying, stayed) = ask_run(&rig.door, "wanted");
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    assert!(kept.flights.contains_key(&job("wanted")));
    assert!(!kept.flights.contains_key(&job("unwanted")));
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&stayed), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_run(&rig.door, "unwanted");
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    kept.finish(Err(String::from(REQUESTER_GONE)), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));

    let (rig, mut kept) = new_rig(limits());
    let closed = ask_disk(&rig.door, RoomDiskOp::Close);
    assert_eq!(kept.begin(), Err(String::from(DISK_CLOSING)));
    kept.finish(Err(String::from(DISK_CLOSING)), |op| {
        assert_eq!(op, RoomDiskOp::Close);
        Ok(None)
    });
    assert_eq!(wait(&closed), Ok(None));
}

/// A caller that asks just after a launch was given up, its own caller
/// having gone, isn't told that it went: it is let go without an answer, to
/// ask again.
#[test]
fn a_caller_that_comes_as_a_launch_is_given_up_is_let_go_to_ask_again() {
    let (rig, mut kept) = new_rig(limits());
    let (broker, left) = ask_run(&rig.door, "left");
    gone(&broker);
    let given_up = kept.begin();
    assert_eq!(given_up, Err(String::from(REQUESTER_GONE)));
    let (_stays_broker, stays) = ask_run(&rig.door, "stays");
    kept.finish(given_up, |_| unreachable!());
    assert_eq!(wait(&left), Err(String::from(REQUESTER_GONE)));
    assert_eq!(stays.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

/// A launch that fails before the session took anything in still answers
/// the job it was started for, and any other waiting for the same Room,
/// with why there is none. A check that was waiting is let go unanswered,
/// to be made again without a session.
#[test]
fn a_launch_that_fails_at_once_answers_every_waiting_job() {
    let (rig, kept) = new_rig(limits());
    let (_first_broker, first) = ask_run(&rig.door, "first");
    let (_second_broker, second) = ask_run(&rig.door, "second");
    let (_page_broker, read) = ask_page(&rig.door, "/workspace/a", 1, 1);
    let check = ask_probe(&rig.door);
    kept.finish(Err(String::from("no disk here")), |_| unreachable!());
    assert_eq!(wait(&first), Err(String::from("no disk here")));
    assert_eq!(wait(&second), Err(String::from("no disk here")));
    assert_eq!(wait(&read), Err(String::from("no disk here")));
    assert!(
        check.recv_timeout(LONG).is_err(),
        "a check was answered by a Room that never launched"
    );
    assert!(opened(&rig.ledger).over.is_empty(), "a job was kept");
}

/// A Room that comes down at the first try is left at once, and nothing
/// it owes is refused.
#[test]
fn a_session_that_comes_down_is_left_at_once() {
    let (_rig, mut kept) = new_rig(limits());
    let (reply, answer) = mpsc::channel();
    kept.owed
        .push(Owed::Job(reply, Err(String::from("why it ended"))));
    let (reply, read) = mpsc::channel();
    kept.owed
        .push(Owed::Page(reply, String::from("why it ended")));
    let mut tries = 0;
    kept.settle(&mut || {
        tries += 1;
        Ok(())
    });
    assert_eq!(tries, 1);
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("why it ended")));
    assert_eq!(wait(&read), Err(String::from("why it ended")));
}

/// What a held session says to whoever asks of it, for a cleanup that
/// failed with "stuck".
const HELD: &str = "the last Room session isn't cleared yet: stuck";

/// A cleanup that fails for as long as it is stuck, and counts its tries.
/// It can't fail more than `most` times, and comes unstuck when a test
/// ends early, so a session that never gives up still ends.
struct Cleanup {
    stuck: AtomicBool,
    tries: AtomicUsize,
    most: usize,
}

impl Cleanup {
    const fn stuck(most: usize) -> Self {
        Self {
            stuck: AtomicBool::new(true),
            tries: AtomicUsize::new(0),
            most,
        }
    }

    fn down(&self) -> Result<(), String> {
        let tries = self.tries.fetch_add(1, Atomic::SeqCst) + 1;
        if self.stuck.load(Atomic::SeqCst) && tries <= self.most {
            Err(String::from("stuck"))
        } else {
            Ok(())
        }
    }

    fn tries(&self) -> usize {
        self.tries.load(Atomic::SeqCst)
    }

    fn clear(&self) {
        self.stuck.store(false, Atomic::SeqCst);
    }
}

struct ClearedAtEnd<'a>(&'a Cleanup);

impl Drop for ClearedAtEnd<'_> {
    fn drop(&mut self) {
        self.0.clear();
    }
}

/// A session whose Room can't be taken down stays in charge: it tries
/// again on its own, refuses jobs, stops and checks with the reason,
/// still answers for the disk it holds, and is left once the Room is
/// down.
#[test]
fn a_session_that_cannot_be_cleared_stays_held_and_says_so() {
    let (rig, mut kept) = new_rig(Limits {
        retry: Duration::from_millis(100),
        ..limits()
    });
    let (reply, owed) = mpsc::channel();
    kept.owed
        .push(Owed::Job(reply, Err(String::from("why it ended"))));
    let (reply, unread) = mpsc::channel();
    kept.owed
        .push(Owed::Page(reply, String::from("why it ended")));
    let cleanup = Cleanup::stuck(1000);
    std::thread::scope(|scope| {
        let settled = scope.spawn(|| kept.settle(&mut || cleanup.down()));
        let _cleared = ClearedAtEnd(&cleanup);
        assert_eq!(
            wait(&owed),
            Err(String::from(HELD)),
            "a failed cleanup is what the caller hears"
        );
        assert_eq!(wait(&unread), Err(String::from(HELD)));
        let (_page_broker, read) = ask_page(&rig.door, "/workspace/a", 1, 1);
        assert_eq!(wait(&read), Err(String::from(HELD)));
        let (_broker, answer) = ask_run(&rig.door, "refused");
        assert_eq!(wait(&answer), Err(String::from(HELD)));
        let (_job_broker, asked) = ask_job(&rig.door, "refused", LONG);
        assert_eq!(wait(&asked), Err(String::from(HELD)));
        let (_stop_broker, stopped) = ask_stop(&rig.door, "refused");
        assert_eq!(wait(&stopped), Err(String::from(HELD)));
        assert_eq!(wait(&ask_probe(&rig.door)), Err(String::from(HELD)));
        assert_eq!(wait(&ask_disk(&rig.door, RoomDiskOp::Status)), Ok(None));
        let put = ask_inbox(&rig.door, put_op("held", b"x"));
        assert_eq!(
            wait(&put),
            Ok(InboxAnswer::Placed(String::from("0001-held")))
        );
        taken_before_it_is_done(&rig.door, &rig.puts, InboxOp::List);
        let before = cleanup.tries();
        std::thread::sleep(Duration::from_millis(450));
        assert!(
            cleanup.tries() >= before + 2,
            "a held session stopped trying to clear itself"
        );
        assert!(!settled.is_finished(), "a held session was let go");
        cleanup.clear();
        settled.join().unwrap();
    });
    assert_eq!(*rig.ops.lock().unwrap(), [RoomDiskOp::Status]);
    let done = [put_op("held", b"x"), InboxOp::List];
    assert_eq!(*rig.puts.lock().unwrap(), done);
}

/// A close or a wipe asked of a held session is a reason to try again at
/// once: refused with the reason while the Room still can't be cleared,
/// and done once it can.
#[test]
fn a_close_makes_a_held_session_try_again_at_once() {
    let (rig, mut kept) = new_rig(limits());
    let cleanup = Cleanup::stuck(50);
    let closed = std::thread::scope(|scope| {
        let settled = scope.spawn(|| kept.settle(&mut || cleanup.down()));
        let _cleared = ClearedAtEnd(&cleanup);
        let refused = ask_disk(&rig.door, RoomDiskOp::Close);
        assert_eq!(wait(&refused), Err(String::from(HELD)));
        assert_eq!(cleanup.tries(), 2, "the close didn't make it try again");
        cleanup.clear();
        let closed = ask_disk(&rig.door, RoomDiskOp::Wipe);
        settled.join().unwrap();
        closed
    });
    assert_eq!(cleanup.tries(), 3);
    assert!(
        closed.try_recv().is_err(),
        "wiped before the claim was let go"
    );
    kept.finish(Ok(()), |op| {
        assert_eq!(op, RoomDiskOp::Wipe);
        Ok(None)
    });
    assert_eq!(wait(&closed), Ok(None));
}

/// When the broker has gone nothing waits on a cleanup that fails: the
/// session tries once more and is left, so the spawner can leave too.
#[test]
fn a_held_session_is_left_when_the_broker_has_gone() {
    for owner_dropped in [false, true] {
        let (rig, mut kept) = new_rig(limits());
        let cleanup = Cleanup::stuck(3);
        let started = Instant::now();
        std::thread::scope(|scope| {
            let settled = scope.spawn(|| kept.settle(&mut || cleanup.down()));
            while cleanup.tries() == 0 {
                assert!(started.elapsed() < LONG, "the session never tried");
                std::thread::yield_now();
            }
            if owner_dropped {
                drop(rig.door);
            } else {
                assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
            }
            settled.join().unwrap();
        });
        assert_eq!(cleanup.tries(), 2);
        assert!(started.elapsed() < LONG / 2, "waited out the retry");
    }

    let (_rig, mut kept) = new_rig(limits());
    kept.left = true;
    let cleanup = Cleanup::stuck(3);
    kept.settle(&mut || cleanup.down());
    assert_eq!(
        cleanup.tries(),
        1,
        "a session the broker left waited to try again"
    );
}

/// What a stand-in session answers for the job `name`: that it runs, and
/// has for as many milliseconds as the stand-in's number.
pub(crate) fn stood_in(generation: usize, name: &str) -> RoomJobAnswer {
    let ran_ms = u64::try_from(generation).unwrap();
    told(&job(name), RoomJobState::Running { ran_ms }, true)
}

/// The page a stand-in session hands back: what it was asked for, and
/// the stand-in's number.
pub(crate) fn stood_page(generation: usize, path: &str, from: u64, lines: u32) -> Page {
    Page {
        bytes: format!("session {generation}: {lines} lines of {path} from {from}").into_bytes(),
        ..Page::default()
    }
}

/// What a stand-in session says a search found: what it was asked for,
/// and the stand-in's number.
pub(crate) fn stood_found(generation: usize, search: &Search) -> Found {
    Found {
        bytes: format!("session {generation}: {search:?}\n").into_bytes(),
        more: false,
    }
}

/// What a stand-in session says a change came to: a file as long as
/// what was asked, or an edit at as many places as the stand-in's number.
pub(crate) fn stood_changed(generation: usize, change: &Change) -> Changed {
    match change {
        Change::Write { bytes, replace, .. } => Changed::Wrote(Wrote {
            size: u64::try_from(bytes.len()).unwrap(),
            replaced: *replace,
        }),
        Change::Edit { old, .. } => Changed::Edited(Edited {
            replaced: u32::try_from(generation).unwrap(),
            line: 1,
            size: u64::try_from(old.len()).unwrap(),
        }),
    }
}

/// The file a stand-in session hands over at `path`: 10000 bytes for
/// each byte of its path, each the stand-in's number.
pub(crate) fn stood_file(generation: usize, path: &str) -> Vec<u8> {
    vec![u8::try_from(generation).unwrap(); path.len() * 10_000]
}

/// The piece of [`stood_file`] a stand-in session hands back from `at`.
/// Its inode is 1, but for `/workspace/changing`, whose inode is where
/// the piece starts.
pub(crate) fn stood_took(generation: usize, path: &str, at: u64) -> Took {
    let file = stood_file(generation, path);
    let from = usize::try_from(at).unwrap().min(file.len());
    let to = from.saturating_add(TAKE_BYTES).min(file.len());
    Took {
        bytes: file.get(from..to).unwrap().to_vec(),
        size: u64::try_from(file.len()).unwrap(),
        ino: if path == "/workspace/changing" { at } else { 1 },
        changed: 0,
    }
}

/// The names of the folder a stand-in session lists at `path`: ten for
/// each byte of its path, numbered from 0000.
pub(crate) fn stood_names(path: &str) -> Vec<Vec<u8>> {
    (0..path.len() * 10)
        .map(|at| format!("{at:04}").into_bytes())
        .collect()
}

/// The page of the folder at `path` a stand-in session hands back after
/// `after`: files, each with the stand-in's number as its inode. The
/// folder's inode is 1, but for `/workspace/changing`, whose inode is the
/// length of the name the page is after.
pub(crate) fn stood_listed(generation: usize, path: &str, after: &[u8]) -> Listed {
    let names = stood_names(path);
    Listed {
        ino: if path == "/workspace/changing" {
            u64::try_from(after.len()).unwrap()
        } else {
            1
        },
        changed: 0,
        total: u32::try_from(names.len()).unwrap(),
        entries: names
            .into_iter()
            .filter(|name| name.as_slice() > after)
            .take(LIST_PAGE)
            .map(|name| Entry {
                name,
                kind: Kind::File,
                ino: u64::try_from(generation).unwrap(),
                size: 1,
            })
            .collect(),
    }
}

/// A stand-in for the thread that holds a session: it answers with its
/// own number, and ends when told to or on the jobs that say so.
fn stand_in(generation: usize, seat: &Seat) {
    while let Ok(message) = seat.inbox.recv() {
        match message {
            Message::Run { run, reply, .. } => match run.job.as_str() {
                "vanish" => return,
                "once" => {
                    let _ = reply.send(Ok(stood_in(generation, "once")));
                    return;
                }
                name => {
                    let _ = reply.send(Ok(stood_in(generation, name)));
                }
            },
            Message::Script {
                run,
                script,
                until,
                reply,
                ..
            } => {
                let left = until.saturating_duration_since(Instant::now());
                let said = format!(
                    "session {generation} given {} of {} bytes, waited for {} minutes, for {}",
                    run.0.job,
                    script.len(),
                    left.as_secs().div_ceil(60),
                    run.0.argv.join(" ")
                );
                let _ = reply.send(Err(said));
            }
            Message::Job {
                job, wait, reply, ..
            } => {
                let said = format!("session {generation} asked of {job} for {wait:?}");
                let _ = reply.send(Err(said));
            }
            Message::Stop { job, reply, .. } => {
                let _ = reply.send(Err(format!("session {generation} stopped {job}")));
            }
            Message::Page {
                path,
                from,
                lines,
                reply,
                ..
            } => {
                if path == "/vanish" {
                    return;
                }
                let _ = reply.send(Ok(stood_page(generation, &path, from, lines)));
            }
            Message::Search { search, reply, .. } => {
                if search.path == "/vanish" {
                    return;
                }
                let _ = reply.send(Ok(stood_found(generation, &search)));
            }
            Message::Change { change, reply, .. } => {
                if matches!(&change, Change::Write { path, .. } if path == "/vanish") {
                    return;
                }
                let _ = reply.send(Ok(stood_changed(generation, &change)));
            }
            Message::Take {
                path, at, reply, ..
            } => {
                if path == "/workspace/vanish" {
                    return;
                }
                let _ = reply.send(Ok(stood_took(generation, &path, at)));
            }
            Message::List {
                path, after, reply, ..
            } => {
                if path == "/workspace/vanish" {
                    return;
                }
                let _ = reply.send(Ok(stood_listed(generation, &path, &after)));
            }
            Message::Probe { reply } => {
                let _ = reply.send(Ok(()));
            }
            Message::Disk { op, reply } => {
                let _ = reply.send(Err(format!("session {generation} {op:?}")));
            }
            Message::Inbox { op, taken, reply } => {
                let said = op_said(&op);
                if said.contains("vanish") {
                    return;
                }
                taken.store(true, Atomic::SeqCst);
                if said.contains("in-hand") {
                    return;
                }
                let _ = reply.send(Err(format!("session {generation} {said}")));
            }
            Message::End { .. } => return,
        }
    }
}

/// Sessions held by stand-ins: how many were started, and how many ended.
/// A stand-in takes a moment to end after it stops listening, so a caller
/// that doesn't wait for it is caught not waiting.
pub(crate) fn stand_ins() -> (Sessions, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let started = Arc::new(AtomicUsize::new(0));
    let ended = Arc::new(AtomicUsize::new(0));
    let (count, done) = (Arc::clone(&started), Arc::clone(&ended));
    let sessions = Sessions::new(Arc::default(), move |seat| {
        let generation = count.fetch_add(1, Atomic::SeqCst) + 1;
        let done = Arc::clone(&done);
        std::thread::Builder::new().spawn(move || {
            stand_in(generation, &seat);
            // As the real thread does: its end of the channel goes first,
            // and only then is it on its way out.
            drop(seat);
            std::thread::sleep(Duration::from_millis(200));
            done.fetch_add(1, Atomic::SeqCst);
        })
    });
    (sessions, started, ended)
}

fn run(sessions: &Sessions, name: &str) -> JobReply {
    let (_broker, requester) = UnixStream::pair().unwrap();
    sessions.run(&a_run(name, &["true"]), &requester)
}

#[test]
fn the_first_job_starts_a_session_and_the_next_uses_it() {
    let (sessions, started, ended) = stand_ins();
    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    assert_eq!(run(&sessions, "b"), Ok(stood_in(1, "b")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);
}

#[test]
fn a_session_that_ended_is_replaced_by_the_next_job() {
    let (sessions, started, _ended) = stand_ins();
    assert_eq!(run(&sessions, "once"), Ok(stood_in(1, "once")));
    assert_eq!(run(&sessions, "a"), Ok(stood_in(2, "a")));
    assert_eq!(run(&sessions, "b"), Ok(stood_in(2, "b")));
    assert_eq!(started.load(Atomic::SeqCst), 2);
}

#[test]
fn a_session_that_keeps_ending_unanswered_is_given_up_on() {
    let (sessions, started, _ended) = stand_ins();
    assert_eq!(run(&sessions, "vanish"), Err(String::from(UNSETTLED)));
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
    let (sessions, started, _ended) = stand_ins();
    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    assert_eq!(
        sessions.probe(|| unreachable!("a live session answers")),
        Ok(())
    );
    assert_eq!(started.load(Atomic::SeqCst), 1);
}

/// A job that may not be asked of the Room starts no session, and a name
/// in the ledger is answered from it: no session is started or asked.
#[test]
fn a_run_is_checked_and_a_known_name_answered_before_any_session() {
    let (sessions, started, _ended) = stand_ins();
    let (_broker, requester) = UnixStream::pair().unwrap();
    let said = sessions
        .run(&a_run("j", &["./script"]), &requester)
        .unwrap_err();
    assert!(said.contains("interpreter"), "{said}");
    opened(&sessions.ledger).put(job("over"), Over::lost("then"));
    let lost = RoomJobState::Lost {
        why: String::from("then"),
    };
    let known = Ok(told(&job("over"), lost, false));
    assert_eq!(run(&sessions, "over"), known);
    assert_eq!(
        sessions.job(&job("over"), Duration::ZERO, &requester),
        known
    );
    assert_eq!(sessions.stop(&job("over"), &requester), known);
    assert_eq!(
        sessions.output(&job("over"), Stream::Stdout, End::Head),
        Err(String::from(LOST))
    );
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
}

/// Asking of a job, stopping one and reading one's output start no
/// session: with none, a name that isn't known is said not to be. With
/// one, it is asked.
#[test]
fn asking_of_a_job_starts_no_session() {
    let (sessions, started, _ended) = stand_ins();
    let (_broker, requester) = UnixStream::pair().unwrap();
    let none = Err(String::from(NO_JOB));
    assert_eq!(sessions.job(&job("j"), LONG, &requester), none);
    assert_eq!(sessions.stop(&job("j"), &requester), none);
    assert_eq!(
        sessions.output(&job("j"), Stream::Stdout, End::Head),
        Err(String::from(NO_JOB))
    );
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");

    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    assert_eq!(
        sessions.job(&job("j"), LONG, &requester),
        Err(String::from("session 1 asked of j for 10s"))
    );
    assert_eq!(
        sessions.stop(&job("j"), &requester),
        Err(String::from("session 1 stopped j"))
    );
    assert_eq!(
        sessions.output(&job("j"), Stream::Stdout, End::Head),
        Err(String::from("session 1 asked of j for 0ns"))
    );
    assert_eq!(started.load(Atomic::SeqCst), 1);
}

/// The output of a job is read from the ledger once it is over; of one
/// that a session still has running, it is said not to be over.
#[test]
fn output_is_read_once_a_job_is_over() {
    let ledger: Arc<Mutex<Ledger>> = Arc::default();
    let sessions = Sessions::new(Arc::clone(&ledger), |seat: Seat| {
        std::thread::Builder::new().spawn(move || {
            while let Ok(message) = seat.inbox.recv() {
                let (name, reply) = match message {
                    Message::Run { run, reply, .. } => (run.job, reply),
                    Message::Job { job, reply, .. } | Message::Stop { job, reply, .. } => {
                        (job, reply)
                    }
                    Message::Script { .. }
                    | Message::Page { .. }
                    | Message::Search { .. }
                    | Message::Change { .. }
                    | Message::Take { .. }
                    | Message::List { .. }
                    | Message::Probe { .. }
                    | Message::Disk { .. }
                    | Message::Inbox { .. }
                    | Message::End { .. } => continue,
                };
                let state = RoomJobState::Running { ran_ms: 1 };
                let _ = reply.send(Ok(told(&name, state, false)));
            }
        })
    });
    assert!(matches!(
        run(&sessions, "running"),
        Ok(RoomJobAnswer { .. })
    ));
    assert_eq!(
        sessions.output(&job("running"), Stream::Stdout, End::Head),
        Err(String::from(NOT_OVER))
    );
    let over = Over {
        state: RoomJobState::Ended {
            how: Ended::Exited(0),
            stopped: None,
            ran_ms: 3,
            stdout: short(b"kept"),
            stderr: Captured::default(),
        },
        pieces: [[b"kept".to_vec(), Vec::new()], Default::default()],
    };
    opened(&ledger).put(job("over"), over);
    assert_eq!(
        sessions.output(&job("over"), Stream::Stdout, End::Head),
        Ok(b"kept".to_vec())
    );
    assert_eq!(
        sessions.output(&job("over"), Stream::Stderr, End::Tail),
        Ok(Vec::new())
    );
}

/// With no session, a check or a disk operation is done directly; with
/// one, the session answers. One that has ended is seen out before
/// anything is done directly.
#[test]
fn the_disk_and_the_check_go_through_a_live_session_only() {
    let (sessions, started, ended) = stand_ins();
    assert_eq!(
        sessions.probe(|| Err(String::from("checked directly"))),
        Err(String::from("checked directly"))
    );
    assert_eq!(
        sessions.disk(RoomDiskOp::Status, |op| Err(format!("direct {op:?}"))),
        Err(String::from("direct Status"))
    );
    assert_eq!(
        sessions.inbox(&put_op("notes", b"abc"), |op| Err(format!(
            "direct {}",
            op_said(op)
        ))),
        Err(String::from("direct put notes 3"))
    );
    assert_eq!(started.load(Atomic::SeqCst), 0, "a check started a session");

    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    assert_eq!(
        sessions.probe(|| unreachable!("a live session answers")),
        Ok(())
    );
    assert_eq!(
        sessions.disk(RoomDiskOp::Open, |_| unreachable!("a live session answers")),
        Err(String::from("session 1 Open"))
    );
    assert_eq!(
        sessions.inbox(&put_op("notes", b"abc"), |_| unreachable!(
            "a live session puts it"
        )),
        Err(String::from("session 1 put notes 3"))
    );
    assert_eq!(
        sessions.inbox(&InboxOp::List, |_| unreachable!("a live session lists it")),
        Err(String::from("session 1 list"))
    );

    assert_eq!(run(&sessions, "once"), Ok(stood_in(1, "once")));
    let done = sessions.disk(RoomDiskOp::Close, |op| {
        assert_eq!(ended.load(Atomic::SeqCst), 1, "the session wasn't seen out");
        Err(format!("direct {op:?}"))
    });
    assert_eq!(done, Err(String::from("direct Close")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
}

/// What `op` comes to by a live session, and how often it was done directly,
/// where that says `then`.
fn done_by_a_live_one(op: &InboxOp, then: InboxReply) -> (InboxReply, usize) {
    let (sessions, _started, _ended) = stand_ins();
    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    let direct = AtomicUsize::new(0);
    let said = sessions.inbox(op, |_| {
        direct.fetch_add(1, Atomic::SeqCst);
        then
    });
    (said, direct.into_inner())
}

/// A session that was ending dropped the file unread: it's put as if there
/// had been none, once, and a refusal is a refusal, word for word.
#[test]
fn a_put_dropped_unread_is_asked_again_and_that_answer_is_passed_on() {
    let put = put_op("vanish", b"abc");
    let full = || Err(String::from("the inbox is full"));
    assert_eq!(done_by_a_live_one(&put, full()), (full(), 1));
    let placed = || Ok(InboxAnswer::Placed(String::from("0001-vanish")));
    assert_eq!(done_by_a_live_one(&put, placed()), (placed(), 1));
}

/// One it had in hand as it ended may be in the inbox: nobody knows, and it's
/// never put a second time. Taking a file out has nothing to be unsure of, and
/// is asked for again.
#[test]
fn a_put_dropped_in_hand_is_unheard_of_and_never_put_again() {
    let placed = Ok(InboxAnswer::Placed(String::from("0001-in-hand")));
    let (answer, direct) = done_by_a_live_one(&put_op("in-hand", b"abc"), placed);
    let why = answer.unwrap_err();
    assert!(why.starts_with(crate::spawner::INBOX_UNHEARD), "{why}");
    assert_eq!(direct, 0, "it was put again");
    let out = InboxOp::Remove {
        name: String::from("0001-in-hand"),
    };
    let gone = || Err(String::from("no file of that name is in the Room's inbox"));
    assert_eq!(done_by_a_live_one(&out, gone()), (gone(), 1));
}

/// When the broker goes the session is ended and seen out, and nothing
/// starts or is done after.
#[test]
fn a_shut_spawner_ends_its_session_and_starts_no_other() {
    let (sessions, started, ended) = stand_ins();
    assert_eq!(run(&sessions, "a"), Ok(stood_in(1, "a")));
    sessions.shut("the broker has gone");
    assert_eq!(ended.load(Atomic::SeqCst), 1, "the session wasn't seen out");
    assert_eq!(run(&sessions, "b"), Err(String::from(LEAVING)));
    assert_eq!(
        sessions.probe(|| unreachable!("nothing is done after")),
        Err(String::from(LEAVING))
    );
    assert_eq!(
        sessions.disk(RoomDiskOp::Status, |_| unreachable!(
            "nothing is done after"
        )),
        Err(String::from(LEAVING))
    );
    assert_eq!(
        sessions.inbox(&put_op("notes", b""), |_| unreachable!(
            "nothing is put after"
        )),
        Err(String::from(LEAVING))
    );
    assert_eq!(started.load(Atomic::SeqCst), 1);

    let (idle, started, _ended) = stand_ins();
    idle.shut("the broker has gone");
    assert_eq!(run(&idle, "a"), Err(String::from(LEAVING)));
    assert_eq!(started.load(Atomic::SeqCst), 0);
}

#[test]
fn a_session_that_cannot_start_is_refused_with_why() {
    let sessions = Sessions::new(Arc::default(), |_| Err(io::Error::other("no threads left")));
    let said = run(&sessions, "a").unwrap_err();
    assert_eq!(said, "cannot start the Room session: no threads left");
    let said = run(&sessions, "a").unwrap_err();
    assert_eq!(said, "cannot start the Room session: no threads left");
}

/// The job a session is started for is waiting for its thread when it
/// starts, as it was asked for, with the connection it was asked on.
#[test]
fn a_started_session_finds_its_first_job_waiting() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let saw = Arc::clone(&seen);
    let sessions = Sessions::new(Arc::default(), move |seat: Seat| {
        let saw = Arc::clone(&saw);
        std::thread::Builder::new().spawn(move || {
            if let Ok(Message::Run {
                run,
                checked,
                mut requester,
                reply,
                ..
            }) = seat.inbox.try_recv()
            {
                saw.lock().unwrap().push((*run, checked));
                requester.write_all(b"!").unwrap();
                let _ = reply.send(Ok(stood_in(7, "echo")));
            }
        })
    });
    let (mut broker, requester) = UnixStream::pair().unwrap();
    broker.set_read_timeout(Some(LONG)).unwrap();
    let asked = RoomRun {
        dir: Some(String::from("/session")),
        stdin: b"in".to_vec(),
        limit_secs: Some(30),
        wait_secs: 2,
        ..a_run("echo", &["echo", "hello"])
    };
    assert_eq!(sessions.run(&asked, &requester), Ok(stood_in(7, "echo")));
    let held = Checked {
        dir: String::from("/session"),
        limit: Duration::from_secs(30),
        wait: Duration::from_secs(2),
    };
    assert_eq!(*seen.lock().unwrap(), [(asked, held)]);
    let mut byte = [0_u8; 1];
    broker.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"!");
}

/// A page is asked of the supervisor in its turn, as it was asked for,
/// one thing at a time, and its answer goes to whoever asked. That a file
/// isn't there is no fault of the session's. Nothing of a page is kept.
#[test]
fn a_page_is_asked_of_the_supervisor_in_its_turn_and_handed_back() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        // Asked for before the supervisor is ready, it waits, as a job
        // does.
        let (_first_broker, first) = ask_page(&rig.door, "/workspace/notes.txt", 3, 40);
        let (_job_broker, ran) = ask_run(&rig.door, "between");
        let (_second_broker, second) = ask_page(&rig.door, "/etc/os-release", 1, 1);
        assert!(unasked(&rig.room, SHORT), "asked before it was ready");
        say_ready(&rig.room);
        let (nonce, asked) = page_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/notes.txt"), 3, 40));
        assert!(unasked(&rig.room, SHORT), "asked two things at once");
        assert!(unanswered(&first));
        let said = Say::Page {
            nonce,
            page: page_of(b"three\n"),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&first), Ok(page_of(b"three\n")));
        starts(&rig.room, "between");
        let (nonce, asked) = page_asked(&rig.room);
        assert_eq!(asked, (String::from("/etc/os-release"), 1, 1));
        let said = Say::NoPage {
            nonce,
            why: NoPage::NoSuchFile,
        };
        says(&rig.room, &said);
        assert_eq!(wait(&second), Err(no_page(NoPage::NoSuchFile)));
        ends(&rig.room, "between", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        // The longest page there can be is one.
        let (_third_broker, third) = ask_page(&rig.door, "/workspace/long", 1, 1);
        let (nonce, _) = page_asked(&rig.room);
        let full = Page {
            bytes: vec![b'x'; PAGE_BYTES],
            more: true,
            cut: true,
            size: 0,
        };
        let said = Say::Page {
            nonce,
            page: full.clone(),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&third), Ok(full));
        assert!(!held.is_finished(), "the session ended over a page");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert_eq!(
        opened(&rig.ledger).over.len(),
        1,
        "a page was kept as a job"
    );
}

/// How a page comes out when the session that was asked for it ends on
/// what `script` has its supervisor do with the ask's nonce: nothing is
/// heard until the Room is down, and then why it ended.
fn read_by(script: impl FnOnce(&UnixStream, String)) -> PageReply {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_page(&rig.door, "/workspace/a", 1, 1);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (nonce, _) = page_asked(&rig.room);
        script(&rig.room, nonce);
        seen_out(held, &rig.room);
    });
    assert!(
        answer.try_recv().is_err(),
        "answered before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    wait(&answer)
}

/// A page that can't be one, an answer to something else, and anything
/// but a page in answer to the ask for one end the session, and whoever
/// asked hears why.
#[test]
fn a_page_that_cannot_be_one_ends_the_session() {
    let page = |length: usize, more: bool, cut: bool| Page {
        bytes: vec![b'x'; length],
        more,
        cut,
        size: 0,
    };
    for bad in [
        page(PAGE_BYTES + 1, true, false),
        page(PAGE_BYTES - 1, true, true),
        page(PAGE_BYTES, false, true),
    ] {
        let read = read_by(|room, nonce| says(room, &Say::Page { nonce, page: bad }));
        assert_eq!(read, Err(String::from(BAD_PAGE)));
    }
    let read = read_by(|room, _| {
        let said = Say::Page {
            nonce: "0".repeat(64),
            page: Page::default(),
        };
        says(room, &said);
    });
    assert_eq!(read, Err(String::from(OUT_OF_TURN)));
    let read = read_by(|room, nonce| says(room, &Say::Started { nonce }));
    assert_eq!(read, Err(String::from(OUT_OF_TURN)));
    let read = read_by(|room, nonce| {
        let said = Say::Piece {
            nonce,
            bytes: b"text".to_vec(),
        };
        says(room, &said);
    });
    assert_eq!(read, Err(String::from(OUT_OF_TURN)));
    let read = read_by(|room, _| gone(room));
    assert_eq!(read, Err(closed_on("read a file")));
    // A page in answer to anything else is out of turn too.
    let wrong: [fn(String) -> Say; 2] = [
        |nonce| Say::Page {
            nonce,
            page: Page::default(),
        },
        |nonce| Say::NoPage {
            nonce,
            why: NoPage::Failed,
        },
    ];
    for said in wrong {
        let ended = ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            says(far.room(), &said(asked.nonce().to_owned()));
        });
        assert_eq!(ended, OUT_OF_TURN);
    }
}

/// When a session ends, a page it was asked for and one still waiting
/// are answered once the Room is down, with why it ended.
#[test]
fn a_page_not_handed_back_is_answered_once_the_room_is_down() {
    let (rig, mut kept) = new_rig(limits());
    let (_asked_broker, asked) = ask_page(&rig.door, "/workspace/a", 1, 1);
    let (_waiting_broker, waiting) = ask_page(&rig.door, "/workspace/b", 1, 1);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (_nonce, of) = page_asked(&rig.room);
        assert_eq!(of.0, "/workspace/a");
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    assert!(asked.try_recv().is_err() && waiting.try_recv().is_err());
    assert_eq!(kept.owed.len(), 2);
    assert!(kept.readers.is_empty() && kept.reading.is_none());
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&asked), Err(String::from("gone")));
    assert_eq!(wait(&waiting), Err(String::from("gone")));
}

/// Before anything is launched: a page whose caller has gone launches
/// nothing, and a page to ask for is something in hand.
#[test]
fn nothing_is_launched_for_a_reader_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert!(!kept.busy());
    let (_broker, answer) = ask_page(&rig.door, "/workspace/a", 1, 1);
    assert_eq!(kept.begin(), Ok(()));
    assert!(kept.busy(), "a page to ask for is something in hand");
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_page(&rig.door, "/workspace/unwanted", 1, 1);
    let (_staying, stayed) = ask_page(&rig.door, "/workspace/wanted", 1, 1);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    let left: Vec<&str> = kept
        .readers
        .iter()
        .map(|reader| reader.path.as_str())
        .collect();
    assert_eq!(left, ["/workspace/wanted"]);
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&stayed), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_page(&rig.door, "/workspace/unwanted", 1, 1);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));

    // A job's caller that is still there is a reason to launch when a
    // page's has gone, and a page's when a job's has.
    let (rig, mut kept) = new_rig(limits());
    let (broker, _answer) = ask_page(&rig.door, "/workspace/unwanted", 1, 1);
    let (_staying, _ran) = ask_run(&rig.door, "wanted");
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()));
    let (rig, mut kept) = new_rig(limits());
    let (broker, _ran) = ask_run(&rig.door, "unwanted");
    let (_staying, _answer) = ask_page(&rig.door, "/workspace/wanted", 1, 1);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()));
}

/// A caller that goes while its page waits its turn isn't read for: the
/// supervisor is asked only for the page of the one still there.
#[test]
fn nothing_is_read_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (broker, answer) = ask_page(&rig.door, "/workspace/unwanted", 1, 1);
        let (_staying, stayed) = ask_page(&rig.door, "/workspace/wanted", 2, 3);
        gone(&broker);
        drop(broker);
        say_ready(&rig.room);
        let (nonce, asked) = page_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/wanted"), 2, 3));
        assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
        let said = Say::Page {
            nonce,
            page: page_of(b"two\n"),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&stayed), Ok(page_of(b"two\n")));
        assert!(unasked(&rig.room, SHORT), "asked for a page nobody wants");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
}

#[test]
fn every_reason_there_is_no_page_has_its_words() {
    let words = [
        NoPage::NoSuchFile,
        NoPage::Denied,
        NoPage::NotAFile,
        NoPage::NotText,
        NoPage::TooFar,
        NoPage::PastEnd(0),
        NoPage::PastEnd(12),
        NoPage::Failed,
    ]
    .map(no_page);
    let mut distinct = words.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), words.len());
    for nothing in [no_page(NoPage::NoSuchFile), no_search(NoSearch::NoSuchPath)] {
        assert!(
            nothing.starts_with("the Room has no")
                && nothing.contains("/workspace/inbox")
                && nothing.contains("a number before its name")
                && nothing.contains("that one, and no other")
                && nothing.contains("until they remove it"),
            "{nothing}"
        );
    }
    assert!(no_page(NoPage::Denied).contains("may not read"));
    assert!(no_page(NoPage::NotAFile).contains("directory"));
    assert!(no_page(NoPage::NotText).contains("not text"));
    assert!(no_page(NoPage::TooFar).contains("32 MiB"));
    assert_eq!(no_page(NoPage::PastEnd(0)), "the file is empty");
    assert_eq!(
        no_page(NoPage::PastEnd(12)),
        "the file's last line is line 12"
    );
    assert_eq!(
        no_page(NoPage::PastEnd(1)),
        "the file's last line is line 1"
    );
    assert!(no_page(NoPage::Failed).contains("couldn't read"));
}

fn read(sessions: &Sessions, path: &str) -> PageReply {
    let (_broker, requester) = UnixStream::pair().unwrap();
    sessions.page(path, 2, 30, &requester)
}

/// A page starts a session when there is none, as a job does, and is
/// asked of the one there is. One that may not be asked for starts none.
#[test]
fn a_page_starts_a_session_and_the_next_uses_it() {
    let (sessions, started, ended) = stand_ins();
    assert_eq!(
        read(&sessions, "/workspace/a"),
        Ok(stood_page(1, "/workspace/a", 2, 30))
    );
    assert_eq!(
        read(&sessions, "/workspace/b"),
        Ok(stood_page(1, "/workspace/b", 2, 30))
    );
    assert_eq!(run(&sessions, "j"), Ok(stood_in(1, "j")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);

    let (sessions, started, _ended) = stand_ins();
    let (_broker, requester) = UnixStream::pair().unwrap();
    let said = read(&sessions, "workspace/a").unwrap_err();
    assert!(said.contains("absolute"), "{said}");
    let said = sessions.page("/a", 0, 1, &requester).unwrap_err();
    assert!(said.contains("counted from 1"), "{said}");
    let said = sessions.page("/a", 1, 0, &requester).unwrap_err();
    assert!(said.contains("2000 lines"), "{said}");
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
    // A session that keeps ending before it answers is given up on.
    assert_eq!(read(&sessions, "/vanish"), Err(String::from(UNSETTLED)));
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
}

/// The page a session is started for is waiting for its thread when it
/// starts, as it was asked for, with the connection it was asked on.
#[test]
fn a_started_session_finds_its_first_page_waiting() {
    let sessions = Sessions::new(Arc::default(), |seat: Seat| {
        std::thread::Builder::new().spawn(move || {
            if let Ok(Message::Page {
                path,
                from,
                lines,
                mut requester,
                reply,
            }) = seat.inbox.try_recv()
            {
                requester.write_all(b"!").unwrap();
                let _ = reply.send(Ok(stood_page(7, &path, from, lines)));
            }
        })
    });
    let (mut broker, requester) = UnixStream::pair().unwrap();
    broker.set_read_timeout(Some(LONG)).unwrap();
    assert_eq!(
        sessions.page("/workspace/a", 5, 9, &requester),
        Ok(stood_page(7, "/workspace/a", 5, 9))
    );
    let mut byte = [0_u8; 1];
    broker.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"!");
}

/// A search is asked of the supervisor in its turn, as it was asked for,
/// one thing at a time, and its answer goes to whoever asked. That
/// nothing is at a path is no fault of the session's. Nothing of a search
/// is kept.
#[test]
fn a_search_is_asked_of_the_supervisor_in_its_turn_and_handed_back() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let every = Search {
            pattern: String::from("to do"),
            path: String::from("/workspace/notes"),
            glob: Some(String::from("*.md")),
            ignore_case: true,
            literal: true,
        };
        // Asked for before the supervisor is ready, it waits, as a job
        // does.
        let (_first_broker, first) = ask_search(&rig.door, every.clone());
        let (_job_broker, ran) = ask_run(&rig.door, "between");
        let (_second_broker, second) = ask_search(&rig.door, search_for("x", "/nowhere"));
        assert!(unasked(&rig.room, SHORT), "asked before it was ready");
        say_ready(&rig.room);
        let (nonce, asked) = search_asked(&rig.room);
        assert_eq!(asked, every);
        assert!(unasked(&rig.room, SHORT), "asked two things at once");
        assert!(unanswered(&first));
        let said = Say::Found {
            nonce,
            found: found_of(b"/workspace/notes/a.md:3:to do\n"),
        };
        says(&rig.room, &said);
        assert_eq!(
            wait(&first),
            Ok(found_of(b"/workspace/notes/a.md:3:to do\n"))
        );
        starts(&rig.room, "between");
        let (nonce, asked) = search_asked(&rig.room);
        assert_eq!(asked, search_for("x", "/nowhere"));
        let said = Say::NoSearch {
            nonce,
            why: NoSearch::NoSuchPath,
        };
        says(&rig.room, &said);
        assert_eq!(wait(&second), Err(no_search(NoSearch::NoSuchPath)));
        ends(&rig.room, "between", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        // The most a search may hand back is handed back, and so is
        // nothing found.
        for bytes in [vec![b'\n'; hatchling_core::room::FOUND_BYTES], Vec::new()] {
            let (_broker, answer) = ask_search(&rig.door, search_for("x", "/workspace"));
            let (nonce, _) = search_asked(&rig.room);
            let found = Found { bytes, more: false };
            let said = Say::Found {
                nonce,
                found: found.clone(),
            };
            says(&rig.room, &said);
            assert_eq!(wait(&answer), Ok(found));
        }
        assert!(!held.is_finished(), "the session ended over a search");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert_eq!(
        opened(&rig.ledger).over.len(),
        1,
        "a search was kept as a job"
    );
}

/// How a search comes out when the session that was asked for it ends on
/// what `script` has its supervisor do with the ask's nonce: nothing is
/// heard until the Room is down, and then why it ended.
fn sought_by(script: impl FnOnce(&UnixStream, String)) -> SearchReply {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_search(&rig.door, search_for("x", "/workspace"));
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (nonce, _) = search_asked(&rig.room);
        script(&rig.room, nonce);
        seen_out(held, &rig.room);
    });
    assert!(
        answer.try_recv().is_err(),
        "answered before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    wait(&answer)
}

/// What a search found that can't be it, an answer to something else,
/// and anything but an answer to a search end the session, and whoever
/// asked hears why.
#[test]
fn what_a_search_found_that_cannot_be_it_ends_the_session() {
    let too_long = Found {
        bytes: vec![b'\n'; hatchling_core::room::FOUND_BYTES + 1],
        more: true,
    };
    let half_a_line = Found {
        bytes: b"/workspace/a:1:x\n/workspace/b:2:".to_vec(),
        more: true,
    };
    for bad in [too_long, half_a_line] {
        let sought = sought_by(|room, nonce| says(room, &Say::Found { nonce, found: bad }));
        assert_eq!(sought, Err(String::from(BAD_FOUND)));
    }
    let sought = sought_by(|room, _| {
        let said = Say::Found {
            nonce: "0".repeat(64),
            found: Found::default(),
        };
        says(room, &said);
    });
    assert_eq!(sought, Err(String::from(OUT_OF_TURN)));
    let sought = sought_by(|room, nonce| says(room, &Say::Started { nonce }));
    assert_eq!(sought, Err(String::from(OUT_OF_TURN)));
    // A page isn't what a search finds, nor is what one finds a page.
    let sought = sought_by(|room, nonce| {
        let said = Say::Page {
            nonce,
            page: Page::default(),
        };
        says(room, &said);
    });
    assert_eq!(sought, Err(String::from(OUT_OF_TURN)));
    let read = read_by(|room, nonce| {
        let said = Say::Found {
            nonce,
            found: Found::default(),
        };
        says(room, &said);
    });
    assert_eq!(read, Err(String::from(OUT_OF_TURN)));
    let sought = sought_by(|room, _| gone(room));
    assert_eq!(sought, Err(closed_on("search files")));
    // What a search found, in answer to anything else, is out of turn.
    let wrong: [fn(String) -> Say; 2] = [
        |nonce| Say::Found {
            nonce,
            found: Found::default(),
        },
        |nonce| Say::NoSearch {
            nonce,
            why: NoSearch::Failed,
        },
    ];
    for said in wrong {
        let ended = ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            says(far.room(), &said(asked.nonce().to_owned()));
        });
        assert_eq!(ended, OUT_OF_TURN);
    }
}

/// When a session ends, a search it was asked for and one still waiting
/// are answered once the Room is down, with why it ended.
#[test]
fn a_search_not_answered_is_answered_once_the_room_is_down() {
    let (rig, mut kept) = new_rig(limits());
    let (_asked_broker, asked) = ask_search(&rig.door, search_for("a", "/workspace"));
    let (_waiting_broker, waiting) = ask_search(&rig.door, search_for("b", "/workspace"));
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (_nonce, of) = search_asked(&rig.room);
        assert_eq!(of.pattern, "a");
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    assert!(asked.try_recv().is_err() && waiting.try_recv().is_err());
    assert_eq!(kept.owed.len(), 2);
    assert!(kept.seekers.is_empty() && kept.seeking.is_none());
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&asked), Err(String::from("gone")));
    assert_eq!(wait(&waiting), Err(String::from("gone")));
}

/// Before anything is launched: a search whose caller has gone launches
/// nothing, a search to ask for is something in hand, and one still
/// there is a reason to launch whoever else has gone.
#[test]
fn nothing_is_launched_for_a_seeker_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert!(!kept.busy());
    let (_broker, answer) = ask_search(&rig.door, search_for("x", "/workspace"));
    assert_eq!(kept.begin(), Ok(()));
    assert!(kept.busy(), "a search to ask for is something in hand");
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_search(&rig.door, search_for("unwanted", "/workspace"));
    let (_staying, stayed) = ask_search(&rig.door, search_for("wanted", "/workspace"));
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    let left: Vec<&str> = kept
        .seekers
        .iter()
        .map(|seeker| seeker.search.pattern.as_str())
        .collect();
    assert_eq!(left, ["wanted"]);
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&stayed), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_search(&rig.door, search_for("unwanted", "/workspace"));
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));

    // A page's caller that is still there is a reason to launch when a
    // search's has gone, and a search's when a page's has.
    let (rig, mut kept) = new_rig(limits());
    let (broker, _answer) = ask_search(&rig.door, search_for("unwanted", "/workspace"));
    let (_staying, _read) = ask_page(&rig.door, "/workspace/wanted", 1, 1);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()));
    let (rig, mut kept) = new_rig(limits());
    let (broker, _read) = ask_page(&rig.door, "/workspace/unwanted", 1, 1);
    let (_staying, _answer) = ask_search(&rig.door, search_for("wanted", "/workspace"));
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()));
}

/// A caller that goes while its search waits its turn isn't searched for:
/// the supervisor is asked only for the search of the one still there.
#[test]
fn nothing_is_searched_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (broker, answer) = ask_search(&rig.door, search_for("unwanted", "/workspace"));
        let (_staying, stayed) = ask_search(&rig.door, search_for("wanted", "/workspace"));
        gone(&broker);
        drop(broker);
        say_ready(&rig.room);
        let (nonce, asked) = search_asked(&rig.room);
        assert_eq!(asked, search_for("wanted", "/workspace"));
        assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
        let said = Say::Found {
            nonce,
            found: found_of(b"/workspace/a:2:wanted\n"),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&stayed), Ok(found_of(b"/workspace/a:2:wanted\n")));
        assert!(unasked(&rig.room, SHORT), "searched for nobody");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
}

#[test]
fn every_reason_nothing_was_searched_has_its_words() {
    let words = [NoSearch::NoSuchPath, NoSearch::Refused, NoSearch::Failed].map(no_search);
    let mut distinct = words.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), words.len());
    assert!(no_search(NoSearch::Refused).contains("pattern or the glob"));
    assert!(no_search(NoSearch::Failed).contains("couldn't run"));
}

/// A search starts a session when there is none, as a job does, and is
/// asked of the one there is. One that may not be asked for starts none.
#[test]
fn a_search_starts_a_session_and_the_next_uses_it() {
    let seek = |sessions: &Sessions, search: &Search| {
        let (_broker, requester) = UnixStream::pair().unwrap();
        sessions.search(search, &requester)
    };
    let (sessions, started, ended) = stand_ins();
    let first = search_for("a", "/workspace");
    let second = Search {
        glob: Some(String::from("*.rs")),
        ignore_case: true,
        literal: true,
        ..search_for("b", "/etc")
    };
    assert_eq!(seek(&sessions, &first), Ok(stood_found(1, &first)));
    assert_eq!(seek(&sessions, &second), Ok(stood_found(1, &second)));
    assert_eq!(run(&sessions, "j"), Ok(stood_in(1, "j")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);

    let (sessions, started, _ended) = stand_ins();
    let said = seek(&sessions, &search_for("x", "workspace")).unwrap_err();
    assert!(said.contains("absolute"), "{said}");
    let said = seek(&sessions, &search_for("", "/workspace")).unwrap_err();
    assert!(said.contains("pattern"), "{said}");
    let bad_glob = Search {
        glob: Some(String::new()),
        ..search_for("x", "/workspace")
    };
    let said = seek(&sessions, &bad_glob).unwrap_err();
    assert!(said.contains("glob"), "{said}");
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
    // A session that keeps ending before it answers is given up on.
    assert_eq!(
        seek(&sessions, &search_for("x", "/vanish")),
        Err(String::from(UNSETTLED))
    );
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
}

/// The search a session is started for is waiting for its thread when it
/// starts, as it was asked for, with the connection it was asked on.
#[test]
fn a_started_session_finds_its_first_search_waiting() {
    let sessions = Sessions::new(Arc::default(), |seat: Seat| {
        std::thread::Builder::new().spawn(move || {
            if let Ok(Message::Search {
                search,
                mut requester,
                reply,
            }) = seat.inbox.try_recv()
            {
                requester.write_all(b"!").unwrap();
                let _ = reply.send(Ok(stood_found(7, &search)));
            }
        })
    });
    let (mut broker, requester) = UnixStream::pair().unwrap();
    broker.set_read_timeout(Some(LONG)).unwrap();
    let wanted = search_for("x", "/workspace");
    assert_eq!(
        sessions.search(&wanted, &requester),
        Ok(stood_found(7, &wanted))
    );
    let mut byte = [0_u8; 1];
    broker.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"!");
}

/// A write of `text` to the file at `path`.
fn write_of(path: &str, text: &[u8], replace: bool) -> Change {
    Change::Write {
        path: path.to_owned(),
        bytes: text.to_vec(),
        replace,
    }
}

/// An edit of the file at `path`: `old` for `new`.
fn edit_of(path: &str, old: &str, new: &str, all: bool) -> Change {
    Change::Edit {
        path: path.to_owned(),
        old: old.as_bytes().to_vec(),
        new: new.as_bytes().to_vec(),
        all,
    }
}

/// Asks the session for a change: the broker's end of the connection it
/// is asked on, and where its answer comes.
fn ask_change(door: &Door, change: Change) -> (UnixStream, Receiver<ChangeReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Change {
        change,
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Takes the ask for a change as the supervisor hears it: its nonce, and
/// the change it asks for.
fn change_asked(room: &UnixStream) -> (String, Change) {
    match hears(room) {
        Ask::Write {
            nonce,
            path,
            bytes,
            replace,
        } => (
            nonce,
            Change::Write {
                path,
                bytes,
                replace,
            },
        ),
        Ask::Edit {
            nonce,
            path,
            old,
            new,
            all,
        } => (
            nonce,
            Change::Edit {
                path,
                old,
                new,
                all,
            },
        ),
        ask @ (Ask::Start { .. }
        | Ask::Stop { .. }
        | Ask::Piece { .. }
        | Ask::Page { .. }
        | Ask::Search { .. }
        | Ask::Take { .. }
        | Ask::List { .. }) => unreachable!("asked {ask:?}, not for a change"),
    }
}

const fn wrote(size: u64, replaced: bool) -> Wrote {
    Wrote { size, replaced }
}

const fn edited(replaced: u32, line: u64, size: u64) -> Edited {
    Edited {
        replaced,
        line,
        size,
    }
}

/// A change is asked of the supervisor in its turn, as it was asked for,
/// one thing at a time, and what it came to goes to whoever asked. That
/// a change wasn't made is no fault of the session's. Nothing of a change
/// is kept.
#[test]
fn a_change_is_asked_of_the_supervisor_in_its_turn_and_handed_back() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let write = write_of("/workspace/notes/a.md", b"TODO: buy milk\n", false);
        let edit = edit_of("/workspace/notes/a.md", "TODO", "DONE", false);
        // Asked for before the supervisor is ready, it waits, as a job
        // does.
        let (_first_broker, first) = ask_change(&rig.door, write.clone());
        let (_job_broker, ran) = ask_run(&rig.door, "between");
        let (_second_broker, second) = ask_change(&rig.door, edit.clone());
        assert!(unasked(&rig.room, SHORT), "asked before it was ready");
        say_ready(&rig.room);
        let (nonce, asked) = change_asked(&rig.room);
        assert_eq!(asked, write);
        assert!(unasked(&rig.room, SHORT), "asked two things at once");
        assert!(unanswered(&first));
        let said = Say::Wrote {
            nonce,
            wrote: wrote(15, false),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&first), Ok(Changed::Wrote(wrote(15, false))));
        starts(&rig.room, "between");
        let (nonce, asked) = change_asked(&rig.room);
        assert_eq!(asked, edit);
        let why = NoEdit::Ambiguous {
            places: 3,
            lines: vec![1, 3, 3],
        };
        says(&rig.room, &Say::NoEdit { nonce, why });
        let told = wait(&second).unwrap_err();
        assert!(
            told.contains("at 3 places") && told.ends_with("The first 3 start on lines 1, 3, 3"),
            "{told}"
        );
        ends(&rig.room, "between", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        // A file that was replaced, an edit at every place, and a write
        // that wasn't made, each as the supervisor said it.
        let replace = write_of("/workspace/notes/a.md", b"all new\n", true);
        let (_broker, answer) = ask_change(&rig.door, replace.clone());
        let (nonce, asked) = change_asked(&rig.room);
        assert_eq!(asked, replace, "asked for another write");
        let said = Say::Wrote {
            nonce,
            wrote: wrote(8, true),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&answer), Ok(Changed::Wrote(wrote(8, true))));
        let every = edit_of("/workspace/notes/a.md", "a", "b", true);
        let (_broker, answer) = ask_change(&rig.door, every.clone());
        let (nonce, asked) = change_asked(&rig.room);
        assert_eq!(asked, every, "asked for another edit");
        let said = Say::Edited {
            nonce,
            edited: edited(4, 2, 9),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&answer), Ok(Changed::Edited(edited(4, 2, 9))));
        let again = write_of("/workspace/notes/a.md", b"x", false);
        let (_broker, answer) = ask_change(&rig.door, again);
        let (nonce, _) = change_asked(&rig.room);
        let said = Say::NoWrite {
            nonce,
            why: NoWrite::Exists,
        };
        says(&rig.room, &said);
        assert_eq!(wait(&answer), Err(no_write(NoWrite::Exists)));
        assert!(!held.is_finished(), "the session ended over a change");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert_eq!(
        opened(&rig.ledger).over.len(),
        1,
        "a change was kept as a job"
    );
}

/// How a change comes out when the session that was asked for it ends on
/// what `script` has its supervisor do with the ask's nonce: nothing is
/// heard until the Room is down, and then why it ended.
fn changed_by(change: Change, script: impl FnOnce(&UnixStream, String)) -> ChangeReply {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_change(&rig.door, change);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (nonce, _) = change_asked(&rig.room);
        script(&rig.room, nonce);
        seen_out(held, &rig.room);
    });
    assert!(
        answer.try_recv().is_err(),
        "answered before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    wait(&answer)
}

/// What a change is said to have come to that can't be it, an answer to
/// the other kind of change, and anything but an answer to a change end
/// the session. Whoever asked hears why, and that the file may or may
/// not have been changed.
#[test]
fn what_a_change_came_to_that_cannot_be_it_ends_the_session() {
    let unheard = |reason: &str| Err(format!("{reason}{UNHEARD}"));
    let write = || write_of("/workspace/a", b"abc", false);
    let edit = || edit_of("/workspace/a", "x", "y", false);
    // A file of another length, or one replaced that wasn't to be.
    for bad in [wrote(4, false), wrote(2, false), wrote(3, true)] {
        let came = changed_by(write(), |room, nonce| {
            says(room, &Say::Wrote { nonce, wrote: bad });
        });
        assert_eq!(came, unheard(BAD_WROTE), "{bad:?}");
    }
    // An edit at more places than the one wanted, at none, on no line,
    // or one that leaves a file longer than may be.
    let too_long = hatchling_core::room::EDIT_FILE_BYTES + 1;
    for bad in [
        edited(2, 1, 9),
        edited(0, 1, 9),
        edited(1, 0, 9),
        edited(1, 1, too_long),
    ] {
        let came = changed_by(edit(), |room, nonce| {
            says(room, &Say::Edited { nonce, edited: bad });
        });
        assert_eq!(came, unheard(BAD_EDITED), "{bad:?}");
    }
    // Text said to be at more places than one, at one.
    let came = changed_by(edit(), |room, nonce| {
        let why = NoEdit::Ambiguous {
            places: 1,
            lines: vec![1],
        };
        says(room, &Say::NoEdit { nonce, why });
    });
    assert_eq!(came, unheard(BAD_EDITED));
    // What a write comes to isn't what an edit does, nor the other way.
    let came = changed_by(write(), |room, nonce| {
        let said = Say::Edited {
            nonce,
            edited: edited(1, 1, 3),
        };
        says(room, &said);
    });
    assert_eq!(came, unheard(OUT_OF_TURN));
    let came = changed_by(write(), |room, nonce| {
        let why = NoEdit::NotFound;
        says(room, &Say::NoEdit { nonce, why });
    });
    assert_eq!(came, unheard(OUT_OF_TURN));
    let came = changed_by(edit(), |room, nonce| {
        let said = Say::Wrote {
            nonce,
            wrote: wrote(3, false),
        };
        says(room, &said);
    });
    assert_eq!(came, unheard(OUT_OF_TURN));
    let came = changed_by(edit(), |room, nonce| {
        let why = NoWrite::Exists;
        says(room, &Say::NoWrite { nonce, why });
    });
    assert_eq!(came, unheard(OUT_OF_TURN));
    // An answer to something else, anything but an answer to a change,
    // and a supervisor that goes.
    let came = changed_by(write(), |room, _| {
        let said = Say::Wrote {
            nonce: "0".repeat(64),
            wrote: wrote(3, false),
        };
        says(room, &said);
    });
    assert_eq!(came, unheard(OUT_OF_TURN));
    let came = changed_by(write(), |room, nonce| says(room, &Say::Started { nonce }));
    assert_eq!(came, unheard(OUT_OF_TURN));
    let came = changed_by(write(), |room, _| gone(room));
    assert_eq!(came, unheard(&closed_on("change a file")));
    // What a change came to, in answer to anything else, is out of turn.
    let wrong: [fn(String) -> Say; 4] = [
        |nonce| Say::Wrote {
            nonce,
            wrote: Wrote::default(),
        },
        |nonce| Say::NoWrite {
            nonce,
            why: NoWrite::Failed,
        },
        |nonce| Say::Edited {
            nonce,
            edited: Edited {
                replaced: 1,
                line: 1,
                size: 1,
            },
        },
        |nonce| Say::NoEdit {
            nonce,
            why: NoEdit::Failed,
        },
    ];
    for said in wrong {
        let ended = ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            says(far.room(), &said(asked.nonce().to_owned()));
        });
        assert_eq!(ended, OUT_OF_TURN);
    }
}

/// When a session ends, a change the supervisor was given isn't known to
/// have been made or not, and its caller is told so; one still waiting
/// wasn't made. Both hear once the Room is down.
#[test]
fn a_change_not_answered_is_not_known_to_have_been_made() {
    let (rig, mut kept) = new_rig(limits());
    let (_asked_broker, asked) = ask_change(&rig.door, write_of("/workspace/a", b"a", false));
    let (_waiting_broker, waiting) = ask_change(&rig.door, write_of("/workspace/b", b"b", false));
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (_nonce, of) = change_asked(&rig.room);
        assert_eq!(of, write_of("/workspace/a", b"a", false));
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    assert!(asked.try_recv().is_err() && waiting.try_recv().is_err());
    assert_eq!(kept.owed.len(), 2);
    assert!(kept.changers.is_empty() && kept.changing.is_none());
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&asked), Err(format!("gone{UNHEARD}")));
    assert_eq!(wait(&waiting), Err(String::from("gone")));
    assert!(UNHEARD.contains("may or may not have been changed"));
}

/// Before anything is launched: a change whose caller has gone launches
/// nothing, a change to ask for is something in hand, and one still
/// there is a reason to launch whoever else has gone. A launch that
/// fails answers a waiting change with why.
#[test]
fn nothing_is_launched_for_a_changer_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert!(!kept.busy() && !kept.wanted());
    let (_broker, answer) = ask_change(&rig.door, write_of("/workspace/a", b"a", false));
    assert_eq!(kept.begin(), Ok(()));
    assert!(kept.busy(), "a change to ask for is something in hand");
    assert!(kept.wanted());
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_change(&rig.door, write_of("/workspace/unwanted", b"a", false));
    let (_staying, stayed) = ask_change(&rig.door, write_of("/workspace/wanted", b"b", false));
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    assert_eq!(kept.changers.len(), 1);
    assert!(unanswered(&stayed));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_change(&rig.door, write_of("/workspace/unwanted", b"a", false));
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    // A change that comes in after a launch failed hears why too.
    let (rig, kept) = new_rig(limits());
    let (_broker, late) = ask_change(&rig.door, edit_of("/workspace/a", "x", "y", false));
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&late), Err(String::from("no launch")));
}

/// A caller that goes while its change waits its turn has nothing changed
/// for it: the supervisor is asked only for the change of the one still
/// there.
#[test]
fn nothing_is_changed_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let unwanted = write_of("/workspace/unwanted", b"a", false);
        let wanted = edit_of("/workspace/wanted", "x", "y", true);
        let (broker, answer) = ask_change(&rig.door, unwanted);
        let (_staying, stayed) = ask_change(&rig.door, wanted.clone());
        gone(&broker);
        drop(broker);
        say_ready(&rig.room);
        let (nonce, asked) = change_asked(&rig.room);
        assert_eq!(asked, wanted);
        assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
        let said = Say::Edited {
            nonce,
            edited: edited(2, 5, 40),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&stayed), Ok(Changed::Edited(edited(2, 5, 40))));
        assert!(unasked(&rig.room, SHORT), "a file was changed for nobody");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
}

/// An answer to a change is held to what was asked: a file of the length
/// that was sent, replaced only if it was to be; an edit at one place
/// unless every place was asked for; and each to its own kind of change.
#[test]
fn an_answer_to_a_change_is_held_to_what_was_asked() {
    let write = |replace: bool| write_of("/a", b"abc", replace).expect();
    assert_eq!(
        write(false),
        Expect::Write {
            size: 3,
            replace: false
        }
    );
    assert!(write(false).wrote(wrote(3, false)));
    assert!(!write(false).wrote(wrote(3, true)));
    assert!(!write(false).wrote(wrote(4, false)));
    assert!(!write(false).wrote(wrote(2, false)));
    assert!(write(true).wrote(wrote(3, true)));
    assert!(write(true).wrote(wrote(3, false)), "nothing was there");
    assert!(!write(true).edited(edited(1, 1, 3)));
    let edit = |all: bool| edit_of("/a", "x", "y", all).expect();
    assert_eq!(edit(true), Expect::Edit { all: true });
    assert!(edit(false).edited(edited(1, 7, 3)));
    assert!(!edit(false).edited(edited(2, 7, 3)));
    assert!(!edit(false).edited(edited(0, 7, 3)));
    assert!(edit(true).edited(edited(2, 7, 3)));
    assert!(edit(true).edited(edited(1, 7, 3)));
    assert!(!edit(true).edited(edited(0, 7, 3)));
    assert!(!edit(true).edited(edited(2, 0, 3)));
    assert!(!edit(true).wrote(wrote(3, false)));
    // What a write comes to is held to what a write may come to as well.
    let most = hatchling_core::room::WRITE_BYTES;
    let full = write_of("/a", &vec![b'x'; most], false).expect();
    assert!(full.wrote(wrote(u64::try_from(most).unwrap(), false)));
    let over = Expect::Write {
        size: u64::try_from(most).unwrap() + 1,
        replace: false,
    };
    assert!(!over.wrote(wrote(u64::try_from(most).unwrap() + 1, false)));
}

/// A change may be asked for only as a write or an edit may.
#[test]
fn a_change_may_be_asked_for_only_as_a_write_or_an_edit_may() {
    let most = hatchling_core::room::WRITE_BYTES;
    assert!(write_of("/a", b"", false).check().is_ok());
    assert!(
        write_of("a", b"", false)
            .check()
            .unwrap_err()
            .contains("absolute")
    );
    assert!(
        write_of("/a", &vec![0; most + 1], true)
            .check()
            .unwrap_err()
            .contains("32768")
    );
    assert!(edit_of("/a", "x", "y", false).check().is_ok());
    assert!(
        edit_of("/a", "", "y", false)
            .check()
            .unwrap_err()
            .contains("replaces 1 to")
    );
    assert!(
        edit_of("/a/", "x", "y", false)
            .check()
            .unwrap_err()
            .contains("a directory")
    );
}

#[test]
fn every_reason_no_change_was_made_has_its_words() {
    let writes = [
        NoWrite::Exists,
        NoWrite::NotAFile,
        NoWrite::Denied,
        NoWrite::Failed,
    ]
    .map(no_write);
    let edits = [
        NoEdit::NoSuchFile,
        NoEdit::Denied,
        NoEdit::NotAFile,
        NoEdit::NotText,
        NoEdit::TooBig,
        NoEdit::NotFound,
        NoEdit::Failed,
    ]
    .map(no_edit);
    let mut distinct: Vec<String> = writes.iter().chain(edits.iter()).cloned().collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), writes.len() + edits.len());
    assert!(no_write(NoWrite::Exists).contains("already"));
    assert!(no_write(NoWrite::NotAFile).contains("isn't a file"));
    assert!(no_write(NoWrite::Denied).contains("may not write"));
    assert!(no_write(NoWrite::Failed).contains("couldn't write"));
    assert_eq!(no_edit(NoEdit::NoSuchFile), "the Room has no such file");
    assert!(no_edit(NoEdit::Denied).contains("may not"));
    assert!(no_edit(NoEdit::NotAFile).contains("not a file"));
    assert!(no_edit(NoEdit::NotText).contains("isn't text"));
    assert!(no_edit(NoEdit::TooBig).contains("4 MiB"));
    assert!(no_edit(NoEdit::NotFound).contains("nothing was changed"));
    assert!(no_edit(NoEdit::Failed).contains("couldn't make"));
    let many = NoEdit::Ambiguous {
        places: 12,
        lines: vec![2, 2, 9],
    };
    assert_eq!(
        no_edit(many),
        "the text to replace is in the file at 12 places, and one was wanted: nothing was changed. The first 3 start on lines 2, 2, 9"
    );
}

/// A change starts a session when there is none, as a job does, and is
/// asked of the one there is. One that may not be asked for starts none.
#[test]
fn a_change_starts_a_session_and_the_next_uses_it() {
    let change = |sessions: &Sessions, change: &Change| {
        let (_broker, requester) = UnixStream::pair().unwrap();
        sessions.change(change, &requester)
    };
    let (sessions, started, ended) = stand_ins();
    let first = write_of("/workspace/a", b"abc", true);
    let second = edit_of("/workspace/a", "abcd", "x", true);
    assert_eq!(change(&sessions, &first), Ok(stood_changed(1, &first)));
    assert_eq!(
        change(&sessions, &first),
        Ok(Changed::Wrote(wrote(3, true)))
    );
    assert_eq!(change(&sessions, &second), Ok(stood_changed(1, &second)));
    assert_eq!(
        change(&sessions, &second),
        Ok(Changed::Edited(edited(1, 1, 4)))
    );
    assert_eq!(run(&sessions, "j"), Ok(stood_in(1, "j")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);

    let (sessions, started, _ended) = stand_ins();
    let said = change(&sessions, &write_of("workspace/a", b"x", false)).unwrap_err();
    assert!(said.contains("absolute"), "{said}");
    let said = change(&sessions, &edit_of("/workspace/a", "same", "same", false)).unwrap_err();
    assert!(said.contains("the text it replaces"), "{said}");
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
    // A session that keeps ending before it takes a change up is given
    // up on.
    assert_eq!(
        change(&sessions, &write_of("/vanish", b"x", false)),
        Err(String::from(UNSETTLED))
    );
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
}

/// Asks the session for a piece of the file at `path` from byte `at`: the
/// broker's end of the connection it is asked on, and where its answer
/// comes.
fn ask_take(door: &Door, path: &str, at: u64) -> (UnixStream, Receiver<TakeReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::Take {
        path: path.to_owned(),
        at,
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Takes the ask for a piece of a file as the supervisor hears it: its
/// nonce, and what it asks for.
fn take_asked(room: &UnixStream) -> (String, (String, u64)) {
    let ask = hears(room);
    let Ask::Take { nonce, path, at } = ask else {
        unreachable!("asked {ask:?}, not for a piece of a file");
    };
    (nonce, (path, at))
}

/// A piece of a file of `size` bytes: `len` of them.
fn took_of(len: usize, size: u64) -> Took {
    Took {
        bytes: vec![7; len],
        size,
        ino: 3,
        changed: 4,
    }
}

/// A piece of a file is asked of the supervisor in its turn, as it was
/// asked for, one thing at a time, and its answer goes to whoever asked.
/// That nothing is at a path is no fault of the session's. Nothing of a
/// file is kept.
#[test]
fn a_piece_of_a_file_is_asked_of_the_supervisor_in_its_turn_and_handed_back() {
    let (rig, mut kept) = new_rig(limits());
    let whole = u64::try_from(TAKE_BYTES).unwrap();
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        // Asked for before the supervisor is ready, it waits, as a job
        // does.
        let (_first_broker, first) = ask_take(&rig.door, "/workspace/out.bin", whole);
        let (_job_broker, ran) = ask_run(&rig.door, "between");
        let (_second_broker, second) = ask_take(&rig.door, "/workspace/none", 0);
        assert!(unasked(&rig.room, SHORT), "asked before it was ready");
        say_ready(&rig.room);
        let (nonce, asked) = take_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/out.bin"), whole));
        assert!(unasked(&rig.room, SHORT), "asked two things at once");
        assert!(unanswered(&first));
        // The last piece of a file, short of a whole one where it ends.
        let said = Say::Took {
            nonce,
            took: took_of(5, whole + 5),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&first), Ok(took_of(5, whole + 5)));
        starts(&rig.room, "between");
        let (nonce, asked) = take_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/none"), 0));
        let said = Say::NoTake {
            nonce,
            why: NoTake::NoSuchFile,
        };
        says(&rig.room, &said);
        assert_eq!(
            wait(&second),
            Err(String::from("the Room has no such file"))
        );
        ends(&rig.room, "between", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        // A whole piece of a file that goes on is one.
        let (_third_broker, third) = ask_take(&rig.door, "/workspace/long", 0);
        let (nonce, _) = take_asked(&rig.room);
        let said = Say::Took {
            nonce,
            took: took_of(TAKE_BYTES, 3 * whole),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&third), Ok(took_of(TAKE_BYTES, 3 * whole)));
        assert!(
            !held.is_finished(),
            "the session ended over a piece of a file"
        );
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert_eq!(
        opened(&rig.ledger).over.len(),
        1,
        "a piece of a file was kept as a job"
    );
}

/// How a piece of a file asked for from `at` comes out when the session
/// that was asked for it ends on what `script` has its supervisor do with
/// the ask's nonce: nothing is heard until the Room is down, and then why
/// it ended.
fn taken_by(at: u64, script: impl FnOnce(&UnixStream, String)) -> TakeReply {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_take(&rig.door, "/workspace/a", at);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (nonce, _) = take_asked(&rig.room);
        script(&rig.room, nonce);
        seen_out(held, &rig.room);
    });
    assert!(
        answer.try_recv().is_err(),
        "answered before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    wait(&answer)
}

/// A piece that can't be the one asked for, an answer to something else,
/// and anything but a piece in answer to the ask for one end the session,
/// and whoever asked hears why.
#[test]
fn a_piece_that_cannot_be_the_one_asked_for_ends_the_session() {
    let whole = u64::try_from(TAKE_BYTES).unwrap();
    for (at, bad) in [
        (0, took_of(TAKE_BYTES + 1, u64::MAX)),
        (0, took_of(4, 3)),
        (whole, took_of(1, whole)),
        (0, took_of(TAKE_BYTES - 1, whole)),
        (whole, took_of(2, whole + 3)),
    ] {
        let taken = taken_by(at, |room, nonce| {
            says(room, &Say::Took { nonce, took: bad });
        });
        assert_eq!(taken, Err(String::from(BAD_TOOK)), "from {at}");
    }
    let taken = taken_by(0, |room, _| {
        let said = Say::Took {
            nonce: "0".repeat(64),
            took: Took::default(),
        };
        says(room, &said);
    });
    assert_eq!(taken, Err(String::from(OUT_OF_TURN)));
    let taken = taken_by(0, |room, nonce| says(room, &Say::Started { nonce }));
    assert_eq!(taken, Err(String::from(OUT_OF_TURN)));
    let taken = taken_by(0, |room, nonce| {
        let said = Say::Page {
            nonce,
            page: Page::default(),
        };
        says(room, &said);
    });
    assert_eq!(taken, Err(String::from(OUT_OF_TURN)));
    let taken = taken_by(0, |room, _| gone(room));
    assert_eq!(taken, Err(closed_on("hand over a file")));
    // A piece in answer to anything else is out of turn too.
    let wrong: [fn(String) -> Say; 2] = [
        |nonce| Say::Took {
            nonce,
            took: Took::default(),
        },
        |nonce| Say::NoTake {
            nonce,
            why: NoTake::Failed,
        },
    ];
    for said in wrong {
        let ended = ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            says(far.room(), &said(asked.nonce().to_owned()));
        });
        assert_eq!(ended, OUT_OF_TURN);
    }
}

/// When a session ends, a piece of a file it was asked for and one still
/// waiting are answered once the Room is down, with why it ended.
#[test]
fn a_piece_not_handed_back_is_answered_once_the_room_is_down() {
    let (rig, mut kept) = new_rig(limits());
    let (_asked_broker, asked) = ask_take(&rig.door, "/workspace/a", 0);
    let (_waiting_broker, waiting) = ask_take(&rig.door, "/workspace/b", 0);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (_nonce, of) = take_asked(&rig.room);
        assert_eq!(of.0, "/workspace/a");
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    assert!(asked.try_recv().is_err() && waiting.try_recv().is_err());
    assert_eq!(kept.owed.len(), 2);
    assert!(kept.takers.is_empty() && kept.taking.is_none());
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&asked), Err(String::from("gone")));
    assert_eq!(wait(&waiting), Err(String::from("gone")));
}

/// Before anything is launched: a piece of a file whose caller has gone
/// launches nothing, and a piece to ask for is something in hand. A
/// launch that fails tells whoever still waits why.
#[test]
fn nothing_is_launched_for_a_taker_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert!(!kept.busy() && !kept.wanted());
    let (_broker, answer) = ask_take(&rig.door, "/workspace/a", 0);
    assert_eq!(kept.begin(), Ok(()));
    assert!(kept.busy(), "a piece to ask for is something in hand");
    assert!(kept.wanted(), "a piece to ask for wants a Room");
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_take(&rig.door, "/workspace/unwanted", 0);
    let (_staying, stayed) = ask_take(&rig.door, "/workspace/wanted", 0);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    let left: Vec<&str> = kept
        .takers
        .iter()
        .map(|taker| taker.path.as_str())
        .collect();
    assert_eq!(left, ["/workspace/wanted"]);
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&stayed), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_take(&rig.door, "/workspace/unwanted", 0);
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));

    // One asked for after a launch failed, before the session let go,
    // hears why too.
    let (rig, kept) = new_rig(limits());
    let (_late_broker, late) = ask_take(&rig.door, "/workspace/late", 0);
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&late), Err(String::from("no launch")));
}

/// A caller that goes while its piece waits its turn isn't read for: the
/// supervisor is asked only for the piece the one still there wants.
#[test]
fn nothing_is_taken_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (broker, answer) = ask_take(&rig.door, "/workspace/unwanted", 0);
        let (_staying, stayed) = ask_take(&rig.door, "/workspace/wanted", 0);
        gone(&broker);
        drop(broker);
        say_ready(&rig.room);
        let (nonce, asked) = take_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/wanted"), 0));
        assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
        let said = Say::Took {
            nonce,
            took: took_of(2, 2),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&stayed), Ok(took_of(2, 2)));
        assert!(unasked(&rig.room, SHORT), "asked for a piece nobody wants");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
}

/// A piece of a file asked of a session that is still being cleared is
/// refused with why, as everything else is.
#[test]
fn a_piece_asked_of_a_held_session_is_refused_with_why() {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_take(&rig.door, "/workspace/a", 0);
    kept.wait_held("still mapped");
    assert_eq!(wait(&answer), Err(held("still mapped")));
}

#[test]
fn every_reason_no_piece_was_handed_back_has_its_words() {
    let words = [
        NoTake::NoSuchFile,
        NoTake::Denied,
        NoTake::NotAFile,
        NoTake::Link,
        NoTake::Outside,
        NoTake::Changed,
        NoTake::Failed,
    ]
    .map(no_take);
    let mut distinct = words.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), words.len());
    assert!(no_take(NoTake::NoSuchFile).contains("no such file"));
    assert!(no_take(NoTake::Denied).contains("may not read"));
    assert!(no_take(NoTake::NotAFile).contains("directory"));
    assert!(no_take(NoTake::Link).contains("no link is followed"));
    assert!(no_take(NoTake::Outside).contains("out of the workspace"));
    assert!(no_take(NoTake::Changed).contains("changed while it was read"));
    assert!(no_take(NoTake::Failed).contains("couldn't read"));
}

/// A piece of a file starts a session when there is none, as a job does,
/// and is asked of the one there is. One that may not be asked for starts
/// none.
#[test]
fn a_take_starts_a_session_and_the_next_uses_it() {
    let take = |sessions: &Sessions, path: &str, at: u64| {
        let (_broker, requester) = UnixStream::pair().unwrap();
        sessions.take(path, at, &requester)
    };
    let (sessions, started, ended) = stand_ins();
    assert_eq!(
        take(&sessions, "/workspace/a", 0),
        Ok(stood_took(1, "/workspace/a", 0))
    );
    assert_eq!(
        take(&sessions, "/workspace/a", 9),
        Ok(stood_took(1, "/workspace/a", 9))
    );
    assert_eq!(run(&sessions, "j"), Ok(stood_in(1, "j")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);

    let (sessions, started, _ended) = stand_ins();
    let said = take(&sessions, "/etc/passwd", 0).unwrap_err();
    assert!(said.contains("from the workspace"), "{said}");
    let said = take(&sessions, "/workspace/a", u64::MAX).unwrap_err();
    assert!(said.contains("8 MiB"), "{said}");
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
    // A session that keeps ending before it answers is given up on.
    assert_eq!(
        take(&sessions, "/workspace/vanish", 0),
        Err(String::from(UNSETTLED))
    );
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
}

/// Asks the session for a page of the folder at `path` after `after`: the
/// broker's end of the connection it is asked on, and where its answer
/// comes.
fn ask_list(door: &Door, path: &str, after: &[u8]) -> (UnixStream, Receiver<ListReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let sent = door.send(Message::List {
        path: path.to_owned(),
        after: after.to_vec(),
        requester,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// Takes the ask for a page of a folder as the supervisor hears it: its
/// nonce, and what it asks for.
fn list_asked(room: &UnixStream) -> (String, (String, Vec<u8>)) {
    let ask = hears(room);
    let Ask::List { nonce, path, after } = ask else {
        unreachable!("asked {ask:?}, not for a page of a folder");
    };
    (nonce, (path, after))
}

/// A page of a folder of `total` names: the files `names`.
fn listed_of(total: u32, names: &[&[u8]]) -> Listed {
    Listed {
        ino: 3,
        changed: 4,
        total,
        entries: names
            .iter()
            .map(|name| Entry {
                name: name.to_vec(),
                kind: Kind::File,
                ino: 5,
                size: 6,
            })
            .collect(),
    }
}

/// A page of a folder is asked of the supervisor in its turn, as it was
/// asked for, one thing at a time, and its answer goes to whoever asked.
/// That nothing is at a path is no fault of the session's. Nothing of a
/// folder is kept.
#[test]
fn a_page_of_a_folder_is_asked_of_the_supervisor_in_its_turn_and_handed_back() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        // Asked for before the supervisor is ready, it waits, as a job
        // does.
        let (_first_broker, first) = ask_list(&rig.door, "/workspace/site", b"b");
        let (_job_broker, ran) = ask_run(&rig.door, "between");
        let (_second_broker, second) = ask_list(&rig.door, "/workspace/none", b"");
        assert!(unasked(&rig.room, SHORT), "asked before it was ready");
        say_ready(&rig.room);
        let (nonce, asked) = list_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/site"), b"b".to_vec()));
        assert!(unasked(&rig.room, SHORT), "asked two things at once");
        assert!(unanswered(&first));
        let said = Say::Listed {
            nonce,
            listed: listed_of(3, &[b"c", b"d"]),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&first), Ok(listed_of(3, &[b"c", b"d"])));
        starts(&rig.room, "between");
        let (nonce, asked) = list_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/none"), Vec::new()));
        let said = Say::NoList {
            nonce,
            why: NoList::NoSuchFolder,
        };
        says(&rig.room, &said);
        assert_eq!(
            wait(&second),
            Err(String::from("the Room has no such folder"))
        );
        ends(&rig.room, "between", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        // An empty folder is a page of nothing.
        let (_third_broker, third) = ask_list(&rig.door, "/workspace/empty", b"");
        let (nonce, _) = list_asked(&rig.room);
        let said = Say::Listed {
            nonce,
            listed: listed_of(0, &[]),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&third), Ok(listed_of(0, &[])));
        assert!(
            !held.is_finished(),
            "the session ended over a page of a folder"
        );
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
    assert_eq!(
        opened(&rig.ledger).over.len(),
        1,
        "a page of a folder was kept as a job"
    );
}

/// How a page of a folder asked for after `after` comes out when the
/// session that was asked for it ends on what `script` has its supervisor
/// do with the ask's nonce: nothing is heard until the Room is down, and
/// then why it ended.
fn listed_by(after: &[u8], script: impl FnOnce(&UnixStream, String)) -> ListReply {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_list(&rig.door, "/workspace/a", after);
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (nonce, _) = list_asked(&rig.room);
        script(&rig.room, nonce);
        seen_out(held, &rig.room);
    });
    assert!(
        answer.try_recv().is_err(),
        "answered before the Room was down"
    );
    kept.finish(Ok(()), |_| unreachable!());
    wait(&answer)
}

/// A page that can't be the one asked for, an answer to something else,
/// and anything but a page in answer to the ask for one end the session,
/// and whoever asked hears why.
#[test]
fn a_page_of_a_folder_that_cannot_be_the_one_asked_for_ends_the_session() {
    let many: Vec<Vec<u8>> = (0..=LIST_PAGE)
        .map(|at| format!("{at:03}").into_bytes())
        .collect();
    let many: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
    let mut linked = listed_of(1, &[b"a"]);
    if let Some(entry) = linked.entries.first_mut() {
        entry.kind = Kind::Link;
    }
    for (after, bad) in [
        (&b""[..], listed_of(100, &many)),
        (b"", listed_of(1, &[b"a", b"b"])),
        (b"", listed_of(2, &[b"b", b"a"])),
        (b"", listed_of(2, &[b"a/b"])),
        (b"b", listed_of(3, &[b"a"])),
        (b"b", listed_of(3, &[b"b"])),
        (b"", linked.clone()),
    ] {
        let listed = listed_by(after, |room, nonce| {
            says(room, &Say::Listed { nonce, listed: bad });
        });
        assert_eq!(listed, Err(String::from(BAD_LISTED)), "after {after:?}");
    }
    let listed = listed_by(b"", |room, _| {
        let said = Say::Listed {
            nonce: "0".repeat(64),
            listed: Listed::default(),
        };
        says(room, &said);
    });
    assert_eq!(listed, Err(String::from(OUT_OF_TURN)));
    let listed = listed_by(b"", |room, nonce| says(room, &Say::Started { nonce }));
    assert_eq!(listed, Err(String::from(OUT_OF_TURN)));
    let listed = listed_by(b"", |room, nonce| {
        let said = Say::Took {
            nonce,
            took: Took::default(),
        };
        says(room, &said);
    });
    assert_eq!(listed, Err(String::from(OUT_OF_TURN)));
    let listed = listed_by(b"", |room, _| gone(room));
    assert_eq!(listed, Err(closed_on("hand over a folder")));
    // A page in answer to anything else is out of turn too.
    let wrong: [fn(String) -> Say; 2] = [
        |nonce| Say::Listed {
            nonce,
            listed: Listed::default(),
        },
        |nonce| Say::NoList {
            nonce,
            why: NoList::Failed,
        },
    ];
    for said in wrong {
        let ended = ended_by(true, |far| {
            say_ready(far.room());
            let asked = hears(far.room());
            says(far.room(), &said(asked.nonce().to_owned()));
        });
        assert_eq!(ended, OUT_OF_TURN);
    }
}

/// When a session ends, a page of a folder it was asked for and one still
/// waiting are answered once the Room is down, with why it ended.
#[test]
fn a_page_of_a_folder_not_handed_back_is_answered_once_the_room_is_down() {
    let (rig, mut kept) = new_rig(limits());
    let (_asked_broker, asked) = ask_list(&rig.door, "/workspace/a", b"");
    let (_waiting_broker, waiting) = ask_list(&rig.door, "/workspace/b", b"");
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        let (_nonce, of) = list_asked(&rig.room);
        assert_eq!(of.0, "/workspace/a");
        assert!(rig.door.send(Message::End { reason: "gone" }).is_ok());
        held.join().unwrap();
    });
    assert!(asked.try_recv().is_err() && waiting.try_recv().is_err());
    assert_eq!(kept.owed.len(), 2);
    assert!(kept.listers.is_empty() && kept.listing.is_none());
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(wait(&asked), Err(String::from("gone")));
    assert_eq!(wait(&waiting), Err(String::from("gone")));
}

/// Before anything is launched: a page of a folder whose caller has gone
/// launches nothing, and a page to ask for is something in hand. A launch
/// that fails tells whoever still waits why.
#[test]
fn nothing_is_launched_for_a_lister_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    assert!(!kept.busy() && !kept.wanted());
    let (_broker, answer) = ask_list(&rig.door, "/workspace/a", b"");
    assert_eq!(kept.begin(), Ok(()));
    assert!(kept.busy(), "a page to ask for is something in hand");
    assert!(kept.wanted(), "a page to ask for wants a Room");
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&answer), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_list(&rig.door, "/workspace/unwanted", b"");
    let (_staying, stayed) = ask_list(&rig.door, "/workspace/wanted", b"");
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Ok(()), "one caller is still there");
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
    let left: Vec<&str> = kept
        .listers
        .iter()
        .map(|lister| lister.path.as_str())
        .collect();
    assert_eq!(left, ["/workspace/wanted"]);
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&stayed), Err(String::from("no launch")));

    let (rig, mut kept) = new_rig(limits());
    let (broker, answer) = ask_list(&rig.door, "/workspace/unwanted", b"");
    gone(&broker);
    drop(broker);
    assert_eq!(kept.begin(), Err(String::from(REQUESTER_GONE)));
    assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));

    // One asked for after a launch failed, before the session let go,
    // hears why too.
    let (rig, kept) = new_rig(limits());
    let (_late_broker, late) = ask_list(&rig.door, "/workspace/late", b"");
    kept.finish(Err(String::from("no launch")), |_| unreachable!());
    assert_eq!(wait(&late), Err(String::from("no launch")));
}

/// A caller that goes while its page waits its turn isn't read for: the
/// supervisor is asked only for the page the one still there wants.
#[test]
fn nothing_is_listed_for_a_caller_that_has_gone() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let (broker, answer) = ask_list(&rig.door, "/workspace/unwanted", b"");
        let (_staying, stayed) = ask_list(&rig.door, "/workspace/wanted", b"");
        gone(&broker);
        drop(broker);
        say_ready(&rig.room);
        let (nonce, asked) = list_asked(&rig.room);
        assert_eq!(asked, (String::from("/workspace/wanted"), Vec::new()));
        assert_eq!(wait(&answer), Err(String::from(REQUESTER_GONE)));
        let said = Say::Listed {
            nonce,
            listed: listed_of(1, &[b"a"]),
        };
        says(&rig.room, &said);
        assert_eq!(wait(&stayed), Ok(listed_of(1, &[b"a"])));
        assert!(unasked(&rig.room, SHORT), "asked for a page nobody wants");
        assert!(rig.door.send(Message::End { reason: "done" }).is_ok());
        assert_eq!(held.join().unwrap(), "done");
    });
}

/// A page of a folder asked of a session that is still being cleared is
/// refused with why, as everything else is.
#[test]
fn a_page_of_a_folder_asked_of_a_held_session_is_refused_with_why() {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, answer) = ask_list(&rig.door, "/workspace/a", b"");
    kept.wait_held("still mapped");
    assert_eq!(wait(&answer), Err(held("still mapped")));
}

#[test]
fn every_reason_no_page_of_a_folder_was_handed_back_has_its_words() {
    let words = [
        NoList::NoSuchFolder,
        NoList::Denied,
        NoList::NotAFolder,
        NoList::Link,
        NoList::Outside,
        NoList::TooMany,
        NoList::Changed,
        NoList::Failed,
    ]
    .map(no_list);
    let mut distinct = words.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), words.len());
    assert!(no_list(NoList::NoSuchFolder).contains("no such folder"));
    assert!(no_list(NoList::Denied).contains("may not read"));
    assert!(no_list(NoList::NotAFolder).contains("not a folder"));
    assert!(no_list(NoList::Link).contains("no link is followed"));
    assert!(no_list(NoList::Outside).contains("out of the workspace"));
    assert!(no_list(NoList::TooMany).contains("more than 1024 names"));
    assert!(no_list(NoList::Changed).contains("changed while it was read"));
    assert!(no_list(NoList::Failed).contains("couldn't read"));
}

/// A page of a folder starts a session when there is none, as a job does,
/// and is asked of the one there is. One that may not be asked for starts
/// none.
#[test]
fn a_listing_starts_a_session_and_the_next_uses_it() {
    let list = |sessions: &Sessions, path: &str, after: &[u8]| {
        let (_broker, requester) = UnixStream::pair().unwrap();
        sessions.list(path, after, &requester)
    };
    let (sessions, started, ended) = stand_ins();
    assert_eq!(
        list(&sessions, "/workspace/a", b""),
        Ok(stood_listed(1, "/workspace/a", b""))
    );
    assert_eq!(
        list(&sessions, "/workspace/a", b"0050"),
        Ok(stood_listed(1, "/workspace/a", b"0050"))
    );
    assert_eq!(run(&sessions, "j"), Ok(stood_in(1, "j")));
    assert_eq!(started.load(Atomic::SeqCst), 1);
    assert_eq!(ended.load(Atomic::SeqCst), 0);

    let (sessions, started, _ended) = stand_ins();
    let said = list(&sessions, "/etc", b"").unwrap_err();
    assert!(said.contains("from the workspace"), "{said}");
    let said = list(&sessions, "/workspace/a/..", b"").unwrap_err();
    assert!(said.contains("empty, . or .."), "{said}");
    let said = list(&sessions, "/workspace/a", b"a/b").unwrap_err();
    assert!(said.contains("can't be one"), "{said}");
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
    // A session that keeps ending before it answers is given up on.
    assert_eq!(
        list(&sessions, "/workspace/vanish", b""),
        Err(String::from(UNSETTLED))
    );
    let tried = started.load(Atomic::SeqCst);
    assert!((2..=ATTEMPTS).contains(&tried), "started {tried} sessions");
}

/// What the Room says of a failure reaches the agent as it is, whatever
/// it counts, and around why a session ended or is still there (#570).
#[test]
fn a_failure_in_the_rooms_words_reaches_the_agent_as_it_is() {
    let said = |reason: &str| for_the_agent(reason.to_owned());
    for what in WHATS {
        for why in [too_old(what), closed_on(what)] {
            assert_eq!(said(&why), why);
        }
    }
    let ours = [
        String::from(not_started(NotStarted::Full)),
        String::from(UNPLACED),
        no_place(NONE_FREE, 0, true),
        no_place(NONE_FREE, 0, false),
        no_place(NONE_FREE, 1, true),
        no_place(LINE_FULL, 3, false),
        String::from(LOST),
        String::from(BAD_LISTED),
        String::from(UNSETTLED),
        String::from(OVERSIZED),
        String::from(not_started(NotStarted::NoSuchProgram)),
        no_write(NoWrite::Exists),
        no_take(NoTake::Outside),
        no_list(NoList::TooMany),
        no_search(NoSearch::Refused),
        no_page(NoPage::PastEnd(0)),
        no_page(NoPage::PastEnd(48_213)),
        no_edit(NoEdit::Ambiguous {
            places: 9,
            lines: vec![3, 17, 120],
        }),
        no_edit(NoEdit::Ambiguous {
            places: 2,
            lines: vec![40],
        }),
        format!("{CLOSED}{UNHEARD}"),
        held(IDLE),
        String::from(UNSAID),
    ];
    for reason in ours {
        assert_eq!(said(&reason), reason);
    }
}

/// A failure the Room has no words for, which can name the host's paths,
/// a device or an OS error, reaches the agent as one fixed sentence, and
/// its detail is in the broker's log, escaped (#570). Around why a session
/// ended or is still there, the Room's own words stay.
#[test]
fn a_failure_without_the_rooms_words_is_said_plainly_and_logged() {
    let leaked =
        "cannot start the Room session: /var/lib/hatchling/room: Permission denied (os error 13)";
    let logged = crate::test_log::captured(|| {
        assert_eq!(for_the_agent(leaked.to_owned()), UNSAID);
        for other in [
            "the Room supervisor exited with status 49",
            "cannot remove room mapper /dev/mapper/hatchling-room-7: Device or resource busy (os error 16)",
            "spawner: cannot be reached: Broken pipe (os error 32)",
            // One of the Room's words with more after it isn't one, after a
            // number in them too.
            "the Room has no such file: /workspace/x",
            "the file's last line is line 7: /var/lib/hatchling (os error 13)",
            "the text to replace is in the file at 3 places /dev/mapper/x",
            "",
        ] {
            assert_eq!(for_the_agent(other.to_owned()), UNSAID, "{other}");
        }
        assert_eq!(
            for_the_agent(format!("{leaked}{UNHEARD}")),
            format!("{UNSAID}{UNHEARD}")
        );
        assert_eq!(for_the_agent(held(leaked)), held(UNSAID));
        assert_eq!(for_the_agent(held(LOST)), held(LOST));
    });
    assert!(logged.contains("os error 13"), "{logged}");
    let forged = "FORGED a line of the log";
    let logged = crate::test_log::captured(|| {
        assert_eq!(for_the_agent(format!("bad\n{forged}")), UNSAID);
    });
    crate::test_log::assert_no_forged_line(&logged, forged);
}

/// Says the supervisor is ready, knowing only `names`.
fn say_ready_knowing(room: &UnixStream, names: &[&str]) {
    let said = std::iter::once("ready")
        .chain(names.iter().copied())
        .collect::<Vec<_>>()
        .join(" ");
    write_frame(room, said.as_bytes()).unwrap();
}

/// Each request goes by words the Room's own are made of.
#[test]
fn each_request_says_what_it_asks_in_the_rooms_words() {
    let asked = [
        Asking::Start(job("j")),
        Asking::Stop(job("j")),
        Asking::Piece(job("j"), Stream::Stdout, End::Head),
        Asking::Page,
        Asking::Search,
        Asking::Change,
        Asking::Take,
        Asking::List,
    ];
    assert_eq!(asked.map(|asking| asking.what()), WHATS);
}

/// What a supervisor didn't name when it was ready isn't asked of it:
/// whoever asked hears that its Room image is too old to, and how to
/// update it, and what it named is still asked and answered (#967).
#[test]
fn a_request_the_supervisor_did_not_name_is_refused_by_name_and_the_rest_go_on() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready_knowing(&rig.room, &["start", "stop", "piece", "page"]);
        let (_search_broker, sought) = ask_search(&rig.door, search_for("a", "/workspace"));
        assert_eq!(wait(&sought), Err(too_old("search files")));
        let (_change_broker, changed) =
            ask_change(&rig.door, write_of("/workspace/a", b"a", false));
        assert_eq!(wait(&changed), Err(too_old("change a file")));
        let (_take_broker, took) = ask_take(&rig.door, "/workspace/a", 0);
        assert_eq!(wait(&took), Err(too_old("hand over a file")));
        let (_list_broker, listed) = ask_list(&rig.door, "/workspace", b"");
        assert_eq!(wait(&listed), Err(too_old("hand over a folder")));
        assert!(unasked(&rig.room, SHORT), "asked what it didn't name");
        let (_page_broker, paged) = ask_page(&rig.door, "/workspace/a", 1, 1);
        let (nonce, _) = page_asked(&rig.room);
        says(
            &rig.room,
            &Say::Page {
                nonce,
                page: page_of(b"a\n"),
            },
        );
        assert_eq!(wait(&paged), Ok(page_of(b"a\n")));
        let (_run_broker, ran) = ask_run(&rig.door, "known");
        starts(&rig.room, "known");
        ends(&rig.room, "known", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&ran).1).0, Ended::Exited(0));
        assert!(!held.is_finished(), "a refusal ended the session");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// A job a supervisor can't start isn't, nor a page it can't read, and
/// whoever asked hears why; a job it can't stop ends the session, and
/// the job with it.
#[test]
fn a_job_the_supervisor_did_not_name_a_part_of_is_refused_by_name() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready_knowing(&rig.room, &["search"]);
        let (_run_broker, ran) = ask_run(&rig.door, "unknown");
        assert_eq!(wait(&ran), Err(too_old("start a command")));
        let (_page_broker, paged) = ask_page(&rig.door, "/workspace/a", 1, 1);
        assert_eq!(wait(&paged), Err(too_old("read a file")));
        assert!(unasked(&rig.room, SHORT), "asked what it didn't name");
        assert!(!held.is_finished(), "a refused start ended the session");
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready_knowing(&rig.room, &["start", "piece"]);
        let (_run_broker, _ran) = ask_run(&rig.door, "unstoppable");
        starts(&rig.room, "unstoppable");
        let (_stop_broker, _stop) = ask_stop(&rig.door, "unstoppable");
        assert_eq!(seen_out(held, &rig.room), too_old("stop a command"));
    });
}

/// A supervisor that named nothing it knows and closes when asked
/// something is of an image older than the broker, and is said to be,
/// with how to update it. One that named what it knows only closed.
#[test]
fn a_supervisor_that_named_nothing_and_closed_on_a_request_is_said_to_be_older() {
    for (named, why) in [
        (false, closed_on("hand over a file")),
        (true, String::from(CLOSED)),
    ] {
        let (rig, mut kept) = new_rig(limits());
        std::thread::scope(|scope| {
            let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
            let held = scope.spawn(|| {
                kept.keep(&rig.supervisor, rig.launcher.as_fd())
                    .unwrap_err()
            });
            if named {
                write_frame(&rig.room, hatchling_core::room::readiness().as_bytes()).unwrap();
            } else {
                say_ready(&rig.room);
            }
            let (_take_broker, _took) = ask_take(&rig.door, "/workspace/a", 0);
            let _ = take_asked(&rig.room);
            gone(&rig.room);
            assert_eq!(seen_out(held, &rig.room), why, "named: {named}");
        });
    }
}

/// Only a close on what some image from before names didn't know, by a
/// supervisor that named nothing, is said to be of an older image: a
/// close on a command, one with nothing asked, one by a supervisor that
/// named what it knows, and a failed read are as they were.
#[test]
fn only_a_close_an_older_image_explains_is_said_to_be_one() {
    let (_rig, mut kept) = new_rig(limits());
    let unnamed = Known::Unnamed;
    let named = Known::read(hatchling_core::room::readiness().as_bytes()).unwrap();
    let failed = String::from("cannot read from the Room supervisor: gone");
    assert_eq!(kept.why_closed(&unnamed, String::from(CLOSED)), CLOSED);
    for (asking, why) in [
        (Asking::Page, Some("read a file")),
        (Asking::Search, Some("search files")),
        (Asking::Change, Some("change a file")),
        (Asking::Take, Some("hand over a file")),
        (Asking::List, Some("hand over a folder")),
        (Asking::Start(job("j")), None),
        (Asking::Stop(job("j")), None),
        (Asking::Piece(job("j"), Stream::Stdout, End::Head), None),
    ] {
        kept.asked = Some((String::from("n"), asking.clone(), Instant::now()));
        let closed = kept.why_closed(&unnamed, String::from(CLOSED));
        assert_eq!(
            closed,
            why.map_or_else(|| String::from(CLOSED), closed_on),
            "{asking:?}"
        );
        assert_eq!(
            kept.why_closed(&named, String::from(CLOSED)),
            CLOSED,
            "{asking:?}"
        );
        assert_eq!(
            kept.why_closed(&unnamed, failed.clone()),
            failed,
            "{asking:?}"
        );
    }
}

/// Readiness of all its bytes is readiness.
#[test]
fn readiness_of_all_its_bytes_is_taken() {
    let (rig, mut kept) = new_rig(limits());
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        let mut said = b"ready ".to_vec();
        said.resize(READINESS_BYTES, b'x');
        write_frame(&rig.room, &said).unwrap();
        assert_eq!(wait(&ask_probe(&rig.door)), Ok(()));
        drop(rig.door);
        assert_eq!(held.join().unwrap(), UNOWNED);
    });
}

/// What the owner and the model are told of an image too old for a
/// request names the image, what it can't do, and how to update it.
#[test]
fn an_older_image_is_named_with_how_to_update_it() {
    assert_eq!(
        too_old("hand over a file"),
        "this Room image is older than the broker and can't hand over a file: update it by installing Hatchling from a release"
    );
    assert_eq!(
        closed_on("read a file"),
        "the Room supervisor closed when asked to read a file: its Room image is older than the broker, and may not know how; update it by installing Hatchling from a release"
    );
}

/// Asks the session to run a script alone: the broker's end of the
/// connection it is asked on, and where its answer comes.
fn ask_script(door: &Door, name: &str) -> (UnixStream, Receiver<JobReply>) {
    let (broker, requester) = UnixStream::pair().unwrap();
    let (reply, answer) = mpsc::channel();
    let asked = Instant::now();
    let sent = door.send(Message::Script {
        run: Box::new((crate::room_job::approved_run(job(name)), ordinary())),
        script: b"print(1)\n".to_vec(),
        requester,
        asked,
        until: asked + LONG,
        reply,
    });
    assert!(sent.is_ok(), "the session had ended");
    (broker, answer)
}

/// What the owner's yes was for: this one command, in the workspace, with
/// no input, for two minutes.
#[test]
fn an_approved_script_has_one_command_and_it_is_held_to_the_ordinary_limit() {
    let run = crate::room_job::approved_run(job("s-1"));
    assert_eq!(
        run.argv,
        [
            "python3",
            "-I",
            "-B",
            "-u",
            "/workspace/skills/.approved/script.py"
        ]
    );
    let checked = crate::room_job::check(&run).unwrap();
    assert_eq!(checked.dir, "/workspace");
    assert_eq!(checked.limit, Duration::from_secs(120));
    assert!(run.stdin.is_empty(), "it is given no input");
}

/// A script that starts a session has it to itself. Its copy is laid
/// before it starts and taken out once the Room is down; a job asked for
/// meanwhile isn't started beside it, nor after it in its session, but is
/// asked for again of the next one.
#[test]
fn a_script_runs_alone_and_its_session_ends_with_it() {
    let (rig, mut kept) = new_rig(limits());
    let (_script_broker, script) = ask_script(&rig.door, "s-1");
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        starts(&rig.room, "s-1");
        assert_eq!(
            *rig.puts.lock().unwrap(),
            [InboxOp::ApprovedPut {
                script: b"print(1)\n".to_vec()
            }],
            "its copy wasn't laid before it started"
        );
        let (_chat_broker, chat) = ask_run(&rig.door, "c-1");
        assert!(unasked(&rig.room, SHORT), "a job was started beside it");
        ends(&rig.room, "s-1", Ended::Exited(0), b"out\n");
        assert_eq!(outcome(&answered(&script).1).0, Ended::Exited(0));
        seen_out(held, &rig.room);
        assert_eq!(
            chat.try_recv(),
            Err(mpsc::TryRecvError::Empty),
            "the job was answered before the Room was down"
        );
    });
    assert_eq!(rig.puts.lock().unwrap().len(), 1, "taken out too early");
    kept.settle(&mut || Ok(()));
    assert_eq!(
        rig.puts.lock().unwrap().last(),
        Some(&InboxOp::ApprovedRemove),
        "its copy stays"
    );
    assert_eq!(kept.owed.len(), 1);
    assert!(
        matches!(kept.owed.first(), Some(Owed::Again(_))),
        "the job in line isn't asked for again"
    );
}

/// The end of a script is what ends its session, at once: nothing it left
/// running is there until the session would have been idle long enough.
#[test]
fn a_scripts_session_is_over_when_the_script_is() {
    let (rig, mut kept) = new_rig(limits());
    let (_broker, script) = ask_script(&rig.door, "s-1");
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| {
            kept.keep(&rig.supervisor, rig.launcher.as_fd())
                .unwrap_err()
        });
        say_ready(&rig.room);
        starts(&rig.room, "s-1");
        ends(&rig.room, "s-1", Ended::Exited(0), b"");
        assert_eq!(outcome(&answered(&script).1).0, Ended::Exited(0));
        assert_eq!(seen_out(held, &rig.room), ALONE_OVER);
    });
}

/// A caller that waited its whole wait behind a script hears of the script,
/// and its job never starts.
#[test]
fn a_job_that_waits_out_a_script_is_told_why() {
    let (rig, mut kept) = new_rig(limits());
    let _script = ask_script(&rig.door, "s-1");
    let (_broker, chat) = ask_held(
        &rig.door,
        "c-1",
        Checked {
            wait: SHORT,
            ..ordinary()
        },
    );
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        starts(&rig.room, "s-1");
        assert_eq!(wait(&chat), Err(String::from(SCRIPT_RUNS)));
        ends(&rig.room, "s-1", Ended::Exited(0), b"");
        seen_out(held, &rig.room);
    });
    assert_eq!(
        for_the_agent(String::from(SCRIPT_RUNS)),
        SCRIPT_RUNS,
        "the agent isn't told those words"
    );
}

/// A file asked for while the script ends doesn't keep its session: what the
/// script left running goes at once, however many files are read. Each is
/// asked for again of the next session. A change that was being made may have
/// been, so its caller is told that instead.
#[test]
fn a_file_asked_for_as_a_script_ends_does_not_keep_its_session() {
    let (rig, mut kept) = new_rig(limits());
    let (_script_broker, script) = ask_script(&rig.door, "s-1");
    let asked = std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        starts(&rig.room, "s-1");
        let (page_broker, page) = ask_page(&rig.door, "/workspace/a", 1, 9);
        let _ = page_asked(&rig.room);
        let (next_broker, next) = ask_page(&rig.door, "/workspace/b", 1, 9);
        ends(&rig.room, "s-1", Ended::Exited(0), b"");
        let _ = answered(&script);
        let from = Instant::now();
        while !held.is_finished() && from.elapsed() < LONG {
            std::thread::sleep(Duration::from_millis(5));
        }
        let over = held.is_finished();
        seen_out(held, &rig.room);
        assert!(over, "a file that's read keeps the script's session");
        [(page_broker, page), (next_broker, next)]
    });
    kept.finish(Ok(()), |_| unreachable!());
    for (_broker, asked) in asked {
        assert_eq!(asked.recv(), Err(mpsc::RecvError), "it's told it failed");
    }
}

/// What a session that ended with its script owes: a change it was making is
/// told as one that may have been made, one it never began is asked for
/// again, and if no session can come after it, each hears why.
#[test]
fn a_change_asked_for_as_a_script_ends_is_told_or_asked_again() {
    for (name, down, told) in [
        ("asked again", true, Err(mpsc::RecvError)),
        ("refused", false, Ok(Err(String::from("stuck")))),
    ] {
        let (_rig, mut kept) = new_rig(limits());
        let (making, made) = mpsc::channel();
        let (never, begun) = mpsc::channel();
        let (_broker, requester) = UnixStream::pair().unwrap();
        kept.changing = Some((making, Expect::Edit { all: false }));
        kept.changers.push_back(Changer {
            change: Change::Write {
                path: String::from("/workspace/a"),
                bytes: Vec::new(),
                replace: false,
            },
            requester,
            reply: never,
        });
        kept.leave_files(ALONE_OVER);
        if down {
            kept.finish(Ok(()), |_| unreachable!());
            let answer = made.recv().unwrap();
            let unheard = answer.is_err_and(|why| why.ends_with(UNHEARD));
            assert!(unheard, "{name}: a change that may be made is told as not");
        } else {
            for owed in std::mem::take(&mut kept.owed) {
                owed.refuse("stuck");
            }
        }
        assert_eq!(begun.recv(), told, "{name}");
    }
}

/// A session that is in use goes on, and the script is told; it starts
/// nothing there.
#[test]
fn a_script_is_not_started_beside_a_job() {
    let (rig, mut kept) = new_rig(limits());
    let _chat = ask_run(&rig.door, "c-1");
    let (_broker, script) = ask_script(&rig.door, "s-1");
    let (_other, second) = ask_script(&rig.door, "s-2");
    kept.intake().unwrap();
    assert_eq!(wait(&script), Err(String::from(IN_USE)));
    assert_eq!(wait(&second), Err(String::from(IN_USE)));
    assert!(kept.alone.is_none(), "the session was taken for the script");
    assert!(!kept.flights.contains_key(&job("s-1")), "it has a place");
}

/// Two scripts never share a Room either.
#[test]
fn a_script_is_not_started_beside_a_script() {
    let (rig, mut kept) = new_rig(limits());
    let _first = ask_script(&rig.door, "s-1");
    let (_broker, second) = ask_script(&rig.door, "s-2");
    kept.intake().unwrap();
    assert_eq!(wait(&second), Err(String::from(IN_USE)));
    assert!(
        kept.flights.contains_key(&job("s-1")),
        "the first was let go"
    );
}

/// An idle session ends for a script, which is asked for again of the next
/// one: a fresh Room, with nothing left in it.
#[test]
fn an_idle_session_makes_way_for_a_script() {
    let (rig, mut kept) = new_rig(limits());
    let (_first_broker, first) = ask_run(&rig.door, "c-1");
    let mut script = None;
    std::thread::scope(|scope| {
        let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
        let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
        say_ready(&rig.room);
        serves(&rig.room, "c-1", 0, b"");
        let _ = answered(&first);
        script = Some(ask_script(&rig.door, "s-1"));
        seen_out(held, &rig.room);
    });
    let (_broker, answer) = script.unwrap();
    assert_eq!(answer.try_recv(), Err(mpsc::TryRecvError::Empty));
    kept.finish(Ok(()), |_| unreachable!());
    assert_eq!(
        answer.try_recv(),
        Err(mpsc::TryRecvError::Disconnected),
        "the script isn't asked for again"
    );
    assert!(rig.puts.lock().unwrap().is_empty(), "laid in the old Room");
}

/// A copy the disk has no room for starts nothing, and is told as that.
/// Any other failure is told without its detail.
#[test]
fn a_script_whose_copy_cannot_be_laid_is_not_started() {
    for (failure, told) in [
        (hatchling_sys::room_skills::DISK_FULL, NO_COPY_FULL),
        ("/var/lib/hatchling/room: Input/output error", NO_COPY),
    ] {
        let (rig, kept) = new_rig(limits());
        let refuse: Put = Box::new(move |_| Err(String::from(failure)));
        let mut kept = Kept {
            inbox: refuse,
            ..kept
        };
        let (_broker, script) = ask_script(&rig.door, "s-1");
        std::thread::scope(|scope| {
            let _closed = ClosedAtEnd(rig.room.try_clone().unwrap());
            let held = scope.spawn(|| kept.hold(&rig.supervisor, rig.launcher.as_fd()));
            say_ready(&rig.room);
            assert_eq!(wait(&script), Err(String::from(told)));
            seen_out(held, &rig.room);
        });
        assert!(
            opened(&rig.ledger).get(&job("s-1")).is_none(),
            "it is kept as a job that ran"
        );
    }
}

/// Through the sessions: the script's bytes, how long it's waited for and
/// the one command reach a session started for it.
#[test]
fn a_script_reaches_a_session_whole() {
    let (sessions, started, _ended) = stand_ins();
    let (_broker, requester) = UnixStream::pair().unwrap();
    assert_eq!(
        sessions.script(&job("s-1"), b"print(1)\n", &requester),
        Err(String::from(
            "session 1 given s-1 of 9 bytes, waited for 10 minutes, for python3 -I -B -u /workspace/skills/.approved/script.py"
        ))
    );
    assert_eq!(started.load(Atomic::SeqCst), 1);
}

/// Whoever asks, a script that Python would read as something else than it
/// shows starts no session.
#[test]
fn a_script_that_is_not_what_it_shows_starts_no_session() {
    let (sessions, started, _ended) = stand_ins();
    let (_broker, requester) = UnixStream::pair().unwrap();
    for (name, script) in [
        ("another encoding", "# coding: utf-7\n# +AAo-print(1)\n"),
        ("another line end", "# one\rprint(1)\n"),
        ("nothing", ""),
    ] {
        let refused = sessions.script(&job("s-1"), script.as_bytes(), &requester);
        assert!(
            refused.is_err_and(|why| why.starts_with("nothing ran: ")),
            "{name}"
        );
    }
    assert_eq!(started.load(Atomic::SeqCst), 0, "a session was started");
}
