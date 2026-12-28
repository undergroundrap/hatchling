//! What a recall chooses from without reading every item (WO-048, slice 6).
//!
//! Each space keeps a **recall index**: one entry per item, with what a
//! run's index line says of it and what choosing it needs (its kind,
//! times, title, terms and the size of its words). The store keeps it
//! current on every write, keep, retag and remove, and a budgeted recall
//! reads it and then only the items it gives whole.
//!
//! **Order of writes.** A put changes the index before the item and a
//! remove after it, so a write that fails halfway leaves, at worst, an
//! entry whose item is gone, which recall skips. A space with no index
//! (one from before this, or a backing that keeps none) has it built from
//! its items when it's first read.

use serde::{Deserialize, Serialize};

use crate::item::{MemoryId, MemoryItem, Tag, is_expired};
use crate::record::MemoryKind;

/// The longest a title is, in characters.
pub const MAX_TITLE_CHARS: usize = 60;

/// The most terms an entry keeps.
pub const MAX_TERMS: usize = 32;

/// The most of a memory's [`MAX_TERMS`] its description gives (#1107).
pub const MAX_DESCRIBED_TERMS: usize = MAX_TERMS / 4;

/// The longest a memory's description is, in bytes (#1107).
pub const MAX_DESCRIPTION_BYTES: usize = 160;

/// The most words a [`Subject`] has (#1108).
pub const SUBJECT_WORDS: usize = 2;

/// The most characters of each of a [`Subject`]'s words: a word is cut
/// there, so no one word takes the room of many subjects.
pub const MAX_SUBJECT_WORD_CHARS: usize = 24;

/// When an index can't list every memory, the share of its room that names
/// what those it leaves out are about (#1108): one part in this many.
pub const SUBJECTS_SHARE: usize = 6;

/// The room the labels of the memories given whole have besides what their
/// words may take, in bytes (#1538).
///
/// Room the words leave is theirs too. With the 5 KiB of words an agent asks
/// for, that's 16 KiB for both.
pub const LABELS_BYTES: usize = 11_264;

/// Words a memory's line begins with that don't say what it's about: who
/// it's for, and how a description is asked.
const NOT_SUBJECTS: [&str; 10] = [
    "owner", "owners", "user", "users", "what", "where", "when", "which", "who", "how",
];

/// Words too common to tell items apart.
pub const STOP_WORDS: [&str; 30] = [
    "the", "and", "for", "are", "with", "that", "this", "they", "their", "them", "was", "were",
    "has", "have", "had", "not", "but", "you", "your", "its", "from", "our", "all", "any", "can",
    "will", "just", "into", "than", "then",
];

/// What the index keeps of one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallEntry {
    /// Its id.
    pub id: MemoryId,
    /// Its tags: what recall is asked for by.
    pub tags: Vec<Tag>,
    /// What kind of thing it is, when its record says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
    /// Whether it records something known not to be so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absence: bool,
    /// Whether the owner approved it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approved: bool,
    /// Whether the broker kept it automatically, unapproved (WO-057).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    /// When it was kept: its record's time, or when it was written.
    pub kept_at_secs: u64,
    /// When it last changed.
    pub updated_at_secs: u64,
    /// When it expires, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_secs: Option<u64>,
    /// Its first words.
    pub title: String,
    /// What it's about, as the agent described it (#1107), on one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The words it can be found by.
    pub terms: Vec<String>,
    /// The words of when it applies, for guidance and work facts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apply_terms: Vec<String>,
    /// The size of its words as a run is given them whole.
    pub body_bytes: usize,
    /// The size of what a run is told of it besides, given it whole (#1538).
    #[serde(default)]
    pub label_bytes: usize,
}

impl RecallEntry {
    /// The entry for `item`.
    #[must_use]
    pub fn of(item: &MemoryItem) -> Self {
        let record = item.record.as_ref();
        let body = crate::prompt::framed_body(item);
        Self {
            id: item.id.clone(),
            tags: item.tags.clone(),
            kind: record.and_then(|record| record.kind),
            absence: record.is_some_and(|record| record.absence),
            approved: item.approved_by_owner(),
            automatic: item.kept_automatically(),
            kept_at_secs: record.map_or(item.created_at_secs, |record| record.kept_at_secs),
            updated_at_secs: item.updated_at_secs,
            expires_at_secs: crate::item::expires_at(item),
            title: title_of(&item.content),
            description: described(item),
            terms: terms_of(item),
            apply_terms: gather(
                record
                    .and_then(|record| record.how_to_apply.as_deref())
                    .into_iter(),
                MAX_TERMS / 2,
            ),
            body_bytes: body.len(),
            label_bytes: crate::prompt::label_bytes(item, &body),
        }
    }

    /// The entry as a recall's answer has it: what its line says, without what
    /// it's only found by, which the run has no use for.
    #[must_use]
    pub fn line(mut self) -> Self {
        self.tags.clear();
        self.terms.clear();
        self.apply_terms.clear();
        self
    }

    /// Whether it carries `tag` and hasn't expired at `now_secs`.
    #[must_use]
    pub fn recalled_by(&self, tag: &Tag, now_secs: u64) -> bool {
        self.tags.iter().any(|kept| kept == tag)
            && self
                .expires_at_secs
                .is_none_or(|deadline| now_secs < deadline)
    }
}

/// What the agent described `item` as being about, on one line: none for
/// one past its bound, which a proposal is checked to.
pub(crate) fn described(item: &MemoryItem) -> Option<String> {
    let record = item.record.as_ref()?;
    let line = record.description.as_deref().map(one_line)?;
    (!line.is_empty() && line.len() <= MAX_DESCRIPTION_BYTES).then_some(line)
}

/// The first words of `content`: its first line, cut at a word near
/// [`MAX_TITLE_CHARS`] characters.
#[must_use]
pub fn title_of(content: &str) -> String {
    let first = content
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default();
    let line = one_line(first);
    let line = line.as_str();
    if line.chars().count() <= MAX_TITLE_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(MAX_TITLE_CHARS).collect();
    // Backed up to the last space only when it's past the 20th character:
    // counted in characters, as the cut is, not bytes (#1182).
    let words = cut
        .rfind(' ')
        .and_then(|at| cut.get(..at))
        .filter(|words| words.chars().count() > MAX_TITLE_CHARS / 3)
        .unwrap_or(cut.as_str());
    format!("{}…", words.trim_end())
}

/// Whether `c` is drawn as nothing, or changes what's around it unseen.
///
/// They're Unicode's invisible format characters (the zero-width and
/// directional marks, the bidirectional embeddings, overrides and
/// isolates, the invisible operators, the byte order mark, interlinear
/// annotation and the tags block), its other default-ignorable code
/// points, the variation selectors, the combining grapheme joiner, the
/// Mongolian selectors and the Hangul fillers. The format characters that
/// are drawn, such as the Arabic number sign, aren't.
///
/// What the owner is shown of a memory is checked against what they said;
/// a character they can't see would carry words past that check, to every
/// later run that reads it. [`unseen`] says which of them a memory may
/// still hold, where they mean something.
#[must_use]
pub const fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// The tag letters of the three flags written with tags: England,
/// Scotland and Wales, each after U+1F3F4 and before U+E007F.
const TAG_FLAGS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];

/// The first [`hidden`] character in `text` that it may not hold, if any.
///
/// A few are part of how text is written, and are allowed where they mean
/// that: one carries at most a bit beside a character that's seen.
/// - A zero-width joiner or non-joiner between two characters that are
///   seen and not ASCII: an emoji sequence, or Persian, Indic and Arabic
///   writing.
/// - One emoji or text variation selector after a character that's seen
///   and not ASCII, or after a digit, `#` or `*` (a keycap).
/// - One left-to-right, right-to-left or Arabic letter mark between two
///   characters that are seen, as messaging apps write them in
///   right-to-left text.
/// - The tags of the England, Scotland and Wales flags, in their flag.
///
/// Every other one is refused anywhere, and so is a run of them.
#[must_use]
pub fn unseen(text: &str) -> Option<char> {
    let chars: Vec<char> = text.chars().collect();
    let seen = |at: Option<&char>| at.is_some_and(|&c| !hidden(c));
    let seen_wide = |at: Option<&char>| at.is_some_and(|&c| !hidden(c) && !c.is_ascii());
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        if c == '\u{1F3F4}' {
            let letters: String = chars
                .get(at.saturating_add(1)..)
                .unwrap_or_default()
                .iter()
                .take(5)
                .filter_map(|&tag| {
                    u32::from(tag)
                        .checked_sub(0xE0000)
                        .and_then(|ascii| u8::try_from(ascii).ok())
                        .map(char::from)
                })
                .collect();
            if TAG_FLAGS.contains(&letters.as_str())
                && chars.get(at.saturating_add(6)) == Some(&'\u{E007F}')
                && chars
                    .get(at.saturating_add(1)..at.saturating_add(6))
                    .is_some_and(|tags| tags.iter().all(|&tag| hidden(tag)))
            {
                at = at.saturating_add(7);
                continue;
            }
        }
        let before = at.checked_sub(1).and_then(|before| chars.get(before));
        let after = chars.get(at.saturating_add(1));
        let allowed = match c {
            '\u{200C}' | '\u{200D}' => {
                (seen_wide(before) || before == Some(&'\u{FE0F}')) && seen_wide(after)
            }
            '\u{FE0E}' | '\u{FE0F}' => {
                seen_wide(before)
                    || before.is_some_and(|&b| b.is_ascii_digit() || b == '#' || b == '*')
            }
            '\u{200E}' | '\u{200F}' | '\u{061C}' => seen(before) && seen(after),
            _ => !hidden(c),
        };
        if !allowed {
            return Some(c);
        }
        at = at.saturating_add(1);
    }
    None
}

/// `text` without its [`hidden`] characters: what a run is given of a
/// memory kept before they were refused.
#[must_use]
pub fn unhidden(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(hidden) {
        std::borrow::Cow::Owned(text.chars().filter(|&c| !hidden(c)).collect())
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// `text` on one line: each control character and line or paragraph
/// separator a space, its [`hidden`] characters dropped, trimmed, so
/// nothing in it reads as a line of its own.
#[must_use]
pub fn one_line(text: &str) -> String {
    text.chars()
        .filter(|&c| !hidden(c))
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The words `item` can be found by, the first [`MAX_TERMS`] of them.
///
/// Its description's first [`MAX_DESCRIBED_TERMS`], so a description can't
/// crowd out the memory's own words, then its words, why and when it
/// applies: lowercased and split on anything not a letter or digit, without
/// the commonest words, each once.
#[must_use]
pub fn terms_of(item: &MemoryItem) -> Vec<String> {
    let record = item.record.as_ref();
    let mut terms = gather(
        record
            .and_then(|record| record.description.as_deref())
            .into_iter(),
        MAX_DESCRIBED_TERMS,
    );
    let texts = [
        Some(item.content.as_str()),
        record.and_then(|record| record.why.as_deref()),
        record.and_then(|record| record.how_to_apply.as_deref()),
    ];
    for term in gather(texts.into_iter().flatten(), MAX_TERMS) {
        if terms.len() == MAX_TERMS {
            break;
        }
        if !terms.contains(&term) {
            terms.push(term);
        }
    }
    terms
}

/// The words of `texts` a recall finds by, by [`terms_of`]'s rule, at most
/// `most` of them.
fn gather<'t>(texts: impl Iterator<Item = &'t str>, most: usize) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for text in texts {
        for word in text.split(|c: char| !c.is_alphanumeric()) {
            let word = word.to_lowercase();
            if word.chars().count() >= 3
                && !STOP_WORDS.contains(&word.as_str())
                && !terms.contains(&word)
            {
                if terms.len() == most {
                    return terms;
                }
                terms.push(word);
            }
        }
    }
    terms
}

/// The words an ask is matched by: `text`'s, by [`terms_of`]'s rule.
#[must_use]
pub fn query_terms(text: &str) -> Vec<String> {
    gather(std::iter::once(text), MAX_TERMS)
}

/// BM25's term saturation.
const K1: f64 = 1.2;

/// BM25's length normalization.
const B: f64 = 0.75;

/// How well each of `entries` matches `query` (WO-048): BM25 over terms.
///
/// Each term counts once. Guidance and work facts add the weight of each
/// asked word their *how to apply* names. Zero for every entry when nothing
/// is asked.
#[must_use]
pub fn scores(entries: &[RecallEntry], query: &[String]) -> Vec<f64> {
    let total = counted(entries.len());
    let average = entries
        .iter()
        .map(|entry| counted(entry.terms.len()))
        .sum::<f64>()
        / total;
    // How rare each asked word is among the entries.
    let rarity: Vec<f64> = query
        .iter()
        .map(|term| {
            let holding = counted(
                entries
                    .iter()
                    .filter(|entry| entry.terms.contains(term))
                    .count(),
            );
            ((total - holding + 0.5) / (holding + 0.5)).ln_1p()
        })
        .collect();
    entries
        .iter()
        .map(|entry| {
            let length = counted(entry.terms.len());
            let norm = K1 * (1.0 - B + B * length / average.max(1.0));
            let for_use = matches!(entry.kind, Some(MemoryKind::Guidance | MemoryKind::Work));
            query
                .iter()
                .zip(&rarity)
                .map(|(term, rare)| {
                    let found = if entry.terms.contains(term) {
                        rare * (K1 + 1.0) / (1.0 + norm)
                    } else {
                        0.0
                    };
                    let applied = if for_use && entry.apply_terms.contains(term) {
                        *rare
                    } else {
                        0.0
                    };
                    found + applied
                })
                .sum()
        })
        .collect()
}

/// `count` as a float: exact for any count an index holds.
fn counted(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// What a budgeted recall is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecallAsk<'a> {
    /// The words it's ranked by; none ranks by kind and time alone.
    pub query: &'a [String],
    /// One item alone, by its id: a read of it.
    pub only: Option<&'a MemoryId>,
    /// The most the index's lines may take, in bytes.
    pub index_bytes: usize,
    /// The most the words of the items given whole may take, in bytes: their
    /// labels have [`LABELS_BYTES`] more (#1538).
    pub full_bytes: usize,
}

/// What a budgeted recall gives a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recalled {
    /// The index lines' entries, in the order given: none is of an item
    /// that's given whole.
    pub index: Vec<RecallEntry>,
    /// The items given whole, in the order given.
    pub items: Vec<MemoryItem>,
    /// How many recalled items are neither given whole nor listed, for want
    /// of room or as they can't be read (#1538).
    pub left_out: usize,
    /// What those are about, as many as fit (#1108).
    pub subjects: Vec<Subject>,
    /// The corrections of what's given that wait for the owner's approval
    /// (WO-068), as the broker found them.
    pub waiting: Vec<WaitingCorrection>,
    /// Those of them another chat than the run's has (#1494).
    pub from: Vec<FoundIn>,
}

/// Which chat has a recalled memory, when that's not the run's own (#1494).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundIn {
    /// The memory.
    pub id: MemoryId,
    /// The chat, as the owner is told of it.
    pub chat: String,
}

/// A correction of a recalled memory that waits for the owner's approval.
///
/// The memory it would replace, and its words only when they came from the
/// owner's own chat (WO-068), so nothing from outside reaches a run before
/// the owner approves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitingCorrection {
    /// The memory it would replace.
    pub id: MemoryId,
    /// Its words, when they came from the owner's own chat and there was
    /// room for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
}

/// What some of the memories that are neither given whole nor listed are about (#1108):
/// the words their lines begin with, and how many begin with them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    /// The first words of their lines, lowercase.
    pub words: String,
    /// How many of them begin with those words.
    pub count: usize,
    /// The chat they're all in, as the owner is told of it, when that's
    /// another than the run's (#1494).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
}

/// What a memory is about, and the chat it's in when that's another than the
/// run's: those of two chats are never one subject.
type About<'a> = (Option<&'a str>, String);

/// What `entry` is about, lowercase: the first [`SUBJECT_WORDS`] words of
/// its line that say something.
///
/// Its line is the agent's description of it, or else its first words,
/// without hidden characters. Numbers, and words too common to say, aren't
/// counted. None when it has none.
#[must_use]
pub fn subject_of(entry: &RecallEntry) -> Option<String> {
    let line = unhidden(entry.description.as_deref().unwrap_or(&entry.title));
    let words: Vec<String> = line
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| {
            word.chars().count() >= 3
                && !word.chars().all(char::is_numeric)
                && !STOP_WORDS.contains(&word.as_str())
                && !NOT_SUBJECTS.contains(&word.as_str())
        })
        .take(SUBJECT_WORDS)
        .map(|word| word.chars().take(MAX_SUBJECT_WORD_CHARS).collect())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The subjects of `left`, those there was no room for, in the order
/// they're named ([`subject_of`]).
///
/// What the run isn't already shown comes first, then what it is, in the
/// index's lines or whole. Of each, those with a memory of the owner's (approved, or kept from
/// what they said) come before a run's alone, then by their best-ranked
/// memory. How many memories a subject has doesn't order it, so a run can't
/// put one first by keeping many. Each of `left` comes with the chat it's in,
/// when that's another than the run's, and whether it comes after all that
/// don't.
fn subjects_of<'e>(
    left: impl Iterator<Item = (Option<&'e str>, bool, &'e RecallEntry)>,
    shown: &std::collections::HashSet<About<'e>>,
) -> Vec<Subject> {
    // Each subject and how many it has, whether it comes after, and whether it
    // has a memory of the owner's.
    let mut subjects: Vec<(About<'e>, usize, bool, bool)> = Vec::new();
    let mut at: std::collections::HashMap<About<'e>, usize> = std::collections::HashMap::new();
    for (chat, after, entry) in left {
        let Some(words) = subject_of(entry) else {
            continue;
        };
        let about = (chat, words);
        let owners = entry.approved || entry.automatic;
        if let Some(&position) = at.get(&about) {
            if let Some((_, count, _, of_owner)) = subjects.get_mut(position) {
                *count += 1;
                *of_owner |= owners;
            }
        } else {
            at.insert(about.clone(), subjects.len());
            subjects.push((about, 1, after, owners));
        }
    }
    subjects.sort_by_key(|(about, _, after, of_owner)| (*after, shown.contains(about), !of_owner));
    let subject = |((chat, words), count, ..): (About<'e>, usize, bool, bool)| Subject {
        words,
        count,
        chat: chat.map(str::to_owned),
    };
    subjects.into_iter().map(subject).collect()
}

/// Of `subjects`, in order, each that fits what's left of `room`: one that
/// doesn't is skipped for those after it. The first of another chat brings
/// what a run is told of those, unless `told_from` already.
fn fitting(subjects: Vec<Subject>, mut room: usize, mut told_from: bool) -> Vec<Subject> {
    subjects
        .into_iter()
        .filter(|subject| {
            let is_from = subject.chat.is_some();
            let mut takes = crate::prompt::subject_bytes(subject);
            if is_from && !told_from {
                takes += crate::prompt::FOUND_IN_TOLD.len();
            }
            let fits = room.checked_sub(takes).map(|after| room = after).is_some();
            told_from |= fits && is_from;
            fits
        })
        .collect()
}

/// Chooses, from `entries`, what a run is given: the items to give whole
/// within `full_bytes`, and the index of others within `index_bytes`.
///
/// Guidance comes first, then the best match for `query` ([`scores`]),
/// then the most recently changed, then by id. The whole items are those
/// whose words fit what's left of `full_bytes`, and whose words and label fit
/// what's left of that and [`LABELS_BYTES`], in that order, a large one skipped
/// for smaller ones after it. The index lists the others, in the
/// same order: as many as fit. When that isn't all of them, it lists as
/// many as fit in all but a [`SUBJECTS_SHARE`] of its room, and what's left
/// names what the rest are about ([`Subject`], #1108), in [`subjects_of`]'s
/// order, each that fits. The share is kept even when no subject fits:
/// chosen again with less room, a recall then never gives more than it did.
#[must_use]
pub fn choose(
    entries: &[RecallEntry],
    query: &[String],
    index_bytes: usize,
    full_bytes: usize,
) -> Chosen {
    choose_beside(
        entries,
        &Elsewhere::default(),
        query,
        (index_bytes, full_bytes),
    )
}

/// Which of a recall's entries are of other chats than the run's (#1494), and
/// how they share its room.
#[derive(Debug, Clone, Default)]
pub struct Elsewhere<'a> {
    /// The chat of each entry, in the entries' order, and none for one of the
    /// run's own: those past its end are too.
    pub chats: Vec<Option<&'a str>>,
    /// Whether the run's own come first, and are given just what they'd be
    /// with no others there: the others have what's left.
    pub own_first: bool,
    /// Of the index's room, the bytes that the others don't take.
    pub kept_back: usize,
}

impl Elsewhere<'_> {
    /// The chat of the entry at `position`, when it's another than the run's.
    fn chat(&self, position: usize) -> Option<&str> {
        self.chats.get(position).copied().flatten()
    }

    /// Whether the entry at `position` gives way to the run's own.
    fn after(&self, position: usize) -> bool {
        self.own_first && self.chat(position).is_some()
    }

    /// `entries` by position, in the order a run is given them.
    fn ordered<'e>(
        &self,
        entries: &'e [RecallEntry],
        query: &[String],
    ) -> Vec<(usize, &'e RecallEntry)> {
        // By themselves too: how rare a word is in another chat's doesn't
        // order the run's own, when those come first.
        let score: Vec<f64> = if self.own_first {
            let mut score = vec![0.0; entries.len()];
            let (others, own): (Vec<usize>, Vec<usize>) =
                (0..entries.len()).partition(|at| self.after(*at));
            for part in [&own, &others] {
                let of: Vec<RecallEntry> = part
                    .iter()
                    .filter_map(|at| entries.get(*at).cloned())
                    .collect();
                for (at, found) in part.iter().zip(scores(&of, query)) {
                    if let Some(score) = score.get_mut(*at) {
                        *score = found;
                    }
                }
            }
            score
        } else {
            scores(entries, query)
        };
        let mut ordered: Vec<(usize, &RecallEntry)> = entries.iter().enumerate().collect();
        ordered.sort_by(|&(at_a, a), &(at_b, b)| {
            let guidance = |entry: &RecallEntry| entry.kind != Some(MemoryKind::Guidance);
            let of = |at: usize| score.get(at).copied().unwrap_or(0.0);
            (self.after(at_a).cmp(&self.after(at_b)))
                .then_with(|| guidance(a).cmp(&guidance(b)))
                .then_with(|| of(at_b).total_cmp(&of(at_a)))
                .then_with(|| b.updated_at_secs.cmp(&a.updated_at_secs))
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        ordered
    }

    /// Whether any of `some` is of another chat than the run's.
    fn has_others(&self, some: &[(usize, &RecallEntry)]) -> bool {
        some.iter().any(|(at, _)| self.chat(*at).is_some())
    }

    /// How many of `ordered` an index of `index_bytes` lists, and the bytes
    /// they take: all, or as many as fit when a share names what the rest are
    /// about, the run's own that all fit by themselves staying.
    ///
    /// `told_from`: whether the run is told of other chats' memories already,
    /// which takes its room too.
    fn listed(
        &self,
        ordered: &[(usize, &RecallEntry)],
        index_bytes: usize,
        told_from: bool,
    ) -> (usize, usize) {
        let all = ordered.len();
        let most = self.fits(ordered, all, index_bytes, told_from);
        if most.0 == all {
            return most;
        }
        let own = ordered
            .iter()
            .take_while(|(position, _)| self.own_first && !self.after(*position))
            .count();
        let keeps = if most.0 >= own { own } else { 0 };
        let shared = index_bytes - index_bytes / SUBJECTS_SHARE;
        self.fits(ordered, all, shared, told_from).max(self.fits(
            ordered,
            keeps,
            index_bytes,
            told_from,
        ))
    }

    /// How many of `ordered`, at most `most`, an index of `room` bytes lists,
    /// and the bytes they take.
    fn fits(
        &self,
        ordered: &[(usize, &RecallEntry)],
        most: usize,
        room: usize,
        mut told_from: bool,
    ) -> (usize, usize) {
        let mut count = 0;
        let mut used = if told_from {
            crate::prompt::FOUND_IN_TOLD.len()
        } else {
            0
        };
        let mut told = false;
        for &(position, entry) in ordered.iter().take(most) {
            let chat = self.chat(position);
            let described = entry.description.is_some();
            // The first described line brings what a run is told about them,
            // and so does the first from another chat.
            let mut line = crate::prompt::index_line_bytes(entry, chat);
            if described && !told {
                line += crate::prompt::DESCRIBED_TOLD.len();
            }
            if chat.is_some() && !told_from {
                line += crate::prompt::FOUND_IN_TOLD.len();
            }
            let kept_back = chat.map_or(0, |_| self.kept_back);
            if used + line + kept_back > room {
                break;
            }
            used += line;
            told |= described;
            told_from |= chat.is_some();
            count += 1;
        }
        (count, used)
    }
}

/// [`choose`], with some of `entries` of other chats, as `elsewhere` says:
/// the index within the first of `room`, and the items given whole within the
/// second.
///
/// Where the run's own come first, one of another chat is given whole only
/// when an index of everything would list it, so what's said of it always has
/// its room.
#[must_use]
pub fn choose_beside(
    entries: &[RecallEntry],
    elsewhere: &Elsewhere<'_>,
    query: &[String],
    (index_bytes, full_bytes): (usize, usize),
) -> Chosen {
    let ordered = elsewhere.ordered(entries, query);
    let (reached, _) = elsewhere.listed(&ordered, index_bytes, false);
    let (mut whole, mut others) = (Vec::new(), Vec::new());
    let mut words = full_bytes;
    let mut room = full_bytes.saturating_add(LABELS_BYTES);
    for (rank, &(position, entry)) in ordered.iter().enumerate() {
        let given = !elsewhere.after(position) || rank < reached;
        let label = crate::prompt::told_bytes(entry, elsewhere.chat(position));
        let takes = entry.body_bytes.saturating_add(label);
        if given && entry.body_bytes <= words && takes <= room {
            words -= entry.body_bytes;
            room -= takes;
            whole.push((position, entry));
        } else {
            others.push((position, entry));
        }
    }
    let from_whole = elsewhere.has_others(&whole);
    let (listed, used) = elsewhere.listed(&others, index_bytes, from_whole);
    let (index, left) = others.split_at(listed.min(others.len()));
    let mut subjects = Vec::new();
    if !left.is_empty() {
        let shown: std::collections::HashSet<About<'_>> = whole
            .iter()
            .chain(index)
            .filter_map(|&(position, entry)| Some((elsewhere.chat(position), subject_of(entry)?)))
            .collect();
        let has_others = from_whole || elsewhere.has_others(index);
        let kept_back = if has_others { elsewhere.kept_back } else { 0 };
        if let Some(room) =
            index_bytes.checked_sub(used + kept_back + crate::prompt::SUBJECTS_TOLD_BYTES)
        {
            let left = left
                .iter()
                .map(|&(at, entry)| (elsewhere.chat(at), elsewhere.after(at), entry));
            subjects = fitting(subjects_of(left, &shown), room, has_others);
        }
    }
    let positions = |some: &[(usize, &RecallEntry)]| some.iter().map(|(at, _)| *at).collect();
    Chosen {
        index: positions(index),
        whole: positions(&whole),
        left_out: left.len(),
        subjects,
    }
}

/// What [`choose`] chose, by position in the entries it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    /// The entries the index lists, in order: none that's given whole.
    pub index: Vec<usize>,
    /// The entries given whole, in order.
    pub whole: Vec<usize>,
    /// How many are neither given whole nor listed.
    pub left_out: usize,
    /// What those are about, as many as fit.
    pub subjects: Vec<Subject>,
}

/// Whether `item`, read for an entry, is still to be given at `now_secs`.
#[must_use]
pub fn still_given(item: &MemoryItem, now_secs: u64) -> bool {
    !is_expired(item, now_secs)
}

#[cfg(test)]
#[path = "recall_index_tests.rs"]
mod tests;
