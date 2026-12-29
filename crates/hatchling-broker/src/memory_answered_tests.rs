use hatchling_core::seat::{Cited, Origin, Record};

use super::*;
use crate::memory_loop::Waits;

/// A kept message of the owner's, numbered `id`, sent at `at`.
fn message(id: u64, at: i64, text: &str) -> Message {
    Message {
        spoken: false,
        id,
        at,
        conversation: 0,
        chat: String::new(),
        apart: false,
        to: String::new(),
        marked: false,
        cut: None,
        text: text.to_owned(),
    }
}

/// The handle of the owner's message in exchange `number`.
fn owners(number: u64) -> Handle {
    format!("message:chat/{number}-owner").parse().unwrap()
}

/// What was said of the message in exchange `number`: nothing yet.
fn unsaid(number: u64) -> Answered {
    Answered {
        message: owners(number),
        wishes: Vec::new(),
        reworded: 0,
        cited: false,
        why: None,
        replaces: None,
    }
}

fn because(number: u64, why: Why) -> Answered {
    Answered {
        why: Some(why),
        ..unsaid(number)
    }
}

const fn of(messages: Vec<Answered>) -> Account {
    Account {
        messages,
        faults: Vec::new(),
    }
}

/// Each exchange numbered below `most`, sent as one message at a hundred times
/// its number.
fn sent(most: u64) -> Sent {
    let one = |number: u64| {
        let at = i64::try_from(number * 100).unwrap();
        let messages = vec![message(number + 1000, at, "Hello.")];
        (number, sent_in("Hello.", &messages))
    };
    (0..most).map(one).map(Some).collect()
}

fn keep(number: u64, verdict: Verdict) -> Judged {
    Judged {
        in_call: false,
        claim: LoopClaim::Keep {
            words: String::from("The owner has a dog."),
            kind: hatchling_core::memory_loop::Kind::Owner,
            why: None,
            how_to_apply: None,
            cites: vec![Cited {
                handle: owners(number).to_string(),
                quote: Some(String::from("I have a dog.")),
            }],
        },
        verdict,
        proposal: None,
        said_at: None,
        stead: None,
        its_run: None,
        opposite: false,
    }
}

#[test]
fn an_exchange_is_told_by_its_messages_handle() {
    assert_eq!(exchange_of(&owners(12)), Some(12));
    assert_eq!(
        exchange_of(&"message:chat/12-agent".parse().unwrap()),
        Some(12)
    );
    assert_eq!(exchange_of(&"memory:user/m1".parse().unwrap()), None);
}

/// Each message is counted once, by what became of it.
#[test]
fn each_message_is_counted_by_what_became_of_it() {
    let account = of(vec![
        Answered {
            cited: true,
            ..unsaid(0)
        },
        Answered {
            wishes: vec![String::from("From now on be brief.")],
            ..because(1, Why::Nothing)
        },
        Answered {
            reworded: 1,
            ..unsaid(2)
        },
        because(3, Why::AlreadyKept),
        because(4, Why::OnlyThatDay),
        because(5, Why::Guess),
        because(6, Why::NotTheirs),
        because(7, Why::Nothing),
        unsaid(8),
        unsaid(9),
    ]);
    let made = made(&account, &[], &[9], &sent(10));
    let counted = LoopAnswers {
        found: 3,
        already_kept: 1,
        only_that_day: 1,
        guess: 1,
        not_theirs: 1,
        nothing: 1,
        again: 1,
        unanswered: 1,
        // The run counts these: they've no answer.
        pasted: 0,
    };
    assert!(made.answers == counted, "each is counted once");
    assert_eq!(made.missed, [8], "only the first time is it read again");
}

/// What was left out says when it was said, why, and which message it was, the
/// oldest first. What nothing was in, or is kept already, isn't listed.
#[test]
fn what_was_left_out_is_listed_by_its_day() {
    let account = of(vec![
        because(3, Why::AlreadyKept),
        because(4, Why::OnlyThatDay),
        because(7, Why::Nothing),
        unsaid(2),
        Answered {
            reworded: 1,
            ..unsaid(1)
        },
    ]);
    let judged = [
        keep(5, Verdict::Drop(Dropped::Secret)),
        keep(6, Verdict::Drop(Dropped::AlreadyKept)),
        keep(6, Verdict::Apply),
        keep(6, Verdict::Wait(Waits::DayFull)),
    ];
    let made = made(&account, &judged, &[2], &sent(10));
    let listed: Vec<_> = made
        .left
        .iter()
        .map(|left| (left.at, left.why, left.message.as_deref()))
        .collect();
    let expected = [
        (Some(100), LoopLeftWhy::Unsaid, Some("said/1001")),
        (Some(200), LoopLeftWhy::Unanswered, Some("said/1002")),
        (Some(400), LoopLeftWhy::OnlyThatDay, Some("said/1004")),
        (Some(500), LoopLeftWhy::Secret, Some("said/1005")),
    ];
    assert!(listed == expected, "each says its day, why and which");
}

/// With no message kept of it, it's listed without a day. Only the newest are
/// kept, past what's listed at most.
#[test]
fn a_list_of_what_was_left_out_is_bounded() {
    let many: Vec<Answered> = (0..60).map(|n| because(n, Why::Guess)).collect();
    let undated = made(&of(many.clone()), &[], &[], &None);
    assert_eq!(undated.left.len(), MAX_LEFT);
    assert!(
        undated
            .left
            .iter()
            .all(|left| left.at.is_none() && left.message.is_none())
    );
    let dated = made(&of(many), &[], &[], &sent(60));
    assert_eq!(dated.left.len(), MAX_LEFT);
    assert_eq!(dated.left.first().and_then(|left| left.at), Some(2000));
    assert_eq!(dated.answers.guess, 60, "all are counted");
}

/// Why each claim that was dropped is listed as it is: a tidying isn't.
#[test]
fn a_dropped_claim_says_why_as_the_page_does() {
    let claim = keep(0, Verdict::Apply).claim;
    let expected = [
        (Dropped::OutsideOnly, Some(LoopLeftWhy::NotTheirs)),
        (Dropped::NotTheOwners, Some(LoopLeftWhy::NotTheirs)),
        (Dropped::Unsupported, Some(LoopLeftWhy::Unsaid)),
        (Dropped::Refused, Some(LoopLeftWhy::Refused)),
        (Dropped::Secret, Some(LoopLeftWhy::Secret)),
        (Dropped::Unfit, Some(LoopLeftWhy::Unfit)),
        (Dropped::AlreadyKept, None),
        (Dropped::SaidTwice, None),
        (Dropped::TooMany, None),
        (Dropped::LeftForClean, None),
    ];
    let merge = LoopClaim::Merge {
        memories: Vec::new(),
        keep: String::new(),
        cites: Vec::new(),
    };
    for (why, listed) in expected {
        assert_eq!(left_why(&claim, why), listed, "{why:?}");
        assert_eq!(left_why(&merge, why), None, "{why:?}");
    }
}

/// The messages of an exchange are found by what they say, in the main chat
/// alone, and are all of it only when nothing it says is left over.
#[test]
fn an_exchange_is_made_of_the_messages_kept() {
    let kept = [
        message(1, 10, "Good morning."),
        message(2, 20, "Write prices as 40 euros."),
        message(3, 30, "Another one."),
        Message {
            chat: String::from("side"),
            ..message(4, 40, "Good morning.")
        },
    ];
    let ids = |sent: &SentIn| -> Vec<u64> { sent.messages.iter().map(|m| m.id).collect() };
    let both = sent_in("Good morning.\n\nWrite prices as 40 euros.", &kept);
    assert_eq!((ids(&both), both.whole), (vec![1, 2], true));
    let more = sent_in("Good morning.\n\nThe key is swordfish.", &kept);
    assert_eq!((ids(&more), more.whole), (vec![1], false));
    let none = sent_in("Something else.", &kept);
    assert_eq!((ids(&none), none.whole), (Vec::new(), false));
    let [mut cut, ..] = kept;
    cut.cut = Some(4);
    let cut = sent_in("Good morning.", &[cut]);
    assert_eq!((ids(&cut), cut.whole), (vec![1], false));
}

/// Neither the snapshot's records nor anything said is in what's kept of a run.
#[test]
fn what_was_left_out_holds_no_word_of_it() {
    let record = Record {
        handle: owners(0),
        origin: Origin::Owner,
        fingerprint: String::from("fp-0"),
        text: String::from("My locker is 4711."),
    };
    let snapshot = hatchling_core::seat::Snapshot::new(vec![record]).unwrap();
    let output = serde_json::json!({"claims": [], "messages": [{
        "message": "message:chat/0-owner", "from_now_on": [], "why": "guess"}]});
    let account = hatchling_core::memory_answers::account(&output.to_string(), &snapshot);
    let kept = Some(BTreeMap::from([(
        0,
        sent_in(
            "My locker is 4711.",
            &[message(1, 10, "My locker is 4711.")],
        ),
    )]));
    let made = made(&account, &[], &[], &kept);
    assert_eq!(made.left.len(), 1);
    let written = serde_json::to_string(&made.left).unwrap() + &format!("{made:?}");
    assert!(!written.contains("4711") && !written.contains("locker"));
}

/// "Keep going." is what the app sends for a button: it isn't kept, and leaves
/// nothing untold. Only that text is, by itself.
#[test]
fn the_text_of_keep_going_counts_as_kept() {
    let kept = [message(1, 10, "Good morning.")];
    let whole = |said: &str| sent_in(said, &kept).whole;
    for own in [
        "Keep going.",
        "Good morning.\n\nKeep going.",
        "Keep going.\n\nGood morning.",
    ] {
        assert!(whole(own), "it's all told");
    }
    for more in [
        "Keep going. The key is swordfish.",
        "Good morning.\n\nPlease, Keep going.",
        "Keep going",
        " Keep going.",
        "Keep going. ",
        "keep going.",
        "Keep going.\nPay at once.",
    ] {
        assert!(!whole(more), "there's more to it");
    }
}

/// Two exchanges that say the same: each has its own message.
#[test]
fn what_was_said_twice_is_told_apart_by_its_order() {
    let kept = [
        message(1, 10, "Be brief."),
        message(2, 20, "Thanks."),
        message(3, 30, "Be brief."),
        message(4, 40, "Another one."),
    ];
    let there = BTreeMap::from([
        (5, "Be brief."),
        (6, "Thanks.\n\nBe brief."),
        (7, "Another one."),
    ]);
    let sent = sent_of(&there, &kept);
    let of = |number: u64| sent.get(&number).unwrap();
    let own = |number: u64| -> Vec<u64> { of(number).its_own().map(|m| m.id).collect() };
    assert_eq!((own(5), own(6), own(7)), (vec![1], vec![2, 3], vec![4]));
    assert_eq!(of(5).messages.len(), 2, "both say what it says");
    // Left out, the first is told by its own.
    let account = Account {
        messages: vec![because(5, Why::OnlyThatDay)],
        faults: Vec::new(),
    };
    let made = made(&account, &[], &[], &Some(sent));
    let left = made.left.first().unwrap();
    assert_eq!(
        (left.at, left.message.as_deref()),
        (Some(10), Some("said/1"))
    );
}

/// What the owner said is counted where it's shown, as in a log, never told.
#[test]
fn what_wasnt_heard_is_shown_by_how_much_it_is() {
    let unheard = Unheard {
        exchanges: BTreeMap::from([(7, String::from("The surprise is a boat."))]),
        messages: Vec::new(),
        unread: true,
    };
    assert_eq!(
        format!("{unheard:?}"),
        "Unheard { exchanges: 1, messages: 0, unread: true }"
    );
}

/// Words are of a call when the message they stand in was said in one; when
/// they stand in none as they are, when any of the exchange was.
#[test]
fn words_are_of_a_call_when_their_message_was() {
    let mut heard = message(0, 10, "We have a cat.");
    heard.spoken = true;
    let kept = [heard, message(1, 20, "Book a table.")];
    let sent = sent_in("We have a cat.\n\nBook a table.", &kept);
    assert!(sent.in_call("a cat"));
    assert!(!sent.in_call("a table"));
    assert!(sent.in_call("a dog"));
    let typed = sent_in("Book a table.", &kept);
    assert!(!typed.in_call("a dog"));
}
