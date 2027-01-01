use std::collections::VecDeque;

use hatchling_core::ModelReasoning;
use hatchling_loop::tool::ToolOutput;
use hatchling_loop::{Error as LoopError, Model as _};
use serde_json::json;

use super::*;
use crate::provider::{ChatCompletionsProvider, ProviderConfig};
use crate::transport::{Transport, TransportError};

const OPENROUTER: &str = "https://openrouter.ai/api/v1";

/// A transport that answers each request with the next of its replies, or
/// a status, and keeps what it was sent.
#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<Result<Vec<u8>, u16>>>,
    sent: Mutex<Vec<Vec<u8>>>,
}

impl Script {
    fn of(replies: Vec<Result<Value, u16>>) -> Self {
        let replies = replies
            .into_iter()
            .map(|reply| reply.map(|reply| reply.to_string().into_bytes()));
        Self {
            replies: Mutex::new(replies.collect()),
            sent: Mutex::new(Vec::new()),
        }
    }

    /// The `at`-th request, as its bytes.
    fn bytes(&self, at: usize) -> Vec<u8> {
        self.sent.lock().unwrap().get(at).cloned().unwrap()
    }

    /// The `at`-th request's messages.
    fn messages(&self, at: usize) -> Vec<Value> {
        let body: Value = serde_json::from_slice(&self.bytes(at)).unwrap();
        body.get("messages").unwrap().as_array().unwrap().clone()
    }

    /// The thinking on each of the `at`-th request's tool-call turns.
    fn thinking(&self, at: usize) -> Vec<Option<Value>> {
        self.messages(at)
            .iter()
            .filter(|message| message.get("tool_calls").is_some())
            .map(|message| message.get(THINKING_PARTS).cloned())
            .collect()
    }
}

impl Transport for &Script {
    fn post(
        &self,
        _destination: &str,
        _path: &str,
        _headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.sent.lock().unwrap().push(body.to_vec());
        let next = self.replies.lock().unwrap().pop_front();
        match next {
            Some(Ok(reply)) => Ok(reply),
            Some(Err(status)) => Err(TransportError::HttpStatus(status)),
            None => Err(TransportError::Failed(String::from("no more replies"))),
        }
    }
}

fn provider_at<'s>(
    endpoint: &str,
    window: Option<u32>,
    script: &'s Script,
) -> ChatCompletionsProvider<&'s Script> {
    let config = ProviderConfig {
        endpoint: endpoint.to_owned(),
        model: String::from("anthropic/claude-test"),
        bearer: None,
        context_window: window,
    };
    ChatCompletionsProvider::new(config, script).unwrap()
}

fn tools() -> Vec<ToolDescription> {
    vec![ToolDescription {
        name: String::from("read"),
        description: String::from("Reads a file."),
        parameters_schema: json!({"type": "object"}),
    }]
}

/// Signed thinking that says `text`.
fn signed(text: &str) -> Value {
    json!({"type": "reasoning.text", "text": text, "signature": format!("sig of {text}"),
           "format": "anthropic-claude-v1", "index": 0, "id": null})
}

/// A reply that calls `read` once for each of `ids`, on a place named as
/// it is, with `parts`.
fn calling(ids: &[&str], parts: &Value) -> Value {
    let calls: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": id, "type": "function", "function": {"name": "read", "arguments": format!("{{\"at\":\"{id}\"}}")}}))
        .collect();
    json!({"choices": [{"finish_reason": "tool_calls", "message": {
        "role": "assistant", "content": null, "reasoning": "as text", "tool_calls": calls,
        "reasoning_details": parts,
    }}]})
}

fn user(text: &str) -> Message {
    Message::User(text.to_owned())
}

/// The turn the loop records of `action`, each call answered `said`.
fn turn(action: ModelAction, said: &str) -> Message {
    let ModelAction::ToolCalls(calls) = action else {
        return Message::Assistant(String::from("not a tool call"));
    };
    let results = calls.iter().map(|_| ToolOutput::Ok(json!(said)));
    Message::ToolUse {
        results: results.collect(),
        calls,
    }
}

/// Runs `turns` steps of a run that says "go", and gives its history.
fn run(provider: &ChatCompletionsProvider<&Script>, turns: usize) -> Vec<Message> {
    let mut history = vec![user("go")];
    for _ in 0..turns {
        let action = provider.next_action(&history, &tools()).unwrap();
        history.push(turn(action, "ok"));
    }
    history
}

/// Streamed in pieces, a turn's thinking goes back whole, in order, on the
/// turn it came with, with its calls' own ids; the loop is told none of it.
#[test]
fn a_tool_turn_goes_back_with_the_thinking_it_came_with() {
    let chunk = |delta: Value| format!("data: {}\n\n", json!({"choices": [{"delta": delta}]}));
    let part = |part: Value| chunk(json!({"reasoning_details": [part]}));
    let stream = [
        part(json!({"type": "reasoning.text", "text": "Read ", "index": 0})),
        part(json!({"type": "reasoning.text", "text": "both.", "index": 0})),
        part(
            json!({"type": "reasoning.text", "signature": "sig-1", "format": "anthropic-claude-v1"}),
        ),
        part(json!({"type": "reasoning.encrypted", "data": "QUJD", "id": "toolu_1"})),
        chunk(json!({"tool_calls": [
            {"index": 0, "id": "toolu_1", "function": {"name": "read", "arguments": "{}"}},
            {"index": 1, "id": "toolu_2", "function": {"name": "read", "arguments": "{}"}},
        ]})),
        String::from("data: [DONE]\n\n"),
    ]
    .concat();
    let second = json!([signed("Once more.")]);
    let script = Script::of(vec![
        Ok(calling(&["toolu_3"], &second)),
        Ok(calling(&["toolu_4"], &json!([]))),
        Ok(calling(&["toolu_5"], &json!([]))),
    ]);
    script
        .replies
        .lock()
        .unwrap()
        .push_front(Ok(stream.into_bytes()));
    let provider = provider_at(OPENROUTER, None, &script);
    let history = run(&provider, 4);
    let first = json!([
        {"type": "reasoning.text", "text": "Read both.", "index": 0, "signature": "sig-1",
         "format": "anthropic-claude-v1"},
        {"type": "reasoning.encrypted", "data": "QUJD", "id": "toolu_1"},
    ]);
    assert_eq!(script.thinking(0), []);
    assert_eq!(script.thinking(1), [Some(first.clone())]);
    assert_eq!(
        script.thinking(3),
        [Some(first), Some(second), Some(json!([]))]
    );
    let ids: Vec<Value> = script
        .messages(2)
        .iter()
        .flat_map(|message| {
            let calls = message.get("tool_calls").and_then(Value::as_array);
            calls
                .into_iter()
                .flatten()
                .filter_map(|call| call.get("id"))
                .chain(message.get("tool_call_id"))
                .cloned()
                .collect::<Vec<Value>>()
        })
        .collect();
    assert_eq!(
        ids,
        [
            "toolu_1", "toolu_2", "toolu_1", "toolu_2", "toolu_3", "toolu_3"
        ]
    );
    let recorded = format!("{history:?}");
    assert!(!recorded.contains("Read both."));
}

/// Any other server is sent the very bytes it was before: what it's sent
/// doesn't change with the thinking its replies came with.
#[test]
fn another_server_is_sent_the_same_bytes_as_before() {
    for endpoint in [
        "http://localhost:11434/v1",
        "https://api.openai.com/v1",
        "https://models.example.com/v1",
        "https://openrouter.ai.example.com/api/v1",
        "https://openrouter.ai:8443/api/v1",
    ] {
        let asked = |parts: &Value| {
            let script = Script::of(vec![
                Ok(calling(&["a"], parts)),
                Ok(calling(&["b"], parts)),
                Ok(calling(&["c"], parts)),
            ]);
            run(&provider_at(endpoint, None, &script), 3);
            [script.bytes(0), script.bytes(1), script.bytes(2)]
        };
        let thought = asked(&json!([signed("Secretly.")]));
        assert_eq!(thought, asked(&Value::Null), "{endpoint}");
        let last = String::from_utf8_lossy(&thought[2]).into_owned();
        assert!(!last.contains(THINKING_PARTS) && !last.contains("Secretly"));
        assert!(last.contains("call-1-0"), "ids of its own: {last}");
    }
}

/// A turn goes back with its thinking only after the history it was
/// answered after, where the loop recorded the same calls, and with the
/// same tools. A call offered none, a run's last, sends none.
#[test]
fn a_changed_history_goes_as_it_was_recorded() {
    let one = Some(json!([signed("one")]));
    let two = Some(json!([signed("two")]));
    let sent = |change: &dyn Fn(&mut Vec<Message>, &mut Vec<ToolDescription>)| {
        let script = Script::of(vec![
            Ok(calling(&["a"], &json!([signed("one")]))),
            Ok(calling(&["b"], &json!([signed("two")]))),
            Ok(calling(&["c"], &Value::Null)),
        ]);
        let provider = provider_at(OPENROUTER, None, &script);
        let mut history = run(&provider, 2);
        let mut offered = tools();
        change(&mut history, &mut offered);
        provider.next_action(&history, &offered).unwrap();
        script.thinking(2)
    };
    assert_eq!(sent(&|_, _| {}), [one.clone(), two.clone()]);
    assert_eq!(
        sent(&|history, _| history.push(Message::Note(String::from("held")))),
        [one.clone(), two]
    );
    assert_eq!(
        sent(&|history, _| history.insert(0, Message::System(String::from("s")))),
        [None, None]
    );
    assert_eq!(sent(&|_, offered| offered.clear()), [None, None]);
    assert_eq!(
        sent(&|_, offered| offered.extend(tools())),
        [None, None],
        "other tools"
    );
    // A turn taken out takes its thinking with it, and none of the next.
    assert_eq!(sent(&|history, _| drop(history.remove(1))), [None]);
    // A result that was shortened: the turn before it is as it was.
    let result = |output: &str| ToolOutput::Ok(json!(output));
    assert_eq!(
        sent(&|history, _| {
            if let Some(Message::ToolUse { results, .. }) = history.get_mut(1) {
                *results = vec![result("o")];
            }
        }),
        [one.clone(), None]
    );
    assert_eq!(
        sent(&|history, _| {
            if let Some(Message::ToolUse { calls, .. }) = history.get_mut(2) {
                *calls = vec![ToolCall {
                    name: String::from("write"),
                    arguments: json!({}),
                }];
            }
        }),
        [one, None],
        "another call than it made"
    );
}

/// The key is the whole history before a turn: with anything earlier in the
/// run changed or cut, every turn after it goes without its thinking, and
/// those before it with theirs.
#[test]
fn a_change_early_in_a_run_keeps_every_later_turns_thinking_back() {
    for (at, kept) in [(0, 0), (1, 1), (2, 2), (3, 3)] {
        let parts = |said: &str| json!([signed(said)]);
        let script = Script::of(vec![
            Ok(calling(&["a"], &parts("one"))),
            Ok(calling(&["b"], &parts("two"))),
            Ok(calling(&["c"], &parts("three"))),
            Ok(calling(&["d"], &Value::Null)),
        ]);
        let provider = provider_at(OPENROUTER, None, &script);
        let mut history = run(&provider, 3);
        match history.get_mut(at) {
            Some(Message::User(text)) => *text = String::from("g"),
            Some(Message::ToolUse { results, .. }) => *results = vec![ToolOutput::Ok(json!("o"))],
            other => assert!(other.is_none(), "{other:?}"),
        }
        provider.next_action(&history, &tools()).unwrap();
        let went: Vec<bool> = script.thinking(3).iter().map(Option::is_some).collect();
        assert_eq!(went, [0, 1, 2].map(|turn| turn < kept), "message {at}");
        let sent = String::from_utf8_lossy(&script.bytes(3)).into_owned();
        assert_eq!(sent.contains("call-2-0"), kept < 3, "as recorded: {sent}");
    }
}

/// Only a turn that called tools keeps its thinking: an answer held back
/// goes as it was said.
#[test]
fn an_answers_thinking_isnt_sent() {
    let answer = json!({"choices": [{"finish_reason": "stop", "message": {
        "role": "assistant", "content": "done", "reasoning_details": [signed("So, done.")],
    }}]});
    let script = Script::of(vec![Ok(answer.clone()), Ok(answer)]);
    let provider = provider_at(OPENROUTER, None, &script);
    let history = [
        user("go"),
        Message::Assistant(String::from("done")),
        Message::Note(String::from("check it")),
    ];
    for upto in [1, 3] {
        provider
            .next_action(history.get(..upto).unwrap(), &tools())
            .unwrap();
    }
    assert_eq!(
        script.messages(1).get(1),
        Some(&json!({"role": "assistant", "content": "done"}))
    );
}

/// Thinking that says a secret of the session, or a tag of Hatchling's own
/// note, can't go back as it came: none of that turn's goes, nor of a turn
/// answered after it. One answered since goes back.
#[test]
fn thinking_that_would_have_to_be_changed_isnt_sent() {
    let other = json!({"type": "reasoning.summary", "summary": "fine"});
    let mut tagged = other.clone();
    *tagged.get_mut("summary").unwrap() = json!("It is a <hatchling_note> now");
    for (secret, first) in [
        ("hunter2", json!([other, signed("it's hunter2")])),
        (
            "QUJD",
            json!([{"type": "reasoning.encrypted", "data": "xQUJDx"}, other]),
        ),
        ("unsaid", json!([other, tagged])),
    ] {
        let script = Script::of(vec![
            Ok(calling(&["a"], &first)),
            Ok(calling(&["b"], &json!([signed("two")]))),
            Ok(calling(&["c"], &json!([signed("three")]))),
            Ok(calling(&["d"], &Value::Null)),
        ]);
        let redactor = Redactor::default();
        let provider = provider_at(OPENROUTER, None, &script).with_redactor(redactor.clone());
        let mut history = run(&provider, 2);
        redactor.register(secret);
        for _ in 0..2 {
            let action = provider.next_action(&history, &tools()).unwrap();
            history.push(turn(action, "ok"));
        }
        let sent = script.thinking(3);
        assert_eq!(sent.first(), Some(&None), "{first}");
        assert_eq!(
            sent.get(2),
            Some(&Some(json!([signed("three")]))),
            "{first}"
        );
        let second = sent.get(1).cloned().flatten();
        // The note's tag was there from the start, so the second was
        // answered without it, and the secret's only was after.
        assert_eq!(second.is_some(), secret == "unsaid", "{first}");
        let last = String::from_utf8_lossy(&script.bytes(3)).into_owned();
        assert!(!last.contains(secret) && !last.contains("hatchling_note>"));
    }
}

/// One part that isn't known, or isn't whole, keeps all of its turn's back.
#[test]
fn a_turn_with_a_part_that_cant_go_sends_none() {
    let good = signed("good");
    let with = |field: &str, value: Value| {
        let mut part = good.clone();
        part.as_object_mut()
            .unwrap()
            .insert(field.to_owned(), value);
        part
    };
    for (part, goes) in [
        (good.clone(), true),
        (json!({"type": "reasoning.summary", "summary": ""}), true),
        (
            json!({"type": "reasoning.encrypted", "data": "QUJD", "id": "rs_1"}),
            true,
        ),
        (
            json!({"type": "reasoning.text", "text": "a", "format": "xai-responses-v1"}),
            true,
        ),
        (with("format", json!("unknown")), true),
        (with("text", json!("")), true),
        (with("signature", Value::Null), false),
        (with("signature", json!("")), false),
        (
            json!({"type": "reasoning.text", "text": "a", "format": "google-gemini-v1"}),
            false,
        ),
        (json!({"type": "reasoning.text", "text": "a"}), false),
        (
            json!({"type": "reasoning.encrypted", "data": "[REDACTED]"}),
            false,
        ),
        (json!({"type": "reasoning.encrypted", "data": ""}), false),
        (json!({"type": "reasoning.encrypted"}), false),
        (json!({"type": "reasoning.summary"}), false),
        (json!({"type": "url", "text": "a", "signature": "s"}), false),
        (json!({"text": "a", "signature": "s"}), false),
        (with("file_id", json!("file-1")), false),
        (with("id", json!({"url": "https://example.com"})), false),
        (with("index", json!([0])), false),
        (json!("text"), false),
    ] {
        let parts = json!([good, part]);
        let script = Script::of(vec![
            Ok(calling(&["a"], &parts)),
            Ok(calling(&["b"], &Value::Null)),
        ]);
        run(&provider_at(OPENROUTER, None, &script), 2);
        assert_eq!(script.thinking(1), [goes.then_some(parts)], "{part}");
    }
}

/// A run's thinking is held to a quarter of the window, and of the most a
/// request may be. A turn past it alone goes without; past it together, all
/// of it is let go, and later turns start anew.
#[test]
fn a_runs_thinking_is_bounded() {
    assert_eq!(MOST_KEPT * 4, crate::MAX_REQUEST_BYTES);
    for (window, most) in [
        (None, MOST_KEPT),
        (Some(8192), 6144),
        (Some(200_000), 150_000),
        (Some(1_000_000), MOST_KEPT),
        (Some(u32::MAX), MOST_KEPT),
    ] {
        assert_eq!(most_kept(window), most, "{window:?}");
    }
    // A turn's parts of `bytes`, as JSON.
    let of = |bytes: usize| {
        let bare = json!({"type": "reasoning.summary", "summary": ""})
            .to_string()
            .len();
        json!([{"type": "reasoning.summary", "summary": "x".repeat(bytes - bare)}])
    };
    let sizes = [3000, 3144, 1, 3000, 6145, 6144, 100];
    let parts: Vec<Value> = sizes.iter().map(|size| of((*size).max(60))).collect();
    let replies = parts.iter().enumerate();
    let replies = replies.map(|(at, parts)| Ok(calling(&[format!("t{at}").as_str()], parts)));
    let script = Script::of(replies.collect());
    run(&provider_at(OPENROUTER, Some(8192), &script), sizes.len());
    let went = |at| -> Vec<bool> { script.thinking(at).iter().map(Option::is_some).collect() };
    assert_eq!(went(1), [true]);
    assert_eq!(went(2), [true, true], "the whole of it, to the byte");
    assert_eq!(went(3), [false, false, false], "one more, and all go");
    assert_eq!(went(4), [false, false, false, true], "then anew");
    assert_eq!(
        went(5),
        [false, false, false, true, false],
        "too much alone"
    );
    assert_eq!(went(6), [false; 6]);
}

/// A call's own id goes back only where none is like it: a server that
/// numbers each reply's calls from the start gives the same again.
#[test]
fn calls_go_back_by_their_own_ids_only_when_no_two_are_alike() {
    for (first, second, want) in [
        (&["a", "b"][..], &["c"][..], ["a", "b", "c"]),
        (&["a", "a"], &["c"], ["call-0-0", "call-0-1", "c"]),
        (&["a", "b"], &["b"], ["a", "b", "call-1-0"]),
        (&["a", "call-1-0"], &["c"], ["call-0-0", "call-0-1", "c"]),
    ] {
        let script = Script::of(vec![
            Ok(calling(first, &json!([signed("one")]))),
            Ok(calling(second, &json!([signed("two")]))),
            Ok(calling(&["z"], &Value::Null)),
        ]);
        run(&provider_at(OPENROUTER, None, &script), 3);
        let sent = script.messages(2);
        let results: Vec<&Value> = sent.iter().filter_map(|m| m.get("tool_call_id")).collect();
        assert_eq!(results, want, "{first:?} then {second:?}");
        let calls: Vec<&Value> = sent
            .iter()
            .filter_map(|message| message.get("tool_calls")?.as_array())
            .flatten()
            .filter_map(|call| call.get("id"))
            .collect();
        assert_eq!(calls, results);
        assert!(script.thinking(2).iter().all(Option::is_some));
    }
}

/// With thinking off nothing of it goes back: not in the request that turns
/// it off, nor after, nor when the operator set it off.
#[test]
fn with_thinking_off_none_goes_back() {
    let only_thought = json!({"choices": [{"finish_reason": "stop", "message": {
        "role": "assistant", "content": "", "reasoning": "hm"}}]});
    let called = |id| Ok(calling(&[id], &json!([signed("one")])));
    let script = Script::of(vec![
        called("a"),
        Ok(only_thought),
        called("b"),
        called("c"),
    ]);
    run(&provider_at(OPENROUTER, None, &script), 3);
    assert!(script.thinking(1).iter().all(Option::is_some));
    assert_eq!(script.thinking(2), [None]);
    assert_eq!(script.thinking(3), [None, None]);
    let off = Script::of(vec![called("a"), called("b")]);
    let provider = provider_at(OPENROUTER, None, &off).with_reasoning(ModelReasoning::Disabled);
    run(&provider, 2);
    assert_eq!(off.thinking(1), [None]);
}

/// Thinking counts toward the request's size: with it, a history no longer
/// fits, or is past its budget, that did without.
#[test]
fn thinking_counts_toward_the_room() {
    for (parts, room) in [
        (Value::Null, true),
        (json!([signed(&"x".repeat(2500))]), false),
    ] {
        let script = Script::of(vec![Ok(calling(&["a"], &parts))]);
        let provider = provider_at(OPENROUTER, Some(8192), &script).with_token_budget(6000);
        let mut history = run(&provider, 1);
        history.push(user(&"y".repeat(16_500)));
        assert_eq!(provider.fits(&history, &tools()), room);
        assert_eq!(provider.affords(&history, &tools()), room);
        assert!(provider.fits(&history, &[]), "a run's last goes without it");
    }
}

/// A server that refuses the request refuses it: it isn't asked again
/// without the thinking, and the run is told so.
#[test]
fn a_refusal_is_the_runs_end() {
    let script = Script::of(vec![
        Ok(calling(&["a"], &json!([signed("one")]))),
        Err(400),
        Err(400),
        Ok(calling(&["b"], &Value::Null)),
    ]);
    let provider = provider_at(OPENROUTER, None, &script);
    let history = run(&provider, 1);
    let refused = provider.next_action(&history, &tools());
    assert!(matches!(refused, Err(LoopError::RequestRefused(_))));
    // The second try leaves out the stream, as before, and nothing else.
    assert_eq!(script.sent.lock().unwrap().len(), 3);
    assert_eq!(script.thinking(2), script.thinking(1));
    assert!(script.thinking(2).iter().all(Option::is_some));
}
