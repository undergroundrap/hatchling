//! The real model hears a real recording. It's 726 MB, so this runs only where
//! `HATCHLING_SPEECH_MODELS` names its directory and `HATCHLING_SPEECH_HEARD`
//! one of recordings (16-bit samples at 16 kHz, `<name>.pcm`), each beside the
//! words in it (`<name>.txt`).

use std::path::PathBuf;

use hatchling_speech::listener::Listener;

/// The words of `text`, without marks or capitals.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

#[test]
#[ignore = "needs the model, 726 MB"]
fn the_words_in_a_recording_are_heard() {
    let dir = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let listener = Listener::open(&dir("HATCHLING_SPEECH_MODELS"), 4).unwrap();
    let mut heard = 0;
    for file in std::fs::read_dir(dir("HATCHLING_SPEECH_HEARD")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "pcm") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let (samples, _) = bytes.as_chunks::<2>();
        let sound: Vec<f32> = samples
            .iter()
            .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32768.0)
            .collect();
        let said = std::fs::read_to_string(path.with_extension("txt")).unwrap();
        assert_eq!(
            words(&listener.words(&sound).unwrap()),
            words(&said),
            "{}",
            path.display()
        );
        heard += 1;
    }
    assert!(heard > 0, "no recordings");
}
