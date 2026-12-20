//! The speech models' fetcher, as a process: it fetches only files it knows,
//! and what fetches for root is shut in.

use std::error::Error;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use hatchling_broker::speech_files::{FETCH_USER, shut_in};

/// It takes a name and who asked, and knows only the files pinned in the
/// program: no address can be given to it.
#[test]
fn the_fetcher_knows_only_its_own_files() {
    for name in [
        "https://files.example/x",
        "../listener-words.txt",
        "listener",
    ] {
        let ended = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
            .args(["speech-fetch", name, &std::process::id().to_string()])
            .env_clear()
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8(ended.stdout).unwrap();
        assert_eq!(ended.status.code(), Some(1), "{name}: {said}");
        assert_eq!(
            said, "failed: it names no file of a speech model\n",
            "{name}"
        );
    }
}

/// What this program, run again, does shut in.
const CASE: &str = "HATCHLING_TEST_SHUT_IN";

/// The most it may write to a file.
const MOST: u64 = 1000;

/// Runs this program again for the one test `name`, as `case`: what it said.
fn again(name: &str, case: &str) -> Result<String, Box<dyn Error>> {
    let ended = Command::new(std::env::current_exe()?)
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .stdin(Stdio::null())
        .output()?;
    let said = String::from_utf8(ended.stdout)?;
    if ended.status.success() {
        return Ok(said);
    }
    let why = String::from_utf8_lossy(&ended.stderr);
    Err(format!("{case}: {said}\n{why}").into())
}

fn say(words: &str) {
    let _ = writeln!(std::io::stdout(), "{words}");
}

/// Runs this program again for the one test `name`, as `case`, from a shell
/// that does `then` once it has started: what it said.
fn asked_by_a_shell(name: &str, case: &str, then: &str) -> Result<String, Box<dyn Error>> {
    let again = r#""$0" --exact "$1" --nocapture --test-threads=1 &"#;
    let ended = Command::new("sh")
        .args(["-c", &format!("{again} {then}")])
        .arg(std::env::current_exe()?)
        .arg(name)
        .env(CASE, case)
        .stdin(Stdio::null())
        .output()?;
    Ok(String::from_utf8(ended.stdout)?)
}

/// Takes away the signal that ends this process with its parent, as one that's
/// been taken over could.
fn cling() -> bool {
    rustix::process::set_parent_process_death_signal(None).is_ok()
}

/// What's shut in, in this process: it says what it sees. `outside` is the
/// process that shut it in.
fn look(outside: u32) -> std::io::Result<()> {
    say(&format!("pid {}", std::process::id()));
    for line in std::fs::read_to_string("/proc/self/status")?.lines() {
        if ["Uid:", "Gid:", "Groups:", "CapEff:", "NoNewPrivs:"]
            .iter()
            .any(|name| line.starts_with(name))
        {
            say(&line.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    // The session is the fourth word after the program's name.
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let session = stat
        .rsplit(')')
        .next()
        .and_then(|after| after.split_whitespace().nth(3));
    let own = session == Some(outside.to_string().as_str());
    say(&format!("own session {own}"));
    let terminal = std::fs::File::open("/dev/tty").is_ok();
    say(&format!("terminal {terminal}"));
    for line in std::fs::read_to_string("/proc/self/limits")?.lines() {
        say(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    let other = std::env::temp_dir().join(format!("hatchling-shut-in-other-{outside}"));
    let wrote = std::fs::write(&other, b"x").is_ok();
    let _ = std::fs::remove_file(&other);
    say(&format!("wrote another file {wrote}"));
    let ran = Command::new("true").status().is_ok();
    say(&format!("ran a program {ran}"));
    Ok(())
}

/// The case this process was run again for.
fn run_case(case: &str) -> Result<(), Box<dyn Error>> {
    // The test runner leaves its own line open.
    say("");
    let user = hatchling_sys::subid::local_account(FETCH_USER)?.ok_or("there's no such user")?;
    let parent = i32::try_from(std::os::unix::process::parent_id())?;
    let me = std::process::id();
    let long = Duration::from_secs(60);
    let file = std::env::temp_dir().join(format!("hatchling-shut-in-{me}"));
    let ended = match case {
        "looks" => shut_in(user, parent, MOST, long, || look(me).map_or(1, |()| 7)),
        // What's left running would keep the pipe this test reads to the end.
        "starts another" => shut_in(user, parent, MOST, long, || {
            match hatchling_sys::fork() {
                Ok(hatchling_sys::ForkResult::Child) => {
                    std::thread::sleep(long);
                    0
                }
                // Ending here keeps the child from being dropped, which would
                // kill it.
                Ok(hatchling_sys::ForkResult::Parent { .. }) => hatchling_sys::exit_child(3),
                Err(_) => 4,
            }
        }),
        "clings" => shut_in(user, parent, MOST, long, || {
            say(&format!("clings {}", cling()));
            std::thread::sleep(long);
            0
        }),
        "waits" => shut_in(user, parent, MOST, long, || {
            say("waits");
            std::thread::sleep(long);
            0
        }),
        "writes too much" => {
            let mut to = std::fs::File::create_new(&file)?;
            let ended = shut_in(user, parent, MOST, long, || {
                (0..=MOST).fold(0, |code, _| to.write_all(b"x").map_or(1, |()| code))
            });
            say(&format!("wrote {}", std::fs::metadata(&file)?.len()));
            std::fs::remove_file(&file)?;
            ended
        }
        "never ends" => shut_in(user, parent, MOST, Duration::from_secs(1), || {
            std::thread::sleep(long);
            0
        }),
        "not its parent" => shut_in(user, 1, MOST, long, || {
            say("it ran");
            0
        }),
        other => Err(format!("no such case: {other}")),
    };
    say(&format!("ended {ended:?}"));
    Ok(())
}

/// What root starts to fetch has a user of its own, no rights and no terminal,
/// writes to no other file and runs no program where Landlock is on, and can't
/// go on for ever, outlive whoever asked for it, or leave anything behind it.
#[test]
fn what_fetches_for_root_is_shut_in() {
    const NAME: &str = "what_fetches_for_root_is_shut_in";
    if let Ok(case) = std::env::var(CASE) {
        run_case(&case).unwrap();
        return;
    }
    if hatchling_sys::euid() != 0 {
        say("skipped: only root can shut a fetcher in");
        return;
    }
    let (uid, gid) = hatchling_sys::subid::local_account(FETCH_USER)
        .unwrap()
        .unwrap();
    let started = Instant::now();
    let case = |case: &str| again(NAME, case).unwrap();

    let said = case("looks");
    let has = |line: &str| said.lines().any(|said| said == line);
    assert!(
        has(&format!("Uid: {uid} {uid} {uid} {uid}")),
        "its user: {said}"
    );
    assert!(
        has(&format!("Gid: {gid} {gid} {gid} {gid}")),
        "its group: {said}"
    );
    for line in [
        "pid 1",
        "Groups:",
        "CapEff: 0000000000000000",
        "NoNewPrivs: 1",
        "own session true",
        "terminal false",
        &format!("Max file size {MOST} {MOST} bytes"),
        "Max address space 1000000000 1000000000 bytes",
        "Max processes 1 1 processes",
        "Max open files 64 64 files",
        "ended Ok(7)",
    ] {
        assert!(has(line), "{line}: {said}");
    }

    if hatchling_sys::landlock::landlock_abi().is_some() {
        assert!(said.contains("wrote another file false"), "{said}");
        assert!(said.contains("ran a program false"), "{said}");
    }

    let said = case("starts another");
    assert!(said.contains("ended Ok(4)"), "{said}");

    // Whoever asked ends, and then what keeps the fetcher itself is killed:
    // each time it's gone at once, and with it the pipe these read to the end.
    let said = asked_by_a_shell(NAME, "clings", "sleep 2").unwrap();
    assert!(said.contains("clings true"), "{said}");
    let said = asked_by_a_shell(NAME, "waits", "sleep 2; kill -9 $!").unwrap();
    assert!(said.contains("waits"), "{said}");

    let said = case("writes too much");
    let wrote = format!("wrote {MOST}\n");
    assert!(said.contains(&wrote), "{said}");
    assert!(!said.contains("ended Ok(0)"), "{said}");

    let said = case("never ends");
    assert!(said.contains("the download didn't end in time"), "{said}");

    let said = case("not its parent");
    assert!(
        said.contains("ended Err(") && !said.contains("it ran"),
        "{said}"
    );

    let took = started.elapsed();
    assert!(took < Duration::from_secs(50), "{took:?}");
}

/// The program itself says how the models stand, to anyone, and a script can
/// tell by its code. Where they aren't kept there are none.
#[test]
fn the_command_says_how_the_models_stand() {
    let dir = std::path::Path::new(hatchling_broker::speech_files::SPEECH_DIR);
    if std::fs::symlink_metadata(dir).is_ok() {
        return; // This machine has its own: what's said of them is its affair.
    }
    let asked = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .args(["voice", "status"])
        .env_clear()
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&asked.stdout);
    assert!(said.contains("speech models aren't here"), "{said}");
    assert_eq!(asked.status.code(), Some(1));
}
