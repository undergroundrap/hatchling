use serde_json::json;

use super::*;

/// The replies the broker's count and the agent's are held to as well, each in
/// a test of its own, so that the two agree to the token.
const CASES: &str = include_str!("input_tokens_cases.json");

fn share(percent: u64) -> CachedShare {
    percent.try_into().unwrap()
}

/// What each reply read, and what of that counts.
#[test]
fn each_reply_counts_as_its_cache_says() {
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    assert_eq!(cases.len(), 23);
    for case in cases {
        let number = |key: &str| case.get(key).and_then(Value::as_u64).unwrap();
        let read = InputTokens::read(case.get("usage").unwrap()).unwrap();
        assert_eq!(read.all, number("read"), "{case}");
        assert_eq!(
            share(number("share")).counts(read),
            number("counts"),
            "{case}"
        );
        // At the whole it counts as it did before there was a share.
        assert_eq!(CachedShare::FULL.counts(read), read.all, "{case}");
    }
}

/// A usage that says nothing of what was read says nothing here.
#[test]
fn a_usage_with_no_input_reads_nothing() {
    for usage in [
        json!({}),
        json!(null),
        json!({"output_tokens": 5}),
        json!({"prompt_tokens_details": {"cached_tokens": 900}}),
        json!({"input_tokens": "9", "prompt_tokens": 1.5}),
    ] {
        assert_eq!(InputTokens::read(&usage), None, "{usage}");
    }
}

/// No usage makes a call count less than its share of what it read, or more
/// than all of it.
#[test]
fn a_call_counts_between_its_share_and_the_whole() {
    let numbers = [0, 1, 99, 100, 101, 5_000, u64::MAX - 1, u64::MAX];
    for input in numbers {
        for cached in numbers {
            for written in numbers {
                let apart = json!({"input_tokens": input, "cache_read_input_tokens": cached,
                                   "cache_creation_input_tokens": written});
                let inside = json!({"prompt_tokens": input, "prompt_tokens_details":
                                    {"cached_tokens": cached, "cache_write_tokens": written}});
                for usage in [apart, inside] {
                    let read = InputTokens::read(&usage).unwrap();
                    for percent in [1, 3, 100] {
                        let counts = share(percent).counts(read);
                        let least = u128::from(read.all) * u128::from(percent);
                        assert!(u128::from(counts) * 100 >= least, "{usage} at {percent}");
                        assert!(counts <= read.all, "{usage} at {percent}");
                        let uncached = read.all - read.cached;
                        assert!(counts >= uncached, "{usage} at {percent}");
                    }
                }
            }
        }
    }
}

/// A share is a whole percent from 1 to 100, and nothing else is one.
#[test]
fn a_share_is_a_percent_from_one_to_a_hundred() {
    for percent in [1, 2, 99, 100] {
        assert_eq!(share(percent).percent(), percent);
        assert_eq!(percent.to_string().parse(), Ok(share(percent)));
        assert_eq!(
            serde_json::to_value(share(percent)).unwrap(),
            json!(percent)
        );
    }
    for wrong in [0, 101, u64::MAX] {
        assert!(CachedShare::try_from(wrong).is_err(), "{wrong}");
        assert!(wrong.to_string().parse::<CachedShare>().is_err(), "{wrong}");
        assert!(serde_json::from_value::<CachedShare>(json!(wrong)).is_err());
    }
    for wrong in ["", "ten", "-5", "2.5", "5%"] {
        assert!(wrong.parse::<CachedShare>().is_err(), "{wrong}");
    }
    assert_eq!(CachedShare::default(), CachedShare::FULL);
    assert_eq!(CachedShare::FULL.percent(), 100);
}

/// The share two prices make is rounded up, and the whole where either is
/// missing or the cached one is the dearer.
#[test]
fn two_prices_make_a_share() {
    let of = |cached, input| CachedShare::of_prices(cached, input).percent();
    assert_eq!(of(200_000, 4_000_000), 5);
    assert_eq!(of(200_000, 8_000_000), 3, "2.5 %");
    assert_eq!(of(1, u64::MAX), 1);
    assert_eq!(of(99, 100), 99);
    assert_eq!(of(991, 1_000), 100);
    assert_eq!(of(100, 100), 100);
    assert_eq!(of(101, 100), 100);
    assert_eq!(of(0, 100), 100, "no price for a cached token");
    assert_eq!(of(100, 0), 100, "no price for input");
    assert_eq!(of(0, 0), 100);
    assert_eq!(of(u64::MAX, 1), 100);
}
