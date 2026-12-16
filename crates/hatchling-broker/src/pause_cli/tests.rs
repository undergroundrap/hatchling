use std::cell::RefCell;

use hatchling_core::ui::{SetupState, VaultProtection, VaultTier};

use super::*;

/// 2026-11-26T11:31:00Z.
const T0: u64 = 1_795_692_660;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|&word| word.to_owned()).collect()
}

#[test]
fn each_verb_parses_and_takes_nothing_after_it() {
    assert_eq!(parse("pause", &[]), Ok(Command::Pause));
    assert_eq!(parse("resume", &[]), Ok(Command::Resume));
    assert_eq!(parse("paused", &[]), Ok(Command::Paused));
    assert!(parse("pause", &words(&["now"])).is_err());
    assert!(parse("stop", &[]).is_err());
}

/// What the broker was asked, and what it answers.
const fn asked(answer: UiActionResult) -> (RefCell<Vec<UiAction>>, UiActionResult) {
    (RefCell::new(Vec::new()), answer)
}

fn run_with(
    command: Command,
    answer: UiActionResult,
) -> (Vec<UiAction>, Result<Vec<String>, String>) {
    let (seen, answer) = asked(answer);
    let said = run(command, "UTC", |action| {
        seen.borrow_mut().push(action);
        Ok(answer)
    });
    (seen.into_inner(), said)
}

const fn setup(paused: Option<PauseView>) -> SetupState {
    SetupState {
        vault: VaultProtection {
            tier: VaultTier::File,
            keys: 0,
            codes: 0,
            codes_unconfirmed: false,
        },
        last_backup: None,
        windows_setup: false,
        room_disk: None,
        process_limits_only: false,
        keep_running: None,
        stopped: None,
        paused,
        away: None,
    }
}

/// Each command asks its own action, and says the answer: the pause with
/// its time on this machine's clock, what resuming missed, and whether
/// it's paused, from the setup.
#[test]
fn each_command_asks_its_action_and_says_the_answer() {
    let pause = PauseView {
        since: Some(T0),
        by: PausedBy::Owner,
    };
    let (seen, said) = run_with(Command::Pause, UiActionResult::Paused { pause });
    assert_eq!(seen, [UiAction::Pause {}]);
    assert_eq!(
        said.unwrap(),
        [
            String::from("Hatchling is paused, since 2026-11-26 11:31: you paused it."),
            String::from(HOLDS),
        ]
    );
    let missed = vec![
        MissedFire {
            schedule_id: String::from("sch-hourly"),
            first: T0 + 29 * 60,
            count: 3,
            once: false,
        },
        MissedFire {
            schedule_id: String::from("sch-daily"),
            first: T0 + 29 * 60,
            count: 1,
            once: false,
        },
        MissedFire {
            schedule_id: String::from("sch-once"),
            first: T0 + 104 * 60,
            count: 1,
            once: true,
        },
        MissedFire {
            schedule_id: String::from("sch-minute"),
            first: T0,
            count: hatchling_core::ui::MAX_MISSED_COUNTED,
            once: false,
        },
    ];
    let (seen, said) = run_with(Command::Resume, UiActionResult::Resumed { missed });
    assert_eq!(seen, [UiAction::Resume {}]);
    assert_eq!(
        said.unwrap(),
        [
            "Hatchling is running again: each schedule fires next from now.",
            "These missed their fires while it was paused, and none of them ran:",
            "  sch-hourly  3 fires, from 2026-11-26 12:00",
            "  sch-daily  one fire, at 2026-11-26 12:00",
            "  sch-once  its one fire, at 2026-11-26 13:15: it's gone",
            "  sch-minute  1000 or more fires, from 2026-11-26 11:31",
        ]
    );
    let (_, said) = run_with(
        Command::Resume,
        UiActionResult::Resumed { missed: Vec::new() },
    );
    assert_eq!(
        said.unwrap().get(1).map(String::as_str),
        Some("No schedule missed a fire while it was paused.")
    );
    let (seen, said) = run_with(
        Command::Paused,
        UiActionResult::Setup { setup: setup(None) },
    );
    assert_eq!(seen, [UiAction::ReadSetup {}]);
    assert_eq!(said.unwrap(), ["Hatchling isn't paused."]);
}

/// Being away, and a pause that couldn't be read, are each said as such.
#[test]
fn an_away_pause_and_an_unread_one_are_said() {
    let away = PauseView {
        since: Some(T0),
        by: PausedBy::Away,
    };
    let (_, said) = run_with(
        Command::Paused,
        UiActionResult::Setup {
            setup: setup(Some(away)),
        },
    );
    assert_eq!(
        said.unwrap().first().map(String::as_str),
        Some(
            "Hatchling is paused, since 2026-11-26 11:31: you'd been away. Schedules you marked to keep running still run."
        )
    );
    let said = describe(Some(away), "UTC");
    assert_eq!(said.get(1).map(String::as_str), Some(HOLDS_AWAY));
    assert!(HOLDS_AWAY.starts_with("No other schedule fires"));
    let unread = PauseView {
        since: None,
        by: PausedBy::Unreadable,
    };
    let said = describe(Some(unread), "UTC");
    assert!(
        said.first()
            .is_some_and(|line| line.contains("couldn't be read"))
    );
    assert_eq!(said.get(1).map(String::as_str), Some(HOLDS));
    assert_eq!(
        describe(
            Some(PauseView {
                since: None,
                by: PausedBy::Owner
            }),
            "UTC"
        )
        .first()
        .map(String::as_str),
        Some("Hatchling is paused: you paused it.")
    );
}

/// A refusal is said, and an answer to something else is an error.
#[test]
fn a_refusal_or_another_answer_is_an_error() {
    let (_, said) = run_with(
        Command::Pause,
        UiActionResult::Refused {
            reason: ActionRefusal::NotGranted,
        },
    );
    assert!(said.unwrap_err().contains("owner"));
    let (_, said) = run_with(
        Command::Resume,
        UiActionResult::Refused {
            reason: ActionRefusal::Unavailable,
        },
    );
    assert!(said.unwrap_err().contains("still paused"));
    let (_, said) = run_with(
        Command::Pause,
        UiActionResult::Refused {
            reason: ActionRefusal::Unavailable,
        },
    );
    assert!(said.unwrap_err().contains("don't count on one"));
    let (_, said) = run_with(
        Command::Paused,
        UiActionResult::Refused {
            reason: ActionRefusal::Unavailable,
        },
    );
    assert!(said.unwrap_err().contains("can't say whether"));
    let (_, said) = run_with(
        Command::Pause,
        UiActionResult::Resumed { missed: Vec::new() },
    );
    assert_eq!(
        said,
        Err(String::from("the broker answered with something else"))
    );
    let failed = run(Command::Paused, "UTC", |_| Err(String::from("gone")));
    assert_eq!(failed, Err(String::from("gone")));
    assert_eq!(
        shown(u64::MAX, "UTC"),
        format!("{} (Unix seconds)", u64::MAX)
    );
}

/// A broker out of reach is said, with where it was looked for: nothing
/// is said to be paused or resumed.
#[test]
fn a_broker_out_of_reach_is_said_with_where_it_was_looked_for() {
    let missing = std::env::temp_dir().join(format!(
        "hatchling-pause-missing-{}.sock",
        std::process::id()
    ));
    for command in [Command::Pause, Command::Resume, Command::Paused] {
        let why = run_at(&missing, command, ANSWER_TIMEOUT).unwrap_err();
        assert!(why.contains("can't reach Hatchling's API at"), "{why}");
        assert!(why.contains("HATCHLING_API_SOCKET"), "{why}");
    }
}
