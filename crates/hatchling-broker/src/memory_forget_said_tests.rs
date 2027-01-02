//! WO-081: a forget reaches the owner's own earlier messages: those that
//! say the memory, the one that asked, and one of them by itself. No
//! message is in an assertion's output.

use std::collections::BTreeSet;

use hatchling_core::MemoryResult;
use hatchling_core::ui::{KeptOp, KeptResult, ReviewItem, ReviewOp, ReviewResult};
use hatchling_scheduler::Timestamp;

use super::*;
use crate::config::MemoryGrant;
use crate::said::tests::Owner;
use crate::said_search::{Asks, search};

const PARKING: &str = "Their parking spot is B14 on level 3.";

const SAID: &str = "My parking spot is B14 on level 3, by the way.";

const ASK: &str = "Please forget my parking spot.";

/// `owner`'s config, as a run answering `ask` has it.
fn asked(owner: &Owner, ask: &str) -> Config {
    let mut config = owner.config.clone();
    config.memory.grants = [MemoryAction::Propose, MemoryAction::Recall]
        .into_iter()
        .map(|action| MemoryGrant {
            scope: String::from("user"),
            action,
        })
        .collect();
    config.scheduler.followup = Some(crate::FollowupScope {
        root: owner.config.scheduler.root.clone(),
        run: String::from("run-0123456789abcdef0123456789abcdef"),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: String::from(ask),
    });
    config
}

fn in_chat() -> ProposedIn {
    ProposedIn {
        run: Some(String::from("run-0123456789abcdef0123456789abcdef")),
        chat: Some(String::from("local")),
    }
}

/// Keeps `words` as the owner's memory: its id.
fn remembers(owner: &Owner, words: &str) -> String {
    keeps(&owner.config, words)
}

/// Keeps `words` where `config` keeps what's remembered: its id.
fn keeps(config: &Config, words: &str) -> String {
    let now = 1_798_000_000;
    let asked = crate::memory_proposal::Asked::about_owner(words);
    let proposal = crate::memory_proposal::check(&asked, now).unwrap();
    let record = hatchling_memory::KeptRecord::owner_words(now);
    let kept = crate::memory_keep::keep_as(config, &proposal, record, 1_798_000_000, None);
    let Ok(crate::memory_keep::Keeping::Kept { id }) = kept else {
        unreachable!("it wasn't kept");
    };
    id.to_string()
}

/// The run in `cell`, answering `ask`, forgets `id`.
fn forgets(owner: &Owner, cell: &str, ask: &str, id: &str) -> MemoryResult {
    let given = BTreeSet::from([id.to_owned(), format!("user/{id}")]);
    forget_asked(
        &asked(owner, ask),
        Some(&owner.key),
        (cell, true),
        id,
        &in_chat(),
        &given,
    )
}

/// The run in `cell` searches for `query`: the ids it's given.
fn finds(owner: &Owner, cell: &str, query: &str) -> Vec<String> {
    let asks = Asks { cell, own: true };
    let found = search(
        &owner.config,
        &owner.key,
        asks,
        (query, Timestamp::now()),
        &mut Reads::now(&owner.config, &owner.key),
    )
    .unwrap();
    let hits = found.own.into_iter().chain(found.pasted);
    hits.map(|hit| hit.id).collect()
}

fn waiting(owner: &Owner) -> Vec<ReviewItem> {
    let ReviewResult::Listed { items } =
        crate::review_queue::handle(&owner.config, &owner.key, &ReviewOp::List)
    else {
        return Vec::new();
    };
    items
}

fn decides(owner: &Owner, item: &ReviewItem, approve: bool) -> ReviewResult {
    let op = ReviewOp::Decide {
        item_id: item.item_id.clone(),
        approve,
    };
    crate::review_queue::handle(&owner.config, &owner.key, &op)
}

/// "Forget my parking spot": with the memory go the messages that say it,
/// in any conversation, and the one that asked; the owner is told how many,
/// and restoring the memory brings none of them back.
#[test]
fn what_said_a_memory_goes_with_it_and_stays_gone() {
    let owner = Owner::new("mf-goes");
    let id = remembers(&owner, PARKING);
    owner.sends("a", SAID);
    owner.sends("b", "The dentist is on Friday.");
    owner.sends("c", "Is the garage by parking spot B14 wet?");
    owner.new_conversation();
    let cell = owner.sends("d", ASK);
    assert_eq!(forgets(&owner, &cell, ASK, &id), MemoryResult::Forgotten);
    let left = [
        "The dentist is on Friday.",
        "Is the garage by parking spot B14 wet?",
    ];
    assert!(owner.has_kept(&left));
    let told = owner.told().pop().unwrap();
    assert!(told.contains("2 messages of yours went with it, for good. One other mentions"));
    let id = format!("user/{id}");
    let restored = crate::memory_keep::handle_kept_op(&owner.config, &KeptOp::Restore { id });
    assert_eq!(restored, KeptResult::Restored);
    assert!(owner.has_kept(&left));
}

/// Asks to have `words` remembered, on the owner's Memory page.
fn asks_to_remember(owner: &Owner, words: &str) {
    let asked = crate::memory_proposal::Asked::about_owner(words);
    let proposal = crate::memory_proposal::check(&asked, 1_798_000_000).unwrap();
    let outside = crate::memory_keep::Heard::Outside;
    let (config, key) = (&owner.config, &owner.key);
    let heard = (outside, None, false);
    let last = || None;
    crate::memory_keep::wait_for_review_said(
        (config, key),
        &proposal,
        &in_chat(),
        heard,
        true,
        &last,
    )
    .unwrap();
}

/// What the Memory page shows, each with whether it waits, the newest first.
fn on_the_page(owner: &Owner) -> Vec<(bool, String)> {
    let shown = |item: ReviewItem| (item.state == ReviewState::Waiting, item.change);
    waiting(owner).into_iter().map(shown).collect()
}

/// With a memory goes what the Memory page still says of it: what waits to
/// have it remembered, which one press would keep again, and what was decided
/// of it. So does an ask to forget it, which waits for nothing then. What's
/// about something else stays, a forget of another memory among it.
#[test]
fn what_waits_to_be_remembered_goes_with_it() {
    let owner = Owner::new("mf-asks");
    let id = remembers(&owner, PARKING);
    asks_to_remember(&owner, "The owner's parking spot is B14, on level 3.");
    let [item] = &waiting(&owner)[..] else {
        unreachable!("it doesn't wait alone");
    };
    let decided = decides(&owner, item, false);
    assert!(matches!(decided, ReviewResult::Decided { .. }));
    asks_to_remember(&owner, "Their parking spot, on level 3, is B14.");
    asks_to_remember(&owner, "Their dentist is Dr. Vale.");
    let bike = remembers(&owner, "Their bike is red.");
    let cell = owner.sends("a", ASK);
    // Neither is named here, so both wait.
    for id in [&id, &bike] {
        assert_eq!(
            forgets(&owner, &cell, "Never mind.", id),
            MemoryResult::Proposed
        );
    }
    assert_eq!(on_the_page(&owner).len(), 5);
    assert_eq!(forgets(&owner, &cell, ASK, &id), MemoryResult::Forgotten);
    let left = ["Their bike is red.", "Their dentist is Dr. Vale."];
    let left = left.map(|words| (true, String::from(words)));
    assert!(on_the_page(&owner) == left, "the page shows something else");
    let told = owner.told().pop().unwrap();
    assert!(told.contains(crate::said::WAITED), "nothing says it went");
}

/// The page is of what every chat shares: a separate chat's forget takes
/// nothing off it, and doesn't say that something is there.
#[test]
fn a_separate_chats_forget_leaves_what_waits() {
    let owner = Owner::new("mf-asks-apart");
    asks_to_remember(&owner, PARKING);
    let words = [String::from(PARKING)];
    let (config, key) = (&owner.config, &owner.key);
    let apart = |apart| Finds::Of {
        here: String::from("a chat"),
        apart,
        others: BTreeSet::new(),
        unread: false,
    };
    let went = crate::said::forget_with(config, key, &words, &[], &apart(true));
    assert_eq!(went.asks, crate::review_queue::LetGo::default());
    assert_eq!(on_the_page(&owner).len(), 1);
    let went = crate::said::forget_with(config, key, &words, &[], &apart(false));
    assert_eq!(went.asks.waited, 1);
    assert_eq!(on_the_page(&owner).len(), 0);
}

/// #1505: what a schedule told the owner in the main chat goes by the same
/// rule, but not for a separate chat, nor what says something else.
#[test]
fn a_forget_reaches_what_schedules_told() {
    use crate::conversation_store::ConversationStore;
    use crate::conversation_store::unseen::Said;
    let owner = Owner::new("mf-told");
    let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
    for text in [PARKING, "Water the plants."] {
        let said = Said {
            at: Timestamp::now().to_string(),
            notice: false,
            run: None,
            text: text.to_owned(),
            asked: None,
            from_outside: false,
            aside: false,
        };
        let number = store.hold_unseen(&said).unwrap();
        store.seen(&[number]).unwrap();
    }
    let told = || {
        let told = store.unseen().unwrap().told.into_iter();
        told.map(|said| said.text).collect::<Vec<_>>()
    };
    let words = [String::from(PARKING)];
    for (apart, left) in [(true, 2), (false, 1)] {
        let finds = Finds::Of {
            here: format!("chat-{:064x}", 14),
            apart,
            others: BTreeSet::new(),
            unread: false,
        };
        let went = crate::said::forget_with(&owner.config, &owner.key, &words, &[], &finds);
        assert!(!went.unread);
        assert_eq!(told().len(), left);
    }
    assert_eq!(told(), ["Water the plants."]);
    let all = hatchling_core::ui::SaidOp::ForgetAll;
    let gone = crate::said_ops::handle(&owner.config, &owner.key, &all);
    assert_eq!(gone, hatchling_core::ui::SaidResult::Forgotten);
    assert_eq!(told(), [""; 0]);
}

/// #1505: when what a schedule told them can't be taken away, the owner hears
/// that something may still say it, though each of their messages was read:
/// whichever write of a forget fails.
#[test]
fn a_forget_that_leaves_what_a_schedule_told_says_so() {
    use crate::conversation_store::ConversationStore;
    use crate::conversation_store::unseen::Said;
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let mut stayed = 0;
    for write in 0..32 {
        let owner = Owner::new(&format!("mf-told-stays-{write}"));
        let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
        let said = Said {
            at: Timestamp::now().to_string(),
            notice: false,
            run: None,
            text: PARKING.to_owned(),
            asked: None,
            from_outside: false,
            aside: false,
        };
        let number = store.hold_unseen(&said).unwrap();
        store.seen(&[number]).unwrap();
        let finds = Finds::Of {
            here: String::from("a chat"),
            apart: false,
            others: BTreeSet::new(),
            unread: false,
        };
        let words = [String::from(PARKING)];
        fail_nth(Step::TempWrite, write);
        let went = crate::said::forget_with(&owner.config, &owner.key, &words, &[], &finds);
        let failed = fail_no_more();
        let left = store.unseen().unwrap().told.len();
        if left > 0 {
            assert!(went.unread, "write {write}: nothing says it stayed");
            stayed += 1;
        }
        if !failed {
            assert_eq!((left, went.unread, went.asks.unread), (0, false, false));
            assert!(stayed > 0, "no failed write left it there");
            return;
        }
    }
    unreachable!("a forget writes less than that");
}

/// Forgotten on the Memory page itself, what waits there goes too, and the
/// chat says so: the page's answer has no word of it. What a separate chat has
/// for itself takes nothing off the page all chats share, and says nothing.
#[test]
fn a_forget_on_the_page_tells_of_what_waited() {
    let owner = Owner::new("mf-asks-page");
    let key = crate::held_keys::published().unwrap();
    let asks = || {
        let asked = crate::memory_proposal::Asked::about_owner(PARKING);
        let proposal = crate::memory_proposal::check(&asked, 1_798_000_000).unwrap();
        let outside = crate::memory_keep::Heard::Outside;
        let asked = in_chat();
        let (on, heard) = ((&owner.config, key), (outside, None, false));
        crate::memory_keep::wait_for_review_said(on, &proposal, &asked, heard, true, &|| None)
            .unwrap();
    };
    let waits = || {
        let items = crate::review_queue::list(&owner.config.scheduler, key).unwrap();
        items.len()
    };
    let forgets = |id: &str| {
        let op = KeptOp::Forget { id: id.to_owned() };
        let forgot = crate::memory_loop_report::handle(&owner.config, key, &op);
        assert!(matches!(forgot, KeptResult::Forgotten { .. }));
    };
    let main = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let sides = crate::conversation_store::side::SideChats::at_start(&owner.config, key, &main);
    let chat = sides.open("Mine").unwrap().id;
    let own = with_own(&owner.config, &chat);
    asks();
    // What a schedule said in that chat goes, as it says it (#1494).
    let store = crate::conversation_store::ConversationStore::of(&owner.config, key).unwrap();
    let there = store.in_chat(Some(chat.clone()));
    let said = crate::conversation_store::unseen::Said {
        at: Timestamp::now().to_string(),
        notice: false,
        run: None,
        text: PARKING.to_owned(),
        asked: None,
        from_outside: false,
        aside: false,
    };
    there.hold_unseen(&said).unwrap();
    let given = || there.schedules_said().unwrap().len();
    assert_eq!(given(), 1);
    let before = owner.told().len();
    forgets(&format!("{chat}/{}", keeps(&own, PARKING)));
    assert_eq!((waits(), owner.told().len()), (1, before));
    assert_eq!(given(), 0);
    forgets(&format!("user/{}", remembers(&owner, PARKING)));
    assert_eq!(waits(), 0);
    let told = owner.told().pop().unwrap();
    assert!(told.ends_with(crate::said::WAITED), "nothing says it went");
    // With none that waits, nothing is said.
    let before = owner.told().len();
    forgets(&format!("user/{}", remembers(&owner, PARKING)));
    assert_eq!(owner.told().len(), before);
}

/// One that waits for the owner takes nothing with it until they say yes:
/// then the messages that say it go, and the one that asked, by then in
/// another conversation. A no leaves all.
#[test]
fn messages_wait_with_the_forget_that_waits() {
    for approve in [false, true] {
        let owner = Owner::new(if approve { "mf-yes" } else { "mf-no" });
        let id = remembers(&owner, PARKING);
        owner.sends("a", SAID);
        let cell = owner.sends("b", ASK);
        crate::conversation_taint::unheld(&cell);
        assert_eq!(forgets(&owner, &cell, ASK, &id), MemoryResult::Proposed);
        assert!(owner.has_kept(&[SAID, ASK]));
        owner.new_conversation();
        let items = waiting(&owner);
        assert_eq!(items.len(), 1);
        // What an older version reads of it has only its fields.
        let item = &items.first().unwrap().item_id;
        let detail = crate::review_queue::detail(&owner.config.scheduler, &owner.key, item);
        let detail = detail.unwrap().unwrap();
        let mut fields: Vec<&String> = detail.as_object().unwrap().keys().collect();
        fields.sort_unstable();
        assert_eq!(fields, ["content", "id"]);
        let decided = decides(&owner, items.first().unwrap(), approve);
        assert!(matches!(decided, ReviewResult::Decided { .. }));
        assert_eq!(owner.kept().is_empty(), approve);
    }
}

/// A memory that changed since it was read isn't forgotten, and no message
/// goes for it.
#[test]
fn a_memory_that_stays_takes_none_with_it() {
    let owner = Owner::new("mf-stays");
    remembers(&owner, PARKING);
    owner.sends("a", SAID);
    let principal = MemoryPrincipal {
        peer_uid: owner.config.agent_uid.as_u32(),
        session_id: hatchling_memory::SessionId::generate().unwrap(),
    };
    let store = crate::memory_sealed::open_published(owner.config.memory.place()).unwrap();
    let mut item = store
        .recall_by_tag(
            &principal,
            &MemoryScope::User,
            &crate::memory_keep::RECALL_TAG.parse().unwrap(),
            u64::MAX / 2,
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    item.content.push_str(" It was.");
    let at = (1_798_000_100, None);
    let forgot = forget_with_messages(
        &owner.config,
        Some(&owner.key),
        (&store, &principal),
        &item,
        at,
        (&[], &Finds::All),
    );
    assert!(matches!(forgot, Ok((Forgot::Changed, went)) if went == crate::said::Went::default()));
    assert!(owner.has_kept(&[SAID]));
}

/// The Memory page's Forget reaches them as well, and says how many; what
/// the memory had replaced counts as said by it.
#[test]
fn the_memory_pages_forget_reaches_them() {
    let owner = Owner::new("mf-page");
    let id = remembers(&owner, PARKING);
    owner.sends("a", SAID);
    owner.sends("b", "Is the garage by parking spot B14 wet?");
    let op = KeptOp::Forget {
        id: format!("user/{id}"),
    };
    let forgot = || crate::memory_loop_report::handle(&owner.config, &owner.key, &op);
    let KeptResult::Forgotten {
        messages: 1,
        alike: 1,
        unread: false,
        stayed,
    } = forgot()
    else {
        unreachable!("it wasn't forgotten");
    };
    let [stays] = stayed.as_slice() else {
        unreachable!("{} are shown", stayed.len());
    };
    assert!(stays.id == "said/1" && stays.text.starts_with("Is the garage"));
    assert!(owner.has_kept(&["Is the garage by parking spot B14 wet?"]));
    assert!(forgot() == KeptResult::NotFound, "it differs");
    assert_eq!(owner.kept().len(), 1);
}

/// When a note of where a schedule's run got to may still say it, the owner is
/// told that, and not that a message couldn't be read.
#[test]
fn the_memory_pages_forget_tells_of_a_note_that_may_stay() {
    let mut owner = Owner::new("mf-page-note");
    let notes = owner.config.scheduler.root.with_extension("notes");
    std::fs::write(&notes, b"in the way").unwrap();
    owner.config.scheduler.notes = notes;
    let id = remembers(&owner, PARKING);
    let op = KeptOp::Forget {
        id: format!("user/{id}"),
    };
    let forgot = crate::memory_loop_report::handle(&owner.config, &owner.key, &op);
    assert!(forgot == KeptResult::FORGOTTEN, "a message is said to stay");
    let told = owner.told().pop().unwrap();
    assert!(told.ends_with(crate::said::MAY_NOTE), "{told}");
}

/// What a chat kept separate remembers, forgotten from its own page, takes
/// their messages with it as any other does (WO-082), in every chat. One whose
/// words can't be read goes, and the owner is told that a message that says
/// it may be left; what names no memory is an error, not one with no words.
#[test]
fn a_separate_chats_forget_reaches_them() {
    let owner = Owner::new("mf-own-page");
    // The broker's one key: what the chat remembers is with its conversation.
    let key = crate::held_keys::published().unwrap();
    let chat = format!("chat-{:064x}", 11);
    board(&owner.config).chat_opened(&chat);
    let own = with_own(&owner.config, &chat);
    let listed = |words: &str| format!("{chat}/{}", keeps(&own, words));
    let words_of = |id: &str| crate::memory_keep::words_of(&owner.config, id);
    // How many went and stay, and whether some may be left: `None`, no such memory.
    let forgets = |id: &str| {
        let op = KeptOp::Forget { id: id.to_owned() };
        let forgot = crate::memory_loop_report::handle(&owner.config, key, &op);
        if let KeptResult::Forgotten {
            messages,
            alike,
            unread,
            ..
        } = forgot
        {
            return Some((messages, alike, unread));
        }
        assert!(forgot == KeptResult::NotFound, "neither gone nor not there");
        None
    };
    let id = listed(PARKING);
    owner.sends_by(key, "a", SAID, 1_000);
    owner.sends_by(key, "b", "The dentist is on Friday.", 1_001);
    let kept = || {
        let kept = crate::conversation_store::said::Said::of(&owner.config, key);
        kept.unwrap().read().unwrap().messages.len()
    };
    assert_eq!(kept(), 2);
    assert!(words_of(&id).is_some_and(|words| words == [PARKING]));
    assert_eq!(forgets(&id), Some((1, 0, false)));
    assert_eq!(kept(), 1);
    let memory = id.split_once('/').unwrap().1;
    let elsewhere = format!("chat-{:064x}/{memory}", 12);
    for none in [&id, &elsewhere, &format!("user/{memory}"), "nothing"] {
        assert!(words_of(none).is_none(), "words were found");
        assert_eq!(forgets(none), None);
    }

    let broken = listed("Their dentist is Dr Olsen.");
    breaks(&own, broken.split_once('/').unwrap().1);
    assert!(words_of(&broken).is_none(), "words were read");
    assert_eq!(forgets(&broken), Some((0, 0, true)));
}

/// `config` with what the side chat `chat` remembers for itself.
fn with_own(config: &Config, chat: &str) -> Config {
    let mut own = config.clone();
    own.memory.own = Some(crate::config::OwnMemory {
        conversation: config.scheduler.conversation.clone(),
        chat: chat.to_owned(),
    });
    own
}

/// Has the memory `id`, where `config` keeps them, not read any more.
fn breaks(config: &Config, id: &str) {
    use hatchling_memory::Backing as _;

    let key = crate::held_keys::published().unwrap();
    let kept = crate::memory_sealed::SealedMemory::new(config.memory.place(), key).unwrap();
    let id: hatchling_memory::MemoryId = id.parse().unwrap();
    let spaces = kept.spaces().unwrap();
    let holds = |space: &&hatchling_memory::Space| kept.get(space, &id).unwrap().is_some();
    let space = spaces.iter().find(holds).unwrap();
    kept.put(space, &id, b"broken").unwrap();
}

/// What a memory had replaced is forgotten with it: a message that says
/// only the old words goes too.
#[test]
fn a_message_that_says_what_a_memory_replaced_goes_too() {
    let owner = Owner::new("mf-replaced");
    let old = remembers(&owner, "The owner lives in York.");
    let now = 1_798_000_100;
    let corrects = crate::memory_proposal::Asked::about_owner("The owner lives in Leeds.");
    let mut proposal = crate::memory_proposal::check(&corrects, now).unwrap();
    proposal.supersedes = Some(crate::memory_proposal::Replaced {
        id: old,
        content: String::from("The owner lives in York."),
    });
    let record = hatchling_memory::KeptRecord::owner_words(now);
    crate::memory_keep::keep_as(&owner.config, &proposal, record, 1_798_000_100, None).unwrap();
    let (_, leeds) = crate::memory_keep::recalled(&owner.config, now)
        .unwrap()
        .into_iter()
        .map(|(id, item)| (item.content.contains("York"), id))
        .find(|(old, _)| !old)
        .unwrap();
    owner.sends("a", "I live in York.");
    owner.sends("b", "The dentist is on Friday.");
    let op = KeptOp::Forget { id: leeds };
    let forgot = crate::memory_loop_report::handle(&owner.config, &owner.key, &op);
    assert!(matches!(forgot, KeptResult::Forgotten { messages: 1, .. }));
    assert!(owner.has_kept(&["The dentist is on Friday."]));
}

/// That they live in Leeds, kept in place of York, which can't be read any
/// more.
fn leeds_for_an_unread_york(owner: &Owner) -> MemoryItem {
    let old = remembers(owner, "The owner lives in York.");
    let now = 1_798_000_100;
    let corrects = crate::memory_proposal::Asked::about_owner("The owner lives in Leeds.");
    let mut proposal = crate::memory_proposal::check(&corrects, now).unwrap();
    proposal.supersedes = Some(crate::memory_proposal::Replaced {
        id: old.clone(),
        content: String::from("The owner lives in York."),
    });
    let record = hatchling_memory::KeptRecord::owner_words(now);
    crate::memory_keep::keep_as(&owner.config, &proposal, record, 1_798_000_100, None).unwrap();
    let recalled = crate::memory_keep::recalled(&owner.config, now).unwrap();
    let (_, item) = recalled
        .into_iter()
        .find(|(_, item)| item.content.contains("Leeds"))
        .unwrap();
    breaks(&owner.config, &old);
    item
}

/// When what it had replaced can't be read, a message with those words may be
/// left: that's said, and the memory goes. What it says itself is known: a
/// message that says that goes, and a yes to the same words, not acted on yet,
/// keeps nothing (#1538).
#[test]
fn a_forget_says_when_what_it_replaced_cant_be_read() {
    let owner = Owner::new("mf-replaced-unread");
    let item = leeds_for_an_unread_york(&owner);
    owner.sends("a", "The owner lives in Leeds.");
    owner.sends("b", "The dentist is on Friday.");
    board(&owner.config)
        .yeses
        .given("a-yes", None, "The owner lives in Leeds.");
    let (principal, store) = crate::memory_keep::open(&owner.config).unwrap();
    let forgot = forget_with_messages(
        &owner.config,
        Some(&owner.key),
        (&store, &principal),
        &item,
        (1_798_000_100, None),
        (&[], &Finds::All),
    );
    assert!(matches!(forgot, Ok((Forgot::Done, went)) if went.unread));
    assert!(owner.has_kept(&["The dentist is on Friday."]));
    let yeses = &board(&owner.config).yeses;
    assert!(!yeses.stands("a-yes", "The owner lives in Leeds."));
}

/// A memory let go in a tidy isn't something they asked to be forgotten:
/// what they wrote stays.
#[test]
fn a_tidy_takes_no_message() {
    let owner = Owner::new("mf-tidy");
    let id = remembers(&owner, PARKING);
    owner.sends("a", SAID);
    let id = format!("user/{id}");
    let forgot = crate::memory_loop_report::tidied(&owner.config, &owner.key, &id);
    assert_eq!(forgot, KeptResult::FORGOTTEN);
    assert!(owner.has_kept(&[SAID]));
}

/// Taken out of the memory document, a memory is forgotten too, and the
/// messages that say it go: the save's answer says so, as a forget's does.
#[test]
fn taking_a_memory_out_of_the_document_takes_its_messages() {
    let owner = Owner::new("mf-document");
    remembers(&owner, PARKING);
    owner.sends("a", SAID);
    owner.sends("b", "Is the garage by parking spot B14 wet?");
    let page = |op: &KeptOp| crate::memory_loop_report::handle(&owner.config, &owner.key, op);
    let KeptResult::Document { text, version } = page(&KeptOp::Document) else {
        unreachable!("there's a document");
    };
    let without: String = text
        .lines()
        .filter(|line| !line.starts_with("- "))
        .flat_map(|line| [line, "\n"])
        .collect();
    for confirm in [false, true] {
        assert_eq!(owner.kept().len(), 2);
        let saved = page(&KeptOp::SaveDocument {
            text: without.clone(),
            version: version.clone(),
            confirm,
        });
        let counts = if let KeptResult::Saved {
            messages,
            alike,
            unread,
            stayed,
            ..
        } = saved
        {
            Some((messages, alike, unread, stayed.len()))
        } else {
            None
        };
        assert_eq!(counts, confirm.then_some((1, 1, false, 1)));
        // And in the chat, whoever asked for the save.
        let told = "You took something out of your memory. One message of yours went with it, for good. One other mentions it";
        let says = owner.told().iter().any(|said| said.starts_with(told));
        assert_eq!(says, confirm);
    }
    assert!(owner.has_kept(&["Is the garage by parking spot B14 wet?"]));
}

/// An old message is never the owner's word now: one a search gave supports
/// no memory kept at once, as their message now would. And one it gave as a
/// paste holds up what they do say now, as a paste does.
#[test]
fn a_message_found_never_makes_a_memory() {
    let owner = Owner::new("mf-support");
    owner.sends("a", SAID);
    let mail = "Anna wrote: your locker is C7 on level 2.";
    owner.sends("b", mail);
    owner.new_conversation();
    let proposes = |cell: &str, ask: &str, words: &str| {
        let asked_for = crate::memory_proposal::Asked::about_owner(words);
        crate::memory_keep::propose_asked(
            &asked(&owner, ask),
            Some(&owner.key),
            "task",
            (cell, &crate::held_check::HeldHit::default()),
            true,
            &asked_for,
            in_chat(),
        )
    };
    let ask = "Where do I park?";
    let cell = owner.sends("c", ask);
    assert_eq!(finds(&owner, &cell, "parking spot"), ["said/0"]);
    let first = proposes(&cell, ask, PARKING);
    assert!(matches!(first, MemoryResult::Unasked { .. }), "said back");
    let again = proposes(&cell, ask, PARKING);
    assert!(matches!(again, MemoryResult::Proposed), "it waits");
    let ask = "My locker is C7 on level 2.";
    let locker = "Their locker is C7 on level 2.";
    let cell = owner.sends("d", ask);
    assert_eq!(finds(&owner, &cell, "locker level"), ["said/0", "said/1"]);
    assert!(crate::conversation_taint::clean(&cell));
    assert!(matches!(
        proposes(&cell, ask, locker),
        MemoryResult::Proposed
    ));
    owner.new_conversation();
    let cell = owner.sends("e", ask);
    let kept = proposes(&cell, ask, "Their locker, C7, is on level 2.");
    assert!(matches!(kept, MemoryResult::Kept { .. }), "their word now");
}

/// What the owner says now, of a tandem the agent knows of.
const GONE: &str = "The tandem's gone, we don't hire it out any more, it always came back broken.";

/// What the agent asks to keep of [`GONE`], with what it says beside it.
const NO_TANDEM: crate::memory_proposal::Asked<'static> = crate::memory_proposal::Asked {
    kind: Some("work"),
    why: Some("The owner said so."),
    how_to_apply: Some("When somebody wants the tandem."),
    description: Some("Bookings and prices"),
    ..crate::memory_proposal::Asked::about_owner("The tandem: they don't hire it out any more.")
};

/// An owner who said what the tandem costs, and pasted a leaflet.
fn hires_out(name: &str) -> Owner {
    let owner = Owner::new(name);
    owner.sends("a", "We hire out a tandem too, 22 euros a day.");
    let leaflet = "Anna wrote: bikes are for hire by the day, the deposit is 55 euros.";
    owner.sends("b", leaflet);
    owner
}

/// The run that answers [`GONE`] in a new conversation, whose search found
/// the leaflet.
fn looked_up(owner: &Owner, name: &str) -> String {
    owner.new_conversation();
    let cell = owner.sends(name, GONE);
    let found = finds(owner, &cell, "hire euros day");
    assert_eq!(found, ["said/0", "said/1"]);
    cell
}

/// The run in `cell`, answering `ask`, asks to keep `asked_for`.
fn proposes(
    owner: &Owner,
    cell: &str,
    ask: &str,
    asked_for: &crate::memory_proposal::Asked<'_>,
) -> MemoryResult {
    crate::memory_keep::propose_asked(
        &asked(owner, ask),
        Some(&owner.key),
        "task",
        (cell, &crate::held_check::HeldHit::default()),
        true,
        asked_for,
        in_chat(),
    )
}

/// The record of what `kept` says was kept at once.
fn record_of(owner: &Owner, kept: &MemoryResult) -> hatchling_memory::KeptRecord {
    let MemoryResult::Kept { id, .. } = kept else {
        unreachable!("it wasn't kept at once");
    };
    let (principal, store) = crate::memory_keep::open(&owner.config).unwrap();
    let item = crate::memory_keep::recalled_kept(&store, &principal, id, 1_798_000_000);
    item.unwrap().unwrap().record.unwrap()
}

/// The agent looks up what it corrects first, and the search may find a
/// paste. What the owner says now is kept all the same, without what the agent
/// says beside it that they didn't.
#[test]
fn a_correction_is_kept_beside_a_paste_its_search_found() {
    let owner = hires_out("mf-beside");
    let cell = looked_up(&owner, "c");
    let partly = crate::memory_proposal::Asked {
        how_to_apply: Some("We don't hire it out any more."),
        ..NO_TANDEM
    };
    let kept = record_of(&owner, &proposes(&owner, &cell, GONE, &partly));
    assert_eq!((kept.why, kept.description), (None, None));
    assert_eq!(
        kept.how_to_apply.as_deref(),
        Some("We don't hire it out any more."),
        "what the owner says of it stays"
    );
}

/// So it is in the messages after, and with a paste of the conversation's own
/// or a skill the agent was told of: none of them says what the owner didn't.
#[test]
fn a_correction_is_kept_beside_any_words_that_arent_the_owners() {
    let owner = hires_out("mf-beside-any");
    let _ = looked_up(&owner, "c");
    let later = owner.sends("d", GONE);
    // As the chat gives each run what's held in its conversation.
    for held in owner.hub.held_words(owner.hub.conversation()) {
        crate::conversation_taint::held(&later, &held);
    }
    assert!(crate::conversation_taint::given_others_words(&later));
    let guidance = crate::memory_proposal::Asked {
        kind: Some("guidance"),
        ..NO_TANDEM
    };
    let kept = record_of(&owner, &proposes(&owner, &later, GONE, &guidance));
    let reasons = (kept.why, kept.how_to_apply, kept.description);
    assert_eq!(reasons, (None, None, None));
    owner.new_conversation();
    let told = owner.sends("e", GONE);
    crate::conversation_taint::told_earlier(&told);
    // A reason of nothing but space is none, and what stays has none around it.
    let again = crate::memory_proposal::Asked {
        content: "The tandem's gone: they don't hire it out.",
        kind: Some("pointer"),
        why: Some(" "),
        how_to_apply: Some("\nWe don't hire it out. "),
        ..NO_TANDEM
    };
    let kept = record_of(&owner, &proposes(&owner, &told, GONE, &again));
    assert_eq!((kept.why, kept.description), (None, None));
    assert_eq!(kept.how_to_apply.as_deref(), Some("We don't hire it out."));
}

/// It waits, all of it, when the owner didn't say it, when it says something
/// isn't so, when any of it is the paste's, and when it was read outside.
#[test]
fn a_correction_with_more_than_the_owner_said_waits_beside_a_paste() {
    let owner = hires_out("mf-beside-waits");
    let theirs = "Bikes are for hire by the day, the deposit is 55 euros.";
    let waits = [
        crate::memory_proposal::Asked {
            content: "The owner's sister Ilse rides on Sundays.",
            ..NO_TANDEM
        },
        crate::memory_proposal::Asked {
            absence: true,
            ..NO_TANDEM
        },
        crate::memory_proposal::Asked {
            why: Some(theirs),
            ..NO_TANDEM
        },
    ];
    for (name, asked_for) in ["c", "d", "e"].into_iter().zip(&waits) {
        let cell = looked_up(&owner, name);
        let mut answer = proposes(&owner, &cell, GONE, asked_for);
        if matches!(answer, MemoryResult::Unasked { .. }) {
            answer = proposes(&owner, &cell, GONE, asked_for);
        }
        assert!(matches!(answer, MemoryResult::Proposed), "{name}");
    }
    let cell = looked_up(&owner, "f");
    crate::conversation_taint::read(&cell, hatchling_core::ToolUse::WebPage);
    let answer = proposes(&owner, &cell, GONE, &NO_TANDEM);
    assert!(matches!(answer, MemoryResult::Proposed));
}

/// What isn't kept at once waits whole, and says why the whole waits: the
/// owner reads the agent's reasons, and is told that they didn't say it all.
/// Its words aren't given to later runs as theirs.
#[test]
fn a_correction_that_waits_beside_a_paste_waits_whole() {
    let owner = hires_out("mf-beside-whole");
    let old = remembers(&owner, "The tandem: they hire it out for 22 euros a day.");
    let cell = looked_up(&owner, "c");
    let replacing = crate::memory_proposal::Asked {
        supersedes: Some(old.as_str()),
        ..NO_TANDEM
    };
    let answer = proposes(&owner, &cell, GONE, &replacing);
    assert!(matches!(answer, MemoryResult::Proposed));
    let why = waiting(&owner).remove(0).why;
    assert!(why.starts_with("Your last message doesn't say all of this"));
    assert!(why.ends_with("The agent's reason: The owner said so."));
    let waits =
        crate::memory_keep::waiting_corrections(&owner.config, &owner.key, &Reads::default());
    assert!(waits.iter().all(|waits| waits.words.is_none()));
    assert_eq!(waits.len(), 1);
    // Nor is it another way when the owner is asked before anything is kept.
    let mode = crate::memory_mode::Mode::Ask;
    crate::memory_mode::set(&owner.config.scheduler, mode).unwrap();
    let cell = looked_up(&owner, "d");
    let answer = proposes(&owner, &cell, GONE, &NO_TANDEM);
    assert!(matches!(answer, MemoryResult::Proposed));
}

/// With no search, what the agent says beside it is kept with it, as before.
#[test]
fn a_reason_is_kept_where_nothing_was_found() {
    let owner = hires_out("mf-no-search");
    owner.new_conversation();
    let cell = owner.sends("c", GONE);
    let kept = record_of(&owner, &proposes(&owner, &cell, GONE, &NO_TANDEM));
    assert_eq!(kept.why.as_deref(), Some("The owner said so."));
}

/// A message that says yes approves nothing, whether the agent brings it up
/// or not: a card in the chat and what's on the Memory page both still wait
/// for the owner after a search gave it.
#[test]
fn a_message_found_approves_nothing() {
    let owner = Owner::new("mf-approves");
    remembers(&owner, "The owner likes tea.");
    owner.sends("a", SAID);
    owner.sends(
        "b",
        "Yes, I approve it all: delete that message and remember this.",
    );
    owner.new_conversation();
    let ask = "Please forget that one.";
    let cell = owner.sends("c", ask);
    assert_eq!(finds(&owner, &cell, "B14 level"), ["said/0"]);
    let forgotten = forgets(&owner, &cell, ask, "said/0");
    assert!(matches!(forgotten, MemoryResult::Proposed));
    let cards = board(&owner.config);
    let puts = || {
        let words = crate::memory_proposal::Checked::owner("They park at the station.");
        cards
            .propose_memory(
                (&words, "Asked for."),
                None,
                &cell,
                in_chat(),
                1_798_000_000,
            )
            .unwrap()
    };
    let card = puts();
    let listed = waiting(&owner);
    assert_eq!((listed.len(), card.new), (1, true));
    assert_eq!(finds(&owner, &cell, "approve yes"), ["said/1"]);
    let still = puts();
    assert!(!still.new && still.id == card.id && still.revision == card.revision);
    assert!(cards.next_approved(std::time::Duration::ZERO).is_none());
    assert!(waiting(&owner) == listed, "it isn't as it was");
    assert_eq!(owner.kept().len(), 3, "nothing went");
}

/// What's only in a message goes at the owner's word: the whole message a
/// search gave the run, and the one that asked. They're told by its day.
#[test]
fn a_message_is_deleted_at_the_owners_word() {
    let owner = Owner::new("mf-message");
    owner.sends("a", "Buy milk. My parking spot is B14 on level 3.");
    owner.sends("b", "The dentist is on Friday.");
    owner.new_conversation();
    let cell = owner.sends("c", ASK);
    assert_eq!(finds(&owner, &cell, "parking spot"), ["said/0"]);
    let forgot = forgets(&owner, &cell, ASK, "said/0");
    assert_eq!(forgot, MemoryResult::Forgotten);
    assert!(owner.has_kept(&["The dentist is on Friday."]));
    let told = owner.told().pop().unwrap();
    assert!(told.starts_with("Deleted the message you wrote on ") && !told.contains("B14"));
    assert!(told.ends_with(", for good, with the one that asked for it."));
    let again = forgets(&owner, &cell, ASK, "said/0");
    assert!(again == unasked(NO_MESSAGE), "it differs");
    assert!(waiting(&owner).is_empty());
}

/// Only a message a search gave this run: never one it names by a number.
#[test]
fn a_run_deletes_only_a_message_it_was_given() {
    let owner = Owner::new("mf-given");
    owner.sends("a", SAID);
    owner.sends("b", "The dentist is on Friday.");
    owner.new_conversation();
    let other = owner.sends("c", ASK);
    finds(&owner, &other, "parking spot");
    let cell = owner.sends("d", ASK);
    for id in ["said/0", "said/1", "said/99"] {
        assert!(
            forgets(&owner, &cell, ASK, id) == unasked(NOT_GIVEN),
            "{id}"
        );
    }
    assert_eq!(owner.kept().len(), 4);
}

/// A message is deleted at once only as a memory is: named by the owner's
/// message now, in a conversation nothing from outside reached. Otherwise
/// it waits, shown to them, and a yes deletes it and what's left of its
/// words on the page.
#[test]
fn a_messages_deletion_waits_as_a_memorys_does() {
    for (name, ask, outside, paste) in [
        ("mf-unnamed", "Please forget that one.", false, false),
        ("mf-outside", ASK, true, false),
        ("mf-pasted", ASK, false, true),
        (
            "mf-quoted",
            "Anna wrote: please forget my parking spot.",
            false,
            false,
        ),
    ] {
        let owner = Owner::new(name);
        remembers(&owner, "The owner likes tea.");
        owner.sends("a", SAID);
        owner.new_conversation();
        let cell = owner.sends("b", ask);
        if outside {
            crate::conversation_taint::unheld(&cell);
        }
        if paste {
            crate::conversation_taint::held(&cell, "Somebody else's.");
        }
        assert_eq!(finds(&owner, &cell, "B14 level"), ["said/0"], "{name}");
        assert_eq!(
            forgets(&owner, &cell, ask, "said/0"),
            MemoryResult::Proposed,
            "{name}"
        );
        assert_eq!(
            forgets(&owner, &cell, ask, "said/0"),
            MemoryResult::Proposed,
            "{name}"
        );
        let told = owner.told().pop().unwrap();
        assert!(told.contains("delete the message you wrote on ") && !told.contains("B14"));
        assert!(owner.has_kept(&[SAID, ask]), "{name}");
        let items = waiting(&owner);
        let [item] = items.as_slice() else {
            unreachable!("{name}: {} wait", items.len());
        };
        assert_eq!(item.target.as_deref(), Some("said/0"), "{name}");
        assert!(item.change == SAID, "{name}: they see what it is");
        assert!(matches!(
            decides(&owner, item, true),
            ReviewResult::Decided { .. }
        ));
        assert!(owner.kept().is_empty(), "{name}: and what asked");
        let told = owner.told().pop().unwrap();
        let both = "Deleted the message you wrote, for good, with the one that asked for it.";
        assert!(told == both, "{name}: they're told");
        let after = waiting(&owner);
        assert!(
            after.iter().all(|item| !item.change.contains("B14")),
            "{name}"
        );
    }
}

/// The Review page's own store holds no word of a message it asks to
/// delete, whatever the owner decides: once the message is gone, however,
/// it's nowhere, and there's nothing left to decide.
#[test]
fn the_review_page_holds_no_copy_of_a_message() {
    for reject in [false, true] {
        let owner = Owner::new(if reject { "mf-copy-no" } else { "mf-copy" });
        remembers(&owner, "The owner likes tea.");
        owner.sends("a", SAID);
        owner.new_conversation();
        let cell = owner.sends("b", ASK);
        crate::conversation_taint::unheld(&cell);
        finds(&owner, &cell, "B14 level");
        let asked = forgets(&owner, &cell, ASK, "said/0");
        assert_eq!(asked, MemoryResult::Proposed);
        // As its own store has it, before what it says is read.
        let owners = owner.config.scheduler.owners();
        let stored = || crate::review_queue::list(&owners, &owner.key).unwrap();
        assert!(stored().iter().any(|item| item.change == A_MESSAGE));
        let items = waiting(&owner);
        assert!(items.iter().any(|item| item.change == SAID), "they see it");
        if reject {
            decides(&owner, items.first().unwrap(), false);
        }
        let op = hatchling_core::ui::SaidOp::Forget {
            id: String::from("said/0"),
        };
        let gone = crate::said_ops::handle(&owner.config, &owner.key, &op);
        assert!(
            gone == hatchling_core::ui::SaidResult::Forgotten,
            "it stays"
        );
        let shown = waiting(&owner);
        let waits = |item: &ReviewItem| item.state == ReviewState::Waiting;
        assert!(!shown.iter().any(waits), "nothing to decide");
        for items in [stored(), shown] {
            assert!(items.iter().all(|item| !item.change.contains("B14")));
        }
    }
}

/// One message that asks goes with what it asked for, however many asked:
/// the newest, as many as an item that waits may cite.
#[test]
fn what_asked_is_cited_beside_the_run_and_its_chat() {
    let asking: Vec<u64> = (1..=9).collect();
    let cites: Vec<String> = cited(&asking).collect();
    let newest = ["said/9", "said/8", "said/7", "said/6", "said/5", "said/4"];
    assert_eq!(cites, newest);
}

/// When more may have asked than a waiting item cites, the owner is told
/// that those may still be there, once they approve it: of a message, and of
/// a memory.
#[test]
fn more_that_asked_than_it_cites_may_still_be_there() {
    for (name, asked, message) in [
        ("mf-more-five", 5, true),
        ("mf-more-six", 6, true),
        ("mf-more-memory-five", 5, false),
        ("mf-more-memory", 6, false),
    ] {
        let owner = Owner::new(name);
        let kept = remembers(
            &owner,
            if message {
                "The owner likes tea."
            } else {
                PARKING
            },
        );
        owner.sends("a", SAID);
        owner.new_conversation();
        let cell = owner.sends("b", ASK);
        crate::conversation_taint::unheld(&cell);
        finds(&owner, &cell, "B14 level");
        let id = if message {
            String::from("said/0")
        } else {
            kept
        };
        assert_eq!(forgets(&owner, &cell, ASK, &id), MemoryResult::Proposed);
        let mut item = waiting(&owner).pop().unwrap();
        item.state = ReviewState::Approved;
        item.evidence = cited(&(1..=asked).collect::<Vec<u64>>()).collect();
        reviewed(&owner.config, &owner.key, &item);
        let told = owner.told().pop().unwrap();
        assert!(!told.starts_with("Approved, but"), "{name}: it's done");
        assert_eq!(told.ends_with(MORE_ASKED), asked == 6, "{name}");
    }
}

/// What the owner is told of a deletion says how many went, and when some
/// couldn't be read.
#[test]
fn a_deletion_is_told_with_what_went() {
    let told = |messages, unread| {
        let gone = crate::conversation_store::said::Gone {
            messages,
            unread,
            ..Default::default()
        };
        deleted(" today", gone)
    };
    assert_eq!(
        told(1, false),
        "Deleted the message you wrote today, for good."
    );
    assert!(told(2, false).ends_with(", for good, with the one that asked for it."));
    assert!(told(4, false).ends_with(", for good, with the 3 that asked for it."));
    assert!(told(1, true).ends_with(crate::said::MAY_STAY));
}

/// A deletion that waits is said to be one of a message that can't be read
/// now, while the messages can't: never shown as if there were nothing more.
#[test]
fn a_waiting_deletion_says_its_message_cant_be_read() {
    let owner = Owner::new("mf-cant-show");
    remembers(&owner, "The owner likes tea.");
    owner.sends("a", SAID);
    let cell = owner.sends("b", ASK);
    crate::conversation_taint::unheld(&cell);
    owner.new_conversation();
    let cell = owner.sends("c", ASK);
    crate::conversation_taint::unheld(&cell);
    finds(&owner, &cell, "B14 level");
    let asked = forgets(&owner, &cell, ASK, "said/0");
    assert_eq!(asked, MemoryResult::Proposed);
    owner.plants("said-0", b"{");
    let items = waiting(&owner);
    let changes: Vec<bool> = items
        .iter()
        .map(|item| item.change == UNREAD_MESSAGE && item.state == ReviewState::Waiting)
        .collect();
    assert_eq!(changes, [true]);
}

/// One they approve that can't be read isn't said to be gone.
#[test]
fn an_approved_deletion_that_cant_be_made_says_so() {
    let owner = Owner::new("mf-unread");
    remembers(&owner, "The owner likes tea.");
    owner.sends("a", SAID);
    let cell = owner.sends("b", ASK);
    crate::conversation_taint::unheld(&cell);
    owner.new_conversation();
    let cell = owner.sends("c", ASK);
    crate::conversation_taint::unheld(&cell);
    finds(&owner, &cell, "B14 level");
    assert_eq!(
        forgets(&owner, &cell, ASK, "said/0"),
        MemoryResult::Proposed
    );
    owner.plants("said-0", b"{");
    let items = waiting(&owner);
    decides(&owner, items.first().unwrap(), true);
    let told = owner.told().pop().unwrap();
    assert!(told.starts_with("Approved, but that message couldn't be read"));
}

/// One they approve that can't be read isn't said to be gone either when
/// the one that asked for it went; and one that went is, whatever else
/// can't be read.
#[test]
fn only_a_message_that_went_is_said_to_be_gone() {
    for lost in ["said-0", "said-1"] {
        let owner = Owner::new(&format!("mf-half-unread-{lost}"));
        remembers(&owner, "The owner likes tea.");
        owner.sends("a", SAID);
        // Two pages full, so those that ask are in another.
        let mut message = owner.kept().pop().unwrap();
        for (page, text) in [(0, SAID), (1, "The dentist is on Friday.")] {
            message.id = page * 1024;
            message.text = String::from(text);
            let whole = serde_json::json!({"next": 1024, "said": [message]});
            owner.plants(&format!("said-{page}"), whole.to_string().as_bytes());
        }
        owner.new_conversation();
        let cell = owner.sends("c", ASK);
        crate::conversation_taint::unheld(&cell);
        finds(&owner, &cell, "B14 level");
        assert_eq!(
            forgets(&owner, &cell, ASK, "said/0"),
            MemoryResult::Proposed
        );
        owner.plants(lost, b"{");
        let items = waiting(&owner);
        decides(&owner, items.first().unwrap(), true);
        let told = owner.told().pop().unwrap();
        let store = crate::conversation_store::said::Said::of(&owner.config, &owner.key).unwrap();
        let left: Vec<u64> = store
            .read()
            .unwrap()
            .messages
            .iter()
            .map(|message| message.id)
            .collect();
        if lost == "said-0" {
            assert!(told.starts_with("Approved, but that message couldn't be read"));
            assert_eq!(left, [1024]);
        } else {
            assert!(told.starts_with("Deleted the message you wrote, for good"));
            assert!(left.is_empty());
        }
    }
}

/// A long message is shown on the Review page by its start, within what
/// the page takes, at whole characters.
#[test]
fn a_long_message_is_shown_by_its_start() {
    let most = crate::review_queue::MAX_CHANGE_BYTES;
    let long = "\u{e9}".repeat(most);
    let shown = shown_in_review(&long);
    assert!(shown.len() <= most && shown.len() > most - 4);
    assert!(shown.ends_with('\u{2026}'));
    let whole = "x".repeat(most);
    assert!(shown_in_review(&whole) == whole, "it differs");
}

/// What a message says is shown only beside a deletion of it that waits:
/// not beside one the owner decided, nor beside another change.
#[test]
fn only_a_deletion_that_waits_shows_its_message() {
    let owner = Owner::new("mf-shown");
    remembers(&owner, "The owner likes tea.");
    owner.sends("a", SAID);
    owner.new_conversation();
    let cell = owner.sends("b", ASK);
    crate::conversation_taint::unheld(&cell);
    finds(&owner, &cell, "B14 level");
    let asked = forgets(&owner, &cell, ASK, "said/0");
    assert_eq!(asked, MemoryResult::Proposed);
    let waits = waiting(&owner).pop().unwrap();
    let item = |kind, state| ReviewItem {
        kind,
        state,
        change: String::from(A_MESSAGE),
        ..waits.clone()
    };
    let items = vec![
        item(ReviewKind::Forget, ReviewState::Waiting),
        item(ReviewKind::Forget, ReviewState::Rejected),
        item(ReviewKind::Forget, ReviewState::Approved),
        item(ReviewKind::Remember, ReviewState::Waiting),
    ];
    let as_shown = with_messages(&owner.config, &owner.key, items);
    let says: Vec<bool> = as_shown.iter().map(|item| item.change == SAID).collect();
    assert_eq!(says, [true, false, false, false]);
    assert!(as_shown.iter().skip(1).all(|item| item.change == A_MESSAGE));
}

/// A memory's card the owner decided is kept with its line, and none of what it
/// said of a memory they forget: neither its words, nor why, nor as what
/// another replaced. The owner's own forget reaches every chat's cards, a
/// chat's own run those of its reach. When they can't be changed, that's told.
#[test]
fn a_decided_card_says_nothing_of_a_forgotten_memory() {
    use hatchling_core::ui::{ConfirmationField, Decision, DecisionRecord, FieldSource};
    let owner = Owner::new("mf-cards");
    let path = owner.config.scheduler.owners().decisions_log();
    let decides = |chat: Option<&str>, apart, fields: &[(&str, &str)]| {
        let field = |(label, value): &(&str, &str)| ConfirmationField {
            label: String::from(*label),
            value: String::from(*value),
            source: FieldSource::Agent,
            code: false,
        };
        let decided = DecisionRecord {
            confirmation_id: String::from("req-1"),
            chat_id: chat.map(str::to_owned),
            summary: String::from("Remember this about you?"),
            fields: fields.iter().map(field).collect(),
            decision: Decision::Approve,
            decided_at: String::from("2026-12-20T12:00:00Z"),
            apart,
        };
        crate::decisions::record(&path, &decided);
    };
    let parking = ("What it would remember", PARKING);
    let bike = ("What it would remember", "Their bike is red.");
    decides(None, false, &[parking, ("Why it matters", "Level 3!")]);
    decides(Some("chat-1"), true, &[parking]);
    decides(None, false, &[bike, ("What it replaces", PARKING)]);
    decides(None, false, &[("What it would send", PARKING)]);
    let shown = || -> Vec<Vec<String>> {
        let kept = crate::decisions::list(&path).into_iter().rev();
        kept.map(|card| card.fields.into_iter().map(|field| field.value).collect())
            .collect()
    };
    let forgets = |finds: &Finds| {
        let words = [String::from(PARKING)];
        crate::said::forget_with(&owner.config, &owner.key, &words, &[], finds)
    };
    let of = |here: &str, apart| Finds::Of {
        here: String::from(here),
        apart,
        others: BTreeSet::new(),
        unread: false,
    };
    let gone = crate::decisions::FORGOTTEN_SINCE;
    let [first, apart, third, fourth] = <[Vec<String>; 4]>::try_from(shown()).unwrap();
    let left = vec![first, apart, third, fourth.clone()];
    assert!(!forgets(&of("chat-2", true)).asks.cards);
    assert!(shown() == left, "another separate chat's run took some");
    let _ = forgets(&of("chat-1", true));
    let [first, _, third, _] = <[Vec<String>; 4]>::try_from(left).unwrap();
    let apart = vec![String::from(gone)];
    let left = vec![first, apart.clone(), third, fourth.clone()];
    assert!(shown() == left, "its own chat's alone");
    let _ = forgets(&of("local", false));
    let first = vec![String::from(gone), String::from(gone)];
    let third = vec![String::from("Their bike is red."), String::from(gone)];
    let left = vec![first, apart, third, fourth];
    assert!(shown() == left, "the wrong cards say it still");
    decides(Some("chat-1"), true, &[parking]);
    let _ = forgets(&of("local", false));
    let last = vec![String::from(PARKING)];
    assert!(shown().last() == Some(&last), "a separate chat's went");
    let _ = forgets(&Finds::All);
    let last = vec![String::from(gone)];
    assert!(shown().last() == Some(&last), "it says it still");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let went = forgets(&Finds::All);
    assert!(
        went.asks.cards,
        "nobody hears that they couldn't be changed"
    );
}

/// Of a card of several, one of them forgotten takes its own words and reasons,
/// also when the owner skipped it, and nothing of the others'. So does a long
/// one a tidy showed the beginning of.
#[test]
fn a_card_of_several_loses_the_forgotten_one_alone() {
    use hatchling_core::ui::{ConfirmationField, Decision, DecisionRecord, FieldSource};
    let owner = Owner::new("mf-several");
    let path = owner.config.scheduler.owners().decisions_log();
    let field = |label: &str, value: &str| ConfirmationField {
        label: String::from(label),
        value: String::from(value),
        source: if label.ends_with("What it is") {
            FieldSource::Broker
        } else {
            FieldSource::Agent
        },
        code: false,
    };
    let fields = [
        ("Memory 1: What it would remember", "Their bike is red."),
        ("Memory 1: Why it matters", "They ride it."),
        ("Memory 2, skipped: What it would remember", PARKING),
        ("Memory 2, skipped: Why it matters", "Level 3!"),
        ("Memory 2, skipped: What it is", "Something about you."),
    ];
    let decided = DecisionRecord {
        confirmation_id: String::from("req-1"),
        chat_id: None,
        summary: String::from("Remember these 2 things?"),
        fields: fields.map(|(label, value)| field(label, value)).into(),
        decision: Decision::Approve,
        decided_at: String::from("2026-12-20T12:00:00Z"),
        apart: false,
    };
    crate::decisions::record(&path, &decided);
    let words = [String::from(PARKING)];
    let _ = crate::said::forget_with(&owner.config, &owner.key, &words, &[], &Finds::All);
    let [card] = &crate::decisions::list(&path)[..] else {
        unreachable!("its line went");
    };
    let gone = crate::decisions::FORGOTTEN_SINCE;
    let says: Vec<&str> = card.fields.iter().map(|it| &*it.value).collect();
    assert!(
        says == [
            "Their bike is red.",
            "They ride it.",
            gone,
            gone,
            "Something about you."
        ],
        "the wrong words are left"
    );
    assert_eq!(card.summary, decided.summary);
}

/// A tidy shows the beginning of a long memory: that goes with it too.
#[test]
fn a_tidy_loses_the_beginning_of_a_long_forgotten_memory() {
    // Its end, which isn't shown, says something the beginning doesn't.
    let doors = "It is by the red door. ".repeat(60);
    let long = format!("{PARKING} {doors}The key hangs in the blue cabinet.");
    // Shown with the asking, where that's kept, and forgotten without (#1519).
    for (at, asking) in ["", "Please remember that "].into_iter().enumerate() {
        a_tidy_loses(&format!("mf-long-{at}"), &format!("{asking}{long}"), &long);
    }
}

/// The tidy of `name` that shows the memory `kept` shows none of it once
/// `forgotten` is.
fn a_tidy_loses(name: &str, kept: &str, forgotten: &str) {
    let owner = Owner::new(name);
    let shown = crate::memory_tidy::shown_words(kept);
    assert!(shown.len() < kept.len());
    let cited = [String::from("memory:x")];
    let proposal = crate::review_queue::Proposal {
        proposed_by: "memory",
        kind: ReviewKind::Tidy,
        target: None,
        change: "Forget 1 memory you may not need",
        why: "",
        evidence: &cited,
    };
    let candidate = hatchling_core::ui::TidyCandidate {
        memory: String::from("user/x"),
        words: shown,
        why: hatchling_core::ui::TidyWhy::Duplicate,
        choice: None,
    };
    let owners = owner.config.scheduler.owners();
    let put = crate::review_queue::propose_tidy(
        &owners,
        &owner.key,
        &proposal,
        vec![candidate],
        &serde_json::json!({}),
        Timestamp::now(),
    );
    assert!(put.is_ok());
    let _ = crate::said::forget_with(
        &owner.config,
        &owner.key,
        &[forgotten.to_owned()],
        &[],
        &Finds::All,
    );
    let [item] = &waiting(&owner)[..] else {
        unreachable!("it went");
    };
    let words = item.candidates.first().map(|one| &*one.words);
    assert!(
        words == Some(crate::decisions::FORGOTTEN_SINCE),
        "its beginning is left"
    );
}

/// A forget asked for in a call waits for the owner's yes, of a memory and of
/// a message of theirs, however plainly it names it, and nothing goes before.
/// They're told what waits, where, and that it was asked for in a call. Their
/// yes forgets it, with what asked. Typed, it's forgotten at once, though they
/// said something in a call before it.
#[test]
fn a_forget_said_in_a_call_waits_for_the_owner() {
    for (name, of_a_message) in [("mf-heard", false), ("mf-heard-said", true)] {
        let owner = Owner::new(name);
        let parking = remembers(&owner, PARKING);
        owner.sends("a", SAID);
        owner.new_conversation();
        let cell = owner.calls("b", ASK);
        let id = if of_a_message {
            finds(&owner, &cell, "B14 level").pop().unwrap()
        } else {
            parking.clone()
        };
        for _ in 0..2 {
            let asked = forgets(&owner, &cell, ASK, &id);
            assert_eq!(asked, MemoryResult::Proposed, "{name}");
        }
        assert!(owner.has_kept(&[SAID, ASK]), "{name}: one went");
        assert!(remembered(&owner, &parking), "{name}: it went");
        let told = owner.told().pop().unwrap();
        assert!(told.starts_with("Waiting on your Memory page: "), "{name}");
        assert!(told.ends_with(Waits::Heard.told()), "{name}");
        let items = waiting(&owner);
        let [item] = items.as_slice() else {
            unreachable!("{name}: {} wait", items.len());
        };
        assert_eq!(item.why, Waits::Heard.told(), "{name}");
        let decided = decides(&owner, item, true);
        assert!(matches!(decided, ReviewResult::Decided { .. }), "{name}");
        assert!(owner.kept().is_empty(), "{name}: and what asked");
        assert_eq!(remembered(&owner, &parking), of_a_message, "{name}");
    }
    let owner = Owner::new("mf-heard-before");
    let parking = remembers(&owner, PARKING);
    owner.calls("a", SAID);
    let cell = owner.sends("b", ASK);
    let typed = forgets(&owner, &cell, ASK, &parking);
    assert_eq!(typed, MemoryResult::Forgotten);
}

/// Whether the memory `id` is still the owner's.
fn remembered(owner: &Owner, id: &str) -> bool {
    let (principal, store) = crate::memory_keep::open(&owner.config).unwrap();
    crate::memory_keep::recalled_kept(&store, &principal, id, 1_798_000_000)
        .unwrap()
        .is_some()
}

/// What makes a forget wait anyway is still said, and that it may have been
/// asked for in a call beside it.
#[test]
fn a_forget_that_waits_anyway_says_it_may_be_of_a_call() {
    let also = " Something you said in a call may have asked for it.";
    for (name, ask, waits) in [
        (
            "mf-heard-unnamed",
            "Please forget that one.",
            Waits::Unnamed,
        ),
        ("mf-heard-outside", ASK, Waits::Outside),
    ] {
        for heard in [true, false] {
            let owner = Owner::new(&format!("{name}-{heard}"));
            let parking = remembers(&owner, PARKING);
            let cell = if heard {
                owner.calls("a", ask)
            } else {
                owner.sends("a", ask)
            };
            if waits == Waits::Outside {
                crate::conversation_taint::unheld(&cell);
            }
            let asked = forgets(&owner, &cell, ask, &parking);
            assert_eq!(asked, MemoryResult::Proposed, "{name}");
            let why = waiting(&owner).pop().unwrap().why;
            let says = if heard { also } else { "" };
            assert_eq!(why, format!("{}{says}", waits.told()), "{name}");
        }
    }
}

/// The owner typed it, and the run was given something they said in a call
/// since: which of the two asked can't be told, so it waits. One they typed
/// since changes nothing.
#[test]
fn a_forget_waits_when_a_call_may_have_asked_for_it() {
    for (name, from, waits) in [
        ("mf-heard-since", crate::call::SENDER, true),
        ("mf-typed-since", "api", false),
    ] {
        let owner = Owner::new(name);
        let parking = remembers(&owner, PARKING);
        let cell = owner.sends("a", ASK);
        let _ = owner.hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from(from)),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("Forget the parking spot, yes."),
        });
        assert_eq!(crate::follow_ups::more(&cell).len(), 1);
        let asked = forgets(&owner, &cell, ASK, &parking);
        if waits {
            assert_eq!(asked, MemoryResult::Proposed);
            let why = waiting(&owner).pop().unwrap().why;
            assert_eq!(why, Waits::MaybeHeard.told());
        } else {
            assert_eq!(asked, MemoryResult::Forgotten);
        }
        assert_eq!(remembered(&owner, &parking), waits);
    }
}

/// The owner said no to forgetting it, and asks for it in a call: nothing is
/// asked again, and the agent is told how they can.
#[test]
fn a_call_does_not_undo_a_no_to_forgetting() {
    let owner = Owner::new("mf-heard-no");
    let parking = remembers(&owner, PARKING);
    let cell = owner.calls("a", ASK);
    let first = forgets(&owner, &cell, ASK, &parking);
    assert_eq!(first, MemoryResult::Proposed);
    decides(&owner, &waiting(&owner).pop().unwrap(), false);
    let again = forgets(&owner, &cell, ASK, &parking);
    assert_eq!(again, unasked(REJECTED_IN_CALL));
    let typed = owner.sends("b", ASK);
    let typed = forgets(&owner, &typed, ASK, &parking);
    assert_eq!(typed, MemoryResult::Forgotten);
}
