//! Text as the voice model takes it: cut into pieces of words, each a number.
//!
//! The model's own file (`tokenizer.json`) lists the pieces, and how likely each
//! is. A word is cut the likeliest way. A character that's in no piece goes as its
//! bytes. The usual library for this does far more than one such file asks for,
//! and brings a regular expression engine to do it.

use std::collections::HashMap;

use serde::Deserialize;

/// Where a word starts, in the file's pieces.
const START: char = '\u{2581}';
/// How much less likely a character that's in no piece is than the least likely
/// piece there is.
const UNKNOWN: f64 = 10.0;

#[derive(Deserialize)]
struct File {
    model: Model,
}

#[derive(Deserialize)]
struct Model {
    #[serde(rename = "type")]
    kind: String,
    unk_id: u32,
    byte_fallback: bool,
    vocab: Vec<(String, f64)>,
}

/// The pieces, by their text.
pub struct Pieces {
    numbers: HashMap<String, (u32, f64)>,
    texts: Vec<String>,
    /// The longest piece, in characters.
    longest: usize,
    unknown: u32,
    /// How likely a character in no piece is taken to be.
    least: f64,
}

impl Pieces {
    /// The pieces in `json`, a `tokenizer.json`.
    ///
    /// # Errors
    ///
    /// When it isn't such a file, or cuts words another way.
    pub fn read(json: &[u8]) -> Result<Self, String> {
        let file: File = serde_json::from_slice(json).map_err(|error| error.to_string())?;
        let model = file.model;
        if model.kind != "Unigram" || !model.byte_fallback {
            return Err(format!("its pieces are {}, not known here", model.kind));
        }
        let least = model
            .vocab
            .iter()
            .map(|(_, score)| *score)
            .fold(f64::INFINITY, f64::min);
        let longest = model
            .vocab
            .iter()
            .map(|(text, _)| text.chars().count())
            .max();
        let mut numbers = HashMap::new();
        let mut texts = Vec::new();
        for (number, (text, score)) in (0_u32..).zip(model.vocab) {
            texts.push(text.clone());
            numbers.insert(text, (number, score));
        }
        Ok(Self {
            numbers,
            texts,
            longest: longest.ok_or("it has no pieces")?,
            unknown: model.unk_id,
            least: least - UNKNOWN,
        })
    }

    /// The numbers of `text`'s pieces.
    #[must_use]
    pub fn numbers(&self, text: &str) -> Vec<u32> {
        let mut numbers = Vec::new();
        for word in words(text) {
            self.cut(&word, &mut numbers);
        }
        numbers
    }

    /// The text `numbers` stand for. A character's bytes are the character
    /// again, and one whose bytes aren't all there is left out.
    #[must_use]
    pub fn text(&self, numbers: &[u32]) -> String {
        let (mut text, mut bytes) = (String::new(), Vec::new());
        for number in numbers {
            let place = usize::try_from(*number).ok();
            let piece = place.and_then(|place| self.texts.get(place));
            let piece = piece.map_or("", String::as_str);
            if let Some(byte) = byte(piece) {
                bytes.push(byte);
            } else {
                whole(&mut bytes, &mut text);
                text.push_str(piece);
            }
        }
        whole(&mut bytes, &mut text);
        text.replace(START, " ").trim_start().to_owned()
    }

    /// Adds the numbers of `word`'s likeliest pieces to `numbers`.
    fn cut(&self, word: &str, numbers: &mut Vec<u32>) {
        // For each place between characters: how likely the best way there is,
        // and where its last piece starts.
        let ends: Vec<usize> = word
            .char_indices()
            .map(|(at, _)| at)
            .chain([word.len()])
            .collect();
        let mut best: Vec<Option<(f64, usize)>> = vec![None; ends.len()];
        if let Some(first) = best.first_mut() {
            *first = Some((0.0, 0));
        }
        for (from, start) in ends.iter().enumerate() {
            let Some((so_far, _)) = best.get(from).copied().flatten() else {
                continue;
            };
            for (to, end) in ends.iter().enumerate().skip(from + 1).take(self.longest) {
                let known = word
                    .get(*start..*end)
                    .and_then(|piece| self.numbers.get(piece));
                let score = match known {
                    Some((_, score)) => so_far + score,
                    // Every place is reached: one character always can be.
                    None if to == from + 1 => so_far + self.least,
                    None => continue,
                };
                if let Some(there) = best.get_mut(to)
                    && there.is_none_or(|(least, _)| score > least)
                {
                    *there = Some((score, from));
                }
            }
        }
        // Back from the end, then the right way round.
        let mut cuts = Vec::new();
        let mut at = ends.len().saturating_sub(1);
        while at > 0 {
            let Some((_, from)) = best.get(at).copied().flatten() else {
                return;
            };
            cuts.push((from, at));
            at = from;
        }
        for (from, to) in cuts.into_iter().rev() {
            let piece = ends
                .get(from)
                .zip(ends.get(to))
                .and_then(|(start, end)| word.get(*start..*end))
                .unwrap_or_default();
            match self.numbers.get(piece) {
                Some((number, _)) => numbers.push(*number),
                None => numbers.extend(piece.bytes().map(|byte| {
                    let name = format!("<0x{byte:02X}>");
                    self.numbers
                        .get(&name)
                        .map_or(self.unknown, |(number, _)| *number)
                })),
            }
        }
    }
}

#[cfg(test)]
#[path = "pieces_tests.rs"]
mod tests;

/// The byte a piece such as `<0xC3>` stands for.
fn byte(piece: &str) -> Option<u8> {
    let hex = piece.strip_prefix("<0x")?.strip_suffix('>')?;
    u8::from_str_radix(hex, 16).ok()
}

/// Moves the characters `bytes` are to `text`. Bytes of none are dropped.
fn whole(bytes: &mut Vec<u8>, text: &mut String) {
    text.extend(bytes.utf8_chunks().map(|some| some.valid()));
    bytes.clear();
}

/// `text`'s words, each with the mark of a start before it. One space more is a
/// word of its own: a start with nothing after it.
fn words(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut words: Vec<String> = Vec::new();
    for each in std::iter::once(START).chain(text.chars()) {
        let each = if each == ' ' { START } else { each };
        match words.last_mut() {
            Some(word) if each != START => word.push(each),
            _ => words.push(String::from(each)),
        }
    }
    words
}
