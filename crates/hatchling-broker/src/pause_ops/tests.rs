use std::collections::BTreeSet;

use hatchling_core::{ScheduleGrant, ScheduleSpec};
use hatchling_scheduler::{OccurrenceState, Store as _, validate};
use hatchling_vault::MasterKey;

use super::*;

/// 2026-11-26T11:31:00Z.
const T0: i64 = 1_795_692_660;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

fn config(root: &std::path::Path) -> SchedulerConfig {
    let mut config = SchedulerConfig::disabled();
    config.root = root.to_path_buf();
    config
}

fn root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "hatchling-test-pause-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

/// A schedule made at `made`, as the broker makes one: `when` in UTC.
fn schedule(id: &str, when: ScheduleSpec, made: i64) -> hatchling_scheduler::Schedule {
    let send = ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    };
    validate(
        id.to_owned(),
        when,
        String::from("tidy the inbox"),
        vec![send.clone()],
        String::from("local"),
        &BTreeSet::from([send]),
        at(made),
    )
    .unwrap()
}

/// One made at `made` that fires once, `when` in UTC.
pub(crate) fn once(id: &str, when: &str, made: i64) -> hatchling_scheduler::Schedule {
    let spec = ScheduleSpec::Once {
        at: String::from(when),
        tz: String::from("UTC"),
    };
    schedule(id, spec, made)
}

/// Writes something that isn't a pause in the pause's entry.
fn spoil(config: &SchedulerConfig, key: &dyn OpensStores) {
    write_json(&vault(&config.root, key).unwrap(), PAUSE, &"not a pause").unwrap();
}

fn hourly() -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: String::from("0 * * * *"),
        tz: String::from("UTC"),
    }
}

/// The pause is kept sealed across brokers: a second read, as a restarted
/// broker's, finds it as it was set. Under another key it can't be read,
/// and that's a pause too.
#[test]
fn the_pause_survives_a_restart_and_one_unread_is_a_pause() {
    let root = root("restart");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    assert_eq!(pause_here(&config, &key), None, "none set");
    assert!(!held(&config, &key));
    let set = pause(&config, &key, at(T0), PausedBy::Owner).unwrap();
    let since = Some(u64::try_from(T0).unwrap());
    assert_eq!(
        set,
        PauseView {
            since,
            by: PausedBy::Owner
        }
    );
    assert_eq!(
        pause_here(&config, &key),
        Some(set),
        "as a restart reads it"
    );
    assert!(held(&config, &key));
    let other = MasterKey::generate().unwrap();
    assert_eq!(
        pause_here(&config, &other),
        Some(PauseView {
            since: None,
            by: PausedBy::Unreadable
        })
    );
    assert!(held(&config, &other));
    // With no schedule store there's nothing to pause, and nothing held.
    let off = SchedulerConfig::disabled();
    assert_eq!(pause_here(&off, &key), None);
    assert!(pause(&off, &key, at(T0), PausedBy::Owner).is_err());
    assert!(resume(&off, &key, at(T0)).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// Pausing again keeps the pause since it began; the owner's own pause
/// takes the place of an away one, and being away never takes the place
/// of the owner's. One that can't be read is written afresh.
#[test]
fn a_pause_on_stays_as_it_began_unless_the_owner_pauses_an_away_one() {
    let root = root("again");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let away = pause(&config, &key, at(T0), PausedBy::Away).unwrap();
    assert_eq!(
        pause(&config, &key, at(T0 + 60), PausedBy::Away).unwrap(),
        away
    );
    let owner = pause(&config, &key, at(T0 + 120), PausedBy::Owner).unwrap();
    let since = Some(u64::try_from(T0 + 120).unwrap());
    assert_eq!(
        owner,
        PauseView {
            since,
            by: PausedBy::Owner
        }
    );
    assert_eq!(
        pause(&config, &key, at(T0 + 180), PausedBy::Away).unwrap(),
        owner
    );
    assert_eq!(
        pause(&config, &key, at(T0 + 240), PausedBy::Owner).unwrap(),
        owner
    );
    spoil(&config, &key);
    let afresh = pause(&config, &key, at(T0 + 300), PausedBy::Owner).unwrap();
    assert_eq!(afresh.since, Some(u64::try_from(T0 + 300).unwrap()));
    assert_eq!(pause_here(&config, &key), Some(afresh));
    let _ = std::fs::remove_dir_all(&root);
}

/// Resumed after several due times, each schedule moves on to its first
/// fire after now, and what it missed is answered: an hourly one its
/// count, a one-shot gone. A schedule not yet due stays as it was.
/// Resuming again, or when Hatchling wasn't paused, moves nothing.
#[test]
fn resumed_each_schedule_moves_on_from_now_and_its_missed_fires_are_listed() {
    let root = root("resume");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let store = SealedScheduleStore::new(&root, &key);
    // T0 is 11:31: the hourly one is due at 12:00.
    let hourly = schedule("sch-hourly", hourly(), T0);
    let once = schedule(
        "sch-once",
        ScheduleSpec::Once {
            at: String::from("2026-11-26T13:15"),
            tz: String::from("UTC"),
        },
        T0,
    );
    let later = schedule(
        "sch-later",
        ScheduleSpec::Once {
            at: String::from("2026-11-27T09:00"),
            tz: String::from("UTC"),
        },
        T0,
    );
    for made in [&hourly, &once, &later] {
        assert!(store.insert(made).unwrap());
    }
    // Not paused: resuming moves nothing, though the hourly one is due.
    let noon = T0 + 29 * 60;
    assert_eq!(resume(&config, &key, at(noon + 60)).unwrap(), []);
    assert_eq!(store.load().unwrap().len(), 3);
    let _ = pause(&config, &key, at(T0), PausedBy::Owner).unwrap();
    // 14:30: it missed 12:00, 13:00 and 14:00, and the one-shot its 13:15.
    let resumed_at = noon + 2 * 3600 + 30 * 60;
    let missed = resume(&config, &key, at(resumed_at)).unwrap();
    assert_eq!(
        missed,
        [
            MissedFire {
                schedule_id: String::from("sch-hourly"),
                first: u64::try_from(noon).unwrap(),
                count: 3,
                once: false,
            },
            MissedFire {
                schedule_id: String::from("sch-once"),
                first: u64::try_from(once.next_due).unwrap(),
                count: 1,
                once: true,
            },
        ]
    );
    assert_eq!(pause_here(&config, &key), None, "lifted");
    let kept = store.load().unwrap();
    let ids: Vec<&str> = kept.iter().map(|kept| kept.id.as_str()).collect();
    assert_eq!(ids, ["sch-hourly", "sch-later"], "the one-shot is gone");
    let next = kept.iter().map(|kept| kept.next_due).collect::<Vec<_>>();
    assert_eq!(next, [noon + 3 * 3600, later.next_due]);
    assert_eq!(resume(&config, &key, at(resumed_at + 60)).unwrap(), []);
    let _ = std::fs::remove_dir_all(&root);
}

/// What fires once and was due before anything held it back still runs once
/// the pause is lifted, and what came due after is missed, however one pause
/// followed another. When the first began isn't known, both are missed.
#[test]
fn what_fires_once_is_missed_from_when_it_was_first_held_back() {
    use PausedBy::{Away, Owner};
    /// What happens to the pause, in minutes from `T0`.
    #[derive(Debug, Clone, Copy)]
    enum Then {
        Pause(i64, PausedBy),
        Resume(i64),
        Spoil,
        /// One an earlier version wrote.
        Older(PausedBy),
    }
    use Then::{Older, Pause, Resume, Spoil};
    // Made at 11:31, due at 12:00, 13:15 and 14:00, all but the last two
    // before 14:31, 180 minutes in.
    let cases: [(&str, &[Then], &[&str]); 12] = [
        ("owner", &[Pause(60, Owner)], &["after", "kept"]),
        // Begun in the second it was due: held back by it.
        ("that-second", &[Pause(104, Away)], &["after"]),
        ("away", &[Pause(60, Away)], &["after"]),
        (
            "away-owner",
            &[Pause(60, Away), Pause(120, Owner)],
            &["after", "kept"],
        ),
        (
            "away-owner-late",
            &[Pause(60, Away), Pause(170, Owner)],
            &["after"],
        ),
        (
            "away-away-owner",
            &[Pause(60, Away), Pause(120, Away), Pause(170, Owner)],
            &["after"],
        ),
        (
            "owner-away-owner",
            &[Pause(60, Owner), Pause(120, Away), Pause(170, Owner)],
            &["after", "kept"],
        ),
        (
            "resumed-between",
            &[Pause(60, Away), Resume(61), Pause(62, Owner)],
            &["after", "kept"],
        ),
        (
            "unread-away",
            &[Pause(60, Away), Spoil, Pause(170, Away)],
            &["before", "after", "kept"],
        ),
        (
            "unread-owner",
            &[Pause(60, Away), Spoil, Pause(170, Owner)],
            &["before", "after", "kept"],
        ),
        (
            "older-owner",
            &[Older(Away), Pause(170, Owner)],
            &["before", "after", "kept"],
        ),
        ("older", &[Older(Owner)], &["before", "after", "kept"]),
    ];
    for (name, steps, missed) in cases {
        let root = root(name);
        let key = MasterKey::generate().unwrap();
        let store = SealedScheduleStore::new(&root, &key);
        let mut kept = once("kept", "2026-11-26T14:00", T0);
        kept.keeps_running = true;
        for made in [
            once("before", "2026-11-26T12:00", T0),
            once("after", "2026-11-26T13:15", T0),
            kept,
        ] {
            assert!(store.insert(&made).unwrap());
        }
        for step in steps {
            // Read afresh each time, as by a broker started since.
            let config = config(&root);
            let minute = |minutes: i64| at(T0 + minutes * 60);
            match *step {
                Pause(minutes, by) => {
                    let _ = pause(&config, &key, minute(minutes), by).unwrap();
                }
                Resume(minutes) => {
                    let early = resume(&config, &key, minute(minutes)).unwrap();
                    assert_eq!(early, [], "{name}");
                }
                Spoil => spoil(&config, &key),
                Older(by) => {
                    let since = u64::try_from(T0 + 60 * 60).unwrap();
                    let entry = serde_json::json!({"paused": {"since": since, "by": by}});
                    write_json(&vault(&root, &key).unwrap(), PAUSE, &entry).unwrap();
                }
            }
        }
        let answered = resume(&config(&root), &key, at(T0 + 180 * 60)).unwrap();
        let answered: Vec<&str> = answered
            .iter()
            .map(|fire| fire.schedule_id.as_str())
            .collect();
        assert_eq!(answered, missed, "{name}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A pause that began later than now, as the clock was set back since, says
/// nothing of what was due before it: what fires once is missed, and none is
/// taken to have been due before Hatchling held it back.
#[test]
fn a_pause_dated_later_than_now_spares_nothing() {
    use PausedBy::{Away, Owner};
    /// Each in minutes from `T0`, and who paused.
    type Pauses = &'static [(i64, PausedBy)];
    // Due at 12:00 and 12:30, lifted at 13:01, 90 minutes in.
    let cases: [(&str, Pauses, &[&str]); 3] = [
        ("late-both", &[(120, Owner)], &["once", "kept"]),
        ("late-owner", &[(60, Away), (120, Owner)], &["kept"]),
        ("late-none", &[(60, Away), (89, Owner)], &[]),
    ];
    for (name, pauses, missed) in cases {
        let root = root(name);
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let store = SealedScheduleStore::new(&root, &key);
        let mut kept = once("kept", "2026-11-26T12:30", T0);
        kept.keeps_running = true;
        for made in [once("once", "2026-11-26T12:00", T0), kept] {
            assert!(store.insert(&made).unwrap());
        }
        for (minutes, by) in pauses {
            let _ = pause(&config, &key, at(T0 + minutes * 60), *by).unwrap();
        }
        let answered = resume(&config, &key, at(T0 + 90 * 60)).unwrap();
        let answered: Vec<&str> = answered
            .iter()
            .map(|fire| fire.schedule_id.as_str())
            .collect();
        assert_eq!(answered, missed, "{name}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A held one-shot the owner retries while paused stays due across the
/// resume, and isn't listed as missed: it's theirs, and runs once lifted.
/// Claimed, it's no longer marked retried.
#[test]
fn a_fire_retried_while_paused_stays_due_and_isnt_missed() {
    let root = root("retried");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let store = SealedScheduleStore::new(&root, &key);
    let once = schedule(
        "sch-once",
        ScheduleSpec::Once {
            at: String::from("2026-11-26T13:15"),
            tz: String::from("UTC"),
        },
        T0,
    );
    let due = once.next_due;
    assert!(store.insert(&once).unwrap());
    // Claimed, then the broker died: held, of unknown outcome.
    assert_eq!(
        store.claim_due("sch-once", 0, due, None, false).unwrap(),
        hatchling_scheduler::Claim::Claimed
    );
    assert_eq!(store.hold_in_flight(None).unwrap().held, ["sch-once"]);
    let _ = pause(&config, &key, at(due + 60), PausedBy::Owner).unwrap();
    assert!(store.retry("sch-once", at(due + 120)).unwrap());
    assert_eq!(resume(&config, &key, at(due + 3600)).unwrap(), []);
    let kept = store.load().unwrap();
    let retried = kept.first().unwrap();
    assert_eq!(retried.next_due, due + 120, "still due, as retried");
    assert!(retried.ledger.retried && !retried.ledger.exhausted);
    let revision = retried.ledger.revision;
    assert_eq!(
        store
            .claim_due("sch-once", revision, due + 120, None, true)
            .unwrap(),
        hatchling_scheduler::Claim::Claimed
    );
    assert!(!store.load().unwrap().first().unwrap().ledger.retried);
    // A retried fire that's skipped, a run of it being active, is no
    // longer marked either.
    let cron = schedule("sch-hourly", hourly(), T0);
    let first = cron.next_due;
    assert!(store.insert(&cron).unwrap());
    let _ = store
        .claim_due("sch-hourly", 0, first, Some(first + 3600), false)
        .unwrap();
    let _ = store.hold_in_flight(None).unwrap().held;
    assert!(store.retry("sch-hourly", at(first + 60)).unwrap());
    let marked = store.load().unwrap();
    let marked = marked.iter().find(|kept| kept.id == "sch-hourly").unwrap();
    assert!(marked.ledger.retried);
    assert!(
        store
            .skip_due(
                "sch-hourly",
                marked.ledger.revision,
                first + 60,
                Some(first + 3600)
            )
            .unwrap()
    );
    let skipped = store.load().unwrap();
    assert!(
        !skipped
            .iter()
            .find(|kept| kept.id == "sch-hourly")
            .unwrap()
            .ledger
            .retried
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A pause that can't be read is lifted as any: the schedules move on.
#[test]
fn an_unreadable_pause_is_lifted_and_moves_the_schedules_on() {
    let root = root("unread");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let _ = pause(&config, &key, at(T0), PausedBy::Owner).unwrap();
    spoil(&config, &key);
    assert_eq!(
        pause_here(&config, &key),
        Some(PauseView {
            since: None,
            by: PausedBy::Unreadable
        })
    );
    let store = SealedScheduleStore::new(&root, &key);
    assert!(store.insert(&schedule("sch-hourly", hourly(), T0)).unwrap());
    assert!(held(&config, &key), "unreadable");
    let missed = resume(&config, &key, at(T0 + 3600)).unwrap();
    assert_eq!(missed.len(), 1);
    assert!(!held(&config, &key));
    let _ = std::fs::remove_dir_all(&root);
}

/// A cron that missed more fires than are counted is said to have missed
/// that many, and still moves on from now.
#[test]
fn missed_fires_are_counted_to_their_bound() {
    let every_minute = hatchling_scheduler::Timing::parse(&ScheduleSpec::Cron {
        expr: String::from("* * * * *"),
        tz: String::from("UTC"),
    })
    .unwrap();
    let from = at(T0);
    let (count, next) = crate::schedule_ops::missed_from(&every_minute, from, at(T0 + 60 * 5000));
    assert_eq!(count, hatchling_core::ui::MAX_MISSED_COUNTED);
    assert_eq!(next, Some(at(T0 + 60 * 5001)));
    let (count, _) = crate::schedule_ops::missed_from(&every_minute, from, at(T0 + 120));
    assert_eq!(count, 3);
}

/// Pausing stops each run in flight that runs without the owner, of this
/// store only, and each launched while paused as it's launched; a chat run
/// the owner started runs on. Once the pause is lifted, a run launched
/// runs (WO-070).
#[test]
fn pausing_stops_the_runs_without_the_owner_and_those_launched_until_resumed() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::{Pausable, Stoppable};
    let root = root("stops");
    let elsewhere = self::root("stops-elsewhere");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let (scheduled, chat, other) = (HeldHit::default(), HeldHit::default(), HeldHit::default());
    let cell = |name: &str| format!("pause-{name}-{}", std::process::id());
    let _scheduled = Pausable::new(&root, &cell("scheduled"), &scheduled, false);
    let _chat = Stoppable::new(&cell("chat"), &chat);
    let _other = Pausable::new(&elsewhere, &cell("other"), &other, false);
    pause(&config, &key, at(T0), PausedBy::Owner).unwrap();
    assert!(scheduled.paused(), "a run without the owner is stopped");
    assert!(!chat.over(), "the owner's chat run runs on");
    assert!(!other.over(), "another store's run runs on");
    let late = HeldHit::default();
    let launched = Pausable::new(&root, &cell("late"), &late, false);
    assert!(late.paused(), "launched as the pause landed: stopped too");
    drop(launched);
    resume(&config, &key, at(T0 + 60)).unwrap();
    let after = HeldHit::default();
    let _after = Pausable::new(&root, &cell("after"), &after, false);
    assert!(!after.over(), "resumed, a run launched runs");
    // A resume with no pause on lifts the board's too.
    pause(&config, &key, at(T0 + 120), PausedBy::Owner).unwrap();
    assert!(after.paused());
    write_json(&vault(&config.root, &key).unwrap(), PAUSE, &Kept::default()).unwrap();
    resume(&config, &key, at(T0 + 180)).unwrap();
    let last = HeldHit::default();
    let _last = Pausable::new(&root, &cell("last"), &last, false);
    assert!(!last.over());
    let _ = std::fs::remove_dir_all(&root);
}

/// The away pause spares the runs of schedules the owner marked to keep
/// running (WO-070): one in flight runs on, and one launched runs, while
/// any other is stopped. The schedules are told it's the away pause. The
/// owner's own pause, taking its place, stops those too.
#[test]
fn the_away_pause_spares_the_runs_that_keep_running() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::Pausable;
    let root = root("away-runs");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let cell = |name: &str| format!("away-{name}-{}", std::process::id());
    let (kept, other) = (HeldHit::default(), HeldHit::default());
    let _kept = Pausable::new(&root, &cell("kept"), &kept, true);
    let _other = Pausable::new(&root, &cell("other"), &other, false);
    assert_eq!(holds(&config, &key), Holds::Off);
    pause(&config, &key, at(T0), PausedBy::Away).unwrap();
    assert_eq!(holds(&config, &key), Holds::Away);
    assert!(other.paused(), "a run that doesn't keep running is stopped");
    assert!(!kept.over(), "one that keeps running runs on");
    let (late_kept, late_other) = (HeldHit::default(), HeldHit::default());
    let _late_kept = Pausable::new(&root, &cell("late-kept"), &late_kept, true);
    let _late_other = Pausable::new(&root, &cell("late-other"), &late_other, false);
    assert!(!late_kept.over(), "launched while away, it runs");
    assert!(late_other.paused());
    pause(&config, &key, at(T0 + 60), PausedBy::Owner).unwrap();
    assert_eq!(holds(&config, &key), Holds::On);
    assert!(
        kept.paused() && late_kept.paused(),
        "the owner's pause stops all"
    );
    let after = HeldHit::default();
    let _after = Pausable::new(&root, &cell("after"), &after, true);
    assert!(after.paused(), "launched under the owner's pause, stopped");
    resume(&config, &key, at(T0 + 120)).unwrap();
    assert_eq!(holds(&config, &key), Holds::Off);
    spoil(&config, &key);
    assert_eq!(holds(&config, &key), Holds::On, "unreadable holds all");
    let _ = std::fs::remove_dir_all(&root);
}

/// Lifting the away pause leaves a schedule the owner marked to keep
/// running as it is, due or not: it ran on, so it missed nothing, and one
/// due now runs at the next tick. Every other moves on, its fires listed.
/// Lifting the owner's own pause moves the marked one on too (WO-070).
#[test]
fn lifting_the_away_pause_leaves_what_kept_running() {
    let root = root("away-resume");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let store = SealedScheduleStore::new(&root, &key);
    let mut backup = schedule("sch-backup", hourly(), T0);
    backup.keeps_running = true;
    assert!(store.insert(&backup).unwrap());
    assert!(store.insert(&schedule("sch-other", hourly(), T0)).unwrap());
    let due = |id: &str| {
        store
            .load()
            .unwrap()
            .into_iter()
            .find(|schedule| schedule.id == id)
            .unwrap()
            .next_due
    };
    let first = due("sch-backup");
    pause(&config, &key, at(T0), PausedBy::Away).unwrap();
    let missed = resume(&config, &key, at(first + 60)).unwrap();
    let ids: Vec<&str> = missed
        .iter()
        .map(|fire| fire.schedule_id.as_str())
        .collect();
    assert_eq!(ids, ["sch-other"]);
    assert_eq!(due("sch-backup"), first, "still due: it runs next tick");
    assert!(due("sch-other") > first + 60);
    pause(&config, &key, at(first + 120), PausedBy::Owner).unwrap();
    let missed = resume(&config, &key, at(first + 180)).unwrap();
    let ids: Vec<&str> = missed
        .iter()
        .map(|fire| fire.schedule_id.as_str())
        .collect();
    assert_eq!(ids, ["sch-backup"]);
    assert!(due("sch-backup") > first + 180);
    let _ = std::fs::remove_dir_all(&root);
}

/// What a pause held back is never spared by being away (WO-070): one
/// that can't be read, paused for the owner's being away, is written as
/// the owner's, and lifting it moves a marked schedule on as any. Paused
/// away after the owner's own pause, the owner's stays, on the board too:
/// a marked schedule's run launched then is stopped.
#[test]
fn being_away_never_spares_what_a_pause_held_back() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::Pausable;
    let root = root("away-held");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let store = SealedScheduleStore::new(&root, &key);
    let mut backup = schedule("sch-backup", hourly(), T0);
    backup.keeps_running = true;
    assert!(store.insert(&backup).unwrap());
    let first = backup.next_due;
    pause(&config, &key, at(T0), PausedBy::Owner).unwrap();
    spoil(&config, &key);
    let held = pause(&config, &key, at(T0 + 60), PausedBy::Away).unwrap();
    assert_eq!(
        held,
        PauseView {
            since: Some(u64::try_from(T0 + 60).unwrap()),
            by: PausedBy::Owner
        }
    );
    assert_eq!(holds(&config, &key), Holds::On);
    let cell = format!("away-held-{}", std::process::id());
    let late = HeldHit::default();
    let _late = Pausable::new(&root, &cell, &late, true);
    assert!(late.paused(), "the owner's pause stays on the board");
    // Unreadable again, lifting it moves the marked schedule on.
    spoil(&config, &key);
    let missed = resume(&config, &key, at(first + 60)).unwrap();
    let ids: Vec<&str> = missed
        .iter()
        .map(|fire| fire.schedule_id.as_str())
        .collect();
    assert_eq!(ids, ["sch-backup"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Where the fire of `id` stands in the store at `root`.
fn fire(root: &std::path::Path, key: &MasterKey, id: &str) -> Option<OccurrenceState> {
    let schedules = SealedScheduleStore::new(root, key).load().unwrap();
    let found = schedules.iter().find(|schedule| schedule.id == id);
    found
        .and_then(|schedule| schedule.ledger.occurrence.as_ref())
        .map(|fire| fire.state.clone())
}

/// What a run had asked to do later is held as the pause stops it, not once
/// it's next looked at: the broker may be started again in between. What a
/// run that's spared asked for isn't held.
#[test]
fn pausing_holds_what_the_runs_it_stops_had_asked_for() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::Pausable;
    let root = root("holds-asked");
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let store = SealedScheduleStore::new(&root, &key);
    let cell = |name: &str| format!("holds-asked-{name}-{}", std::process::id());
    for name in ["kept", "stopped"] {
        let mut later = schedule(&format!("sch-{name}"), hourly(), T0);
        later.asked_by = Some(cell(name));
        assert!(store.insert(&later).unwrap());
    }
    let _kept = Pausable::new(&root, &cell("kept"), &HeldHit::default(), true);
    let _stopped = Pausable::new(&root, &cell("stopped"), &HeldHit::default(), false);
    let state = |id: &str| fire(&root, &key, id);
    pause(&config, &key, at(T0), PausedBy::Away).unwrap();
    let held = Some(OccurrenceState::Stopped { started: false });
    assert_eq!(state("sch-stopped"), held);
    assert_eq!(state("sch-kept"), None);
    pause(&config, &key, at(T0 + 60), PausedBy::Owner).unwrap();
    assert_eq!(state("sch-kept"), held);
    resume(&config, &key, at(T0 + 120)).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// The owner's pause that can't be kept is refused, and stops what was
/// running all the same; it isn't on, so a run launched after runs. One for
/// their being away stops nothing.
#[test]
fn a_pause_that_cant_be_kept_still_stops_the_runs_in_flight() {
    use crate::held_check::HeldHit;
    use crate::run_launcher::Pausable;
    let root = root("unkept");
    // A file where the store should be.
    std::fs::write(&root, "").unwrap();
    let key = MasterKey::generate().unwrap();
    let config = config(&root);
    let cell = |name: &str| format!("unkept-{name}-{}", std::process::id());
    let hit = HeldHit::default();
    let _run = Pausable::new(&root, &cell("run"), &hit, false);
    assert!(pause(&config, &key, at(T0), PausedBy::Away).is_err());
    assert!(!hit.over(), "away, nothing is stopped");
    assert!(pause(&config, &key, at(T0), PausedBy::Owner).is_err());
    assert!(hit.paused(), "the owner's stops it");
    let after = HeldHit::default();
    let _after = Pausable::new(&root, &cell("after"), &after, false);
    assert!(!after.over(), "it isn't on");
    let _ = std::fs::remove_file(&root);
}
