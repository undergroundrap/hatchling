use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;

/// "hello", as a file of a speech model.
const HELLO: SpeechFile = SpeechFile {
    name: "hello.onnx",
    url: "https://files.example/resolve/1/hello.onnx",
    size: 5,
    sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    credit: "nobody",
};

/// "world", as another.
const WORLD: SpeechFile = SpeechFile {
    name: "world.onnx",
    sha256: "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7",
    ..HELLO
};

/// A directory of a test's own, gone when dropped.
struct Dir(PathBuf);

/// The lock a test's own `dir` is held by: beside it, as the real one isn't in
/// the real one.
fn lock_of(dir: &Path) -> PathBuf {
    dir.with_extension("lock")
}

/// Does `act` with `dir` as the files' home, looked at from `top` down.
fn within<T>(top: &Path, dir: &Path, act: impl FnOnce(&Home<'_>) -> T) -> T {
    act(&Home {
        dir,
        top,
        owner: hatchling_sys::euid(),
        lock: &lock_of(top),
    })
}

/// [`within`], looked at from `dir` itself.
fn at<T>(dir: &Path, act: impl FnOnce(&Home<'_>) -> T) -> T {
    within(dir, dir, act)
}

/// [`super::place`], in a test's own `dir`.
fn place(
    dir: &Path,
    files: &[SpeechFile],
    fetch: &mut dyn FnMut(&SpeechFile, &File) -> Result<(), String>,
) -> Result<(), String> {
    at(dir, |home| super::place(home, files, fetch))
}

/// [`super::clear`], in a test's own `dir`.
fn clear(dir: &Path, files: &[SpeechFile]) -> Result<u64, String> {
    at(dir, |home| super::clear(home, files))
}

impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("hatchling-speech-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        allow(&path, 0o755);
        Self(path)
    }

    fn holds(&self) -> BTreeSet<String> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.0.join(name)).unwrap()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).unwrap();
        allow(&self.0.join(name), 0o644);
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(lock_of(&self.0));
    }
}

/// Gives `path` exactly this mode, whatever the umask is.
fn allow(path: &Path, mode: u32) {
    std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn names<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.into_iter().map(String::from).collect()
}

/// Fetches by writing each file's own word.
fn its_word(file: &SpeechFile, mut part: &File) -> Result<(), String> {
    let word = if *file == HELLO { "hello" } else { "world" };
    part.write_all(word.as_bytes()).map_err(|e| e.to_string())
}

/// Fetches nothing, for a call that should never get so far.
fn not_fetched(_: &SpeechFile, _: &File) -> Result<(), String> {
    Err(String::from("it was fetched"))
}

/// Each pinned file names one revision of one repository, has a hash and a
/// size that can be checked, a plain name of its own, and whom to credit.
#[test]
fn every_pinned_file_can_be_fetched_and_checked() {
    let mut seen = BTreeSet::new();
    for file in MODELS {
        assert!(seen.insert(file.name), "{} twice", file.name);
        assert!(
            file.name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b"-.".contains(&b))
                && !file.name.starts_with('.'),
            "{}",
            file.name
        );
        WebUrl::parse(file.url).unwrap();
        let revision = file.url.split("/resolve/").nth(1).unwrap();
        let revision = revision.split('/').next().unwrap();
        assert!(
            revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
            "{}: {revision} can change under us",
            file.name
        );
        assert!(digest(file.sha256).is_some(), "{}", file.name);
        assert!(file.size > 0);
        // Either lets anyone use it for anything, and asks for credit.
        let open = ["CC-BY-4.0", "Apache-2.0"];
        assert!(
            open.iter().any(|licence| file.credit.contains(licence)),
            "{}",
            file.name
        );
    }
    let listens: Vec<_> = worked_with(None).collect();
    assert_eq!(
        listens,
        [
            "listener-encoder.onnx",
            "listener-decoder.onnx",
            "listener-words.txt"
        ]
    );
    let speaks: Vec<_> = worked_with(Some("hugh")).collect();
    assert_eq!(
        speaks,
        [
            "speaker.gguf",
            "speaker-config.json",
            "speaker-words.json",
            "voice-hugh.safetensors"
        ]
    );
    let voices: Vec<_> = voices().collect();
    assert_eq!(
        voices,
        [
            "everly", "harper", "hadley", "delia", "easton", "preston", "miles", "maeve", "hugh",
            "edwin"
        ]
    );
}

#[test]
fn files_are_placed_once_readable_by_all_and_written_by_none_but_root() {
    let dir = Dir::new("placed");
    let fetched = RefCell::new(Vec::new());
    let mut fetch = |file: &SpeechFile, part: &File| {
        fetched.borrow_mut().push(file.name);
        its_word(file, part)
    };
    assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Missing));
    place(&dir.0, &[HELLO, WORLD], &mut fetch).unwrap();
    assert_eq!(dir.holds(), names(["hello.onnx", "world.onnx"]));
    assert_eq!(dir.read("hello.onnx"), b"hello");
    assert_eq!(dir.read("world.onnx"), b"world");
    assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Right));
    let mode = std::fs::metadata(dir.0.join("hello.onnx"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o644);

    // Both are right, so nothing is fetched.
    place(&dir.0, &[HELLO, WORLD], &mut fetch).unwrap();
    assert_eq!(*fetched.borrow(), ["hello.onnx", "world.onnx"]);
}

/// A file that's been changed is found out, by its size or its bytes, and
/// replaced.
#[test]
fn a_file_that_isnt_the_one_pinned_is_replaced() {
    for other in ["jello", "hello!"] {
        let dir = Dir::new(&format!("changed-{}", other.len()));
        dir.write("hello.onnx", other.as_bytes());
        assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Wrong), "{other}");
        place(&dir.0, &[HELLO], &mut its_word).unwrap();
        assert_eq!(dir.read("hello.onnx"), b"hello", "{other}");
    }
}

/// A link, or a file others can write, could change after it's looked at, and
/// one others can't read is no use to the service: none is right, whatever it
/// holds.
#[test]
fn a_link_or_a_file_with_another_mode_is_replaced() {
    let dir = Dir::new("link");
    let other = Dir::new("link-to");
    other.write("mine", b"hello");
    std::os::unix::fs::symlink(other.0.join("mine"), dir.0.join("hello.onnx")).unwrap();
    assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Wrong));
    place(&dir.0, &[HELLO], &mut its_word).unwrap();
    let placed = std::fs::symlink_metadata(dir.0.join("hello.onnx")).unwrap();
    assert!(placed.is_file());
    assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Right));

    for mode in [0o664, 0o646, 0o600, 0o640, 0o604] {
        allow(&dir.0.join("hello.onnx"), mode);
        assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Wrong), "{mode:o}");
    }
}

/// A call needs every file there, each as long as it should be.
#[test]
fn the_files_are_there_when_each_is_as_long_as_it_should_be() {
    let dir = Dir::new("there");
    let there = || all_there(&dir.0, &[HELLO, WORLD]);
    dir.write("hello.onnx", b"hello");
    assert!(!there(), "one is missing");
    dir.write("world.onnx", b"worl");
    assert!(!there(), "one is cut short");
    dir.write("world.onnx", b"world");
    assert!(there());
    dir.write("other", b"world");
    std::fs::remove_file(dir.0.join("world.onnx")).unwrap();
    std::os::unix::fs::symlink(dir.0.join("other"), dir.0.join("world.onnx")).unwrap();
    assert!(!there(), "one is a link");
}

/// Only what isn't there is missing: what can't be looked at is said.
#[test]
fn what_cant_be_looked_at_isnt_missing() {
    let dir = Dir::new("unlooked");
    assert_eq!(stands(&dir.0, &HELLO), Ok(Stands::Missing));
    dir.write("file", b"x");
    let why = stands(&dir.0.join("file"), &HELLO).unwrap_err();
    assert!(why.starts_with("cannot read "), "{why}");
}

/// A directory where the file goes is said before anything is fetched.
#[test]
fn a_directory_in_the_files_place_is_said() {
    let dir = Dir::new("unread");
    std::fs::create_dir(dir.0.join("hello.onnx")).unwrap();
    let why = place(&dir.0, &[HELLO], &mut not_fetched).unwrap_err();
    assert!(
        why.ends_with("hello.onnx is a directory: remove it"),
        "{why}"
    );
}

/// Files go only where nobody else could change them, and everyone can read
/// them.
#[test]
fn a_directory_others_can_write_or_cant_read_is_refused() {
    let dir = Dir::new("open");
    let real = Dir::new("open-real");
    let link = dir.0.join("link");
    std::os::unix::fs::symlink(&real.0, &link).unwrap();
    for (wrong, mode, why) in [
        (&dir.0, 0o775, "writable by others"),
        (&dir.0, 0o757, "writable by others"),
        (&dir.0, 0o700, "not everyone can read"),
        (&dir.0, 0o750, "not everyone can read"),
        (&dir.0, 0o745, "not everyone can read"),
        (&link, 0o755, "isn't a directory itself"),
    ] {
        allow(&dir.0, mode);
        let said = place(wrong, &[HELLO], &mut not_fetched).unwrap_err();
        assert!(said.contains(why), "{mode:o}: {said}");
        assert_eq!(at(wrong, made), Err(said));
    }
    assert_eq!(at(&real.0, made), Ok(true));
    let anothers = at(&real.0, |home| {
        made(&Home {
            owner: home.owner + 1,
            ..*home
        })
    });
    assert!(anothers.unwrap_err().contains("isn't owned by"));
}

/// Nor may anyone change a directory it's in: they could put another in its
/// place. Nothing is made there either.
#[test]
fn a_directory_in_one_others_can_write_is_refused() {
    let dir = Dir::new("above");
    let inner = dir.0.join("share").join("speech");
    let put = |fetch: &mut dyn FnMut(&SpeechFile, &File) -> Result<(), String>| {
        within(&dir.0, &inner, |home| super::place(home, &[HELLO], fetch))
    };
    put(&mut its_word).unwrap();
    for (mode, why) in [
        (0o777, "writable by others"),
        (0o775, "writable by others"),
        (0o700, "not everyone can read"),
    ] {
        allow(&dir.0.join("share"), mode);
        let said = put(&mut not_fetched).unwrap_err();
        assert!(said.contains(why), "{mode:o}: {said}");
        assert!(within(&dir.0, &inner, made).is_err(), "{mode:o}");
    }
    std::fs::remove_dir_all(dir.0.join("share")).unwrap();
    allow(&dir.0, 0o777);
    assert_eq!(within(&dir.0, &inner, made), Ok(false), "none yet");
    let said = put(&mut not_fetched).unwrap_err();
    assert!(said.contains("writable by others"), "{said}");
    assert_eq!(dir.holds(), names([]));
}

/// Another user can open the files' directory, and lock it: that holds nobody
/// up. What's held is a file only its owner can open.
#[test]
fn a_lock_on_the_directory_holds_nobody_up() {
    let dir = Dir::new("anyones");
    let held = hatchling_sys::claim_dir(&dir.0).unwrap();
    place(&dir.0, &[HELLO], &mut its_word).unwrap();
    assert_eq!(clear(&dir.0, &[HELLO]), Ok(5));
    drop(held);
    let lock = std::fs::metadata(lock_of(&dir.0)).unwrap();
    assert_eq!(lock.mode() & 0o777, 0o600);
}

/// A half-fetched file that leads to another isn't gone on with: what's
/// fetched would be written there.
#[test]
fn a_part_that_leads_elsewhere_is_removed() {
    let other = Dir::new("elsewhere");
    for hard in [false, true] {
        let dir = Dir::new("planted");
        other.write("theirs", b"he");
        let (from, to) = (other.0.join("theirs"), dir.0.join(".hello.onnx.part"));
        if hard {
            std::fs::hard_link(from, to).unwrap();
        } else {
            std::os::unix::fs::symlink(from, to).unwrap();
        }
        place(&dir.0, &[HELLO], &mut its_word).unwrap();
        assert_eq!(dir.read("hello.onnx"), b"hello");
        assert_eq!(other.read("theirs"), b"he", "hard: {hard}");
    }
    // A link is as long as the path in it: this one no longer than the file,
    // as any is beside a model's 650 MB.
    let dir = Dir::new("short-link");
    dir.write("to", b"he");
    std::os::unix::fs::symlink("to", dir.0.join(".hello.onnx.part")).unwrap();
    place(&dir.0, &[HELLO], &mut its_word).unwrap();
    assert_eq!(dir.read("hello.onnx"), b"hello");
    assert_eq!(dir.read("to"), b"he");
}

/// Two calls at once would mix their files: the second is told, and the first
/// goes on.
#[test]
fn two_calls_at_once_are_refused() {
    let dir = Dir::new("twice");
    place(&dir.0, &[HELLO], &mut |file, part| {
        let why = place(&dir.0, &[HELLO], &mut not_fetched).unwrap_err();
        assert!(why.contains("another command is changing"), "{why}");
        its_word(file, part)
    })
    .unwrap();
    assert_eq!(dir.read("hello.onnx"), b"hello");
}

/// What a call that was ended left behind goes: half a copy, more than the
/// whole file, and a part of one that's since been placed.
#[test]
fn what_is_of_no_use_is_removed() {
    let dir = Dir::new("leftover");
    dir.write("world.onnx", b"world");
    dir.write(".world.onnx.part", b"world");
    dir.write(".world.onnx.new", b"wor");
    dir.write(".hello.onnx.new", b"he");
    dir.write(".hello.onnx.part", b"hello and more");
    place(&dir.0, &[WORLD, HELLO], &mut |file, mut part| {
        assert_eq!(*file, HELLO);
        assert_eq!(part.metadata().unwrap().len(), 0);
        assert_eq!(dir.holds(), names(["world.onnx", ".hello.onnx.part"]));
        part.write_all(b"hello").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(dir.holds(), names(["world.onnx", "hello.onnx"]));
}

/// What's left of earlier calls is counted, and one that can't be removed is
/// said before anything is fetched.
#[test]
fn what_waits_is_counted_and_what_cant_be_removed_is_said() {
    let dir = Dir::new("waits");
    dir.write(".world.onnx.part", b"wor");
    dir.write(".hello.onnx.part", b"he");
    dir.write("hello.onnx", b"hello");
    assert_eq!(half_fetched(&dir.0, &[HELLO, WORLD]), 5);
    assert_eq!(half_fetched(&dir.0, &[HELLO]), 2);
    // A copy cut off counts too: it's as big as the file.
    dir.write(".hello.onnx.new", b"hell");
    assert_eq!(half_fetched(&dir.0, &[HELLO]), 6);
    std::fs::create_dir(dir.0.join(".world.onnx.new")).unwrap();
    let why = place(&dir.0, &[WORLD], &mut not_fetched).unwrap_err();
    assert!(why.starts_with("cannot remove "), "{why}");
}

/// Wrong bytes never get the file's name, and the next call starts over. What
/// had the name before keeps it.
#[test]
fn wrong_bytes_are_thrown_away() {
    let dir = Dir::new("wrong");
    dir.write("hello.onnx", b"before");
    let why = place(&dir.0, &[HELLO], &mut |_, mut part| {
        part.write_all(b"jello").map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(why.contains("isn't the file expected"), "{why}");
    assert_eq!(dir.read("hello.onnx"), b"before");
    assert_eq!(dir.read(".hello.onnx.part"), b"", "it starts over");
    assert_eq!(dir.holds(), names(["hello.onnx", ".hello.onnx.part"]));
}

/// A copy that can't be finished, as on a full disk, doesn't stay to fill it,
/// and the download does.
#[test]
fn a_copy_that_fails_is_taken_away() {
    let dir = Dir::new("copy");
    dir.write(".hello.onnx.part", b"hello");
    // One that can only be written can't be read back.
    let part = OpenOptions::new()
        .write(true)
        .open(dir.0.join(".hello.onnx.part"))
        .unwrap();
    let why = take(&dir.0, &HELLO, part).unwrap_err();
    assert!(why.starts_with("cannot put hello.onnx in place"), "{why}");
    assert_eq!(dir.holds(), names([".hello.onnx.part"]));
    assert_eq!(dir.read(".hello.onnx.part"), b"hello");
}

/// A download that broke off is there for the next call, and its reason says
/// which file it was.
#[test]
fn a_part_is_kept_for_the_next_call() {
    let dir = Dir::new("part");
    let why = place(&dir.0, &[HELLO], &mut |_, mut part| {
        part.write_all(b"hel").map_err(|e| e.to_string())?;
        Err(String::from("the line went"))
    })
    .unwrap_err();
    assert_eq!(why, "hello.onnx: the line went");
    assert_eq!(dir.holds(), names([".hello.onnx.part"]));

    place(&dir.0, &[HELLO], &mut |_, mut part| {
        let mut had = String::new();
        part.read_to_string(&mut had).map_err(|e| e.to_string())?;
        assert_eq!(had, "hel");
        part.write_all(b"lo").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(dir.read("hello.onnx"), b"hello");
    assert_eq!(dir.holds(), names(["hello.onnx"]));
}

/// Whoever still holds the file it wrote can't reach the one in place.
#[test]
fn what_was_fetched_into_isnt_what_is_placed() {
    let dir = Dir::new("held");
    let held = RefCell::new(None);
    place(&dir.0, &[HELLO], &mut |file, part| {
        *held.borrow_mut() = Some(part.try_clone().map_err(|e| e.to_string())?);
        its_word(file, part)
    })
    .unwrap();
    let mut held = held.take().unwrap();
    held.rewind().unwrap();
    held.write_all(b"jello").unwrap();
    assert_eq!(dir.read("hello.onnx"), b"hello");
}

#[test]
fn a_disk_without_room_is_said_before_anything_is_fetched() {
    let big = SpeechFile {
        size: 600_000_000,
        ..HELLO
    };
    let small = SpeechFile {
        size: 70_000_000,
        ..WORLD
    };
    let needed = 600_000_000 + 600_000_000 + 70_000_000 + SPARE_BYTES;
    assert_eq!(room(&[&small, &big], 0, needed), Ok(()));
    // What has come already needs no more room.
    assert_eq!(room(&[&small, &big], 500, needed - 500), Ok(()));
    assert!(room(&[&small, &big], 500, needed - 501).is_err());
    assert_eq!(
        room(&[&small, &big], 0, needed - 1).unwrap_err(),
        "the speech models need 1770 MB of room here, and 1769 MB is free"
    );
    assert_eq!(room(&[], 0, 0), Ok(()), "nothing to fetch needs no room");

    let dir = Dir::new("full");
    let endless = SpeechFile {
        size: u64::MAX / 4,
        ..HELLO
    };
    let mut asked = false;
    let why = place(&dir.0, &[endless], &mut |_, _| {
        asked = true;
        Ok(())
    })
    .unwrap_err();
    assert!(why.contains(" MB of room here"), "{why}");
    assert!(!asked && dir.holds().is_empty());
}

/// `script` as the fetcher: it sees its arguments as `$0`, `$1` and `$2`.
fn fetcher(script: &str) -> Command {
    let mut sh = Command::new("/bin/sh");
    sh.args(["-c", script]);
    sh.env("HATCHLING_SECRET", "kept back");
    sh
}

/// The fetcher is told the file, handed where to write it, and given nothing of
/// this process's settings. How far it has come is passed on.
#[test]
fn the_fetcher_gets_a_name_and_a_file_and_nothing_else() {
    let dir = Dir::new("fetcher");
    let part = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(dir.0.join("part"))
        .unwrap();
    let mut said = Vec::new();
    fetched_by(
        fetcher(
            "printf '%s %s %s %s' \"$0\" \"$1\" \"$2\" \"$HATCHLING_SECRET\" >&0
             echo 2; echo 3; sleep 0.6; echo 4; echo 900; echo 4; echo 900; echo 901",
        ),
        &HELLO,
        &part,
        &mut |held| said.push(held),
    )
    .unwrap();
    let told = format!("speech-fetch hello.onnx {} ", std::process::id());
    assert_eq!(dir.read("part"), told.as_bytes());
    assert_eq!(
        said,
        [2, 4, 5],
        "now and then, the whole once, and never more"
    );
}

/// A file this process was started with, as from a shell that had one open,
/// isn't the fetcher's to read.
#[test]
fn the_fetcher_inherits_no_open_file() {
    use std::os::fd::AsRawFd as _;
    let dir = Dir::new("inherits");
    dir.write("secret", b"kept back");
    let secret = File::open(dir.0.join("secret")).unwrap();
    hatchling_sys::keep_across_exec(secret.as_fd()).unwrap();
    let part = File::create(dir.0.join("part")).unwrap();
    let look = format!(
        "if [ -e /proc/self/fd/{} ]; then exit 1; fi",
        secret.as_raw_fd()
    );
    assert_eq!(
        fetched_by(fetcher(&look), &HELLO, &part, &mut |_| {}),
        Ok(())
    );
}

/// What a fetcher leaves behind may hold its pipe: once it has ended, that's
/// not waited for.
#[test]
fn a_pipe_held_open_is_not_waited_for() {
    let dir = Dir::new("holds");
    let part = File::create(dir.0.join("part")).unwrap();
    let started = Instant::now();
    let ended = fetched_by(
        fetcher("sleep 20 & echo 'failed: it went'; exit 1"),
        &HELLO,
        &part,
        &mut |_| {},
    );
    assert_eq!(ended, Err(String::from("it went")));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Nor is one that's written to for good: once the fetcher has ended, no more
/// is read than a pipe holds. While it runs, everything is.
#[test]
fn a_pipe_thats_written_to_for_good_is_let_go_of() {
    let left = |ended: bool| {
        let mut heard = Heard {
            size: 5,
            said: &mut |_| {},
            last: None,
            why: None,
        };
        let mut out = std::io::repeat(b'x').take(1_000_000);
        heard.listen(&mut out, |_| (true, ended));
        out.limit()
    };
    assert_eq!(left(true), 1_000_000 - 65_536);
    assert_eq!(left(false), 0);
}

/// A directory is made for everyone to read, with any it's in, and one that's
/// there isn't changed.
#[test]
fn a_directory_is_made_readable_and_one_thats_there_is_left() {
    let dir = Dir::new("made");
    let inner = dir.0.join("a").join("b");
    let make = |path: &Path| within(&dir.0, path, make_dir);
    make(&inner).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&inner), 0o755);
    assert_eq!(mode(&dir.0.join("a")), 0o755);
    allow(&inner, 0o750);
    make(&inner).unwrap();
    assert_eq!(mode(&inner), 0o750);
    std::fs::write(dir.0.join("file"), "x").unwrap();
    let why = make(&dir.0.join("file").join("under")).unwrap_err();
    assert!(why.starts_with("cannot look at "), "{why}");
    let why = make(&dir.0.join("a".repeat(300))).unwrap_err();
    assert!(why.starts_with("cannot "), "{why}");
}

/// Everything of the files goes, half a download too, and nothing else.
#[test]
fn what_was_placed_is_taken_away() {
    let dir = Dir::new("cleared");
    let none = dir.0.join("none");
    let cleared = within(&dir.0, &none, |home| super::clear(home, &[HELLO]));
    assert_eq!(cleared, Ok(0));
    place(&dir.0, &[HELLO], &mut its_word).unwrap();
    dir.write(".world.onnx.part", b"wor");
    dir.write(".world.onnx.new", b"w");
    dir.write("notes.txt", b"mine");
    assert_eq!(clear(&dir.0, &[HELLO, WORLD]), Ok(9));
    assert_eq!(dir.holds(), names(["notes.txt"]));
    std::fs::remove_file(dir.0.join("notes.txt")).unwrap();
    assert_eq!(clear(&dir.0, &[HELLO, WORLD]), Ok(0));
    assert!(!dir.0.exists());
}

/// One that can't be removed is said, and doesn't keep the others.
#[test]
fn what_cant_be_taken_away_is_said_and_the_rest_goes() {
    let dir = Dir::new("stuck");
    std::fs::create_dir(dir.0.join("hello.onnx")).unwrap();
    dir.write("world.onnx", b"world");
    dir.write(".hello.onnx.part", b"he");
    assert_eq!(half_fetched(&dir.0, &[HELLO, WORLD]), 2);
    let why = clear(&dir.0, &[HELLO, WORLD]).unwrap_err();
    assert!(why.starts_with("cannot remove "), "{why}");
    assert!(why.contains("hello.onnx: "), "{why}");
    assert_eq!(dir.holds(), names(["hello.onnx"]));
}

/// Files aren't taken from under a command that's placing them.
#[test]
fn nothing_is_taken_away_while_its_being_placed() {
    let dir = Dir::new("clear-held");
    dir.write("hello.onnx", b"hello");
    let held = hatchling_sys::try_lock(&lock_of(&dir.0)).unwrap().unwrap();
    assert!(clear(&dir.0, &[HELLO]).unwrap_err().contains("already"));
    assert_eq!(dir.holds(), names(["hello.onnx"]));
    drop(held);
}

/// Runs `act` in a process of its own, and gives the code it ends with.
fn apart(act: impl FnOnce() -> i32) -> i32 {
    match hatchling_sys::fork().unwrap() {
        hatchling_sys::ForkResult::Child => hatchling_sys::exit_child(act()),
        hatchling_sys::ForkResult::Parent { child } => {
            let status = child.wait_deadline(Duration::from_secs(10)).unwrap();
            hatchling_sys::child_exit_code(status)
        }
    }
}

/// Nor is one that's still written to: only what was in the pipe is read.
#[test]
fn what_is_left_behind_cant_talk_on() {
    let dir = Dir::new("talks");
    let part = File::create(dir.0.join("part")).unwrap();
    let started = Instant::now();
    let talker = "(while echo on; do :; done) & echo 'failed: it went'; exit 1";
    let ended = fetched_by(fetcher(talker), &HELLO, &part, &mut |_| {});
    assert_eq!(ended, Err(String::from("it went")));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// What's held to reading writes to the file it was handed and to no other, and
/// runs nothing.
#[test]
fn what_only_reads_has_the_file_it_was_handed_and_no_other() {
    if hatchling_sys::landlock::landlock_abi().is_none() {
        return; // This kernel leaves it to the user's own rights.
    }
    let dir = Dir::new("only-reads");
    dir.write("there", b"x");
    let mut handed = File::create(dir.0.join("handed")).unwrap();
    let code = apart(|| {
        if only_reads().is_err() {
            return 1;
        }
        if handed.write_all(b"hello").is_err() || handed.set_len(4).is_err() {
            return 2;
        }
        if std::fs::read(dir.0.join("there")).is_err() {
            return 3;
        }
        if std::fs::write(dir.0.join("new"), b"x").is_ok()
            || OpenOptions::new()
                .write(true)
                .open(dir.0.join("there"))
                .is_ok()
        {
            return 4;
        }
        if Command::new("/bin/true").status().is_ok() {
            return 5;
        }
        0
    });
    assert_eq!(
        code, 0,
        "1: not held; 2: can't write what it was handed; 3: can't read; 4: wrote to another \
         file; 5: ran a program"
    );
    assert_eq!(dir.read("handed"), b"hell");
}

/// Only root can shut a fetcher in. For anyone else nothing is run: never
/// half shut in.
#[test]
fn what_cant_be_shut_in_isnt_run() {
    if hatchling_sys::euid() == 0 {
        return; // The root test in tests/speech_fetch.rs is for that.
    }
    let dir = Dir::new("not-shut-in");
    let mark = File::create(dir.0.join("mark")).unwrap();
    let parent = i32::try_from(std::process::id()).unwrap();
    let code = apart(|| {
        let act = || {
            let _ = (&mark).write_all(b"x");
            0
        };
        match shut_in((1, 1), parent, 5, Duration::from_secs(5), act) {
            Err(why) if !why.contains("in time") => 7,
            Ok(_) | Err(_) => 1,
        }
    });
    assert_eq!(code, 7);
    assert!(dir.read("mark").is_empty());
}

/// The fetcher takes a pinned file's name and a process, and nothing else.
#[test]
fn the_fetcher_takes_a_name_and_who_asked() {
    let asked = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| String::from(*arg)).collect();
        fetch_for(&args)
    };
    let refused = |args: &[&str]| asked(args).unwrap_err();
    assert!(refused(&[]).contains("a file's name and who asked"));
    assert!(refused(&["listener-words.txt"]).contains("a file's name"));
    assert!(refused(&["words.txt", "1"]).contains("names no file"));
    assert!(refused(&["listener-words.txt", "me"]).contains("isn't a process"));
    let ended = fetch_main(&[]);
    assert_eq!(format!("{ended:?}"), format!("{:?}", ExitCode::from(1)));
}

/// What the fetcher says talks to the network, so it's shown as plain text and
/// cut short. One that says nothing is still a failure.
#[test]
fn a_fetcher_that_fails_says_why_in_plain_words() {
    let dir = Dir::new("failing");
    let part = File::create(dir.0.join("part")).unwrap();
    let why = |script: &str| fetched_by(fetcher(script), &HELLO, &part, &mut |_| {});
    assert_eq!(
        why("echo 3; printf 'failed: no \\033[31m\\342\\200\\256route\\n'; exit 1"),
        Err(String::from("no [31mroute"))
    );
    let long = why("printf 'failed: '; head -c 5000 /dev/zero | tr '\\0' a; exit 1").unwrap_err();
    assert_eq!(long, "a".repeat(512 - 8));
    let silent = why("exit 3").unwrap_err();
    assert!(
        silent.starts_with("the download ended without saying why") && silent.contains('3'),
        "{silent}"
    );
    assert_eq!(why("echo 'failed: it did not'; exit 0"), Ok(()));
    let missing = fetched_by(Command::new("/no/such/program"), &HELLO, &part, &mut |_| {});
    assert!(missing.unwrap_err().contains("couldn't be started"));
}

/// The fetcher asks for exactly the file pinned, and says how far it has come
/// now and then, always at the end.
#[test]
fn a_fetch_asks_for_what_is_pinned_and_says_how_far_it_has_come() {
    let dir = Dir::new("asks");
    let mut part = File::create(dir.0.join("part")).unwrap();
    let mut out = Vec::new();
    let asked = fetch(&HELLO, &mut part, &mut out, |_, wanted, part, said| {
        assert_eq!(wanted.url.to_string(), HELLO.url);
        assert_eq!(
            (wanted.size, Some(wanted.sha256)),
            (5, digest(HELLO.sha256))
        );
        part.write_all(b"hello")?;
        for held in 1..=5 {
            said(held);
        }
        Ok(())
    });
    assert_eq!(asked, Ok(()));
    assert_eq!(out, b"1\n5\n", "the first word, then the whole");
    assert_eq!(dir.read("part"), b"hello");

    let mut out = Vec::new();
    let _ = fetch(&HELLO, &mut part, &mut out, |_, _, _, said| {
        said(1);
        std::thread::sleep(WORD_EVERY);
        said(2);
        said(3);
        Ok(())
    });
    assert_eq!(out, b"1\n2\n");

    let failed = fetch(&HELLO, &mut part, &mut Vec::new(), |_, _, _, _| {
        Err(DownloadError::WrongHash)
    });
    assert_eq!(failed, Err(DownloadError::WrongHash.to_string()));
}

#[test]
fn a_digest_is_sixty_four_hex_digits() {
    let bytes = digest(HELLO.sha256).unwrap();
    assert!(bytes.starts_with(&[0x2c, 0xf2]) && bytes.ends_with(&[0x98, 0x24]));
    assert_eq!(digest(""), None);
    assert_eq!(digest(&"a".repeat(63)), None);
    assert_eq!(digest(&"a".repeat(66)), None);
    assert_eq!(digest(&"+f".repeat(32)), None);
    assert_eq!(digest(&"é".repeat(32)), None);
}
