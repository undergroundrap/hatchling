use super::*;

/// The sound of `parts` fiftieths of a second, `size` strong.
fn sound(parts: usize, size: i16) -> Vec<u8> {
    let pair = [size.to_le_bytes(), size.wrapping_neg().to_le_bytes()].concat();
    pair.repeat(parts * PART / 4)
}

const SPEECH: i16 = 3000;
const ROOM: i16 = 20;

/// A microphone that's heard as it records, from `start`.
struct Call {
    ear: Ear,
    now: Instant,
}

impl Call {
    fn new() -> Self {
        let mut call = Self {
            ear: Ear::default(),
            now: Instant::now() + Duration::from_secs(100),
        };
        assert_eq!(call.records(50, ROOM), []);
        call
    }

    /// `parts` more are recorded, and come at once, a tenth of a second at a
    /// time.
    fn records(&mut self, parts: usize, size: i16) -> Vec<Turn> {
        let mut turns = Vec::new();
        for piece in sound(parts, size).chunks(PART * 5) {
            self.now += lasts(u64::try_from(piece.len()).unwrap());
            turns.extend(self.ear.hear(piece, self.now));
        }
        turns
    }
}

/// For each of `turns`, how many parts of it are as strong as speech: none, for
/// its end.
fn spoken(turns: &[Turn]) -> Vec<usize> {
    let loud = |sound: &Vec<u8>| {
        sound
            .chunks(PART)
            .filter(|part| strength(part) >= LOUD)
            .count()
    };
    let each = turns.iter().map(|turn| match turn {
        Turn::Part(sound) => loud(sound),
        Turn::Over => 0,
    });
    each.collect()
}

/// A short pause hands over what there is, and the turn goes on.
#[test]
fn a_turn_ends_with_a_pause() {
    let mut call = Call::new();
    assert!(!call.ear.in_turn());
    assert_eq!(call.records(30, SPEECH), []);
    assert!(call.ear.in_turn());
    // A breath isn't even a short one.
    assert_eq!(call.records(PAUSE - 5, ROOM), []);
    assert_eq!(call.records(20, SPEECH), []);
    let turns = call.records(END - 5, ROOM);
    assert_eq!(spoken(&turns), [50]);
    // With a little from before it, as a word starts softly.
    let whole = (15 + 30 + PAUSE - 5 + 20 + PAUSE) * PART;
    assert!(matches!(turns.first(), Some(Turn::Part(sound)) if sound.len() == whole));
    assert!(call.ear.in_turn());
    assert_eq!(call.records(40, SPEECH), []);
    assert_eq!(spoken(&call.records(END - 5, ROOM)), [40]);
    assert!(call.ear.in_turn());
    assert_eq!(call.records(5, ROOM), [Turn::Over]);
    assert!(!call.ear.in_turn());
    assert_eq!(call.records(200, ROOM), []);
}

#[test]
fn a_click_isnt_a_turn_and_one_word_is() {
    let mut call = Call::new();
    assert_eq!(call.records(LEAST - 1, SPEECH), []);
    assert_eq!(call.records(END, ROOM), []);
    assert_eq!(call.records(LEAST, SPEECH), []);
    assert_eq!(spoken(&call.records(END, ROOM)), [LEAST, 0]);
}

/// A fan is the room, however loud, and a voice over it is still one.
#[test]
fn a_loud_room_isnt_a_turn() {
    let mut call = Call::new();
    call.records(1500, 400);
    assert_eq!(call.records(500, 400), []);
    assert!(!call.ear.in_turn());
    call.records(30, SPEECH);
    assert_eq!(call.records(END, 400).len(), 2);
}

/// Someone who stops just as the minute is up has ended their turn too.
#[test]
fn a_minute_is_the_most_at_once() {
    let mut call = Call::new();
    let mut turns = Vec::new();
    while turns.is_empty() {
        // Words, and the moments between them.
        turns = call.records(20, SPEECH);
        turns.extend(call.records(5, ROOM));
        assert!(call.ear.turn.len() <= MOST);
    }
    assert!(matches!(turns.as_slice(), [Turn::Part(sound)] if sound.len() == MOST));
    assert!(call.ear.in_turn());
    let turns = call.records(END + 5, ROOM);
    assert_eq!(turns.last(), Some(&Turn::Over), "{turns:?}");
    assert!(!call.ear.in_turn());
}

/// The rule: what the app says, played back into the microphone, is never a
/// turn, nor is what the owner says meanwhile.
#[test]
fn nothing_is_heard_while_it_speaks() {
    let mut call = Call::new();
    // It cuts into a turn: none of that is heard either, and what was handed
    // over of it has no end.
    call.records(30, SPEECH);
    assert_eq!(call.records(PAUSE, ROOM).len(), 1);
    call.records(30, SPEECH);
    call.ear.speaks(call.now + Duration::from_secs(2));
    assert!(!call.ear.in_turn());
    assert_eq!(call.records(50, SPEECH), []);
    // More is sent as it goes on.
    call.ear.speaks(call.now + Duration::from_secs(3));
    // A shorter time doesn't make it less.
    call.ear.speaks(call.now);
    assert_eq!(call.records(150, SPEECH), []);
    // The room still has it for a moment.
    assert_eq!(call.records(25, SPEECH), []);
    assert!(!call.ear.in_turn());
    assert_eq!(call.records(END * 2, ROOM), []);
    call.records(30, SPEECH);
    assert_eq!(call.records(END, ROOM).len(), 2);
}

#[test]
fn what_was_said_over_it_isnt_heard_and_what_comes_after_is() {
    let mut call = Call::new();
    call.ear.speaks(call.now + Duration::from_secs(60));
    call.records(50, SPEECH);
    call.ear.hushed(call.now);
    assert_eq!(call.records(30, SPEECH), []);
    assert!(!call.ear.in_turn());
    call.records(40, SPEECH);
    assert_eq!(spoken(&call.records(END, ROOM)), [40, 0]);
}

/// The page was held up while the app spoke, and sends what it recorded of that
/// once it's long over.
#[test]
fn what_comes_late_is_known_to() {
    let mut call = Call::new();
    call.ear.speaks(call.now + Duration::from_secs(2));
    let mut held = sound(100, SPEECH);
    held.extend(sound(400, ROOM));
    call.now += Duration::from_secs(10);
    let turns: Vec<_> = held
        .chunks(PART * 5)
        .flat_map(|piece| call.ear.hear(piece, call.now))
        .collect();
    assert_eq!(turns, []);
    // And then it's heard as before.
    call.records(30, SPEECH);
    assert_eq!(call.records(END, ROOM).len(), 2);
}

/// With the microphone let go of, no sound comes, and that isn't lateness.
#[test]
fn a_new_recording_is_heard_at_once() {
    let mut call = Call::new();
    call.records(10, SPEECH);
    call.ear.let_go();
    assert!(!call.ear.in_turn());
    call.ear.speaks(call.now + Duration::from_secs(1));
    call.now += Duration::from_secs(60);
    call.records(30, SPEECH);
    assert_eq!(call.records(END, ROOM).len(), 2);
}

/// However it's cut, the same is heard.
#[test]
fn a_piece_may_be_of_any_length() {
    let all = [sound(50, ROOM), sound(30, SPEECH), sound(90, ROOM)].concat();
    let heard = |size: usize| {
        let mut ear = Ear::default();
        let now = Instant::now();
        let turns = all.chunks(size).flat_map(|piece| ear.hear(piece, now));
        turns.collect::<Vec<_>>()
    };
    assert_eq!(heard(all.len()).len(), 2);
    for size in [1, 2, 7, PART - 1, PART + 3] {
        assert_eq!(heard(size), heard(all.len()), "{size}");
    }
}

#[test]
fn the_sound_isnt_in_what_a_log_would_have() {
    let shown = [Turn::Part(vec![1; 4]), Turn::Over].map(|turn| format!("{turn:?}"));
    assert_eq!(shown, ["Part(4 bytes)", "Over"]);
    let mut call = Call::new();
    call.records(30, SPEECH);
    let shown = format!("{:?}", call.ear);
    assert!(shown.len() < 60, "{shown}");
}
