//! What an answer of another chat may and may not do in this one (#1494), with
//! every store real. No word of one is in an assertion's output.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

use hatchling_channel::LocalHub;
use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
use hatchling_core::ui::ChatMemory;
use hatchling_core::{SaidAnswer, SaidFound, SaidState};
use hatchling_scheduler::Timestamp;
use hatchling_vault::fault::{Step, fail_from, fail_no_more, fail_nth};

use super::*;
use crate::chat_picks::Reads;
use crate::conversation_store::said::{New, Said};
use crate::conversation_store::side::SideChats;
use crate::said::tests::Owner;
use crate::said_search::{Asks, search};

pub(crate) const SERVER: &str = "api.example:443";

pub(crate) const ASKS: &str = "Think of a name for the boat.";
pub(crate) const SAYS: &str = "Kittiwake would suit a small blue boat.";

/// The owner asks for it, in another chat.
pub(crate) const ASKS_FOR_IT: &str = "What did you suggest for my sloop?";

/// A chat of the owner's, as its runs have it.
pub(crate) struct Chat<'o> {
    owner: &'o Owner,
    pub(crate) config: Config,
    pub(crate) hub: LocalHub,
    /// As its messages name it.
    pub(crate) id: String,
    talk: RefCell<Conversation>,
}

impl<'o> Chat<'o> {
    pub(crate) fn main(owner: &'o Owner) -> Self {
        Self {
            owner,
            config: owner.config.clone(),
            hub: owner.hub.clone(),
            id: String::new(),
            talk: RefCell::default(),
        }
    }

    pub(crate) fn side(owner: &'o Owner, title: &str) -> Self {
        let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
        let side = sides.open(title).unwrap();
        let mut config = owner.config.clone();
        config.scheduler.side_chat = Some(side.id.clone());
        Self {
            owner,
            config,
            hub: side.hub,
            id: side.id,
            talk: RefCell::default(),
        }
    }

    pub(crate) fn store(&self) -> ConversationStore<'_> {
        ConversationStore::of(&self.config, &self.owner.key).unwrap()
    }

    /// The owner writes `text` there.
    pub(crate) fn asks(&self, text: &str) {
        self.asks_at(text, 1_000);
    }

    fn asks_at(&self, text: &str, at: i64) {
        self.writes(text, at, false);
    }

    /// The owner writes `text` there, `marked` as one that has a paste in it.
    fn writes(&self, text: &str, at: i64, marked: bool) {
        let new = New {
            spoken: false,
            chat: &self.id,
            at,
            to: Some(SERVER),
            apart: self.config.memory.own.is_some(),
            marked,
            cut: None,
            text,
        };
        let said = Said::of(&self.owner.config, &self.owner.key).unwrap();
        assert!(said.keep(&new, || true, || 0).unwrap().is_some());
    }

    /// `text` is answered there, by a model at `server`.
    pub(crate) fn is_answered(&self, text: &str, answer: &str, server: Option<&str>) {
        let mut talk = self.talk.borrow_mut();
        let (user, assistant) = (text.to_owned(), answer.to_owned());
        talk.push(ChatExchange { user, assistant }, &Bounds::LEAST);
        let store = self.store();
        if !self.id.is_empty() {
            store.note_given(|| true, false, text).unwrap();
        }
        let kept = store.keep_if(|| true, &talk, None, None, server);
        assert!(kept.unwrap());
    }

    pub(crate) fn says(&self, text: &str, answer: &str) {
        self.asks(text);
        self.is_answered(text, answer, Some(SERVER));
    }

    pub(crate) fn starts_anew(&self) {
        let anew = self.store().start_new(|| self.hub.new_conversation());
        anew.unwrap();
        self.talk.replace(Conversation::default());
    }

    /// Does `what` while this chat's conversation can't be marked, and so lets
    /// go of nothing it holds: what a failure then leaves held.
    fn while_it_cant_let_go(&self, what: impl FnOnce()) {
        let entry = match self.id.as_str() {
            "" => String::from("index"),
            id => format!("{id}-index"),
        };
        let file = self.owner.config.scheduler.conversation.join(&entry);
        let was = std::fs::read(&file).ok();
        self.owner.plants(&entry, b"{");
        what();
        match was {
            Some(bytes) => std::fs::write(&file, bytes).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
    }

    /// A run there, given `text` to answer: its cell.
    pub(crate) fn runs(&self, text: &str) -> String {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let cell = format!("run-said-answers-{}", RUNS.fetch_add(1, Ordering::Relaxed));
        crate::conversation_taint::began(&cell, false, false);
        crate::conversation_taint::given(&cell, text);
        crate::conversation_taint::said(&cell, |run| run.answers(text));
        crate::follow_ups::began(&cell, &self.hub, self.hub.conversation());
        cell
    }

    pub(crate) fn run<'a>(&'a self, cell: &'a str) -> Run<'a> {
        Run {
            config: &self.config,
            keys: &self.owner.key,
            cell,
        }
    }

    /// What the run in `cell` finds for `query`, and the chats whose answers
    /// it says it gave.
    pub(crate) fn searches_in(&self, cell: &str, query: &str) -> (SaidFound, Vec<String>) {
        let mut reads = Reads::now(&self.config, &self.owner.key);
        let asks = Asks { cell, own: true };
        let when = (query, Timestamp::now());
        let found = search(&self.config, &self.owner.key, asks, when, &mut reads).unwrap();
        (found, reads.answered().iter().cloned().collect())
    }

    /// What a new run there finds for `query`.
    pub(crate) fn searches(&self, query: &str) -> SaidFound {
        self.searches_in(&self.runs(ASKS_FOR_IT), query).0
    }

    /// It's made separate, or shares again, and uses `uses`: its runs after it
    /// are launched so.
    pub(crate) fn has_memory(&mut self, memory: ChatMemory, uses: &[String]) {
        let sides = SideChats::at_start(&self.owner.config, &self.owner.key, &self.owner.hub);
        sides.set_memory(&self.id, memory, uses).unwrap();
        let conversation = self.config.scheduler.conversation.clone();
        let chat = self.id.clone();
        let own = crate::config::OwnMemory { conversation, chat };
        self.config.memory.own = (memory == ChatMemory::Separate).then_some(own);
        let listed = self.store().side_chats().unwrap();
        self.config.scheduler.uses = crate::chat_picks::picks_in(&listed, &self.id);
    }
}

/// How many messages `found` has, how many answers, and whether it says that
/// one may be missing.
pub(crate) fn counts(found: &SaidFound) -> (usize, usize, bool) {
    let messages = found.own.len() + found.pasted.len();
    (messages, found.answered.len(), found.unread)
}

/// Whether `found` has a piece of `answer`, and of no other.
pub(crate) fn has_only(found: &SaidFound, answer: &str) -> bool {
    let [given] = found.answered.as_slice() else {
        return false;
    };
    answer.contains(&given.text)
}

/// Whether anything held in the chat says `word`.
pub(crate) fn holds(chat: &Chat<'_>, word: &str) -> bool {
    let held = chat.hub.held_words(chat.hub.conversation());
    let kept = chat.store().held_words().unwrap();
    held.iter().chain(&kept).any(|held| held.contains(word))
}

/// In another chat the owner's message comes with what was answered to it,
/// said to be to that message, and never among the owner's own words. In its
/// own chat it comes alone: it's in the conversation there.
#[test]
fn an_answer_comes_with_its_message_in_another_chat() {
    let owner = Owner::new("answers-come");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    main.says("Is the boat dry?", "It is.");
    let cell = main.runs(ASKS_FOR_IT);
    let (found, from) = main.searches_in(&cell, "name boat");
    assert_eq!(counts(&found), (2, 1, false));
    let of_it = found.own.iter().find(|hit| hit.text == ASKS).unwrap();
    assert!(of_it.elsewhere && has_only(&found, SAYS));
    assert!(found.answered.iter().all(|given| given.to == of_it.id));
    assert_eq!(from, std::slice::from_ref(&boat.id));
    let answering =
        crate::conversation_taint::said(&cell, |run| run.answering() == Some(ASKS_FOR_IT));
    assert_eq!(
        answering,
        Some(true),
        "it answers the owner's message still"
    );

    let cell = boat.runs(ASKS_FOR_IT);
    let (found, from) = boat.searches_in(&cell, "name boat");
    assert!(counts(&found) == (2, 1, false) && has_only(&found, "It is."));
    assert_eq!(from, [crate::api_ops::LOCAL_CHAT]);
    // One of an earlier conversation there is kept nowhere.
    boat.starts_anew();
    let found = boat.searches("name");
    assert_eq!(counts(&found), (1, 0, false));
}

/// "What you've said" off: nothing's searched, and no answer comes. Nor does
/// one to a run that isn't the chat's own.
#[test]
fn none_comes_when_messages_arent_kept_or_to_a_run_not_the_chats() {
    let owner = Owner::new("answers-off");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    let cell = main.runs(ASKS_FOR_IT);
    let looks = |cell: &str, own| {
        let mut reads = Reads::now(&main.config, &owner.key);
        let asks = Asks { cell, own };
        let when = ("name boat", Timestamp::now());
        search(&main.config, &owner.key, asks, when, &mut reads)
    };
    let given = |found: &Option<SaidFound>| found.as_ref().map(counts);
    assert_eq!(given(&looks(&cell, true)), Some((1, 1, false)));
    for (cell, own) in [(cell.as_str(), false), ("run-of-no-chat", true)] {
        let found = looks(cell, own);
        assert_eq!(given(&found), Some((0, 0, false)));
        assert_eq!(found.map(|found| found.state), Some(SaidState::NotThisRun));
    }
    crate::said::choose(&owner.config.scheduler, false).unwrap();
    assert!(looks(&main.runs(ASKS_FOR_IT), true).is_none());
}

/// One from a conversation that read from outside marks the run it's given to
/// before it's given, and its conversation on the disk, where a restart finds
/// it. When that can't be written the run isn't given it, and is told that one
/// may be missing.
#[test]
fn an_answer_from_outside_marks_the_run_first() {
    let owner = Owner::new("answers-taint");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    boat.store().taint_if(|| true).unwrap();
    main.says("Hello.", "Hi.");
    let mut withheld = 0;
    for written in 0.. {
        let cell = main.runs(ASKS_FOR_IT);
        fail_nth(Step::Rename, written);
        let (found, from) = main.searches_in(&cell, "name boat");
        let is_marked = main.store().tainted().unwrap();
        if !fail_no_more() {
            assert!(has_only(&found, SAYS) && !found.unread && is_marked);
            assert!(!crate::conversation_taint::clean(&cell));
            break;
        }
        if found.answered.is_empty() {
            assert!(from.is_empty() && found.unread && !is_marked);
            withheld += 1;
        } else {
            assert!(!crate::conversation_taint::clean(&cell), "{written}");
        }
        main.starts_anew();
        main.says("Hello.", "Hi.");
    }
    assert!(withheld > 0, "its mark is one of what's written");
}

/// An answer may recite a paste of its own chat's, which isn't known here: a
/// memory in its words waits for the owner, though nothing was read from
/// outside. A skill told of there may be in it too.
#[test]
fn an_answer_is_held_as_somebody_elses_words() {
    let owner = Owner::new("answers-held");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    let cell = main.runs(ASKS_FOR_IT);
    assert!(has_only(&main.searches_in(&cell, "name boat").0, SAYS));
    assert!(crate::conversation_taint::clean(&cell));
    let words = "Kittiwake would suit their small blue boat.";
    assert!(crate::conversation_taint::from_paste(&cell, words));
    assert!(holds(&main, "Kittiwake"), "for the runs after it too");

    let texts = vec![String::from("Use when the owner's Wexcombe boat comes up.")];
    crate::conversation_taint::hold_described(Some(texts));
    let cell = main.runs(ASKS_FOR_IT);
    assert!(!crate::conversation_taint::told_of_a_skill(&cell));
    assert!(has_only(&main.searches_in(&cell, "name boat").0, SAYS));
    assert!(crate::conversation_taint::told_of_a_skill(&cell));
}

/// What the owner forgets isn't given after, though only the answer says it, and
/// what an earlier search gave is held no more.
#[test]
fn a_forget_takes_an_answer_from_every_search() {
    let owner = Owner::new("answers-forget");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    boat.says("Is the boat dry?", "It is.");
    let forgets = || {
        let said = Said::of(&owner.config, &owner.key).unwrap();
        let says = |text: &str| text.contains("Kittiwake");
        said.forget_what_says(|_| false, says, &|_| true).unwrap();
    };
    assert_eq!(counts(&main.searches("name boat")), (2, 2, false));
    assert!(holds(&main, "Kittiwake"));
    forgets();
    let kept = main.store().held_words().unwrap();
    assert!(!kept.iter().any(|kept| kept.contains("Kittiwake")));
    let found = main.searches("name boat");
    assert_eq!(counts(&found), (2, 1, false));
    assert!(has_only(&found, "It is."));
    boat.starts_anew();
    boat.says(ASKS, SAYS);
    assert_eq!(main.searches("name boat").answered.len(), 1);
    assert!(keeps(&main).0);
    boat.starts_anew();
    assert_eq!(keeps(&main), (false, true));
}

/// A long answer, of which a search for the boat gives a piece from the middle.
/// Its end says that the hall is white, and the piece doesn't.
fn long_answer() -> String {
    let filler = "The gulls sit on the quay wall. ".repeat(60);
    format!("{filler}Kittiwake would suit the boat. {filler}The hall is painted white.")
}

/// What the owner does away with in the chat [`goes_from`] is given.
#[derive(Debug, Clone, Copy)]
enum Goes {
    TheMessage,
    TheConversation,
    TheChat,
    AMemory,
}

fn goes_from(owner: &Owner, boat: &Chat<'_>, what: Goes) -> Result<(), String> {
    let said = Said::of(&owner.config, &owner.key).unwrap();
    match what {
        Goes::TheMessage => said.forget(|message| message.text == ASKS).map(drop),
        Goes::TheConversation => {
            let goes = crate::conversation_store::said::Before::Goes;
            boat.store().start_new_with(|| (), goes, &[]).map(drop)
        }
        Goes::TheChat => {
            let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
            sides.remove(&boat.id, &[]).unwrap();
            sides.finish(&boat.id);
            Ok(())
        }
        // It's in the answer, and not in the piece that's held.
        Goes::AMemory => {
            let says = |text: &str| text.contains("painted white");
            said.forget_what_says(|_| false, says, &|_| true).map(drop)
        }
    }
}

/// Whether a piece of [`long_answer`] is on the disk in `chat`, and whether that
/// chat's conversation counts as one that read from outside.
fn keeps(chat: &Chat<'_>) -> (bool, bool) {
    let held = chat.store().held_words().unwrap();
    let has = held.iter().any(|held| held.contains("Kittiwake"));
    (has, chat.store().tainted().unwrap())
}

/// However an answer goes from its own chat, the pieces of it held in every
/// other go from the disk with it, and those chats' conversations count as ones
/// that read from outside: what was said with them can't be told apart. What's
/// held of another answer stays.
#[test]
fn what_is_held_of_an_answer_goes_with_it_from_every_chat() {
    for what in [
        Goes::TheMessage,
        Goes::TheConversation,
        Goes::TheChat,
        Goes::AMemory,
    ] {
        let owner = Owner::new(&format!("answers-gone-{what:?}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        let (trip, shop) = (Chat::side(&owner, "Trip"), Chat::side(&owner, "Shop"));
        boat.says(ASKS, &long_answer());
        shop.says("Is the boat shop open?", "Till five.");
        for chat in [&main, &trip] {
            chat.says("Hello.", "Hi.");
            assert_eq!(counts(&chat.searches("kittiwake boat")), (2, 2, false));
            assert_eq!(keeps(chat), (true, false), "{what:?}");
            let held = chat.store().held_words().unwrap();
            assert!(!held.iter().any(|held| held.contains("painted white")));
        }
        goes_from(&owner, &boat, what).unwrap();
        for chat in [&main, &trip] {
            assert_eq!(keeps(chat), (false, true), "{what:?}");
            let held = chat.store().held_words().unwrap();
            assert!(held == ["Till five."], "{what:?}");
        }
    }
}

/// What the owner pasted, of the same boat.
const PASTED: &str = "Quay rules: moor the boat before dusk.";

/// No answer is held in another chat for longer than its own conversation has
/// it, however it leaves that: the pieces go from the disk, and the chats that
/// held one count as having read from outside. What's held of another answer
/// stays, and so does what those chats were given of the owner's own messages.
#[test]
fn what_is_held_of_an_answer_goes_as_its_conversation_lets_it_go() {
    for how in ["anew", "past-its-bounds", "unreadable", "removed"] {
        let owner = Owner::new(&format!("answers-ends-{how}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        let (trip, shop) = (Chat::side(&owner, "Trip"), Chat::side(&owner, "Shop"));
        boat.says(ASKS, &long_answer());
        shop.says("Is the boat shop open?", "Till five.");
        shop.writes(PASTED, 1_000, true);
        shop.is_answered(PASTED, "Read it.", Some(SERVER));
        for chat in [&main, &trip] {
            assert_eq!(counts(&chat.searches("kittiwake boat")), (3, 3, false));
            assert_eq!(keeps(chat), (true, false), "{how}");
        }
        match how {
            "anew" => boat.starts_anew(),
            "past-its-bounds" => {
                for number in 0..7 {
                    boat.says(&format!("Sort letter {number}."), "Sorted.");
                    assert_eq!(keeps(&main), (true, false), "{number}");
                }
                boat.says("Sort the last.", "Sorted.");
            }
            "unreadable" => {
                owner.plants(&format!("{}-index", boat.id), b"{");
                let resumed = boat.store().resume_or_start_new();
                assert!(
                    matches!(resumed, crate::conversation_store::Resumed::Unreadable),
                    "{how}"
                );
            }
            _ => {
                // Its message is no longer listed, as when the oldest went.
                let page = owner.config.scheduler.conversation.join("said-0");
                std::fs::remove_file(page).unwrap();
                goes_from(&owner, &boat, Goes::TheChat).unwrap();
            }
        }
        for chat in [&main, &trip] {
            assert_eq!(keeps(chat), (false, true), "{how}");
            let mut held = chat.store().held_words().unwrap();
            held.sort();
            assert!(held == [PASTED, "Read it.", "Till five."], "{how}");
        }
        assert_eq!(keeps(&shop), (false, false), "{how}");
    }
}

/// Stops at its step `stops` what takes an answer out of its conversation, a
/// new one or, if `for_room`, the turn that leaves no room for it: whether the
/// chat that held a piece of it was marked and held it still, and whether the
/// answer had gone.
fn stops_going(stops: usize, for_room: bool) -> (bool, bool) {
    let owner = Owner::new(&format!("answers-stop-{for_room}-{stops}"));
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
    if for_room {
        for number in 0..7 {
            boat.is_answered(&format!("Sort letter {number}."), "Sorted.", Some(SERVER));
        }
        let (user, assistant) = (String::from("Sort the last."), String::from("Sorted."));
        let mut talk = boat.talk.borrow_mut();
        talk.push(ChatExchange { user, assistant }, &Bounds::LEAST);
    }
    let goes = || {
        let store = boat.store();
        if for_room {
            let kept = store.keep_if(|| true, &boat.talk.borrow(), None, None, Some(SERVER));
            return kept.map(drop);
        }
        store.start_new(|| ()).map(drop)
    };
    let index = &owner.config.scheduler.conversation;
    let index = index.join(format!("{}-index", boat.id));
    let before = std::fs::read(&index).unwrap();
    hatchling_vault::fault::stop_at(stops);
    let done = goes();
    assert!(fail_no_more() || done.is_ok(), "{for_room} {stops}");
    let (has, is_marked) = keeps(&main);
    assert!(has || is_marked, "{for_room} {stops}");
    let has_gone = std::fs::read(&index).unwrap() != before;
    assert!(!has || !has_gone, "{for_room} {stops}");
    goes().unwrap();
    assert_eq!(keeps(&main), (false, true), "{for_room} {stops}");
    (has && is_marked, has_gone)
}

/// Wherever what takes an answer out of its conversation stops part way, a chat
/// that holds no piece of it any more is marked, and none holds one of an answer
/// that has gone. Four at a time, as there are many steps.
fn a_stop_leaves_no_chat_taken_for_clean(for_room: bool) {
    let (next, between) = (AtomicU64::new(0), AtomicU64::new(0));
    let is_over = std::sync::atomic::AtomicBool::new(false);
    let works = || {
        while !is_over.load(Ordering::Relaxed) {
            let stops = usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap();
            let (is_between, has_gone) = stops_going(stops, for_room);
            between.fetch_add(u64::from(is_between), Ordering::Relaxed);
            // Past that it only clears what the conversation no longer has.
            is_over.fetch_or(has_gone, Ordering::Relaxed);
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(works);
        }
    });
    assert!(between.into_inner() > 0, "it's marked first");
}

#[test]
fn a_new_conversation_that_stops_leaves_no_chat_taken_for_clean() {
    a_stop_leaves_no_chat_taken_for_clean(false);
}

#[test]
fn a_turn_that_stops_leaves_no_chat_taken_for_clean() {
    a_stop_leaves_no_chat_taken_for_clean(true);
}

/// Whichever read fails for a moment as a run searches, it's given what there is
/// or told that something may be missing.
#[test]
fn a_search_whose_read_fails_says_so() {
    let owner = Owner::new("answers-search-reads");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    let mut told = 0;
    for nth in 0.. {
        let cell = main.runs(ASKS_FOR_IT);
        fail_from(Step::Read, nth, 2);
        let found = main.searches_in(&cell, "name boat").0;
        let came = fail_no_more();
        let says_so = found.unread || found.state == SaidState::Unreadable;
        assert!(says_so || counts(&found) == (1, 1, false), "{nth}");
        told += usize::from(says_so);
        if !came {
            break;
        }
    }
    assert!(told > 3, "{told}");
}

/// A chat whose store is damaged keeps no new conversation from starting in
/// another, nor a third one's pieces from going. It holds its own still where it
/// can't be marked, and where what it holds can't be read, all of that goes.
#[test]
fn a_damaged_chat_holds_up_no_new_conversation_elsewhere() {
    // Each in turn, so whichever is looked at first can't let go once.
    for cant in ["main", "trip", "shop"] {
        let owner = Owner::new(&format!("answers-anew-damaged-{cant}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        let [trip, shop, quay] = ["Trip", "Shop", "Quay"].map(|title| Chat::side(&owner, title));
        boat.says(ASKS, &long_answer());
        for chat in [&main, &trip, &shop, &quay] {
            assert_eq!(counts(&chat.searches("kittiwake boat")), (1, 1, false));
        }
        owner.plants(&format!("{}-held-words", quay.id), b"{");
        let chats = [("main", &main), ("trip", &trip), ("shop", &shop)];
        let (_, stuck) = chats.iter().find(|(name, _)| *name == cant).unwrap();
        stuck.while_it_cant_let_go(|| boat.starts_anew());
        assert!(boat.store().runs().unwrap().is_empty());
        for (name, chat) in chats {
            let is_stuck = name == cant;
            assert_eq!(keeps(chat), (is_stuck, !is_stuck), "{name}, {cant}");
        }
        assert_eq!(keeps(&quay), (false, true), "{cant}");
    }
}

/// What the owner pasted of an answer in another chat stays held there, as
/// their message has it still: also once only their own words of it are kept,
/// and while a run is at work on it.
#[test]
fn an_answer_the_owner_pasted_stays_held() {
    let pasted = "Kittiwake would suit the boat.";
    for how in ["answered", "earlier", "at-work"] {
        let owner = Owner::new(&format!("answers-pasted-{how}"));
        let (boat, trip) = (Chat::side(&owner, "Boat"), Chat::side(&owner, "Trip"));
        boat.says(ASKS, &long_answer());
        assert!(trip.store().hold_if(|| true, pasted).unwrap());
        if how == "at-work" {
            let run = "run-0123456789abcdef0123456789abcdef";
            let note = crate::in_flight::Note::new(run, pasted, 100);
            trip.store().begin_in_flight(&note, || false).unwrap();
        } else {
            trip.says(pasted, "It would.");
        }
        if how == "earlier" {
            for number in 0..8 {
                trip.says(&format!("Sort letter {number}."), "Sorted.");
            }
        }
        boat.starts_anew();
        assert_eq!(keeps(&trip), (true, false), "{how}");
    }
}

/// A deletion of `what` that's stopped part way, wherever that is, leaves no
/// piece of the answer on the disk of another chat once it's done again: until
/// then what the owner deletes is there to delete.
fn stops_at_every_step(what: Goes) {
    let mut stops = 0;
    loop {
        let owner = Owner::new(&format!("answers-stop-{what:?}-{stops}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        boat.says(ASKS, &long_answer());
        assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
        hatchling_vault::fault::stop_at(stops);
        let done = goes_from(&owner, &boat, what);
        let stopped = fail_no_more();
        assert!(stopped || done.is_ok(), "{what:?} {stops}");
        let there = Said::of(&owner.config, &owner.key).unwrap().read().unwrap();
        let is_listed = !there.messages.is_empty();
        if stopped && is_listed {
            goes_from(&owner, &boat, what).unwrap();
        }
        assert!(!keeps(&main).0, "{what:?} {stops}");
        // Past where the message went, nothing more is of it.
        if !stopped || !is_listed {
            break;
        }
        stops += 1;
    }
    assert!(stops > 3, "{what:?}: {stops}");
}

/// So it is of an answer the memory loop alone has still, set aside for the
/// night: the main chat's. `fails` says at which of its steps it fails.
fn forgets_one_set_aside(name: &str, fails: impl Fn(usize)) {
    let mut stops = 0;
    loop {
        let owner = Owner::new(&format!("answers-aside-{name}-{stops}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        main.says(ASKS, &long_answer());
        assert_eq!(counts(&boat.searches("kittiwake boat")), (1, 1, false));
        boat.while_it_cant_let_go(|| {
            for number in 0..8 {
                main.says(&format!("Sort letter {number}."), "Sorted.");
            }
        });
        assert!(keeps(&boat).0);
        fails(stops);
        let done = goes_from(&owner, &main, Goes::AMemory);
        if !fail_no_more() {
            done.unwrap();
            assert!(!keeps(&boat).0, "{stops}");
            break;
        }
        goes_from(&owner, &main, Goes::AMemory).unwrap();
        assert!(!keeps(&boat).0, "{stops}");
        stops += 1;
    }
    assert!(stops > 0, "{name}");
}

#[test]
fn a_forget_of_an_answer_set_aside_that_stops_leaves_nothing_held() {
    forgets_one_set_aside("stop", hatchling_vault::fault::stop_at);
}

/// Nor does one of which a single step fails, with those after it done.
#[test]
fn a_forget_of_an_answer_set_aside_that_fails_leaves_nothing_held() {
    forgets_one_set_aside("rename", |nth| fail_nth(Step::Rename, nth));
    forgets_one_set_aside("remove", |nth| fail_nth(Step::Remove, nth));
}

#[test]
fn a_deletion_of_a_message_that_stops_leaves_nothing_held() {
    stops_at_every_step(Goes::TheMessage);
}

#[test]
fn a_deletion_of_a_conversation_that_stops_leaves_nothing_held() {
    stops_at_every_step(Goes::TheConversation);
}

#[test]
fn a_forget_that_stops_leaves_nothing_held() {
    stops_at_every_step(Goes::AMemory);
}

/// The owner asks the same twice, and deletes the first: what's held of its
/// answer goes, though that isn't kept any more and the other one's is. So it
/// is in another conversation, later in the same one, while a run answers it,
/// and with the other one's set aside for the night.
#[test]
fn an_answer_to_the_same_words_isnt_taken_for_the_lost_one() {
    let cook = "What should I cook tonight?";
    for how in ["another", "later", "at-work", "aside"] {
        let owner = Owner::new(&format!("answers-same-{how}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        // Only the main chat's are set aside.
        let (one, other) = if how == "aside" {
            (&main, &boat)
        } else {
            (&boat, &main)
        };
        one.says(cook, "Leek pie.");
        assert_eq!(counts(&other.searches("cook tonight")), (1, 1, false));
        let has = || other.store().held_words().unwrap() == ["Leek pie."];
        assert!(has(), "{how}");
        other.while_it_cant_let_go(|| {
            if how == "later" {
                for number in 0..8 {
                    one.says(&format!("Sort letter {number}."), "Sorted.");
                }
            } else {
                one.starts_anew();
            }
        });
        assert!(has(), "{how}");
        if how == "at-work" {
            one.asks(cook);
            let run = "run-0123456789abcdef0123456789abcdef";
            let note = crate::in_flight::Note::new(run, cook, 100);
            one.store().begin_in_flight(&note, || false).unwrap();
        } else {
            one.says(cook, "Dal.");
        }
        if how == "aside" {
            // The night has read the first.
            one.store().release(0, &[]).unwrap();
            one.starts_anew();
        }
        let said = Said::of(&owner.config, &owner.key).unwrap();
        let read = said.read().unwrap().messages;
        let first = read.iter().find(|message| message.text == cook).unwrap();
        said.forget(|message| message.id == first.id).unwrap();
        assert!(!has(), "{how}");
    }
}

/// Nor is one of an earlier conversation that's set aside still, when the
/// conversation went on past the lost one.
#[test]
fn one_set_aside_isnt_taken_for_the_open_conversations() {
    let cook = "What should I cook tonight?";
    let owner = Owner::new("answers-same-older");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    main.says(cook, "Dal.");
    main.starts_anew();
    main.says(cook, "Leek pie.");
    boat.searches("cook tonight");
    let has = || boat.store().held_words().unwrap() == ["Leek pie."];
    boat.while_it_cant_let_go(|| {
        for number in 0..8 {
            main.says(&format!("Sort letter {number}."), "Sorted.");
        }
    });
    assert!(has());
    // The night has read the second, and waits with the first.
    main.store().release(1, &[0]).unwrap();
    let said = Said::of(&owner.config, &owner.key).unwrap();
    let read = said.read().unwrap().messages;
    let last = read.iter().rfind(|message| message.text == cook).unwrap();
    said.forget(|message| message.id == last.id).unwrap();
    assert!(!has());
}

/// Whichever read fails for a moment as a message goes whose answer isn't kept
/// any more, what's held of that goes too, or the deletion isn't said to be done
/// and goes through when it's asked for again.
#[test]
fn a_read_that_fails_leaves_nothing_held_of_a_lost_answer() {
    let mut failed = 0;
    for nth in 0.. {
        let owner = Owner::new(&format!("answers-lost-read-{nth}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        boat.says(ASKS, &long_answer());
        assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
        main.while_it_cant_let_go(|| boat.starts_anew());
        assert!(keeps(&main).0);
        fail_from(Step::Read, nth, 2);
        let done = goes_from(&owner, &boat, Goes::TheMessage);
        let came = fail_no_more();
        let said = Said::of(&owner.config, &owner.key).unwrap();
        let is_there = !said.read().unwrap().messages.is_empty();
        assert!(done.is_ok() || is_there, "{nth}: it can't be asked again");
        if is_there {
            failed += usize::from(done.is_err());
            goes_from(&owner, &boat, Goes::TheMessage).unwrap();
        }
        assert!(!keeps(&main).0, "{nth}");
        if !came {
            break;
        }
    }
    assert!(failed > 0, "none of them kept it from being done");
}

/// Held words that are damaged for good keep no message from going, nor what
/// another chat holds of its answer.
#[test]
fn damaged_held_words_keep_no_message_from_going() {
    let owner = Owner::new("answers-held-damaged");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let trip = Chat::side(&owner, "Trip");
    boat.says(ASKS, &long_answer());
    for chat in [&main, &trip] {
        assert_eq!(counts(&chat.searches("kittiwake boat")), (1, 1, false));
    }
    main.while_it_cant_let_go(|| trip.while_it_cant_let_go(|| boat.starts_anew()));
    assert!(keeps(&trip).0);
    owner.plants("held-words", b"{");
    goes_from(&owner, &boat, Goes::TheMessage).unwrap();
    for chat in [&main, &trip] {
        assert_eq!(keeps(chat), (false, true));
    }
}

/// A forget that couldn't let go of what's held of an answer has forgotten the
/// memory, and nobody asks for that again. The next deletion lets go of it,
/// whatever it's of.
#[test]
fn what_a_forget_left_held_goes_with_the_next_deletion() {
    let owner = Owner::new("answers-left-held");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    main.says("Hello.", "Hi.");
    assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
    fail_nth(Step::Rename, 0);
    let done = goes_from(&owner, &boat, Goes::AMemory);
    assert!(fail_no_more() && done.is_err());
    assert!(keeps(&main).0);
    let said = Said::of(&owner.config, &owner.key).unwrap();
    said.forget(|message| message.text == "Hello.").unwrap();
    assert!(!keeps(&main).0);
}

/// With nothing written, neither what's held nor that the exchange isn't to be
/// read, the exchange goes all the same: the night doesn't read it.
#[test]
fn a_forget_that_writes_nothing_still_keeps_it_from_the_night() {
    let owner = Owner::new("answers-unwritten");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    main.says(ASKS, &long_answer());
    assert_eq!(counts(&boat.searches("kittiwake boat")), (1, 1, false));
    boat.while_it_cant_let_go(|| {
        for number in 0..8 {
            main.says(&format!("Sort letter {number}."), "Sorted.");
        }
    });
    let is_read = || {
        let read = main.store().for_loop().unwrap();
        read.iter()
            .any(|(_, read)| read.exchange.assistant.contains("Kittiwake"))
    };
    assert!(is_read());
    fail_from(Step::Rename, 0, usize::MAX);
    let done = goes_from(&owner, &main, Goes::AMemory);
    assert!(fail_no_more() && done.is_err());
    assert!(keeps(&boat).0 && !is_read());
}

/// With a message whose answer isn't kept any more goes all that's held and that
/// nothing kept says the source of: it may be of that answer. What's held of a
/// message that stays, or of an answer that's kept, stays.
#[test]
fn what_nothing_says_the_source_of_goes_with_a_message_whose_answer_is_gone() {
    let owner = Owner::new("answers-unknown");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let shop = Chat::side(&owner, "Shop");
    boat.says(ASKS, &long_answer());
    shop.says("Is the boat shop open?", "Till five.");
    main.says("Hello.", "Hi.");
    let cell = main.runs(ASKS_FOR_IT);
    let found = main.searches_in(&cell, "kittiwake boat").0;
    assert_eq!(counts(&found), (2, 2, false));
    let of_a_message = "boat shop is open";
    crate::said::hold(&main.config, &owner.key, &cell, of_a_message);
    main.while_it_cant_let_go(|| boat.starts_anew());
    let said = Said::of(&owner.config, &owner.key).unwrap();
    // One that was never answered takes nothing with it.
    main.asks("Never mind.");
    said.forget(|message| message.text == "Never mind.")
        .unwrap();
    assert_eq!(keeps(&main), (true, false));
    // Nor does one that was only ever in a chat kept separate.
    let mut trip = Chat::side(&owner, "Trip");
    trip.has_memory(ChatMemory::Separate, &[]);
    trip.says("Where to?", "Skye.");
    trip.starts_anew();
    said.forget(|message| message.text == "Where to?").unwrap();
    assert_eq!(keeps(&main), (true, false));

    main.asks("Is the boat shop is open now?");
    goes_from(&owner, &boat, Goes::TheMessage).unwrap();
    assert_eq!(keeps(&main), (false, true));
    let held = main.store().held_words().unwrap();
    assert!(
        held == ["Till five.", of_a_message],
        "only the old one goes"
    );
}

/// What's held of an answer goes with it though that's damaged, or though the
/// conversation it's of went on and holds it no more.
#[test]
fn an_answer_that_cant_be_read_takes_what_may_be_held_of_it_along() {
    let owner = Owner::new("answers-went-on");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
    main.while_it_cant_let_go(|| {
        for number in 0..8 {
            boat.says(&format!("Sort letter {number}."), "Sorted.");
        }
    });
    assert!(keeps(&main).0);
    goes_from(&owner, &boat, Goes::TheMessage).unwrap();
    assert!(!keeps(&main).0);

    // Forgotten by what the owner said there: its message stays.
    let owner = Owner::new("answers-unreadable-forgotten");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
    owner.plants(&format!("{}-assistant-0", boat.id), b"\xff");
    let said = Said::of(&owner.config, &owner.key).unwrap();
    let says = |text: &str| text.contains("Think of a name");
    said.forget_what_says(|_| false, says, &|_| true).unwrap();
    assert!(!keeps(&main).0);

    let owner = Owner::new("answers-unreadable");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    main.says("Hello.", "Hi.");
    assert_eq!(counts(&main.searches("kittiwake boat")), (1, 1, false));
    owner.plants(&format!("{}-assistant-0", boat.id), b"\xff");
    goes_from(&owner, &boat, Goes::TheMessage).unwrap();
    assert_eq!(keeps(&main), (false, true));
}

/// The message that a run at work answers has no answer yet, however long the
/// conversation is: deleting it takes nothing that's held.
#[test]
fn a_message_being_answered_takes_nothing_held_along() {
    let owner = Owner::new("answers-at-work");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    for number in 0..12 {
        main.says(&format!("Sort letter {number}."), "Sorted.");
    }
    assert_eq!(main.searches("kittiwake boat").answered.len(), 1);
    main.while_it_cant_let_go(|| boat.starts_anew());
    let forget = "Forget the boat.";
    main.asks(forget);
    let run = "run-0123456789abcdef0123456789abcdef";
    let note = crate::in_flight::Note::new(run, forget, 100);
    main.store().begin_in_flight(&note, || false).unwrap();
    let said = Said::of(&owner.config, &owner.key).unwrap();
    said.forget(|message| message.text == forget).unwrap();
    assert_eq!(keeps(&main), (true, false));
    // One whose answer isn't kept any more does.
    goes_from(&owner, &boat, Goes::TheMessage).unwrap();
    assert_eq!(keeps(&main), (false, true));
}

/// A note left by a run that's over isn't of the one at work: the message it
/// says may have been answered, and what's held may be of that answer.
#[test]
fn a_note_left_by_another_run_isnt_of_the_one_at_work() {
    let owner = Owner::new("answers-note-left");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, &long_answer());
    for number in 0..12 {
        main.says(&format!("Sort letter {number}."), "Sorted.");
    }
    assert_eq!(main.searches("kittiwake boat").answered.len(), 1);
    main.while_it_cant_let_go(|| boat.starts_anew());
    let forget = "Forget the boat.";
    main.asks(forget);
    let note = |run: &str, said: &str| crate::in_flight::Note::new(run, said, 100);
    let run = "run-0123456789abcdef0123456789abcdef";
    let now = note(run, "Go on.");
    main.store().begin_in_flight(&now, || false).unwrap();
    let left = note("run-fedcba9876543210fedcba9876543210", forget);
    owner.plants("in-flight", &serde_json::to_vec(&left).unwrap());
    let said = Said::of(&owner.config, &owner.key).unwrap();
    said.forget(|message| message.text == forget).unwrap();
    assert_eq!(keeps(&main), (false, true));
}

/// An answer that holds a secret the owner saved since isn't given, though the
/// piece that would be has only half of it, and nor is one that can't be
/// checked. The run is told that one may be missing.
#[test]
fn an_answer_with_a_secret_saved_since_isnt_given() {
    let owner = Owner::new("answers-secret");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let half = "Kittiwake ".repeat(MOST_OF_ONE / 10);
    let secret = "hunter2 correct horse battery staple";
    let start = half.get(..MOST_OF_ONE - 20).unwrap();
    boat.says(ASKS, &format!("{start}{secret}{half}"));
    boat.says("Is the boat dry?", "It is.");
    let found = main.searches("suggested sloop boat");
    assert_eq!(counts(&found), (2, 2, false));
    let first = found.answered.iter().find(|given| given.text.len() > 100);
    let first = &first.unwrap().text;
    assert!(first.contains("hunter2") && !first.contains(secret));
    main.starts_anew();
    owner.saves_secret(secret);
    let found = main.searches("suggested sloop boat");
    assert_eq!(counts(&found), (2, 1, true));
    assert!(has_only(&found, "It is.") && !holds(&main, "hunter2"));
}

/// Where the vault can't be asked no answer is given.
#[test]
fn an_answer_that_cant_be_checked_isnt_given() {
    let owner = Owner::new("answers-unchecked");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    owner.saves_secret("hunter2-hunter2-hunter2");
    let read = Said::of(&owner.config, &owner.key).unwrap().read().unwrap();
    let cell = main.runs(ASKS_FOR_IT);
    let run = main.run(&cell);
    let looks = || look_up(run, &run.talks(&read), read.messages.iter());
    let looked = looks();
    assert!(looked.found.len() == 1 && !looked.unread);
    let mut chosen = Chosen::default();
    looked.choose(&mut InRun::default(), &mut chosen, "name boat");
    assert!(chosen.pieces.is_empty(), "its message isn't given");
    for entry in std::fs::read_dir(&owner.config.vault.root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::write(path, b"broken").unwrap();
        }
    }
    let looked = looks();
    assert!(looked.found.is_empty() && looked.unread);
}

/// One that a model on another server gave, or an unknown one, goes to no
/// other, though the message went to this run's own; a local model is given
/// it.
#[test]
fn an_answer_from_another_server_goes_to_no_other() {
    let owner = Owner::new("answers-server");
    let boat = Chat::side(&owner, "Boat");
    let mut main = Chat::main(&owner);
    for (text, server) in [
        ("The boat is blue.", Some("other.example:443")),
        ("The boat is small.", None),
        ("The boat is old.", Some(SERVER)),
    ] {
        boat.asks(text);
        boat.is_answered(text, &format!("Said to it: {text}"), server);
    }
    let found = main.searches("boat");
    assert_eq!(counts(&found), (3, 1, false));
    assert!(has_only(&found, "Said to it: The boat is old."));
    let local = String::from("http://127.0.0.1:11434/v1/chat/completions");
    main.config.scheduler.model_endpoint = Some(local);
    assert_eq!(counts(&main.searches("boat")), (3, 3, false));
}

/// The agent's own search gives its model what it answered in another chat, in
/// a fence apart, and the run's record says how many and of which chat, by its
/// id alone.
#[test]
fn the_agents_own_search_gives_what_it_answered_elsewhere() {
    use crate::serve::recall_ask_tests::over_session;
    use hatchling_loop::{Tool as _, ToolOutput};
    let owner = Owner::new("answers-tool");
    let boat = Chat::side(&owner, "Boat");
    boat.says(ASKS, SAYS);
    let mut config = owner.config.clone();
    config.agent_uid = crate::api_auth::tests::real_uid();
    config.memory.grants = vec![crate::config::MemoryGrant {
        scope: String::from("user"),
        action: crate::config::MemoryAction::Recall,
    }];
    let cell = owner.sends("0000000014940081", ASKS_FOR_IT);
    config.web.attended = true;
    config.scheduler.followup = Some(crate::FollowupScope {
        root: config.scheduler.root.clone(),
        run: cell.clone(),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: ASKS_FOR_IT.to_owned(),
    });
    let found = over_session(&config, &owner.key, &cell, true, |agent| {
        hatchling_agent::tools::MemorySearchTool::new(agent, std::sync::Arc::default())
            .execute(serde_json::json!({"query": "name boat"}))
    });
    let Ok(ToolOutput::Ok(found)) = found else {
        unreachable!("the search failed");
    };
    let messages = found.get("messages").and_then(serde_json::Value::as_str);
    let (owners, answered) = messages
        .and_then(|messages| messages.split_once("[AGENT-ANSWERED "))
        .unwrap();
    assert!(owners.contains("> Think of a name") && !owners.contains("Kittiwake"));
    assert!(answered.contains("(id said/0):\n> Kittiwake"));
    let log = std::fs::read_to_string(crate::run_trail::activity_log(&config).unwrap());
    let log = log.unwrap();
    let counted = format!(r#""said":1,"answers":1,"answered_in":["{}"]"#, boat.id);
    assert!(log.contains(&counted));
    assert!(!log.contains("Boat") && !log.contains("Kittiwake"));
}

/// What tells whose an answer is holds only messages of the chats a run may be
/// given answers from: neither its own chat's nor, for a separate one, any.
#[test]
fn a_run_looks_only_at_the_chats_it_may_have_answers_from() {
    let owner = Owner::new("answers-looks-at");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let mut trip = Chat::side(&owner, "Trip");
    trip.has_memory(ChatMemory::Separate, &[]);
    main.says("What rhymes with hull?", "Gull.");
    boat.says(ASKS, SAYS);
    let read = Said::of(&owner.config, &owner.key).unwrap().read().unwrap();
    let can_tell = |chat: &Chat<'_>| {
        let cell = chat.runs(ASKS_FOR_IT);
        let talks = chat.run(&cell).talks(&read);
        let store = chat.store();
        let messages = read.messages.iter();
        let told = messages.map(|message| store.answer_to(message, &talks).is_ok());
        told.collect::<Vec<bool>>()
    };
    assert_eq!(can_tell(&main), [false, true]);
    assert_eq!(can_tell(&trip), [false, false]);
}

/// Between a separate chat and the others none goes either way. Not when it
/// may read what the owner wrote there: an answer may recite what those share.
/// Once it shares again, what was said while it didn't has none.
#[test]
fn none_goes_to_or_from_a_separate_chat() {
    let owner = Owner::new("answers-separate");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let mut trip = Chat::side(&owner, "Trip");
    trip.has_memory(ChatMemory::Separate, &[]);
    boat.says(ASKS, SAYS);
    trip.says("Where does the boat go?", "To Skye.");
    assert!(has_only(&main.searches("boat"), SAYS));
    assert_eq!(counts(&trip.searches("name")), (0, 0, false));
    let from = |found: &SaidFound| {
        let hits = found.own.iter();
        hits.filter(|hit| hit.from.is_some()).count()
    };
    trip.has_memory(ChatMemory::Separate, std::slice::from_ref(&boat.id));
    let found = trip.searches("name");
    assert_eq!((counts(&found), from(&found)), ((1, 0, false), 1));
    trip.has_memory(ChatMemory::Shared, &[]);
    assert!(has_only(&trip.searches("name"), SAYS));
    assert!(has_only(&main.searches("boat goes"), SAYS));
}

/// Of two messages alike in one conversation neither is given the other's
/// answer, and the run is told that one may be missing; one from a
/// conversation the owner left has none.
#[test]
fn no_message_is_given_anothers_answer() {
    let owner = Owner::new("answers-alike");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    boat.starts_anew();
    assert_eq!(counts(&main.searches("name boat")), (1, 0, false));
    boat.says(ASKS, "Puffin.");
    let found = main.searches("name boat");
    let last = found.own.iter().find(|hit| hit.id == "said/1");
    assert!(last.is_some() && has_only(&found, "Puffin."));
    assert!(found.answered.iter().all(|given| given.to == "said/1"));
    boat.says(ASKS, "Gannet.");
    let found = main.searches("name boat");
    assert!(found.answered.is_empty() && found.unread);
}

/// At most so many answers a search, and so many bytes of one and of them all.
/// They count in what a run is given in all, however many searches it makes,
/// and the messages have room first.
#[test]
fn answers_keep_within_bounds() {
    for (length, most) in [(300, MOST_ANSWERS), (5_000, MOST_A_SEARCH / MOST_OF_ONE)] {
        let owner = Owner::new(&format!("answers-bounds-{length}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        for about in ["blue", "small", "old", "dry", "fast"] {
            let long = format!("Is it {about}? ").repeat(500);
            let answer = long.get(..length).unwrap();
            boat.says(&format!("The boat is {about}."), answer);
        }
        let found = main.searches("boat");
        assert_eq!(counts(&found), (5, most, false), "{length}");
        let lengths = || found.answered.iter().map(|given| given.text.len());
        assert!(lengths().all(|length| length <= MOST_OF_ONE));
        assert!(lengths().sum::<usize>() <= MOST_A_SEARCH && found.more && !found.spent);

        let cell = main.runs(ASKS_FOR_IT);
        let filler = "x".repeat(crate::said::MOST_A_RUN - 200);
        let fills = |run: &mut InRun| run.give(&[(99, &filler)]);
        assert_eq!(crate::conversation_taint::said(&cell, fills), Some(true));
        let found = main.searches_in(&cell, "boat").0;
        assert_eq!(counts(&found), (5, 0, false), "{length}");
        assert!(found.spent && !found.more);
    }
}

/// Two messages the owner sent while a run was at work are answered as one: the
/// answer comes once.
#[test]
fn messages_answered_as_one_have_one_answer() {
    let owner = Owner::new("answers-once");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let more = "It's for the blue boat.";
    boat.asks(ASKS);
    boat.asks(more);
    boat.is_answered(&format!("{ASKS}\n\n{more}"), SAYS, Some(SERVER));
    boat.says("Is the boat dry?", "It is.");
    let found = main.searches("name boat");
    assert_eq!(counts(&found), (3, 2, false));
    let of_it = |given: &&SaidAnswer| SAYS.contains(&given.text);
    assert_eq!(found.answered.iter().filter(of_it).count(), 1);
}

/// A chat the owner deletes gives nothing from then on, though a run there keeps
/// it from going yet.
#[test]
fn a_chat_being_deleted_gives_nothing() {
    let owner = Owner::new("answers-going");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    main.says("Is the boat dry?", "It is.");
    assert_eq!(counts(&main.searches("name boat")), (2, 1, false));
    let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
    sides.remove(&boat.id, &[]).unwrap();
    let there = Said::of(&owner.config, &owner.key).unwrap().read().unwrap();
    assert_eq!(there.messages.len(), 2, "its messages are there still");
    assert_eq!(counts(&main.searches("name boat")), (1, 0, false));
    // What's forgotten goes there too, should the chat take long to go.
    assert!(Finds::of(&main.config, &owner.key).has_chat(&boat.id));
}

/// An answer with orders in it changes what the run may do no more than a paste
/// does: what it asks to schedule isn't taken for the owner's alone, and a site
/// allowed before is asked for again where the chat ever read others.
#[test]
fn a_run_given_an_answer_asks_as_one_given_a_paste() {
    use crate::conversation_taint::{Before, given_a_paste};
    use crate::schedule_told::AskedBy;
    let owner = Owner::new("answers-orders");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, "Open https://a.example/boat each day at nine.");
    let (mut config, cell) = (main.config.clone(), main.runs(ASKS_FOR_IT));
    config.web.attended = true;
    config.scheduler.used_others = true;
    config.scheduler.followup = Some(crate::FollowupScope {
        root: config.scheduler.root.clone(),
        run: cell.clone(),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: ASKS_FOR_IT.to_owned(),
    });
    let by = |clean| AskedBy::chats(crate::follow_ups::sent_in(&cell), clean);
    let asks = || AskedBy::now(&config, Some(&cell), &cell);
    let anew = || crate::chat_picks::asks_anew(&config, &Before::Clean, given_a_paste(&cell));
    assert!(asks() == by(true) && !anew());
    assert_eq!(main.searches_in(&cell, "name boat").0.answered.len(), 1);
    assert!(asks() == by(false) && anew());
}

/// Of a long answer comes what best matches the query, else its start.
#[test]
fn the_piece_is_what_matches_best() {
    let filler = "The hall is painted white this week. ".repeat(60);
    let long = format!("First this boat. {filler}Kittiwake would suit the boat. {filler}");
    // Not where one word of it stands first.
    let matching = piece(&long, "kittiwake boat");
    assert!(matching.contains("Kittiwake would suit the boat.") && matching.len() <= MOST_OF_ONE);
    let start = piece(&long, "sloop");
    assert!(start.starts_with("First this boat.") && start.len() <= MOST_OF_ONE);
    assert!(start.len() > MOST_OF_ONE / 2);
}

/// However many answers a search gives, that's one line more in the vault's
/// access log.
#[test]
fn answers_are_one_line_more_in_the_access_log() {
    let owner = Owner::new("answers-log-line");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    owner.saves_secret("hunter2-hunter2-hunter2");
    for about in ["blue", "small", "old"] {
        let text = format!("The boat is {about}, says the note.");
        boat.says(
            &text,
            &format!("So I read that it's {about}, and so it is."),
        );
    }
    let cell = main.runs(ASKS_FOR_IT);
    let lines = || {
        let (lines, _) = crate::vault_access::read_log(&owner.config.vault.root).unwrap();
        lines.len()
    };
    let before = lines();
    let found = main.searches_in(&cell, "boat").0;
    assert_eq!(counts(&found), (3, 3, false));
    assert_eq!(lines(), before + 2);
}

/// One page of messages damaged for good keeps no answer back that it can't be
/// about: not of a conversation begun since, nor of a chat opened since. Of
/// another it's kept back, and either way the run is told that some of what
/// was said is missing.
#[test]
fn a_damaged_page_keeps_back_only_what_it_may_be_about() {
    let later = Timestamp::now().as_second() + 3_600;
    for (at, of_a_first_conversation) in [(later, 0), (1_000, 1)] {
        let owner = Owner::new(&format!("answers-damaged-{of_a_first_conversation}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        boat.says(ASKS, SAYS);
        let page = owner.config.scheduler.conversation.join("said-0");
        std::fs::write(page, b"broken").unwrap();
        // The next one starts another page.
        boat.asks_at("Is the boat dry?", at);
        boat.is_answered("Is the boat dry?", "It is.", Some(SERVER));
        let found = main.searches("boat");
        assert_eq!(counts(&found), (1, of_a_first_conversation, true));
        // Opened after that one was sent, or not.
        let trip = Chat::side(&owner, "Trip");
        trip.says("Where does the ferry go?", "To Skye.");
        let found = main.searches("ferry");
        assert_eq!(counts(&found), (1, of_a_first_conversation, true));
        boat.starts_anew();
        boat.says("Is the boat blue?", "Blue it is.");
        let found = main.searches("boat");
        assert!(counts(&found) == (2, 1, true) && has_only(&found, "Blue it is."));
    }
}
