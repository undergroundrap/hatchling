use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use hatchling_channel::{ChannelId, Message, OutputGate, SenderId};
use hatchling_core::conversation::Conversation;
use hatchling_core::ui::{
    ActionRefusal, ApiOutcome, ChatAuthor, ChatMemory, ChatSchedule, ConfirmationRequest, Decision,
    UiAction, UiActionResult,
};
use hatchling_core::{ScheduleGrant, ScheduleSpec};
use hatchling_scheduler::{AskedIn, Creator, Delivery as _, Schedule, Store as _};
use hatchling_vault::fault::{Step, fail_from, fail_no_more};
use hatchling_vault::{MasterKey, OpensStores, StoreKeys};

use super::*;
use crate::Config;
use crate::api_auth::Caller;
use crate::api_ops::{Ops, Replies, keep_for_the_app};
use crate::approval_board::board;
use crate::approvals::State;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::said::Before;
use crate::conversation_store::side::MOST;
use crate::conversation_store::tests::{kept, running};
use crate::held_check::HeldHit;
use crate::run_launcher::Stoppable;
use crate::schedule_ops::{CAME_BACK, HubDelivery, SealedScheduleStore, held_grants};
use crate::skills::Skills;
use crate::trace_store::tests::{Stuck, names, recorded, spoil_the_index};
use crate::trace_store::{TraceStore, run_name};
use hatchling_channel::LocalHub;

/// A broker with an app attached: the owner's chats, and what reaches them.
struct World<'a> {
    config: &'a Config,
    key: &'a StoreKeys,
    master: &'a MasterKey,
    skills: &'a Skills,
    hub: &'a LocalHub,
    sides: &'a SideChats<'a>,
    bus: Arc<Bus>,
    ops: Ops<'a>,
}

/// Has `act` use a broker that just started, named `name`, with `config`'s
/// settings changed by `set` first.
fn world_set(name: &str, set: impl FnOnce(&mut Config), act: impl FnOnce(&World<'_>)) {
    let (mut config, scratch, master) = kept(name);
    // Its own board and stream, which are found by it.
    config.vault.root = scratch.0.join("vault");
    set(&mut config);
    let key = running(&config, &master);
    let skills = Skills::load(&crate::SkillConfig::disabled()).unwrap();
    let hub = LocalHub::new(OutputGate::disabled());
    let sides = SideChats::at_start(&config, &key, &hub);
    let bus = Arc::new(Bus::starting_at(1));
    keep_for_the_app(&hub, &bus);
    board(&config).attach(Arc::clone(&bus));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
    act(&World {
        config: &config,
        key: &key,
        master: &master,
        skills: &skills,
        hub: &hub,
        sides: &sides,
        bus,
        ops: ops.with_sides(Some(&sides)),
    });
}

fn world(name: &str, act: impl FnOnce(&World<'_>)) {
    world_set(name, |_| {}, act);
}

const fn refused(reason: ActionRefusal) -> UiActionResult {
    UiActionResult::Refused { reason }
}

fn text(chat_id: &str, text: &str) -> UiAction {
    UiAction::SendMessage {
        chat_id: chat_id.to_owned(),
        text: text.to_owned(),
        memory: None,
    }
}

impl World<'_> {
    /// The keys the broker has once it's started again with `config`.
    fn keys_with(&self, config: &Config) -> StoreKeys {
        running(config, self.master)
    }

    /// What the owner is answered.
    fn does(&self, action: &UiAction) -> UiActionResult {
        let owner = Caller::new(String::from("uid 1000"), held_grants(self.config));
        self.does_as(&owner, action)
    }

    fn does_as(&self, caller: &Caller, action: &UiAction) -> UiActionResult {
        let (result, outcome) = self.ops.handle(caller, action, &mut Replies::default());
        let turned_away = matches!(result, UiActionResult::Refused { .. });
        assert_eq!(outcome == ApiOutcome::Refused, turned_away, "{result:?}");
        result
    }

    fn chats(&self, op: SideChatOp) -> SideChatResult {
        let UiActionResult::Chats { outcome } = self.does(&UiAction::ManageChats { op }) else {
            unreachable!("the owner is turned away")
        };
        outcome
    }

    /// Why `op` isn't done, and what the owner is told.
    fn why_not(&self, op: SideChatOp) -> (SideChatRefusal, String) {
        let SideChatResult::Refused { reason, said } = self.chats(op) else {
            unreachable!("it was done")
        };
        (reason, said)
    }

    fn open(&self, title: &str) -> String {
        let title = title.to_owned();
        let memory = ChatMemory::Shared;
        let SideChatResult::Opened { chat } = self.chats(SideChatOp::Open { title, memory }) else {
            unreachable!("none is opened")
        };
        chat.chat_id
    }

    fn delete(&self, id: &str) {
        let chat_id = id.to_owned();
        let gone = SideChatResult::Deleted {
            chat_id: chat_id.clone(),
        };
        assert_eq!(
            self.chats(SideChatOp::Delete {
                chat_id,
                cancel: Vec::new()
            }),
            gone
        );
    }

    fn listed(&self) -> Vec<(String, String)> {
        let SideChatResult::Listed { chats } = self.chats(SideChatOp::List) else {
            unreachable!("the list isn't given")
        };
        let of = |chat: SideChatView| (chat.chat_id, chat.title);
        chats.into_iter().map(of).collect()
    }

    fn sends(&self, id: &str, said: &str) {
        let sent = self.does(&text(id, said));
        assert!(
            matches!(sent, UiActionResult::MessageAccepted { .. }),
            "{sent:?}"
        );
    }

    /// Everything on the stream, as it's written to an app that's sent all.
    fn on_the_stream(&self) -> String {
        serde_json::to_string(&self.bus.after(None)).unwrap()
    }

    /// Each message on the stream, and its chat.
    fn said(&self) -> Vec<(String, ChatAuthor, String)> {
        let events = self.bus.after(None).into_iter();
        events
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(it) = event.body {
                    Some((it.chat_id, it.author, it.text))
                } else {
                    None
                }
            })
            .collect()
    }

    /// The cards the owner was shown.
    fn cards(&self) -> Vec<ConfirmationRequest> {
        let events = self.bus.after(None).into_iter();
        events
            .filter_map(|event| {
                if let UiEventBody::Confirmation(card) = event.body {
                    Some(card)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Has the session of `task` ask to schedule `what`: its card's id.
    fn asks_to_schedule(&self, task: &str, what: &str) -> String {
        self.asks_to_schedule_as(task, what, false)
    }

    /// The same, from a chat kept separate if `apart`.
    fn asks_to_schedule_as(&self, task: &str, what: &str, apart: bool) -> String {
        let daily = ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        };
        let asked = board(self.config).propose_schedule(
            (&daily, "every day at 9:00"),
            what,
            &[posts()],
            task,
            (apart, None, None),
            now(),
        );
        asked.unwrap().id
    }

    /// Has the session of `task` ask to run a script called `name` on a
    /// schedule: its card's id.
    fn asks_to_run_a_script(&self, task: &str, name: &str) -> String {
        let script = crate::approved_script::ProposedScript::read(
            "/workspace/a.py",
            b"print('dry')\n".to_vec(),
        );
        let ask = crate::approval_board::ScriptAsk {
            script: &script.unwrap(),
            when: &daily("sch-when").when,
            words: "every day at 9:00",
            name,
            before: None,
            reads: None,
            replaced: &[],
        };
        let asked = board(self.config).propose_script(&ask, task, now());
        asked.unwrap().id
    }

    fn approves(&self, id: &str) {
        let board = board(self.config);
        let asked = board.approvals().get(id).unwrap();
        let yes = Decision::Approve;
        let decided = board.decide(id, asked.revision, &asked.digest, yes, now());
        assert_eq!(decided, Ok(State::Approved));
    }

    /// The approvals worker's next step: what the owner was told, if it had
    /// anything to do.
    fn works(&self) -> Option<String> {
        crate::approval_board::run_next(
            self.config,
            self.key,
            self.skills,
            Some(self.hub),
            Duration::ZERO,
        )
    }

    fn schedules(&self) -> Vec<Schedule> {
        SealedScheduleStore::new(&self.config.scheduler.root, self.key)
            .load()
            .unwrap()
    }

    /// Removes every schedule, as the owner does.
    fn cancels_all(&self) {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.key);
        for schedule in self.schedules() {
            let owner = Creator::Owner;
            assert!(store.cancel(&schedule.id, owner).unwrap());
        }
    }

    /// The names of what's kept of the side chat `id`.
    fn left_of(&self, id: &str) -> Vec<String> {
        let kept = std::fs::read_dir(&self.config.scheduler.conversation).unwrap();
        let names = kept.map(|file| file.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.contains(id)).collect()
    }
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn posts() -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    }
}

/// The owner opens a chat, names it again and deletes it, by the actions
/// that say so. Every app is told each time that the list changed, and what
/// a chat is called is on the stream nowhere.
#[test]
fn the_owner_opens_names_and_deletes_a_side_chat() {
    world("ops-actions", |world| {
        assert_eq!(world.listed(), []);
        let (taxes, trip) = (world.open(" Taxes "), world.open("Trip"));
        assert_ne!(taxes, trip);
        let named = |id: &str, title: &str| (id.to_owned(), title.to_owned());
        assert_eq!(
            world.listed(),
            [named(&taxes, "Taxes"), named(&trip, "Trip")]
        );
        let renamed = world.chats(SideChatOp::Rename {
            chat_id: taxes.clone(),
            title: String::from("Taxes 2026"),
        });
        let SideChatResult::Renamed { chat } = renamed else {
            unreachable!("not renamed")
        };
        assert_eq!(
            (chat.chat_id.as_str(), chat.title.as_str()),
            (&*taxes, "Taxes 2026")
        );
        assert!(chat.opened_at > 1_700_000_000);
        world.delete(&trip);
        assert_eq!(world.listed(), [named(&taxes, "Taxes 2026")]);
        let changed = |event: &&hatchling_core::ui::UiEvent| {
            matches!(event.body, UiEventBody::ChatsChanged {})
        };
        assert_eq!(world.bus.after(None).iter().filter(changed).count(), 4);
        let stream = world.on_the_stream();
        assert!(
            !stream.contains("Taxes") && !stream.contains("Trip"),
            "{stream}"
        );
    });
}

/// A caller without every grant the owner holds does none of it, and says
/// nothing in a side chat either: only the owner's own apps do.
#[test]
fn a_caller_with_less_than_the_owners_grants_does_nothing_with_chats() {
    let more = |config: &mut Config| {
        config.goals.grants.push(crate::GoalsAction::GoalCreate);
    };
    world_set("ops-lesser", more, |world| {
        let id = world.open("Mine");
        let all = held_grants(world.config);
        let less = all.iter().take(1).cloned().collect();
        assert!(all.len() > 1);
        let chat_id = || id.clone();
        for caller in [
            Caller::new(String::from("less"), less),
            Caller::new(String::from("none"), std::collections::BTreeSet::new()),
        ] {
            for op in [
                SideChatOp::List,
                SideChatOp::Open {
                    title: String::from("x"),
                    memory: ChatMemory::Shared,
                },
                SideChatOp::Rename {
                    chat_id: chat_id(),
                    title: String::from("x"),
                },
                SideChatOp::SetMemory {
                    chat_id: chat_id(),
                    memory: ChatMemory::Separate,
                    uses: Vec::new(),
                },
                SideChatOp::Delete {
                    chat_id: chat_id(),
                    cancel: Vec::new(),
                },
            ] {
                let asked = UiAction::ManageChats { op };
                assert_eq!(
                    world.does_as(&caller, &asked),
                    refused(ActionRefusal::NotGranted)
                );
            }
            for asked in [
                text(&id, "hello"),
                UiAction::KeepGoing { chat_id: chat_id() },
                UiAction::StopRun { chat_id: chat_id() },
                UiAction::NewConversation {
                    chat_id: chat_id(),
                    idea: None,
                    forget: false,
                },
            ] {
                assert_eq!(
                    world.does_as(&caller, &asked),
                    refused(ActionRefusal::NotGranted)
                );
            }
        }
        assert_eq!(world.listed(), [(id, String::from("Mine"))]);
        let shares = world.sides.list().unwrap();
        assert!(shares.iter().all(|chat| chat.memory == ChatMemory::Shared));
        assert_eq!(world.said(), []);
    });
}

/// What can't be done is refused by its reason, and in words an owner reads:
/// the 33rd chat, a name that isn't one, a chat that isn't there, and the
/// main chat, which is never renamed, deleted or kept separate.
#[test]
fn what_cant_be_done_is_said_in_plain_words() {
    use SideChatRefusal::{Full, MainChat, Title, Unknown};
    world("ops-refused", |world| {
        let why = |op| world.why_not(op);
        let open = |title: &str| SideChatOp::Open {
            title: title.to_owned(),
            memory: ChatMemory::Shared,
        };
        let rename = |chat_id: &str, title: &str| SideChatOp::Rename {
            chat_id: chat_id.to_owned(),
            title: title.to_owned(),
        };
        let delete = |chat_id: &str| SideChatOp::Delete {
            chat_id: chat_id.to_owned(),
            cancel: Vec::new(),
        };
        let separate = |chat_id: &str| SideChatOp::SetMemory {
            chat_id: chat_id.to_owned(),
            memory: ChatMemory::Separate,
            uses: Vec::new(),
        };
        for op in [
            rename(LOCAL_CHAT, "x"),
            separate(LOCAL_CHAT),
            delete(LOCAL_CHAT),
        ] {
            let (reason, said) = why(op);
            assert_eq!(reason, MainChat);
            assert!(said.starts_with("The main chat is always there"), "{said}");
        }
        let gone = format!("chat-{}", "0".repeat(64));
        for op in [
            rename(&gone, "x"),
            separate(&gone),
            delete(&gone),
            delete("../index"),
        ] {
            let (reason, said) = why(op);
            assert_eq!(
                (reason, said.as_str()),
                (Unknown, "That chat isn't there any more.")
            );
        }
        for title in ["", "two\nlines", &"x".repeat(61)] {
            let (reason, said) = why(open(title));
            assert_eq!(reason, Title);
            assert_eq!(said, "A chat's name is one line, of 1 to 60 characters.");
        }
        let changes = world.bus.after(None).len();
        let first = world.open("first");
        for number in 1..32 {
            world.open(&format!("chat {number}"));
        }
        assert_eq!(
            world.bus.after(None).len(),
            changes + 32 * 2,
            "and its status"
        );
        let (reason, said) = why(open("one more"));
        assert_eq!(reason, Full);
        assert_eq!(
            said,
            "You have 32 side chats, as many as there can be. Delete one to open another."
        );
        assert_eq!(world.listed().len(), 32);
        // One deleted makes room, once it's gone.
        world.delete(&first);
        world.sides.finish(&first);
        world.open("one more");
        assert_eq!(world.listed().len(), 32);
    });
}

/// With a list that can't be read, every action on the chats is refused and
/// says so, and nothing kept is changed; with no conversation kept there's
/// the main chat alone, and that's said. The main chat works in both.
#[test]
fn without_a_list_to_read_the_main_chat_still_works() {
    let refusal = |world: &World<'_>| {
        let ops = [
            SideChatOp::List,
            SideChatOp::Open {
                title: String::from("x"),
                memory: ChatMemory::Shared,
            },
        ];
        ops.map(|op| world.why_not(op))
    };
    let none = |config: &mut Config| config.scheduler.conversation = std::path::PathBuf::new();
    world_set("ops-off", none, |world| {
        for (reason, said) in refusal(world) {
            assert_eq!(reason, SideChatRefusal::Off);
            assert!(
                said.starts_with("There's only the main chat here"),
                "{said}"
            );
        }
        world.sends(LOCAL_CHAT, "hello");
    });
    world("ops-unread", |world| {
        let mine = world.open("Mine");
        let store = &world.config.scheduler.conversation;
        let entry = |dir: &std::path::Path| {
            let files = std::fs::read_dir(dir).unwrap();
            let mut names = files.map(|file| file.unwrap().path());
            names.find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("chats")
            })
        };
        let list = entry(store).unwrap();
        let sealed = std::fs::read(&list).unwrap();
        std::fs::write(&list, b"not sealed").unwrap();
        let again = SideChats::at_start(world.config, world.key, world.hub);
        let ops = Ops::new(
            world.config,
            world.key,
            world.skills,
            Some(world.hub),
            Arc::clone(&world.bus),
        );
        let after = World {
            config: world.config,
            key: world.key,
            master: world.master,
            skills: world.skills,
            hub: world.hub,
            sides: &again,
            bus: Arc::clone(&world.bus),
            ops: ops.with_sides(Some(&again)),
        };
        for (reason, said) in refusal(&after) {
            assert_eq!(reason, SideChatRefusal::Unreadable);
            assert!(said.contains("hatchling-broker doctor"), "{said}");
        }
        assert_eq!(std::fs::read(&list).unwrap(), b"not sealed");
        after.sends(LOCAL_CHAT, "hello");
        // Whether the chat is there isn't known, so it isn't said to be gone:
        // an app told that would drop it, and what was being written there.
        let chat_id = || mine.clone();
        for asked in [
            text(&mine, "in mine"),
            UiAction::KeepGoing { chat_id: chat_id() },
            UiAction::StopRun { chat_id: chat_id() },
            UiAction::NewConversation {
                chat_id: chat_id(),
                idea: None,
                forget: false,
            },
        ] {
            assert_eq!(after.does(&asked), refused(ActionRefusal::Unavailable));
        }
        assert_eq!(
            after.does(&text("chat-1", "x")),
            refused(ActionRefusal::BadRequest),
            "what no chat is ever called"
        );
        let dir = world.config.scheduler.owner_dir();
        let unread = || crate::conversation_store::side::unread_in(&dir).unwrap();
        assert!(unread(), "doctor is told");
        // The chats weren't served at this start, so none is until the next,
        // whatever the list is by then: at that one they're all there.
        std::fs::write(&list, sealed).unwrap();
        for (reason, _) in refusal(&after) {
            assert_eq!(reason, SideChatRefusal::Unreadable);
        }
        let next = SideChats::at_start(world.config, world.key, world.hub);
        assert!(!unread());
        assert_eq!((next.list().unwrap().len(), next.all().len()), (1, 1));
    });
}

/// A message goes to the chat it names, and is kept waiting there: it's in
/// no other chat's queue. The reply comes there too, and what one chat waits
/// for is said by the other's id.
#[test]
fn a_message_goes_to_the_chat_it_names() {
    world("ops-send", |world| {
        let id = world.open("Mine");
        let side = world.sides.get(&id).unwrap();
        // As its loop says, once runs answer there.
        let _runs = side.hub.answers();
        world.sends(LOCAL_CHAT, "in main");
        assert!(world.hub.take_in_conversation().is_some());
        world.sends(&id, "in mine");
        assert_eq!(world.hub.waiting(), ["in main"], "in hand");
        assert_eq!(side.hub.waiting(), ["in mine"]);
        let of = |chat: Option<&String>| {
            let store = ConversationStore::of(world.config, world.key).unwrap();
            let store = store.in_chat(chat.cloned());
            store.hold_waited().unwrap().map(|waited| waited.said)
        };
        assert_eq!(of(Some(&id)), Some(vec![String::from("in mine")]));
        assert_eq!(of(None), Some(vec![String::from("in main")]));
        let reply = Message {
            sender: SenderId(String::from("agent")),
            channel: ChannelId::local(),
            text: String::from("answered"),
        };
        side.hub.deliver(&reply, "s").unwrap();
        let main = String::from(LOCAL_CHAT);
        assert_eq!(
            world.said(),
            [
                (main, ChatAuthor::User, String::from("in main")),
                (id.clone(), ChatAuthor::User, String::from("in mine")),
                (id.clone(), ChatAuthor::Agent, String::from("answered")),
            ]
        );
        let waits = world.bus.after(None).into_iter().rev().find_map(|event| {
            if let UiEventBody::AgentStatus {
                chat_id: Some(chat),
                waits_for,
                detail,
                ..
            } = event.body
            {
                Some((chat, detail, waits_for))
            } else {
                None
            }
        });
        let (chat, detail, waits_for) = waits.unwrap();
        assert_eq!((chat, detail.as_str()), (id, "in mine"));
        assert_eq!(waits_for.as_deref(), Some(LOCAL_CHAT));
    });
}

/// What's sent to a chat that was deleted is refused as gone, and to an id no
/// chat ever has as no request at all; neither reaches another chat.
#[test]
fn a_deleted_chat_takes_nothing_more() {
    world("ops-gone", |world| {
        let id = world.open("Mine");
        world.delete(&id);
        for (chat_id, reason) in [
            (id.as_str(), ActionRefusal::NoSuchChat),
            ("chat-1", ActionRefusal::BadRequest),
            ("", ActionRefusal::BadRequest),
        ] {
            let chat_id = || chat_id.to_owned();
            for asked in [
                text(&chat_id(), "late"),
                UiAction::KeepGoing { chat_id: chat_id() },
                UiAction::StopRun { chat_id: chat_id() },
                UiAction::NewConversation {
                    chat_id: chat_id(),
                    idea: None,
                    forget: false,
                },
                UiAction::BeginFileIn {
                    chat_id: chat_id(),
                    name: String::from("a.txt"),
                    bytes: 1,
                },
                UiAction::StartCall {
                    chat_id: chat_id(),
                    voice: None,
                },
            ] {
                assert_eq!(world.does(&asked), refused(reason), "{asked:?}");
            }
        }
        assert_eq!(world.said(), []);
        assert_eq!(world.hub.waiting(), Vec::<String>::new());
        world.sides.finish(&id);
        assert_eq!(world.left_of(&id), [""; 0]);
    });
}

/// Files, calls and ideas are the main chat's: asked for in another, each is
/// refused and says so.
#[test]
fn what_only_the_main_chat_has_is_refused_in_another() {
    world("ops-main-only", |world| {
        let id = world.open("Mine");
        let chat_id = || id.clone();
        for asked in [
            UiAction::BeginFileIn {
                chat_id: chat_id(),
                name: String::from("a.txt"),
                bytes: 1,
            },
            UiAction::StartCall {
                chat_id: chat_id(),
                voice: None,
            },
            UiAction::NewConversation {
                chat_id: chat_id(),
                idea: Some(String::from("sg-1")),
                forget: false,
            },
        ] {
            assert_eq!(world.does(&asked), refused(ActionRefusal::MainChatOnly));
        }
        assert_eq!(world.said(), []);
    });
}

/// A new conversation in a side chat is that chat's: it's said there, and the
/// main chat's goes on. In one being deleted, none starts and nothing is
/// kept.
#[test]
fn a_new_conversation_starts_in_the_chat_it_names() {
    world("ops-new", |world| {
        let id = world.open("Mine");
        let side = world.sides.get(&id).unwrap();
        let new = UiAction::NewConversation {
            chat_id: id.clone(),
            idea: None,
            forget: false,
        };
        let started = UiActionResult::ConversationStarted {
            chat_id: id.clone(),
        };
        assert_eq!(world.does(&new), started);
        assert_eq!((side.hub.conversation(), world.hub.conversation()), (1, 0));
        let said = String::from(crate::api_ops::NEW_CONVERSATION_KEPT);
        assert_eq!(world.said(), [(id.clone(), ChatAuthor::System, said)]);
        assert_ne!(world.left_of(&id), [""; 0]);
        world.delete(&id);
        world.sides.finish(&id);
        let store = ConversationStore::of(world.config, world.key).unwrap();
        let store = store.in_chat(Some(id.clone()));
        assert!(
            store
                .start_new_in(&side.hub, || unreachable!("it's gone"), Before::Goes)
                .is_err()
        );
        assert_eq!(world.left_of(&id), [""; 0]);
    });
}

/// What a side chat's run asks is asked in that chat, and what came of it is
/// said there. A schedule's card says that it answers there, and the schedule
/// keeps which chat asked. What any other session asks is the
/// main chat's.
#[test]
fn a_card_is_the_chats_whose_run_asked() {
    world("ops-cards", |world| {
        let id = world.open("Mine");
        let elsewhere = world.asks_to_schedule("main-task", "Water the plants.");
        let asks = board(world.config).of_chat("side-task", &id);
        let asked = world.asks_to_schedule("side-task", "Feed the cat.");
        drop(asks);
        let [main, side]: [ConfirmationRequest; 2] = world.cards().try_into().unwrap();
        assert_eq!(
            (&main.confirmation_id, &side.confirmation_id),
            (&elsewhere, &asked)
        );
        assert_eq!(main.chat_id.as_deref(), Some(LOCAL_CHAT));
        assert_eq!(side.chat_id.as_ref(), Some(&id));
        let says = |card: &ConfirmationRequest| {
            let mut fields = card.fields.iter();
            fields.any(|field| field.value == "In the side chat that asks for it.")
        };
        assert!(says(&side) && !says(&main));
        world.approves(&asked);
        world.approves(&elsewhere);
        let told = [world.works().unwrap(), world.works().unwrap()];
        assert!(
            told.iter().all(|told| told.starts_with("Scheduled: ")),
            "{told:?}"
        );
        let chats: Vec<String> = world.said().into_iter().map(|(chat, ..)| chat).collect();
        assert_eq!(chats, [id.clone(), String::from(LOCAL_CHAT)]);
        for schedule in world.schedules() {
            let asked_in = schedule
                .asked_in
                .map(|asked| (asked.chat_id, asked.deleted));
            let expected = (schedule.task == "Feed the cat.").then(|| (id.clone(), None));
            assert_eq!(asked_in, expected);
        }
        // The next session with that task's name isn't the side chat's.
        world.asks_to_schedule("side-task", "Something else.");
        let last = world.cards().pop().unwrap();
        assert_eq!(last.chat_id.as_deref(), Some(LOCAL_CHAT));
    });
}

/// A yes is for the chat a schedule is asked for in (#1494): the same work
/// asked for in another is another request, a schedule's or a script's.
#[test]
fn a_yes_to_a_schedule_is_for_the_chat_it_answers_in() {
    world("ops-yes-chat", |world| {
        let chats = [None, Some(world.open("Taxes")), Some(world.open("Trip"))];
        let mut asked = std::collections::BTreeSet::new();
        for (n, chat) in chats.iter().enumerate() {
            let task = format!("yes-{n}");
            let _asks = chat
                .as_ref()
                .map(|chat| board(world.config).of_chat(&task, chat));
            for is_script in [true, false] {
                let id = if is_script {
                    world.asks_to_run_a_script(&task, "Rain check")
                } else {
                    world.asks_to_schedule(&task, "Feed the cat.")
                };
                let board = board(world.config);
                asked.insert(board.approvals().get(&id).unwrap().digest);
                // One of a task waits at a time.
                assert!(board.approvals().withdraw(&id));
            }
        }
        assert_eq!(asked.len(), 6, "each is a request of its own");
        // The card names the chat, by its id: a title goes nowhere.
        let named: Vec<_> = world.cards().into_iter().map(|card| card.chat_id).collect();
        let named_as = |chat: &Option<String>| {
            let id = chat.clone().unwrap_or_else(|| String::from(LOCAL_CHAT));
            [Some(id.clone()), Some(id)]
        };
        assert_eq!(named, chats.iter().flat_map(named_as).collect::<Vec<_>>());
    });
}

/// What a run of something scheduled asks the owner is asked in the chat that
/// was scheduled in, and what it asks to do later is that chat's, as separate
/// as the run is (#1494). Once that chat is deleted, or when it isn't there,
/// the main chat asks.
#[test]
fn what_a_schedules_run_asks_is_asked_in_its_chat() {
    world("ops-later-asks", |world| {
        let id = world.open("Taxes");
        let state = |id: &str| board(world.config).approvals().get(id).unwrap().state;
        let run = |chat: Option<&str>, apart| {
            let mut config = world.config.clone();
            config.scheduler.asked_in = chat.map(str::to_owned);
            config.scheduler.asked_apart = apart;
            config
        };
        for (n, apart) in [false, true].into_iter().enumerate() {
            let (task, what) = (format!("later-{n}"), format!("Look again {n}."));
            let (asks, browser) = crate::serve::asks_from(&run(Some(&id), apart), &task);
            assert_eq!(browser.side.as_ref(), Some(&id), "it's shown there");
            assert!(browser.goes_on, "and in the main chat once that's gone");
            let asked = world.asks_to_schedule(&task, &what);
            drop(asks);
            let card = world.cards().pop().unwrap();
            assert_eq!(card.chat_id.as_ref(), Some(&id));
            world.approves(&asked);
            assert!(world.works().unwrap().starts_with("Scheduled: "));
            let mut kept = world.schedules().into_iter();
            let kept = kept.find(|kept| kept.task == what).unwrap();
            let asked_in = kept.asked_in.unwrap();
            assert_eq!(
                (asked_in.chat_id, asked_in.apart),
                (id.clone(), Some(apart))
            );
        }
        let (asks, _) = crate::serve::asks_from(&run(Some(&id), false), "later-9");
        let waits = world.asks_to_schedule("later-9", "Waits.");
        world.delete(&id);
        assert_eq!(state(&waits), State::Withdrawn);
        let main = |asked: &str| {
            assert_eq!(state(asked), State::Pending);
            let card = world.cards().pop().unwrap();
            assert_eq!(card.chat_id.as_deref(), Some(LOCAL_CHAT));
        };
        main(&world.asks_to_schedule("later-9", "Still asks."));
        drop(asks);
        for (n, chat) in [Some(&*id), None].into_iter().enumerate() {
            let task = format!("none-{n}");
            let (asks, browser) = crate::serve::asks_from(&run(chat, false), &task);
            assert_eq!(asks.is_some(), chat.is_some(), "where it's from is known");
            assert_eq!(browser.side, None);
            main(&world.asks_to_schedule(&task, &format!("Asks {n}.")));
        }
    });
}

/// What a run that a side chat had done later asks to schedule once that chat
/// is gone is that chat's still, though the main chat asks (#1494): stored as
/// asked there, and as separate as it was, or the main chat's runs would be
/// told what comes of it. The card says where it's from, not that a chat is
/// separate. So it is when the chat goes as the run works, was gone
/// before it, or can't be found as the list of them can't be read. Of a
/// separate chat that's gone, the unsealed history keeps no word.
#[test]
fn what_a_deleted_chats_run_schedules_is_still_that_chats() {
    world("ops-later-gone", |world| {
        let log = world.config.scheduler.decisions_log();
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(log.clone());
        let [taxes, trip] = ["Taxes", "Trip"].map(|title| world.open(title));
        let asks_from = |task: &str, chat: &str, apart| {
            let mut config = world.config.clone();
            config.scheduler.asked_in = Some(chat.to_owned());
            config.scheduler.asked_apart = apart;
            crate::serve::asks_from(&config, task).0
        };
        let as_it_went = asks_from("gone-0", &trip, true);
        for id in [&taxes, &trip] {
            world.delete(id);
            world.sides.finish(id);
        }
        let before_it = asks_from("gone-1", &trip, true);
        let shared = asks_from("gone-2", &taxes, false);
        let schedules = |task: &str, chat: &str, apart: bool, said: &str| {
            for is_script in [false, true] {
                let what = format!("{task} {is_script} sorrel");
                let asked = if is_script {
                    world.asks_to_run_a_script(task, &what)
                } else {
                    world.asks_to_schedule_as(task, &what, apart)
                };
                let card = world.cards().pop().unwrap();
                assert_eq!(card.chat_id.as_deref(), Some(LOCAL_CHAT));
                let says = |words: &str| card.fields.iter().any(|it| it.value.contains(words));
                assert!(says(said), "{:?}", card.fields);
                let bare = says("Nothing remembered in any chat is given to it");
                assert_eq!(bare, apart && !is_script, "{task}");
                assert!(!says("kept separate"), "{task}");
                world.approves(&asked);
                assert!(world.works().unwrap().starts_with("Scheduled: "));
                let mut kept = world.schedules().into_iter();
                let kept = kept.find(|kept| kept.task == what || kept.script.is_some());
                let asked_in = kept.unwrap().asked_in.unwrap();
                let from = (asked_in.chat_id.as_str(), asked_in.apart);
                assert_eq!(from, (chat, Some(apart)), "{what}");
                let words = std::fs::read_to_string(&log).unwrap();
                assert_eq!(words.contains(&what), !apart, "{what}");
                world.cancels_all();
            }
        };
        let deleted = "a side chat you deleted";
        schedules("gone-0", &trip, true, deleted);
        schedules("gone-1", &trip, true, deleted);
        schedules("gone-2", &taxes, false, deleted);
        drop((as_it_went, before_it, shared));
        // With the list unread, whether it's gone isn't known.
        let there = world.open("There");
        let chats = world.config.scheduler.conversation.join("chats");
        std::fs::write(&chats, b"unread").unwrap();
        let _next = SideChats::at_start(world.config, world.key, world.hub);
        board(world.config).forget_chat(&there);
        let _unread = asks_from("gone-3", &there, true);
        let asked = world.asks_to_schedule_as("gone-3", "sorrel", true);
        let card = world.cards().pop().unwrap();
        let mut said = card.fields.iter().map(|field| field.value.as_str());
        assert!(said.any(|said| said.contains("can't be read")));
        world.approves(&asked);
        let [last, ..] = &crate::decisions::list(&log)[..] else {
            unreachable!("the decision isn't kept")
        };
        assert_eq!((last.chat_id.as_ref(), last.apart), (Some(&there), true));
        assert!(!last.fields.is_empty(), "the chat may be there still");
    });
}

/// What the broker says of its own accord is said in the chat it's about, and
/// in the main one when it's of none or of one that was deleted. What a
/// deleted chat's run says is said nowhere.
#[test]
fn a_notice_is_said_in_the_chat_its_about() {
    world("ops-notice", |world| {
        let (stays, gone) = (world.open("Stays"), world.open("Gone"));
        world.delete(&gone);
        let board = board(world.config);
        board.tell_in(Some(&stays), "a");
        board.tell_in(Some(&gone), "b");
        board.tell_in(Some(LOCAL_CHAT), "c");
        board.tell_in(None, "d");
        board.tell_from_run(Some(&stays), "e", Some(String::from("user/1")));
        board.tell_from_run(Some(LOCAL_CHAT), "f", None);
        board.tell_from_run(None, "g", None);
        // What its run still says isn't said in another chat.
        board.tell_from_run(Some(&gone), "h", None);
        let said: Vec<(String, String)> = world
            .said()
            .into_iter()
            .map(|(chat, author, text)| {
                assert_eq!(author, ChatAuthor::System);
                (chat, text)
            })
            .collect();
        let main = || String::from(LOCAL_CHAT);
        let expected = [
            (stays.clone(), "a"),
            (main(), "b"),
            (main(), "c"),
            (main(), "d"),
            (stays, "e"),
            (main(), "f"),
            (main(), "g"),
        ]
        .map(|(chat, text)| (chat, text.to_owned()));
        assert_eq!(said, expected);
    });
}

/// What the owner approved and something else took back, in a chat that's
/// still there, is said not to have run: only a deleted chat's isn't.
#[test]
fn what_was_taken_back_in_a_chat_thats_there_is_said() {
    world("ops-taken-back", |world| {
        let side = world.open("Mine");
        let _asks = board(world.config).of_chat("task-side", &side);
        for task in ["task-main", "task-side"] {
            let id = world.asks_to_schedule(task, "read the news");
            world.approves(&id);
            assert!(board(world.config).approvals().withdraw(&id));
            let said = world.works().unwrap();
            assert!(said.ends_with("it is no longer approved."));
        }
    });
}

/// Deleting a chat leaves nothing of it to happen later: its queued message
/// goes, its run is stopped, what that run asked to do later is held, a card
/// waiting is taken back, a yes nothing used yet does nothing, and what comes
/// after is taken back at once. Another chat's all stays. Only that the card
/// closed is said, and nothing in it is left on the stream or on the disk.
#[test]
fn a_deleted_chat_leaves_nothing_to_happen_later() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::Stoppable;
    world("ops-leftovers", |world| {
        let (gone, stays) = (world.open("Gone"), world.open("Stays"));
        let side = world.sides.get(&gone).unwrap();
        world.sends(&gone, "a secret plan");
        world.sends(&stays, "another's");
        let cell = "run-000000000000000007841001";
        crate::follow_ups::began(cell, &side.hub, 0);
        let hit = HeldHit::default();
        let _run = Stoppable::new(cell, &hit);
        let store = SealedScheduleStore::new(&world.config.scheduler.root, world.key);
        let mut later = daily("sch-later");
        later.asked_by = Some(cell.to_owned());
        assert!(store.insert(&later).unwrap());
        let of_gone = board(world.config).of_chat("t-gone", &gone);
        let _of_stays = board(world.config).of_chat("t-stays", &stays);
        let approved = world.asks_to_schedule("t-gone", "Approved.");
        world.approves(&approved);
        let waiting = world.asks_to_schedule("t-gone", "Waits.");
        let others = world.asks_to_schedule("t-stays", "Another's.");

        world.delete(&gone);

        assert!(hit.stopped());
        let [held]: [Schedule; 1] = world.schedules().try_into().unwrap();
        assert!(held.ledger.exhausted, "for the owner to let go");
        assert_eq!(side.hub.waiting(), Vec::<String>::new());
        let state = |id: &str| board(world.config).approvals().get(id).unwrap().state;
        assert_eq!(state(&waiting), State::Withdrawn);
        assert_eq!(state(&approved), State::Withdrawn);
        assert_eq!(state(&others), State::Pending);
        assert_eq!(world.works(), None, "and nothing is said of it");
        // What its run asks as it's stopped.
        let late = world.asks_to_schedule("t-gone", "Late.");
        assert_eq!(state(&late), State::Withdrawn);
        drop(of_gone);
        assert_eq!(world.schedules().len(), 1);
        let stream = world.on_the_stream();
        for left in [gone.as_str(), "secret plan", "Waits.", "Approved.", "Late."] {
            assert!(!stream.contains(left), "{left} is left: {stream}");
        }
        // Bound first: clippy 1.85 takes it for a mistake inside `assert!`.
        let closed = format!("\"kind\":\"confirmation_closed\",\"confirmation_id\":\"{waiting}\"");
        assert!(stream.contains(&closed));
        assert!(stream.contains("another's"));
        let _ = crate::follow_ups::ended(cell);
        world.sides.finish(&gone);
        assert_eq!(world.left_of(&gone), [""; 0]);
        assert_ne!(world.left_of(&stays), [""; 0]);
    });
}

/// What the owner decided says which side chat it was asked in, for an app
/// that knows there are any, and is kept once that chat is deleted. Any other
/// app is given the main chat's alone (WO-078).
#[test]
fn a_decision_says_which_chat_it_was_asked_in() {
    world("ops-decisions", |world| {
        let id = world.open("Mine");
        let log = world.config.scheduler.decisions_log();
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(log);
        let main = world.asks_to_schedule("main-task", "Water the plants.");
        let asks = board(world.config).of_chat("side-task", &id);
        let aside = world.asks_to_schedule("side-task", "Feed the cat.");
        drop(asks);
        world.approves(&main);
        world.approves(&aside);
        let decided = |side_chats: bool| -> Vec<(String, Option<String>)> {
            let listed = world.does(&UiAction::ListDecisions { side_chats });
            let UiActionResult::Decisions { decisions } = listed else {
                unreachable!("the decisions aren't given")
            };
            let of = decisions.into_iter();
            of.map(|one| (one.confirmation_id, one.chat_id)).collect()
        };
        let both = [(aside, Some(id.clone())), (main.clone(), None)];
        assert_eq!(decided(true), both);
        assert_eq!(decided(false), [(main, None)]);
        world.delete(&id);
        world.sides.finish(&id);
        assert_eq!(decided(true), both, "what was decided stays");
    });
}

/// What the owner decided in a separate chat goes with it (WO-082), what was
/// asked there once it shared does not, and a chat that always shared keeps
/// its own.
#[test]
fn what_was_asked_in_a_separate_chat_goes_with_it() {
    world("ops-decisions-apart", |world| {
        let log = world.config.scheduler.decisions_log();
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(log.clone());
        let answers = |id: &str, apart: bool| {
            let asks = board(world.config).of_chat("side-task", id).apart(apart);
            let what = format!("Feed the cat, {apart}, in {id}.");
            let asked = world.asks_to_schedule("side-task", &what);
            drop(asks);
            world.approves(&asked);
        };
        let [was_apart, is_apart, shares] = ["a", "b", "c"].map(|title| world.open(title));
        for (id, apart) in [
            (&was_apart, true),
            (&was_apart, false),
            (&is_apart, false),
            (&shares, false),
        ] {
            answers(id, apart);
        }
        world
            .sides
            .set_memory(&is_apart, ChatMemory::Separate, &[])
            .unwrap();
        for id in [&was_apart, &is_apart, &shares] {
            world.delete(id);
            world.sides.finish(id);
        }
        let mut decided = crate::decisions::list(&log);
        decided.reverse();
        let said: Vec<bool> = decided.iter().map(|one| !one.fields.is_empty()).collect();
        assert_eq!(said, [false, true, false, true]);
        let kept = std::fs::read_to_string(&log).unwrap();
        assert_eq!(kept.matches("Feed the cat").count(), 2);
        assert_eq!(kept.matches(crate::decisions::ASKED_APART).count(), 2);
    });
}

/// What was decided in a separate chat, and couldn't be let go of as it was
/// deleted, goes at the next start, and the chat's line with it (WO-082).
#[test]
fn decisions_that_couldnt_go_do_at_the_next_start() {
    world("ops-decisions-stuck", |world| {
        let log = world.config.scheduler.decisions_log();
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(log.clone());
        let id = world.open("Mine");
        let asks = board(world.config).of_chat("side-task", &id).apart(true);
        let asked = world.asks_to_schedule("side-task", "Feed the cat.");
        drop(asks);
        world.approves(&asked);
        let aside = log.with_extension("aside");
        std::fs::rename(&log, &aside).unwrap();
        std::fs::create_dir(&log).unwrap();
        world.delete(&id);
        world.sides.finish(&id);
        let store = ConversationStore::of(world.config, world.key).unwrap();
        let lines = || store.side_chats().unwrap().len();
        assert_eq!(lines(), 1, "it's tried again");
        std::fs::remove_dir(&log).unwrap();
        std::fs::rename(&aside, &log).unwrap();
        let _next = SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!(lines(), 0);
        let [one]: [_; 1] = crate::decisions::list(&log).try_into().unwrap();
        assert_eq!(one.summary, crate::decisions::ASKED_APART);
    });
}

/// A block of a site answers what waits for it in every chat (WO-077): each
/// card closes in its own chat, and its decision says which that was.
#[test]
fn a_block_answers_each_chats_card_in_its_chat() {
    let sites = |config: &mut Config| {
        config.web.grants = config.vault.root.with_file_name("sites");
    };
    world_set("ops-block", sites, |world| {
        let id = world.open("Mine");
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(world.config.scheduler.decisions_log());
        let asks = |site: &str, task: &str| {
            let ask = crate::approval_board::SiteAsk {
                site,
                url: site,
                reason: "to read it",
                led: None,
                standing: false,
                granted: false,
                visit: false,
                warning: None,
                before: None,
                reads: None,
            };
            let asked = board(world.config).propose_site(&ask, task, now());
            asked.unwrap().id
        };
        let main = asks("https://shop.example", "main-task");
        let of_side = board(world.config).of_chat("side-task", &id);
        let aside = asks("https://m.shop.example", "side-task");
        drop(of_side);
        let op = hatchling_core::ui::GrantOp::Block {
            site: String::from("https://shop.example"),
        };
        let blocked = world.does(&UiAction::ManageGrants { op });
        assert!(
            matches!(
                blocked,
                UiActionResult::Grants {
                    outcome: hatchling_core::ui::GrantResult::Blocked { .. }
                }
            ),
            "{blocked:?}"
        );
        // Whose each decision is, by what an app that knows no side chats is
        // sent.
        let told: BTreeMap<String, bool> = world
            .bus
            .wait_told(None, Duration::ZERO)
            .into_iter()
            .filter_map(|told| {
                if let UiEventBody::ConfirmationDecided {
                    confirmation_id, ..
                } = told.event.body
                {
                    Some((confirmation_id, told.side))
                } else {
                    None
                }
            })
            .collect();
        let expected = BTreeMap::from([(main.clone(), false), (aside.clone(), true)]);
        assert_eq!(told, expected);
        let listed = world.does(&UiAction::ListDecisions { side_chats: true });
        let UiActionResult::Decisions { decisions } = listed else {
            unreachable!("the decisions aren't given")
        };
        let of: BTreeMap<String, Option<String>> = decisions
            .into_iter()
            .map(|one| (one.confirmation_id, one.chat_id))
            .collect();
        assert_eq!(of, BTreeMap::from([(main, None), (aside, Some(id))]));
    });
}

/// A card to browse signed in that waits in a side chat, for another page,
/// is taken back by a block of a site it names (WO-077). That's said as of its
/// chat, and as nothing the owner decided; the main chat's card for a site the
/// block doesn't cover waits on.
#[test]
fn a_block_takes_back_a_side_chats_card_that_names_the_site() {
    let sites = |config: &mut Config| {
        config.web.grants = config.vault.root.with_file_name("sites");
    };
    world_set("ops-block-named", sites, |world| {
        let id = world.open("Mine");
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        board(world.config).keep_decisions(world.config.scheduler.decisions_log());
        let asks = |profile: &str, also: &str, task: &str| {
            let ask = crate::approval_board::SignedAsk {
                profile: profile.to_owned(),
                action: serde_json::json!({"browse": profile}),
                fingerprint: serde_json::json!({"browse": profile}),
                summary: String::from("Browse signed in"),
                fields: Vec::new(),
                scopes: vec![hatchling_core::ui::GrantScope::Task],
                browsing: true,
                site: String::from("https://mail.example"),
                sites: vec![String::from("mail.example:443"), also.to_owned()],
            };
            let asked = board(world.config).propose_signed(ask, task, now());
            asked.unwrap().id
        };
        let main = asks("other", "cdn.example:443", "main-task");
        let _of_side = board(world.config).of_chat("side-task", &id);
        let aside = asks("mine", "login.shop.example:443", "side-task");
        crate::site_blocks::tests::blocks(world.config, world.key, "https://shop.example");
        let state = |id: &str| board(world.config).approvals().get(id).unwrap().state;
        assert_eq!(state(&aside), State::Withdrawn);
        assert_eq!(state(&main), State::Pending);
        let ended: Vec<(String, bool)> = world
            .bus
            .wait_told(None, Duration::ZERO)
            .into_iter()
            .filter_map(|told| {
                if let UiEventBody::ConfirmationClosed {
                    confirmation_id, ..
                }
                | UiEventBody::ConfirmationDecided {
                    confirmation_id, ..
                } = told.event.body
                {
                    Some((confirmation_id, told.side))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ended, [(aside, true)]);
        let listed = world.does(&UiAction::ListDecisions { side_chats: true });
        let UiActionResult::Decisions { decisions } = listed else {
            unreachable!("the decisions aren't given")
        };
        assert!(decisions.is_empty(), "the owner answered none");
    });
}

/// What the owner asked in a side chat, whose answer ran out of steps, can be
/// kept for later from there too, once. One deleted since offers nothing.
#[test]
fn what_was_asked_in_a_side_chat_is_kept_for_later() {
    use hatchling_core::ui::{SuggestionOp, SuggestionResult};
    world("ops-keep", |world| {
        let (stays, gone) = (world.open("Stays"), world.open("Gone"));
        std::fs::create_dir_all(world.config.scheduler.owner_dir()).unwrap();
        for (id, run) in [(&stays, "run-stays"), (&gone, "run-gone")] {
            let hub = world.sides.get(id).unwrap().hub;
            let (words, said) = (format!("asked in {run}"), String::from("this far"));
            hub.offer(String::from(run), words, said, hub.conversation());
        }
        let keeps = |run: &str| {
            let run = run.to_owned();
            let op = SuggestionOp::Keep { run };
            let kept = world.does(&UiAction::ManageSuggestions { op });
            let UiActionResult::Suggestions { outcome } = kept else {
                unreachable!("the Ideas page didn't answer")
            };
            outcome
        };
        world.delete(&gone);
        assert_eq!(keeps("run-gone"), SuggestionResult::NotFound);
        // The Ideas page is every chat's: nothing goes there from one that's
        // separate (WO-082).
        let set = |memory| world.sides.set_memory(&stays, memory, &[]).unwrap();
        set(ChatMemory::Separate);
        assert_eq!(keeps("run-stays"), SuggestionResult::NotFound);
        set(ChatMemory::Shared);
        let SuggestionResult::Changed { suggestion } = keeps("run-stays") else {
            unreachable!("it wasn't kept")
        };
        assert_eq!(suggestion.summary, "asked in run-stays");
        assert_eq!(keeps("run-stays"), SuggestionResult::NotFound, "once");
    });
}

/// What the owner is told of a deleted chat, `parts` of which couldn't go.
fn stayed(parts: &str) -> String {
    format!(
        "The chat you deleted isn't all gone: {parts} may still be on this computer. Hatchling tries again when it next starts, and its log says why."
    )
}

/// What of a deleted chat couldn't go is named to the owner, and no more:
/// its messages, what it asked that waits, its runs' traces, each two of
/// them, or the whole of it when not even the list can be read.
#[test]
fn what_stayed_of_a_deleted_chat_is_said_and_only_that() {
    let messages = "its messages";
    let asked = "what it asked to remember or forget";
    let decided = "what you decided in it";
    let traces = "what its runs' models were sent";
    for (at, (stuck, said)) in [
        (vec![messages], format!("its name and {messages}")),
        (vec![asked], format!("its name and {asked}")),
        (vec![decided], format!("its name and {decided}")),
        (vec![traces], format!("its name and {traces}")),
        (
            vec![messages, asked],
            format!("its name, {messages} and {asked}"),
        ),
        (
            vec![messages, asked, traces],
            format!("its name, {messages}, {asked} and {traces}"),
        ),
        (
            vec!["the list"],
            format!("its name, {messages}, {asked}, {decided} and {traces}"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        world_set(&format!("ops-stayed-{at}"), tracing, |world| {
            let id = world.open("Mine");
            world.sends(&id, "hello");
            let [_, side, _] = traced(world.config, world.key, &id);
            world.delete(&id);
            let conversation = &world.config.scheduler.conversation;
            if stuck.contains(&messages) {
                // A folder in an entry's place can't be removed as one.
                let entry = conversation.join(world.left_of(&id).first().unwrap());
                std::fs::remove_file(&entry).unwrap();
                std::fs::create_dir(&entry).unwrap();
            }
            if stuck.contains(&asked) {
                let page = world.config.scheduler.root.join("review-index");
                // Not one that's damaged, which a later start couldn't help.
                std::fs::create_dir(page).unwrap();
            }
            if stuck.contains(&decided) {
                std::fs::create_dir_all(world.config.scheduler.decisions_log()).unwrap();
            }
            if stuck.contains(&traces) {
                let _stuck = Stuck::request_of(world.config, &side);
            }
            if stuck.contains(&"the list") {
                std::fs::write(conversation.join("chats"), b"unread").unwrap();
            }
            world.sides.finish(&id);
            let told = [(String::from(LOCAL_CHAT), ChatAuthor::System, stayed(&said))];
            assert_eq!(world.said(), told);
        });
    }
}

/// The runs whose traces are kept in these tests, each by its cell and chat.
fn traced(config: &Config, key: &dyn OpensStores, side: &str) -> [String; 3] {
    traced_at(config, key, side, now() - 10)
}

/// [`traced`], the runs having `started` then: a run is known by that too.
fn traced_at(config: &Config, key: &dyn OpensStores, side: &str, started: i64) -> [String; 3] {
    let traces = TraceStore::of(config, key).unwrap();
    let runs = [
        ("run-main", Some(LOCAL_CHAT)),
        ("run-side", Some(side)),
        ("run-scheduled", None),
    ];
    runs.map(|(cell, chat)| {
        let calls = recorded(&[("ask", Some("said"))], started);
        traces.keep(cell, chat, started, calls, now()).unwrap();
        run_name(cell, started)
    })
}

/// Turns tracing on, in the store beside the schedules'.
fn tracing(config: &mut Config) {
    config.scheduler.trace = config.scheduler.root.with_extension("trace");
}

/// `config` with tracing turned off since.
fn untraced(config: &Config) -> Config {
    let mut off = config.clone();
    off.scheduler.trace = std::path::PathBuf::new();
    off
}

/// Makes the directory `path`, as Hatchling makes a store's: its user's alone.
fn make_private(path: &std::path::Path) {
    use std::os::unix::fs::DirBuilderExt as _;
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700).create(path).unwrap();
}

/// Whether anything is where `config` traces.
fn is_traced(config: &Config) -> bool {
    config.scheduler.trace.symlink_metadata().is_ok()
}

/// A deleted chat's runs' traces go with it, and no other's do: not the main
/// chat's, not a scheduled run's. With tracing off since, none is kept, so
/// what the start couldn't remove goes whole.
#[test]
fn a_deleted_chats_traces_go_and_no_others() {
    world_set("ops-traces", tracing, |world| {
        let id = world.open("Mine");
        let [main, _, scheduled] = traced(world.config, world.key, &id);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        for off in [false, true] {
            let config = if off {
                untraced(world.config)
            } else {
                world.config.clone()
            };
            let keys = world.keys_with(&config);
            let sides = SideChats::at_start(&config, &keys, world.hub);
            let id = if off {
                sides.open("Mine").unwrap().id
            } else {
                id.clone()
            };
            sides.remove(&id, &[]).unwrap();
            sides.finish(&id);
            assert_eq!(sides.list().unwrap(), []);
            assert_eq!(is_traced(world.config), !off);
            if !off {
                assert_eq!(names(&traces), [main.clone(), scheduled.clone()]);
            }
        }
        assert_eq!(world.said(), []);
    });
}

/// With tracing off, what's left that can't go yet holds up no deleted chat,
/// whether its runs' traces are in it or not: a broker with tracing off has no
/// key to tell. It's said in the main chat as tracing's, and not as the
/// chat's, where a chat was deleted and where a conversation starts. Once it
/// can go, it does, and nothing more is said of it.
#[test]
fn what_tracing_left_and_cant_go_is_said_and_holds_up_no_chat() {
    world_set("ops-traces-left", tracing, |world| {
        let id = world.open("Traced");
        let _runs = traced(world.config, world.key, &id);
        // Another store of Hatchling's in the folder: it's kept, whole.
        let within = world.config.scheduler.trace.join("artifacts");
        make_private(&within);
        let mut held = untraced(world.config);
        held.artifacts.root.clone_from(&within);
        let new = |config: &Config| {
            let bus = Arc::clone(&world.bus);
            let keys = world.keys_with(config);
            let ops = Ops::new(config, &keys, world.skills, Some(world.hub), bus);
            let owner = Caller::new(String::from("uid 1000"), held_grants(config));
            let begin = UiAction::NewConversation {
                chat_id: String::from(LOCAL_CHAT),
                idea: None,
                forget: false,
            };
            let done = ops.handle(&owner, &begin, &mut Replies::default());
            assert_eq!(done.1, ApiOutcome::Served);
        };
        let keys = world.keys_with(&held);
        let sides = SideChats::at_start(&held, &keys, world.hub);
        let since = sides.open("Since").unwrap().id;
        let store = ConversationStore::of(world.config, world.key).unwrap();
        for id in [&id, &since] {
            sides.remove(id, &[]).unwrap();
            sides.finish(id);
            let lines = store.side_chats().unwrap();
            assert!(lines.iter().all(|line| line.id != *id), "it has its line");
        }
        new(&held);
        assert!(within.is_dir());
        let begun = crate::api_ops::NEW_CONVERSATION_KEPT;
        let main = |text: String| (String::from(LOCAL_CHAT), ChatAuthor::System, text);
        let left = "Tracing is off, but some of what it kept of earlier runs couldn't be removed, and is still on this computer. Hatchling tries again when it next starts, and its log says why.";
        let said = [
            main(String::from(left)),
            main(String::from(left)),
            main(format!("{begun} {}", crate::api_ops::TRACES_STAYED)),
        ];
        assert_eq!(world.said(), said);
        let freed = untraced(world.config);
        new(&freed);
        assert!(!is_traced(world.config));
        assert_eq!(world.said().last(), Some(&main(String::from(begun))));
    });
}

/// What a chat asked to be remembered or forgotten, and still waits on the
/// Memory page, goes when it's deleted, though its traces can't: another
/// chat's waits on. While the page can't be read, the chat keeps its line, for
/// the next start to do it.
#[test]
fn a_deleted_chats_waiting_memories_go_with_it() {
    use hatchling_core::ui::ReviewKind;
    world_set("ops-waiting", tracing, |world| {
        let (id, other) = (world.open("Mine"), world.open("Other"));
        let [_, side, _] = traced(world.config, world.key, &id);
        let scheduler = &world.config.scheduler;
        for (kind, chat) in [
            (ReviewKind::Remember, &id),
            (ReviewKind::Forget, &id),
            (ReviewKind::Remember, &other),
        ] {
            let asked = crate::review_queue::Proposal {
                proposed_by: "chat",
                kind,
                target: None,
                change: chat,
                why: "it was asked",
                evidence: &[crate::review_queue::asked_in(chat)],
            };
            crate::review_queue::propose(scheduler, world.key, &asked, Timestamp::now()).unwrap();
        }
        let stuck = Stuck::request_of(world.config, &side);
        world.delete(&id);
        world.sides.finish(&id);
        let waiting = crate::review_queue::list(scheduler, world.key).unwrap();
        assert!(matches!(&waiting[..], [one] if one.change == other));
        assert_eq!(world.left_of(&id), [""; 0]);
        stuck.frees();
        let page = scheduler.root.join("review-index");
        let was = std::fs::read(&page).unwrap();
        // Not one that's damaged, which another try couldn't help.
        std::fs::remove_file(&page).unwrap();
        std::fs::create_dir(&page).unwrap();
        world.delete(&other);
        world.sides.finish(&other);
        let store = ConversationStore::of(world.config, world.key).unwrap();
        let going = || -> Vec<String> {
            let line = store.side_chats().unwrap().into_iter();
            line.map(|chat| chat.id).collect()
        };
        let both = [&id, &other].map(String::as_str).join(" ");
        assert_eq!(going().join(" "), both);
        std::fs::remove_dir(&page).unwrap();
        std::fs::write(&page, was).unwrap();
        let started = SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!(started.all().len(), 0);
        assert_eq!(going(), [""; 0]);
        let waiting = crate::review_queue::list(scheduler, world.key).unwrap();
        assert!(waiting.is_empty());
    });
}

/// What doesn't read holds up no deleted chat: a damaged item on the Memory
/// page, which was another chat's, a damaged list of traces, and a damaged
/// list of what waits there. The log says so, and names no chat by its title.
#[test]
fn what_doesnt_read_holds_up_no_deleted_chat() {
    use hatchling_core::ui::ReviewKind;
    world_set("ops-damaged", tracing, |world| {
        let (id, other) = (world.open("Zanzibar"), world.open("Other"));
        let _runs = traced(world.config, world.key, &id);
        let scheduler = &world.config.scheduler;
        for chat in [&id, &other] {
            let asked = crate::review_queue::Proposal {
                proposed_by: "chat",
                kind: ReviewKind::Remember,
                target: None,
                change: chat,
                why: "it was asked",
                evidence: &[crate::review_queue::asked_in(chat)],
            };
            crate::review_queue::propose(scheduler, world.key, &asked, Timestamp::now()).unwrap();
        }
        let waiting = crate::review_queue::list(scheduler, world.key).unwrap();
        let of_other = waiting.iter().find(|item| item.change == other).unwrap();
        let entries = std::fs::read_dir(&scheduler.root).unwrap();
        let mut entries = entries.map(|entry| entry.unwrap().path());
        let item = entries.find(|path| path.to_string_lossy().contains(&of_other.item_id));
        std::fs::write(item.unwrap(), b"unread").unwrap();
        spoil_the_index(world.config);
        let logged = crate::test_log::captured(|| {
            world.delete(&id);
            world.sides.finish(&id);
        });
        let store = ConversationStore::of(world.config, world.key).unwrap();
        let listed = store.side_chats().unwrap();
        assert!(
            matches!(&listed[..], [one] if one.id == other),
            "the deleted chat still has its line"
        );
        assert_eq!(world.said(), []);
        assert!(logged.contains("traces"), "the log doesn't say so");
        assert!(!logged.contains("Zanzibar"), "the log has the title");
        // Nor does the list of what waits there, once it's damaged.
        let page = scheduler.root.join("review-index");
        std::fs::write(&page, b"unread").unwrap();
        let logged = crate::test_log::captured(|| {
            world.delete(&other);
            world.sides.finish(&other);
        });
        assert_eq!(store.side_chats().unwrap(), []);
        assert_eq!(world.said(), []);
        assert_eq!(std::fs::read(&page).unwrap(), b"unread");
        assert!(logged.contains("Memory page"), "the log doesn't say so");
    });
}

/// A side chat deleted with tracing off, while what tracing left couldn't be
/// removed, has its runs' traces there still. Once tracing is on again they
/// go as the broker starts, and no others do: not another side chat's, the
/// main chat's or a scheduled run's.
#[test]
fn traces_a_chat_left_behind_go_once_tracing_is_on_again() {
    world_set("ops-traces-back", tracing, |world| {
        let (id, stays) = (world.open("Mine"), world.open("Stays"));
        let [main, _, scheduled] = traced(world.config, world.key, &id);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        let calls = recorded(&[("ask", Some("said"))], now());
        traces
            .keep("run-stays", Some(&stays), now(), calls, now())
            .unwrap();
        let mut kept = names(&traces);
        kept.retain(|run| !run.starts_with("run-side"));
        assert!(kept.contains(&main) && kept.contains(&scheduled) && kept.len() == 3);
        // Another broker traces there meanwhile.
        let other = crate::trace_store::hold(world.config, world.key).unwrap();
        let off = untraced(world.config);
        let keys = world.keys_with(&off);
        let sides = SideChats::at_start(&off, &keys, world.hub);
        sides.remove(&id, &[]).unwrap();
        sides.finish(&id);
        assert_eq!(sides.list().unwrap().len(), 1, "it holds up no chat");
        assert_eq!(names(&traces).len(), 4);
        drop(other);
        let on = SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!(on.all().len(), 1);
        assert_eq!(names(&traces), kept);
    });
}

/// Which side chats there were isn't known from a list that can't be read,
/// or from none at all: then no traces go for it, at any start.
#[test]
fn without_a_list_that_reads_no_chats_traces_go() {
    world_set("ops-traces-unlisted", tracing, |world| {
        let id = world.open("Mine");
        let runs = traced(world.config, world.key, &id);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        let list = world.config.scheduler.conversation.join("chats");
        let start = || {
            SideChats::at_start(world.config, world.key, world.hub)
                .all()
                .len()
        };
        let was = std::fs::read(&list).unwrap();
        std::fs::write(&list, b"unread").unwrap();
        assert_eq!(start(), 0);
        assert_eq!(names(&traces), runs, "with one that can't be read");
        std::fs::remove_file(&list).unwrap();
        assert_eq!(start(), 0);
        assert_eq!(names(&traces), runs, "with none");
        std::fs::write(&list, was).unwrap();
        assert_eq!(start(), 1);
        assert_eq!(names(&traces), runs, "with the one there was");
    });
}

/// What of a deleted chat couldn't go comes before what tracing left, and
/// that it's tried again is said once.
#[test]
fn what_stayed_of_a_chat_is_said_before_what_tracing_left() {
    world_set("ops-both-left", tracing, |world| {
        let _runs = traced(world.config, world.key, "chat-other");
        let within = world.config.scheduler.trace.join("artifacts");
        make_private(&within);
        let mut held = untraced(world.config);
        held.artifacts.root.clone_from(&within);
        make_private(&held.scheduler.root);
        let keys = world.keys_with(&held);
        let sides = SideChats::at_start(&held, &keys, world.hub);
        let id = sides.open("Mine").unwrap().id;
        let page = held.scheduler.root.join("review-index");
        std::fs::create_dir(page).unwrap();
        sides.remove(&id, &[]).unwrap();
        sides.finish(&id);
        let left = "The chat you deleted isn't all gone: its name and what it asked to remember or forget may still be on this computer. Tracing is off, but some of what it kept of earlier runs couldn't be removed, and is still on this computer. Hatchling tries again when it next starts, and its log says why.";
        let said = (
            String::from(LOCAL_CHAT),
            ChatAuthor::System,
            String::from(left),
        );
        assert_eq!(world.said(), [said]);
    });
}

/// The owner sets what a side chat shares as they open it, and later
/// (WO-082). Set, its run is stopped, and no other chat's; what waits there
/// still waits. Set to what it is already, nothing is stopped.
#[test]
fn what_a_side_chat_shares_is_set_and_stops_its_run_alone() {
    world("ops-shares", |world| {
        let opened = world.chats(SideChatOp::Open {
            title: String::from("Taxes"),
            memory: ChatMemory::Separate,
        });
        let SideChatResult::Opened { chat } = opened else {
            unreachable!("not opened")
        };
        assert_eq!(chat.memory, ChatMemory::Separate);
        let (one, two) = (chat.chat_id, world.open("Two"));
        let hub_of = |id: &str| world.sides.get(id).unwrap().hub;
        let cells = [
            "run-000000000000000008242001",
            "run-000000000000000008242002",
            "run-000000000000000008242003",
        ];
        let hits: [HeldHit; 3] = std::array::from_fn(|_| HeldHit::default());
        let _runs: Vec<Stoppable> = std::iter::zip(cells, &hits)
            .map(|(cell, hit)| Stoppable::new(cell, hit))
            .collect();
        for (cell, hub) in std::iter::zip(cells, [&hub_of(&one), world.hub, &hub_of(&two)]) {
            crate::follow_ups::began(cell, hub, 0);
        }
        world.sends(&one, "It waits.");
        let over = || hits.each_ref().map(HeldHit::over);
        let set = |memory| {
            let set = world.chats(SideChatOp::SetMemory {
                chat_id: one.clone(),
                memory,
                uses: Vec::new(),
            });
            let SideChatResult::MemorySet { chat, .. } = set else {
                unreachable!("not set")
            };
            assert_eq!((&chat.chat_id, chat.memory), (&one, memory));
        };
        set(ChatMemory::Separate);
        assert_eq!(over(), [false; 3], "it is that already");
        set(ChatMemory::Shared);
        assert_eq!(over(), [true, false, false]);
        assert_eq!(hub_of(&one).waiting(), ["It waits."]);
        let kept: Vec<ChatMemory> = world
            .sides
            .list()
            .unwrap()
            .iter()
            .map(|chat| chat.memory)
            .collect();
        assert_eq!(kept, [ChatMemory::Shared; 2]);
        for cell in cells {
            let _ = crate::follow_ups::ended(cell);
        }
    });
}

/// What the owner wrote while a side chat was separate doesn't go into it once
/// it shares (WO-082): it's refused, and nothing of it is kept, shown or
/// waits. Any other message goes to the chat as it is, one the app says nothing
/// of among them. The main chat always shares.
#[test]
fn what_was_written_apart_is_refused_once_the_chat_shares() {
    use ChatMemory::{Separate, Shared};
    world("ops-written-apart", |world| {
        let id = world.open("Taxes");
        let hub = world.sides.get(&id).unwrap().hub;
        let sends = |chat_id: &str, memory| {
            let (chat_id, text) = (chat_id.to_owned(), String::from("My rent is 900."));
            world.does(&UiAction::SendMessage {
                chat_id,
                text,
                memory,
            })
        };
        let goes = |memory| {
            let sent = sends(&id, memory);
            matches!(sent, UiActionResult::MessageAccepted { .. })
        };
        let shows = refused(ActionRefusal::ChatShares);
        for main in [LOCAL_CHAT, &id] {
            assert_eq!(sends(main, Some(Separate)), shows);
        }
        assert!(hub.waiting().is_empty() && world.hub.waiting().is_empty());
        assert_eq!(world.said(), []);
        assert_eq!([None, Some(Shared)].map(goes), [true; 2]);
        world.sides.set_memory(&id, Separate, &[]).unwrap();
        assert_eq!([None, Some(Shared), Some(Separate)].map(goes), [true; 3]);
        assert_eq!(hub.waiting().len(), 5);
        world.sides.set_memory(&id, Shared, &[]).unwrap();
        assert!(!goes(Some(Separate)));
        world.delete(&id);
        assert_eq!(
            sends(&id, Some(Separate)),
            refused(ActionRefusal::NoSuchChat)
        );
    });
}

/// Chats still being removed don't count towards the 32 there may be. They're
/// bounded all the same, and then what's said isn't that there are 32.
#[test]
fn chats_being_removed_leave_room_up_to_a_bound() {
    world("ops-room", |world| {
        let open = |title: &str| SideChatOp::Open {
            title: title.to_owned(),
            memory: ChatMemory::Shared,
        };
        let going: Vec<String> = (0..32).map(|_| world.open("Going")).collect();
        for id in &going {
            world.delete(id);
        }
        let stays: Vec<String> = (0..32).map(|_| world.open("Stays")).collect();
        assert_eq!(world.listed().len(), 32);
        assert_eq!(world.why_not(open("x")).0, SideChatRefusal::Full);
        world.delete(stays.first().unwrap());
        let (reason, said) = world.why_not(open("x"));
        assert_eq!(reason, SideChatRefusal::Failed);
        assert_eq!(
            said,
            "Too many chats you deleted are still being removed, so no other can be opened. Hatchling tries again when it next starts, and its log says why."
        );
        world.sides.finish(going.first().unwrap());
        world.open("x");
    });
}

/// A deleted chat whose traces can't all be removed keeps its line, marked to
/// go, and is shown and served no more: each next start tries again, until
/// they're gone, and the line with them.
#[test]
fn a_chat_whose_traces_stay_is_finished_at_a_later_start() {
    world_set("ops-traces-stuck", tracing, |world| {
        let id = world.open("Mine");
        let [main, side, scheduled] = traced(world.config, world.key, &id);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        let stuck = Stuck::request_of(world.config, &side);
        world.delete(&id);
        world.sides.finish(&id);
        let stays = stayed("its name and what its runs' models were sent");
        let told = [(String::from(LOCAL_CHAT), ChatAuthor::System, stays)];
        assert_eq!(world.said(), told);
        let store = ConversationStore::of(world.config, world.key).unwrap();
        let is_left = || {
            let line = store.side_chats().unwrap();
            assert!(matches!(&line[..], [one] if one.id == id && one.going));
            let runs = [main.clone(), side.clone(), scheduled.clone()];
            assert_eq!(names(&traces), runs);
        };
        is_left();
        assert_eq!(world.listed(), []);
        assert_eq!(world.sides.all().len(), 0);
        let start = || SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!(start().all().len(), 0);
        is_left();
        stuck.frees();
        assert_eq!(start().all().len(), 0);
        assert_eq!(store.side_chats().unwrap(), []);
        assert_eq!(names(&traces), [main.clone(), scheduled.clone()]);
        assert_eq!(world.said(), told, "each start says nothing more");
    });
}

/// A new conversation forgets the traces of the chat it's in alone: started
/// in the main chat it leaves a side chat's and a scheduled run's, and in the
/// side chat it leaves the others'. With tracing off since, it leaves none.
#[test]
fn a_new_conversation_forgets_the_traces_of_its_own_chat() {
    world_set("ops-traces-new", tracing, |world| {
        let id = world.open("Mine");
        let started = now() - 10;
        let [main, side, scheduled] = traced_at(world.config, world.key, &id, started);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        let new = |chat_id: &str| {
            let chat_id = chat_id.to_owned();
            let idea = None;
            let begun = world.does(&UiAction::NewConversation {
                chat_id,
                idea,
                forget: false,
            });
            assert!(matches!(begun, UiActionResult::ConversationStarted { .. }));
        };
        new(LOCAL_CHAT);
        assert_eq!(names(&traces), [side, scheduled.clone()]);
        assert!(!names(&traces).contains(&main));
        let [again, ..] = traced_at(world.config, world.key, &id, started);
        new(&id);
        assert_eq!(names(&traces).len(), 2);
        assert!(names(&traces).contains(&again));
        assert!(names(&traces).contains(&scheduled));
        let off = untraced(world.config);
        let bus = Arc::clone(&world.bus);
        let keys = world.keys_with(&off);
        let ops = Ops::new(&off, &keys, world.skills, Some(world.hub), bus);
        let owner = Caller::new(String::from("uid 1000"), held_grants(&off));
        let begin = UiAction::NewConversation {
            chat_id: String::from(LOCAL_CHAT),
            idea: None,
            forget: false,
        };
        let done = ops.handle(&owner, &begin, &mut Replies::default());
        assert_eq!(done.1, ApiOutcome::Served);
        assert!(!is_traced(world.config));
    });
}

/// Starts a new conversation in the chat `id`.
fn begins_anew(world: &World<'_>, id: &str) {
    let hub = world.sides.get(id).unwrap().hub;
    let before = hub.conversation();
    let begun = world.does(&UiAction::NewConversation {
        chat_id: id.to_owned(),
        idea: None,
        forget: false,
    });
    assert!(matches!(begun, UiActionResult::ConversationStarted { .. }));
    assert_ne!(hub.conversation(), before);
}

/// *Stop*, *Keep going* and *New conversation* in a side chat are for that chat
/// alone (WO-078): in the main chat and in another, the run goes on, what waits
/// still waits, the conversation and the traces are as they were, and what may
/// be gone on with there still may.
#[test]
fn stopping_and_going_on_in_a_side_chat_leave_the_others_be() {
    world_set("ops-stop", tracing, |world| {
        let (one, two) = (world.open("One"), world.open("Two"));
        let hub_of = |id: &str| world.sides.get(id).unwrap().hub;
        let hubs = [hub_of(&one), world.hub.clone(), hub_of(&two)];
        let cells = [
            "run-000000000000000007842001",
            "run-000000000000000007842002",
            "run-000000000000000007842003",
        ];
        let hits: [HeldHit; 3] = std::array::from_fn(|_| HeldHit::default());
        let _runs: Vec<Stoppable> = std::iter::zip(cells, &hits)
            .map(|(cell, hit)| Stoppable::new(cell, hit))
            .collect();
        for (cell, hub) in std::iter::zip(cells, &hubs) {
            crate::follow_ups::began(cell, hub, 0);
        }
        let kept = Conversation {
            earlier: vec![String::from("Before.")],
            exchanges: Vec::new(),
        };
        for (id, side) in [(&*one, Some(&one)), (LOCAL_CHAT, None), (&*two, Some(&two))] {
            let store = ConversationStore::of(world.config, world.key).unwrap();
            let store = store.in_chat(side.cloned());
            assert!(store.keep_if(|| true, &kept, None, None, None).unwrap());
            world.sends(id, "It waits.");
        }
        traced(world.config, world.key, &two);
        let traces = TraceStore::of(world.config, world.key).unwrap();
        let [_, main, other] = &hubs;
        let others = || {
            let dir = std::fs::read_dir(&world.config.scheduler.conversation).unwrap();
            let files: BTreeMap<_, _> = dir
                .map(|file| file.unwrap())
                .filter(|file| !file.file_name().to_str().unwrap().contains(&one))
                .map(|file| (file.file_name(), std::fs::read(file.path()).unwrap()))
                .collect();
            let open = [main.conversation(), other.conversation()];
            let waiting = [main.waiting(), other.waiting()];
            (files, names(&traces), open, waiting)
        };
        let before = others();
        assert_eq!(before.3, [["It waits."], ["It waits."]]);
        let stop = UiAction::StopRun {
            chat_id: one.clone(),
        };
        let [mine, of_main, of_other] = &hits;
        let stopped = UiActionResult::RunStopped {
            chat_id: one.clone(),
        };
        assert_eq!(world.does(&stop), stopped);
        assert!(mine.stopped(), "the run of the chat it's pressed in stops");
        let [cell, elsewhere @ ..] = cells;
        let _ = crate::follow_ups::ended(cell);
        let nothing = UiActionResult::NothingToStop {
            chat_id: one.clone(),
        };
        assert_eq!(world.does(&stop), nothing);
        assert!(!of_main.over() && !of_other.over(), "the others' go on");
        assert_eq!(others(), before);
        for hub in &hubs {
            hub.may_keep_going(0, true);
        }
        let go_on = UiAction::KeepGoing {
            chat_id: one.clone(),
        };
        let sent = world.does(&go_on);
        assert!(
            matches!(sent, UiActionResult::MessageAccepted { .. }),
            "{sent:?}"
        );
        let going = String::from(crate::chat_run::KEEP_GOING_TEXT);
        let waiting = hubs.each_ref().map(LocalHub::waiting);
        let [here, ..] = &waiting;
        assert_eq!(*here, ["It waits.", &*going]);
        assert_eq!(others(), before);
        let may = hubs.each_ref().map(LocalHub::keeps_going);
        assert_eq!(may, [false, true, true]);
        let mut said = world.said();
        said.retain(|(_, _, text)| *text == going);
        assert_eq!(said, [(one.clone(), ChatAuthor::User, going)]);
        let no_more = UiActionResult::NothingToContinue {
            chat_id: one.clone(),
        };
        assert_eq!(world.does(&go_on), no_more);
        begins_anew(world, &one);
        assert_eq!(others(), before, "nor does a new conversation touch them");
        assert!(!of_main.over() && !of_other.over(), "the others' go on");
        for cell in elsewhere {
            let _ = crate::follow_ups::ended(cell);
        }
    });
}

/// A daily schedule `id`, which posts in the main chat.
fn daily(id: &str) -> Schedule {
    hatchling_scheduler::validate(
        id.to_owned(),
        ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        },
        String::from("Look at the news."),
        vec![posts()],
        String::from("local"),
        &std::iter::once(posts()).collect(),
        Timestamp::now(),
    )
    .unwrap()
}

/// A script asked for in a side chat (WO-079): its card says that it answers
/// there, right under when it runs and above its text, and its
/// schedule keeps which chat asked. One asked for in the main chat says
/// neither.
#[test]
fn a_script_keeps_the_chat_it_was_asked_in() {
    world("ops-script", |world| {
        let id = world.open("Taxes");
        let script = |path: &str| {
            let text = b"print('dry')\n".to_vec();
            crate::approved_script::ProposedScript::read(path, text).unwrap()
        };
        let (mine, theirs) = (script("/workspace/a.py"), script("/workspace/b.py"));
        let when = daily("sch-when").when;
        let asks = |script, task: &str| {
            let ask = crate::approval_board::ScriptAsk {
                script,
                when: &when,
                words: "every day at 9:00",
                name: "Rain check",
                before: None,
                reads: None,
                replaced: &[],
            };
            let asked = board(world.config).propose_script(&ask, task, now());
            asked.unwrap().id
        };
        let of_side = board(world.config).of_chat("side-task", &id);
        let asked = [asks(&mine, "side-task"), asks(&theirs, "main-task")];
        drop(of_side);
        let labels = |card: &ConfirmationRequest| -> Vec<String> {
            let labels = card.fields.iter().map(|field| field.label.clone());
            labels.take(3).collect()
        };
        let shown: Vec<_> = world
            .cards()
            .iter()
            .map(|card| (card.chat_id.clone().unwrap(), labels(card)))
            .collect();
        let rest = ["What it may do", "What can't be promised"];
        let side = ["When", "Where it answers", "What it may do"];
        assert_eq!(
            shown,
            [
                (id.clone(), side.map(String::from).to_vec()),
                (
                    String::from(LOCAL_CHAT),
                    std::iter::once("When")
                        .chain(rest)
                        .map(String::from)
                        .collect()
                ),
            ]
        );
        for asked in &asked {
            world.approves(asked);
            assert!(world.works().unwrap().starts_with("Scheduled: "));
        }
        world.delete(&id);
        world.sides.finish(&id);
        let mut kept: Vec<_> = world
            .schedules()
            .into_iter()
            .map(|schedule| {
                let asked = schedule
                    .asked_in
                    .map(|asked| (asked.back.unwrap().was, asked.deleted));
                (schedule.script.unwrap().path, asked)
            })
            .collect();
        kept.sort();
        let named = Some((id, Some(String::from("Taxes"))));
        assert_eq!(
            kept,
            [
                (String::from("/workspace/a.py"), named),
                (String::from("/workspace/b.py"), None),
            ]
        );
    });
}

/// A schedule the owner approved is never there without the chat it was asked
/// in, whichever of its writes fails: so one deleted right then is named.
#[test]
fn an_approved_schedule_is_kept_with_its_chat_in_one_write() {
    use hatchling_vault::fault::{Step, fail_nth};
    world("ops-schedule-write", |world| {
        let id = world.open("Taxes");
        let daily = ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        };
        for write in 0..5 {
            fail_nth(Step::TempWrite, write);
            let _made = crate::schedule_proposals::create(
                (world.config, world.key),
                &daily,
                "Look at the news.",
                &[posts()],
                Some(crate::schedule_ops::SideAsk {
                    chat: &id,
                    apart: true,
                    back: None,
                }),
                Timestamp::now(),
            );
        }
        fail_nth(Step::TempWrite, usize::MAX);
        let kept = world.schedules();
        assert!(kept.len() >= 3, "those whose writes went ahead");
        assert!(
            kept.iter().all(|schedule| schedule
                .asked_in
                .as_ref()
                .is_some_and(|asked| asked.chat_id == id)),
            "a schedule is there without its chat"
        );
    });
}

/// What was scheduled in a chat goes on once it's deleted, and its answers
/// say which chat that was, by its last name. No other schedule's do, and
/// one that's kept whole otherwise is as it was.
#[test]
fn a_schedule_of_a_deleted_chat_says_which_it_was() {
    world("ops-schedule", |world| {
        let (gone, stays) = (world.open("Old name"), world.open("Stays"));
        let store = SealedScheduleStore::new(&world.config.scheduler.root, world.key);
        for (id, chat) in [
            ("sch-a", Some(&gone)),
            ("sch-b", Some(&stays)),
            ("sch-c", None),
        ] {
            assert!(store.insert(&daily(id)).unwrap());
            if let Some(chat) = chat {
                store.keep_asked_in(id, chat).unwrap();
            }
        }
        let before = world.schedules();
        world.chats(SideChatOp::Rename {
            chat_id: gone.clone(),
            title: String::from("Taxes"),
        });
        world.delete(&gone);
        world.sides.finish(&gone);
        let answers: Vec<String> = world
            .schedules()
            .iter()
            .map(|schedule| {
                let asked = schedule.asked_in.as_ref();
                asked.map_or_else(|| String::from("Done."), |asked| asked.told("Done."))
            })
            .collect();
        let named = "Asked in a chat you deleted, \u{201c}Taxes\u{201d}.\n\nDone.";
        assert_eq!(answers, [named, "Done.", "Done."]);
        let mut after = world.schedules();
        for schedule in &mut after {
            if let Some(asked) = &mut schedule.asked_in {
                asked.deleted = None;
                if let Some(back) = asked.back.take() {
                    assert_ne!(asked.chat_id, back.was, "its id is its own");
                    asked.chat_id = back.was;
                }
            }
        }
        assert_eq!(after, before);
    });
}

/// The list says which schedules answer in each side chat (#1494), so the owner
/// is shown them before one is deleted: its script's name, or the start of its
/// task, unless they weren't shown that. Those they chose go with it. Which
/// there are isn't said once they can't be read, and then none is cancelled.
#[test]
fn the_list_says_which_schedules_answer_in_each_chat() {
    world("side-answers", |world| {
        let [taxes, trip] = ["Taxes", "Trip"].map(|title| world.open(title));
        let store = SealedScheduleStore::new(&world.config.scheduler.root, world.key);
        let long = "\u{e9}".repeat(200);
        for (id, task, chat, task_shown) in [
            ("sch-a", "Call", Some(&taxes), true),
            ("sch-b", "sorrel", Some(&taxes), false),
            ("sch-c", &long, Some(&trip), true),
            ("sch-d", "Main", None, true),
        ] {
            let mut one = daily(id);
            task.clone_into(&mut one.task);
            one.task_shown = task_shown;
            assert!(store.insert(&one).unwrap());
            if let Some(chat) = chat {
                store.keep_asked_in(id, chat).unwrap();
            }
        }
        let when = daily("sch-a").when;
        let its = |id: &str, called: Option<String>| ChatSchedule {
            id: id.to_owned(),
            called,
            when: when.clone(),
        };
        let listed = |world: &World<'_>| {
            let SideChatResult::Listed { chats } = world.chats(SideChatOp::List) else {
                unreachable!("they aren't listed")
            };
            let of = chats.into_iter().map(|chat| (chat.chat_id, chat.schedules));
            of.collect::<Vec<_>>()
        };
        let of_taxes = vec![its("sch-a", Some(String::from("Call"))), its("sch-b", None)];
        let of_trip = vec![its("sch-c", Some("\u{e9}".repeat(80)))];
        let trips = (trip.clone(), Some(of_trip));
        let both = [(taxes.clone(), Some(of_taxes)), trips.clone()];
        assert_eq!(listed(world), both);

        let delete = |chat_id: &str, cancel: &[&str]| SideChatOp::Delete {
            chat_id: chat_id.to_owned(),
            cancel: cancel.iter().map(|id| String::from(*id)).collect(),
        };
        let index = world.config.scheduler.root.join("schedule-index");
        let was = std::fs::read(&index).unwrap();
        std::fs::write(&index, b"unread").unwrap();
        assert_eq!(listed(world), [(taxes.clone(), None), (trip, None)]);
        let (reason, _) = world.why_not(delete(&taxes, &["sch-a"]));
        assert_eq!(reason, SideChatRefusal::Failed);
        std::fs::write(&index, was).unwrap();
        assert_eq!(listed(world), both, "nothing changed");

        // A schedule that isn't this chat's isn't cancelled with it.
        let gone = world.chats(delete(&taxes, &["sch-a", "sch-c", "sch-d"]));
        assert_eq!(gone, SideChatResult::Deleted { chat_id: taxes });
        assert_eq!(listed(world), [trips]);
        let left: Vec<_> = world.schedules().into_iter().map(|it| it.id).collect();
        assert_eq!(left, ["sch-b", "sch-c", "sch-d"]);
    });
}

/// One the owner cancelled with its chat that couldn't be removed yet: they're
/// told, and the next start removes it, before it can bring the chat back.
#[test]
fn a_schedule_that_couldnt_be_cancelled_is_told_and_goes_at_the_next_start() {
    world("side-uncancelled", |world| {
        let taxes = world.open("Taxes");
        let store = SealedScheduleStore::new(&world.config.scheduler.root, world.key);
        for id in ["sch-a", "sch-b"] {
            assert!(store.insert(&daily(id)).unwrap());
            store.keep_asked_in(id, &taxes).unwrap();
        }
        // The list is written, and nothing after it.
        fail_from(Step::TempWrite, 1, usize::MAX);
        let cancel = vec![String::from("sch-a")];
        world.chats(SideChatOp::Delete {
            chat_id: taxes.clone(),
            cancel,
        });
        assert!(fail_no_more(), "nothing failed");
        // Of all that goes with it, only the cancelling fails: its line stays
        // for that alone.
        fail_from(Step::TempWrite, 0, 1);
        world.sides.finish(&taxes);
        assert!(fail_no_more(), "nothing failed");
        assert_eq!(world.schedules().len(), 2);
        let told: Vec<_> = world.said().into_iter().map(|(.., text)| text).collect();
        let stays =
            "A schedule you cancelled with it couldn't be removed yet, so it may still run.";
        assert!(told.iter().any(|text| text.contains(stays)), "{told:?}");
        let next = SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!(next.list().unwrap(), []);
        let [kept]: [_; 1] = world.schedules().try_into().unwrap();
        let asked = kept.asked_in.unwrap();
        assert_eq!(
            (&*kept.id, asked.deleted.as_deref()),
            ("sch-b", Some("Taxes"))
        );
    });
}

/// The owner is told that what's to be answered in the chat they deleted comes
/// in the main one for now, when the schedules can't be read as it goes: not
/// that they cancelled any. The next start does the rest, and says no more.
#[test]
fn that_a_schedule_couldnt_be_told_is_told() {
    world("side-untold", |world| {
        let taxes = world.open("Taxes");
        let store = SealedScheduleStore::new(&world.config.scheduler.root, world.key);
        assert!(store.insert(&daily("sch-a")).unwrap());
        store.keep_asked_in("sch-a", &taxes).unwrap();
        let index = world.config.scheduler.root.join("schedule-index");
        let was = std::fs::read(&index).unwrap();
        std::fs::write(&index, b"unread").unwrap();
        world.delete(&taxes);
        world.sides.finish(&taxes);
        std::fs::write(&index, was).unwrap();
        let told: Vec<_> = world.said().into_iter().map(|(.., text)| text).collect();
        assert_eq!(
            told,
            [
                "The chat you deleted isn't all gone: its name may still be on this computer. \
              Your schedules couldn't be read or changed, so any you kept from it answer in \
              the main chat for now. Hatchling tries again when it next starts, and its log \
              says why."
            ]
        );
        let _next = SideChats::at_start(world.config, world.key, world.hub);
        let asked = world.schedules().pop().unwrap().asked_in.unwrap();
        assert_eq!(asked.deleted.as_deref(), Some("Taxes"));
        assert_eq!(asked.back.unwrap().was, taxes);
        assert_eq!(world.said().len(), 1);
    });
}

impl World<'_> {
    /// Has a run of something that the side chat `chat` had done later ask to
    /// schedule `what`: its card's id, and what that says of where it's from.
    fn asks_later(&self, chat: &str, what: &str) -> (String, String) {
        let mut config = self.config.clone();
        config.scheduler.asked_in = Some(chat.to_owned());
        let task = format!("later {what}");
        let asks = crate::serve::asks_from(&config, &task).0;
        let _put = crate::schedule_proposals::propose(
            (&config, self.key),
            (&task, None),
            "every",
            "15m",
            what,
        );
        drop(asks);
        let card = self.cards().pop().unwrap();
        let mut fields = card.fields.into_iter();
        let from = fields.find(|field| field.label == "Where it's from");
        (card.confirmation_id, from.unwrap().value)
    }

    /// Has the owner say yes to the card `id`, which asks to schedule `what`:
    /// what its schedule says of the chat it was asked for in.
    fn schedules_it(&self, id: &str, what: &str) -> AskedIn {
        self.approves(id);
        let told = self.works().unwrap();
        assert!(told.starts_with("Scheduled: "), "{told}");
        let mut all = self.schedules().into_iter();
        let made = all.find(|it| it.task == what).unwrap();
        made.asked_in.unwrap()
    }

    /// Has a schedule `asked` in a chat answer: which chat that's said in, and
    /// what's said there.
    fn answers(&self, asked: &AskedIn, text: &str) -> (String, String) {
        let chats = HubDelivery::new(Some(self.hub)).beside(Some(self.sides));
        let said = chats.deliver_scheduled("local", text, None, Some(asked));
        assert_eq!(said, Ok(true));
        let (chat, _, said) = self.said().pop().unwrap();
        (chat, said)
    }

    /// Has the schedule `id`, of no chat, in the store of them.
    fn keeps(&self, id: &str) -> SealedScheduleStore<'_> {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.key);
        assert!(store.insert(&daily(id)).unwrap());
        store
    }

    /// A chat called "Taxes", kept separate, with the schedule "sch-a" of its,
    /// deleted while a run of that goes on: the id it had. Its schedule goes
    /// with it if `cancelled`.
    fn deletes_taxes(&self, cancelled: bool) -> String {
        let taxes = self.open("Taxes");
        let store = self.keeps("sch-a");
        store.keep_asked_in("sch-a", &taxes).unwrap();
        self.sides
            .set_memory(&taxes, ChatMemory::Separate, &[])
            .unwrap();
        let cancel = cancelled.then(|| String::from("sch-a"));
        let cancel: Vec<String> = cancel.into_iter().collect();
        self.sides.remove(&taxes, &cancel).unwrap();
        self.sides.finish(&taxes);
        taxes
    }

    /// The one schedule that brings the chat back answers a last time.
    fn answers_a_last_time(&self) -> (String, String) {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.key);
        let asked = self.schedules().pop().unwrap().asked_in.unwrap();
        let said = self.answers(&asked, "The last one.");
        assert!(store.cancel("sch-a", Creator::Owner).unwrap());
        said
    }
}

/// What a deleted chat's run asks to schedule brings that chat back, as its
/// card says, also once the schedule whose run it was is done: the chat it came
/// back as, or, when that was deleted since, once more as that was, under an id
/// of its own.
#[test]
fn what_a_deleted_chats_run_asks_for_brings_it_back() {
    for is_deleted_again in [false, true] {
        world(&format!("ops-later-back-{is_deleted_again}"), |world| {
            let old = world.deletes_taxes(false);
            let (card, from) = world.asks_later(&old, "Look again.");
            assert!(from.contains("comes back for its answer"), "{from}");
            let (back, _) = world.answers_a_last_time();
            assert_ne!(back, LOCAL_CHAT);
            if is_deleted_again {
                world.sides.rename(&back, "Tax").unwrap();
                world.delete(&back);
                world.sides.finish(&back);
            }
            let asked = world.schedules_it(&card, "Look again.");
            let (now, said) = world.answers(&asked, "It's the 9th.");
            assert_eq!(said, "It's the 9th.");
            assert_eq!(now == back, !is_deleted_again);
            // Why it's there is said once, at the first answer in it.
            let said = world.said().into_iter();
            let why = said.filter(|(chat, _, text)| *chat == now && text == CAME_BACK);
            assert_eq!(why.count(), 1);
            assert!(![LOCAL_CHAT, &old].contains(&&*now), "{now}");
            let chats = world.sides.list().unwrap().into_iter();
            let chats: Vec<_> = chats.map(|chat| (chat.id, chat.title)).collect();
            let title = if is_deleted_again { "Tax" } else { "Taxes" };
            assert_eq!(chats, [(now, String::from(title))]);
            let memory = world.sides.list().unwrap().pop().unwrap().memory;
            assert_eq!(memory, ChatMemory::Separate);
        });
    }
}

/// So it does when there was no room for the chat as the schedule whose run
/// asked was done: once there is, it's back. The card says that it needs room.
#[test]
fn what_a_deleted_chats_run_asks_for_waits_for_room() {
    world("ops-later-full", |world| {
        let old = world.deletes_taxes(false);
        let other = world.open("Other");
        for _ in 1..MOST {
            world.open("Another");
        }
        let (card, from) = world.asks_later(&old, "Look again.");
        assert!(from.contains("room"), "{from}");
        assert_eq!(world.answers_a_last_time().0, LOCAL_CHAT);
        let asked = world.schedules_it(&card, "Look again.");
        assert_eq!(world.answers(&asked, "It's the 9th.").0, LOCAL_CHAT);
        world.delete(&other);
        world.sides.finish(&other);
        let (now, said) = world.answers(&asked, "It's the 10th.");
        assert_eq!(said, "It's the 10th.");
        assert_eq!(world.listed().pop(), Some((now, String::from("Taxes"))));
    });
}

/// Its owner cancelled all of a chat's schedules with it: what a run of one
/// that goes on asks for then is the main chat's to answer, and the card says
/// so. The chat stays away.
#[test]
fn a_chat_whose_schedules_were_all_cancelled_stays_away() {
    world("ops-later-none", |world| {
        let old = world.deletes_taxes(true);
        assert_eq!(world.schedules(), []);
        let (card, from) = world.asks_later(&old, "Look again.");
        assert!(from.ends_with("It answers in the main chat."), "{from}");
        let asked = world.schedules_it(&card, "Look again.");
        let (chat, said) = world.answers(&asked, "It's the 9th.");
        assert_eq!(chat, LOCAL_CHAT);
        assert_eq!(said, "Asked in a chat you deleted.\n\nIt's the 9th.");
        assert_eq!(world.listed(), []);
    });
}

/// The card says that nothing brings the chat back only when that's sure: not
/// while its schedules, or one of any chat, can't be read, nor when one that
/// was kept doesn't say how, or the chat isn't all removed. What another card
/// waits for brings it back too, and then this one does.
#[test]
fn a_card_says_nothing_brings_a_chat_back_only_when_thats_sure() {
    const SURE: &str = "From a side chat you deleted, by work you had scheduled there.";
    let says = |name: &str, setup: fn(&World<'_>, &str), is_going: bool| {
        world(&format!("ops-sure-{name}"), |world| {
            let old = world.deletes_taxes(true);
            // As when something of it couldn't be removed.
            board(world.config).chat_goes(&old, is_going);
            setup(world, &old);
            let (_, from) = world.asks_later(&old, "Look again.");
            assert_eq!(from, SURE, "{name}");
        });
    };
    says(
        "unread",
        |world, _| {
            let index = world.config.scheduler.root.join("schedule-index");
            std::fs::write(index, b"unread").unwrap();
        },
        false,
    );
    says(
        "damaged",
        |world, _| {
            let _store = world.keeps("sch-b");
            let record = world.config.scheduler.root.join("schedule-sch-b");
            std::fs::write(record, b"unread").unwrap();
        },
        false,
    );
    says(
        "untold",
        |world, old| {
            let store = world.keeps("sch-b");
            store.keep_asked_in("sch-b", old).unwrap();
        },
        false,
    );
    says("going", |_, _| {}, true);
    world("ops-sure-waits", |world| {
        let old = world.deletes_taxes(false);
        let (_, first) = world.asks_later(&old, "Look again.");
        // Of no chat, which says nothing of this one.
        let store = world.keeps("sch-b");
        assert!(store.cancel("sch-a", Creator::Owner).unwrap());
        let (_, second) = world.asks_later(&old, "And again.");
        assert_eq!(second, first);
        assert!(first.contains("comes back for its answer"), "{first}");
    });
}

/// So it is with a chat that couldn't all be removed: the next start still
/// tells its schedules how it comes back. Once it has, that's sure.
#[test]
fn a_card_says_no_more_than_is_sure_until_the_chat_is_all_removed() {
    world("ops-sure-left", |world| {
        let taxes = world.open("Taxes");
        let store = world.keeps("sch-a");
        store.keep_asked_in("sch-a", &taxes).unwrap();
        let index = world.config.scheduler.root.join("schedule-index");
        let was = std::fs::read(&index).unwrap();
        std::fs::write(&index, b"unread").unwrap();
        world.sides.remove(&taxes, &[]).unwrap();
        world.sides.finish(&taxes);
        std::fs::write(&index, was).unwrap();
        assert!(store.cancel("sch-a", Creator::Owner).unwrap());
        let (_, from) = world.asks_later(&taxes, "Look again.");
        assert!(from.ends_with("by work you had scheduled there."), "{from}");
        let _next = SideChats::at_start(world.config, world.key, world.hub);
        let (_, from) = world.asks_later(&taxes, "And again.");
        assert!(from.ends_with("It answers in the main chat."), "{from}");
    });
}

#[path = "said_sides_tests.rs"]
mod said_sides;

/// The owner picks what a separate chat may read (#1494), in the app: the
/// answer has the picks, and which chats lost this one. A pick that would make
/// a chain is refused with the name of the chat that's in the way.
#[test]
fn the_owner_picks_what_a_separate_chat_may_read() {
    world("ops-uses", |world| {
        let [taxes, shop] = ["Taxes", "Shop"].map(|title| world.open(title));
        let set = |chat_id: &str, uses: &[&str]| {
            world.chats(SideChatOp::SetMemory {
                chat_id: chat_id.to_owned(),
                memory: ChatMemory::Separate,
                uses: uses.iter().map(|word| (*word).to_owned()).collect(),
            })
        };
        let picked = |result: SideChatResult| {
            let SideChatResult::MemorySet { chat, left } = result else {
                unreachable!("not set")
            };
            (chat.uses, chat.used_others, left)
        };
        let refused = |result: SideChatResult| {
            let SideChatResult::Refused { reason, said: why } = result else {
                unreachable!("not refused")
            };
            (reason, why)
        };
        let its = vec![taxes.clone()];
        assert_eq!(
            picked(set(&shop, &[&taxes])),
            (its.clone(), true, Vec::new())
        );
        // It shared until now: made separate, it leaves the one that used it.
        assert_eq!(
            picked(set(&taxes, &[])),
            (Vec::new(), false, vec![shop.clone()])
        );
        assert_eq!(picked(set(&shop, &[&taxes])).0, its);
        let (reason, why) = refused(set(&taxes, &["shared"]));
        assert_eq!(reason, SideChatRefusal::IsPicked);
        assert!(why.contains("“Shop” uses this chat"));
        let trip = world.open("Trip");
        let (reason, why) = refused(set(&trip, &[&shop]));
        assert_eq!(reason, SideChatRefusal::PickUsesOthers);
        assert!(why.contains("“Shop” uses other chats itself"));
        assert_eq!(refused(set(&trip, &["all"])).0, SideChatRefusal::NoSuchPick);
        let shares = world.chats(SideChatOp::SetMemory {
            chat_id: trip,
            memory: ChatMemory::Shared,
            uses: vec![String::from("shared")],
        });
        assert_eq!(refused(shares).0, SideChatRefusal::NotSeparate);
        let main = refused(set(LOCAL_CHAT, &["shared"])).0;
        assert_eq!(main, SideChatRefusal::MainChat);
        let SideChatResult::Listed { chats } = world.chats(SideChatOp::List) else {
            unreachable!("not listed")
        };
        let of = chats.into_iter().find(|chat| chat.chat_id == shop).unwrap();
        assert_eq!((of.uses, of.used_others), (its, true));
    });
}
