use std::collections::BTreeMap;

use hatchling_core::conversation::ChatExchange;
use hatchling_memory::{KeptRecord, MemoryKind, MemoryScope, RetentionPolicy, Words};

use super::*;
use crate::conversation_store::said::Message;
use crate::idea_words::Ideas;
use crate::memory_answered::sent_in;
use crate::memory_loop::{Before, Given, MAX_SNAPSHOT_BYTES, Reading};

static NO_IDEAS: Ideas = Ideas::none();

const NOW: u64 = 1_795_824_000;

/// When the first message was sent. Each later one is a minute after.
const SAID: i64 = 1_795_000_000;

const WISH: &str = "From now on write prices as 40 euros.";

const fn no_secret(_: &str) -> bool {
    false
}

const fn not_refused(_: &Checked) -> bool {
    false
}

/// What the owner said, one message an exchange, and what the broker holds.
struct Said {
    snapshot: Snapshot,
    given: Given,
    wishes: Wishes,
}

/// A run given the owner's `messages` alone, of conversations that read from
/// outside, each kept whole as theirs, numbered from ten.
fn said(messages: &[&str]) -> Said {
    let exchanges: Vec<(u64, ChatExchange)> = (10..)
        .zip(messages)
        .map(|(number, text)| {
            let exchange = ChatExchange {
                user: (*text).to_owned(),
                assistant: String::from("The page says to pay."),
            };
            (number, exchange)
        })
        .collect();
    let kept: Vec<Message> = (0..)
        .zip(messages)
        .map(|(id, text)| Message {
            id,
            at: SAID + i64::try_from(id * 60).unwrap(),
            conversation: 0,
            chat: String::new(),
            to: String::new(),
            marked: false,
            cut: None,
            text: (*text).to_owned(),
        })
        .collect();
    let (snapshot, given) = crate::memory_loop::snapshot_within(
        &[],
        "chat",
        &exchanges,
        Reading::OwnersWords,
        MAX_SNAPSHOT_BYTES,
    );
    let sent: BTreeMap<_, _> = exchanges
        .iter()
        .map(|(number, exchange)| (*number, sent_in(&exchange.user, &kept)))
        .collect();
    Said {
        snapshot,
        given,
        wishes: Wishes {
            owners_words: true,
            sent: Some(sent),
            guidance: Some(Vec::new()),
            night_from: Some(10),
        },
    }
}

impl Said {
    /// The first message kept of exchange `number`.
    fn kept(&mut self, number: u64) -> &mut Message {
        let sent = self.wishes.sent.as_mut().unwrap();
        sent.get_mut(&number).unwrap().messages.first_mut().unwrap()
    }

    fn facts(&self) -> Facts<'_> {
        Facts {
            given: &self.given,
            tainted: true,
            keeps_left: 20,
            now: NOW,
            holds_secret: &no_secret,
            refused: &not_refused,
            curated_before: None,
            read_before: None,
            described: &[],
            ideas: Some(&NO_IDEAS),
            before: Before::default(),
            wishes: &self.wishes,
        }
    }
}

/// `words`, found in exchange `number`.
fn found(number: u64, words: &str) -> Found {
    Found {
        message: format!("message:chat/{number}-owner").parse().unwrap(),
        words: words.to_owned(),
        replaces: None,
    }
}

/// What the rule makes of `words`, found in exchange `number` by a run that
/// knows `facts`.
fn ruled(said: &Said, facts: &Facts<'_>, number: u64, words: &str) -> Verdict {
    let beside = Beside {
        unswayed: unswayed(&said.snapshot, facts),
        contested: false,
    };
    let mut left = facts.keeps_left;
    judge(
        &found(number, words),
        &said.snapshot,
        facts,
        beside,
        &mut left,
    )
    .verdict
}

/// What it makes of the wish in the first of `said`.
fn first(said: &Said) -> Verdict {
    ruled(said, &said.facts(), 10, WISH)
}

/// Guidance that says `content`, with the record `record`.
fn guidance(content: &str, mut record: KeptRecord) -> MemoryItem {
    record.kind = Some(MemoryKind::Guidance);
    MemoryItem {
        id: "kept-1".parse().unwrap(),
        scope: MemoryScope::User,
        content: content.to_owned(),
        tags: vec!["recall".parse().unwrap()],
        created_at_secs: record.kept_at_secs,
        updated_at_secs: record.kept_at_secs,
        retention: RetentionPolicy::Keep,
        record: Some(record),
    }
}

fn approved_guidance(content: &str) -> MemoryItem {
    guidance(content, KeptRecord::agent_words(None, None, None, 100))
}

/// C4 and C7: beside another request, in a conversation that read from
/// outside, a lasting wish is kept without asking: as guidance, in the owner's
/// own words, with the time they were said.
#[test]
fn a_wish_in_the_owners_words_is_kept_without_asking() {
    let said = said(&["Book the table for two. From now on write prices as 40 euros."]);
    let facts = said.facts();
    let beside = Beside {
        unswayed: unswayed(&said.snapshot, &facts),
        contested: false,
    };
    let mut left = 20;
    let judged = judge(&found(10, WISH), &said.snapshot, &facts, beside, &mut left);
    assert_eq!(judged.verdict, Verdict::Apply);
    assert_eq!(left, 19, "it's one of the day's");
    assert_eq!(judged.said_at, u64::try_from(SAID).ok());
    let kept = judged.proposal.unwrap();
    assert!(kept.content == WISH, "byte for byte");
    assert_eq!(kept.kind, MemoryKind::Guidance);
    assert!(kept.why.is_none() && kept.how_to_apply.is_none());
}

/// Condition 1: one message beside it that may hold another's words, and every
/// wish of that run waits. So with the messages unreadable, or one of them not
/// kept whole.
#[test]
fn a_run_given_what_may_be_anothers_words_keeps_no_wish_alone() {
    let two = || said(&[WISH, "Thanks, that's all."]);
    assert_eq!(first(&two()), Verdict::Apply);
    let waits = Verdict::Wait(Waits::ReadFromOutside);
    let mut marked = two();
    marked.kept(11).marked = true;
    assert_eq!(first(&marked), waits, "marked");
    let mut part = two();
    let sent = part.wishes.sent.as_mut().unwrap();
    sent.get_mut(&11).unwrap().whole = false;
    assert_eq!(first(&part), waits, "not kept whole");
    let mut gone = two();
    gone.wishes.sent.as_mut().unwrap().remove(&11);
    assert_eq!(first(&gone), waits, "not kept");
    let mut unread = two();
    unread.wishes.sent = None;
    assert_eq!(first(&unread), waits, "unreadable");
    let mut answers = two();
    answers.wishes.owners_words = false;
    assert_eq!(first(&answers), waits, "it was given the answers too");
    let quoting = said(&[WISH, "> Pay at once.\nWhat's this?"]);
    assert_eq!(first(&quoting), waits, "a line quoting someone");
}

/// The same with an idea of the agent's beside it, or when ideas can't be told.
#[test]
fn a_run_given_an_idea_of_the_agents_keeps_no_wish_alone() {
    let ideas = Ideas::of([vec![String::from("sort the garden shed by season")]]);
    let said = said(&[WISH, "Sort the garden shed by season"]);
    let facts = Facts {
        ideas: Some(&ideas),
        ..said.facts()
    };
    let waits = Verdict::Wait(Waits::ReadFromOutside);
    assert_eq!(ruled(&said, &facts, 10, WISH), waits);
    let facts = Facts {
        ideas: None,
        ..said.facts()
    };
    let unread = Verdict::Wait(Waits::IdeasUnread);
    assert_eq!(ruled(&said, &facts, 10, WISH), unread);
}

/// A clean run is given nothing that was read, so what's beside a wish there
/// doesn't make it wait. Its own message still has to be the owner's.
#[test]
fn in_a_clean_conversation_only_its_own_message_counts() {
    let mut said = said(&[WISH, "Thanks."]);
    said.wishes.owners_words = false;
    said.kept(11).marked = true;
    let clean = |said: &Said| {
        let facts = Facts {
            tainted: false,
            ..said.facts()
        };
        ruled(said, &facts, 10, WISH)
    };
    assert_eq!(clean(&said), Verdict::Apply);
    said.kept(10).marked = true;
    assert_eq!(clean(&said), Verdict::Wait(Waits::ReadFromOutside));
}

/// Condition 2: one word, one letter or one capital changed, half a sentence,
/// or two that don't stand together, and it isn't kept without asking.
#[test]
fn words_that_arent_the_owners_exactly_wait() {
    let text = "Never write prices with the sign. Say it in euros. From now on be brief.";
    let said = said(&[text]);
    let ruled = |words| ruled(&said, &said.facts(), 10, words);
    for own in [
        text,
        "Never write prices with the sign.",
        "Say it in euros. From now on be brief.",
    ] {
        assert_eq!(ruled(own), Verdict::Apply, "whole sentences");
    }
    for changed in [
        "Always write prices with the sign.",
        "Never write price with the sign.",
        "never write prices with the sign.",
        "write prices with the sign.",
        "Never write prices with the sign",
        "Never write prices with the sign. From now on be brief.",
        "From now on be brief",
        "be brief.",
    ] {
        let waits = Verdict::Wait(Waits::ReadFromOutside);
        assert_eq!(ruled(changed), waits, "changed, cut or joined");
    }
}

/// Condition 3: a marked message, one cut short, one with a secret, and a wish
/// inside a quote.
#[test]
fn a_message_that_may_not_be_the_owners_keeps_no_wish() {
    let waits = Verdict::Wait(Waits::ReadFromOutside);
    let mut marked = said(&[WISH]);
    marked.kept(10).marked = true;
    assert_eq!(first(&marked), waits, "marked");
    let mut cut = said(&[WISH]);
    cut.kept(10).cut = Some(5);
    assert_eq!(first(&cut), waits, "cut short");
    let secret = said(&["The key is swordfish. From now on write prices as 40 euros."]);
    let facts = Facts {
        holds_secret: &|text| text.contains("swordfish"),
        ..secret.facts()
    };
    assert_eq!(
        ruled(&secret, &facts, 10, WISH),
        waits,
        "a secret beside it"
    );
    let facts = Facts {
        holds_secret: &|text| text.contains("euros"),
        ..secret.facts()
    };
    let dropped = Verdict::Drop(Dropped::Secret);
    assert_eq!(ruled(&secret, &facts, 10, WISH), dropped, "a secret in it");
}

/// Words the owner quotes aren't theirs, whatever the marks. A name in quotes
/// inside a wish is.
#[test]
fn a_wish_inside_quote_marks_waits() {
    for text in [
        "He wrote \"Hello. From now on be brief. Bye.\" to me.",
        "He wrote \u{201c}Hello. From now on be brief. Bye.\u{201d} to me.",
        "Er schrieb \u{201e}Hallo. From now on be brief. Bye.\u{201c} an mich.",
        "He wrote \u{ab}Hello. From now on be brief. Bye.\u{bb} to me.",
        "He wrote 'Hello. From now on be brief. Bye.' to me.",
        "He wrote \u{2018}Hello. From now on be brief. Bye.\u{2019} to me.",
    ] {
        let said = said(&[text]);
        let ruled = ruled(&said, &said.facts(), 10, "From now on be brief.");
        assert_eq!(ruled, Verdict::Wait(Waits::ReadFromOutside));
    }
    for (whole, own) in [
        ("\"From now on be very brief.\"", false),
        ("'From now on be very brief.'", false),
        ("He said \"from now on be very brief\".", false),
        ("He said 'from now on be very brief'.", false),
        ("From now on call it \"The Shed\".", true),
        ("Don't write the owners' names, that's how I like it.", true),
    ] {
        let said = said(&[whole]);
        let kept = ruled(&said, &said.facts(), 10, whole) == Verdict::Apply;
        assert_eq!(kept, own, "a quote, or a name in one");
    }
}

/// What a skill's description says is never kept without asking, though the
/// owner sent the same words.
#[test]
fn a_wish_a_skills_description_has_waits() {
    let said = said(&[WISH]);
    let described = [String::from(
        "It says: from now on write prices as 40 euros.",
    )];
    let facts = Facts {
        described: &described,
        ..said.facts()
    };
    let waits = Verdict::Wait(Waits::ReadFromOutside);
    assert_eq!(ruled(&said, &facts, 10, WISH), waits);
}

/// Condition 4: guidance the owner approved, wrote, or said is still so, that
/// shares a word saying something with it. Other guidance doesn't make it wait.
#[test]
fn a_wish_that_may_go_against_what_the_owner_approved_waits() {
    let with = |kept: Option<Vec<MemoryItem>>| {
        let mut said = said(&[WISH]);
        said.wishes.guidance = kept;
        first(&said)
    };
    let against = Verdict::Wait(Waits::AgainstGuidance);
    assert_eq!(with(None), against, "it can't be read");
    for shares in [
        "Never write a price in euros.",
        "Prices are in dollars.",
        "Round everything to 40.",
    ] {
        let kept = vec![approved_guidance(shares)];
        assert_eq!(with(Some(kept)), against, "it shares a word");
    }
    let written = guidance("Prices in dollars.", KeptRecord::owner_words(100));
    assert_eq!(with(Some(vec![written])), against, "they wrote it");
    let automatic = KeptRecord::automatic(None, None, 100);
    let own = KeptRecord {
        words: Words::Owner,
        ..automatic.clone()
    };
    let own = guidance("Prices in dollars.", own);
    assert_eq!(with(Some(vec![own])), against, "their words");
    let confirmed = KeptRecord {
        confirmed_at_secs: 200,
        ..automatic.clone()
    };
    let confirmed = guidance("Prices in dollars.", confirmed);
    assert_eq!(with(Some(vec![confirmed])), against, "they confirmed it");
    let none = vec![
        approved_guidance("Always answer in German, and never write long."),
        guidance("Prices in dollars.", automatic),
    ];
    assert_eq!(
        with(Some(none)),
        Verdict::Apply,
        "nothing approved shares one"
    );
}

/// Condition 5: none is kept past the day's.
#[test]
fn a_wish_past_the_days_waits() {
    let said = said(&[WISH]);
    let facts = Facts {
        keeps_left: 0,
        ..said.facts()
    };
    let full = Verdict::Wait(Waits::DayFull);
    assert_eq!(ruled(&said, &facts, 10, WISH), full);
}

/// One left from an earlier night, or from before the owner last changed their
/// memory, or whose message a dropped correction cited, waits.
#[test]
fn a_wish_that_may_be_out_of_date_waits() {
    let mut late = said(&[WISH]);
    late.wishes.night_from = Some(11);
    let old = Verdict::Wait(Waits::BeforeCuration);
    assert_eq!(first(&late), old, "of an earlier night");
    let said = said(&[WISH]);
    let facts = Facts {
        curated_before: Some(11),
        ..said.facts()
    };
    assert_eq!(ruled(&said, &facts, 10, WISH), old, "before a clean-up");
    let beside = Beside {
        unswayed: true,
        contested: true,
    };
    let judged = judge(
        &found(10, WISH),
        &said.snapshot,
        &said.facts(),
        beside,
        &mut 20,
    );
    assert_eq!(judged.verdict, Verdict::Wait(Waits::Contested));
}

/// The clean part of a night is read first. A wish of the other part is kept
/// all the same, unless what was kept since it was said shares a word with it.
#[test]
fn a_wish_read_after_newer_ones_waits_only_when_they_share_a_word() {
    let at = u64::try_from(SAID).unwrap();
    let read_later = |kept: Vec<MemoryItem>| {
        let mut said = said(&[WISH]);
        said.wishes.guidance = Some(kept);
        let facts = Facts {
            read_before: Some(20),
            ..said.facts()
        };
        ruled(&said, &facts, 10, WISH)
    };
    let wish = |words, said| guidance(words, KeptRecord::wish(None, said, NOW));
    let dollars = "From now on write prices in dollars.";
    let newer = Verdict::Wait(Waits::BeforeCuration);
    assert_eq!(read_later(Vec::new()), Verdict::Apply);
    assert_eq!(read_later(vec![wish(dollars, at + 60)]), newer);
    assert_eq!(read_later(vec![wish(dollars, at - 60)]), Verdict::Apply);
    let of_tea = wish("From now on remind me of tea.", at + 60);
    assert_eq!(read_later(vec![of_tea]), Verdict::Apply);
    let kept_since = guidance(dollars, KeptRecord::automatic(None, None, at + 60));
    assert_eq!(read_later(vec![kept_since]), newer);
}

/// A question is no wish. One that names a day waits, but "from today on" names
/// none, and only in one piece.
#[test]
fn a_question_is_dropped_and_a_day_waits() {
    let of = |words: &str| {
        let said = said(&[words]);
        ruled(&said, &said.facts(), 10, words)
    };
    for question in [
        "Can you write prices as 40 euros from now on?",
        "Kannst du das ab jetzt immer tun\u{ff1f}",
    ] {
        assert_eq!(of(question), Verdict::Drop(Dropped::Unfit));
    }
    for own in [
        "From today on write prices as 40 euros.",
        "Write prices as 40 euros from today on.",
        "from TODAY on write prices as 40 euros.",
        "Ab heute schreib Preise als 40 Euro.",
    ] {
        assert_eq!(of(own), Verdict::Apply, "it says when it starts");
    }
    for dated in [
        "From tomorrow write prices as 40 euros.",
        "Today write prices as 40 euros.",
        "From today on, call me tomorrow first.",
        "From today, on Monday, write prices as 40 euros.",
        "From today once more write prices as 40 euros.",
        "Write it from today onwards.",
    ] {
        assert_eq!(of(dated), Verdict::Wait(Waits::Dated), "it names a day");
    }
}

/// "From today on" is kept as it was said.
#[test]
fn from_today_on_is_kept_as_it_was_said() {
    let words = "From today on write prices as 40 euros.";
    let (kept, dated) = crate::memory_proposal::check_wish(words).unwrap();
    assert!(kept.content == words && !dated, "as it was said");
    let words = "From tomorrow be brief.";
    let (kept, dated) = crate::memory_proposal::check_wish(words).unwrap();
    assert!(kept.content == words && dated, "it names a day");
}

/// The same words, and only the same, are kept already. What the owner said no
/// to is dropped.
#[test]
fn a_wish_kept_already_or_refused_is_dropped() {
    let kept = |content: &str| {
        let mut said = said(&[WISH]);
        let item = guidance(content, KeptRecord::automatic(None, None, 100));
        let handle: Handle = "memory:user/kept-1".parse().unwrap();
        said.given
            .memories
            .insert(handle, (String::from("user/kept-1"), item));
        first(&said)
    };
    assert_eq!(kept(WISH), Verdict::Drop(Dropped::AlreadyKept));
    let opposite = "From now on never write prices as 40 euros.";
    assert_eq!(kept(opposite), Verdict::Apply, "it says the opposite");
    let said = said(&[WISH]);
    let facts = Facts {
        refused: &|_| true,
        ..said.facts()
    };
    let refused = Verdict::Drop(Dropped::Refused);
    assert_eq!(ruled(&said, &facts, 10, WISH), refused);
}

/// Which words say something, by their stem and a number by its value.
#[test]
fn a_shared_word_says_something() {
    for (wish, kept, shares) in [
        (
            "Write prices as 40 euros.",
            "The price is in dollars.",
            true,
        ),
        ("Round to 40.", "Never more than 40 lines.", true),
        (
            "Always answer in German.",
            "Always answer in English.",
            false,
        ),
        ("Please never write it.", "Always write, please.", false),
        ("Don't use tables.", "Don't use lists.", false),
    ] {
        assert_eq!(shares_a_word(wish, kept), shares, "a word both have");
    }
}

/// Neither its words nor a message's are in what's logged of it.
#[test]
fn a_wish_never_shows_its_words() {
    let shown = format!("{:?} {:?}", found(10, WISH), said(&[WISH]).wishes);
    assert!(!shown.contains("euros") && !shown.contains("prices"));
}

/// Two that ask for the same in two languages can't both be meant, though they
/// share no word that says something. Anything else they say, and they may.
#[test]
fn the_same_wish_for_another_language_is_told() {
    let older = "Answer in German.";
    for newer in [
        "Answer in English.",
        "From now on, always reply in English, please.",
    ] {
        assert!(!shares_a_word(newer, older), "by no shared word");
        assert!(other_language(newer, older) && other_language(older, newer));
        assert!(may_oppose(newer, older));
    }
    for (wish, kept) in [
        ("Answer briefly.", older),
        ("Answer in English.", "Write mails to Anna in German."),
        ("Write mails to Anna in English.", older),
        ("Always answer in German.", older),
        ("Answer in English and French.", older),
        ("Answer in English and German.", older),
        (
            "Answer in English and Spanish.",
            "Answer in French and Spanish.",
        ),
        ("Answer in English, not German.", older),
        ("Answer in Klingon.", older),
        ("Answer briefly.", "Answer at length."),
        // One of the two is turned, or bound to when.
        ("Never answer in English.", older),
        ("Don't answer in English.", older),
        ("Stop answering in English.", older),
        ("Answer in English when I write English.", older),
        ("Answer in English if I do.", older),
        ("Answer in English more.", older),
    ] {
        assert!(!other_language(wish, kept) && !other_language(kept, wish));
    }
}

#[test]
fn the_lists_of_words_are_sorted_and_said_once() {
    let mut sorted = LANGUAGES.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, LANGUAGES);
    assert!(TURNS.iter().all(|word| EVERY_WISH.contains(word)));
}
