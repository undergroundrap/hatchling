//! `hatchling-speech listen <models> <threads>`: recordings come on its input and an
//! answer to each goes to its output, in the pieces of [`wire`]. It says it's
//! ready with one empty piece, and ends when its input does.
//!
//! An answer starts with [`HEARD`], and is the words; or with [`UNHEARD`], and
//! is why there are none. It's no longer than [`most_said`]. One recording it
//! can't take doesn't end it: it takes a while to start again.
//!
//! `hatchling-speech speak <models> <voice> <threads>`: the agent's answer comes
//! on its input as it's written, however it's cut ([`SAY`]), until its end
//! ([`END`]). Its sound goes to the output as it's made ([`SOUND`]), and
//! [`SAID`] when all of it has. More of the answer is taken in while some of it
//! is said, and it can be cut short at any time ([`STOP`]).

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use hatchling_speech::listener::Listener;
use hatchling_speech::reading::Reader;
use hatchling_speech::sound::{from_bytes, to_bytes};
use hatchling_speech::speaker::Speaker;
use hatchling_speech::wire::{
    self, END, HEARD, MOST, SAID, SAY, SOUND, SOUNDS, STOP, TEXT, UNHEARD, UNSAID, WHY, most_said,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["listen", models, threads] => {
            threads_of(threads).and_then(|threads| listen(Path::new(models), threads))
        }
        ["speak", models, voice, threads] => {
            threads_of(threads).and_then(|threads| speak(Path::new(models), voice, threads))
        }
        _ => Err(String::from(
            "hatchling-speech listen <the models' directory> <how many threads>, \
             or speak <it> <a voice> <how many>",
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

/// Says each answer that comes aloud, by the model in `models`, in `voice`, on
/// `threads` threads.
fn speak(models: &Path, voice: &str, threads: usize) -> Result<(), String> {
    let speaker = Speaker::open(models, voice, threads)?;
    let mut to = std::io::stdout().lock();
    wire::write(&mut to, b"").map_err(|error| untaken(&error))?;
    let (sentences, waiting) = channel();
    let stops = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&stops);
    let reading =
        std::thread::spawn(move || read(&mut std::io::stdin().lock(), &sentences, &counted));
    // When this fails the program ends, whatever the other thread waits for.
    say(&waiting, &stops, &mut to, |sentence, each| {
        speaker.say(sentence, each)
    })?;
    let read = reading.join();
    read.unwrap_or_else(|_| Err(String::from("what reads the answer failed")))
}

/// Why no more can be said.
fn untaken(error: &std::io::Error) -> String {
    format!("the sound wasn't taken: {error}")
}

/// One thing to say, and how many stops there had been when it came.
struct Next {
    /// None at an answer's end.
    sentence: Option<String>,
    stops: usize,
}

/// Says what's `waiting` with `aloud`, until no more comes, and writes its
/// sound to `to`. What came before the last stop isn't said, or no further.
fn say(
    waiting: &Receiver<Next>,
    stops: &AtomicUsize,
    to: &mut impl std::io::Write,
    aloud: impl Fn(&str, &mut dyn FnMut(&[f32]) -> Result<(), String>) -> Result<(), String>,
) -> Result<(), String> {
    let mut tell = |start: u8, rest: &[u8]| {
        wire::write(to, &[&[start], rest].concat()).map_err(|error| untaken(&error))
    };
    for next in waiting {
        let stopped = || stops.load(Ordering::Acquire) > next.stops;
        let Some(sentence) = &next.sentence else {
            tell(SAID, b"")?;
            continue;
        };
        let mut lost = None;
        let said = if stopped() {
            Ok(())
        } else {
            aloud(sentence, &mut |sound| {
                if stopped() {
                    return Err(String::from("it was stopped"));
                }
                to_bytes(sound)
                    .chunks(SOUNDS)
                    .try_for_each(|some| tell(SOUND, some))
                    .inspect_err(|why| lost = Some(why.clone()))
            })
        };
        if let Some(why) = lost {
            return Err(why);
        }
        if let Err(why) = said
            && !stopped()
        {
            tell(UNSAID, cut(why, WHY).as_bytes())?;
        }
    }
    Ok(())
}

/// Reads answers from `from` until it ends: each sentence goes to `sentences`
/// as soon as it's whole, and so does each answer's end. A stop is counted in
/// `stops`, and ends the answer.
fn read(
    from: &mut impl std::io::Read,
    sentences: &Sender<Next>,
    stops: &AtomicUsize,
) -> Result<(), String> {
    let mut reader = Reader::default();
    while let Some(piece) = wire::read(from, TEXT).map_err(|error| format!("an answer: {error}"))? {
        let before = stops.load(Ordering::Acquire);
        let (said, over) = match piece.split_first() {
            Some((&SAY, text)) => {
                let text =
                    std::str::from_utf8(text).map_err(|_| String::from("an answer isn't text"))?;
                (reader.push(text), false)
            }
            Some((&END, [])) => (reader.finish(), true),
            Some((&STOP, [])) => {
                stops.store(before + 1, Ordering::Release);
                reader = Reader::default();
                (Vec::new(), true)
            }
            _ => return Err(String::from("an answer's piece is of no kind known")),
        };
        for sentence in said.into_iter().map(Some).chain(over.then_some(None)) {
            let next = Next {
                sentence,
                stops: before,
            };
            if sentences.send(next).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// `text`, of which `most` bytes at most are left.
fn cut(mut text: String, most: usize) -> String {
    text.truncate(text.floor_char_boundary(most));
    text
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
        Err(why) => (UNHEARD, cut(why, room)),
    };
    let mut answer = vec![start];
    answer.extend(text.into_bytes());
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What's on the line once `pieces` are.
    fn line(pieces: &[&[u8]]) -> Vec<u8> {
        let mut line = Vec::new();
        for piece in pieces {
            wire::write(&mut line, piece).unwrap();
        }
        line
    }

    /// Things to say, each with the stops before it.
    type Waiting = Vec<(Option<String>, usize)>;

    /// What comes of an input of `pieces`.
    fn sentences(pieces: &[&[u8]]) -> (Result<(), String>, Waiting) {
        let (to, from) = channel();
        let read = read(&mut &*line(pieces), &to, &AtomicUsize::new(0));
        drop(to);
        let all = from.iter().map(|next| (next.sentence, next.stops));
        (read, all.collect())
    }

    #[test]
    fn an_answer_is_read_as_it_comes_until_its_end() {
        let some = |text: &str, stops| (Some(String::from(text)), stops);
        assert_eq!(
            sentences(&[
                b"\x05The first is done. The sec",
                b"\x05ond is",
                b"\x05 too",
                b"\x06",
                b"\x05Next.",
                b"\x06"
            ]),
            (
                Ok(()),
                vec![
                    some("The first is done.", 0),
                    some("The second is too", 0),
                    (None, 0),
                    some("Next.", 0),
                    (None, 0)
                ]
            )
        );
        // With nothing in it to say, it's over all the same.
        assert_eq!(sentences(&[b"\x06"]), (Ok(()), vec![(None, 0)]));
        // One never ended isn't said to be.
        assert_eq!(sentences(&[b"\x05Half an ans"]), (Ok(()), vec![]));
        // One that's stopped is over, and none of it is in the next.
        assert_eq!(
            sentences(&[b"\x05Gone. Half an ans", b"\x07", b"\x05Next.", b"\x06"]),
            (
                Ok(()),
                vec![some("Gone.", 0), (None, 0), some("Next.", 1), (None, 1)]
            )
        );
    }

    #[test]
    fn what_isnt_an_answer_ends_it() {
        for (piece, why) in [
            (&b"\x05\xff"[..], "an answer isn't text"),
            (b"", "of no kind known"),
            (b"\x06more", "of no kind known"),
            (b"\x07more", "of no kind known"),
            (b"\x00hello", "of no kind known"),
            (&vec![SAY; TEXT + 1], "65537 bytes, and 65536"),
        ] {
            let said = sentences(&[piece]).0.unwrap_err();
            assert!(said.contains(why), "{said}");
        }
    }

    /// What's written when `all` is said, by one that makes a sample of each
    /// letter and can't say "bad". Saying "stop" is when a stop comes.
    fn written(all: &[(Option<&str>, usize)]) -> Vec<Vec<u8>> {
        let (to, from) = channel();
        for (sentence, stops) in all {
            let next = Next {
                sentence: sentence.map(String::from),
                stops: *stops,
            };
            to.send(next).unwrap();
        }
        drop(to);
        let stops = AtomicUsize::new(0);
        let mut out = Vec::new();
        say(&from, &stops, &mut out, |sentence, each| {
            for _ in sentence.chars() {
                each(&[0.0])?;
                if sentence == "stop" {
                    stops.store(1, Ordering::Release);
                }
            }
            if sentence == "bad" {
                return Err(String::from("no"));
            }
            Ok(())
        })
        .unwrap();
        let mut line = &*out;
        std::iter::from_fn(|| wire::read(&mut line, MOST).unwrap()).collect()
    }

    #[test]
    fn its_said_until_its_stopped() {
        let sound = b"\x02\0\0".to_vec();
        assert_eq!(
            written(&[(Some("hi"), 0), (Some("bad"), 0), (None, 0)]),
            [
                vec![sound.clone(); 5],
                vec![b"\x03no".to_vec(), b"\x04".to_vec()]
            ]
            .concat()
        );
        // The first sample of "stop" is out when the stop comes. The rest of it
        // isn't said, nor what waited, and nothing is said to be wrong. What
        // came after the stop is.
        assert_eq!(
            written(&[
                (Some("stop"), 0),
                (Some("bad"), 0),
                (None, 0),
                (Some("a"), 1),
                (None, 1)
            ]),
            [sound.clone(), b"\x04".to_vec(), sound, b"\x04".to_vec()]
        );
    }

    /// What's said at once has an end, so the one that takes it can have one
    /// too: much sound comes in pieces, and a long reason is cut.
    #[test]
    fn no_more_is_sent_at_once_than_is_taken() {
        let (to, from) = channel();
        let next = Next {
            sentence: Some(String::from("long")),
            stops: 0,
        };
        to.send(next).unwrap();
        drop(to);
        let mut out = Vec::new();
        say(&from, &AtomicUsize::new(0), &mut out, |_, each| {
            each(&vec![0.0; SOUNDS / 2 + 1])?;
            Err("é".repeat(WHY))
        })
        .unwrap();
        let mut line = &*out;
        let sent: Vec<_> =
            std::iter::from_fn(|| wire::read(&mut line, SOUNDS + 1).unwrap()).collect();
        let lengths: Vec<_> = sent
            .iter()
            .map(|piece| (piece.first().copied(), piece.len()))
            .collect();
        assert_eq!(
            lengths,
            [
                (Some(SOUND), SOUNDS + 1),
                (Some(SOUND), 3),
                (Some(UNSAID), WHY + 1)
            ]
        );
    }

    /// Nobody takes the sound: the call is over.
    #[test]
    fn sound_nobody_takes_ends_it() {
        struct Gone;
        impl std::io::Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        for sentence in [Some("hi"), None] {
            let (to, from) = channel();
            let next = Next {
                sentence: sentence.map(String::from),
                stops: 0,
            };
            to.send(next).unwrap();
            drop(to);
            let why = say(&from, &AtomicUsize::new(0), &mut Gone, |_, each| {
                each(&[0.0])
            });
            assert!(why.unwrap_err().starts_with("the sound wasn't taken"));
        }
    }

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
