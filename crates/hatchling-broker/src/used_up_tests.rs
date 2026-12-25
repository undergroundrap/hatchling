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

/// A broker's settings of its own, its model on `server`. Notes are kept by
/// server, in lists of the test's own (`own_lists`).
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

/// A time holds when it's further away than two minutes, which the agent
/// waits out, and about a day away at most, whichever header gives it
/// ([`ComeBack`] reads them, and its tests say how).
#[test]
fn a_time_worth_waiting_for_is_after_two_minutes_and_within_a_day() {
    let after = |secs: i64| read(&[("Retry-After", &secs.to_string())], b"{}");
    let reset = |secs: i64| {
        let millis = (T0 + secs).saturating_mul(1000).to_string();
        let headers = [
            ("X-RateLimit-Remaining", "0"),
            ("X-RateLimit-Reset", millis.as_str()),
        ];
        read(&headers, b"{}")
    };
    // A clock ten minutes behind has the next midnight that much further.
    for secs in [121, HOUR, 86_400, 87_000] {
        assert_eq!(after(secs), Some(T0 + secs), "{secs}");
        assert_eq!(reset(secs), Some(T0 + secs), "{secs}");
    }
    for secs in [0, 7, 120, 87_001, 30 * 24 * HOUR, i64::MAX] {
        assert_eq!(after(secs), None, "{secs}");
    }
    for secs in [-HOUR, 0, 120, 87_001] {
        assert_eq!(reset(secs), None, "{secs}");
    }
    assert_eq!(after(-HOUR), None);
}

/// With no time there's nothing to hold until, and none is given by an
/// account out of credit, or by any answer but a 429.
#[test]
fn nothing_else_says_until_when() {
    let hour = [("Retry-After", "3600")];
    for status in [200, 401, 402, 503] {
        assert_eq!(of_status(status, &hour, b"{}"), None, "{status}");
    }
    assert_eq!(read(&[], b"{}"), None);
    let spent = br#"{"error":{"code":"insufficient_quota"}}"#;
    assert_eq!(read(&hour, spent), None);
    assert_eq!(read(&hour, b"busy"), Some(T0 + HOUR));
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
    config.scheduler.model_name = Some(String::from("other"));
    is_off(&config, HOUR);
    config.scheduler.model_name = Some(String::from("m"));
    config.scheduler.model_endpoint = Some(String::from("https://until.other.test/v1"));
    is_off(&config, HOUR);
}

/// Of two times the later holds: a limit on a minute's calls, met while a
/// day's are used up, doesn't end that one, sent since or not.
#[test]
fn of_two_times_the_later_holds() {
    let server = of("later.used.test");
    use_up(&server, T0 + HOUR, T0);
    use_up(&server, T0 + 9 * HOUR, T0 + 10);
    turned_away(&server, T0 + HOUR, T0 + 5, T0 + 20);
    use_up(&server, T0 + 300, T0 + 30);
    for later in [300, HOUR, 9 * HOUR - 1] {
        assert!(holds(&server, None, T0 + later), "{later}");
    }
    assert!(!holds(&server, None, T0 + 9 * HOUR));
}

/// Its time is by the clock there was: put back by minutes since the last
/// call was turned away, the note goes, and isn't there when the clock has
/// caught up. A clock set right by seconds leaves it.
#[test]
fn a_clock_put_back_lets_used_up_calls_go() {
    let server = of("put-back.used.test");
    use_up(&server, T0 + 9 * HOUR, T0 - HOUR);
    use_up(&server, T0 + 9 * HOUR, T0);
    assert!(holds(&server, None, T0 - 120), "by seconds");
    assert!(!holds(&server, None, T0 - 121));
    assert!(!holds(&server, None, T0 + 1), "it's gone");
}

/// A call turned away with a time, sent since the key was refused, shows that
/// the key is taken: what waits, waits until then, with no try an hour, and
/// the owner is told that alone. One that was on its way as the key was
/// refused shows nothing.
#[test]
fn calls_used_up_since_the_key_was_refused_show_its_taken() {
    let (config, _dir) = config("key-then", "key-then.used.test");
    let server = of("key-then.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        waits_on(&config.scheduler);
        notice.look(&config, at(second));
        told(&bus)
    };
    crate::model_hold::turned_away(&server, Why::Key, T0, T0);
    assert_eq!(look(T0 + 1).len(), 1);
    turned_away(&server, T0 + 300, T0 - 5, T0 + 5);
    crate::model_hold::turned_away(&server, Why::UsedUp { until: T0 + 300 }, T0, T0 + 6);
    let asked = |second| hold(&config.scheduler, at(second));
    assert_eq!(asked(T0 + HOUR), ModelHold::OneTry, "the key's");
    use_up(&server, T0 + 9 * HOUR, T0 + HOUR);
    assert_eq!(asked(T0 + 3 * HOUR), ModelHold::On, "with no try");
    let said = look(T0 + HOUR + 60);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.last().unwrap().contains("away until"), "{said:?}");
    assert_eq!(asked(T0 + 9 * HOUR), ModelHold::Off);
    let said = look(T0 + 9 * HOUR + 600);
    assert_eq!(said.len(), 3, "one end: {said:?}");
    assert!(said.last().unwrap().contains("were used up can run again"));
    assert_eq!(look(T0 + 10 * HOUR).len(), 3);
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
    // Answered seconds before that, it may be noted out of order. By minutes,
    // the clock was set back since: that answer is the newer.
    crate::model_hold::answered(&server, T0 - 101, T0 - 100);
    assert!(held(T0 + 21), "two minutes");
    crate::model_hold::answered(&server, T0 - 102, T0 - 101);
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
    use_up(&server, T0 + 2 * HOUR, T0);
    crate::model_hold::turned_away(&server, Why::Key, T0 + 60, T0 + 60);
    assert_eq!(asked(T0 + HOUR + 59), ModelHold::On);
    assert_eq!(asked(T0 + HOUR + 60), ModelHold::OneTry, "the key's");
    tried(&config.scheduler, at(T0 + HOUR + 60), Tries::Schedules);
    // Those calls' time is over, and the key is refused still.
    assert_eq!(asked(T0 + 2 * HOUR + 59), ModelHold::On);
    assert_eq!(asked(T0 + 2 * HOUR + 60), ModelHold::OneTry);
    // Used up with a new key: the one before is no longer what's refused.
    key_changed(&config.scheduler, None, at(T0 + 2 * HOUR + 65)).unwrap();
    use_up(&server, T0 + 9 * HOUR, T0 + 2 * HOUR + 70);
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
/// more when it's been over for ten minutes. With no app to tell, it's told
/// once there is one.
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
    // Over five seconds past that, as the last of them said.
    for later in [5, 60, 604] {
        notice.look(&config, at(T0 + 9 * HOUR + later));
        assert_eq!(told(&bus).len(), 1, "{later}: not yet");
    }
    for later in [605, 660] {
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
    let last = T0 + 5 * HOUR;
    crate::model_hold::answered(&server, last, last + 1);
    notice.look(&config, at(last + 600));
    assert_eq!(told(&bus).len(), 1, "not yet");
    notice.look(&config, at(last + 601));
    assert!(told(&bus).get(1).unwrap().ends_with("can run again."));
}

/// A time that's more than an hour later than the one the owner was told is
/// told anew, with that time: whether the calls were taken in between or not,
/// and once an hour at most. One that's later by less isn't, however often it
/// moved on.
#[test]
fn a_time_much_later_than_the_owner_was_told_is_told_anew() {
    let (config, _dir) = config("much-later", "much-later.used.test");
    let server = of("much-later.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        waits_on(&config.scheduler);
        notice.look(&config, at(second));
        told(&bus).len()
    };
    // Until 15:05, and at 15:06 until 10:05 the next day.
    use_up(&server, T0 + HOUR, T0);
    assert_eq!(look(T0 + 1), 1);
    let (again, day) = (T0 + HOUR + 60, T0 + 20 * HOUR);
    use_up(&server, day, again);
    assert_eq!(look(again), 2);
    let zone = hatchling_scheduler::system_zone();
    assert_eq!(
        told(&bus).last().cloned(),
        Some(used_up_words(
            "much-later.used.test:443",
            "m",
            day,
            again,
            zone.as_deref()
        ))
    );
    // A provider that says five minutes later at each answer, up to an hour.
    for time in 1..=12 {
        use_up(&server, day + time * 300, again + time * 600);
        assert_eq!(look(again + time * 600), 2, "{time}");
    }
    let moved = again + 2 * HOUR + 1;
    use_up(&server, day + HOUR + 1, moved);
    assert_eq!(look(moved), 3, "more than an hour later");
    // Much later while it holds, and they were just told.
    use_up(&server, day + 4 * HOUR, moved + 60);
    for later in [60, 1_800, HOUR - 1] {
        assert_eq!(look(moved + later), 3, "{later}");
    }
    assert_eq!(look(moved + HOUR), 4);
    assert_eq!(look(moved + 9 * HOUR), 4, "they know that one");
}

/// A limit that starts over every few minutes, and is met again each time,
/// is told anew once its time is more than an hour later than the owner was
/// told, not each time. Its end is told once nothing has been turned away for
/// ten minutes, and an hour after they were last told: met again before, it's
/// the one they know, and after, it's another.
#[test]
fn a_limit_met_again_as_it_passes_is_not_told_each_time() {
    let (config, _dir) = config("passes", "passes.used.test");
    let server = of("passes.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        notice.look(&config, at(second));
        told(&bus).len()
    };
    let mut before = 0;
    for (time, count) in [1, 1, 1, 1, 2, 2, 2, 2, 3].into_iter().enumerate() {
        let met = T0 + i64::try_from(time).unwrap() * 1_000;
        for passed in [-519, -460, -1] {
            assert_eq!(look(met + passed), before, "{time}: {passed}");
        }
        use_up(&server, met + 480, met);
        waits_on(&config.scheduler);
        assert_eq!(look(met + 1), count, "{time}");
        before = count;
    }
    let (last, heard) = (T0 + 8 * 1_000 + 480, T0 + 8 * 1_000 + 1);
    assert_eq!(look(last + 601), 3, "ten minutes, and not an hour");
    use_up(&server, last + 1_180, last + 700);
    waits_on(&config.scheduler);
    assert_eq!(look(last + 701), 3, "the one they know");
    assert_eq!(look(heard + HOUR - 1), 3);
    assert_eq!(look(heard + HOUR), 4, "over");
    use_up(&server, heard + HOUR + 480, heard + HOUR + 1);
    waits_on(&config.scheduler);
    assert_eq!(look(heard + HOUR + 2), 5, "another");
    // One met long after is another too, though its end couldn't be told.
    use_up(&server, last + 40_000, last + 30_000);
    waits_on(&config.scheduler);
    assert_eq!(look(last + 30_001), 6, "another");
}

/// Answered twice, it's over since the first answer: ten minutes after that
/// one the owner hears of it.
#[test]
fn it_is_over_since_the_first_answer() {
    let (config, _dir) = config("first", "first.used.test");
    let server = of("first.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        notice.look(&config, at(second));
        told(&bus).len()
    };
    use_up(&server, T0 + 9 * HOUR, T0);
    waits_on(&config.scheduler);
    assert_eq!(look(T0 + 1), 1);
    let first = T0 + 2 * HOUR;
    crate::model_hold::answered(&server, first, first);
    crate::model_hold::answered(&server, first + 300, first + 300);
    assert_eq!(look(first + 599), 1);
    assert_eq!(look(first + 600), 2);
}

/// Told by a clock that was far ahead and is right by now, the owner is told
/// anew of what's used up by the right one, and hears that it's over in its
/// time. A clock set right by seconds changes nothing.
#[test]
fn what_was_told_by_a_clock_ahead_is_not_known() {
    for waits in [true, false] {
        let name = if waits { "ahead-1" } else { "ahead-2" };
        let host = format!("{name}.used.test");
        let (config, _dir) = config(name, &host);
        let server = of(&host);
        let bus = app(&config);
        let mut notice = Notice::default();
        let mut look = |second| {
            notice.look(&config, at(second));
            told(&bus).len()
        };
        let ahead = T0 + 1_000 * HOUR;
        use_up(&server, ahead + HOUR, ahead);
        waits_on(&config.scheduler);
        assert_eq!(look(ahead + 1), 1);
        assert_eq!(look(ahead - 100), 1, "by seconds");
        use_up(&server, T0 + 300, T0);
        if waits {
            waits_on(&config.scheduler);
            assert_eq!(look(T0 + 1), 2, "told anew");
            assert_eq!(look(T0 + HOUR), 2);
            assert_eq!(look(T0 + HOUR + 1), 3, "over");
        } else {
            assert_eq!(look(T0 + 1), 1, "nothing waits");
            assert_eq!(look(T0 + 899), 1);
            assert_eq!(look(T0 + 900), 2, "over");
        }
    }
}

/// A run turned away on its last try holds nothing, and what the owner knows
/// of isn't over for them until ten minutes after it all the same.
#[test]
fn a_last_try_turned_away_puts_off_the_end_the_owner_hears() {
    let (config, _dir) = config("alone", "alone.used.test");
    let server = of("alone.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        waits_on(&config.scheduler);
        notice.look(&config, at(second));
        told(&bus).len()
    };
    turned_away_alone(&server, T0 - 60);
    assert!(!holds(&server, None, T0), "nothing's known of it");
    use_up(&server, T0 + HOUR, T0);
    assert_eq!(look(T0 + 1), 1);
    // Before the time, it changes nothing of it.
    turned_away_alone(&server, T0 + 60);
    assert!(holds(&server, None, T0 + HOUR - 1));
    assert_eq!(look(T0 + HOUR + 599), 1);
    turned_away_alone(&server, T0 + HOUR + 599);
    assert!(!holds(&server, None, T0 + HOUR + 599));
    assert_eq!(look(T0 + HOUR + 600), 1);
    assert_eq!(look(T0 + HOUR + 1_198), 1);
    assert_eq!(look(T0 + HOUR + 1_199), 2, "ten minutes after it");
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
    let said = look(T0 + 9 * HOUR + 600);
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

/// A refused key that's taken again is still told of when nothing waited for
/// the calls used up since: once those are over.
#[test]
fn a_keys_end_is_told_after_used_up_calls_nothing_waited_for() {
    let (config, _dir) = config("key-end", "key-end.used.test");
    let server = of("key-end.used.test");
    let bus = app(&config);
    let mut notice = Notice::default();
    let mut look = |second| {
        let _ = hold(&config.scheduler, at(second));
        notice.look(&config, at(second));
        told(&bus)
    };
    crate::model_hold::turned_away(&server, Why::Key, T0, T0);
    waits_on(&config.scheduler);
    assert_eq!(look(T0 + 1).len(), 1);
    key_changed(&config.scheduler, None, at(T0 + HOUR)).unwrap();
    use_up(&server, T0 + 9 * HOUR, T0 + HOUR + 1);
    assert_eq!(look(T0 + HOUR + 2).len(), 1, "nothing can run yet");
    let said = look(T0 + 10 * HOUR);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.last().unwrap().contains("refused Hatchling's key can"));
}

/// An answer that comes just as the time is up isn't what ended it, and two
/// minutes are the most a clock may differ by and still be the same one.
#[test]
fn the_time_given_and_the_clocks_two_minutes_are_to_the_second() {
    let server = of("second.used.test");
    use_up(&server, T0 + HOUR, T0);
    answered(&server, T0 + 1, T0 + HOUR);
    assert_eq!(held_until(&server, None, T0 + HOUR - 1), Some(T0 + HOUR));
    answered(&server, T0 + 1, T0 + HOUR - 1);
    assert_eq!(held_until(&server, None, T0 + HOUR - 1), None);
    let known = Known {
        own: server,
        until: T0 + HOUR,
        at: T0,
    };
    assert!(!known.is_ahead(T0 - 120) && known.is_ahead(T0 - 121));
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

/// A chat message that got no answer for it says the same, until when, and
/// what they can do; and nothing once it's over, or of another model.
#[test]
fn a_chat_message_is_told_until_when_in_the_same_words() {
    let server = of("chat-told.used.test");
    assert_eq!(chat_told(&server, at(T0)), None);
    let until = T0 + 9 * HOUR;
    use_up(&server, until, T0);
    let zone = hatchling_scheduler::system_zone();
    let notice = used_up_words(
        "chat-told.used.test:443",
        "m",
        until,
        T0 + 1,
        zone.as_deref(),
    );
    let (away, _) = notice.split_once(" What runs on its own").unwrap();
    assert!(away.starts_with("chat-told.used.test:443 turns Hatchling's calls to m away until "));
    assert_eq!(
        chat_told(&server, at(T0 + 1)),
        Some(format!(
            "{away} Try again then, or choose another model in Settings if you don't want to wait."
        ))
    );
    assert_eq!(chat_told(&server, at(until)), None);
    let other = Connection::of("https://chat-told.used.test/v1", "other").unwrap();
    assert_eq!(chat_told(&other, at(T0 + 1)), None);
}

/// What's kept is bounded: the connection turned away longest ago goes
/// first, and one that's known takes no other's place. What a test beside this
/// one notes takes none either.
#[test]
fn the_notes_of_used_up_calls_are_bounded() {
    let name = |n: i64| of(&format!("bounded-{n}.used.test"));
    for n in 0..100_i64 {
        use_up(&name(n), n + HOUR, n);
        if n == 50 {
            crate::own_lists::forty_servers_beside();
        }
        let noted = days().contains_key(&name(n));
        assert!(noted && days().len() <= 32, "{n}");
    }
    let kept = (0..100).filter(|n| days().contains_key(&name(*n)));
    assert_eq!(kept.collect::<Vec<_>>(), (68..100).collect::<Vec<_>>());
    // Known, and over: noted anew in its own place.
    use_up(&name(99), 3 * HOUR, 2 * HOUR);
    assert_eq!(days().len(), 32);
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
