//! WO-068 slice 2: the agent forgets at the owner's word, otherwise asks
//! them, and what it forgot may be restored for 30 days.

use std::collections::BTreeSet;
use std::sync::Arc;

use hatchling_core::MemoryResult;
use hatchling_core::ui::{
    ChatAuthor, ForgottenMemory, KeptOp, KeptResult, ReviewItem, ReviewKind, ReviewOp,
    ReviewResult, ReviewState, UiEventBody,
};
use hatchling_memory::{MemoryItem, MemoryPrincipal, MemoryScope, SessionId};
use hatchling_vault::{MasterKey, OpensStores};

use super::*;
use crate::config::MemoryGrant;
use crate::conversation_store::tests::running;
use crate::memory_keep::{RECALL_TAG, propose_in};
use crate::memory_proposal::Asked as Asking;

const RUN: &str = "run-0123456789abcdef0123456789abcdef";

const PARKING: &str = "Their parking spot is B14 on level 3.";

const CAT: &str = "Their cat is Biscuit.";

/// A broker that may propose memory and recall it, with scheduling on, so
/// the owner's Review page is there, and the owner's last message `ask`.
fn broker(name: &str, ask: &str) -> (Config, std::path::PathBuf, Arc<crate::api_stream::Bus>) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-forget-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.memory.grants = [MemoryAction::Propose, MemoryAction::Recall]
        .into_iter()
        .map(|action| MemoryGrant {
            scope: String::from("user"),
            action,
        })
        .collect();
    config.scheduler.followup = Some(crate::FollowupScope {
        root: dir.join("schedules"),
        run: String::from(RUN),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: String::from(ask),
    });
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    (config, dir, bus)
}

fn in_chat() -> ProposedIn {
    ProposedIn {
        run: Some(String::from(RUN)),
        chat: Some(String::from("local")),
    }
}

fn in_background() -> ProposedIn {
    ProposedIn {
        run: Some(String::from(RUN)),
        chat: None,
    }
}

/// Keeps `content` at the owner's word: its id.
fn keep(config: &Config, key: &dyn OpensStores, content: &str) -> String {
    let kept = propose_in(
        config,
        Some(key),
        "task-k",
        &Asking::about_owner(content),
        in_chat(),
        true,
    );
    let MemoryResult::Kept { id, .. } = kept else {
        unreachable!("{kept:?}");
    };
    id
}

/// What a run is given now: the ids, as the session notes them.
fn given(config: &Config) -> BTreeSet<String> {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let op = hatchling_core::MemoryOp::RecallBudgeted {
        tag: String::from(RECALL_TAG),
        index_bytes: 4096,
        full_bytes: 4096,
        query: None,
        id: None,
    };
    let mut given = BTreeSet::new();
    crate::memory_ops::recall_budgeted_noting(
        &config.memory,
        &principal,
        &op,
        (None, &[]),
        &mut Reads::default(),
        &mut given,
    )
    .unwrap();
    given
}

/// What's kept, recalled.
fn kept(config: &Config) -> Vec<MemoryItem> {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    crate::memory_sealed::open_published(config.memory.place())
        .unwrap()
        .recall_by_tag(
            &principal,
            &MemoryScope::User,
            &RECALL_TAG.parse().unwrap(),
            u64::MAX / 2,
        )
        .unwrap()
}

fn words(config: &Config) -> Vec<String> {
    let mut words: Vec<String> = kept(config).into_iter().map(|item| item.content).collect();
    words.sort();
    words
}

fn told(bus: &crate::api_stream::Bus) -> Vec<String> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some(message.text)
            } else {
                None
            }
        })
        .collect()
}

fn review(config: &Config, key: &dyn OpensStores) -> Vec<ReviewItem> {
    let ReviewResult::Listed { items } = crate::review_queue::handle(config, key, &ReviewOp::List)
    else {
        return Vec::new();
    };
    items
}

fn decide(config: &Config, key: &dyn OpensStores, item: &ReviewItem, approve: bool) {
    let decided = crate::review_queue::handle(
        config,
        key,
        &ReviewOp::Decide {
            item_id: item.item_id.clone(),
            approve,
        },
    );
    assert!(
        matches!(decided, ReviewResult::Decided { .. }),
        "{decided:?}"
    );
}

/// What reads as a paste: three paragraphs (#794's rule).
const PASTE: &str = "Forget the parking spot.\n\nIt was B14.\n\nRegards.";

fn forgotten_listed(config: &Config) -> Vec<ForgottenMemory> {
    let KeptResult::RecentlyForgotten { forgotten } =
        crate::memory_keep::handle_kept_op(config, &KeptOp::RecentlyForgotten { chat_id: None })
    else {
        return Vec::new();
    };
    forgotten
}

/// `config` as a run of the separate side chat numbered `n` has it (WO-082).
fn apart(config: &Config, n: u8) -> Config {
    let chat = format!("chat-{n:064x}");
    board(config).chat_opened(&chat);
    let mut run = config.clone();
    let conversation = config.scheduler.conversation.clone();
    run.memory.own = Some(crate::config::OwnMemory { conversation, chat });
    run
}

/// What a separate chat keeps, forgets and gets back is its own (WO-082): the
/// words the shared memory has are kept there all the same, and forgetting them
/// there takes nothing from it, nor lists anything to restore in it.
#[test]
fn a_separate_chat_keeps_and_forgets_its_own() {
    let (mut config, dir, bus) = broker("places", "Please forget my parking spot.");
    config.scheduler.conversation = dir.join("conversation");
    // The broker's one key: what the chat remembers is with its conversation.
    let key = crate::held_keys::published().unwrap();
    let apart = apart(&config, 1);
    let owners = config.scheduler.owners();
    let refused = || {
        [&config, &apart]
            .map(|config| crate::memory_refused::refused(&owners, config.memory.place(), PARKING))
    };
    let both = || [&config, &apart].map(words);
    let listed = || [&config, &apart].map(|config| forgotten_listed(config).len());
    keep(&config, key, PARKING);
    assert!(given(&apart).is_empty() && words(&apart).is_empty());
    let own = keep(&apart, key, PARKING);
    keep(&apart, key, CAT);
    let shared = vec![PARKING.to_owned()];
    assert_eq!(both(), [shared.clone(), vec![CAT.into(), PARKING.into()]]);
    let cell = "run-forget-places";
    crate::conversation_taint::began(cell, false, false);
    let (asks, said) = ((cell, true), given(&apart));
    let forgot = forget_asked(&apart, Some(key), asks, &own, &in_chat(), &said);
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(forgot, MemoryResult::Forgotten);
    assert_eq!(both(), [shared.clone(), vec![CAT.into()]]);
    assert_eq!((listed(), refused()), ([0, 1], [false, true]));
    assert_eq!(crate::memory_curated::before(&owners), None);
    let last = told(&bus).pop().unwrap();
    let way = "You can restore it under Memory in this chat's menu for 30 days.";
    assert_eq!(last, format!("Forgot: “{PARKING}” {way}"));
    let id = format!("user/{own}");
    let restored = crate::memory_keep::handle_kept_op(&apart, &KeptOp::Restore { id });
    assert_eq!(restored, KeptResult::Restored);
    assert_eq!(both(), [shared, vec![CAT.into(), PARKING.into()]]);
    assert_eq!((listed(), refused()), ([0, 0], [false, false]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A yes that isn't acted on yet goes before the memory it says does, so none
/// can be kept in between: it has gone when the removal fails, whether they
/// forget on the Memory page, at their word in the chat, or in the document.
#[test]
fn a_yes_goes_before_the_memory_it_says() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let mut left = Vec::new();
    for way in 0..3 {
        let (config, dir, _bus) = broker(&format!("yes-first-{way}"), "Please forget that.");
        let key = crate::held_keys::published().unwrap();
        let id = format!("user/{}", keep(&config, key, PARKING));
        let read = crate::memory_keep::handle_kept_op(&config, &KeptOp::Document);
        let KeptResult::Document { text, version } = read else {
            unreachable!("{read:?}");
        };
        let without: Vec<&str> = text.lines().filter(|line| !line.contains("B14")).collect();
        let (principal, store) = store_of(&config);
        let item = kept(&config).remove(0);
        board(&config).yeses.given("a-yes", None, PARKING);
        fail_from(Step::Remove, 0, 100);
        let forgot = match way {
            0 => {
                let op = KeptOp::Forget { id };
                crate::memory_loop_report::handle(&config, key, &op) != KeptResult::Failed
            }
            1 => {
                let (held, at) = ((&store, &principal), (now_secs(), None));
                forget_with_messages(&config, Some(key), held, &item, at, (&[], &Finds::All))
                    .is_ok()
            }
            _ => {
                let without = without.join("\n");
                let saved = crate::memory_document::save(&config, key, &without, &version, true);
                matches!(saved, KeptResult::Saved { .. })
            }
        };
        assert!(fail_no_more() && !forgot, "{way}: nothing failed");
        assert_eq!(words(&config), [PARKING], "{way}");
        left.push(board(&config).yeses.stands("a-yes", PARKING));
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert_eq!(left, [false; 3]);
}

/// Forgetting what a separate chat has for itself takes out the yes for that
/// chat's memory and no other, and forgetting it of the shared one takes out
/// that one's (WO-082), on the Memory page or by a run.
#[test]
fn a_yes_goes_only_with_the_memory_its_for() {
    let (mut config, dir, _bus) = broker("yes-whose", "Please forget my parking spot.");
    config.scheduler.conversation = dir.join("conversation");
    let key = crate::held_keys::published().unwrap();
    let (one, two) = (apart(&config, 1), apart(&config, 2));
    let places = [&config, &one, &two];
    for (at, place) in places.into_iter().enumerate() {
        for (by_a_run, words) in [(false, PARKING), (true, CAT)] {
            let id = keep(place, key, words);
            for (of, place) in places.into_iter().enumerate() {
                let own = place.memory.own.as_ref();
                board(&config).yeses.given(&format!("yes-{of}"), own, words);
            }
            if by_a_run {
                let (principal, store) = store_of(place);
                let (held, since) = ((&store, &principal), (now_secs(), None));
                let item = kept(place).remove(0);
                let of = (&[][..], &Finds::All);
                let forgot = forget_with_messages(place, Some(key), held, &item, since, of);
                assert_eq!(forgot.unwrap().0, Forgot::Done);
            } else {
                let own = place.memory.own.as_ref();
                let whose = own.map_or("user", |own| own.chat.as_str());
                let op = KeptOp::Forget {
                    id: format!("{whose}/{id}"),
                };
                let forgot = crate::memory_loop_report::handle(&config, key, &op);
                assert!(matches!(forgot, KeptResult::Forgotten { .. }), "{forgot:?}");
            }
            for of in 0..places.len() {
                let id = format!("yes-{of}");
                let stands = board(&config).yeses.stands(&id, words);
                assert_eq!(stands, of != at, "{at}, {by_a_run}: {of}");
                board(&config).yeses.over(&id);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the owner forgets of a separate chat's own memory, from its menu, isn't
/// a mark that they put the shared one right (WO-082), which the night reads
/// by. That a separate chat has kept something already is said as of there.
#[test]
fn what_is_forgotten_of_a_separate_chat_marks_nothing_for_the_night() {
    let (mut config, dir, _bus) = broker("unmarked", "Please forget my parking spot.");
    config.scheduler.conversation = dir.join("conversation");
    let key = crate::held_keys::published().unwrap();
    let apart = apart(&config, 1);
    let mut talk = hatchling_core::conversation::Conversation::default();
    let exchange = hatchling_core::conversation::ChatExchange {
        user: String::from("Hello."),
        assistant: String::from("Hi."),
    };
    talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
    let store = crate::conversation_store::ConversationStore::of(&config, key).unwrap();
    assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
    let (own, shared) = (keep(&apart, key, PARKING), keep(&config, key, PARKING));
    let again = |config: &Config| {
        let about = Asking::about_owner(PARKING);
        propose_in(config, Some(key), "task-again", &about, in_chat(), true)
    };
    let there = "it's already kept for this chat: the agent is given it in every run here";
    assert_eq!(again(&apart), unasked(there));
    assert_ne!(again(&config), unasked(there));
    let owners = config.scheduler.owners();
    let chat = &apart.memory.own.as_ref().unwrap().chat;
    let forgets = |id: &str| {
        let op = KeptOp::Forget { id: id.to_owned() };
        let forgot = crate::memory_loop_report::handle(&config, key, &op);
        assert!(matches!(forgot, KeptResult::Forgotten { .. }), "{forgot:?}");
        crate::memory_curated::before(&owners)
    };
    // Nor is what the agent forgets there, at the owner's word.
    keep(&apart, key, CAT);
    let (principal, items) = store_of(&apart);
    let named = kept(&apart).into_iter().find(|item| item.content == CAT);
    let now = now_secs();
    let forgot = forget_now(
        &apart,
        Some(key),
        (&items, &principal),
        &named.unwrap(),
        now,
    );
    assert!(matches!(forgot, Ok(Forgot::Done)));
    assert_eq!(crate::memory_curated::before(&owners), None);
    assert_eq!(forgets(&format!("{chat}/{own}")), None);
    assert_eq!(forgets(&format!("user/{shared}")), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a notice in a separate chat says was kept is forgotten from there, by
/// the name it gives (WO-082): that chat's, and not the shared one kept under
/// the same id. One of a chat that isn't there is of no one.
#[test]
fn what_a_separate_chats_notice_names_is_forgotten_in_it() {
    let (mut config, dir, bus) = broker("named", "Please forget my parking spot.");
    config.scheduler.conversation = dir.join("conversation");
    let key = MasterKey::generate().unwrap();
    let apart = apart(&config, 1);
    keep(&config, &key, PARKING);
    let own = keep(&apart, &key, PARKING);
    let notices: Vec<_> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                Some((message.remembered.unwrap(), message.text))
            } else {
                None
            }
        })
        .collect();
    let (name, text) = notices.last().unwrap();
    let chat = &apart.memory.own.as_ref().unwrap().chat;
    assert_eq!(*name, format!("{chat}/{own}"));
    let said = format!(
        "Remembered in this chat: “{PARKING}” The agent is given it here from now on, and nowhere else. Kept automatically: nothing in this conversation came from outside. If it's wrong, forget it here or under Memory in this chat's menu."
    );
    assert_eq!(*text, said);
    assert!(notices.first().unwrap().0.starts_with("user/"));
    let does = |op: &KeptOp| crate::memory_keep::handle_kept_op(&config, op);
    let id = || name.clone();
    // Their app lists it by that name, in its chat and nowhere else, and what
    // all chats share says only that the chat keeps something.
    let lists = |chat_id: Option<&str>| {
        let op = KeptOp::List {
            after: None,
            chat_id: chat_id.map(String::from),
        };
        if let KeptResult::Listed { kept, in_chats, .. } = does(&op) {
            let ids: Vec<String> = kept.into_iter().map(|each| each.id).collect();
            Some((ids, in_chats))
        } else {
            None
        }
    };
    let shared = notices.first().unwrap().0.clone();
    assert_eq!(lists(Some(chat)), Some((vec![id()], vec![])));
    assert_eq!(
        lists(None),
        Some((vec![shared.clone()], vec![chat.clone()]))
    );
    let after = Some(String::from("1/user/none"));
    let KeptResult::Listed { in_chats, .. } = does(&KeptOp::List {
        after,
        chat_id: None,
    }) else {
        unreachable!("not listed")
    };
    assert_eq!(in_chats, Vec::<String>::new(), "the first page said it");
    let another = format!("chat-{:064x}", 2);
    assert_eq!(lists(Some(&another)), None, "it isn't there");
    let elsewhere = format!("chat-{:064x}/{own}", 2);
    assert_eq!(
        does(&KeptOp::Forget { id: elsewhere }),
        KeptResult::NotFound
    );
    assert_eq!(does(&KeptOp::Confirm { id: id() }), KeptResult::Confirmed);
    assert_eq!(does(&KeptOp::Forget { id: id() }), KeptResult::FORGOTTEN);
    assert_eq!([words(&config), words(&apart)], [vec![PARKING], vec![]]);
    assert_eq!(
        lists(None),
        Some((vec![shared], vec![])),
        "it keeps none now"
    );
    assert_eq!(does(&KeptOp::Restore { id: id() }), KeptResult::NotFound);
    // One the agent forgot comes back by the same name.
    keep(&apart, &key, CAT);
    let (principal, store) = store_of(&apart);
    let item = kept(&apart).pop().unwrap();
    let forgot = forget_now(&apart, None, (&store, &principal), &item, now_secs());
    assert!(matches!(forgot, Ok(Forgot::Done)));
    let id = format!("{chat}/{}", item.id);
    let forgot = |chat_id: Option<String>| {
        if let KeptResult::RecentlyForgotten { forgotten } =
            does(&KeptOp::RecentlyForgotten { chat_id })
        {
            forgotten.into_iter().map(|each| each.id).collect()
        } else {
            vec![String::from("not listed")]
        }
    };
    assert_eq!(forgot(None), Vec::<String>::new());
    assert_eq!(forgot(Some(chat.clone())), [id.as_str()]);
    assert_eq!(does(&KeptOp::Restore { id }), KeptResult::Restored);
    assert_eq!([words(&config), words(&apart)], [[PARKING], [CAT]]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A chat whose own memory can't be read is said to keep some, as it may
/// (WO-082): asked there, the owner is told that it can't be read.
#[test]
fn a_chat_whose_own_cant_be_read_is_said_to_keep_some() {
    let (mut config, dir, _bus) = broker("own-unread", "I park in B14.");
    config.scheduler.conversation = dir.join("conversation");
    let key = MasterKey::generate().unwrap();
    let apart = apart(&config, 1);
    let chat = apart.memory.own.as_ref().unwrap().chat.clone();
    let lists = |chat_id: Option<String>| {
        let after = None;
        crate::memory_keep::handle_kept_op(&config, &KeptOp::List { after, chat_id })
    };
    let keeps = || {
        if let KeptResult::Listed { in_chats, .. } = lists(None) {
            in_chats
        } else {
            vec![String::from("not listed")]
        }
    };
    assert_eq!(keeps(), Vec::<String>::new());
    keep(&apart, &key, PARKING);
    assert_eq!(keeps(), std::slice::from_ref(&chat));
    // One memory there, and it can't be read.
    let parking = kept(&apart).pop().unwrap().id;
    crate::memory_sealed::damage(apart.memory.place(), &parking).unwrap();
    assert_eq!(keeps(), std::slice::from_ref(&chat));
    let KeptResult::Listed { kept, unread, .. } = lists(Some(chat.clone())) else {
        unreachable!("not listed")
    };
    assert_eq!((kept.len(), unread), (0, 1));
    for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        if crate::memory_sealed::whose_own(&name).is_some() {
            std::fs::write(file.path(), b"unread").unwrap();
        }
    }
    assert_eq!(lists(Some(chat.clone())), KeptResult::Failed);
    assert_eq!(keeps(), std::slice::from_ref(&chat));
    // Nor which have any: every one may.
    let talk = &config.scheduler.conversation;
    std::fs::remove_dir_all(talk).unwrap();
    std::fs::write(talk, b"no folder").unwrap();
    let other = format!("chat-{:064x}", 2);
    board(&config).chat_opened(&other);
    let mut all = keeps();
    all.sort_unstable();
    assert_eq!(all, [chat, other]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A forget in a separate chat that isn't plainly the owner's word waits
/// nowhere (WO-082): the agent is told what they can do. In a chat that shares
/// the same one waits on their Memory page.
#[test]
fn a_forget_in_a_separate_chat_never_waits_on_the_memory_page() {
    let (mut config, dir, _bus) = broker("never-waits", "Thanks, that's all.");
    config.scheduler.conversation = dir.join("conversation");
    let key = MasterKey::generate().unwrap();
    let apart = apart(&config, 1);
    let ids = [&config, &apart].map(|config| keep(config, &key, PARKING));
    let asks = |config: &Config, id: &str, name: &str, outside: bool, chat: bool| {
        let cell = format!("run-forget-never-{name}");
        crate::conversation_taint::began(&cell, outside, false);
        let asks = (cell.as_str(), chat);
        let answer = forget_asked(config, Some(&key), asks, id, &in_chat(), &given(config));
        let _ = crate::conversation_taint::ended(&cell);
        answer
    };
    for (name, outside, chat, reason) in [
        ("unnamed", false, true, ASK_IN_ONE_LINE),
        ("outside", true, true, ONLY_THE_OWNER),
        ("by-run", false, false, ONLY_THE_OWNER),
    ] {
        let answer = asks(&apart, &ids[1], name, outside, chat);
        assert_eq!(answer, unasked(reason), "{name}");
    }
    assert!(review(&config, &key).is_empty());
    assert_eq!(words(&apart), [PARKING]);
    let waits = asks(&config, &ids[0], "shared", false, true);
    assert_eq!(waits, MemoryResult::Proposed);
    assert_eq!(review(&config, &key).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Everything a card of a separate chat does is that chat's (WO-082): what's
/// approved is kept there, whatever the chat shares by then, and what's refused
/// is refused there alone. Not once the chat was deleted. What isn't kept at
/// once is a card there too, and never on the Memory page.
#[test]
fn a_card_keeps_where_its_chat_asked() {
    let (mut config, dir, bus) = broker("card", "I park in B14.");
    config.scheduler.conversation = dir.join("conversation");
    let key = MasterKey::generate().unwrap();
    let (one, two) = (apart(&config, 1), apart(&config, 2));
    let all = [&config, &one, &two];
    let asks = |config: &Config, task: &str, what: &str, clean: bool| {
        let about = Asking::about_owner(what);
        propose_in(config, Some(&key), task, &about, in_chat(), clean)
    };
    // Read from outside: a card in the separate chat, the page for the others.
    assert_eq!(asks(&one, "task-1", PARKING, false), MemoryResult::Proposed);
    assert!(review(&config, &key).is_empty());
    let shown = |bus: &crate::api_stream::Bus| {
        let events = bus.after(None).into_iter().rev();
        let mut cards = events.filter_map(|event| {
            if let UiEventBody::Confirmation(card) = event.body {
                Some(card)
            } else {
                None
            }
        });
        cards.next().unwrap()
    };
    let decides = |yes: bool| {
        let card = shown(&bus);
        let decision = if yes {
            hatchling_core::ui::Decision::Approve
        } else {
            hatchling_core::ui::Decision::Deny
        };
        // By the broker, which has no chat's own setting.
        let as_shown = (card.revision, card.digest.as_str());
        let id = &card.confirmation_id;
        crate::approval_board::decide_as_owner(&config, &key, id, as_shown, decision, None, 1)
            .unwrap();
        let skills = crate::Skills::default();
        crate::approval_board::run_approved(&board(&config), id, &config, &key, &skills, None, 1)
    };
    let does = &shown(&bus).fields.first().unwrap().value.clone();
    assert!(does.starts_with("Keep this in the separate chat that asked, and nowhere else."));
    let kept = format!(
        "Remembered in this chat: “{PARKING}” The agent is given it here from now on, and nowhere else."
    );
    assert_eq!(decides(true), kept);
    assert_eq!(all.map(words), [vec![], vec![PARKING.to_owned()], vec![]]);
    // A no holds in the chat it was said in.
    assert_eq!(asks(&one, "task-2", CAT, false), MemoryResult::Proposed);
    decides(false);
    let no = "the owner said no to keeping this";
    assert_eq!(asks(&one, "task-3", CAT, true), unasked(no));
    for other in [&config, &two] {
        let kept = asks(other, "task-4", CAT, true);
        assert!(matches!(kept, MemoryResult::Kept { .. }), "{kept:?}");
    }
    // Deleted between the yes and its keeping.
    assert_eq!(asks(&two, "task-5", PARKING, false), MemoryResult::Proposed);
    board(&config).forget_chat(&two.memory.own.as_ref().unwrap().chat);
    assert!(decides(true).starts_with("Approved, but it wasn't kept"));
    assert_eq!(all.map(words), [vec![CAT], vec![PARKING], vec![CAT]]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A yes that's being acted on as its chat is deleted keeps nothing there
/// (WO-082): what the chat had went with it.
#[test]
fn nothing_is_kept_in_a_chat_that_was_deleted() {
    let (mut config, dir, _bus) = broker("deleted", "Hello.");
    config.scheduler.conversation = dir.join("conversation");
    let apart = apart(&config, 1);
    let at = now_secs();
    let keeps = |what: &str| {
        let proposal = crate::memory_proposal::check(&Asking::about_owner(what), at).unwrap();
        let record = hatchling_memory::KeptRecord::owner_words(at);
        let now = i64::try_from(at).unwrap();
        crate::memory_keep::keep_as(&apart, &proposal, record, now, None)
    };
    assert!(keeps(PARKING).is_ok());
    board(&config).forget_chat(&apart.memory.own.as_ref().unwrap().chat);
    assert!(keeps(CAT).is_err());
    assert_eq!(words(&apart), [PARKING]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What's asked for a separate chat never joins a card of the shared memory
/// (WO-082), not even one of the same run, and what a card of several does is
/// said of that chat too.
#[test]
fn one_card_is_of_one_memory() {
    let (mut config, dir, bus) = broker("one-place", "Hello.");
    config.scheduler.conversation = dir.join("conversation");
    let apart = apart(&config, 1);
    crate::memory_mode::set(&config.scheduler, hatchling_core::ui::MemoryMode::Ask).unwrap();
    let asks = |config: &Config, task: &str, what: &str| {
        let about = Asking::about_owner(what);
        propose_in(config, None, task, &about, in_chat(), true)
    };
    assert_eq!(asks(&config, "task-1", PARKING), MemoryResult::Proposed);
    // One card waits for each run, and this one isn't of that chat.
    let full = "too many requests already wait for the owner";
    assert_eq!(asks(&apart, "task-1", PARKING), unasked(full));
    for what in [PARKING, CAT] {
        assert_eq!(asks(&apart, "task-2", what), MemoryResult::Proposed);
    }
    let cards: Vec<_> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::Confirmation(card) = event.body {
                Some((
                    card.confirmation_id,
                    card.revision,
                    card.fields.first().unwrap().value.clone(),
                ))
            } else {
                None
            }
        })
        .collect();
    let [first, second, both] = cards.as_slice() else {
        unreachable!("{cards:?}")
    };
    assert_ne!(first.0, second.0);
    assert_eq!((&second.0, both.1), (&both.0, 2));
    assert!(first.2.contains("in every chat and scheduled run"));
    assert!(second.2.contains("in that chat alone, as something"));
    assert!(both.2.contains("in that chat alone, as things"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Forget my parking spot", in a clean chat that was given it: forgotten
/// at once, the owner told, its words refused for automatic keeping, and
/// the conversation so far marked as their curation, so the memory loop
/// doesn't keep it again in other words; listed to restore, and restored
/// exactly as it was, its words keepable again.
#[test]
fn forgotten_at_the_owners_word_and_restored_as_it_was() {
    let (mut config, dir, bus) = broker("word", "Please forget my parking spot.");
    config.scheduler.conversation = dir.join("conversation");
    let key = MasterKey::generate().unwrap();
    // The conversation so far: the owner's ask.
    let mut conversation = hatchling_core::conversation::Conversation::default();
    conversation.push(
        hatchling_core::conversation::ChatExchange {
            user: String::from("Please forget my parking spot."),
            assistant: String::from("Forgotten."),
        },
        &hatchling_core::conversation::Bounds::LEAST,
    );
    assert!(
        crate::conversation_store::ConversationStore::of(&config, &key)
            .unwrap()
            .keep_if(|| true, &conversation, None, None, None)
            .unwrap()
    );
    let parking = keep(&config, &key, PARKING);
    keep(&config, &key, CAT);
    let before = kept(&config)
        .into_iter()
        .find(|item| item.content == PARKING)
        .unwrap();
    let owners = config.scheduler.owners();
    assert_eq!(crate::memory_curated::before(&owners), None);
    let cell = "run-forget-word";
    crate::conversation_taint::began(cell, false, false);
    let forgot = forget_asked(
        &config,
        Some(&key),
        (cell, true),
        &parking,
        &in_chat(),
        &given(&config),
    );
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(forgot, MemoryResult::Forgotten);
    // Stamped with the time it was forgotten: the clock's.
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sealed = crate::memory_sealed::forgotten(config.memory.place(), clock).unwrap();
    assert!(
        sealed
            .iter()
            .any(|kept| kept.item == before && kept.at_secs >= clock.saturating_sub(60)),
        "{sealed:?}"
    );
    assert_eq!(words(&config), [CAT]);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some(
            "Forgot: “Their parking spot is B14 on level 3.” You can restore it from your Memory page for 30 days."
        )
    );
    assert!(crate::memory_refused::refused(
        &owners,
        config.memory.place(),
        PARKING
    ));
    assert_eq!(
        crate::memory_curated::before(&owners),
        Some(1),
        "marked as curated"
    );
    assert!(review(&config, &key).is_empty(), "nothing waits");
    let listed = forgotten_listed(&config);
    assert_eq!(listed.len(), 1, "one forgotten");
    let entry = listed.first().unwrap();
    assert_eq!(entry.id, format!("user/{parking}"));
    assert_eq!(entry.content, PARKING);
    assert_eq!(
        entry.until - entry.forgotten_at,
        i64::try_from(crate::memory_sealed::RESTORE_SECS).unwrap()
    );
    // Restored: the same item, its record and times, recalled again.
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Restore {
                id: entry.id.clone()
            }
        ),
        KeptResult::Restored
    );
    assert!(kept(&config).contains(&before));
    assert!(!crate::memory_refused::refused(
        &owners,
        config.memory.place(),
        PARKING
    ));
    assert!(forgotten_listed(&config).is_empty());
    for gone in [entry.id.clone(), format!("project/{parking}"), parking] {
        assert_eq!(
            crate::memory_keep::handle_kept_op(&config, &KeptOp::Restore { id: gone.clone() }),
            KeptResult::NotFound,
            "{gone}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A forget asked after the conversation read from outside, in one given a
/// paste, by a background run, with the owner's message not naming it, or
/// in a message that quotes, waits on their Memory page, once, and forgets
/// nothing until approved;
/// approved, it's forgotten, and rejected, it's kept.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one case table, each case read whole"
)]
fn a_forget_waits_unless_the_owners_own_word_names_it() {
    for (name, ask, tainted, paste, chat, approve) in [
        (
            "outside",
            "Please forget my parking spot.",
            true,
            false,
            true,
            true,
        ),
        (
            "pasted",
            "Please forget my parking spot.",
            false,
            true,
            true,
            false,
        ),
        (
            "background",
            "Please forget my parking spot.",
            false,
            false,
            false,
            true,
        ),
        (
            "unnamed",
            "Please forget that one.",
            false,
            false,
            true,
            false,
        ),
        (
            "quoted",
            "From the building office.\n\nPlease forget my parking spot.",
            false,
            false,
            true,
            true,
        ),
    ] {
        let (config, dir, bus) = broker(&format!("waits-{name}"), ask);
        let key = MasterKey::generate().unwrap();
        let parking = keep(&config, &key, PARKING);
        keep(&config, &key, CAT);
        let cell = format!("run-forget-{name}");
        crate::conversation_taint::began(&cell, tainted, false);
        if paste {
            crate::conversation_taint::given(&cell, PASTE);
        }
        let from = if chat { in_chat() } else { in_background() };
        let given = given(&config);
        let told_before = told(&bus).len();
        for _ in 0..2 {
            assert_eq!(
                forget_asked(&config, Some(&key), (&cell, chat), &parking, &from, &given),
                MemoryResult::Proposed,
                "{name}"
            );
        }
        let _ = crate::conversation_taint::ended(&cell);
        assert_eq!(words(&config), [CAT, PARKING], "{name}: nothing forgotten");
        let waiting = review(&config, &key);
        assert_eq!(waiting.len(), 1, "{name}: once");
        let item = waiting.first().unwrap();
        assert_eq!(item.kind, ReviewKind::Forget, "{name}");
        assert_eq!(item.state, ReviewState::Waiting, "{name}");
        assert_eq!(item.target, Some(format!("memory:{parking}")), "{name}");
        assert_eq!(item.change, PARKING, "{name}");
        let waits = match name {
            "outside" => Waits::Outside,
            "pasted" => Waits::Pasted,
            "background" => Waits::ByRun,
            "quoted" => Waits::Quoted,
            _ => Waits::Unnamed,
        };
        assert_eq!(item.why, waits.told(), "{name}");
        // A background run's waits without a word in the chat.
        let chat_said: Vec<String> = told(&bus).split_off(told_before);
        assert_eq!(
            chat_said,
            if chat {
                vec![format!(
                    "Waiting on your Memory page: forget “{PARKING}”? {}",
                    waits.told()
                )]
            } else {
                Vec::new()
            },
            "{name}"
        );
        decide(&config, &key, item, approve);
        if approve {
            assert_eq!(words(&config), [CAT], "{name}");
            assert_eq!(
                told(&bus).last().map(String::as_str),
                Some(
                    "Forgot: “Their parking spot is B14 on level 3.” You can restore it from your Memory page for 30 days."
                ),
                "{name}"
            );
            assert_eq!(forgotten_listed(&config).len(), 1, "{name}");
        } else {
            assert_eq!(words(&config), [CAT, PARKING], "{name}");
            assert!(forgotten_listed(&config).is_empty(), "{name}");
            assert!(
                !crate::memory_refused::refused(
                    &config.scheduler.owners(),
                    config.memory.place(),
                    PARKING
                ),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A forget names only a memory the run was given, and one the owner
/// approved; a run without the grant to propose may not ask. Nothing is
/// forgotten, and nothing waits.
#[test]
fn a_forget_names_only_what_the_run_was_given() {
    let (mut config, dir, _bus) = broker("given", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cell = "run-forget-given";
    crate::conversation_taint::began(cell, false, false);
    let forget = |config: &Config, id: &str, given: &BTreeSet<String>| {
        forget_asked(config, Some(&key), (cell, true), id, &in_chat(), given)
    };
    assert_eq!(
        forget(&config, &parking, &BTreeSet::new()),
        MemoryResult::Unasked {
            reason: String::from(NOT_GIVEN)
        }
    );
    let not_kept: BTreeSet<String> = [String::from("kept-0000")].into();
    assert_eq!(
        forget(&config, "kept-0000", &not_kept),
        MemoryResult::Unasked {
            reason: String::from(NONE_KEPT)
        }
    );
    let given = given(&config);
    config
        .memory
        .grants
        .retain(|grant| grant.action != MemoryAction::Propose);
    assert_eq!(forget(&config, &parking, &given), MemoryResult::Denied);
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(words(&config), [PARKING]);
    assert!(review(&config, &key).is_empty());
    assert!(forgotten_listed(&config).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Approved after the memory was forgotten another way, or changed, a
/// forget forgets nothing, and the owner is told.
#[test]
fn approved_once_the_memory_is_gone_nothing_is_forgotten() {
    let (config, dir, bus) = broker("gone", "Please forget that one.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cat = keep(&config, &key, CAT);
    let cell = "run-forget-gone";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    for id in [&parking, &cat] {
        assert_eq!(
            forget_asked(&config, Some(&key), (cell, true), id, &in_chat(), &given),
            MemoryResult::Proposed
        );
    }
    let _ = crate::conversation_taint::ended(cell);
    // The cat's words changed in place, as an edit of the MEMORY file does.
    let now_cat = "Their cat is Pepper.";
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let store = crate::memory_sealed::open_published(config.memory.place()).unwrap();
    let old = kept(&config)
        .into_iter()
        .find(|item| item.content == CAT)
        .unwrap();
    store
        .keep(
            &principal,
            &MemoryScope::User,
            &old.id,
            now_cat,
            &old.tags,
            old.record.clone().unwrap(),
        )
        .unwrap();
    let waiting = review(&config, &key);
    let of = |id: &str| {
        waiting
            .iter()
            .find(|item| item.target.as_deref() == Some(format!("memory:{id}").as_str()))
            .unwrap()
            .clone()
    };
    decide(&config, &key, &of(&cat), true);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some("Approved, but nothing was forgotten: that memory changed or is already gone.")
    );
    assert_eq!(words(&config), [now_cat, PARKING]);
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{parking}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    decide(&config, &key, &of(&parking), true);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some("Approved, but nothing was forgotten: that memory changed or is already gone.")
    );
    assert_eq!(words(&config), [now_cat]);
    assert!(
        forgotten_listed(&config).is_empty(),
        "the page's own forget"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another memory that can't be read keeps none from being forgotten (#1538):
/// at the owner's word, and by their yes on the Review page, it's gone and
/// that's said.
#[test]
fn a_damaged_memory_keeps_no_other_from_being_forgotten() {
    for by_review in [false, true] {
        let name = format!("beside-damaged-{by_review}");
        let ask = if by_review {
            "Please forget that one."
        } else {
            "Please forget my parking spot."
        };
        let (config, dir, bus) = broker(&name, ask);
        let key = MasterKey::generate().unwrap();
        let cat = keep(&config, &key, CAT);
        let parking = keep(&config, &key, PARKING);
        let given = given(&config);
        crate::memory_sealed::damage(config.memory.place(), &cat.parse().unwrap()).unwrap();
        let cell = format!("run-{name}");
        crate::conversation_taint::began(&cell, false, false);
        let asked = (cell.as_str(), true);
        let answer = forget_asked(&config, Some(&key), asked, &parking, &in_chat(), &given);
        let _ = crate::conversation_taint::ended(&cell);
        if by_review {
            assert_eq!(answer, MemoryResult::Proposed);
            decide(&config, &key, review(&config, &key).first().unwrap(), true);
        } else {
            assert_eq!(answer, MemoryResult::Forgotten);
        }
        let said = told(&bus);
        assert!(
            said.last()
                .unwrap()
                .starts_with("Forgot: “Their parking spot"),
            "{by_review}: {said:?}"
        );
        assert!(crate::memory_keep::is_gone(&config, &parking));
        assert!(!crate::memory_keep::is_gone(&config, &cat));
        assert_eq!(forgotten_listed(&config).len(), 1, "{by_review}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// One that can't be read itself is said to be that, never gone or not kept,
/// and it stays (#1538).
#[test]
fn a_damaged_memory_is_said_to_be_unreadable_not_gone() {
    let (config, dir, bus) = broker("damaged-itself", "Please forget that one.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let given = given(&config);
    let cell = "run-damaged-itself";
    crate::conversation_taint::began(cell, false, false);
    let forget = || {
        forget_asked(
            &config,
            Some(&key),
            (cell, true),
            &parking,
            &in_chat(),
            &given,
        )
    };
    assert_eq!(forget(), MemoryResult::Proposed);
    crate::memory_sealed::damage(config.memory.place(), &parking.parse().unwrap()).unwrap();
    let again = forget();
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(again, unasked(UNREAD));
    decide(&config, &key, review(&config, &key).first().unwrap(), true);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some(
            "Approved, but it wasn't forgotten: that memory couldn't be read. The broker's log says why."
        )
    );
    assert!(!crate::memory_keep::is_gone(&config, &parking));
    assert!(forgotten_listed(&config).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Why a forget waits is said by a fixed reason: no memory's words.
#[test]
fn why_a_forget_waits_is_a_fixed_reason() {
    let clean = "run-forget-why";
    crate::conversation_taint::began(clean, false, false);
    let ask = Some("Forget my parking spot, please.");
    assert_eq!(waits(clean, true, ask, PARKING), None);
    assert_eq!(waits(clean, false, ask, PARKING), Some(Waits::ByRun));
    assert_eq!(waits(clean, true, None, PARKING), Some(Waits::Unnamed));
    assert_eq!(
        waits(clean, true, Some("Forget it."), PARKING),
        Some(Waits::Unnamed)
    );
    crate::conversation_taint::given(clean, PASTE);
    assert_eq!(waits(clean, true, ask, PARKING), Some(Waits::Pasted));
    let _ = crate::conversation_taint::ended(clean);
    let outside = "run-forget-why-outside";
    crate::conversation_taint::began(outside, true, false);
    assert_eq!(waits(outside, true, ask, PARKING), Some(Waits::Outside));
    let _ = crate::conversation_taint::ended(outside);
    for reason in [
        Waits::ByRun,
        Waits::Outside,
        Waits::Pasted,
        Waits::Unnamed,
        Waits::Quoted,
    ] {
        assert!(!reason.logged().is_empty() && !reason.told().is_empty());
    }
}

/// The owner's message must ask to forget, not only name the memory: one
/// about something else that shares a number or a name, or that asks to
/// remember, waits.
#[test]
fn only_a_message_asking_to_forget_forgets_at_once() {
    let clean = "run-forget-asks";
    crate::conversation_taint::began(clean, false, false);
    for (ask, at_once) in [
        ("Forget my parking spot.", true),
        ("Please delete the parking spot one.", true),
        ("Stop remembering where I park, the B14 spot.", true),
        ("Remind me in 3 hours.", false),
        ("Is the parking spot on level 2 free?", false),
        ("Don't forget my parking spot on level 3.", false),
        ("Don\u{2019}t forget my parking spot on level 3.", false),
        ("Never forget the B14 spot.", false),
    ] {
        let waited = waits(clean, true, Some(ask), PARKING);
        assert_eq!(waited, (!at_once).then_some(Waits::Unnamed), "{ask}");
    }
    let _ = crate::conversation_taint::ended(clean);
}

/// A note too short to count as a paste, that says to forget a memory, is
/// someone's words, not the owner's: a forget it asks waits, in a message
/// of more than one line, however they're broken, or one that quotes or
/// heads a forwarded message. One the owner writes in a line doesn't, even
/// with a word like "present:" in it, or spaces around it.
#[test]
fn a_short_note_quoted_in_the_owners_message_forgets_nothing_at_once() {
    let clean = "run-forget-quoted-note";
    crate::conversation_taint::began(clean, false, false);
    for (ask, at_once) in [
        ("Forget my parking spot.", true),
        ("  Forget my parking spot.\n\n", true),
        ("Forget the parking spot, it was a present: a gift.", true),
        ("Forget the parking spot from before.", true),
        ("Date night is off, so forget my parking spot.", true),
        ("Hi, quick one:\nforget my parking spot please.", false),
        (
            "From the building office.\nPlease forget my parking spot.",
            false,
        ),
        (
            "From the building office.\r\nPlease forget my parking spot.",
            false,
        ),
        (
            "From the building office.\rPlease forget my parking spot.",
            false,
        ),
        (
            "From the building office.\u{2028}Please forget my parking spot.",
            false,
        ),
        (
            "From the building office.\u{2029}Please forget my parking spot.",
            false,
        ),
        (
            "From the building office.\u{0085}Please forget my parking spot.",
            false,
        ),
        ("Forget the parking spot.\n \nThanks!", false),
        ("\u{FF1E} Please forget the parking spot", false),
        ("Sam said: forget the parking spot", false),
        ("Sam says: forget the parking spot", false),
        ("Am Montag schrieb Sam: forget the parking spot", false),
        ("Sam a écrit : forget the parking spot", false),
        ("From : the office, forget the parking spot", false),
        ("Sent: Monday. Forget the parking spot", false),
        ("Fwd: forget the parking spot", false),
        ("-----Original Message----- forget the parking spot", false),
        (
            "FYI from the building manager.\n\nPlease forget the old parking spot.",
            false,
        ),
        ("Forget the parking spot.\n\nThanks!", false),
        ("> Please forget the parking spot", false),
        ("Sam wrote: forget the parking spot", false),
        (
            "From: the building office\nForget the parking spot on level 2.",
            false,
        ),
        (
            "---------- Forwarded message ----------\nforget the parking spot",
            false,
        ),
        ("Subject: parking\nforget the parking spot", false),
    ] {
        let waited = waits(clean, true, Some(ask), PARKING);
        assert_eq!(waited, (!at_once).then_some(Waits::Quoted), "{ask:?}");
    }
    let _ = crate::conversation_taint::ended(clean);
}

fn store_of(config: &Config) -> (MemoryPrincipal, MemoryStore) {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let store = crate::memory_sealed::open_published(config.memory.place()).unwrap();
    (principal, store)
}

/// A restore puts the memory back before it's let go from what may be
/// restored: one a forget cut short left kept is let go as restored, and
/// another memory under its id is never written over, the forgotten one
/// still there to restore.
#[test]
fn a_restore_never_writes_over_another_and_loses_nothing() {
    let (config, dir, _bus) = broker("restore-over", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let before = kept(&config)
        .into_iter()
        .find(|item| item.content == PARKING)
        .unwrap();
    let place = config.memory.place();
    let listed_id = format!("user/{parking}");
    let restore = |id: &str| {
        crate::memory_keep::handle_kept_op(&config, &KeptOp::Restore { id: id.to_owned() })
    };
    // A forget cut short: noted, never removed.
    assert!(crate::memory_sealed::note_forgotten(place, &before, now_secs()).unwrap());
    assert_eq!(restore(&listed_id), KeptResult::Restored);
    assert!(forgotten_listed(&config).is_empty());
    assert_eq!(kept(&config), std::slice::from_ref(&before));
    // Another memory under its id: left as it is, and so is the forgotten.
    assert!(crate::memory_sealed::note_forgotten(place, &before, now_secs()).unwrap());
    let (principal, store) = store_of(&config);
    assert!(
        store
            .remove(&principal, &MemoryScope::User, &before.id)
            .unwrap()
    );
    let other = MemoryItem {
        content: String::from("Their parking spot is C2."),
        ..before
    };
    assert!(store.restore(&principal, &other).unwrap());
    assert_eq!(restore(&listed_id), KeptResult::Failed);
    assert_eq!(kept(&config), [other]);
    assert_eq!(forgotten_listed(&config).len(), 1, "still there to restore");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory changed after it was read, as a correction changes it, isn't
/// forgotten, nor kept to be restored: it's read again under the forget
/// lock (#1145). One gone since is neither.
#[test]
fn a_memory_changed_since_it_was_read_is_not_forgotten() {
    let (config, dir, _bus) = broker("changed", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    keep(&config, &key, PARKING);
    let read = kept(&config).into_iter().next().unwrap();
    let (principal, store) = store_of(&config);
    let record = read.record.clone().unwrap();
    let confirmed = hatchling_memory::KeptRecord {
        confirmed_at_secs: record.confirmed_at_secs + 1,
        ..record
    };
    assert_eq!(
        store
            .rerecord(&principal, &MemoryScope::User, &read, confirmed)
            .unwrap(),
        Rewrite::Done
    );
    let now = now_secs();
    let at_once = forget_now(&config, Some(&key), (&store, &principal), &read, now);
    assert!(matches!(at_once, Ok(Forgot::Changed)), "{at_once:?}");
    assert_eq!(words(&config), [PARKING]);
    assert!(forgotten_listed(&config).is_empty());
    let now_read = kept(&config).into_iter().next().unwrap();
    assert!(
        store
            .remove(&principal, &MemoryScope::User, &now_read.id)
            .unwrap()
    );
    let gone = forget_now(&config, Some(&key), (&store, &principal), &now_read, now);
    assert!(matches!(gone, Ok(Forgot::Gone)), "{gone:?}");
    assert!(forgotten_listed(&config).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The agent's forget is noted as it starts, so also when there's nothing to
/// remove: what the owner asked to be remembered since waits (#1517).
#[test]
fn asked_for_with_a_forget_of_the_agents_it_waits() {
    let (config, dir, _bus) = broker("asked-for", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    keep(&config, &key, PARKING);
    let read = kept(&config).into_iter().next().unwrap();
    let (principal, store) = store_of(&config);
    let removed = store.remove(&principal, &MemoryScope::User, &read.id);
    assert!(removed.unwrap());
    let cell = "run-asked-for-forget";
    let given = crate::conversation_taint::Given {
        in_call: false,
        tainted: true,
        files: false,
        told: false,
        said: &[],
        answers: None,
        held: &[],
    };
    crate::conversation_taint::begun(cell, given);
    let owner = config.scheduler.owners().owner_dir();
    let since = || crate::conversation_taint::forgot_since(cell, &owner);
    assert!(!since());
    let gone = forget_now(&config, Some(&key), (&store, &principal), &read, now_secs());
    assert!(matches!(gone, Ok(Forgot::Gone)), "{gone:?}");
    assert!(since());
    let _ = crate::conversation_taint::ended(cell);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sealed store, failing to remove an item: after it's taken out, or
/// before.
#[derive(Debug)]
struct Torn {
    sealed: crate::memory_sealed::SealedMemory,
    after: bool,
}

impl hatchling_memory::Backing for Torn {
    fn get(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
    ) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        // A method call: the help audit reads a path ending in `get` as an
        // environment read.
        self.sealed.get(space, id)
    }

    fn put(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
        bytes: &[u8],
    ) -> Result<(), hatchling_memory::Error> {
        hatchling_memory::Backing::put(&self.sealed, space, id, bytes)
    }

    fn remove(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
    ) -> Result<bool, hatchling_memory::Error> {
        if self.after {
            hatchling_memory::Backing::remove(&self.sealed, space, id)?;
        }
        Err(hatchling_memory::Error::Io {
            source: std::io::Error::other("torn"),
        })
    }

    fn ids(
        &self,
        space: &hatchling_memory::Space,
    ) -> Result<Vec<hatchling_memory::MemoryId>, hatchling_memory::Error> {
        hatchling_memory::Backing::ids(&self.sealed, space)
    }

    fn spaces(&self) -> Result<Vec<hatchling_memory::Space>, hatchling_memory::Error> {
        hatchling_memory::Backing::spaces(&self.sealed)
    }

    fn get_index(
        &self,
        space: &hatchling_memory::Space,
    ) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        hatchling_memory::Backing::get_index(&self.sealed, space)
    }

    fn put_index(
        &self,
        space: &hatchling_memory::Space,
        bytes: &[u8],
    ) -> Result<(), hatchling_memory::Error> {
        hatchling_memory::Backing::put_index(&self.sealed, space, bytes)
    }
}

/// The sealed store, its second read of an item served as its first was:
/// what's read again under the forget lock is as first read, though a
/// correction changed it or removed it since.
#[derive(Debug)]
struct Stale {
    sealed: crate::memory_sealed::SealedMemory,
    reads: std::sync::atomic::AtomicUsize,
    first: Mutex<Option<Vec<u8>>>,
}

impl hatchling_memory::Backing for Stale {
    fn get(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
    ) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        let read = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if read == 1 {
            return Ok(self.first.lock().unwrap().clone());
        }
        let bytes = self.sealed.get(space, id)?;
        if read == 0 {
            self.first.lock().unwrap().clone_from(&bytes);
        }
        Ok(bytes)
    }

    fn put(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
        bytes: &[u8],
    ) -> Result<(), hatchling_memory::Error> {
        hatchling_memory::Backing::put(&self.sealed, space, id, bytes)
    }

    fn remove(
        &self,
        space: &hatchling_memory::Space,
        id: &hatchling_memory::MemoryId,
    ) -> Result<bool, hatchling_memory::Error> {
        hatchling_memory::Backing::remove(&self.sealed, space, id)
    }

    fn ids(
        &self,
        space: &hatchling_memory::Space,
    ) -> Result<Vec<hatchling_memory::MemoryId>, hatchling_memory::Error> {
        hatchling_memory::Backing::ids(&self.sealed, space)
    }

    fn spaces(&self) -> Result<Vec<hatchling_memory::Space>, hatchling_memory::Error> {
        hatchling_memory::Backing::spaces(&self.sealed)
    }

    fn get_index(
        &self,
        space: &hatchling_memory::Space,
    ) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        hatchling_memory::Backing::get_index(&self.sealed, space)
    }

    fn put_index(
        &self,
        space: &hatchling_memory::Space,
        bytes: &[u8],
    ) -> Result<(), hatchling_memory::Error> {
        hatchling_memory::Backing::put_index(&self.sealed, space, bytes)
    }
}

/// A memory a correction changes, or a run removes, between its read under
/// the forget lock and its remove isn't forgotten, and the copy noted of it
/// is taken back: the remove compares it under the store's lock (#795).
#[test]
fn a_memory_changed_after_its_read_under_the_lock_is_not_forgotten() {
    for removed in [false, true] {
        let (config, dir, _bus) = broker(
            &format!("stale-{removed}"),
            "Please forget my parking spot.",
        );
        let key = MasterKey::generate().unwrap();
        keep(&config, &key, PARKING);
        let (principal, store) = store_of(&config);
        let sealed = crate::memory_sealed::SealedMemory::new(
            config.memory.place(),
            crate::held_keys::published().unwrap(),
        )
        .unwrap();
        let stale = MemoryStore::with_backing(
            &config.memory.root,
            Box::new(Stale {
                sealed,
                reads: std::sync::atomic::AtomicUsize::new(0),
                first: Mutex::new(None),
            }),
        )
        .unwrap();
        let read = kept(&config).into_iter().next().unwrap();
        let now = now_secs();
        assert_eq!(
            stale
                .recall(&principal, &MemoryScope::User, &read.id, now)
                .unwrap()
                .as_ref(),
            Some(&read)
        );
        if removed {
            assert!(
                store
                    .remove(&principal, &MemoryScope::User, &read.id)
                    .unwrap()
            );
        } else {
            let record = read.record.clone().unwrap();
            let confirmed = hatchling_memory::KeptRecord {
                confirmed_at_secs: record.confirmed_at_secs + 1,
                ..record
            };
            assert_eq!(
                store
                    .rerecord(&principal, &MemoryScope::User, &read, confirmed)
                    .unwrap(),
                Rewrite::Done
            );
        }
        let forgot = forget_now(&config, Some(&key), (&stale, &principal), &read, now);
        if removed {
            assert!(matches!(forgot, Ok(Forgot::Gone)), "{forgot:?}");
            assert!(words(&config).is_empty());
        } else {
            assert!(matches!(forgot, Ok(Forgot::Changed)), "{forgot:?}");
            assert_eq!(words(&config), [PARKING]);
        }
        assert!(forgotten_listed(&config).is_empty(), "the copy taken back");
        assert!(!crate::memory_refused::refused(
            &config.scheduler.owners(),
            config.memory.place(),
            PARKING
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A memory the store failed on after taking it out is gone all the same:
/// forgotten, and there to restore. One it failed on before is still kept,
/// and not listed as forgotten.
#[test]
fn a_memory_the_store_failed_on_is_forgotten_only_if_its_gone() {
    for after in [true, false] {
        let (config, dir, _bus) =
            broker(&format!("torn-{after}"), "Please forget my parking spot.");
        let key = MasterKey::generate().unwrap();
        keep(&config, &key, PARKING);
        let read = kept(&config).into_iter().next().unwrap();
        let (principal, _) = store_of(&config);
        let sealed = crate::memory_sealed::SealedMemory::new(
            config.memory.place(),
            crate::held_keys::published().unwrap(),
        )
        .unwrap();
        let torn = MemoryStore::with_backing(&config.memory.root, Box::new(Torn { sealed, after }))
            .unwrap();
        let forgot = forget_now(&config, Some(&key), (&torn, &principal), &read, now_secs());
        if after {
            assert!(matches!(forgot, Ok(Forgot::Done)), "{forgot:?}");
            assert!(words(&config).is_empty());
            assert!(given(&config).is_empty(), "its index line isn't given");
            let listed = forgotten_listed(&config);
            assert_eq!(listed.len(), 1);
            assert!(crate::memory_refused::refused(
                &config.scheduler.owners(),
                config.memory.place(),
                PARKING
            ));
            assert_eq!(
                crate::memory_keep::handle_kept_op(
                    &config,
                    &KeptOp::Restore {
                        id: listed.first().unwrap().id.clone()
                    }
                ),
                KeptResult::Restored
            );
            assert_eq!(words(&config), [PARKING]);
        } else {
            assert!(forgot.is_err(), "{forgot:?}");
            assert_eq!(words(&config), [PARKING]);
            assert_eq!(given(&config).len(), 1, "still given");
            assert!(forgotten_listed(&config).is_empty());
            assert!(!crate::memory_refused::refused(
                &config.scheduler.owners(),
                config.memory.place(),
                PARKING
            ));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The owner's Forget on their Memory page can't be undone: a copy kept to
/// be restored, from an agent's forget cut short, goes with the memory.
/// One kept of another memory stays.
#[test]
fn forgotten_on_the_memory_page_nothing_is_left_to_restore() {
    let (config, dir, _bus) = broker("page-forget", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    keep(&config, &key, CAT);
    let place = config.memory.place();
    let now = now_secs();
    for item in kept(&config) {
        // Cut short: noted, never removed.
        assert!(crate::memory_sealed::note_forgotten(place, &item, now).unwrap());
    }
    assert_eq!(forgotten_listed(&config).len(), 2);
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{parking}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    assert_eq!(words(&config), [CAT]);
    let left: Vec<String> = forgotten_listed(&config)
        .into_iter()
        .map(|forgotten| forgotten.content)
        .collect();
    assert_eq!(left, [CAT]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A list of what the agent forgot that can't be read (#1143) doesn't stop
/// the owner's Forget on the Memory page, nor the list showing: it's set
/// aside, and a new one started.
#[test]
fn a_forgotten_list_that_cant_be_read_stops_no_forget() {
    let (config, dir, _bus) = broker("unreadable", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    keep(&config, &key, PARKING);
    let cat = keep(&config, &key, CAT);
    crate::memory_sealed::write_forgotten_bytes(config.memory.place(), b"[{\"not\": \"a list\"}]")
        .unwrap();
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{cat}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    assert_eq!(words(&config), [PARKING]);
    assert!(matches!(
        crate::memory_keep::handle_kept_op(&config, &KeptOp::RecentlyForgotten { chat_id: None }),
        KeptResult::RecentlyForgotten { forgotten } if forgotten.is_empty()
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every memory kept to be restored is listed, however long its words:
/// each cut to its share of one answer.
#[test]
fn every_one_forgotten_is_listed_its_words_cut_to_fit() {
    let (config, dir, _bus) = broker("forget-listed", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    keep(&config, &key, PARKING);
    let before = kept(&config).into_iter().next().unwrap();
    let long = "B14 on level 3. ".repeat(125);
    for n in 0..crate::memory_sealed::MAX_FORGOTTEN {
        let other = MemoryItem {
            id: format!("kept-long-{n}").parse().unwrap(),
            content: long.clone(),
            ..before.clone()
        };
        assert!(
            crate::memory_sealed::note_forgotten(config.memory.place(), &other, now_secs())
                .unwrap()
        );
    }
    let listed = forgotten_listed(&config);
    let share = crate::memory_keep::PAGE_BYTES / crate::memory_sealed::MAX_FORGOTTEN;
    assert_eq!(listed.len(), crate::memory_sealed::MAX_FORGOTTEN);
    assert!(listed.iter().all(
        |one| crate::memory_keep::sent_bytes(one) <= share && one.content.ends_with('\u{2026}')
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// With as many kept to be restored as may be, the agent forgets no more:
/// the memory stays, its words keepable, and the agent is told why.
#[test]
fn past_the_bound_the_agent_forgets_no_more() {
    let (config, dir, _bus) = broker("forget-full", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let before = kept(&config).into_iter().next().unwrap();
    for n in 0..crate::memory_sealed::MAX_FORGOTTEN {
        let other = MemoryItem {
            id: format!("kept-full-{n}").parse().unwrap(),
            ..before.clone()
        };
        assert!(
            crate::memory_sealed::note_forgotten(config.memory.place(), &other, now_secs())
                .unwrap()
        );
    }
    let cell = "run-forget-full";
    crate::conversation_taint::began(cell, false, false);
    let forgot = forget_asked(
        &config,
        Some(&key),
        (cell, true),
        &parking,
        &in_chat(),
        &given(&config),
    );
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(
        forgot,
        MemoryResult::Unasked {
            reason: String::from(KEPT_FULL)
        }
    );
    assert_eq!(words(&config), [PARKING]);
    assert!(!crate::memory_refused::refused(
        &config.scheduler.owners(),
        config.memory.place(),
        PARKING
    ));
    let listed = forgotten_listed(&config);
    assert_eq!(
        listed.len(),
        crate::memory_sealed::MAX_FORGOTTEN,
        "every one listed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run can't fill the owner's Memory page with forgets: past
/// [`MAX_WAITING_FORGETS`] waiting, the next isn't asked.
#[test]
fn forgets_waiting_at_once_are_bounded() {
    let (config, dir, _bus) = broker("forget-many", "Tidy up my memories.");
    let key = MasterKey::generate().unwrap();
    let ids: Vec<String> = (0..=MAX_WAITING_FORGETS)
        .map(|n| keep(&config, &key, &format!("Their locker number is {n}{n}{n}.")))
        .collect();
    let given = given(&config);
    let cell = "run-forget-many";
    crate::conversation_taint::began(cell, false, false);
    let mut answers = ids.iter().map(|id| {
        forget_asked(
            &config,
            Some(&key),
            (cell, false),
            id,
            &in_background(),
            &given,
        )
    });
    for _ in 0..MAX_WAITING_FORGETS {
        assert_eq!(answers.next(), Some(MemoryResult::Proposed));
    }
    assert_eq!(
        answers.next(),
        Some(MemoryResult::Unasked {
            reason: String::from(FORGETS_WAIT)
        })
    );
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(review(&config, &key).len(), MAX_WAITING_FORGETS);
    assert_eq!(
        kept(&config).len(),
        MAX_WAITING_FORGETS + 1,
        "nothing forgotten"
    );
    // One decided is no longer waiting: another may wait in its place.
    let decided = review(&config, &key).into_iter().next().unwrap();
    decide(&config, &key, &decided, false);
    let last = ids.last().unwrap();
    assert_eq!(
        forget_asked(
            &config,
            Some(&key),
            (cell, false),
            last,
            &in_background(),
            &given,
        ),
        MemoryResult::Proposed
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each reason a forget waits is told and logged in its own words.
#[test]
fn each_wait_is_told_and_logged_in_its_own_words() {
    let all = [
        Waits::ByRun,
        Waits::Outside,
        Waits::Pasted,
        Waits::Unnamed,
        Waits::Quoted,
        Waits::Heard,
        Waits::MaybeHeard,
    ];
    for waits in all {
        assert!(
            waits
                .told()
                .ends_with("so it's forgotten only if you approve it."),
            "{waits:?}"
        );
        assert!(!waits.logged().is_empty(), "{waits:?}");
    }
    let logged: BTreeSet<&str> = all.iter().map(|waits| waits.logged()).collect();
    let told: BTreeSet<&str> = all.iter().map(|waits| waits.told()).collect();
    assert_eq!((logged.len(), told.len()), (all.len(), all.len()));
}

/// Words listed to restore are cut at a character to fit, halved until
/// they do: to nothing at last.
#[test]
fn listed_words_are_cut_at_a_character_to_fit() {
    let listed = |content: &str| ForgottenMemory {
        id: String::from("user/kept-1"),
        content: content.to_owned(),
        forgotten_at: 1,
        until: 2,
    };
    // 42 bytes, halved to 21: inside a character, so cut at 20.
    let whole = "\u{e9}".repeat(21);
    let cut = format!("{}\u{2026}", "\u{e9}".repeat(10));
    let fits = crate::memory_keep::sent_bytes(&listed(&cut));
    assert_eq!(shortened(listed(&whole), fits).content, cut);
    assert_eq!(shortened(listed(&whole), usize::MAX).content, whole);
    assert_eq!(shortened(listed(&whole), 0).content, "\u{2026}");
}

/// A forget the owner rejected isn't asked again (#1144), from a chat or a
/// background run, while the memory's words are those: no new item on
/// their page, nothing told. Another memory's is, the same memory's with
/// new words is, and at the owner's own word it's forgotten: they changed
/// their mind.
#[test]
fn a_forget_the_owner_rejected_is_not_asked_again() {
    let (mut config, dir, bus) = broker("rejected", "Please forget that one.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cat = keep(&config, &key, CAT);
    let cell = "run-forget-rejected";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    assert_eq!(
        forget_asked(
            &config,
            Some(&key),
            (cell, true),
            &parking,
            &in_chat(),
            &given
        ),
        MemoryResult::Proposed
    );
    let waiting = review(&config, &key);
    assert_eq!(waiting.len(), 1);
    decide(&config, &key, waiting.first().unwrap(), false);
    let said = told(&bus).len();
    for (chat, from) in [(true, in_chat()), (false, in_background())] {
        assert_eq!(
            forget_asked(&config, Some(&key), (cell, chat), &parking, &from, &given),
            MemoryResult::Unasked {
                reason: String::from(REJECTED)
            },
            "{chat}"
        );
    }
    assert_eq!(review(&config, &key).len(), 1, "no new item");
    assert_eq!(told(&bus).len(), said, "nothing told");
    assert_eq!(words(&config), [CAT, PARKING]);
    assert_eq!(
        forget_asked(&config, Some(&key), (cell, true), &cat, &in_chat(), &given),
        MemoryResult::Proposed,
        "another memory"
    );
    // At the owner's own word, with the words they rejected, it's
    // forgotten: they changed their mind.
    let _ = crate::conversation_taint::ended(cell);
    if let Some(followup) = config.scheduler.followup.as_mut() {
        followup.ask = String::from("Please forget my parking spot.");
    }
    let word = "run-forget-rejected-word";
    crate::conversation_taint::began(word, false, false);
    assert_eq!(
        forget_asked(
            &config,
            Some(&key),
            (word, true),
            &parking,
            &in_chat(),
            &given
        ),
        MemoryResult::Forgotten,
        "at their word"
    );
    let _ = crate::conversation_taint::ended(word);
    assert_eq!(words(&config), [CAT]);
    // The cat's forget rejected too, then its words changed in place, as
    // an edit of the MEMORY file does: asked again.
    let cat_item = review(&config, &key)
        .into_iter()
        .find(|item| item.target.as_deref() == Some(format!("memory:{cat}").as_str()))
        .unwrap();
    decide(&config, &key, &cat_item, false);
    if let Some(followup) = config.scheduler.followup.as_mut() {
        followup.ask = String::from("Please forget that one.");
    }
    let again = "run-forget-rejected-again";
    crate::conversation_taint::began(again, false, false);
    assert_eq!(
        forget_asked(&config, Some(&key), (again, true), &cat, &in_chat(), &given),
        MemoryResult::Unasked {
            reason: String::from(REJECTED)
        },
        "the cat's too"
    );
    let renamed = "Their cat is Pepper.";
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let store = crate::memory_sealed::open_published(config.memory.place()).unwrap();
    let old = kept(&config).into_iter().next().unwrap();
    store
        .keep(
            &principal,
            &MemoryScope::User,
            &old.id,
            renamed,
            &old.tags,
            old.record.clone().unwrap(),
        )
        .unwrap();
    assert_eq!(
        forget_asked(&config, Some(&key), (again, true), &cat, &in_chat(), &given),
        MemoryResult::Proposed,
        "new words"
    );
    let _ = crate::conversation_taint::ended(again);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two forgets of one memory at once (#1145): the second, read before the
/// first took it, finds it gone once it holds the forget lock, and leaves
/// the first one's copy to be restored. One changed since it was read
/// isn't noted, nor removed, and a copy of it a forget cut short left is
/// kept as it was.
#[test]
fn a_second_forget_of_one_memory_leaves_the_first_ones_copy() {
    let (config, dir, _bus) = broker("twice", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    keep(&config, &key, PARKING);
    let parking = kept(&config).into_iter().next().unwrap();
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let now = now_secs();
    assert!(matches!(
        forget_now(&config, Some(&key), (&store, &principal), &parking, now),
        Ok(Forgot::Done)
    ));
    assert!(matches!(
        forget_now(&config, Some(&key), (&store, &principal), &parking, now + 1),
        Ok(Forgot::Gone)
    ));
    let listed: Vec<String> = forgotten_listed(&config)
        .into_iter()
        .map(|forgotten| forgotten.content)
        .collect();
    assert_eq!(listed, [PARKING], "the first one's copy");
    keep(&config, &key, CAT);
    let cat = kept(&config).into_iter().next().unwrap();
    store
        .keep(
            &principal,
            &MemoryScope::User,
            &cat.id,
            "Their cat is Pepper.",
            &cat.tags,
            cat.record.clone().unwrap(),
        )
        .unwrap();
    // A forget of it cut short: noted as it is now, never removed.
    let pepper = kept(&config).into_iter().next().unwrap();
    assert!(crate::memory_sealed::note_forgotten(config.memory.place(), &pepper, now + 2).unwrap());
    assert!(matches!(
        forget_now(&config, Some(&key), (&store, &principal), &cat, now + 3),
        Ok(Forgot::Changed)
    ));
    assert_eq!(words(&config), ["Their cat is Pepper."]);
    let mut listed: Vec<String> = forgotten_listed(&config)
        .into_iter()
        .map(|forgotten| forgotten.content)
        .collect();
    listed.sort();
    assert_eq!(
        listed,
        ["Their cat is Pepper.", PARKING],
        "the copy cut short is left as it was"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A forget that waited while its memory was forgotten and restored some
/// other way (#1147) forgets nothing when it's approved, and the owner is
/// told why. Asked again, the one that waited is marked stale, no longer
/// counted as waiting, and a new one waits, which forgets it.
#[test]
fn a_forget_that_waited_through_a_restore_forgets_nothing() {
    let (config, dir, bus) = broker("turned", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cell = "run-forget-turned";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    let ask = || {
        forget_asked(
            &config,
            Some(&key),
            (cell, false),
            &parking,
            &in_background(),
            &given,
        )
    };
    let forget_and_restore = || {
        let (principal, store) = store_of(&config);
        let item = kept(&config).into_iter().next().unwrap();
        assert!(matches!(
            forget_now(&config, Some(&key), (&store, &principal), &item, now_secs()),
            Ok(Forgot::Done)
        ));
        let listed = forgotten_listed(&config);
        assert_eq!(
            crate::memory_keep::handle_kept_op(
                &config,
                &KeptOp::Restore {
                    id: listed.first().unwrap().id.clone()
                }
            ),
            KeptResult::Restored
        );
        assert_eq!(words(&config), [PARKING]);
        // A forget asked in the same millisecond counts as from before.
        std::thread::sleep(std::time::Duration::from_millis(3));
    };
    // A correction of it waits too: it isn't a forget, so it stays.
    let target = format!("memory:{parking}");
    let queued = crate::review_queue::propose(
        &config.scheduler.owners(),
        &key,
        &crate::review_queue::Proposal {
            proposed_by: "memory",
            kind: ReviewKind::Remember,
            target: Some(&target),
            change: "Their parking spot is C2.",
            why: "a correction",
            evidence: &[String::from("chat:main")],
        },
        hatchling_scheduler::Timestamp::now(),
    );
    assert!(
        matches!(queued, Ok(crate::review_queue::Proposed::Queued(_))),
        "{queued:?}"
    );
    assert_eq!(ask(), MemoryResult::Proposed);
    let first: Vec<ReviewItem> = review(&config, &key)
        .into_iter()
        .filter(|item| item.kind == ReviewKind::Forget)
        .collect();
    assert_eq!(first.len(), 1);
    forget_and_restore();
    decide(&config, &key, first.first().unwrap(), true);
    assert_eq!(words(&config), [PARKING], "not forgotten again");
    let said = told(&bus);
    assert!(
        said.iter()
            .any(|said| said.contains("forgotten or restored since you were asked")),
        "{said:?}"
    );
    assert_eq!(ask(), MemoryResult::Proposed);
    let second = review(&config, &key)
        .into_iter()
        .find(|item| item.kind == ReviewKind::Forget && item.state == ReviewState::Waiting)
        .unwrap();
    forget_and_restore();
    assert_eq!(ask(), MemoryResult::Proposed);
    let items = review(&config, &key);
    let stale = items
        .iter()
        .find(|item| item.item_id == second.item_id)
        .unwrap();
    assert_eq!(stale.state, ReviewState::Stale);
    let correction = items
        .iter()
        .find(|item| item.kind == ReviewKind::Remember)
        .unwrap();
    assert_eq!(correction.state, ReviewState::Waiting, "not a forget");
    let waiting: Vec<&ReviewItem> = items
        .iter()
        .filter(|item| item.kind == ReviewKind::Forget && item.state == ReviewState::Waiting)
        .collect();
    assert_eq!(waiting.len(), 1, "asked anew");
    decide(&config, &key, waiting.first().unwrap(), true);
    assert!(words(&config).is_empty(), "approved since, it's forgotten");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory forgotten in the chat, or for good on the Memory page, stales
/// a forget of it that waited (#1147): the next forget asked marks it so,
/// and it no longer counts as waiting.
#[test]
fn a_forget_that_waited_on_a_memory_forgotten_since_is_stale() {
    let (config, dir, _bus) = broker("turned-gone", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cat = keep(&config, &key, CAT);
    let bike = keep(&config, &key, "Their bike is blue.");
    let cell = "run-forget-turned-gone";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    let ask = |id: &str| {
        forget_asked(
            &config,
            Some(&key),
            (cell, false),
            id,
            &in_background(),
            &given,
        )
    };
    assert_eq!(ask(&parking), MemoryResult::Proposed);
    assert_eq!(ask(&cat), MemoryResult::Proposed);
    std::thread::sleep(std::time::Duration::from_millis(3));
    let (principal, store) = store_of(&config);
    let read = kept(&config)
        .into_iter()
        .find(|item| item.content == PARKING)
        .unwrap();
    assert!(matches!(
        forget_now(&config, Some(&key), (&store, &principal), &read, now_secs()),
        Ok(Forgot::Done)
    ));
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{cat}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    assert_eq!(ask(&bike), MemoryResult::Proposed);
    let items = review(&config, &key);
    let state_of = |id: &str| {
        let target = format!("memory:{id}");
        items
            .iter()
            .find(|item| {
                item.kind == ReviewKind::Forget && item.target.as_deref() == Some(target.as_str())
            })
            .unwrap()
            .state
    };
    assert_eq!(
        state_of(&parking),
        ReviewState::Stale,
        "forgotten in the chat"
    );
    assert_eq!(state_of(&cat), ReviewState::Stale, "forgotten for good");
    assert_eq!(state_of(&bike), ReviewState::Waiting);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory turned in the same millisecond as a forget of it was asked
/// counts as turned since (#1147): approving it forgets nothing, and it's
/// marked stale, while one turned a millisecond before isn't. One marked
/// no longer counts toward the forgets that may wait at once.
#[test]
fn a_memory_turned_as_its_forget_was_asked_stales_it_and_frees_its_place() {
    let (config, dir, _bus) = broker("turned-tie", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let max = MAX_WAITING_FORGETS;
    let ids: Vec<String> = (0..=max)
        .map(|n| {
            keep(
                &config,
                &key,
                &format!("Their shelf number {n} holds old books."),
            )
        })
        .collect();
    let cell = "run-forget-turned-tie";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    let ask = |id: &str| {
        forget_asked(
            &config,
            Some(&key),
            (cell, false),
            id,
            &in_background(),
            &given,
        )
    };
    for id in ids.iter().take(max) {
        assert_eq!(ask(id), MemoryResult::Proposed);
    }
    let last = ids.last().unwrap();
    assert_ne!(ask(last), MemoryResult::Proposed, "as many wait as may");
    let item_of = |id: &str| {
        let target = format!("memory:{id}");
        review(&config, &key)
            .into_iter()
            .find(|item| item.target.as_deref() == Some(target.as_str()))
            .unwrap()
    };
    let place = config.memory.place();
    let (tie, before) = (ids.first().unwrap(), ids.get(1).unwrap());
    let tied = item_of(tie);
    let at = proposed_ms(&tied);
    crate::memory_sealed::note_turned(place, &tie.parse().unwrap(), at).unwrap();
    let earlier = proposed_ms(&item_of(before)) - 1;
    crate::memory_sealed::note_turned(place, &before.parse().unwrap(), earlier).unwrap();
    // Approved at the very millisecond it was asked: forgets nothing.
    let (principal, store) = store_of(&config);
    let read = kept(&config)
        .into_iter()
        .find(|item| item.id.as_str() == tie.as_str())
        .unwrap();
    assert!(matches!(
        forget_now_since(
            &config,
            Some(&key),
            (&store, &principal),
            &read,
            (now_secs(), Some(at))
        ),
        Ok(Forgot::Turned)
    ));
    assert_eq!(ask(last), MemoryResult::Proposed, "its place is free");
    assert_eq!(item_of(tie).state, ReviewState::Stale);
    assert_eq!(item_of(before).state, ReviewState::Waiting);
    assert_eq!(item_of(last).state, ReviewState::Waiting);
    assert!(matches!(
        forget_now_since(
            &config,
            Some(&key),
            (&store, &principal),
            &read,
            (now_secs(), Some(at + 1))
        ),
        Ok(Forgot::Done)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A wish that took another's place, forgotten by the agent (WO-081): the older
/// one doesn't go with it, and each can be restored.
#[test]
fn a_wish_the_agent_forgets_takes_no_older_one_with_it() {
    let (config, dir, _bus) = broker("in-place", "Please forget that.");
    let now = now_secs();
    let at = i64::try_from(now).unwrap();
    let wish = |words: &str, said: u64, older: Option<&MemoryItem>| {
        let wish = crate::memory_proposal::check_wish(words).unwrap().0;
        let record = hatchling_memory::KeptRecord::wish(None, said, now);
        let place = crate::memory_wish::Shared::of(&config).unwrap();
        assert!(crate::memory_wish::keep(place, &wish, record, at, older).is_ok());
        for (id, _) in crate::memory_keep::recalled(&config, now).unwrap() {
            crate::memory_told::told(&config, &id);
        }
        kept(&config).into_iter().next().unwrap()
    };
    let older = wish("Answer in German.", now - 200, None);
    let newer = wish("Answer in English.", now - 100, Some(&older));
    assert_eq!(words(&config), ["Answer in English."]);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let forgot = forget_now(&config, None, (&store, &principal), &newer, now);
    assert!(matches!(forgot, Ok(Forgot::Done)));
    let gone = |item: &MemoryItem| store.recall(&principal, &MemoryScope::User, &item.id, now);
    assert!(gone(&older).unwrap().is_none() && gone(&newer).unwrap().is_none());
    let mut listed: Vec<String> = forgotten_listed(&config)
        .into_iter()
        .map(|forgotten| forgotten.content)
        .collect();
    listed.sort();
    assert_eq!(listed, ["Answer in English.", "Answer in German."]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a wish took the place of can't be read: the wish is forgotten all the
/// same, and can be restored, as any other.
#[test]
fn a_damaged_wish_behind_another_stops_no_forget() {
    let (config, dir, _bus) = broker("in-place-damaged", "Please forget that.");
    let now = now_secs();
    let at = i64::try_from(now).unwrap();
    let wish = |words: &str, said: u64, older: Option<&MemoryItem>| {
        let wish = crate::memory_proposal::check_wish(words).unwrap().0;
        let record = hatchling_memory::KeptRecord::wish(None, said, now);
        let place = crate::memory_wish::Shared::of(&config).unwrap();
        assert!(crate::memory_wish::keep(place, &wish, record, at, older).is_ok());
        for (id, _) in crate::memory_keep::recalled(&config, now).unwrap() {
            crate::memory_told::told(&config, &id);
        }
        kept(&config).into_iter().next().unwrap()
    };
    let older = wish("Answer in German.", now - 200, None);
    let newer = wish("Answer in English.", now - 100, Some(&older));
    crate::memory_sealed::damage(config.memory.place(), &older.id).unwrap();
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let forgot = forget_now(&config, None, (&store, &principal), &newer, now);
    assert!(matches!(forgot, Ok(Forgot::Done)), "it stays kept");
    let there = store.recall(&principal, &MemoryScope::User, &newer.id, now);
    assert!(there.unwrap().is_none(), "it's still kept");
    assert_eq!(forgotten_listed(&config).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The removal itself fails, or a write beside it, as that of the wish it took
/// the place of: the memory is still kept, and isn't listed as one that was
/// forgotten. When it's gone after the failure, it's listed, and so are those
/// it took the place of, as nothing else has them.
#[test]
fn a_removal_that_fails_lists_nothing_as_forgotten() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    for (step, times) in [(Step::Remove, 1), (Step::TempWrite, 1), (Step::Read, 2)] {
        let (mut failed, mut gone) = (0, 0);
        for nth in 0.. {
            let name = format!("removal-fails-{step:?}-{nth}");
            let (config, dir, _bus) = broker(&name, "Please forget that.");
            let now = now_secs();
            let at = i64::try_from(now).unwrap();
            let mut item: Option<MemoryItem> = None;
            let languages = ["German", "French", "English"];
            for (language, ago) in languages.into_iter().zip([300, 200, 100]) {
                let words = format!("Answer in {language}.");
                let wish = crate::memory_proposal::check_wish(&words).unwrap().0;
                let record = hatchling_memory::KeptRecord::wish(None, now - ago, now);
                let place = crate::memory_wish::Shared::of(&config).unwrap();
                assert!(crate::memory_wish::keep(place, &wish, record, at, item.as_ref()).is_ok());
                for (id, _) in crate::memory_keep::recalled(&config, now).unwrap() {
                    crate::memory_told::told(&config, &id);
                }
                item = kept(&config).into_iter().next();
            }
            let item = item.unwrap();
            let (principal, store) = crate::memory_keep::open(&config).unwrap();
            fail_from(step, nth, times);
            let forgot = forget_now(&config, None, (&store, &principal), &item, now);
            let hit = fail_no_more();
            if forgot.is_err() {
                failed += 1;
                let there = store.recall(&principal, &MemoryScope::User, &item.id, now);
                let listed = forgotten_listed(&config).len();
                if there.unwrap().is_none() {
                    gone += 1;
                    assert_eq!(listed, 3, "each can be restored: {step:?} {nth}");
                } else if step != Step::Read {
                    assert_eq!(listed, 0, "none was forgotten: {step:?} {nth}");
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
            if !hit {
                assert!(forgot.is_ok(), "nothing failed");
                break;
            }
            assert!(nth < 100);
        }
        assert!(failed > 0, "it never failed");
        assert_eq!(gone > 0, step == Step::Read, "it's gone after a failure");
    }
}

/// What a side chat's run asks to forget is told in that chat (WO-078): what
/// was forgotten at once, what waits on the Memory page, and what came of it
/// once the owner said yes there.
#[test]
fn a_forget_asked_in_a_side_chat_is_told_there() {
    let (config, dir, bus) = broker("side-chat", "Please forget my parking spot.");
    let key = running(&config, &MasterKey::generate().unwrap());
    let (parking, cat) = (keep(&config, &key, PARKING), keep(&config, &key, CAT));
    let side = format!("chat-{}", "0b".repeat(32));
    board(&config).chat_opened(&side);
    let from = ProposedIn {
        chat: Some(side.clone()),
        ..in_chat()
    };
    let cell = "run-forget-side";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    let before = bus.after(None).len();
    for (id, now) in [(&parking, true), (&cat, false)] {
        let asked = forget_asked(&config, Some(&key), (cell, true), id, &from, &given);
        assert_eq!(asked == MemoryResult::Proposed, !now, "{asked:?}");
    }
    let _ = crate::conversation_taint::ended(cell);
    for item in review(&config, &key) {
        decide(&config, &key, &item, true);
    }
    assert_eq!(words(&config), [""; 0]);
    let chats: Vec<Option<String>> = bus
        .after(None)
        .into_iter()
        .skip(before)
        .map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                Some(message.chat_id)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(chats, [Some(side.clone()), Some(side.clone()), Some(side)]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deleting a chat takes what it asked to keep and to forget that still waits
/// on the Memory page: nothing was agreed to. What the owner kept from it
/// stays, and so does what another chat asked.
#[test]
fn what_a_deleted_chat_asked_goes_while_it_waits() {
    let (config, dir, _bus) = broker("chat-gone", "What's on today?");
    let key = running(&config, &MasterKey::generate().unwrap());
    let (parking, cat) = (keep(&config, &key, PARKING), keep(&config, &key, CAT));
    let given = given(&config);
    let [gone, other] = ["0a", "0b"].map(|byte| format!("chat-{}", byte.repeat(32)));
    let from = |chat: &str| ProposedIn {
        chat: Some(chat.to_owned()),
        ..in_chat()
    };
    let asks = |chat: &str, words: &str| {
        board(&config).chat_opened(chat);
        let words = Asking::about_owner(words);
        let asked = propose_in(&config, Some(&key), "task-s", &words, from(chat), false);
        assert_eq!(asked, MemoryResult::Proposed);
    };
    let forgets = |chat: &str, id: &str| {
        let cell = "run-forget-gone";
        crate::conversation_taint::began(cell, false, false);
        let asked = forget_asked(&config, Some(&key), (cell, true), id, &from(chat), &given);
        let _ = crate::conversation_taint::ended(cell);
        assert_eq!(asked, MemoryResult::Proposed);
    };
    asks(&gone, "Their bike is red.");
    let agreed = review(&config, &key);
    decide(&config, &key, agreed.first().unwrap(), true);
    asks(&gone, "Their boat is blue.");
    asks(&other, "Their van is white.");
    forgets(&gone, &parking);
    forgets(&other, &cat);
    let waiting = |config: &Config| -> Vec<String> {
        let waits = review(config, &key).into_iter();
        waits
            .filter(|item| item.state == ReviewState::Waiting)
            .map(|item| item.change)
            .collect()
    };
    assert_eq!(waiting(&config).len(), 4);
    let before = words(&config);
    assert!(before.contains(&String::from("Their bike is red.")));
    crate::review_queue::let_go_of_chat(&config.scheduler, &key, &gone).unwrap();
    assert_eq!(waiting(&config), [CAT, "Their van is white."]);
    assert_eq!(words(&config), before);
    // Asked again elsewhere, it may wait again: it was never refused.
    forgets(&other, &parking);
    assert_eq!(waiting(&config).len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the app was told since `before`, by chat.
fn said_in(bus: &crate::api_stream::Bus, before: usize) -> Vec<(String, String)> {
    let events = bus.after(None).into_iter().skip(before);
    events
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                Some((message.chat_id, message.text))
            } else {
                None
            }
        })
        .collect()
}

/// What two chats asked the same waits on once the first is deleted, and is
/// the other's from then on: what comes of it is said there. With the other
/// deleted too, it goes.
#[test]
fn what_two_chats_asked_waits_until_both_are_deleted() {
    let (config, dir, bus) = broker("chats-both", "What's on today?");
    let key = running(&config, &MasterKey::generate().unwrap());
    let parking = keep(&config, &key, PARKING);
    let given = given(&config);
    let [first, second] = ["0a", "0b"].map(|byte| format!("chat-{}", byte.repeat(32)));
    let asks = |chat: &String| {
        board(&config).chat_opened(chat);
        let from = ProposedIn {
            chat: Some(chat.clone()),
            ..in_chat()
        };
        for words in ["Their bike is red.", "Their boat is blue."] {
            let words = Asking::about_owner(words);
            let asked = propose_in(&config, Some(&key), "task-s", &words, from.clone(), false);
            assert_eq!(asked, MemoryResult::Proposed);
        }
        let cell = "run-forget-both";
        crate::conversation_taint::began(cell, false, false);
        let asked = forget_asked(&config, Some(&key), (cell, true), &parking, &from, &given);
        let _ = crate::conversation_taint::ended(cell);
        assert_eq!(asked, MemoryResult::Proposed);
    };
    asks(&first);
    asks(&second);
    assert_eq!(review(&config, &key).len(), 3, "each is asked once");
    let goes = |chat: &String| {
        board(&config).forget_chat(chat);
        crate::review_queue::let_go_of_chat(&config.scheduler, &key, chat).unwrap();
    };
    goes(&first);
    let waiting = review(&config, &key);
    assert_eq!(waiting.len(), 3);
    let before = bus.after(None).len();
    for item in waiting
        .iter()
        .filter(|item| item.kind == ReviewKind::Forget || item.change.contains("bike"))
    {
        decide(&config, &key, item, true);
    }
    assert_eq!(words(&config), ["Their bike is red."]);
    let told = said_in(&bus, before);
    assert_eq!(told.len(), 2);
    assert!(told.iter().all(|(chat, _)| *chat == second));
    goes(&second);
    // What was decided stays, but for what was forgotten: its words went.
    let left = review(&config, &key);
    let [bike] = &left[..] else {
        unreachable!("not one item is left");
    };
    assert_eq!(bike.state, ReviewState::Approved);
    assert_eq!(bike.kind, ReviewKind::Remember);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a deleted chat's run still asks to remember or forget is neither done
/// nor asked, and is said nowhere: asked after the chat was deleted, or as it
/// was, when what was put on the page is taken back.
#[test]
fn what_a_deleted_chats_run_asks_is_not_kept_and_not_said() {
    let (config, dir, bus) = broker("chat-late", "Forget my parking spot. My bike is red.");
    let key = running(&config, &MasterKey::generate().unwrap());
    let parking = keep(&config, &key, PARKING);
    let given = given(&config);
    let gone = format!("chat-{}", "0c".repeat(32));
    board(&config).chat_opened(&gone);
    board(&config).forget_chat(&gone);
    let from = ProposedIn {
        chat: Some(gone),
        ..in_chat()
    };
    let before = bus.after(None).len();
    let refused = MemoryResult::Unasked {
        reason: String::from("the owner deleted the chat it was asked in"),
    };
    let nothing_came_of_it = |asked: &MemoryResult| {
        assert_eq!(*asked, refused);
        assert_eq!(words(&config), [PARKING]);
        assert_eq!(review(&config, &key).len(), 0);
        assert_eq!(said_in(&bus, before), []);
    };
    let bike = Asking::about_owner("Their bike is red.");
    for clean in [true, false] {
        let asked = propose_in(&config, Some(&key), "task-l", &bike, from.clone(), clean);
        nothing_came_of_it(&asked);
    }
    // Nor is it told what else is known, as that these words are kept already.
    let known = Asking::about_owner(PARKING);
    let asked = propose_in(&config, Some(&key), "task-l", &known, from.clone(), true);
    nothing_came_of_it(&asked);
    let cell = "run-forget-late";
    crate::conversation_taint::began(cell, false, false);
    let asked = forget_asked(&config, Some(&key), (cell, true), &parking, &from, &given);
    let _ = crate::conversation_taint::ended(cell);
    nothing_came_of_it(&asked);
    // The chat was there when the run asked, and is gone as it's queued.
    let proposal = crate::memory_proposal::check(&bike, now_secs()).unwrap();
    let heard = crate::memory_keep::Heard::Outside;
    let heard = (heard, None, false);
    let asked = crate::memory_keep::wait_for_review_said(
        (&config, &key),
        &proposal,
        &from,
        heard,
        true,
        &|| None,
    )
    .unwrap();
    nothing_came_of_it(&asked);
    let item = kept(&config).remove(0);
    let id = item.id.to_string();
    let what = Waiting {
        asking: &[],
        log: "a memory",
        target: &id,
        change: &item.content,
        asks: "forget it",
        why: Waits::Outside.told(),
    };
    let of = Asked {
        id: id.clone(),
        content: item.content.clone(),
    };
    let asked = wait(&config, Some(&key), &what, &of, &from, Waits::Outside);
    nothing_came_of_it(&asked);
    let _ = std::fs::remove_dir_all(&dir);
}
