//! What the owner does with their side chats in the app (WO-078): list them,
//! open one, call it something else, set what it shares (WO-082), delete it.
//!
//! Each needs the owner's own grants, which [`crate::api_ops::Ops`] checks
//! first: no cell reaches any of this. Every app is told that the list
//! changed, and reads it again; no title is on the stream.

use hatchling_core::ui::{SideChatOp, SideChatRefusal, SideChatResult, SideChatView, UiEventBody};
use hatchling_scheduler::Timestamp;

use crate::api_ops::LOCAL_CHAT;
use crate::api_stream::Bus;
use crate::conversation_store::side::{Listed, MOST, MOST_TITLE_CHARS, Refused, SideChats, Titled};

impl From<Listed> for SideChatView {
    fn from(chat: Listed) -> Self {
        Self {
            chat_id: chat.id,
            title: chat.title,
            opened_at: u64::try_from(chat.opened_at).unwrap_or(0),
            memory: chat.memory,
            uses: chat.uses,
            used_others: chat.used_others,
            schedules: None,
        }
    }
}

/// Does `op` on the owner's side chats `sides`, telling the apps on `bus`.
pub(crate) fn handle(
    sides: Option<&SideChats<'_>>,
    bus: &std::sync::Arc<Bus>,
    op: &SideChatOp,
) -> SideChatResult {
    let done = sides
        .ok_or(Refused::Off)
        .and_then(|sides| act(sides, bus, op));
    match done {
        Ok(result) => {
            if !matches!(op, SideChatOp::List) {
                bus.push(Timestamp::now().to_string(), UiEventBody::ChatsChanged {});
            }
            result
        }
        Err(refused) => {
            if let Refused::Store(error) = &refused {
                tracing::error!(%error, "what the owner asked of their side chats couldn't be done");
            }
            let (reason, said) = why(&refused);
            SideChatResult::Refused { reason, said }
        }
    }
}

fn act(
    sides: &SideChats<'_>,
    bus: &std::sync::Arc<Bus>,
    op: &SideChatOp,
) -> Result<SideChatResult, Refused> {
    match op {
        SideChatOp::List => {
            let listed = sides.list()?.into_iter().map(SideChatView::from);
            let mut chats: Vec<_> = listed.collect();
            if let Some(schedules) = sides.schedules() {
                for chat in &mut chats {
                    let its = schedules.iter().filter(|(id, _)| *id == chat.chat_id);
                    chat.schedules = Some(its.map(|(_, its)| its.clone()).collect());
                }
            }
            Ok(SideChatResult::Listed { chats })
        }
        SideChatOp::Open { title, memory } => {
            let (side, listed) = sides.open_listed(title, *memory)?;
            crate::api_ops::keep_side_for_the_app(&side, bus);
            tracing::info!("the owner opened a side chat");
            Ok(SideChatResult::Opened {
                chat: listed.into(),
            })
        }
        SideChatOp::Rename { chat_id, .. }
        | SideChatOp::SetMemory { chat_id, .. }
        | SideChatOp::Delete { chat_id, .. }
            if chat_id == LOCAL_CHAT =>
        {
            Err(Refused::MainChat)
        }
        SideChatOp::Rename { chat_id, title } => Ok(SideChatResult::Renamed {
            chat: sides.rename(chat_id, title)?.into(),
        }),
        SideChatOp::SetMemory {
            chat_id,
            memory,
            uses,
        } => {
            let (chat, left) = sides.set_memory(chat_id, *memory, uses)?;
            tracing::info!(memory = ?chat.memory, uses = chat.uses.len(), left = left.len(), "the owner set what a side chat shares and uses");
            Ok(SideChatResult::MemorySet {
                chat: chat.into(),
                left,
            })
        }
        SideChatOp::Delete { chat_id, cancel } => {
            let cancelled = sides.remove(chat_id, cancel)?;
            tracing::info!(cancelled, "the owner deleted a side chat");
            Ok(SideChatResult::Deleted {
                chat_id: chat_id.clone(),
            })
        }
    }
}

/// Why it wasn't done, and what the owner is told.
fn why(refused: &Refused) -> (SideChatRefusal, String) {
    match refused {
        Refused::Title => (
            SideChatRefusal::Title,
            format!("A chat's name is one line, of 1 to {MOST_TITLE_CHARS} characters."),
        ),
        Refused::Full => (
            SideChatRefusal::Full,
            format!(
                "You have {MOST} side chats, as many as there can be. Delete one to open another."
            ),
        ),
        Refused::Going => (
            SideChatRefusal::Failed,
            String::from(
                "Too many chats you deleted are still being removed, so no other can be opened. Hatchling tries again when it next starts, and its log says why.",
            ),
        ),
        Refused::Unknown => (
            SideChatRefusal::Unknown,
            String::from("That chat isn't there any more."),
        ),
        Refused::MainChat => (
            SideChatRefusal::MainChat,
            String::from(
                "The main chat is always there, and always shared: it can't be renamed, deleted or kept separate.",
            ),
        ),
        Refused::Unreadable => (
            SideChatRefusal::Unreadable,
            String::from(
                "Your list of side chats can't be read, so none can be shown, opened or deleted. The main chat works. `sudo hatchling-broker doctor` says what to do.",
            ),
        ),
        Refused::Off => (
            SideChatRefusal::Off,
            String::from("There's only the main chat here: this Hatchling keeps no conversations."),
        ),
        Refused::Store(_) => (
            SideChatRefusal::Failed,
            String::from("That couldn't be saved, so nothing changed. The broker's log says why."),
        ),
        Refused::PickUsesOthers(Titled(title)) => (
            SideChatRefusal::PickUsesOthers,
            format!(
                "“{title}” uses other chats itself, so no chat can use it. Take those away there first."
            ),
        ),
        Refused::IsPicked(Titled(title)) => (
            SideChatRefusal::IsPicked,
            format!(
                "“{title}” uses this chat, so this one can't use others. Take it away there first."
            ),
        ),
        Refused::NoSuchPick => (
            SideChatRefusal::NoSuchPick,
            String::from("A chat you picked isn't there any more, or it's this one. Pick again."),
        ),
        Refused::NotSeparate => (
            SideChatRefusal::NotSeparate,
            String::from("Only a chat kept separate can use others."),
        ),
    }
}

#[cfg(test)]
#[path = "chat_ops_tests.rs"]
mod tests;
