//! A deleted side chat comes back, empty, for a schedule that was kept
//! (#1494).

use hatchling_core::ui::ChatMemory::{self, Separate, Shared};
use hatchling_scheduler::{AskedIn, ComesBack, Creator, FailureNotice};
use hatchling_vault::fault::{Step as At, fail_from, fail_no_more, fail_nth, stop_at};

use super::*;
use crate::api_ops::LOCAL_CHAT;
use crate::api_stream::Bus;
use crate::conversation_store::side::{Answers, MOST, Refused};

use crate::schedule_ops::{CAME_BACK, CHATS_UNREAD, HubDelivery, SealedScheduleStore};

/// A stream every chat of `broker` is shown on, any that comes back too.
fn shown_on(broker: &Broker<'_>) -> Arc<Bus> {
    let bus = Arc::new(Bus::starting_at(1));
    crate::api_ops::keep_for_the_app(&broker.main, &bus);
    for side in broker.sides.all() {
        crate::api_ops::keep_side_for_the_app(&side, &bus);
    }
    crate::app_stream::stream(broker.config).attach(Arc::clone(&bus));
    bus
}

/// Runs of schedules that are due together, which go at once.
fn together(first: u64) -> Echoes {
    let echoes = Echoes::from(first);
    echoes.together.set(true);
    echoes
}

/// The schedules of `broker`.
fn store_of<'k>(broker: &Broker<'k>) -> SealedScheduleStore<'k> {
    SealedScheduleStore::new(&broker.config.scheduler.root, broker.key)
}

/// What the schedule `id` says of the chat it was asked for in.
fn asked_of(broker: &Broker<'_>, id: &str) -> AskedIn {
    let all = store_of(broker).load().unwrap().into_iter();
    all.filter(|it| it.id == id)
        .find_map(|it| it.asked_in)
        .unwrap()
}

/// The side chats listed: what each is called and shares.
fn listed(broker: &Broker<'_>) -> Vec<(String, ChatMemory)> {
    let chats = broker.sides.list().unwrap().into_iter();
    chats.map(|chat| (chat.title, chat.memory)).collect()
}

/// A chat called "Taxes" that shares `memory`, with a schedule asked for in it
/// for each of `ids`: its id.
fn taxes(broker: &Broker<'_>, memory: ChatMemory, ids: &[&str]) -> String {
    let side = broker.sides.open_listed("Taxes", memory).unwrap().0;
    for id in ids {
        let asked = (&*side.id, Some(memory == Separate));
        schedules(broker, id, id, Some(asked));
    }
    side.id
}

fn line(id: &str) -> (String, String) {
    (id.to_owned(), String::from(CAME_BACK))
}

fn said(id: &str, task: &str) -> (String, String) {
    (id.to_owned(), format!("you said {task}"))
}

/// The names of `broker`'s files that are of the chat `id`.
fn files_of(broker: &Broker<'_>, id: &str) -> Vec<String> {
    let files = std::fs::read_dir(&broker.config.scheduler.conversation).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.contains(id)).collect()
}

/// It comes back once for both its schedules, under its name and with its
/// setting, says why first, and then answers. It's another chat all the same:
/// under another id, with nothing in it of what was deleted. From then on it's
/// a chat as any other, also after a restart.
#[test]
fn a_deleted_chat_comes_back_once_and_empty_for_what_was_kept() {
    for (n, memory) in [(0, Shared), (1, Separate)] {
        let (config, _scratch, key) = kept(&format!("back-{n}"));
        let echoes = together(0x1495_6000 + n * 0x100);
        let mut broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        let old = taxes(&broker, memory, &["one", "two"]);
        let side = broker.sides.get(&old).unwrap();
        crate::api_ops::keep_side_for_the_app(&side, &bus);
        sends(&side.hub, "sorrel");
        broker.settle(&echoes);
        fires(&broker, &echoes, "one");
        assert!(!files_of(&broker, &old).is_empty());
        broker.sides.remove(&old, &[]).unwrap();
        broker.settle(&echoes);
        assert_eq!(listed(&broker), [], "it comes back only to answer");
        assert_eq!(files_of(&broker, &old), [""; 0]);

        // Both are due then.
        fires(&broker, &echoes, "one");
        assert_eq!(listed(&broker), [(String::from("Taxes"), memory)]);
        let new = broker.sides.all().pop().unwrap();
        assert_ne!(new.id, old);
        let there = |all: Vec<(String, String)>| {
            let all = all.into_iter().filter(|(chat, _)| *chat != LOCAL_CHAT);
            all.collect::<Vec<_>>()
        };
        let both = [line(&new.id), said(&new.id, "one"), said(&new.id, "two")];
        assert_eq!(there(said_where(&bus)), both);
        assert_eq!(files_of(&broker, &old), [""; 0], "something of it is back");
        // Its first run is given nothing of before.
        echoes.asked();
        sends(&new.hub, "and?");
        broker.settle(&echoes);
        let asked = echoes.asked().pop().unwrap();
        assert_eq!(asked.side.as_deref(), Some(&*new.id));
        let shown = format!("{asked:?}");
        assert!(!shown.contains("sorrel"));

        drop(broker);
        let broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        fires(&broker, &echoes, "one");
        assert_eq!(listed(&broker), [(String::from("Taxes"), memory)]);
        let both = ["one", "two"].map(|task| said(&new.id, task));
        assert_eq!(said_where(&bus), both, "it's told once");
    }
}

/// One that's back takes nothing from another that's still away: that one keeps
/// the name it comes back by.
#[test]
fn one_that_is_back_leaves_another_its_name() {
    let (config, _scratch, key) = kept("back-other");
    let echoes = together(0x1495_ff00);
    let mut broker = Broker::started(&config, &key);
    for id in ["one", "two"] {
        let chat = taxes(&broker, Shared, &[id]);
        broker.sides.remove(&chat, &[]).unwrap();
    }
    broker.settle(&echoes);
    let names = || ["one", "two"].map(|id| asked_of(&broker, id).deleted);
    let called = Some(String::from("Taxes"));
    assert_eq!(names(), [called.clone(), called.clone()]);
    let back = asked_of(&broker, "one").chat_id;
    store_of(&broker).chat_is_back(&back).unwrap();
    assert_eq!(names(), [None, called]);
}

/// How it shared is kept with the schedule. When that isn't there, as with one
/// deleted before it was kept, it's a separate chat: none shares by mistake.
#[test]
fn it_comes_back_separate_when_how_it_shared_isnt_known() {
    let (config, _scratch, key) = kept("back-unknown");
    let echoes = together(0x1494_e400);
    let broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = format!("chat-{:064x}", 0x1494);
    schedules(&broker, "one", "one", Some((&old, Some(false))));
    let store = store_of(&broker);
    let mut before = store.load().unwrap().pop().unwrap();
    assert!(store.cancel("one", Creator::Owner).unwrap());
    before.asked_in.as_mut().unwrap().deleted = Some(String::from("Taxes"));
    assert!(store.insert(&before).unwrap());
    fires(&broker, &echoes, "one");
    assert_eq!(listed(&broker), [(String::from("Taxes"), Separate)]);
    let new = broker.sides.all().pop().unwrap().id;
    assert_ne!(new, old);
    assert_eq!(said_where(&bus), [line(&new), said(&new, "one")]);
    let asked = asked_of(&broker, "one");
    let back = ComesBack {
        was: old,
        memory: Separate,
        used_others: false,
    };
    assert_eq!((asked.deleted, asked.back), (None, Some(back)));
}

/// Only the one word for it brings it back sharing: with another, or nothing
/// that's a word at all, it's separate, and the schedule is read all the same.
#[test]
fn only_the_word_shared_brings_it_back_shared() {
    for (memory, expected) in [
        (r#","memory":"shared""#, Shared),
        (r#","memory":"separate""#, Separate),
        (r#","memory":"borrows""#, Separate),
        (",\"memory\":{\"from\":[\"chat-3\"]}", Separate),
        (r#","memory":null"#, Separate),
        ("", Separate),
    ] {
        let said = format!(
            r#"{{"chat_id":"chat-2","deleted":"Taxes","back":{{"was":"chat-1"{memory}}}}}"#
        );
        let asked: AskedIn = serde_json::from_str(&said).unwrap();
        assert_eq!(asked.back.as_ref().unwrap().memory, expected, "{memory}");
        let of = ["chat-1", "chat-2", "chat-3"].map(|id| asked.is_of(id));
        assert_eq!(of, [true, true, false], "it's known by both its ids");
    }
}

/// What a schedule says of whether its deleted chat ever used others (#1494) is
/// taken for a yes unless it's a plain no, or isn't there: no broker that wrote
/// none had chats that use others. One that never did writes nothing of it.
#[test]
fn one_that_used_others_is_said_to_unless_its_plainly_not() {
    for (written, expected) in [
        ("", false),
        (r#","used_others":false"#, false),
        (r#","used_others":true"#, true),
        (r#","used_others":null"#, true),
        (r#","used_others":"no""#, true),
        (",\"used_others\":{\"by\":[1]}", true),
    ] {
        let said = format!(r#"{{"chat_id":"chat-2","back":{{"was":"chat-1"{written}}}}}"#);
        let asked: AskedIn = serde_json::from_str(&said).unwrap();
        let back = asked.back.as_ref().unwrap();
        assert_eq!(back.used_others, expected, "{written}");
        let again = serde_json::to_string(&asked).unwrap();
        assert_eq!(again.contains("used_others"), expected);
    }
}

/// With as many side chats as there can be, it stays away: the main chat has
/// the answer, and why, and no run is given it. Once there's room, it's back.
#[test]
fn with_no_room_the_main_chat_has_the_answer_and_says_why() {
    let (config, _scratch, key) = kept("back-full");
    let echoes = together(0x1494_e500);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let last = (0..MOST).map(|_| broker.sides.open("Other").unwrap().id);
    let last = last.last().unwrap();
    fires(&broker, &echoes, "one");
    assert_eq!(broker.sides.all().len(), MOST);
    let why = "Asked in a chat you deleted, “Taxes”. It can't come back, as you have 32 side \
               chats, the most there can be.\n\nyou said one";
    assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), why.to_owned())]);
    let kept = broker.store(None).unseen().unwrap().said;
    assert!(kept.iter().all(|(_, said)| said.aside), "a run is given it");
    broker.sides.remove(&last, &[]).unwrap();
    broker.settle(&echoes);
    fires(&broker, &echoes, "one");
    let new = asked_of(&broker, "one").chat_id;
    let since: Vec<_> = said_where(&bus).split_off(1);
    assert_eq!(since, [line(&new), said(&new, "one")]);
}

/// Those the owner chose to cancel with it go, but for one of another chat,
/// and the others stay. With none left, it doesn't come back.
#[test]
fn only_its_own_schedules_are_cancelled_with_a_chat() {
    let (config, _scratch, key) = kept("back-cancel");
    let echoes = together(0x1494_e600);
    let mut broker = Broker::started(&config, &key);
    let old = taxes(&broker, Shared, &["one", "two"]);
    let _other = taxes(&broker, Shared, &["other"]);
    schedules(&broker, "main", "main", None);
    let ids = |broker: &Broker<'_>| {
        let all = store_of(broker).load().unwrap().into_iter();
        let mut ids: Vec<_> = all.map(|it| it.id).collect();
        ids.sort();
        ids
    };
    let named = ["one", "other", "main", "none"].map(String::from);
    assert_eq!(broker.sides.remove(&old, &named), Ok(1), "its own alone");
    assert_eq!(ids(&broker), ["main", "other", "two"], "at once");
    broker.settle(&echoes);
    assert_eq!(ids(&broker), ["main", "other", "two"]);
    fires(&broker, &echoes, "two");
    assert_eq!(listed(&broker).len(), 2);
    let new = asked_of(&broker, "two").chat_id;
    broker.sides.remove(&new, &[String::from("two")]).unwrap();
    broker.settle(&echoes);
    fires(&broker, &echoes, "main");
    assert_eq!(listed(&broker).len(), 1);
    assert_eq!(ids(&broker), ["main", "other"]);
}

/// One the owner cancelled with its chat, that couldn't be removed at once,
/// has its answer in the main chat, and doesn't bring the chat back.
#[test]
fn one_cancelled_that_is_still_there_does_not_bring_it_back() {
    let (config, _scratch, key) = kept("back-uncancelled");
    let echoes = together(0x1494_eb00);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    let asked = asked_of(&broker, "one");
    // The list is written, and then its index isn't.
    fail_nth(At::TempWrite, 1);
    let one = [String::from("one")];
    assert_eq!(broker.sides.remove(&old, &one), Ok(0), "none is yet");
    assert!(fail_no_more(), "nothing failed");
    assert_eq!(asked_of(&broker, "one"), asked);
    assert_eq!(broker_says(&broker, &asked), Ok(true));
    let line = "Asked in a chat you deleted, “Taxes”.\n\nThe rent is due.";
    assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), line.to_owned())]);
    assert_eq!(listed(&broker), []);
    broker.settle(&echoes);
    assert!(store_of(&broker).load().unwrap().is_empty());
}

/// Which schedules are the chat's can't be read: then none is cancelled, and
/// the chat stays too. Kept all the same, it can go.
#[test]
fn a_chat_stays_when_what_to_cancel_cant_be_read() {
    let (config, _scratch, key) = kept("back-unread");
    let broker = Broker::started(&config, &key);
    let old = taxes(&broker, Shared, &["one"]);
    let index = std::fs::read_dir(&config.scheduler.root).unwrap();
    let index = index.map(|file| file.unwrap().path());
    let index = index.filter(|path| {
        path.file_name()
            .is_some_and(|name| name == "schedule-index")
    });
    let index = index.last().unwrap();
    let was = std::fs::read(&index).unwrap();
    std::fs::write(&index, b"unread").unwrap();
    let one = [String::from("one")];
    let refused = broker.sides.remove(&old, &one);
    assert!(matches!(refused, Err(Refused::Store(_))), "{refused:?}");
    assert!(broker.sides.get(&old).is_some());
    std::fs::write(&index, was).unwrap();
    broker.sides.remove(&old, &one).unwrap();
    assert_eq!(store_of(&broker).load().unwrap(), []);
}

/// Stopped anywhere as the owner deletes it, the next start does the rest:
/// what they cancelled is gone, and what they kept brings it back. Before
/// anything was written down, nothing was done.
#[test]
fn a_stop_part_way_leaves_nothing_half_done() {
    stops_at_every_third(0);
}

/// The same, one place on: three tests, as each place takes two starts.
#[test]
fn a_stop_part_way_leaves_nothing_half_done_a_place_on() {
    stops_at_every_third(1);
}

/// The same, two places on.
#[test]
fn a_stop_part_way_leaves_nothing_half_done_two_places_on() {
    stops_at_every_third(2);
}

/// Stops a deletion at the write `first`, and at every third after it, till it
/// goes through; and the broker starts anew each time.
fn stops_at_every_third(first: usize) {
    let mut stops = first;
    loop {
        let (config, _scratch, key) = kept(&format!("back-stop-{stops}"));
        let echoes = together(0x1494_f000 + 0x10 * u64::try_from(stops).unwrap());
        let broker = Broker::started(&config, &key);
        let old = taxes(&broker, Shared, &["one", "two", "three"]);
        stop_at(stops);
        let _ = broker.sides.remove(&old, &[String::from("one")]);
        broker.sides.finish(&old);
        let stopped = fail_no_more();
        drop(broker);
        let broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        let is_there = broker.sides.get(&old).is_some();
        let left = store_of(&broker).load().unwrap().len();
        assert_eq!(left, if is_there { 3 } else { 2 }, "at {stops}");
        // Each that's there is due then.
        fires(&broker, &echoes, "two");
        let new = asked_of(&broker, "two").chat_id;
        assert_eq!(new == old, is_there, "at {stops}");
        let first = if is_there {
            said(&new, "one")
        } else {
            line(&new)
        };
        let mut all = vec![first, said(&new, "two"), said(&new, "three")];
        let mut told = said_where(&bus);
        assert_eq!(told.first(), all.first(), "at {stops}");
        all.sort();
        told.sort();
        assert_eq!(told, all, "at {stops}");
        assert_eq!(listed(&broker).len(), 1, "at {stops}");
        if !stopped {
            assert!(stops > 4, "nothing was stopped");
            return;
        }
        stops += 3;
    }
}

/// Stopped anywhere as it comes back, it's there once at the next answer, and
/// its owner is told why.
#[test]
fn a_stop_as_it_comes_back_leaves_one_that_says_why() {
    let mut stops = 0;
    loop {
        let (config, _scratch, key) = kept(&format!("back-half-{stops}"));
        let echoes = together(0x1495_0000 + 0x10 * u64::try_from(stops).unwrap());
        let mut broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        let old = taxes(&broker, Shared, &["one", "two"]);
        broker.sides.remove(&old, &[]).unwrap();
        broker.settle(&echoes);
        let asked = asked_of(&broker, "one");
        stop_at(stops);
        let said_it = broker_says(&broker, &asked);
        let stopped = fail_no_more();
        let told = said_where(&bus);
        drop(broker);
        let broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        fires(&broker, &echoes, "two");
        assert_eq!(listed(&broker).len(), 1, "at {stops}");
        let now = said_where(&bus);
        let in_it = |all: &[(String, String)]| all.contains(&line(&asked.chat_id));
        let kept = broker.store(Some(&asked.chat_id)).unseen().unwrap().said;
        let held = kept.iter().any(|(_, said)| said.text == CAME_BACK);
        assert!(in_it(&now) || held, "at {stops}: {told:?} {said_it:?}");
        assert!(now.contains(&said(&asked.chat_id, "two")), "at {stops}");
        if !stopped {
            assert!(stops > 1, "nothing was stopped");
            return;
        }
        stops += 1;
    }
}

/// Has a schedule `asked` in a chat answer, outside of any run.
fn broker_says(broker: &Broker<'_>, asked: &AskedIn) -> Result<bool, String> {
    let kept = broker.store(None);
    let chats = HubDelivery::new(Some(&broker.main)).beside(Some(&broker.sides));
    let chats = chats.held_until_seen(Some(&kept));
    chats.deliver_scheduled("local", "The rent is due.", None, Some(asked))
}

/// Deleted again as an answer is on its way, it comes back for that one, and
/// not under the id it had: the answer is said there and nowhere else.
#[test]
fn one_deleted_again_as_it_answers_comes_back_once_more() {
    let (config, _scratch, key) = kept("back-again");
    let echoes = together(0x1494_e700);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let mut was = taxes(&broker, Separate, &["one", "two"]);
    for _ in 0..3 {
        // As the run had it when it began.
        let asked = asked_of(&broker, "one");
        broker.sides.remove(&was, &[]).unwrap();
        broker.settle(&echoes);
        assert_eq!(broker_says(&broker, &asked), Ok(true));
        let now = asked_of(&broker, "one").chat_id;
        assert_eq!(now, asked_of(&broker, "two").chat_id);
        assert_ne!(now, was);
        let rent = (now.clone(), String::from("The rent is due."));
        assert_eq!(
            said_where(&bus),
            [line(&now), rent],
            "and what's gone is gone"
        );
        assert_eq!(listed(&broker), [(String::from("Taxes"), Separate)]);
        was = now;
    }
    // Cancelled meanwhile, no schedule has it any more: it stays away.
    let asked = asked_of(&broker, "one");
    let both = ["one", "two"].map(String::from);
    broker.sides.remove(&was, &both).unwrap();
    broker.settle(&echoes);
    assert_eq!(broker_says(&broker, &asked), Ok(true));
    assert_eq!(listed(&broker), []);
    let gone = "Asked in a chat you deleted.\n\nThe rent is due.";
    assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), gone.to_owned())]);
}

/// That a run failed brings it back too, and what's made for a page doesn't.
#[test]
fn a_notice_brings_it_back_and_a_page_does_not() {
    let (config, _scratch, key) = kept("back-notice");
    let echoes = together(0x1494_e800);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let asked = asked_of(&broker, "one");
    let chats = HubDelivery::new(Some(&broker.main)).beside(Some(&broker.sides));
    let page = crate::suggestions::IDEAS_PAGE;
    let shown = chats.deliver_scheduled(page, "An idea.", None, Some(&asked));
    assert_eq!(shown, Ok(true));
    assert_eq!((listed(&broker), said_where(&bus)), (vec![], vec![]));
    let failed = FailureNotice {
        schedule_id: String::from("one"),
        task: None,
        started: true,
        ending: None,
        asked_in: Some(asked.clone()),
        lost_script: false,
        tries: None,
        last: false,
    };
    chats.notify_failure("local", &failed).unwrap();
    let all = said_where(&bus);
    let chats: Vec<&str> = all.iter().map(|(chat, _)| &**chat).collect();
    assert_eq!(chats, [&*asked.chat_id; 2], "{all:?}");
    assert_eq!(all.first(), Some(&line(&asked.chat_id)));
}

/// One that fires once and is due already brings it back too, and is done then.
#[test]
fn one_that_fires_once_brings_it_back() {
    let (config, _scratch, key) = kept("back-once");
    let echoes = together(0x1494_e900);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    let store = store_of(&broker);
    let mut once = store.load().unwrap().pop().unwrap();
    assert!(store.cancel("one", Creator::Owner).unwrap());
    once.when = hatchling_core::ScheduleSpec::Once {
        at: String::from("2026-01-01T09:00"),
        tz: String::from("UTC"),
    };
    once.next_due = Timestamp::now().as_second() - 60;
    assert!(store.insert(&once).unwrap());
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let new = asked_of(&broker, "one").chat_id;
    fires(&broker, &echoes, "one");
    assert_eq!(said_where(&bus), [line(&new), said(&new, "one")]);
    assert_eq!(store.load().unwrap(), []);
    assert_eq!(listed(&broker).len(), 1);
}

/// One that couldn't be put on the list doesn't come back: the main chat has
/// the answer, and says that.
#[test]
fn a_chat_that_cant_be_listed_stays_away() {
    let (config, _scratch, key) = kept("back-fails");
    let echoes = together(0x1494_ea00);
    let mut broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let asked = asked_of(&broker, "one");
    fail_from(At::TempWrite, 0, usize::MAX);
    assert_eq!(broker_says(&broker, &asked), Ok(true));
    assert!(fail_no_more(), "nothing failed");
    assert_eq!(listed(&broker), []);
    let why = "Asked in a chat you deleted, “Taxes”. It couldn't come back: the broker's log \
               says why.\n\nThe rent is due.";
    assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), why.to_owned())]);
}

/// The `file` of `broker`'s schedules, which can't be read from here on, and
/// what was in it.
fn spoiled(broker: &Broker<'_>, file: &str) -> (std::path::PathBuf, Vec<u8>) {
    let path = broker.config.scheduler.root.join(file);
    let was = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"unread").unwrap();
    (path, was)
}

/// How a chat comes back can't be kept as it's deleted, as which schedules there
/// are, or one of them, can't be read. Its line stays for that, and what's to
/// be answered there comes in the main chat, until the next start keeps it: then
/// the chat comes back, and shares what it did.
#[test]
fn one_whose_schedules_couldnt_be_told_comes_back_after_a_restart() {
    for (n, file) in [(0, "schedule-index"), (1, "schedule-one")] {
        let (config, _scratch, key) = kept(&format!("back-untold-{n}"));
        let echoes = together(0x1495_1000 + n * 0x100);
        let broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        let old = taxes(&broker, Shared, &["one"]);
        broker.sides.set_memory(&old, Separate, &[]).unwrap();
        let (path, was) = spoiled(&broker, file);
        assert_eq!(broker.sides.remove(&old, &[]), Ok(0));
        broker.sides.finish(&old);
        std::fs::write(&path, was).unwrap();
        assert_eq!(listed(&broker), []);
        fires(&broker, &echoes, "one");
        let main = "Asked in a chat you deleted, “Taxes”.\n\nyou said one";
        assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), main.to_owned())]);

        drop(broker);
        let broker = Broker::started(&config, &key);
        let bus = shown_on(&broker);
        fires(&broker, &echoes, "one");
        assert_eq!(listed(&broker), [(String::from("Taxes"), Separate)]);
        let new = asked_of(&broker, "one").chat_id;
        assert_ne!(new, old);
        assert_eq!(said_where(&bus), [line(&new), said(&new, "one")]);
    }
}

/// A chat came back, and any one write of that failed, so its schedule may say
/// still that it's away. Its owner has it kept separate, and deletes it, while
/// the schedules can't be read. It never comes back sharing, nor under an id
/// that any chat had.
#[test]
fn one_kept_separate_since_never_comes_back_shared_or_as_what_it_was() {
    let mut away = 0;
    for nth in 0.. {
        let (config, _scratch, key) = kept(&format!("back-twice-{nth}"));
        let echoes = together(0x1495_2000 + 0x10 * u64::try_from(nth).unwrap());
        let mut broker = Broker::started(&config, &key);
        let _bus = shown_on(&broker);
        let first = taxes(&broker, Shared, &["one"]);
        broker.sides.remove(&first, &[]).unwrap();
        broker.settle(&echoes);
        let second = asked_of(&broker, "one");
        fail_nth(At::TempWrite, nth);
        let _ = broker_says(&broker, &second);
        let has_failed = fail_no_more();
        let second = second.chat_id;
        if broker.sides.get(&second).is_some() {
            away += usize::from(asked_of(&broker, "one").deleted.is_some());
            broker.sides.set_memory(&second, Separate, &[]).unwrap();
            let (index, was) = spoiled(&broker, "schedule-index");
            broker.sides.remove(&second, &[]).unwrap();
            broker.sides.finish(&second);
            std::fs::write(&index, was).unwrap();
            drop(broker);
            let broker = Broker::started(&config, &key);
            fires(&broker, &echoes, "one");
            assert_eq!(listed(&broker), [(String::from("Taxes"), Separate)]);
            let third = asked_of(&broker, "one").chat_id;
            assert!(![&first, &second].contains(&&third), "at {nth}");
        }
        if !has_failed {
            break;
        }
    }
    assert!(away > 0, "no write left the schedule saying it's away");
}

/// One that was cancelled with its chat, and is still there, doesn't hide where
/// the chat is from what else was asked for in it: that has it in the one chat
/// that comes back, and a second one never does.
#[test]
fn one_that_couldnt_be_cancelled_does_not_hide_where_the_chat_is() {
    let (config, _scratch, key) = kept("back-hidden");
    let echoes = together(0x1495_3000);
    let broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one", "two"]);
    let asked = asked_of(&broker, "one");
    fail_nth(At::TempWrite, 1);
    broker.sides.remove(&old, &[String::from("one")]).unwrap();
    assert!(fail_no_more(), "nothing failed");
    assert_eq!(asked_of(&broker, "one"), asked, "it's cancelled");
    let new = asked_of(&broker, "two").chat_id;
    assert_ne!(new, old);
    // A run that was going as it was deleted asks for more.
    schedules(&broker, "three", "three", None);
    store_of(&broker).keep_asked_in("three", &old).unwrap();
    assert_eq!(asked_of(&broker, "three").chat_id, new);
    assert_eq!(broker_says(&broker, &asked), Ok(true));
    let rent = (new.clone(), String::from("The rent is due."));
    assert_eq!(said_where(&bus), [line(&new), rent]);
    broker.sides.finish(&old);
    fires(&broker, &echoes, "two");
    assert_eq!(listed(&broker).len(), 1);
}

/// Once the list of chats can't be read, which there are isn't known: one that
/// was deleted doesn't come back then, and the main chat says why. It does once
/// the list can be read.
#[test]
fn with_the_chats_unread_none_comes_back() {
    let (config, _scratch, key) = kept("back-chats-unread");
    let echoes = together(0x1495_4000);
    let mut broker = Broker::started(&config, &key);
    let old = taxes(&broker, Shared, &["one"]);
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let asked = asked_of(&broker, "one");
    drop(broker);
    let chats = config.scheduler.conversation.join("chats");
    let was = std::fs::read(&chats).unwrap();
    std::fs::write(&chats, b"unread").unwrap();
    let broker = Broker::started(&config, &key);
    assert!(broker.sides.is_unread());
    let bus = shown_on(&broker);
    fires(&broker, &echoes, "one");
    let main = format!("{CHATS_UNREAD}\n\nyou said one");
    assert_eq!(said_where(&bus), [(LOCAL_CHAT.to_owned(), main)]);
    assert_eq!(asked_of(&broker, "one"), asked);
    assert_eq!(broker.sides.all().len(), 0);

    drop(broker);
    std::fs::write(&chats, was).unwrap();
    let broker = Broker::started(&config, &key);
    let bus = shown_on(&broker);
    fires(&broker, &echoes, "one");
    let new = asked.chat_id;
    assert_eq!(said_where(&bus), [line(&new), said(&new, "one")]);
}

/// An answer that comes as its chat is being deleted, before its schedules say
/// how it comes back, waits for them to: then it's said in the chat that comes
/// back, and not in the main one.
#[test]
fn an_answer_waits_for_a_delete_to_be_whole() {
    let (config, _scratch, key) = kept("back-meanwhile");
    let broker = Broker::started(&config, &key);
    let old = taxes(&broker, Shared, &["one"]);
    let asked = asked_of(&broker, "one");
    let (sides, asked) = (&broker.sides, &asked);
    let (tells, told) = std::sync::mpsc::channel();
    let mut early = None;
    let there = std::thread::scope(|scope| {
        let meanwhile = || {
            scope.spawn(move || {
                let there = match sides.answers(asked, true) {
                    Answers::There { side, .. } => Some(side.id),
                    Answers::Deleted { .. } | Answers::Unread => None,
                };
                tells.send(there).unwrap();
            });
            early = told.recv_timeout(Duration::from_secs(1)).ok();
        };
        assert_eq!(sides.remove_then(&old, &[], meanwhile), Ok(0));
        early.clone().unwrap_or_else(|| told.recv().unwrap())
    });
    assert_eq!(early, None, "it didn't wait");
    assert_eq!(there, Some(asked_of(&broker, "one").chat_id));
    assert_ne!(there, Some(old));
}

/// One that comes back as the API starts, after the chats there are were gone
/// through and before what comes back is shown, is shown all the same.
#[test]
fn one_that_comes_back_as_the_app_starts_is_shown() {
    let (config, _scratch, key) = kept("back-as-it-starts");
    let echoes = together(0x1495_5000);
    let mut broker = Broker::started(&config, &key);
    let old = taxes(&broker, Shared, &["one"]);
    broker.sides.remove(&old, &[]).unwrap();
    broker.settle(&echoes);
    let asked = asked_of(&broker, "one");
    let bus = Arc::new(Bus::starting_at(1));
    crate::api::on_the_stream(&config, &bus, Some(&broker.sides), || {
        let _ = broker_says(&broker, &asked);
        assert!(broker.sides.get(&asked.chat_id).is_some());
    });
    let before = said_where(&bus).len();
    assert_eq!(broker_says(&broker, &asked), Ok(true));
    // Nobody could be told before that it's back.
    let new = asked.chat_id;
    let rent = (new.clone(), String::from("The rent is due."));
    assert_eq!(said_where(&bus).split_off(before), [line(&new), rent]);
}

/// A chat that used others, and was used by one, comes back using none, and
/// used by none (#1494): what the owner picked, they picked for the one that
/// they deleted. It says all the same that it once used others: what its
/// schedule was asked to do may be put in words of theirs. One that never did
/// comes back not saying so.
#[test]
fn one_that_used_others_comes_back_using_none() {
    let (config, _scratch, key) = kept("back-uses");
    let echoes = together(0x1495_3000);
    let broker = Broker::started(&config, &key);
    let _bus = shown_on(&broker);
    let old = taxes(&broker, Shared, &["one"]);
    let never = taxes(&broker, Separate, &["two"]);
    let picks = |of: &str| [String::from("shared"), of.to_owned()];
    let set = |id: &str, uses: &[String]| broker.sides.set_memory(id, Separate, uses);
    set(&old, &[]).unwrap();
    let other = broker.sides.open_listed("Other", Separate).unwrap().0.id;
    set(&other, &picks(&old)).unwrap();
    set(&other, &[]).unwrap();
    set(&old, &picks(&other)).unwrap();
    let third = broker.sides.open_listed("Third", Separate).unwrap().0.id;
    set(&third, &picks(&other)).unwrap();
    for (chat, its) in [(&old, "one"), (&never, "two")] {
        broker.sides.remove(chat, &[]).unwrap();
        broker.sides.finish(chat);
        fires(&broker, &echoes, its);
    }
    let [new, plain] = ["one", "two"].map(|its| asked_of(&broker, its).chat_id);
    let chats = broker.sides.list().unwrap();
    let of = |id: &str| {
        let line = chats.iter().find(|chat| chat.id == id).unwrap();
        (line.uses.clone(), line.used_others)
    };
    assert_ne!(new, old);
    assert_eq!(of(&new), (Vec::new(), true));
    assert_eq!(of(&plain), (Vec::new(), false));
    assert_eq!(of(&other), (Vec::new(), true));
    assert_eq!(of(&third), (picks(&other).to_vec(), true));
}
