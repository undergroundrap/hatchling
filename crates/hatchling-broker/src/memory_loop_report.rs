//! What the owner's Memory page says of the memory loop (WO-058 slice 3):
//! what its last run that applied did, the owner's switch for it, and what
//! it may read (#806).
//!
//! And that its last try came to nothing ([`crate::memory_nothing`], #1539).
//!
//! Both are kept in the sealed schedule store, so answering needs its key:
//! the loop's state ([`crate::memory_apply::state`]) and the background
//! clock's ([`crate::background_ops`]). Never what the loop read or wrote,
//! only its counts.
//!
//! How many messages wait, because they went to another model server than
//! the one in use ([`crate::background_reads`]), is counted as it's asked.

use hatchling_core::ui::{KeptOp, KeptResult, LoopReport};
use hatchling_vault::OpensStores;

use crate::Config;
use crate::memory_loop::LOOP;

/// What the owner asked of the memory loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked<'a> {
    /// What it last did.
    Report,
    /// Let it give this model server any message, or not (#806).
    Reads(&'a str, bool),
    /// Turn it on or off.
    Switch(bool),
    /// Run it now (#846).
    Now,
}

/// Answers the owner's `op` on their memory, with `key` to the schedule
/// store.
///
/// `loop`, `set_loop`, `set_loop_reads` and `run_loop` are answered here,
/// every other op as [`crate::memory_keep::handle_kept_op`] answers it.
#[must_use]
pub fn handle(config: &Config, key: &dyn OpensStores, op: &KeptOp) -> KeptResult {
    handle_op(config, key, op)
}

/// Forgets the owner's memory `id` for good, by their press in the app, and
/// with it their messages that say it (WO-081), and what asks on their
/// Memory page to remember it (#1504): that's told in the chat, whatever this
/// is answered to.
/// What a separate chat has for itself takes nothing off the page, which is of
/// what every chat shares (WO-082). In one that reads others, they're told
/// there which of those may still have it (#1494): each, when what it said
/// couldn't be read.
fn forget(config: &Config, key: &dyn OpensStores, id: &str) -> KeptResult {
    let words = crate::memory_keep::words_of(config, id);
    let its = crate::memory_keep::config_of_its_chat(config, id);
    let forgot = tidied(config, key, id);
    if forgot != KeptResult::FORGOTTEN {
        return forgot;
    }
    // With words that couldn't be read, one that says it may be left.
    let says = words.as_deref().unwrap_or_default();
    let went = if crate::memory_keep::is_of_a_chat(id) {
        crate::said::forget_of_chat(config, key, says)
    } else {
        crate::said::forget_with(config, key, says, &[], &crate::said_finds::Finds::All)
    };
    let told = crate::said::told_of(went.asks);
    if !told.is_empty() {
        crate::approval_board::board(config)
            .tell_owner(&format!("You had something forgotten.{told}"));
    }
    if let Some(its) = its {
        let still = crate::chat_picks::Still::of_owner(&its, key, words.as_deref());
        let still = still.told_of_theirs();
        let chat = its.memory.own.as_ref().map(|own| own.chat.as_str());
        if !still.is_empty() {
            crate::approval_board::board(config).tell_in(
                chat,
                &format!("You had something forgotten in this chat.{still}"),
            );
        }
    }
    KeptResult::Forgotten {
        messages: went.messages,
        alike: went.alike,
        unread: went.unread || words.is_none(),
        stayed: crate::said_ops::that_fit(&went.stayed, crate::memory_keep::PAGE_BYTES),
    }
}

/// Forgets the owner's memory `id` for good, chosen from a tidy (WO-062):
/// one no longer worth keeping, or said twice. What they wrote stays, since
/// they didn't ask that it be forgotten.
pub(crate) fn tidied(config: &Config, key: &dyn OpensStores, id: &str) -> KeptResult {
    let op = KeptOp::Forget { id: id.to_owned() };
    let forgot = crate::memory_keep::handle_kept_op(config, &op);
    // The loop reads nothing of a separate chat's (WO-082): what's forgotten
    // in one curates nothing it keeps.
    if forgot == KeptResult::FORGOTTEN && !crate::memory_keep::is_of_a_chat(id) {
        crate::memory_curated::mark_now(config, key);
    }
    forgot
}

fn handle_op(config: &Config, key: &dyn OpensStores, op: &KeptOp) -> KeptResult {
    let asked = match op {
        KeptOp::Loop => Asked::Report,
        KeptOp::SetLoop { on } => Asked::Switch(*on),
        KeptOp::SetLoopReads { server, on } => Asked::Reads(server, *on),
        KeptOp::RunLoop => Asked::Now,
        KeptOp::List { .. }
        | KeptOp::Confirm { .. }
        | KeptOp::Mode
        | KeptOp::SetMode { .. }
        | KeptOp::Usage
        | KeptOp::RecentlyForgotten { .. }
        | KeptOp::Restore { .. }
        | KeptOp::Document => return crate::memory_keep::handle_kept_op(config, op),
        // A forget and a save are the owner curating their memory (#866):
        // what's kept without them must rest on words said after.
        KeptOp::Forget { id } => return forget(config, key, id),
        KeptOp::SaveDocument {
            text,
            version,
            confirm,
        } => {
            let saved = crate::memory_document::save(config, key, text, version, *confirm);
            if matches!(saved, KeptResult::Saved { .. }) {
                crate::memory_curated::mark_now(config, key);
            }
            return saved;
        }
    };
    if config.memory.root.as_os_str().is_empty() {
        return KeptResult::Off;
    }
    // With no schedule store there's no clock: the loop never runs.
    if !config.scheduler.enabled() {
        if asked != Asked::Report {
            tracing::error!("the memory loop can't be switched or run: there's no schedule store");
            return KeptResult::Failed;
        }
        return KeptResult::Loop {
            report: Box::default(),
        };
    }
    let store = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, key);
    let clock = match asked {
        Asked::Report => store.read(),
        Asked::Reads(server, on) => {
            if let Err(error) = crate::background_reads::set(&config.scheduler, server, on) {
                tracing::error!(%error, "what the memory loop may read couldn't be kept");
                return KeptResult::Failed;
            }
            store.read()
        }
        Asked::Switch(on) => crate::background_ops::set_loop_on(&config.scheduler, key, LOOP, on),
        // Off, it isn't made due: the answer says it's off.
        Asked::Now => store.read().and_then(|clock| {
            if clock.on(LOOP) {
                let now = hatchling_scheduler::Timestamp::now().as_second();
                crate::background_ops::run_now(&config.scheduler, key, LOOP, now)
            } else {
                Ok(clock)
            }
        }),
    };
    let clock = match clock {
        Ok(clock) => clock,
        Err(error) => {
            tracing::error!(%error, "the memory loop's switch couldn't be read or set");
            return KeptResult::Failed;
        }
    };
    let ran = match crate::memory_apply::state(&config.scheduler, key) {
        Ok(ran) => ran,
        Err(error) => {
            tracing::error!(%error, "the memory loop's last run couldn't be read");
            return KeptResult::Failed;
        }
    };
    let model = crate::model_choice::server(&config.scheduler);
    let reader = crate::background_reads::Reader::at(&config.scheduler, model.endpoint.as_deref());
    let elsewhere = elsewhere(config, key, &ran, &reader);
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    KeptResult::Loop {
        report: Box::new(LoopReport {
            on: clock.on(LOOP),
            last_run: ran.last_run,
            merged: count(ran.applied.merged),
            corrected: count(ran.applied.corrected),
            kept: count(ran.applied.kept),
            asked: count(ran.applied.asked),
            waiting: count(ran.applied.waiting),
            elsewhere: elsewhere.map(count),
            server: reader.elsewhere().map(str::to_owned),
            reads_all: reader.allowed(),
            dropped: ran.applied.reasons,
            more: ran.more,
            answers: ran.applied.answers,
            failed: crate::memory_nothing::said(config, key, &ran, &clock),
            left: ran.left,
        }),
    }
}

/// How many messages the loop, in `state`, hasn't read because they went to
/// another model server than `reader`'s: none when they can't be read
/// (logged).
fn elsewhere(
    config: &Config,
    key: &dyn OpensStores,
    state: &crate::memory_apply::LoopState,
    reader: &crate::background_reads::Reader,
) -> Option<usize> {
    let Some(store) = crate::conversation_store::ConversationStore::of(config, key) else {
        return Some(0);
    };
    let read = store
        .for_loop()
        .and_then(|exchanges| Ok((exchanges, store.last_number()?)));
    let (exchanges, last) = match read {
        Ok(read) => read,
        Err(error) => {
            tracing::error!(%error, "what the memory loop hasn't read couldn't be counted");
            return None;
        }
    };
    let unread = state.clone().of(last).unread(exchanges);
    Some(
        unread
            .iter()
            .filter(|(_, read)| !reader.may_read(&read.server))
            .count(),
    )
}

#[cfg(test)]
#[path = "memory_loop_report_tests.rs"]
mod tests;
