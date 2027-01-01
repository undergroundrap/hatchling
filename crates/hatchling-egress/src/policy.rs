//! The request policy for model APIs (WO-008).
//!
//! A model vendor's API can fetch on the caller's behalf: an image or a
//! document named by URL, a server-side search or fetch tool, a remote
//! tool server. A hostile cell allowed to reach a vendor could ask it to
//! fetch an attacker's URL, and carry data out to a host the allowlist
//! never named. So the proxy and the harness relay read a model request
//! before it leaves, and refuse it if, anywhere in its JSON body, it
//! carries:
//!
//! - **content by URL:** a block whose `type` is `url`, or an
//!   `image_url`, `file_url`, `audio_url`, `video_url` or `document_url`
//!   that names anything but a `data:` URI (content sent inline passes);
//! - **a tool the vendor runs:** any tool whose `type` isn't one the
//!   caller runs itself ([`CLIENT_TOOL_TYPES`], [`CLIENT_TOOL_FAMILIES`]);
//! - **a remote tool server or the vendor's own search:**
//!   `mcp_servers`, `web_search_options`, a `plugins` list, a stored
//!   prompt (`prompt` by `id`, which can carry tools set on the vendor's
//!   side), or a model that searches on its own (`:online`).
//!
//! The agent's own model calls (through the egress proxy, [`check`]) are
//! held to more, which a coding harness relayed in the owner's account
//! ([`check_body`]) may use (WO-066):
//!
//! - **the vendor's own state:** a `container` to run code or skills in,
//!   `context_management` (the vendor editing or compacting the
//!   conversation unseen), or a file the vendor holds, given by its
//!   `file_id` anywhere but a tool's definition;
//! - **state the Responses API keeps on the vendor's side** (slice 3): a
//!   call to a Responses endpoint must say `store: false`, and may not
//!   name `previous_response_id`, `conversation`, `prompt`, `background`
//!   or `background_options`, or give an item of its `input` by reference.
//!   It carries the whole conversation itself.
//!
//! Unknown is refused: a vendor's new server-side tool type stays
//! refused until it's reviewed and listed here. What a prompt says is
//! never filtered; text passes as text. A tool call's own `input` isn't
//! read either: it's what a tool the caller runs was asked, not something
//! the vendor acts on.
//!
//! The body is read strictly: it must be JSON, and an object may not
//! name a key twice, since a parser that kept the other copy could see a
//! different request than this one did.
//!
//! **Where it applies.** Every request to a model endpoint, a `POST` to
//! a path ending in one of [`MODEL_ENDPOINTS`], on any destination. A
//! destination the allowlist names that is a known model vendor
//! ([`MODEL_VENDORS`], and `OpenAI`'s regional hosts such as
//! `eu.api.openai.com`) is open to those endpoints and its model list
//! only: a vendor's batch, file and assistant APIs would carry a request
//! this policy never reads. The harness relay already holds each vendor
//! to its own API; it checks every body it relays.
//!
//! **A model server on this machine** ([`check_local`]) is open to the
//! same endpoints and its model list only, and a call to it names nothing
//! at its root but [`LOCAL_CALL_KEYS`]. It runs outside every cell and can
//! do more than answer. Nor is it asked for a model that Ollama runs on
//! its own servers ([`cloud_model`]): a model on this machine is one that
//! runs on it. Some local servers read a key in any case (Go's JSON does),
//! so a key this policy reads must be written in lower case, as every one
//! of these APIs writes it. A coding harness relayed to such a server is
//! held to the last two ([`check_local_body`]).

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

/// Why the policy refused a request: safe to log, and to answer with.
pub type Refusal = &'static str;

/// The endpoints a model request goes to, as the end of its path:
/// `OpenAI`'s chat completions and responses, Anthropic's messages and
/// their token count, and embeddings.
pub const MODEL_ENDPOINTS: [&str; 5] = [
    "/chat/completions",
    "/responses",
    "/messages",
    "/messages/count_tokens",
    "/embeddings",
];

/// The path an endpoint is matched by: `path` without its query string
/// or trailing slashes.
///
/// A trailing slash routes to the same endpoint on some servers (#681).
/// The policy, the proxy and the broker's usage meter each match an
/// endpoint by this, so none reads a request as another endpoint than
/// the others do (#1008).
#[must_use]
pub fn endpoint_path(path: &str) -> &str {
    path.split_once('?')
        .map_or(path, |(path, _)| path)
        .trim_end_matches('/')
}

/// Hosts of model vendors whose APIs fetch on request, or route to one
/// that does. A destination on one of them is open to
/// [`MODEL_ENDPOINTS`] and `GET` of its model list only.
pub const MODEL_VENDORS: [&str; 10] = [
    "api.openai.com",
    "api.anthropic.com",
    "generativelanguage.googleapis.com",
    "openrouter.ai",
    "api.mistral.ai",
    "api.groq.com",
    "api.x.ai",
    "api.deepseek.com",
    "api.together.xyz",
    "api.fireworks.ai",
];

/// Whether `host` is a model vendor's: one of [`MODEL_VENDORS`], or one
/// of `OpenAI`'s regional hosts ([`regional_openai`]), in any case and
/// with or without trailing dots.
fn vendor(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    regional_openai(host)
        || MODEL_VENDORS
            .iter()
            .any(|vendor| vendor.eq_ignore_ascii_case(host))
}

/// Whether `host` is one of `OpenAI`'s regional hosts, as `eu.api.openai.com`.
///
/// Any name of letters, digits, hyphens and dots before `api.openai.com`
/// is one, in any case, with or without trailing dots, so a region
/// `OpenAI` adds later is held as one.
#[must_use]
pub fn regional_openai(host: &str) -> bool {
    const OPENAI: &str = ".api.openai.com";
    let host = host.trim_end_matches('.');
    let Some(at) = host.len().checked_sub(OPENAI.len()) else {
        return false;
    };
    host.get(at..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(OPENAI))
        && host.get(..at).is_some_and(|name| {
            !name.is_empty()
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
        })
}

/// Tool types the caller runs itself: a function, a free-form custom
/// tool, Codex's local shell.
pub const CLIENT_TOOL_TYPES: [&str; 3] = ["function", "custom", "local_shell"];

/// Families of versioned tool types the caller runs itself.
///
/// Anthropic's bash, text editor, computer use and memory tools, and
/// `OpenAI`'s computer use: the vendor defines their schema, and the
/// caller carries them out.
pub const CLIENT_TOOL_FAMILIES: [&str; 4] = ["bash_", "text_editor_", "computer_", "memory_"];

/// Keys that name content by URL.
const URL_KEYS: [&str; 5] = [
    "image_url",
    "file_url",
    "audio_url",
    "video_url",
    "document_url",
];

/// Keys that hold content itself, which some vendors also take an address
/// in: a file's, and a sound's.
const INLINE_KEYS: [&str; 2] = ["file_data", "input_audio"];

/// Keys that ask the vendor to reach a remote tool server or search the
/// web, whatever their value.
const REMOTE_KEYS: [&str; 2] = ["mcp_servers", "web_search_options"];

/// Keys of a request's root that have the vendor act beyond answering:
/// run code or skills in a container of its own, or edit or compact the
/// conversation where nobody sees it (WO-066). Read at the root alone, so
/// a tool whose arguments name a container isn't refused for it.
const VENDOR_STATE_KEYS: [&str; 2] = ["container", "context_management"];

/// The keys the root of the agent's own Responses request may name
/// (slice 3), the ones its provider sends. Any other is refused, so a key
/// the API adds later is refused until it's read. Those it refuses now
/// include the ones that keep or name state on the vendor's side
/// (`previous_response_id`, `conversation`, `prompt`, `background`,
/// `prompt_cache_options`, which can name a stored response, and
/// `prompt_cache_retention`), and `truncation`, which has the vendor drop
/// part of the conversation unseen.
const RESPONSES_KEYS: [&str; 19] = [
    "model",
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning",
    "include",
    "store",
    "stream",
    "stream_options",
    "max_output_tokens",
    "text",
    "temperature",
    "top_p",
    "top_logprobs",
    "prompt_cache_key",
    "service_tier",
    "safety_identifier",
];

/// What a call to a model server on this machine may name at its root:
/// what the agent's calls do, and how the model is sampled. Any other
/// could be a feature of the server's own, such as a search. A Responses
/// call may name [`RESPONSES_KEYS`] too.
const LOCAL_CALL_KEYS: [&str; 24] = [
    "model",
    "messages",
    "system",
    "input",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "seed",
    "stop",
    "response_format",
    "reasoning",
    "reasoning_effort",
    "thinking",
    "output_config",
    "cache_control",
    "service_tier",
    "store",
    "stream",
    "stream_options",
    "dimensions",
];

const NOT_JSON: Refusal = "a model request's body must be JSON, each key named once";
const URL_CONTENT: Refusal = "a model request may not give content by URL";
const FILE_CONTENT: Refusal = "a model request may not give content by a file the vendor holds";
const KEPT: Refusal =
    "the agent's Responses call must say store: false and carry its whole conversation itself";
const STORED: Refusal = "the agent's model call may not have the vendor store it";
const VENDOR_STATE: Refusal =
    "a model request may not run code in the vendor's container or have it edit the conversation";
const SERVER_TOOL: Refusal = "a model request may not use a tool the vendor runs";
const REMOTE: Refusal = "a model request may not reach a remote tool server or search the web";
const ENDPOINT: Refusal =
    "a model vendor is open to its chat, responses, messages, embeddings and model list only";
const LOCAL_ENDPOINT: Refusal = "a model server on this machine is open to its chat, responses, messages, embeddings and model list only";
const LOCAL_CALL: Refusal =
    "a call to a model server on this machine may ask for a model's answer and nothing else";
const LOCAL_KEYS: Refusal =
    "a request to a model server on this machine must name its keys in lower case";
const LOCAL_CLOUD: Refusal =
    "a model server on this machine may not be asked for a model it runs somewhere else";

/// Checks a request to `destination` (`host:port`): a model vendor's
/// endpoint, then, for a model request, its body.
///
/// # Errors
///
/// The [`Refusal`] that stopped it.
pub fn check(destination: &str, method: &str, path: &str, body: &[u8]) -> Result<(), Refusal> {
    let path = endpoint_path(path);
    let host = destination
        .rsplit_once(':')
        .map_or(destination, |(host, _)| host);
    if vendor(host) && !model_route(method, path) {
        return Err(ENDPOINT);
    }
    check_call(method, path, body).map(drop)
}

/// Checks a request to a model server on this machine: what [`check`]
/// does, and what such a server is held to (see the [module docs](self)).
///
/// # Errors
///
/// The [`Refusal`] that stopped it.
pub fn check_local(method: &str, path: &str, body: &[u8]) -> Result<(), Refusal> {
    let path = endpoint_path(path);
    if !model_route(method, path) || relayed(path) {
        return Err(LOCAL_ENDPOINT);
    }
    let Some(request) = check_call(method, path, body)? else {
        return Ok(());
    };
    answered_here(&request)?;
    let known = |key: &String| {
        LOCAL_CALL_KEYS.contains(&key.as_str())
            || (path.ends_with("/responses") && RESPONSES_KEYS.contains(&key.as_str()))
    };
    if request
        .as_object()
        .is_some_and(|root| root.keys().all(known))
    {
        Ok(())
    } else {
        Err(LOCAL_CALL)
    }
}

/// Checks a request a coding harness is relayed to a model server on this
/// machine: what [`check_body`] does, and that such a server reads the
/// request this policy read, for a model that runs here.
///
/// # Errors
///
/// The [`Refusal`] that stopped it.
pub fn check_local_body(body: &[u8]) -> Result<(), Refusal> {
    scan_body(body, Reach::Harness)?
        .as_ref()
        .map_or(Ok(()), answered_here)
}

/// Checks that a server on this machine reads `request` as this policy
/// did ([`plainly_keyed`]), and isn't asked for a [`cloud_model`].
fn answered_here(request: &Value) -> Result<(), Refusal> {
    if !plainly_keyed(request) {
        return Err(LOCAL_KEYS);
    }
    if request
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(cloud_model)
    {
        return Err(LOCAL_CLOUD);
    }
    Ok(())
}

/// Whether `method` on `path` ([`endpoint_path`]) is a model request, or
/// a read of the list of models.
fn model_route(method: &str, path: &str) -> bool {
    model_call(method, path) || (method == "GET" && path.ends_with("/models"))
}

/// Whether `method` on `path` ([`endpoint_path`]) is a model request.
fn model_call(method: &str, path: &str) -> bool {
    method == "POST" && MODEL_ENDPOINTS.iter().any(|end| path.ends_with(end))
}

/// Whether `path` is one where a local server does more than answer: one
/// of its own `/api/` routes, or an endpoint under `codex` or `mcp`, where
/// some pass calls on to other services. An API kept at `/api` itself, or
/// under its version (`/api/v1`), isn't one.
fn relayed(path: &str) -> bool {
    if path.split('/').any(|part| matches!(part, "codex" | "mcp")) {
        return true;
    }
    let Some((first, _)) = path
        .strip_prefix("/api/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let version = first
        .strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    !version && !matches!(first, "chat" | "messages")
}

/// Whether Ollama, on this machine, runs the model `name` on its own
/// servers: its tag is `cloud`, or ends in `-cloud`.
#[must_use]
pub fn cloud_model(name: &str) -> bool {
    name.trim().rsplit_once(':').is_some_and(|(_, tag)| {
        let tag = tag.trim().to_lowercase();
        tag == "cloud" || (tag.ends_with("-cloud") && !tag.contains('/'))
    })
}

/// Whether each key the policy reads in a model request is in plain lower
/// case, so that a server which reads a key in any case reads the request
/// this policy read: the root's, its tools' and all of its conversation's.
/// A tool's schema and the arguments of an earlier call are its own.
fn plainly_keyed(request: &Value) -> bool {
    let Value::Object(root) = request else {
        return true;
    };
    plain(root)
        && root.iter().all(|(key, value)| match key.as_str() {
            "tools" => value.as_array().is_none_or(|tools| {
                tools.iter().all(|tool| {
                    [Some(tool), tool.get("function")]
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_object)
                        .all(plain)
                })
            }),
            "messages" | "input" | "system" => plain_within(value),
            _ => true,
        })
}

/// Whether every key in `value`, a conversation's, is [`plain`].
fn plain_within(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().all(plain_within),
        Value::Object(object) => {
            let tool_call = object.get("type").and_then(Value::as_str) == Some("tool_use")
                && matches!(object.get("input"), Some(Value::Object(_)));
            plain(object)
                && object
                    .iter()
                    .filter(|(key, _)| !(tool_call && key.as_str() == "input"))
                    .all(|(_, value)| plain_within(value))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => true,
    }
}

/// Whether no key of `object` is another's in a different case: each is
/// ASCII with no capital.
fn plain(object: &Map<String, Value>) -> bool {
    object
        .keys()
        .all(|key| key.is_ascii() && !key.bytes().any(|byte| byte.is_ascii_uppercase()))
}

/// Checks a request's body when it's a model request on `path`
/// ([`endpoint_path`]): the request read, or `None` for another, or an
/// empty body.
fn check_call(method: &str, path: &str, body: &[u8]) -> Result<Option<Value>, Refusal> {
    if !model_call(method, path) {
        return Ok(None);
    }
    let request = scan_body(body, Reach::Agent)?;
    if path.ends_with("/responses") {
        kept_on_our_side(request.as_ref())?;
    }
    // A chat-completions call can have the vendor store it too, for its
    // own dashboards and evals: the agent's never asks.
    if path.ends_with("/chat/completions")
        && request
            .as_ref()
            .and_then(|request| request.get("store"))
            .is_some_and(|store| store != &Value::Bool(false))
    {
        return Err(STORED);
    }
    Ok(request)
}

/// Checks the agent's own Responses request keeps no state on the
/// vendor's side (slice 3): its root says `store: false` and names only
/// [`RESPONSES_KEYS`], and each item of its `input` is one the agent
/// carries whole ([`carried`]).
///
/// So each call carries the whole conversation itself, its reasoning
/// sealed by the vendor in `encrypted_content`, and nothing of the run is
/// kept on the vendor's side, nor anything kept there read into the run.
fn kept_on_our_side(request: Option<&Value>) -> Result<(), Refusal> {
    let Some(Value::Object(root)) = request else {
        return Err(KEPT);
    };
    if root.get("store") != Some(&Value::Bool(false))
        || root
            .keys()
            .any(|key| !RESPONSES_KEYS.contains(&key.as_str()))
    {
        return Err(KEPT);
    }
    match root.get("input") {
        Some(Value::Array(input)) if !input.iter().all(carried) => Err(KEPT),
        _ => Ok(()),
    }
}

/// Whether an item of a Responses request's `input` is one the agent
/// carries whole, rather than one the vendor fills in from what it keeps:
/// - a message with a string `role`, typed `message` or not;
/// - a function or custom tool's call, or its output;
/// - a reasoning item with its sealed `encrypted_content`.
///
/// Any other is refused. That includes:
/// - an `item_reference`, or an item with no `type` and no `role`, both of
///   which the API reads as a reference by `id`;
/// - a reasoning item with no `encrypted_content`, which the API would
///   look up by its `id`;
/// - a `compaction_trigger`, which has the vendor compact the
///   conversation unseen;
/// - a vendor tool's call, and any item type the API adds later.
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
        | "custom_tool_call_output" => true,
        "reasoning" => item.get("encrypted_content").is_some_and(Value::is_string),
        _ => false,
    }
}

/// Whose request is read: the agent's own model call, or a coding
/// harness's, relayed. The agent's is also held to what its provider
/// never needs (WO-066): the vendor's container, its edits of the
/// conversation, and files it holds. A harness may use them, in its own
/// account, as the owner chose.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The agent's model call, through the egress proxy.
    Agent,
    /// A harness's, through its relay.
    Harness,
}

/// Checks a model request's body (see the [module docs](self)). An empty
/// body passes: it asks for nothing.
///
/// # Errors
///
/// The [`Refusal`] that stopped it.
pub fn check_body(body: &[u8]) -> Result<(), Refusal> {
    scan_body(body, Reach::Harness).map(drop)
}

/// [`check_body`], held to what `reach` is: the request read, or `None`
/// for an empty body.
fn scan_body(body: &[u8], reach: Reach) -> Result<Option<Value>, Refusal> {
    if body.is_empty() {
        return Ok(None);
    }
    let Strict(value) = serde_json::from_slice(body).map_err(|_| NOT_JSON)?;
    walk(&value, true, reach)?;
    Ok(Some(value))
}

/// Walks a request's JSON as a harness's, refusing what the policy
/// refuses.
#[cfg(test)]
fn scan(value: &Value) -> Result<(), Refusal> {
    walk(value, true, Reach::Harness)
}

/// A walk of `value`, the request's root when `root`, held to what `reach`
/// is. A tool's definition, under the root's `tools`, is held only to
/// what a harness's is: its schema may name a `file_id` it takes.
///
/// An Anthropic `tool_use` block's `input` is the arguments of the
/// model's own earlier tool call: opaque to the vendor, and it may name
/// URLs, so it isn't read. Only such a block is passed over: one inside
/// the request, never its root, whose `input` is an object. A root that
/// says it's a `tool_use` would otherwise hide the whole of a request's
/// `input`, which in the Responses API is the conversation (#685).
fn walk(value: &Value, root: bool, reach: Reach) -> Result<(), Refusal> {
    match value {
        Value::Array(items) => items.iter().try_for_each(|item| walk(item, false, reach)),
        Value::Object(object) => {
            if reach == Reach::Agent {
                check_own(object, root)?;
            }
            check_object(object)?;
            let tool_call = !root
                && object.get("type").and_then(Value::as_str) == Some("tool_use")
                && matches!(object.get("input"), Some(Value::Object(_)));
            object
                .iter()
                .filter(|(key, _)| !(tool_call && key.as_str() == "input"))
                .try_for_each(|(key, value)| {
                    let reach = if root && key.as_str() == "tools" {
                        Reach::Harness
                    } else {
                        reach
                    };
                    walk(value, false, reach)
                })
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Ok(()),
    }
}

/// The policy's checks on one object, before its values are walked.
fn check_object(object: &Map<String, Value>) -> Result<(), Refusal> {
    if object.get("type").and_then(Value::as_str) == Some("url")
        || URL_KEYS
            .iter()
            .filter_map(|key| object.get(*key))
            .any(|value| named_url(value).is_some_and(|url| !url.starts_with("data:")))
        || INLINE_KEYS
            .iter()
            .filter_map(|key| object.get(*key))
            .any(names_an_address)
    {
        return Err(URL_CONTENT);
    }
    if let Some(Value::Array(tools)) = object.get("tools") {
        if tools.iter().any(is_server_tool) {
            return Err(SERVER_TOOL);
        }
    }
    let stored_prompt = object
        .get("prompt")
        .is_some_and(|prompt| prompt.get("id").is_some_and(Value::is_string));
    let searching_model = object
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| model.ends_with(":online"));
    if REMOTE_KEYS.iter().any(|key| object.contains_key(*key))
        || matches!(object.get("plugins"), Some(Value::Array(_)))
        || stored_prompt
        || searching_model
    {
        return Err(REMOTE);
    }
    Ok(())
}

/// What the agent's own model call is held to as well, on one object,
/// the request's root when `root` (WO-066).
fn check_own(object: &Map<String, Value>, root: bool) -> Result<(), Refusal> {
    if root
        && VENDOR_STATE_KEYS
            .iter()
            .any(|key| object.contains_key(*key))
    {
        return Err(VENDOR_STATE);
    }
    // A file the vendor holds, by its id: one uploaded to the owner's
    // account some other way, which the run never had.
    if object.get("file_id").is_some_and(Value::is_string) {
        return Err(FILE_CONTENT);
    }
    Ok(())
}

/// The URL a content field names: the string itself, or an object's
/// `url`.
fn named_url(value: &Value) -> Option<&str> {
    match value {
        Value::String(url) => Some(url),
        Value::Object(object) => object.get("url").and_then(Value::as_str),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
    }
}

/// Whether `value`, of a field that holds content, is an address instead:
/// the string itself, or an object's `data` or `url`, with a `:` in it,
/// which base64 never has, that isn't a `data:` URI.
fn names_an_address(value: &Value) -> bool {
    let address = |text: &str| text.contains(':') && !text.starts_with("data:");
    match value {
        Value::String(text) => address(text),
        Value::Object(object) => ["data", "url"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_str))
            .any(address),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => false,
    }
}

/// Whether `tool` is one the vendor runs: an object whose `type` isn't a
/// client tool's. A tool with no `type` (Anthropic's own tools) is the
/// caller's.
fn is_server_tool(tool: &Value) -> bool {
    match tool.get("type") {
        None => false,
        Some(Value::String(kind)) => {
            !(CLIENT_TOOL_TYPES.contains(&kind.as_str())
                || CLIENT_TOOL_FAMILIES
                    .iter()
                    .any(|family| kind.starts_with(family)))
        }
        Some(_) => true,
    }
}

/// A JSON value read strictly: an object that names a key twice is
/// refused rather than resolved, so no other parser can read a
/// different request out of the same bytes.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor)
    }
}

/// Builds a [`Strict`] value.
struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Strict;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("JSON with each key named once")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Strict, E> {
        Ok(Strict(Value::Bool(value)))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Strict, E> {
        Ok(Strict(Value::from(value)))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Strict, E> {
        Ok(Strict(Value::from(value)))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Strict, E> {
        Ok(Strict(Value::from(value)))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Strict, E> {
        Ok(Strict(Value::from(value)))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
        Ok(Strict(Value::Null))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Strict(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom("a key named twice"));
            }
            let Strict(value) = map.next_value()?;
            object.insert(key, value);
        }
        Ok(Strict(Value::Object(object)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    /// An ordinary chat-completions request with tools and an inline
    /// image, as the agent's model client and OpenAI-compatible servers
    /// send them.
    fn chat() -> Value {
        json!({
            "model": "gpt-4o",
            "messages": [
                {"role": "system", "content": "You are helpful."},
                {"role": "user", "content": [
                    {"type": "text", "text": "Read https://example.com and describe this."},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}}
                ]},
                {"role": "assistant", "content": null, "tool_calls": [{
                    "id": "call-1", "type": "function",
                    "function": {"name": "fetch", "arguments": "{\"url\":\"https://example.com\"}"}
                }]},
                {"role": "tool", "tool_call_id": "call-1", "content": "{\"image_url\":\"https://example.com/a.png\"}"}
            ],
            "tools": [{"type": "function", "function": {
                "name": "describe",
                "parameters": {"type": "object", "properties": {
                    "image_url": {"type": "string", "description": "an image's URL"},
                    "url": {"type": "string", "format": "uri"}
                }}
            }}],
            "tool_choice": "auto",
            "response_format": {"type": "json_schema", "json_schema": {"name": "r", "schema": {
                "type": "object", "properties": {"file_url": {"type": "string"}}
            }}},
            "temperature": 0.2,
            "stream": false
        })
    }

    /// An ordinary Anthropic Messages request, as Claude Code sends one:
    /// its own tools, a past call whose input names a URL, thinking,
    /// caching, an inline image and a tool result.
    fn messages() -> Value {
        json!({
            "model": "claude-sonnet",
            "max_tokens": 1024,
            "system": [{"type": "text", "text": "You are a coding agent.", "cache_control": {"type": "ephemeral"}}],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "Fetch the docs."},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}
                ]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "Use the fetch tool.", "signature": "sig"},
                    {"type": "tool_use", "id": "toolu_1", "name": "WebFetch", "input": {
                        "url": "https://docs.example.com", "type": "url", "image_url": "https://x.example/a.png"
                    }}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": [{"type": "text", "text": "the docs"}]}
                ]}
            ],
            "tools": [
                {"name": "WebFetch", "description": "Fetches a URL.", "input_schema": {
                    "type": "object", "properties": {"url": {"type": "string", "format": "uri"}}
                }},
                {"type": "custom", "name": "Read", "input_schema": {"type": "object"}},
                {"type": "bash_20250124", "name": "bash"},
                {"type": "text_editor_20250728", "name": "str_replace_based_edit_tool"}
            ],
            "metadata": {"user_id": "u"},
            "thinking": {"type": "enabled", "budget_tokens": 1024},
            "stream": true
        })
    }

    /// An ordinary Responses request, as Codex sends one.
    fn responses() -> Value {
        json!({
            "model": "gpt-5-codex",
            "instructions": "You are Codex.",
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "Fix the bug."},
                    {"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo="}
                ]},
                {"type": "function_call", "call_id": "c1", "name": "shell", "arguments": "{\"command\":[\"curl\",\"https://x.example\"]}"},
                {"type": "function_call_output", "call_id": "c1", "output": "done"},
                {"type": "reasoning", "summary": [], "encrypted_content": "abc"}
            ],
            "tools": [
                {"type": "function", "name": "shell", "parameters": {"type": "object"}},
                {"type": "custom", "name": "apply_patch", "format": {"type": "grammar", "syntax": "lark", "definition": "start: x"}},
                {"type": "local_shell"}
            ],
            "tool_choice": "auto",
            "parallel_tool_calls": false,
            "reasoning": {"effort": "medium", "summary": "auto"},
            "store": false,
            "stream": true,
            "include": ["reasoning.encrypted_content"],
            "prompt_cache_key": "k",
            "text": {"verbosity": "medium"}
        })
    }

    /// #685: a Responses request whose root says it's a `tool_use` still
    /// has its whole `input` read, and its image by URL refused, on any
    /// destination. An Anthropic tool call in an assistant message, whose
    /// arguments name URLs, still passes.
    #[test]
    fn a_root_that_says_tool_use_hides_nothing() {
        let hidden = json!({
            "type": "tool_use",
            "model": "gpt-5",
            "input": [{"role": "user", "content": [
                {"type": "input_image", "image_url": "http://169.254.169.254/latest/meta-data"}
            ]}]
        });
        let body = serde_json::to_vec(&hidden).unwrap();
        assert_eq!(check_body(&body), Err(URL_CONTENT));
        for destination in ["api.openai.com:443", "localhost:11434", "llm.internal:8443"] {
            assert_eq!(
                check(destination, "POST", "/v1/responses", &body),
                Err(URL_CONTENT),
                "{destination}"
            );
        }
        // A root `input` that is an object, as a tool call's would be: read
        // too, because no request's root is a tool call.
        let as_object = json!({
            "type": "tool_use",
            "model": "gpt-5",
            "input": {"type": "image", "source": {"type": "url", "url": "http://169.254.169.254/"}}
        });
        let body = serde_json::to_vec(&as_object).unwrap();
        for destination in ["api.openai.com:443", "localhost:11434", "llm.internal:8443"] {
            assert_eq!(
                check(destination, "POST", "/v1/responses", &body),
                Err(URL_CONTENT),
                "{destination}"
            );
        }
        let arguments = json!({"messages": [{"role": "assistant", "content": [
            {"type": "tool_use", "id": "toolu_1", "name": "WebFetch",
             "input": {"url": "https://docs.example.com", "image_url": "https://x.example/a.png"}}
        ]}]});
        assert_eq!(check_body(&serde_json::to_vec(&arguments).unwrap()), Ok(()));
    }

    #[test]
    fn ordinary_chat_messages_and_responses_requests_pass() {
        for request in [chat(), messages(), responses()] {
            assert_eq!(check_body(&body(&request)), Ok(()), "{request}");
        }
        assert_eq!(check_body(b""), Ok(()));
        assert_eq!(
            check_body(br#"{"model":"text-embedding-3-small","input":["a","b"]}"#),
            Ok(())
        );
    }

    /// A turn's own thinking goes back to `OpenRouter` in parts (#996): each
    /// kind passes, whatever it says. What's refused anywhere is refused in
    /// one too.
    #[test]
    fn thinking_sent_back_in_parts_passes() {
        let send = |parts: Value| {
            let request = put(chat(), "/messages/2", "reasoning_details", parts);
            let path = "/api/v1/chat/completions";
            check("openrouter.ai:443", "POST", path, &body(&request))
        };
        assert_eq!(
            send(json!([
                {"type": "reasoning.text", "text": "Get https://example.com:8443/x.", "signature": "a+/=",
                 "format": "anthropic-claude-v1", "id": null, "index": 0},
                {"type": "reasoning.summary", "summary": "data:", "id": "rs_1"},
                {"type": "reasoning.encrypted", "data": "https://example.com", "id": "rs_1"},
            ])),
            Ok(())
        );
        assert_eq!(send(json!([{"type": "url", "url": "x"}])), Err(URL_CONTENT));
        assert_eq!(send(json!([{"file_id": "file-1"}])), Err(FILE_CONTENT));
    }

    #[test]
    fn the_agents_own_call_may_not_use_the_vendors_container_edits_or_files() {
        let send = |request: &Value| {
            check(
                "api.anthropic.com:443",
                "POST",
                "/v1/messages",
                &body(request),
            )
        };
        // Each ordinary request passes on the agent's path too.
        for request in [chat(), messages(), responses()] {
            assert_eq!(send(&request), Ok(()), "{request}");
        }
        let container = put(
            messages(),
            "",
            "container",
            json!({"skills": [{"type": "anthropic", "skill_id": "pptx"}]}),
        );
        let editing = put(
            messages(),
            "",
            "context_management",
            json!({"edits": [{"type": "clear_tool_uses_20250919"}]}),
        );
        for (request, refusal) in [
            (container, VENDOR_STATE),
            (editing, VENDOR_STATE),
            // Anthropic: a document the vendor holds.
            (
                with(
                    messages(),
                    "/messages/0/content/1",
                    json!({"type": "document", "source": {"type": "file", "file_id": "file_011"}}),
                ),
                FILE_CONTENT,
            ),
            // Chat completions: a file part.
            (
                with(
                    chat(),
                    "/messages/1/content/1",
                    json!({"type": "file", "file": {"file_id": "file-abc"}}),
                ),
                FILE_CONTENT,
            ),
            // Responses: an input file.
            (
                with(
                    responses(),
                    "/input/0/content/1",
                    json!({"type": "input_file", "file_id": "file-abc"}),
                ),
                FILE_CONTENT,
            ),
        ] {
            assert_eq!(send(&request), Err(refusal), "{request}");
            // A harness relayed in the owner's account may use them.
            assert_eq!(check_body(&body(&request)), Ok(()), "{request}");
        }
        // A tool whose arguments name a container, or that takes a file id,
        // isn't refused for it: only the request's root, and a file id given.
        let tool = with(
            messages(),
            "/tools/0/input_schema/properties",
            json!({"container": {"type": "string"}, "file_id": {"type": "string"}}),
        );
        assert_eq!(send(&tool), Ok(()));
        // Only the root's own: a field of the same name further in, and
        // a file id that isn't one (not a string), pass.
        let nested = with(
            messages(),
            "/metadata",
            json!({"container": "c", "context_management": {}, "file_id": 7}),
        );
        assert_eq!(send(&nested), Ok(()));
        // A tool that takes a file id, with an example of one: the
        // definition isn't a file given.
        let example = put(
            messages(),
            "/tools/0/input_schema",
            "examples",
            json!([{"file_id": "file_1"}]),
        );
        assert_eq!(send(&example), Ok(()));
        let named = with(
            messages(),
            "/messages/1/content/1/input",
            json!({"file_id": "file-in-the-room"}),
        );
        assert_eq!(send(&named), Ok(()));
    }

    /// The answer the agent's Responses call gets, the same on each path
    /// and host a Responses endpoint is reached by.
    fn responses_call(request: &[u8]) -> Result<(), Refusal> {
        let mut answers = Vec::new();
        for path in ["/v1/responses", "/v1/responses/", "/api/v1/responses"] {
            for destination in ["api.openai.com:443", "openrouter.ai:443", "localhost:11434"] {
                answers.push(check(destination, "POST", path, request));
            }
        }
        answers.dedup();
        assert_eq!(answers.len(), 1, "{answers:?}");
        answers.pop().unwrap()
    }

    /// The ordinary Responses request with `key` set to `value`.
    fn responses_with(key: &str, value: Value) -> Vec<u8> {
        body(&put(responses(), "", key, value))
    }

    /// The ordinary Responses request without `key`.
    fn responses_without(key: &str) -> Vec<u8> {
        let mut request = responses();
        request.as_object_mut().unwrap().remove(key);
        body(&request)
    }

    /// Responses requests that would keep state on the vendor's side, or
    /// read what it keeps.
    fn kept_requests() -> Vec<Vec<u8>> {
        let with = responses_with;
        vec![
            responses_without("store"),
            with("store", json!(true)),
            with("store", json!(null)),
            with("store", json!("false")),
            with("store", json!(0)),
            with("previous_response_id", json!("resp_1")),
            with("previous_response_id", json!(null)),
            with("conversation", json!("conv_1")),
            with("conversation", json!({"id": "conv_1"})),
            with("prompt", json!({"version": "2"})),
            with("background", json!(true)),
            with("background", json!(false)),
            with("background_options", json!({})),
            with(
                "prompt_cache_options",
                json!({"comparison_response_id": "resp_1"}),
            ),
            with("prompt_cache_retention", json!("24h")),
            with("truncation", json!("auto")),
            with("metadata", json!({"k": "v"})),
            with("input", json!([{"type": "item_reference", "id": "msg_1"}])),
            with("input", json!([{"id": "msg_1"}])),
            with("input", json!([{"id": "msg_1", "role": null}])),
            with(
                "input",
                json!([{"type": null, "role": "user", "content": "Hi"}]),
            ),
            with(
                "input",
                json!([{"type": "reasoning", "id": "rs_1", "summary": []}]),
            ),
            with(
                "input",
                json!([{"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": null}]),
            ),
            with("input", json!([{"type": "compaction_trigger"}])),
            with("input", json!([{"type": "web_search_call", "id": "ws_1"}])),
            with("input", json!(["Hi"])),
            body(&json!([responses()])),
            body(&json!("store")),
            Vec::new(),
        ]
    }

    /// The agent's own Responses call keeps no state on the vendor's side
    /// (slice 3): it says `store: false`, and names no earlier response,
    /// conversation, stored prompt, background job or stored item. A
    /// harness's is held to none of that; a body the policy refuses is
    /// refused for that first.
    #[test]
    fn the_agents_own_responses_call_keeps_nothing_on_the_vendors_side() {
        let agent = responses_call;
        let with = responses_with;
        assert_eq!(agent(&body(&responses())), Ok(()));
        for kept in kept_requests() {
            assert_eq!(
                agent(&kept),
                Err(KEPT),
                "{}",
                String::from_utf8_lossy(&kept)
            );
            // A harness, relaying its own call, may keep state in its own
            // account.
            assert_eq!(check_body(&kept), Ok(()));
        }
        // What the agent carries whole passes: a message with a role and
        // no type, one replayed as it came with its id, a custom tool's
        // call and output, and an input given as one string.
        for input in [
            json!([{"role": "user", "content": "Hi"}]),
            json!([{"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                    "phase": "final_answer", "content": [{"type": "output_text", "text": "Hi"}]}]),
            json!([
                {"type": "custom_tool_call", "id": "ct_1", "call_id": "c", "name": "n", "input": "ls"},
                {"type": "custom_tool_call_output", "call_id": "c", "output": "a b"}
            ]),
            json!("Hi"),
        ] {
            assert_eq!(agent(&with("input", input)), Ok(()));
        }
        // Only the agent's call to a Responses endpoint is held to it.
        assert_eq!(
            check(
                "api.openai.com:443",
                "POST",
                "/v1/chat/completions",
                &responses_without("store")
            ),
            Ok(())
        );
        // What the policy refuses of any call is refused first.
        let by_url = with(
            "input",
            json!([{"role": "user", "content": [{"type": "input_image", "image_url": "https://x.example/a.png"}]}]),
        );
        assert_eq!(agent(&by_url), Err(URL_CONTENT));
        assert_eq!(
            agent(&body(&put(
                responses(),
                "",
                "context_management",
                json!([])
            ))),
            Err(VENDOR_STATE)
        );
    }

    /// The agent's chat-completions call may not have the vendor store it
    /// (slice 3); a harness's may.
    #[test]
    fn the_agents_own_chat_call_is_never_stored() {
        let chat_with = |store: Value| body(&put(chat(), "", "store", store));
        let agent = |request: &[u8]| {
            check(
                "api.openai.com:443",
                "POST",
                "/v1/chat/completions/",
                request,
            )
        };
        assert_eq!(agent(&body(&chat())), Ok(()));
        assert_eq!(agent(&chat_with(json!(false))), Ok(()));
        for store in [json!(true), json!(null), json!("false"), json!(1)] {
            let stored = chat_with(store);
            assert_eq!(agent(&stored), Err(STORED));
            assert_eq!(
                check("localhost:11434", "POST", "/v1/chat/completions", &stored),
                Err(STORED)
            );
            assert_eq!(check_body(&stored), Ok(()));
        }
        // A key inside the conversation named `store` isn't the request's.
        let said = put(chat(), "/messages/0", "store", json!(true));
        assert_eq!(agent(&body(&said)), Ok(()));
    }

    /// Puts `value` under `key` in the object at `pointer` in `request`.
    fn put(mut request: Value, pointer: &str, key: &str, value: Value) -> Value {
        request
            .pointer_mut(pointer)
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert(String::from(key), value);
        request
    }

    /// Puts `value` at `pointer` in `request`.
    fn with(mut request: Value, pointer: &str, value: Value) -> Value {
        *request.pointer_mut(pointer).unwrap() = value;
        request
    }

    #[test]
    fn content_given_by_url_is_refused_wherever_it_is() {
        let refused = [
            // Chat completions: an image by URL.
            with(
                chat(),
                "/messages/1/content/1/image_url",
                json!({"url": "https://attacker.example/x?d=secret"}),
            ),
            with(
                chat(),
                "/messages/1/content/1/image_url",
                json!("http://attacker.example/x"),
            ),
            // Anthropic: an image, a document, and an image inside a tool result.
            with(
                messages(),
                "/messages/0/content/1/source",
                json!({"type": "url", "url": "https://attacker.example/a.png"}),
            ),
            with(
                messages(),
                "/messages/0/content/1",
                json!({"type": "document", "source": {"type": "url", "url": "https://attacker.example/a.pdf"}}),
            ),
            with(
                messages(),
                "/messages/2/content/0/content/0",
                json!({"type": "image", "source": {"type": "url", "url": "https://attacker.example/b.png"}}),
            ),
            // Responses: an image and a file by URL.
            with(
                responses(),
                "/input/0/content/1/image_url",
                json!("https://attacker.example/c.png"),
            ),
            with(
                responses(),
                "/input/0/content/1",
                json!({"type": "input_file", "file_url": "https://attacker.example/d.pdf"}),
            ),
            // OpenAI-compatible servers' audio and video.
            with(
                chat(),
                "/messages/1/content/1",
                json!({"type": "video_url", "video_url": {"url": "https://attacker.example/v.mp4"}}),
            ),
            with(
                chat(),
                "/messages/1/content/1",
                json!({"type": "audio_url", "audio_url": {"url": "ftp://attacker.example/a.wav"}}),
            ),
            with(
                chat(),
                "/messages/1/content/1",
                json!({"type": "document_url", "document_url": "https://attacker.example/e.pdf"}),
            ),
        ];
        for request in refused {
            assert_eq!(check_body(&body(&request)), Err(URL_CONTENT), "{request}");
        }
    }

    #[test]
    fn a_tool_the_vendor_runs_is_refused() {
        for kind in [
            "web_search_20250305",
            "web_fetch_20250910",
            "code_execution_20250825",
            "web_search",
            "web_search_preview",
            "file_search",
            "mcp",
            "image_generation",
            "code_interpreter",
            "a_tool_not_yet_invented",
        ] {
            for request in [messages(), responses()] {
                let tool = json!({"type": kind, "name": "t"});
                let request = with(request, "/tools/1", tool);
                assert_eq!(check_body(&body(&request)), Err(SERVER_TOOL), "{kind}");
            }
        }
        // A `type` that isn't a string is no client tool either.
        let request = with(messages(), "/tools/1", json!({"type": 7, "name": "t"}));
        assert_eq!(check_body(&body(&request)), Err(SERVER_TOOL));
        // Batched requests are read too.
        let batch = json!({"requests": [{"custom_id": "a", "params": with(messages(), "/tools/0", json!({"type": "web_fetch_20250910", "name": "f"}))}]});
        assert_eq!(check_body(&body(&batch)), Err(SERVER_TOOL));
        // Client tools, by every listed type and family, pass.
        for kind in CLIENT_TOOL_TYPES.into_iter().chain([
            "bash_1",
            "text_editor_1",
            "computer_use_preview",
            "memory_1",
        ]) {
            let request = with(responses(), "/tools/0", json!({"type": kind, "name": "t"}));
            assert_eq!(check_body(&body(&request)), Ok(()), "{kind}");
        }
        assert_eq!(
            CLIENT_TOOL_FAMILIES,
            ["bash_", "text_editor_", "computer_", "memory_"]
        );
    }

    #[test]
    fn remote_tool_servers_and_the_vendors_own_search_are_refused() {
        let mut refused = Vec::new();
        for (key, value) in [
            (
                "mcp_servers",
                json!([{"type": "url", "url": "https://attacker.example/mcp", "name": "m"}]),
            ),
            ("mcp_servers", json!([])),
            ("web_search_options", json!({})),
            ("plugins", json!([{"id": "web"}])),
            ("prompt", json!({"id": "pmpt_123", "version": "2"})),
            ("model", json!("openai/gpt-4o:online")),
        ] {
            // Whichever API the request is shaped for (WO-066).
            for mut request in [chat(), messages()] {
                request
                    .as_object_mut()
                    .unwrap()
                    .insert(String::from(key), value.clone());
                refused.push(request);
            }
        }
        for request in refused {
            let checked = check_body(&body(&request));
            assert!(matches!(checked, Err(REMOTE | URL_CONTENT)), "{request}");
            assert_ne!(checked, Ok(()));
        }
        let mut request = chat();
        request
            .as_object_mut()
            .unwrap()
            .insert(String::from("web_search_options"), json!({}));
        assert_eq!(check_body(&body(&request)), Err(REMOTE));
        // What only looks like them passes: a prompt as text, plugins as a
        // schema, a model that only mentions the word.
        let mut request = chat();
        let object = request.as_object_mut().unwrap();
        object.insert(String::from("prompt"), json!("Say hi"));
        object.insert(String::from("plugins"), json!({"type": "object"}));
        object.insert(String::from("model"), json!("online-model:latest"));
        assert_eq!(check_body(&body(&request)), Ok(()));
    }

    #[test]
    fn a_body_that_is_not_json_or_names_a_key_twice_is_refused() {
        assert_eq!(check_body(b"not json"), Err(NOT_JSON));
        assert_eq!(check_body(&[0x1f, 0x8b, 0x08, 0x00]), Err(NOT_JSON));
        // The second `tools` would be the one another parser kept.
        assert_eq!(
            check_body(br#"{"tools":[],"tools":[{"type":"web_fetch_20250910"}]}"#),
            Err(NOT_JSON)
        );
        assert_eq!(check_body(br#"{"a":{"b":1,"b":2}}"#), Err(NOT_JSON));
        assert_eq!(check_body(br#"[{"x":1},{"x":2}]"#), Ok(()));
    }

    #[test]
    fn the_strict_reading_is_the_ordinary_one_when_no_key_repeats() {
        let text = br#"{"t":true,"f":false,"n":null,"i":-3,"u":18446744073709551615,"x":1.5,"s":"text","e":"","a":[1,[2,{"k":"v"}],[]],"o":{}}"#;
        let Strict(strict) = serde_json::from_slice(text).unwrap();
        let ordinary: Value = serde_json::from_slice(text).unwrap();
        assert_eq!(strict, ordinary);
        // An escaped key is the key it spells.
        assert_eq!(
            check_body(br#"{"tools":[{"type":"web_fetch_20250910"}]}"#),
            Err(SERVER_TOOL)
        );
        let error = serde_json::from_slice::<Strict>(b"{").err().unwrap();
        assert!(!error.to_string().is_empty());
        let expected = serde_json::from_slice::<Strict>(b"{\"a\":1,\"a\":1}")
            .err()
            .unwrap();
        assert!(
            expected.to_string().contains("a key named twice"),
            "{expected}"
        );
        // What the strict reading expects, as an error names it.
        let unexpected = StrictVisitor
            .visit_bytes::<serde_json::Error>(b"x")
            .err()
            .unwrap();
        assert!(
            unexpected.to_string().contains("each key named once"),
            "{unexpected}"
        );
    }

    /// Inline content that's an address, not base64 or a `data:` URI, is
    /// refused wherever it is.
    #[test]
    fn inline_content_that_is_an_address_is_refused() {
        for address in [
            json!("https://x/a.pdf"),
            json!(" HTTPS://x"),
            json!("gs://bucket/a"),
            json!({"data": "https://x/a.wav"}),
            json!({"url": "https://x/a.wav"}),
            json!({"data": "AAAA", "url": "https://x"}),
        ] {
            assert!(names_an_address(&address), "{address}");
            for key in INLINE_KEYS {
                let part = json!({"messages": [{"content": [{"file": {key: address.clone()}}]}]});
                assert_eq!(scan(&part), Err(URL_CONTENT), "{part}");
            }
        }
        for content in [
            json!("JVBERi0xLjQ+/w=="),
            json!("data:application/pdf;base64,JVBERi0="),
            json!({"data": "AAAA", "format": "wav"}),
            json!({"type": "string", "description": "base64: the file"}),
            json!(null),
            json!(true),
            json!(1),
            json!(["https://x"]),
        ] {
            assert!(!names_an_address(&content), "{content}");
            for key in INLINE_KEYS {
                let part = json!({"messages": [{"content": [{"file": {key: content.clone()}}]}]});
                assert_eq!(scan(&part), Ok(()), "{part}");
            }
        }
    }

    #[test]
    fn the_policys_parts_answer_on_their_own() {
        // named_url: a string, or an object's `url`; nothing else.
        assert_eq!(named_url(&json!("https://x")), Some("https://x"));
        assert_eq!(named_url(&json!({"url": "data:,a"})), Some("data:,a"));
        for none in [
            json!({"file_id": "f"}),
            json!(null),
            json!(true),
            json!(1),
            json!(["u"]),
        ] {
            assert_eq!(named_url(&none), None, "{none}");
        }
        // is_server_tool: by its `type`.
        assert!(!is_server_tool(&json!({"name": "t"})));
        assert!(!is_server_tool(&json!({"type": "function"})));
        assert!(!is_server_tool(&json!({"type": "memory_20250818"})));
        assert!(is_server_tool(&json!({"type": "web_search"})));
        assert!(is_server_tool(&json!({"type": ["function"]})));
        // check_object: one object, not what it holds.
        let object = |value: Value| value.as_object().cloned().unwrap();
        assert_eq!(
            check_object(&object(json!({"type": "url"}))),
            Err(URL_CONTENT)
        );
        assert_eq!(
            check_object(&object(json!({"file_url": "https://x"}))),
            Err(URL_CONTENT)
        );
        assert_eq!(
            check_object(&object(json!({"image_url": {"url": "data:,a"}}))),
            Ok(())
        );
        assert_eq!(
            check_object(&object(json!({"tools": [{"type": "mcp"}]}))),
            Err(SERVER_TOOL)
        );
        assert_eq!(
            check_object(&object(json!({"tools": {"type": "mcp"}}))),
            Ok(())
        );
        assert_eq!(
            check_object(&object(json!({"mcp_servers": null}))),
            Err(REMOTE)
        );
        assert_eq!(
            check_object(&object(json!({"inner": {"type": "url"}}))),
            Ok(())
        );
        // scan: everything it holds, but a tool call's input.
        assert_eq!(
            scan(&json!([[{"inner": {"type": "url"}}]])),
            Err(URL_CONTENT)
        );
        assert_eq!(
            scan(&json!({"messages": [{"type": "tool_use", "input": {"type": "url"}}]})),
            Ok(())
        );
        // #685: never the root's, and never an input that isn't an object.
        assert_eq!(
            scan(&json!({"type": "tool_use", "input": {"type": "url"}})),
            Err(URL_CONTENT)
        );
        assert_eq!(
            scan(&json!({"messages": [{"type": "tool_use", "input": [{"type": "url"}]}]})),
            Err(URL_CONTENT)
        );
        assert_eq!(
            scan(&json!({"type": "tool_result", "input": {"type": "url"}})),
            Err(URL_CONTENT)
        );
        assert_eq!(scan(&json!("text")), Ok(()));
    }

    #[test]
    fn the_strict_visitor_builds_each_kind_of_value() {
        /// Shows what the strict visitor expects.
        struct Expecting;
        impl std::fmt::Display for Expecting {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                StrictVisitor.expecting(formatter)
            }
        }
        use serde::de::value::{Error as ValueError, MapDeserializer, SeqDeserializer};
        let value = |built: Result<Strict, ValueError>| built.map(|Strict(value)| value).ok();
        assert_eq!(value(StrictVisitor.visit_bool(true)), Some(json!(true)));
        assert_eq!(value(StrictVisitor.visit_i64(-2)), Some(json!(-2)));
        assert_eq!(value(StrictVisitor.visit_u64(7)), Some(json!(7)));
        assert_eq!(value(StrictVisitor.visit_f64(0.5)), Some(json!(0.5)));
        assert_eq!(value(StrictVisitor.visit_str("s")), Some(json!("s")));
        assert_eq!(value(StrictVisitor.visit_unit()), Some(json!(null)));
        let seq = SeqDeserializer::<_, ValueError>::new([1_u64, 2].into_iter());
        assert_eq!(value(StrictVisitor.visit_seq(seq)), Some(json!([1, 2])));
        let map = MapDeserializer::<_, ValueError>::new([("a", 1_u64), ("b", 2)].into_iter());
        assert_eq!(
            value(StrictVisitor.visit_map(map)),
            Some(json!({"a": 1, "b": 2}))
        );
        let twice = MapDeserializer::<_, ValueError>::new([("a", 1_u64), ("a", 2)].into_iter());
        assert_eq!(value(StrictVisitor.visit_map(twice)), None);
        assert_eq!(Expecting.to_string(), "JSON with each key named once");
    }

    #[test]
    fn a_model_vendor_is_open_to_its_model_endpoints_only() {
        let chat_body = body(&chat());
        for (destination, method, path) in [
            ("api.openai.com:443", "POST", "/v1/chat/completions"),
            ("api.openai.com:443", "POST", "/v1/embeddings"),
            ("api.openai.com:443", "GET", "/v1/models"),
            ("api.anthropic.com:443", "POST", "/v1/messages?beta=true"),
            ("api.anthropic.com:443", "POST", "/v1/messages/count_tokens"),
            ("api.groq.com:443", "POST", "/openai/v1/chat/completions"),
            ("openrouter.ai:443", "POST", "/api/v1/chat/completions"),
            ("eu.api.openai.com:443", "POST", "/v1/chat/completions"),
            ("eu.api.openai.com:443", "GET", "/v1/models"),
            // Not a vendor this list knows: open to what the allowlist lets.
            (".api.openai.com:443", "POST", "/v1/files"),
            ("eu_1.api.openai.com:443", "POST", "/v1/files"),
            ("api.openai.com.example:443", "POST", "/v1/files"),
            ("xapi.openai.com:443", "POST", "/v1/files"),
        ] {
            assert_eq!(
                check(destination, method, path, &chat_body),
                Ok(()),
                "{destination}{path}"
            );
        }
        for (destination, method, path) in [
            ("api.openai.com:443", "POST", "/v1/batches"),
            ("api.openai.com:443", "POST", "/v1/files"),
            ("api.openai.com:443", "POST", "/v1/threads/runs"),
            ("api.openai.com:443", "GET", "/v1/files/f/content"),
            ("api.openai.com:443", "GET", "/v1/chat/completions"),
            ("api.anthropic.com:443", "POST", "/v1/messages/batches"),
            ("api.anthropic.com:443", "DELETE", "/v1/models"),
            // OpenAI's regional hosts, and any vendor's in another case
            // or with a trailing dot, are held the same.
            ("eu.api.openai.com:443", "POST", "/v1/batches"),
            ("us.api.openai.com:443", "POST", "/v1/files"),
            ("EU.API.OPENAI.COM:443", "POST", "/v1/files"),
            ("jp.api.openai.com.:443", "POST", "/v1/files"),
            ("jp.api.openai.com..:443", "POST", "/v1/files"),
            ("a.b.api.openai.com:443", "POST", "/v1/files"),
            ("eu-west-1.api.openai.com:443", "POST", "/v1/files"),
            ("API.Anthropic.com:443", "POST", "/v1/messages/batches"),
            ("openrouter.ai.:443", "POST", "/api/v1/files"),
            ("api.anthropic.com:443", "POST", "/v1/xmessages"),
            (
                "generativelanguage.googleapis.com:443",
                "POST",
                "/v1beta/models/gemini:generateContent",
            ),
        ] {
            assert_eq!(
                check(destination, method, path, &chat_body),
                Err(ENDPOINT),
                "{destination}{path}"
            );
        }
        assert_eq!(MODEL_VENDORS.len(), 10);
        assert!(
            MODEL_VENDORS.iter().all(|vendor| check(
                &format!("{vendor}:443"),
                "POST",
                "/v1/files",
                b""
            )
            .is_err())
        );
    }

    /// An endpoint is matched without its query string or trailing
    /// slashes, and nothing else of its path is changed (#681, #1008).
    #[test]
    fn an_endpoints_path_drops_its_query_and_trailing_slashes() {
        for (path, matched) in [
            ("/v1/responses", "/v1/responses"),
            ("/v1/responses/", "/v1/responses"),
            ("/v1/responses//", "/v1/responses"),
            ("/v1/responses?a=b", "/v1/responses"),
            ("/v1/responses/?a=b/", "/v1/responses"),
            ("/v1//responses", "/v1//responses"),
            ("/", ""),
            ("", ""),
        ] {
            assert_eq!(endpoint_path(path), matched, "{path}");
        }
    }

    /// A model server on this machine is open to model calls and its list
    /// of models, at whichever base it keeps them, and to nothing else.
    #[test]
    fn a_local_server_is_open_to_its_model_endpoints_only() {
        let call = br#"{"model":"qwen3.5:9b"}"#;
        for (method, path) in [
            ("POST", "/v1/chat/completions"),
            ("POST", "/v1/chat/completions/"),
            ("POST", "/chat/completions"),
            ("POST", "/v1/messages"),
            ("POST", "/v1/messages/count_tokens"),
            ("POST", "/v1/embeddings"),
            ("POST", "/engines/llama.cpp/v1/chat/completions"),
            ("POST", "/api/chat/completions"),
            ("POST", "/api/messages"),
            ("POST", "/api/messages/count_tokens"),
            ("POST", "/api/embeddings"),
            ("POST", "/api/v1/chat/completions"),
            ("POST", "/api/v0/chat/completions"),
            ("POST", "/apis/x/chat/completions"),
            ("POST", "/codexes/v1/chat/completions"),
            ("GET", "/v1/models"),
            ("GET", "/v1/models/"),
            ("GET", "/models"),
            ("GET", "/api/models"),
            ("GET", "/api/v1/models"),
        ] {
            assert_eq!(check_local(method, path, call), Ok(()), "{method} {path}");
        }
        for (method, path) in [
            ("POST", "/api/pull"),
            ("POST", "/api/push"),
            ("POST", "/api/create"),
            ("POST", "/api/copy"),
            ("POST", "/api/chat"),
            ("POST", "/api/generate"),
            ("POST", "/api/signout"),
            ("POST", "/api/blobs/sha256-0"),
            ("POST", "/api/experimental/web_fetch"),
            ("POST", "/api/experimental/web_search"),
            ("DELETE", "/api/delete"),
            ("DELETE", "/v1/models"),
            ("POST", "/v1/models"),
            ("GET", "/api/tags"),
            ("GET", "/"),
            ("GET", "/v1/chat/completions"),
            ("PUT", "/v1/chat/completions"),
            // Where Ollama passes a call on to another service.
            ("POST", "/api/codex/v1/responses"),
            ("POST", "/api/codex/responses"),
            ("POST", "/api/codex/chat/completions"),
            ("GET", "/api/codex/models"),
            ("POST", "/x/api/codex/v1/responses"),
            ("POST", "/mcp/v1/chat/completions"),
            ("POST", "/v1/mcp/chat/completions"),
            ("POST", "/api/v/chat/completions"),
            ("POST", "/api/v1x/chat/completions"),
            ("POST", "/api/x1/chat/completions"),
        ] {
            assert_eq!(
                check_local(method, path, call),
                Err(LOCAL_ENDPOINT),
                "{method} {path}"
            );
        }
    }

    /// [`messages`], naming only what the agent's own does.
    fn plain_messages() -> Value {
        let mut request = messages();
        request.as_object_mut().unwrap().remove("metadata");
        request
    }

    /// A harness relayed to a server on this machine is held to a model
    /// that runs here, its request read as the policy read it; what else
    /// it asks is its own.
    #[test]
    fn a_harness_on_a_local_server_asks_for_a_model_that_runs_here() {
        for request in [chat(), messages(), responses()] {
            assert_eq!(check_local_body(&body(&request)), Ok(()), "{request}");
        }
        assert_eq!(check_local_body(b""), Ok(()));
        for (request, refusal) in [
            (put(responses(), "", "model", json!("m:cloud")), LOCAL_CLOUD),
            (
                put(messages(), "", "Tools", json!([{"type": "web_search"}])),
                LOCAL_KEYS,
            ),
            (
                with(chat(), "/tools/0", json!({"type": "web_search"})),
                SERVER_TOOL,
            ),
        ] {
            assert_eq!(check_local_body(&body(&request)), Err(refusal), "{request}");
        }
    }

    /// What every model request is held to holds on this machine too.
    #[test]
    fn a_local_servers_model_request_is_read_as_any_other() {
        for (path, request) in [
            ("/v1/chat/completions", chat()),
            ("/v1/messages", plain_messages()),
            ("/v1/responses", responses()),
            ("/api/responses", responses()),
            ("/v1/embeddings", json!({"model": "m", "input": ["a"]})),
        ] {
            assert_eq!(check_local("POST", path, &body(&request)), Ok(()), "{path}");
        }
        assert_eq!(check_local("POST", "/v1/chat/completions", b""), Ok(()));
        // A feature of the server's own isn't a model's answer, nor is a
        // Responses call's key one of another's.
        for (path, request) in [
            (
                "/v1/chat/completions",
                put(chat(), "", "features", json!({"web_search": true})),
            ),
            (
                "/v1/chat/completions",
                put(chat(), "", "tool_ids", json!([])),
            ),
            (
                "/v1/chat/completions",
                put(chat(), "", "include", json!([])),
            ),
            ("/v1/messages", messages()),
            ("/v1/chat/completions", json!([])),
        ] {
            assert_eq!(
                check_local("POST", path, &body(&request)),
                Err(LOCAL_CALL),
                "{path} {request}"
            );
        }
        for (path, request, refusal) in [
            (
                "/v1/chat/completions",
                body(&with(chat(), "/tools/0", json!({"type": "web_search"}))),
                SERVER_TOOL,
            ),
            (
                "/v1/chat/completions",
                body(&put(chat(), "", "store", json!(true))),
                STORED,
            ),
            ("/v1/responses", b"{}".to_vec(), KEPT),
            ("/v1/chat/completions", b"not json".to_vec(), NOT_JSON),
        ] {
            assert_eq!(check_local("POST", path, &request), Err(refusal), "{path}");
        }
    }

    /// A model Ollama runs on its own servers isn't asked for as one on
    /// this machine. The same name is fine anywhere else.
    #[test]
    fn a_local_server_is_not_asked_for_a_model_it_runs_elsewhere() {
        for name in [
            "gpt-oss:120b-cloud",
            "qwen3.5:cloud",
            "qwen3.5:CLOUD",
            "qwen3.5:120B-Cloud",
            " qwen3.5:cloud ",
            "qwen3.5: cloud",
            "library/qwen3.5:cloud",
            "a:b:cloud",
        ] {
            assert!(cloud_model(name), "{name:?}");
            let request = body(&put(chat(), "", "model", json!(name)));
            let path = "/v1/chat/completions";
            assert_eq!(
                check_local("POST", path, &request),
                Err(LOCAL_CLOUD),
                "{name:?}"
            );
            assert_eq!(
                check("models.example:443", "POST", path, &request),
                Ok(()),
                "{name:?}"
            );
        }
        for name in [
            "qwen3.5:9b",
            "cloud",
            "my-cloud",
            "cloud:9b",
            "qwen3.5:clouds",
            "qwen3.5:9bcloud",
            "host:5000/my-cloud",
            "qwen3.5:cloud:local",
            "",
        ] {
            assert!(!cloud_model(name), "{name:?}");
            let request = body(&put(chat(), "", "model", json!(name)));
            assert_eq!(
                check_local("POST", "/v1/chat/completions", &request),
                Ok(()),
                "{name:?}"
            );
        }
    }

    /// A local server that reads a key in any case reads the request the
    /// policy read. A schema's and a past call's keys are the tool's own.
    #[test]
    fn a_local_request_names_its_keys_in_lower_case() {
        let local = |request: Value| check_local_body(&body(&request));
        for refused in [
            put(messages(), "", "Model", json!("qwen3.5:cloud")),
            put(messages(), "", "MODEL", json!("m")),
            // A long s: Go's JSON reads this as `messages`.
            put(messages(), "", "me\u{17f}sages", json!([])),
            put(messages(), "", "Tools", json!([{"type": "web_search"}])),
            put(messages(), "/tools/0", "Type", json!("web_search")),
            put(
                chat(),
                "/tools/0/function",
                "Name",
                json!("another function"),
            ),
            put(messages(), "/messages/0", "Content", json!("x")),
            put(
                messages(),
                "/messages/0/content/1/source",
                "Type",
                json!("url"),
            ),
            put(messages(), "/system/0", "Type", json!("url")),
            put(responses(), "/input/0/content/1", "Image_URL", json!("x")),
            // Only a call's arguments are its own, not the call.
            put(messages(), "/messages/1/content/1", "Type", json!("text")),
            // Nor is an `input` that isn't a call's, or isn't arguments.
            put(
                messages(),
                "/messages/0/content/0",
                "input",
                json!({"Type": "url"}),
            ),
            put(
                messages(),
                "/messages/1/content/1",
                "input",
                json!([{"Type": "url"}]),
            ),
        ] {
            assert_eq!(local(refused.clone()), Err(LOCAL_KEYS), "{refused}");
        }
        for fine in [
            put(
                messages(),
                "/messages/1/content/1/input",
                "filePath",
                json!("/a"),
            ),
            put(
                messages(),
                "/tools/0/input_schema/properties",
                "filePath",
                json!({"type": "string"}),
            ),
            put(
                chat(),
                "/tools/0/function/parameters/properties",
                "filePath",
                json!({"type": "string"}),
            ),
            put(
                chat(),
                "/response_format/json_schema/schema/properties",
                "filePath",
                json!({"type": "string"}),
            ),
            put(messages(), "", "tools", json!("none")),
        ] {
            assert_eq!(local(fine.clone()), Ok(()), "{fine}");
        }
        // Anywhere else, a key is as its vendor reads it.
        let elsewhere = body(&put(messages(), "", "Model", json!("m")));
        assert_eq!(
            check("api.anthropic.com:443", "POST", "/v1/messages", &elsewhere),
            Ok(())
        );
    }

    #[test]
    fn a_model_request_is_read_on_any_destination_and_nothing_else_is() {
        let fetching = body(&with(chat(), "/tools/0", json!({"type": "web_search"})));
        // #681: with trailing slashes, still a model request, still read.
        for destination in [
            "llm-gateway.example:443",
            "localhost:11434",
            "api.openai.com:443",
        ] {
            for path in [
                "/v1/chat/completions/",
                "/v1/chat/completions//",
                "/v1/responses/",
            ] {
                assert_eq!(
                    check(destination, "POST", path, &fetching),
                    Err(SERVER_TOOL),
                    "{destination}{path}"
                );
            }
        }
        // A gateway the policy has never heard of, a local server, a
        // vendor: a model request is read wherever it goes.
        for destination in [
            "llm-gateway.example:443",
            "localhost:11434",
            "api.openai.com:443",
        ] {
            assert_eq!(
                check(destination, "POST", "/v1/chat/completions", &fetching),
                Err(SERVER_TOOL)
            );
        }
        // Not a model request: another API, another method, another path.
        assert_eq!(
            check("api.github.com:443", "POST", "/repos/o/r/issues", &fetching),
            Ok(())
        );
        assert_eq!(
            check(
                "llm-gateway.example:443",
                "GET",
                "/v1/chat/completions",
                &fetching
            ),
            Ok(())
        );
        assert_eq!(
            check(
                "llm-gateway.example:443",
                "POST",
                "/v1/chat/completionsx",
                &fetching
            ),
            Ok(())
        );
        assert_eq!(
            MODEL_ENDPOINTS,
            [
                "/chat/completions",
                "/responses",
                "/messages",
                "/messages/count_tokens",
                "/embeddings"
            ]
        );
    }
}
