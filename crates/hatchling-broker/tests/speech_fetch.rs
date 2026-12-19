//! The speech models' fetcher, as a process: it fetches only files it knows,
//! and what fetches for root is shut in.

use std::io::Write as _;
use std::process::{Command, Output, Stdio};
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

/// Runs this program again for the one test `name`, as `case`.
fn again(name: &str, case: &str) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn say(words: &str) {
    writeln!(std::io::stdout(), "{words}").unwrap();
}

/// What's shut in, in this process: it says what it sees, and ends with 7.
fn looked(outside: u32) -> i32 {
    say(&format!("pid {}", std::process::id()));
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    for line in status.lines() {
        if [
            "Uid:",
            "Gid:",
            "Groups:",
            "CapEff:",
            "CapBnd:",
            "NoNewPrivs:",
        ]
        .iter()
        .any(|name| line.starts_with(name))
        {
            say(&line.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    // The session is the sixth word, the fourth after the program's name.
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let session = stat.rsplit(')').next().unwrap().split_whitespace().nth(3);
    say(&format!(
        "own session {}",
        session == Some(outside.to_string().as_str())
    ));
    say(&format!(
        "terminal {}",
        std::fs::File::open("/dev/tty").is_ok()
    ));
    7
}

/// The case this process was run again for.
fn run_case(case: &str) {
    let user = hatchling_sys::subid::local_account(FETCH_USER)
        .unwrap()
        .unwrap();
    let parent = i32::try_from(std::os::unix::process::parent_id()).unwrap();
    let me = std::process::id();
    let long = Duration::from_secs(60);
    let file = std::env::temp_dir().join(format!("hatchling-shut-in-{me}"));
    let ended = match case {
        "looks" => shut_in(user, parent, MOST, long, || looked(me)),
        "leaves something running" => shut_in(user, parent, MOST, long, || {
            // It keeps the pipe this test reads to the end.
            Command::new("sleep").arg("300").spawn().unwrap();
            3
        }),
        "writes too much" => {
            let mut to = std::fs::File::create_new(&file).unwrap();
            let ended = shut_in(user, parent, MOST, long, || {
                for _ in 0..=MOST {
                    if to.write_all(b"x").is_err() {
                        return 1;
                    }
                }
                0
            });
            say(&format!(
                "wrote {}",
                std::fs::metadata(&file).unwrap().len()
            ));
            std::fs::remove_file(&file).unwrap();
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
        other => panic!("no such case: {other}"),
    };
    say(&format!("ended {ended:?}"));
}

/// What root starts to fetch has a user of its own, no rights, no terminal, no
/// other process in sight, and can't fill the disk, go on for ever, or leave
/// anything behind it.
#[test]
fn what_fetches_for_root_is_shut_in() {
    const NAME: &str = "what_fetches_for_root_is_shut_in";
    if let Ok(case) = std::env::var(CASE) {
        run_case(&case);
        return;
    }
    if hatchling_sys::euid() != 0 {
        eprintln!("skipped: only root can shut a fetcher in");
        return;
    }
    let (uid, gid) = hatchling_sys::subid::local_account(FETCH_USER)
        .unwrap()
        .unwrap();
    let started = Instant::now();
    let case = |case: &str| {
        let ended = again(NAME, case);
        let said = String::from_utf8(ended.stdout).unwrap();
        assert!(
            ended.status.success(),
            "{case}: {said}\n{}",
            String::from_utf8_lossy(&ended.stderr)
        );
        said
    };

    let said = case("looks");
    for line in [
        "pid 1",
        &format!("Uid: {uid} {uid} {uid} {uid}"),
        &format!("Gid: {gid} {gid} {gid} {gid}"),
        "Groups:",
        "CapEff: 0000000000000000",
        "NoNewPrivs: 1",
        "own session true",
        "terminal false",
        "ended Ok(7)",
    ] {
        assert!(said.lines().any(|said| said == line), "{line}: {said}");
    }

    let said = case("leaves something running");
    assert!(said.contains("ended Ok(3)"), "{said}");

    let said = case("writes too much");
    assert!(said.contains(&format!("wrote {MOST}\n")), "{said}");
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
