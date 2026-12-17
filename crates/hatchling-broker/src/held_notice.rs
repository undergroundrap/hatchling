//! Tells the owner that schedules are held for them (#1281).
//!
//! A schedule whose last fire is of unknown outcome, or whose run was
//! stopped for a secret, doesn't fire until the owner looks. The app's
//! Scheduled work page shows it, but an owner who doesn't open that page
//! would only notice what stopped coming. So the broker says it in the
//! chat, in its own words: at its first look after it starts, which is
//! when a fire cut short becomes held, and each week while any is. It
//! names no task, which an agent may have written. And it keeps how many
//! there are beside the owner's settings, where doctor, which can't open
//! the sealed store, reads it.
//!
//! A run stopped for a secret is told of as it happens, so one that comes
//! while the broker runs waits for the week.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

use hatchling_core::ui::{ChatAuthor, ChatMessage, UiEventBody};
use hatchling_scheduler::{Store as _, Timestamp};
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use crate::config::Config;

/// The file in the owner directory that says how many are held.
const HELD_FILE: &str = "held.json";

/// The largest such file read.
const MAX_FILE_BYTES: u64 = 256;

/// How long after the owner was told they're told again.
const AGAIN_SECS: i64 = 7 * 24 * 60 * 60;

/// How many schedules are held, as it's kept.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptCount {
    held: usize,
}

/// What the owner was told of held schedules, by this broker.
#[derive(Debug, Default)]
pub(crate) struct HeldNotice {
    /// When they were last told, or none was last held, in Unix seconds.
    last: Option<i64>,
    /// The count last kept.
    kept: Option<usize>,
}

impl HeldNotice {
    /// Looks at the owner's schedules at `now`: tells them of the held
    /// ones when it's time to, and keeps how many there are.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error`] if the schedules can't be loaded.
    pub(crate) fn look(
        &mut self,
        config: &Config,
        key: &dyn OpensStores,
        now: Timestamp,
    ) -> Result<(), crate::Error> {
        if !config.scheduler.enabled() {
            return Ok(());
        }
        let held = crate::SealedScheduleStore::new(&config.scheduler.root, key)
            .load()?
            .iter()
            .filter(|schedule| crate::schedule_ops::is_held(schedule))
            .count();
        if self.kept != Some(held) {
            match keep(&config.scheduler.owner_dir(), held) {
                Ok(()) => self.kept = Some(held),
                Err(error) => {
                    tracing::warn!(%error, "how many schedules are held wasn't kept for doctor");
                }
            }
        }
        let now = now.as_second();
        if held == 0 || (self.is_time(now) && tell(config, &words(held))) {
            self.last = Some(now);
        }
        Ok(())
    }

    /// Whether to tell at `now`: the first time since the broker started,
    /// a week since the last, or after the clock was set back.
    fn is_time(&self, now: i64) -> bool {
        self.last
            .is_none_or(|last| now < last || now.saturating_sub(last) >= AGAIN_SECS)
    }
}

/// What the owner is told of `held` schedules.
fn words(held: usize) -> String {
    let which = if held == 1 {
        String::from("One of your schedules is on hold: it won't run again until you look.")
    } else {
        format!("{held} of your schedules are on hold: they won't run again until you look.")
    };
    format!(
        "{which} Open Scheduled work: Needs you says why, and you can run it again or mark it resolved."
    )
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

/// Keeps `held` in `dir`, written whole beside and put in place.
fn keep(dir: &Path, held: usize) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let next = dir.join(format!("{HELD_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(&serde_json::to_vec(&KeptCount { held })?)?;
    std::fs::rename(&next, dir.join(HELD_FILE))
}

/// How many schedules are held, as the broker last kept it in `dir`.
///
/// # Errors
///
/// Why it isn't known: none is kept ([`std::io::ErrorKind::NotFound`]), or
/// what's there doesn't read.
pub(crate) fn kept_in(dir: &Path) -> std::io::Result<usize> {
    let mut text = Vec::new();
    std::fs::File::open(dir.join(HELD_FILE))?
        .take(MAX_FILE_BYTES)
        .read_to_end(&mut text)?;
    Ok(serde_json::from_slice::<KeptCount>(&text)?.held)
}

#[cfg(test)]
mod tests;
