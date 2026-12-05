//! What a model call to a provider that charges may ask for (WO-066).
//!
//! The broker counts what a paid call cost from its reply's usage, at the
//! standard tier ([`crate::prices`]), and holds the owner's limits to that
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
//! - **is a chat-completions stream that doesn't ask for its usage**
//!   (`stream_options.include_usage: true`): without it, the reply says
//!   nothing of the tokens a model thought with.
//!
//! - **isn't a JSON object:** the model request policy refuses it too
//!   ([`hatchling_egress::policy`]); this check doesn't lean on that.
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
    let path = hatchling_egress::policy::endpoint_path(path);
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
