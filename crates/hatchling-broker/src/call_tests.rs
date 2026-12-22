use super::*;

/// A tenth of a second of the microphone's sound, `size` strong.
fn tenth(size: i16) -> Vec<u8> {
    let pair = [size.to_le_bytes(), size.wrapping_neg().to_le_bytes()].concat();
    pair.repeat(800)
}

/// A call gone through with a clock of its own.
struct Through {
    call: Call,
    now: Instant,
}

impl Through {
    fn new() -> Self {
        let mut it = Self {
            call: Call::default(),
            now: Instant::now() + Duration::from_secs(100),
        };
        assert_eq!(it.quiet(10), []);
        it
    }

    fn records(&mut self, tenths: usize, size: i16) -> Vec<Do> {
        let mut to_do = Vec::new();
        for _ in 0..tenths {
            self.now += Duration::from_millis(100);
            to_do.extend(self.call.heard(&tenth(size), self.now));
        }
        to_do
    }

    fn talks(&mut self, tenths: usize) -> Vec<Do> {
        self.records(tenths, 3000)
    }

    fn quiet(&mut self, tenths: usize) -> Vec<Do> {
        self.records(tenths, 20)
    }

    /// The owner says something and is done. It isn't words yet.
    fn says_it(&mut self) {
        assert_eq!(self.talks(5), []);
        assert!(matches!(self.quiet(17).as_slice(), [Do::Hear(_)]));
    }

    fn words(&mut self, words: &str) -> Vec<Do> {
        self.call.words(words, self.now)
    }

    /// An answer of `tenths`, all of whose sound comes at once.
    fn reads(&mut self, tenths: usize) {
        let sound = vec![1; 4800 * tenths];
        let played = self.call.sound(sound.clone(), self.now);
        assert_eq!(played, [Do::Play(sound)]);
        assert_eq!(self.call.said(self.now), []);
    }
}

fn send(words: &str) -> Vec<Do> {
    vec![Do::Send(String::from(words))]
}

fn say(answer: &str) -> Vec<Do> {
    vec![Do::Say(String::from(answer))]
}

#[test]
fn what_is_said_is_sent_and_the_answer_read_out() {
    let mut it = Through::new();
    it.says_it();
    assert_eq!(it.words(" What's the time? "), send("What's the time?"));
    assert!(!it.call.speaking());
    assert_eq!(it.call.due(), None);
    let answer = it.call.answer(String::from("Noon."), it.now);
    assert_eq!(answer, say("Noon."));
    assert!(it.call.speaking());
    it.reads(10);
    // What the microphone has of it is nobody's.
    assert_eq!(it.call.due(), Some(it.now + Duration::from_secs(1)));
    assert_eq!(it.talks(9), []);
    assert!(it.call.speaking());
    assert_eq!(it.talks(7), []);
    assert!(!it.call.speaking());
    assert_eq!(it.quiet(30), []);
    it.says_it();
    assert_eq!(it.words("Thanks."), send("Thanks."));
}

/// A turn is one message, though it was turned into words a part at a time, and
/// whenever those come.
#[test]
fn a_turn_is_one_message() {
    let mut it = Through::new();
    it.talks(5);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    assert_eq!(it.words("Move it"), []);
    it.talks(5);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    assert_eq!(it.quiet(10), []);
    // The next turn's words don't go with this one's.
    it.says_it();
    assert_eq!(it.words("to Friday."), send("Move it to Friday."));
    assert_eq!(it.words("Please."), send("Please."));
}

#[test]
fn a_noise_is_no_message() {
    let mut it = Through::new();
    it.says_it();
    assert_eq!(it.words("  "), []);
    // And it's in nobody's way.
    let answer = it.call.answer(String::from("Done."), it.now);
    assert_eq!(answer, say("Done."));
}

/// An answer waits for the owner to finish, and for that to be sent.
#[test]
fn nothing_is_read_out_over_the_owner() {
    let mut it = Through::new();
    it.talks(3);
    assert_eq!(it.call.answer(String::from("One."), it.now), []);
    assert_eq!(it.call.answer(String::from("Two."), it.now), []);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    assert_eq!(it.words("And"), []);
    it.talks(3);
    assert!(matches!(it.quiet(17).as_slice(), [Do::Hear(_)]));
    let both = [send("And that."), say("One.")].concat();
    assert_eq!(it.words("that."), both);
    // One at a time.
    it.reads(10);
    assert_eq!(it.call.next(it.now), []);
    let due = it.call.due().unwrap();
    assert_eq!(it.call.next(due), say("Two."));
}

/// Between an answer being given to the speaker and its first sound, the owner
/// may begin. What was heard of that is shown, and never sent.
#[test]
fn what_the_app_spoke_over_is_shown_and_not_sent() {
    let mut it = Through::new();
    it.call.answer(String::from("One."), it.now);
    it.talks(5);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    it.talks(5);
    it.reads(10);
    let shown = vec![Do::Show(String::from("Delete"))];
    assert_eq!(it.words("Delete"), shown);
    assert_eq!(it.quiet(40), []);
    // One that was over isn't lost, though its words come later.
    it.call.answer(String::from("Two."), it.now);
    it.says_it();
    it.reads(10);
    assert_eq!(it.words("Keep it."), send("Keep it."));
}

#[test]
fn a_stop_ends_it_all_and_its_sound_is_dropped() {
    let mut it = Through::new();
    assert_eq!(it.call.stop(it.now), [], "nothing was being said");
    it.call.answer(String::from("One."), it.now);
    it.call.answer(String::from("Two."), it.now);
    it.reads(600);
    it.quiet(10);
    assert_eq!(it.call.stop(it.now), [Do::Stop]);
    assert!(!it.call.speaking() && it.call.is_quiet());
    assert_eq!(it.call.due(), None);
    // What was on its way.
    assert_eq!(it.call.sound(vec![1; 4800], it.now), []);
    assert_eq!(it.call.said(it.now), []);
    // The owner is heard again in a moment, and not in a minute.
    assert_eq!(it.quiet(7), []);
    it.says_it();
    assert_eq!(it.words("Shorter."), send("Shorter."));
    let answer = it.call.answer(String::from("Three."), it.now);
    assert_eq!(answer, say("Three."));
}

/// Stopped before its first sound, an answer leaves nothing half said: what the
/// owner had begun is shown, and isn't joined to what they say next.
#[test]
fn a_stop_ends_what_was_being_said() {
    let mut it = Through::new();
    it.call.answer(String::from("One."), it.now);
    it.talks(5);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    assert_eq!(it.call.stop(it.now), [Do::Stop]);
    assert_eq!(it.words("Delete"), [Do::Show(String::from("Delete"))]);
    let answer = it.call.answer(String::from("Two."), it.now);
    assert_eq!(answer, say("Two."));
    it.call.stop(it.now);
    it.quiet(10);
    it.says_it();
    assert_eq!(it.words("Keep it."), send("Keep it."));
    // Made out before the stop, it's shown at once.
    it.call.answer(String::from("Three."), it.now);
    it.talks(5);
    it.quiet(10);
    assert_eq!(it.words("And"), []);
    let both = [Do::Stop, Do::Show(String::from("And"))];
    assert_eq!(it.call.stop(it.now), both);
}

/// Sound that comes as it's needed is as long as all of it, and what comes late
/// is played from when it comes.
#[test]
fn it_speaks_until_the_last_of_its_sound_is_over() {
    let mut it = Through::new();
    it.call.answer(String::from("One."), it.now);
    let began = it.now;
    let tenth = Duration::from_millis(100);
    it.call.sound(vec![1; 4800], began);
    it.call.sound(vec![1; 4800], began + tenth / 2);
    assert_eq!(it.call.due(), None, "there may be more");
    assert_eq!(it.call.next(began + tenth * 9), []);
    assert!(it.call.speaking());
    it.call.sound(vec![1; 4800], began + tenth * 9);
    it.call.said(began + tenth * 9);
    assert_eq!(it.call.due(), Some(began + tenth * 10));
}

/// An answer with nothing to say in it has no sound.
#[test]
fn an_answer_without_sound_is_over_at_once() {
    let mut it = Through::new();
    it.call.answer(String::from("```"), it.now);
    it.call.answer(String::from("Two."), it.now);
    assert_eq!(it.call.said(it.now), say("Two."));
}

#[test]
fn a_listener_that_doesnt_keep_up_ends_it() {
    let mut it = Through::new();
    // A minute and a half of it waits, however many times it was said in: not
    // one more.
    let one = {
        assert_eq!(it.talks(5), []);
        let said = it.quiet(17);
        let [Do::Hear(sound)] = said.as_slice() else {
            unreachable!("{said:?}")
        };
        sound.len()
    };
    for _ in 1..WAITING / one {
        it.says_it();
    }
    it.talks(5);
    assert_eq!(it.quiet(17), [Do::End]);
    // What was made into words waits no more.
    let mut it = Through::new();
    for _ in 0..2 * WAITING / one {
        it.says_it();
        assert_eq!(it.words("yes"), send("yes"));
    }
}

/// As much as may wait, to the byte, doesn't end it.
#[test]
fn as_much_as_may_wait_does() {
    let mut it = Through::new();
    let says = |it: &mut Through, tenths: usize| {
        assert_eq!(it.talks(tenths), []);
        let said = it.quiet(17);
        let [Do::Hear(sound)] = said.as_slice() else {
            unreachable!("{said:?}")
        };
        sound.len()
    };
    let one = says(&mut it, 5);
    let mut left = WAITING - one;
    while left >= 2 * one {
        left -= says(&mut it, 5);
    }
    // One that's longer by what's left over fills it.
    let more = (left - one) / tenth(0).len();
    assert_eq!(says(&mut it, 5 + more), left);
    it.talks(5);
    assert_eq!(it.quiet(17), [Do::End]);
}

/// However much is made out of what was said, each message is one the chat takes.
#[test]
fn someone_who_goes_on_is_sent_as_more_than_one() {
    let mut it = Through::new();
    // Three parts of one turn, all of them waiting for their words.
    for _ in 0..3 {
        assert_eq!(it.talks(5), []);
        assert!(matches!(it.quiet(7).as_slice(), [Do::Hear(_)]));
    }
    let long = "a".repeat(8_000);
    assert_eq!(it.words(&long), []);
    let two = format!("{long} {long}");
    assert_eq!(it.words(&long), []);
    assert_eq!(it.words(&long), send(&two));
    assert!(two.len() <= hatchling_channel::MAX_INGRESS_TEXT_BYTES);
    // The rest of it goes on until the turn is over.
    it.says_it();
    let last = format!("{long} b");
    assert_eq!(it.words("b"), send(&last));
    it.says_it();
    assert_eq!(it.words("c"), send("c"));
}

/// What couldn't be made out could have been "Don't", so the rest isn't sent.
#[test]
fn a_turn_with_a_gap_is_shown_and_not_sent() {
    for rest in ["delete it", "End the call"] {
        let mut it = Through::new();
        assert_eq!(it.talks(5), []);
        assert!(matches!(it.quiet(7).as_slice(), [Do::Hear(_)]));
        it.says_it();
        it.says_it();
        assert_eq!(it.call.missed(it.now), []);
        assert_eq!(it.words(rest), [Do::Show(String::from(rest))]);
        assert_eq!(it.words("Keep it"), send("Keep it"));
    }
}

/// Something that couldn't be made out, with nothing waited for, is no part of
/// what the owner is still saying.
#[test]
fn a_gap_nothing_waits_for_spoils_no_turn() {
    let mut it = Through::new();
    assert_eq!(it.talks(5), []);
    assert!(matches!(it.quiet(7).as_slice(), [Do::Hear(_)]));
    assert_eq!(it.words("Move it"), []);
    assert_eq!(it.call.missed(it.now), []);
    it.says_it();
    assert_eq!(it.words("to Friday."), send("Move it to Friday."));
}

/// A turn nothing at all was made out of is told too: its owner waits for an
/// answer to it.
#[test]
fn a_turn_nothing_was_made_out_of_is_told() {
    let mut it = Through::new();
    it.says_it();
    assert_eq!(it.call.missed(it.now), [Do::Show(String::new())]);
    assert_eq!(it.call.missed(it.now), []);
    it.says_it();
    assert_eq!(it.words(""), []);
}

/// A message is sent as it's full, whatever more of the turn is waited for, and
/// what's left of it comes before the next turn.
#[test]
fn what_is_left_over_is_the_next_message() {
    let mut it = Through::new();
    for _ in 0..3 {
        assert_eq!(it.talks(5), []);
        assert!(matches!(it.quiet(7).as_slice(), [Do::Hear(_)]));
    }
    it.says_it();
    it.says_it();
    let long = "a".repeat(8_000);
    assert_eq!(it.words(&long), []);
    assert_eq!(it.words(&long), []);
    assert_eq!(it.words(&long), send(&format!("{long} {long}")));
    assert_eq!(it.words("b"), send(&format!("{long} b")));
    assert_eq!(it.words("c"), send("c"));
}

/// The most there can be in one message, to the byte, and more than one turn's.
#[test]
fn a_message_is_never_more_than_the_chat_takes() {
    for (more, whole) in [(WORDS - 11, true), (WORDS - 10, false)] {
        let mut it = Through::new();
        assert_eq!(it.talks(5), []);
        assert!(matches!(it.quiet(7).as_slice(), [Do::Hear(_)]));
        it.says_it();
        let (first, then) = ("a".repeat(10), "b".repeat(more));
        assert_eq!(it.words(&first), []);
        let sent = it.words(&then);
        if whole {
            let all = format!("{first} {then}");
            assert_eq!(all.len(), WORDS);
            assert_eq!(sent, send(&all));
        } else {
            assert_eq!(sent, [send(&first), send(&then)].concat());
        }
    }
}

#[test]
fn saying_so_ends_the_call_and_is_no_message() {
    for words in ["End the call.", "end call", "Hang up!", " End, this call "] {
        let mut it = Through::new();
        it.says_it();
        assert_eq!(it.words(words), [Do::HangUp], "{words}");
    }
    for words in [
        "When does the call end?",
        "End the call with Sam.",
        "the call",
    ] {
        let mut it = Through::new();
        it.says_it();
        assert_eq!(it.words(words), send(words));
    }
    // Spoken over, the rest of it wasn't heard: it could have been anything.
    let mut it = Through::new();
    it.call.answer(String::from("One."), it.now);
    it.talks(5);
    assert!(matches!(it.quiet(10).as_slice(), [Do::Hear(_)]));
    it.call.stop(it.now);
    let shown = Do::Show(String::from("End the call"));
    assert_eq!(it.words("End the call"), [shown]);
}

#[test]
fn what_is_said_isnt_in_what_a_log_would_have() {
    let secret = String::from("secret");
    let all = [
        Do::Hear(vec![7; 6]),
        Do::Send(secret.clone()),
        Do::Show(secret.clone()),
        Do::Say(secret),
        Do::Play(vec![7; 6]),
        Do::Stop,
        Do::End,
        Do::HangUp,
    ];
    let shown = all.map(|it| format!("{it:?}").replace("(6 bytes)", ""));
    let names = [
        "Hear", "Send", "Show", "Say", "Play", "Stop", "End", "HangUp",
    ];
    assert_eq!(shown, names);
    let mut it = Through::new();
    it.call.answer(String::from("secret"), it.now);
    assert_eq!(format!("{:?}", it.call), "Call { speaking: true, .. }");
}
