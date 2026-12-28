//! The loop over all of the owner's chats (WO-078).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use hatchling_channel::{IngressEvent, OutputGate, SenderId};
use hatchling_scheduler::Store as _;
use hatchling_vault::OpensStores;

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
    /// Whether a stop in its chat would have found it, as it was told that
    /// the chat knows it.
    known: Rc<Cell<Option<bool>>>,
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

    fn begun(&self) {
        let cell = self.cell.as_deref().unwrap();
        self.known
            .set(Some(crate::follow_ups::sent_in(cell).is_some()));
    }
}

/// Starts an [`Echo`] for each request, and keeps the request.
struct Echoes {
    polls: Cell<u32>,
    /// What each run's cell is named after: none for runs without one.
    cells: Cell<Option<u64>>,
    asked: RefCell<Vec<RunRequest>>,
    going: Rc<Cell<usize>>,
    known: Rc<Cell<Option<bool>>>,
    /// Whether several may go at once, as schedules' do.
    together: Cell<bool>,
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
            known: Rc::default(),
            together: Cell::new(false),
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
        let alone = self.going.get() == 1;
        assert!(alone || self.together.get(), "two chat runs at once");
        let said = request.task.clone();
        self.asked.borrow_mut().push(request);
        let cell = self.cells.get();
        self.cells.set(cell.map(|number| number + 1));
        Ok(Echo {
            polls: self.polls.get(),
            said,
            cell: cell.map(Self::cell),
            going: Rc::clone(&self.going),
            known: Rc::clone(&self.known),
        })
    }
}

type Kept<'k> = Served<Echo, Option<SealedConversation<'k>>>;

/// The owner's chats, as a broker that just started holds them.
struct Broker<'k> {
    config: &'k crate::Config,
    key: &'k dyn OpensStores,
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
    fn started(config: &'k crate::Config, key: &'k dyn OpensStores) -> Self {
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
        self.turn_at(echoes, Timestamp::now())
    }

    /// [`Self::turn`], at `now`.
    fn turn_at(&mut self, echoes: &Echoes, now: Timestamp) -> Step {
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
        turn_all(&mut self.chats, config, echoes, now)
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

    /// Where what was scheduled is answered.
    const fn answered_in(&self) -> crate::Chats<'_> {
        crate::Chats {
            main: Some(&self.main),
            sides: Some(&self.sides),
        }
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

/// A run is told that its chat knows it only once a stop there finds it
/// (WO-082): what changed until then stopped nothing, and it looks again.
#[test]
fn a_run_looks_again_only_once_a_stop_finds_it() {
    let (config, _scratch, key) = kept("sides-known");
    let echoes = Echoes::from(0x0078_c000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    for hub in [&side.hub, &broker.main.clone()] {
        sends(hub, "ask");
        assert_eq!(broker.turn(&echoes), Step::Started);
        assert_eq!(echoes.known.take(), Some(true));
        broker.settle(&echoes);
        assert_eq!(echoes.known.take(), None, "once");
    }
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

/// Each message is kept as sent in the chat it was sent in, though all chats
/// are served from the main one's configuration (WO-081).
#[test]
fn what_is_sent_in_a_side_chat_is_kept_as_sent_there() {
    let owner = crate::said::tests::Owner::new("sides");
    let mut broker = Broker::started(&owner.config, &owner.key);
    let taxes = broker.open("Taxes");
    sends(&taxes.hub, "The plumber comes at nine.");
    sends(&broker.main, "The hall is free.");
    broker.settle(&Echoes::from(0x1265_2000));
    let mut kept: Vec<_> = owner
        .kept()
        .into_iter()
        .map(|message| (message.text, message.chat))
        .collect();
    kept.sort();
    let of = |text: &str, chat: &str| (text.to_owned(), chat.to_owned());
    assert_eq!(
        kept,
        [
            of("The hall is free.", conversation_store::said::MAIN),
            of("The plumber comes at nine.", &taxes.id),
        ]
    );
}

/// That an answer couldn't be kept, and that they are again, is told in the
/// chat it's about, each in its own time (#1265): one chat's failure puts off
/// no other's hour, and a chat where nothing failed is told nothing.
#[test]
fn an_answer_that_cant_be_kept_is_told_of_in_its_own_chat() {
    use conversation_store::{KEPT_AGAIN, UNKEPT_ANSWER};
    use hatchling_vault::fault::{Step as At, fail_from, fail_no_more};
    const T0: i64 = 1_798_034_700;
    let (config, _scratch, key) = kept("sides-unkept");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let echoes = Echoes::from(0x1265_1000);
    let mut broker = Broker::started(&config, &key);
    let main = broker.main.clone();
    let [one, two] = ["one", "two"].map(|title| broker.open(title));
    let mut turns = |sent: &[&LocalHub], at: i64| {
        for hub in sent {
            sends(hub, "The hall is free.");
        }
        let now = Timestamp::from_second(T0 + at).unwrap();
        while broker.turn_at(&echoes, now) != Step::Idle {}
    };
    let in_one = |text: &str| (one.id.clone(), text.to_owned());
    let in_main = |text: &str| (String::from("local"), text.to_owned());
    turns(&[&main, &one.hub, &two.hub], 0);
    assert_eq!(said_where(&bus), []);
    fail_from(At::TempWrite, 0, usize::MAX);
    turns(&[&one.hub], 1);
    assert_eq!(said_where(&bus), [in_one(UNKEPT_ANSWER)]);
    turns(&[&main], 2);
    assert!(fail_no_more(), "nothing failed");
    let mut told = vec![in_one(UNKEPT_ANSWER), in_main(UNKEPT_ANSWER)];
    assert_eq!(said_where(&bus), told);
    // Each is kept again from its own next answer on.
    turns(&[&one.hub], 100);
    turns(&[&main], 2_000);
    turns(&[], 3_699);
    assert_eq!(said_where(&bus), told, "too soon");
    turns(&[], 3_700);
    told.push(in_one(KEPT_AGAIN));
    assert_eq!(said_where(&bus), told);
    fail_from(At::TempWrite, 0, usize::MAX);
    turns(&[&one.hub], 5_000);
    assert!(fail_no_more(), "nothing failed");
    told.push(in_one(UNKEPT_ANSWER));
    turns(&[], 5_599);
    assert_eq!(said_where(&bus), told, "too soon in the main chat");
    turns(&[], 5_600);
    told.push(in_main(KEPT_AGAIN));
    assert_eq!(said_where(&bus), told);
}

/// An answer in a side chat that isn't kept, as from where on its runs are
/// given it can't be noted, is told of there as any other is, and so is that
/// they're kept again.
#[test]
fn an_answer_whose_place_cant_be_noted_is_told_of_as_not_kept() {
    use conversation_store::{KEPT_AGAIN, UNKEPT_ANSWER};
    const T0: i64 = 1_798_034_700;
    let (config, _scratch, key) = kept("sides-unnoted");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let echoes = Echoes::from(0x1494_7000);
    let mut broker = Broker::started(&config, &key);
    let one = broker.open("one");
    let mut turns = |sent: &str, at: i64| {
        if !sent.is_empty() {
            sends(&one.hub, sent);
        }
        let now = Timestamp::from_second(T0 + at).unwrap();
        while broker.turn_at(&echoes, now) != Step::Idle {}
        let kept = broker.store(Some(&one.id)).resume().unwrap().exchanges;
        kept.len()
    };
    let told = |said: &[&str]| {
        let said = said.iter().map(|text| (one.id.clone(), (*text).to_owned()));
        said_where(&bus) == said.collect::<Vec<_>>()
    };
    assert_eq!(turns("The hall is free.", 0), 1);
    assert!(told(&[]));
    // A folder in its place: it's neither read nor written.
    let dir = std::fs::read_dir(&config.scheduler.conversation).unwrap();
    let mut noted = dir.map(|entry| entry.unwrap().path()).filter(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        name.ends_with("given-from")
    });
    let noted = noted.next().unwrap();
    let was = std::fs::read(&noted).unwrap();
    std::fs::remove_file(&noted).unwrap();
    std::fs::create_dir(&noted).unwrap();
    assert_eq!(turns("The car is a Fiat.", 1), 1, "it isn't kept");
    assert!(told(&[UNKEPT_ANSWER]));
    std::fs::remove_dir(&noted).unwrap();
    std::fs::write(&noted, was).unwrap();
    assert!(turns("The dentist is on Friday.", 2) > 1);
    turns("", 3_601);
    assert!(told(&[UNKEPT_ANSWER]), "too soon");
    turns("", 3_602);
    assert!(told(&[UNKEPT_ANSWER, KEPT_AGAIN]));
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
    broker.sides.remove(&side.id, &[]).unwrap();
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

/// What was said, done and told of in the owner's words while a chat was
/// separate is given to none of its runs that shares (WO-082): what waited is
/// answered as it was sent, apart, and what's sent after is given what's been
/// said since. It's so after a restart too, and the owner still has it all to
/// read, above a line that says where it begins.
#[test]
fn a_chat_that_shares_again_starts_afresh() {
    use hatchling_core::ui::ChatMemory::{Separate, Shared};
    use hatchling_scheduler::Past;
    let (config, _scratch, key) = kept("sides-afresh");
    let echoes = Echoes::from(0x0082_1000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("one");
    let set = |broker: &Broker<'_>, memory| {
        broker.sides.set_memory(&side.id, memory, &[]).unwrap();
    };
    let asks = |broker: &mut Broker<'_>, text: &str| {
        sends(&side.hub, text);
        broker.settle(&echoes);
        let [asked]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
        let held = [
            "mark-before",
            "mark-apart",
            "mark-waits",
            "mark-note",
            "mark-since",
        ]
        .map(|mark| given(&asked).contains(mark));
        (asked.past, held)
    };
    let (yes, no) = (true, false);
    assert_eq!(
        asks(&mut broker, "mark-before"),
        (Past::Shared, [yes, no, no, no, no])
    );
    set(&broker, Separate);
    // Separate, it's given what was said there while it shared.
    assert_eq!(
        asks(&mut broker, "mark-apart"),
        (Past::Apart, [yes, yes, no, no, no])
    );
    side.hub.note(String::from("n"), String::from("mark-note"));
    sends(&side.hub, "mark-waits");
    set(&broker, Shared);
    broker.settle(&echoes);
    let [waited]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
    assert_eq!(waited.past, Past::Apart);
    assert!(given(&waited).contains("mark-apart") && !given(&waited).contains("mark-note"));
    assert_eq!(asks(&mut broker, "go on"), (Past::Shared, [no; 5]));
    assert_eq!(
        asks(&mut broker, "mark-since"),
        (Past::Shared, [no, no, no, no, yes])
    );
    assert_eq!(
        asks(&mut broker, "go on"),
        (Past::Shared, [no, no, no, no, yes])
    );
    drop(broker);
    let mut broker = Broker::started(&config, &key);
    let bus = crate::api_stream::Bus::starting_at(1);
    let again = broker.sides.get(&side.id).unwrap();
    conversation_store::show_side(&bus, &again);
    let shown = said_on(&bus);
    let at = |text: &str| shown.iter().position(|said| said == text).unwrap();
    let (line, notice) = (
        at(conversation_store::AFRESH),
        at(conversation_store::NOT_GIVEN),
    );
    assert!(notice < at("mark-before") && at("mark-waits") < line);
    assert!(line < at("mark-since") && at("mark-since") > at("go on"));
    sends(&again.hub, "again");
    broker.settle(&echoes);
    let [asked]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
    let text = given(&asked);
    assert!(text.contains("mark-since") && !text.contains("mark-waits"));
    assert!(!text.contains("mark-apart") && !text.contains("mark-before"));
}

/// One word, written, answered, kept, asked for on a schedule and told of in
/// one chat, is looked for in all that every other kind of run is started with,
/// and in all that's shown in the other chats (WO-082). From a separate chat
/// it's found nowhere but there, its schedule's answer too (#1494). From the
/// others nothing's found in the separate one.
#[test]
fn a_word_of_a_separate_chat_is_given_to_nothing_outside_it() {
    use hatchling_core::ui::ChatMemory::Separate;
    let (mut config, scratch, _) = kept("sides-word");
    config.memory.root = scratch.0.join("memory");
    let key = crate::held_keys::published().unwrap();
    let echoes = Echoes::from(0x0082_2000);
    let mut broker = Broker::started(&config, key);
    let (apart, other) = (broker.open("Trip"), broker.open("Taxes"));
    broker.sides.set_memory(&apart.id, Separate, &[]).unwrap();
    let words = ["sorrel", "medlar", "rowan"];
    let chats = [Some(&apart), None, Some(&other)];
    let main = broker.main.clone();
    for (word, side) in words.into_iter().zip(chats) {
        let id = side.map(|side| side.id.clone());
        let mut own = config.clone();
        own.memory.own =
            id.clone()
                .filter(|id| *id == apart.id)
                .map(|chat| crate::config::OwnMemory {
                    conversation: config.scheduler.conversation.clone(),
                    chat,
                });
        let asked = crate::memory_proposal::Asked::about_owner(word);
        let proposal = crate::memory_proposal::check(&asked, 1_798_000_000).unwrap();
        let record = hatchling_memory::KeptRecord::owner_words(1_798_000_000);
        crate::memory_keep::keep_as(&own, &proposal, record, 1_798_000_000, None).unwrap();
        sends(
            side.map_or(&main, |side| &side.hub),
            &format!("My word is {word}."),
        );
        broker.settle(&echoes);
        let asked = id.as_deref().map(|id| (id, id == apart.id));
        fires_once(&broker, &echoes, &format!("Look up {word}."), asked);
    }
    echoes.asked();
    let shown = broker.shown();
    let mut sorrel = shown
        .iter()
        .filter(|(chat, text)| *chat != apart.id && text.contains("sorrel"));
    assert_eq!(sorrel.next(), None);
    let theirs = shown.iter().filter(|(chat, _)| *chat == apart.id);
    let answer = "you said Look up sorrel.";
    assert!(theirs.clone().any(|(_, text)| text == answer), "it's there");
    assert!(
        !theirs
            .into_iter()
            .any(|(_, text)| text.contains("medlar") || text.contains("rowan"))
    );
    let found = |asked: &RunRequest| {
        let given = started_with(&config, key, asked);
        words.map(|word| given.contains(word))
    };
    for (word, side) in words.into_iter().zip(chats) {
        sends(side.map_or(&main, |side| &side.hub), "And now?");
        broker.settle(&echoes);
        let [asked]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
        assert_eq!(
            found(&asked),
            words.map(|one| one == word),
            "its own chat's"
        );
        // What the same chat has done later, for the owner and on their pages.
        for page in [
            "local",
            crate::feed_page::FEED_PAGE,
            crate::suggestions::IDEAS_PAGE,
        ] {
            let later = RunRequest {
                chat: false,
                channel: page.to_owned(),
                task: String::from("And now?"),
                history: Vec::new(),
                schedules_said: Vec::new(),
                ..asked.clone()
            };
            assert_eq!(found(&later), [false; 3], "{page}");
        }
    }
    // Nor is the loop, over all there is to read.
    let read = broker.store(None).for_loop().unwrap();
    let read = format!("{read:?}");
    assert!(!read.contains("sorrel"));
}

/// #1507: a chat that keeps nothing says of nothing that it waits.
#[test]
fn a_chat_that_keeps_nothing_has_nothing_waiting() {
    use hatchling_core::ToolUse;
    for tool in [None, Some(ToolUse::MemoryWrite)] {
        assert!(!Keeps::still_asks(&(), tool), "nothing waits");
    }
}

/// Everything a run for `request` is started with, as its launch makes it.
fn started_with(config: &crate::Config, key: &dyn OpensStores, request: &RunRequest) -> String {
    let given = crate::chat_reach::Given::now(config, key, request);
    let (cell, scoped) = crate::run_launcher::launch_parts(config, request, given.reach());
    let socket = "/srv/hatchling/run-1/broker.sock".parse().unwrap();
    let cell = serde_json::to_string(&cell).unwrap();
    format!("{cell} {:?}", scoped("run-1", socket))
}

/// Keeps a daily schedule `id` for `task`, asked for in the chat `asked` says,
/// with whether that was kept separate then, if that was noted.
fn schedules(broker: &Broker<'_>, id: &str, task: &str, asked: Option<(&str, Option<bool>)>) {
    let store =
        crate::schedule_ops::SealedScheduleStore::new(&broker.config.scheduler.root, broker.key);
    let posts = ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    };
    let mut daily = hatchling_scheduler::validate(
        id.to_owned(),
        hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        },
        task.to_owned(),
        vec![posts.clone()],
        String::from("local"),
        &std::iter::once(posts).collect(),
        Timestamp::now(),
    )
    .unwrap();
    daily.asked_in = asked.map(|(chat, apart)| hatchling_scheduler::AskedIn {
        chat_id: chat.to_owned(),
        deleted: None,
        apart,
        back: None,
    });
    assert!(store.insert(&daily).unwrap());
}

/// Has the schedule `id` fire when it's next due, and answer.
fn fires(broker: &Broker<'_>, echoes: &Echoes, id: &str) {
    let (config, key) = (broker.config, broker.key);
    let store = crate::schedule_ops::SealedScheduleStore::new(&config.scheduler.root, key);
    let stored = store.load().unwrap();
    let it = stored.iter().find(|it| it.id == id).unwrap();
    let due = Timestamp::from_second(it.next_due).unwrap();
    let mut dispatcher = hatchling_scheduler::Dispatcher::default();
    for _ in 0..2 {
        let chats = broker.answered_in();
        crate::schedule_ops::dispatch_in(&mut dispatcher, config, key, chats, echoes, due).unwrap();
    }
}

/// Has a schedule for `task`, asked in `side` and whether that's kept separate,
/// fire once and answer.
fn fires_once(broker: &Broker<'_>, echoes: &Echoes, task: &str, side: Option<(&str, bool)>) {
    let id = format!("sch-{}", side.map_or("main", |(side, _)| side));
    schedules(
        broker,
        &id,
        task,
        side.map(|(side, apart)| (side, Some(apart))),
    );
    fires(broker, echoes, &id);
    let (config, key) = (broker.config, broker.key);
    let store = crate::schedule_ops::SealedScheduleStore::new(&config.scheduler.root, key);
    let owner = hatchling_scheduler::Creator::Owner;
    assert!(store.cancel(&id, owner).unwrap());
}

/// What's said in the chat on `bus`, in order.
fn said_on(bus: &crate::api_stream::Bus) -> Vec<String> {
    said_where(bus).into_iter().map(|(_, text)| text).collect()
}

/// The same, each with the chat it's said in, as the app is told them.
fn said_where(bus: &crate::api_stream::Bus) -> Vec<(String, String)> {
    let said = bus.after(None).into_iter().filter_map(|event| {
        if let hatchling_core::ui::UiEventBody::ChatMessage(message) = event.body {
            Some((message.chat_id, message.text))
        } else {
            None
        }
    });
    said.collect()
}

/// What the owner calls a side chat is given to no run (WO-078), which is told
/// its id alone: not to one of that chat's, not to the main chat's, not to a
/// schedule's that was asked for in it. Nor is it once the chat was deleted and
/// its name was said above that schedule's answer in the main chat, as there's
/// no room for it to come back (#1494), where the next run answers, also after
/// a restart.
#[test]
fn a_side_chats_title_is_given_to_no_run() {
    let (config, _scratch, key) = kept("sides-title");
    let echoes = Echoes::from(0x0078_8000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("Zanzibar");
    schedules(
        &broker,
        "sch-title",
        "Look at the news.",
        Some((&side.id, Some(false))),
    );
    sends(&side.hub, "in it");
    broker.settle(&echoes);
    fires(&broker, &echoes, "sch-title");
    broker.sides.rename(&side.id, "Zanzibar trip").unwrap();
    sends(&side.hub, "in it again");
    sends(&broker.main, "in main");
    broker.settle(&echoes);
    broker.shown();
    broker.sides.remove(&side.id, &[]).unwrap();
    broker.settle(&echoes);
    for _ in 0..conversation_store::side::MOST {
        broker.open("Other");
    }
    fires(&broker, &echoes, "sch-title");
    let answer = "Asked in a chat you deleted, \u{201c}Zanzibar trip\u{201d}. It can't come back, \
                  as you have 32 side chats, the most there can be.\n\nyou said Look at the news.";
    assert_eq!(broker.shown(), [(String::new(), String::from(answer))]);
    // The id it would come back under.
    let later = crate::schedule_ops::SealedScheduleStore::new(&config.scheduler.root, &key);
    let later = later.load().unwrap().pop().unwrap().asked_in;
    let later = later.map(|asked| asked.chat_id);
    sends(&broker.main, "what was that?");
    broker.settle(&echoes);
    drop(broker);
    let mut broker = Broker::started(&config, &key);
    sends(&broker.main, "and that?");
    broker.settle(&echoes);
    let asked = echoes.asked();
    let of: Vec<_> = asked.iter().map(|run| (run.chat, &run.side)).collect();
    let (its, mains) = (Some(side.id), None);
    assert_eq!(
        of,
        [
            (true, &its),
            (false, &its),
            (true, &its),
            (true, &mains),
            (false, &later),
            (true, &mains),
            (true, &mains),
        ]
    );
    for request in &asked {
        let socket = "/srv/hatchling/run-1/broker.sock".parse().unwrap();
        // All its session and its cell are set up from.
        let run = crate::run_launcher::scoped_config(&config, request, "run-1", socket);
        let given = format!("{request:?} {run:?}");
        assert!(!given.contains("Zanzibar"), "the title is given: {given}");
        let names = |id: &Option<String>| id.as_ref().is_some_and(|id| given.contains(id));
        assert_eq!(names(&its), request.side == its, "{given}");
        assert_eq!(names(&later), request.side == later, "{given}");
    }
}

/// What the version before side chats left of the owner's one chat: each
/// entry's name, and what's in it, in the form that version wrote.
const OLDER: [(&str, &str); 10] = [
    (
        "index",
        r#"{"next":2,"kept":2,"slots":25,"earlier":["I live by the sea."],"runs":["run-000000000000000000000001","run-000000000000000000000002"],"servers":["127.0.0.1:11434","127.0.0.1:11434"],"tainted":true}"#,
    ),
    ("user-0", "What is a tide?"),
    ("assistant-0", "The sea's rise and fall."),
    ("user-1", "When is the next?"),
    ("assistant-1", "I ran out of steps."),
    (
        "record-1",
        r#"{"run":"run-000000000000000000000002","entries":[],"spend":{"model_calls":1,"input_tokens":2,"output_tokens":3}}"#,
    ),
    (
        "carried",
        r#"{"next":2,"records":[{"run":"run-000000000000000000000002","entries":[{"at":7,"effect":{"kind":"room_wrote","path":"tides.txt","bytes":5,"replaced":false}}],"spend":{"model_calls":1,"input_tokens":2,"output_tokens":3}}],"withheld":false}"#,
    ),
    (
        "interrupted",
        r#"{"said":"Cut short.","sent_at":8,"back_at":9,"record":{"run":"run-000000000000000000000003","entries":[],"spend":{"model_calls":0,"input_tokens":0,"output_tokens":0}},"lost":0}"#,
    ),
    ("unanswered", r#"{"said":["Never answered."]}"#),
    ("waiting", r#"{"said":["It waited."]}"#),
];

/// Each file of `config`'s conversation store, by name, with its bytes.
fn files(config: &crate::Config) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(&config.scheduler.conversation)
        .unwrap()
        .map(|file| {
            let file = file.unwrap();
            let name = file.file_name().into_string().unwrap();
            (name, std::fs::read(file.path()).unwrap())
        })
        .collect()
}

/// A broker that starts on what the version before side chats left finds the
/// owner's one chat whole, as the main one, and no side chat (WO-078). Its
/// entries are the same byte for byte until the next message, whose run is
/// given all that it would have been, but for what each start writes, as that
/// version's did too: its notes of what waits, and once a stop cut a run short,
/// what the next run goes on from.
#[test]
fn a_start_on_an_older_versions_entries_finds_the_main_chat_whole() {
    use hatchling_vault::{SealedVault, Secret, Store};
    for (name, first, cut) in [
        ("sides-older", 0x0078_9000, false),
        ("sides-older-cut", 0x0078_b000, true),
    ] {
        let (config, _scratch, key) = kept(name);
        let root = &config.scheduler.conversation;
        let vault = SealedVault::open_in(root, &key, Store::CONVERSATION).unwrap();
        for (entry, wrote) in OLDER {
            let wrote = match entry {
                "interrupted" if !cut => continue,
                "waiting" if !cut => r#"{"said":[]}"#,
                _ => wrote,
            };
            let wrote = Secret::new(wrote.as_bytes().to_vec()).unwrap();
            vault.store(&entry.parse().unwrap(), &wrote).unwrap();
        }
        drop(vault);
        let before = files(&config);
        let echoes = Echoes::from(first);
        let mut broker = Broker::started(&config, &key);
        assert_eq!(broker.turn(&echoes), Step::Idle);
        assert!(!broker.sides.is_unread());
        assert_eq!(broker.sides.all().len(), 0);
        assert_eq!(broker.sides.list().unwrap(), []);
        assert_eq!(broker.chats.len(), 1);
        let after = files(&config);
        let mut changed: Vec<&str> = before
            .keys()
            .chain(after.keys())
            .map(String::as_str)
            .filter(|name| before.get(*name) != after.get(*name))
            .collect();
        changed.sort_unstable();
        changed.dedup();
        let noted: &[&str] = if cut {
            &["carried", "waited", "waiting"]
        } else {
            &["waited", "waiting"]
        };
        assert_eq!(changed, noted);
        let main = broker.store(None);
        let unanswered = main.unanswered_before().unwrap().unwrap();
        assert_eq!(unanswered.said, ["Never answered."]);
        let waited: &[&str] = if cut { &["It waited."] } else { &[] };
        assert_eq!(main.waited().unwrap().unwrap().said, waited);
        let short = main.interrupted().unwrap().map(|short| short.said);
        assert_eq!(short, cut.then(|| String::from("Cut short.")));
        assert!(broker.chat(None).is_tainted());
        sends(&broker.main, "And after?");
        broker.settle(&echoes);
        let [asked]: [RunRequest; 1] = echoes.asked().try_into().unwrap();
        assert_eq!((asked.side, &*asked.task), (None, "And after?"));
        assert_eq!(asked.earlier, ["I live by the sea."]);
        let history: Vec<_> = asked
            .history
            .iter()
            .map(|exchange| (&*exchange.user, &*exchange.assistant))
            .collect();
        assert_eq!(
            history,
            [
                ("What is a tide?", "The sea's rise and fall."),
                ("When is the next?", "I ran out of steps."),
            ]
        );
        let mut records: Vec<_> = asked
            .records
            .iter()
            .map(|record| (&*record.run, record.entries.len()))
            .collect();
        records.sort_unstable();
        let both = [
            ("run-000000000000000000000002", 1),
            ("run-000000000000000000000003", 0),
        ];
        assert_eq!(records, both.get(..if cut { 2 } else { 1 }).unwrap());
    }
}

#[path = "comes_back_tests.rs"]
mod comes_back;

#[path = "where_asked_tests.rs"]
mod where_asked;

#[path = "told_answers_tests.rs"]
mod told_answers;
