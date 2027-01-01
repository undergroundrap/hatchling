//! Hatchling pauses itself when the owner has been away (WO-070).
//!
//! The broker keeps when the owner was last there: their own doing
//! through the app's connection or the command line, never a read the app
//! makes by itself, a run's output, a channel's message or a schedule
//! firing ([`counts`]). Past the owner's setting's days, it pauses with
//! `away`, which spares the schedules they marked to keep running.
//! Resuming is theirs.
//!
//! When the owner was last there is one sealed entry in the schedule
//! store, beside the pause's, so a run can't move it. The setting is the
//! owner's, kept in the broker-owned owner directory as the memory mode
//! is: none kept is two weeks, and one that doesn't read is too.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use hatchling_core::ui::{
    AwayAfter, GoalOp, GrantOp, KeptOp, MAX_AWAY_DAYS, PausedBy, ProfileOp, ReviewOp, SaidOp,
    SideChatOp, SignInOp, SkillsOp, SuggestionOp, UiAction,
};
use hatchling_core::{ScheduleOp, SkillOp};
use hatchling_scheduler::Timestamp;
use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};

use crate::config::SchedulerConfig;
use crate::schedule_ops::{read_json, write_json};

/// The file in the owner directory that holds the setting.
pub const AWAY_FILE: &str = "away.json";

/// The largest setting file read.
const MAX_FILE_BYTES: u64 = 256;

/// When the owner was last there: its entry in the schedule store.
const SEEN: &str = "owner-seen";

/// How long after one is written a later sight of the owner isn't: the
/// entry is at most this far behind them, and a busy owner doesn't seal
/// it each action.
pub const SEEN_EVERY_SECS: i64 = 600;

/// One write of the setting at a time.
static WRITES: Mutex<()> = Mutex::new(());

/// When the owner was last written as seen, by this broker, by store.
static WRITTEN: Mutex<Vec<(PathBuf, i64)>> = Mutex::new(Vec::new());

/// The setting, as it's kept.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptSetting {
    after: AwayAfter,
}

/// When the owner was last there, as it's kept: Unix seconds.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    at: i64,
}

/// Whether `after` is a setting the owner may choose: days from 1 to
/// [`MAX_AWAY_DAYS`], or never.
#[must_use]
pub const fn valid(after: AwayAfter) -> bool {
    match after {
        AwayAfter::Days(days) => days >= 1 && days <= MAX_AWAY_DAYS,
        AwayAfter::Never => true,
    }
}

/// The setting kept in `owner_dir`: two weeks when none is, or when what's
/// there can't be opened, doesn't read (logged), or is out of range.
#[must_use]
pub fn setting_in(owner_dir: &Path) -> AwayAfter {
    // None kept, or one that can't be opened, is two weeks alike: the
    // setup reply says which is in force.
    let Ok(file) = std::fs::File::open(owner_dir.join(AWAY_FILE)) else {
        return AwayAfter::DEFAULT;
    };
    let mut text = Vec::new();
    let read = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text);
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= MAX_FILE_BYTES);
    match serde_json::from_slice::<KeptSetting>(&text) {
        Ok(kept) if read.is_ok() && whole && valid(kept.after) => kept.after,
        _ => {
            tracing::error!("the away setting doesn't read: two weeks it is");
            AwayAfter::DEFAULT
        }
    }
}

/// The setting where `scheduler` keeps it: none when scheduling is off,
/// so nothing runs without the owner.
#[must_use]
pub fn setting(scheduler: &SchedulerConfig) -> Option<AwayAfter> {
    scheduler
        .enabled()
        .then(|| setting_in(&scheduler.owner_dir()))
}

/// Keeps `after` as the owner's setting, written whole beside and put in
/// place.
///
/// # Errors
///
/// Why it couldn't be kept: scheduling keeps nothing
/// ([`std::io::ErrorKind::Unsupported`]), or the write failed.
pub fn set(scheduler: &SchedulerConfig, after: AwayAfter) -> std::io::Result<()> {
    if !scheduler.enabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no place to keep the away setting",
        ));
    }
    let dir = scheduler.owner_dir();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let next = dir.join(format!("{AWAY_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(&serde_json::to_vec(&KeptSetting { after })?)?;
    std::fs::rename(&next, dir.join(AWAY_FILE))
}

/// Whether `action`, the owner's, is their being there: what they do, not
/// what the app reads by itself as it connects, refreshes or opens a page.
#[must_use]
pub const fn counts(action: &UiAction) -> bool {
    match action {
        UiAction::SendMessage { .. }
        | UiAction::NewConversation { .. }
        | UiAction::StopRun { .. }
        | UiAction::StopScheduleRun { .. }
        | UiAction::ClearScheduleNote { .. }
        | UiAction::KeepGoing { .. }
        | UiAction::Decide { .. }
        | UiAction::ShareArtifact { .. }
        | UiAction::AttachArtifact { .. }
        | UiAction::SaveFile { .. }
        | UiAction::TakeControl { .. }
        | UiAction::ReturnControl { .. }
        | UiAction::StopBrowser { .. }
        | UiAction::BrowserInput { .. }
        | UiAction::KeepSignedIn { .. }
        | UiAction::SetUsageLimits { .. }
        | UiAction::ChangeSchedule { .. }
        | UiAction::Pause {}
        | UiAction::Resume {}
        | UiAction::SetAway { .. }
        | UiAction::SetModel { .. }
        | UiAction::SetModelReasoning { .. }
        | UiAction::SwitchModelServer { .. }
        | UiAction::GiveCode { .. }
        | UiAction::DeclineCode { .. }
        | UiAction::BeginFileIn { .. }
        | UiAction::FileInPart { .. }
        | UiAction::EndFileIn { .. }
        | UiAction::AnswerFile { .. }
        | UiAction::RemoveInboxFile { .. }
        | UiAction::BeginFileOut { .. }
        | UiAction::FileOutPart { .. }
        | UiAction::RemoveLibraryFile { .. }
        | UiAction::StartCall { .. }
        | UiAction::StopSpeaking { .. }
        | UiAction::EndCall { .. } => true,
        // A call left on sends silence for as long as it's open: the owner
        // is there once words of theirs are heard, not before.
        UiAction::CallSound { .. }
        | UiAction::ReadScheduleScript { .. }
        | UiAction::ListScheduleRuns {}
        | UiAction::ListScheduleNotes { .. }
        | UiAction::OpenArtifact { .. }
        | UiAction::ListDecisions { .. }
        | UiAction::ListCovered {}
        | UiAction::ReadUsage {}
        | UiAction::ReadModel {}
        | UiAction::ReadSetup {}
        | UiAction::ReadFeed {}
        | UiAction::ManageRuns { .. }
        | UiAction::ListInbox {}
        | UiAction::ListWaiting {}
        | UiAction::ListLibrary {}
        | UiAction::ListFolder { .. } => false,
        UiAction::InvokeSkill { op } => matches!(op, SkillOp::Invoke { .. }),
        UiAction::ManageSchedule { op } => !matches!(
            op,
            ScheduleOp::List { .. }
                | ScheduleOp::ListParked { .. }
                | ScheduleOp::ListHeldHooks { .. }
        ),
        UiAction::ManageGrants { op } => !matches!(op, GrantOp::List | GrantOp::ListBlocked),
        UiAction::ManageProfiles { op } => !matches!(op, ProfileOp::List),
        UiAction::ManageSignIns { op } => !matches!(op, SignInOp::List),
        UiAction::ManageChats { op } => !matches!(op, SideChatOp::List),
        UiAction::ManageGoals { op } => !matches!(op, GoalOp::List),
        UiAction::ManageSaid { op } => !matches!(op, SaidOp::List { .. }),
        UiAction::ManageSkills { op } => !matches!(op, SkillsOp::List),
        UiAction::ManageSuggestions { op } => !matches!(op, SuggestionOp::List),
        UiAction::ManageReview { op } => !matches!(op, ReviewOp::List),
        UiAction::ManageMemory { op } => !matches!(
            op,
            KeptOp::List { .. }
                | KeptOp::Mode
                | KeptOp::Loop
                | KeptOp::Document
                | KeptOp::Usage
                | KeptOp::RecentlyForgotten { .. }
        ),
    }
}

/// The store at `root`, where when the owner was last there is kept.
fn vault<'k>(root: &'k Path, key: &'k dyn OpensStores) -> Option<SealedVault<'k>> {
    SealedVault::open_in(root, key, hatchling_vault::Store::SCHEDULES)
        .map_err(|error| tracing::warn!(%error, "the schedule store can't be opened"))
        .ok()
}

/// The owner is there at `now`: kept, unless this broker kept them seen
/// less than [`SEEN_EVERY_SECS`] before it.
///
/// A sighting kept after `now`, by a clock since put back, doesn't hold
/// the next back. Nothing when scheduling is off.
pub fn seen(scheduler: &SchedulerConfig, key: &dyn OpensStores, now: Timestamp) {
    if !scheduler.enabled() {
        return;
    }
    let at = now.as_second();
    let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let last = written.iter_mut().find(|(root, _)| *root == scheduler.root);
    if last
        .as_ref()
        .is_some_and(|(_, last)| (0..SEEN_EVERY_SECS).contains(&at.saturating_sub(*last)))
    {
        return;
    }
    if !keep_seen(scheduler, key, at) {
        return;
    }
    match last {
        Some((_, last)) => *last = at,
        None => written.push((scheduler.root.clone(), at)),
    }
}

/// Keeps the owner seen at `at`, and whether that was kept.
fn keep_seen(scheduler: &SchedulerConfig, key: &dyn OpensStores, at: i64) -> bool {
    let Some(vault) = vault(&scheduler.root, key) else {
        return false;
    };
    write_json(&vault, SEEN, &Seen { at })
        .map_err(|error| tracing::warn!(%error, "when the owner was last there wasn't kept"))
        .is_ok()
}

/// When the owner was last there, in Unix seconds: none when it was never
/// kept, or can't be read.
pub(crate) fn last_seen(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Option<i64> {
    let vault = vault(&scheduler.root, key)?;
    match read_json::<Seen>(&vault, SEEN) {
        Ok(seen) => seen.map(|seen| seen.at),
        Err(error) => {
            tracing::warn!(%error, "when the owner was last there can't be read: counted from now");
            None
        }
    }
}

/// Before each tick, at `now`: pauses with `away` when the owner hasn't
/// been there for the setting's days, and whether it did.
///
/// Nothing when scheduling is off, the setting is never, or Hatchling is
/// already paused, whoever paused it: the away pause is set once, as the
/// owner's absence passes the setting, never again each tick. When the
/// owner was last there was never kept, can't be read, or is later than
/// now by more than [`SEEN_EVERY_SECS`] (kept by a clock that was ahead),
/// it's counted from now.
pub fn check(scheduler: &SchedulerConfig, key: &dyn OpensStores, now: Timestamp) -> bool {
    let Some(AwayAfter::Days(days)) = setting(scheduler) else {
        return false;
    };
    if crate::pause_ops::pause_here(scheduler, key).is_some() {
        return false;
    }
    let at = now.as_second();
    let last = match last_seen(scheduler, key) {
        Some(last) if last <= at.saturating_add(SEEN_EVERY_SECS) => last,
        Some(_) | None => {
            keep_seen(scheduler, key, at);
            return false;
        }
    };
    let away = last.saturating_add(i64::from(days).saturating_mul(86_400));
    if at < away {
        return false;
    }
    // Were the computer off as they'd been away that long, what came due
    // after is held back as if it hadn't been.
    let from = Timestamp::from_second(away).unwrap_or(now);
    match crate::pause_ops::pause_due(scheduler, key, now, PausedBy::Away, from) {
        Ok(_) => {
            tracing::warn!(
                days,
                "the owner has been away past their setting: Hatchling paused itself"
            );
            true
        }
        Err(error) => {
            tracing::error!(%error, "the owner has been away past their setting, and Hatchling couldn't pause");
            false
        }
    }
}

#[cfg(test)]
mod tests;
