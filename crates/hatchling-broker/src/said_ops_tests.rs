//! WO-081: the owner's page of their earlier messages: list, find, delete,
//! turn off. No message is in an assertion's output.

use super::*;
use crate::said::tests::Owner;

/// A page of the list: how many match, the numbers it holds, where the
/// next starts, and whether some couldn't be read.
type Page = (Option<u32>, Vec<u64>, Option<String>, bool);

fn page(owner: &Owner, find: Option<&str>, after: Option<&str>) -> Page {
    let op = SaidOp::List {
        find: find.map(str::to_owned),
        after: after.map(str::to_owned),
    };
    let SaidResult::Listed {
        count,
        messages,
        next,
        unread,
        ..
    } = handle(&owner.config, &owner.key, &op)
    else {
        unreachable!("not a list");
    };
    let ids = messages.iter().filter_map(|kept| number(&kept.id));
    (count, ids.collect(), next, unread)
}

/// The newest first, each as it was kept; the first page says how many
/// there are and since when.
#[test]
fn the_owner_lists_what_they_wrote_the_newest_first() {
    let owner = Owner::new("ops-list");
    owner.sends_at("a", "The car is a Fiat.", 100);
    owner.sends_at("b", "Anna wrote: the hall is free.", 200);
    let op = SaidOp::List {
        find: None,
        after: None,
    };
    let SaidResult::Listed {
        on,
        count,
        messages,
        next,
        since,
        full,
        unread,
    } = handle(&owner.config, &owner.key, &op)
    else {
        unreachable!("not a list");
    };
    assert!(on && next.is_none() && !full && !unread);
    assert_eq!((count, since), (Some(2), Some(100)));
    let [newest, oldest] = messages.as_slice() else {
        unreachable!("{} were listed", messages.len());
    };
    assert_eq!((newest.id.as_str(), newest.at), ("said/1", 200));
    assert_eq!((oldest.id.as_str(), oldest.at), ("said/0", 100));
    assert!(newest.pasted && !oldest.pasted && !newest.cut);
    assert_eq!(newest.chat_id, crate::api_ops::LOCAL_CHAT);
    assert!(oldest.text == "The car is a Fiat.", "it differs");
}

/// A long list comes in pages, each message once, found by every word they
/// typed, in any case; and each page fits an answer.
#[test]
fn a_long_list_comes_in_pages() {
    let owner = Owner::new("ops-pages");
    let filler = "word ".repeat(200);
    for each in 0..120 {
        let what = if each % 3 == 0 { "Garden" } else { "kitchen" };
        owner.sends(&each.to_string(), &format!("{what} note {each}: {filler}"));
    }
    for (find, expected) in [
        (None, 120),
        (Some("  "), 120),
        (Some("garden NOTE"), 40),
        (Some("note"), 120),
        (Some("garden kitchen"), 0),
    ] {
        let (count, mut ids, mut next, _) = page(&owner, find, None);
        assert_eq!(count, Some(expected), "{find:?}");
        let mut pages = 1;
        while let Some(after) = next {
            assert_eq!(
                Some(after.as_str()),
                ids.last().map(|id| format!("said/{id}")).as_deref()
            );
            let (count, more, then, unread) = page(&owner, find, Some(&after));
            assert!(count.is_none() && !unread && !more.is_empty());
            ids.extend(more);
            next = then;
            pages += 1;
            assert!(pages < 20, "it ends");
        }
        assert_eq!(u32::try_from(ids.len()).unwrap(), expected, "{find:?}");
        assert!(ids.windows(2).all(|two| matches!(two, [a, b] if a > b)));
        assert!(expected < 60 || pages > 2, "in pages");
    }
    let bad = SaidOp::List {
        find: None,
        after: Some(String::from("user/kept-1")),
    };
    assert!(
        handle(&owner.config, &owner.key, &bad) == SaidResult::Failed,
        "it differs"
    );
}

/// One deleted is gone, and only it; one there isn't is said not to be.
#[test]
fn the_owner_deletes_one_or_all() {
    let owner = Owner::new("ops-delete");
    owner.sends("a", "The car is a Fiat.");
    owner.sends("b", "The dentist is on Friday.");
    let forget = |id: &str| {
        let op = SaidOp::Forget { id: id.to_owned() };
        handle(&owner.config, &owner.key, &op)
    };
    assert!(forget("said/0") == SaidResult::Forgotten, "it differs");
    assert!(owner.has_kept(&["The dentist is on Friday."]));
    for gone in ["said/0", "said/7", "user/kept-1", ""] {
        assert!(forget(gone) == SaidResult::NotFound, "{gone}");
    }
    assert!(
        handle(&owner.config, &owner.key, &SaidOp::ForgetAll) == SaidResult::Forgotten,
        "it differs"
    );
    assert!(owner.kept().is_empty());
    owner.sends("c", "The car is a Fiat.");
    owner.plants("said-1", b"{");
    // Where it can't be told, it isn't said to be gone.
    assert!(forget("said/7") == SaidResult::Failed, "it differs");
    assert!(page(&owner, None, None).3);
    assert!(
        handle(&owner.config, &owner.key, &SaidOp::ForgetAll) == SaidResult::Forgotten,
        "it differs"
    );
    assert!(!page(&owner, None, None).3);
}

/// What couldn't be cleared of an earlier conversation as it ended is said
/// to be there, and deleting them all takes it with them, whether or not a
/// message is kept. What the open conversation holds stays.
#[test]
fn deleting_them_all_takes_what_an_earlier_conversation_left() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
    let owner = Owner::new("ops-left");
    let store = crate::conversation_store::ConversationStore::of(&owner.config, &owner.key);
    let mut talk = Conversation::default();
    let exchange = ChatExchange {
        user: String::from("Hello."),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::LEAST);
    let store = store.unwrap();
    assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
    let left = ["user-7", "user-7-1", "assistant-24", "record-3"];
    let there = |name: &str| owner.config.scheduler.conversation.join(name).exists();
    for sends in [false, true] {
        if sends {
            owner.sends("a", "The car is a Fiat.");
        }
        assert!(!page(&owner, None, None).3);
        for name in left {
            owner.plants(name, b"Words.");
            assert!(page(&owner, None, None).3, "{name}");
        }
        assert!(
            handle(&owner.config, &owner.key, &SaidOp::ForgetAll) == SaidResult::Forgotten,
            "it differs"
        );
        assert!(!page(&owner, None, None).3);
        assert!(left.iter().all(|name| !there(name)));
        assert!(store.resume().unwrap() == talk, "it differs");
    }
    // With an index that will never read, none of them is held.
    owner.sends("b", "The dentist is on Friday.");
    owner.plants("index", b"{");
    assert!(page(&owner, None, None).3);
    assert!(
        handle(&owner.config, &owner.key, &SaidOp::ForgetAll) == SaidResult::Forgotten,
        "it differs"
    );
    assert!(owner.kept().is_empty() && !there("user-0"));
}

/// What a set-aside stopped before its list was written left is said to be
/// there, and deleting them all takes it. One the list names isn't taken for
/// it.
#[test]
fn deleting_them_all_takes_what_the_list_of_those_set_aside_doesnt_name() {
    let owner = Owner::new("ops-unnamed");
    let store = sets_aside(&owner, &["Hello."]);
    let there = |name: &str| owner.config.scheduler.conversation.join(name).exists();
    assert!(there("aside-user-0"));
    assert!(!page(&owner, None, None).3, "the list names it");
    let left = ["aside-user-5", "aside-assistant-5", "aside-user-95-1"];
    for name in left {
        owner.plants(name, b"Words.");
        assert!(page(&owner, None, None).3, "{name}");
    }
    assert_eq!(store.for_loop().unwrap().len(), 1);
    let all = || handle(&owner.config, &owner.key, &SaidOp::ForgetAll);
    assert!(all() == SaidResult::Forgotten, "it differs");
    assert!(left.iter().all(|name| !there(name)) && !there("aside-user-0"));
    assert!(!page(&owner, None, None).3);
    // A list that never reads names none.
    owner.plants("aside", b"{");
    owner.plants("aside-user-7", b"Words.");
    assert!(page(&owner, None, None).3);
    assert!(all() == SaidResult::Forgotten, "it differs");
    assert!(!there("aside-user-7"));
}

/// One that won't go: the owner isn't told that it's done, all the rest
/// goes, and asked again once it can go, it does.
#[test]
fn what_wont_go_keeps_none_of_the_rest() {
    let owner = Owner::new("ops-stuck");
    let store = sets_aside(&owner, &["Hello.", "The hall is free."]);
    let at = |name: &str| owner.config.scheduler.conversation.join(name);
    owner.sends("a", "The car is a Fiat.");
    // A directory: it can't be removed as an entry is.
    std::fs::remove_file(at("aside-user-0")).unwrap();
    std::fs::create_dir(at("aside-user-0")).unwrap();
    let mut open = hatchling_core::conversation::Conversation::default();
    answers(&store, &mut open, "The dentist is on Friday.");
    assert_eq!(
        store.for_loop().unwrap().len(),
        2,
        "one set aside, one open"
    );
    let ops = [SaidOp::ForgetAll, SaidOp::Keep { on: false }];
    for op in &ops {
        owner.plants("user-7", b"Words.");
        owner.plants("held-words", br#"{"begun": true, "words": ["Words."]}"#);
        assert!(
            handle(&owner.config, &owner.key, op) == SaidResult::Failed,
            "it's said to be done"
        );
        for gone in ["user-7", "held-words", "aside-assistant-0", "aside-user-1"] {
            assert!(!at(gone).exists(), "{gone}");
        }
        assert!(owner.kept().is_empty());
        assert_eq!(store.for_loop().unwrap().len(), 0);
    }
    std::fs::remove_dir(at("aside-user-0")).unwrap();
    for op in &ops {
        assert!(
            handle(&owner.config, &owner.key, op) != SaidResult::Failed,
            "it's done"
        );
    }
}

/// An index that can't be read for now isn't one that's lost: what may be the
/// open conversation's stays, and the owner isn't told that it's done.
#[test]
fn an_index_that_cant_be_read_for_now_has_nothing_taken_for_left_behind() {
    let owner = Owner::new("ops-index");
    owner.sends("a", "The car is a Fiat.");
    owner.plants("user-0", b"Words.");
    let index = owner.config.scheduler.conversation.join("index");
    let _ = std::fs::remove_file(&index);
    std::fs::create_dir(&index).unwrap();
    let all = || handle(&owner.config, &owner.key, &SaidOp::ForgetAll);
    assert!(page(&owner, None, None).3, "it can't be told");
    assert!(all() == SaidResult::Failed, "it's said to be done");
    let there = || index.with_file_name("user-0").exists();
    assert!(there());
    // With none there, no conversation holds it.
    std::fs::remove_dir(&index).unwrap();
    assert!(all() == SaidResult::Forgotten, "it differs");
    assert!(!there());
}

/// The conversation store of `owner`, where an exchange with each of `said`
/// waits for the memory loop, set aside.
fn sets_aside<'a>(
    owner: &'a Owner,
    said: &[&str],
) -> crate::conversation_store::ConversationStore<'a> {
    let store = crate::conversation_store::ConversationStore::of(&owner.config, &owner.key);
    let store = store.unwrap();
    let mut talk = hatchling_core::conversation::Conversation::default();
    for user in said {
        answers(&store, &mut talk, user);
    }
    store.start_new(|| {}).unwrap();
    store
}

/// Keeps `user`, answered, as the next exchange of `talk`.
fn answers(
    store: &crate::conversation_store::ConversationStore<'_>,
    talk: &mut hatchling_core::conversation::Conversation,
    user: &str,
) {
    use hatchling_core::conversation::{Bounds, ChatExchange};
    let exchange = ChatExchange {
        user: String::from(user),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::LEAST);
    assert!(store.keep_if(|| true, talk, None, None, None).unwrap());
}

/// Of the messages an answer has room for beside the rest, the first ones:
/// never one after one left out.
#[test]
fn only_what_fits_an_answer_is_shown() {
    let owner = Owner::new("ops-fit");
    for (run, text) in [
        ("a", "The car is a Fiat."),
        ("b", "The dentist is on Friday, and so is the garage."),
        ("c", "Hi."),
    ] {
        owner.sends(run, text);
    }
    let messages = owner.kept();
    let bytes: Vec<usize> = messages
        .iter()
        .map(|message| sent_bytes(&shown(message)))
        .collect();
    let [first, second, third] = bytes.as_slice() else {
        unreachable!("three were kept");
    };
    for (room, fit) in [
        (0, 0),
        (first - 1, 0),
        (*first, 1),
        (first + second - 1, 1),
        (first + second + third, 3),
    ] {
        assert_eq!(that_fit(&messages, room).len(), fit, "{room}");
    }
}

/// Turned off, those there are go and no more come; on again, new ones do.
#[test]
fn turning_it_off_deletes_what_is_there() {
    let owner = Owner::new("ops-off");
    owner.sends("a", "The car is a Fiat.");
    let turn = |on| handle(&owner.config, &owner.key, &SaidOp::Keep { on });
    assert!(turn(false) == SaidResult::Kept { on: false }, "it differs");
    assert!(owner.kept().is_empty());
    owner.sends("b", "The dentist is on Friday.");
    assert!(owner.kept().is_empty());
    let op = SaidOp::List {
        find: None,
        after: None,
    };
    let listed = handle(&owner.config, &owner.key, &op);
    assert!(matches!(
        listed,
        SaidResult::Listed {
            on: false,
            count: Some(0),
            ..
        }
    ));
    assert!(turn(true) == SaidResult::Kept { on: true }, "it differs");
    owner.sends("c", "The hall is free.");
    assert!(owner.has_kept(&["The hall is free."]));
}

/// With no place they're kept, that's said.
#[test]
fn with_nowhere_to_keep_them_it_says_so() {
    let mut owner = Owner::new("ops-nowhere");
    owner.config.scheduler.conversation = std::path::PathBuf::new();
    for op in [
        SaidOp::List {
            find: None,
            after: None,
        },
        SaidOp::ForgetAll,
        SaidOp::Keep { on: false },
    ] {
        assert!(
            handle(&owner.config, &owner.key, &op) == SaidResult::Off,
            "it differs"
        );
    }
    assert!(
        crate::said::keeps(&owner.config.scheduler),
        "nothing was chosen"
    );
}
