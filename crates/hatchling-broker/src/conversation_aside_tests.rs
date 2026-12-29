use hatchling_core::conversation::{Bounds, Conversation, MAX_EXCHANGES};
use hatchling_vault::{MasterKey, SealedVault, Secret, Store};

use super::*;
use crate::Config;

fn kept(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("conversation-aside-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.conversation = scratch.0.join("conversation");
    config.scheduler.root = scratch.0.join("schedules");
    (config, scratch, MasterKey::generate().unwrap())
}

fn vault<'k>(config: &'k Config, key: &'k MasterKey) -> Entries<'k> {
    SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION)
        .unwrap()
        .into()
}

fn said(at: u64) -> ChatExchange {
    ChatExchange {
        user: format!("What the owner said, number {at}."),
        assistant: format!("The answer, number {at}."),
    }
}

/// Keeps exchanges `numbers` as the chat would, after `conversation`.
fn keep(
    store: &ConversationStore<'_>,
    mut conversation: Conversation,
    numbers: impl IntoIterator<Item = u64>,
) -> Conversation {
    for at in numbers {
        conversation.push(said(at), &Bounds::LEAST);
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, None)
                .unwrap()
        );
    }
    conversation
}

/// What the loop reads: each exchange's number and whether it's tainted.
fn read(store: &ConversationStore<'_>) -> Vec<(u64, bool)> {
    store
        .for_loop()
        .unwrap()
        .into_iter()
        .map(|(number, read)| {
            assert_eq!(read.exchange, said(number), "{number}");
            (number, read.tainted)
        })
        .collect()
}

fn numbers(from: u64, to: u64, tainted: bool) -> Vec<(u64, bool)> {
    (from..to).map(|number| (number, tainted)).collect()
}

fn plant(vault: &Entries<'_>, name: &str, bytes: &[u8]) {
    vault
        .store(
            &name.parse().unwrap(),
            &Secret::new(bytes.to_vec()).unwrap(),
        )
        .unwrap();
}

fn exists(vault: &Entries<'_>, name: &str) -> bool {
    vault.exists(&name.parse().unwrap())
}

/// #797: what compaction takes out of a long conversation is set aside,
/// whole and numbered, and the loop reads all of it, oldest first.
#[test]
fn what_compaction_takes_out_is_still_read() {
    let (config, _scratch, key) = kept("compacted");
    let store = ConversationStore::of(&config, &key).unwrap();
    let total = u64::try_from(MAX_EXCHANGES).unwrap() * 3;
    let conversation = keep(&store, Conversation::default(), 0..total);
    assert_eq!(conversation.exchanges.len(), MAX_EXCHANGES, "compacted");
    assert_eq!(read(&store), numbers(0, total, false));
    // The chat is never given them again.
    assert_eq!(store.resume().unwrap().exchanges, conversation.exchanges);
}

/// #797: a new conversation sets aside what the one before held, with its
/// taint; the new one is clean, and what's said in it is read after.
#[test]
fn a_new_conversation_sets_aside_the_one_before_with_its_taint() {
    let (config, _scratch, key) = kept("anew");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    assert!(store.taint_if(|| true).unwrap());
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 2..3);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 3..4);
    let mut all = numbers(0, 2, true);
    all.extend(numbers(2, 4, false));
    assert_eq!(read(&store), all);
    assert!(!store.tainted().unwrap());
    assert_eq!(store.resume().unwrap().exchanges, [said(3)]);
}

/// #797: once the loop has read them, those up to what it read are let go,
/// their words removed, and the rest kept.
#[test]
fn what_the_loop_read_is_let_go() {
    let (config, _scratch, key) = kept("release");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..3);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 3..4);
    store.release(0, &[]).unwrap();
    assert_eq!(read(&store), numbers(1, 4, false));
    let vault = vault(&config, &key);
    assert!(!exists(&vault, "aside-user-0") && !exists(&vault, "aside-assistant-0"));
    assert!(exists(&vault, "aside-user-1") && exists(&vault, "aside-assistant-1"));
    // The conversation's own exchanges stay: the loop reads them as kept.
    store.release(3, &[]).unwrap();
    assert_eq!(read(&store), numbers(3, 4, false));
    assert!(!exists(&vault, "aside-user-2"));
    store.release(9, &[]).unwrap();
    assert_eq!(read(&store), numbers(3, 4, false));
}

/// #797: each is set aside in the slot its number gives, so one at most
/// [`ASIDE_SLOTS`] older than another is let go when the newer is.
#[test]
fn what_is_set_aside_is_bounded_by_its_numbers() {
    let (config, _scratch, key) = kept("bounded");
    let store = ConversationStore::of(&config, &key).unwrap();
    for at in 0..=ASIDE_SLOTS {
        let _ = keep(&store, Conversation::default(), at..=at);
        store.start_new(|| {}).unwrap();
    }
    assert_eq!(read(&store), numbers(1, ASIDE_SLOTS + 1, false));
    assert_eq!(ASIDE_SLOTS, 96);
}

/// #797: a list that doesn't read is skipped by the loop, and starts over
/// the next time anything is set aside or let go, every aside slot's words
/// removed.
#[test]
fn a_list_that_doesnt_read_starts_over() {
    for (name, list) in [
        ("corrupt", b"not json".to_vec()),
        (
            "unsorted",
            serde_json::to_vec(&serde_json::json!({"held": [{"number": 2}, {"number": 1}]}))
                .unwrap(),
        ),
        (
            "one-slot",
            serde_json::to_vec(&serde_json::json!({"held": [{"number": 1}, {"number": 97}]}))
                .unwrap(),
        ),
    ] {
        let (config, _scratch, key) = kept(name);
        let store = ConversationStore::of(&config, &key).unwrap();
        let _ = keep(&store, Conversation::default(), 0..2);
        let vault = vault(&config, &key);
        plant(&vault, "aside-user-1", b"left");
        plant(&vault, "aside-assistant-50", b"left");
        plant(&vault, "aside-user-95-2", b"left");
        plant(&vault, ASIDE, &list);
        assert_eq!(read(&store), numbers(0, 2, false), "{name}: skipped");
        store.start_new(|| {}).unwrap();
        assert_eq!(read(&store), numbers(0, 2, false), "{name}: started over");
        assert!(!exists(&vault, "aside-assistant-50"), "{name}");
        assert!(!exists(&vault, "aside-user-95-2"), "{name}");
        // And so does letting go.
        plant(&vault, ASIDE, &list);
        plant(&vault, "aside-assistant-50", b"left");
        store.release(0, &[]).unwrap();
        assert!(!exists(&vault, "aside-assistant-50"), "{name}");
        assert_eq!(read(&store), Vec::new(), "{name}");
    }
    // In order, one to a slot: read.
    let (config, _scratch, key) = kept("in-order");
    let store = ConversationStore::of(&config, &key).unwrap();
    let vault = vault(&config, &key);
    for at in [1, 2] {
        for (side, text) in ConversationStore::aside_sides(at)
            .iter()
            .zip([said(at).user, said(at).assistant])
        {
            plant(&vault, side, text.as_bytes());
        }
    }
    let list = serde_json::json!({"held": [{"number": 1}, {"number": 2, "tainted": true}]});
    plant(&vault, ASIDE, &serde_json::to_vec(&list).unwrap());
    assert_eq!(read(&store), [(1, false), (2, true)]);
}

/// #797: an exchange whose sides don't read is skipped, set aside or read,
/// and the others aren't.
#[test]
fn an_exchange_that_doesnt_read_is_skipped() {
    let (config, _scratch, key) = kept("unread-side");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..3);
    let vault = vault(&config, &key);
    let [_, assistant] = ConversationStore::sides(0);
    vault.remove(&assistant.parse().unwrap()).unwrap();
    let [user, _] = ConversationStore::sides(1);
    vault.remove(&user.parse().unwrap()).unwrap();
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), numbers(2, 3, false), "set aside: skipped");
    let _ = keep(&store, Conversation::default(), 3..5);
    vault.remove(&"aside-user-2".parse().unwrap()).unwrap();
    assert_eq!(read(&store), numbers(3, 5, false), "read: skipped");
}

/// #797: a side a stopped keep wrote past the newest exchange was never the
/// conversation's, and isn't set aside.
#[test]
fn a_side_past_the_newest_is_never_set_aside() {
    let (config, _scratch, key) = kept("past-newest");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    let vault = vault(&config, &key);
    let [user, assistant] = ConversationStore::sides(2);
    plant(&vault, &user, said(2).user.as_bytes());
    plant(&vault, &assistant, said(2).assistant.as_bytes());
    // The chat's conversation emptied: nothing is kept, and the two go.
    assert!(
        store
            .keep_if(|| true, &Conversation::default(), None, None, None)
            .unwrap()
    );
    assert_eq!(read(&store), numbers(0, 2, false));
}

/// WO-081: while the list of what's set aside doesn't decode, a reading of
/// what the conversation holds counts all the same, and one of what was set
/// aside doesn't: it isn't given again and again.
#[test]
fn a_reading_counts_while_the_list_doesnt_decode() {
    let (config, _scratch, key) = kept("reading-corrupt");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..1);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 1..2);
    assert_eq!(store.loop_still_has(&[0, 1], |_, _| true), Ok(true));
    plant(&vault(&config, &key), ASIDE, b"{");
    assert_eq!(store.loop_still_has(&[0], |_, _| true), Ok(false));
    let given: Vec<u64> = read(&store).into_iter().map(|(number, _)| number).collect();
    assert_eq!(given, [1]);
    assert_eq!(store.loop_still_has(&given, |_, _| true), Ok(true));
}

/// #797: one both set aside and still kept, as a keep stopped between the
/// two leaves it, is read once, as kept.
#[test]
fn one_set_aside_and_still_kept_is_read_as_kept() {
    let (config, _scratch, key) = kept("both");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    let vault = vault(&config, &key);
    let index = ConversationStore::read_index(&vault).unwrap().unwrap();
    let marked = Index {
        tainted: true,
        ..index
    };
    store.set_aside(&vault, &marked, 0..2).unwrap();
    assert_eq!(read(&store), numbers(0, 2, false));
    store.start_new(|| {}).unwrap();
    // Set aside again, now with the conversation's own taint.
    assert_eq!(read(&store), numbers(0, 2, false));
}

/// The directory `vault`'s entries are files in: the one holding its index.
fn entries(root: &std::path::Path) -> std::path::PathBuf {
    if root.join(super::super::INDEX).is_file() {
        return root.to_owned();
    }
    std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .find_map(|dir| {
            let found = entries(&dir);
            found.join(super::super::INDEX).is_file().then_some(found)
        })
        .unwrap_or_default()
}

/// #797: setting aside never stops the owner: with its list's entry
/// unwritable, a new conversation still starts, a keep still keeps, and
/// the loop still reads the conversation.
#[test]
fn setting_aside_never_stops_the_owner() {
    let (config, _scratch, key) = kept("never-stops");
    let store = ConversationStore::of(&config, &key).unwrap();
    let conversation = keep(&store, Conversation::default(), 0..2);
    // A directory where the list's entry goes: it neither reads nor writes.
    let list = entries(&config.scheduler.conversation).join(ASIDE);
    std::fs::create_dir_all(list.join("held")).unwrap();
    let _ = keep(&store, conversation, 2..3);
    assert_eq!(read(&store), numbers(0, 3, false), "kept, and read");
    let mut started = false;
    store.start_new(|| started = true).unwrap();
    assert!(started);
    assert_eq!(store.resume().unwrap(), Conversation::default());
    let _ = keep(&store, Conversation::default(), 3..4);
    assert_eq!(read(&store), numbers(3, 4, false));
    assert!(store.release(3, &[]).is_err(), "letting go says it can't");
}

/// #797: with scheduling off no loop runs, so nothing is set aside: a new
/// conversation and compaction remove what they always did.
#[test]
fn with_scheduling_off_nothing_is_set_aside() {
    let (mut config, _scratch, key) = kept("off");
    config.scheduler.root = std::path::PathBuf::new();
    let store = ConversationStore::of(&config, &key).unwrap();
    let total = u64::try_from(MAX_EXCHANGES).unwrap() + 2;
    let _ = keep(&store, Conversation::default(), 0..total);
    assert_eq!(read(&store), numbers(2, total, false), "compacted away");
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), Vec::new());
    assert!(!exists(&vault(&config, &key), ASIDE));
}

/// #797, the fresh review: what the loop let go is never set aside again,
/// by a new conversation or by compaction.
#[test]
fn what_the_loop_let_go_is_never_set_aside_again() {
    let (config, _scratch, key) = kept("never-again");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..3);
    store.release(1, &[]).unwrap();
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), numbers(2, 3, false), "only the one unread");
    assert!(!exists(&vault(&config, &key), "aside-user-0"));
    let (config, _scratch, key) = kept("never-again-compacted");
    let store = ConversationStore::of(&config, &key).unwrap();
    let conversation = keep(&store, Conversation::default(), 0..3);
    store.release(1, &[]).unwrap();
    let most = u64::try_from(MAX_EXCHANGES).unwrap();
    let _ = keep(&store, conversation, 3..most + 3);
    assert_eq!(read(&store), numbers(2, most + 3, false));
    assert!(!exists(&vault(&config, &key), "aside-user-1"));
}

/// #797, the fresh review: a store whose index didn't read numbers its new
/// conversation past what was set aside or let go, so the loop never
/// takes a new exchange for one it read.
#[test]
fn numbers_go_on_past_what_was_set_aside() {
    let (config, _scratch, key) = kept("numbered-past");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..3);
    store.start_new(|| {}).unwrap();
    store.release(0, &[]).unwrap();
    let vault = vault(&config, &key);
    // As in a store from before what says how far the numbers got.
    let counted = "numbers".parse().unwrap();
    vault.remove(&counted).unwrap();
    plant(&vault, super::super::INDEX, b"not json");
    assert_eq!(
        store.resume_or_start_new(),
        crate::conversation_store::Resumed::Unreadable
    );
    let _ = keep(&store, Conversation::default(), 3..4);
    assert_eq!(read(&store), numbers(1, 4, false));
    // With no index at all, a keep numbers on too: past those let go.
    store.release(3, &[]).unwrap();
    vault.remove(&super::super::INDEX.parse().unwrap()).unwrap();
    vault.remove(&counted).unwrap();
    let _ = keep(&store, Conversation::default(), 4..5);
    assert_eq!(read(&store), numbers(4, 5, false));
    // And with nothing set aside or let go, from 0.
    let (config, _scratch, key) = kept("numbered-from-0");
    let store = ConversationStore::of(&config, &key).unwrap();
    plant(
        &self::vault(&config, &key),
        super::super::INDEX,
        b"not json",
    );
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 0..1);
    assert_eq!(read(&store), numbers(0, 1, false));
}

/// #797, the fresh review: a list the store can't read for now is an
/// error, and nothing set aside is removed for it.
#[test]
fn a_list_that_cant_be_read_for_now_removes_nothing() {
    let (config, _scratch, key) = kept("read-error");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    store.start_new(|| {}).unwrap();
    let list = entries(&config.scheduler.conversation).join(ASIDE);
    let moved = list.with_extension("moved");
    std::fs::rename(&list, &moved).unwrap();
    std::fs::create_dir_all(list.join("held")).unwrap();
    let _ = keep(&store, Conversation::default(), 2..3);
    store.start_new(|| {}).unwrap();
    assert!(store.release(0, &[]).is_err());
    std::fs::remove_dir_all(&list).unwrap();
    std::fs::rename(&moved, &list).unwrap();
    assert_eq!(read(&store), numbers(0, 2, false), "all still there");
}

/// #797, the fresh review: stopped after its slot's last occupant was
/// dropped and while the new words are written, the list never names that
/// occupant over them.
#[test]
fn a_stop_while_setting_aside_never_reads_words_as_another_number() {
    let (config, _scratch, key) = kept("stopped-setting");
    let store = ConversationStore::of(&config, &key).unwrap();
    for at in 0..ASIDE_SLOTS {
        let _ = keep(&store, Conversation::default(), at..=at);
        store.start_new(|| {}).unwrap();
    }
    // Exchange 96 takes 0's slot: its answer's last part can't be
    // removed, so the write stops after both first parts are written.
    let blocked = entries(&config.scheduler.conversation).join("aside-assistant-0-2");
    std::fs::create_dir_all(blocked.join("held")).unwrap();
    let _ = keep(&store, Conversation::default(), ASIDE_SLOTS..=ASIDE_SLOTS);
    store.start_new(|| {}).unwrap();
    // `read` checks each number's words are its own.
    assert_eq!(read(&store), numbers(1, ASIDE_SLOTS, false));
}

/// #797, the fresh review: letting go removes the words before the list
/// stops naming them, so a stop between never leaves words unnamed; and
/// what it let go to only moves on.
#[test]
fn letting_go_removes_the_words_first() {
    let (config, _scratch, key) = kept("release-order");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    store.start_new(|| {}).unwrap();
    let blocked = entries(&config.scheduler.conversation).join("aside-user-1-2");
    std::fs::create_dir_all(blocked.join("held")).unwrap();
    assert!(store.release(1, &[]).is_err());
    let vault = vault(&config, &key);
    let listed = || match ConversationStore::read_aside(&vault) {
        Ok(Listed::Read(aside)) => Some((aside.held.len(), aside.read_to)),
        Ok(Listed::Corrupt(_)) | Err(_) => None,
    };
    assert_eq!(listed(), Some((2, None)), "still named");
    std::fs::remove_dir_all(&blocked).unwrap();
    store.release(1, &[]).unwrap();
    assert_eq!(listed(), Some((0, Some(1))));
    store.release(0, &[]).unwrap();
    assert_eq!(listed(), Some((0, Some(1))), "only moves on");
}

/// #797, the fresh review: a conversation still in an older store's slots
/// is set aside from where it is.
#[test]
fn an_older_stores_conversation_is_set_aside_from_its_slots() {
    let (config, _scratch, key) = kept("legacy");
    let store = ConversationStore::of(&config, &key).unwrap();
    let vault = vault(&config, &key);
    for number in 9..12 {
        let [user, assistant] = ConversationStore::sides(slot(number, super::super::LEGACY_SLOTS));
        plant(&vault, &user, said(number).user.as_bytes());
        plant(&vault, &assistant, said(number).assistant.as_bytes());
    }
    let index = serde_json::json!({"next": 12, "kept": 3});
    plant(
        &vault,
        super::super::INDEX,
        &serde_json::to_vec(&index).unwrap(),
    );
    assert_eq!(read(&store), numbers(9, 12, false), "read where it is");
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), numbers(9, 12, false), "set aside");
}

/// #866: the number the next exchange will have rises with each exchange
/// kept, across new conversations: every one said before has a lower one.
#[test]
fn the_next_number_counts_every_exchange_across_conversations() {
    let (config, _scratch, key) = kept("next");
    let store = ConversationStore::of(&config, &key).unwrap();
    assert_eq!(store.next_number().unwrap(), 0);
    let _ = keep(&store, Conversation::default(), 0..3);
    assert_eq!(store.next_number().unwrap(), 3);
    store.start_new(|| {}).unwrap();
    assert_eq!(
        store.next_number().unwrap(),
        3,
        "a new conversation goes on from the last"
    );
    let _ = keep(&store, Conversation::default(), 3..4);
    assert_eq!(store.next_number().unwrap(), 4);
    // Past what a conversation keeps, it still counts every one.
    store.start_new(|| {}).unwrap();
    let many = u64::try_from(MAX_EXCHANGES).unwrap() * 2;
    let _ = keep(&store, Conversation::default(), 4..4 + many);
    assert_eq!(store.next_number().unwrap(), 4 + many);
}

/// What the loop reads: each exchange's number and the server it went to.
fn servers(store: &ConversationStore<'_>) -> Vec<(u64, String)> {
    let read = store.for_loop().unwrap();
    read.into_iter()
        .map(|(number, read)| (number, read.server))
        .collect()
}

/// #806: each exchange keeps the model server it went to, as the
/// conversation is compacted, and set aside; one from before is not known.
#[test]
fn each_exchange_keeps_the_server_it_went_to() {
    let (config, _scratch, key) = kept("servers");
    let store = ConversationStore::of(&config, &key).unwrap();
    let total = u64::try_from(MAX_EXCHANGES).unwrap() + 4;
    let name = |number: u64| match number % 3 {
        0 => String::new(),
        1 => String::from("localhost:11434"),
        _ => String::from("openrouter.ai:443"),
    };
    let mut conversation = Conversation::default();
    for at in 0..total {
        conversation.push(said(at), &Bounds::LEAST);
        let server = Some(name(at)).filter(|server| !server.is_empty());
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, server.as_deref())
                .unwrap()
        );
    }
    assert!(conversation.exchanges.len() < usize::try_from(total).unwrap());
    let all: Vec<_> = (0..total).map(|number| (number, name(number))).collect();
    assert_eq!(servers(&store), all);
    store.start_new(|| {}).unwrap();
    assert_eq!(servers(&store), all, "all set aside");
    // An index from before servers were kept goes on from none.
    let _ = keep(&store, Conversation::default(), total..=total);
    let vault = vault(&config, &key);
    let index = ConversationStore::read_index(&vault).unwrap().unwrap();
    let older = Index {
        servers: Vec::new(),
        ..index
    };
    ConversationStore::write_index(&vault, &older).unwrap();
    let mut conversation = store.resume().unwrap();
    conversation.push(said(total + 1), &Bounds::LEAST);
    store
        .keep_if(|| true, &conversation, None, None, Some("a:443"))
        .unwrap();
    let newest = servers(&store).split_off(usize::try_from(total).unwrap());
    let expected = [(total, String::new()), (total + 1, String::from("a:443"))];
    assert_eq!(newest, expected);
}

/// #806: what the loop passed over isn't let go with what it read after it,
/// and is set aside when the conversation lets it go.
#[test]
fn what_the_loop_passed_over_is_kept_for_it() {
    let (config, _scratch, key) = kept("waiting");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..3);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 3..6);
    // It read to 5, but for 1, set aside, and 4, in the conversation.
    store.release(5, &[1, 4]).unwrap();
    let here = [(1, false), (3, false), (4, false), (5, false)];
    assert_eq!(read(&store), here);
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), [(1, false), (4, false)]);
    // Read at last, they go.
    store.release(5, &[4]).unwrap();
    assert_eq!(read(&store), [(4, false)]);
    store.release(5, &[]).unwrap();
    assert_eq!(read(&store), []);
}

/// #806: one that waits isn't let go for a newer whose number gives the
/// same slot, while another is free; with none, the oldest is.
#[test]
fn one_that_waits_keeps_its_slot_while_another_is_free() {
    let (config, _scratch, key) = kept("slots");
    let store = ConversationStore::of(&config, &key).unwrap();
    let total = ASIDE_SLOTS * 2;
    for at in 0..total {
        let _ = keep(&store, Conversation::default(), at..=at);
        store.start_new(|| {}).unwrap();
        // It reads all but the first of each round of the slots, and two.
        let waiting: Vec<u64> = (0..=at).filter(|n| [0, 1, 96, 97].contains(n)).collect();
        store.release(at, &waiting).unwrap();
    }
    let waits = [0, 1, 96, 97].map(|number| (number, false));
    assert_eq!(read(&store), waits);
    let vault = vault(&config, &key);
    let Ok(Listed::Read(aside)) = ConversationStore::read_aside(&vault) else {
        unreachable!("a list");
    };
    let slots: Vec<u64> = aside.held.iter().map(Held::at).collect();
    assert_eq!(slots, [0, 1, 2, 3]);
    // Read, its sides go, wherever they are.
    store.release(total - 1, &[0, 97]).unwrap();
    assert_eq!(read(&store), [(0, false), (97, false)]);
    assert!(!exists(&vault, "aside-user-2") && exists(&vault, "aside-user-3"));
    // Every slot taken: the oldest goes.
    for at in total..total + ASIDE_SLOTS {
        let _ = keep(&store, Conversation::default(), at..=at);
        store.start_new(|| {}).unwrap();
    }
    let held = read(&store);
    let first: Vec<u64> = held.iter().take(2).map(|(number, _)| *number).collect();
    assert_eq!(
        (held.len(), first),
        (
            usize::try_from(ASIDE_SLOTS).unwrap(),
            vec![total, total + 1]
        )
    );
}

/// Its reason says where it's damaged, never what it holds.
#[test]
fn a_damaged_lists_reason_says_nothing_it_holds() {
    let (config, _scratch, key) = kept("reason");
    let vault = vault(&config, &key);
    plant(&vault, ASIDE, crate::error::marked::record().as_bytes());
    let Listed::Corrupt(why) = ConversationStore::read_aside(&vault).unwrap() else {
        unreachable!("it read");
    };
    crate::error::marked::is_unsaid_in(&why, "the exchanges set aside are corrupt");
}

/// A list naming a slot there isn't, or a number twice, isn't one.
#[test]
fn a_list_naming_no_slot_or_a_number_twice_is_corrupt() {
    let (config, _scratch, key) = kept("bad-slots");
    let vault = vault(&config, &key);
    for (list, whole) in [
        (r#"{"held":[{"number":1,"slot":95},{"number":2}]}"#, true),
        (r#"{"held":[{"number":1,"slot":96}]}"#, false),
        (r#"{"held":[{"number":1,"slot":2},{"number":2}]}"#, false),
        (r#"{"held":[{"number":1},{"number":1,"slot":5}]}"#, false),
    ] {
        plant(&vault, "aside", list.as_bytes());
        let read = ConversationStore::read_aside(&vault);
        assert_eq!(matches!(read, Ok(Listed::Read(_))), whole, "{list}");
    }
}

/// Whether a number still names the exchange the loop was given is asked of
/// what's there now, also of one set aside: another one's words are told.
#[test]
fn what_is_set_aside_is_compared_by_its_words() {
    let (config, _scratch, key) = kept("same-words");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 2..3);
    let same = |number, there: &ChatExchange| *there == said(number);
    assert_eq!(store.loop_still_has(&[0, 1, 2], same), Ok(true));
    for other in 0..3 {
        let one_differs = |number, there: &ChatExchange| number != other || *there != said(other);
        let still = store.loop_still_has(&[0, 1, 2], one_differs);
        assert_eq!(still, Ok(false), "{other}");
    }
}

/// A list that never will open, damaged on the disk, starts over as one that
/// doesn't decode: neither the next conversation nor the loop waits for it.
#[test]
fn a_list_that_never_opens_starts_over() {
    let (config, _scratch, key) = kept("list-shut");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..2);
    let path = config.scheduler.conversation.join(ASIDE);
    std::fs::write(&path, b"not sealed").unwrap();
    let list = ConversationStore::read_aside(&vault(&config, &key));
    assert!(matches!(list, Ok(Listed::Corrupt(_))));
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), numbers(0, 2, false));
}

/// One set aside that goes keeps no other from waiting: the loop passed over
/// both, and the one the conversation still holds is set aside as it ends.
#[test]
fn one_that_goes_keeps_no_other_from_waiting() {
    let (config, _scratch, key) = kept("waits-on");
    let store = ConversationStore::of(&config, &key).unwrap();
    let _ = keep(&store, Conversation::default(), 0..1);
    store.start_new(|| {}).unwrap();
    let _ = keep(&store, Conversation::default(), 1..2);
    store.release(1, &[0, 1]).unwrap();
    let vault = vault(&config, &key);
    store
        .let_go_aside(&vault, |held| held.number() == 0)
        .unwrap();
    store.start_new(|| {}).unwrap();
    assert_eq!(read(&store), numbers(1, 2, false));
}

/// Which run answered an exchange set aside isn't forgotten as another is set
/// aside and a read fails in passing.
#[test]
fn a_read_that_fails_in_passing_forgets_no_run() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let run = "run-0123456789abcdef01234567";
    let exchange = |user: &str| ChatExchange {
        user: user.to_owned(),
        assistant: String::from("Yes."),
    };
    let talk = |user| Conversation {
        exchanges: vec![exchange(user)],
        ..Conversation::default()
    };
    let mut nth = 0;
    loop {
        let (config, _scratch, key) = kept(&format!("aside-passing-{nth}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        for user in ["one", "two"] {
            let kept = store.keep_if(|| true, &talk(user), Some(run), None, None);
            assert!(kept.unwrap());
            if user == "two" {
                fail_from(Step::Read, nth, 2);
            }
            drop(store.start_new(|| {}));
        }
        let came = fail_no_more();
        let read = store.for_loop().unwrap();
        let first = read
            .first()
            .map(|(number, read)| (*number, read.run.as_deref()));
        assert_eq!(first, Some((0, Some(run))), "{nth}");
        if !came {
            break;
        }
        nth += 1;
    }
    assert!(nth > 5, "{nth} reads");
}
