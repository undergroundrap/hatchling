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

impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("hatchling-speech-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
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
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.into_iter().map(String::from).collect()
}

/// Fetches by writing each file's own word.
fn its_word(file: &SpeechFile, mut part: &File) -> Result<(), String> {
    let word = if *file == HELLO { "hello" } else { "world" };
    part.write_all(word.as_bytes()).map_err(|e| e.to_string())
}

/// Each pinned file names one revision of one repository, has a hash and a
/// size that can be checked, a plain name of its own, and whom to credit.
#[test]
fn every_pinned_file_can_be_fetched_and_checked() {
    let mut seen = BTreeSet::new();
    for file in LISTENER {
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
        assert!(file.credit.contains("CC-BY-4.0"), "{}", file.name);
    }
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

/// What can't be read is said, not taken as missing.
#[test]
fn what_cant_be_read_is_said() {
    let dir = Dir::new("unread");
    std::fs::create_dir(dir.0.join("hello.onnx")).unwrap();
    let size = std::fs::metadata(dir.0.join("hello.onnx")).unwrap().len();
    let file = SpeechFile { size, ..HELLO };
    assert!(
        stands(&dir.0, &file)
            .unwrap_err()
            .starts_with("cannot read ")
    );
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

    // What an earlier call left half copied is no hindrance.
    dir.write(".hello.onnx.new", b"he");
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
    assert_eq!(room(&[&small, &big], needed), Ok(()));
    assert_eq!(
        room(&[&small, &big], needed - 1).unwrap_err(),
        "the speech models need 1807 MB of room here, and 1806 MB is free"
    );
    assert_eq!(room(&[], 0), Ok(()), "nothing to fetch needs no room");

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

/// `script` as the fetcher: it sees its arguments as `$0` and `$1`.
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
            "printf '%s %s %s' \"$0\" \"$1\" \"$HATCHLING_SECRET\" >&0; echo 2; echo 5; echo 900",
        ),
        &HELLO,
        &part,
        &mut |held| said.push(held),
    )
    .unwrap();
    assert_eq!(dir.read("part"), b"speech-fetch hello.onnx ");
    assert_eq!(said, [2, 5, 5], "never more than the whole file");
}

/// What the fetcher says talks to the network, so it's shown as plain text and
/// cut short. One that says nothing is still a failure.
#[test]
fn a_fetcher_that_fails_says_why_in_plain_words() {
    let dir = Dir::new("failing");
    let part = File::create(dir.0.join("part")).unwrap();
    let mut why = |script: &str| fetched_by(fetcher(script), &HELLO, &part, &mut |_| {});
    assert_eq!(
        why("echo 3; printf 'failed: no \\033[31mroute\\n'; exit 1"),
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
    assert_eq!((bytes[0], bytes[1], bytes[31]), (0x2c, 0xf2, 0x24));
    assert_eq!(digest(""), None);
    assert_eq!(digest(&"a".repeat(63)), None);
    assert_eq!(digest(&"a".repeat(66)), None);
    assert_eq!(digest(&"+f".repeat(32)), None);
    assert_eq!(digest(&"é".repeat(32)), None);
}
