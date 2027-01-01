//! What a model call costs, at the providers' list prices (WO-066).
//!
//! The broker counts each call's cost when it counts its tokens
//! ([`crate::usage`]), and keeps it with the call, so a later price
//! change never rewrites what was spent.
//!
//! - **`OpenAI` and Anthropic** are priced from the table below, read from
//!   each provider's pricing page on [`PRICES_OF`], at the standard tier.
//!   A call's input is priced in parts: what was read from the cache,
//!   what was written to it, and the rest. A call whose usage doesn't say
//!   how much was cached is priced at the full input price.
//! - **A model the table doesn't list** is priced at its provider's
//!   dearest listed price, and is marked so the owner can be told. A
//!   missing price never makes a call free.
//! - **`OpenRouter`** states each call's cost in its reply, and that's what
//!   is counted. With the owner's own key (BYOK), the provider's bill for
//!   it is counted too. A reply that doesn't state it is priced at the
//!   dearest price the table lists.
//! - **`OpenAI`'s regional hosts** (`eu.api.openai.com`, `us.api.openai.com`
//!   and the like, its data residency) are `OpenAI`, at 1.1x its price: its
//!   page charges that for models released from 2026-03-05, and a call to
//!   one is priced so whatever its model's date ([`at_destination`]).
//! - **A call the provider says ran at a dearer tier** than the standard
//!   one (an account that runs at a dearer tier by default) is priced at
//!   that tier ([`at_tier`]): `OpenAI`'s Fast (once named Priority) at 2x
//!   its model's price, and its Ultrafast at 6x, its price from
//!   2027-03-01 (3x before then, counted at 6x throughout). Any other
//!   dearer tier, Anthropic's Priority Tier among them, is priced at its
//!   provider's dearest listed price, `OpenAI`'s at 6x that, and marked
//!   so. Anthropic's Priority Tier draws on a capacity commitment and
//!   publishes no price of its own.
//! - **A chat run's token budget** counts a token read from the cache at its
//!   price's share of the input price here ([`cached_share`], #1583).
//! - **Embeddings** are priced at their input price; they write nothing.
//! - **Any other server** is priced at nothing: a local model, or one the
//!   table can't know. Its tokens are still counted.

use hatchling_core::CachedShare;

/// When the prices below were read, `YYYY-MM-DD`.
pub const PRICES_OF: &str = "2026-12-04";

/// A provider whose calls cost money.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// `OpenAI`'s API, `api.openai.com`, or one of its regional hosts.
    OpenAi,
    /// Anthropic's API, `api.anthropic.com`.
    Anthropic,
    /// `OpenRouter`, `openrouter.ai`, which states each call's cost.
    OpenRouter,
}

impl Provider {
    /// Its name, as the owner knows it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::OpenRouter => "OpenRouter",
        }
    }
}

/// The provider a call to `destination` (`host:port`, as the egress
/// names it) goes to, when it's one that charges.
#[must_use]
pub fn provider_of(destination: &str) -> Option<Provider> {
    let host = host_of(destination);
    if regional(host) {
        return Some(Provider::OpenAi);
    }
    [
        ("api.openai.com", Provider::OpenAi),
        ("api.anthropic.com", Provider::Anthropic),
        ("openrouter.ai", Provider::OpenRouter),
    ]
    .into_iter()
    .find(|(name, _)| host.eq_ignore_ascii_case(name))
    .map(|(_, provider)| provider)
}

/// The host `destination` (`host:port`) names, without trailing dots.
fn host_of(destination: &str) -> &str {
    let host = destination
        .rsplit_once(':')
        .map_or(destination, |(host, _)| host);
    host.trim_end_matches('.')
}

/// Whether `host` is one of `OpenAI`'s regional hosts: a name before
/// `api.openai.com` (`eu.api.openai.com`). Any name is, so a host `OpenAI`
/// adds later is priced as one rather than as free.
fn regional(host: &str) -> bool {
    hatchling_egress::policy::regional_openai(host)
}

/// What a call to `destination` that costs `micro_usd` at the list price
/// costs there: at one of `OpenAI`'s regional hosts, 1.1x, rounded up.
#[must_use]
pub fn at_destination(destination: &str, micro_usd: u64) -> u64 {
    if regional(host_of(destination)) {
        micro_usd
            .checked_mul(11)
            .map_or(u64::MAX, |tenths| tenths.div_ceil(10))
    } else {
        micro_usd
    }
}

/// What one call used, in tokens, as its server reported it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Used {
    /// All it read, the cached included.
    pub input: u64,
    /// What of that was read from the cache.
    pub cache_read: u64,
    /// What of that was written to the cache, to keep for the default
    /// time: `OpenAI`'s 30 minutes, Anthropic's 5.
    pub cache_write: u64,
    /// What of that was written to the cache to keep longer: Anthropic's
    /// hour.
    pub cache_write_long: u64,
    /// All it wrote, thinking included.
    pub output: u64,
}

/// What a call cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    /// In millionths of a dollar, rounded up.
    pub micro_usd: u64,
    /// Whether it was priced at its provider's dearest, for want of its
    /// own price.
    pub unlisted: bool,
}

/// A model's prices, in millionths of a dollar a million tokens: $1.25 is
/// `1_250_000`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rates {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    cache_write_long: u64,
    output: u64,
}

/// A listed model: its prices, and those above a prompt's length when
/// it's priced higher there.
#[derive(Debug)]
struct Row {
    provider: Provider,
    id: &'static str,
    rates: Rates,
    /// Above this many input tokens, the cached and written included,
    /// the whole call is priced at the second rates.
    long: Option<(u64, Rates)>,
}

/// Dollars and cents a million tokens, as millionths of a dollar.
const fn usd(dollars: u64, millionths: u64) -> u64 {
    dollars * 1_000_000 + millionths
}

/// `OpenAI`'s prices: a cache write in place of input, at one price
/// however long it's kept (its page states no charge for keeping one
/// for 24 hours).
const fn openai(input: u64, cache_read: u64, cache_write: u64, output: u64) -> Rates {
    Rates {
        input,
        cache_read,
        cache_write,
        cache_write_long: cache_write,
        output,
    }
}

/// Anthropic's prices: a 5-minute and an hour's cache write.
const fn anthropic(
    input: u64,
    cache_write: u64,
    cache_write_long: u64,
    cache_read: u64,
    output: u64,
) -> Rates {
    Rates {
        input,
        cache_read,
        cache_write,
        cache_write_long,
        output,
    }
}

/// `OpenAI`'s price for an embedding model: input alone, uncached.
const fn embedding(input: u64) -> Rates {
    openai(input, input, input, 0)
}

/// Where `OpenAI` prices a call as long: above 272K input tokens. Its page
/// doesn't say how the length is judged, so the whole input counts.
const OPENAI_LONG: u64 = 272_000;

/// Where Anthropic's Haiku 5.5 prices a call as long: above 100K input
/// tokens, the cached and written included.
const HAIKU_LONG: u64 = 100_000;

/// The listed models. `OpenAI`'s are from
/// `developers.openai.com/api/docs/pricing`; a model without a cache
/// write price is priced at its input price for one. A pro model has no
/// cache price, so its cached input is priced as input. Anthropic's are
/// from `platform.claude.com/docs/en/about-claude/pricing`.
const TABLE: [Row; 22] = [
    Row {
        provider: Provider::OpenAi,
        id: "text-embedding-3-small",
        rates: embedding(usd(0, 20_000)),
        long: None,
    },
    Row {
        provider: Provider::OpenAi,
        id: "text-embedding-3-large",
        rates: embedding(usd(0, 130_000)),
        long: None,
    },
    Row {
        provider: Provider::OpenAi,
        id: "text-embedding-ada-002",
        rates: embedding(usd(0, 100_000)),
        long: None,
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6.2-astra",
        rates: openai(usd(8, 0), usd(0, 400_000), usd(10, 0), usd(40, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(16, 0), usd(0, 800_000), usd(20, 0), usd(60, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6.2-sol",
        rates: openai(usd(2, 0), usd(0, 100_000), usd(2, 500_000), usd(10, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(4, 0), usd(0, 200_000), usd(5, 0), usd(15, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6-astra",
        rates: openai(usd(10, 0), usd(1, 0), usd(12, 500_000), usd(50, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(20, 0), usd(2, 0), usd(25, 0), usd(75, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6.1-sol",
        rates: openai(usd(2, 0), usd(0, 100_000), usd(2, 500_000), usd(10, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(4, 0), usd(0, 200_000), usd(5, 0), usd(15, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6.1-terra",
        rates: openai(usd(1, 0), usd(0, 50_000), usd(1, 250_000), usd(5, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(2, 0), usd(0, 100_000), usd(2, 500_000), usd(7, 500_000)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6-luna",
        rates: openai(
            usd(0, 100_000),
            usd(0, 10_000),
            usd(0, 125_000),
            usd(0, 500_000),
        ),
        long: Some((
            OPENAI_LONG,
            openai(
                usd(0, 200_000),
                usd(0, 20_000),
                usd(0, 250_000),
                usd(0, 750_000),
            ),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-6-sol",
        rates: openai(usd(2, 0), usd(0, 200_000), usd(2, 500_000), usd(10, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(4, 0), usd(0, 400_000), usd(5, 0), usd(15, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.6-sol",
        rates: openai(usd(5, 0), usd(0, 500_000), usd(6, 250_000), usd(30, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(10, 0), usd(1, 0), usd(12, 500_000), usd(45, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.6-terra",
        rates: openai(usd(2, 0), usd(0, 200_000), usd(2, 500_000), usd(12, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(4, 0), usd(0, 400_000), usd(5, 0), usd(18, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.6-luna",
        rates: openai(
            usd(0, 200_000),
            usd(0, 20_000),
            usd(0, 250_000),
            usd(1, 200_000),
        ),
        long: Some((
            OPENAI_LONG,
            openai(
                usd(0, 400_000),
                usd(0, 40_000),
                usd(0, 500_000),
                usd(1, 800_000),
            ),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.5",
        rates: openai(usd(5, 0), usd(0, 500_000), usd(5, 0), usd(30, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(10, 0), usd(1, 0), usd(10, 0), usd(45, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.5-pro",
        rates: openai(usd(30, 0), usd(30, 0), usd(30, 0), usd(180, 0)),
        long: Some((
            OPENAI_LONG,
            openai(usd(60, 0), usd(60, 0), usd(60, 0), usd(270, 0)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.4",
        rates: openai(
            usd(2, 500_000),
            usd(0, 250_000),
            usd(2, 500_000),
            usd(15, 0),
        ),
        long: Some((
            OPENAI_LONG,
            openai(usd(5, 0), usd(0, 500_000), usd(5, 0), usd(22, 500_000)),
        )),
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.4-mini",
        rates: openai(
            usd(0, 750_000),
            usd(0, 75_000),
            usd(0, 750_000),
            usd(4, 500_000),
        ),
        long: None,
    },
    Row {
        provider: Provider::OpenAi,
        id: "gpt-5.4-nano",
        rates: openai(
            usd(0, 200_000),
            usd(0, 20_000),
            usd(0, 200_000),
            usd(1, 250_000),
        ),
        long: None,
    },
    Row {
        provider: Provider::Anthropic,
        id: "claude-fable-5-2",
        rates: anthropic(
            usd(8, 0),
            usd(10, 0),
            usd(16, 0),
            usd(0, 200_000),
            usd(40, 0),
        ),
        long: None,
    },
    Row {
        provider: Provider::Anthropic,
        id: "claude-opus-5-5",
        rates: anthropic(usd(4, 0), usd(5, 0), usd(8, 0), usd(0, 200_000), usd(20, 0)),
        long: None,
    },
    Row {
        provider: Provider::Anthropic,
        id: "claude-sonnet-5-5",
        rates: anthropic(
            usd(2, 0),
            usd(2, 500_000),
            usd(4, 0),
            usd(0, 100_000),
            usd(10, 0),
        ),
        long: None,
    },
    Row {
        provider: Provider::Anthropic,
        id: "claude-haiku-5-5",
        rates: anthropic(
            usd(0, 100_000),
            usd(0, 125_000),
            usd(0, 200_000),
            usd(0, 10_000),
            usd(0, 500_000),
        ),
        long: Some((
            HAIKU_LONG,
            anthropic(
                usd(0, 500_000),
                usd(0, 625_000),
                usd(1, 0),
                usd(0, 50_000),
                usd(2, 500_000),
            ),
        )),
    },
];

/// The price of an `OpenAI` model the table doesn't list: the dearest of
/// each part the table lists, long or not (a pro model's).
const OPENAI_UNLISTED: Rates = openai(usd(60, 0), usd(60, 0), usd(60, 0), usd(270, 0));

/// The price of an Anthropic model the table doesn't list: the dearest of
/// each part on its page for a model it still serves, which takes in
/// Fable 5.1's and Fable 5's, listed there without their ids.
const ANTHROPIC_UNLISTED: Rates = anthropic(
    usd(10, 0),
    usd(12, 500_000),
    usd(20, 0),
    usd(1, 0),
    usd(50, 0),
);

/// The price of an `OpenRouter` call that doesn't state its cost: the
/// dearest of both, part by part. Each of `OpenAI`'s parts is the dearer
/// today, and a test holds that to the two prices above.
const ANY_UNLISTED: Rates = OPENAI_UNLISTED;

/// What `used` cost on `provider`'s `model`, at the table's prices.
///
/// The model is as its server named it. `OpenRouter`'s calls are priced
/// by [`stated`]; one that doesn't state its cost is priced here, at the
/// dearest the table lists.
#[must_use]
pub fn priced(provider: Provider, model: &str, used: &Used) -> Cost {
    // No row is `OpenRouter`'s, so its calls are never priced as listed.
    let Some(row) = listed(provider, model) else {
        return dearest(provider, used);
    };
    let rates = match row.long {
        Some((above, long)) if used.input > above => long,
        _ => row.rates,
    };
    Cost {
        micro_usd: charge(&rates, used),
        unlisted: false,
    }
}

/// What `used` costs on `OpenRouter` at `model`, for a call whose reply
/// never stated its cost: one cut off after it was sent (WO-066).
///
/// A `:free` model costs nothing. An `openai/` or `anthropic/` model is
/// priced as its own provider lists it, which is what `OpenRouter` charges
/// for it; an Anthropic id's dots are read as the hyphens its own API
/// names it with (`anthropic/claude-opus-5.5` is `claude-opus-5-5`). Any
/// other model, or one off the list, is priced at the dearest, marked.
#[must_use]
pub fn routed(model: &str, used: &Used) -> Cost {
    if is_free(Provider::OpenRouter, model) {
        return Cost {
            micro_usd: 0,
            unlisted: false,
        };
    }
    match model.split_once('/') {
        Some(("openai", id)) => priced(Provider::OpenAi, id, used),
        Some(("anthropic", id)) => priced(Provider::Anthropic, &id.replace('.', "-"), used),
        _ => dearest(Provider::OpenRouter, used),
    }
}

/// What `used` costs at `provider`'s dearest listed price, marked
/// unlisted: for a call whose own price isn't known.
#[must_use]
pub fn dearest(provider: Provider, used: &Used) -> Cost {
    Cost {
        micro_usd: charge(&unlisted(provider), used),
        unlisted: true,
    }
}

/// `provider`'s price for a model the table doesn't list.
const fn unlisted(provider: Provider) -> Rates {
    match provider {
        Provider::OpenAi => OPENAI_UNLISTED,
        Provider::Anthropic => ANTHROPIC_UNLISTED,
        Provider::OpenRouter => ANY_UNLISTED,
    }
}

/// The most a million tokens may cost on a model, in millionths of a
/// dollar: what one run could cost, before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerMillion {
    /// Read: the dearest way a token is read, as input, from the cache,
    /// or written to it.
    pub read: u64,
    /// Written.
    pub written: u64,
    /// Whether it's the provider's dearest, for want of the model's own
    /// price.
    pub unlisted: bool,
}

/// What a million tokens may cost on `provider`'s `model`, in a call that
/// reads at most `input` tokens.
///
/// It's at the model's long price when it has one and `input` passes
/// where it starts. A model the table doesn't list is at its provider's
/// dearest, marked unlisted.
#[must_use]
pub fn per_million(provider: Provider, model: &str, input: u64) -> PerMillion {
    let (rates, unlisted) = listed(provider, model).map_or_else(
        || (unlisted(provider), true),
        |row| {
            let rates = match row.long {
                Some((above, long)) if input > above => long,
                _ => row.rates,
            };
            (rates, false)
        },
    );
    PerMillion {
        read: rates
            .input
            .max(rates.cache_read)
            .max(rates.cache_write)
            .max(rates.cache_write_long),
        written: rates.output,
        unlisted,
    }
}

/// What `OpenAI`'s Fast tier costs, as a multiple of its standard
/// price: 2x, on its pricing page as of 2026-12-05. It was named
/// Priority before, and a reply is read as either.
const FAST: u64 = 2;

/// What `OpenAI`'s Ultrafast tier costs, as a multiple of its standard
/// price: 3x through 2027-02-28 and 6x from 2027-03-01, on its pricing
/// page as of 2026-12-05. Counted at 6x throughout, so a count kept now
/// isn't below the bill once the price rises.
const ULTRAFAST: u64 = 6;

/// What `used` costs on `provider`'s `model`, as its server named it, for
/// a reply that says it ran at `tier`, dearer than the standard one.
///
/// `OpenAI`'s `fast` or `priority` is [`FAST`] times its model's price,
/// and its `ultrafast` [`ULTRAFAST`] times, each from the dearest for a
/// model the table doesn't list. Any other tier is one this table doesn't
/// know the price of: `OpenAI`'s is [`ULTRAFAST`] times its dearest, the
/// most any of its tiers is known to cost, and any other provider's its
/// dearest, marked unlisted. Anthropic's Priority Tier is billed against
/// a capacity commitment and states no price, and none of its tiers is
/// known to cost more than its dearest.
#[must_use]
pub fn at_tier(provider: Provider, model: &str, tier: &str, used: &Used) -> Cost {
    let times = |cost: Cost, multiple: u64| Cost {
        micro_usd: cost.micro_usd.saturating_mul(multiple),
        ..cost
    };
    match (provider, tier) {
        (Provider::OpenAi, "fast" | "priority") => times(priced(provider, model, used), FAST),
        (Provider::OpenAi, "ultrafast") => times(priced(provider, model, used), ULTRAFAST),
        (Provider::OpenAi, _) => times(dearest(provider, used), ULTRAFAST),
        (Provider::Anthropic | Provider::OpenRouter, _) => dearest(provider, used),
    }
}

/// What a token read from the cache costs on `provider`'s `model`, as a share
/// of what one read anew does: what it counts toward a chat run's token budget
/// (#1583).
///
/// The model is read as [`routed`] reads `OpenRouter`'s. In full for one the
/// table doesn't list, and for one that has no price for a cached token, whose
/// row has its input price there.
#[must_use]
pub fn cached_share(provider: Provider, model: &str) -> CachedShare {
    row_of(provider, model).map_or(CachedShare::FULL, share_in)
}

/// [`cached_share`], of `row`: the larger of its two when a long prompt has
/// prices of its own.
fn share_in(row: &Row) -> CachedShare {
    let share = |rates: &Rates| CachedShare::of_prices(rates.cache_read, rates.input);
    let short = share(&row.rates);
    row.long
        .as_ref()
        .map_or(short, |(_, long)| short.max(share(long)))
}

/// The most a listed model writes in one answer, in tokens (WO-066).
///
/// Each model the table lists that writes says 128K on its provider's
/// model pages (as of [`PRICES_OF`]), read here as 131,072, the larger of
/// 128,000 and 128 × 1,024. Anthropic's larger most is for its batches,
/// which nothing here sends.
pub const LISTED_MOST: u64 = 131_072;

/// The most `provider`'s `model`, as its server names it, writes in one
/// answer, when the table knows it.
///
/// It's [`LISTED_MOST`] for a model the table lists, `OpenRouter`'s
/// `openai/` and `anthropic/` ids read as [`routed`] reads them; `None`
/// for any other.
#[must_use]
pub fn most_written(provider: Provider, model: &str) -> Option<u64> {
    row_of(provider, model).map(|_| LISTED_MOST)
}

/// The row that prices `provider`'s `model`, `OpenRouter`'s `openai/` and
/// `anthropic/` ids read as [`routed`] reads them.
fn row_of(provider: Provider, model: &str) -> Option<&'static Row> {
    match (provider, model.split_once('/')) {
        (Provider::OpenRouter, Some(("openai", id))) => listed(Provider::OpenAi, id),
        (Provider::OpenRouter, Some(("anthropic", id))) => {
            listed(Provider::Anthropic, &id.replace('.', "-"))
        }
        (Provider::OpenRouter, _) => None,
        _ => listed(provider, model),
    }
}

/// Whether `provider`'s `model` costs nothing: `OpenRouter`'s `:free`, and
/// `openrouter/free`, which picks one of those.
#[must_use]
pub fn is_free(provider: Provider, model: &str) -> bool {
    provider == Provider::OpenRouter && (model.ends_with(":free") || model == "openrouter/free")
}

/// `provider`'s row for `model`: by its id, or its id and a date, as a
/// provider names a model's snapshot (`gpt-6.2-astra-2026-10-01`,
/// `claude-opus-5-5-20261101`).
fn listed(provider: Provider, model: &str) -> Option<&'static Row> {
    let undated = [11, 9].into_iter().find_map(|len| {
        let at = model.len().checked_sub(len)?;
        let (id, date) = (model.get(..at)?, model.get(at..)?);
        is_snapshot_date(date).then_some(id)
    });
    TABLE.iter().find(|row| {
        row.provider == provider && (row.id == model || undated.is_some_and(|id| row.id == id))
    })
}

/// Whether `date` is `-YYYY-MM-DD` or `-YYYYMMDD`.
fn is_snapshot_date(date: &str) -> bool {
    let Some(date) = date.strip_prefix('-') else {
        return false;
    };
    match date.len() {
        10 => date.char_indices().all(|(at, c)| {
            if at == 4 || at == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        }),
        8 => date.chars().all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// What `used` costs at `rates`, in millionths of a dollar, rounded up.
fn charge(rates: &Rates, used: &Used) -> u64 {
    let uncached = used
        .input
        .saturating_sub(used.cache_read)
        .saturating_sub(used.cache_write)
        .saturating_sub(used.cache_write_long);
    let parts = [
        (uncached, rates.input),
        (used.cache_read, rates.cache_read),
        (used.cache_write, rates.cache_write),
        (used.cache_write_long, rates.cache_write_long),
        (used.output, rates.output),
    ];
    let millionths = parts
        .into_iter()
        .map(|(tokens, rate)| u128::from(tokens) * u128::from(rate))
        .fold(0_u128, u128::saturating_add);
    u64::try_from(millionths.div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// What an `OpenRouter` reply's `usage` says the call cost.
///
/// In millionths of a dollar, rounded up: its `cost`, and with the
/// owner's own key (`is_byok`), the provider's
/// `cost_details.upstream_inference_cost` as well. `None` when it doesn't
/// say, or says what isn't a cost.
#[must_use]
pub fn stated(usage: &serde_json::Value) -> Option<u64> {
    let upstream = usage
        .get("cost_details")
        .and_then(|details| details.get("upstream_inference_cost"));
    charged(usage.get("cost"), usage.get("is_byok"), upstream)
}

/// What `OpenRouter` says of a call when it's asked later (#1054).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Told {
    /// What it cost, in millionths of a dollar.
    pub micro_usd: u64,
    /// The tokens it wrote, as it was billed for them, when it says.
    pub wrote: Option<u64>,
}

/// What `OpenRouter`, asked later about the call it made as `id`, says of
/// it: `answer` is its record of it (#1054).
///
/// Its cost as [`stated`], from its `total_cost` and
/// `upstream_inference_cost`. `None` when it doesn't say that, or is about
/// another call.
#[must_use]
pub fn stated_later(answer: &[u8], id: &str) -> Option<Told> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let call = answer.get("data")?;
    if call.get("id")?.as_str()? != id {
        return None;
    }
    let micro_usd = charged(
        call.get("total_cost"),
        call.get("is_byok"),
        call.get("upstream_inference_cost"),
    )?;
    let wrote = call
        .get("native_tokens_completion")
        .and_then(serde_json::Value::as_u64);
    Some(Told { micro_usd, wrote })
}

/// `OpenRouter`'s `cost` for a call, and, when it ran on the owner's own
/// key (`byok`), the provider's `upstream` charge as well.
fn charged(
    cost: Option<&serde_json::Value>,
    byok: Option<&serde_json::Value>,
    upstream: Option<&serde_json::Value>,
) -> Option<u64> {
    let cost = micro_usd_of(cost?)?;
    match byok {
        None | Some(serde_json::Value::Bool(false)) => Some(cost),
        Some(serde_json::Value::Bool(true)) => Some(cost.saturating_add(micro_usd_of(upstream?)?)),
        Some(_) => None,
    }
}

/// The most a model costs on `OpenRouter`, whoever it sends the call on to,
/// as it lists them (#1054).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Offered {
    /// Read, the dearest way a token is, in millionths of a dollar a
    /// million tokens.
    pub read: u64,
    /// Written, likewise.
    pub written: u64,
    /// Each call, whatever it uses, in millionths of a dollar.
    pub call: u64,
    /// The most it writes in one answer, in tokens.
    pub most: u64,
}

impl Offered {
    /// What `used` costs, in millionths of a dollar, rounded up.
    #[must_use]
    pub fn cost(&self, used: &Used) -> u64 {
        let rates = Rates {
            input: self.read,
            cache_read: self.read,
            cache_write: self.read,
            cache_write_long: self.read,
            output: self.written,
        };
        charge(&rates, used).saturating_add(self.call)
    }

    /// The dearer of the two, part by part.
    fn or_dearer(self, other: Self) -> Self {
        Self {
            read: self.read.max(other.read),
            written: self.written.max(other.written),
            call: self.call.max(other.call),
            most: self.most.max(other.most),
        }
    }

    /// Takes in the prices `listed` names: a token's in dollars, as decimal
    /// text, with `discount` millionths taken off. `None` when one isn't
    /// that, or isn't for anything known here.
    fn take(
        &mut self,
        listed: &serde_json::Map<String, serde_json::Value>,
        discount: u64,
    ) -> Option<()> {
        for (part, price) in listed {
            // When a price applies, what's off it, or others: not a price.
            if ["discount", "overrides", "min_prompt_tokens"].contains(&part.as_str())
                || part.starts_with("utc_")
            {
                continue;
            }
            let price = price.as_str()?;
            // Before its discount, which may end.
            let whole = |places| {
                let price = u128::from(scaled(price, places)?).checked_mul(1_000_000)?;
                let left = 1_000_000_u64
                    .checked_sub(discount)
                    .filter(|left| *left > 0)?;
                u64::try_from(price.div_ceil(u128::from(left))).ok()
            };
            // A token's price, in millionths of a dollar a million.
            match part.as_str() {
                "prompt"
                | "input_cache_read"
                | "input_cache_write"
                | "input_cache_write_1h"
                | "image"
                | "audio"
                | "input_audio_cache" => {
                    self.read = self.read.max(whole(12)?);
                }
                "completion" | "internal_reasoning" | "image_output" | "audio_output" => {
                    self.written = self.written.max(whole(12)?);
                }
                "request" => self.call = self.call.max(whole(6)?),
                // No call may ask for a search: see [`host_price`].
                "web_search" => {}
                _ if whole(12)? == 0 => {}
                _ => return None,
            }
        }
        Some(())
    }
}

/// The most `model` costs, as `OpenRouter`'s `answer` about who offers it
/// says (#1054).
///
/// It's the dearest of each part there, of every host, tier, time of day
/// and length of prompt, before any discount: it isn't known which a call
/// will be sent on to. `None` when one host doesn't say, says what isn't a
/// price, or nothing, which may be one it doesn't say, or charges for
/// something not known here: what a call costs is never guessed low.
#[must_use]
pub fn offered(answer: &[u8], model: &str) -> Option<Offered> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let answer = answer.get("data")?;
    if answer.get("id")?.as_str()? != model {
        return None;
    }
    answer
        .get("endpoints")?
        .as_array()?
        .iter()
        .map(host_price)
        .reduce(|all, next| Some(all?.or_dearer(next?)))
        .flatten()
}

/// What the one host `host` of a model asks for it.
///
/// Not one that takes a search's options and no tools: its model searches
/// by itself, as often as it likes, at a price for each.
fn host_price(host: &serde_json::Value) -> Option<Offered> {
    let takes = |option: &str| {
        let options = host.get("supported_parameters");
        let options = options.and_then(serde_json::Value::as_array);
        options.is_some_and(|options| options.iter().any(|takes| takes == option))
    };
    if takes("web_search_options") && !takes("tools") {
        return None;
    }
    let listed = host.get("pricing")?.as_object()?;
    let _ = (listed.get("prompt")?, listed.get("completion")?);
    let discount = match listed.get("discount") {
        None => 0,
        Some(off) => micro_usd_of(off)?,
    };
    // The most it writes, or all it holds when it doesn't say.
    let most = ["max_completion_tokens", "context_length"]
        .into_iter()
        .find_map(|most| host.get(most)?.as_u64().filter(|most| *most > 0))?;
    let mut price = Offered {
        read: 0,
        written: 0,
        call: 0,
        most,
    };
    price.take(listed, discount)?;
    if let Some(others) = listed.get("overrides") {
        for other in others.as_array()? {
            price.take(other.as_object()?, discount)?;
        }
    }
    (price.read > 0 || price.written > 0).then_some(price)
}

/// A number of dollars, as millionths of one, rounded up. `None` for what
/// isn't a number, or is below nothing.
fn micro_usd_of(value: &serde_json::Value) -> Option<u64> {
    let serde_json::Value::Number(number) = value else {
        return None;
    };
    scaled(&number.to_string(), 6)
}

/// The number `text` writes, times ten to the `places`, rounded up; read
/// from its decimal digits, so no float rounds it. `None` for what isn't a
/// number, or is below nothing.
fn scaled(text: &str, places: i64) -> Option<u64> {
    if text.starts_with('-') {
        return None;
    }
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty()
        || !whole
            .chars()
            .chain(fraction.chars())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some(0);
    }
    // The value is `digits` × 10^scale.
    let scale = exponent
        .checked_add(places)?
        .checked_sub(i64::try_from(fraction.len()).ok()?)?;
    let Ok(significand) = digits.parse::<u128>() else {
        // Past 38 digits: far more than any cost.
        return Some(u64::MAX);
    };
    let value = if scale >= 0 {
        u32::try_from(scale)
            .ok()
            .and_then(|scale| 10_u128.checked_pow(scale))
            .and_then(|power| significand.checked_mul(power))
            .unwrap_or(u128::MAX)
    } else {
        u32::try_from(scale.unsigned_abs())
            .ok()
            .and_then(|scale| 10_u128.checked_pow(scale))
            .map_or(1, |power| significand.div_ceil(power))
    };
    Some(u64::try_from(value).unwrap_or(u64::MAX))
}

#[cfg(test)]
#[path = "prices_tests.rs"]
mod tests;
