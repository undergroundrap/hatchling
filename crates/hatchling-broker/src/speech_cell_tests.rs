use super::*;

/// A second, which every wait here but a wanted one is well within.
const SOON: Duration = Duration::from_secs(20);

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
    let mut hear = |sound: &[u8]| talk.hear(sound, SOON);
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
    let why = talk.hear(b"hi", SOON).unwrap_err();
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
    for again in [talk.ready(SOON).err(), talk.hear(b"hi", SOON).err()] {
        assert_eq!(again.as_deref(), Some("the listener has ended"));
    }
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
        let why = talk.hear(sound, SOON).unwrap_err();
        assert!(why.ends_with("isn't a recording"), "{why}");
        assert!(!talk.over);
    }
    let longest = vec![7; MOST];
    assert_eq!(
        talk.hear(&longest, SOON),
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
    // Nothing here lasts a second, so the wait given is the wait there is:
    // its own two seconds more.
    let began = std::time::Instant::now();
    let why = talk.hear(b"hi", Duration::ZERO).unwrap_err();
    assert_eq!(why, "the listener didn't answer in 2 s");
    assert!(began.elapsed() >= Duration::from_secs(2));
    assert!(talk.over);
    assert_eq!(read(&mut asked, MOST).unwrap().unwrap(), b"hi");
    write(&mut said, b"\0late").unwrap();
    assert_eq!(
        talk.hear(b"again!", SOON).unwrap_err(),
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
        let said = talk.hear(b"hi", SOON).unwrap_err();
        assert!(said.contains(why), "{said}");
        assert!(talk.over, "{why}");
        cell.join().unwrap();
    }
}

#[test]
fn an_answer_may_be_as_long_as_the_sound_allows() {
    assert_eq!(most_said(2), 384);
    assert_eq!(most_said(SECOND), 384);
    assert_eq!(most_said(SECOND + 2), 512);
    assert_eq!(most_said(MOST), 7936);
    assert_eq!(length(2), Duration::from_secs(1));
    assert_eq!(length(MOST), Duration::from_secs(60));
    let answer = vec![b' '; 384];
    let (mut talk, cell) = answering(vec![[&b"\0"[..], &vec![b'x'; 383]].concat(), answer]);
    assert_eq!(
        talk.hear(b"hi", SOON),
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
        let limits = limits_on(processors);
        assert_eq!(limits.cpu_millis, Some(millis), "{processors}");
    }
    let limits = speech_limits();
    assert_eq!(limits.memory, Some(2_684_354_560));
    assert_eq!(limits.processes, Some(32));
    assert_eq!(limits.open_files, Some(64));
    assert!(limits.cpu_millis.is_some());
}

#[test]
fn the_program_is_the_one_named_by_a_whole_path() {
    let named = |path: &'static str| {
        speech_program(move |key| (key == "HATCHLING_SPEECH").then(|| String::from(path)))
    };
    assert_eq!(speech_program(|_| None).unwrap(), None);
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
    let spec = dir.join("spec.json");
    for (config, why) in [
        (String::from("{}"), "not a cell config"),
        (
            serde_json::to_string(&CellConfig::skill("not-speech").unwrap()).unwrap(),
            "speech cells only",
        ),
    ] {
        std::fs::write(&spec, config).unwrap();
        let said = refusal(spec.to_str());
        assert!(said.contains(why), "{said}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// What can't be started is listed no more, and leaves nothing.
#[test]
fn a_speech_cell_without_its_group_is_never_started() {
    let launcher = ListenerLauncher::new(
        PathBuf::from("/nonexistent/hatchling-broker"),
        PathBuf::from("/bin/true"),
        PathBuf::from("/usr"),
        CellIds::Own,
        PathBuf::from("/nonexistent-group"),
    );
    let refused = launcher.start("speech-no-group").unwrap_err();
    assert!(refused.contains("HATCHLING_CELL_CGROUP"), "{refused}");
    let listed = crate::machine::cells()
        .iter()
        .any(|cell| cell.cell_id == "speech-no-group");
    assert!(!listed);
}
