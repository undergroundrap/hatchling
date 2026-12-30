//! WO-059 slice 1: the owner's memory as one document.

use std::str::FromStr;

use hatchling_memory::{KeptRecord, MemoryId, RetentionPolicy};

use std::fmt::Write as _;

use hatchling_core::ui::KeptFrom;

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

// WO-059 slice 2: the owner saves the document.

/// What a bullet reads as, for the tests.
fn read(text: &str) -> Vec<(Option<MemoryKind>, String, Option<String>)> {
    parse(text)
        .unwrap()
        .into_iter()
        .map(|bullet| (bullet.kind, bullet.words, bullet.reference))
        .collect()
}

/// Why `text` can't be read: its bullet and the start of its reason.
fn unread(text: &str) -> (u32, String) {
    let refusal = parse(text).unwrap_err();
    (refusal.bullet, refusal.reason)
}

/// The document of what's rendered reads back as the memories it was made
/// from: each bullet's kind, words and reference, later lines included.
#[test]
fn the_document_reads_back_as_it_was_written() {
    let listed = vec![
        item(
            "m1",
            "The owner lives in York.",
            Some(MemoryKind::Owner),
            20,
        ),
        item(
            "m4",
            "Keep answers short.\nUse lists for steps.",
            Some(MemoryKind::Guidance),
            40,
        ),
        item("m5", "An older note.", None, 5),
    ];
    let (text, _) = render(&listed);
    assert_eq!(
        read(&text),
        [
            (
                Some(MemoryKind::Owner),
                String::from("The owner lives in York."),
                Some(String::from("user/m1"))
            ),
            (
                Some(MemoryKind::Guidance),
                String::from("Keep answers short.\nUse lists for steps."),
                Some(String::from("user/m4"))
            ),
            (
                None,
                String::from("An older note."),
                Some(String::from("user/m5"))
            ),
        ]
    );
    // Windows line ends, `* ` bullets, an empty bullet, a bullet under no
    // heading, and a comment that isn't a reference: all read as written.
    assert_eq!(
        read(
            "- Under no heading.\r\n\r\n## About you\r\n\r\n* Starred.\r\n-\r\n- \r\n- See <!-- a note --> here.\r\n"
        ),
        [
            (None, String::from("Under no heading."), None),
            (Some(MemoryKind::Owner), String::from("Starred."), None),
            (
                Some(MemoryKind::Owner),
                String::from("See <!-- a note --> here."),
                None
            ),
        ]
    );
    assert_eq!(read(""), []);
    assert_eq!(read("# Memory\n"), []);
}

/// A memory of several paragraphs is read back as it was kept, and so is
/// one an editor has taken the spaces from: its blank lines don't end it.
#[test]
fn a_memory_of_several_paragraphs_is_read_back_as_kept() {
    let words = "Two things.\n\nThe first.\n\n\nThe second.";
    let listed = vec![
        item("m1", words, Some(MemoryKind::Owner), 10),
        item("m2", "Another.", Some(MemoryKind::Owner), 20),
    ];
    let (text, _) = render(&listed);
    let kept = [
        (
            Some(MemoryKind::Owner),
            words.to_owned(),
            Some(String::from("user/m1")),
        ),
        (
            Some(MemoryKind::Owner),
            String::from("Another."),
            Some(String::from("user/m2")),
        ),
    ];
    assert_eq!(read(&text), kept);
    let trimmed = text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    assert_ne!(trimmed, text);
    assert_eq!(read(&trimmed), kept);
    // Past its reference, an indented line isn't part of it: it would lose
    // the reference, and the memory with it.
    let (bullet, reason) =
        unread("## About you\n\n- Mine. <!-- m:user/m1 -->\n\n  More of my own.\n");
    assert_eq!(bullet, 0);
    assert!(
        reason.starts_with("“More of my own.” isn't a memory or a heading"),
        "{reason}"
    );
}

/// A bullet for each of `numbers`.
fn memories(numbers: impl Iterator<Item = usize>) -> String {
    numbers.fold(String::new(), |mut out, n| {
        let _ = writeln!(out, "- Memory {n}.");
        out
    })
}

/// A line the document doesn't have, a heading it doesn't know, or a
/// reference it didn't write isn't read past: the save says which.
#[test]
fn what_the_document_never_holds_is_refused_by_line_or_bullet() {
    let (bullet, reason) = unread("## Holidays\n\n- Somewhere warm.\n");
    assert_eq!(bullet, 0);
    assert!(
        reason.starts_with("“Holidays” isn't one of the headings"),
        "{reason}"
    );
    let (bullet, reason) = unread("## About you\n\n- One.\n\nA paragraph of my own.\n");
    assert_eq!(bullet, 0);
    assert!(
        reason.starts_with("“A paragraph of my own.” isn't a memory or a heading"),
        "{reason}"
    );
    // A line not indented doesn't continue a bullet.
    let (bullet, _) = unread("## About you\n\n- One.\nNot indented.\n");
    assert_eq!(bullet, 0);
    // A long line is quoted only in part.
    let (_, reason) = unread(&format!("{}\n", "w".repeat(200)));
    assert!(reason.contains(&format!("{}…", "w".repeat(60))), "{reason}");
    for broken in [
        "- Mine. <!-- m:user/a b -->\n",
        "- Mine. <!-- m:project/a -->\n",
        "- Mine. <!-- m:user/ -->\n",
        "- Mine. <!-- m:user/a-->\n",
        "- Mine. <!--m:user/a -->\n",
    ] {
        let (bullet, reason) = unread(&format!("## About you\n\n- First.\n{broken}"));
        assert_eq!(bullet, 2, "{broken}");
        assert!(
            reason.starts_with("its reference to a memory isn't one"),
            "{broken}: {reason}"
        );
    }
    let many = memories(0..=MAX_BULLETS);
    let (bullet, reason) = unread(&format!("## About you\n\n{many}"));
    assert_eq!(usize::try_from(bullet).unwrap(), MAX_BULLETS + 1);
    assert!(reason.contains("at most 500"), "{reason}");
    let at_most = memories(0..MAX_BULLETS);
    assert_eq!(
        parse(&format!("## About you\n\n{at_most}")).unwrap().len(),
        MAX_BULLETS
    );
}

/// The memories of a document, with reasons on m4.
fn current() -> Vec<(String, MemoryItem)> {
    let mut listed = vec![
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
        item("m4", "Keep answers short.", Some(MemoryKind::Guidance), 40),
        item("m5", "An older note.", None, 5),
    ];
    if let Some(record) = listed.first_mut().and_then(|(_, m1)| m1.record.as_mut()) {
        record.absence = true;
    }
    if let Some((_, m4)) = listed.get_mut(2) {
        if let Some(record) = m4.record.as_mut() {
            record.why = Some(String::from("They read on a phone."));
            record.how_to_apply = Some(String::from("Every answer."));
        }
    }
    listed
}

/// What a save of `text` would change in [`current`], said briefly.
fn planned(text: &str) -> Result<Vec<String>, (u32, String)> {
    let bullets = parse(text).map_err(|refusal| (refusal.bullet, refusal.reason))?;
    let planned = plan(&bullets, &current()).map_err(|refusal| (refusal.bullet, refusal.reason))?;
    Ok(planned
        .changes
        .iter()
        .map(|change| match change {
            Change::Keep { bullet, proposal } => {
                format!("keep {bullet} {:?} {}", proposal.kind, proposal.content)
            }
            Change::Correct { bullet, proposal } => {
                format!(
                    "correct {bullet} {:?} {} replacing {} why {:?} how {:?}",
                    proposal.kind,
                    proposal.content,
                    proposal
                        .supersedes
                        .as_ref()
                        .map_or("", |old| old.id.as_str()),
                    proposal.why,
                    proposal.how_to_apply
                ) + if proposal.absence { " absent" } else { "" }
            }
            Change::Rekind { id, kind } => format!("rekind {id} {kind:?}"),
            Change::Forget { id } => format!("forget {id}"),
        })
        .collect())
}

/// The document of [`current`], with `edit` done to its text.
fn edited(edit: impl Fn(&str) -> String) -> String {
    edit(&render(&current()).0)
}

/// Saved unchanged, nothing changes. Each edit is what it looks like: words
/// changed are a correction keeping the memory's reasons, a move changes
/// kind, a new bullet is kept of its heading's kind, a removed one is
/// forgotten, and forgetting comes first.
#[test]
fn each_edit_is_the_change_it_looks_like() {
    assert_eq!(planned(&render(&current()).0), Ok(vec![]));
    assert_eq!(
        planned(&edited(
            |text| text.replace("Keep answers short.", "Keep answers very short.")
        )),
        Ok(vec![String::from(
            "correct 3 Guidance Keep answers very short. replacing m4 why Some(\"They read on a phone.\") how Some(\"Every answer.\")"
        )])
    );
    let moved = edited(|text| {
        text.replace("- The owner lives in York. <!-- m:user/m1 -->\n", "")
            .replace("## About your work", "")
            .replace(
                "- Keep answers short. <!-- m:user/m4 -->\n",
                "- Keep answers short. <!-- m:user/m4 -->\n\n## Where something is\n\n- The owner lives in York. <!-- m:user/m1 -->\n",
            )
    });
    assert_eq!(
        planned(&moved),
        Ok(vec![String::from("rekind user/m1 Pointer")])
    );
    assert_eq!(
        planned(&edited(|text| text.replace(
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n",
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n- The owner has a dog called Rook.\n"
        ))),
        Ok(vec![String::from(
            "keep 2 Owner The owner has a dog called Rook."
        )])
    );
    // A new bullet is of its own heading's kind.
    assert_eq!(
        planned(&edited(|text| text.replace(
            "- Keep answers short. <!-- m:user/m4 -->\n",
            "- Keep answers short. <!-- m:user/m4 -->\n- Use metric units.\n"
        ))),
        Ok(vec![String::from("keep 4 Guidance Use metric units.")])
    );
    // Removed, and its words kept in another bullet: forgotten first.
    assert_eq!(
        planned(&edited(|text| text
            .replace("- Pepper is the owner's cat. <!-- m:user/m2 -->\n", "")
            .replace(
                "The owner lives in York.",
                "Pepper is the owner's cat."
            ))),
        Ok(vec![
            String::from("forget user/m2"),
            String::from(
                "correct 1 Owner Pepper is the owner's cat. replacing m1 why None how None absent"
            ),
        ])
    );
    // Everything removed: everything forgotten.
    assert_eq!(
        planned("# Memory\n"),
        Ok(["m1", "m2", "m4", "m5"]
            .map(|id| format!("forget user/{id}"))
            .to_vec())
    );
}

/// What can't be saved as written refuses the whole save, naming the
/// bullet and why.
#[test]
fn a_bullet_that_cant_be_kept_refuses_the_save_and_says_which() {
    let refused = |text: &str| planned(text).unwrap_err();
    // Under Other, or no heading: a new memory, an edit or a move there.
    for text in [
        edited(|text| format!("- No heading.\n\n{text}")),
        edited(|text| text.replace("- An older note.", "- An older note.\n- A new note.")),
        edited(|text| text.replace("An older note.", "A changed note.")),
        edited(|text| {
            text.replace("- Keep answers short. <!-- m:user/m4 -->\n", "")
                .replace(
                    "- An older note.",
                    "- Keep answers short. <!-- m:user/m4 -->\n- An older note.",
                )
        }),
    ] {
        let (_, reason) = refused(&text);
        assert!(
            reason.starts_with("put it under one of the headings"),
            "{text}: {reason}"
        );
    }
    // An unchanged memory with no kind stays under Other.
    assert_eq!(planned(&render(&current()).0), Ok(vec![]));
    let (bullet, reason) = refused(&edited(|text| {
        text.replace(
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n",
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n- Pepper again. <!-- m:user/m2 -->\n",
        )
    }));
    assert_eq!(bullet, 2);
    assert!(
        reason.starts_with("it names the same memory as bullet 1"),
        "{reason}"
    );
    let (bullet, reason) = refused(&edited(|text| text.replace("m:user/m2", "m:user/m9")));
    assert_eq!(bullet, 1);
    assert!(
        reason.starts_with("it names a memory that isn't kept"),
        "{reason}"
    );
    let (bullet, reason) = refused(&edited(|text| {
        text.replace(
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n",
            "- Pepper is the owner's cat. <!-- m:user/m2 -->\n- Pepper is the owner's cat.\n",
        )
    }));
    assert_eq!(bullet, 2);
    assert!(
        reason.starts_with("it says the same as bullet 1"),
        "{reason}"
    );
    // Checked as the agent's words are: a relative day, or nothing at all.
    let (bullet, reason) = refused(&edited(|text| {
        text.replace("The owner lives in York.", "The owner moves next week.")
    }));
    assert_eq!(bullet, 2);
    assert!(reason.contains("next week"), "{reason}");
    let (bullet, _) = refused(&edited(|text| {
        text.replace("The owner lives in York. ", "")
    }));
    assert_eq!(bullet, 2);
}

/// A broker whose memory is kept in `dir`, scheduling on, so refusals are.
fn broker(name: &str) -> (Config, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-document-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    (config, dir)
}

/// Keeps `words` of `kind` as the owner approved them, at `at`.
fn kept(config: &Config, words: &str, kind: MemoryKind, why: Option<&str>, at: i64) {
    let proposal = crate::memory_proposal::Checked {
        kind,
        why: why.map(str::to_owned),
        how_to_apply: why.map(|_| String::from("Every answer.")),
        ..crate::memory_proposal::Checked::owner(words)
    };
    crate::memory_keep::keep(
        config,
        &proposal,
        Some("confirm-1"),
        &crate::memory_keep::ProposedIn::default(),
        at,
    )
    .unwrap();
}

/// The owner's document now, and its version.
fn now_reads(config: &Config) -> (String, String) {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let KeptResult::Document { text, version } = document(&store, &principal, 1_800_000_000) else {
        return (String::new(), String::new());
    };
    (text, version)
}

/// The owner's list: each memory's words, where it came from, its kind.
fn listed_now(config: &Config) -> Vec<(String, KeptFrom, Option<String>)> {
    let KeptResult::Listed { kept, .. } = crate::memory_keep::handle_kept_op(
        config,
        &hatchling_core::ui::KeptOp::List {
            after: None,
            chat_id: None,
        },
    ) else {
        return Vec::new();
    };
    let mut listed: Vec<_> = kept
        .into_iter()
        .map(|kept| (kept.content, kept.from, kept.kind))
        .collect();
    listed.sort_by(|a, b| a.0.cmp(&b.0));
    listed
}

/// When the memory whose words hold `words` was kept, as the owner's list
/// says.
fn kept_when(config: &Config, words: &str) -> Option<u64> {
    let KeptResult::Listed { kept, .. } = crate::memory_keep::handle_kept_op(
        config,
        &hatchling_core::ui::KeptOp::List {
            after: None,
            chat_id: None,
        },
    ) else {
        return None;
    };
    kept.iter()
        .find(|kept| kept.content.contains(words))
        .map(|kept| kept.kept_at)
}

/// The words of the owner's memories another replaced.
fn retired(config: &Config) -> Vec<String> {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let superseded: Tag = crate::memory_keep::SUPERSEDED_TAG.parse().unwrap();
    store
        .recall_by_tag(&principal, &MemoryScope::User, &superseded, 1_800_000_000)
        .unwrap()
        .into_iter()
        .map(|item| item.content)
        .collect()
}

/// No message goes with what was taken out.
fn none(_: &[String]) -> crate::said::Went {
    crate::said::Went::default()
}

/// [`save_checked`], whose first change nobody waits for and with no messages.
fn saves(
    config: &Config,
    text: &str,
    version: &str,
    confirm: bool,
    holds: &dyn Fn(&str) -> bool,
) -> KeptResult {
    save_checked(config, text, version, confirm, holds, &|| (), &none)
}

/// End to end: the preview changes nothing; confirmed, an edit is the
/// owner's correction and the old memory retired, a new bullet is kept as
/// theirs from their file, a removed one is forgotten and its words
/// refused, a moved one changes kind; and none counts in the day's keeps.
#[test]
fn a_confirmed_save_applies_every_change_and_a_preview_none() {
    let (config, dir) = broker("save");
    kept(
        &config,
        "The owner lives in York.",
        MemoryKind::Owner,
        None,
        10,
    );
    kept(
        &config,
        "Pepper is the owner's cat.",
        MemoryKind::Owner,
        None,
        20,
    );
    kept(
        &config,
        "Keep answers short.",
        MemoryKind::Guidance,
        Some("They read on a phone."),
        30,
    );
    let (text, version) = now_reads(&config);
    let left = crate::memory_keep::keeps_left(&config, 1_800_000_000);
    let edit = text
        .replace("The owner lives in York.", "The owner lives in Leeds.")
        .replace(
            "- Pepper is the owner's cat.",
            "- The owner has a dog called Rook.\n- Pepper is the owner's cat.",
        )
        .replace("## How you want it to work", "## Where something is");
    let edit = edit
        .lines()
        .filter(|line| !line.starts_with("- Pepper"))
        .fold(String::new(), |mut out, line| {
            let _ = writeln!(out, "{line}");
            out
        });
    let never = |_: &str| false;
    assert_eq!(
        saves(&config, &edit, &version, false, &never),
        KeptResult::WouldSave {
            kept: 1,
            changed: 2,
            forgotten: 1
        }
    );
    assert_eq!(now_reads(&config).1, version, "a preview changes nothing");
    let saved = saves(&config, &edit, &version, true, &never);
    let (after, now) = if let KeptResult::Saved {
        kept,
        changed,
        forgotten,
        text,
        version,
        ..
    } = saved
    {
        assert_eq!((kept, changed, forgotten), (1, 2, 1));
        Some((text, version))
    } else {
        None
    }
    .unwrap();
    assert_ne!(now, version);
    assert_eq!(now_reads(&config), (after, now));
    assert_eq!(
        listed_now(&config),
        [
            (
                String::from("Keep answers short."),
                KeptFrom::Approval,
                Some(String::from("pointer"))
            ),
            (
                String::from("The owner has a dog called Rook."),
                KeptFrom::Edit,
                Some(String::from("owner"))
            ),
            (
                String::from("The owner lives in Leeds."),
                KeptFrom::Edit,
                Some(String::from("owner"))
            ),
        ]
    );
    // Kept now, by the broker's clock.
    let rook = kept_when(&config, "Rook");
    assert!(rook.is_some_and(|at| at > 1_700_000_000), "{rook:?}");
    // The old words are retired, not removed; the forgotten ones are
    // refused from now on.
    assert_eq!(retired(&config), ["The owner lives in York."]);
    let refused = |words: &str| {
        let owners = config.scheduler.owners();
        crate::memory_refused::refused(&owners, config.memory.place(), words)
    };
    assert!(refused("Pepper is the owner's cat."));
    assert!(!refused("The owner lives in York."));
    // The owner's edits aren't kept automatically: the day's keeps stand.
    assert_eq!(crate::memory_keep::keeps_left(&config, 1_800_000_000), left);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save's refusal: its bullet and reason.
fn refusal(result: KeptResult) -> (u32, String) {
    if let KeptResult::NotSaved { bullet, reason } = result {
        Some((bullet, reason))
    } else {
        None
    }
    .unwrap()
}

/// A save made from another version, one holding a secret, one too long,
/// one that can't be read, or with no memory at all: nothing is applied.
#[test]
fn a_save_that_isnt_applied_changes_nothing_and_says_why() {
    let (config, dir) = broker("refused");
    kept(
        &config,
        "The owner lives in York.",
        MemoryKind::Owner,
        None,
        10,
    );
    let (text, version) = now_reads(&config);
    let edit = text.replace("York", "Leeds");
    let never = |_: &str| false;
    // Made from an older version: the document as it is now.
    assert_eq!(
        saves(&config, &edit, "an-older-version", true, &never),
        KeptResult::ChangedSince {
            text,
            version: version.clone()
        }
    );
    // A preview from an older version is told so too.
    assert!(matches!(
        saves(&config, &edit, "an-older-version", false, &never),
        KeptResult::ChangedSince { .. }
    ));
    // Changed after the plan, before the writes (the vault's check runs
    // between them): the document as it now is, and nothing applied.
    let racing = |_: &str| {
        kept(
            &config,
            "The owner has a dog called Rook.",
            MemoryKind::Owner,
            None,
            20,
        );
        false
    };
    let raced = saves(&config, &edit, &version, true, &racing);
    let (now_text, now_version) = now_reads(&config);
    assert_eq!(
        raced,
        KeptResult::ChangedSince {
            text: now_text.clone(),
            version: now_version
        }
    );
    assert!(
        now_text.contains("York") && !now_text.contains("Leeds"),
        "{now_text}"
    );
    let (text, version) = (now_text, now_reads(&config).1);
    let edit = text.replace("York", "Leeds");
    // Holding a secret: refused, naming the bullet, never the secret.
    let holds = |words: &str| words.contains("Leeds");
    let (bullet, reason) = refusal(saves(&config, &edit, &version, false, &holds));
    assert_eq!(bullet, 1);
    assert!(
        reason.starts_with("it holds something Hatchling keeps as a secret"),
        "{reason}"
    );
    assert!(!reason.contains("Leeds"));
    // Unchanged words aren't checked again.
    assert_eq!(
        saves(&config, &text, &version, false, &|_: &str| true),
        KeptResult::WouldSave {
            kept: 0,
            changed: 0,
            forgotten: 0
        }
    );
    let long = "x".repeat(MAX_SAVE_BYTES + 1);
    let (bullet, reason) = refusal(saves(&config, &long, &version, true, &never));
    assert_eq!(bullet, 0);
    assert!(reason.starts_with("it's over 48 KiB"), "{reason}");
    // At the bound, it's read: refused for what it says, not its size.
    let full = "x".repeat(MAX_SAVE_BYTES);
    let (_, at_bound) = refusal(saves(&config, &full, &version, true, &never));
    assert!(!at_bound.starts_with("it's over"), "{at_bound}");
    assert!(matches!(
        saves(&config, "Stray words.\n", &version, true, &never),
        KeptResult::NotSaved { bullet: 0, .. }
    ));
    assert_eq!(
        now_reads(&config),
        (text, version.clone()),
        "nothing was applied"
    );
    let mut off = config;
    off.memory.root = std::path::PathBuf::new();
    assert_eq!(saves(&off, &edit, &version, true, &never), KeptResult::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The real save checks with the vault: with nothing held, it saves.
#[test]
fn the_save_asks_the_vault() {
    let (config, dir) = broker("vault");
    kept(
        &config,
        "The owner lives in York.",
        MemoryKind::Owner,
        None,
        10,
    );
    let (text, version) = now_reads(&config);
    let key = hatchling_vault::MasterKey::generate().unwrap();
    assert_eq!(
        save(
            &config,
            &key,
            &text.replace("York", "Leeds"),
            &version,
            false
        ),
        KeptResult::WouldSave {
            kept: 0,
            changed: 1,
            forgotten: 0
        }
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save whose first change can't be made, while another memory was kept: the
/// owner isn't told that some of theirs was saved.
#[test]
fn a_save_that_wrote_nothing_doesnt_say_it_did() {
    let (config, dir) = broker("none-written");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&config).attach(std::sync::Arc::clone(&bus));
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    // With no record, it can't be moved to another heading.
    let (id, tag) = ("mem-older".parse().unwrap(), Tag::from_str("recall"));
    let (scope, stays) = (MemoryScope::User, RetentionPolicy::Keep);
    store
        .write(
            &principal,
            &scope,
            &id,
            "An older note.",
            &[tag.unwrap()],
            stays,
            10,
        )
        .unwrap();
    let (text, version) = now_reads(&config);
    let moved = text.replace("## Other", "## About your work");
    assert_ne!(moved, text);
    let begins = || {
        let york = "The owner lives in York.";
        kept(&config, york, MemoryKind::Owner, None, 20);
    };
    let never = |_: &str| false;
    let answer = save_checked(&config, &moved, &version, true, &never, &begins, &none);
    assert!(
        matches!(answer, KeptResult::ChangedSince { .. }),
        "{answer:?}"
    );
    let told: Vec<String> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            if let hatchling_core::ui::UiEventBody::ChatMessage(message) = event.body {
                Some(message.text)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(told, [NOT_WRITTEN]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A correction whose new words are kept, and what it corrects can't be put
/// away, isn't told as saved: the agent may still be given both (#1538).
#[test]
fn a_correction_that_leaves_the_old_words_isnt_saved() {
    let (config, dir) = broker("half-corrected");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&config).attach(std::sync::Arc::clone(&bus));
    let york = "The owner lives in York.";
    kept(&config, york, MemoryKind::Owner, None, 20);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let (ids, _) = listed(&store, &principal, 100).unwrap();
    let (_, old) = ids.first().unwrap();
    let (text, version) = now_reads(&config);
    let moved = text.replace("York", "Leeds");
    assert_ne!(moved, text);
    let begins = || crate::memory_sealed::damage(config.memory.place(), &old.id).unwrap();
    let never = |_: &str| false;
    let answer = save_checked(&config, &moved, &version, true, &never, &begins, &none);
    assert!(!matches!(answer, KeptResult::Saved { .. }), "{answer:?}");
    let told = bus.after(None).into_iter().any(|event| {
        matches!(
            event.body,
            hatchling_core::ui::UiEventBody::ChatMessage(message) if message.text == NOT_WRITTEN
        )
    });
    assert!(told, "the owner isn't told");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whoever is told that a save begins hears it before anything is changed, and
/// not of a preview, nor of a save that isn't made.
#[test]
fn a_save_says_it_begins_before_its_first_change() {
    let (config, dir) = broker("begins");
    kept(
        &config,
        "The owner lives in York.",
        MemoryKind::Owner,
        None,
        10,
    );
    let (text, version) = now_reads(&config);
    let edit = text.replace("York", "Leeds");
    let seen = std::cell::RefCell::new(Vec::new());
    let begins = || seen.borrow_mut().push(now_reads(&config).1);
    let never = |_: &str| false;
    for (from, confirm) in [(&*version, false), ("an-older-version", true)] {
        let _ = save_checked(&config, &edit, from, confirm, &never, &begins, &none);
        assert!(seen.borrow().is_empty());
    }
    let saved = save_checked(&config, &edit, &version, true, &never, &begins, &none);
    assert!(matches!(saved, KeptResult::Saved { .. }));
    assert_eq!(*seen.borrow(), [version]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save whose only change can't be made, with nothing else changed: it
/// failed. It isn't said to have met a change of somebody else's.
#[test]
fn a_save_that_changed_nothing_at_all_failed() {
    let (config, dir) = broker("nothing-at-all");
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    // With no record, it can't be moved to another heading.
    let (id, tags) = ("mem-older".parse().unwrap(), ["recall".parse().unwrap()]);
    let (scope, stays) = (MemoryScope::User, RetentionPolicy::Keep);
    store
        .write(&principal, &scope, &id, "An older note.", &tags, stays, 10)
        .unwrap();
    let (text, version) = now_reads(&config);
    let moved = text.replace("## Other", "## About your work");
    assert_ne!(moved, text);
    let never = |_: &str| false;
    let answer = save_checked(&config, &moved, &version, true, &never, &|| {}, &none);
    assert_eq!(answer, KeptResult::Failed);
    assert_eq!(now_reads(&config), (text, version));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The document has the memories that can be read, and saving an edit of it
/// leaves the one that can't be as it is. A bullet that names it is refused as
/// one that can't be read, not as one that isn't kept (#1571).
#[test]
fn a_damaged_memory_stops_no_document_and_no_save() {
    let (config, dir) = broker("beside-damaged");
    let (york, cat) = ("The owner lives in York.", "Pepper is the owner's cat.");
    kept(&config, york, MemoryKind::Owner, None, 20);
    kept(&config, cat, MemoryKind::Owner, None, 10);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let (both, unread) = listed(&store, &principal, 100).unwrap();
    assert!(both.len() == 2 && unread.is_empty());
    let (whole, _) = now_reads(&config);
    let (id, pepper) = both.iter().find(|(_, item)| item.content == cat).unwrap();
    crate::memory_sealed::damage(config.memory.place(), &pepper.id).unwrap();
    let (text, version) = now_reads(&config);
    assert!(text.contains(york) && !text.contains("Pepper"), "{text}");
    let never = |_: &str| false;
    let save = |text: &str| save_checked(&config, text, &version, true, &never, &|| {}, &none);
    // As an edit begun before is, kept in the app.
    let (bullet, reason) = refusal(save(&whole));
    assert_eq!(bullet, 1, "{whole}");
    assert!(reason.starts_with("it names a memory Hatchling can't read"));
    let saved = save(&text.replace("York", "Leeds"));
    assert!(
        matches!(
            &saved,
            KeptResult::Saved {
                changed: 1,
                forgotten: 0,
                ..
            }
        ),
        "{saved:?}"
    );
    let (now, unread) = listed(&store, &principal, 100).unwrap();
    let now: Vec<&str> = now.iter().map(|(_, item)| item.content.as_str()).collect();
    assert_eq!(now, ["The owner lives in Leeds."]);
    assert_eq!(unread, std::slice::from_ref(id));
    let _ = std::fs::remove_dir_all(&dir);
}
