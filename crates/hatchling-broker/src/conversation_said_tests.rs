//! WO-081: what the owner said is kept in the conversation's store, across
//! conversations, whatever stops it. No message is in an assertion's output.

use hatchling_vault::{MasterKey, Secret, Store};

use super::*;
use crate::conversation_store::tests::kept;

/// What the tests' messages say: no other bytes hold it.
const WORDS: &str = "zorgvuldig-zq";

const fn new(text: &str) -> New<'_> {
    New {
        chat: "",
        at: 100,
        to: Some("api.example:443"),
        marked: false,
        cut: None,
        text,
    }
}

fn keep(said: &Said<'_>, new: &New<'_>) -> u64 {
    said.keep(new, || true, || 0).unwrap().unwrap()
}

fn vault<'k>(config: &Config, key: &'k MasterKey) -> SealedVault<'k> {
    SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION).unwrap()
}

fn plant(config: &Config, key: &MasterKey, name: &str, bytes: &[u8]) {
    let secret = Secret::new(bytes.to_vec()).unwrap();
    vault(config, key)
        .store(&name.parse().unwrap(), &secret)
        .unwrap();
}

fn ids(read: &Read) -> Vec<u64> {
    read.messages.iter().map(|message| message.id).collect()
}

/// A page's worth of text, or a little less than half of one.
fn long() -> String {
    "word ".repeat(2600)
}

/// A message stays past new conversations and a restart, with its day,
/// place and server; a new conversation counts it as an earlier one's, and
/// one sent before that, given to a run after, as its own.
#[test]
fn a_message_stays_past_its_conversation() {
    let (config, _scratch, key) = kept("said-stays");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    assert!(said.read().unwrap() == Read::default(), "it differs");
    keep(&said, &new("one"));
    store.start_new(|| {}).unwrap();
    let marked = New {
        marked: true,
        cut: Some(2),
        chat: "side",
        to: None,
        at: 200,
        text: "two",
    };
    keep(&said, &marked);
    keep(&said, &new("three"));
    // Sent in the last conversation, and given to a run in this one.
    said.keep(&new("late"), || true, || 1).unwrap().unwrap();
    // As after a restart: another's store, nothing in memory.
    let read = Said::of(&config, &key).unwrap().read().unwrap();
    assert!(!read.unread);
    let kept: Vec<_> = read
        .messages
        .iter()
        .map(|message| (message.id, message.at, message.conversation))
        .collect();
    assert_eq!(kept, [(0, 100, 0), (1, 200, 0), (2, 100, 1), (3, 100, 0)]);
    let [first, second, ..] = read.messages.as_slice() else {
        unreachable!("four were kept");
    };
    assert!(first.text == "one" && first.chat.is_empty() && first.cut.is_none());
    assert_eq!(
        (first.to.as_str(), first.marked),
        ("api.example:443", false)
    );
    assert!(second.text == "two" && second.chat == "side");
    assert_eq!((second.to.as_str(), second.marked), ("", true));
    assert_eq!(second.cut, Some(2));
}

/// None is kept when the owner turned it off as it was being, or for a
/// conversation they deleted what they wrote in, sent there late.
#[test]
fn a_late_message_isnt_kept_where_the_owner_said_no() {
    let (config, _scratch, key) = kept("said-late");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    assert_eq!(said.keep(&new("no"), || false, || 0), Ok(None));
    assert_eq!(said.pages(), Ok(Vec::new()));
    keep(&said, &new("one"));
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(said.keep(&new("late"), || true, || 1), Ok(None));
    assert!(said.keep(&new("now"), || true, || 0).unwrap().is_some());
}

/// "Delete what I wrote in this one" with nothing kept yet: what's sent
/// late in it still isn't kept.
#[test]
fn an_empty_conversation_deleted_stays_deleted() {
    let (config, _scratch, key) = kept("said-empty-deleted");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    store.start_new(|| {}).unwrap();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(said.keep(&new("late"), || true, || 1), Ok(None));
}

/// The second choice at "New conversation" deletes what was written in the
/// one that ends, in that chat, and nothing of any other.
#[test]
fn a_new_conversation_may_delete_what_was_written_in_the_last() {
    let (config, _scratch, key) = kept("said-goes");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let before = keep(&said, &new("before"));
    store.start_new(|| {}).unwrap();
    keep(&said, &new("this"));
    let side = keep(
        &said,
        &New {
            chat: "side",
            ..new("side")
        },
    );
    keep(&said, &new("this too"));
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.unread), (2, false));
    assert_eq!(ids(&said.read().unwrap()), [before, side]);
    let after = keep(&said, &new("after"));
    store.start_new(|| {}).unwrap();
    assert_eq!(ids(&said.read().unwrap()), [before, side, after]);
}

/// Another chat's own conversation of the same number stays.
#[test]
fn a_new_conversation_deletes_nothing_of_another_chat() {
    let (config, _scratch, key) = kept("said-goes-here");
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new("this"));
    let side = New {
        chat: "side",
        ..new("side")
    };
    let side = keep(&said, &side);
    let store = ConversationStore::of(&config, &key).unwrap();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(ids(&said.read().unwrap()), [side]);
}

/// What was set aside of it for the memory loop goes too, and none of
/// the conversations before it, whether or not messages are kept.
#[test]
fn a_new_conversation_may_let_go_of_what_was_set_aside() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation, MAX_EXCHANGES};
    let (config, _scratch, key) = kept("said-aside-long");
    let store = ConversationStore::of(&config, &key).unwrap();
    let talk = |many: usize| {
        let mut conversation = Conversation::default();
        for at in 0..many {
            let exchange = ChatExchange {
                user: format!("number {at}"),
                assistant: String::from("Yes."),
            };
            conversation.push(exchange, &Bounds::LEAST);
            let done = store.keep_if(|| true, &conversation, None, None, None);
            assert!(done.unwrap());
        }
    };
    talk(3);
    store.start_new(|| {}).unwrap();
    talk(MAX_EXCHANGES + 5);
    assert_eq!(store.for_loop().unwrap().len(), MAX_EXCHANGES + 8);
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(store.for_loop().unwrap().len(), 3);
}

/// Deleting a chat deletes what was written in it, and nothing else.
#[test]
fn a_deleted_chats_messages_go() {
    let (config, _scratch, key) = kept("said-chat");
    let said = Said::of(&config, &key).unwrap();
    let main = keep(&said, &new("main"));
    for chat in ["side", "other", "side"] {
        keep(&said, &New { chat, ..new(chat) });
    }
    assert_eq!(said.forget_chat("side").unwrap().messages, 2);
    let read = said.read().unwrap();
    assert_eq!(ids(&read), [main, main + 2]);
    let list: Option<List> = ConversationStore::read_whole(&vault(&config, &key), LIST).unwrap();
    assert!(!list.unwrap().chats.contains_key("side"));
}

/// Messages go in pages of at most an entry each, a deleted one's number is
/// never another's, and one asked for goes whole.
#[test]
fn pages_fill_and_numbers_are_never_given_twice() {
    let (config, _scratch, key) = kept("said-pages");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    let given: Vec<u64> = (0..5).map(|_| keep(&said, &new(&text))).collect();
    assert_eq!(given, [0, 1, 1024, 1025, 2048]);
    let gone = said.forget(|message| message.id == 1025 || message.id == 2048);
    assert_eq!(
        gone.unwrap(),
        Gone {
            messages: 2,
            unread: false
        }
    );
    assert_eq!(keep(&said, &new("next")), 2049);
    let read = said.read().unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1, 1024, 2049], false));
    // None left of a page: it isn't taken for one that was lost.
    said.forget(|message| message.id == 1024).unwrap();
    assert!(!said.read().unwrap().unread);
    // Not even once all went.
    said.clear().unwrap();
    assert_eq!(said.pages(), Ok(Vec::new()));
    assert!(said.read().unwrap() == Read::default(), "it differs");
    assert_eq!(keep(&said, &new("again")), 3 * NUMBERS);
}

/// A page takes as many messages as it has numbers, and no more.
#[test]
fn a_page_ends_with_its_numbers() {
    let (config, _scratch, key) = kept("said-numbers");
    let said = Said::of(&config, &key).unwrap();
    let full = Page {
        next: NUMBERS - 1,
        said: Vec::new(),
    };
    plant(&config, &key, "said-0", &Said::encoded(&full).unwrap());
    plant(&config, &key, LIST, br#"{"next":0}"#);
    assert_eq!(keep(&said, &new("last")), NUMBERS - 1);
    assert_eq!(keep(&said, &new("next")), NUMBERS);
    assert_eq!(said.pages(), Ok(vec![0, 1]), "in the next page");
}

/// Past the most pages the oldest go, first, and that's said; numbers that
/// went aren't taken for ones lost.
#[test]
fn past_the_most_the_oldest_go_first() {
    let (config, _scratch, key) = kept("said-full");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    let first = keep(&said, &new(&text));
    // As if a year had filled it: the last page's number stands for them.
    let page = |id| {
        let kept = Page {
            next: 1,
            said: vec![Message {
                id,
                at: 1,
                conversation: 0,
                chat: String::new(),
                to: String::new(),
                marked: false,
                cut: None,
                text: text.clone(),
            }],
        };
        Said::encoded(&kept).unwrap()
    };
    for number in 1..1024 {
        plant(&config, &key, &page_name(number), &page(number * NUMBERS));
    }
    assert_eq!(said.full(), Ok(false));
    assert_eq!(ids(&said.read().unwrap()).first(), Some(&first));
    keep(&said, &new(&text));
    assert_eq!(
        said.pages().unwrap().len(),
        PAGES,
        "there's room in the last"
    );
    keep(&said, &new(&text));
    let read = said.read().unwrap();
    assert_eq!(said.pages().unwrap().len(), PAGES);
    assert_eq!(ids(&read).first(), Some(&NUMBERS));
    assert_eq!((said.full(), read.unread), (Ok(true), false));
    said.clear().unwrap();
    assert_eq!(said.full(), Ok(false));
}

/// A page that doesn't open or decode, or is missing between two others,
/// is said to be; the rest is read, kept and deleted still, and what's
/// unread is left as it is.
#[test]
fn what_cant_be_read_is_said_to_be() {
    let (config, _scratch, key) = kept("said-unread");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    for _ in 0..6 {
        keep(&said, &new(&text));
    }
    let whole = b"not a page";
    plant(&config, &key, "said-1", whole);
    let read = said.read().unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1, 2048, 2049], true));
    let before = said.read_before(2049, 1).unwrap();
    assert_eq!((ids(&before), before.unread), (vec![2048], false));
    let all = said.read_before(2049, 1 << 20).unwrap();
    assert_eq!((ids(&all), all.unread), (vec![0, 1, 2048], true));
    let gone = said.forget(|message| message.id == 0).unwrap();
    assert_eq!((gone.messages, gone.unread), (1, true));
    let left = vault(&config, &key).fetch(&"said-1".parse().unwrap());
    assert!(left.unwrap().as_bytes() == whole, "left as it was");
    ConversationStore::remove(&vault(&config, &key), "said-1").unwrap();
    assert!(said.read().unwrap().unread, "missing between two");
    // The last one unread: the next message starts another.
    plant(&config, &key, "said-2", whole);
    assert_eq!(keep(&said, &new("next")), 3 * NUMBERS);
    // Another key opens none: that's an error, not nothing.
    let other = MasterKey::generate().unwrap();
    let read = Said::of(&config, &other).unwrap().read();
    assert!(read.is_err() || read.is_ok_and(|read| read.unread && read.messages.is_empty()));
    said.clear().unwrap();
    assert!(
        said.read().unwrap() == Read::default(),
        "read or not, all go"
    );
}

/// A list lost or broken loses no message: where each chat stood is read
/// off the pages, and no number is given twice.
#[test]
fn a_broken_list_heals_from_the_pages() {
    for broken in [None, Some(b"{".as_slice()), Some(br#"{"next":1,"x":2}"#)] {
        let (config, _scratch, key) = kept("said-list");
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        keep(&said, &new("one"));
        store.start_new(|| {}).unwrap();
        keep(&said, &new("two"));
        match broken {
            Some(bytes) => plant(&config, &key, LIST, bytes),
            None => ConversationStore::remove(&vault(&config, &key), LIST).unwrap(),
        }
        assert_eq!(keep(&said, &new("three")), 2);
        // Told apart from the two before it: deleting it leaves those.
        store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
        assert_eq!(ids(&said.read().unwrap()), [0, 1]);
    }
}

/// A stop between the list and the page, or before the oldest went, leaves
/// a store that goes on: nothing lost, nothing given twice.
#[test]
fn a_stop_between_two_writes_loses_nothing() {
    let (config, _scratch, key) = kept("said-stop");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    keep(&said, &new(&text));
    keep(&said, &new(&text));
    // The list says the next page is there, and it isn't yet.
    let list = List {
        next: 1,
        full: false,
        chats: BTreeMap::from([(String::new(), Talks::default())]),
    };
    Said::write_list(&vault(&config, &key), &list).unwrap();
    assert!(!said.read().unwrap().unread);
    assert_eq!(keep(&said, &new(&text)), NUMBERS);
    // The page is there, and the list doesn't say so.
    let list = List { next: 0, ..list };
    Said::write_list(&vault(&config, &key), &list).unwrap();
    keep(&said, &new(&text));
    assert_eq!(keep(&said, &new(&text)), 2 * NUMBERS);
}

/// Nothing a message says is on the disk in clear, nor in what's written
/// when one is shown for debugging.
#[test]
fn no_word_is_on_the_disk_in_clear_or_in_a_debug_form() {
    let (config, scratch, key) = kept("said-clear");
    let said = Said::of(&config, &key).unwrap();
    let sent = new(WORDS);
    keep(&said, &sent);
    let read = said.read().unwrap();
    let shown = format!("{sent:?}{read:?}");
    assert!(!shown.contains(WORDS));
    let mut folders = vec![scratch.0.clone()];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            files += 1;
            let bytes = std::fs::read(&path).unwrap();
            let found = bytes
                .windows(WORDS.len())
                .any(|part| part == WORDS.as_bytes());
            assert!(!found, "{}", path.display());
        }
    }
    assert!(files > 1);
}

/// What the memory loop still has of the last conversation goes with what
/// the owner wrote in it, and what's set aside of earlier ones stays.
#[test]
fn deleting_what_was_written_reaches_what_is_set_aside_of_it() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
    let (config, _scratch, key) = kept("said-aside");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let talk = |user: &str| {
        let mut conversation = Conversation::default();
        let exchange = ChatExchange {
            user: user.to_owned(),
            assistant: String::from("Yes."),
        };
        conversation.push(exchange, &Bounds::LEAST);
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, None)
                .unwrap()
        );
        keep(&said, &new(user));
    };
    talk("first");
    store.start_new(|| {}).unwrap();
    talk("second");
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    let left = store.for_loop().unwrap();
    assert_eq!(left.len(), 1);
    assert!(
        left.first().unwrap().1.exchange.user == "first",
        "it differs"
    );
}
