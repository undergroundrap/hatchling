use std::sync::Arc;

use hatchling_core::ui::{ChatAuthor, UiEventBody};
use hatchling_scheduler::ModelHold;

use super::*;
use crate::SchedulerConfig;
use crate::api_stream::Bus;
use crate::model_hold::{Notice, Tries, Why, hold, hold_schedules, key_changed, tried};

/// 2026-12-23T14:05:00Z.
const T0: i64 = 1_798_034_700;

/// The hours of a day, written out: a wrong constant fails here.
const HOUR: i64 = 3600;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

/// A broker's settings of its own, its model on `server`: notes are kept by
/// server for the whole process, so each test names servers no other does.
fn config(name: &str, server: &str) -> (Config, crate::api_auth::tests::Scratch) {
    let scratch = crate::api_auth::tests::scratch(&format!("used-up-{name}"));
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

/// Notes `server`'s calls as used up until `until`, by a call at `second`.
fn use_up(server: &Connection, until: i64, second: i64) {
    crate::model_hold::turned_away(server, Why::UsedUp { until }, second, second);
}

/// What a 429 at [`T0`] with these headers and `body` says.
fn read(headers: &[(&str, &str)], body: &[u8]) -> Option<i64> {
    of_status(429, headers, body)
}

fn of_status(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Option<i64> {
    let headers = headers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
    let response = EgressResponse {
        status,
        headers: headers.collect(),
        body: body.to_vec(),
    };
    until(&response, T0)
}

/// A `Retry-After` is read as seconds or as a date. It holds nothing at two
/// minutes or less, which the agent waits out, past a day, or as anything
/// that isn't a time, and then nothing else is read in its place.
#[test]
fn a_retry_after_says_until_when() {
    let after = |text: &str| read(&[("retry-AFTER", text)], b"{}");
    assert_eq!(after("121"), Some(T0 + 121));
    assert_eq!(after(" 3600 "), Some(T0 + HOUR));
    assert_eq!(after("86400"), Some(T0 + 24 * HOUR));
    // T0 is 14:05:00 on that day, a Wednesday.
    assert_eq!(after("Wed, 23 Dec 2026 15:05:00 GMT"), Some(T0 + HOUR));
    for nothing in [
        "120",
        "0",
        "86401",
        "-3600",
        "+3600",
        "3600.5",
        "3600s",
        "",
        "99999999999999999999999",
        "9223372036854775807",
        "Wed, 23 Dec 2026 14:07:00 GMT",
        "Wed, 23 Dec 2026 13:05:00 GMT",
        "Thu, 24 Dec 2026 14:05:01 GMT",
        "Mon, 23 Dec 2026 15:05:00 GMT",
        "tomorrow",
    ] {
        assert_eq!(after(nothing), None, "{nothing}");
    }
    let millis = (T0 + HOUR).saturating_mul(1000).to_string();
    let both = |after: &str| {
        let headers = [
            ("X-RateLimit-Remaining", "0"),
            ("X-RateLimit-Reset", millis.as_str()),
            ("Retry-After", after),
        ];
        read(&headers, b"{}")
    };
    assert_eq!(both("7200"), Some(T0 + 2 * HOUR), "it's the first read");
    assert_eq!(both("5"), None, "soon is what it says");
    assert_eq!(both("soon"), None);
}

/// `OpenRouter`'s own reset is read, in milliseconds, where nothing remains:
/// never a time in seconds, and never one with calls left.
#[test]
fn openrouters_reset_says_until_when() {
    let said = |remaining: &str, reset: &str| {
        let headers = [
            ("x-ratelimit-limit", "50"),
            ("x-ratelimit-remaining", remaining),
            ("x-ratelimit-reset", reset),
        ];
        read(&headers, b"{}")
    };
    let millis = |second: i64| second.saturating_mul(1000).to_string();
    assert_eq!(said("0", &millis(T0 + 9 * HOUR)), Some(T0 + 9 * HOUR));
    assert_eq!(said("0", "1798038300001"), Some(T0 + HOUR + 1), "not early");
    for (remaining, reset) in [
        ("1", millis(T0 + HOUR)),
        ("", millis(T0 + HOUR)),
        ("0", millis(T0 + 120)),
        ("0", millis(T0 - HOUR)),
        ("0", millis(T0 + 25 * HOUR)),
        ("0", (T0 + HOUR).to_string()),
        ("0", format!("-{}", millis(T0 + HOUR))),
        ("0", String::from("1h")),
        ("0", String::new()),
    ] {
        assert_eq!(said(remaining, &reset), None, "{remaining} {reset}");
    }
    let alone = millis(T0 + HOUR);
    assert_eq!(read(&[("X-RateLimit-Reset", &alone)], b"{}"), None);
    assert_eq!(read(&[("X-RateLimit-Remaining", "0")], b"{}"), None);
}

/// Anthropic's limits say it each for itself: the last to start over, of
/// those with nothing left.
#[test]
fn anthropics_resets_say_until_when() {
    let one = |remaining: &str, reset: &str| {
        let headers = [
            ("anthropic-ratelimit-requests-remaining", remaining),
            ("anthropic-ratelimit-requests-reset", reset),
        ];
        read(&headers, b"{}")
    };
    assert_eq!(one("0", "2026-12-23T15:05:00Z"), Some(T0 + HOUR));
    assert_eq!(one("7", "2026-12-23T15:05:00Z"), None);
    for nothing in ["2026-12-23T14:06:00Z", "2026-12-22T15:05:00Z", "60", ""] {
        assert_eq!(one("0", nothing), None, "{nothing}");
    }
    let headers = [
        ("anthropic-ratelimit-requests-remaining", "3"),
        ("anthropic-ratelimit-requests-reset", "2026-12-23T19:05:00Z"),
        ("anthropic-ratelimit-tokens-remaining", "0"),
        ("anthropic-ratelimit-tokens-reset", "2026-12-23T15:05:00Z"),
        ("anthropic-ratelimit-input-tokens-remaining", "0"),
        (
            "anthropic-ratelimit-input-tokens-reset",
            "2026-12-23T17:05:00Z",
        ),
        ("anthropic-ratelimit-output-tokens-remaining", "0"),
        (
            "anthropic-ratelimit-output-tokens-reset",
            "2026-12-23T16:05:00Z",
        ),
    ];
    assert_eq!(read(&headers, b"{}"), Some(T0 + 3 * HOUR));
}

/// Only a 429 says it, and its body gives no time: not in its words, nor in
/// what another provider said. One that's out of credit isn't over at any
/// time, and one too large isn't looked at.
#[test]
fn nothing_else_says_until_when() {
    let hour = [("Retry-After", "3600")];
    for status in [200, 400, 401, 402, 403, 500, 503, 529] {
        assert_eq!(of_status(status, &hour, b"{}"), None, "{status}");
    }
    assert_eq!(read(&[], b"{}"), None);
    let millis = (T0 + HOUR).saturating_mul(1000);
    let body = format!(
        r#"{{"error":{{"message":"Rate limit exceeded: free-models-per-day. Try again in 3600 seconds","code":429,"metadata":{{"raw":"retry after 3600","provider_name":"Other","headers":{{"Retry-After":"3600","X-RateLimit-Remaining":"0","X-RateLimit-Reset":"{millis}"}}}}}}}}"#
    );
    assert_eq!(read(&[], body.as_bytes()), None);
    for spent in [
        &br#"{"error":{"code":"insufficient_quota"}}"#[..],
        br#"{"error":{"type":"insufficient_quota","code":null}}"#,
    ] {
        assert_eq!(read(&hour, spent), None);
    }
    for other in [&b""[..], b"<html>busy</html>", b"[]"] {
        assert_eq!(read(&hour, other), Some(T0 + HOUR));
    }
    assert_eq!(read(&hour, &[b' '; 65_536]), Some(T0 + HOUR));
    assert_eq!(read(&hour, &[b' '; 65_537]), None);
}

/// Used-up calls hold what nobody waits for on that connection alone, until
/// the time given, with no run begun before that to find out.
#[test]
fn used_up_calls_hold_until_the_time_given() {
    let (mut config, _dir) = config("until", "until.used.test");
    let server = of("until.used.test");
    use_up(&server, T0 + 9 * HOUR, T0);
    for later in [0, 1, HOUR, 2 * HOUR, 8 * HOUR, 9 * HOUR - 1] {
        let now = at(T0 + later);
        assert_eq!(hold(&config.scheduler, now), ModelHold::On, "{later}");
        assert_eq!(hold_schedules(&config.scheduler, now), ModelHold::On);
    }
    let is_off = |config: &Config, later| {
        let now = at(T0 + later);
        assert_eq!(hold(&config.scheduler, now), ModelHold::Off, "{later}");
    };
    is_off(&config, 9 * HOUR);
    is_off(&config, 10 * HOUR);
    // A clock set back by more than a day since doesn't hold it for longer.
    is_off(&config, -16 * HOUR);
    config.scheduler.model_name = Some(String::from("other"));
    is_off(&config, HOUR);
    config.scheduler.model_name = Some(String::from("m"));
    config.scheduler.model_endpoint = Some(String::from("https://until.other.test/v1"));
    is_off(&config, HOUR);
}

/// Of two calls the one sent last knows until when, whichever came back
/// first.
#[test]
fn the_newest_call_says_until_when() {
    let server = of("newest.used.test");
    use_up(&server, T0 + HOUR, T0);
    use_up(&server, T0 + 2 * HOUR, T0 + 10);
    assert!(holds(&server, None, T0 + HOUR));
    turned_away(&server, T0 + HOUR, T0 + 5, T0 + 20);
    assert!(holds(&server, None, T0 + HOUR));
    // Sooner than was said, by one sent since.
    use_up(&server, T0 + HOUR, T0 + 30);
    assert!(!holds(&server, None, T0 + HOUR));
}

/// A call sent since, and answered, lets it go, and one that was on its way
/// doesn't. So does a key changed since, and the owner choosing the model.
#[test]
fn what_lets_a_refused_key_go_lets_used_up_calls_go() {
    let (config, _dir) = config("lets-go", "lets-go.used.test");
    let server = of("lets-go.used.test");
    let until = T0 + 9 * HOUR;
    let held = |second| hold(&config.scheduler, at(second)) == ModelHold::On;
    use_up(&server, until, T0);
    crate::model_hold::answered(&server, T0 - 20, T0 + 5);
    crate::model_hold::answered(&server, T0, T0);
    crate::model_hold::answered(&of("lets-go.other.test"), T0 + 10, T0 + 11);
    assert!(held(T0 + 12), "none of them was sent since");
    crate::model_hold::answered(&server, T0 + 10, T0 + 12);
    assert!(!held(T0 + 13));
    use_up(&server, until, T0 + 20);
    assert!(held(T0 + 21), "used up again");
    // The clock set back since: that answer is the newer.
    crate::model_hold::answered(&server, T0 - 3, T0 - 2);
    assert!(!held(T0 + 21));
    key_changed(&config.scheduler, None, at(T0 + 30)).unwrap();
    use_up(&server, until, T0 + 31);
    assert!(held(T0 + 32), "with the key there is now");
    key_changed(&config.scheduler, None, at(T0 + 9_000)).unwrap();
    assert!(held(T0 + 33), "one dated later says nothing");
    key_changed(&config.scheduler, None, at(T0 + 31)).unwrap();
    assert!(!held(T0 + 33));
    use_up(&server, until, T0 + 40);
    assert!(held(T0 + 41));
    crate::model_hold::let_go(&config.scheduler);
    assert!(!held(T0 + 41));
}

/// A refused key and used-up calls are each known for themselves: the key's
/// hold goes first, its try an hour with it, and neither's end is the
/// other's.
#[test]
fn a_refused_key_goes_first_and_neither_ends_the_other() {
    let (config, _dir) = config("both", "both.used.test");
    let server = of("both.used.test");
    let asked = |second| hold(&config.scheduler, at(second));
    crate::model_hold::turned_away(&server, Why::Key, T0, T0);
    use_up(&server, T0 + 2 * HOUR, T0 + 60);
    assert_eq!(asked(T0 + HOUR - 1), ModelHold::On);
    assert_eq!(asked(T0 + HOUR), ModelHold::OneTry, "the key's");
    tried(&config.scheduler, at(T0 + HOUR), Tries::Schedules);
    // Those calls' time is over, and the key is refused still.
    assert_eq!(asked(T0 + 2 * HOUR - 1), ModelHold::On);
    assert_eq!(asked(T0 + 2 * HOUR), ModelHold::OneTry);
    // Used up with a new key: the one before is no longer what's refused.
    key_changed(&config.scheduler, None, at(T0 + 2 * HOUR + 5)).unwrap();
    use_up(&server, T0 + 9 * HOUR, T0 + 2 * HOUR + 10);
    assert_eq!(asked(T0 + 4 * HOUR), ModelHold::On, "with no try");
    assert_eq!(asked(T0 + 9 * HOUR), ModelHold::Off);
    // One call answered says both are over.
    crate::model_hold::turned_away(&server, Why::Key, T0 + 10 * HOUR, T0 + 10 * HOUR);
    use_up(&server, T0 + 20 * HOUR, T0 + 10 * HOUR);
    crate::model_hold::answered(&server, T0 + 11 * HOUR, T0 + 11 * HOUR);
    assert_eq!(asked(T0 + 11 * HOUR), ModelHold::Off);
}

/// What `bus` was told in the chat, as Hatchling.
fn told(bus: &Bus) -> Vec<String> {
    let said = |body| {
        let UiEventBody::ChatMessage(message) = body else {
            return None;
        };
        (message.author == ChatAuthor::System).then_some(message.text)
    };
    let events = bus.after(None).into_iter();
    events.filter_map(|event| said(event.body)).collect()
}

/// An app that `config`'s owner has open.
fn app(config: &Config) -> Arc<Bus> {
    let bus = Arc::new(Bus::starting_at(1));
    crate::app_stream::stream(config).attach(Arc::clone(&bus));
    bus
}

fn waits_on(scheduler: &SchedulerConfig) {
    crate::model_hold::waits(scheduler);
}

/// The owner is told once something waits, once for all that does, and once
/// more at the time given. With no app to tell, it's told once there is one.
/// An app that's told the same again would show it twice.
#[test]
fn the_owner_is_told_once_something_waits_and_once_its_over() {
    let (config, _dir) = config("told", "told.used.test");
    let server = of("told.used.test");
    let mut notice = Notice::default();
    use_up(&server, T0 + 9 * HOUR, T0);
    waits_on(&config.scheduler);
    notice.look(&config, at(T0 + 60));
    let bus = app(&config);
    assert_eq!(told(&bus), Vec::<String>::new());
    for later in 2..6 {
        waits_on(&config.scheduler);
        notice.look(&config, at(T0 + later * 60));
        use_up(&server, T0 + 9 * HOUR + later, T0 + later * 60);
    }
    let first = told(&bus);
    assert_eq!(first.len(), 1, "{first:?}");
    let begins = "told.used.test:443 turns Hatchling's calls to m away until ";
    assert!(
        first.iter().all(|text| text.starts_with(begins)),
        "{first:?}"
    );
    notice.look(&config, at(T0 + 9 * HOUR));
    assert_eq!(told(&bus).len(), 1, "it still holds");
    for later in [10, 60, 700] {
        notice.look(&config, at(T0 + 9 * HOUR + later));
    }
    assert_eq!(
        told(&bus).get(1..).unwrap(),
        ["What waited because the calls to m at told.used.test:443 were used up can run again."]
    );
    // Used up the next day, it's another time.
    use_up(&server, T0 + 30 * HOUR, T0 + 20 * HOUR);
    notice.look(&config, at(T0 + 20 * HOUR + 60));
    assert_eq!(told(&bus).len(), 2, "nothing has waited for this one");
    waits_on(&config.scheduler);
    notice.look(&config, at(T0 + 20 * HOUR + 120));
    assert_eq!(told(&bus).len(), 3);
}

/// One nothing waited for is never told of, nor its end. No more is one that
/// was over before anyone could be told.
#[test]
fn used_up_calls_nothing_waited_for_are_not_told() {
    let (config, _dir) = config("untold", "untold.used.test");
    let server = of("untold.used.test");
    let mut notice = Notice::default();
    let bus = app(&config);
    use_up(&server, T0 + HOUR, T0);
    for later in [60, HOUR, 2 * HOUR] {
        notice.look(&config, at(T0 + later));
    }
    assert_eq!(told(&bus), Vec::<String>::new());
    let (config, _dir) = self::config("no-app", "no-app.used.test");
    use_up(&of("no-app.used.test"), T0 + HOUR, T0);
    waits_on(&config.scheduler);
    notice.look(&config, at(T0 + 60));
    let bus = app(&config);
    notice.look(&config, at(T0 + 2 * HOUR));
    assert_eq!(told(&bus), Vec::<String>::new());
}

/// Let go by a small call and used up again by the next is what the owner
/// was told of: they hear nothing new, and hear of the end once it stays so.
/// Still used up at the time they were told, they're told until when now.
#[test]
fn used_up_time_after_time_is_told_once() {
    let (config, _dir) = config("again", "again.used.test");
    let server = of("again.used.test");
    let mut notice = Notice::default();
    let bus = app(&config);
    let until = T0 + 9 * HOUR;
    use_up(&server, until, T0);
    waits_on(&config.scheduler);
    notice.look(&config, at(T0 + 1));
    for hour in 1..4 {
        let again = T0 + hour * HOUR;
        crate::model_hold::answered(&server, again, again + 1);
        notice.look(&config, at(again + 600));
        use_up(&server, until, again + 600);
        waits_on(&config.scheduler);
        notice.look(&config, at(again + 660));
        assert_eq!(told(&bus).len(), 1, "{hour}");
    }
    use_up(&server, until + 5 * HOUR, T0 + 5 * HOUR);
    notice.look(&config, at(until - 1));
    assert_eq!(told(&bus).len(), 1, "the time they know isn't over");
    notice.look(&config, at(until));
    notice.look(&config, at(until + 60));
    let said = told(&bus);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().all(|text| text.contains("away until")));
    let last = until + HOUR;
    crate::model_hold::answered(&server, last, last + 1);
    notice.look(&config, at(last + 600));
    assert_eq!(told(&bus).len(), 2, "not yet");
    notice.look(&config, at(last + 601));
    assert!(told(&bus).get(2).unwrap().ends_with("can run again."));
}

/// What the owner changed is answered at once: a new key, though a call had
/// just been answered, and another model. Not while that one's are used up
/// too: then it isn't over.
#[test]
fn what_the_owner_changed_ends_used_up_calls_at_once() {
    let (mut config, _dir) = config("at-once", "at-once.used.test");
    let server = of("at-once.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut count = |config: &Config, second| {
        notice.look(config, at(second));
        told(&bus).len()
    };
    let until = T0 + 9 * HOUR;
    use_up(&server, until, T0);
    waits_on(&config.scheduler);
    assert_eq!(count(&config, T0 + 1), 1);
    crate::model_hold::answered(&server, T0 + 10, T0 + 11);
    assert_eq!(count(&config, T0 + 12), 1);
    key_changed(&config.scheduler, None, at(T0 + 20)).unwrap();
    assert_eq!(hold(&config.scheduler, at(T0 + 21)), ModelHold::Off);
    assert_eq!(count(&config, T0 + 21), 2);
    use_up(&server, until, T0 + 30);
    waits_on(&config.scheduler);
    assert_eq!(count(&config, T0 + 31), 3);
    config.scheduler.model_name = Some(String::from("other"));
    let other = Connection::of("https://at-once.used.test/v1", "other").unwrap();
    use_up(&other, until, T0 + 32);
    assert_eq!(count(&config, T0 + 33), 3, "what waited still does");
    crate::model_hold::let_go(&config.scheduler);
    assert_eq!(count(&config, T0 + 34), 4);
    let said = told(&bus);
    assert!(said.last().unwrap().contains("calls to m at"), "{said:?}");
}

/// Of a refused key and used-up calls the owner hears of the key. Neither is
/// said to be over while the other holds what waited, and the end of the one
/// they know of last is told, once.
#[test]
fn the_end_of_one_is_not_told_while_the_other_holds() {
    let (config, _dir) = config("order", "order.used.test");
    let server = of("order.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        let _ = hold(&config.scheduler, at(second));
        waits_on(&config.scheduler);
        notice.look(&config, at(second));
        told(&bus)
    };
    // Used up, and then the key is refused until after those calls' time.
    use_up(&server, T0 + HOUR, T0);
    assert_eq!(look(T0 + 1).len(), 1);
    crate::model_hold::turned_away(&server, Why::Key, T0 + 60, T0 + 60);
    let said = look(T0 + 61);
    assert_eq!(said.len(), 2);
    assert!(said.last().unwrap().contains("refused Hatchling's key"));
    assert_eq!(look(T0 + HOUR).len(), 2, "the key is refused still");
    // A new key, whose calls are used up as well.
    key_changed(&config.scheduler, None, at(T0 + 2 * HOUR)).unwrap();
    use_up(&server, T0 + 9 * HOUR, T0 + 2 * HOUR + 1);
    let said = look(T0 + 2 * HOUR + 2);
    assert_eq!(said.len(), 3);
    assert!(said.last().unwrap().contains("away until"), "{said:?}");
    let _ = look(T0 + 9 * HOUR);
    let said = look(T0 + 9 * HOUR + 60);
    assert_eq!(said.len(), 4, "one end, not two: {said:?}");
    assert!(said.last().unwrap().contains("were used up can run again"));
    // Refused and used up at once: the key alone.
    let later = T0 + 20 * HOUR;
    crate::model_hold::turned_away(&server, Why::Key, later, later);
    use_up(&server, later + HOUR, later);
    let said = look(later + 1);
    assert_eq!(said.len(), 5);
    assert!(said.last().unwrap().contains("refused Hatchling's key"));
}

/// Used-up calls that were over while the key was refused are told of with
/// the key's end, and not once more after it.
#[test]
fn used_up_calls_over_behind_a_refused_key_have_no_end_of_their_own() {
    let (config, _dir) = config("behind", "behind.used.test");
    let server = of("behind.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        let _ = hold(&config.scheduler, at(second));
        notice.look(&config, at(second));
        told(&bus)
    };
    use_up(&server, T0 + HOUR, T0);
    waits_on(&config.scheduler);
    assert_eq!(look(T0 + 1).len(), 1);
    crate::model_hold::turned_away(&server, Why::Key, T0 + 60, T0 + 60);
    assert_eq!(look(T0 + 61).len(), 2);
    assert_eq!(look(T0 + HOUR + 60).len(), 2);
    key_changed(&config.scheduler, None, at(T0 + 2 * HOUR)).unwrap();
    let said = look(T0 + 2 * HOUR + 1);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said.last().unwrap().contains("refused Hatchling's key can"));
    assert_eq!(look(T0 + 2 * HOUR + 60).len(), 3);
}

/// Each model's used-up calls are told for themselves: another's are news
/// though one's are known, and a call to another says nothing of the one
/// they were told of.
#[test]
fn another_models_used_up_calls_are_told_for_themselves() {
    let (mut config, _dir) = config("another", "another.used.test");
    let mine = of("another.used.test");
    let other = Connection::of("https://another.used.test/v1", "other").unwrap();
    let bus = app(&config);
    let mut notice = Notice::default();
    let until = T0 + 9 * HOUR;
    let mut said = |config: &Config, second| {
        waits_on(&config.scheduler);
        notice.look(config, at(second));
        let told = told(&bus);
        (told.len(), told.last().cloned().unwrap_or_default())
    };
    use_up(&mine, until, T0);
    assert_eq!(said(&config, T0 + 1).0, 1);
    config.scheduler.model_name = Some(String::from("other"));
    use_up(&other, until, T0 + 10);
    let (count, last) = said(&config, T0 + 11);
    assert_eq!(count, 2);
    assert!(last.contains("calls to other away"), "{last}");
    config.scheduler.model_name = Some(String::from("m"));
    assert_eq!(said(&config, T0 + 20).0, 3, "theirs again");
    config.scheduler.model_name = Some(String::from("other"));
    crate::model_hold::answered(&other, T0 + 30, T0 + 31);
    let (count, last) = said(&config, T0 + 32);
    assert_eq!(count, 4);
    assert!(last.contains("calls to m at"), "{last}");
}

/// The words, whole: which model where, until when on the owner's clock and
/// never a minute early, what waits, and what they can do.
#[test]
fn the_owners_words_say_which_model_and_until_when() {
    let zone = Some("America/New_York");
    assert_eq!(
        used_up_words("OpenRouter", "a/b:free", T0 + 5 * HOUR - 59, T0, zone),
        "OpenRouter turns Hatchling's calls to a/b:free away until 14:05: a limit on them is used up. What runs on its own waits until then: what you scheduled, what starts on an event, and keeping your memory. A script you approved needs no model, and still runs. If you don't want to wait, you can choose another model in Settings. You can go on trying in the chat: once a call is answered, what waits can run."
    );
    let next_day = used_up_words("X", "m", T0 + 20 * HOUR, T0, zone);
    assert!(next_day.contains("until 2026-12-24 05:05:"), "{next_day}");
    let unknown = used_up_words("X", "m", T0 + HOUR, T0, None);
    assert!(unknown.contains("until 15:05 UTC:"), "{unknown}");
}

/// What's kept is bounded: the connection turned away longest ago goes
/// first, and one that's known takes no other's place.
#[test]
fn the_notes_of_used_up_calls_are_bounded() {
    // Long ago, so another test's never goes for these.
    let name = |n: i64| of(&format!("bounded-{n}.used.test"));
    for n in 0..100_i64 {
        use_up(&name(n), n + HOUR, n);
        let noted = days().contains_key(&name(n));
        assert!(noted && days().len() <= 32, "{n}");
    }
    let mut held = days();
    assert!(!held.contains_key(&name(0)));
    let before = held.len();
    drop(held);
    // Known, and over: noted anew in its own place.
    use_up(&name(99), 3 * HOUR, 2 * HOUR);
    held = days();
    assert_eq!(held.len(), before);
    held.retain(|connection, _| !connection.destination().starts_with("bounded-"));
}

/// It's logged once, by the server and the model.
#[test]
fn used_up_calls_are_logged_once() {
    let server = of("logged.used.test");
    let logged = crate::test_log::captured(|| {
        use_up(&server, T0 + HOUR, T0);
        use_up(&server, T0 + HOUR, T0 + 1);
    });
    assert_eq!(
        logged.matches("the model's calls are used up").count(),
        1,
        "{logged}"
    );
    assert!(logged.contains("logged.used.test:443"), "{logged}");
}
