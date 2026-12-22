//! The speaker: a sentence said aloud, by the Phonon model and one of its
//! voices.
//!
//! The sound comes as it's made, some of it long before the sentence is done:
//! a call waits on the first of it.

use std::path::Path;

use ptts::checkpoint::read_config;
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, Synth, SynthBuilder};

use crate::pieces::Pieces;

/// Samples in a second of what's said.
pub const RATE: u32 = 24_000;

/// The model and a voice, read and ready.
pub struct Speaker(Synth);

impl Speaker {
    /// Reads the model and the voice `voice` in `dir`, to work on `threads`
    /// threads. The number of them is the whole process's, and stays what it's
    /// first made.
    ///
    /// # Errors
    ///
    /// Which file couldn't be read, or isn't the model's.
    pub fn open(dir: &Path, voice: &str, threads: usize) -> Result<Self, String> {
        xn::set_num_threads(threads);
        let words = dir.join("speaker-words.json");
        let words = std::fs::read(&words)
            .map_err(|error| error.to_string())
            .and_then(|json| Pieces::read(&json))
            .map_err(|error| format!("{}: {error}", words.display()))?;
        let failed = |error: ptts::Error| error.to_string();
        let config = read_config(dir.join("speaker-config.json")).map_err(failed)?;
        let speaker = SynthBuilder::new(config, dir.join("speaker.gguf"), Lang::En)
            .tokenizer(Box::new(words))
            .device(DeviceKind::Cpu)
            .quant(Quant::Q80)
            .add_voice(voice, dir.join(format!("voice-{voice}.safetensors")))
            .voice(voice)
            .build()
            .map_err(failed)?;
        if speaker.sample_rate() != RATE {
            return Err(format!(
                "the model speaks at {} samples a second, not {RATE}",
                speaker.sample_rate()
            ));
        }
        let speaker = Self(speaker);
        // The first it says takes half a second longer to start, so that's
        // this, which nobody hears.
        speaker.say("Hello.", |_| Ok(()))?;
        Ok(speaker)
    }

    /// Says `sentence`, handing its sound to `each` as it's made: samples from
    /// -1 to 1. It stops where `each` fails.
    ///
    /// # Errors
    ///
    /// What the engine says, or `each`.
    pub fn say(
        &self,
        sentence: &str,
        mut each: impl FnMut(&[f32]) -> Result<(), String>,
    ) -> Result<(), String> {
        let sound = self.0.stream(sentence).map_err(|error| error.to_string())?;
        for piece in sound {
            each(&piece.map_err(|error| error.to_string())?)?;
        }
        Ok(())
    }
}

impl ptts::Tokenizer for Pieces {
    fn encode(&self, text: &str) -> xn::Result<Vec<u32>> {
        Ok(self.numbers(text))
    }

    fn decode(&self, numbers: &[u32]) -> xn::Result<String> {
        Ok(self.text(numbers))
    }
}
