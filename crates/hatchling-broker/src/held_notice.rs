//! Tells the owner of scheduled work that waits for them (#1281).
//!
//! A schedule whose last fire is of unknown outcome, or that a stopped run
//! left held, doesn't fire until the owner looks. The app's Schedule tab
//! shows it, but an owner who doesn't open it would only notice what
//! stopped coming. So the broker says it in the chat, in its own words: at
//! its first look after it starts, when one more is held, and each week
//! while any is. It names no task, which an agent may have written. A run
//! stopped for a secret is told of as it happens, so that hold waits for
//! the week.
//!
//! A hook whose run was stopped for a secret is on hold the same way, and is
//! counted and told of with them (#1293). When a hook's record can't be read,
//! no hook starts, but the schedules go on. So that's told of in its own
//! words, beside whatever is wrong with the schedules.
//!
//! When the schedules can't be read or written, as on a full disk or with
//! one damaged record, none fires. A few looks in a row find that before
//! it's told of, as one may be a passing error, and it's told of at most
//! once a day. So is its end, as the last word in the chat would otherwise
//! be that nothing runs. Of a damaged record it says whose it is, by the
//! schedule's id alone, and the command that removes that one (#1260).
//!
//! A fire that an earlier broker left in flight, and that can't be saved as
//! held, keeps only its own schedule from firing (#1293). That's told of
//! the same way, in its own words.
//!
//! What waits is counted beside the owner's settings, where doctor, which
//! can't open the sealed store, reads it.

use std::collections::BTreeSet;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

use hatchling_core::ui::{ChatAuthor, ChatMessage, UiEventBody};
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::schedule_ops::Waiting;

/// The file in the owner directory that says how much waits.
const HELD_FILE: &str = "held.json";

/// The largest such file read.
const MAX_FILE_BYTES: u64 = 256;

/// How long after the owner was told they're told again.
const AGAIN_SECS: i64 = 7 * 24 * 60 * 60;

/// How many looks in a row find that no schedule can fire before the owner
/// is told: one a minute.
const STUCK_LOOKS: u8 = 3;

/// How long after the owner was told that none can fire they're told again.
const STUCK_AGAIN_SECS: i64 = 24 * 60 * 60;

/// What they're told then.
const STUCK: &str = "Nothing you scheduled is running, and what starts on an event may not be either: Hatchling can't read its schedules, or can't save to them. A full disk is the usual reason. `hatchling-broker doctor`, run as root, says what to do.";

/// The most schedules named to the owner at once as ones that can't be read.
const NAMED: usize = 3;

/// The most characters of a schedule's id after its `sch-` for it to be said:
/// four times what Hatchling gives one.
const MAX_ID_HEX: usize = 128;

/// What they're told when the hooks can't be read.
const HOOKS_UNREAD: &str = "Nothing that starts on an event is running: Hatchling can't read what's set to. `hatchling-broker doctor`, run as root, says what to do.";

/// What they're told once nothing keeps every schedule from firing.
const RUNS_AGAIN: &str = "What you scheduled can run again.";

/// How much waits for the owner, as it's kept.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Count {
    /// The schedules and the hooks held.
    pub(crate) held: usize,
    /// Whether the schedules can't be read or written: then none fires.
    pub(crate) stuck: bool,
    /// The schedules that don't fire because their last one, cut off by a
    /// restart, can't be saved as held.
    #[serde(default)]
    pub(crate) left: usize,
    /// Whether some hooks can't be read: then none starts.
    #[serde(default)]
    pub(crate) hooks_unread: bool,
}

/// Something wrong that may pass by itself: told of once a few looks in a
/// row found it, and again each day while it lasts.
#[derive(Debug, Default)]
struct Trouble {
    /// How many looks in a row found it.
    looks: u8,
    /// When the owner was last told.
    last: Option<i64>,
}

impl Trouble {
    /// A look at `now` found it: tells the owner `text` when it's time to.
    /// Whether it did.
    fn found(&mut self, config: &Config, text: &str, now: i64) -> bool {
        self.looks = self.looks.saturating_add(1);
        let told = self.looks >= STUCK_LOOKS
            && is_time(self.last, now, STUCK_AGAIN_SECS)
            && tell(config, text);
        if told {
            self.last = Some(now);
        }
        told
    }
}

/// What the owner was told of scheduled work, by this broker.
#[derive(Debug, Default)]
pub(crate) struct HeldNotice {
    /// When they were last told, or nothing last waited, in Unix seconds.
    last: Option<i64>,
    /// What was held when they were last told, and since.
    seen: BTreeSet<String>,
    /// That none can fire.
    stuck: Trouble,
    /// Whether they were told of that, and not yet of its end.
    alarmed: bool,
    /// That some can't, as they couldn't be held.
    left: Trouble,
    /// That no hook starts, as they can't be read.
    hooks: Trouble,
    /// The count last kept.
    kept: Option<Count>,
}

impl HeldNotice {
    /// Looks at the owner's schedules at `now`: tells them of what waits
    /// when it's time to, and keeps how much does. `left` is the schedules
    /// whose fire an earlier broker left in flight, and that aren't held
    /// yet: `None` while the dispatcher can't start any fire, as that isn't
    /// known, or a claim isn't saved.
    pub(crate) fn look(
        &mut self,
        config: &Config,
        key: &dyn OpensStores,
        left: Option<&[String]>,
        now: Timestamp,
    ) {
        if !config.scheduler.enabled() {
            return;
        }
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, key);
        let (waiting, read) = match store.waiting() {
            Ok(waiting) => (waiting, true),
            Err(error) => {
                tracing::error!(%error, "held schedules couldn't be looked at");
                // The hooks are kept apart, so they may read all the same.
                let unread = store.held_hooks().map_or(true, |(_, unread)| unread);
                let waiting = Waiting {
                    hooks_unread: unread,
                    ..Waiting::default()
                };
                (waiting, false)
            }
        };
        let count = Count {
            held: waiting.held.len(),
            stuck: left.is_none() || !read || !waiting.damaged.is_empty(),
            left: left.map_or(0, <[String]>::len),
            hooks_unread: waiting.hooks_unread,
        };
        self.keep(&config.scheduler.owner_dir(), count);
        let now = now.as_second();
        // Said whatever is wrong with the schedules. Its end needs no word: a
        // damaged record doesn't mend itself, so whoever put it right knows.
        if count.hooks_unread {
            let _ = self.hooks.found(config, HOOKS_UNREAD, now);
        } else {
            self.hooks.looks = 0;
        }
        if count.stuck {
            let text = stuck_words(&waiting.damaged);
            self.alarmed |= self.stuck.found(config, &text, now);
            return;
        }
        self.stuck.looks = 0;
        if self.alarmed && tell(config, RUNS_AGAIN) {
            self.alarmed = false;
        }
        // Its end needs no word: each is held by then, and that's told of.
        if let Some(text) = left_words(count.left) {
            let _ = self.left.found(config, &text, now);
        } else {
            self.left.looks = 0;
        }
        self.tell_held(config, waiting, now);
    }

    /// Tells the owner of what's held in `waiting`, when it's time to.
    fn tell_held(&mut self, config: &Config, waiting: Waiting, now: i64) {
        let more = self.unseen(&waiting);
        let told = words(waiting.held.len(), waiting.hooks).is_none_or(|text| {
            let time = more || is_time(self.last, now, AGAIN_SECS);
            time && tell(config, &text)
        });
        if told {
            self.last = Some(now);
        }
        if told || !more {
            self.seen = waiting.held.into_iter().map(|(id, _)| id).collect();
        }
    }

    /// Keeps `count` in `dir`, unless it's the one there. One that can't be
    /// kept leaves none: an old one could say nothing waits.
    fn keep(&mut self, dir: &Path, count: Count) {
        if self.kept == Some(count) {
            return;
        }
        self.kept = match keep(dir, count) {
            Ok(()) => Some(count),
            Err(error) => {
                tracing::warn!(%error, "how many schedules wait wasn't kept for doctor");
                let _ = std::fs::remove_file(dir.join(HELD_FILE));
                None
            }
        };
    }

    /// Whether one is held that the owner doesn't know of.
    fn unseen(&self, waiting: &Waiting) -> bool {
        waiting
            .held
            .iter()
            .any(|(id, said)| !said && !self.seen.contains(id))
    }
}

/// Whether to tell at `now` what was told at `last`: the first time since
/// the broker started, `again` seconds on, or after the clock was set back.
pub(crate) fn is_time(last: Option<i64>, now: i64, again: i64) -> bool {
    last.is_none_or(|last| now < last || now.saturating_sub(last) >= again)
}

/// What the owner is told of `held` things on hold, `hooks` of them hooks,
/// which can't be run again; nothing of none.
fn words(held: usize, hooks: usize) -> Option<String> {
    if hooks > 0 {
        let which = if held == 1 {
            String::from(
                "One thing that starts on an event is on hold: it won't start until you look.",
            )
        } else {
            format!(
                "{held} things that run on their own are on hold: they won't run until you look."
            )
        };
        return Some(format!(
            "{which} Open the Schedule tab: Needs you says why, and what you can do."
        ));
    }
    let which = match held {
        0 => return None,
        1 => String::from("One thing you scheduled is on hold: it won't run until you look."),
        held => format!("{held} things you scheduled are on hold: they won't run until you look."),
    };
    Some(format!(
        "{which} Open the Schedule tab: Needs you says why, and you can run it again or mark it resolved."
    ))
}

/// What the owner is told when nothing they scheduled can run: which of
/// their schedules can't be read, when `damaged` names any whose id can be
/// said, and the command that removes it.
pub(crate) fn stuck_words(damaged: &[String]) -> String {
    let named: Vec<&str> = damaged
        .iter()
        .map(String::as_str)
        .filter(|id| is_schedule_id(id))
        .take(NAMED)
        .collect();
    let more = damaged.len().saturating_sub(named.len());
    let (which, remove) = match named.as_slice() {
        [] => return String::from(STUCK),
        [only] if more == 0 => (
            format!("one of your schedules, {only}"),
            format!("`hatchling-broker schedule remove {only}`, run as yourself,"),
        ),
        _ => {
            let count = damaged.len();
            let rest = if more == 0 {
                String::new()
            } else {
                format!(" and {more} more")
            };
            (
                format!("{count} of your schedules: {}{rest}", named.join(", ")),
                String::from(
                    "`hatchling-broker schedule remove`, run as yourself with one of those ids,",
                ),
            )
        }
    };
    format!(
        "Nothing you scheduled is running, and what starts on an event may not be either: Hatchling can't read {which}. While one can't be read, none runs. {remove} removes that one and no other. If you have a backup, `hatchling-broker doctor`, run as root, says how to restore it instead."
    )
}

/// Whether `id` is as Hatchling writes a schedule's: said to the owner in a
/// command to run, it holds nothing but `sch-` and lowercase hex digits.
fn is_schedule_id(id: &str) -> bool {
    id.strip_prefix("sch-").is_some_and(|hex| {
        (1..=MAX_ID_HEX).contains(&hex.len())
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// What the owner is told of `left` schedules whose last fire can't be saved
/// as held; nothing of none.
fn left_words(left: usize) -> Option<String> {
    let which = match left {
        0 => return None,
        1 => String::from(
            "One thing you scheduled can't run yet: Hatchling was restarted during its last run, and can't save that.",
        ),
        left => format!(
            "{left} things you scheduled can't run yet: Hatchling was restarted during their last runs, and can't save that."
        ),
    };
    Some(format!(
        "{which} It tries again every minute. If this goes on, `hatchling-broker doctor`, run as root, says what to do."
    ))
}

/// Says `text` in the owner's chat, as Hatchling. Whether an app could be
/// told.
pub(crate) fn tell(config: &Config, text: &str) -> bool {
    tell_in(config, None, text)
}

/// [`tell`], in the side chat `chat` it's about: in the main one with none.
/// Nobody is told of one that was deleted.
pub(crate) fn tell_in(config: &Config, chat: Option<&str>, text: &str) -> bool {
    match crate::approval::random_hex("held-") {
        Ok(message_id) => {
            crate::app_stream::stream(config).event(UiEventBody::ChatMessage(ChatMessage {
                chat_id: String::from(chat.unwrap_or(crate::api_ops::LOCAL_CHAT)),
                message_id,
                author: ChatAuthor::System,
                run: None,
                out_of_steps: false,
                remembered: None,
                brings_back: None,
                spoken: false,
                text: text.to_owned(),
            }))
        }
        Err(error) => {
            tracing::warn!(%error, "the owner couldn't be told of what waits");
            false
        }
    }
}

/// Keeps `count` in `dir`, written whole beside and put in place.
pub(crate) fn keep(dir: &Path, count: Count) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let next = dir.join(format!("{HELD_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(&serde_json::to_vec(&count)?)?;
    std::fs::rename(&next, dir.join(HELD_FILE))
}

/// How much waits, as the broker last kept it in `dir`.
///
/// # Errors
///
/// Why it isn't known: none is kept ([`std::io::ErrorKind::NotFound`]), or
/// what's there doesn't read.
pub(crate) fn kept_in(dir: &Path) -> std::io::Result<Count> {
    let mut text = Vec::new();
    std::fs::File::open(dir.join(HELD_FILE))?
        .take(MAX_FILE_BYTES)
        .read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

#[cfg(test)]
mod tests;
