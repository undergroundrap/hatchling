//! `hatchling-speech listen <models>`: recordings come on its input and an
//! answer to each goes to its output, in the pieces of [`wire`]. It says it's
//! ready with one empty piece, and ends when its input does.
//!
//! An answer starts with [`HEARD`], and is the words; or with [`UNHEARD`], and
//! is why there are none. One recording it can't take doesn't end it: it takes
//! a while to start again.
//!
//! `hatchling-speech speak <models> <voice>`: the agent's answer comes on its
//! input as it's written, however it's cut, and an empty piece ends it. Its
//! sound goes to its output as it's made ([`SOUND`]), and [`SAID`] when all of
//! it has. More of the answer is taken in while some of it is said.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};

use hatchling_speech::listener::Listener;
use hatchling_speech::reading::Reader;
use hatchling_speech::sound::{from_bytes, to_bytes};
use hatchling_speech::speaker::Speaker;
use hatchling_speech::wire::{self, HEARD, MOST, SAID, SOUND, TEXT, UNHEARD, UNSAID};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["listen", models] => listen(Path::new(models)),
        ["speak", models, voice] => speak(Path::new(models), voice),
        _ => Err(String::from(
            "hatchling-speech listen <the models' directory>, or speak <it> <a voice>",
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
    let listener = Listener::open(models, threads(8)).map_err(|error| format!("{error:#}"))?;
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

/// Half the processors, and `most` at most: the rest of the machine is in use
/// during a call.
fn threads(most: usize) -> usize {
    std::thread::available_parallelism().map_or(1, |all| all.get().div_ceil(2).min(most))
}

/// Says each answer that comes aloud, by the model in `models`, in `voice`.
fn speak(models: &Path, voice: &str) -> Result<(), String> {
    // More than four make it no quicker.
    let speaker = Speaker::open(models, voice, threads(4))?;
    let mut to = std::io::stdout().lock();
    let untaken = |error: std::io::Error| format!("the sound wasn't taken: {error}");
    wire::write(&mut to, b"").map_err(untaken)?;
    let mut tell =
        |start: u8, rest: &[u8]| wire::write(&mut to, &[&[start], rest].concat()).map_err(untaken);
    let (sentences, waiting) = channel();
    let reading = std::thread::spawn(move || read(&mut std::io::stdin().lock(), &sentences));
    for next in waiting {
        let Some(sentence) = next else {
            tell(SAID, b"")?;
            continue;
        };
        let mut lost = None;
        let said = speaker.say(&sentence, |sound| {
            tell(SOUND, &to_bytes(sound)).inspect_err(|why| lost = Some(why.clone()))
        });
        if let Some(why) = lost {
            return Err(why);
        }
        if let Err(why) = said {
            tell(UNSAID, why.as_bytes())?;
        }
    }
    let read = reading.join();
    read.unwrap_or_else(|_| Err(String::from("what reads the answer failed")))
}

/// Reads answers from `from` until it ends: each sentence, as soon as it's
/// whole, goes to `sentences`, and none after an answer's last.
fn read(from: &mut impl std::io::Read, sentences: &Sender<Option<String>>) -> Result<(), String> {
    let mut reader = Reader::default();
    while let Some(text) = wire::read(from, TEXT).map_err(|error| format!("an answer: {error}"))? {
        let (said, over) = if text.is_empty() {
            (reader.finish(), true)
        } else {
            let text =
                std::str::from_utf8(&text).map_err(|_| String::from("an answer isn't text"))?;
            (reader.push(text), false)
        };
        for sentence in said.into_iter().map(Some).chain(over.then_some(None)) {
            if sentences.send(sentence).is_err() {
                return Ok(());
            }
        }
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

    /// What comes of answers cut as `pieces`.
    fn sentences(pieces: &[&str]) -> (Result<(), String>, Vec<Option<String>>) {
        let mut line = Vec::new();
        for piece in pieces {
            wire::write(&mut line, piece.as_bytes()).unwrap();
        }
        let (to, from) = channel();
        let read = read(&mut &*line, &to);
        drop(to);
        (read, from.iter().collect())
    }

    #[test]
    fn an_answer_is_read_as_it_comes_and_ended_by_an_empty_piece() {
        let some = |text: &str| Some(String::from(text));
        assert_eq!(
            sentences(&[
                "The first is done. The sec",
                "ond is",
                " too",
                "",
                "Next.",
                ""
            ]),
            (
                Ok(()),
                vec![
                    some("The first is done."),
                    some("The second is too"),
                    None,
                    some("Next."),
                    None
                ]
            )
        );
        // With nothing in it to say, it's over all the same.
        assert_eq!(sentences(&[""]), (Ok(()), vec![None]));
        // One never ended isn't said to be.
        assert_eq!(sentences(&["Half an ans"]), (Ok(()), vec![]));
    }

    #[test]
    fn an_answer_that_isnt_text_ends_it() {
        let (to, _from) = channel();
        let why = read(&mut &b"\x01\0\0\0\xff"[..], &to).unwrap_err();
        assert_eq!(why, "an answer isn't text");
        let why = read(&mut &b"\x01\0\x01\0"[..], &to).unwrap_err();
        assert!(why.contains("65537 bytes, and 65536"), "{why}");
    }

    #[test]
    fn no_words_and_no_answer_arent_the_same() {
        assert_eq!(answer(Ok(String::from("hi"))), b"\0hi");
        assert_eq!(answer(Ok(String::new())), b"\0");
        assert_eq!(answer(Err(String::from("why"))), b"\x01why");
    }
}
