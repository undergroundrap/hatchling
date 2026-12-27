//! What a run is given of what's outside the chat it's for (WO-082).
//!
//! The owner sets for each side chat whether it shares what Hatchling
//! remembers ([`ChatMemory`]). A run started for a separate one is given its
//! chat's own memory in place of the shared one, and none of the owner's
//! goals. What such a chat has done later, by a schedule or a follow-up, runs
//! in no chat: it's given neither memory.
//!
//! The setting is read here and nowhere else to decide that, once as the run
//! starts, and once more when a change of it would find the run and stop it
//! ([`Given::look_again`]). Neither the agent nor its session can name it.

use hatchling_core::ScheduleGrant;
use hatchling_core::ui::ChatMemory;
use hatchling_scheduler::{Past, RunRequest};
use hatchling_vault::OpensStores;

use crate::config::{Config, OwnMemory};
use crate::conversation_store::ConversationStore;
use crate::held_check::HeldHit;

/// What a run reaches outside its chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// What every chat shares, as far as its grants go. For a subagent: what
    /// its parent has, as nothing is taken from it here.
    Shared,
    /// Nothing.
    Separate,
}

impl Reach {
    /// `request`, with only the grants a run that reaches this much has: a
    /// separate chat's own run keeps its memory's, for its own memory.
    pub(crate) fn cut(self, mut request: RunRequest) -> RunRequest {
        if self == Self::Separate {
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
    pub(crate) fn own(self, config: &Config, request: &RunRequest) -> Option<OwnMemory> {
        let chat = request.side.as_ref().filter(|_| request.chat)?;
        (self == Self::Separate).then(|| OwnMemory {
            conversation: config.scheduler.conversation.clone(),
            chat: chat.clone(),
        })
    }

    /// Of `grants`, those a run may give what it asks to be done later, which
    /// has no chat: from a separate one, neither memory nor goals.
    pub(crate) fn later(self, mut grants: Vec<ScheduleGrant>) -> Vec<ScheduleGrant> {
        if self == Self::Separate {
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
        let listed = reach_of(config, keys, side.as_deref(), chat);
        let reach = match request.past {
            Past::Shared | Past::Unknown => listed,
            Past::Apart => Reach::Separate,
        };
        let may_be_apart =
            request.past == Past::Unknown && is_separate(config, keys, side.as_deref());
        Self {
            config,
            keys,
            side,
            chat,
            listed,
            reach,
            asks_apart: may_be_apart || reach == Reach::Separate,
        }
    }

    /// Whether what it asks to be done later is noted as a separate chat's:
    /// also when its chat is gone, and may have been one.
    pub(crate) const fn asks_apart(&self) -> bool {
        self.asks_apart
    }

    /// What it reaches.
    pub(crate) const fn reach(&self) -> Reach {
        self.reach
    }

    /// Stops the run in `cell`, which ends on `hit`, if what its chat shares
    /// was changed since it was read for it. What it had asked to do later is
    /// held for the owner, as when that change finds the run itself.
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
    reach_of(config, keys, side, true) == Reach::Separate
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
    let Some(side) = side else {
        return Reach::Shared;
    };
    let listed = ConversationStore::of(config, keys)
        .ok_or_else(|| String::from("no conversation is kept"))
        .and_then(|store| store.side_chats());
    let chats = match listed {
        Ok(chats) => chats,
        Err(error) => {
            tracing::error!(%error, "what a side chat shares can't be read: its run is given nothing from outside it");
            return Reach::Separate;
        }
    };
    let memory = chats
        .iter()
        .find(|listed| listed.id == side)
        .map(|listed| listed.memory);
    match memory {
        Some(ChatMemory::Shared) => Reach::Shared,
        None if !chat => Reach::Shared,
        Some(ChatMemory::Separate) | None => Reach::Separate,
    }
}

#[cfg(test)]
#[path = "chat_reach_tests.rs"]
mod tests;
