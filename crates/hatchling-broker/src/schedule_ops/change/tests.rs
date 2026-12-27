//! A change of a schedule, on the sealed store. What may change is tested
//! where it's decided, in `hatchling_scheduler::change`.

use std::collections::BTreeSet;

use hatchling_core::ui::PausedBy;
use hatchling_core::{HookSource, ScheduleGrant, ScheduleRefusal, ScheduleResult, ScheduleSpec};
use hatchling_scheduler::{
    Dispatcher, Hook, Launcher, Occurrence, OccurrenceState, Outcome, Run, RunRequest, Schedule,
    Store as _, validate,
};
use hatchling_vault::MasterKey;

use super::*;
use crate::api_auth::tests::{Scratch, owner_config, scratch};
use crate::pause_ops::{pause, resume};
use crate::schedule_ops::dispatch_once;

/// 2026-09-21T14:13:20Z.
const NOW: i64 = 1_790_000_000;
/// 15:00 that day, when an hourly schedule is due.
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

fn send(channel: &str) -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    }
}

/// A broker that may send to this chat and to `signal`, with one schedule
/// of the owner's, `sch-1`, hourly from [`HOUR`], that asks for `first
/// words` and answers in this chat.
struct Kept {
    config: Config,
    key: MasterKey,
    _dir: Scratch,
}

impl Kept {
    fn new(name: &str) -> Self {
        let mut config = owner_config(None);
        config.channels = vec![String::from("local"), String::from("signal")];
        let dir = scratch(&format!("change-{name}"));
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        let kept = Self {
            config,
            key: MasterKey::generate().unwrap(),
            _dir: dir,
        };
        let held = BTreeSet::from([send("local")]);
        let mut schedule = validate(
            String::from("sch-1"),
            cron("0 * * * *"),
            String::from("first words"),
            vec![send("local")],
            String::from("local"),
            &held,
            at(NOW),
        )
        .unwrap();
        schedule.task_shown = true;
        assert!(kept.store().insert(&schedule).unwrap());
        kept
    }

    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, &self.key)
    }

    /// The schedule as it's stored.
    fn stored(&self) -> Schedule {
        self.store().load().unwrap().into_iter().next().unwrap()
    }

    /// Writes the schedule as `edit` makes it.
    fn put(&self, edit: impl FnOnce(&mut Schedule)) {
        let mut schedule = self.stored();
        edit(&mut schedule);
        let vault = self.store().vault().unwrap();
        write_json(&vault, &entry_name("sch-1"), &schedule).unwrap();
    }

    /// The record's bytes on the disk. Sealed afresh by each write, they're
    /// the same only while nothing wrote it.
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.config.scheduler.root.join(entry_name("sch-1"))).unwrap()
    }

    fn change(&self, was: &SchedulePlan, to: &SchedulePlan, second: i64) -> ScheduleChange {
        change_schedule(&self.config, &self.key, "sch-1", was, to, at(second))
    }

    /// Changes it from what it says now to what `edit` makes of that.
    fn edit(&self, second: i64, edit: impl FnOnce(&mut SchedulePlan)) -> ScheduleChange {
        let was = plan(&self.stored());
        let mut to = was.clone();
        edit(&mut to);
        self.change(&was, &to, second)
    }
}

fn plan(schedule: &Schedule) -> SchedulePlan {
    SchedulePlan {
        when: schedule.when.clone(),
        task: schedule.task.clone(),
        channel: schedule.channel.clone(),
    }
}

fn words(to: &mut SchedulePlan) {
    to.task = String::from("second words");
}

fn time(to: &mut SchedulePlan) {
    to.when = cron("30 * * * *");
}

fn place(to: &mut SchedulePlan) {
    to.channel = String::from("signal");
}

const DONE: ScheduleChange = ScheduleChange::Changed { owed: false };

/// A key that looks, each time a store is opened with it, at who has to
/// wait: whoever pauses, and whoever writes a schedule.
#[derive(Debug)]
struct Looking<'k> {
    key: &'k MasterKey,
    waits: std::sync::Mutex<Vec<(bool, bool)>>,
}

impl OpensStores for Looking<'_> {
    fn key_for(
        &self,
        vault: &hatchling_vault::Vault,
        root: &std::path::Path,
        store: hatchling_vault::Store,
    ) -> Result<hatchling_vault::OpenedKey<'_>, hatchling_vault::Error> {
        let writes = matches!(STORE.try_lock(), Err(std::sync::TryLockError::WouldBlock));
        self.waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((crate::pause_ops::is_held(), writes));
        self.key.key_for(vault, root, store)
    }

    fn keys_of(
        &self,
        stores: &[(hatchling_vault::Store, &std::path::Path)],
    ) -> Result<hatchling_vault::StoreKeys, hatchling_vault::Error> {
        self.key.keys_of(stores)
    }
}

/// From the look at the pause to the record written, no pause begins or is
/// lifted, and while the record is read and written nothing else writes one,
/// the clock's claim of a run included. Another test may be at either store
/// just then, so it's looked at often: each time has to say so.
#[test]
fn nobody_pauses_or_claims_a_run_in_the_middle_of_a_change() {
    let kept = Kept::new("alone");
    for turn in 0..40 {
        let was = plan(&kept.stored());
        let mut to = was.clone();
        to.task = format!("words {turn}");
        let key = Looking {
            key: &kept.key,
            waits: std::sync::Mutex::default(),
        };
        assert_eq!(
            change_schedule(&kept.config, &key, "sch-1", &was, &to, at(NOW)),
            DONE
        );
        let waits = key
            .waits
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(waits.len() >= 2, "the pause's look and the change's own");
        assert!(waits.iter().all(|(pause, _)| *pause), "turn {turn}");
        assert!(waits.last().is_some_and(|(_, claim)| *claim), "turn {turn}");
    }
}

/// One schedule before and after, under one id: what starts on its runs
/// still does, and only what it may send to moved with its place.
#[test]
fn a_changed_schedule_is_the_same_one() {
    let kept = Kept::new("same");
    kept.put(|it| it.keeps_running = true);
    let hook = Hook {
        id: String::from("hk-1"),
        source: HookSource::ScheduleRunFinished {
            schedule_id: String::from("sch-1"),
        },
        task: String::from("tell me"),
        grants: Vec::new(),
        channel: String::from("local"),
        held: false,
    };
    assert!(kept.store().insert_hook(&hook).unwrap());
    let before = kept.stored();
    let all = |to: &mut SchedulePlan| {
        words(to);
        time(to);
        place(to);
    };
    assert_eq!(kept.edit(NOW, all), DONE);
    let mut expected = before;
    expected.when = cron("30 * * * *");
    expected.task = String::from("second words");
    expected.channel = String::from("signal");
    expected.grants = vec![send("signal")];
    expected.next_due = 1_790_001_000;
    expected.ledger.revision += 1;
    assert_eq!(kept.store().load().unwrap(), [expected]);
    assert_eq!(kept.store().hooks().unwrap(), [hook]);
}

/// Its permissions as they're stored, before its place changes and once it's
/// changed back: the same bytes, for one that could send to its own place
/// alone and for one that could send to both.
#[test]
fn a_place_changed_there_and_back_leaves_the_same_permissions_stored() {
    let kept = Kept::new("back");
    let goals = |action: &str| ScheduleGrant::Goals {
        action: action.to_owned(),
    };
    for (grants, there) in [
        (
            vec![goals("query-goals"), send("local"), goals("gone-since")],
            vec![goals("query-goals"), send("signal"), goals("gone-since")],
        ),
        (
            vec![send("signal"), goals("query-goals"), send("local")],
            vec![send("signal"), goals("query-goals"), send("local")],
        ),
    ] {
        kept.put(|it| it.grants = grants);
        let stored = || serde_json::to_vec(&kept.stored().grants).unwrap();
        let before = stored();
        assert_eq!(kept.edit(NOW, place), DONE);
        assert_eq!(stored(), serde_json::to_vec(&there).unwrap());
        let back = |to: &mut SchedulePlan| to.channel = String::from("local");
        assert_eq!(kept.edit(NOW, back), DONE);
        assert_eq!(stored(), before);
    }
}

/// One asked for in a side chat (WO-078) is still that chat's once the owner
/// changed it, and says which it was when the chat goes, before or after.
#[test]
fn a_changed_schedule_is_still_of_the_chat_it_was_asked_in() {
    let kept = Kept::new("side");
    kept.store().keep_asked_in("sch-1", "chat-1").unwrap();
    let asked = || {
        let asked = kept.stored().asked_in.unwrap();
        (asked.chat_id, asked.deleted)
    };
    let in_chat = |id: &str, title: Option<&str>| (id.to_owned(), title.map(str::to_owned));
    assert_eq!(kept.edit(NOW, words), DONE);
    assert_eq!(asked(), in_chat("chat-1", None));
    let ids = ("chat-1", String::from("chat-2"));
    let shared = hatchling_core::ui::ChatMemory::Shared;
    kept.store()
        .chat_deleted(ids, "Taxes", (shared, false), &[])
        .unwrap();
    assert_eq!(kept.edit(NOW, time), DONE);
    assert_eq!(asked(), in_chat("chat-2", Some("Taxes")));
}

/// A follow-up that a run asked for before the place changed is a record of
/// its own: a change of the schedule writes nothing in it, so it still goes
/// where the schedule went then, with the permissions it was given.
#[test]
fn a_follow_up_asked_for_before_keeps_the_place_it_was_asked_with() {
    let kept = Kept::new("follow-up");
    let run = format!("run-change-follow-up-{}", std::process::id());
    let scope = crate::config::FollowupScope {
        root: kept.config.scheduler.root.clone(),
        run: run.clone(),
        grants: vec![send("local")],
        channel: String::from("local"),
        depth: 0,
        ask: String::new(),
    };
    let asked = crate::schedule_ops::request_followup(
        (&scope, None),
        &kept.key,
        "look again",
        60,
        &[send("local")],
        at(NOW),
    );
    crate::schedule_ops::release_followup(&run);
    assert!(matches!(asked, ScheduleResult::Created { .. }));
    let read = |own: bool| {
        let all = kept.store().load().unwrap();
        let mut of = all.into_iter().filter(|one| (one.id == "sch-1") == own);
        of.next().unwrap()
    };
    let (was, before) = (plan(&read(true)), read(false));
    let mut to = was.clone();
    place(&mut to);
    words(&mut to);
    assert_eq!(kept.change(&was, &to, NOW + 1), DONE);
    let changed = read(true);
    assert_eq!(changed.channel, "signal");
    assert_eq!(changed.grants, vec![send("signal")]);
    let after = read(false);
    assert_eq!(after, before);
    assert_eq!(after.channel, "local");
    assert_eq!(after.grants, vec![send("local")]);
}

/// Two devices change it from one reading: the first stands. The same
/// change asked for again is done already, and isn't written again.
#[test]
fn a_change_asked_twice_is_written_once_and_a_second_one_is_stale() {
    let kept = Kept::new("twice");
    let was = plan(&kept.stored());
    let (mut first, mut second) = (was.clone(), was.clone());
    words(&mut first);
    time(&mut second);
    assert_eq!(kept.change(&was, &first, NOW), DONE);
    let written = kept.bytes();
    assert_eq!(kept.change(&was, &first, NOW), DONE);
    assert_eq!(kept.change(&was, &second, NOW), ScheduleChange::Stale);
    assert_eq!(kept.bytes(), written);
    assert_eq!(kept.stored().task, "second words");
}

/// Each refusal leaves the record as it was, to the byte.
#[test]
fn a_refused_change_writes_nothing() {
    let kept = Kept::new("refused");
    let fire = |state: OccurrenceState| {
        Some(Occurrence {
            due: HOUR - 3600,
            missed: false,
            state,
        })
    };
    let answer = OccurrenceState::Finished {
        outcome: Outcome::Output {
            text: String::from("an answer"),
            run: None,
        },
    };
    for (state, word) in [
        (OccurrenceState::Running, ScheduleChange::Running),
        (answer, ScheduleChange::AnswerWaits),
        (
            OccurrenceState::Unknown { started: true },
            ScheduleChange::Held,
        ),
    ] {
        kept.put(|it| it.ledger.occurrence = fire(state));
        let before = kept.bytes();
        for edit in [words, time, place] {
            assert_eq!(kept.edit(NOW, edit), word);
        }
        assert_eq!(kept.bytes(), before, "{word:?}");
    }
    kept.put(|it| it.ledger.occurrence = None);
    let before = kept.bytes();
    for channel in ["telegram", "feed", "ideas"] {
        assert_eq!(
            kept.edit(NOW, |to| to.channel = channel.to_owned()),
            ScheduleChange::Refused {
                reason: ScheduleRefusal::ChannelNotGranted
            },
            "{channel}"
        );
    }
    let was = plan(&kept.stored());
    assert_eq!(
        change_schedule(&kept.config, &kept.key, "sch-2", &was, &was, at(NOW)),
        ScheduleChange::NotFound
    );
    assert_eq!(kept.bytes(), before);
    // One on a page of the owner's is the page's to change.
    for page in PAGES {
        kept.put(|it| it.channel = page.to_owned());
        let before = kept.bytes();
        assert_eq!(kept.edit(NOW, words), ScheduleChange::NotChangeable);
        assert_eq!(kept.bytes(), before, "{page}");
    }
    let mut off = owner_config(None);
    off.scheduler = crate::SchedulerConfig::disabled();
    assert_eq!(
        change_schedule(&off, &kept.key, "sch-1", &was, &was, at(NOW)),
        ScheduleChange::Off
    );
}

/// A stop at any step of the write leaves the old schedule or the new one,
/// whole: the one that's there loads, alone.
#[test]
fn a_change_that_fails_leaves_the_old_or_the_new_one_whole() {
    use hatchling_vault::fault::{Step, fail_next};
    let kept = Kept::new("fault");
    let old = kept.stored();
    let bytes = kept.bytes();
    for step in [Step::TempWrite, Step::TempSync, Step::Rename] {
        fail_next(step);
        assert_eq!(kept.edit(NOW, words), ScheduleChange::Failed);
        assert_eq!(kept.bytes(), bytes, "{step:?}");
        assert_eq!(kept.store().load().unwrap(), std::slice::from_ref(&old));
    }
    // The new one is in place, though it isn't sure to be on the disk: the
    // answer is that it failed, and asked again it's done.
    let was = plan(&old);
    let mut to = was.clone();
    words(&mut to);
    fail_next(Step::DirSync);
    assert_eq!(kept.change(&was, &to, NOW), ScheduleChange::Failed);
    assert_eq!(kept.stored().task, "second words");
    assert_eq!(kept.store().load().unwrap().len(), 1);
    assert_eq!(kept.change(&was, &to, NOW), DONE);
}

/// What was asked of each run started: the words, and where it answers.
#[derive(Default)]
struct Asked(std::cell::RefCell<Vec<(String, String)>>);

/// A run that has ended.
struct Over;

impl Run for Over {
    fn poll(&mut self) -> Option<Result<String, String>> {
        Some(Err(String::from("not in this test")))
    }
}

impl Launcher for Asked {
    type Run = Over;
    fn launch(&self, request: RunRequest) -> Result<Over, String> {
        self.0.borrow_mut().push((request.task, request.channel));
        Ok(Over)
    }
}

/// The words of each run started by a tick at `second`, and where it answers.
fn tick(kept: &Kept, dispatcher: &mut Dispatcher<Over>, second: i64) -> Vec<(String, String)> {
    let asked = Asked::default();
    let _ = dispatch_once(
        dispatcher,
        &kept.config,
        &kept.key,
        None,
        &asked,
        at(second),
    )
    .unwrap();
    asked.0.into_inner()
}

/// A run that was due when the time changed happens once, with the new
/// words and answering at the new place, and the new times follow. A tick
/// that read the schedule before the change can't start the old words.
#[test]
fn a_due_run_happens_once_with_the_new_words_then_at_the_new_times() {
    let kept = Kept::new("due");
    let read = kept.stored();
    let all = |to: &mut SchedulePlan| {
        words(to);
        time(to);
        place(to);
    };
    let new = [(String::from("second words"), String::from("signal"))];
    assert_eq!(
        kept.edit(HOUR + 5, all),
        ScheduleChange::Changed { owed: true }
    );
    assert_eq!(
        kept.store()
            .claim_due(
                "sch-1",
                read.ledger.revision,
                read.next_due,
                Some(HOUR + 3600),
                false
            )
            .unwrap(),
        hatchling_scheduler::Claim::NotDue,
        "a tick that read the old one"
    );
    let mut dispatcher = Dispatcher::default();
    assert_eq!(tick(&kept, &mut dispatcher, HOUR + 10), new);
    for quiet in [HOUR + 20, HOUR + 1799] {
        assert_eq!(tick(&kept, &mut dispatcher, quiet), []);
    }
    assert_eq!(kept.stored().next_due, HOUR + 1800);
    assert_eq!(tick(&kept, &mut dispatcher, HOUR + 1800), new);
}

/// Paused with a run due, a new time is refused and nothing changes, while
/// new words or a new place are taken, start nothing, and leave that run
/// due: resumed, it's counted by the times it was missed at.
#[test]
fn paused_with_a_run_due_only_its_time_waits_for_the_resume() {
    type Edit = fn(&mut SchedulePlan);
    let edits: [(&str, Edit); 3] = [("words", words), ("place", place), ("time", time)];
    for (name, edit) in edits {
        let kept = Kept::new(&format!("paused-{name}"));
        let scheduler = &kept.config.scheduler;
        pause(scheduler, &kept.key, at(NOW), PausedBy::Owner).unwrap();
        let before = kept.bytes();
        let answered = kept.edit(HOUR + 5, edit);
        if name == "time" {
            assert_eq!(answered, ScheduleChange::DueWhilePaused);
            assert_eq!(kept.bytes(), before);
        } else {
            assert_eq!(answered, DONE);
        }
        assert_eq!(kept.stored().next_due, HOUR, "still due");
        let mut dispatcher = Dispatcher::default();
        assert_eq!(tick(&kept, &mut dispatcher, HOUR + 10), []);
        // 15:00, 16:00 and 17:00 went by.
        let missed = resume(scheduler, &kept.key, at(HOUR + 7200 + 60)).unwrap();
        assert_eq!(
            missed
                .iter()
                .map(|one| (one.first, one.count))
                .collect::<Vec<_>>(),
            [(u64::try_from(HOUR).unwrap(), 3)],
            "{name}"
        );
        assert_eq!(kept.stored().next_due, HOUR + 3 * 3600);
        assert_eq!(
            tick(&kept, &mut dispatcher, HOUR + 7200 + 70),
            [],
            "none of them runs"
        );
    }
}

/// Paused past its one time, a schedule given another keeps its one run:
/// nothing starts now, nothing is missed, and it runs then. Left alone, the
/// resume would have ended it.
#[test]
fn paused_past_its_one_time_another_is_taken_and_kept_by_the_resume() {
    let single = |time: &str| ScheduleSpec::Once {
        at: format!("2026-09-21T{time}"),
        tz: String::from("UTC"),
    };
    let kept = Kept::new("paused-once");
    let scheduler = &kept.config.scheduler;
    kept.put(|it| it.when = single("15:00"));
    pause(scheduler, &kept.key, at(NOW), PausedBy::Owner).unwrap();
    assert_eq!(kept.edit(HOUR + 5, |to| to.when = single("18:00")), DONE);
    let mut dispatcher = Dispatcher::default();
    assert_eq!(tick(&kept, &mut dispatcher, HOUR + 10), []);
    assert_eq!(resume(scheduler, &kept.key, at(HOUR + 60)).unwrap(), []);
    assert_eq!(kept.stored().next_due, HOUR + 3 * 3600);
    assert_eq!(tick(&kept, &mut dispatcher, HOUR + 70), []);
    assert_eq!(tick(&kept, &mut dispatcher, HOUR + 3 * 3600).len(), 1);
}

/// How long a change is given to go on past a lock it should wait for: many
/// times what one takes, and short, as it's waited out each time.
const PAST: std::time::Duration = std::time::Duration::from_millis(60);

/// A change waits while a pause begins or is lifted, and goes on once it
/// has: a run that's due is never settled by both.
#[test]
fn a_change_waits_for_the_pause() {
    let kept = Kept::new("waits-pause");
    let (done, answered) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        crate::pause_ops::while_it_holds(&kept.config.scheduler, &kept.key, |_| {
            threads.spawn(|| done.send(kept.edit(NOW, words)).unwrap());
            assert!(answered.recv_timeout(PAST).is_err(), "it went on");
        });
        assert_eq!(answered.recv().unwrap(), DONE);
    });
}

/// A change waits for whatever else writes a schedule, as the clock does
/// when it claims a run, and is decided from what that left.
#[test]
fn a_change_waits_for_the_store_and_reads_what_it_was_left() {
    let kept = Kept::new("waits-store");
    let mut theirs = kept.stored();
    let was = plan(&theirs);
    let mut to = was.clone();
    words(&mut to);
    let (done, answered) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        let serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        threads.spawn(|| done.send(kept.change(&was, &to, NOW)).unwrap());
        assert!(answered.recv_timeout(PAST).is_err(), "it went on");
        theirs.task = String::from("their words");
        write_json(
            &kept.store().vault().unwrap(),
            &entry_name("sch-1"),
            &theirs,
        )
        .unwrap();
        drop(serial);
        assert_eq!(answered.recv().unwrap(), ScheduleChange::Stale);
    });
    assert_eq!(kept.stored().task, "their words");
}

/// Paused with none due, a new time is taken, and what's missed after it is
/// counted by the new times: no run by both.
#[test]
fn paused_with_none_due_a_new_time_is_counted_from_the_change() {
    let kept = Kept::new("paused-none");
    let scheduler = &kept.config.scheduler;
    pause(scheduler, &kept.key, at(NOW), PausedBy::Owner).unwrap();
    assert_eq!(kept.edit(NOW + 60, time), DONE);
    assert_eq!(kept.stored().next_due, 1_790_001_000, "14:30");
    // 14:30 and 15:30 went by, and 15:00, an old time, is no more.
    let missed = resume(scheduler, &kept.key, at(HOUR + 1860)).unwrap();
    assert_eq!(missed.first().map(|one| one.count), Some(2));
    assert_eq!(kept.stored().next_due, HOUR + 5400, "16:30");
}

/// The pause for the owner's being away doesn't hold back a schedule they
/// marked to keep running, so its time changes with a run due.
#[test]
fn away_a_schedule_that_keeps_running_takes_a_new_time() {
    let kept = Kept::new("away");
    pause(&kept.config.scheduler, &kept.key, at(NOW), PausedBy::Away).unwrap();
    assert_eq!(
        kept.edit(HOUR + 5, time),
        ScheduleChange::DueWhilePaused,
        "not marked"
    );
    kept.put(|it| it.keeps_running = true);
    assert_eq!(
        kept.edit(HOUR + 5, time),
        ScheduleChange::Changed { owed: true }
    );
}

/// The log says which schedule changed and which of the three, never the
/// words, the old or the new, taken, refused or failed.
#[test]
fn the_log_never_holds_the_words() {
    use hatchling_vault::fault::{Step, fail_next};
    let kept = Kept::new("log");
    let logged = crate::test_log::captured(|| {
        assert_eq!(kept.edit(NOW, words), DONE);
    });
    assert!(
        logged.contains("sch-1")
            && logged.contains("words=true")
            && logged.contains("time=false")
            && logged.contains("place=false"),
        "{logged}"
    );
    let mut refused = crate::test_log::captured(|| {
        fail_next(Step::TempWrite);
        assert_eq!(
            kept.edit(NOW, |to| to.task = String::from("third words")),
            ScheduleChange::Failed
        );
    });
    assert!(refused.contains("sch-1"), "{refused}");
    refused.push_str(&crate::test_log::captured(|| {
        assert!(matches!(
            kept.edit(NOW, |to| {
                to.task = String::from("fourth words");
                to.channel = String::from("telegram");
            }),
            ScheduleChange::Refused { .. }
        ));
    }));
    for said in ["first words", "second words", "third words", "fourth words"] {
        assert!(
            !logged.contains(said) && !refused.contains(said),
            "{said}: {logged}{refused}"
        );
    }
}
