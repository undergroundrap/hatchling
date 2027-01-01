//! Where a schedule's run got to, with the broker's real stores, and at the
//! end its real dispatcher, launcher and output gate.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use hatchling_core::messages::{ScheduleGrant, ScheduleOp, ScheduleResult};
use hatchling_core::ui::{ScheduleChange, SchedulePlan};
use hatchling_scheduler::{AskedIn, Creator, SentTo};
use hatchling_vault::MasterKey;

use super::*;
use crate::said_finds::Finds;
use crate::schedule_ops::{change_schedule, handle_schedule_op};

/// What a run that ran out answered.
const SAID: &str = "Done: pages 1 to 12. Left: pages 13 to 40.";

/// Eight days, in milliseconds.
const EIGHT_DAYS: i64 = 8 * 24 * 60 * 60 * 1000;

/// A broker with schedules, and the notes it keeps of them.
struct World {
    config: Config,
    key: MasterKey,
    dir: crate::api_auth::tests::Scratch,
}

fn send(channel: &str) -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    }
}

fn each_hour() -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: String::from("0 * * * *"),
        tz: String::from("UTC"),
    }
}

impl World {
    fn new(name: &str) -> Self {
        let dir = crate::api_auth::tests::scratch(&format!("run-note-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = dir.0.join("vault");
        config.channels = vec![String::from("local"), String::from("signal")];
        config.scheduler = SchedulerConfig {
            root: dir.0.join("schedules"),
            notes: dir.0.join("schedules.notes"),
            model_endpoint: Some(String::from("http://localhost:11434/v1")),
            model_name: Some(String::from("model-a")),
            ..SchedulerConfig::disabled()
        };
        Self {
            config,
            key: MasterKey::generate().unwrap(),
            dir,
        }
    }

    /// One with the owner's schedule `sch-1`, each hour.
    fn hourly(name: &str) -> Self {
        let world = Self::new(name);
        world.schedule("sch-1", |_| {});
        world
    }

    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, &self.key)
    }

    /// Keeps the owner's schedule `id`, as `edit` makes it.
    fn schedule(&self, id: &str, edit: impl FnOnce(&mut Schedule)) {
        let mut schedule = hatchling_scheduler::validate(
            id.to_owned(),
            each_hour(),
            String::from("read the pages"),
            vec![send("local")],
            String::from("local"),
            &BTreeSet::from([send("local")]),
            Timestamp::now(),
        )
        .unwrap();
        schedule.task_shown = true;
        edit(&mut schedule);
        assert!(self.store().insert(&schedule).unwrap());
    }

    /// A run of `id` that begins now.
    fn begins(&self, id: &str) -> Option<Begun> {
        // Later than what was cleared just before, by the clock.
        std::thread::sleep(Duration::from_millis(3));
        begins(&self.config, &self.key, &self.asks(id))
    }

    /// What the dispatcher asks the launcher to run for `id`, as it is now.
    fn asks(&self, id: &str) -> RunRequest {
        let all = self.store().load().unwrap();
        let now = all.into_iter().find(|one| one.id == id);
        let (task, channel) = now.map(|one| (one.task, one.channel)).unwrap_or_default();
        RunRequest {
            schedule_id: id.to_owned(),
            task,
            channel,
            ..crate::run_launcher::tests::request(vec![send("local")])
        }
    }

    /// `begun` ends with `result`, as `ending` says, and the gate judged it if
    /// `passed` says how.
    fn ends(
        &self,
        begun: Begun,
        result: Result<&str, &str>,
        ending: Option<Ending>,
        passed: Option<bool>,
    ) {
        static RUNS: AtomicU32 = AtomicU32::new(0);
        let run = format!("run-note-{}", RUNS.fetch_add(1, Ordering::Relaxed));
        let result = result.map(str::to_owned).map_err(str::to_owned);
        let report = parked(&begun.schedule);
        begun.ended(&run, self.model(), &result, ending);
        if let (Ok(text), Some(passed)) = (&result, passed) {
            judged(Some(&run), text, passed);
        }
        self.settles(Some(&report));
    }

    /// Whether what a run said still waits for its note.
    fn waits(&self) -> bool {
        let ended = ENDED.lock().unwrap_or_else(PoisonError::into_inner);
        ended
            .iter()
            .any(|one| one.root == self.config.scheduler.notes)
    }

    /// The notes follow, with the dispatcher's `report`.
    fn settles(&self, report: Option<&TickReport>) {
        settle(&self.config, &self.key, report);
    }

    /// The model its runs are given.
    fn model(&self) -> Option<(&str, &str)> {
        let server = &self.config.scheduler;
        let (endpoint, name) = (&server.model_endpoint, &server.model_name);
        endpoint.as_deref().zip(name.as_deref())
    }

    /// A whole run of `id` that answers `text` as its steps ran out.
    fn runs_out(&self, id: &str, text: &str) {
        let begun = self.begins(id).unwrap();
        self.ends(begun, Ok(text), Some(out_of_steps()), Some(true));
    }

    /// A whole run of `id` that's killed at the clock.
    fn is_killed(&self, id: &str) {
        let begun = self.begins(id).unwrap();
        self.ends(begun, Err("too long"), Some(Ending::TimedOut), None);
    }

    /// What the owner is shown: each note's schedule and text.
    fn shown(&self) -> Vec<(String, String)> {
        let notes = self.listed().unwrap();
        notes
            .into_iter()
            .map(|note| (note.schedule_id, note.text))
            .collect()
    }

    /// The first page of the notes: none when they can't be read.
    fn listed(&self) -> Option<Vec<ScheduleNote>> {
        let UiActionResult::ScheduleNotes {
            notes,
            next,
            unread,
        } = list(&self.config, &self.key, None)
        else {
            unreachable!("another answer");
        };
        assert_eq!(next, None);
        (!unread).then_some(notes)
    }

    fn vault(&self) -> SealedVault<'_> {
        SealedVault::open_in(&self.config.scheduler.notes, &self.key, Store::NOTES).unwrap()
    }

    /// All the store keeps, as it's on the disk.
    fn kept(&self) -> Kept {
        let bytes = sealed_blobs::read(&self.vault(), &key()).unwrap().unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// Writes what the store keeps as `edit` makes it.
    fn put(&self, edit: impl FnOnce(&mut Kept)) {
        let mut kept = self.kept();
        edit(&mut kept);
        let bytes = serde_json::to_vec(&kept).unwrap();
        sealed_blobs::write(&self.vault(), &key(), &bytes).unwrap();
    }

    /// Each note is from `ms` earlier.
    fn age(&self, ms: i64) {
        self.put(|kept| {
            for note in &mut kept.notes {
                note.first -= ms;
                note.at -= ms;
            }
        });
    }

    fn clears(&self, id: &str) -> bool {
        let schedule_id = id.to_owned();
        let said = clear(&self.config, &self.key, id);
        said == UiActionResult::ScheduleNoteCleared { schedule_id }
    }

    /// Each file of the store, with what's in it.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let listed = std::fs::read_dir(&self.config.scheduler.notes).unwrap();
        let mut files: Vec<_> = listed
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| (path.clone(), std::fs::read(path).unwrap()))
            .collect();
        files.sort_unstable();
        files
    }
}

/// A broker whose schedule `sch-1` has a note, for its owner's app to show.
pub(crate) fn with_a_note(name: &str) -> (Config, MasterKey, crate::api_auth::tests::Scratch) {
    let world = World::hourly(name);
    world.runs_out("sch-1", SAID);
    (world.config, world.key, world.dir)
}

/// What the dispatcher says of a schedule whose answer it's done with.
fn parked(id: &str) -> TickReport {
    TickReport {
        parked: vec![id.to_owned()],
        ..TickReport::default()
    }
}

/// How a run ends that answered as its steps ran out.
fn out_of_steps() -> Ending {
    Ending::Exited(i32::from(status::ANSWERED_OUT_OF_STEPS))
}

/// `SAID`, as the note of `id`.
fn said(id: &str) -> Vec<(String, String)> {
    vec![(id.to_owned(), String::from(SAID))]
}

#[test]
fn a_note_is_kept_seven_days_and_a_page_of_them_is_32_kib() {
    assert_eq!(MAX_AGE_MS, 604_800_000);
    assert_eq!(PAGE_BYTES, 32_768);
}

/// A run that answered as its steps, its time, its tokens or its room ran out
/// leaves a note: the answer, and when it ended.
#[test]
fn a_run_that_a_limit_stopped_leaves_a_note() {
    for code in [
        status::ANSWERED_OUT_OF_STEPS,
        status::ANSWERED_OUT_OF_ROOM,
        status::ANSWERED_OUT_OF_TIME,
        status::ANSWERED_OUT_OF_TOKENS,
    ] {
        let world = World::hourly("limit");
        let before = Timestamp::now().as_second();
        let begun = world.begins("sch-1").unwrap();
        let ending = Some(Ending::Exited(i32::from(code)));
        world.ends(begun, Ok(SAID), ending, Some(true));
        let notes = world.listed().unwrap();
        let [note] = notes.as_slice() else {
            unreachable!("{notes:?}");
        };
        assert_eq!(note.schedule_id, "sch-1", "{code}");
        assert_eq!(note.text, SAID, "{code}");
        assert!(!note.cut, "{code}");
        assert!((before..=Timestamp::now().as_second()).contains(&note.at));
        assert_eq!(world.kept().notes.first().unwrap().runs, 1);
    }
}

/// No other end leaves one. One that was there goes with an answer that no
/// limit stopped, and for a secret; what ended with no answer leaves it, one
/// run older; and what's put back was no run.
#[test]
fn no_other_end_leaves_a_note() {
    let repeating = Some(Ending::Exited(i32::from(status::ANSWERED_REPEATING)));
    let used_up = Ending::CallsUsedUp { until: 1 };
    for (result, ending, stays) in [
        (Ok("All done."), None, None),
        (Ok("Nothing new."), repeating, None),
        (Err("x"), Some(Ending::Stopped(SentTo::Page)), None),
        (Err("x"), Some(Ending::OwnerStopped), Some(2)),
        (Err("x"), Some(Ending::Paused), Some(2)),
        (Err("x"), Some(Ending::TimedOut), Some(2)),
        (Err("x"), Some(Ending::OutOfMemory), Some(2)),
        (Err("x"), Some(Ending::Exited(1)), Some(2)),
        // It said nothing as its steps ran out: an empty answer is none.
        (Ok(""), Some(out_of_steps()), Some(2)),
        (Ok(" \n"), Some(out_of_steps()), Some(2)),
        (Err("x"), None, Some(2)),
        (Err("x"), Some(Ending::KeyRefused { acted: true }), Some(2)),
        (Err("x"), Some(Ending::KeyRefused { acted: false }), Some(1)),
        (Err("x"), Some(used_up), Some(1)),
    ] {
        let world = World::hourly("ends");
        let ends = || {
            let begun = world.begins("sch-1").unwrap();
            world.ends(begun, result, ending, Some(true));
        };
        ends();
        assert!(world.shown().is_empty(), "{ending:?} leaves a note");
        world.runs_out("sch-1", SAID);
        ends();
        let runs = world.kept().notes.first().map(|note| note.runs);
        assert_eq!(runs, stays, "{ending:?}");
        let shown = if stays.is_some() {
            said("sch-1")
        } else {
            Vec::new()
        };
        assert_eq!(world.shown(), shown, "{ending:?}");
    }
}

/// Only an answer the output gate let through as it's written is kept. One it
/// took out takes the note before it along; one nobody could be shown leaves
/// that, one run older; and so is one that was judged as something else.
#[test]
fn only_what_the_gate_let_through_is_kept() {
    for (passed, left) in [(Some(false), None), (None, Some(2)), (Some(true), Some(2))] {
        let world = World::hourly("gate");
        world.runs_out("sch-1", SAID);
        let begun = world.begins("sch-1").unwrap();
        world.ends(begun, Ok("The code is 7."), Some(out_of_steps()), passed);
        let runs = world.kept().notes.first().map(|note| note.runs);
        assert_eq!(runs, left, "{passed:?}");
        let text = world.shown().pop().map(|(_, text)| text);
        let expected = match passed {
            Some(true) => Some("The code is 7."),
            Some(false) => None,
            None => Some(SAID),
        };
        assert_eq!(text.as_deref(), expected, "{passed:?}");
    }
    // Judged twice: shown both times, not shown once, or once as other words.
    for (judgements, is_kept) in [
        ([(SAID, true), (SAID, true)], true),
        ([(SAID, true), (SAID, false)], false),
        ([(SAID, false), (SAID, true)], false),
        ([(SAID, true), ("Hi.", true)], false),
    ] {
        let world = World::hourly("gate-twice");
        let begun = world.begins("sch-1").unwrap();
        let run = format!("twice-{}", judgements.len());
        let answer = Ok(String::from(SAID));
        begun.ended(&run, world.model(), &answer, Some(out_of_steps()));
        for (text, passed) in judgements {
            judged(Some(&run), text, passed);
            judged(None, text, passed);
        }
        world.settles(Some(&parked("sch-1")));
        assert_eq!(!world.shown().is_empty(), is_kept, "{judgements:?}");
    }
}

/// A schedule that runs once, that its owner can't change, that runs a script,
/// or that was asked for in a side chat keeps none; nor does what isn't a
/// schedule's own run.
#[test]
fn only_a_repeating_schedule_the_owner_may_change_keeps_one() {
    let world = World::new("which");
    let once = ScheduleSpec::Once {
        at: String::from("2031-09-21T12:01"),
        tz: String::from("UTC"),
    };
    world.schedule("sch-yes", |_| {});
    world.schedule("sch-once", |it| it.when = once);
    world.schedule("sch-agents", |it| it.creator = Creator::Agent);
    world.schedule("sch-hidden", |it| it.task_shown = false);
    world.schedule("sch-script", |it| {
        it.script = Some(hatchling_scheduler::ScheduledScript {
            name: String::from("Rain"),
            path: String::from("/room/rain.py"),
            sha256: "0".repeat(64),
            bytes: 9,
            limit_secs: 60,
            failures: 0,
            last: None,
            approved_at: 0,
            restored: false,
            file_told: None,
        });
    });
    world.schedule("sch-space", |it| it.space = Some(String::from("s")));
    world.schedule("sch-feed", |it| {
        it.channel = String::from(crate::feed_page::FEED_PAGE);
    });
    world.schedule("sch-side", |it| {
        it.asked_in = Some(AskedIn {
            chat_id: String::from("chat-1"),
            deleted: None,
            back: None,
            apart: None,
        });
    });
    for id in [
        "sch-once",
        "sch-agents",
        "sch-hidden",
        "sch-script",
        "sch-space",
        "sch-feed",
        "sch-side",
        "none",
    ] {
        assert!(world.begins(id).is_none(), "{id}");
    }
    assert!(world.begins("sch-yes").is_some());
    let own = || world.asks("sch-yes");
    let others = [
        RunRequest {
            chat: true,
            ..own()
        },
        RunRequest {
            side: Some(String::from("chat-1")),
            ..own()
        },
        RunRequest {
            space: Some(String::from("s")),
            ..own()
        },
    ];
    for request in others {
        assert!(begins(&world.config, &world.key, &request).is_none());
    }
    // One that stopped being such a schedule while its run went on.
    let begun = world.begins("sch-yes").unwrap();
    world.put_schedule("sch-yes", |it| it.creator = Creator::Agent);
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert!(world.shown().is_empty());
}

impl World {
    /// Writes the schedule `id` as `edit` makes it, past all that looks after
    /// its note.
    fn put_schedule(&self, id: &str, edit: impl FnOnce(&mut Schedule)) {
        let all = self.store().load().unwrap();
        let mut schedule = all.into_iter().find(|one| one.id == id).unwrap();
        edit(&mut schedule);
        assert!(self.store().remove(id).unwrap());
        assert!(self.store().insert(&schedule).unwrap());
    }

    /// The owner changes `sch-1`, as their app does.
    fn change(&self, edit: impl FnOnce(&mut SchedulePlan)) {
        let now = self.store().load().unwrap().pop().unwrap();
        let was = SchedulePlan {
            when: now.when.clone(),
            task: now.task.clone(),
            channel: now.channel,
        };
        let mut to = was.clone();
        edit(&mut to);
        let at = Timestamp::now();
        let done = change_schedule(&self.config, &self.key, "sch-1", &was, &to, at);
        assert_eq!(done, ScheduleChange::Changed { owed: false });
    }
}

/// A longer answer keeps its beginning, where what's done and what's left
/// stands: 4 KiB at most, cut at a space, and it says so.
#[test]
fn a_long_answer_keeps_its_beginning_and_says_it_was_cut() {
    let world = World::hourly("long");
    for (rest, at_a_space) in [("word ".repeat(2000), true), ("é".repeat(3000), false)] {
        world.runs_out("sch-1", &format!("  {SAID} {rest}"));
        let note = world.listed().unwrap().pop().unwrap();
        assert!(note.cut);
        assert!(note.text.starts_with(SAID), "what's left is gone");
        assert!(note.text.len() <= MAX_BYTES);
        assert!(note.text.len() > MAX_BYTES - 8, "{}", note.text.len());
        assert_eq!(note.text.ends_with(" word"), at_a_space);
    }
    let whole = "x".repeat(MAX_BYTES);
    world.runs_out("sch-1", &whole);
    let note = world.listed().unwrap().pop().unwrap();
    assert!(!note.cut && note.text == whole, "one that fits is cut");
}

/// An edit of what it does, when or where drops the note, and a run that began
/// before leaves none. One that says the same changes nothing. Written past
/// what looks after it, a note of what the schedule was isn't shown either.
#[test]
fn an_edit_drops_the_note() {
    let edits: [fn(&mut SchedulePlan); 3] = [
        |plan| plan.task = String::from("read other pages"),
        |plan| {
            plan.when = ScheduleSpec::Cron {
                expr: String::from("30 * * * *"),
                tz: String::from("UTC"),
            };
        },
        |plan| plan.channel = String::from("signal"),
    ];
    for (number, edit) in edits.into_iter().enumerate() {
        let world = World::hourly(&format!("edit-{number}"));
        world.runs_out("sch-1", SAID);
        world.change(|_| {});
        assert_eq!(world.shown(), said("sch-1"), "{number}: nothing changed");
        let begun = world.begins("sch-1").unwrap();
        world.change(edit);
        assert!(world.kept().notes.is_empty(), "{number}: it's still kept");
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert!(world.shown().is_empty(), "{number}: of what it was");
        world.runs_out("sch-1", "Done: page 1.");
        assert_eq!(world.shown().len(), 1, "{number}: of what it is");
    }
    let edits: [fn(&mut Schedule); 3] = [
        |it| it.task = String::from("something else"),
        |it| it.channel = String::from("signal"),
        |it| {
            it.when = ScheduleSpec::Cron {
                expr: String::from("30 * * * *"),
                tz: String::from("UTC"),
            };
        },
    ];
    for (number, edit) in edits.into_iter().enumerate() {
        let world = World::hourly(&format!("edit-unseen-{number}"));
        world.runs_out("sch-1", SAID);
        let begun = world.begins("sch-1").unwrap();
        world.put_schedule("sch-1", edit);
        assert!(world.shown().is_empty(), "{number}: of another one");
        assert!(world.kept().notes.is_empty(), "{number}: it's only hidden");
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert!(world.kept().notes.is_empty(), "{number}: of what it was");
    }
}

/// A removal drops the note for good, and a run that began before leaves none.
#[test]
fn a_removal_drops_the_note() {
    let world = World::hourly("removed");
    world.schedule("sch-2", |_| {});
    for id in ["sch-1", "sch-2"] {
        world.runs_out(id, SAID);
    }
    let begun = world.begins("sch-1").unwrap();
    let op = ScheduleOp::Cancel {
        id: String::from("sch-1"),
    };
    let now = Timestamp::now();
    let done = handle_schedule_op(&world.config, &world.key, &op, now, Creator::Owner);
    assert_eq!(done, ScheduleResult::Cancelled);
    let left = |world: &World| {
        world
            .kept()
            .notes
            .iter()
            .map(|note| note.schedule.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(left(&world), ["sch-2"]);
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert_eq!(left(&world), ["sch-2"]);
}

/// A note is of the model that wrote it: with another in use it isn't shown,
/// the next run's end drops it, and a run begun on the one before leaves none.
#[test]
fn another_model_drops_the_note() {
    let mut world = World::hourly("model");
    world.runs_out("sch-1", SAID);
    let begun = world.begins("sch-1").unwrap();
    let before = world.config.clone();
    world.config.scheduler.model_name = Some(String::from("model-b"));
    // Its first run on the other starts anew.
    world.runs_out("sch-1", "Done: page 1.");
    let note = world.kept().notes.pop().unwrap();
    assert_eq!((note.runs, note.text.as_str()), (1, "Done: page 1."));
    // It ends now, and it ran on the one before.
    let run = "on-the-one-before";
    let model = before
        .scheduler
        .model_endpoint
        .as_deref()
        .zip(before.scheduler.model_name.as_deref());
    begun.ended(run, model, &Ok(String::from(SAID)), Some(out_of_steps()));
    judged(Some(run), SAID, true);
    world.settles(Some(&parked("sch-1")));
    assert!(world.kept().notes.is_empty());
    // One of the model before is let go of by a look, too.
    world.runs_out("sch-1", SAID);
    assert_eq!(world.shown(), said("sch-1"));
    world.config = before;
    assert!(world.shown().is_empty());
    assert!(world.kept().notes.is_empty(), "it's only hidden");
}

/// A note is gone 7 days after the first of its runs in a row, however new it
/// is itself, and not only hidden. The next run begins anew.
#[test]
fn after_seven_days_the_note_is_gone() {
    let world = World::hourly("old");
    world.runs_out("sch-1", SAID);
    let hour = 60 * 60 * 1000;
    world.age(6 * 24 * hour);
    assert_eq!(world.shown(), said("sch-1"), "after six");
    world.runs_out("sch-1", SAID);
    assert_eq!(world.kept().notes.pop().unwrap().runs, 2);
    world.put(|kept| {
        for note in &mut kept.notes {
            note.first -= 25 * hour;
        }
    });
    assert!(world.shown().is_empty(), "an hour after seven");
    assert!(world.kept().notes.is_empty(), "it's only hidden");
    world.runs_out("sch-1", SAID);
    assert_eq!(world.kept().notes.pop().unwrap().runs, 1);
    // One from a time to come: the clock was set back.
    world.age(-EIGHT_DAYS);
    assert!(world.shown().is_empty());
}

/// Eight runs are a row, those that left nothing among them. The ninth begins
/// another with what it says itself, which is shown, and with its own time; one
/// that says nothing drops the note.
#[test]
fn the_ninth_run_in_a_row_begins_another() {
    for killed in [0, 3, 7] {
        for says_something in [true, false] {
            let case = format!("{killed}, {says_something}");
            let world = World::hourly("in-a-row");
            world.runs_out("sch-1", SAID);
            let first = world.kept().notes.pop().unwrap().first;
            for run in 2..=8 {
                if run > 8 - killed {
                    world.is_killed("sch-1");
                } else {
                    world.runs_out("sch-1", SAID);
                }
                assert_eq!(world.shown(), said("sch-1"), "{case}: after run {run}");
            }
            let eighth = world.kept().notes.pop().unwrap();
            assert_eq!((eighth.runs, eighth.first), (8, first), "{case}");
            if says_something {
                world.runs_out("sch-1", "Done: page 1.");
                let ninth = world.kept().notes.pop().unwrap();
                assert_eq!((ninth.runs, ninth.first), (1, ninth.at), "{case}");
                assert!(ninth.first > first, "{case}: the row before goes on");
                let text = world.shown().pop().map(|(_, text)| text);
                assert_eq!(text.as_deref(), Some("Done: page 1."), "{case}");
            } else {
                world.is_killed("sch-1");
                assert!(world.shown().is_empty(), "{case}");
            }
        }
    }
}

/// A clear drops that note and no other. A run that began before leaves none,
/// also after a restart, as the time is on the disk; the next does. With the
/// clock set back since, none is left until it's known to be later.
#[test]
fn a_clear_holds_for_a_run_that_began_before() {
    let world = World::hourly("clear");
    world.schedule("sch-2", |_| {});
    for id in ["sch-1", "sch-2"] {
        world.runs_out(id, SAID);
    }
    let begun = world.begins("sch-1").unwrap();
    assert!(world.clears("sch-1"));
    assert_eq!(world.shown(), said("sch-2"));
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert_eq!(world.shown(), said("sch-2"), "one begun before the clear");
    // The times on the disk say so by themselves, as the counts do.
    let ends_by_time = |mut begun: Begun| {
        begun.clears = clears(&world.config.scheduler.notes, "sch-1");
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    };
    let begun = world.begins("sch-1").unwrap();
    assert!(world.clears("sch-1"));
    ends_by_time(begun);
    assert_eq!(world.shown(), said("sch-2"), "by its time");
    world.runs_out("sch-1", SAID);
    assert_eq!(world.shown().len(), 2);
    let mut later = world.begins("sch-1").unwrap();
    later.at += 60_000;
    assert!(world.clears("sch-1"));
    ends_by_time(later);
    assert_eq!(world.shown(), said("sch-2"), "begun in a time to come");
    let begun = world.begins("sch-1").unwrap();
    assert_eq!(forget(&world.config, &world.key, |_| false), Ok(()));
    ends_by_time(begun);
    assert_eq!(world.shown(), said("sch-2"), "by the time of one of all");
    // A clear of none is one all the same.
    let begun = world.begins("sch-1").unwrap();
    assert!(world.clears("sch-1"));
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert_eq!(world.shown(), said("sch-2"));
}

/// A clear holds whatever the clock says: a run that began before it, by a
/// clock that was set back meanwhile, leaves none, be it of that schedule or of
/// all. Another schedule's note is kept.
#[test]
fn a_clear_holds_when_the_clock_is_set_back() {
    let world = World::hourly("clock");
    world.schedule("sch-2", |_| {});
    let forgets = || forget(&world.config, &world.key, |_| true);
    for all in [false, true] {
        let mut begun = world.begins("sch-1").unwrap();
        let other = world.begins("sch-2").unwrap();
        if all {
            assert_eq!(forgets(), Ok(()));
        } else {
            assert!(world.clears("sch-1"));
            world.ends(other, Ok(SAID), Some(out_of_steps()), Some(true));
            assert_eq!(world.shown(), said("sch-2"));
        }
        // The clock had said more as it began than at the clear.
        std::thread::sleep(Duration::from_millis(3));
        begun.at = now_ms();
        let before = world.shown();
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert_eq!(world.shown(), before, "{all}");
    }
    world.runs_out("sch-1", SAID);
    assert_eq!(world.shown(), said("sch-1"), "one begun after it");
}

/// A clear that can't be written holds too, also of all: the note is gone, the
/// owner is told, and a run begun before leaves none once there's room.
#[test]
fn a_clear_that_couldnt_be_written_holds() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let world = World::hourly("unwritten");
    for all in [false, true] {
        world.runs_out("sch-1", SAID);
        let begun = world.begins("sch-1").unwrap();
        fail_from(Step::TempWrite, 0, usize::MAX);
        let done = if all {
            forget(&world.config, &world.key, |_| true).is_ok()
        } else {
            world.clears("sch-1")
        };
        assert!(fail_no_more() && !done, "{all}: it's said to be done");
        assert!(world.shown().is_empty(), "{all}");
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert!(world.shown().is_empty(), "{all}: of a run begun before");
    }
}

/// Only a schedule that's there is cleared: nothing is kept of any other id, on
/// the disk or beside it.
#[test]
fn only_a_schedule_thats_there_is_cleared() {
    let world = World::hourly("which-clear");
    world.runs_out("sch-1", SAID);
    for id in ["sch-none", "", "sch-1 "] {
        let (files, schedule_id) = (world.files(), id.to_owned());
        let said = clear(&world.config, &world.key, id);
        assert_eq!(said, UiActionResult::ScheduleNoteNotCleared { schedule_id });
        assert_eq!(world.files(), files, "{id:?}");
        let counted = clears(&world.config.scheduler.notes, id);
        assert_eq!(counted, (0, 0), "{id:?}");
    }
    assert_eq!(world.shown(), said("sch-1"));
    assert!(world.clears("sch-1"));
    assert!(world.shown().is_empty());
}

/// A schedule that was changed after its run was taken up, and before that
/// began: what the run does isn't what the schedule is now, so it leaves no
/// note of it, and the one there was goes.
#[test]
fn a_run_of_what_the_schedule_was_leaves_no_note() {
    let edits: [fn(&mut RunRequest); 2] = [
        |asked| asked.task = String::from("read other pages"),
        |asked| asked.channel = String::from("signal"),
    ];
    for (number, edit) in edits.into_iter().enumerate() {
        let world = World::hourly("was");
        world.runs_out("sch-1", SAID);
        let mut asked = world.asks("sch-1");
        edit(&mut asked);
        let begun = begins(&world.config, &world.key, &asked).unwrap();
        world.ends(begun, Ok("Other."), Some(out_of_steps()), Some(true));
        assert!(world.shown().is_empty(), "{number}: {:?}", world.shown());
    }
}

/// An answer that's kept and not sent yet, as in a pause, or when the schedules
/// couldn't be read just then, leaves its note once it is, from when the run
/// ended. Till then the note before stays as it was.
#[test]
fn an_answer_that_waits_leaves_its_note_once_its_sent() {
    let world = World::hourly("waits");
    world.runs_out("sch-1", "Done: page 1.");
    let before = world.kept();
    let limit = || (Ok(String::from(SAID)), Some(out_of_steps()));
    let begun = world.begins("sch-1").unwrap();
    let (result, ending) = limit();
    begun.ended("waits-1", world.model(), &result, ending);
    let ended = now_ms();
    std::thread::sleep(Duration::from_millis(3));
    // Started in the look in which its answer before was sent.
    let started = TickReport {
        launched: vec![(String::from("sch-1"), false)],
        delivered: vec![String::from("sch-1")],
        ..TickReport::default()
    };
    let others = parked("sch-2");
    let over = TickReport {
        ended: vec![String::from("sch-1")],
        ..TickReport::default()
    };
    for report in [None, Some(&started), Some(&others), Some(&over)] {
        world.settles(report);
        assert_eq!(world.kept(), before, "{report:?}");
    }
    judged(Some("waits-1"), SAID, true);
    world.settles(Some(&TickReport::default()));
    let note = world.kept().notes.pop().unwrap();
    assert_eq!((note.text.as_str(), note.runs), (SAID, 2));
    assert!(note.at <= ended, "it's from when it was sent");
    // One that's never sent doesn't wait once its schedule ran again, nor once
    // that's removed.
    let begun = world.begins("sch-1").unwrap();
    begun.ended("waits-2", world.model(), &result, ending);
    world.settles(None);
    let killed = Err(String::from("killed"));
    let begun = world.begins("sch-1").unwrap();
    begun.ended("waits-3", world.model(), &killed, None);
    world.settles(None);
    assert!(!world.waits(), "it waits though its schedule ran again");
    assert_eq!(world.kept().notes.pop().unwrap().runs, 4);
    let begun = world.begins("sch-1").unwrap();
    begun.ended("waits-4", world.model(), &result, ending);
    schedule_changed(&world.config, &world.key, "sch-1");
    assert!(!world.waits(), "what was said is still in memory");
}

/// What a run said waits for its answer whatever another schedule's run does,
/// or a change of another: only its own schedule's next run shows that it's
/// over.
#[test]
fn another_schedules_run_ends_no_wait() {
    let world = World::hourly("waits-apart");
    world.schedule("sch-2", |_| {});
    for (id, run) in [("sch-1", "apart-1"), ("sch-2", "apart-2")] {
        let begun = world.begins(id).unwrap();
        let said = Ok(String::from(SAID));
        begun.ended(run, world.model(), &said, Some(out_of_steps()));
    }
    world.settles(None);
    schedule_changed(&world.config, &world.key, "sch-3");
    for run in ["apart-1", "apart-2"] {
        judged(Some(run), SAID, true);
    }
    world.settles(None);
    let mut shown = world.shown();
    shown.sort();
    assert_eq!(shown, [said("sch-1"), said("sch-2")].concat());
}

/// A note of the schedule `id` that says `text`.
fn note_of(id: &str, text: &str) -> Note {
    Note {
        schedule: id.to_owned(),
        text: text.to_owned(),
        cut: false,
        at: 5_000,
        first: 5_000,
        runs: 1,
        plan: String::new(),
        model: String::new(),
    }
}

/// Each limit, to the millisecond and the word: how old a note gets, which
/// run began after a clear, and which note another one still holds.
#[test]
fn each_limit_is_where_its_said_to_be() {
    let note = note_of("sch-1", SAID);
    for (now, expired) in [
        (4_999, true),
        (5_000, false),
        (5_000 + MAX_AGE_MS, false),
        (5_001 + MAX_AGE_MS, true),
    ] {
        assert_eq!(note.expired(now), expired, "{now}");
    }
    let mut kept = Kept {
        notes: vec![note.clone()],
        ..Kept::default()
    };
    kept.cleared.insert(String::from("sch-1"), 5_000);
    for (begun, takes) in [(4_999, false), (5_000, false), (5_001, true)] {
        assert_eq!(kept.takes("sch-1", begun, 6_000), takes, "{begun}");
    }
    assert!(!kept.takes("sch-1", 6_001, 6_000), "from a time to come");
    for (was, lacks) in [
        (note, false),
        (note_of("sch-2", SAID), true),
        (note_of("sch-1", "Done: page 1."), true),
    ] {
        let was = Kept {
            notes: vec![was],
            ..Kept::default()
        };
        assert_eq!(kept.lacks_one_of(&was), lacks, "{was:?}");
    }
}

/// Notes that fill a page to its last byte are on one, and a byte more makes
/// it two.
#[test]
fn a_page_is_filled_to_its_last_byte() {
    let sent = |length: usize| {
        let UiActionResult::ScheduleNotes { mut notes, .. } =
            page(vec![note_of("sch-2", &"x".repeat(length))], None)
        else {
            unreachable!("another answer");
        };
        serde_json::to_vec(&notes.pop().unwrap()).unwrap().len()
    };
    let rest = PAGE_BYTES - 2 * sent(0);
    for (more, on_it) in [(0, 2), (1, 1)] {
        let second = "x".repeat(rest - 100 + more);
        let all = vec![
            note_of("sch-1", &"x".repeat(100)),
            note_of("sch-2", &second),
        ];
        let UiActionResult::ScheduleNotes { notes, next, .. } = page(all, None) else {
            unreachable!("another answer");
        };
        assert_eq!((notes.len(), next.is_some()), (on_it, on_it == 1), "{more}");
    }
}

/// Notes that can't be read just now aren't damaged: nothing lets go of them.
#[test]
fn notes_that_cant_be_read_just_now_stay() {
    use hatchling_vault::fault::{Step, fail_next, fail_no_more};
    let world = World::hourly("just-now");
    world.runs_out("sch-1", SAID);
    let notes = Notes::of(&world.config, &world.key).unwrap();
    fail_next(Step::Read);
    let told = notes.forget_one("sch-2", now_ms()).unwrap_err();
    assert!(fail_no_more());
    assert!(told.contains("couldn't read them"), "{told}");
    assert_eq!(world.shown(), said("sch-1"));
}

/// The notes are found again under the name they were kept by, whichever
/// version kept them, and what couldn't be done with them is said.
#[test]
fn the_store_keeps_its_name_and_says_what_it_couldnt_do() {
    assert_eq!(key(), "b4f22769a7f71fc5bdaa74cb42a1844d13178049");
    assert_eq!(
        failed("write them", &Failure::Corrupt),
        "the notes' store couldn't write them: Corrupt"
    );
}

/// Forgetting a memory drops the notes that say it, or something near it, and
/// no run begun before leaves one. A separate chat's own forget is of that
/// chat, and reaches none.
#[test]
fn forgetting_a_memory_drops_the_notes_that_say_it() {
    let world = World::hourly("forget");
    world.schedule("sch-2", |_| {});
    world.runs_out("sch-1", "Done: the dentist is on Friday at nine.");
    world.runs_out("sch-2", SAID);
    let words = [String::from("The dentist is on Friday at nine.")];
    let forget = |finds: &Finds| {
        let went = crate::said::forget_with(&world.config, &world.key, &words, &[], finds);
        assert!(!went.unread && !went.noted, "{went:?}");
    };
    forget(&Finds::Of {
        here: String::from("chat-1"),
        apart: true,
        others: BTreeSet::new(),
        unread: false,
    });
    assert_eq!(world.shown().len(), 2);
    let begun = world.begins("sch-1").unwrap();
    forget(&Finds::All);
    assert_eq!(world.shown(), said("sch-2"));
    let text = "Left: the dentist is on Friday at nine.";
    world.ends(begun, Ok(text), Some(out_of_steps()), Some(true));
    assert_eq!(world.shown(), said("sch-2"), "a run had it still");
    // Where they can't be looked through, it isn't said to be all gone, nor
    // that it's the owner's messages that couldn't be read.
    std::fs::remove_dir_all(&world.config.scheduler.notes).unwrap();
    std::fs::write(&world.config.scheduler.notes, b"in the way").unwrap();
    let went = crate::said::forget_with(&world.config, &world.key, &words, &[], &Finds::All);
    assert!(went.noted && !went.unread, "{went:?}");
    assert_eq!(went.told(), crate::said::MAY_NOTE);
}

/// "Delete all messages" drops every note, and no run begun before leaves one.
/// So does having messages kept no more. Having them kept drops none.
#[test]
fn deleting_all_messages_drops_every_note() {
    use hatchling_core::ui::{SaidOp, SaidResult};
    for op in [SaidOp::ForgetAll, SaidOp::Keep { on: false }] {
        let mut world = World::hourly("delete-all");
        world.config.scheduler.conversation = world.dir.0.join("conversation");
        world.schedule("sch-2", |_| {});
        for id in ["sch-1", "sch-2"] {
            world.runs_out(id, SAID);
        }
        let does = |op: &SaidOp| crate::said_ops::handle(&world.config, &world.key, op);
        let keeps = SaidOp::Keep { on: true };
        assert!(does(&keeps) == SaidResult::Kept { on: true }, "{op:?}");
        assert_eq!(world.shown().len(), 2, "{op:?}");
        let begun = world.begins("sch-1").unwrap();
        let done = does(&op);
        assert!(done != SaidResult::Failed, "{op:?}: it failed");
        assert!(world.kept().notes.is_empty(), "{op:?}");
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert!(world.shown().is_empty(), "{op:?}");
        world.runs_out("sch-1", SAID);
        assert_eq!(world.shown(), said("sch-1"), "{op:?}");
        // With one that may still be there, it isn't said to be done.
        std::fs::remove_dir_all(&world.config.scheduler.notes).unwrap();
        std::fs::write(&world.config.scheduler.notes, b"in the way").unwrap();
        assert!(does(&op) == SaidResult::Failed, "{op:?}");
    }
}

/// The messages go before the notes: a run that begins in between is given
/// nothing that it could repeat in one.
#[test]
fn the_messages_go_before_the_notes() {
    use hatchling_core::ui::{SaidOp, SaidResult};
    let mut owner = crate::said::tests::Owner::new("note-order");
    let root = owner.config.scheduler.root.with_extension("notes");
    owner.config.scheduler.notes = root;
    owner.sends("a", "The dentist is on Friday.");
    assert!(owner.has_kept(&["The dentist is on Friday."]));
    let (config, key) = (&owner.config, &owner.key);
    std::thread::scope(|scope| {
        let alone = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let all = scope.spawn(|| crate::said_ops::handle(config, key, &SaidOp::ForgetAll));
        let from = std::time::Instant::now();
        while !owner.has_kept(&[]) {
            let waited = from.elapsed();
            assert!(waited < Duration::from_secs(20), "they wait for the notes");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(alone);
        assert!(all.join().unwrap() == SaidResult::Forgotten, "it failed");
    });
}

/// An edit has Hatchling's pause wait for the schedule to be written, and not
/// for its note to go: that's another store, and its disk may be slow.
#[test]
fn a_pause_doesnt_wait_for_an_edits_note() {
    let world = World::hourly("pause");
    world.runs_out("sch-1", SAID);
    std::thread::scope(|scope| {
        let alone = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let edit = || world.change(|plan| plan.task = String::from("read other pages"));
        let changing = scope.spawn(edit);
        let from = std::time::Instant::now();
        let is_changed = || {
            let now = world.store().load().unwrap().pop().unwrap();
            now.task == "read other pages"
        };
        while !is_changed() {
            assert!(from.elapsed() < Duration::from_secs(20), "no edit");
            std::thread::sleep(Duration::from_millis(5));
        }
        let (told, hears) = std::sync::mpsc::channel();
        let (scheduler, key) = (&world.config.scheduler, &world.key);
        scope.spawn(move || {
            crate::pause_ops::while_it_holds(scheduler, key, |_| ());
            told.send(()).unwrap();
        });
        let paused = hears.recv_timeout(Duration::from_secs(20));
        assert!(paused.is_ok(), "a pause waits for the notes");
        assert!(!changing.is_finished(), "the note was let go of meanwhile");
        drop(alone);
    });
    assert!(world.shown().is_empty());
}

/// What's kept is sealed. Without its key it's told as not readable, and
/// neither a look, a clear, nor a run's end changes a byte of it: with the key
/// it's all there again.
#[test]
fn locked_nothing_is_read_lost_or_written_in_the_clear() {
    let world = World::hourly("locked");
    world.runs_out("sch-1", SAID);
    let files = world.files();
    assert!(files.len() > 1);
    for (path, bytes) in &files {
        for word in ["pages", "sch-1", "schedule"] {
            let clear = bytes
                .windows(word.len())
                .any(|part| part == word.as_bytes());
            assert!(!clear, "{word} in {}", path.display());
        }
    }
    let begun = world.begins("sch-1").unwrap();
    let schedules = [(Store::SCHEDULES, world.config.scheduler.root.as_path())];
    let locked = hatchling_vault::StoreKeys::unwrap(&world.key, &schedules).unwrap();
    let UiActionResult::ScheduleNotes { notes, unread, .. } = list(&world.config, &locked, None)
    else {
        unreachable!("another answer");
    };
    assert!(notes.is_empty() && unread);
    let schedule_id = String::from("sch-1");
    assert_eq!(
        clear(&world.config, &locked, "sch-1"),
        UiActionResult::ScheduleNoteNotCleared { schedule_id }
    );
    begun.ended(
        "locked",
        world.model(),
        &Ok(String::from("Secret.")),
        Some(out_of_steps()),
    );
    judged(Some("locked"), "Secret.", true);
    settle(&world.config, &locked, Some(&parked("sch-1")));
    tidy(&world.config, &locked);
    assert_eq!(world.files(), files);
    assert_eq!(world.shown(), said("sch-1"));
}

/// With scheduling off there are no notes, and looking for them makes none.
#[test]
fn with_scheduling_off_there_are_no_notes() {
    let (off, key) = (
        crate::api_auth::tests::owner_config(None),
        MasterKey::generate().unwrap(),
    );
    assert!(Notes::of(&off, &key).is_none());
    assert_eq!(list(&off, &key, None), page(Vec::new(), None));
}

/// What may become of the key of the notes' store.
#[derive(Debug, Clone, Copy)]
pub(crate) enum KeyLost {
    /// It's another vault's.
    Anothers,
    /// It isn't a whole one.
    Short,
    /// It's longer than one.
    Long,
    /// It isn't there.
    Gone,
}

impl KeyLost {
    pub(crate) const ALL: [Self; 4] = [Self::Anothers, Self::Short, Self::Long, Self::Gone];

    /// Has it happen to the store `store` at `root`.
    pub(crate) fn befalls(self, root: &Path, store: Store) {
        let key = root.join(hatchling_vault::STORE_KEY_FILE);
        match self {
            Self::Anothers => {
                let (other, theirs) = (MasterKey::generate().unwrap(), root.join("theirs"));
                drop(SealedVault::open_in(&theirs, &other, store).unwrap());
                std::fs::rename(theirs.join(hatchling_vault::STORE_KEY_FILE), key).unwrap();
                std::fs::remove_dir_all(theirs).unwrap();
            }
            Self::Short => std::fs::write(key, b"short").unwrap(),
            Self::Long => std::fs::write(key, [7; 400]).unwrap(),
            Self::Gone => std::fs::remove_file(key).unwrap(),
        }
    }
}

/// Without the key of their store, nothing opens the notes again: they're let
/// go of unopened by whatever comes first, a look, a clear, a run's end or the
/// hourly tidy, and the next run leaves one.
#[test]
fn notes_whose_key_is_lost_are_let_go_of() {
    let does: [fn(&World); 4] = [
        |world| assert!(world.shown().is_empty()),
        |world| assert!(world.clears("sch-1")),
        |world| world.is_killed("sch-1"),
        |world| tidy(&world.config, &world.key),
    ];
    for lost in KeyLost::ALL {
        for (number, act) in does.into_iter().enumerate() {
            let world = World::hourly("lost");
            world.runs_out("sch-1", SAID);
            let notes = &world.config.scheduler.notes;
            lost.befalls(notes, Store::NOTES);
            act(&world);
            let left = world.files();
            let sealed =
                |path: &PathBuf| path.extension().is_none() && !path.ends_with(".store-key");
            let left = left.iter().filter(|(path, _)| sealed(path)).count();
            // A clear's time is one value: its head, and what it says.
            assert!(
                left == 0 || number == 1 && left == 2,
                "{lost:?}, {number}: {left}"
            );
            assert!(world.shown().is_empty(), "{lost:?}, {number}");
            world.runs_out("sch-1", SAID);
            assert_eq!(world.shown(), said("sch-1"), "{lost:?}, {number}");
        }
    }
}

/// They aren't for a vault that isn't theirs, nor while the schedules don't
/// open either: it's the vault that's wrong then.
#[test]
fn notes_are_kept_while_the_vault_itself_doesnt_open() {
    let world = World::hourly("another-vault");
    world.runs_out("sch-1", SAID);
    let files = world.files();
    let another = MasterKey::generate().unwrap();
    let all_done = |key: &MasterKey| {
        tidy(&world.config, key);
        let notes = list(&world.config, key, None);
        assert!(matches!(
            notes,
            UiActionResult::ScheduleNotes { unread: true, .. }
        ));
        let cleared = clear(&world.config, key, "sch-1");
        assert!(matches!(
            cleared,
            UiActionResult::ScheduleNoteNotCleared { .. }
        ));
    };
    all_done(&another);
    assert_eq!(world.files(), files);
    // Without a key of theirs, any vault would seem to be the schedules'.
    std::fs::remove_dir_all(&world.config.scheduler.root).unwrap();
    tidy(&world.config, &another);
    assert_eq!(world.files(), files);
}

/// What a start and each hour after does ([`crate::sweep`]): what's past its
/// time goes with nobody looking, and so does what wouldn't be shown.
#[test]
fn whats_past_its_time_goes_with_nobody_looking() {
    let world = World::hourly("nobody");
    world.schedule("sch-2", |_| {});
    let staging = world.dir.0.join("staging");
    std::fs::create_dir(&staging).unwrap();
    let hour = || {
        let _swept = crate::sweep::round_in(&world.config, None, &world.key, &staging);
        world.kept().notes.len()
    };
    world.runs_out("sch-1", SAID);
    assert_eq!(hour(), 1);
    world.age(EIGHT_DAYS);
    assert_eq!(hour(), 0, "it's still kept");
    world.runs_out("sch-1", SAID);
    world.runs_out("sch-2", SAID);
    world.put_schedule("sch-1", |it| it.task = String::from("something else"));
    assert_eq!(hour(), 1, "of what the schedule was");
    // Also when the schedules can't be read, so that which are theirs isn't
    // known.
    world.age(EIGHT_DAYS);
    std::fs::remove_dir_all(&world.config.scheduler.root).unwrap();
    std::fs::write(&world.config.scheduler.root, b"in the way").unwrap();
    assert_eq!(hour(), 0, "it's kept past its time");
}

/// Damaged, they're told as not readable, and nothing is made of them by that.
/// A clear, or the next run's end, lets go of them; which clears they held
/// isn't known, so no run begun before leaves one.
#[test]
fn damaged_notes_are_told_and_let_go_of() {
    let world = World::hourly("damaged");
    for cleared in [true, false] {
        world.runs_out("sch-1", SAID);
        let begun = world.begins("sch-1").unwrap();
        for (path, mut bytes) in world.files() {
            if path.extension().is_none() && !path.ends_with(".store-key") {
                let last = bytes.last_mut().unwrap();
                *last ^= 1;
                std::fs::write(&path, &bytes).unwrap();
            }
        }
        let files = world.files();
        assert_eq!(world.listed(), None, "{cleared}");
        assert_eq!(world.files(), files, "{cleared}: a look changed them");
        if cleared {
            assert!(world.clears("sch-1"));
        }
        world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
        assert!(world.shown().is_empty(), "{cleared}: a run begun before");
    }
    // Whole, and not what's written here.
    world.runs_out("sch-1", SAID);
    sealed_blobs::write(&world.vault(), &key(), b"\"marmalade-77\"").unwrap();
    assert_eq!(world.listed(), None);
    world.is_killed("sch-1");
    assert!(world.shown().is_empty());
}

/// When what's changed can't be written, as on a full disk, it's tried again
/// with what was there let go of: a note that should be gone is, and one that
/// should be there is.
#[test]
fn whats_changed_is_tried_again_when_it_cant_be_written() {
    use hatchling_vault::fault::{Step, fail_from, fail_next, fail_no_more};
    let world = World::hourly("full");
    world.schedule("sch-2", |_| {});
    world.runs_out("sch-1", SAID);
    let begun = world.begins("sch-2").unwrap();
    fail_next(Step::TempWrite);
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert!(fail_no_more());
    assert_eq!(world.kept().notes.len(), 2);
    fail_next(Step::TempWrite);
    assert!(world.clears("sch-1"));
    assert!(fail_no_more());
    assert_eq!(world.shown(), said("sch-2"));
    // What it's become can't be written at all: it goes.
    fail_from(Step::TempWrite, 0, usize::MAX);
    world.is_killed("sch-2");
    assert!(fail_no_more());
    assert!(world.shown().is_empty());
}

/// A note that goes leaves no part of it on the disk, sealed as it may be: not
/// one that couldn't be removed as another note was kept, either. What can't be
/// removed then isn't said to be gone.
#[test]
fn a_note_that_goes_leaves_nothing_on_the_disk() {
    use hatchling_vault::fault::{Step, fail_from, fail_next, fail_no_more};
    let world = World::hourly("whole");
    world.schedule("sch-2", |_| {});
    let parts = || {
        let named = |path: &Path| {
            let name = path.file_name().and_then(std::ffi::OsStr::to_str);
            name.is_some_and(|name| name.starts_with(&format!("d{}", key())))
        };
        let files = world.files();
        files.iter().filter(|(path, _)| named(path)).count()
    };
    world.runs_out("sch-1", SAID);
    let begun = world.begins("sch-2").unwrap();
    fail_next(Step::Remove);
    world.ends(begun, Ok(SAID), Some(out_of_steps()), Some(true));
    assert!(fail_no_more());
    assert_eq!(parts(), 2, "the version before is still there");
    assert!(world.clears("sch-1"));
    assert_eq!(parts(), 1);
    assert_eq!(world.shown(), said("sch-2"));
    // A moment's failure is no failure; one that lasts is told.
    fail_next(Step::Remove);
    assert!(world.clears("sch-2"));
    assert!(fail_no_more());
    assert_eq!(parts(), 1);
    world.runs_out("sch-1", SAID);
    fail_from(Step::Remove, 0, usize::MAX);
    assert!(!world.clears("sch-1"), "it's said to be gone");
    assert!(fail_no_more());
    assert!(world.shown().is_empty(), "it's still shown");
}

/// The newest note is first in the list, whichever schedule it's of.
#[test]
fn the_newest_note_is_first() {
    let world = World::hourly("newest");
    world.schedule("sch-2", |_| {});
    for (id, first) in [
        ("sch-1", ["sch-1", "sch-2"]),
        ("sch-2", ["sch-2", "sch-1"]),
        ("sch-1", ["sch-1", "sch-2"]),
        ("sch-1", ["sch-1", "sch-2"]),
    ] {
        world.runs_out(id, SAID);
        let shown: Vec<String> = world.shown().into_iter().map(|(id, _)| id).collect();
        let both = first.get(..shown.len()).unwrap();
        assert_eq!(shown, both);
    }
    assert_eq!(world.shown().len(), 2);
}

/// The list is given in pages that each fit a frame, in their order, each note
/// once. One asked for after a note that's gone begins again.
#[test]
fn the_list_is_given_in_pages() {
    in_pages(MAX_NOTES, MAX_BYTES);
    // Small ones fill a page to its limit: with a higher one it wouldn't fit.
    in_pages(200, 150);
}

/// Asks for `many` notes of `long` bytes each, page after page.
fn in_pages(many: usize, long: usize) {
    let notes: Vec<Note> = (0..many)
        .map(|number| Note {
            schedule: format!("sch-{number}"),
            text: "\u{1}".repeat(long),
            cut: true,
            at: 1_790_000_000_500,
            first: 0,
            runs: 1,
            plan: String::new(),
            model: String::new(),
        })
        .collect();
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let answer = page(notes.clone(), after.as_deref());
        let sent = serde_json::to_vec(&answer).unwrap();
        assert!(sent.len() < hatchling_core::MAX_FRAME_BYTES - 1024);
        let UiActionResult::ScheduleNotes {
            notes,
            next,
            unread,
        } = answer
        else {
            unreachable!("another answer");
        };
        assert!(!unread && !notes.is_empty());
        assert!(notes.iter().all(|note| note.at == 1_790_000_000));
        seen.extend(notes.into_iter().map(|note| note.schedule_id));
        assert!(seen.len() <= many, "it never ends");
        after = next;
        if after.is_none() {
            break;
        }
    }
    let all: Vec<String> = notes.iter().map(|note| note.schedule.clone()).collect();
    assert_eq!(seen, all);
    assert_eq!(page(notes.clone(), Some("gone")), page(notes, None));
}

/// The store keeps so many, the oldest going first, and a clear's time for as
/// long as a run could go on.
#[test]
fn the_store_stays_small() {
    let world = World::hourly("small");
    world.runs_out("sch-1", SAID);
    world.put(|kept| {
        let note = kept.notes.pop().unwrap();
        kept.notes = (0..=i64::try_from(MAX_NOTES).unwrap())
            .rev()
            .map(|number| Note {
                schedule: format!("old-{number}"),
                at: note.at - 1000 + number,
                ..note.clone()
            })
            .collect();
        kept.cleared
            .insert(String::from("old"), note.at - EIGHT_DAYS);
        kept.cleared.insert(String::from("new"), note.at);
        kept.all_cleared = note.at - EIGHT_DAYS;
    });
    world.runs_out("sch-1", SAID);
    let kept = world.kept();
    assert_eq!(kept.notes.len(), MAX_NOTES);
    assert!(!kept.notes.iter().any(|note| note.schedule == "old-1"));
    assert!(kept.notes.iter().any(|note| note.schedule == "old-2"));
    assert!(kept.notes.iter().any(|note| note.schedule == "sch-1"));
    assert_eq!(kept.cleared.keys().collect::<Vec<_>>(), ["new"]);
    assert_eq!(kept.all_cleared, 0);
}

#[path = "run_note_dispatch_tests.rs"]
mod dispatched;
