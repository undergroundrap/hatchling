//! A memory that can't be read takes none of the others with it, and is
//! given again once it can be read (#1538).

use std::str::FromStr as _;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::look_tests::{Shelf, ask, given, holding, look, principal, recall_tag, recalled, root};
use super::*;

const KEPT: [(&str, &str); 3] = [
    ("kept-a", "Likes tea."),
    ("kept-b", "Lives in York."),
    ("kept-c", "Tea is at four."),
];

/// Makes what `shelf` has the index of version 3 that a store kept before.
fn of_version_3(shelf: &Shelf) {
    let mut index = shelf.index.lock().unwrap();
    let kept: serde_json::Value = serde_json::from_slice(index.as_ref().unwrap()).unwrap();
    let old = serde_json::json!({"version": 3, "entries": kept.get("entries").unwrap()});
    *index = Some(serde_json::to_vec(&old).unwrap());
}

fn unread(shelf: &Shelf, id: &str) {
    shelf.unread.lock().unwrap().insert(id.to_owned());
}

fn writes(shelf: &Shelf) -> usize {
    shelf.writes.swap(0, Ordering::SeqCst)
}

fn alone(store: &MemoryStore, ask: &RecallAsk<'_>) -> Recalled {
    recalled(store, &Beside::default(), ask)
}

/// What a store with [`KEPT`] whose index must be built again gives with
/// `kept-b` unread, asked for nothing, for words and for one.
fn gives_the_others(store: &MemoryStore) {
    let found = alone(store, &ask(&[], None, 4096));
    assert_eq!(given(&found), ["kept-c", "kept-a"]);
    assert_eq!(found.left_out, 1);
    let words = [String::from("tea")];
    let found = alone(store, &ask(&words, None, 4096));
    assert_eq!((given(&found).len(), found.left_out), (2, 1));
    for (id, count, left_out) in [("kept-a", 1, 0), ("kept-b", 0, 1), ("kept-none", 0, 0)] {
        let id = MemoryId::from_str(id).unwrap();
        let found = alone(store, &ask(&[], Some(&id), 4096));
        assert_eq!(
            (given(&found).len(), found.left_out),
            (count, left_out),
            "{id}"
        );
    }
}

/// With an index of a version before, which every item is read for, a damaged
/// one stops neither a recall, a search, a read of another nor a keep. It's
/// counted, and it stays as it is.
#[test]
fn one_memory_that_cant_be_read_takes_none_with_it() {
    let root = root("one-damaged");
    let (store, shelf) = holding(&root, &KEPT, false);
    of_version_3(&shelf);
    let b = String::from("kept-b");
    (shelf.items.lock().unwrap()).insert(b.clone(), b"{\"id\":".to_vec());
    gives_the_others(&store);
    assert_eq!(writes(&shelf), 1, "the index, once");
    let id = MemoryId::from_str("kept-d").unwrap();
    let record = KeptRecord::agent_words(None, None, None, 9);
    let user = MemoryScope::User;
    let keep = store.keep(&principal(), &user, &id, "New.", &[recall_tag()], record);
    keep.unwrap();
    let found = alone(&store, &ask(&[], None, 4096));
    assert_eq!(given(&found), ["kept-d", "kept-c", "kept-a"]);
    assert_eq!(found.left_out, 1);
    assert!(store.remove(&principal(), &user, &id).unwrap());
    let is_as_it_was = || {
        let items = shelf.items.lock().unwrap();
        items.get(&b).is_some_and(|bytes| bytes == b"{\"id\":")
    };
    assert!(is_as_it_was());
    // Kept again as the first thing after the upgrade, it's no different.
    of_version_3(&shelf);
    let record = KeptRecord::agent_words(None, None, None, 9);
    let keep = store.keep(&principal(), &user, &id, "New.", &[recall_tag()], record);
    keep.unwrap();
    assert_eq!(alone(&store, &ask(&[], None, 4096)).left_out, 1);
    assert!(is_as_it_was());
    let _ = std::fs::remove_dir_all(&root);
}

/// One that couldn't be read for a while is in the index again, by itself, at
/// the first recall that can read it. Until then nothing is written, and one
/// that's gone meanwhile is counted no more.
#[test]
fn a_memory_that_can_be_read_again_is_given_again() {
    let root = root("read-again");
    let (store, shelf) = holding(&root, &KEPT, false);
    of_version_3(&shelf);
    unread(&shelf, "kept-b");
    unread(&shelf, "kept-c");
    let start = || alone(&store, &ask(&[], None, 4096));
    assert_eq!((given(&start()), start().left_out), (vec!["kept-a"], 2));
    assert_eq!(writes(&shelf), 1, "the index, once");
    // What stops it may be another thing the next time.
    *shelf.failing.lock().unwrap() = Some(String::from("kept-b"));
    assert_eq!(start().left_out, 2);
    *shelf.failing.lock().unwrap() = None;
    shelf.items.lock().unwrap().remove("kept-c");
    shelf.unread.lock().unwrap().clear();
    let found = start();
    assert_eq!(
        (given(&found), found.left_out),
        (vec!["kept-b", "kept-a"], 0)
    );
    assert_eq!(writes(&shelf), 1, "the index with it");
    assert_eq!(given(&start()), ["kept-b", "kept-a"]);
    assert_eq!(writes(&shelf), 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// One written again under its id is read, so it's unread no more.
#[test]
fn a_memory_kept_again_is_no_longer_unread() {
    let root = root("kept-again");
    let (store, shelf) = holding(&root, &KEPT, false);
    of_version_3(&shelf);
    unread(&shelf, "kept-b");
    assert_eq!(alone(&store, &ask(&[], None, 4096)).left_out, 1);
    let id = MemoryId::from_str("kept-b").unwrap();
    let record = KeptRecord::agent_words(None, None, None, 9);
    let user = MemoryScope::User;
    let keep = store.keep(&principal(), &user, &id, "New.", &[recall_tag()], record);
    keep.unwrap();
    shelf.unread.lock().unwrap().clear();
    let found = alone(&store, &ask(&[], None, 4096));
    assert_eq!(given(&found), ["kept-b", "kept-c", "kept-a"]);
    assert_eq!(found.left_out, 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// One damaged since the index was made isn't given whole but counted, and
/// the others are given.
#[test]
fn one_damaged_since_the_index_was_made_is_counted() {
    let root = root("damaged-since");
    let (store, shelf) = holding(&root, &KEPT, false);
    unread(&shelf, "kept-b");
    gives_the_others(&store);
    shelf.unread.lock().unwrap().clear();
    let found = alone(&store, &ask(&[], None, 4096));
    assert_eq!((given(&found).len(), found.left_out), (3, 0));
    let _ = std::fs::remove_dir_all(&root);
}

/// A store that fails says nothing about its items: it's an error, and no
/// index is kept that would leave them out.
#[test]
fn a_store_that_fails_leaves_no_memory_out() {
    let root = root("store-fails");
    let (store, shelf) = holding(&root, &KEPT, false);
    let start = || {
        let (me, user) = (principal(), [MemoryScope::User]);
        store.recall_budgeted(&me, &user, &recall_tag(), 50, &ask(&[], None, 4096))
    };
    *shelf.failing.lock().unwrap() = Some(String::from("kept-b"));
    assert!(matches!(start(), Err(Error::Io { .. })), "given whole");
    of_version_3(&shelf);
    assert!(matches!(start(), Err(Error::Io { .. })), "read to list it");
    assert_eq!(writes(&shelf), 0);
    *shelf.failing.lock().unwrap() = None;
    let found = start().unwrap();
    assert_eq!((given(&found).len(), found.left_out), (3, 0));
    let _ = std::fs::remove_dir_all(&root);
}

/// A removal whose index can't be made, as the store fails, doesn't stop the
/// purge: what else is past its time still goes.
#[test]
fn a_store_that_fails_partway_doesnt_stop_the_purge() {
    let root = root("purge-fails");
    let (store, shelf) = holding(&root, &KEPT, false);
    let brief = RetentionPolicy::Ttl { ttl_secs: 10 };
    for id in ["kept-d", "kept-e"] {
        let (me, id) = (principal(), MemoryId::from_str(id).unwrap());
        let tags = [recall_tag()];
        let written = store.write(&me, &MemoryScope::User, &id, "Brief.", &tags, brief, 1);
        written.unwrap();
    }
    of_version_3(&shelf);
    *shelf.failing.lock().unwrap() = Some(String::from("kept-a"));
    assert_eq!(store.purge_expired(50).unwrap(), 0);
    let ids: Vec<String> = shelf.items.lock().unwrap().keys().cloned().collect();
    assert_eq!(ids, ["kept-a", "kept-b", "kept-c"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// One of a chat this one may read that can't be read is counted too, damaged
/// before its index was made or since, and nothing is written there.
#[test]
fn a_memory_of_another_chat_that_cant_be_read_is_counted() {
    let root = root("unread-there");
    let (own, _) = holding(&root, &[("kept-own", "Likes tea.")], false);
    let (trip, shelf) = look(&root, "the chat “Trip”", &KEPT, false);
    let looks = [trip];
    let beside = Beside {
        looks: &looks,
        ..Beside::default()
    };
    let start = |shelf: &Arc<Shelf>, how: &str| {
        let found = recalled(&own, &beside, &ask(&[], None, 4096));
        assert_eq!(found.items.len() + found.index.len(), 3, "{how}");
        assert_eq!((found.left_out, writes(shelf)), (1, 0), "{how}");
        assert!(!given(&found).contains(&"kept-b"), "{how}");
    };
    unread(&shelf, "kept-b");
    start(&shelf, "since");
    of_version_3(&shelf);
    start(&shelf, "before");
    shelf.unread.lock().unwrap().clear();
    *shelf.failing.lock().unwrap() = Some(String::from("kept-b"));
    *shelf.index.lock().unwrap() = Some(index_of(&KEPT));
    start(&shelf, "a failure");
    let _ = std::fs::remove_dir_all(&root);
}

/// The index a store that has `kept` keeps.
fn index_of(kept: &[(&str, &str)]) -> Vec<u8> {
    let root = root("index-of");
    let (_, shelf) = holding(&root, kept, false);
    let _ = std::fs::remove_dir_all(&root);
    let index = shelf.index.lock().unwrap().clone();
    index.unwrap()
}
