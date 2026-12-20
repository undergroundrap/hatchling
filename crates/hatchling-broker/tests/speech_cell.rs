//! A speech cell (WO-049), launched as the broker launches one: through the
//! `speech-cell` helper, with a stand-in for the speech program that tries,
//! from inside, what one that was taken over might.
//!
//! Needs a cell and a delegated resource group (`HATCHLING_TEST_CGROUP`); it's
//! skipped without, unless `HATCHLING_REQUIRE_CELL` or
//! `HATCHLING_REQUIRE_CGROUP` makes that a failure.
#![allow(
    clippy::unwrap_used,
    reason = "fixtures: a failed setup must fail the calling test loudly"
)]

#[allow(
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::path::PathBuf;
use std::time::Duration;

use hatchling_broker::speaker_cell::{SpeakerCell, Spoken};
use hatchling_broker::speech_cell::{Heard, ListenerCell, SpeechLauncher};
use hatchling_broker::{CellIds, machine, speech_files};
use hatchling_core::ui::operator::CellKind;

/// What starts the stand-in in a cell, and its models' directory, named for
/// `cell_id`. `None`, to skip.
fn launcher(cell_id: &str) -> Option<(SpeechLauncher, PathBuf)> {
    if !common::guard_cell_available().unwrap() {
        return None;
    }
    let Some(group) = std::env::var_os("HATCHLING_TEST_CGROUP").map(PathBuf::from) else {
        let required = std::env::var("HATCHLING_REQUIRE_CGROUP").is_ok_and(|value| value == "1");
        assert!(!required, "HATCHLING_REQUIRE_CGROUP=1 but no delegation");
        return None;
    };
    let models = std::env::temp_dir().join(format!("{cell_id}-{}", std::process::id()));
    std::fs::create_dir_all(&models).unwrap();
    for file in speech_files::MODELS {
        std::fs::write(models.join(file.name), "a model\n").unwrap();
    }
    let launcher = SpeechLauncher::new(
        PathBuf::from(env!("CARGO_BIN_EXE_hatchling-broker")),
        common::speech_fixture_binary().unwrap(),
        models.clone(),
        CellIds::Own,
        group,
    );
    Some((launcher, models))
}

/// The listener's cell `cell_id`, ready, and its models' directory. `None`, to
/// skip.
fn listener(cell_id: &str) -> Option<(ListenerCell, PathBuf)> {
    let (launcher, models) = launcher(cell_id)?;
    let mut cell = launcher.listen(cell_id).unwrap();
    assert_eq!(cell.ready(Duration::from_secs(30)), Ok(true));
    Some((cell, models))
}

/// What `cell` hears in the recording `asked`, made an even length.
fn hear(cell: &mut ListenerCell, asked: &str) -> Result<Heard, String> {
    let even = if asked.len() % 2 == 0 { "" } else { " " };
    cell.hear(format!("{asked}{even}").as_bytes())
}

fn words(text: &str) -> Heard {
    Heard::Words(String::from(text))
}

#[test]
fn it_hears_and_sees_its_models_and_nothing_else() {
    let Some((mut cell, models)) = listener("speech-hears") else {
        return;
    };
    let listed = || {
        machine::cells()
            .into_iter()
            .find(|cell| cell.cell_id == "speech-hears")
    };
    let shown = listed().unwrap();
    assert_eq!(shown.kind, CellKind::Listening);
    assert_eq!(shown.limits.memory, Some(2_684_354_560));
    assert_eq!(
        hear(&mut cell, "echo hello there"),
        Ok(words("hello there"))
    );
    assert_eq!(
        hear(&mut cell, "why"),
        Ok(Heard::Not(String::from("no reason")))
    );
    assert_eq!(hear(&mut cell, "threads"), Ok(words("threads came to 6")));
    let processors = shown.limits.cpu_millis.unwrap() / 1000;
    assert_eq!(
        hear(&mut cell, "sees"),
        Ok(words(&format!(
            "args /agent listen /models {processors} env 0 models listener-decoder.onnx \
             listener-encoder.onnx listener-words.txt there 0 written 0"
        )))
    );
    assert!(!cell.over());
    drop(cell);
    assert_eq!(listed(), None, "listed once it's gone");
    std::fs::remove_dir_all(models).unwrap();
}

/// One that ends while nobody asks it anything is known to have, before a
/// recording is spent on finding out.
#[test]
fn one_that_ends_between_recordings_is_over() {
    let Some((mut cell, models)) = listener("speech-between") else {
        return;
    };
    assert_eq!(
        hear(&mut cell, "soon"),
        Ok(words("it ends in half a second"))
    );
    assert!(!cell.over());
    let began = std::time::Instant::now();
    while !cell.over() {
        assert!(began.elapsed() < Duration::from_secs(20), "never over");
        std::thread::sleep(Duration::from_millis(20));
    }
    let why = cell.ready(Duration::ZERO).unwrap_err();
    assert!(why.contains("the listener has ended"), "{why}");
    drop(cell);
    std::fs::remove_dir_all(models).unwrap();
}

/// What ends it, and how that's said: no more is heard after.
#[test]
fn it_ends_when_it_does_what_it_may_not() {
    for (asked, why) in [
        ("socket", "the listener ended"),
        ("process", "the listener ended"),
        ("long", "1000001 bytes, and 384"),
        ("leave", "the fixture leaves"),
    ] {
        let Some((mut cell, models)) = listener(&format!("speech-{asked}")) else {
            return;
        };
        let said = hear(&mut cell, asked).unwrap_err();
        assert!(said.contains(why), "{asked}: {said}");
        assert!(cell.over(), "{asked}");
        let again = hear(&mut cell, "echo still here").unwrap_err();
        assert!(again.contains("the listener has ended"), "{again}");
        drop(cell);
        std::fs::remove_dir_all(models).unwrap();
    }
}

/// The same for one that speaks.
fn speaker(cell_id: &str) -> Option<(SpeakerCell, PathBuf)> {
    let (launcher, models) = launcher(cell_id)?;
    let mut cell = launcher.speak(cell_id, "harper").unwrap();
    assert_eq!(cell.ready(Duration::from_secs(30)), Ok(true));
    Some((cell, models))
}

/// What `cell` says next: the stand-in's sound is text.
fn said(cell: &mut SpeakerCell) -> String {
    match cell.next(Duration::from_secs(20)).unwrap().unwrap() {
        Spoken::Sound(sound) => String::from_utf8(sound).unwrap().trim_end().to_owned(),
        other @ (Spoken::Not(_) | Spoken::Said) => format!("{other:?}"),
    }
}

/// The cell that speaks is as shut in as the one that listens, with limits of
/// its own.
#[test]
fn it_speaks_and_sees_its_models_and_nothing_else() {
    let Some((mut cell, models)) = speaker("speech-speaks") else {
        return;
    };
    let listed = || {
        machine::cells()
            .into_iter()
            .find(|cell| cell.cell_id == "speech-speaks")
    };
    let shown = listed().unwrap();
    assert_eq!(shown.kind, CellKind::Speaking);
    assert_eq!(shown.limits.memory, Some(1_073_741_824));
    let processors = shown.limits.cpu_millis.unwrap() / 1000;
    cell.say("hello there").unwrap();
    cell.say("threads").unwrap();
    cell.say("sees").unwrap();
    cell.end().unwrap();
    for heard in [
        String::from("hello there"),
        String::from("threads came to 6"),
        format!(
            "args /agent speak /models harper {processors} env 0 models speaker-config.json \
             speaker-words.json speaker.gguf voice-harper.safetensors there 0 written 0"
        ),
        String::from("Said"),
    ] {
        assert_eq!(said(&mut cell), heard);
    }
    // Stopped, and nothing of it is heard, but the next answer is.
    cell.say("never heard").unwrap();
    cell.stop().unwrap();
    cell.say("next").unwrap();
    assert_eq!(said(&mut cell), "next");
    cell.say("socket").unwrap();
    let why = cell.next(Duration::from_secs(20)).unwrap_err();
    assert!(why.contains("the speaker ended"), "{why}");
    assert!(cell.over());
    drop(cell);
    assert_eq!(listed(), None, "listed once it's gone");
    std::fs::remove_dir_all(models).unwrap();
}
