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
use hatchling_scheduler::{Creator, FileNow, Schedule, ScheduledScript, Timestamp, validate};
use hatchling_vault::{OpensStores, SealedVault, Secret};

use super::{
    INDEX, MAX_SCHEDULES, SCHEDULE_ID_PREFIX, STORE, ScheduleGrant, ScheduleRefusal,
    ScheduleResult, ScheduleSpec, SealedScheduleStore, SideAsk, creatable, damaged, entry_name,
    read_json, record, secret_name, undelivered_answer, whole, write_json,
};
use crate::approved_script::ProposedScript;
use crate::{Config, Error};

/// The channel a script's output goes to, the owner's chat, and all a script
/// may ever do.
const CHANNEL: &str = crate::schedule_proposals::CHANNEL;

/// What the record of a script's schedule has as its task, whatever the
/// script is called. No run of it is given this here. A Hatchling that
/// doesn't know scripts would start an agent with it, so there are no words
/// in it that an agent chose.
const TASK: &str = "This schedule is for a script that its owner approved, and this version of Hatchling can't run it. Do nothing else: tell them so, and that a newer version can.";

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

/// Whether `error`, reading an entry of a restored store, says that no script
/// can run by it: it's damaged, so no broker reads it either, or its envelope
/// is older than scripts are.
const fn no_script_in(error: &Error) -> bool {
    damaged(error)
        || matches!(
            error,
            Error::Vault {
                source: hatchling_vault::Error::OldEnvelope { .. }
            }
        )
}

/// What comes after a run of a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// It goes on as it was.
    GoesOn,
    /// That failure was one too many: it's stopped until its owner starts it.
    Stopped,
    /// It was to run once, and that was it.
    Over,
    /// Its schedule is gone.
    Removed,
}

/// What a run found of the file its script was taken from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing: it wasn't looked at.
    Nothing,
    /// It's as the owner approved it.
    Same,
    /// It isn't.
    Now(FileNow),
}

impl SealedScheduleStore<'_> {
    /// Stores `schedule`, which runs `script`, with the copy itself, unless
    /// the store is full. A schedule whose script was taken from the same
    /// file is replaced by it, at the moment the list of schedules is
    /// written: there's no time at which both are on it, or neither.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then the copy isn't kept.
    pub(crate) fn insert_script(&self, schedule: &Schedule, script: &[u8]) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let path = schedule.script.as_ref().map(|script| script.path.as_str());
        let old = Self::of_file(&vault, &index, path.unwrap_or_default())?;
        if index.len().saturating_sub(old.len()) >= MAX_SCHEDULES {
            return Ok(false);
        }
        let copy = Secret::new(script.to_vec()).map_err(|source| Error::Vault { source })?;
        vault
            .store(&secret_name(&script_name(&schedule.id))?, &copy)
            .map_err(|source| Error::Vault { source })?;
        index.retain(|id| old.iter().all(|old| old.id != *id));
        index.push(schedule.id.clone());
        for answer in old.iter().cloned().filter_map(undelivered_answer) {
            Self::keep_answer(&vault, &answer);
        }
        let kept = write_json(&vault, &entry_name(&schedule.id), schedule)
            .and_then(|()| write_json(&vault, INDEX, &index));
        if let Err(error) = kept {
            // A schedule that landed all the same finds no copy, and runs
            // nothing.
            self.drop_script(&vault, &schedule.id);
            return Err(error);
        }
        for old in old {
            tracing::info!(schedule = %old.id, by = %schedule.id, "a script's schedule was replaced");
            if let Ok(name) = secret_name(&entry_name(&old.id)) {
                let _ = vault.remove(&name);
            }
            self.drop_script(&vault, &old.id);
        }
        Ok(true)
    }

    /// The schedules of `index` that run a script taken from the file at
    /// `path`. One whose record can't be read isn't known to be one.
    fn of_file(
        vault: &SealedVault<'_>,
        index: &[String],
        path: &str,
    ) -> Result<Vec<Schedule>, Error> {
        let stored: Vec<Option<Schedule>> = index
            .iter()
            .map(|id| whole(vault, id))
            .collect::<Result<_, _>>()?;
        let of_it = |stored: &Schedule| {
            let script = stored.script.as_ref();
            script.is_some_and(|script| script.path == path)
        };
        Ok(stored.into_iter().flatten().filter(of_it).collect())
    }

    /// The schedules that run a script taken from the file at `path`: what a
    /// yes to another script of that file replaces.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn scripts_of_file(&self, path: &str) -> Result<Vec<Schedule>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        Self::of_file(&vault, &index, path)
    }

    /// Stops every script in this store until its owner starts it: the store
    /// comes back from a backup, and they may have removed any of them since
    /// that was made. Returns how many there are: `None` when the list of
    /// schedules can't be read, by a broker either, so none of them runs.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then any of them may still
    /// run, so the store isn't one to put in place.
    pub(crate) fn stop_restored(&self) -> Result<Option<usize>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = match read_json(&vault, INDEX) {
            Ok(index) => index.unwrap_or_default(),
            Err(error) if no_script_in(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut stopped = 0_usize;
        for id in &index {
            let mut stored = match record(&vault, id) {
                Ok(stored) => stored,
                Err(error) if no_script_in(&error) => continue,
                Err(error) => return Err(error),
            };
            let Some(script) = stored.script.as_mut() else {
                continue;
            };
            script.restored = true;
            stored.ledger.revision = stored.ledger.revision.saturating_add(1);
            write_json(&vault, &entry_name(id), &stored)?;
            stopped = stopped.saturating_add(1);
        }
        Ok(Some(stopped))
    }

    /// Lets go of the copy kept for the schedule `id`, if there's one, as its
    /// schedule goes: a run of it that waits or goes on is ended first, an
    /// agent's too. The runs that ended.
    pub(super) fn drop_script(&self, vault: &SealedVault<'_>, id: &str) -> Vec<String> {
        let ended = crate::run_launcher::end_removed(self.root, id);
        if let Ok(name) = secret_name(&script_name(id)) {
            let _ = vault.remove(&name);
        }
        ended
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

    /// Whether there's a schedule `id`: it may have been removed since its run
    /// was claimed.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn is_kept(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        Ok(index.iter().any(|stored| stored == id))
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

    /// Takes the schedule `id`, whose record lost its script to an older
    /// Hatchling, off the clock: this was its last fire, and once its owner
    /// is told, it goes. It could only ever fail.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn end_lost(&self, id: &str) -> Result<(), Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok(());
        };
        stored.ledger.exhausted = true;
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(&vault, &entry_name(id), &stored)
    }

    /// Keeps `ran`, how the run just over of the schedule `id`'s script went,
    /// counts it if it failed, and keeps what it `found` of the file it was
    /// taken from. Returns what comes next, and whether the owner is to be
    /// told of that file: once for each thing it becomes.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn script_ran(
        &self,
        id: &str,
        ran: ScriptRan,
        found: &Found,
    ) -> Result<(Next, bool), Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok((Next::Removed, false));
        };
        let Some(script) = stored.script.as_mut() else {
            return Ok((Next::Removed, false));
        };
        let tell = match found {
            Found::Nothing => false,
            Found::Same => {
                script.file_told = None;
                false
            }
            Found::Now(file) => {
                let news = script.file_told.as_ref() != Some(file);
                script.file_told = Some(file.clone());
                news
            }
        };
        script.last = Some(ran);
        if ran.end.failed() {
            script.failures = script.failures.saturating_add(1);
        } else if ran.end == ScriptEnd::Done {
            script.failures = 0;
        }
        let next = if stored.ledger.exhausted {
            Next::Over
        } else if script.stopped() {
            Next::Stopped
        } else {
            Next::GoesOn
        };
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(&vault, &entry_name(id), &stored)?;
        Ok((next, tell))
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

    /// Puts `other` in place of the approved copy of `id`, or nothing, as
    /// whoever has the store's key could.
    #[cfg(test)]
    pub(crate) fn spoil_copy(&self, id: &str, other: Option<&[u8]>) {
        let vault = self.vault().unwrap();
        let name = secret_name(&script_name(id)).unwrap();
        if let Some(other) = other {
            let copy = Secret::new(other.to_vec()).unwrap();
            vault.store(&name, &copy).unwrap();
        } else {
            vault.remove(&name).unwrap();
        }
    }

    /// Puts `record` in the store as the schedule `id`, as whoever wrote it
    /// did.
    #[cfg(test)]
    pub(crate) fn put_as_written(&self, id: &str, record: &serde_json::Value) {
        let vault = self.vault().unwrap();
        let mut index: Vec<String> = read_json(&vault, INDEX).unwrap().unwrap_or_default();
        index.push(id.to_owned());
        write_json(&vault, &entry_name(id), record).unwrap();
        write_json(&vault, INDEX, &index).unwrap();
    }

    /// Starts the schedule `id` again, whose script was stopped
    /// ([`ScheduledScript::stopped`]): it's due `now`, and then at its own
    /// times. Returns whether it was such a one.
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
        script.start();
        stored.ledger.retried = true;
        stored.next_due = now.as_second();
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(vault, &entry_name(id), &stored)?;
        Ok(true)
    }
}

/// Creates the schedule of `script` that the owner approved, called `name`,
/// at `when`, as theirs, at `now`.
///
/// All it may ever do is post in the chat it was asked in: `asked_in` when
/// that was a side one, which its schedule keeps (WO-078), or their main one.
pub fn create(
    (config, key): (&Config, &dyn OpensStores),
    when: &ScheduleSpec,
    (name, asked_in): (&str, Option<SideAsk<'_>>),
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
    schedule.task = String::from(TASK);
    schedule.task_shown = true;
    schedule.script = Some(ScheduledScript {
        name: name.to_owned(),
        path: script.path().to_owned(),
        sha256: script.sha256().to_owned(),
        bytes: script.bytes(),
        limit_secs: LIMIT_SECS,
        approved_at: now.as_second(),
        ..ScheduledScript::default()
    });
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    schedule.asked_in = asked_in.map(|asked| store.asked_in(asked));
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
