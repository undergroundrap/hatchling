//! The approved copy of a script on the sealed store.

use hatchling_scheduler::Store as _;
use hatchling_vault::MasterKey;

use super::*;
use crate::api_auth::tests::{Scratch, owner_config, scratch};
use crate::schedule_ops::handle_schedule_op;

/// 2026-09-21T14:13:20Z.
const NOW: i64 = 1_790_000_000;
const TEXT: &str = "print('dry')\n";

struct World {
    config: Config,
    key: MasterKey,
    _dir: Scratch,
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

impl World {
    fn new(name: &str) -> Self {
        let mut config = owner_config(None);
        config.channels = vec![String::from("local"), String::from("signal")];
        let dir = scratch(&format!("script-store-{name}"));
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        Self {
            config,
            key: MasterKey::generate().unwrap(),
            _dir: dir,
        }
    }

    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, &self.key)
    }

    fn make(&self) -> String {
        let script = ProposedScript::read("/workspace/rain.py", TEXT.as_bytes().to_vec()).unwrap();
        let when = ScheduleSpec::Cron {
            expr: String::from("0 * * * *"),
            tz: String::from("UTC"),
        };
        let made = create(
            (&self.config, &self.key),
            &when,
            ("Rain check", None),
            &script,
            at(NOW),
        );
        let ScheduleResult::Created { id } = made else {
            unreachable!("the schedule wasn't made")
        };
        id
    }

    fn stored(&self) -> Schedule {
        self.store().load().unwrap().into_iter().next().unwrap()
    }

    /// The names of what's kept, but for the index.
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.config.scheduler.root)
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.contains("sch-"))
            .collect();
        names.sort();
        names
    }

    fn ask(&self, op: &hatchling_core::ScheduleOp, creator: Creator) -> ScheduleResult {
        handle_schedule_op(&self.config, &self.key, op, at(NOW), creator)
    }
}

/// What's stored is what was approved, sealed: the file on disk has no word
/// of it, and all it may do is post in the owner's chat.
#[test]
fn an_approved_script_is_kept_sealed_and_whole() {
    let world = World::new("kept");
    let id = world.make();
    let stored = world.stored();
    let script = stored.script.clone().unwrap();
    assert_eq!(stored.creator, Creator::Owner);
    let posts = ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    };
    assert_eq!(stored.grants, [posts], "it may do something else");
    assert_eq!(
        (stored.channel.as_str(), stored.task_shown),
        ("local", true)
    );
    assert_eq!(
        (script.bytes, script.limit_secs, script.failures),
        (13, 120, 0)
    );
    assert_eq!(script.sha256, sha256_hex(TEXT.as_bytes()));
    assert!(
        world.store().script_of(&id).unwrap()
            == KeptScript::Whole(script, TEXT.as_bytes().to_vec()),
        "another copy is kept"
    );
    assert_eq!(world.entries().len(), 2);
    for name in world.entries() {
        let file = std::fs::read(world.config.scheduler.root.join(name)).unwrap();
        let plain = file
            .windows(5)
            .any(|run| run == b"print" || run == b"Rain ");
        assert!(!plain, "it isn't sealed");
    }
    assert_eq!(
        read(&world.config, &world.key, &id),
        ScheduleScript::Script {
            text: String::from(TEXT)
        }
    );
}

/// What the record has as a task is one sentence of the broker's, whatever
/// the agent called the script: that's all an older broker, which knows no
/// scripts, would give an agent. The name is with the script. Changed by the
/// owner, it's still so, and the list says the new one.
#[test]
fn a_scripts_name_is_never_in_its_record_as_a_task() {
    let world = World::new("name");
    let id = world.make();
    let in_the_record = || {
        let vault = world.store().vault().unwrap();
        let record: serde_json::Value = read_json(&vault, &entry_name(&id)).unwrap().unwrap();
        let words = |value: &serde_json::Value| value.as_str().map(str::to_owned);
        let name = record.get("script").and_then(|script| script.get("name"));
        (record.get("task").and_then(words), name.and_then(words))
    };
    let task = Some(String::from(TASK));
    let named = Some(String::from("Rain check"));
    assert_eq!(in_the_record(), (task.clone(), named), "as approved");
    let stored = world.stored();
    let plan = |words: &str| hatchling_core::ui::SchedulePlan {
        when: stored.when.clone(),
        task: words.to_owned(),
        channel: stored.channel.clone(),
    };
    let (was, to) = (plan("Rain check"), plan("Umbrella"));
    let (config, key) = (&world.config, &world.key);
    let changed = crate::schedule_ops::change_schedule(config, key, &id, &was, &to, at(NOW));
    let done = hatchling_core::ui::ScheduleChange::Changed { owed: false };
    assert_eq!(changed, done);
    let named = Some(String::from("Umbrella"));
    assert_eq!(in_the_record(), (task, named), "as its owner changed it");
    let list = hatchling_core::ScheduleOp::List { after: None };
    let ScheduleResult::Listed { schedules, .. } = world.ask(&list, Creator::Owner) else {
        unreachable!("no list")
    };
    let shown = schedules.first().and_then(|shown| shown.task.as_deref());
    assert_eq!(shown, Some("Umbrella"), "the list says another");
}

/// A copy that was changed, or is gone, is never handed on, and the owner is
/// told so when they look.
#[test]
fn a_copy_that_is_not_the_approved_one_is_never_handed_on() {
    let world = World::new("changed");
    let id = world.make();
    let vault = world.store().vault().unwrap();
    let name = secret_name(&script_name(&id)).unwrap();
    for other in ["print('wet')\n", "print('dry')\n\n"] {
        let copy = Secret::new(other.as_bytes().to_vec()).unwrap();
        vault.store(&name, &copy).unwrap();
        let kept = world.store().script_of(&id).unwrap();
        assert!(kept == KeptScript::Changed, "another script is handed on");
        assert_eq!(
            read(&world.config, &world.key, &id),
            ScheduleScript::Changed
        );
    }
    vault.remove(&name).unwrap();
    let kept = world.store().script_of(&id).unwrap();
    assert!(kept == KeptScript::Changed, "a missing copy isn't told");
    assert_eq!(
        read(&world.config, &world.key, "sch-none"),
        ScheduleScript::NotFound
    );
}

/// Removed by the owner, its copy goes with it: nothing of it is kept.
#[test]
fn a_removed_schedule_takes_its_copy_along() {
    let world = World::new("removed");
    let id = world.make();
    let cancel = hatchling_core::ScheduleOp::Cancel { id: id.clone() };
    assert_eq!(world.ask(&cancel, Creator::Agent), ScheduleResult::NotFound);
    assert_eq!(world.entries().len(), 2, "an agent removed it");
    assert_eq!(
        world.ask(&cancel, Creator::Owner),
        ScheduleResult::Cancelled
    );
    assert!(world.entries().is_empty(), "something of it is kept");
    assert!(!world.store().lost_its_script(&id).unwrap());
}

/// A full store takes none, and keeps no copy of one it didn't take.
#[test]
fn a_full_store_keeps_no_copy() {
    let world = World::new("full");
    let id = world.make();
    let like = world.stored();
    let vault = world.store().vault().unwrap();
    let full: Vec<String> = (0..MAX_SCHEDULES).map(|n| format!("sch-{n}")).collect();
    write_json(&vault, INDEX, &full).unwrap();
    let before = world.entries();
    let another = Schedule {
        id: String::from("sch-another"),
        ..like
    };
    let taken = world.store().insert_script(&another, TEXT.as_bytes());
    assert!(!taken.unwrap(), "a full store took it");
    assert_eq!(world.entries(), before, "a copy of it is kept");
    let kept = world
        .store()
        .script_ran(&id, ran(ScriptEnd::Lost), &Found::Same);
    assert!(kept.is_ok());
}

/// The words of a mended file take the place of those the owner approved
/// before, at one moment: one schedule, the new one, and nothing of the old
/// is kept. Another file's stays, and a full store takes what replaces one.
#[test]
fn another_script_of_the_same_file_replaces_the_one_before() {
    let world = World::new("replaced");
    let made = |path: &str, text: &str| {
        let script = ProposedScript::read(path, text.as_bytes().to_vec()).unwrap();
        let when = ScheduleSpec::Cron {
            expr: String::from("30 8 * * *"),
            tz: String::from("UTC"),
        };
        create(
            (&world.config, &world.key),
            &when,
            ("Mended", None),
            &script,
            at(NOW),
        )
    };
    let old = world.make();
    let ScheduleResult::Created { id: other } = made("/workspace/other.py", TEXT) else {
        unreachable!("the other one wasn't made")
    };
    let vault = world.store().vault().unwrap();
    let mut index: Vec<String> = read_json(&vault, INDEX).unwrap().unwrap();
    // The rest of a full store, whose records nobody finds.
    index.extend((index.len()..MAX_SCHEDULES).map(|n| format!("sch-{n}")));
    write_json(&vault, INDEX, &index).unwrap();
    let ScheduleResult::Created { id: new } = made("/workspace/rain.py", "print('wet')\n") else {
        unreachable!("a full store refused what replaces one")
    };
    let index: Vec<String> = read_json(&vault, INDEX).unwrap().unwrap();
    assert_eq!(index.len(), MAX_SCHEDULES);
    assert!(!index.contains(&old), "both are on the schedule");
    assert!(index.contains(&new) && index.contains(&other));
    assert!(!world.entries().iter().any(|name| name.contains(&old)));
    let kept = world.store().script_of(&new).unwrap();
    assert!(matches!(kept, KeptScript::Whole(_, bytes) if bytes == b"print('wet')\n"));
    let kept = world.store().script_of(&other).unwrap();
    assert!(matches!(kept, KeptScript::Whole(..)), "another file's went");
}

/// What the replaced one printed, and couldn't be posted yet, is kept for the
/// owner, as when a schedule is removed.
#[test]
fn a_replaced_script_leaves_what_was_not_posted_yet() {
    let world = World::new("replaced-answer");
    let old = world.make();
    let vault = world.store().vault().unwrap();
    let mut stored = world.stored();
    stored.ledger.occurrence = Some(hatchling_scheduler::Occurrence {
        due: NOW,
        missed: false,
        state: hatchling_scheduler::OccurrenceState::Finished {
            outcome: hatchling_scheduler::Outcome::Output {
                text: String::from("what it printed"),
                run: None,
            },
        },
    });
    write_json(&vault, &entry_name(&old), &stored).unwrap();
    world.make();
    let kept = world.store().parked().unwrap();
    assert!(
        matches!(kept.as_slice(), [one] if one.schedule_id == old && one.text == "what it printed"),
        "what it had printed is lost"
    );
}

/// Restored from a backup, a script is due at no time, whatever time has
/// passed, until its owner starts it: one press, then it's as it was.
#[test]
fn a_restored_script_is_stopped_until_its_owner_starts_it() {
    let world = World::new("restored");
    assert_eq!(world.store().stop_restored().unwrap(), Some(0));
    let id = world.make();
    assert_eq!(world.store().stop_restored().unwrap(), Some(1));
    let due = world.stored().next_due;
    assert!(due > NOW);
    assert_eq!(world.stored().due(), None, "it's still due");
    let list = hatchling_core::ScheduleOp::List { after: None };
    let ScheduleResult::Listed { schedules, .. } = world.ask(&list, Creator::Owner) else {
        unreachable!("no list")
    };
    let shown = schedules.first().unwrap();
    assert_eq!(shown.task.as_deref(), Some("Rain check"), "it has no name");
    let shown = shown.script.clone().unwrap();
    assert_eq!((shown.failures, shown.stopped), (0, true));
    let retry = hatchling_core::ScheduleOp::Retry { id };
    assert_eq!(world.ask(&retry, Creator::Owner), ScheduleResult::Retried);
    assert_eq!(world.stored().due(), Some(at(NOW)), "it isn't started");
    // One that was running as the backup was made is on hold as well: one
    // press is for both.
    let mut stored = world.stored();
    stored.ledger.occurrence = Some(hatchling_scheduler::Occurrence {
        due: NOW,
        missed: false,
        state: hatchling_scheduler::OccurrenceState::Unknown { started: true },
    });
    let vault = world.store().vault().unwrap();
    write_json(&vault, &entry_name(&stored.id), &stored).unwrap();
    assert_eq!(world.store().stop_restored().unwrap(), Some(1));
    assert_eq!(world.ask(&retry, Creator::Owner), ScheduleResult::Retried);
    assert!(world.stored().due().is_some(), "it takes two presses");
}

/// A restored store whose list of schedules can't be read runs none of them,
/// and a damaged record runs nothing: neither stops a restore.
#[test]
fn a_restored_store_that_cannot_be_read_is_said() {
    let world = World::new("restored-damaged");
    let id = world.make();
    let entry = |name: &str| {
        let names = std::fs::read_dir(&world.config.scheduler.root).unwrap();
        let mut paths = names.filter_map(|entry| Some(entry.ok()?.path()));
        paths
            .find(|path| path.to_string_lossy().ends_with(name))
            .unwrap()
    };
    std::fs::write(entry(&entry_name(&id)), b"spoiled").unwrap();
    assert_eq!(world.store().stop_restored().unwrap(), Some(0));
    std::fs::write(entry(INDEX), b"spoiled").unwrap();
    assert_eq!(world.store().stop_restored().unwrap(), None);
}

/// One that can't be read just now may still run once it's in place: that
/// isn't said as damage, neither of a record nor of the list. So the store
/// isn't put in place.
#[test]
fn a_restored_store_that_is_not_read_now_is_not_called_damaged() {
    for list in [false, true] {
        let world = World::new(&format!("restored-unread-{list}"));
        let id = world.make();
        let name = if list {
            String::from(INDEX)
        } else {
            entry_name(&id)
        };
        let names = std::fs::read_dir(&world.config.scheduler.root).unwrap();
        let mut paths = names.filter_map(|entry| Some(entry.ok()?.path()));
        let path = paths
            .find(|path| path.to_string_lossy().ends_with(&name))
            .unwrap();
        // A folder where the file was: reading it fails, and says no more.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(world.store().stop_restored().is_err(), "{list}: it goes on");
    }
}

const fn ran(end: ScriptEnd) -> ScriptRan {
    ScriptRan {
        at: NOW,
        end,
        ran_ms: 5,
        printed: 7,
    }
}

/// How the last run went is kept, failures in a row are counted, and a wait
/// for the computer that came to nothing leaves the count as it was.
#[test]
fn failures_in_a_row_are_counted_and_a_good_run_ends_the_count() {
    let world = World::new("count");
    let id = world.make();
    let store = world.store();
    for (end, failures) in [
        (ScriptEnd::Exited { code: 1 }, 1),
        (ScriptEnd::OutOfTime, 2),
        (ScriptEnd::Busy, 2),
        (ScriptEnd::Done, 0),
        (ScriptEnd::Signaled { signal: 9 }, 1),
        (ScriptEnd::Lost, 2),
    ] {
        let (next, tell) = store.script_ran(&id, ran(end), &Found::Nothing).unwrap();
        assert_eq!((next, tell), (Next::GoesOn, false), "{end:?}");
        let script = world.stored().script.unwrap();
        assert_eq!((script.last, script.failures), (Some(ran(end)), failures));
    }
    let third = store.script_ran(&id, ran(ScriptEnd::NotStarted), &Found::Nothing);
    assert_eq!(third.unwrap(), (Next::Stopped, false));
    let gone = store.script_ran("sch-none", ran(ScriptEnd::Done), &Found::Same);
    assert_eq!(gone.unwrap(), (Next::Removed, false));
    let summary = |world: &World| {
        let list = hatchling_core::ScheduleOp::List { after: None };
        let ScheduleResult::Listed { schedules, .. } = world.ask(&list, Creator::Owner) else {
            unreachable!("no list")
        };
        schedules.first().cloned().unwrap()
    };
    let shown = summary(&world).script.unwrap();
    assert_eq!((shown.failures, shown.stopped), (3, true));
    assert_eq!(shown.path, "/workspace/rain.py");
    // “Run again” starts it: due now, with nothing counted.
    let retry = hatchling_core::ScheduleOp::Retry { id };
    assert_ne!(world.ask(&retry, Creator::Agent), ScheduleResult::Retried);
    assert_eq!(world.ask(&retry, Creator::Owner), ScheduleResult::Retried);
    assert_eq!(world.stored().due(), Some(at(NOW)));
    let shown = summary(&world).script.unwrap();
    assert_eq!((shown.failures, shown.stopped), (0, false));
    // One that isn't stopped has nothing to start again.
    assert_eq!(world.ask(&retry, Creator::Owner), ScheduleResult::NotFound);
}

/// A record written by an older Hatchling lost what it runs, and the copy
/// says so.
#[test]
fn a_record_that_lost_its_script_is_known_by_its_copy() {
    let world = World::new("older");
    let id = world.make();
    world.store().forget_script(&id);
    assert!(world.store().lost_its_script(&id).unwrap());
    assert!(!world.store().lost_its_script("sch-other").unwrap());
    let kept = world.store().script_of(&id).unwrap();
    assert!(kept == KeptScript::None, "it's still run as a script");
}

/// With the scheduler off, nothing is made.
#[test]
fn without_a_scheduler_no_script_is_kept() {
    let mut world = World::new("off");
    world.config.scheduler = crate::SchedulerConfig::disabled();
    let script = ProposedScript::read("/workspace/rain.py", TEXT.as_bytes().to_vec()).unwrap();
    let when = ScheduleSpec::Once {
        at: String::from("2026-10-01T09:00"),
        tz: String::from("UTC"),
    };
    let made = create(
        (&world.config, &world.key),
        &when,
        ("x", None),
        &script,
        at(NOW),
    );
    assert_eq!(made, ScheduleResult::Denied);
}
