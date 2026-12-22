use super::*;

use std::sync::Arc;

/// Far longer than any wait here takes, but the one that's meant to run out.
const SOON: Duration = Duration::from_secs(20);

/// What's heard, nobody having stopped waiting for it.
fn hears(talk: &mut Talk, sound: &[u8], wait: Duration) -> Result<Heard, String> {
    talk.hear_until(sound, wait, &AtomicBool::new(false))
        .and_then(whole)
}

/// A conversation, and the cell's ends of it: what it's asked, and what it
/// says.
fn talk() -> (Talk, File, File) {
    let (asked, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let talk = Talk::over(File::from(to), File::from(from));
    (talk, File::from(asked), File::from(said))
}

/// One that's ready, whose cell answers each recording with the next of
/// `answers`, then ends; and the recordings it was asked.
fn answering(answers: Vec<Vec<u8>>) -> (Talk, std::thread::JoinHandle<Vec<Vec<u8>>>) {
    let (mut talk, mut asked, mut said) = talk();
    write(&mut said, b"").unwrap();
    assert_eq!(talk.ready(SOON), Ok(true));
    let cell = std::thread::spawn(move || {
        let mut sounds = Vec::new();
        for answer in answers {
            let Ok(Some(sound)) = read(&mut asked, MOST) else {
                break;
            };
            sounds.push(sound);
            if write(&mut said, &answer).is_err() {
                break;
            }
        }
        sounds
    });
    (talk, cell)
}

#[test]
fn each_recording_gets_its_own_answer() {
    let (mut talk, cell) = answering(vec![
        b"\0hello there".to_vec(),
        b"\0".to_vec(),
        b"\x01too quiet".to_vec(),
    ]);
    let mut hear = |sound: &[u8]| hears(&mut talk, sound, SOON);
    assert_eq!(hear(b"one!"), Ok(Heard::Words(String::from("hello there"))));
    assert_eq!(hear(b"two!"), Ok(Heard::Words(String::new())));
    assert_eq!(hear(b"sixth!"), Ok(Heard::Not(String::from("too quiet"))));
    assert!(!talk.over);
    assert_eq!(
        cell.join().unwrap(),
        [b"one!".to_vec(), b"two!".to_vec(), b"sixth!".to_vec()]
    );
}

#[test]
fn one_that_isnt_ready_says_so_and_goes_on() {
    let (mut talk, _asked, mut said) = talk();
    assert_eq!(talk.ready(Duration::ZERO), Ok(false));
    let why = hears(&mut talk, b"hi", SOON).unwrap_err();
    assert!(why.contains("isn't ready"), "{why}");
    assert!(!talk.over);
    write(&mut said, b"").unwrap();
    assert_eq!(talk.ready(SOON), Ok(true));
    // Once it is, nothing more is waited for.
    assert_eq!(talk.ready(Duration::ZERO), Ok(true));
}

#[test]
fn one_that_ends_before_its_ready_is_over() {
    let (mut talk, asked, said) = talk();
    drop((asked, said));
    let why = talk.ready(SOON).unwrap_err();
    assert!(why.contains("the listener ended"), "{why}");
    assert!(talk.over);
    for again in [talk.ready(SOON).err(), hears(&mut talk, b"hi", SOON).err()] {
        assert_eq!(again.as_deref(), Some("the listener has ended"));
    }
}

/// Nothing of the broker's is kept for a cell that's gone, though the listener
/// is still held.
#[test]
fn one_that_ends_has_its_input_closed() {
    let (mut talk, mut asked, said) = talk();
    drop(said);
    talk.ready(SOON).unwrap_err();
    // In a thread: a read of one that's kept open waits for good.
    let (closed, is_closed) = mpsc::channel();
    std::thread::spawn(move || closed.send(read(&mut asked, MOST).is_ok_and(|it| it.is_none())));
    assert_eq!(is_closed.recv_timeout(SOON), Ok(true), "never closed");
    assert!(talk.over);
}

#[test]
fn it_says_nothing_before_its_ready() {
    let (mut talk, _asked, mut said) = talk();
    write(&mut said, b"hello").unwrap();
    let why = talk.ready(SOON).unwrap_err();
    assert!(why.contains("5 bytes, and 0"), "{why}");
}

#[test]
fn what_isnt_a_recording_is_never_sent() {
    let (mut talk, cell) = answering(vec![b"\0heard".to_vec()]);
    for sound in [&b""[..], b"odd", &vec![0; MOST + 2]] {
        let why = hears(&mut talk, sound, SOON).unwrap_err();
        assert!(why.ends_with("isn't a recording"), "{why}");
        assert!(!talk.over);
    }
    let longest = vec![7; MOST];
    assert_eq!(
        hears(&mut talk, &longest, SOON),
        Ok(Heard::Words(String::from("heard")))
    );
    assert_eq!(cell.join().unwrap(), [longest]);
}

/// After a wait that ran out, an answer that comes late isn't taken for the
/// next recording's.
#[test]
fn one_that_doesnt_answer_in_time_is_over() {
    let (mut talk, mut asked, mut said) = talk();
    write(&mut said, b"").unwrap();
    assert_eq!(talk.ready(SOON), Ok(true));
    // Less than a second of sound counts as one, and has twice that to be
    // heard in, beside the wait given.
    let began = Instant::now();
    let why = hears(&mut talk, b"hi", Duration::ZERO).unwrap_err();
    assert_eq!(why, "the listener didn't answer in 2 s");
    assert!(began.elapsed() >= Duration::from_secs(2));
    assert!(talk.over);
    assert_eq!(read(&mut asked, MOST).unwrap().unwrap(), b"hi");
    write(&mut said, b"\0late").unwrap();
    assert_eq!(
        hears(&mut talk, b"again!", SOON).unwrap_err(),
        "the listener has ended"
    );
}

#[test]
fn an_answer_that_isnt_one_ends_it() {
    for (answer, why) in [
        (b"".to_vec(), "is empty"),
        (b"\0\xff\xfe".to_vec(), "isn't text"),
        (b"\x02hello".to_vec(), "of no kind known"),
        (vec![b'x'; 385], "385 bytes, and 384"),
    ] {
        let (mut talk, cell) = answering(vec![answer]);
        let said = hears(&mut talk, b"hi", SOON).unwrap_err();
        assert!(said.contains(why), "{said}");
        assert!(talk.over, "{why}");
        cell.join().unwrap();
    }
}

#[test]
fn an_answer_may_be_as_long_as_the_sound_allows() {
    assert_eq!(length(2), Duration::from_secs(1));
    assert_eq!(length(MOST), Duration::from_secs(60));
    let answer = vec![b' '; 384];
    let (mut talk, cell) = answering(vec![[&b"\0"[..], &vec![b'x'; 383]].concat(), answer]);
    assert_eq!(
        hears(&mut talk, b"hi", SOON),
        Ok(Heard::Words(String::from_utf8(vec![b'x'; 383]).unwrap()))
    );
    drop(talk);
    drop(cell);
}

/// What's shown is what was heard: nothing in it starts a line of its own, and
/// nothing in it can't be seen.
#[test]
fn words_are_one_line_with_nothing_hidden() {
    assert_eq!(
        heard("\0 delete\u{200B} it\u{202E}\nnow\u{E0041}\u{7} ".as_bytes()),
        Ok(Heard::Words(String::from("delete it now")))
    );
    assert_eq!(heard(b"\x01a\nb"), Ok(Heard::Not(String::from("a b"))));
}

#[test]
fn it_has_half_the_processors_and_eight_at_most() {
    for (processors, millis) in [
        (0, 1000),
        (1, 1000),
        (2, 1000),
        (3, 2000),
        (12, 6000),
        (16, 8000),
        (64, 8000),
    ] {
        let limits = limits_on(processors, false);
        assert_eq!(limits.cpu_millis, Some(millis), "{processors}");
    }
    for (processors, millis) in [(1, 1000), (6, 3000), (8, 4000), (64, 4000)] {
        let limits = limits_on(processors, true);
        assert_eq!(limits.cpu_millis, Some(millis), "{processors}, speaking");
    }
    for (voice, memory) in [
        (None, 2_684_354_560),
        (Some(String::from("harper")), 1_073_741_824),
    ] {
        let part = SpeechPart {
            models: PathBuf::from("/models"),
            voice,
        };
        let limits = speech_limits(&part);
        assert_eq!(limits.memory, Some(memory));
        assert_eq!(limits.processes, Some(32));
        assert_eq!(limits.open_files, Some(64));
        assert!(limits.cpu_millis.is_some());
    }
}

#[test]
fn the_program_is_the_one_named_by_a_whole_path() {
    let named = |path: &'static str| {
        speech_program(move |key| (key == "HATCHLING_SPEECH").then(|| String::from(path)))
    };
    assert_eq!(speech_program(|_| None).unwrap(), None);
    for empty in ["", "  "] {
        assert_eq!(named(empty).unwrap(), None);
    }
    assert_eq!(
        named(" /usr/local/bin/hatchling-speech ").unwrap(),
        Some(PathBuf::from("/usr/local/bin/hatchling-speech"))
    );
    let why = named("hatchling-speech").unwrap_err().to_string();
    assert!(
        why.contains("HATCHLING_SPEECH") && why.contains("absolute"),
        "{why}"
    );
    assert_eq!(models(), Path::new("/usr/local/share/hatchling/speech"));
}

/// A cell that isn't a speech cell isn't started by this helper.
#[test]
fn the_helper_starts_speech_cells_only() {
    let refusal = |spec: Option<&str>| run_helper(spec).unwrap_err().to_string();
    assert!(refusal(None).contains(SPEECH_CELL_SUBCOMMAND));
    let dir = std::env::temp_dir().join(format!("hatchling-speech-spec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (config, why) in [
        (String::from("{}"), "not a cell config"),
        (
            serde_json::to_string(&CellConfig::skill("not-speech").unwrap()).unwrap(),
            "speech cells only",
        ),
    ] {
        let [_, spec] = crate::run_launcher::spec_args("", &dir, &config).unwrap();
        let said = refusal(spec.to_str());
        assert!(said.contains(why), "{said}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// What can't be started is listed no more.
#[test]
fn a_speech_cell_without_its_group_is_never_started() {
    let launcher = SpeechLauncher::new(
        PathBuf::from("/nonexistent/hatchling-broker"),
        PathBuf::from("/bin/true"),
        PathBuf::from("/usr"),
        CellIds::Own,
        PathBuf::from("/nonexistent-group"),
    );
    for refused in [
        launcher.listen("speech-no-group").unwrap_err(),
        launcher.speak("speech-no-group", "harper").unwrap_err(),
    ] {
        assert!(refused.contains("HATCHLING_CELL_CGROUP"), "{refused}");
    }
    let listed = crate::machine::cells()
        .iter()
        .any(|cell| cell.cell_id == "speech-no-group");
    assert!(!listed);
}

#[test]
fn the_words_heard_arent_in_what_a_log_would_have() {
    let heard = format!("{:?}", Heard::Words(String::from("my secret")));
    assert_eq!(heard, "Words(9 bytes)");
    assert_eq!(
        format!("{:?}", Heard::Not(String::from("too quiet"))),
        "Not(\"too quiet\")"
    );
}

/// A listener whose cell is [`Held::shell`]'s.
fn shell(script: &str, group: &Path) -> ListenerCell {
    let (to, from, held) = Held::shell(script, group);
    ListenerCell {
        talk: Talk::over(to, from),
        held,
    }
}

impl ListenerCell {
    /// A listener whose cell is `/bin/sh -c script`.
    pub(crate) fn shell(script: &str) -> Self {
        shell(script, Path::new("/nonexistent-group"))
    }
}

impl Held {
    /// A cell that's `/bin/sh -c script`, with the kernel's count of programs
    /// stopped for want of memory read under `group`: its input, its output and the
    /// rest.
    pub(crate) fn shell(script: &str, group: &Path) -> (File, File, Self) {
        let (their_in, to) = hatchling_sys::pipe().unwrap();
        let (from, their_out) = hatchling_sys::pipe().unwrap();
        let (errors, their_err) = hatchling_sys::pipe().unwrap();
        let started = std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(their_in)
            .stdout(their_out)
            .stderr(their_err)
            .spawn()
            .unwrap();
        let process = hatchling_isolation::IsolationBackend::supervise(
            &hatchling_isolation::platform(),
            started,
        )
        .unwrap();
        let held = Self {
            kills: MemoryKills::now(Some(group.to_path_buf())),
            helper: Helper::of(crate::cell::Process::Local(process), File::from(errors)),
            _group: None,
            _running: crate::machine::Running::start(
                "speech-shell",
                CellKind::Listening,
                &CellLimits::default(),
            ),
            _run_dir: RunDir::create().unwrap(),
        };
        (File::from(to), File::from(from), held)
    }
}

/// Says it's ready, answers one recording of two bytes with "hi", and ends at
/// the next, saying why.
const ONE_THEN_GONE: &str = "printf '\\0\\0\\0\\0'; head -c 6 > /dev/null; \
     printf '\\3\\0\\0\\0\\0hi'; head -c 6 > /dev/null; echo its own words >&2; exit 3";

/// The count is every cell's. One that went up before this cell last answered
/// was for another, and isn't why this one ended. What it said as it ended isn't
/// kept: it had heard the owner.
#[test]
fn one_that_ends_says_why_and_is_blamed_on_memory_only_when_it_was() {
    let group = std::env::temp_dir().join(format!("hatchling-heard-{}", std::process::id()));
    let cells = hatchling_sys::cgroup::together(&group);
    for (before, during, after, memory) in [
        (1, 1, 1, false),
        (0, 1, 1, false),
        (0, 0, 1, true),
        (1, 2, 3, true),
    ] {
        let _ = std::fs::remove_dir_all(&group);
        std::fs::create_dir_all(&cells).unwrap();
        let count = |kills: u32| {
            std::fs::write(cells.join("memory.events"), format!("oom_kill {kills}\n")).unwrap();
        };
        let mut cell = shell(ONE_THEN_GONE, &group);
        count(before);
        assert_eq!(cell.ready(SOON), Ok(true));
        count(during);
        assert_eq!(
            cell.hear(b"yo"),
            Ok(Heard::Words(String::from("hi"))),
            "{before} {during} {after}"
        );
        assert!(!cell.over());
        count(after);
        let why = cell.hear(b"yo").unwrap_err();
        assert!(why.contains("the listener ended"), "{why}");
        assert!(
            !why.contains("its own words"),
            "they could be the owner's: {why}"
        );
        assert_eq!(why.contains("ran out of memory"), memory, "{why}");
        assert!(cell.over());
    }
    // One that ends before it has answered anything.
    count_then_end(&group, &cells);
    std::fs::remove_dir_all(group).unwrap();
}

/// Another cell was stopped for want of memory before this was ready, which
/// then ended of itself.
fn count_then_end(group: &Path, cells: &Path) {
    let mut cell = shell("printf '\\0\\0\\0\\0'; head -c 6 > /dev/null", group);
    std::fs::write(cells.join("memory.events"), "oom_kill 9\n").unwrap();
    assert_eq!(cell.ready(SOON), Ok(true));
    let why = cell.hear(b"yo").unwrap_err();
    assert!(!why.contains("memory"), "{why}");
}

/// With its own group's count to read, only that says it ran out: another
/// cell's program stopped as this one answered isn't why it ended (#1352).
#[test]
fn one_that_ends_beside_another_that_ran_out_is_not_blamed_on_memory() {
    let group = std::env::temp_dir().join(format!("hatchling-beside-{}", std::process::id()));
    let cells = hatchling_sys::cgroup::together(&group);
    let own = cells.join("cell-1");
    std::fs::create_dir_all(&own).unwrap();
    for (mine, memory) in [(0, false), (1, true)] {
        let count = |of: &Path, kills: u32| {
            std::fs::write(of.join("memory.events"), format!("oom_kill {kills}\n")).unwrap();
        };
        count(&cells, 0);
        count(&own, 0);
        let mut cell = shell("printf '\\0\\0\\0\\0'; head -c 6 > /dev/null", &group);
        cell.held.kills = MemoryKills::now(Some(group.clone())).of_cell(Some(own.clone()));
        assert_eq!(cell.ready(SOON), Ok(true));
        count(&cells, 1);
        count(&own, mine);
        let why = cell.hear(b"yo").unwrap_err();
        assert_eq!(why.contains("ran out of memory"), memory, "{why}");
    }
    std::fs::remove_dir_all(group).unwrap();
}

/// One that ends while nobody asks it anything: its hour was up, say.
#[test]
fn one_that_ends_between_recordings_is_known_to_have() {
    let none = Path::new("/nonexistent-group");
    let mut cell = shell("printf '\\0\\0\\0\\0'; head -c 1 > /dev/null", none);
    assert_eq!(cell.ready(SOON), Ok(true));
    assert_eq!(cell.ready(Duration::ZERO), Ok(true));
    assert!(!cell.over());
    assert_eq!(
        format!("{cell:?}"),
        "ListenerCell { ready: true, over: false, .. }"
    );
    let mut cell = shell("printf '\\0\\0\\0\\0'; sleep 0.2", none);
    assert_eq!(cell.ready(SOON), Ok(true));
    let began = Instant::now();
    while !cell.over() {
        assert!(began.elapsed() < SOON, "never over");
        std::thread::sleep(Duration::from_millis(5));
    }
    let why = cell.ready(Duration::ZERO).unwrap_err();
    assert!(why.contains("the listener has ended"), "{why}");
}

/// Once it's over the answer isn't waited for, and the cell hears no more.
#[test]
fn an_answer_nobody_wants_isnt_waited_for() {
    let (mut talk, _asked, mut said) = talk();
    write(&mut said, b"").unwrap();
    assert_eq!(talk.ready(SOON), Ok(true));
    let over = Arc::new(AtomicBool::new(false));
    let ends = Arc::clone(&over);
    let began = Instant::now();
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        ends.store(true, Ordering::Relaxed);
    });
    assert_eq!(talk.hear_until(b"hi", SOON, &over), Ok(None));
    assert!(began.elapsed() >= Duration::from_millis(300));
    assert!(began.elapsed() < SOON / 2, "{:?}", began.elapsed());
    assert!(talk.over);
    assert!(whole(None).is_err());
    other.join().unwrap();
}
