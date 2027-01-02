//! The memory loop (WO-058): what its seat is given of the owner's memory
//! and conversation, and the broker's rule for each claim it hands back.
//!
//! The seat only proposes ([`hatchling_core::memory_loop`]). Here:
//! - **The snapshot.** Each memory the agent recalls, under
//!   `memory:<scope>/<id>`, with a [`fingerprint`] apply rechecks: the
//!   owner's words when they approved it, the agent's when it was kept
//!   automatically. Then the conversation the loop hasn't read yet, each
//!   exchange as the owner's message and the agent's answer, or as the
//!   owner's message alone ([`Reading`], #1458).
//! - **The rule** ([`judge`]), for each claim the seat check passed:
//!   - a claim whose every source is outside content is dropped;
//!   - a merge of memories of different kinds is dropped; one of a kind
//!     applies, keeping one duplicate's own words;
//!   - a correct or a keep must quote the owner's own message, and its
//!     words pass the check the agent's own proposals do, hold no secret
//!     the vault holds, and aren't words the owner said no to; otherwise
//!     it's dropped;
//!   - a correct or a keep that looks turned beside the owner's sentences it
//!     quotes from waits ([`crate::memory_turned`]);
//!   - a correct or a keep that cites a message holding an idea of the
//!     agent's, as starting one puts it in the owner's chat box, waits, and
//!     so does one that quotes a line quoting someone (#1458);
//!   - a correct of a memory the owner approved, about them or how they
//!     want the agent to work, waits for them;
//!   - of a run that read what a conversation that read from outside left,
//!     all it finds waits or isn't done (WO-081): a correct and a keep wait,
//!     and a merge and a check are dropped, for the next clean run to do;
//!   - a keep past the day's automatic keeps waits;
//!   - a lasting wish in the owner's exact words is judged by a rule of its
//!     own ([`crate::memory_wish`], WO-081), before the corrections and the
//!     keeps: it's the one
//!     thing such a run may keep without asking;
//!   - a check applies otherwise: it only sets the day to ask, and its
//!     reason holds no secret the vault holds.
//!
//! Nothing here writes. Apply is slice 2's.

use std::collections::BTreeMap;

use hatchling_core::conversation::ChatExchange;
use hatchling_core::memory_loop::{Kind, LoopClaim, quotes_the_owner};
use hatchling_core::seat::{
    Checked, Handle, MAX_RECORD_BYTES, MAX_RECORDS, Origin, Record, Snapshot,
};
use hatchling_memory::{MemoryItem, MemoryKind};
use sha2::{Digest as _, Sha256};

use crate::idea_words::{Ideas, plain};
use crate::memory_proposal::{Asked, Replaced, Unfit};

/// The loop's name, on the background clock and in the owner's settings.
pub const LOOP: &str = "memory";

/// How long after the owner's last chat the loop runs: an hour.
pub const QUIET_SECS: i64 = 3600;

/// The most memories a snapshot holds: the rest of its records are the
/// conversation's.
pub const MAX_MEMORIES: usize = 192;

/// The most exchanges a snapshot holds (WO-081): the seat answers for each of
/// the owner's messages, and its answers have to fit its output beside its
/// claims. The rest are read by the run right after.
pub const MAX_EXCHANGES: usize = 40;

/// The most a snapshot's records come to, as the seat's cell is handed them.
///
/// It's under the 128 KiB Linux allows one environment string. Memories
/// take at most half. Within it, a snapshot is sized to the model's window
/// ([`snapshot_bytes`], #807).
pub const MAX_SNAPSHOT_BYTES: usize = 98_304;
const _: () = assert!(hatchling_core::carried::fits(
    MAX_SNAPSHOT_BYTES,
    1024,
    hatchling_core::seat::MAX_ENV_STRING_BYTES
));

/// What a snapshot holds with no window declared: what the chat gives a
/// run then, the history and earlier bytes of [`Bounds::LEAST`].
///
/// [`Bounds::LEAST`]: hatchling_core::conversation::Bounds::LEAST
pub const DEFAULT_SNAPSHOT_BYTES: usize = hatchling_core::conversation::MAX_HISTORY_BYTES
    + hatchling_core::conversation::MAX_EARLIER_BYTES;

/// The least a snapshot holds: a model whose window leaves less than this
/// for the records doesn't run the loop.
pub const MIN_SNAPSHOT_BYTES: usize = 4096;

/// Bytes kept for the seat's tools' definitions, beside `finish`'s schema.
pub const SEAT_TOOLS_BYTES: usize = 4096;

/// Tokens kept for the seat's own turns: its calls and their replies, past
/// the records it reads.
pub const SEAT_TURN_TOKENS: usize = 2048;

/// The most a snapshot's records come to for a model whose window is
/// `window` tokens, the seat's prompt, assignment and `finish` schema being
/// `brief_bytes` (#807).
///
/// Its tools, one output at its budget and its turns are set aside with
/// them, and the records take half of what's left, as the chat's history
/// does. Within [`MAX_SNAPSHOT_BYTES`]. With no window declared,
/// [`DEFAULT_SNAPSHOT_BYTES`]; `None` when what's left is under
/// [`MIN_SNAPSHOT_BYTES`]: the loop doesn't run on that model.
#[must_use]
pub fn snapshot_bytes(window: Option<u32>, brief_bytes: usize) -> Option<usize> {
    use hatchling_core::conversation::BYTES_PER_TOKEN;
    let Some(window) = window else {
        return Some(DEFAULT_SNAPSHOT_BYTES);
    };
    let reserved = brief_bytes
        .saturating_add(SEAT_TOOLS_BYTES)
        .saturating_add(hatchling_core::seat::MAX_OUTPUT_BYTES)
        .div_ceil(BYTES_PER_TOKEN)
        .saturating_add(SEAT_TURN_TOKENS);
    let left = usize::try_from(window)
        .unwrap_or(usize::MAX)
        .saturating_sub(reserved);
    let bytes = (left / 2)
        .saturating_mul(BYTES_PER_TOKEN)
        .min(MAX_SNAPSHOT_BYTES);
    (bytes >= MIN_SNAPSHOT_BYTES).then_some(bytes)
}

/// What `record` costs of [`MAX_SNAPSHOT_BYTES`]: its fields as JSON
/// writes them, and their keys.
fn cost(record: &Record) -> usize {
    let text = serde_json::to_string(&record.text).map_or(usize::MAX, |json| json.len());
    text.saturating_add(record.handle.to_string().len())
        .saturating_add(record.fingerprint.len())
        .saturating_add(64)
}

/// A memory's fingerprint: SHA-256 over its words, its tags and its
/// record, as hex. Anything the owner or the broker changes about it
/// changes this.
#[must_use]
pub fn fingerprint(item: &MemoryItem) -> String {
    let body = serde_json::to_vec(&(&item.content, &item.tags, &item.record)).unwrap_or_default();
    crate::approval::hex_token("", &Sha256::digest(body))
}

/// A message's fingerprint: SHA-256 over its words.
fn said_fingerprint(text: &str) -> String {
    crate::approval::hex_token("", &Sha256::digest(text.as_bytes()))
}

/// `text` within `most` bytes, cut at a character's edge.
fn bounded(text: &str, most: usize) -> String {
    text.chars()
        .scan(0_usize, |used, c| {
            *used = used.saturating_add(c.len_utf8());
            (*used <= most).then_some(c)
        })
        .collect()
}

/// What a snapshot was made of: the memories by handle, for the rule
/// and for apply, and the last exchange it read.
#[derive(Debug, Clone, Default)]
pub struct Given {
    /// Each memory, by its handle, with its listed id.
    pub memories: BTreeMap<Handle, (String, MemoryItem)>,
    /// The slot of the last exchange read, if any was.
    pub read_to: Option<u64>,
}

/// What of each exchange a snapshot holds (#1458).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reading {
    /// The owner's message and the agent's answer. A message shaped like a
    /// paste is there as outside content.
    #[default]
    Whole,
    /// The owner's own typed message alone: for conversations that read
    /// from outside, whose answers may repeat what was read. A message
    /// shaped like a paste is left out, and counts as read.
    OwnersWords,
}

/// The records of `exchange`, `slot` of `conversation`, as `reading` takes
/// it, each one's text within `text_bytes`: none when a handle doesn't parse.
fn exchange_records(
    conversation: &str,
    slot: u64,
    exchange: &ChatExchange,
    reading: Reading,
    text_bytes: usize,
) -> Option<Vec<Record>> {
    // A message shaped like a paste isn't the owner's words (#794).
    let pasted = crate::conversation_taint::pasted(&exchange.user);
    let owners = if pasted {
        Origin::Outside
    } else {
        Origin::Owner
    };
    let owner = ("owner", owners, &exchange.user);
    let agent = ("agent", Origin::Agent, &exchange.assistant);
    let said = match reading {
        Reading::Whole => vec![owner, agent],
        Reading::OwnersWords if pasted => Vec::new(),
        Reading::OwnersWords => vec![owner],
    };
    said.into_iter()
        .map(|(side, origin, text)| {
            Some(Record {
                handle: format!("message:{conversation}/{slot}-{side}")
                    .parse::<Handle>()
                    .ok()?,
                fingerprint: said_fingerprint(text),
                origin,
                text: bounded(text, text_bytes),
            })
        })
        .collect()
}

/// The snapshot of `memories` and of `exchanges` in `conversation`.
///
/// Each memory comes with its listed id, `<scope>/<id>`, and each exchange
/// with its slot, the oldest first, all after the last the loop read.
/// Within the seat's bounds: at most [`MAX_MEMORIES`] memories, the
/// newest kept, within half of [`MAX_SNAPSHOT_BYTES`], and as many of the
/// oldest exchanges as the rest allows, so those left are read next time.
#[must_use]
pub fn snapshot(
    memories: &[(String, MemoryItem)],
    conversation: &str,
    exchanges: &[(u64, ChatExchange)],
) -> (Snapshot, Given) {
    snapshot_within(
        memories,
        conversation,
        exchanges,
        Reading::Whole,
        MAX_SNAPSHOT_BYTES,
    )
}

/// [`snapshot`], of each exchange as `reading` takes it, within `budget`
/// bytes rather than [`MAX_SNAPSHOT_BYTES`].
///
/// Memories take at most half of it, and each record's text a quarter, so
/// a small window still reads a few exchanges at a time (#807). The first
/// exchange always has its place, its texts cut shorter when they must be:
/// left out for its size, it would be read by no run, nor would any after
/// it (#1458).
#[must_use]
pub fn snapshot_within(
    memories: &[(String, MemoryItem)],
    conversation: &str,
    exchanges: &[(u64, ChatExchange)],
    reading: Reading,
    budget: usize,
) -> (Snapshot, Given) {
    let budget = budget.min(MAX_SNAPSHOT_BYTES);
    let text_bytes = MAX_RECORD_BYTES.min(budget / 4);
    let mut newest: Vec<&(String, MemoryItem)> = memories.iter().collect();
    newest.sort_by(|a, b| {
        b.1.updated_at_secs
            .cmp(&a.1.updated_at_secs)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut records = Vec::new();
    let mut given = Given::default();
    let mut spent = 0_usize;
    for (id, item) in newest.into_iter().take(MAX_MEMORIES) {
        let Ok(handle) = format!("memory:{id}").parse::<Handle>() else {
            continue;
        };
        if given.memories.contains_key(&handle) {
            continue;
        }
        let record = Record {
            handle: handle.clone(),
            fingerprint: fingerprint(item),
            origin: if item.approved_by_owner() {
                Origin::Owner
            } else {
                Origin::Agent
            },
            // Without what the owner wouldn't see, as every run is given it.
            text: bounded(
                &hatchling_memory::recall_index::unhidden(&item.content),
                text_bytes,
            ),
        };
        let costs = spent.saturating_add(cost(&record));
        if costs > budget / 2 {
            break;
        }
        spent = costs;
        records.push(record);
        given.memories.insert(handle, (id.clone(), item.clone()));
    }
    for (slot, exchange) in exchanges.iter().take(MAX_EXCHANGES) {
        if records.len() + 2 > MAX_RECORDS {
            break;
        }
        let mut most = text_bytes;
        let within = loop {
            let Some(pair) = exchange_records(conversation, *slot, exchange, reading, most) else {
                break None;
            };
            let costs = pair
                .iter()
                .fold(spent, |sum, record| sum.saturating_add(cost(record)));
            if costs <= budget {
                break Some((pair, costs));
            }
            if given.read_to.is_some() || most == 0 {
                break None;
            }
            most /= 2;
        };
        let Some((pair, costs)) = within else {
            break;
        };
        spent = costs;
        records.extend(pair);
        given.read_to = Some(*slot);
    }
    // Every handle is unique by construction: memories by their listed id,
    // messages by slot and side.
    let snapshot = Snapshot::new(records).unwrap_or_default();
    (snapshot, given)
}

/// What's true of the run that the rule weighs, beyond the snapshot.
pub struct Facts<'a> {
    /// What the snapshot was made of.
    pub given: &'a Given,
    /// A conversation it read had read from outside.
    pub tainted: bool,
    /// How many more may be kept automatically today.
    pub keeps_left: usize,
    /// Today, in Unix seconds, for the proposal check.
    pub now: u64,
    /// Whether words hold a secret the vault holds.
    pub holds_secret: &'a dyn Fn(&str) -> bool,
    /// Whether the owner said no to keeping these words.
    pub refused: &'a dyn Fn(&crate::memory_proposal::Checked) -> bool,
    /// The exchange number below which every message was said before the
    /// owner last curated their memory (#866). None if they never have.
    pub curated_before: Option<u64>,
    /// The exchange number below which every message is older than ones
    /// the loop has read, and may be out of date (#806). None if there's
    /// none such.
    pub read_before: Option<u64>,
    /// The skill descriptions the broker holds (WO-069): their signers'
    /// words, which runs are told as they start, and their answers may
    /// repeat.
    pub described: &'a [String],
    /// Whether words that aren't the owner's own are held in the conversation
    /// open now ([`crate::said::hold`]): what a search gave a run there may be
    /// in its answers in other words, and no exchange says so (#1494).
    pub holds_others: bool,
    /// The words of the agent's ideas, which the owner sends as their own by
    /// starting one (#1458). None when they can't be read: then what's found
    /// waits.
    pub ideas: Option<&'a Ideas>,
    /// How many merges, and how many memories put to the owner, the runs
    /// this one follows came to (#1458): one night's are bounded together.
    pub before: Before,
    /// What a lasting wish is held to beside all this (WO-081).
    pub wishes: &'a crate::memory_wish::Wishes,
}

/// What the runs that one follows came to, of what a night's are bounded
/// in together (#1458).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Before {
    /// Merges applied.
    pub merged: usize,
    /// Memories put to the owner to confirm.
    pub asked: usize,
}

/// Whether `text`, a message of the owner's, holds an idea of the agent's
/// (#1458): started from the Ideas page, it's put in their chat box, and
/// sent as they typed it.
fn holds_idea(text: &str, facts: &Facts<'_>) -> bool {
    facts.ideas.is_some_and(|ideas| ideas.hold_in(text))
}

/// Whether `line` of a message quotes someone (#1458): replying to a message
/// puts its first line in the owner's chat box after a `>`, and that message
/// may be of a conversation that read from outside.
pub(crate) fn quotes(line: &str) -> bool {
    line.trim_start()
        .starts_with(crate::memory_forget::QUOTE_STARTS)
}

/// Whether `text`, a message of the owner's, holds words that may not be
/// theirs: an idea of the agent's, or a line that quotes someone.
pub(crate) fn holds_anothers(text: &str, facts: &Facts<'_>) -> bool {
    holds_idea(text, facts) || text.lines().any(quotes)
}

/// Whether what `cites` quote as the owner's may be another's: out of a
/// message that holds an idea of the agent's, touching what the message shares
/// with one, however the owner changed it before they sent it, or out of a
/// line quoting someone.
pub(crate) fn cites_anothers(
    cites: &[hatchling_core::seat::Cited],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
) -> bool {
    cites.iter().any(|cited| {
        let handle = cited.handle.parse::<Handle>().ok();
        let Some(record) = handle.and_then(|handle| snapshot.get(&handle)) else {
            return false;
        };
        if !owners_message(record) {
            return false;
        }
        let said = cited.quote.as_deref();
        let reaches = |quote: &str| {
            facts
                .ideas
                .is_some_and(|ideas| ideas.reach(&record.text, quote))
        };
        if holds_idea(&record.text, facts) || said.is_some_and(reaches) {
            return true;
        }
        if !record.text.lines().any(quotes) {
            return false;
        }
        let own: Vec<_> = record.text.lines().filter(|line| !quotes(line)).collect();
        let own = plain(&own.join("\n"));
        said.is_some_and(|quote| !own.contains(&plain(quote)))
    })
}

/// Whether `record` is a message of the owner's, not shaped like a paste.
fn owners_message(record: &Record) -> bool {
    matches!(record.handle, Handle::Message { .. }) && record.origin == Origin::Owner
}

/// Whether any of `words` is what a skill's description the broker holds
/// says (WO-069): outside content, as a paste's words are.
pub(crate) fn described<'w>(facts: &Facts<'_>, words: impl IntoIterator<Item = &'w str>) -> bool {
    words
        .into_iter()
        .any(|words| facts.described.iter().any(|text| supports(text, words)))
}

/// Why a claim waits for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// It corrects what the owner approved about them, or how they want
    /// the agent to work.
    OwnersOwn,
    /// It keeps something from a conversation that read from outside, or
    /// that may be another's words: a skill's description, an idea of the
    /// agent's, or a line quoting someone.
    ReadFromOutside,
    /// The words of the agent's ideas can't be read, so it can't be told that
    /// it's none of theirs (#1458).
    IdeasUnread,
    /// The day's automatic keeps are spent.
    DayFull,
    /// It keeps the owner's words that a correction in the same run cited,
    /// and the correction was dropped (#852): kept alone, it would sit
    /// beside the memory it contradicts.
    Contested,
    /// It rests in part on what the owner said before they last curated
    /// their memory (#866), or only on what they said before what the loop
    /// has read (#806): it may be what they forgot or changed since.
    BeforeCuration,
    /// It's a lasting wish, or guidance from one, that may hold only for a
    /// time, or from a day on (WO-081): kept, it would be followed for good.
    Dated,
    /// It's a lasting wish that may go against guidance the owner approved
    /// (WO-081), or that guidance can't be read.
    AgainstGuidance,
    /// It's a lasting wish, or guidance from one, that something the owner said
    /// just before it, or since, may turn or take back (WO-081): the run wasn't
    /// given that.
    MaybeTurned,
    /// It may say the opposite of the owner's sentences it's made of
    /// ([`crate::memory_turned`]).
    MaybeOpposite,
}

/// Why a claim is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Its every source is outside content.
    OutsideOnly,
    /// It doesn't quote the owner's own message.
    NotTheOwners,
    /// It merges memories of different kinds.
    DifferentKinds,
    /// Its words don't pass the proposal check.
    Unfit,
    /// Its words hold a secret the vault holds.
    Secret,
    /// The owner said no to these words.
    Refused,
    /// A memory already says it.
    AlreadyKept,
    /// A lasting wish before it in the same run says it (#1511). That one isn't
    /// kept yet, and may only wait, so nothing else may rest on this.
    SaidTwice,
    /// It names a memory the snapshot wasn't made of.
    Unknown,
    /// A merge would retire words the memory it keeps doesn't say.
    LosesWords,
    /// Past what one run may do of its kind.
    TooMany,
    /// The owner's words it quotes don't say what it keeps (#805).
    Unsupported,
    /// It merges or asks about memories kept already, in a run that read what
    /// a conversation that read from outside left (WO-081): nothing of it
    /// could wait for the owner, and the next clean run can do it.
    LeftForClean,
}

/// The fewest words the owner's quoted words come to, for a keep or a
/// correction they support (#805): "Thanks." supports nothing.
pub const MIN_SUPPORT_WORDS: usize = 3;

/// What `cites` quotes from the owner's own messages, each with its message.
pub(crate) fn owners_words<'c, 's: 'c>(
    cites: &'c [hatchling_core::seat::Cited],
    snapshot: &'s Snapshot,
) -> impl Iterator<Item = (&'s Record, &'c str)> {
    cites.iter().filter_map(|cited| {
        let handle = cited.handle.parse::<Handle>().ok()?;
        let record = snapshot
            .get(&handle)
            .filter(|_| matches!(handle, Handle::Message { .. }))
            .filter(|record| record.origin == Origin::Owner)?;
        Some((record, cited.quote.as_deref()?))
    })
}

/// What the owner said, quoted in `cites` from their own messages, as one
/// text: what a keep or a correction rests on.
fn owners_quotes(cites: &[hatchling_core::seat::Cited], snapshot: &Snapshot) -> String {
    owners_words(cites, snapshot).fold(String::new(), |mut all, (_, quote)| {
        all.push(' ');
        all.push_str(quote);
        all
    })
}

/// Whether the owner's `quoted` words support `words` (#805), by code:
///
/// - they're at least [`MIN_SUPPORT_WORDS`] words;
/// - every number in `words`, in digits or a word, is one they say, by
///   value (#838): "6" for "six", never "seven". "one" alone is left to the
///   terms, being "a" as often as a count;
/// - every other name in `words` (a capitalized word after the first, a
///   word with a digit) is in them;
/// - at least half of `words`' terms are in them (rounded up), numbers by
///   value, the rest being the third person a memory is written in.
///
/// Names and numbers are what poisoning changes.
pub(crate) fn supports(quoted: &str, words: &str) -> bool {
    unsaid(quoted, words).is_none()
}

/// Whether the owner's message `said` says some of `words`, a memory
/// (WO-081), but maybe not all: [`supports`], of words that have a term at
/// all. Words with none would be said by every message.
pub(crate) fn says_some(said: &str, words: &str) -> bool {
    !terms(words).is_empty() && supports(said, words)
}

/// Whether the owner's message `said` says `words`, a memory (WO-081), so
/// that it's deleted with it when they forget that.
///
/// Every term of the memory stands in one passage of it, two neighbouring
/// sentences, numbers by value and words by their stem: "I like tea" says
/// "The owner likes tea". Half of them, enough to keep a memory the owner
/// was asked about, isn't enough to delete what they wrote: "My sister likes
/// gymnastics" would go with the tea. Terms all over a long message say
/// nothing together either.
///
/// One or two terms are in much that isn't it, so then the passage has to
/// say nothing else ([`FEW_TERMS`]): "I'm vegetarian" says "The user is
/// vegetarian", and "Book a vegetarian place for Ana" doesn't.
pub(crate) fn says_all(said: &str, words: &str) -> bool {
    has_all(said, words, |few, terms, said| {
        !few || said.iter().all(|word| terms.contains(word))
    })
}

/// Whether a passage of `said` has every term of `words` in it, whatever
/// else it says: less than [`says_all`] of a memory of few terms.
pub(crate) fn mentions_all(said: &str, words: &str) -> bool {
    has_all(said, words, |_, _, _| true)
}

/// What each term of `words` begins with, however it ends: a text without
/// it says that term nowhere. Empty, as in every text, for a number, which
/// a word may say as well. None for what an apostrophe leaves, which
/// [`has_all`] doesn't look for either: "I got a cat" says "I've got a cat".
pub(crate) fn begins_of(words: &str) -> Vec<String> {
    let begins = |term: &String| {
        if number(term).is_some() {
            return String::new();
        }
        crate::said_rank::without_ending(term).to_owned()
    };
    terms(words)
        .iter()
        .filter(|term| !LEFT_BY_APOSTROPHES.contains(&term.as_str()))
        .map(begins)
        .collect()
}

/// A memory of fewer terms than this is said only by a passage that says
/// nothing else.
const FEW_TERMS: usize = 3;

/// What an apostrophe leaves of "I'm", "I've", "I'll", "you're" and "I'd":
/// it says nothing. Of "don't" it leaves what says something.
pub(crate) const LEFT_BY_APOSTROPHES: [&str; 5] = ["m", "ve", "ll", "re", "d"];

/// The terms of a text, each by its stem and a number by its value.
pub(crate) type Stems = std::collections::BTreeSet<String>;

/// The terms of `text` but those that are in `but`, as they're written.
pub(crate) fn stems(text: &str, but: &[&str]) -> Stems {
    terms(text)
        .iter()
        .filter(|term| !but.contains(&term.as_str()))
        .map(|term| crate::said_rank::without_ending(&compared(term)).to_owned())
        .collect()
}

/// Whether a passage of `said` has every term of `words` in it, and `alone`
/// says so, given whether those are few, them, and the passage's own.
fn has_all(said: &str, words: &str, alone: impl Fn(bool, &Stems, &Stems) -> bool) -> bool {
    let stems = |text: &str| stems(text, &LEFT_BY_APOSTROPHES);
    let terms = stems(words);
    !terms.is_empty()
        && crate::said_rank::passages(said).iter().any(|passage| {
            let said = stems(passage);
            terms.is_subset(&said) && alone(terms.len() < FEW_TERMS, &terms, &said)
        })
}

/// What of `words` the owner's `quoted` words don't say, by
/// [`supports`]' rules (#1110).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unsaid {
    /// They're fewer than [`MIN_SUPPORT_WORDS`] words.
    TooFew,
    /// Its numbers and names they don't say, as `words` writes them, each
    /// once, in order.
    Names(Vec<String>),
    /// They say every number and name, but fewer than half its terms.
    MostTerms,
}

/// What of `words` the owner's `quoted` words don't say: none when they
/// support it ([`supports`]).
pub(crate) fn unsaid(quoted: &str, words: &str) -> Option<Unsaid> {
    let said: std::collections::BTreeSet<String> = words_in(quoted).map(compared).collect();
    let count = quoted.split_whitespace().count();
    if count < MIN_SUPPORT_WORDS {
        return Some(Unsaid::TooFew);
    }
    let mut missing: Vec<String> = Vec::new();
    let mut miss = |word: &str| {
        if !missing.iter().any(|seen| seen == word) {
            missing.push(word.to_owned());
        }
    };
    for word in words_in(words).filter(|word| !word.eq_ignore_ascii_case("one")) {
        if let Some(value) = number(word) {
            if !said.contains(&value.to_string()) {
                miss(word);
            }
        }
    }
    for name in names_in(words) {
        if !said.contains(&name.to_lowercase()) {
            miss(name);
        }
    }
    if !missing.is_empty() {
        return Some(Unsaid::Names(missing));
    }
    let kept: std::collections::BTreeSet<String> =
        terms(words).iter().map(|term| compared(term)).collect();
    let found = kept.iter().filter(|term| said.contains(*term)).count();
    (found * 2 < kept.len()).then_some(Unsaid::MostTerms)
}

/// The names `words` says, by [`supports`]' rules: a capitalized word after
/// the first, or a word with a digit, that's no number. A word every memory
/// shares ("My", "The") isn't a name.
fn names_in(words: &str) -> impl Iterator<Item = &str> {
    words_in(words)
        .skip(1)
        .filter(|word| number(word).is_none())
        .filter(|word| {
            word.chars().any(|c| c.is_ascii_digit())
                || word.chars().next().is_some_and(char::is_uppercase)
        })
        .filter(|word| terms(&word.to_lowercase()).len() == 1)
}

/// Whether the owner's `quoted` words name `words`, a memory (WO-068):
/// naming, not stating, what a forget at their word needs where a keep
/// needs [`supports`]. They name it when they say at least one of its
/// numbers (by value, as [`supports`] counts them) or names and nothing it
/// doesn't say besides, but how they ask; or two of its terms, or half of
/// them (rounded up) when it has fewer.
///
/// Words that point back at what was said aren't naming (#1156): "forget
/// that one", "forget those two". So a number they say names it alone only
/// in digits ("number 1"); one said as a word ("level three") counts only
/// beside another of its terms, and their "one" is never a number. Nor is
/// their asking to forget a term: "forget that one" doesn't name "They
/// forget birthdays."
pub(crate) fn names(quoted: &str, words: &str) -> bool {
    // Their words, and the numbers they say as words, apart.
    let mut said = std::collections::BTreeSet::new();
    let mut spoken = std::collections::BTreeSet::new();
    for word in words_in(quoted) {
        let lower = word.to_lowercase();
        if ASKING.contains(&lower.as_str()) {
            continue;
        }
        match number(word) {
            Some(value) if word.chars().all(|c| c.is_ascii_digit()) => {
                said.insert(value.to_string());
            }
            Some(value) if lower != "one" => {
                spoken.insert(value.to_string());
            }
            _ => {
                said.insert(lower);
            }
        }
    }
    let kept: std::collections::BTreeSet<String> =
        terms(words).iter().map(|term| compared(term)).collect();
    let a_number = words_in(words)
        .filter(|word| !word.eq_ignore_ascii_case("one"))
        .filter_map(number)
        .any(|value| said.contains(&value.to_string()));
    let a_name = names_in(words).any(|name| said.contains(&name.to_lowercase()));
    // Alone, only when the rest of what they asked is in it too: "forget
    // the 3 o'clock meeting" doesn't name "Never send more than 3 emails a
    // day." by its 3, though "forget the 3 o'clock" names "The meeting is
    // at 3 o'clock.".
    let all_in_it = said
        .iter()
        .chain(&spoken)
        .filter(|word| !NOT_NAMING.contains(&word.as_str()) && !terms(word).is_empty())
        .all(|word| kept.contains(word));
    if (a_number || a_name) && all_in_it {
        return true;
    }
    let plain = kept.iter().filter(|term| said.contains(*term)).count();
    let beside = if plain > 0 {
        kept.iter()
            .filter(|term| !said.contains(*term) && spoken.contains(*term))
            .count()
    } else {
        0
    };
    let found = plain + beside;
    found >= 2 || (found > 0 && found * 2 >= kept.len())
}

/// The owner's words that ask to forget, never a memory's term when
/// they're checked for naming it (#1156).
const ASKING: [&str; 10] = [
    "forget",
    "forgot",
    "forgotten",
    "delete",
    "remove",
    "erase",
    "wipe",
    "rid",
    "remember",
    "remembering",
];

/// The owner's words that ask, point or are polite, never what a memory is
/// about when a number or a name of it names it alone.
const NOT_NAMING: &[&str] = &[
    "please",
    "pls",
    "thanks",
    "thank",
    "ok",
    "okay",
    "hey",
    "actually",
    "also",
    "about",
    "what",
    "all",
    "everything",
    "anything",
    "one",
    "memory",
    "memories",
    "thing",
    "things",
    "stuff",
    "info",
    "bit",
    "part",
    "now",
    "just",
    "can",
    "could",
    "would",
    "get",
    "stop",
    "don",
    "t",
    "do",
    "no",
    "longer",
    "not",
    "anymore",
    "again",
    "number",
    "said",
    "told",
    "tell",
    "know",
];

/// The words of `text`: its runs of letters and digits.
fn words_in(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// A word as the support check compares it: lowercase, and a number by its
/// value (#838).
fn compared(word: &str) -> String {
    number(word).map_or_else(|| word.to_lowercase(), |value| value.to_string())
}

/// The value `word` says, in digits or as a number word ("six", "forty",
/// "hundred"); none when it's no number.
pub(crate) fn number(word: &str) -> Option<u64> {
    const UNITS: [&str; 21] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    const MORE: [(&str, u64); 9] = [
        ("thirty", 30),
        ("forty", 40),
        ("fifty", 50),
        ("sixty", 60),
        ("seventy", 70),
        ("eighty", 80),
        ("ninety", 90),
        ("hundred", 100),
        ("thousand", 1000),
    ];
    if !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit()) {
        return word.parse().ok();
    }
    let lower = word.to_lowercase();
    UNITS
        .iter()
        .position(|unit| *unit == lower)
        .and_then(|value| u64::try_from(value).ok())
        .or_else(|| {
            MORE.iter()
                .find(|(named, _)| *named == lower)
                .map(|(_, value)| *value)
        })
}

/// Whether `kept`, a memory's words, already says all of `words` (#851):
/// every term of `words` is one of its terms, names and numbers by value.
/// "Pepper is the owner's cat." is said by "The user's cat is named
/// Pepper."; "green apples" isn't by "green tea". Words with no terms say
/// nothing new, but aren't said either. "They don't eat nuts." has every term
/// of "They eat nuts." and says the opposite (#1480).
pub(crate) fn says_already(kept: &str, words: &str) -> bool {
    holds_all(kept, words) && !crate::memory_turned::opposed(kept, words)
}

/// Whether every term of `words`, and there is one, is a term of `kept`,
/// whatever either says with them.
fn holds_all(kept: &str, words: &str) -> bool {
    let new = compared_terms(words);
    !new.is_empty() && new.is_subset(&compared_terms(kept))
}

/// The [`terms`] of `words`, names and numbers by value.
pub(crate) fn compared_terms(words: &str) -> std::collections::BTreeSet<String> {
    terms(words).iter().map(|term| compared(term)).collect()
}

/// The most merges one run applies, and those that follow it (#1458).
pub const MAX_MERGES_PER_RUN: usize = 4;

/// The most memories one run puts to the owner to confirm, and those that
/// follow it (#1458).
pub const MAX_CHECKS_PER_RUN: usize = 3;

/// The words that say what a memory is about: lowercase, letters and digits,
/// without the words every memory shares ("the", "owner", ...).
pub(crate) fn terms(words: &str) -> std::collections::BTreeSet<String> {
    const SHARED: [&str; 40] = [
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "have", "he", "her",
        "his", "i", "in", "is", "it", "its", "me", "my", "of", "on", "or", "owner", "owners", "s",
        "she", "that", "the", "their", "they", "this", "to", "user", "was", "we", "with", "you",
    ];
    let mut terms: std::collections::BTreeSet<String> = self::words(words).into_iter().collect();
    terms.retain(|word| !SHARED.contains(&word.as_str()));
    terms
}

/// The words of `text`, in order: lowercase, letters and digits.
pub(crate) fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// What the rule makes of one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Applied without asking.
    Apply,
    /// Waits for the owner.
    Wait(Waits),
    /// Never applied.
    Drop(Dropped),
}

/// One claim, as the rule judged it: for a correct or a keep, the
/// proposal apply keeps, or puts to the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// The claim.
    pub claim: LoopClaim,
    /// What's made of it.
    pub verdict: Verdict,
    /// What a correct or a keep would keep.
    pub proposal: Option<crate::memory_proposal::Checked>,
    /// When the owner said it, in Unix seconds, of a lasting wish kept in
    /// their own words ([`crate::memory_wish`]), and of nothing else: 0 when
    /// that isn't known.
    pub said_at: Option<u64>,
    /// The memory the run said such a wish takes the place of
    /// ([`crate::memory_stead`]).
    pub stead: Option<Handle>,
    /// The run that answered the message such a wish stands in, when that's
    /// known (#1511).
    pub its_run: Option<crate::memory_wish::ItsRun>,
    /// Whether it may say the opposite of what the owner said: its card says so,
    /// whatever else it waits for ([`crate::memory_turned`]).
    pub opposite: bool,
    /// Whether any of what it rests on was said in a call, as far as is known.
    pub in_call: bool,
}

/// What `kind` is called where the proposal check reads it.
const fn kind_said(kind: Option<MemoryKind>) -> &'static str {
    match kind {
        // A memory kept before kinds were is the owner's: the strictest.
        Some(MemoryKind::Owner) | None => "owner",
        Some(MemoryKind::Guidance) => "guidance",
        Some(MemoryKind::Work) => "work",
        Some(MemoryKind::Pointer) => "pointer",
    }
}

/// What a keep's kind is called where the proposal check reads it.
const fn keep_said(kind: Kind) -> &'static str {
    match kind {
        Kind::Owner => "owner",
        Kind::Guidance => "guidance",
        Kind::Work => "work",
        Kind::Pointer => "pointer",
    }
}

/// The memory `said` names, if the snapshot was made of it.
fn memory<'a>(said: &str, facts: &Facts<'a>) -> Option<&'a (String, MemoryItem)> {
    facts.given.memories.get(&said.parse::<Handle>().ok()?)
}

/// `checked`, what the proposal check made of a claim, through the owner's
/// refusals.
fn proposal_of(
    checked: Result<crate::memory_proposal::Checked, Unfit>,
    facts: &Facts<'_>,
) -> Result<crate::memory_proposal::Checked, Dropped> {
    let proposal = checked.map_err(|unfit| match unfit {
        Unfit::Words | Unfit::Said(_) | Unfit::Dated(_) => Dropped::Unfit,
    })?;
    if (facts.refused)(&proposal) {
        return Err(Dropped::Refused);
    }
    Ok(proposal)
}

/// Whether one of `texts` holds a secret the vault holds. It's asked last, and
/// once for a finding: only of what would be kept or shown.
fn holds_secret(texts: &[&str], facts: &Facts<'_>) -> bool {
    let holds = |text: &str| Ok((facts.holds_secret)(text));
    crate::said::one_holds_secret(texts, holds).unwrap_or(true)
}

/// What the rule makes of a claim: its verdict, and for a correct or a
/// keep, what it would keep.
type Ruling = (Verdict, Option<crate::memory_proposal::Checked>);

/// The rule for a merge of `memories`: one kind, or dropped.
fn judge_merge(memories: &[String], keep: &str, facts: &Facts<'_>) -> Ruling {
    let mut kinds = Vec::with_capacity(memories.len());
    let mut owners = false;
    for said in memories {
        let Some((_, item)) = memory(said, facts) else {
            return (Verdict::Drop(Dropped::Unknown), None);
        };
        kinds.push(item.record.as_ref().and_then(|record| record.kind));
        owners |= item.approved_by_owner();
    }
    if kinds.iter().any(|kind| Some(kind) != kinds.first()) {
        return (Verdict::Drop(Dropped::DifferentKinds), None);
    }
    // Words the owner approved are never retired for the agent's own.
    let Some((_, kept)) = memory(keep, facts) else {
        return (Verdict::Drop(Dropped::Unknown), None);
    };
    if owners && !kept.approved_by_owner() {
        return (Verdict::Drop(Dropped::NotTheOwners), None);
    }
    // A duplicate says nothing the kept memory doesn't: a merge retires
    // only words that stay said, and not their opposite.
    let says = terms(&kept.content);
    for said in memories {
        let Some((_, item)) = memory(said, facts) else {
            return (Verdict::Drop(Dropped::Unknown), None);
        };
        if !terms(&item.content).is_subset(&says)
            || crate::memory_turned::opposed(&kept.content, &item.content)
        {
            return (Verdict::Drop(Dropped::LosesWords), None);
        }
    }
    (Verdict::Apply, None)
}

/// The rule for a correct of `said` to `words`: the owner's own words, and
/// what they approved about them, or how they want it to work, waits.
fn judge_correct(
    said: &str,
    words: &str,
    cites: &[hatchling_core::seat::Cited],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
    keeps_left: &mut usize,
) -> Ruling {
    let Some((_, old)) = memory(said, facts) else {
        return (Verdict::Drop(Dropped::Unknown), None);
    };
    if !quotes_the_owner(cites, snapshot) {
        return (Verdict::Drop(Dropped::NotTheOwners), None);
    }
    if !supports(&owners_quotes(cites, snapshot), words) {
        return (Verdict::Drop(Dropped::Unsupported), None);
    }
    let record = old.record.as_ref();
    let kind = record.and_then(|record| record.kind);
    let asked = Asked {
        content: words,
        kind: Some(kind_said(kind)),
        why: record.and_then(|record| record.why.as_deref()),
        how_to_apply: record.and_then(|record| record.how_to_apply.as_deref()),
        // The corrected words may be about something else: the index shows
        // them until a run describes them again.
        description: None,
        check_by: None,
        absence: record.is_some_and(|record| record.absence),
        supersedes: None,
    };
    let checked = crate::memory_proposal::check_as_kept(&asked, facts.now);
    let mut proposal = match proposal_of(checked, facts) {
        Ok(proposal) => proposal,
        Err(dropped) => return (Verdict::Drop(dropped), None),
    };
    if holds_secret(&proposal.said(), facts) {
        return (Verdict::Drop(Dropped::Secret), None);
    }
    // By the store's own id, as a correction the agent asks for names it.
    proposal.supersedes = Some(Replaced {
        id: old.id.to_string(),
        content: old.content.clone(),
    });
    // Whose words they may be comes first: the owner is told that.
    let verdict =
        if facts.tainted || described(facts, [words]) || cites_anothers(cites, snapshot, facts) {
            Verdict::Wait(Waits::ReadFromOutside)
        } else if crate::memory_keep::owners_own(old) {
            Verdict::Wait(Waits::OwnersOwn)
        } else if facts.ideas.is_none() {
            Verdict::Wait(Waits::IdeasUnread)
        } else if *keeps_left == 0 {
            Verdict::Wait(Waits::DayFull)
        } else {
            // It's kept automatically, so it's one of the day's, as a keep is.
            *keeps_left -= 1;
            Verdict::Apply
        };
    (verdict, Some(proposal))
}

/// Whether another's words were read beside the owner's: a paste, or a
/// skill's description may have been (WO-069), or an idea of the agent's or a
/// line quoting someone (#1458).
fn read_beside(snapshot: &Snapshot, facts: &Facts<'_>) -> bool {
    !facts.described.is_empty()
        || snapshot.records().any(|record| {
            record.origin == Origin::Outside
                || (owners_message(record) && holds_anothers(&record.text, facts))
        })
}

/// The rule for a keep of `asked`, citing `cites`: the owner's own words,
/// from a clean conversation, inside the day's.
fn judge_keep(
    asked: &Asked<'_>,
    cites: &[hatchling_core::seat::Cited],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
    beside: &dyn Fn() -> bool,
    keeps_left: &mut usize,
) -> Ruling {
    if !quotes_the_owner(cites, snapshot) {
        return (Verdict::Drop(Dropped::NotTheOwners), None);
    }
    let quoted = owners_quotes(cites, snapshot);
    if !supports(&quoted, asked.content) {
        return (Verdict::Drop(Dropped::Unsupported), None);
    }
    let checked = crate::memory_proposal::check(asked, facts.now);
    let mut proposal = match proposal_of(checked, facts) {
        Ok(proposal) => proposal,
        Err(dropped) => return (Verdict::Drop(dropped), None),
    };
    // Why, and when it applies, are the loop's words, and a later run is
    // given them too. Where another's words were read beside the owner's,
    // they may be those reworded, unless the owner said them.
    let reasons_pasted = [&proposal.why, &proposal.how_to_apply]
        .into_iter()
        .flatten()
        .any(|reason| !supports(&quoted, reason))
        && beside();
    // Of a search's nothing is seen here, and most memories have nothing to do
    // with it: the reasons the owner didn't give go, and what they said is
    // kept.
    if facts.holds_others && !reasons_pasted {
        for reason in [&mut proposal.why, &mut proposal.how_to_apply] {
            *reason = reason.take().filter(|reason| supports(&quoted, reason));
        }
    }
    // A memory that says it, word for word or in other words (#851).
    if facts.given.memories.values().any(|(_, item)| {
        item.content.trim() == proposal.content || says_already(&item.content, &proposal.content)
    }) {
        return (Verdict::Drop(Dropped::AlreadyKept), None);
    }
    if holds_secret(&proposal.said(), facts) {
        return (Verdict::Drop(Dropped::Secret), None);
    }
    // What a skill's description says, in its words or its reasons, is
    // its signer's (WO-069).
    let from_description = described(
        facts,
        [
            Some(proposal.content.as_str()),
            proposal.why.as_deref(),
            proposal.how_to_apply.as_deref(),
            proposal.description.as_deref(),
        ]
        .into_iter()
        .flatten(),
    );
    // Nor may they say what an idea of the agent's does, whatever it's kept
    // from: an idea the owner changed isn't seen beside their words.
    let from_idea = [&proposal.why, &proposal.how_to_apply]
        .into_iter()
        .flatten()
        .any(|reason| facts.ideas.is_some_and(|ideas| ideas.say(reason)));
    let verdict = if facts.tainted
        || reasons_pasted
        || from_description
        || from_idea
        || cites_anothers(cites, snapshot, facts)
    {
        Verdict::Wait(Waits::ReadFromOutside)
    } else if facts.ideas.is_none() {
        Verdict::Wait(Waits::IdeasUnread)
    } else if *keeps_left == 0 {
        Verdict::Wait(Waits::DayFull)
    } else {
        *keeps_left -= 1;
        Verdict::Apply
    };
    (verdict, Some(proposal))
}

/// The rule for asking the owner about the memory `said`, for `why`: the
/// loop's own words, which its page shows them and its record keeps, so they
/// hold no secret, as said or as shown.
fn judge_check(said: &str, why: &str, facts: &Facts<'_>) -> Verdict {
    if holds_secret(&[why, &crate::memory_apply::reason_shown(why)], facts) {
        Verdict::Drop(Dropped::Secret)
    } else if facts.tainted {
        Verdict::Drop(Dropped::LeftForClean)
    } else if memory(said, facts).is_none() {
        Verdict::Drop(Dropped::Unknown)
    } else {
        Verdict::Apply
    }
}

/// The rule for one grounded claim. Of a run that read what a conversation
/// that read from outside left, all it finds waits for the owner, or isn't
/// done.
fn judge_one(
    claim: &LoopClaim,
    snapshot: &Snapshot,
    facts: &Facts<'_>,
    beside: &dyn Fn() -> bool,
    keeps_left: &mut usize,
) -> Ruling {
    match claim {
        LoopClaim::Merge { .. } if facts.tainted => (Verdict::Drop(Dropped::LeftForClean), None),
        LoopClaim::Merge { memories, keep, .. } => judge_merge(memories, keep, facts),
        LoopClaim::Check {
            memory: said, why, ..
        } => (judge_check(said, why, facts), None),
        LoopClaim::Correct {
            memory: said,
            words,
            cites,
        } => judge_correct(said, words, cites, snapshot, facts, keeps_left),
        LoopClaim::Keep {
            words,
            kind,
            why,
            how_to_apply,
            cites,
        } => {
            let asked = Asked {
                content: words,
                kind: Some(keep_said(*kind)),
                why: why.as_deref(),
                how_to_apply: how_to_apply.as_deref(),
                description: None,
                check_by: None,
                absence: false,
                supersedes: None,
            };
            judge_keep(&asked, cites, snapshot, facts, beside, keeps_left)
        }
    }
}

/// A run's claims being judged: what those before one of them came to.
struct Judging<'a> {
    snapshot: &'a Snapshot,
    facts: &'a Facts<'a>,
    /// How many more may be kept automatically today.
    keeps_left: usize,
    merges: usize,
    checks: usize,
    /// The owner's messages a dropped correction cited (#852), worked out before
    /// anything is judged ([`contested`]).
    contested: std::collections::BTreeSet<String>,
    /// The memories whose correction is one of the run's wishes too, which
    /// takes their place itself ([`is_a_wish_too`]).
    by_wish: std::collections::BTreeSet<String>,
    /// The lasting wishes that aren't dropped (WO-081).
    wished: Vec<String>,
    /// Those that wait, and why.
    waiting: Vec<(crate::memory_wish::Found, Waits)>,
    /// Whether the run was given nothing that may hold words from outside.
    unswayed: bool,
    /// Whether another's words were read beside the owner's. The same for
    /// every claim, and every message is looked through for it: once, if any
    /// claim needs it.
    beside: std::cell::OnceCell<bool>,
}

impl Judging<'_> {
    /// The rule for `claim`.
    fn claim(&mut self, claim: LoopClaim) -> Judged {
        let facts = self.facts;
        let beside = || {
            *self
                .beside
                .get_or_init(|| read_beside(self.snapshot, facts))
        };
        let (mut verdict, proposal) =
            judge_one(&claim, self.snapshot, facts, &beside, &mut self.keeps_left);
        match (&claim, verdict) {
            // Its own words say it, and stand already. One that lost the
            // wish's no on the way is dropped too: the wish is as they said it.
            (LoopClaim::Keep { words, .. }, Verdict::Apply | Verdict::Wait(_))
                if self.wished.iter().any(|wish| holds_all(wish, words)) =>
            {
                if verdict == Verdict::Apply {
                    self.keeps_left = self.keeps_left.saturating_add(1);
                }
                verdict = Verdict::Drop(Dropped::AlreadyKept);
            }
            (LoopClaim::Correct { memory, .. }, Verdict::Drop(Dropped::Unfit))
                if self.by_wish.contains(memory) =>
            {
                verdict = Verdict::Drop(Dropped::AlreadyKept);
            }
            (LoopClaim::Keep { cites, .. }, Verdict::Apply)
                if messages(cites).any(|handle| self.contested.contains(&handle)) =>
            {
                verdict = Verdict::Wait(Waits::Contested);
                // It isn't kept today: its place in the day's keeps is
                // given back.
                self.keeps_left = self.keeps_left.saturating_add(1);
            }
            (LoopClaim::Keep { cites, .. } | LoopClaim::Correct { cites, .. }, Verdict::Apply)
                if facts
                    .curated_before
                    .is_some_and(|before| cites_before(cites, before))
                    || facts
                        .read_before
                        .is_some_and(|before| rests_before(cites, before)) =>
            {
                verdict = Verdict::Wait(Waits::BeforeCuration);
                self.keeps_left = self.keeps_left.saturating_add(1);
            }
            _ => {}
        }
        let guides = proposal
            .as_ref()
            .is_some_and(|proposal| proposal.kind == MemoryKind::Guidance);
        let held = (verdict == Verdict::Apply).then(|| self.held_back(&claim, guides));
        if let Some(waits) = held.flatten() {
            verdict = Verdict::Wait(waits);
            self.keeps_left = self.keeps_left.saturating_add(1);
        }
        let opposite = self.opposite(&claim, proposal.as_ref());
        if opposite {
            verdict = self.waits_as_opposite(verdict);
        }
        if verdict == Verdict::Apply {
            let spent = match claim {
                LoopClaim::Merge { .. } => Some((&mut self.merges, MAX_MERGES_PER_RUN)),
                LoopClaim::Check { .. } => Some((&mut self.checks, MAX_CHECKS_PER_RUN)),
                LoopClaim::Correct { .. } | LoopClaim::Keep { .. } => None,
            };
            if let Some((spent, most)) = spent {
                if *spent < most {
                    *spent += 1;
                } else {
                    verdict = Verdict::Drop(Dropped::TooMany);
                }
            }
        }
        let proposal = proposal.filter(|_| !matches!(verdict, Verdict::Drop(_)));
        let in_call = crate::memory_wish::cites_a_call(&claim, facts);
        Judged {
            claim,
            verdict,
            proposal,
            said_at: None,
            stead: None,
            its_run: None,
            opposite,
            in_call,
        }
    }

    /// Whether `proposal`, made of `claim`, may say the opposite of what the
    /// owner said.
    fn opposite(
        &self,
        claim: &LoopClaim,
        proposal: Option<&crate::memory_proposal::Checked>,
    ) -> bool {
        let (LoopClaim::Keep { cites, .. } | LoopClaim::Correct { cites, .. }) = claim else {
            return false;
        };
        proposal
            .is_some_and(|proposal| crate::memory_turned::turned(proposal, cites, self.snapshot))
    }

    /// `verdict`, of a claim that may say the opposite of what the owner said:
    /// it waits, for that when nothing but a full day has it wait already.
    const fn waits_as_opposite(&mut self, verdict: Verdict) -> Verdict {
        match verdict {
            Verdict::Apply => {
                self.keeps_left = self.keeps_left.saturating_add(1);
                Verdict::Wait(Waits::MaybeOpposite)
            }
            Verdict::Wait(Waits::DayFull) => Verdict::Wait(Waits::MaybeOpposite),
            Verdict::Wait(_) | Verdict::Drop(_) => verdict,
        }
    }

    /// Why `claim`, which would be kept, waits as a lasting wish does (WO-081):
    /// one of its message waits, or it `guides` the agent and that wish would.
    /// What isn't guidance waits only when it's quoted from the wish itself.
    fn held_back(&self, claim: &LoopClaim, guides: bool) -> Option<Waits> {
        let (LoopClaim::Keep { cites, .. } | LoopClaim::Correct { cites, .. }) = claim else {
            return None;
        };
        let rests_on = |wish: &crate::memory_wish::Found| {
            let message = wish.message.to_string();
            cites.iter().any(|cited| {
                let quoted = cited.quote.as_deref().unwrap_or_default();
                let said = wish.words.contains(quoted) || quoted.contains(&wish.words);
                cited.handle == message && (guides || said)
            })
        };
        let wish = self.waiting.iter().find(|(wish, _)| rests_on(wish));
        wish.map(|(_, waits)| *waits).or_else(|| {
            guides
                .then(|| crate::memory_wish::guidance_waits(cites, self.snapshot, self.facts))
                .flatten()
        })
    }

    /// The one of the wishes `before` that this run is to keep and that `found`
    /// says once more (#1511): the last one that has to do with it. Said again
    /// after one that may go against it, it's meant again. None when each takes
    /// the place of a different memory: only `found` says so of its own.
    fn says_again<'b>(
        before: &'b mut [Judged],
        found: &crate::memory_wish::Found,
    ) -> Option<&'b mut Judged> {
        let words = |judged: &Judged| match &judged.claim {
            LoopClaim::Keep { words, .. } => words.clone(),
            LoopClaim::Merge { .. } | LoopClaim::Correct { .. } | LoopClaim::Check { .. } => {
                String::new()
            }
        };
        before
            .iter_mut()
            .filter(|wish| !matches!(wish.verdict, Verdict::Drop(_)))
            .rfind(|wish| crate::memory_wish::may_oppose(&found.words, &words(wish)))
            .filter(|wish| {
                wish.verdict == Verdict::Apply
                    && crate::memory_once::same(&words(wish), &found.words)
                    && (found.replaces.is_none()
                        || wish.stead.is_none()
                        || wish.stead == found.replaces)
            })
    }

    /// The rule for the lasting wish `found`, after those `before` it.
    fn wish(&mut self, found: &crate::memory_wish::Found, before: &mut [Judged]) -> Judged {
        let beside = crate::memory_wish::Beside {
            unswayed: self.unswayed,
            contested: self.contested.contains(&found.message.to_string()),
        };
        let left = self.keeps_left;
        let mut judged = crate::memory_wish::judge(
            found,
            self.snapshot,
            self.facts,
            beside,
            &mut self.keeps_left,
        );
        let is_dropped = matches!(judged.verdict, Verdict::Drop(_));
        if let Some(first) = Self::says_again(before, found).filter(|_| !is_dropped) {
            // What only this one says it takes the place of, the first takes, but
            // for one the owner would have been asked about. That the day is full
            // is asked last, and the first has its place in it.
            if matches!(
                judged.verdict,
                Verdict::Apply | Verdict::Wait(Waits::DayFull)
            ) {
                first.stead = first.stead.take().or_else(|| judged.stead.take());
            }
            self.keeps_left = left;
            judged.verdict = Verdict::Drop(Dropped::SaidTwice);
            judged.proposal = None;
        }
        if !matches!(judged.verdict, Verdict::Drop(_)) {
            self.wished.push(found.words.clone());
        }
        if let Verdict::Wait(waits) = judged.verdict {
            self.waiting.push((found.clone(), waits));
        }
        judged
    }
}

/// Whether `claim`, a correction among `claims`, is one of `wishes` said once
/// more.
///
/// So it is when it's of the same message alone, in the same words, in the place
/// of the same memory, and the wish may take that place without asking. Not when
/// the wish may come to nothing: it's dropped, or may be as said twice, or more
/// of the run changes that memory.
fn is_a_wish_too(
    claim: &LoopClaim,
    claims: &[LoopClaim],
    wishes: &[crate::memory_wish::Found],
    facts: &Facts<'_>,
) -> bool {
    let LoopClaim::Correct {
        memory,
        words,
        cites,
    } = claim
    else {
        return false;
    };
    // Of two that say it, one may be dropped as said twice.
    let mut so_said = wishes
        .iter()
        .filter(|wish| crate::memory_once::same(&wish.words, words));
    let (Some(wish), None) = (so_said.next(), so_said.next()) else {
        return false;
    };
    let message = wish.message.to_string();
    let replaces = |wish: &crate::memory_wish::Found| {
        let older = wish.replaces.as_ref().map(ToString::to_string);
        older.as_ref() == Some(memory)
    };
    let changes = |claim: &&LoopClaim| match claim {
        LoopClaim::Merge { memories, .. } => memories.contains(memory),
        LoopClaim::Correct { memory: other, .. } => other == memory,
        LoopClaim::Check { .. } | LoopClaim::Keep { .. } => false,
    };
    replaces(wish)
        && wishes.iter().filter(|wish| replaces(wish)).count() == 1
        && claims.iter().filter(changes).count() == 1
        && messages(cites).all(|cited| cited == message)
        && crate::memory_wish::may_take_its_place(wish, facts)
}

/// The owner's messages that a correction among `claims` cites and that's
/// dropped (#852). What's left of the day has no part in that.
///
/// Not one that's a wish of the run's too, and dropped as unfit: a wish may
/// start "from today on", where a correction may not. The wish takes the older
/// one's place itself: the second set names those older ones.
fn contested(
    claims: &[LoopClaim],
    wishes: &[crate::memory_wish::Found],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
) -> (
    std::collections::BTreeSet<String>,
    std::collections::BTreeSet<String>,
) {
    let mut contested = std::collections::BTreeSet::new();
    let mut by_wish = std::collections::BTreeSet::new();
    for claim in claims {
        if let LoopClaim::Correct {
            memory: said,
            words,
            cites,
        } = claim
        {
            let (verdict, _) = judge_correct(said, words, cites, snapshot, facts, &mut 0);
            let its_wish_stands = verdict == Verdict::Drop(Dropped::Unfit)
                && is_a_wish_too(claim, claims, wishes, facts);
            if its_wish_stands {
                by_wish.insert(said.clone());
            } else if matches!(verdict, Verdict::Drop(_)) {
                contested.extend(messages(cites));
            }
        }
    }
    (contested, by_wish)
}

/// The rule for each claim in `checked` and each lasting wish of `wishes`.
///
/// They're in the order apply takes them: merges, corrections, wishes, keeps,
/// then checks; those outside only last. The wishes are judged first: so no
/// other takes a wish's place in the day's, and a correction waits when a wish
/// of its message does.
#[must_use]
pub fn judge(
    checked: Checked<LoopClaim>,
    wishes: &[crate::memory_wish::Found],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
) -> Vec<Judged> {
    let order = |claim: &LoopClaim| match claim {
        LoopClaim::Merge { .. } => 0,
        LoopClaim::Correct { .. } => 1,
        LoopClaim::Keep { .. } => 2,
        LoopClaim::Check { .. } => 3,
    };
    let mut grounded = checked.grounded;
    grounded.sort_by_key(order);
    let after = grounded.split_off(grounded.partition_point(|claim| order(claim) < 2));
    let (contested, by_wish) = contested(&grounded, wishes, snapshot, facts);
    let mut judging = Judging {
        snapshot,
        facts,
        keeps_left: facts.keeps_left,
        merges: facts.before.merged,
        checks: facts.before.asked,
        contested,
        by_wish,
        wished: Vec::new(),
        waiting: Vec::new(),
        unswayed: !wishes.is_empty() && crate::memory_wish::unswayed(snapshot, facts),
        beside: std::cell::OnceCell::new(),
    };
    let mut first: Vec<Judged> = Vec::new();
    for wish in wishes {
        let next = judging.wish(wish, &mut first);
        first.push(next);
    }
    let mut judged = Vec::new();
    judged.extend(grounded.into_iter().map(|claim| judging.claim(claim)));
    judged.extend(first);
    judged.extend(after.into_iter().map(|claim| judging.claim(claim)));
    judged.extend(checked.outside_only.into_iter().map(|claim| Judged {
        claim,
        verdict: Verdict::Drop(Dropped::OutsideOnly),
        proposal: None,
        said_at: None,
        stead: None,
        its_run: None,
        opposite: false,
        in_call: false,
    }));
    judged
}

/// Whether every owner's message among `cites` was said before exchange
/// `before`, and there's one.
fn rests_before(cites: &[hatchling_core::seat::Cited], before: u64) -> bool {
    let mut numbers = exchanges(cites).peekable();
    numbers.peek().is_some() && numbers.all(|number| number < before)
}

/// Whether any owner's message among `cites` was said before exchange
/// `before`: what the owner forgot since may be in it, beside what they
/// said after (#866).
fn cites_before(cites: &[hatchling_core::seat::Cited], before: u64) -> bool {
    exchanges(cites).any(|number| number < before)
}

/// The exchange of each owner's message among `cites`: a handle
/// `message:<conversation>/<n>-owner` is exchange `n`. One whose number
/// doesn't read is taken as the first. The agent's replies aren't the
/// owner's words, so they don't count.
fn exchanges(cites: &[hatchling_core::seat::Cited]) -> impl Iterator<Item = u64> + '_ {
    messages(cites).filter_map(|handle| {
        let tail = handle.rsplit('/').next()?.strip_suffix("-owner")?;
        Some(tail.parse::<u64>().unwrap_or(0))
    })
}

/// The messages among `cites`, the owner's and the agent's, by handle.
fn messages(cites: &[hatchling_core::seat::Cited]) -> impl Iterator<Item = String> + '_ {
    cites
        .iter()
        .filter(|cited| cited.handle.starts_with("message:"))
        .map(|cited| cited.handle.clone())
}

/// What a run's claims came to, as the gate records it: counts, never
/// text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// Claims that would apply.
    pub apply: usize,
    /// Claims that would wait for the owner.
    pub wait: usize,
    /// Claims dropped.
    pub dropped: usize,
}

impl Tally {
    /// The tally of `judged`.
    #[must_use]
    pub fn of(judged: &[Judged]) -> Self {
        let mut tally = Self::default();
        for each in judged {
            match each.verdict {
                Verdict::Apply => tally.apply += 1,
                Verdict::Wait(_) => tally.wait += 1,
                Verdict::Drop(_) => tally.dropped += 1,
            }
        }
        tally
    }
}

#[cfg(test)]
#[path = "memory_loop_tests.rs"]
mod tests;
