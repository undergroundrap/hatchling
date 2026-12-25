//! What the scheduler tells the owner's app: each scheduled run's start and
//! end, as the app's activity shows it.
//!
//! The scheduler's loop has no stream of its own: the API owns the app's.
//! As with the approval board, each broker has one of these, found by its
//! vault's root; the API attaches its stream when it starts serving, and
//! until then nothing is sent. What's sent is the broker's own record (a
//! schedule's id and how its run went), never what a run wrote.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use hatchling_core::ToolUse;
use hatchling_core::ui::{ScheduleNotice, UiEventBody};
use hatchling_scheduler::{TickReport, Timestamp};

use crate::Config;
use crate::api_stream::Bus;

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
    stream_at(&config.vault.root.display().to_string())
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
            );
        for notice in notices {
            bus.push(Timestamp::now().to_string(), UiEventBody::Schedule(notice));
        }
        true
    }

    /// Tells the app the step a chat run just started: the tool it is
    /// using, or none while it waits for its model. Whether an app was
    /// attached. It goes to the app alone, and isn't kept in the activity
    /// log: what a run did is written there when it ends.
    pub fn step(&self, tool: Option<ToolUse>) -> bool {
        self.step_with(tool, None, None)
    }

    /// [`Self::step`], with the tokens the run's model has written so far
    /// and the model its server is loading, when there are (#775).
    pub fn step_with(
        &self,
        tool: Option<ToolUse>,
        tokens: Option<u64>,
        loading: Option<String>,
    ) -> bool {
        let Some(bus) = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return false;
        };
        bus.push(
            Timestamp::now().to_string(),
            UiEventBody::AgentStep {
                tool,
                tokens,
                loading,
                estimated: false,
                busy: false,
            },
        );
        true
    }

    /// Tells the app the tokens a chat run's model has written so far as
    /// an estimate, while it waits for its model's streamed reply: the
    /// run's count before the call and the call's events so far (WO-064).
    /// The step stays the model's. Whether an app was attached.
    pub fn estimate(&self, tokens: u64) -> bool {
        self.event(UiEventBody::AgentStep {
            tool: None,
            tokens: Some(tokens),
            loading: None,
            estimated: true,
            busy: false,
        })
    }

    /// Tells the app that a chat run's model call was turned away for too
    /// many requests (#1066), with the tokens its model has written so far,
    /// when there are any. Whether an app was attached.
    pub fn busy(&self, tokens: Option<u64>) -> bool {
        self.event(UiEventBody::AgentStep {
            tool: None,
            tokens,
            loading: None,
            estimated: false,
            busy: true,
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

    /// Tells the app that the run answering the owner took `count` more
    /// of their messages into it. Whether an app was attached.
    pub fn joined(&self, count: u32) -> bool {
        let Some(bus) = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return false;
        };
        bus.push(
            Timestamp::now().to_string(),
            UiEventBody::MessagesJoined { count },
        );
        true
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
        assert!(!stream.joined(2), "no app yet: nothing sent");
        let bus = Arc::new(Bus::starting_at(1));
        stream.attach(Arc::clone(&bus));
        assert!(stream.joined(2));
        assert!(stream.joined(1));
        let told: Vec<u32> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::MessagesJoined { count } = event.body {
                    Some(count)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(told, [2, 1]);
    }

    #[test]
    fn a_tick_is_told_to_the_app_once_one_is_attached() {
        let report = TickReport {
            launched: vec![(String::from("sch-1"), false)],
            delivered: vec![String::from("sch-2")],
            parked: vec![String::from("sch-3")],
            failed_again: vec![String::from("sch-4")],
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
            ]
        );
        // A quiet tick says nothing.
        assert!(stream.tell(&TickReport::default()));
        assert_eq!(notices(&bus).len(), 4);
    }

    #[test]
    fn each_broker_has_its_own_stream() {
        assert!(Arc::ptr_eq(&stream_at("/one"), &stream_at("/one")));
        assert!(!Arc::ptr_eq(&stream_at("/one"), &stream_at("/two")));
    }
}
