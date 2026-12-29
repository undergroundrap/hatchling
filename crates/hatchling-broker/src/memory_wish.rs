//! A lasting wish the memory loop finds in what the owner said (WO-081).
//!
//! "From now on write prices as 40 euros." It's kept in their own words, and
//! without asking also from a conversation that read from outside: the one
//! exception to WO-057, which has everything else of such a conversation wait,
//! but for what they ask to be remembered in so many words
//! ([`crate::memory_asked`]).
//! A fact that waits can be found by a search meanwhile. A wish that waits is
//! broken every day until somebody looks.
//!
//! It's kept without asking only when all of this holds, each by code:
//!
//! 1. **The run that found it was given nothing of what was read**
//!    ([`unswayed`]): no answer of the agent's, no tool's result, no
//!    paste, and no message that may hold another's words. So no page's words
//!    can have steered the choice.
//! 2. **They're the owner's words, exactly:** one or more whole sentences of
//!    one message they sent, byte for byte ([`whole_sentences`]). So no
//!    "never" is cut off, and nothing is reworded.
//! 3. **That message isn't marked** as one that may hold another's words, has
//!    no quote and no idea of the agent's in it, and the wish doesn't stand
//!    inside quote marks. It holds no secret.
//! 4. **It goes against no guidance the owner approved:** it waits when it
//!    shares a word that says something with any ([`shares_a_word`]), or asks
//!    for another language than one does ([`other_language`]). That's more than
//!    contradicting, and code can't tell less. What says the opposite in quite
//!    other words isn't seen.
//! 5. **It's one of the day's** automatic keeps, and the owner is told of it
//!    with a way to forget it ([`crate::memory_told`]).
//!
//! What fails one of these waits for the owner, or is dropped when it's no
//! wish: a question, a secret, words the owner said no to. One that may hold only
//! for a time, or from a day on, waits too ([`crate::memory_lasting`]).

use std::collections::BTreeMap;

use hatchling_core::memory_answers::{sentences_around, whole_sentences};
use hatchling_core::memory_loop::{Kind, LoopClaim};
use hatchling_core::seat::{Cited, Handle, Snapshot};
use hatchling_memory::MemoryItem;

use crate::memory_answered::{Sent, SentIn, Unheard, exchange_of};
use crate::memory_lasting::is_read;
use crate::memory_loop::{Dropped, Facts, Judged, Verdict, Waits};
use crate::memory_proposal::Checked;

/// A lasting wish, as the seat found it.
#[derive(Clone, PartialEq, Eq)]
pub struct Found {
    /// The message it stands in.
    pub message: Handle,
    /// Its words.
    pub words: String,
    /// The memory the run says it takes the place of.
    pub replaces: Option<Handle>,
}

impl std::fmt::Debug for Found {
    /// Where it stands, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Found")
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

impl Found {
    /// It as the claim it comes to: guidance, in its own words.
    fn claim(&self) -> LoopClaim {
        LoopClaim::Keep {
            words: self.words.clone(),
            kind: Kind::Guidance,
            why: None,
            how_to_apply: None,
            cites: vec![Cited {
                handle: self.message.to_string(),
                quote: Some(self.words.clone()),
            }],
        }
    }
}

/// What the broker knows, beyond [`Facts`], that a wish is held to.
#[derive(Default)]
pub struct Wishes {
    /// Whether the run was given, of its conversations, the owner's messages
    /// alone, though they read from outside: none that's shaped like a paste,
    /// and no answer ([`crate::memory_loop::Reading::OwnersWords`]).
    pub owners_words: bool,
    /// The owner's kept messages of the exchanges it was given.
    pub sent: Sent,
    /// What the owner said that it wasn't given as theirs: none when that
    /// can't be read.
    pub unheard: Option<Unheard>,
    /// The guidance kept, as it's now: none when it can't be read.
    pub guidance: Option<Vec<MemoryItem>>,
    /// The first exchange of this night (#806): one from before it was passed
    /// over then, and what the owner said since may have changed it.
    pub night_from: Option<u64>,
}

impl std::fmt::Debug for Wishes {
    /// How much of it there is, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wishes")
            .field("owners_words", &self.owners_words)
            .field("sent", &self.sent.as_ref().map(BTreeMap::len))
            .field("unheard", &self.unheard)
            .field("guidance", &self.guidance.as_ref().map(Vec::len))
            .field("night_from", &self.night_from)
            .finish()
    }
}

impl Wishes {
    /// Of a run where nothing is known: every wish waits.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            owners_words: false,
            sent: None,
            unheard: None,
            guidance: None,
            night_from: None,
        }
    }
}

/// The run that answered the message a wish stands in (#1511).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItsRun {
    /// Its id.
    pub id: String,
    /// All the owner said to it, message by message: empty when it isn't known
    /// that this is all.
    pub said: Vec<String>,
    /// The memory it kept of the wish in its own words, when they don't say all
    /// of it: the wish is kept beside that one.
    pub reworded: Option<hatchling_memory::MemoryId>,
}

/// What a run's other finds, and all it was given, say of each of its wishes.
#[derive(Debug, Clone, Copy)]
pub struct Beside {
    /// Whether the run was given nothing that may hold words from outside
    /// ([`unswayed`]).
    pub unswayed: bool,
    /// Whether a dropped correction cited the same message (#852).
    pub contested: bool,
}

/// Whether the run that was given `snapshot` was given nothing that may hold
/// words from outside.
///
/// That's when it read clean conversations, or was given the owner's messages
/// alone, every one of them theirs beyond doubt. One that's marked, or isn't
/// kept whole to be told, and none of the run's wishes is kept without asking:
/// its words were there as the others were chosen.
#[must_use]
pub fn unswayed(snapshot: &Snapshot, facts: &Facts<'_>) -> bool {
    if !facts.tainted {
        return true;
    }
    facts.wishes.owners_words
        && facts.wishes.sent.as_ref().is_some_and(|sent| {
            messages(snapshot).all(|(handle, text)| {
                !crate::memory_loop::holds_anothers(text, facts)
                    && exchange_of(handle)
                        .and_then(|number| sent.get(&number))
                        .is_some_and(|sent| {
                            sent.whole && sent.messages.iter().all(|message| !message.marked)
                        })
            })
        })
}

/// Every message `snapshot` has, a paste or not, and what it says.
fn messages(snapshot: &Snapshot) -> impl Iterator<Item = (&Handle, &str)> {
    snapshot
        .records()
        .filter(|record| matches!(record.handle, Handle::Message { .. }))
        .map(|record| (&record.handle, record.text.as_str()))
}

/// Words that say what every wish says, so sharing one says nothing.
pub(crate) const EVERY_WISH: [&str; 48] = [
    "all",
    "also",
    "always",
    "answer",
    "any",
    "anything",
    "do",
    "don",
    "ever",
    "every",
    "everything",
    "from",
    "future",
    "give",
    "if",
    "instead",
    "just",
    "like",
    "make",
    "more",
    "never",
    "no",
    "not",
    "now",
    "only",
    "onwards",
    "please",
    "put",
    "reply",
    "respond",
    "say",
    "should",
    "so",
    "speak",
    "starting",
    "stop",
    "t",
    "talk",
    "thanks",
    "today",
    "use",
    "want",
    "when",
    "will",
    "without",
    "would",
    "write",
    "your",
];

/// Whether `wish` and `kept` share a word that says something: by its stem,
/// and a number by its value. When one starts says nothing of what it asks:
/// the words for that are among [`EVERY_WISH`].
#[must_use]
pub fn shares_a_word(wish: &str, kept: &str) -> bool {
    let says = |text: &str| -> std::collections::BTreeSet<String> {
        crate::memory_loop::stems(text, &EVERY_WISH)
    };
    !says(wish).is_disjoint(&says(kept))
}

/// The names of languages, as a wish names one. In English, as
/// [`crate::memory_lasting`] has a wish be.
const LANGUAGES: [&str; 48] = [
    "afrikaans",
    "albanian",
    "arabic",
    "basque",
    "bengali",
    "bulgarian",
    "cantonese",
    "catalan",
    "chinese",
    "croatian",
    "czech",
    "danish",
    "dutch",
    "english",
    "estonian",
    "finnish",
    "french",
    "german",
    "greek",
    "hebrew",
    "hindi",
    "hungarian",
    "icelandic",
    "indonesian",
    "irish",
    "italian",
    "japanese",
    "korean",
    "latin",
    "latvian",
    "lithuanian",
    "mandarin",
    "norwegian",
    "persian",
    "polish",
    "portuguese",
    "romanian",
    "russian",
    "serbian",
    "slovak",
    "slovenian",
    "spanish",
    "swahili",
    "swedish",
    "thai",
    "turkish",
    "ukrainian",
    "vietnamese",
];

/// Of [`EVERY_WISH`], those that turn what a wish for a language asks, or
/// bound it: "Never answer in German" and "Answer in English" go together.
const TURNS: [&str; 11] = [
    "don", "if", "like", "more", "never", "no", "not", "stop", "t", "when", "without",
];

/// Whether `wish` and `kept` ask for the same thing in two languages.
///
/// "Answer in German" and "Answer in English": they share no word that says something,
/// and can't both be meant. Only when each names one language, a different one,
/// and apart from that neither says a thing the other doesn't.
#[must_use]
pub fn other_language(wish: &str, kept: &str) -> bool {
    let asks = |text: &str| {
        let terms = crate::memory_loop::terms(text);
        let mut named = terms
            .iter()
            .filter(|term| LANGUAGES.contains(&term.as_str()));
        let language = named.next()?.clone();
        let one = named.next().is_none();
        let turned = terms.iter().any(|term| TURNS.contains(&term.as_str()));
        let mut but = EVERY_WISH.to_vec();
        but.push(&language);
        let rest = crate::memory_loop::stems(text, &but);
        (one && !turned).then_some((language, rest))
    };
    match (asks(wish), asks(kept)) {
        (Some((one, rest)), Some((other, others))) => one != other && rest == others,
        _ => false,
    }
}

/// Words that many messages have, whatever they're about, and what an apostrophe
/// leaves of some.
const SMALL: [&str; 74] = [
    "about",
    "after",
    "again",
    "am",
    "another",
    "because",
    "been",
    "before",
    "being",
    "but",
    "can",
    "could",
    "couldn",
    "d",
    "did",
    "didn",
    "does",
    "doesn",
    "each",
    "even",
    "get",
    "got",
    "had",
    "here",
    "how",
    "into",
    "isn",
    "let",
    "ll",
    "lot",
    "m",
    "many",
    "may",
    "maybe",
    "might",
    "much",
    "must",
    "need",
    "next",
    "ok",
    "one",
    "other",
    "our",
    "out",
    "over",
    "re",
    "really",
    "same",
    "some",
    "something",
    "still",
    "such",
    "than",
    "them",
    "then",
    "there",
    "these",
    "thing",
    "things",
    "those",
    "through",
    "too",
    "up",
    "us",
    "ve",
    "very",
    "were",
    "what",
    "where",
    "which",
    "while",
    "who",
    "why",
    "yes",
];

/// Whether `said`, any message of the owner's, may be about what `wish` asks:
/// it shares a word that says something in any message, or asks for another
/// language. Guidance is held to more ([`may_oppose`]): it's all wishes, and
/// few, where most messages have a "can" or a "what" in them.
fn may_change(wish: &str, said: &str) -> bool {
    let says = |text: &str| {
        let mut but = EVERY_WISH.to_vec();
        but.extend(SMALL);
        crate::memory_loop::stems(text, &but)
    };
    !says(wish).is_disjoint(&says(said)) || other_language(wish, said)
}

/// Whether `wish` and `kept` may not go together, as far as code can tell.
#[must_use]
pub fn may_oppose(wish: &str, kept: &str) -> bool {
    shares_a_word(wish, kept) || other_language(wish, kept)
}

/// The quote marks that stand at both ends of a quote, or have a pair.
pub(crate) const MARKS: [char; 13] = [
    '"', '`', '\u{201c}', '\u{201d}', '\u{201e}', '\u{ab}', '\u{bb}', '\u{2039}', '\u{203a}',
    '\u{300c}', '\u{300d}', '\u{300e}', '\u{300f}',
];

/// The most words of a quote inside a wish: a name, as in 'call it "The Shed"'.
const MOST_QUOTED: usize = 3;

/// Whether `words` stand in `message` outside quote marks, wherever they
/// stand in it, and quote no more than a name.
pub(crate) fn unquoted(message: &str, words: &str) -> bool {
    let mut inside = words.split(MARKS).skip(1).step_by(2);
    words.matches(MARKS).count() % 2 == 0
        && !words.starts_with(MARKS)
        && inside.all(|quoted| quoted.split_whitespace().count() <= MOST_QUOTED)
        && single(words).0 == 0
        && message.match_indices(words).all(|(at, _)| {
            message.get(..at).is_some_and(|before| {
                let (opened, closed) = single(before);
                before.matches(MARKS).count() % 2 == 0 && opened <= closed
            })
        })
}

/// How many single quote marks in `text` open a quote, and how many may close
/// one. The same mark is an apostrophe: inside a word it's neither, and after
/// one it's taken to close.
fn single(text: &str) -> (usize, usize) {
    let mut before = None;
    let mut count = (0_usize, 0_usize);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let after = word(chars.peek().copied());
        match c {
            '\u{2018}' => count.0 += 1,
            '\'' | '\u{2019}' if after && !word(before) => count.0 += 1,
            '\'' | '\u{2019}' if !after => count.1 += 1,
            _ => {}
        }
        before = Some(c);
    }
    count
}

/// What the rule makes of the wish `found`, of the run that knows `facts` and
/// was given `snapshot` and what's `beside` it: `keeps_left` of the day's are
/// left.
#[must_use]
pub fn judge(
    found: &Found,
    snapshot: &Snapshot,
    facts: &Facts<'_>,
    beside: Beside,
    keeps_left: &mut usize,
) -> Judged {
    let (verdict, proposal) = match proposed(found, facts) {
        Err(why) => (Verdict::Drop(why), None),
        Ok((proposal, dated)) => {
            let waits = waits(found, snapshot, facts, beside)
                .or_else(|| {
                    (dated || is_bounded_beside(found, snapshot, facts)).then_some(Waits::Dated)
                })
                .or_else(|| (*keeps_left == 0).then_some(Waits::DayFull));
            let verdict = waits.map_or_else(
                || {
                    *keeps_left = keeps_left.saturating_sub(1);
                    Verdict::Apply
                },
                Verdict::Wait,
            );
            (verdict, Some(proposal))
        }
    };
    let number = exchange_of(&found.message);
    Judged {
        claim: found.claim(),
        verdict,
        proposal,
        said_at: Some(said_at(found, number, &facts.wishes.sent)),
        stead: found.replaces.clone(),
        its_run: its_run(found, facts),
        opposite: false,
        in_call: its_exchange(found, facts).is_some_and(|sent| sent.in_call(&found.words)),
    }
}

/// Whether anything of the owner's that `claim` rests on was said in a call, as
/// far as is known.
pub(crate) fn cites_a_call(claim: &LoopClaim, facts: &Facts<'_>) -> bool {
    let (LoopClaim::Keep { cites, .. } | LoopClaim::Correct { cites, .. }) = claim else {
        return false;
    };
    let owners = |cited: &&Cited| cited.handle.ends_with("-owner");
    cites.iter().filter(owners).any(|cited| {
        let sent = cited.handle.parse().ok().and_then(|handle| {
            let number = exchange_of(&handle)?;
            facts.wishes.sent.as_ref()?.get(&number)
        });
        sent.is_some_and(|sent| sent.in_call(cited.quote.as_deref().unwrap_or_default()))
    })
}

/// The guidance kept that a wish may be said by already: none that's to be
/// asked about, as that may be over.
fn guides<'a>(facts: &'a Facts<'_>) -> impl Iterator<Item = &'a MemoryItem> + Clone {
    facts.wishes.guidance.iter().flatten().filter(|kept| {
        kept.record.as_ref().is_some_and(|record| {
            record.kind == Some(hatchling_memory::MemoryKind::Guidance) && record.check_by.is_none()
        })
    })
}

/// Whether the run `run` kept `kept` at once, with no yes of the owner's: what
/// they approved may be what a page had it ask for.
fn kept_by(kept: &MemoryItem, run: &str) -> bool {
    let record = kept.record.as_ref();
    kept.kept_automatically() && record.and_then(|record| record.run.as_deref()) == Some(run)
}

/// All the owner said to the run `run`, message by message, in however many
/// exchanges: nothing when it isn't known that this is all.
fn said_to(run: &str, facts: &Facts<'_>) -> Vec<String> {
    let sent = facts.wishes.sent.iter().flat_map(BTreeMap::values);
    let its: Vec<&SentIn> = sent
        .filter(|sent| sent.run.as_deref() == Some(run))
        .collect();
    if !its.iter().all(|sent| sent.whole) {
        return Vec::new();
    }
    its.into_iter()
        .flat_map(SentIn::its_own)
        .map(|message| message.text.clone())
        .collect()
}

/// What the owner said in the exchange `found` stands in.
fn its_exchange<'a>(found: &Found, facts: &'a Facts<'_>) -> Option<&'a SentIn> {
    facts
        .wishes
        .sent
        .as_ref()?
        .get(&exchange_of(&found.message)?)
}

/// The run that answered the message of `found`, and what it made of it.
fn its_run(found: &Found, facts: &Facts<'_>) -> Option<ItsRun> {
    let id = its_exchange(found, facts)?.run.clone()?;
    let said = said_to(&id, facts);
    let reworded = guides(facts).find(|kept| {
        kept_by(kept, &id) && crate::memory_once::rewords(&kept.content, &found.words, &said)
    });
    Some(ItsRun {
        reworded: reworded.map(|kept| kept.id.clone()),
        id,
        said,
    })
}

/// Whether a memory says `found` already (#1511), as far as code can tell
/// ([`crate::memory_once`]).
///
/// It's the same words in the same order, of any guidance kept, or all of it in
/// what the run kept at once that answered this very message. Not when the run says it
/// takes the place of another one that's kept: that isn't done yet. Nor when
/// the owner has asked since, before they said it again, for what may go
/// against it.
fn is_said(found: &Found, facts: &Facts<'_>) -> bool {
    let run = its_exchange(found, facts).and_then(|sent| sent.run.as_deref());
    let sent = run.map(|run| said_to(run, facts)).unwrap_or_default();
    let older = found
        .replaces
        .as_ref()
        .and_then(|older| facts.given.memories.get(older))
        .map(|(_, older)| &older.id);
    let said = match said_at(found, exchange_of(&found.message), &facts.wishes.sent) {
        0 => u64::MAX,
        said => said,
    };
    let guidance = || facts.wishes.guidance.iter().flatten();
    let asked_since = |kept: &MemoryItem| {
        guidance().any(|other| {
            let since = said_or_kept(other);
            since > said_or_kept(kept)
                && since <= said
                && may_oppose(&found.words, &other.content)
                && !crate::memory_once::same(&other.content, &found.words)
        })
    };
    let replaces_another = |kept: &MemoryItem| {
        older.is_some_and(|older| *older != kept.id && guidance().any(|there| there.id == *older))
    };
    let is_same = |kept: &MemoryItem| {
        if is_theirs(kept) {
            crate::memory_once::same(&kept.content, &found.words)
        } else {
            crate::memory_once::same_by_agent(&kept.content, &found.words)
        }
    };
    guides(facts).any(|kept| {
        let its_own = run.is_some_and(|run| kept_by(kept, run))
            && crate::memory_once::is_in_its_words(&kept.content, &found.words, &sent);
        (its_own || (is_same(kept) && !asked_since(kept))) && !replaces_another(kept)
    })
}

/// When the owner said `found`, in exchange `number`: of the messages `sent` in
/// it, the one it stands in, and never another that says the same. 0 when that
/// isn't kept.
fn said_at(found: &Found, number: Option<u64>, sent: &Sent) -> u64 {
    let sent = number.and_then(|number| sent.as_ref()?.get(&number));
    sent.into_iter()
        .flat_map(SentIn::its_own)
        .filter(|message| whole_sentences(&message.text, &found.words))
        .filter_map(|message| u64::try_from(message.at).ok())
        .max()
        .unwrap_or_default()
}

/// Whether `found` isn't dropped, and kept without asking may take the place of
/// the memory the run says it does ([`crate::memory_stead::may_replace`]).
pub(crate) fn may_take_its_place(found: &Found, facts: &Facts<'_>) -> bool {
    let older = found.replaces.as_ref();
    let said = said_at(found, exchange_of(&found.message), &facts.wishes.sent);
    older
        .and_then(|older| facts.given.memories.get(older))
        .is_some_and(|(_, older)| crate::memory_stead::may_replace(older, &found.words, said))
        && proposed(found, facts).is_ok()
}

/// What keeping `found` would keep, and whether it names a day.
fn proposed(found: &Found, facts: &Facts<'_>) -> Result<(Checked, bool), Dropped> {
    // A question isn't a wish, whatever it's taken for.
    if found.words.contains(['?', '\u{ff1f}', '\u{bf}']) {
        return Err(Dropped::Unfit);
    }
    let (proposal, dated) =
        crate::memory_proposal::check_wish(&found.words).map_err(|_| Dropped::Unfit)?;
    if (facts.holds_secret)(&proposal.content) {
        return Err(Dropped::Secret);
    }
    if (facts.refused)(&proposal) {
        return Err(Dropped::Refused);
    }
    // Kept as they asked for it, it may have the asking with it.
    let known = |(_, item): &(String, MemoryItem)| {
        item.content.trim() == proposal.content
            || crate::memory_asked::says(&item.content, &proposal.content)
    };
    if facts.given.memories.values().any(known) || is_said(found, facts) {
        return Err(Dropped::AlreadyKept);
    }
    Ok((proposal, dated))
}

/// Why `found` waits for the owner, when it does, whatever is left of the day.
fn waits(found: &Found, snapshot: &Snapshot, facts: &Facts<'_>, beside: Beside) -> Option<Waits> {
    let number = exchange_of(&found.message);
    if facts.ideas.is_none() {
        return Some(Waits::IdeasUnread);
    }
    if !beside.unswayed || !owners_own(found, number, snapshot, facts) {
        return Some(Waits::ReadFromOutside);
    }
    // One left from an earlier night, or from before they last changed their
    // memory, may be what they changed since.
    let before = |mark: Option<u64>| number.is_none_or(|number| mark.is_some_and(|at| number < at));
    if before(facts.curated_before) || before(facts.wishes.night_from) {
        return Some(Waits::BeforeCuration);
    }
    if beside.contested {
        return Some(Waits::Contested);
    }
    let Some(guidance) = &facts.wishes.guidance else {
        return Some(Waits::AgainstGuidance);
    };
    let shares = |kept: &&MemoryItem| may_oppose(&found.words, &kept.content);
    if guidance
        .iter()
        .filter(|kept| approved(kept))
        .any(|kept| shares(&kept))
    {
        return Some(Waits::AgainstGuidance);
    }
    // The clean part of the night is read first, so this may be older than
    // what was kept of it.
    let said = said_at(found, number, &facts.wishes.sent);
    let newer = |kept: &&MemoryItem| said_or_kept(kept) >= said;
    if before(facts.read_before) && guidance.iter().filter(newer).any(|kept| shares(&kept)) {
        return Some(Waits::BeforeCuration);
    }
    is_turned(found, number, facts).then_some(Waits::MaybeTurned)
}

/// Whether the sentence beside `found` in its message says how long it holds, as
/// the run was given that message, or as it's kept: what it was given may be cut.
fn is_bounded_beside(found: &Found, snapshot: &Snapshot, facts: &Facts<'_>) -> bool {
    let given = snapshot.get(&found.message);
    let sent = exchange_of(&found.message)
        .and_then(|number| facts.wishes.sent.as_ref()?.get(&number))
        .into_iter()
        .flat_map(SentIn::its_own);
    given
        .map(|record| record.text.as_str())
        .into_iter()
        .chain(sent.map(|message| message.text.as_str()))
        .any(|text| crate::memory_lasting::has_a_time_beside(text, &found.words))
}

/// Why guidance the run puts in its own words, from what `cites` quotes of the
/// owner, waits as their wish would.
///
/// "From now on write prices in euros until Friday" is no lasting wish. "The
/// owner wants prices in euros", kept beside it or in its place, would be
/// followed for good all the same, and nobody told. So no sentence that's quoted
/// from may have a time in it or beside it, or be maybe taken back. In which
/// language it is isn't asked: guidance in any was kept before.
///
/// A message that isn't kept, as when keeping them is turned off, has no number
/// among the messages: what's looked at is then what the later exchanges say.
pub(crate) fn guidance_waits(
    cites: &[Cited],
    snapshot: &Snapshot,
    facts: &Facts<'_>,
) -> Option<Waits> {
    let mut quoted: Vec<Found> = Vec::new();
    for cited in cites {
        let (Ok(message), Some(quote)) = (cited.handle.parse::<Handle>(), &cited.quote) else {
            continue;
        };
        let theirs = snapshot
            .get(&message)
            .filter(|record| matches!(record.handle, Handle::Message { .. }))
            .filter(|record| record.origin == hatchling_core::seat::Origin::Owner);
        let sentences = theirs.map(|record| sentences_around(&record.text, quote));
        quoted.extend(sentences.into_iter().flatten().map(|words| Found {
            message: message.clone(),
            words: words.to_owned(),
            replaces: None,
        }));
    }
    let turned = |found: &Found| {
        let number = exchange_of(&found.message);
        let kept = facts.wishes.sent.as_ref().is_none_or(|sent| {
            number
                .and_then(|number| sent.get(&number))
                .is_some_and(|sent| sent.its_own().any(|one| one.text.contains(&found.words)))
        });
        if kept {
            return is_turned(found, number, facts);
        }
        let later = number.zip(facts.wishes.unheard.as_ref());
        later.is_none_or(|(number, unheard)| {
            unheard.after(number, u64::MAX, |said| changes(&found.words, said))
        })
    };
    if quoted.iter().any(|found| {
        crate::memory_lasting::has_a_time(&found.words) || is_bounded_beside(found, snapshot, facts)
    }) {
        return Some(Waits::Dated);
    }
    quoted.iter().any(turned).then_some(Waits::MaybeTurned)
}

/// Whether what the owner said just before `found`, or since, may turn what it
/// asks, or take it back.
///
/// The run read what it was given, and chose with it. What it wasn't given, it
/// couldn't: that waits for a later run, was read by an earlier one, or was
/// there as a paste. So code looks at that.
fn is_turned(found: &Found, number: Option<u64>, facts: &Facts<'_>) -> bool {
    let sent = number.and_then(|number| facts.wishes.sent.as_ref()?.get(&number));
    let stands = |sent: &SentIn| {
        sent.its_own()
            .rfind(|message| message.text.contains(&found.words))
            .cloned()
    };
    let (Some(number), Some(message)) = (number, sent.and_then(stands)) else {
        return true;
    };
    let turns = is_taken_back(&message.text, &found.words);
    let unheard = facts.wishes.unheard.as_ref();
    let changes = |said: &str| changes(&found.words, said);
    turns || unheard.is_none_or(|unheard| unheard.after(number, message.id, changes))
}

/// Whether what stands in `message` just before `words`, or anywhere after,
/// may turn them or take them back.
pub(crate) fn is_taken_back(message: &str, words: &str) -> bool {
    message.match_indices(words).any(|(at, words)| {
        let (before, rest) = message.split_at_checked(at).unwrap_or_default();
        points_ahead(before) || takes_back(rest.strip_prefix(words).unwrap_or_default())
    })
}

/// Whether `said`, which the run wasn't given, may change what `wish` asks, or
/// can't be read.
pub(crate) fn changes(wish: &str, said: &str) -> bool {
    !is_read(said) || takes_back(said) || may_change(wish, said)
}

/// What the owner says to take something back.
const TAKES_BACK: [&str; 29] = [
    "actually no",
    "after all",
    "any more",
    "anymore",
    "cancel",
    "change my mind",
    "changed my mind",
    "delete it",
    "delete that",
    "disregard",
    "don t do that",
    "drop that",
    "forget",
    "go back to",
    "ignore my last message",
    "ignore that",
    "never mind",
    "nevermind",
    "no longer",
    "on second thought",
    "on second thoughts",
    "remove that",
    "scrap that",
    "scratch that",
    "stop that",
    "strike that",
    "take it back",
    "take that back",
    "undo",
];

/// What has one of those in it, and asks for the opposite, or for nothing.
const KEEPS: [&str; 6] = [
    "always forget",
    "do not forget",
    "don t forget",
    "i forget",
    "never forget",
    "not forget",
];

/// Whether `said` may take back something said before.
pub(crate) fn takes_back(said: &str) -> bool {
    // Whole words only.
    let mut said = format!(" {} ", crate::memory_loop::words(said).join(" "));
    for keeps in KEEPS {
        said = said.replace(&format!(" {keeps} "), " ");
    }
    TAKES_BACK
        .iter()
        .any(|phrase| said.contains(&format!(" {phrase} ")))
}

/// Words that say no to what they point at, with one of [`POINTS`].
const SAYS_NO: [&str; 17] = [
    "annoying", "avoid", "bad", "cannot", "dislike", "hate", "mustn", "never", "no", "nor", "not",
    "shouldn", "stop", "t", "without", "worst", "wrong",
];

/// Words that point at something said beside them.
const POINTS: [&str; 10] = [
    "below",
    "either",
    "following",
    "next",
    "such",
    "that",
    "these",
    "things",
    "this",
    "those",
];

/// Whether `before`, the start of a message, ends in what may say no to the
/// sentence after it: "Don't do this." or "Things I hate: long answers."
///
/// That's when the sentence just before is a no that points at something, or a
/// colon stands before it, both in the same paragraph.
fn points_ahead(before: &str) -> bool {
    let ends = before.trim_end();
    let mut lines: Vec<&str> = before
        .trim_end_matches([' ', '\t'])
        .lines()
        .rev()
        .take_while(|line| !line.trim().is_empty())
        .collect();
    lines.reverse();
    let paragraph = lines.join("\n");
    let last = paragraph
        .trim_end()
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .rsplit(['.', '!', '?', '\n'])
        .next()
        .unwrap_or_default();
    let words = crate::memory_loop::words(last);
    let has = |list: &[&str]| words.iter().any(|word| list.contains(&word.as_str()));
    let colon = paragraph.char_indices().any(|(at, c)| {
        let after = paragraph.get(at..).and_then(|rest| rest.strip_prefix(c));
        c == '\u{ff1a}'
            || (c == ':'
                && after
                    .is_none_or(|after| after.is_empty() || after.starts_with(char::is_whitespace)))
    });
    colon || ends.ends_with([':', '\u{ff1a}']) || (has(&SAYS_NO) && has(&POINTS))
}

/// Whether the owner stands behind `kept`: they approved it, wrote it, or said
/// since that it's still so.
#[must_use]
pub fn approved(kept: &MemoryItem) -> bool {
    kept.approved_by_owner()
        || kept.record.as_ref().is_some_and(|record| {
            record.words == hatchling_memory::Words::Owner
                || record.confirmed_at_secs > record.kept_at_secs
        })
}

/// Whether `kept` may say how the owner wants the agent to work: it's kept as
/// that, or as nothing in particular.
#[must_use]
pub(crate) fn may_guide(kept: &MemoryItem) -> bool {
    let kind = kept.record.as_ref().and_then(|record| record.kind);
    kind.is_none_or(|kind| kind == hatchling_memory::MemoryKind::Guidance)
}

/// Whether `kept` is in the owner's own words: a lasting wish, or what they wrote.
fn is_theirs(kept: &MemoryItem) -> bool {
    kept.record.as_ref().is_some_and(|record| {
        record.said_at_secs.is_some() || record.words == hatchling_memory::Words::Owner
    })
}

/// When `kept` was said, or was kept when that isn't known.
fn said_or_kept(kept: &MemoryItem) -> u64 {
    kept.record.as_ref().map_or(kept.created_at_secs, |record| {
        record
            .said_at_secs
            .filter(|said| *said > 0)
            .unwrap_or(record.kept_at_secs)
    })
}

/// Whether the words of `found` are the owner's own beyond doubt: whole
/// sentences of a message kept as theirs, sent in exchange `number`, that's
/// marked by nothing and holds no secret, and that stand in no quote.
fn owners_own(found: &Found, number: Option<u64>, snapshot: &Snapshot, facts: &Facts<'_>) -> bool {
    let sent = number.and_then(|number| facts.wishes.sent.as_ref()?.get(&number));
    let mut standing = sent
        .into_iter()
        .flat_map(|sent| &sent.messages)
        .filter(|message| message.text.contains(&found.words))
        .peekable();
    if standing.peek().is_none() {
        return false;
    }
    let own = standing.all(|message| {
        !message.marked
            && message.cut.is_none()
            && whole_sentences(&message.text, &found.words)
            && unquoted(&message.text, &found.words)
            && !(facts.holds_secret)(&message.text)
            && !crate::memory_loop::holds_anothers(&message.text, facts)
    });
    let LoopClaim::Keep { cites, .. } = found.claim() else {
        return false;
    };
    own && !crate::memory_loop::cites_anothers(&cites, snapshot, facts)
        && !crate::memory_loop::described(facts, [found.words.as_str()])
}

/// The memory every chat shares, the only one a lasting wish is written to: the
/// night keeps them, and it reads the main chat alone. None is made of a side
/// chat's own (WO-082), so a caller that has that one can't write a wish at
/// all.
#[derive(Clone, Copy)]
pub(crate) struct Shared<'a>(&'a crate::Config);

impl<'a> Shared<'a> {
    /// The memory `config` names, when every chat shares it.
    pub(crate) fn of(config: &'a crate::Config) -> Option<Self> {
        config.memory.own.is_none().then_some(Self(config))
    }
}

/// Keeps a wish, `proposal`, in what every chat shares with `record`, at `now`: the one place
/// where one is written. The run said that it takes the place of `older`, as
/// it was given it: that one is set aside when it may be
/// ([`crate::memory_stead`]), and else is told of beside it.
///
/// # Errors
///
/// As [`crate::memory_keep::keep_as`].
pub(crate) fn keep(
    Shared(config): Shared<'_>,
    proposal: &Checked,
    mut record: hatchling_memory::KeptRecord,
    now: i64,
    older: Option<&MemoryItem>,
) -> Result<crate::memory_keep::Keeping, hatchling_memory::Error> {
    let said_at = record.said_at_secs.unwrap_or_default();
    record.beside = older.map(|older| older.id.clone());
    let kept = crate::memory_keep::keep_as(config, proposal, record, now, None)?;
    // Only one that's kept now, by this rule, takes another's place.
    let may =
        |older: &&MemoryItem| crate::memory_stead::may_replace(older, &proposal.content, said_at);
    if let (crate::memory_keep::Keeping::Kept { id }, Some(older)) = (&kept, older.filter(may)) {
        let now = u64::try_from(now).unwrap_or(0);
        crate::memory_stead::set_aside(config, older, id, now);
    }
    Ok(kept)
}

#[cfg(test)]
#[path = "memory_wish_tests.rs"]
mod tests;
