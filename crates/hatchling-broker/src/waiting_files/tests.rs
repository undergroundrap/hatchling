//! The files that wait for the owner's yes, in a scratch directory under a
//! fresh master key.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use hatchling_vault::fault::{Step, fail_no_more, fail_nth, stop_at};
use hatchling_vault::{FileKey, MasterKey};

use super::*;
use crate::library::CHUNK_BYTES;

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
    };
    waiting.keep(&given, now)
}

/// [`try_keep`], which has to go.
fn keep(waiting: &WaitingFiles<'_>, n: u64, bytes: &[u8], now: u64) -> WaitingFile {
    try_keep(waiting, n, bytes, now).unwrap().unwrap()
}

/// The ids of what waits at `now`.
fn ids(waiting: &WaitingFiles<'_>, now: u64) -> Vec<String> {
    let listed = waiting.list(now).unwrap();
    listed.into_iter().map(|file| file.id).collect()
}

/// The yes to file `n`: what's to be put in the inbox.
fn yes<'w, 'k>(waiting: &'w WaitingFiles<'k>, n: u64, now: u64) -> Option<Giving<'w, 'k>> {
    match waiting.give(&id_of(n), now).unwrap() {
        Given::Now(giving) => Some(giving),
        Given::Going | Given::Gone | Given::Damaged => None,
    }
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
fn sized(n: u64, bytes: u64) -> WaitingFile {
    WaitingFile {
        id: id_of(n),
        name: String::from("big.bin"),
        stem: String::from("big.bin"),
        bytes,
        sha256: "0".repeat(64),
        since: GIVEN,
        answered: false,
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
        assert_eq!(waiting.list(GIVEN).unwrap(), std::slice::from_ref(&given));
        let giving = yes(&waiting, n, GIVEN).unwrap();
        assert_eq!(giving.file(), &given);
        assert!(giving.bytes() == bytes, "{size} bytes came back others");
        giving.over().unwrap();
        assert_eq!(ids(&waiting, GIVEN), [""; 0]);
        assert_eq!(left(&config), [""; 0], "{size}");
        assert!(yes(&waiting, n, GIVEN).is_none(), "given twice");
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
        for plain in [&b"horse"[..], b"key.txt", b"since"] {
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
    assert_eq!(waiting.let_go(&id_of(1), GIVEN), Ok(LetGo::Removed));
    assert_eq!(ids(&waiting, GIVEN), [id_of(2)]);
    assert_eq!(left(&config).len(), 2, "something of it is left");
    assert_eq!(waiting.let_go(&id_of(1), GIVEN), Ok(LetGo::Gone));
    assert!(matches!(waiting.give(&id_of(1), GIVEN), Ok(Given::Gone)));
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
    assert_eq!(ids(&waiting, GIVEN + 1), [id_of(9), id_of(1)]);
    let giving = yes(&waiting, 1, GIVEN + 1).unwrap();
    assert_eq!(giving.bytes(), b"the newer");
    giving.over().unwrap();
    assert_eq!(ids(&waiting, GIVEN + 1), [id_of(9)]);
    assert_eq!(yes(&waiting, 9, GIVEN + 1).unwrap().bytes(), b"the older");
    // And one id is never two files.
    keep(&waiting, 3, b"first", GIVEN);
    assert!(try_keep(&waiting, 3, b"second", GIVEN).is_err());
    assert_eq!(yes(&waiting, 3, GIVEN).unwrap().bytes(), b"first");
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
    let before = ids(&waiting, GIVEN);
    assert_eq!(before.len(), 20);
    let entries = left(&config);
    assert_eq!(try_keep(&waiting, 21, b"x", GIVEN), Ok(Err(Full::Files)));
    assert_eq!((ids(&waiting, GIVEN), left(&config)), (before, entries));
    // An answer for one makes room for one.
    assert_eq!(waiting.let_go(&id_of(4), GIVEN), Ok(LetGo::Removed));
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

/// Nobody answers: the file waits for seven days and no second more, whether
/// a sweep has come by or not.
#[test]
fn a_file_nobody_answers_for_waits_seven_days() {
    let (config, _scratch, key) = store("seven-days");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 2), GIVEN);
    keep(&waiting, 2, b"a day later", GIVEN + 86_400);
    let last = GIVEN + WAITING_SECS - 1;
    assert_eq!(waiting.sweep(last), Ok(Vec::new()));
    assert_eq!(ids(&waiting, last), [id_of(1), id_of(2)]);
    // A yes in the last second counts, and one after it doesn't.
    yes(&waiting, 1, last).unwrap().waits_on().unwrap();
    let over = last + 1;
    assert_eq!(ids(&waiting, over), [id_of(2)]);
    assert!(matches!(waiting.give(&id_of(1), over), Ok(Given::Gone)));
    assert_eq!(waiting.let_go(&id_of(1), over), Ok(LetGo::Gone));
    let swept = Swept {
        id: id_of(1),
        why: Why::NoAnswer,
    };
    assert_eq!(waiting.sweep(over), Ok(vec![swept]));
    assert_eq!(left(&config).len(), 2, "something of it is left");
    assert_eq!(waiting.sweep(over), Ok(Vec::new()));
    assert_eq!(ids(&waiting, over), [id_of(2)]);
}

/// A clock that was years ahead as the file was given doesn't keep it for
/// years: it counts from when the clock is right.
#[test]
fn a_file_given_by_a_wrong_clock_waits_seven_days_too() {
    let (config, _scratch, key) = store("clock");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN + 400_000_000);
    assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()));
    let listed = waiting.list(GIVEN).unwrap();
    assert!(matches!(listed.as_slice(), [file] if file.since == GIVEN));
    assert_eq!(ids(&waiting, GIVEN + WAITING_SECS - 1), [id_of(1)]);
    assert_eq!(waiting.sweep(GIVEN + WAITING_SECS).unwrap().len(), 1);
    assert_eq!(left(&config), [""; 0]);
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
        assert_eq!(ids(&waiting, GIVEN), [""; 0]);
        stop_at(step);
        let said = try_keep(&waiting, 1, &bytes, GIVEN);
        let stopped = fail_no_more();
        assert_eq!(said.is_err(), stopped, "step {step}");
        // The next start. A head that was written is of a whole file: it
        // waits, though nobody was told so.
        let listed = ids(&waiting, GIVEN);
        assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()), "step {step}");
        assert_eq!(ids(&waiting, GIVEN), listed, "step {step}");
        if listed.is_empty() {
            assert!(stopped, "step {step}: it was said to be kept");
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            let giving = yes(&waiting, 1, GIVEN).unwrap();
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
    assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()));
    assert!(!root.join(&cut).exists());
    assert!(others.iter().all(|other| root.join(other).exists()));
    assert_eq!(ids(&waiting, GIVEN), [id_of(1)]);
}

/// Hatchling killed before each change a yes makes, till the copy is gone:
/// before the yes was written the file waits as it did, and from then on it
/// never does, nor is it given a second time.
#[test]
fn a_yes_stopped_at_any_point_is_never_given_twice() {
    let bytes = bytes_of(CHUNK_BYTES + 1, 4);
    let mut given_and_stopped = 0;
    for step in 0.. {
        let (config, _scratch, key) = store(&format!("stop-yes-{step}"));
        let waiting = WaitingFiles::of(&config, &key).unwrap();
        keep(&waiting, 1, &bytes, GIVEN);
        stop_at(step);
        let said = waiting.give(&id_of(1), GIVEN);
        let given = matches!(said, Ok(Given::Now(_)));
        // The inbox has it now.
        let over = match said {
            Ok(Given::Now(giving)) => giving.over().is_ok(),
            Ok(Given::Going | Given::Gone | Given::Damaged) | Err(_) => false,
        };
        let stopped = fail_no_more();
        assert!(over || stopped, "step {step}");
        // The next start.
        let listed = ids(&waiting, GIVEN);
        assert!(!given || listed.is_empty(), "step {step}: it waits again");
        let swept = waiting.sweep(GIVEN).unwrap();
        assert!(
            swept.iter().all(|file| file.why == Why::CutShort),
            "step {step}: {swept:?}"
        );
        if listed.is_empty() {
            assert!(yes(&waiting, 1, GIVEN).is_none(), "step {step}: twice");
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            assert!(
                yes(&waiting, 1, GIVEN).unwrap().bytes() == bytes,
                "other bytes"
            );
        }
        if !stopped {
            break;
        }
        given_and_stopped += usize::from(given);
    }
    // Once the yes is written: before its head goes, and each of two pieces.
    assert_eq!(given_and_stopped, 3);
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
        let said = waiting.let_go(&id_of(1), GIVEN);
        let stopped = fail_no_more();
        let listed = ids(&waiting, GIVEN);
        assert!(
            said.is_err() || listed.is_empty(),
            "step {step}: it's said to be gone, and waits"
        );
        if listed.is_empty() {
            waiting.sweep(GIVEN).unwrap();
            assert_eq!(left(&config), [""; 0], "step {step}");
        } else {
            assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()));
            assert!(
                yes(&waiting, 1, GIVEN).unwrap().bytes() == bytes,
                "other bytes"
            );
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
    assert!(waiting.let_go(&id_of(1), GIVEN).is_err());
    assert!(fail_no_more());
    assert_eq!(ids(&waiting, GIVEN), [""; 0], "a no was undone");
    assert_eq!(waiting.sweep(GIVEN).unwrap().len(), 1);
    assert_eq!(left(&config), [""; 0]);
    // On a disk that takes no write, it's removed all the same.
    keep(&waiting, 2, b"x", GIVEN);
    fail_nth(Step::TempWrite, 0);
    assert_eq!(waiting.let_go(&id_of(2), GIVEN), Ok(LetGo::Removed));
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
        assert!(waiting.give(&id_of(1), GIVEN).is_err(), "{step:?}");
        assert!(fail_no_more());
        assert_eq!(ids(&waiting, GIVEN), [id_of(1)], "{step:?}");
        assert_eq!(yes(&waiting, 1, GIVEN).unwrap().bytes(), b"x");
    }
}

/// The inbox was full: the file waits on, for another yes or a no.
#[test]
fn a_file_the_inbox_refused_waits_on() {
    let (config, _scratch, key) = store("refused");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let given = keep(&waiting, 1, b"x", GIVEN);
    yes(&waiting, 1, GIVEN).unwrap().waits_on().unwrap();
    assert_eq!(waiting.list(GIVEN).unwrap(), [given]);
    assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()));
    yes(&waiting, 1, GIVEN).unwrap().waits_on().unwrap();
    assert_eq!(waiting.let_go(&id_of(1), GIVEN), Ok(LetGo::Removed));
    // Where that can't be written, it's said.
    keep(&waiting, 2, b"x", GIVEN);
    let giving = yes(&waiting, 2, GIVEN).unwrap();
    fail_nth(Step::Rename, 0);
    assert!(giving.waits_on().is_err());
    assert!(fail_no_more());
    assert_eq!(ids(&waiting, GIVEN), [""; 0]);
}

/// While one is being put in the inbox: a second yes, as from another device,
/// puts nothing, a no doesn't say it's gone, and a sweep leaves it alone.
#[test]
fn one_being_given_is_neither_given_again_nor_let_go() {
    let (config, _scratch, key) = store("going");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, &bytes_of(CHUNK_BYTES + 1, 8), GIVEN);
    let before = left(&config);
    let giving = yes(&waiting, 1, GIVEN).unwrap();
    let another = WaitingFiles::of(&config, &key).unwrap();
    assert!(matches!(another.give(&id_of(1), GIVEN), Ok(Given::Going)));
    assert_eq!(another.let_go(&id_of(1), GIVEN), Ok(LetGo::Going));
    let late = GIVEN + WAITING_SECS;
    assert_eq!(another.sweep(late), Ok(Vec::new()));
    assert_eq!(ids(&another, late), [id_of(1)], "it isn't in yet");
    assert_eq!(left(&config), before);
    // What was putting it failed without a word: whether it's in isn't
    // known, so it's not given again.
    drop(giving);
    assert_eq!(ids(&another, GIVEN), [""; 0]);
    assert!(matches!(another.give(&id_of(1), GIVEN), Ok(Given::Gone)));
    let swept = Swept {
        id: id_of(1),
        why: Why::CutShort,
    };
    assert_eq!(another.sweep(GIVEN), Ok(vec![swept]));
    assert_eq!(left(&config), [""; 0]);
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
                let giving = waiting.give(&id, GIVEN);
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
        let said = waiting.give(&id_of(n), GIVEN).unwrap();
        assert!(matches!(said, Given::Damaged), "{how}: {said:?}");
        assert_eq!(ids(&waiting, GIVEN), [id_of(n)], "{how}");
        assert_eq!(waiting.let_go(&id_of(n), GIVEN), Ok(LetGo::Removed));
        assert_eq!(left(&config), [""; 0], "{how}");
    }
}

/// A head that can't be a file's costs that file and no other: it's never
/// shown nor given, and the next sweep removes it.
#[test]
fn a_damaged_head_costs_its_own_file_alone() {
    let (config, _scratch, key) = store("damaged-head");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"stays", GIVEN);
    let changed = |n, change: &dyn Fn(&mut WaitingFile)| {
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
    let raw = head_name(&entry_key(8));
    std::fs::write(config.scheduler.library.join(raw), b"raw").unwrap();
    assert_eq!(ids(&waiting, GIVEN), [id_of(1)]);
    for n in 2..=8 {
        assert!(
            matches!(waiting.give(&id_of(n), GIVEN), Ok(Given::Gone)),
            "{n}"
        );
        assert_eq!(waiting.let_go(&id_of(n), GIVEN), Ok(LetGo::Gone), "{n}");
    }
    let swept = waiting.sweep(GIVEN).unwrap();
    let expected: Vec<Swept> = (2..=8)
        .map(|n| Swept {
            id: id_of(n),
            why: Why::Damaged,
        })
        .collect();
    assert_eq!(swept, expected);
    assert_eq!(left(&config).len(), 2);
    assert_eq!(yes(&waiting, 1, GIVEN).unwrap().bytes(), b"stays");
}

/// A disk that fails a read for a moment loses nothing: that's an error, not
/// a file that's damaged.
#[test]
fn a_read_that_fails_once_drops_nothing() {
    let (config, _scratch, key) = store("unread");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    keep(&waiting, 1, b"x", GIVEN);
    let before = left(&config);
    let failing = |what: &dyn Fn() -> bool| {
        fail_nth(Step::Read, 0);
        let failed = what();
        assert!(fail_no_more(), "nothing was read");
        failed
    };
    assert!(failing(&|| waiting.sweep(GIVEN).is_err()));
    assert!(failing(&|| waiting.list(GIVEN).is_err()));
    assert!(failing(&|| waiting.give(&id_of(1), GIVEN).is_err()));
    assert!(failing(&|| waiting.let_go(&id_of(1), GIVEN).is_err()));
    assert!(failing(&|| try_keep(&waiting, 2, b"y", GIVEN).is_err()));
    assert_eq!(left(&config), before);
    assert_eq!(ids(&waiting, GIVEN), [id_of(1)]);
}

/// A store that can't be opened, others may read it or its key is another's:
/// each operation says so, and none takes it for an empty one.
#[test]
fn a_store_that_cant_be_opened_is_an_error() {
    let (config, _scratch, key) = store("shut");
    keep(&WaitingFiles::of(&config, &key).unwrap(), 1, b"x", GIVEN);
    let refuses = |waiting: &WaitingFiles<'_>| {
        try_keep(waiting, 2, b"y", GIVEN).is_err()
            && waiting.list(GIVEN).is_err()
            && waiting.give(&id_of(1), GIVEN).is_err()
            && waiting.let_go(&id_of(1), GIVEN).is_err()
            && waiting.sweep(GIVEN).is_err()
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
    assert_eq!(
        ids(&WaitingFiles::of(&config, &key).unwrap(), GIVEN),
        [id_of(1)]
    );
}

/// What can't be a file on its way in isn't kept, and an id that can't be one
/// names no file: neither reaches a path.
#[test]
fn what_cant_be_a_file_is_not_kept_nor_found() {
    let (config, _scratch, key) = store("odd");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    assert_eq!(ids(&waiting, GIVEN), [""; 0]);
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
        };
        assert!(waiting.keep(&new, GIVEN).is_err(), "{id} {stem}");
    }
    assert_eq!(left(&config), [""; 0]);
    for id in ["", "file-", "../../library", "library-index"] {
        assert!(matches!(waiting.give(id, GIVEN), Ok(Given::Gone)), "{id}");
        assert_eq!(waiting.let_go(id, GIVEN), Ok(LetGo::Gone), "{id}");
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
    };
    let file = waiting.keep(&new, GIVEN).unwrap().unwrap();
    assert_eq!(waiting.list(GIVEN).unwrap(), [file]);
}

/// A head a later version added to reads as before: going back a version
/// loses no file.
#[test]
fn a_head_with_more_in_it_is_read() {
    let (config, _scratch, key) = store("later");
    let waiting = WaitingFiles::of(&config, &key).unwrap();
    let file = keep(&waiting, 1, b"x", GIVEN);
    let mut head = serde_json::to_value(&file).unwrap();
    head.as_object_mut()
        .unwrap()
        .insert(String::from("device"), "phone".into());
    pretend(&waiting, 1, &head);
    assert_eq!(waiting.list(GIVEN).unwrap(), [file]);
    assert_eq!(waiting.sweep(GIVEN), Ok(Vec::new()));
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
    assert_eq!(waiting.let_go(&id_of(1), GIVEN), Ok(LetGo::Removed));
    waiting.sweep(GIVEN + WAITING_SECS).unwrap();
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
    assert!(
        WaitingFiles::of(&config, &old)
            .unwrap()
            .list(GIVEN)
            .is_err()
    );
    let waiting = WaitingFiles::of(&config, &new).unwrap();
    assert!(
        yes(&waiting, 1, GIVEN).unwrap().bytes() == bytes,
        "other bytes"
    );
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
        };
        let shown = format!("{new:?}");
        assert!(!shown.contains("bank") && !shown.contains("hunter2"));
        waiting.keep(&new, GIVEN).unwrap().unwrap();
        let giving = yes(&waiting, 1, GIVEN).unwrap();
        let shown = format!("{giving:?}");
        assert!(!shown.contains("bank") && !shown.contains("hunter2"));
        giving.waits_on().unwrap();
        waiting.let_go(&id_of(1), GIVEN).unwrap();
    });
    assert!(!logged.contains("bank") && !logged.contains("hunter2"));
    let info = logged.lines().filter(|line| line.contains(" INFO"));
    assert_eq!(info.filter(|line| line.contains(&id_of(1))).count(), 2);
}
