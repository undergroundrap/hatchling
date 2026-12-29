//! WO-081: what the owner said is kept in the conversation's store, across
//! conversations, whatever stops it. No message is in an assertion's output.

use hatchling_core::ui::{SaidOp, SaidResult};
use hatchling_vault::{MasterKey, SealedVault, Secret, Store};

use super::*;
use crate::conversation_store::tests::kept;
use crate::in_flight::Note;

/// What the tests' messages say: no other bytes hold it.
const WORDS: &str = "zorgvuldig-zq";

pub(in crate::conversation_store) const fn new(text: &str) -> New<'_> {
    New {
        spoken: false,
        chat: "",
        at: 100,
        to: Some("api.example:443"),
        apart: false,
        marked: false,
        cut: None,
        text,
    }
}

fn keep(said: &Said<'_>, new: &New<'_>) -> u64 {
    said.keep(new, || true, || 0).unwrap().unwrap()
}

fn vault<'k>(config: &Config, key: &'k MasterKey) -> Entries<'k> {
    SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION)
        .unwrap()
        .into()
}

fn plant(config: &Config, key: &MasterKey, name: &str, bytes: &[u8]) {
    let secret = Secret::new(bytes.to_vec()).unwrap();
    vault(config, key)
        .store(&name.parse().unwrap(), &secret)
        .unwrap();
}

fn ids(read: &Read) -> Vec<u64> {
    read.messages.iter().map(|message| message.id).collect()
}

/// A page's worth of text, or a little less than half of one.
fn long() -> String {
    "word ".repeat(2600)
}

/// A message stays past new conversations and a restart, with its day,
/// place and server; a new conversation counts it as an earlier one's, and
/// one sent before that, given to a run after, as its own.
#[test]
fn a_message_stays_past_its_conversation() {
    let (config, _scratch, key) = kept("said-stays");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    assert!(said.read().unwrap() == Read::default(), "it differs");
    keep(&said, &new("one"));
    store.start_new(|| {}).unwrap();
    let marked = New {
        spoken: false,
        apart: false,
        marked: true,
        cut: Some(2),
        chat: "side",
        to: None,
        at: 200,
        text: "two",
    };
    keep(&said, &marked);
    keep(&said, &new("three"));
    // Sent in the last conversation, and given to a run in this one. A side
    // chat counts its own conversations: it's in its first.
    said.keep(&new("late"), || true, || 1).unwrap().unwrap();
    // As after a restart: another's store, nothing in memory.
    let read = Said::of(&config, &key).unwrap().read().unwrap();
    assert!(!read.unread);
    let kept: Vec<_> = read
        .messages
        .iter()
        .map(|message| (message.id, message.at, message.conversation))
        .collect();
    assert_eq!(kept, [(0, 100, 0), (1, 200, 0), (2, 100, 1), (3, 100, 0)]);
    let [first, second, ..] = read.messages.as_slice() else {
        unreachable!("four were kept");
    };
    assert!(first.text == "one" && first.chat.is_empty() && first.cut.is_none());
    assert_eq!(
        (first.to.as_str(), first.marked),
        ("api.example:443", false)
    );
    assert!(second.text == "two" && second.chat == "side");
    assert_eq!((second.to.as_str(), second.marked), ("", true));
    assert_eq!(second.cut, Some(2));
}

/// None is kept when the owner turned it off as it was being, or for a
/// conversation they deleted what they wrote in, sent there late.
#[test]
fn a_late_message_isnt_kept_where_the_owner_said_no() {
    let (config, _scratch, key) = kept("said-late");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    assert_eq!(said.keep(&new("no"), || false, || 0), Ok(None));
    assert_eq!(said.pages(), Ok(Vec::new()));
    keep(&said, &new("one"));
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(said.keep(&new("late"), || true, || 1), Ok(None));
    assert!(said.keep(&new("now"), || true, || 0).unwrap().is_some());
}

/// "Delete what I wrote in this one" with nothing kept yet: what's sent
/// late in it still isn't kept.
#[test]
fn an_empty_conversation_deleted_stays_deleted() {
    let (config, _scratch, key) = kept("said-empty-deleted");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    store.start_new(|| {}).unwrap();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(said.keep(&new("late"), || true, || 1), Ok(None));
}

/// The second choice at "New conversation" deletes what was written in the
/// one that ends, in that chat, and nothing of any other.
#[test]
fn a_new_conversation_may_delete_what_was_written_in_the_last() {
    let (config, _scratch, key) = kept("said-goes");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let before = keep(&said, &new("before"));
    store.start_new(|| {}).unwrap();
    keep(&said, &new("this"));
    let side = keep(
        &said,
        &New {
            chat: "side",
            ..new("side")
        },
    );
    keep(&said, &new("this too"));
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.unread), (2, false));
    assert_eq!(ids(&said.read().unwrap()), [before, side]);
    let after = keep(&said, &new("after"));
    store.start_new(|| {}).unwrap();
    assert_eq!(ids(&said.read().unwrap()), [before, side, after]);
}

/// Another chat's own conversation of the same number stays.
#[test]
fn a_new_conversation_deletes_nothing_of_another_chat() {
    let (config, _scratch, key) = kept("said-goes-here");
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new("this"));
    let side = New {
        chat: "side",
        ..new("side")
    };
    let side = keep(&said, &side);
    let store = ConversationStore::of(&config, &key).unwrap();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(ids(&said.read().unwrap()), [side]);
}

/// What was set aside of it for the memory loop goes too, and none of
/// the conversations before it, whether or not messages are kept.
#[test]
fn a_new_conversation_may_let_go_of_what_was_set_aside() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation, MAX_EXCHANGES};
    let (config, _scratch, key) = kept("said-aside-long");
    let store = ConversationStore::of(&config, &key).unwrap();
    let talk = |many: usize| {
        let mut conversation = Conversation::default();
        for at in 0..many {
            let exchange = ChatExchange {
                user: format!("number {at}"),
                assistant: String::from("Yes."),
            };
            conversation.push(exchange, &Bounds::LEAST);
            let done = store.keep_if(|| true, &conversation, None, None, None);
            assert!(done.unwrap());
        }
    };
    talk(3);
    store.start_new(|| {}).unwrap();
    talk(MAX_EXCHANGES + 5);
    assert_eq!(store.for_loop().unwrap().len(), MAX_EXCHANGES + 8);
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(store.for_loop().unwrap().len(), 3);
}

const GOES: &str = "The car is a Fiat.";

const STAYS: &str = "The dentist is on Friday.";

const RUN: &str = "run-0123456789abcdef0123456789abcdef";

/// Keeps `user` as one more message and exchange of `talk`, the
/// conversation open, as a run that answers it does.
fn answers(
    store: &ConversationStore<'_>,
    said: &Said<'_>,
    talk: &mut hatchling_core::conversation::Conversation,
    user: &str,
) {
    keep(said, &new(user));
    answered(store, talk, user, None);
}

/// Keeps `user` as an exchange the run `run` answered.
fn answered(
    store: &ConversationStore<'_>,
    talk: &mut hatchling_core::conversation::Conversation,
    user: &str,
    run: Option<&str>,
) {
    let exchange = hatchling_core::conversation::ChatExchange {
        user: user.to_owned(),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
    assert!(store.keep_if(|| true, talk, run, None, None).unwrap());
}

/// Whether the memory loop reads exchanges in which the owner said `texts`,
/// in order, and no others.
fn loop_reads(store: &ConversationStore<'_>, texts: &[&str]) -> bool {
    let read = store.for_loop().unwrap();
    read.len() == texts.len()
        && read
            .iter()
            .zip(texts)
            .all(|((_, read), text)| read.exchange.user == *text)
}

/// Each way of deleting a message reaches its exchange wherever it waits
/// for the memory loop: set aside, in the conversation open, and still
/// being answered. The loop reads it at no time after, and the rest as
/// before.
#[test]
fn a_message_deleted_never_reaches_the_memory_loop() {
    type Way = fn(&Said<'_>) -> Result<(), String>;
    let ways: [(Way, &[&str]); 4] = [
        (
            |said| said.forget(|message| message.text == GOES).map(drop),
            &[STAYS],
        ),
        // Not kept as a message, as one that held a secret isn't.
        (
            |said| {
                said.forget_what_says(|_| false, |said| said.contains(GOES), &|_| true)
                    .map(drop)
            },
            &[STAYS],
        ),
        (|said| said.forget_chat(MAIN).map(drop), &[]),
        (|said| said.clear(), &[]),
    ];
    for (nth, (way, left)) in ways.into_iter().enumerate() {
        for place in ["aside", "open", "answered"] {
            let (config, _scratch, key) = kept(&format!("said-loop-{nth}-{place}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            let said = Said::of(&config, &key).unwrap();
            let mut talk = hatchling_core::conversation::Conversation::default();
            answers(&store, &said, &mut talk, STAYS);
            if place == "answered" {
                keep(&said, &new(GOES));
                let note = Note::new(RUN, GOES, 100);
                store.begin_in_flight(&note, || false).unwrap();
                way(&said).unwrap();
                // Noted again, as the run goes on.
                store.begin_in_flight(&note, || false).unwrap();
                answered(&store, &mut talk, GOES, Some(RUN));
            } else {
                answers(&store, &said, &mut talk, GOES);
                if place == "aside" {
                    store.start_new(|| {}).unwrap();
                    assert!(loop_reads(&store, &[STAYS, GOES]), "{nth} {place}");
                }
                way(&said).unwrap();
            }
            assert!(loop_reads(&store, left), "{nth} {place}");
            // Nor once the conversation ends.
            store.start_new(|| {}).unwrap();
            assert!(loop_reads(&store, left), "{nth} {place}: set aside");
        }
    }
}

/// The note of a run at work may not say all the owner wrote to it: its
/// message isn't noted yet, or was cut to fit, or so was one it was given
/// after, or one is only counted. A deletion then takes the exchange it will
/// make for its own, and one beside a note that says all of it doesn't.
#[test]
fn a_run_whose_note_may_say_more_goes_too() {
    let long = format!("{}{GOES}", "word ".repeat(12_000));
    let given = |messages: &[&str]| {
        let mut note = Note::new(RUN, "Hello.", 100);
        note.give(
            &messages
                .iter()
                .map(|text| String::from(*text))
                .collect::<Vec<_>>(),
        );
        note
    };
    let notes = [
        ("unplaced", Note::unplaced(RUN), false),
        ("cut", Note::new(RUN, &long, 100), false),
        ("given, cut", given(&[&long]), false),
        // The first takes all the room there is.
        (
            "counted",
            given(&[&"w".repeat(48 * 1024 - 10), GOES]),
            false,
        ),
        ("whole", given(&["And then?"]), true),
    ];
    for (how, note, stays) in notes {
        let said_it = std::iter::once(&note.said)
            .chain(&note.given)
            .any(|said| said.contains(GOES));
        assert!(!said_it, "{how}");
        assert_eq!(note.ungiven > 0, how == "counted", "{how}");
        let (config, _scratch, key) = kept(&format!("said-note-{how}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        keep(&said, &new(GOES));
        store.begin_in_flight(&note, || false).unwrap();
        said.forget(|message| message.text == GOES).unwrap();
        answered(&store, &mut talk, STAYS, Some(RUN));
        let expected: &[&str] = if stays { &[STAYS] } else { &[] };
        assert!(loop_reads(&store, expected), "{how}");
        // It's that one alone.
        answered(&store, &mut talk, GOES, None);
        let expected: &[&str] = if stays { &[STAYS, GOES] } else { &[GOES] };
        assert!(loop_reads(&store, expected), "{how}: after");
    }
}

/// An exchange that can't be read as a message is deleted may be its: the
/// loop reads it at no time after either, should it read again.
#[test]
fn an_exchange_that_doesnt_read_goes_too() {
    for (place, entry) in [("aside", "aside-user-0"), ("open", "user-0")] {
        let (config, _scratch, key) = kept(&format!("said-loop-unread-{place}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        answers(&store, &said, &mut talk, GOES);
        answers(&store, &said, &mut talk, STAYS);
        if place == "aside" {
            store.start_new(|| {}).unwrap();
        }
        let path = config.scheduler.conversation.join(entry);
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"broken").unwrap();
        said.forget(|message| message.text == GOES).unwrap();
        std::fs::write(&path, whole).unwrap();
        assert!(loop_reads(&store, &[STAYS]), "{place}");
    }
}

/// One of several messages an exchange is of is enough: what the owner said
/// in it can't be read in part.
#[test]
fn an_exchange_goes_with_any_of_its_messages() {
    let message = |text: &str, cut| Message {
        spoken: false,
        id: 0,
        at: 0,
        conversation: 0,
        chat: String::new(),
        to: String::new(),
        apart: false,
        marked: false,
        cut,
        text: text.to_owned(),
    };
    let one = message(GOES, None);
    let long = format!("{GOES}\n\n\u{2026}\n\nThe end.");
    let cut = message(&long, Some(GOES.len()));
    let of = |said: &str| (one.is_in(said), cut.is_in(said));
    assert_eq!(of(GOES), (true, true));
    assert_eq!(of(&format!("{STAYS}\n\n{GOES}\n\n{STAYS}")), (true, true));
    assert_eq!(of(&format!("{GOES} Yes.")), (false, true), "goes on");
    assert_eq!(of(&format!("No: {GOES}")), (false, false));
    assert_eq!(of(STAYS), (false, false));
    assert!(!message(" ", None).is_in(" "));
    // What a search gave of it, or all of it.
    let gave = |held: &str| (one.gave(held), cut.gave(held));
    assert_eq!(gave("car is"), (true, true));
    assert_eq!(gave("\u{2026}The end."), (false, true));
    assert_eq!(gave(&format!("{GOES} And more.")), (false, true));
    assert_eq!(gave(STAYS), (false, false));
    assert_eq!(gave("\u{2026}"), (false, false));
}

/// The words of a deleted message held in the conversation go with it, and
/// the conversation counts as one that read from outside from then on:
/// what was said with them can't be told apart any more. Others stay.
#[test]
fn what_is_held_of_a_deleted_message_goes_too() {
    let (config, _scratch, key) = kept("said-held");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let one = keep(&said, &new(GOES));
    let hold = |words: &str| store.hold_if(|| true, words).unwrap();
    let has = |words: &[&str]| store.held_words().unwrap() == words;
    hold("car is a Fiat");
    hold("Somebody else's.");
    said.forget(|message| message.id == one + 7).unwrap();
    assert!(has(&["car is a Fiat", "Somebody else's."]));
    assert_eq!(store.tainted(), Ok(false));
    said.forget(|message| message.id == one).unwrap();
    assert!(has(&["Somebody else's."]));
    assert_eq!(store.tainted(), Ok(true));
    said.clear().unwrap();
    assert!(has(&[]));
    // Some that don't read may be of any: they go.
    plant(&config, &key, "held-words", b"{");
    said.forget(|_| false).unwrap();
    assert!(has(&[]));
}

/// Where the open conversation began isn't known of one from before
/// messages were kept: "delete what I wrote in this one" deletes what's
/// surely of it, keeps what earlier ones set aside, and says there's some.
#[test]
fn a_conversation_from_before_deletes_only_what_is_surely_its_own() {
    for older in [true, false] {
        let (config, _scratch, key) = kept(&format!("said-from-before-{older}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        if older {
            answered(&store, &mut talk, STAYS, None);
            store.start_new(|| {}).unwrap();
            talk = hatchling_core::conversation::Conversation::default();
        }
        answered(&store, &mut talk, "Before the update.", None);
        for noted in ["said-open", "said-noted", "said-list"] {
            // Nothing was noted by a version from before.
            let _ = std::fs::remove_file(config.scheduler.conversation.join(noted));
        }
        answers(&store, &said, &mut talk, GOES);
        let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
        assert_eq!((gone.messages, gone.maybe), (1, older));
        let stays: &[&str] = if older { &[STAYS] } else { &[] };
        assert!(loop_reads(&store, stays), "{older}");
        // The next one's start is known.
        let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
        assert!(!gone.maybe && loop_reads(&store, stays));
    }
}

/// Once another version has kept exchanges, which conversation is open is
/// counted on past every one a message is kept of: deleting what's written
/// after takes none of theirs, and the owner is told some may be.
#[test]
fn a_conversation_whose_number_is_lost_is_none_of_the_kept_ones() {
    let (config, _scratch, key) = kept("said-number-lost");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new("first"));
    store.start_new(|| {}).unwrap();
    keep(&said, &new("last"));
    let opened = vault(&config, &key);
    let index = ConversationStore::read_index(&opened).unwrap().unwrap();
    let went_on = Index {
        next: index.next + 1,
        ..index
    };
    ConversationStore::write_index(&opened, &went_on).unwrap();
    // None is kept late for one of theirs either.
    assert_eq!(said.keep(&new("late"), || true, || 1), Ok(None));
    keep(&said, &new(GOES));
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.maybe), (1, true));
    let read = said.read().unwrap();
    let texts: Vec<&str> = read
        .messages
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert!(texts == ["first", "last"], "it differs");
}

/// Whatever write of a new conversation's start fails, a later "delete what
/// I wrote in this one" deletes what was written in the one open, and
/// nothing of any before it.
#[test]
fn a_start_that_fails_part_way_leaves_messages_where_they_were_written() {
    use hatchling_vault::fault::{Step, fail_nth};
    let mut failed = 0;
    for before in [Before::Stays, Before::Goes] {
        for step in [Step::TempWrite, Step::DirSync] {
            for nth in 0..14 {
                let name = format!("said-fails-{before:?}-{step:?}-{nth}");
                let (config, _scratch, key) = kept(&name);
                let store = ConversationStore::of(&config, &key).unwrap();
                let said = Said::of(&config, &key).unwrap();
                let mut talk = hatchling_core::conversation::Conversation::default();
                let first = keep(&said, &new("first"));
                store.start_new(|| {}).unwrap();
                answers(&store, &said, &mut talk, "last");
                store.hold_if(|| true, "Somebody else's.").unwrap();
                fail_nth(step, nth);
                let held = [String::from("The next one's.")];
                let started = store.start_new_with(|| {}, before, &held).is_ok();
                fail_nth(step, usize::MAX);
                failed += usize::from(!started);
                // Until it starts, what's held in the last one still is, or
                // it counts as one that read from outside.
                let holds = store.held_words().unwrap() == ["Somebody else's."];
                assert!(started || holds || store.tainted().unwrap(), "{name}");
                keep(&said, &new("next"));
                store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
                let last = started && before == Before::Stays;
                let left = said.read().unwrap().messages;
                let texts: Vec<&str> = left.iter().map(|message| message.text.as_str()).collect();
                let expected: &[&str] = if last { &["first", "last"] } else { &["first"] };
                assert!(texts == expected, "{name}, started: {started}");
                assert_eq!(left.first().map(|message| message.id), Some(first));
            }
        }
    }
    assert!((12..50).contains(&failed), "{failed}");
}

/// The store isn't locked while a deletion looks through the messages: one
/// sent meanwhile is kept at once, and looked at too before any goes.
#[test]
fn a_message_sent_while_a_deletion_looks_isnt_missed() {
    let (config, _scratch, key) = kept("said-meanwhile");
    let said = Said::of(&config, &key).unwrap();
    for text in [GOES, STAYS] {
        keep(&said, &new(text));
    }
    let (sent, meanwhile) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let mut first = true;
        let gone = said.forget(|message| {
            if std::mem::take(&mut first) {
                let (sent, config, key) = (sent.clone(), &config, &key);
                scope.spawn(move || {
                    let said = Said::of(config, key).unwrap();
                    keep(&said, &new(GOES));
                    keep(&said, &new(STAYS));
                    sent.send(()).unwrap();
                });
                let kept = meanwhile.recv_timeout(std::time::Duration::from_secs(20));
                assert!(kept.is_ok(), "it waited for the deletion");
            }
            message.text == GOES
        });
        assert_eq!(gone.unwrap().messages, 2);
    });
    assert_eq!(ids(&said.read().unwrap()), [1, 3]);
}

/// What's looked at before the store is locked isn't read again once it is,
/// and what came meanwhile is looked at then: of the conversation deleted
/// each message goes, and the one after an unnoted one is still counted past
/// all.
#[test]
fn what_was_looked_at_ahead_is_whole_with_what_came_since() {
    let ends = |store: &ConversationStore<'_>, opened: &Entries<'_>, ahead: Ahead| {
        let last = ConversationStore::index_or_new(opened).unwrap();
        let next = last.next + 1;
        let going = (Before::Goes, ahead);
        store.another_said(opened, &last, next, going).unwrap()
    };
    for noted in [true, false] {
        for early in [true, false] {
            let how = format!("noted: {noted}, early: {early}");
            let (config, _scratch, key) = kept(&format!("said-ahead-{noted}-{early}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            let said = Said::of(&config, &key).unwrap();
            for _ in 0..2 {
                keep(&said, &new(&long()));
            }
            store.start_new(|| {}).unwrap();
            keep(&said, &new(&long()));
            keep(&said, &new(GOES));
            assert_eq!(said.pages().unwrap(), [0, 1]);
            let opened = vault(&config, &key);
            let open = config.scheduler.conversation.join("said-open");
            if !noted {
                std::fs::remove_file(&open).unwrap();
            }
            let ahead = said.ahead(MAIN, true);
            assert_eq!(ahead.of, noted.then_some(1), "{how}");
            assert_eq!(ahead.last, Some(1), "{how}");
            if !early {
                // One more comes, and with nothing noted it's counted.
                keep(&said, &new(GOES));
                // And one sent in the one before, which stays.
                said.keep(&new(STAYS), || true, || 1).unwrap();
                // So does one of another chat, in its second too.
                let side = New {
                    chat: "side",
                    ..new(STAYS)
                };
                let its = ConversationStore::of(&config, &key).unwrap();
                let its = its.in_chat(Some(String::from(side.chat)));
                its.start_new(|| {}).unwrap();
                keep(&said, &side);
            }
            // Read again, the page of the first would be one that can't be.
            plant(&config, &key, "said-0", b"{");
            let gone = ends(&store, &opened, ahead);
            let went = match (noted, early) {
                (true, true) => 2,
                (true, false) => 3,
                (false, true) => 0,
                (false, false) => 1,
            };
            assert_eq!((gone.messages, gone.unread), (went, false), "{how}");
        }
    }
}

/// What was kept since a read is that alone: never the last one read again,
/// and none that came is left out.
#[test]
fn what_is_kept_since_a_read_is_that_alone() {
    let (config, _scratch, key) = kept("said-since");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..3 {
        keep(&said, &new(STAYS));
    }
    let read = said.read().unwrap();
    let next = read.messages.last().unwrap().id + 1;
    assert!(said.since(next).unwrap().is_empty(), "none came");
    let came = [keep(&said, &new(GOES)), keep(&said, &new(STAYS))];
    let since = said.since(next).unwrap();
    let since: Vec<u64> = since.iter().map(|message| message.id).collect();
    assert_eq!(since, came);
}

/// Which conversation is open, when that isn't noted, is counted past each
/// message looked at ahead and each that came since.
#[test]
fn a_conversation_not_noted_is_counted_past_what_came_since() {
    let (config, _scratch, key) = kept("said-ahead-counted");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..2 {
        keep(&said, &new(&long()));
    }
    // The newest page has none of this chat's.
    let text = long();
    let side = New {
        chat: "side",
        ..new(&text)
    };
    keep(&said, &side);
    std::fs::remove_file(config.scheduler.conversation.join("said-open")).unwrap();
    let ahead = said.ahead(MAIN, false);
    let opened = vault(&config, &key);
    let counted = |pages: &[u64]| Said::first_talk(&opened, pages, MAIN, &ahead).number;
    assert_eq!(counted(&said.pages().unwrap()), 1);
    keep(&said, &new(GOES));
    assert_eq!(said.pages().unwrap(), [0, 1]);
    assert_eq!(counted(&[0, 1]), 2);
}

/// What was looked at of one conversation says nothing of the next, begun
/// meanwhile: all is looked at again.
#[test]
fn what_was_looked_at_ahead_is_of_its_conversation_alone() {
    let (config, _scratch, key) = kept("said-ahead-other");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new(STAYS));
    let ahead = said.ahead(MAIN, true);
    assert_eq!(ahead.found.go.len(), 1);
    store.start_new(|| {}).unwrap();
    // A page that came since, and can't be read, is told.
    plant(&config, &key, "said-1", b"{");
    keep(&said, &new(GOES));
    let opened = vault(&config, &key);
    let last = ConversationStore::index_or_new(&opened).unwrap();
    let going = (Before::Goes, ahead);
    let gone = store
        .another_said(&opened, &last, last.next + 1, going)
        .unwrap();
    assert_eq!((gone.messages, gone.unread), (1, true));
    assert!(
        said.read()
            .unwrap()
            .messages
            .iter()
            .all(|kept| kept.text == STAYS)
    );
    let of = |ended| {
        let found = Found {
            go: said.read().unwrap().messages,
            next: 9,
            unread: false,
        };
        let ahead = Ahead {
            of: Some(3),
            last: Some(5),
            found,
        };
        let found = ahead.found_of(ended);
        (found.go.len(), found.next)
    };
    // The last one a message was sent in, when it isn't the one noted, may
    // have messages that weren't found: it looks at all of them again.
    assert_eq!(
        [of(3), of(4), of(5), of(6)],
        [(1, 9), (0, 0), (0, 0), (0, 9)]
    );
}

/// A page that goes while a deletion looks through them isn't one that
/// couldn't be read.
#[test]
fn a_page_deleted_while_a_deletion_looks_isnt_unread() {
    let (config, _scratch, key) = kept("said-meanwhile-gone");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..4 {
        keep(&said, &new(&long()));
    }
    assert!(said.pages().unwrap().len() > 1);
    let (done, meanwhile) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let mut first = true;
        let gone = said.forget(|_| {
            if std::mem::take(&mut first) {
                let (done, config, key) = (done.clone(), &config, &key);
                scope.spawn(move || {
                    Said::of(config, key).unwrap().clear().unwrap();
                    done.send(()).unwrap();
                });
                let gone = meanwhile.recv_timeout(std::time::Duration::from_secs(20));
                assert!(gone.is_ok(), "it waited for the deletion");
            }
            true
        });
        let gone = gone.unwrap();
        assert_eq!((gone.messages, gone.unread), (0, false));
    });
}

/// Deleting a chat deletes what was written in it, and nothing else.
#[test]
fn a_deleted_chats_messages_go() {
    let (config, _scratch, key) = kept("said-chat");
    let said = Said::of(&config, &key).unwrap();
    let main = keep(&said, &new("main"));
    for chat in ["side", "other", "side"] {
        keep(&said, &New { chat, ..new(chat) });
    }
    assert_eq!(said.forget_chat("side").unwrap().messages, 2);
    let read = said.read().unwrap();
    assert_eq!(ids(&read), [main, main + 2]);
}

/// Messages go in pages of at most an entry each, a deleted one's number is
/// never another's, and one asked for goes whole.
#[test]
fn pages_fill_and_numbers_are_never_given_twice() {
    let (config, _scratch, key) = kept("said-pages");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    let given: Vec<u64> = (0..5).map(|_| keep(&said, &new(&text))).collect();
    assert_eq!(given, [0, 1, 1024, 1025, 2048]);
    let gone = said.forget(|message| message.id == 1025 || message.id == 2048);
    let two = Gone {
        messages: 2,
        ..Gone::default()
    };
    assert_eq!(gone.unwrap(), two);
    assert_eq!(keep(&said, &new("next")), 2049);
    let read = said.read().unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1, 1024, 2049], false));
    // None left of a page: it isn't taken for one that was lost.
    said.forget(|message| message.id == 1024).unwrap();
    assert!(!said.read().unwrap().unread);
    // Not even once all went.
    said.clear().unwrap();
    assert_eq!(said.pages(), Ok(Vec::new()));
    assert!(said.read().unwrap() == Read::default(), "it differs");
    assert_eq!(keep(&said, &new("again")), 3 * NUMBERS);
}

/// A page takes as many messages as it has numbers, and no more.
#[test]
fn a_page_ends_with_its_numbers() {
    let (config, _scratch, key) = kept("said-numbers");
    let said = Said::of(&config, &key).unwrap();
    let full = Page {
        next: NUMBERS - 1,
        said: Vec::new(),
    };
    plant(&config, &key, "said-0", &Said::encoded(&full).unwrap());
    plant(&config, &key, LIST, br#"{"next":0}"#);
    assert_eq!(keep(&said, &new("last")), NUMBERS - 1);
    assert_eq!(keep(&said, &new("next")), NUMBERS);
    assert_eq!(said.pages(), Ok(vec![0, 1]), "in the next page");
}

/// Past the most pages the oldest go, first, and that's said; numbers that
/// went aren't taken for ones lost.
#[test]
fn past_the_most_the_oldest_go_first() {
    let (config, _scratch, key) = kept("said-full");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    let first = keep(&said, &new(&text));
    // As if a year had filled it: the last page's number stands for them.
    // Only that one is near its bound: the others are short, as each is
    // sealed once and opened many times.
    let page = |id, text: &str| {
        let kept = Page {
            next: 1,
            said: vec![Message {
                spoken: false,
                id,
                at: i64::try_from(id).unwrap(),
                conversation: 0,
                chat: String::new(),
                to: String::new(),
                apart: false,
                marked: false,
                cut: None,
                text: String::from(text),
            }],
        };
        Said::encoded(&kept).unwrap()
    };
    for number in 1..1023 {
        plant(
            &config,
            &key,
            &page_name(number),
            &page(number * NUMBERS, "It rained."),
        );
    }
    plant(
        &config,
        &key,
        &page_name(1023),
        &page(1023 * NUMBERS, &text),
    );
    // What the app is told of it: whether some went, and since when they're
    // there.
    let told = || {
        let op = SaidOp::List {
            find: None,
            after: None,
        };
        let listed = crate::said_ops::handle(&config, &key, &op);
        let SaidResult::Listed { full, since, .. } = listed else {
            unreachable!("not a list");
        };
        (full, since)
    };
    assert_eq!(said.full(), Ok(false));
    let read = said.read().unwrap();
    assert_eq!(ids(&read).first(), Some(&first));
    assert_eq!(told(), (false, read.messages.first().map(|first| first.at)));
    keep(&said, &new(&text));
    assert_eq!(
        said.pages().unwrap().len(),
        PAGES,
        "there's room in the last"
    );
    keep(&said, &new(&text));
    let read = said.read().unwrap();
    assert_eq!(said.pages().unwrap().len(), PAGES);
    assert_eq!(ids(&read).first(), Some(&NUMBERS));
    assert_eq!((said.full(), read.unread), (Ok(true), false));
    let since = i64::try_from(NUMBERS).unwrap();
    assert_eq!(told(), (true, Some(since)), "since the oldest left");
    said.clear().unwrap();
    assert_eq!(said.full(), Ok(false));
}

/// A page that doesn't open or decode, or is missing between two others,
/// is said to be; the rest is read, kept and deleted still, and what's
/// unread is left as it is.
#[test]
fn what_cant_be_read_is_said_to_be() {
    let (config, _scratch, key) = kept("said-unread");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    for _ in 0..6 {
        keep(&said, &new(&text));
    }
    let whole = b"not a page";
    plant(&config, &key, "said-1", whole);
    let read = said.read().unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1, 2048, 2049], true));
    let before = said.read_before(2049, 1).unwrap();
    assert_eq!((ids(&before), before.unread), (vec![2048], false));
    let all = said.read_before(2049, 1 << 20).unwrap();
    assert_eq!((ids(&all), all.unread), (vec![0, 1, 2048], true));
    let gone = said.forget(|message| message.id == 0).unwrap();
    assert_eq!((gone.messages, gone.unread), (1, true));
    let left = vault(&config, &key).fetch(&"said-1".parse().unwrap());
    assert!(left.unwrap().as_bytes() == whole, "left as it was");
    ConversationStore::remove(&vault(&config, &key), "said-1").unwrap();
    assert!(said.read().unwrap().unread, "missing between two");
    // The last one unread: the next message starts another.
    plant(&config, &key, "said-2", whole);
    assert_eq!(keep(&said, &new("next")), 3 * NUMBERS);
    // Another key opens none: that's an error, not nothing.
    let other = MasterKey::generate().unwrap();
    let read = Said::of(&config, &other).unwrap().read();
    assert!(read.is_err() || read.is_ok_and(|read| read.unread && read.messages.is_empty()));
    said.clear().unwrap();
    assert!(
        said.read().unwrap() == Read::default(),
        "read or not, all go"
    );
}

/// A list lost, broken, or that no key here opens loses no message, and
/// keeps none from being kept or deleted: no number is given twice, which
/// conversation is open isn't its to say, and the owner is told, once.
#[test]
fn a_broken_list_starts_again() {
    for broken in [None, Some(b"{".as_slice()), Some(br#"{"next":1,"x":2}"#)] {
        let (config, _scratch, key) = kept("said-list");
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        keep(&said, &new("one"));
        store.start_new(|| {}).unwrap();
        keep(&said, &new("two"));
        match broken {
            Some(bytes) => plant(&config, &key, LIST, bytes),
            None => ConversationStore::remove(&vault(&config, &key), LIST).unwrap(),
        }
        assert_eq!(keep(&said, &new("three")), 2);
        assert!(said.take_healed() && !said.take_healed(), "said once");
        // The first conversation's stays.
        store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
        assert_eq!(ids(&said.read().unwrap()), [0]);
    }
}

/// As above, of one sealed with another key, as after a copy between two
/// computers: deleting all works, a new conversation starts, and the next
/// message is kept.
#[test]
fn a_list_that_doesnt_open_blocks_nothing() {
    let (config, _scratch, key) = kept("said-list-shut");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let root = &config.scheduler.conversation;
    let breaks = || {
        let mut sealed = std::fs::read(root.join(LIST)).unwrap();
        *sealed.last_mut().unwrap() ^= 1;
        std::fs::write(root.join(LIST), sealed).unwrap();
    };
    keep(&said, &new("one"));
    breaks();
    said.clear().unwrap();
    assert!(said.take_healed());
    assert!(said.pages().unwrap().is_empty());
    keep(&said, &new("two"));
    breaks();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert!(ids(&said.read().unwrap()).is_empty());
    keep(&said, &new("three"));
    assert!(said.take_healed());
    // One that can't be read for now is an error: nothing starts again.
    std::fs::remove_file(root.join(LIST)).unwrap();
    std::fs::create_dir(root.join(LIST)).unwrap();
    assert!(said.keep(&new("four"), || true, || 0).is_err());
    assert!(!said.take_healed());
}

/// A stop between the list and the page, or before the oldest went, leaves
/// a store that goes on: nothing lost, nothing given twice.
#[test]
fn a_stop_between_two_writes_loses_nothing() {
    let (config, _scratch, key) = kept("said-stop");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    keep(&said, &new(&text));
    keep(&said, &new(&text));
    // The list says the next page is there, and it isn't yet.
    let list = List {
        next: 1,
        full: false,
    };
    Said::write_list(&vault(&config, &key), &list).unwrap();
    assert!(!said.read().unwrap().unread);
    assert_eq!(keep(&said, &new(&text)), NUMBERS);
    // The page is there, and the list doesn't say so.
    let list = List { next: 0, ..list };
    Said::write_list(&vault(&config, &key), &list).unwrap();
    keep(&said, &new(&text));
    assert_eq!(keep(&said, &new(&text)), 2 * NUMBERS);
}

/// Nothing a message says is on the disk in clear, nor in what's written
/// when one is shown for debugging: which it is, and how long, are.
#[test]
fn no_word_is_on_the_disk_in_clear_or_in_a_debug_form() {
    let (config, scratch, key) = kept("said-clear");
    let said = Said::of(&config, &key).unwrap();
    let sent = new(WORDS);
    keep(&said, &sent);
    let read = said.read().unwrap();
    let shown = format!("{sent:?}{read:?}");
    assert!(!shown.contains(WORDS));
    assert!(
        shown
            == "New { marked: false, bytes: 13, .. }\
                Read { messages: [Message { id: 0, marked: false, bytes: 13, .. }], unread: false, lost: None }",
        "a debug form doesn't say which message it is"
    );
    let mut folders = vec![scratch.0.clone()];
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
            let found = bytes
                .windows(WORDS.len())
                .any(|part| part == WORDS.as_bytes());
            assert!(!found, "{}", path.display());
        }
    }
    assert!(files > 1);
}

/// What the memory loop still has of the last conversation goes with what
/// the owner wrote in it, and what's set aside of earlier ones stays.
#[test]
fn deleting_what_was_written_reaches_what_is_set_aside_of_it() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
    let (config, _scratch, key) = kept("said-aside");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let talk = |user: &str| {
        let mut conversation = Conversation::default();
        let exchange = ChatExchange {
            user: user.to_owned(),
            assistant: String::from("Yes."),
        };
        conversation.push(exchange, &Bounds::LEAST);
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, None)
                .unwrap()
        );
        keep(&said, &new(user));
    };
    talk("first");
    store.start_new(|| {}).unwrap();
    talk("second");
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    let left = store.for_loop().unwrap();
    assert_eq!(left.len(), 1);
    assert!(
        left.first().unwrap().1.exchange.user == "first",
        "it differs"
    );
}

/// A key that deletes a page as it opens the store: once the pages are
/// listed, and before any is read.
#[derive(Debug)]
struct DeletesFirst<'k> {
    key: &'k MasterKey,
    page: PathBuf,
}

impl OpensStores for DeletesFirst<'_> {
    fn key_for(
        &self,
        vault: &hatchling_vault::Vault,
        root: &std::path::Path,
        store: Store,
    ) -> Result<hatchling_vault::OpenedKey<'_>, hatchling_vault::Error> {
        std::fs::remove_file(&self.page).unwrap();
        self.key.key_for(vault, root, store)
    }

    fn keys_of(
        &self,
        stores: &[(Store, &std::path::Path)],
    ) -> Result<hatchling_vault::StoreKeys, hatchling_vault::Error> {
        self.key.keys_of(stores)
    }
}

/// A page deleted since the pages were listed isn't one that couldn't be
/// read: nothing the owner still has is missing from what's found.
#[test]
fn a_page_deleted_since_it_was_listed_isnt_unread() {
    let (config, _scratch, key) = kept("said-listed-gone");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..4 {
        keep(&said, &new(&long()));
    }
    let page = config.scheduler.conversation.join("said-1");
    assert!(page.is_file());
    let deletes = DeletesFirst { key: &key, page };
    let read = Said::of(&config, &deletes).unwrap().read().unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1], false));
}

/// To tell whose words are held, and whether an exchange may be another
/// message's, no more pages are read than it takes. One that can't be read may
/// have the other message.
#[test]
fn a_deletion_reads_no_more_pages_than_it_takes() {
    let message = |id, conversation, text: &str| Message {
        spoken: false,
        id,
        at: 1_000,
        conversation,
        chat: String::from(MAIN),
        apart: false,
        to: String::new(),
        marked: false,
        cut: None,
        text: text.to_owned(),
    };
    let read = std::cell::Cell::new(0);
    let counts = || read.set(read.get() + 1);
    let one = message(3072, 1, "What's for dinner?");
    let last = || Some(vec![message(3073, 1, STAYS), one.clone()]);
    let before = || Some(vec![message(0, 0, "What's for dinner?")]);
    let alike = || Some(vec![message(2048, 1, "What's for dinner?")]);
    let between = || Some(vec![message(2048, 1, GOES)]);
    // One of another chat alone says nothing of where this one began.
    let elsewhere = || {
        let chat = String::from("side");
        let said = message(2560, 0, GOES);
        Some(vec![Message { chat, ..said }])
    };
    for (pages, alone, most) in [
        (vec![last(), between(), before(), before()], true, 3),
        (vec![last(), alike(), before()], false, 2),
        (vec![last(), elsewhere(), alike(), before()], false, 3),
        (vec![last(), None, before()], false, 2),
        (vec![last(), between()], true, 2),
    ] {
        read.set(0);
        let mut seen = Vec::new();
        let mut pages = pages.into_iter().inspect(|_| counts());
        let told = [(&one, one.text.clone())];
        assert_eq!(are_alone(&told, &mut pages, &mut seen), alone);
        assert_eq!(read.get(), most);
    }
    read.set(0);
    let held = [GOES, STAYS].map(|words| (String::from(MAIN), words.to_owned()));
    let pages = [last(), between(), before()].into_iter().flatten();
    let left = of_none(held.to_vec(), pages.inspect(|_| counts()));
    assert!(left.is_empty() && read.get() == 2);
}

/// What can't be read ends where the page after it begins, be it a page that's
/// damaged or one that's gone from between two: of more than one, the newest.
#[test]
fn what_cant_be_read_ends_where_the_next_page_begins() {
    let (config, _scratch, key) = kept("said-lost-ends");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..6 {
        keep(&said, &new(&long()));
    }
    assert_eq!(said.read().unwrap().lost, None);
    for (page, ends) in [("said-0", 1024), ("said-1", 2048)] {
        plant(&config, &key, page, b"not a page");
        assert_eq!(said.read().unwrap().lost, Some(ends), "{page}");
    }
    assert_eq!(after_missing(&[0, 1, 2]), None);
    assert_eq!(after_missing(&[0, 2, 3, 5, 6]), Some(5 * 1024));
}

/// What's read before a message is no more than was asked for: neither the
/// pages after it nor, once there's enough, the ones further back.
#[test]
fn what_is_read_before_one_is_no_more_than_asked() {
    let (config, _scratch, key) = kept("said-before");
    let said = Said::of(&config, &key).unwrap();
    let text = long();
    for _ in 0..6 {
        keep(&said, &new(&text));
    }
    let whole = said.read_before(2049, text.len() + 1).unwrap();
    assert_eq!((ids(&whole), whole.unread), (vec![1024, 1025, 2048], false));
    // With pages that can't be read, one looked at says so.
    plant(&config, &key, "said-2", b"not a page");
    let read = said.read_before(1025, 1 << 20).unwrap();
    assert_eq!((ids(&read), read.unread), (vec![0, 1, 1024], false));
    plant(&config, &key, "said-0", b"not a page");
    let read = said.read_before(1025, text.len()).unwrap();
    assert_eq!((ids(&read), read.unread), (vec![1024], false), "enough");
    let read = said.read_before(1025, text.len() + 1).unwrap();
    assert_eq!((ids(&read), read.unread), (vec![1024], true), "not enough");
}

/// A deletion that looked at a page it couldn't read looks from the one
/// after it on, once the store is locked: no message there is passed over.
#[test]
fn what_was_looked_at_ends_where_the_next_page_begins() {
    let (config, _scratch, key) = kept("said-looked");
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..4 {
        keep(&said, &new(&long()));
    }
    let look = || {
        let found = said.look(&vault(&config, &key), &mut |_| true).unwrap();
        (found.go.len(), found.next, found.unread)
    };
    assert_eq!(look(), (4, 1026, false));
    plant(&config, &key, "said-1", b"not a page");
    assert_eq!(look(), (2, 2 * NUMBERS, true));
}

/// The number after the last message there is: none only when that can't be
/// told.
#[test]
fn the_next_message_has_the_number_after_the_last() {
    let (config, _scratch, key) = kept("said-next");
    let said = Said::of(&config, &key).unwrap();
    let next = || said.next_message(&vault(&config, &key));
    assert_eq!(next(), Some(0));
    keep(&said, &new("one"));
    keep(&said, &new("two"));
    assert_eq!(next(), Some(2));
    plant(&config, &key, "said-0", b"{");
    assert_eq!(next(), None);
}

/// Once every message is deleted, none went for want of room, also where no
/// page is left; numbers go on from where they were.
#[test]
fn a_list_with_no_page_left_isnt_full() {
    let (config, _scratch, key) = kept("said-full");
    let said = Said::of(&config, &key).unwrap();
    plant(&config, &key, LIST, br#"{"next":4,"full":true}"#);
    said.clear().unwrap();
    let list = ConversationStore::read_json::<List>(&vault(&config, &key), LIST);
    let list = list.unwrap().unwrap().unwrap();
    assert_eq!((list.next, list.full), (4, false));
}

/// Two stores whose lists start again are each told of, whichever was first.
#[test]
fn each_store_tells_of_its_own_list() {
    let names = ["said-heals-one", "said-heals-two"];
    let stores = names.map(|name| {
        let (config, scratch, key) = kept(name);
        keep(&Said::of(&config, &key).unwrap(), &new("one"));
        plant(&config, &key, LIST, b"{");
        keep(&Said::of(&config, &key).unwrap(), &new("two"));
        (config, scratch, key)
    });
    for (config, _scratch, key) in &stores {
        assert!(Said::of(config, key).unwrap().take_healed());
    }
}

/// With nothing noted, a conversation is counted past the messages that came
/// since on the page last looked at, too.
#[test]
fn a_conversation_not_noted_is_counted_past_the_same_page() {
    let (config, _scratch, key) = kept("said-ahead-same");
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new("one"));
    keep(&said, &new("two"));
    std::fs::remove_file(config.scheduler.conversation.join("said-open")).unwrap();
    let ahead = said.ahead(MAIN, false);
    keep(&said, &new(GOES));
    let opened = vault(&config, &key);
    let counted = Said::first_talk(&opened, &said.pages().unwrap(), MAIN, &ahead).number;
    assert_eq!(counted, 2);
}

/// A new conversation that deletes nothing looks through no message, however
/// many there are: it reads as much as with one page.
#[test]
fn a_new_conversation_that_deletes_nothing_reads_no_message() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let reads = |pages: u64| {
        (0..100).find(|nth| {
            let (config, _scratch, key) = kept(&format!("said-reads-{pages}-{nth}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            let said = Said::of(&config, &key).unwrap();
            for _ in 0..2 * pages {
                keep(&said, &new(&long()));
            }
            fail_nth(Step::Read, *nth);
            let _ = store.start_new(|| {});
            !fail_no_more()
        })
    };
    let one = reads(1);
    assert!(one.is_some_and(|many| many > 0));
    assert_eq!(reads(3), one);
}

/// While the index doesn't read, which conversation is open can't be told:
/// what was written in it isn't deleted, and no new one starts, so that the
/// owner is told. One that deletes nothing starts.
#[test]
fn an_index_that_doesnt_read_keeps_what_was_written() {
    let (config, _scratch, key) = kept("said-index-shut");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let mut talk = hatchling_core::conversation::Conversation::default();
    answers(&store, &said, &mut talk, STAYS);
    let index = config.scheduler.conversation.join("index");
    std::fs::write(&index, b"not sealed").unwrap();
    let mut started = false;
    let goes = store.start_new_with(|| started = true, Before::Goes, &[]);
    assert!(goes.is_err() && !started);
    assert_eq!(ids(&said.read().unwrap()), [0]);
    store
        .start_new_with(|| started = true, Before::Stays, &[])
        .unwrap();
    assert!(started);
    assert_eq!(ids(&said.read().unwrap()), [0]);
}

/// A new conversation that can't start leaves the last one as it was: with
/// nothing held in it, it isn't one that read from outside.
#[test]
fn a_start_that_fails_marks_nothing_where_nothing_was_held() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let mut failed = 0;
    for nth in 0..20 {
        let (config, _scratch, key) = kept(&format!("said-unmarked-{nth}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        answers(&store, &said, &mut talk, STAYS);
        fail_nth(Step::TempWrite, nth);
        failed += usize::from(store.start_new(|| {}).is_err());
        let came = fail_no_more();
        assert!(!store.tainted().unwrap(), "{nth}");
        if !came {
            break;
        }
    }
    assert!((1..20).contains(&failed), "{failed}");
}

/// That a run has begun where words are held is noted once: for each message
/// after, nothing is written.
#[test]
fn that_a_run_has_begun_is_written_once() {
    let (config, _scratch, key) = kept("said-begun");
    let store = ConversationStore::of(&config, &key).unwrap();
    let path = config.scheduler.conversation.join(HELD_WORDS);
    store.begin_held(|| true).unwrap();
    assert!(!path.exists(), "nothing is held");
    store.hold_if(|| true, "Somebody else's.").unwrap();
    assert!(!store.held_begun().unwrap());
    store.begin_held(|| true).unwrap();
    assert!(store.held_begun().unwrap());
    // Sealed anew, the same words would be other bytes.
    let before = std::fs::read(&path).unwrap();
    store.begin_held(|| true).unwrap();
    assert!(std::fs::read(&path).unwrap() == before, "written again");
}

/// Only the main chat's exchanges are set aside for the memory loop, and only
/// while that's on: a side chat's never are, from whichever store it's reached
/// (WO-078).
#[test]
fn a_side_chats_exchanges_are_never_set_aside() {
    let (config, _scratch, key) = kept("said-beside-aside");
    let mut store = ConversationStore::of(&config, &key).unwrap();
    for on in [true, false] {
        store.aside = on;
        assert_eq!(store.beside(None).aside, on);
        let side = store.beside(Some(String::from("chat-a")));
        assert!(!side.aside, "a side chat sets some aside");
    }
}

/// The app's stream of `config`, with what each of the owner's messages and
/// the answers to them put there.
fn on_a_stream(config: &Config) -> Arc<crate::api_stream::Bus> {
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::app_stream::stream(config).attach(Arc::clone(&bus));
    bus
}

/// `text`, answered, on the stream as the chat has it.
fn shows(bus: &crate::api_stream::Bus, text: &str) {
    shows_answered(bus, text, &format!("Yes: {text}"));
}

/// The same, answered so.
fn shows_answered(bus: &crate::api_stream::Bus, text: &str, answer: &str) {
    use hatchling_core::ui::{AgentState, ChatAuthor, ChatMessage, UiEventBody};
    let works = UiEventBody::AgentStatus {
        state: AgentState::Working,
        detail: text.to_owned(),
        chat_id: None,
        waits_for: None,
    };
    bus.push(String::new(), works);
    for (author, text) in [(ChatAuthor::User, text), (ChatAuthor::Agent, answer)] {
        let message = ChatMessage {
            chat_id: String::from(crate::api_ops::LOCAL_CHAT),
            message_id: String::from("msg-1"),
            author,
            run: None,
            out_of_steps: false,
            remembered: None,
            brings_back: None,
            spoken: false,
            text: text.to_owned(),
        };
        let ts = String::from("1970-01-01T00:01:00Z");
        bus.push(ts, UiEventBody::ChatMessage(message));
    }
}

/// What the app is sent of the chat when it's loaded again.
fn sent_again(bus: &crate::api_stream::Bus) -> Vec<String> {
    let events = bus.after(None).into_iter();
    events
        .filter_map(|event| {
            let hatchling_core::ui::UiEventBody::ChatMessage(message) = event.body else {
                return None;
            };
            Some(message.text)
        })
        .collect()
}

/// What the agent was said to work on, as the app is told it again.
fn worked_on(bus: &crate::api_stream::Bus) -> Vec<String> {
    let events = bus.after(None).into_iter();
    events
        .filter_map(|event| {
            let hatchling_core::ui::UiEventBody::AgentStatus { detail, .. } = event.body else {
                return None;
            };
            (!detail.is_empty()).then_some(detail)
        })
        .collect()
}

/// What each deletion takes from the store, it takes from what an app is sent
/// again: the messages, and the answers in the exchanges that go. An answer in
/// the open conversation stays, as it does in the store.
#[test]
fn a_deletion_reaches_what_an_app_is_sent_again() {
    type Way = fn(&ConversationStore<'_>, &Said<'_>);
    let ways: [(Way, &[&str]); 4] = [
        (
            |_, said| {
                let of = |message: &Message| ["aside", "open"].contains(&message.text.as_str());
                said.forget(of).map(drop).unwrap();
            },
            &["stays", "Yes: stays", "Yes: open", "last", "Yes: last"],
        ),
        (|_, said| said.clear().unwrap(), &["Yes: open", "Yes: last"]),
        (
            |store, _| {
                store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
            },
            &["stays", "Yes: stays", "aside", "Yes: aside"],
        ),
        (
            |store, _| {
                store.start_new_with(|| {}, Before::Stays, &[]).unwrap();
            },
            &[
                "stays",
                "Yes: stays",
                "aside",
                "Yes: aside",
                "open",
                "Yes: open",
                "last",
                "Yes: last",
            ],
        ),
    ];
    for (at, (way, left)) in ways.into_iter().enumerate() {
        let (config, _scratch, key) = kept(&format!("said-stream-{at}"));
        let bus = on_a_stream(&config);
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        for text in ["stays", "aside", "open", "last"] {
            if text == "open" {
                store.start_new(|| {}).unwrap();
                talk = hatchling_core::conversation::Conversation::default();
            }
            keep(&said, &new(text));
            let exchange = hatchling_core::conversation::ChatExchange {
                user: text.to_owned(),
                assistant: format!("Yes: {text}"),
            };
            talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
            assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
            shows(&bus, text);
        }
        way(&store, &said);
        assert!(sent_again(&bus) == left, "way {at} differs");
        let theirs = left.iter().filter(|text| !text.starts_with("Yes"));
        assert!(worked_on(&bus).iter().eq(theirs), "way {at} still says it");
    }
}

/// The conversation before the one that goes was answered the same: an app is
/// still sent that answer, and not the other.
#[test]
fn a_conversation_that_goes_takes_nothing_of_the_one_before_it() {
    let (config, _scratch, key) = kept("said-stream-twice");
    let bus = on_a_stream(&config);
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    for text in ["first", "second"] {
        store.start_new(|| {}).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        keep(&said, &new(text));
        let exchange = hatchling_core::conversation::ChatExchange {
            user: String::from(text),
            assistant: String::from("Yes."),
        };
        talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
        shows_answered(&bus, text, "Yes.");
    }
    let first = bus.after(None).into_iter().take(3).map(|event| event.seq);
    let first: Vec<u64> = first.collect();
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(sent_again(&bus), ["first", "Yes."]);
    let left: Vec<u64> = bus.after(None).into_iter().map(|event| event.seq).collect();
    assert!(left.starts_with(&first), "the older ones stay");
}

/// Where the conversation before the one that goes asked the very same, the
/// exchange there is deleted too, as nothing tells the two apart: its answer
/// goes from the stream with it, and what the owner said there stays in both.
#[test]
fn an_answer_goes_from_the_stream_only_with_its_exchange() {
    let (config, _scratch, key) = kept("said-stream-same");
    let bus = on_a_stream(&config);
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    for _ in 0..2 {
        store.start_new(|| {}).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        keep(&said, &new("same"));
        let exchange = hatchling_core::conversation::ChatExchange {
            user: String::from("same"),
            assistant: String::from("Yes: same"),
        };
        talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
        shows(&bus, "same");
    }
    let there = || {
        let exchanges = store.exchanges(&store.vault().unwrap(), true).unwrap();
        exchanges.each.len()
    };
    assert_eq!(there(), 2);
    store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!(there(), 0, "its exchange is there");
    assert_eq!(said.read().unwrap().messages.len(), 1);
    assert_eq!(sent_again(&bus), ["same"]);
}

/// A message is taken out of what was said with others whole, also one that
/// was kept without its middle.
#[test]
fn a_message_is_taken_out_of_what_was_said_with_it() {
    let (config, _scratch, key) = kept("said-out-of");
    let said = Said::of(&config, &key).unwrap();
    keep(&said, &new("two"));
    let cut = format!("start{}end", crate::said::LEFT_OUT);
    keep(
        &said,
        &New {
            cut: Some(5),
            ..new(&cut)
        },
    );
    let read = said.read().unwrap().messages;
    let [two, long] = read.as_slice() else {
        unreachable!("two were kept");
    };
    let rest = |of: &Message, said: &str| of.out_of(said);
    assert_eq!(rest(two, "two").as_deref(), Some(""));
    assert_eq!(
        rest(two, "one\n\ntwo\n\nthree").as_deref(),
        Some("one\n\nthree")
    );
    assert_eq!(rest(two, "one\n\ntwo").as_deref(), Some("one"));
    assert_eq!(rest(two, "twofold"), None);
    let whole = "one\n\nstart of much more, to its end\n\nthree";
    assert_eq!(rest(long, whole).as_deref(), Some("one\n\nthree"));
    // One that says its end more than once goes whole too: where nothing else
    // was said, up to the last, and else up to where a message can end.
    let again = "start, no end yet, an end\n\nand the end";
    assert_eq!(rest(long, again).as_deref(), Some(""));
    let among = "start, no end yet, the end\n\nthree";
    assert_eq!(rest(long, among).as_deref(), Some("three"));
    let cut_off = "one\n\nstart of what never closes";
    assert_eq!(rest(long, cut_off).as_deref(), Some("one"));
}
