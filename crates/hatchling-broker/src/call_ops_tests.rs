use super::*;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use hatchling_core::ui::{CallState, HeardWords};

/// A machine whose cells have no cgroup has no calls, and Hatchling starts: a
/// speech cell is never started unbounded, and never stops the rest. A setting
/// that's wrong is still refused.
#[test]
fn without_a_cgroup_there_are_no_calls_and_no_error() {
    let of = |cgroup: Option<&'static str>, program: Option<&'static str>| {
        launcher(PathBuf::from("/spawner"), &move |key| match key {
            "HATCHLING_SPEECH" => program.map(str::to_owned),
            "HATCHLING_CELL_CGROUP" => cgroup.map(str::to_owned),
            _ => None,
        })
        .map(|found| found.is_some())
    };
    let program = Some("/usr/local/bin/hatchling-speech");
    assert!(!of(None, program).unwrap());
    assert!(!of(Some("/nonexistent/cgroup"), None).unwrap());
    of(Some("/nonexistent/cgroup"), program).unwrap_err();
    of(None, Some("bin/hatchling-speech")).unwrap_err();
}

/// A setting that's wrong stops the start of the broker, which goes by its own
/// environment.
#[test]
fn a_wrong_setting_in_the_environment_is_refused() {
    let name = "call_ops::tests::a_wrong_setting_in_the_environment_is_refused";
    let wrong = "bin/hatchling-speech";
    if std::env::var("HATCHLING_SPEECH").is_ok_and(|program| program == wrong) {
        configure_from_env(PathBuf::from("/spawner")).unwrap_err();
    } else {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        let ended = again
            .args([name, "--exact"])
            .env("HATCHLING_SPEECH", wrong)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert!(ended.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
    }
}

/// This computer has a voice when its models are all there, and says how much
/// memory is free.
#[test]
fn what_this_computer_has_is_looked_at() {
    let dir = std::env::temp_dir().join(format!("hatchling-has-voice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let launcher = SpeechLauncher::new(
        PathBuf::from("/nonexistent/hatchling-broker"),
        PathBuf::from("/bin/true"),
        dir.clone(),
        CellIds::Own,
        PathBuf::from("/nonexistent-group"),
    );
    assert!(!launcher.has_voice());
    // As long as they should be, with nothing in them.
    for model in &crate::speech_files::MODELS {
        let file = std::fs::File::create(dir.join(model.name)).unwrap();
        file.set_len(model.size).unwrap();
    }
    assert!(launcher.has_voice());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(launcher.free().is_some_and(|free| free > 1_048_576));
}

/// A speaker that fails at all it's asked, each with a word of its own.
struct Broken;

impl Speaks for Broken {
    fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        Err(String::from("ready"))
    }

    fn say(&mut self, _answer: &str) -> Result<(), String> {
        Err(String::from("say"))
    }

    fn stop(&mut self) -> Result<(), String> {
        Err(String::from("stop"))
    }

    fn next(&mut self) -> Result<Option<Spoken>, String> {
        Err(String::from("next"))
    }
}

/// A speaker in a box is the one that's in it.
#[test]
fn a_boxed_speaker_says_what_its_own_does() {
    let mut boxed: Box<dyn Speaks> = Box::new(Broken);
    let failed = [
        Speaks::ready(&mut boxed, Duration::ZERO).unwrap_err(),
        Speaks::say(&mut boxed, "hi").unwrap_err(),
        Speaks::stop(&mut boxed).unwrap_err(),
        Speaks::next(&mut boxed).unwrap_err(),
    ];
    assert_eq!(failed, ["ready", "say", "stop", "next"]);
}

/// What a test's cells are, and what was asked for.
struct Made {
    voice: bool,
    free: Option<u64>,
    fails: bool,
    started: Arc<Mutex<Vec<String>>>,
}

struct Listener;

impl Listens for Listener {
    fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        Ok(true)
    }

    fn hear(&mut self, _sound: &[u8], _over: &AtomicBool) -> Result<Option<Heard>, String> {
        Ok(Some(Heard::Words(String::from("hello"))))
    }
}

struct Speaker;

impl Speaks for Speaker {
    fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        Ok(true)
    }

    fn say(&mut self, _answer: &str) -> Result<(), String> {
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Spoken>, String> {
        Ok(None)
    }
}

impl MakesCells for Made {
    fn has_voice(&self) -> bool {
        self.voice
    }

    fn free(&self) -> Option<u64> {
        self.free
    }

    fn start(&self, voice: &str) -> Result<Cells, String> {
        if self.fails {
            return Err(String::from("no cell"));
        }
        self.started.lock().unwrap().push(voice.to_owned());
        Ok(Cells {
            listener: Box::new(Listener),
            speaker: Box::new(Speaker),
        })
    }
}

/// A broker's calls on cells that start, and the voices they started in.
fn calls(change: impl FnOnce(&mut Made)) -> (&'static Calls, Arc<Mutex<Vec<String>>>) {
    let started = Arc::new(Mutex::new(Vec::new()));
    let mut made = Made {
        voice: true,
        free: Some(3_221_225_472),
        fails: false,
        started: Arc::clone(&started),
    };
    change(&mut made);
    (Box::leak(Box::new(Calls::new(Box::new(made)))), started)
}

impl Calls {
    /// Calls that start, and hear and say nothing to speak of.
    pub(crate) fn that_start() -> &'static Self {
        calls(|_| {}).0
    }
}

/// A chat whose events are numbered from 8.
#[derive(Default)]
struct Room {
    paused: Cell<bool>,
    looks: Cell<u32>,
    came: RefCell<VecDeque<Came>>,
    marks: RefCell<Vec<Option<u64>>>,
    sent: Vec<String>,
}

impl Chat for Room {
    fn paused(&self) -> bool {
        self.looks.set(self.looks.get() + 1);
        self.paused.get()
    }

    fn last(&self) -> Option<u64> {
        Some(7)
    }

    fn came(&self, mark: Option<u64>) -> (Option<u64>, Vec<Came>) {
        self.marks.borrow_mut().push(mark);
        let came: Vec<Came> = self.came.borrow_mut().drain(..).collect();
        (mark.map(|mark| mark + 1), came)
    }

    fn send(&mut self, words: &str) -> bool {
        self.sent.push(words.to_owned());
        true
    }
}

fn starts(voice: Option<&str>) -> UiAction {
    UiAction::StartCall {
        chat_id: String::from("main"),
        voice: voice.map(String::from),
    }
}

fn piece(call_id: &str, seq: u32, data: &str) -> UiAction {
    UiAction::CallSound {
        call_id: call_id.to_owned(),
        seq,
        data: data.to_owned(),
    }
}

const fn not(reason: CallRefusal) -> UiActionResult {
    UiActionResult::CallRefused { reason }
}

/// A call on `calls`, and its id.
fn on(calls: &'static Calls, room: &mut Room, now: Instant) -> (Calling, String) {
    let mut calling = Calling::default().on(Some(calls));
    let id = match calling.act(&starts(None), room, now) {
        Some(UiActionResult::CallStarted { call_id }) => call_id,
        other => unreachable!("{other:?}"),
    };
    (calling, id)
}

/// The words of updates of `calling`'s, as its states and what was heard.
fn states(calling: &mut Calling) -> Vec<CallUpdate> {
    calling
        .take_news()
        .into_iter()
        .map(|(_, update)| update)
        .collect()
}

const fn state(now: CallState) -> CallUpdate {
    CallUpdate::State { now }
}

/// Of a call, a log would have whether it's on.
#[test]
fn a_log_would_have_whether_a_call_is_on() {
    let calls = Calls::that_start();
    assert_eq!(format!("{calls:?}"), "Calls { on: false, .. }");
    assert_eq!(
        format!("{:?}", Calling::default()),
        "Calling { on: false, .. }"
    );
    let (calling, _) = on(calls, &mut Room::default(), Instant::now());
    assert_eq!(format!("{calling:?}"), "Calling { on: true, .. }");
    assert_eq!(format!("{calls:?}"), "Calls { on: true, .. }");
    let pair = calls.cells.start("harper").unwrap();
    assert_eq!(format!("{pair:?}"), "Cells { .. }");
}

/// A broker that can't speak has no calls, and nothing else is its business.
#[test]
fn a_broker_without_a_voice_has_no_calls() {
    let mut calling = Calling::default();
    let mut room = Room::default();
    let now = Instant::now();
    assert_eq!(calling.act(&starts(None), &mut room, now), None);
    assert_eq!(
        calling.act(&piece("call-1", 0, ""), &mut room, now),
        Some(not(CallRefusal::UnknownCall))
    );
    assert_eq!(calling.act(&UiAction::ListInbox {}, &mut room, now), None);
}

/// A call starts in the voice asked for, or the one Hatchling has of its own.
#[test]
fn a_call_is_in_the_voice_asked_for() {
    let now = Instant::now();
    for (asked, voice) in [(None, "harper"), (Some("miles"), "miles")] {
        let (calls, started) = calls(|_| {});
        let mut calling = Calling::default().on(Some(calls));
        let done = calling.act(&starts(asked), &mut Room::default(), now);
        assert!(
            matches!(&done, Some(UiActionResult::CallStarted { call_id }) if call_id.starts_with("call-")),
            "{done:?}"
        );
        assert_eq!(*started.lock().unwrap(), [voice]);
    }
    assert!(voices().any(|voice| voice == DEFAULT_VOICE));
}

/// Each reason a call can't start is said, and leaves the way free for one
/// that can.
#[test]
fn a_call_that_cant_start_says_why() {
    let now = Instant::now();
    let tried = |calls, voice| {
        Calling::default()
            .on(Some(calls))
            .act(&starts(voice), &mut Room::default(), now)
    };
    let (none, _) = calls(|made| made.voice = false);
    assert_eq!(tried(none, None), Some(not(CallRefusal::NoVoice)));
    assert_eq!(
        tried(none, None),
        Some(not(CallRefusal::NoVoice)),
        "not busy"
    );
    let (full, _) = calls(|made| made.free = Some(3_221_225_471));
    assert_eq!(tried(full, None), Some(not(CallRefusal::NoRoom)));
    let (broken, _) = calls(|made| made.fails = true);
    assert_eq!(tried(broken, None), Some(not(CallRefusal::Failed)));
    let (well, started) = calls(|made| made.free = None);
    for other in ["", "Harper", "../harper", "nobody"] {
        assert_eq!(
            tried(well, Some(other)),
            Some(not(CallRefusal::UnknownVoice))
        );
    }
    let mut paused = Room::default();
    paused.paused.set(true);
    assert_eq!(
        Calling::default()
            .on(Some(well))
            .act(&starts(None), &mut paused, now),
        Some(not(CallRefusal::Paused))
    );
    assert_eq!(*started.lock().unwrap(), [""; 0]);
    assert!(matches!(
        tried(well, None),
        Some(UiActionResult::CallStarted { .. })
    ));
}

/// One call at a time, until it ends, whichever way it does.
#[test]
fn one_call_is_on_at_a_time() {
    let now = Instant::now();
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut first, id) = on(calls, &mut room, now);
    let mut second = Calling::default().on(Some(calls));
    assert_eq!(
        second.act(&starts(None), &mut room, now),
        Some(not(CallRefusal::Busy))
    );
    assert_eq!(
        first.act(&starts(None), &mut room, now),
        Some(not(CallRefusal::Busy)),
        "nor a second of its own"
    );
    let end = UiAction::EndCall {
        call_id: id.clone(),
    };
    assert_eq!(
        second.act(&end, &mut room, now),
        Some(not(CallRefusal::UnknownCall))
    );
    assert_eq!(
        first.act(&end, &mut room, now),
        Some(UiActionResult::CallTaken { call_id: id })
    );
    assert_eq!(
        first.act(&end, &mut room, now),
        Some(not(CallRefusal::UnknownCall))
    );
    let (second, _) = on(calls, &mut room, now);
    drop(second);
    let (mut third, _) = on(calls, &mut room, now);
    third.hang_up(now);
    on(calls, &mut room, now);
}

/// What the page is told is of its call, and its end is kept by its length.
#[test]
fn a_call_is_told_of_and_kept_by_its_length() {
    let began = Instant::now();
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut calling, id) = on(calls, &mut room, began);
    calling.act(&piece(&id, 0, "AAA="), &mut room, began);
    let news = calling.take_news();
    assert_eq!(news.len(), 1);
    assert!(news.iter().all(|(call_id, _)| *call_id == id));
    assert_eq!(calling.take_news(), []);
    assert_eq!(calling.take_ended(), None);
    calling.hang_up(began + Duration::from_millis(61_900));
    let why = CallOver::Ended;
    assert_eq!(states(&mut calling), [state(CallState::Over { why })]);
    assert_eq!(
        calling.take_ended(),
        Some(SubagentEvent::Called { seconds: 61 })
    );
    assert_eq!(calling.take_ended(), None, "once");
    calling.hang_up(began);
    assert_eq!(calling.take_ended(), None, "it's over");
}

/// Sound out of its order, too long or not sound at all isn't taken, and what
/// follows is.
#[test]
fn sound_out_of_step_is_refused_and_the_next_is_taken() {
    let now = Instant::now();
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut calling, id) = on(calls, &mut room, now);
    let whole = "AAAA".repeat(10_922) + "AAA=";
    let long = "AAAA".repeat(10_923);
    let ok = Some(UiActionResult::CallTaken {
        call_id: id.clone(),
    });
    let bad = Some(not(CallRefusal::OutOfStep));
    for (seq, data, expected) in [
        (0, "AAA=", &ok),
        (0, "AAA=", &bad),
        (1, whole.as_str(), &ok),
        (2, long.as_str(), &bad),
        (3, "not sound", &bad),
        (4, "", &ok),
        (9, "AAA=", &bad),
        (10, "AAA=", &ok),
        (9, "AAA=", &bad),
        (11, "AAA=", &ok),
    ] {
        let done = calling.act(&piece(&id, seq, data), &mut room, now);
        assert_eq!(&done, expected, "{seq} {}", data.len());
    }
    assert_eq!(
        calling.act(&piece("call-other", 12, ""), &mut room, now),
        Some(not(CallRefusal::UnknownCall))
    );
}

/// What's said is sent in the chat, and what came before the call isn't part
/// of it.
#[test]
fn whats_said_is_sent_in_the_chat() {
    let mut now = Instant::now() + Duration::from_secs(100);
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut calling, id) = on(calls, &mut room, now);
    let loud = {
        use base64::Engine as _;
        let pair = [3000_i16.to_le_bytes(), (-3000_i16).to_le_bytes()].concat();
        base64::engine::general_purpose::STANDARD.encode(pair.repeat(800))
    };
    let quiet = "AAAA".repeat(1066) + "AAA=";
    let mut seq = 0;
    // `data` a number of times, and then until the page has been told `news`:
    // the listener has its own time.
    let mut sounds = |room: &mut Room, data: &str, many: u32, news: Option<&CallUpdate>| {
        let mut told = Vec::new();
        for sent in 0..5_000 {
            if sent >= many && news.is_none_or(|news| told.contains(news)) {
                break;
            }
            now += Duration::from_millis(100);
            calling.act(&piece(&id, seq, data), room, now);
            seq += 1;
            told.extend(states(&mut calling));
            std::thread::sleep(Duration::from_millis(1));
        }
        told
    };
    let listening = state(CallState::Listening);
    sounds(&mut room, &quiet, 1, Some(&listening));
    sounds(&mut room, &quiet, 10, None);
    sounds(&mut room, &loud, 10, None);
    let hello = CallUpdate::Heard {
        words: String::from("hello"),
        became: HeardWords::Sent,
    };
    let told = sounds(&mut room, &quiet, 1, Some(&hello));
    assert!(told.contains(&hello));
    assert_eq!(room.sent, ["hello"]);
    let marks = room.marks.borrow();
    assert_eq!(marks.get(..3), Some(&[Some(7), Some(8), Some(9)][..]));
}

/// Hatchling paused, the call is over within a second, whatever the page sends,
/// and each piece of sound isn't a look at it.
#[test]
fn a_pause_ends_the_call() {
    let now = Instant::now();
    let at = |tenths: u32| now + Duration::from_millis(100) * tenths;
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut calling, id) = on(calls, &mut room, now);
    for seq in 0..=10 {
        calling.act(&piece(&id, seq, ""), &mut room, at(seq));
    }
    assert_eq!(room.looks.get(), 2, "as it starts, then once a second");
    room.paused.set(true);
    for seq in 11..20 {
        calling.act(&piece(&id, seq, ""), &mut room, at(seq));
    }
    assert!(calling.is_on());
    calling.take_news();
    // One that's out of step is as good as any other.
    calling.act(&piece(&id, 5, ""), &mut room, at(20));
    assert!(!calling.is_on());
    let why = CallOver::Paused;
    assert_eq!(states(&mut calling), [state(CallState::Over { why })]);
    assert_eq!(
        calling.take_ended(),
        Some(SubagentEvent::Called { seconds: 2 })
    );
    on(calls, &mut Room::default(), now);
}

/// Told to stop speaking, the page is hushed, and the call goes on.
#[test]
fn stopping_goes_to_the_call_that_is_on() {
    let now = Instant::now();
    let (calls, _) = calls(|_| {});
    let mut room = Room::default();
    let (mut calling, id) = on(calls, &mut room, now);
    let mut seq = 0;
    while !states(&mut calling).contains(&state(CallState::Listening)) {
        calling.act(&piece(&id, seq, ""), &mut room, now);
        seq += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    room.came
        .borrow_mut()
        .push_back(Came::Answer(String::from("Yes.")));
    calling.act(&piece(&id, seq, ""), &mut room, now);
    assert_eq!(states(&mut calling), [state(CallState::Speaking)]);
    let stop = |call_id: &str| UiAction::StopSpeaking {
        call_id: call_id.to_owned(),
    };
    assert_eq!(
        calling.act(&stop("call-other"), &mut room, now),
        Some(not(CallRefusal::UnknownCall))
    );
    assert_eq!(states(&mut calling), []);
    assert!(calling.act(&stop(&id), &mut room, now).is_some());
    assert_eq!(states(&mut calling), [CallUpdate::Hush]);
}
