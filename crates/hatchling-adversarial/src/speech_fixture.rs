//! `hatchling-speech-fixture`: a stand-in for the speech program, for the tests.
//!
//! The broker runs it in a real speech cell, where it answers as the real one
//! does. What each "recording" says picks what it does:
//!
//! - `echo <text>`: hears the text.
//! - `why`: hears nothing, and says why.
//! - `threads`: works on three named threads, and hears their sum.
//! - `sees`: hears what the cell shows it, and whether it can write anywhere.
//! - `long`: says far more than a recording can hold.
//! - `socket`, `process`: makes one, which is to end it.
//! - `leave`: says something on stderr, and exits 3.
//! - `soon`: answers, and exits half a second later.
//!
//! Told to speak, it gives each piece of an answer back as its sound, or what
//! the cell shows it for `sees`. A `socket` is to end it there too.
//!
//! Dev-only, like the probe: never linked into the runtime.

#[allow(
    unreachable_pub,
    dead_code,
    reason = "the speech program's own file, of which this needs a part"
)]
#[path = "../../hatchling-broker/src/speech/wire.rs"]
mod wire;

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::ExitCode;

use wire::{END, HEARD, MOST, SAID, SAY, SOUND, STOP, TEXT, UNHEARD};

fn main() -> ExitCode {
    let (mut from, mut to) = (std::io::stdin().lock(), std::io::stdout().lock());
    if wire::write(&mut to, b"").is_err() {
        return ExitCode::FAILURE;
    }
    if std::env::args().nth(1).as_deref() == Some("speak") {
        return speak(&mut from, &mut to);
    }
    let mut soon = false;
    while let Ok(Some(asked)) = wire::read(&mut from, MOST) {
        let asked = String::from_utf8_lossy(&asked);
        let (start, text) = match asked.trim_end() {
            "why" => (UNHEARD, String::from("no reason")),
            "threads" => (HEARD, threads()),
            "sees" => (HEARD, sees()),
            "long" => (HEARD, "x".repeat(1_000_000)),
            "socket" => (HEARD, format!("{:?}", std::net::UdpSocket::bind("[::]:0"))),
            "process" => {
                let started = std::process::Command::new("/agent").spawn();
                (HEARD, format!("{started:?}"))
            }
            "soon" => {
                soon = true;
                (HEARD, String::from("it ends in half a second"))
            }
            "leave" => {
                let _ = writeln!(std::io::stderr(), "the fixture leaves");
                return ExitCode::from(3);
            }
            asked => {
                let text = asked.strip_prefix("echo ").unwrap_or("not asked for");
                (HEARD, text.to_owned())
            }
        };
        let mut answer = vec![start];
        answer.extend(text.into_bytes());
        if wire::write(&mut to, &answer).is_err() {
            return ExitCode::FAILURE;
        }
        if soon {
            wait(std::time::Duration::from_millis(500));
            return ExitCode::from(3);
        }
    }
    ExitCode::SUCCESS
}

/// Waits for `long`. A speech cell may not sleep: its call would be refused, and
/// this would end at once. Parked, it waits as a lock does.
fn wait(long: std::time::Duration) {
    let began = std::time::Instant::now();
    while let Some(left) = long.checked_sub(began.elapsed()) {
        if left.is_zero() {
            break;
        }
        std::thread::park_timeout(left);
    }
}

/// Says each piece of an answer from `from`, as the sound it isn't, to `to`.
fn speak(from: &mut impl std::io::Read, to: &mut impl std::io::Write) -> ExitCode {
    while let Ok(Some(piece)) = wire::read(from, TEXT) {
        let said = match piece.split_first() {
            Some((&SAY, text)) => {
                let mut sound = match text {
                    b"sees" => sees().into_bytes(),
                    b"threads" => threads().into_bytes(),
                    b"socket" => format!("{:?}", std::net::UdpSocket::bind("[::]:0")).into_bytes(),
                    text => text.to_vec(),
                };
                if sound.len() % 2 != 0 {
                    sound.push(b' ');
                }
                [vec![SOUND], sound].concat()
            }
            Some((&(END | STOP), [])) => vec![SAID],
            _ => return ExitCode::FAILURE,
        };
        if wire::write(to, &said).is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// What three threads, named as the real program's are, come to.
fn threads() -> String {
    let work = |part: u64| {
        std::thread::Builder::new()
            .name(format!("tract-{part}"))
            .spawn(move || part)
    };
    // All three at once: each is started before any is waited for.
    let started = [work(1), work(2), work(3)];
    let sum: u64 = started
        .into_iter()
        .filter_map(|thread| thread.ok()?.join().ok())
        .sum();
    format!("threads came to {sum}")
}

/// What's here: its arguments, its environment, its models, what other cells have
/// and this one doesn't, and where it can write.
fn sees() -> String {
    let args: Vec<String> = std::env::args().collect();
    // Opened and closed here, not in the standard library: a build for
    // development then asks the kernel of the file as it's closed.
    // Its filter lets it list no folder, so each is tried by name.
    let models: Vec<&str> = [
        "listener-decoder.onnx",
        "listener-encoder.onnx",
        "listener-words.txt",
        "speaker-config.json",
        "speaker-words.json",
        "speaker.gguf",
        "voice-edwin.safetensors",
        "voice-harper.safetensors",
    ]
    .into_iter()
    .filter(|name| {
        let mut held = String::new();
        std::fs::File::open(Path::new("/models").join(name))
            .and_then(|mut file| file.read_to_string(&mut held))
            .is_ok()
            && held == "a model\n"
    })
    .collect();
    let there = [
        "/sock",
        "/skill",
        "/work",
        "/scratch",
        "/browser",
        "/home",
        "/etc/passwd",
    ]
    .into_iter()
    .filter(|path| Path::new(path).exists())
    .count();
    let written = [
        "/models/new",
        "/models/listener-words.txt",
        "/models/speaker.gguf",
        "/new",
        "/tmp/new",
        "/dev/shm/new",
    ]
    .into_iter()
    .filter(|path| std::fs::write(path, "x").is_ok())
    .count();
    format!(
        "args {} env {} models {} there {there} written {written}",
        args.join(" "),
        std::env::vars_os().count(),
        models.join(" "),
    )
}
