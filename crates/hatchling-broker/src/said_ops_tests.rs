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
    answers_as(store, talk, user, None);
}

/// [`answers`], by the run `run`.
fn answers_as(
    store: &crate::conversation_store::ConversationStore<'_>,
    talk: &mut hatchling_core::conversation::Conversation,
    user: &str,
    run: Option<&str>,
) {
    use hatchling_core::conversation::{Bounds, ChatExchange};
    let exchange = ChatExchange {
        user: String::from(user),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::LEAST);
    assert!(store.keep_if(|| true, talk, run, None, None).unwrap());
}

/// What a schedule told them and couldn't be removed is there still, though
/// nothing names it: their page offers to delete everything, with none of their
/// messages left, and that takes it.
#[test]
fn deleting_them_all_takes_what_a_schedule_told_that_stayed() {
    use crate::conversation_store::unseen::{Said, ToldIn};
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let owner = Owner::new("ops-told");
    let store = crate::conversation_store::ConversationStore::of(&owner.config, &owner.key);
    let store = store.unwrap();
    let said = Said {
        at: hatchling_scheduler::Timestamp::now().to_string(),
        notice: false,
        run: None,
        text: String::from("The hall is free."),
        asked: None,
        from_outside: false,
        aside: false,
    };
    let number = store.hold_unseen(&said).unwrap();
    store.seen(&[number]).unwrap();
    let is_there = || {
        let files = std::fs::read_dir(&owner.config.scheduler.conversation).unwrap();
        let mut names = files.map(|file| file.unwrap().file_name());
        names.any(|name| name.to_string_lossy().contains("told-at-"))
    };
    let is_shown = || page(&owner, None, None).3;
    assert!(is_there() && !is_shown());
    // Past what's removed as the list is written.
    let past = crate::conversation_store::PARTS - 1;
    fail_from(Step::Remove, past, usize::MAX);
    let forgot = store.forget_told(ToldIn::Every, |_| true);
    assert!(fail_no_more() && forgot.is_err());
    assert!(is_there() && is_shown(), "nobody hears that it's there yet");
    assert!(deletes_all(&owner));
    assert!(!is_there() && !is_shown());
}

/// Whichever step of deleting them all fails, once, for a moment or from
/// then on, and whatever is answered: no later run learns from what was
/// there, what a search looks through has none of it, the owner is shown that
/// some may be left for as long as any is, and asked again it's done. What
/// they say after is read, and kept.
#[test]
fn whichever_step_of_deleting_them_all_fails_nothing_is_learned_from_them() {
    use hatchling_vault::fault::Step;
    nothing_is_learned_when(&[
        (Step::TempWrite, 1, 4),
        (Step::DirSync, 1, 4),
        (Step::Remove, 1, 8),
    ]);
}

/// Nor when something can't be read.
#[test]
fn whichever_read_of_deleting_them_all_fails_nothing_is_learned_from_them() {
    use hatchling_vault::fault::Step;
    nothing_is_learned_when(&[(Step::Read, 1, 2), (Step::Read, 3, 4)]);
}

/// Nor when nothing can from then on.
#[test]
fn whichever_read_of_deleting_them_all_is_the_last_nothing_is_learned_from_them() {
    use hatchling_vault::fault::Step;
    nothing_is_learned_when(&[(Step::Read, usize::MAX, 8)]);
}

/// Holds deleting them all to what
/// [`whichever_step_of_deleting_them_all_fails_nothing_is_learned_from_them`]
/// says, each step of `cases` failing in turn, that many times: it isn't done
/// at least so often.
fn nothing_is_learned_when(cases: &[(hatchling_vault::fault::Step, usize, usize)]) {
    use hatchling_vault::fault::{fail_from, fail_no_more};
    for &(step, times, least) in cases {
        let (mut nth, mut failed) = (0, 0);
        loop {
            let at = format!("{step:?} {nth} {times}");
            let owner = Owner::new(&format!("ops-step-{step:?}-{nth}-{times}"));
            let (store, mut open) = has_all(&owner);
            fail_from(step, nth, times);
            let is_done = deletes_all(&owner);
            if !fail_no_more() {
                assert!(is_done, "{at}: nothing failed");
                break;
            }
            nth += 1;
            failed += usize::from(!is_done);
            learns_nothing(&owner, &store, &at);
            let some_left = !left_of_all(&owner).is_empty();
            assert!(!(is_done && some_left), "{at}: it's said to be done");
            let (count, _, _, may_be_left) = page(&owner, None, None);
            assert!(may_be_left || !some_left, "{at}: it isn't shown");
            assert!(!is_done || (count == Some(0) && !may_be_left), "{at}");
            // The run at work ends, and the owner goes on.
            answers_as(&store, &mut open, "The hall is free.", Some(AT_WORK));
            learns_nothing(&owner, &store, &at);
            answers(&store, &mut open, "My aunt is called Vera.");
            owner.sends("later", "My aunt is called Vera.");
            let after = (store.for_loop().unwrap().len(), given_to_runs(&owner));
            assert_eq!(after, (1, 1), "{at}: what came after, and only that");
            assert!(deletes_all(&owner), "{at}: asked again, it's done");
            learns_nothing(&owner, &store, &at);
            assert!(left_of_all(&owner).is_empty(), "{at}");
            assert!(!page(&owner, None, None).3, "{at}");
        }
        assert!(failed >= least, "{step:?} {times}: {failed}");
    }
}

/// Nor when the open conversation's index is lost: how far the deletion
/// reaches is told by what's set aside, and is never taken for nothing.
#[test]
fn deleting_them_all_beside_a_lost_index_reaches_what_is_set_aside() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let mut failed = 0;
    for nth in 0.. {
        let owner = Owner::new(&format!("ops-no-index-{nth}"));
        let (store, _open) = has_all(&owner);
        std::fs::remove_file(owner.config.scheduler.conversation.join("index")).unwrap();
        assert_eq!(store.for_loop().unwrap().len(), 2);
        fail_from(Step::Read, nth, usize::MAX);
        let is_done = deletes_all(&owner);
        if !fail_no_more() {
            assert!(is_done);
            break;
        }
        failed += usize::from(!is_done);
        learns_nothing(&owner, &store, &format!("{nth}"));
    }
    assert!(failed > 0);
}

/// When it can't be noted that all are to go, none goes: they're all still
/// listed, and the owner isn't told that it's done.
#[test]
fn deleting_them_all_that_cant_be_noted_deletes_none() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    // That all are to go is tried twice; then what the open conversation holds.
    for (nth, times) in [(0, 2), (0, 3), (1, 1)] {
        let owner = Owner::new(&format!("ops-unnoted-{nth}-{times}"));
        let _store = has_all(&owner);
        let before = left_of_all(&owner);
        fail_from(Step::TempWrite, nth, times);
        assert!(!deletes_all(&owner), "it's said to be done");
        assert!(fail_no_more());
        assert!(left_of_all(&owner) == before, "{nth} {times}: some went");
        assert_eq!(page(&owner, None, None).0, Some(1));
        assert!(deletes_all(&owner), "asked again, it's done");
    }
    let owner = Owner::new("ops-noted-again");
    let _store = has_all(&owner);
    fail_from(Step::TempWrite, 0, 1);
    assert!(deletes_all(&owner), "tried again, it's noted");
    assert!(fail_no_more());
}

/// What says how far it reaches is damaged: all there is counts as deleted,
/// until it's asked again.
#[test]
fn a_damaged_note_of_deleting_them_all_covers_all_there_is() {
    for damaged in [b"{".as_slice(), br#"{"exchanges":0,"messages":0,"x":1}"#] {
        let owner = Owner::new(&format!("ops-damaged-{}", damaged.len()));
        let (store, _open) = has_all(&owner);
        owner.plants("said-going", damaged);
        learns_nothing(&owner, &store, "damaged");
        assert!(page(&owner, None, None).3, "it isn't shown");
        assert!(deletes_all(&owner));
        assert!(!page(&owner, None, None).3);
    }
}

/// A deletion of all that can't say how far it reaches, or whose note is
/// damaged, never hides what the owner says after: the first that's kept then
/// gives it its end, whichever that is, and past a restart. What was there
/// stays unread, and the owner is still shown that some may be left.
#[test]
fn a_deletion_without_an_end_hides_nothing_said_after_it() {
    for (which, note) in [b"{}".as_slice(), b"{"].into_iter().enumerate() {
        for first in ["message", "exchange", "conversation"] {
            let owner = Owner::new(&format!("ops-endless-{which}-{first}"));
            let store = sets_aside(&owner, &["The hall is free."]);
            let mut open = hatchling_core::conversation::Conversation::default();
            owner.sends("a", "The dentist is on Friday.");
            answers(&store, &mut open, "The dentist is on Friday.");
            owner.plants("said-going", note);
            learns_nothing(&owner, &store, first);
            let mut after = (1, 1);
            match first {
                "message" => {
                    owner.sends("b", "My aunt is called Vera.");
                    assert_eq!(given_to_runs(&owner), 1, "{which}: a message");
                    after.0 = 0;
                }
                "exchange" => {
                    answers(&store, &mut open, "My aunt is called Vera.");
                    assert_eq!(store.for_loop().unwrap().len(), 1, "{which}: an exchange");
                    after.1 = 0;
                }
                _ => {
                    store.start_new(|| {}).unwrap();
                    learns_nothing(&owner, &store, first);
                    open = hatchling_core::conversation::Conversation::default();
                    after = (0, 0);
                }
            }
            // The broker starts again.
            store.hold_interrupted(0, |_| {}).unwrap();
            let there = || (store.for_loop().unwrap().len(), given_to_runs(&owner));
            assert_eq!(there(), after, "{which} {first}: it's hidden again");
            owner.sends("c", "The car is a Fiat.");
            answers(&store, &mut open, "The car is a Fiat.");
            assert_eq!(there(), (after.0 + 1, after.1 + 1), "{which} {first}");
            assert!(page(&owner, None, None).3, "it isn't shown any more");
            assert!(deletes_all(&owner));
            learns_nothing(&owner, &store, first);
            assert!(!page(&owner, None, None).3);
        }
    }
}

/// A page that never reads is among what all covers, and what the owner says
/// next, on a page after it, isn't.
#[test]
fn a_deletion_without_an_end_beside_a_damaged_page_hides_nothing_after() {
    let owner = Owner::new("ops-endless-page");
    let store = sets_aside(&owner, &[]);
    owner.sends("a", "The dentist is on Friday.");
    owner.plants("said-0", b"{");
    owner.plants("said-going", b"{}");
    // An exchange first, which can't tell where the messages end.
    let mut open = hatchling_core::conversation::Conversation::default();
    answers(&store, &mut open, "The car is a Fiat.");
    owner.sends("b", "My aunt is called Vera.");
    owner.sends("c", "The hall is free.");
    let there = (store.for_loop().unwrap().len(), given_to_runs(&owner));
    assert_eq!(there, (1, 2));
}

/// While the last page can't be read, for a reason that may pass, nothing
/// says where the messages end. So no end is noted then: with the next page
/// not to be written either, what comes once both can be goes on the page
/// there was, below any end past it, and is found all the same.
#[test]
fn a_deletion_without_an_end_waits_for_the_last_page() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let mut unkept = 0;
    // The read of that page alone, and with those after it: `times` in a row.
    let (mut nth, mut times) = (0, 1);
    loop {
        let owner = Owner::new(&format!("ops-endless-wait-{times}-{nth}"));
        owner.sends("a", "The dentist is on Friday.");
        owner.plants("said-going", b"{}");
        // A folder in its place: the next page can't be written.
        let next = owner.config.scheduler.conversation.join("said-1");
        std::fs::create_dir(&next).unwrap();
        fail_from(Step::Read, nth, times);
        owner.sends("b", "My aunt is called Vera.");
        let failed = fail_no_more();
        std::fs::remove_dir(&next).unwrap();
        let kept = owner.kept().len();
        assert_eq!(given_to_runs(&owner), kept - 1, "{nth}: the first is given");
        if kept == 1 {
            unkept += 1;
            let told = owner.told();
            assert_eq!(told.last().map(String::as_str), Some(crate::said::UNKEPT));
        }
        owner.sends("c", "The hall is free.");
        let there = (owner.kept().len(), given_to_runs(&owner));
        assert_eq!(there, (kept + 1, kept), "{nth}: what comes after is hidden");
        (nth, times) = match (failed, times) {
            (true, _) => (nth + 1, times),
            (false, 1) => (0, 3),
            (false, _) => break,
        };
    }
    assert!(unkept > 2, "{unkept}");
}

/// While its end can't be written, what comes isn't kept as if it were there:
/// nobody is told of words that a later look would take for deleted ones.
#[test]
fn what_would_be_covered_too_isnt_kept() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let owner = Owner::new("ops-endless-unwritten");
    let store = sets_aside(&owner, &[]);
    owner.sends("a", "The dentist is on Friday.");
    owner.plants("said-going", b"{}");
    fail_from(Step::TempWrite, 0, 2);
    owner.sends("b", "My aunt is called Vera.");
    assert!(fail_no_more());
    assert_eq!(owner.kept().len(), 1);
    fail_from(Step::TempWrite, 0, 1);
    owner.sends("b", "My aunt is called Vera.");
    assert!(fail_no_more(), "tried again, it's written");
    assert_eq!((owner.kept().len(), given_to_runs(&owner)), (2, 1));
    let mut open = hatchling_core::conversation::Conversation::default();
    answers(&store, &mut open, "My aunt is called Vera.");
    assert_eq!(store.for_loop().unwrap().len(), 1);
}

/// A run whose note was never written, or lacks what it was given since, is
/// known to be at work all the same: when all is deleted, or that message,
/// its exchange is never read. The one after it is, and so is the first when
/// the run makes none.
#[test]
fn a_run_without_a_note_is_known_to_be_at_work() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let text = "The dentist is on Friday.";
    for all in [true, false] {
        for unwritten in ["note", "more"] {
            for makes_one in [true, false] {
                let at = format!("{all}-{unwritten}-{makes_one}");
                let owner = Owner::new(&format!("ops-unnoted-run-{at}"));
                let store = sets_aside(&owner, &[]);
                let first = if unwritten == "note" { text } else { "Hello." };
                let note = crate::in_flight::Note::new(AT_WORK, first, 100);
                let begins = || store.begin_in_flight(&note, || false);
                if unwritten == "note" {
                    fail_nth(Step::TempWrite, 0);
                    assert!(begins().is_err());
                } else {
                    begins().unwrap();
                    fail_nth(Step::TempWrite, 0);
                    let more = [String::from(text)];
                    let given = store.update_in_flight(AT_WORK, |note| note.give(&more));
                    assert!(given.is_err());
                }
                assert!(fail_no_more());
                owner.sends("a", text);
                assert_eq!(page(&owner, None, None).1, [0], "{at}");
                let op = if all {
                    SaidOp::ForgetAll
                } else {
                    SaidOp::Forget {
                        id: String::from("said/0"),
                    }
                };
                let done = handle(&owner.config, &owner.key, &op);
                assert!(done == SaidResult::Forgotten, "{at}: it isn't deleted");
                let mut open = hatchling_core::conversation::Conversation::default();
                if makes_one {
                    answers_as(&store, &mut open, text, Some(AT_WORK));
                }
                store.end_in_flight(AT_WORK).unwrap();
                learns_nothing(&owner, &store, &at);
                answers(&store, &mut open, "My aunt is called Vera.");
                assert_eq!(store.for_loop().unwrap().len(), 1, "{at}: what came after");
            }
        }
    }
}

/// A deletion of all that isn't done, beside a run that then makes no
/// exchange: what the owner says next takes no covered number, nor does what
/// a run answers that began since.
#[test]
fn an_unfinished_deletion_covers_no_exchange_a_run_never_made() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let owner = Owner::new("ops-none-made");
    let (store, mut open) = has_all(&owner);
    fail_from(Step::Remove, 0, usize::MAX);
    assert!(!deletes_all(&owner));
    assert!(fail_no_more());
    store.end_in_flight(AT_WORK).unwrap();
    learns_nothing(&owner, &store, "unfinished");
    answers(&store, &mut open, "My aunt is called Vera.");
    assert_eq!(store.for_loop().unwrap().len(), 1, "it's lost");
    let run = "run-ffffffffffffffffffffffffffffffff";
    let note = crate::in_flight::Note::new(run, "The hall is free.", 200);
    store.begin_in_flight(&note, || false).unwrap();
    answers_as(&store, &mut open, "The hall is free.", Some(run));
    assert_eq!(store.for_loop().unwrap().len(), 2, "the run's is lost");
    assert!(deletes_all(&owner));
}

/// Where nothing of the owner's messages was ever noted, deleting them all
/// closes what the open conversation holds, and what says so can't be lost
/// unseen.
#[test]
fn deleting_them_all_notes_what_is_open_where_nothing_was_noted_before() {
    let owner = Owner::new("ops-first-noted");
    let store = crate::conversation_store::ConversationStore::of(&owner.config, &owner.key);
    let store = store.unwrap();
    let mut open = hatchling_core::conversation::Conversation::default();
    answers(&store, &mut open, "The dentist is on Friday.");
    let entries = || {
        let there = std::fs::read_dir(&owner.config.scheduler.conversation).unwrap();
        let names = there.filter_map(|entry| entry.unwrap().file_name().into_string().ok());
        names.filter(|name| name.starts_with("said-")).count()
    };
    assert_eq!((entries(), store.for_loop().unwrap().len()), (0, 1));
    assert!(deletes_all(&owner));
    learns_nothing(&owner, &store, "noted");
    let noted = owner.config.scheduler.conversation.join("said-open");
    std::fs::remove_file(noted).unwrap();
    learns_nothing(&owner, &store, "lost");
}

/// Deleted while there's nothing to delete, or only what an earlier
/// conversation left, which won't go: what's said next is read for memory.
#[test]
fn deleting_them_all_where_none_were_kept_closes_nothing_after() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let mut failed = 0;
    for nth in 0.. {
        let owner = Owner::new(&format!("ops-none-{nth}"));
        let store = sets_aside(&owner, &[]);
        if nth > 0 {
            owner.plants("user-7", b"Words.");
            fail_nth(Step::Remove, nth - 1);
        }
        let off = handle(&owner.config, &owner.key, &SaidOp::Keep { on: false });
        let fired = fail_no_more();
        let is_done = off == SaidResult::Kept { on: false };
        assert!(is_done || fired, "{nth}: nothing failed");
        assert_eq!(page(&owner, None, None).3, !is_done, "{nth}");
        let mut open = hatchling_core::conversation::Conversation::default();
        answers(&store, &mut open, "My aunt is called Vera.");
        assert_eq!(store.for_loop().unwrap().len(), 1, "{nth}");
        failed += usize::from(!is_done);
        if nth > 0 && !fired {
            break;
        }
    }
    assert!(failed > 0);
}

/// One message is deleted while what the run at work was given can't be read:
/// it isn't done, the message is still listed, and its exchange in the open
/// conversation is passed over all the same.
#[test]
fn a_deletion_that_cant_read_what_a_run_was_given_notes_the_rest() {
    let owner = Owner::new("ops-one-unread");
    let (store, _open) = has_all(&owner);
    // A folder in its place: it's there, and can't be read.
    let note = owner.config.scheduler.conversation.join("in-flight");
    std::fs::remove_file(&note).unwrap();
    std::fs::create_dir(&note).unwrap();
    let says = |said: &str| said.contains("dentist");
    let gone = Said::of(&owner.config, &owner.key)
        .unwrap()
        .forget_what_says(|message| says(&message.text), says, &|_| true);
    assert!(gone.is_err(), "it's said to be done");
    assert_eq!(owner.kept().len(), 1, "it's still listed");
    let still = store.for_loop().unwrap();
    assert_eq!(still.len(), 2);
    let holds = still.iter().any(|(_, read)| says(&read.exchange.user));
    assert!(!holds, "it's read");
}

/// Said twice, one of them set aside, which won't go: neither is read, then
/// or in a later conversation, though it isn't done and the message is still
/// listed. Asked again, it goes.
#[test]
fn a_deletion_beside_one_set_aside_that_wont_go_notes_the_rest() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let mut failed = 0;
    for nth in 0.. {
        let owner = Owner::new(&format!("ops-one-aside-{nth}"));
        let store = sets_aside(&owner, &["The hall is free.", "The car is a Fiat."]);
        let mut open = hatchling_core::conversation::Conversation::default();
        answers(&store, &mut open, "The hall is free.");
        // Two are set aside, and the third is the open conversation's. What
        // the second one says doesn't read, so it may be it.
        owner.plants("aside-user-1", &[0xff]);
        let read = || -> Vec<u64> {
            let all = store.for_loop().unwrap();
            all.into_iter().map(|(number, _)| number).collect()
        };
        assert_eq!(read(), [0, 2]);
        owner.sends("a", "The hall is free.");
        let deletes = || {
            let said = Said::of(&owner.config, &owner.key).unwrap();
            said.forget(|message| message.text.contains("hall")).is_ok()
        };
        fail_nth(Step::Remove, nth);
        let is_done = deletes();
        if !fail_no_more() {
            assert!(is_done);
            break;
        }
        failed += usize::from(!is_done);
        assert!(read().is_empty(), "{nth}: it's read");
        assert_eq!(owner.kept().len(), usize::from(!is_done), "{nth}");
        for number in 0..3 {
            let counts = store.loop_still_has(&[number], |_, _| true).unwrap();
            assert!(!counts, "{nth}: a reading of {number} counts");
        }
        assert!(deletes(), "{nth}: asked again, it's done");
        assert!(owner.kept().is_empty(), "{nth}");
        assert_eq!(
            left_of_all(&owner),
            ["said-0"],
            "{nth}: its words are there"
        );
        store.start_new(|| {}).unwrap();
        assert!(
            read().is_empty(),
            "{nth}: it's read once the conversation ends"
        );
    }
    assert!(failed > 0);
}

/// Stopped before any of the changes deleting them all makes, as when
/// Hatchling is killed there, and started again: once it's noted that they go,
/// no night and no search is given any of what was there, the page says that
/// some may be left, and asked again it's done. Stopped before that, nothing
/// went and nothing is said to have.
#[test]
fn a_stop_at_each_step_of_deleting_them_all_teaches_nothing() {
    use crate::conversation_store::{ConversationStore, Resumed};
    use hatchling_core::conversation::Conversation;
    use hatchling_vault::fault::{fail_no_more, stop_at};
    let (mut before, mut after) = (0, 0);
    for nth in 0.. {
        let mut owner = Owner::new(&format!("ops-stop-{nth}"));
        drop(has_all(&owner));
        let was = left_of_all(&owner);
        stop_at(nth);
        let is_done = deletes_all(&owner);
        if !fail_no_more() {
            assert!(is_done, "{nth}: nothing stopped it");
            break;
        }
        assert!(!is_done, "{nth}: it's said to be done");
        // Started again: nothing of it is in memory alone.
        owner.hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
        let mut open = match store.resume_or_start_new() {
            Resumed::Kept(open) => open,
            Resumed::Unreadable => Conversation::default(),
        };
        store.hold_interrupted(200, |_| {}).unwrap();
        let noted = owner.config.scheduler.conversation.join("said-going");
        if !noted.exists() {
            before += 1;
            assert_eq!(left_of_all(&owner), was, "{nth}: some went");
            continue;
        }
        after += 1;
        let at = format!("stopped at {nth}");
        learns_nothing(&owner, &store, &at);
        assert!(page(&owner, None, None).3, "{at}: it isn't shown");
        answers(&store, &mut open, "My aunt is called Vera.");
        owner.sends("later", "My aunt is called Vera.");
        let since = (store.for_loop().unwrap().len(), given_to_runs(&owner));
        assert_eq!(since, (1, 1), "{at}: what came after, and only that");
        assert!(deletes_all(&owner), "{at}: asked again, it's done");
        learns_nothing(&owner, &store, &at);
        assert!(left_of_all(&owner).is_empty(), "{at}");
        assert!(!page(&owner, None, None).3, "{at}");
    }
    assert!(before > 0 && after > 10, "{before} {after}");
}

/// Whichever step of deleting them all fails, no log line has a word of what
/// was to go, and the log says that it failed.
#[test]
fn no_word_is_logged_when_deleting_them_all_fails() {
    use hatchling_vault::fault::Step;
    no_word_is_logged_when(&[
        (Step::TempWrite, 1),
        (Step::TempWrite, usize::MAX),
        (Step::Remove, 1),
    ]);
}

/// Nor whichever read of it.
#[test]
fn no_word_is_logged_when_a_read_of_deleting_them_all_fails() {
    use hatchling_vault::fault::Step;
    no_word_is_logged_when(&[(Step::Read, 3), (Step::Read, usize::MAX)]);
}

/// Deletes them all, each step of `cases` failing in turn, that many times:
/// no line of the log has a word of them.
fn no_word_is_logged_when(cases: &[(hatchling_vault::fault::Step, usize)]) {
    use hatchling_vault::fault::{fail_from, fail_no_more};
    let mut lines = 0;
    for &(step, times) in cases {
        for nth in 0.. {
            let owner = Owner::new(&format!("ops-logged-{step:?}-{nth}-{times}"));
            let (store, _open) = has_all(&owner);
            let mut failed = false;
            let logged = crate::test_log::captured(|| {
                fail_from(step, nth, times);
                deletes_all(&owner);
                failed = fail_no_more();
                let _ = page(&owner, None, None);
                let _ = store.for_loop();
            });
            if !failed {
                break;
            }
            lines += logged.lines().count();
            for word in ["dentist", "Friday", "Hello", "hall", "Words"] {
                assert!(!logged.contains(word), "{step:?} {nth}: a word was logged");
            }
        }
    }
    assert!(lines > 0, "it says that it failed");
}

/// The run [`has_all`] leaves at work.
const AT_WORK: &str = "run-0123456789abcdef0123456789abcdef";

/// An `owner` with something of each kind that deleting them all takes: a
/// message, two exchanges set aside, one of the open conversation and one a
/// run at work will make, words held, and what an earlier conversation left.
/// The store, and the open conversation.
fn has_all(
    owner: &Owner,
) -> (
    crate::conversation_store::ConversationStore<'_>,
    hatchling_core::conversation::Conversation,
) {
    let store = sets_aside(owner, &["Hello.", "The hall is free."]);
    let mut open = hatchling_core::conversation::Conversation::default();
    owner.sends("a", "The dentist is on Friday.");
    answers(&store, &mut open, "The dentist is on Friday.");
    let note = crate::in_flight::Note::new(AT_WORK, "The hall is free.", 100);
    store.begin_in_flight(&note, || false).unwrap();
    owner.plants("user-7", b"Words.");
    owner.plants("held-words", br#"{"begun": true, "words": ["Words."]}"#);
    assert_eq!(store.for_loop().unwrap().len(), 3);
    (store, open)
}

/// Whether the owner, deleting them all, is told that it's done.
fn deletes_all(owner: &Owner) -> bool {
    handle(&owner.config, &owner.key, &SaidOp::ForgetAll) == SaidResult::Forgotten
}

/// The entries there are that deleting them all takes.
fn left_of_all(owner: &Owner) -> Vec<String> {
    let there = std::fs::read_dir(&owner.config.scheduler.conversation).unwrap();
    let mut left: Vec<String> = there
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| {
            let page = name.strip_prefix("said-");
            page.is_some_and(|page| page.parse::<u64>().is_ok())
                || name.starts_with("aside-")
                || ["user-7", "held-words"].contains(&name.as_str())
        })
        .collect();
    left.sort();
    left
}

/// How many messages a run's search looks through.
fn given_to_runs(owner: &Owner) -> usize {
    let store = Said::of(&owner.config, &owner.key).unwrap();
    let kept = store.read().unwrap().messages;
    store.still_wanted(kept).unwrap().len()
}

/// Neither the memory loop nor a search is given anything there is.
fn learns_nothing(
    owner: &Owner,
    store: &crate::conversation_store::ConversationStore<'_>,
    at: &str,
) {
    assert_eq!(store.for_loop().unwrap().len(), 0, "{at}: it's read");
    assert_eq!(given_to_runs(owner), 0, "{at}: it's found");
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

/// A page after the first, of what's found by words, looks as far back as
/// it takes to fill it: what has none of them on the way ends nothing. A
/// page after the first of the whole list reads no more than it gives.
#[test]
fn a_later_page_reads_as_far_as_it_has_to() {
    let owner = Owner::new("ops-later-pages");
    let filler = "word ".repeat(500);
    for each in 0..90 {
        let what = if each % 2 == 0 { "Garden" } else { "kitchen" };
        owner.sends(&each.to_string(), &format!("{what} note {each}: {filler}"));
    }
    let (count, mut ids, mut next, _) = page(&owner, Some("garden"), None);
    assert_eq!(count, Some(45));
    let mut pages = 1;
    while let Some(after) = next {
        let (_, more, then, _) = page(&owner, Some("garden"), Some(&after));
        ids.extend(more);
        next = then;
        pages += 1;
        assert!(pages < 20, "it ends");
    }
    assert!(pages > 2, "in pages");
    assert_eq!(ids.len(), 45, "each is found");
    // One of the oldest can't be read: only a page that looks there says so.
    owner.plants("said-0", b"{");
    let (_, _, after, unread) = page(&owner, None, None);
    assert!(unread, "the first page counts them all");
    let after = after.unwrap();
    let (_, second, _, unread) = page(&owner, None, Some(&after));
    assert!(
        !second.is_empty() && !unread,
        "the second doesn't look there"
    );
    let (_, _, _, unread) = page(&owner, Some("garden"), Some(&after));
    assert!(unread, "what's looked for by words may be there");
}

/// A page is filled to its last byte.
#[test]
fn what_fills_a_page_to_the_byte_is_all_in_it() {
    for (over, listed) in [(0, vec![1024, 0]), (1, vec![1024])] {
        let owner = Owner::new(&format!("ops-to-the-byte-{over}"));
        let store = Said::of(&owner.config, &owner.key).unwrap();
        let of = |id, text: String| Message {
            spoken: false,
            id,
            at: 1_000,
            conversation: 0,
            chat: String::new(),
            to: String::new(),
            apart: false,
            marked: false,
            cut: None,
            text,
        };
        let one = "a".repeat(24_000);
        let had = sent_bytes(&shown(&of(0, one.clone())));
        let around = sent_bytes(&shown(&of(1024, String::new())));
        let other = "b".repeat(PAGE_BYTES - had - around + over);
        for text in [one, other] {
            let new = crate::conversation_store::said::New {
                spoken: false,
                chat: "",
                at: 1_000,
                to: None,
                apart: false,
                marked: false,
                cut: None,
                text: &text,
            };
            store.keep(&new, || true, || 0).unwrap().unwrap();
        }
        let (count, ids, next, _) = page(&owner, None, None);
        assert_eq!((count, ids), (Some(2), listed), "{over}");
        assert_eq!(next.is_some(), over > 0);
    }
}
