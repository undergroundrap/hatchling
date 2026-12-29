//! Scheduled work the agent suggests (v19): put to the owner, and created
//! as theirs only if they approve.
//!
//! The agent can't schedule anything itself: a scheduled run acts later,
//! unattended, under grants, so what runs and when is the owner's to decide.
//! Here the agent proposes, in the vocabulary of `hatchling-broker schedule
//! add`; the broker reads the timing on the owner's clock and shows them
//! when it runs and what it may do, in its own words, and the task as the
//! agent's. Approved, the worker creates it as theirs, with the grants of
//! the session that asked, delivering to the chat.
//!
//! The agent isn't told the date, so a one-time proposal may name its day
//! in words (`today 17:00`, `tomorrow 09:00`), which the broker reads on
//! the owner's clock. A time that has already passed is never put to the
//! owner: the agent hears that, with the time it is now, and can ask again.

use hatchling_core::{ScheduleGrant, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleSpec};
use hatchling_scheduler::{Creator, MAX_TASK_BYTES, Timestamp, Timing};
use hatchling_vault::OpensStores;

use crate::Config;
use crate::approval_board::{ScheduleCreate, board};
use crate::approvals::{Refusal, Requested};
use crate::schedule_ops::{SealedScheduleStore, SideAsk};

/// The channel a proposed schedule delivers to: the owner's chat.
pub const CHANNEL: &str = "local";

/// Puts `task`, to run as `timing` `value` says, which session task
/// `asking` proposes, to the owner, from a session configured by
/// `config`: what the agent is told.
///
/// Its card says what the run had read from
/// outside `before` it asked, when it had.
#[must_use]
pub fn propose(
    (config, key): (&Config, &dyn OpensStores),
    (asking, before): (&str, Option<&str>),
    timing: &str,
    value: &str,
    task: &str,
) -> ScheduleResult {
    let zone = hatchling_scheduler::system_zone().unwrap_or_else(|| String::from("UTC"));
    note_how_it_comes_back((config, key), asking);
    // What it's to do may be put in words of what that chat read (#1494).
    let reads = crate::chat_picks::shown(config, key);
    propose_at(
        config,
        (asking, before, reads.as_deref()),
        (timing, value),
        task,
        Timestamp::now(),
        &zone,
    )
}

/// Notes how the side chat that session task `asking` is of comes back, when
/// that was deleted and a schedule that was kept says so (#1494), or that
/// nothing brings it back, when that's sure: what's asked
/// for is that chat's then, whatever becomes of the schedule. A script is never
/// asked for so: only a chat with the owner there can.
fn note_how_it_comes_back((config, key): (&Config, &dyn OpensStores), asking: &str) {
    let board = board(config);
    let Some(chat) = board.chat_elsewhere(asking) else {
        return;
    };
    let owners = config.scheduler.owners();
    let store = SealedScheduleStore::new(&owners.root, key);
    let (back, is_none_left) = match store.asked_now(&chat) {
        Ok(None) => (None, store.is_all_read()),
        Ok(asked) => (asked.filter(|asked| asked.back.is_some()), false),
        Err(error) => {
            tracing::error!(%error, "whether a deleted chat comes back can't be read: the card of what its run asks for doesn't say");
            (None, false)
        }
    };
    board.comes_back_as(asking, back, is_none_left);
}

/// [`propose`], at `now` on the clock of the time zone `zone`: the chat of
/// `asking` can read `reads` of others, and its run had read from outside
/// `before`, as its card says.
fn propose_at(
    config: &Config,
    (asking, before, reads): (&str, Option<&str>, Option<&str>),
    (timing, value): (&str, &str),
    task: &str,
    now: Timestamp,
    zone: &str,
) -> ScheduleResult {
    if !posts(config) {
        return ScheduleResult::Denied;
    }
    // From a separate chat (WO-082) it's asked for without that chat's memory:
    // what's approved and kept has no more, whatever becomes of the chat.
    let apart = config.is_apart();
    let held = crate::held_grants(config).into_iter().collect();
    let grants = if apart {
        crate::chat_reach::Reach::Separate(crate::chat_picks::Picks::default()).later(held)
    } else {
        held
    };
    let task = task.trim();
    if task.is_empty()
        || task.len() > MAX_TASK_BYTES
        || task.chars().any(|c| c != '\n' && c.is_control())
    {
        return unasked("the task must be some text, at most 4 KiB, with no control characters");
    }
    let Asked { when, words } = match timed((timing, value), (now, zone)) {
        Ok(asked) => asked,
        Err(reason) => return unasked(&reason),
    };
    let now = now.as_second();
    let given = (apart, before, reads);
    let put = board(config).propose_schedule((&when, &words), task, &grants, asking, given, now);
    told(put, words)
}

/// Whether a run may post in the owner's chat, where scheduled work answers:
/// only where the broker has that channel is there a grant for it.
pub(crate) fn posts(config: &Config) -> bool {
    crate::held_grants(config).contains(&ScheduleGrant::ChannelSend {
        channel: String::from(CHANNEL),
    })
}

/// When proposed work runs.
pub(crate) struct Asked {
    /// Its timing.
    pub(crate) when: ScheduleSpec,
    /// That, in words.
    pub(crate) words: String,
}

/// The timing `timing` `value` proposes, read at `now` on the clock of
/// `zone`, or why it can't be: what the agent is told.
pub(crate) fn timed(
    (timing, value): (&str, &str),
    (now, zone): (Timestamp, &str),
) -> Result<Asked, String> {
    let clock = hatchling_scheduler::local_time(now.as_second(), zone).unwrap_or_default();
    let value = if timing == "at" {
        dated(value, now.as_second(), zone)
    } else {
        value.to_owned()
    };
    let when = match crate::schedule_cli::when(&format!("--{timing}"), &value, zone.to_owned()) {
        Ok(when) => when,
        Err(_) if timing == "at" => {
            return Err(format!(
                "at takes \"YYYY-MM-DD HH:MM\", \"today HH:MM\" or \"tomorrow HH:MM\"; it is now {clock} ({zone})"
            ));
        }
        Err(reason) => return Err(reason.replace("--", "")),
    };
    if let Some(reason) = never_runs(&when, now, &clock) {
        return Err(reason);
    }
    let words = crate::schedule_cli::describe(&when);
    Ok(Asked { when, words })
}

/// What the agent is told of a proposal, whose timing is `words`, once it's
/// been `put` to the owner, or wasn't.
pub(crate) fn told(put: Result<Requested, Refusal>, words: String) -> ScheduleResult {
    match put {
        Ok(_) => ScheduleResult::Proposed { when: words },
        Err(refusal) => unasked(match refusal {
            Refusal::Denied => "the owner said no to scheduling this",
            Refusal::Paused => "the owner's approval requests are paused for now",
            Refusal::QueueFull => "too many requests already wait for the owner",
            Refusal::Unfrozen(_) | Refusal::Entropy | Refusal::NotWaiting => {
                tracing::error!(error = %refusal, "a schedule proposal couldn't be put to the owner");
                "it couldn't be put to the owner"
            }
        }),
    }
}

/// `value` for a one-time proposal, with a day named in words made its
/// date on the clock of `zone` at `now`: `today 17:00`, `tomorrow at 9:00`.
/// Anything else is left as it is, for the timing's own reading.
fn dated(value: &str, now: i64, zone: &str) -> String {
    let asked = value.trim().to_ascii_lowercase();
    let on = |word: &str, days: i8| {
        let time = asked.strip_prefix(word)?.trim();
        let time = time.strip_prefix("at ").unwrap_or(time).trim();
        let date = hatchling_scheduler::local_date(now, zone, days)?;
        // `9:00` is read as `09:00`.
        let pad = if time.find(':') == Some(1) { "0" } else { "" };
        Some(format!("{date} {pad}{time}"))
    };
    on("today ", 0)
        .or_else(|| on("tomorrow ", 1))
        .unwrap_or_else(|| value.to_owned())
}

/// Why `when` could never run after `now`, if it couldn't: what the agent
/// is told, with the time it is now (`clock`), so it can ask again.
fn never_runs(when: &ScheduleSpec, now: Timestamp, clock: &str) -> Option<String> {
    let timing = match Timing::parse(when) {
        Ok(timing) => timing,
        Err(ScheduleRefusal::NotInFuture) => {
            return Some(String::from(
                "that time doesn't exist on the owner's clock: the clocks skip it that day",
            ));
        }
        Err(_) => return Some(String::from("that timing can't be read")),
    };
    if timing.next_after(now).is_some() {
        return None;
    }
    Some(match when {
        ScheduleSpec::Once { at, tz } => format!(
            "{} has already passed: it is now {clock} ({tz}). Ask again with a time that is still to come",
            at.replace('T', " ")
        ),
        ScheduleSpec::Cron { .. } => String::from("that timing never comes round"),
    })
}

/// Why an approved schedule wasn't created, in the owner's words.
fn why_not(created: &ScheduleResult, when: &ScheduleSpec) -> String {
    let refused = |reason: ScheduleRefusal| match reason {
        ScheduleRefusal::NotInFuture => format!(
            "its time had already passed ({})",
            crate::schedule_cli::describe(when)
        ),
        ScheduleRefusal::Full => {
            String::from("the schedule list is full. Remove one in Schedule, then ask again")
        }
        ScheduleRefusal::ExceedsGrants
        | ScheduleRefusal::ChannelNotGranted
        | ScheduleRefusal::TooManyGrants => {
            String::from("it asked for more than the chat that proposed it may do")
        }
        ScheduleRefusal::MissingTimezone
        | ScheduleRefusal::UnknownTimezone
        | ScheduleRefusal::InvalidSpec => String::from("its timing can't be read"),
        ScheduleRefusal::BadTask => String::from("its task text can't be used"),
        ScheduleRefusal::UnknownSource
        | ScheduleRefusal::MaxFollowupDepth
        | ScheduleRefusal::FollowupTaken
        | ScheduleRefusal::BadDelay => String::from("the broker refused it"),
    };
    match created {
        ScheduleResult::Refused { reason } => refused(*reason),
        ScheduleResult::Denied => String::from("scheduling is turned off on this broker"),
        ScheduleResult::ScheduleError => String::from(
            "the schedule store couldn't be written. `sudo hatchling-broker doctor` checks it",
        ),
        ScheduleResult::Created { .. }
        | ScheduleResult::Cancelled
        | ScheduleResult::NotFound
        | ScheduleResult::Listed { .. }
        | ScheduleResult::Resolved
        | ScheduleResult::Retried
        | ScheduleResult::Parked { .. }
        | ScheduleResult::HeldHooks { .. }
        | ScheduleResult::Dismissed
        | ScheduleResult::KeepsRunning { .. }
        | ScheduleResult::Proposed { .. }
        | ScheduleResult::Unasked { .. } => String::from("the broker refused it"),
    }
}

pub(crate) fn unasked(reason: &str) -> ScheduleResult {
    ScheduleResult::Unasked {
        reason: reason.to_owned(),
    }
}

/// Creates what the owner approved, `asked`, as theirs, at `now`: a script's
/// schedule for a script (WO-079), and an agent's for anything else. What
/// they're told. `asked_in` is the side chat it was asked in, when it was in
/// one (WO-078), and where it's answered.
///
/// # Errors
///
/// What they're told when the broker refused it.
pub(crate) fn create_asked(
    (config, key): (&Config, &dyn OpensStores),
    asked: &ScheduleCreate,
    asked_in: Option<SideAsk<'_>>,
    now: Timestamp,
) -> Result<String, String> {
    let ScheduleCreate {
        when,
        task,
        grants,
        script,
        from_outside,
        by: _,
    } = asked;
    script.as_ref().map_or_else(
        || {
            let mut noted = config.clone();
            noted.scheduler.asked_from_outside = *from_outside;
            create((&noted, key), when, task, grants, asked_in, now)
        },
        |script| {
            let of = (task.as_str(), asked_in);
            let created = crate::schedule_ops::script::create((config, key), when, of, script, now);
            made(&created, when, task)
        },
    )
}

/// Creates the schedule the owner approved, as theirs, at `now`: what
/// they're told. One asked for in the side chat `asked_in` keeps which
/// (WO-078), and is answered there (#1494).
///
/// # Errors
///
/// What they're told when the broker refused it.
pub fn create(
    (config, key): (&Config, &dyn OpensStores),
    when: &ScheduleSpec,
    task: &str,
    grants: &[ScheduleGrant],
    asked_in: Option<SideAsk<'_>>,
    now: Timestamp,
) -> Result<String, String> {
    let op = ScheduleOp::Create {
        when: when.clone(),
        task: task.to_owned(),
        grants: grants.to_vec(),
        channel: String::from(CHANNEL),
    };
    let mut asked = config.clone();
    asked.scheduler.asked_in = asked_in.map(|asked| asked.chat.to_owned());
    asked.scheduler.asked_apart = asked_in.is_some_and(|asked| asked.apart);
    asked.scheduler.asked_back = asked_in.and_then(|asked| asked.back.cloned());
    let created = crate::schedule_ops::handle_schedule_op(&asked, key, &op, now, Creator::Owner);
    made(&created, when, task)
}

/// What the owner is told of the schedule they approved, `created` or not.
fn made(created: &ScheduleResult, when: &ScheduleSpec, task: &str) -> Result<String, String> {
    if matches!(created, ScheduleResult::Created { .. }) {
        return Ok(format!(
            "Scheduled: “{task}”, {}. It's in Schedule, where you can remove it.",
            crate::schedule_cli::describe(when)
        ));
    }
    tracing::warn!(result = ?created, "an approved schedule wasn't created");
    Err(format!(
        "Approved, but it wasn't scheduled: {}.",
        why_not(created, when)
    ))
}

/// What `grants` let a scheduled run do, in words, for the owner's card: a
/// store's grants as one phrase, where the first of them stood.
#[must_use]
pub fn grants_in_words(grants: &[ScheduleGrant]) -> String {
    let mut phrases: Vec<String> = Vec::new();
    let mut memory: Vec<(String, Vec<&str>, usize)> = Vec::new();
    let mut goals: Option<(bool, usize)> = None;
    for grant in grants {
        match grant {
            ScheduleGrant::ChannelSend { channel } if channel == CHANNEL => {
                phrases.push(String::from("post in your chat"));
            }
            ScheduleGrant::ChannelSend { channel } if channel == crate::feed_page::FEED_PAGE => {
                phrases.push(String::from("post on your Feed page"));
            }
            ScheduleGrant::ChannelSend { channel } if channel == crate::suggestions::IDEAS_PAGE => {
                phrases.push(String::from("suggest ideas on your Ideas page"));
            }
            ScheduleGrant::ChannelSend { channel } => phrases.push(format!("post on {channel}")),
            ScheduleGrant::Egress { destination } => phrases.push(format!("reach {destination}")),
            ScheduleGrant::Vault { action, name } => {
                phrases.push(format!("{action} the secret {name}"));
            }
            ScheduleGrant::Memory { scope, action } => {
                let verb = match action.as_str() {
                    "write" => "remember",
                    "recall" => "recall",
                    "remove" => "forget",
                    "propose" => "ask to remember",
                    other => other,
                };
                if let Some((_, verbs, _)) = memory.iter_mut().find(|(seen, _, _)| seen == scope) {
                    verbs.push(verb);
                } else {
                    memory.push((scope.clone(), vec![verb], phrases.len()));
                    phrases.push(String::new());
                }
            }
            ScheduleGrant::Goals { action } => {
                let keeps = !action.starts_with("query-");
                if let Some((kept, _)) = goals.as_mut() {
                    *kept |= keeps;
                } else {
                    goals = Some((keeps, phrases.len()));
                    phrases.push(String::new());
                }
            }
        }
    }
    for (scope, verbs, at) in memory {
        let about = if scope == "user" {
            String::from("things about you")
        } else {
            format!("{scope} notes")
        };
        if let Some(phrase) = phrases.get_mut(at) {
            *phrase = format!("{} {about}", in_list(&verbs));
        }
    }
    if let Some((keeps, at)) = goals {
        if let Some(phrase) = phrases.get_mut(at) {
            *phrase = String::from(if keeps {
                "keep your goals and their tracking"
            } else {
                "read your goals"
            });
        }
    }
    if phrases.is_empty() {
        return String::from("Nothing beyond answering.");
    }
    let said = phrases.join(", ");
    let mut chars = said.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}.", first.to_uppercase(), chars.as_str())
    })
}

/// `items` as an English list: a, b and c.
fn in_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatchling_core::ui::{Decision, FieldSource, UiEventBody};
    use hatchling_vault::MasterKey;

    /// [`super::propose`], from a run of no side chat: no schedule is read.
    fn propose(
        config: &Config,
        asking: &str,
        timing: &str,
        value: &str,
        task: &str,
    ) -> ScheduleResult {
        let key = MasterKey::generate().unwrap();
        super::propose((config, &key), (asking, None), timing, value, task)
    }

    fn config(name: &str, grants: &[&str]) -> (Config, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-schedule-proposals-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = dir.join("vault");
        config.channels = vec![String::from("local")];
        config.egress.grants = grants.iter().map(|grant| (*grant).to_owned()).collect();
        (config, dir)
    }

    #[test]
    fn a_proposal_is_put_to_the_owner_in_their_words_and_its_own() {
        let (config, dir) = config("card", &["localhost:11434"]);
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        board(&config).attach(std::sync::Arc::clone(&bus));
        let result = propose(
            &config,
            "task-1",
            "daily",
            "07:30",
            "  Stretch for five minutes.  ",
        );
        let when = if let ScheduleResult::Proposed { when } = result {
            Some(when)
        } else {
            None
        }
        .unwrap();
        assert!(when.starts_with("Every day at 07:30 ("), "{when}");
        let card = bus
            .after(None)
            .into_iter()
            .find_map(|event| {
                if let UiEventBody::Confirmation(card) = event.body {
                    Some(card)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(card.summary, "Schedule this?");
        assert_eq!(card.approve.as_deref(), Some("Schedule it"));
        let fields: Vec<(&str, &str, FieldSource)> = card
            .fields
            .iter()
            .map(|field| (field.label.as_str(), field.value.as_str(), field.source))
            .collect();
        assert_eq!(fields.first().map(|f| f.0), Some("When"));
        assert_eq!(fields.first().map(|f| f.1), Some(when.as_str()));
        assert!(fields.iter().any(|f| f.0 == "What it may do"
            && f.1.contains("post in your chat")
            && f.2 == FieldSource::Broker));
        assert_eq!(
            fields.last().map(|f| (f.1, f.2)),
            Some(("Stretch for five minutes.", FieldSource::Agent))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run may post in the chat only where the broker has it: another
    /// channel is no chat.
    #[test]
    fn a_run_posts_only_where_there_is_a_chat() {
        let (mut config, dir) = config("posts", &[]);
        assert!(posts(&config), "it may not");
        config.channels = vec![String::from("elsewhere")];
        assert!(!posts(&config), "another channel was taken for it");
        config.channels.clear();
        assert!(!posts(&config), "there's no channel at all");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Noon on 2026-11-11, UTC.
    fn noon() -> Timestamp {
        "2026-11-11T12:00:00Z".parse().unwrap()
    }

    fn unasked_for(result: ScheduleResult) -> String {
        if let ScheduleResult::Unasked { reason } = result {
            reason
        } else {
            format!("it was not refused: {result:?}")
        }
    }

    /// A day named in words is that day on the owner's clock, whatever the
    /// date is elsewhere; anything else is left for the timing to read.
    #[test]
    fn a_day_named_in_words_is_read_on_the_owners_clock() {
        let now = noon().as_second();
        assert_eq!(dated("tomorrow 09:00", now, "UTC"), "2026-11-12 09:00");
        assert_eq!(dated("  Tomorrow at 9:00 ", now, "UTC"), "2026-11-12 09:00");
        assert_eq!(dated("today 17:30", now, "UTC"), "2026-11-11 17:30");
        assert_eq!(dated("TODAY  at  7:05", now, "UTC"), "2026-11-11 07:05");
        let late = "2026-11-11T23:30:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(
            dated("today 08:00", late.as_second(), "Asia/Tokyo"),
            "2026-11-12 08:00",
            "today is the owner's today"
        );
        for untouched in ["2026-11-20 08:00", "tomorrowish 09:00", "next tuesday"] {
            assert_eq!(dated(untouched, now, "UTC"), untouched);
        }
        assert_eq!(
            dated("tomorrow 09:00", now, "Mars/Olympus"),
            "tomorrow 09:00",
            "no clock to read it on"
        );
    }

    /// A time that can never come is never put to the owner. The agent
    /// hears why, with the time it is now, so it can ask again; a time
    /// still to come is asked, by its date.
    #[test]
    fn a_time_that_has_passed_is_never_put_to_the_owner() {
        let (config, dir) = config("passed", &["localhost:11434"]);
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        board(&config).attach(std::sync::Arc::clone(&bus));
        let ask = |timing: &str, value: &str| {
            propose_at(
                &config,
                ("task-1", None, None),
                (timing, value),
                "Water the plants.",
                noon(),
                "UTC",
            )
        };
        assert_eq!(
            unasked_for(ask("at", "2026-11-05 09:00")),
            "2026-11-05 09:00 has already passed: it is now 2026-11-11 12:00 (UTC). Ask again with a time that is still to come"
        );
        for passed in ["today 09:00", "2026-11-11 12:00"] {
            let reason = unasked_for(ask("at", passed));
            assert!(reason.contains("has already passed"), "{passed}: {reason}");
        }
        assert_eq!(
            unasked_for(ask("at", "next tuesday")),
            "at takes \"YYYY-MM-DD HH:MM\", \"today HH:MM\" or \"tomorrow HH:MM\"; it is now 2026-11-11 12:00 (UTC)"
        );
        assert_eq!(
            unasked_for(ask("cron", "0 0 31 2 *")),
            "that timing never comes round"
        );
        assert_eq!(unasked_for(ask("every", "90m")), "every takes 1m to 59m");
        assert!(
            bus.after(None).is_empty(),
            "a time that can never come was put to the owner"
        );

        assert_eq!(
            ask("at", "tomorrow 09:00"),
            ScheduleResult::Proposed {
                when: String::from("Once, 2026-11-12 at 09:00 (UTC)")
            }
        );
        let card = bus
            .after(None)
            .into_iter()
            .find_map(|event| {
                if let UiEventBody::Confirmation(card) = event.body {
                    Some(card)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            card.fields.first().map(|field| field.value.as_str()),
            Some("Once, 2026-11-12 at 09:00 (UTC)")
        );
        // It waits for the owner until its time, and no longer.
        assert_eq!(card.expires_at.as_deref(), Some("2026-11-12T09:00:00Z"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The card of what a chat that reads others asks to have done later says
    /// what that chat can read (#1494): its run reads none, but the task may be
    /// put in words of it.
    #[test]
    fn its_card_says_what_the_chat_that_asks_can_also_read() {
        let (config, dir) = config("reads", &["localhost:11434"]);
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        board(&config).attach(std::sync::Arc::clone(&bus));
        let taxes = "the chat “Taxes”.";
        for (task, reads) in [("task-1", None), ("task-2", Some(taxes))] {
            let what = format!("Water the plants, says {task}.");
            let every = ("every", "15m");
            let put = propose_at(&config, (task, None, reads), every, &what, noon(), "UTC");
            assert!(matches!(put, ScheduleResult::Proposed { .. }), "{put:?}");
            let UiEventBody::Confirmation(card) = bus.after(None).pop().unwrap().body else {
                unreachable!("no card")
            };
            let of = card.fields.iter();
            let says = of.filter(|field| field.label == "What this chat can also read");
            let says: Vec<_> = says.map(|field| (field.source, &*field.value)).collect();
            let broker = FieldSource::Broker;
            let wanted: Vec<_> = reads.map(|reads| (broker, reads)).into_iter().collect();
            assert_eq!(says, wanted);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The card of what a run asks to have done later says what it had read from
    /// outside before, and the yes is bound to that. Approved, the schedule is
    /// kept as one whose task may hold words from there. One that had read
    /// nothing has no such line, and is the owner's as it is.
    #[test]
    fn its_card_says_what_the_run_had_read_and_its_schedule_keeps_that() {
        use hatchling_scheduler::Store as _;
        let (mut config, dir) = config("before", &["localhost:11434"]);
        config.scheduler.root = dir.join("schedules");
        config.memory.root = dir.join("memory");
        config.memory.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        let board = &board(&config);
        board.attach(std::sync::Arc::clone(&bus));
        let page = "it had read from outside: a page of a.example.";
        let mut digests = Vec::new();
        for (task, before) in [("task-1", None), ("task-2", Some(page))] {
            let every = ("every", "15m");
            let what = "Water the plants.";
            let put = propose_at(&config, (task, before, None), every, what, noon(), "UTC");
            assert!(matches!(put, ScheduleResult::Proposed { .. }), "{put:?}");
            let UiEventBody::Confirmation(card) = bus.after(None).pop().unwrap().body else {
                unreachable!("no card")
            };
            let mut fields = card.fields.iter();
            let says = fields.find(|field| field.label == "Before it asked");
            let says = says.map(|field| (field.source, &*field.value));
            assert_eq!(says, before.map(|before| (FieldSource::Broker, before)));
            let pending = crate::approvals::State::Pending;
            let id = board.approvals().find_run(task, pending, |_| true).unwrap();
            let request = board.approvals().get(&id).unwrap();
            digests.push(request.digest.clone());
            let crate::approval_board::Approved::Schedule(asked) = request.run() else {
                unreachable!("something else is asked")
            };
            create_asked((&config, &key), asked, None, noon()).unwrap();
        }
        assert_ne!(digests.first(), digests.last(), "a yes to one is to both");
        let stored = SealedScheduleStore::new(&config.scheduler.root, &key);
        let mut kept = stored.load().unwrap();
        kept.sort_by_key(|schedule| schedule.from_outside);
        let marks = kept.iter().map(|it| (it.task_shown, it.from_outside));
        assert_eq!(marks.collect::<Vec<_>>(), [(true, false), (true, true)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a separate chat asks to have done later is asked for, approved and
    /// kept without that chat's memory (WO-082), and its card says so. From
    /// one that shares it has what the run has.
    #[test]
    fn from_a_separate_chat_it_is_asked_for_without_its_memory() {
        let (mut config, dir) = config("apart", &["localhost:11434"]);
        let memory = crate::config::MemoryGrant {
            scope: String::from("user"),
            action: crate::config::MemoryAction::Recall,
        };
        config.memory.grants = vec![memory];
        config.goals.grants = vec![crate::config::GoalsAction::QueryGoals];
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        board(&config).attach(std::sync::Arc::clone(&bus));
        let separate = |config: &Config| {
            let mut apart = config.clone();
            apart.memory.own = Some(crate::config::OwnMemory {
                conversation: dir.join("conversation"),
                chat: format!("chat-{:064x}", 1),
            });
            apart
        };
        let apart = separate(&config);
        let asked = |config: &Config, task: &str, what: &str| -> (Vec<ScheduleGrant>, bool) {
            let from = (task, None, None);
            let put = propose_at(config, from, ("every", "15m"), what, noon(), "UTC");
            assert!(matches!(put, ScheduleResult::Proposed { .. }), "{put:?}");
            let of = |run: &crate::approval_board::Approved| {
                if let crate::approval_board::Approved::Schedule(asked) = run {
                    (asked.task == what).then(|| asked.grants.clone())
                } else {
                    None
                }
            };
            let approvals = &board(config);
            let pending = crate::approvals::State::Pending;
            let id = approvals
                .approvals()
                .find_run(task, pending, |run| of(run).is_some())
                .unwrap();
            let request = approvals.approvals().get(&id).unwrap();
            let last = bus.after(None).pop().unwrap();
            let UiEventBody::Confirmation(card) = last.body else {
                unreachable!("no card")
            };
            let says = card.fields.iter().any(|field| {
                field.label == "What it's given"
                    && field
                        .value
                        .ends_with("Nothing remembered in any chat is given to it.")
            });
            (of(request.run()).unwrap(), says)
        };
        let of_the_owner = |grant: &ScheduleGrant| {
            matches!(
                grant,
                ScheduleGrant::Memory { .. } | ScheduleGrant::Goals { .. }
            )
        };
        let (shares, says) = asked(&config, "task-1", "Water the plants.");
        assert_eq!(shares.iter().filter(|one| of_the_owner(one)).count(), 2);
        assert!(!says);
        let (cut, says) = asked(&apart, "task-2", "Feed the cat.");
        assert!(says);
        let rest = shares.into_iter().filter(|grant| !of_the_owner(grant));
        assert_eq!(cut, rest.collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A time the clocks skip is said as that, and a timing that can't be
    /// read as that: neither is called passed.
    #[test]
    fn a_time_that_cannot_run_says_which_way() {
        let once = |at: &str| ScheduleSpec::Once {
            at: at.to_owned(),
            tz: String::from("America/New_York"),
        };
        let early = "2026-03-01T12:00:00Z".parse::<Timestamp>().unwrap();
        // The clocks go forward at 02:00 on 2026-03-08 there.
        assert_eq!(
            never_runs(&once("2026-03-08T02:30"), early, "x").as_deref(),
            Some("that time doesn't exist on the owner's clock: the clocks skip it that day")
        );
        assert_eq!(
            never_runs(&once("the 8th at half two"), early, "x").as_deref(),
            Some("that timing can't be read")
        );
        assert_eq!(never_runs(&once("2026-03-08T03:30"), early, "x"), None);
        assert_eq!(
            never_runs(&once("2026-02-28T03:30"), early, "the clock").as_deref(),
            Some(
                "2026-02-28 03:30 has already passed: it is now the clock (America/New_York). Ask again with a time that is still to come"
            )
        );
    }

    /// An approved schedule that isn't created says why, in the chat.
    #[test]
    fn a_schedule_that_was_not_created_says_why() {
        let when = ScheduleSpec::Once {
            at: String::from("2026-11-05T09:00"),
            tz: String::from("UTC"),
        };
        let refused = |reason| why_not(&ScheduleResult::Refused { reason }, &when);
        assert_eq!(
            refused(ScheduleRefusal::NotInFuture),
            "its time had already passed (Once, 2026-11-05 at 09:00 (UTC))"
        );
        assert!(refused(ScheduleRefusal::Full).contains("the schedule list is full"));
        for more in [
            ScheduleRefusal::ExceedsGrants,
            ScheduleRefusal::ChannelNotGranted,
            ScheduleRefusal::TooManyGrants,
        ] {
            assert!(refused(more).contains("more than the chat that proposed it may do"));
        }
        for unread in [
            ScheduleRefusal::MissingTimezone,
            ScheduleRefusal::UnknownTimezone,
            ScheduleRefusal::InvalidSpec,
        ] {
            assert_eq!(refused(unread), "its timing can't be read");
        }
        assert_eq!(
            refused(ScheduleRefusal::BadTask),
            "its task text can't be used"
        );
        assert_eq!(refused(ScheduleRefusal::BadDelay), "the broker refused it");
        assert_eq!(
            why_not(&ScheduleResult::Denied, &when),
            "scheduling is turned off on this broker"
        );
        assert!(why_not(&ScheduleResult::ScheduleError, &when).contains("schedule store"));
        assert_eq!(
            why_not(&ScheduleResult::Cancelled, &when),
            "the broker refused it"
        );

        // As the owner hears it, for a time that passed while it waited.
        let (mut config, dir) = config("why-not", &["localhost:11434"]);
        config.scheduler.root = dir.join("schedules");
        let key = MasterKey::generate().unwrap();
        let grants: Vec<ScheduleGrant> = crate::held_grants(&config).into_iter().collect();
        assert_eq!(
            create(
                (&config, &key),
                &when,
                "Water the plants.",
                &grants,
                None,
                noon()
            ),
            Err(String::from(
                "Approved, but it wasn't scheduled: its time had already passed (Once, 2026-11-05 at 09:00 (UTC))."
            ))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn approved_it_is_created_as_the_owners_and_listed() {
        let (mut config, dir) = config("create", &["localhost:11434"]);
        let schedules = dir.join("schedules");
        config.scheduler.root = schedules;
        let key = MasterKey::generate().unwrap();
        assert!(matches!(
            propose(&config, "task-1", "every", "15m", "Check the oven."),
            ScheduleResult::Proposed { .. }
        ));
        let board = board(&config);
        let id = board
            .approvals()
            .find_run("task-1", crate::approvals::State::Pending, |run| {
                matches!(run, crate::approval_board::Approved::Schedule(asked) if asked.task == "Check the oven.")
            })
            .unwrap();
        let request = board.approvals().get(&id).unwrap();
        board
            .decide(&id, request.revision, &request.digest, Decision::Approve, 1)
            .unwrap();
        assert_eq!(
            board.next_approved(std::time::Duration::ZERO),
            Some(id.clone())
        );
        let said = crate::approval_board::run_approved(
            &board,
            &id,
            &config,
            &key,
            &crate::Skills::default(),
            None,
            Timestamp::now().as_second(),
        );
        assert!(
            said.starts_with("Scheduled: “Check the oven.”, Every 15 minutes ("),
            "{said}"
        );
        let listed = crate::schedule_ops::handle_schedule_op(
            &config,
            &key,
            &ScheduleOp::List { after: None },
            Timestamp::now(),
            Creator::Owner,
        );
        let ScheduleResult::Listed { schedules, .. } = listed else {
            unreachable_listing(&listed);
            return;
        };
        let tasks: Vec<Option<&str>> = schedules.iter().map(|one| one.task.as_deref()).collect();
        assert_eq!(tasks, [Some("Check the oven.")], "shown as the owner's");
        // A store that refuses: said, and nothing claimed as done.
        let mut broken = config;
        broken.scheduler.root = std::path::PathBuf::new();
        let refused = create(
            (&broken, &key),
            &ScheduleSpec::Cron {
                expr: String::from("*/15 * * * *"),
                tz: String::from("UTC"),
            },
            "x",
            &[],
            None,
            Timestamp::now(),
        );
        assert!(refused.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn unreachable_listing(result: &ScheduleResult) {
        assert!(
            matches!(result, ScheduleResult::Listed { .. }),
            "{result:?}"
        );
    }

    #[test]
    fn what_cant_be_scheduled_is_said_and_never_asked() {
        let (config, dir) = config("refused", &[]);
        for (timing, value, why) in [
            ("daily", "7:30", "takes a time, HH:MM"),
            ("every", "90m", "takes 1m to 59m"),
            ("at", "tomorrow", "takes \"YYYY-MM-DD HH:MM\""),
            ("cron", "* *", "five fields"),
            ("hourly", "1", "isn't a timing"),
        ] {
            let result = propose(&config, "t", timing, value, "x");
            assert!(
                matches!(&result, ScheduleResult::Unasked { reason } if reason.contains(why) && !reason.contains("--")),
                "{timing} {value}: {result:?}"
            );
        }
        for task in ["", "   ", "a\u{7}b", &"x".repeat(MAX_TASK_BYTES + 1)] {
            assert!(matches!(
                propose(&config, "t", "daily", "07:30", task),
                ScheduleResult::Unasked { .. }
            ));
        }
        let mut quiet = config;
        quiet.channels = Vec::new();
        assert_eq!(
            propose(&quiet, "t", "daily", "07:30", "x"),
            ScheduleResult::Denied
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_the_owner_refuses_is_never_asked_again() {
        let (config, dir) = config("deny", &[]);
        assert!(matches!(
            propose(&config, "task-1", "every", "15m", "Check the oven."),
            ScheduleResult::Proposed { .. }
        ));
        let board = board(&config);
        let id = board
            .approvals()
            .find_run("task-1", crate::approvals::State::Pending, |run| {
                matches!(run, crate::approval_board::Approved::Schedule(_))
            })
            .unwrap();
        let request = board.approvals().get(&id).unwrap();
        board
            .decide(&id, request.revision, &request.digest, Decision::Deny, 1)
            .unwrap();
        assert!(matches!(
            propose(&config, "task-2", "every", "15m", "Check the oven."),
            ScheduleResult::Unasked { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the owner refused in a separate chat was refused in that one alone
    /// (WO-082): no other chat is told so, nor is that one told what they
    /// refused elsewhere. The chats that share go by one no.
    #[test]
    fn a_no_in_a_separate_chat_is_said_there_alone() {
        let (config, dir) = config("deny-apart", &[]);
        let board = board(&config);
        let chats = [1, 2, 3].map(|n| format!("chat-{n:064x}"));
        for chat in &chats {
            board.chat_opened(chat);
        }
        let [one, two, shares] = &chats;
        let asks = |at: &str, from: Option<(&String, bool)>, what: &str| {
            let of = from.map(|(chat, apart)| board.of_chat(at, chat).apart(apart));
            let put = propose(&config, at, "every", "15m", what);
            drop(of);
            matches!(put, ScheduleResult::Proposed { .. })
        };
        let refuses = |at: &str| {
            let waits = crate::approvals::State::Pending;
            let id = board.approvals().find_run(at, waits, |_| true).unwrap();
            let request = board.approvals().get(&id).unwrap();
            let (revision, digest) = (request.revision, &request.digest);
            board
                .decide(&id, revision, digest, Decision::Deny, 1)
                .unwrap();
        };
        let (cat, oven) = ("Feed the cat.", "Check the oven.");
        assert!(asks("task-1", Some((one, true)), cat));
        refuses("task-1");
        assert!(
            !asks("task-2", Some((one, true)), cat),
            "it was refused there"
        );
        assert!(asks("task-3", Some((two, true)), cat));
        assert!(asks("task-4", None, cat));
        assert!(asks("task-5", None, oven));
        refuses("task-5");
        assert!(!asks("task-6", Some((shares, false)), oven));
        assert!(asks("task-7", Some((one, true)), oven));
        // A script the same.
        let text = b"print('dry')\n".to_vec();
        let script = crate::approved_script::ProposedScript::read("/workspace/a.py", text);
        let ask = crate::approval_board::ScriptAsk {
            script: &script.unwrap(),
            when: &ScheduleSpec::Cron {
                expr: String::from("0 9 * * *"),
                tz: String::from("UTC"),
            },
            words: "every day at 9:00",
            name: "Rain check",
            before: None,
            reads: None,
            replaced: &[],
        };
        let runs = |at: &str, chat: &String| {
            let of = board.of_chat(at, chat).apart(true);
            let put = board.propose_script(&ask, at, 1);
            drop(of);
            put.is_ok()
        };
        assert!(runs("task-8", one));
        refuses("task-8");
        assert!(!runs("task-9", one) && runs("task-10", two));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grants_read_as_a_sentence() {
        assert_eq!(grants_in_words(&[]), "Nothing beyond answering.");
        let grants = [
            ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            },
            ScheduleGrant::ChannelSend {
                channel: String::from("signal"),
            },
            ScheduleGrant::Egress {
                destination: String::from("localhost:11434"),
            },
            ScheduleGrant::Vault {
                action: String::from("fetch"),
                name: String::from("api-key"),
            },
            ScheduleGrant::Memory {
                scope: String::from("user"),
                action: String::from("recall"),
            },
            ScheduleGrant::Goals {
                action: String::from("query-goals"),
            },
        ];
        assert_eq!(
            grants_in_words(&grants),
            "Post in your chat, post on signal, reach localhost:11434, fetch the secret api-key, recall things about you, read your goals."
        );
        // A store's grants as one phrase, where the first stood: the
        // install's own, in full.
        let memory = |scope: &str, action: &str| ScheduleGrant::Memory {
            scope: scope.to_owned(),
            action: action.to_owned(),
        };
        let goals = |action: &str| ScheduleGrant::Goals {
            action: action.to_owned(),
        };
        let install = [
            ScheduleGrant::Egress {
                destination: String::from("localhost:11434"),
            },
            memory("project", "recall"),
            memory("user", "propose"),
            memory("user", "recall"),
            goals("query-goals"),
            goals("goal-create"),
            memory("user", "write"),
            memory("user", "remove"),
            memory("user", "context-read"),
        ];
        assert_eq!(
            grants_in_words(&install),
            "Reach localhost:11434, recall project notes, ask to remember, recall, remember, forget and context-read things about you, keep your goals and their tracking."
        );
        assert_eq!(in_list(&[]), "");
    }
}
