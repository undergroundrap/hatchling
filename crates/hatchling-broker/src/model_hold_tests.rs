use std::sync::Arc;

use hatchling_core::ui::ChatAuthor;
use hatchling_core::ui::UiEventBody;

use super::*;
use crate::api_stream::Bus;

/// 2026-12-23T14:05:00Z.
const T0: i64 = 1_798_034_700;

/// How long until a run is begun to find out, written out: a wrong constant
/// fails here.
const HOUR: i64 = 3600;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

/// A broker's settings of its own, its model on `server`: notes are kept by
/// server for the whole process, so each test names servers no other does.
fn config(name: &str, server: &str) -> (Config, crate::api_auth::tests::Scratch) {
    let scratch = crate::api_auth::tests::scratch(&format!("model-hold-{name}"));
    let root = scratch.0.join("schedules");
    std::fs::create_dir_all(&root).unwrap();
    let mut config = crate::api_auth::tests::owner_config(Some(&root.to_string_lossy()));
    config.scheduler.model_endpoint = Some(format!("https://{server}/v1"));
    config.scheduler.model_name = Some(String::from("m"));
    // The app's stream is by the vault's place.
    config.vault.root = scratch.0.join("vault");
    std::fs::create_dir_all(config.scheduler.owner_dir()).unwrap();
    (config, scratch)
}

fn of(server: &str) -> Connection {
    Connection::of(&format!("https://{server}/v1"), "m").unwrap()
}

/// A refused key holds what nobody waits for on that connection, and on no
/// other: not another server's, nor another model's on the same one.
#[test]
fn a_refused_key_holds_its_own_connection_alone() {
    let (mut config, _dir) = config("own", "own.refused.test");
    assert_eq!(hold(&config.scheduler, at(T0)), ModelHold::Off);
    turned_away(&of("own.refused.test"), Why::Key, T0, T0);
    assert_eq!(hold(&config.scheduler, at(T0)), ModelHold::On);
    assert_eq!(hold(&config.scheduler, at(T0 + 60)), ModelHold::On);
    config.scheduler.model_name = Some(String::from("other"));
    assert_eq!(hold(&config.scheduler, at(T0 + 60)), ModelHold::Off);
    config.scheduler.model_name = Some(String::from("m"));
    config.scheduler.model_endpoint = Some(String::from("https://own.other.test/v1"));
    assert_eq!(hold(&config.scheduler, at(T0 + 60)), ModelHold::Off);
    config.scheduler.model_endpoint = None;
    assert_eq!(hold(&config.scheduler, at(T0 + 60)), ModelHold::Off);
}

/// One run an hour is begun to find out: an hour after the last refusal, and
/// then an hour after that try, or after its own refusal.
#[test]
fn one_run_an_hour_finds_out() {
    let (config, _dir) = config("hour", "hour.refused.test");
    let server = of("hour.refused.test");
    let asked = |second| hold(&config.scheduler, at(second));
    turned_away(&server, Why::Key, T0, T0);
    turned_away(&server, Why::Key, T0 + 100, T0 + 100);
    assert_eq!(asked(T0 + HOUR), ModelHold::On, "from the last refusal");
    assert_eq!(asked(T0 + 100 + HOUR - 1), ModelHold::On);
    assert_eq!(asked(T0 + 100 + HOUR), ModelHold::OneTry);
    let tried_at = T0 + 100 + HOUR;
    tried(&config.scheduler, at(tried_at), Tries::Schedules);
    assert_eq!(asked(tried_at), ModelHold::On, "one, not each");
    assert_eq!(asked(tried_at + HOUR - 1), ModelHold::On);
    assert_eq!(asked(tried_at + HOUR), ModelHold::OneTry);
    // Refused as this second look was taken: nothing is due for it.
    turned_away(&server, Why::Key, tried_at + 30, tried_at + 30);
    assert_eq!(asked(tried_at + 29), ModelHold::On);
    assert_eq!(asked(tried_at + 30 + HOUR), ModelHold::OneTry);
    // A clock set back by a day doesn't hold it for a day.
    assert_eq!(asked(tried_at - 86_400), ModelHold::OneTry);
}

/// While the background's work waits as well, the tries are taken in turn,
/// the schedules' first. One it has no use for is the schedules'.
#[test]
fn the_background_has_every_other_try() {
    let (config, _dir) = config("turns", "turns.refused.test");
    let scheduler = &config.scheduler;
    turned_away(&of("turns.refused.test"), Why::Key, T0, T0);
    let asked = |second| hold_schedules(scheduler, at(second));
    background_waits(scheduler, true);
    assert_eq!(asked(T0 + HOUR - 1), ModelHold::On);
    assert_eq!(asked(T0 + HOUR), ModelHold::OneTry);
    tried(scheduler, at(T0 + HOUR), Tries::Schedules);
    assert_eq!(asked(T0 + 2 * HOUR), ModelHold::On);
    assert_eq!(hold(scheduler, at(T0 + 2 * HOUR)), ModelHold::OneTry);
    background_waits(scheduler, false);
    assert_eq!(asked(T0 + 2 * HOUR), ModelHold::OneTry, "not lost");
    tried(scheduler, at(T0 + 2 * HOUR), Tries::Background);
    background_waits(scheduler, true);
    assert_eq!(asked(T0 + 3 * HOUR), ModelHold::OneTry);
}

/// A call sent since, and answered, lets it go. One already on its way as
/// another was refused doesn't.
#[test]
fn a_call_answered_since_lets_it_go() {
    let (config, _dir) = config("answered", "answered.refused.test");
    let server = of("answered.refused.test");
    turned_away(&server, Why::Key, T0, T0);
    answered(&server, T0 - 20, T0 + 5);
    assert_eq!(hold(&config.scheduler, at(T0 + 6)), ModelHold::On);
    answered(&of("answered.other.test"), T0 + 10, T0 + 11);
    assert_eq!(hold(&config.scheduler, at(T0 + 12)), ModelHold::On);
    // Sent and answered in the second of the refusal, it may be the older.
    answered(&server, T0, T0);
    assert_eq!(hold(&config.scheduler, at(T0 + 12)), ModelHold::On);
    answered(&server, T0 + 10, T0 + 12);
    assert_eq!(hold(&config.scheduler, at(T0 + 13)), ModelHold::Off);
    // Answered seconds before the refusal, it may be noted out of order. By
    // minutes, the clock was set back since: it's newer.
    turned_away(&server, Why::Key, T0 + 20, T0 + 20);
    answered(&server, T0 - 101, T0 - 100);
    assert_eq!(hold(&config.scheduler, at(T0 + 21)), ModelHold::On);
    answered(&server, T0 - 102, T0 - 101);
    assert_eq!(hold(&config.scheduler, at(T0 + 21)), ModelHold::Off);
    // Why each went is kept for each.
    let other = of("answered.second.test");
    turned_away(&other, Why::Key, T0, T0);
    answered(&other, T0 + 1, T0 + 1);
    assert!(answers().contains_key(&server));
    assert!(answers().contains_key(&other));
}

/// A key the owner changes since lets it go, at the next look; one changed
/// before the refusal was the one refused.
#[test]
fn a_changed_key_lets_it_go() {
    let (config, _dir) = config("changed", "changed.refused.test");
    let server = of("changed.refused.test");
    key_changed(&config.scheduler, None, at(T0 - 5)).unwrap();
    turned_away(&server, Why::Key, T0, T0);
    assert_eq!(hold(&config.scheduler, at(T0 + 1)), ModelHold::On);
    key_changed(&config.scheduler, None, at(T0 + 5)).unwrap();
    assert_eq!(hold(&config.scheduler, at(T0 + 6)), ModelHold::Off);
    // The new one, refused in its turn, holds again.
    turned_away(&server, Why::Key, T0 + 8, T0 + 8);
    assert_eq!(hold(&config.scheduler, at(T0 + 9)), ModelHold::On);
    // A call sent with the key before, answered after the new one was given,
    // is refused for that one.
    key_changed(&config.scheduler, None, at(T0 + 20)).unwrap();
    turned_away(&server, Why::Key, T0 + 15, T0 + 25);
    assert_eq!(hold(&config.scheduler, at(T0 + 26)), ModelHold::Off);
    // Nor does it hide that the new one is refused too.
    turned_away(&server, Why::Key, T0 + 30, T0 + 31);
    turned_away(&server, Why::Key, T0 + 16, T0 + 32);
    assert_eq!(hold(&config.scheduler, at(T0 + 33)), ModelHold::On);
    // One dated later than now lets nothing go, however often it's read.
    key_changed(&config.scheduler, None, at(T0 + 86_400)).unwrap();
    assert_eq!(hold(&config.scheduler, at(T0 + 34)), ModelHold::On);
    // What isn't a time says nothing.
    std::fs::write(config.scheduler.owner_dir().join(KEYS_FILE), "soon").unwrap();
    assert_eq!(hold(&config.scheduler, at(T0 + 35)), ModelHold::On);
    // With no schedules nothing waits, so nothing is written.
    let none = SchedulerConfig::disabled();
    key_changed(&none, None, at(T0)).unwrap();
    // Nor before the broker has made its folder: that isn't a failure.
    std::fs::remove_dir_all(config.scheduler.owner_dir()).unwrap();
    key_changed(&config.scheduler, None, at(T0)).unwrap();
}

/// What runs call is told apart by the model, the server and when a key was
/// last changed, and by nothing else.
#[test]
fn what_runs_call_changes_with_the_model_the_server_and_the_key() {
    let (mut config, _dir) = config("calls", "calls.refused.test");
    let first = runs_call(&config.scheduler);
    turned_away(&of("calls.refused.test"), Why::Key, T0, T0);
    let_go(&config.scheduler);
    assert_eq!(runs_call(&config.scheduler), first);
    config.scheduler.model_name = Some(String::from("other"));
    let model = runs_call(&config.scheduler);
    config.scheduler.model_endpoint = Some(String::from("https://calls.other.test/v1"));
    let server = runs_call(&config.scheduler);
    key_changed(&config.scheduler, None, at(T0)).unwrap();
    let key = runs_call(&config.scheduler);
    key_changed(&config.scheduler, None, at(T0 + 1)).unwrap();
    let again = runs_call(&config.scheduler);
    let all = [first, model, server, key, again.clone()];
    let apart: std::collections::BTreeSet<_> = all.iter().collect();
    assert_eq!(apart.len(), 5, "{all:?}");
    assert_eq!(runs_call(&config.scheduler), again);
}

/// The owner choosing the model or its server lets go what runs call now.
#[test]
fn choosing_the_model_lets_it_go() {
    let (config, _dir) = config("chosen", "chosen.refused.test");
    turned_away(&of("chosen.refused.test"), Why::Key, T0, T0);
    turned_away(&of("chosen.other.test"), Why::Key, T0, T0);
    let_go(&config.scheduler);
    assert_eq!(hold(&config.scheduler, at(T0 + 1)), ModelHold::Off);
    assert!(notes().contains_key(&of("chosen.other.test")));
}

/// A 401 or a 402 refuses the key. A 403 does as an API's own error: one
/// about what was asked, which an agent writes, and a firewall's page don't.
#[test]
fn a_refusal_of_what_was_asked_is_not_of_the_key() {
    for status in [401, 402] {
        assert!(refuses_key(status, b"anything"), "{status}");
    }
    assert!(refuses_key(
        403,
        br#"{"error":{"message":"Key limit exceeded (monthly limit)","code":403}}"#
    ));
    for body in [
        &br#"{"error":{"code":403,"message":"flagged","metadata":{"reasons":["violence"]}}}"#[..],
        br#"{"error":{"code":403,"metadata":{"flagged_input":"the words"}}}"#,
        br#"{"error":"Content violates usage guidelines"}"#,
        br#"{"error":{"code":403,"metadata":{"raw":"no","provider_name":"Other"}}}"#,
        br#"{"error":{"code":403,"metadata":{"raw":"no"}}}"#,
        br#"{"error":{"code":403,"metadata":{"provider_name":"Other"}}}"#,
        br#"{"detail":"forbidden"}"#,
        b"<html>Attention Required</html>",
        b"",
    ] {
        assert!(
            !refuses_key(403, body),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
    for status in [200, 400, 404, 408, 429, 500, 503] {
        assert!(!refuses_key(status, br#"{"error":{}}"#), "{status}");
    }
}

/// What's kept is bounded: the connection refused longest ago goes first. What
/// a test beside this one notes takes no place.
#[test]
fn the_notes_are_bounded() {
    for n in 0..100_i64 {
        let newest = of(&format!("bounded-{n}.test"));
        turned_away(&newest, Why::Key, n, n);
        if n == 50 {
            crate::own_lists::forty_servers_beside();
        }
        let notes = notes();
        assert!(notes.len() <= MAX_NOTES);
        assert!(notes.contains_key(&newest));
        drop(notes);
    }
    let mut notes = notes();
    assert!(!notes.contains_key(&of("bounded-0.test")));
    notes.retain(|connection, _| !connection.destination.starts_with("bounded-"));
    drop(notes);
    for n in 0..100_i64 {
        let newest = of(&format!("bounded-{n}.test"));
        turned_away(&newest, Why::Key, n, n);
        answered(&newest, n + 1, n + 1);
        if n == 50 {
            crate::own_lists::forty_servers_beside();
        }
        let kept = answers().get(&newest).map(|answer| answer.at);
        assert_eq!(kept, Some(n + 1));
        assert!(answers().len() <= MAX_NOTES);
    }
    let mut answers = answers();
    assert!(!answers.contains_key(&of("bounded-0.test")));
    answers.retain(|connection, _| !connection.destination.starts_with("bounded-"));
}

/// What `bus` was told in the chat, as Hatchling.
fn told(bus: &Bus) -> Vec<String> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some(message.text)
            } else {
                None
            }
        })
        .collect()
}

/// The owner is told once a refusal, however many runs it turns away, and
/// once when it's over. With no app to tell, it's told once there is one.
#[test]
fn the_owner_is_told_once_and_once_when_its_over() {
    let (config, _dir) = config("told", "told.refused.test");
    let server = of("told.refused.test");
    let mut notice = Notice::default();
    notice.look(&config, at(T0));
    turned_away(&server, Why::Key, T0, T0);
    notice.look(&config, at(T0 + 1));
    assert_eq!(notice.told, None, "no app was there to tell");
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    for later in 2..6 {
        notice.look(&config, at(T0 + later));
        turned_away(&server, Why::Key, T0 + later, T0 + later);
    }
    let first = told(&bus);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first
            .first()
            .is_some_and(|text| text.starts_with("told.refused.test:443 has refused")),
        "{first:?}"
    );
    answered(&server, T0 + 10, T0 + 11);
    for later in [12, 72, 610] {
        notice.look(&config, at(T0 + later));
        assert_eq!(told(&bus).len(), 1, "not yet");
    }
    notice.look(&config, at(T0 + 611));
    notice.look(&config, at(T0 + 671));
    assert_eq!(
        told(&bus).get(1..).unwrap(),
        ["What waited because told.refused.test:443 refused Hatchling's key can run again."]
    );
    // Refused again, it's another refusal.
    turned_away(&server, Why::Key, T0 + 700, T0 + 700);
    notice.look(&config, at(T0 + 701));
    assert_eq!(told(&bus).len(), 3);
}

/// One run too large for the credit that's left is refused as soon as
/// another's call was answered, time after time: the owner is told once, and
/// once when it stays over. Refused later than that, they're told anew.
#[test]
fn one_run_refused_time_after_time_is_told_once() {
    let (config, _dir) = config("large", "large.refused.test");
    let server = of("large.refused.test");
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = Notice::default();
    turned_away(&server, Why::Key, T0, T0);
    notice.look(&config, at(T0 + 1));
    for hour in 1..4 {
        let again = T0 + hour * HOUR;
        answered(&server, again, again + 1);
        notice.look(&config, at(again + 60));
        // The last second it's still the same.
        turned_away(&server, Why::Key, again + 600, again + 600);
        notice.look(&config, at(again + 660));
        assert_eq!(told(&bus).len(), 1, "{hour}");
    }
    // A new key refused before the broker looked is that one still.
    let changed = T0 + 3 * HOUR + 700;
    key_changed(&config.scheduler, None, at(changed)).unwrap();
    turned_away(&server, Why::Key, changed + 1, changed + 1);
    notice.look(&config, at(changed + 2));
    assert_eq!(told(&bus).len(), 1, "it was never over");
    let last = T0 + 5 * HOUR;
    answered(&server, last, last + 1);
    turned_away(&server, Why::Key, last + 601, last + 601);
    notice.look(&config, at(last + 602));
    let said = told(&bus);
    assert_eq!(said.len(), 2);
    assert!(said.iter().all(|text| text.contains("has refused")));
}

/// What the owner changed themselves is answered at once: a key changed
/// before a call was answered or after, another model, the same one chosen
/// anew, and a new key that's refused too.
#[test]
fn what_the_owner_changed_is_told_at_once() {
    let (mut config, _dir) = config("at-once", "at-once.refused.test");
    let server = of("at-once.refused.test");
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    let mut notice = Notice::default();
    let mut count = |config: &Config, second| {
        notice.look(config, at(second));
        told(&bus).len()
    };
    // Changed while it's refused: gone at the next look, though a call had
    // let it go before.
    turned_away(&server, Why::Key, T0, T0);
    assert_eq!(count(&config, T0 + 1), 1);
    answered(&server, T0 + 10, T0 + 10);
    turned_away(&server, Why::Key, T0 + 20, T0 + 20);
    assert_eq!(count(&config, T0 + 21), 1);
    key_changed(&config.scheduler, None, at(T0 + 30)).unwrap();
    assert_eq!(hold(&config.scheduler, at(T0 + 31)), ModelHold::Off);
    assert_eq!(count(&config, T0 + 31), 2);
    // Changed once a call was answered.
    turned_away(&server, Why::Key, T0 + 100, T0 + 100);
    assert_eq!(count(&config, T0 + 101), 3);
    answered(&server, T0 + 110, T0 + 110);
    assert_eq!(count(&config, T0 + 111), 3);
    key_changed(&config.scheduler, None, at(T0 + 120)).unwrap();
    assert_eq!(count(&config, T0 + 121), 4);
    // The new key is refused too.
    turned_away(&server, Why::Key, T0 + 200, T0 + 200);
    assert_eq!(count(&config, T0 + 201), 5);
    answered(&server, T0 + 210, T0 + 210);
    key_changed(&config.scheduler, None, at(T0 + 220)).unwrap();
    turned_away(&server, Why::Key, T0 + 230, T0 + 230);
    assert_eq!(count(&config, T0 + 231), 6);
    // One dated later than now says nothing.
    answered(&server, T0 + 240, T0 + 240);
    key_changed(&config.scheduler, None, at(T0 + 86_400)).unwrap();
    assert_eq!(count(&config, T0 + 241), 6);
    // The model chosen anew.
    let_go(&config.scheduler);
    assert_eq!(count(&config, T0 + 242), 7);
    // Another model.
    turned_away(&server, Why::Key, T0 + 300, T0 + 300);
    assert_eq!(count(&config, T0 + 301), 8);
    answered(&server, T0 + 310, T0 + 310);
    config.scheduler.model_name = Some(String::from("other"));
    assert_eq!(count(&config, T0 + 311), 9);
    // Changed, and answered before anyone looked.
    config.scheduler.model_name = Some(String::from("m"));
    turned_away(&server, Why::Key, T0 + 400, T0 + 400);
    assert_eq!(count(&config, T0 + 401), 10);
    key_changed(&config.scheduler, None, at(T0 + 410)).unwrap();
    answered(&server, T0 + 415, T0 + 415);
    assert_eq!(count(&config, T0 + 416), 11);
}

/// A refusal over before anyone could be told of it is never told of.
#[test]
fn a_refusal_over_before_it_was_told_is_not_told() {
    let (config, _dir) = config("untold", "untold.refused.test");
    let server = of("untold.refused.test");
    let mut notice = Notice::default();
    turned_away(&server, Why::Key, T0, T0);
    notice.look(&config, at(T0 + 1));
    answered(&server, T0 + 5, T0 + 6);
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(&config).attach(Arc::clone(&bus));
    notice.look(&config, at(T0 + 7));
    assert_eq!(told(&bus), Vec::<String>::new());
}

/// The words, whole: who, since when, what waits, and what to look at.
#[test]
fn the_owners_words_say_who_when_and_what_to_look_at() {
    assert_eq!(
        refused_words("OpenRouter", T0, T0 + 60, Some("America/New_York")),
        "OpenRouter has refused Hatchling's key since 09:05. What runs on its own waits until the key is taken again: what you scheduled, what starts on an event, and keeping your memory. A script you approved needs no model, and still runs. Look at the key, or its spending limit, at OpenRouter. Hatchling tries again once an hour, and at once when you give it a new key. You can go on trying in the chat."
    );
    assert_eq!(
        said_time(T0, T0 + 86_400, Some("America/New_York")),
        "2026-12-23 09:05"
    );
    assert_eq!(said_time(T0, T0, None), "14:05 UTC");
    assert_eq!(said_time(T0, T0, Some("Nowhere/At_All")), "14:05 UTC");
    for (server, who) in [
        ("openrouter.ai", "OpenRouter"),
        ("api.openai.com", "OpenAI"),
        ("api.anthropic.com", "Anthropic"),
        ("models.example", "models.example:443"),
    ] {
        assert_eq!(of(server).who(), who);
    }
}

/// What's logged names the server and the model, and nothing the provider
/// said.
#[test]
fn a_refusal_is_logged_once() {
    let server = of("logged.refused.test");
    let logged = crate::test_log::captured(|| {
        turned_away(&server, Why::Key, T0, T0);
        turned_away(&server, Why::Key, T0 + 1, T0 + 1);
    });
    assert_eq!(
        logged.matches("refuses Hatchling's key").count(),
        1,
        "{logged}"
    );
    assert!(logged.contains("logged.refused.test:443"), "{logged}");
}
