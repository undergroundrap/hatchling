//! A schedule is answered in the chat it was asked for in (#1494).

use hatchling_core::ui::ChatMemory::{Separate, Shared};
use hatchling_scheduler::{FailureNotice, WaitNotice};

use super::*;
use crate::api_ops::LOCAL_CHAT;
use crate::api_stream::Bus;
use crate::chat_picks::Picks;
use crate::chat_reach::{Given, Reach};
use crate::conversation_store::unseen::{Said, ToldIn, UNSEEN};
use crate::schedule_ops::{CHATS_UNREAD, HubDelivery, SealedScheduleStore, let_go};

/// What the runs asked for since were given of what schedules said, by chat.
fn told(echoes: &Echoes) -> Vec<(Option<String>, Vec<String>)> {
    let asked = echoes.asked().into_iter();
    asked
        .map(|run| {
            let said = run.schedules_said.into_iter().map(|said| said.text);
            (run.side, said.collect())
        })
        .collect()
}

/// Has the next run of each chat, the main one first, asked for: what each was
/// told that schedules said.
fn told_next(broker: &mut Broker<'_>, echoes: &Echoes, sides: &[&Side]) -> Vec<Vec<String>> {
    echoes.asked();
    let main = broker.main.clone();
    for hub in std::iter::once(&main).chain(sides.iter().map(|side| &side.hub)) {
        sends(hub, "and?");
        broker.settle(echoes);
    }
    let ids = std::iter::once(None).chain(sides.iter().map(|side| Some(side.id.clone())));
    let (of, told): (Vec<_>, Vec<_>) = told(echoes).into_iter().unzip();
    assert_eq!(of, ids.collect::<Vec<_>>());
    told
}

fn echo(id: &str, task: &str) -> (String, String) {
    (id.to_owned(), format!("you said {task}"))
}

/// Each answer is said in the chat its schedule was asked for in, and that
/// chat's next run alone is told of it: in the main chat, in one that shares
/// and in one kept separate. The separate one's has neither memory nor goals,
/// and is of the time it was asked for: also once that chat shares.
#[test]
fn an_answer_is_said_and_given_where_it_was_asked() {
    let (config, _scratch, key) = kept("asked-where");
    let echoes = Echoes::from(0x1494_1000);
    let mut broker = Broker::started(&config, &key);
    let (taxes, trip) = (broker.open("Taxes"), broker.open("Trip"));
    broker.sides.set_memory(&trip.id, Separate, &[]).unwrap();
    broker.shown();
    for (id, task, asked) in [
        ("sch-1", "sorrel", None),
        ("sch-2", "medlar", Some((&*taxes.id, Some(false)))),
        ("sch-3", "rowan", Some((&*trip.id, Some(true)))),
    ] {
        schedules(&broker, id, task, asked);
        fires(&broker, &echoes, id);
    }
    let said = [
        echo("", "sorrel"),
        echo(&taxes.id, "medlar"),
        echo(&trip.id, "rowan"),
    ];
    assert_eq!(broker.shown(), said);
    let later = echoes.asked();
    let next = told_next(&mut broker, &echoes, &[&taxes, &trip]);
    assert_eq!(next, said.map(|(_, text)| [text]));

    let about = ["search", "list"].map(|action| ScheduleGrant::Memory {
        scope: String::from("user"),
        action: String::from(action),
    });
    let goals = ScheduleGrant::Goals {
        action: String::from("list"),
    };
    for memory in [Separate, Shared] {
        broker.sides.set_memory(&trip.id, memory, &[]).unwrap();
        let reaches = later.iter().map(|run| {
            let mut run = run.clone();
            run.grants.extend(about.iter().cloned());
            run.grants.push(goals.clone());
            let reach = Given::now(&config, &key, &run).reach().clone();
            (reach.clone(), reach.cut(run).grants.len())
        });
        let shared = || (Reach::Shared, 4);
        assert_eq!(
            reaches.collect::<Vec<_>>(),
            [shared(), shared(), (Reach::Separate(Picks::default()), 1)],
            "with the chat {memory:?}"
        );
    }
}

/// An answer that may say words from outside marks the conversation of the chat
/// it's said in, once a run there is given it, and no other chat's.
#[test]
fn an_answer_from_outside_marks_its_own_chat_alone() {
    let (config, _scratch, key) = kept("asked-outside");
    let echoes = Echoes::from(0x1494_2000);
    let mut broker = Broker::started(&config, &key);
    let (taxes, trip) = (broker.open("Taxes"), broker.open("Trip"));
    let clean = RunRequest {
        depth: 0,
        by: TaskBy::Owner,
        ..crate::run_launcher::tests::request(Vec::new())
    };
    // The last one's isn't known, so it's taken to be from outside.
    for number in [0x1494_2000, 0x1494_2001] {
        crate::outside_reads::began(&Echoes::cell(number), &clean);
    }
    for (id, side) in [
        ("sch-1", None),
        ("sch-2", Some(&trip)),
        ("sch-3", Some(&taxes)),
    ] {
        let asked = side.map(|side| (&*side.id, Some(false)));
        schedules(&broker, id, "look", asked);
        fires(&broker, &echoes, id);
    }
    let marked = |broker: &Broker<'_>| {
        [None, Some(&*taxes.id), Some(&*trip.id)].map(|side| broker.store(side).tainted().unwrap())
    };
    assert_eq!(marked(&broker), [false; 3], "nobody was given it yet");
    // Those runs themselves read nothing from outside either.
    let main = broker.main.clone();
    for (number, hub, side) in [
        (0x1494_2003, &trip.hub, Some(&trip)),
        (0x1494_2004, &main, None),
        (0x1494_2005, &taxes.hub, Some(&taxes)),
    ] {
        let request = RunRequest {
            chat: true,
            side: side.map(|side| side.id.clone()),
            ..clean.clone()
        };
        crate::outside_reads::began(&Echoes::cell(number), &request);
        sends(hub, "and?");
        broker.settle(&echoes);
    }
    let only_its_own = [false, true, false];
    assert_eq!(marked(&broker), only_its_own, "it was given what may be");
}

/// An answer that comes while the owner's message is being answered is a
/// message of its own: it's shown before that answer, is in no exchange, and
/// what waits is answered in its turn.
#[test]
fn an_answer_in_the_middle_of_an_exchange_is_its_own() {
    let (config, _scratch, key) = kept("asked-between");
    let echoes = Echoes::from(0x1494_3000);
    let its = Echoes::from(0x1494_3100);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("Taxes");
    schedules(&broker, "sch-1", "look", Some((&side.id, Some(false))));
    echoes.polls.set(1);
    sends(&side.hub, "first");
    assert_eq!(broker.turn(&echoes), Step::Started);
    sends(&side.hub, "second");
    fires(&broker, &its, "sch-1");
    broker.settle(&echoes);
    let said = ["look", "first", "second"].map(|task| echo(&side.id, task));
    assert_eq!(broker.shown(), said);
    let kept = broker.store(Some(&side.id)).resume().unwrap().exchanges;
    let kept: Vec<_> = kept
        .iter()
        .map(|one| (one.user.as_str(), one.assistant.as_str()))
        .collect();
    assert_eq!(
        kept,
        [("first", "you said first"), ("second", "you said second")]
    );
}

/// The owner's pause keeps back what a schedule's run came to, whichever chat
/// it would be said in: it's shown in none until they lift it, and there then.
#[test]
fn a_pause_keeps_an_answer_back_from_its_chat() {
    use hatchling_scheduler::Dispatcher;
    let (config, _scratch, key) = kept("asked-paused");
    let echoes = Echoes::from(0x1494_4000);
    let broker = Broker::started(&config, &key);
    let side = broker.open("Taxes");
    schedules(&broker, "sch-1", "look", Some((&side.id, Some(false))));
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let due = Timestamp::from_second(store.load().unwrap().first().unwrap().next_due).unwrap();
    let mut dispatcher = Dispatcher::default();
    let mut tick = |due| {
        let chats = broker.answered_in();
        crate::schedule_ops::dispatch_in(&mut dispatcher, &config, &key, chats, &echoes, due)
            .unwrap()
    };
    assert_eq!(tick(due).launched.len(), 1);
    let by = hatchling_core::ui::PausedBy::Owner;
    crate::pause_ops::pause(&config.scheduler, &key, due, by).unwrap();
    tick(due);
    assert_eq!(broker.shown(), []);
    assert!(
        broker
            .store(Some(&side.id))
            .unseen()
            .unwrap()
            .said
            .is_empty()
    );
    crate::pause_ops::resume(&config.scheduler, &key, due).unwrap();
    tick(due);
    assert_eq!(broker.shown(), [echo(&side.id, "look")]);
}

/// With a list of side chats that can't be read, what was asked for in one is
/// answered in the main chat, which says why, and no run is told of it: that
/// chat may have been kept separate. It's lost nowhere: a restart shows it.
#[test]
fn with_the_chats_unread_the_main_one_answers_and_says_so() {
    let (config, _scratch, key) = kept("asked-unread");
    let echoes = Echoes::from(0x1494_5000);
    let id = {
        let broker = Broker::started(&config, &key);
        let side = broker.open("Taxes");
        schedules(&broker, "sch-1", "look", Some((&side.id, Some(false))));
        side.id
    };
    std::fs::write(config.scheduler.conversation.join("chats"), b"unread").unwrap();
    let mut broker = Broker::started(&config, &key);
    assert!(broker.sides.is_unread());
    fires(&broker, &echoes, "sch-1");
    let answer = format!("{CHATS_UNREAD}\n\nyou said look");
    assert_eq!(broker.shown(), [(String::new(), answer.clone())]);
    assert_eq!(told_next(&mut broker, &echoes, &[]), [[""; 0]]);
    let kept = broker.store(None).unseen().unwrap().said;
    let kept: Vec<_> = kept.into_iter().map(|(_, said)| said.text).collect();
    assert_eq!(kept, [answer]);
    assert!(broker.store(Some(&id)).unseen().unwrap().said.is_empty());
}

/// An answer that comes as its chat is being deleted, its schedule cancelled
/// with it (#1494), is said in the main one, under that chat's name while
/// that's known, and to no run. Nothing is kept in a chat that's going, and
/// once it's gone nothing that a schedule said there is left.
#[test]
fn a_chat_that_goes_leaves_its_answers_to_the_main_one() {
    let (config, _scratch, key) = kept("asked-deleted");
    let echoes = Echoes::from(0x1494_6000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("Taxes");
    schedules(&broker, "sch-1", "look", Some((&side.id, Some(false))));
    fires(&broker, &echoes, "sch-1");
    let store = broker.store(Some(&side.id));
    assert_eq!(store.unseen().unwrap().said.len(), 1);
    broker.shown();
    let schedules = SealedScheduleStore::new(&config.scheduler.root, &key);
    let asked = schedules.load().unwrap().pop().unwrap().asked_in;
    let cancelled = [String::from("sch-1")];
    broker.sides.remove(&side.id, &cancelled).unwrap();
    assert!(schedules.load().unwrap().is_empty());
    let late = Said {
        at: Timestamp::now().to_string(),
        notice: false,
        run: None,
        text: String::from("late"),
        asked: None,
        from_outside: false,
        aside: false,
    };
    assert!(store.hold_unseen_in(&side.hub, late, Some(false)).is_err());
    let named = "Asked in a chat you deleted, “Taxes”.\n\nlook";
    for expected in [named, "Asked in a chat you deleted.\n\nlook"] {
        let main = broker.store(None);
        HubDelivery::new(Some(&broker.main))
            .beside(Some(&broker.sides))
            .held_until_seen(Some(&main))
            .deliver_scheduled("local", "look", None, asked.as_ref())
            .unwrap();
        assert_eq!(broker.shown(), [(String::new(), String::from(expected))]);
        broker.settle(&echoes);
    }
    assert_eq!(told_next(&mut broker, &echoes, &[]), [[""; 0]]);
    let left = std::fs::read_dir(&config.scheduler.conversation).unwrap();
    let mut left = left.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert!(!left.any(|name| name.contains(&side.id)));
}

/// The list of side chats cleared, as a reset of the conversation does, leaves
/// a schedule that no one told of its chat's name: its answer says that the
/// chat was deleted all the same, and it stays away.
#[test]
fn an_answer_says_its_chat_is_gone_also_without_a_name() {
    let (config, _scratch, key) = kept("asked-nameless");
    let echoes = Echoes::from(0x1494_b000);
    let id = Broker::started(&config, &key).open("Taxes").id;
    for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
        std::fs::remove_file(file.unwrap().path()).unwrap();
    }
    let mut broker = Broker::started(&config, &key);
    schedules(&broker, "sch-1", "look", Some((&id, Some(false))));
    fires(&broker, &echoes, "sch-1");
    let line = "Asked in a chat you deleted.\n\nyou said look";
    assert_eq!(broker.shown(), [(String::new(), String::from(line))]);
    assert_eq!(told_next(&mut broker, &echoes, &[]), [[""; 0]]);
    assert!(broker.sides.all().is_empty());
}

/// What was said in a chat while it shared stays its runs' to know once it's
/// separate, as the rest of its conversation does (WO-082): what a schedule
/// said there too, whether an app was sent it or not. What one says from then
/// on that was asked for before is shown, and given to none.
#[test]
fn what_was_said_while_a_chat_shared_stays_given_once_its_separate() {
    let (config, _scratch, key) = kept("asked-then-separate");
    let echoes = Echoes::from(0x1494_c000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("Trip");
    for (id, task) in [("sch-1", "seen"), ("sch-2", "unseen")] {
        schedules(&broker, id, task, Some((&side.id, Some(false))));
        fires(&broker, &echoes, id);
        if task == "seen" {
            for (number, _) in broker.store(Some(&side.id)).unseen().unwrap().said {
                side.hub.reached(number);
            }
            let_go(&broker.store(Some(&side.id)), &side.hub);
        }
    }
    sends(&side.hub, "hello");
    broker.settle(&echoes);
    broker.sides.set_memory(&side.id, Separate, &[]).unwrap();
    schedules(&broker, "sch-3", "late", Some((&side.id, Some(false))));
    fires(&broker, &echoes, "sch-3");
    let both = ["seen", "unseen"].map(|task| format!("you said {task}"));
    let next = told_next(&mut broker, &echoes, &[&side]);
    assert_eq!(next, [vec![], both.to_vec()]);
    let kept = broker.store(Some(&side.id)).resume().unwrap().exchanges;
    assert_eq!(kept.first().unwrap().user, "hello");
}

/// A chat's words don't cross with its setting, either way (WO-082): its runs
/// are told what a schedule says there only if it was asked for while the chat
/// was kept as it is now. One stored before that was noted is of neither. The
/// owner is shown each.
#[test]
fn an_answer_is_given_only_to_runs_of_its_own_time() {
    let (config, _scratch, key) = kept("asked-setting");
    let echoes = Echoes::from(0x1494_7000);
    let mut broker = Broker::started(&config, &key);
    let sides = [Shared, Separate].map(|memory| {
        let side = broker.open("Taxes");
        broker.sides.set_memory(&side.id, memory, &[]).unwrap();
        side
    });
    broker.shown();
    for (n, asked) in [None, Some(false), Some(true)].into_iter().enumerate() {
        for side in &sides {
            let id = format!("sch-{n}-{}", side.id);
            schedules(&broker, &id, &format!("{asked:?}"), Some((&side.id, asked)));
            fires(&broker, &echoes, &id);
            assert_eq!(broker.shown(), [echo(&side.id, &format!("{asked:?}"))]);
        }
    }
    let [shares, apart] = &sides;
    let next = told_next(&mut broker, &echoes, &[shares, apart]);
    let own = [
        vec![],
        vec!["you said Some(false)"],
        vec!["you said Some(true)"],
    ];
    assert_eq!(next, own);
    broker.shown();
    // Once the list can't be read, how a chat is kept isn't known either.
    std::fs::write(config.scheduler.conversation.join("chats"), b"unread").unwrap();
    for (n, asked) in [None, Some(false), Some(true)].into_iter().enumerate() {
        let id = format!("sch-unread-{n}");
        schedules(&broker, &id, "look", Some((&shares.id, asked)));
        fires(&broker, &echoes, &id);
        assert_eq!(broker.shown(), [echo(&shares.id, "look")]);
        let kept = broker.store(Some(&shares.id)).unseen().unwrap().said;
        assert!(kept.last().unwrap().1.aside, "{asked:?}");
    }
}

/// Once a separate chat shares, its runs are told nothing that schedules said
/// there before, whether an app was sent it or not: the owner has it still.
#[test]
fn what_schedules_said_apart_stays_apart_once_the_chat_shares() {
    let (config, _scratch, key) = kept("asked-afresh");
    let echoes = Echoes::from(0x1494_8000);
    let mut broker = Broker::started(&config, &key);
    let side = broker.open("Trip");
    broker.sides.set_memory(&side.id, Separate, &[]).unwrap();
    for (id, task) in [("sch-1", "seen"), ("sch-2", "unseen")] {
        schedules(&broker, id, task, Some((&side.id, Some(true))));
        fires(&broker, &echoes, id);
        if task == "seen" {
            for (number, _) in broker.store(Some(&side.id)).unseen().unwrap().said {
                side.hub.reached(number);
            }
            let_go(&broker.store(Some(&side.id)), &side.hub);
        }
    }
    let kept = |broker: &Broker<'_>| {
        let kept = broker.store(Some(&side.id)).unseen().unwrap();
        (kept.told.len(), kept.said.len())
    };
    assert_eq!(kept(&broker), (1, 1));
    let both = ["seen", "unseen"].map(|task| format!("you said {task}"));
    let next = told_next(&mut broker, &echoes, &[&side]);
    assert_eq!(next, [vec![], both.to_vec()]);
    broker.sides.set_memory(&side.id, Shared, &[]).unwrap();
    assert_eq!(told_next(&mut broker, &echoes, &[&side]), [[""; 0]; 2]);
    assert_eq!(kept(&broker), (1, 1), "the owner's to read");
}

/// That a run failed, was stopped or waited is told where it was asked for.
#[test]
fn what_became_of_a_run_is_told_where_it_was_asked() {
    let (config, _scratch, key) = kept("asked-notices");
    let broker = Broker::started(&config, &key);
    let side = broker.open("Taxes");
    broker.shown();
    let delivery = HubDelivery::new(Some(&broker.main)).beside(Some(&broker.sides));
    let there = hatchling_scheduler::AskedIn {
        chat_id: side.id.clone(),
        deleted: None,
        apart: Some(false),
        back: None,
    };
    let gone = hatchling_scheduler::AskedIn {
        deleted: Some(String::from("Old")),
        ..there.clone()
    };
    let named = "Asked in a chat you deleted, “Old”.\n\n";
    for (asked, chat, line) in [
        (None, "", ""),
        (Some(there), &*side.id, ""),
        (Some(gone), "", named),
    ] {
        let stopped = Some(hatchling_scheduler::Ending::Stopped(
            hatchling_scheduler::SentTo::Search,
        ));
        for ending in [None, stopped] {
            let failed = FailureNotice {
                schedule_id: String::from("sch-1"),
                task: None,
                started: true,
                ending,
                asked_in: asked.clone(),
                lost_script: false,
                tries: None,
                last: false,
            };
            delivery.notify_failure("local", &failed).unwrap();
        }
        let waited = WaitNotice {
            task: None,
            minutes: 5,
            still_low: false,
            asked_in: asked,
        };
        delivery.notify_waited("local", &waited).unwrap();
        let shown = broker.shown();
        assert_eq!(shown.len(), 3);
        for (at, text) in shown {
            assert_eq!(at, chat, "{text}");
            assert_eq!(text.starts_with(named), !line.is_empty(), "{text}");
        }
    }
}

/// What a schedule said in a side chat is kept with it until an app is sent
/// it, and shown there again after a restart. Each chat numbers its own, so
/// what an app is sent of one settles nothing of another.
#[test]
fn an_answer_no_app_was_sent_waits_in_its_chat() {
    let (config, _scratch, key) = kept("asked-restart");
    let echoes = Echoes::from(0x1494_9000);
    let started = || {
        let broker = Broker::started(&config, &key);
        let bus = Arc::new(Bus::starting_at(1));
        crate::api_ops::keep_for_the_app(&broker.main, &bus);
        for side in broker.sides.all() {
            crate::api_ops::keep_side_for_the_app(&side, &bus);
            conversation_store::show_side(&bus, &side);
        }
        (broker, bus)
    };
    let (broker, bus) = started();
    let id = broker.open("Taxes").id;
    let side = broker.sides.get(&id).unwrap();
    crate::api_ops::keep_side_for_the_app(&side, &bus);
    schedules(&broker, "sch-1", "sorrel", None);
    fires(&broker, &echoes, "sch-1");
    schedules(&broker, "sch-2", "medlar", Some((&id, Some(false))));
    fires(&broker, &echoes, "sch-2");
    let here = |chat: &str, task: &str| (chat.to_owned(), format!("you said {task}"));
    assert_eq!(
        said_where(&bus),
        [here(LOCAL_CHAT, "sorrel"), here(&id, "medlar")]
    );
    let held = |broker: &Broker<'_>| {
        [None, Some(&*id)].map(|side| broker.store(side).unseen().unwrap().said.len())
    };
    assert_eq!(held(&broker), [1, 1]);

    let (broker, bus) = started();
    let again = [(id.clone(), String::from(UNSEEN)), here(&id, "medlar")];
    assert_eq!(said_where(&bus), again);
    for event in bus.after(None) {
        bus.sent(event.seq);
    }
    // The scheduler lets go of what each chat's hub was told of.
    let now = Timestamp::now();
    let mut idle = hatchling_scheduler::Dispatcher::default();
    let chats = broker.answered_in();
    crate::schedule_ops::dispatch_in(&mut idle, &config, &key, chats, &echoes, now).unwrap();
    assert_eq!(held(&broker), [1, 0], "the main chat's is still held");
}

/// What's forgotten goes from what schedules said wherever that memory is: a
/// separate chat's own from that chat alone, and what's shared from the main
/// chat and each that shares, never from a separate one, whose memory of it is
/// its own: that some is left there is told. The owner's own press, on a memory
/// that's shared or on a separate chat's, reaches every chat, as it does their
/// messages.
#[test]
fn what_is_forgotten_goes_from_what_the_chats_that_share_it_were_told() {
    use crate::said_finds::Finds;
    const SOUP: &str = "The sorrel soup needs fresh cream, lemon and dill.";
    let (config, _scratch, key) = kept("asked-forgets");
    let echoes = Echoes::from(0x1494_d000);
    let broker = Broker::started(&config, &key);
    let sides = ["Shares", "Trip", "Other"].map(|title| broker.open(title));
    let [shares, trip, other] = &sides;
    for side in [trip, other] {
        broker.sides.set_memory(&side.id, Separate, &[]).unwrap();
    }
    let chats = [None, Some(shares), Some(trip), Some(other)];
    let say = |round: &str| {
        for (n, side) in chats.into_iter().enumerate() {
            for at in ["seen", "unseen"] {
                let id = format!("sch-{round}-{n}-{at}");
                let asked = side.map(|side| (&*side.id, Some(n > 1)));
                schedules(&broker, &id, SOUP, asked);
                fires(&broker, &echoes, &id);
                if at == "seen" {
                    let store = broker.store(side.map(|side| &*side.id));
                    let hub = side.map_or(&broker.main, |side| &side.hub);
                    for (number, _) in store.unseen().unwrap().said {
                        hub.reached(number);
                    }
                    let_go(&store, hub);
                }
            }
        }
    };
    let given = || {
        chats.map(|side| {
            let store = broker.store(side.map(|side| &*side.id));
            store.schedules_said().unwrap().len()
        })
    };
    let words = [String::from(SOUP)];
    let finds = |here: &str, apart, others: &[&str]| Finds::Of {
        here: here.to_owned(),
        apart,
        others: others.iter().map(|chat| (*chat).to_owned()).collect(),
        unread: false,
    };
    say("own");
    assert_eq!(given(), [2; 4]);
    let forget = |finds: &Finds| {
        let went = crate::said::forget_with(&config, &key, &words, &[], finds);
        assert!(!went.unread);
        assert_eq!(went.beyond, *finds != Finds::All, "whether some is left");
    };
    // No message says it, but what a schedule said elsewhere is left.
    forget(&finds(&trip.id, true, &[]));
    assert_eq!(given(), [2, 2, 0, 2], "its own chat's alone");
    forget(&finds(&shares.id, false, &[LOCAL_CHAT]));
    assert_eq!(given(), [0, 0, 0, 2], "what's shared");
    say("page");
    forget(&Finds::All);
    assert_eq!(given(), [0; 4], "the owner's own, of what's shared");
    say("own-page");
    assert_eq!(given(), [2; 4]);
    let went = crate::said::forget_of_chat(&config, &key, &words);
    assert!(!went.unread);
    assert_eq!(given(), [0; 4], "the owner's own, of what one chat has");
}

/// What the owner has forgotten goes from what schedules said in every chat.
#[test]
fn a_word_forgotten_goes_from_what_every_chat_was_told() {
    let (config, _scratch, key) = kept("asked-forgotten");
    let echoes = Echoes::from(0x1494_a000);
    let mut broker = Broker::started(&config, &key);
    let sides = ["Taxes", "Trip"].map(|title| broker.open(title));
    let [taxes, trip] = &sides;
    for (n, side) in [None, Some(taxes), Some(trip)].into_iter().enumerate() {
        for word in ["sorrel", "medlar"] {
            let id = format!("sch-{n}-{word}");
            let asked = side.map(|side| (&*side.id, Some(false)));
            schedules(&broker, &id, word, asked);
            fires(&broker, &echoes, &id);
        }
        let hub = side.map_or(&broker.main, |side| &side.hub);
        let store = broker.store(side.map(|side| &*side.id));
        for (number, _) in store.unseen().unwrap().said {
            hub.reached(number);
        }
        let_go(&store, hub);
        assert_eq!(store.unseen().unwrap().told.len(), 2);
    }
    let forgotten = broker.store(None);
    forgotten
        .forget_told(ToldIn::Every, |text| text.contains("sorrel"))
        .unwrap();
    let next = told_next(&mut broker, &echoes, &[taxes, trip]);
    assert_eq!(next, [["you said medlar"]; 3]);
}

/// A forget in one chat says whether a schedule told any other something, the
/// main one too: what an app was sent, and what none was yet.
#[test]
fn a_forget_in_one_chat_says_whether_others_were_told_something() {
    let (config, _scratch, key) = kept("asked-left");
    let echoes = Echoes::from(0x1494_e000);
    let broker = Broker::started(&config, &key);
    let [taxes, trip] = ["Taxes", "Trip"].map(|title| broker.open(title));
    let left = |broker: &Broker<'_>| {
        [&taxes, &trip].map(|side| {
            let main = broker.store(None);
            main.forget_told(ToldIn::Chat(&side.id), |_| false).unwrap()
        })
    };
    assert_eq!(left(&broker), [false; 2], "nothing was said");
    for (id, side, after) in [
        ("sch-1", Some(&trip), [true, false]),
        ("sch-2", None, [true, true]),
    ] {
        let asked = side.map(|side| (&*side.id, Some(false)));
        schedules(&broker, id, "look", asked);
        fires(&broker, &echoes, id);
        assert_eq!(left(&broker), after, "{id}, that no app was sent");
        let hub = side.map_or(&broker.main, |side| &side.hub);
        let store = broker.store(side.map(|side| &*side.id));
        for (number, _) in store.unseen().unwrap().said {
            hub.reached(number);
        }
        let_go(&store, hub);
        assert_eq!(left(&broker), after, "{id}, that an app was sent");
    }
}

/// What a script on a schedule printed is shown to the owner where they asked
/// for it, and given to no run, though the broker knows no run for it: not in
/// the main chat, nor in a side chat, nor once that was deleted. An agent's
/// answer whose run isn't known any more is given as ever.
#[test]
fn what_a_script_printed_is_given_to_no_run() {
    let (config, _scratch, key) = kept("asked-script");
    let broker = Broker::started(&config, &key);
    let side = broker.open("Taxes");
    let asked = |chat: &str, deleted: Option<&str>| hatchling_scheduler::AskedIn {
        chat_id: chat.to_owned(),
        deleted: deleted.map(str::to_owned),
        apart: Some(false),
        back: None,
    };
    let main = broker.store(None);
    let given = || {
        [None, Some(&*side.id)].map(|chat| {
            let said = broker.store(chat).schedules_said().unwrap().into_iter();
            said.map(|said| said.text).collect::<Vec<_>>()
        })
    };
    let there = asked(&side.id, None);
    let gone = asked("chat-gone", Some("Trip"));
    for asked_in in [None, Some(&there), Some(&gone)] {
        broker.shown();
        for is_printed in [true, false] {
            let delivery = HubDelivery::new(Some(&broker.main))
                .beside(Some(&broker.sides))
                .held_until_seen(Some(&main));
            let text = format!("zebra {is_printed}");
            let shown = if is_printed {
                delivery.deliver_printed("local", &text, asked_in)
            } else {
                delivery.deliver_scheduled("local", &text, None, asked_in)
            };
            assert_eq!(shown, Ok(true));
            let shown = broker.shown();
            assert!(
                shown.iter().any(|(_, said)| said.contains(&text)),
                "{asked_in:?}: the owner isn't shown it"
            );
        }
    }
    let agents = vec![String::from("zebra false")];
    assert_eq!(given(), [agents.clone(), agents]);
}
