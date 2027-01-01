use hatchling_core::ui::{GoalOp, KeptOp, PauseView, RunsOp, SaidOp, SchedulePlan};
use hatchling_core::{ScheduleOp, ScheduleSpec};
use hatchling_vault::MasterKey;

use super::*;

/// 2026-11-26T11:31:00Z.
const T0: i64 = 1_795_692_660;

const DAY: i64 = 86_400;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

/// A scheduler at a fresh root of its own, and that root's owner
/// directory, removed after.
struct Scratch {
    config: SchedulerConfig,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.config.root);
        let _ = std::fs::remove_dir_all(self.config.owner_dir());
    }
}

fn scratch(name: &str) -> Scratch {
    let root =
        std::env::temp_dir().join(format!("hatchling-test-away-{name}-{}", std::process::id()));
    let mut config = SchedulerConfig::disabled();
    config.root = root;
    let scratch = Scratch { config };
    let _ = std::fs::remove_dir_all(&scratch.config.root);
    let _ = std::fs::remove_dir_all(scratch.config.owner_dir());
    scratch
}

/// The owner's setting: two weeks until they choose, what they chose
/// after, never included, and two weeks again when what's kept doesn't
/// read or is out of range. Days out of range are refused, and with
/// scheduling off there's no setting, and nowhere to keep one.
#[test]
fn the_setting_is_two_weeks_until_the_owner_chooses() {
    let scratch = scratch("setting");
    let config = &scratch.config;
    assert_eq!(setting(config), Some(AwayAfter::Days(14)));
    set(config, AwayAfter::Days(3)).unwrap();
    assert_eq!(setting(config), Some(AwayAfter::Days(3)));
    set(config, AwayAfter::Never).unwrap();
    assert_eq!(setting(config), Some(AwayAfter::Never));
    let file = config.owner_dir().join(AWAY_FILE);
    std::fs::write(&file, b"{\"after\":{\"days\":0}}").unwrap();
    assert_eq!(setting(config), Some(AwayAfter::DEFAULT), "out of range");
    std::fs::write(&file, b"not a setting").unwrap();
    assert_eq!(setting(config), Some(AwayAfter::DEFAULT), "unreadable");
    let mut long = b"{\"after\":\"never\"}".to_vec();
    long.resize(300, b' ');
    std::fs::write(&file, long).unwrap();
    assert_eq!(setting(config), Some(AwayAfter::DEFAULT), "too long");
    for (after, ok) in [
        (AwayAfter::Days(0), false),
        (AwayAfter::Days(1), true),
        (AwayAfter::Days(MAX_AWAY_DAYS), true),
        (AwayAfter::Days(MAX_AWAY_DAYS + 1), false),
        (AwayAfter::Never, true),
    ] {
        assert_eq!(valid(after), ok, "{after:?}");
    }
    let off = SchedulerConfig::disabled();
    assert_eq!(setting(&off), None);
    assert_eq!(
        set(&off, AwayAfter::Days(3)).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
}

/// What the owner does is their being there; what the app reads by
/// itself, as it connects or opens a page, isn't.
#[test]
fn only_what_the_owner_does_counts_as_being_there() {
    let send = UiAction::SendMessage {
        chat_id: String::from("local"),
        text: String::from("hi"),
        memory: None,
    };
    let set_away = UiAction::SetAway {
        after: AwayAfter::Never,
    };
    let schedule = |op| UiAction::ManageSchedule { op };
    let plan = || SchedulePlan {
        when: ScheduleSpec::Cron {
            expr: String::from("0 8 * * *"),
            tz: String::from("UTC"),
        },
        task: String::from("t"),
        channel: String::from("local"),
    };
    let memory = |op| UiAction::ManageMemory { op };
    let goals = |op| UiAction::ManageGoals { op };
    for (action, there) in [
        (send, true),
        (UiAction::Pause {}, true),
        (UiAction::Resume {}, true),
        (set_away, true),
        (
            UiAction::ChangeSchedule {
                id: String::from("s"),
                was: Box::new(plan()),
                to: Box::new(plan()),
            },
            true,
        ),
        (
            schedule(ScheduleOp::KeepRunning {
                id: String::from("s"),
                on: true,
            }),
            true,
        ),
        (
            UiAction::ReadScheduleScript {
                id: String::from("s"),
            },
            false,
        ),
        (schedule(ScheduleOp::List { after: None }), false),
        (schedule(ScheduleOp::ListParked { after: None }), false),
        (schedule(ScheduleOp::ListHeldHooks { after: None }), false),
        (memory(KeptOp::Mode), false),
        (goals(GoalOp::List), false),
        (
            UiAction::AnswerFile {
                upload_id: String::from("file-1"),
                give: true,
            },
            true,
        ),
        (UiAction::ListWaiting {}, false),
        (UiAction::ReadSetup {}, false),
        (UiAction::ReadModel {}, false),
        (UiAction::ReadUsage {}, false),
        (UiAction::ListDecisions { side_chats: false }, false),
        (UiAction::ManageGrants { op: GrantOp::List }, false),
        (
            UiAction::ManageProfiles {
                op: ProfileOp::List,
            },
            false,
        ),
        (UiAction::ManageSignIns { op: SignInOp::List }, false),
        (UiAction::ManageSkills { op: SkillsOp::List }, false),
        (
            UiAction::ManageSuggestions {
                op: SuggestionOp::List,
            },
            false,
        ),
        (
            UiAction::ManageSuggestions {
                op: SuggestionOp::Start {
                    id: String::from("i"),
                },
            },
            true,
        ),
        (UiAction::ManageReview { op: ReviewOp::List }, false),
        (UiAction::InvokeSkill { op: SkillOp::List }, false),
        (
            UiAction::InvokeSkill {
                op: SkillOp::Read {
                    skill: String::from("s"),
                    path: None,
                },
            },
            false,
        ),
        (UiAction::ManageRuns { op: RunsOp::List }, false),
    ] {
        assert_eq!(counts(&action), there, "{action:?}");
    }
}

/// A Stop of one schedule's run is the owner's own doing, and the list of
/// those going on, which the app reads by itself, isn't (#1584).
#[test]
fn stopping_a_schedules_run_is_being_there_and_listing_them_isnt() {
    assert!(!counts(&UiAction::ListScheduleRuns {}));
    assert!(counts(&UiAction::StopScheduleRun {
        schedule_id: String::from("s"),
        run: String::from("r"),
    }));
}

/// So is clearing the note of where a schedule's run got to, and not reading
/// them.
#[test]
fn clearing_a_schedules_note_is_being_there_and_listing_them_isnt() {
    assert!(!counts(&UiAction::ListScheduleNotes { after: None }));
    assert!(counts(&UiAction::ClearScheduleNote {
        schedule_id: String::from("s"),
    }));
}

/// Nor is reading what's remembered for every chat, or in one (WO-082).
#[test]
fn reading_the_list_of_memories_isnt_being_there() {
    for chat_id in [None, Some(String::from("chat-1"))] {
        let op = KeptOp::List {
            after: None,
            chat_id,
        };
        assert!(!counts(&UiAction::ManageMemory { op }));
    }
}

/// Deleting what they wrote before, or turning keeping it off, is the
/// owner's being there; the app reading the list isn't (WO-081).
#[test]
fn deleting_what_was_said_counts_as_being_there_and_the_list_does_not() {
    let list = SaidOp::List {
        find: Some(String::from("w")),
        after: None,
    };
    for (op, there) in [
        (list, false),
        (SaidOp::ForgetAll, true),
        (SaidOp::Keep { on: false }, true),
    ] {
        assert_eq!(counts(&UiAction::ManageSaid { op }), there);
    }
}

/// Blocking a site and lifting a block are the owner's being there; the
/// app reading the list isn't (WO-077).
#[test]
fn blocking_a_site_counts_as_being_there_and_the_list_does_not() {
    let block = GrantOp::Block {
        site: String::from("https://shop.example"),
    };
    let lift = GrantOp::Unblock {
        host: String::from("shop.example"),
    };
    for (op, there) in [(block, true), (lift, true), (GrantOp::ListBlocked, false)] {
        assert_eq!(counts(&UiAction::ManageGrants { op }), there);
    }
}

/// Opening, naming and deleting a chat, and setting what it shares, are the
/// owner's being there; the app reading the list isn't (WO-078).
#[test]
fn what_the_owner_does_with_chats_counts_as_being_there() {
    use hatchling_core::ui::{ChatMemory, SideChatOp};
    let title = || String::from("Taxes");
    let chat_id = || String::from("chat-1");
    let ops = [
        (
            SideChatOp::Open {
                title: title(),
                memory: ChatMemory::Shared,
            },
            true,
        ),
        (
            SideChatOp::SetMemory {
                chat_id: chat_id(),
                memory: ChatMemory::Separate,
                uses: Vec::new(),
            },
            true,
        ),
        (
            SideChatOp::Rename {
                chat_id: chat_id(),
                title: title(),
            },
            true,
        ),
        (
            SideChatOp::Delete {
                chat_id: chat_id(),
                cancel: Vec::new(),
            },
            true,
        ),
        (SideChatOp::List, false),
    ];
    for (op, there) in ops {
        assert_eq!(counts(&UiAction::ManageChats { op }), there);
    }
}

/// Seen is kept sealed, at most every ten minutes from one broker: a
/// sighting sooner isn't written.
#[test]
fn the_owner_seen_is_kept_at_most_every_ten_minutes() {
    let scratch = scratch("seen");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    assert_eq!(last_seen(config, &key), None);
    seen(config, &key, at(T0));
    assert_eq!(last_seen(config, &key), Some(T0));
    seen(config, &key, at(T0 + SEEN_EVERY_SECS - 1));
    assert_eq!(last_seen(config, &key), Some(T0), "too soon");
    seen(config, &key, at(T0 + SEEN_EVERY_SECS));
    assert_eq!(last_seen(config, &key), Some(T0 + SEEN_EVERY_SECS));
    // A clock put back: a sighting kept ahead doesn't hold the next back.
    seen(config, &key, at(T0 + DAY));
    seen(config, &key, at(T0 + SEEN_EVERY_SECS + 1));
    assert_eq!(last_seen(config, &key), Some(T0 + SEEN_EVERY_SECS + 1));
    // Under another key it can't be read.
    let other = MasterKey::generate().unwrap();
    assert_eq!(last_seen(config, &other), None);
    // With scheduling off, nothing's kept.
    seen(&SchedulerConfig::disabled(), &key, at(T0));
}

/// Away past the setting's days, Hatchling pauses itself, once, with
/// `away`: not a day sooner, not when the setting is never, and not over
/// a pause already on, whoever's. Never seen, it's counted from the
/// first check.
#[test]
fn away_past_the_setting_hatchling_pauses_itself_once() {
    let scratch = scratch("check");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    set(config, AwayAfter::Days(3)).unwrap();
    // Never seen: counted from now.
    assert!(!check(config, &key, at(T0)));
    assert_eq!(last_seen(config, &key), Some(T0));
    assert!(!check(config, &key, at(T0 + 3 * DAY - 1)), "a second short");
    assert_eq!(crate::pause_ops::pause_here(config, &key), None);
    set(config, AwayAfter::Never).unwrap();
    assert!(!check(config, &key, at(T0 + 30 * DAY)), "never");
    set(config, AwayAfter::Days(3)).unwrap();
    assert!(check(config, &key, at(T0 + 3 * DAY)));
    let since = Some(u64::try_from(T0 + 3 * DAY).unwrap());
    assert_eq!(
        crate::pause_ops::pause_here(config, &key),
        Some(PauseView {
            since,
            by: PausedBy::Away
        })
    );
    assert!(!check(config, &key, at(T0 + 4 * DAY)), "set once");
    assert_eq!(
        crate::pause_ops::pause_here(config, &key).and_then(|pause| pause.since),
        since,
        "as it began"
    );
    // Back, the owner resumes: counted afresh from then.
    crate::pause_ops::resume(config, &key, at(T0 + 5 * DAY)).unwrap();
    seen(config, &key, at(T0 + 5 * DAY));
    assert!(!check(config, &key, at(T0 + 7 * DAY)));
    // The owner's own pause is left as it is.
    crate::pause_ops::pause(config, &key, at(T0 + 7 * DAY), PausedBy::Owner).unwrap();
    assert!(!check(config, &key, at(T0 + 9 * DAY)));
    assert_eq!(
        crate::pause_ops::pause_here(config, &key).map(|pause| pause.by),
        Some(PausedBy::Owner)
    );
    // With scheduling off, nothing.
    assert!(!check(
        &SchedulerConfig::disabled(),
        &key,
        at(T0 + 30 * DAY)
    ));
}

/// The computer was off as the owner had been away for the setting's days:
/// Hatchling pauses itself as it starts, and what came due since those days
/// were over is missed, as if it had been on. What was due before still runs
/// once they're back.
#[test]
fn a_pause_that_came_late_holds_what_came_due_since_it_was_to_begin() {
    let scratch = scratch("late");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    set(config, AwayAfter::Days(3)).unwrap();
    seen(config, &key, at(T0));
    let store = crate::SealedScheduleStore::new(&config.root, &key);
    for (id, day) in [("sch-before", 28), ("sch-after", 30)] {
        let once = crate::pause_ops::tests::once(id, &format!("2026-11-{day}T12:00"), T0);
        assert!(store.insert(&once).unwrap());
    }
    // Three days after the 26th is the 29th.
    assert!(check(config, &key, at(T0 + 10 * DAY)));
    let since = crate::pause_ops::pause_here(config, &key).unwrap().since;
    assert_eq!(
        since,
        Some(u64::try_from(T0 + 10 * DAY).unwrap()),
        "as it began"
    );
    let missed = crate::pause_ops::resume(config, &key, at(T0 + 12 * DAY)).unwrap();
    let missed: Vec<&str> = missed
        .iter()
        .map(|fire| fire.schedule_id.as_str())
        .collect();
    assert_eq!(missed, ["sch-after"]);
}

/// When the owner was last there can't be read: counted from now, so
/// Hatchling doesn't pause at once on a spoiled entry, nor stays unpaused
/// for good.
#[test]
fn a_last_seen_that_cant_be_read_counts_from_now() {
    let scratch = scratch("spoiled");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    set(config, AwayAfter::Days(1)).unwrap();
    let store = vault(&config.root, &key).unwrap();
    write_json(&store, SEEN, &"not a time").unwrap();
    assert!(!check(config, &key, at(T0)));
    assert_eq!(last_seen(config, &key), Some(T0));
    assert!(check(config, &key, at(T0 + DAY)));
}

/// A sighting that couldn't be kept isn't counted as kept: the next is
/// written, not held back as too soon.
#[test]
fn a_sighting_not_kept_is_tried_again() {
    let scratch = scratch("unkept");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    std::fs::write(&config.root, b"not a store").unwrap();
    seen(config, &key, at(T0));
    std::fs::remove_file(&config.root).unwrap();
    assert_eq!(last_seen(config, &key), None);
    seen(config, &key, at(T0 + 1));
    assert_eq!(last_seen(config, &key), Some(T0 + 1));
}

/// Kept by a clock that was ahead, when the owner was last there is
/// counted from now, as one unreadable is: Hatchling still pauses once
/// they've been away the setting's days from then.
#[test]
fn a_last_seen_ahead_of_the_clock_counts_from_now() {
    let scratch = scratch("ahead");
    let config = &scratch.config;
    let key = MasterKey::generate().unwrap();
    set(config, AwayAfter::Days(3)).unwrap();
    let store = vault(&config.root, &key).unwrap();
    write_json(&store, SEEN, &Seen { at: T0 + 30 * DAY }).unwrap();
    assert!(!check(config, &key, at(T0)));
    assert_eq!(last_seen(config, &key), Some(T0));
    assert!(check(config, &key, at(T0 + 3 * DAY)));
    // Within the slack, it's kept as it is.
    let scratch = self::scratch("ahead-slack");
    let config = &scratch.config;
    let store = vault(&config.root, &key).unwrap();
    let ahead = T0 + SEEN_EVERY_SECS;
    write_json(&store, SEEN, &Seen { at: ahead }).unwrap();
    assert!(!check(config, &key, at(T0)));
    assert_eq!(last_seen(config, &key), Some(ahead));
}
