use std::sync::Arc;

use hatchling_core::ui::{ChatMessage, UiEventBody};
use hatchling_scheduler::background::{State, Store as _};
use hatchling_vault::MasterKey;

use super::*;
use crate::api_stream::Bus;

/// A time, and a day after it.
const T: u64 = 1_798_000_000;
const DAY: u64 = 86_400;

/// A try that counts as a night.
const BROKE_OFF: (LoopNothing, bool) = (LoopNothing::Stopped, true);

fn broker(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("nothing-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    (config, scratch, MasterKey::generate().unwrap())
}

/// What's kept after tries that came to nothing at `times`, each for `came`.
fn after(times: &[u64], came: (LoopNothing, bool)) -> Nothing {
    let kept = times
        .iter()
        .fold(None, |before, at| Some(Nothing::after(before, came, *at)));
    kept.unwrap()
}

/// Nights are counted, not tries: one the owner asks for again and again is one
/// night's, and only a night in a row that counts is one more.
#[test]
fn nights_in_a_row_are_counted_and_not_tries() {
    let nights = |times: &[u64]| after(times, BROKE_OFF).nights;
    assert_eq!(nights(&[T]), 1);
    assert_eq!(nights(&[T, T + 60, T + 7_200, T + 71_999]), 1, "one night");
    assert_eq!(nights(&[T, T + 72_000]), 2, "20 hours after it");
    assert_eq!(nights(&[T, T + DAY, T + 2 * DAY]), 3);
    // Tried each ten hours, each second one is a night's.
    let often: Vec<u64> = (0..5).map(|n| T + n * 36_000).collect();
    assert_eq!(nights(&often), 3);
    // One turned away between isn't one, nor does it start the count again.
    let two = after(&[T, T + DAY], BROKE_OFF);
    let away = Nothing::after(Some(two), (LoopNothing::KeyRefused, false), T + 2 * DAY);
    assert_eq!((away.nights, away.at), (2, T + 2 * DAY));
    assert_eq!(away.why, LoopNothing::KeyRefused, "said, all the same");
    let third = Nothing::after(Some(away), BROKE_OFF, T + 2 * DAY + 600);
    assert_eq!(third.nights, 3, "the key's hour isn't a night that counted");
    assert!(third.is_owed() && !two.is_owed());
}

/// The clock put back by a month: the night there is isn't one more, and those
/// after it are.
#[test]
fn a_clock_put_back_stops_no_count() {
    let back = T - 30 * DAY;
    assert_eq!(after(&[T, back], BROKE_OFF).nights, 1);
    let on = after(&[T, back, back + DAY], BROKE_OFF);
    assert_eq!((on.nights, on.at), (2, back + DAY));
}

/// The clock's state of a loop that started at `T` and ended ten minutes later
/// as `outcome`, due at `due`.
fn clock(outcome: Outcome, due: Option<i64>) -> State {
    let mut clock = State::default();
    let ran = background::LoopState {
        due,
        started: i64::try_from(T).ok(),
        ended: i64::try_from(T + 600).ok(),
        outcome: Some(outcome),
        ..background::LoopState::default()
    };
    clock.loops.insert(String::from(LOOP), ran);
    clock
}

/// The loop's state with a try noted at `at`, its last run that applied having
/// ended at `last_run`.
fn noted(at: Option<u64>, last_run: Option<u64>) -> LoopState {
    LoopState {
        last_run,
        nothing: at.map(|at| after(&[at], BROKE_OFF)),
        ..LoopState::default()
    }
}

/// What's said of the last try is what was noted of it, checked against the
/// clock: a failure nobody could note is said without a reason, one from before
/// isn't said of it, and a run that worked has none.
#[test]
fn the_last_try_is_told_from_what_was_noted_and_the_clock() {
    use LoopNothing::{Interrupted, Stopped, Unknown};
    let end = T + 600;
    let failed = clock(Outcome::Failed, None);
    let says = |at, last_run, clock: &State| last_try(&noted(at, last_run), clock);
    assert_eq!(says(Some(end), None, &failed), Some((end, Stopped)));
    assert_eq!(
        says(Some(end + 2), Some(T), &failed),
        Some((end + 2, Stopped))
    );
    assert_eq!(says(None, Some(T - DAY), &failed), Some((end, Unknown)));
    assert_eq!(says(Some(T - DAY), None, &failed), Some((end, Unknown)));
    // Never tried, or by a clock that isn't kept.
    assert_eq!(says(None, None, &State::default()), None);
    assert_eq!(says(Some(T), None, &State::default()), Some((T, Stopped)));
    let done = clock(Outcome::Done, None);
    assert_eq!(says(Some(T - DAY), None, &done), None, "it worked since");
    // Turned away, or with nothing to run, it's as noted.
    for outcome in [Outcome::Stopped, Outcome::NothingNew] {
        let clock = clock(outcome, None);
        assert_eq!(says(Some(end), None, &clock), Some((end, Stopped)));
        assert_eq!(says(None, None, &clock), None, "{outcome:?}");
    }
    let cut = clock(Outcome::Interrupted, None);
    assert_eq!(says(None, None, &cut), Some((T, Interrupted)));
    assert_eq!(
        says(Some(T - DAY), Some(T - 1), &cut),
        Some((T, Interrupted))
    );
    // The part it follows ended as it began: that one applied, and it didn't.
    for last in [T, T + 30] {
        assert_eq!(says(None, Some(last), &cut), Some((T, Interrupted)));
    }
    for last in [T + 31, T + 600] {
        assert_eq!(says(None, Some(last), &cut), None, "it had applied");
    }
    // Noted since, it's the last: what the run before it left is noted as it began.
    let small = LoopState {
        nothing: Some(after(&[T + 31], (LoopNothing::TooSmall, true))),
        ..LoopState::default()
    };
    let since = Some((T + 31, LoopNothing::TooSmall));
    assert_eq!(last_try(&small, &cut), since);
    assert_eq!(says(Some(T + 30), None, &cut), Some((T, Interrupted)));
    // While one is going, the clock's word is of the one before.
    for outcome in [Outcome::Failed, Outcome::Done, Outcome::Interrupted] {
        let mut going = clock(outcome, None);
        going.running = Some(String::from(LOOP));
        assert_eq!(says(None, None, &going), None, "{outcome:?}");
        assert_eq!(says(Some(end), None, &going), Some((end, Stopped)));
    }
}

/// When it's tried again is said as the clock has it, and not at all when that
/// isn't known.
#[test]
fn when_its_tried_again_is_said_only_as_the_clock_has_it() {
    let now = 1_798_100_000;
    let failed = |due| clock(Outcome::Failed, due);
    assert_eq!(again(&failed(None), now), Some(LoopAgain::AfterNextChat));
    let later = failed(Some(now + 1));
    assert_eq!(again(&later, now), Some(LoopAgain::AfterLastChat));
    assert_eq!(again(&failed(Some(now)), now), Some(LoopAgain::Soon));
    assert_eq!(again(&State::default(), now), None);
    let mut going = failed(None);
    going.running = Some(String::from(LOOP));
    assert_eq!(again(&going, now), None);
    let mut off = failed(None);
    off.off_loops.insert(String::from(LOOP));
    assert_eq!(again(&off, now), None, "off, it isn't");
}

/// The notices on `bus`: each one's number and message.
fn notices(bus: &Bus) -> Vec<(u64, ChatMessage)> {
    let said = |event: hatchling_core::ui::UiEvent| {
        if let UiEventBody::ChatMessage(message) = event.body {
            Some((event.seq, message))
        } else {
            None
        }
    };
    bus.after(None).into_iter().filter_map(said).collect()
}

/// A broker starts, with a new stream: that, with what's put on it.
fn starts(config: &Config, key: &MasterKey) -> Arc<Bus> {
    let bus = Arc::new(Bus::starting_at(1));
    crate::approval_board::board(config).attach(Arc::clone(&bus));
    tell_at_start(config, key);
    bus
}

/// The third night in a row is told of in the main chat, once: held until an app
/// was sent it, over a restart too, and not again before a night has worked.
#[test]
fn three_nights_in_a_row_are_told_once() {
    let (config, _scratch, key) = broker("told");
    let bus = starts(&config, &key);
    let fails = |at| keep(&config, &key, BROKE_OFF, at, |_| {}).unwrap();
    for at in [T, T + 60, T + 120, T + DAY] {
        fails(at);
        assert!(notices(&bus).is_empty(), "{at}");
    }
    fails(T + 2 * DAY);
    let told = notices(&bus);
    assert_eq!(told.len(), 1);
    let (_, notice) = told.first().unwrap();
    assert_eq!(notice.text, TOLD);
    assert_eq!(notice.chat_id, crate::api_ops::LOCAL_CHAT);
    assert_eq!(notice.remembered, None, "it's of no memory");
    fails(T + 3 * DAY);
    assert_eq!(notices(&bus).len(), 1, "it's there already");
    // Stopped before an app was sent it: it's there again.
    let bus = starts(&config, &key);
    assert_eq!(notices(&bus).len(), 1);
    told_by(&bus, &config, &key);
    assert!(fails(T + 4 * DAY).nothing.unwrap().told);
    assert_eq!(notices(&bus).len(), 1, "told");
    let bus = starts(&config, &key);
    fails(T + 5 * DAY);
    assert!(notices(&bus).is_empty(), "told, over a restart too");
    // A night that works in between: three more are told anew.
    crate::memory_apply::keep_state(&config.scheduler, &key, &LoopState::default()).unwrap();
    for (day, told) in [(6, 0), (7, 0), (8, 1), (9, 1)] {
        fails(T + day * DAY);
        assert_eq!(notices(&bus).len(), told, "{day}");
    }
}

/// An app is sent what's on `bus`.
fn told_by(bus: &Bus, config: &Config, key: &MasterKey) {
    let (sent, heard) = std::sync::mpsc::channel();
    bus.tells_of_memories(Box::new(move |id| {
        let _ = sent.send(id == NOTICE);
    }));
    for (seq, _) in notices(bus) {
        bus.sent(seq);
    }
    assert_eq!(heard.try_iter().collect::<Vec<_>>(), [true]);
    told(config, key);
}

/// A night works before any app was sent the notice, or there's nothing left to
/// try: it's taken back, and nights after that are told of anew.
#[test]
fn a_notice_no_app_was_sent_is_taken_back_once_it_is_over() {
    let (config, _scratch, key) = broker("over");
    let bus = starts(&config, &key);
    bus.push(String::new(), UiEventBody::LibraryChanged {});
    let fails = |at| keep(&config, &key, BROKE_OFF, at, |_| {}).unwrap();
    for nights in [T, T + 10 * DAY] {
        for night in 0..3 {
            fails(nights + night * DAY);
        }
        assert_eq!(notices(&bus).len(), 1);
        clear(&config, &key);
        assert!(notices(&bus).is_empty());
        assert_eq!(bus.after(None).len(), 1, "that alone is taken back");
    }
    for night in 20..23 {
        fails(T + night * DAY);
    }
    // Told of, it's neither there twice nor taken back, whoever looks next.
    told(&config, &key);
    look(&config, &key);
    assert_eq!(notices(&bus).len(), 1);
    // One an app was sent is history: it stays.
    told_by(&bus, &config, &key);
    clear(&config, &key);
    assert_eq!(notices(&bus).len(), 1);
}

/// A run cut off as Hatchling stopped is noted as it starts again, so the page
/// says it after the clock has forgotten it. It counts as no night, and one that
/// had applied, or that something is noted after, isn't noted.
#[test]
fn a_run_cut_off_is_noted_as_hatchling_starts_again() {
    use LoopNothing::Interrupted;
    let (config, _scratch, key) = broker("cut-off");
    let scheduler = &config.scheduler;
    let began = i64::try_from(T).unwrap();
    let clocks = crate::background_ops::SealedBackgroundStore::new(&scheduler.root, &key);
    // Hatchling starts, with the run that began at `T` left going, and the
    // loop's `state` as it is.
    let starts_again = |state: &LoopState| {
        crate::memory_apply::keep_state(scheduler, &key, state).unwrap();
        clocks
            .update(&mut |clock| {
                clock.running = Some(String::from(LOOP));
                clock.loops.entry(String::from(LOOP)).or_default().started = Some(began);
            })
            .unwrap();
        let mut clock = background::Clock::new(crate::background_ops::loops());
        let now = hatchling_scheduler::Timestamp::from_second(began + 7_200).unwrap();
        let none = &crate::background_ops::NoLoops;
        let ticked = crate::background_ops::tick_once(&mut clock, scheduler, &key, None, none, now);
        assert!(ticked.is_ok());
        crate::memory_apply::state(scheduler, &key).unwrap().nothing
    };
    let two = LoopState {
        nothing: Some(after(&[T - 2 * DAY, T - DAY], BROKE_OFF)),
        ..LoopState::default()
    };
    let kept = starts_again(&two).unwrap();
    assert_eq!((kept.at, kept.why, kept.nights), (T, Interrupted, 2));
    // The next run is merely stopped: it's said all the same.
    let mut clock = clocks.read().unwrap();
    clock.loops.entry(String::from(LOOP)).or_default().outcome = Some(Outcome::Stopped);
    let state = crate::memory_apply::state(scheduler, &key).unwrap();
    assert_eq!(last_try(&state, &clock), Some((T, Interrupted)));
    let first_part = starts_again(&noted(None, Some(T + 5)));
    assert_eq!(first_part.map(|kept| kept.why), Some(Interrupted));
    assert!(
        starts_again(&noted(None, Some(T + 90))).is_none(),
        "applied"
    );
    let later = noted(Some(T + 60), None);
    assert_eq!(starts_again(&later), later.nothing);
}

/// An app is sent the notice after a night has worked: what's told of then isn't
/// taken for the nights after it.
#[test]
fn a_notice_sent_late_is_not_of_the_nights_after_it() {
    let (config, _scratch, key) = broker("late");
    let fails = |at| keep(&config, &key, BROKE_OFF, at, |_| {}).unwrap();
    fails(T);
    told(&config, &key);
    assert!(!fails(T + DAY).nothing.unwrap().told);
    assert!(fails(T + 2 * DAY).nothing.unwrap().is_owed());
}

/// A note that can't be written changes nothing: the state is as it was, and the
/// next is kept.
#[test]
fn a_note_that_cant_be_written_changes_nothing() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let (config, _scratch, key) = broker("unwritten");
    let read = LoopState {
        read_to: Some(7),
        last_run: Some(T),
        ..LoopState::default()
    };
    crate::memory_apply::keep_state(&config.scheduler, &key, &read).unwrap();
    let state = || crate::memory_apply::state(&config.scheduler, &key).unwrap();
    for step in [Step::Read, Step::TempWrite, Step::Rename] {
        fail_from(step, 0, 9);
        note(&config, &key, BROKE_OFF, T + DAY);
        assert!(fail_no_more(), "{step:?}");
        assert_eq!(state(), read, "{step:?}");
    }
    note(&config, &key, BROKE_OFF, T + DAY);
    assert_eq!(state().nothing.map(|nothing| nothing.nights), Some(1));
    assert_eq!((state().read_to, state().last_run), (Some(7), Some(T)));
    // Nothing is left to try: it's gone, and the rest is as it was.
    clear(&config, &key);
    assert_eq!(state(), read);
    // With another key nothing can be read, so nothing is written.
    let other = MasterKey::generate().unwrap();
    note(&config, &other, BROKE_OFF, T + DAY);
    assert_eq!(state(), read);
}

/// A reason a later version wrote is read as none that's known, and the state it
/// stands in is read whole. With nothing to say, the state is written as the
/// versions before it wrote it.
#[test]
fn a_later_versions_reason_is_read_as_unknown() {
    let later =
        r#"{"read_to": 7, "nothing": {"at": 9, "why": "moonlight", "nights": 2, "more": 1}}"#;
    let kept: LoopState = serde_json::from_str(later).unwrap();
    let nothing = kept.nothing.unwrap();
    assert_eq!((nothing.why, nothing.nights), (LoopNothing::Unknown, 2));
    assert_eq!(kept.read_to, Some(7));
    let plain = serde_json::to_string(&LoopState::default()).unwrap();
    assert!(!plain.contains("nothing"));
}
