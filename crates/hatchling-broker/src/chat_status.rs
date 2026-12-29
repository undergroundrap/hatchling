//! What the owner's app is told each of their chats does (#1414, WO-078).
//!
//! A chat works from when a message of its own is to be answered until the
//! run for it is over, by its hub's word, and is idle otherwise. No reply
//! says so: any may be a schedule's.
//!
//! The chats have one run at a time, so a message may wait for another
//! chat's. Its chat still works, and says which one it waits for: the owner
//! can go there and stop that run. What one chat waits for changes with what
//! another does, so all of them are worked out each time one says something,
//! and each is told only when it has something new to say.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_channel::Now;
use hatchling_core::ui::{AgentState, UiEventBody};

use crate::api_ops::{LOCAL_CHAT, status_detail};

/// What a chat does: the message it works on, and the chat whose run that
/// message waits for, if it does. None is idle.
type Does = Option<(String, Option<String>)>;

/// One chat, as its hub last said.
#[derive(Debug, Default)]
struct Of {
    /// The message being answered, and whether a run took it.
    now: Option<(String, bool)>,
    /// What the app was last told, if anything was.
    told: Option<Does>,
}

/// What each chat's app was told it does.
#[derive(Debug, Default)]
pub(crate) struct Statuses(Mutex<BTreeMap<String, Of>>);

impl Statuses {
    /// Of no chat yet.
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<String, Of>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The chat `id` is watched from now on: what it does is said again,
    /// whatever was, as an app may still show what it did before.
    pub(crate) fn watched(&self, id: &str) {
        self.held().insert(id.to_owned(), Of::default());
    }

    /// The chat `id` answers `now`. Each chat whose status that changes is
    /// `say`ed, in one order for all who are told.
    pub(crate) fn tell(&self, id: &str, now: Option<Now<'_>>, say: impl FnMut(UiEventBody)) {
        let answers = |chats: &mut BTreeMap<String, Of>| {
            if let Some(chat) = chats.get_mut(id) {
                chat.now = now.map(|now| (now.text.to_owned(), now.taken));
            }
        };
        say_changed(&mut self.held(), answers, say);
    }

    /// The owner deleted what they said in the chat `id`, or with none in every
    /// one: where the status of what it works on `goes`, it says it no more.
    pub(crate) fn unsay(&self, id: Option<&str>, goes: impl Fn(&str) -> bool) {
        for (chat, of) in self.held().iter_mut() {
            if id.is_some_and(|id| id != chat) {
                continue;
            }
            let now = of.now.iter_mut().map(|(text, _)| text);
            let told = of.told.iter_mut().flatten().map(|(text, _)| text);
            for text in now.chain(told) {
                if goes(&status_detail(text)) {
                    text.clear();
                }
            }
        }
    }

    /// The chat `id` is gone: nothing more is said of it, and none waits for
    /// it.
    pub(crate) fn forget(&self, id: &str, say: impl FnMut(UiEventBody)) {
        let gone = |chats: &mut BTreeMap<String, Of>| drop(chats.remove(id));
        say_changed(&mut self.held(), gone, say);
    }
}

/// `say`s what each of `chats` does once `change` is made, when that isn't
/// what was said last.
fn say_changed(
    chats: &mut BTreeMap<String, Of>,
    change: impl FnOnce(&mut BTreeMap<String, Of>),
    mut say: impl FnMut(UiEventBody),
) {
    change(chats);
    let runs = chats
        .iter()
        .find(|(_, chat)| chat.now.as_ref().is_some_and(|(_, taken)| *taken))
        .map(|(id, _)| id.clone());
    for (id, chat) in chats.iter_mut() {
        let does: Does = chat.now.as_ref().map(|(text, taken)| {
            let waits_for = runs.clone().filter(|_| !taken);
            (text.clone(), waits_for)
        });
        if chat.told.as_ref() != Some(&does) {
            say(status(id, does.as_ref()));
            chat.told = Some(does);
        }
    }
}

/// The event saying the chat `id` `does` so.
fn status(id: &str, does: Option<&(String, Option<String>)>) -> UiEventBody {
    UiEventBody::AgentStatus {
        state: does.map_or(AgentState::Idle, |_| AgentState::Working),
        detail: does
            .map(|(text, _)| status_detail(text))
            .unwrap_or_default(),
        chat_id: (id != LOCAL_CHAT).then(|| id.to_owned()),
        waits_for: does.and_then(|(_, waits_for)| waits_for.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was said since the last look: the chat, what it works on and
    /// what that waits for.
    type Said = Vec<(Option<String>, String, Option<String>)>;

    fn after(act: impl FnOnce(&mut dyn FnMut(UiEventBody))) -> Said {
        let mut said = Vec::new();
        act(&mut |body| {
            if let UiEventBody::AgentStatus {
                state,
                detail,
                chat_id,
                waits_for,
            } = body
            {
                assert_eq!(state == AgentState::Idle, detail.is_empty());
                said.push((chat_id, detail, waits_for));
            }
        });
        said
    }

    fn row(chat: Option<&str>, detail: &str, waits_for: Option<&str>) -> Said {
        vec![(
            chat.map(str::to_owned),
            detail.to_owned(),
            waits_for.map(str::to_owned),
        )]
    }

    const fn waits(text: &str) -> Now<'_> {
        Now { text, taken: false }
    }

    const fn taken(text: &str) -> Now<'_> {
        Now { text, taken: true }
    }

    /// The main chat alone is told of as it was before there were others: a
    /// message once from when it waits until its run is over, and never what
    /// it waits for.
    #[test]
    fn the_main_chat_alone_says_what_it_always_did() {
        let of = Statuses::new();
        of.watched(LOCAL_CHAT);
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, None, say)),
            row(None, "", None)
        );
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(waits("one")), say)),
            row(None, "one", None)
        );
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(taken("one")), say)),
            []
        );
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(waits("two")), say)),
            row(None, "two", None)
        );
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, None, say)),
            row(None, "", None)
        );
        assert_eq!(after(|say| of.tell(LOCAL_CHAT, None, say)), []);
        of.watched(LOCAL_CHAT);
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, None, say)),
            row(None, "", None),
            "watched again, it's said again"
        );
    }

    /// What's deleted in one chat is let go of there: another that works on
    /// the same words keeps them, until all is deleted.
    #[test]
    fn whats_deleted_in_one_chat_stays_in_another() {
        let of = Statuses::new();
        for id in [LOCAL_CHAT, "chat-1"] {
            of.watched(id);
            of.tell(id, Some(waits("same")), |_| {});
        }
        let kept = |id: &str| {
            of.held().get(id).map(|chat| {
                let told = chat.told.iter().flatten().map(|(text, _)| text.clone());
                let now = chat.now.iter().map(|(text, _)| text.clone());
                now.chain(told).collect::<Vec<_>>()
            })
        };
        let both = |text: &str| Some(vec![text.to_owned(); 2]);
        of.unsay(Some("chat-1"), |detail| detail == "same");
        assert_eq!(kept("chat-1"), both(""));
        assert_eq!(kept(LOCAL_CHAT), both("same"));
        of.unsay(None, |_| true);
        assert_eq!(kept(LOCAL_CHAT), both(""));
    }

    /// A message that waits for another chat's run says whose, from when that
    /// run starts until it's over, and the chat whose run it is waits for
    /// none.
    #[test]
    fn a_message_says_whose_run_it_waits_for() {
        let of = Statuses::new();
        for id in [LOCAL_CHAT, "chat-1"] {
            of.watched(id);
            let _ = after(|say| of.tell(id, None, say));
        }
        let side = Some("chat-1");
        assert_eq!(
            after(|say| of.tell("chat-1", Some(waits("trip")), say)),
            row(side, "trip", None),
            "no run goes on"
        );
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(taken("one")), say)),
            [row(side, "trip", Some(LOCAL_CHAT)), row(None, "one", None)].concat()
        );
        // The next in the same chat waits too, and the run that's over is
        // waited for no more.
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(waits("two")), say)),
            [row(side, "trip", None), row(None, "two", None)].concat()
        );
        assert_eq!(
            after(|say| of.tell("chat-1", Some(taken("trip")), say)),
            row(None, "two", side)
        );
        assert_eq!(
            after(|say| of.tell("chat-1", None, say)),
            [row(side, "", None), row(None, "two", None)].concat()
        );
    }

    /// A chat that's gone is said nothing of, and waited for by none.
    #[test]
    fn a_chat_thats_gone_is_waited_for_by_none() {
        let of = Statuses::new();
        for id in [LOCAL_CHAT, "chat-1"] {
            of.watched(id);
            let _ = after(|say| of.tell(id, None, say));
        }
        let _ = after(|say| of.tell("chat-1", Some(taken("trip")), say));
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(waits("one")), say)),
            row(None, "one", Some("chat-1"))
        );
        assert_eq!(
            after(|say| of.forget("chat-1", say)),
            row(None, "one", None)
        );
        assert_eq!(after(|say| of.tell("chat-1", None, say)), []);
    }

    /// Two messages whose first lines are the same are two all the same, as
    /// they were before.
    #[test]
    fn messages_that_start_alike_are_each_said() {
        let of = Statuses::new();
        of.watched(LOCAL_CHAT);
        let first = after(|say| of.tell(LOCAL_CHAT, Some(taken("go\non")), say));
        assert_eq!(first, row(None, "go\u{2026}", None));
        assert_eq!(
            after(|say| of.tell(LOCAL_CHAT, Some(waits("go\nback")), say)),
            first
        );
    }
}
