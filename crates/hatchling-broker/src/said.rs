//! What the owner said, kept past its conversation (WO-081): what goes in,
//! with which marks, and what leaves.
//!
//! Each message the owner sends is kept as it's given to a run, in the one
//! way both places it's given at have ([`keep`]): as a chat run starts, and
//! as one at work takes more. So one is kept whose run then fails, one added
//! while a run works, and one spoken in a call; and no answer, tool's result
//! or file's contents ever is, since none passes there.
//!
//! - **Marked when its words may be somebody else's** ([`others_words`]): it
//!   looks pasted, or quotes. Of a marked one only the start and the end are
//!   kept ([`MOST_MARKED`]). The mark is made here, once: a search gives a
//!   passage of a line, which no longer looks like what it was.
//! - **One that holds a secret of the vault's isn't kept,** nor one with a
//!   private key in it. A search looks again before it gives one, since the
//!   owner may have saved the secret after ([`crate::said_search`]).
//! - **Nothing here is the owner's word now.** What asks whether the owner
//!   said something ([`crate::memory_keep`], [`crate::memory_forget`], every
//!   approval) reads the message being answered, never this store. **The
//!   threat is an old message used as a new one:** what they once asked for,
//!   or pasted, must not remember, forget or approve anything today.
//! - **Forgetting a memory reaches the messages that say it**
//!   ([`forget_with`]), whole and for good: those with every term of it in
//!   one passage, which says nothing else when they're one or two. One that
//!   says only some of it, or mentions it, stays, and is counted and shown
//!   to the owner.
//! - **On unless the owner turns it off** ([`keeps`]): the choice is a file
//!   in the owner directory, beside the memory mode's, and one that doesn't
//!   read means off. They're told once, when the first is kept.
//!
//! **No word of a message is in a log line or an error here.**

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::config::SchedulerConfig;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::said::{MAIN, Message, New, Said};
use crate::conversation_store::unseen::ToldIn;
use crate::held_check::CheckFor;
use crate::review_queue::LetGo;
use crate::said_finds::Finds;

/// The most bytes kept of a marked message: half of its start, half of its
/// end.
pub const MOST_MARKED: usize = 4096;

/// What stands where a marked message's middle was, a paragraph of its own.
pub(crate) const LEFT_OUT: &str = "\n\n\u{2026}\n\n";

/// The most bytes of the owner's messages one run is given by its searches,
/// in all, whatever it asks for and however often (WO-081).
///
/// The threat is a page that has a run read out everything they wrote, a
/// search at a time.
pub const MOST_A_RUN: usize = 24_576;

/// The most searches of the owner's messages one run may make (WO-081).
///
/// Eight that find a lot fill [`MOST_A_RUN`]: three times that leaves room
/// for those that find little. The threat is a cell somebody took over: each
/// search opens every page kept, so one after the other would keep the
/// computer busy, whatever they find.
pub const MOST_SEARCHES: u32 = 24;

/// The most bytes of what it was given a run holds, to leave out of a search
/// what it has already: the newest.
const MOST_HAD: usize = 524_288;

/// How many of a message's first bytes are looked up before it's looked for.
const FIRST: usize = 8;

/// The file in the owner directory that says whether messages are kept.
pub const CHOICE_FILE: &str = "said.json";

/// The largest such file read.
const MAX_FILE_BYTES: u64 = 256;

/// The owner's choice, as it's kept.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    on: bool,
}

/// Whether the owner's messages are kept, where `scheduler` keeps their
/// choice: they are until it says otherwise.
///
/// They aren't when it doesn't read (logged), or when there's no place to
/// keep it, and so no chat.
#[must_use]
pub fn keeps(scheduler: &SchedulerConfig) -> bool {
    if !scheduler.enabled() {
        return false;
    }
    let file = match std::fs::File::open(scheduler.owner_dir().join(CHOICE_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(error) => {
            tracing::error!(%error, "whether to keep the owner's messages can't be read: none is");
            return false;
        }
    };
    let mut text = Vec::new();
    let read = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text);
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= MAX_FILE_BYTES);
    match serde_json::from_slice::<Choice>(&text) {
        Ok(choice) if read.is_ok() && whole => choice.on,
        _ => {
            tracing::error!("whether to keep the owner's messages doesn't read: none is");
            false
        }
    }
}

/// Keeps `on` as the owner's choice.
///
/// # Errors
///
/// Why it couldn't be kept: there's no place to
/// ([`std::io::ErrorKind::Unsupported`]), or the write failed.
pub fn choose(scheduler: &SchedulerConfig, on: bool) -> std::io::Result<()> {
    if !scheduler.enabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no place to keep whether messages are kept",
        ));
    }
    let text = serde_json::to_vec(&Choice { on })?;
    crate::memory_mode::put(&scheduler.owner_dir(), CHOICE_FILE, &text)
}

/// What the owner is told when the list beside their messages started again.
pub const LIST_AGAIN: &str = "What Hatchling notes beside the messages of yours it keeps couldn't be read, so it was started again. The messages are as they were. Whether the oldest had been let go for want of room isn't known any more.";

/// Tells the owner, once, that the list beside their messages started again
/// ([`Said::take_healed`]).
pub fn tell_healed(config: &Config, store: &Said<'_>) {
    if store.take_healed() {
        crate::approval_board::board(config).tell_owner(LIST_AGAIN);
    }
}

/// What the owner is told once, in the chat, as the first is kept.
pub const NOW_KEPT: &str = "What you write here is now kept on this computer, encrypted, so the agent can find it in later conversations. On your Memory page you can search it, delete any of it, or turn this off.";

/// What the owner is told when a message of theirs couldn't be kept.
pub const UNKEPT: &str = "What you wrote just now may not have been kept on this computer, so the agent may not find it in later conversations. Hatchling couldn't check it or write it down: the disk may be full or failing. You're told this once until Hatchling starts again, and what you write until then may not be kept either.";

/// Where the conversations are whose owner was told [`UNKEPT`] since this
/// broker started.
static TOLD_UNKEPT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Tells the owner [`UNKEPT`] once, in the chat the run `config` is of answers,
/// where they wrote it: a log alone would leave them counting on what isn't
/// there.
fn tell_unkept(config: &Config) {
    let mut told = TOLD_UNKEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let is_new = told.insert(config.scheduler.conversation.clone());
    drop(told);
    if is_new {
        let chat = config.scheduler.side_chat.as_deref();
        crate::approval_board::board(config).tell_in(chat, UNKEPT);
    }
}

/// Whether `text`, a message of the owner's, may hold somebody else's words:
/// it looks pasted, or quotes.
#[must_use]
pub fn others_words(text: &str) -> bool {
    crate::conversation_taint::pasted(text) || crate::memory_forget::quoted(text)
}

/// A message of the owner's, as it's given to a run.
#[derive(Clone, Copy)]
pub struct Sent<'t> {
    /// The run's cell: empty for a message whose run couldn't start.
    pub cell: &'t str,
    /// What it says.
    pub text: &'t str,
    /// The model server the run calls, when that's known. For one whose run
    /// couldn't start, it's the one the owner meant it for.
    pub to: Option<&'t str>,
    /// When, in Unix seconds.
    pub at: i64,
    /// Whether the words are known not to be the owner's own, or not all,
    /// whatever they look like: then they're held for the conversation too
    /// ([`hold`]).
    pub others: bool,
    /// Whether it's given to a run kept apart (WO-082), whatever its chat
    /// shares by now.
    pub apart: bool,
    /// Whether it was said in a call.
    pub spoken: bool,
}

impl std::fmt::Debug for Sent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sent")
            .field("cell", &self.cell)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// The chat a message is kept as sent in, for the run `config` is of: the
/// side chat it answers (WO-078), empty for the main one.
#[must_use]
pub fn chat_of(config: &Config) -> &str {
    config.scheduler.side_chat.as_deref().unwrap_or(MAIN)
}

/// The model server the run `config` is of calls.
fn server_of(config: &Config) -> Option<String> {
    let endpoint = config.scheduler.model_endpoint.as_deref();
    endpoint.and_then(crate::model_choice::destination)
}

/// The model server a message whose run couldn't start was meant for: the one a
/// run started now calls, which the owner may have switched to.
fn meant_for(config: &Config) -> Option<String> {
    let server = crate::model_choice::server(&config.scheduler);
    let endpoint = server.endpoint.as_deref();
    endpoint.and_then(crate::model_choice::destination)
}

/// Keeps `sent`, given to a run answering the conversation of `hub`'s it was
/// sent in, `sent_in`, as `config` and the store `keys` opens say.
///
/// One that can't be is logged, and the owner told once: the chat goes on.
pub fn keep(
    config: &Config,
    keys: &dyn OpensStores,
    hub: &LocalHub,
    sent_in: u64,
    sent: &Sent<'_>,
) {
    // With no run, nobody was given it: no answer may reword it.
    let ran = !sent.cell.is_empty();
    if sent.others && ran {
        hold(config, keys, sent.cell, sent.text);
    } else if ran {
        begun(config, keys, hub, sent_in);
    }
    let meant = if ran { None } else { meant_for(config) };
    let sent = &Sent {
        to: sent.to.or(meant.as_deref()),
        ..*sent
    };
    match keep_checked(config, keys, hub, sent_in, sent) {
        Ok(Some(id)) => {
            let asked = crate::memory_forget::asks_to_forget(sent.text);
            crate::conversation_taint::said(sent.cell, |run| run.sent.push((id, asked)));
            told_once(config);
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%error, "a message of the owner's wasn't kept");
            if keeps(&config.scheduler.owners()) {
                tell_unkept(config);
            }
        }
    }
    if let Some(store) = Said::of(config, keys) {
        tell_healed(config, &store);
    }
}

/// [`keep`], of `text`, which the run in `cell` took into the task it's on
/// (`ChatOp::More`).
pub fn keep_more(config: &Config, keys: &dyn OpensStores, cell: &str, text: &str) {
    let Some((hub, sent_in)) = crate::follow_ups::sent_in(cell) else {
        return;
    };
    let to = server_of(config);
    let sent = Sent {
        cell,
        text,
        to: to.as_deref(),
        at: hatchling_scheduler::Timestamp::now().as_second(),
        others: others_sent(&hub, sent_in, text),
        apart: false,
        spoken: crate::follow_ups::was_spoken(cell, text),
    };
    keep(config, keys, &hub, sent_in, &sent);
}

/// Tells the owner, the first time, that what they write is kept, in the chat
/// they wrote it in: until their choice is, which this keeps. One they make
/// meanwhile stands.
fn told_once(config: &Config) {
    let owners = config.scheduler.owners();
    let first = serde_json::to_vec(&Choice { on: true })
        .map_err(std::io::Error::other)
        .and_then(|on| crate::memory_mode::put_first(&owners.owner_dir(), CHOICE_FILE, &on));
    match first {
        Ok(true) => {
            let chat = config.scheduler.side_chat.as_deref();
            crate::approval_board::board(config).tell_in(chat, NOW_KEPT);
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(%error, "the owner wasn't told their messages are kept: the next one says it");
        }
    }
}

fn keep_checked(
    config: &Config,
    keys: &dyn OpensStores,
    hub: &LocalHub,
    sent_in: u64,
    sent: &Sent<'_>,
) -> Result<Option<u64>, String> {
    let owners = config.scheduler.owners();
    // What the app sends for the owner's press of a button says nothing.
    if sent.text == crate::chat_run::KEEP_GOING_TEXT {
        return Ok(None);
    }
    let Some(store) = Said::of(config, keys) else {
        return Ok(None);
    };
    if holds_secret(config, keys, Some(sent.cell), sent.text)? {
        tracing::info!("a message of the owner's wasn't kept: it holds a secret");
        return Ok(None);
    }
    let marked = sent.others || others_words(sent.text);
    let (text, cut) = if marked {
        ends_of(sent.text)
    } else {
        (sent.text.to_owned(), None)
    };
    store.keep(
        &New {
            chat: chat_of(config),
            apart: sent.apart || crate::said_finds::is_apart(config, keys),
            at: sent.at,
            to: sent.to,
            marked,
            spoken: sent.spoken,
            cut,
            text: &text,
        },
        // Asked with the store locked: turned off meanwhile, or its chat
        // deleted, what's there is about to go, and this would stay.
        || keeps(&owners) && !hub.is_closed(),
        || hub.conversation().wrapping_sub(sent_in),
    )
}

/// `text`, or its start and its end past [`MOST_MARKED`], and where its
/// middle was.
fn ends_of(text: &str) -> (String, Option<usize>) {
    if text.len() <= MOST_MARKED {
        return (text.to_owned(), None);
    }
    let half = (MOST_MARKED - LEFT_OUT.len()) / 2;
    let whole = |at: &usize| text.is_char_boundary(*at);
    let start = (0..=half).rfind(whole).unwrap_or_default();
    let end = (text.len() - half..text.len())
        .find(whole)
        .unwrap_or(text.len());
    let kept = format!(
        "{}{LEFT_OUT}{}",
        text.get(..start).unwrap_or_default(),
        text.get(end..).unwrap_or_default()
    );
    (kept, Some(start))
}

/// Whether `text` holds a secret the vault holds, or a private key.
///
/// # Errors
///
/// Why that can't be told: a caller treats it as holding one.
pub(crate) fn holds_secret(
    config: &Config,
    keys: &dyn OpensStores,
    cell: Option<&str>,
    text: &str,
) -> Result<bool, String> {
    if crate::output_gate::private_key_block(text).is_some() {
        return Ok(true);
    }
    let cell = cell.and_then(|cell| cell.parse().ok());
    crate::held_check::check(
        crate::keeper::keeper(),
        config,
        keys,
        CheckFor::Said,
        cell.as_ref(),
        text.as_bytes(),
    )
}

/// Whether one of `texts` holds a secret, as `holds` says of one text.
///
/// It's asked once, of them all together: that's one line in the vault's
/// access log. A secret too short to be looked for inside a text is only found
/// as all of one, so a text as short is asked about by itself.
///
/// # Errors
///
/// Why that can't be told, of whichever was asked about first.
pub(crate) fn one_holds_secret(
    texts: &[&str],
    holds: impl Fn(&str) -> Result<bool, String>,
) -> Result<bool, String> {
    let is_short = |text: &&&str| text.len() < crate::held_check::MIN_SCAN_BYTES;
    let long: Vec<&str> = texts
        .iter()
        .filter(|text| !is_short(text))
        .copied()
        .collect();
    let long = long.join("\n\n");
    std::iter::once(long.as_str())
        .chain(texts.iter().filter(is_short).copied())
        .filter(|text| !text.is_empty())
        .try_fold(false, |held, text| Ok(held || holds(text)?))
}

/// Holds `words`, which the run in `cell` was given and aren't the owner's
/// own, as a paste's are.
///
/// A memory they support waits for the owner, in this run and in each later
/// one of its conversation, which is given answers that may reword them. The
/// conversation isn't tainted by them.
///
/// Where they can't be held for the later ones, the run counts as one that
/// read from outside, and its conversation with it.
///
/// Whether that put them on the disk, as far as can be told: a run that isn't
/// given them after all has them let go of there
/// ([`ConversationStore::unhold`]).
pub(crate) fn hold(config: &Config, keys: &dyn OpensStores, cell: &str, words: &str) -> bool {
    crate::conversation_taint::held(cell, words);
    let Some((hub, sent_in)) = crate::follow_ups::sent_in(cell) else {
        crate::conversation_taint::unheld(cell);
        return false;
    };
    let new = hold_by(config, keys, (&hub, sent_in), words, true).unwrap_or_else(|error| {
        tracing::warn!(%error, "words that aren't the owner's own can't be held for the conversation: it counts as one that read from outside");
        crate::conversation_taint::unheld(cell);
        // A write can fail in its last step, with them there.
        true
    });
    begun(config, keys, &hub, sent_in);
    new
}

/// Whether the conversation `sent_in` is still the one open in the chat `hub`
/// is of, which wasn't deleted: nothing is written of one that was.
pub(crate) fn is_open(hub: &LocalHub, sent_in: u64) -> bool {
    hub.conversation() == sent_in && !hub.is_closed()
}

/// Notes, past a restart too, that a run was given a message of the owner's
/// in the conversation `sent_in` of `hub`'s, when words are held there: what
/// they write after it isn't taken for those ([`crate::chat_run`]).
fn begun(config: &Config, keys: &dyn OpensStores, hub: &LocalHub, sent_in: u64) {
    if hub.held_words(sent_in).is_empty() {
        return;
    }
    let noted = ConversationStore::of(config, keys)
        .map_or(Ok(()), |store| store.begin_held(|| is_open(hub, sent_in)));
    if let Err(error) = noted {
        tracing::warn!(%error, "that the conversation has begun wasn't noted: after a restart its next message counts as its first");
    }
}

/// Holds `words` in the conversation `sent_in` of `hub`'s, for its runs from
/// the next on, and past a restart. Whether the disk didn't have them already.
///
/// # Errors
///
/// Why they aren't held past a restart.
pub fn hold_in(
    config: &Config,
    keys: &dyn OpensStores,
    hub: &LocalHub,
    sent_in: u64,
    words: &str,
) -> Result<bool, String> {
    hold_by(config, keys, (hub, sent_in), words, false)
}

/// [`hold_in`], with `by_run` of what a run was given
/// ([`ConversationStore::hold_for`]).
fn hold_by(
    config: &Config,
    keys: &dyn OpensStores,
    (hub, sent_in): (&LocalHub, u64),
    words: &str,
    by_run: bool,
) -> Result<bool, String> {
    if !hub.hold_words(sent_in, words) {
        return Err(String::from("more are held than fit"));
    }
    ConversationStore::of(config, keys).map_or(Ok(false), |store| {
        store.hold_for(|| is_open(hub, sent_in), words, by_run)
    })
}

/// Whether `text`, a message now taken that was sent in the conversation
/// `sent_in` of `hub`'s, may not be the owner's own words, or not all of it.
///
/// It has words held there in it, or it may be what the app put in the chat
/// box, however the owner changed that.
#[must_use]
pub fn others_sent(hub: &LocalHub, sent_in: u64, text: &str) -> bool {
    let put = hub.takes_put(sent_in);
    put || has_held(text, &hub.held_words(sent_in))
}

/// Whether `text` has any of `held` in it, as it stands or changed: at least
/// half of its words, when they're [`LEAST_WORDS`] or more.
#[must_use]
pub fn has_held(text: &str, held: &[String]) -> bool {
    let of = words(text);
    held.iter().any(|held| {
        let all = words(held);
        let shared = all.intersection(&of).count();
        (!held.is_empty() && text.contains(held.as_str()))
            || (all.len() >= LEAST_WORDS && shared.saturating_mul(2) >= all.len())
    })
}

/// The fewest different words that say whether a message has them changed.
const LEAST_WORDS: usize = 4;

/// The different words of `text`, in small letters, but the shortest: those
/// are in any message.
fn words(text: &str) -> HashSet<String> {
    text.split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| word.chars().count() > 3)
        .map(str::to_lowercase)
        .collect()
}

/// What one run was given of what the owner said (WO-081), now and by its
/// searches. The broker's own count: a cell that connects again, or says
/// otherwise, changes none of it.
#[derive(Default, Clone)]
pub struct InRun {
    /// The messages it was given to answer, and those before them.
    had: Vec<String>,
    /// The message it answers, when nothing says that it may not be all the
    /// owner's own words: what they ask to be remembered is looked for there
    /// ([`crate::memory_asked`]).
    answering: Option<String>,
    /// Whether that message was said in a call.
    pub(crate) in_call: bool,
    /// The numbers its own messages are kept by, and whether each asks to
    /// forget something.
    pub(crate) sent: Vec<(u64, bool)>,
    /// The passages its searches gave it, each with its message's number.
    given: Vec<(u64, String)>,
    /// How many searches it made.
    searches: u32,
}

impl std::fmt::Debug for InRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InRun")
            .field("had", &self.had.len())
            .field("given", &self.given.len())
            .finish_non_exhaustive()
    }
}

impl InRun {
    /// It was given `text`, a message of the owner's.
    pub fn given(&mut self, text: &str) {
        self.had.push(text.to_owned());
        while self.had.iter().map(String::len).sum::<usize>() > MOST_HAD {
            self.had.remove(0);
        }
    }

    /// It answers `text`, a message of the owner's that nothing says may not be
    /// all theirs: not held when it looks so by itself ([`others_words`]).
    pub fn answers(&mut self, text: &str) {
        self.answering = (!others_words(text)).then(|| text.to_owned());
    }

    /// The message it answers, when nothing says that it may not be all the
    /// owner's own words.
    #[must_use]
    pub fn answering(&self) -> Option<&str> {
        self.answering.as_deref()
    }

    /// Of each of `messages`, whether it was given what it says already, but
    /// by a search: alone, or among others it was given as one.
    #[must_use]
    pub fn has(&self, messages: &[Message]) -> Vec<bool> {
        // What it was given is gone through once, whatever a year of
        // messages is: at each place, only the texts with the first letters
        // there are looked at, and the same one once.
        let starts: Vec<&str> = messages.iter().map(Message::start).collect();
        let mut wanted: HashMap<&[u8], HashSet<&str>> = HashMap::new();
        let mut had: HashSet<&str> = HashSet::new();
        for &text in &starts {
            match text.as_bytes().get(..FIRST) {
                Some(first) => {
                    wanted.entry(first).or_default().insert(text);
                }
                None if had.contains(text) => {}
                None if self.had.iter().any(|given| given.contains(text)) => {
                    had.insert(text);
                }
                None => {}
            }
        }
        for given in &self.had {
            for (at, first) in given.as_bytes().windows(FIRST).enumerate() {
                if let Some(texts) = wanted.get_mut(first) {
                    let here = given.as_bytes().get(at..).unwrap_or_default();
                    texts.retain(|text| {
                        let there = here.starts_with(text.as_bytes());
                        if there {
                            had.insert(text);
                        }
                        !there
                    });
                }
            }
        }
        messages
            .iter()
            .zip(&starts)
            .map(|(message, start)| {
                self.sent.iter().any(|(id, _)| *id == message.id) || had.contains(*start)
            })
            .collect()
    }

    /// Whether a search gave it the message `id`.
    #[must_use]
    pub fn found(&self, id: u64) -> bool {
        self.given.iter().any(|(given, _)| *given == id)
    }

    /// It searches once more: whether it may, being within
    /// [`MOST_SEARCHES`].
    pub const fn searches(&mut self) -> bool {
        self.searches = self.searches.saturating_add(1);
        self.searches <= MOST_SEARCHES
    }

    /// Gives it `passages`, each of the message with that number, all or
    /// none: whether it has room for those it hadn't already, within
    /// [`MOST_A_RUN`].
    pub fn give(&mut self, passages: &[(u64, &str)]) -> bool {
        // Each once, though an answer may say what its message does.
        let new: BTreeSet<(u64, String)> = passages
            .iter()
            .filter(|(id, passage)| {
                !self
                    .given
                    .iter()
                    .any(|(of, given)| of == id && given == passage)
            })
            .map(|(id, passage)| (*id, (*passage).to_owned()))
            .collect();
        let given: usize = self.given.iter().map(|(_, given)| given.len()).sum();
        let more: usize = new.iter().map(|(_, given)| given.len()).sum();
        if given + more > MOST_A_RUN {
            return false;
        }
        self.given.extend(new);
        true
    }

    /// The numbers of its own messages that asked to forget something.
    #[must_use]
    pub fn asking(&self) -> Vec<u64> {
        self.sent
            .iter()
            .filter(|(_, asked)| *asked)
            .map(|(id, _)| *id)
            .collect()
    }
}

/// What went of the owner's messages with a memory they forgot.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Went {
    /// How many went.
    pub messages: u32,
    /// How many others mention it, or a part of it, and stayed.
    pub alike: u32,
    /// What went of their Memory page's asks to remember it.
    pub asks: LetGo,
    /// Whether some couldn't be read or removed, so one that says it may
    /// stay.
    pub unread: bool,
    /// Whether a note of where a schedule's run got to may still say it, as
    /// those couldn't be looked through or removed.
    pub noted: bool,
    /// Whether there are some that weren't looked at, or something a schedule
    /// said, being of a chat kept apart from the one they were forgotten in
    /// (WO-082). It says nothing of what they say.
    pub beyond: bool,
    /// The newest of those that stayed, the newest first: at most
    /// [`hatchling_core::ui::MOST_STAYED`].
    pub stayed: Vec<Message>,
}

/// What the owner is told when a deletion couldn't read some of them.
pub const MAY_STAY: &str =
    " Some of your messages couldn't be read, so one that says it may still be there.";

/// What the owner is told when the notes of where schedules' runs got to
/// couldn't be looked through, or one couldn't be removed.
pub const MAY_NOTE: &str =
    " A note of where a schedule's run got to may still say it: clear it on your Schedule page.";

/// What the owner is told when an ask to remember it waited for them.
pub const WAITED: &str = " What waited on your Memory page for your OK to remember it is gone too.";

/// What the owner is told when not all that waits there could be read or
/// removed.
pub const MAY_WAIT: &str = " Not all of what waits on your Memory page could be read, so an ask to remember it may still be there.";

/// What the owner is told when what's kept of the cards they decided couldn't
/// be changed.
pub const MAY_SHOW: &str = " What's kept of the requests you decided couldn't be changed, so one to remember it may still show its words.";

/// What the owner is told of chats kept apart from the one they forgot in.
///
/// What they wrote there is on a page of theirs. What schedules said there
/// isn't: it's in those chats alone.
pub const NOT_LOOKED_AT: &str = " Chats kept apart from this one weren't looked at. Your Memory page has all your messages: search it for this. What schedules said in those chats isn't on that page and stays there.";

/// The same, of a chat that reads some of those (#1494): they were looked at,
/// and what's still there is told by name.
pub const NOT_ALL_LOOKED_AT: &str = " Of the chats kept apart from this one, only those it can read were looked at. Your Memory page has all your messages: search it for this. What schedules said in those chats isn't on that page and stays there.";

/// What the owner is told of what went of their Memory page's asks, and of the
/// cards they decided: nothing when none waited and all could be done.
#[must_use]
pub fn told_of(asks: LetGo) -> String {
    let mut told = String::new();
    if asks.waited > 0 {
        told.push_str(WAITED);
    }
    if asks.unread {
        told.push_str(MAY_WAIT);
    }
    if asks.cards {
        told.push_str(MAY_SHOW);
    }
    told
}

impl Went {
    /// What the owner is told of it, after what they're told of the memory:
    /// nothing when none went and none is like it.
    #[must_use]
    pub fn told(&self) -> String {
        self.told_where(false)
    }

    /// [`Self::told`], of a forget in a chat that `reads` some of the others.
    #[must_use]
    pub fn told_where(&self, reads: bool) -> String {
        let mut told = String::new();
        match self.messages {
            0 => {}
            1 => told.push_str(" One message of yours went with it, for good."),
            more => {
                let _ = write!(told, " {more} messages of yours went with it, for good.");
            }
        }
        told.push_str(&told_of(self.asks));
        match self.alike {
            0 => {}
            1 => told.push_str(" One other mentions it or a part of it, and is still kept: search for it on your Memory page."),
            more => {
                let _ = write!(told, " {more} others mention it or a part of it, and are still kept: search for them on your Memory page.");
            }
        }
        if self.unread {
            told.push_str(MAY_STAY);
        }
        if self.noted {
            told.push_str(MAY_NOTE);
        }
        if self.beyond {
            told.push_str(if reads {
                NOT_ALL_LOOKED_AT
            } else {
                NOT_LOOKED_AT
            });
        }
        told
    }
}

/// `text` in lower case, letter by letter, its two forms of a small sigma
/// one: what of it is one word doesn't change that then.
fn folded(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .collect()
}

/// A memory's words, and what its terms begin with: looked for first, since
/// 32 MiB of messages take seconds to compare word by word.
struct Looked<'a> {
    words: &'a str,
    begins: Vec<String>,
}

impl<'a> Looked<'a> {
    fn of(words: &'a str) -> Self {
        let begins = crate::memory_loop::begins_of(words);
        Self {
            words,
            begins: begins.iter().map(|begins| folded(begins)).collect(),
        }
    }

    /// Whether `text`, `folded` too, says them all.
    fn all_in(&self, text: &str, folded: &str) -> bool {
        self.begins.iter().all(|begins| folded.contains(begins))
            && crate::memory_loop::says_all(text, self.words)
    }

    /// Whether `text`, `folded` too, mentions them, says some of them or
    /// names them: each needs one of its terms at least.
    fn near(&self, text: &str, folded: &str) -> bool {
        self.begins.iter().any(|begins| folded.contains(begins))
            && (crate::memory_loop::says_some(text, self.words)
                || crate::memory_loop::names(text, self.words)
                || crate::memory_loop::mentions_all(text, self.words))
    }
}

/// Deletes the owner's messages that say `words`, a memory they forgot and
/// what it had replaced, whole and for good, and those numbered in `asking`,
/// which asked for it. What became of them.
///
/// They're those `finds` has: every chat's for the owner, on their own pages,
/// and for a run those it could find itself. Of the others it's told that
/// there are some, not how many say it.
///
/// A message says one of `words` when it has all of it in one passage
/// ([`crate::memory_loop::says_all`]); one with only part of it, or that
/// only mentions it, stays, and is counted. The exchanges the memory loop
/// hasn't read go by the same rule, so what they forgot isn't proposed again
/// from one.
///
/// What asks to remember it on their Memory page goes by the same rule
/// ([`crate::review_queue::let_go_of_what_says`]), waiting or decided: one
/// press there would have it kept again. That page is of what every chat
/// shares, so a separate chat's forget neither reaches it nor tells of it,
/// nor does the owner's own of what such a chat has for itself
/// ([`forget_of_chat`]).
///
/// The cards they decided stay in their history, without its words
/// ([`crate::decisions::forget_memory`]): from a separate chat's run, those it
/// asked, and from any other those that no chat asked while it was separate.
///
/// What a schedule told them, which is kept in the chat it was said in for a
/// restart to show again and its runs to be given (#1505, #1494), goes by the
/// same `finds`: from every chat for the owner, on their own pages, from that
/// chat alone for a separate one's run, and for any other's from the main chat
/// and each that shares. That some is left elsewhere is told, not what it says.
///
/// It's the owner's own forget that reaches here, done at their word or once
/// they approved it. One that only waits deletes nothing.
#[must_use]
pub fn forget_with(
    config: &Config,
    keys: &dyn OpensStores,
    words: &[String],
    asking: &[u64],
    finds: &Finds,
) -> Went {
    let is_apart = matches!(finds, Finds::Of { apart: true, .. });
    let asks = if is_apart {
        LetGo::default()
    } else {
        asks_that_say(config, keys, words)
    };
    let went = forget_said(config, keys, words, asking, finds);
    Went {
        asks: LetGo {
            cards: went.asks.cards,
            ..asks
        },
        ..went
    }
}

/// [`forget_with`], but for the Memory page: of the messages, of what a
/// schedule told them and of the cards they decided, where `finds` has them.
fn forget_said(
    config: &Config,
    keys: &dyn OpensStores,
    words: &[String],
    asking: &[u64],
    finds: &Finds,
) -> Went {
    let of = match finds {
        Finds::All => ToldIn::Every,
        Finds::Of {
            here, apart: true, ..
        } => ToldIn::Chat(here),
        Finds::Of { apart: false, .. } => ToldIn::Sharing,
    };
    let left = answers_that_say(config, keys, words, of);
    let went = forget_messages(config, keys, words, asking, finds);
    let noted =
        matches!(finds, Finds::Of { apart: true, .. }) || notes_that_say(config, keys, words);
    Went {
        unread: went.unread || left.is_none(),
        noted: !noted,
        beyond: went.beyond || left == Some(true),
        asks: LetGo {
            cards: !cards_that_say(config, words, finds),
            ..went.asks
        },
        ..went
    }
}

/// Takes what says `words`, which the owner forgot, out of what's kept of the
/// memory cards they decided, where `finds` has them: whether that could be
/// done.
fn cards_that_say(config: &Config, words: &[String], finds: &Finds) -> bool {
    let owners = config.scheduler.owners();
    if !owners.enabled() {
        return true;
    }
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    let reached = |card: &hatchling_core::ui::DecisionRecord| match finds {
        Finds::All => true,
        Finds::Of {
            here, apart: true, ..
        } => card.chat_id.as_deref() == Some(here),
        Finds::Of { apart: false, .. } => !card.apart,
    };
    let says = |text: &str| says_one(&looked, text);
    crate::decisions::forget_memory(&owners.decisions_log(), reached, says)
        .inspect_err(|error| {
            tracing::error!(%error, "what the owner forgot may still be on a card they decided");
        })
        .is_ok()
}

/// [`forget_with`], but for the Memory page: of the messages alone.
#[must_use]
pub fn forget_messages(
    config: &Config,
    keys: &dyn OpensStores,
    words: &[String],
    asking: &[u64],
    finds: &Finds,
) -> Went {
    crate::conversation_taint::forgot(config.scheduler.owners().owner_dir());
    let Some(store) = Said::of(config, keys) else {
        return Went::default();
    };
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    let says = |text: &str| says_one(&looked, text);
    let mut alike = 0_u32;
    let mut beyond = false;
    let mut stayed: std::collections::VecDeque<Message> = std::collections::VecDeque::new();
    let goes = |message: &Message| {
        if !finds.has(message) {
            beyond = true;
            return false;
        }
        if asking.contains(&message.id) || says(&message.text) {
            return true;
        }
        if says_near(&looked, &message.text) {
            alike = alike.saturating_add(1);
            stayed.push_front(message.clone());
            stayed.truncate(hatchling_core::ui::MOST_STAYED);
        }
        false
    };
    let gone = store.forget_what_says(goes, says_all_of(words), &|chat| finds.has_chat(chat));
    tell_healed(config, &store);
    match gone {
        Ok(gone) => {
            tracing::info!(
                messages = gone.messages,
                "the owner's messages that say what they forgot were deleted"
            );
            Went {
                messages: u32::try_from(gone.messages).unwrap_or(u32::MAX),
                alike,
                unread: gone.unread,
                beyond,
                stayed: stayed.into(),
                ..Went::default()
            }
        }
        Err(error) => {
            tracing::error!(%error, "the owner's messages that say what they forgot weren't all deleted");
            Went {
                unread: true,
                beyond,
                ..Went::default()
            }
        }
    }
}

/// [`forget_with`], but for the Memory page, at the owner's own word of what a
/// chat kept separate has for itself (WO-082): in every chat, as each forget
/// on their own pages.
#[must_use]
pub fn forget_of_chat(config: &Config, keys: &dyn OpensStores, words: &[String]) -> Went {
    forget_said(config, keys, words, &[], &Finds::All)
}

/// The owner forgets `words` of the memory `config` keeps in: what says one of
/// them isn't kept there by a yes they gave before and that isn't acted on yet
/// ([`crate::memory_yes`]). A yes for another chat's memory stands.
///
/// Called before the memory is removed, and not with [`correcting`] held, which
/// this takes for itself alone, as a yes does while it's kept. So a yes to the
/// same words has either kept them by now, and they go with the rest, or never
/// will. A forget that then fails has used it up all the same.
///
/// [`correcting`]: crate::memory_keep::correcting
pub(crate) fn no_yes_keeps(config: &Config, words: &[String]) {
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    let board = crate::approval_board::board(config);
    let _correcting = crate::memory_keep::correcting();
    let own = config.memory.own.as_ref();
    board.yeses.forgets(own, |text| says_one(&looked, text));
}

/// Whether a text says one of `words`, all of it, as what goes with a memory
/// that's forgotten does ([`forget_with`]), or something near it, as what's
/// counted then and stays does.
pub(crate) fn says_or_nearly(words: &[String]) -> impl Fn(&str) -> bool + '_ {
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    move |text| says_one(&looked, text) || says_near(&looked, text)
}

/// Whether `text` says something near one of `looked`, or a part of it.
fn says_near(looked: &[Looked<'_>], text: &str) -> bool {
    let folded = folded(text);
    looked.iter().any(|looked| looked.near(text, &folded))
}

/// Whether a text says one of `words`, all of it, for as long as a run is at
/// work.
fn says_all_of(words: &[String]) -> impl Fn(&str) -> bool + Send + Sync + 'static {
    let words = words.to_vec();
    move |text| {
        let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
        says_one(&looked, text)
    }
}

/// Whether `text` says one of `looked`, all of it.
fn says_one(looked: &[Looked<'_>], text: &str) -> bool {
    let folded = folded(text);
    looked.iter().any(|looked| looked.all_in(text, &folded))
}

/// Whether `shown`, a long memory's beginning as a tidy shows it, breaks off in
/// the beginning of `words`. The asking to remember them may come before.
fn begins_in(shown: &str, words: &str) -> bool {
    /// The least of them that tells.
    const MIN: usize = 20;
    let Some(cut) = shown.strip_suffix('…') else {
        return false;
    };
    let last = cut.len().saturating_sub(MIN);
    cut.char_indices()
        .take_while(|(at, _)| *at <= last)
        .filter_map(|(at, _)| cut.get(at..))
        .any(|rest| words.starts_with(rest))
}

/// Takes what schedules told the owner in the chats `of` that says `words`,
/// which they forgot, out of what a restart shows again. Whether some of what
/// schedules told them is left in other chats, or none when not all of what says
/// it went.
fn answers_that_say(
    config: &Config,
    keys: &dyn OpensStores,
    words: &[String],
    of: ToldIn<'_>,
) -> Option<bool> {
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    let store = ConversationStore::of_main(config, keys);
    let went = store.map_or(Ok(false), |store| {
        store.forget_told(of, |text| says_one(&looked, text))
    });
    went.inspect_err(|error| {
        tracing::error!(%error, "what a schedule told the owner of what they forgot may be shown again");
    })
    .ok()
}

/// Drops the notes of where schedules' runs got to that say one of `words`,
/// which the owner forgot, or something near it: whether that could be done.
///
/// They're of schedules that answer in the main chat, so a separate chat's own
/// forget doesn't reach them. A note is short-lived, so one too many is no loss.
fn notes_that_say(config: &Config, keys: &dyn OpensStores, words: &[String]) -> bool {
    crate::run_note::forget(config, keys, says_or_nearly(words))
        .inspect_err(|error| {
            tracing::error!(%error, "a note of where a schedule's run got to may still say what they forgot");
        })
        .is_ok()
}

/// Takes what says `words`, which the owner forgot, off their Memory page, and
/// each forget that waits there of a memory that's gone: what became of it.
fn asks_that_say(config: &Config, keys: &dyn OpensStores, words: &[String]) -> LetGo {
    let looked: Vec<Looked<'_>> = words.iter().map(|words| Looked::of(words)).collect();
    let is_gone = |id: &str| crate::memory_keep::is_gone(config, id);
    let says = |text: &str| says_one(&looked, text);
    let shows = |text: &str| says(text) || words.iter().any(|words| begins_in(text, words));
    let owners = config.scheduler.owners();
    crate::review_queue::let_go_of_what_says(&owners, keys, &says, &shows, &is_gone).unwrap_or_else(
        |error| {
            tracing::error!(%error, "what the owner forgot may still be on the Memory page");
            LetGo {
                unread: true,
                ..LetGo::default()
            }
        },
    )
}

#[cfg(test)]
#[path = "said_tests.rs"]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the search's and the page's tests share its owner"
)]
pub(crate) mod tests;
