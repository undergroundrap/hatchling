//! Tells the owner of scheduled work that waits for them (#1281).
//!
//! A schedule whose last fire is of unknown outcome, or that a stopped run
//! left held, doesn't fire until the owner looks. The app's Schedule tab
//! shows it, but an owner who doesn't open it would only notice what
//! stopped coming. So the broker says it in the chat, in its own words: at
//! its first look after it starts, when one more is held, and each week
//! while any is. It names no task, which an agent may have written. A run
//! stopped for a secret is told of as it happens, so that hold waits for
//! the week. One record that can't be read stops every schedule, and is
//! told of the same way.
//!
//! What waits is counted beside the owner's settings, where doctor, which
//! can't open the sealed store, reads it. While it can't be counted, no
//! count is kept: doctor says it isn't known, never that none waits.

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

/// How much waits for the owner, as it's kept.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Count {
    /// The schedules held.
    pub(crate) held: usize,
    /// The schedules whose record can't be read: while any is, none fires.
    pub(crate) damaged: usize,
}

/// What the owner was told of scheduled work, by this broker.
#[derive(Debug, Default)]
pub(crate) struct HeldNotice {
    /// When they were last told, or nothing last waited, in Unix seconds.
    last: Option<i64>,
    /// The schedules held when they were last told, and since.
    seen: BTreeSet<String>,
    /// The records that couldn't be read then.
    damaged: usize,
    /// The count last kept.
    kept: Option<Count>,
}

impl HeldNotice {
    /// Looks at the owner's schedules at `now`: tells them of what waits
    /// when it's time to, and keeps how much does.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error`] if the store can't be read: then no count
    /// is kept.
    pub(crate) fn look(
        &mut self,
        config: &Config,
        key: &dyn OpensStores,
        now: Timestamp,
    ) -> Result<(), crate::Error> {
        if !config.scheduler.enabled() {
            return Ok(());
        }
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, key);
        let waiting = match store.waiting() {
            Ok(waiting) => waiting,
            Err(error) => {
                self.kept = None;
                let _ = std::fs::remove_file(config.scheduler.owner_dir().join(HELD_FILE));
                return Err(error);
            }
        };
        let count = Count {
            held: waiting.held.len(),
            damaged: waiting.damaged,
        };
        let more = self.more(&waiting);
        if self.kept != Some(count) {
            match keep(&config.scheduler.owner_dir(), count) {
                Ok(()) => self.kept = Some(count),
                Err(error) => {
                    tracing::warn!(%error, "how many schedules wait wasn't kept for doctor");
                }
            }
        }
        let now = now.as_second();
        let told = words(count).is_none_or(|text| {
            let time = more || self.is_time(now);
            time && tell(config, &text)
        });
        if told {
            self.last = Some(now);
        }
        if told || !more {
            self.seen = waiting.held.into_iter().map(|(id, _)| id).collect();
            self.damaged = waiting.damaged;
        }
        Ok(())
    }

    /// Whether one more schedule is held than the owner knows of, or a
    /// record stopped reading.
    fn more(&self, waiting: &Waiting) -> bool {
        waiting.damaged > self.damaged
            || waiting
                .held
                .iter()
                .any(|(id, said)| !said && !self.seen.contains(id))
    }

    /// Whether to tell at `now`: the first time since the broker started,
    /// a week since the last, or after the clock was set back.
    fn is_time(&self, now: i64) -> bool {
        self.last
            .is_none_or(|last| now < last || now.saturating_sub(last) >= AGAIN_SECS)
    }
}

/// What the owner is told of `count`; nothing when nothing waits.
fn words(count: Count) -> Option<String> {
    if count.damaged > 0 {
        return Some(String::from(
            "Nothing you scheduled is running: Hatchling can't read one of its records. `hatchling-broker doctor`, run as root, says what to do.",
        ));
    }
    let which = match count.held {
        0 => return None,
        1 => String::from("One thing you scheduled is on hold: it won't run until you look."),
        held => format!("{held} things you scheduled are on hold: they won't run until you look."),
    };
    Some(format!(
        "{which} Open the Schedule tab: Needs you says why, and you can run it again or mark it resolved."
    ))
}

/// Says `text` in the owner's chat, as Hatchling. Whether an app could be
/// told.
fn tell(config: &Config, text: &str) -> bool {
    match crate::approval::random_hex("held-") {
        Ok(message_id) => {
            crate::app_stream::stream(config).event(UiEventBody::ChatMessage(ChatMessage {
                chat_id: String::from(crate::api_ops::LOCAL_CHAT),
                message_id,
                author: ChatAuthor::System,
                run: None,
                out_of_steps: false,
                remembered: None,
                text: text.to_owned(),
            }))
        }
        Err(error) => {
            tracing::warn!(%error, "the owner couldn't be told of held schedules");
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
