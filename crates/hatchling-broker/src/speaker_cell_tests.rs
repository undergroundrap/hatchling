use std::path::Path;

use super::*;
use crate::speech_wire::read;

/// Far longer than any wait here takes, but those meant to run out.
const SOON: Duration = Duration::from_secs(20);

/// A conversation, ready, and the cell's ends of it: what it's given, and what
/// it says.
fn line() -> (Line, File, File) {
    let (given, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let line = Line::over(File::from(to), File::from(from), SOON);
    let mut said = File::from(said);
    write(&mut said, b"").unwrap();
    assert_eq!(line.ready(SOON), Ok(true));
    (line, File::from(given), said)
}

/// As much later: `by` has gone by since anything was given, said or taken.
fn later(line: &Line, by: Duration) {
    let mut guard = line.shared.state();
    let state = &mut *guard;
    let times = state.ends.iter_mut().map(|end| &mut end.at);
    for at in times.chain([&mut state.ended, &mut state.heard]) {
        *at = at.checked_sub(by).unwrap();
    }
    drop(guard);
}

/// Whether the cell has come to every end it was given, waiting for it.
fn ended(line: &Line) -> bool {
    let (state, _) = line
        .shared
        .changed
        .wait_timeout_while(line.shared.state(), SOON, |state| !state.ends.is_empty())
        .unwrap();
    state.ends.is_empty()
}

/// The ends it has yet to come to.
fn ends(line: &Line) -> Vec<Ending> {
    line.shared.state().ends.iter().map(|end| end.how).collect()
}

fn open(line: &Line) -> bool {
    line.shared.state().open
}

/// The next piece the cell is given.
fn piece(given: &mut File) -> Vec<u8> {
    read(given, TEXT).unwrap().unwrap()
}

fn sound(bytes: &[u8]) -> Spoken {
    Spoken::Sound(bytes.to_vec())
}

#[test]
fn an_answer_goes_in_as_its_written_and_its_sound_comes_out() {
    let (line, mut given, mut said) = line();
    assert!(!open(&line));
    line.say("The first is done. The sec").unwrap();
    line.say("").unwrap();
    line.say("ond is too.").unwrap();
    assert!(open(&line) && ends(&line).is_empty());
    assert_eq!(piece(&mut given), b"\x05The first is done. The sec");
    assert_eq!(piece(&mut given), b"\x05ond is too.");
    write(&mut said, b"\x02abcd").unwrap();
    assert_eq!(line.next(SOON), Ok(Some(sound(b"abcd"))));
    // While it's still being written, nothing has to come.
    later(&line, SOON * 2);
    assert_eq!(line.next(Duration::ZERO), Ok(None));
    line.end().unwrap();
    assert_eq!(piece(&mut given), b"\x06");
    assert!(!open(&line));
    for one in [&b"\x03no\nreason"[..], b"\x02ef", b"\x04"] {
        write(&mut said, one).unwrap();
    }
    let not = Spoken::Not(String::from("no reason"));
    for came in [not, sound(b"ef"), Spoken::Said] {
        assert_eq!(line.next(SOON), Ok(Some(came)));
    }
    assert!(ends(&line).is_empty() && !line.is_done());
}

/// Two answers may be given before the first has been said.
#[test]
fn each_answer_has_an_end_of_its_own() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.end().unwrap();
    line.say("Two.").unwrap();
    line.end().unwrap();
    for one in [&b"\x02aa"[..], b"\x04", b"\x02bb", b"\x04"] {
        write(&mut said, one).unwrap();
    }
    for came in [sound(b"aa"), Spoken::Said, sound(b"bb"), Spoken::Said] {
        assert_eq!(line.next(SOON), Ok(Some(came)));
    }
}

/// None of what was stopped is heard, whenever it was made, and the next
/// answer is.
#[test]
fn what_was_stopped_isnt_heard() {
    let (line, mut given, mut said) = line();
    // With nothing to stop, nothing is sent.
    line.stop().unwrap();
    assert!(ends(&line).is_empty());
    line.say("One.").unwrap();
    line.end().unwrap();
    line.say("Two.").unwrap();
    line.stop().unwrap();
    assert_eq!(ends(&line), [Ending::Stopped, Ending::Stopped]);
    line.say("Three.").unwrap();
    for one in [
        &b"\x05One."[..],
        b"\x06",
        b"\x05Two.",
        b"\x07",
        b"\x05Three.",
    ] {
        assert_eq!(piece(&mut given), one);
    }
    // The first answer's end may have been on its way as the stop was.
    for one in [&b"\x02aa"[..], b"\x04", b"\x03why", b"\x04", b"\x02cc"] {
        write(&mut said, one).unwrap();
    }
    assert_eq!(line.next(SOON), Ok(Some(sound(b"cc"))));
    assert!(ends(&line).is_empty() && open(&line));
    // An answer that's whole is stopped as one that isn't.
    line.end().unwrap();
    line.stop().unwrap();
    assert_eq!(ends(&line), [Ending::Stopped, Ending::Stopped]);
}

/// What had come of an answer is gone with the stop, though all of it had, and
/// though nobody asked for more until long after. More than may wait here comes
/// after the stop, so the cell couldn't have come to its end had nobody dropped
/// it.
#[test]
fn a_stop_is_done_though_nobody_asks_for_more() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.end().unwrap();
    write(&mut said, b"\x02aa").unwrap();
    write(&mut said, b"\x04").unwrap();
    assert!(ended(&line));
    assert!(line.speaking());
    line.stop().unwrap();
    assert!(!line.speaking());
    assert_eq!(line.next(Duration::ZERO), Ok(None));
    line.say("Two.").unwrap();
    let sounds = std::thread::spawn(move || {
        for _ in 0..SOUNDS_WAITING * 3 {
            write(&mut said, b"\x02bb").unwrap();
        }
        write(&mut said, b"\x04").unwrap();
        said
    });
    line.stop().unwrap();
    assert!(ended(&line));
    later(&line, SOON * 2);
    assert!(!line.is_done());
    line.say("Three.").unwrap();
    let mut said = sounds.join().unwrap();
    write(&mut said, b"\x02cc").unwrap();
    assert_eq!(line.next(SOON), Ok(Some(sound(b"cc"))));
}

/// One that goes on with what was stopped is ended: the owner can always have
/// quiet. Neither another answer nor another stop gives it longer.
#[test]
fn one_that_doesnt_stop_is_over() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.stop().unwrap();
    let noise = std::thread::spawn(move || while write(&mut said, b"\x02aa").is_ok() {});
    later(&line, SOON / 2);
    assert_eq!(line.next(Duration::from_millis(10)), Ok(None));
    line.say("Two.").unwrap();
    line.end().unwrap();
    line.stop().unwrap();
    assert!(!line.is_done());
    later(&line, SOON / 2);
    assert!(line.is_done());
    let why = line.next(SOON).unwrap_err();
    assert!(
        why.contains("hasn't come to an answer's end in 20 s"),
        "{why}"
    );
    for after in [line.say("More."), line.end(), line.stop()] {
        assert_eq!(after.unwrap_err(), "the speaker has ended");
    }
    assert_eq!(line.next(SOON).unwrap_err(), "the speaker has ended");
    drop(line);
    noise.join().unwrap();
}

/// One that goes on isn't listened to for good, though nobody asks it anything:
/// its next word has nowhere to go.
#[test]
fn one_that_doesnt_stop_is_cut_off() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.stop().unwrap();
    for _ in 0..SOUNDS_WAITING * 2 {
        write(&mut said, b"\x02aa").unwrap();
    }
    assert!(!line.is_done());
    later(&line, SOON);
    // In a thread: a write nobody reads waits for good.
    let (cut_off, is_cut_off) = mpsc::channel();
    std::thread::spawn(move || {
        while write(&mut said, b"\x02aa").is_ok() {}
        cut_off.send(())
    });
    assert_eq!(is_cut_off.recv_timeout(SOON), Ok(()), "never cut off");
    assert!(line.is_done() && !line.is_over());
    let why = line.next(SOON).unwrap_err();
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
}

/// One that only falls silent once it's stopped has ended nothing either.
#[test]
fn one_that_says_nothing_to_a_stop_is_over() {
    let (line, _given, _said) = line();
    line.say("One.").unwrap();
    line.stop().unwrap();
    assert_eq!(line.next(Duration::ZERO), Ok(None));
    later(&line, SOON);
    let why = line.next(Duration::ZERO).unwrap_err();
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
}

/// One whose output is gone is known to say no more before anybody asks it for
/// anything, but not before what it did say is taken.
#[test]
fn one_whose_output_ends_is_done() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    write(&mut said, b"\x02aa").unwrap();
    drop(said);
    let (state, _) = line
        .shared
        .changed
        .wait_timeout_while(line.shared.state(), SOON, |state| state.failed.is_none())
        .unwrap();
    assert!(state.failed.is_some());
    drop(state);
    assert!(!line.is_done());
    assert_eq!(line.next(Duration::ZERO), Ok(Some(sound(b"aa"))));
    assert!(line.is_done() && !line.is_over());
}

/// It's found out by whatever it's asked next.
#[test]
fn one_that_doesnt_stop_is_given_no_more() {
    let (line, _given, _said) = line();
    line.say("One.").unwrap();
    line.stop().unwrap();
    later(&line, SOON);
    let why = line.say("Two.").unwrap_err();
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
    assert!(line.is_over());
}

/// An answer that's whole has to come to its end, and may take as long as
/// there's more of it to say, or as nobody takes what was.
#[test]
fn one_that_falls_silent_is_over() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.end().unwrap();
    for _ in 0..3 {
        later(&line, SOON / 2);
        write(&mut said, b"\x02aa").unwrap();
        assert_eq!(line.next(SOON), Ok(Some(sound(b"aa"))));
    }
    write(&mut said, b"\x02bb").unwrap();
    while line.shared.state().came.is_empty() {
        std::thread::yield_now();
    }
    later(&line, SOON * 2);
    assert!(!line.is_done());
    assert_eq!(line.next(Duration::ZERO), Ok(Some(sound(b"bb"))));
    assert_eq!(line.next(Duration::ZERO), Ok(None));
    later(&line, SOON);
    let why = line.next(Duration::ZERO).unwrap_err();
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
}

/// Waiting for more is no longer than it has left.
#[test]
fn a_wait_ends_when_its_time_does() {
    let (to, from) = (
        hatchling_sys::pipe().unwrap(),
        hatchling_sys::pipe().unwrap(),
    );
    let patience = Duration::from_secs(1);
    let line = Line::over(File::from(to.1), File::from(from.0), patience);
    write(&mut File::from(from.1.try_clone().unwrap()), b"").unwrap();
    assert_eq!(line.ready(SOON), Ok(true));
    line.say("One.").unwrap();
    line.end().unwrap();
    let began = Instant::now();
    line.next(SOON * 3).unwrap_err();
    assert!(began.elapsed() < SOON);
}

/// Waits until as many sounds as may wait here do, and no longer.
fn full(line: &Line) {
    let came = |most: usize, wait| {
        let (state, _) = line
            .shared
            .changed
            .wait_timeout_while(line.shared.state(), wait, |state| state.came.len() < most)
            .unwrap();
        state.came.len()
    };
    assert_eq!(came(SOUNDS_WAITING, SOON), SOUNDS_WAITING);
    let more = came(SOUNDS_WAITING + 1, Duration::from_millis(100));
    assert_eq!(more, SOUNDS_WAITING);
}

/// One that's let go of keeps nothing: neither thread stays, not even one that
/// waited for somebody to take what had come.
#[test]
fn one_thats_dropped_leaves_nothing_behind() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    for _ in 0..SOUNDS_WAITING * 2 {
        write(&mut said, b"\x02aa").unwrap();
    }
    full(&line);
    let shared = Arc::downgrade(&line.shared);
    drop(line);
    let began = Instant::now();
    while shared.strong_count() > 0 {
        assert!(began.elapsed() < SOON, "a thread stays");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What nobody takes waits, so much and no more: the cell waits then too.
#[test]
fn sound_waits_until_its_taken() {
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    let all = SOUNDS_WAITING * 2;
    let sounds = std::thread::spawn(move || {
        for _ in 0..all {
            write(&mut said, b"\x02aa").unwrap();
        }
        said
    });
    let _said = sounds.join().unwrap();
    full(&line);
    for _ in 0..all {
        assert!(line.shared.state().came.len() <= SOUNDS_WAITING);
        assert_eq!(line.next(SOON), Ok(Some(sound(b"aa"))));
    }
    assert_eq!(line.next(Duration::ZERO), Ok(None));
}

#[test]
fn what_it_shouldnt_say_ends_it() {
    let given: fn(&Line) = |line| line.say("One.").unwrap();
    let nothing: fn(&Line) = |_| ();
    let unasked = "what it wasn't asked to";
    for (before, came, why) in [
        (nothing, b"\x02aa".to_vec(), unasked),
        (nothing, b"\x04".to_vec(), unasked),
        (nothing, b"\x03why".to_vec(), unasked),
        // Its end comes before the answer's does.
        (given, b"\x04".to_vec(), unasked),
        (given, b"\x02".to_vec(), "of no kind known"),
        (given, b"\x02odd".to_vec(), "of no kind known"),
        (given, b"\x04more".to_vec(), "of no kind known"),
        (given, b"\0words".to_vec(), "of no kind known"),
        (given, b"".to_vec(), "of no kind known"),
        (given, vec![UNSAID; WHY + 2], "of no kind known"),
        (given, b"\x03\xff".to_vec(), "isn't text"),
        (given, vec![SOUND; SOUNDS + 2], "96002 bytes, and 96001"),
    ] {
        let (line, _given, mut said) = line();
        before(&line);
        // One that's too long is refused before all of it is written.
        let _ = write(&mut said, &came);
        let told = line.next(SOON).unwrap_err();
        assert!(told.contains(why), "{told}");
        assert!(line.is_over(), "{told}");
    }
    let (line, _given, mut said) = line();
    line.say("One.").unwrap();
    write(&mut said, &[SOUND].repeat(SOUNDS + 1)).unwrap();
    assert_eq!(line.next(SOON), Ok(Some(sound(&vec![SOUND; SOUNDS]))));
}

#[test]
fn one_that_isnt_ready_says_so_and_goes_on() {
    let (_given, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let line = Line::over(File::from(to), File::from(from), SOON);
    assert_eq!(line.ready(Duration::ZERO), Ok(false));
    for why in [
        line.say("One.").unwrap_err(),
        line.end().unwrap_err(),
        line.next(SOON).unwrap_err(),
    ] {
        assert_eq!(why, "the speaker isn't ready yet");
    }
    assert!(!line.is_over() && !open(&line));
    let mut said = File::from(said);
    write(&mut said, b"").unwrap();
    assert_eq!(line.ready(SOON), Ok(true));
    assert_eq!(line.ready(Duration::ZERO), Ok(true));
    drop(said);
    line.say("One.").unwrap();
    let why = line.next(SOON).unwrap_err();
    assert!(why.contains("the speaker ended"), "{why}");
    // One that speaks before it's ready never is.
    let (_given, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let line = Line::over(File::from(to), File::from(from), SOON);
    // It's refused by its length, maybe before the rest of it is written.
    let _ = write(&mut File::from(said), b"\x02aa");
    let why = line.ready(SOON).unwrap_err();
    assert!(why.contains("3 bytes, and 0"), "{why}");
}

/// The broker never waits for it to take an answer. One given a word at a time,
/// as fast as can be, is no reason to end it.
#[test]
fn one_that_takes_nothing_is_over() {
    let (line, mut given, _said) = line();
    for _ in 0..20_000 {
        line.say("word ").unwrap();
    }
    for _ in 0..20_000 {
        assert_eq!(piece(&mut given), b"\x05word ");
    }
    let long = "x".repeat(60_000);
    let told = (0..40).map_while(|_| line.say(&long).ok()).count();
    // A megabyte, and one more that's being written.
    assert!((16..=17).contains(&told), "{told}");
    assert!(line.is_over());
}

/// As much as may wait is taken, to the byte. It's one piece, longer than the
/// cell's input holds, so none of it has been taken as the next is given.
#[test]
fn a_megabyte_may_wait_and_not_a_byte_more() {
    let (line, _given, _said) = line();
    line.give(SAY, &"x".repeat(WAITING - 1)).unwrap();
    assert_eq!(line.give(SAY, "").unwrap_err(), "the speaker takes no more");
    let (line, _given, _said) = self::line();
    line.give(SAY, &"x".repeat(WAITING)).unwrap_err();
}

#[test]
fn a_long_text_is_given_in_pieces_of_whole_characters() {
    let cut = |text, most| pieces(text, most).collect::<Vec<_>>();
    assert_eq!(cut("", 4), [""; 0]);
    assert_eq!(cut("four", 4), ["four"]);
    assert_eq!(cut("fives", 4), ["five", "s"]);
    assert_eq!(cut("aé€𝄞b", 4), ["aé", "€", "𝄞", "b"]);
    let (line, mut given, _said) = line();
    let long = "é".repeat(TEXT);
    let writes = std::thread::spawn(move || {
        line.say(&long).unwrap();
        line
    });
    let first = piece(&mut given);
    assert_eq!(first.len(), TEXT - 1);
    assert!(std::str::from_utf8(first.get(1..).unwrap()).is_ok());
    drop(writes.join().unwrap());
}

#[test]
fn the_sound_isnt_in_what_a_log_would_have() {
    let shown = [
        sound(b"abcd"),
        Spoken::Not(String::from("why")),
        Spoken::Said,
    ]
    .map(|spoken| format!("{spoken:?}"));
    assert_eq!(shown, ["Sound(4 bytes)", "Not(\"why\")", "Said"]);
}

/// A speaker whose cell is `/bin/sh -c script`.
fn shell(script: &str) -> SpeakerCell {
    let (to, from, held) = Held::shell(script, Path::new("/nonexistent-group"));
    SpeakerCell::over_in(to, from, held)
}

/// Says it's ready, and one piece of sound once it's been given "\x05hi", then
/// takes its end and gives its own; then it ends, saying why.
const ONE_THEN_GONE: &str = "printf '\\0\\0\\0\\0'; head -c 7 > /dev/null; \
     printf '\\3\\0\\0\\0\\2ab'; head -c 5 > /dev/null; printf '\\1\\0\\0\\0\\4'; \
     head -c 7 > /dev/null; echo its own words >&2; exit 3";

#[test]
fn a_cell_speaks_until_it_ends() {
    let mut cell = shell(ONE_THEN_GONE);
    assert_eq!(cell.ready(SOON), Ok(true));
    // Asked again, it's as ready as it was.
    assert_eq!(cell.ready(Duration::ZERO), Ok(true));
    assert!(!cell.speaking() && !cell.over());
    assert_eq!(format!("{cell:?}"), "SpeakerCell { over: false, .. }");
    cell.say("hi").unwrap();
    assert!(cell.speaking());
    assert_eq!(cell.next(SOON), Ok(Some(sound(b"ab"))));
    cell.end().unwrap();
    assert!(cell.speaking());
    assert_eq!(cell.next(SOON), Ok(Some(Spoken::Said)));
    assert!(!cell.speaking() && !cell.over());
    cell.say("hi").unwrap();
    let why = cell.next(SOON).unwrap_err();
    assert!(why.contains("the speaker ended"), "{why}");
    // They could be the answer's, which is in no log.
    assert!(!why.contains("its own words"), "{why}");
    assert!(cell.over() && !cell.speaking());
    assert_eq!(format!("{cell:?}"), "SpeakerCell { over: true, .. }");
}

/// One that was never ready was given nothing, so what it said is why.
#[test]
fn a_cell_that_never_got_ready_says_why() {
    let mut cell = shell("echo its own words >&2; exit 3");
    let why = cell.ready(SOON).unwrap_err();
    assert!(why.contains("its own words"), "{why}");
}

/// One that's asked too soon isn't ended for it: it's as ready later as it would
/// have been.
#[test]
fn a_cell_asked_too_soon_goes_on() {
    let name = format!("hatchling-too-soon-{}", std::process::id());
    let go = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&go);
    let wait = format!("while [ ! -e '{}' ]; do sleep 0.01; done", go.display());
    let mut cell = shell(&format!("{wait}; printf '\\0\\0\\0\\0'; cat > /dev/null"));
    assert_eq!(cell.ready(Duration::ZERO), Ok(false));
    assert_eq!(cell.say("hi").unwrap_err(), "the speaker isn't ready yet");
    std::fs::write(&go, "").unwrap();
    assert_eq!(cell.ready(SOON), Ok(true));
    cell.say("hi").unwrap();
    std::fs::remove_file(go).unwrap();
}

/// What's stopped isn't being said, though the cell hasn't come to its end.
#[test]
fn one_thats_stopped_isnt_speaking() {
    // No exec: the shell keeps the cell's output open, which would end it.
    let mut cell = shell("printf '\\0\\0\\0\\0'; cat > /dev/null; true");
    assert_eq!(cell.ready(SOON), Ok(true));
    cell.say("hi").unwrap();
    cell.stop().unwrap();
    assert!(!cell.speaking() && !cell.over());
    assert_eq!(cell.next(Duration::ZERO), Ok(None));
}

/// A speaking cell does for a call what it does.
#[test]
fn a_real_speaker_speaks_for_a_call() {
    use crate::call_line::Speaks;
    let mut cell = shell("printf '\\0\\0\\0\\0'; cat > /dev/null; true");
    assert_eq!(Speaks::ready(&mut cell, SOON), Ok(true));
    Speaks::say(&mut cell, "hi").unwrap();
    assert!(cell.speaking());
    assert_eq!(Speaks::next(&mut cell), Ok(None));
    Speaks::stop(&mut cell).unwrap();
    assert!(!cell.speaking() && !cell.over());
}

/// One that ends while nobody asks it anything: its hour was up, say.
#[test]
fn one_that_ends_between_answers_is_known_to_have() {
    let mut cell = shell("printf '\\0\\0\\0\\0'; sleep 0.2");
    assert_eq!(cell.ready(SOON), Ok(true));
    let began = Instant::now();
    while !cell.over() {
        assert!(began.elapsed() < SOON, "never over");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Its output ends first: which of the two is seen first differs.
    let why = cell.ready(Duration::ZERO).unwrap_err();
    assert!(
        why.contains("the speaker has ended") || why.contains("the speaker ended"),
        "{why}"
    );
}

/// One that lives on without its output is over too, once what came before is
/// taken, and doesn't say that it's ready.
#[test]
fn one_that_closed_its_output_isnt_ready() {
    let mut cell = shell(
        "printf '\\0\\0\\0\\0'; head -c 7 > /dev/null; \
         printf '\\3\\0\\0\\0\\2ab'; exec 1>&-; sleep 60",
    );
    assert_eq!(cell.ready(SOON), Ok(true));
    cell.say("hi").unwrap();
    let began = Instant::now();
    while cell.line.shared.state().failed.is_none() {
        assert!(began.elapsed() < SOON, "never closed");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!cell.over());
    assert_eq!(cell.ready(Duration::ZERO), Ok(true));
    assert_eq!(cell.next(SOON), Ok(Some(sound(b"ab"))));
    assert!(cell.over());
    let why = cell.ready(Duration::ZERO).unwrap_err();
    assert!(why.contains("the speaker ended"), "{why}");
}

/// And so is one whose output is still open: something it started has it.
#[test]
fn one_that_ends_with_its_output_open_is_known_to_have() {
    let cell = shell("sleep 60 2> /dev/null & printf '\\0\\0\\0\\0'");
    let began = Instant::now();
    while !cell.over() {
        assert!(began.elapsed() < SOON, "never over");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!cell.line.is_done());
}
