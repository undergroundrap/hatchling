use serde_json::json;

use super::*;

/// `events` as the API sends them: each an `event:` line naming its
/// type, a `data:` line, and a blank line.
fn sent(events: &[Value]) -> Vec<u8> {
    let mut body = String::new();
    for event in events {
        body.push_str("event: ");
        body.push_str(event.get("type").and_then(Value::as_str).unwrap_or("x"));
        body.push_str("\ndata: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.into_bytes()
}

/// The value at `pointer` in `reply`, or null.
fn at(reply: &Value, pointer: &str) -> Value {
    reply.pointer(pointer).cloned().unwrap_or_default()
}

/// Sets `pointer` in `value` to `to`: its last segment a key of the
/// object at the rest.
fn set(value: &mut Value, pointer: &str, to: Value) {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    value
        .pointer_mut(parent)
        .and_then(Value::as_object_mut)
        .unwrap()
        .insert(key.to_owned(), to);
}

/// The last of `events`, to change.
fn last(events: &mut [Value]) -> &mut Value {
    events.last_mut().unwrap()
}

fn response(status: &str) -> Value {
    json!({
        "id": "resp_1", "object": "response", "model": "gpt-6.2-astra",
        "status": status, "output": [], "error": null, "incomplete_details": null,
        "usage": null
    })
}

fn created() -> Value {
    json!({"type": "response.created", "sequence_number": 0, "response": response("in_progress")})
}

fn added(index: u64, item: &Value) -> Value {
    json!({"type": "response.output_item.added", "output_index": index, "item": item})
}

fn done(index: u64, item: &Value) -> Value {
    json!({"type": "response.output_item.done", "output_index": index, "item": item})
}

/// A delta of `kind` (`output_text`, `function_call_arguments`, ...) to
/// the item at `index` named `id`, its part at `part` named by `field`.
fn delta(kind: &str, index: u64, id: &str, field: Option<(&str, u64)>, text: &str) -> Value {
    let mut event = json!({
        "type": format!("response.{kind}.delta"),
        "output_index": index, "item_id": id, "delta": text,
        "obfuscation": "x1y2", "sequence_number": 5
    });
    if let Some((field, part)) = field {
        set(&mut event, &format!("/{field}"), json!(part));
    }
    event
}

/// The event that ends a response, of `kind`, with `usage`.
fn ended(kind: &str, status: &str, usage: &Value) -> Value {
    let mut response = response(status);
    set(&mut response, "/usage", usage.clone());
    json!({"type": format!("response.{kind}"), "response": response})
}

fn usage() -> Value {
    json!({
        "input_tokens": 1200, "input_tokens_details": {"cached_tokens": 1024},
        "output_tokens": 90, "output_tokens_details": {"reasoning_tokens": 60},
        "total_tokens": 1290
    })
}

fn reasoning(encrypted: &str, summary: &[&str]) -> Value {
    let summary: Vec<Value> = summary
        .iter()
        .map(|text| json!({"type": "summary_text", "text": text}))
        .collect();
    json!({"type": "reasoning", "id": "rs_1", "summary": summary, "encrypted_content": encrypted})
}

fn message(content: &[Value]) -> Value {
    json!({"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
           "phase": "final_answer", "content": content})
}

fn text(text: &str) -> Value {
    json!({"type": "output_text", "text": text, "annotations": [], "logprobs": []})
}

fn call(arguments: &str) -> Value {
    json!({"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "read_file",
           "arguments": arguments, "status": "completed"})
}

/// A whole turn: reasoning with a summary in two parts, a message in
/// one text part, and a function call, each sent as the API sends it.
fn turn() -> Vec<Value> {
    vec![
        created(),
        json!({"type": "response.in_progress", "response": response("in_progress")}),
        added(0, &reasoning("gAAAA-par", &[])),
        json!({"type": "response.reasoning_summary_part.added", "output_index": 0,
               "item_id": "rs_1", "summary_index": 0,
               "part": {"type": "summary_text", "text": ""}}),
        delta(
            "reasoning_summary_text",
            0,
            "rs_1",
            Some(("summary_index", 0)),
            "Read ",
        ),
        delta(
            "reasoning_summary_text",
            0,
            "rs_1",
            Some(("summary_index", 0)),
            "it first.",
        ),
        json!({"type": "response.reasoning_summary_text.done", "output_index": 0,
               "item_id": "rs_1", "summary_index": 0, "text": "Read it first."}),
        delta(
            "reasoning_summary_text",
            0,
            "rs_1",
            Some(("summary_index", 1)),
            "Then edit.",
        ),
        done(
            0,
            &reasoning(
                "gAAAA-partial-then-whole",
                &["Read it first.", "Then edit."],
            ),
        ),
        added(1, &message(&[])),
        json!({"type": "response.content_part.added", "output_index": 1, "item_id": "msg_1",
               "content_index": 0, "part": text("")}),
        delta(
            "output_text",
            1,
            "msg_1",
            Some(("content_index", 0)),
            "Reading ",
        ),
        delta(
            "output_text",
            1,
            "msg_1",
            Some(("content_index", 0)),
            "main.rs.",
        ),
        json!({"type": "response.output_text.done", "output_index": 1, "item_id": "msg_1",
               "content_index": 0, "text": "Reading main.rs."}),
        json!({"type": "response.content_part.done", "output_index": 1, "item_id": "msg_1",
               "content_index": 0, "part": text("Reading main.rs.")}),
        done(1, &message(&[text("Reading main.rs.")])),
        added(2, &call("")),
        delta("function_call_arguments", 2, "fc_1", None, "{\"path\":"),
        delta("function_call_arguments", 2, "fc_1", None, "\"main.rs\"}"),
        json!({"type": "response.function_call_arguments.done", "output_index": 2,
               "item_id": "fc_1", "arguments": "{\"path\":\"main.rs\"}"}),
        done(2, &call("{\"path\":\"main.rs\"}")),
        ended("completed", "completed", &usage()),
    ]
}

#[test]
fn each_item_is_taken_whole_as_it_finished_and_the_end_gives_the_rest() {
    let reply = assemble(&sent(&turn())).unwrap();
    assert_eq!(
        at(&reply, "/output"),
        json!([
            reasoning(
                "gAAAA-partial-then-whole",
                &["Read it first.", "Then edit."]
            ),
            message(&[text("Reading main.rs.")]),
            call("{\"path\":\"main.rs\"}"),
        ])
    );
    assert_eq!(at(&reply, "/status"), json!("completed"));
    assert_eq!(at(&reply, "/usage"), usage());
    assert_eq!(at(&reply, "/model"), json!("gpt-6.2-astra"));
    assert_eq!(at(&reply, "/id"), json!("resp_1"));
    assert_eq!(at(&reply, "/object"), json!("response"));
}

#[test]
fn the_ends_own_output_is_replaced_by_the_finished_items() {
    let mut events = turn();
    // An end that claims other output: the items sent are the reply's.
    set(
        last(&mut events),
        "/response/output",
        json!([message(&[text("Something else.")])]),
    );
    let reply = assemble(&sent(&events)).unwrap();
    assert_eq!(
        at(&reply, "/output/1/content/0/text"),
        json!("Reading main.rs.")
    );
    assert_eq!(at(&reply, "/output").as_array().map(Vec::len), Some(3));
    // And one with no object name gets it.
    last(&mut events)
        .pointer_mut("/response")
        .and_then(Value::as_object_mut)
        .unwrap()
        .remove("object");
    let reply = assemble(&sent(&events)).unwrap();
    assert_eq!(at(&reply, "/object"), json!("response"));
}

#[test]
fn items_take_their_place_by_index() {
    let events = [
        created(),
        added(1, &call("")),
        added(0, &message(&[])),
        delta("output_text", 0, "msg_1", Some(("content_index", 0)), "One"),
        done(1, &call("{}")),
        done(0, &message(&[text("One")])),
        ended("completed", "completed", &usage()),
    ];
    let reply = assemble(&sent(&events)).unwrap();
    assert_eq!(at(&reply, "/output/0/type"), json!("message"));
    assert_eq!(at(&reply, "/output/1/type"), json!("function_call"));
}

#[test]
fn an_incomplete_response_keeps_only_its_finished_items_and_a_cut_stream_is_bad() {
    let mut events = vec![
        created(),
        added(0, &reasoning("gAAAA", &[])),
        done(0, &reasoning("gAAAA-whole", &[])),
        added(1, &message(&[])),
        delta(
            "output_text",
            1,
            "msg_1",
            Some(("content_index", 0)),
            "Half an",
        ),
    ];
    let cut = assemble(&sent(&events)).unwrap_err();
    assert_eq!(cut.to_string(), "the stream ended before the response did");
    let mut end = ended("incomplete", "incomplete", &usage());
    set(
        &mut end,
        "/response/incomplete_details",
        json!({"reason": "max_output_tokens"}),
    );
    events.push(end);
    let reply = assemble(&sent(&events)).unwrap();
    assert_eq!(at(&reply, "/status"), json!("incomplete"));
    assert_eq!(
        at(&reply, "/incomplete_details/reason"),
        json!("max_output_tokens")
    );
    assert_eq!(
        at(&reply, "/output"),
        json!([reasoning("gAAAA-whole", &[])])
    );
    // A completed response may not leave one unfinished.
    *last(&mut events) = ended("completed", "completed", &usage());
    assert_eq!(
        assemble(&sent(&events)).unwrap_err().to_string(),
        "a completed response left an item unfinished"
    );
}

#[test]
fn the_status_is_the_one_the_end_says() {
    let mut events = turn();
    set(last(&mut events), "/response/status", json!("incomplete"));
    assert_eq!(
        at(&assemble(&sent(&events)).unwrap(), "/status"),
        json!("completed")
    );
    *last(&mut events) = ended("incomplete", "completed", &usage());
    assert_eq!(
        at(&assemble(&sent(&events)).unwrap(), "/status"),
        json!("incomplete")
    );
}

#[test]
fn an_error_event_or_a_failed_response_is_a_failure_mid_stream() {
    for (code, status) in [
        (json!("rate_limit_exceeded"), Some(429)),
        (json!("server_error"), Some(500)),
        (json!("invalid_prompt"), Some(400)),
        (json!("vector_store_timeout"), None),
        (json!(null), None),
    ] {
        let error = json!({"type": "error", "code": code, "message": "Slow down.", "param": null});
        let failure = assemble(&sent(&[created(), error])).unwrap_err();
        assert!(
            matches!(&failure, StreamError::FailedMidStream { status: got, said }
                if *got == status && said == "Slow down."),
            "{code}: {failure:?}"
        );
        let mut failed = ended("failed", "failed", &json!(null));
        set(
            &mut failed,
            "/response/error",
            json!({"code": code, "message": "The model failed."}),
        );
        let failure = assemble(&sent(&[created(), failed])).unwrap_err();
        assert!(
            matches!(&failure, StreamError::FailedMidStream { status: got, said }
                if *got == status && said == "The model failed."),
            "{code}: {failure:?}"
        );
    }
    // Said in part; and one with no message is said as it came.
    let long = "x".repeat(ERROR_SAID + 50);
    let error = json!({"type": "error", "message": long});
    let StreamError::FailedMidStream { said, .. } = assemble(&sent(&[error])).unwrap_err() else {
        unreachable!()
    };
    assert_eq!(said.chars().count(), ERROR_SAID);
    let failed = json!({"type": "response.failed", "response": {"status": "failed"}});
    assert!(matches!(
        assemble(&sent(&[failed])).unwrap_err(),
        StreamError::FailedMidStream { status: None, said } if said.is_empty()
    ));
    let nested =
        json!({"type": "error", "error": {"code": "rate_limit_exceeded", "message": "Slow down."}});
    assert!(matches!(
        assemble(&sent(&[nested])).unwrap_err(),
        StreamError::FailedMidStream { status: Some(429), said } if said == "Slow down."
    ));
    let nameless = json!({"type": "error", "code": "server_error"});
    let StreamError::FailedMidStream { status, said } = assemble(&sent(&[nameless])).unwrap_err()
    else {
        unreachable!()
    };
    assert_eq!(status, Some(500));
    assert!(said.contains("server_error"), "{said}");
}

/// Each part the deltas spell out, the item it's in, and that item
/// finished saying `said` there instead.
fn parts(said: &str) -> Vec<(Value, Value, Value)> {
    vec![
        (
            message(&[]),
            delta("output_text", 0, "msg_1", Some(("content_index", 0)), "Hi"),
            message(&[text(said)]),
        ),
        (
            message(&[]),
            delta("refusal", 0, "msg_1", Some(("content_index", 0)), "No"),
            message(&[json!({"type": "refusal", "refusal": said})]),
        ),
        (
            call(""),
            delta("function_call_arguments", 0, "fc_1", None, "{}"),
            call(said),
        ),
        (
            json!({"type": "custom_tool_call", "id": "ct_1", "call_id": "c", "name": "n", "input": ""}),
            delta("custom_tool_call_input", 0, "ct_1", None, "ls"),
            json!({"type": "custom_tool_call", "id": "ct_1", "call_id": "c", "name": "n", "input": said}),
        ),
        (
            reasoning("g", &[]),
            delta(
                "reasoning_summary_text",
                0,
                "rs_1",
                Some(("summary_index", 0)),
                "Plan",
            ),
            reasoning("g", &[said]),
        ),
        (
            reasoning("g", &[]),
            delta(
                "reasoning_text",
                0,
                "rs_1",
                Some(("content_index", 0)),
                "Think",
            ),
            json!({"type": "reasoning", "id": "rs_1", "summary": [],
                   "content": [{"type": "reasoning_text", "text": said}]}),
        ),
    ]
}

#[test]
fn a_finished_item_must_say_what_its_deltas_joined() {
    let said = |item: &Value, delta: &Value, whole: &Value| {
        assemble(&sent(&[
            created(),
            added(0, item),
            delta.clone(),
            done(0, whole),
            ended("completed", "completed", &usage()),
        ]))
    };
    for (item, delta, whole) in parts("Elsewhere") {
        assert_eq!(
            said(&item, &delta, &whole).unwrap_err().to_string(),
            "a stream finished an item other than its deltas said",
            "{delta}"
        );
    }
    // The part where the delta said: one past what the item has isn't it.
    let late = delta("output_text", 0, "msg_1", Some(("content_index", 1)), "Hi");
    assert!(said(&message(&[]), &late, &message(&[text("Hi")])).is_err());
    // And where they agree, the item is taken.
    for (want, (item, delta, _)) in ["Hi", "No", "{}", "ls", "Plan", "Think"]
        .into_iter()
        .zip(parts(""))
    {
        let whole = &parts(want)
            .into_iter()
            .find(|(_, other, _)| other == &delta)
            .unwrap()
            .2;
        let reply = said(&item, &delta, whole).unwrap();
        assert_eq!(at(&reply, "/output/0"), *whole, "{delta}");
    }
    // An item with no deltas, as a reasoning item sealed whole, is taken
    // as it finished.
    let reply = assemble(&sent(&[
        created(),
        added(0, &reasoning("g", &[])),
        done(0, &reasoning("gAAAA-whole", &[])),
        ended("completed", "completed", &usage()),
    ]))
    .unwrap();
    assert_eq!(
        at(&reply, "/output/0/encrypted_content"),
        json!("gAAAA-whole")
    );
}

/// Streams that aren't one in how they're framed or start, each with why.
fn badly_framed() -> Vec<(Vec<u8>, &'static str)> {
    let item = message(&[]);
    vec![
        (b"data: {nope\n\n".to_vec(), "a stream event is not JSON"),
        (
            b"data: [1]\n\n".to_vec(),
            "a stream event is not a JSON object",
        ),
        (
            b"data: {\"a\":1}\n\n".to_vec(),
            "a stream event has no type",
        ),
        (b"".to_vec(), "the stream had no events"),
        (b": just a comment\n\n".to_vec(), "the stream had no events"),
        (
            sent(&[created()]),
            "the stream ended before the response did",
        ),
        (
            sent(&[json!({"type": "response.completed"})]),
            "a stream ended with no response",
        ),
        (
            sent(&[json!({"type": "response.output_item.added", "item": item})]),
            "a stream event names no output item",
        ),
        (
            sent(&[json!({"type": "response.output_item.added", "output_index": 0, "item": "x"})]),
            "a stream added an item that isn't one",
        ),
    ]
}

/// Streams that aren't one in their items or their end, each with why.
fn badly_itemed() -> Vec<(Vec<u8>, &'static str)> {
    let item = message(&[]);
    let hi = delta("output_text", 0, "msg_1", Some(("content_index", 0)), "Hi");
    let end = ended("completed", "completed", &usage());
    vec![
        (
            sent(&[added(0, &item), added(0, &item)]),
            "a stream added an item twice",
        ),
        (
            sent(std::slice::from_ref(&hi)),
            "a stream sent to an item it never added",
        ),
        (
            sent(&[done(0, &item)]),
            "a stream sent to an item it never added",
        ),
        (
            sent(&[added(0, &item), done(0, &item), hi.clone()]),
            "a stream sent to an item after it finished",
        ),
        (
            sent(&[added(0, &item), done(0, &item), done(0, &item)]),
            "a stream sent to an item after it finished",
        ),
        (
            sent(&[
                added(0, &item),
                delta("output_text", 0, "msg_2", Some(("content_index", 0)), "Hi"),
            ]),
            "a stream sent to an item by another's id",
        ),
        (
            sent(&[
                added(0, &item),
                json!({"type": "response.output_item.done", "output_index": 0, "item_id": "msg_2", "item": item}),
            ]),
            "a stream sent to an item by another's id",
        ),
        (
            sent(&[
                added(0, &item),
                done(0, &json!({"type": "message", "id": "msg_9"})),
            ]),
            "a stream finished an item as another",
        ),
        (
            sent(&[
                added(0, &item),
                json!({"type": "response.output_item.done", "output_index": 0}),
            ]),
            "a stream finished an item that isn't one",
        ),
        (
            sent(&[added(0, &item), {
                let mut no_part = hi.clone();
                no_part.as_object_mut().unwrap().remove("content_index");
                no_part
            }]),
            "a stream sent a delta that names no part",
        ),
        (
            sent(&[
                added(0, &item),
                delta(
                    "output_text",
                    0,
                    "msg_1",
                    Some(("content_index", MAX_STREAMED_PARTS)),
                    "Hi",
                ),
            ]),
            "a streamed item has too many parts",
        ),
        (
            sent(&[added(0, &item), {
                let mut number = hi;
                set(&mut number, "/delta", json!(7));
                number
            }]),
            "a stream sent a delta that isn't text",
        ),
        (
            [
                sent(std::slice::from_ref(&end)),
                b"data: {\"type\": \"ping\"}\n\n".to_vec(),
            ]
            .concat(),
            "the stream went on after it ended",
        ),
    ]
}

#[test]
fn a_stream_that_isnt_one_is_bad() {
    for (body, want) in badly_framed().into_iter().chain(badly_itemed()) {
        let got = assemble(&body).unwrap_err().to_string();
        assert!(
            got.starts_with(want),
            "{want:?}, got {got:?}, for {}",
            String::from_utf8_lossy(&body)
        );
    }
}

#[test]
fn hundreds_of_tool_calls_at_once_are_read_in_order() {
    // As a model asked for 300 files may send them (#1057).
    let call = |at: u64| {
        json!({"type": "function_call", "id": format!("fc_{at}"), "call_id": format!("call_{at}"),
               "name": "read_file", "arguments": format!("{{\"n\":{at}}}"), "status": "completed"})
    };
    let mut events = vec![created()];
    for at in 0..300 {
        events.push(added(at, &call(at)));
        events.push(done(at, &call(at)));
    }
    events.push(ended("completed", "completed", &usage()));
    let want: Vec<Value> = (0..300).map(call).collect();
    assert_eq!(
        at(&assemble(&sent(&events)).unwrap(), "/output"),
        json!(want)
    );
}

#[test]
fn too_many_items_is_bad() {
    assert_eq!(MAX_STREAMED_ITEMS, 512);
    let mut events = vec![created()];
    for index in 0..MAX_STREAMED_ITEMS {
        let index = u64::try_from(index).unwrap();
        events.push(added(index, &call("")));
        events.push(done(index, &call("")));
    }
    events.push(ended("completed", "completed", &usage()));
    let reply = assemble(&sent(&events)).unwrap();
    assert_eq!(
        at(&reply, "/output").as_array().map(Vec::len),
        Some(MAX_STREAMED_ITEMS)
    );
    let last = events.len() - 1;
    events.insert(last, added(9999, &call("")));
    assert_eq!(
        assemble(&sent(&events)).unwrap_err().to_string(),
        "a streamed reply has too many output items"
    );
}

#[test]
fn done_after_the_end_says_nothing_more() {
    let body = [sent(&turn()), b"data: [DONE]\n\n".to_vec()].concat();
    assert_eq!(assemble(&body).unwrap(), assemble(&sent(&turn())).unwrap());
}

#[test]
fn a_carriage_return_alone_ends_a_line_and_data_may_span_lines() {
    let lf = sent(&turn());
    let cr: Vec<u8> = lf
        .iter()
        .map(|byte| if *byte == b'\n' { b'\r' } else { *byte })
        .collect();
    let crlf = String::from_utf8(lf.clone()).unwrap().replace('\n', "\r\n");
    let want = assemble(&lf).unwrap();
    assert_eq!(assemble(&cr).unwrap(), want);
    assert_eq!(assemble(crlf.as_bytes()).unwrap(), want);
    // One event's data over two lines is read as one, joined by a line
    // break, which JSON reads as white space.
    let split = b"data: {\"type\":\n\
                  data: \"response.completed\", \"response\": {}}\n\n";
    assert_eq!(at(&assemble(split).unwrap(), "/status"), json!("completed"));
}

#[test]
fn no_shape_goes_back_together_as_another() {
    let responses = sent(&turn());
    // As a chat-completions stream and a Messages one, it's neither.
    assert!(crate::messages_stream::assemble(&responses).is_err());
    assert!(crate::chat_stream::assemble(&responses).is_err());
    // Nor they a Responses one.
    let chat = b"data: {\"id\":\"c\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    assert!(crate::chat_stream::assemble(chat).is_ok());
    assert!(assemble(chat).is_err());
    let messages = b"data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\"}}\n\n\
                     data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n\
                     data: {\"type\":\"message_stop\"}\n\n";
    assert!(crate::messages_stream::assemble(messages).is_ok());
    assert!(assemble(messages).is_err());
    // Read in any shape, each goes back together as its own.
    let either = crate::messages_stream::assemble_either;
    assert_eq!(
        at(&either(&responses).unwrap(), "/object"),
        json!("response")
    );
    assert_eq!(
        at(&either(chat).unwrap(), "/choices/0/message/content"),
        json!("Hi")
    );
    assert_eq!(
        at(&either(messages).unwrap(), "/stop_reason"),
        json!("end_turn")
    );
    // A Responses stream closed with `[DONE]` too is still read as one,
    // not as a chat reply with nothing in it.
    let closed = [responses, b"data: [DONE]\n\n".to_vec()].concat();
    assert_eq!(at(&either(&closed).unwrap(), "/object"), json!("response"));
}
