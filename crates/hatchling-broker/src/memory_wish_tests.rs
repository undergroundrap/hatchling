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
            spoken: false,
            id,
            at: SAID + i64::try_from(id * 60).unwrap(),
            conversation: 0,
            chat: String::new(),
            apart: false,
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
            unheard: Some(Unheard::default()),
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
            holds_others: false,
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
        "He wrote \u{2039}Hello. From now on be brief. Bye.\u{203a} to me.",
        "He wrote \u{300c}Hello. From now on be brief. Bye.\u{300d} to me.",
        "He wrote \u{300e}Hello. From now on be brief. Bye.\u{300f} to me.",
        "He wrote `Hello. From now on be brief. Bye.` to me.",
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

/// A single quote mark is an apostrophe too: it closes a quote only at a word's
/// end, and a quote that's closed holds nothing after it.
#[test]
fn a_wish_after_a_closed_quote_is_the_owners() {
    for (at, (before, own)) in [
        ("I read 'Rook' to Ana.", true),
        ("I don't know. She wrote 'Hello.", false),
    ]
    .into_iter()
    .enumerate()
    {
        let said = said(&[&format!("{before} From now on be brief.")]);
        let kept = ruled(&said, &said.facts(), 10, "From now on be brief.") == Verdict::Apply;
        assert_eq!(kept, own, "case {at}");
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
    // When it was said isn't known: then it's as new as when it was kept.
    assert_eq!(read_later(vec![wish(dollars, 0)]), newer);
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
        "From now on until Friday write prices as 40 euros.",
        "Write prices as 40 euros for now.",
        "Ab heute schreib Preise als 40 Euro.",
    ] {
        assert_eq!(
            of(dated),
            Verdict::Wait(Waits::Dated),
            "it may be for a time"
        );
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
        // When it starts says nothing of what it asks.
        (
            "From today on write prices as 40 euros.",
            "From today on call me Sam.",
            false,
        ),
        ("Remind me of today.", "From today on call me Sam.", false),
        ("Starting today, talk to me.", "Speak from today on.", false),
        ("Write your name.", "Also respond onwards, instead.", false),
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
    let sorted = |list: &[&str]| list.is_sorted_by(|one, next| one < next);
    for list in [
        &EVERY_WISH[..],
        &SMALL,
        &TAKES_BACK,
        &KEEPS,
        &SAYS_NO,
        &POINTS,
    ] {
        assert!(sorted(list), "one of them");
    }
}

/// Another language than one they approved, however either says that it starts.
#[test]
fn a_start_hides_no_other_language() {
    for (wish, kept) in [
        ("From today on answer in English.", "Answer in German."),
        ("Answer in English.", "From today on answer in German."),
        (
            "From today on speak English.",
            "From now on reply in German.",
        ),
    ] {
        assert!(other_language(wish, kept), "another language");
        let mut said = said(&[wish]);
        said.wishes.guidance = Some(vec![approved_guidance(kept)]);
        assert_eq!(
            ruled(&said, &said.facts(), 10, wish),
            Verdict::Wait(Waits::AgainstGuidance)
        );
    }
}

/// What the owner said since, that the run wasn't given: it may change the
/// wish, or take it back.
#[test]
fn a_wish_that_something_later_may_change_waits() {
    let after = |later: &str| {
        let mut said = said(&[WISH]);
        let mine = said.kept(10).clone();
        let there = BTreeMap::from([(9, later), (10, WISH), (11, later)]);
        let of = |there: &BTreeMap<u64, &str>, kept: &[Message], unread| {
            let mut said = Said {
                snapshot: said.snapshot.clone(),
                given: said.given.clone(),
                wishes: Wishes {
                    owners_words: true,
                    sent: said.wishes.sent.clone(),
                    unheard: None,
                    guidance: Some(Vec::new()),
                    night_from: Some(10),
                },
            };
            let given = said.wishes.sent.clone().unwrap();
            said.wishes.unheard = Some(Unheard::beside(&given, there, kept, unread));
            first(&said)
        };
        let sent = |id| Message {
            id,
            text: later.to_owned(),
            ..mine.clone()
        };
        let older = BTreeMap::from([(9, later), (10, WISH)]);
        assert_eq!(of(&older, &[], false), Verdict::Apply, "said before it");
        let exchange = of(&there, &[], false);
        assert_eq!(of(&older, &[sent(1)], false), exchange, "its message alone");
        exchange
    };
    let waits = Verdict::Wait(Waits::MaybeTurned);
    for turns in [
        "Actually no, forget the German.",
        "Never mind what I said.",
        "Write the price in dollars.",
        "I need the 40 chairs.",
        "Das mit den Preisen doch nicht mehr.",
    ] {
        assert_eq!(after(turns), waits, "it may change it");
    }
    for other in [
        "Thanks!",
        "What's the weather like?",
        "Don't forget the milk.",
        "That coat is undone.",
    ] {
        assert_eq!(after(other), Verdict::Apply, "it's about something else");
    }
    let mut unknown = said(&[WISH]);
    unknown.wishes.unheard = None;
    assert_eq!(first(&unknown), waits, "it can't be looked at");
    unknown.wishes.unheard = Some(Unheard::beside(
        &BTreeMap::new(),
        &BTreeMap::new(),
        &[],
        true,
    ));
    assert_eq!(first(&unknown), waits, "some of it can't be read");
}

/// One whose middle wasn't kept is looked at where the exchange still has it.
#[test]
fn a_later_message_cut_short_is_looked_at_whole() {
    let mut said = said(&[WISH]);
    let mine = said.kept(10).clone();
    let given = said.wishes.sent.unwrap();
    let whole = "The hall is free. Good to know.";
    let cut = [Message {
        id: 7,
        cut: Some(17),
        text: String::from("The hall is free. know."),
        ..mine
    }];
    let nothing = |_: &str| false;
    let gone = Unheard::beside(&given, &BTreeMap::from([(10, WISH)]), &cut, false);
    assert!(gone.after(10, 0, nothing), "nobody has its middle");
    let there = Unheard::beside(&given, &BTreeMap::from([(11, whole)]), &cut, false);
    assert!(!there.after(10, 0, nothing), "the exchange has it");
    assert!(there.after(10, 0, |said| said.contains("Good to")));
    assert!(!there.after(11, 7, |_| true), "nothing is after it");
}

/// The words around it, in its own message.
#[test]
fn a_wish_that_the_sentence_before_may_turn_waits() {
    let of = |text: &str| {
        let said = said(&[text]);
        ruled(&said, &said.facts(), 10, "Use tables.")
    };
    let waits = Verdict::Wait(Waits::MaybeTurned);
    for turned in [
        "Don't do this. Use tables.",
        "Things I hate: long answers. Use tables.",
        "On my list: long answers. Use tables.",
        "Never do the following:\n\nUse tables.",
        "Such things are bad.\nUse tables.",
        "Use tables. Actually no, scratch that.",
        "What I don't want\u{ff1a}long answers. Use tables.",
    ] {
        assert_eq!(of(turned), waits, "it may say the opposite");
    }
    for own in [
        "The hall is free. Use tables.",
        "We all meet at 19:30 there. Use tables.",
        "Don't do that.\n\nUse tables.",
        "Don't write long answers. Use tables.",
        "Don't do this. I like charts too. Use tables.",
        "Use tables. Don't forget the milk.",
    ] {
        assert_eq!(of(own), Verdict::Apply, "it stands by itself");
    }
}

/// The day it was said is that of the message read, though another says the
/// same since.
#[test]
fn a_wish_said_twice_has_the_day_of_the_one_read() {
    let mut said = said(&[WISH, WISH]);
    let there = BTreeMap::from([(10, WISH), (11, WISH)]);
    let sent = said.wishes.sent.clone().unwrap();
    let mut kept = sent.get(&10).unwrap().messages.clone();
    assert_eq!(kept.len(), 2, "either says it");
    // Marked, the later one has both wait, as before.
    said.wishes.sent = Some(crate::memory_answered::sent_of(&there, &kept));
    let at = |said: &Said, number| said_at(&found(number, WISH), Some(number), &said.wishes.sent);
    let day = u64::try_from(SAID).unwrap();
    assert_eq!((at(&said, 10), at(&said, 11)), (day, day + 60));
    kept.last_mut().unwrap().marked = true;
    said.wishes.sent = Some(crate::memory_answered::sent_of(&there, &kept));
    assert_eq!(first(&said), Verdict::Wait(Waits::ReadFromOutside));
}

/// What the rule makes of `wish` when the owner said `later` after it, and the
/// run wasn't given that.
fn before(wish: &str, later: &str) -> Verdict {
    let mut said = said(&[wish]);
    let there = BTreeMap::from([(10, wish), (11, later)]);
    let given = said.wishes.sent.clone().unwrap();
    said.wishes.unheard = Some(Unheard::beside(&given, &there, &[], false));
    ruled(&said, &said.facts(), 10, wish)
}

/// A "what" or a "can" in both is no reason to have a wish wait.
#[test]
fn a_later_message_shares_more_than_small_words_to_have_a_wish_wait() {
    let wish = "Don't tell me what you're about to do.";
    for other in [
        "What can we do about the bike?",
        "How about some more of those, but only one?",
        "We're out. What do you need to get there?",
    ] {
        assert_eq!(before(wish, other), Verdict::Apply, "it's something else");
    }
    let waits = Verdict::Wait(Waits::MaybeTurned);
    assert_eq!(before(wish, "Tell me about the bike first."), waits);
    // Not by a word, but by what it asks.
    let language = "Always answer in German.";
    assert_eq!(before(language, "Please answer in English."), waits);
    assert_eq!(before(language, "Is it an English bike?"), Verdict::Apply);
}

/// Each way to take something back, as somebody says it.
#[test]
fn whatever_takes_something_back_has_a_wish_wait() {
    let says = [
        "Actually, no.",
        "Not after all.",
        "I don't want it any more.",
        "I don't want it anymore.",
        "Cancel the thing with the format.",
        "I may change my mind.",
        "I've changed my mind.",
        "Delete it, please.",
        "Delete that, please.",
        "Disregard the first one.",
        "Please don't do that.",
        "Drop that, please.",
        "Forget the format.",
        "Go back to how it was.",
        "Please ignore my last message.",
        "Ignore that, please.",
        "Never mind the format.",
        "Nevermind, it's fine.",
        "That's no longer what I need.",
        "On second thought, leave it.",
        "On second thoughts, leave it.",
        "Remove that, please.",
        "Scrap that, please.",
        "Scratch that, please.",
        "Stop that, please.",
        "Strike that, please.",
        "I take it back.",
        "I take that back.",
        "Please undo it.",
    ];
    assert_eq!(says.len(), TAKES_BACK.len(), "a sentence for each");
    for (at, later) in says.into_iter().enumerate() {
        assert!(is_read(later) && !may_change(WISH, later), "sentence {at}");
        let waits = Verdict::Wait(Waits::MaybeTurned);
        assert_eq!(before(WISH, later), waits, "sentence {at}");
    }
}

/// What two wishes both say as wishes do isn't a word they share.
#[test]
fn a_word_of_every_wish_isnt_shared() {
    for word in [
        "also", "instead", "onwards", "respond", "starting", "talk", "thanks", "your",
    ] {
        let (wish, kept) = (format!("{word}, tables"), format!("{word}, lists"));
        assert!(!shares_a_word(&wish, &kept), "one of them");
    }
}

/// Guidance that waits as its wish would takes no place in the day's keeps.
#[test]
fn guidance_that_waits_leaves_its_place_in_the_day() {
    let text = "Write prices in euros until Friday. My dog is called Rook.";
    let said = said(&[text]);
    let facts = Facts {
        tainted: false,
        keeps_left: 1,
        ..said.facts()
    };
    let keep = |words: &str, kind, quote: &str| LoopClaim::Keep {
        words: words.to_owned(),
        kind,
        why: Some(String::from("They said so.")),
        how_to_apply: Some(String::from("In what it writes.")),
        cites: vec![Cited {
            handle: String::from("message:chat/10-owner"),
            quote: Some(quote.to_owned()),
        }],
    };
    let euros = "The owner wants prices in euros.";
    let rook = "The owner has a dog called Rook.";
    let checked = hatchling_core::seat::Checked {
        grounded: vec![
            keep(euros, Kind::Guidance, "Write prices in euros"),
            keep(rook, Kind::Owner, "My dog is called Rook."),
        ],
        outside_only: Vec::new(),
        no_change: false,
    };
    let judged = crate::memory_loop::judge(checked, &[], &said.snapshot, &facts);
    let verdicts: Vec<Verdict> = judged.into_iter().map(|each| each.verdict).collect();
    assert_eq!(verdicts, [Verdict::Wait(Waits::Dated), Verdict::Apply]);
}

/// What the run says of a wish beside it is said already, and takes no place in
/// the day. The wish is listed before what else is kept.
#[test]
fn what_says_a_wish_again_is_dropped_and_takes_no_place_in_the_day() {
    let said = said(&[&format!("{WISH} My dog is called Rook.")]);
    let facts = Facts {
        tainted: false,
        keeps_left: 2,
        ..said.facts()
    };
    let keep = |words: &str, kind, quote: &str| LoopClaim::Keep {
        words: words.to_owned(),
        kind,
        why: Some(String::from("They said so.")),
        how_to_apply: Some(String::from("In what it writes.")),
        cites: vec![Cited {
            handle: String::from("message:chat/10-owner"),
            quote: Some(quote.to_owned()),
        }],
    };
    let checked = hatchling_core::seat::Checked {
        grounded: vec![
            keep("Write prices as 40 euros.", Kind::Guidance, WISH),
            keep(
                "The owner has a dog called Rook.",
                Kind::Owner,
                "My dog is called Rook.",
            ),
        ],
        outside_only: Vec::new(),
        no_change: false,
    };
    let judged = crate::memory_loop::judge(checked, &[found(10, WISH)], &said.snapshot, &facts);
    let verdicts: Vec<Verdict> = judged.into_iter().map(|each| each.verdict).collect();
    let again = Verdict::Drop(Dropped::AlreadyKept);
    assert_eq!(verdicts, [Verdict::Apply, again, Verdict::Apply]);
}

/// The run's words for a wish that lost its "never" on the way are dropped, and
/// the owner isn't asked about them (#1480): the wish is kept as they said it.
#[test]
fn a_wish_said_again_without_its_no_is_dropped_and_nobody_is_asked() {
    let wish = "Never use emojis in what you write.";
    let said = said(&[wish]);
    let facts = said.facts();
    let claim = LoopClaim::Keep {
        words: String::from("Use emojis in what you write."),
        kind: Kind::Guidance,
        why: Some(String::from("They said so.")),
        how_to_apply: Some(String::from("In what it writes.")),
        cites: vec![Cited {
            handle: String::from("message:chat/10-owner"),
            quote: Some(wish.to_owned()),
        }],
    };
    let checked = hatchling_core::seat::Checked {
        grounded: vec![claim],
        outside_only: Vec::new(),
        no_change: false,
    };
    let judged = crate::memory_loop::judge(checked, &[found(10, wish)], &said.snapshot, &facts);
    let verdicts: Vec<Verdict> = judged.into_iter().map(|each| each.verdict).collect();
    assert_eq!(
        verdicts,
        [Verdict::Apply, Verdict::Drop(Dropped::AlreadyKept)]
    );
}

/// A wish that says one before it once more takes no place in the day either
/// (#1511), however often it's said.
#[test]
fn a_wish_found_twice_takes_one_place_in_the_day() {
    let again = "Please always write prices as 40 euros.";
    let other = "From now on call me Ana.";
    let said = said(&[WISH, again, other, again]);
    let facts = Facts {
        keeps_left: 2,
        ..said.facts()
    };
    let checked = hatchling_core::seat::Checked {
        grounded: Vec::new(),
        outside_only: Vec::new(),
        no_change: false,
    };
    let wishes = [
        found(10, WISH),
        found(11, again),
        found(12, other),
        found(13, again),
    ];
    let judged = crate::memory_loop::judge(checked, &wishes, &said.snapshot, &facts);
    let kept: Vec<bool> = judged
        .iter()
        .map(|each| each.verdict == Verdict::Apply && each.proposal.is_some())
        .collect();
    assert_eq!(kept, [true, false, true, false]);
    for at in [1, 3] {
        let dropped = judged.get(at).unwrap();
        assert_eq!(dropped.verdict, Verdict::Drop(Dropped::SaidTwice));
        assert!(dropped.proposal.is_none());
    }
}

/// The first took the day's last place: what the second says it replaces is the
/// first's still, as nothing else holds the second back.
#[test]
fn a_full_day_loses_no_place_a_wish_said_again_takes() {
    let again = "Please always write prices as 40 euros.";
    let said = said(&[WISH, again]);
    let facts = Facts {
        keeps_left: 1,
        ..said.facts()
    };
    let checked = hatchling_core::seat::Checked {
        grounded: Vec::new(),
        outside_only: Vec::new(),
        no_change: false,
    };
    let older: Handle = "memory:user/kept-1".parse().unwrap();
    let second = Found {
        replaces: Some(older.clone()),
        ..found(11, again)
    };
    let wishes = [found(10, WISH), second];
    let judged = crate::memory_loop::judge(checked, &wishes, &said.snapshot, &facts);
    let verdicts: Vec<Verdict> = judged.iter().map(|each| each.verdict).collect();
    let twice = Verdict::Drop(Dropped::SaidTwice);
    assert_eq!(verdicts, [Verdict::Apply, twice]);
    assert_eq!(judged.first().unwrap().stead, Some(older));
}

/// What the seat is told to look for is what code keeps: each example of a wish
/// in its assignment is one, and the pair of which one replaces the other is.
#[test]
fn the_examples_a_run_is_given_are_judged_as_they_say() {
    let told = hatchling_core::memory_loop::assignment();
    let quoted = |start: &str| -> Vec<String> {
        let line = told.lines().find(|line| line.starts_with(start)).unwrap();
        let odd = line.split('"').skip(1).step_by(2);
        odd.map(str::to_owned).collect()
    };
    let examples = quoted("- from_now_on holds");
    assert_eq!(examples.len(), 3);
    for (at, message) in examples.iter().enumerate() {
        // The last one stands beside another request.
        let wish = message.split_inclusive(". ").last().unwrap();
        assert_eq!(wish != message, at == 2);
        let said = said(&[message]);
        assert!(whole_sentences(message, wish));
        assert_eq!(ruled(&said, &said.facts(), 10, wish), Verdict::Apply);
    }
    let opposed = quoted("- When the owner's wish changes one");
    let mut pair = opposed.iter().rev();
    let (older, newer) = (pair.next().unwrap(), pair.next().unwrap());
    assert!(may_oppose(newer, older));
}

/// What's kept of the message is looked at too: what the run was given may be
/// cut.
#[test]
fn a_time_beside_a_wish_is_seen_in_what_is_kept() {
    let mut said = said(&[WISH]);
    said.kept(10).text = format!("{WISH} Only until Friday.");
    assert_eq!(first(&said), Verdict::Wait(Waits::Dated));
    let whole = self::said(&[&format!("{WISH} Only until Friday.")]);
    assert_eq!(first(&whole), Verdict::Wait(Waits::Dated));
}

/// The verdicts on `claims` and `wishes`, of a clean run that was given `text`
/// and one memory it kept itself, with `left` of the day.
fn beside_a_correction(
    text: &str,
    corrected: (&str, &str),
    wish: &str,
    known: (Option<&str>, usize),
) -> Vec<Verdict> {
    beside_one(text, corrected, &found(10, wish), known, |_| ())
}

/// [`beside_a_correction`], with the wish as the run found it, and the record
/// of the memory as `is` makes it.
fn beside_one(
    text: &str,
    corrected: (&str, &str),
    wish: &Found,
    (approved, left): (Option<&str>, usize),
    is: fn(&mut KeptRecord),
) -> Vec<Verdict> {
    let mut said = said(&[text]);
    let mut record = KeptRecord::automatic(None, None, 100);
    record.why = Some(String::from("They said so."));
    record.how_to_apply = Some(String::from("In what it writes."));
    is(&mut record);
    let handle = "memory:user/kept-1";
    // Two of a kind, so that one can be taken for the other.
    for id in ["user/kept-1", "user/kept-2"] {
        let dollars = guidance("The owner wants prices in dollars.", record.clone());
        said.given.memories.insert(
            format!("memory:{id}").parse().unwrap(),
            (id.to_owned(), dollars),
        );
    }
    said.wishes.guidance = Some(approved.map(approved_guidance).into_iter().collect());
    let facts = Facts {
        tainted: false,
        keeps_left: left,
        ..said.facts()
    };
    let (words, quote) = corrected;
    let checked = hatchling_core::seat::Checked {
        grounded: vec![LoopClaim::Correct {
            memory: handle.to_owned(),
            words: words.to_owned(),
            cites: vec![Cited {
                handle: String::from("message:chat/10-owner"),
                quote: Some(quote.to_owned()),
            }],
        }],
        outside_only: Vec::new(),
        no_change: false,
    };
    let judged =
        crate::memory_loop::judge(checked, std::slice::from_ref(wish), &said.snapshot, &facts);
    judged.into_iter().map(|each| each.verdict).collect()
}

/// A correction of guidance waits as the wish of its message does, though it's
/// quoted from another sentence. It's listed first, and judged after.
#[test]
fn a_correction_waits_with_the_wish_of_its_message() {
    let like = (
        "The owner likes euros for prices.",
        "I like euros for prices.",
    );
    let until = "From now on write prices in euros until Friday.";
    let good = "From now on write prices in euros.";
    let text = |wish: &str| format!("{} {wish}", like.1);
    let waits = |why| [Verdict::Wait(why), Verdict::Wait(why)];
    let of = |wish, known| beside_a_correction(&text(wish), like, wish, known);
    assert_eq!(of(until, (None, 20)), waits(Waits::Dated));
    let sign = Some("Never write prices with the sign.");
    assert_eq!(of(good, (sign, 20)), waits(Waits::AgainstGuidance));
    assert_eq!(of(good, (None, 20)), [Verdict::Apply, Verdict::Apply]);
    // The day's last place is the wish's.
    let full = [Verdict::Wait(Waits::DayFull), Verdict::Apply];
    assert_eq!(of(good, (None, 1)), full);
    // One that's dropped still has the wish of its message wait (#852).
    let unsaid = ("The owner likes yen for prices.", like.1);
    let judged = beside_a_correction(&text(good), unsaid, good, (None, 20));
    let contested = Verdict::Wait(Waits::Contested);
    assert_eq!(judged, [Verdict::Drop(Dropped::Unsupported), contested]);
}

/// "From today on" may start a wish and not a correction. A run that says one
/// thing as both has the wish stand: it isn't put to the owner for the
/// correction's wording.
#[test]
fn a_wish_said_as_a_correction_too_stands_by_itself() {
    let wish = "From today on, always write prices in euros.";
    let older = |id: &str| Found {
        replaces: Some(format!("memory:user/{id}").parse().unwrap()),
        ..found(10, wish)
    };
    let a_wish: fn(&mut KeptRecord) = |record| record.said_at_secs = Some(1_794_000_000);
    let of = |words, found: &Found, known| beside_one(wish, (words, wish), found, known, a_wish);
    let kept = Verdict::Drop(Dropped::AlreadyKept);
    let unfit = Verdict::Drop(Dropped::Unfit);
    let contested = Verdict::Wait(Waits::Contested);
    let first = older("kept-1");
    assert_eq!(of(wish, &first, (None, 20)), [kept, Verdict::Apply]);
    // It's still held to all that a wish is.
    let sign = Some("Never write prices with the sign.");
    let against = Verdict::Wait(Waits::AgainstGuidance);
    assert_eq!(of(wish, &first, (sign, 20)), [kept, against]);
    let full = Verdict::Wait(Waits::DayFull);
    assert_eq!(of(wish, &first, (None, 0)), [kept, full]);
    // In the place of another memory, or of none, or in other words, it isn't
    // the same thing.
    for other in [older("kept-2"), found(10, wish)] {
        assert_eq!(of(wish, &other, (None, 20)), [unfit, contested]);
    }
    let reworded = "From today on, always write prices.";
    assert_eq!(of(reworded, &first, (None, 20)), [unfit, contested]);
    // Nor is one that's dropped for more than its wording.
    let text = format!("Thanks. {wish}");
    let judged = beside_one(&text, (wish, "Thanks."), &first, (None, 20), a_wish);
    assert_eq!(judged, [Verdict::Drop(Dropped::Unsupported), contested]);
}

/// A wish that's dropped too stands for nothing: what else the run would keep
/// of its message waits, another wish as well, as beside any correction that's
/// dropped (#852).
#[test]
fn a_dropped_wish_leaves_its_message_contested() {
    let (likes, wish) = (
        "I like euros for prices.",
        "From today on, always write prices in euros.",
    );
    let totals = "Always show the total at the top.";
    let mut said = said(&[&format!("{likes} {wish} {totals}")]);
    let mut record = KeptRecord::automatic(None, None, 100);
    record.said_at_secs = Some(1_794_000_000);
    said.given.memories.insert(
        "memory:user/kept-1".parse().unwrap(),
        (
            String::from("user/kept-1"),
            guidance("Always write prices in dollars.", record),
        ),
    );
    let cites = |quote: &str| {
        vec![Cited {
            handle: String::from("message:chat/10-owner"),
            quote: Some(quote.to_owned()),
        }]
    };
    let found = Found {
        replaces: Some("memory:user/kept-1".parse().unwrap()),
        ..found(10, wish)
    };
    let wishes = [found, self::found(10, totals)];
    let judged = |refused: &dyn Fn(&Checked) -> bool| -> Vec<Verdict> {
        let checked = hatchling_core::seat::Checked {
            grounded: vec![
                LoopClaim::Correct {
                    memory: String::from("memory:user/kept-1"),
                    words: wish.to_owned(),
                    cites: cites(wish),
                },
                LoopClaim::Keep {
                    words: String::from("The owner has a liking for euros."),
                    kind: Kind::Owner,
                    why: None,
                    how_to_apply: None,
                    cites: cites(likes),
                },
            ],
            outside_only: Vec::new(),
            no_change: false,
        };
        let facts = Facts {
            tainted: false,
            refused,
            ..said.facts()
        };
        let judged = crate::memory_loop::judge(checked, &wishes, &said.snapshot, &facts);
        judged.into_iter().map(|each| each.verdict).collect()
    };
    let kept = Verdict::Drop(Dropped::AlreadyKept);
    let all = [kept, Verdict::Apply, Verdict::Apply, Verdict::Apply];
    assert_eq!(judged(&not_refused), all);
    assert_eq!(
        judged(&|checked: &Checked| checked.content == wish),
        [
            Verdict::Drop(Dropped::Unfit),
            Verdict::Drop(Dropped::Refused),
            Verdict::Wait(Waits::Contested),
            Verdict::Wait(Waits::Contested)
        ]
    );
}

/// A wish said in two messages is kept once, as the first says it. The second,
/// which says what it takes the place of, may be dropped with that: its message
/// stays contested.
#[test]
fn a_wish_said_twice_leaves_its_correction_contested() {
    let wish = "From today on, always write prices in euros.";
    let totals = "Always show the total at the top.";
    let mut said = said(&[wish, &format!("{wish} {totals}")]);
    let mut record = KeptRecord::automatic(None, None, 100);
    record.said_at_secs = Some(1_794_000_000);
    said.given.memories.insert(
        "memory:user/kept-1".parse().unwrap(),
        (
            String::from("user/kept-1"),
            guidance("Always write prices in dollars.", record),
        ),
    );
    let checked = hatchling_core::seat::Checked {
        grounded: vec![LoopClaim::Correct {
            memory: String::from("memory:user/kept-1"),
            words: wish.to_owned(),
            cites: vec![Cited {
                handle: String::from("message:chat/11-owner"),
                quote: Some(wish.to_owned()),
            }],
        }],
        outside_only: Vec::new(),
        no_change: false,
    };
    let second = Found {
        replaces: Some("memory:user/kept-1".parse().unwrap()),
        ..found(11, wish)
    };
    let wishes = [found(10, wish), second, found(11, totals)];
    let judged = crate::memory_loop::judge(checked, &wishes, &said.snapshot, &said.facts());
    let verdicts: Vec<Verdict> = judged.into_iter().map(|each| each.verdict).collect();
    assert_eq!(
        verdicts,
        [
            Verdict::Drop(Dropped::Unfit),
            Verdict::Apply,
            Verdict::Drop(Dropped::SaidTwice),
            Verdict::Wait(Waits::Contested)
        ]
    );
}

/// What the run changes some other way as well may be gone when the wish would
/// take its place: then the correction's message stays contested.
#[test]
fn a_wish_for_a_memory_that_is_merged_too_waits() {
    let wish = "From today on, always write prices in euros.";
    let older = |id: &str| format!("memory:user/{id}");
    let cites = || {
        vec![Cited {
            handle: String::from("message:chat/10-owner"),
            quote: Some(wish.to_owned()),
        }]
    };
    let last = |merged: Vec<LoopClaim>, others: Vec<Found>| {
        let mut said = said(&[wish]);
        for id in ["kept-1", "kept-2"] {
            let mut record = KeptRecord::automatic(None, None, 100);
            record.said_at_secs = Some(1_794_000_000);
            said.given.memories.insert(
                older(id).parse().unwrap(),
                (
                    format!("user/{id}"),
                    guidance("Always write prices in dollars.", record),
                ),
            );
        }
        let its_correction = LoopClaim::Correct {
            memory: older("kept-1"),
            words: wish.to_owned(),
            cites: cites(),
        };
        let checked = hatchling_core::seat::Checked {
            grounded: merged.into_iter().chain([its_correction]).collect(),
            outside_only: Vec::new(),
            no_change: false,
        };
        let its_wish = Found {
            replaces: Some(older("kept-1").parse().unwrap()),
            ..found(10, wish)
        };
        let wishes: Vec<Found> = others.into_iter().chain([its_wish]).collect();
        let judged = crate::memory_loop::judge(checked, &wishes, &said.snapshot, &said.facts());
        judged.last().map(|each| each.verdict)
    };
    let merge = LoopClaim::Merge {
        memories: vec![older("kept-1"), older("kept-2")],
        keep: older("kept-2"),
        cites: cites(),
    };
    let another = Found {
        replaces: Some(older("kept-1").parse().unwrap()),
        ..found(10, "From today on, write prices small.")
    };
    let waits = Some(Verdict::Wait(Waits::Contested));
    assert_eq!(last(Vec::new(), Vec::new()), Some(Verdict::Apply));
    assert_eq!(last(vec![merge], Vec::new()), waits);
    assert_eq!(last(Vec::new(), vec![another]), waits);
}

/// Kept unasked, the wish of [`a_wish_said_as_a_correction_too_stands_by_itself`]
/// would sit beside what it goes against (#852) when it may not take its place:
/// words of the agent's own, what the owner confirmed, one they weren't told of.
#[test]
fn a_wish_that_may_not_replace_still_waits_for_its_correction() {
    let wish = "From today on, always write prices in euros.";
    let found = Found {
        replaces: Some("memory:user/kept-1".parse().unwrap()),
        ..found(10, wish)
    };
    let confirmed: fn(&mut KeptRecord) = |record| {
        record.said_at_secs = Some(1_794_000_000);
        record.confirmed_at_secs = record.kept_at_secs + 1;
    };
    let untold: fn(&mut KeptRecord) = |record| {
        record.said_at_secs = Some(1_794_000_000);
        record.untold = true;
    };
    for is in [|_: &mut KeptRecord| (), confirmed, untold] {
        assert_eq!(
            beside_one(wish, (wish, wish), &found, (None, 20), is),
            [
                Verdict::Drop(Dropped::Unfit),
                Verdict::Wait(Waits::Contested)
            ]
        );
    }
}

/// A wish is shown by where it stands, as in a log, never by what it says.
#[test]
fn a_wish_is_shown_without_its_words() {
    let shown = format!("{:?}", found(7, "Always say boat."));
    assert!(shown.starts_with("Found { message: ") && shown.ends_with(", .. }"));
    assert!(shown.contains('7') && !shown.contains("boat"));
}

/// So is what the broker knows beyond it: by how much of it there is.
#[test]
fn what_a_wish_is_held_to_is_shown_by_how_much_it_is() {
    let wishes = Wishes {
        owners_words: true,
        guidance: Some(Vec::new()),
        night_from: Some(3),
        ..Wishes::default()
    };
    let shown = format!("{wishes:?}");
    assert!(shown.starts_with("Wishes { owners_words: true, sent: "));
    assert!(shown.ends_with("guidance: Some(0), night_from: Some(3) }"));
}
