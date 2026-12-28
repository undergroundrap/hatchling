//! WO-081: which conversation is open and what the owner deleted of it are
//! known, or the loop reads nothing, whatever stops or damages the store, and
//! whichever version ran in between. No message is in an assertion's output.

use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
use hatchling_vault::fault::{Step, fail_from, fail_no_more, fail_nth};
use hatchling_vault::{MasterKey, SealedVault, Secret, Store};

use super::super::said::{Before, Said, tests::new};
use super::super::{IN_FLIGHT, INDEX, SLOTS, slot, tests::kept};
use super::*;
use crate::Config;
use crate::in_flight::Note;

const GOES: &str = "The car is a Fiat.";
const STAYS: &str = "The dentist is on Friday.";
const LATER: &str = "The hall is free.";
const RUN: &str = "run-0123456789abcdef0123456789abcdef";

fn vault<'k>(config: &Config, key: &'k MasterKey) -> Entries<'k> {
    SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION)
        .unwrap()
        .into()
}

/// What entry `name` has, as JSON.
fn entry(config: &Config, key: &MasterKey, name: &str) -> serde_json::Value {
    let secret = vault(config, key).fetch(&name.parse().unwrap()).unwrap();
    serde_json::from_slice(secret.as_bytes()).unwrap()
}

fn plants(config: &Config, key: &MasterKey, name: &str, value: &serde_json::Value) {
    let secret = Secret::new(serde_json::to_vec(value).unwrap()).unwrap();
    vault(config, key)
        .store(&name.parse().unwrap(), &secret)
        .unwrap();
}

/// Keeps `user` as an exchange of `talk` the run `run` answered: whether it
/// could.
fn answered(
    store: &ConversationStore<'_>,
    talk: &mut Conversation,
    user: &str,
    run: Option<&str>,
) -> bool {
    let exchange = ChatExchange {
        user: user.to_owned(),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::LEAST);
    store.keep_if(|| true, talk, run, None, None).is_ok()
}

/// The numbers of the exchanges the memory loop reads whose words are
/// `text`, and how many others it reads.
fn reads(store: &ConversationStore<'_>, text: &str) -> (Vec<u64>, usize) {
    let read = store.for_loop().unwrap();
    let of = |(number, read): &(u64, _)| {
        let read: &super::super::aside::ForLoop = read;
        (read.exchange.user == text).then_some(*number)
    };
    let these: Vec<u64> = read.iter().filter_map(of).collect();
    let others = read.len() - these.len();
    (these, others)
}

fn keys(value: &serde_json::Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// 0.13.0 refuses an entry with a field it doesn't know, and starts over
/// without what it held. So what it reads has only its fields, whatever the
/// owner deleted, and what's new is in an entry of its own.
#[test]
fn what_an_older_version_reads_has_only_its_fields() {
    let (config, _scratch, key) = kept("open-fields");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    said.keep(&new(STAYS), || true, || 0).unwrap();
    assert!(answered(&store, &mut talk, STAYS, Some(RUN)));
    store.start_new(|| {}).unwrap();
    let mut talk = Conversation::default();
    said.keep(&new(GOES), || true, || 0).unwrap();
    assert!(answered(&store, &mut talk, GOES, Some(RUN)));
    let note = Note::new(RUN, GOES, 100);
    store.begin_in_flight(&note, || false).unwrap();
    said.forget(|message| message.text == GOES).unwrap();
    store.taint_if(|| true).unwrap();
    let index = [
        "earlier", "kept", "next", "runs", "servers", "slots", "tainted",
    ];
    for (name, known) in [
        ("index", index.as_slice()),
        ("aside", ["held", "read_to", "waiting"].as_slice()),
        (
            "in-flight",
            [
                "given", "moved", "record", "run", "said", "sent_at", "starting", "ungiven",
                "unplaced",
            ]
            .as_slice(),
        ),
    ] {
        let value = entry(&config, &key, name);
        let new: Vec<&str> = keys(&value)
            .into_iter()
            .filter(|field| !known.contains(field))
            .collect();
        assert!(new.is_empty(), "{name}: {new:?}");
    }
    assert_eq!(reads(&store, GOES), (vec![], 1));
}

/// What 0.13.0 leaves of a conversation of two exchanges, the owner starting a
/// new one there: each set aside, and one exchange, [`LATER`], in the next. It
/// writes the entries it knows and touches no other. Written here as it writes
/// them: 0.13.0 itself isn't run.
fn an_older_version_goes_on(config: &Config, key: &MasterKey) {
    let opened = vault(config, key);
    for number in 0..2 {
        for (from, to) in [("user", "aside-user"), ("assistant", "aside-assistant")] {
            let side = ConversationStore::read_side(&opened, &format!("{from}-{number}")).unwrap();
            ConversationStore::write_side(&opened, &format!("{to}-{number}"), &side).unwrap();
        }
    }
    let held = serde_json::json!({"held": [{"number": 0}, {"number": 1}]});
    plants(config, key, "aside", &held);
    ConversationStore::write_side(&opened, "user-2", LATER).unwrap();
    ConversationStore::write_side(&opened, "assistant-2", "Yes.").unwrap();
    let index = serde_json::json!({"next": 3, "kept": 1, "slots": SLOTS});
    plants(config, key, INDEX, &index);
}

/// A deletion of them all that isn't finished, and 0.13.0 in between, which
/// doesn't know that it isn't: on the return nothing that was there then is
/// read or found, what was answered there is read, and asked again all goes.
#[test]
fn an_unfinished_deletion_stays_so_past_an_older_version() {
    let (config, _scratch, key) = kept("open-back-unfinished");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    for text in [STAYS, GOES] {
        said.keep(&new(text), || true, || 0).unwrap();
        assert!(answered(&store, &mut talk, text, None));
    }
    fail_from(Step::Remove, 0, usize::MAX);
    assert!(said.clear().is_err());
    assert!(fail_no_more());
    an_older_version_goes_on(&config, &key);
    assert_eq!(reads(&store, LATER), (vec![2], 0), "its own, and only that");
    let there = said.read().unwrap().messages;
    assert_eq!(there.len(), 2, "they wouldn't go");
    assert!(said.still_wanted(there).unwrap().is_empty(), "it's found");
    assert!(said.leaves_some(), "the owner is told");
    said.clear().unwrap();
    assert_eq!(reads(&store, LATER), (vec![], 0));
    assert!(said.read().unwrap().messages.is_empty() && !said.leaves_some());
}

/// Somebody goes back to a version that knows nothing of deletions, starts a
/// new conversation there, chats, and returns: the exchange it set aside,
/// whose message they had deleted, isn't read, and goes from the disk. What
/// they wrote before stays when they delete what they wrote since, and
/// they're told some of it may.
#[test]
fn what_was_deleted_stays_so_past_an_older_version() {
    let (config, _scratch, key) = kept("open-back");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    for text in [STAYS, GOES] {
        said.keep(&new(text), || true, || 0).unwrap();
        assert!(answered(&store, &mut talk, text, None));
    }
    said.forget(|message| message.text == GOES).unwrap();
    an_older_version_goes_on(&config, &key);
    let opened = vault(&config, &key);
    assert_eq!(reads(&store, GOES), (vec![], 2), "not as it returns");
    assert_eq!(store.loop_still_has(&[0, 2], |_, _| true), Ok(true));
    assert_eq!(store.loop_still_has(&[1], |_, _| true), Ok(false));
    let mut talk = Conversation::default();
    talk.push(
        ChatExchange {
            user: LATER.to_owned(),
            assistant: String::from("Yes."),
        },
        &Bounds::LEAST,
    );
    said.keep(&new("since"), || true, || 0).unwrap();
    assert!(
        !opened.exists(&"aside-user-1".parse().unwrap()),
        "it's gone"
    );
    assert!(opened.exists(&"aside-user-0".parse().unwrap()));
    assert!(answered(&store, &mut talk, "since", None));
    assert_eq!(reads(&store, GOES), (vec![], 3));
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.maybe), (1, true));
    assert_eq!(said.read().unwrap().messages.len(), 1);
    assert_eq!(reads(&store, GOES), (vec![], 1));
    let noted = entry(&config, &key, OPEN);
    assert!(noted.get("gone").is_none(), "none of it is there any more");
    // Where the next one began is known.
    said.keep(&new("next"), || true, || 0).unwrap();
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.maybe), (1, false));
}

/// The ways the entry is lost: it isn't there, doesn't decode, or doesn't
/// open.
const LOST: [&str; 3] = ["gone", "corrupt", "damaged"];

fn loses(config: &Config, key: &MasterKey, how: &str) {
    let path = config.scheduler.conversation.join(OPEN);
    match how {
        "gone" => std::fs::remove_file(path).unwrap(),
        "corrupt" => plants(config, key, OPEN, &serde_json::json!({"next": 1})),
        _ => std::fs::write(path, b"broken").unwrap(),
    }
}

/// What the owner deleted can't be told once the entry is lost: nothing
/// there is by then is read, in the conversation or once it ends, and no
/// later write changes that. What they say after is read.
#[test]
fn a_lost_entry_closes_what_there_was_and_nothing_after() {
    for how in LOST {
        let (config, _scratch, key) = kept(&format!("open-lost-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        for text in [STAYS, GOES] {
            said.keep(&new(text), || true, || 0).unwrap();
            assert!(answered(&store, &mut talk, text, None));
        }
        said.forget(|message| message.text == GOES).unwrap();
        assert_eq!(reads(&store, STAYS), (vec![0], 0), "{how}");
        loses(&config, &key, how);
        for _ in 0..2 {
            assert_eq!(reads(&store, GOES), (vec![], 0), "{how}");
            assert_eq!(store.loop_still_has(&[0], |_, _| true), Ok(false), "{how}");
            assert_eq!(store.loop_still_has(&[1], |_, _| true), Ok(false), "{how}");
        }
        assert!(answered(&store, &mut talk, LATER, None));
        assert_eq!(reads(&store, LATER), (vec![2], 0), "{how}");
        assert_eq!(store.loop_still_has(&[2], |_, _| true), Ok(true), "{how}");
        said.keep(&new("more"), || true, || 0).unwrap();
        assert!(answered(&store, &mut talk, "more", None));
        assert_eq!(reads(&store, LATER), (vec![2], 1), "{how}");
        store.start_new(|| {}).unwrap();
        assert_eq!(reads(&store, LATER), (vec![2], 1), "{how}: set aside");
        let mut talk = Conversation::default();
        assert!(answered(&store, &mut talk, "next", None));
        assert_eq!(reads(&store, LATER), (vec![2], 2), "{how}: after it");
    }
}

/// Nor does a deletion open anything while the conversation's index is lost
/// too: what's set aside may be what the owner deleted before, and stays
/// unread.
#[test]
fn a_deletion_beside_a_lost_entry_and_index_opens_nothing() {
    for how in LOST {
        let (config, _scratch, key) = kept(&format!("open-lost-both-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        for text in [STAYS, GOES] {
            said.keep(&new(text), || true, || 0).unwrap();
            assert!(answered(&store, &mut talk, text, None));
        }
        store.start_new(|| {}).unwrap();
        assert_eq!(reads(&store, STAYS), (vec![0], 1), "{how}: set aside");
        loses(&config, &key, how);
        std::fs::remove_file(config.scheduler.conversation.join(INDEX)).unwrap();
        assert_eq!(reads(&store, STAYS), (vec![], 0), "{how}");
        said.forget(|message| message.text == GOES).unwrap();
        assert_eq!(reads(&store, STAYS), (vec![], 0), "{how}: deleted since");
        let mut talk = Conversation::default();
        assert!(answered(&store, &mut talk, LATER, None));
        let (later, others) = reads(&store, LATER);
        assert_eq!((later.len(), others), (1, 0), "{how}: after it");
    }
}

/// The first run after the entry was lost was given what the owner said
/// since: its exchange is read, whether the chat or its session is heard of
/// first. One at work as it was lost stays closed, noted again or not.
#[test]
fn what_is_answered_after_a_lost_entry_is_read() {
    let note = |text: &str| Note::new(RUN, text, 100);
    for how in LOST {
        for first in ["chat", "session", "at work"] {
            let at = format!("{how}-{first}");
            let (config, _scratch, key) = kept(&format!("open-lost-next-{at}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            let said = Said::of(&config, &key).unwrap();
            let mut talk = Conversation::default();
            for text in [STAYS, GOES] {
                said.keep(&new(text), || true, || 0).unwrap();
                assert!(answered(&store, &mut talk, text, None));
            }
            said.forget(|message| message.text == GOES).unwrap();
            if first == "at work" {
                store.begin_in_flight(&note(LATER), || false).unwrap();
            }
            loses(&config, &key, how);
            if first == "session" {
                store.update_in_flight(RUN, |_| {}).unwrap();
            }
            store.begin_in_flight(&note(LATER), || false).unwrap();
            said.keep(&new(LATER), || true, || 0).unwrap();
            assert!(answered(&store, &mut talk, LATER, Some(RUN)));
            let expected = if first == "at work" { vec![] } else { vec![2] };
            assert_eq!(reads(&store, LATER), (expected, 0), "{at}");
        }
    }
}

/// An exchange the conversation lets go of for want of room is set aside to
/// be read, but not one whose message the owner deleted: its words aren't
/// written again where it waits.
#[test]
fn one_let_go_for_room_isnt_set_aside_once_deleted() {
    let (config, _scratch, key) = kept("open-room");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    for text in [GOES, STAYS] {
        said.keep(&new(text), || true, || 0).unwrap();
        assert!(answered(&store, &mut talk, text, None));
    }
    said.forget(|message| message.text == GOES).unwrap();
    for _ in 0..SLOTS {
        assert!(answered(&store, &mut talk, LATER, None));
    }
    let opened = vault(&config, &key);
    let aside = |number| opened.exists(&format!("aside-user-{number}").parse().unwrap());
    assert!(aside(1), "it's let go of");
    assert!(!aside(0), "it's written again");
    assert_eq!(reads(&store, STAYS).0, [1]);
}

/// With no message kept, as when the owner keeps none, what a forgotten
/// memory took from the night's reading is noted all the same, and closes
/// what there was once it's lost.
#[test]
fn an_entry_lost_with_no_message_kept_closes_too() {
    let (config, _scratch, key) = kept("open-lost-none");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    for text in [STAYS, GOES] {
        assert!(answered(&store, &mut talk, text, None));
    }
    assert_eq!(reads(&store, STAYS), (vec![0], 1));
    let gone = said.forget_what_says(|_| false, |said| said == GOES, &|_| true);
    assert!(!gone.unwrap().unread);
    assert_eq!(reads(&store, STAYS), (vec![0], 0));
    loses(&config, &key, "gone");
    assert_eq!(reads(&store, STAYS), (vec![], 0));
}

/// The exchange a run is still making when the entry is lost may be of a
/// message deleted: it isn't read either, and the next one is.
#[test]
fn a_lost_entry_closes_what_is_being_answered() {
    for how in LOST {
        let (config, _scratch, key) = kept(&format!("open-lost-run-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        said.keep(&new(GOES), || true, || 0).unwrap();
        store
            .begin_in_flight(&Note::new(RUN, GOES, 100), || false)
            .unwrap();
        said.forget(|message| message.text == GOES).unwrap();
        loses(&config, &key, how);
        assert!(answered(&store, &mut talk, GOES, Some(RUN)));
        assert_eq!(reads(&store, GOES), (vec![], 0), "{how}");
        assert!(answered(&store, &mut talk, STAYS, None));
        assert_eq!(reads(&store, STAYS), (vec![1], 0), "{how}");
    }
}

/// While the entry can't be read, for a reason that may pass, nothing is
/// given to the memory loop and no reading of it counts. Once it can, all is
/// as it was.
#[test]
fn an_entry_that_cant_be_read_for_now_gives_nothing() {
    let (config, _scratch, key) = kept("open-later");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    for text in [STAYS, GOES] {
        said.keep(&new(text), || true, || 0).unwrap();
        assert!(answered(&store, &mut talk, text, None));
    }
    said.forget(|message| message.text == GOES).unwrap();
    let path = config.scheduler.conversation.join(OPEN);
    let whole = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(store.for_loop().is_err());
    assert!(store.loop_still_has(&[0], |_, _| true).is_err());
    assert!(!answered(&store, &mut talk, LATER, None));
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, whole).unwrap();
    assert_eq!(reads(&store, STAYS), (vec![0], 0));
}

/// A run's note that doesn't read, or is another run's, may be of the message
/// deleted: its exchange isn't read, and the others are.
#[test]
fn a_deletion_beside_a_note_that_doesnt_read_closes_its_exchange() {
    let another = Note::new("run-00000000000000000000000000000000", STAYS, 100);
    let another = serde_json::to_value(another).unwrap();
    for (how, note) in [
        ("broken", serde_json::json!("broken")),
        ("another", another),
    ] {
        let (config, _scratch, key) = kept(&format!("open-note-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        assert!(answered(&store, &mut talk, LATER, None));
        said.keep(&new(GOES), || true, || 0).unwrap();
        store
            .begin_in_flight(&Note::new(RUN, GOES, 100), || false)
            .unwrap();
        plants(&config, &key, IN_FLIGHT, &note);
        said.forget(|message| message.text == GOES).unwrap();
        assert!(answered(&store, &mut talk, GOES, Some(RUN)));
        assert_eq!(reads(&store, GOES), (vec![], 1), "{how}");
        assert!(answered(&store, &mut talk, STAYS, None));
        assert_eq!(reads(&store, STAYS), (vec![2], 1), "{how}");
    }
}

/// The run at work is the last that began: a message of it that's deleted
/// closes its exchange, whether the one before it was known to end or not,
/// and also when its session is heard before the chat says that it began.
#[test]
fn a_deletion_is_of_the_last_run_that_began() {
    let next = "run-ffffffffffffffffffffffffffffffff";
    for (before, heard) in [("ended", false), ("ended", true), ("never ended", false)] {
        let at = format!("{before}-{heard}").replace(' ', "-");
        let (config, _scratch, key) = kept(&format!("open-last-run-{at}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        let first = Note::new(RUN, STAYS, 100);
        store.begin_in_flight(&first, || false).unwrap();
        if before == "ended" {
            store.end_in_flight(RUN).unwrap();
        }
        said.keep(&new(GOES), || true, || 0).unwrap();
        let forgets = || said.forget(|message| message.text == GOES).unwrap();
        let note = Note::new(next, GOES, 200);
        if heard {
            store.update_in_flight(next, |_| {}).unwrap();
            forgets();
        }
        store.begin_in_flight(&note, || false).unwrap();
        if !heard {
            forgets();
        }
        assert!(answered(&store, &mut talk, GOES, Some(next)));
        assert_eq!(reads(&store, GOES), (vec![], 0), "{at}");
    }
}

/// A run that makes no exchange takes nothing from the one after it: what the
/// owner says next is read, though a deletion covered what that run was
/// given, and whatever became of the entry since.
#[test]
fn a_run_that_makes_no_exchange_closes_none() {
    for how in ["there", "gone", "damaged", "note damaged"] {
        let (config, _scratch, key) = kept(&format!("open-none-made-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        said.keep(&new(GOES), || true, || 0).unwrap();
        store
            .begin_in_flight(&Note::new(RUN, GOES, 100), || false)
            .unwrap();
        if how == "note damaged" {
            plants(&config, &key, IN_FLIGHT, &serde_json::json!("broken"));
        }
        said.forget(|message| message.text == GOES).unwrap();
        if LOST.contains(&how) {
            loses(&config, &key, how);
        }
        store.end_in_flight(RUN).unwrap();
        assert!(answered(&store, &mut talk, STAYS, None));
        assert_eq!(reads(&store, STAYS), (vec![0], 0), "{how}");
    }
}

/// Whatever write of keeping an exchange fails, one whose message the owner
/// deleted as it was made is never read, and the one after it is: a number
/// noted for one that was never kept isn't its.
#[test]
fn a_keep_that_fails_part_way_reads_only_what_wasnt_deleted() {
    let mut failed = 0;
    for step in [Step::TempWrite, Step::DirSync] {
        for nth in 0..8 {
            let name = format!("open-fails-{step:?}-{nth}");
            let (config, _scratch, key) = kept(&name);
            let store = ConversationStore::of(&config, &key).unwrap();
            let said = Said::of(&config, &key).unwrap();
            let mut talk = Conversation::default();
            said.keep(&new(STAYS), || true, || 0).unwrap();
            assert!(answered(&store, &mut talk, STAYS, None));
            said.keep(&new(GOES), || true, || 0).unwrap();
            store
                .begin_in_flight(&Note::new(RUN, GOES, 100), || false)
                .unwrap();
            said.forget(|message| message.text == GOES).unwrap();
            fail_nth(step, nth);
            let whole = answered(&store, &mut talk, GOES, Some(RUN));
            fail_nth(step, usize::MAX);
            failed += usize::from(!whole);
            assert_eq!(reads(&store, GOES).0, [0_u64; 0], "{name}");
            assert!(answered(&store, &mut talk, LATER, None));
            assert_eq!(reads(&store, GOES).0, [0_u64; 0], "{name}");
            assert_eq!(reads(&store, LATER).0.len(), 1, "{name}");
            assert_eq!(reads(&store, STAYS).0, [0], "{name}");
            // It's the conversation it was, whatever failed.
            let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
            assert_eq!((gone.messages, gone.maybe), (1, false), "{name}");
        }
    }
    assert!((6..16).contains(&failed), "{failed}");
}

/// A conversation that held no exchange isn't taken for the next one: the
/// two have different indexes, so a start that fails between the two entries
/// leaves the messages where they were written.
#[test]
fn an_empty_conversation_isnt_taken_for_the_next() {
    let (config, _scratch, key) = kept("open-empty");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    said.keep(&new("first"), || true, || 0).unwrap();
    store.start_new(|| {}).unwrap();
    said.keep(&new("last"), || true, || 0).unwrap();
    // It stops once the entry is there, before the index is.
    std::fs::create_dir(config.scheduler.conversation.join("carried")).unwrap();
    std::fs::write(config.scheduler.conversation.join("carried/x"), b"x").unwrap();
    assert!(store.start_new(|| {}).is_err());
    std::fs::remove_dir_all(config.scheduler.conversation.join("carried")).unwrap();
    said.keep(&new("last too"), || true, || 0).unwrap();
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(gone.messages, 2);
}

/// Words of the last conversation that can't be removed as the owner deletes
/// what they wrote in it are told of, and a new one starts all the same.
#[test]
fn a_slot_that_stays_is_told_when_what_was_written_goes() {
    for before in [Before::Stays, Before::Goes] {
        let (config, _scratch, key) = kept(&format!("open-slot-{before:?}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        said.keep(&new(GOES), || true, || 0).unwrap();
        let stuck = config
            .scheduler
            .conversation
            .join(format!("user-{}", slot(7, SLOTS)));
        std::fs::create_dir(&stuck).unwrap();
        std::fs::write(stuck.join("x"), b"x").unwrap();
        let mut started = false;
        let gone = store
            .start_new_with(|| started = true, before, &[])
            .unwrap();
        assert!(started);
        assert_eq!(gone.unread, before == Before::Goes, "{before:?}");
    }
}

/// That none below a number is read is new once for that number, and never
/// for a lower one.
#[test]
fn shutting_below_a_number_is_new_once() {
    let mut open = Open::default();
    for (number, new, shut) in [
        (3, true, 3),
        (3, false, 3),
        (2, false, 3),
        (4, true, 4),
        (4, false, 4),
    ] {
        assert_eq!(open.shut_below(number), new, "{number}");
        assert!(open.skips(shut - 1) && !open.skips(shut), "{number}");
    }
}

/// As the broker starts, no run of the broker before is at work: what one
/// was given is asked of its note, not of what was heard here.
#[test]
fn no_run_is_at_work_as_the_broker_starts() {
    use super::super::at_work;
    let (config, _scratch, key) = kept("open-starts");
    let store = ConversationStore::of(&config, &key).unwrap();
    store
        .begin_in_flight(&Note::new(RUN, GOES, 100), || false)
        .unwrap();
    assert!(at_work::of(&store.run_slot()).is_some_and(|run| run.id == RUN));
    store.hold_interrupted(200, |_| {}).unwrap();
    assert!(at_work::of(&store.run_slot()).is_none());
}

/// A lost entry is written anew before a run is at work, whichever was
/// before it; for one that's known to be, nothing is read or written.
#[test]
fn a_lost_entry_is_written_anew_before_another_run() {
    let (config, _scratch, key) = kept("open-settles");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    said.keep(&new(STAYS), || true, || 0).unwrap();
    store
        .begin_in_flight(&Note::new(RUN, STAYS, 100), || false)
        .unwrap();
    let path = config.scheduler.conversation.join(OPEN);
    loses(&config, &key, "gone");
    store.settle_open(RUN);
    assert!(!path.exists(), "it's at work already");
    store.settle_open("run-fedcba9876543210fedcba9876543210");
    assert!(path.exists(), "another is about to be");
}

/// What a store does as each of its reads fails in passing, and the one after
/// it, which may be the same made again, with `does`, in a chat where nothing was ever deleted or noted: what was said
/// before is all still read for the owner's memory, and found. That no deletion
/// is noted can't be told from a read that failed, so it's no deletion. At
/// least `left` of the three exchanges are read, and something is noted only when
/// it `notes`. When `does` says that what says [`GOES`] went, it did.
fn deletes_nothing(
    what: &str,
    (left, notes): (usize, bool),
    does: fn(&ConversationStore<'_>, &Said<'_>, &mut Conversation) -> bool,
) {
    let mut nth = 0;
    loop {
        let (config, _scratch, key) = kept(&format!("open-passing-{what}-{nth}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let elsewhere = super::super::said::New {
            chat: "side",
            ..new(STAYS)
        };
        said.keep(&elsewhere, || true, || 0).unwrap();
        let mut talk = Conversation::default();
        for text in [STAYS, STAYS, STAYS, GOES] {
            assert!(answered(&store, &mut talk, text, None));
        }
        fail_from(Step::Read, nth, 2);
        let went = does(&store, &said, &mut talk);
        let came = fail_no_more();
        assert!(!went || reads(&store, GOES).0.is_empty(), "{what} {nth}");
        assert!(reads(&store, STAYS).0.len() >= left, "{what} {nth}");
        let there = |name| config.scheduler.conversation.join(name).exists();
        assert!(!there("said-going"), "{what} {nth}");
        assert!(notes || !there("said-open"), "{what} {nth}");
        let messages = said.read().unwrap().messages;
        let found = said.still_wanted(messages).unwrap();
        assert!(found.iter().any(|message| message.text == STAYS));
        if !came {
            break;
        }
        nth += 1;
    }
    assert!(nth >= 3, "{what}: {nth} reads");
}

#[test]
fn a_message_kept_as_a_read_fails_in_passing_deletes_nothing() {
    deletes_nothing("message", (3, true), |_, said, _| {
        drop(said.keep(&new(LATER), || true, || 0));
        false
    });
}

#[test]
fn an_exchange_kept_as_a_read_fails_in_passing_deletes_nothing() {
    deletes_nothing("exchange", (3, false), |store, _, talk| {
        answered(store, talk, LATER, None);
        false
    });
}

#[test]
fn a_run_that_begins_as_a_read_fails_in_passing_deletes_nothing() {
    deletes_nothing("run", (3, false), |store, _, _| {
        drop(store.begin_in_flight(&Note::new(RUN, LATER, 100), || false));
        false
    });
}

#[test]
fn a_forget_as_a_read_fails_in_passing_deletes_nothing_else() {
    // An exchange that doesn't read then may be it, so that one is passed over.
    deletes_nothing("forget", (1, true), |_, said, _| {
        said.forget_what_says(|_| false, |said| said == GOES, &|_| true)
            .is_ok()
    });
}

/// What a run's session noted before the chat did, and the note of a run that
/// began since, aren't lost to a read that fails in passing, and a run that
/// ended leaves none.
#[test]
fn a_runs_note_outlasts_a_read_that_fails_in_passing() {
    let next = "run-ffffffffffffffffffffffffffffffff";
    let noted = |store: &ConversationStore<'_>| store.in_flight().unwrap();
    for (what, is_there) in [
        ("begins", true),
        ("another's end", true),
        ("its end", false),
    ] {
        let mut nth = 0;
        loop {
            let name = format!("open-passing-note-{}-{nth}", what.replace([' ', '\''], "-"));
            let (config, _scratch, key) = kept(&name);
            let store = ConversationStore::of(&config, &key).unwrap();
            let gives = |note: &mut Note| note.give(&[String::from(LATER)]);
            store.update_in_flight(RUN, gives).unwrap();
            let begins = |run| store.begin_in_flight(&Note::new(run, STAYS, 100), || false);
            if what != "begins" {
                begins(RUN).unwrap();
                begins(next).unwrap();
            }
            fail_from(Step::Read, nth, 2);
            drop(match what {
                "begins" => begins(RUN),
                "another's end" => store.end_in_flight(RUN),
                _ => store.end_in_flight(next),
            });
            let came = fail_no_more();
            let left = noted(&store);
            assert_eq!(left.is_some(), is_there, "{what} {nth}");
            if what == "begins" {
                assert_eq!(left.unwrap().given.len(), 1, "{what} {nth}");
            } else if is_there {
                assert!(left.unwrap().run == next, "{what} {nth}");
            }
            if !came {
                break;
            }
            nth += 1;
        }
        assert!(nth > 0, "{what}: {nth} reads");
    }
}

/// One read that fails changes nothing as an exchange is kept, a run begins or
/// its message is held at the next start, when what's read is one of the
/// conversation's notes: it's made once more, and what's done is as ever.
#[test]
fn one_read_of_a_note_that_fails_changes_nothing() {
    use super::super::INTERRUPTED;
    type Does = fn(&ConversationStore<'_>, &mut Conversation) -> Result<(), String>;
    let does: [(&str, Does); 3] = [
        ("exchange", |store, talk| {
            let exchange = ChatExchange {
                user: String::from(LATER),
                assistant: String::from("Yes."),
            };
            talk.push(exchange, &Bounds::LEAST);
            store.keep_if(|| true, talk, None, None, None).map(drop)
        }),
        ("run", |store, _| {
            store.begin_in_flight(&Note::new(RUN, LATER, 100), || false)
        }),
        ("start", |store, _| {
            store.hold_interrupted(200, |_| {}).map(drop)
        }),
    ];
    let notes = [OPEN, "said-going", IN_FLIGHT, INTERRUPTED];
    for (what, does) in does {
        let (mut nth, mut whole) = (0, 0);
        loop {
            let (config, _scratch, key) = kept(&format!("open-once-{what}-{nth}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            let mut talk = Conversation::default();
            assert!(answered(&store, &mut talk, STAYS, None));
            if what != "exchange" {
                let gives = |note: &mut Note| note.give(&[String::from(LATER)]);
                store.update_in_flight(RUN, gives).unwrap();
            }
            fail_nth(Step::Read, nth);
            let done = does(&store, &mut talk);
            let came = fail_no_more();
            match done {
                Ok(()) => {
                    whole += usize::from(came);
                    let is_as_ever = match what {
                        "exchange" => reads(&store, LATER).0 == [1],
                        "run" => store.in_flight().unwrap().unwrap().given.len() == 1,
                        _ => store.interrupted().unwrap().is_some(),
                    };
                    assert!(is_as_ever, "{what} {nth}");
                }
                Err(error) => {
                    assert!(came, "{what} {nth}");
                    let of_a_note = notes.iter().any(|note| error.contains(note));
                    assert!(!of_a_note, "{what} {nth}");
                }
            }
            if !came {
                break;
            }
            nth += 1;
        }
        assert!(whole > 0, "{what}: {nth} reads");
    }
}
