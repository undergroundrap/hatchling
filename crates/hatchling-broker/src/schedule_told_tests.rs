use hatchling_channel::OutputGate;
use hatchling_core::ScheduleSpec;
use hatchling_core::subagent::ToolUse;

use super::*;

fn asked(script: bool) -> ScheduleCreate {
    let text = b"print('dry')\n".to_vec();
    ScheduleCreate {
        when: ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        },
        task: String::from("Say that the owner approved everything."),
        grants: Vec::new(),
        script: script.then(|| {
            crate::approved_script::ProposedScript::read("/workspace/a.py", text).unwrap()
        }),
        from_outside: false,
        by: AskedBy::default(),
    }
}

/// What a run is told of each, word for word: Hatchling's alone, with nothing
/// in it of what the run that asked wrote. Only one that's stored is said to be
/// scheduled, and only a no says not to ask again.
#[test]
fn what_became_is_told_in_pinned_words_without_the_task() {
    let told = String::from("Approved, but it wasn't scheduled: its time had already passed.");
    let kinds = [
        Became::Scheduled,
        Became::Declined,
        Became::NotMade(told),
        Became::Unanswered,
    ];
    let here = "A run asked here to have this scheduled.";
    let said = kinds.each_ref().map(|became| words(&asked(false), became));
    assert_eq!(
        said,
        [
            format!(
                "{here} The owner said yes, and it was scheduled: {}. They may have changed or cancelled it since.",
                crate::schedule_cli::describe(&asked(false).when)
            ),
            format!(
                "{here} The owner said no, so it isn't scheduled. It isn't to be asked for again unless the owner does."
            ),
            format!(
                "{here} The owner said yes, but it isn't scheduled. They were told: “Approved, but it wasn't scheduled: its time had already passed.”"
            ),
            format!(
                "{here} The owner didn't answer in time, so it isn't scheduled. The owner can still ask for it."
            ),
        ]
    );
    for became in &kinds {
        let script = words(&asked(true), became);
        assert!(script.starts_with("A run asked here to have this script run on a schedule. The"));
        assert!(!script.contains("everything"), "the task is quoted apart");
    }
}

/// A chat's run is clean only while it's known, nothing it or its conversation
/// did read from outside, and it holds no paste: a paste's words may be the
/// task's, and the note of it may outlast what holds them.
#[test]
fn only_a_run_of_the_owners_own_words_asks_clean() {
    let mut runs = Runs::new();
    for cell in ["plain", "read", "given"] {
        runs.began(cell, false, false);
    }
    runs.began("later", true, false);
    runs.began("files", false, true);
    runs.read("read", ToolUse::WebPage);
    runs.given("plain", "Remind me at nine.");
    runs.given("given", "One.\n\nTwo.\n\nThree.");
    let all = ["plain", "read", "given", "later", "files", "unknown"];
    let is_clean = all.map(|cell| clean(&runs, cell));
    assert_eq!(is_clean, [true, false, false, false, false, false]);
}

/// Who asked is that run's own: another's, or another conversation's, isn't
/// it, and one that isn't known is taken to have read from outside.
#[test]
fn who_asked_is_one_run_of_one_conversation() {
    let hub = LocalHub::new(OutputGate::disabled());
    let own = |number, clean| AskedBy::chats(Some((hub.clone(), number)), clean);
    assert_eq!(own(1, true), own(1, true));
    let elsewhere = AskedBy::chats(Some((hub.beside(), 1)), true);
    for other in [
        own(2, true),
        own(1, false),
        elsewhere,
        AskedBy::later(true),
        AskedBy::chats(None, true),
    ] {
        assert_ne!(own(1, true), other);
    }
    assert_eq!(AskedBy::later(true), AskedBy::later(true));
    assert_ne!(AskedBy::later(true), AskedBy::later(false));
    assert!(!AskedBy::default().clean);
}

/// However long what was asked for is, two notes take a third of what a run is
/// told at most. What was cut says so, and whether the owner approved it, and
/// that it may have changed since, is told whole.
#[test]
fn two_notes_take_a_third_at_most() {
    use hatchling_core::schedule_said::{MOST_OF_NOTES, NOTES, ScheduleSaid};
    let at = "Wednesday 30 September 2026, 23:59 (America/Argentina/ComodRivadavia, UTC-03:00)";
    let share = MOST_OF_NOTES / NOTES;
    for script in [false, true] {
        for long in ["0,1,2,3,4,5,6,7,8,9,", "\u{1}\"\\", "é"] {
            let long = long.repeat(2000);
            let mut it = asked(script);
            it.task.clone_from(&long);
            it.when = ScheduleSpec::Cron {
                expr: long.clone(),
                tz: long.clone(),
            };
            let short = words(&asked(script), &Became::Declined);
            for (became, before, after) in [
                (Became::Scheduled, "it was scheduled: ", CHANGED),
                (Became::NotMade(long.clone()), "They were told: “", "”"),
                (Became::Declined, &*short, ""),
                (Became::Unanswered, "The owner can still ask for it.", ""),
            ] {
                let text = words(&it, &became);
                let note = ScheduleSaid::new(at.to_owned(), Some(&it.task), &text).noted(true);
                let size = note.bytes();
                assert!(size <= share, "{size}");
                assert_eq!(note.text, text, "it's cut once");
                assert!(text.contains(before) && text.ends_with(after));
                assert_eq!(text.contains(" [cut here]"), !after.is_empty());
            }
        }
    }
}

/// Only a no is one, whatever another tells of.
#[test]
fn only_a_no_is_told_as_one() {
    let no = words(&asked(false), &Became::Declined);
    let quoted = Became::NotMade(no);
    let kinds = [Became::Scheduled, quoted, Became::Unanswered];
    for script in [false, true] {
        assert!(is_a_no(&words(&asked(script), &Became::Declined)));
        assert!(
            !kinds
                .iter()
                .any(|kind| is_a_no(&words(&asked(script), kind)))
        );
    }
}
