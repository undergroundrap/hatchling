//! The loop over all of the owner's chats (WO-078).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use hatchling_channel::{IngressEvent, OutputGate, SenderId};
use hatchling_vault::StoreKeys;

use super::*;
use crate::conversation_store::tests::kept_running as kept;
use crate::held_check::HeldHit;
use crate::run_launcher::Stoppable;

/// A run that answers with what it was asked, after `polls` polls.
#[derive(Debug)]
struct Echo {
    polls: u32,
    said: String,
    /// The cell it says it ran in: with none, it's taken to have read from
    /// outside.
    cell: Option<String>,
    going: Rc<Cell<usize>>,
}

impl Run for Echo {
    fn poll(&mut self) -> Option<Result<String, String>> {
        if self.polls > 0 {
            self.polls -= 1;
            return None;
        }
        self.going.set(self.going.get() - 1);
        Some(Ok(format!("you said {}", self.said)))
    }

    fn cell_id(&self) -> Option<String> {
        self.cell.clone()
    }
}

/// Starts an [`Echo`] for each request, and keeps the request.
struct Echoes {
    polls: Cell<u32>,
    /// What each run's cell is named after: none for runs without one.
    cells: Cell<Option<u64>>,
    asked: RefCell<Vec<RunRequest>>,
    going: Rc<Cell<usize>>,
}

impl Echoes {
    /// Runs whose cells are numbered from `first`, a number no other test
    /// here uses: the runs in flight are the process's.
    fn from(first: u64) -> Self {
        Self {
            polls: Cell::new(0),
            cells: Cell::new(Some(first)),
            asked: RefCell::default(),
            going: Rc::default(),
        }
    }

    fn cell(number: u64) -> String {
        format!("run-{number:024x}")
    }

    /// The task and the chat of each run asked for since this was last
    /// called.
    fn asked(&self) -> Vec<RunRequest> {
        std::mem::take(&mut self.asked.borrow_mut())
    }
}

impl Launcher for Echoes {
    type Run = Echo;

    fn launch(&self, request: RunRequest) -> Result<Echo, String> {
        self.going.set(self.going.get() + 1);
        assert_eq!(self.going.get(), 1, "two chat runs at once");
        let said = request.task.clone();
        self.asked.borrow_mut().push(request);
        let cell = self.cells.get();
        self.cells.set(cell.map(|number| number + 1));
        Ok(Echo {
            polls: self.polls.get(),
            said,
            cell: cell.map(Self::cell),
            going: Rc::clone(&self.going),
        })
    }
}

type Kept<'k> = Served<Echo, Option<SealedConversation<'k>>>;

/// The owner's chats, as a broker that just started holds them.
struct Broker<'k> {
    config: &'k crate::Config,
    key: &'k StoreKeys,
    main: LocalHub,
    sides: SideChats<'k>,
    chats: Vec<Kept<'k>>,
    shown: Shown,
}

/// What was shown, and in which chat: the main one's id is empty.
type Shown = Arc<Mutex<Vec<(String, String)>>>;

/// Has what's delivered in `hub` noted in `shown`, as `id`'s.
fn show(hub: &LocalHub, id: &str, shown: &Shown) {
    let (id, shown) = (id.to_owned(), Arc::clone(shown));
    hub.set_fallback(Box::new(move |cleared| {
        let text = cleared.message().text.clone();
        shown.lock().unwrap().push((id.clone(), text));
        Ok(())
    }));
}

impl<'k> Broker<'k> {
    fn started(config: &'k crate::Config, key: &'k StoreKeys) -> Self {
        let main = LocalHub::new(OutputGate::disabled());
        let sides = SideChats::at_start(config, key, &main);
        let start = AtStart::read(&ConversationStore::of(config, key).unwrap(), config);
        let grants = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let first = served((config, key), None, &main, 0, Some(&start), grants);
        let shown = Shown::default();
        show(&main, "", &shown);
        for side in sides.all() {
            show(&side.hub, &side.id, &shown);
        }
        Self {
            config,
            key,
            main,
            sides,
            chats: vec![first],
            shown,
        }
    }

    fn open(&self, title: &str) -> Side {
        let side = self.sides.open(title).unwrap();
        show(&side.hub, &side.id, &self.shown);
        side
    }

    /// One turn of the loop, as [`chat_forever`] takes it.
    fn turn(&mut self, echoes: &Echoes) -> Step {
        let (config, key) = (self.config, self.key);
        follow(&mut self.chats, &self.sides, |side| {
            let start = Some(&*side.start);
            served(
                (config, key),
                Some(&side.id),
                &side.hub,
                0,
                start,
                Vec::new(),
            )
        });
        turn_all(&mut self.chats, config, echoes, Timestamp::now())
    }

    /// Turns until nothing is left to do.
    fn settle(&mut self, echoes: &Echoes) {
        for _ in 0..100 {
            if self.turn(echoes) == Step::Idle {
                return;
            }
        }
        unreachable!("the chats never came to rest");
    }

    fn chat(&self, side: Option<&str>) -> &Chat<Echo, Option<SealedConversation<'k>>> {
        let found = self.chats.iter().find(|it| it.side.as_deref() == side);
        &found.unwrap().chat
    }

    fn shown(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.shown.lock().unwrap())
    }

    fn store(&self, side: Option<&str>) -> ConversationStore<'k> {
        ConversationStore::of(self.config, self.key)
            .unwrap()
            .in_chat(side.map(str::to_owned))
    }
}

fn sends(hub: &LocalHub, text: &str) {
    let message = Message {
        sender: SenderId(String::from("api")),
        channel: ChannelId::local(),
        text: text.to_owned(),
    };
    assert_eq!(hub.inject(message), IngressEvent::Queued);
}

/// Everything `request` was given that was said or done before.
fn given(request: &RunRequest) -> String {
    format!(
        "{:?} {:?} {:?} {}",
        request.history, request.earlier, request.records, request.task
    )
}

/// A run is given nothing said in another chat, in its own chat's words
/// alone, and it's told which chat it answers: in each of three chats, and
/// again after a restart.
#[test]
fn a_run_is_given_only_its_own_chats_words() {
    let (config, _scratch, key) = kept("sides-words");
    let echoes = Echoes::from(0x0078_1000);
    let marks = ["mark-main", "mark-one", "mark-two"];
    let ids = {
        let mut broker = Broker::started(&config, &key);
        let (one, two) = (broker.open("one"), broker.open("two"));
        for (hub, mark) in [&broker.main.clone(), &one.hub, &two.hub]
            .into_iter()
            .zip(marks)
        {
            sends(hub, mark);
        }
        broker.settle(&echoes);
        echoes.asked();
        [None, Some(one.id), Some(two.id)]
    };
    let mut broker = Broker::started(&config, &key);
    broker.turn(&echoes);
    for (id, mark) in ids.iter().zip(marks) {
        let side = broker.sides.all().into_iter();
        let hub = id.as_ref().map_or_else(
            || broker.main.clone(),
            |id| side.clone().find(|side| side.id == *id).unwrap().hub,
        );
        sends(&hub, "what did I just ask?");
        broker.settle(&echoes);
        let [asked]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
        assert_eq!(asked.side, *id);
        assert_eq!(asked.channel, "local");
        for other in marks {
            assert_eq!(given(&asked).contains(other), other == mark, "{other}");
        }
    }
}

/// With several chats there's one run at a time, the message sent first is
/// answered first, whichever chat it's in, and each answer is shown in its
/// own chat.
#[test]
fn one_run_at_a_time_in_the_order_they_were_sent() {
    let (config, _scratch, key) = kept("sides-order");
    let echoes = Echoes::from(0x0078_2000);
    let mut broker = Broker::started(&config, &key);
    let (one, two) = (broker.open("one"), broker.open("two"));
    let main = broker.main.clone();
    echoes.polls.set(2);
    sends(&two.hub, "first");
    sends(&main, "second");
    sends(&one.hub, "third");
    sends(&two.hub, "fourth");
    assert_eq!(broker.turn(&echoes), Step::Started);
    assert_eq!(broker.turn(&echoes), Step::Running);
    assert_eq!(echoes.asked().len(), 1);
    assert_eq!(main.queued(), 1, "it waits for the run in another chat");
    broker.settle(&echoes);
    let said: Vec<(String, String)> = [
        (two.id.as_str(), "you said first"),
        ("", "you said second"),
        (one.id.as_str(), "you said third"),
        (two.id.as_str(), "you said fourth"),
    ]
    .map(|(id, text)| (id.to_owned(), text.to_owned()))
    .to_vec();
    assert_eq!(broker.shown(), said);
}

/// What the owner sends while a run works joins it from its own chat alone,
/// and *Stop* and the background's wait each know whose run it is.
#[test]
fn a_run_is_joined_only_from_its_own_chat() {
    let (config, _scratch, key) = kept("sides-join");
    let echoes = Echoes::from(0x0078_3000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    echoes.polls.set(1);
    sends(&side.hub, "ask");
    broker.turn(&echoes);
    let cell = Echoes::cell(0x0078_3000);
    sends(&broker.main, "in main");
    sends(&side.hub, "beside");
    assert_eq!(crate::follow_ups::more(&cell), ["beside"]);
    assert!(crate::follow_ups::in_flight_for(&broker.main), "any chat's");
    let elsewhere = LocalHub::new(OutputGate::disabled());
    assert!(!crate::follow_ups::in_flight_for(&elsewhere));
    broker.settle(&echoes);
    assert!(!crate::follow_ups::in_flight_for(&broker.main));
    let kept = broker.store(Some(&side.id)).resume().unwrap();
    assert_eq!(kept.exchanges.first().unwrap().user, "ask\n\nbeside");
    let kept = broker.store(None).resume().unwrap();
    assert_eq!(kept.exchanges.first().unwrap().user, "in main");
}

/// A file is given in the main chat, whose runs alone are told of it: a side
/// chat's isn't, neither while one waits for the owner's word nor once they
/// gave it (#612).
#[test]
fn a_file_is_told_of_in_the_main_chat_alone() {
    let (config, _scratch, key) = kept("sides-files");
    let echoes = Echoes::from(0x0078_a000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    let tasks = |echoes: &Echoes| -> Vec<String> {
        let asked = echoes.asked();
        asked.into_iter().map(|request| request.task).collect()
    };
    broker
        .main
        .note(String::from("0001-a"), String::from("[a file]"));
    broker.main.hold_note(
        String::from("file-2"),
        String::from("0002-b"),
        String::from("[one held]"),
    );
    sends(&side.hub, "before");
    broker.settle(&echoes);
    assert!(broker.main.allow_note("file-2"));
    sends(&side.hub, "after");
    broker.settle(&echoes);
    assert_eq!(tasks(&echoes), ["before", "after"]);
    sends(&broker.main, "in main");
    broker.settle(&echoes);
    assert_eq!(tasks(&echoes), ["[a file]\n[one held]\n\nin main"]);
}

/// A chat that read from outside is tainted, and no other is, before and
/// after a restart.
#[test]
fn a_chats_taint_is_its_own() {
    let (config, _scratch, key) = kept("sides-taint");
    let echoes = Echoes::from(0x0078_4000);
    let (one, two) = {
        let mut broker = Broker::started(&config, &key);
        let (one, two) = (broker.open("one"), broker.open("two"));
        sends(&broker.main, "a");
        sends(&two.hub, "b");
        broker.settle(&echoes);
        // A run with no cell to tell by is taken to have read.
        echoes.cells.set(None);
        sends(&one.hub, "read this page");
        broker.settle(&echoes);
        assert!(broker.chat(Some(&one.id)).is_tainted());
        assert!(!broker.chat(None).is_tainted());
        assert!(!broker.chat(Some(&two.id)).is_tainted());
        (one.id, two.id)
    };
    let mut broker = Broker::started(&config, &key);
    broker.turn(&echoes);
    assert!(broker.chat(Some(&one)).is_tainted());
    assert!(!broker.chat(None).is_tainted());
    assert!(!broker.chat(Some(&two)).is_tainted());
}

/// A new conversation in one chat leaves the others' as they were.
#[test]
fn a_new_conversation_is_one_chats() {
    let (config, _scratch, key) = kept("sides-new");
    let echoes = Echoes::from(0x0078_5000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    sends(&broker.main, "in main");
    sends(&side.hub, "in one");
    broker.settle(&echoes);
    broker
        .store(Some(&side.id))
        .start_new(|| side.hub.new_conversation())
        .unwrap();
    broker.turn(&echoes);
    assert_eq!(broker.chat(Some(&side.id)).history(), []);
    assert_eq!(broker.chat(None).history().len(), 1);
    assert_eq!(broker.store(None).resume().unwrap().exchanges.len(), 1);
    assert_eq!(broker.main.conversation(), 0);
}

/// A run cut short is its own chat's at the next start, and what waited is
/// too: the next run there is given what it did, and no other chat's is.
#[test]
fn a_run_cut_short_is_its_own_chats() {
    let (config, _scratch, key) = kept("sides-cut");
    let echoes = Echoes::from(0x0078_6000);
    let id = {
        let mut broker = Broker::started(&config, &key);
        let side = broker.open("one");
        echoes.polls.set(50);
        sends(&side.hub, "cut short");
        sends(&side.hub, "waited");
        broker.turn(&echoes);
        side.id
    };
    echoes.going.set(0);
    let _ = crate::follow_ups::ended(&Echoes::cell(0x0078_6000));
    let mut broker = Broker::started(&config, &key);
    let [side]: [Side; 1] = broker.sides.all().try_into().unwrap();
    assert_eq!(side.id, id);
    let cut = side.start.interrupted.as_ref().unwrap();
    assert_eq!(cut.said, "cut short");
    assert!(side.start.stopped_now);
    assert_eq!(broker.store(None).interrupted().unwrap(), None);
    // Main's own note of what waited is written at each start, and names none.
    let of_main = broker.store(None).waited().unwrap();
    assert!(of_main.is_none_or(|waited| waited.said.is_empty()));
    let waited = broker.store(Some(&id)).waited().unwrap().unwrap();
    assert_eq!(waited.said, ["waited"]);
    echoes.polls.set(0);
    echoes.asked();
    sends(&broker.main, "in main");
    sends(&side.hub, "go on");
    broker.settle(&echoes);
    let [main, beside]: [RunRequest; 2] = echoes.asked().try_into().unwrap();
    assert!(main.records.is_empty());
    assert_eq!(beside.records.len(), 1, "what the run cut short did");
}

/// A chat removed with its run going: that run is stopped, also when it
/// could be only after, and what it says is shown nowhere and kept nowhere.
/// The chat goes once it ended, and the next message, in another chat, is
/// answered after.
#[test]
fn a_chat_removed_as_its_run_works_is_gone_with_it() {
    let (config, _scratch, key) = kept("sides-remove");
    let echoes = Echoes::from(0x0078_7000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    echoes.polls.set(2);
    sends(&side.hub, "a secret plan");
    assert_eq!(broker.turn(&echoes), Step::Started);
    sends(&broker.main, "in main");
    sends(&side.hub, "one that waits");
    let cell = Echoes::cell(0x0078_7000);
    let [at_once, after] = [HeldHit::default(), HeldHit::default()];
    let _run = Stoppable::new(&cell, &at_once);
    broker.sides.remove(&side.id).unwrap();
    assert!(at_once.stopped());
    // As one that was only starting then.
    let _run_after = Stoppable::new(&cell, &after);
    assert_eq!(broker.turn(&echoes), Step::Running);
    assert!(after.stopped());
    assert_eq!(broker.sides.all().len(), 1, "until its run ended");
    broker.settle(&echoes);
    assert_eq!(broker.sides.all().len(), 0);
    assert_eq!(broker.chats.len(), 1);
    let main = String::from("you said in main");
    assert_eq!(broker.shown(), [(String::new(), main)]);
    let left = std::fs::read_dir(&config.scheduler.conversation).unwrap();
    for file in left {
        let name = file.unwrap().file_name().into_string().unwrap();
        assert!(!name.contains(&side.id), "{name} is left");
    }
    assert_eq!(broker.store(None).side_chats().unwrap(), []);
}
