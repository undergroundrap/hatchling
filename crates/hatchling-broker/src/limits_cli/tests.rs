use std::cell::RefCell;

use hatchling_core::ui::UsageSpent;

use super::*;

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

const DOLLAR: u64 = 1_000_000;

/// The line at `at` of `lines`, or nothing.
fn line(lines: &[String], at: usize) -> &str {
    lines.get(at).map_or("", String::as_str)
}

/// A report counted, with `limits` set and `spent` used.
fn report(limits: UsageLimits, spent: UsageSpent) -> UsageReport {
    UsageReport {
        counted: true,
        days: Vec::new(),
        models: Vec::new(),
        limits,
        spent,
        prices_of: String::from("2026-12-04"),
        limits_unread: false,
        spent_unread: false,
    }
}

#[test]
fn the_commands_parse_and_nothing_else_does() {
    assert_eq!(parse(&[]), Ok(Command::Show));
    assert_eq!(
        parse(&words("set month-spend 100")),
        Ok(Command::Set {
            limit: Limit::MonthSpend,
            to: 100 * DOLLAR,
            afresh: false
        })
    );
    assert_eq!(
        parse(&words("set day-spend $0")),
        Ok(Command::Set {
            limit: Limit::DaySpend,
            to: 0,
            afresh: false
        })
    );
    assert_eq!(
        parse(&words("set day-tokens 2M")),
        Ok(Command::Set {
            limit: Limit::DayTokens,
            to: 2_000_000,
            afresh: false
        })
    );
    assert_eq!(
        parse(&words("set month-tokens 1,500,000")),
        Ok(Command::Set {
            limit: Limit::MonthTokens,
            to: 1_500_000,
            afresh: false
        })
    );
    assert_eq!(
        parse(&words("clear month-spend")),
        Ok(Command::Clear {
            limit: Limit::MonthSpend,
        })
    );
    assert_eq!(
        parse(&words("clear day-tokens")),
        Ok(Command::Clear {
            limit: Limit::DayTokens,
        })
    );
    for refused in [
        "show",
        "set",
        "set month-spend",
        "set monthly 100",
        "set month-spend 100 200",
        "set month-spend 2M",
        "set month-tokens 0",
        "set day-tokens $5",
        "clear",
        "clear everything",
        "clear month-spend now",
    ] {
        assert!(parse(&words(refused)).is_err(), "{refused:?}");
    }
    // Each refusal says why: a limit it doesn't know is named, and so is
    // what a limit's amount is written as.
    let unknown = parse(&words("clear monthly")).unwrap_err();
    assert!(unknown.contains("no limit called monthly"), "{unknown}");
    let spend = parse(&words("set day-spend lots")).unwrap_err();
    assert!(spend.contains("100 or 12.50"), "{spend}");
    assert!(spend.contains("$1,000,000,000.00"), "{spend}");
    let tokens = parse(&words("set day-tokens 0")).unwrap_err();
    assert!(tokens.contains("2000000 or 2M"), "{tokens}");
    assert!(tokens.contains("1,000,000,000,000,000"), "{tokens}");
}

/// Dollars are read as the app reads them.
#[test]
fn an_amount_in_dollars_is_read_as_the_app_reads_it() {
    for (text, micro) in [
        ("100", Some(100 * DOLLAR)),
        ("$12.50", Some(12_500_000)),
        (" 7 ", Some(7 * DOLLAR)),
        ("0", Some(0)),
        ("$0.000001", Some(1)),
        ("0.123456", Some(123_456)),
        ("1,234.5", Some(1_234_500_000)),
        ("12,345,678", Some(12_345_678 * DOLLAR)),
        ("1000000000", Some(MAX_LIMIT_MICRO_USD)),
        ("1,000,000,000", Some(MAX_LIMIT_MICRO_USD)),
        // Past the most the broker keeps.
        ("1000000000.000001", None),
        ("18446744073709551616", None),
        // Commas only between thousands: `12,50` isn't $1,250.
        ("12,50", None),
        ("1,2345", None),
        (",100", None),
        ("1234,567", None),
        ("1,", None),
        // Up to six decimals, at least one after a point.
        ("1.1234567", None),
        ("1.", None),
        (".5", None),
        ("", None),
        ("$", None),
        ("$$1", None),
        ("1$", None),
        ("-1", None),
        ("+1", None),
        ("1 000", None),
        ("1e3", None),
        ("1.2.3", None),
    ] {
        assert_eq!(parse_dollars(text), micro, "{text:?}");
    }
}

/// Both ends of a connection, each giving up on a read after five
/// seconds, so a test that would wait forever fails instead.
fn pair() -> (UnixStream, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    for end in [&client, &server] {
        end.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    }
    (client, server)
}

/// Tokens are read as the app reads them.
#[test]
fn a_number_of_tokens_is_read_as_the_app_reads_it() {
    for (text, tokens) in [
        ("2000000", Some(2_000_000)),
        ("2M", Some(2_000_000)),
        ("2m", Some(2_000_000)),
        ("1.5k", Some(1_500)),
        ("2,000,000", Some(2_000_000)),
        ("1_000", Some(1_000)),
        ("1 000", Some(1_000)),
        ("3B", Some(3_000_000_000)),
        ("1", Some(1)),
        // A fraction rounds to the nearest token, half up.
        ("1.5", Some(2)),
        ("1.4", Some(1)),
        ("0.5", Some(1)),
        ("1.0005k", Some(1_001)),
        ("1.00049k", Some(1_000)),
        ("1000000b", Some(MAX_LIMIT_TOKENS)),
        // Eighteen decimals at most.
        ("1.000000000000000000", Some(1)),
        ("1.500000000000000000k", Some(1_500)),
        // At least a token, and no more than the broker keeps.
        ("0", None),
        ("0.4", None),
        ("1000001b", None),
        ("999999999999999999999999999999999999999999", None),
        ("", None),
        ("k", None),
        ("1.k", None),
        (".5k", None),
        ("1.2.3", None),
        ("-5", None),
        ("1e6", None),
        ("2kb", None),
        ("$5", None),
        ("1.0000000000000000001", None),
    ] {
        assert_eq!(parse_tokens(text), tokens, "{text:?}");
    }
}

#[test]
fn the_report_shows_each_limit_against_what_was_used() {
    let shown = describe(&report(
        UsageLimits {
            daily_tokens: None,
            monthly_tokens: Some(2_000_000),
            daily_spend_micro_usd: Some(0),
            monthly_spend_micro_usd: Some(100 * DOLLAR),
        },
        UsageSpent {
            today: 12_345,
            month: 1_234_567,
            month_of: String::from("2026-12"),
            cost_today_micro_usd: 0,
            cost_month_micro_usd: 12_345_678,
        },
    ));
    assert_eq!(
        shown,
        [
            "Spend today:       $0.00, limit $0, no paid calls",
            "Spend this month:  $12.35, limit $100",
            "Tokens today:      12,345, no limit",
            "Tokens this month: 1,234,567, limit 2,000,000",
            "This month is 2026-12. A day turns at midnight and a month on the 1st, on this machine's clock.",
            "Costs are at the providers' list prices of 2026-12-04.",
        ]
    );
}

#[test]
fn a_limit_reached_is_said_and_one_not_reached_isnt() {
    let said = |limits: UsageLimits| {
        let lines = describe(&report(
            limits,
            UsageSpent {
                today: 500,
                month: 900,
                month_of: String::new(),
                cost_today_micro_usd: 5 * DOLLAR,
                cost_month_micro_usd: 9 * DOLLAR,
            },
        ));
        (
            lines.iter().any(|line| line.starts_with("A spend limit")),
            lines.iter().any(|line| line.starts_with("A token limit")),
            lines.iter().any(|line| line.starts_with("This month is")),
        )
    };
    let none = UsageLimits::default();
    assert_eq!(said(none), (false, false, false));
    // A $0 limit is said as no paid calls, not as one reached that turns.
    assert_eq!(
        said(UsageLimits {
            daily_spend_micro_usd: Some(0),
            monthly_spend_micro_usd: Some(0),
            ..none
        }),
        (false, false, false)
    );
    // Reached at the limit itself, as the broker refuses there.
    assert_eq!(
        said(UsageLimits {
            daily_spend_micro_usd: Some(5 * DOLLAR),
            ..none
        }),
        (true, false, false)
    );
    assert_eq!(
        said(UsageLimits {
            daily_spend_micro_usd: Some(5 * DOLLAR + 1),
            ..none
        }),
        (false, false, false)
    );
    assert_eq!(
        said(UsageLimits {
            monthly_spend_micro_usd: Some(9 * DOLLAR),
            ..none
        }),
        (true, false, false)
    );
    assert_eq!(
        said(UsageLimits {
            daily_tokens: Some(500),
            ..none
        }),
        (false, true, false)
    );
    assert_eq!(
        said(UsageLimits {
            daily_tokens: Some(501),
            monthly_tokens: Some(901),
            ..none
        }),
        (false, false, false)
    );
    assert_eq!(
        said(UsageLimits {
            monthly_tokens: Some(900),
            ..none
        }),
        (false, true, false)
    );
}

#[test]
fn a_broker_that_counts_nothing_says_so_and_has_no_prices_date_left_out() {
    let mut off = report(UsageLimits::default(), UsageSpent::default());
    off.counted = false;
    let shown = describe(&off);
    assert_eq!(shown.len(), 1);
    assert!(line(&shown, 0).contains("scheduling is off"), "{shown:?}");
    let mut undated = report(UsageLimits::default(), UsageSpent::default());
    undated.prices_of = String::new();
    assert!(
        !describe(&undated)
            .iter()
            .any(|line| line.starts_with("Costs are"))
    );
}

/// A broker that answers each action from `answers` in turn, keeping
/// what it was asked.
struct Broker {
    answers: RefCell<Vec<UiActionResult>>,
    asked: RefCell<Vec<UiAction>>,
}

impl Broker {
    fn new(mut answers: Vec<UiActionResult>) -> Self {
        answers.reverse();
        Self {
            answers: RefCell::new(answers),
            asked: RefCell::new(Vec::new()),
        }
    }

    fn ask(&self, action: UiAction) -> Result<UiActionResult, String> {
        self.asked.borrow_mut().push(action);
        self.answers
            .borrow_mut()
            .pop()
            .ok_or_else(|| String::from("asked once too often"))
    }
}

const fn usage(report: UsageReport) -> UiActionResult {
    UiActionResult::Usage { usage: report }
}

const SET: UsageLimits = UsageLimits {
    daily_tokens: Some(50_000),
    monthly_tokens: None,
    daily_spend_micro_usd: Some(5 * DOLLAR),
    monthly_spend_micro_usd: Some(100 * DOLLAR),
};

#[test]
fn showing_reads_once_and_changes_nothing() {
    let broker = Broker::new(vec![usage(report(SET, UsageSpent::default()))]);
    let lines = run(Command::Show, |action| broker.ask(action)).unwrap();
    assert_eq!(*broker.asked.borrow(), [UiAction::ReadUsage {}]);
    assert_eq!(line(&lines, 1), "Spend this month:  $0.00, limit $100");
}

#[test]
fn a_change_sends_the_limits_read_with_only_its_own_changed() {
    let changes = [
        (
            Command::Set {
                limit: Limit::MonthSpend,
                to: 20 * DOLLAR,
                afresh: false,
            },
            UsageLimits {
                monthly_spend_micro_usd: Some(20 * DOLLAR),
                ..SET
            },
            "The monthly spend limit is now $20.",
        ),
        (
            Command::Set {
                limit: Limit::DaySpend,
                to: 0,
                afresh: false,
            },
            UsageLimits {
                daily_spend_micro_usd: Some(0),
                ..SET
            },
            "The daily spend limit is now $0: Hatchling makes no paid model call.",
        ),
        (
            Command::Set {
                limit: Limit::MonthTokens,
                to: 3_000_000,
                afresh: false,
            },
            UsageLimits {
                monthly_tokens: Some(3_000_000),
                ..SET
            },
            "The monthly token limit is now 3,000,000 tokens.",
        ),
        (
            Command::Clear {
                limit: Limit::DayTokens,
            },
            UsageLimits {
                daily_tokens: None,
                ..SET
            },
            "The daily token limit is cleared.",
        ),
        (
            Command::Clear {
                limit: Limit::DaySpend,
            },
            UsageLimits {
                daily_spend_micro_usd: None,
                ..SET
            },
            "The daily spend limit is cleared.",
        ),
    ];
    for (command, sent, said) in changes {
        // The broker answers with the limits as they then stand.
        let broker = Broker::new(vec![
            usage(report(SET, UsageSpent::default())),
            usage(report(sent, UsageSpent::default())),
        ]);
        let lines = run(command, |action| broker.ask(action)).unwrap();
        assert_eq!(
            *broker.asked.borrow(),
            [
                UiAction::ReadUsage {},
                UiAction::SetUsageLimits { limits: sent }
            ],
            "{command:?}"
        );
        assert_eq!(line(&lines, 0), said);
        // Then the report as it now stands.
        assert!(line(&lines, 1).starts_with("Spend today:"), "{lines:?}");
    }
}

/// What's said is what the broker kept, not what was asked.
#[test]
fn what_was_set_is_said_from_the_brokers_answer() {
    let broker = Broker::new(vec![
        usage(report(SET, UsageSpent::default())),
        usage(report(
            UsageLimits {
                monthly_spend_micro_usd: Some(7 * DOLLAR),
                ..SET
            },
            UsageSpent::default(),
        )),
    ]);
    let lines = run(
        Command::Set {
            limit: Limit::MonthSpend,
            to: 20 * DOLLAR,
            afresh: false,
        },
        |action| broker.ask(action),
    )
    .unwrap();
    assert_eq!(line(&lines, 0), "The monthly spend limit is now $7.");

    // A token limit kept at 0 is said in tokens, not as no paid calls.
    let broker = Broker::new(vec![
        usage(report(SET, UsageSpent::default())),
        usage(report(
            UsageLimits {
                daily_tokens: Some(0),
                ..SET
            },
            UsageSpent::default(),
        )),
    ]);
    let lines = run(
        Command::Set {
            limit: Limit::DayTokens,
            to: 5,
            afresh: false,
        },
        |action| broker.ask(action),
    )
    .unwrap();
    assert_eq!(line(&lines, 0), "The daily token limit is now 0 tokens.");
}

#[test]
fn nothing_is_set_where_nothing_is_counted_or_the_broker_refuses() {
    let mut off = report(SET, UsageSpent::default());
    off.counted = false;
    let broker = Broker::new(vec![usage(off)]);
    let refused = run(
        Command::Clear {
            limit: Limit::DaySpend,
        },
        |action| broker.ask(action),
    );
    assert!(refused.is_err_and(|why| why.contains("scheduling is off")));
    assert_eq!(*broker.asked.borrow(), [UiAction::ReadUsage {}]);

    for (reason, words) in [
        (ActionRefusal::NotGranted, "run this as Hatchling's owner"),
        (ActionRefusal::BadRequest, "doesn't keep a limit like that"),
        (ActionRefusal::Unavailable, "its log says why"),
    ] {
        let broker = Broker::new(vec![
            usage(report(SET, UsageSpent::default())),
            UiActionResult::Refused { reason },
        ]);
        let refused = run(
            Command::Set {
                limit: Limit::DaySpend,
                to: DOLLAR,
                afresh: false,
            },
            |action| broker.ask(action),
        );
        assert!(refused.is_err_and(|why| why.contains(words)), "{reason:?}");
        // Refused when read, nothing is sent after.
        let broker = Broker::new(vec![UiActionResult::Refused { reason }]);
        assert!(run(Command::Show, |action| broker.ask(action)).is_err());
        assert_eq!(*broker.asked.borrow(), [UiAction::ReadUsage {}]);
    }
    let broker = Broker::new(vec![UiActionResult::Model {
        model: hatchling_core::ui::ModelState::default(),
    }]);
    assert!(
        run(Command::Show, |action| broker.ask(action))
            .is_err_and(|why| why.contains("something else"))
    );
}

/// The broker on the far end of a socket pair: says hello, then answers
/// each action in turn from `results`, after a stray answer to another
/// request, and hands back what it was asked.
fn broker_answering(
    results: Vec<UiActionResult>,
) -> (UnixStream, std::thread::JoinHandle<Vec<UiAction>>) {
    let (client, server) = pair();
    let handle = std::thread::spawn(move || {
        let read = |stream: &UnixStream| -> Option<UiRequest> {
            serde_json::from_slice(&read_frame(stream).ok()?).ok()
        };
        let send = |stream: &UnixStream, response: &UiResponse| {
            let _ = write_frame(stream, &serde_json::to_vec(response).unwrap_or_default());
        };
        let mut asked = Vec::new();
        let Some(UiRequest::Hello { client, .. }) = read(&server) else {
            return asked;
        };
        assert_eq!(client, "hatchling-broker limits");
        send(
            &server,
            &UiResponse::Welcome {
                schema_version: UI_SCHEMA_VERSION,
                session_protocol: hatchling_core::PROTOCOL_VERSION,
                grants: Vec::new(),
                kept_to: None,
            },
        );
        // A stray answer before each: to another request, then again to
        // the one before, which a request reusing its id would take.
        let mut before = String::from("another");
        for result in results {
            let Some(UiRequest::Action { request_id, action }) = read(&server) else {
                return asked;
            };
            asked.push(action);
            send(
                &server,
                &UiResponse::ActionResult {
                    request_id: before.clone(),
                    result: UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted,
                    },
                },
            );
            let stray = UiResponse::ActionPart {
                request_id: std::mem::replace(&mut before, request_id.clone()),
                result: result.clone(),
            };
            send(&server, &stray);
            for frame in crate::api::answer_frames(request_id, result) {
                send(&server, &frame);
            }
        }
        asked
    });
    (client, handle)
}

#[test]
fn a_change_reads_and_sets_on_one_connection_and_takes_its_own_answers() {
    let set = UsageLimits {
        monthly_spend_micro_usd: None,
        ..SET
    };
    let (client, broker) = broker_answering(vec![
        usage(report(SET, UsageSpent::default())),
        usage(report(set, UsageSpent::default())),
    ]);
    let mut session = Session::open(&client).unwrap();
    let lines = run(
        Command::Clear {
            limit: Limit::MonthSpend,
        },
        |action| session.ask(action),
    )
    .unwrap();
    assert_eq!(line(&lines, 0), "The monthly spend limit is cleared.");
    assert_eq!(
        broker.join().unwrap(),
        [
            UiAction::ReadUsage {},
            UiAction::SetUsageLimits { limits: set }
        ]
    );
}

/// An answer that came in parts is taken whole, and another request's part
/// isn't taken for its own.
#[test]
fn an_answer_in_parts_is_put_together() {
    let model = hatchling_core::ui::UsageModel {
        model: "m".repeat(100),
        calls: 1,
        input_tokens: 2,
        output_tokens: 3,
        cached_tokens: 0,
        cost_micro_usd: 0,
        unlisted: false,
    };
    let long = usage(UsageReport {
        models: vec![model; 1000],
        ..report(SET, UsageSpent::default())
    });
    assert!(crate::api::answer_frames(String::new(), long.clone()).len() > 1);
    let (client, broker) = broker_answering(vec![long.clone(), long.clone()]);
    let mut session = Session::open(&client).unwrap();
    for _ in 0..2 {
        assert_eq!(session.ask(UiAction::ReadUsage {}).as_ref(), Ok(&long));
    }
    assert_eq!(broker.join().unwrap().len(), 2);
}

#[test]
fn a_broker_that_wont_say_hello_or_hangs_up_is_said_plainly() {
    let (client, server) = pair();
    let handle = std::thread::spawn(move || {
        let _ = read_frame(&server);
        let refuse = UiResponse::Incompatible {
            frontend: 0,
            backend: 1,
            message: String::from("update the app"),
        };
        let _ = write_frame(&server, &serde_json::to_vec(&refuse).unwrap_or_default());
    });
    assert_eq!(
        Session::open(&client).err(),
        Some(String::from("update the app"))
    );
    let _ = handle.join();

    // Gone before the hello: it can't be sent, or isn't answered.
    let (client, server) = pair();
    drop(server);
    let why = Session::open(&client).err().unwrap_or_default();
    assert!(
        why.contains("couldn't reach the broker") || why.contains("closed the connection"),
        "{why}"
    );

    // A hello answered, then the line goes quiet once asked.
    let (client, server) = pair();
    let handle = std::thread::spawn(move || {
        let _ = read_frame(&server);
        let welcome = UiResponse::Welcome {
            schema_version: UI_SCHEMA_VERSION,
            session_protocol: hatchling_core::PROTOCOL_VERSION,
            grants: Vec::new(),
            kept_to: None,
        };
        let _ = write_frame(&server, &serde_json::to_vec(&welcome).unwrap_or_default());
        let _ = read_frame(&server);
    });
    let mut session = Session::open(&client).unwrap();
    // It hung up, so that's what's said, not that it took too long.
    let why = session.ask(UiAction::ReadUsage {}).unwrap_err();
    assert!(why.contains("the broker closed the connection"), "{why}");
    let _ = handle.join();
}

#[test]
fn a_broker_out_of_reach_is_said_with_where_it_was_looked_for() {
    let missing = std::env::temp_dir().join(format!(
        "hatchling-limits-missing-{}.sock",
        std::process::id()
    ));
    let why = run_at(&missing, Command::Show, ANSWER_TIMEOUT).unwrap_err();
    assert!(why.contains("can't reach Hatchling's API at"), "{why}");
    assert!(why.contains("HATCHLING_API_SOCKET"), "{why}");
}

/// A broker that takes the connection and never answers is given up on
/// within the time allowed.
#[test]
fn a_broker_that_never_answers_is_given_up_on() {
    let dir = std::env::temp_dir().join(format!("hatchling-limits-quiet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("api.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let (given_up, told) = std::sync::mpsc::channel::<()>();
    let held = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = read_frame(&stream);
        // Held open until the command has given up, or ten seconds.
        let _ = told.recv_timeout(Duration::from_secs(10));
        drop(stream);
    });
    let since = std::time::Instant::now();
    let why = run_at(&path, Command::Show, Duration::from_millis(300)).unwrap_err();
    let waited = since.elapsed();
    let _ = given_up.send(());
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    assert!(why.contains("the broker didn't answer in time"), "{why}");
    held.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A limit is shown as it was set, never rounded up; what's spent is
/// shown in whole cents, rounded up.
#[test]
fn a_limit_is_shown_as_set_and_what_was_spent_rounded_up() {
    for (micro, text) in [
        (0, "$0"),
        (100 * DOLLAR, "$100"),
        (12_500_000, "$12.50"),
        (12_345_000, "$12.345"),
        (1_000, "$0.001"),
        (1, "$0.000001"),
        (1_234_567 * DOLLAR + 10_000, "$1,234,567.01"),
        (MAX_LIMIT_MICRO_USD, "$1,000,000,000"),
    ] {
        assert_eq!(limit_dollars(micro), text, "{micro}");
    }
    let lines = describe(&report(
        UsageLimits {
            daily_spend_micro_usd: Some(1_000),
            monthly_spend_micro_usd: Some(12_345_000),
            ..UsageLimits::default()
        },
        UsageSpent {
            cost_today_micro_usd: 1,
            ..UsageSpent::default()
        },
    ));
    assert_eq!(line(&lines, 0), "Spend today:       $0.01, limit $0.001");
    assert_eq!(line(&lines, 1), "Spend this month:  $0.00, limit $12.345");
    let broker = Broker::new(vec![
        usage(report(SET, UsageSpent::default())),
        usage(report(
            UsageLimits {
                daily_spend_micro_usd: Some(1_000),
                ..SET
            },
            UsageSpent::default(),
        )),
    ]);
    let lines = run(
        Command::Set {
            limit: Limit::DaySpend,
            to: 1_000,
            afresh: false,
        },
        |action| broker.ask(action),
    )
    .unwrap();
    assert_eq!(line(&lines, 0), "The daily spend limit is now $0.001.");
}

/// A set whose answer doesn't come says it may have been made.
#[test]
fn a_set_unanswered_says_it_may_have_been_made() {
    let broker = Broker::new(vec![usage(report(SET, UsageSpent::default()))]);
    let why = run(
        Command::Clear {
            limit: Limit::DaySpend,
        },
        |action| broker.ask(action),
    )
    .unwrap_err();
    assert!(why.contains("may or may not have been made"), "{why}");
    // A read unanswered changed nothing, and says nothing of it.
    let broker = Broker::new(Vec::new());
    let why = run(Command::Show, |action| broker.ask(action)).unwrap_err();
    assert!(!why.contains("may or may not"), "{why}");
}

#[test]
fn afresh_is_read_after_a_change_and_nowhere_else() {
    assert_eq!(
        parse(&words("set day-spend 5 --afresh")),
        Ok(Command::Set {
            limit: Limit::DaySpend,
            to: 5 * DOLLAR,
            afresh: true
        })
    );
    // Clearing limits that couldn't be read would lift every hold.
    let clear = parse(&words("clear month-tokens --afresh")).unwrap_err();
    assert!(clear.starts_with("clear doesn't take --afresh"), "{clear}");
    for refused in [
        "--afresh",
        "--afresh clear day-spend",
        "set --afresh day-spend 5",
        "set day-spend --afresh 5",
        "set day-spend 5 --afresh --afresh",
        "clear --afresh day-spend",
    ] {
        assert!(parse(&words(refused)).is_err(), "{refused:?}");
    }
}

/// A report of [`SET`], with something spent, whose limits or count
/// couldn't be read.
fn unread(limits_unread: bool, spent_unread: bool) -> UsageReport {
    UsageReport {
        limits_unread,
        spent_unread,
        ..report(
            SET,
            UsageSpent {
                today: 7,
                month: 9,
                month_of: String::from("2026-12"),
                cost_today_micro_usd: DOLLAR,
                cost_month_micro_usd: 2 * DOLLAR,
            },
        )
    }
}

#[test]
fn what_couldnt_be_read_is_said_never_as_none_or_nothing() {
    let shown = describe(&unread(true, false));
    assert_eq!(
        shown.get(..4),
        Some(
            &[
                "Spend today:       $1.00, limit couldn't be read",
                "Spend this month:  $2.00, limit couldn't be read",
                "Tokens today:      7, limit couldn't be read",
                "Tokens this month: 9, limit couldn't be read",
            ]
            .map(String::from)[..]
        )
    );
    assert!(
        shown.iter().any(|line| line.starts_with(
            "Your limits couldn't be read, so Hatchling makes no model call until they can."
        ) && line.contains("journalctl -u hatchling")
            && line.contains("--afresh")),
        "{shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|line| line.starts_with("What's been counted")),
        "{shown:?}"
    );
    let shown = describe(&unread(false, true));
    assert_eq!(
        shown.get(..4),
        Some(
            &[
                "Spend today:       couldn't be read, limit $5",
                "Spend this month:  couldn't be read, limit $100",
                "Tokens today:      couldn't be read, limit 50,000",
                "Tokens this month: couldn't be read, no limit",
            ]
            .map(String::from)[..]
        )
    );
    assert!(
        shown.iter().any(|line| line
            .starts_with("What's been counted this month couldn't all be read")
            && line.contains("journalctl -u hatchling")),
        "{shown:?}"
    );
    assert!(
        !shown.iter().any(|line| line.starts_with("Your limits")),
        "{shown:?}"
    );
    // Read whole, as before: nothing of it.
    let shown = describe(&unread(false, false));
    assert!(
        !shown.iter().any(|line| line.contains("couldn't")),
        "{shown:?}"
    );
}

#[test]
fn limits_that_couldnt_be_read_are_never_sent_back() {
    // Without --afresh nothing is set, and the owner is told how.
    for command in [
        Command::Set {
            limit: Limit::DayTokens,
            to: 5,
            afresh: false,
        },
        Command::Clear {
            limit: Limit::DaySpend,
        },
    ] {
        let broker = Broker::new(vec![usage(unread(true, false))]);
        let refused = run(command, |action| broker.ask(action)).unwrap_err();
        assert_eq!(
            *broker.asked.borrow(),
            [UiAction::ReadUsage {}],
            "{command:?}"
        );
        assert!(
            refused.starts_with("your limits couldn't be read, so nothing changed"),
            "{refused}"
        );
        assert!(refused.contains("--afresh"), "{refused}");
    }
    // With it, that one alone is sent: never what the report showed, even
    // from a broker that showed some.
    let sent = UsageLimits {
        daily_tokens: Some(5),
        ..UsageLimits::default()
    };
    let broker = Broker::new(vec![
        usage(unread(true, false)),
        usage(report(sent, UsageSpent::default())),
    ]);
    let lines = run(
        Command::Set {
            limit: Limit::DayTokens,
            to: 5,
            afresh: true,
        },
        |action| broker.ask(action),
    )
    .unwrap();
    assert_eq!(
        *broker.asked.borrow(),
        [
            UiAction::ReadUsage {},
            UiAction::SetUsageLimits { limits: sent }
        ]
    );
    assert_eq!(line(&lines, 0), "The daily token limit is now 5 tokens.");
    assert_eq!(
        line(&lines, 1),
        "Your limits couldn't be read, so they're set afresh: any other limit is none until you set it."
    );
    assert!(line(&lines, 2).starts_with("Spend today:"), "{lines:?}");
    // Limits that read are kept, --afresh or not, and a count that couldn't
    // be read doesn't stop a change.
    for read in [report(SET, UsageSpent::default()), unread(false, true)] {
        let sent = UsageLimits {
            daily_tokens: Some(5),
            ..SET
        };
        let broker = Broker::new(vec![
            usage(read),
            usage(report(sent, UsageSpent::default())),
        ]);
        let lines = run(
            Command::Set {
                limit: Limit::DayTokens,
                to: 5,
                afresh: true,
            },
            |action| broker.ask(action),
        )
        .unwrap();
        assert_eq!(
            *broker.asked.borrow(),
            [
                UiAction::ReadUsage {},
                UiAction::SetUsageLimits { limits: sent }
            ]
        );
        assert!(line(&lines, 1).starts_with("Spend today:"), "{lines:?}");
    }
}
