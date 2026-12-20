//! `hatchling-speech listen <models>`: reads a recording on its input, 16-bit
//! samples at 16 kHz, and writes the words in it.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::ExitCode;

use hatchling_speech::listener::Listener;
use hatchling_speech::sound::RATE;

/// The longest recording taken, in bytes: a minute.
const MOST: usize = 60 * RATE * 2;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["listen", models] => listen(Path::new(models)),
        _ => Err(String::from(
            "hatchling-speech listen <the models' directory>",
        )),
    };
    match done {
        Ok(words) => {
            let written = writeln!(std::io::stdout(), "{words}");
            if written.is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "hatchling-speech: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The words in what's on the input, by the model in `models`.
fn listen(models: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    let most = u64::try_from(MOST).unwrap_or(u64::MAX);
    std::io::stdin()
        .take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("the recording: {error}"))?;
    if bytes.len() > MOST {
        return Err(String::from("the recording is longer than a minute"));
    }
    let (samples, left) = bytes.as_chunks::<2>();
    if !left.is_empty() {
        return Err(String::from("the recording ends in half a sample"));
    }
    let sound: Vec<f32> = samples
        .iter()
        .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32768.0)
        .collect();
    // Half the processors: the rest of the machine is in use during a call.
    let threads =
        std::thread::available_parallelism().map_or(1, |all| all.get().div_ceil(2).min(8));
    Listener::open(models, threads)
        .and_then(|listener| listener.words(&sound))
        .map_err(|error| format!("{error:#}"))
}
