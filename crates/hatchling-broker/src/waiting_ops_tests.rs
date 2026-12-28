//! When what waits is swept, and what the owner is told of a file that goes.
//!
//! The threats: a file that waits for as long as the computer slept, one that
//! goes early by a clock that was changed, a file whose end the owner never
//! hears, and one Activity has twice.

use super::*;
use crate::api_auth::tests::{Scratch, scratch};
use std::sync::mpsc::RecvTimeoutError;

/// When the files of these tests are given.
const GIVEN: u64 = 1_798_000_000;
const MINUTE: Duration = Duration::from_secs(60);

fn file(n: u64) -> WaitingFile {
    WaitingFile {
        id: format!("file-{n:064x}"),
        name: String::from("The bank's own words.txt"),
        stem: String::from("The_bank_s_own_words.txt"),
        bytes: 9,
        since: GIVEN,
        is_name_clear: true,
    }
}

fn swept(n: u64, why: Why) -> Swept {
    let file = file(n);
    Swept {
        id: file.id.clone(),
        file: (why != Why::Damaged).then_some(file),
        why,
        placed_as: (why == Why::Placed).then(|| format!("{n:04}-key.txt")),
        is_said: false,
    }
}

/// The lines Activity has, by what each says of its file.
fn lines(log: &Path) -> Vec<SubagentEvent> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<ActivityEvent>(line).unwrap().kind)
        .collect()
}

/// What the stream has of files that waited: whose, and what came of each.
fn states(bus: &Bus) -> Vec<(String, FileHeldState)> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::FileHeld(held) = event.body {
                Some((held.message_id, held.state))
            } else {
                None
            }
        })
        .collect()
}

/// The hours pass by Hatchling's own time, and the computer's sleep by the
/// clock: a sweep each hour, one as it wakes, and none for a clock that's put
/// back, that drifts, or that's a little late to be looked at.
#[test]
fn a_sweep_is_due_each_hour_and_as_the_computer_wakes() {
    let start = Instant::now();
    let mut rounds = Rounds::after_start(start, GIVEN);
    let mut due = Vec::new();
    for minute in 1..=125_u32 {
        let clock = GIVEN + u64::from(minute) * 60;
        if rounds.is_due(start + MINUTE * minute, clock) {
            due.push(minute);
        }
    }
    assert_eq!(due, [60, 120]);
    let mut at = start + MINUTE * 125;
    let mut clock = GIVEN + 125 * 60;
    let mut look = |ran: u64, passed: i64| {
        at += Duration::from_secs(ran);
        clock = clock.checked_add_signed(passed).unwrap();
        rounds.is_due(at, clock)
    };
    assert!(!look(60, 61) && !look(65, 60) && !look(60, 179));
    assert!(look(60, 180), "two minutes' sleep");
    assert!(look(60, 9 * 3600), "a night's sleep");
    assert!(!look(60, 60), "swept again for the same sleep");
    assert!(!look(60, -3600), "a clock put back woke it");
    assert!(!look(60, 60));
    // That long since the last, though it slept in between.
    assert!(look(3600, 3600));
}

/// Each end of a file that waited is told in the chat and has its line in
/// Activity, which says by whose word it ended, and never the owner's name
/// for it. Of one whose end was told, and one nobody can name, nothing is.
#[test]
fn each_end_is_told_once_and_says_by_whose_word() {
    let dir = scratch("waiting-told");
    let log = dir.0.join("activity");
    let bus = Bus::starting_at(1);
    for (n, why) in [
        (1, Why::NoAnswer),
        (2, Why::LetGo),
        (3, Why::CutShort),
        (4, Why::Told),
        (5, Why::Damaged),
    ] {
        told_of(Some(&bus), Some(&log), &swept(n, why)).unwrap();
    }
    let expected = [
        (1, FileInEnded::Abandoned, FileAnswer::Nobody),
        (2, FileInEnded::Abandoned, FileAnswer::No),
        (3, FileInEnded::Unknown, FileAnswer::Yes),
    ];
    let line = |(n, ended, answered)| settled(&file(n), (ended, answered), None);
    assert_eq!(lines(&log), expected.map(line));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        !text.contains("bank"),
        "Activity has the owner's name for it"
    );
    assert_eq!(
        states(&bus),
        [
            (file(1).id, FileHeldState::LetGo),
            (file(2).id, FileHeldState::LetGo),
            (file(3).id, FileHeldState::Unconfirmed),
        ]
    );
}

/// Told again, as after a stop, a file is told in the chat again, by the same
/// id, and Activity's line isn't written twice: not where the log has moved to
/// its older copy either. Another answer for the same file, as after a backup
/// was put back, is another line.
#[test]
fn a_second_telling_adds_no_second_line() {
    let dir = scratch("waiting-again");
    let log = dir.0.join("activity");
    let bus = Bus::starting_at(1);
    let tell = |why| told_of(Some(&bus), Some(&log), &swept(1, why)).unwrap();
    tell(Why::LetGo);
    tell(Why::LetGo);
    assert_eq!(lines(&log).len(), 1);
    std::fs::rename(&log, crate::audit_log::older(&log)).unwrap();
    // A line cut short by a stop, and one that's no text, hide no other.
    let odd = b"{\"event_id\":\"file-0\n\xff\n";
    std::fs::write(&log, odd).unwrap();
    tell(Why::LetGo);
    assert_eq!(std::fs::read(&log).unwrap(), odd, "a second line");
    std::fs::write(&log, b"").unwrap();
    tell(Why::NoAnswer);
    assert_eq!(lines(&log).len(), 1);
    assert_eq!(states(&bus).len(), 4);
}

/// The names of files the stream has said are in the inbox.
fn placed_names(bus: &Bus) -> Vec<String> {
    let of = |body| {
        if let UiEventBody::FileIn(file) = body {
            Some(file.placed_as)
        } else {
            None
        }
    };
    let events = bus.after(None).into_iter();
    events.filter_map(|event| of(event.body)).collect()
}

/// A yes cut short is told again at each start till it's finished with: that
/// Activity says that nobody knows is no word that the file is in. Where it
/// says that it's in, nothing is said of a yes cut short, and of one that's
/// known to be in the chat is told, unless it was since this start: Hatchling
/// may have stopped with the line written and the page not told. None gets a
/// second line.
#[test]
fn a_yes_cut_short_is_told_again_unless_it_is_known_to_be_in() {
    let dir = scratch("waiting-unknown");
    let log = dir.0.join("activity");
    let bus = Bus::starting_at(1);
    let tell = |why, n| told_of(Some(&bus), Some(&log), &swept(n, why)).unwrap();
    tell(Why::CutShort, 1);
    tell(Why::CutShort, 1);
    let unknown = (file(1).id, FileHeldState::Unconfirmed);
    assert_eq!(states(&bus), [unknown.clone(), unknown]);
    assert_eq!(lines(&log).len(), 1);

    tell(Why::Placed, 2);
    assert_eq!(placed_names(&bus), ["0002-key.txt"]);
    let ended = (FileInEnded::Placed, FileAnswer::Yes);
    let name = Some(String::from("0002-key.txt"));
    let is_in = settled(&file(2), ended, name);
    assert_eq!(lines(&log).get(1..), Some(&[is_in][..]));
    tell(Why::CutShort, 2);
    tell(Why::Placed, 2);
    assert_eq!((states(&bus).len(), lines(&log).len()), (2, 2));
    assert_eq!(placed_names(&bus).len(), 2, "the page wasn't told");
    let said = Swept {
        is_said: true,
        ..swept(2, Why::Placed)
    };
    told_of(Some(&bus), Some(&log), &said).unwrap();
    assert_eq!(placed_names(&bus).len(), 2, "told twice since the start");
    // Known by now: the line that nobody did is no word of that.
    tell(Why::Placed, 1);
    assert_eq!((placed_names(&bus).len(), lines(&log).len()), (3, 3));
    tell(Why::CutShort, 1);
    assert_eq!((states(&bus).len(), lines(&log).len()), (2, 3));
}

/// The inbox's name for a file is made from the owner's own. Activity has it
/// only where that's known to hold no secret, and the chat, which is the
/// owner's alone, always.
#[test]
fn activity_has_no_name_that_may_hold_a_secret() {
    let dir = scratch("waiting-clear");
    let bus = Bus::starting_at(1);
    for (n, is_name_clear) in [(1_u32, true), (2, false)] {
        let log = dir.0.join(format!("activity-{n}"));
        let mut swept = swept(u64::from(n), Why::Placed);
        if let Some(file) = &mut swept.file {
            file.is_name_clear = is_name_clear;
        }
        told_of(Some(&bus), Some(&log), &swept).unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.contains("key.txt"), is_name_clear);
        assert_eq!(lines(&log).len(), 1);
    }
    assert_eq!(placed_names(&bus), ["0001-key.txt", "0002-key.txt"]);
}

/// Where Activity can't be read or written, that's an error, so the next
/// sweep tells of the file again. With no Activity, and with no app, there's
/// nobody to tell and nothing fails.
#[test]
fn an_end_activity_cant_take_is_told_again() {
    let dir = scratch("waiting-no-log");
    let bus = Bus::starting_at(1);
    let nowhere = dir.0.join("none").join("activity");
    let end = told_of(Some(&bus), Some(&nowhere), &swept(1, Why::LetGo));
    assert!(end.is_err_and(|said| said.contains("can't be written")));
    // A directory can be opened and not read.
    let end = told_of(Some(&bus), Some(&dir.0), &swept(1, Why::LetGo));
    assert!(end.is_err_and(|said| said.contains("can't be read")));
    assert_eq!(told_of(None, None, &swept(1, Why::LetGo)), Ok(()));
}

/// A config with a Library and Activity in a scratch directory.
fn config_in(name: &str) -> (Config, Scratch, hatchling_vault::MasterKey) {
    let (mut config, dir, key) = crate::conversation_store::tests::kept(name);
    config.scheduler.library = dir.0.join("library");
    std::fs::create_dir_all(&config.scheduler.root).unwrap();
    (config, dir, key)
}

/// An id for a file of a test's own, as which are being given is held for the
/// whole process.
fn new_id() -> String {
    crate::approval::random_hex("file-").unwrap()
}

/// The file `id` of [`keep`], as a line of Activity has it.
fn kept_as(id: &str) -> WaitingFile {
    WaitingFile {
        id: id.to_owned(),
        bytes: 8,
        ..file(0)
    }
}

fn keep(config: &Config, key: &dyn OpensStores, id: &str, now: u64) {
    let waiting = WaitingFiles::of(config, key).unwrap();
    let file = NewFile {
        id,
        name: "key.txt",
        stem: "key.txt",
        bytes: b"opens it",
        is_name_clear: true,
    };
    let kept = waiting.keep(&file, now, &mut |_| Err(String::new()), &mut |_| ());
    kept.unwrap().unwrap();
}

/// A file nobody answers for goes after its days, with Hatchling running and
/// the computer asleep each night, and is told once in the chat and in
/// Activity; not a day before, and not by a clock that's put back.
#[test]
fn a_file_nobody_answers_for_goes_by_the_rounds_alone() {
    let (config, _dir, key) = config_in("waiting-rounds");
    let id = new_id();
    keep(&config, &key, &id, GIVEN);
    let bus = Bus::starting_at(1);
    let start = Instant::now();
    let mut rounds = Rounds::after_start(start, GIVEN);
    let (mut at, mut clock) = (start, GIVEN);
    let mut gone = None;
    for day in 1..=10_u64 {
        // Eight hours in use, then asleep till the next day.
        for minute in 1..=480_u64 {
            at += MINUTE;
            clock += 60;
            // Now and then the clock is wrong by a year for a minute.
            let said = clock - u64::from(minute == 200) * 31_536_000;
            rounds.look((&config, &key), Some(&bus), at, said);
        }
        clock += 16 * 3600;
        at += MINUTE;
        rounds.look((&config, &key), Some(&bus), at, clock);
        if gone.is_none() && !states(&bus).is_empty() {
            gone = Some(day);
        }
    }
    assert_eq!(gone, Some(9), "it waits seven days, and at most two more");
    assert_eq!(states(&bus), [(id.clone(), FileHeldState::LetGo)]);
    let log = crate::run_trail::activity_log(&config).unwrap();
    let ended = (FileInEnded::Abandoned, FileAnswer::Nobody);
    assert_eq!(lines(&log), [settled(&kept_as(&id), ended, None)]);
}

/// While Activity can't be written each sweep tries its line again, and the
/// chat isn't told each hour what it was told. Once it can, one line is there.
#[test]
fn the_chat_is_told_once_however_long_activity_cant_be_written() {
    let (config, _dir, key) = config_in("waiting-stuck");
    let id = new_id();
    keep(&config, &key, &id, GIVEN);
    let log = crate::run_trail::activity_log(&config).unwrap();
    // A directory of its name takes no line.
    std::fs::create_dir_all(&log).unwrap();
    let bus = Bus::starting_at(1);
    let start = Instant::now();
    let mut rounds = Rounds::after_start(start, GIVEN);
    let mut look = |hour: u32| {
        let clock = GIVEN + u64::from(hour) * 3600;
        rounds.look(
            (&config, &key),
            Some(&bus),
            start + SWEEP_EVERY * hour,
            clock,
        );
    };
    for hour in 1..=24 * 9 {
        look(hour);
    }
    let gone = [(id.clone(), FileHeldState::LetGo)];
    assert_eq!(states(&bus), gone);
    std::fs::remove_dir(&log).unwrap();
    look(24 * 9 + 1);
    look(24 * 9 + 2);
    let ended = (FileInEnded::Abandoned, FileAnswer::Nobody);
    assert_eq!(lines(&log), [settled(&kept_as(&id), ended, None)]);
    assert_eq!(states(&bus), gone);
}

/// At a start each file that waits is told of again, the oldest first, and
/// what no longer does is told of before them.
#[test]
fn what_waits_is_told_of_at_each_start() {
    let (config, _dir, key) = config_in("waiting-start");
    let [first, second, gone] = [new_id(), new_id(), new_id()];
    keep(&config, &key, &second, GIVEN + 1);
    keep(&config, &key, &first, GIVEN);
    keep(&config, &key, &gone, GIVEN);
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    // A yes cut short.
    drop(waiting.give(&gone).unwrap());
    for start in 0..2 {
        let bus = Bus::starting_at(1);
        at_start(&config, &key, Some(&bus));
        let mut expected = vec![
            (first.clone(), FileHeldState::Waits),
            (second.clone(), FileHeldState::Waits),
        ];
        if start == 0 {
            expected.insert(0, (gone.clone(), FileHeldState::Unconfirmed));
        }
        assert_eq!(states(&bus), expected);
    }
}

/// A log that can't be read is no log without the file's line: it isn't
/// written a second time then. One that isn't there yet has none.
#[test]
fn a_log_that_cant_be_read_is_not_an_empty_one() {
    let (_config, dir, _key) = config_in("waiting-log");
    let id = file(1).id;
    let none = dir.0.join("activity.log");
    assert_eq!(line_of(Some(&none), &id, FileAnswer::No).unwrap(), None);
    std::fs::write(&none, "a file, where a folder has to be").unwrap();
    let under = none.join("activity.log");
    let error = line_of(Some(&under), &id, FileAnswer::No).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotADirectory);
}

/// The clock is the computer's: with one that stood still no wait would end.
/// And what the answers reach is never written out, as its keys would be.
#[test]
fn the_clock_runs_and_the_keys_are_not_written_out() {
    assert!(unix_now() > GIVEN - 365 * 24 * 3600);
    let (config, _dir, key) = config_in("waiting-debug");
    let waits = Waits {
        config: &config,
        keys: &key,
        hub: None,
        bus: &Arc::new(Bus::starting_at(1)),
    };
    assert_eq!(format!("{waits:?}"), "Waits { .. }");
}

/// A sweep that tells of files while the stream is read and the list asked
/// for, over and over: each is answered, and none waits for another.
///
/// The readers ask till the sweep's thread has ended, by a panic too: one that
/// asked till all were told of never ended when one wasn't. Each file is saved
/// to the disk several times, which takes seconds on a busy one, so the wait
/// is long.
#[test]
fn a_sweep_and_the_readers_of_what_it_tells_never_wait_for_each_other() {
    let (config, _dir, key) = config_in("waiting-readers");
    let ids: Vec<String> = (0..12).map(|_| new_id()).collect();
    let bus = Bus::starting_at(1);
    let (done, over) = std::sync::mpsc::channel();
    // Gone with the thread that has it.
    let at_work = Arc::new(());
    let sweeps = Arc::downgrade(&at_work);
    std::thread::scope(|scope| {
        let (config, key, bus, ids) = (&config, &key, &bus, &ids);
        let from = done.clone();
        scope.spawn(move || {
            let waiting = WaitingFiles::of(config, key).unwrap();
            for id in ids {
                keep(config, key, id, GIVEN);
                drop(waiting.give(id).unwrap());
                at_start(config, key, Some(bus));
            }
            drop(at_work);
            from.send(()).unwrap();
        });
        for _ in 0..3 {
            let (done, sweeps) = (done.clone(), sweeps.clone());
            scope.spawn(move || {
                let waiting = WaitingFiles::of(config, key).unwrap();
                while sweeps.strong_count() > 0 {
                    assert!(states(bus).len() <= ids.len());
                    waiting.list().unwrap();
                }
                done.send(()).unwrap();
            });
        }
        // Of one that panicked nothing comes, and the scope tells of it.
        drop(done);
        for _ in 0..4 {
            // One that waits for ever would have this wait for it too.
            if over.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
                std::process::abort();
            }
        }
    });
    assert_eq!(states(&bus).len(), ids.len());
}
