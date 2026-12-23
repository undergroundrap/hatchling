use hatchling_vault::{MasterKey, Store};

use super::*;

/// A sealed store of the test's, and the directory it's in.
fn store(
    name: &str,
) -> (
    crate::api_auth::tests::Scratch,
    MasterKey,
    std::path::PathBuf,
) {
    let scratch = crate::api_auth::tests::scratch(&format!("blobs-{name}"));
    let root = scratch.0.join("store");
    (scratch, MasterKey::generate().unwrap(), root)
}

/// The names of the files in `root`, sorted.
fn files(root: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_value_of_any_size_reads_back_as_written() {
    let (_scratch, key, root) = store("sizes");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let k = key_of(&[b"value"]);
    assert_eq!(read(&vault, &k).unwrap(), None, "nothing kept yet");
    for len in [
        0,
        1,
        MAX_SECRET_BYTES - 1,
        MAX_SECRET_BYTES,
        MAX_SECRET_BYTES + 1,
        3 * MAX_SECRET_BYTES + 7,
    ] {
        let value: Vec<u8> = (0..len).map(|n| u8::try_from(n % 251).unwrap()).collect();
        write(&vault, &k, &value).unwrap();
        assert_eq!(
            read(&vault, &k).unwrap().as_deref(),
            Some(value.as_slice()),
            "{len}"
        );
    }
}

#[test]
fn a_new_value_replaces_the_old_and_leaves_none_of_its_chunks() {
    let (_scratch, key, root) = store("replace");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let k = key_of(&[b"value"]);
    write(&vault, &k, &vec![1; 2 * MAX_SECRET_BYTES + 1]).unwrap();
    write(&vault, &k, b"small").unwrap();
    assert_eq!(read(&vault, &k).unwrap().as_deref(), Some(&b"small"[..]));
    let chunks: Vec<String> = files(&root)
        .into_iter()
        .filter(|name| name.starts_with('d'))
        .collect();
    assert_eq!(
        chunks.len(),
        1,
        "the old generation's three are gone: {chunks:?}"
    );
    assert!(remove(&vault, &k).unwrap());
    assert_eq!(read(&vault, &k).unwrap(), None);
    assert!(!remove(&vault, &k).unwrap(), "removing nothing says so");
    assert!(
        files(&root)
            .iter()
            .all(|name| !name.starts_with('d') && !name.starts_with('h')),
        "{:?}",
        files(&root)
    );
}

/// A removal that can't remove a chunk says so, and leaves the head that
/// names it, so the next one finishes (#1427). A head that doesn't read is
/// removed with every chunk of the key's.
#[test]
fn a_value_that_cant_all_be_removed_says_so_and_goes_the_next_time() {
    let (_scratch, key, root) = store("whole");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let k = key_of(&[b"value"]);
    assert!(!remove_whole(&vault, &root, &k).unwrap(), "none there");
    write(&vault, &k, &vec![1; 2 * MAX_SECRET_BYTES + 1]).unwrap();
    let kept = || {
        files(&root)
            .into_iter()
            .filter(|name| name.starts_with('d') || name.starts_with('h'))
            .count()
    };
    // A chunk whose place a directory has can't be removed as a file.
    let chunk = root.join(chunk_name(&k, 1, 1).unwrap().as_str());
    std::fs::remove_file(&chunk).unwrap();
    std::fs::create_dir(&chunk).unwrap();
    for _ in 0..2 {
        assert!(matches!(
            remove_whole(&vault, &root, &k),
            Err(Failure::Vault(_))
        ));
        assert_eq!(kept(), 3, "the head, that chunk and the one after it");
    }
    std::fs::remove_dir(&chunk).unwrap();
    assert!(remove_whole(&vault, &root, &k).unwrap());
    assert_eq!(kept(), 0);
    write(&vault, &k, &vec![1; MAX_SECRET_BYTES + 1]).unwrap();
    std::fs::write(root.join(head_name(&k).unwrap().as_str()), b"no head").unwrap();
    assert!(remove_whole(&vault, &root, &k).unwrap());
    assert_eq!(kept(), 0);
}

#[test]
fn a_write_cut_short_before_its_head_leaves_the_old_value() {
    let (_scratch, key, root) = store("cut");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let k = key_of(&[b"value"]);
    write(&vault, &k, b"old").unwrap();
    // The next generation's chunk written, its head not: what a crash
    // between them leaves.
    let next = chunk_name(&k, 2, 0).unwrap();
    vault
        .store_quietly(&next, &Secret::new(b"new".to_vec()).unwrap())
        .unwrap();
    assert_eq!(read(&vault, &k).unwrap().as_deref(), Some(&b"old"[..]));
    // And written again whole, the stray chunk is the new value's.
    write(&vault, &k, b"newer").unwrap();
    assert_eq!(read(&vault, &k).unwrap().as_deref(), Some(&b"newer"[..]));
}

#[test]
fn a_chunk_missing_short_or_swapped_is_refused() {
    let (_scratch, key, root) = store("broken");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let (a, b) = (key_of(&[b"a"]), key_of(&[b"b"]));
    write(&vault, &a, &vec![1; MAX_SECRET_BYTES + 5]).unwrap();
    write(&vault, &b, b"other").unwrap();
    // The second chunk gone.
    vault.remove(&chunk_name(&a, 1, 1).unwrap()).unwrap();
    assert!(matches!(read(&vault, &a), Err(Failure::Corrupt)));
    // A head naming one generation over a first chunk that isn't full.
    write(&vault, &a, &vec![1; MAX_SECRET_BYTES + 5]).unwrap();
    vault
        .store_quietly(
            &chunk_name(&a, 2, 0).unwrap(),
            &Secret::new(vec![1; 3]).unwrap(),
        )
        .unwrap();
    assert!(matches!(read(&vault, &a), Err(Failure::Corrupt)));
    // Another value's chunk moved into this one's name doesn't open.
    std::fs::copy(
        root.join(chunk_name(&b, 1, 0).unwrap().as_str()),
        root.join(chunk_name(&a, 2, 0).unwrap().as_str()),
    )
    .unwrap();
    assert!(matches!(read(&vault, &a), Err(Failure::Vault(_))));
}

#[test]
fn too_large_a_value_is_refused_before_anything_is_written() {
    let (_scratch, key, root) = store("large");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let k = key_of(&[b"value"]);
    let most = vec![0; MAX_CHUNKS * MAX_SECRET_BYTES];
    write(&vault, &k, &most).unwrap();
    assert_eq!(
        read(&vault, &k).unwrap().map(|value| value.len()),
        Some(most.len())
    );
    assert!(matches!(
        write(&vault, &k, &vec![0; MAX_CHUNKS * MAX_SECRET_BYTES + 1]),
        Err(Failure::TooLarge { len }) if len == MAX_CHUNKS * MAX_SECRET_BYTES + 1
    ));
    assert_eq!(
        read(&vault, &k).unwrap().map(|value| value.len()),
        Some(most.len())
    );
}

#[test]
fn a_key_names_its_parts_and_no_others() {
    assert_eq!(key_of(&[b"ab", b"c"]).len(), 40);
    assert_ne!(key_of(&[b"ab", b"c"]), key_of(&[b"a", b"bc"]));
    assert_ne!(key_of(&[b"ab"]), key_of(&[b"ab", b""]));
    assert_eq!(key_of(&[b"x"]), key_of(&[b"x"]));
    assert!(key_of(&[b"x"]).bytes().all(|byte| byte.is_ascii_hexdigit()));
}

/// A value is discarded whatever state it's in (#1143): a whole one with
/// its chunks, one whose head doesn't parse with the chunks no head names
/// now, chunks left without a head, and none, said so. No other value's
/// files are touched.
#[test]
fn a_value_is_discarded_whole_or_broken() {
    let (_scratch, key, root) = store("discard");
    let vault = SealedVault::open_in(&root, &key, Store::MEMORY).unwrap();
    let (a, b) = (key_of(&[b"a"]), key_of(&[b"b"]));
    assert!(!discard(&vault, &root, &a).unwrap(), "none");
    let of = |key: &str| -> Vec<String> {
        files(&root)
            .into_iter()
            .filter(|file| file.get(1..).is_some_and(|rest| rest.starts_with(key)))
            .collect()
    };
    write(&vault, &a, &vec![1; MAX_SECRET_BYTES + 5]).unwrap();
    write(&vault, &b, b"other").unwrap();
    let theirs = of(&b);
    assert_eq!(theirs.len(), 2);
    assert!(discard(&vault, &root, &a).unwrap());
    assert_eq!(read(&vault, &a).unwrap(), None);
    assert_eq!(of(&a), Vec::<String>::new());
    assert_eq!(of(&b), theirs);
    // A head that doesn't parse, over two chunks.
    write(&vault, &a, &vec![1; MAX_SECRET_BYTES + 5]).unwrap();
    vault
        .store_quietly(
            &head_name(&a).unwrap(),
            &Secret::new(b"not a head".to_vec()).unwrap(),
        )
        .unwrap();
    assert_eq!(of(&a).len(), 3);
    assert!(matches!(read(&vault, &a), Err(Failure::Corrupt)));
    assert!(
        matches!(remove(&vault, &a), Err(Failure::Corrupt)),
        "remove can't"
    );
    assert!(discard(&vault, &root, &a).unwrap());
    assert_eq!(of(&a), Vec::<String>::new());
    // Chunks with no head: a write cut short.
    write(&vault, &a, b"cut short").unwrap();
    vault.remove(&head_name(&a).unwrap()).unwrap();
    assert_eq!(of(&a).len(), 1);
    assert!(discard(&vault, &root, &a).unwrap());
    assert_eq!(of(&a), Vec::<String>::new());
    assert_eq!(read(&vault, &b).unwrap().as_deref(), Some(&b"other"[..]));
    assert_eq!(of(&b), theirs);
    // What the store wouldn't name a chunk of it, or isn't a file, is
    // left, and stops nothing.
    let longer = root.join(format!("d{a}{}", "0".repeat(19)));
    let unnamed = root.join(format!("d{a}{}", "!".repeat(18)));
    let folder = root.join(format!("d{a}{}", "0".repeat(18)));
    std::fs::write(&longer, b"x").unwrap();
    std::fs::write(&unnamed, b"x").unwrap();
    std::fs::create_dir(&folder).unwrap();
    assert!(!discard(&vault, &root, &a).unwrap());
    assert!(longer.is_file() && unnamed.is_file() && folder.is_dir());
}
