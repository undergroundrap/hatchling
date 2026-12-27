use hatchling_channel::{LocalHub, OutputGate};
use hatchling_scheduler::Timestamp;
use hatchling_vault::StoreKeys;

use super::*;
use crate::conversation_store::side::SideChats;
use crate::conversation_store::tests::kept_running as kept;

const SHARED: ChatMemory = ChatMemory::Shared;
const SEPARATE: ChatMemory = ChatMemory::Separate;

fn chats<'k>(config: &'k Config, keys: &'k StoreKeys) -> SideChats<'k> {
    SideChats::at_start(config, keys, &LocalHub::new(OutputGate::disabled()))
}

/// Its own chat's, and nothing of another's.
fn nothing() -> Reach {
    Reach::Separate(Picks::default())
}

/// A run asked for in `side`: that chat's own when `chat`, else a schedule's.
fn asked(side: Option<&str>, chat: bool) -> RunRequest {
    RunRequest {
        schedule_id: String::from("sch-1"),
        task: String::from("t"),
        grants: Vec::new(),
        due: Timestamp::UNIX_EPOCH,
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat,
        side: side.map(str::to_owned),
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: Past::Shared,
    }
}

/// What the chat `side`'s own run reaches, and one it asked to be done later.
fn reaches(config: &Config, keys: &StoreKeys, side: Option<&str>) -> [Reach; 2] {
    [true, false].map(|chat| Given::now(config, keys, &asked(side, chat)).reach().clone())
}

/// What was asked for before it was noted whether its chat was separate counts
/// as a separate chat's, whatever the list says by now (#1494), for it may
/// have been one: what its run asks for later is noted so.
#[test]
fn what_an_unknown_chats_run_asks_for_is_a_separate_ones() {
    let (config, _scratch, keys) = kept("reach-unknown");
    let sides = chats(&config, &keys);
    let [shares, apart] = ["a", "b"].map(|title| sides.open(title).unwrap().id);
    sides.set_memory(&apart, SEPARATE, &[]).unwrap();
    let asks = |side: &str, past| {
        let request = RunRequest {
            past,
            ..asked(Some(side), false)
        };
        let given = Given::now(&config, &keys, &request);
        (given.reach().clone(), given.asks_apart())
    };
    let gone = format!("chat-{}", "ab".repeat(32));
    for (side, past, expected) in [
        (&*shares, Past::Unknown, (Reach::Shared, true)),
        (&*shares, Past::Shared, (Reach::Shared, false)),
        (&*apart, Past::Unknown, (nothing(), true)),
        (&*gone, Past::Unknown, (Reach::Shared, true)),
        (&*gone, Past::Shared, (Reach::Shared, false)),
        (&*gone, Past::Apart, (nothing(), true)),
    ] {
        assert_eq!(asks(side, past), expected, "{side} {past:?}");
    }
}

/// In a log, what a run was given is told by what it reaches, and no more.
#[test]
fn what_a_run_was_given_is_shown_by_its_reach() {
    let (config, _scratch, keys) = kept("reach-shown");
    let given = Given::now(&config, &keys, &asked(None, true));
    assert_eq!(format!("{given:?}"), "Given { reach: Shared, .. }");
}

/// A run reaches what its chat's line in the list says (WO-082), and what a
/// chat asked to be done later reaches no more than that chat. The main one
/// always shares. Deleted, a chat takes nothing from what it asked for. A list
/// that can't be read, or none, says that no side chat shares.
#[test]
fn a_run_reaches_what_its_chat_shares() {
    let (config, _scratch, keys) = kept("reach-says");
    let sides = chats(&config, &keys);
    let open = |title, memory| sides.open_listed(title, memory).unwrap().0.id;
    let (shares, apart) = (open("a", SHARED), open("b", SEPARATE));
    let of = |side: Option<&str>| reaches(&config, &keys, side);
    assert_eq!(of(None), [Reach::Shared, Reach::Shared]);
    assert_eq!(of(Some(&shares)), [Reach::Shared, Reach::Shared]);
    assert_eq!(of(Some(&apart)), [nothing(), nothing()]);
    sides.remove(&shares, &[]).unwrap();
    sides.finish(&shares);
    assert_eq!(of(Some(&shares)), [nothing(), Reach::Shared]);
    let list = config.scheduler.conversation.join("chats");
    std::fs::write(list, b"unread").unwrap();
    assert_eq!(of(Some(&shares)), [nothing(), nothing()]);
    assert_eq!(of(None), [Reach::Shared, Reach::Shared]);
    let mut nowhere = config.clone();
    nowhere.scheduler.conversation = std::path::PathBuf::new();
    let of_none = reaches(&nowhere, &keys, Some(&shares));
    assert_eq!(of_none, [nothing(), nothing()]);
}

/// A change that came after a run's setting was read, and before the run was
/// known as its chat's, stopped none: the second look stops it (WO-082). One
/// changed back, or another chat's change, stops nothing.
#[test]
fn a_change_as_a_run_starts_stops_it_at_the_second_look() {
    let (config, _scratch, keys) = kept("reach-again");
    let sides = chats(&config, &keys);
    let side = sides.open("a").unwrap().id;
    let other = sides.open("b").unwrap().id;
    let set = |id: &str, memory| {
        sides.set_memory(id, memory, &[]).unwrap();
    };
    let looked = |side: Option<&str>, meanwhile: &dyn Fn()| {
        let given = Given::now(&config, &keys, &asked(side, true));
        let hit = HeldHit::default();
        meanwhile();
        assert!(!hit.over(), "nothing knows the run yet");
        given.look_again("run-looks-again", &hit);
        hit.stopped()
    };
    assert!(!looked(Some(&side), &|| ()));
    assert!(!looked(Some(&side), &|| set(&other, SEPARATE)));
    assert!(looked(Some(&side), &|| set(&side, SEPARATE)));
    assert!(!looked(Some(&side), &|| {
        set(&side, SHARED);
        set(&side, SEPARATE);
    }));
    assert!(looked(Some(&side), &|| set(&side, SHARED)));
    assert!(!looked(None, &|| set(&side, SEPARATE)));
    // One that can't be read any more shares nothing.
    set(&side, SHARED);
    let list = config.scheduler.conversation.join("chats");
    assert!(looked(Some(&side), &|| {
        std::fs::write(&list, b"unread").unwrap();
    }));
}

/// A separate chat's own run reaches what the owner picked for it (#1494), and
/// what its chat asked to be done later none of it. One that answers what was
/// said there while it was separate has them only while it still is.
#[test]
fn only_a_chats_own_run_reaches_what_it_uses() {
    let (config, _scratch, keys) = kept("reach-uses");
    let sides = chats(&config, &keys);
    let open = |title| sides.open_listed(title, SEPARATE).unwrap().0.id;
    let (side, other) = (open("a"), open("b"));
    let uses = [String::from("shared"), other.clone()];
    sides.set_memory(&side, SEPARATE, &uses).unwrap();
    let [own, later] = reaches(&config, &keys, Some(&side));
    assert!(own != nothing() && own.is_separate());
    assert_eq!(later, nothing());
    // Nor does any other run of the chat's have them, however it reaches.
    assert!(!own.uses(&asked(Some(&side), true)).is_empty());
    assert!(own.uses(&asked(Some(&side), false)).is_empty());
    assert_eq!(
        reaches(&config, &keys, Some(&other)),
        [nothing(), nothing()]
    );
    let of_before = |side: &str| {
        let request = RunRequest {
            past: Past::Apart,
            ..asked(Some(side), true)
        };
        Given::now(&config, &keys, &request).reach().clone()
    };
    assert_eq!(of_before(&side), own);
    sides.set_memory(&side, SHARED, &[]).unwrap();
    assert_eq!(of_before(&side), nothing());
}

/// The second look finds what the run's chat may read too (#1494): one more or
/// one less, and what another it uses gives since, each stops it.
#[test]
fn a_pick_changed_as_a_run_starts_stops_it_at_the_second_look() {
    let (config, _scratch, keys) = kept("reach-uses-again");
    let sides = chats(&config, &keys);
    let open = |title| sides.open_listed(title, SEPARATE).unwrap().0.id;
    let (side, other, third) = (open("a"), open("b"), open("c"));
    let stops = |meanwhile: &dyn Fn()| {
        let given = Given::now(&config, &keys, &asked(Some(&side), true));
        let hit = HeldHit::default();
        meanwhile();
        given.look_again("run-looks-at-picks", &hit);
        hit.stopped()
    };
    let uses = |id: &str, uses: &[&str]| {
        let uses: Vec<String> = uses.iter().map(|word| (*word).to_owned()).collect();
        sides.set_memory(id, SEPARATE, &uses).unwrap();
    };
    assert!(stops(&|| uses(&side, &[&other])));
    assert!(!stops(&|| uses(&side, &[&other])));
    assert!(!stops(&|| uses(&third, &["shared"])));
    assert!(stops(&|| uses(&side, &[&other, "shared"])));
    assert!(stops(&|| uses(&side, &["shared"])));
    uses(&side, &[&other]);
    assert!(stops(&|| {
        sides.set_memory(&other, SHARED, &[]).unwrap();
    }));
    assert!(stops(&|| {
        sides.remove(&other, &[]).unwrap();
    }));
}

/// Whether a chat reads others or ever did goes with its own run (#1494),
/// whatever it is now, and when the list can't say: never with what it asked to
/// be done later, nor with a chat that never has.
#[test]
fn a_run_knows_that_its_chat_once_read_others() {
    let (config, _scratch, keys) = kept("reach-once-used");
    let sides = chats(&config, &keys);
    let open = |title| sides.open_listed(title, SEPARATE).unwrap().0.id;
    let (side, other) = (open("a"), open("b"));
    let used =
        |side: Option<&str>, chat| Given::now(&config, &keys, &asked(side, chat)).used_others();
    assert!(!used(Some(&side), true) && !used(None, true));
    sides
        .set_memory(&side, SEPARATE, &[String::from("shared")])
        .unwrap();
    assert!(used(Some(&side), true));
    for memory in [SEPARATE, SHARED] {
        sides.set_memory(&side, memory, &[]).unwrap();
        assert!(used(Some(&side), true), "it once did");
        assert!(!used(Some(&side), false) && !used(Some(&other), true));
    }
    std::fs::write(config.scheduler.conversation.join("chats"), b"unread").unwrap();
    assert!(used(Some(&other), true) && !used(None, true));
}

/// What a run stopped by the second look had asked to do later waits for the
/// owner, as when the change itself finds the run (WO-082).
#[test]
fn what_the_second_look_stops_has_its_follow_ups_held() {
    let (config, _scratch, keys) = kept("reach-holds");
    let sides = chats(&config, &keys);
    let side = sides.open("a").unwrap().id;
    let run = "run-reach-holds";
    let send = vec![ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    }];
    let scope = crate::FollowupScope {
        root: config.scheduler.root.clone(),
        run: String::from(run),
        grants: send.clone(),
        channel: String::from("local"),
        depth: 0,
        ask: String::new(),
    };
    let now = Timestamp::now();
    let asked_for = crate::schedule_ops::request_followup(
        (&scope, None),
        &keys,
        "check again",
        600,
        &send,
        now,
    );
    assert!(
        matches!(asked_for, hatchling_core::ScheduleResult::Created { .. }),
        "the follow-up isn't kept"
    );
    let store = crate::schedule_ops::SealedScheduleStore::new(&config.scheduler.root, &keys);
    let held = || {
        let all = hatchling_scheduler::Store::load(&store).unwrap();
        all.iter().filter(|each| each.ledger.exhausted).count()
    };
    let given = Given::now(&config, &keys, &asked(Some(&side), true));
    given.look_again(run, &HeldHit::default());
    assert_eq!(held(), 0, "nothing was changed");
    sides.set_memory(&side, SEPARATE, &[]).unwrap();
    given.look_again("run-another", &HeldHit::default());
    assert_eq!(held(), 0, "nor is another run's");
    given.look_again(run, &HeldHit::default());
    assert_eq!(held(), 1);
}
