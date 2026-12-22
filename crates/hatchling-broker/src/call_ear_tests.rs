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

/// While the microphone is muted there's no sound at all, and after it the room is
/// still the room.
#[test]
fn a_room_is_known_after_it_was_muted() {
    let mut call = Call::new();
    call.records(1500, 400);
    call.records(END, 400);
    assert_eq!(call.records(500, 0), []);
    assert_eq!(call.records(500, 400), []);
    assert!(!call.ear.in_turn());
    // Muted before it was ever heard, what's loud in it is known in seconds.
    let mut call = Call::new();
    call.ear = Ear::default();
    assert_eq!(call.records(500, 0), []);
    call.records(400, 400);
    call.records(END, 400);
    assert!(!call.ear.in_turn());
    assert_eq!(call.records(500, 400), []);
    // And someone who speaks first is heard.
    let mut call = Call::new();
    call.ear = Ear::default();
    assert_eq!(call.records(500, 0), []);
    call.records(20, 3000);
    assert!(call.ear.in_turn());
    // Softly too: before the room is known, what's only just loud isn't it.
    let mut call = Call::new();
    call.ear = Ear::default();
    assert_eq!(call.records(500, 0), []);
    call.records(20, 300);
    assert!(call.ear.in_turn());
}

/// A room that gets louder is known to be by a little with each part, so that a
/// voice isn't taken for one.
#[test]
fn a_louder_room_is_found_slowly() {
    let mut call = Call::new();
    call.ear = Ear::default();
    call.records(1, ROOM);
    assert_eq!(call.ear.room, Some(403));
    call.records(1, SPEECH);
    assert_eq!(call.ear.room, Some(406));
    call.records(1, ROOM);
    assert_eq!(call.ear.room, Some(403));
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

/// Nothing of what came before the app spoke is put before what's said after it:
/// not what was begun, nor the quiet, nor less than a whole part.
#[test]
fn what_came_before_it_spoke_is_dropped() {
    for begun in [0, 30] {
        let mut call = Call::new();
        assert_eq!(call.records(begun, SPEECH), []);
        assert_eq!(call.ear.in_turn(), begun > 0);
        let less = [1_u8; 100];
        call.now += lasts(100);
        assert_eq!(call.ear.hear(&less, call.now), []);
        call.ear.speaks(call.now);
        assert!(!call.ear.in_turn());
        assert_eq!(call.records(30, ROOM), []);
        assert_eq!(call.records(40, SPEECH), []);
        let whole = [sound(40, SPEECH), sound(PAUSE, ROOM)].concat();
        assert_eq!(call.records(END, ROOM), [Turn::Part(whole), Turn::Over]);
    }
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

/// A PC that slept, or a microphone that was taken out, recorded nothing, and
/// what comes after isn't late for long.
#[test]
fn what_wasnt_recorded_doesnt_make_the_rest_late() {
    let mut call = Call::new();
    call.now += Duration::from_secs(600);
    call.ear.speaks(call.now);
    call.records(150, ROOM);
    call.records(30, SPEECH);
    assert_eq!(call.records(END, ROOM).len(), 2);
}

/// Sound is still steady with [`APART`] between two pieces, and with [`AHEAD`]
/// of it early, and not with any more.
#[test]
fn sound_is_steady_to_the_very_limit() {
    let nothing = Duration::ZERO;
    let more = Duration::from_micros(125);
    // How long each of the first ones waits, and how much is early by then.
    for (apart, early, is_steady) in [
        (APART, nothing, true),
        (APART + more, nothing, false),
        (APART, AHEAD, true),
        (APART, AHEAD + more, false),
    ] {
        let mut ear = Ear::default();
        let start = Instant::now() + Duration::from_secs(100);
        let mut took = nothing;
        assert_eq!(ear.steadily(start, start), None);
        let mut said = None;
        while took < STEADY {
            took += apart;
            // 32 bytes last a millisecond, so `more` is 4 of them.
            ear.came = u64::try_from((took + early).as_micros() * 32 / 1000).unwrap();
            let steady = ear.steadily(start, start + took);
            said = said.or(steady);
        }
        assert_eq!(
            said.is_some(),
            is_steady,
            "{apart:?} apart, {early:?} early"
        );
    }
}

/// One piece a little late doesn't make the rest later than it was, whichever
/// it is.
#[test]
fn it_goes_by_the_least_late() {
    for on_time in 0..40 {
        let mut call = Call::new();
        let began = call.ear.began;
        call.records(on_time * 5, ROOM);
        call.now += Duration::from_millis(400);
        call.records(5, ROOM);
        assert_eq!(call.ear.began, began, "{on_time}");
    }
}

/// Nor do two, the first of a stretch and its last: one between them came as it
/// was recorded, and says when the recording began.
#[test]
fn it_goes_by_the_least_late_of_a_whole_stretch() {
    let began = Instant::now() + Duration::from_secs(100);
    let mut ear = Ear::default();
    let quiet = sound(5, ROOM);
    for piece in 1..=22_u32 {
        let recorded = Duration::from_millis(100) * piece;
        let came = match piece {
            1 | 2 => Duration::from_millis(300),
            22 => recorded + Duration::from_millis(200),
            _ => recorded,
        };
        ear.hear(&quiet, began + came);
        if piece > 2 {
            assert_eq!(ear.began, Some(began), "{piece}");
        }
    }
    assert!(ear.steady.is_some_and(|stretch| stretch.before == ear.came));
}

/// A recording of ten minutes, as it might come: held up for a while and then
/// all at once, or a few pieces at a time and held up again, or not recorded at
/// all, while the app speaks now and then. No
/// sound of its speech is ever heard, and most of the rest is.
#[test]
fn however_it_comes_nothing_the_app_says_is_heard() {
    let mut seed = 7_u64;
    let mut random = |most: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % most
    };
    let piece = Duration::from_millis(100);
    let (quiet, loud) = (sound(5, ROOM), sound(5, SPEECH));
    let (mut said, mut heard) = (0, 0);
    for _ in 0..10 {
        let mut ear = Ear::default();
        let mut now = Instant::now() + Duration::from_secs(100);
        let (mut until, mut free) = (now, now + Duration::from_secs(3));
        let mut held = VecDeque::new();
        let mut at_once = usize::MAX;
        for _ in 0..6000 {
            now += piece;
            match random(400) {
                0 => {
                    free = now + piece * u32::try_from(random(400)).unwrap();
                    at_once = match random(4) {
                        0 => 2,
                        1 => 3,
                        2 => 10,
                        _ => usize::MAX,
                    };
                }
                // Again, before it has caught up.
                1..20 if held.len() > 1 && now >= free => {
                    free = now + piece * u32::try_from(random(100)).unwrap();
                }
                // Nothing is recorded, nor does the app speak.
                1 if held.is_empty() => {
                    now += piece * u32::try_from(random(3000)).unwrap();
                    continue;
                }
                2 | 3 if now >= until && !ear.in_turn() => {
                    until = now + piece * u32::try_from(random(300)).unwrap();
                    ear.speaks(until);
                }
                _ => {}
            }
            // The microphone has the app's speech in it, and nothing else.
            held.push_back(now < until + piece);
            if now < free {
                continue;
            }
            for is_speech in held.drain(..at_once.min(held.len())) {
                let turns = ear.hear(if is_speech { &loud } else { &quiet }, now);
                assert_eq!(turns, []);
                assert!(!ear.in_turn());
            }
            // And now and then the owner says something, in good time.
            if held.is_empty() && now > until + Duration::from_secs(5) && random(100) == 0 {
                said += 1;
                let mut turns = Vec::new();
                for size in [SPEECH, SPEECH, SPEECH].into_iter().chain([ROOM; 17]) {
                    now += piece;
                    turns.extend(ear.hear(&sound(5, size), now));
                }
                heard += usize::from(turns.last() == Some(&Turn::Over));
            }
        }
    }
    assert!(said > 100 && heard * 100 > said * 95, "{heard} of {said}");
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
    let waiting = call.ear.turn.len();
    assert!(waiting >= 30 * PART);
    assert_eq!(
        format!("{:?}", call.ear),
        format!("Ear {{ turn: {waiting}, .. }}")
    );
}
