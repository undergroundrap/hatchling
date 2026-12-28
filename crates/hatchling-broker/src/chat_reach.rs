//! What a run is given of what's outside the chat it's for (WO-082).
//!
//! The owner sets for each side chat whether it shares what Hatchling
//! remembers ([`ChatMemory`]). A run started for a separate one is given its
//! chat's own memory in place of the shared one, and none of the owner's
//! goals. What such a chat has done later, by a schedule or a follow-up, runs
//! in no chat: it's given neither memory.
//!
//! The owner may pick chats that a separate one can read too (#1494): what
//! each pick gives is [`crate::chat_picks`]'s. It's the chat's own run that
//! reads them, never what the chat asked to be done later. A run writes in one
//! place all the same, its chat's own.
//!
//! The setting is read here and nowhere else to decide that, once as the run
//! starts, and once more when a change of it would find the run and stop it
//! ([`Given::look_again`]). Neither the agent nor its session can name it.

use hatchling_core::ScheduleGrant;
use hatchling_core::ui::ChatMemory;
use hatchling_scheduler::{Past, RunRequest};
use hatchling_vault::OpensStores;

use crate::chat_picks::Picks;
use crate::config::{Config, OwnMemory};
use crate::conversation_store::ConversationStore;
use crate::conversation_store::side::Listed;
use crate::held_check::HeldHit;

/// What a run reaches outside its chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reach {
    /// What every chat shares, as far as its grants go. For a subagent: what
    /// its parent has, as nothing is taken from it here.
    Shared,
    /// Nothing but what the owner picked for its chat, only to be read.
    Separate(Picks),
}

impl Reach {
    /// Whether it's a separate chat's, whatever that may read.
    pub(crate) const fn is_separate(&self) -> bool {
        match self {
            Self::Shared => false,
            Self::Separate(_) => true,
        }
    }

    /// What a run for `request` may read of other chats: only a separate
    /// chat's own run has any.
    pub(crate) fn uses(&self, request: &RunRequest) -> Picks {
        match self {
            Self::Separate(picks) if request.chat => picks.clone(),
            Self::Separate(_) | Self::Shared => Picks::default(),
        }
    }

    /// `request`, with only the grants a run that reaches this much has: a
    /// separate chat's own run keeps its memory's, for its own memory.
    pub(crate) fn cut(&self, mut request: RunRequest) -> RunRequest {
        if self.is_separate() {
            let chat = request.chat;
            request.grants.retain(|grant| match about(grant) {
                None => true,
                Some(About::Memory) => chat,
                Some(About::Goals) => false,
            });
        }
        request
    }

    /// The memory of its own a run for `request` has in place of the shared
    /// one: only a separate chat's run has one.
    pub(crate) fn own(&self, config: &Config, request: &RunRequest) -> Option<OwnMemory> {
        let chat = request.side.as_ref().filter(|_| request.chat)?;
        self.is_separate().then(|| OwnMemory {
            conversation: config.scheduler.conversation.clone(),
            chat: chat.clone(),
        })
    }

    /// Of `grants`, those a run may give what it asks to be done later, which
    /// has no chat: from a separate one, neither memory nor goals.
    pub(crate) fn later(&self, mut grants: Vec<ScheduleGrant>) -> Vec<ScheduleGrant> {
        if self.is_separate() {
            grants.retain(|grant| about(grant).is_none());
        }
        grants
    }
}

/// What about the owner, told outside a chat, a grant is for.
enum About {
    /// What's remembered, which a separate chat has its own of.
    Memory,
    /// Their goals, and what they track.
    Goals,
}

/// What of that `grant` is for, if it is.
const fn about(grant: &ScheduleGrant) -> Option<About> {
    match grant {
        ScheduleGrant::Memory { .. } => Some(About::Memory),
        ScheduleGrant::Goals { .. } => Some(About::Goals),
        ScheduleGrant::Vault { .. }
        | ScheduleGrant::Egress { .. }
        | ScheduleGrant::ChannelSend { .. } => None,
    }
}

/// What a run was given as it started, and where that's read.
pub(crate) struct Given<'k> {
    config: &'k Config,
    keys: &'k dyn OpensStores,
    /// The side chat it was asked for in, if in one.
    side: Option<String>,
    /// Whether it's that chat's own run, there with its owner.
    chat: bool,
    /// What the list said that it reaches.
    listed: Reach,
    /// What it does: nothing, when it's given what was said in its chat while
    /// that was separate, though the list says by now that it shares.
    reach: Reach,
    /// [`Self::asks_apart`].
    asks_apart: bool,
    /// [`Self::used_others`].
    used_others: bool,
}

impl std::fmt::Debug for Given<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Given")
            .field("reach", &self.reach)
            .finish_non_exhaustive()
    }
}

impl<'k> Given<'k> {
    /// What a run for `request` is given if it starts now.
    pub(crate) fn now(config: &'k Config, keys: &'k dyn OpensStores, request: &RunRequest) -> Self {
        let (side, chat) = (request.side.clone(), request.chat);
        let (listed, used_others) = listed(config, keys, side.as_deref(), chat);
        let reach = match request.past {
            Past::Shared | Past::Unknown => listed.clone(),
            // What it's given was said while its chat was separate, so it's
            // that chat's own still. Sharing, the chat has no picks.
            Past::Apart if listed.is_separate() => listed.clone(),
            Past::Apart => Reach::Separate(Picks::default()),
        };
        Self {
            config,
            keys,
            side,
            chat,
            listed,
            asks_apart: request.past == Past::Unknown || reach.is_separate(),
            used_others,
            reach,
        }
    }

    /// Whether what it asks to be done later is noted as a separate chat's:
    /// also when that isn't known, whatever its chat is now (#1494).
    pub(crate) const fn asks_apart(&self) -> bool {
        self.asks_apart
    }

    /// Whether it's the own run of a chat that reads others, or did before
    /// (#1494): what it knows may be from them, whatever that chat is now.
    pub(crate) const fn used_others(&self) -> bool {
        self.used_others
    }

    /// What it reaches.
    pub(crate) const fn reach(&self) -> &Reach {
        &self.reach
    }

    /// Stops the run in `cell`, which ends on `hit`, if what its chat shares, or
    /// may read of others, was changed since it was read for it. What it had
    /// asked to do later is held for the owner, as when that change finds the
    /// run itself.
    ///
    /// Called once the run is known as its chat's: a change from then on finds
    /// it and stops it itself. One that came after the run's setting was read,
    /// and before it was known, found no run to stop.
    pub(crate) fn look_again(&self, cell: &str, hit: &HeldHit) {
        let now = reach_of(self.config, self.keys, self.side.as_deref(), self.chat);
        if now != self.listed {
            tracing::info!(
                "what a side chat shares was changed as its run started: the run is stopped"
            );
            hit.stop();
            let stopped = [cell.to_owned()];
            let scheduler = &self.config.scheduler;
            crate::schedule_ops::hold_asked_by_each(scheduler, self.keys, &stopped);
        }
    }
}

/// Whether the chat `side`, the main one when none, is kept separate now, as
/// its own run would find.
pub(crate) fn is_separate(config: &Config, keys: &dyn OpensStores, side: Option<&str>) -> bool {
    reach_of(config, keys, side, true).is_separate()
}

/// What a run asked for in the chat `side`, the main one when none, reaches
/// now: that chat's own run when `chat`, and otherwise one that chat asked to
/// be done later.
///
/// Only a line that plainly says its chat shares does ([`ChatMemory`]), and a
/// list that can't be read says that of none. One that reads without the chat
/// says that it was deleted: it has no run of its own to come, and what it
/// asked for goes on as it was approved.
fn reach_of(config: &Config, keys: &dyn OpensStores, side: Option<&str>, chat: bool) -> Reach {
    listed(config, keys, side, chat).0
}

/// [`reach_of`], and whether it's the own run of a chat that the list says
/// reads others, or did before: of one it can't say, it may have.
fn listed(
    config: &Config,
    keys: &dyn OpensStores,
    side: Option<&str>,
    chat: bool,
) -> (Reach, bool) {
    let Some(side) = side else {
        return (Reach::Shared, false);
    };
    let listed = ConversationStore::of(config, keys)
        .ok_or_else(|| String::from("no conversation is kept"))
        .and_then(|store| store.side_chats());
    let chats = match listed {
        Ok(chats) => chats,
        Err(error) => {
            tracing::error!(%error, "what a side chat shares can't be read: its run is given nothing from outside it");
            return (Reach::Separate(Picks::default()), chat);
        }
    };
    let mut its = chats.iter().filter(|listed| listed.id == side);
    let used_others = its.all(|listed| listed.used_others || !listed.uses.is_empty());
    (reach_in(&chats, side, chat), chat && used_others)
}

/// [`reach_of`], of the side chat `side`, as `chats`, the list, says.
pub(crate) fn reach_in(chats: &[Listed], side: &str, chat: bool) -> Reach {
    let memory = chats
        .iter()
        .find(|listed| listed.id == side)
        .map(|listed| listed.memory);
    match memory {
        Some(ChatMemory::Shared) => Reach::Shared,
        None if !chat => Reach::Shared,
        Some(ChatMemory::Separate) if chat => {
            Reach::Separate(crate::chat_picks::picks_in(chats, side))
        }
        Some(ChatMemory::Separate) | None => Reach::Separate(Picks::default()),
    }
}

#[cfg(test)]
#[path = "chat_reach_tests.rs"]
mod tests;
