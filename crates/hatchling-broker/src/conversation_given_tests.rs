use hatchling_core::conversation::{Bounds, ChatExchange};
use hatchling_core::run_record::RunRecord;
use hatchling_vault::StoreKeys;
use hatchling_vault::fault::{self, Step, fail_next};

use super::super::side::SideChats;
use super::super::tests::kept_running as kept;
use super::*;
use crate::in_flight::Note;

/// Two exchanges, and two messages of the owner's before them.
const SMALL: Bounds = Bounds {
    exchanges: 2,
    earlier: 2,
    ..Bounds::LEAST
};

fn exchange(user: &str) -> ChatExchange {
    ChatExchange {
        user: user.to_owned(),
        assistant: format!("to {user}"),
    }
}

/// What the owner said of `kept`, earlier and whole, and nothing twice.
fn said(kept: &Conversation) -> Vec<String> {
    let whole = kept.exchanges.iter().map(|exchange| exchange.user.clone());
    kept.earlier.iter().cloned().chain(whole).collect()
}

/// A side chat's own store.
fn side<'k>(config: &'k crate::Config, keys: &'k StoreKeys) -> ConversationStore<'k> {
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let id = SideChats::at_start(config, keys, &hub)
        .open("a")
        .unwrap()
        .id;
    let main = ConversationStore::of(config, keys).unwrap();
    main.in_chat(Some(id))
}

/// Keeps one more exchange in `store`, as a run kept `apart` or not does.
fn keeps(store: &ConversationStore<'_>, talk: &mut Conversation, user: &str, apart: bool) {
    store.note_given(|| true, apart, user).unwrap();
    talk.push(exchange(user), &SMALL);
    let kept = store.keep_if(|| true, talk, None, None, None);
    assert!(kept.unwrap());
}

/// Of a conversation, whatever no longer fits it whole or at all, what's given
/// is what was said since it was cut, and all of that which is still there: for
/// each number of exchanges before and since, and each of those since without
/// words of the owner's.
#[test]
fn what_is_given_is_what_was_said_since() {
    for before in 0..5_u32 {
        for since in 0..6_u32 {
            for blank in 0..2_u32.pow(since) {
                let (mut kept, mut alone) = (Conversation::default(), Conversation::default());
                for each in 0..before {
                    kept.push(exchange(&format!("old {each}")), &SMALL);
                }
                let mut fresh = Fresh::default();
                for each in 0..since {
                    let says = blank & (1 << each) == 0;
                    let user = if says {
                        format!("new {each}")
                    } else {
                        String::new()
                    };
                    fresh = fresh.and(&user);
                    kept.push(exchange(&user), &SMALL);
                    alone.push(exchange(&user), &SMALL);
                }
                let given = fresh.of(kept.clone());
                assert!(!said(&given).iter().any(|text| text.starts_with("old")));
                assert_eq!(given, alone, "{before} {since} {blank:b}");
                // Held to less, it's still that alone.
                let less = Bounds {
                    exchanges: 1,
                    ..SMALL
                };
                let given = fresh.of(kept.within(&less));
                assert_eq!(given, alone.within(&less), "{before} {since} {blank:b}");
            }
        }
    }
}

/// The one that gives less, whichever is asked of which.
#[test]
fn the_least_of_two_is_the_one_that_gives_less() {
    let one = Fresh::default().and("a");
    let two = one.and("");
    assert_eq!((one.least(two), two.least(one)), (one, one));
    assert_eq!(two.least(two), two);
    // Of two with as many exchanges, the one that's asked.
    let blank = Fresh::default().and("");
    assert_eq!((one.least(blank), blank.least(one)), (one, blank));
}

/// A chat that always shared is given whole. What a run kept apart answered
/// is given to none that shares, nor what was there as it started afresh, and
/// what's said since is. The index says nothing of it, so an older version
/// opens the chat as it was.
#[test]
fn a_run_that_shares_is_given_what_was_said_since_it_does() {
    let (config, _scratch, keys) = kept("given-since");
    let store = side(&config, &keys);
    let mut talk = Conversation::default();
    let given = |talk: &Conversation| said(&store.given().of(talk.clone()));
    keeps(&store, &mut talk, "one", false);
    keeps(&store, &mut talk, "two", false);
    keeps(&store, &mut talk, "three", false);
    assert_eq!(given(&talk), ["one", "two", "three"]);
    // Its chat was made separate meanwhile, and the exchange is past it.
    keeps(&store, &mut talk, "four", true);
    assert_eq!(given(&talk), [""; 0]);
    keeps(&store, &mut talk, "five", false);
    assert_eq!(given(&talk), ["five"]);
    let index = || {
        let vault = store.vault().unwrap();
        serde_json::to_vec(&ConversationStore::index_or_new(&vault).unwrap()).unwrap()
    };
    let before = index();
    assert_eq!(store.start_afresh(), Ok(true), "something was said");
    assert_eq!(given(&talk), [""; 0]);
    assert_eq!(index(), before);
    keeps(&store, &mut talk, "six", false);
    assert_eq!(given(&talk), ["six"]);
    assert_eq!(
        said(&store.resume().unwrap()),
        ["three", "four", "five", "six"]
    );
}

/// With nothing that says from where on, or nothing that can be read, no run
/// that shares is given what's there, and what's said after is. An exchange of
/// another conversation notes nothing, and one that can't be noted says so.
#[test]
fn with_nothing_to_say_it_none_of_whats_there_is_given() {
    let (config, _scratch, keys) = kept("given-unknown");
    let store = side(&config, &keys);
    let mut talk = Conversation::default();
    let given = |talk: &Conversation| said(&store.given().of(talk.clone()));
    let write = |bytes: &[u8]| {
        let vault = store.vault().unwrap();
        ConversationStore::write(&vault, GIVEN, bytes.to_vec()).unwrap();
    };
    keeps(&store, &mut talk, "one", false);
    let spoils: [&dyn Fn(); 3] = [
        &|| ConversationStore::remove_side(&store.vault().unwrap(), GIVEN).unwrap(),
        &|| write(b"no json"),
        &|| write(br#"{"from":0,"besides":1}"#),
    ];
    for spoil in spoils {
        spoil();
        assert_eq!(given(&talk), [""; 0]);
        keeps(&store, &mut talk, "more", false);
        assert_eq!(given(&talk), ["more"]);
    }
    let entry = |blank| serde_json::to_string(&GivenFrom { from: 1, blank }).unwrap();
    assert_eq!(entry(0), r#"{"from":1}"#);
    assert_eq!(entry(2), r#"{"from":1,"blank":2}"#);
    store.note_given(|| false, true, "elsewhere").unwrap();
    assert_eq!(given(&talk), ["more"]);
    fail_next(Step::TempWrite);
    assert!(store.note_given(|| true, true, "x").is_err());
    // What's noted already isn't written again.
    fail_next(Step::TempWrite);
    store.note_given(|| true, false, "more").unwrap();
    assert!(store.start_afresh().is_err());
    let mut index = ConversationStore::index_or_new(&store.vault().unwrap()).unwrap();
    let kept = serde_json::to_vec(&index).unwrap();
    let is = |bytes: &[u8]| {
        let vault = store.vault().unwrap();
        ConversationStore::write(&vault, super::super::INDEX, bytes.to_vec()).unwrap();
    };
    is(b"no json");
    assert_eq!(given(&talk), [""; 0], "how much there is can't be told");
    assert!(store.start_afresh().is_err());
    // No exchange was small enough to be kept, and what they said is.
    (index.kept, index.earlier) = (0, vec![String::from("long")]);
    (index.runs, index.servers) = (Vec::new(), Vec::new());
    is(&serde_json::to_vec(&index).unwrap());
    assert_eq!(store.start_afresh(), Ok(true));
    is(&kept);
    // A conversation with nothing in it has nothing to keep back.
    store.start_new(|| ()).unwrap();
    let mut talk = Conversation::default();
    keeps(&store, &mut talk, "", false);
    keeps(&store, &mut talk, "anew", false);
    keeps(&store, &mut talk, "again", false);
    keeps(&store, &mut talk, "last", false);
    assert_eq!(given(&talk), ["anew", "again", "last"]);
}

/// As the chat starts afresh, what its next run would continue is said to be
/// of runs kept apart: what stopped, and the one that never finished.
#[test]
fn what_would_be_continued_is_said_to_be_apart() {
    let (config, _scratch, keys) = kept("given-continued");
    let store = side(&config, &keys);
    assert_eq!(store.start_afresh(), Ok(false), "nothing was said");
    let record = RunRecord::new("run-000000000000000000000001");
    assert!(store.carry_if(|| true, &[record], false, false).unwrap());
    assert_eq!(store.start_afresh(), Ok(true), "a run stopped there");
    let record = RunRecord::new("run-000000000000000000000001");
    assert!(store.carry_if(|| true, &[record], false, false).unwrap());
    let note = Note::new("run-000000000000000000000002", "said", 1);
    store.begin_in_flight(&note, || false).unwrap();
    let apart = || {
        let carried = store.carried().unwrap().records;
        let left = store.hold_interrupted(2, |_| {}).unwrap().unwrap();
        let all = carried.into_iter().chain([left.record]);
        all.map(|record| record.apart).collect::<Vec<_>>()
    };
    assert_eq!(apart(), [false, false]);
    store.start_afresh().unwrap();
    assert_eq!(apart(), [true, true]);
    // One that's all there is: a run that never finished.
    store
        .carry_if(|| true, &[], false, false)
        .map(|_| ())
        .unwrap();
    assert_eq!(store.start_afresh(), Ok(true), "a run never finished there");
}

/// A run that's at work as its chat starts afresh is kept apart in its note as
/// well (WO-082): should Hatchling stop before that run has, no run that
/// shares is told of the command it was starting.
#[test]
fn the_note_of_a_run_at_work_is_said_to_be_apart() {
    let (config, _scratch, keys) = kept("given-at-work");
    let store = side(&config, &keys);
    let run = "run-000000000000000000000003";
    let note = Note::new(run, "said", 1);
    store.begin_in_flight(&note, || false).unwrap();
    let starts = |note: &mut Note| note.starting = Some(String::from("make"));
    store.update_in_flight(run, starts).unwrap();
    store.start_afresh().unwrap();
    let left = store.hold_interrupted(2, |_| {}).unwrap().unwrap();
    assert!(left.record.apart);
    assert_eq!((left.lost, left.record.entries.len()), (1, 1));
}

/// The number the next exchange of `store`'s chat has.
fn next(store: &ConversationStore<'_>) -> u64 {
    store.next_number().unwrap()
}

/// Has the entry that says how far `store`'s exchanges are numbered say
/// `below`.
fn counted(store: &ConversationStore<'_>, below: u64) {
    let vault = store.vault().unwrap();
    let says = serde_json::json!({ "below": below });
    ConversationStore::write_json(&vault, super::super::numbers::NUMBERS, &says).unwrap();
}

/// A side chat of a chat kept separate until now, that shares since, whose
/// numbers went back. It holds "old 1", "old 2", one without words of the
/// owner's, "new 1" and "new 2".
fn went_back(store: &ConversationStore<'_>) -> Conversation {
    let mut talk = Conversation::default();
    keeps(store, &mut talk, "old 1", true);
    keeps(store, &mut talk, "old 2", true);
    store.start_afresh().unwrap();
    keeps(store, &mut talk, "", false);
    keeps(store, &mut talk, "new 1", false);
    keeps(store, &mut talk, "new 2", false);
    counted(store, 128);
    talk
}

/// What a run that shares is given of `store`'s chat, that holds `talk`.
fn given(store: &ConversationStore<'_>, talk: &Conversation) -> Vec<String> {
    said(&store.given().of(talk.clone()))
}

/// What happens in `store`'s chat, that holds `talk`, as its numbers go on: a
/// start, with no exchange kept, or the end of a run that shares or not.
fn goes_on(store: &ConversationStore<'_>, talk: &Conversation, ends: Option<bool>) {
    let Some(apart) = ends else {
        return drop(store.resume());
    };
    // An exchange that can't be noted isn't kept.
    if store.note_given(|| true, apart, "at it").is_ok() {
        let mut with = talk.clone();
        with.push(exchange("at it"), &SMALL);
        drop(store.keep_if(|| true, &with, None, None, None));
    }
}

/// Each file in `dir`, and its bytes.
fn files(dir: &std::path::Path) -> std::collections::BTreeMap<std::ffi::OsString, Vec<u8>> {
    let entries = std::fs::read_dir(dir).unwrap().map(Result::unwrap);
    entries
        .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
        .collect()
}

/// Stops [`goes_on`] at each step, and fails each write of it, and each read
/// with the one after it, one after the other: a run that shares is given what was said since the chat
/// shares or less, and `whole` when nothing failed. It's never given what was
/// said before, nor what a run kept apart answered. What's said after is given
/// either way.
fn gives_no_more(ends: Option<bool>, whole: &[&str]) {
    let (config, _scratch, keys) = kept(&format!("given-on-{ends:?}"));
    let store = side(&config, &keys);
    let talk = went_back(&store);
    // Made once, and put back as it was for each: that's quicker.
    let made = files(store.root);
    for how in ["stop", "write", "read"] {
        for at in 0.. {
            let what = format!("{how} {at}");
            for name in files(store.root).keys() {
                std::fs::remove_file(store.root.join(name)).unwrap();
            }
            for (name, bytes) in &made {
                std::fs::write(store.root.join(name), bytes).unwrap();
            }
            match how {
                "stop" => fault::stop_at(at),
                "write" => fault::fail_nth(Step::TempWrite, at),
                _ => fault::fail_from(Step::Read, at, 2),
            }
            goes_on(&store, &talk, ends);
            let failed = fault::fail_no_more();
            let never =
                |text: &str| text.starts_with("old") || (ends == Some(true) && text == "at it");
            // Hatchling starts again, and once more.
            let mut talk = store.resume().unwrap();
            assert!(next(&store) >= 128, "{what}");
            let there = given(&store, &talk);
            assert!(!there.iter().any(|text| never(text)), "{what}: {there:?}");
            assert!(failed || there == whole, "{what}: {there:?}");
            assert!(store.resume().unwrap() == talk, "{what}");
            assert_eq!(given(&store, &talk), there, "{what}");
            keeps(&store, &mut talk, "later", false);
            let after = given(&store, &talk);
            let last = after.last().map(String::as_str);
            assert_eq!(last, Some("later"), "{what}");
            assert!(!after.iter().any(|text| never(text)), "{what}: {after:?}");
            if !failed {
                break;
            }
        }
    }
}

/// WO-081 and WO-082: where a side chat's numbers go on from further as
/// Hatchling starts, wherever that stops.
#[test]
fn no_more_is_given_where_the_numbers_go_on_at_a_start() {
    gives_no_more(None, &["new 1", "new 2"]);
}

/// So as the exchange of a run that shares is kept.
#[test]
fn no_more_is_given_where_the_numbers_go_on_with_an_exchange() {
    gives_no_more(Some(false), &["new 1", "new 2", "at it"]);
}

/// So as that of a run kept apart is, which isn't given either.
#[test]
fn no_more_is_given_where_the_numbers_go_on_with_one_kept_apart() {
    gives_no_more(Some(true), &[]);
}

/// The main chat's numbers going on change nothing of what a side chat's run is
/// given.
#[test]
fn the_main_chats_numbers_give_no_more_of_a_side_chat() {
    let (config, _scratch, keys) = kept("given-main-on");
    let store = side(&config, &keys);
    let main = ConversationStore::of(&config, &keys).unwrap();
    let mut talk = went_back(&store);
    counted(&store, 0);
    assert_eq!(given(&store, &talk), ["new 1", "new 2"]);
    let in_main = Conversation {
        earlier: Vec::new(),
        exchanges: vec![exchange("in main")],
    };
    assert!(main.keep_if(|| true, &in_main, None, None, None).unwrap());
    counted(&main, 9000);
    main.resume().unwrap();
    assert!(next(&main) >= 9000 && next(&store) == 5);
    assert_eq!(given(&store, &talk), ["new 1", "new 2"]);
    keeps(&store, &mut talk, "later", false);
    assert_eq!(given(&store, &talk), ["new 1", "new 2", "later"]);
}

/// A side chat whose index is lost goes on past every number it gave. No run
/// that shares is given what was said before, nor what a run kept apart answers
/// as its first exchange, also where what tells its number goes on further
/// between the note and the keeping of it. What's said after is given.
#[test]
fn a_side_chat_whose_index_is_lost_gives_no_more() {
    for further in [false, true] {
        let (config, _scratch, keys) = kept(&format!("given-lost-{further}"));
        let store = side(&config, &keys);
        let talk = went_back(&store);
        counted(&store, 64);
        ConversationStore::remove_side(&store.vault().unwrap(), super::super::INDEX).unwrap();
        assert!(next(&store) >= 5);
        assert_eq!(given(&store, &talk), [""; 0]);
        assert_eq!(store.resume(), Ok(Conversation::default()));
        let mut talk = Conversation::default();
        store.note_given(|| true, true, "apart").unwrap();
        if further {
            counted(&store, 200);
        }
        talk.push(exchange("apart"), &SMALL);
        assert_eq!(store.keep_if(|| true, &talk, None, None, None), Ok(true));
        assert_eq!(next(&store), if further { 201 } else { 65 });
        assert_eq!(given(&store, &talk), [""; 0], "{further}");
        keeps(&store, &mut talk, "since", false);
        assert_eq!(given(&store, &talk), ["since"], "{further}");
        // One of a run that shares, as the first one, is given.
        store.start_new(|| ()).unwrap();
        let mut talk = Conversation::default();
        keeps(&store, &mut talk, "shared", false);
        assert_eq!(given(&store, &talk), ["shared"]);
    }
}

/// From where on a side chat is given isn't moved on by a read that fails in
/// passing, and again: the exchange isn't kept then, and those before it still
/// are given. When it's what is noted of that which fails, and fails but once,
/// nothing changes.
#[test]
fn a_read_that_fails_in_passing_gives_no_less() {
    for times in [1, 2] {
        let (mut nth, mut unnoted, mut ungiven) = (0, 0, 0);
        loop {
            let (config, _scratch, keys) = kept(&format!("given-passing-{times}-{nth}"));
            let store = side(&config, &keys);
            let mut talk = Conversation::default();
            keeps(&store, &mut talk, "one", true);
            keeps(&store, &mut talk, "two", false);
            fault::fail_from(Step::Read, nth, times);
            let is_less = given(&store, &talk) != ["two"];
            let has_come = fault::fail_no_more();
            assert!(has_come || !is_less, "{times} {nth}");
            ungiven += usize::from(is_less);
            fault::fail_from(Step::Read, nth, times);
            let noted = store.note_given(|| true, false, "three");
            let came = fault::fail_no_more();
            assert!(came || noted.is_ok(), "{times} {nth}");
            unnoted += usize::from(noted.is_err());
            assert_eq!(given(&store, &talk), ["two"], "{times} {nth}");
            if !came && !has_come {
                break;
            }
            nth += 1;
        }
        // The index is read but once, by each.
        let (less, all) = ((1, 1), (nth, nth));
        let expected = if times == 1 { less } else { all };
        assert_eq!((unnoted, ungiven), expected, "{times}");
        assert!(nth > 1, "{nth} reads");
    }
}
