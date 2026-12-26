use super::*;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// A tenth of a second of the microphone's sound, `size` strong.
fn tenth(size: i16) -> Vec<u8> {
    let pair = [size.to_le_bytes(), size.wrapping_neg().to_le_bytes()].concat();
    pair.repeat(800)
}

/// A listener that answers what a test gives it, in order.
struct Hears {
    ready: Receiver<Result<bool, String>>,
    words: Receiver<Result<Heard, String>>,
    /// Closed when it's dropped, and told when nothing let go of it.
    gone: Sender<()>,
    /// Since when it's asked whether it's ready.
    asked: Option<Instant>,
}

impl Hears {
    /// A listener that's never told would hold up its test for good.
    fn held_since(&self, began: Instant) -> Result<(), String> {
        if began.elapsed() < Duration::from_secs(20) {
            return Ok(());
        }
        let _ = self.gone.send(());
        Err(String::from("nothing let go of it"))
    }
}

impl Listens for Hears {
    fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        let asked = *self.asked.get_or_insert_with(Instant::now);
        self.held_since(asked)?;
        self.ready
            .recv_timeout(Duration::from_millis(5))
            .unwrap_or(Ok(false))
    }

    fn hear(&mut self, _sound: &[u8], over: &AtomicBool) -> Result<Option<Heard>, String> {
        let began = Instant::now();
        while !over.load(Ordering::Relaxed) {
            if let Ok(heard) = self.words.recv_timeout(Duration::from_millis(5)) {
                return heard.map(Some);
            }
            self.held_since(began)?;
        }
        Ok(None)
    }
}

/// What a speaker was asked, and what it has to say.
#[derive(Default)]
struct Said {
    asked: Vec<String>,
    next: VecDeque<Result<Option<Spoken>, String>>,
    ready: Option<Result<bool, String>>,
}

#[derive(Clone, Default)]
struct Says(Rc<RefCell<Said>>);

impl Speaks for Says {
    fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        self.0.borrow().ready.clone().unwrap_or(Ok(true))
    }

    fn say(&mut self, answer: &str) -> Result<(), String> {
        // As a real one does.
        if self.ready(Duration::ZERO) != Ok(true) {
            return Err(String::from("it isn't ready yet"));
        }
        self.0.borrow_mut().asked.push(format!("say {answer}"));
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        self.0.borrow_mut().asked.push(String::from("stop"));
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Spoken>, String> {
        if self.ready(Duration::ZERO) != Ok(true) {
            return Err(String::from("it isn't ready yet"));
        }
        self.0.borrow_mut().next.pop_front().unwrap_or(Ok(None))
    }
}

/// A call gone through with a clock of its own.
struct Through {
    line: Line<Says>,
    says: Says,
    ready: Sender<Result<bool, String>>,
    words: Sender<Result<Heard, String>>,
    gone: Receiver<()>,
    sent: Vec<String>,
    takes: bool,
    now: Instant,
}

const fn state(now: CallState) -> CallUpdate {
    CallUpdate::State { now }
}

const fn over(why: CallOver) -> CallUpdate {
    state(CallState::Over { why })
}

fn heard(words: &str, became: HeardWords) -> CallUpdate {
    CallUpdate::Heard {
        words: words.to_owned(),
        became,
    }
}

impl Through {
    fn new() -> Self {
        let (ready, is_ready) = channel();
        let (words, has_words) = channel();
        let (left, gone) = channel();
        let says = Says::default();
        let now = Instant::now() + Duration::from_secs(100);
        let listener = Hears {
            ready: is_ready,
            words: has_words,
            gone: left,
            asked: None,
        };
        Self {
            line: Line::new(listener, says.clone(), now).unwrap(),
            says,
            ready,
            words,
            gone,
            sent: Vec::new(),
            takes: true,
            now,
        }
    }

    /// One whose cells are ready, and that has heard a quiet second.
    fn on() -> Self {
        let mut it = Self::new();
        assert_eq!(it.until(1), [state(CallState::GettingReady)]);
        it.ready.send(Ok(true)).unwrap();
        assert_eq!(it.until(1), [state(CallState::Listening)]);
        assert_eq!(it.sounds(10, 20), []);
        it
    }

    fn step(&mut self, size: i16, came: Vec<Came>) -> Vec<CallUpdate> {
        self.now += Duration::from_millis(100);
        let (sent, takes) = (&mut self.sent, self.takes);
        self.line.sound(&tenth(size), came, self.now, &mut |words| {
            sent.push(words.to_owned());
            takes
        })
    }

    fn sounds(&mut self, tenths: usize, size: i16) -> Vec<CallUpdate> {
        (0..tenths)
            .flat_map(|_| self.step(size, Vec::new()))
            .collect()
    }

    /// Quiet until `many` updates have come, the listener's thread having its
    /// own time; or as many as came in five seconds.
    fn until(&mut self, many: usize) -> Vec<CallUpdate> {
        let began = Instant::now();
        let mut updates = Vec::new();
        while updates.len() < many && began.elapsed() < Duration::from_secs(5) {
            updates.extend(self.step(20, Vec::new()));
            std::thread::sleep(Duration::from_millis(1));
        }
        updates
    }

    fn says(&self, next: Vec<Spoken>) {
        let mut said = self.says.0.borrow_mut();
        said.next
            .extend(next.into_iter().map(|spoken| Ok(Some(spoken))));
    }

    fn asked(&self) -> Vec<String> {
        self.says.0.borrow().asked.clone()
    }
}

fn answer(text: &str) -> Vec<Came> {
    vec![Came::Answer(text.to_owned())]
}

/// Neither an answer nor what the owner said is in what a log would have.
#[test]
fn the_words_arent_in_what_a_log_would_have() {
    let shown = [Came::Answer(String::from("secret")), Came::Notice];
    assert_eq!(
        shown.map(|came| format!("{came:?}")),
        ["Answer(6 bytes)", "Notice"]
    );
    let call = Through::on();
    assert_eq!(
        format!("{:?}", call.line),
        "Line { ready: (true, true), state: Some(Listening), .. }"
    );
}

/// The cells these tests make up do as real ones do, where a call rests on it:
/// nothing is taken before they're ready, and an answer nobody wants isn't
/// waited for.
#[test]
fn the_cells_here_do_as_real_ones_do() {
    let real = |script| crate::speech_cell::Held::shell(script, std::path::Path::new("/none"));
    let (to, from, held) = real("exec sleep 60");
    let made_up = Says::default();
    made_up.0.borrow_mut().ready = Some(Ok(false));
    let speakers: [Box<dyn Speaks>; 2] = [
        Box::new(made_up),
        Box::new(SpeakerCell::over_in(to, from, held)),
    ];
    for mut speaker in speakers {
        assert_eq!(speaker.ready(Duration::ZERO), Ok(false));
        assert!(speaker.say("hi").is_err());
        assert!(speaker.next().is_err());
        assert_eq!(speaker.stop(), Ok(()));
        assert_eq!(speaker.ready(Duration::ZERO), Ok(false));
    }
    let (ready, is_ready) = channel();
    let (_words, words) = channel();
    let (gone, _) = channel();
    let made_up = Hears {
        ready: is_ready,
        words,
        gone,
        asked: None,
    };
    ready.send(Ok(true)).unwrap();
    let cell = ListenerCell::shell("printf '\\0\\0\\0\\0'; exec sleep 60");
    let listeners: [Box<dyn Listens>; 2] = [Box::new(made_up), Box::new(cell)];
    for mut listener in listeners {
        let began = Instant::now();
        while listener.ready(Duration::from_millis(50)) != Ok(true) {
            assert!(began.elapsed() < Duration::from_secs(20), "never ready");
        }
        let over = AtomicBool::new(true);
        assert!(matches!(listener.hear(b"hi", &over), Ok(None)));
    }
}

/// Nor is it sent in the chat.
#[test]
fn the_owner_ends_the_call_by_saying_so() {
    let mut it = Through::on();
    it.words
        .send(Ok(Heard::Words(String::from("End the call."))))
        .unwrap();
    assert_eq!(it.sounds(10, 3000), []);
    assert_eq!(it.until(1), [over(CallOver::Ended)]);
    assert!(it.sent.is_empty());
}

/// What's said is sent once it's been made out, and the answer is read out.
#[test]
fn a_turn_is_sent_and_its_answer_is_read_out() {
    let mut it = Through::on();
    it.words
        .send(Ok(Heard::Words(String::from("is it raining"))))
        .unwrap();
    assert_eq!(it.sounds(10, 3000), []);
    assert_eq!(
        it.until(2),
        [
            heard("is it raining", HeardWords::Sent),
            state(CallState::Working)
        ]
    );
    assert_eq!(it.sent, ["is it raining"]);
    assert_eq!(it.step(20, answer("It is.")), [state(CallState::Speaking)]);
    assert_eq!(it.asked(), ["say It is."]);
    // Half a second of sound, and it goes on for as long as that plays.
    it.says(vec![Spoken::Sound(vec![0; 24_000]), Spoken::Said]);
    assert_eq!(
        it.sounds(1, 20),
        [CallUpdate::Speech {
            seq: 0,
            data: "A".repeat(32_000)
        }]
    );
    assert_eq!(it.sounds(4, 20), []);
    assert_eq!(it.sounds(2, 20), [state(CallState::Listening)]);
}

/// Sound longer than a piece is sent in pieces, each with the next place.
#[test]
fn long_sound_is_sent_in_pieces() {
    let mut it = Through::on();
    it.step(20, answer("A long one."));
    it.says(vec![
        Spoken::Sound(vec![0; 70_000]),
        Spoken::Sound(vec![0; 3]),
    ]);
    let updates = it.sounds(1, 20);
    let pieces: Vec<(u32, usize)> = updates
        .iter()
        .filter_map(|update| match update {
            CallUpdate::Speech { seq, data } => Some((*seq, data.len())),
            CallUpdate::State { .. } | CallUpdate::Heard { .. } | CallUpdate::Hush => None,
        })
        .collect();
    // 32,768 bytes twice and the 4,464 left over, then 3: in base64.
    assert_eq!(pieces, [(0, 43_692), (1, 43_692), (2, 5_952), (3, 4)]);
    assert_eq!(updates.len(), 4);
}

/// The connection isn't filled with a whole answer's sound at once.
#[test]
fn sound_is_taken_a_little_at_a_time() {
    let mut it = Through::on();
    it.step(20, answer("A long one."));
    it.says(vec![Spoken::Sound(vec![0; 4]); 20]);
    let each: Vec<usize> = (0..4).map(|_| it.sounds(1, 20).len()).collect();
    assert_eq!(each, [8, 8, 4, 0]);
}

/// The page is told what was heard and not sent, and why.
#[test]
fn what_the_chat_doesnt_take_is_shown_as_not_sent() {
    let mut it = Through::on();
    it.takes = false;
    it.words
        .send(Ok(Heard::Words(String::from("hello"))))
        .unwrap();
    it.sounds(10, 3000);
    assert_eq!(it.until(1), [heard("hello", HeardWords::NotTaken)]);
    assert_eq!(it.sounds(3, 20), [], "nothing is being worked on");
}

/// What's left of a turn when a part of it couldn't be heard isn't sent.
#[test]
fn a_turn_with_a_part_that_isnt_heard_is_not_sent() {
    let mut it = Through::on();
    it.sounds(10, 3000);
    it.sounds(7, 20);
    it.sounds(10, 3000);
    assert_eq!(it.sounds(20, 20), []);
    for heard in [
        Heard::Not(String::from("too noisy")),
        Heard::Words(String::from("delete it")),
    ] {
        it.words.send(Ok(heard)).unwrap();
    }
    assert_eq!(it.until(1), [heard("delete it", HeardWords::SpokenOver)]);
}

/// The owner is told of a part that couldn't be heard, and the call goes on.
#[test]
fn a_part_that_isnt_heard_doesnt_end_the_call() {
    let mut it = Through::on();
    it.sounds(10, 3000);
    assert_eq!(it.sounds(20, 20), []);
    it.words
        .send(Ok(Heard::Not(String::from("too noisy"))))
        .unwrap();
    assert_eq!(it.until(1), [heard("", HeardWords::SpokenOver)]);
    it.words
        .send(Ok(Heard::Words(String::from("again"))))
        .unwrap();
    it.sounds(10, 3000);
    assert_eq!(it.until(1).first(), Some(&heard("again", HeardWords::Sent)));
    // Nothing is left waiting for words, or no answer would be read out.
    it.step(20, answer("Yes."));
    assert_eq!(it.asked(), ["say Yes."]);
}

/// A notice ends the wait for an answer, and isn't read out.
#[test]
fn a_notice_is_not_read_out() {
    let mut it = Through::on();
    it.words
        .send(Ok(Heard::Words(String::from("do it"))))
        .unwrap();
    it.sounds(10, 3000);
    it.until(2);
    assert_eq!(
        it.step(20, vec![Came::Notice]),
        [state(CallState::Listening)]
    );
    assert_eq!(it.asked(), [""; 0]);
}

/// Stopped, what's playing is hushed and no more is read out; the call is on.
#[test]
fn stopping_hushes_the_page_and_the_speaker() {
    let mut it = Through::on();
    assert_eq!(it.line.hush(it.now), [], "nothing is being read out");
    it.step(20, answer("One."));
    it.says(vec![Spoken::Sound(vec![0; 48_000])]);
    it.sounds(1, 20);
    assert_eq!(it.line.hush(it.now), [CallUpdate::Hush]);
    assert_eq!(it.asked(), ["say One.", "stop"]);
    assert_eq!(it.sounds(1, 20), [state(CallState::Listening)]);
}

/// A call whose cells never get ready is over, whichever it was, and not
/// before its time.
#[test]
fn a_call_that_never_gets_ready_is_over() {
    for (listens, why) in [
        (false, CallOver::ListenerStopped),
        (true, CallOver::SpeakerStopped),
    ] {
        let mut it = Through::new();
        let started = it.now;
        it.says.0.borrow_mut().ready = Some(Ok(!listens));
        if listens {
            it.ready.send(Ok(true)).unwrap();
            while !it.line.ready.0 {
                it.step(20, Vec::new());
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        it.now = started + Duration::from_secs(119);
        it.step(3000, Vec::new());
        assert!(!it.line.over(), "{why:?}");
        it.now = started + Duration::from_millis(119_900);
        assert_eq!(it.step(3000, Vec::new()), [over(why)]);
        assert!(it.line.over());
    }
}

/// An answer that comes while the cells get ready is read out once both are,
/// and not if the owner wants no more of it before then.
#[test]
fn an_answer_waits_for_the_cells() {
    for hushed in [false, true] {
        let mut it = Through::new();
        it.says.0.borrow_mut().ready = Some(Ok(false));
        let getting_ready = [state(CallState::GettingReady)];
        assert_eq!(it.step(20, answer("Early.")), getting_ready);
        it.ready.send(Ok(true)).unwrap();
        while !it.line.ready.0 {
            assert_eq!(it.sounds(1, 20), []);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(it.asked(), [""; 0]);
        if hushed {
            it.line.hush(it.now);
        }
        it.says.0.borrow_mut().ready = Some(Ok(true));
        it.sounds(1, 20);
        let expected: &[&str] = if hushed { &[] } else { &["say Early."] };
        assert_eq!(it.asked(), expected);
    }
}

/// What's said while the cells get ready is heard once they are: the whole of
/// it then, or its end after that.
#[test]
fn what_is_said_as_they_get_ready_is_heard() {
    for is_said_by_then in [true, false] {
        let mut it = Through::new();
        it.says.0.borrow_mut().ready = Some(Ok(false));
        assert_eq!(it.sounds(10, 20), [state(CallState::GettingReady)]);
        assert_eq!(it.sounds(15, 3000), []);
        it.says.0.borrow_mut().ready = Some(Ok(true));
        let tenths = if is_said_by_then { 30 } else { 0 };
        assert_eq!(it.sounds(tenths, 20), []);
        it.ready.send(Ok(true)).unwrap();
        while !it.line.ready.0 {
            it.step(3000 * i16::from(!is_said_by_then), Vec::new());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(it.line.state, Some(CallState::Listening));
        assert!(it.sent.is_empty(), "nothing was made out yet");
        let words = String::from("what I said at once");
        it.words.send(Ok(Heard::Words(words.clone()))).unwrap();
        let sent = heard(&words, HeardWords::Sent);
        assert_eq!(it.until(2), [sent, state(CallState::Working)]);
        assert_eq!(it.sent, [words]);
    }
}

/// Ten minutes in which nobody says anything end the call, and what's said
/// starts them again.
#[test]
fn a_long_silence_ends_the_call() {
    let mut it = Through::on();
    let quiet = it.now;
    it.now = quiet + Duration::from_secs(590);
    it.words
        .send(Ok(Heard::Words(String::from("hello"))))
        .unwrap();
    it.sounds(10, 3000);
    it.until(2);
    it.now += Duration::from_secs(1200);
    assert_eq!(it.step(20, Vec::new()), [], "the agent is at work");
    it.step(20, vec![Came::Notice]);
    let quiet = it.now;
    it.now = quiet + Duration::from_secs(599);
    assert_eq!(it.sounds(5, 20), []);
    it.now = quiet + Duration::from_millis(599_900);
    assert_eq!(it.step(20, Vec::new()), [over(CallOver::LongSilence)]);
    assert!(it.line.over());
}

/// Its cells end after an hour: before that it's over, between things said if
/// it can be.
#[test]
fn a_call_is_over_before_its_hour() {
    let mut it = Through::on();
    let began = it.line.began;
    it.now = began + Duration::from_secs(3_299);
    it.step(20, answer("A long one."));
    it.now = began + Duration::from_secs(3_400);
    it.step(20, Vec::new());
    assert!(!it.line.over(), "an answer is being read out");
    let mut other = Through::on();
    std::mem::swap(&mut it, &mut other);
    let began = it.line.began;
    it.line.said = began + Duration::from_secs(3_299);
    it.now = began + Duration::from_millis(3_299_800);
    assert_eq!(it.step(20, Vec::new()), []);
    assert_eq!(it.step(20, Vec::new()), [over(CallOver::TooLong)]);
    other.now = other.line.began + Duration::from_millis(3_479_800);
    assert_eq!(other.step(20, Vec::new()), []);
    assert_eq!(other.step(20, Vec::new()), [over(CallOver::TooLong)]);
}

/// What ends a cell ends the call, and the page is told once which it was.
#[test]
fn a_cell_that_stops_ends_the_call() {
    let no = || String::from("no");
    let mut it = Through::new();
    assert_eq!(it.until(1), [state(CallState::GettingReady)]);
    it.ready.send(Err(no())).unwrap();
    assert_eq!(it.until(1), [over(CallOver::ListenerStopped)]);
    let mut it = Through::on();
    it.words.send(Err(no())).unwrap();
    it.sounds(10, 3000);
    assert_eq!(it.until(1), [over(CallOver::ListenerStopped)]);
    assert_eq!(it.sounds(10, 3000), [], "it's over once");
    let mut it = Through::on();
    it.says.0.borrow_mut().next.push_back(Err(no()));
    assert_eq!(it.sounds(5, 20), [over(CallOver::SpeakerStopped)]);
    assert_eq!(it.line.hush(it.now), []);
    assert_eq!(it.line.end_for(CallOver::Ended), []);
    let mut it = Through::new();
    it.says.0.borrow_mut().ready = Some(Err(no()));
    assert_eq!(it.step(20, Vec::new()), [over(CallOver::SpeakerStopped)]);
}

/// The listener's thread ends with what ends its cell, whatever it's still given.
#[test]
fn a_listener_that_stops_is_given_no_more() {
    let (ready, is_ready) = channel();
    let (words, has_words) = channel();
    let (left, _gone) = channel();
    let (give, given) = channel();
    let (tells, told) = channel();
    let listener = Hears {
        ready: is_ready,
        words: has_words,
        gone: left,
        asked: None,
    };
    ready.send(Ok(true)).unwrap();
    words.send(Err(String::from("no"))).unwrap();
    words.send(Ok(Heard::Words(String::from("late")))).unwrap();
    give.send(tenth(3000)).unwrap();
    give.send(tenth(3000)).unwrap();
    drop(give);
    listen(listener, &given, &tells, &AtomicBool::new(false));
    drop(tells);
    let told: Vec<Told> = told.iter().collect();
    assert!(matches!(told.as_slice(), [Told::Ready, Told::Over(why)] if why == "no"));
}

/// A listening cell hears as a call has it.
#[test]
fn a_real_listener_hears_for_a_call() {
    // Ready; then, given "\x02ab", the words "hi".
    let script = "printf '\\0\\0\\0\\0'; head -c 6 > /dev/null; printf '\\3\\0\\0\\0\\0hi'; \
                  cat > /dev/null; true";
    let mut cell = ListenerCell::shell(script);
    assert_eq!(Listens::ready(&mut cell, Duration::from_secs(20)), Ok(true));
    let heard = Listens::hear(&mut cell, b"ab", &AtomicBool::new(false));
    assert_eq!(heard, Ok(Some(Heard::Words(String::from("hi")))));
}

/// More said than the listener can keep up with ends the call.
#[test]
fn a_call_too_far_behind_is_over() {
    let mut it = Through::on();
    let mut seconds = 0;
    let updates = loop {
        assert_eq!(it.sounds(100, 3000), []);
        seconds += 10;
        let updates = it.sounds(20, 20);
        if !updates.is_empty() || seconds > 200 {
            break updates;
        }
    };
    assert_eq!(updates, [over(CallOver::TooFarBehind)]);
    assert_eq!(seconds, 90, "a minute and a half may wait");
}

/// A call that ended in the middle of an answer plays and stops no more.
#[test]
fn a_call_thats_over_is_not_hushed() {
    let mut it = Through::on();
    it.step(20, answer("One."));
    it.says(vec![Spoken::Sound(vec![0; 48_000])]);
    it.sounds(1, 20);
    assert_eq!(it.line.end_for(CallOver::Ended), [over(CallOver::Ended)]);
    assert_eq!(it.line.hush(it.now), []);
    assert_eq!(it.asked(), ["say One."]);
}

/// Ended, the call says so once, and its listener is let go of: one still
/// getting ready too.
#[test]
fn an_ended_call_lets_its_cells_go() {
    let mut it = Through::on();
    assert_eq!(it.line.end_for(CallOver::Paused), [over(CallOver::Paused)]);
    assert_eq!(it.line.end_for(CallOver::Ended), []);
    // And one that's making out what was said, which nobody will tell it.
    let mut busy = Through::on();
    busy.sounds(10, 3000);
    busy.sounds(20, 20);
    for mut it in [it, Through::new(), busy] {
        let (_, unused) = channel();
        let gone = std::mem::replace(&mut it.gone, unused);
        // Its words may still come, and it's let go of all the same.
        let _words = it.words.clone();
        drop(it);
        // It has gone by now: another call may start.
        assert_eq!(gone.try_recv(), Err(TryRecvError::Disconnected));
    }
}
