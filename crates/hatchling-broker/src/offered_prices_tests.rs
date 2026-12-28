//! What `OpenRouter` lists a model at is asked once, of the models
//! Hatchling's own list doesn't price (#1054).

use std::cell::RefCell;

use super::*;
use crate::egress_path::Refusal;

const PRICE: Offered = Offered {
    read: 1,
    written: 2,
    call: 3,
    most: 4,
};

/// A path that answers each ask with the next of these.
struct Asked(
    RefCell<Vec<Result<Option<Offered>, Refusal>>>,
    RefCell<Vec<String>>,
);

impl Asked {
    fn with(answers: impl IntoIterator<Item = Result<Option<Offered>, Refusal>>) -> Self {
        let mut answers: Vec<_> = answers.into_iter().collect();
        answers.reverse();
        Self(RefCell::new(answers), RefCell::default())
    }

    fn times(&self) -> usize {
        self.1.borrow().len()
    }
}

impl EgressPath for Asked {
    fn mint(&self, _: u32, _: &str, _: u64) -> Result<String, Refusal> {
        unreachable!("nothing is minted")
    }

    fn forward_watched(
        &self,
        _: u32,
        _: &EgressRequest,
        _: &dyn Fn(u64),
    ) -> Result<hatchling_egress::EgressResponse, Refusal> {
        unreachable!("nothing is forwarded")
    }

    fn price_of(&self, model: &str) -> Result<Option<Offered>, Refusal> {
        self.1.borrow_mut().push(model.to_owned());
        self.0.borrow_mut().pop().unwrap()
    }
}

/// A price is asked once, and again once it's no longer fresh, whether it
/// was had or not.
#[test]
fn a_price_is_asked_once_while_its_fresh() {
    let began = Instant::now();
    for (first, lasts) in [
        (Ok(Some(PRICE)), FRESH),
        (Ok(None), RETRY),
        (Err(Refusal::failed("no")), RETRY),
    ] {
        let nearly = began + lasts.checked_sub(Duration::from_secs(1)).unwrap();
        let later = began + lasts;
        let dearer = Offered { read: 9, ..PRICE };
        let path = Asked::with([first.clone(), Ok(Some(dearer))]);
        let learned = Mutex::default();
        let had = first.unwrap_or(None);
        for now in [began, began, nearly] {
            assert_eq!(price(&learned, &path, "qwen/a", now), had);
        }
        assert_eq!(path.times(), 1);
        assert_eq!(price(&learned, &path, "qwen/a", later), Some(dearer));
        assert_eq!(price(&learned, &path, "qwen/a", later), Some(dearer));
        assert_eq!(*path.1.borrow(), ["qwen/a", "qwen/a"]);
    }
    // One asked as its run ended says nothing of the model.
    let path = Asked::with([Err(Refusal::ended()), Ok(Some(PRICE))]);
    let learned = Mutex::default();
    assert_eq!(price(&learned, &path, "qwen/a", began), None);
    assert_eq!(price(&learned, &path, "qwen/a", began), Some(PRICE));
}

/// However many models calls name, so many prices are kept, and the one
/// just asked is.
#[test]
fn the_prices_kept_are_bounded() {
    let now = Instant::now();
    let learned = Mutex::default();
    let path = Asked::with(vec![Ok(Some(PRICE)); MAX_MODELS + 2]);
    for at in 0..MAX_MODELS + 2 {
        let model = format!("qwen/{at:03}");
        for _ in 0..2 {
            assert_eq!(price(&learned, &path, &model, now), Some(PRICE));
        }
        assert_eq!(learned.lock().unwrap().len(), MAX_MODELS.min(at + 1));
    }
    assert_eq!(path.times(), MAX_MODELS + 2);
    // Those no longer fresh go first.
    let path = Asked::with([Ok(Some(PRICE))]);
    let _ = price(&learned, &path, "qwen/new", now + FRESH);
    assert_eq!(learned.lock().unwrap().len(), 1);
}

/// Only a paid call to `OpenRouter`, for a model Hatchling's list doesn't
/// price, has its price asked.
#[test]
fn only_a_model_with_no_price_is_asked_about() {
    let openrouter = "openrouter.ai:443";
    let chat = "/api/v1/chat/completions";
    let qwen = r#"{"model":"qwen/a","messages":[]}"#;
    for (destination, method, path, body, model) in [
        (openrouter, "POST", chat, qwen, Some("qwen/a")),
        // As Hatchling's own calls are written.
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"qwen/a","messages":[{"role":"user","content":"hi"},{"role":"assistant","content":null,"tool_calls":[]},{"role":"assistant"}],"tools":[],"tool_choice":"auto","max_tokens":9,"session_id":"s","stream":true,"stream_options":{},"reasoning":{},"cache_control":{}}"#,
            Some("qwen/a"),
        ),
        // Any other way.
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"qwen/a","messages":[{"role":"user","content":[{"type":"file","file":{"file_data":"x"}}]}]}"#,
            None,
        ),
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"qwen/a","messages":[],"provider":{"only":["x/fast"]}}"#,
            None,
        ),
        (openrouter, "POST", chat, r#"{"model":"qwen/a"}"#, None),
        (openrouter, "POST", "/api/v1/responses", qwen, None),
        (openrouter, "POST", "/api/v1/embeddings", qwen, None),
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"openai/unlisted","messages":[]}"#,
            Some("openai/unlisted"),
        ),
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"qwen/a:free","messages":[]}"#,
            None,
        ),
        (
            openrouter,
            "POST",
            chat,
            r#"{"model":"anthropic/claude-opus-5.5","messages":[]}"#,
            None,
        ),
        (openrouter, "POST", chat, r#"{"messages":[]}"#, None),
        (openrouter, "GET", chat, qwen, None),
        (openrouter, "POST", "/api/v1/key", qwen, None),
        ("api.openai.com:443", "POST", "/v1/responses", qwen, None),
        (
            "localhost:11434",
            "POST",
            "/v1/chat/completions",
            qwen,
            None,
        ),
    ] {
        let request = EgressRequest {
            method: method.to_owned(),
            destination: destination.to_owned(),
            path: path.to_owned(),
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
            surrogate_b64: String::new(),
        };
        let said = unpriced(&request);
        assert_eq!(
            said.as_deref(),
            model,
            "{destination} {method} {path} {body}"
        );
    }
}

/// A message in parts, as one with its prompt marked to be cached is (#996),
/// is written as Hatchling's own only when each part is text and no more.
#[test]
fn a_message_in_parts_is_ours_only_when_each_is_text() {
    let marked = r#"{"type":"text","text":"You.","cache_control":{"type":"ephemeral"}}"#;
    let file = r#"{"type":"file","file":{"file_data":"x"}}"#;
    for (content, ours) in [
        (format!("[{marked}]"), true),
        (
            format!(r#"[{marked},{{"type":"text","text":"It's 20:14."}}]"#),
            true,
        ),
        (format!("[{marked},{file}]"), false),
        (
            String::from(r#"[{"type":"text","text":"hi","file_id":"x"}]"#),
            false,
        ),
        (String::from(r#"[{"type":"text","text":["x"]}]"#), false),
        (String::from(r#"[{"type":"image","text":"x"}]"#), false),
        (String::from(r#"["x"]"#), false),
        (String::from(marked), false),
    ] {
        let body = format!(
            r#"{{"model":"anthropic/unlisted","messages":[{{"role":"system","content":{content}}},{{"role":"user","content":"hi"}}],"cache_control":{{"type":"ephemeral"}}}}"#
        );
        let request = EgressRequest {
            method: String::from("POST"),
            destination: String::from("openrouter.ai:443"),
            path: String::from("/api/v1/chat/completions"),
            headers: Vec::new(),
            body: body.into_bytes(),
            surrogate_b64: String::new(),
        };
        assert_eq!(unpriced(&request).is_some(), ours, "{content}");
    }
}

/// Asked through the path, and kept for this broker's other sessions.
#[test]
fn a_price_learned_serves_every_session() {
    let request = EgressRequest {
        method: String::from("POST"),
        destination: String::from("openrouter.ai:443"),
        path: String::from("/api/v1/chat/completions"),
        headers: Vec::new(),
        body: br#"{"model":"qwen/every-session","messages":[]}"#.to_vec(),
        surrogate_b64: String::new(),
    };
    let path = Asked::with([Ok(Some(PRICE))]);
    assert_eq!(of(&path, &request), Some(PRICE));
    assert_eq!(of(&Asked::with([]), &request), Some(PRICE));
    assert_eq!(*path.1.borrow(), ["qwen/every-session"]);
}
