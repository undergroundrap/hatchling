//! The broker's schedule store, the schedule session ops, and the
//! delivery path for scheduled output.
//!
//! **The store is sealed and broker-private.** It is a [`SealedVault`]
//! under its own key, at its own root
//! (`HATCHLING_SCHEDULER_DIR`). Config parsing keeps that root apart
//! from the credential vault's, so neither store holds the other's
//! entries. A cell creates a schedule and learns its id; it lists what
//! it may see (never a task's text) and cancels by id.
//!
//! **Its layout:** one sealed entry per schedule (`schedule-<id>`), an
//! index of ids (the vault deliberately has no list op), and parked
//! results the same way (`parked-<n>` plus `parked-index`). All of it is
//! bounded: [`MAX_SCHEDULES`], [`MAX_PARKED`], and each entry within the
//! vault's size limit.
//!
//! **Who made it.** Each schedule records its [`Creator`]: the owner,
//! through the local API, or the agent, through a session (a cell, or a
//! run asking for its follow-up). A cell lists and cancels only the
//! agent's; the owner's it can neither see nor cancel, and a cancel of
//! one answers `NotFound`, as for an id that doesn't exist. Cells aren't
//! told apart from each other: every agent session runs as the one
//! agent uid and names its own cell, so until WO-007 binds a session to
//! the cell the broker spawned, "the agent's" is every agent session's.
//!
//! **"The creator's grants"** are the broker's grants for the session
//! peer, the one authorized uid, translated into the schedule vocabulary
//! by [`held_grants`]. A schedule may hold only those, and a fire gets
//! only those it still holds.
//!
//! **Hooks ** live in the same sealed store (`hook-<id>` plus
//! `hook-index`, at most [`MAX_HOOKS`]), created and cancelled through the
//! peer-authorized session like schedules. A hook's event source must be
//! one the broker can authenticate for the creator
//! ([`authenticated_channels`], or an existing schedule).
//!
//! **Follow-ups ** are one-shot schedules a run asks for through
//! its own session, the one scheduler op that session has
//! ([`FollowupScope`]). The broker, not the request, supplies the run's
//! grants, channel, and depth; each run gets one.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hatchling_channel::{ChannelId, LocalHub, Message, SenderId};
use hatchling_core::ui::{ChatMemory, MAX_MISSED_COUNTED, MissedFire};
use hatchling_core::{
    FeedSpec, HeldFire, HeldHook, HookOp, HookResult, HookSource, MAX_SECRET_BYTES, ParkedSummary,
    ScheduleGrant, ScheduleKind, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleSpec,
    ScheduleSummary, ScriptSummary, SecretName,
};
use hatchling_scheduler::dispatcher::LOST_SCRIPT;
use hatchling_scheduler::{
    AskedIn, Claim, ComesBack, Creator, Delivery, Dispatcher, Ending, FailureNotice,
    FollowupParent, Hook, InFlight, Launcher, Occurrence, OccurrenceState, Parked, Schedule,
    Services, Sources, Store, TickReport, Timestamp, Timing, WaitNotice, validate,
    validate_followup, validate_hook,
};
use hatchling_vault::{OpensStores, SealedVault, Secret};

use crate::config::FollowupScope;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::side::{Answers, SideChats};
use crate::conversation_store::unseen::Said;
use crate::error::damaged_at;
use crate::{Config, Error};

mod change;
pub mod script;

pub use change::change_schedule;

/// The side chat that what's to be done later is asked in, where it's answered
/// (#1494).
#[derive(Debug, Clone, Copy)]
pub struct SideAsk<'a> {
    /// The chat.
    pub chat: &'a str,
    /// Whether it's kept separate as this is asked (WO-082).
    pub apart: bool,
    /// How it comes back, when it was deleted by then and that was kept with
    /// what's asked for: the schedules may not say it any more.
    pub back: Option<&'a AskedIn>,
}

/// Most schedules the store keeps.
pub const MAX_SCHEDULES: usize = 64;

/// Most parked results the store keeps.
///
/// Past it a result isn't parked: it stays in its schedule's record, and
/// that schedule's next fire is refused until it is resolved (WO-025).
/// Nothing kept is dropped,
/// loudly.
pub const MAX_PARKED: usize = 64;

/// Longest parked text kept, in bytes. Longer output is cut at a char
/// boundary and marked, so every parked entry fits the vault's bound.
pub const MAX_PARKED_TEXT_BYTES: usize = 16 * 1024;

/// Every schedule id starts with this.
pub const SCHEDULE_ID_PREFIX: &str = "sch-";

/// Most hooks the store keeps.
pub const MAX_HOOKS: usize = 64;

/// Every hook id starts with this, so a hook id is never a schedule id.
pub const HOOK_ID_PREFIX: &str = "hk-";

const INDEX: &str = "schedule-index";
const PARKED_INDEX: &str = "parked-index";
const HOOK_INDEX: &str = "hook-index";

/// The runs that have taken their one follow-up, by run token. A run's
/// entry is released when the run ends, so this holds live runs only.
static FOLLOWUPS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Takes `run`'s one follow-up. False when it already has.
fn claim_followup(run: &str) -> bool {
    FOLLOWUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run.to_owned())
}

/// Releases `run`'s follow-up claim: the run ended, or its follow-up was
/// not stored after all.
pub(crate) fn release_followup(run: &str) {
    FOLLOWUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run);
}

/// Whether the owner may change `schedule` ([`change_schedule`]).
pub(crate) fn owner_may_change(schedule: &Schedule) -> bool {
    hatchling_scheduler::change::may_change(schedule, &change::PAGES)
}

/// The channels whose messages the broker authenticates for the peer.
///
/// That is the local channel, when the broker has an ingress for it (its
/// kernel peer gate is the authentication) and the peer has the
/// channel. No other channel has an authenticated ingress in v0.1.
#[must_use]
pub fn authenticated_channels(config: &Config) -> BTreeSet<String> {
    let local = ChannelId::local().0;
    if config.channel_ingress.is_some() && config.channels.contains(&local) {
        BTreeSet::from([local])
    } else {
        BTreeSet::new()
    }
}

/// Serializes every store change in the process: sessions create and
/// cancel on their own threads, and the dispatcher updates beside them.
static STORE: Mutex<()> = Mutex::new(());

/// The creator's grants, in the schedule vocabulary: every grant the
/// broker's configuration gives the authorized peer.
#[must_use]
pub fn held_grants(config: &Config) -> BTreeSet<ScheduleGrant> {
    let egress = config
        .egress
        .grants
        .iter()
        .map(|destination| ScheduleGrant::Egress {
            destination: destination.clone(),
        });
    let memory = config
        .memory
        .grants
        .iter()
        .map(|grant| ScheduleGrant::Memory {
            scope: grant.scope.clone(),
            action: grant.action.name().to_owned(),
        });
    let goals = config
        .goals
        .grants
        .iter()
        .map(|action| ScheduleGrant::Goals {
            action: action.name().to_owned(),
        });
    let channels = config
        .channels
        .iter()
        .map(|channel| ScheduleGrant::ChannelSend {
            channel: channel.clone(),
        });
    egress.chain(memory).chain(goals).chain(channels).collect()
}

/// Posting to the owner's Feed page ([`crate::feed_page`]).
#[must_use]
pub fn feed_send() -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: String::from(crate::feed_page::FEED_PAGE),
    }
}

/// Suggesting on the owner's Ideas page ([`crate::suggestions`]).
#[must_use]
pub fn ideas_send() -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: String::from(crate::suggestions::IDEAS_PAGE),
    }
}

/// What a schedule the owner makes may hold.
///
/// Every grant the broker holds, and delivering to their Feed and Ideas
/// pages, which are theirs alone. No session holds those, so no agent's
/// schedule can deliver there.
#[must_use]
pub fn owner_schedule_grants(config: &Config) -> BTreeSet<ScheduleGrant> {
    let mut grants = held_grants(config);
    grants.insert(feed_send());
    grants.insert(ideas_send());
    grants
}

/// What a schedule `creator` makes may hold.
fn creatable(config: &Config, creator: Creator) -> BTreeSet<ScheduleGrant> {
    if creator == Creator::Owner {
        owner_schedule_grants(config)
    } else {
        held_grants(config)
    }
}

/// What a cancel came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cancel {
    /// It's gone.
    Done,
    /// There's none that the caller reaches.
    NotFound,
    /// It's on hold, and the caller isn't the owner: it's left as it is.
    OnHold,
}

/// The sealed schedule store at `root`.
#[derive(Debug)]
pub struct SealedScheduleStore<'k> {
    root: &'k Path,
    key: &'k dyn OpensStores,
}

impl<'k> SealedScheduleStore<'k> {
    /// The store at `root`, sealed under `key`. Nothing is opened until
    /// an operation needs it.
    #[must_use]
    pub const fn new(root: &'k Path, key: &'k dyn OpensStores) -> Self {
        Self { root, key }
    }

    fn vault(&self) -> Result<SealedVault<'k>, Error> {
        SealedVault::open_in(self.root, self.key, hatchling_vault::Store::SCHEDULES)
            .map_err(|source| Error::Vault { source })
    }

    /// Stores a new schedule, unless the store is full.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure; `Ok(false)` means full.
    pub fn insert(&self, schedule: &Schedule) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        if index.len() >= MAX_SCHEDULES {
            return Ok(false);
        }
        write_json(&vault, &entry_name(&schedule.id), schedule)?;
        index.push(schedule.id.clone());
        write_json(&vault, INDEX, &index)?;
        Ok(true)
    }

    /// Stores a new hook, unless the store already holds [`MAX_HOOKS`].
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure; `Ok(false)` means full.
    pub fn insert_hook(&self, hook: &Hook) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, HOOK_INDEX)?.unwrap_or_default();
        if index.len() >= MAX_HOOKS {
            return Ok(false);
        }
        write_json(&vault, &hook_entry_name(&hook.id), hook)?;
        index.push(hook.id.clone());
        write_json(&vault, HOOK_INDEX, &index)?;
        Ok(true)
    }

    /// Removes the schedule `id`, if `by` reaches it (see
    /// [`Creator::reaches`]). Returns whether it did: `false` for one that
    /// doesn't exist and for one `by` can't touch alike, so a cancel
    /// learns nothing about schedules it can't reach.
    ///
    /// An answer its last fire left, still waiting to be delivered, is
    /// parked for the owner first. When it can't be, the schedule goes all
    /// the same, and the log says so: cancelling always works.
    ///
    /// The owner's also removes one whose record is missing or damaged: one
    /// such keeps every schedule from firing ([`missing`]), and nothing
    /// else but a backup would end that (#1293). One on hold only the owner
    /// removes.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn cancel(&self, id: &str, by: Creator) -> Result<bool, Error> {
        Ok(self.cancel_as(id, by)?.0 == Cancel::Done)
    }

    /// As [`Self::cancel`], and says when it's on hold, and which of its runs
    /// that ended (#1584). What those had asked to do later is held for the
    /// owner, as at their Stop.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn cancel_as(&self, id: &str, by: Creator) -> Result<(Cancel, Vec<String>), Error> {
        let (done, ended) = self.remove_as(id, by)?;
        // The store's lock is let go of: this takes it again.
        self.hold_asked_by_each(&ended);
        Ok((done, ended))
    }

    /// What [`Self::cancel_as`] does with the store's lock held.
    fn remove_as(&self, id: &str, by: Creator) -> Result<(Cancel, Vec<String>), Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let Some(position) = index.iter().position(|stored| stored == id) else {
            return Ok((Cancel::NotFound, Vec::new()));
        };
        let (parked, unread) = match record(&vault, id) {
            Ok(stored) if !by.reaches(stored.creator) => {
                return Ok((Cancel::NotFound, Vec::new()));
            }
            Ok(stored) if by != Creator::Owner && on_hold(&stored) => {
                return Ok((Cancel::OnHold, Vec::new()));
            }
            Ok(stored) => (undelivered_answer(stored), None),
            Err(error) if by == Creator::Owner && damaged(&error) => (None, Some(error)),
            Err(error) => return Err(error),
        };
        if let Some(parked) = parked {
            Self::keep_answer(&vault, &parked);
        }
        index.remove(position);
        write_json(&vault, INDEX, &index)?;
        if let Some(error) = unread {
            tracing::warn!(schedule = %id, %error, "the owner removed a schedule whose record can't be read");
        }
        let _ = vault.remove(&secret_name(&entry_name(id))?);
        Ok((Cancel::Done, self.drop_script(&vault, id)))
    }

    /// Marks `id`, a schedule the owner wrote, to keep running while
    /// Hatchling is paused for their being away, or not, as `on` says
    /// (WO-070). Returns whether there's such a schedule: one whose task
    /// they wrote, a proposal they approved included. One an agent
    /// created, a follow-up or a space's task included, never keeps
    /// running, nor does a feed, nor one stored before the broker recorded
    /// who wrote its task, which may be an agent's.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn keep_running(&self, id: &str, on: bool) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok(false);
        };
        if stored.creator != Creator::Owner || !stored.task_shown {
            return Ok(false);
        }
        if stored.keeps_running != on {
            stored.keeps_running = on;
            // A tick that read the schedule before the mark has its claim
            // refused, and reads it afresh.
            stored.ledger.revision = stored.ledger.revision.saturating_add(1);
            write_json(&vault, &entry_name(id), &stored)?;
        }
        Ok(true)
    }

    /// Marks the held fire on `id` resolved, as the owner says: one of
    /// unknown outcome (WO-025), or one held because a run was stopped for
    /// a secret. The schedule resumes its cadence, and a one-shot is done.
    /// A hook held for a stopped run fires on its events again. Returns
    /// whether `id` held such a fire, or was such a hook. Which of the two
    /// `id` is, its first letters say: hooks that can't be read keep no
    /// schedule on hold, nor the other way round (#1293).
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn mark_resolved(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        if id.starts_with(HOOK_ID_PREFIX) {
            return Self::release_hook(&vault, id);
        }
        let Some(due) = Self::held_fire(&vault, id)? else {
            return Ok(false);
        };
        let resolved =
            Self::change_fire(&vault, id, due, |stored| stored.ledger.occurrence = None)?;
        if resolved.is_some_and(|stored| stored.ledger.exhausted) {
            self.drop_schedule(&vault, id)?;
        }
        Ok(true)
    }

    /// Retries the held fire on `id` (of unknown outcome, or held for a
    /// stopped run) as a new attempt (WO-025): it is due `now`, and the
    /// dispatcher claims and runs it as any fire, under the grants the
    /// creator holds then. A schedule whose script failed so often that it
    /// was stopped is started again the same way (WO-079). Returns whether
    /// `id` held such a fire, or was stopped so.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn retry(&self, id: &str, now: Timestamp) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(due) = Self::held_fire(&vault, id)? else {
            return Self::start_again(&vault, id, now);
        };
        let retried = Self::change_fire(&vault, id, due, |stored| {
            if let Some(script) = stored.script.as_mut() {
                script.start();
            }
            stored.ledger.occurrence = None;
            stored.ledger.exhausted = false;
            stored.ledger.retried = true;
            stored.next_due = now.as_second();
        })?;
        Ok(retried.is_some())
    }

    /// Dismisses the parked result `id`. Returns whether it was kept.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn dismiss(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, PARKED_INDEX)?.unwrap_or_default();
        let Some(position) = index.iter().position(|kept| kept == id) else {
            return Ok(false);
        };
        index.remove(position);
        write_json(&vault, PARKED_INDEX, &index)?;
        let _ = vault.remove(&secret_name(id)?);
        Ok(true)
    }

    /// The parked results with their ids, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn parked_with_ids(&self) -> Result<Vec<(String, Parked)>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, PARKED_INDEX)?.unwrap_or_default();
        index
            .iter()
            .filter_map(|name| {
                read_json::<Parked>(&vault, name)
                    .transpose()
                    .map(|parked| parked.map(|parked| (name.clone(), parked)))
            })
            .collect()
    }

    /// What waits for the owner: the schedules and the hooks held, and which
    /// schedules' records can't be read. One damaged record stops every
    /// schedule, as the store doesn't load with it ([`missing`]), but not
    /// this. A hook's damaged record stops every hook the same way and no
    /// schedule, so it's said apart.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn waiting(&self) -> Result<Waiting, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut waiting = Waiting::default();
        for id in index {
            match record(&vault, &id) {
                Ok(stored) => {
                    let state = stored.ledger.occurrence.map(|fire| fire.state);
                    if let Some(state) = state.filter(OccurrenceState::is_held) {
                        let said = matches!(
                            state,
                            OccurrenceState::Stopped { started: true }
                                | OccurrenceState::Finished { .. }
                        );
                        waiting.held.push((id, said));
                    }
                }
                Err(error) if damaged(&error) => waiting.damaged.push(id),
                Err(error) => return Err(error),
            }
        }
        let (hooks, unread) = Self::hooks_held(&vault);
        waiting.hooks = hooks.len();
        waiting.hooks_unread = unread;
        // The owner was told as the run that held it was stopped.
        waiting
            .held
            .extend(hooks.into_iter().map(|hook| (hook.id, true)));
        Ok(waiting)
    }

    /// The hooks held for the owner, in id order: each starts nothing until
    /// they resolve it. And whether there are any that can't be read, a
    /// record of one or their list, whatever the reason: no hook starts until
    /// all can be ([`Store::hooks`]), and every schedule still fires.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn held_hooks(&self) -> Result<(Vec<Hook>, bool), Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self::hooks_held(&self.vault()?))
    }

    /// As [`Self::held_hooks`].
    fn hooks_held(vault: &SealedVault<'_>) -> (Vec<Hook>, bool) {
        let index: Vec<String> = match read_json(vault, HOOK_INDEX) {
            Ok(index) => index.unwrap_or_default(),
            Err(error) => {
                tracing::error!(%error, "the list of hooks can't be read, so none starts");
                return (Vec::new(), true);
            }
        };
        let mut held = Vec::new();
        let mut unread = false;
        for id in index {
            match read_json::<Hook>(vault, &hook_entry_name(&id)) {
                Ok(Some(hook)) if hook.held => held.push(hook),
                Ok(_) => {}
                Err(error) => {
                    tracing::error!(%error, hook = %id, "a hook's record can't be read, so none starts: `hatchling-broker schedule remove` with its id removes it");
                    unread = true;
                }
            }
        }
        held.sort_by(|a, b| a.id.cmp(&b.id));
        (held, unread)
    }

    /// The due time of the fire held for the owner on `id`, if it has one:
    /// of unknown outcome, or held for a stopped run.
    fn held_fire(vault: &SealedVault<'_>, id: &str) -> Result<Option<i64>, Error> {
        Ok(Self::latest(vault, id)?
            .and_then(|stored| stored.ledger.occurrence)
            .filter(|fire| fire.state.is_held())
            .map(|fire| fire.due))
    }

    /// Releases the hook `id` held for a stopped run. Returns whether it
    /// was a held hook.
    fn release_hook(vault: &SealedVault<'_>, id: &str) -> Result<bool, Error> {
        let index: Vec<String> = read_json(vault, HOOK_INDEX)?.unwrap_or_default();
        if !index.iter().any(|stored| stored == id) {
            return Ok(false);
        }
        let Some(mut hook) = read_json::<Hook>(vault, &hook_entry_name(id))? else {
            return Ok(false);
        };
        if !hook.held {
            return Ok(false);
        }
        hook.held = false;
        write_json(vault, &hook_entry_name(id), &hook)?;
        Ok(true)
    }

    /// Holds, for the owner, each follow-up the run `run` asked for (by its
    /// token) that hasn't fired yet: its one fire is recorded
    /// [`OccurrenceState::Stopped`], so it runs only when the owner retries
    /// it, and goes if they resolve it. One whose fire is out already is
    /// left to it, and so is one the owner has retried since it was held:
    /// it's theirs. Returns those held.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then not every one may be
    /// held yet.
    pub fn hold_asked_by(&self, run: &str) -> Result<Vec<String>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut held = Vec::new();
        for id in &index {
            let Some(mut stored) = whole(&vault, id)? else {
                continue;
            };
            if stored.asked_by.as_deref() != Some(run)
                || stored.ledger.occurrence.is_some()
                || stored.ledger.exhausted
                || stored.ledger.retried
            {
                continue;
            }
            // A follow-up is a one-shot: this is its one fire.
            stored.ledger.occurrence = Some(Occurrence {
                due: stored.next_due,
                missed: false,
                state: OccurrenceState::Stopped { started: false },
            });
            stored.ledger.exhausted = true;
            stored.ledger.revision = stored.ledger.revision.saturating_add(1);
            write_json(&vault, &entry_name(id), &stored)?;
            held.push(id.clone());
        }
        Ok(held)
    }

    /// [`Self::hold_asked_by`] for each of `runs`. One that can't be held now is
    /// tried again as its run ends.
    fn hold_asked_by_each(&self, runs: &[String]) {
        for run in runs {
            match self.hold_asked_by(run) {
                Ok(held) => {
                    for followup in held {
                        tracing::warn!(%run, %followup, "a stopped run's follow-up is held for the owner");
                    }
                }
                Err(error) => {
                    tracing::error!(%run, %error, "a stopped run's follow-ups not held yet: tried again as it ends");
                }
            }
        }
    }

    /// The side chat `chat`, for a schedule asked in it now (WO-078): when it
    /// was deleted, with how it comes back, which another schedule asked in it
    /// says, as the one whose run asks for a follow-up does.
    fn asked_in(&self, SideAsk { chat, apart, back }: SideAsk<'_>) -> AskedIn {
        let known = back.cloned().or_else(|| {
            self.asked_now(chat).unwrap_or_else(|error| {
                tracing::warn!(%error, "the schedules can't be read: one asked in a deleted chat won't say which");
                None
            })
        });
        let known = known.unwrap_or_else(|| AskedIn {
            chat_id: chat.to_owned(),
            deleted: None,
            apart: None,
            back: None,
        });
        AskedIn {
            apart: Some(apart),
            ..known
        }
    }

    /// What the schedules asked in the side chat `chat` say of it now, by the
    /// id it has or the one it had before it was deleted: none when there's no
    /// such schedule. One that was told of the delete says it, before any that
    /// wasn't, as one that was cancelled with it and couldn't be removed.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn asked_now(&self, chat: &str) -> Result<Option<AskedIn>, Error> {
        let asked = self.asked_in_chats()?.into_iter().map(|(asked, _)| asked);
        let its = asked.filter(|asked| asked.is_of(chat));
        Ok(its.min_by_key(|asked| asked.chat_id == chat))
    }

    /// Whether every schedule there is can be read: then one that isn't found
    /// isn't there.
    pub(crate) fn is_all_read(&self) -> bool {
        self.change_each(|_| false).is_ok_and(|unread| unread == 0)
    }

    /// Each schedule asked in a side chat, and what that says of the chat, in
    /// the order they were made. One whose record can't be read isn't there.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub(crate) fn asked_in_chats(&self) -> Result<Vec<(AskedIn, Schedule)>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut found = Vec::new();
        for id in &index {
            if let Some(stored) = whole(&vault, id)? {
                if let Some(asked) = stored.asked_in.clone() {
                    found.push((asked, stored));
                }
            }
        }
        Ok(found)
    }

    /// Keeps that the schedule `id` was asked in the side chat `chat`
    /// (WO-078). The broker writes that as it creates it.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    #[cfg(test)]
    pub(crate) fn keep_asked_in(&self, id: &str, chat: &str) -> Result<(), Error> {
        let asked = self.asked_in(SideAsk {
            chat,
            apart: false,
            back: None,
        });
        self.change_each(|stored| {
            let it = stored.id == id;
            if it {
                stored.asked_in = Some(asked.clone());
            }
            it
        })?;
        Ok(())
    }

    /// The side chat `chat`, which the owner called `title`, which shared
    /// `memory` and ever read others if `used_others`, was deleted (WO-078): what
    /// was asked in it goes on, but for `cancelled`, and it comes back as each
    /// says now, under the id `anew` (#1494). Told again, after a stop part way,
    /// the rest have the id that the first ones have. What they say, also when
    /// there are none.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure, or when a record can't be read:
    /// then not every one may.
    pub(crate) fn chat_deleted(
        &self,
        (chat, anew): (&str, String),
        title: &str,
        (memory, used_others): (ChatMemory, bool),
        cancelled: &[String],
    ) -> Result<AskedIn, Error> {
        let told = self.asked_now(chat)?;
        let told = told.filter(|asked| asked.chat_id != chat);
        let now = told.unwrap_or_else(|| AskedIn {
            chat_id: anew,
            deleted: Some(title.to_owned()),
            apart: None,
            back: Some(ComesBack {
                was: chat.to_owned(),
                memory,
                used_others,
            }),
        });
        let unread = self.change_each(|stored| {
            let asked = stored.asked_in.as_mut();
            asked
                .filter(|asked| asked.chat_id == chat && !cancelled.contains(&stored.id))
                .map(|asked| {
                    *asked = AskedIn {
                        apart: asked.apart,
                        ..now.clone()
                    };
                })
                .is_some()
        })?;
        // It may be of this chat, and say what was so before.
        if unread > 0 {
            let reason = format!("{unread} of the schedules can't be read");
            return Err(Error::ScheduleStore { reason });
        }
        Ok(now)
    }

    /// The side chat `chat` came back, and its owner was told why there: it's
    /// a chat as any other from now on, for what was asked in it.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then the next answer says it
    /// once more.
    pub(crate) fn chat_is_back(&self, chat: &str) -> Result<(), Error> {
        self.change_each(|stored| {
            let asked = stored.asked_in.as_mut();
            asked
                .filter(|asked| asked.chat_id == chat && asked.deleted.is_some())
                .map(|asked| asked.deleted = None)
                .is_some()
        })?;
        Ok(())
    }

    /// Writes each schedule that `change` says it changed. Its next fire and
    /// the one that's out are left as they are, so its revision is too. How
    /// many couldn't be looked at, as their records can't be read.
    fn change_each(&self, mut change: impl FnMut(&mut Schedule) -> bool) -> Result<usize, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut unread = 0;
        for id in &index {
            let Some(mut stored) = whole(&vault, id)? else {
                unread += 1;
                continue;
            };
            if change(&mut stored) {
                write_json(&vault, &entry_name(id), &stored)?;
            }
        }
        Ok(unread)
    }

    /// Removes a hook. Returns whether it existed.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn remove_hook(&self, id: &str) -> Result<bool, Error> {
        Ok(self.remove_hook_as(id, Creator::Owner)? == Cancel::Done)
    }

    /// As [`Self::remove_hook`], for `by`: one on hold only the owner
    /// removes, nor does anyone else remove one that can't be read, as it
    /// may be on hold.
    fn remove_hook_as(&self, id: &str, by: Creator) -> Result<Cancel, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut index: Vec<String> = read_json(&vault, HOOK_INDEX)?.unwrap_or_default();
        let Some(position) = index.iter().position(|stored| stored == id) else {
            return Ok(Cancel::NotFound);
        };
        if by != Creator::Owner {
            let hook: Option<Hook> = read_json(&vault, &hook_entry_name(id))?;
            if hook.is_none_or(|hook| hook.held) {
                return Ok(Cancel::OnHold);
            }
        }
        index.remove(position);
        write_json(&vault, HOOK_INDEX, &index)?;
        let _ = vault.remove(&secret_name(&hook_entry_name(id))?);
        Ok(Cancel::Done)
    }

    /// The parked results, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure.
    pub fn parked(&self) -> Result<Vec<Parked>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, PARKED_INDEX)?.unwrap_or_default();
        index
            .iter()
            .filter_map(|name| read_json(&vault, name).transpose())
            .collect()
    }
}

/// The answer `schedule`'s last fire left, still waiting to be delivered,
/// as it's parked when its schedule is cancelled (#1267).
fn undelivered_answer(schedule: Schedule) -> Option<Parked> {
    let fire = schedule.ledger.occurrence?;
    let OccurrenceState::Finished {
        outcome: hatchling_scheduler::Outcome::Output { text, .. },
    } = fire.state
    else {
        return None;
    };
    Some(Parked {
        schedule_id: schedule.id,
        channel: schedule.channel,
        text,
        due: fire.due,
        reason: String::from(CANCELLED_WAITING),
    })
}

/// Why a cancelled schedule's answer was parked. It may have been on its way
/// out just then: it doesn't say it never arrived.
const CANCELLED_WAITING: &str = "its schedule was cancelled as its answer waited to be delivered";

/// Since when a pause has held schedules back, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFrom {
    /// Since when it has held back most: with an away pause before the
    /// owner's, since that one.
    pub all: i64,
    /// Since when it has held back those the owner marked to keep running
    /// while they're away.
    pub kept_running: i64,
}

impl SealedScheduleStore<'_> {
    /// As the owner's pause is lifted at `now` (WO-070): each schedule due
    /// by then is moved on to its first fire after `now`, and one that
    /// fires once is removed, its one fire missed. What each missed is
    /// answered; none of it runs. A fire claimed before the pause keeps its
    /// own record: only the schedule's next fire moves. A fire the owner
    /// retried while paused stays due, and runs once the pause is lifted:
    /// it's theirs, not missed. With `spared`, as a pause for the owner's
    /// being away is lifted, a schedule they marked to keep running isn't
    /// moved: it kept running, and one due now runs at the next tick. Nor is
    /// one that fires once and was due before the pause held it back,
    /// `began` then, when that's known: it waited for something else, a
    /// refused key say (#1444), and the pause isn't what it missed.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure: then not every one may be
    /// moved on yet.
    pub fn move_on_from(
        &self,
        now: Timestamp,
        began: Option<HeldFrom>,
        spared: bool,
    ) -> Result<Vec<MissedFire>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut missed = Vec::new();
        for id in &index {
            let Some(mut stored) = whole(&vault, id)? else {
                continue;
            };
            let Some(due) = stored.due().filter(|due| *due <= now) else {
                continue;
            };
            if stored.ledger.retried || (spared && stored.keeps_running) {
                continue;
            }
            let Ok(timing) = Timing::parse(&stored.when) else {
                tracing::warn!(schedule = %id, "a schedule's timing can't be read: left as it is");
                continue;
            };
            let (count, next) = missed_from(&timing, due, now);
            let since = began.map(|began| {
                if stored.keeps_running {
                    began.kept_running
                } else {
                    began.all
                }
            });
            if next.is_none() && since.is_some_and(|since| due.as_second() < since) {
                tracing::info!(schedule = %id, "a schedule that fires once was due before the pause: it still runs");
                continue;
            }
            // Said in the log too: a resume that fails after this still
            // moved it on.
            tracing::info!(schedule = %id, count, "a schedule missed its fires while paused");
            missed.push(MissedFire {
                schedule_id: id.clone(),
                first: u64::try_from(due.as_second()).unwrap_or(0),
                count,
                once: next.is_none(),
            });
            if let Some(next) = next {
                stored.next_due = next.as_second();
                stored.ledger.revision = stored.ledger.revision.saturating_add(1);
                write_json(&vault, &entry_name(id), &stored)?;
            } else {
                self.drop_schedule(&vault, id)?;
            }
        }
        Ok(missed)
    }

    /// The latest record of `id`, when the index still names it.
    fn latest(vault: &SealedVault<'_>, id: &str) -> Result<Option<Schedule>, Error> {
        let index: Vec<String> = read_json(vault, INDEX)?.unwrap_or_default();
        if !index.iter().any(|stored| stored == id) {
            return Ok(None);
        }
        record(vault, id).map(Some)
    }

    /// Applies `change` to the latest record of `id` when it still holds
    /// the fire due at `due`, and keeps it with its revision moved on.
    /// Returns the record as kept, or `None` when that fire isn't the
    /// schedule's any more.
    fn change_fire(
        vault: &SealedVault<'_>,
        id: &str,
        due: i64,
        change: impl FnOnce(&mut Schedule),
    ) -> Result<Option<Schedule>, Error> {
        let Some(mut stored) = Self::latest(vault, id)? else {
            return Ok(None);
        };
        if stored.ledger.occurrence.as_ref().map(|fire| fire.due) != Some(due) {
            return Ok(None);
        }
        change(&mut stored);
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(vault, &entry_name(id), &stored)?;
        Ok(Some(stored))
    }

    /// Keeps `answer`, which a schedule that's going left, if it can be.
    fn keep_answer(vault: &SealedVault<'_>, answer: &Parked) {
        if let Err(error) = Self::keep_parked(vault, answer) {
            tracing::error!(schedule = %answer.schedule_id, %error, "the answer a cancelled schedule left couldn't be kept");
        }
    }

    /// Keeps `parked` for the user, unless the store is full: nothing
    /// kept is dropped to make room. One that's kept already isn't kept
    /// again: the write after it failed, and it's being tried again (#1350).
    /// What it takes the place of goes in the write that keeps it
    /// ([`Parked::replaces`]).
    fn keep_parked(vault: &SealedVault<'_>, parked: &Parked) -> Result<(), Error> {
        let mut index: Vec<String> = read_json(vault, PARKED_INDEX)?.unwrap_or_default();
        let mut kept = parked.clone();
        kept.text = bounded(&parked.text);
        // Whatever it's kept for: why it couldn't be delivered may be said
        // another way now. One that can't be read isn't known to be it.
        let same = |name: &String| {
            read_json::<Parked>(vault, name).is_ok_and(|old| {
                old.is_some_and(|old| {
                    (old.schedule_id, old.due, old.text)
                        == (kept.schedule_id.clone(), kept.due, kept.text.clone())
                })
            })
        };
        if index.iter().any(same) {
            // The try before may have failed as this was synced: written
            // again, so it's on the disk before its sender lets it go.
            return write_json(vault, PARKED_INDEX, &index);
        }
        let gone: Vec<String> = index
            .iter()
            .filter(|name| {
                let earlier = read_json::<Parked>(vault, name);
                earlier.is_ok_and(|old| old.is_some_and(|old| kept.replaces(&old)))
            })
            .cloned()
            .collect();
        if index.len().saturating_sub(gone.len()) >= MAX_PARKED {
            return Err(Error::ScheduleStore {
                reason: format!("{MAX_PARKED} parked results are kept already: none is dropped"),
            });
        }
        // Past those that go, too: the new one's name is none of theirs.
        let next = index
            .iter()
            .filter_map(|name| name.strip_prefix("parked-")?.parse::<u64>().ok())
            .max()
            .map_or(0, |last| last.saturating_add(1));
        let name = format!("parked-{next}");
        write_json(vault, &name, &kept)?;
        index.retain(|name| !gone.contains(name));
        index.push(name);
        write_json(vault, PARKED_INDEX, &index)?;
        for name in gone {
            let _ = vault.remove(&secret_name(&name)?);
        }
        Ok(())
    }

    /// Removes `id` from the index, then its record.
    fn drop_schedule(&self, vault: &SealedVault<'_>, id: &str) -> Result<bool, Error> {
        let mut index: Vec<String> = read_json(vault, INDEX)?.unwrap_or_default();
        let Some(position) = index.iter().position(|stored| stored == id) else {
            return Ok(false);
        };
        index.remove(position);
        write_json(vault, INDEX, &index)?;
        let _ = vault.remove(&secret_name(&entry_name(id))?);
        self.drop_script(vault, id);
        Ok(true)
    }
}

/// How many fires `timing` missed from `due` to `now`, counted to
/// [`MAX_MISSED_COUNTED`], and its first fire after `now`: none for one
/// that fires once.
pub(crate) fn missed_from(
    timing: &Timing,
    due: Timestamp,
    now: Timestamp,
) -> (u32, Option<Timestamp>) {
    let mut count = 1_u32;
    let mut at = due;
    while count < MAX_MISSED_COUNTED {
        match timing.next_after(at) {
            Some(next) if next <= now => {
                count = count.saturating_add(1);
                at = next;
            }
            _ => break,
        }
    }
    (count, timing.next_after(now))
}

/// A schedule the index names whose record is missing: an error, never a
/// schedule that silently stopped existing (WO-025).
fn missing(id: &str) -> Error {
    Error::ScheduleStore {
        reason: format!(
            "schedule {id} is in the index but its record is missing: `hatchling-broker schedule remove {id}` removes it"
        ),
    }
}

/// The record of `id`, which the index names. The error for one that's
/// missing or [`damaged`] names the schedule and the command that removes
/// it alone: the vault's own names its file, or nothing (#1293).
fn record(vault: &SealedVault<'_>, id: &str) -> Result<Schedule, Error> {
    match read_json(vault, &entry_name(id)) {
        Ok(stored) => stored.ok_or_else(|| missing(id)),
        Err(error) if damaged(&error) => Err(Error::ScheduleStore {
            reason: format!(
                "the record of schedule {id} can't be read, and `hatchling-broker schedule remove {id}` removes it: {error}"
            ),
        }),
        Err(error) => Err(error),
    }
}

/// What waits for the owner in the schedule store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    /// Each schedule and each hook held, by its id, and whether the owner
    /// was told as it happened: its own run stopped for a secret is.
    pub(crate) held: Vec<(String, bool)>,
    /// How many of those are hooks.
    pub(crate) hooks: usize,
    /// Whether some hooks can't be read: then none starts.
    pub(crate) hooks_unread: bool,
    /// The schedules whose records can't be read, by id, in the index's order.
    pub(crate) damaged: Vec<String>,
}

/// The record of `id`, which the index names, for a hold or a resume. None,
/// said in the log, when it's missing or damaged: the rest are held, or
/// moved on, all the same. It can't fire, as a store with one in it doesn't
/// load ([`missing`]).
fn whole(vault: &SealedVault<'_>, id: &str) -> Result<Option<Schedule>, Error> {
    match record(vault, id) {
        Ok(stored) => Ok(Some(stored)),
        Err(error) if damaged(&error) => {
            tracing::error!(schedule = %id, %error, "a schedule's record can't be read: the others are held or moved on without it");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Whether `error`, reading one record, is that record's own: missing, or
/// not as it was written. Any other may be every record's.
pub(crate) const fn damaged(error: &Error) -> bool {
    if let Error::Vault { source } = error {
        return damaged_entry(source);
    }
    matches!(error, Error::ScheduleStore { .. })
}

/// Whether `error`, reading one entry of a vault, is that entry's own: it's
/// there, and not as it was written.
pub(crate) const fn damaged_entry(error: &hatchling_vault::Error) -> bool {
    matches!(
        error,
        hatchling_vault::Error::NotSealed { .. }
            | hatchling_vault::Error::Malformed { .. }
            | hatchling_vault::Error::DecryptFailed { .. }
            | hatchling_vault::Error::TooLarge { .. }
    )
}

/// Holds, for the owner, what each of `runs`, just stopped, had asked to do
/// later ([`SealedScheduleStore::hold_asked_by`]): now, not once its run is
/// next looked at, as a restart between would let it go. One that can't be
/// held now is tried again as its run ends.
pub(crate) fn hold_asked_by_each(
    scheduler: &crate::SchedulerConfig,
    key: &dyn OpensStores,
    runs: &[String],
) {
    if !scheduler.enabled() {
        return;
    }
    SealedScheduleStore::new(&scheduler.root, key).hold_asked_by_each(runs);
}

impl Store for SealedScheduleStore<'_> {
    type Error = Error;

    fn load(&self) -> Result<Vec<Schedule>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        index.iter().map(|id| record(&vault, id)).collect()
    }

    fn claim_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
        missed: bool,
    ) -> Result<Claim, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok(Claim::NotDue);
        };
        if stored.ledger.revision != revision || stored.next_due != due || stored.ledger.exhausted {
            return Ok(Claim::NotDue);
        }
        if stored.ledger.occurrence.is_some() {
            return Ok(Claim::Full);
        }
        stored.ledger.occurrence = Some(Occurrence {
            due,
            missed,
            state: OccurrenceState::Claimed,
        });
        stored.ledger.retried = false;
        stored.ledger.stopped = None;
        match next_due {
            Some(next) => stored.next_due = next,
            None => stored.ledger.exhausted = true,
        }
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(&vault, &entry_name(id), &stored)?;
        Ok(Claim::Claimed)
    }

    fn skip_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
    ) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(mut stored) = Self::latest(&vault, id)? else {
            return Ok(false);
        };
        if stored.ledger.revision != revision || stored.next_due != due {
            return Ok(false);
        }
        stored.ledger.retried = false;
        match next_due {
            Some(next) => stored.next_due = next,
            None => stored.ledger.exhausted = true,
        }
        stored.ledger.revision = stored.ledger.revision.saturating_add(1);
        write_json(&vault, &entry_name(id), &stored)?;
        Ok(true)
    }

    fn record(&self, id: &str, due: i64, state: OccurrenceState) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        // A held fire stays held: only the owner's resolve or retry frees it.
        // A claim settled late, say, would otherwise run what a hit held.
        // The same end told again isn't another: its write may have failed.
        let held = Self::latest(&vault, id)?
            .and_then(|stored| stored.ledger.occurrence)
            .is_some_and(|fire| fire.due == due && fire.state.is_held() && fire.state != state);
        if held && !matches!(state, OccurrenceState::Stopped { .. }) {
            return Ok(false);
        }
        let changed = Self::change_fire(&vault, id, due, |stored| {
            if let Some(fire) = stored.ledger.occurrence.as_mut() {
                fire.state = state;
            }
        })?;
        Ok(changed.is_some())
    }

    fn resolve(&self, id: &str, due: i64, parked: Option<&Parked>) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let holds = Self::latest(&vault, id)?
            .and_then(|stored| stored.ledger.occurrence)
            .is_some_and(|fire| fire.due == due);
        if !holds {
            return Ok(false);
        }
        // Kept for the user first: a stop after it never loses the result,
        // and the next try doesn't keep it again.
        if let Some(parked) = parked {
            Self::keep_parked(&vault, parked)?;
        }
        let resolved = Self::change_fire(&vault, id, due, |stored| stored.ledger.resolve())?;
        if resolved.is_some_and(|stored| stored.ledger.exhausted) {
            self.drop_schedule(&vault, id)?;
        }
        Ok(true)
    }

    fn put_back(&self, id: &str, due: i64, retried: bool) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        // One held is the owner's: only they free it.
        let claimed = Self::latest(&vault, id)?
            .and_then(|stored| stored.ledger.occurrence)
            .is_some_and(|fire| {
                matches!(
                    fire.state,
                    OccurrenceState::Claimed | OccurrenceState::Running
                )
            });
        if !claimed {
            return Ok(false);
        }
        let changed = Self::change_fire(&vault, id, due, |stored| {
            stored.ledger.occurrence = None;
            stored.ledger.exhausted = false;
            stored.ledger.retried = retried;
            stored.next_due = due;
        })?;
        Ok(changed.is_some())
    }

    fn hold_in_flight(&self, of: Option<&[String]>) -> Result<InFlight, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
        let mut done = InFlight::default();
        let mut unsaved = false;
        for id in &index {
            if of.is_some_and(|of| !of.contains(id)) {
                continue;
            }
            let Some(mut stored) = whole(&vault, id)? else {
                // It may be put right while this broker runs.
                done.left.push(id.clone());
                continue;
            };
            let Some(fire) = stored.ledger.occurrence.as_mut() else {
                continue;
            };
            let started = match fire.state {
                OccurrenceState::Claimed => false,
                OccurrenceState::Running => true,
                OccurrenceState::Finished { .. }
                | OccurrenceState::Unknown { .. }
                | OccurrenceState::Stopped { .. } => continue,
            };
            fire.state = OccurrenceState::Unknown { started };
            stored.ledger.revision = stored.ledger.revision.saturating_add(1);
            // One that can't be saved keeps only its own schedule from
            // firing (#1293).
            match write_json(&vault, &entry_name(id), &stored) {
                Ok(()) => done.held.push(id.clone()),
                Err(error) => {
                    tracing::error!(schedule = %id, %error, "a fire left in flight couldn't be held: its schedule waits, and it's tried again");
                    done.left.push(id.clone());
                    unsaved = true;
                }
            }
        }
        // Whether nothing can be saved, as on a full disk, or only those.
        if unsaved {
            write_json(&vault, INDEX, &index)?;
        }
        Ok(done)
    }

    fn hold_hook(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, HOOK_INDEX)?.unwrap_or_default();
        if !index.iter().any(|stored| stored == id) {
            return Ok(false);
        }
        let Some(mut hook) = read_json::<Hook>(&vault, &hook_entry_name(id))? else {
            return Ok(false);
        };
        hook.held = true;
        write_json(&vault, &hook_entry_name(id), &hook)?;
        Ok(true)
    }

    fn remove(&self, id: &str) -> Result<bool, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        self.drop_schedule(&vault, id)
    }

    fn hooks(&self) -> Result<Vec<Hook>, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index: Vec<String> = read_json(&vault, HOOK_INDEX)?.unwrap_or_default();
        index
            .iter()
            .filter_map(|id| read_json(&vault, &hook_entry_name(id)).transpose())
            .collect()
    }

    fn park(&self, parked: &Parked) -> Result<(), Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        Self::keep_parked(&vault, parked)
    }
}

/// `text`, cut to [`MAX_PARKED_TEXT_BYTES`] at a char boundary and
/// marked when it was longer.
fn bounded(text: &str) -> String {
    if text.len() <= MAX_PARKED_TEXT_BYTES {
        return text.to_owned();
    }
    let mut kept = String::with_capacity(MAX_PARKED_TEXT_BYTES);
    for c in text.chars() {
        if kept.len() + c.len_utf8() > MAX_PARKED_TEXT_BYTES {
            break;
        }
        kept.push(c);
    }
    format!("{kept}… [cut at {MAX_PARKED_TEXT_BYTES} bytes]")
}

fn entry_name(id: &str) -> String {
    format!("schedule-{id}")
}

fn hook_entry_name(id: &str) -> String {
    format!("hook-{id}")
}

fn secret_name(name: &str) -> Result<SecretName, Error> {
    name.parse().map_err(|_| Error::ScheduleStore {
        reason: format!("not a store entry name: {name:?}"),
    })
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(
    vault: &SealedVault<'_>,
    name: &str,
) -> Result<Option<T>, Error> {
    match vault.fetch(&secret_name(name)?) {
        Ok(secret) => serde_json::from_slice(secret.as_bytes())
            .map(Some)
            .map_err(|e| Error::ScheduleStore {
                reason: format!("entry {name} is corrupt: {}", damaged_at(&e)),
            }),
        Err(hatchling_vault::Error::NotFound { .. }) => Ok(None),
        Err(source) => Err(Error::Vault { source }),
    }
}

pub(crate) fn write_json<T: serde::Serialize>(
    vault: &SealedVault<'_>,
    name: &str,
    value: &T,
) -> Result<(), Error> {
    vault
        .store(&secret_name(name)?, &encoded(name, value)?)
        .map_err(|source| Error::Vault { source })
}

/// [`write_json`], logged at debug: for an entry written as routine, whose
/// lines would bury the ones that say something happened (#832).
pub(crate) fn write_json_quietly<T: serde::Serialize>(
    vault: &SealedVault<'_>,
    name: &str,
    value: &T,
) -> Result<(), Error> {
    vault
        .store_quietly(&secret_name(name)?, &encoded(name, value)?)
        .map_err(|source| Error::Vault { source })
}

/// `value` as entry `name` keeps it.
fn encoded<T: serde::Serialize>(name: &str, value: &T) -> Result<Secret, Error> {
    let bytes = serde_json::to_vec(value).map_err(|e| Error::ScheduleStore {
        reason: format!("entry {name} does not encode: {e}"),
    })?;
    if bytes.len() > MAX_SECRET_BYTES {
        return Err(Error::ScheduleStore {
            reason: format!("entry {name} is {} bytes, over the bound", bytes.len()),
        });
    }
    Secret::new(bytes).map_err(|source| Error::Vault { source })
}

/// Handles one [`ScheduleOp`] from `caller`, at `now`.
///
/// A create records `caller` as the creator; a list shows, and a cancel
/// reaches, only what `caller` reaches ([`Creator::reaches`]).
/// `Create` and `Cancel` are the authorized peer's: `Denied` when
/// scheduling is off, which it always is in a run's own session, and to an
/// agent for what's on hold, which is the owner's to let go.
/// `Followup` is a run's own session's, and `Denied` in any other. A
/// typed `Refused` names a fault in the request; `ScheduleError`,
/// opaquely, a backend failure. The session survives all of them.
pub fn handle_schedule_op(
    config: &Config,
    key: &dyn OpensStores,
    op: &ScheduleOp,
    now: Timestamp,
    caller: Creator,
) -> ScheduleResult {
    match op {
        ScheduleOp::Followup {
            task,
            delay_secs,
            grants,
        } => config
            .scheduler
            .followup
            .as_ref()
            .map_or(ScheduleResult::Denied, |scope| {
                let asked_in = config.scheduler.side_ask();
                request_followup((scope, asked_in), key, task, *delay_secs, grants, now)
            }),
        ScheduleOp::List { after } => list_schedules(
            config,
            key,
            &creatable(config, caller),
            after.as_deref(),
            caller,
        ),
        ScheduleOp::Resolve { .. }
        | ScheduleOp::Retry { .. }
        | ScheduleOp::ListParked { .. }
        | ScheduleOp::ListHeldHooks { .. }
        | ScheduleOp::Dismiss { .. }
        | ScheduleOp::KeepRunning { .. }
            if caller != Creator::Owner || !config.scheduler.enabled() =>
        {
            ScheduleResult::Denied
        }
        ScheduleOp::KeepRunning { id, on } => owned(
            SealedScheduleStore::new(&config.scheduler.root, key).keep_running(id, *on),
            ScheduleResult::KeepsRunning { on: *on },
            "keep running",
        ),
        ScheduleOp::Resolve { id } => owned(
            SealedScheduleStore::new(&config.scheduler.root, key).mark_resolved(id),
            ScheduleResult::Resolved,
            "resolve",
        ),
        ScheduleOp::Retry { id } => owned(
            SealedScheduleStore::new(&config.scheduler.root, key).retry(id, now),
            ScheduleResult::Retried,
            "retry",
        ),
        ScheduleOp::Dismiss { id } => owned(
            SealedScheduleStore::new(&config.scheduler.root, key).dismiss(id),
            ScheduleResult::Dismissed,
            "dismiss",
        ),
        ScheduleOp::ListParked { after } => list_parked(config, key, after.as_deref()),
        ScheduleOp::ListHeldHooks { after } => list_held_hooks(config, key, after.as_deref()),
        // A proposal is put to the owner, which takes the session's task:
        // the session itself does that ([`crate::schedule_proposals`]).
        ScheduleOp::Propose { .. } => ScheduleResult::Denied,
        ScheduleOp::Create { .. } | ScheduleOp::CreateFeed { .. } | ScheduleOp::Cancel { .. }
            if !config.scheduler.enabled() =>
        {
            ScheduleResult::Denied
        }
        ScheduleOp::CreateFeed {
            when,
            channel,
            feed,
        } => create_feed(config, key, when, channel, feed, now, caller),
        ScheduleOp::Create {
            when,
            task,
            grants,
            channel,
        } => create_schedule(config, key, when, task, grants, channel, now, caller),
        // What starts on an event is the owner's to remove as a schedule is,
        // also one whose record can't be read.
        ScheduleOp::Cancel { id } if caller == Creator::Owner && id.starts_with(HOOK_ID_PREFIX) => {
            owned(
                SealedScheduleStore::new(&config.scheduler.root, key).remove_hook(id),
                ScheduleResult::Cancelled,
                "cancel",
            )
        }
        ScheduleOp::Cancel { id } => {
            match SealedScheduleStore::new(&config.scheduler.root, key).cancel_as(id, caller) {
                Ok((Cancel::Done, ended)) => {
                    crate::run_note::schedule_changed(config, key, id);
                    crate::schedule_runs::note_removed(config, id, &ended);
                    ScheduleResult::Cancelled
                }
                Ok((Cancel::NotFound, _)) => ScheduleResult::NotFound,
                Ok((Cancel::OnHold, _)) => ScheduleResult::Denied,
                Err(error) => {
                    tracing::error!(%error, "schedule store failed on cancel");
                    ScheduleResult::ScheduleError
                }
            }
        }
    }
}

/// `done` when the owner's operation found its target, `NotFound` when it
/// didn't, and an opaque error when the store failed.
fn owned(outcome: Result<bool, Error>, done: ScheduleResult, what: &str) -> ScheduleResult {
    match outcome {
        Ok(true) => done,
        Ok(false) => ScheduleResult::NotFound,
        Err(error) => {
            tracing::error!(%error, operation = what, "schedule store failed");
            ScheduleResult::ScheduleError
        }
    }
}

/// One page of the parked results, oldest first, after `after`, bounded
/// as every multi-item reply is ([`hatchling_memory::paging`]).
fn list_parked(config: &Config, key: &dyn OpensStores, after: Option<&str>) -> ScheduleResult {
    let parked = match SealedScheduleStore::new(&config.scheduler.root, key).parked_with_ids() {
        Ok(parked) => parked,
        Err(error) => {
            tracing::error!(%error, "schedule store failed on the parked list");
            return ScheduleResult::ScheduleError;
        }
    };
    let mut shown: Vec<ParkedSummary> = parked
        .into_iter()
        .skip_while(|(id, _)| after.is_some_and(|after| id.as_str() != after))
        .skip(usize::from(after.is_some()))
        .map(|(id, parked)| ParkedSummary {
            id,
            schedule_id: parked.schedule_id,
            channel: parked.channel,
            due: parked.due,
            reason: parked.reason,
            text: parked.text,
        })
        .collect();
    let records = shown.iter().map(|one| {
        serde_json::to_string(one)
            .map(|json| (json, one.id.clone()))
            .map_err(|_| hatchling_memory::Error::Corrupt)
    });
    match hatchling_memory::paging::page(records, hatchling_memory::paging::PAGE_BUDGET_BYTES) {
        Ok(page) => {
            shown.truncate(page.items_json.len());
            ScheduleResult::Parked {
                parked: shown,
                next: page.next,
            }
        }
        Err(error) => {
            tracing::error!(%error, "the parked list could not be paged");
            ScheduleResult::ScheduleError
        }
    }
}

/// One page of the hooks held for the owner, in id order, after `after`,
/// bounded as every multi-item reply is ([`hatchling_memory::paging`]).
///
/// When there are some it can't read, those it can are listed, their last
/// page says there's more, and asking for that is a [`ScheduleError`]: so
/// what's listed is never taken for all.
///
/// [`ScheduleError`]: ScheduleResult::ScheduleError
fn list_held_hooks(config: &Config, key: &dyn OpensStores, after: Option<&str>) -> ScheduleResult {
    let (held, unread) = match SealedScheduleStore::new(&config.scheduler.root, key).held_hooks() {
        Ok(held) => held,
        Err(error) => {
            tracing::error!(%error, "schedule store failed on the held hooks");
            return ScheduleResult::ScheduleError;
        }
    };
    let shown: Vec<HeldHook> = held
        .into_iter()
        .filter(|hook| after.is_none_or(|after| hook.id.as_str() > after))
        .map(|hook| HeldHook {
            id: hook.id,
            source: hook.source,
        })
        .collect();
    let mut page = hooks_page_of(shown, hatchling_memory::paging::PAGE_BUDGET_BYTES);
    if let ScheduleResult::HeldHooks { hooks, next } = &mut page {
        if unread && next.is_none() {
            *next = hooks.last().map(|last| last.id.clone());
            if next.is_none() {
                return ScheduleResult::ScheduleError;
            }
        }
    }
    page
}

/// The first page of `hooks` within `budget_bytes`, as [`page_of`].
fn hooks_page_of(mut hooks: Vec<HeldHook>, budget_bytes: usize) -> ScheduleResult {
    let records = hooks.iter().map(|shown| {
        serde_json::to_string(shown)
            .map(|json| (json, shown.id.clone()))
            .map_err(|_| hatchling_memory::Error::Corrupt)
    });
    match hatchling_memory::paging::page(records, budget_bytes) {
        Ok(page) => {
            hooks.truncate(page.items_json.len());
            ScheduleResult::HeldHooks {
                hooks,
                next: page.next,
            }
        }
        Err(error) => {
            tracing::error!(%error, "the held hooks could not be paged");
            ScheduleResult::ScheduleError
        }
    }
}

/// One page of the schedules `caller`, holding `grants`, may see.
///
/// Those are the ones it reaches ([`Creator::reaches`]) whose every
/// grant it holds, in id order, after `after`. Nothing says how many others
/// exist. A vault grant is one nobody holds ([`retired`]), so it neither
/// hides a schedule that has one nor is shown. A page is bounded as every
/// multi-item reply is ([`hatchling_memory::paging`]), so it always fits a
/// frame.
#[must_use]
pub fn list_schedules(
    config: &Config,
    key: &dyn OpensStores,
    grants: &BTreeSet<ScheduleGrant>,
    after: Option<&str>,
    caller: Creator,
) -> ScheduleResult {
    schedules_page(config, key, grants, after, caller, |shown| {
        shown.grants_not_shown == 0
    })
}

/// As [`list_schedules`] for the owner's own app, holding `grants`: one on
/// hold is listed too when it has a grant the app lacks, without that grant
/// and saying how many aren't shown (#1293). The owner is told in their chat
/// how many are on hold, so each has to be found. No other caller is told
/// of one it couldn't see.
pub(crate) fn list_for_the_owner(
    config: &Config,
    key: &dyn OpensStores,
    grants: &BTreeSet<ScheduleGrant>,
    after: Option<&str>,
) -> ScheduleResult {
    schedules_page(config, key, grants, after, Creator::Owner, |shown| {
        shown.grants_not_shown == 0 || shown.held.is_some()
    })
}

/// One page, after `after`, of the schedules `caller` reaches that `lists`
/// wants, each with those of its grants that are in `grants`.
fn schedules_page(
    config: &Config,
    key: &dyn OpensStores,
    grants: &BTreeSet<ScheduleGrant>,
    after: Option<&str>,
    caller: Creator,
    lists: impl Fn(&ScheduleSummary) -> bool,
) -> ScheduleResult {
    if !config.scheduler.enabled() {
        return ScheduleResult::Denied;
    }
    let schedules = match SealedScheduleStore::new(&config.scheduler.root, key).load() {
        Ok(schedules) => schedules,
        Err(error) => {
            tracing::error!(%error, "schedule store failed on list");
            return ScheduleResult::ScheduleError;
        }
    };
    let mut visible: Vec<ScheduleSummary> = schedules
        .iter()
        .filter(|schedule| caller.reaches(schedule.creator))
        .filter(|schedule| after.is_none_or(|after| schedule.id.as_str() > after))
        .map(|schedule| {
            let mut shown = summary(schedule);
            shown.grants = hatchling_scheduler::stored_grants(&shown.grants, grants);
            let all = shown.grants.len();
            shown.grants.retain(|grant| grants.contains(grant));
            let left_out = all.saturating_sub(shown.grants.len());
            shown.grants_not_shown = u32::try_from(left_out).unwrap_or(u32::MAX);
            shown
        })
        .filter(lists)
        .collect();
    visible.sort_by(|a, b| a.id.cmp(&b.id));
    page_of(visible, hatchling_memory::paging::PAGE_BUDGET_BYTES)
}

/// The first page of `visible` within `budget_bytes`, each schedule
/// counted at its size encoded inside the reply, and the cursor that
/// resumes after it.
fn page_of(mut visible: Vec<ScheduleSummary>, budget_bytes: usize) -> ScheduleResult {
    let records = visible.iter().map(|shown| {
        serde_json::to_string(shown)
            .map(|json| (json, shown.id.clone()))
            .map_err(|_| hatchling_memory::Error::Corrupt)
    });
    match hatchling_memory::paging::page(records, budget_bytes) {
        Ok(page) => {
            visible.truncate(page.items_json.len());
            ScheduleResult::Listed {
                schedules: visible,
                next: page.next,
            }
        }
        Err(error) => {
            tracing::error!(%error, "schedule list could not be paged");
            ScheduleResult::ScheduleError
        }
    }
}

/// Whether `grant` is one no run is given any more: the vault's (#1282). A
/// schedule stored with one before still runs, without it.
const fn retired(grant: &ScheduleGrant) -> bool {
    matches!(grant, ScheduleGrant::Vault { .. })
}

/// What a list shows of `schedule`: its task text only if the owner wrote
/// it, and no grant that's [`retired`].
fn summary(schedule: &Schedule) -> ScheduleSummary {
    ScheduleSummary {
        id: schedule.id.clone(),
        kind: if schedule.feed.is_some() {
            ScheduleKind::Feed
        } else {
            ScheduleKind::Task
        },
        when: schedule.when.clone(),
        channel: schedule.channel.clone(),
        grants: schedule
            .grants
            .iter()
            .filter(|grant| !retired(grant))
            .cloned()
            .collect(),
        grants_not_shown: 0,
        next_due: schedule.next_due,
        task: schedule.task_shown.then(|| schedule.called().to_owned()),
        keeps_running: schedule.keeps_running,
        script: schedule.script.as_ref().map(|script| ScriptSummary {
            path: script.path.clone(),
            sha256: script.sha256.clone(),
            bytes: script.bytes,
            limit_secs: script.limit_secs,
            last: script.last,
            failures: script.failures,
            stopped: script.stopped(),
        }),
        held: schedule
            .ledger
            .occurrence
            .as_ref()
            .filter(|fire| fire.state.is_held())
            .and_then(|fire| match fire.state {
                OccurrenceState::Unknown { started } => Some(HeldFire {
                    due: fire.due,
                    started,
                    stopped: false,
                }),
                OccurrenceState::Stopped { started } => Some(HeldFire {
                    due: fire.due,
                    started,
                    stopped: true,
                }),
                // Stopped, and its result not kept yet.
                OccurrenceState::Finished { .. } => Some(HeldFire {
                    due: fire.due,
                    started: true,
                    stopped: true,
                }),
                OccurrenceState::Claimed | OccurrenceState::Running => None,
            }),
    }
}

/// A schedule create, recorded as `creator`'s.
#[allow(
    clippy::too_many_arguments,
    reason = "the create's own fields, and who asked: each the request's or the session's, none derivable from another"
)]
fn create_schedule(
    config: &Config,
    key: &dyn OpensStores,
    when: &ScheduleSpec,
    task: &str,
    grants: &[ScheduleGrant],
    channel: &str,
    now: Timestamp,
    creator: Creator,
) -> ScheduleResult {
    let Ok(id) = crate::approval::random_hex(SCHEDULE_ID_PREFIX) else {
        tracing::error!("schedule id entropy unavailable");
        return ScheduleResult::ScheduleError;
    };
    let mut schedule = match validate(
        id,
        when.clone(),
        task.to_owned(),
        grants.to_vec(),
        channel.to_owned(),
        &creatable(config, creator),
        now,
    ) {
        Ok(schedule) => schedule,
        Err(reason) => return ScheduleResult::Refused { reason },
    };
    schedule.creator = creator;
    // The owner's own words, shown back to them in a listing.
    schedule.task_shown = creator == Creator::Owner;
    schedule.from_outside = config.scheduler.asked_from_outside;
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    // With it, in the one write: the chat may be deleted right after.
    let asked_in = config.scheduler.side_ask();
    schedule.asked_in = asked_in.map(|asked| store.asked_in(asked));
    match store.insert(&schedule) {
        Ok(true) => ScheduleResult::Created { id: schedule.id },
        Ok(false) => ScheduleResult::Refused {
            reason: ScheduleRefusal::Full,
        },
        Err(error) => {
            tracing::error!(%error, "schedule store failed on create");
            ScheduleResult::ScheduleError
        }
    }
}

/// A peer's feed create: a schedule whose grants are derived
/// from the spec, one read grant per kind of section and sending on the
/// delivery channel, so a feed can never hold a write. They must be a
/// subset of the creator's, as for any schedule.
fn create_feed(
    config: &Config,
    key: &dyn OpensStores,
    when: &ScheduleSpec,
    channel: &str,
    feed: &FeedSpec,
    now: Timestamp,
    creator: Creator,
) -> ScheduleResult {
    let Some(spec) = hatchling_feed::Spec::parse(feed) else {
        return ScheduleResult::Refused {
            reason: ScheduleRefusal::BadTask,
        };
    };
    let Ok(id) = crate::approval::random_hex(SCHEDULE_ID_PREFIX) else {
        tracing::error!("schedule id entropy unavailable");
        return ScheduleResult::ScheduleError;
    };
    let mut grants = spec.grants();
    grants.push(ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    });
    let mut schedule = match validate(
        id,
        when.clone(),
        String::from(crate::feed_run::FEED_TASK),
        grants,
        channel.to_owned(),
        &creatable(config, creator),
        now,
    ) {
        Ok(schedule) => schedule,
        Err(reason) => return ScheduleResult::Refused { reason },
    };
    schedule.feed = Some(feed.clone());
    schedule.creator = creator;
    match SealedScheduleStore::new(&config.scheduler.root, key).insert(&schedule) {
        Ok(true) => ScheduleResult::Created { id: schedule.id },
        Ok(false) => ScheduleResult::Refused {
            reason: ScheduleRefusal::Full,
        },
        Err(error) => {
            tracing::error!(%error, "schedule store failed on a feed create");
            ScheduleResult::ScheduleError
        }
    }
}

/// A run's one follow-up: validated against the run's own grants and
/// depth (never the creator's), claimed once per run, and stored as a
/// one-shot schedule that the dispatcher fires like any other. `asked_in` is
/// the side chat the run was asked in, if it was in one (WO-078).
pub(crate) fn request_followup(
    (scope, asked_in): (&FollowupScope, Option<SideAsk<'_>>),
    key: &dyn OpensStores,
    task: &str,
    delay_secs: u64,
    grants: &[ScheduleGrant],
    now: Timestamp,
) -> ScheduleResult {
    let Ok(id) = crate::approval::random_hex(SCHEDULE_ID_PREFIX) else {
        tracing::error!("schedule id entropy unavailable");
        return ScheduleResult::ScheduleError;
    };
    let parent = FollowupParent {
        grants: &scope.grants,
        channel: &scope.channel,
        depth: scope.depth,
    };
    let mut schedule = match validate_followup(
        id,
        &parent,
        task.to_owned(),
        delay_secs,
        grants.to_vec(),
        now,
    ) {
        Ok(schedule) => schedule,
        Err(reason) => {
            tracing::warn!(run = %scope.run, ?reason, "follow-up refused");
            return ScheduleResult::Refused { reason };
        }
    };
    // Held with the run that asked for it, if that run is stopped.
    schedule.asked_by = Some(scope.run.clone());
    let store = SealedScheduleStore::new(&scope.root, key);
    schedule.asked_in = asked_in.map(|asked| store.asked_in(asked));
    if !claim_followup(&scope.run) {
        return ScheduleResult::Refused {
            reason: ScheduleRefusal::FollowupTaken,
        };
    }
    let stored = store.insert(&schedule);
    if !matches!(stored, Ok(true)) {
        release_followup(&scope.run);
    }
    match stored {
        Ok(true) => {
            tracing::info!(run = %scope.run, followup = %schedule.id, depth = schedule.depth, "follow-up scheduled");
            ScheduleResult::Created { id: schedule.id }
        }
        Ok(false) => ScheduleResult::Refused {
            reason: ScheduleRefusal::Full,
        },
        Err(error) => {
            tracing::error!(%error, "schedule store failed on a follow-up");
            ScheduleResult::ScheduleError
        }
    }
}

/// Handles one [`HookOp`] from the authorized peer.
///
/// `Denied` when scheduling is off, which it always is in a run's own
/// session: a run can neither register nor cancel a hook. `Denied`, too,
/// for one on hold, which is the owner's to let go. A typed
/// `Refused` names a fault in the request, including a source the broker
/// cannot authenticate; `HookError`, opaquely, a backend failure.
pub fn handle_hook_op(config: &Config, key: &dyn OpensStores, op: &HookOp) -> HookResult {
    if !config.scheduler.enabled() {
        return HookResult::Denied;
    }
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    match op {
        HookOp::Create {
            source,
            task,
            grants,
            channel,
        } => {
            let Ok(id) = crate::approval::random_hex(HOOK_ID_PREFIX) else {
                tracing::error!("hook id entropy unavailable");
                return HookResult::HookError;
            };
            let schedules: BTreeSet<String> = match store.load() {
                Ok(schedules) => schedules.into_iter().map(|schedule| schedule.id).collect(),
                Err(error) => {
                    tracing::error!(%error, "schedule store failed on a hook create");
                    return HookResult::HookError;
                }
            };
            let channels = authenticated_channels(config);
            let hook = match validate_hook(
                id,
                source.clone(),
                task.clone(),
                grants.clone(),
                channel.clone(),
                &held_grants(config),
                &Sources {
                    channels: &channels,
                    schedules: &schedules,
                },
            ) {
                Ok(hook) => hook,
                Err(reason) => return HookResult::Refused { reason },
            };
            match store.insert_hook(&hook) {
                Ok(true) => HookResult::Created { id: hook.id },
                Ok(false) => HookResult::Refused {
                    reason: ScheduleRefusal::Full,
                },
                Err(error) => {
                    tracing::error!(%error, "schedule store failed on a hook create");
                    HookResult::HookError
                }
            }
        }
        HookOp::Cancel { id } => match store.remove_hook_as(id, Creator::Agent) {
            Ok(Cancel::Done) => HookResult::Cancelled,
            Ok(Cancel::NotFound) => HookResult::NotFound,
            Ok(Cancel::OnHold) => HookResult::Denied,
            Err(error) => {
                tracing::error!(%error, "schedule store failed on a hook cancel");
                HookResult::HookError
            }
        },
    }
}

/// Delivers scheduled output: to the local channel's ingress client,
/// sent as the broker's scheduler. Other channels have no delivery path
/// yet, so delivering to one fails, and the dispatcher parks.
#[derive(Debug, Clone, Copy)]
pub struct HubDelivery<'a> {
    hub: Option<&'a LocalHub>,
    /// The scheduled runs' model, named when one fails for it.
    model: Option<&'a str>,
    /// Where the owner's Feed page is kept, when there is one.
    feed: Option<&'a Path>,
    /// Where the broker counts model usage, and keeps the owner's limits.
    usage: Option<&'a Path>,
    /// Whether the scheduled runs' model charges, so a spend limit reached
    /// is why one failed.
    paid: bool,
    /// The schedule store whose owner's pause holds answers back.
    pausing: Option<&'a Path>,
    /// Where what's said in the chat is held until an app was sent it.
    unseen: Option<&'a ConversationStore<'a>>,
    /// Whether what it says is given to no run of the chat it's said in: only
    /// a schedule's answer, in the chat it was asked for in, is.
    aside: bool,
    /// Whether it's what a script printed (WO-079): that's given to no run,
    /// in no chat.
    is_printed: bool,
    /// In a side chat, whether that was kept separate as this was asked for,
    /// if that's known ([`ConversationStore::hold_unseen_in`]).
    asked_apart: Option<bool>,
    /// The side chats, where what was asked for in one is answered (#1494).
    sides: Option<&'a SideChats<'a>>,
}

impl<'a> HubDelivery<'a> {
    /// Delivery through `hub`, the broker's ingress, if it has one.
    #[must_use]
    pub const fn new(hub: Option<&'a LocalHub>) -> Self {
        Self {
            hub,
            model: None,
            feed: None,
            usage: None,
            paid: false,
            pausing: None,
            unseen: None,
            aside: true,
            is_printed: false,
            asked_apart: None,
            sides: None,
        }
    }

    /// The delivery, answering what was asked for in one of `sides` there.
    #[must_use]
    pub const fn beside(self, sides: Option<&'a SideChats<'a>>) -> Self {
        Self { sides, ..self }
    }

    /// Has `say` deliver `text` where what was `asked_in` a side chat is
    /// answered: there, or in the main chat with none. One that was deleted
    /// comes back for it, and says so first, when it's said `in_chat` and not
    /// on a page. What's asked for in one that can't come back, or that can't
    /// be found as the list of them can't be read, is said in the main chat:
    /// then `text` says which, and no run is given it.
    fn answering<T>(
        &self,
        (asked_in, in_chat): (Option<&AskedIn>, bool),
        text: &str,
        say: impl FnOnce(&HubDelivery<'_>, &str) -> T,
    ) -> T {
        let Some(asked) = asked_in else {
            let main = Self {
                aside: self.is_printed,
                ..*self
            };
            return say(&main, text);
        };
        let main = Self {
            aside: true,
            ..*self
        };
        match self.sides.map(|sides| sides.answers(asked, in_chat)) {
            Some(Answers::There { side, is_back }) => {
                let store = self.unseen.map(|store| store.beside(Some(side.id.clone())));
                let there = HubDelivery {
                    hub: Some(&side.hub),
                    unseen: store.as_ref(),
                    asked_apart: asked.apart,
                    ..main
                };
                if let Some(sides) = self.sides.filter(|_| is_back) {
                    // One that can't be told is told at the next answer, or
                    // is deleted again, and then this one finds that.
                    if there.deliver_notice("local", CAME_BACK).is_ok() {
                        sides.is_back(&side.id);
                    }
                }
                say(&there, text)
            }
            Some(Answers::Unread) => say(&main, &format!("{CHATS_UNREAD}\n\n{text}")),
            Some(Answers::Deleted { title, why }) => {
                let title = title.map_or_else(String::new, |title| format!(", “{title}”"));
                let why = why.map_or_else(String::new, |why| format!(" {why}"));
                say(
                    &main,
                    &format!("Asked in a chat you deleted{title}.{why}\n\n{text}"),
                )
            }
            None => say(&main, &asked.told(text)),
        }
    }

    /// The delivery, holding what it says in the chat in `unseen`, until an
    /// app was sent it (#1354). What the chat's own runs say isn't held: the
    /// conversation keeps it.
    #[must_use]
    pub const fn held_until_seen(self, unseen: Option<&'a ConversationStore<'a>>) -> Self {
        Self { unseen, ..self }
    }

    /// Holds `cleared`, as the person is to be shown it: its number, or
    /// none when there's nowhere to, or it can't be. It's delivered all the
    /// same then.
    fn hold(&self, hub: &LocalHub, cleared: &hatchling_channel::Cleared) -> Option<u64> {
        let origin = cleared.origin();
        // No run is known there after a restart, and a script is none.
        let (from_outside, asked) = origin
            .run
            .as_deref()
            .map_or((true, None), crate::outside_reads::what);
        let said = Said {
            at: Timestamp::now().to_string(),
            notice: origin.notice,
            run: origin.run.clone(),
            text: cleared.message().text.clone(),
            asked,
            from_outside,
            aside: self.aside,
        };
        // In a side chat, with that not known, no run is given it.
        let asked_apart = self.asked_apart.filter(|_| !self.is_printed);
        self.unseen?
            .hold_unseen_in(hub, said, asked_apart)
            .inspect_err(|error| {
                tracing::error!(%error, "what's said in the chat can't be held until an app is open: a restart may lose it");
            })
            .ok()
    }

    /// The delivery, held back while the owner of the schedule store at
    /// `root` has Hatchling paused.
    #[must_use]
    pub const fn held_by_pause(self, root: &'a Path) -> Self {
        Self {
            pausing: Some(root),
            ..self
        }
    }

    /// The delivery for runs on `server`: naming its model when a run
    /// fails for it, and a spend limit when it charges (WO-066).
    #[must_use]
    pub fn on_server(self, server: &'a crate::model_choice::Server) -> Self {
        Self {
            model: server.name.as_deref(),
            paid: crate::model_choice::paid(server.endpoint.as_deref()),
            ..self
        }
    }

    /// The delivery, naming a usage limit in `usage` that's reached when
    /// a run fails for it: a spend limit only when the runs' server
    /// charges ([`Self::on_server`]).
    #[must_use]
    pub const fn with_usage(self, usage: &'a Path) -> Self {
        Self {
            usage: Some(usage),
            ..self
        }
    }

    /// The delivery, keeping what's for the owner's Feed page at `feed`.
    #[must_use]
    pub const fn with_feed_page(self, feed: &'a Path) -> Self {
        Self {
            feed: Some(feed),
            ..self
        }
    }

    /// Keeps `text` on the owner's Feed page, as the output gate clears it
    /// for the chat: whether it went as written. One the gate takes out
    /// isn't a post, so the page gets nothing and the chat is told (#1349);
    /// where the chat can't take it, the gate's notice is kept in its place.
    fn keep_on_feed(&self, text: &str) -> Result<bool, String> {
        let (Some(hub), Some(feed)) = (self.hub, self.feed) else {
            return Err(String::from("the Feed page isn't kept here"));
        };
        let cleared = hub.clear(
            &Message {
                sender: SenderId(String::from(SCHEDULER_SENDER)),
                channel: ChannelId(String::from(crate::feed_page::FEED_PAGE)),
                text: text.to_owned(),
            },
            crate::output_gate::SCHEDULER_SCOPE,
        );
        if let Some((category, event_id)) = cleared.redaction() {
            tracing::warn!(category = category.as_str(), %event_id, "a feed post was redacted");
            let told = self.deliver_notice("local", &taken_out(category, event_id));
            let Err(error) = told else {
                return Ok(false);
            };
            tracing::warn!(%error, "the chat couldn't be told of a redacted feed post: its notice is on the page");
        }
        crate::feed_page::keep(feed, &cleared.message().text)?;
        Ok(cleared.redaction().is_none())
    }
}

/// What the person is told of a Feed post the output gate took out: why in
/// a word, and where that's looked up, never what it said.
fn taken_out(category: &hatchling_channel::Category, event_id: &str) -> String {
    format!(
        "A safety filter took out a post for your Feed page (category: {}), so it isn't there. To see what was recorded, run hatchling-broker redactions show {event_id}.",
        category.as_str()
    )
}

/// The most of a task a failure notice quotes.
const NOTICE_TASK_CHARS: usize = 80;

/// What a stopped scheduled run's notice ends with: what fired it doesn't
/// run again until the owner looks.
const STOPPED_HELD: &str =
    "It won't run again until you look: it's held, and kept for you to review.";

/// What's said of a script that was to run once, and failed or didn't start,
/// and of any run that was and isn't tried again: its schedule goes with that
/// run (WO-079).
pub(crate) const RAN_ONCE: &str = "It was set to run once, so it won't run again by itself. To have it run, ask the agent to put it on the schedule again.";

/// What's said of a run whose model's calls were used up each of the `tried`
/// times it was tried, and that isn't put back again (#1444). Once is a later
/// fire of one that was told of before: that's told of once a day at most.
fn turned_away_each_time(tried: u32) -> String {
    if tried == 1 {
        return format!(
            "The model's server turned its calls away again because a limit on them was used up. {WHAT_CAN_HELP} While this goes on, you're told of it once a day at most."
        );
    }
    format!(
        "Hatchling tried it {tried} times. Each time, the model's server turned its calls away because a limit on them was used up. {WHAT_CAN_HELP}"
    )
}

/// What can help a run whose model's calls were used up each time: which of
/// the two it is isn't known.
const WHAT_CAN_HELP: &str = "The task may be too large for that limit, or something else may use it up first. A smaller task can help, or another time of day, or another model, which you can choose in Settings.";

/// What a notice calls a scheduled run: by the start of `task`, the owner's
/// own words for it, when there are any.
fn scheduled_work(task: Option<&str>) -> String {
    task.map_or_else(
        || String::from("Scheduled work"),
        |task| {
            let mut quoted: String = task.chars().take(NOTICE_TASK_CHARS).collect();
            if quoted.len() < task.len() {
                quoted.push('…');
            }
            format!("Your scheduled work “{quoted}”")
        },
    )
}

/// What the person is told of a run that started late, as it waited for
/// memory (#1335).
fn wait_notice(waited: &WaitNotice) -> String {
    let what = scheduled_work(waited.task.as_deref());
    let minutes = waited.minutes;
    if waited.still_low {
        format!(
            "{what} waited {minutes} minutes for this computer to have more memory free. It still hasn't, so the work has started all the same and may be slow."
        )
    } else {
        format!(
            "{what} waited {minutes} minutes for this computer to have more memory free, then started."
        )
    }
}

/// What the person is told of a failed scheduled run: the broker's own
/// words, naming the task only when the owner wrote it, and never what
/// the run wrote.
///
/// A run stopped for a secret isn't named at all: the task may be where the
/// secret came from. What fired it is held, and the notice says so, in
/// fixed words. Nor is a script whose record was lost: its name went along.
#[must_use]
pub fn failure_notice(
    failure: &FailureNotice,
    model: Option<&str>,
    reached: Option<&crate::usage::Held>,
) -> String {
    let stopped = matches!(failure.ending, Some(Ending::Stopped(_)));
    let named = !stopped && !failure.lost_script;
    let what = scheduled_work(failure.task.as_deref().filter(|_| named));
    // Its own words: waiting a while is what it did already.
    let failed = failure.tries.map_or_else(
        || crate::chat_run::failed_with(failure.ending, model, reached, false),
        turned_away_each_time,
    );
    let kept = if failure.last {
        format!("{RAN_ONCE} It's kept for you to review.")
    } else {
        String::from("It's kept for you to review.")
    };
    if stopped {
        format!("{what} didn't finish. {failed} {STOPPED_HELD}")
    } else if failure.started {
        format!("{what} didn't finish. {failed} {kept}")
    } else if failure.ending == Some(Ending::Paused) {
        format!("{what} didn't run: you paused Hatchling before it started. {kept}")
    } else if failure.lost_script {
        format!("{what} didn't run. {LOST_SCRIPT} {kept}")
    } else {
        format!(
            "{what} didn't run: Hatchling couldn't start it. `sudo hatchling-broker doctor` checks the install. {kept}"
        )
    }
}

/// The sender stamp on scheduled output: the broker's scheduler, never
/// a peer.
pub const SCHEDULER_SENDER: &str = "broker:scheduler";

impl Delivery for HubDelivery<'_> {
    fn deliver(&self, channel: &str, text: &str) -> Result<(), String> {
        self.deliver_verbatim(channel, text).map(|_| ())
    }

    fn paused(&self) -> bool {
        self.pausing.is_some_and(crate::run_launcher::owner_paused)
    }

    fn notify_waited(&self, channel: &str, waited: &WaitNotice) -> Result<(), String> {
        let asked = waited.asked_in.as_ref();
        self.answering((asked, true), &wait_notice(waited), |there, notice| {
            there.deliver_notice(channel, notice)
        })
    }

    fn notify_failure(&self, channel: &str, failure: &FailureNotice) -> Result<(), String> {
        let reached = self.usage.and_then(|usage| {
            crate::usage::reached(usage, Timestamp::now().as_second(), self.paid)
        });
        // A run stopped for a secret is told in a chat, whatever page its
        // answer was going to.
        let channel = if matches!(failure.ending, Some(Ending::Stopped(_))) {
            "local"
        } else {
            channel
        };
        let notice = failure_notice(failure, self.model, reached.as_ref());
        let asked = failure.asked_in.as_ref();
        self.answering((asked, true), &notice, |there, notice| {
            there.deliver_notice(channel, notice)
        })
    }

    fn deliver_verbatim(&self, channel: &str, text: &str) -> Result<bool, String> {
        self.deliver_as(
            channel,
            text,
            hatchling_channel::Origin::default(),
            &mut || {},
        )
    }

    fn deliver_answer(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        out_of_steps: bool,
    ) -> Result<bool, String> {
        self.deliver_kept(channel, text, run, out_of_steps, &mut || {})
    }

    fn deliver_scheduled(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        asked_in: Option<&AskedIn>,
    ) -> Result<bool, String> {
        self.answering((asked_in, channel == "local"), text, |there, text| {
            there.deliver_answer(channel, text, run, false)
        })
    }

    fn deliver_printed(
        &self,
        channel: &str,
        text: &str,
        asked_in: Option<&AskedIn>,
    ) -> Result<bool, String> {
        let printed = Self {
            is_printed: true,
            ..*self
        };
        printed.deliver_scheduled(channel, text, None, asked_in)
    }

    fn deliver_kept(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        out_of_steps: bool,
        keep: &mut dyn FnMut(),
    ) -> Result<bool, String> {
        let origin = hatchling_channel::Origin {
            run: run.map(str::to_owned),
            notice: false,
            out_of_steps,
        };
        self.deliver_as(channel, text, origin, keep)
    }

    /// On a page's channel, in the chat: a page shows what its runs made, so
    /// the Feed would keep a notice as a post and the Ideas page drops it
    /// (#1345).
    fn deliver_notice(&self, channel: &str, text: &str) -> Result<(), String> {
        let pages = [crate::feed_page::FEED_PAGE, crate::suggestions::IDEAS_PAGE];
        let channel = if pages.contains(&channel) {
            "local"
        } else {
            channel
        };
        let origin = hatchling_channel::Origin {
            run: None,
            notice: true,
            out_of_steps: false,
        };
        self.deliver_as(channel, text, origin, &mut || {})
            .map(|_| ())
    }
}

impl HubDelivery<'_> {
    /// Delivers `text` on `channel`, said to come from `origin`: whether
    /// the person was shown `text` itself ([`Delivery::deliver_verbatim`]).
    /// On the local channel, `keep` is run before they are
    /// ([`Delivery::deliver_kept`]).
    fn deliver_as(
        &self,
        channel: &str,
        text: &str,
        origin: hatchling_channel::Origin,
        keep: &mut dyn FnMut(),
    ) -> Result<bool, String> {
        if channel == crate::feed_page::FEED_PAGE {
            return self.keep_on_feed(text);
        }
        // An Ideas page run's ideas are on the page already, each through
        // its own suggestion; its answer is a line for the log.
        if channel == crate::suggestions::IDEAS_PAGE {
            tracing::info!(chars = text.chars().count(), "an Ideas page run finished");
            return Ok(true);
        }
        if channel != "local" {
            return Err(format!("no delivery path for channel {channel:?}"));
        }
        let hub = self
            .hub
            .ok_or_else(|| String::from("the local channel has no ingress"))?;
        let run = origin.run.clone();
        let mut held = None;
        let delivered = hub.deliver_held(
            &Message {
                sender: SenderId(String::from(SCHEDULER_SENDER)),
                channel: ChannelId::local(),
                text: text.to_owned(),
            },
            crate::output_gate::SCHEDULER_SCOPE,
            origin,
            keep,
            &mut |cleared| {
                held = self.hold(hub, cleared);
                held
            },
        );
        // Whether the gate let it through says whether its schedule's note may
        // hold it. What failed says nothing of that: it's tried once more, then
        // parked for the owner, and a parked answer leaves no note.
        match &delivered {
            Ok(()) => crate::run_note::judged(run.as_deref(), text, true),
            Err(hatchling_channel::Error::Redacted { .. }) => {
                crate::run_note::judged(run.as_deref(), text, false);
            }
            Err(_) => {}
        }
        match delivered {
            // The gate's notice reached the person in its place:
            // that is a delivery, and the dispatcher must not retry or park
            // the flagged output.
            Err(hatchling_channel::Error::Redacted { category, event_id }) => {
                tracing::warn!(%category, %event_id, "scheduled output was redacted");
                Ok(false)
            }
            // The client's error can carry an OS error's text, and the
            // reason is the owner's to read on a parked result: it goes
            // to the log, and the reason is a fixed sentence.
            other => other.map(|()| true).map_err(|error| {
                tracing::warn!(?error, "scheduled output couldn't be delivered");
                // It's tried again, or kept for review: held once, not twice.
                if let (Some(store), Some(number)) = (self.unseen, held) {
                    if let Err(error) = store.unsaid(hub, number) {
                        tracing::warn!(%error, "what couldn't be delivered is still held: a restart shows it");
                    }
                }
                String::from(if hub.attached() {
                    UNDELIVERED
                } else {
                    NO_CLIENT
                })
            }),
        }
    }
}

/// Lets go of what `store` holds of the chat of `hub` that a client was sent.
/// What it can't is shown again after a restart.
pub(crate) fn let_go(store: &ConversationStore<'_>, hub: &LocalHub) {
    if let Err(error) = store.seen_in(hub) {
        tracing::warn!(%error, "what an app was sent can't be let go: it's shown again after a restart");
    }
}

/// What's said above what was asked for in a side chat, in the main chat, as
/// the list of side chats can't be read (#1494).
pub(crate) const CHATS_UNREAD: &str = "Asked in a side chat. Your list of side chats can't be read, so it's answered here. `sudo hatchling-broker doctor` says what to do.";

/// What a chat that was deleted says first when it comes back, as a schedule
/// that was asked for in it answers (#1494).
pub(crate) const CAME_BACK: &str =
    "This chat came back because a schedule from it still answers here. What was in it is gone.";

/// Why scheduled output wasn't delivered, as a parked result says it:
/// the client took it and failed.
const UNDELIVERED: &str = "the local client couldn't take it; the broker's log says why";

/// Why scheduled output wasn't delivered, as a parked result says it: no
/// client was there to take it.
const NO_CLIENT: &str = "no local ingress client to deliver to";

/// The chats scheduled work is answered in: the main one's hub, when the broker
/// has one, and the side chats beside it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Chats<'a> {
    /// The main chat's.
    pub main: Option<&'a LocalHub>,
    /// The side chats.
    pub sides: Option<&'a SideChats<'a>>,
}

impl<'a> From<Option<&'a LocalHub>> for Chats<'a> {
    fn from(main: Option<&'a LocalHub>) -> Self {
        Self { main, sides: None }
    }
}

/// [`dispatch_in`], with no side chats beside the chat of `hub`.
///
/// # Errors
///
/// As [`dispatch_in`].
pub fn dispatch_once<L: Launcher>(
    dispatcher: &mut Dispatcher<L::Run>,
    config: &Config,
    key: &dyn OpensStores,
    hub: Option<&LocalHub>,
    launcher: &L,
    now: Timestamp,
) -> Result<TickReport, Error> {
    dispatch_in(dispatcher, config, key, hub.into(), launcher, now)
}

/// One dispatcher tick at `now` against the broker's real store,
/// grants, and delivery path, with `launcher` starting the runs.
///
/// The tick's outside events come from the main chat's hub alone: one
/// `channel-message` on the local channel if any message arrived since
/// the last tick. Only the ingress queues into the hub, after its kernel
/// peer gate, so an arrival is an authenticated one.
///
/// # Errors
///
/// Returns [`Error`] if the store cannot be loaded.
pub fn dispatch_in<L: Launcher>(
    dispatcher: &mut Dispatcher<L::Run>,
    config: &Config,
    key: &dyn OpensStores,
    chats: Chats<'_>,
    launcher: &L,
    now: Timestamp,
) -> Result<TickReport, Error> {
    if !config.scheduler.enabled() {
        return Ok(TickReport::default());
    }
    let events = if chats.main.is_some_and(|hub| hub.take_arrivals() > 0) {
        vec![HookSource::ChannelMessage {
            channel: ChannelId::local().0,
        }]
    } else {
        Vec::new()
    };
    dispatcher.runs_call(&crate::model_hold::runs_call(&config.scheduler));
    let done = with_services(config, key, chats, launcher, &events, now, |services| {
        dispatcher.tick(now, services)
    });
    // Last, once what the runs said is delivered: no answer waits for a note.
    crate::run_note::settle(config, key, done.as_ref().ok());
    done.inspect(|report| tried(config, report, now))
}

/// Notes the run that was begun to find out whether the model can be called
/// (#1444), if one was, and that something due waits for it, if it does.
fn tried(config: &Config, report: &TickReport, now: Timestamp) {
    if report.tried.is_some() {
        let whose = crate::model_hold::Tries::Schedules;
        crate::model_hold::tried(&config.scheduler, now, whose);
    }
    if !report.model_waits.is_empty() || !report.put_back.is_empty() {
        crate::model_hold::waits(&config.scheduler);
    }
}

/// Between ticks: stores and delivers what ended since the last look, if a
/// run did, and starts the hooks on its finishing
/// ([`Dispatcher::gather`]). What arrived in a chat is left for the next
/// tick.
///
/// # Errors
///
/// Returns [`Error`] if the store cannot be loaded.
pub fn gather_in<L: Launcher>(
    dispatcher: &mut Dispatcher<L::Run>,
    config: &Config,
    key: &dyn OpensStores,
    chats: Chats<'_>,
    launcher: &L,
    now: Timestamp,
) -> Result<TickReport, Error> {
    if !config.scheduler.enabled() || !dispatcher.poll() {
        return Ok(TickReport::default());
    }
    dispatcher.runs_call(&crate::model_hold::runs_call(&config.scheduler));
    let done = with_services(config, key, chats, launcher, &[], now, |services| {
        dispatcher.gather(now, services)
    });
    crate::run_note::settle(config, key, done.as_ref().ok());
    done.inspect(|report| tried(config, report, now))
}

/// [`gather_in`], with no side chats beside the chat of `hub`.
///
/// # Errors
///
/// As [`gather_in`].
pub fn gather_once<L: Launcher>(
    dispatcher: &mut Dispatcher<L::Run>,
    config: &Config,
    key: &dyn OpensStores,
    hub: Option<&LocalHub>,
    launcher: &L,
    now: Timestamp,
) -> Result<TickReport, Error> {
    gather_in(dispatcher, config, key, hub.into(), launcher, now)
}

/// Calls `with` with the broker's real services at `now`, and `events`.
fn with_services<L: Launcher, T>(
    config: &Config,
    key: &dyn OpensStores,
    Chats { main: hub, sides }: Chats<'_>,
    launcher: &L,
    events: &[HookSource],
    now: Timestamp,
    with: impl FnOnce(&Services<'_, SealedScheduleStore<'_>, L, HubDelivery<'_>>) -> T,
) -> T {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    // Only the owner's schedules can hold posting to their Feed page.
    let held = owner_schedule_grants(config);
    let feed = config.scheduler.feed_log();
    // The model in use now: the owner may have chosen another since.
    let server = crate::model_choice::server(&config.scheduler);
    let unseen = ConversationStore::of(config, key);
    if let (Some(store), Some(hub)) = (unseen.as_ref(), hub) {
        let_go(store, hub);
        for side in sides.map(SideChats::all).unwrap_or_default() {
            let_go(&store.beside(Some(side.id)), &side.hub);
        }
    }
    let delivery = HubDelivery::new(hub)
        .beside(sides)
        .held_until_seen(unseen.as_ref())
        .on_server(&server)
        .with_feed_page(&feed)
        .with_usage(&config.scheduler.usage)
        .held_by_pause(&config.scheduler.root);
    let authenticated = hub.map_or_else(BTreeSet::new, |_| authenticated_channels(config));
    with(&Services {
        store: &store,
        launcher,
        delivery: &delivery,
        held: &held,
        events,
        authenticated: &authenticated,
        // The owner's pause (WO-070): a message that arrived while it's
        // on was taken by the tick, so it starts no hook when it's lifted.
        paused: crate::pause_ops::holds(&config.scheduler, key),
        // A claim left unsettled across a pause, even one lifted since,
        // is settled as the pause's: it never launches after it.
        pauses: crate::run_launcher::pauses_of(&config.scheduler.root),
        memory_low: config.scheduler.memory_low(),
        model: crate::model_hold::hold_schedules(&config.scheduler, now),
    })
}

/// Whether `schedule` is on hold for the owner.
fn on_hold(schedule: &Schedule) -> bool {
    let fire = schedule.ledger.occurrence.as_ref();
    fire.is_some_and(|fire| fire.state.is_held())
}

/// A record as it was before [`spoil_record`].
#[cfg(test)]
pub(crate) struct Spoiled(std::path::PathBuf, Vec<u8>);

#[cfg(test)]
impl Spoiled {
    /// Puts the record back.
    pub(crate) fn put_back(self) {
        std::fs::write(self.0, self.1).unwrap();
    }
}

/// Puts a directory where the record of `id` is, so reading it fails.
#[cfg(test)]
pub(crate) fn block_record(root: &Path, id: &str) {
    let path = root.join(entry_name(id));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(path).unwrap();
}

/// Spoils the record of `id` in the store at `root`.
#[cfg(test)]
pub(crate) fn spoil_record(root: &Path, id: &str) -> Spoiled {
    let path = root.join(entry_name(id));
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, "never sealed").unwrap();
    Spoiled(path, whole)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatchling_scheduler::SentTo;
    use hatchling_vault::MasterKey;
    use std::path::PathBuf;

    /// Flags any message that says "hunter2".
    struct Flags;

    impl hatchling_channel::Classifier for Flags {
        fn id(&self) -> &'static str {
            "flags@test"
        }

        fn classify(
            &self,
            request: &hatchling_channel::Request<'_>,
        ) -> Result<hatchling_channel::Verdict, String> {
            Ok(if request.text.contains("hunter2") {
                hatchling_channel::Verdict::Redact {
                    category: hatchling_channel::Category::new("secret")
                        .ok_or_else(|| String::from("a category"))?,
                    flagged: Some(String::from("hunter2")),
                }
            } else {
                hatchling_channel::Verdict::Allow
            })
        }
    }

    /// A Feed post the gate takes out isn't kept as one: the chat says so
    /// once, and never what it said. Where the chat can't take that, the page
    /// keeps the gate's notice, so it isn't lost (#1349).
    #[test]
    fn a_post_the_filter_took_out_is_told_in_the_chat() {
        let dir = std::env::temp_dir().join(format!("hatchling-taken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let feed = dir.join("feed.log");
        let hub = LocalHub::new(hatchling_channel::OutputGate::new(
            std::sync::Arc::new(Flags),
            std::sync::Arc::new(hatchling_channel::NoAudit),
            std::sync::Arc::new(hatchling_channel::NoOverrides),
            std::time::Duration::from_secs(2),
        ));
        let post = |text: &str| {
            HubDelivery::new(Some(&hub))
                .with_feed_page(&feed)
                .deliver_verbatim(crate::feed_page::FEED_PAGE, text)
        };
        let kept = || -> Vec<String> {
            let posts = crate::feed_page::list(&feed).into_iter();
            posts.map(|post| post.text).collect()
        };
        assert_eq!(post("the code is hunter2"), Ok(false));
        assert!(
            matches!(&kept()[..], [one] if one.starts_with("[A safety filter redacted")),
            "{:?}",
            kept()
        );
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push((
                    cleared.message().text.clone(),
                    cleared.origin().notice,
                    cleared.redaction().is_some(),
                ));
            }
            Ok(())
        }));
        assert_eq!(post("the code is still hunter2"), Ok(false));
        assert_eq!(kept().len(), 1, "no post of it");
        let told = seen.lock().unwrap().clone();
        assert!(
            matches!(&told[..], [(text, true, false)]
                if text.starts_with("A safety filter took out a post for your Feed page (category: secret)")
                    && !text.contains("hunter2")),
            "{told:?}"
        );
        // One it lets through is kept, and the chat hears nothing.
        assert_eq!(post("Two goals moved."), Ok(true));
        assert_eq!(kept().first().map(String::as_str), Some("Two goals moved."));
        assert_eq!(seen.lock().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WO-026: the hub's delivery says the person was shown an answer as
    /// written only when the gate let it through; its notice in the
    /// answer's place is still a delivery, but not that answer.
    #[test]
    fn a_delivery_says_whether_the_person_saw_the_answer_itself() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::new(
            std::sync::Arc::new(Flags),
            std::sync::Arc::new(hatchling_channel::NoAudit),
            std::sync::Arc::new(hatchling_channel::NoOverrides),
            std::time::Duration::from_secs(2),
        ));
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push(cleared.message().text.clone());
            }
            Ok(())
        }));
        let delivery = HubDelivery::new(Some(&hub));
        assert_eq!(delivery.deliver_verbatim("local", "Coffee."), Ok(true));
        assert_eq!(
            delivery.deliver_verbatim("local", "the key is hunter2"),
            Ok(false)
        );
        assert_eq!(
            delivery.deliver("local", "the key is hunter2 again"),
            Ok(())
        );
        assert!(delivery.deliver_verbatim("elsewhere", "Coffee.").is_err());
        assert!(
            HubDelivery::new(None)
                .deliver_verbatim("local", "Coffee.")
                .is_err()
        );
        let seen = seen.lock().map(|seen| seen.clone()).unwrap_or_default();
        assert_eq!(seen.first().map(String::as_str), Some("Coffee."));
        assert!(
            !seen.iter().any(|text| text.contains("hunter2")),
            "{seen:?}"
        );
    }

    /// A script that lost what it was to run says so, and not that the
    /// install needs a look. One that was to run once says what then happens,
    /// whether the pause cut it off or kept it from starting (WO-079).
    #[test]
    fn a_scripts_notice_says_why_and_what_then_happens() {
        let told = |started: bool, ending, lost_script: bool, last: bool| {
            let failure = FailureNotice {
                schedule_id: String::from("sch-1"),
                task: Some(String::from("Rain check")),
                started,
                ending,
                asked_in: None,
                lost_script,
                tries: None,
                last,
            };
            failure_notice(&failure, None, None)
        };
        assert_eq!(
            told(false, None, true, false),
            "Scheduled work didn't run. It ran a script, and an older Hatchling lost which. So it's off your schedule: to have it run again, ask the agent to put the script on the schedule. It's kept for you to review."
        );
        let paused = Some(Ending::Paused);
        assert_eq!(
            told(false, paused, false, true),
            "Your scheduled work “Rain check” didn't run: you paused Hatchling before it started. It was set to run once, so it won't run again by itself. To have it run, ask the agent to put it on the schedule again. It's kept for you to review."
        );
        assert_eq!(
            told(true, paused, false, true),
            "Your scheduled work “Rain check” didn't finish. You paused Hatchling, so it stopped this run. It was set to run once, so it won't run again by itself. To have it run, ask the agent to put it on the schedule again. It's kept for you to review."
        );
        assert!(
            told(false, None, false, true).contains("doctor` checks the install. It was set"),
            "one that couldn't be started leaves out what happens"
        );
    }

    /// A run whose model's calls were used up each time it was tried says how
    /// often, why, and what helps, whatever its ending says, and not to try
    /// again in a while. One that was to run once says that it's over (#1444).
    #[test]
    fn a_run_turned_away_each_time_has_its_own_words() {
        use hatchling_core::run_failure::RunFailure;
        let told_of = |tries: u32, last: bool| {
            let failure = FailureNotice {
                schedule_id: String::from("sch-1"),
                task: Some(String::from("Rain check")),
                started: true,
                ending: Some(Ending::Exited(RunFailure::ModelBusy.code().into())),
                asked_in: None,
                lost_script: false,
                tries: Some(tries),
                last,
            };
            failure_notice(&failure, Some("m"), None)
        };
        let told = |last| told_of(4, last);
        assert_eq!(
            told_of(1, false),
            "Your scheduled work “Rain check” didn't finish. The model's server turned its calls away again because a limit on them was used up. The task may be too large for that limit, or something else may use it up first. A smaller task can help, or another time of day, or another model, which you can choose in Settings. While this goes on, you're told of it once a day at most. It's kept for you to review."
        );
        let why = "Your scheduled work “Rain check” didn't finish. Hatchling tried it 4 times. Each time, the model's server turned its calls away because a limit on them was used up. The task may be too large for that limit, or something else may use it up first. A smaller task can help, or another time of day, or another model, which you can choose in Settings.";
        assert_eq!(told(false), format!("{why} It's kept for you to review."));
        assert_eq!(
            told(true),
            format!(
                "{why} It was set to run once, so it won't run again by itself. To have it run, ask the agent to put it on the schedule again. It's kept for you to review."
            )
        );
    }

    /// A failed delivery's reason is the owner's to read on a parked
    /// result: a fixed sentence, never the channel's error, which can carry
    /// an OS error's text.
    /// A failed scheduled run is told in the broker's words: the owner's
    /// task, why in plain words, and that it's kept; never the run's text.
    #[test]
    fn a_failed_run_is_told_in_the_brokers_words() {
        use hatchling_core::run_failure::RunFailure;
        let failed = |task: Option<&str>, started: bool, ending| FailureNotice {
            schedule_id: String::from("sch-1"),
            task: task.map(str::to_owned),
            started,
            ending,
            asked_in: None,
            lost_script: false,
            tries: None,
            last: false,
        };
        let model = failure_notice(
            &failed(
                Some("Check the disks"),
                true,
                Some(Ending::Exited(RunFailure::ModelUnavailable.code().into())),
            ),
            Some("qwen3.5:9b"),
            None,
        );
        assert!(
            model.starts_with("Your scheduled work “Check the disks” didn't finish. Hatchling couldn't get an answer from its model (qwen3.5:9b).")
                && model.ends_with("It's kept for you to review."),
            "{model}"
        );
        let anonymous = failure_notice(&failed(None, true, Some(Ending::TimedOut)), None, None);
        assert!(
            anonymous.starts_with("Scheduled work didn't finish. The agent took too long"),
            "{anonymous}"
        );
        // A run the pause stopped is named, and said to be the pause's.
        let paused = failure_notice(&failed(Some("t"), true, Some(Ending::Paused)), None, None);
        assert_eq!(
            paused,
            "Your scheduled work “t” didn't finish. You paused Hatchling, so it stopped this run. It's kept for you to review."
        );
        let kept_from = failure_notice(&failed(Some("t"), false, Some(Ending::Paused)), None, None);
        assert_eq!(
            kept_from,
            "Your scheduled work “t” didn't run: you paused Hatchling before it started. It's kept for you to review."
        );
        let unstarted = failure_notice(&failed(Some("t"), false, None), None, None);
        assert!(
            unstarted.contains("didn't run") && unstarted.contains("doctor"),
            "{unstarted}"
        );
        let long = "x".repeat(200);
        let quoted = failure_notice(&failed(Some(&long), true, None), None, None);
        assert!(
            quoted.contains(&format!("“{}…”", "x".repeat(80))),
            "{quoted}"
        );
        // A run the broker stopped at a usage limit is told as that limit.
        let reached = crate::usage::Held::Reached(crate::usage::Reached {
            span: crate::usage::Span::Day,
            unit: crate::usage::Unit::Tokens,
            spent: 5,
            limit: 5,
        });
        let limited = failure_notice(
            &failed(
                Some("t"),
                true,
                Some(Ending::Exited(RunFailure::ModelUnavailable.code().into())),
            ),
            Some("m"),
            Some(&reached),
        );
        assert_eq!(
            limited,
            format!(
                "Your scheduled work “t” didn't finish. {} It's kept for you to review.",
                reached.told()
            )
        );
        // Through the hub, in the chat's record.
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push(cleared.message().text.clone());
            }
            Ok(())
        }));
        HubDelivery::new(Some(&hub))
            .notify_failure("local", &failed(Some("Stretch"), true, None))
            .unwrap();
        let told = seen.lock().unwrap().first().cloned().unwrap_or_default();
        assert!(
            told.starts_with("Your scheduled work “Stretch” didn't finish."),
            "{told}"
        );
    }

    /// A run that waited for memory is told of in the chat, by the owner's
    /// own words for it, and in which way its wait ended (#1335).
    #[test]
    fn a_run_that_waited_for_memory_is_told_of() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push(cleared.message().text.clone());
            }
            Ok(())
        }));
        // On a page's channel too, it's said in the chat.
        let pages = [crate::feed_page::FEED_PAGE, crate::suggestions::IDEAS_PAGE];
        for (channel, task, still_low) in [
            ("local", Some("Stretch"), false),
            (pages[0], None, true),
            (pages[1], None, false),
        ] {
            let waited = WaitNotice {
                task: task.map(String::from),
                minutes: 25,
                still_low,
                asked_in: None,
            };
            HubDelivery::new(Some(&hub))
                .notify_waited(channel, &waited)
                .unwrap();
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "Your scheduled work “Stretch” waited 25 minutes for this computer to have more memory free, then started.",
                "Scheduled work waited 25 minutes for this computer to have more memory free. It still hasn't, so the work has started all the same and may be slow.",
                "Scheduled work waited 25 minutes for this computer to have more memory free, then started.",
            ]
        );
    }

    /// A spend limit is why a scheduled run failed only when its model
    /// charges: a run on a model of the owner's own failed for something
    /// else.
    #[test]
    fn a_spend_limit_is_told_only_for_a_model_that_charges() {
        use hatchling_core::run_failure::RunFailure;
        let usage =
            std::env::temp_dir().join(format!("hatchling-sched-spend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        crate::usage::set_limits(
            &usage,
            &hatchling_core::ui::UsageLimits {
                monthly_spend_micro_usd: Some(0),
                ..hatchling_core::ui::UsageLimits::default()
            },
        )
        .unwrap();
        let failure = FailureNotice {
            schedule_id: String::from("sch-1"),
            task: Some(String::from("t")),
            started: true,
            ending: Some(Ending::Exited(RunFailure::ModelUnavailable.code().into())),
            asked_in: None,
            lost_script: false,
            tries: None,
            last: false,
        };
        let told = |endpoint: &str| {
            let server = crate::model_choice::Server {
                endpoint: Some(endpoint.to_owned()),
                name: Some(String::from("gemma-of-their-own")),
                reasoning: hatchling_core::ModelReasoning::ProviderDefault,
                api: hatchling_core::ModelApi::ChatCompletions,
                context_window: None,
                other: false,
            };
            let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
            let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
            let sink_seen = std::sync::Arc::clone(&seen);
            let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
                if let Ok(mut seen) = sink_seen.lock() {
                    seen.push(cleared.message().text.clone());
                }
                Ok(())
            }));
            HubDelivery::new(Some(&hub))
                .on_server(&server)
                .with_usage(&usage)
                .notify_failure("local", &failure)
                .unwrap();
            seen.lock().unwrap().first().cloned().unwrap_or_default()
        };
        let limit =
            "You've set a monthly spend limit of $0, so Hatchling makes no paid model calls.";
        let (paid, local) = (
            told("https://api.openai.com/v1"),
            told("http://localhost:11434/v1"),
        );
        assert!(paid.contains(limit), "{paid}");
        assert!(
            local.starts_with("Your scheduled work “t” didn't finish."),
            "{local}"
        );
        assert!(
            local.contains("gemma-of-their-own"),
            "names its model: {local}"
        );
        assert!(!local.contains("spend limit"), "{local}");
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A failed run for a page is told once, in the chat: never as one of
    /// the page's posts, nor only in the log (#1345). What its run made
    /// still goes to the page.
    #[test]
    fn a_failed_run_for_a_page_is_told_in_the_chat() {
        let dir = std::env::temp_dir().join(format!("hatchling-page-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let feed = dir.join("feed.log");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push(cleared.message().text.clone());
            }
            Ok(())
        }));
        let delivery = HubDelivery::new(Some(&hub)).with_feed_page(&feed);
        let pages = [crate::feed_page::FEED_PAGE, crate::suggestions::IDEAS_PAGE];
        for (page, task) in pages.into_iter().zip(["What moved", "Look for ideas"]) {
            let failure = FailureNotice {
                schedule_id: String::from("sch-1"),
                task: Some(String::from(task)),
                started: true,
                ending: Some(Ending::TimedOut),
                asked_in: None,
                lost_script: false,
                tries: None,
                last: false,
            };
            let posts = crate::feed_page::list(&feed).len();
            delivery.notify_failure(page, &failure).unwrap();
            let told = std::mem::take(&mut *seen.lock().unwrap());
            assert!(
                matches!(&told[..], [one] if one.starts_with(&format!("Your scheduled work “{task}” didn't finish."))),
                "{page}: {told:?}"
            );
            assert_eq!(crate::feed_page::list(&feed).len(), posts, "{page}");
            delivery.deliver(page, "Two goals moved.").unwrap();
            assert!(seen.lock().unwrap().is_empty(), "{page}");
        }
        assert_eq!(crate::feed_page::list(&feed).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A run stopped for a secret is told in the chat whatever its channel,
    /// in fixed words: not its task, which could be where the secret came
    /// from, and not on a page the owner may not be reading.
    #[test]
    fn a_stopped_run_is_told_in_the_chat_without_its_task() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink_seen = std::sync::Arc::clone(&seen);
        let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
            if let Ok(mut seen) = sink_seen.lock() {
                seen.push(cleared.message().text.clone());
            }
            Ok(())
        }));
        let delivery = HubDelivery::new(Some(&hub));
        let stopped = FailureNotice {
            schedule_id: String::from("sch-1"),
            task: Some(String::from("Log in with hunter2-sesame")),
            started: true,
            ending: Some(Ending::Stopped(SentTo::Search)),
            asked_in: None,
            lost_script: false,
            tries: None,
            last: false,
        };
        // Another channel's other notices don't come here.
        for channel in ["local", "signal"] {
            delivery.notify_failure(channel, &stopped).unwrap();
        }
        let told = "Scheduled work didn't finish. Hatchling stopped this run: it tried to send a saved secret to a search service. It won't run again until you look: it's held, and kept for you to review.";
        assert_eq!(*seen.lock().unwrap(), [told, told]);
        // Of a chat deleted since, it names that chat first (WO-078).
        for (deleted, line) in [
            (None, ""),
            (Some("Taxes"), "Asked in a chat you deleted, “Taxes”.\n\n"),
        ] {
            seen.lock().unwrap().clear();
            let aside = FailureNotice {
                asked_in: Some(AskedIn {
                    chat_id: String::from("chat-1"),
                    deleted: deleted.map(str::to_owned),
                    apart: None,
                    back: None,
                }),
                ..stopped.clone()
            };
            delivery.notify_failure("local", &aside).unwrap();
            assert_eq!(*seen.lock().unwrap(), [format!("{line}{told}")]);
        }
        // How it ended survives the schedule store.
        let ending = Ending::Stopped(SentTo::Harness);
        let kept = serde_json::to_string(&ending).unwrap();
        assert_eq!(kept, r#"{"stopped":"harness"}"#);
        assert_eq!(serde_json::from_str::<Ending>(&kept).unwrap(), ending);
    }

    #[test]
    fn an_undelivered_outputs_reason_is_a_fixed_sentence() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::new(
            std::sync::Arc::new(Flags),
            std::sync::Arc::new(hatchling_channel::NoAudit),
            std::sync::Arc::new(hatchling_channel::NoOverrides),
            std::time::Duration::from_secs(2),
        ));
        let _ = hub.attach(Box::new(|_: &hatchling_channel::Cleared| {
            Err(hatchling_channel::Error::Backend(String::from(
                "broker session I/O failed: Broken pipe (os error 32)",
            )))
        }));
        assert_eq!(
            HubDelivery::new(Some(&hub)).deliver_verbatim("local", "Coffee."),
            Err(String::from(UNDELIVERED))
        );
        let alone = LocalHub::new(hatchling_channel::OutputGate::disabled());
        assert_eq!(
            HubDelivery::new(Some(&alone)).deliver_verbatim("local", "Coffee."),
            Err(String::from(NO_CLIENT))
        );
    }

    #[test]
    fn a_run_claims_one_followup_until_it_is_released() {
        let run = format!("run-claim-{}", std::process::id());
        assert!(claim_followup(&run));
        assert!(!claim_followup(&run), "one per run");
        assert!(
            claim_followup(&format!("{run}-other")),
            "per run, not global"
        );
        release_followup(&run);
        assert!(claim_followup(&run), "released when the run ends");
        release_followup(&run);
        release_followup(&format!("{run}-other"));
    }

    /// A config with only `channels` and (or not) the ingress set.
    fn channel_config(channels: &[&str], ingress: bool) -> Config {
        let vault_root = PathBuf::from("/nonexistent/hatchling-vault");
        Config {
            socket: "/tmp/hatchling-test-schedule-ops.sock".parse().unwrap(),
            agent_uid: hatchling_core::PeerUid::from_kernel(1000),
            socket_mode: 0o600,
            max_connections: 1,
            scheduler: crate::SchedulerConfig::disabled(),
            log_level: hatchling_core::LogLevel::Error,
            vault: crate::VaultConfig {
                key_file: crate::VaultConfig::default_key_file(&vault_root),
                root: vault_root,
            },
            egress: crate::EgressConfig {
                allowlist: crate::EgressAllowlist::default(),
                grants: Vec::new(),
            },
            channels: channels.iter().map(|c| (*c).to_owned()).collect(),
            channel_accounts: Vec::new(),
            channel_ingress: ingress.then(|| "/tmp/hatchling-test-ingress.sock".parse().unwrap()),
            skills: crate::SkillConfig::disabled(),
            memory: crate::MemoryConfig {
                root: PathBuf::new(),
                grants: Vec::new(),
                own: None,
            },
            artifacts: crate::ArtifactConfig::disabled(),
            spaces: crate::SpaceConfig::disabled(),
            web: crate::WebConfig::off(),
            goals: crate::GoalsConfig::disabled(),
        }
    }

    #[test]
    fn a_summary_shows_a_schedule_without_its_task_and_no_scheduler_lists_nothing() {
        let schedule = Schedule {
            id: String::from("sch-1"),
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("UTC"),
            },
            task: String::from("the task text"),
            grants: vec![ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            }],
            channel: String::from("local"),
            next_due: 42,
            depth: 0,
            space: None,
            feed: None,
            creator: Creator::Agent,
            task_shown: false,
            from_outside: false,
            keeps_running: false,
            asked_by: None,
            asked_in: None,
            script: None,
            ledger: hatchling_scheduler::Ledger::default(),
        };
        let shown = summary(&schedule);
        assert_eq!(
            shown,
            ScheduleSummary {
                id: String::from("sch-1"),
                kind: ScheduleKind::Task,
                when: schedule.when.clone(),
                channel: String::from("local"),
                grants: schedule.grants.clone(),
                grants_not_shown: 0,
                next_due: 42,
                held: None,
                task: None,
                keeps_running: false,
                script: None,
            }
        );
        assert!(!serde_json::to_string(&shown).unwrap().contains("task text"));
        // The owner's own words are shown back to them.
        let owners = Schedule {
            creator: Creator::Owner,
            task_shown: true,
            keeps_running: false,
            ..schedule.clone()
        };
        assert_eq!(summary(&owners).task.as_deref(), Some("the task text"));
        // One stored before this was recorded may be a cell's: not shown.
        let mut stored = serde_json::to_value(&owners).unwrap();
        stored.as_object_mut().unwrap().remove("task_shown");
        let older: Schedule = serde_json::from_value(stored).unwrap();
        assert_eq!(summary(&older).task, None);
        let feed = Schedule {
            feed: Some(FeedSpec {
                goals: None,
                tracking: true,
                tracking_source: None,
                memory_tags: Vec::new(),
                lookback_hours: 24,
                max_items: 20,
            }),
            ..schedule
        };
        assert_eq!(summary(&feed).kind, ScheduleKind::Feed);
        // A schedule stored before creators were recorded is the owner's.
        let mut stored = serde_json::to_value(&feed).unwrap();
        stored.as_object_mut().unwrap().remove("creator");
        let old: Schedule = serde_json::from_value(stored).unwrap();
        assert_eq!(old.creator, Creator::Owner);
        let key = MasterKey::generate().unwrap();
        assert_eq!(
            list_schedules(
                &channel_config(&["local"], false),
                &key,
                &BTreeSet::new(),
                None,
                Creator::Agent
            ),
            ScheduleResult::Denied
        );
    }

    #[test]
    fn a_list_page_holds_what_its_budget_allows_and_says_where_to_resume() {
        let shown = |id: &str| ScheduleSummary {
            id: id.to_owned(),
            kind: ScheduleKind::Task,
            when: ScheduleSpec::Cron {
                expr: String::from("0 * * * *"),
                tz: String::from("UTC"),
            },
            channel: String::from("local"),
            grants: Vec::new(),
            grants_not_shown: 0,
            next_due: 0,
            held: None,
            task: None,
            keeps_running: false,
            script: None,
        };
        let cost = |summary: &ScheduleSummary| {
            hatchling_memory::reply_encoded_len(serde_json::to_string(summary).unwrap().as_bytes())
                .unwrap()
                + 1
        };
        let both = vec![shown("a"), shown("b")];
        let whole = cost(&shown("a")) + cost(&shown("b"));
        assert_eq!(
            page_of(both.clone(), whole),
            ScheduleResult::Listed {
                schedules: both.clone(),
                next: None
            }
        );
        assert_eq!(
            page_of(both, whole - 1),
            ScheduleResult::Listed {
                schedules: vec![shown("a")],
                next: Some(String::from("a"))
            }
        );
        assert_eq!(
            page_of(Vec::new(), 0),
            ScheduleResult::Listed {
                schedules: Vec::new(),
                next: None
            }
        );
    }

    #[test]
    fn only_the_local_channel_with_an_ingress_is_authenticated() {
        let local = BTreeSet::from([String::from("local")]);
        assert_eq!(
            authenticated_channels(&channel_config(&["local"], true)),
            local
        );
        assert_eq!(
            authenticated_channels(&channel_config(&["local", "mail"], true)),
            local,
            "no other channel has an authenticated ingress"
        );
        assert!(authenticated_channels(&channel_config(&["local"], false)).is_empty());
        assert!(authenticated_channels(&channel_config(&["mail"], true)).is_empty());
    }

    #[test]
    fn a_schedule_is_created_as_its_callers_and_cancelled_only_by_who_reaches_it() {
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-schedule-creator-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let mut config = channel_config(&["local"], false);
        config.scheduler.root.clone_from(&root);
        let when = ScheduleSpec::Cron {
            expr: String::from("0 8 * * *"),
            tz: String::from("UTC"),
        };
        let grants = [ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let now = Timestamp::now();
        let create = |creator| {
            let result = create_schedule(&config, &key, &when, "t", &grants, "local", now, creator);
            if let ScheduleResult::Created { id } = result {
                id
            } else {
                format!("not created: {result:?}")
            }
        };
        let owners = create(Creator::Owner);
        let agents = create(Creator::Agent);
        let store = SealedScheduleStore::new(&root, &key);
        let loaded = store.load().unwrap();
        for schedule in &loaded {
            assert_eq!(
                schedule.task_shown,
                schedule.creator == Creator::Owner,
                "{:?}",
                schedule.creator
            );
        }
        let creators: Vec<(String, Creator)> = loaded
            .into_iter()
            .map(|schedule| (schedule.id, schedule.creator))
            .collect();
        assert!(
            creators.contains(&(owners.clone(), Creator::Owner)),
            "{creators:?}"
        );
        assert!(
            creators.contains(&(agents.clone(), Creator::Agent)),
            "{creators:?}"
        );
        // The agent can't cancel the owner's, nor an id that doesn't exist.
        assert!(!store.cancel(&owners, Creator::Agent).unwrap());
        assert!(!store.cancel("sch-none", Creator::Owner).unwrap());
        assert_eq!(store.load().unwrap().len(), 2);
        // It cancels its own, once; the owner cancels any.
        assert!(store.cancel(&agents, Creator::Agent).unwrap());
        assert!(!store.cancel(&agents, Creator::Agent).unwrap());
        assert!(store.cancel(&owners, Creator::Owner).unwrap());
        assert!(store.load().unwrap().is_empty());
        assert!(store.parked().unwrap().is_empty(), "no answer waited");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner removes a schedule whose record can't be read, or is gone,
    /// and the rest fire again; an agent can't, and a record that can't be
    /// reached is left (#1293).
    #[test]
    fn the_owner_removes_a_schedule_whose_record_cannot_be_read() {
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-cancel-damaged-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let mut config = channel_config(&["local"], false);
        config.scheduler.root.clone_from(&root);
        let when = ScheduleSpec::Cron {
            expr: String::from("0 8 * * *"),
            tz: String::from("UTC"),
        };
        let grants = [ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let create = || {
            let now = Timestamp::now();
            let by = Creator::Agent;
            let made = create_schedule(&config, &key, &when, "t", &grants, "local", now, by);
            let ScheduleResult::Created { id } = made else {
                unreachable!("created: {made:?}");
            };
            id
        };
        let [whole, spoiled, gone, blocked] = [create(), create(), create(), create()];
        let store = SealedScheduleStore::new(&root, &key);
        spoil_record(&root, &spoiled);
        for id in [&spoiled, &gone] {
            let _ = std::fs::remove_file(root.join(entry_name(&gone)));
            // The log's words are the command that removes it.
            let said = store.load().unwrap_err().to_string();
            let remove = format!("`hatchling-broker schedule remove {id}`");
            assert!(said.contains(&remove), "{said}");
            store.cancel(id, Creator::Agent).unwrap_err();
            assert!(store.cancel(id, Creator::Owner).unwrap(), "{id}");
            assert!(!store.cancel(id, Creator::Owner).unwrap(), "{id}");
        }
        assert!(!root.join(entry_name(&spoiled)).exists());
        let left: Vec<String> = store.load().unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(left, [whole, blocked.clone()]);
        // Not its record's own fault, so it may be whole yet.
        block_record(&root, &blocked);
        store.cancel(&blocked, Creator::Owner).unwrap_err();
        assert_eq!(
            store.waiting().unwrap_err().to_string(),
            store.load().unwrap_err().to_string()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Cancelling a schedule whose answer still waits to be delivered, as
    /// one does while Hatchling is paused, keeps the answer for the owner.
    /// With no room to keep it, the schedule is cancelled all the same
    /// (#1267).
    #[test]
    fn cancelling_keeps_an_answer_that_still_waits() {
        use hatchling_scheduler::{Occurrence, Outcome};
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-cancel-waiting-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let mut config = channel_config(&["local"], false);
        config.scheduler.root.clone_from(&root);
        let when = ScheduleSpec::Cron {
            expr: String::from("0 8 * * *"),
            tz: String::from("UTC"),
        };
        let grants = [ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let store = SealedScheduleStore::new(&root, &key);
        let now = Timestamp::now();
        let cancelled = |outcome: Outcome| {
            let made = create_schedule(
                &config,
                &key,
                &when,
                "t",
                &grants,
                "local",
                now,
                Creator::Owner,
            );
            let ScheduleResult::Created { id } = made else {
                unreachable!("created: {made:?}");
            };
            let vault = store.vault().unwrap();
            let mut stored = SealedScheduleStore::latest(&vault, &id).unwrap().unwrap();
            stored.ledger.occurrence = Some(Occurrence {
                due: 7,
                missed: false,
                state: OccurrenceState::Finished { outcome },
            });
            write_json(&vault, &entry_name(&id), &stored).unwrap();
            assert!(store.cancel(&id, Creator::Owner).unwrap());
            assert!(store.load().unwrap().is_empty());
            id
        };
        let answer = || Outcome::Output {
            text: String::from("the answer"),
            run: None,
        };
        let id = cancelled(answer());
        assert_eq!(
            store.parked().unwrap(),
            [Parked {
                schedule_id: id,
                channel: String::from("local"),
                text: String::from("the answer"),
                due: 7,
                reason: String::from(CANCELLED_WAITING),
            }]
        );
        cancelled(Outcome::NotStarted {
            reason: String::from("no"),
        });
        assert_eq!(store.parked().unwrap().len(), 1, "that was no answer");
        // Full: the index names as many as are kept.
        let names: Vec<String> = (0..MAX_PARKED).map(|n| format!("parked-{n}")).collect();
        write_json(&store.vault().unwrap(), PARKED_INDEX, &names).unwrap();
        cancelled(answer());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hook_store_is_bounded_and_kept_apart_from_schedules() {
        let root =
            std::env::temp_dir().join(format!("hatchling-test-hook-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&root, &key);
        let hook = |n: usize| Hook {
            id: format!("{HOOK_ID_PREFIX}{n}"),
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("t"),
            grants: Vec::new(),
            channel: String::from("local"),
            held: false,
        };
        for n in 0..MAX_HOOKS {
            assert!(store.insert_hook(&hook(n)).unwrap(), "{n}");
        }
        assert!(!store.insert_hook(&hook(MAX_HOOKS)).unwrap(), "full");
        assert_eq!(store.hooks().unwrap().len(), MAX_HOOKS);
        assert!(store.remove_hook(&hook(0).id).unwrap());
        assert!(!store.remove_hook(&hook(0).id).unwrap());
        assert!(store.insert_hook(&hook(MAX_HOOKS)).unwrap(), "room again");
        assert_eq!(store.hooks().unwrap().len(), MAX_HOOKS);
        // Hooks and schedules are kept apart.
        assert!(store.load().unwrap().is_empty());
        assert!(!store.remove(&hook(1).id).unwrap());
        assert_eq!(store.hooks().unwrap().len(), MAX_HOOKS);
        assert_eq!(hook_entry_name("hk-1"), "hook-hk-1");
        assert!(secret_name(&hook_entry_name("hk-1")).is_ok());
        assert_eq!((MAX_HOOKS, HOOK_ID_PREFIX), (64, "hk-"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parked_text_is_bounded_at_a_char_boundary_and_marked() {
        let short = "x".repeat(MAX_PARKED_TEXT_BYTES);
        assert_eq!(bounded(&short), short);
        let long = "é".repeat(MAX_PARKED_TEXT_BYTES);
        let cut = bounded(&long);
        assert!(
            cut.ends_with(&format!("[cut at {MAX_PARKED_TEXT_BYTES} bytes]")),
            "{cut}"
        );
        let kept = cut.split('…').next().unwrap_or_default();
        assert_eq!(
            kept.len(),
            MAX_PARKED_TEXT_BYTES,
            "é is 2 bytes: an even cut"
        );
        let odd = format!("x{}", "é".repeat(MAX_PARKED_TEXT_BYTES));
        let kept_odd = bounded(&odd);
        let kept_odd = kept_odd.split('…').next().unwrap_or_default();
        assert_eq!(
            kept_odd.len(),
            MAX_PARKED_TEXT_BYTES - 1,
            "backs off to a boundary"
        );
        assert_eq!(
            (MAX_SCHEDULES, MAX_PARKED, MAX_PARKED_TEXT_BYTES),
            (64, 64, 16 * 1024)
        );
    }

    #[test]
    fn an_entry_at_the_vault_bound_is_stored_and_one_byte_over_is_refused() {
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-schedule-entry-bound-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let vault = SealedVault::open_in(&root, &key, hatchling_vault::Store::SCHEDULES).unwrap();
        // A JSON string is its text plus two quotes.
        let at_bound = "x".repeat(MAX_SECRET_BYTES - 2);
        assert!(write_json(&vault, "probe", &at_bound).is_ok());
        let read: Option<String> = read_json(&vault, "probe").unwrap();
        assert_eq!(read.map(|s| s.len()), Some(MAX_SECRET_BYTES - 2));
        let over = "x".repeat(MAX_SECRET_BYTES - 1);
        let error = write_json(&vault, "probe", &over).unwrap_err();
        assert!(
            matches!(&error, Error::ScheduleStore { reason } if reason.contains("over the bound")),
            "{error:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A damaged entry's error says which and where, never what it holds.
    #[test]
    fn a_damaged_entrys_error_says_nothing_it_holds() {
        let scratch = crate::api_auth::tests::scratch("schedules-damaged");
        let key = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&scratch.0, &key);
        let vault = store.vault().unwrap();
        let name = entry_name("sch-ab12");
        vault
            .store(
                &secret_name(&name).unwrap(),
                &crate::error::marked::record(),
            )
            .unwrap();
        let error = read_json::<Schedule>(&vault, &name).unwrap_err();
        crate::error::marked::is_unsaid_in(&error.to_string(), "schedule-sch-ab12");
    }

    #[test]
    fn entry_names_are_vault_names() {
        assert_eq!(entry_name("sch-ab12"), "schedule-sch-ab12");
        assert!(secret_name(&entry_name("sch-ab12")).is_ok());
        assert!(secret_name(&entry_name("../etc")).is_err());
        assert!(secret_name("parked-3").is_ok());
    }

    #[test]
    fn the_store_seals_under_its_own_label() {
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-schedules-label-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        let name: SecretName = "probe".parse().unwrap();
        let secret = Secret::new(b"p".to_vec()).unwrap();
        SealedScheduleStore::new(&root, &key)
            .vault()
            .unwrap()
            .store(&name, &secret)
            .unwrap();
        let own = SealedVault::open_in(&root, &key, hatchling_vault::Store::SCHEDULES)
            .unwrap()
            .fetch(&name);
        let secrets = SealedVault::open(&root, &key).and_then(|vault| vault.fetch(&name));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(own.unwrap().as_bytes(), b"p");
        assert!(secrets.is_err(), "opened under the secrets label");
    }

    /// A run's follow-up is stored once; a store that fails releases the
    /// run's claim, so the follow-up can be asked for again.
    #[test]
    fn request_followup_stores_once_and_a_failed_store_releases_the_claim() {
        let root =
            std::env::temp_dir().join(format!("hatchling-followup-direct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let master = MasterKey::generate().unwrap();
        let send = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let scope = FollowupScope {
            root: root.clone(),
            run: format!("run-followup-direct-{}", std::process::id()),
            grants: send.clone(),
            channel: String::from("local"),
            depth: 0,
            ask: String::new(),
        };
        let now = Timestamp::now();
        let unheld = hatchling_vault::StoreKeys::unwrap(&master, &[]).unwrap();
        let failed = request_followup((&scope, None), &unheld, "check again", 60, &send, now);
        let created = request_followup((&scope, None), &master, "check again", 60, &send, now);
        let taken = request_followup((&scope, None), &master, "check again", 60, &send, now);
        release_followup(&scope.run);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            matches!(failed, ScheduleResult::ScheduleError),
            "a store that fails stores none"
        );
        assert!(
            matches!(created, ScheduleResult::Created { .. }),
            "asked for again, it's stored"
        );
        assert!(
            matches!(
                taken,
                ScheduleResult::Refused {
                    reason: ScheduleRefusal::FollowupTaken
                }
            ),
            "a second one is refused"
        );
    }

    /// The sealed store claims a due fire once and refuses a stale claim,
    /// moves the claimed fire through its states, keeps a parked result
    /// unless it is full (and then drops nothing), lets an exhausted
    /// one-shot go once its fire is resolved, and reports an index entry
    /// whose record is missing (WO-025).
    #[test]
    fn the_sealed_store_claims_records_and_resolves_fires() {
        let root = std::env::temp_dir().join(format!("hatchling-claims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let once = |id: &str| {
            validate(
                id.to_owned(),
                ScheduleSpec::Once {
                    at: String::from("2026-10-01T09:00"),
                    tz: String::from("UTC"),
                },
                String::from("tidy the inbox"),
                vec![send.clone()],
                String::from("local"),
                &BTreeSet::from([send.clone()]),
                Timestamp::from_second(1_790_000_000).unwrap(),
            )
            .unwrap()
        };
        let created = once("sch-once");
        let due = created.next_due;
        assert!(store.insert(&created).unwrap());
        assert_eq!(
            store.claim_due("sch-once", 1, due, None, false).unwrap(),
            Claim::NotDue,
            "a claim from a stale read"
        );
        assert_eq!(
            store.claim_due("sch-once", 0, due, None, false).unwrap(),
            Claim::Claimed
        );
        assert_eq!(
            store.claim_due("sch-once", 1, due, None, false).unwrap(),
            Claim::NotDue,
            "claimed once"
        );
        let stored = store.load().unwrap().into_iter().next().unwrap();
        assert!(stored.ledger.exhausted);
        assert_eq!(stored.due(), None);
        assert!(
            store
                .record("sch-once", due, OccurrenceState::Running)
                .unwrap()
        );
        assert!(
            !store
                .record("sch-once", due + 1, OccurrenceState::Running)
                .unwrap(),
            "not its fire"
        );
        let parked = |n: usize| Parked {
            schedule_id: format!("sch-{n}"),
            channel: String::from("local"),
            text: String::from("kept"),
            due: 0,
            reason: String::from("a test"),
        };
        for n in 0..MAX_PARKED {
            store.park(&parked(n)).unwrap();
        }
        assert!(store.park(&parked(MAX_PARKED)).is_err(), "full");
        // One kept already isn't kept again, so there's room for it.
        let mut again = parked(3);
        again.reason = String::from("said another way");
        store.park(&again).unwrap();
        // The same schedule's next fire, or another text, is another.
        for other in [
            Parked {
                due: 1,
                ..parked(3)
            },
            Parked {
                text: String::from("another"),
                ..parked(3)
            },
        ] {
            assert!(store.park(&other).is_err(), "{other:?}");
        }
        let kept = store.parked().unwrap();
        assert_eq!(kept.len(), MAX_PARKED);
        assert_eq!(
            kept.first().map(|parked| parked.schedule_id.as_str()),
            Some("sch-0")
        );
        // A fire whose result can't be parked stays, with the schedule.
        assert!(store.resolve("sch-once", due, Some(&parked(99))).is_err());
        assert_eq!(store.load().unwrap().len(), 1);
        // Delivered: the exhausted one-shot goes with its fire.
        assert!(store.resolve("sch-once", due, None).unwrap());
        assert!(store.load().unwrap().is_empty());
        // An index entry whose record is gone is an error, not a schedule
        // that quietly stopped existing.
        assert!(store.insert(&once("sch-lost")).unwrap());
        SealedVault::open_in(&root, &master, hatchling_vault::Store::SCHEDULES)
            .unwrap()
            .remove(&secret_name(&entry_name("sch-lost")).unwrap())
            .unwrap();
        let lost = store.load();
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(lost, Err(Error::ScheduleStore { .. })));
    }

    /// A result whose fire can't be resolved is kept once, however often
    /// that's tried again (#1350), one cut at its bound too; and each try
    /// writes the index again, as the last may not have reached the disk.
    /// One that can't be read isn't known to be it, so it's kept again.
    #[test]
    fn a_result_tried_again_is_kept_once() {
        use hatchling_vault::fault::{Step, fail_next, fail_nth};
        let root = std::env::temp_dir().join(format!("hatchling-kept-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let once = validate(
            String::from("sch-once"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(1_790_000_000).unwrap(),
        )
        .unwrap();
        assert!(store.insert(&once).unwrap());
        assert_eq!(
            store
                .claim_due("sch-once", 0, once.next_due, None, false)
                .unwrap(),
            Claim::Claimed
        );
        let parked = Parked {
            schedule_id: String::from("sch-once"),
            channel: String::from("local"),
            text: "x".repeat(MAX_PARKED_TEXT_BYTES + 1),
            due: once.next_due,
            reason: String::from("a test"),
        };
        let resolve = || store.resolve("sch-once", once.next_due, Some(&parked));
        // The result, the index, then the fire: the third write fails.
        fail_nth(Step::TempWrite, 2);
        assert!(resolve().is_err());
        for _ in 0..3 {
            fail_nth(Step::TempWrite, 1);
            assert!(resolve().is_err());
        }
        assert_eq!(store.parked().unwrap().len(), 1);
        fail_next(Step::DirSync);
        assert!(store.park(&parked).is_err(), "it isn't known to be kept");
        assert!(resolve().unwrap());
        assert_eq!(store.parked().unwrap().len(), 1);
        assert!(store.load().unwrap().is_empty());

        let vault =
            SealedVault::open_in(&root, &master, hatchling_vault::Store::SCHEDULES).unwrap();
        vault
            .store(
                &secret_name("parked-0").unwrap(),
                &Secret::new(b"not a result".to_vec()).unwrap(),
            )
            .unwrap();
        store.park(&parked).unwrap();
        let index: Option<Vec<String>> = read_json(&vault, PARKED_INDEX).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(index.unwrap(), ["parked-0", "parked-1"]);
    }

    /// The sealed store's parts, called directly (WO-025): a skip moves a
    /// fresh record's cadence on and refuses a stale one; the latest
    /// record is read under the index; a change to a fire that isn't the
    /// record's does nothing; a parked result is kept; a schedule is
    /// dropped once; a missing record says so.
    #[test]
    fn the_sealed_stores_parts_called_directly() {
        let root = std::env::temp_dir().join(format!("hatchling-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let cadence = validate(
            String::from("sch-cadence"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(1_790_000_000).unwrap(),
        )
        .unwrap();
        let due = cadence.next_due;
        assert!(store.insert(&cadence).unwrap());
        assert!(
            store
                .skip_due("sch-cadence", 0, due, Some(due + 60))
                .unwrap()
        );
        assert!(
            !store.skip_due("sch-cadence", 0, due, None).unwrap(),
            "stale"
        );
        let vault =
            SealedVault::open_in(&root, &master, hatchling_vault::Store::SCHEDULES).unwrap();
        let latest = SealedScheduleStore::latest(&vault, "sch-cadence")
            .unwrap()
            .unwrap();
        assert_eq!(latest.next_due, due + 60);
        assert!(
            SealedScheduleStore::latest(&vault, "sch-none")
                .unwrap()
                .is_none()
        );
        let unchanged = SealedScheduleStore::change_fire(&vault, "sch-cadence", 1, |_| {});
        assert!(unchanged.unwrap().is_none(), "no such fire");
        let parked = Parked {
            schedule_id: String::from("sch-cadence"),
            channel: String::from("local"),
            text: String::from("kept"),
            due,
            reason: String::from("a test"),
        };
        SealedScheduleStore::keep_parked(&vault, &parked).unwrap();
        assert_eq!(store.parked().unwrap(), [parked]);
        assert!(store.drop_schedule(&vault, "sch-cadence").unwrap());
        assert!(!store.drop_schedule(&vault, "sch-cadence").unwrap());
        let _ = std::fs::remove_dir_all(&root);
        assert!(missing("sch-x").to_string().contains("record is missing"));
    }

    /// The hooks on hold are listed for the owner alone, each by its id and
    /// its event, never its task; one that isn't on hold isn't. A page says
    /// where the next begins (#1293).
    #[test]
    fn the_owner_lists_the_hooks_on_hold() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("owner-hooks");
        config.scheduler.root = dir.0.join("schedules");
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let list = |after: Option<&str>, caller: Creator| {
            let after = after.map(str::to_owned);
            let op = ScheduleOp::ListHeldHooks { after };
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        let local = HookSource::ChannelMessage {
            channel: String::from("local"),
        };
        for id in ["hk-c", "hk-a", "hk-b"] {
            let hook = Hook {
                id: id.to_owned(),
                source: local.clone(),
                task: String::from("the task text"),
                grants: Vec::new(),
                channel: String::from("local"),
                held: false,
            };
            assert!(store.insert_hook(&hook).unwrap());
        }
        let page = |ids: &[&str], next: Option<&str>| ScheduleResult::HeldHooks {
            hooks: ids
                .iter()
                .map(|id| HeldHook {
                    id: (*id).to_owned(),
                    source: local.clone(),
                })
                .collect(),
            next: next.map(str::to_owned),
        };
        assert_eq!(list(None, Creator::Owner), page(&[], None));
        assert!(store.hold_hook("hk-c").unwrap());
        assert!(store.hold_hook("hk-a").unwrap());
        assert_eq!(list(None, Creator::Owner), page(&["hk-a", "hk-c"], None));
        assert_eq!(list(Some("hk-a"), Creator::Owner), page(&["hk-c"], None));
        assert_eq!(list(None, Creator::Agent), ScheduleResult::Denied);
        let other = MasterKey::generate().unwrap();
        let op = ScheduleOp::ListHeldHooks { after: None };
        assert_eq!(
            handle_schedule_op(&config, &other, &op, now, Creator::Owner),
            ScheduleResult::ScheduleError,
            "a store that doesn't open"
        );

        let ScheduleResult::HeldHooks { hooks, .. } = list(None, Creator::Owner) else {
            unreachable!("listed above");
        };
        let one = serde_json::to_string(hooks.first().unwrap()).unwrap();
        let cost = hatchling_memory::reply_encoded_len(one.as_bytes()).unwrap() + 1;
        assert_eq!(
            hooks_page_of(hooks.clone(), 2 * cost),
            page(&["hk-a", "hk-c"], None)
        );
        assert_eq!(
            hooks_page_of(hooks, 2 * cost - 1),
            page(&["hk-a"], Some("hk-a"))
        );
        // One that can't be read hides none that can, and isn't left unsaid:
        // the last page says there's more, and that can't be read.
        std::fs::write(
            config.scheduler.root.join(hook_entry_name("hk-b")),
            "never sealed",
        )
        .unwrap();
        assert_eq!(
            list(None, Creator::Owner),
            page(&["hk-a", "hk-c"], Some("hk-c"))
        );
        assert_eq!(
            list(Some("hk-c"), Creator::Owner),
            ScheduleResult::ScheduleError
        );
        std::fs::write(config.scheduler.root.join(HOOK_INDEX), "never sealed").unwrap();
        assert_eq!(list(None, Creator::Owner), ScheduleResult::ScheduleError);
    }

    /// Hooks that can't be read keep the owner from letting go of no
    /// schedule on hold: its id says which it is (#1293).
    #[test]
    fn a_damaged_list_of_hooks_keeps_no_schedule_on_hold() {
        let (config, _dir, master) = claimed_then_died("hooks-spoiled");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let _ = store.hold_in_flight(None).unwrap();
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let resolve = |id: &str| {
            let op = ScheduleOp::Resolve { id: id.to_owned() };
            handle_schedule_op(&config, &master, &op, now, Creator::Owner)
        };
        std::fs::write(config.scheduler.root.join(HOOK_INDEX), "never sealed").unwrap();
        assert_eq!(resolve("sch-a"), ScheduleResult::Resolved);
        assert_eq!(resolve("sch-a"), ScheduleResult::NotFound, "let go");
        assert_eq!(resolve("hk-a"), ScheduleResult::ScheduleError);
    }

    /// A schedule's damaged record keeps the schedules from being listed, and
    /// no hook on hold from being listed or let go (#1293).
    #[test]
    fn a_damaged_schedule_hides_no_hook_on_hold() {
        let (config, _dir, master) = claimed_then_died("hook-beside");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let hook = Hook {
            id: String::from("hk-a"),
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("the task text"),
            grants: Vec::new(),
            channel: String::from("local"),
            held: true,
        };
        assert!(store.insert_hook(&hook).unwrap());
        let _whole = spoil_record(&config.scheduler.root, "sch-a");
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let ask = |op: &ScheduleOp| handle_schedule_op(&config, &master, op, now, Creator::Owner);
        assert_eq!(
            ask(&ScheduleOp::List { after: None }),
            ScheduleResult::ScheduleError
        );
        let hooks = ScheduleOp::ListHeldHooks { after: None };
        let ScheduleResult::HeldHooks { hooks: listed, .. } = ask(&hooks) else {
            unreachable!("they read");
        };
        assert_eq!(listed.len(), 1);
        let id = String::from("hk-a");
        assert_eq!(ask(&ScheduleOp::Resolve { id }), ScheduleResult::Resolved);
        assert_eq!(
            ask(&hooks),
            ScheduleResult::HeldHooks {
                hooks: Vec::new(),
                next: None
            }
        );
    }

    /// A scheduler config in a scratch directory with two hourly schedules,
    /// `sch-a` and `sch-b`, whose fires were claimed by a broker that then
    /// died: the config, its key, and the directory to keep alive.
    fn claimed_then_died(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch(name);
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let hourly = |id: &str| {
            let mut schedule = validate(
                id.to_owned(),
                ScheduleSpec::Cron {
                    expr: String::from("0 * * * *"),
                    tz: String::from("UTC"),
                },
                String::from("tidy the inbox"),
                vec![send.clone()],
                String::from("local"),
                &BTreeSet::from([send.clone()]),
                Timestamp::from_second(1_790_000_000).unwrap(),
            )
            .unwrap();
            schedule.next_due = 1_790_002_800;
            schedule
        };
        for id in ["sch-a", "sch-b"] {
            assert!(store.insert(&hourly(id)).unwrap());
            assert_eq!(
                store
                    .claim_due(id, 0, 1_790_002_800, Some(1_790_006_400), false)
                    .unwrap(),
                Claim::Claimed
            );
        }
        (config, dir, master)
    }

    /// A schedule whose record is missing or damaged keeps neither a hold
    /// nor a resume from the others, and is said. The store still doesn't
    /// load with one in it (WO-025), so none of them quietly stops existing.
    #[test]
    fn a_damaged_record_holds_nothing_else_back() {
        let (config, _dir, master) = claimed_then_died("damaged");
        let scheduler = &config.scheduler;
        let store = SealedScheduleStore::new(&scheduler.root, &master);
        let like = store.load().unwrap().into_iter().next().unwrap();
        let spoiled = [
            "sch-words",
            "sch-plain",
            "sch-cut",
            "sch-changed",
            "sch-gone",
        ];
        for id in spoiled {
            let mut schedule = like.clone();
            schedule.id = id.to_owned();
            schedule.asked_by = Some(String::from("run-damaged"));
            assert!(store.insert(&schedule).unwrap());
        }
        let vault = store.vault().unwrap();
        write_json(&vault, &entry_name("sch-words"), &"not a schedule").unwrap();
        let file = |id: &str| scheduler.root.join(entry_name(id));
        std::fs::write(file("sch-plain"), "never sealed").unwrap();
        let whole = std::fs::read(file("sch-cut")).unwrap();
        std::fs::write(file("sch-cut"), whole.get(..12).unwrap()).unwrap();
        let mut changed = std::fs::read(file("sch-changed")).unwrap();
        *changed.last_mut().unwrap() ^= 1;
        std::fs::write(file("sch-changed"), changed).unwrap();
        std::fs::remove_file(file("sch-gone")).unwrap();

        assert!(store.load().is_err());
        let logged = crate::test_log::captured(|| {
            assert_eq!(store.hold_in_flight(None).unwrap().held, ["sch-a", "sch-b"]);
        });
        for id in spoiled {
            assert!(logged.contains(id), "{id} isn't said: {logged}");
        }
        assert!(store.hold_asked_by("run-damaged").unwrap().is_empty());
        // One the disk can't read may be any of them: that's an error.
        std::fs::create_dir(file("sch-gone")).unwrap();
        assert!(store.hold_asked_by("run-damaged").is_err());
        std::fs::remove_dir(file("sch-gone")).unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let by = hatchling_core::ui::PausedBy::Owner;
        crate::pause_ops::pause(scheduler, &master, at(1_790_010_000), by).unwrap();
        crate::pause_ops::resume(scheduler, &master, at(1_790_020_000)).unwrap();
        assert!(!crate::pause_ops::held(scheduler, &master), "resumed");
        // Under another key nothing can be read: that's the store's.
        let other = MasterKey::generate().unwrap();
        let unread = SealedScheduleStore::new(&scheduler.root, &other);
        assert!(unread.hold_asked_by("run-damaged").is_err());
    }

    /// A run's end is kept between ticks, so a broker that restarts before
    /// the next finds nothing in flight to hold (#1281).
    #[test]
    fn a_run_that_ends_between_ticks_is_kept_before_a_restart() {
        /// A run that ends when it's told to.
        struct Told<'a>(&'a std::cell::Cell<bool>);
        impl hatchling_scheduler::Run for Told<'_> {
            fn poll(&mut self) -> Option<Result<String, String>> {
                self.0.get().then(|| Ok(String::from("stretch")))
            }
        }
        struct Starts<'a>(&'a std::cell::Cell<bool>);
        impl<'a> Launcher for Starts<'a> {
            type Run = Told<'a>;
            fn launch(&self, _: hatchling_scheduler::RunRequest) -> Result<Told<'a>, String> {
                Ok(Told(self.0))
            }
        }
        let (mut config, _dir, master) = claimed_then_died("between-ticks");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        for id in ["sch-a", "sch-b"] {
            let _ = store.hold_in_flight(None).unwrap();
            assert!(store.mark_resolved(id).unwrap());
        }
        assert!(store.remove("sch-b").unwrap());
        let due = store.load().unwrap().first().unwrap().next_due;
        let now = Timestamp::from_second(due).unwrap();
        let ended = std::cell::Cell::new(false);
        let launcher = Starts(&ended);
        let mut dispatcher = Dispatcher::default();
        // With little memory free, it waits (#1335).
        let memory = std::mem::replace(&mut config.scheduler.memory, || Some((99, 1000)));
        let low = dispatch_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
        assert_eq!((low.waiting.len(), low.launched.len()), (1, 0), "{low:?}");
        config.scheduler.memory = memory;
        let report =
            dispatch_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
        assert_eq!(report.launched, [(String::from("sch-a"), false)]);
        let mut gather =
            || gather_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
        assert_eq!(gather(), TickReport::default(), "it runs");
        ended.set(true);
        assert_eq!(gather().parked, ["sch-a"], "no client to take it here");
        assert_eq!(gather(), TickReport::default(), "taken once");
        let kept = store.parked().unwrap();
        assert_eq!(
            kept.iter().map(|one| one.text.as_str()).collect::<Vec<_>>(),
            ["stretch"]
        );
        assert_eq!(
            store.hold_in_flight(None).unwrap().held,
            Vec::<String>::new()
        );
    }

    /// A run of one test: how it ends, by its schedule's task.
    struct Refusable {
        ended: Option<Ending>,
    }
    impl hatchling_scheduler::Run for Refusable {
        fn poll(&mut self) -> Option<Result<String, String>> {
            Some(Err(String::from("refused")))
        }
        fn ending(&self) -> Option<Ending> {
            self.ended
        }
    }

    /// While its provider refuses the key, the broker's own tick, against its
    /// sealed store, begins nothing: a one-off isn't lost, nor counted as a
    /// failure, and starts once it's let go (#1444). The hour's one try is
    /// put back when it's refused in its turn.
    #[test]
    fn a_refused_key_holds_a_one_off_until_its_let_go() {
        use hatchling_core::ui::PausedBy;
        use hatchling_scheduler::Ending;
        struct Starts(std::cell::RefCell<Vec<String>>);
        impl Launcher for Starts {
            type Run = Refusable;
            fn launch(
                &self,
                request: hatchling_scheduler::RunRequest,
            ) -> Result<Refusable, String> {
                self.0.borrow_mut().push(request.task);
                Ok(Refusable {
                    ended: Some(Ending::KeyRefused { acted: false }),
                })
            }
        }
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("refused-tick");
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            model_endpoint: Some(String::from("https://tick.refused.test/v1")),
            model_name: Some(String::from("m")),
            ..crate::SchedulerConfig::disabled()
        };
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let at = |second: i64| Timestamp::from_second(second).unwrap();
        let once = validate(
            String::from("sch-once"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            at(1_790_000_000),
        )
        .unwrap();
        let due = once.next_due;
        assert!(store.insert(&once).unwrap());
        let server =
            crate::model_hold::Connection::of("https://tick.refused.test/v1", "m").unwrap();
        crate::model_hold::turned_away(&server, crate::model_hold::Why::Key, due - 10, due - 10);
        let launcher = Starts(std::cell::RefCell::default());
        let mut dispatcher = Dispatcher::default();
        let mut tick = |second: i64| {
            let now = at(second);
            let report =
                dispatch_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
            let after =
                gather_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
            (report, after)
        };
        let kept = || {
            let kept = store.load().unwrap().into_iter().next().unwrap();
            (
                kept.next_due,
                kept.ledger.occurrence.is_some(),
                kept.ledger.exhausted,
            )
        };
        let (held, _) = tick(due + 60);
        assert_eq!(held.model_waits, ["sch-once"], "{held:?}");
        assert_eq!(
            (launcher.0.borrow().len(), kept()),
            (0, (due, false, false))
        );
        // One try an hour after the refusal: refused, it's as it was.
        let (tried, after) = tick(due + 3600);
        assert_eq!(tried.tried.as_deref(), Some("sch-once"), "{tried:?}");
        assert_eq!(
            crate::model_hold::hold(&config.scheduler, at(due + 3601)),
            hatchling_scheduler::ModelHold::On,
            "one try, whatever it finds"
        );
        let why = crate::model_hold::Why::Key;
        crate::model_hold::turned_away(&server, why, due + 3600, due + 3600);
        assert_eq!(after.put_back, ["sch-once"], "{after:?}");
        assert_eq!(
            (launcher.0.borrow().len(), kept()),
            (1, (due, false, false)),
            "due as it was"
        );
        assert_eq!(store.parked().unwrap().len(), 0, "no failure is kept");
        let (held, _) = tick(due + 3660);
        assert_eq!((held.model_waits.len(), launcher.0.borrow().len()), (1, 1));
        // The owner's pause, or their being away, isn't what it missed.
        let of = &config.scheduler;
        for by in [PausedBy::Owner, PausedBy::Away] {
            let _ = crate::pause_ops::pause(of, &master, at(due + 3661), by).unwrap();
            let missed = crate::pause_ops::resume(of, &master, at(due + 3665)).unwrap();
            assert_eq!((missed, kept()), (Vec::new(), (due, false, false)));
        }
        // Let go, it starts at the next tick.
        crate::model_hold::answered(&server, due + 3670, due + 3671);
        let (started, _) = tick(due + 3720);
        assert_eq!((started.launched.len(), launcher.0.borrow().len()), (1, 2));
    }

    /// Starts runs that are turned away: the calls of the model at `server` are
    /// used up for nine hours from when each starts, which is `now`.
    struct TurnedAway {
        server: &'static str,
        started: std::cell::Cell<u32>,
        now: std::cell::Cell<i64>,
    }
    impl Launcher for TurnedAway {
        type Run = Refusable;
        fn launch(&self, _: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
            use crate::model_hold::{Connection, Why, turned_away};
            self.started.set(self.started.get() + 1);
            let at = self.now.get();
            let until = at + 9 * 3_600;
            let server = Connection::of(self.server, "m").unwrap();
            turned_away(&server, Why::UsedUp { until }, at, at);
            Ok(Refusable {
                ended: Some(Ending::CallsUsedUp { until }),
            })
        }
    }

    /// One broker, from its start: what it keeps, and its owner's open app.
    struct Broker<'a> {
        config: &'a Config,
        key: &'a MasterKey,
        hub: LocalHub,
        launcher: &'a TurnedAway,
        dispatcher: Dispatcher<Refusable>,
        notice: crate::model_hold::Notice,
        bus: std::sync::Arc<crate::api_stream::Bus>,
    }
    impl<'a> Broker<'a> {
        fn starting(config: &'a Config, key: &'a MasterKey, launcher: &'a TurnedAway) -> Self {
            let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
            crate::app_stream::stream(config).attach(std::sync::Arc::clone(&bus));
            Self {
                config,
                key,
                hub: LocalHub::new(hatchling_channel::OutputGate::disabled()),
                launcher,
                dispatcher: Dispatcher::default(),
                notice: crate::model_hold::Notice::default(),
                bus,
            }
        }

        /// A tick at `second`, and what ended by it: what was put back, how
        /// many runs have started, and how much the owner was told.
        fn tick(&mut self, second: i64) -> (Vec<String>, u32, usize) {
            let now = Timestamp::from_second(second).unwrap();
            self.launcher.now.set(second);
            let (config, hub, launcher) = (self.config, Some(&self.hub), self.launcher);
            let dispatcher = &mut self.dispatcher;
            let _ = dispatch_once(dispatcher, config, self.key, hub, launcher, now).unwrap();
            let after = gather_once(dispatcher, config, self.key, hub, launcher, now).unwrap();
            self.notice.look(config, now);
            (
                after.put_back,
                launcher.started.get(),
                self.bus.after(None).len(),
            )
        }
    }

    /// A schedule's answer is said to come from the run that wrote it, asked
    /// through every launcher the broker starts its runs with: the app opens
    /// what the run did by that (#1482).
    #[test]
    fn a_schedules_answer_names_its_run_through_every_launcher() {
        use hatchling_isolation::IsolationBackend as _;
        let (mut config, dir) = calling("names-its-run", "https://names.run.test/v1");
        let identity = hatchling_isolation::platform().identity(None, 1).unwrap();
        config.agent_uid = hatchling_core::PeerUid::from_kernel(identity.principal);
        let master = MasterKey::generate().unwrap();
        let due = once(&SealedScheduleStore::new(&config.scheduler.root, &master));
        let now = Timestamp::from_second(due).unwrap();
        let run_root = dir.0.join("runs");
        std::fs::create_dir_all(&run_root).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let said = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&said);
        let _ = hub.attach(Box::new(move |said: &hatchling_channel::Cleared| {
            let answer = (said.message().text.clone(), said.origin().run.clone());
            sink.lock().unwrap().push(answer);
            Ok(())
        }));
        std::thread::scope(|scope| {
            // Its helper says what it was given: a file in its run's folder.
            let env = crate::RunEnv {
                spawner: PathBuf::from("/bin/echo"),
                agent_bin: PathBuf::from("/bin/true"),
                run_root: run_root.clone(),
                timeout: std::time::Duration::from_secs(30),
                chat_timeout: std::time::Duration::from_secs(30),
            };
            let launcher =
                crate::run_launcher::dispatchers(scope, &config, &master, Some(&hub), env);
            let mut dispatcher = Dispatcher::default();
            let hub = Some(&hub);
            let started =
                dispatch_once(&mut dispatcher, &config, &master, hub, &launcher, now).unwrap();
            assert_eq!(started.launched.len(), 1, "{started:?}");
            let began = std::time::Instant::now();
            loop {
                let ended =
                    gather_once(&mut dispatcher, &config, &master, hub, &launcher, now).unwrap();
                if !ended.delivered.is_empty() {
                    break;
                }
                assert!(began.elapsed().as_secs() < 20, "never answered: {ended:?}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let said = said.lock().unwrap().clone();
        let [(text, Some(run))] = said.as_slice() else {
            unreachable!("not one answer that names its run: {said:?}");
        };
        let folder = format!("{}/", run_root.join(run).display());
        assert!(
            text.contains(&folder),
            "{run} isn't the run that said {text}"
        );
    }

    /// The settings of a broker whose runs call `server`.
    fn calling(name: &str, server: &str) -> (Config, crate::api_auth::tests::Scratch) {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch(name);
        config.vault.root = dir.0.join("vault");
        config.channels = vec![String::from("local")];
        // What vouches for a message on it; nothing listens there.
        config.channel_ingress = Some("/nowhere/ingress.sock".parse().unwrap());
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            model_endpoint: Some(server.to_owned()),
            model_name: Some(String::from("m")),
            ..crate::SchedulerConfig::disabled()
        };
        (config, dir)
    }

    /// Stores `sch-once`, a one-off, in `store`: when it's due.
    fn once(store: &SealedScheduleStore<'_>) -> i64 {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let once = validate(
            String::from("sch-once"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(1_790_000_000).unwrap(),
        )
        .unwrap();
        assert!(store.insert(&once).unwrap());
        once.next_due
    }

    /// A one-off whose model's calls are used up is put back, still due, and
    /// waits until the time its provider gave: it isn't tried before that,
    /// isn't a failure, and its owner hears of it as it waits. Turned away
    /// again as that passes, it waits again, and they're told the time there
    /// is now. After a restart nothing is known: it starts, and they're told
    /// again (#1444).
    #[test]
    fn used_up_calls_hold_a_one_off_until_the_time_given() {
        const SERVER: &str = "https://tick.used.test/v1";
        let (config, _dir) = calling("used-up-tick", SERVER);
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let due = once(&store);
        let launcher = TurnedAway {
            server: SERVER,
            started: std::cell::Cell::default(),
            now: std::cell::Cell::default(),
        };
        let mut broker = Broker::starting(&config, &master, &launcher);
        let put_back = vec![String::from("sch-once")];
        assert_eq!(broker.tick(due), (put_back.clone(), 1, 1), "and told");
        let stored = store.load().unwrap().into_iter().next().unwrap();
        assert_eq!(
            (stored.next_due, stored.ledger.exhausted),
            (due, false),
            "due as it was"
        );
        for hour in 1..9 {
            let looked = broker.tick(due + hour * 3_600);
            assert_eq!(looked, (Vec::new(), 1, 1), "{hour}: no try");
        }
        assert_eq!(store.parked().unwrap().len(), 0);
        let passed = due + 9 * 3_600;
        assert_eq!(broker.tick(passed), (put_back.clone(), 2, 2));
        assert_eq!(broker.tick(passed + 60), (Vec::new(), 2, 2));
        // A broker that starts has none of it.
        crate::model_hold::let_go(&config.scheduler);
        let mut next = Broker::starting(&config, &master, &launcher);
        assert_eq!(next.tick(passed + 120), (put_back, 3, 1), "told by it");
        assert_eq!(next.tick(passed + 180), (Vec::new(), 3, 1));
    }

    /// Starts runs that are turned away, and has the key changed as the first
    /// of the last tries runs.
    struct Rekeyed<'a> {
        turned: TurnedAway,
        config: &'a Config,
        last_tries: std::cell::Cell<u32>,
    }
    impl Rekeyed<'_> {
        fn change_key(&self, second: i64) {
            let now = Timestamp::from_second(second).unwrap();
            crate::model_hold::key_changed(&self.config.scheduler, None, now).unwrap();
        }
    }
    impl Launcher for Rekeyed<'_> {
        type Run = Refusable;
        fn launch(&self, run: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
            self.turned.launch(run)
        }
        fn launch_last(&self, run: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
            self.last_tries.set(self.last_tries.get() + 1);
            if self.last_tries.get() == 1 {
                self.change_key(self.turned.now.get());
            }
            self.turned.launch(run)
        }
    }

    /// A key changed, runs may call another account: how often a run was
    /// turned away is counted anew, from the next tick on and from the next
    /// look between two. So a last try the key was changed under is put back,
    /// and the next that's turned away failed, and is kept with how often it
    /// was tried (#1444).
    #[test]
    fn a_changed_key_begins_the_count_of_used_up_calls_anew() {
        const SERVER: &str = "https://rekeyed.used.test/v1";
        const NINE_HOURS: i64 = 9 * 3_600;
        let (config, _dir) = calling("used-up-rekeyed", SERVER);
        std::fs::create_dir_all(config.scheduler.owner_dir()).unwrap();
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let due = once(&store);
        let launcher = Rekeyed {
            turned: TurnedAway {
                server: SERVER,
                started: std::cell::Cell::default(),
                now: std::cell::Cell::default(),
            },
            config: &config,
            last_tries: std::cell::Cell::default(),
        };
        let mut dispatcher = Dispatcher::default();
        // How many were put back at the `time`th nine hours, and how many
        // last tries there have been.
        let mut turned_away = |time: i64| {
            let second = due + time * NINE_HOURS;
            launcher.turned.now.set(second);
            let now = Timestamp::from_second(second).unwrap();
            let _ = dispatch_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
            let after =
                gather_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap();
            (after.put_back.len(), launcher.last_tries.get())
        };
        for time in 0..3 {
            assert_eq!(turned_away(time), (1, 0), "{time}");
        }
        assert_eq!(turned_away(3), (1, 1), "the key changed as it ran");
        for time in 4..7 {
            assert_eq!(turned_away(time), (1, 1), "{time}");
        }
        launcher.change_key(due + 6 * NINE_HOURS + 60);
        for time in 7..10 {
            assert_eq!(turned_away(time), (1, 1), "{time}");
        }
        assert_eq!(store.parked().unwrap().len(), 0);
        assert_eq!(turned_away(10), (0, 2), "the same key");
        assert_eq!(launcher.turned.started.get(), 11);
        assert_eq!(store.load().unwrap().len(), 0, "a one-off is over");
        let parked = store.parked().unwrap();
        let kept: Vec<_> = parked.iter().map(|parked| parked.text.as_str()).collect();
        assert_eq!(
            kept,
            [
                "It was tried 4 times, and its calls were turned away each time: a limit on them was used up."
            ]
        );
    }

    /// Starts runs whose model's calls are used up each time, and one that
    /// fails otherwise: `sch-once`'s.
    struct OneTooLarge;
    impl Launcher for OneTooLarge {
        type Run = Refusable;
        fn launch(&self, run: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
            let until = run.due.as_second() + 60;
            let is_large = run.schedule_id != "sch-once";
            Ok(Refusable {
                ended: is_large.then_some(Ending::CallsUsedUp { until }),
            })
        }
    }

    /// A schedule too large for the limit, whose every fire is turned away,
    /// doesn't fill the place there is for what's kept: past as many fires as
    /// that holds it still starts, and another that fails beside it is kept
    /// and told of (#1444).
    #[test]
    fn a_schedule_turned_away_at_each_fire_leaves_room_for_what_is_kept() {
        const TIMES: i64 = 80;
        let (config, _dir) = calling("used-up-room", "https://room.used.test/v1");
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let due = once(&store);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let large = validate(
            String::from("sch-large"),
            ScheduleSpec::Cron {
                expr: String::from("*/10 * * * *"),
                tz: String::from("UTC"),
            },
            String::from("read it all"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(due - TIMES * 600 - 60).unwrap(),
        )
        .unwrap();
        assert!(store.insert(&large).unwrap());
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let told = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&told);
        let _ = hub.attach(Box::new(move |said: &hatchling_channel::Cleared| {
            sink.lock().unwrap().push(said.message().text.clone());
            Ok(())
        }));
        let mut dispatcher = Dispatcher::default();
        let mut failed_again = 0;
        for time in 0..=TIMES {
            let now = Timestamp::from_second(due - (TIMES - time) * 600).unwrap();
            let (hub, launcher) = (Some(&hub), &OneTooLarge);
            let started =
                dispatch_once(&mut dispatcher, &config, &master, hub, launcher, now).unwrap();
            let large = |(id, _): &(String, bool)| id == "sch-large";
            assert!(started.launched.iter().any(large), "{time}: {started:?}");
            let ended = gather_once(&mut dispatcher, &config, &master, hub, launcher, now).unwrap();
            failed_again += ended.failed_again.len();
        }
        assert!(failed_again > MAX_PARKED, "{failed_again}");
        let kept: Vec<_> = (store.parked().unwrap().into_iter())
            .map(|parked| (parked.schedule_id, parked.due))
            .collect();
        let first = due - TIMES * 600;
        assert_eq!(
            kept,
            [
                (String::from("sch-large"), first),
                (String::from("sch-once"), due)
            ],
            "the one told of: the first, put back until its last try"
        );
        let told = told.lock().unwrap().clone();
        assert_eq!(told.len(), 2, "{told:?}");
        // Put back for an hour before its last try.
        let first = told.first().unwrap();
        assert!(first.contains("7 times"), "{first}");
    }

    /// In a place that's full, a run turned away again is kept in the place of
    /// the one before it, under a name none had, and only that one goes: it
    /// can't be read or dismissed any more. Another's has no room (#1444).
    #[test]
    fn a_full_place_takes_one_turned_away_again_for_the_one_before() {
        let dir = crate::api_auth::tests::scratch("parked-replaced");
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&dir.0, &master);
        let turned = |id: &str, tried: &str, due: i64| Parked {
            schedule_id: String::from(id),
            channel: String::from("local"),
            text: format!("It was tried {tried}: a limit on them was used up."),
            due,
            reason: String::from("the run failed"),
        };
        let first = "4 times, and its calls were turned away each time";
        let again = "again, and its calls were turned away again";
        for n in 1..MAX_PARKED {
            store.park(&turned(&format!("sch-{n}"), first, 0)).unwrap();
        }
        store.park(&turned("sch-0", first, 0)).unwrap();
        let before = store.parked_with_ids().unwrap();
        assert_eq!(before.len(), MAX_PARKED);
        assert!(store.park(&turned("sch-other", again, 1)).is_err(), "full");
        // Twice, as after a write that failed.
        for _ in 0..2 {
            store.park(&turned("sch-0", again, 1)).unwrap();
        }
        let after = store.parked_with_ids().unwrap();
        let (gone, stay) = before.split_last().unwrap();
        let (new, stayed) = after.split_last().unwrap();
        assert_eq!(stayed, stay);
        assert_eq!(new.1, turned("sch-0", again, 1));
        assert_eq!(
            (gone.0.as_str(), new.0.as_str()),
            ("parked-63", "parked-64")
        );
        let vault =
            SealedVault::open_in(&dir.0, &master, hatchling_vault::Store::SCHEDULES).unwrap();
        assert_eq!(read_json::<Parked>(&vault, &gone.0).unwrap(), None);
        assert!(!store.dismiss(&gone.0).unwrap(), "it's gone");
    }

    /// The run a message starts, turned away as its model's calls are used up,
    /// is put back with its message: it starts again once the time its
    /// provider gave has come, with no message since (#1444).
    #[test]
    fn used_up_calls_hold_the_run_of_a_message_until_the_time_given() {
        const SERVER: &str = "https://event.used.test/v1";
        let (config, _dir) = calling("used-up-event", SERVER);
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let hook = Hook {
            id: String::from("hk-a"),
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("the task text"),
            grants: Vec::new(),
            channel: String::from("local"),
            held: false,
        };
        assert!(store.insert_hook(&hook).unwrap());
        let launcher = TurnedAway {
            server: SERVER,
            started: std::cell::Cell::default(),
            now: std::cell::Cell::default(),
        };
        let mut broker = Broker::starting(&config, &master, &launcher);
        let first = 1_790_010_000;
        assert_eq!(broker.tick(first - 60), (Vec::new(), 0, 0));
        let _ = broker.hub.inject(Message {
            sender: SenderId(String::from("someone")),
            channel: ChannelId::local(),
            text: String::from("hello"),
        });
        let put_back = vec![String::from("hk-a")];
        assert_eq!(broker.tick(first), (put_back.clone(), 1, 1));
        for hour in 1..9 {
            let looked = broker.tick(first + hour * 3_600);
            assert_eq!(looked, (Vec::new(), 1, 1), "{hour}");
        }
        assert_eq!(broker.tick(first + 9 * 3_600), (put_back, 2, 2));
        assert_eq!(store.parked().unwrap().len(), 0, "no failure is kept");
    }

    /// What's due waits for used-up calls, which its owner then hears of:
    /// noted at the tick that held it, and not before (#1444).
    #[test]
    fn a_tick_notes_that_what_is_due_waits_for_used_up_calls() {
        use crate::model_hold::{Connection, Notice, Why, turned_away};
        struct Never;
        impl Launcher for Never {
            type Run = Refusable;
            fn launch(&self, _: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
                Err(String::from("it was to wait"))
            }
        }
        let (mut config, _dir, master) = claimed_then_died("used-up-waits");
        config.vault.root = config.scheduler.root.join("vault");
        config.scheduler.model_endpoint = Some(String::from("https://waits.used.test/v1"));
        config.scheduler.model_name = Some(String::from("m"));
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(std::sync::Arc::clone(&bus));
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let due = store
            .load()
            .unwrap()
            .first()
            .unwrap()
            .ledger
            .occurrence
            .as_ref()
            .unwrap()
            .due;
        assert!(store.put_back("sch-a", due, false).unwrap());
        let server = Connection::of("https://waits.used.test/v1", "m").unwrap();
        let until = due + 3_600;
        turned_away(&server, Why::UsedUp { until }, due - 60, due - 60);
        let mut notice = Notice::default();
        let mut told = |second: i64| {
            let now = Timestamp::from_second(second).unwrap();
            let mut dispatcher = Dispatcher::<Refusable>::default();
            let ticked = dispatch_once(&mut dispatcher, &config, &master, None, &Never, now);
            notice.look(&config, now);
            (ticked.unwrap().model_waits.len(), bus.after(None).len())
        };
        assert_eq!(told(due - 30), (0, 0), "nothing is due");
        assert_eq!(told(due + 30), (1, 1));
        assert_eq!(told(due + 90), (1, 1), "once");
    }

    /// What's stored of a run that ended in a way v0.13.0 doesn't know, its
    /// failure waiting to be told, is read by that version, as by this one:
    /// the owner is told once, how it ended included (#1444, #1335).
    #[test]
    fn a_newer_ending_is_stored_as_the_released_version_reads_it() {
        struct Starts;
        impl Launcher for Starts {
            type Run = Refusable;
            fn launch(&self, _: hatchling_scheduler::RunRequest) -> Result<Refusable, String> {
                Err(String::from("nothing is due"))
            }
        }
        /// What v0.13.0 reads of a fire: an unknown field is skipped, and an
        /// unknown value isn't.
        #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
        #[serde(rename_all = "kebab-case")]
        enum ReleasedEnding {
            Exited(i32),
            TimedOut,
            Stopped(SentTo),
            OwnerStopped,
            Paused,
        }
        #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
        #[serde(tag = "outcome", rename_all = "kebab-case")]
        enum ReleasedOutcome {
            Failed {
                reason: String,
                #[serde(default)]
                ending: Option<ReleasedEnding>,
            },
        }
        #[derive(serde::Deserialize)]
        #[serde(tag = "state", rename_all = "kebab-case")]
        enum ReleasedState {
            Finished { outcome: ReleasedOutcome },
        }
        #[derive(serde::Deserialize)]
        struct ReleasedFire {
            state: ReleasedState,
        }
        #[derive(serde::Deserialize)]
        struct ReleasedLedger {
            occurrence: Option<ReleasedFire>,
        }
        #[derive(serde::Deserialize)]
        struct Released {
            ledger: ReleasedLedger,
        }
        let due = 1_790_002_800;
        let now = Timestamp::from_second(due + 60).unwrap();
        for (name, ending, reads, says) in [
            (
                "newer-refused",
                Ending::KeyRefused { acted: true },
                Some(ReleasedEnding::Exited(68)),
                crate::chat_run::KEY_REFUSED,
            ),
            (
                "newer-memory",
                Ending::OutOfMemory,
                None,
                "There wasn't enough memory for this",
            ),
            (
                "newer-none",
                Ending::TimedOut,
                Some(ReleasedEnding::TimedOut),
                "The agent took too long to answer",
            ),
        ] {
            let (config, _dir, master) = claimed_then_died(name);
            let store = SealedScheduleStore::new(&config.scheduler.root, &master);
            assert!(store.record("sch-a", due, failed_as(Some(ending))).unwrap());
            let vault = store.vault().unwrap();
            let stored: Released = read_json(&vault, &entry_name("sch-a")).unwrap().unwrap();
            let Some(ReleasedFire {
                state: ReleasedState::Finished { outcome },
            }) = stored.ledger.occurrence
            else {
                unreachable!("it was just stored");
            };
            let ReleasedOutcome::Failed { reason, ending } = outcome;
            assert_eq!((reason.as_str(), ending), ("the run was stopped", reads));
            // A broker started since tells of it, and once.
            let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
            let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
            let sink_seen = std::sync::Arc::clone(&seen);
            let _ = hub.attach(Box::new(move |cleared: &hatchling_channel::Cleared| {
                if let Ok(mut seen) = sink_seen.lock() {
                    seen.push(cleared.message().text.clone());
                }
                Ok(())
            }));
            let launcher = Starts;
            let mut dispatcher = Dispatcher::default();
            for _ in 0..2 {
                let hub = Some(&hub);
                let _ =
                    dispatch_once(&mut dispatcher, &config, &master, hub, &launcher, now).unwrap();
            }
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert!(seen.iter().all(|text| text.contains(says)), "{seen:?}");
            assert_eq!(store.parked().unwrap().len(), 1, "kept for the owner");
        }
    }

    /// A run that ended as its model's server answered, by a status that came
    /// since, is stored as any that exited: in v0.13.0's own form, which gives
    /// its general words for a status it doesn't know (#1276).
    #[test]
    fn a_newer_exit_status_is_stored_as_any_other() {
        use hatchling_core::run_failure::RunFailure;
        let due = 1_790_002_800;
        for (failure, code) in [(RunFailure::NoSuchModel, 87), (RunFailure::ServerFault, 88)] {
            let (config, _dir, master) = claimed_then_died(&format!("newer-exit-{code}"));
            let store = SealedScheduleStore::new(&config.scheduler.root, &master);
            let ending = Ending::Exited(failure.code().into());
            assert!(store.record("sch-a", due, failed_as(Some(ending))).unwrap());
            let vault = store.vault().unwrap();
            let kept: serde_json::Value = read_json(&vault, &entry_name("sch-a")).unwrap().unwrap();
            assert_eq!(
                kept.pointer("/ledger/occurrence/state"),
                Some(&serde_json::json!({
                    "state": "finished",
                    "outcome": {
                        "outcome": "failed",
                        "reason": "the run was stopped",
                        "ending": {"exited": code},
                    },
                }))
            );
        }
    }

    /// Only a fire that's running is put back: one held for the owner is
    /// theirs, and one that isn't there is nobody's (#1444).
    #[test]
    fn a_held_fire_is_never_put_back() {
        let (config, _dir, master) = claimed_then_died("put-back");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let fire = |id: &str| {
            let all = store.load().unwrap();
            let one = all.into_iter().find(|one| one.id == id).unwrap();
            (one.ledger.occurrence, one.next_due)
        };
        let due = fire("sch-a").0.unwrap().due;
        assert!(!store.put_back("sch-gone", due, false).unwrap());
        assert!(
            !store.put_back("sch-a", due + 1, false).unwrap(),
            "another fire"
        );
        assert!(store.put_back("sch-a", due, true).unwrap());
        assert_eq!(fire("sch-a"), (None, due));
        assert!(
            store
                .load()
                .unwrap()
                .iter()
                .all(|one| one.ledger.retried == (one.id == "sch-a")),
            "still the owner's retry"
        );
        assert_eq!(store.hold_in_flight(None).unwrap().held, ["sch-b"]);
        assert!(!store.put_back("sch-b", due, false).unwrap(), "the owner's");
        assert!(fire("sch-b").0.is_some());
    }

    /// Paused (WO-070), the broker's own tick, against its sealed store,
    /// starts nothing: a due schedule isn't launched, and stays due.
    /// Lifted after it was due, it's moved on, not run; due again, it runs.
    #[test]
    fn a_pause_that_lands_during_a_tick_holds_back_the_answers_in_it() {
        /// A run that's done as it's looked at, its owner pausing just then.
        struct PausedAsPolled<'a>(&'a crate::SchedulerConfig, &'a MasterKey);
        impl hatchling_scheduler::Run for PausedAsPolled<'_> {
            fn poll(&mut self) -> Option<Result<String, String>> {
                let by = hatchling_core::ui::PausedBy::Owner;
                crate::pause_ops::pause(self.0, self.1, Timestamp::now(), by).unwrap();
                Some(Ok(String::from("the answer")))
            }
        }
        struct Starts<'a>(&'a crate::SchedulerConfig, &'a MasterKey);
        impl<'a> Launcher for Starts<'a> {
            type Run = PausedAsPolled<'a>;
            fn launch(
                &self,
                _request: hatchling_scheduler::RunRequest,
            ) -> Result<PausedAsPolled<'a>, String> {
                Ok(PausedAsPolled(self.0, self.1))
            }
        }
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("paused-mid-tick");
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let hourly = validate(
            String::from("sch-hourly"),
            ScheduleSpec::Cron {
                expr: String::from("0 * * * *"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(1_790_000_000).unwrap(),
        )
        .unwrap();
        let due = hourly.next_due;
        assert!(store.insert(&hourly).unwrap());
        let launcher = Starts(&config.scheduler, &master);
        let mut dispatcher = Dispatcher::default();
        let mut tick = |second: i64| {
            let now = Timestamp::from_second(second).unwrap();
            dispatch_once(&mut dispatcher, &config, &master, None, &launcher, now).unwrap()
        };
        assert_eq!(tick(due).launched.len(), 1);
        let report = tick(due + 60);
        assert!(
            report.delivered.is_empty() && report.parked.is_empty(),
            "it waits: {report:?}"
        );
        crate::pause_ops::resume(
            &config.scheduler,
            &master,
            Timestamp::from_second(due + 90).unwrap(),
        )
        .unwrap();
        assert_eq!(tick(due + 120).parked.len(), 1, "no client to take it here");
        assert_eq!(
            store
                .parked()
                .unwrap()
                .first()
                .map(|kept| kept.text.clone()),
            Some(String::from("the answer"))
        );
    }

    /// The broker's own delivery holds what it says until an app was sent
    /// it, and lets it go as it next looks (#1354).
    #[test]
    fn the_brokers_delivery_holds_what_it_says_until_its_seen() {
        struct Nothing;
        struct Never;
        impl hatchling_scheduler::Run for Never {
            fn poll(&mut self) -> Option<Result<String, String>> {
                None
            }
        }
        impl Launcher for Nothing {
            type Run = Never;
            fn launch(&self, _request: hatchling_scheduler::RunRequest) -> Result<Never, String> {
                Err(String::from("not in this test"))
            }
        }
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("held-until-seen");
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            conversation: dir.0.join("conversation"),
            ..crate::SchedulerConfig::disabled()
        };
        let key = MasterKey::generate().unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        hub.set_fallback(Box::new(|_: &hatchling_channel::Cleared| Ok(())));
        with_services(
            &config,
            &key,
            Some(&hub).into(),
            &Nothing,
            &[],
            Timestamp::now(),
            |services| {
                assert_eq!(
                    services.delivery.deliver_verbatim("local", "Tea."),
                    Ok(true)
                );
            },
        );
        let store = ConversationStore::of(&config, &key).unwrap();
        let held = || store.unseen().unwrap().said.len();
        assert_eq!(held(), 1);
        with_services(
            &config,
            &key,
            Some(&hub).into(),
            &Nothing,
            &[],
            Timestamp::now(),
            |_| (),
        );
        assert_eq!(held(), 1, "no app was sent it");
        for (number, _) in store.unseen().unwrap().said {
            hub.reached(number);
        }
        with_services(
            &config,
            &key,
            Some(&hub).into(),
            &Nothing,
            &[],
            Timestamp::now(),
            |_| (),
        );
        assert_eq!(held(), 0);
        let told = store.unseen().unwrap().told.len();
        assert_eq!(told, 1, "a restart shows it again (#1505)");
        // What the filter took out isn't held: its notice is.
        let hub = LocalHub::new(hatchling_channel::OutputGate::new(
            std::sync::Arc::new(Flags),
            std::sync::Arc::new(hatchling_channel::NoAudit),
            std::sync::Arc::new(hatchling_channel::NoOverrides),
            std::time::Duration::from_secs(2),
        ));
        hub.set_fallback(Box::new(|_: &hatchling_channel::Cleared| Ok(())));
        with_services(
            &config,
            &key,
            Some(&hub).into(),
            &Nothing,
            &[],
            Timestamp::now(),
            |services| {
                let said = services
                    .delivery
                    .deliver_verbatim("local", "the code is hunter2");
                assert_eq!(said, Ok(false));
            },
        );
        let unseen = store.unseen().unwrap().said;
        assert!(
            matches!(&unseen[..], [(_, one)] if one.text.starts_with("[A safety filter redacted")),
            "{unseen:?}"
        );
    }

    #[test]
    fn paused_the_brokers_tick_starts_nothing() {
        /// Counts what it's asked to launch, and starts none.
        struct Counts(std::cell::Cell<u32>);
        struct Never;
        impl hatchling_scheduler::Run for Never {
            fn poll(&mut self) -> Option<Result<String, String>> {
                None
            }
        }
        impl Launcher for Counts {
            type Run = Never;
            fn launch(&self, _request: hatchling_scheduler::RunRequest) -> Result<Never, String> {
                self.0.set(self.0.get().saturating_add(1));
                Err(String::from("not in this test"))
            }
        }
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("paused-tick");
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let made = Timestamp::from_second(1_790_000_000).unwrap();
        let hourly = validate(
            String::from("sch-hourly"),
            ScheduleSpec::Cron {
                expr: String::from("0 * * * *"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            made,
        )
        .unwrap();
        let due = hourly.next_due;
        assert!(store.insert(&hourly).unwrap());
        let _ = crate::pause_ops::pause(
            &config.scheduler,
            &master,
            made,
            hatchling_core::ui::PausedBy::Owner,
        )
        .unwrap();
        let launcher = Counts(std::cell::Cell::new(0));
        let mut dispatcher = Dispatcher::default();
        let at = |second: i64| Timestamp::from_second(second).unwrap();
        let report = dispatch_once(
            &mut dispatcher,
            &config,
            &master,
            None,
            &launcher,
            at(due + 5),
        )
        .unwrap();
        assert!(report.launched.is_empty(), "{report:?}");
        assert_eq!(launcher.0.get(), 0);
        assert_eq!(
            store.load().unwrap().first().map(|kept| kept.next_due),
            Some(due)
        );
        let missed = crate::pause_ops::resume(&config.scheduler, &master, at(due + 60)).unwrap();
        assert_eq!(missed.len(), 1);
        let _ = dispatch_once(
            &mut dispatcher,
            &config,
            &master,
            None,
            &launcher,
            at(due + 120),
        )
        .unwrap();
        assert_eq!(launcher.0.get(), 0, "the missed fire wasn't run");
        let _ = dispatch_once(
            &mut dispatcher,
            &config,
            &master,
            None,
            &launcher,
            at(due + 3600 + 5),
        )
        .unwrap();
        assert_eq!(launcher.0.get(), 1, "due again, unpaused, it's launched");
    }

    /// A fire left in flight is held as of unknown outcome (WO-025, part
    /// 2): the schedule list shows it, and a cell can't resolve or retry it,
    /// or touch parked results.
    #[test]
    fn a_fire_left_in_flight_is_held_and_a_cell_cant_release_it() {
        let (config, _dir, master) = claimed_then_died("owner-held");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        // Claimed, then the broker died: held, of unknown outcome, a run
        // never started.
        let vault = SealedVault::open_in(
            &config.scheduler.root,
            &master,
            hatchling_vault::Store::SCHEDULES,
        )
        .unwrap();
        assert_eq!(store.hold_in_flight(None).unwrap().held, ["sch-a", "sch-b"]);
        assert_eq!(
            SealedScheduleStore::held_fire(&vault, "sch-a").unwrap(),
            Some(1_790_002_800)
        );
        let listed = list_schedules(
            &config,
            &master,
            &held_grants(&config),
            None,
            Creator::Owner,
        );
        let ScheduleResult::Listed { schedules, .. } = listed else {
            unreachable!("{listed:?}");
        };
        assert_eq!(
            schedules.first().and_then(|shown| shown.held),
            Some(HeldFire {
                due: 1_790_002_800,
                started: false,
                stopped: false,
            })
        );
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let op = |op: ScheduleOp, caller: Creator| {
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        let resolve = |id: &str| ScheduleOp::Resolve { id: id.to_owned() };
        let retry = |id: &str| ScheduleOp::Retry { id: id.to_owned() };
        // A cell can do none of it.
        for refused in [
            resolve("sch-a"),
            retry("sch-a"),
            ScheduleOp::ListParked { after: None },
            ScheduleOp::Dismiss {
                id: String::from("parked-0"),
            },
        ] {
            assert_eq!(op(refused, Creator::Agent), ScheduleResult::Denied);
        }
    }

    /// The schedule `id`, an agent's, whose last fire is in `state`.
    fn an_agents(store: &SealedScheduleStore<'_>, id: &str, state: OccurrenceState) {
        let mut schedule = store.load().unwrap().into_iter().next().unwrap();
        schedule.id = id.to_owned();
        schedule.creator = Creator::Agent;
        schedule.ledger.occurrence = Some(Occurrence {
            due: 1_790_002_800,
            missed: false,
            state,
        });
        assert!(store.insert(&schedule).unwrap());
    }

    /// A fire whose run failed, ended as `ending` says, its result not kept
    /// yet.
    fn failed_as(ending: Option<Ending>) -> OccurrenceState {
        OccurrenceState::Finished {
            outcome: hatchling_scheduler::Outcome::Failed {
                reason: String::from("the run was stopped"),
                ending,
            },
        }
    }

    /// The hook `id`, on hold.
    fn hook_on_hold(id: &str) -> Hook {
        Hook {
            id: id.to_owned(),
            source: HookSource::ScheduleRunFinished {
                schedule_id: String::from("sch-b"),
            },
            task: String::from("tell me"),
            grants: Vec::new(),
            channel: String::from("local"),
            held: true,
        }
    }

    /// A run stopped for a secret holds its schedule from its end on, while
    /// its result can't be kept yet too: it's counted and listed, the owner
    /// lets it go, and nothing else writes over it. One that only failed
    /// holds nothing.
    #[test]
    fn a_run_stopped_for_a_secret_is_on_hold_before_its_result_is_kept() {
        let (config, _dir, master) = claimed_then_died("held-early");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let due = 1_790_002_800;
        let stopped = || failed_as(Some(Ending::Stopped(SentTo::Website)));
        an_agents(&store, "sch-stopped", stopped());
        an_agents(&store, "sch-failed", failed_as(Some(Ending::TimedOut)));
        let held = vec![(String::from("sch-stopped"), true)];
        assert_eq!(store.waiting().unwrap().held, held);
        let shown = |id: &str| {
            let vault = store.vault().unwrap();
            summary(&SealedScheduleStore::latest(&vault, id).unwrap().unwrap()).held
        };
        let as_held = HeldFire {
            due,
            started: true,
            stopped: true,
        };
        assert_eq!(shown("sch-stopped"), Some(as_held));
        assert_eq!(shown("sch-failed"), None);
        // The same end is written again when its write wasn't sure.
        assert!(store.record("sch-stopped", due, stopped()).unwrap());
        let claimed = OccurrenceState::Claimed;
        assert!(!store.record("sch-stopped", due, claimed).unwrap());
        let ask = |op: &ScheduleOp| handle_schedule_op(&config, &master, op, now, Creator::Owner);
        let retry = |id: &str| ScheduleOp::Retry { id: id.to_owned() };
        assert_eq!(ask(&retry("sch-failed")), ScheduleResult::NotFound);
        assert_eq!(ask(&retry("sch-stopped")), ScheduleResult::Retried);
        assert!(store.waiting().unwrap().held.is_empty());
        an_agents(&store, "sch-again", stopped());
        let id = String::from("sch-again");
        assert_eq!(ask(&ScheduleOp::Resolve { id }), ScheduleResult::Resolved);
        assert_eq!(shown("sch-again"), None);
    }

    /// What was stored while the settings named this machine as `127.0.0.1`
    /// is on the lists by the name they have since (#1422), for a caller
    /// holding that server and no other, and asking for the number now is
    /// still refused.
    #[test]
    fn a_schedule_stored_by_number_is_listed_by_name() {
        let (mut config, _dir, master) = claimed_then_died("by-number");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let egress = |destination: &str| ScheduleGrant::Egress {
            destination: destination.to_owned(),
        };
        let mut schedule = store.load().unwrap().into_iter().next().unwrap();
        schedule.id = String::from("sch-number");
        schedule.grants.push(egress("127.0.0.1:18089"));
        assert!(store.insert(&schedule).unwrap());
        config.egress.grants = vec![String::from("localhost:18089")];
        let held = owner_schedule_grants(&config);
        let without = BTreeSet::from([ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }]);
        let grants = |listed: ScheduleResult| {
            let ScheduleResult::Listed { schedules, .. } = listed else {
                unreachable!("{listed:?}");
            };
            schedules
                .into_iter()
                .find(|shown| shown.id == "sch-number")
                .map(|shown| shown.grants)
        };
        let by_name = |shown: Option<Vec<ScheduleGrant>>| {
            shown.is_some_and(|grants| {
                grants.contains(&egress("localhost:18089")) && grants.len() == 2
            })
        };
        assert!(by_name(grants(list_for_the_owner(
            &config, &master, &held, None
        ))));
        let shown = |held| grants(list_schedules(&config, &master, held, None, Creator::Owner));
        assert!(by_name(shown(&held)));
        assert_eq!(shown(&without), None, "to a caller without the server");
        let create = ScheduleOp::Create {
            when: schedule.when.clone(),
            task: String::from("t"),
            grants: schedule.grants.clone(),
            channel: String::from("local"),
        };
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        assert_eq!(
            handle_schedule_op(&config, &master, &create, now, Creator::Owner),
            ScheduleResult::Refused {
                reason: ScheduleRefusal::ExceedsGrants
            }
        );
        // The owner takes it out by its id, as any other.
        let cancel = ScheduleOp::Cancel { id: schedule.id };
        assert_eq!(
            handle_schedule_op(&config, &master, &cancel, now, Creator::Owner),
            ScheduleResult::Cancelled
        );
    }

    /// A page goes on after the schedule the last one ended with.
    #[test]
    fn a_page_of_schedules_starts_after_the_one_named() {
        let (config, _dir, master) = claimed_then_died("page-after");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        for id in ["sch-x", "sch-y", "sch-z"] {
            an_agents(
                &store,
                id,
                failed_as(Some(Ending::Stopped(SentTo::Website))),
            );
        }
        let after = |id: &str| {
            let all = BTreeSet::new();
            let ScheduleResult::Listed { schedules, .. } =
                list_for_the_owner(&config, &master, &all, Some(id))
            else {
                return Vec::new();
            };
            schedules.into_iter().map(|shown| shown.id).collect()
        };
        assert_eq!(after("sch-x"), ["sch-y", "sch-z"]);
        assert_eq!(after("sch-y"), ["sch-z"]);
        assert_eq!(after("sch-z"), Vec::<String>::new());
    }

    /// The owner removes what starts on an event as they remove a schedule,
    /// on hold or not, and also when its record is damaged or gone. A cell's
    /// cancel of a schedule reaches none.
    #[test]
    fn the_owner_removes_what_starts_on_an_event() {
        let (config, _dir, master) = claimed_then_died("remove-hook");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let cancel = |id: &str, by| {
            let op = ScheduleOp::Cancel { id: id.to_owned() };
            handle_schedule_op(&config, &master, &op, now, by)
        };
        for (id, held, record) in [
            ("hk-held", true, None),
            ("hk-free", false, None),
            ("hk-damaged", true, Some(true)),
            ("hk-gone", true, Some(false)),
        ] {
            let hook = Hook {
                held,
                ..hook_on_hold(id)
            };
            assert!(store.insert_hook(&hook).unwrap());
            let path = config.scheduler.root.join(hook_entry_name(id));
            match record {
                Some(true) => std::fs::write(&path, "never sealed").unwrap(),
                Some(false) => std::fs::remove_file(&path).unwrap(),
                None => {}
            }
            let agents = cancel(id, Creator::Agent);
            assert_eq!(agents, ScheduleResult::NotFound, "{id}");
            let owners = cancel(id, Creator::Owner);
            assert_eq!(owners, ScheduleResult::Cancelled, "{id}");
            let again = cancel(id, Creator::Owner);
            assert_eq!(again, ScheduleResult::NotFound, "{id}");
            assert!(store.hooks().unwrap().is_empty(), "{id}");
        }
        assert_eq!(store.load().unwrap().len(), 2, "the schedules stay");
        std::fs::write(config.scheduler.root.join(HOOK_INDEX), "never sealed").unwrap();
        let unread = cancel("hk-any", Creator::Owner);
        assert_eq!(unread, ScheduleResult::ScheduleError);
    }

    /// An agent cancels no schedule and no hook of its own while it's on
    /// hold, and the owner does.
    #[test]
    fn what_is_on_hold_is_not_an_agents_to_cancel() {
        let (config, _dir, master) = claimed_then_died("cancel-held");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let ask = |op: &ScheduleOp, by| handle_schedule_op(&config, &master, op, now, by);
        let ending = Some(Ending::Stopped(SentTo::Website));
        for (id, state) in [
            ("sch-lost", OccurrenceState::Unknown { started: true }),
            ("sch-stopped", OccurrenceState::Stopped { started: true }),
            ("sch-ended", failed_as(ending)),
        ] {
            an_agents(&store, id, state);
            let cancel = ScheduleOp::Cancel { id: id.to_owned() };
            assert_eq!(ask(&cancel, Creator::Agent), ScheduleResult::Denied, "{id}");
            assert!(!store.cancel(id, Creator::Agent).unwrap(), "{id}");
            assert!(
                store.load().unwrap().iter().any(|kept| kept.id == id),
                "{id} went"
            );
            assert_eq!(
                ask(&cancel, Creator::Owner),
                ScheduleResult::Cancelled,
                "{id}"
            );
        }
        // Let go by the owner, it's the agent's again.
        let stopped = OccurrenceState::Stopped { started: true };
        an_agents(&store, "sch-again", stopped);
        let id = String::from("sch-again");
        assert_eq!(
            ask(&ScheduleOp::Resolve { id: id.clone() }, Creator::Owner),
            ScheduleResult::Resolved
        );
        assert_eq!(
            ask(&ScheduleOp::Cancel { id }, Creator::Agent),
            ScheduleResult::Cancelled
        );

        assert!(store.insert_hook(&hook_on_hold("hk-a")).unwrap());
        let cancel = HookOp::Cancel {
            id: String::from("hk-a"),
        };
        let ask_hook = || handle_hook_op(&config, &master, &cancel);
        assert_eq!(ask_hook(), HookResult::Denied);
        assert_eq!(store.held_hooks().unwrap().0.len(), 1, "it went");
        // One whose record is gone or can't be read may be on hold.
        let record = config.scheduler.root.join(hook_entry_name("hk-a"));
        let was = std::fs::read(&record).unwrap();
        std::fs::remove_file(&record).unwrap();
        assert_eq!(ask_hook(), HookResult::Denied);
        std::fs::write(&record, "never sealed").unwrap();
        assert_eq!(ask_hook(), HookResult::HookError);
        std::fs::write(&record, was).unwrap();
        assert!(store.mark_resolved("hk-a").unwrap());
        assert_eq!(ask_hook(), HookResult::Cancelled);
    }

    /// The owner marks a schedule whose task they wrote to keep running
    /// while they're away, and unmarks it (WO-070): a listing says which
    /// do, and the record moves on, so a tick that read it before has its
    /// claim refused. One an agent created isn't found, nor one whose task
    /// the owner didn't write (a space's task, or one stored before that
    /// was recorded), nor one that's gone; and a cell can't mark any.
    #[test]
    fn the_owner_marks_a_schedule_to_keep_running() {
        let (config, _dir, master) = claimed_then_died("keep-running");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let vault = SealedVault::open_in(
            &config.scheduler.root,
            &master,
            hatchling_vault::Store::SCHEDULES,
        )
        .unwrap();
        let stored = |id: &str| SealedScheduleStore::latest(&vault, id).unwrap().unwrap();
        let like = |id: &str, creator: Creator, task_shown: bool| {
            let mut schedule = stored("sch-b");
            schedule.id = id.to_owned();
            schedule.creator = creator;
            schedule.task_shown = task_shown;
            assert!(store.insert(&schedule).unwrap());
        };
        like("sch-mine", Creator::Owner, true);
        like("sch-agents", Creator::Agent, true);
        like("sch-unwritten", Creator::Owner, false);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let mark = |id: &str, on: bool, caller: Creator| {
            let op = ScheduleOp::KeepRunning {
                id: id.to_owned(),
                on,
            };
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        let revision = stored("sch-mine").ledger.revision;
        assert!(!summary(&stored("sch-mine")).keeps_running);
        assert_eq!(
            mark("sch-mine", true, Creator::Agent),
            ScheduleResult::Denied
        );
        assert!(!stored("sch-mine").keeps_running, "a cell marked it");
        assert_eq!(
            mark("sch-mine", true, Creator::Owner),
            ScheduleResult::KeepsRunning { on: true }
        );
        let marked = stored("sch-mine");
        assert!(marked.keeps_running && summary(&marked).keeps_running);
        assert_eq!(marked.ledger.revision, revision + 1);
        assert!(!stored("sch-b").keeps_running, "only the one named");
        // Marked again as it is, nothing's written.
        assert_eq!(
            mark("sch-mine", true, Creator::Owner),
            ScheduleResult::KeepsRunning { on: true }
        );
        assert_eq!(stored("sch-mine").ledger.revision, revision + 1);
        assert_eq!(
            mark("sch-mine", false, Creator::Owner),
            ScheduleResult::KeepsRunning { on: false }
        );
        assert!(!stored("sch-mine").keeps_running);
        assert_eq!(stored("sch-mine").ledger.revision, revision + 2);
        for id in ["sch-agents", "sch-unwritten", "sch-none"] {
            assert_eq!(mark(id, true, Creator::Owner), ScheduleResult::NotFound);
        }
        for id in ["sch-agents", "sch-unwritten"] {
            assert!(!stored(id).keeps_running, "{id} marked");
        }
    }

    /// The owner marks a fire of unknown outcome resolved, and the schedule
    /// resumes; or retries it, and it is due now as a new attempt (WO-025,
    /// part 2).
    #[test]
    fn the_owner_resolves_retries_and_dismisses() {
        let (config, _dir, master) = claimed_then_died("owner-ops");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        assert_eq!(store.hold_in_flight(None).unwrap().held, ["sch-a", "sch-b"]);
        let vault = SealedVault::open_in(
            &config.scheduler.root,
            &master,
            hatchling_vault::Store::SCHEDULES,
        )
        .unwrap();
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let op = |op: ScheduleOp, caller: Creator| {
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        let resolve = |id: &str| ScheduleOp::Resolve { id: id.to_owned() };
        let retry = |id: &str| ScheduleOp::Retry { id: id.to_owned() };
        // Resolved: the schedule resumes, its fire gone.
        assert_eq!(
            op(resolve("sch-a"), Creator::Owner),
            ScheduleResult::Resolved
        );
        assert_eq!(
            op(resolve("sch-a"), Creator::Owner),
            ScheduleResult::NotFound
        );
        assert_eq!(
            SealedScheduleStore::held_fire(&vault, "sch-a").unwrap(),
            None
        );
        // Retried: due now, as a new attempt.
        assert_eq!(op(retry("sch-b"), Creator::Owner), ScheduleResult::Retried);
        let retried = SealedScheduleStore::latest(&vault, "sch-b")
            .unwrap()
            .unwrap();
        assert_eq!(retried.next_due, now.as_second());
        assert!(retried.ledger.occurrence.is_none());
        assert!(
            !store.retry("sch-none", now).unwrap() && !store.mark_resolved("sch-none").unwrap()
        );
    }

    /// A run stopped for a secret holds what would run again on its own:
    /// the schedule whose fire it was, each follow-up it asked for that
    /// hasn't run, and a hook. The list says why a schedule is held, and the
    /// owner alone releases each, as they do a fire of unknown outcome.
    /// A held fire stays held: a claim settled late, or any other state
    /// written over it, is refused. Only the owner's resolve or retry frees
    /// it.
    #[test]
    fn a_held_fire_is_never_written_over() {
        let (config, _dir, master) = claimed_then_died("held-stays");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let stopped = OccurrenceState::Stopped { started: true };
        assert!(store.record("sch-a", 1_790_002_800, stopped).unwrap());
        let send = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let run = format!("run-held-{}", std::process::id());
        let scope = FollowupScope {
            root: config.scheduler.root.clone(),
            run: run.clone(),
            grants: send.clone(),
            channel: String::from("local"),
            depth: 0,
            ask: String::new(),
        };
        let asked_at = Timestamp::from_second(1_790_003_000).unwrap();
        let created =
            request_followup((&scope, None), &master, "check again", 600, &send, asked_at);
        release_followup(&run);
        let ScheduleResult::Created { id: held } = created else {
            unreachable!("a follow-up wasn't created");
        };
        assert_eq!(
            store.hold_asked_by(&run).unwrap(),
            std::slice::from_ref(&held)
        );
        // Nothing but the owner frees it: a claim settled late is refused.
        let fire = |id: &str| {
            let schedules = store.load().unwrap();
            let found = schedules.iter().find(|schedule| schedule.id == id);
            found.and_then(|schedule| schedule.ledger.occurrence.clone())
        };
        let due = fire(&held).map(|fire| fire.due).unwrap();
        assert!(!store.record(&held, due, OccurrenceState::Claimed).unwrap());
        assert!(
            !store
                .record("sch-a", 1_790_002_800, OccurrenceState::Running)
                .unwrap()
        );
        assert!(matches!(
            fire(&held).map(|fire| fire.state),
            Some(OccurrenceState::Stopped { started: false })
        ));
        assert!(matches!(
            fire("sch-a").map(|fire| fire.state),
            Some(OccurrenceState::Stopped { started: true })
        ));
        // Once the owner has retried it, the run's end doesn't hold it again.
        assert!(store.retry(&held, asked_at).unwrap());
        assert!(store.hold_asked_by(&run).unwrap().is_empty());
        assert!(fire(&held).is_none(), "it's theirs");
    }

    /// What a run asks to do later was asked in the chat it was asked in
    /// itself (WO-078): it keeps which, and what that was called when it was
    /// deleted since, as the schedule whose run asks does.
    #[test]
    fn a_follow_up_is_of_the_chat_its_run_was_asked_in() {
        let (config, _dir, master) = claimed_then_died("asked-in");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let send = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let asked = |run: &str, asked_in: Option<(&str, bool)>| {
            let scope = FollowupScope {
                root: config.scheduler.root.clone(),
                run: format!("{run}-{}", std::process::id()),
                grants: send.clone(),
                channel: String::from("local"),
                depth: 0,
                ask: String::new(),
            };
            let created = request_followup(
                (
                    &scope,
                    asked_in.map(|(chat, apart)| SideAsk {
                        chat,
                        apart,
                        back: None,
                    }),
                ),
                &master,
                "check again",
                600,
                &send,
                Timestamp::now(),
            );
            release_followup(&scope.run);
            let ScheduleResult::Created { id } = created else {
                unreachable!("a follow-up wasn't created");
            };
            let mut stored = store.load().unwrap().into_iter();
            stored.find(|stored| stored.id == id).unwrap().asked_in
        };
        assert_eq!(asked("run-of-main", None), None);
        let mut expected = AskedIn {
            chat_id: String::from("chat-1"),
            deleted: None,
            apart: Some(true),
            back: None,
        };
        let side = |apart| Some(("chat-1", apart));
        assert_eq!(asked("run-of-side", side(true)), Some(expected.clone()));
        for (anew, title) in [("chat-9", "Taxes"), ("chat-8", "Other")] {
            // Told once: a name it had after that isn't it.
            let ids = ("chat-1", String::from(anew));
            let told = store.chat_deleted(ids, title, (ChatMemory::Shared, false), &[]);
            told.unwrap();
        }
        expected.chat_id = String::from("chat-9");
        expected.deleted = Some(String::from("Taxes"));
        expected.back = Some(ComesBack {
            was: String::from("chat-1"),
            memory: ChatMemory::Shared,
            used_others: false,
        });
        // Each says how that chat was kept as it was asked itself (#1494).
        expected.apart = Some(false);
        assert_eq!(asked("run-after", side(false)), Some(expected));
        let other = asked("run-of-another", Some(("chat-2", false))).unwrap();
        assert_eq!(other.deleted, None);
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one store's holds, in order: each release acts on what the holds before it left"
    )]
    fn what_a_stopped_run_holds_waits_for_the_owner() {
        let (config, _dir, master) = claimed_then_died("owner-stopped");
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let stopped = OccurrenceState::Stopped { started: true };
        assert!(store.record("sch-a", 1_790_002_800, stopped).unwrap());
        let asked_at = Timestamp::from_second(1_790_003_000).unwrap();
        let send = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let asked = |run: &str| {
            let scope = FollowupScope {
                root: config.scheduler.root.clone(),
                run: run.to_owned(),
                grants: send.clone(),
                channel: String::from("local"),
                depth: 0,
                ask: String::new(),
            };
            let created =
                request_followup((&scope, None), &master, "check again", 600, &send, asked_at);
            release_followup(run);
            let ScheduleResult::Created { id } = created else {
                unreachable!("a follow-up wasn't created");
            };
            id
        };
        let stopped_run = format!("run-stopped-{}", std::process::id());
        let held = asked(&stopped_run);
        let free = asked(&format!("run-other-{}", std::process::id()));
        assert_eq!(
            store.hold_asked_by(&stopped_run).unwrap(),
            std::slice::from_ref(&held)
        );
        assert!(
            store.hold_asked_by(&stopped_run).unwrap().is_empty(),
            "held once"
        );
        let listed = list_schedules(
            &config,
            &master,
            &held_grants(&config),
            None,
            Creator::Owner,
        );
        let ScheduleResult::Listed { schedules, .. } = listed else {
            unreachable!("the owner's list wasn't given");
        };
        let shown = |id: &str| {
            schedules
                .iter()
                .find(|schedule| schedule.id == id)
                .and_then(|schedule| schedule.held)
        };
        assert_eq!(
            shown("sch-a"),
            Some(HeldFire {
                due: 1_790_002_800,
                started: true,
                stopped: true,
            })
        );
        assert_eq!(
            shown(&held),
            Some(HeldFire {
                due: asked_at.as_second() + 600,
                started: false,
                stopped: true,
            })
        );
        assert_eq!(shown(&free), None, "another run's follow-up is held");
        let hook = Hook {
            id: format!("{HOOK_ID_PREFIX}1"),
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("t"),
            grants: Vec::new(),
            channel: String::from("local"),
            held: false,
        };
        assert!(store.insert_hook(&hook).unwrap());
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let op = |op: ScheduleOp, caller: Creator| {
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        let resolve = |id: &str| ScheduleOp::Resolve { id: id.to_owned() };
        assert_eq!(
            op(resolve(&hook.id), Creator::Owner),
            ScheduleResult::NotFound,
            "a hook that isn't held"
        );
        assert!(store.hold_hook(&hook.id).unwrap());
        assert!(!store.hold_hook("hk-none").unwrap());
        assert!(store.hooks().unwrap().iter().all(|kept| kept.held));
        // A cell releases none of it.
        for id in ["sch-a", held.as_str(), hook.id.as_str()] {
            assert_eq!(op(resolve(id), Creator::Agent), ScheduleResult::Denied);
        }
        // The owner does: the schedule resumes, the hook fires again, and
        // the follow-up runs now.
        for id in ["sch-a", hook.id.as_str()] {
            assert_eq!(op(resolve(id), Creator::Owner), ScheduleResult::Resolved);
            assert_eq!(op(resolve(id), Creator::Owner), ScheduleResult::NotFound);
        }
        assert!(store.hooks().unwrap().iter().all(|kept| !kept.held));
        assert_eq!(
            op(ScheduleOp::Retry { id: held.clone() }, Creator::Owner),
            ScheduleResult::Retried
        );
        let vault = SealedVault::open_in(
            &config.scheduler.root,
            &master,
            hatchling_vault::Store::SCHEDULES,
        )
        .unwrap();
        let retried = SealedScheduleStore::latest(&vault, &held).unwrap().unwrap();
        assert_eq!(retried.next_due, now.as_second());
        assert!(retried.ledger.occurrence.is_none() && !retried.ledger.exhausted);
        let resumed = SealedScheduleStore::latest(&vault, "sch-a")
            .unwrap()
            .unwrap();
        assert!(resumed.ledger.occurrence.is_none());
    }

    /// Parked results (WO-025, part 2): listed with their ids, a page at
    /// a time, and dismissed, by the owner alone.
    #[test]
    fn the_owner_lists_and_dismisses_parked_results() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("owner-parked");
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let master = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&config.scheduler.root, &master);
        let now = Timestamp::from_second(1_790_010_000).unwrap();
        let op = |op: ScheduleOp, caller: Creator| {
            handle_schedule_op(&config, &master, &op, now, caller)
        };
        // Parked results: listed with their ids, and dismissed.
        let parked = Parked {
            schedule_id: String::from("sch-a"),
            channel: String::from("local"),
            text: String::from("kept"),
            due: 1,
            reason: String::from("a test"),
        };
        store.park(&parked).unwrap();
        // The next fire's, kept beside it.
        let mut next = parked;
        next.due = 2;
        store.park(&next).unwrap();
        assert_eq!(
            store
                .parked_with_ids()
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            ["parked-0", "parked-1"]
        );
        let listed = op(ScheduleOp::ListParked { after: None }, Creator::Owner);
        let ScheduleResult::Parked {
            parked: shown,
            next,
        } = listed
        else {
            unreachable!("{listed:?}");
        };
        assert_eq!(shown.len(), 2);
        assert_eq!(shown.first().map(|one| one.text.as_str()), Some("kept"));
        assert_eq!(next, None);
        let after = list_parked(&config, &master, Some("parked-0"));
        let ScheduleResult::Parked { parked: rest, .. } = after else {
            unreachable!("{after:?}");
        };
        assert_eq!(rest.first().map(|one| one.id.as_str()), Some("parked-1"));
        let dismiss = ScheduleOp::Dismiss {
            id: String::from("parked-0"),
        };
        assert_eq!(
            op(dismiss.clone(), Creator::Owner),
            ScheduleResult::Dismissed
        );
        assert_eq!(op(dismiss, Creator::Owner), ScheduleResult::NotFound);
        assert!(!store.dismiss("parked-9").unwrap());
        assert_eq!(store.parked().unwrap().len(), 1);
        assert_eq!(
            owned(Ok(true), ScheduleResult::Resolved, "test"),
            ScheduleResult::Resolved
        );
        assert_eq!(
            owned(
                Err(Error::ScheduleStore {
                    reason: String::new()
                }),
                ScheduleResult::Resolved,
                "test"
            ),
            ScheduleResult::ScheduleError
        );
    }

    /// A run's output is kept naming its run, and one kept before runs
    /// were named reads as none: the store reads old records still.
    #[test]
    fn a_kept_output_names_its_run_and_an_old_one_reads() {
        use hatchling_scheduler::Outcome;
        let old: Outcome = serde_json::from_str(r#"{"outcome":"output","text":"hi"}"#).unwrap();
        assert_eq!(
            old,
            Outcome::Output {
                text: String::from("hi"),
                run: None
            }
        );
        let named = Outcome::Output {
            text: String::from("hi"),
            run: Some(String::from("run-1")),
        };
        assert_eq!(
            serde_json::to_value(&named).unwrap(),
            serde_json::json!({"outcome": "output", "text": "hi", "run": "run-1"})
        );
        assert_eq!(
            serde_json::to_value(Outcome::Output {
                text: String::from("hi"),
                run: None
            })
            .unwrap(),
            serde_json::json!({"outcome": "output", "text": "hi"})
        );
    }

    /// What was asked for in a side chat is given to no run where it's told of
    /// in the main one, whatever was said there before (#1494).
    #[test]
    fn whats_asked_for_in_a_chat_is_given_to_no_run_elsewhere() {
        let asked = AskedIn {
            chat_id: String::from("chat-1"),
            deleted: None,
            apart: None,
            back: None,
        };
        let aside = HubDelivery::new(None).answering((None, true), "", |main, _| {
            let elsewhere = main.answering((Some(&asked), true), "", |main, _| main.aside);
            (main.aside, elsewhere)
        });
        assert_eq!(aside, (false, true));
    }
}
