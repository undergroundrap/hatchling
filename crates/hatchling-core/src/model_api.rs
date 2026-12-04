//! The API a model's server speaks (WO-066).
//!
//! Shared configuration vocabulary, as [`crate::ModelReasoning`] is: the
//! broker reads it from the operator's settings and hands it to each run,
//! and the agent picks its provider by it.

use serde::{Deserialize, Serialize};

/// Which API the agent speaks to its model's server.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelApi {
    /// Chat completions, which `OpenAI`, `OpenRouter`, Ollama and most local
    /// servers speak. What every install spoke before WO-066.
    #[default]
    ChatCompletions,
    /// Anthropic's Messages API.
    Messages,
    /// `OpenAI`'s Responses API, kept stateless: every call says
    /// `store: false` and carries the whole conversation.
    Responses,
}

impl ModelApi {
    /// Every setting, in the order they're listed to the operator.
    pub const ALL: [Self; 3] = [Self::ChatCompletions, Self::Messages, Self::Responses];

    /// What a setting that isn't one of these is told it should be.
    pub const EXPECTED: &'static str = "expected chat-completions, messages or responses";

    /// Reads the exact configuration vocabulary; unknown values fail closed.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|api| api.as_setting() == raw)
    }

    /// The spelling shared by environment settings and serialized runs.
    #[must_use]
    pub const fn as_setting(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chat-completions",
            Self::Messages => "messages",
            Self::Responses => "responses",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_spellings_parse_serialize_and_round_trip() {
        assert_eq!(ModelApi::default(), ModelApi::ChatCompletions);
        for (raw, api) in [
            ("chat-completions", ModelApi::ChatCompletions),
            ("messages", ModelApi::Messages),
            ("responses", ModelApi::Responses),
        ] {
            assert_eq!(ModelApi::parse(raw), Some(api));
            assert_eq!(api.as_setting(), raw);
            let encoded = serde_json::to_string(&api).unwrap();
            assert_eq!(encoded, format!("\"{raw}\""));
            assert_eq!(serde_json::from_str::<ModelApi>(&encoded).unwrap(), api);
            assert!(ModelApi::EXPECTED.contains(raw), "{raw} is listed");
        }
        assert_eq!(ModelApi::ALL.len(), 3);
    }

    #[test]
    fn unknown_or_ambiguous_apis_are_refused() {
        for raw in [
            "",
            "openai",
            "anthropic",
            "chat",
            "chat_completions",
            "Messages",
            "messages ",
            " messages",
            "Responses",
            "response",
            "openai-responses",
        ] {
            assert_eq!(ModelApi::parse(raw), None, "{raw:?}");
            assert!(serde_json::from_value::<ModelApi>(serde_json::json!(raw)).is_err());
        }
        assert!(serde_json::from_str::<ModelApi>("null").is_err());
    }
}
