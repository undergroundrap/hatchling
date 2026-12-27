//! What a change of a schedule does to its record (WO-076).

use hatchling_core::FeedSpec;

use super::*;
use crate::dispatcher::{Ending, SentTo};
use crate::schedule::{AskedIn, Occurrence, Outcome, SCRIPT_FAILURES, validate};

/// 2026-09-21T14:13:20Z.
const NOW: i64 = 1_790_000_000;
/// The next hour after it, when an hourly schedule is due.
const HOUR: i64 = 1_790_002_800;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

fn cron(expr: &str) -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: expr.to_owned(),
        tz: String::from("UTC"),
    }
}

fn once(at: &str) -> ScheduleSpec {
    ScheduleSpec::Once {
        at: at.to_owned(),
        tz: String::from("UTC"),
    }
}

fn send(channel: &str) -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    }
}

fn goals(action: &str) -> ScheduleGrant {
    ScheduleGrant::Goals {
        action: action.to_owned(),
    }
}

/// What the broker holds in these tests: more than any schedule in them,
/// and a permission to send to each of their places, a page's too, so each
/// refusal is the rule's own.
fn held() -> BTreeSet<ScheduleGrant> {
    BTreeSet::from([
        send("local"),
        send("signal"),
        send("feed"),
        goals("query-goals"),
        goals("update-goal"),
    ])
}

/// The owner's schedule, made at [`NOW`], running at `when` and holding
/// `grants`.
fn made(when: ScheduleSpec, grants: Vec<ScheduleGrant>) -> Schedule {
    let all = grants.iter().cloned().collect();
    let mut schedule = validate(
        String::from("sch-1"),
        when,
        String::from("Read the news"),
        grants,
        String::from("local"),
        &all,
        at(NOW),
    )
    .unwrap();
    schedule.task_shown = true;
    schedule.ledger.revision = 7;
    schedule
}

fn hourly() -> Schedule {
    made(
        cron("0 * * * *"),
        vec![goals("query-goals"), send("local"), goals("gone-since")],
    )
}

fn plan(schedule: &Schedule) -> SchedulePlan {
    SchedulePlan {
        when: schedule.when.clone(),
        task: schedule.called().to_owned(),
        channel: schedule.channel.clone(),
    }
}

/// The change of `stored`, as it's read now, to what `edit` makes of it.
fn edited(
    stored: &Schedule,
    paused: Pause,
    second: i64,
    edit: impl FnOnce(&mut SchedulePlan),
) -> Result<Option<(Schedule, bool)>, ScheduleChange> {
    let mut to = plan(stored);
    edit(&mut to);
    change(
        stored,
        &plan(stored),
        &to,
        Now {
            held: &held(),
            pages: &["feed", "ideas"],
            paused,
            at: at(second),
        },
    )
}

/// The same, with nothing paused, that changed something: the record, and
/// whether a run is still to come.
fn changed(
    stored: &Schedule,
    second: i64,
    edit: impl FnOnce(&mut SchedulePlan),
) -> (Schedule, bool) {
    edited(stored, Pause::Off, second, edit).unwrap().unwrap()
}

/// Each of the three changed alone: the words, the time and the place.
const EACH: [fn(&mut SchedulePlan); 3] = [
    |to| to.task = String::from("Read the mail"),
    |to| to.when = cron("30 * * * *"),
    |to| to.channel = String::from("signal"),
];

fn to_place(place: &str) -> impl FnOnce(&mut SchedulePlan) {
    let place = place.to_owned();
    move |plan| plan.channel = place
}

/// Each of the three is changed alone, and everything else in the record
/// stays: its id, who made it, what it may do, its mark to keep running, its
/// place in a chain and the chat it was asked for in. Only its revision moves
/// on.
#[test]
fn a_change_leaves_everything_else_as_it_was() {
    let mut stored = hourly();
    stored.keeps_running = true;
    stored.depth = 1;
    stored.asked_by = Some(String::from("run-1"));
    stored.asked_in = Some(AskedIn {
        chat_id: String::from("chat-1"),
        deleted: Some(String::from("Taxes")),
        apart: Some(true),
        back: None,
    });
    let (words, owed) = changed(&stored, NOW, |to| to.task = String::from("Read the mail"));
    let mut expected = stored.clone();
    expected.task = String::from("Read the mail");
    expected.ledger.revision = 8;
    assert_eq!((words, owed), (expected, false));

    let (time, owed) = changed(&stored, NOW, |to| to.when = cron("30 * * * *"));
    let mut expected = stored.clone();
    expected.when = cron("30 * * * *");
    expected.next_due = 1_790_001_000;
    expected.ledger.revision = 8;
    assert_eq!((time, owed), (expected, false), "14:30, the next half hour");

    let (place, owed) = changed(&stored, NOW, to_place("signal"));
    let mut expected = stored;
    expected.channel = String::from("signal");
    expected.grants = vec![goals("query-goals"), send("signal"), goals("gone-since")];
    expected.ledger.revision = 8;
    assert_eq!((place, owed), (expected, false));
}

/// Its permissions there and back: the same ones, in the same order, as
/// there were, for one that could send to its own place only and for one that
/// could send to both. Neither the broker's others nor one it holds no more
/// is touched, and the permission is exchanged where it stood.
#[test]
fn a_place_changed_there_and_back_gives_the_permissions_there_were() {
    let own = hourly();
    let (there, _) = changed(&own, NOW, to_place("signal"));
    assert_eq!(
        there.grants,
        [goals("query-goals"), send("signal"), goals("gone-since")],
        "exchanged one for one, in its place"
    );
    let (back, _) = changed(&there, NOW, to_place("local"));
    assert_eq!(back.grants, own.grants);

    let both = made(
        cron("0 * * * *"),
        vec![send("local"), goals("query-goals"), send("signal")],
    );
    let (there, _) = changed(&both, NOW, to_place("signal"));
    assert_eq!(there.grants, both.grants, "it could already");
    assert_eq!(there.channel, "signal");
    let (back, _) = changed(&there, NOW, to_place("local"));
    assert_eq!(back.grants, both.grants);

    // Named twice, it's exchanged twice: never a place more than there was.
    let twice = made(cron("0 * * * *"), vec![send("local"), send("local")]);
    let (there, _) = changed(&twice, NOW, to_place("signal"));
    assert_eq!(there.grants, [send("signal"), send("signal")]);
}

/// A new place is one the broker may send to now, or it's refused as a new
/// schedule's would be; the owner's pages never are. What the broker holds
/// no more keeps nothing else from being changed.
#[test]
fn a_place_not_held_now_is_refused_and_nothing_else_is_asked() {
    let refused = |reason| Err(ScheduleChange::Refused { reason });
    let stored = hourly();
    let nowhere = ScheduleRefusal::ChannelNotGranted;
    for place in ["telegram", "feed", "ideas", ""] {
        assert_eq!(
            edited(&stored, Pause::Off, NOW, to_place(place)),
            refused(nowhere),
            "{place:?}"
        );
    }
    // The record's own permission to send there isn't enough by itself.
    let could = made(
        cron("0 * * * *"),
        vec![send("local"), send("telegram"), send("feed")],
    );
    for place in ["telegram", "feed"] {
        assert_eq!(
            edited(&could, Pause::Off, NOW, to_place(place)),
            refused(nowhere),
            "{place:?}"
        );
    }
    // Its own place taken from the broker since: its words still change,
    // and no permission is put back or taken.
    let mut to = plan(&stored);
    to.task = String::from("Read the mail");
    let nothing_held = Now {
        held: &BTreeSet::new(),
        pages: &["feed", "ideas"],
        paused: Pause::Off,
        at: at(NOW),
    };
    let (after, _) = change(&stored, &plan(&stored), &to, nothing_held)
        .unwrap()
        .unwrap();
    assert_eq!(after.grants, stored.grants);
}

/// What isn't what a new schedule could be is refused in the same words.
#[test]
fn a_plan_is_refused_as_a_new_schedule_would_be() {
    let stored = hourly();
    let refusal = |edit: fn(&mut SchedulePlan)| edited(&stored, Pause::Off, NOW, edit);
    let refused = |reason| Err(ScheduleChange::Refused { reason });
    let blanks: [fn(&mut SchedulePlan); 2] = [
        |to| to.task = String::from(" \n "),
        |to| to.task = "x".repeat(crate::MAX_TASK_BYTES + 1),
    ];
    for blank in blanks {
        assert_eq!(refusal(blank), refused(ScheduleRefusal::BadTask));
    }
    assert!(refusal(|to| to.task = "x".repeat(crate::MAX_TASK_BYTES)).is_ok());
    assert_eq!(
        refusal(|to| to.when = cron("61 * * * *")),
        refused(ScheduleRefusal::InvalidSpec)
    );
    assert_eq!(
        refusal(|to| to.when = cron("0 0 31 2 *")),
        refused(ScheduleRefusal::InvalidSpec),
        "it never fires"
    );
    assert_eq!(
        refusal(|to| to.when = once("2026-09-21T14:13:20")),
        refused(ScheduleRefusal::NotInFuture),
        "this second"
    );
    assert_eq!(
        refusal(|to| to.when = ScheduleSpec::Cron {
            expr: String::from("0 * * * *"),
            tz: String::new(),
        }),
        refused(ScheduleRefusal::MissingTimezone)
    );
}

/// A change is compared by what the schedule says. Two made from one
/// reading: the first stands and the second is stale, whichever of the
/// three moved. The same one again is done already, whatever came of the
/// schedule since. A run gone by isn't a change.
#[test]
fn a_second_edit_from_one_reading_is_stale_and_the_same_one_is_done() {
    let read = hourly();
    let now = |held| Now {
        held,
        pages: &["feed", "ideas"],
        paused: Pause::Off,
        at: at(NOW),
    };
    let held = held();
    let was = plan(&read);
    let mut second = plan(&read);
    second.task = String::from("Read the post");
    for edit in EACH {
        let mut first = plan(&read);
        edit(&mut first);
        let (mut stored, _) = change(&read, &was, &first, now(&held)).unwrap().unwrap();
        assert_eq!(
            change(&stored, &was, &second, now(&held)),
            Err(ScheduleChange::Stale)
        );
        assert_eq!(change(&stored, &was, &first, now(&held)), Ok(None));
        // Its run began before the lost answer was asked for again.
        stored.ledger.occurrence = Some(fire(OccurrenceState::Running));
        assert_eq!(change(&stored, &was, &first, now(&held)), Ok(None));
    }
    let mut ran = read;
    ran.ledger.revision = 12;
    ran.next_due += 3600;
    assert!(matches!(
        change(&ran, &was, &second, now(&held)),
        Ok(Some((after, false))) if after.next_due == ran.next_due && after.ledger.revision == 13
    ));
}

const fn fire(state: OccurrenceState) -> Occurrence {
    Occurrence {
        due: HOUR,
        missed: false,
        state,
    }
}

/// While its last run isn't settled, nothing changes, and the owner is told
/// which it is: going, its answer waiting, or on hold for them.
#[test]
fn while_a_run_is_unsettled_nothing_changes_and_it_says_which() {
    let failed = |ending| OccurrenceState::Finished {
        outcome: Outcome::Failed {
            reason: String::from("it ended"),
            ending,
        },
    };
    let answered = OccurrenceState::Finished {
        outcome: Outcome::Output {
            text: String::from("Two goals moved."),
            run: None,
        },
    };
    for (state, word) in [
        (OccurrenceState::Claimed, ScheduleChange::Running),
        (OccurrenceState::Running, ScheduleChange::Running),
        (answered, ScheduleChange::AnswerWaits),
        (failed(None), ScheduleChange::AnswerWaits),
        (
            failed(Some(Ending::Stopped(SentTo::Website))),
            ScheduleChange::Held,
        ),
        (
            OccurrenceState::Unknown { started: true },
            ScheduleChange::Held,
        ),
        (
            OccurrenceState::Stopped { started: false },
            ScheduleChange::Held,
        ),
    ] {
        for exhausted in [false, true] {
            let mut stored = hourly();
            stored.ledger.occurrence = Some(fire(state.clone()));
            stored.ledger.exhausted = exhausted;
            for edit in EACH {
                assert_eq!(
                    edited(&stored, Pause::Off, NOW, edit),
                    Err(word),
                    "{state:?}"
                );
            }
        }
    }
    let mut over = hourly();
    over.ledger.exhausted = true;
    assert_eq!(
        edited(&over, Pause::Off, NOW, to_place("signal")),
        Err(ScheduleChange::NotFound),
        "its one run is over"
    );
}

/// A run that's due isn't lost: with the time as it was it stays due, for
/// the new words; with a new time it's still due, and owed. One the owner
/// asked to be run again is due too.
#[test]
fn a_due_run_survives_a_change() {
    let due = hourly();
    assert_eq!(due.next_due, HOUR);
    let mut again = hourly();
    again.ledger.retried = true;
    for (stored, second) in [(&due, HOUR), (&due, HOUR + 30), (&again, NOW)] {
        let (words, owed) = changed(stored, second, |to| to.task = String::from("Read the mail"));
        assert_eq!((words.next_due, owed), (HOUR, false));
        assert_eq!(words.ledger.retried, stored.ledger.retried);
        for when in [cron("0 8 * * *"), once("2026-10-01T09:00")] {
            let (time, owed) = changed(stored, second, |to| to.when = when.clone());
            assert!(owed, "{when:?}");
            assert_eq!((time.next_due, &time.when), (HOUR, &when));
            assert_eq!(time.ledger.retried, stored.ledger.retried);
        }
    }
    // A second before, nothing is due: only the new times are to come.
    let (time, owed) = changed(&due, HOUR - 1, |to| to.when = cron("0 8 * * *"));
    assert_eq!((time.next_due, owed), (1_790_064_000, false));
}

/// One single time changed for another moves its one run, due or not, one
/// asked for again too. One that repeats instead still owes the due one.
#[test]
fn one_time_for_another_moves_its_one_run() {
    let stored = made(once("2026-09-21T15:00"), vec![send("local")]);
    assert_eq!(stored.next_due, HOUR);
    let mut again = made(once("2026-09-21T15:00"), vec![send("local")]);
    again.ledger.retried = true;
    for (stored, second) in [(&stored, NOW), (&stored, HOUR + 5), (&again, HOUR + 5)] {
        let (moved, owed) = changed(stored, second, |to| to.when = once("2026-09-21T16:00"));
        assert_eq!((moved.next_due, owed), (HOUR + 3600, false));
        assert!(!moved.ledger.retried && !moved.ledger.exhausted);
    }
    let (repeats, owed) = changed(&stored, HOUR + 5, |to| to.when = cron("30 * * * *"));
    assert_eq!((repeats.next_due, owed), (HOUR, true));
}

/// Paused, a new time while a run is due is refused; new words or a new
/// place aren't, and leave that run due. With none due, a new time is
/// taken. The pause for being away doesn't hold one marked to keep running.
#[test]
fn a_pause_refuses_only_a_new_time_while_a_run_is_due() {
    let mut kept = hourly();
    kept.keeps_running = true;
    let plain = hourly();
    let mut again = hourly();
    again.ledger.retried = true;
    let retime = |to: &mut SchedulePlan| to.when = cron("30 * * * *");
    for (stored, paused, second, refused) in [
        (&plain, Pause::On, HOUR, true),
        (&plain, Pause::Away, HOUR, true),
        (&kept, Pause::On, HOUR, true),
        (&kept, Pause::Away, HOUR, false),
        (&again, Pause::On, NOW, true),
        (&plain, Pause::On, HOUR - 1, false),
        (&plain, Pause::Away, HOUR - 1, false),
        (&plain, Pause::Off, HOUR, false),
    ] {
        let time = edited(stored, paused, second, retime);
        assert_eq!(
            time == Err(ScheduleChange::DueWhilePaused),
            refused,
            "{paused:?} at {second}"
        );
        assert_eq!(time.is_err(), refused);
        let [words, _, place] = EACH;
        for edit in [words, place] {
            let (after, owed) = edited(stored, paused, second, edit).unwrap().unwrap();
            assert_eq!((after.next_due, owed), (HOUR, false));
        }
    }
    // One single time for another moves its one run, and starts nothing. Made
    // to repeat, it would owe that run, which can't happen now.
    let single = made(once("2026-09-21T15:00"), vec![send("local")]);
    let mut asked_again = made(once("2026-09-21T15:00"), vec![send("local")]);
    asked_again.ledger.retried = true;
    for paused in [Pause::On, Pause::Away] {
        for stored in [&single, &asked_again] {
            let to_once = |to: &mut SchedulePlan| to.when = once("2026-09-21T16:00");
            let (moved, owed) = edited(stored, paused, HOUR + 5, to_once).unwrap().unwrap();
            assert_eq!((moved.next_due, owed), (HOUR + 3600, false));
            assert!(!moved.ledger.retried);
            let due = Err(ScheduleChange::DueWhilePaused);
            assert_eq!(edited(stored, paused, HOUR + 5, retime), due);
        }
        let to_once = |to: &mut SchedulePlan| to.when = once("2026-09-21T16:00");
        let due = Err(ScheduleChange::DueWhilePaused);
        assert_eq!(edited(&plain, paused, HOUR + 5, to_once), due);
    }
}

/// Only what the owner wrote, or approved, and is shown: one condition at a
/// time, each enough by itself, and said before anything of what it holds.
#[test]
fn what_the_owner_did_not_write_is_not_changeable() {
    let turned = |turn: fn(&mut Schedule)| {
        let mut schedule = hourly();
        turn(&mut schedule);
        schedule
    };
    for (what, stored) in [
        ("an agent's", turned(|it| it.creator = Creator::Agent)),
        ("its task isn't shown", turned(|it| it.task_shown = false)),
        ("a space's", turned(|it| it.space = Some(String::from("s")))),
        (
            "a feed's",
            turned(|it| {
                it.feed = Some(FeedSpec {
                    goals: Some(String::from("open")),
                    tracking: false,
                    tracking_source: None,
                    memory_tags: Vec::new(),
                    lookback_hours: 24,
                    max_items: 20,
                });
            }),
        ),
        (
            "the Feed page's",
            turned(|it| it.channel = String::from("feed")),
        ),
        (
            "the Ideas page's",
            turned(|it| it.channel = String::from("ideas")),
        ),
    ] {
        let no = Err(ScheduleChange::NotChangeable);
        assert_eq!(
            edited(&stored, Pause::Off, NOW, |to| to.task = String::from("x")),
            no,
            "{what}"
        );
        assert_eq!(edited(&stored, Pause::Off, NOW, |_| ()), no, "{what}");
        assert_eq!(
            edited(&stored, Pause::Off, NOW, to_place("signal")),
            no,
            "{what}"
        );
    }
}

/// A stopped script has no run to come: its time changes whatever it was,
/// paused or not, none is said to be on its way, and it's still stopped.
#[test]
fn a_stopped_script_is_owed_no_run() {
    for (name, failures, restored) in [("failed", 3, false), ("restored", 0, true)] {
        let mut stored = hourly();
        stored.script = Some(ScheduledScript {
            name: String::from("Rain check"),
            failures,
            restored,
            ..ScheduledScript::default()
        });
        let to = |to: &mut SchedulePlan| to.when = cron("30 * * * *");
        for paused in [Pause::Off, Pause::On] {
            let (changed, owed) = edited(&stored, paused, HOUR + 60, to).unwrap().unwrap();
            assert!(!owed, "{name}: a run is said to come");
            assert_eq!(changed.next_due, HOUR + 1_800, "{name}");
            assert_eq!(changed.due(), None, "{name}: it's started");
        }
    }
    // One that isn't stopped still has its run.
    let mut stored = hourly();
    stored.script = Some(ScheduledScript {
        name: String::from("Rain check"),
        ..ScheduledScript::default()
    });
    let to = |to: &mut SchedulePlan| to.when = cron("30 * * * *");
    let (_, owed) = edited(&stored, Pause::Off, HOUR + 60, to).unwrap().unwrap();
    assert!(owed, "a run that's due is forgotten");
}

/// A script's schedule keeps its place, whatever the owner holds; its time
/// and its name may change, and what it runs stays (WO-079).
#[test]
fn a_scripts_schedule_keeps_its_place() {
    let mut stored = hourly();
    stored.script = Some(ScheduledScript {
        name: String::from("Rain check"),
        path: String::from("/workspace/rain.py"),
        sha256: String::from("abc"),
        bytes: 3,
        limit_secs: 120,
        ..ScheduledScript::default()
    });
    let no = Err(ScheduleChange::Refused {
        reason: ScheduleRefusal::ChannelNotGranted,
    });
    let moved = edited(&stored, Pause::Off, NOW, to_place("signal"));
    assert_eq!(moved, no, "what it prints would go elsewhere");
    let renamed = edited(&stored, Pause::Off, NOW, |to| to.task = String::from("x"));
    let (changed, _) = renamed.unwrap().unwrap();
    assert_eq!(changed.called(), "x");
    // The name is its record's own: what stands for a task there, which an
    // older broker would give an agent, has no word of it.
    assert_eq!(changed.task, stored.task, "the task has its name");
    let script = |schedule: &Schedule| ScheduledScript {
        name: String::new(),
        ..schedule.script.clone().unwrap()
    };
    assert_eq!(script(&changed), script(&stored), "it runs something else");
}

/// What the owner's app shows a script by is its name, so that's what a
/// change is made from: one made from the task its record has is stale.
#[test]
fn a_change_of_a_script_goes_by_its_name() {
    let mut stored = hourly();
    stored.script = Some(ScheduledScript {
        name: String::from("Rain check"),
        ..ScheduledScript::default()
    });
    let from = |words: &str| {
        let was = SchedulePlan {
            when: stored.when.clone(),
            task: words.to_owned(),
            channel: stored.channel.clone(),
        };
        let to = SchedulePlan {
            when: cron("30 * * * *"),
            ..was.clone()
        };
        let now = Now {
            held: &held(),
            pages: &[],
            paused: Pause::Off,
            at: at(NOW),
        };
        change(&stored, &was, &to, now)
    };
    let (changed, _) = from("Rain check").unwrap().unwrap();
    assert_eq!(changed.when, cron("30 * * * *"));
    assert_eq!(changed.called(), "Rain check");
    assert!(from(&stored.task).is_err(), "it's known by its task");
}

/// The owner's start takes back all that stopped a script: its failures, and
/// that it came from a backup.
#[test]
fn a_script_its_owner_starts_is_stopped_no_more() {
    for (failures, restored) in [(SCRIPT_FAILURES, false), (0, true), (SCRIPT_FAILURES, true)] {
        let mut script = ScheduledScript {
            failures,
            restored,
            ..ScheduledScript::default()
        };
        assert!(script.stopped());
        script.start();
        assert!(!script.stopped() && script.failures == 0);
    }
}
