use std::sync::Arc;

use hatchling_channel::{LocalHub, OutputGate};
use hatchling_vault::fault::{Step, fail_next, fail_nth};
use hatchling_vault::{MasterKey, Secret, Store};

use super::*;

/// A store of its own, and its key.
fn fresh(name: &str) -> (crate::api_auth::tests::Scratch, MasterKey) {
    (
        crate::api_auth::tests::scratch(&format!("conversation-unseen-{name}")),
        MasterKey::generate().unwrap(),
    )
}

fn said(text: &str) -> Said {
    Said {
        at: format!("at {text}"),
        notice: false,
        run: Some(format!("run-{text}")),
        text: text.to_owned(),
    }
}

/// What each held says, oldest first.
fn held(store: &ConversationStore<'_>) -> Vec<String> {
    let said = store.unseen().unwrap().said.into_iter();
    said.map(|(_, said)| said.text).collect()
}

/// How many slots hold anything.
fn in_slots(store: &ConversationStore<'_>) -> usize {
    let vault = store.vault().unwrap();
    (0..UNSEEN_SLOTS)
        .filter(|slot| {
            let name = ConversationStore::name(&entry(*slot)).unwrap();
            vault.fetch(&name).is_ok()
        })
        .count()
}

/// What `bus` shows: who said it, when and what.
fn shown(bus: &Bus) -> Vec<(ChatAuthor, String, String)> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(chat) = event.body {
                Some((chat.author, event.ts, chat.text))
            } else {
                None
            }
        })
        .collect()
}

/// What's held is read back whole and in order, until it's let go: one
/// let go twice, or never held, is fine, and no number is used again, even
/// by a new list.
#[test]
fn whats_held_is_kept_until_its_let_go() {
    let (dir, key) = fresh("kept");
    let store = ConversationStore::at(&dir.0, &key);
    assert_eq!(store.unseen().unwrap(), Unseen::default());
    store.seen(&[7]).unwrap();
    let hold = |text: &str| store.hold_unseen(&said(text)).unwrap();
    let first = hold("a");
    assert_eq!([hold("b"), hold("c")], [first + 1, first + 2]);
    assert_eq!(
        store.unseen().unwrap().said,
        [
            (first, said("a")),
            (first + 1, said("b")),
            (first + 2, said("c"))
        ]
    );
    store.seen(&[first + 1, 9]).unwrap();
    store.seen(&[first + 1]).unwrap();
    assert_eq!(hold("d"), first + 3);
    assert_eq!(held(&store), ["a", "c", "d"]);
    store.seen(&[first, first + 2, first + 3]).unwrap();
    assert_eq!(held(&store), [""; 0]);
    assert_eq!(in_slots(&store), 0);
    assert_eq!(hold("e"), first + 4);
    store.start_new(|| {}).unwrap();
    assert!(hold("f") > first + 4);
}

/// Past the most kept, the oldest go, and how many did is said until a
/// client was sent that, even when Hatchling stops again first. One that
/// was sent after all isn't counted.
#[test]
fn past_the_most_the_oldest_go_and_thats_said() {
    let (dir, key) = fresh("most");
    let store = ConversationStore::at(&dir.0, &key);
    let numbers: Vec<u64> = (0..MOST_UNSEEN + 3)
        .map(|at| store.hold_unseen(&said(&at.to_string())).unwrap())
        .collect();
    let [first, _, _, kept, ..] = numbers[..] else {
        unreachable!("not that many");
    };
    for _ in 0..2 {
        let unseen = store.unseen().unwrap();
        assert_eq!((unseen.lost, unseen.said.len()), (3, MOST_UNSEEN));
        assert_eq!(unseen.said.first(), Some(&(kept, said("3"))));
    }
    assert_eq!(in_slots(&store), MOST_UNSEEN);
    store.seen(&[first - 1]).unwrap();
    assert_eq!(store.unseen().unwrap().lost, 3, "another list's");
    store.seen(&[first, kept]).unwrap();
    assert_eq!(store.unseen().unwrap().lost, 2, "the first was sent");
    store.seen(&[NOTICE]).unwrap();
    let unseen = store.unseen().unwrap();
    assert_eq!((unseen.lost, unseen.said.len()), (0, MOST_UNSEEN - 1));
}

/// With the most kept, one whose list can't be written takes nothing with
/// it: the oldest is still there, as it was.
#[test]
fn one_that_cant_be_held_takes_nothing_with_it() {
    let (dir, key) = fresh("full");
    let store = ConversationStore::at(&dir.0, &key);
    for at in 0..MOST_UNSEEN {
        store.hold_unseen(&said(&at.to_string())).unwrap();
    }
    let before = store.unseen().unwrap();
    fail_nth(Step::TempWrite, 1);
    assert!(store.hold_unseen(&said("new")).is_err());
    assert_eq!(store.unseen().unwrap(), before);
}

/// One that can't be read is let go and counted, the rest kept, and shown
/// though the count can't be written. A list that can't be read starts
/// over, what was in its slots counted, with nothing left in them.
#[test]
fn what_cant_be_read_is_counted_and_let_go() {
    let (dir, key) = fresh("unreadable");
    let store = ConversationStore::at(&dir.0, &key);
    for text in ["a", "b", "c"] {
        store.hold_unseen(&said(text)).unwrap();
    }
    let vault = SealedVault::open_in(&dir.0, &key, Store::CONVERSATION).unwrap();
    let name = |raw: &str| ConversationStore::name(raw).unwrap();
    let garbage = Secret::new(b"not it".to_vec()).unwrap();
    vault.store(&name("unseen-at-0"), &garbage).unwrap();
    vault.remove(&name("unseen-at-2")).unwrap();
    fail_next(Step::TempWrite);
    for _ in 0..3 {
        let unseen = store.unseen().unwrap();
        assert_eq!(unseen.lost, 2, "counted once");
        assert!(matches!(&unseen.said[..], [(_, one)] if *one == said("b")));
    }
    vault.store(&name(LIST), &garbage).unwrap();
    for _ in 0..2 {
        let unseen = store.unseen().unwrap();
        assert_eq!((unseen.lost, unseen.said.len()), (2, 0));
    }
    assert_eq!(in_slots(&store), 0);
}

/// A new conversation the owner starts takes them with it; one that starts
/// because the old one couldn't be read keeps them.
#[test]
fn only_the_owners_new_conversation_removes_them() {
    let (dir, key) = fresh("new");
    let store = ConversationStore::at(&dir.0, &key);
    store.hold_unseen(&said("a")).unwrap();
    let vault = SealedVault::open_in(&dir.0, &key, Store::CONVERSATION).unwrap();
    let garbage = Secret::new(b"not it".to_vec()).unwrap();
    vault
        .store(
            &ConversationStore::name(super::super::INDEX).unwrap(),
            &garbage,
        )
        .unwrap();
    assert_eq!(
        store.resume_or_start_new(),
        super::super::Resumed::Unreadable
    );
    assert_eq!(held(&store), ["a"]);
    store.start_new(|| {}).unwrap();
    assert_eq!(held(&store), [""; 0]);
    assert_eq!(in_slots(&store), 0);
}

/// They're shown under a notice, by who said them and when; each, and the
/// notice, is told to the hub as it's sent to an app, once. One already on
/// the stream isn't shown again, and with none left there's no notice.
#[test]
fn theyre_shown_under_a_notice_and_told_when_sent() {
    let hub = LocalHub::new(OutputGate::disabled());
    let bus = Bus::starting_at(1);
    bus.tells(&hub);
    show(&bus, &Unseen::default());
    assert_eq!(shown(&bus), []);
    let own = Said {
        notice: true,
        ..said("own")
    };
    let unseen = Unseen {
        said: vec![(4, said("a")), (6, own)],
        lost: 0,
    };
    show(&bus, &unseen);
    let on = shown(&bus);
    let texts: Vec<&str> = on.iter().map(|(_, _, text)| text.as_str()).collect();
    assert_eq!(texts, [UNSEEN, "a", "own"]);
    assert_eq!(
        on.get(1..),
        Some(
            &[
                (ChatAuthor::Agent, String::from("at a"), String::from("a")),
                (
                    ChatAuthor::System,
                    String::from("at own"),
                    String::from("own")
                ),
            ][..]
        )
    );
    show(&bus, &unseen);
    assert_eq!(shown(&bus).len(), 3, "they're there already");
    for seq in [1, 3, 3] {
        bus.sent(seq);
    }
    assert_eq!(hub.take_reached(), [NOTICE, 6]);
    assert_eq!(hub.take_reached(), [0_u64; 0]);

    for (lost, says) in [(1, "One older message"), (3, "3 older messages")] {
        let bus = Bus::starting_at(1);
        show(
            &bus,
            &Unseen {
                said: Vec::new(),
                lost,
            },
        );
        let on = shown(&bus);
        assert_eq!(on.len(), 1);
        assert!(on.iter().all(|(_, _, text)| text.contains(says)), "{on:?}");
    }
}

/// Events that stand for a held message outlast newer ones that don't, and
/// with nothing but them the oldest goes all the same.
#[test]
fn a_held_message_isnt_pushed_off_the_stream() {
    let most = crate::api_stream::MAX_RETAINED;
    let idle = || UiEventBody::AgentStatus {
        state: hatchling_core::ui::AgentState::Idle,
        detail: String::new(),
    };
    let bus = Bus::starting_at(0);
    bus.push(String::new(), idle());
    bus.push_kept(String::new(), idle(), Some(5));
    for _ in 0..most {
        bus.push(String::new(), idle());
    }
    let seqs: Vec<u64> = bus.after(None).iter().map(|event| event.seq).collect();
    assert_eq!(seqs.len(), most);
    assert_eq!(seqs.get(..2), Some(&[1, 3][..]));
    bus.sent(1);
    bus.push(String::new(), idle());
    assert_eq!(bus.after(None).first().map(|event| event.seq), Some(3));

    let bus = Bus::starting_at(0);
    for number in 0..=u64::try_from(most).unwrap() {
        bus.push_kept(String::new(), idle(), Some(number));
    }
    assert_eq!(bus.after(None).len(), most);
    assert_eq!(bus.after(None).first().map(|event| event.seq), Some(1));
    assert!(!bus.holds(0) && bus.holds(1), "what it stood for goes too");
}

/// A schedule's answer with no app open is there after a restart (#1354),
/// and goes once an app was sent it, as the scheduler next looks. One whose
/// delivery fails is held no longer, and one that can't be held is
/// delivered all the same.
#[test]
fn an_answer_no_app_was_sent_is_there_after_a_restart() {
    use hatchling_scheduler::Delivery as _;
    let (dir, key) = fresh("restart");
    let store = ConversationStore::at(&dir.0, &key);
    let started = || {
        let hub = LocalHub::new(OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        crate::api_ops::keep_for_the_app(&hub, &bus);
        show(&bus, &store.unseen().unwrap());
        (hub, bus)
    };
    let (hub, bus) = started();
    let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub)).held_until_seen(Some(&store));
    assert_eq!(
        delivery.deliver_answer("local", "It rained.", Some("run-1"), false),
        Ok(true)
    );
    delivery.deliver_notice("local", "It failed.").unwrap();
    assert_eq!(shown(&bus).len(), 2);

    let (hub, bus) = started();
    let on = shown(&bus);
    let on: Vec<(ChatAuthor, &str)> = on
        .iter()
        .map(|(author, _, text)| (*author, text.as_str()))
        .collect();
    assert_eq!(
        on,
        [
            (ChatAuthor::System, UNSEEN),
            (ChatAuthor::Agent, "It rained."),
            (ChatAuthor::System, "It failed."),
        ]
    );
    for event in bus.after(None) {
        bus.sent(event.seq);
    }
    assert_eq!(held(&store).len(), 2, "until the scheduler next looks");
    crate::schedule_ops::let_go(&store, &hub.take_reached());
    let (hub, bus) = started();
    assert_eq!(shown(&bus), []);

    let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub)).held_until_seen(Some(&store));
    fail_next(Step::TempWrite);
    assert_eq!(delivery.deliver_verbatim("local", "all the same"), Ok(true));
    assert_eq!(shown(&bus).len(), 1);
    assert_eq!(held(&store), [""; 0]);
    hub.set_fallback(Box::new(|_: &hatchling_channel::Cleared| {
        Err(hatchling_channel::Error::Backend(String::from("gone")))
    }));
    assert!(delivery.deliver_verbatim("local", "lost").is_err());
    assert_eq!(held(&store), [""; 0]);
}
