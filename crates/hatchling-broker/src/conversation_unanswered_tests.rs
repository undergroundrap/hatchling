//! #1271: a message no answer is kept to stays in its place in the chat.

use hatchling_core::conversation::{Bounds, ChatExchange};
use hatchling_core::ui::{ChatAuthor, UiEventBody};
use hatchling_vault::OpensStores;
use hatchling_vault::fault::{Step, fail_from, fail_no_more};

use super::super::said::{New, Said};
use super::super::side::SideChats;
use super::super::tests::kept;
use super::super::{AtStart, EARLIER, KEPT, Resumed, show_unanswered, show_with};
use super::*;
use crate::Config;
use crate::chat_run::KEEP_GOING_TEXT;

fn message(text: &str) -> Message {
    Message {
        spoken: false,
        id: 0,
        at: 0,
        conversation: 0,
        chat: String::new(),
        apart: false,
        to: String::new(),
        marked: false,
        cut: None,
        text: text.to_owned(),
    }
}

/// Where those of `said` that `kept` doesn't answer stood.
fn left(said: &[&str], kept: &[&str], all: bool) -> Vec<(usize, String)> {
    left_beside(said, kept, &[], all)
}

/// [`left`], `shown` standing after the exchanges.
fn left_beside(said: &[&str], kept: &[&str], shown: &[&str], all: bool) -> Vec<(usize, String)> {
    let said: Vec<Message> = said.iter().map(|text| message(text)).collect();
    let places = places(&said, kept, shown, all);
    places.into_iter().map(|at| (at.after, at.said)).collect()
}

/// Checks each row: what the owner said, what they said in the exchanges
/// kept, whether those are all there were, and what's left.
#[test]
fn a_message_without_an_answer_is_found_where_it_stood() {
    type Row<'t> = (&'t [&'t str], &'t [&'t str], bool, &'t [(usize, &'t str)]);
    let rows: &[Row<'_>] = &[
        (&[], &[], true, &[]),
        (&["a", "b"], &["a", "b"], true, &[]),
        (&["a", "x", "b"], &["a", "b"], false, &[(1, "x")]),
        (
            &["a", "x", "y", "b"],
            &["a", "b"],
            false,
            &[(1, "x"), (1, "y")],
        ),
        (&["a", "x"], &["a"], false, &[(1, "x")]),
        // Before the first that's left: only when none went.
        (&["x", "a"], &["a"], true, &[(0, "x")]),
        (&["x", "a"], &["a"], false, &[]),
        (&["x"], &[], true, &[(0, "x")]),
        (&["x"], &[], false, &[]),
        // Asked again after a stop: the later one was answered.
        (&["a", "x", "x"], &["a", "x"], false, &[(1, "x")]),
        (&["x", "x"], &["x"], true, &[(0, "x")]),
        // Said again later, after its first exchange went: the ones between
        // were answered.
        (&["x", "a", "b", "x"], &["a", "b", "x"], false, &[]),
        // Several in one exchange, and one between them that wasn't in it.
        (&["a", "b", "c"], &["a\n\nb", "c"], false, &[]),
        (&["a", "x", "b"], &["a\n\nb"], false, &[(0, "x")]),
        (&["a\n\nb", "x", "c"], &["a\n\nb", "c"], false, &[(1, "x")]),
        // The words of one, in the middle of another's paragraph.
        (&["q", "a"], &["q", "say a now"], false, &[]),
        // An exchange whose message isn't there: it may be the answer.
        (&["a", "x", "b"], &["a", "gone", "b"], false, &[]),
        (&["a", "x"], &["a", "gone"], false, &[]),
        (
            &["a", "x", "b", "y"],
            &["a", "gone", "b"],
            false,
            &[(3, "y")],
        ),
        // One that ends as another does doesn't take its answer.
        (&["a\n\nb", "b"], &["a\n\nb"], true, &[(1, "b")]),
        (&["b", "a\n\nb"], &["b"], true, &[(1, "a\n\nb")]),
        // Nothing said in it.
        (&["a", "x", "b"], &["a", " ", "b"], false, &[(2, "x")]),
        // What "Keep going." went on with may be the one before it.
        (&["a", "x", "b"], &["a", KEEP_GOING_TEXT, "b"], false, &[]),
        (&["a", "x"], &["a", KEEP_GOING_TEXT], false, &[]),
        (&["a", "x", "b"], &["a", "Keep going.\n\nb"], false, &[]),
        (
            &["a", "x", "b", "y"],
            &["a", "Keep going.\n\nb"],
            false,
            &[(2, "y")],
        ),
        // One that ends as the one before it isn't that one.
        (
            &["c", "a\n\nb", "q\n\nb"],
            &["c", "a\n\nb"],
            true,
            &[(2, "q\n\nb")],
        ),
        // One that says what two others did isn't in both their exchanges.
        (&["a", "b", "a\n\nb"], &["a", "b"], true, &[(2, "a\n\nb")]),
        // A longer one, stopped, then answered as it was sent again: it's
        // found in that one, and what was answered between isn't left over.
        (&["l\n\nm", "b"], &["b", "l\n\nm"], true, &[]),
        // Space around it, and empty lines at its end.
        (&["a\n", "b"], &["a\n\n\nb"], false, &[]),
    ];
    for (row, (said, kept, all, wanted)) in rows.iter().enumerate() {
        let wanted: Vec<(usize, String)> = wanted
            .iter()
            .map(|(at, text)| (*at, (*text).to_owned()))
            .collect();
        assert!(left(said, kept, *all) == wanted, "row {row} differs");
    }
}

/// What stands after the exchanges as it is hides that message alone: one
/// that only holds its words, or was sent before with the same, is left.
#[test]
fn what_stands_after_the_exchanges_isnt_shown_again() {
    let at = |said: &[&str], kept: &[&str], shown: &[&str]| left_beside(said, kept, shown, true);
    let one = |after: usize, text: &str| vec![(after, text.to_owned())];
    assert_eq!(at(&["a", "x"], &["a"], &["x"]), []);
    assert_eq!(at(&["a", "no"], &["a"], &["I do not know"]), one(1, "no"));
    assert_eq!(at(&["a", "x", "x"], &["a"], &["x"]), one(1, "x"));
    assert_eq!(at(&["a", "y", "x"], &["a"], &["x"]), one(1, "y"));
    assert_eq!(at(&["a", "x", "y"], &["a"], &["x"]), one(1, "y"));
    // The one before it, with the same words, was answered.
    assert_eq!(at(&["x", "x"], &["x"], &["x"]), []);
    // Sent again, the longer one waited, and isn't kept: what stood between
    // was answered, or is shown.
    let long = "l\n\nm\n\nn";
    assert_eq!(at(&[long, "b", "c"], &["b"], &["c", long]), []);
    // In the middle of what is shown.
    assert_eq!(at(&[long, "b"], &[], &["a\n\nb", long]), []);
    // Shown in another order than they were said.
    assert_eq!(at(&["w", "y"], &[], &["y", "w"]), []);
    // One that isn't kept, as it held a secret, says nothing of the others.
    assert_eq!(at(&["a", "y"], &["a"], &["secret"]), one(1, "y"));
}

/// One kept without its middle is known by its start.
#[test]
fn a_message_cut_short_is_known_by_its_start() {
    let cut = |text: &str, at: usize| Message {
        cut: Some(at),
        ..message(text)
    };
    let of = |said: Message, kept: &str| {
        let found = exchanges_of(&[said], &[kept]).unwrap_or_default();
        found.iter().flatten().count()
    };
    assert_eq!(of(cut("one\n\ntw[...]end", 7), "one\n\ntwo and the end"), 1);
    assert_eq!(of(cut("one\n\ntw[...]end", 7), "one\n\nthree"), 0);
    assert_eq!(of(message("one\n\ntw"), "one\n\ntwo"), 0);
}

/// Past the bound on the steps, nothing is said of any.
#[test]
fn too_long_a_conversation_shows_none() {
    // As many paragraphs in the messages as there may be against these.
    let there = "p\n\n".repeat(1000);
    let most = format!("q\n\n{}", "p\n\n".repeat(MOST_STEPS / 1000 - 3));
    assert_eq!(left(&["x", &most, "p"], &[&there], true).len(), 2);
    assert_eq!(left(&["x", &most, "p", "p"], &[&there], true).len(), 0);
}

/// Keeps `text`, sent in `chat`, as the owner's.
pub(in crate::conversation_store) fn says(
    config: &Config,
    key: &dyn OpensStores,
    chat: &str,
    text: &str,
) {
    let new = New {
        spoken: false,
        chat,
        at: 100,
        to: None,
        apart: false,
        marked: false,
        cut: None,
        text,
    };
    let said = Said::of(config, key).unwrap();
    assert!(said.keep(&new, || true, || 0).unwrap().is_some());
}

/// Keeps the answer to `text`.
fn answers(store: &ConversationStore<'_>, talk: &mut Conversation, text: &str, bounds: &Bounds) {
    let exchange = ChatExchange {
        user: text.to_owned(),
        assistant: format!("to {text}"),
    };
    talk.push(exchange, bounds);
    assert!(store.keep_if(|| true, talk, None, None, None).unwrap());
}

/// What the app is shown of the chat of `store` at a start.
fn shown(config: &Config, store: &ConversationStore<'_>) -> Vec<(ChatAuthor, String)> {
    let at = AtStart::read(store, config);
    let bus = crate::api_stream::Bus::starting_at(1);
    show_with(&bus, &at.resumed, &at.runs, &at.left, None);
    show_unanswered(&bus, at.unanswered.as_ref(), at.interrupted.as_ref());
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            let UiEventBody::ChatMessage(message) = event.body else {
                return None;
            };
            Some((message.author, message.text))
        })
        .collect()
}

/// A request that was stopped stays where it was made, start after start,
/// among what's kept whole and what's kept of the owner's words alone. Once
/// the owner deletes it, or starts anew, it's gone.
#[test]
fn a_stopped_request_stays_in_the_chat() {
    use ChatAuthor::{Agent, System, User};
    let (config, _scratch, key) = kept("unanswered-stays");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    let two = Bounds {
        exchanges: 2,
        ..Bounds::LEAST
    };
    says(&config, &key, "", "first stopped");
    for text in ["one", "two", "three"] {
        says(&config, &key, "", text);
        answers(&store, &mut talk, text, &two);
        says(&config, &key, "", &format!("after {text}"));
    }
    let line = |author, text: &str| (author, text.to_owned());
    let all = [
        line(System, EARLIER),
        line(System, NO_ANSWER_KEPT),
        line(User, "first stopped"),
        line(User, "one"),
        line(System, KEPT),
        line(System, NO_ANSWER_KEPT),
        line(User, "after one"),
        line(User, "two"),
        line(Agent, "to two"),
        line(System, NO_ANSWER_KEPT),
        line(User, "after two"),
        line(User, "three"),
        line(Agent, "to three"),
        line(System, NO_ANSWER_KEPT),
        line(User, "after three"),
    ];
    for start in 0..2 {
        assert!(shown(&config, &store) == all, "start {start} differs");
    }
    let said = Said::of(&config, &key).unwrap();
    said.forget(|message| message.text == "after two").unwrap();
    let without = shown(&config, &store);
    assert_eq!(without.len(), all.len() - 2);
    assert!(!without.contains(&line(User, "after two")), "it's shown");
    // Two together have one notice.
    says(&config, &key, "", "and another");
    let more = shown(&config, &store);
    assert_eq!(more.len(), without.len() + 1);
    assert!(
        more.contains(&line(System, NO_ANSWER_KEPT_ALL)),
        "no notice"
    );
    // All of them deleted, though it couldn't be finished: none is shown.
    fail_from(Step::Remove, 0, usize::MAX);
    assert!(said.clear().is_err() && fail_no_more(), "it was finished");
    assert!(!said.read().unwrap().messages.is_empty(), "none is left");
    assert_eq!(shown(&config, &store).len(), all.len() - 8);
    said.clear().unwrap();
    assert_eq!(shown(&config, &store).len(), all.len() - 8);
}

/// Much said in another chat after it, pages of it, doesn't hide a stopped
/// request.
#[test]
fn much_said_in_another_chat_hides_no_stopped_request() {
    let (config, _scratch, key) = kept("unanswered-pages");
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let side = SideChats::at_start(&config, &key, &hub).open("a").unwrap();
    let store = ConversationStore::of(&config, &key).unwrap();
    says(&config, &key, "", "stopped");
    for _ in 0..20 {
        says(&config, &key, &side.id, &"word ".repeat(500));
    }
    let said: Vec<String> = shown(&config, &store)
        .into_iter()
        .map(|line| line.1)
        .collect();
    assert_eq!(said, [NO_ANSWER_KEPT, "stopped"]);
}

/// In a new conversation nothing of the last one is shown, and its own first
/// message is, though no exchange stands beside it.
#[test]
fn a_new_conversation_shows_its_own_alone() {
    let (config, _scratch, key) = kept("unanswered-new");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    says(&config, &key, "", "one");
    answers(&store, &mut talk, "one", &Bounds::LEAST);
    says(&config, &key, "", "stopped");
    assert!(store.start_new(|| ()).is_ok(), "it isn't new");
    assert_eq!(shown(&config, &store), []);
    says(&config, &key, "", "stopped again");
    let said: Vec<String> = shown(&config, &store)
        .into_iter()
        .map(|line| line.1)
        .collect();
    assert_eq!(said, [NO_ANSWER_KEPT, "stopped again"]);
}

/// A side chat shows its own, and the main chat none of them.
#[test]
fn each_chat_shows_its_own() {
    let (config, _scratch, key) = kept("unanswered-side");
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let id = SideChats::at_start(&config, &key, &hub)
        .open("a")
        .unwrap()
        .id;
    let main = ConversationStore::of(&config, &key).unwrap();
    let side = ConversationStore::of(&config, &key)
        .unwrap()
        .in_chat(Some(id.clone()));
    says(&config, &key, &id, "in the side chat");
    says(&config, &key, "", "in the main one");
    for (store, own) in [(&side, "in the side chat"), (&main, "in the main one")] {
        let users: Vec<String> = shown(&config, store)
            .into_iter()
            .filter(|(author, _)| *author == ChatAuthor::User)
            .map(|(_, text)| text)
            .collect();
        assert_eq!(users, [own]);
    }
    let sides = SideChats::at_start(&config, &key, &hub);
    let bus = crate::api_stream::Bus::starting_at(1);
    for side in sides.all() {
        super::super::show_side(&bus, &side);
    }
    let there = bus.after(None).into_iter().any(|event| {
        matches!(event.body, UiEventBody::ChatMessage(message)
            if message.chat_id == id && message.text == "in the side chat")
    });
    assert!(there, "the side chat doesn't show it");
}

/// What was said in a call is shown so again after a restart, answered or not,
/// in the main chat and in a side one; what was typed isn't.
#[test]
fn what_was_said_in_a_call_is_shown_so_after_a_restart() {
    for main in [true, false] {
        heard_and_restarted(main);
    }
}

fn heard_and_restarted(main: bool) {
    let (config, _scratch, key) = kept(&format!("unanswered-heard-{main}"));
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let side = SideChats::at_start(&config, &key, &hub).open("a").unwrap();
    let chat = if main { "" } else { side.id.as_str() };
    let store = ConversationStore::of(&config, &key)
        .unwrap()
        .in_chat((!main).then(|| side.id.clone()));
    let mut talk = Conversation::default();
    let said = Said::of(&config, &key).unwrap();
    for (text, spoken) in [
        ("typed", false),
        ("heard", true),
        ("heard, not answered", true),
    ] {
        let new = New {
            chat,
            at: 100,
            to: None,
            apart: false,
            marked: false,
            spoken,
            cut: None,
            text,
        };
        assert!(said.keep(&new, || true, || 0).unwrap().is_some());
        if text != "heard, not answered" {
            answers(&store, &mut talk, text, &Bounds::LEAST);
        }
    }
    let bus = crate::api_stream::Bus::starting_at(1);
    if main {
        let at = AtStart::read(&store, &config);
        super::super::show_main(&bus, &at.resumed, Some(&at));
    }
    for side in SideChats::at_start(&config, &key, &hub).all() {
        super::super::show_side(&bus, &side);
    }
    let marks: Vec<(String, bool)> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            let UiEventBody::ChatMessage(message) = event.body else {
                return None;
            };
            (message.author == ChatAuthor::User).then_some((message.text, message.spoken))
        })
        .collect();
    let line = |text: &str, spoken| (String::from(text), spoken);
    assert_eq!(
        marks,
        [
            line("typed", false),
            line("heard", true),
            line("heard, not answered", true)
        ]
    );
}

/// One a restart cut off is shown once, as what it is.
#[test]
fn one_a_restart_cut_off_is_not_shown_twice() {
    let (config, _scratch, key) = kept("unanswered-once");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    says(&config, &key, "", "one");
    answers(&store, &mut talk, "one", &Bounds::LEAST);
    says(&config, &key, "", "cut off");
    let note = super::super::tests::noted(1, "cut off");
    assert!(
        ConversationStore::write_json(&store.vault().unwrap(), super::super::IN_FLIGHT, &note)
            .is_ok(),
        "it isn't noted"
    );
    let times = || {
        let lines = shown(&config, &store);
        let times = lines.iter().filter(|(_, text)| text == "cut off").count();
        let as_left = lines.iter().any(|(_, text)| text == NO_ANSWER_KEPT);
        (times, as_left)
    };
    assert_eq!(times(), (1, false));
    // Nor at the next start, which holds it as one left before.
    assert_eq!(times(), (1, false));
    // Something else is answered: what the restart cut off is let go, and it
    // stays all the same.
    says(&config, &key, "", "two");
    answers(&store, &mut talk, "two", &Bounds::LEAST);
    assert_eq!(times(), (1, true));
}

/// Nor are two that restarts cut off one after the other, with no answer
/// between.
#[test]
fn two_that_restarts_cut_off_are_each_shown_once() {
    let (config, _scratch, key) = kept("unanswered-two-restarts");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    says(&config, &key, "", "one");
    answers(&store, &mut talk, "one", &Bounds::LEAST);
    let mut lines = Vec::new();
    for (n, text) in [(1, "cut off"), (2, "cut off again")] {
        says(&config, &key, "", text);
        let note = super::super::tests::noted(n, text);
        let vault = store.vault().unwrap();
        let wrote = ConversationStore::write_json(&vault, super::super::IN_FLIGHT, &note);
        assert!(wrote.is_ok(), "it isn't noted");
        lines = shown(&config, &store);
    }
    for text in ["cut off", "cut off again"] {
        assert_eq!(lines.iter().filter(|line| line.1 == text).count(), 1);
    }
    let as_left = |text: &str| text == NO_ANSWER_KEPT || text == NO_ANSWER_KEPT_ALL;
    assert!(!lines.iter().any(|(_, text)| as_left(text)), "it's told");
}

/// Nor is one that waited its turn as Hatchling stopped, nor a long paste a
/// restart cut off, which is kept without its middle.
#[test]
fn one_that_waited_and_a_long_paste_are_not_shown_twice() {
    let (config, _scratch, key) = kept("unanswered-waited");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    says(&config, &key, "", "one");
    answers(&store, &mut talk, "one", &Bounds::LEAST);
    let paste = format!("the start\n\n{}the end", "middle ".repeat(900));
    let said = Said::of(&config, &key).unwrap();
    let cut = New {
        spoken: false,
        chat: "",
        at: 100,
        to: None,
        apart: false,
        marked: true,
        cut: Some(20),
        text: "the start\n\nmiddle mi\u{2026}the end",
    };
    assert!(said.keep(&cut, || true, || 0).unwrap().is_some());
    says(&config, &key, "", "it waits");
    let vault = store.vault().unwrap();
    let waits = crate::in_flight::Waited::of(&[String::from("it waits")]);
    for wrote in [
        ConversationStore::write_json(
            &vault,
            super::super::IN_FLIGHT,
            &super::super::tests::noted(1, &paste),
        ),
        ConversationStore::write_json(&vault, super::super::WAITING, &waits),
    ] {
        assert!(wrote.is_ok(), "it isn't noted");
    }
    let lines = shown(&config, &store);
    assert!(
        !lines
            .iter()
            .any(|(_, text)| text == NO_ANSWER_KEPT || text == NO_ANSWER_KEPT_ALL),
        "one is shown twice"
    );
}

/// What can't be read shows none, and the rest of the chat as it is.
#[test]
fn what_cannot_be_read_shows_none() {
    let (config, _scratch, key) = kept("unanswered-unread");
    let store = ConversationStore::of(&config, &key).unwrap();
    let mut talk = Conversation::default();
    says(&config, &key, "", "one");
    answers(&store, &mut talk, "one", &Bounds::LEAST);
    says(&config, &key, "", "stopped");
    assert_eq!(shown(&config, &store).len(), 5);
    std::fs::write(config.scheduler.conversation.join("said-0"), b"broken").unwrap();
    assert_eq!(shown(&config, &store).len(), 3);
    let at = AtStart::read(&store, &config);
    assert!(matches!(at.resumed, Resumed::Kept(_)), "it's lost");
}
