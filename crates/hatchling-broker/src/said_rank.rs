//! Which of the owner's earlier messages a search finds (WO-081).
//!
//! Plain words, nothing else: no model, no index, no file. It's handed the
//! messages and the words, and says which match and where.
//!
//! - **By passage.** A message is ranked by its best passage: two
//!   neighbouring sentences of one paragraph. A fact said in passing stands
//!   in one sentence of many, and a long message's other words would hide
//!   it.
//! - **By the words that are there,** weighed by how rare each is among the
//!   passages (BM25, a word's presence only, as memory's own search ranks).
//!   Common words and word endings don't count; two letters and a number do
//!   (`TV`, `42`).
//! - **A script written without spaces** has no words to tell apart, so
//!   it's matched by each two characters that stand together.
//! - **The newer one too.** For each of the best [`FOLLOWED`], the newest
//!   message of the owner's own that has the rarest word it matched comes
//!   along, right behind it, and the older says which it is: what they said
//!   first may have changed since, so it's never given without.
//!
//! A year of messages is read in [`LOTS`], beside each other: the owner
//! waits for the answer.

use std::ops::Range;

/// The most messages found by rank.
pub const BEST: usize = 6;

/// How many of the best bring the newest message on the same thing.
pub const FOLLOWED: usize = 2;

/// The most words of a search that count, the first ones.
pub const MOST_WORDS: usize = 32;

/// The fewest characters a word has to count, but a number, and the fewest
/// an ending leaves.
const LEAST_CHARS: usize = 2;
const LEAST_LEFT: usize = 3;

/// The words of two letters that count for nothing: any message has some.
/// The longer ones are memory's.
const SHORT: [&str; 34] = [
    "am", "an", "as", "at", "be", "by", "do", "go", "he", "hi", "if", "in", "is", "it", "ll", "me",
    "mr", "ms", "my", "no", "of", "oh", "ok", "on", "or", "re", "so", "to", "uh", "um", "up", "us",
    "ve", "we",
];

/// The most lots the messages are read in at once.
const LOTS: usize = 4;

/// The fewest messages worth a lot of their own.
const LEAST_LOT: usize = 1024;

/// The endings taken off a word, the first that fits.
const ENDINGS: [&str; 7] = ["ing", "ers", "ies", "es", "s", "ed", "er"];

/// A message to search.
#[derive(Clone, Copy)]
pub struct Said<'t> {
    /// What it says.
    pub text: &'t str,
    /// Whether it's the owner's own words, as far as that can be told.
    pub own: bool,
}

impl std::fmt::Debug for Said<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Said")
            .field("bytes", &self.text.len())
            .field("own", &self.own)
            .finish()
    }
}

/// A message found: its place in what was searched, and the passage that
/// matched, in bytes of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Its place among the messages searched.
    pub at: usize,
    /// The passage.
    pub passage: Range<usize>,
    /// The place of the newest message on the same thing, when that's
    /// another, found with it: this one may no longer hold.
    pub newer: Option<usize>,
}

/// A word, as it's compared: a hash of its letters, lowercase, without its
/// ending.
type Word = u64;

/// The hash of `letters`, eight at a time: a year of messages has millions
/// of words. It only has to tell apart the words of one search's messages;
/// two that fell together would rank a message wrongly, and no more.
fn hashed(letters: &str) -> Word {
    let mix =
        |hash: Word, part: u64| (hash.rotate_left(5) ^ part).wrapping_mul(0x517c_c1b7_2722_0a95);
    let mut eights = letters.as_bytes().chunks_exact(8);
    let mut hash = 0;
    for eight in &mut eights {
        hash = mix(
            hash,
            <[u8; 8]>::try_from(eight).map_or(0, u64::from_le_bytes),
        );
    }
    let rest = eights
        .remainder()
        .iter()
        .fold(1, |rest, byte| (rest << 8) | u64::from(*byte));
    hash = mix(hash, rest);
    hash ^ (hash >> 32)
}

/// `word` without its ending, and then without a last `e`, when at least
/// [`LEAST_LEFT`] characters are left: `invoices` and `invoice` are one
/// word.
pub(crate) fn without_ending(word: &str) -> &str {
    let shorter = |left: &str| left.chars().nth(LEAST_LEFT - 1).is_some();
    // The last letter of each ending.
    let left = if word.ends_with(['s', 'd', 'g', 'r']) {
        ENDINGS
            .iter()
            .find_map(|ending| word.strip_suffix(ending).filter(|left| shorter(left)))
            .unwrap_or(word)
    } else {
        word
    };
    left.strip_suffix('e')
        .filter(|left| shorter(left))
        .unwrap_or(left)
}

/// Whether `c` is of a script written without spaces between its words:
/// Chinese, Japanese, Thai, Lao, Khmer or Burmese.
const fn unspaced(c: char) -> bool {
    matches!(c,
        '\u{0e00}'..='\u{0eff}'
        | '\u{1000}'..='\u{109f}'
        | '\u{1780}'..='\u{17ff}'
        | '\u{3005}'..='\u{3007}'
        | '\u{3041}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff9f}'
        | '\u{20000}'..='\u{3ffff}')
}

/// Reads words out of texts, its buffer used again for each.
struct Reader {
    word: String,
    common: Vec<Word>,
    /// The most letters a common word has.
    longest: usize,
}

impl Reader {
    fn new() -> Self {
        let common = SHORT
            .iter()
            .chain(&hatchling_memory::recall_index::STOP_WORDS);
        Self {
            word: String::new(),
            common: common.clone().map(|word| hashed(word)).collect(),
            longest: common.map(|word| word.len()).max().unwrap_or(0),
        }
    }

    /// Whether the word read, of `chars` characters, counts: it's long
    /// enough or a number, and isn't one that counts for nothing.
    fn counts(&self, chars: usize) -> bool {
        (chars >= LEAST_CHARS || self.word.bytes().all(|byte| byte.is_ascii_digit()))
            && (self.word.len() > self.longest || !self.common.contains(&hashed(&self.word)))
    }

    /// Whether the word read, of `chars` characters, counts for how long its
    /// passage is: not a short one. A time or a date would make a passage
    /// say less of the rest it says.
    const fn is_long(chars: usize) -> bool {
        chars > LEAST_CHARS
    }

    /// Gives `each` every word of `text` that counts, in order, where it
    /// starts, and whether it counts for the length ([`Self::is_long`]). Of
    /// a script without spaces, each two characters are one: a lone one says
    /// too little to look for.
    fn words(&mut self, text: &str, mut each: impl FnMut(Word, usize, bool)) {
        if text.is_ascii() {
            self.ascii_words(text, each);
            return;
        }
        let (mut chars, mut from) = (0_usize, 0);
        let mut last: Option<(usize, char)> = None;
        self.word.clear();
        for (at, c) in text
            .char_indices()
            .chain(std::iter::once((text.len(), ' ')))
        {
            let pairs = unspaced(c);
            if chars > 0 && (pairs || !c.is_alphanumeric()) {
                if self.counts(chars) {
                    let long = Self::is_long(chars);
                    each(hashed(without_ending(&self.word)), from, long);
                }
                chars = 0;
                self.word.clear();
            }
            if pairs {
                if let Some((first, before)) = last {
                    self.word.extend([before, c]);
                    each(hashed(&self.word), first, true);
                    self.word.clear();
                }
                last = Some((at, c));
                continue;
            }
            last = None;
            if c.is_alphanumeric() {
                if chars == 0 {
                    from = at;
                }
                chars += 1;
                if c.is_ascii() {
                    self.word.push(c.to_ascii_lowercase());
                } else {
                    self.word.extend(c.to_lowercase());
                }
            }
        }
    }

    /// [`Self::words`] of a text in plain ASCII, as most are: the same,
    /// several times as fast.
    fn ascii_words(&mut self, text: &str, mut each: impl FnMut(Word, usize, bool)) {
        let mut from = 0;
        let letters = text.as_bytes().split(|byte| !byte.is_ascii_alphanumeric());
        for word in letters.map(<[u8]>::len) {
            let at = from;
            from += word + 1;
            if word == 0 {
                continue;
            }
            self.word.clear();
            self.word
                .push_str(text.get(at..at + word).unwrap_or_default());
            self.word.make_ascii_lowercase();
            if self.counts(word) {
                let long = Self::is_long(word);
                each(hashed(without_ending(&self.word)), at, long);
            }
        }
    }

    /// The words of `query` that count, each once, the first
    /// [`MOST_WORDS`].
    fn asked(&mut self, query: &str) -> Vec<Word> {
        let mut asked = Vec::new();
        self.words(query, |word, _, _| {
            if asked.len() < MOST_WORDS && !asked.contains(&word) {
                asked.push(word);
            }
        });
        asked
    }
}

/// A sentence of a text, and which paragraph it's in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sentence {
    range: Range<usize>,
    paragraph: usize,
}

/// Whether `query` has a word to look for: without one, that nothing is
/// found says nothing.
#[must_use]
pub fn askable(query: &str) -> bool {
    !Reader::new().asked(query).is_empty()
}

/// The passages of `text`: each two neighbouring sentences of a paragraph,
/// or the one it has.
pub(crate) fn passages(text: &str) -> Vec<&str> {
    let sentences = sentences(text);
    let alone = alone(&sentences);
    let mut passages = Vec::new();
    for (at, sentence) in sentences.iter().enumerate() {
        let next = sentences
            .get(at + 1)
            .filter(|next| next.paragraph == sentence.paragraph);
        if let Some(next) = next {
            passages.extend(text.get(sentence.range.start..next.range.end));
        } else if alone.contains(&at) {
            passages.extend(text.get(sentence.range.clone()));
        }
    }
    passages
}

/// The places of the sentences of `sentences` that are all of their
/// paragraph.
fn alone(sentences: &[Sentence]) -> Vec<usize> {
    let of = |at: Option<usize>| {
        at.and_then(|at| sentences.get(at))
            .map(|sentence| sentence.paragraph)
    };
    (0..sentences.len())
        .filter(|&at| of(Some(at)) != of(at.checked_sub(1)) && of(Some(at)) != of(Some(at + 1)))
        .collect()
}

/// The sentences of `text`: one ends at a full stop, a question or an
/// exclamation mark or a colon with space after it, at one of the marks
/// written without a space after it, and with its paragraph, at an empty
/// line.
fn sentences(text: &str) -> Vec<Sentence> {
    if text.is_ascii() {
        let bytes = text.bytes().map(char::from).enumerate();
        return sentences_of(text, bytes);
    }
    sentences_of(text, text.char_indices())
}

/// [`sentences`], `text`'s characters given with where each starts.
fn sentences_of(text: &str, chars: impl Iterator<Item = (usize, char)>) -> Vec<Sentence> {
    let mut found = Vec::new();
    let mut paragraph = 0;
    let mut from = 0;
    let mut space: Option<(usize, usize)> = None;
    let mut before = ' ';
    for (at, c) in chars {
        if c.is_whitespace() {
            let (_, lines) = space.get_or_insert((at, 0));
            *lines += usize::from(c == '\n');
            continue;
        }
        if let Some((began, lines)) = space.take() {
            if lines >= 2 || matches!(before, '.' | '!' | '?' | ':') {
                if from < began {
                    found.push(Sentence {
                        range: from..began,
                        paragraph,
                    });
                }
                from = at;
                paragraph += usize::from(lines >= 2);
            }
        } else if matches!(before, '\u{3002}' | '\u{ff01}' | '\u{ff1f}' | '\u{ff61}') {
            found.push(Sentence {
                range: from..at,
                paragraph,
            });
            from = at;
        }
        before = c;
    }
    let end = space.map_or(text.len(), |(began, _)| began);
    if from < end {
        found.push(Sentence {
            range: from..end,
            paragraph,
        });
    }
    found
}

/// A passage that has a word that was asked for.
#[derive(PartialEq, Eq)]
struct Passage {
    at: usize,
    range: Range<usize>,
    /// Which of the words asked it has, a bit each.
    has: u32,
    /// How many different words it has that count for its length.
    words: u32,
}

/// What a sentence has: its different words that count for its length, and
/// which of all its words were asked.
#[derive(Default)]
struct Has {
    words: Vec<Word>,
    asked: u32,
}

/// How many words the sorted `more` has that the sorted `words` hasn't.
fn new_in(more: &[Word], words: &[Word]) -> usize {
    let mut words = words.iter().peekable();
    more.iter()
        .filter(|word| {
            while words.next_if(|had| had < word).is_some() {}
            words.peek() != Some(word)
        })
        .count()
}

/// Every passage read, counted, and those with a word asked for kept.
#[derive(PartialEq, Eq)]
struct Passages {
    asked: Vec<Word>,
    /// A bit for each word asked, by its hash's last six: one not set, a
    /// word isn't among them.
    maybe: u64,
    /// How many passages have each word asked.
    with: Vec<u32>,
    all: u32,
    words: u64,
    matched: Vec<Passage>,
}

impl Passages {
    /// None read yet, `asked` being asked for.
    fn of(asked: &[Word]) -> Self {
        Self {
            asked: asked.to_vec(),
            maybe: asked
                .iter()
                .fold(0, |maybe, word| maybe | (1 << (word & 63))),
            with: vec![0; asked.len()],
            all: 0,
            words: 0,
            matched: Vec::new(),
        }
    }

    /// Those of `messages`, `lot` of them read beside the next, with `asked`
    /// asked for: the same whatever `lot` is.
    fn in_lots(messages: &[Said<'_>], asked: &[Word], lot: usize) -> Self {
        let lot = lot.max(1);
        let read = |first: usize, messages: &[Said<'_>]| {
            let (mut reader, mut passages) = (Reader::new(), Self::of(asked));
            for (at, said) in messages.iter().enumerate() {
                passages.read(&mut reader, first + at, said.text);
            }
            passages
        };
        let read = &read;
        std::thread::scope(|scope| {
            let lots: Vec<_> = messages
                .chunks(lot)
                .enumerate()
                .map(|(nth, messages)| {
                    let reads = move || read(nth * lot, messages);
                    // One that can't have a thread is read here.
                    std::thread::Builder::new()
                        .spawn_scoped(scope, reads)
                        .map_err(|_| reads())
                })
                .collect();
            let mut all = Self::of(asked);
            for lot in lots {
                all.add(match lot {
                    Ok(reading) => reading
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                    Err(read) => read,
                });
            }
            all
        })
    }

    /// Adds those of `later`, the messages after.
    fn add(&mut self, mut later: Self) {
        for (with, more) in self.with.iter_mut().zip(&later.with) {
            *with += more;
        }
        self.all = self.all.saturating_add(later.all);
        self.words = self.words.saturating_add(later.words);
        self.matched.append(&mut later.matched);
    }

    fn note(&mut self, at: usize, range: Range<usize>, has: u32, words: u32) {
        if words == 0 && has == 0 {
            return;
        }
        self.all = self.all.saturating_add(1);
        self.words = self.words.saturating_add(u64::from(words));
        if has == 0 {
            return;
        }
        for (bit, with) in self.with.iter_mut().enumerate() {
            *with += (has >> bit) & 1;
        }
        self.matched.push(Passage {
            at,
            range,
            has,
            words,
        });
    }

    /// Reads the message at `at`: each two neighbouring sentences of a
    /// paragraph, or the one it has.
    fn read(&mut self, reader: &mut Reader, at: usize, text: &str) {
        let sentences = sentences(text);
        let read: Vec<Has> = sentences
            .iter()
            .map(|sentence| {
                let mut has = Has::default();
                reader.words(
                    text.get(sentence.range.clone()).unwrap_or_default(),
                    |word, _, long| {
                        if long {
                            has.words.push(word);
                        }
                        if (self.maybe >> (word & 63)) & 1 == 1 {
                            if let Some(bit) = self.asked.iter().position(|asked| *asked == word) {
                                has.asked |= 1 << bit;
                            }
                        }
                    },
                );
                has.words.sort_unstable();
                has.words.dedup();
                has
            })
            .collect();
        let alone = alone(&sentences);
        for (index, (sentence, has)) in sentences.iter().zip(&read).enumerate() {
            if alone.binary_search(&index).is_ok() {
                self.note(
                    at,
                    sentence.range.clone(),
                    has.asked,
                    count(has.words.len()),
                );
            }
            let next = sentences.get(index + 1).zip(read.get(index + 1));
            if let Some((after, more)) =
                next.filter(|(after, _)| after.paragraph == sentence.paragraph)
            {
                let new = new_in(&more.words, &has.words);
                self.note(
                    at,
                    sentence.range.start..after.range.end,
                    has.asked | more.asked,
                    count(has.words.len() + new),
                );
            }
        }
    }

    /// What each word asked weighs: the rarer, the more; nothing for one no
    /// passage has.
    fn weights(&self) -> Vec<f64> {
        let all = f64::from(self.all);
        self.with
            .iter()
            .map(|&with| {
                if with == 0 {
                    return 0.0;
                }
                let with = f64::from(with);
                ((all - with + 0.5) / (with + 0.5)).ln_1p()
            })
            .collect()
    }
}

/// `many` as a count that's weighed.
fn count(many: usize) -> u32 {
    u32::try_from(many).unwrap_or(u32::MAX)
}

/// A message as it's ranked: its best passage's score, that passage, and
/// which of the words asked any of it has.
struct Ranked {
    at: usize,
    score: f64,
    passage: Range<usize>,
    has: u32,
}

/// The messages of `passages`, in their order, each scored by its best
/// passage, the first of those as good. `weights` is what each word asked
/// weighs.
fn ranked(passages: Passages, weights: &[f64]) -> Vec<Ranked> {
    let usual = f64::from(u32::try_from(passages.words).unwrap_or(u32::MAX))
        / f64::from(passages.all.max(1));
    let mut ranked: Vec<Ranked> = Vec::new();
    for passage in passages.matched {
        let long = 0.75f64.mul_add(f64::from(passage.words) / usual.max(1.0), 0.25);
        let score: f64 = bits(passage.has)
            .filter_map(|bit| weights.get(bit))
            .map(|weight| weight / 1.2f64.mul_add(long, 1.0))
            .sum();
        match ranked.last_mut().filter(|last| last.at == passage.at) {
            Some(last) => {
                last.has |= passage.has;
                if score > last.score {
                    last.score = score;
                    last.passage = passage.range;
                }
            }
            None => ranked.push(Ranked {
                at: passage.at,
                score,
                passage: passage.range,
                has: passage.has,
            }),
        }
    }
    ranked
}

/// Which bits of `has` are set, the lowest first.
fn bits(has: u32) -> impl Iterator<Item = usize> {
    (0..MOST_WORDS).filter(move |bit| (has >> bit) & 1 == 1)
}

/// Of `messages`, the oldest first, those `query` finds: at most [`BEST`]
/// by rank, the best first, and at most [`FOLLOWED`] newer ones, each right
/// behind the one it's newer than.
#[must_use]
pub fn find(messages: &[Said<'_>], query: &str) -> Vec<Hit> {
    let lots = std::thread::available_parallelism().map_or(1, |many| many.get().min(LOTS));
    let lot = messages.len().div_ceil(lots).max(LEAST_LOT);
    let asked = Reader::new().asked(query);
    if asked.is_empty() {
        return Vec::new();
    }
    let passages = Passages::in_lots(messages, &asked, lot);
    let weights = passages.weights();
    let mut ranked = ranked(passages, &weights);
    // The newest first where two score the same.
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.at.cmp(&a.at)));
    let mut found: Vec<Hit> = Vec::with_capacity(BEST + FOLLOWED);
    let hit = |ranked: &Ranked, newer| Hit {
        at: ranked.at,
        passage: ranked.passage.clone(),
        newer,
    };
    for (nth, best) in ranked.iter().take(BEST).enumerate() {
        let mut rarest = None;
        for bit in bits(best.has).filter(|_| nth < FOLLOWED) {
            let weight = weights.get(bit).copied().unwrap_or_default();
            if rarest.is_none_or(|(_, most)| weight > most) {
                rarest = Some((bit, weight));
            }
        }
        let newest = rarest.and_then(|(bit, _)| {
            ranked
                .iter()
                .filter(|other| (other.has >> bit) & 1 == 1)
                .filter(|other| messages.get(other.at).is_some_and(|said| said.own))
                .max_by_key(|other| other.at)
        });
        let newer = newest
            .map(|newest| newest.at)
            .filter(|newest| *newest > best.at);
        // It may have come already, as the newer of the one before: then
        // it's the last found, and its own newer one comes right behind too.
        let place = found.iter().position(|had| had.at == best.at);
        if let Some(had) = place.and_then(|place| found.get_mut(place)) {
            had.newer = newer;
        } else {
            found.push(hit(best, newer));
        }
        if let Some(newest) = newest.filter(|new| found.iter().all(|had| had.at != new.at)) {
            found.push(hit(newest, None));
        }
    }
    found
}

/// What stands for the rest of a message that's given in part.
pub const REST: char = '\u{2026}';

/// The passage `passage` of `text` to show, with the sentences around it as
/// far as `most` bytes hold them.
///
/// An ellipsis stands at each end the message goes on at. A passage longer
/// than that is cut to where a word of `query` first stands in it.
#[must_use]
pub fn excerpt(text: &str, passage: &Range<usize>, query: &str, most: usize) -> String {
    let room = most.saturating_sub(2 * REST.len_utf8());
    let range = if passage.len() > room {
        cut(text, passage, query, room)
    } else {
        widened(text, passage, room)
    };
    let mut shown = String::with_capacity(most);
    if !text
        .get(..range.start)
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        shown.push(REST);
    }
    shown.push_str(text.get(range.clone()).unwrap_or_default().trim());
    if !text.get(range.end..).unwrap_or_default().trim().is_empty() {
        shown.push(REST);
    }
    shown
}

/// `passage` with the sentence after it, then the one before, and so on,
/// while it's at most `room` bytes.
fn widened(text: &str, passage: &Range<usize>, room: usize) -> Range<usize> {
    let sentences = sentences(text);
    let mut range = passage.clone();
    // One sentence more each time.
    for _ in &sentences {
        let after = sentences
            .iter()
            .find(|sentence| sentence.range.start >= range.end)
            .map(|sentence| range.start..sentence.range.end);
        let before = sentences
            .iter()
            .rfind(|sentence| sentence.range.end <= range.start)
            .map(|sentence| sentence.range.start..range.end);
        let fits = |wider: &Range<usize>| wider.len() <= room;
        let Some(wider) = after.filter(fits).or_else(|| before.filter(fits)) else {
            break;
        };
        range = wider;
    }
    range
}

/// At most `room` bytes of `passage`, from a little before the first word
/// of `query` in it.
fn cut(text: &str, passage: &Range<usize>, query: &str, room: usize) -> Range<usize> {
    let mut reader = Reader::new();
    let asked = reader.asked(query);
    let within = text.get(passage.clone()).unwrap_or_default();
    let mut found = None;
    reader.words(within, |word, at, _| {
        if found.is_none() && asked.contains(&word) {
            found = Some(at);
        }
    });
    let first = found.unwrap_or_default();
    let latest = passage.end.saturating_sub(room).max(passage.start);
    // The next whole character, or the last of the passage wouldn't fit.
    let start = (passage.start + first)
        .saturating_sub(room / 4)
        .clamp(passage.start, latest);
    let whole = |at: &usize| text.is_char_boundary(*at);
    let start = (start..passage.end).find(whole).unwrap_or(passage.end);
    let end = (start + room).min(passage.end);
    start..(start..=end).rfind(whole).unwrap_or(start)
}

#[cfg(test)]
#[path = "said_rank_tests.rs"]
mod tests;
