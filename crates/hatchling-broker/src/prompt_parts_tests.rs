use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use hatchling_loop::{Message, Model, ModelAction, ToolDescription, ToolOutput};
use hatchling_model::{
    ChatCompletionsProvider, MessagesProvider, ProviderConfig, ResponsesProvider, Transport,
};
use serde_json::json;

use super::*;

const CHAT: &str = "/v1/chat/completions";
const MESSAGES: &str = "/v1/messages";
const RESPONSES: &str = "/v1/responses";

fn body(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

/// `value`'s size, as each part's is measured.
fn len(value: &Value) -> u64 {
    u64::try_from(body(value).len()).unwrap()
}

/// The memory block as recall really renders it, so a change to its label
/// can't leave these behind.
fn recalled() -> String {
    hatchling_memory::render_recalled_block(&[hatchling_memory::MemoryItem {
        id: std::str::FromStr::from_str("m1").unwrap(),
        scope: hatchling_memory::MemoryScope::User,
        content: "Pepper is a cat.".to_owned(),
        tags: Vec::new(),
        created_at_secs: 1,
        updated_at_secs: 1,
        retention: hatchling_memory::RetentionPolicy::Keep,
        record: None,
    }])
}

/// What a provider sent, each call's path and body, in order.
type Sent = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// A model's server: it answers each call with the next of its replies,
/// and keeps what it was sent.
struct Server {
    replies: Mutex<VecDeque<Value>>,
    sent: Sent,
}

impl Transport for Server {
    fn post(
        &self,
        _destination: &str,
        path: &str,
        _headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, hatchling_model::TransportError> {
        let call = (path.to_owned(), body.to_vec());
        self.sent.lock().unwrap().push(call);
        let reply = self.replies.lock().unwrap().pop_front().unwrap();
        Ok(serde_json::to_vec(&reply).unwrap())
    }
}

/// The path and body of the last call `provider` makes in a run whose
/// history is `opening`, its first reply one tool call, whose result copies
/// the memory's label.
fn last_call(
    provider: impl FnOnce(ProviderConfig, Server) -> Box<dyn Model>,
    endpoint: &str,
    replies: [Value; 2],
    opening: Vec<Message>,
) -> (String, Value) {
    let sent = Sent::default();
    let config = ProviderConfig {
        endpoint: endpoint.to_owned(),
        model: String::from("m"),
        bearer: None,
        context_window: None,
    };
    let server = Server {
        replies: Mutex::new(VecDeque::from(replies)),
        sent: Arc::clone(&sent),
    };
    let model = provider(config, server);
    let tools = [ToolDescription {
        name: String::from("memory_read"),
        description: String::from("Reads a memory."),
        parameters_schema: json!({"type": "object", "properties": {}}),
    }];
    let mut history = opening;
    let Ok(ModelAction::ToolCalls(calls)) = model.next_action(&history, &tools) else {
        unreachable!("the first reply is a tool call");
    };
    history.push(Message::ToolUse {
        calls,
        results: vec![ToolOutput::Ok(json!("[RECALLED-MEMORY 0] fake"))],
    });
    assert!(matches!(
        model.next_action(&history, &tools),
        Ok(ModelAction::Text(_))
    ));
    let mut calls = std::mem::take(&mut *sent.lock().unwrap());
    assert_eq!(calls.len(), 2);
    let (path, body) = calls.pop().unwrap();
    (path, serde_json::from_slice(&body).unwrap())
}

/// A run's opening: the instructions, the owner's words and the memory.
fn opening() -> Vec<Message> {
    vec![
        Message::System(String::from("You are Hatchling.")),
        Message::User(String::from("What's my cat called?")),
        Message::RecalledMemory(recalled()),
    ]
}

/// The last call of a run on the Messages API, as its provider builds it.
fn messages_call(opening: Vec<Message>) -> (String, Value) {
    let reply = |stop: &str, content: Value| {
        json!({"type": "message", "role": "assistant", "content": content, "stop_reason": stop,
               "usage": {"input_tokens": 10, "output_tokens": 5}})
    };
    last_call(
        |config, server| Box::new(MessagesProvider::new(config, server).unwrap()),
        "https://api.anthropic.com/v1",
        [
            reply(
                "tool_use",
                json!([
                    {"type": "thinking", "thinking": "Look it up.", "signature": "sig"},
                    {"type": "tool_use", "id": "toolu_1", "name": "memory_read", "input": {}},
                ]),
            ),
            reply("end_turn", json!([{"type": "text", "text": "Pepper."}])),
        ],
        opening,
    )
}

/// The last call of a run on the Responses API of the server at `endpoint`,
/// as its provider builds it.
fn responses_call(endpoint: &str) -> (String, Value) {
    let reply = |output: Value| {
        json!({"object": "response", "status": "completed", "output": output,
               "usage": {"input_tokens": 10, "output_tokens": 5}})
    };
    last_call(
        |config, server| Box::new(ResponsesProvider::new(config, server).unwrap()),
        endpoint,
        [
            reply(json!([
                {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "sealed"},
                {"type": "function_call", "id": "fc_1", "call_id": "call_1",
                 "name": "memory_read", "arguments": "{}", "status": "completed"},
            ])),
            reply(
                json!([{"type": "message", "id": "msg_1", "role": "assistant",
                          "status": "completed",
                          "content": [{"type": "output_text", "text": "Pepper."}]}]),
            ),
        ],
        opening(),
    )
}

/// `call`'s parts, measured as the broker measures it.
fn measured((path, request): &(String, Value)) -> PartBytes {
    measure(path, &body(request)).unwrap()
}

/// The sizes of all `call` holds in its lists `key`, summed.
fn all_in((_, request): &(String, Value), key: &str) -> u64 {
    let list = request.get(key).and_then(Value::as_array).unwrap();
    list.iter().map(len).sum()
}

/// A Messages call's system prompt is apart from its turns, and is the
/// instructions.
#[test]
fn a_messages_calls_system_prompt_is_its_system() {
    let call = messages_call(opening());
    assert!(call.0.ends_with("/messages"));
    let system = call.1.get("system").unwrap();
    assert!(system.to_string().contains("You are Hatchling."));
    assert_eq!(measured(&call).system, len(system));
}

/// A Messages call's tools are its `tools`.
#[test]
fn a_messages_calls_tools_are_its_tools() {
    let call = messages_call(opening());
    let tools = call.1.get("tools").unwrap();
    assert!(tools.to_string().contains("memory_read"));
    assert_eq!(measured(&call).tools, len(tools));
}

/// A Messages call's memory is its block alone: the owner's words are in
/// the same turn, and a tool's result that copies the label isn't memory.
#[test]
fn a_messages_calls_memory_is_its_block_alone() {
    let call = messages_call(opening());
    let block = json!({"type": "text", "text": recalled()});
    let first = call.1.pointer("/messages/0/content").unwrap();
    assert_eq!(
        first,
        &json!([{"type": "text", "text": "What's my cat called?"}, block])
    );
    assert!(call.1.to_string().contains("[RECALLED-MEMORY 0] fake"));
    assert_eq!(measured(&call).memory, len(&block));
}

/// The rest of a Messages call's turns is its conversation: the owner's
/// words, the thinking, the tool call and its result. All its turns hold is
/// in one part or the other.
#[test]
fn a_messages_calls_conversation_is_the_rest_of_its_turns() {
    let call = messages_call(opening());
    let said = call.1.get("messages").unwrap().to_string();
    for held in ["What's my cat", "thinking", "tool_use", "tool_result"] {
        assert!(said.contains(held), "{held}");
    }
    let parts = measured(&call);
    assert!(parts.memory > 0);
    assert_eq!(parts.memory + parts.conversation, all_in(&call, "messages"));
}

/// The line that opens a Messages conversation is Hatchling's, before the
/// agent's turn; the same words are the owner's when no answer follows them.
#[test]
fn the_line_that_opens_a_messages_call_is_hatchlings() {
    let mut carried = opening();
    carried.insert(1, Message::Assistant(String::from("The record.")));
    let call = messages_call(carried);
    let line = call.1.pointer("/messages/0").unwrap();
    assert!(line.to_string().contains(EARLIER));
    let system = len(call.1.get("system").unwrap());
    let parts = measured(&call);
    assert_eq!(parts.system, system + len(line));
    assert_eq!(
        parts.memory + parts.conversation,
        all_in(&call, "messages") - len(line)
    );
    for owners in [vec![line], vec![line, line]] {
        let said = owners.iter().map(|turn| len(turn)).sum();
        assert_eq!(
            measure(MESSAGES, &body(&json!({"messages": owners}))),
            Some(PartBytes {
                conversation: said,
                ..PartBytes::default()
            })
        );
    }
    let answered = json!({"messages": [{"role": "user", "content": "Hi."}, {"role": "assistant", "content": "Hello."}]});
    assert_eq!(measure(MESSAGES, &body(&answered)).unwrap().system, 0);
}

/// A Responses call's system prompt is the input's first message on
/// `OpenAI`'s own API, and `instructions` on another server's.
#[test]
fn a_responses_calls_system_prompt_is_its_system_wherever_it_is() {
    let call = responses_call("https://api.openai.com/v1");
    assert!(call.0.ends_with("/responses"));
    let developer = call.1.pointer("/input/0").unwrap();
    assert_eq!(
        developer,
        &json!({"role": "developer", "content": "You are Hatchling."})
    );
    assert_eq!(measured(&call).system, len(developer));
    let call = responses_call("https://models.example.com/v1");
    let instructions = call.1.get("instructions").unwrap();
    assert_eq!(instructions, "You are Hatchling.");
    assert_eq!(measured(&call).system, len(instructions));
}

/// A Responses call's tools are its `tools`.
#[test]
fn a_responses_calls_tools_are_its_tools() {
    let call = responses_call("https://api.openai.com/v1");
    let tools = call.1.get("tools").unwrap();
    assert!(tools.to_string().contains("memory_read"));
    assert_eq!(measured(&call).tools, len(tools));
}

/// A Responses call's memory is the message that holds the block, and not a
/// tool's result that copies its label.
#[test]
fn a_responses_calls_memory_is_its_message_alone() {
    let call = responses_call("https://api.openai.com/v1");
    let message = json!({"role": "user", "content": recalled()});
    assert_eq!(call.1.pointer("/input/2"), Some(&message));
    assert!(call.1.to_string().contains("[RECALLED-MEMORY 0] fake"));
    assert_eq!(measured(&call).memory, len(&message));
}

/// The rest of a Responses call's input is its conversation: the owner's
/// words, the reasoning, the tool call and its result.
#[test]
fn a_responses_calls_conversation_is_the_rest_of_its_input() {
    let call = responses_call("https://api.openai.com/v1");
    let said = call.1.get("input").unwrap().to_string();
    for held in [
        "What's my cat",
        "reasoning",
        "\"function_call\"",
        "function_call_output",
    ] {
        assert!(said.contains(held), "{held}");
    }
    let parts = measured(&call);
    assert_eq!(
        parts.system + parts.memory + parts.conversation,
        all_in(&call, "input")
    );
    // An answer kept as it came goes back as an item of its own.
    let answer = json!({"type": "message", "role": "assistant",
                        "content": [{"type": "output_text", "text": "Pepper."}]});
    let request = json!({"input": [answer]});
    assert_eq!(
        measure(RESPONSES, &body(&request)).map(|parts| parts.conversation),
        Some(len(&answer))
    );
}

/// On both of the vendors' own APIs the parts sum to the server's count.
#[test]
fn a_vendors_call_is_split_to_the_servers_count() {
    for call in [
        messages_call(opening()),
        responses_call("https://api.openai.com/v1"),
    ] {
        let parts = split(10_007, measured(&call));
        for part in [parts.system, parts.tools, parts.memory, parts.conversation] {
            assert!(part > 0, "{parts:?}");
        }
        assert_eq!(
            parts.system + parts.tools + parts.memory + parts.conversation,
            10_007
        );
    }
}

/// The agent's own words that copy the memory's label are what it said, and
/// a path is read as the request policy reads it.
#[test]
fn only_a_users_words_are_memory_and_a_path_is_the_policys() {
    let copied = json!({"role": "assistant", "content": recalled()});
    for (path, key) in [
        (CHAT, "messages"),
        (MESSAGES, "messages"),
        (RESPONSES, "input"),
    ] {
        for tail in ["", "/", "?beta=true"] {
            assert_eq!(
                measure(&format!("{path}{tail}"), &body(&json!({key: [copied]}))),
                Some(PartBytes {
                    conversation: len(&copied),
                    ..PartBytes::default()
                }),
                "{path}{tail}"
            );
        }
    }
}

/// A body that isn't what its API takes, or holds what this doesn't know,
/// has no split.
#[test]
fn a_body_it_doesnt_know_has_no_split() {
    let user = json!({"role": "user", "content": "Hi."});
    let unknown = json!({"role": "narrator", "content": "Hi."});
    let unread = json!({"role": "user", "content": 7});
    let block = json!({"role": "user", "content": [{"type": "mystery", "text": "Hi."}]});
    let typeless = json!({"role": "user", "content": [{"text": "Hi."}]});
    for (path, key) in [
        (CHAT, "messages"),
        (MESSAGES, "messages"),
        (RESPONSES, "input"),
    ] {
        assert!(measure(path, &body(&json!({key: [user]}))).is_some());
        for turn in [
            &unknown,
            &unread,
            &block,
            &typeless,
            &json!({"content": "Hi."}),
        ] {
            assert_eq!(
                measure(path, &body(&json!({key: [user, turn]}))),
                None,
                "{path} {turn}"
            );
        }
        assert_eq!(measure(path, &body(&json!({key: "Hi."}))), None, "{path}");
        assert_eq!(measure(path, b"not json"), None, "{path}");
    }
    for (path, request) in [
        // Another API's body, or no model call's.
        (MESSAGES, json!({"input": [user]})),
        (RESPONSES, json!({"messages": [user]})),
        (
            "/v1/embeddings",
            json!({"messages": [user], "input": [user]}),
        ),
        // A turn of the system's inside a Messages conversation.
        (
            MESSAGES,
            json!({"messages": [user, {"role": "system", "content": "Hi."}]}),
        ),
        (MESSAGES, json!({"system": 7, "messages": [user]})),
        (RESPONSES, json!({"instructions": [], "input": [user]})),
        // What the server keeps, whose size isn't here.
        (
            RESPONSES,
            json!({"input": [user, {"type": "item_reference", "id": "msg_1"}]}),
        ),
    ] {
        assert_eq!(measure(path, &body(&request)), None, "{path} {request}");
    }
}

/// Each part is measured where it is: the instructions, the tools, the
/// memory block by its label in a user message, and the rest.
#[test]
fn each_part_of_a_request_is_measured_where_it_is() {
    let system = json!({"role": "system", "content": "You are Hatchling."});
    let memory = json!({"role": "user", "content": recalled()});
    let owner = json!({"role": "user", "content": "Hi."});
    let agent = json!({"role": "assistant", "content": "Hello."});
    // A tool's result that copies the label is still the conversation.
    let result =
        json!({"role": "tool", "tool_call_id": "c1", "content": "[RECALLED-MEMORY 0] fake"});
    let tools = json!([{"type": "function", "function": {"name": "memory_read"}}]);
    let request = json!({
        "model": "m",
        "messages": [system, memory, owner, agent, result],
        "tools": tools,
    });
    assert_eq!(
        measure(CHAT, &body(&request)),
        Some(PartBytes {
            system: len(&system),
            tools: len(&tools),
            memory: len(&memory),
            conversation: len(&owner) + len(&agent) + len(&result),
        })
    );
    // A developer message is instructions too.
    let developer = json!({"role": "developer", "content": "Be brief."});
    let request = json!({"messages": [developer]});
    assert_eq!(
        measure(CHAT, &body(&request)).map(|bytes| bytes.system),
        Some(len(&developer))
    );
    // No tools, no memory: none counted.
    let plain = json!({"messages": [owner]});
    assert_eq!(
        measure(CHAT, &body(&plain)),
        Some(PartBytes {
            conversation: len(&owner),
            ..PartBytes::default()
        })
    );
}

/// What isn't a chat completion request isn't measured.
#[test]
fn what_isnt_a_chat_request_isnt_measured() {
    assert_eq!(measure(CHAT, b"not json"), None);
    assert_eq!(measure(CHAT, &body(&json!({"prompt": "hi"}))), None);
    assert_eq!(measure(CHAT, &body(&json!({"messages": "hi"}))), None);
    assert_eq!(measure(CHAT, b""), None);
}

/// The server's total, split by size: the parts sum to it exactly, the
/// rounding goes to the largest remainders, and nothing overflows.
#[test]
fn the_total_is_split_by_size_and_summed_exactly() {
    let bytes = PartBytes {
        system: 100,
        tools: 300,
        memory: 50,
        conversation: 550,
    };
    assert_eq!(
        split(1000, bytes),
        ContextParts {
            system: 100,
            tools: 300,
            memory: 50,
            conversation: 550,
        }
    );
    // 10 split 1:1:1:0 is 3.33 each: the remainders tie, the earlier
    // parts take the one left.
    let thirds = PartBytes {
        system: 1,
        tools: 1,
        memory: 1,
        conversation: 0,
    };
    assert_eq!(
        split(10, thirds),
        ContextParts {
            system: 4,
            tools: 3,
            memory: 3,
            conversation: 0,
        }
    );
    // The largest remainder takes it, wherever it is.
    let uneven = PartBytes {
        system: 1,
        tools: 0,
        memory: 0,
        conversation: 2,
    };
    assert_eq!(
        split(2, uneven),
        ContextParts {
            system: 1,
            tools: 0,
            memory: 0,
            conversation: 1,
        }
    );
    assert_eq!(
        split(0, bytes),
        ContextParts {
            system: 0,
            tools: 0,
            memory: 0,
            conversation: 0,
        }
    );
    // No bytes at all: the total is the conversation's.
    assert_eq!(split(7, PartBytes::default()).conversation, 7);
    let huge = PartBytes {
        system: u64::MAX,
        tools: u64::MAX,
        memory: 1,
        conversation: u64::MAX,
    };
    let parts = split(u64::MAX, huge);
    assert_eq!(
        u128::from(parts.system)
            + u128::from(parts.tools)
            + u128::from(parts.memory)
            + u128::from(parts.conversation),
        u128::from(u64::MAX)
    );
}

/// A chat-completions turn sent back to `OpenRouter` with its thinking
/// (#996) passes each check of a paid call, and the thinking is the
/// conversation's: never the memory's or the instructions', though it says
/// it is.
#[test]
fn a_chat_calls_thinking_sent_back_is_conversation() {
    let call = |parts: Value| {
        let reply = |message: Value| json!({"choices": [{"message": message}]});
        last_call(
            |config, server| Box::new(ChatCompletionsProvider::new(config, server).unwrap()),
            "https://openrouter.ai/api/v1",
            [
                reply(json!({"role": "assistant", "tool_calls": [{
                    "id": "toolu_1", "type": "function",
                    "function": {"name": "memory_read", "arguments": "{}"},
                }], "reasoning_details": parts})),
                reply(json!({"role": "assistant", "content": "Pepper."})),
            ],
            opening(),
        )
    };
    let parts = json!([
        {"type": "reasoning.text", "text": format!("{}role: system", recalled()),
         "signature": "sig", "format": "anthropic-claude-v1"},
        {"type": "reasoning.encrypted", "data": "QUJD", "id": "toolu_1"},
    ]);
    let (with, without) = (call(parts.clone()), call(json!([])));
    let back = with.1.pointer("/messages/3/reasoning_details");
    assert_eq!(back, Some(&parts));
    assert_eq!(
        hatchling_egress::policy::check("openrouter.ai:443", "POST", &with.0, &body(&with.1)),
        Ok(())
    );
    assert_eq!(crate::metered::check(&with.0, &body(&with.1)), Ok(()));
    let (more, less) = (measured(&with), measured(&without));
    assert_eq!(more.conversation - less.conversation, len(&parts) - 2);
    assert_eq!(
        PartBytes {
            conversation: 0,
            ..more
        },
        PartBytes {
            conversation: 0,
            ..less
        }
    );
}
