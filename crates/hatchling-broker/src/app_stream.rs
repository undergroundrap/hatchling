//! What the scheduler tells the owner's app: each scheduled run's start and
//! end, as the app's activity shows it.
//!
//! The scheduler's loop has no stream of its own: the API owns the app's.
//! As with the approval board, each broker has one of these, found by its
//! vault's root; the API attaches its stream when it starts serving, and
//! until then nothing is sent. What's sent is the broker's own record (a
//! schedule's id and how its run went), never what a run wrote.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use hatchling_core::ToolUse;
use hatchling_core::conversation::ChatExchange;
use hatchling_core::ui::{ScheduleNotice, UiEventBody};
use hatchling_scheduler::{TickReport, Timestamp};

use crate::Config;
use crate::api_ops::LOCAL_CHAT;
use crate::api_stream::Bus;
use crate::conversation_store::said::{MAIN, Message};

/// A failed or undelivered run's detail, as the app's activity says it.
pub const KEPT: &str =
    "It didn't finish, or its result couldn't be delivered: it's kept for you to review.";

/// The detail of a run turned away again less than a day after its owner was
/// told of that (#1444).
pub const FAILED_AGAIN: &str = "Its calls to the model were turned away again, as you were told less than a day ago: this time isn't kept.";

/// One broker's stream to the owner's app, once the API has attached it.
#[derive(Debug, Default)]
pub struct AppStream {
    bus: Mutex<Option<Arc<Bus>>>,
}

/// The streams, by the vault root of the broker each belongs to.
static STREAMS: Mutex<BTreeMap<String, Arc<AppStream>>> = Mutex::new(BTreeMap::new());

/// The stream of the broker `config` configures.
#[must_use]
pub fn stream(config: &Config) -> Arc<AppStream> {
    stream_of(&config.vault.root)
}

/// [`stream`], of the broker whose vault is at `root`.
pub(crate) fn stream_of(root: &Path) -> Arc<AppStream> {
    stream_at(&root.display().to_string())
}

/// The stream of the broker whose vault is at `root`.
fn stream_at(root: &str) -> Arc<AppStream> {
    Arc::clone(
        STREAMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(root.to_owned())
            .or_default(),
    )
}

/// How the app calls the chat that the store calls `chat`.
fn chat_id(chat: &str) -> &str {
    if chat == MAIN { LOCAL_CHAT } else { chat }
}

impl AppStream {
    /// Sends to the owner's app on `bus` from now on.
    pub fn attach(&self, bus: Arc<Bus>) {
        *self.bus.lock().unwrap_or_else(PoisonError::into_inner) = Some(bus);
    }

    /// Tells the app what one scheduler tick did: each run started, each
    /// result delivered, and each kept. Whether an app was attached.
    pub fn tell(&self, report: &TickReport) -> bool {
        let Some(bus) = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return false;
        };
        let notices = report
            .launched
            .iter()
            .map(|(id, _)| ScheduleNotice::Fired {
                schedule_id: id.clone(),
            })
            .chain(report.delivered.iter().map(|id| ScheduleNotice::Completed {
                schedule_id: id.clone(),
            }))
            .chain(report.parked.iter().map(|id| ScheduleNotice::Failed {
                schedule_id: id.clone(),
                detail: String::from(KEPT),
            }))
            .chain(
                (report.failed_again.iter()).map(|id| ScheduleNotice::Failed {
                    schedule_id: id.clone(),
                    detail: String::from(FAILED_AGAIN),
                }),
            )
            .chain(
                // Nothing else says of these that they're over.
                (report.ended.iter())
                    .filter(|id| {
                        let said = [&report.delivered, &report.parked, &report.failed_again];
                        !said.iter().any(|ids| ids.contains(id))
                    })
                    .map(|id| ScheduleNotice::Ended {
                        schedule_id: id.clone(),
                    }),
            );
        for notice in notices {
            bus.push(Timestamp::now().to_string(), UiEventBody::Schedule(notice));
        }
        true
    }

    /// Tells the app the step the main chat's run just started: the tool it is
    /// using, or none while it waits for its model. Whether an app was
    /// attached. It goes to the app alone, and isn't kept in the activity
    /// log: what a run did is written there when it ends.
    #[cfg(test)]
    pub(crate) fn step(&self, tool: Option<ToolUse>) -> bool {
        self.step_with(None, tool, None, None)
    }

    /// Tells the app the step a run just started: the tool it is using, or
    /// none while it waits for its model, with the tokens its model has
    /// written so far and the model its server is loading, when there are
    /// (#775). The run answers the side chat `side`, or, with none, the main
    /// one (WO-078). Whether an app was attached. It goes to the app alone,
    /// and isn't kept in the activity log: what a run did is written there
    /// when it ends.
    pub fn step_with(
        &self,
        side: Option<&str>,
        tool: Option<ToolUse>,
        tokens: Option<u64>,
        loading: Option<String>,
    ) -> bool {
        self.event(UiEventBody::AgentStep {
            tool,
            tokens,
            loading,
            estimated: false,
            busy: false,
            chat_id: side.map(str::to_owned),
        })
    }

    /// Tells the app the tokens a chat run's model has written so far as
    /// an estimate, while it waits for its model's streamed reply: the
    /// run's count before the call and the call's events so far (WO-064).
    /// The step stays the model's. Which chat the run answers is as in
    /// [`Self::step_with`]. Whether an app was attached.
    pub fn estimate(&self, side: Option<&str>, tokens: u64) -> bool {
        self.event(UiEventBody::AgentStep {
            tool: None,
            tokens: Some(tokens),
            loading: None,
            estimated: true,
            busy: false,
            chat_id: side.map(str::to_owned),
        })
    }

    /// Tells the app that a chat run's model call was turned away for too
    /// many requests (#1066), with the tokens its model has written so far,
    /// when there are any. Which chat the run answers is as in
    /// [`Self::step_with`]. Whether an app was attached.
    pub fn busy(&self, side: Option<&str>, tokens: Option<u64>) -> bool {
        self.event(UiEventBody::AgentStep {
            tool: None,
            tokens,
            loading: None,
            estimated: false,
            busy: true,
            chat_id: side.map(str::to_owned),
        })
    }

    /// Tells the app `body`, now. Whether an app was attached.
    pub fn event(&self, body: UiEventBody) -> bool {
        let Some(bus) = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return false;
        };
        bus.push(Timestamp::now().to_string(), body);
        true
    }

    /// The side chat `side`, deleted before, is there again (#1494): the apps
    /// are told what's said in it, and that the list changed. With none
    /// attached yet, it's among those that are there when one is.
    pub(crate) fn opens_chat(&self, side: &crate::conversation_store::side::Side) {
        let bus = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(bus) = bus {
            crate::api_ops::keep_side_for_the_app(side, &bus);
            bus.push(Timestamp::now().to_string(), UiEventBody::ChatsChanged {});
        }
    }

    /// The side chat `id` was deleted (WO-078): no app is told anything more
    /// of it.
    pub fn forget_chat(&self, id: &str) {
        let bus = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(bus) = bus {
            bus.forget_chat(id);
        }
    }

    /// The owner deleted the messages `gone` of theirs, for good: no app is sent
    /// them again. One that's open keeps what it shows until it's loaded again.
    pub(crate) fn unsay<'m>(&self, gone: impl Iterator<Item = &'m Message>) {
        if let Some(bus) = self.bus() {
            for message in gone {
                let rest = |said: &str| message.out_of(said);
                bus.unsay(chat_id(&message.chat), (message.at, message.start()), rest);
            }
        }
    }

    /// As [`Self::unsay`], of all they said, in every chat.
    pub(crate) fn unsay_all(&self) {
        if let Some(bus) = self.bus() {
            bus.unsay_all();
        }
    }

    /// The exchanges `gone` of the chat `chat`, as the store calls it, went with
    /// a message the owner deleted: no app is sent their answers again. What
    /// else the owner said in them stays.
    pub(crate) fn unanswer(&self, chat: &str, gone: &[ChatExchange]) {
        if let Some(bus) = self.bus() {
            for exchange in gone {
                bus.unsay_exchange(chat_id(chat), exchange, false);
            }
        }
    }

    /// As [`Self::unanswer`], and all the owner said in them.
    pub(crate) fn unsay_exchanges(&self, chat: &str, gone: &[ChatExchange]) {
        if let Some(bus) = self.bus() {
            for exchange in gone {
                bus.unsay_exchange(chat_id(chat), exchange, true);
            }
        }
    }

    /// A new conversation begins in the chat `chat`, as the store calls it.
    pub(crate) fn begins(&self, chat: &str) {
        if let Some(bus) = self.bus() {
            bus.begins(chat_id(chat));
        }
    }

    /// The stream, once the API has attached it.
    fn bus(&self) -> Option<Arc<Bus>> {
        let bus = self.bus.lock().unwrap_or_else(PoisonError::into_inner);
        bus.clone()
    }

    /// Tells the app that the run answering the owner took `count` more
    /// of their messages into it. Which chat it answers, and they were sent
    /// in, is as in [`Self::step_with`]. Whether an app was attached.
    pub fn joined(&self, side: Option<&str>, count: u32) -> bool {
        self.event(UiEventBody::MessagesJoined {
            count,
            chat_id: side.map(str::to_owned),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notices(bus: &Bus) -> Vec<ScheduleNotice> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::Schedule(notice) = event.body {
                    Some(notice)
                } else {
                    None
                }
            })
            .collect()
    }

    fn steps(bus: &Bus) -> Vec<Option<ToolUse>> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::AgentStep { tool, .. } = event.body {
                    Some(tool)
                } else {
                    None
                }
            })
            .collect()
    }

    /// A step is told to the app once one is attached, as it was given.
    #[test]
    fn a_step_is_told_to_the_app_once_one_is_attached() {
        let stream = AppStream::default();
        assert!(!stream.step(None), "no app yet: nothing sent");
        let bus = Arc::new(Bus::starting_at(1));
        stream.attach(Arc::clone(&bus));
        assert!(stream.step(None));
        assert!(stream.step(Some(ToolUse::Room)));
        assert_eq!(steps(&bus), [None, Some(ToolUse::Room)]);
    }

    /// How many of the owner's messages a run took is told to the app
    /// once one is attached, as it was given.
    #[test]
    fn messages_a_run_took_are_told_to_the_app_once_one_is_attached() {
        let stream = AppStream::default();
        assert!(!stream.joined(None, 2), "no app yet: nothing sent");
        let bus = Arc::new(Bus::starting_at(1));
        stream.attach(Arc::clone(&bus));
        assert!(stream.joined(None, 2));
        assert!(stream.joined(Some("chat-1"), 1));
        let told: Vec<(u32, Option<String>)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::MessagesJoined { count, chat_id } = event.body {
                    Some((count, chat_id))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(told, [(2, None), (1, Some(String::from("chat-1")))]);
    }

    /// Whatever a step says, it names the chat its run answers: the main one
    /// by naming none (WO-078).
    #[test]
    fn a_step_names_the_side_chat_its_run_answers() {
        let stream = AppStream::default();
        let bus = Arc::new(Bus::starting_at(1));
        stream.attach(Arc::clone(&bus));
        for side in [None, Some("chat-1")] {
            assert!(stream.step_with(side, None, Some(1), None));
            assert!(stream.estimate(side, 2));
            assert!(stream.busy(side, Some(3)));
        }
        let told: Vec<(Option<u64>, Option<String>)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::AgentStep {
                    tokens, chat_id, ..
                } = event.body
                {
                    Some((tokens, chat_id))
                } else {
                    None
                }
            })
            .collect();
        let side = || Some(String::from("chat-1"));
        assert_eq!(
            told,
            [
                (Some(1), None),
                (Some(2), None),
                (Some(3), None),
                (Some(1), side()),
                (Some(2), side()),
                (Some(3), side()),
            ]
        );
    }

    #[test]
    fn a_tick_is_told_to_the_app_once_one_is_attached() {
        let report = TickReport {
            launched: vec![(String::from("sch-1"), false)],
            delivered: vec![String::from("sch-2")],
            parked: vec![String::from("sch-3")],
            failed_again: vec![String::from("sch-4")],
            ended: ["sch-2", "sch-3", "sch-4", "sch-5"]
                .map(String::from)
                .to_vec(),
            removed: vec![String::from("sch-2")],
            ..TickReport::default()
        };
        let stream = AppStream::default();
        assert!(!stream.tell(&report), "no app yet: nothing sent");
        let bus = Arc::new(Bus::starting_at(1));
        stream.attach(Arc::clone(&bus));
        assert!(stream.tell(&report));
        assert_eq!(
            notices(&bus),
            [
                ScheduleNotice::Fired {
                    schedule_id: String::from("sch-1")
                },
                ScheduleNotice::Completed {
                    schedule_id: String::from("sch-2")
                },
                ScheduleNotice::Failed {
                    schedule_id: String::from("sch-3"),
                    detail: String::from(KEPT)
                },
                ScheduleNotice::Failed {
                    schedule_id: String::from("sch-4"),
                    detail: String::from(FAILED_AGAIN)
                },
                ScheduleNotice::Ended {
                    schedule_id: String::from("sch-5")
                },
            ]
        );
        // A quiet tick says nothing.
        assert!(stream.tell(&TickReport::default()));
        assert_eq!(notices(&bus).len(), 5);
    }

    #[test]
    fn each_broker_has_its_own_stream() {
        assert!(Arc::ptr_eq(&stream_at("/one"), &stream_at("/one")));
        assert!(!Arc::ptr_eq(&stream_at("/one"), &stream_at("/two")));
    }
}
