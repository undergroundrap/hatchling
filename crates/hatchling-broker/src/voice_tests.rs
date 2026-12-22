use std::path::PathBuf;

use super::*;

/// "hello", as a file of a speech model.
const HELLO: SpeechFile = SpeechFile {
    name: "hello.onnx",
    url: "https://files.example/resolve/1/hello.onnx",
    size: 5,
    sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    credit: "somebody, CC-BY-4.0",
};

/// "world", as another by the same people.
const WORLD: SpeechFile = SpeechFile {
    name: "world.onnx",
    sha256: "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7",
    ..HELLO
};

const BOTH: [SpeechFile; 2] = [HELLO, WORLD];

/// A path of a test's own with nothing there, in a directory that's gone when
/// this is dropped, and a lock beside it.
struct Place(PathBuf, PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("hatchling-voice-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        Self(path.join("speech"), path.join("lock"))
    }

    fn files(&self) -> Files<'_> {
        Files {
            home: Home {
                dir: &self.0,
                top: self.1.parent().unwrap(),
                owner: hatchling_sys::euid(),
                lock: &self.1,
            },
            all: &BOTH,
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.1.parent().unwrap());
    }
}

/// What the help and the install guide say it takes is what's pinned.
#[test]
fn the_size_thats_told_is_the_files() {
    let size = megabytes(MODELS.iter().map(|file| file.size).sum());
    let told = format!("speech models, {size} MB");
    assert!(crate::cli::help("broker").contains(&told), "{told}");
    let guide = include_str!("../../../docs/install.md");
    assert!(guide.contains(&told), "{told}");
}

/// Fetches by writing each file's own word, in two steps.
fn its_word(file: &SpeechFile, mut part: &File, said: &mut dyn FnMut(u64)) -> Result<(), String> {
    let word = if *file == HELLO { "hello" } else { "world" };
    said(2);
    said(5);
    part.write_all(word.as_bytes())
        .map_err(|error| error.to_string())
}

#[test]
fn voice_goes_on_and_off_and_says_how_it_stands() {
    let place = Place::new("on-off");
    let files = place.files();
    let (code, said) = files.status().unwrap();
    assert_eq!(code, 1, "{said}");
    assert!(
        said.ends_with("1 MB: sudo hatchling-broker voice on"),
        "{said}"
    );

    let mut out = Vec::new();
    let (code, said) = files.on(&mut its_word, false, &mut out).unwrap();
    assert_eq!(code, 0);
    assert!(said.ends_with("sudo hatchling-broker voice off"), "{said}");
    let out = String::from_utf8(out).unwrap();
    assert_eq!(
        out,
        "The speech models are 1 MB in all. What's here already isn't fetched again.\n  \
         somebody, CC-BY-4.0\nFetching hello.onnx, 1 MB\nFetching world.onnx, 1 MB\n"
    );

    let (code, said) = files.status().unwrap();
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("The speech models are in place."), "{said}");
    assert_eq!(said.matches("CC-BY-4.0").count(), 1, "{said}");

    let (code, said) = files.off().unwrap();
    assert_eq!(code, 0);
    assert!(
        said.starts_with("The speech models' files are gone, 1 MB"),
        "{said}"
    );
    assert!(!place.0.exists());
    assert_eq!(files.status().unwrap().0, 1);
    let (code, said) = files.off().unwrap();
    assert_eq!(
        (code, said.as_str()),
        (0, "There were no speech models here.")
    );
}

/// Each word does its own, and any other only looks.
#[test]
fn each_word_does_what_it_says() {
    let place = Place::new("words");
    let files = place.files();
    for (word, code, there) in [
        ("status", 1, false),
        ("on", 0, true),
        ("status", 0, true),
        ("another", 0, true),
        ("off", 0, false),
        ("another", 1, false),
    ] {
        let done = files.run(word, &mut its_word, false, &mut Vec::new());
        assert_eq!(done.unwrap().0, code, "{word}");
        assert_eq!(place.0.join("hello.onnx").exists(), there, "{word}");
    }
}

/// How far a file has come is for someone watching: in a log it's noise.
#[test]
fn how_far_it_has_come_is_shown_on_a_terminal() {
    let place = Place::new("live");
    let mut out = Vec::new();
    place.files().on(&mut its_word, true, &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("Fetching hello.onnx, 1 MB\n\r 40%\r100%\nFetching world"),
        "{out:?}"
    );
}

#[test]
fn a_file_thats_wrong_or_missing_is_named_with_how_to_mend_it() {
    let place = Place::new("half");
    let files = place.files();
    files.on(&mut its_word, false, &mut Vec::new()).unwrap();
    std::fs::write(place.0.join("hello.onnx"), "hallo").unwrap();
    std::fs::remove_file(place.0.join("world.onnx")).unwrap();
    let (code, said) = files.status().unwrap();
    assert_eq!(code, 2);
    assert!(said.contains("hello.onnx: not the one pinned\n"), "{said}");
    assert!(said.contains("world.onnx: not here\n"), "{said}");
    assert!(
        said.contains("put that right: sudo hatchling-broker voice on"),
        "{said}"
    );

    std::fs::write(place.0.join("hello.onnx"), "hello").unwrap();
    let (code, said) = files.status().unwrap();
    assert_eq!(code, 2, "one of two isn't all: {said}");
    assert!(said.contains("hello.onnx: in place"), "{said}");
}

/// A download that fails says which file and why, on a line of its own.
#[test]
fn a_failed_download_says_why() {
    let place = Place::new("failed");
    let mut out = Vec::new();
    let mut fails = |_: &SpeechFile, _: &File, said: &mut dyn FnMut(u64)| {
        said(1);
        Err(String::from("the host refused"))
    };
    let why = place.files().on(&mut fails, true, &mut out).unwrap_err();
    assert_eq!(why, "hello.onnx: the host refused");
    assert!(out.ends_with(b" 20%\n"));
    let (code, said) = place.files().status().unwrap();
    assert_eq!(code, 1);
    assert!(!said.contains("have come so far"), "{said}");

    let mut stops = |_: &SpeechFile, mut part: &File, _: &mut dyn FnMut(u64)| {
        part.write_all(b"hel").unwrap();
        Err(String::from("the line went"))
    };
    place.files().on(&mut stops, false, &mut out).unwrap_err();
    let (code, said) = place.files().status().unwrap();
    assert_eq!(code, 1);
    assert!(
        said.contains("voice on\n1 MB of a download have come so far"),
        "{said}"
    );
}

/// What can't be told isn't "there are none": a script would take it for off.
#[test]
fn a_state_that_cant_be_told_isnt_off() {
    let place = Place::new("untold");
    let files = place.files();
    files.on(&mut its_word, false, &mut Vec::new()).unwrap();
    std::fs::remove_file(place.0.join("hello.onnx")).unwrap();
    std::fs::create_dir(place.0.join("hello.onnx")).unwrap();
    let why = place.files().status().unwrap_err();
    assert!(why.ends_with("is a directory: remove it"), "{why}");
    assert_eq!(failed("status"), 2);
    assert_eq!(failed("on"), 1);
    assert_eq!(failed("off"), 1);
}

/// Right files in a directory someone else could change aren't right for long.
#[test]
fn the_directory_counts_too() {
    let place = Place::new("whose");
    let files = place.files();
    files.on(&mut its_word, false, &mut Vec::new()).unwrap();
    // What's left of a download of a file that's placed since isn't one to go
    // on with.
    std::fs::write(place.0.join(".hello.onnx.part"), "hel").unwrap();
    let (code, said) = files.status().unwrap();
    assert_eq!(code, 0);
    assert!(!said.contains("come so far"), "{said}");
    assert!(said.contains("1 MB are left over from fetching"), "{said}");
    files.on(&mut its_word, false, &mut Vec::new()).unwrap();
    let (_, said) = files.status().unwrap();
    assert!(!said.contains("left over"), "{said}");

    let anothers = Files {
        home: Home {
            owner: files.home.owner + 1,
            ..files.home
        },
        ..files
    };
    let why = anothers.status().unwrap_err();
    assert!(why.contains("isn't owned by"), "{why}");

    // A link to nothing is something: not "there are none".
    std::fs::remove_dir_all(&place.0).unwrap();
    std::os::unix::fs::symlink("nowhere", &place.0).unwrap();
    let why = files.status().unwrap_err();
    assert!(why.contains("isn't a directory itself"), "{why}");
}

/// Hundreds of megabytes nothing could use aren't fetched: it says what's
/// missing. The program is looked for where the broker's settings are.
#[test]
fn models_nothing_could_use_arent_fetched() {
    let place = Place::new("program");
    let dir = place.1.parent().unwrap();
    let (program, plain) = (dir.join("hatchling-speech"), dir.join("plain"));
    for (path, mode) in [(&program, 0o755), (&plain, 0o644)] {
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    }
    let owner = hatchling_sys::euid();
    let none = dir.join("none");
    let named = |path: &Path| {
        let path = path.display().to_string();
        move |key: &str| (key == "HATCHLING_SPEECH").then(|| path.clone())
    };
    let grouped = || Some(String::from("/sys/fs/cgroup/x"));
    assert_eq!(
        needs_program("on", &named(&program), &none, owner, &grouped),
        Ok(())
    );
    for (path, why) in [(&plain, "isn't a program"), (&none, "isn't a program")] {
        let said = needs_program("on", &named(path), &none, owner, &grouped).unwrap_err();
        assert!(
            said.starts_with("nothing was fetched") && said.contains(why),
            "it doesn't say why: {why}"
        );
    }
    let said = needs_program(
        "on",
        &named(Path::new("hatchling-speech")),
        &none,
        owner,
        &grouped,
    )
    .unwrap_err();
    assert!(
        said.contains("isn't an absolute path"),
        "a path that isn't absolute isn't named as one"
    );

    // Nothing else needs it.
    for word in ["off", "status"] {
        assert_eq!(
            needs_program(word, &|_| None, &none, owner, &grouped),
            Ok(())
        );
    }

    // Not in the environment, it's the service's that count.
    let said = needs_program("on", &|_| None, &none, owner, &grouped).unwrap_err();
    assert!(
        said.contains("HATCHLING_SPEECH isn't set"),
        "with no settings, it doesn't say what isn't set"
    );
    let service = dir.join("hatchling.env");
    let write = |text: &str| {
        std::fs::write(&service, text).unwrap();
        std::fs::set_permissions(
            &service,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
    };
    write("HATCHLING_CELL_ID=cell-01\n");
    let said = needs_program("on", &|_| None, &service, owner, &grouped).unwrap_err();
    assert!(
        said.contains("HATCHLING_SPEECH isn't set"),
        "with settings that lack it, it doesn't say what isn't set"
    );
    write(&format!("HATCHLING_SPEECH={}\n", program.display()));
    assert_eq!(
        needs_program("on", &|_| None, &service, owner, &grouped),
        Ok(())
    );
    // Where the service's cells have no cgroup, no call could be made.
    let said = needs_program("on", &|_| None, &service, owner, &|| None).unwrap_err();
    assert!(
        said.starts_with("nothing was fetched") && said.contains("cgroup"),
        "it doesn't say that the cells have no cgroup"
    );
    write(&format!(
        "HATCHLING_SPEECH={}\nHATCHLING_CELL_CGROUP=/sys/fs/cgroup/x\n",
        program.display()
    ));
    assert_eq!(
        needs_program("on", &|_| None, &service, owner, &|| None),
        Ok(())
    );
    // Settings that aren't the owner's say nothing here either.
    needs_program("on", &|_| None, &service, owner + 1, &grouped).unwrap_err();
}

/// Without root nothing is changed, and it says how to run it. Anyone may ask
/// how things stand.
#[test]
fn only_root_may_change_anything() {
    for word in ["on", "off"] {
        let why = needs_root(word, 1000).unwrap_err();
        assert!(
            why.ends_with(&format!("sudo hatchling-broker voice {word}")),
            "{why}"
        );
        assert_eq!(needs_root(word, 0), Ok(()));
    }
    assert_eq!(needs_root("status", 1000), Ok(()));
    if hatchling_sys::euid() != 0 {
        let ended = voice_main(&[String::from("off")]);
        assert_eq!(format!("{ended:?}"), format!("{:?}", ExitCode::FAILURE));
    }
}

#[test]
fn amounts_are_whole() {
    assert_eq!(megabytes(0), 0);
    assert_eq!(megabytes(1), 1);
    assert_eq!(megabytes(1_000_000), 1);
    assert_eq!(megabytes(1_000_001), 2);
    assert_eq!(percent(0, 7), 0);
    assert_eq!(percent(6, 7), 85);
    assert_eq!(percent(7, 7), 100);
    assert_eq!(percent(0, 0), 100);
}

/// Only root can make a file in `/run`, so nobody else can hold the lock first.
#[test]
fn the_lock_is_where_only_root_can_make_one() {
    assert_eq!(Path::new(LOCK).parent(), Some(Path::new("/run")));
}
