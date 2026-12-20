//! The listener: the words in a recording, by the Parakeet Ultra model
//! (`hatchling-broker`'s `speech_files.rs` pins its files).

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, bail, ensure};
use tract_linalg::multithread::{Executor, set_default_executor};
use tract_onnx::onnx;
use tract_onnx::prelude::*;

use crate::sound::{BANDS, Bands, HOP, pause_before};

/// The most frames looked at together: five seconds. It's one length for every
/// piece, since the engine misreads a step of the model when it's left open.
const FRAMES: usize = 500;
/// Frames the model's first half makes one of.
const SHRUNK: usize = 8;
/// Numbers it says each of those with.
const WIDE: usize = 1024;
/// The decoder's memory of what came before: layers, then width.
const MEMORY: [usize; 3] = [2, 1, 640];
/// The most words, or parts of one, heard in one moment: past it the decoder
/// is made to go on, so one that never would can't hold a call for ever.
const AT_ONCE: usize = 10;
/// How far it may go on at once: from 0 moments to 4.
const SKIPS: usize = 5;
/// How a part of a word that starts one is marked in the list.
const START: char = '\u{2581}';

type Model = Arc<TypedRunnableModel>;

/// The model, read and ready.
pub struct Listener {
    encoder: Model,
    decoder: Model,
    /// The parts of words, by number. The number after the last is "nothing".
    parts: Vec<String>,
    bands: Bands,
}

impl Listener {
    /// Reads the model's files in `dir` and makes them ready, to work with
    /// `threads` at once.
    ///
    /// # Errors
    ///
    /// Which file couldn't be read, or isn't the model's.
    pub fn open(dir: &Path, threads: usize) -> TractResult<Self> {
        if threads > 1 {
            set_default_executor(Executor::multithread(threads));
        }
        let parts = parts(&read(&dir.join("listener-words.txt"))?)?;
        let model = |name: &str| {
            onnx()
                .with_ignore_output_shapes(true)
                .with_ignore_value_info(true)
                .model_for_path(dir.join(name))
                .with_context(|| String::from(name))
        };
        let encoder = model("listener-encoder.onnx")?
            .with_input_fact(0, f32::fact([1, BANDS, FRAMES]).into())?
            .with_input_fact(1, i64::fact([1]).into())?
            .into_optimized()?
            .into_runnable()?;
        let decoder = model("listener-decoder.onnx")?
            .with_input_fact(0, f32::fact([1, WIDE, 1]).into())?
            .with_input_fact(1, i32::fact([1, 1]).into())?
            .with_input_fact(2, i32::fact([1]).into())?
            .with_input_fact(3, f32::fact(MEMORY).into())?
            .with_input_fact(4, f32::fact(MEMORY).into())?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self {
            encoder,
            decoder,
            parts,
            bands: Bands::default(),
        })
    }

    /// The words in `sound`, [`crate::sound::RATE`] samples a second from -1
    /// to 1: empty when there are none. Longer than the model takes at once, it's heard a
    /// piece at a time, cut at its pauses.
    ///
    /// # Errors
    ///
    /// What the engine says of a step it can't do.
    pub fn words(&self, sound: &[f32]) -> TractResult<String> {
        let mut said = Vec::new();
        for piece in pieces(sound) {
            let words = self.piece(piece)?;
            if !words.is_empty() {
                said.push(words);
            }
        }
        Ok(said.join(" "))
    }

    /// The words in one `piece`, no longer than [`FRAMES`].
    fn piece(&self, piece: &[f32]) -> TractResult<String> {
        let (bands, frames) = self.bands.of(piece);
        if frames == 0 {
            return Ok(String::new());
        }
        ensure!(frames <= FRAMES, "a piece of {frames} frames is too long");
        let mut whole = Vec::with_capacity(BANDS * FRAMES);
        for band in bands.chunks(frames) {
            whole.extend_from_slice(band);
            whole.resize(whole.len() + FRAMES - frames, 0.0);
        }
        let whole = Tensor::from_shape(&[1, BANDS, FRAMES], &whole)?;
        let count = tensor1(&[i64::try_from(frames)?]);
        let seen = self.encoder.run(tvec!(whole.into(), count.into()))?;
        let seen = output(&seen, 0)?;
        let seen = seen.to_plain_array_view::<f32>()?;
        let [1, WIDE, moments] = *seen.shape() else {
            bail!("the first half gave {:?}", seen.shape());
        };

        let nothing = self.parts.len();
        let mut last = nothing;
        let mut memory: [TValue; 2] = [
            Tensor::zero::<f32>(&MEMORY)?.into(),
            Tensor::zero::<f32>(&MEMORY)?.into(),
        ];
        let heard = greedy(moments.min(frames.div_ceil(SHRUNK)), nothing, |moment| {
            let now: Vec<f32> = (0..WIDE)
                .filter_map(|i| seen.get([0, i, moment].as_slice()).copied())
                .collect();
            let now = Tensor::from_shape(&[1, WIDE, 1], &now)?;
            let [one, two] = memory.clone();
            let out = self.decoder.run(tvec!(
                now.into(),
                tensor2(&[[i32::try_from(last)?]]).into(),
                tensor1(&[1i32]).into(),
                one,
                two
            ))?;
            let scores = output(&out, 0)?;
            let scores: Vec<f32> = scores
                .to_plain_array_view::<f32>()?
                .iter()
                .copied()
                .collect();
            let (part, skip) = chosen(&scores, nothing)?;
            if part != nothing {
                last = part;
                memory = [output(&out, 2)?.clone(), output(&out, 3)?.clone()];
            }
            Ok((part, skip))
        })?;
        Ok(joined(&self.parts, &heard))
    }
}

/// `sound` in pieces the model can take, cut at its pauses.
fn pieces(mut sound: &[f32]) -> impl Iterator<Item = &[f32]> {
    let most = FRAMES * HOP;
    std::iter::from_fn(move || {
        if sound.is_empty() {
            return None;
        }
        let at = if sound.len() > most {
            pause_before(sound, most)
        } else {
            sound.len()
        };
        let (piece, rest) = sound.split_at_checked(at)?;
        sound = rest;
        Some(piece)
    })
}

/// Goes through `moments`, taking the likeliest part each time `step` is asked
/// about one: it answers with a part, or `nothing`, and how many moments to go
/// on by.
fn greedy(
    moments: usize,
    nothing: usize,
    mut step: impl FnMut(usize) -> TractResult<(usize, usize)>,
) -> TractResult<Vec<usize>> {
    let (mut heard, mut moment, mut here) = (Vec::new(), 0, 0);
    while moment < moments {
        let (part, mut skip) = step(moment)?;
        if part == nothing {
            skip = skip.max(1);
        } else {
            heard.push(part);
            here += 1;
            if here >= AT_ONCE {
                skip = skip.max(1);
            }
        }
        if skip > 0 {
            here = 0;
        }
        moment += skip;
    }
    Ok(heard)
}

/// The part `scores` has as likeliest, and how many moments to go on by: they
/// have one for each part, for `nothing`, and for each of [`SKIPS`]. A list of
/// another length would be read as other words, so it's refused.
fn chosen(scores: &[f32], nothing: usize) -> TractResult<(usize, usize)> {
    ensure!(
        scores.len() == nothing + 1 + SKIPS,
        "{} scores for {nothing} parts",
        scores.len()
    );
    let (parts, skips) = scores.split_at(nothing + 1);
    Ok((best(parts)?, best(skips)?))
}

/// Which of `scores` is the highest; the first, if several are. Scores that
/// aren't numbers are an error: they'd pass for a quiet room.
fn best(scores: &[f32]) -> TractResult<usize> {
    ensure!(
        scores.iter().all(|score| score.is_finite()),
        "a score isn't a number"
    );
    let mut top = (0, f32::NEG_INFINITY);
    for (i, score) in scores.iter().enumerate() {
        if *score > top.1 {
            top = (i, *score);
        }
    }
    Ok(top.0)
}

/// The list of parts: a line each, the part and its number, in order.
fn parts(list: &str) -> TractResult<Vec<String>> {
    let mut parts = Vec::new();
    for line in list.lines() {
        let read = line
            .rsplit_once(' ')
            .filter(|(_, number)| number.parse() == Ok(parts.len()));
        let Some((part, _)) = read else {
            bail!(
                "line {} of the words isn't a part and its number",
                parts.len() + 1
            );
        };
        parts.push(String::from(part));
    }
    // The last is how the list writes "nothing".
    ensure!(
        parts.pop().as_deref() == Some("<blk>"),
        "the words don't end with <blk>"
    );
    Ok(parts)
}

/// The parts `heard`, as words. The model's own marks, as `<unk>`, aren't said.
fn joined(parts: &[String], heard: &[usize]) -> String {
    let all: String = heard
        .iter()
        .filter_map(|part| parts.get(*part))
        .map(String::as_str)
        .filter(|part| !(part.len() > 1 && part.starts_with('<') && part.ends_with('>')))
        .collect();
    String::from(all.replace(START, " ").trim())
}

/// The text of the file at `path`.
fn read(path: &Path) -> TractResult<String> {
    std::fs::read_to_string(path).with_context(|| path.display().to_string())
}

/// The output numbered `i`.
fn output(all: &TVec<TValue>, i: usize) -> TractResult<&TValue> {
    all.get(i).with_context(|| format!("no output {i}"))
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
