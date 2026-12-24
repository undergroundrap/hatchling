//! The scripts that schedules run (WO-079): the approved copy of each, sealed
//! beside its schedule, and how its runs went.
//!
//! The copy is an entry of its own. A run takes it only through
//! [`SealedScheduleStore::script_of`], which holds it against the hash and
//! the length in the schedule's record: a copy that isn't the one the owner
//! approved is never handed on. The two are written under one hold of the
//! store, the copy first, so no schedule is ever due without its script.

use std::sync::PoisonError;

use hatchling_artifact::request::sha256_hex;
use hatchling_core::ui::ScheduleScript;
use hatchling_core::{ScriptEnd, ScriptRan};
use hatchling_scheduler::{Creator, Schedule, ScheduledScript, Timestamp, validate};
use hatchling_vault::{OpensStores, SealedVault, Secret};

use super::{
    INDEX, MAX_SCHEDULES, SCHEDULE_ID_PREFIX, STORE, ScheduleGrant, ScheduleRefusal,
    ScheduleResult, ScheduleSpec, SealedScheduleStore, creatable, entry_name, read_json,
    secret_name, write_json,
};
use crate::approved_script::ProposedScript;
use crate::{Config, Error};

/// The channel a script's output goes to, the owner's chat, and all a script
/// may ever do.
const CHANNEL: &str = crate::schedule_proposals::CHANNEL;

/// The entry that keeps the approved copy of the schedule `id`'s script.
fn script_name(id: &str) -> String {
    format!("script-{id}")
}

/// What the store has of the script a schedule runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptScript {
    /// There's no such schedule, or it's no script's.
    None,
    /// The copy is missing, or it isn't the one the owner approved.
    Changed,
    /// It, whole, as the owner approved it.
    Whole(ScheduledScript, Vec<u8>),
}

impl SealedScheduleStore<'_> {
    /// Stores `schedule`, which runs `script`, with the copy itself, unless
    /// the store is full.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then the copy isn't kept.
    pub(crate) fn insert_script(&self, schedule: &Schedule, script: &[u8]) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        if index.len() >= MAX_SCHEDULES {
            return Ok(false);
        }
        let copy = Secret::new(script.to_vec()).map_err(|source| Error::Vault { source })?;
        vault
            .store(&secret_name(&script_name(&schedule.id))?, &copy)
            .map_err(|source| Error::Vault { source })?;
        index.push(schedule.id.clone());
        let kept = write_json(&vault, &entry_name(&schedule.id), schedule)
            .and_then(|()| write_json(&vault, INDEX, &index));
        if let Err(error) = kept {
            // A schedule that landed all the same finds no copy, and runs
            // nothing.
            Self::drop_script(&vault, &schedule.id);
            return Err(error);
        }
        Ok(true)
    }

    /// Lets go of the copy kept for the schedule `id`, if there's one.
    pub(super) fn drop_script(vault: &SealedVault<'_>, id: &str) {
        if let Ok(name) = secret_name(&script_name(id)) {
            let _ = vault.remove(&name);
        }
    }

    /// The script that the schedule `id` runs, held against what the owner
    /// approved.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure, a copy that can't be opened
    /// among them.
    pub(crate) fn script_of(&self, id: &str) -> Result<KeptScript, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(script) = Self::latest(&vault, id)?.and_then(|stored| stored.script) else {
            return Ok(KeptScript::None);
        };
        let copy = match vault.fetch(&secret_name(&script_name(id))?) {
            Ok(copy) => copy,
            Err(hatchling_vault::Error::NotFound { .. }) => return Ok(KeptScript::Changed),
            Err(source) => return Err(Error::Vault { source }),
        };
        let bytes = copy.as_bytes();
        let same =
            u32::try_from(bytes.len()) == Ok(script.bytes) && sha256_hex(bytes) == script.sha256;
        Ok(if same {
            KeptScript::Whole(script, bytes.to_vec())
        } else {
            KeptScript::Changed
        })
    }

    /// Whether a copy is kept for `id`, whose record names no script: an
    /// older Hatchling wrote the record since, and dropped what it didn't
    /// know. Then its runs were never meant for an agent.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn lost_its_script(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        match vault.fetch(&secret_name(&script_name(id))?) {
            Ok(_) => Ok(true),
            Err(hatchling_vault::Error::NotFound { .. }) => Ok(false),
            // Something is kept there, and it can't be read.
            Err(source) => Err(Error::Vault { source }),
        }
    }

    /// Keeps `ran`, how the run just over of the schedule `id`'s script went,
    /// and counts it if it failed. Returns whether that stopped the
    /// schedule: `false` for one that runs no more anyway, gone or done.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn script_ran(&self, id: &str, ran: ScriptRan) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok(false);
        };
        let Some(script) = stored.script.as_mut() else {
            return Ok(false);
        };
        script.last = Some(ran);
        if ran.end.failed() {
            script.failures = script.failures.saturating_add(1);
        } else if ran.end == ScriptEnd::Done {
            script.failures = 0;
        }
        let stopped = script.stopped() && !stored.ledger.exhausted;
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(&vault, &entry_name(id), &stored)?;
        Ok(stopped)
    }

    /// Writes the record of `id` as an older Hatchling would, which drops the
    /// script it doesn't know.
    #[cfg(test)]
    pub(crate) fn forget_script(&self, id: &str) {
        let vault = self.vault().unwrap();
        let mut stored = Self::latest(&vault, id).unwrap().unwrap();
        stored.script = None;
        write_json(&vault, &entry_name(id), &stored).unwrap();
    }

    /// Starts the schedule `id` again, whose script failed so often that it
    /// was stopped: it's due `now`, and then at its own times. Returns
    /// whether it was such a one.
    pub(super) fn start_again(
        vault: &SealedVault<'_>,
        id: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let Some(mut stored) = Self::latest(vault, id)? else {
            return Ok(false);
        };
        let Some(script) = stored.script.as_mut().filter(|script| script.stopped()) else {
            return Ok(false);
        };
        script.failures = 0;
        stored.ledger.retried = true;
        stored.next_due = now.as_second();
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(vault, &entry_name(id), &stored)?;
        Ok(true)
    }
}

/// Creates the schedule of `script` that the owner approved, called `name`,
/// at `when`, as theirs, at `now`. All it may ever do is post in their chat.
pub fn create(
    config: &Config,
    key: &dyn OpensStores,
    when: &ScheduleSpec,
    name: &str,
    script: &ProposedScript,
    now: Timestamp,
) -> ScheduleResult {
    if !config.scheduler.enabled() {
        return ScheduleResult::Denied;
    }
    let Ok(id) = crate::approval::random_hex(SCHEDULE_ID_PREFIX) else {
        tracing::error!("schedule id entropy unavailable");
        return ScheduleResult::ScheduleError;
    };
    let mut schedule = match validate(
        id,
        when.clone(),
        name.to_owned(),
        grants(),
        String::from(CHANNEL),
        &creatable(config, Creator::Owner),
        now,
    ) {
        Ok(schedule) => schedule,
        Err(reason) => return ScheduleResult::Refused { reason },
    };
    schedule.task_shown = true;
    schedule.script = Some(ScheduledScript {
        path: script.path().to_owned(),
        sha256: script.sha256().to_owned(),
        bytes: script.bytes(),
        limit_secs: LIMIT_SECS,
        failures: 0,
        last: None,
    });
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    match store.insert_script(&schedule, script.text().as_bytes()) {
        Ok(true) => ScheduleResult::Created { id: schedule.id },
        Ok(false) => ScheduleResult::Refused {
            reason: ScheduleRefusal::Full,
        },
        Err(error) => {
            tracing::error!(%error, "schedule store failed on a script's create");
            ScheduleResult::ScheduleError
        }
    }
}

/// The longest a run of a script may take, in seconds: what a command in the
/// agent's computer has when nothing else is said.
pub const LIMIT_SECS: u32 = 120;

/// All a script may do: post in the owner's chat.
#[must_use]
pub fn grants() -> Vec<ScheduleGrant> {
    vec![ScheduleGrant::ChannelSend {
        channel: String::from(CHANNEL),
    }]
}

/// The script the schedule `id` runs, for its owner to read. Whoever calls
/// this has checked that they're the owner.
pub fn read(config: &Config, key: &dyn OpensStores, id: &str) -> ScheduleScript {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    match store.script_of(id) {
        Ok(KeptScript::Whole(_, bytes)) => String::from_utf8(bytes)
            .map_or(ScheduleScript::Changed, |text| ScheduleScript::Script {
                text,
            }),
        Ok(KeptScript::Changed) => ScheduleScript::Changed,
        Ok(KeptScript::None) => ScheduleScript::NotFound,
        Err(error) => {
            tracing::error!(schedule = %id, %error, "a schedule's script can't be read");
            ScheduleScript::Failed
        }
    }
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
