//! #1494: the answer to an earlier message is the one it was given, or there's
//! none, and a forget reaches it. What was said is in no assertion's output.

use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
use hatchling_vault::fault::{Step, fail_from, fail_next, fail_no_more};

use super::super::said::{self, Said, tests::new};
use super::super::side::SideChats;
use super::super::tests::{kept, kept_running};
use super::*;
use crate::conversation_taint::Before;
use crate::in_flight::Note;
use crate::said::tests::Owner;

const ASKS: &str = "Who's my dentist?";
const SAYS: &str = "Dr. Ames, on Main Street.";
const STAYS: &str = "The hall is free.";
const RUN: &str = "run-0123456789abcdef01234567";
const SERVER: &str = "api.example:443";

/// Keeps an exchange of `talk`, one the run `run` answered.
fn answered(
    store: &ConversationStore<'_>,
    talk: &mut Conversation,
    (user, assistant): (&str, &str),
    run: Option<&str>,
) {
    let (user, assistant) = (user.to_owned(), assistant.to_owned());
    talk.push(ChatExchange { user, assistant }, &Bounds::LEAST);
    let done = store.keep_if(|| true, talk, run, None, Some(SERVER));
    assert!(done.unwrap());
}

/// Keeps `text` as a message of `chat`'s.
fn sent(said: &Said<'_>, chat: &str, text: &str) -> Message {
    let new = said::New { chat, ..new(text) };
    let id = said.keep(&new, || true, || 0).unwrap().unwrap();
    said.get(&[id]).unwrap().pop().unwrap()
}

/// What tells whose an answer is, of every message kept now.
fn of_all(store: &ConversationStore<'_>) -> Talks {
    Talks::of(&store.said().read().unwrap(), |_| true)
}

/// What `store` says was answered to `message`: `it`, when that's `text`.
fn gives(store: &ConversationStore<'_>, message: &Message, text: &str) -> &'static str {
    let read = store.said().read().unwrap();
    gives_beside(store, message, &read, text)
}

/// [`gives`], to a search that read `read` some time before.
fn gives_beside(
    store: &ConversationStore<'_>,
    message: &Message,
    read: &Read,
    text: &str,
) -> &'static str {
    match store.answer_to(message, &Talks::of(read, |_| true)) {
        Ok(Some(answer)) if answer.text == text => "it",
        Ok(Some(_)) => "another",
        Ok(None) => "none",
        Err(_) => "can't be told",
    }
}

/// An answer comes with where it's from, whichever chat's store is asked, and
/// is found by each message its run was given.
#[test]
fn an_answer_comes_with_where_its_from() {
    let (config, _scratch, key) = kept("answer-from");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    answered(&store, &mut talk, ("Hello.", "Hi."), None);
    let first = sent(&said, MAIN, ASKS);
    let more = sent(&said, MAIN, "And where?");
    let both = format!("{ASKS}\n\nAnd where?");
    assert_eq!(gives(&store, &first, SAYS), "none", "not answered yet");
    answered(&store, &mut talk, (&both, SAYS), None);
    let answer = store.answer_to(&first, &of_all(&store)).unwrap().unwrap();
    assert!(answer.number == 1 && answer.text == SAYS && !answer.tainted);
    assert_eq!(answer.server.as_deref(), Some(SERVER));
    let shown = format!("{answer:?}");
    assert!(!shown.contains("Ames"), "what it says is in no log");
    assert_eq!(gives(&store, &more, SAYS), "it");
    store.taint_if(|| true).unwrap();
    let side = store.beside(Some(String::from("side")));
    let from_there = side.answer_to(&first, &of_all(&store)).unwrap().unwrap();
    assert!(from_there.tainted && from_there.text == SAYS);
    // One kept before servers were, or by a run that named none.
    talk.push(
        ChatExchange {
            user: STAYS.to_owned(),
            assistant: String::from("Yes."),
        },
        &Bounds::LEAST,
    );
    store.keep_if(|| true, &talk, None, None, None).unwrap();
    let last = sent(&said, MAIN, STAYS);
    let last = store.answer_to(&last, &of_all(&store)).unwrap().unwrap();
    assert_eq!((last.number, last.server), (2, None));
}

/// What's shown of an answer says which it is, by its number and its length,
/// and never a word of it.
#[test]
fn an_answer_is_shown_by_its_number_and_length() {
    let answer = Answer {
        number: 7,
        text: SAYS.to_owned(),
        tainted: true,
        server: None,
    };
    let line = format!("{answer:?}");
    let expected = format!(
        "Answer {{ number: 7, tainted: true, bytes: {}, .. }}",
        SAYS.len()
    );
    assert!(line == expected, "it's shown another way");
}

/// A conversation the owner left has no answer, and the same words sent in the
/// next one don't bring that one's.
#[test]
fn a_conversation_left_has_no_answer() {
    let (config, _scratch, key) = kept("answer-left");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let before = sent(&said, MAIN, ASKS);
    answered(&store, &mut Conversation::default(), (ASKS, SAYS), None);
    assert_eq!(gives(&store, &before, SAYS), "it");
    store.start_new(|| {}).unwrap();
    assert_eq!(gives(&store, &before, SAYS), "none");
    let now = sent(&said, MAIN, ASKS);
    answered(
        &store,
        &mut Conversation::default(),
        (ASKS, "Nobody."),
        None,
    );
    assert_eq!(gives(&store, &before, SAYS), "none");
    assert_eq!(gives(&store, &now, "Nobody."), "it");
}

/// The same sent twice in a conversation: which answer is whose can't be told,
/// answered twice or once. Sent in another chat, it says nothing of this one.
#[test]
fn one_of_two_alike_is_never_guessed() {
    for many in 1..=2 {
        let (config, _scratch, key) = kept(&format!("answer-alike-{many}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        let first = sent(&said, MAIN, ASKS);
        answered(&store, &mut talk, (ASKS, SAYS), None);
        sent(&said, "side", ASKS);
        assert_eq!(gives(&store, &first, SAYS), "it", "another chat's");
        let second = sent(&said, MAIN, &format!("{ASKS}\n\nPlease."));
        if many == 2 {
            let again = format!("{ASKS}\n\nPlease.");
            answered(&store, &mut talk, (&again, "As I said."), None);
            assert_eq!(gives(&store, &second, "As I said."), "it", "it says more");
        }
        assert_eq!(gives(&store, &first, SAYS), "can't be told", "{many}");
    }
}

/// One whose message was never kept is known of only by its exchange: with two
/// that have the message in them, which is its own can't be told.
#[test]
fn one_alike_that_was_never_kept_is_known_of_by_its_answer() {
    let (config, _scratch, key) = kept("answer-alike-never-kept");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let first = sent(&said, MAIN, ASKS);
    answered(&store, &mut talk, (ASKS, SAYS), None);
    assert_eq!(gives(&store, &first, SAYS), "it");
    answered(&store, &mut talk, (ASKS, "As I said."), None);
    assert_eq!(gives(&store, &first, SAYS), "can't be told");
}

/// "Go on" sent twice and answered once: the answer is given to neither,
/// though the search that found the first didn't have the second: it came
/// since, or its page can't be read, as it looked or now.
#[test]
fn one_alike_that_a_search_didnt_have_is_known_of() {
    let (config, _scratch, key) = kept("answer-alike-unread");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let first = sent(&said, MAIN, "Go on.");
    answered(&store, &mut talk, ("Go on.", SAYS), None);
    let early = said.read().unwrap();
    assert_eq!(gives_beside(&store, &first, &early, SAYS), "it");
    // With the first page unread, the second message starts another.
    let page = |number: u8| config.scheduler.conversation.join(format!("said-{number}"));
    let breaks = |number| {
        let whole = std::fs::read(page(number)).unwrap();
        std::fs::write(page(number), b"broken").unwrap();
        whole
    };
    let whole = breaks(0);
    sent(&said, MAIN, "Go on.");
    std::fs::write(page(0), whole).unwrap();
    let beside = |read: &Read| gives_beside(&store, &first, read, SAYS);
    assert_eq!(beside(&early), "can't be told", "it came since");
    breaks(1);
    assert_eq!(beside(&early), "can't be told", "it can't be read now");
    let late = said.read().unwrap();
    assert!(late.unread && late.messages.len() == 1);
    assert_eq!(beside(&late), "can't be told", "it couldn't be read");
    // One page that couldn't, and none came since.
    std::fs::remove_file(page(1)).unwrap();
    assert_eq!(beside(&early), "it");
    assert_eq!(beside(&late), "can't be told");
    // It came since, and its page is gone, with one after it.
    let whole = breaks(0);
    sent(&said, MAIN, "Go on.");
    breaks(1);
    sent(&said, MAIN, STAYS);
    std::fs::remove_file(page(1)).unwrap();
    std::fs::write(page(0), whole).unwrap();
    assert!(page(2).exists());
    assert_eq!(beside(&early), "can't be told", "there's a gap");
}

/// A search read every message up to the newest: only what came after that one
/// is read again as an answer is looked for.
#[test]
fn only_what_came_since_the_search_is_read_again() {
    let (config, _scratch, keys) = kept("answer-came-since");
    let store = ConversationStore::of(&config, &keys).unwrap();
    let said = Said::of(&config, &keys).unwrap();
    let again = |talks: &Talks| said.since(talks.next).unwrap().len();
    assert_eq!(again(&Talks::default()), 0);
    for text in [ASKS, STAYS, ASKS] {
        sent(&said, MAIN, text);
    }
    let talks = of_all(&store);
    assert_eq!(again(&talks), 0);
    sent(&said, MAIN, STAYS);
    assert_eq!(again(&talks), 1);
}

/// With a page damaged for good, one that says the same may be on it. It can't
/// when a message of an earlier conversation there comes after the page, or
/// when the chat was opened later than the message after it was sent: not at
/// the same second. Nor can it be told of a conversation the search didn't
/// read.
#[test]
fn a_damaged_page_may_have_one_alike() {
    let (config, _scratch, keys) = kept_running("answer-damaged-page");
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let id = SideChats::at_start(&config, &keys, &hub)
        .open("a")
        .unwrap()
        .id;
    let store = ConversationStore::of(&config, &keys).unwrap();
    let said = Said::of(&config, &keys).unwrap();
    let page = |number: u8| config.scheduler.conversation.join(format!("said-{number}"));
    sent(&said, MAIN, STAYS);
    store.start_new(|| {}).unwrap();
    let whole = std::fs::read(page(0)).unwrap();
    std::fs::write(page(0), b"broken").unwrap();
    sent(&said, MAIN, ASKS);
    std::fs::write(page(0), whole).unwrap();
    std::fs::write(page(1), b"broken").unwrap();
    let asked = sent(&said, MAIN, ASKS);
    assert!(page(2).exists());
    answered(&store, &mut Conversation::default(), (ASKS, SAYS), None);
    let read = said.read().unwrap();
    assert!(read.unread && read.messages.len() == 2);
    assert_eq!(gives(&store, &asked, SAYS), "can't be told", "it's on it");

    let side = store.beside(Some(id.clone()));
    let first = sent(&said, &id, ASKS);
    side.note_given(|| true, false, ASKS).unwrap();
    answered(&side, &mut Conversation::default(), (ASKS, SAYS), None);
    let opened = side.opened_at().unwrap().unwrap();
    for (after, expected) in [(opened - 1, "it"), (opened, "can't be told")] {
        let mut read = said.read().unwrap();
        for message in &mut read.messages {
            message.at = after;
        }
        assert_eq!(gives_beside(&store, &first, &read, SAYS), expected);
    }

    std::fs::remove_file(page(1)).unwrap();
    let mut read = Read {
        messages: said.read().unwrap().messages,
        ..Read::default()
    };
    let beside = |read: &Read| gives_beside(&store, &asked, read, SAYS);
    let mut later = asked.clone();
    (later.id, later.conversation) = (first.id + 1, asked.conversation + 1);
    read.messages.push(later);
    assert_eq!(beside(&read), "can't be told", "not one it read");
}

/// The middle of a long message isn't kept, and may say what another does: an
/// exchange with one that was cut in it is no other's. The long one's own
/// answer is found by its start.
#[test]
fn one_that_was_cut_may_say_the_same() {
    let (config, _scratch, key) = kept("answer-cut");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let hall = sent(&said, MAIN, STAYS);
    answered(&store, &mut talk, (STAYS, "Yes."), None);
    let kept = format!("{ASKS}\n\u{2026}\nThanks.");
    let cut = said::New {
        cut: Some(ASKS.len()),
        ..new(&kept)
    };
    let cut = said.keep(&cut, || true, || 0).unwrap().unwrap();
    let cut = said.get(&[cut]).unwrap().pop().unwrap();
    let whole = format!("{ASKS}\n\nGo on.\n\nThanks.");
    answered(&store, &mut talk, (&whole, SAYS), None);
    assert_eq!(gives(&store, &cut, SAYS), "it");
    let short = sent(&said, MAIN, "Go on.");
    assert_eq!(gives(&store, &short, SAYS), "can't be told");
    assert_eq!(gives(&store, &hall, "Yes."), "it", "it isn't in that one");
}

/// Which conversation is open isn't known beside exchanges that another
/// version kept: whose they are can't be told. With none, there's no answer.
#[test]
fn an_unknown_conversation_isnt_no_answer() {
    let (config, _scratch, key) = kept("answer-unknown");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let asked = sent(&said, MAIN, ASKS);
    let open = config.scheduler.conversation.join("said-open");
    let before = std::fs::read(&open).unwrap();
    for text in [ASKS, STAYS, "Hello."] {
        answered(&store, &mut talk, (text, SAYS), None);
    }
    assert_eq!(gives(&store, &asked, SAYS), "it");
    std::fs::write(&open, &before).unwrap();
    assert_eq!(gives(&store, &asked, SAYS), "can't be told");
    store.start_new(|| {}).unwrap();
    std::fs::write(&open, &before).unwrap();
    assert_eq!(gives(&store, &asked, SAYS), "none");
}

/// An exchange of which one message was deleted answers no other, and nor does
/// any while a deletion of them all isn't finished.
#[test]
fn an_exchange_passed_over_gives_no_answer() {
    let (config, _scratch, key) = kept("answer-passed");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let first = sent(&said, MAIN, ASKS);
    sent(&said, MAIN, "And where?");
    let both = format!("{ASKS}\n\nAnd where?");
    answered(&store, &mut talk, (&both, SAYS), None);
    let other = sent(&said, MAIN, STAYS);
    // It says the other's words: a message that's deleted goes with its own
    // exchange alone.
    let quotes = "You wrote:\n\nAnd where?";
    answered(&store, &mut talk, (STAYS, quotes), None);
    said.forget(|message| message.text == "And where?").unwrap();
    assert_eq!(gives(&store, &first, SAYS), "none");
    assert_eq!(gives(&store, &other, quotes), "it");
    // Its note alone covers them, as when the rest wasn't written.
    let vault = store.vault().unwrap();
    store.begin_going(&vault, None).unwrap();
    assert_eq!(gives(&store, &other, quotes), "none");
}

/// What was said in a side chat while it was kept separate has no answer for
/// any other, once it shares either; one whose own entry doesn't say from where
/// on it does has none, and one whose entry is damaged can't be told.
#[test]
fn a_side_chat_gives_none_from_while_it_was_separate() {
    let (config, _scratch, keys) = kept_running("answer-apart");
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let opened = SideChats::at_start(&config, &keys, &hub).open("a").unwrap();
    let main = ConversationStore::of(&config, &keys).unwrap();
    let side = main.beside(Some(opened.id.clone()));
    let said = Said::of(&config, &keys).unwrap();
    let mut talk = Conversation::default();
    let apart = sent(&said, &opened.id, ASKS);
    side.note_given(|| true, true, ASKS).unwrap();
    answered(&side, &mut talk, (ASKS, SAYS), None);
    assert_eq!(gives(&main, &apart, SAYS), "none", "separate");
    side.start_afresh().unwrap();
    let since = sent(&said, &opened.id, STAYS);
    side.note_given(|| true, false, STAYS).unwrap();
    answered(&side, &mut talk, (STAYS, "It is."), None);
    assert_eq!(gives(&main, &apart, SAYS), "none", "it shares since");
    assert_eq!(gives(&main, &since, "It is."), "it");
    // Its message was sent while it was separate, whatever its run was.
    let marked = Message {
        apart: true,
        ..since.clone()
    };
    assert_eq!(gives(&main, &marked, "It is."), "none");
    let given = config
        .scheduler
        .conversation
        .join(format!("{}-given-from", opened.id));
    std::fs::write(&given, b"broken").unwrap();
    assert_eq!(gives(&main, &since, "It is."), "can't be told");
    std::fs::remove_file(&given).unwrap();
    assert_eq!(gives(&main, &since, "It is."), "none");
}

/// Whatever of it is damaged or lost, or fails to be read at any step, is told
/// apart from there being no answer, and gives none.
#[test]
fn what_cant_be_read_isnt_no_answer() {
    let of = |name: &str, damage: &dyn Fn(&std::path::Path)| {
        let (config, _scratch, key) = kept(&format!("answer-unread-{name}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        let asked = sent(&said, MAIN, ASKS);
        answered(&store, &mut talk, (ASKS, SAYS), None);
        answered(&store, &mut talk, (STAYS, "Yes."), None);
        assert_eq!(gives(&store, &asked, SAYS), "it");
        damage(&config.scheduler.conversation);
        gives(&store, &asked, SAYS)
    };
    // `user-1` is another exchange's: it may be the message's too.
    for entry in ["index", "said-open", "user-0", "user-1", "assistant-0"] {
        let breaks = |at: &std::path::Path| std::fs::write(at.join(entry), b"broken").unwrap();
        assert_eq!(of(entry, &breaks), "can't be told", "{entry}");
    }
    let gone = |at: &std::path::Path| std::fs::remove_file(at.join("said-open")).unwrap();
    assert_eq!(of("gone", &gone), "can't be told");
    let (config, _scratch, key) = kept("answer-unread-step");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let asked = sent(&said, MAIN, ASKS);
    assert_eq!(gives(&store, &asked, SAYS), "none", "nothing's kept yet");
    answered(&store, &mut Conversation::default(), (ASKS, SAYS), None);
    let talks = of_all(&store);
    let mut steps = 0;
    loop {
        fail_from(Step::Read, steps, 2);
        let answer = store.answer_to(&asked, &talks);
        if !fail_no_more() {
            assert!(answer.unwrap().is_some());
            break;
        }
        assert!(answer.is_err(), "read {steps}");
        steps += 1;
    }
    assert!(steps >= 5, "{steps} reads");
}

/// Forgets what says `word`, in every chat `of` says.
fn forgets(said: &Said<'_>, word: &'static str, of: &dyn Fn(&str) -> bool) {
    said.forget_what_says(|_| false, move |said| said.contains(word), of)
        .unwrap();
}

/// Whether the memory loop reads exchanges in which the owner said `texts`, in
/// order, and no others.
fn loop_reads(store: &ConversationStore<'_>, texts: &[&str]) -> bool {
    let read = store.for_loop().unwrap();
    let said = read.iter().map(|(_, read)| read.exchange.user.as_str());
    said.eq(texts.iter().copied())
}

/// A memory that's forgotten and that only an answer says: the answer isn't
/// given after, though a search had just found it, and the memory loop reads it
/// neither in the conversation nor once it's set aside. The rest stays.
#[test]
fn a_forget_reaches_what_only_an_answer_says() {
    let (config, _scratch, key) = kept("answer-forgot");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let asked = sent(&said, MAIN, ASKS);
    answered(&store, &mut talk, (ASKS, SAYS), None);
    let other = sent(&said, MAIN, STAYS);
    answered(&store, &mut talk, (STAYS, "Yes."), None);
    assert!(loop_reads(&store, &[ASKS, STAYS]));
    forgets(&said, "Ames", &|_| false);
    assert_eq!(gives(&store, &asked, SAYS), "it", "of other chats alone");
    forgets(&said, "Ames", &|_| true);
    assert_eq!(said.read().unwrap().messages.len(), 2, "neither says it");
    assert_eq!(gives(&store, &asked, SAYS), "none");
    assert_eq!(gives(&store, &other, "Yes."), "it");
    assert!(loop_reads(&store, &[STAYS]));
    // 0.13.0 opens neither with a field more, and this one is as it was.
    let vault = store.vault().unwrap();
    let noted: serde_json::Value = ConversationStore::read_whole(&vault, "said-open")
        .unwrap()
        .unwrap();
    let known = ["talk", "next", "kept", "begins", "gone", "shut", "run"];
    let fields = noted.as_object().unwrap();
    assert!(fields.keys().all(|field| known.contains(&field.as_str())));
    store.start_new(|| {}).unwrap();
    assert!(loop_reads(&store, &[STAYS]), "set aside after");

    answered(&store, &mut Conversation::default(), (ASKS, SAYS), None);
    store.start_new(|| {}).unwrap();
    assert!(loop_reads(&store, &[STAYS, ASKS]), "set aside before");
    forgets(&said, "Ames", &|_| true);
    assert!(loop_reads(&store, &[STAYS]));
    let at = &config.scheduler.conversation;
    let left = (0..4).any(|slot| at.join(format!("aside-assistant-{slot}")).exists() && slot != 1);
    assert!(!left, "its words are gone from the disk");
}

/// A run at work as a memory is forgotten may answer with it. Its exchange is
/// passed over when either side says something that was forgotten meanwhile,
/// each of two as well, and read when neither does. A forget in other chats, or
/// of a message, leaves it be, and none reaches the next.
#[test]
fn a_forget_reaches_the_answer_of_a_run_at_work() {
    let every: &dyn Fn(&str) -> bool = &|_| true;
    let others: &dyn Fn(&str) -> bool = &|_| false;
    let whole = || Note::new(RUN, ASKS, 100);
    for (how, note, words, of, answer, goes) in [
        ("answer", whole(), ["Ames"].as_slice(), every, SAYS, true),
        ("neither", whole(), &["Ames"], every, "Nobody.", false),
        ("elsewhere", whole(), &["Ames"], others, SAYS, false),
        ("nothing", whole(), &[], every, SAYS, false),
        ("first", whole(), &["Ames", "hall"], every, SAYS, true),
        ("second", whole(), &["Ames", "hall"], every, STAYS, true),
        (
            "none of two",
            whole(),
            &["Ames", "hall"],
            every,
            "Nobody.",
            false,
        ),
        (
            "asked",
            Note::unplaced(RUN),
            &["dentist"],
            every,
            "Nobody.",
            true,
        ),
        (
            "not asked",
            Note::unplaced(RUN),
            &["hall"],
            every,
            SAYS,
            false,
        ),
    ] {
        let (config, _scratch, key) = kept(&format!("answer-at-work-{}", how.replace(' ', "-")));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        store.begin_in_flight(&note, || false).unwrap();
        let asked = sent(&said, MAIN, ASKS);
        for word in words {
            forgets(&said, word, of);
        }
        answered(&store, &mut talk, (ASKS, answer), Some(RUN));
        let expected = if goes { "none" } else { "it" };
        assert_eq!(gives(&store, &asked, answer), expected, "{how}");
        assert_eq!(loop_reads(&store, &[]), goes, "{how}");
        let next = sent(&said, MAIN, STAYS);
        answered(&store, &mut talk, (STAYS, SAYS), None);
        assert_eq!(gives(&store, &next, SAYS), "it", "{how}: after");
    }
}

/// A forget that isn't for a chat looks at nothing there: an exchange that
/// doesn't read just then is read as before once it does.
#[test]
fn a_forget_in_other_chats_passes_nothing_over() {
    let (config, _scratch, key) = kept("answer-elsewhere");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let asked = sent(&said, MAIN, ASKS);
    answered(&store, &mut Conversation::default(), (ASKS, SAYS), None);
    let entry = config.scheduler.conversation.join("user-0");
    let whole = std::fs::read(&entry).unwrap();
    std::fs::write(&entry, b"broken").unwrap();
    forgets(&said, "Ames", &|_| false);
    std::fs::write(&entry, whole).unwrap();
    assert_eq!(gives(&store, &asked, SAYS), "it");
    assert!(loop_reads(&store, &[ASKS]));
}

/// An answer that doesn't read as a memory is forgotten may say it, and may
/// read again later: it's passed over. As a message is deleted it isn't looked
/// at.
#[test]
fn an_answer_that_doesnt_read_goes_with_a_forget() {
    for (is_memory, left) in [(true, "none"), (false, "it")] {
        let (config, _scratch, key) = kept(&format!("answer-unread-{is_memory}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = Conversation::default();
        let asked = sent(&said, MAIN, ASKS);
        answered(&store, &mut talk, (ASKS, SAYS), None);
        sent(&said, MAIN, STAYS);
        answered(&store, &mut talk, (STAYS, "Yes."), None);
        let entry = config.scheduler.conversation.join("assistant-0");
        let whole = std::fs::read(&entry).unwrap();
        std::fs::write(&entry, b"broken").unwrap();
        if is_memory {
            forgets(&said, "Ames", &|_| true);
        } else {
            said.forget(|message| message.text == STAYS).unwrap();
        }
        std::fs::write(&entry, whole).unwrap();
        assert_eq!(gives(&store, &asked, SAYS), left, "{is_memory}");
    }
}

fn answer(tainted: bool) -> Answer {
    Answer {
        number: 0,
        text: SAYS.to_owned(),
        tainted,
        server: None,
    }
}

/// A run given an answer from a conversation that read from outside has read
/// from outside, and so has its conversation, on the disk before the run is
/// given it: a restart after it ended finds it so. One from a clean one marks
/// nothing.
#[test]
fn an_answer_marks_the_run_its_given_to() {
    let owner = Owner::new("answer-marks");
    let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
    let cell = owner.sends("reads", "What did you say in the other chat?");
    let marks = |tainted| answer(tainted).mark(&owner.config, &owner.key, &cell);
    marks(false).unwrap();
    assert!(crate::conversation_taint::clean(&cell));
    assert!(!store.tainted().unwrap());
    // One that can't be written down isn't given, and marks nothing yet.
    fail_next(Step::Rename);
    assert!(marks(true).is_err() && fail_no_more());
    assert!(crate::conversation_taint::clean(&cell));
    marks(true).unwrap();
    assert!(!crate::conversation_taint::clean(&cell));
    assert!(store.tainted().unwrap());
    let before = crate::conversation_taint::before(&cell);
    assert!(matches!(before, Before::Read { answers: true, .. }));
    assert!(crate::conversation_taint::ended(&cell), "it ends so");
    assert!(store.tainted().unwrap());
}

/// The owner may start a new conversation while a run of the last one works:
/// what that reads marks the run, and not the new one. A run that isn't one of
/// a chat's is given nothing.
#[test]
fn an_answer_marks_no_conversation_but_the_runs_own() {
    let owner = Owner::new("answer-marks-own");
    let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
    let cell = owner.sends("reads", "What did you say in the other chat?");
    owner.new_conversation();
    let marks = |cell| answer(true).mark(&owner.config, &owner.key, cell);
    marks(&cell).unwrap();
    assert!(!crate::conversation_taint::clean(&cell));
    assert!(!store.tainted().unwrap());
    assert!(marks("run-answer-of-no-chat").is_err());
}
