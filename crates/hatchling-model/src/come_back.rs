//! When a provider that has too many requests says to come back (HTTP 429).
//!
//! The one reader of it, for the agent, which waits a short while out and
//! lets a request fail at once when the time is further away, and for the
//! broker, which then holds what nobody waits for (#1444): read twice, the
//! two could disagree.
//!
//! The time is in the answer's headers, each as its provider documents it.
//! Nothing is read out of a message's words, and a body only says that no
//! time holds: the account is out of credit.

use std::time::Duration;

use jiff::Timestamp;

/// The largest body of such an answer that's looked at. With one larger the
/// answer says nothing.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// What Anthropic counts, each with headers of its own.
const COUNTED: [&str; 4] = ["requests", "tokens", "input-tokens", "output-tokens"];

/// When a server that turned a request away as one too many takes it again,
/// as it says itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComeBack {
    /// At this time, in Unix seconds. It can be past.
    At(i64),
    /// At no time it can give: the account is out of credit, which `OpenAI`
    /// says with a 429 too.
    Never,
}

impl ComeBack {
    /// What an answer of `status`, with `headers` and `body`, come at `at`
    /// in Unix seconds, says of it.
    ///
    /// `None` when that's nothing: it isn't a 429, or it gives no time, or
    /// none that can be read. A `Retry-After` is the word on it, whatever
    /// stands beside it.
    #[must_use]
    pub fn read(status: u16, headers: &[(String, String)], body: &[u8], at: i64) -> Option<Self> {
        if status != 429 || body.len() > MAX_BODY_BYTES {
            return None;
        }
        if out_of_credit(body) {
            return Some(Self::Never);
        }
        let time = named(headers, "retry-after").map_or_else(
            || openrouter_reset(headers).or_else(|| anthropic_reset(headers)),
            |after| retry_after(after, at),
        );
        time.map(Self::At)
    }

    /// How long that is from `at`, in Unix seconds: nothing when it's past,
    /// and the longest there is for [`Self::Never`].
    #[must_use]
    pub fn away(self, at: i64) -> Duration {
        match self {
            Self::At(time) => {
                let secs = u64::try_from(time.saturating_sub(at)).unwrap_or_default();
                Duration::from_secs(secs)
            }
            Self::Never => Duration::MAX,
        }
    }
}

/// Whether `body` says the account is out of credit.
fn out_of_credit(body: &[u8]) -> bool {
    let said = serde_json::from_slice::<serde_json::Value>(body).unwrap_or_default();
    ["/error/code", "/error/type"]
        .iter()
        .filter_map(|at| said.pointer(at))
        .any(|code| code == "insufficient_quota")
}

/// The first of `headers` called `name`.
fn named<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// `text` as a whole number: its digits and nothing else.
fn whole(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// The time of a `Retry-After`: so many seconds from `at`, or a date (RFC
/// 9110, 10.2.3).
fn retry_after(text: &str, at: i64) -> Option<i64> {
    let Some(secs) = whole(text) else {
        return http_date(text);
    };
    Some(at.saturating_add(i64::try_from(secs).unwrap_or(i64::MAX)))
}

/// The instant an HTTP date names, as `Sun, 06 Nov 1994 08:49:37 GMT`, in
/// Unix seconds; `None` for anything else.
fn http_date(text: &str) -> Option<i64> {
    let read = jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(text);
    read.ok().map(Timestamp::as_second)
}

/// When a limit of `OpenRouter`'s own with nothing left starts over: it says
/// so in milliseconds, and sends no `Retry-After` for a day's calls.
fn openrouter_reset(headers: &[(String, String)]) -> Option<i64> {
    if named(headers, "x-ratelimit-remaining")? != "0" {
        return None;
    }
    let millis = whole(named(headers, "x-ratelimit-reset")?)?;
    i64::try_from(millis.div_ceil(1000)).ok()
}

/// When the last of Anthropic's limits with nothing left starts over, to
/// the second after it.
fn anthropic_reset(headers: &[(String, String)]) -> Option<i64> {
    let reset = |counted: &&str| {
        let of = |what: &str| named(headers, &format!("anthropic-ratelimit-{counted}-{what}"));
        if of("remaining")? != "0" {
            return None;
        }
        let at: Timestamp = of("reset")?.parse().ok()?;
        let part = i64::from(at.subsec_nanosecond() > 0);
        at.as_second().checked_add(part)
    };
    COUNTED.iter().filter_map(reset).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-23T14:05:00Z, a Wednesday.
    const T0: i64 = 1_798_034_700;

    const HOUR: i64 = 3600;

    /// What a 429 at [`T0`] with these headers and `body` says.
    fn read(headers: &[(&str, &str)], body: &[u8]) -> Option<ComeBack> {
        of_status(429, headers, body)
    }

    fn of_status(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Option<ComeBack> {
        let headers: Vec<_> = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        ComeBack::read(status, &headers, body, T0)
    }

    const fn in_secs(secs: i64) -> ComeBack {
        ComeBack::At(T0 + secs)
    }

    /// A `Retry-After` is read as seconds or as a date. When it's neither,
    /// nothing else is read in its place.
    #[test]
    fn a_retry_after_says_when_to_come_back() {
        let after = |text: &str| read(&[("retry-AFTER", text)], b"{}");
        assert_eq!(after("7"), Some(in_secs(7)));
        assert_eq!(after(" 3600 "), Some(in_secs(HOUR)));
        assert_eq!(after("0"), Some(in_secs(0)));
        assert_eq!(after("Wed, 23 Dec 2026 15:05:00 GMT"), Some(in_secs(HOUR)));
        assert_eq!(after("Wed, 23 Dec 2026 13:05:00 GMT"), Some(in_secs(-HOUR)));
        for ages in ["9223372036854775807", "18446744073709551615"] {
            assert_eq!(after(ages), Some(ComeBack::At(i64::MAX)), "{ages}");
        }
        for nothing in [
            "",
            "-3600",
            "+3600",
            "3600.5",
            "3600s",
            "tomorrow",
            "99999999999999999999999",
            "Mon, 23 Dec 2026 15:05:00 GMT",
            "Wed, 33 Dec 2026 15:05:00 GMT",
            "Wed, 23 Dec 2026",
        ] {
            assert_eq!(after(nothing), None, "{nothing}");
        }
        let millis = (T0 + HOUR).saturating_mul(1000).to_string();
        let both = |after: &str| {
            let headers = [
                ("X-RateLimit-Remaining", "0"),
                ("X-RateLimit-Reset", millis.as_str()),
                ("Retry-After", after),
            ];
            read(&headers, b"{}")
        };
        assert_eq!(both("5"), Some(in_secs(5)), "it's the first read");
        assert_eq!(both("soon"), None);
    }

    /// `OpenRouter`'s own reset is read, in milliseconds, where nothing
    /// remains, and never with calls left.
    #[test]
    fn openrouters_reset_says_when_to_come_back() {
        let said = |remaining: &str, reset: &str| {
            let headers = [
                ("x-ratelimit-limit", "50"),
                ("x-ratelimit-remaining", remaining),
                ("x-ratelimit-reset", reset),
            ];
            read(&headers, b"{}")
        };
        let millis = |second: i64| second.saturating_mul(1000).to_string();
        assert_eq!(said("0", &millis(T0 + 9 * HOUR)), Some(in_secs(9 * HOUR)));
        assert_eq!(
            said("0", "1798038300001"),
            Some(in_secs(HOUR + 1)),
            "not early"
        );
        for (remaining, reset) in [
            ("1", millis(T0 + HOUR)),
            ("", millis(T0 + HOUR)),
            ("0", format!("-{}", millis(T0 + HOUR))),
            ("0", String::from("1h")),
            ("0", String::new()),
        ] {
            assert_eq!(said(remaining, &reset), None, "{remaining} {reset}");
        }
        let alone = millis(T0 + HOUR);
        assert_eq!(read(&[("X-RateLimit-Reset", &alone)], b"{}"), None);
        assert_eq!(read(&[("X-RateLimit-Remaining", "0")], b"{}"), None);
    }

    /// Anthropic's limits say it each for itself: the last to start over,
    /// of those with nothing left.
    #[test]
    fn anthropics_resets_say_when_to_come_back() {
        let one = |remaining: &str, reset: &str| {
            let headers = [
                ("anthropic-ratelimit-requests-remaining", remaining),
                ("anthropic-ratelimit-requests-reset", reset),
            ];
            read(&headers, b"{}")
        };
        assert_eq!(one("0", "2026-12-23T15:05:00Z"), Some(in_secs(HOUR)));
        assert_eq!(one("0", "2026-12-23T15:05:00.2Z"), Some(in_secs(HOUR + 1)));
        assert_eq!(one("7", "2026-12-23T15:05:00Z"), None);
        for nothing in ["60", ""] {
            assert_eq!(one("0", nothing), None, "{nothing}");
        }
        let headers = [
            ("anthropic-ratelimit-requests-remaining", "3"),
            ("anthropic-ratelimit-requests-reset", "2026-12-23T19:05:00Z"),
            ("anthropic-ratelimit-tokens-remaining", "0"),
            ("anthropic-ratelimit-tokens-reset", "2026-12-23T15:05:00Z"),
            ("anthropic-ratelimit-input-tokens-remaining", "0"),
            (
                "anthropic-ratelimit-input-tokens-reset",
                "2026-12-23T17:05:00Z",
            ),
            ("anthropic-ratelimit-output-tokens-remaining", "0"),
            (
                "anthropic-ratelimit-output-tokens-reset",
                "2026-12-23T16:05:00Z",
            ),
        ];
        assert_eq!(read(&headers, b"{}"), Some(in_secs(3 * HOUR)));
    }

    /// Only a 429 says it, and its body gives no time: not in its words,
    /// nor in what another provider said. One that's out of credit says
    /// never, whatever its headers do, and one too large says nothing.
    #[test]
    fn nothing_else_says_when_to_come_back() {
        let hour = [("Retry-After", "3600")];
        for status in [200, 400, 401, 402, 403, 500, 503, 529] {
            assert_eq!(of_status(status, &hour, b"{}"), None, "{status}");
        }
        assert_eq!(read(&[], b"{}"), None);
        let millis = (T0 + HOUR).saturating_mul(1000);
        let body = format!(
            r#"{{"error":{{"message":"Rate limit exceeded: free-models-per-day. Try again in 3600 seconds","code":429,"metadata":{{"raw":"retry after 3600","provider_name":"Other","headers":{{"Retry-After":"3600","X-RateLimit-Remaining":"0","X-RateLimit-Reset":"{millis}"}}}}}}}}"#
        );
        assert_eq!(read(&[], body.as_bytes()), None);
        for spent in [
            &br#"{"error":{"code":"insufficient_quota"}}"#[..],
            br#"{"error":{"type":"insufficient_quota","code":null}}"#,
        ] {
            assert_eq!(read(&hour, spent), Some(ComeBack::Never));
            assert_eq!(read(&[], spent), Some(ComeBack::Never));
        }
        for other in [&b""[..], b"<html>busy</html>", b"[]"] {
            assert_eq!(read(&hour, other), Some(in_secs(HOUR)));
        }
        assert_eq!(
            read(&hour, " ".repeat(65_536).as_bytes()),
            Some(in_secs(HOUR))
        );
        assert_eq!(read(&hour, " ".repeat(65_537).as_bytes()), None);
    }

    /// A time that's past is no time away, and never is the longest there
    /// is.
    #[test]
    fn how_long_it_is_away_is_counted_from_now() {
        let away = |secs| ComeBack::At(T0 + secs).away(T0);
        assert_eq!(away(121), Duration::from_secs(121));
        assert_eq!((away(0), away(-HOUR)), (Duration::ZERO, Duration::ZERO));
        assert_eq!(ComeBack::Never.away(T0), Duration::MAX);
    }
}
