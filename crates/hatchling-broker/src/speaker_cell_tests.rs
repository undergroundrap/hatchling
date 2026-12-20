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
    let mut line = Line::over(File::from(to), File::from(from));
    let mut said = File::from(said);
    write(&mut said, b"").unwrap();
    assert_eq!(line.ready(SOON), Ok(true));
    (line, File::from(given), said)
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
    let (mut line, mut given, mut said) = line();
    assert!(!line.open);
    line.say("The first is done. The sec").unwrap();
    line.say("").unwrap();
    line.say("ond is too.").unwrap();
    assert!(line.open && line.ends.is_empty());
    assert_eq!(piece(&mut given), b"\x05The first is done. The sec");
    assert_eq!(piece(&mut given), b"\x05ond is too.");
    write(&mut said, b"\x02abcd").unwrap();
    assert_eq!(line.next(SOON, SOON), Ok(Some(sound(b"abcd"))));
    // While it's still being written, nothing has to come.
    assert_eq!(line.next(Duration::ZERO, Duration::ZERO), Ok(None));
    line.end().unwrap();
    assert_eq!(piece(&mut given), b"\x06");
    assert!(!line.open);
    for one in [&b"\x03no\nreason"[..], b"\x02ef", b"\x04"] {
        write(&mut said, one).unwrap();
    }
    let not = Spoken::Not(String::from("no reason"));
    for came in [not, sound(b"ef"), Spoken::Said] {
        assert_eq!(line.next(SOON, SOON), Ok(Some(came)));
    }
    assert!(line.ends.is_empty() && !line.over);
}

/// Two answers may be given before the first has been said.
#[test]
fn each_answer_has_an_end_of_its_own() {
    let (mut line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.end().unwrap();
    line.say("Two.").unwrap();
    line.end().unwrap();
    for one in [&b"\x02aa"[..], b"\x04", b"\x02bb", b"\x04"] {
        write(&mut said, one).unwrap();
    }
    for came in [sound(b"aa"), Spoken::Said, sound(b"bb"), Spoken::Said] {
        assert_eq!(line.next(SOON, SOON), Ok(Some(came)));
    }
}

/// None of what was stopped is heard, whenever it was made, and the next
/// answer is.
#[test]
fn what_was_stopped_isnt_heard() {
    let (mut line, mut given, mut said) = line();
    // With nothing to stop, nothing is sent.
    line.stop().unwrap();
    assert!(line.ends.is_empty());
    line.say("One.").unwrap();
    line.end().unwrap();
    line.say("Two.").unwrap();
    line.stop().unwrap();
    assert_eq!(line.ends, [Ending::Stopped, Ending::Stopped]);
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
    assert_eq!(line.next(SOON, SOON), Ok(Some(sound(b"cc"))));
    assert!(line.ends.is_empty() && line.open);
    // An answer that's whole is stopped as one that isn't.
    line.end().unwrap();
    line.stop().unwrap();
    assert_eq!(line.ends, [Ending::Stopped, Ending::Stopped]);
}

/// One that goes on with what was stopped is ended: the owner can always have
/// quiet.
#[test]
fn one_that_doesnt_stop_is_over() {
    let (mut line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.stop().unwrap();
    let noise = std::thread::spawn(move || while write(&mut said, b"\x02aa").is_ok() {});
    let patience = Duration::from_millis(300);
    let began = Instant::now();
    let why = loop {
        assert!(began.elapsed() < SOON, "never over");
        match line.next(Duration::from_millis(10), patience) {
            Ok(came) => assert_eq!(came, None),
            Err(why) => break why,
        }
    };
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
    assert!(began.elapsed() >= patience);
    assert!(line.over);
    for after in [line.say("More."), line.end(), line.stop()] {
        assert_eq!(after.unwrap_err(), "the speaker has ended");
    }
    assert_eq!(line.next(SOON, SOON).unwrap_err(), "the speaker has ended");
    drop(line);
    noise.join().unwrap();
}

/// An answer that's whole has to come to its end, and may take as long as
/// there's more of it to say.
#[test]
fn one_that_falls_silent_is_over() {
    let (mut line, _given, mut said) = line();
    line.say("One.").unwrap();
    line.end().unwrap();
    let patience = Duration::from_millis(400);
    let began = Instant::now();
    while began.elapsed() < patience * 2 {
        write(&mut said, b"\x02aa").unwrap();
        assert_eq!(line.next(SOON, patience), Ok(Some(sound(b"aa"))));
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(line.next(Duration::ZERO, patience), Ok(None));
    }
    let why = line.next(SOON.min(patience * 2), patience).unwrap_err();
    assert!(why.contains("hasn't come to an answer's end"), "{why}");
}

#[test]
fn what_it_shouldnt_say_ends_it() {
    let given: fn(&mut Line) = |line| line.say("One.").unwrap();
    let nothing: fn(&mut Line) = |_| ();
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
        let (mut line, _given, mut said) = line();
        before(&mut line);
        write(&mut said, &came).unwrap();
        let told = line.next(SOON, SOON).unwrap_err();
        assert!(told.contains(why), "{told}");
        assert!(line.over, "{told}");
    }
    let (mut line, _given, mut said) = line();
    line.say("One.").unwrap();
    write(&mut said, &[SOUND].repeat(SOUNDS + 1)).unwrap();
    assert_eq!(line.next(SOON, SOON), Ok(Some(sound(&vec![SOUND; SOUNDS]))));
}

#[test]
fn one_that_isnt_ready_says_so_and_goes_on() {
    let (_given, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let mut line = Line::over(File::from(to), File::from(from));
    assert_eq!(line.ready(Duration::ZERO), Ok(false));
    for why in [
        line.say("One.").unwrap_err(),
        line.end().unwrap_err(),
        line.next(SOON, SOON).unwrap_err(),
    ] {
        assert_eq!(why, "the speaker isn't ready yet");
    }
    assert!(!line.over && !line.open);
    let mut said = File::from(said);
    write(&mut said, b"").unwrap();
    assert_eq!(line.ready(SOON), Ok(true));
    assert_eq!(line.ready(Duration::ZERO), Ok(true));
    drop(said);
    line.say("One.").unwrap();
    let why = line.next(SOON, SOON).unwrap_err();
    assert!(why.contains("the speaker ended"), "{why}");
    // One that speaks before it's ready never is.
    let (_given, to) = hatchling_sys::pipe().unwrap();
    let (from, said) = hatchling_sys::pipe().unwrap();
    let mut line = Line::over(File::from(to), File::from(from));
    write(&mut File::from(said), b"\x02aa").unwrap();
    let why = line.ready(SOON).unwrap_err();
    assert!(why.contains("3 bytes, and 0"), "{why}");
}

/// The broker never waits for it to take an answer.
#[test]
fn one_that_takes_nothing_is_over() {
    let (mut line, _given, _said) = line();
    let long = "x".repeat(1000);
    let refused = (0..PIECES + 1000).find_map(|_| line.say(&long).err());
    assert_eq!(refused.unwrap(), "the speaker takes no more");
    assert!(line.over);
}

#[test]
fn a_long_text_is_given_in_pieces_of_whole_characters() {
    let cut = |text, most| pieces(text, most).collect::<Vec<_>>();
    assert_eq!(cut("", 4), [""; 0]);
    assert_eq!(cut("four", 4), ["four"]);
    assert_eq!(cut("fives", 4), ["five", "s"]);
    assert_eq!(cut("aé€𝄞b", 4), ["aé", "€", "𝄞", "b"]);
    let (mut line, mut given, _said) = line();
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
fn a_cell_speaks_until_it_ends_and_says_why() {
    let mut cell = shell(ONE_THEN_GONE);
    assert_eq!(cell.ready(SOON), Ok(true));
    assert!(!cell.speaking() && !cell.over());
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
    assert!(why.contains("its own words"), "{why}");
    assert!(cell.over() && !cell.speaking());
}

/// What's stopped isn't being said, though the cell hasn't come to its end.
#[test]
fn one_thats_stopped_isnt_speaking() {
    let mut cell = shell("printf '\\0\\0\\0\\0'; exec cat > /dev/null");
    assert_eq!(cell.ready(SOON), Ok(true));
    cell.say("hi").unwrap();
    cell.stop().unwrap();
    assert!(!cell.speaking() && !cell.over());
    assert_eq!(cell.next(Duration::ZERO), Ok(None));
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
    let why = cell.ready(Duration::ZERO).unwrap_err();
    assert!(why.contains("the speaker has ended"), "{why}");
}
