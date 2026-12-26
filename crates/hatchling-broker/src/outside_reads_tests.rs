use hatchling_core::{FeedSpec, HookSource};

use super::*;

/// A fire of a schedule the owner approved.
fn approved() -> RunRequest {
    RunRequest {
        task: String::from("What's the weather?"),
        depth: 0,
        by: TaskBy::Owner,
        ..crate::run_launcher::tests::request(Vec::new())
    }
}

const fn none() -> Runs {
    Runs(VecDeque::new())
}

/// Only a run known from its start, that read nothing since, says nothing
/// from outside. Known twice, it isn't made one that didn't.
#[test]
fn a_run_that_read_or_isnt_known_may_say_what_is_from_outside() {
    let mut runs = none();
    let asked = Some(String::from("What's the weather?"));
    assert_eq!(runs.what("run-1"), (true, None), "not known");
    runs.read("run-1");
    runs.began("run-1", &approved());
    runs.began("run-2", &approved());
    assert_eq!(runs.what("run-1"), (false, asked.clone()));
    runs.read("run-1");
    assert_eq!(runs.what("run-1"), (true, asked.clone()));
    runs.began("run-1", &approved());
    assert_eq!(runs.what("run-1"), (true, asked.clone()));
    assert_eq!(runs.what("run-2"), (false, asked));
}

/// What isn't the task of a schedule the owner approved may be from outside,
/// and what it was asked isn't told as if the owner had.
#[test]
fn a_run_given_more_than_an_approved_task_counts_as_one_that_read() {
    let channel = String::from("local");
    let feed = serde_json::from_str::<FeedSpec>(r#"{"lookback_hours":24,"max_items":5}"#);
    let given = [
        // An agent's own schedule.
        RunRequest {
            by: TaskBy::Another,
            ..approved()
        },
        RunRequest {
            event: Some(HookSource::ChannelMessage { channel }),
            ..approved()
        },
        RunRequest {
            depth: 1,
            ..approved()
        },
        RunRequest {
            space: Some(String::from("home")),
            ..approved()
        },
        RunRequest {
            feed: Some(feed.unwrap()),
            ..approved()
        },
    ];
    for request in given {
        let mut runs = none();
        runs.began("run-1", &request);
        assert_eq!(runs.what("run-1"), (true, None), "{request:?}");
    }
}

/// The oldest is let go for a newer one, and then isn't known.
#[test]
fn the_newest_runs_are_known_and_a_long_task_is_cut() {
    let mut runs = none();
    let long = RunRequest {
        task: "é".repeat(MOST_ASKED + 1),
        ..approved()
    };
    for at in 0..MOST {
        runs.began(&format!("run-{at}"), &long);
    }
    let cut = Some("é".repeat(MOST_ASKED));
    assert_eq!(runs.what("run-0"), (false, cut.clone()));
    runs.began("run-one-more", &long);
    assert_eq!(runs.what("run-0"), (true, None));
    assert_eq!(runs.what("run-1"), (false, cut));
    assert_eq!(runs.0.len(), MOST);
}

/// One told of a skill whose description can't be held may say what that
/// says: nothing could tell it from the owner's words after.
#[test]
fn a_run_told_of_what_cant_be_held_counts_as_one_that_read() {
    use hatchling_core::{SessionResponse, SkillEntry, SkillResult};
    let listing = |characters: usize| {
        SessionResponse::Skill(SkillResult::Listed {
            skills: vec![SkillEntry {
                name: format!("ledger-1506-{characters}"),
                version: String::from("1"),
                description: "x".repeat(characters),
                playbook: false,
                capabilities: Vec::new(),
                files: false,
            }],
            more: 0,
        })
    };
    for (cell, characters, unheld) in [
        ("run-1506-held", 40, false),
        (
            "run-1506-unheld",
            crate::conversation_taint::MAX_DESCRIBED_ONE + 1,
            true,
        ),
    ] {
        began(cell, &approved());
        crate::conversation_taint::listed(cell, &listing(characters));
        assert_eq!(what(cell).0, unheld, "{cell}");
    }
}
