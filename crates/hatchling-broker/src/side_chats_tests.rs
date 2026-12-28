use hatchling_channel::{ChannelId, IngressEvent, Message, OutputGate, SenderId};
use hatchling_core::conversation::{ChatExchange, Conversation};
use hatchling_vault::fault::{Step, fail_next};
use hatchling_vault::{MasterKey, Secret, StoreKeys};

use super::super::tests::{kept_running as kept, running};
use super::*;
use crate::in_flight::Note;

fn hub() -> LocalHub {
    LocalHub::new(OutputGate::disabled())
}

fn message(text: &str) -> Message {
    Message {
        sender: SenderId(String::from("api")),
        channel: ChannelId::local(),
        text: text.to_owned(),
    }
}

fn ids(chats: &SideChats<'_>) -> Vec<String> {
    chats.all().into_iter().map(|side| side.id).collect()
}

fn titles(store: &ConversationStore<'_>) -> Vec<String> {
    let listed = store.side_chats().unwrap().into_iter();
    listed.map(|chat| chat.title).collect()
}

/// The store of the side chat `id`.
fn of<'k>(config: &'k Config, key: &'k StoreKeys, id: &str) -> ConversationStore<'k> {
    ConversationStore::of(config, key)
        .unwrap()
        .in_chat(Some(id.to_owned()))
}

/// Writes one of everything a chat keeps in `store`, `said` in it.
fn fill(store: &ConversationStore<'_>, said: &str) {
    let one = Conversation {
        earlier: vec![said.to_owned()],
        exchanges: vec![ChatExchange {
            user: said.to_owned(),
            assistant: said.to_owned(),
        }],
    };
    let record = hatchling_core::run_record::RunRecord::new(&format!("run-{:024x}", 1));
    assert!(
        store
            .keep_if(|| true, &one, None, Some(&record), None)
            .unwrap()
    );
    assert!(store.carry_if(|| true, &[record], false, false).unwrap());
    let run = format!("run-{:024x}", 2);
    store
        .begin_in_flight(&Note::new(&run, said, 1), || false)
        .unwrap();
    store.hold_interrupted(2, |_| {}).unwrap();
    let run = format!("run-{:024x}", 3);
    store
        .begin_in_flight(&Note::new(&run, said, 1), || false)
        .unwrap();
    store.hold_interrupted(3, |_| {}).unwrap();
    let hub = hub();
    assert_eq!(hub.inject(message(said)), IngressEvent::Queued);
    assert!(store.keep_waiting(&hub).unwrap());
    store.hold_waited().unwrap();
    assert!(store.keep_waiting(&hub).unwrap());
    let run = format!("run-{:024x}", 4);
    store
        .begin_in_flight(&Note::new(&run, said, 1), || false)
        .unwrap();
}

/// Each file of `config`'s conversation store, by name, with its bytes.
fn files(config: &Config) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(&config.scheduler.conversation)
        .unwrap()
        .map(|file| {
            let file = file.unwrap();
            let name = file.file_name().into_string().unwrap();
            (name, std::fs::read(file.path()).unwrap())
        })
        .collect()
}

/// The names of the side chat `id`'s entries on disk.
fn left_of(config: &Config, id: &str) -> Vec<String> {
    let names = files(config).into_keys();
    names.filter(|name| name.contains(id)).collect()
}

/// WO-078: the owner opens side chats, names them again, and finds them at
/// the next start, in the order they were opened; each with an id of its
/// own.
#[test]
fn side_chats_are_opened_named_and_found_again() {
    let (config, _scratch, key) = kept("side-open");
    let store = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    assert_eq!(ids(&chats), [""; 0]);
    let first = chats.open("  Taxes ").unwrap();
    let second = chats.open("Trip \u{1f600}").unwrap();
    assert_ne!(first.id, second.id);
    assert!(is_id(&first.id) && is_id(&second.id));
    assert_eq!(titles(&store), ["Taxes", "Trip \u{1f600}"]);
    chats.rename(&first.id, "Taxes 2026").unwrap();
    let unknown = format!("{PREFIX}{}", "0".repeat(64));
    assert_eq!(chats.rename(&unknown, "x"), Err(Refused::Unknown));
    assert_eq!(chats.remove(&unknown, &[]), Err(Refused::Unknown));
    let again = SideChats::at_start(&config, &key, &hub());
    assert_eq!(ids(&again), [first.id, second.id]);
    assert_eq!(titles(&store), ["Taxes 2026", "Trip \u{1f600}"]);
}

/// The main chat has no id a rename or a removal could name, and its
/// entries can't be removed as a side chat's are.
#[test]
fn the_main_chat_cant_be_named_or_removed() {
    let (config, _scratch, key) = kept("side-main");
    let store = ConversationStore::of(&config, &key).unwrap();
    fill(&store, "main");
    let chats = SideChats::at_start(&config, &key, &hub());
    let before = files(&config);
    for id in ["", "local", "main"] {
        assert_eq!(chats.rename(id, "x"), Err(Refused::Unknown));
        assert_eq!(chats.remove(id, &[]), Err(Refused::Unknown));
        assert!(!is_id(id));
    }
    assert!(store.remove_side_chat().is_err());
    assert_eq!(files(&config), before);
}

/// A title is one line of 1 to 60 characters, and there are 32 chats at the
/// most: past that the next is refused, and none goes to make room.
#[test]
fn titles_and_the_number_of_side_chats_are_bounded() {
    let longest = "\u{e9}".repeat(MOST_TITLE_CHARS);
    assert_eq!(title_of(&longest), Some(longest.clone()));
    for bad in [
        "",
        "  ",
        "two\nlines",
        "two\u{2028}lines",
        "two\u{2029}lines",
        "bell\u{7}",
        &format!("{longest}x"),
    ] {
        assert_eq!(title_of(bad), None, "{bad:?}");
    }
    let (config, _scratch, key) = kept("side-most");
    let store = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    assert_eq!(chats.open("").unwrap_err(), Refused::Title);
    for number in 0..32 {
        chats.open(&format!("chat {number}")).unwrap();
    }
    assert_eq!(chats.open("one more").unwrap_err(), Refused::Full);
    assert_eq!(chats.all().len(), 32);
    assert_eq!(titles(&store).len(), 32);
}

/// A chat is in the list before anything of it is served or kept: with the
/// list not written there's no chat, and a stop right after it is an empty
/// chat at the next start.
#[test]
fn a_side_chat_is_listed_before_it_is_served() {
    let (config, _scratch, key) = kept("side-list-first");
    let chats = SideChats::at_start(&config, &key, &hub());
    fail_next(Step::TempWrite);
    assert!(matches!(chats.open("Secret title"), Err(Refused::Store(_))));
    assert_eq!(ids(&chats), [""; 0]);
    let store = ConversationStore::of(&config, &key).unwrap();
    assert_eq!(titles(&store), [""; 0]);
    let opened = chats.open("Kept").unwrap();
    assert_eq!(
        left_of(&config, &opened.id),
        [""; 0],
        "nothing but its line"
    );
    let again = SideChats::at_start(&config, &key, &hub());
    let [side]: [Side; 1] = again.all().try_into().unwrap();
    assert_eq!(side.id, opened.id);
    assert_eq!(
        side.start.resumed,
        super::super::Resumed::Kept(Conversation::default())
    );
}

/// The main chat's entries are named as they always were, and stay the same
/// byte for byte through everything a side chat does: opened, talked in,
/// started again, and removed.
#[test]
fn the_main_chats_entries_never_change_for_a_side_chat() {
    let (config, _scratch, key) = kept("side-bytes");
    let store = ConversationStore::of(&config, &key).unwrap();
    fill(&store, "said in main");
    let before = files(&config);
    let entries: Vec<&str> = before
        .keys()
        .map(String::as_str)
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(
        entries,
        [
            "assistant-0",
            "carried",
            "in-flight",
            "index",
            "interrupted",
            "numbers",
            "record-0",
            "unanswered",
            "user-0",
            "waited",
            "waiting",
        ]
    );
    let chats = SideChats::at_start(&config, &key, &hub());
    let same = || {
        let now = files(&config);
        before
            .iter()
            .all(|(name, bytes)| now.get(name) == Some(bytes))
    };
    let side = chats.open("Beside").unwrap();
    fill(&of(&config, &key, &side.id), "said beside");
    assert_eq!(left_of(&config, &side.id).len(), entries.len());
    assert!(same());
    of(&config, &key, &side.id).start_new(|| {}).unwrap();
    fill(&of(&config, &key, &side.id), "said beside again");
    let again = SideChats::at_start(&config, &key, &hub());
    assert!(same());
    again.remove(&side.id, &[]).unwrap();
    again.finish(&side.id);
    assert!(same());
    let mut left = files(&config);
    left.remove(LIST).unwrap();
    assert_eq!(left, before, "nothing but the list is new");
}

/// A side chat's entries are its own: what's kept in one is read in no
/// other, and an entry moved to another chat's name doesn't open.
#[test]
fn a_side_chats_entries_are_its_own() {
    let (config, _scratch, key) = kept("side-own");
    let main = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let (a, b) = (chats.open("a").unwrap().id, chats.open("b").unwrap().id);
    of(&config, &key, &a).taint_if(|| true).unwrap();
    let tainted = |store: &ConversationStore<'_>| store.tainted().unwrap();
    assert!(tainted(&of(&config, &key, &a)));
    assert!(!tainted(&main) && !tainted(&of(&config, &key, &b)));
    fill(&main, "in main");
    fill(&of(&config, &key, &a), "in a");
    fill(&of(&config, &key, &b), "in b");
    for (store, said) in [
        (&main, "in main"),
        (&of(&config, &key, &b), "in b"),
        (&of(&config, &key, &a), "in a"),
    ] {
        let kept = store.resume().unwrap();
        assert_eq!(kept.earlier, [said]);
        assert_eq!(kept.exchanges.first().unwrap().user, said);
        assert_eq!(store.waited().unwrap().unwrap().said, [said]);
        assert_eq!(store.interrupted().unwrap().unwrap().said, said);
        assert_eq!(store.in_flight().unwrap().unwrap().said, said);
    }
    // The memory loop reads the main chat's alone, and nothing of a side
    // chat's is set aside for it.
    of(&config, &key, &a).start_new(|| {}).unwrap();
    let read = super::super::tests::numbered(&main);
    let said: Vec<&str> = read.iter().map(|(_, one)| one.user.as_str()).collect();
    assert_eq!(said, ["in main"]);
    let aside = |name: &String| name.contains("aside");
    assert_eq!(files(&config).keys().find(|name| aside(name)), None);
    // The disk's holder puts one chat's words under another's name.
    let at = |name: String| config.scheduler.conversation.join(name);
    std::fs::copy(at(String::from("user-0")), at(format!("{b}-user-0"))).unwrap();
    assert!(of(&config, &key, &b).resume().is_err());
}

/// What the install keeps beside the conversation is one for all chats: the
/// skill descriptions held. What no app was sent yet is each chat's own, and a
/// new conversation there leaves the others' (#1494).
#[test]
fn what_is_the_installs_is_the_same_from_every_chat() {
    let (config, _scratch, key) = kept("side-install");
    let main = ConversationStore::of(&config, &key).unwrap();
    let id = SideChats::at_start(&config, &key, &hub())
        .open("a")
        .unwrap()
        .id;
    let side = of(&config, &key, &id);
    let texts = [String::from("Sorts files.")];
    side.describe(&texts).unwrap();
    assert_eq!(main.described().unwrap(), texts);
    let said = super::super::unseen::Said {
        at: String::from("now"),
        notice: false,
        run: None,
        text: String::from("It rained."),
        asked: None,
        from_outside: false,
        aside: false,
    };
    for store in [&main, &side] {
        store.hold_unseen(&said).unwrap();
    }
    side.start_new(|| {}).unwrap();
    let left = [&main, &side].map(|store| store.unseen().unwrap().said.len());
    assert_eq!(left, [1, 0]);
}

/// A chat that's removed is marked first and goes last from the list, and
/// none of its entries is left; the others stay. From the mark on it's
/// refused as one that isn't there.
#[test]
fn a_removed_side_chat_leaves_nothing() {
    let (config, _scratch, key) = kept("side-remove");
    let main = hub();
    let chats = SideChats::at_start(&config, &key, &main);
    let (gone, stays) = (chats.open("gone").unwrap(), chats.open("stays").unwrap());
    for (id, said) in [
        (&gone.id, "in the one gone"),
        (&stays.id, "in the one that stays"),
    ] {
        fill(&of(&config, &key, id), said);
        of(&config, &key, id).start_afresh().unwrap();
    }
    let others = left_of(&config, &stays.id);
    assert_eq!(gone.hub.inject(message("waits")), IngressEvent::Queued);
    chats.remove(&gone.id, &[]).unwrap();
    assert!(gone.is_going() && !stays.is_going());
    assert_eq!(chats.remove(&gone.id, &[]), Err(Refused::Unknown));
    assert_eq!(chats.rename(&gone.id, "x"), Err(Refused::Unknown));
    assert_eq!(gone.hub.inject(message("late")), IngressEvent::Refused);
    assert_eq!(gone.hub.queued(), 0);
    assert!(
        !left_of(&config, &gone.id).is_empty(),
        "until its run ended"
    );
    let at_work = || {
        [&gone.id, &stays.id].map(|id| {
            let store = of(&config, &key, id);
            at_work::of(&store.run_slot()).is_some()
        })
    };
    assert_eq!(at_work(), [true, true]);
    chats.finish(&gone.id);
    assert_eq!(at_work(), [false, true], "nor its run");
    assert_eq!(left_of(&config, &gone.id), [""; 0]);
    // One who sent as it went writes nothing back.
    assert!(!of(&config, &key, &gone.id).keep_waiting(&gone.hub).unwrap());
    assert_eq!(left_of(&config, &gone.id), [""; 0]);
    assert_eq!(left_of(&config, &stays.id), others);
    let store = ConversationStore::of(&config, &key).unwrap();
    assert_eq!(titles(&store), ["stays"]);
    assert_eq!(ids(&chats), [stays.id]);
}

/// A stop anywhere in a removal is finished at the next start: right after
/// the mark, with some of its entries gone, and with only its line left.
#[test]
fn a_removal_cut_short_is_finished_at_the_next_start() {
    let (config, _scratch, key) = kept("side-remove-stop");
    let store = ConversationStore::of(&config, &key).unwrap();
    let all = {
        let id = SideChats::at_start(&config, &key, &hub())
            .open("count")
            .unwrap()
            .id;
        fill(&of(&config, &key, &id), "x");
        left_of(&config, &id).len()
    };
    for gone in 0..=all {
        let chats = SideChats::at_start(&config, &key, &hub());
        let id = chats.open("half gone").unwrap().id;
        fill(&of(&config, &key, &id), "x");
        chats.remove(&id, &[]).unwrap();
        for name in left_of(&config, &id).iter().take(gone) {
            std::fs::remove_file(config.scheduler.conversation.join(name)).unwrap();
        }
        let again = SideChats::at_start(&config, &key, &hub());
        assert!(!ids(&again).contains(&id), "{gone} gone");
        assert_eq!(left_of(&config, &id), [""; 0], "{gone} gone");
        assert_eq!(titles(&store), ["count"]);
    }
}

/// A broker that answers no chat, as one with no chat ingress, finishes what
/// a removal left half done as it starts, and serves no side chat. It tells
/// doctor of a list it can't read.
#[test]
fn a_start_with_no_chat_finishes_a_removal_too() {
    let (config, _scratch, key) = kept("side-no-hub");
    let store = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let (gone, stays) = (chats.open("gone").unwrap(), chats.open("stays").unwrap());
    for (id, said) in [
        (&gone.id, "in the one gone"),
        (&stays.id, "in the one that stays"),
    ] {
        fill(&of(&config, &key, id), said);
        of(&config, &key, id).start_afresh().unwrap();
    }
    let kept_of = left_of(&config, &stays.id);
    chats.remove(&gone.id, &[]).unwrap();
    assert!(SideChats::starting(&config, &key, None).is_none());
    assert_eq!(left_of(&config, &gone.id), [""; 0]);
    assert_eq!(titles(&store), ["stays"]);
    assert_eq!(left_of(&config, &stays.id), kept_of);
    let served = SideChats::starting(&config, &key, Some(&hub())).unwrap();
    assert_eq!(ids(&served), [stays.id]);
    std::fs::write(config.scheduler.conversation.join("chats"), b"unread").unwrap();
    assert!(SideChats::starting(&config, &key, None).is_none());
    assert!(unread_in(&config.scheduler.owner_dir()).unwrap());
    // Each way a broker starts goes through it.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/serve.rs");
    let serve = crate::test_source::shipped(&std::fs::read_to_string(source).unwrap());
    assert_eq!(serve.matches("SideChats::starting(").count(), 3);
    assert_eq!(serve.matches("SideChats::at_start(").count(), 0);
}

/// The note doctor reads goes once the list can be read. That there's none is
/// no fault, and one that can't go is logged.
#[test]
fn a_note_for_doctor_that_stays_is_logged_and_none_to_take_away_isnt() {
    let (config, _scratch, key) = kept("side-doctor-note");
    let said = "whether the side chats could be read wasn't kept for doctor";
    let start = || {
        crate::test_log::captured(|| {
            let _ = SideChats::at_start(&config, &key, &hub());
        })
    };
    assert!(!start().contains(said), "there was no note to take away");
    let note = config.scheduler.owner_dir().join(UNREAD_FILE);
    std::fs::create_dir_all(note).unwrap();
    assert!(start().contains(said), "a note that stayed wasn't logged");
}

/// A removal that can't write its last step isn't served on, and the next
/// start does the rest. One whose mark can't be written changes nothing.
#[test]
fn a_removal_that_fails_is_tried_at_the_next_start() {
    let (config, _scratch, key) = kept("side-remove-fails");
    let store = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    fail_next(Step::TempWrite);
    assert!(matches!(
        chats.remove(&side.id, &[]),
        Err(Refused::Store(_))
    ));
    assert!(!side.is_going());
    assert_eq!(side.hub.inject(message("still here")), IngressEvent::Queued);
    chats.remove(&side.id, &[]).unwrap();
    // The schedules' store is there, so the next write is this one's.
    let schedules = SealedScheduleStore::new(&config.scheduler.root, &key);
    schedules.chat_is_back("").unwrap();
    fail_next(Step::TempWrite);
    chats.finish(&side.id);
    assert_eq!(ids(&chats), [""; 0]);
    assert!(store.side_chats().unwrap().first().unwrap().going);
    let _ = SideChats::at_start(&config, &key, &hub());
    assert_eq!(titles(&store), [""; 0]);
}

/// A list that can't be read, for its words or for what it names, removes
/// nothing: no side chat is served or opened, the list stays as it was, and
/// so does the main chat.
#[test]
fn a_list_that_cant_be_read_removes_nothing() {
    let (config, _scratch, key) = kept("side-unreadable");
    let main = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let id = chats.open("Private title").unwrap().id;
    fill(&main, "in main");
    fill(&of(&config, &key, &id), "in a");
    let line =
        |id: &str| format!(r#"{{"id":"{id}","title":"Private title","opened_at":1,"going":true}}"#);
    let twice = format!(r#"{{"chats":[{},{}]}}"#, line(&id), line(&id));
    let strange = format!(r#"{{"chats":[{}]}}"#, line("../index"));
    for list in ["Private title", &twice, &strange] {
        let vault = main.install().unwrap();
        ConversationStore::write(&vault, LIST, list.as_bytes().to_vec()).unwrap();
        let before = files(&config);
        let again = SideChats::at_start(&config, &key, &hub());
        assert_eq!(ids(&again), [""; 0]);
        let refused = again.open("Another").unwrap_err();
        assert_eq!(refused, Refused::Unreadable);
        assert!(!format!("{refused:?}").contains("Private"), "{refused:?}");
        assert_eq!(again.remove(&id, &[]), Err(Refused::Unreadable));
        assert_eq!(again.list(), Err(Refused::Unreadable));
        assert_eq!(files(&config), before);
        assert_eq!(main.resume().unwrap().earlier, ["in main"]);
    }
}

/// The broker's log says that the side chats can't be read, at a start and at
/// each thing asked of a list that stopped reading since, and nothing of what's
/// in it (WO-078): no title, and no chat's id. Lists that aren't one, that name
/// a chat twice, or something else than a chat, and one that isn't sealed.
#[test]
fn a_list_that_cant_be_read_is_logged_without_whats_in_it() {
    let (config, _scratch, key) = kept("side-unread-log");
    let main = ConversationStore::of(&config, &key).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let id = chats.open("Private title").unwrap().id;
    let line = |id: &str| format!(r#"{{"id":"{id}","title":"Private title","opened_at":1}}"#);
    let once = format!(r#"{{"chats":[{}]}}"#, line(&id));
    let lists = [
        Some(String::from(r#""Private title""#)),
        Some(once.replace("opened_at", &id)),
        Some(format!(r#"{{"chats":[{},{}]}}"#, line(&id), line(&id))),
        Some(format!(r#"{{"chats":[{}]}}"#, line("../index"))),
        None,
    ];
    for list in lists {
        if let Some(list) = &list {
            let vault = main.install().unwrap();
            ConversationStore::write(&vault, LIST, list.as_bytes().to_vec()).unwrap();
        } else {
            let bare = format!("{id} Private title");
            std::fs::write(config.scheduler.conversation.join(LIST), bare).unwrap();
        }
        let logged = crate::test_log::captured(|| {
            let again = SideChats::at_start(&config, &key, &hub());
            assert!(again.is_unread());
            // As one that read as the broker started.
            assert_eq!(chats.list(), Err(Refused::Unreadable));
            assert_eq!(chats.rename(&id, "x"), Err(Refused::Unreadable));
        });
        for said in [
            "the side chats can't be read: none is shown, and none is removed",
            "the list of side chats can't be read",
            "the list of side chats can't be read: nothing in it is changed",
        ] {
            let mut lines = logged.lines();
            let told = lines.any(|line| line.contains("ERROR") && line.contains(said));
            assert!(told, "{said:?} isn't in: {logged}");
        }
        for kept in ["Private", &id, "../"] {
            assert!(!logged.contains(kept), "{kept:?} is in: {logged}");
        }
    }
}

/// At a start, what was kept of each side chat is shown in it, and in no
/// other (WO-078): what was said, and what wasn't answered.
#[test]
fn what_was_kept_of_a_chat_is_shown_there() {
    use hatchling_core::ui::UiEventBody;
    let (config, _scratch, key) = kept("side-shown");
    let id = {
        let chats = SideChats::at_start(&config, &key, &hub());
        chats.open("a").unwrap().id
    };
    fill(&of(&config, &key, &id), "in a");
    let chats = SideChats::at_start(&config, &key, &hub());
    let bus = crate::api_stream::Bus::starting_at(1);
    for side in chats.all() {
        super::super::show_side(&bus, &side);
    }
    let said: Vec<(String, String)> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                Some((message.chat_id, message.text))
            } else {
                None
            }
        })
        .collect();
    assert!(said.iter().all(|(chat, _)| *chat == id), "{said:?}");
    let theirs = said.iter().filter(|(_, text)| text == "in a").count();
    assert!(
        theirs >= 5,
        "said before, answered, unanswered, waiting: {said:?}"
    );
}

/// Printed, the side chats are a number: no title, and nothing said in one.
#[test]
fn the_side_chats_are_printed_as_their_number() {
    let (config, _scratch, key) = kept("side-printed");
    let chats = SideChats::at_start(&config, &key, &hub());
    chats.open("Private title").unwrap();
    assert_eq!(format!("{chats:?}"), "SideChats { sides: 1, .. }");
}

/// A list a newer Hatchling wrote, with more said of a chat, is still read.
#[test]
fn a_list_that_says_more_is_read() {
    let (config, _scratch, key) = kept("side-newer");
    let main = ConversationStore::of(&config, &key).unwrap();
    let id = format!("{PREFIX}{}", "a1".repeat(32));
    let list = format!(
        r#"{{"chats":[{{"id":"{id}","title":"T","opened_at":1,"pinned":true}}],"more":1}}"#
    );
    let vault = main.install().unwrap();
    vault
        .store(
            &vault.name(LIST).unwrap(),
            &Secret::new(list.into_bytes()).unwrap(),
        )
        .unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    assert_eq!(ids(&chats), [id]);
}

/// A chat shares only when its line plainly says so (WO-082). No word of it,
/// another word, a later version's, and what isn't one each keep the chat
/// apart, and cost the owner no chat: the list is read, and written again.
#[test]
fn a_chat_whose_line_doesnt_plainly_share_is_separate() {
    let (config, _scratch, key) = kept("side-shares");
    let main = ConversationStore::of(&config, &key).unwrap();
    let said = [
        ("", ChatMemory::Separate),
        (r#","memory":"shared""#, ChatMemory::Shared),
        (r#","memory":"separate""#, ChatMemory::Separate),
        (r#","memory":"Shared""#, ChatMemory::Separate),
        (r#","memory":"uses""#, ChatMemory::Separate),
        (r#","memory":null"#, ChatMemory::Separate),
        (r#","memory":true"#, ChatMemory::Separate),
        (r#","memory":7"#, ChatMemory::Separate),
        (r#","memory":{"shared":1}"#, ChatMemory::Separate),
        (
            r#","memory":"separate","uses":["chat-1"]"#,
            ChatMemory::Separate,
        ),
    ];
    let lines: Vec<String> = said
        .iter()
        .enumerate()
        .map(|(number, (memory, _))| {
            let id = format!("{PREFIX}{number:064x}");
            format!(r#"{{"id":"{id}","title":"T","opened_at":1{memory}}}"#)
        })
        .collect();
    let list = format!(r#"{{"chats":[{}]}}"#, lines.join(","));
    let vault = main.install().unwrap();
    ConversationStore::write(&vault, LIST, list.into_bytes()).unwrap();
    let expected = said.map(|(_, memory)| memory);
    let shares = || {
        let chats = SideChats::at_start(&config, &key, &hub());
        let listed = chats.list().unwrap();
        listed.iter().map(|chat| chat.memory).collect::<Vec<_>>()
    };
    assert_eq!(shares(), expected);
    let chats = SideChats::at_start(&config, &key, &hub());
    let first = format!("{PREFIX}{:064x}", 0);
    chats.rename(&first, "Renamed").unwrap();
    assert_eq!(shares(), expected, "written again, it says the same");
}

/// What a chat shares is in the list before its run is stopped (WO-082): with
/// the list not written the run goes on, as nothing changed.
#[test]
fn what_a_chat_shares_is_kept_before_its_run_is_stopped() {
    let (config, _scratch, key) = kept("side-shares-first");
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    let cell = "run-000000000000000008242011";
    let hit = crate::held_check::HeldHit::default();
    let _run = crate::run_launcher::Stoppable::new(cell, &hit);
    crate::follow_ups::began(cell, &side.hub, 0);
    let set = || {
        let set = chats.set_memory(&side.id, ChatMemory::Separate, &[]);
        set.map(|(chat, _)| chat)
    };
    let shares = || chats.list().unwrap().first().unwrap().memory;
    fail_next(Step::TempWrite);
    assert!(matches!(set(), Err(Refused::Store(_))));
    assert_eq!((shares(), hit.over()), (ChatMemory::Shared, false));
    assert_eq!(set().unwrap().memory, ChatMemory::Separate);
    assert_eq!((shares(), hit.over()), (ChatMemory::Separate, true));
    let _ = crate::follow_ups::ended(cell);
    let unknown = format!("{PREFIX}{}", "0".repeat(64));
    let none = chats.set_memory(&unknown, ChatMemory::Shared, &[]);
    assert_eq!(none, Err(Refused::Unknown));
    chats.remove(&side.id, &[]).unwrap();
    let going = chats.set_memory(&side.id, ChatMemory::Shared, &[]);
    assert_eq!(going, Err(Refused::Unknown));
}

/// A chat that was separate shares only once it's kept from where on its runs
/// are given what's said there (WO-082). The owner is told there that the agent
/// starts afresh, when it had anything to forget, and at no other change.
#[test]
fn a_chat_shares_again_only_once_its_kept_where_the_agent_starts() {
    let (mut config, scratch, key) = kept("side-shares-afresh");
    config.vault.root = scratch.0.join("vault");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&config).attach(Arc::clone(&bus));
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    let store = of(&config, &key, &side.id);
    let to = |memory| {
        chats
            .set_memory(&side.id, memory, &[])
            .map(|(chat, _)| chat.memory)
    };
    let told = || {
        let events = bus.after(None).into_iter();
        let said = events.filter_map(|event| {
            if let hatchling_core::ui::UiEventBody::ChatMessage(message) = event.body {
                Some((message.chat_id, message.text))
            } else {
                None
            }
        });
        said.collect::<Vec<_>>()
    };
    let (separate, shared) = (Ok(ChatMemory::Separate), Ok(ChatMemory::Shared));
    assert_eq!(to(ChatMemory::Separate), separate);
    assert_eq!(to(ChatMemory::Shared), shared);
    assert_eq!(told(), [], "nothing was said there");
    assert_eq!(side.hub.inject(message("waits")), IngressEvent::Queued);
    let line = (side.id.clone(), String::from(super::super::AFRESH));
    assert_eq!(to(ChatMemory::Separate), separate);
    assert_eq!(told(), []);
    assert_eq!(to(ChatMemory::Shared), shared);
    assert_eq!(told(), std::slice::from_ref(&line));
    assert_eq!(to(ChatMemory::Shared), shared, "it does already");
    let _ = side.hub.take();
    // Nothing waits and nothing is kept, but a run is at what was said there:
    // that chat's own, and no other's.
    let (cell, other) = ("run-08240001", chats.open("b").unwrap());
    crate::follow_ups::began(cell, &other.hub, 0);
    assert_eq!(to(ChatMemory::Separate), separate);
    assert_eq!(to(ChatMemory::Shared), shared);
    let _ = crate::follow_ups::ended(cell);
    assert_eq!(told(), std::slice::from_ref(&line));
    crate::follow_ups::began(cell, &side.hub, 0);
    assert_eq!(to(ChatMemory::Separate), separate);
    assert_eq!(to(ChatMemory::Shared), shared);
    let _ = crate::follow_ups::ended(cell);
    assert_eq!(told(), [line.clone(), line.clone()]);
    // What's sent as the list is written was sent before, and is answered so.
    assert_eq!(to(ChatMemory::Separate), separate);
    let sends = || assert_eq!(side.hub.inject(message("m")), IngressEvent::Queued);
    let set = chats.set_memory_then(&side.id, (ChatMemory::Shared, &[]), sends);
    assert_eq!(set.map(|(chat, _)| chat.memory), shared);
    sends();
    let took = || side.hub.take().map(|_| side.hub.took_apart());
    assert_eq!([took(), took()], [Some(true), Some(false)]);
    assert_eq!(told().len(), 3, "it's told of what was sent as it was set");
    fill(&store, "said");
    assert_eq!(to(ChatMemory::Separate), separate);
    assert_eq!(told().len(), 3);
    assert_eq!(to(ChatMemory::Shared), shared);
    assert_eq!(told(), [&line, &line, &line, &line].map(Clone::clone));
}

/// Asked to share what it shares already, a chat keeps all that its next run
/// is given: only one that was separate starts afresh.
#[test]
fn a_chat_that_shares_already_doesnt_start_afresh() {
    let (config, _scratch, key) = kept("side-shares-already");
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    let store = of(&config, &key, &side.id);
    // As a run's exchange is: noted, then kept.
    store.note_given(|| true, false, "said").unwrap();
    fill(&store, "said");
    let nothing = super::super::given::Fresh::default();
    let before = store.given();
    assert!(before != nothing, "it's given what was said");
    chats.set_memory(&side.id, ChatMemory::Shared, &[]).unwrap();
    assert!(store.given() == before, "it lost what was said");
    chats
        .set_memory(&side.id, ChatMemory::Separate, &[])
        .unwrap();
    chats.set_memory(&side.id, ChatMemory::Shared, &[]).unwrap();
    assert!(store.given() == nothing, "it was separate");
}

/// A chat whose line can't be written stays separate, with all that its next
/// run would have been given (WO-082): what Hatchling notes for it, and that it
/// may be kept going.
#[test]
fn a_chat_that_cant_be_set_loses_nothing() {
    let (config, _scratch, key) = kept("side-shares-stays");
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    let to = |memory| {
        chats
            .set_memory(&side.id, memory, &[])
            .map(|(chat, _)| chat.memory)
    };
    assert_eq!(to(ChatMemory::Separate), Ok(ChatMemory::Separate));
    side.hub.note(String::from("k"), String::from("a note"));
    side.hub.may_keep_going(side.hub.conversation(), true);
    let mut flights = crate::follow_ups::FollowUps::new();
    flights.began("cell-a", &side.hub, side.hub.conversation());
    let _ = side.hub.inject(message("and more"));
    // Where it starts is written first, and then the list isn't.
    hatchling_vault::fault::fail_nth(Step::TempWrite, 1);
    assert!(matches!(to(ChatMemory::Shared), Err(Refused::Store(_))));
    assert!(side.hub.keeps_going(), "there's nothing to keep going from");
    assert_eq!(
        flights.more("cell-a"),
        ["and more"],
        "its run is told no more"
    );
    let left = left_of(&config, &side.id).into_iter();
    assert_eq!(left.filter(|name| name.ends_with("-given-from")).count(), 1);
    assert_eq!(side.hub.take_notes().len(), 1, "the note is gone");
}

/// Where the agent starts is kept before the list says that a chat shares
/// (WO-082): when it can't be, or what's there can't be read, the list isn't
/// touched and the chat stays separate.
#[test]
fn a_chat_stays_separate_when_where_it_starts_cant_be_kept() {
    let (config, _scratch, key) = kept("side-shares-kept");
    let chats = SideChats::at_start(&config, &key, &hub());
    let side = chats.open("a").unwrap();
    fill(&of(&config, &key, &side.id), "said");
    let to = |memory| {
        chats
            .set_memory(&side.id, memory, &[])
            .map(|(chat, _)| chat.memory)
    };
    let says = || {
        let mut listed = chats.list().unwrap().into_iter();
        listed.find(|chat| chat.id == side.id).unwrap().memory
    };
    assert_eq!(to(ChatMemory::Separate), Ok(ChatMemory::Separate));
    let index = files(&config)
        .into_iter()
        .find(|(name, _)| name.contains(&side.id) && name.ends_with("-index"));
    let (name, bytes) = index.unwrap();
    let path = config.scheduler.conversation.join(name);
    std::fs::write(&path, b"unread").unwrap();
    assert!(matches!(to(ChatMemory::Shared), Err(Refused::Store(_))));
    assert_eq!(says(), ChatMemory::Separate);
    std::fs::write(&path, bytes).unwrap();
    fail_next(Step::TempWrite);
    assert!(matches!(to(ChatMemory::Shared), Err(Refused::Store(_))));
    assert_eq!(says(), ChatMemory::Separate);
    let noted = |id: &str| {
        let left = left_of(&config, id).into_iter();
        left.filter(|name| name.ends_with("-given-from")).count()
    };
    let never = chats.open("c").unwrap();
    assert_eq!([&side.id, &never.id].map(|id| noted(id)), [0, 0]);
    assert_eq!(to(ChatMemory::Shared), Ok(ChatMemory::Shared));
    assert_eq!([&side.id, &never.id].map(|id| noted(id)), [1, 0]);
}

/// What a chat kept for itself goes with it (WO-082), what a write cut short
/// left of it too, and no other chat's does. What came as it was going goes at
/// the next start; with a list that can't be read, or none, nothing goes.
#[test]
fn what_a_chat_kept_for_itself_goes_with_it() {
    use crate::memory_sealed::{Place, open_published};
    let (mut config, scratch, _) = kept("side-own-memory");
    config.memory.root = scratch.0.join("own-memory");
    let key = crate::held_keys::published().unwrap();
    let talk = &config.scheduler.conversation;
    let me = hatchling_memory::MemoryPrincipal {
        peer_uid: 4242,
        session_id: "session-1".parse().unwrap(),
    };
    let keep = |id: &str| {
        let store = open_published(Place::of_chat(&config.memory.root, talk, id)).unwrap();
        let (scope, always) = (
            hatchling_memory::MemoryScope::User,
            hatchling_memory::RetentionPolicy::Keep,
        );
        let item = "kept-1".parse().unwrap();
        store
            .write(&me, &scope, &item, "Its own.", &[], always, 10)
            .unwrap();
    };
    let own = |id: &str| {
        let mine = format!("{id}-m");
        let left = left_of(&config, id).into_iter();
        left.filter(|name| name.contains(&mine)).count()
    };
    let chats = SideChats::at_start(&config, key, &hub());
    let (gone, stays) = (
        chats.open("gone").unwrap().id,
        chats.open("stays").unwrap().id,
    );
    keep(&gone);
    keep(&stays);
    let (all, theirs) = (own(&gone), own(&stays));
    assert!(all > 0 && all == theirs);
    // A chunk no head names.
    let stray = format!("d{gone}-m{}{}00", "a".repeat(32), "0".repeat(16));
    std::fs::write(talk.join(&stray), b"cut short").unwrap();
    // Nor what the vault was writing as Hatchling stopped, of its memories and
    // of the chat's other entries.
    let pieces = |id: &str| {
        let entry = format!("d{id}-m{}00", "b".repeat(32));
        [format!(".{entry}.77.3.tmp"), format!(".{id}-open.77.4.tmp")]
    };
    for id in [&gone, &stays] {
        for piece in pieces(id) {
            std::fs::write(talk.join(piece), b"cut short").unwrap();
        }
    }
    chats.remove(&gone, &[]).unwrap();
    chats.finish(&gone);
    assert_eq!(left_of(&config, &gone), [""; 0]);
    let left = left_of(&config, &stays);
    assert!(pieces(&stays).iter().all(|piece| left.contains(piece)));
    let theirs = theirs + 1;
    assert_eq!((own(&gone), own(&stays)), (0, theirs));
    // Approved in the last moment, after its entries went.
    keep(&gone);
    let main = ConversationStore::of(&config, key).unwrap();
    let list = |bytes: &[u8]| {
        let vault = main.install().unwrap();
        ConversationStore::write(&vault, LIST, bytes.to_vec()).unwrap();
    };
    let read = main.side_chats().unwrap();
    list(b"no list");
    let _unread = SideChats::at_start(&config, key, &hub());
    assert_eq!((own(&gone), own(&stays)), (all, theirs), "not known");
    list(&serde_json::to_vec(&List { chats: read }).unwrap());
    let _next = SideChats::at_start(&config, key, &hub());
    assert_eq!((own(&gone), own(&stays)), (0, theirs));
    keep(&gone);
    assert!(main.remove_unlisted_memory().unwrap() > 0, "it's told");
    assert_eq!(main.remove_unlisted_memory().unwrap(), 0);
    assert_eq!((own(&gone), own(&stays)), (0, theirs));
}

/// With nowhere to keep a conversation there are no side chats, and none is
/// opened.
#[test]
fn with_no_store_there_are_no_side_chats() {
    let config = crate::api_auth::tests::owner_config(None);
    let key = running(&config, &MasterKey::generate().unwrap());
    let chats = SideChats::at_start(&config, &key, &hub());
    assert!(matches!(chats.open("a"), Err(Refused::Off)));
    assert_eq!(ids(&chats), [""; 0]);
}

/// An entry is a side chat's only when it starts with that chat's whole id and
/// a dash: neither alone will do, or another's entries would go with it.
#[test]
fn an_entry_is_a_side_chats_by_its_whole_id_and_a_dash() {
    let id = format!("chat-{}", "0a".repeat(crate::approval::TOKEN_BYTES));
    assert!(is_id(&id));
    assert_eq!(id_in(&format!("{id}-said-open")), Some(id.as_str()));
    assert_eq!(id_in(&format!("{id}-")), Some(id.as_str()));
    assert_eq!(id_in(&id), None, "nothing after it");
    assert_eq!(id_in(&format!("{id}0-said-open")), None, "a longer id");
    let not_one = id.replace('a', "g");
    assert_eq!(id_in(&format!("{not_one}-said-open")), None, "no id");
    assert_eq!(id_in("said-list"), None, "the install's own");
}

/// Opens a chat called `title`, separate when `apart`: its id.
fn opened(chats: &SideChats<'_>, title: &str, apart: bool) -> String {
    let memory = if apart {
        ChatMemory::Separate
    } else {
        ChatMemory::Shared
    };
    chats.open_listed(title, memory).unwrap().0.id
}

/// Has the separate chat `id` use `uses`.
fn uses(chats: &SideChats<'_>, id: &str, uses: &[&str]) -> Result<(Listed, Vec<String>), Refused> {
    let uses: Vec<String> = uses.iter().map(|word| (*word).to_owned()).collect();
    chats.set_memory(id, ChatMemory::Separate, &uses)
}

/// What the line of the side chat `id` says it uses, and whether it ever did.
fn used(chats: &SideChats<'_>, id: &str) -> (Vec<String>, bool) {
    let listed = chats.list().unwrap();
    let line = listed.into_iter().find(|chat| chat.id == id).unwrap();
    (line.uses, line.used_others)
}

fn titled(title: &str) -> Titled {
    Titled(String::from(title))
}

/// What the owner picks for a separate chat stays as they picked it, each once
/// (#1494), and a chat that never used another says nothing of it on its line.
#[test]
fn what_a_chat_uses_is_kept_as_the_owner_picked_it() {
    let (config, _scratch, key) = kept("side-uses");
    let chats = SideChats::at_start(&config, &key, &hub());
    let [taxes, trip, shop] = [("Taxes", true), ("Trip", false), ("Shop", true)]
        .map(|(t, apart)| opened(&chats, t, apart));
    let picks = ["shared", &taxes, "local", &trip, &taxes, "shared"];
    let (line, left) = uses(&chats, &shop, &picks).unwrap();
    let once = ["shared", &taxes, "local", &trip].map(str::to_owned);
    assert_eq!((line.uses, line.used_others), (once.to_vec(), true));
    assert_eq!(left, [""; 0]);
    let again = SideChats::at_start(&config, &key, &hub());
    assert_eq!(used(&again, &shop).0, once);
    let lines = serde_json::to_string(&again.list().unwrap()).unwrap();
    assert_eq!(lines.matches("uses").count(), 1);
    assert_eq!(lines.matches("used_others").count(), 1);
}

/// Only a separate chat uses others, and only ones that are there, aren't
/// itself, and use none themselves. One that another uses can't start to. The
/// owner is told which chat stands in the way, and nothing is written.
#[test]
fn a_chat_uses_only_what_makes_no_chain() {
    let (config, _scratch, key) = kept("side-uses-refused");
    let chats = SideChats::at_start(&config, &key, &hub());
    let [taxes, trip, shop, gone] = [
        ("Taxes", true),
        ("Trip", false),
        ("Shop", true),
        ("Gone", true),
    ]
    .map(|(title, apart)| opened(&chats, title, apart));
    uses(&chats, &taxes, &["shared"]).unwrap();
    chats.remove(&gone, &[]).unwrap();
    let before = files(&config);
    let not_separate = chats.set_memory(&trip, ChatMemory::Shared, &[String::from("shared")]);
    assert_eq!(not_separate, Err(Refused::NotSeparate));
    let unknown = format!("{PREFIX}{}", "0".repeat(64));
    for word in ["", "main", "everything", &unknown, &gone, &shop] {
        assert_eq!(
            uses(&chats, &shop, &["shared", word]),
            Err(Refused::NoSuchPick)
        );
    }
    let by_taxes = Err(Refused::PickUsesOthers(titled("Taxes")));
    assert_eq!(uses(&chats, &shop, &["shared", &taxes]), by_taxes);
    assert_eq!(files(&config), before, "nothing is written");
    uses(&chats, &shop, &[&trip]).unwrap();
    let before = files(&config);
    // Separate, it would go out of what the other uses: picked again, it can't
    // use any itself.
    chats.set_memory(&trip, ChatMemory::Separate, &[]).unwrap();
    uses(&chats, &shop, &[&trip]).unwrap();
    let by_shop = Err(Refused::IsPicked(titled("Shop")));
    assert_eq!(uses(&chats, &trip, &["shared"]), by_shop);
    assert_ne!(files(&config), before);
    assert_eq!(used(&chats, &trip), (Vec::new(), false));
    // As before for one that's picked and uses nothing.
    uses(&chats, &trip, &[]).unwrap();
    assert_eq!(used(&chats, &shop).0, [trip]);
}

/// Of two changes that together would make a chain, the second is refused,
/// whichever it is, and so when they come at the same moment.
#[test]
fn two_changes_never_make_a_chain() {
    let (config, _scratch, key) = kept("side-uses-both");
    let chats = SideChats::at_start(&config, &key, &hub());
    let [first, second, third] = ["A", "B", "C"].map(|title| opened(&chats, title, true));
    let to_second = || uses(&chats, &first, &[&second]);
    let to_third = || uses(&chats, &second, &[&third]);
    let anew = || {
        uses(&chats, &first, &[]).unwrap();
        uses(&chats, &second, &[]).unwrap();
    };
    to_second().unwrap();
    assert_eq!(to_third(), Err(Refused::IsPicked(titled("A"))));
    anew();
    to_third().unwrap();
    assert_eq!(to_second(), Err(Refused::PickUsesOthers(titled("B"))));
    for _ in 0..12 {
        anew();
        let start = std::sync::Barrier::new(2);
        let done = std::thread::scope(|scope| {
            let one = scope.spawn(|| {
                start.wait();
                to_second().is_ok()
            });
            start.wait();
            let other = to_third().is_ok();
            [one.join().unwrap(), other]
        });
        assert_eq!(done.into_iter().filter(|done| *done).count(), 1);
        let both = [&first, &second].map(|id| used(&chats, id).0.len());
        assert_eq!(both.into_iter().sum::<usize>(), 1);
    }
}

/// A chat that's made separate goes out of what every other uses, and the
/// owner is told of which: picked while it shared, it would give more now. One
/// that starts to share stays, and gives less.
#[test]
fn a_chat_made_separate_leaves_every_pick() {
    let (config, _scratch, key) = kept("side-uses-left");
    let chats = SideChats::at_start(&config, &key, &hub());
    let [trip, one, two, three] = [
        ("Trip", false),
        ("One", true),
        ("Two", true),
        ("Three", true),
    ]
    .map(|(title, apart)| opened(&chats, title, apart));
    uses(&chats, &one, &[&trip]).unwrap();
    uses(&chats, &two, &["shared", &trip]).unwrap();
    uses(&chats, &three, &["shared"]).unwrap();
    // Made separate, and to use others itself, in one change.
    let (line, left) = uses(&chats, &trip, &["shared"]).unwrap();
    assert_eq!(
        (line.uses, left),
        (vec![String::from("shared")], vec![one.clone(), two.clone()])
    );
    let now = [&one, &two, &three].map(|id| used(&chats, id).0);
    let shared = vec![String::from("shared")];
    assert_eq!(now, [Vec::new(), shared.clone(), shared]);
    // Picked again as it's separate, it stays when it's set so once more.
    uses(&chats, &trip, &[]).unwrap();
    uses(&chats, &one, &[&trip]).unwrap();
    assert_eq!(uses(&chats, &trip, &[]).unwrap().1, [""; 0]);
    assert_eq!(
        chats.set_memory(&trip, ChatMemory::Shared, &[]).unwrap().1,
        [""; 0]
    );
    assert_eq!(used(&chats, &one).0, [trip]);
}

/// That a chat once used others stays on its line when the picks are taken
/// away, and when it shares since: what it remembers may be from them. It goes
/// with the chat, and a line without it says never.
#[test]
fn that_a_chat_once_used_others_is_never_taken_back() {
    let (config, _scratch, key) = kept("side-used");
    let chats = SideChats::at_start(&config, &key, &hub());
    let shop = opened(&chats, "Shop", true);
    uses(&chats, &shop, &[]).unwrap();
    assert_eq!(used(&chats, &shop), (Vec::new(), false));
    uses(&chats, &shop, &["shared"]).unwrap();
    uses(&chats, &shop, &[]).unwrap();
    assert_eq!(used(&chats, &shop), (Vec::new(), true));
    chats.set_memory(&shop, ChatMemory::Shared, &[]).unwrap();
    let again = SideChats::at_start(&config, &key, &hub());
    assert_eq!(used(&again, &shop), (Vec::new(), true));
    uses(&chats, &shop, &[]).unwrap();
    // It may be picked all the same: the owner is shown it.
    let taxes = opened(&chats, "Taxes", true);
    uses(&chats, &taxes, &[&shop]).unwrap();
    let old = r#"{"id":"chat-1","title":"T","opened_at":1,"memory":"separate"}"#;
    let old: Listed = serde_json::from_str(old).unwrap();
    assert_eq!((old.uses, old.used_others), (Vec::new(), false));
}

/// Deleted, a chat is out of every pick in the one write that marks it: a stop
/// right after it, and at any other point of its going, leaves no other chat
/// that uses it. Come back, it's a new chat, that none uses and that uses none.
#[test]
fn a_deleted_chat_leaves_every_pick_at_once() {
    let (config, _scratch, key) = kept("side-uses-gone");
    let chats = SideChats::at_start(&config, &key, &hub());
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| opened(&chats, title, true));
    uses(&chats, &shop, &[&taxes, "shared"]).unwrap();
    let mut was_out = false;
    let stopped = || was_out = used(&chats, &shop).0 == ["shared"];
    chats.remove_then(&taxes, &[], stopped).unwrap();
    assert!(was_out, "a stop there leaves it picked");
    let again = SideChats::at_start(&config, &key, &hub());
    assert_eq!(ids(&again), std::slice::from_ref(&shop));
    assert_eq!(used(&again, &shop).0, ["shared"]);
    // One marked by an older broker goes out as it's let go of.
    let trip = opened(&chats, "Trip", true);
    uses(&chats, &shop, &[&trip]).unwrap();
    let store = ConversationStore::of(&config, &key).unwrap();
    let marks = |chats: &mut Vec<Listed>| {
        chats
            .iter_mut()
            .filter(|chat| chat.id == trip)
            .for_each(|chat| chat.going = true);
        Ok(())
    };
    store.change_list(marks).unwrap();
    let _again = SideChats::at_start(&config, &key, &hub());
    assert_eq!(used(&chats, &shop).0, [""; 0]);
}

/// A change stops the run of each chat that reads anything else since, once
/// it's written, and no other's: the chat's own, and one that uses the chat
/// that was changed or deleted. Written nowhere, it changes nothing and stops
/// none.
#[test]
fn a_change_stops_each_run_that_reads_otherwise_since() {
    let (config, _scratch, key) = kept("side-uses-stops");
    let chats = SideChats::at_start(&config, &key, &hub());
    let names = [("Taxes", true), ("Shop", true), ("Diary", true)];
    let [taxes, shop, diary] = names.map(|(title, apart)| opened(&chats, title, apart));
    let cells = [
        "run-000000000000000014941001",
        "run-000000000000000014941002",
        "run-000000000000000014941003",
    ];
    let stops = |change: &dyn Fn()| {
        let hits: [crate::held_check::HeldHit; 3] =
            std::array::from_fn(|_| crate::held_check::HeldHit::default());
        let runs: Vec<_> = std::iter::zip(cells, &hits)
            .map(|(cell, hit)| crate::run_launcher::Stoppable::new(cell, hit))
            .collect();
        for (cell, id) in std::iter::zip(cells, [&taxes, &shop, &diary]) {
            if let Some(side) = chats.get(id) {
                crate::follow_ups::began(cell, &side.hub, 0);
            }
        }
        change();
        for cell in cells {
            let _ = crate::follow_ups::ended(cell);
        }
        drop(runs);
        hits.each_ref().map(crate::held_check::HeldHit::over)
    };
    let picks = |id: &str, of: &[&str]| {
        uses(&chats, id, of).unwrap();
    };
    let fails = || {
        fail_next(Step::TempWrite);
        assert!(matches!(
            uses(&chats, &shop, &[&taxes]),
            Err(Refused::Store(_))
        ));
        assert_eq!(used(&chats, &shop), (Vec::new(), false));
    };
    assert_eq!(stops(&fails), [false; 3]);
    assert_eq!(stops(&|| picks(&shop, &[&taxes])), [false, true, false]);
    assert_eq!(
        stops(&|| picks(&shop, &[&taxes])),
        [false; 3],
        "it's so already"
    );
    assert_eq!(stops(&|| picks(&diary, &["shared"])), [false, false, true]);
    let shares = |memory| {
        chats.set_memory(&taxes, memory, &[]).unwrap();
    };
    // It gives other things to the one that uses it.
    assert_eq!(stops(&|| shares(ChatMemory::Shared)), [true, true, false]);
    assert_eq!(stops(&|| shares(ChatMemory::Separate)), [true, true, false]);
    picks(&shop, &[&taxes]);
    let goes = || {
        chats.remove(&taxes, &[]).unwrap();
    };
    assert_eq!(stops(&goes), [true, true, false]);
}

/// A line of this broker's with picks reads as plain separate in one from
/// before them, and what stands there that no broker writes costs the owner no
/// chat: it gives nothing, and its chat still counts as one that uses others.
#[test]
fn what_a_line_says_it_uses_costs_no_chat_whatever_it_is() {
    /// The line as builds before this one read it.
    #[derive(Deserialize)]
    struct Before {
        #[serde(default = "separate", deserialize_with = "memory_said")]
        memory: ChatMemory,
    }
    let (config, _scratch, key) = kept("side-uses-odd");
    let main = ConversationStore::of(&config, &key).unwrap();
    let odd = [
        r#"["shared"]"#,
        r#"["later-word"]"#,
        "7",
        "null",
        r#"{"shared":1}"#,
        r#"[7,"shared",["local"]]"#,
        "[7]",
        r#""shared""#,
    ];
    let line = |(number, uses): (usize, &&str)| {
        format!(
            r#"{{"id":"{PREFIX}{number:064x}","title":"T{number}","opened_at":1,"memory":"separate","uses":{uses},"used_others":3}}"#
        )
    };
    let lines: Vec<String> = odd.iter().enumerate().map(line).collect();
    for line in &lines {
        let before: Before = serde_json::from_str(line).unwrap();
        assert_eq!(before.memory, ChatMemory::Separate);
    }
    let list = format!(r#"{{"chats":[{}]}}"#, lines.join(","));
    let vault = main.install().unwrap();
    ConversationStore::write(&vault, LIST, list.into_bytes()).unwrap();
    let chats = SideChats::at_start(&config, &key, &hub());
    let shop = opened(&chats, "Shop", true);
    let listed = chats.list().unwrap();
    assert_eq!(listed.len(), odd.len() + 1);
    for (number, chat) in listed.iter().take(odd.len()).enumerate() {
        assert!(!chat.uses.is_empty() && chat.used_others);
        let by = Err(Refused::PickUsesOthers(titled(&format!("T{number}"))));
        assert_eq!(uses(&chats, &shop, &[&chat.id]), by);
    }
    // Written again, it says the same.
    chats.rename(&shop, "Shop two").unwrap();
    let again = SideChats::at_start(&config, &key, &hub());
    let words = |chats: &[Listed]| -> Vec<Vec<String>> {
        chats.iter().map(|chat| chat.uses.clone()).collect()
    };
    assert_eq!(words(&again.list().unwrap()), words(&listed));
}

/// A refusal that names a chat may end up in a log, and what the owner calls
/// it is theirs.
#[test]
fn a_refusal_shows_no_title_in_a_log() {
    let shown = |refused: Refused| format!("{refused:?}");
    let divorce = titled("Divorce lawyer");
    assert_eq!(
        shown(Refused::PickUsesOthers(divorce.clone())),
        "PickUsesOthers(Titled(..))"
    );
    assert_eq!(shown(Refused::IsPicked(divorce)), "IsPicked(Titled(..))");
}
