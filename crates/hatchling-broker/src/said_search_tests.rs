//! WO-081: what a memory search gives a run of the owner's earlier
//! messages, and what it doesn't. No message is in an assertion's output.

use hatchling_core::ui::ChatMemory;

use super::*;
use crate::conversation_store::side::SideChats;
use crate::said::tests::Owner;
use crate::said_answers::tests::Chat;

/// A day, in seconds.
const DAY: i64 = 86_400;

/// 2026-12-24T12:00:00Z.
const NOW: i64 = 1_798_113_600;

const fn asks(cell: &str) -> Asks<'_> {
    Asks { cell, own: true }
}

fn searched(owner: &Owner, cell: &str, query: &str) -> SaidFound {
    let now = Timestamp::from_second(NOW).unwrap();
    search(
        &owner.config,
        &owner.key,
        asks(cell),
        (query, now),
        &mut Reads::default(),
    )
    .unwrap()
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
        let found = search(
            &owner.config,
            &owner.key,
            asks,
            ("gymnastics", now),
            &mut Reads::default(),
        );
        let expected = SaidFound {
            state: SaidState::NotThisRun,
            ..SaidFound::default()
        };
        assert!(found == Some(expected), "it differs");
    }
    assert_eq!(ids(&searched(&owner, &cell, "gymnastics").own), [0]);
    // With none kept there's nothing to say of them.
    crate::said::choose(&owner.config.scheduler, false).unwrap();
    let another = Asks {
        cell: &cell,
        own: false,
    };
    let found = search(
        &owner.config,
        &owner.key,
        another,
        ("gymnastics", now),
        &mut Reads::default(),
    );
    assert!(found.is_none(), "it's told of messages nobody keeps");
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
        from: Vec::new(),
    };
    let with = |query: Option<&str>, id: Option<&str>| {
        let op = MemoryOp::RecallBudgeted {
            tag: String::from("recall"),
            index_bytes: 1,
            full_bytes: 1,
            query: query.map(str::to_owned),
            id: id.map(str::to_owned),
        };
        with_said(
            &owner.config,
            &owner.key,
            asks(&cell),
            &op,
            &mut Reads::default(),
            recalled(),
        )
    };
    for (query, id) in [
        (None, None),
        (None, Some("kept-1")),
        (Some("gymnastics"), Some("kept-1")),
    ] {
        assert!(with(query, id) == recalled(), "it differs");
    }
    let MemoryResult::Recalled {
        said,
        items_json,
        left_out,
        ..
    } = with(Some("gymnastics"), None)
    else {
        unreachable!("a recall is one");
    };
    assert_eq!(ids(&said.unwrap().own), [0]);
    assert_eq!((items_json.len(), left_out), (1, 1), "what fits a frame");
    crate::said::choose(&owner.config.scheduler, false).unwrap();
    let now = Timestamp::from_second(NOW).unwrap();
    let off = search(
        &owner.config,
        &owner.key,
        asks(&cell),
        ("gymnastics", now),
        &mut Reads::default(),
    );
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

/// The owner deleted all they wrote, and a message wouldn't go: no search
/// gives it, though it's still listed. What they write after is found.
#[test]
fn a_message_that_was_to_go_with_all_the_others_isnt_given() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let mut kept = 0;
    for nth in 0.. {
        let owner = Owner::new(&format!("search-all-{nth}"));
        // As many as a search is given at most, that match better.
        for _ in 0..BEST {
            owner.sends("a", "Ines has gymnastics on Mondays.");
        }
        owner.new_conversation();
        let cell = owner.sends("b", "Hello.");
        fail_nth(Step::Remove, nth);
        let gone = Said::of(&owner.config, &owner.key).unwrap().clear();
        if !fail_no_more() {
            break;
        }
        if owner.kept().is_empty() {
            continue;
        }
        kept += 1;
        assert!(gone.is_err(), "it's said to be done");
        let query = "Ines gymnastics Mondays";
        assert_eq!(searched(&owner, &cell, query).own.len(), 0, "{nth}");
        owner.sends("c", "Ines gave up gymnastics.");
        let cell = owner.sends("d", "Hello again.");
        assert_eq!(searched(&owner, &cell, query).own.len(), 1, "{nth}");
    }
    assert!(kept > 0);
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

/// Of a long paste only the passage given is held, not all of it: no copy
/// of what the run was never shown.
#[test]
fn only_the_passage_given_is_held() {
    let owner = Owner::new("search-passage");
    let filler = "The hall is painted white this week. ".repeat(40);
    owner.sends(
        "a",
        &format!("{filler}The supplier's terms are 7 days. {filler}"),
    );
    owner.new_conversation();
    let cell = owner.sends("b", "Hello.");
    let found = searched(&owner, &cell, "supplier terms");
    assert_eq!(ids(&found.pasted), [0]);
    let store = crate::conversation_store::ConversationStore::of(&owner.config, &owner.key);
    for held in [
        owner.hub.held_words(owner.hub.conversation()),
        store.unwrap().held_words().unwrap(),
    ] {
        let [held] = held.as_slice() else {
            unreachable!("{} are held", held.len());
        };
        assert!(held.contains("terms are 7 days") && held.len() <= MOST_OF_ONE);
    }
    let words = "Their supplier's terms are 7 days.";
    assert!(crate::conversation_taint::from_paste(&cell, words));
}

/// A run searches so often and no more: past that it's told so, before
/// anything is read. One without a word to look for says that, and isn't
/// counted.
#[test]
fn past_the_most_searches_nothing_is_read() {
    let owner = Owner::new("search-often");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.new_conversation();
    let cell = owner.sends("b", "Hello.");
    for _ in 0..crate::said::MOST_SEARCHES {
        let without = searched(&owner, &cell, "is it?");
        assert_eq!(without.state, SaidState::NoWords);
        assert!(!searched(&owner, &cell, "gymnastics").spent);
    }
    // Were it read, it would be said not to read.
    owner.plants("said-0", b"{");
    let past = searched(&owner, &cell, "gymnastics");
    assert!(past.spent && past.own.is_empty() && !past.unread);
    let next = owner.sends("c", "Hello again.");
    assert!(searched(&owner, &next, "gymnastics").unread, "another run");
}

/// However much a search finds, it's one line in the vault's access log.
#[test]
fn a_search_is_one_line_in_the_access_log() {
    let owner = Owner::new("search-log-line");
    owner.saves_secret("hunter2-hunter2");
    for run in ["a", "b", "c"] {
        owner.sends(run, &format!("Ines has gymnastics, says note {run}."));
    }
    owner.new_conversation();
    let cell = owner.sends("d", "Hello.");
    let lines = || {
        let (lines, _) = crate::vault_access::read_log(&owner.config.vault.root).unwrap();
        lines.len()
    };
    let before = lines();
    assert_eq!(searched(&owner, &cell, "gymnastics").own.len(), 3);
    assert_eq!(lines(), before + 1);
}

/// An older message whose newer one can't be checked for a secret isn't
/// given without it, and that some weren't is said.
#[test]
fn an_older_one_isnt_given_when_its_newer_cant_be() {
    let owner = Owner::new("search-newer-unchecked");
    owner.sends("a", "Ines has gymnastics on Mondays.");
    owner.sends("b", "Ines has given up gymnastics.");
    owner.sends("c", "The gymnastics hall is wet.");
    owner.sends("d", "Hi Ines");
    let messages = owner.kept();
    let hit = |at, newer| Hit {
        at,
        passage: 0..2,
        newer,
    };
    let run = |fails: &str, holds: &str| {
        let hits = vec![hit(0, Some(1)), hit(1, None), hit(2, None), hit(3, None)];
        let asked = std::cell::RefCell::new(0);
        let made = checked(&messages, hits, |text| {
            *asked.borrow_mut() += 1;
            if !fails.is_empty() && text.contains(fails) {
                Err(String::from("no answer"))
            } else {
                Ok(!holds.is_empty() && text.contains(holds))
            }
        });
        let places: Vec<usize> = made.clean.iter().map(|hit| hit.at).collect();
        (places, made.secret, made.some_not, asked.into_inner())
    };
    // As one text, and the one too short to be found in one.
    assert_eq!(run("", ""), (vec![0, 1, 2, 3], vec![], false, 2));
    assert_eq!(run("given up", ""), (vec![2, 3], vec![], true, 5));
    assert_eq!(run("Mondays", ""), (vec![1, 2, 3], vec![], true, 5));
    // One that's deleted takes no older one with it.
    assert_eq!(run("", "given up"), (vec![0, 2, 3], vec![1], false, 5));
    assert_eq!(run("", "Hi"), (vec![0, 1, 2], vec![3], false, 2));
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
    let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
    let side = sides.open("Mondays").unwrap().id;
    let new = crate::conversation_store::said::New {
        spoken: false,
        chat: &side,
        at: NOW,
        to: Some("api.example:443"),
        apart: false,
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
    let given = serde_json::to_string(&found).unwrap();
    assert!(!given.contains("side-7f3a"), "it says which chat");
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
                spoken: false,
                chat: "",
                at: NOW,
                to: Some("api.example:443"),
                apart: false,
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
        spoken: false,
        id,
        at: NOW,
        conversation: 0,
        chat: String::new(),
        to: String::new(),
        apart: false,
        marked: false,
        cut: None,
        text: text.clone(),
    };
    let messages: Vec<Message> = (0..20).map(message).collect();
    let hits = |newer: &[(usize, usize)]| -> Vec<Hit> {
        let of = |at| {
            newer
                .iter()
                .find(|(old, _)| *old == at)
                .map(|(_, new)| *new)
        };
        (0..messages.len())
            .map(|at| Hit {
                at,
                passage: 0..text.len(),
                newer: of(at),
            })
            .collect()
    };
    let mut room = crate::conversation_taint::said(&cell, |run| run.clone()).unwrap();
    let given = within_bounds(&mut room, &messages, &hits(&[]), "gymnastics");
    let bytes: usize = given.passages.iter().map(|(_, text)| text.len()).sum();
    assert!(!given.spent && MOST_HITS * (MOST_OF_ONE - 11) > MOST_A_SEARCH);
    assert!(given.more, "what doesn't fit is said");
    assert!(bytes <= MOST_A_SEARCH, "{bytes}");
    assert!(bytes > MOST_A_SEARCH - MOST_OF_ONE, "{bytes}");
    // Seven fit. The first's newer is the last found: it comes with it, and
    // one whose newer doesn't fit isn't given.
    let numbers = |given: &Chosen<'_>| -> Vec<u64> {
        given
            .passages
            .iter()
            .map(|(message, _)| message.id)
            .collect()
    };
    let given = within_bounds(&mut room, &messages, &hits(&[(0, 7)]), "gymnastics");
    assert_eq!(numbers(&given), [7, 5, 4, 3, 2, 1, 0]);
    let given = within_bounds(&mut room, &messages, &hits(&[(6, 7)]), "gymnastics");
    assert_eq!(numbers(&given), [7, 5, 4, 3, 2, 1, 0]);
    assert!(given.more);
    // One that has a newer that has a newer is given with both, or not.
    let given = within_bounds(&mut room, &messages, &hits(&[(5, 6), (6, 7)]), "gymnastics");
    assert_eq!(numbers(&given), [7, 6, 4, 3, 2, 1, 0]);
    assert!(given.more);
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
    // Which chats there are, for a run that may look in others: the main chat,
    // a side chat that shares, and a separate one whose owner picked the main
    // chat for it. A separate one with no pick misses nothing.
    let owner = Owner::new("search-no-list");
    let main = Chat::main(&owner);
    let [shares, mut picks, mut alone] =
        ["Shares", "Picks", "Alone"].map(|title| Chat::side(&owner, title));
    picks.has_memory(ChatMemory::Separate, &[String::from("local")]);
    alone.has_memory(ChatMemory::Separate, &[]);
    owner.plants("chats", b"{");
    for (chat, unread) in [
        (&main, true),
        (&shares, true),
        (&picks, true),
        (&alone, false),
    ] {
        let found = chat.searches("gymnastics");
        assert_eq!((found.state, found.unread), (SaidState::Searched, unread));
        assert!(found.own.is_empty());
    }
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

/// What a run searches for is written nowhere in clear: whether or not a
/// message has it, no file of the install does.
#[test]
fn no_word_searched_for_is_in_clear_on_the_disk() {
    let owner = Owner::new("search-disk");
    let words = ["gymnastiekzq", "nergenstezienzq"];
    let [found, none] = words;
    owner.sends("a", &format!("Ines wrote: {found} is a word."));
    owner.sends("b", &format!("Ines has {found} on Mondays."));
    owner.new_conversation();
    let cell = owner.sends("c", "Hello.");
    assert_eq!(ids(&searched(&owner, &cell, found).own), [1]);
    assert!(searched(&owner, &cell, none).own.is_empty());
    let root = owner.config.scheduler.conversation.parent().unwrap();
    let mut folders = vec![root.to_path_buf()];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            files += 1;
            let bytes = std::fs::read(&path).unwrap();
            for word in words {
                let has = bytes.windows(word.len()).any(|at| at == word.as_bytes());
                assert!(!has, "{}", path.display());
            }
        }
    }
    assert!(files > 1);
}

/// What the owner said since comes along by its mark: a paste they sent
/// after doesn't take its place, though it has the word too.
#[test]
fn the_newest_that_comes_along_isnt_a_paste() {
    let owner = Owner::new("search-newest-own");
    owner.sends("first", "Ines trains gymnastics Mondays.");
    for each in 0..8 {
        let text = "Gymnastics Mondays, says the trains board.";
        owner.sends(&format!("board-{each}"), text);
    }
    let newer = "Ines, by the way, has quit it for good and now prefers to swim with \
                 her cousin in the lake behind the old mill whenever the weather allows it.";
    owner.sends("newer", newer);
    let paste = "Anna wrote: Ines, says the paper, was seen again near the lake with a whole \
                 group of others who all wanted to swim whenever the weather allowed for it.";
    owner.sends("paste", paste);
    owner.new_conversation();
    let cell = owner.sends("asks", "Hello.");
    let found = searched(&owner, &cell, "Ines trains gymnastics Mondays");
    assert!(ids(&found.own).contains(&9), "the owner's own comes");
    assert!(!ids(&found.pasted).contains(&10), "the paste doesn't");
}

/// Messages just long enough to be looked for a secret inside are looked at
/// as one text: a search is one line in the access log. A shorter one is
/// looked at by itself.
#[test]
fn the_shortest_that_can_be_scanned_are_checked_together() {
    let least = crate::held_check::MIN_SCAN_BYTES;
    for (bytes, looks) in [
        (least, vec![2 * least + 2]),
        (least - 1, vec![least - 1; 2]),
    ] {
        let messages: Vec<Message> = (0..2)
            .map(|id| Message {
                spoken: false,
                id,
                at: NOW,
                conversation: 0,
                chat: String::new(),
                to: String::new(),
                apart: false,
                marked: false,
                cut: None,
                text: "x".repeat(bytes),
            })
            .collect();
        let hits: Vec<Hit> = (0..2)
            .map(|at| Hit {
                at,
                passage: 0..bytes,
                newer: None,
            })
            .collect();
        let looked = std::cell::RefCell::new(Vec::new());
        let checked = checked(&messages, hits, |text| {
            looked.borrow_mut().push(text.len());
            Ok(false)
        });
        assert_eq!(looked.into_inner(), looks);
        assert!(checked.clean.len() == 2 && checked.secret.is_empty() && !checked.some_not);
    }
}
