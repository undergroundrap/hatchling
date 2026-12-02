//! Operator-selected thinking mode for the ordinary model client.
//!
//! This is shared configuration vocabulary, not an egress restriction.

use serde::{Deserialize, Serialize};

/// Thinking behavior requested from an OpenAI-compatible endpoint.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ModelReasoning {
    /// Leave the request unchanged and let the provider choose.
    #[default]
    ProviderDefault,
    /// Send `reasoning: {"enabled": false, "effort": "none"}`; an endpoint
    /// may refuse it.
    Disabled,
    /// Send `reasoning: {"effort": "minimal"}` (#877): the least thinking
    /// the model does at all. The levels below ask for more, in order. A
    /// provider maps one it doesn't take to the nearest it does; some local
    /// models think the same at every level.
    Minimal,
    /// Send `reasoning: {"effort": "low"}` (#877).
    Low,
    /// Send `reasoning: {"effort": "medium"}` (#877).
    Medium,
    /// Send `reasoning: {"effort": "high"}` (#877).
    High,
    /// Send `reasoning: {"effort": "xhigh"}` (#877).
    Xhigh,
    /// Send `reasoning: {"effort": "max"}` (#877): the most the provider
    /// offers.
    Max,
}

impl ModelReasoning {
    /// Every setting, in the order they're listed to the operator.
    pub const ALL: [Self; 8] = [
        Self::ProviderDefault,
        Self::Disabled,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Xhigh,
        Self::Max,
    ];

    /// What a setting that isn't one of these is told it should be.
    pub const EXPECTED: &'static str =
        "expected provider-default, disabled, minimal, low, medium, high, xhigh or max";

    /// Reads the exact configuration vocabulary; unknown values fail closed.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_setting() == raw)
    }

    /// The spelling shared by environment settings and serialized runs.
    #[must_use]
    pub const fn as_setting(self) -> &'static str {
        match self {
            Self::ProviderDefault => "provider-default",
            Self::Disabled => "disabled",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// The effort a request asks for, when the operator chose one (#877):
    /// neither the provider's default nor thinking off.
    #[must_use]
    pub const fn effort(self) -> Option<&'static str> {
        match self {
            Self::ProviderDefault | Self::Disabled => None,
            Self::Minimal | Self::Low | Self::Medium | Self::High | Self::Xhigh | Self::Max => {
                Some(self.as_setting())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_spellings_parse_serialize_and_round_trip() {
        assert_eq!(ModelReasoning::default(), ModelReasoning::ProviderDefault);
        for (raw, mode) in [
            ("provider-default", ModelReasoning::ProviderDefault),
            ("disabled", ModelReasoning::Disabled),
            ("minimal", ModelReasoning::Minimal),
            ("low", ModelReasoning::Low),
            ("medium", ModelReasoning::Medium),
            ("high", ModelReasoning::High),
            ("xhigh", ModelReasoning::Xhigh),
            ("max", ModelReasoning::Max),
        ] {
            assert_eq!(ModelReasoning::parse(raw), Some(mode));
            assert_eq!(mode.as_setting(), raw);
            let encoded = serde_json::to_string(&mode).unwrap();
            assert_eq!(encoded, format!("\"{raw}\""));
            assert_eq!(
                serde_json::from_str::<ModelReasoning>(&encoded).unwrap(),
                mode
            );
            assert!(ModelReasoning::EXPECTED.contains(raw), "{raw} is listed");
        }
        assert_eq!(ModelReasoning::ALL.len(), 8);
    }

    #[test]
    fn only_a_chosen_level_is_an_effort() {
        assert_eq!(ModelReasoning::ProviderDefault.effort(), None);
        assert_eq!(ModelReasoning::Disabled.effort(), None);
        for (mode, effort) in [
            (ModelReasoning::Minimal, "minimal"),
            (ModelReasoning::Low, "low"),
            (ModelReasoning::Medium, "medium"),
            (ModelReasoning::High, "high"),
            (ModelReasoning::Xhigh, "xhigh"),
            (ModelReasoning::Max, "max"),
        ] {
            assert_eq!(mode.effort(), Some(effort));
        }
    }

    #[test]
    fn unknown_or_ambiguous_modes_are_refused() {
        for raw in [
            "",
            "off",
            "false",
            "Disabled",
            "disabled ",
            " disabled",
            "auto",
            "none",
            "High",
            "x-high",
            "xhigh ",
        ] {
            assert_eq!(ModelReasoning::parse(raw), None, "{raw:?}");
            assert!(serde_json::from_value::<ModelReasoning>(serde_json::json!(raw)).is_err());
        }
        assert!(serde_json::from_str::<ModelReasoning>("null").is_err());
    }
}
