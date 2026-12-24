use std::cell::{Cell, RefCell};

use super::*;

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// The owner's yes, to every switch asked: in the shape `run` asks in.
#[allow(clippy::unnecessary_wraps)]
const fn yes(_: &[String], _: &str) -> Result<bool, String> {
    Ok(true)
}

fn server(label: &str, name: &str, endpoint: &str) -> ModelServer {
    ModelServer {
        label: Some(label.to_owned()),
        endpoint: Some(endpoint.to_owned()),
        name: Some(name.to_owned()),
    }
}

/// Three servers set up, with `in_use` the one in use.
fn three(in_use: &str) -> ModelState {
    let servers = vec![
        server("first", "qwen3.5:9b", "http://localhost:11434/v1"),
        server("other", "nemotron", "https://openrouter.ai/api/v1"),
        server(
            "anthropic",
            "claude-opus-5-5",
            "https://api.anthropic.com/v1",
        ),
    ];
    let current = servers
        .iter()
        .find(|server| server.label.as_deref() == Some(in_use))
        .cloned()
        .unwrap_or_default();
    ModelState {
        endpoint: current.endpoint,
        configured: current.name,
        switched: in_use != "first",
        servers,
        server: Some(in_use.to_owned()),
        ..ModelState::default()
    }
}

#[test]
fn the_commands_parse_and_nothing_else_does() {
    assert_eq!(parse(&[]), Ok(Command::List));
    assert_eq!(
        parse(&words("use anthropic")),
        Ok(Command::Use(String::from("anthropic")))
    );
    for wrong in ["list", "use", "use a b", "switch anthropic"] {
        assert!(parse(&words(wrong)).is_err(), "{wrong}");
    }
}

/// Each server is a line, by name, the one in use marked; with none
/// listed, it says why there may be none and where to read how to add
/// more.
#[test]
fn the_servers_are_listed_by_name() {
    assert_eq!(
        describe(&three("anthropic")),
        [
            "  first: qwen3.5:9b at http://localhost:11434/v1",
            "  other: nemotron at https://openrouter.ai/api/v1",
            "* anthropic: claude-opus-5-5 at https://api.anthropic.com/v1 (in use)",
        ]
    );
    let mut chosen = three("first");
    chosen.chosen = Some(String::from("gemma4:12b"));
    assert_eq!(
        describe(&chosen).last().map(String::as_str),
        Some("You chose gemma4:12b on the server in use.")
    );
    let one = ModelState {
        endpoint: Some(String::from("http://localhost:11434/v1")),
        configured: Some(String::from("qwen3.5:9b")),
        ..ModelState::default()
    };
    let said = describe(&one);
    assert_eq!(
        said.first().map(String::as_str),
        Some("Hatchling uses qwen3.5:9b at http://localhost:11434/v1.")
    );
    // The broker lists none with one server, and with scheduling off.
    assert!(
        said.get(1)
            .is_some_and(|line| line.contains("only one is set up, or scheduling is off")),
        "{said:?}"
    );
    assert_eq!(
        describe(&ModelState::default()).first().map(String::as_str),
        Some("No model server is set up.")
    );
    // A server the broker sends without its parts still makes a line.
    let bare = ModelState {
        servers: vec![ModelServer::default()],
        ..ModelState::default()
    };
    assert_eq!(describe(&bare), ["  ?: no model set at no server set"]);
}

/// What a terminal would act on, from the operator's settings, is printed
/// escaped, never as it is.
#[test]
fn a_setting_is_never_printed_for_the_terminal_to_act_on() {
    let mut odd = three("first");
    let wiped = "qwen\u{1b}[2J\u{7}";
    odd.servers = vec![server("first", wiped, "http://localhost:11434/v1\r")];
    odd.chosen = Some(String::from(wiped));
    let lines = describe(&odd);
    assert!(
        lines.iter().all(|line| !line.chars().any(char::is_control)),
        "{lines:?}"
    );
    assert!(lines.concat().contains("qwen\\u{1b}[2J"), "{lines:?}");
    let alone = ModelState {
        endpoint: Some(String::from("http://localhost:11434/v1\r")),
        configured: Some(String::from(wiped)),
        ..ModelState::default()
    };
    assert!(
        describe(&alone)
            .iter()
            .all(|line| !line.chars().any(char::is_control))
    );
    assert_eq!(plain("qwen3.5:9b"), "qwen3.5:9b");
}

/// `use` reads the model, says where the owner's words would go, and on
/// their yes switches by name, to the server where they were told it is.
#[test]
fn use_switches_by_name_on_the_owners_yes() {
    let asked = RefCell::new(Vec::new());
    let shown = RefCell::new(Vec::new());
    let lines = run(
        Command::Use(String::from("anthropic")),
        |action| {
            asked.borrow_mut().push(action.clone());
            Ok(UiActionResult::Model {
                model: if matches!(action, UiAction::SwitchModelServer { .. }) {
                    three("anthropic")
                } else {
                    three("first")
                },
            })
        },
        |lines, question| {
            shown.borrow_mut().extend(lines.iter().cloned());
            shown.borrow_mut().push(question.to_owned());
            Ok(true)
        },
    )
    .unwrap();
    let shown = shown.into_inner();
    assert!(
        shown.first().is_some_and(|line| line
            .contains("go to https://api.anthropic.com/v1 for claude-opus-5-5 to answer")),
        "{shown:?}"
    );
    assert_eq!(
        shown.last().map(String::as_str),
        Some("Switch to anthropic?")
    );
    assert_eq!(
        asked.into_inner(),
        [
            UiAction::ReadModel {},
            UiAction::SwitchModelServer {
                other: true,
                server: Some(String::from("anthropic")),
                endpoint: Some(String::from("https://api.anthropic.com/v1")),
            },
        ]
    );
    assert_eq!(
        lines.first().map(String::as_str),
        Some("Hatchling uses anthropic from your next message: claude-opus-5-5.")
    );
    // Back to the first is no other.
    let asked = RefCell::new(Vec::new());
    run(
        Command::Use(String::from("first")),
        |action| {
            asked.borrow_mut().push(action);
            Ok(UiActionResult::Model {
                model: three("other"),
            })
        },
        yes,
    )
    .unwrap();
    assert_eq!(
        asked.into_inner().last(),
        Some(&UiAction::SwitchModelServer {
            other: false,
            server: Some(String::from("first")),
            endpoint: Some(String::from("http://localhost:11434/v1")),
        })
    );
}

/// Going from a model that costs nothing to one that's charged for, the
/// question says a spend limit comes with it; between two that are, or to
/// one that isn't, it doesn't (#1465).
#[test]
fn the_question_says_a_limit_comes_with_a_paid_model() {
    let says = |in_use: &str, chosen: Option<&str>, to: &str| {
        let mut now = three(in_use);
        now.chosen = chosen.map(String::from);
        let target = now
            .servers
            .iter()
            .find(|server| server.label.as_deref() == Some(to))
            .unwrap();
        asked(&now, target).iter().any(|line| {
            line.contains("costs money") && line.contains("$100.00 a month is set first")
        })
    };
    assert!(says("first", None, "anthropic"));
    assert!(says("other", Some("nemotron:free"), "anthropic"));
    assert!(!says("other", None, "anthropic"));
    assert!(!says("anthropic", None, "first"));
}

/// Without the owner's yes nothing is switched, and they're told so; an
/// answer that can't be read switches nothing either.
#[test]
fn no_yes_switches_nothing() {
    let switches = Cell::new(0);
    let ask = |action: UiAction| {
        if matches!(action, UiAction::SwitchModelServer { .. }) {
            switches.set(switches.get() + 1);
        }
        Ok(UiActionResult::Model {
            model: three("first"),
        })
    };
    let why = run(Command::Use(String::from("other")), ask, |_, _| Ok(false)).unwrap_err();
    assert_eq!(why, "not switched: Hatchling uses first as it did");
    let why = run(Command::Use(String::from("other")), ask, |_, _| {
        Err(String::from("can't read the answer"))
    })
    .unwrap_err();
    assert_eq!(why, "can't read the answer");
    assert_eq!(switches.get(), 0);
}

/// The yes is the word typed on a line of its own, read from a bounded
/// line; the question follows what it asks about.
#[test]
fn only_yes_is_a_yes() {
    for (typed, answer) in [
        ("yes\n", true),
        ("  yes  \n", true),
        ("no\n", false),
        ("YES\n", false),
        ("yes please\n", false),
        ("", false),
    ] {
        let mut out = Vec::new();
        let said = confirm_from(
            &[String::from("Words go to a.example.")],
            "Switch to a?",
            &mut typed.as_bytes(),
            &mut out,
        );
        assert_eq!(said, Ok(answer), "{typed:?}");
        assert_eq!(
            String::from_utf8_lossy(&out),
            "Words go to a.example.\nSwitch to a? Type yes to switch: "
        );
    }
    let long = format!("{}yes\n", " ".repeat(64));
    assert_eq!(
        confirm_from(&[], "Switch?", &mut long.as_bytes(), &mut Vec::new()),
        Ok(false)
    );
}

/// Nothing is switched, or asked, to a server that isn't there, or with
/// none listed, or to the one in use; listing switches nothing.
#[test]
fn only_a_server_set_up_is_switched_to() {
    let switches = RefCell::new(0);
    let ask = |model: ModelState| {
        let switches = &switches;
        move |action: UiAction| {
            if matches!(action, UiAction::SwitchModelServer { .. }) {
                *switches.borrow_mut() += 1;
            }
            Ok(UiActionResult::Model {
                model: model.clone(),
            })
        }
    };
    let asked = Cell::new(0);
    let confirm = |_: &[String], _: &str| {
        asked.set(asked.get() + 1);
        Ok(true)
    };
    let why = run(
        Command::Use(String::from("gemini")),
        ask(three("first")),
        confirm,
    )
    .unwrap_err();
    assert!(why.contains("no server is named \"gemini\""), "{why}");
    let why = run(
        Command::Use(String::from("other")),
        ask(ModelState::default()),
        confirm,
    )
    .unwrap_err();
    assert!(
        why.contains("no server is listed") && why.contains("scheduling is off"),
        "{why}"
    );
    let lines = run(
        Command::Use(String::from("other")),
        ask(three("other")),
        confirm,
    )
    .unwrap();
    assert_eq!(
        lines.first().map(String::as_str),
        Some("Hatchling already uses other.")
    );
    let lines = run(Command::List, ask(three("first")), confirm).unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(switches.into_inner(), 0);
    assert_eq!(asked.get(), 0);
}

/// Each refusal is said for what it means; a switch that wasn't answered
/// may or may not have been made.
#[test]
fn a_refusal_says_why() {
    let refused = |reason| model_of(UiActionResult::Refused { reason }).unwrap_err();
    assert!(refused(ActionRefusal::BadRequest).contains("no server by that name"));
    assert!(refused(ActionRefusal::Unavailable).contains("doctor"));
    assert!(refused(ActionRefusal::NotGranted).contains("owner"));
    assert!(refused(ActionRefusal::NotConnected).contains("owner"));
    assert!(
        model_of(UiActionResult::MessageAccepted {
            message_id: String::from("m-1")
        })
        .unwrap_err()
        .contains("something else")
    );
    let why = run(
        Command::Use(String::from("other")),
        |action| {
            if matches!(action, UiAction::SwitchModelServer { .. }) {
                Err(String::from("the broker went away"))
            } else {
                Ok(UiActionResult::Model {
                    model: three("first"),
                })
            }
        },
        yes,
    )
    .unwrap_err();
    assert!(
        why.starts_with("the broker went away. The switch may or may not"),
        "{why}"
    );
}

#[test]
fn a_broker_that_isnt_there_is_said_so() {
    let missing = std::env::temp_dir().join(format!(
        "hatchling-models-missing-{}.sock",
        std::process::id()
    ));
    let why = run_at(&missing, Command::List, ANSWER_TIMEOUT).unwrap_err();
    assert!(why.starts_with("can't reach Hatchling's API at"), "{why}");
}
