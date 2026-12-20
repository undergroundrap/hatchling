//! What each voice says, the real listener hears. Both models are 796 MB, so
//! this runs only where `HATCHLING_SPEECH_MODELS` names the directory they're
//! in, as `hatchling-broker voice on` leaves it.

use std::io::Write as _;
use std::path::PathBuf;

use hatchling_speech::listener::Listener;
use hatchling_speech::reading::Reader;
use hatchling_speech::speaker::Speaker;

/// An answer as an agent writes one, and the words to be heard. None sounds like
/// another: "disk" was heard as "disc".
const ANSWER: &str = "I checked the **three** backups, and the second one is broken.\n\n\
     - It stopped on Tuesday, when the drive was full.\n\
     - The other two are fine.\n\n\
     Should I start it again tonight?";
const WORDS: &str = "I checked the three backups and the second one is broken \
     it stopped on tuesday when the drive was full the other two are fine \
     should i start it again tonight";

/// 16,000 samples a second of a sound that has 24,000: two for every three.
fn slower(sound: &[f32]) -> Vec<f32> {
    let (threes, _) = sound.as_chunks::<3>();
    threes
        .iter()
        .flat_map(|[first, second, third]| [*first, f32::midpoint(*second, *third)])
        .collect()
}

/// The words of `text`, without marks or capitals.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect()
}

/// How many words have to be changed, left out or put in to make `heard` what
/// was `said`.
fn wrong(heard: &[String], said: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=said.len()).collect();
    for (at, word) in heard.iter().enumerate() {
        let mut last = at + 1;
        let mut next = vec![last];
        for (other, pair) in said.iter().zip(row.windows(2)) {
            if let [before, above] = pair {
                last = (before + usize::from(word != other))
                    .min(above + 1)
                    .min(last + 1);
                next.push(last);
            }
        }
        row = next;
    }
    row.last().copied().unwrap_or(0)
}

#[test]
fn words_wrong_are_counted() {
    let count = |heard: &str, said: &str| wrong(&words(heard), &words(said));
    for (heard, said, wrongs) in [
        ("a b c", "a b c", 0),
        ("a x c", "a b c", 1),
        ("a c", "a b c", 1),
        ("a b b c", "a b c", 1),
        ("", "a b c", 3),
        ("a b c", "", 3),
        ("c a b", "a b c", 2),
    ] {
        assert_eq!(count(heard, said), wrongs, "{heard:?} for {said:?}");
    }
}

/// A voice says the same a little differently each time, and the listener isn't
/// always right either: "check the" is a fair hearing of "checked the". So two
/// words of the thirty may be wrong.
#[test]
#[ignore = "needs the models, 796 MB"]
fn what_each_voice_says_is_heard() {
    let dir = PathBuf::from(std::env::var_os("HATCHLING_SPEECH_MODELS").unwrap());
    let listener = Listener::open(&dir, 4).unwrap();
    let mut reader = Reader::default();
    let mut sentences = reader.push(ANSWER);
    sentences.extend(reader.finish());
    let mut voices = 0;
    for file in std::fs::read_dir(&dir).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        let Some(voice) = name
            .strip_prefix("voice-")
            .and_then(|name| name.strip_suffix(".safetensors"))
        else {
            continue;
        };
        let speaker = Speaker::open(&dir, voice, 4).unwrap();
        let mut heard = Vec::new();
        for sentence in &sentences {
            let mut sound = Vec::new();
            speaker
                .say(sentence, |some| {
                    sound.extend_from_slice(some);
                    Ok(())
                })
                .unwrap();
            heard.extend(words(&listener.words(&slower(&sound)).unwrap()));
        }
        let wrong = wrong(&heard, &words(WORDS));
        let _ = writeln!(std::io::stderr(), "{voice}: {wrong} wrong");
        assert!(wrong <= 2, "{voice}: {heard:?}");
        voices += 1;
    }
    assert_eq!(voices, 10);
}
