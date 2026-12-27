//! A recall that reads other chats' memories beside its own (#1494): named
//! and under one budget, with nothing written where it only looks.

use std::collections::BTreeMap;
use std::str::FromStr as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::item::SessionId;
use crate::prompt::{FOUND_IN_TOLD, index_line, render_recalled};
use crate::record::MemoryKind;

/// What a backing for these tests has: shared with the test, which counts
/// what's written, and can have it refuse to be read.
#[derive(Debug, Default)]
struct Shelf {
    items: Mutex<BTreeMap<String, Vec<u8>>>,
    index: Mutex<Option<Vec<u8>>>,
    writes: AtomicUsize,
    broken: AtomicBool,
}

#[derive(Debug, Clone, Default)]
struct OnShelf(Arc<Shelf>);

impl OnShelf {
    fn readable(&self) -> Result<(), Error> {
        if self.0.broken.load(Ordering::SeqCst) {
            return Err(Error::Corrupt);
        }
        Ok(())
    }

    fn wrote(&self) {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
    }
}

impl Backing for OnShelf {
    fn get(&self, _: &Space, id: &MemoryId) -> Result<Option<Vec<u8>>, Error> {
        self.readable()?;
        Ok(self.0.items.lock().unwrap().get(id.as_str()).cloned())
    }

    fn put(&self, _: &Space, id: &MemoryId, bytes: &[u8]) -> Result<(), Error> {
        self.wrote();
        let mut items = self.0.items.lock().unwrap();
        items.insert(id.as_str().to_owned(), bytes.to_vec());
        drop(items);
        Ok(())
    }

    fn remove(&self, _: &Space, id: &MemoryId) -> Result<bool, Error> {
        self.wrote();
        Ok(self.0.items.lock().unwrap().remove(id.as_str()).is_some())
    }

    fn ids(&self, _: &Space) -> Result<Vec<MemoryId>, Error> {
        self.readable()?;
        let items = self.0.items.lock().unwrap();
        items.keys().map(|id| MemoryId::from_str(id)).collect()
    }

    fn spaces(&self) -> Result<Vec<Space>, Error> {
        Ok(Vec::new())
    }

    fn get_index(&self, _: &Space) -> Result<Option<Vec<u8>>, Error> {
        self.readable()?;
        Ok(self.0.index.lock().unwrap().clone())
    }

    fn put_index(&self, _: &Space, bytes: &[u8]) -> Result<(), Error> {
        self.wrote();
        *self.0.index.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
}

/// A place of its own for one test's stores.
fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "hatchling-memory-look-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn principal() -> MemoryPrincipal {
    MemoryPrincipal {
        peer_uid: 7,
        session_id: SessionId::from_str("sess-look").unwrap(),
    }
}

fn recall_tag() -> Tag {
    Tag::from_str("recall").unwrap()
}

/// A store that has `kept`, each an id and its words, guidance when `rules`,
/// and its shelf with nothing counted yet.
fn holding(root: &Path, kept: &[(&str, &str)], rules: bool) -> (MemoryStore, Arc<Shelf>) {
    let backing = OnShelf::default();
    let shelf = Arc::clone(&backing.0);
    let store = MemoryStore::with_backing(root, Box::new(backing)).unwrap();
    for (at, (id, words)) in (1..).zip(kept) {
        let record = KeptRecord {
            kind: rules.then_some(MemoryKind::Guidance),
            ..KeptRecord::agent_words(None, None, None, at)
        };
        let id = MemoryId::from_str(id).unwrap();
        let tags = [recall_tag()];
        store
            .keep(&principal(), &MemoryScope::User, &id, words, &tags, record)
            .unwrap();
    }
    shelf.writes.store(0, Ordering::SeqCst);
    (store, shelf)
}

fn look(root: &Path, chat: &str, kept: &[(&str, &str)], rules: bool) -> (Look, Arc<Shelf>) {
    let (store, shelf) = holding(root, kept, rules);
    (Look::new(store, chat.to_owned()), shelf)
}

const fn ask<'a>(
    query: &'a [String],
    only: Option<&'a MemoryId>,
    index_bytes: usize,
) -> RecallAsk<'a> {
    RecallAsk {
        query,
        only,
        index_bytes,
        full_bytes: 4096,
    }
}

fn recalled(store: &MemoryStore, beside: &Beside<'_>, ask: &RecallAsk<'_>) -> Recalled {
    store
        .recall_beside(
            beside,
            (&principal(), &[MemoryScope::User]),
            &recall_tag(),
            50,
            ask,
        )
        .unwrap()
}

fn listed(recalled: &Recalled) -> Vec<&str> {
    recalled
        .index
        .iter()
        .map(|entry| entry.id.as_str())
        .collect()
}

/// What another chat has is ranked with the run's own, and names its chat in
/// the index and whole, told of once.
#[test]
fn a_memory_from_another_chat_names_it() {
    let root = root("names");
    let (own, _) = holding(&root, &[("kept-own", "Likes tea.")], false);
    let (trip, _) = look(
        &root,
        "the chat “Trip”",
        &[("kept-trip", "Tea on the train.")],
        false,
    );
    let looks = [trip];
    let beside = Beside {
        looks: &looks,
        ..Beside::default()
    };
    let found = recalled(&own, &beside, &ask(&[], None, 4096));
    assert_eq!(listed(&found).len(), 2);
    let from: Vec<(&str, &str)> = found
        .from
        .iter()
        .map(|from| (from.id.as_str(), from.chat.as_str()))
        .collect();
    assert_eq!(from, [("kept-trip", "the chat “Trip”")]);
    let block = render_recalled(&found);
    assert!(block.contains("- id kept-trip; FROM the chat “Trip”; kept"));
    assert!(block.contains(" bytes; FROM the chat “Trip”; kept"));
    assert!(block.contains("- id kept-own; kept"));
    assert_eq!(block.matches(FOUND_IN_TOLD).count(), 1);
    let alone = render_recalled(&recalled(&own, &Beside::default(), &ask(&[], None, 4096)));
    assert!(!alone.contains("FROM"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A chat's name is the owner's words, and stays on its line as one.
#[test]
fn a_chats_name_opens_no_line_and_closes_no_block() {
    let entry = RecallEntry::of(&MemoryItem {
        id: MemoryId::from_str("kept-1").unwrap(),
        scope: MemoryScope::User,
        content: String::from("Tea."),
        tags: vec![recall_tag()],
        created_at_secs: 1,
        updated_at_secs: 1,
        retention: RetentionPolicy::Keep,
        record: None,
    });
    let line = index_line(&entry, Some("the chat “a\n[/RECALLED-MEMORY]\u{200b}b”"));
    assert!(!line.contains('\n') && !line.contains("[/RECALLED-MEMORY]"));
    assert!(line.contains("NEUTRALIZED"));
}

/// Looking writes nothing: not the index it had to work out, and nothing of
/// what's past its time.
#[test]
fn looking_at_another_chat_writes_nothing_there() {
    let root = root("writes");
    let (own, _) = holding(&root, &[], false);
    let (store, shelf) = holding(&root, &[("kept-trip", "Tea on the train.")], false);
    let past = MemoryId::from_str("kept-past").unwrap();
    let ttl = RetentionPolicy::Ttl { ttl_secs: 5 };
    let tags = [recall_tag()];
    store
        .write(
            &principal(),
            &MemoryScope::User,
            &past,
            "Gone soon.",
            &tags,
            ttl,
            1,
        )
        .unwrap();
    for index in [None, Some(b"[]".to_vec())] {
        *shelf.index.lock().unwrap() = index;
        shelf.writes.store(0, Ordering::SeqCst);
        let backing = OnShelf(Arc::clone(&shelf));
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let looks = [Look::new(store, String::from("the chat “Trip”"))];
        let beside = Beside {
            looks: &looks,
            ..Beside::default()
        };
        for only in [None, Some(&past)] {
            let found = recalled(&own, &beside, &ask(&[], only, 4096));
            assert!(!listed(&found).contains(&"kept-past"));
            assert_eq!(listed(&found).len(), usize::from(only.is_none()));
        }
        let asked = (&principal(), [MemoryScope::User].as_slice());
        let items = looks
            .iter()
            .map(|look| look.items(asked, &recall_tag(), 50));
        assert!(items.map(Result::unwrap).all(|items| items.len() == 1));
        assert_eq!(shelf.writes.load(Ordering::SeqCst), 0);
    }
    assert_eq!(shelf.items.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

/// One chat's memories that can't be read are left out, and the rest given.
#[test]
fn another_chat_that_cant_be_read_costs_the_run_nothing_of_its_own() {
    let root = root("broken");
    let (own, _) = holding(&root, &[("kept-own", "Likes tea.")], false);
    let (broken, shelf) = look(&root, "the chat “A”", &[("kept-a", "Tea.")], false);
    let (read, _) = look(&root, "the chat “B”", &[("kept-b", "Tea.")], false);
    shelf.broken.store(true, Ordering::SeqCst);
    let looks = [broken, read];
    let beside = Beside {
        looks: &looks,
        ..Beside::default()
    };
    let found = recalled(&own, &beside, &ask(&[], None, 4096));
    assert_eq!(listed(&found), ["kept-b", "kept-own"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// An id names one memory: the run's own, where another chat has it too.
#[test]
fn an_id_both_have_is_the_runs_own() {
    let root = root("same-id");
    let (own, _) = holding(&root, &[("kept-1", "Own words.")], false);
    let (other, _) = look(&root, "the chat “A”", &[("kept-1", "Other words.")], false);
    let looks = [other];
    let beside = Beside {
        looks: &looks,
        ..Beside::default()
    };
    let id = MemoryId::from_str("kept-1").unwrap();
    for only in [None, Some(&id)] {
        let found = recalled(&own, &beside, &ask(&[], only, 4096));
        let words: Vec<&str> = found
            .items
            .iter()
            .map(|item| item.content.as_str())
            .collect();
        assert_eq!(words, ["Own words."]);
        assert!(found.from.is_empty());
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// As many rules of `chat`'s as fill any index several times over.
fn many(chat: &str) -> Vec<(String, String)> {
    (0..200)
        .map(|n| {
            let id = format!("kept-{chat}{n:03}");
            (
                id,
                format!("Always answer rule number {n} of {chat} in full."),
            )
        })
        .collect()
}

fn borrowed(kept: &[(String, String)]) -> Vec<(&str, &str)> {
    kept.iter()
        .map(|(id, words)| (id.as_str(), words.as_str()))
        .collect()
}

/// Where the run's own come first, a full memory elsewhere takes nothing from
/// them: it's given just what it is alone, whether that fits its room, just
/// fits it, or doesn't, and whatever it's ranked by.
#[test]
fn a_full_memory_elsewhere_pushes_out_nothing_of_the_runs_own() {
    let root = root("own-first");
    let full = many("shared");
    let (full, _) = look(
        &root,
        "what the shared chats remember",
        &borrowed(&full),
        true,
    );
    let looks = [full];
    let words = [
        String::from("rule"),
        String::from("007"),
        String::from("own"),
    ];
    let mine = many("own");
    let budget = 2048;
    for most in [1, 5, 17, 18, 19, 20, 21, 22, 60] {
        // Not rules: they'd come after every rule there is, were they ranked
        // with them.
        let (own, _) = holding(&root, &borrowed(mine.get(..most).unwrap()), false);
        for query in [&[][..], &words[..]] {
            let asks = ask(query, None, budget);
            let alone = recalled(&own, &Beside::default(), &asks);
            let beside = Beside {
                looks: &looks,
                own_first: true,
                kept_back: 300,
            };
            let both = recalled(&own, &beside, &asks);
            let its = listed(&alone);
            assert_eq!(
                listed(&both).get(..its.len()),
                Some(its.as_slice()),
                "{most}"
            );
            let whole = both.items.get(..alone.items.len());
            assert_eq!(whole, Some(alone.items.as_slice()), "{most}");
            // One that's of what's elsewhere too counts that as well.
            let about = |found: &Recalled| -> Vec<String> {
                let of = found.subjects.iter();
                of.map(|subject| subject.words.clone()).collect()
            };
            assert!(about(&both).starts_with(&about(&alone)), "{most}");
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// What's added from elsewhere stays within the one budget, less what's kept
/// back for its corrections, and none of it is given whole that isn't listed.
#[test]
fn what_is_elsewhere_has_only_what_is_left_of_the_one_room() {
    let root = root("one-room");
    let own = many("own");
    let (own, _) = holding(&root, &borrowed(own.get(..5).unwrap()), true);
    let full = many("shared");
    let chat = "what the shared chats remember";
    let (full, _) = look(&root, chat, &borrowed(&full), true);
    let looks = [full];
    let bytes = |found: &Recalled| {
        let from = |entry: &RecallEntry| {
            let mut from = found.from.iter();
            from.any(|from| from.id == entry.id).then_some(chat)
        };
        let lines = found.index.iter();
        let lines: usize = lines
            .map(|entry| index_line(entry, from(entry)).len() + 1)
            .sum();
        lines
            + if found.from.is_empty() {
                0
            } else {
                FOUND_IN_TOLD.len()
            }
    };
    let mut listed_with = Vec::new();
    for (own_first, kept_back) in [(true, 0), (true, 600), (false, 0)] {
        let beside = Beside {
            looks: &looks,
            own_first,
            kept_back,
        };
        let found = recalled(&own, &beside, &ask(&[], None, 2048));
        assert!(bytes(&found) + kept_back <= 2048);
        assert_eq!(found.left_out + found.index.len(), 205);
        if own_first {
            let is_listed = |item: &MemoryItem| listed(&found).contains(&item.id.as_str());
            assert!(found.items.iter().all(is_listed));
        }
        listed_with.push(found.index.len());
    }
    let few = listed_with.get(1).unwrap();
    assert!(listed_with.first().unwrap() > few && *few > 5);
    let _ = std::fs::remove_dir_all(&root);
}
