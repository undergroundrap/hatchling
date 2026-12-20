//! `hatchling-speech listen <models>`: recordings come on its input and an
//! answer to each goes to its output, in the pieces of [`wire`]. It says it's
//! ready with one empty piece, and ends when its input does.
//!
//! An answer starts with [`HEARD`], and is the words; or with [`UNHEARD`], and
//! is why there are none. One recording it can't take doesn't end it: it takes
//! a while to start again.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use hatchling_speech::listener::Listener;
use hatchling_speech::sound::{RATE, from_bytes};
use hatchling_speech::wire;

/// The longest recording taken at once, in bytes: a minute.
const MOST: usize = 60 * RATE * 2;
/// How an answer starts.
const HEARD: u8 = 0;
const UNHEARD: u8 = 1;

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
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "hatchling-speech: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Answers each recording that comes with its words, by the model in `models`.
fn listen(models: &Path) -> Result<(), String> {
    // Half the processors: the rest of the machine is in use during a call.
    let threads =
        std::thread::available_parallelism().map_or(1, |all| all.get().div_ceil(2).min(8));
    let listener = Listener::open(models, threads).map_err(|error| format!("{error:#}"))?;
    let (mut from, mut to) = (std::io::stdin().lock(), std::io::stdout().lock());
    let unsaid = |error: std::io::Error| format!("the words weren't taken: {error}");
    wire::write(&mut to, b"").map_err(unsaid)?;
    while let Some(sound) =
        wire::read(&mut from, MOST).map_err(|error| format!("a recording: {error}"))?
    {
        let heard = from_bytes(&sound)
            .ok_or_else(|| String::from("a recording ends in half a sample"))
            .and_then(|sound| listener.words(&sound).map_err(|error| format!("{error:#}")));
        wire::write(&mut to, &answer(heard)).map_err(unsaid)?;
    }
    Ok(())
}

/// What goes back for a recording, given what was `heard` in it.
fn answer(heard: Result<String, String>) -> Vec<u8> {
    let (start, text) = match heard {
        Ok(words) => (HEARD, words),
        Err(why) => (UNHEARD, why),
    };
    let mut answer = vec![start];
    answer.extend(text.into_bytes());
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_words_and_no_answer_arent_the_same() {
        assert_eq!(answer(Ok(String::from("hi"))), b"\0hi");
        assert_eq!(answer(Ok(String::new())), b"\0");
        assert_eq!(answer(Err(String::from("why"))), b"\x01why");
    }
}
