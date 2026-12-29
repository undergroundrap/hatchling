use std::sync::Arc;

use hatchling_channel::{LocalHub, OutputGate};
use hatchling_vault::fault::{Step, fail_from, fail_next, fail_no_more, fail_nth};
use hatchling_vault::{MasterKey, Secret};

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
        asked: None,
        from_outside: false,
        aside: false,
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
    let vault = store.install().unwrap();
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

/// A read that fails in passing lets go of none, once or twice in a row: one
/// that wasn't read then is there the next time, and isn't counted as lost.
#[test]
fn what_cant_be_read_now_is_there_the_next_time() {
    let (dir, key) = fresh("passing");
    let store = ConversationStore::at(&dir.0, &key);
    let texts = ["a", "b", "c"];
    for text in texts {
        store.hold_unseen(&said(text)).unwrap();
    }
    for times in [1, 2] {
        let (mut nth, mut fewer) = (0, 0);
        loop {
            fail_from(Step::Read, nth, times);
            let shown = store
                .unseen()
                .map(|unseen| (unseen.said.len(), unseen.lost));
            let came = fail_no_more();
            assert!(
                !shown.as_ref().is_ok_and(|(_, lost)| *lost > 0),
                "{times} {nth}"
            );
            fewer += usize::from(shown.is_ok_and(|(said, _)| said < texts.len()));
            assert_eq!(held(&store), texts, "{times} {nth}");
            assert_eq!(store.unseen().unwrap().lost, 0, "{times} {nth}");
            if !came {
                break;
            }
            nth += 1;
        }
        assert_eq!(fewer > 0, times == 2, "{times}: {fewer} of {nth}");
    }
}

/// A new conversation the owner starts takes them with it; one that starts
/// because the old one couldn't be read keeps them.
#[test]
fn only_the_owners_new_conversation_removes_them() {
    let (dir, key) = fresh("new");
    let store = ConversationStore::at(&dir.0, &key);
    store.hold_unseen(&said("a")).unwrap();
    let vault = store.install().unwrap();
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
        told: Vec::new(),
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
                told: Vec::new(),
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
        chat_id: None,
        waits_for: None,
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
    let main = crate::api_ops::LOCAL_CHAT;
    assert!(
        !bus.holds(main, 0) && bus.holds(main, 1),
        "what it stood for goes too"
    );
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
        show(&*bus, &store.unseen().unwrap());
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
    crate::schedule_ops::let_go(&store, &hub);
    let (hub, bus) = started();
    let again: Vec<String> = shown(&bus).into_iter().map(|(_, _, text)| text).collect();
    assert_eq!(again, [TOLD, "It rained."], "#1505: but not the notice");

    let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub)).held_until_seen(Some(&store));
    fail_next(Step::TempWrite);
    assert_eq!(delivery.deliver_verbatim("local", "all the same"), Ok(true));
    assert_eq!(shown(&bus).len(), 3);
    assert_eq!(held(&store), [""; 0]);
    hub.set_fallback(Box::new(|_: &hatchling_channel::Cleared| {
        Err(hatchling_channel::Error::Backend(String::from("gone")))
    }));
    assert!(delivery.deliver_verbatim("local", "lost").is_err());
    let told = store.unseen().unwrap().told.len();
    assert_eq!(told, 1, "what no one could take wasn't said");
    assert_eq!(held(&store), [""; 0]);
}

/// `text`, said by a run `ago` seconds before now.
fn answer(text: &str, ago: i64) -> Said {
    let at = Timestamp::from_second(Timestamp::now().as_second() - ago).unwrap();
    Said {
        at: at.to_string(),
        ..said(text)
    }
}

/// What was told, oldest first.
fn told(store: &ConversationStore<'_>) -> Vec<String> {
    let told = store.unseen().unwrap().told.into_iter();
    told.map(|said| said.text).collect()
}

/// #1505: a schedule's answer an app was sent is told again after a restart,
/// under a notice, before what no app was sent. A notice of Hatchling's own
/// isn't, nor one that couldn't be delivered, nor one a week old.
#[test]
fn an_answer_an_app_was_sent_is_told_again() {
    // Written out: by the constant alone, any length would do.
    assert_eq!(TOLD_SECS, 604_800);
    let (dir, key) = fresh("told");
    let store = ConversationStore::at(&dir.0, &key);
    let hold = |said: &Said| store.hold_unseen(said).unwrap();
    let old = hold(&answer("old", TOLD_SECS));
    let bread = hold(&answer("the bread", TOLD_SECS - 60));
    let notice = hold(&Said {
        notice: true,
        ..answer("a notice", 1)
    });
    let failed = hold(&answer("not delivered", 1));
    hold(&answer("not seen", 1));
    let hub = LocalHub::new(OutputGate::disabled());
    store.unsaid(&hub, failed).unwrap();
    store.seen(&[old, bread, notice]).unwrap();
    store.seen(&[bread]).unwrap();
    assert_eq!(told(&store), ["the bread"]);
    assert_eq!(held(&store), ["not seen"]);
    let bus = Bus::starting_at(1);
    let kept = store.unseen().unwrap();
    show(&bus, &kept);
    let says: Vec<_> = shown(&bus)
        .into_iter()
        .map(|(author, _, text)| (author, text))
        .collect();
    let expected = [
        (ChatAuthor::System, TOLD),
        (ChatAuthor::Agent, "the bread"),
        (ChatAuthor::System, UNSEEN),
        (ChatAuthor::Agent, "not seen"),
    ];
    assert_eq!(
        says,
        expected.map(|(author, text)| (author, text.to_owned()))
    );
    let only = Unseen {
        said: Vec::new(),
        ..kept
    };
    let bus = Bus::starting_at(1);
    show(&bus, &only);
    assert_eq!(shown(&bus).len(), 2, "with nothing unseen, no word of it");
}

/// The newest are kept, no slot is left behind, and the owner's new
/// conversation takes them.
#[test]
fn the_newest_told_are_kept() {
    let (dir, key) = fresh("told-most");
    let store = ConversationStore::at(&dir.0, &key);
    for at in 0..MOST_TOLD + 3 {
        let number = store.hold_unseen(&answer(&at.to_string(), 1)).unwrap();
        store.seen(&[number]).unwrap();
    }
    let newest: Vec<String> = (3..MOST_TOLD + 3).map(|at| at.to_string()).collect();
    assert_eq!(told(&store), newest);
    let slots = || {
        let vault = store.vault().unwrap();
        let there = |slot: &u64| {
            let name = ConversationStore::name(&told_entry(*slot)).unwrap();
            vault.fetch(&name).is_ok()
        };
        (0..TOLD_SLOTS).filter(there).count()
    };
    assert_eq!(slots(), MOST_TOLD);
    store.start_new(|| {}).unwrap();
    assert_eq!(told(&store), [""; 0]);
    assert_eq!(slots(), 0);
}

/// A stop after an answer is told and before it's let go of as unseen shows
/// it once, as unseen, and never as told while it can't be read there.
#[test]
fn one_in_both_is_shown_once() {
    let (dir, key) = fresh("told-both");
    let store = ConversationStore::at(&dir.0, &key);
    let number = store.hold_unseen(&answer("a", 1)).unwrap();
    // The answer's and its list's are the first two: the third is the list
    // of the unseen.
    fail_nth(Step::TempWrite, 2);
    assert!(store.seen(&[number]).is_err());
    assert_eq!(
        (held(&store), told(&store)),
        (vec![String::from("a")], vec![])
    );
    let mut nth = 0;
    loop {
        fail_from(Step::Read, nth, 2);
        let shown = store.unseen().map(|unseen| unseen.told.len());
        let came = fail_no_more();
        assert!(!shown.is_ok_and(|told| told > 0), "{nth}");
        if !came {
            break;
        }
        nth += 1;
    }
    store.seen(&[number]).unwrap();
    assert_eq!(
        (held(&store), told(&store)),
        (vec![], vec![String::from("a")])
    );
}

/// What the owner forgets takes what says it, and nothing else.
#[test]
fn whats_forgotten_isnt_told_again() {
    let (dir, key) = fresh("told-forgotten");
    let store = ConversationStore::at(&dir.0, &key);
    for text in ["the dentist at three", "the bread"] {
        let number = store.hold_unseen(&answer(text, 1)).unwrap();
        store.seen(&[number]).unwrap();
    }
    // Sent to an app, but the scheduler hasn't looked since.
    let late = store.hold_unseen(&answer("the dentist, moved", 1)).unwrap();
    let rain = store.hold_unseen(&answer("rain", 1)).unwrap();
    store
        .forget_told(ToldIn::Every, |text| text.contains("dentist"))
        .unwrap();
    assert_eq!(told(&store), ["the bread"]);
    store
        .forget_told(ToldIn::Every, |text| text.contains("snow"))
        .unwrap();
    assert_eq!(held(&store).len(), 2, "still shown until one is sent them");
    store.seen(&[late, rain]).unwrap();
    assert_eq!(told(&store), ["the bread", "rain"]);
    store.forget_told(ToldIn::Every, |_| true).unwrap();
    assert_eq!(told(&store), [""; 0]);
}

/// The list is brought in line when only what was told says it, so the gone
/// one takes no place of another, and when only what no app was sent does.
#[test]
fn a_forget_of_either_kind_is_listed() {
    let (dir, key) = fresh("told-either");
    let store = ConversationStore::at(&dir.0, &key);
    let tells = |text: &str| {
        let number = store.hold_unseen(&answer(text, 1)).unwrap();
        store.seen(&[number]).unwrap();
    };
    tells("the bread");
    tells("the dentist at three");
    store
        .forget_told(ToldIn::Every, |text| text.contains("dentist"))
        .unwrap();
    let more: Vec<String> = (1..MOST_TOLD).map(|at| format!("loaf {at}")).collect();
    for text in &more {
        tells(text);
    }
    assert_eq!(told(&store).len(), MOST_TOLD);
    assert_eq!(told(&store).first().unwrap(), "the bread");
    let late = store.hold_unseen(&answer("the dentist, moved", 1)).unwrap();
    store
        .forget_told(ToldIn::Every, |text| text.contains("dentist"))
        .unwrap();
    store.seen(&[late]).unwrap();
    assert_eq!(told(&store).last(), more.last());
}

/// A new conversation leaves nothing of what was told, nor the list of it.
#[test]
fn a_new_conversation_leaves_no_list_of_what_was_told() {
    let (dir, key) = fresh("told-new");
    let store = ConversationStore::at(&dir.0, &key);
    let bread = store.hold_unseen(&answer("the bread", 1)).unwrap();
    store.seen(&[bread]).unwrap();
    let is_listed = || {
        let vault = store.install().unwrap();
        let list = ConversationStore::read_whole::<Told>(&vault, TOLD_LIST);
        list.unwrap().is_some()
    };
    assert!(is_listed());
    store.start_new(|| {}).unwrap();
    assert!(!is_listed());
    assert_eq!(told(&store), [""; 0]);
}

/// #1506: what the owner forgot isn't told by what a schedule was asked
/// either, and what was asked for in a side chat, seen or not, is told to no
/// run: that chat may be kept separate.
#[test]
fn no_run_is_told_what_was_asked_aside_or_forgotten() {
    let (dir, key) = fresh("schedules-asked");
    let store = ConversationStore::at(&dir.0, &key);
    let hold = |said: &Said| store.hold_unseen(said).unwrap();
    let asked = |text: &str| Said {
        asked: Some(String::from("Remind me of the dentist.")),
        ..answer(text, 1)
    };
    let aside = |text: &str| Said {
        aside: true,
        ..answer(text, 1)
    };
    let sent = [
        hold(&asked("It's time.")),
        hold(&aside("The rent.")),
        hold(&answer("Rain.", 1)),
    ];
    store.seen(&sent).unwrap();
    hold(&asked("Time again."));
    hold(&aside("The rent, late."));
    let texts = || {
        let said = store.schedules_said().unwrap().into_iter();
        said.map(|said| said.text).collect::<Vec<_>>()
    };
    assert_eq!(texts(), ["It's time.", "Rain.", "Time again."]);
    assert_eq!(told(&store), ["It's time.", "The rent.", "Rain."]);
    store
        .forget_told(ToldIn::Every, |text| text.contains("dentist"))
        .unwrap();
    assert_eq!(texts(), ["Rain."]);
    assert_eq!(told(&store), ["The rent.", "Rain."]);
}

/// #1506: the chat's run is told what schedules said that no app was sent
/// yet, and what one was, once each and oldest first: no notice, nothing a
/// week old, and nothing the owner had forgotten.
#[test]
fn what_schedules_said_is_told_to_the_chat() {
    let (dir, key) = fresh("schedules-said");
    let store = ConversationStore::at(&dir.0, &key);
    let texts = || {
        let said = store.schedules_said().unwrap().into_iter();
        said.map(|said| said.text).collect::<Vec<_>>()
    };
    assert_eq!(texts(), [""; 0]);
    let hold = |said: &Said| store.hold_unseen(said).unwrap();
    let bread = hold(&answer("the bread", 9));
    store.seen(&[bread]).unwrap();
    hold(&answer("old", TOLD_SECS));
    hold(&Said {
        notice: true,
        ..answer("a notice", 1)
    });
    hold(&answer("the dentist at three", 8));
    let rain = hold(&answer("rain", 7));
    assert_eq!(texts(), ["the bread", "the dentist at three", "rain"]);
    store
        .forget_told(ToldIn::Every, |text| text.contains("dentist"))
        .unwrap();
    assert_eq!(texts(), ["the bread", "rain"]);
    // A stop part way leaves one in both lists.
    fail_nth(Step::TempWrite, 2);
    assert!(store.seen(&[rain]).is_err());
    assert_eq!(texts(), ["the bread", "rain"]);

    // What was forgotten isn't known: none of it is told.
    let vault = store.vault().unwrap();
    let name = ConversationStore::name(TOLD_LIST).unwrap();
    vault
        .store(&name, &Secret::new(b"{".to_vec()).unwrap())
        .unwrap();
    assert!(store.schedules_said().is_err());
    store.start_new(|| {}).unwrap();
    assert_eq!(texts(), [""; 0], "a new conversation has none of it");
}

/// One kept by a release that didn't note whether its run read may hold
/// words from outside.
#[test]
fn one_kept_before_that_was_noted_may_be_from_outside() {
    let old = r#"{"at":"now","notice":false,"run":"run-1","text":"It rained."}"#;
    let read: Said = serde_json::from_str(old).unwrap();
    assert!(read.from_outside && read.aside);
    assert_eq!(read.asked, None);
}

/// What a schedule's run says is kept with whether that run read from
/// outside, and what the owner had asked of it (#1506).
#[test]
fn what_a_schedule_says_is_kept_with_what_its_run_read() {
    use hatchling_scheduler::Delivery as _;
    let (dir, key) = fresh("said-from");
    let store = ConversationStore::at(&dir.0, &key);
    let hub = LocalHub::new(OutputGate::disabled());
    crate::api_ops::keep_for_the_app(&hub, &Arc::new(Bus::starting_at(1)));
    let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub)).held_until_seen(Some(&store));
    let request = hatchling_scheduler::RunRequest {
        depth: 0,
        by: hatchling_scheduler::TaskBy::Owner,
        ..crate::run_launcher::tests::request(Vec::new())
    };
    let [read, clean] = ["run-1506d", "run-1506e"];
    crate::outside_reads::began(read, &request);
    crate::outside_reads::began(clean, &request);
    crate::outside_reads::read(read);
    for run in [Some(read), Some(clean), Some("run-1506f"), None] {
        delivery
            .deliver_scheduled("local", "It rained.", run, None)
            .unwrap();
    }
    // Asked for in a side chat that isn't there, or nobody said where: no run
    // is given it.
    let gone = hatchling_scheduler::AskedIn {
        chat_id: format!("chat-{:064x}", 7),
        deleted: None,
        apart: Some(false),
        back: None,
    };
    delivery
        .deliver_scheduled("local", "The rent is due.", Some(clean), Some(&gone))
        .unwrap();
    delivery
        .deliver_answer("local", "The rent is due.", Some(clean), false)
        .unwrap();
    assert_eq!(held(&store).len(), 6, "the app is shown each all the same");
    let kept: Vec<_> = store
        .schedules_said()
        .unwrap()
        .into_iter()
        .map(|said| (said.from_outside, said.asked))
        .collect();
    let asked = Some(String::from("t"));
    assert_eq!(
        kept,
        [
            (true, asked.clone()),
            (false, asked),
            (true, None),
            (true, None)
        ]
    );
}

/// What schedules said is set aside, whether an app was sent it or not: no run
/// is given it from then on, and the owner is shown it all the same. Whether
/// one could have been given any is said, which nothing set aside already was.
#[test]
fn whats_set_aside_is_given_to_no_run_and_that_is_said_once() {
    let (dir, key) = fresh("set-aside");
    let store = ConversationStore::at(&dir.0, &key);
    assert!(!store.sets_said_aside().unwrap(), "nothing was said");
    let bread = store.hold_unseen(&answer("the bread", 9)).unwrap();
    store.seen(&[bread]).unwrap();
    store.hold_unseen(&answer("rain", 7)).unwrap();
    assert_eq!(store.schedules_said().unwrap().len(), 2);
    assert!(store.sets_said_aside().unwrap(), "both could be given");
    assert!(store.schedules_said().unwrap().is_empty());
    assert_eq!(told(&store), ["the bread"]);
    assert_eq!(held(&store), ["rain"]);
    assert!(!store.sets_said_aside().unwrap(), "neither could be");
}

/// Of what no app was sent yet, a schedule's answer counts as one a run could
/// have been given, and a notice of Hatchling's own doesn't.
#[test]
fn an_answer_not_sent_yet_counts_and_a_notice_doesnt() {
    for (notice, counts) in [(false, true), (true, false)] {
        let (dir, key) = fresh(&format!("aside-unseen-{notice}"));
        let store = ConversationStore::at(&dir.0, &key);
        let said = Said {
            notice,
            ..answer("rain", 7)
        };
        store.hold_unseen(&said).unwrap();
        assert_eq!(store.sets_said_aside().unwrap(), counts);
    }
}

/// How many entries of those told are on the disk, by their names, whichever
/// slots there are.
fn told_files(dir: &std::path::Path) -> usize {
    let files = std::fs::read_dir(dir).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.contains("told-at-")).count()
}

/// Notes for runs and what an app was sent are held to a number each, so
/// neither takes a place of the other (#1505): the owner may not have seen what
/// an app was sent. A forget and a new conversation reach both.
#[test]
fn notes_take_no_place_of_what_an_app_was_sent() {
    let (dir, key) = fresh("note-places");
    let store = ConversationStore::at(&dir.0, &key);
    let tells = |text: String| {
        let number = store.hold_unseen(&answer(&text, 1)).unwrap();
        store.seen(&[number]).unwrap();
    };
    let notes = |text: String| {
        let note = Said {
            notice: true,
            ..answer(&text, 0)
        };
        assert_eq!(store.note_for_runs(&note, None, false), Ok(true));
    };
    let all = |kind: &str, from: usize| -> Vec<String> {
        (from..from + MOST_TOLD)
            .map(|at| format!("{kind} {at}"))
            .collect()
    };
    let for_runs = || -> Vec<String> {
        let said = store.schedules_said().unwrap().into_iter();
        let notes = said.filter(|said| said.notice);
        notes.map(|said| said.text).collect()
    };
    notes(String::from("note first"));
    for at in 0..MOST_TOLD {
        tells(format!("answer {at}"));
    }
    assert_eq!(for_runs(), ["note first"], "answers take none of a note's");
    for at in 0..MOST_TOLD + 2 {
        notes(format!("note {at}"));
    }
    assert_eq!(told(&store), all("answer", 0));
    assert_eq!(for_runs(), all("note", 2));
    tells(format!("answer {MOST_TOLD}"));
    assert_eq!(told(&store), all("answer", 1));
    assert_eq!(for_runs(), all("note", 2));
    assert_eq!(told_files(&dir.0), 2 * MOST_TOLD, "what went left its slot");

    store
        .forget_told(ToldIn::Every, |text| text.ends_with('4'))
        .unwrap();
    let left = (told(&store), for_runs());
    assert_eq!((left.0.len(), left.1.len()), (MOST_TOLD - 1, MOST_TOLD - 1));
    assert_eq!(told_files(&dir.0), 2 * MOST_TOLD - 2);
    store.start_new(|| {}).unwrap();
    assert_eq!((told(&store), for_runs()), (vec![], vec![]));
    assert_eq!(told_files(&dir.0), 0);
}

/// A note of what became of a schedule asked for in the chat is its next runs'
/// alone (#1494): the owner is shown it by no restart, and an app that's sent
/// what schedules said settles none of it. Set aside, it's given to none, which
/// is said as of any that could be.
#[test]
fn a_note_for_runs_is_given_and_never_shown() {
    let (dir, key) = fresh("note");
    let store = ConversationStore::at(&dir.0, &key);
    let note = Said {
        notice: true,
        asked: Some(String::from("the dentist")),
        ..answer("The owner said no.", 0)
    };
    assert_eq!(store.note_for_runs(&note, None, false), Ok(true));
    let rain = store.hold_unseen(&answer("rain", 7)).unwrap();
    let given = || store.schedules_said().unwrap();
    // Oldest first, though the note was kept first.
    let texts: Vec<_> = given().into_iter().map(|said| said.text).collect();
    assert_eq!(texts, ["rain", "The owner said no."]);
    assert_eq!(
        (held(&store), told(&store)),
        (vec![String::from("rain")], vec![])
    );
    store.seen(&[rain]).unwrap();
    assert_eq!(told(&store), ["rain"]);
    assert_eq!(given().len(), 2);
    let bus = Bus::starting_at(1);
    show(&bus, &store.unseen().unwrap());
    let all: Vec<_> = shown(&bus).into_iter().map(|(.., text)| text).collect();
    assert_eq!(all, [TOLD, "rain"]);

    store
        .forget_told(ToldIn::Every, |text| text.contains("rain"))
        .unwrap();
    assert_eq!(given(), [note]);
    assert!(store.sets_said_aside().unwrap(), "it could be given");
    assert_eq!(given(), []);
    assert!(!store.sets_said_aside().unwrap(), "it can't be now");
}

/// The newest no stays for its week, however many newer notes there are, and
/// takes the place of the oldest of those: an older no goes for it, and so does
/// one past its week.
#[test]
fn the_newest_no_goes_for_no_newer_note() {
    const NO: &str = "The owner said no. It isn't to be asked for again unless the owner does.";
    let (dir, key) = fresh("note-no");
    let store = ConversationStore::at(&dir.0, &key);
    let notes = |text: &str, age: i64| {
        let note = Said {
            notice: true,
            ..answer(text, age)
        };
        assert_eq!(store.note_for_runs(&note, None, false), Ok(true));
    };
    let numbered = |from: usize| {
        (from..from + MOST_TOLD - 1)
            .map(|at| format!("note {at}"))
            .collect::<Vec<_>>()
    };
    let for_runs = || -> Vec<String> {
        let said = store.schedules_said().unwrap().into_iter();
        said.map(|said| said.text).collect()
    };
    assert!(!answer(NO, 1).is_a_no(), "a schedule may say so too");
    notes(&format!("First. {NO}"), 4);
    notes(&format!("Second. {NO}"), 3);
    for at in 0..2 * MOST_TOLD {
        notes(&format!("note {at}"), 2);
    }
    let mut all = vec![format!("Second. {NO}")];
    all.extend(numbered(MOST_TOLD + 1));
    assert_eq!(for_runs(), all);
    assert_eq!(told_files(&dir.0), MOST_TOLD);
    // A newer one, and then the older goes like any other.
    notes(&format!("Third. {NO}"), 1);
    let left = for_runs();
    assert_eq!(left.last(), Some(&format!("Third. {NO}")));
    assert_eq!(left.get(..MOST_TOLD - 1).unwrap(), numbered(MOST_TOLD + 1));

    let (dir, key) = fresh("note-no-past");
    let store = ConversationStore::at(&dir.0, &key);
    for (text, age) in std::iter::once((NO, TOLD_SECS + 60)).chain([("later", 1); MOST_TOLD]) {
        let note = Said {
            notice: true,
            ..answer(text, age)
        };
        assert_eq!(store.note_for_runs(&note, None, false), Ok(true));
    }
    assert_eq!(store.schedules_said().unwrap().len(), MOST_TOLD);
}

/// A forget that couldn't remove what it forgot says so, and the next one
/// finishes it: what the list of those told names no more is on the disk no
/// more either, though that has nothing left to forget. One that stays keeps
/// none of the others there.
#[test]
fn a_forget_that_failed_is_finished_by_the_next() {
    let mut stayed = 0;
    for nth in 0.. {
        let (dir, key) = fresh(&format!("told-again-{nth}"));
        let store = ConversationStore::at(&dir.0, &key);
        for text in ["the dentist", "a dentist's bill", "the bread"] {
            let number = store.hold_unseen(&answer(text, 1)).unwrap();
            store.seen(&[number]).unwrap();
        }
        assert_eq!(told_files(&dir.0), 3);
        let forgets = || store.forget_told(ToldIn::Every, |text| text.contains("dentist"));
        fail_nth(Step::Remove, nth);
        let forgot = forgets();
        let failed = fail_no_more();
        assert_eq!(forgot.is_err(), failed, "{nth}");
        assert_eq!(told(&store), ["the bread"], "{nth}");
        stayed += usize::from(told_files(&dir.0) == 2);
        assert!(forgets().is_ok(), "{nth}");
        assert_eq!(told_files(&dir.0), 1, "{nth}");
        assert_eq!(told(&store), ["the bread"], "{nth}");
        if !failed {
            break;
        }
    }
    assert_eq!(stayed, 2, "each of the two, and never both");
}

/// With a list that doesn't read, nothing says what may stay: a forget leaves
/// none of what was told.
#[test]
fn a_forget_with_a_damaged_list_leaves_nothing_told() {
    let (dir, key) = fresh("told-damaged");
    let store = ConversationStore::at(&dir.0, &key);
    for text in ["the dentist", "the bread"] {
        let number = store.hold_unseen(&answer(text, 1)).unwrap();
        store.seen(&[number]).unwrap();
    }
    let vault = store.vault().unwrap();
    let name = ConversationStore::name(TOLD_LIST).unwrap();
    let damaged = Secret::new(b"{".to_vec()).unwrap();
    vault.store(&name, &damaged).unwrap();
    drop(vault);
    let forgot = store.forget_told(ToldIn::Every, |text| text.contains("dentist"));
    assert!(forgot.is_ok());
    assert_eq!(told_files(&dir.0), 0);
}
