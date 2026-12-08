//! What a model call to a provider that charges may ask for (WO-066).
//!
//! The broker counts what a paid call cost from its reply's usage, at the
//! standard tier or the dearer one its reply says it ran at
//! ([`crate::prices`]), and holds the owner's limits to that
//! count ([`crate::usage`]). A call the agent writes could ask for more
//! than that count sees: a dearer tier, a longer-lived cache, or a stream
//! that leaves its usage out. So a counted call (a model call, or
//! embeddings: [`crate::usage::is_counted`]) to `OpenAI`, Anthropic or
//! `OpenRouter` is refused, before it goes, when its request:
//!
//! - **asks for a dearer tier:** a `service_tier` other than the standard
//!   one (`default`, `standard_only`), the cheaper `flex`, or `auto`, which
//!   is what leaving it out asks for; a `speed`
//!   other than `standard` (Anthropic's fast mode is priced higher); an
//!   `inference_geo` other than `global` (a region is priced at 1.1x);
//! - **sets its cache's lifetime** with `prompt_cache_options`, whose
//!   longer lifetimes are priced higher;
//! - **doesn't carry its whole input:** it names `previous_response_id` or
//!   `conversation`, gives an item of a Responses call's `input` that isn't
//!   one it carries whole ([`carried`]), or gives content the provider
//!   keeps by its id: a file (`file_id`), or a chat reply's audio. The
//!   provider reads those into the call where its count can't see them: a
//!   call cut short is counted from what it sent ([`crate::usage`]);
//! - **may be answered by another model:** fallback models (`models`,
//!   `fallbacks`, `route`) or a preset (`preset`, or a `model` named
//!   `@preset/…`, or anything else beginning `@`). A call cut short is
//!   priced at the model it named, which may not be the one billed. So is
//!   one that chooses who serves it (`provider`), at what they charge;
//! - **asks for more than one answer** (`n` other than 1): each is billed,
//!   and a call cut short is counted as one;
//! - **is a chat-completions stream that doesn't ask for its usage**
//!   (`stream_options.include_usage: true`): without it, the reply says
//!   nothing of the tokens a model thought with.
//!
//! - **isn't a JSON object:** the model request policy refuses it too
//!   ([`hatchling_egress::policy`]); this check doesn't lean on that.
//!
//! It does lean on the policy, which every model request meets first, for
//! the rest: a key named twice is refused by its strict reader before this
//! one reads the body, and a tool the vendor runs, a stored prompt, or
//! content by URL, by its refusals. So a tool's definition, which only a
//! tool the vendor runs would read a stored file from, isn't read here.
//!
//! Hatchling's own providers ask for none of these, and their streams ask
//! for their usage. An account that runs at a dearer tier by default is
//! read from the reply instead ([`crate::usage`]). A key a provider adds
//! later that raises a price is read when it's known; [`crate::prices`]
//! is dated.

use serde_json::Value;

/// Why a paid call was refused: safe to log, and to answer with.
pub type Refusal = &'static str;

const TIER: Refusal = "a paid model call may not ask for a dearer tier: service_tier, speed and inference_geo stay at the standard price";
const CACHE_LIFETIME: Refusal =
    "a paid model call may not set its cache's lifetime with prompt_cache_options";
const NO_USAGE: Refusal =
    "a paid chat-completions stream must ask for its usage: stream_options.include_usage: true";
const NOT_AN_OBJECT: Refusal = "a paid model call's body must be a JSON object";
const NOT_CARRIED: Refusal = "a paid model call must carry its whole input: not previous_response_id or conversation, nor an input item, file or audio the provider keeps, by its id";

const ROUTED: Refusal = "a paid model call must name the one model it's priced at: no fallback models (models, fallbacks, route), preset or provider";
const CHOICES: Refusal = "a paid model call may ask for one answer: n must be 1";

/// The root keys that let another model answer a call than the one it
/// names, or at another price: `OpenRouter`'s fallbacks, presets and choice
/// of who serves it. `null` names none.
const ROUTING_KEYS: [&str; 5] = ["models", "fallbacks", "route", "preset", "provider"];

/// The root keys that name input the provider keeps: a stored response
/// or conversation, read into the call unseen. `null` names none.
const HELD_KEYS: [&str; 2] = ["previous_response_id", "conversation"];

/// The root keys that choose a call's price, each with the values that
/// keep it at the standard price or below.
const PRICED_KEYS: [(&str, &[&str]); 3] = [
    (
        "service_tier",
        &["auto", "default", "standard_only", "flex"],
    ),
    ("speed", &["standard"]),
    ("inference_geo", &["global"]),
];

/// Checks a counted call to `path` with `body`, bound for a provider that
/// charges.
///
/// # Errors
///
/// The [`Refusal`] that stopped it.
pub fn check(path: &str, body: &[u8]) -> Result<(), Refusal> {
    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(body) else {
        return Err(NOT_AN_OBJECT);
    };
    for (key, standard) in PRICED_KEYS {
        if root.get(key).is_some_and(|value| {
            !value
                .as_str()
                .is_some_and(|value| standard.contains(&value))
        }) {
            return Err(TIER);
        }
    }
    if root.contains_key("prompt_cache_options") {
        return Err(CACHE_LIFETIME);
    }
    if ROUTING_KEYS
        .iter()
        .any(|key| root.get(*key).is_some_and(|value| !value.is_null()))
        || root
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(|model| model.trim_start().starts_with('@'))
    {
        return Err(ROUTED);
    }
    if root
        .get("n")
        .is_some_and(|n| !n.is_null() && n.as_u64() != Some(1))
    {
        return Err(CHOICES);
    }
    let path = hatchling_egress::policy::endpoint_path(path);
    let referenced = path.ends_with("/responses")
        && matches!(root.get("input"), Some(Value::Array(input)) if !input.iter().all(carried));
    if HELD_KEYS
        .iter()
        .any(|key| root.get(*key).is_some_and(|value| !value.is_null()))
        || referenced
        || root.get("file_id").is_some_and(Value::is_string)
        || root
            .iter()
            .any(|(key, value)| key != "tools" && kept_by_id(value))
    {
        return Err(NOT_CARRIED);
    }
    let streamed = root
        .get("stream")
        .is_some_and(|stream| stream != &Value::Bool(false));
    let usage = root
        .get("stream_options")
        .and_then(|options| options.get("include_usage"))
        == Some(&Value::Bool(true));
    if path.ends_with("/chat/completions") && streamed && !usage {
        return Err(NO_USAGE);
    }
    Ok(())
}

/// Whether an item of a Responses call's `input` is one the call carries
/// whole, rather than one the provider fills in from what it keeps:
/// - a message with a string `role`, typed `message` or not;
/// - a function, custom tool or local shell call, or a call's output;
/// - a reasoning or compaction item with its sealed `encrypted_content`.
///
/// Any other is refused, as the policy refuses the agent's
/// ([`hatchling_egress::policy`]). That includes an `item_reference`, an
/// item with no string `role` and no `type`, both of which the API reads
/// as a reference by `id`; a reasoning item it would look up by its `id`;
/// an output item given back by its `id` alone (an image generation's);
/// and any item type the API adds later.
fn carried(item: &Value) -> bool {
    let Value::Object(item) = item else {
        return false;
    };
    let kind = match item.get("type") {
        None => "message",
        Some(Value::String(kind)) => kind.as_str(),
        Some(_) => return false,
    };
    match kind {
        "message" => item.get("role").is_some_and(Value::is_string),
        "function_call"
        | "function_call_output"
        | "custom_tool_call"
        | "custom_tool_call_output"
        | "local_shell_call" => true,
        "reasoning" | "compaction" => item.get("encrypted_content").is_some_and(Value::is_string),
        _ => false,
    }
}

/// Whether `value` gives content the provider keeps, by its id: a file
/// (a `file_id` that's a string), or a chat reply's audio (an `audio`
/// object with a string `id`, read back into the call). An Anthropic
/// `tool_use` block's object `input`, the arguments of the model's own
/// earlier call, isn't read: the provider doesn't read it for content.
fn kept_by_id(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(kept_by_id),
        Value::Object(object) => {
            if object.get("file_id").is_some_and(Value::is_string)
                || object
                    .get("audio")
                    .is_some_and(|audio| audio.get("id").is_some_and(Value::is_string))
            {
                return true;
            }
            let tool_call = object.get("type").and_then(Value::as_str) == Some("tool_use")
                && matches!(object.get("input"), Some(Value::Object(_)));
            object
                .iter()
                .filter(|(key, _)| !(tool_call && key.as_str() == "input"))
                .any(|(_, value)| kept_by_id(value))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn check_json(path: &str, body: &Value) -> Result<(), Refusal> {
        check(path, body.to_string().as_bytes())
    }

    /// `asked` with `key` set to `value`.
    fn with(mut asked: Value, key: &str, value: Value) -> Value {
        asked.as_object_mut().unwrap().insert(key.to_owned(), value);
        asked
    }

    /// What Hatchling's own providers send passes: a chat stream that asks
    /// for its usage, a Responses call, a Messages call, embeddings.
    #[test]
    fn hatchlings_own_calls_pass() {
        let chat = json!({
            "model": "gpt-6.1-terra",
            "messages": [],
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        let responses =
            json!({"model": "gpt-6.1-terra", "input": [], "store": false, "stream": true});
        let messages =
            json!({"model": "claude-opus-5-5", "messages": [], "stream": true, "max_tokens": 9});
        let embeddings = json!({"model": "text-embedding-3-small", "input": ["a"]});
        assert_eq!(check_json("/v1/chat/completions", &chat), Ok(()));
        assert_eq!(
            check_json("/v1/chat/completions", &json!({"messages": []})),
            Ok(())
        );
        assert_eq!(check_json("/v1/responses", &responses), Ok(()));
        assert_eq!(check_json("/v1/messages", &messages), Ok(()));
        assert_eq!(check_json("/v1/embeddings", &embeddings), Ok(()));
        // The standard tier, or a cheaper one, may be asked for by name.
        for (key, value) in [
            ("service_tier", "auto"),
            ("service_tier", "default"),
            ("service_tier", "standard_only"),
            ("service_tier", "flex"),
            ("speed", "standard"),
            ("inference_geo", "global"),
        ] {
            let asked = with(messages.clone(), key, json!(value));
            assert_eq!(check_json("/v1/messages", &asked), Ok(()), "{key}: {value}");
        }
    }

    /// A body that isn't a JSON object is refused: it can't be read for
    /// what it asks.
    #[test]
    fn a_body_that_isnt_an_object_is_refused() {
        let bodies: [&[u8]; 5] = [b"not json", b"[]", b"", b"\"standard\"", b"{\"a\":"];
        for body in bodies {
            assert_eq!(check("/v1/messages", body), Err(NOT_AN_OBJECT), "{body:?}");
        }
    }

    /// A dearer tier, by any of its keys, at any endpoint, is refused;
    /// so is a value that isn't a name.
    #[test]
    fn a_dearer_tier_is_refused() {
        for (key, value) in [
            ("service_tier", json!("priority")),
            ("service_tier", json!("fast")),
            ("service_tier", json!("scale")),
            ("service_tier", json!(null)),
            ("service_tier", json!(["default"])),
            ("speed", json!("fast")),
            ("speed", json!(2)),
            ("inference_geo", json!("us")),
            ("inference_geo", json!("eu")),
        ] {
            for path in ["/v1/chat/completions", "/v1/responses", "/v1/messages/"] {
                let asked = with(json!({"model": "m", "messages": []}), key, value.clone());
                assert_eq!(
                    check_json(path, &asked),
                    Err(TIER),
                    "{key}: {value} at {path}"
                );
            }
        }
    }

    /// A cache's lifetime may not be set, at any length.
    #[test]
    fn a_cache_lifetime_is_refused() {
        for options in [json!({"ttl": "12h"}), json!({"ttl": "30m"}), json!({})] {
            let asked = json!({"model": "m", "input": [], "prompt_cache_options": options});
            assert_eq!(check_json("/v1/responses", &asked), Err(CACHE_LIFETIME));
        }
    }

    /// A call another model may answer is refused: fallback models, a
    /// route, or a preset, by its key or its model's name. So is one that
    /// asks for more than one answer. `null` asks for neither (WO-066).
    #[test]
    fn a_call_another_model_may_answer_or_with_several_answers_is_refused() {
        let chat = json!({"model": "x/y:free", "messages": [], "stream": true, "stream_options": {"include_usage": true}});
        for (key, value) in [
            ("models", json!(["anthropic/claude-opus-5.5"])),
            ("models", json!([])),
            ("fallbacks", json!([{"model": "anthropic/claude-opus-5.5"}])),
            ("route", json!("fallback")),
            ("preset", json!("mine")),
            ("provider", json!({"only": ["x/fast"]})),
            ("provider", json!({})),
            ("model", json!("@preset/mine")),
            ("model", json!(" @preset/mine:free")),
        ] {
            for path in [
                "/api/v1/chat/completions",
                "/api/v1/messages",
                "/api/v1/responses",
            ] {
                let asked = with(chat.clone(), key, value.clone());
                assert_eq!(
                    check_json(path, &asked),
                    Err(ROUTED),
                    "{key}: {value} at {path}"
                );
            }
        }
        for (key, value) in [
            ("n", json!(2)),
            ("n", json!(0)),
            ("n", json!(1.0)),
            ("n", json!("1")),
        ] {
            let asked = with(chat.clone(), key, value.clone());
            assert_eq!(
                check_json("/v1/chat/completions", &asked),
                Err(CHOICES),
                "{key}: {value}"
            );
        }
        for (key, value) in [
            ("models", json!(null)),
            ("fallbacks", json!(null)),
            ("route", json!(null)),
            ("preset", json!(null)),
            ("provider", json!(null)),
            ("n", json!(null)),
            ("n", json!(1)),
            ("model", json!("openai/gpt-6-luna")),
        ] {
            let asked = with(chat.clone(), key, value.clone());
            assert_eq!(
                check_json("/v1/chat/completions", &asked),
                Ok(()),
                "{key}: {value}"
            );
        }
    }

    /// A call that doesn't carry its whole input is refused: one naming a
    /// stored response or conversation, an input item by reference, or a
    /// file by its id, anywhere it's content.
    #[test]
    fn input_the_provider_keeps_is_refused() {
        let responses = json!({"model": "m", "stream": true, "max_output_tokens": 8});
        for (key, value) in [
            ("previous_response_id", json!("resp_1")),
            ("previous_response_id", json!({"id": "resp_1"})),
            ("conversation", json!("conv_1")),
            ("conversation", json!({"id": "conv_1"})),
        ] {
            let asked = with(responses.clone(), key, value.clone());
            assert_eq!(
                check_json("/v1/responses", &asked),
                Err(NOT_CARRIED),
                "{key}: {value}"
            );
        }
        for item in [
            json!({"type": "item_reference", "id": "msg_1"}),
            json!({"id": "msg_1"}),
            json!({"type": "reasoning", "id": "rs_1", "summary": []}),
            json!({"type": "reasoning", "id": "rs_1", "encrypted_content": null}),
            json!({"type": 7, "role": "user", "content": "hi"}),
            json!({"id": "msg_1", "role": null}),
            json!({"type": "message", "id": "msg_1"}),
            json!({"type": "image_generation_call", "id": "ig_1"}),
            json!({"type": "web_search_call", "id": "ws_1"}),
            json!({"type": "compaction", "id": "cmp_1"}),
            json!("a string"),
        ] {
            let asked = with(responses.clone(), "input", json!([item]));
            for path in ["/v1/responses", "/api/v1/responses/", "/v1/responses?x=1"] {
                assert_eq!(
                    check_json(path, &asked),
                    Err(NOT_CARRIED),
                    "{asked} at {path}"
                );
            }
        }
        let file = json!({"type": "document", "source": {"type": "file", "file_id": "file_1"}});
        let messages = json!({
            "model": "m",
            "max_tokens": 8,
            "messages": [{"role": "user", "content": [file]}],
        });
        assert_eq!(check_json("/v1/messages", &messages), Err(NOT_CARRIED));
        // Kept content by its id, wherever it's content: a tool's result,
        // a chat file, a container upload, a chat reply's audio, the root.
        for (path, asked) in [
            (
                "/v1/messages",
                json!({"messages": [{"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t", "content": [file]},
                ]}]}),
            ),
            (
                "/v1/messages",
                json!({"messages": [{"role": "user", "content": [
                    {"type": "container_upload", "file_id": "file_1"},
                ]}]}),
            ),
            (
                "/v1/chat/completions",
                json!({"messages": [{"role": "user", "content": [
                    {"type": "file", "file": {"file_id": "file_1"}},
                ]}]}),
            ),
            (
                "/v1/chat/completions",
                json!({"messages": [
                    {"role": "assistant", "audio": {"id": "audio_1"}},
                ]}),
            ),
            (
                "/v1/responses",
                json!({"input": [{"type": "function_call_output", "call_id": "c", "output": [
                    {"type": "input_file", "file_id": "file_1"},
                ]}]}),
            ),
            ("/v1/messages", json!({"file_id": "file_1", "messages": []})),
            // Only a tool call's object `input` is passed over.
            (
                "/v1/messages",
                json!({"messages": [{"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t", "name": "f", "input": [{"file_id": "file_1"}]},
                ]}]}),
            ),
        ] {
            assert_eq!(
                check_json(path, &asked),
                Err(NOT_CARRIED),
                "{asked} at {path}"
            );
        }
        let input_file =
            json!([{"role": "user", "content": [{"type": "input_file", "file_id": "file_1"}]}]);
        assert_eq!(
            check_json("/v1/responses", &with(responses, "input", input_file)),
            Err(NOT_CARRIED)
        );
    }

    /// A call that carries its whole input goes: shapes like what Claude
    /// Code and the Codex CLI send, a reasoning or compaction item sealed, a
    /// `null` reference, a file named only in a tool's definition or in
    /// the arguments of the model's own earlier call, audio given whole.
    #[test]
    fn input_carried_whole_goes() {
        let carried = json!({
            "model": "m",
            "stream": true,
            "store": false,
            "previous_response_id": null,
            "conversation": null,
            "input": [
                {"role": "user", "content": "hi"},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "a"}]},
                {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "sealed"},
                {"type": "function_call", "call_id": "c", "name": "f", "arguments": "{\"file_id\":\"f\"}"},
                {"type": "function_call_output", "call_id": "c", "output": "ok"},
                {"type": "local_shell_call", "id": "lsh_1", "call_id": "d", "action": {}},
                {"type": "custom_tool_call", "call_id": "e", "name": "g", "input": "x"},
                {"type": "custom_tool_call_output", "call_id": "e", "output": "ok"},
                {"type": "compaction", "id": "cmp_1", "encrypted_content": "sealed"},
            ],
            "tools": [{"type": "function", "name": "f", "parameters": {"file_id": "file_example"}}],
        });
        assert_eq!(check_json("/v1/responses", &carried), Ok(()));
        let messages = json!({
            "model": "m",
            "max_tokens": 8,
            "messages": [
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {"file_id": "f"}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]},
            ],
            "tools": [{"name": "f", "input_schema": {"examples": [{"file_id": "file_example"}]}}],
        });
        assert_eq!(check_json("/v1/messages", &messages), Ok(()));
        let audio = json!({"model": "m", "messages": [
            {"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}]},
        ]});
        assert_eq!(check_json("/v1/chat/completions", &audio), Ok(()));
        // An item by reference means nothing outside a Responses call.
        let chat = json!({"model": "m", "input": [{"id": "x"}], "messages": []});
        assert_eq!(check_json("/v1/chat/completions", &chat), Ok(()));
    }

    /// A chat-completions stream must ask for its usage; one that isn't
    /// a stream, or isn't chat completions, needn't.
    #[test]
    fn a_chat_stream_must_ask_for_its_usage() {
        for (stream, options) in [
            (json!(true), None),
            (json!(true), Some(json!({}))),
            (json!(true), Some(json!({"include_usage": false}))),
            (json!(true), Some(json!({"include_usage": "true"}))),
            (json!(1), None),
            (json!("yes"), None),
        ] {
            let mut asked = json!({"model": "m", "messages": [], "stream": stream});
            if let Some(options) = options {
                asked = with(asked, "stream_options", options);
            }
            for path in [
                "/v1/chat/completions",
                "/api/v1/chat/completions/",
                "/v1/chat/completions?x=1",
            ] {
                assert_eq!(check_json(path, &asked), Err(NO_USAGE), "{asked} at {path}");
            }
            assert_eq!(check_json("/v1/messages", &asked), Ok(()), "{asked}");
        }
        let unstreamed = json!({"model": "m", "messages": [], "stream": false});
        assert_eq!(check_json("/v1/chat/completions", &unstreamed), Ok(()));
    }
}
