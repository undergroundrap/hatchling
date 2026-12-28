//! What becomes of a file that goes: its bytes first, then the word, then
//! what says why.
//!
//! The threats: the owner reads "Hatchling's copy is deleted" while it isn't,
//! never hears that a file went, or is asked again for one they answered for.

use super::*;

/// The names of file `n`'s pieces that are there.
fn pieces(config: &Config, n: u64) -> usize {
    let start = format!("{}-", head_name(&entry_key(n)));
    let all = left(config);
    all.iter().filter(|name| name.starts_with(&start)).count()
}

/// A file is told as gone with none of its bytes left and its head there: by
/// a no, and by a sweep of one nobody answered for, one whose yes was cut
/// short and one whose no was.
#[test]
fn what_goes_is_told_once_its_bytes_are_gone_and_before_its_head_is() {
    let (config, _scratch, key) = store("order");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let bytes = bytes_of(2 * CHUNK_BYTES + 1, 1);
    let mut told = Vec::new();
    for n in 1..=4 {
        keep(&waiting, n, &bytes, GIVEN);
        assert_eq!(pieces(&config, n), 3);
    }
    let mut seen = |swept: &Swept| {
        let n = (1..=4).find(|n| id_of(*n) == swept.id).unwrap();
        assert_eq!(
            pieces(&config, n),
            0,
            "{:?}: its bytes are there",
            swept.why
        );
        assert!(left(&config).contains(&head_name(&entry_key(n))));
        told.push((n, swept.why));
        Ok(())
    };
    assert_eq!(waiting.let_go(&id_of(1), &mut seen), Ok(LetGo::Removed));
    drop(yes(&waiting, 2));
    fail_nth(Step::Remove, 0);
    assert_eq!(no(&waiting, 3), Ok(LetGo::NotYet));
    assert!(fail_no_more());
    let (mut last, at) = after(0);
    waiting.sweep(&mut last, GIVEN, at, &mut seen).unwrap();
    // The first sweep of the fourth only begins to count.
    let (mut last, at) = after(WAITING_SECS + GAP_SECS);
    waiting.sweep(&mut last, GIVEN, at, &mut seen).unwrap();
    told.sort_by_key(|(n, _)| *n);
    let expected = [Why::LetGo, Why::CutShort, Why::LetGo, Why::NoAnswer];
    assert_eq!(told, (1..=4).zip(expected).collect::<Vec<_>>());
    assert_eq!(left(&config), [""; 0]);
}

/// Bytes that can't be removed: nobody is told that they were. The no is
/// kept, so the file isn't asked about, listed or taken for one that can't be
/// read; a second no goes on, and so does the next sweep.
#[test]
fn nothing_is_told_as_gone_whose_bytes_cant_go() {
    let (config, _scratch, key) = store("cant-go");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, &bytes_of(2 * CHUNK_BYTES, 1), GIVEN);
    // The first of its two pieces goes, and the second doesn't.
    for (nth, there) in [(1, 1), (0, 1)] {
        fail_nth(Step::Remove, nth);
        let said = waiting.let_go(&id_of(1), &mut nothing_goes);
        assert!(fail_no_more());
        assert_eq!(said, Ok(LetGo::NotYet));
        assert_eq!(pieces(&config, 1), there);
        assert_eq!(listed(&waiting), [], "it's asked about, or can't be read");
        assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Gone)));
    }
    fail_nth(Step::Remove, 0);
    let (mut last, at) = after(0);
    let end = waiting.sweep(&mut last, GIVEN, at, &mut nothing_goes);
    assert!(fail_no_more());
    assert!(end.is_err_and(|said| said.contains("can't be removed")));
    let mut told = Vec::new();
    let said = waiting.let_go(&id_of(1), &mut |swept| {
        told.push(swept.why);
        Ok(())
    });
    assert_eq!((said, told), (Ok(LetGo::Removed), vec![Why::LetGo]));
    assert_eq!(left(&config), [""; 0]);
}

/// One nobody answered for whose bytes couldn't go: a no that comes after
/// that finishes it, and it's told as what it was, not as the owner's no.
#[test]
fn a_no_that_comes_too_late_is_not_told_as_the_owners() {
    let (config, _scratch, key) = store("late-no");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    assert_eq!(swept(&waiting), []);
    fail_nth(Step::Remove, 0);
    let (mut last, at) = after(WAITING_SECS + GAP_SECS);
    let end = waiting.sweep(&mut last, GIVEN, at, &mut nothing_goes);
    assert!(fail_no_more());
    assert!(end.is_err());
    let mut told = Vec::new();
    let said = waiting.let_go(&id_of(1), &mut |swept| {
        told.push(swept.why);
        Ok(())
    });
    assert_eq!((said, told), (Ok(LetGo::Removed), vec![Why::NoAnswer]));
    assert_eq!(left(&config), [""; 0]);
}

/// Hatchling killed before each change a no makes, and before each a sweep
/// makes of a file nobody answered for: a file that isn't told by then is
/// told by the next sweep, by what its head says, with some, all or none of
/// its bytes left.
#[test]
fn a_file_stopped_as_it_goes_is_told_by_the_next_sweep() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 5);
    for (what, why) in [("no", Why::LetGo), ("late", Why::NoAnswer)] {
        let mut partly = 0;
        for step in 0.. {
            let (config, _scratch, key) = store(&format!("goes-{what}-{step}"));
            let waiting = WaitingFiles::of(&config, &key).unwrap();
            keep(&waiting, 1, &bytes, GIVEN);
            assert_eq!(swept(&waiting), []);
            let mut told = Vec::new();
            let mut tell = |swept: &Swept| {
                told.push(swept.why);
                Ok(())
            };
            stop_at(step);
            if what == "no" {
                let _ = waiting.let_go(&id_of(1), &mut tell);
            } else {
                let (mut last, at) = after(WAITING_SECS + GAP_SECS);
                let _ = waiting.sweep(&mut last, GIVEN, at, &mut tell);
            }
            let stopped = fail_no_more();
            restarted(1);
            let waits = !listed(&waiting).is_empty();
            partly += usize::from(!waits && pieces(&config, 1) < 2 && told.is_empty());
            let next = whys(&swept(&waiting));
            assert!(next.iter().all(|each| *each == why), "{what} {step}");
            assert!(
                waits || !told.is_empty() || next == [why],
                "{what} {step}: it went, and nobody was told"
            );
            assert!(!waits || (told.is_empty() && next.is_empty()));
            assert_eq!(left(&config).is_empty(), !waits, "{what} {step}");
            if !stopped {
                assert_eq!(told, [why]);
                break;
            }
        }
        assert!(partly > 0, "{what}: never stopped among its pieces");
    }
}

/// On a disk that takes no write the no is done all the same: its head goes
/// before it's told, so nothing says that the file waits.
#[test]
fn a_no_is_done_on_a_disk_that_takes_no_write() {
    let (config, _scratch, key) = store("no-write");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    fail_from(Step::TempWrite, 0, 2);
    let mut told = Vec::new();
    let said = waiting.let_go(&id_of(1), &mut |swept| {
        told.push((swept.why, left(&config)));
        Ok(())
    });
    assert!(fail_no_more());
    assert_eq!(said, Ok(LetGo::Removed));
    assert_eq!(told, [(Why::LetGo, vec![])]);
}

/// A no that was done and couldn't be told, as with a full log, is done: the
/// next sweep tells it.
#[test]
fn a_no_that_cant_be_told_is_told_by_the_next_sweep() {
    let (config, _scratch, key) = store("untold");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let said = waiting.let_go(&id_of(1), &mut nothing_goes);
    assert_eq!(said, Ok(LetGo::Removed));
    assert_eq!(pieces(&config, 1), 0);
    assert_eq!(whys(&swept(&waiting)), [Why::LetGo]);
    assert_eq!(swept(&waiting), []);
}

/// On a disk that takes no write the head goes before the word, and a word
/// that isn't taken then is told by the next sweep all the same, over and over
/// till it is: that the chat has it's known. No store tells of another's.
#[test]
fn a_no_that_could_be_neither_written_nor_told_is_told_by_the_next_sweep() {
    let (config, _scratch, key) = store("owed");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    fail_from(Step::TempWrite, 0, 2);
    let said = waiting.let_go(&id_of(1), &mut nothing_goes);
    assert!(fail_no_more());
    assert_eq!(said, Ok(LetGo::Removed));
    assert_eq!(left(&config), [""; 0]);
    let (other, _other_scratch, other_key) = store("owed-other");
    let another = WaitingFiles::of(&other, &other_key).unwrap();
    keep(&another, 2, b"x", GIVEN);
    assert_eq!(swept(&another), []);
    for _ in 0..2 {
        let (mut last, at) = after(3600);
        let end = waiting.sweep(&mut last, GIVEN, at, &mut nothing_goes);
        assert!(end.is_err());
    }
    let told = swept(&waiting);
    assert_eq!(whys(&told), [Why::LetGo]);
    assert!(
        told.iter()
            .all(|swept| swept.is_said && swept.file.is_some())
    );
    assert_eq!(swept(&waiting), []);
}

/// The word that a file waits comes before anyone can answer for it, and at
/// a start for each that waits, the oldest first: not for one that's being
/// given, nor for one that goes.
#[test]
fn what_waits_is_told_before_it_can_be_answered_for() {
    let (config, _scratch, key) = store("tells");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let mut told = Vec::new();
    for (n, since) in [(1, GIVEN + 2), (2, GIVEN), (3, GIVEN + 1), (4, GIVEN)] {
        let new = NewFile {
            id: &id_of(n),
            name: "key.txt",
            stem: "key.txt",
            bytes: b"x",
            is_name_clear: true,
        };
        let said = waiting.keep(&new, since, &mut nothing_goes, &mut |file| {
            assert!(HELD.try_lock().is_err(), "it could be answered for");
            told.push(file.id.clone());
        });
        said.unwrap().unwrap();
    }
    assert_eq!(told, [1, 2, 3, 4].map(id_of));
    let giving = yes(&waiting, 3).unwrap();
    fail_nth(Step::Remove, 0);
    assert_eq!(no(&waiting, 4), Ok(LetGo::NotYet));
    assert!(fail_no_more());
    told.clear();
    let unread = waiting.tell_waiting(&mut |file| {
        assert!(HELD.try_lock().is_err(), "it could be answered for");
        told.push(file.id.clone());
    });
    assert_eq!(unread, Ok(0));
    assert_eq!(told, [2, 1].map(id_of));
    drop(giving);
}
