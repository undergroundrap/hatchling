//! WO-081: every message of the owner's is answered for, and a wish is their
//! own words, whole.

use serde_json::json;

use super::*;
use crate::memory_loop::{check, check_first};
use crate::seat::Record;

fn record(handle: &str, origin: Origin, text: &str) -> Record {
    Record {
        handle: handle.parse().unwrap(),
        fingerprint: format!("fp-{handle}"),
        origin,
        text: text.to_owned(),
    }
}

const TABLE: &str = "Book the table for two. From now on write prices as 40 euros.";

/// Two messages of the owner's, one they passed on, an answer, a memory and a
/// goal.
fn snapshot() -> Snapshot {
    Snapshot::new([
        record("memory:user/m1", Origin::Owner, "The owner has a cat."),
        record("goal:g1", Origin::Owner, "Paint the hall."),
        record("message:chat/1-owner", Origin::Owner, TABLE),
        record("message:chat/1-agent", Origin::Agent, "It's booked."),
        record("message:chat/2-owner", Origin::Owner, "The cat is fine."),
        record("message:chat/3-owner", Origin::Outside, "From: a shop"),
    ])
    .unwrap()
}

/// A message's sentences, each where it starts: all of it but the spaces
/// between them. One that no mark ends is whole at the message's end.
#[test]
fn a_message_is_read_by_its_sentences() {
    for (message, all) in [
        (
            TABLE,
            vec![
                "Book the table for two.",
                "From now on write prices as 40 euros.",
            ],
        ),
        ("One.\n\n- Two\n- Three!", vec!["One.", "- Two\n- Three!"]),
        ("  The hall is free", vec!["The hall is free"]),
        (
            "Pay \u{20ac}3.50 to Ines. \u{c9}t\u{e9}.",
            vec!["Pay \u{20ac}3.50 to Ines.", "\u{c9}t\u{e9}."],
        ),
        ("", vec![]),
    ] {
        let found = sentences(message);
        let words: Vec<&str> = found.iter().map(|(_, words)| *words).collect();
        assert_eq!(words, all);
        for (at, words) in found {
            assert!(message.get(at..).unwrap().starts_with(words), "{at}");
        }
    }
}

/// What an output with `claims` and `messages` comes to.
fn of(claims: &Value, messages: &Value) -> Account {
    let output = json!({"claims": claims, "messages": messages}).to_string();
    account(&output, &snapshot())
}

fn why(number: u64, why: &str) -> Value {
    json!({"message": format!("message:chat/{number}-owner"), "from_now_on": [], "why": why})
}

/// Whether each of the two messages is answered for.
fn answered(account: &Account) -> [bool; 2] {
    let of = |at: usize| account.messages.get(at).unwrap().is_answered();
    assert_eq!(account.messages.len(), 2);
    [of(0), of(1)]
}

/// The rules `faults` name.
fn rules(faults: &[String]) -> Vec<&'static str> {
    seat::Broke::of(faults).names().collect()
}

#[test]
fn every_message_of_the_owners_is_answered_for_and_no_other() {
    let account = of(
        &json!([]),
        &json!([why(1, "only_that_day"), why(2, "nothing")]),
    );
    assert_eq!(account.faults, Vec::<String>::new());
    let names: Vec<String> = account
        .messages
        .iter()
        .map(|message| message.message.to_string())
        .collect();
    assert_eq!(names, ["message:chat/1-owner", "message:chat/2-owner"]);
    let whys: Vec<Option<Why>> = account.messages.iter().map(|message| message.why).collect();
    assert_eq!(whys, [Some(Why::OnlyThatDay), Some(Why::Nothing)]);
    for (said, why) in [
        ("guess", Why::Guess),
        ("not_theirs", Why::NotTheirs),
        ("nothing", Why::Nothing),
    ] {
        let account = of(&json!([]), &json!([self::why(1, said)]));
        assert_eq!(account.messages.first().unwrap().why, Some(why));
    }
    // With none given, none are asked for.
    let none = Snapshot::new([record("memory:user/m1", Origin::Owner, "A cat.")]).unwrap();
    let account = self::account(r#"{"no_change": true}"#, &none);
    assert_eq!(account, Account::default());
}

/// Left out, the first output is refused, naming each in one reason; the
/// second time its claims stand, and the account says what's missing.
#[test]
fn one_left_out_is_sent_back_once_and_costs_no_claim() {
    let keep = json!([{"claim": "keep", "words": "The cat is fine.", "kind": "owner",
        "cites": [{"handle": "message:chat/2-owner", "quote": "The cat is fine."}]}]);
    let output = json!({"claims": keep}).to_string();
    let seat::Refused(reasons) = check_first(&output, &snapshot()).unwrap_err();
    assert_eq!(
        reasons,
        ["answers_each: no entry in messages for message:chat/1-owner, message:chat/2-owner"]
    );
    assert_eq!(check(&output, &snapshot()).unwrap().grounded.len(), 1);
    // A claim made of it is an answer, however it's sourced; no entry isn't.
    assert_eq!(answered(&account(&output, &snapshot())), [false, true]);
    // `no_change` alone is no answer.
    let output = json!({"no_change": true}).to_string();
    assert!(check_first(&output, &snapshot()).is_err());
    assert!(check(&output, &snapshot()).unwrap().no_change);
    assert_eq!(answered(&account(&output, &snapshot())), [false, false]);
    // All answered for, it's done the first time, with or without `no_change`.
    for no_change in [false, true] {
        let output =
            json!({"no_change": no_change, "messages": [why(1, "guess"), why(2, "nothing")]});
        assert!(check_first(&output.to_string(), &snapshot()).is_ok());
    }
    // Both kinds of fault are said together.
    let output = json!({"claims": [{"claim": "keep", "words": " ", "kind": "owner",
        "cites": [{"handle": "message:chat/2-owner"}]}]})
    .to_string();
    let seat::Refused(reasons) = check_first(&output, &snapshot()).unwrap_err();
    assert_eq!(rules(&reasons), ["words_fit", "answers_each"]);
    assert!(check(&output, &snapshot()).is_err());
}

#[test]
fn an_answer_that_says_nothing_is_none() {
    // No wish, no claim and no why.
    let bare = json!({"message": "message:chat/1-owner", "from_now_on": []});
    let account = of(&json!([]), &json!([bare, why(2, "nothing")]));
    assert_eq!(rules(&account.faults), ["answers_each"]);
    assert_eq!(answered(&account), [false, true]);
    // A claim that cites it says enough.
    let claims = json!([{"claim": "check", "memory": "memory:user/m1", "why": "It may be ill.",
        "cites": [{"handle": "message:chat/1-owner"}]}]);
    let account = of(&claims, &json!([bare, why(2, "nothing")]));
    assert_eq!(account.faults, Vec::<String>::new());
    assert_eq!(answered(&account), [true, true]);
    // One of a message twice counts as it was said first.
    let twice = json!([why(1, "guess"), why(1, "nothing"), why(2, "nothing")]);
    let account = of(&json!([]), &twice);
    assert_eq!(rules(&account.faults), ["answers_each"]);
    assert_eq!(account.messages.first().unwrap().why, Some(Why::Guess));
    // So is one of what isn't a message of theirs.
    for other in [
        "message:chat/3-owner",
        "message:chat/1-agent",
        "message:chat/9-owner",
        "memory:user/m1",
        "1",
    ] {
        let entry = json!({"message": other, "from_now_on": [], "why": "nothing"});
        let account = of(
            &json!([]),
            &json!([why(1, "guess"), why(2, "nothing"), entry]),
        );
        assert_eq!(rules(&account.faults), ["answers_each"], "{other}");
        assert_eq!(answered(&account), [true, true]);
    }
}

/// C2: "already kept" is taken only with a memory there is.
#[test]
fn already_kept_names_a_memory_that_exists() {
    for (memory, holds) in [
        (Some("memory:user/m1"), true),
        (Some("memory:user/m9"), false),
        (Some("goal:g1"), false),
        (Some("m1"), false),
        (None, false),
    ] {
        let mut entry = why(2, "already_kept");
        if let (Some(memory), Some(entry)) = (memory, entry.as_object_mut()) {
            entry.insert(String::from("memory"), json!(memory));
        }
        let account = of(&json!([]), &json!([why(1, "guess"), entry]));
        assert_eq!(account.faults.is_empty(), holds, "{memory:?}");
        assert_eq!(answered(&account), [true, holds], "{memory:?}");
        if !holds {
            assert_eq!(rules(&account.faults), ["known_exists"], "{memory:?}");
        }
    }
}

/// What isn't an entry's shape is said, and costs the others nothing.
#[test]
fn an_entry_of_another_shape_is_no_answer() {
    for entry in [
        json!(null),
        json!("message:chat/1-owner"),
        json!({"message": "message:chat/1-owner", "why": "nothing"}),
        json!({"message": "message:chat/1-owner", "from_now_on": "From now on", "why": "nothing"}),
        json!({"message": "message:chat/1-owner", "from_now_on": [], "why": "because"}),
        json!({"message": "message:chat/1-owner", "from_now_on": [], "why": "nothing", "more": 1}),
    ] {
        let account = of(&json!([]), &json!([entry, why(2, "nothing")]));
        assert_eq!(
            rules(&account.faults),
            ["schema", "answers_each"],
            "{entry}"
        );
        assert_eq!(answered(&account), [false, true], "{entry}");
    }
    let account = of(&json!([]), &json!("none"));
    assert_eq!(rules(&account.faults), ["schema", "answers_each"]);
    // What isn't JSON says nothing of any.
    for output in ["", "[]", "{", "7"] {
        assert_eq!(
            answered(&self::account(output, &snapshot())),
            [false, false]
        );
    }
}

#[test]
fn a_reason_names_only_so_many() {
    let records = (0..MAX_NAMED + 2)
        .map(|at| record(&format!("message:chat/{at}-owner"), Origin::Owner, "Hello."));
    let account = account(r#"{"no_change": true}"#, &Snapshot::new(records).unwrap());
    let [fault] = account.faults.as_slice() else {
        unreachable!("one reason");
    };
    assert_eq!(fault.matches("message:chat/").count(), MAX_NAMED);
    assert!(fault.ends_with(", and 2 more"));
    // Whatever else is wrong, no more reasons than a refusal says.
    let many = vec![json!(null); 40];
    assert_eq!(of(&json!([]), &json!(many)).faults.len(), seat::MAX_REASONS);
}

/// A lasting wish is taken word for word, and one that isn't is counted.
#[test]
fn a_wish_is_the_messages_own_sentences() {
    let wish = |wishes: &Value| {
        let entry = json!({"message": "message:chat/1-owner", "from_now_on": wishes});
        of(&json!([]), &json!([entry, why(2, "nothing")]))
    };
    let own = "From now on write prices as 40 euros.";
    let account = wish(&json!([format!(" {own}\n")]));
    assert_eq!(account.faults, Vec::<String>::new());
    let first = account.messages.first().unwrap();
    assert_eq!(
        (first.wishes.as_slice(), first.reworded),
        ([own.to_owned()].as_slice(), 0)
    );
    assert!(first.is_answered());
    for other in [
        "From now on write prices as 45 euros.",
        "From now on write prices as 40 euro.",
        "from now on write prices as 40 euros.",
        "From now on, write prices as 40 euros.",
        "From now on write prices as 40 euros",
        "write prices as 40 euros.",
        "Write prices as 40 euros.",
        "",
    ] {
        let account = wish(&json!([other]));
        assert_eq!(rules(&account.faults), ["wish_verbatim"], "{other}");
        let first = account.messages.first().unwrap();
        assert_eq!((first.wishes.len(), first.reworded), (0, 1), "{other}");
        // It was looked at, so it isn't read again for it.
        assert!(first.is_answered());
    }
    // A good one beside a bad one stands, and past the most none does.
    let account = wish(&json!([own, "Not so."]));
    let first = account.messages.first().unwrap();
    assert_eq!((first.wishes.len(), first.reworded), (1, 1));
    let account = wish(&json!([own, own, own, own, own]));
    assert_eq!(rules(&account.faults), ["wish_verbatim"]);
    let first = account.messages.first().unwrap();
    assert_eq!((first.wishes.len(), first.reworded), (3, 2));
    assert_eq!(MAX_WISHES, 3);
}

/// Which parts of a message are whole sentences.
#[test]
fn whole_sentences_are_never_cut() {
    let message = "Never write \"40 EUR\". Use words! Is it clear? Yes";
    for (words, whole) in [
        (message, true),
        ("Never write \"40 EUR\".", true),
        ("Use words!", true),
        ("Use words! Is it clear?", true),
        ("Is it clear? Yes", true),
        ("Yes", true),
        // Not neighbours, half of one, an end too few, a space too many.
        ("Never write \"40 EUR\". Is it clear?", false),
        ("write \"40 EUR\".", false),
        ("Never write", false),
        ("Never write \"40 EUR\"", false),
        ("Use words", false),
        (" Use words!", false),
        ("Use words! ", false),
        ("", false),
    ] {
        assert_eq!(whole_sentences(message, words), whole, "{words:?}");
    }
    // The same words elsewhere, whole there.
    assert!(whole_sentences("Don't use words. Use words.", "Use words."));
    assert!(!whole_sentences("Don't. use words. ", "words."));
}

/// Where an end isn't sure there's none, so nothing that belongs to a wish can
/// be left off. `|` stands where one could be cut.
#[test]
fn an_unsure_end_is_none() {
    for (cut, ends) in [
        ("Never do this:| Write prices with the sign.", false),
        ("Never:\n- write prices with the sign\n|- use tables", false),
        ("Never write\n|Prices with the sign", false),
        ("Never write approx.| Prices", false),
        ("Never write to Dr.| Miller", false),
        ("Schreib nie z. B.| Preise", false),
        ("Never write e.g.| Prices", false),
        ("Nie vor dem 3.| Dezember zahlen", false),
        ("Never pay before no. 5.| Then pay", false),
        ("Never.| write prices, Anna said", false),
        ("Never!| write prices, Anna said", false),
        ("Never...| Write prices", false),
        ("Never\u{2026}| Write prices", false),
        ("Never write 1.|5 euros. Anna", false),
        ("Never a.|B", false),
        ("Never, ok.| 3 times", false),
        ("Never write (as before.| (but you may) Prices", false),
        ("Write prices.| With words.", true),
        ("Write prices!| With words.", true),
        ("Write prices?!| With words.", true),
        ("Write \"prices.\"| With words.", true),
        ("(Write prices.)| With words.", true),
        ("Write prices.\n|With words.", true),
        ("Write prices\n\n|With words.", true),
        ("Write prices\r\n \r\n|with words.", true),
        ("Write prices as 3.\n\n|\u{2022} with words.", true),
        ("write prices.| with words.", true),
        ("write prices to dr.| miller", false),
        ("\u{8981}\u{7a4d}\u{6b63}\u{3002}|\u{4e0d}\u{8981}", true),
    ] {
        let message = cut.replace('|', "");
        let (before, after) = cut.split_once('|').unwrap();
        for part in [before.trim(), after.trim()] {
            assert_eq!(whole_sentences(&message, part), ends, "{cut:?}: {part:?}");
        }
        assert!(whole_sentences(&message, message.trim()), "{cut:?}");
    }
    // Each word usually cut short, whatever its letters' size.
    for word in CUT_SHORT {
        for word in [word.to_owned(), word.to_uppercase()] {
            let message = format!("Never write {word}. Prices");
            assert!(!whole_sentences(&message, "Prices"), "{word}");
            // It may end the message.
            let message = format!("Yes. Never write {word}.");
            assert!(
                whole_sentences(&message, message.trim_start_matches("Yes. ")),
                "{word}"
            );
        }
    }
    // Each closing mark after an end.
    for mark in CLOSES {
        let message = format!("Never so.{mark} Prices");
        assert!(whole_sentences(&message, "Prices"), "{mark}");
        assert!(
            whole_sentences(&message, &format!("Never so.{mark}")),
            "{mark}"
        );
        assert!(!whole_sentences(&message, "Never so."), "{mark}");
    }
}

/// The memory a wish takes the place of is one the run was given, and goes
/// with a single wish.
#[test]
fn what_a_wish_replaces_is_a_memory_it_was_given() {
    let wish = "From now on write prices as 40 euros.";
    let entry = |wishes: &[&str], replaces: &str| json!({"message": "message:chat/1-owner", "from_now_on": wishes, "replaces": replaces});
    let replaced = |entry: Value| {
        let account = of(&json!([]), &json!([entry, why(2, "nothing")]));
        let named = account.messages.first().unwrap().replaces.clone();
        (
            named.map(|handle| handle.to_string()),
            rules(&account.faults),
        )
    };
    let named = replaced(entry(&[wish], "memory:user/m1"));
    assert_eq!(named, (Some(String::from("memory:user/m1")), vec![]));
    for wrong in [
        "memory:user/m2",
        "goal:g1",
        "message:chat/2-owner",
        "m1",
        "",
    ] {
        assert_eq!(
            replaced(entry(&[wish], wrong)),
            (None, vec!["known_exists"])
        );
    }
    // Which of two it is isn't said.
    let both = entry(&["Book the table for two.", wish], "memory:user/m1");
    assert_eq!(replaced(both), (None, vec!["known_exists"]));
    // With no wish there's nothing to take its place.
    let (named, rules) = replaced(entry(&[], "memory:user/m1"));
    assert!(named.is_none() && rules.contains(&"known_exists"));
}

/// The sentences around a quote, by the ends that are sure alone.
#[test]
fn a_quote_stands_in_whole_sentences() {
    let message = "The hall is free. Write to Dr. Brandt until Friday. Use tables. Use tables!";
    let around = |quote: &str| -> Vec<&str> { sentences_around(message, quote) };
    assert_eq!(around("to Dr"), ["Write to Dr. Brandt until Friday."]);
    assert_eq!(
        around("free. Write"),
        ["The hall is free. Write to Dr. Brandt until Friday."]
    );
    assert_eq!(around("Use tables"), ["Use tables.", "Use tables!"]);
    assert!(around("a cat").is_empty());
}
