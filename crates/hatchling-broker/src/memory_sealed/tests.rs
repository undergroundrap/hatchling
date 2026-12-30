use std::str::FromStr as _;

use hatchling_memory::{
    MemoryPrincipal, MemoryScope, ProjectName, RetentionPolicy, SessionId, Tag,
};
use hatchling_vault::MasterKey;

use super::*;

/// Words no test writes anywhere else: what must never be on disk.
const WORDS: &str = "the owner's quince-coloured umbrella";

fn principal() -> MemoryPrincipal {
    MemoryPrincipal {
        peer_uid: 4242,
        session_id: SessionId::from_str("session-1").unwrap(),
    }
}

fn id(text: &str) -> MemoryId {
    text.parse().unwrap()
}

fn tag(text: &str) -> Tag {
    text.parse().unwrap()
}

/// The memory root of a test, its store sealed under `key`.
fn sealed(name: &str) -> (crate::api_auth::tests::Scratch, MasterKey, PathBuf) {
    let scratch = crate::api_auth::tests::scratch(&format!("memory-sealed-{name}"));
    let root = scratch.0.join("memory");
    (scratch, MasterKey::generate().unwrap(), root)
}

/// Every byte of every file under `dir`.
fn every_file(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                dirs.push(entry.path());
            } else {
                found.push((entry.path(), std::fs::read(entry.path()).unwrap()));
            }
        }
    }
    found
}

fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn every_scope_reads_and_writes_as_before_and_no_word_is_on_the_disk() {
    let (_scratch, key, root) = sealed("scopes");
    let store = open(Place::shared(&root), &key).unwrap();
    let me = principal();
    let project = MemoryScope::Project(ProjectName::from_str("notes").unwrap());
    for (n, scope) in [MemoryScope::User, project.clone(), MemoryScope::Session]
        .iter()
        .enumerate()
    {
        let content = format!("{WORDS} {n}");
        store
            .write(
                &me,
                scope,
                &id("a"),
                &content,
                &[tag("recall")],
                RetentionPolicy::Keep,
                10,
            )
            .unwrap();
        store
            .write(
                &me,
                scope,
                &id("b"),
                "other",
                &[],
                RetentionPolicy::Keep,
                10,
            )
            .unwrap();
        let read = store.recall(&me, scope, &id("a"), 11).unwrap().unwrap();
        assert_eq!(read.content, content);
        let tagged = store.recall_by_tag(&me, scope, &tag("recall"), 11).unwrap();
        assert_eq!(tagged.len(), 1, "{scope:?}");
    }
    // A long item, past one sealed entry, reads back whole.
    let long = format!("{WORDS} {}", "x".repeat(30_000));
    store
        .write(
            &me,
            &MemoryScope::User,
            &id("long"),
            &long,
            &[],
            RetentionPolicy::Keep,
            10,
        )
        .unwrap();
    assert_eq!(
        store
            .recall(&me, &MemoryScope::User, &id("long"), 11)
            .unwrap()
            .unwrap()
            .content,
        long
    );
    // Scopes stay apart: the user scope's items aren't the project's.
    assert!(
        store
            .recall(&me, &project, &id("long"), 11)
            .unwrap()
            .is_none()
    );
    for (path, bytes) in every_file(&root) {
        assert!(
            !holds(&bytes, b"quince"),
            "{} holds the words",
            path.display()
        );
        assert!(
            !holds(&bytes, b"notes"),
            "{} names the project",
            path.display()
        );
    }
    // Removed, an item is gone, and its scope lists it no more.
    assert!(store.remove(&me, &MemoryScope::User, &id("a")).unwrap());
    assert!(!store.remove(&me, &MemoryScope::User, &id("a")).unwrap());
    assert!(
        store
            .recall(&me, &MemoryScope::User, &id("a"), 11)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .recall_by_tag(&me, &MemoryScope::User, &tag("recall"), 11)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_expired_item_is_purged_from_every_space() {
    let (_scratch, key, root) = sealed("purge");
    let store = open(Place::shared(&root), &key).unwrap();
    let me = principal();
    let soon = RetentionPolicy::Ttl { ttl_secs: 5 };
    for scope in [MemoryScope::User, MemoryScope::Session] {
        store
            .write(&me, &scope, &id("brief"), "brief", &[], soon, 100)
            .unwrap();
        store
            .write(
                &me,
                &scope,
                &id("kept"),
                "kept",
                &[],
                RetentionPolicy::Keep,
                100,
            )
            .unwrap();
    }
    assert_eq!(store.purge_expired(104).unwrap(), 0, "not yet");
    assert_eq!(store.purge_expired(106).unwrap(), 2);
    for scope in [MemoryScope::User, MemoryScope::Session] {
        assert!(
            store
                .recall(&me, &scope, &id("brief"), 106)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .recall(&me, &scope, &id("kept"), 106)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn an_item_removed_with_its_index_left_is_skipped_not_an_error() {
    let (_scratch, key, root) = sealed("crash");
    let store = open(Place::shared(&root), &key).unwrap();
    let me = principal();
    store
        .write(
            &me,
            &MemoryScope::User,
            &id("a"),
            "a",
            &[tag("t")],
            RetentionPolicy::Keep,
            1,
        )
        .unwrap();
    // What a crash after the item's removal, before its index's, leaves.
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    let vault = backing.vault().unwrap();
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    assert!(vault.remove(&item_key(&space, &id("a"))).unwrap());
    assert_eq!(backing.ids(&space).unwrap(), vec![id("a")]);
    assert!(
        store
            .recall_by_tag(&me, &MemoryScope::User, &tag("t"), 2)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .recall(&me, &MemoryScope::User, &id("a"), 2)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_item_swapped_for_another_or_opened_with_another_key_is_refused() {
    let (_scratch, key, root) = sealed("swap");
    let store = open(Place::shared(&root), &key).unwrap();
    let me = principal();
    store
        .write(
            &me,
            &MemoryScope::User,
            &id("a"),
            "a",
            &[],
            RetentionPolicy::Keep,
            1,
        )
        .unwrap();
    store
        .write(
            &me,
            &MemoryScope::User,
            &id("b"),
            "b",
            &[],
            RetentionPolicy::Keep,
            1,
        )
        .unwrap();
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    let sealed = sealed_root(&root);
    // b's head over a's: the envelope names the entry, so it doesn't open.
    std::fs::copy(
        sealed.join(format!("h{}", item_key(&space, &id("b")))),
        sealed.join(format!("h{}", item_key(&space, &id("a")))),
    )
    .unwrap();
    assert!(matches!(
        store.recall(&me, &MemoryScope::User, &id("a"), 2),
        Err(hatchling_memory::Error::Corrupt)
    ));
    // Another vault's key opens nothing of it.
    let other = MasterKey::generate().unwrap();
    let refused = open(Place::shared(&root), &other).map_or(true, |store| {
        store.recall(&me, &MemoryScope::User, &id("b"), 2).is_err()
    });
    assert!(refused, "another vault's key read an item");
}

#[test]
fn the_store_holds_its_spaces_and_their_ids() {
    let (_scratch, key, root) = sealed("index");
    let store = open(Place::shared(&root), &key).unwrap();
    let me = principal();
    let project = MemoryScope::Project(ProjectName::from_str("p").unwrap());
    store
        .write(
            &me,
            &MemoryScope::User,
            &id("a"),
            "a",
            &[],
            RetentionPolicy::Keep,
            1,
        )
        .unwrap();
    store
        .write(&me, &project, &id("b"), "b", &[], RetentionPolicy::Keep, 1)
        .unwrap();
    store
        .write(&me, &project, &id("b"), "b2", &[], RetentionPolicy::Keep, 2)
        .unwrap();
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    let spaces = backing.spaces().unwrap();
    assert_eq!(
        spaces,
        vec![
            Space::new(vec![
                String::from("project"),
                String::from("4242"),
                String::from("p")
            ]),
            Space::new(vec![String::from("user"), String::from("4242")]),
        ]
    );
    let project_space = spaces.first().unwrap();
    assert_eq!(
        backing.ids(project_space).unwrap(),
        vec![id("b")],
        "written twice, listed once"
    );
}

/// Items as 0.9 kept them: plaintext files under the memory root.
fn plaintext(root: &Path, me: &MemoryPrincipal) {
    let files = hatchling_memory::MemoryStore::open(root).unwrap();
    let project = MemoryScope::Project(ProjectName::from_str("notes").unwrap());
    for (n, scope) in [MemoryScope::User, project, MemoryScope::Session]
        .iter()
        .enumerate()
    {
        files
            .write(
                me,
                scope,
                &id("a"),
                &format!("{WORDS} {n}"),
                &[tag("recall")],
                RetentionPolicy::Keep,
                5,
            )
            .unwrap();
    }
}

#[test]
fn a_plaintext_store_moves_into_the_sealed_one_whole_and_leaves_no_word_behind() {
    let (_scratch, key, root) = sealed("migrate");
    let me = principal();
    plaintext(&root, &me);
    assert!(
        every_file(&root)
            .iter()
            .any(|(_, bytes)| holds(bytes, b"quince")),
        "the 0.9 store"
    );
    assert_eq!(
        migrate(&root, &key).unwrap(),
        Migrated { moved: 3, left: 0 }
    );
    let store = open(Place::shared(&root), &key).unwrap();
    let project = MemoryScope::Project(ProjectName::from_str("notes").unwrap());
    for (n, scope) in [MemoryScope::User, project, MemoryScope::Session]
        .iter()
        .enumerate()
    {
        let item = store.recall(&me, scope, &id("a"), 6).unwrap().unwrap();
        assert_eq!(item.content, format!("{WORDS} {n}"));
        assert_eq!(item.created_at_secs, 5, "kept as it was");
    }
    for (path, bytes) in every_file(&root) {
        assert!(
            !holds(&bytes, b"quince"),
            "{} holds the words",
            path.display()
        );
    }
    for top in ["user", "project", "session"] {
        assert!(!root.join(top).exists(), "{top} left behind");
    }
    // Run again: nothing to move, nothing lost.
    assert_eq!(migrate(&root, &key).unwrap(), Migrated::default());
    assert!(
        store
            .recall(&me, &MemoryScope::User, &id("a"), 6)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_migration_cut_short_finishes_when_run_again_and_doubles_nothing() {
    let (_scratch, key, root) = sealed("migrate-cut");
    let me = principal();
    plaintext(&root, &me);
    // Cut short after one item was sealed, before its file was removed.
    let files = hatchling_memory::Files::of_this_user(&root);
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    let bytes = files.get(&space, &id("a")).unwrap().unwrap();
    SealedMemory::new(Place::shared(&root), &key)
        .unwrap()
        .put(&space, &id("a"), &bytes)
        .unwrap();
    assert_eq!(
        migrate(&root, &key).unwrap(),
        Migrated { moved: 3, left: 0 }
    );
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    assert_eq!(
        backing.ids(&space).unwrap(),
        vec![id("a")],
        "once, not twice"
    );
    assert_eq!(backing.spaces().unwrap().len(), 3);
}

#[test]
fn a_file_that_isnt_the_item_its_named_for_is_left_where_it_is() {
    let (_scratch, key, root) = sealed("migrate-odd");
    let me = principal();
    plaintext(&root, &me);
    // An item file whose words name another id, and one that isn't JSON.
    let user = root.join("user").join("4242");
    let other = std::fs::read(user.join("a.json")).unwrap();
    std::fs::write(user.join("b.json"), &other).unwrap();
    std::fs::write(user.join("c.json"), b"not an item").unwrap();
    assert_eq!(
        migrate(&root, &key).unwrap(),
        Migrated { moved: 3, left: 2 }
    );
    assert!(user.join("b.json").exists() && user.join("c.json").exists());
    assert!(!user.join("a.json").exists(), "the real one moved");
}

#[test]
fn an_item_that_cant_be_sealed_keeps_its_file() {
    let (_scratch, key, root) = sealed("migrate-keep");
    let me = principal();
    plaintext(&root, &me);
    // An item too large for the sealed store: its file is all there is.
    let path = root.join("user").join("4242").join("a.json");
    let mut item: hatchling_memory::MemoryItem =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    item.content = "x".repeat(sealed_blobs::MAX_CHUNKS * hatchling_vault::MAX_SECRET_BYTES);
    let bytes = serde_json::to_vec(&item).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let most = sealed_blobs::MAX_CHUNKS * hatchling_vault::MAX_SECRET_BYTES;
    assert!(matches!(
        migrate(&root, &key),
        Err(hatchling_memory::Error::EncodedTooLarge { len, max })
            if len == bytes.len() && max == most
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file kept, whole");
}

#[test]
fn every_key_is_a_name_of_its_own() {
    let user = Space::new(vec![String::from("user"), String::from("4242")]);
    let other = Space::new(vec![String::from("user"), String::from("4243")]);
    let keys = [
        item_key(&user, &id("a")),
        item_key(&user, &id("b")),
        item_key(&other, &id("a")),
        index_key(&user),
        index_key(&other),
        registry_key(),
        forgotten_key(),
        turned_key(),
    ];
    for key in &keys {
        assert_eq!(key.len(), 40, "{key}");
        assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()), "{key}");
    }
    let distinct: BTreeSet<&String> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len());
    assert_eq!(registry_key(), sealed_blobs::key_of(&[b"spaces"]));
}

/// Each space's recall index is sealed and read back as written, its
/// own, and apart from the items: one space's isn't another's, and an
/// item named like it isn't it.
#[test]
fn a_spaces_recall_index_is_kept_apart() {
    let (_scratch, key, root) = sealed("recall-index");
    // Opened as the broker opens it, its root made.
    let _store = open(Place::shared(&root), &key).unwrap();
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    let one = Space::new(vec![String::from("user"), String::from("7")]);
    let other = Space::new(vec![
        String::from("project"),
        String::from("7"),
        String::from("p"),
    ]);
    assert_eq!(backing.get_index(&one).unwrap(), None);
    backing.put_index(&one, b"one's index").unwrap();
    backing.put_index(&other, b"the other's").unwrap();
    assert_eq!(
        backing.get_index(&one).unwrap().as_deref(),
        Some(&b"one's index"[..])
    );
    assert_eq!(
        backing.get_index(&other).unwrap().as_deref(),
        Some(&b"the other's"[..])
    );
    backing.put(&one, &id("recall-index"), b"an item").unwrap();
    assert_eq!(
        backing.get_index(&one).unwrap().as_deref(),
        Some(&b"one's index"[..])
    );
    assert_eq!(
        backing.get(&one, &id("recall-index")).unwrap().as_deref(),
        Some(&b"an item"[..])
    );
    // The bytes on disk aren't the index's words.
    assert!(
        every_file(&root)
            .iter()
            .all(|(_, bytes)| !bytes.windows(11).any(|window| window == b"one's index"))
    );
}

/// A space's recall index that's damaged, whichever part of it, is made again
/// from the items at the next change, with nothing left of the damaged one.
#[test]
fn a_damaged_recall_index_is_made_again() {
    let (_scratch, key, root) = sealed("index-damaged");
    let store = open(Place::shared(&root), &key).unwrap();
    let (me, user) = (principal(), MemoryScope::User);
    let keeps = |name: &str| {
        store
            .write(
                &me,
                &user,
                &id(name),
                name,
                &[tag("t")],
                RetentionPolicy::Keep,
                1,
            )
            .unwrap();
    };
    keeps("first");
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    let index = recall_index_key(&space);
    let files = || {
        every_file(&root)
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| path.to_string_lossy().contains(&index))
            .collect::<Vec<_>>()
    };
    let head = sealed_root(&root).join(format!("h{index}"));
    let whole = files().len();
    let damages: [&dyn Fn(); 5] = [
        // Cut short after its first bytes, and grown past what one may be.
        &|| {
            let sealed = std::fs::read(&head).unwrap();
            std::fs::write(&head, sealed.get(..12).unwrap()).unwrap();
        },
        &|| {
            let mut sealed = std::fs::read(&head).unwrap();
            sealed.resize(hatchling_vault::MAX_SECRET_BYTES * 2, 0);
            std::fs::write(&head, sealed).unwrap();
        },
        &|| {
            let unparsed = hatchling_vault::Secret::new(b"not a head".to_vec()).unwrap();
            let name = format!("h{index}").parse().unwrap();
            let vault = backing.vault().unwrap();
            vault.vault.store_quietly(&name, &unparsed).unwrap();
        },
        &|| std::fs::write(&head, b"no seal").unwrap(),
        &|| {
            let chunk = files().into_iter().find(|path| *path != head).unwrap();
            std::fs::write(chunk, b"no seal").unwrap();
        },
    ];
    let hows = ["cut", "grown", "no-head", "no-seal", "no-chunk"];
    for (how, damage) in hows.into_iter().zip(damages) {
        damage();
        let seen = backing.get_index(&space);
        assert!(
            matches!(seen, Err(hatchling_memory::Error::Corrupt)),
            "{how}: {:?}",
            seen.err()
        );
        let name = format!("after-{how}");
        keeps(&name);
        let again = backing.get_index(&space).unwrap().unwrap();
        let again = String::from_utf8(again).unwrap();
        for id in ["first", name.as_str()] {
            assert!(again.contains(id), "{how}: {id} isn't in it");
        }
        assert_eq!(files().len(), whole, "{how}");
        damage();
        assert!(store.remove(&me, &user, &id(&name)).unwrap(), "{how}");
        assert!(store.recall(&me, &user, &id("first"), 2).unwrap().is_some());
    }
}

/// What a run is given of `store` with no question asked: the ids, in order,
/// and how many are left out.
fn starts_with(store: &hatchling_memory::MemoryStore) -> (Vec<String>, usize) {
    let ask = hatchling_memory::RecallAsk {
        query: &[],
        only: None,
        index_bytes: 3072,
        full_bytes: 5120,
    };
    let found = store
        .recall_budgeted(&principal(), &[MemoryScope::User], &tag("t"), 5, &ask)
        .unwrap();
    let whole = found.items.iter().map(|item| item.id.to_string());
    let listed = found.index.iter().map(|entry| entry.id.to_string());
    let mut ids: Vec<String> = whole.chain(listed).collect();
    ids.sort();
    (ids, found.left_out)
}

/// A store with the memories `ids`, and the index a build before kept.
fn before_the_upgrade(root: &Path, key: &MasterKey, ids: &[&str]) -> hatchling_memory::MemoryStore {
    let store = open(Place::shared(root), key).unwrap();
    for name in ids {
        let (me, tags) = (principal(), [tag("t")]);
        let keep = RetentionPolicy::Keep;
        store
            .write(&me, &MemoryScope::User, &id(name), name, &tags, keep, 1)
            .unwrap();
    }
    let backing = SealedMemory::new(Place::shared(root), key).unwrap();
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    let old = br#"{"version":3,"entries":[]}"#;
    backing.put_index(&space, old).unwrap();
    store
}

/// A way to damage a file, and what it's called.
type Damage<'a> = (&'a str, &'a dyn Fn(&Path));

/// However one memory's file is damaged, the others are given, and it's left
/// as it is (#1538).
#[test]
fn a_damaged_memory_stops_no_other_and_stays_as_it_is() {
    let whole = |head: &Path| std::fs::read(head).unwrap();
    let damages: [Damage<'_>; 3] = [
        ("cut", &|head| {
            std::fs::write(head, whole(head).get(..12).unwrap()).unwrap();
        }),
        ("no-seal", &|head| std::fs::write(head, b"no seal").unwrap()),
        ("changed", &|head| {
            let mut sealed = whole(head);
            *sealed.last_mut().unwrap() ^= 1;
            std::fs::write(head, sealed).unwrap();
        }),
    ];
    for (how, damage) in damages {
        let (_scratch, key, root) = sealed(&format!("item-{how}"));
        let store = before_the_upgrade(&root, &key, &["a", "b", "c"]);
        let space = Space::new(vec![String::from("user"), String::from("4242")]);
        let key_of_b = item_key(&space, &id("b"));
        damage(&sealed_root(&root).join(format!("h{key_of_b}")));
        let of_b = || {
            let files = every_file(&root).into_iter();
            files
                .filter(|(path, _)| path.to_string_lossy().contains(&key_of_b))
                .collect::<Vec<_>>()
        };
        let before = of_b();
        assert_eq!(before.len(), 2, "{how}");
        for _ in 0..2 {
            let (ids, left_out) = starts_with(&store);
            assert_eq!((ids.join(" ").as_str(), left_out), ("a c", 1), "{how}");
        }
        assert!(store.purge_expired(9).is_ok());
        assert!(of_b() == before, "{how}");
    }
}

/// A memory sealed under the next key by a `rekey-vault` that was cut short
/// doesn't open until it's run again. The others are given meanwhile, and
/// then it's in the index again by itself (#1538).
#[test]
fn a_memory_a_rekey_left_half_done_comes_back_when_its_finished() {
    use std::os::unix::fs::DirBuilderExt as _;
    let (_scratch, old, root) = sealed("half-rekeyed");
    let store = before_the_upgrade(&root, &old, &["a", "b", "c"]);
    let (sealed, done) = (sealed_root(&root), root.join("done"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&done)
        .unwrap();
    for (path, _) in every_file(&sealed) {
        std::fs::copy(&path, done.join(path.file_name().unwrap())).unwrap();
    }
    let new = MasterKey::generate().unwrap();
    hatchling_vault::rekey(&done, &old, &new, Store::MEMORY).unwrap();
    // As it leaves the store when it stops after b's files.
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    let key_of_b = item_key(&space, &id("b"));
    std::fs::copy(done.join(".store-key"), sealed.join(".store-key.next")).unwrap();
    for (path, _) in every_file(&done) {
        let name = path.file_name().unwrap();
        if name.to_string_lossy().contains(&key_of_b) {
            std::fs::copy(&path, sealed.join(name)).unwrap();
        }
    }
    std::fs::remove_dir_all(&done).unwrap();
    let (ids, left_out) = starts_with(&store);
    assert_eq!((ids.join(" ").as_str(), left_out), ("a c", 1));
    let (me, tags) = (principal(), [tag("t")]);
    let keep = RetentionPolicy::Keep;
    let written = store.write(&me, &MemoryScope::User, &id("d"), "d", &tags, keep, 2);
    written.unwrap();
    assert_eq!(starts_with(&store).1, 1);
    let report = hatchling_vault::rekey(&sealed, &old, &new, Store::MEMORY).unwrap();
    assert!(report.rekeyed > 0 && report.skipped >= 2, "{report:?}");
    let store = open(Place::shared(&root), &new).unwrap();
    let (ids, left_out) = starts_with(&store);
    assert_eq!((ids.join(" ").as_str(), left_out), ("a b c d", 0));
}

/// What may read well a moment later is no damage, and neither is a seal of
/// an older kind: an index that only couldn't be read is never made anew.
#[test]
fn a_failure_that_may_pass_is_no_damage() {
    let name: hatchling_core::SecretName = "index".parse().unwrap();
    let source = std::io::Error::from(std::io::ErrorKind::Interrupted);
    assert!(!is_damaged(&Failure::Vault(hatchling_vault::Error::Io {
        source
    })));
    let older = hatchling_vault::Error::OldEnvelope { name: name.clone() };
    assert!(!is_damaged(&Failure::Vault(older)));
    let cut = hatchling_vault::Error::Malformed { name };
    assert!(is_damaged(&Failure::Vault(cut)));
}

/// An index that couldn't be written, as on a full disk, stays what it was:
/// only a damaged one is let go of for the new one.
#[test]
fn an_index_not_written_stays_as_it_was() {
    use hatchling_vault::fault::{Step, fail_next, fail_no_more};
    let (_scratch, key, root) = sealed("index-unwritten");
    // Opened as the broker opens it, its root made.
    let _store = open(Place::shared(&root), &key).unwrap();
    let backing = SealedMemory::new(Place::shared(&root), &key).unwrap();
    let space = Space::new(vec![String::from("user"), String::from("4242")]);
    backing.put_index(&space, b"the one before").unwrap();
    fail_next(Step::TempWrite);
    assert!(backing.put_index(&space, b"the next one").is_err());
    assert!(fail_no_more(), "no write was tried");
    let held = backing.get_index(&space).unwrap();
    assert_eq!(held.as_deref(), Some(b"the one before".as_slice()));
}

/// The record of when items were given to runs is kept under a name of
/// its own, a hash, apart from every other value the store keeps.
#[test]
fn the_recall_record_has_a_name_of_its_own() {
    assert_eq!(recalls_key(), sealed_blobs::key_of(&[b"recalls"]));
    assert_eq!(recalls_key().len(), 40);
    assert_ne!(recalls_key(), registry_key());
    assert_eq!(
        recalls_since_key(),
        sealed_blobs::key_of(&[b"recalls-since"])
    );
    assert_ne!(recalls_since_key(), recalls_key());
}

/// What the agent forgot is kept sealed to be restored (WO-068): no word
/// of it on the disk, noted once, taken once, bounded with none let go
/// before its 30 days, and gone for good once 30 days pass.
#[test]
fn what_the_agent_forgot_is_kept_sealed_for_30_days() {
    let (_scratch, _key, root) = sealed("forgotten");
    let store = open_published(Place::shared(&root)).unwrap();
    let me = principal();
    let item = |n: usize| {
        store
            .write(
                &me,
                &MemoryScope::User,
                &id(&format!("kept-{n}")),
                &format!("{WORDS} {n}"),
                &[tag("recall")],
                RetentionPolicy::Keep,
                100,
            )
            .unwrap()
    };
    let first = item(0);
    assert!(note_forgotten(Place::shared(&root), &first, 1000).unwrap());
    assert_eq!(
        forgotten(Place::shared(&root), 1000).unwrap(),
        [Forgotten {
            item: first.clone(),
            at_secs: 1000
        }]
    );
    {
        // Under its own key in the sealed store.
        let sealed = published(Place::shared(&root)).unwrap();
        let vault = sealed.vault().unwrap();
        let key = sealed_blobs::key_of(&[b"forgotten"]);
        assert!(vault.read(&key).unwrap().is_some());
    }
    assert!(store.remove(&me, &MemoryScope::User, &first.id).unwrap());
    for (path, bytes) in every_file(&root) {
        assert!(!holds(&bytes, WORDS.as_bytes()), "{path:?}");
    }
    assert!(note_forgotten(Place::shared(&root), &first, 1100).unwrap());
    assert_eq!(
        forgotten(Place::shared(&root), 1100).unwrap().len(),
        1,
        "once"
    );
    assert_eq!(
        take_forgotten(Place::shared(&root), &first.id, 1200)
            .unwrap()
            .map(|taken| taken.at_secs),
        Some(1100)
    );
    assert_eq!(
        take_forgotten(Place::shared(&root), &first.id, 1200).unwrap(),
        None
    );
    let at = |n: usize| 2000 + u64::try_from(n).unwrap();
    for n in 0..MAX_FORGOTTEN {
        assert!(
            note_forgotten(Place::shared(&root), &item(n), at(n)).unwrap(),
            "{n}"
        );
    }
    // Full: no more is kept, and none is let go before its 30 days.
    let over = item(MAX_FORGOTTEN);
    assert!(!note_forgotten(Place::shared(&root), &over, at(MAX_FORGOTTEN)).unwrap());
    let all = forgotten(Place::shared(&root), at(MAX_FORGOTTEN)).unwrap();
    assert_eq!(all.len(), MAX_FORGOTTEN, "bounded");
    assert_eq!(
        all.first().map(|kept| &kept.item.id),
        Some(&id("kept-0")),
        "none let go"
    );
    assert!(!all.iter().any(|kept| kept.item.id == over.id));
    // Noted again, one already kept takes no more room.
    assert!(note_forgotten(Place::shared(&root), &item(3), at(MAX_FORGOTTEN)).unwrap());
    // Once the oldest's 30 days pass, there's room.
    let first_gone = at(0) + RESTORE_SECS;
    assert!(note_forgotten(Place::shared(&root), &over, first_gone).unwrap());
    assert_eq!(
        forgotten(Place::shared(&root), first_gone).unwrap().len(),
        MAX_FORGOTTEN
    );
    let last = first_gone;
    let restorable = forgotten(Place::shared(&root), last + RESTORE_SECS - 1).unwrap();
    assert_eq!(restorable.len(), 1, "only the newest is under 30 days");
    assert_eq!(
        forgotten(Place::shared(&root), last + RESTORE_SECS).unwrap(),
        []
    );
    // Dropped for good: not even at an earlier time.
    assert_eq!(forgotten(Place::shared(&root), last).unwrap(), []);
    assert_eq!(
        take_forgotten(Place::shared(&root), &over.id, last).unwrap(),
        None
    );
    assert_eq!(RESTORE_SECS, 30 * 86_400);
}

/// A side chat's id.
fn chat(number: u8) -> String {
    format!("chat-{number:064x}")
}

/// Every file name in `dir`, in their order.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// What a separate chat keeps is its own (WO-082): the same id in the shared
/// memory, in one chat and in another is three memories, and what was
/// forgotten, when it turned, and when each was given are each place's too.
/// It's all with the conversation, no word of it readable, under names that
/// say the chat, and the shared memory's store isn't touched.
#[test]
fn each_place_keeps_its_own_and_none_reads_anothers() {
    let (scratch, _key, root) = sealed("places");
    let talk = scratch.0.join("conversation");
    let (one, two) = (chat(1), chat(2));
    let places = [
        Place::shared(&root),
        Place::of_chat(&root, &talk, &one),
        Place::of_chat(&root, &talk, &two),
    ];
    let me = principal();
    let write = |place: Place<'_>, name: &str, words: &str| {
        let store = open_published(place).unwrap();
        let (scope, keep) = (MemoryScope::User, RetentionPolicy::Keep);
        let tags = [tag("recall")];
        store
            .write(&me, &scope, &id(name), words, &tags, keep, 10)
            .unwrap()
    };
    let said = |place: Place<'_>| {
        let store = open_published(place).unwrap();
        let found = store.recall_by_tag(&me, &MemoryScope::User, &tag("recall"), 11);
        let found = found.unwrap().into_iter().map(|item| item.content);
        found.collect::<Vec<_>>()
    };
    let shared = write(places[0], "a", WORDS);
    let before = every_file(&root);
    assert_eq!(places.map(said), [vec![WORDS.to_owned()], vec![], vec![]]);
    write(places[1], "a", &format!("{WORDS} one"));
    let gone = write(places[1], "b", &format!("{WORDS} gone"));
    let ids = BTreeSet::from([String::from("a")]);
    note_recalled(places[1], &ids, 20).unwrap();
    assert!(note_forgotten(places[1], &gone, 20).unwrap());
    note_turned(places[1], &gone.id, 20_000).unwrap();
    assert_eq!(
        places.map(|place| said(place).len()),
        [1, 2, 0],
        "only that chat has more"
    );
    let kept = |place: Place<'_>| {
        (
            recalls_of(place, &ids).unwrap().len(),
            recording_since(place).unwrap(),
            forgotten(place, 21).unwrap().len(),
            turned(place).unwrap().at("b"),
        )
    };
    let nothing = (0, None, 0, None);
    let noted = (1, Some(20), 1, Some(20_000));
    assert_eq!(places.map(kept), [nothing, noted, nothing]);
    assert_eq!(every_file(&root), before, "the shared memory's files");
    for (path, bytes) in every_file(&talk) {
        assert!(!holds(&bytes, b"quince"), "{}", path.display());
    }
    let named = names_in(&talk);
    let entries = named.iter().filter(|name| !name.starts_with('.'));
    for name in entries {
        assert_eq!(whose_own(name), Some(&*one), "{name}");
    }
    // As shared it's as it was.
    let store = open_published(Place::shared(&root)).unwrap();
    let read = store.recall(&me, &MemoryScope::User, &id("a"), 11).unwrap();
    assert_eq!(read.unwrap(), shared);
}

/// The longest name an own entry has is one the vault takes, and a place that
/// names what isn't a side chat, the main one among them, opens nothing.
#[test]
fn a_chats_own_names_fit_and_only_a_side_chat_has_any() {
    let (scratch, key, root) = sealed("place-names");
    let talk = scratch.0.join("conversation");
    let id = chat(255);
    let own = own_prefix(&id);
    let longest = format!("d{own}{}{}99", "f".repeat(OWN_KEY_DIGITS), "f".repeat(16));
    assert!(longest.parse::<hatchling_vault::SecretName>().is_ok());
    assert!(longest.len() <= 128, "{}", longest.len());
    assert_eq!(whose_own(&longest), Some(&*id));
    for name in ["", "local", "chat-1", "../index", &own] {
        let place = Place::of_chat(&root, &talk, name);
        assert!(SealedMemory::new(place, &key).is_err(), "{name:?}");
    }
    for name in [
        format!("h{}", forgotten_key()),
        format!("{id}-waiting-0"),
        format!("h{id}-index"),
        String::from("chats"),
        String::new(),
    ] {
        assert_eq!(whose_own(&name), None, "{name:?}");
    }
    assert!(!talk.exists(), "nothing was made");
}

/// What was refused in a chat and doesn't read refuses everything there
/// (WO-082), and lifting one doesn't start it over; a new refusal does.
#[test]
fn a_lift_never_starts_refusals_that_dont_read_over() {
    use crate::memory_refused::{lift, refuse, refused};
    let (scratch, _key, root) = sealed("refusals-unread");
    let (talk, chat) = (scratch.0.join("conversation"), chat(7));
    let place = Place::of_chat(&root, &talk, &chat);
    let off = crate::SchedulerConfig::disabled();
    refuse(&off, place, "One.").unwrap();
    let sealed = published(place).unwrap();
    let vault = sealed.vault().unwrap();
    vault.write(&refused_key(), b"no list").unwrap();
    assert!(refused(&off, place, "Anything at all."));
    assert!(lift(&off, place, "One.").is_err());
    refuse(&off, place, "Two.").unwrap();
    let are = ["One.", "Two."].map(|words| refused(&off, place, words));
    assert_eq!(are, [false, true]);
}

/// What a gone chat's memory had half written counts as removed with it, and
/// another chat's stays.
#[test]
fn what_was_half_written_counts_as_removed() {
    let (scratch, _key, root) = sealed("pieces-counted");
    let (talk, gone, stays) = (scratch.0.join("conversation"), chat(7), chat(8));
    let own = published(Place::of_chat(&root, &talk, &gone)).unwrap();
    let vault = own.vault().unwrap();
    let piece = |id: &str, n: u8| talk.join(format!(".d{}00.77.{n}.tmp", own_prefix(id)));
    for path in [piece(&gone, 1), piece(&gone, 2), piece(&stays, 1)] {
        std::fs::write(path, b"cut short").unwrap();
    }
    assert_eq!(remove_own(&vault.vault, &talk, |id| id == gone), Ok(2));
    assert!(piece(&stays, 1).exists());
}

/// What was refused is kept under a name of its own, which stays the same: by
/// another, a later version would find nothing refused.
#[test]
fn refusals_keep_their_name() {
    assert_eq!(refused_key(), sealed_blobs::key_of(&[b"refused"]));
    for other in [
        registry_key(),
        recalls_key(),
        recalls_since_key(),
        forgotten_key(),
        turned_key(),
    ] {
        assert_ne!(refused_key(), other);
    }
}

/// A file is what a cut-short write left by its whole name alone. One that's
/// gone already is removed, and what can't be is said. With no folder yet no
/// chat keeps any of its own, and one that can't be read says so.
#[test]
fn whats_left_of_a_write_is_known_by_its_whole_name() {
    for (file, of) in [
        (".dname.77.3.tmp", Some("dname")),
        (".d.name.77.3.tmp", Some("d.name")),
        ("dname.77.3.tmp", None),
        (".dname.77.3", None),
        (".dname.x7.3.tmp", None),
        (".dname.77.x3.tmp", None),
        (".dname..3.tmp", None),
        (".77.3.tmp", None),
        (".tmp", None),
    ] {
        assert_eq!(piece_of(file), of, "{file:?}");
    }
    let (scratch, _key, _root) = sealed("pieces");
    let dir = &scratch.0;
    std::fs::write(dir.join("piece"), b"cut short").unwrap();
    assert_eq!(remove_piece(dir, "piece"), Ok(()));
    assert!(!dir.join("piece").exists());
    assert_eq!(remove_piece(dir, "piece"), Ok(()), "gone already");
    std::fs::create_dir(dir.join("folder")).unwrap();
    assert!(remove_piece(dir, "folder").is_err());
    assert!(with_own(&dir.join("none")).unwrap().is_empty());
    std::fs::write(dir.join("file"), b"no folder").unwrap();
    assert!(with_own(&dir.join("file")).is_err());
}

/// The files of the sealed store in `root` that hold the list of what the
/// agent forgot: its head and its chunks.
fn list_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let key = forgotten_key();
    let mut found: Vec<(String, Vec<u8>)> = std::fs::read_dir(sealed_root(root))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.get(1..)
                .is_some_and(|rest| rest.starts_with(&key))
                .then(|| (name, std::fs::read(entry.path()).unwrap()))
        })
        .collect();
    found.sort();
    found
}

/// A list of what the agent forgot that doesn't decode (#1143) is
/// discarded whole, chunks and all, and a new one started, so a forget,
/// the agent's or the owner's, still goes through it, and nothing of the
/// old one is kept. One whose seal doesn't open is still an error, and
/// left as it is.
#[test]
fn a_forgotten_list_that_cant_be_read_is_discarded_whole() {
    let (_scratch, _key, root) = sealed("forgotten-unreadable");
    let store = open_published(Place::shared(&root)).unwrap();
    let item = store
        .write(
            &principal(),
            &MemoryScope::User,
            &id("kept-0"),
            WORDS,
            &[tag("recall")],
            RetentionPolicy::Keep,
            100,
        )
        .unwrap();
    let sealed = published(Place::shared(&root)).unwrap();
    let vault = sealed.vault().unwrap();
    let list = forgotten_key();
    // A newer build's list: a whole entry, and a field this one doesn't
    // know.
    let mut newer = serde_json::to_value([Forgotten {
        item: item.clone(),
        at_secs: 900,
    }])
    .unwrap();
    if let Some(entry) = newer.get_mut(0).and_then(serde_json::Value::as_object_mut) {
        entry.insert(
            String::from("restored_by"),
            serde_json::json!("a later build"),
        );
    }
    vault
        .write(&list, &serde_json::to_vec(&newer).unwrap())
        .unwrap();
    assert!(!list_files(&root).is_empty());
    assert_eq!(forgotten(Place::shared(&root), 1000).unwrap(), []);
    assert_eq!(list_files(&root), [], "nothing of it kept");
    assert!(note_forgotten(Place::shared(&root), &item, 1100).unwrap());
    assert_eq!(forgotten(Place::shared(&root), 1100).unwrap().len(), 1);
    // A head that doesn't parse: its chunks, which no head names now,
    // go with it.
    let head = sealed.root.join(format!("h{list}"));
    let chunks = list_files(&root).len();
    vault
        .vault
        .store_quietly(
            &format!("h{list}").parse().unwrap(),
            &hatchling_vault::Secret::new(b"not a head".to_vec()).unwrap(),
        )
        .unwrap();
    assert_eq!(list_files(&root).len(), chunks, "chunks behind it");
    assert_eq!(
        take_forgotten(Place::shared(&root), &item.id, 1200).unwrap(),
        None
    );
    assert_eq!(list_files(&root), [], "chunks gone too");
    assert!(note_forgotten(Place::shared(&root), &item, 1300).unwrap());
    assert_eq!(forgotten(Place::shared(&root), 1300).unwrap().len(), 1);
    // A chunk sealed under another key, or damaged.
    let (chunk, mut bytes) = list_files(&root)
        .into_iter()
        .find(|(name, _)| name.starts_with('d'))
        .unwrap();
    if let Some(last) = bytes.last_mut() {
        *last ^= 1;
    }
    std::fs::write(sealed.root.join(&chunk), bytes).unwrap();
    // A piece whose seal doesn't open may be under another key, as
    // during a rekey: refused, and left as it is.
    let before = list_files(&root);
    assert!(forgotten(Place::shared(&root), 1300).is_err());
    assert!(take_forgotten(Place::shared(&root), &item.id, 1300).is_err());
    assert!(note_forgotten(Place::shared(&root), &item, 1300).is_err());
    assert_eq!(list_files(&root), before, "left as it is");
    // Another value's head in its place doesn't open: an error, and the
    // list left exactly as it is.
    let other = sealed_blobs::key_of(&[b"other"]);
    vault.write(&other, b"other").unwrap();
    std::fs::copy(sealed.root.join(format!("h{other}")), &head).unwrap();
    let before = list_files(&root);
    assert!(forgotten(Place::shared(&root), 1400).is_err());
    assert!(note_forgotten(Place::shared(&root), &item, 1400).is_err());
    assert!(take_forgotten(Place::shared(&root), &item.id, 1400).is_err());
    assert_eq!(list_files(&root), before, "left as it is");
}

/// When memories were last forgotten or restored keeps the latest 256
/// (#1147). One let go counts as turned at the latest time let go, and a
/// record that doesn't read as turned when it was discarded: no forget
/// that waited from before is let through.
#[test]
fn when_memories_turned_is_bounded_and_letting_one_go_never_lets_a_forget_through() {
    let (_scratch, _key, root) = sealed("turned-bounded");
    open_published(Place::shared(&root)).unwrap();
    assert_eq!(turned(Place::shared(&root)).unwrap().at("kept-never"), None);
    let max = i64::try_from(MAX_TURNED).unwrap();
    for n in 0..=max {
        note_turned(Place::shared(&root), &id(&format!("kept-{n}")), 1000 + n).unwrap();
    }
    let all = turned(Place::shared(&root)).unwrap();
    assert_eq!(all.at("kept-never"), Some(1000), "let go: the oldest");
    assert_eq!(all.at("kept-0"), Some(1000));
    assert_eq!(all.at("kept-2"), Some(1002), "kept");
    assert_eq!(all.at(&format!("kept-{max}")), Some(1000 + max));
    // An earlier time doesn't move a later one back.
    note_turned(Place::shared(&root), &id("kept-2"), 5).unwrap();
    assert_eq!(
        turned(Place::shared(&root)).unwrap().at("kept-2"),
        Some(1002)
    );
    // One noted earlier than any is let go at once, and counts from the
    // floor, which it doesn't lower.
    note_turned(Place::shared(&root), &id("kept-late"), 7).unwrap();
    let all = turned(Place::shared(&root)).unwrap();
    assert_eq!(all.at("kept-late"), Some(1000));
    assert_eq!(all.at("kept-1"), Some(1001));
    // A record that doesn't decode, or whose head doesn't: discarded, and
    // every memory counts as turned when it was.
    let sealed = published(Place::shared(&root)).unwrap();
    let vault = sealed.vault().unwrap();
    for broken in [true, false] {
        if broken {
            vault.write(&turned_key(), b"not a record").unwrap();
        } else {
            vault
                .vault
                .store_quietly(
                    &format!("h{}", turned_key()).parse().unwrap(),
                    &hatchling_vault::Secret::new(b"not a head".to_vec()).unwrap(),
                )
                .unwrap();
        }
        let before = hatchling_scheduler::Timestamp::now().as_millisecond();
        let discarded = turned(Place::shared(&root)).unwrap();
        assert!(
            discarded.at("kept-2").is_some_and(|at| at >= before),
            "{discarded:?}"
        );
        assert!(discarded.at("kept-never").is_some_and(|at| at >= before));
        assert_eq!(
            turned(Place::shared(&root)).unwrap(),
            discarded,
            "its floor is kept"
        );
    }
}
