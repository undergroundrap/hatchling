//! The files that wait for the owner's yes, in a scratch directory under a
//! fresh master key.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use hatchling_vault::fault::{Step, fail_from, fail_no_more, fail_nth, stop_at};
use hatchling_vault::{FileKey, MasterKey};

use super::*;
use crate::library::{CHUNK_BYTES, Library};

/// When the files of these tests are given.
const GIVEN: u64 = 1_798_000_000;

std::thread_local! {
    /// What the ids of this test's files start with: which are being given
    /// is held for the whole process, so no two tests may share an id.
    static OURS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// A config whose Library is kept in a scratch directory.
fn store(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("waiting-{name}"));
    let ours = hex(&Sha256::digest(name.as_bytes())).split_off(32);
    OURS.with(|of| *of.borrow_mut() = ours);
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.library = scratch.0.join("library");
    (config, scratch, MasterKey::generate().unwrap())
}

/// `len` bytes, each its place mod 251, then `seed`.
fn bytes_of(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|at| u8::try_from(at % 251).unwrap().wrapping_add(seed))
        .collect()
}

/// The id this test's file `n` has: on its own thread only.
fn id_of(n: u64) -> String {
    let ours = OURS.with(|of| of.borrow().clone());
    format!("file-{ours}{n:032x}")
}

/// The key the entries of this test's file `n` go by.
fn entry_key(n: u64) -> String {
    id_of(n).split_off(ID.len())
}

/// What a sweep told of, and how it ended.
type Told = (Vec<Swept>, Result<(), String>);

/// The last sweep, and a moment `ran` seconds after it by the time Hatchling
/// ran.
fn after(ran: u64) -> (LastSweep, Instant) {
    let last = Instant::now();
    (LastSweep(Some(last)), last + Duration::from_secs(ran))
}

/// A sweep at `now`, `ran` seconds after the last one by the time Hatchling
/// ran.
fn sweep_at(waiting: &WaitingFiles<'_>, now: u64, ran: u64) -> Told {
    let (mut last, at) = after(ran);
    let mut told = Vec::new();
    let end = waiting.sweep(&mut last, now, at, &mut |swept| {
        told.push(swept.clone());
        Ok(())
    });
    (told, end)
}

/// What a sweep at the start of Hatchling told of: it has to end well.
fn swept(waiting: &WaitingFiles<'_>) -> Vec<Swept> {
    let (told, end) = sweep_at(waiting, GIVEN, 0);
    assert_eq!(end, Ok(()));
    told
}

/// Why each file a sweep told of went.
fn whys(told: &[Swept]) -> Vec<Why> {
    told.iter().map(|swept| swept.why).collect()
}

/// Whether what's told of a sweep is refused, where nothing of it may be.
fn nothing_goes(swept: &Swept) -> Result<(), String> {
    Err(format!("{swept:?} went"))
}

/// Hatchling stopped and started again: what it knew of file `n` in memory
/// alone is gone.
fn restarted(n: u64) {
    forget(&id_of(n));
}

/// Tries to keep `bytes` as file `n`, all of them called `key.txt`.
fn try_keep(
    waiting: &WaitingFiles<'_>,
    n: u64,
    bytes: &[u8],
    now: u64,
) -> Result<Result<WaitingFile, Full>, String> {
    let given = NewFile {
        id: &id_of(n),
        name: "key.txt",
        stem: "key.txt",
        bytes,
        is_name_clear: true,
    };
    waiting.keep(&given, now, &mut nothing_goes, &mut |_| ())
}

/// [`try_keep`], which has to go.
fn keep(waiting: &WaitingFiles<'_>, n: u64, bytes: &[u8], now: u64) -> WaitingFile {
    try_keep(waiting, n, bytes, now).unwrap().unwrap()
}

/// The files that wait: each has to be read.
fn listed(waiting: &WaitingFiles<'_>) -> Vec<WaitingFile> {
    let Listed { files, unread } = waiting.list().unwrap();
    assert_eq!(unread, 0);
    files
}

/// The ids of what waits.
fn ids(waiting: &WaitingFiles<'_>) -> Vec<String> {
    listed(waiting).into_iter().map(|file| file.id).collect()
}

/// The yes to file `n`: what's to be put in the inbox.
fn yes<'w, 'k>(waiting: &'w WaitingFiles<'k>, n: u64) -> Option<Giving<'w, 'k>> {
    match waiting.give(&id_of(n)).unwrap() {
        Given::Now(giving) => Some(*giving),
        Given::Going | Given::Gone | Given::Damaged => None,
    }
}

/// The no to file `n`, as what goes by it is told to nobody.
fn no(waiting: &WaitingFiles<'_>, n: u64) -> Result<LetGo, String> {
    waiting.let_go(&id_of(n), &mut |_| Ok(()))
}

/// Whether a no was written and its copy couldn't be removed.
fn not_yet(waiting: &WaitingFiles<'_>, n: u64) -> bool {
    matches!(no(waiting, n), Ok(LetGo::NotYet))
}

/// Every name in the store's directory that is of these files, cut writes
/// among them, in order.
fn left(config: &Config) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&config.scheduler.library)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains("waiting-"))
        .collect();
    names.sort();
    names
}

/// Writes `file` as the head of file `n`, by its own word.
fn pretend(waiting: &WaitingFiles<'_>, n: u64, file: &impl Serialize) {
    let head = Secret::new(serde_json::to_vec(file).unwrap()).unwrap();
    let name = named(&head_name(&entry_key(n))).unwrap();
    waiting
        .vault()
        .unwrap()
        .store_quietly(&name, &head)
        .unwrap();
}

/// A head of `bytes` for file `n`, none of which are kept.
fn sized(n: u64, bytes: u64) -> Kept {
    Kept {
        id: id_of(n),
        name: String::from("big.bin"),
        stem: String::from("big.bin"),
        bytes,
        sha256: "0".repeat(64),
        since: GIVEN,
        is_name_clear: true,
        answer: None,
        placed_as: None,
        ran_for: 0,
        by_clock: 0,
        seen: None,
    }
}

#[test]
fn the_bounds_are_as_they_are_written() {
    assert_eq!(WAITING_FILES, 20);
    assert_eq!(WAITING_BYTES, 64 * 1024 * 1024);
    assert_eq!(WAITING_SECS, 7 * 24 * 60 * 60);
    // The words say the numbers.
    assert!(Full::Files.words().starts_with("20 files wait"));
    assert!(Full::Bytes.words().contains("more than 64 MiB"));
}

/// Nowhere to keep one: with the Library off there is no store at all, which
/// whoever has a file to keep has to say.
#[test]
fn there_is_a_store_only_where_the_library_is_on() {
    let (mut config, _scratch, key) = store("off");
    let shown = format!("{:?}", WaitingFiles::of(&config, &key).unwrap());
    assert!(shown.starts_with("WaitingFiles {") && !shown.contains("keys"));
    config.scheduler.library = PathBuf::new();
    assert!(WaitingFiles::of(&config, &key).is_none());
}

/// A file is listed as it was given, after a restart too, and a yes gives
/// back its very bytes. One past the largest isn't kept.
#[test]
fn a_file_waits_and_a_yes_gives_back_its_very_bytes() {
    let (config, _scratch, key) = store("whole");
    let most = usize::try_from(FILE_IN_BYTES).unwrap();
    let sizes = [0, 1, CHUNK_BYTES, CHUNK_BYTES + 1, 3 * CHUNK_BYTES];
    for (n, size) in (1_u64..).zip(sizes) {
        let bytes = bytes_of(size, 7);
        let given = keep(&WaitingFiles::of(&config, &key).unwrap(), n, &bytes, GIVEN);
        assert_eq!(given.bytes, u64::try_from(size).unwrap());
        assert_eq!((given.name.as_str(), given.since), ("key.txt", GIVEN));
        // Another start: what it knows is what's on the disk.
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        assert_eq!(listed(&waiting), std::slice::from_ref(&given));
        let giving = yes(&waiting, n).unwrap();
        assert_eq!(giving.file(), given);
        assert!(giving.bytes() == bytes, "{size} bytes came back others");
        giving.over().unwrap();
        assert_eq!(ids(&waiting), [""; 0]);
        assert_eq!(left(&config), [""; 0], "{size}");
        assert!(yes(&waiting, n).is_none(), "given twice");
    }
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    assert!(try_keep(&waiting, 9, &vec![0; most + 1], GIVEN).is_err());
    assert_eq!(left(&config), [""; 0]);
}

/// Nothing of the file, nor its name, is on the disk as it is.
#[test]
fn what_waits_is_sealed() {
    let (config, _scratch, key) = store("sealed");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"correct horse battery staple", GIVEN);
    let names = left(&config);
    assert_eq!(names.len(), 2);
    for name in names {
        let path = config.scheduler.library.join(name);
        let raw = std::fs::read(&path).unwrap();
        for plain in [&b"horse"[..], b"key.txt", b"since", b"by_clock"] {
            assert!(!raw.windows(plain.len()).any(|part| part == plain));
        }
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

/// A no removes the broker's copy, for good.
#[test]
fn a_no_removes_the_file() {
    let (config, _scratch, key) = store("no");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 5, 1), GIVEN);
    keep(&waiting, 2, b"stays", GIVEN);
    assert_eq!(no(&waiting, 1), Ok(LetGo::Removed));
    assert_eq!(ids(&waiting), [id_of(2)]);
    assert_eq!(left(&config).len(), 2, "something of it is left");
    assert_eq!(no(&waiting, 1), Ok(LetGo::Gone));
    assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Gone)));
}

/// The threat: a yes to one file gives another of the same name.
#[test]
fn two_files_of_one_name_are_two_files() {
    let (config, _scratch, key) = store("one-name");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    // The older is listed first, whatever its id.
    let older = keep(&waiting, 9, b"the older", GIVEN);
    let newer = keep(&waiting, 1, b"the newer", GIVEN + 1);
    assert_eq!(older.name, newer.name);
    assert_eq!(ids(&waiting), [id_of(9), id_of(1)]);
    let giving = yes(&waiting, 1).unwrap();
    assert_eq!(giving.bytes(), b"the newer");
    giving.over().unwrap();
    assert_eq!(ids(&waiting), [id_of(9)]);
    assert_eq!(yes(&waiting, 9).unwrap().bytes(), b"the older");
    // And one id is never two files.
    keep(&waiting, 3, b"first", GIVEN);
    assert!(try_keep(&waiting, 3, b"second", GIVEN).is_err());
    assert_eq!(yes(&waiting, 3).unwrap().bytes(), b"first");
}

/// The disk doesn't fill with files nobody answers for: at each bound the new
/// one is refused, and none that waits is dropped for it.
#[test]
fn a_full_store_refuses_the_new_file_and_drops_none() {
    let (config, _scratch, key) = store("full-files");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for n in 1..=20 {
        keep(&waiting, n, b"x", GIVEN);
    }
    let before = ids(&waiting);
    assert_eq!(before.len(), 20);
    let entries = left(&config);
    assert_eq!(try_keep(&waiting, 21, b"x", GIVEN), Ok(Err(Full::Files)));
    assert_eq!((ids(&waiting), left(&config)), (before, entries));
    // An answer for one makes room for one.
    assert_eq!(no(&waiting, 4), Ok(LetGo::Removed));
    keep(&waiting, 21, b"x", GIVEN);
    assert_eq!(try_keep(&waiting, 22, b"x", GIVEN), Ok(Err(Full::Files)));
}

#[test]
fn no_more_than_the_most_bytes_wait_together() {
    let (config, _scratch, key) = store("full-bytes");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for n in 1..=7 {
        pretend(&waiting, n, &sized(n, FILE_IN_BYTES));
    }
    pretend(&waiting, 8, &sized(8, FILE_IN_BYTES - 3));
    assert_eq!(try_keep(&waiting, 9, b"four", GIVEN), Ok(Err(Full::Bytes)));
    assert_eq!(left(&config).len(), 8, "something of it was kept");
    keep(&waiting, 9, b"all", GIVEN);
    assert_eq!(try_keep(&waiting, 10, b"x", GIVEN), Ok(Err(Full::Bytes)));
    keep(&waiting, 10, b"", GIVEN);
}

/// A file that waits no longer and couldn't be told of, or not all of it
/// could go, is none of the twenty that wait, as the refusal says: yet what's
/// there of it counts with the bytes that are kept.
#[test]
fn only_what_waits_is_counted_and_only_what_is_there_weighed() {
    let (config, _scratch, key) = store("full-counted");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for n in 1..=20 {
        keep(&waiting, n, b"x", GIVEN);
    }
    let cant = &mut |_: &Swept| Err(String::from("no line"));
    // Its answer is written, and its head stays for want of a line.
    assert_eq!(waiting.let_go(&id_of(1), cant), Ok(LetGo::Removed));
    let mut giving = yes(&waiting, 2).unwrap();
    giving.placed("0001-key.txt").unwrap();
    giving.unlogged();
    yes(&waiting, 3).unwrap().unlogged();
    fail_nth(Step::Remove, 0);
    assert!(not_yet(&waiting, 4));
    assert!(fail_no_more());
    // Two that are in, as a start finds them: the bytes of one couldn't go,
    // and that the other is in couldn't be written.
    for (n, step, times) in [(5, Step::Remove, 1), (6, Step::TempWrite, 2)] {
        let mut giving = yes(&waiting, n).unwrap();
        fail_from(step, 0, times);
        assert!(giving.placed("0002-key.txt").is_err());
        assert!(fail_no_more());
        drop(giving);
        restarted(n);
    }
    assert_eq!(left(&config).len(), 20 + 14 + 3, "heads, and pieces");
    let full = |bytes| waiting.full(&waiting.vault().unwrap(), bytes);
    assert_eq!(full(0), Ok(None));
    for n in 21..=26 {
        assert_eq!(full(0), Ok(None), "{n}");
        pretend(&waiting, n, &sized(n, 0));
    }
    assert_eq!(full(0), Ok(Some(Full::Files)));

    let (config, _scratch, key) = store("full-weighed");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let told = |n, bytes| Kept {
        answer: Some(Answer::Told),
        ..sized(n, bytes)
    };
    for n in 1..=9 {
        pretend(&waiting, n, &told(n, FILE_IN_BYTES));
    }
    let full = |bytes| waiting.full(&waiting.vault().unwrap(), bytes);
    assert_eq!(full(WAITING_BYTES), Ok(None), "none of it is there");
    keep(&waiting, 10, b"four", GIVEN);
    fail_nth(Step::Remove, 0);
    assert!(not_yet(&waiting, 10));
    assert!(fail_no_more());
    assert_eq!(full(WAITING_BYTES - 4), Ok(None));
    assert_eq!(full(WAITING_BYTES - 3), Ok(Some(Full::Bytes)));
}

/// An hour, a day and a year, in seconds.
const HOUR: u64 = 3600;
const DAY: u64 = 86_400;
const YEAR: u64 = 365 * DAY;

/// Sweeps every hour for `hours`, by a clock that's right from `now` on: the
/// hours after which file 1 went.
fn hourly(waiting: &WaitingFiles<'_>, now: u64, hours: u64) -> Option<u64> {
    (1..=hours).find(|hour| {
        let (told, end) = sweep_at(waiting, now + hour * HOUR, HOUR);
        assert_eq!(end, Ok(()));
        !told.is_empty()
    })
}

/// Nobody answers: the file waits for its seven days, and goes within one
/// more. Till a sweep takes it, it can be answered for.
#[test]
fn a_file_nobody_answers_for_waits_seven_days() {
    let (config, _scratch, key) = store("seven-days");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let given = keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 2), GIVEN);
    assert_eq!(swept(&waiting), []);
    assert_eq!(hourly(&waiting, GIVEN, 7 * 24), None);
    yes(&waiting, 1).unwrap().waits_on(&mut |_| ()).unwrap();
    keep(&waiting, 2, b"a week later", GIVEN + 7 * DAY);
    // To the hour: a second before it, it's there.
    let last = GIVEN + 8 * DAY - 1;
    assert_eq!(sweep_at(&waiting, last, DAY - 1), (vec![], Ok(())));
    assert_eq!(ids(&waiting), [id_of(1), id_of(2)]);
    let gone = Swept {
        id: id_of(1),
        file: Some(given),
        why: Why::NoAnswer,
        placed_as: None,
        is_said: false,
    };
    assert_eq!(sweep_at(&waiting, last + 1, 1), (vec![gone], Ok(())));
    assert_eq!(ids(&waiting), [id_of(2)]);
    assert_eq!(left(&config).len(), 2, "something of it is left");
    assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Gone)));
}

/// The threat: a clock that was wrong for a moment, as one with an empty
/// battery is at a start, ends the wait of every file at once. However far
/// off it was, and whichever way, each waits its seven days, and no more than
/// eight and the hour it was off. When it was given stays as it was.
#[test]
fn a_clock_that_was_wrong_ends_no_wait_early() {
    let wrong: [(&str, u64, &[u64]); 7] = [
        ("right", GIVEN, &[]),
        ("behind after", GIVEN, &[GIVEN - YEAR]),
        (
            "behind at each start",
            GIVEN,
            &[GIVEN - YEAR, 0, GIVEN - 2 * YEAR],
        ),
        ("ahead after", GIVEN, &[GIVEN + YEAR]),
        ("ahead, then behind", GIVEN, &[GIVEN + YEAR, 0]),
        ("ahead as given", GIVEN + YEAR, &[]),
        ("behind as given", GIVEN - YEAR, &[GIVEN - YEAR]),
    ];
    for (how, given, clock) in wrong {
        let (config, _scratch, key) = store(&format!("clock-{how}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, b"x", given);
        assert_eq!(sweep_at(&waiting, given, 0), (vec![], Ok(())), "{how}");
        for now in clock {
            assert_eq!(sweep_at(&waiting, *now, 0), (vec![], Ok(())), "{how}");
        }
        // Then it's right, and Hatchling runs on.
        let went = hourly(&waiting, GIVEN, 24 * 9).unwrap_or(0);
        assert!((7 * 24..=8 * 24 + 1).contains(&went), "{how}: {went} hours");
    }
    let (config, _scratch, key) = store("clock-since");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let file = keep(&waiting, 1, b"x", GIVEN);
    sweep_at(&waiting, GIVEN - YEAR, 0).1.unwrap();
    sweep_at(&waiting, GIVEN + YEAR, HOUR).1.unwrap();
    assert_eq!(listed(&waiting), [file], "when it was given changed");
}

/// The threat: a clock that's ahead at every start, as one that holds another
/// place's time is, and set right once Hatchling runs. The hours it runs then
/// are in the next start's jump too, and count once. Both by the day and with
/// Hatchling started again as soon as it stops.
#[test]
fn a_clock_ahead_at_each_start_ends_no_wait_early() {
    for (ahead, on, apart) in [
        (8, 8, 24),
        (8, 8, 8),
        (12, 12, 24),
        (2, 8, 24),
        (365 * 24, 8, 24),
    ] {
        let how = format!("{ahead} ahead, on {on} of {apart}");
        let (config, _scratch, key) = store(&format!("ahead-{how}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, b"x", GIVEN);
        let went = (0..30 * 24)
            .filter(|hour| hour % apart < on)
            .find(|hour| {
                let first = hour % apart == 0;
                let now = GIVEN + HOUR * (hour + if first { ahead } else { 0 });
                let (told, end) = sweep_at(&waiting, now, if first { 0 } else { HOUR });
                assert_eq!(end, Ok(()), "{how}");
                !told.is_empty()
            })
            .unwrap_or(0);
        assert!((7 * 24..=9 * 24).contains(&went), "{how}: {went} hours");
    }
}

/// The threat: one file that can never be read has every sweep end in an
/// error. The hours since the last one count once all the same, for each of
/// the others.
#[test]
fn a_sweep_that_failed_counts_its_hours_once() {
    let (config, _scratch, key) = store("failed-sweeps");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 2, b"x", GIVEN);
    let head = config.scheduler.library.join(head_name(&entry_key(1)));
    std::os::unix::fs::symlink("nowhere", head).unwrap();
    let start = Instant::now();
    let mut last = LastSweep::default();
    // Nor does the clock help: it stands still.
    let went = (0..9 * 24).find(|hour| {
        let at = start + Duration::from_secs(hour * HOUR);
        let mut told = Vec::new();
        let end = waiting.sweep(&mut last, GIVEN, at, &mut |swept| {
            told.push(swept.why);
            Ok(())
        });
        assert!(end.is_err(), "the one that can't be read was read");
        !told.is_empty()
    });
    assert_eq!(went, Some(8 * 24));
}

/// One nobody answered for in time is written as such before it's told: told
/// as deleted, it never waits again, though telling or removing it failed.
#[test]
fn one_told_as_too_late_never_waits_again() {
    let (config, _scratch, key) = store("late");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    assert_eq!(swept(&waiting), []);
    let (mut last, at) = after(WAITING_SECS + GAP_SECS);
    let end = waiting.sweep(&mut last, GIVEN, at, &mut nothing_goes);
    assert!(end.is_err());
    assert_eq!(ids(&waiting), [""; 0], "it waits, and its time was up");
    fail_nth(Step::Remove, 0);
    let (told, end) = sweep_at(&waiting, GIVEN, 0);
    assert!(fail_no_more());
    assert!(end.is_err());
    assert_eq!(whys(&told), [Why::NoAnswer]);
    assert_eq!(ids(&waiting), [""; 0], "it waits, and was told as gone");
    assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Gone)));
    assert_eq!(whys(&swept(&waiting)), [Why::NoAnswer]);
    assert_eq!(left(&config), [""; 0]);
}

/// Nor does it wait for ever: on a computer that's on for minutes each day,
/// or each week, each start counts what passed, a day at most; and by a clock
/// that stands still the hours it runs do.
#[test]
fn a_file_goes_at_last_however_little_hatchling_runs() {
    for (how, apart, ran, sweeps) in [
        ("each day", DAY, 0, 8),
        ("each week", 7 * DAY, 0, 8),
        ("twice a day", DAY / 2, 0, 16),
        ("no clock", 0, HOUR, 8 * 24),
    ] {
        let (config, _scratch, key) = store(&format!("seldom-{how}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, b"x", GIVEN);
        assert_eq!(swept(&waiting), []);
        for at in 1..=sweeps {
            let (told, end) = sweep_at(&waiting, GIVEN + at * apart, ran);
            assert_eq!(
                (told.len(), end),
                (usize::from(at == sweeps), Ok(())),
                "{how}"
            );
        }
    }
}

/// How long a file waited is counted from the first sweep after it was given,
/// not for the time Hatchling ran before.
#[test]
fn the_time_before_a_file_was_given_is_not_counted() {
    let (config, _scratch, key) = store("before-given");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    assert_eq!(sweep_at(&waiting, GIVEN, 30 * DAY), (vec![], Ok(())));
    assert_eq!(hourly(&waiting, GIVEN, 8 * 24 - 1), None);
}

/// Hatchling killed before each change a keep makes: the file waits whole, or
/// there is none, and the next sweep leaves nothing of it.
#[test]
fn a_keep_stopped_at_any_point_leaves_a_whole_file_or_none() {
    let bytes = bytes_of(2 * CHUNK_BYTES + 1, 3);
    let mut stops = 0;
    for step in 0.. {
        let (config, _scratch, key) = store(&format!("stop-keep-{step}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        assert_eq!(ids(&waiting), [""; 0]);
        stop_at(step);
        let said = try_keep(&waiting, 1, &bytes, GIVEN);
        let stopped = fail_no_more();
        assert_eq!(said.is_err(), stopped, "step {step}");
        // The next start. A head that was written is of a whole file: it
        // waits, though nobody was told so.
        restarted(1);
        let listed = ids(&waiting);
        assert_eq!(swept(&waiting), [], "step {step}");
        assert_eq!(ids(&waiting), listed, "step {step}");
        if listed.is_empty() {
            assert!(stopped, "step {step}: it was said to be kept");
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            let giving = yes(&waiting, 1).unwrap();
            assert!(giving.bytes() == bytes, "step {step}: other bytes");
        }
        if !stopped {
            break;
        }
        stops += 1;
    }
    // Three pieces and the head, each written in four steps.
    assert_eq!(stops, 16);
}

/// A write a stop cut off before it had its entry's name is removed by a
/// sweep: nothing else knows of it.
#[test]
fn a_write_cut_short_goes_with_the_next_sweep() {
    let (config, _scratch, key) = store("cut-write");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let root = &config.scheduler.library;
    let cut = format!(".{}.4242.7.tmp", piece_name(&entry_key(2), 0));
    let others = [".library-index.4242.8.tmp", ".waiting-list", "waiting-list"];
    std::fs::write(root.join(&cut), b"a piece").unwrap();
    for other in others {
        std::fs::write(root.join(other), b"not of these").unwrap();
    }
    assert_eq!(swept(&waiting), []);
    assert!(!root.join(&cut).exists());
    assert!(others.iter().all(|other| root.join(other).exists()));
    assert_eq!(ids(&waiting), [id_of(1)]);
    // Nor do names that are none of these files' take their room.
    for n in 0..WAITING_FILES {
        std::fs::write(root.join(format!("waiting-list{n}")), b"no file").unwrap();
    }
    keep(&waiting, 2, b"x", GIVEN);
}

/// Hatchling killed before each change a yes makes, till the copy is gone:
/// before the yes was written the file waits as it did, and from then on it
/// never does, nor is it given a second time.
#[test]
fn a_yes_stopped_at_any_point_is_never_given_twice() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 4);
    let mut given_and_stopped = 0;
    let mut whole_steps = 0;
    for step in 0.. {
        let (config, _scratch, key) = store(&format!("stop-yes-{step}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, &bytes, GIVEN);
        stop_at(step);
        let said = waiting.give(&id_of(1));
        let given = matches!(said, Ok(Given::Now(_)));
        // The inbox has it now.
        let over = match said {
            Ok(Given::Now(giving)) => giving.over().is_ok(),
            Ok(Given::Going | Given::Gone | Given::Damaged) | Err(_) => false,
        };
        let stopped = fail_no_more();
        assert!(over || stopped, "step {step}");
        // The next start. What came of the yes was told once that's written.
        restarted(1);
        let listed = ids(&waiting);
        assert!(!given || listed.is_empty(), "step {step}: it waits again");
        for why in whys(&swept(&waiting)) {
            let told = if given && whole_steps >= 3 {
                Why::Told
            } else {
                Why::CutShort
            };
            assert_eq!(why, told, "step {step}");
        }
        whole_steps += usize::from(given);
        if listed.is_empty() {
            assert!(yes(&waiting, 1).is_none(), "step {step}: twice");
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            assert!(yes(&waiting, 1).unwrap().bytes() == bytes, "other bytes");
        }
        if !stopped {
            break;
        }
        given_and_stopped += usize::from(given);
    }
    // Once the yes is written: each of the four steps that write what came of
    // it, before its head goes, and each of two pieces.
    assert_eq!(given_and_stopped, 7);
}

/// Hatchling killed before each change a no makes: the file waits whole, or
/// never again, though the power went with it.
#[test]
fn a_no_stopped_at_any_point_leaves_a_whole_file_or_none() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 5);
    for step in 0.. {
        let (config, _scratch, key) = store(&format!("stop-no-{step}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, &bytes, GIVEN);
        stop_at(step);
        let said = no(&waiting, 1);
        let stopped = fail_no_more();
        restarted(1);
        let listed = ids(&waiting);
        assert!(
            said.is_err() || listed.is_empty(),
            "step {step}: it's said to be gone, and waits"
        );
        if listed.is_empty() {
            // The threat: the owner is told that a file they refused may be
            // with the agent.
            let why = whys(&swept(&waiting));
            assert!(
                why.iter().all(|why| *why == Why::LetGo),
                "step {step}: {why:?}"
            );
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            assert_eq!(swept(&waiting), []);
            assert!(yes(&waiting, 1).unwrap().bytes() == bytes, "other bytes");
        }
        if !stopped {
            assert!(step > 4, "a no made only {step} changes");
            break;
        }
    }
}

/// A no is written before the head goes: a removal the disk forgot, as in a
/// power cut, brings nothing back to be answered for.
#[test]
fn a_no_is_written_before_the_file_goes() {
    let (config, _scratch, key) = store("no-written");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    fail_nth(Step::Remove, 0);
    assert!(not_yet(&waiting, 1));
    assert!(fail_no_more());
    assert_eq!(ids(&waiting), [""; 0], "a no was undone");
    assert_eq!(
        whys(&swept(&waiting)),
        [Why::LetGo],
        "a no was told as a yes"
    );
    assert_eq!(left(&config), [""; 0]);
    // On a disk that takes no write, it's removed all the same.
    keep(&waiting, 2, b"x", GIVEN);
    fail_nth(Step::TempWrite, 0);
    assert_eq!(no(&waiting, 2), Ok(LetGo::Removed));
    assert!(fail_no_more());
    assert_eq!(left(&config), [""; 0]);
}

/// A disk that's full, or fails, at any write of a keep: it's said, and
/// nothing of the file is left, its head included.
#[test]
fn a_keep_the_disk_refuses_leaves_nothing() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 6);
    for step in [Step::TempWrite, Step::TempSync, Step::Rename, Step::DirSync] {
        for write in 0..3 {
            let (config, _scratch, key) = store(&format!("disk-{step:?}-{write}"));
            let waiting = WaitingFiles::of(&config, &key).unwrap();
            keep(&waiting, 1, b"before", GIVEN);
            let before = left(&config);
            fail_nth(step, write);
            let said = try_keep(&waiting, 2, &bytes, GIVEN);
            assert!(fail_no_more(), "write {write} at {step:?} never came");
            assert!(said.is_err(), "write {write} at {step:?}");
            assert_eq!(left(&config), before, "write {write} at {step:?}");
            keep(&waiting, 2, &bytes, GIVEN);
        }
    }
}

/// A yes that can't be written gives nothing, and the file waits as it did:
/// so nothing is in the inbox that could be given again.
#[test]
fn a_yes_the_disk_refuses_gives_nothing() {
    for step in [Step::TempWrite, Step::Rename, Step::DirSync] {
        let (config, _scratch, key) = store(&format!("yes-disk-{step:?}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, b"x", GIVEN);
        fail_nth(step, 0);
        assert!(waiting.give(&id_of(1)).is_err(), "{step:?}");
        assert!(fail_no_more());
        assert_eq!(ids(&waiting), [id_of(1)], "{step:?}");
        assert_eq!(yes(&waiting, 1).unwrap().bytes(), b"x");
    }
}

/// The inbox was full: the file waits on, for another yes or a no.
#[test]
fn a_file_the_inbox_refused_waits_on() {
    let (config, _scratch, key) = store("refused");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let given = keep(&waiting, 1, b"x", GIVEN);
    yes(&waiting, 1).unwrap().waits_on(&mut |_| ()).unwrap();
    assert_eq!(listed(&waiting), [given]);
    assert_eq!(swept(&waiting), []);
    yes(&waiting, 1).unwrap().waits_on(&mut |_| ()).unwrap();
    assert_eq!(no(&waiting, 1), Ok(LetGo::Removed));
}

/// The disk filled while the inbox refused the file: that's said, and the
/// file waits all the same, for either answer. The next sweep writes it.
#[test]
fn a_refused_file_waits_on_though_the_disk_is_full() {
    let (config, _scratch, key) = store("refused-full");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let refused = || {
        let giving = yes(&waiting, 1).unwrap();
        fail_nth(Step::TempWrite, 0);
        assert!(giving.waits_on(&mut |_| ()).is_err());
        assert!(fail_no_more());
        assert_eq!(ids(&waiting), [id_of(1)]);
    };
    refused();
    refused();
    // A disk that's still full keeps it so.
    fail_nth(Step::TempWrite, 0);
    assert!(sweep_at(&waiting, GIVEN, 0).1.is_err());
    assert!(fail_no_more());
    assert_eq!(ids(&waiting), [id_of(1)]);
    assert_eq!(swept(&waiting), []);
    restarted(1);
    assert_eq!(ids(&waiting), [id_of(1)], "the sweep didn't write it");
    // A no is one, though its copy couldn't go: the next sweep doesn't have
    // it wait again.
    refused();
    fail_nth(Step::Remove, 0);
    assert!(not_yet(&waiting, 1));
    assert!(fail_no_more());
    assert_eq!(whys(&swept(&waiting)), [Why::LetGo]);
    // Where Hatchling stops before the sweep, nobody can say it.
    keep(&waiting, 1, b"x", GIVEN);
    refused();
    restarted(1);
    assert_eq!(whys(&swept(&waiting)), [Why::CutShort]);
}

/// Refused once while the disk was full, and once when it wasn't: the second
/// time it's written that the file waits, so it does after a restart too.
#[test]
fn a_file_refused_again_waits_on_after_a_restart() {
    let (config, _scratch, key) = store("refused-again");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    fail_nth(Step::TempWrite, 1);
    assert!(yes(&waiting, 1).unwrap().waits_on(&mut |_| ()).is_err());
    assert!(fail_no_more());
    yes(&waiting, 1).unwrap().waits_on(&mut |_| ()).unwrap();
    restarted(1);
    assert_eq!(ids(&waiting), [id_of(1)]);
}

/// A yes the disk failed to take back, as it failed to take it: nothing was
/// given, so the file waits, as is said.
#[test]
fn a_yes_that_cant_be_taken_back_leaves_the_file_waiting() {
    let (config, _scratch, key) = store("yes-stuck");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    // Written, renamed, and then the disk takes nothing more.
    stop_at(3);
    assert!(waiting.give(&id_of(1)).is_err());
    assert!(fail_no_more());
    assert_eq!(ids(&waiting), [id_of(1)]);
    assert_eq!(swept(&waiting), []);
    restarted(1);
    assert_eq!(yes(&waiting, 1).unwrap().bytes(), b"x");
}

/// While one is being put in the inbox: a second yes, as from another device,
/// puts nothing, a no doesn't say it's gone, and a sweep leaves it alone.
#[test]
fn one_being_given_is_neither_given_again_nor_let_go() {
    let (config, _scratch, key) = store("going");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let given = keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 8), GIVEN);
    let before = left(&config);
    let giving = yes(&waiting, 1).unwrap();
    let another = WaitingFiles::of(&config, &key).unwrap();
    assert!(matches!(another.give(&id_of(1)), Ok(Given::Going)));
    assert_eq!(no(&another, 1), Ok(LetGo::Going));
    for ran in [0, WAITING_SECS + GAP_SECS] {
        assert_eq!(sweep_at(&another, GIVEN, ran), (vec![], Ok(())));
    }
    // Asked for as it goes in, the list would have the owner asked again.
    assert_eq!(ids(&another), [""; 0], "it's listed as one that waits");
    assert_eq!(left(&config), before);
    // What was putting it failed without a word: whether it's in isn't
    // known, so it's not given again.
    drop(giving);
    assert_eq!(ids(&another), [""; 0]);
    assert!(matches!(another.give(&id_of(1)), Ok(Given::Gone)));
    let cut = Swept {
        id: id_of(1),
        file: Some(given),
        why: Why::CutShort,
        placed_as: None,
        is_said: false,
    };
    assert_eq!(swept(&another), [cut]);
    assert_eq!(left(&config), [""; 0]);
}

/// Once the inbox confirmed it, a Hatchling that stops is one that knows it's
/// in the next time, by the inbox's name, and the broker's bytes are gone. The
/// disk may be full till the bytes go.
#[test]
fn one_the_inbox_confirmed_is_known_to_be_in() {
    let (config, _scratch, key) = store("confirmed");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for (n, is_full) in [(1, false), (2, true)] {
        let given = keep(&waiting, n, &bytes_of(CHUNK_BYTES + 1, 8), GIVEN);
        let mut giving = yes(&waiting, n).unwrap();
        if is_full {
            fail_nth(Step::TempWrite, 0);
        }
        assert_eq!(giving.placed("0003-key.txt"), Ok(()));
        assert_eq!(fail_no_more(), is_full);
        assert_eq!(left(&config), [head_name(&entry_key(n))]);
        assert!(matches!(waiting.give(&id_of(n)), Ok(Given::Going)));
        drop(giving);
        restarted(n);
        assert_eq!(ids(&waiting), [""; 0]);
        assert!(matches!(waiting.give(&id_of(n)), Ok(Given::Gone)));
        assert_eq!(no(&waiting, n), Ok(LetGo::Gone));
        let is_in = Swept {
            id: id_of(n),
            file: Some(given),
            why: Why::Placed,
            placed_as: Some(String::from("0003-key.txt")),
            is_said: false,
        };
        assert_eq!(swept(&waiting), [is_in]);
        assert_eq!(left(&config), [""; 0]);
    }
}

/// Where the word can't all be told, each sweep tries again, and knows that
/// the chat was told, till Hatchling starts again. Such a file never waits.
#[test]
fn what_the_chat_was_told_is_known_till_a_restart() {
    let (config, _scratch, key) = store("said");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for n in 1..=3 {
        keep(&waiting, n, b"x", GIVEN);
    }
    for is_said in [false, true] {
        // The second is another window's, late.
        let mut cant = |swept: &Swept| {
            assert_eq!(swept.is_said, is_said);
            Err(String::from("no line"))
        };
        assert_eq!(waiting.let_go(&id_of(1), &mut cant), Ok(LetGo::Removed));
    }
    let mut giving = yes(&waiting, 2).unwrap();
    giving.placed("0001-key.txt").unwrap();
    giving.unlogged();
    yes(&waiting, 3).unwrap().unlogged();
    let sweep = || {
        let (mut last, at) = after(3600);
        let mut said = Vec::new();
        let end = waiting.sweep(&mut last, GIVEN, at, &mut |swept| {
            said.push((swept.why, swept.is_said));
            Err(String::from("no line"))
        });
        assert_eq!(end, Err(String::from("no line")));
        said
    };
    let expected = |is_said| [Why::LetGo, Why::Placed, Why::CutShort].map(|why| (why, is_said));
    assert_eq!(sweep(), expected(true));
    assert_eq!(sweep(), expected(true));
    for n in 1..=3 {
        assert!(matches!(waiting.give(&id_of(n)), Ok(Given::Gone)), "{n}");
        restarted(n);
    }
    assert_eq!(ids(&waiting), [""; 0]);
    assert_eq!(sweep(), expected(false));
    assert_eq!(sweep(), expected(true));
    assert_eq!(swept(&waiting).len(), 3);
    assert_eq!(left(&config), [""; 0]);
    assert!((1..=3).all(|n| !told().contains(&id_of(n))));
}

/// The inbox confirmed it and the disk takes no write, nor lets anything of it
/// go: a sweep of the same Hatchling knows that it's in, and by what name.
#[test]
fn a_name_the_disk_didnt_take_is_known_till_a_restart() {
    let (config, _scratch, key) = store("unwritten");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let placed_unwritten = |n| {
        keep(&waiting, n, b"x", GIVEN);
        let mut giving = yes(&waiting, n).unwrap();
        fail_from(Step::TempWrite, 0, 2);
        assert!(giving.placed("0003-key.txt").is_err());
        assert!(fail_no_more());
        giving.unlogged();
    };
    placed_unwritten(1);
    let told = swept(&waiting);
    assert_eq!(whys(&told), [Why::Placed]);
    let name = |told: &[Swept]| told.first().and_then(|swept| swept.placed_as.clone());
    assert_eq!(name(&told).as_deref(), Some("0003-key.txt"));
    assert_eq!(left(&config), [""; 0]);
    assert!(
        !names().contains_key(&id_of(1)),
        "it's known of one that's gone"
    );
    placed_unwritten(2);
    restarted(2);
    assert_eq!(whys(&swept(&waiting)), [Why::CutShort]);
}

/// Told, with its line, and then its head can't go: a sweep of the same
/// Hatchling finishes with it, and knows that the chat was told.
#[test]
fn one_told_whose_head_stays_is_not_told_again() {
    let (config, _scratch, key) = store("head-stays");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let mut giving = yes(&waiting, 1).unwrap();
    giving.placed("0001-key.txt").unwrap();
    fail_nth(Step::Remove, 0);
    assert!(giving.over().is_err());
    assert!(fail_no_more());
    let told = swept(&waiting);
    assert_eq!(whys(&told), [Why::Placed]);
    assert!(told.iter().all(|swept| swept.is_said));
    assert_eq!(left(&config), [""; 0]);
    assert!(!told_has(1), "it's known of one that's gone");
    keep(&waiting, 2, b"x", GIVEN);
    let mut giving = yes(&waiting, 2).unwrap();
    giving.placed("0002-key.txt").unwrap();
    giving.over().unwrap();
    assert!(!told_has(2) && !names().contains_key(&id_of(2)));
}

/// Whether it's known in memory that the chat was told of file `n`.
fn told_has(n: u64) -> bool {
    told().contains(&id_of(n))
}

/// A yes that the inbox refused is done with once the file waits again: a
/// second one, given before the first is dropped, is held by its own mark, and
/// no third gives the file while it goes in.
#[test]
fn a_yes_that_is_over_ends_no_newer_one() {
    let (config, _scratch, key) = store("newer-yes");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let mut first = yes(&waiting, 1).unwrap();
    first.back(&mut |_| ()).unwrap();
    let second = yes(&waiting, 1).unwrap();
    drop(first);
    assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Going)));
    assert_eq!(no(&waiting, 1), Ok(LetGo::Going));
    assert_eq!(sweep_at(&waiting, GIVEN, 0), (vec![], Ok(())));
    second.waits_on(&mut |_| ()).unwrap();
    assert_eq!(ids(&waiting), [id_of(1)]);
    // Nor does one that's dropped take away a mark that isn't a yes's.
    let third = yes(&waiting, 1).unwrap();
    hold().insert(id_of(1), Held::Back);
    drop(third);
    assert_eq!(hold().get(&id_of(1)), Some(&Held::Back));
}

/// Two yeses in the same moment give the file once.
#[test]
fn of_two_yeses_at_once_one_gives_the_file() {
    let (config, _scratch, key) = store("at-once");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let start = std::sync::Barrier::new(4);
    let id = id_of(1);
    let given = std::thread::scope(|scope| {
        let threads = [(); 4].map(|()| {
            scope.spawn(|| {
                start.wait();
                let giving = waiting.give(&id);
                let is_given = matches!(giving, Ok(Given::Now(_)));
                start.wait();
                is_given
            })
        });
        threads.map(|thread| usize::from(thread.join().unwrap()))
    });
    assert_eq!(given.iter().sum::<usize>(), 1);
}

/// The threat: what the agent gets isn't what was checked. A piece changed,
/// cut, gone, or in another's place gives nothing, and the owner can still
/// say no.
#[test]
fn a_file_whose_kept_bytes_changed_is_not_given() {
    let bytes = bytes_of(2 * CHUNK_BYTES, 9);
    let (config, _scratch, key) = store("changed");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let root = &config.scheduler.library;
    let piece = |n: u64, at| piece_name(&entry_key(n), at);
    for (n, how) in (1_u64..).zip(["changed", "shorter", "gone", "moved", "raw"]) {
        keep(&waiting, n, &bytes, GIVEN);
        let name = named(&piece(n, 1)).unwrap();
        let vault = waiting.vault().unwrap();
        let put = |bytes: Vec<u8>| {
            vault
                .store_quietly(&name, &Secret::new(bytes).unwrap())
                .unwrap();
        };
        match how {
            "changed" => put(vec![b'?'; CHUNK_BYTES]),
            "shorter" => put(vec![b'?'; 1]),
            "gone" => vault.remove_quietly(&name).unwrap(),
            "moved" => {
                std::fs::copy(root.join(piece(n, 0)), root.join(piece(n, 1))).unwrap();
            }
            _ => std::fs::write(root.join(piece(n, 1)), b"raw").unwrap(),
        }
        let said = waiting.give(&id_of(n)).unwrap();
        assert!(matches!(said, Given::Damaged), "{how}: {said:?}");
        assert_eq!(ids(&waiting), [id_of(n)], "{how}");
        assert_eq!(no(&waiting, n), Ok(LetGo::Removed));
        assert_eq!(left(&config), [""; 0], "{how}");
    }
}

/// A head that can't be a file's costs that file and no other: it's never
/// shown nor given, and the next sweep removes it. The store alone: with one
/// that isn't even an envelope, as the last here, Hatchling doesn't start, as
/// with any such file in a sealed store.
#[test]
fn a_damaged_head_costs_its_own_file_alone() {
    let (config, _scratch, key) = store("damaged-head");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"stays", GIVEN);
    let changed = |n, change: &dyn Fn(&mut Kept)| {
        let mut file = sized(n, 1);
        change(&mut file);
        file
    };
    pretend(&waiting, 2, &changed(3, &|_| ()));
    pretend(
        &waiting,
        3,
        &changed(3, &|file| file.bytes = FILE_IN_BYTES + 1),
    );
    pretend(
        &waiting,
        4,
        &changed(4, &|file| file.stem = String::from("../a")),
    );
    pretend(&waiting, 5, &changed(5, &|file| file.sha256.clear()));
    pretend(
        &waiting,
        6,
        &changed(6, &|file| file.name = "n".repeat(256)),
    );
    pretend(&waiting, 7, &"not a file");
    pretend(
        &waiting,
        9,
        &changed(9, &|file| file.placed_as = Some(String::from("../9"))),
    );
    let raw = head_name(&entry_key(8));
    std::fs::write(config.scheduler.library.join(raw), b"raw").unwrap();
    assert_eq!(ids(&waiting), [id_of(1)]);
    for n in 2..=9 {
        assert!(matches!(waiting.give(&id_of(n)), Ok(Given::Gone)), "{n}");
        assert_eq!(no(&waiting, n), Ok(LetGo::Gone), "{n}");
    }
    let expected: Vec<Swept> = (2..=9)
        .map(|n| Swept {
            id: id_of(n),
            file: None,
            why: Why::Damaged,
            placed_as: None,
            is_said: false,
        })
        .collect();
    assert_eq!(swept(&waiting), expected);
    assert_eq!(left(&config).len(), 2);
    assert_eq!(yes(&waiting, 1).unwrap().bytes(), b"stays");
}

/// A disk that fails a read for a moment loses nothing: that's an error, not
/// a file that's damaged, whether it was the head or a piece.
#[test]
fn a_read_that_fails_once_drops_nothing() {
    let (config, _scratch, key) = store("unread");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 1), GIVEN);
    let before = left(&config);
    let failing = |read, what: &dyn Fn() -> bool| {
        fail_nth(Step::Read, read);
        let failed = what();
        assert!(fail_no_more(), "read {read} never came");
        failed
    };
    assert!(failing(0, &|| sweep_at(&waiting, GIVEN, 0).1.is_err()));
    assert!(failing(0, &|| waiting.list().unwrap().unread == 1));
    for read in 0..3 {
        assert!(
            failing(read, &|| waiting.give(&id_of(1)).is_err()),
            "{read}"
        );
    }
    assert!(failing(0, &|| no(&waiting, 1).is_err()));
    assert_eq!(left(&config), before);
    assert_eq!(ids(&waiting), [id_of(1)]);
}

/// One head that can never be read, as on a bad place of the disk: the
/// others are listed, kept and swept, and that one is said to be there.
#[test]
fn one_that_cant_be_read_stops_no_other() {
    let (config, _scratch, key) = store("unreadable");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 2, b"stays", GIVEN);
    let head = config.scheduler.library.join(head_name(&entry_key(1)));
    std::os::unix::fs::symlink("nowhere", &head).unwrap();
    let listed = || {
        let Listed { files, unread } = waiting.list().unwrap();
        let ids: Vec<String> = files.into_iter().map(|file| file.id).collect();
        (ids, unread)
    };
    assert_eq!(listed(), (vec![id_of(2)], 1));
    keep(&waiting, 3, b"x", GIVEN);
    fail_nth(Step::Remove, 0);
    assert!(not_yet(&waiting, 3));
    assert!(fail_no_more());
    let (told, end) = sweep_at(&waiting, GIVEN, 0);
    assert_eq!(whys(&told), [Why::LetGo]);
    assert!(
        end.is_err(),
        "nothing was said of the one that can't be read"
    );
    assert_eq!(listed(), (vec![id_of(2)], 1));
    // It may be as large as any: so much is kept free for it.
    for n in 4..=9 {
        pretend(&waiting, n, &sized(n, FILE_IN_BYTES));
    }
    pretend(&waiting, 2, &sized(2, FILE_IN_BYTES - 1));
    keep(&waiting, 10, b"x", GIVEN);
    let mut told = Vec::new();
    let new = NewFile {
        id: &id_of(11),
        name: "a",
        stem: "a",
        bytes: b"x",
        is_name_clear: true,
    };
    let mut tell = |swept: &Swept| {
        told.push(swept.clone());
        Ok(())
    };
    let said = waiting.keep(&new, GIVEN, &mut tell, &mut |_| ());
    assert_eq!((said, told), (Ok(Err(Full::Bytes)), vec![]));
}

/// What a sweep removes is told, by the owner's name for it, whatever fails
/// later in the same sweep; and the head of one that couldn't be told stays,
/// for the next to tell it.
#[test]
fn what_a_sweep_removes_is_always_told() {
    // The second can't be removed, or read: the other two go, and are told
    // of. One that couldn't go was told already, and is told again.
    for (step, expected) in [
        (Step::Remove, [1, 2, 3, 2].as_slice()),
        (Step::Read, &[1, 3, 2]),
    ] {
        let (config, _scratch, key) = store(&format!("told-{step:?}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        for n in 1..=3 {
            keep(&waiting, n, b"x", GIVEN);
            drop(yes(&waiting, n));
        }
        let mut heads: Vec<String> = (1..=3).map(|n| head_name(&entry_key(n))).collect();
        heads.sort();
        let (mut last, at) = after(0);
        let end = waiting.sweep(&mut last, GIVEN, at, &mut nothing_goes);
        assert!(end.is_err());
        assert_eq!(left(&config), heads, "one went and wasn't told");
        fail_nth(step, 1);
        let (mut told, end) = sweep_at(&waiting, GIVEN, 0);
        assert!(fail_no_more());
        assert!(end.is_err(), "{step:?}");
        told.extend(swept(&waiting));
        let by_name: Vec<(String, String)> = told
            .into_iter()
            .map(|swept| (swept.id, swept.file.unwrap().name))
            .collect();
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|n| (id_of(*n), String::from("key.txt")))
            .collect();
        assert_eq!(by_name, expected, "{step:?}");
        assert_eq!(left(&config), [""; 0]);
    }
}

/// Where it looks full, what waits no longer goes at once, and is told: the
/// owner isn't asked to answer for a file they can't see.
#[test]
fn what_waits_no_longer_makes_room_at_once() {
    let (config, _scratch, key) = store("room");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    for n in 1..=18 {
        keep(&waiting, n, b"x", GIVEN);
    }
    keep(&waiting, 19, b"x", GIVEN);
    drop(yes(&waiting, 19));
    pretend(&waiting, 20, &"not a file");
    let mut told = Vec::new();
    for n in 21..=23 {
        let id = id_of(n);
        let new = NewFile {
            id: &id,
            name: "a",
            stem: "a",
            bytes: b"x",
            is_name_clear: true,
        };
        let mut tell = |swept: &Swept| {
            told.push(swept.clone());
            Ok(())
        };
        let said = waiting.keep(&new, GIVEN + YEAR, &mut tell, &mut |_| ());
        assert_eq!(said.unwrap().is_ok(), n < 23, "{n}");
    }
    assert_eq!(whys(&told), [Why::CutShort, Why::Damaged]);
    assert_eq!(ids(&waiting).len(), 20, "one that waits was dropped");
}

/// A key change that was cut short, and Hatchling started under the old key:
/// what's under the next one looks damaged, and isn't. Nothing of it goes,
/// and once the change is finished the file is as it was.
#[test]
fn a_key_change_cut_short_loses_no_file() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 4);
    let mut unread = 0;
    for step in 0.. {
        let (config, scratch, old) = store(&format!("rekey-cut-{step}"));
        let waiting = WaitingFiles::of(&config, &old).unwrap();
        keep(&waiting, 1, &bytes, GIVEN);
        let keys = scratch.0.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
        let stores = [(Store::LIBRARY, config.scheduler.library.clone())];
        let change = || crate::vault_ops::rekey_vault(&stores, &old, &keys.join("new"));
        stop_at(step);
        let said = change();
        let stopped = fail_no_more();
        assert_eq!(said.is_err(), stopped, "step {step}");
        let mut was_given = false;
        if waiting.vault().is_ok() {
            let before = left(&config);
            assert_eq!(swept(&waiting), [], "step {step}");
            assert_eq!(left(&config), before, "step {step}");
            unread += waiting.list().unwrap().unread;
            let said = waiting.give(&id_of(1));
            // An answer meanwhile is never told that nothing waits.
            assert!(matches!(said, Ok(Given::Now(_)) | Err(_)), "step {step}");
            was_given = said.is_ok();
            drop(said);
        }
        if stopped {
            change().unwrap();
        }
        restarted(1);
        let new = FileKey::new(keys.join("new")).load().unwrap();
        let waiting = WaitingFiles::of(&config, &new).unwrap();
        assert_eq!(left(&config).len(), 3, "step {step}");
        // Given meanwhile, it's one yes that was cut short: else it waits.
        let is_whole = yes(&waiting, 1).map(|giving| giving.bytes() == bytes);
        let expected = (!was_given).then_some(true);
        assert_eq!(is_whole, expected, "step {step}");
        if !stopped {
            break;
        }
    }
    assert!(unread > 0, "no head was ever under the next key");
}

/// A store that can't be opened, others may read it or its key is another's:
/// each operation says so, and none takes it for an empty one.
#[test]
fn a_store_that_cant_be_opened_is_an_error() {
    let (config, _scratch, key) = store("shut");
    keep(&WaitingFiles::of(&config, &key).unwrap(), 1, b"x", GIVEN);
    let refuses = |waiting: &WaitingFiles<'_>| {
        try_keep(waiting, 2, b"y", GIVEN).is_err()
            && waiting.list().is_err()
            && waiting.give(&id_of(1)).is_err()
            && no(waiting, 1).is_err()
            && sweep_at(waiting, GIVEN, 0).1.is_err()
    };
    let other = MasterKey::generate().unwrap();
    assert!(refuses(&WaitingFiles::of(&config, &other).unwrap()));
    let root = &config.scheduler.library;
    let allow = |mode| {
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o755);
    assert!(refuses(&WaitingFiles::of(&config, &key).unwrap()));
    allow(0o700);
    assert_eq!(ids(&WaitingFiles::of(&config, &key).unwrap()), [id_of(1)]);
}

/// What can't be a file on its way in isn't kept, and an id that can't be one
/// names no file: neither reaches a path.
#[test]
fn what_cant_be_a_file_is_not_kept_nor_found() {
    let (config, _scratch, key) = store("odd");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    assert_eq!(ids(&waiting), [""; 0]);
    let good = id_of(1);
    let long = "n".repeat(256);
    for (id, name, stem) in [
        ("file-1", "a", "a"),
        ("0001-key.txt", "a", "a"),
        (good.trim_start_matches("file-"), "a", "a"),
        (good.as_str(), "a", "../a"),
        (good.as_str(), "a", ""),
        (good.as_str(), long.as_str(), "a"),
    ] {
        let new = NewFile {
            id,
            name,
            stem,
            bytes: b"x",
            is_name_clear: true,
        };
        assert!(
            waiting
                .keep(&new, GIVEN, &mut nothing_goes, &mut |_| ())
                .is_err(),
            "{id} {stem}"
        );
    }
    assert_eq!(left(&config), [""; 0]);
    for id in ["", "file-", "../../library", "library-index"] {
        assert!(matches!(waiting.give(id), Ok(Given::Gone)), "{id}");
        assert_eq!(
            waiting.let_go(id, &mut nothing_goes),
            Ok(LetGo::Gone),
            "{id}"
        );
    }
}

/// The longest name there can be, all of it written as escapes, fits a head.
#[test]
fn the_longest_name_fits() {
    let (config, _scratch, key) = store("longest-name");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let name = "\u{1}".repeat(FILE_IN_NAME_BYTES);
    let new = NewFile {
        id: &id_of(1),
        name: &name,
        stem: &"s".repeat(64),
        bytes: b"x",
        is_name_clear: true,
    };
    let file = waiting
        .keep(&new, GIVEN, &mut nothing_goes, &mut |_| ())
        .unwrap()
        .unwrap();
    assert_eq!(listed(&waiting), [file]);
}

/// A head a later version added to reads as before: going back a version
/// loses no file.
#[test]
fn a_head_with_more_in_it_is_read() {
    let (config, _scratch, key) = store("later");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let file = sized(1, 1).shown();
    let mut head = serde_json::to_value(sized(1, 1)).unwrap();
    head.as_object_mut()
        .unwrap()
        .insert(String::from("device"), "phone".into());
    pretend(&waiting, 1, &head);
    assert_eq!(listed(&waiting), [file]);
    assert_eq!(swept(&waiting), []);
}

/// A head that doesn't say whether its name was looked through is read, and
/// its name isn't taken for one that holds no secret.
#[test]
fn a_name_nothing_is_said_of_is_not_clear() {
    let (config, _scratch, key) = store("unsaid");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let mut head = serde_json::to_value(sized(1, 1)).unwrap();
    head.as_object_mut()
        .unwrap()
        .remove("is_name_clear")
        .unwrap();
    pretend(&waiting, 1, &head);
    let clear: Vec<bool> = listed(&waiting).iter().map(|of| of.is_name_clear).collect();
    assert_eq!(clear, [false]);
}

/// The Library and these files share a store and see nothing of each other.
/// The released 0.13.0 has the same Library, so going back to it does no harm.
#[test]
fn the_library_and_what_waits_see_nothing_of_each_other() {
    let (config, _scratch, key) = store("beside");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let library = Library::of(&config, &key).unwrap();
    let kept_now = |name: &str, bytes: &[u8]| {
        let kept = library.keep(name, bytes, "2026-12-27T00:00:00Z");
        kept.unwrap().unwrap()
    };
    let first = kept_now("first", b"from before");
    keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 1), GIVEN);
    let entries = left(&config);
    assert_eq!(library.items().unwrap(), std::slice::from_ref(&first));
    let second = kept_now("second", &bytes_of(CHUNK_BYTES + 1, 2));
    library.new_conversation().unwrap();
    assert!(library.remove(&first.id).unwrap());
    assert_eq!(left(&config), entries, "the Library changed what waits");
    assert_eq!(no(&waiting, 1), Ok(LetGo::Removed));
    sweep_at(&waiting, GIVEN + WAITING_SECS, 0).1.unwrap();
    assert_eq!(library.items().unwrap(), std::slice::from_ref(&second));
    assert_eq!(
        library.fetch(&second.id).unwrap(),
        Some(bytes_of(CHUNK_BYTES + 1, 2))
    );
}

/// A key change reseals what waits with the rest of the store: a yes after it
/// gives the same bytes, and the old key opens nothing.
#[test]
fn what_waits_goes_with_a_key_change() {
    let (config, scratch, old) = store("rekey");
    let bytes = bytes_of(CHUNK_BYTES + 1, 3);
    keep(&WaitingFiles::of(&config, &old).unwrap(), 1, &bytes, GIVEN);
    let keys = scratch.0.join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
    let stores = [(Store::LIBRARY, config.scheduler.library.clone())];
    let reports = crate::vault_ops::rekey_vault(&stores, &old, &keys.join("new")).unwrap();
    assert!(matches!(reports.as_slice(), [(_, report)] if report.rekeyed == 3));
    let new = FileKey::new(keys.join("new")).load().unwrap();
    assert!(WaitingFiles::of(&config, &old).unwrap().list().is_err());
    let waiting = WaitingFiles::of(&config, &new).unwrap();
    assert!(yes(&waiting, 1).unwrap().bytes() == bytes, "other bytes");
}

/// A piece that doesn't open while a key change is unfinished may be under the
/// next key: the owner isn't told that the file is damaged till it's finished.
#[test]
fn a_piece_under_the_next_key_is_not_damaged() {
    let (config, _scratch, key) = store("rekey-piece");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let root = &config.scheduler.library;
    std::fs::write(root.join(piece_name(&entry_key(1), 0)), b"other").unwrap();
    let next = root.join(STORE_KEY_NEXT);
    std::fs::write(&next, b"next").unwrap();
    assert!(waiting.give(&id_of(1)).is_err());
    assert_eq!(ids(&waiting), [id_of(1)]);
    std::fs::remove_file(&next).unwrap();
    assert!(matches!(waiting.give(&id_of(1)), Ok(Given::Damaged)));
}

/// A file shows as which it is and how big, on its way in, while it waits and
/// on its way to the inbox.
#[test]
fn each_file_shows_its_id_and_size() {
    let (config, _scratch, key) = store("shown");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let new = NewFile {
        id: &id_of(1),
        name: "key.txt",
        stem: "key.txt",
        bytes: &bytes_of(4321, 7),
        is_name_clear: true,
    };
    let coming = format!("{new:?}");
    let waits = format!("{:?}", keep(&waiting, 1, new.bytes, GIVEN));
    let going = format!("{:?}", yes(&waiting, 1).unwrap());
    for shown in [coming, waits, going] {
        assert!(shown.contains(&id_of(1)) && shown.contains("4321"));
    }
}

/// The log has a line for each file kept or removed, by its id: nothing of
/// its name, which is the owner's, nor of its bytes.
#[test]
fn the_log_never_names_a_file() {
    let (config, _scratch, key) = store("log");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let logged = crate::test_log::captured(|| {
        let new = NewFile {
            id: &id_of(1),
            name: "my-bank-login.txt",
            stem: "my-bank-login.txt",
            bytes: b"hunter2-hunter2",
            is_name_clear: true,
        };
        let shown = format!("{new:?}");
        assert!(!shown.contains("bank") && !shown.contains("hunter2"));
        waiting
            .keep(&new, GIVEN, &mut nothing_goes, &mut |_| ())
            .unwrap()
            .unwrap();
        let giving = yes(&waiting, 1).unwrap();
        let shown = format!("{giving:?}");
        assert!(!shown.contains("bank") && !shown.contains("hunter2"));
        giving.waits_on(&mut |_| ()).unwrap();
        let shown = format!("{:?}", listed(&waiting));
        assert!(!shown.contains("bank"));
        no(&waiting, 1).unwrap();
    });
    assert!(!logged.contains("bank") && !logged.contains("hunter2"));
    let info = logged.lines().filter(|line| line.contains(" INFO"));
    assert_eq!(info.filter(|line| line.contains(&id_of(1))).count(), 2);
}

#[path = "going_tests.rs"]
mod going;
