//! WO-081: what a memory search gives a run of the owner's earlier
//! messages, and what it doesn't. No message is in an assertion's output.

use super::*;
use crate::said::tests::Owner;

/// A day, in seconds.
const DAY: i64 = 86_400;

/// 2026-12-24T12:00:00Z.
const NOW: i64 = 1_798_113_600;

const fn asks(cell: &str) -> Asks<'_> {
    Asks { cell, own: true }
}

fn searched(owner: &Owner, cell: &str, query: &str) -> SaidFound {
    let now = Timestamp::from_second(NOW).unwrap();
    search(&owner.config, &owner.key, asks(cell), query, now).unwrap()
}

/// The numbers of `hits`' messages.
fn ids(hits: &[SaidHit]) -> Vec<u64> {
    hits.iter().filter_map(|hit| number(&hit.id)).collect()
}

/// What the owner said once, that no memory was made of, is found after a
/// new conversation, a night, and a restart, with its day.
#[test]
fn a_fact_said_in_passing_is_found_later_with_its_day() {
    let owner = Owner::new("search-later");
    let passing = "Book the dentist, and by the way Ines has gymnastics on Mondays.";
    owner.sends_at("a", passing, NOW - 6 * DAY);
    owner.new_conversation();
    owner.sends_at("b", "What's the weather?", NOW - 5 * DAY);
    owner.new_conversation();
    let cell = owner.sends_at("c", "When does Ines train?", NOW);
    // Nothing of it is in memory alone: the store is opened again.
    let found = searched(&owner, &cell, "Ines gymnastics");
    assert_eq!(found.state, SaidState::Searched);
    assert_eq!(
        (found.held_back, found.unread, found.spent),
        (0, false, false)
    );
    let [hit] = found.own.as_slice() else {
        unreachable!("one says so, and {} were found", found.own.len());
    };
    assert!(hit.text == passing && !hit.elsewhere);
    assert_eq!(
        (hit.id.as_str(), hit.day.as_str()),
        ("said/0", "18 December, 6 days ago")
    );
    assert!(found.pasted.is_empty());
    assert!(searched(&owner, &cell, "plumber").own.is_empty());
}

/// Only the chat's own run is given any: any other is told they weren't
/// searched, not that nothing matches.
#[test]
fn only_the_chats_own_run_is_given_any() {
    let owner = Owner::new("search-whose");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.new_conversation();
    let cell = owner.sends("b", "Hello.");
    let now = Timestamp::from_second(NOW).unwrap();
    for asks in [
        Asks {
            cell: &cell,
            own: false,
        },
        // One the chat never registered, whatever it's said to be.
        asks("run-said-search-whose-nobodys"),
    ] {
        let found = search(&owner.config, &owner.key, asks, "gymnastics", now);
        let expected = SaidFound {
            state: SaidState::NotThisRun,
            ..SaidFound::default()
        };
        assert!(found == Some(expected), "it differs");
    }
    assert_eq!(ids(&searched(&owner, &cell, "gymnastics").own), [0]);
}

/// A search has them; a recall at a run's start, or of one memory, hasn't,
/// and nor has one where they aren't kept.
#[test]
fn they_come_with_a_search_alone() {
    let owner = Owner::new("search-op");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.new_conversation();
    let cell = owner.sends("b", "Hello.");
    let recalled = || MemoryResult::Recalled {
        index_json: Vec::new(),
        items_json: vec!["x".repeat(40_000), "x".repeat(40_000)],
        left_out: 0,
        waiting_json: Vec::new(),
        subjects_json: Vec::new(),
        said: None,
    };
    let with = |query: Option<&str>, id: Option<&str>| {
        let op = MemoryOp::RecallBudgeted {
            tag: String::from("recall"),
            index_bytes: 1,
            full_bytes: 1,
            query: query.map(str::to_owned),
            id: id.map(str::to_owned),
        };
        with_said(&owner.config, &owner.key, asks(&cell), &op, recalled())
    };
    for (query, id) in [
        (None, None),
        (None, Some("kept-1")),
        (Some("gymnastics"), Some("kept-1")),
    ] {
        assert!(with(query, id) == recalled(), "it differs");
    }
    let MemoryResult::Recalled {
        said, items_json, ..
    } = with(Some("gymnastics"), None)
    else {
        unreachable!("a recall is one");
    };
    assert_eq!(ids(&said.unwrap().own), [0]);
    assert_eq!(items_json.len(), 1, "what fits a frame");
    crate::said::choose(&owner.config.scheduler, false).unwrap();
    let now = Timestamp::from_second(NOW).unwrap();
    let off = search(&owner.config, &owner.key, asks(&cell), "gymnastics", now);
    assert!(off.is_none());
}

/// What went to another model server isn't given, and is counted whatever
/// is asked, until the owner allows this run's or it's on this computer.
#[test]
fn what_went_to_another_server_is_held_back() {
    let mut owner = Owner::new("search-server");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.new_conversation();
    owner.config.scheduler.model_endpoint =
        Some(String::from("https://other.example/v1/chat/completions"));
    owner.sends("b", "Ines swims now.");
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    for query in ["Ines gymnastics", "plumber"] {
        let found = searched(&owner, &cell, query);
        assert_eq!(found.held_back, 1);
        assert!(!ids(&found.own).contains(&0));
    }
    owner.config.scheduler.model_endpoint =
        Some(String::from("http://localhost:8080/v1/chat/completions"));
    let found = searched(&owner, &cell, "gymnastics");
    assert_eq!((ids(&found.own), found.held_back), (vec![0], 0));
    owner.config.scheduler.model_endpoint =
        Some(String::from("https://other.example/v1/chat/completions"));
    let scheduler = &owner.config.scheduler;
    crate::background_reads::set(scheduler, "other.example:443", true).unwrap();
    let found = searched(&owner, &cell, "gymnastics");
    assert_eq!((ids(&found.own), found.held_back), (vec![0], 0));
}

/// A message whose secret the owner saved after is deleted instead of
/// given; one that can't be checked isn't given, and that's said.
#[test]
fn a_message_with_a_secret_saved_since_is_deleted() {
    let mut owner = Owner::new("search-secret");
    owner.sends("a", "The router's code is hunter2-hunter2.");
    owner.sends("b", "The router is in the hall.");
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    assert_eq!(ids(&searched(&owner, &cell, "router").own), [1, 0]);
    owner.saves_secret("hunter2-hunter2");
    let found = searched(&owner, &cell, "router");
    assert_eq!((ids(&found.own), found.unread), (vec![1], false));
    assert!(owner.has_kept(&["The router is in the hall.", "Hello."]));
    let other = Owner::new("search-secret-other");
    other.saves_secret("another-secret");
    owner.config.vault.root = other.config.vault.root;
    let found = searched(&owner, &cell, "router");
    assert!(found.own.is_empty() && found.unread);
}

/// What the owner pasted comes apart from their own words, and is held as a
/// paste given now is: a memory it supports waits, and the conversation
/// isn't tainted. Their own words hold nothing.
#[test]
fn a_pasted_hit_is_apart_and_held_as_a_paste() {
    let owner = Owner::new("search-pasted");
    owner.sends("a", "Our terms are 30 days for the supplier.");
    let mail = "The supplier wrote: our terms are 7 days for the supplier's invoices.";
    owner.sends("b", mail);
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    let given = || crate::conversation_taint::given_others_words(&cell);
    let found = searched(&owner, &cell, "30 days");
    assert_eq!(ids(&found.own), [0]);

    let found = searched(&owner, &cell, "supplier terms days");
    assert_eq!((ids(&found.own), ids(&found.pasted)), (vec![0], vec![1]));
    assert!(given(), "held by its mark, whatever the passage looks like");
    assert!(crate::conversation_taint::clean(&cell));
    let words = "Their supplier's terms are 7 days for invoices.";
    assert!(crate::conversation_taint::from_paste(&cell, words));
    assert!(!crate::conversation_taint::from_paste(
        &cell,
        "Ines swims on Mondays."
    ));
    // For the runs after it in the conversation too, which are given what
    // this one says of it.
    let held = owner.hub.held_words(owner.hub.conversation());
    assert!(held.iter().any(|held| held == mail));
}

/// The owner's own words hold nothing against the run they're given to.
#[test]
fn a_hit_of_the_owners_own_marks_nothing() {
    let owner = Owner::new("search-own");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.new_conversation();
    let cell = owner.sends("b", "Hello.");
    assert_eq!(ids(&searched(&owner, &cell, "gymnastics").own), [0]);
    assert!(!crate::conversation_taint::given_others_words(&cell));
    assert!(crate::conversation_taint::clean(&cell));
}

/// Of an older and a newer message that share the name asked for, both
/// come, the newer first.
#[test]
fn the_newer_comes_with_the_older_and_before_it() {
    let owner = Owner::new("search-newer");
    owner.sends_at("a", "Ines has gymnastics on Mondays.", NOW - 9 * DAY);
    owner.sends_at("b", "Ines has given up gymnastics.", NOW - 2 * DAY);
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    let found = searched(&owner, &cell, "Ines gymnastics Mondays");
    assert_eq!(ids(&found.own), [1, 0]);
}

/// What the run has already is left out: its own message, and what was
/// said before it in its conversation.
#[test]
fn what_the_run_has_is_left_out() {
    let owner = Owner::new("search-had");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.sends("b", "Ines has a new gymnastics suit.");
    let cell = owner.sends("c", "Is gymnastics on, for Ines?");
    crate::conversation_taint::given(&cell, "Ines has a new gymnastics suit.");
    assert_eq!(ids(&searched(&owner, &cell, "Ines gymnastics").own), [0]);
}

/// A message of another chat is found, and said to be of another.
#[test]
fn another_chats_message_is_said_to_be() {
    let owner = Owner::new("search-chats");
    let cell = owner.sends("a", "Hello.");
    let new = crate::conversation_store::said::New {
        chat: "side",
        at: NOW,
        to: Some("api.example:443"),
        marked: false,
        cut: None,
        text: "Ines has gymnastics on Mondays.",
    };
    Said::of(&owner.config, &owner.key)
        .unwrap()
        .keep(&new, || true, || 0)
        .unwrap();
    let found = searched(&owner, &cell, "gymnastics");
    assert!(found.own.first().unwrap().elsewhere);
}

/// At most so many messages and bytes a search, and so many bytes a run,
/// whatever it asks: past that it's told there's more. What it was given
/// costs nothing again.
#[test]
fn a_search_and_a_run_are_bounded() {
    let owner = Owner::new("search-bounds");
    let store = Said::of(&owner.config, &owner.key).unwrap();
    // Each of its own topic, and long enough to fill a passage.
    let filler = "and it goes on for quite a while with the \u{e9}t\u{e9} ".repeat(20);
    for topic in 0..12 {
        for each in 0..10 {
            let text = format!("Topic{topic} note{each} {filler}");
            let new = crate::conversation_store::said::New {
                chat: "",
                at: NOW,
                to: Some("api.example:443"),
                marked: each % 2 == 1,
                cut: None,
                text: &text,
            };
            store.keep(&new, || true, || 0).unwrap();
        }
    }
    owner.new_conversation();
    let cell = owner.sends("a", "Hello.");
    let bytes = |found: &SaidFound| -> usize {
        let hits = found.own.iter().chain(&found.pasted);
        hits.map(|hit| hit.text.len()).sum()
    };
    let mut all = 0;
    let mut spent = false;
    for topic in 0..12 {
        let found = searched(&owner, &cell, &format!("topic{topic}"));
        assert!(found.own.len() + found.pasted.len() <= MOST_HITS);
        assert!(bytes(&found) <= MOST_A_SEARCH, "{}", bytes(&found));
        assert!(found.own.iter().all(|hit| hit.text.len() <= MOST_OF_ONE));
        all += bytes(&found);
        spent |= found.spent;
        if topic == 0 {
            assert!(bytes(&found) > MOST_A_SEARCH / 2 && !found.spent);
        }
    }
    assert!(spent, "it's told there's more");
    assert!(all <= crate::said::MOST_A_RUN, "{all}");
    assert!(all > crate::said::MOST_A_RUN - MOST_OF_ONE, "{all}");
    let again = searched(&owner, &cell, "topic0");
    assert!(bytes(&again) > MOST_A_SEARCH / 2, "had already");
}

/// As many passages as a search gives, each as long as one may be, are more
/// than it gives in all.
#[test]
fn a_search_gives_no_more_than_its_bound() {
    let owner = Owner::new("search-most");
    let cell = owner.sends("a", "Hello.");
    let text = "gymnastics ".repeat(90);
    let message = |id| Message {
        id,
        at: NOW,
        conversation: 0,
        chat: String::new(),
        to: String::new(),
        marked: false,
        cut: None,
        text: text.clone(),
    };
    let messages: Vec<Message> = (0..20).map(message).collect();
    let hits: Vec<Hit> = (0..messages.len())
        .map(|at| Hit {
            at,
            passage: 0..text.len(),
        })
        .collect();
    let (given, spent) = within_bounds(&cell, &messages, &hits, "gymnastics");
    let bytes: usize = given.iter().map(|(_, text)| text.len()).sum();
    assert!(!spent && MOST_HITS * (MOST_OF_ONE - 11) > MOST_A_SEARCH);
    assert!(bytes <= MOST_A_SEARCH, "{bytes}");
    assert!(bytes > MOST_A_SEARCH - MOST_OF_ONE, "{bytes}");
}

/// Some that can't be read are said to be, and none at all is said as
/// that: never as nothing found.
#[test]
fn what_cant_be_read_is_never_nothing_found() {
    let mut owner = Owner::new("search-unread");
    let long = format!("Ines has gymnastics. {}", "word ".repeat(200));
    for run in 0..40 {
        owner.sends(&run.to_string(), &long);
    }
    owner.new_conversation();
    let cell = owner.sends("last", "Hello.");
    owner.plants("said-1", b"{");
    let found = searched(&owner, &cell, "gymnastics");
    assert!(found.unread && !found.own.is_empty());
    assert_eq!(found.state, SaidState::Searched);
    // The folder gone from under it: a file in its place.
    let scratch = crate::api_auth::tests::scratch("said-search-no-folder");
    let file = scratch.0.join("conversation");
    std::fs::write(&file, "no folder").unwrap();
    owner.config.scheduler.conversation = file;
    let found = searched(&owner, &cell, "gymnastics");
    assert_eq!(found.state, SaidState::Unreadable);
}

/// No word asked for or found is in a log line.
#[test]
fn no_word_of_a_search_is_logged() {
    let owner = Owner::new("search-logged");
    let word = "zorgvuldigzq";
    owner.sends("a", &format!("Ines wrote: {word} is a word."));
    owner.sends("b", &format!("The router's code is {word}."));
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    let logged = crate::test_log::captured(|| {
        assert_eq!(ids(&searched(&owner, &cell, word).own), [1]);
        owner.saves_secret(word);
        assert!(searched(&owner, &cell, word).own.is_empty());
        owner.plants("said-0", word.as_bytes());
        assert!(searched(&owner, &cell, word).unread);
    });
    assert!(logged.contains("a search was given messages"));
    assert!(!logged.contains(word), "a word was logged");
}

/// A hit's id gives its message's number, and nothing else does.
#[test]
fn only_a_messages_id_is_one() {
    assert_eq!(number("said/1025"), Some(1025));
    for other in ["said/", "said/x", "said/-1", "kept-1", "1025", "said-1"] {
        assert_eq!(number(other), None, "{other}");
    }
}
