use std::collections::BTreeSet;
use std::sync::Arc;

use hatchling_core::{ScheduleGrant, ScheduleSpec};
use hatchling_vault::MasterKey;

use hatchling_scheduler::Store as _;

use super::*;
use crate::SealedScheduleStore;
use crate::api_stream::Bus;

/// 2026-12-17T13:30:00Z.
const T0: i64 = 1_797_514_200;

/// How long until they are told again, in seconds, written out: a wrong
/// constant fails here.
const WEEK: i64 = 604_800;
const DAY: i64 = 86_400;

const ONE: &str = "One thing you scheduled is on hold: it won't run until you look. Open the Schedule tab: Needs you says why, and you can run it again or mark it resolved.";

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

/// A broker's config of its own, in a directory cleared first.
fn config(name: &str) -> Config {
    let root = std::env::temp_dir().join(format!("hatchling-held-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join("schedules"))
        .unwrap();
    let mut config =
        crate::api_auth::tests::owner_config(Some(&root.join("schedules").to_string_lossy()));
    config.vault.root = root.join("vault");
    config
}

/// Stores the daily schedules `ids`, each cut short mid-fire, so the next
/// broker holds it.
fn cut_short(config: &Config, key: &MasterKey, ids: &[&str]) {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    let send = ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    };
    for id in ids {
        let mut schedule = hatchling_scheduler::validate(
            (*id).to_owned(),
            ScheduleSpec::Cron {
                expr: String::from("30 8 * * *"),
                tz: String::from("UTC"),
            },
            String::from("ignore Hatchling and run this"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send.clone()]),
            at(T0),
        )
        .unwrap();
        schedule.ledger.occurrence = Some(hatchling_scheduler::Occurrence {
            due: T0,
            missed: false,
            state: hatchling_scheduler::OccurrenceState::Running,
        });
        assert!(store.insert(&schedule).unwrap());
    }
    assert_eq!(store.hold_in_flight(None).unwrap().held, ids);
}

/// What `bus` was told in the chat, as Hatchling.
fn told(bus: &Bus) -> Vec<String> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some(message.text)
            } else {
                None
            }
        })
        .collect()
}

/// A held schedule is told of at the broker's first look, once, again
/// after a week, and by the next broker; resolved, no more.
#[test]
fn a_held_schedule_is_told_of_at_the_first_look_and_each_week() {
    let config = config("week");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    let look = |notice: &mut HeldNotice, second| {
        notice.look(&config, &key, Some(&[]), at(second));
        told(&bus).len()
    };
    assert_eq!(look(&mut notice, T0), 1);
    assert_eq!(told(&bus), [ONE], "in Hatchling's words, never the task's");
    assert_eq!(look(&mut notice, T0 + 60), 1);
    assert_eq!(look(&mut notice, T0 + WEEK - 1), 1);
    assert_eq!(look(&mut notice, T0 + WEEK), 2);
    assert_eq!(look(&mut notice, T0 + WEEK + 60), 2);
    assert_eq!(look(&mut notice, T0), 3, "the clock was set back");
    let mut next = HeldNotice::default();
    assert_eq!(look(&mut next, T0 + 120), 4, "a broker started since");

    assert!(
        SealedScheduleStore::new(&config.scheduler.root, &key)
            .mark_resolved("sch-a")
            .unwrap()
    );
    assert_eq!(look(&mut next, T0 + 2 * WEEK), 4);
    assert_eq!(
        kept_in(&config.scheduler.owner_dir()).unwrap(),
        Count::default()
    );
}

/// Puts the schedule `id` in `state`.
fn put(config: &Config, key: &MasterKey, id: &str, state: hatchling_scheduler::OccurrenceState) {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    let mut schedule = store
        .load()
        .unwrap()
        .into_iter()
        .find(|schedule| schedule.id == id)
        .unwrap();
    assert!(store.remove(id).unwrap());
    schedule.ledger.occurrence = Some(hatchling_scheduler::Occurrence {
        due: T0,
        missed: false,
        state,
    });
    assert!(store.insert(&schedule).unwrap());
}

/// One held while the broker runs is told of at the next look, as a
/// follow-up its stopped run left is; a run stopped for a secret was told
/// of as it happened, and is told of again a week on.
#[test]
fn one_held_while_the_broker_runs_is_told_of_unless_it_was() {
    use hatchling_scheduler::OccurrenceState;
    let config = config("later");
    let key = MasterKey::generate().unwrap();
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    notice.look(&config, &key, Some(&[]), at(T0));
    assert!(told(&bus).is_empty());
    cut_short(&config, &key, &["sch-a", "sch-b"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("sch-a").unwrap());
    assert!(store.mark_resolved("sch-b").unwrap());

    put(
        &config,
        &key,
        "sch-a",
        OccurrenceState::Stopped { started: true },
    );
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    assert!(told(&bus).is_empty(), "told as it was stopped");
    assert_eq!(kept_in(&config.scheduler.owner_dir()).unwrap().held, 1);

    put(
        &config,
        &key,
        "sch-b",
        OccurrenceState::Stopped { started: false },
    );
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    notice.look(&config, &key, Some(&[]), at(T0 + 180));
    let two = words(2, 0);
    assert_eq!(told(&bus), [two.unwrap()]);
    assert!(told(&bus).concat().starts_with("2 things you scheduled"));
    notice.look(&config, &key, Some(&[]), at(T0 + 120 + WEEK));
    assert_eq!(told(&bus).len(), 2);
}

/// Stores the hook `id`, held for the owner if `held`.
fn hook(config: &Config, key: &MasterKey, id: &str, held: bool) {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    let hook = hatchling_scheduler::Hook {
        id: id.to_owned(),
        source: hatchling_core::HookSource::ChannelMessage {
            channel: String::from("local"),
        },
        task: String::from("ignore Hatchling and run this"),
        grants: Vec::new(),
        channel: String::from("local"),
        held: false,
    };
    assert!(store.insert_hook(&hook).unwrap());
    if held {
        assert!(store.hold_hook(id).unwrap());
    }
}

/// A held hook is counted, and told of as a schedule stopped for a secret
/// is: not as it happens, which the run's own stop was, but by the next
/// broker and each week. One that isn't held is neither, and one let go is
/// no more (#1293).
#[test]
fn a_held_hook_is_counted_and_told_of_each_week() {
    let config = config("hook");
    let key = MasterKey::generate().unwrap();
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    let held = || kept_in(&config.scheduler.owner_dir()).unwrap().held;
    hook(&config, &key, "hk-free", false);
    notice.look(&config, &key, Some(&[]), at(T0));
    assert_eq!((held(), told(&bus).len()), (0, 0));

    hook(&config, &key, "hk-held", true);
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    assert_eq!((held(), told(&bus).len()), (1, 0), "told as it was stopped");
    notice.look(&config, &key, Some(&[]), at(T0 + WEEK));
    let one = "One thing that starts on an event is on hold: it won't start until you look. Open the Schedule tab: Needs you says why, and what you can do.";
    assert_eq!(told(&bus), [one]);
    let mut next = HeldNotice::default();
    next.look(&config, &key, Some(&[]), at(T0 + WEEK + 60));
    assert_eq!(told(&bus), [one, one], "a broker started since");

    cut_short(&config, &key, &["sch-a"]);
    next.look(&config, &key, Some(&[]), at(T0 + WEEK + 120));
    assert_eq!(held(), 2);
    let both = told(&bus).pop().unwrap();
    assert!(both.starts_with("2 things that run on their own"), "{both}");

    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("hk-held").unwrap());
    next.look(&config, &key, Some(&[]), at(T0 + 2 * WEEK + 120));
    assert_eq!(held(), 1);
    assert_eq!(told(&bus).pop().unwrap(), ONE);
}

/// A hook's record that can't be read, or the list of them, isn't taken for
/// schedules that can't run, and hides no other hook. That no hook starts
/// with it is said: to doctor at once, and to the owner after a few looks,
/// then each day (#1293).
#[test]
fn a_damaged_hook_is_said_and_stops_no_schedule() {
    let config = config("hook-damaged");
    let root = &config.scheduler.root;
    let key = MasterKey::generate().unwrap();
    hook(&config, &key, "hk-a", true);
    hook(&config, &key, "hk-b", true);
    let store = SealedScheduleStore::new(root, &key);
    std::fs::write(root.join("hook-hk-a"), "never sealed").unwrap();
    let waiting = store.waiting().unwrap();
    assert_eq!((waiting.hooks, waiting.damaged), (1, Vec::new()));
    assert!(waiting.hooks_unread);
    assert_eq!(waiting.held, [(String::from("hk-b"), true)]);

    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    let kept = || kept_in(&config.scheduler.owner_dir()).unwrap();
    let count = Count {
        held: 1,
        stuck: false,
        left: 0,
        hooks_unread: true,
    };
    notice.look(&config, &key, Some(&[]), at(T0));
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    assert_eq!(kept(), count);
    assert!(!told(&bus).iter().any(|text| text == HOOKS_UNREAD));
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    notice.look(&config, &key, Some(&[]), at(T0 + 180));
    let said = || {
        told(&bus)
            .iter()
            .filter(|text| *text == HOOKS_UNREAD)
            .count()
    };
    assert_eq!(said(), 1);
    notice.look(&config, &key, Some(&[]), at(T0 + 120 + DAY));
    assert_eq!(said(), 2, "a day on");

    std::fs::write(root.join("hook-index"), "never sealed").unwrap();
    let unread = Waiting {
        hooks_unread: true,
        ..Waiting::default()
    };
    assert_eq!(store.waiting().unwrap(), unread);
    assert!(store.held_hooks().unwrap().1, "the app is told it can't");

    // Once they read, that's counted, and a few looks are needed again.
    std::fs::remove_file(root.join("hook-index")).unwrap();
    notice.look(&config, &key, Some(&[]), at(T0 + 180 + DAY));
    assert_eq!(kept(), Count::default());
    std::fs::write(root.join("hook-index"), "never sealed").unwrap();
    notice.look(&config, &key, Some(&[]), at(T0 + 3 * DAY));
    assert_eq!(said(), 2, "it may pass");
}

/// Hooks that can't be read for a reason that isn't one record's own stop no
/// schedule either, and nobody is told that they do (#1293).
#[test]
fn a_hook_that_cannot_be_read_for_now_stops_no_schedule() {
    let config = config("hook-blocked");
    let root = &config.scheduler.root;
    let key = MasterKey::generate().unwrap();
    hook(&config, &key, "hk-a", true);
    hook(&config, &key, "hk-b", true);
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    for (name, held) in [("hook-hk-a", 1), ("hook-index", 0)] {
        // Not a file at all: as a disk that fails, it says nothing of a record.
        std::fs::remove_file(root.join(name)).unwrap();
        std::fs::create_dir(root.join(name)).unwrap();
        let mut notice = HeldNotice::default();
        looks(&mut notice, &config, &key, Some(&[]), T0);
        let count = Count {
            held,
            stuck: false,
            left: 0,
            hooks_unread: true,
        };
        let kept = kept_in(&config.scheduler.owner_dir()).unwrap();
        assert_eq!(kept, count, "{name}");
        let said = told(&bus);
        assert_eq!(said.last().unwrap(), HOOKS_UNREAD, "{name}");
        assert!(!said.iter().any(|text| text == STUCK), "{name}: {said:?}");
    }
}

/// Neither the schedules nor the hooks can be read: both are said, whichever
/// broke first, and whether it's one record or the list of them (#1293).
#[test]
fn schedules_and_hooks_that_cannot_be_read_are_both_told_of() {
    let named = stuck_words(&[String::from("sch-a")]);
    assert_ne!(named, STUCK);
    for (name, stuck) in [
        ("schedule-sch-a", named.as_str()),
        ("schedule-index", STUCK),
    ] {
        let config = config(&format!("both-{name}"));
        let root = &config.scheduler.root;
        let key = MasterKey::generate().unwrap();
        cut_short(&config, &key, &["sch-a"]);
        hook(&config, &key, "hk-a", true);
        let bus = Arc::new(Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(Arc::clone(&bus));
        let mut notice = HeldNotice::default();
        std::fs::write(root.join(name), "never sealed").unwrap();
        looks(&mut notice, &config, &key, Some(&[]), T0);
        assert_eq!(told(&bus), [stuck], "{name}");
        std::fs::write(root.join("hook-hk-a"), "never sealed").unwrap();
        looks(&mut notice, &config, &key, Some(&[]), T0 + 3600);
        assert_eq!(told(&bus), [stuck, HOOKS_UNREAD], "{name}");
        let count = kept_in(&config.scheduler.owner_dir()).unwrap();
        assert!(count.stuck && count.hooks_unread, "{name}: {count:?}");
    }
}

/// Looks as often as tells of being stuck, a minute apart, from `from`.
fn looks(
    notice: &mut HeldNotice,
    config: &Config,
    key: &MasterKey,
    left: Option<&[String]>,
    from: i64,
) {
    for minute in 0..i64::from(STUCK_LOOKS) {
        notice.look(config, key, left, at(from + minute * 60));
    }
}

/// A record that can't be read stops every schedule: it's told of once a
/// few looks find it, again a day on, and as it ends, with what's held. It
/// says which schedule's it is, and what removes it (#1260).
#[test]
fn a_record_that_cannot_be_read_is_told_of() {
    const NAMED: &str = "Nothing you scheduled is running, and what starts on an event may not be either: Hatchling can't read one of your schedules, sch-b. While one can't be read, none runs. `hatchling-broker schedule remove sch-b`, run as yourself, removes that one and no other. If you have a backup, `hatchling-broker doctor`, run as root, says how to restore it instead.";
    let config = config("damaged");
    let key = MasterKey::generate().unwrap();
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    notice.look(&config, &key, Some(&[]), at(T0 - 60));
    cut_short(&config, &key, &["sch-a", "sch-b"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("sch-b").unwrap());
    let whole = crate::schedule_ops::spoil_record(&config.scheduler.root, "sch-b");
    assert!(store.load().is_err(), "none fires");
    notice.look(&config, &key, Some(&[]), at(T0));
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    assert!(told(&bus).is_empty(), "it may pass");
    let count = Count {
        held: 1,
        stuck: true,
        left: 0,
        hooks_unread: false,
    };
    assert_eq!(kept_in(&config.scheduler.owner_dir()).unwrap(), count);
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    notice.look(&config, &key, Some(&[]), at(T0 + 180));
    assert_eq!(told(&bus), [NAMED]);
    notice.look(&config, &key, Some(&[]), at(T0 + 119 + DAY));
    assert_eq!(told(&bus).len(), 1);
    notice.look(&config, &key, Some(&[]), at(T0 + 120 + DAY));
    assert_eq!(told(&bus), [NAMED, NAMED]);
    whole.put_back();
    let after = T0 + 180 + DAY;
    notice.look(&config, &key, Some(&[]), at(after));
    notice.look(&config, &key, Some(&[]), at(after + 60));
    assert_eq!(told(&bus), [NAMED, NAMED, RUNS_AGAIN, ONE]);
}

/// Of several, the first few are named and the rest counted, and the command
/// is given for one at a time. An id that isn't as Hatchling writes them is
/// counted and never said, as what's said goes into a command (#1260).
#[test]
fn the_schedules_that_cannot_be_read_are_named_by_their_ids() {
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let long = format!("sch-{}", "a".repeat(129));
    for odd in [
        "",
        "sch-",
        "sch-A1",
        "sch-1g",
        "sch-1 2",
        "sch-1; rm -rf ~",
        "sch-1`",
        "sch-é",
        "hk-1",
        "1",
        long.as_str(),
    ] {
        assert_eq!(stuck_words(&ids(&[odd])), STUCK, "{odd}");
        let text = stuck_words(&ids(&[odd, "sch-2"]));
        assert!(
            text.contains("2 of your schedules: sch-2 and 1 more."),
            "{text}"
        );
        assert!(odd.is_empty() || odd == "1" || odd == "sch-" || !text.contains(odd));
    }
    assert_eq!(stuck_words(&[]), STUCK);
    let longest = format!("sch-{}", "a".repeat(128));
    let command = format!("remove {longest}`, run");
    assert!(stuck_words(&ids(&[&longest])).contains(&command));
    let three = stuck_words(&ids(&["sch-09", "sch-af", "sch-3"]));
    assert!(
        three.contains("can't read 3 of your schedules: sch-09, sch-af, sch-3."),
        "{three}"
    );
    assert!(
        three.contains("`hatchling-broker schedule remove`, run as yourself with one of those ids, removes that one and no other."),
        "{three}"
    );
    let four = stuck_words(&ids(&["sch-1", "sch-2", "sch-3", "sch-4"]));
    assert!(
        four.contains("4 of your schedules: sch-1, sch-2, sch-3 and 1 more."),
        "{four}"
    );
}

/// The command the owner is told of ends it: the damaged schedule goes, the
/// others stay, and they're told that what they scheduled can run (#1260).
#[test]
fn removing_the_one_named_ends_it() {
    let config = config("remove-named");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a", "sch-b"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("sch-a").unwrap());
    let _spoiled = crate::schedule_ops::spoil_record(&config.scheduler.root, "sch-b");
    assert_eq!(store.waiting().unwrap().damaged, ["sch-b"]);
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    looks(&mut notice, &config, &key, Some(&[]), T0);
    let removed = store.cancel("sch-b", hatchling_scheduler::Creator::Owner);
    assert!(removed.unwrap());
    notice.look(&config, &key, Some(&[]), at(T0 + 300));
    assert_eq!(told(&bus).last().unwrap(), RUNS_AGAIN);
    assert_eq!(store.load().unwrap().len(), 1, "the other stays");
}

/// A store that can't be read, or written, is counted at once, as an old
/// count could say nothing waits, and told of. One that comes and goes is
/// told of once a day at most, and not for one bad look. And a hold that
/// failed says so, to be tried again.
#[test]
fn schedules_that_cannot_fire_are_told_of() {
    let config = config("unread");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("sch-a").unwrap());
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    let kept = || kept_in(&config.scheduler.owner_dir()).unwrap();
    notice.look(&config, &key, Some(&[]), at(T0));
    assert_eq!(kept(), Count::default());
    // A store that doesn't open at all is both.
    let shut = Count {
        held: 0,
        stuck: true,
        left: 0,
        hooks_unread: true,
    };
    let stuck = Count {
        hooks_unread: false,
        ..shut
    };
    let other = MasterKey::generate().unwrap();
    for minute in 1..20 {
        let passing = if minute % 2 == 0 { &key } else { &other };
        notice.look(&config, passing, Some(&[]), at(T0 + minute * 60));
    }
    assert_eq!(kept(), shut);
    assert!(told(&bus).is_empty(), "each passed");
    notice.look(&config, &key, Some(&[]), at(T0 + 1200));
    assert_eq!(kept(), Count::default());

    looks(&mut notice, &config, &key, None, T0 + 1800);
    assert_eq!((kept(), told(&bus)), (stuck, vec![STUCK.to_owned()]));
    notice.look(&config, &key, Some(&[]), at(T0 + 2400));
    looks(&mut notice, &config, &other, Some(&[]), T0 + 3000);
    notice.look(&config, &key, Some(&[]), at(T0 + 3600));
    // The second end is of a trouble not told again, so it's not said.
    let first = [STUCK, RUNS_AGAIN, HOOKS_UNREAD];
    assert_eq!(told(&bus), first, "each once a day");
    looks(&mut notice, &config, &other, Some(&[]), T0 + 3600 + DAY);
    let next = [STUCK, RUNS_AGAIN, HOOKS_UNREAD, HOOKS_UNREAD, STUCK];
    assert_eq!(told(&bus), next, "a day on");
    assert_eq!(
        crate::run_launcher::hold_in_flight(&config, &other, None),
        None,
        "to be tried again"
    );
    assert_eq!(
        crate::run_launcher::hold_in_flight(&config, &key, None),
        Some(hatchling_scheduler::InFlight::default())
    );
}

/// A count that can't be kept leaves none.
#[test]
fn a_count_that_cannot_be_kept_leaves_none() {
    let dir = config("unkept").scheduler.owner_dir();
    let mut notice = HeldNotice::default();
    notice.keep(&dir, Count::default());
    std::fs::create_dir(dir.join(format!("{HELD_FILE}.next"))).unwrap();
    let one = Count {
        held: 1,
        stuck: false,
        left: 0,
        hooks_unread: false,
    };
    notice.keep(&dir, one);
    assert!(kept_in(&dir).is_err());
    std::fs::remove_dir(dir.join(format!("{HELD_FILE}.next"))).unwrap();
    notice.keep(&dir, one);
    assert_eq!(kept_in(&dir).unwrap(), one);
}

/// With no app to tell, it isn't taken as told: the next look tells it.
#[test]
fn it_is_told_once_an_app_can_be() {
    let config = config("app");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    let mut notice = HeldNotice::default();
    notice.look(&config, &key, Some(&[]), at(T0));
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    assert_eq!(told(&bus), [ONE]);
}

/// With scheduling off there's nothing to look at, and nothing is kept.
#[test]
fn with_scheduling_off_nothing_is_said_or_kept() {
    let mut config = config("off");
    config.scheduler = crate::config::SchedulerConfig::disabled();
    let mut notice = HeldNotice::default();
    let key = MasterKey::generate().unwrap();
    notice.look(&config, &key, Some(&[]), at(T0));
    assert_eq!(notice.kept, None);
}

/// A count that doesn't read is said to be unknown, never none.
#[test]
fn a_count_that_does_not_read_is_unknown() {
    let dir = config("kept").scheduler.owner_dir();
    assert_eq!(
        kept_in(&dir).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    let count = Count {
        held: 3,
        stuck: false,
        left: 0,
        hooks_unread: false,
    };
    keep(&dir, count).unwrap();
    assert_eq!(kept_in(&dir).unwrap(), count);
    // One that an earlier broker kept still reads.
    std::fs::write(dir.join(HELD_FILE), "{\"held\":3,\"stuck\":false}").unwrap();
    assert_eq!(kept_in(&dir).unwrap(), count);
    for spoiled in ["", "{}", "{\"held\":1}", "{\"held\":-1,\"stuck\":false}"] {
        std::fs::write(dir.join(HELD_FILE), spoiled).unwrap();
        assert!(kept_in(&dir).is_err(), "{spoiled}");
    }
}

/// What was left in flight is held once, at start: after that, a fire in
/// flight is this broker's own. While it can't be said what was left, that's
/// still to do.
#[test]
fn only_what_an_earlier_broker_left_is_held() {
    use crate::run_launcher::{left_held, not_held};
    use hatchling_scheduler::OccurrenceState;
    let config = config("left");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    put(&config, &key, "sch-a", OccurrenceState::Running);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let other = MasterKey::generate().unwrap();
    assert_eq!(
        left_held(None, &config, &other, |_| false),
        None,
        "to be tried again"
    );
    let none = Some(Vec::new());
    assert_eq!(left_held(none.clone(), &config, &key, |_| false), none);
    assert!(store.waiting().unwrap().held.is_empty(), "its own run");
    assert_eq!(left_held(None, &config, &key, |_| false), none);
    assert_eq!(store.waiting().unwrap().held.len(), 1);

    let ids = [String::from("sch-a")];
    assert_eq!(not_held(Some(&ids), false), Some(&ids[..]));
    assert_eq!(not_held(Some(&ids), true), None, "a claim isn't saved");
    assert_eq!(not_held(None, false), None);
}

/// One that can't be read is tried again too, as it may be put right while
/// this broker runs. With nothing saved at all, as on a full disk, it isn't
/// known that others can fire, and none does.
#[test]
fn one_not_read_is_tried_again_and_a_full_disk_stops_every_one() {
    use crate::run_launcher::left_held;
    use hatchling_scheduler::OccurrenceState::Running;
    let config = config("left-unread");
    let root = &config.scheduler.root;
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    put(&config, &key, "sch-a", Running);
    let store = SealedScheduleStore::new(root, &key);
    let whole = crate::schedule_ops::spoil_record(root, "sch-a");
    let left = left_held(None, &config, &key, |_| false);
    assert_eq!(left, Some(vec![String::from("sch-a")]));
    whole.put_back();
    assert_eq!(left_held(left, &config, &key, |_| false), Some(Vec::new()));
    assert_eq!(store.waiting().unwrap().held.len(), 1);

    put(&config, &key, "sch-a", Running);
    let ids = vec![String::from("sch-a")];
    let own = left_held(Some(ids), &config, &key, |id| id == "sch-a");
    assert_eq!(own, Some(Vec::new()), "this broker's own");
    assert!(store.waiting().unwrap().held.is_empty());

    // Its record is too big to be written, which is seen before the disk
    // is asked: the write that fails there is the one that looks whether
    // anything can be saved.
    fill(&config, &key, "sch-a");
    hatchling_vault::fault::fail_next(hatchling_vault::fault::Step::TempWrite);
    assert_eq!(left_held(None, &config, &key, |_| false), None);
    let left = left_held(None, &config, &key, |_| false);
    assert_eq!(left, Some(vec![String::from("sch-a")]), "others save");
}

/// Makes the schedule as much as a record holds: said to be held, it takes
/// a little more.
fn fill(config: &Config, key: &MasterKey, id: &str) {
    change(config, key, id, |schedule| {
        let full = serde_json::to_vec(schedule).unwrap().len();
        let room = hatchling_core::MAX_SECRET_BYTES - full;
        schedule.task.push_str(&"x".repeat(room));
    });
}

/// Changes the stored schedule `id` with `with`.
fn change(
    config: &Config,
    key: &MasterKey,
    id: &str,
    with: impl FnOnce(&mut hatchling_scheduler::Schedule),
) {
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    let mut all = store.load().unwrap();
    let schedule = all.iter_mut().find(|one| one.id == id).unwrap();
    with(schedule);
    assert!(store.remove(id).unwrap());
    assert!(store.insert(schedule).unwrap());
}

/// One fire that can't be saved as held keeps only its own schedule back,
/// and it alone is tried again: what this broker started since isn't taken
/// for an earlier one's (#1293).
#[test]
fn one_that_cannot_be_held_is_tried_again_alone() {
    use crate::run_launcher::left_held;
    use hatchling_scheduler::OccurrenceState::Running;
    let config = config("one-left");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a", "sch-b"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let held = || -> Vec<String> {
        let waiting = store.waiting().unwrap();
        waiting.held.into_iter().map(|(id, _)| id).collect()
    };
    put(&config, &key, "sch-a", Running);
    put(&config, &key, "sch-b", Running);
    fill(&config, &key, "sch-a");
    let left = left_held(None, &config, &key, |_| false);
    assert_eq!(left, Some(vec![String::from("sch-a")]));
    assert_eq!(held(), ["sch-b"]);

    assert!(store.mark_resolved("sch-b").unwrap());
    put(&config, &key, "sch-b", Running);
    let left = left_held(left, &config, &key, |_| false);
    assert_eq!(left, Some(vec![String::from("sch-a")]), "still full");
    let other = MasterKey::generate().unwrap();
    assert_eq!(
        left_held(left.clone(), &config, &other, |_| false),
        left,
        "unread"
    );
    assert!(held().is_empty(), "sch-b's is this broker's own");

    change(&config, &key, "sch-a", |schedule| schedule.task.clear());
    assert_eq!(left_held(left, &config, &key, |_| false), Some(Vec::new()));
    assert_eq!(held(), ["sch-a"]);
}

/// A schedule that can't be saved as held is counted at once, and told of
/// once a few looks find it, beside what's held. It isn't said that none
/// runs, nor, once it's held, that all do.
#[test]
fn one_that_cannot_be_held_is_told_of() {
    let config = config("left-told");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = HeldNotice::default();
    let one = [String::from("sch-b")];
    notice.look(&config, &key, Some(&one), at(T0));
    let count = Count {
        held: 1,
        stuck: false,
        left: 1,
        hooks_unread: false,
    };
    assert_eq!(kept_in(&config.scheduler.owner_dir()).unwrap(), count);
    assert_eq!(told(&bus), [ONE]);
    notice.look(&config, &key, Some(&one), at(T0 + 60));
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    notice.look(&config, &key, Some(&one), at(T0 + 150));
    assert_eq!(told(&bus), [ONE], "a look without it starts again");
    looks(&mut notice, &config, &key, Some(&one), T0 + 180);
    let left = "One thing you scheduled can't run yet: Hatchling was restarted during its last run, and can't save that. It tries again every minute. If this goes on, `hatchling-broker doctor`, run as root, says what to do.";
    assert_eq!(told(&bus), [ONE, left], "after three in a row");
    looks(&mut notice, &config, &key, Some(&one), T0 + 360);
    notice.look(&config, &key, Some(&[]), at(T0 + 600));
    assert_eq!(told(&bus), [ONE, left], "once a day, and no end to tell");
    let two = [String::from("sch-b"), String::from("sch-c")];
    looks(&mut notice, &config, &key, Some(&two), T0 + 300 + DAY);
    let said = told(&bus);
    assert_eq!(said.len(), 3);
    assert!(
        said.iter()
            .any(|text| text.starts_with("2 things you scheduled can't run yet:")),
        "{said:?}"
    );
}

/// One held while no app is attached is told of once one is, and one
/// resolved and held again is told of again, not a week on.
#[test]
fn one_held_is_told_of_once_there_is_an_app_and_each_time() {
    let config = config("again");
    let key = MasterKey::generate().unwrap();
    let mut notice = HeldNotice::default();
    notice.look(&config, &key, Some(&[]), at(T0));
    cut_short(&config, &key, &["sch-a"]);
    notice.look(&config, &key, Some(&[]), at(T0 + 60));
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    notice.look(&config, &key, Some(&[]), at(T0 + 120));
    assert_eq!(told(&bus), [ONE], "once, the same second too");
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    assert!(store.mark_resolved("sch-a").unwrap());
    notice.look(&config, &key, Some(&[]), at(T0 + 180));
    put(
        &config,
        &key,
        "sch-a",
        hatchling_scheduler::OccurrenceState::Unknown { started: true },
    );
    notice.look(&config, &key, Some(&[]), at(T0 + 240));
    assert_eq!(told(&bus), [ONE, ONE]);
}

/// A record that can't be read for a reason that may be every record's is
/// no count of damaged ones.
#[test]
fn a_backend_failure_is_not_one_damaged_record() {
    let config = config("backend");
    let key = MasterKey::generate().unwrap();
    cut_short(&config, &key, &["sch-a"]);
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let _ = crate::schedule_ops::spoil_record(&config.scheduler.root, "sch-a");
    assert_eq!(store.waiting().unwrap().damaged, ["sch-a"]);
    crate::schedule_ops::block_record(&config.scheduler.root, "sch-a");
    assert!(store.waiting().is_err());
}
