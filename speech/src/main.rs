//! `hatchling-speech listen <models> <threads>`: recordings come on its input and an
//! answer to each goes to its output, in the pieces of [`wire`]. It says it's
//! ready with one empty piece, and ends when its input does.
//!
//! An answer starts with [`HEARD`], and is the words; or with [`UNHEARD`], and
//! is why there are none. It's no longer than [`most_said`]. One recording it can't take doesn't end it: it takes
//! a while to start again.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use hatchling_speech::listener::Listener;
use hatchling_speech::sound::from_bytes;
use hatchling_speech::wire::{self, HEARD, MOST, UNHEARD, most_said};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["listen", models, threads] => {
            threads_of(threads).and_then(|threads| listen(Path::new(models), threads))
        }
        _ => Err(String::from(
            "hatchling-speech listen <the models' directory> <how many threads>",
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

/// The number of threads `text` says to work on: whoever started this gave it
/// so many processors.
fn threads_of(text: &str) -> Result<usize, String> {
    let threads = text.parse::<std::num::NonZero<u8>>();
    threads
        .map(|threads| usize::from(threads.get()))
        .map_err(|_| format!("{text} isn't a number of threads"))
}

/// Answers each recording that comes with its words, by the model in `models`,
/// on `threads` threads.
fn listen(models: &Path, threads: usize) -> Result<(), String> {
    let listener = Listener::open(models, threads).map_err(|error| format!("{error:#}"))?;
    let (mut from, mut to) = (std::io::stdin().lock(), std::io::stdout().lock());
    let unsaid = |error: std::io::Error| format!("the words weren't taken: {error}");
    wire::write(&mut to, b"").map_err(unsaid)?;
    while let Some(sound) =
        wire::read(&mut from, MOST).map_err(|error| format!("a recording: {error}"))?
    {
        let length = sound.len();
        let heard = from_bytes(&sound)
            .ok_or_else(|| String::from("a recording ends in half a sample"))
            .and_then(|sound| listener.words(&sound).map_err(|error| format!("{error:#}")));
        wire::write(&mut to, &answer(heard, most_said(length))).map_err(unsaid)?;
    }
    Ok(())
}

/// What goes back for a recording, given what was `heard` in it: `most` bytes at
/// most, since a longer one ends the cell this runs in. Too many words are noise
/// taken for speech, and half of them would be too.
fn answer(heard: Result<String, String>, most: usize) -> Vec<u8> {
    let room = most.saturating_sub(1);
    let (start, text) = match heard {
        Ok(words) if words.len() <= room => (HEARD, words),
        Ok(_) => (
            UNHEARD,
            String::from("more words than anyone says in that time"),
        ),
        Err(mut why) => {
            why.truncate(why.floor_char_boundary(room));
            (UNHEARD, why)
        }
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
        assert_eq!(answer(Ok(String::from("hi")), 3), b"\0hi");
        assert_eq!(answer(Ok(String::new()), 3), b"\0");
        assert_eq!(answer(Err(String::from("why")), 4), b"\x01why");
    }

    /// The broker ends a cell whose answer is longer than the sound allows.
    #[test]
    fn an_answer_is_never_longer_than_its_taken() {
        let most = most_said(2);
        let long = "\u{e9}".repeat(most);
        let why = answer(Err(long.clone()), most);
        // 383 bytes are left for it, which is half a letter too many.
        assert_eq!(why.len(), most - 1);
        assert_eq!(std::str::from_utf8(&why).unwrap().chars().count(), 192);
        let words = answer(Ok(long), most);
        assert_eq!(words, b"\x01more words than anyone says in that time");
    }

    #[test]
    fn it_works_on_as_many_threads_as_its_told() {
        assert_eq!(threads_of("8"), Ok(8));
        for none in ["0", "", "-1", "many", "256"] {
            let why = threads_of(none).unwrap_err();
            assert!(why.ends_with("isn't a number of threads"), "{why}");
        }
    }
}
