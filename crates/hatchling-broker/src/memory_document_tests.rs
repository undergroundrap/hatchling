//! WO-059 slice 1: the owner's memory as one document.

use std::str::FromStr;

use hatchling_memory::{KeptRecord, MemoryId, RetentionPolicy};

use super::*;

fn item(id: &str, content: &str, kind: Option<MemoryKind>, at: u64) -> (String, MemoryItem) {
    let mut record = KeptRecord::automatic(None, None, at);
    record.kind = kind;
    (
        format!("user/{id}"),
        MemoryItem {
            id: MemoryId::from_str(id).unwrap(),
            scope: MemoryScope::User,
            content: content.to_owned(),
            tags: vec![Tag::from_str("recall").unwrap()],
            created_at_secs: at,
            updated_at_secs: at,
            retention: RetentionPolicy::Keep,
            record: Some(record),
        },
    )
}

/// Grouped under the Memory page's headings in their order, the oldest
/// first under each, with no heading for a kind that has none; each bullet
/// ends with its reference, and a memory's later lines stay in its bullet.
#[test]
fn the_document_groups_each_memory_under_its_kind() {
    let listed = vec![
        item("m3", "The build runs on CI.", Some(MemoryKind::Work), 30),
        item(
            "m1",
            "The owner lives in York.",
            Some(MemoryKind::Owner),
            20,
        ),
        item(
            "m2",
            "Pepper is the owner's cat.",
            Some(MemoryKind::Owner),
            10,
        ),
        item(
            "m4",
            "Keep answers short.\nUse lists for steps.",
            Some(MemoryKind::Guidance),
            40,
        ),
        item("m5", "  An older note.  ", None, 5),
    ];
    let (text, _) = render(&listed);
    assert_eq!(
        text,
        "# Memory\n\
         \n## About you\n\n\
         - Pepper is the owner's cat. <!-- m:user/m2 -->\n\
         - The owner lives in York. <!-- m:user/m1 -->\n\
         \n## How you want it to work\n\n\
         - Keep answers short.\n  Use lists for steps. <!-- m:user/m4 -->\n\
         \n## About your work\n\n\
         - The build runs on CI. <!-- m:user/m3 -->\n\
         \n## Other\n\n\
         - An older note. <!-- m:user/m5 -->\n"
    );
    // The same memories in another order: the same document.
    let mut reversed = listed.clone();
    reversed.reverse();
    assert_eq!(render(&reversed), render(&listed));
    // Kept at the same time, by id.
    let tied = vec![item("b", "Second.", None, 1), item("a", "First.", None, 1)];
    assert_eq!(
        render(&tied).0,
        "# Memory\n\n## Other\n\n- First. <!-- m:user/a -->\n- Second. <!-- m:user/b -->\n"
    );
    // Nothing kept: the title alone.
    assert_eq!(render(&[]).0, "# Memory\n");
}

/// The version changes with any memory's words, kind or record, and with
/// one more or one fewer, never with their order.
#[test]
fn the_version_changes_with_any_memory_and_not_with_order() {
    let listed = vec![
        item(
            "m1",
            "The owner lives in York.",
            Some(MemoryKind::Owner),
            20,
        ),
        item(
            "m2",
            "Pepper is the owner's cat.",
            Some(MemoryKind::Owner),
            10,
        ),
    ];
    let base = version(&listed);
    assert_eq!(base.len(), 64);
    let mut reversed = listed.clone();
    reversed.reverse();
    assert_eq!(version(&reversed), base);
    // The first memory, changed by `change`.
    let first = |change: fn(&mut (String, MemoryItem))| {
        let mut changed = listed.clone();
        if let Some(it) = changed.first_mut() {
            change(it);
        }
        changed
    };
    let reworded = first(|(_, item)| item.content = String::from("The owner lives in Leeds."));
    let rekinded = first(|(_, item)| {
        if let Some(record) = item.record.as_mut() {
            record.kind = Some(MemoryKind::Work);
        }
    });
    let confirmed = first(|(_, item)| {
        if let Some(record) = item.record.as_mut() {
            record.confirmed_at_secs = 99;
        }
    });
    let renamed = first(|(id, _)| *id = String::from("user/m9"));
    let fewer: Vec<(String, MemoryItem)> = listed.iter().take(1).cloned().collect();
    let mut more = listed.clone();
    more.push(item("m3", "A third.", None, 5));
    for (what, changed) in [
        ("reworded", reworded),
        ("rekinded", rekinded),
        ("confirmed", confirmed),
        ("fewer", fewer),
        ("more", more),
        ("renamed", renamed),
    ] {
        assert_ne!(version(&changed), base, "{what}");
    }
}
