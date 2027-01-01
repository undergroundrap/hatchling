//! What a model call read, as its server's usage says it, and what of that
//! counts toward a run's token budget (WO-051, #1583).
//!
//! The broker counts with it, and refuses the call after the budget is
//! reached. The agent counts with it too, so that its last turn comes before
//! that refusal. One reader and one sum, here, so that the two come to the
//! same number for the same reply.
//!
//! The APIs say what came from the cache in two ways: Anthropic's Messages
//! counts it beside `input_tokens`, and chat completions and `OpenAI`'s
//! Responses count it inside their input.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a usage calls the tokens a call read: each of these is added up.
const READ: [&str; 4] = [
    "prompt_tokens",
    "input_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
];

/// Of those, the input itself, which a call that read anything has.
const INPUT: [&str; 2] = ["prompt_tokens", "input_tokens"];

/// The tokens a model call read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputTokens {
    /// All of them, those read from the cache and written to it included.
    pub all: u64,
    /// Of those, the ones read from the cache: none when the usage doesn't
    /// say, or can't be right.
    pub cached: u64,
}

impl InputTokens {
    /// What `usage`, a reply's, says its call read, or `None` when it says
    /// nothing of it.
    ///
    /// None of it is cached when the usage gives no input beside the cache's
    /// counts, when what was read from the cache and written to it is more
    /// than the input, when what was written is given and isn't a count, or
    /// when the input is past counting.
    #[must_use]
    pub fn read(usage: &Value) -> Option<Self> {
        let all = READ
            .iter()
            .filter_map(|key| usage.get(*key)?.as_u64())
            .reduce(u64::saturating_add)?;
        let says_input = INPUT
            .iter()
            .any(|key| usage.get(*key).is_some_and(Value::is_u64));
        let cached = cache_read(usage).unwrap_or(0);
        let of_cache = cached.checked_add(cache_written(usage).unwrap_or(0));
        let adds_up =
            all < u64::MAX && !odd_write(usage) && of_cache.is_some_and(|of_cache| of_cache <= all);
        Some(Self {
            all,
            cached: if says_input && adds_up { cached } else { 0 },
        })
    }

    /// `all` tokens, none of them known to be cached.
    #[must_use]
    pub const fn in_full(all: u64) -> Self {
        Self { all, cached: 0 }
    }
}

/// What `usage` says was read from the cache, in each API's words.
#[must_use]
pub fn cache_read(usage: &Value) -> Option<u64> {
    first(
        usage,
        [
            "/cache_read_input_tokens",
            "/input_tokens_details/cached_tokens",
            "/prompt_tokens_details/cached_tokens",
        ],
    )
}

/// Where each API says what was written to the cache.
const WRITTEN: [&str; 3] = [
    "/cache_creation_input_tokens",
    "/input_tokens_details/cache_write_tokens",
    "/prompt_tokens_details/cache_write_tokens",
];

/// What `usage` says was written to the cache, likewise.
fn cache_written(usage: &Value) -> Option<u64> {
    first(usage, WRITTEN)
}

/// Whether `usage` gives something for what was written to the cache that
/// isn't a count: one below nothing, say.
fn odd_write(usage: &Value) -> bool {
    WRITTEN
        .iter()
        .filter_map(|at| usage.pointer(at))
        .any(|written| !written.is_null() && !written.is_u64())
}

/// The first of `places` in `usage` that holds a count.
fn first(usage: &Value, places: [&str; 3]) -> Option<u64> {
    places.iter().find_map(|at| usage.pointer(at)?.as_u64())
}

/// What a token read from the cache counts toward a run's token budget: a
/// share of one, in whole percent from 1 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct CachedShare(u64);

impl CachedShare {
    /// A cached token counts as any other.
    pub const FULL: Self = Self(100);

    /// The share `cached`, a price for a token read from the cache, is of
    /// `input`, the price of one read anew: rounded up, and never more than
    /// the whole. The whole when there's no price for either.
    #[must_use]
    pub fn of_prices(cached: u64, input: u64) -> Self {
        if input == 0 {
            return Self::FULL;
        }
        let percent = u128::from(cached)
            .saturating_mul(100)
            .div_ceil(u128::from(input));
        // None, for a cached token that costs nothing, and more than the whole
        // are no share.
        u64::try_from(percent)
            .map_err(|_| "past counting")
            .and_then(Self::try_from)
            .unwrap_or(Self::FULL)
    }

    /// It, in percent.
    #[must_use]
    pub const fn percent(self) -> u64 {
        self.0
    }

    /// What `read` counts toward the budget: what wasn't read from the
    /// cache in full, and what was at this share, rounded up.
    #[must_use]
    pub fn counts(self, read: InputTokens) -> u64 {
        let cached = u128::from(read.cached)
            .saturating_mul(u128::from(self.0))
            .div_ceil(100);
        read.all
            .saturating_sub(read.cached)
            .saturating_add(u64::try_from(cached).unwrap_or(u64::MAX))
    }
}

impl Default for CachedShare {
    fn default() -> Self {
        Self::FULL
    }
}

impl TryFrom<u64> for CachedShare {
    type Error = &'static str;

    fn try_from(percent: u64) -> Result<Self, Self::Error> {
        if (1..=100).contains(&percent) {
            Ok(Self(percent))
        } else {
            Err("a cached token's share is a whole percent from 1 to 100")
        }
    }
}

impl From<CachedShare> for u64 {
    fn from(share: CachedShare) -> Self {
        share.0
    }
}

impl std::str::FromStr for CachedShare {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<u64>().unwrap_or(0).try_into()
    }
}

#[cfg(test)]
#[path = "input_tokens_tests.rs"]
mod tests;
