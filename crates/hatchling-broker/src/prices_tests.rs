use serde_json::json;

use super::*;

fn input(tokens: u64) -> Used {
    Used {
        input: tokens,
        ..Used::default()
    }
}

/// Each part of `rates`, in one order.
const fn parts(rates: &Rates) -> [u64; 5] {
    [
        rates.input,
        rates.cache_read,
        rates.cache_write,
        rates.cache_write_long,
        rates.output,
    ]
}

/// The dearest price for a provider is at least each listed model's, in
/// every part, long or not; the price of an `OpenRouter` call that states
/// none is at least both. So no model costs more than its unlisted price.
#[test]
fn the_unlisted_price_is_the_dearest_of_each_part() {
    for row in &TABLE {
        let dearest = match row.provider {
            Provider::OpenAi => OPENAI_UNLISTED,
            Provider::Anthropic => ANTHROPIC_UNLISTED,
            Provider::OpenRouter => unreachable!("OpenRouter states its own"),
        };
        let rates = std::iter::once(row.rates).chain(row.long.map(|(_, long)| long));
        for rates in rates {
            for (part, most) in parts(&rates).into_iter().zip(parts(&dearest)) {
                assert!(part <= most, "{}: {part} > {most}", row.id);
            }
            // A cache read never costs more than input; a write never less.
            assert!(rates.cache_read <= rates.input, "{}", row.id);
            assert!(rates.cache_write >= rates.input, "{}", row.id);
            assert!(rates.cache_write_long >= rates.cache_write, "{}", row.id);
        }
    }
    for (both, each) in parts(&ANY_UNLISTED).into_iter().zip(
        parts(&OPENAI_UNLISTED)
            .into_iter()
            .zip(parts(&ANTHROPIC_UNLISTED)),
    ) {
        assert_eq!(both, each.0.max(each.1));
    }
    let mut ids: Vec<&str> = TABLE.iter().map(|row| row.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), TABLE.len(), "an id is listed twice");
    assert!(is_snapshot_date(&format!("-{PRICES_OF}")));
}

/// Only the three providers' own hosts charge, however the egress
/// writes them; a look-alike is none of them.
#[test]
fn a_provider_is_known_by_its_host_alone() {
    for (destination, provider) in [
        ("api.openai.com:443", Some(Provider::OpenAi)),
        ("API.OpenAI.com:443", Some(Provider::OpenAi)),
        ("api.openai.com.:443", Some(Provider::OpenAi)),
        ("api.openai.com", Some(Provider::OpenAi)),
        ("api.anthropic.com:443", Some(Provider::Anthropic)),
        ("openrouter.ai:443", Some(Provider::OpenRouter)),
        ("localhost:11434", None),
        ("openai.com:443", None),
        ("xapi.openai.com:443", None),
        ("api.openai.com.example:443", None),
        ("api.anthropic.co:443", None),
        ("eu.openrouter.ai:443", None),
        ("", None),
        // OpenAI's regional hosts are OpenAI.
        ("eu.api.openai.com:443", Some(Provider::OpenAi)),
        ("US.API.OPENAI.COM:443", Some(Provider::OpenAi)),
        ("jp.api.openai.com.:443", Some(Provider::OpenAi)),
        ("au1.api.openai.com", Some(Provider::OpenAi)),
        ("a.b.api.openai.com:443", Some(Provider::OpenAi)),
        ("eu-1.api.openai.com:443", Some(Provider::OpenAi)),
        ("eu.api.openai.com..:443", Some(Provider::OpenAi)),
        (".api.openai.com:443", None),
        ("eu_1.api.openai.com:443", None),
        ("eu.api.openai.com.example:443", None),
        ("eu.api.anthropic.com:443", None),
    ] {
        assert_eq!(provider_of(destination), provider, "{destination}");
    }
}

/// A call to one of `OpenAI`'s regional hosts costs a tenth more, rounded
/// up; one anywhere else costs its price.
#[test]
fn a_regional_host_costs_a_tenth_more() {
    for (destination, list, there) in [
        ("eu.api.openai.com:443", 100, 110),
        ("eu.api.openai.com:443", 101, 112),
        ("eu.api.openai.com:443", 1, 2),
        ("eu.api.openai.com:443", 0, 0),
        ("EU.api.openai.com.:443", 10, 11),
        (
            "eu.api.openai.com:443",
            u64::MAX / 11,
            (u64::MAX / 11 * 11).div_ceil(10),
        ),
        ("eu.api.openai.com:443", u64::MAX / 11 + 1, u64::MAX),
        ("eu.api.openai.com:443", u64::MAX, u64::MAX),
        ("api.openai.com:443", 101, 101),
        ("api.anthropic.com:443", 101, 101),
        ("openrouter.ai:443", 101, 101),
        ("a.b.api.openai.com:443", 101, 112),
        ("eu_1.api.openai.com:443", 101, 101),
        ("localhost:11434", 101, 101),
    ] {
        assert_eq!(
            at_destination(destination, list),
            there,
            "{destination} {list}"
        );
    }
}

/// An embedding model is priced at its input price, and writes nothing.
#[test]
fn an_embedding_is_priced_at_its_input() {
    let used = Used {
        input: 1_000_000,
        output: 5_000_000,
        ..Used::default()
    };
    for (model, micro_usd) in [
        ("text-embedding-3-small", 20_000),
        ("text-embedding-3-large", 130_000),
        ("text-embedding-ada-002", 100_000),
    ] {
        let cost = priced(Provider::OpenAi, model, &used);
        assert_eq!(cost.micro_usd, micro_usd, "{model}");
        assert!(!cost.unlisted, "{model}");
    }
    let embedding = embedding(7);
    assert_eq!(parts(&embedding), [7, 7, 7, 7, 0]);
}

/// A model is listed by its id, or its id and a snapshot's date; a name
/// that only starts like one is unlisted.
#[test]
fn a_model_is_listed_by_its_id_or_its_snapshots() {
    for model in [
        "gpt-6.2-astra",
        "gpt-6.2-astra-2026-10-01",
        "gpt-6.2-astra-20261001",
    ] {
        assert_eq!(
            listed(Provider::OpenAi, model).map(|row| row.id),
            Some("gpt-6.2-astra"),
            "{model}"
        );
    }
    for model in [
        "gpt-6.2-astra-mini",
        "gpt-6.2-astra-2026-1-01",
        "gpt-6.2-astra-2026a10a01",
        "gpt-6.2-astra2026-10-01",
        "gpt-6.2-astra-2026100",
        "GPT-6.2-astra",
        "gpt-6.2",
        "",
    ] {
        assert!(listed(Provider::OpenAi, model).is_none(), "{model}");
    }
    // A model is listed under its own provider only.
    assert!(listed(Provider::Anthropic, "gpt-6.2-astra").is_none());
    assert!(listed(Provider::OpenAi, "claude-opus-5-5").is_none());
    assert_eq!(
        listed(Provider::Anthropic, "claude-opus-5-5-20261101").map(|row| row.id),
        Some("claude-opus-5-5")
    );
    // OpenRouter's calls are never priced by the table, even by a name
    // it lists.
    assert!(priced(Provider::OpenRouter, "gpt-6-luna", &input(1)).unlisted);
}

/// A long prompt is priced long from just past where its provider says,
/// the cached and written counted in.
#[test]
fn a_long_prompt_is_priced_long_past_its_bound() {
    let cost = |provider, model, used: Used| priced(provider, model, &used).micro_usd;
    // gpt-6.2-astra: $8 a million, $16 past 272K.
    assert_eq!(
        cost(Provider::OpenAi, "gpt-6.2-astra", input(272_000)),
        2_176_000
    );
    assert_eq!(
        cost(Provider::OpenAi, "gpt-6.2-astra", input(272_001)),
        4_352_016
    );
    // Haiku 5.5: $0.10, and $0.50 past 100K, the cache read counted in.
    assert_eq!(
        cost(Provider::Anthropic, "claude-haiku-5-5", input(100_000)),
        10_000
    );
    let read = Used {
        input: 100_001,
        cache_read: 100_000,
        ..Used::default()
    };
    // 1 at $0.50 and 100,000 read at $0.05: 0.5 + 5,000, rounded up.
    assert_eq!(cost(Provider::Anthropic, "claude-haiku-5-5", read), 5_001);
    // A model with no long price stays at its own.
    assert_eq!(
        cost(Provider::OpenAi, "gpt-5.4-nano", input(1_000_000)),
        200_000
    );
}

/// A call at `OpenAI`'s Fast tier, or Priority as it was named, costs
/// twice its model's price, and one at Ultrafast six times, long or not.
/// A model off the list is that times its dearest. A tier with no known
/// price is `OpenAI`'s dearest at six times, and any other provider's
/// dearest, each marked unlisted.
#[test]
fn a_dearer_tier_is_priced_at_its_multiple() {
    let at = |provider, model, tier, used: Used| {
        let cost = at_tier(provider, model, tier, &used);
        (cost.micro_usd, cost.unlisted)
    };
    let short = Used {
        input: 1_000,
        output: 100,
        ..Used::default()
    };
    // gpt-6.2-astra: 1,000 in at $8 and 100 out at $40, $0.012.
    for tier in ["fast", "priority"] {
        assert_eq!(
            at(Provider::OpenAi, "gpt-6.2-astra", tier, short),
            (24_000, false),
            "{tier}"
        );
    }
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-astra", "ultrafast", short),
        (72_000, false)
    );
    // Each part is multiplied, the cache's too: gpt-6.2-astra, 1,000
    // read at $0.40 and 1,000 written at $10, $0.0104.
    let cached = Used {
        input: 2_000,
        cache_read: 1_000,
        cache_write: 1_000,
        ..Used::default()
    };
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-astra", "fast", cached),
        (20_800, false)
    );
    // gpt-6.2-sol: 1,000 in at $2 and 100 out at $10, $0.003.
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-sol", "fast", short),
        (6_000, false)
    );
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-sol", "ultrafast", short),
        (18_000, false)
    );
    // Past 272K, gpt-6.2-astra is $16 in and $60 out: $4.806.
    let long = Used {
        input: 300_000,
        output: 100,
        ..Used::default()
    };
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-astra", "fast", long),
        (9_612_000, false)
    );
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-astra", "ultrafast", long),
        (28_836_000, false)
    );
    // A model off the list: its dearest, times its tier's multiple.
    let dear = |provider| dearest(provider, &short).micro_usd;
    assert_eq!(
        at(Provider::OpenAi, "gpt-7-unheard", "fast", short),
        (dear(Provider::OpenAi) * 2, true)
    );
    assert_eq!(
        at(Provider::OpenAi, "gpt-7-unheard", "ultrafast", short),
        (dear(Provider::OpenAi) * 6, true)
    );
    // A tier no price is known for.
    for tier in ["scale", "auto", "Fast", ""] {
        assert_eq!(
            at(Provider::OpenAi, "gpt-6.2-sol", tier, short),
            (dear(Provider::OpenAi) * 6, true),
            "{tier}"
        );
    }
    for tier in ["priority", "fast", "ultrafast"] {
        assert_eq!(
            at(Provider::Anthropic, "claude-opus-5-5", tier, short),
            (dear(Provider::Anthropic), true),
            "{tier}"
        );
        assert_eq!(
            at(Provider::OpenRouter, "openai/gpt-6.2-sol", tier, short),
            (dear(Provider::OpenRouter), true),
            "{tier}"
        );
    }
    // A count past any bill saturates.
    let most = Used {
        input: u64::MAX,
        ..Used::default()
    };
    assert_eq!(
        at(Provider::OpenAi, "gpt-6.2-astra", "ultrafast", most),
        (u64::MAX, false)
    );
}

/// Each part is priced at its own rate, the sum rounded up to a
/// millionth; counts that don't add up never price input below nothing,
/// and a count past any bill saturates.
#[test]
fn a_call_is_priced_by_its_parts_and_rounded_up() {
    // gpt-6-luna: $0.10 a million in, so a token is a tenth of a millionth.
    assert_eq!(
        priced(Provider::OpenAi, "gpt-6-luna", &input(1)).micro_usd,
        1
    );
    assert_eq!(
        priced(Provider::OpenAi, "gpt-6-luna", &input(10)).micro_usd,
        1
    );
    assert_eq!(
        priced(Provider::OpenAi, "gpt-6-luna", &input(11)).micro_usd,
        2
    );
    assert_eq!(
        priced(Provider::OpenAi, "gpt-6-luna", &input(0)).micro_usd,
        0
    );
    // Cache counts above the input: the uncached part is none.
    let over = Used {
        input: 10,
        cache_read: 1_000_000,
        ..Used::default()
    };
    // Sonnet 5.5's read at $0.10 a million: 100,000 millionths.
    assert_eq!(
        priced(Provider::Anthropic, "claude-sonnet-5-5", &over).micro_usd,
        100_000
    );
    let most = Used {
        input: u64::MAX,
        output: u64::MAX,
        ..Used::default()
    };
    assert_eq!(priced(Provider::OpenAi, "gpt-7", &most).micro_usd, u64::MAX);
    // Each part at its own rate: Fable 5.2's $8 in, $0.20 read, $10 and
    // $16 written, $40 out, a million of each.
    let each = Used {
        input: 4_000_000,
        cache_read: 1_000_000,
        cache_write: 1_000_000,
        cache_write_long: 1_000_000,
        output: 1_000_000,
    };
    assert_eq!(
        priced(Provider::Anthropic, "claude-fable-5-2", &each).micro_usd,
        usd(8 + 10 + 16 + 40, 200_000)
    );
}

/// A stated cost is read from its digits, rounded up to a millionth of a
/// dollar; what isn't a cost is none.
#[test]
fn a_stated_cost_is_read_exactly() {
    for (cost, micro) in [
        (json!(0), Some(0)),
        (json!(0.0), Some(0)),
        (json!(1), Some(1_000_000)),
        (json!(0.000_001), Some(1)),
        (json!(0.000_001_5), Some(2)),
        (json!(1e-7), Some(1)),
        (json!(1e-300), Some(1)),
        (json!(2.5e3), Some(2_500_000_000)),
        (json!(0.012_345_6), Some(12_346)),
        (json!(123.456_789), Some(123_456_789)),
        (json!(1e30), Some(u64::MAX)),
        (json!(u64::MAX), Some(u64::MAX)),
        (json!(-0.5), None),
        (json!(-1), None),
        (json!("0.5"), None),
        (json!(null), None),
    ] {
        assert_eq!(micro_usd_of(&cost), micro, "{cost}");
    }
    let usage = |extra: serde_json::Value| {
        let mut usage = json!({"cost": 0.25});
        if let (Some(usage), serde_json::Value::Object(extra)) = (usage.as_object_mut(), extra) {
            usage.extend(extra);
        }
        stated(&usage)
    };
    assert_eq!(usage(json!({})), Some(250_000));
    assert_eq!(usage(json!({"is_byok": false})), Some(250_000));
    assert_eq!(
        usage(json!({"is_byok": true, "cost_details": {"upstream_inference_cost": 1.5}})),
        Some(1_750_000)
    );
    assert_eq!(usage(json!({"is_byok": true})), None);
    assert_eq!(usage(json!({"is_byok": true, "cost_details": {}})), None);
    assert_eq!(usage(json!({"is_byok": "yes"})), None);
    assert_eq!(stated(&json!({"is_byok": false})), None);
}

/// What `OpenRouter` says of a call when asked later is its cost, with the
/// provider's charge when it ran on the owner's own key, and only of the
/// call asked about (#1054). The first is what it answered for a call left
/// partway, as it gave it.
#[test]
fn a_cost_asked_later_is_read() {
    let of = |data: serde_json::Value| {
        stated_later(json!({"data": data}).to_string().as_bytes(), "gen-1")
            .map(|told| (told.micro_usd, told.wrote))
    };
    assert_eq!(
        of(
            json!({"id": "gen-1", "total_cost": 0.000_902_25, "usage": 0.000_902_25, "cancelled": true, "finish_reason": null, "provider_name": "Fireworks", "streamed": true, "native_tokens_prompt": 15, "native_tokens_completion": 1500})
        ),
        Some((903, Some(1500)))
    );
    assert_eq!(
        of(json!({"id": "gen-1", "total_cost": 0, "is_byok": false})),
        Some((0, None))
    );
    assert_eq!(
        of(
            json!({"id": "gen-1", "total_cost": 0.25, "is_byok": true, "upstream_inference_cost": 1.5})
        ),
        Some((1_750_000, None))
    );
    // A count that isn't one isn't taken.
    assert_eq!(
        of(json!({"id": "gen-1", "total_cost": 1, "native_tokens_completion": -1})),
        Some((1_000_000, None))
    );
    for unsaid in [
        json!({"id": "gen-2", "total_cost": 0.25}),
        json!({"total_cost": 0.25}),
        json!({"id": 1, "total_cost": 0.25}),
        json!({"id": "gen-1"}),
        json!({"id": "gen-1", "total_cost": null}),
        json!({"id": "gen-1", "total_cost": -1}),
        json!({"id": "gen-1", "total_cost": 0.25, "is_byok": true}),
        json!({"id": "gen-1", "total_cost": 0.25, "is_byok": true, "upstream_inference_cost": null}),
        json!({"id": "gen-1", "total_cost": 0.25, "is_byok": 1}),
        json!(null),
    ] {
        assert_eq!(of(unsaid.clone()), None, "{unsaid}");
    }
    assert_eq!(stated_later(b"{", "gen-1"), None);
}

/// An `OpenRouter` call whose reply never stated its cost is priced at the
/// model it asked for: a free one at nothing, `OpenAI`'s and Anthropic's at
/// their own list, any other at the dearest (WO-066).
#[test]
fn an_openrouter_call_unstated_is_priced_at_its_model() {
    let used = Used {
        input: 1_000,
        output: 50,
        ..Used::default()
    };
    let at = |micro_usd, unlisted| Cost {
        micro_usd,
        unlisted,
    };
    assert_eq!(
        routed("nvidia/nemotron-3.5-super-vl:free", &used),
        at(0, false)
    );
    assert_eq!(
        routed("anthropic/claude-opus-5.5", &used),
        priced(Provider::Anthropic, "claude-opus-5-5", &used)
    );
    assert_eq!(routed("anthropic/claude-opus-5.5", &used), at(5_000, false));
    assert_eq!(
        routed("openai/gpt-6-luna", &used),
        priced(Provider::OpenAi, "gpt-6-luna", &used)
    );
    assert!(!routed("openai/gpt-6-luna", &used).unlisted);
    let dearest = dearest(Provider::OpenRouter, &used);
    assert!(dearest.unlisted);
    for model in ["meta/some-model", "openrouter/auto", "no-slash", ""] {
        assert_eq!(routed(model, &used), dearest, "{model}");
    }
    // Off its provider's list: that provider's dearest, marked.
    assert_eq!(
        routed("anthropic/claude-unknown", &used),
        super::dearest(Provider::Anthropic, &used)
    );
}

/// A listed model writes at most [`LISTED_MOST`] in one answer, by its id
/// or a snapshot's, and `OpenRouter`'s `openai/` and `anthropic/` ids as
/// they're priced; any other model's most isn't known. A model is known
/// here just when it's priced as listed. Only `OpenRouter`'s `:free`
/// costs nothing (WO-066).
#[test]
fn a_listed_model_writes_at_most_its_listed_most() {
    assert_eq!(LISTED_MOST, 131_072);
    for (provider, model) in [
        (Provider::Anthropic, "claude-opus-5-5"),
        (Provider::Anthropic, "claude-haiku-5-5-20261101"),
        (Provider::OpenAi, "gpt-6-luna"),
        (Provider::OpenAi, "gpt-6.2-astra-2026-10-01"),
        (Provider::OpenRouter, "anthropic/claude-opus-5.5"),
        (Provider::OpenRouter, "openai/gpt-6-luna"),
    ] {
        assert_eq!(most_written(provider, model), Some(LISTED_MOST), "{model}");
    }
    for (provider, model) in [
        (Provider::Anthropic, "claude-unknown"),
        (Provider::OpenAi, "gpt-unknown"),
        (Provider::OpenAi, "anthropic/claude-opus-5-5"),
        (Provider::OpenRouter, "claude-opus-5-5"),
        (Provider::OpenRouter, "gpt-6-luna"),
        (Provider::OpenRouter, "anthropic/claude-unknown"),
        (Provider::OpenRouter, "meta/some-model"),
        (Provider::OpenRouter, "openrouter/auto"),
        (Provider::OpenRouter, ""),
    ] {
        assert_eq!(most_written(provider, model), None, "{model}");
    }
    let used = input(1_000);
    for model in [
        "anthropic/claude-opus-5.5",
        "openai/gpt-6-luna",
        "anthropic/claude-unknown",
        "meta/some-model",
    ] {
        assert_eq!(
            most_written(Provider::OpenRouter, model).is_some(),
            !routed(model, &used).unlisted,
            "{model}"
        );
    }
    assert!(is_free(
        Provider::OpenRouter,
        "nvidia/nemotron-3.5-super-vl:free"
    ));
    assert!(!is_free(
        Provider::OpenRouter,
        "nvidia/nemotron-3.5-super-vl"
    ));
    assert!(is_free(Provider::OpenRouter, "openrouter/free"));
    assert!(!is_free(Provider::OpenRouter, "openrouter/auto"));
    assert!(!is_free(Provider::OpenAi, "gpt-6-luna:free"));
    assert!(!is_free(Provider::Anthropic, "claude-opus-5-5:free"));
}

/// Every row that writes was checked to write at most [`LISTED_MOST`], on
/// its provider's model page, as of [`PRICES_OF`]. A row added later
/// fails this until its most is checked and it's named here (WO-066).
#[test]
fn every_row_that_writes_was_checked_for_its_most() {
    const CHECKED: [&str; 19] = [
        "gpt-6.2-astra",
        "gpt-6.2-sol",
        "gpt-6-astra",
        "gpt-6.1-sol",
        "gpt-6.1-terra",
        "gpt-6-luna",
        "gpt-6-sol",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-5.5",
        "gpt-5.5-pro",
        "gpt-5.4",
        "gpt-5.4-mini",
        "gpt-5.4-nano",
        "claude-fable-5-2",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
    ];
    assert_eq!(PRICES_OF, "2026-12-04", "check each row's most again");
    let writing: Vec<&str> = TABLE
        .iter()
        .map(|row| row.id)
        .filter(|id| !id.starts_with("text-embedding-"))
        .collect();
    assert_eq!(writing, CHECKED);
}

/// What a million tokens may cost is the dearest way a token is read, and
/// the price of one written: at a model's long price only past where it
/// starts, and at its provider's dearest, marked, for one not listed.
#[test]
fn a_million_tokens_costs_at_most_its_dearest_read_and_its_output() {
    let opus = per_million(Provider::Anthropic, "claude-opus-5-5", 1_000_000);
    // Its hour's cache write, $8, is dearer than its input, $4.
    assert_eq!(
        opus,
        PerMillion {
            read: usd(8, 0),
            written: usd(20, 0),
            unlisted: false
        }
    );
    // Astra's cache write, $10, at its standard price up to 272K.
    let astra = |input| per_million(Provider::OpenAi, "gpt-6.2-astra", input);
    assert_eq!(
        (astra(OPENAI_LONG).read, astra(OPENAI_LONG).written),
        (usd(10, 0), usd(40, 0))
    );
    assert_eq!(
        (astra(OPENAI_LONG + 1).read, astra(OPENAI_LONG + 1).written),
        (usd(20, 0), usd(60, 0))
    );
    // A dated snapshot is its model.
    assert_eq!(
        per_million(Provider::OpenAi, "gpt-6.2-astra-2026-11-20", 1),
        astra(1)
    );
    for provider in [Provider::OpenAi, Provider::Anthropic, Provider::OpenRouter] {
        let rates = unlisted(provider);
        assert_eq!(
            per_million(provider, "not-a-listed-model", 1),
            PerMillion {
                read: parts(&rates)[..4].iter().copied().max().unwrap(),
                written: rates.output,
                unlisted: true
            },
            "{provider:?}"
        );
    }
}

/// `OpenRouter`'s answer about who offers `qwen/a`: `hosts`.
fn offers(hosts: &serde_json::Value) -> Option<Offered> {
    let answer = json!({"data": {"id": "qwen/a", "endpoints": hosts}});
    offered(answer.to_string().as_bytes(), "qwen/a")
}

/// Sets `key` of the object at `within` in `host`.
fn set(host: &mut serde_json::Value, within: &str, key: &str, value: serde_json::Value) {
    let object = host.pointer_mut(within).unwrap().as_object_mut().unwrap();
    object.insert(key.to_owned(), value);
}

/// A model's price on `OpenRouter` is the dearest of each part of it, of
/// every host it may send a call on to (#1054).
#[test]
fn a_models_price_is_its_dearest_hosts() {
    let one = json!({
        "pricing": {"prompt": "0.000000065", "completion": "0.00000026", "discount": 0},
        "max_completion_tokens": 65_536, "context_length": 1_000_000,
    });
    let price = Offered {
        read: 65_000,
        written: 260_000,
        call: 0,
        most: 65_536,
    };
    assert_eq!(offers(&json!([one])), Some(price));
    // The dearer host, part by part; one that doesn't say the most it
    // writes may write all it holds.
    let other = json!({
        "pricing": {"prompt": "0.00000007", "completion": "0.00000014"},
        "max_completion_tokens": null, "context_length": 131_072,
    });
    let dearer = Offered {
        read: 70_000,
        most: 131_072,
        ..price
    };
    for hosts in [json!([one, other]), json!([other, one])] {
        assert_eq!(offers(&hosts), Some(dearer));
    }
    // The dearest way a token is read or written, and what a call costs.
    let with = |part: &str, value: serde_json::Value| {
        let mut host = one.clone();
        set(&mut host, "/pricing", part, value);
        offers(&json!([host]))
    };
    for part in [
        "prompt",
        "input_cache_read",
        "input_cache_write",
        "input_cache_write_1h",
        "image",
        "audio",
        "input_audio_cache",
    ] {
        let read = Offered {
            read: 1_000_000,
            ..price
        };
        assert_eq!(with(part, json!("0.000001")), Some(read), "{part}");
    }
    for part in [
        "completion",
        "internal_reasoning",
        "image_output",
        "audio_output",
    ] {
        let written = Offered {
            written: 1_000_000,
            ..price
        };
        assert_eq!(with(part, json!("0.000001")), Some(written), "{part}");
    }
    let called = Offered {
        call: 1_500,
        ..price
    };
    assert_eq!(with("request", json!("0.0015")), Some(called));
    // A search isn't one a call may have made.
    assert_eq!(with("web_search", json!("0.014")), Some(price));
    // A long prompt's price, or another time of day's.
    let overrides = json!([
        {"min_prompt_tokens": 256_000, "prompt": "0.000001", "completion": "0.000002"},
        {"utc_start": 1, "utc_end": 2, "utc_days": [1], "input_cache_write": "0.000003"},
    ]);
    let long = Offered {
        read: 3_000_000,
        written: 2_000_000,
        ..price
    };
    assert_eq!(with("overrides", overrides), Some(long));
    // Before its discount: 0.065 is 35% off 0.1.
    let whole = Offered {
        read: 100_000,
        written: 400_000,
        ..price
    };
    assert_eq!(with("discount", json!(0.35)), Some(whole));
    // Something new that costs nothing.
    assert_eq!(with("holograms", json!("0")), Some(price));
}

/// What isn't every host's price is none: a call is never counted low for
/// want of one (#1054).
#[test]
fn a_price_that_isnt_all_there_is_none() {
    let one = json!({
        "pricing": {"prompt": "0.000001", "completion": "0.000002"},
        "max_completion_tokens": 9,
    });
    assert!(offers(&json!([one])).is_some());
    for host in [
        json!({}),
        json!({"pricing": {"prompt": "0.000001", "completion": "0.000002"}}),
        json!({"pricing": {"prompt": "0.000001"}, "context_length": 9}),
        json!({"pricing": {"completion": "0.000001"}, "context_length": 9}),
    ] {
        assert_eq!(offers(&json!([one, host])), None, "{host}");
        assert_eq!(offers(&json!([host, one])), None, "{host}");
    }
    for (part, value) in [
        ("prompt", json!("-1")),
        ("prompt", json!(null)),
        ("prompt", json!(0.000_001)),
        ("completion", json!(null)),
        ("input_cache_write", json!(null)),
        ("holograms", json!({"each": "0.000001"})),
        ("prompt", json!("free")),
        ("prompt", json!("")),
        ("completion", json!("-0.000001")),
        ("request", json!("x")),
        ("holograms", json!("0.000001")),
        ("holograms", json!("x")),
        ("discount", json!(1)),
        ("discount", json!(1.5)),
        ("discount", json!(-0.1)),
        ("discount", json!("0.1")),
        ("overrides", json!({})),
        ("overrides", json!([1])),
        ("overrides", json!([{"prompt": "-1"}])),
        ("overrides", json!([{"holograms": "1"}])),
    ] {
        let mut host = one.clone();
        set(&mut host, "/pricing", part, value.clone());
        assert_eq!(offers(&json!([host])), None, "{part} {value}");
    }
    // A price of nothing may be one it doesn't say; nor does it write
    // nothing.
    let free = json!({
        "pricing": {"prompt": "0", "completion": "0"}, "max_completion_tokens": 9,
    });
    assert_eq!(offers(&json!([one, free])), None);
    let silent = json!({
        "pricing": {"prompt": "0.000001", "completion": "0"},
        "max_completion_tokens": 0, "context_length": 7,
    });
    assert_eq!(offers(&json!([silent])).map(|price| price.most), Some(7));
    // One that searches by itself.
    for (takes, priced) in [
        (json!(["web_search_options"]), false),
        (json!(["web_search_options", "tools"]), true),
        (json!(["tools"]), true),
        (json!([]), true),
    ] {
        let mut host = one.clone();
        set(&mut host, "", "supported_parameters", takes.clone());
        assert_eq!(offers(&json!([host])).is_some(), priced, "{takes}");
    }
    assert_eq!(offers(&json!([])), None);
    assert_eq!(offers(&json!({})), None);
    for answer in ["", "{}", r#"{"data":{"endpoints":[]}}"#] {
        assert_eq!(offered(answer.as_bytes(), "qwen/a"), None);
    }
    // About another model.
    let other = json!({"data": {"id": "qwen/b", "endpoints": [one]}});
    assert_eq!(offered(other.to_string().as_bytes(), "qwen/a"), None);
}

/// What a call costs at a price listed: what it read however it read it,
/// what it wrote, and the call, rounded up (#1054).
#[test]
fn a_call_costs_what_the_price_listed_says() {
    let price = Offered {
        read: 3_000_000,
        written: 500_000,
        call: 7,
        most: 1,
    };
    let used = Used {
        input: 100,
        cache_read: 10,
        cache_write: 20,
        cache_write_long: 30,
        output: 3,
    };
    assert_eq!(price.cost(&used), 300 + 2 + 7);
    let most = Offered {
        call: u64::MAX,
        ..price
    };
    assert_eq!(most.cost(&used), u64::MAX);
}

/// What a cached token counts toward a chat run's budget is its price's share
/// of an input token's, rounded up (#1583): in full for a model the table
/// doesn't list, a free one, and one with no price for a cached token.
#[test]
fn a_cached_token_counts_at_its_prices_share() {
    for (provider, model, percent) in [
        (Provider::Anthropic, "claude-opus-5-5", 5),
        (Provider::Anthropic, "claude-opus-5-5-20261101", 5),
        (Provider::Anthropic, "claude-fable-5-2", 3),
        (Provider::Anthropic, "claude-haiku-5-5", 10),
        (Provider::OpenAi, "gpt-6.2-astra", 5),
        (Provider::OpenAi, "gpt-6-astra", 10),
        (Provider::OpenRouter, "anthropic/claude-haiku-5.5", 10),
        (Provider::OpenRouter, "openai/gpt-6.2-sol", 5),
        (Provider::OpenAi, "gpt-5.5-pro", 100),
        (Provider::OpenAi, "text-embedding-3-small", 100),
        (Provider::OpenAi, "gpt-unknown", 100),
        (Provider::Anthropic, "claude-haiku-5.5", 100),
        (Provider::OpenRouter, "claude-haiku-5-5", 100),
        (Provider::OpenRouter, "deepseek/deepseek-v4.1-flash", 100),
        (Provider::OpenRouter, "anthropic/claude-haiku-5.5:free", 100),
        (Provider::OpenRouter, "openrouter/free", 100),
    ] {
        assert_eq!(cached_share(provider, model).percent(), percent, "{model}");
    }
}

/// A cached token never costs more than what it counts for would, read anew,
/// at the short prices or the long: so a run costs no more for what it sends
/// than one that reads its whole budget anew (#1583). Where the two lengths'
/// shares differ, it's the larger that counts.
#[test]
fn a_cached_token_counts_for_no_less_than_it_costs() {
    for row in &TABLE {
        let share = u128::from(cached_share(row.provider, row.id).percent());
        for rates in std::iter::once(row.rates).chain(row.long.map(|(_, long)| long)) {
            assert!(
                u128::from(rates.cache_read) * 100 <= share * u128::from(rates.input),
                "{}",
                row.id
            );
        }
    }
    let row = |short, long| Row {
        provider: Provider::OpenAi,
        id: "made-up",
        rates: openai(100, short, 100, 0),
        long: Some((OPENAI_LONG, openai(200, long, 200, 0))),
    };
    assert_eq!(share_in(&row(10, 40)).percent(), 20);
    assert_eq!(share_in(&row(20, 20)).percent(), 20);
}
