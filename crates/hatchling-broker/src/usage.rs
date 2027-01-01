//! Model usage, counted by the broker.
//!
//! Every model call a cell makes goes out through the broker's egress,
//! and its answer comes back the same way. For each model request the
//! server answered with success (a `POST` to [`COUNTED_ENDPOINTS`]), the
//! broker reads the token counts the server reported in its reply, and
//! adds a line to the day's file in the usage directory
//! (`<schedule store>.usage`): when, which model, the tokens it read and
//! the tokens it wrote, how many of those read came from or went to the
//! model's cache, and, for a provider that charges, what the call cost
//! ([`crate::prices`]). Never the request, the reply, or which cell asked.
//!
//! - **A cost is worked out once,** when the call is counted, at the
//!   prices this build has, and kept with it: a later price never
//!   changes what was spent. A paid call whose reply says nothing of its
//!   usage is priced from what was sent and what came back, at a token
//!   for every three bytes, or the most its provider held it to writing
//!   when that's more ([`Sent::held_to`]). Anthropic's cache writes that don't say how
//!   long they're kept are priced as kept for the hour, the dearer.
//!   A call to one of `OpenAI`'s regional hosts costs 1.1x. One whose
//!   reply says it ran at a dearer tier than the standard one is priced
//!   at that tier ([`prices::at_tier`]): `OpenAI`'s Fast at 2x and its
//!   Ultrafast at 6x, and a tier whose price isn't known at its
//!   provider's dearest listed price, marked so.
//! - **Embeddings** are counted as what they read; they write nothing,
//!   whatever their reply's size.
//! - **A paid call cut off after it was sent** (its run stopped, no
//!   answer came in time, its answer broke off or ran past its bound) is
//!   billed all the same, so it's counted ([`count_cut`]): as what it
//!   sent, at a token for every three bytes, and the events its stream
//!   had got to, about a token each, at its model's price, and marked
//!   cut (an `OpenRouter` model the table doesn't have, at the most
//!   `OpenRouter` lists for it, [`crate::offered_prices`], and a token for
//!   each byte). It's an estimate, above the bill or below it: its input is
//!   priced whole, cache and all, and what its model thought without
//!   saying, and wrote after the last count, aren't seen. A call never
//!   sent whole counts nothing. One cut off on a server that doesn't
//!   charge is counted too, in tokens alone, so the token limits hold it.
//! - **A harness run's calls** (Claude Code's, Codex's) go to their vendor
//!   through its relay ([`crate::harness_relay`]), not the egress. The
//!   relay asks its [`Meter`] before each counted call goes, and counts
//!   it once its answer has ended ([`relayed`]): from the answer, as a
//!   reply here is, or, cut off, from what it sent. An answer too large
//!   to keep is counted from what it sent and its events.
//!
//! - **The counts are the server's.** The agent never sees a reply
//!   before the broker has read it, so it can't change what's counted.
//!   A reply that reports no usage is counted as a call, as unreported,
//!   unless it streamed or its provider held it to a most.
//! - **A streamed reply** is read as the reply it makes put back together
//!   (WO-064), its usage from its last event. One that leaves a count
//!   out is counted from what was sent instead: its request's bytes, at
//!   a token for every three, and its events, about a token each. So
//!   leaving usage out of a stream doesn't step around a limit.
//! - **One file per day,** `YYYY-MM-DD.jsonl` by UTC, written a line at
//!   a time. When a day's first line is written, files older than
//!   [`KEEP_DAYS`] are removed.
//! - **Reported by this machine's days:** the last [`REPORT_DAYS`], today
//!   first, as the owner's app shows them.
//!
//! ## Limits
//!
//! The owner may set the most tokens in a day and in a month, and the
//! most paid model calls may cost in each, on this machine's clock
//! ([`LIMITS_FILE`], beside the days). Before the broker forwards a model
//! call, it checks them ([`reached`]): once a token limit is reached,
//! every model call is refused until the day or the month turns, or the
//! owner raises it; once a spend limit is, every call to a provider that
//! charges. A spend limit of nothing allows no paid call. A call is
//! checked before it goes, and its tokens are known only from its answer,
//! so the call that crosses a limit finishes; the next one is refused.
//! Calls in flight together are held to the limits about as calls one
//! after another are ([`admit`]): each call let go is counted at its
//! estimate (what it sends, and the most it may write) until it ends, and
//! a call isn't let go while what's counted and those estimates reach a
//! limit ([`Held::InFlight`]).
//! Calls not streamed whose server reports no usage count nothing toward a
//! token limit, but those whose provider held them to a most; a paid one
//! is priced all the same.
//!
//! Limits that are there and can't be read, or a day's count that can't
//! be, hold back every call they'd govern ([`Held::Unreadable`]): a limit
//! is never taken as none because it couldn't be read (#1022). No file is
//! no limit, and a day with no file has no calls yet.
//!
//! A call whose count can't be written (a full disk, a filesystem gone
//! read-only) is kept in memory and written before any later call is.
//! While one waits and any limit is set, every model call is held back
//! ([`Held::Unwritten`]), a call no limit governs too, so few pile up, and
//! each check tries to write it again: a limit is never passed by calls
//! nobody could count. A line a write left torn is finished when it's the
//! start of the same call's, and ended otherwise, so the next is read
//! whole.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{DirBuilder, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, FileExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use hatchling_core::InputTokens;
use hatchling_core::conversation::BYTES_PER_TOKEN;
use hatchling_core::ui::operator::EgressVerdict;
use hatchling_core::ui::{UsageDay, UsageLimits, UsageModel, UsageReport, UsageSpent};
use hatchling_egress::{EgressRequest, EgressResponse};
use hatchling_scheduler::{Timestamp, day_and_month_start, recent_dates};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::prices::{self, Cost, Offered, Provider, Told, Used};

/// The endpoints a model writes at, as the end of their path: chat
/// completions, `OpenAI`'s responses, Anthropic's messages. A call to one
/// is a model call ([`is_model_call`]).
pub const MODEL_CALL_ENDPOINTS: [&str; 3] = ["/chat/completions", "/responses", "/messages"];

/// The endpoints whose replies carry usage, as the end of their path: the
/// [`MODEL_CALL_ENDPOINTS`], and embeddings (WO-066). A call to one is
/// counted, and held to the owner's limits ([`is_counted`]).
pub const COUNTED_ENDPOINTS: [&str; 4] = [
    "/chat/completions",
    "/responses",
    "/messages",
    "/embeddings",
];

/// How many days of usage are kept.
pub const KEEP_DAYS: usize = 40;

/// How many days a report covers, today included.
pub const REPORT_DAYS: usize = 7;

/// The most of a model's name kept, in characters: the server chose it.
pub const MAX_MODEL_CHARS: usize = 100;

/// The largest day's file read: past it, that day isn't reported.
const MAX_FILE_BYTES: u64 = 64 << 20;

/// What a reply that names no model is counted under.
const UNNAMED: &str = "unnamed model";

/// Serializes the broker's writers: its sessions are threads of one
/// process.
static WRITES: Mutex<()> = Mutex::new(());

/// Whether the limits not reading has been logged since they last read:
/// a broken file is met on every call, and logged once.
static LIMITS_UNREAD: AtomicBool = AtomicBool::new(false);

/// Whether a day's count not reading has been logged since the counts
/// last read.
static COUNT_UNREAD: AtomicBool = AtomicBool::new(false);

/// The calls whose line couldn't be added to their day's file, by usage
/// directory, oldest first. Each is written before any later call is
/// ([`append`]).
static UNWRITTEN: Mutex<BTreeMap<PathBuf, VecDeque<Line>>> = Mutex::new(BTreeMap::new());

/// The most calls kept waiting to be written in one usage directory.
/// Past it, the oldest is let go. While one waits and any limit is set,
/// every model call is held back, so only calls already in flight join
/// it; the most is reached only with no limit set.
const MAX_UNWRITTEN: usize = 1024;

/// Whether a count not writing has been logged since one last wrote.
static COUNT_UNWRITTEN: AtomicBool = AtomicBool::new(false);

/// Logs, once until it reads again, that `what` can't be read, and why.
fn log_unread(once: &AtomicBool, what: &str, why: &dyn std::fmt::Display) {
    if !once.swap(true, Ordering::Relaxed) {
        tracing::error!(why = %why, "{what} can't be read: the model calls it governs are held back until it can");
    }
}

/// Whether `path`, not found when opened, is nothing at all, and not a
/// link to nothing, which is there and can't be read.
fn is_missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

/// One model call, as kept: a line of its day's file.
///
/// A harness run's relay counts one where it serves, in the egress
/// authority, and the broker keeps it ([`Meter::keep`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// When it was answered, Unix seconds.
    at: i64,
    /// The model, as its server named it.
    model: String,
    /// Tokens read, if the server said.
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    input: Option<u64>,
    /// Tokens written, if the server said.
    #[serde(rename = "out", default, skip_serializing_if = "Option::is_none")]
    output: Option<u64>,
    /// Of the tokens read, those read from the cache, when the server
    /// said some were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_read: Option<u64>,
    /// Of the tokens read, those written to the cache for its default
    /// time, when the server said some were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write: Option<u64>,
    /// Of the tokens read, those written to the cache for longer
    /// (Anthropic's hour), when the server said some were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_write_long: Option<u64>,
    /// What it cost, in millionths of a dollar, when it went to a
    /// provider that charges ([`crate::prices`]): worked out when it was
    /// counted, so a later price never changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<u64>,
    /// Whether it was priced at the dearest listed price for want of its
    /// own: a model not on the list, or an `OpenRouter` reply that didn't
    /// say its cost.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unlisted: bool,
    /// Whether it was sent whole and cut off before its answer came
    /// whole, and so counted from what it sent and what came ([`count_cut`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cut: bool,
    /// Of the tokens read, those a run's budget counts as read from the cache
    /// ([`InputTokens::cached`]): the session's alone, never kept.
    #[serde(skip)]
    cached: u64,
}

/// Counts `request`'s answer `response` in the usage directory `dir`.
///
/// Only a counted call ([`is_counted`]) answered with success counts, at
/// `at` (Unix seconds), and nothing is kept when `dir` is empty. A count
/// that can't be written waits to be, and the answer goes on to the cell
/// all the same. The tokens the call read and wrote, as its server reported
/// them, when it was a model call answered with success: an embedding is
/// the owner's usage, not a turn of the session's conversation.
#[allow(
    clippy::must_use_candidate,
    reason = "it is called to count, and what it returns may not be wanted"
)]
pub fn count(
    dir: &Path,
    request: &EgressRequest,
    response: &EgressResponse,
    at: i64,
) -> Option<(Option<u64>, Option<u64>)> {
    count_asking(dir, request, response, at, &|_| None)
        .map(|(read, wrote)| (read.map(|read| read.all), wrote))
}

/// As [`count`], asking `ask` what an `OpenRouter` call cost, by the id in
/// its answer's headers, when its reply doesn't say (#1054).
///
/// `ask` gives `None` when it can't be known, and the call is then counted
/// as [`count`] counts it. With what the call read comes what of it was read
/// from the cache (#1583).
pub fn count_asking(
    dir: &Path,
    request: &EgressRequest,
    response: &EgressResponse,
    at: i64,
    ask: &dyn Fn(&str) -> Option<Told>,
) -> Option<(Option<InputTokens>, Option<u64>)> {
    if !(200..=299).contains(&response.status) {
        return None;
    }
    let sent = Sent::of(
        &request.destination,
        &request.method,
        &request.path,
        &request.body,
    )?;
    let id = response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(hatchling_egress::GENERATION_ID))
        .map(|(_, id)| id.as_str());
    let mut call = read_reply(
        &Asked {
            method: &request.method,
            path: &request.path,
            bytes: request.body.len(),
            provider: prices::provider_of(&request.destination),
            model: sent.model.as_deref(),
            most: sent.held_to(),
            later: &|| id.and_then(ask).map(|told| told.micro_usd),
        },
        &response.body,
        at,
    )?;
    call.cost = call
        .cost
        .map(|cost| prices::at_destination(&request.destination, cost));
    if !dir.as_os_str().is_empty() {
        if let Err(error) = append(dir, &call) {
            tracing::warn!(error = %error, "a model call's usage couldn't be written yet: it waits to be");
        }
    }
    let read = call.input.map(|all| InputTokens {
        all,
        cached: call.cached,
    });
    is_model_call(&request.method, &request.path).then_some((read, call.output))
}

/// Counts `request`, sent whole and cut off, in the usage directory `dir`
/// at `at` (Unix seconds).
///
/// Its answer never came whole: its run ended, no answer came in time,
/// or the answer broke off or ran past its bound (WO-066). The provider
/// bills it all the same.
///
/// Only a counted call ([`is_counted`]) is counted, to any server: as
/// what it sent, at a token for every three bytes, and as writing the
/// `events` its stream had got to, about a token each (an embedding
/// writes nothing). One to a provider that charges is priced at the model
/// it asked for (`OpenRouter`'s as [`prices::routed`] says), and counted
/// at the most it may have been billed for writing, when that's more
/// ([`Sent::billed_most`]), unless it streamed and was dropped because its
/// run ended (`run_ended`): see [`cut_call`]. One to any other server is
/// counted in tokens alone, so a call cut short on a model on this machine
/// is held to the token limits too. Nothing is kept when `dir` is empty.
/// The tokens it's counted as reading and writing, when it was a model
/// call counted, as [`count`] gives them.
///
/// `ask` is asked what an `OpenRouter` call cost, unless its run ended or
/// its model is free: what it's told is counted, the tokens written too, in
/// place of the most it may have been (#1054). `None` is an ask that can't
/// be answered. `price` is the most its model costs there, when that's
/// known ([`crate::offered_prices`]).
pub fn count_cut(
    dir: &Path,
    request: &EgressRequest,
    events: u64,
    at: i64,
    run_ended: bool,
    ask: &dyn Fn() -> Option<Told>,
    price: Option<Offered>,
) -> Option<(u64, u64)> {
    let sent = Sent::of(
        &request.destination,
        &request.method,
        &request.path,
        &request.body,
    )?
    .priced_at(price);
    let mut call = cut_call(&sent, events, at, run_ended);
    let asked = !run_ended
        && prices::provider_of(&sent.destination) == Some(Provider::OpenRouter)
        && !prices::is_free(Provider::OpenRouter, &call.model);
    if let Some(told) = asked.then(ask).flatten() {
        call.cost = Some(told.micro_usd);
        call.unlisted = false;
        if let Some(wrote) = told.wrote {
            call.output = Some(wrote.max(events));
        }
    }
    if !dir.as_os_str().is_empty() {
        if let Err(error) = append(dir, &call) {
            tracing::warn!(error = %error, "a model call cut off couldn't be written yet: it waits to be");
        }
    }
    is_model_call(&request.method, &request.path)
        .then(|| Some((call.input?, call.output?)))
        .flatten()
}

/// The call `sent`, cut off after it was sent whole with its stream at
/// `events`, is counted as at `at`, priced when its provider charges.
///
/// A paid one is counted at the most it may have been billed for writing
/// when that's more than its events ([`Sent::billed_most`]): an answer
/// that doesn't stream is written whole before it's sent, and no provider
/// says it stops billing a stream its client left. The one exception is a
/// stream dropped because its run ended (`run_ended`): the owner's Stop,
/// a limit or its clock, which neither the agent nor its request chooses
/// and which ends the run's calls with it, so it's counted at its events.
/// A stream that went quiet past the broker's wait, broke off or ran past
/// its bound may have been cut by what it asked for, such as a model left
/// to think unseen, so it's counted at that most.
fn cut_call(sent: &Sent, events: u64, at: i64, run_ended: bool) -> Call {
    let output = if sent.streamed && run_ended {
        events
    } else {
        events.max(sent.billed_most().unwrap_or(0))
    };
    Call {
        cut: true,
        ..estimated_call(sent, output, at)
    }
}

/// Whether `path` asks for embeddings, which write nothing.
fn is_embedding(path: &str) -> bool {
    hatchling_egress::policy::endpoint_path(path).ends_with("/embeddings")
}

/// The call `sent` is counted as at `at` when its answer can't be read:
/// what it sent, at a token for every three bytes, and `output` tokens
/// written (an embedding writes nothing), priced at the model it asked
/// for when its provider charges.
fn estimated_call(sent: &Sent, output: u64, at: i64) -> Call {
    let used = Used {
        input: estimated(sent.bytes),
        output: if is_embedding(&sent.path) { 0 } else { output },
        ..Used::default()
    };
    // The model it asked for, which is the one billed: no reply named one.
    let mut call = Call {
        at,
        model: sent.model.clone().unwrap_or_else(|| String::from(UNNAMED)),
        input: Some(used.input),
        output: Some(used.output),
        ..Call::default()
    };
    if let Some(provider) = prices::provider_of(&sent.destination) {
        // At the dearest price, an estimate of its tokens that's short is
        // made up for. At its model's own it isn't, so what it sent is
        // priced at a token for each byte, which it can't pass.
        let sends = u64::try_from(sent.bytes).unwrap_or(u64::MAX);
        let cost = sent.price.map_or_else(
            || price(provider, &call.model, &used),
            |price| Cost {
                micro_usd: price.cost(&Used {
                    input: sends,
                    ..used
                }),
                unlisted: false,
            },
        );
        call.cost = Some(prices::at_destination(&sent.destination, cost.micro_usd));
        call.unlisted = cost.unlisted;
    }
    call
}

/// The most a paid call may say it writes, in tokens: past any model's
/// most, so one that says more is refused rather than counted at it
/// (WO-066).
pub const MOST_WRITTEN: u64 = 1 << 20;

/// A counted request as it was sent.
///
/// It's where to, how, its body's size in bytes, the model it asked for,
/// whether its answer streams, the most it said it may write, whether it
/// asked for its answer later, and the most its model costs, when
/// `OpenRouter` was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    destination: String,
    method: String,
    path: String,
    bytes: usize,
    model: Option<String>,
    streamed: bool,
    most: Option<u64>,
    misbound: bool,
    deferred: bool,
    price: Option<Offered>,
}

/// The fields of a request's body that are read: the model it asks for,
/// whether its answer streams, and the most it may write, as each API
/// names it. One that doesn't read as its kind is as if it weren't there.
#[derive(Deserialize)]
struct Asking {
    model: Option<Value>,
    stream: Option<Value>,
    max_tokens: Option<Value>,
    max_completion_tokens: Option<Value>,
    max_output_tokens: Option<Value>,
    background: Option<Value>,
}

impl Sent {
    /// The most the call may have been billed for writing when its usage
    /// can't be read, to a provider that charges: the most it said it may
    /// write, at most [`MOST_WRITTEN`]; or, when it didn't say, the most
    /// its model writes ([`prices::most_written`], or as `OpenRouter` lists
    /// it, [`Offered::most`]), or [`MOST_WRITTEN`] for a model neither
    /// lists. No provider says it stops
    /// billing a call its client left, so one cut short may have been
    /// billed to its end, thinking it never streamed included (WO-066).
    /// `None` for a model that costs nothing ([`prices::is_free`]), and to
    /// any other server: neither bills anything, so what its stream got to
    /// is what it's counted as writing.
    fn billed_most(&self) -> Option<u64> {
        let provider = prices::provider_of(&self.destination)?;
        let model = self.model.as_deref().unwrap_or(UNNAMED);
        if prices::is_free(provider, model) {
            return None;
        }
        let says =
            || prices::most_written(provider, model).or_else(|| self.price.map(|price| price.most));
        let most = self.most.or_else(says).unwrap_or(MOST_WRITTEN);
        Some(most.min(MOST_WRITTEN))
    }

    /// The most the call said it may write, at most [`MOST_WRITTEN`], when
    /// it went to a provider that charges and answers it itself, and so
    /// holds it to that: `OpenAI` or Anthropic. `OpenRouter` sends a call on
    /// to others, which may read it another way. `None` when it said none,
    /// or one that doesn't read, and for an embedding.
    fn held_to(&self) -> Option<u64> {
        let provider = prices::provider_of(&self.destination)?;
        if provider == Provider::OpenRouter || self.misbound || is_embedding(&self.path) {
            return None;
        }
        self.most.map(|most| most.min(MOST_WRITTEN))
    }

    /// A request to `destination`, `method` `path`, sent with `body`;
    /// `None` when it isn't counted ([`is_counted`]).
    #[must_use]
    pub fn of(destination: &str, method: &str, path: &str, body: &[u8]) -> Option<Self> {
        if !is_counted(method, path) {
            return None;
        }
        let parsed = serde_json::from_slice::<Asking>(body).ok();
        let asking = parsed.as_ref();
        // A name its reading would change is none: it would be priced,
        // or taken for free, as a model it doesn't name.
        let model = asking
            .and_then(|asking| asking.model.as_ref()?.as_str())
            .filter(|model| !model.is_empty() && named(model) == *model)
            .map(str::to_owned);
        let streamed = asking
            .and_then(|asking| asking.stream.as_ref()?.as_bool())
            .unwrap_or(false);
        let bounds = asking.map_or([None; 3], |asking| {
            [
                &asking.max_tokens,
                &asking.max_completion_tokens,
                &asking.max_output_tokens,
            ]
            .map(|most| most.as_ref().filter(|most| !most.is_null()))
        });
        // The largest, should it say more than one. One that isn't a whole
        // number of tokens is none this reads, though a vendor might.
        let most = bounds
            .iter()
            .flatten()
            .filter_map(|most| most.as_u64())
            .max();
        let misbound = bounds.iter().flatten().any(|most| most.as_u64().is_none());
        // Anything but no, as the vendor might read it.
        let deferred = asking
            .and_then(|asking| asking.background.as_ref())
            .is_some_and(|background| *background != Value::Bool(false));
        Some(Self {
            destination: destination.to_owned(),
            method: method.to_owned(),
            path: path.to_owned(),
            bytes: body.len(),
            model,
            streamed,
            most,
            misbound,
            deferred,
            price: None,
        })
    }

    /// The same, to a model that costs at most `price`, when that's known.
    #[must_use]
    pub const fn priced_at(mut self, price: Option<Offered>) -> Self {
        self.price = price;
        self
    }

    /// The model it asks for, when it names one.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Whether its answer streams.
    #[must_use]
    pub const fn streamed(&self) -> bool {
        self.streamed
    }

    /// What the call may be counted as, at `at`, before it goes: what it
    /// sends, at a token for every three bytes, and the most it may be
    /// billed for writing, as if it were cut off ([`Sent::billed_most`]);
    /// to a server that doesn't charge, or a model that costs nothing, the
    /// most it said it may write, or nothing when it said none. Priced when
    /// its provider charges. Held against the owner's limits while it's in
    /// flight ([`admit`]).
    #[must_use]
    pub fn estimate(&self, at: i64) -> Call {
        let most = self
            .billed_most()
            .or_else(|| self.most.map(|most| most.min(MOST_WRITTEN)))
            .unwrap_or(0);
        estimated_call(self, most, at)
    }

    /// Why a call to a provider that charges may not go with `body`, its
    /// body as sent: it asks for more than its count would see, a dearer
    /// tier or a longer-lived cache, or a stream without its usage
    /// ([`crate::metered`]). `None` for one that may, or isn't paid.
    #[must_use]
    pub fn asks_more(&self, body: &[u8]) -> Option<crate::metered::Refusal> {
        prices::provider_of(&self.destination)?;
        crate::metered::check(&self.path, body).err()
    }

    /// Why the call couldn't be counted, when it couldn't (WO-066): it
    /// asks for its answer later (`background`), which nothing here reads;
    /// or, to a provider that charges, it says it may write more than
    /// [`MOST_WRITTEN`], or its answer doesn't stream and it doesn't say
    /// the most it may write: it's billed whole however soon it's left,
    /// and only its model's most would bound it ([`Sent::billed_most`]).
    /// An embedding writes nothing.
    #[must_use]
    pub fn uncountable(&self) -> Option<&'static str> {
        if self.deferred {
            return Some(
                "the relay can't count a model call whose answer comes later (background)",
            );
        }
        if self.misbound {
            return Some("a model call's most it may write (max_tokens) must be a whole number");
        }
        let paid = prices::provider_of(&self.destination).is_some() && !is_embedding(&self.path);
        match self.most {
            Some(most) if paid && most > MOST_WRITTEN => {
                Some("a paid model call may say it writes at most 1048576 tokens")
            }
            None if paid && !self.streamed => Some(
                "a paid model call whose answer doesn't stream must say the most it may write (max_tokens)",
            ),
            _ => None,
        }
    }
}

/// How a call's answer ended, as a harness run's relay saw it (WO-066).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer<'a> {
    /// It came whole, with `status`: its `body` as passed on, or `None`
    /// when it was too large to keep; its `length` in bytes, and the
    /// `events` its stream carried.
    Whole {
        /// Its status.
        status: u16,
        /// Its body, when it was kept.
        body: Option<&'a [u8]>,
        /// Its body's length, in bytes.
        length: usize,
        /// Its stream's events.
        events: u64,
    },
    /// It was cut off after the request was sent whole, its stream at
    /// `events`: when its status came, a success.
    Cut {
        /// Its stream's events so far.
        events: u64,
    },
}

/// The call `sent` through a harness run's relay comes to, its answer
/// having ended as `answer`, at `at` (Unix seconds); `None` when it isn't
/// counted (WO-066).
///
/// An answer that came whole with success is read as any reply is
/// ([`count`]); one too large to keep is counted from what was sent and
/// its events, about a token each (or its bytes, at a token for every
/// three, when it carried none). One cut off is counted as [`count_cut`]
/// counts one, but, to a provider that charges, at the most it may have
/// been billed for writing when that's more than its events
/// ([`Sent::billed_most`]): the most it said it may write, or its model's
/// most when it didn't say. The CLI decides when its call ends, and
/// nothing here sees what its model thought without writing, so a call it
/// cuts short is counted at what it may have been billed. One too large to
/// keep is counted at that most too, its usage never read. One to any
/// other server, or to a model that costs nothing, is counted at its
/// events. An answer that isn't a success counts nothing.
#[must_use]
pub fn relayed(sent: &Sent, answer: Answer<'_>, at: i64) -> Option<Call> {
    match answer {
        Answer::Cut { events } => Some(cut_call(sent, events, at, false)),
        Answer::Whole { status, .. } if !(200..=299).contains(&status) => None,
        Answer::Whole {
            body: Some(body), ..
        } => {
            let mut call = read_reply(
                &Asked {
                    method: &sent.method,
                    path: &sent.path,
                    bytes: sent.bytes,
                    provider: prices::provider_of(&sent.destination),
                    model: sent.model.as_deref(),
                    most: sent.held_to(),
                    // A relay's vendors price by their list.
                    later: &|| None,
                },
                body,
                at,
            )?;
            call.cost = call
                .cost
                .map(|cost| prices::at_destination(&sent.destination, cost));
            Some(call)
        }
        Answer::Whole {
            body: None,
            length,
            events,
            ..
        } => {
            let output = if events > 0 {
                events
            } else {
                estimated(length)
            };
            // Its usage unread, it may have been billed up to its most.
            let output = sent.billed_most().map_or(output, |most| output.max(most));
            Some(estimated_call(sent, output, at))
        }
    }
}

/// What a harness run's relay answers to for each call it counts
/// (WO-066): the owner's limits, before the call goes, and the usage
/// ledger, once its answer has ended.
pub trait Meter: Send + Sync {
    /// Whether a counted call, which may be counted as `estimate`
    /// ([`Sent::estimate`]), may go now: its ticket, when it may. Its
    /// estimate is held against the owner's limits until it has
    /// [`ended`](Meter::ended), so calls in flight together can't pass a
    /// limit.
    ///
    /// # Errors
    ///
    /// Why not, when one of the owner's limits is reached, calls in flight
    /// may reach one, or the limits can't be checked.
    fn allows(&self, estimate: &Call) -> Result<u64, Refused>;

    /// The call let go as `ticket` has ended: `call` is kept, when it's
    /// counted, and then its estimate is let go. A ticket of 0 holds
    /// nothing: `call` is only kept.
    fn ended(&self, ticket: u64, call: Option<Call>);

    /// What the relay decided about a request of its cell's, counted or
    /// not, for the operator's list ([`crate::machine::decided`]).
    fn decided(&self, verdict: EgressVerdict);
}

/// Why a meter refuses a counted call: what the owner is told, and whether
/// it's held back only until calls in flight end ([`Held::InFlight`]), so
/// asking again later may let it go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// What the owner is told.
    pub told: String,
    /// Whether it's held back only by calls in flight.
    pub in_flight: bool,
    /// Whether the limits couldn't be asked about, rather than hold it back.
    pub unchecked: bool,
}

impl From<&Held> for Refused {
    fn from(held: &Held) -> Self {
        Self {
            told: held.told(),
            in_flight: matches!(held, Held::InFlight(_)),
            unchecked: false,
        }
    }
}

/// The owner's limits and usage ledger in `dir`, for calls to a vendor
/// that charges when `paid`.
#[derive(Debug, Clone)]
pub struct Ledger {
    dir: PathBuf,
    paid: bool,
    /// The run's cell, and its vendor's `host:port`: what its requests are
    /// listed as.
    run: Option<(String, String)>,
}

impl Ledger {
    /// The ledger in `dir`, for a vendor that charges when `paid`.
    #[must_use]
    pub const fn new(dir: PathBuf, paid: bool) -> Self {
        Self {
            dir,
            paid,
            run: None,
        }
    }

    /// This ledger, for the run in `cell_id`, whose requests all go to
    /// `destination`: each is on the operator's list as its own.
    #[must_use]
    pub fn of_run(self, cell_id: &str, destination: &str) -> Self {
        Self {
            run: Some((cell_id.to_owned(), destination.to_owned())),
            ..self
        }
    }

    /// Keeps `call` as a call counted here is, on this machine's clock.
    /// One counted in the egress authority crossed to the broker: its
    /// model is bounded again here, and it's dated here, so a date from
    /// there can't put the days kept behind it.
    fn keep(&self, mut call: Call) {
        call.at = Timestamp::now().as_second();
        call.model = Some(named(&call.model))
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| String::from(UNNAMED));
        if self.dir.as_os_str().is_empty() {
            return;
        }
        if let Err(error) = append(&self.dir, &call) {
            tracing::warn!(error = %error, "a harness run's model call couldn't be written yet: it waits to be");
        }
    }
}

impl Meter for Ledger {
    /// Held to the owner's limits as the broker's egress holds its own
    /// calls ([`admit`]), on this machine's clock.
    fn allows(&self, estimate: &Call) -> Result<u64, Refused> {
        admit(&self.dir, Timestamp::now().as_second(), self.paid, estimate)
            .map(Admitted::into_ticket)
            .map_err(|held| Refused::from(&held))
    }

    /// Its estimate is let go only once `call` is kept, so the call is
    /// never counted as neither.
    fn ended(&self, ticket: u64, call: Option<Call>) {
        if let Some(call) = call {
            self.keep(call);
        }
        release(&self.dir, ticket);
    }

    fn decided(&self, verdict: EgressVerdict) {
        if let Some((cell_id, destination)) = &self.run {
            crate::machine::decided(cell_id, destination, verdict);
        }
    }
}

/// Whether a request to `method` `path` is a model call: a turn of the
/// conversation, traced and told as the model's step, and held to the
/// run's token budget.
///
/// Its path is matched as the request policy matches it, so a call the
/// policy reads as a model call is counted and held to the owner's
/// limits as one (#1008).
#[must_use]
pub fn is_model_call(method: &str, path: &str) -> bool {
    posted_to(method, path, &MODEL_CALL_ENDPOINTS)
}

/// Whether a request to `method` `path` is counted: a model call, or
/// embeddings (WO-066). What's counted is what the owner's limits hold.
#[must_use]
pub fn is_counted(method: &str, path: &str) -> bool {
    posted_to(method, path, &COUNTED_ENDPOINTS)
}

/// Whether `method` `path` is a `POST` to one of `ends`, its path matched
/// as the request policy matches it.
fn posted_to(method: &str, path: &str, ends: &[&str]) -> bool {
    let path = hatchling_egress::policy::endpoint_path(path);
    method == "POST" && ends.iter().any(|end| path.ends_with(end))
}

/// The tiers a reply may say it ran at that are priced at the standard
/// price or below: `OpenAI`'s `default` and `flex`, Anthropic's
/// `standard`. A reply that says none ran at the standard tier.
const STANDARD_TIERS: [&str; 3] = ["default", "flex", "standard"];

/// The tier `reply` ran at, when it's dearer than the standard one: its
/// `service_tier` (`OpenAI`'s at its root, Anthropic's in its usage),
/// unless that's one of [`STANDARD_TIERS`] or it says none. One that
/// isn't a string is a tier no price is known for, read as empty.
fn dearer_tier(reply: &Value) -> Option<&str> {
    let tier = reply
        .get("service_tier")
        .or_else(|| reply.get("usage")?.get("service_tier"))?;
    match tier.as_str() {
        Some(tier) if STANDARD_TIERS.contains(&tier) => None,
        Some(tier) => Some(tier),
        None => Some(""),
    }
}

/// What a reply answered: the request's method, path and size in bytes,
/// the provider it went to when that one charges, the model it asked for,
/// and the most its provider holds it to writing ([`Sent::held_to`]). What
/// it cost, for `OpenRouter`'s reply that doesn't say, is asked of `later`.
struct Asked<'a> {
    method: &'a str,
    path: &'a str,
    bytes: usize,
    provider: Option<Provider>,
    model: Option<&'a str>,
    most: Option<u64>,
    later: &'a dyn Fn() -> Option<u64>,
}

/// What a reply's usage calls the tokens it wrote.
const WROTE: [&str; 2] = ["completion_tokens", "output_tokens"];

/// The model, tier and usage a streamed reply `body` says in its events,
/// for one that won't go back together, as when a tool call's input was
/// cut off, or the provider failed partway; `None` when it doesn't say
/// what it wrote, unless it's `held` to a most, which stands for that.
///
/// Each shape says them at an event's root, or in its `response` or its
/// `message`. A count said again counts when it's more: a stream can't
/// count itself down. What a Messages reply says it wrote as it starts
/// isn't what it will have, nor is any count of a Responses one
/// ([`STARTS`]), nor `auto` the tier it ran at.
fn said_in_events(body: &[u8], held: bool) -> Option<Value> {
    let mut said = serde_json::Map::new();
    let mut usage = serde_json::Map::new();
    for line in body.split(|byte| *byte == b'\n') {
        let Some(event) = line
            .trim_ascii()
            .strip_prefix(b"data:")
            .and_then(|data| serde_json::from_slice::<Value>(data).ok())
        else {
            continue;
        };
        let kind = event.get("type").and_then(Value::as_str);
        let starts = kind.is_some_and(|kind| STARTS.contains(&kind));
        let parts = [Some(&event), event.get("response"), event.get("message")];
        for part in parts.into_iter().flatten() {
            for key in ["model", "service_tier"] {
                if let Some(value) = part.get(key).filter(|value| tells(value)) {
                    said.insert(key.to_owned(), value.clone());
                }
            }
            let counts = part.get("usage").and_then(Value::as_object);
            let counts = counts.filter(|_| !starts);
            for (key, value) in counts.into_iter().flatten() {
                let had = usage.get(key).unwrap_or(&Value::Null).as_f64();
                let more = match (had, value.as_f64()) {
                    (Some(had), Some(now)) => now > had,
                    (Some(_), None) => false,
                    (None, _) => !value.is_null(),
                };
                if more {
                    usage.insert(key.clone(), value.clone());
                }
            }
        }
        if kind == Some("message_start") {
            usage.remove("output_tokens");
        }
    }
    let wrote = |key: &&str| usage.get(*key).is_some_and(Value::is_u64);
    (held || WROTE.iter().any(wrote)).then(|| {
        said.insert(String::from("usage"), Value::Object(usage));
        Value::Object(said)
    })
}

/// How many of a stream's last events may say what its call used.
const LAST_EVENTS: usize = 8;

/// What a streamed reply's `body` says at its end that its model wrote, and
/// how many events it came in; `None` for one that isn't a stream, or whose
/// last few events don't say.
///
/// Only those are read, as each shape says the final count there: it's read
/// for every call a chat makes, beside the count that's kept.
pub(crate) fn stated_in_stream(body: &[u8]) -> Option<(u64, u64)> {
    if !hatchling_model::stream::is_stream(body) {
        return None;
    }
    let wrote = body
        .rsplit(|byte| *byte == b'\n')
        .filter_map(|line| line.trim_ascii().strip_prefix(b"data:"))
        .take(LAST_EVENTS)
        .filter_map(|data| serde_json::from_slice::<Value>(data).ok())
        .find_map(|event| {
            let kind = event.get("type").and_then(Value::as_str);
            if kind.is_some_and(|kind| kind == "message_start" || STARTS.contains(&kind)) {
                return None;
            }
            let usage = event
                .get("usage")
                .filter(|usage| usage.is_object())
                .or_else(|| event.get("response")?.get("usage"))?;
            WROTE.iter().find_map(|key| usage.get(*key)?.as_u64())
        })?;
    Some((wrote, events(body)))
}

/// The events a Responses stream starts with, before it has counted.
const STARTS: [&str; 3] = [
    "response.created",
    "response.in_progress",
    "response.queued",
];

/// Whether an event's model or tier, `value`, says one.
fn tells(value: &Value) -> bool {
    !value.is_null() && value.as_str() != Some("auto")
}

/// The call a reply `body` to `asked` reports, at `at`; `None` when it
/// isn't counted.
fn read_reply(asked: &Asked<'_>, body: &[u8], at: i64) -> Option<Call> {
    if !is_counted(asked.method, asked.path) {
        return None;
    }
    // A streamed reply is read as the reply it makes put back together
    // (WO-064), in any shape (WO-066): a chat-completions stream's last
    // chunk carries the usage, a Messages stream's start and its last
    // `message_delta`, a Responses stream's end.
    // One that won't go back together may still say its usage.
    let streamed = hatchling_model::stream::is_stream(body);
    let reply: Value = if streamed {
        hatchling_core::messages_stream::assemble_either(body)
            .or_else(|| said_in_events(body, asked.most.is_some()))
    } else {
        serde_json::from_slice(body).ok()
    }
    .unwrap_or(Value::Null);
    let usage = reply.get("usage");
    let tokens = |keys: &[&str]| -> Option<u64> {
        keys.iter()
            .filter_map(|key| usage?.get(key)?.as_u64())
            .reduce(u64::saturating_add)
    };
    // Anthropic counts cached prompt tokens apart; the others count
    // them in. Read as the agent reads it.
    let said = usage.and_then(InputTokens::read);
    let read = said.map(|said| said.all);
    // An embedding's reply is its vectors: it wrote nothing.
    let wrote = if is_embedding(asked.path) {
        Some(0)
    } else {
        tokens(&WROTE)
    };
    // The model the reply names, or, when it names none, as an empty one
    // may not, the one asked for, which is the one billed (#1047). Only
    // when what it used is known, or bounded: an estimate with neither may
    // fall short, so it's priced as a model off the list, the dearest.
    let known = asked.most.is_some() || (read.is_some() && wrote.is_some());
    let model = reply
        .get("model")
        .and_then(Value::as_str)
        .map(named)
        .filter(|model| !model.is_empty())
        .or_else(|| {
            // A free one costs nothing, whatever it used.
            let free = |model: &str| asked.provider.is_some_and(|at| prices::is_free(at, model));
            let model = asked.model.filter(|model| known || free(model));
            model.map(str::to_owned)
        })
        .unwrap_or_else(|| String::from(UNNAMED));
    // A stream that leaves a count out is counted from what was sent: its
    // request at a token for every [`BYTES_PER_TOKEN`] bytes, more than
    // JSON's tokens, and its events, about a token each. A server, or a
    // cell asking for a stream without usage, can't step around the
    // owner's limits or a run's budget by leaving them out. Nor can a paid
    // reply held to a most, streamed or not: it may have been billed to
    // that, so it's counted at it when that's more than came, as a call
    // cut off is.
    let estimates = streamed || asked.most.is_some();
    let input = read.or_else(|| estimates.then(|| estimated(asked.bytes)));
    let output = wrote.or_else(|| {
        let came = if streamed {
            events(body)
        } else {
            estimated(body.len())
        };
        estimates.then(|| came.max(asked.most.unwrap_or(0)))
    });
    let cached = usage.map(cached).unwrap_or_default();
    let mut call = Call {
        at,
        model,
        input,
        output,
        cache_read: some(cached.cache_read),
        cache_write: some(cached.cache_write),
        cache_write_long: some(cached.cache_write_long),
        cost: None,
        unlisted: false,
        cut: false,
        cached: said.map_or(0, |said| said.cached),
    };
    if let Some(provider) = asked.provider {
        // A paid call is priced from what it used, or what it's counted as
        // using. One that's neither is priced from what was sent and what
        // came back.
        let used = Used {
            input: input.unwrap_or_else(|| estimated(asked.bytes)),
            output: output.unwrap_or_else(|| estimated(body.len())),
            ..cached
        };
        // The tier the provider says it ran at: one dearer than the
        // standard (an account set to run at a dearer tier) is priced at
        // that tier. OpenRouter states its own cost.
        if let Some(tier) = dearer_tier(&reply).filter(|_| provider != Provider::OpenRouter) {
            let cost = prices::at_tier(provider, &call.model, tier, &used);
            call.cost = Some(cost.micro_usd);
            call.unlisted = cost.unlisted;
            return Some(call);
        }
        let stated = if provider == Provider::OpenRouter {
            usage
                .and_then(prices::stated)
                .or_else(|| stated_later(asked, &mut call))
        } else {
            None
        };
        let cost = stated.map_or_else(
            || price(provider, &call.model, &used),
            |micro_usd| Cost {
                micro_usd,
                unlisted: false,
            },
        );
        call.cost = Some(cost.micro_usd);
        call.unlisted = cost.unlisted;
    }
    Some(call)
}

/// What `OpenRouter` says `call`, whose reply to `asked` didn't state its
/// cost, cost, when asked (#1054); the model asked for is then the call's,
/// when its reply named none.
///
/// A reply that ended early doesn't state it, and priced from its bytes at
/// the dearest it counts for many times its cost. A free model costs
/// nothing: nothing to ask.
fn stated_later(asked: &Asked<'_>, call: &mut Call) -> Option<u64> {
    if prices::is_free(Provider::OpenRouter, &call.model) {
        return None;
    }
    let cost = (asked.later)()?;
    if let Some(model) = asked.model.filter(|_| call.model == UNNAMED) {
        model.clone_into(&mut call.model);
    }
    Some(cost)
}

/// What `used` costs at `model`, by its provider's price: `OpenRouter`'s,
/// whose reply didn't state it, by the model it names ([`prices::routed`]),
/// so a free model never counts as costing.
fn price(provider: Provider, model: &str, used: &Used) -> Cost {
    if provider == Provider::OpenRouter {
        prices::routed(model, used)
    } else {
        prices::priced(provider, model, used)
    }
}

/// `n`, when it's some.
fn some(n: u64) -> Option<u64> {
    (n > 0).then_some(n)
}

/// What a reply's `usage` says of the cache, in each provider's words:
///
/// - Anthropic's `cache_read_input_tokens` and
///   `cache_creation_input_tokens`, counted apart from `input_tokens`.
///   Its `cache_creation` says how much was written for an hour; when it
///   doesn't say, all of it is taken to be, the dearer;
/// - the Responses API's `input_tokens_details` and chat completions'
///   `prompt_tokens_details`: `cached_tokens` and `cache_write_tokens`,
///   counted inside the input.
///
/// Only the counts are read: the input they're part of is counted as it
/// was before ([`read_reply`]).
fn cached(usage: &Value) -> Used {
    let at = |keys: &[&str]| -> Option<u64> {
        keys.iter()
            .try_fold(usage, |value, key| value.get(key))?
            .as_u64()
    };
    let cache_read = hatchling_core::input_tokens::cache_read(usage).unwrap_or(0);
    let (cache_write, cache_write_long) = at(&["cache_creation_input_tokens"]).map_or_else(
        || {
            let written = at(&["input_tokens_details", "cache_write_tokens"])
                .or_else(|| at(&["prompt_tokens_details", "cache_write_tokens"]));
            (written.unwrap_or(0), 0)
        },
        |written| {
            // The hour's writes as said, or all but the 5 minutes' said;
            // when neither is, all of them.
            let long = at(&["cache_creation", "ephemeral_1h_input_tokens"])
                .or_else(|| {
                    at(&["cache_creation", "ephemeral_5m_input_tokens"])
                        .map(|short| written.saturating_sub(short))
                })
                .unwrap_or(written);
            (written.saturating_sub(long), long)
        },
    );
    Used {
        cache_read,
        cache_write,
        cache_write_long,
        ..Used::default()
    }
}

/// The tokens a request of `bytes` is counted as when its server doesn't
/// say: one for every [`BYTES_PER_TOKEN`] bytes, rounded up.
fn estimated(bytes: usize) -> u64 {
    u64::try_from(bytes.div_ceil(BYTES_PER_TOKEN)).unwrap_or(u64::MAX)
}

/// How many `data:` lines a streamed reply's `body` carries, `[DONE]`
/// aside: one an event, or more for an event written on several.
///
/// An event carries a token or a little more: on gemma4:12b, 3,201 events
/// for 4,058 tokens (WO-064's measurement).
fn events(body: &[u8]) -> u64 {
    let count = body
        .split(|byte| *byte == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| {
            line.strip_prefix(b"data:")
                .is_some_and(|data| data.trim_ascii() != b"[DONE]")
        })
        .count();
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// `model`, bounded, without control characters.
fn named(model: &str) -> String {
    model
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_MODEL_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// A call's line, made ready to add to its day's file.
#[derive(Debug, Clone)]
struct Line {
    /// Its day, by UTC.
    day: String,
    /// When it was answered, in Unix seconds.
    at: i64,
    /// Its JSON, and its end.
    text: String,
}

impl Line {
    /// `call`'s line, or why it can't have one: a call that can never be
    /// written doesn't wait to be.
    fn of(call: &Call) -> std::io::Result<Self> {
        let Some(day) = recent_dates(call.at, Some("UTC"), 1).pop() else {
            return Err(std::io::Error::other("the call's time is out of range"));
        };
        let mut text = serde_json::to_string(call)?;
        text.push('\n');
        Ok(Self {
            day,
            at: call.at,
            text,
        })
    }
}

/// Adds `call` to its day's file in `dir`, after any calls still waiting
/// to be written there.
///
/// One that can't be written waits, in memory, to be written before the
/// next ([`UNWRITTEN`]); while one does, any limit holds every model call
/// back.
fn append(dir: &Path, call: &Call) -> std::io::Result<()> {
    let line = Line::of(call)?;
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut unwritten = UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let waiting = unwritten.entry(dir.to_path_buf()).or_default();
    waiting.push_back(line);
    if waiting.len() > MAX_UNWRITTEN {
        waiting.pop_front();
        tracing::error!(
            "more model calls than Hatchling keeps couldn't be counted: the oldest is let go"
        );
    }
    let written = write_waiting(dir, waiting);
    if waiting.is_empty() {
        unwritten.remove(dir);
    }
    written
}

/// Writes the lines `waiting` in `dir`, oldest first, until one can't be.
fn write_waiting(dir: &Path, waiting: &mut VecDeque<Line>) -> std::io::Result<()> {
    while let Some(line) = waiting.front() {
        if let Err(error) = write_line(dir, line) {
            log_unwritten(&COUNT_UNWRITTEN, &error);
            return Err(error);
        }
        waiting.pop_front();
    }
    COUNT_UNWRITTEN.store(false, Ordering::Relaxed);
    Ok(())
}

/// Logs, once until a count writes again, that one can't be, and why:
/// it's tried again on every check.
fn log_unwritten(once: &AtomicBool, why: &dyn std::fmt::Display) {
    if !once.swap(true, Ordering::Relaxed) {
        tracing::error!(why = %why, "a model call's usage can't be written: model calls are held back by the limits until it can");
    }
}

/// Whether no call waits to be written in `dir`, once those that wait
/// have been tried again.
fn all_written(dir: &Path) -> bool {
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut unwritten = UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(waiting) = unwritten.get_mut(dir) else {
        return true;
    };
    if write_waiting(dir, waiting).is_err() {
        return false;
    }
    unwritten.remove(dir);
    true
}

/// Adds `line` to its day's file in `dir`.
///
/// On a day's first line, or while its file is still empty (a full disk
/// may have let it be made but not written), the days past keeping are
/// removed first, which may make room.
fn write_line(dir: &Path, line: &Line) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let file = dir.join(format!("{}.jsonl", line.day));
    if std::fs::metadata(&file)
        .ok()
        .is_none_or(|meta| meta.len() == 0)
    {
        prune(dir, line.at);
    }
    let mut day_file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .open(&file)?;
    let text = left_to_write(&day_file, &line.text)?;
    day_file.write_all(text.as_bytes())
}

/// What's left of `text` to add to `file`, after what a write that failed
/// partway left at its end.
///
/// All of it when the last line ended. The rest of it when the last line
/// is its start: the same call, written again, is counted once. Otherwise
/// all of it on a line of its own, so it's read whole, after a torn line
/// that isn't read.
fn left_to_write<'text>(
    file: &std::fs::File,
    text: &'text str,
) -> std::io::Result<Cow<'text, str>> {
    let len = file.metadata()?.len();
    let span = u64::try_from(text.len()).unwrap_or(u64::MAX).min(len);
    let mut end = vec![0; usize::try_from(span).unwrap_or(0)];
    file.read_exact_at(&mut end, len.saturating_sub(span))?;
    // What follows the last line's end, or with none in reach, all that's
    // read: the whole file, or a torn line at least as long as `text`,
    // which ends in a line's end, so it's never `text`'s start.
    let torn = end
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(end.as_slice(), |at| {
            end.get(at.saturating_add(1)..).unwrap_or_default()
        });
    if torn.is_empty() {
        return Ok(Cow::Borrowed(text));
    }
    if text.as_bytes().starts_with(torn) {
        if let Some(rest) = text.get(torn.len()..) {
            return Ok(Cow::Borrowed(rest));
        }
    }
    Ok(Cow::Owned(format!("\n{text}")))
}

/// Removes the day files in `dir` older than [`KEEP_DAYS`] before `at`.
fn prune(dir: &Path, at: i64) {
    let Some(oldest) = recent_dates(at, Some("UTC"), KEEP_DAYS).pop() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(day) = name.to_str().and_then(|name| name.strip_suffix(".jsonl")) else {
            continue;
        };
        if is_date(day) && day < oldest.as_str() {
            let owners = [hatchling_sys::euid()];
            let kind = hatchling_sys::FileKind::Regular;
            if let Err(error) = hatchling_sys::remove_file_of(&entry.path(), kind, &owners) {
                tracing::warn!(day, error = %error, "an old day's usage couldn't be removed");
            }
        }
    }
}

/// Whether `day` is `YYYY-MM-DD`.
fn is_date(day: &str) -> bool {
    day.len() == 10
        && day.char_indices().all(|(at, c)| {
            if at == 4 || at == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// The usage counted in `dir` over the [`REPORT_DAYS`] up to `now` (Unix
/// seconds), by the days of `tz` (this machine's when `None`).
#[must_use]
pub fn report(dir: &Path, now: i64, tz: Option<&str>) -> UsageReport {
    // The limits, and what's counted toward them, each said when it
    // couldn't be read (#1022).
    let (limits, limits_unread) = match read_limits(dir) {
        Ok(limits) => (limits, false),
        Err(Unreadable) => (UsageLimits::default(), true),
    };
    let place = !dir.as_os_str().is_empty();
    let (spent, spent_unread) = match counted(dir, now, tz, true) {
        Ok(Some(spent)) => (spent, false),
        // Where there's a place, a clock out of range counts nothing, and
        // [`reached`] holds back what a limit governs.
        Ok(None) => (UsageSpent::default(), place),
        Err(Unreadable) => (UsageSpent::default(), true),
    };
    let counted = place;
    let mut days: Vec<UsageDay> = recent_dates(now, tz, REPORT_DAYS)
        .into_iter()
        .map(|date| UsageDay {
            date,
            calls: 0,
            input_tokens: 0,
            output_tokens: 0,
            unreported: 0,
            cached_tokens: 0,
            cost_micro_usd: 0,
        })
        .collect();
    let mut models: BTreeMap<String, UsageModel> = BTreeMap::new();
    // A day on any clock lies within a day of the same UTC date.
    let files = if counted {
        recent_dates(now, Some("UTC"), REPORT_DAYS + 2)
    } else {
        Vec::new()
    };
    for call in files.iter().flat_map(|file| calls(dir, file)) {
        let Some(date) = recent_dates(call.at, tz, 1).pop() else {
            continue;
        };
        let Some(day) = days.iter_mut().find(|day| day.date == date) else {
            continue;
        };
        let (input, output) = (call.input.unwrap_or(0), call.output.unwrap_or(0));
        day.calls = day.calls.saturating_add(1);
        day.input_tokens = day.input_tokens.saturating_add(input);
        day.output_tokens = day.output_tokens.saturating_add(output);
        // A server can't have read more from its cache than it read.
        let cached = call.cache_read.unwrap_or(0).min(input);
        day.cached_tokens = day.cached_tokens.saturating_add(cached);
        let cost = call.cost.unwrap_or(0);
        day.cost_micro_usd = day.cost_micro_usd.saturating_add(cost);
        if call.input.is_none() && call.output.is_none() {
            day.unreported = day.unreported.saturating_add(1);
        }
        let model = models
            .entry(call.model.clone())
            .or_insert_with(|| UsageModel {
                model: call.model,
                calls: 0,
                input_tokens: 0,
                output_tokens: 0,
                cached_tokens: 0,
                cost_micro_usd: 0,
                unlisted: false,
            });
        model.calls = model.calls.saturating_add(1);
        model.input_tokens = model.input_tokens.saturating_add(input);
        model.output_tokens = model.output_tokens.saturating_add(output);
        model.cached_tokens = model.cached_tokens.saturating_add(cached);
        model.cost_micro_usd = model.cost_micro_usd.saturating_add(cost);
        model.unlisted |= call.unlisted;
    }
    let mut models: Vec<UsageModel> = models.into_values().collect();
    models.sort_by_key(|model| {
        std::cmp::Reverse(model.input_tokens.saturating_add(model.output_tokens))
    });
    UsageReport {
        counted,
        days,
        models,
        limits,
        spent,
        prices_of: String::from(prices::PRICES_OF),
        limits_unread,
        spent_unread,
    }
}

/// The calls kept in `dir` for the UTC day `day`: none when there's no
/// file, or it's too large to read; a line that doesn't read is skipped.
fn calls(dir: &Path, day: &str) -> Vec<Call> {
    let path = dir.join(format!("{day}.jsonl"));
    let Ok(file) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    if !file
        .metadata()
        .is_ok_and(|meta| meta.len() <= MAX_FILE_BYTES)
    {
        tracing::warn!(day, "a day's usage is too large to read");
        return Vec::new();
    }
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// The file in the usage directory that holds the owner's limits.
pub const LIMITS_FILE: &str = "limits.json";

/// The most a limit may be: far past any month's use, and exact in the
/// app's numbers.
pub const MAX_LIMIT_TOKENS: u64 = 1_000_000_000_000_000;

/// The most a spend limit may be, in millionths of a dollar: a billion
/// dollars, far past any month's use, and exact in the app's numbers.
pub const MAX_LIMIT_MICRO_USD: u64 = 1_000_000_000_000_000;

/// The largest limits file read.
const MAX_LIMITS_BYTES: u64 = 4096;

/// A day, in seconds.
const DAY_SECS: i64 = 86_400;

/// A quarter of an hour, in seconds: every zone's offset from UTC is a
/// whole number of them, so every day starts on one.
const QUARTER_HOUR: i64 = 900;

/// The limits the owner set in `dir`: none when there's no place or no
/// file, or when they can't be read, which [`reached`] holds calls back
/// for and [`report`] says.
#[must_use]
pub fn limits(dir: &Path) -> UsageLimits {
    read_limits(dir).unwrap_or_default()
}

/// The owner's limits, or what's been counted toward them, couldn't be
/// read: none can be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The limits the owner set in `dir`: none when there's no place or no
/// file.
///
/// # Errors
///
/// [`Unreadable`], logged, when the file is there and can't be read
/// whole, or isn't limits the broker keeps, an empty one included. So is a
/// link, or anything else that isn't a file itself: root reads it too, in a
/// directory the broker's user may put names in.
pub fn read_limits(dir: &Path) -> Result<UsageLimits, Unreadable> {
    if dir.as_os_str().is_empty() {
        return Ok(UsageLimits::default());
    }
    let path = dir.join(LIMITS_FILE);
    let file = match hatchling_sys::open_regular_itself(&path) {
        Ok(Some(file)) => file,
        Ok(None) => {
            log_unread(&LIMITS_UNREAD, "the usage limits", &"it isn't a file");
            return Err(Unreadable);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && is_missing(&path) => {
            LIMITS_UNREAD.store(false, Ordering::Relaxed);
            return Ok(UsageLimits::default());
        }
        Err(error) => {
            log_unread(&LIMITS_UNREAD, "the usage limits", &error);
            return Err(Unreadable);
        }
    };
    let mut text = Vec::new();
    let read = file.take(MAX_LIMITS_BYTES + 1).read_to_end(&mut text);
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= MAX_LIMITS_BYTES);
    match serde_json::from_slice::<UsageLimits>(&text) {
        Ok(limits) if read.is_ok() && whole && valid(&limits) => {
            LIMITS_UNREAD.store(false, Ordering::Relaxed);
            Ok(limits)
        }
        _ => {
            log_unread(
                &LIMITS_UNREAD,
                "the usage limits",
                &"they aren't limits the broker keeps, whole",
            );
            Err(Unreadable)
        }
    }
}

/// Whether each of `limits` is one the broker keeps: a token limit at
/// least a token and at most [`MAX_LIMIT_TOKENS`], a spend limit at most
/// [`MAX_LIMIT_MICRO_USD`], nothing included.
#[must_use]
pub fn valid(limits: &UsageLimits) -> bool {
    [limits.daily_tokens, limits.monthly_tokens]
        .into_iter()
        .flatten()
        .all(|limit| (1..=MAX_LIMIT_TOKENS).contains(&limit))
        && [limits.daily_spend_micro_usd, limits.monthly_spend_micro_usd]
            .into_iter()
            .flatten()
            .all(|limit| limit <= MAX_LIMIT_MICRO_USD)
}

/// Why the owner's limits weren't set.
#[derive(Debug)]
pub enum NotSet {
    /// The broker counts no usage: it has no place to.
    Off,
    /// A limit is none the broker keeps ([`valid`]).
    Invalid,
    /// They couldn't be written.
    Io(std::io::Error),
}

/// Sets a month's spend limit of `micro_usd` in `dir` when no spend limit,
/// a day's or a month's, is set, keeping the token limits: whether it did.
///
/// Read and written at once, so a limit the owner sets meanwhile in the app
/// isn't replaced.
///
/// # Errors
///
/// [`NotSet`] when it couldn't be written; none, within, when the limits
/// there can't be read.
pub fn limit_when_none(dir: &Path, micro_usd: u64) -> Result<bool, Option<NotSet>> {
    let held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let limits = read_limits(dir).map_err(|Unreadable| None)?;
    if limits.daily_spend_micro_usd.is_some() || limits.monthly_spend_micro_usd.is_some() {
        return Ok(false);
    }
    let limits = UsageLimits {
        monthly_spend_micro_usd: Some(micro_usd),
        ..limits
    };
    write_limits(dir, &limits, &held)
        .map(|()| true)
        .map_err(Some)
}

/// Sets the owner's limits in `dir` to `limits`, replacing what was set.
///
/// They're written whole beside and synced, then put in place, so a
/// reader sees the old or the new, and a crash can't leave an empty file
/// in their place. Each process writes beside under a name of its own, so
/// two writing at once, the broker and `use-hosted`, can't mix their
/// writes in one file: the last put in place is what's set.
///
/// # Errors
///
/// [`NotSet`] says why not.
pub fn set_limits(dir: &Path, limits: &UsageLimits) -> Result<(), NotSet> {
    let held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    write_limits(dir, limits, &held)
}

/// [`set_limits`], with [`WRITES`] held.
fn write_limits(
    dir: &Path,
    limits: &UsageLimits,
    _held: &std::sync::MutexGuard<'_, ()>,
) -> Result<(), NotSet> {
    if dir.as_os_str().is_empty() {
        return Err(NotSet::Off);
    }
    if !valid(limits) {
        return Err(NotSet::Invalid);
    }
    let write = || -> std::io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let next = dir.join(format!("{LIMITS_FILE}.next-{}", std::process::id()));
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)?;
        file.write_all(&serde_json::to_vec(limits)?)?;
        file.sync_all()?;
        std::fs::rename(&next, dir.join(LIMITS_FILE))?;
        // They're in place: a directory that can't be synced, as some
        // filesystems' can't, doesn't make that a failure.
        if let Err(error) = std::fs::File::open(dir).and_then(|dir| dir.sync_all()) {
            tracing::warn!(error = %error, "the usage directory couldn't be synced");
        }
        Ok(())
    };
    write().map_err(NotSet::Io)
}

/// What's been read of one day's file: which file, how far, and the
/// tokens and cost of its calls by the quarter hour they were answered in.
#[derive(Debug, Default)]
struct Tally {
    inode: u64,
    read: u64,
    quarters: BTreeMap<i64, Quarter>,
}

/// The tokens and the cost of the calls answered in a quarter hour.
#[derive(Debug, Clone, Copy, Default)]
struct Quarter {
    tokens: u64,
    cost: u64,
}

/// Each day's file read so far: a day's file only grows, so each check
/// reads only the calls added since the last.
static TALLIES: Mutex<BTreeMap<PathBuf, Tally>> = Mutex::new(BTreeMap::new());

/// The tokens and the cost counted in `dir` today and this month.
///
/// Up to `now` (Unix seconds), by the days of `tz` (this machine's when
/// `None`): `None` when there's no place, `now` is out of range, or a
/// day's count can't be read.
#[must_use]
pub fn spent(dir: &Path, now: i64, tz: Option<&str>) -> Option<UsageSpent> {
    counted(dir, now, tz, true).ok().flatten()
}

/// [`spent`], saying when a day's count it needs can't be read: every
/// day's this month when `whole_month`, or only those that can hold
/// today's calls, today's by UTC and the day's before.
///
/// The month's counts are only what could be read when not
/// `whole_month`.
fn counted(
    dir: &Path,
    now: i64,
    tz: Option<&str>,
    whole_month: bool,
) -> Result<Option<UsageSpent>, Unreadable> {
    if dir.as_os_str().is_empty() {
        return Ok(None);
    }
    let Some(start) = day_and_month_start(now, tz) else {
        return Ok(None);
    };
    // The month's days by UTC, and a day either side for the zone.
    let Ok(days) = usize::try_from(now.saturating_sub(start.month).div_euclid(DAY_SECS)) else {
        return Ok(None);
    };
    let days = days.saturating_add(3);
    let files: Vec<PathBuf> = recent_dates(now, Some("UTC"), days)
        .into_iter()
        .map(|day| dir.join(format!("{day}.jsonl")))
        .collect();
    let mut tallies = TALLIES.lock().unwrap_or_else(PoisonError::into_inner);
    tallies.retain(|path, _| path.parent() != Some(dir) || files.contains(path));
    let (day, month) = (
        start.day.div_euclid(QUARTER_HOUR),
        start.month.div_euclid(QUARTER_HOUR),
    );
    let (mut today, mut this_month) = (Quarter::default(), Quarter::default());
    for (back, path) in files.into_iter().enumerate() {
        let tally = tallies.entry(path.clone()).or_default();
        let quarters = match tally.catch_up(&path) {
            Ok(quarters) => quarters,
            Err(Unreadable) if !whole_month && back > 1 => continue,
            Err(Unreadable) => return Err(Unreadable),
        };
        for (quarter, spent) in quarters.range(month..) {
            this_month.add(*spent);
            if *quarter >= day {
                today.add(*spent);
            }
        }
    }
    drop(tallies);
    COUNT_UNREAD.store(false, Ordering::Relaxed);
    Ok(Some(UsageSpent {
        today: today.tokens,
        month: this_month.tokens,
        month_of: start.month_of,
        cost_today_micro_usd: today.cost,
        cost_month_micro_usd: this_month.cost,
    }))
}

impl Quarter {
    /// `call`'s tokens, read and written, and its cost.
    fn of(call: &Call) -> Self {
        Self {
            tokens: call
                .input
                .unwrap_or(0)
                .saturating_add(call.output.unwrap_or(0)),
            cost: call.cost.unwrap_or(0),
        }
    }

    /// Adds `other`'s tokens and cost.
    const fn add(&mut self, other: Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.cost = self.cost.saturating_add(other.cost);
    }
}

impl Tally {
    /// Reads the whole lines added to `path` since the last read, starting
    /// over if it's another file or shorter than what was read; the tokens
    /// and cost by quarter hour, as now read. No file is a day with no
    /// calls yet.
    ///
    /// # Errors
    ///
    /// [`Unreadable`], logged, when the file is there and can't be read.
    fn catch_up(&mut self, path: &Path) -> Result<&BTreeMap<i64, Quarter>, Unreadable> {
        let unreadable = |error: std::io::Error| {
            log_unread(&COUNT_UNREAD, "a day's usage", &error);
            Unreadable
        };
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && is_missing(path) => {
                *self = Self::default();
                return Ok(&self.quarters);
            }
            Err(error) => return Err(unreadable(error)),
        };
        let meta = file.metadata().map_err(unreadable)?;
        if meta.ino() != self.inode || meta.len() < self.read {
            *self = Self {
                inode: meta.ino(),
                ..Self::default()
            };
        }
        if meta.len() == self.read {
            return Ok(&self.quarters);
        }
        file.seek(SeekFrom::Start(self.read)).map_err(unreadable)?;
        let mut lines = BufReader::new(file.take(meta.len() - self.read));
        let mut line = Vec::new();
        loop {
            lines.read_until(b'\n', &mut line).map_err(unreadable)?;
            // A line still being written is read when it's whole.
            if line.last() != Some(&b'\n') {
                break;
            }
            self.read = self
                .read
                .saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
            if let Ok(call) = serde_json::from_slice::<Call>(&line) {
                self.quarters
                    .entry(call.at.div_euclid(QUARTER_HOUR))
                    .or_default()
                    .add(Quarter::of(&call));
            }
            line.clear();
        }
        Ok(&self.quarters)
    }
}

/// Which limit was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    /// The day's.
    Day,
    /// The month's.
    Month,
}

impl Span {
    /// Which limit it is, the span it counts, and when that turns, as the
    /// owner reads them.
    const fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Day => ("daily", "today", "midnight"),
            Self::Month => ("monthly", "this month", "the 1st"),
        }
    }
}

/// What a limit counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Tokens, of every model call.
    Tokens,
    /// Millionths of a dollar, of paid model calls.
    MicroUsd,
}

/// A limit the owner set, reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// Which.
    pub span: Span,
    /// What it counts.
    pub unit: Unit,
    /// What's counted toward it.
    pub spent: u64,
    /// The limit.
    pub limit: u64,
}

impl Reached {
    /// What the owner is told: which limit, how far, when it turns, and
    /// what they can do.
    #[must_use]
    pub fn told(&self) -> String {
        let (which, when, until) = self.span.words();
        match self.unit {
            Unit::Tokens => format!(
                "You've reached the {which} limit you set: {} of {} tokens {when}. Hatchling won't call the model again until {until}, unless you raise the limit in Settings, under Usage.",
                grouped(self.spent),
                grouped(self.limit)
            ),
            Unit::MicroUsd if self.limit == 0 => format!(
                "You've set a {which} spend limit of $0, so Hatchling makes no paid model calls. To allow them, raise the limit in Settings, under Usage."
            ),
            Unit::MicroUsd => format!(
                "You've reached the {which} spend limit you set: {} of {} {when}. Hatchling won't call a paid model again until {until}, unless you raise the limit in Settings, under Usage.",
                dollars(self.spent),
                dollars(self.limit)
            ),
        }
    }
}

impl Reached {
    /// What the owner is told when calls in flight, at their estimates,
    /// may take what's counted to this limit: its `spent` counts them.
    #[must_use]
    pub fn told_in_flight(&self) -> String {
        let (which, when, _) = self.span.words();
        match self.unit {
            Unit::Tokens => format!(
                "Model calls already under way may take you to the {which} limit you set: {} of {} tokens {when}, counting them at the most they may use. Hatchling won't start another call until they've ended.",
                grouped(self.spent),
                grouped(self.limit)
            ),
            Unit::MicroUsd => format!(
                "Paid model calls already under way may take you to the {which} spend limit you set: {} of {} {when}, counting them at the most they may cost. Hatchling won't start another paid call until they've ended.",
                dollars(self.spent),
                dollars(self.limit)
            ),
        }
    }
}

/// Why a model call is held back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// A limit the owner set is reached.
    Reached(Reached),
    /// Calls in flight, counted at their estimates ([`admit`]), may take
    /// what's counted to a limit the owner set: its `spent` is both. The
    /// call may go once they've ended, if the limit isn't reached then.
    InFlight(Reached),
    /// The owner's limits, or what's been counted toward them, can't be
    /// read, so none can be checked.
    Unreadable,
    /// A call's count can't be written, so the limits can't hold the
    /// calls after it.
    Unwritten,
}

impl Held {
    /// What the owner is told.
    #[must_use]
    pub fn told(&self) -> String {
        match self {
            Self::Reached(reached) => reached.told(),
            Self::InFlight(reached) => reached.told_in_flight(),
            Self::Unreadable => String::from(
                "Hatchling can't read your usage limits, or what's been counted toward them, so it won't call the model until it can. The broker's log says why: `journalctl -u hatchling`.",
            ),
            Self::Unwritten => String::from(
                "Hatchling can't write down what a model call used, so it won't call the model until it can, and your usage limits hold. The broker's log says why: `journalctl -u hatchling`.",
            ),
        }
    }

    /// The limit reached, when that's why: not one calls in flight may
    /// reach.
    #[must_use]
    pub const fn limit(self) -> Option<Reached> {
        match self {
            Self::Reached(reached) => Some(reached),
            Self::InFlight(_) | Self::Unreadable | Self::Unwritten => None,
        }
    }
}

/// Why a model call to be sent at `now` (Unix seconds) is held back by
/// the owner's limits in `dir`, on this machine's clock, if it is.
///
/// A spend limit holds only a call to a model that charges, when `paid`.
/// The month's limits come first, since raising the day's wouldn't help,
/// and tokens before cost. Limits, or a count they need, that can't be
/// read hold it back too.
///
/// Only what's counted: calls in flight aren't, since each call is held
/// to them as it goes ([`admit`]). So a run isn't turned away before it
/// starts for calls that may end in a moment.
#[must_use]
pub fn reached(dir: &Path, now: i64, paid: bool) -> Option<Held> {
    reached_on(dir, now, None, paid)
}

/// [`reached`] by the days of `tz`.
fn reached_on(dir: &Path, now: i64, tz: Option<&str>, paid: bool) -> Option<Held> {
    held_by(dir, now, tz, paid, Quarter::default())
}

/// The estimates of the counted calls in flight, by usage directory, each
/// by its ticket: held against the owner's limits until the call ends.
static IN_FLIGHT: Mutex<BTreeMap<PathBuf, BTreeMap<u64, Quarter>>> = Mutex::new(BTreeMap::new());

/// The last ticket given ([`admit`]).
static TICKETS: AtomicU64 = AtomicU64::new(0);

/// The estimates of the calls in flight in `dir`, summed.
fn flying(in_flight: &BTreeMap<PathBuf, BTreeMap<u64, Quarter>>, dir: &Path) -> Quarter {
    let mut sum = Quarter::default();
    for estimate in in_flight.get(dir).into_iter().flat_map(BTreeMap::values) {
        sum.add(*estimate);
    }
    sum
}

/// A counted call let go ([`admit`]): its estimate is held against the
/// owner's limits until this is dropped, or its ticket released
/// ([`release`]).
#[derive(Debug)]
#[must_use = "dropping it lets the call's estimate go"]
pub struct Admitted {
    dir: PathBuf,
    ticket: u64,
}

impl Admitted {
    /// Its ticket, to let its estimate go by later ([`release`]), rather
    /// than when this is dropped. 0 holds nothing.
    #[must_use = "its estimate is held until its ticket is released"]
    pub fn into_ticket(mut self) -> u64 {
        std::mem::take(&mut self.ticket)
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        release(&self.dir, self.ticket);
    }
}

/// Lets go of the estimate `ticket` holds in `dir`. A ticket of 0, or one
/// already let go, holds none.
pub fn release(dir: &Path, ticket: u64) {
    if ticket == 0 {
        return;
    }
    let mut in_flight = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(held) = in_flight.get_mut(dir) {
        held.remove(&ticket);
        if held.is_empty() {
            in_flight.remove(dir);
        }
    }
}

/// Lets a counted call go at `now` (Unix seconds), if the owner's limits
/// in `dir` allow it.
///
/// It's held back as [`reached`] says, with the calls in flight there
/// counted at their estimates. Let go, its own `estimate`, what it may be
/// counted as ([`Sent::estimate`]), is held with theirs until it ends.
///
/// A call is let go while what's counted and the calls in flight are under
/// a limit, whatever its own estimate, so calls in flight together pass a
/// limit by about one call's estimate, as calls one after another do. Only
/// about: an estimate isn't the bill (a cache write costs more than its
/// input, and some text is more tokens than a third of its bytes).
/// Checking and holding are one step, so two calls can't both be let go
/// when there's room under a limit for one. With no usage directory,
/// nothing is held.
///
/// # Errors
///
/// Why it's held back.
pub fn admit(dir: &Path, now: i64, paid: bool, estimate: &Call) -> Result<Admitted, Held> {
    admit_on(dir, now, None, paid, estimate)
}

/// [`admit`] by the days of `tz`.
fn admit_on(
    dir: &Path,
    now: i64,
    tz: Option<&str>,
    paid: bool,
    estimate: &Call,
) -> Result<Admitted, Held> {
    let mut in_flight = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(held) = held_by(dir, now, tz, paid, flying(&in_flight, dir)) {
        return Err(held);
    }
    if dir.as_os_str().is_empty() {
        return Ok(Admitted {
            dir: PathBuf::new(),
            ticket: 0,
        });
    }
    let ticket = TICKETS
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1)
        .max(1);
    in_flight
        .entry(dir.to_path_buf())
        .or_default()
        .insert(ticket, Quarter::of(estimate));
    drop(in_flight);
    Ok(Admitted {
        dir: dir.to_path_buf(),
        ticket,
    })
}

/// Why a call is held back by the limits in `dir` at `now`, by the days of
/// `tz`, with `flying` in flight: a limit what's counted has reached, or
/// one it would with them.
fn held_by(dir: &Path, now: i64, tz: Option<&str>, paid: bool, flying: Quarter) -> Option<Held> {
    let Ok(limits) = read_limits(dir) else {
        return Some(Held::Unreadable);
    };
    // A call that waits to be written no limit can see: while one does,
    // every call is held back, one no limit governs too, so few wait.
    let any_limit = [
        limits.daily_tokens,
        limits.monthly_tokens,
        limits.daily_spend_micro_usd,
        limits.monthly_spend_micro_usd,
    ]
    .iter()
    .any(Option::is_some);
    if any_limit && !all_written(dir) {
        return Some(Held::Unwritten);
    }
    let if_paid = |limit: Option<u64>| limit.filter(|_| paid);
    let (daily_spend, monthly_spend) = (
        if_paid(limits.daily_spend_micro_usd),
        if_paid(limits.monthly_spend_micro_usd),
    );
    if [
        limits.daily_tokens,
        limits.monthly_tokens,
        daily_spend,
        monthly_spend,
    ]
    .iter()
    .all(Option::is_none)
    {
        return None;
    }
    // The day's limits need only today's count; the month's, every day's.
    let whole_month = limits.monthly_tokens.is_some() || monthly_spend.is_some();
    // A clock out of range counts nothing, and checks nothing either.
    let Ok(Some(spent)) = counted(dir, now, tz, whole_month) else {
        return Some(Held::Unreadable);
    };
    // The month's limits come first, and tokens before cost.
    let limited = |extra: Quarter| {
        [
            (
                Span::Month,
                Unit::Tokens,
                spent.month,
                extra.tokens,
                limits.monthly_tokens,
            ),
            (
                Span::Month,
                Unit::MicroUsd,
                spent.cost_month_micro_usd,
                extra.cost,
                monthly_spend,
            ),
            (
                Span::Day,
                Unit::Tokens,
                spent.today,
                extra.tokens,
                limits.daily_tokens,
            ),
            (
                Span::Day,
                Unit::MicroUsd,
                spent.cost_today_micro_usd,
                extra.cost,
                daily_spend,
            ),
        ]
        .into_iter()
        .find_map(|(span, unit, spent, extra, limit)| {
            let spent = spent.saturating_add(extra);
            limit.filter(|limit| spent >= *limit).map(|limit| Reached {
                span,
                unit,
                spent,
                limit,
            })
        })
    };
    limited(Quarter::default())
        .map(Held::Reached)
        .or_else(|| limited(flying).map(Held::InFlight))
}

/// `micro` millionths of a dollar as the owner reads them: whole cents,
/// rounded up, so what's spent is never shown as less: `$1,234.57`.
pub(crate) fn dollars(micro: u64) -> String {
    let cents = micro.div_ceil(10_000);
    format!("${}.{:02}", grouped(cents / 100), cents % 100)
}

/// `n` with its thousands set apart: `1,234,567`.
pub(crate) fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model call is known however its path ends: with a query string,
    /// or trailing slashes, which the request policy reads past too
    /// (#1008). What isn't one stays not one.
    #[test]
    fn a_model_call_is_known_however_its_path_ends() {
        for end in COUNTED_ENDPOINTS {
            for tail in ["", "/", "//", "?beta=true", "/?beta=true"] {
                let path = format!("/v1{end}{tail}");
                let model = MODEL_CALL_ENDPOINTS.contains(&end);
                assert_eq!(is_model_call("POST", &path), model, "{path}");
                assert!(is_counted("POST", &path), "{path}");
                assert!(!is_model_call("GET", &path), "{path}");
                assert!(!is_counted("GET", &path), "{path}");
            }
        }
        // Embeddings are counted, and aren't a model call.
        assert!(is_counted("POST", "/api/v1/embeddings/"));
        assert!(!is_model_call("POST", "/api/v1/embeddings/"));
        for path in [
            "/v1/models/",
            "/v1/messages/count_tokens/",
            "/v1/embeddingsx/",
            "/v1/responsesx/",
            "/v1/responses/x",
        ] {
            assert!(!is_model_call("POST", path), "{path}");
            assert!(!is_counted("POST", path), "{path}");
        }
    }

    /// 2026-11-03 14:13:20 UTC.
    const NOW: i64 = 1_793_715_200;
    const DAY: i64 = 86_400;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn request(path: &str) -> EgressRequest {
        EgressRequest {
            method: String::from("POST"),
            destination: String::from("localhost:11434"),
            path: path.to_owned(),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        }
    }

    fn reply(status: u16, body: &str) -> EgressResponse {
        EgressResponse {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    const OLLAMA: &str = r#"{"model":"qwen3.5:9b","usage":{"prompt_tokens":1200,"completion_tokens":300,"total_tokens":1500}}"#;

    /// What a stream says at its end that its model wrote is read in each
    /// shape, with its events. One that says it only as it starts, or not
    /// near its end, or isn't a stream, says none (#961).
    #[test]
    fn what_a_stream_says_it_wrote_is_read_at_its_end() {
        let chat = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi there\"}}],\"usage\":null}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":7}}\n\ndata: [DONE]\n\n";
        let messages = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}},\"usage\":{\"output_tokens\":2}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":41}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let responses = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"usage\":{\"output_tokens\":3}}}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":52}}}\n\n";
        assert_eq!(stated_in_stream(chat.as_bytes()), Some((7, 2)));
        assert_eq!(stated_in_stream(messages.as_bytes()), Some((41, 3)));
        assert_eq!(stated_in_stream(responses.as_bytes()), Some((52, 2)));
        let started = |stream: &str, end: &str| stream.split(end).next().unwrap().to_owned();
        let cut = started(messages, "event: message_delta");
        assert_eq!(stated_in_stream(cut.as_bytes()), None);
        let cut = started(responses, "event: response.completed");
        assert_eq!(stated_in_stream(cut.as_bytes()), None);
        let far = |after: usize| format!("{chat}{}", "data: {}\n\n".repeat(after));
        assert_eq!(stated_in_stream(far(6).as_bytes()), Some((7, 8)));
        assert_eq!(stated_in_stream(far(7).as_bytes()), None);
        assert_eq!(stated_in_stream(OLLAMA.as_bytes()), None);
        assert_eq!(stated_in_stream(b""), None);
    }

    /// A reply read as from a server that doesn't charge.
    fn read_reply(method: &str, path: &str, bytes: usize, body: &[u8], at: i64) -> Option<Call> {
        read_paid(None, method, path, bytes, body, at)
    }

    /// A reply read as from `provider`'s server.
    fn read_paid(
        provider: Option<Provider>,
        method: &str,
        path: &str,
        bytes: usize,
        body: &[u8],
        at: i64,
    ) -> Option<Call> {
        super::read_reply(
            &Asked {
                method,
                path,
                bytes,
                provider,
                model: None,
                most: None,
                later: &|| None,
            },
            body,
            at,
        )
    }

    /// A kept call's tokens read and written, its cache's (read, written,
    /// written for longer), its cost and whether it was unlisted.
    type Kept = (
        Option<u64>,
        Option<u64>,
        [Option<u64>; 3],
        Option<u64>,
        bool,
    );

    /// A reply that names no model, as an empty one may not, is priced at
    /// the model its call asked for, the broker's own and a relay's alike
    /// (#1047). One that names a model is priced at that one, and one whose
    /// call asked for none as a model the list doesn't have.
    #[test]
    fn a_reply_that_names_no_model_is_priced_at_the_one_asked_for() {
        const USAGE: &str = r#""usage":{"input_tokens":1000000,"output_tokens":1000000}"#;
        let used = Used {
            input: 1_000_000,
            output: 1_000_000,
            ..Used::default()
        };
        let listed = |model| {
            let cost = prices::priced(Provider::OpenAi, model, &used);
            assert!(!cost.unlisted, "{model}");
            cost.micro_usd
        };
        let (terra, luna) = (listed("gpt-6.1-terra"), listed("gpt-6-luna"));
        let dearest = prices::dearest(Provider::OpenAi, &used).micro_usd;
        assert!(luna < terra && terra < dearest);
        for (asked, named, model, cost) in [
            ("\"gpt-6.1-terra\"", "", "gpt-6.1-terra", terra),
            (
                "\"gpt-6.1-terra\"",
                "\"model\":\"\",",
                "gpt-6.1-terra",
                terra,
            ),
            (
                "\"gpt-6.1-terra\"",
                "\"model\":null,",
                "gpt-6.1-terra",
                terra,
            ),
            (
                "\"gpt-6.1-terra\"",
                "\"model\":\"gpt-6-luna\",",
                "gpt-6-luna",
                luna,
            ),
            ("\"gpt-6.1-terra \"", "", UNNAMED, dearest),
            ("7", "", UNNAMED, dearest),
        ] {
            let body = format!("{{\"model\":{asked},\"stream\":true}}");
            let answer = format!("{{{named}{USAGE}}}");
            let sent = Sent::of(
                "api.openai.com:443",
                "POST",
                "/v1/responses",
                body.as_bytes(),
            )
            .unwrap();
            let relayed = relayed(
                &sent,
                Answer::Whole {
                    status: 200,
                    body: Some(answer.as_bytes()),
                    length: answer.len(),
                    events: 0,
                },
                NOW,
            )
            .unwrap();
            let dir = scratch("names-none");
            let asking = EgressRequest {
                destination: String::from("api.openai.com:443"),
                body: body.clone().into_bytes(),
                ..request("/v1/responses")
            };
            count(&dir, &asking, &reply(200, &answer), NOW);
            let counted = calls(&dir, "2026-11-03");
            let _ = std::fs::remove_dir_all(&dir);
            for call in [vec![relayed], counted] {
                let [call] = call.as_slice() else {
                    unreachable!("one call: {call:?}");
                };
                assert_eq!(
                    (call.model.as_str(), call.cost, call.unlisted),
                    (model, Some(cost), model == UNNAMED),
                    "{body} {answer}"
                );
            }
        }
        // A stream that came to nothing, as it was seen.
        let body = br#"{"model":"gpt-6.1-terra","stream":true,"max_output_tokens":400}"#;
        let sent = Sent::of("api.openai.com:443", "POST", "/v1/responses", body).unwrap();
        let empty = b"data: [DONE]\n\n";
        let call = relayed(
            &sent,
            Answer::Whole {
                status: 200,
                body: Some(empty),
                length: empty.len(),
                events: 0,
            },
            NOW,
        )
        .unwrap();
        assert_eq!(
            (call.model.as_str(), call.output, call.unlisted),
            ("gpt-6.1-terra", Some(400), false)
        );
        let cut = relayed(&sent, Answer::Cut { events: 0 }, NOW).unwrap();
        assert_eq!(call.cost, cut.cost);
    }

    /// A tool call whose input isn't JSON: the stream won't go back
    /// together, though its usage is there.
    const BROKEN: &str = r#"data: {"type":"message_start","message":{"model":"claude-opus-5-5","content":[],"usage":{"input_tokens":9,"output_tokens":1}}}

data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"run","input":{}}}

data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}

data: {"type":"content_block_stop","index":0}

data: {"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":7}}

data: {"type":"message_stop"}

"#;

    /// A stream its provider failed partway, what it wrote unsaid: its
    /// start says one token so far. Two events.
    const FAILED: &str = r#"data: {"type":"message_start","message":{"model":"claude-opus-5-5","content":[],"usage":{"input_tokens":11,"output_tokens":1}}}

data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}

"#;

    /// A reply with a number past any JSON number read: none of it reads.
    const ODD: &str = r#"{"model":"claude-opus-5-5","content":[1e999],"usage":{"input_tokens":9,"output_tokens":7}}"#;

    /// What `body`, sent to `destination`, answered whole with `answer`, is
    /// counted as reading, writing and costing: the same by the broker, which
    /// tells its session of a model call's tokens, as by a relay.
    fn counted_as(
        destination: &str,
        path: &str,
        body: &str,
        answer: &str,
    ) -> (Option<u64>, Option<u64>, Option<u64>) {
        let sent = Sent::of(destination, "POST", path, body.as_bytes()).unwrap();
        let whole = Answer::Whole {
            status: 200,
            body: Some(answer.as_bytes()),
            length: answer.len(),
            events: 0,
        };
        let call = relayed(&sent, whole, NOW).unwrap();
        // Its own directory: tests that run at once share the process.
        let dir = scratch(&format!("counted-as-{:?}", std::thread::current().id()));
        let asking = EgressRequest {
            destination: destination.to_owned(),
            body: body.as_bytes().to_vec(),
            ..request(path)
        };
        let told = count(&dir, &asking, &reply(200, answer), NOW);
        let kept = calls(&dir, "2026-11-03");
        let _ = std::fs::remove_dir_all(&dir);
        // What a run counts of its cache isn't kept: what was cached is.
        let on_disk = Call {
            cached: 0,
            ..call.clone()
        };
        assert_eq!(kept, [on_disk], "{destination} {answer}");
        let tokens = is_model_call("POST", path).then_some((call.input, call.output));
        assert_eq!(told, tokens, "{destination} {answer}");
        assert!(!call.cut, "{destination} {answer}");
        (call.input, call.output, call.cost)
    }

    /// A paid reply whose tokens can't be read, streamed or not, is counted
    /// at the most its provider held it to writing, as a call cut off is,
    /// or at what came when that's more.
    #[test]
    fn a_paid_reply_that_cant_be_read_is_counted_at_the_most_it_was_held_to() {
        // 44 bytes, so 15 tokens, at $4 a million in and $20 out.
        let asked = r#"{"model":"claude-opus-5-5","max_tokens":400}"#;
        let read = |body, answer| counted_as("api.anthropic.com:443", "/v1/messages", body, answer);
        let most = (Some(15), Some(400), Some(60 + 8_000));
        for answer in [ODD, "", "data: [DONE]\n\n"] {
            assert_eq!(read(asked, answer), most, "{answer}");
        }
        // Only what it wrote is missing.
        assert_eq!(read(asked, FAILED), (Some(11), Some(400), Some(44 + 8_000)));
        let half = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":9}}"#;
        assert_eq!(read(asked, half), (Some(9), Some(400), Some(36 + 8_000)));
        // More came than that: 3,000 bytes, so 1,000 tokens, or 500 events.
        let long = format!("{:<3000}", "{}");
        assert_eq!(
            read(asked, &long),
            (Some(15), Some(1_000), Some(60 + 20_000))
        );
        let many = "data: {\"type\":\"ping\"}\n\n".repeat(500);
        assert_eq!(read(asked, &many), (Some(15), Some(500), Some(60 + 10_000)));
        // A most past any model's is counted at that.
        let past = r#"{"model":"claude-opus-5-5","max_tokens":9000000}"#;
        assert_eq!(read(past, FAILED).1, Some(MOST_WRITTEN));
        // Held to none, it's priced as a model off the list, at the dearest:
        // $10 a million in and $50 out. Two events; 27 bytes, so 9 tokens,
        // and 52 bytes, so 18.
        let misbound = r#"{"model":"a","max_tokens":"x","max_output_tokens":4}"#;
        assert_eq!(
            read(r#"{"model":"claude-opus-5-5"}"#, FAILED),
            (Some(9), Some(2), Some(90 + 100))
        );
        assert_eq!(
            read(misbound, "data: [DONE]\n\n"),
            (Some(18), Some(0), Some(180))
        );
    }

    /// A stream that won't go back together is counted at the usage its
    /// events say, in each provider's words, at the tier and the cost they
    /// say.
    #[test]
    fn a_stream_that_wont_go_back_together_is_counted_at_the_usage_it_says() {
        let asked = r#"{"model":"claude-opus-5-5","max_tokens":400}"#;
        let messages = "/v1/messages";
        assert_eq!(
            counted_as("api.anthropic.com:443", messages, asked, BROKEN),
            (Some(9), Some(7), Some(36 + 140))
        );
        assert_eq!(
            counted_as("localhost:11434", messages, asked, BROKEN),
            (Some(9), Some(7), None)
        );
        // gpt-6-luna, 100,000 in: $0.01, and twice that at Fast.
        let responses = concat!(
            r#"data: {"type":"response.created","response":{"model":"gpt-6-luna","service_tier":"auto","usage":null}}"#,
            "\r\n\r\n",
            r#"data: {"type":"response.failed","response":{"model":"gpt-6-luna","service_tier":"fast","usage":{"input_tokens":100000,"output_tokens":0}}}"#,
            "\r\n\r\n",
        );
        assert_eq!(
            counted_as("api.openai.com:443", "/v1/responses", "{}", responses),
            (Some(100_000), Some(0), Some(20_000))
        );
        let chat = concat!(
            r#"data: {"model":"meta/some-model","choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0.0123456}}"#,
            "\n\n",
            r#"data: {"choices":[],"error":{"code":502,"message":"Bad gateway"}}"#,
            "\n\n",
        );
        assert_eq!(
            counted_as("openrouter.ai:443", "/api/v1/chat/completions", "{}", chat),
            (Some(1_000), Some(50), Some(12_346))
        );
    }

    /// A stream that won't go back together isn't counted down by a later
    /// event, nor taken to have written what it said as it started; its
    /// tier is the last it says, if it says one.
    #[test]
    fn a_stream_that_wont_go_back_together_cant_count_itself_down() {
        let claude = r#"{"model":"claude-opus-5-5"}"#;
        let down = concat!(
            r#"data: {"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":200,"cache_read_input_tokens":100,"output_tokens":1}}}"#,
            "\n\n",
            r#"data: {"type":"message_delta","delta":{},"usage":{"output_tokens":5}}"#,
            "

",
            r#"data: {"type":"message_delta","delta":{},"usage":{"input_tokens":null,"cache_read_input_tokens":0,"output_tokens":7}}"#,
            "\n\n",
            r#"data: {"type":"error","error":{"type":"api_error","message":"x"}}"#,
            "\n\n",
        );
        // 200 at $4 a million, 100 read from the cache at $0.20, 7 at $20.
        assert_eq!(
            counted_as("api.anthropic.com:443", "/v1/messages", claude, down),
            (Some(300), Some(7), Some(800 + 20 + 140))
        );
        let openai = |body, tier: &str, usage: &str, end: &str| {
            let stream = format!(
                r#"data: {{"type":"response.created","response":{{"model":"gpt-6-luna","service_tier":{tier},"usage":{usage}}}}}

data: {{"type":"response.failed","response":{{"model":"gpt-6-luna","service_tier":{end},"usage":null}}}}

"#
            );
            counted_as("api.openai.com:443", "/v1/responses", body, &stream)
        };
        // Nothing written as it starts isn't nothing written: 2 events.
        let zero = r#"{"input_tokens":0,"output_tokens":0}"#;
        assert_eq!(openai("{}", "null", zero, "null").1, Some(2));
        // Held to a most, so it's priced at the tier it says: Fast, twice.
        let held = r#"{"model":"gpt-6-luna","max_output_tokens":100000}"#;
        assert_eq!(
            openai(held, "null", zero, "null"),
            openai(held, "null", "null", "null")
        );
        let cost = |tier, end| openai(held, tier, "null", end).2.unwrap();
        let standard = cost(r#""default""#, "null");
        for (tier, end) in [("null", "null"), (r#""auto""#, "null")] {
            assert_eq!(cost(tier, end), standard, "{tier} {end}");
        }
        let fast = cost(r#""auto""#, r#""fast""#);
        assert_eq!(cost(r#""fast""#, "null"), fast);
        assert_eq!(cost(r#""fast""#, r#""auto""#), fast);
        assert!(fast > standard && fast <= standard * 2, "{fast} {standard}");
    }

    /// A paid reply that says its tokens is counted at those, though they're
    /// fewer than its most, and an embedding as writing nothing. Through
    /// `OpenRouter`, which doesn't answer a call itself, a most isn't held
    /// to; a server that bills nothing is counted at what came.
    #[test]
    fn only_a_reply_held_to_a_most_is_counted_at_it() {
        let asked = r#"{"model":"claude-opus-5-5","max_tokens":400}"#;
        let said = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":9,"output_tokens":7}}"#;
        let anthropic = "api.anthropic.com:443";
        assert_eq!(
            counted_as(anthropic, "/v1/messages", asked, said),
            (Some(9), Some(7), Some(36 + 140))
        );
        // Never at a price it might pass: its model, unread, is off the list.
        let embedding = r#"{"model":"text-embedding-3-small","max_tokens":400}"#;
        let embed = |answer| counted_as("api.openai.com:443", "/v1/embeddings", embedding, answer);
        let (read, wrote, dearest) = embed(ODD);
        assert_eq!((read, wrote), (None, Some(0)));
        // 17 tokens, at $60 a million; at its own price, $0.02.
        assert_eq!(dearest, Some(17 * 60));
        let unnamed = r#"{"usage":{"prompt_tokens":1000000}}"#;
        assert_eq!(embed(unnamed), (Some(1_000_000), Some(0), Some(20_000)));
        // 54 bytes, so 18 tokens, at the dearest: $60 a million in, $270 out.
        let routed = r#"{"model":"anthropic/claude-opus-5.5","max_tokens":400}"#;
        let (openrouter, chat) = ("openrouter.ai:443", "/api/v1/chat/completions");
        assert_eq!(
            counted_as(openrouter, chat, routed, FAILED),
            (Some(18), Some(2), Some(1_080 + 540))
        );
        let local = "localhost:11434";
        assert_eq!(
            counted_as(local, "/v1/messages", asked, FAILED),
            (Some(15), Some(2), None)
        );
        assert_eq!(
            counted_as(local, "/v1/messages", asked, ODD),
            (None, None, None)
        );
    }

    /// What a call to `provider` answered with `body` is kept as.
    fn kept(provider: Provider, path: &str, body: &str) -> Kept {
        let call = read_paid(Some(provider), "POST", path, 3000, body.as_bytes(), NOW).unwrap();
        (
            call.input,
            call.output,
            [call.cache_read, call.cache_write, call.cache_write_long],
            call.cost,
            call.unlisted,
        )
    }

    /// Each provider's cache counts are read in its own words, and the
    /// input stays what it was: all the prompt's tokens, the cached in.
    /// What isn't said is none, priced at the full input price.
    #[test]
    fn each_providers_cache_is_read_apart_and_priced() {
        // Anthropic: the cache counted apart, its hour's writes said apart.
        // Opus 5.5: 100 at $4, 1000 read at $0.20, 30 written for 5
        // minutes at $5, 20 for an hour at $8, 10 written at $20:
        // 400 + 200 + 150 + 160 + 200 = 1,110 millionths.
        let anthropic = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":100,"cache_read_input_tokens":1000,"cache_creation_input_tokens":50,"cache_creation":{"ephemeral_5m_input_tokens":30,"ephemeral_1h_input_tokens":20},"output_tokens":10}}"#;
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", anthropic),
            (
                Some(1150),
                Some(10),
                [Some(1000), Some(30), Some(20)],
                Some(1110),
                false
            )
        );
        // Writes that don't say for how long are taken as the hour's.
        let unsaid = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":100,"cache_creation_input_tokens":50,"output_tokens":10}}"#;
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", unsaid),
            (
                Some(150),
                Some(10),
                [None, None, Some(50)],
                Some(400 + 400 + 200),
                false
            )
        );
        // The Responses API: the cache counted inside the input.
        // gpt-6.2-astra: 600 at $8, 300 read at $0.40, 100 written at
        // $10, 50 written at $40: 4,800 + 120 + 1,000 + 2,000.
        let responses = r#"{"model":"gpt-6.2-astra-2026-10-01","usage":{"input_tokens":1000,"input_tokens_details":{"cached_tokens":300,"cache_write_tokens":100},"output_tokens":50}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/responses", responses),
            (
                Some(1000),
                Some(50),
                [Some(300), Some(100), None],
                Some(7920),
                false
            )
        );
        // Chat completions: the same, under the prompt's details.
        let chat = r#"{"model":"gpt-6.2-astra","usage":{"prompt_tokens":1000,"prompt_tokens_details":{"cached_tokens":300,"cache_write_tokens":100},"completion_tokens":50}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/chat/completions", chat),
            (
                Some(1000),
                Some(50),
                [Some(300), Some(100), None],
                Some(7920),
                false
            )
        );
        // Nothing said of the cache: all of it at the input price.
        let plain = r#"{"model":"gpt-6.2-astra","usage":{"input_tokens":1000,"output_tokens":50}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/responses", plain),
            (
                Some(1000),
                Some(50),
                [None, None, None],
                Some(8000 + 2000),
                false
            )
        );
        // A cost the reply states is OpenRouter's word alone.
        let stating = r#"{"model":"gpt-6.2-astra","usage":{"input_tokens":1000,"output_tokens":50,"cost":0,"is_byok":false}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/responses", stating).3,
            Some(10_000)
        );
        // The same reply from a server that doesn't charge costs nothing,
        // but its cache is kept as said.
        let local = read_reply("POST", "/v1/responses", 0, responses.as_bytes(), NOW).unwrap();
        assert_eq!(
            (
                local.cache_read,
                local.cache_write,
                local.cost,
                local.unlisted
            ),
            (Some(300), Some(100), None, false)
        );
    }

    /// Anthropic's breakdown of its cache writes says which are kept for
    /// the hour; what it leaves unsaid is taken as the hour's, the dearer.
    #[test]
    fn an_anthropic_breakdown_says_which_writes_are_the_hours() {
        let unsaid = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":100,"cache_creation_input_tokens":50,"output_tokens":10}}"#;
        // A breakdown that's null is none; one that says only the 5
        // minutes' leaves the rest to the hour; one that says only the
        // hour's leaves the rest to the 5 minutes.
        let breakdown = |said: &str| {
            format!(
                r#"{{"model":"claude-opus-5-5","usage":{{"input_tokens":100,"cache_creation_input_tokens":50,"cache_creation":{said},"output_tokens":10}}}}"#
            )
        };
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", &breakdown("null")),
            kept(Provider::Anthropic, "/v1/messages", unsaid)
        );
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", &breakdown("{}")),
            kept(Provider::Anthropic, "/v1/messages", unsaid)
        );
        assert_eq!(
            kept(
                Provider::Anthropic,
                "/v1/messages",
                &breakdown(r#"{"ephemeral_5m_input_tokens":30}"#)
            ),
            (
                Some(150),
                Some(10),
                [None, Some(30), Some(20)],
                Some(400 + 150 + 160 + 200),
                false
            )
        );
        assert_eq!(
            kept(
                Provider::Anthropic,
                "/v1/messages",
                &breakdown(r#"{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":50}"#)
            ),
            (
                Some(150),
                Some(10),
                [None, Some(50), None],
                Some(400 + 250 + 200),
                false
            )
        );
    }

    /// A model the table doesn't list costs its provider's dearest, and
    /// is marked so: a missing price never makes a call free.
    #[test]
    fn an_unlisted_model_costs_its_providers_dearest() {
        let body = |model: &str| {
            format!(r#"{{"model":"{model}","usage":{{"input_tokens":1000,"output_tokens":100}}}}"#)
        };
        // OpenAI's dearest: $60 in, $270 out.
        assert_eq!(
            kept(Provider::OpenAi, "/v1/responses", &body("gpt-7")),
            (
                Some(1000),
                Some(100),
                [None; 3],
                Some(60_000 + 27_000),
                true
            )
        );
        // Anthropic's: $10 in, $50 out.
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", &body("claude-next")),
            (Some(1000), Some(100), [None; 3], Some(10_000 + 5_000), true)
        );
        // A reply that names no model is unlisted too.
        let unnamed = r#"{"usage":{"input_tokens":1000,"output_tokens":100}}"#;
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", unnamed).3,
            Some(15_000)
        );
    }

    /// An embedding counts what it read, and wrote nothing, however long
    /// its vectors; it's priced at its input price, `OpenRouter`'s at the
    /// cost it states. A local one is counted at no cost.
    #[test]
    fn an_embedding_counts_what_it_read_and_writes_nothing() {
        let vectors = format!("[{}]", vec!["0.0123"; 3000].join(","));
        let openai = format!(
            r#"{{"object":"list","data":[{{"index":0,"embedding":{vectors}}}],"model":"text-embedding-3-small","usage":{{"prompt_tokens":1000000,"total_tokens":1000000}}}}"#
        );
        assert_eq!(
            kept(Provider::OpenAi, "/v1/embeddings", &openai),
            (Some(1_000_000), Some(0), [None; 3], Some(20_000), false)
        );
        // One that says nothing of its usage: priced from what was sent,
        // 3,000 bytes as 1,000 tokens, never from its vectors.
        let silent =
            format!(r#"{{"data":[{{"embedding":{vectors}}}],"model":"text-embedding-3-large"}}"#);
        assert_eq!(
            kept(Provider::OpenAi, "/v1/embeddings", &silent),
            (None, Some(0), [None; 3], Some(130), false)
        );
        let path = "/api/v1/embeddings";
        let stated = r#"{"model":"openai/text-embedding-3-small","usage":{"prompt_tokens":1000,"total_tokens":1000,"cost":0.00002,"is_byok":false}}"#;
        assert_eq!(
            kept(Provider::OpenRouter, path, stated),
            (Some(1000), Some(0), [None; 3], Some(20), false)
        );
        let byok = r#"{"model":"google/gemini-embedding-001","usage":{"prompt_tokens":1000,"total_tokens":1000,"cost":0,"is_byok":true,"cost_details":{"upstream_inference_prompt_cost":0.00015,"upstream_inference_completions_cost":0,"upstream_inference_cost":0.00015}}}"#;
        assert_eq!(kept(Provider::OpenRouter, path, byok).3, Some(150));
        // Unsaid: the dearest input price, $60 a million; nothing written.
        let unsaid = r#"{"model":"qwen/qwen3-embedding-8b","usage":{"prompt_tokens":1000,"total_tokens":1000}}"#;
        let (.., cost, unlisted) = kept(Provider::OpenRouter, path, unsaid);
        assert_eq!((cost, unlisted), (Some(60_000), true));
        let local = read_reply("POST", "/v1/embeddings", 3000, openai.as_bytes(), NOW).unwrap();
        assert_eq!(
            (local.input, local.output, local.cost),
            (Some(1_000_000), Some(0), None)
        );
    }

    /// A counted call's tokens go back to the session only when it was a
    /// model call: an embedding is kept as the owner's usage alone.
    #[test]
    fn an_embedding_is_kept_but_isnt_the_sessions() {
        let dir = scratch("embedding-kept");
        let body =
            r#"{"model":"text-embedding-3-small","usage":{"prompt_tokens":40,"total_tokens":40}}"#;
        let mut asked = request("/v1/embeddings");
        asked.destination = String::from("api.openai.com:443");
        assert_eq!(count(&dir, &asked, &reply(200, body), NOW), None);
        let chat = r#"{"model":"gpt-6-luna","usage":{"prompt_tokens":40,"completion_tokens":2}}"#;
        let mut said = request("/v1/chat/completions");
        said.destination = String::from("api.openai.com:443");
        assert_eq!(
            count(&dir, &said, &reply(200, chat), NOW),
            Some((Some(40), Some(2)))
        );
        let report = report(&dir, NOW, Some("UTC"));
        let models: Vec<(&str, u32)> = report
            .models
            .iter()
            .map(|model| (model.model.as_str(), model.calls))
            .collect();
        assert!(
            models.contains(&("text-embedding-3-small", 1)),
            "{models:?}"
        );
        assert!(models.contains(&("gpt-6-luna", 1)), "{models:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A call the provider says ran at a dearer tier is priced at that
    /// tier: `OpenAI`'s Fast at twice its model's price and Ultrafast at
    /// six times, and one whose price isn't known at the dearest, marked
    /// so. One at the standard tier, or one that doesn't say, is priced at
    /// its own. `OpenRouter` states its own cost.
    #[test]
    fn a_dearer_tier_in_the_reply_is_priced_at_that_tier() {
        // gpt-6-luna, 100,000 in: $0.01 listed, $6 at the dearest.
        let reply = |tier: &str| {
            format!(
                r#"{{"model":"gpt-6-luna","service_tier":{tier},"usage":{{"prompt_tokens":100000,"completion_tokens":0}}}}"#
            )
        };
        for (tier, cost) in [
            (r#""fast""#, 20_000),
            (r#""priority""#, 20_000),
            (r#""ultrafast""#, 60_000),
        ] {
            assert_eq!(
                kept(Provider::OpenAi, "/v1/chat/completions", &reply(tier)),
                (Some(100_000), Some(0), [None; 3], Some(cost), false),
                "{tier}"
            );
        }
        for tier in [r#""scale""#, r#""auto""#, "null", "7"] {
            let (.., cost, unlisted) = kept(Provider::OpenAi, "/v1/chat/completions", &reply(tier));
            assert_eq!((cost, unlisted), (Some(36_000_000), true), "{tier}");
        }
        // The Responses API says it the same way: gpt-6.2-astra, 1,000 in
        // at $8, at Fast.
        let responses = r#"{"model":"gpt-6.2-astra","service_tier":"fast","usage":{"input_tokens":1000,"output_tokens":0}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/responses", responses).3,
            Some(16_000)
        );
        // A streamed reply says it in its chunks.
        let streamed = concat!(
            r#"data: {"model":"gpt-6.2-astra","service_tier":"fast","choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":"stop"}]}"#,
            "\n\n",
            r#"data: {"service_tier":"fast","choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":0}}"#,
            "\n\ndata: [DONE]\n\n",
        );
        assert_eq!(
            kept(Provider::OpenAi, "/v1/chat/completions", streamed).3,
            Some(16_000)
        );
        // The tier at its root is the one it ran at, whatever its usage says.
        let both = r#"{"model":"gpt-6.2-astra","service_tier":"default","usage":{"input_tokens":1000,"output_tokens":0,"service_tier":"priority"}}"#;
        assert_eq!(kept(Provider::OpenAi, "/v1/responses", both).3, Some(8_000));
        for tier in [r#""default""#, r#""flex""#] {
            assert_eq!(
                kept(Provider::OpenAi, "/v1/chat/completions", &reply(tier)),
                (Some(100_000), Some(0), [None; 3], Some(10_000), false),
                "{tier}"
            );
        }
        // One that doesn't say is the standard tier's.
        let unsaid =
            r#"{"model":"gpt-6-luna","usage":{"prompt_tokens":100000,"completion_tokens":0}}"#;
        assert_eq!(
            kept(Provider::OpenAi, "/v1/chat/completions", unsaid).3,
            Some(10_000)
        );
        // Anthropic says it in its usage: Opus 5.5, 1,000 in at $4.
        let anthropic = |tier: &str| {
            format!(
                r#"{{"model":"claude-opus-5-5","usage":{{"input_tokens":1000,"output_tokens":0,"service_tier":"{tier}"}}}}"#
            )
        };
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", &anthropic("standard")).3,
            Some(4_000)
        );
        let (.., cost, unlisted) =
            kept(Provider::Anthropic, "/v1/messages", &anthropic("priority"));
        assert!(unlisted);
        assert!(cost > Some(4_000), "{cost:?}");
        // OpenRouter echoes the tier it was asked for, and states its cost.
        let openrouter = r#"{"model":"openai/gpt-6-luna","service_tier":"auto","usage":{"prompt_tokens":1000,"completion_tokens":0,"cost":0.0001}}"#;
        assert_eq!(
            kept(Provider::OpenRouter, "/api/v1/chat/completions", openrouter).3,
            Some(100)
        );
        // A server that charges nothing is priced at nothing, whatever it says.
        let local = read_reply(
            "POST",
            "/v1/chat/completions",
            0,
            reply(r#""priority""#).as_bytes(),
            NOW,
        )
        .unwrap();
        assert_eq!(local.cost, None);
    }

    /// A call to one of `OpenAI`'s regional hosts is kept at a tenth more
    /// than its price.
    #[test]
    fn a_regional_call_is_kept_at_a_tenth_more() {
        let dir = scratch("regional");
        // gpt-6-luna: $0.10 a million in, short of its long price.
        let body = r#"{"model":"gpt-6-luna","usage":{"input_tokens":100000,"output_tokens":0}}"#;
        for destination in ["eu.api.openai.com:443", "api.openai.com:443"] {
            let mut asked = request("/v1/responses");
            asked.destination = destination.to_owned();
            assert!(count(&dir, &asked, &reply(200, body), NOW).is_some());
        }
        // At Fast, twice that, and a tenth more again.
        let fast = r#"{"model":"gpt-6-luna","service_tier":"fast","usage":{"input_tokens":100000,"output_tokens":0}}"#;
        let mut asked = request("/v1/responses");
        asked.destination = String::from("eu.api.openai.com:443");
        assert!(count(&dir, &asked, &reply(200, fast), NOW).is_some());
        let today = std::fs::read_to_string(dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 1).concat()
        )))
        .unwrap();
        assert!(
            today.contains(r#""cost":11000}"#)
                && today.contains(r#""cost":10000}"#)
                && today.contains(r#""cost":22000}"#),
            "{today}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A paid call whose reply says nothing of its usage is priced from
    /// what was sent and what came back, though its tokens stay unsaid.
    #[test]
    fn a_paid_call_that_reports_nothing_is_priced_from_its_bytes() {
        // 3,000 bytes sent are 1,000 tokens; the reply's 64 bytes are 22.
        let silent = r#"{"model":"claude-opus-5-5","content":[],"x":"0123456789"}"#;
        let body = format!("{silent:<64}");
        assert_eq!(body.len(), 64);
        assert_eq!(
            kept(Provider::Anthropic, "/v1/messages", &body),
            (None, None, [None; 3], Some(4_000 + 440), false)
        );
    }

    /// A paid call cut off after it was sent whole is counted from what it
    /// sent and the events its stream got to, at the model it asked for,
    /// and marked cut (WO-066). One to a server that doesn't charge is
    /// counted in tokens alone; one that isn't counted, not at all.
    #[test]
    fn a_paid_call_cut_off_is_counted_from_what_it_sent() {
        // claude-opus-5-5: $4 a million in, $20 out. 3,000 bytes sent are
        // 1,000 tokens. Each streams, so it's counted at its events.
        let body = format!(
            "{:<3000}",
            r#"{"model":"claude-opus-5-5","messages":[],"stream":true}"#
        );
        let cut_to = |destination: &str, path: &str, body: &str, events: u64| {
            Sent::of(destination, "POST", path, body.as_bytes())
                .map(|sent| cut_call(&sent, events, NOW, true))
        };
        let call = cut_to("api.anthropic.com:443", "/v1/messages", &body, 50).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output),
            ("claude-opus-5-5", Some(1_000), Some(50))
        );
        assert_eq!(
            (call.cost, call.unlisted, call.cut),
            (Some(5_000), false, true)
        );
        // Not sent a byte back: what it read is billed.
        let call = cut_to("api.anthropic.com:443", "/v1/messages", &body, 0).unwrap();
        assert_eq!((call.output, call.cost), (Some(0), Some(4_000)));
        // A model off the list, or none named, at the dearest, marked.
        let off = format!(
            "{:<3000}",
            r#"{"model":"claude-unknown","messages":[],"stream":true}"#
        );
        let call = cut_to("api.anthropic.com:443", "/v1/messages", &off, 0).unwrap();
        assert!(call.unlisted && call.cost.is_some_and(|cost| cost > 4_000));
        let call = cut_to("api.anthropic.com:443", "/v1/messages", "not json", 0).unwrap();
        assert_eq!((call.model.as_str(), call.unlisted), (UNNAMED, true));
        // An embedding writes nothing, whatever came; a regional host
        // costs a tenth more.
        let embed = format!(
            "{:<3000}",
            r#"{"model":"text-embedding-3-small","input":["a"]}"#
        );
        let call = cut_to("api.openai.com:443", "/v1/embeddings", &embed, 9).unwrap();
        assert_eq!((call.output, call.cost), (Some(0), Some(20)));
        let call = cut_to("eu.api.openai.com:443", "/v1/embeddings", &embed, 9).unwrap();
        assert_eq!(call.cost, Some(22));
        // OpenRouter's, at the model it asked for.
        let free = format!(
            "{:<3000}",
            r#"{"model":"nvidia/nemotron-3.5-super-vl:free"}"#
        );
        let call = cut_to("openrouter.ai:443", "/api/v1/chat/completions", &free, 50).unwrap();
        assert_eq!((call.cost, call.unlisted), (Some(0), false));
        let routed = format!(
            "{:<3000}",
            r#"{"model":"anthropic/claude-opus-5.5","stream":true}"#
        );
        let call = cut_to("openrouter.ai:443", "/api/v1/chat/completions", &routed, 50).unwrap();
        assert_eq!((call.cost, call.unlisted), (Some(5_000), false));
        // A server that doesn't charge: its tokens, at no cost, so the
        // token limits hold it.
        let call = cut_to("localhost:11434", "/v1/chat/completions", &body, 5).unwrap();
        assert_eq!(
            (call.input, call.output, call.cost, call.cut),
            (Some(1_000), Some(5), None, true)
        );
        // A call that isn't counted.
        assert_eq!(cut_to("api.openai.com:443", "/v1/models", &body, 5), None);
        assert_eq!(
            Sent::of(
                "api.anthropic.com:443",
                "GET",
                "/v1/messages",
                body.as_bytes()
            ),
            None
        );
        // Kept in the day's file, marked.
        let dir = scratch("cut");
        let mut asked = request("/v1/messages");
        asked.destination = String::from("api.anthropic.com:443");
        asked.body = body.into_bytes();
        assert_eq!(
            count_cut(&dir, &asked, 50, NOW, true, &|| None, None),
            Some((1_000, 50))
        );
        assert_eq!(
            count_cut(
                &dir,
                &request("/v1/messages"),
                50,
                NOW,
                true,
                &|| None,
                None
            ),
            Some((0, 50))
        );
        // An embedding is kept, but isn't a model call's tokens.
        let mut embedding = request("/v1/embeddings");
        embedding.destination = String::from("api.openai.com:443");
        embedding.body = embed.into_bytes();
        assert_eq!(
            count_cut(&dir, &embedding, 9, NOW, true, &|| None, None),
            None
        );
        let today = std::fs::read_to_string(dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 1).concat()
        )))
        .unwrap();
        assert_eq!(today.lines().count(), 3, "{today}");
        assert!(today.contains(r#""cost":5000,"cut":true}"#), "{today}");
        assert!(today.contains(r#""in":0,"out":50,"cut":true}"#), "{today}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `OpenRouter`'s call counts at the cost its reply states, with the
    /// provider's own bill when it ran on the owner's key; one that
    /// doesn't state it is priced at the dearest the table lists.
    #[test]
    fn an_openrouter_call_counts_at_its_stated_cost() {
        let path = "/api/v1/chat/completions";
        let stated = r#"{"model":"openai/gpt-6.2-astra","usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0.0123456,"is_byok":false}}"#;
        assert_eq!(kept(Provider::OpenRouter, path, stated).3, Some(12_346));
        let byok = r#"{"model":"anthropic/claude-opus-5-5","usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0.0005,"is_byok":true,"cost_details":{"upstream_inference_cost":0.0105}}}"#;
        assert_eq!(kept(Provider::OpenRouter, path, byok).3, Some(11_000));
        let free = r#"{"model":"nvidia/nemotron-3.5-super-vl:free","usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0,"is_byok":false}}"#;
        assert_eq!(
            kept(Provider::OpenRouter, path, free),
            (Some(1000), Some(50), [None; 3], Some(0), false)
        );
        // Unsaid: at the model it names (WO-066), OpenAI's at OpenAI's
        // list, a free one at nothing, any other at the dearest of both
        // providers', $60 in and $270 out.
        let used = Used {
            input: 1000,
            output: 50,
            ..Used::default()
        };
        let unsaid = r#"{"model":"openai/gpt-6.2-astra","usage":{"prompt_tokens":1000,"completion_tokens":50}}"#;
        let (.., cost, unlisted) = kept(Provider::OpenRouter, path, unsaid);
        let listed = prices::priced(Provider::OpenAi, "gpt-6.2-astra", &used);
        assert!(!listed.unlisted);
        assert_eq!((cost, unlisted), (Some(listed.micro_usd), false));
        let free = r#"{"model":"nvidia/nemotron-3.5-super-vl:free","usage":{"prompt_tokens":1000,"completion_tokens":50}}"#;
        assert_eq!(kept(Provider::OpenRouter, path, free).3, Some(0));
        let other =
            r#"{"model":"meta/some-model","usage":{"prompt_tokens":1000,"completion_tokens":50}}"#;
        let (.., cost, unlisted) = kept(Provider::OpenRouter, path, other);
        assert_eq!((cost, unlisted), (Some(60_000 + 13_500), true));
        // A BYOK call that doesn't state the provider's bill isn't taken
        // at OpenRouter's fee alone.
        let byok_unsaid = r#"{"model":"m","usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0.0005,"is_byok":true}}"#;
        assert_eq!(
            kept(Provider::OpenRouter, path, byok_unsaid).3,
            Some(73_500)
        );
        // Its recorded stream: the same, from its last event.
        let streamed =
            include_bytes!("../../hatchling-model/src/fixtures/openrouter-responses-answer.sse");
        let call = read_paid(
            Some(Provider::OpenRouter),
            "POST",
            "/api/v1/responses",
            3000,
            streamed,
            NOW,
        )
        .unwrap();
        assert_eq!(
            (call.input, call.output, call.cost, call.unlisted),
            (Some(389), Some(145), Some(0), false)
        );
    }

    /// Counts `body`, the answer to a call for `model` at `destination`,
    /// with `id` in its headers, where an ask about its cost is `told`: the
    /// id it was asked by, if it was, and each model's count.
    fn asked_about(
        destination: &str,
        model: &str,
        (status, body): (u16, &str),
        id: Option<&str>,
        told: Option<u64>,
    ) -> (Option<String>, Vec<(String, u64, bool)>) {
        static EACH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let each = EACH.fetch_add(1, Ordering::SeqCst);
        let dir = scratch(&format!("asked-{each}"));
        let request = EgressRequest {
            destination: destination.to_owned(),
            body: format!(
                "{:<3000}",
                format!(r#"{{"model":"{model}","stream":true}}"#)
            )
            .into_bytes(),
            ..request("/api/v1/chat/completions")
        };
        let mut response = reply(status, body);
        response.headers = id
            .map(|id| (String::from("X-Generation-Id"), id.to_owned()))
            .into_iter()
            .collect();
        let asked = std::cell::RefCell::new(None);
        count_asking(&dir, &request, &response, NOW, &|id| {
            *asked.borrow_mut() = Some(id.to_owned());
            told.map(|micro_usd| Told {
                micro_usd,
                wrote: None,
            })
        });
        let counted = report(&dir, NOW, None)
            .models
            .into_iter()
            .map(|model| (model.model, model.cost_micro_usd, model.unlisted))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        (asked.into_inner(), counted)
    }

    /// What an `OpenRouter` call cost is asked, by the id its answer's
    /// headers give, only when its reply doesn't say: what's told is what's
    /// counted, for the model it asked for, and an ask not answered counts
    /// it as before. A free model's is never asked (#1054).
    #[test]
    fn an_openrouter_reply_that_doesnt_say_its_cost_is_asked_about() {
        let cut = (
            200,
            "data: {\"id\":\"gen-2\",\"model\":\"meta/m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\"}}]}\n\n",
        );
        let unsaid = (
            200,
            r#"{"model":"meta/n","usage":{"prompt_tokens":1000,"completion_tokens":1}}"#,
        );
        let said = (
            200,
            r#"{"model":"meta/m","usage":{"prompt_tokens":1000,"completion_tokens":50,"cost":0.0005}}"#,
        );
        let failed = (500, cut.1);
        let openrouter = "openrouter.ai:443";
        let id = Some("gen-1");
        // 3,000 bytes are 1,000 tokens at the dearest $60 a million, and an
        // event a token at $270.
        let guessed = 60_000 + 270;
        for (model, answer, id, told, asked_by, counted) in [
            // Asked, and told.
            (
                "meta/m",
                cut,
                id,
                Some(903),
                id,
                Some(("meta/m", 903, false)),
            ),
            ("meta/m", cut, id, Some(0), id, Some(("meta/m", 0, false))),
            (
                "meta/m",
                unsaid,
                id,
                Some(903),
                id,
                Some(("meta/n", 903, false)),
            ),
            // Asked, and not told.
            ("meta/m", cut, id, None, id, Some((UNNAMED, guessed, true))),
            // Its headers give no id: the one in its body isn't asked by.
            (
                "meta/m",
                cut,
                None,
                Some(903),
                None,
                Some((UNNAMED, guessed, true)),
            ),
            // It says, or costs nothing, or wasn't answered.
            (
                "meta/m",
                said,
                id,
                Some(903),
                None,
                Some(("meta/m", 500, false)),
            ),
            (
                "meta/m:free",
                cut,
                id,
                Some(903),
                None,
                Some(("meta/m:free", 0, false)),
            ),
            ("meta/m", failed, id, Some(903), None, None),
        ] {
            let got = asked_about(openrouter, model, answer, id, told);
            let counted = counted.map(|(model, cost, unlisted)| (model.to_owned(), cost, unlisted));
            let want = (asked_by.map(str::to_owned), Vec::from_iter(counted));
            assert_eq!(got, want, "{model} {answer:?} {id:?} {told:?}");
        }
        // A call to any other provider isn't asked about, and one that
        // names no model is free nowhere else.
        let (asked, counted) = asked_about("api.openai.com:443", "m:free", cut, id, Some(0));
        assert_eq!(asked, None);
        assert!(counted.iter().all(|(_, cost, _)| *cost > 0), "{counted:?}");
    }

    /// A call to a model `OpenRouter` lists is held and counted at what it
    /// lists, in place of the dearest there is (#1054).
    #[test]
    fn a_call_is_held_and_counted_at_the_price_openrouter_lists() {
        // Written, the dearest way, 4 a token; 65,536 at most.
        let price = Offered {
            read: 2_000_000,
            written: 4_000_000,
            call: 5,
            most: 65_536,
        };
        let sent = |body: &str| {
            let body = format!("{body:<3000}");
            let path = "/api/v1/chat/completions";
            Sent::of("openrouter.ai:443", "POST", path, body.as_bytes()).unwrap()
        };
        let kept = |call: &Call| (call.output.unwrap(), call.cost.unwrap(), call.unlisted);
        let streams = r#"{"model":"qwen/a","stream":true}"#;
        // Before: a million tokens, at the dearest there is.
        let before = kept(&sent(streams).estimate(NOW));
        assert_eq!(before, (MOST_WRITTEN, 283_175_520, true));
        // In flight: each byte it sends, the most it writes, and the call.
        let priced = |body: &str| sent(body).priced_at(Some(price));
        let most = (65_536, 6_000 + 4 * 65_536 + 5, false);
        assert_eq!(kept(&priced(streams).estimate(NOW)), most);
        // Its answer doesn't begin, takes too long, or breaks off.
        assert_eq!(kept(&cut_call(&priced(streams), 7, NOW, false)), most);
        // Stopped: what it had got to.
        let stopped = kept(&cut_call(&priced(streams), 7, NOW, true));
        assert_eq!(stopped, (7, 6_000 + 4 * 7 + 5, false));
        // It says the most it may write; one that says more than any
        // model writes is held to that.
        let says = r#"{"model":"qwen/a","stream":true,"max_tokens":100}"#;
        let held = kept(&priced(says).estimate(NOW));
        assert_eq!(held, (100, 6_000 + 4 * 100 + 5, false));
        let boundless = Offered {
            most: u64::MAX,
            ..price
        };
        let held = sent(streams).priced_at(Some(boundless)).estimate(NOW);
        assert_eq!(held.output, Some(MOST_WRITTEN));
        // Kept so.
        let dir = scratch("offered");
        let request = EgressRequest {
            destination: String::from("openrouter.ai:443"),
            body: format!("{streams:<3000}").into_bytes(),
            ..request("/api/v1/chat/completions")
        };
        let counted = count_cut(&dir, &request, 7, NOW, true, &|| None, Some(price));
        let day = std::fs::read_to_string(today(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(counted, Some((1_000, 7)));
        let call: Call = serde_json::from_str(day.trim()).unwrap();
        assert_eq!(kept(&call), stopped);
    }

    /// A call for `model` at `destination`, cut off at 7 events, where an
    /// ask about its cost is `told`: whether it was asked, and the tokens
    /// written, cost and whether unlisted it's kept at.
    fn failed_partway(
        (destination, model): (&str, &str),
        run_ended: bool,
        told: Option<Told>,
    ) -> (bool, u64, u64, bool) {
        static EACH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = scratch(&format!("partway-{}", EACH.fetch_add(1, Ordering::SeqCst)));
        let body = format!(r#"{{"model":"{model}","stream":true}}"#);
        let request = EgressRequest {
            destination: destination.to_owned(),
            body: format!("{body:<3000}").into_bytes(),
            ..request("/api/v1/chat/completions")
        };
        let asked = std::cell::Cell::new(false);
        let ask = || {
            asked.set(true);
            told
        };
        let counted = count_cut(&dir, &request, 7, NOW, run_ended, &ask, None);
        let day = std::fs::read_to_string(today(&dir)).unwrap();
        let call: Call = serde_json::from_str(day.trim()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(call.cut);
        assert_eq!(counted, Some((1_000, call.output.unwrap())));
        let (tokens, cost) = (call.output.unwrap(), call.cost.unwrap_or(0));
        (asked.get(), tokens, cost, call.unlisted)
    }

    /// What an `OpenRouter` call that failed partway cost is asked, and
    /// what's told is counted, its tokens too: not one its run's end cut, a
    /// free model's, or another provider's. With none told it's counted at
    /// the most it may have been (#1054).
    #[test]
    fn an_openrouter_call_that_failed_partway_is_asked_about() {
        let told = |wrote| {
            let micro_usd = 903;
            Some(Told { micro_usd, wrote })
        };
        let (paid, free) = (("openrouter.ai:443", "m"), ("openrouter.ai:443", "m:free"));
        let (local, openai) = (("localhost:11434", "m"), ("api.openai.com:443", "m"));
        let most = MOST_WRITTEN;
        // 1,000 tokens sent at the dearest $60 a million, and those written
        // at $270.
        let dearest = |tokens| 60_000 + tokens * 270;
        for (call, run_ended, told, kept) in [
            (paid, false, told(Some(50)), (true, 50, 903, false)),
            // Fewer than came isn't taken, and none said is the most.
            (paid, false, told(Some(5)), (true, 7, 903, false)),
            (paid, false, told(None), (true, most, 903, false)),
            (paid, false, None, (true, most, dearest(most), true)),
            (paid, true, told(Some(50)), (false, 7, dearest(7), true)),
            (free, false, told(Some(50)), (false, 7, 0, false)),
            (local, false, told(Some(50)), (false, 7, 0, false)),
        ] {
            let case = format!("{call:?} {run_ended} {told:?}");
            assert_eq!(failed_partway(call, run_ended, told), kept, "{case}");
        }
        let (asked, _, cost, _) = failed_partway(openai, false, told(Some(50)));
        assert!(!asked && cost > 903, "{cost}");
    }

    /// A call's cost goes into the day's file as worked out then, and the
    /// report adds it up by day and model; a line from before costs were
    /// counted reads as costing nothing.
    #[test]
    fn costs_are_kept_and_reported_by_day_and_model() {
        let dir = scratch("costs");
        let paid = |destination: &str, body: &str, at: i64| {
            let mut asked = request("/v1/messages");
            asked.destination = destination.to_owned();
            count(&dir, &asked, &reply(200, body), at)
        };
        let opus =
            r#"{"model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":100}}"#;
        let next = r#"{"model":"claude-next","usage":{"input_tokens":1000,"output_tokens":100}}"#;
        assert!(paid("api.anthropic.com:443", opus, NOW).is_some());
        assert!(paid("API.Anthropic.com.:443", opus, NOW - DAY).is_some());
        assert!(paid("api.anthropic.com:443", next, NOW).is_some());
        assert!(paid("localhost:11434", opus, NOW).is_some());
        // The same model through OpenRouter, which doesn't say its cost.
        assert!(paid("openrouter.ai:443", opus, NOW).is_some());
        let file = dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 1).concat()
        ));
        let today = std::fs::read_to_string(&file).unwrap();
        assert!(
            today.contains(r#""cost":6000"#) && today.contains(r#""cost":15000,"unlisted":true"#),
            "{today}"
        );
        // An older line, kept before costs.
        let mut older = OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(
            older,
            r#"{{"at":{NOW},"model":"claude-opus-5-5","in":5,"out":5}}"#
        )
        .unwrap();
        let report = report(&dir, NOW, Some("UTC"));
        assert_eq!(report.prices_of, prices::PRICES_OF);
        let costs: Vec<u64> = report.days.iter().map(|day| day.cost_micro_usd).collect();
        assert_eq!(costs.get(..2), Some(&[6_000 + 15_000 + 87_000, 6_000][..]));
        let models: Vec<(&str, u32, u64, bool)> = report
            .models
            .iter()
            .map(|model| {
                (
                    model.model.as_str(),
                    model.calls,
                    model.cost_micro_usd,
                    model.unlisted,
                )
            })
            .collect();
        assert_eq!(
            models,
            [
                ("claude-opus-5-5", 5, 99_000, true),
                ("claude-next", 1, 15_000, true)
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_vendors_counts_are_read() {
        let read = |body: &str| read_reply("POST", "/v1/chat/completions", 0, body.as_bytes(), NOW);
        let call = read(OLLAMA).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output, call.at),
            ("qwen3.5:9b", Some(1200), Some(300), NOW)
        );
        let anthropic = read(
            r#"{"model":"claude","usage":{"input_tokens":10,"cache_read_input_tokens":90,"cache_creation_input_tokens":5,"output_tokens":7}}"#,
        )
        .unwrap();
        assert_eq!((anthropic.input, anthropic.output), (Some(105), Some(7)));
        let silent = read(r#"{"model":"m"}"#).unwrap();
        assert_eq!((silent.input, silent.output), (None, None));
        let half = read(r#"{"model":"m","usage":{"completion_tokens":4}}"#).unwrap();
        assert_eq!((half.input, half.output), (None, Some(4)));
        let huge = read(&format!(
            r#"{{"model":"m","usage":{{"input_tokens":{max},"cache_read_input_tokens":{max}}}}}"#,
            max = u64::MAX
        ))
        .unwrap();
        assert_eq!(huge.input, Some(u64::MAX));
    }

    /// A streamed reply (WO-064) is counted from its last chunk's usage,
    /// as the reply it makes. One that leaves a count out, or won't go
    /// back together, is counted from what was sent: its request's bytes
    /// and its events. Neither a server nor a cell steps around the
    /// owner's limits by leaving them out.
    #[test]
    fn a_streamed_replys_counts_are_read() {
        let asked = 3001;
        let read =
            |body: &str| read_reply("POST", "/v1/chat/completions", asked, body.as_bytes(), NOW);
        let streamed = concat!(
            "data: {\"model\":\"gemma4:12b\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n",
            ": a comment\n\n",
            "data: {\"model\":\"gemma4:12b\",\"choices\":[],\"usage\":{\"prompt_tokens\":900,\"completion_tokens\":40}}\n\n",
            "data: [DONE]\n\n",
        );
        let call = read(streamed).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output),
            ("gemma4:12b", Some(900), Some(40))
        );
        let broken = read("data: {\"model\":\"m\",\"usage\":{\"prompt_tokens\":1}\n\n").unwrap();
        assert_eq!(
            (broken.model.as_str(), broken.input, broken.output),
            (UNNAMED, Some(1001), Some(1)),
            "3,001 bytes asked, at 3 a token, rounded up"
        );
        // No usage: each event but [DONE] is a token, however it's spaced.
        let silent = concat!(
            "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
            "data:{\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\r\n\r\n",
            "  data: {\"choices\":[{\"delta\":{\"content\":\"c\"}}]}\n\n",
            ": data: a comment\n\n",
            "event: x\n\n",
            "data:  [DONE] \n\n",
        );
        let call = read(silent).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output),
            ("m", Some(1001), Some(3))
        );
        // Usage that leaves one count out has it filled in the same way.
        let half = read(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7}}\n\n",
            "data: [DONE]\n\n",
        ))
        .unwrap();
        assert_eq!((half.input, half.output), (Some(7), Some(2)));
        let half = read(concat!(
            "data: {\"choices\":[],\"usage\":{\"completion_tokens\":5}}\n\n",
            "data: [DONE]\n\n",
        ))
        .unwrap();
        assert_eq!((half.input, half.output), (Some(1001), Some(5)));
        assert_eq!((estimated(0), estimated(3), estimated(4)), (0, 1, 2));
        // A reply sent whole is never counted by its request or its lines.
        let whole = read("{\"model\":\"m\"}\ndata: x\n").unwrap();
        assert_eq!((whole.input, whole.output), (None, None));
    }

    /// A Messages stream (WO-066) is counted from its own usage, its
    /// cached tokens in, not estimated: its start gives the input and
    /// cache counts, its last `message_delta` the output.
    #[test]
    fn a_streamed_messages_replys_counts_are_read() {
        let streamed: &[u8] = br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-x","usage":{"input_tokens":25,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":15}}

event: message_stop
data: {"type":"message_stop"}

"#;
        let call = read_reply("POST", "/v1/messages", 3001, streamed, NOW).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output),
            ("claude-x", Some(1225), Some(15))
        );
    }

    /// A streamed Messages reply is priced from its usage as the stream
    /// put it together: the cache read, the 5 minutes' and the hour's
    /// writes, and the output its last event gave.
    #[test]
    fn a_streamed_messages_reply_is_priced_from_its_whole_usage() {
        let streamed: &[u8] = br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-opus-5-5","usage":{"input_tokens":25,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"cache_creation":{"ephemeral_5m_input_tokens":150,"ephemeral_1h_input_tokens":50},"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"input_tokens":25,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":15}}

event: message_stop
data: {"type":"message_stop"}

"#;
        let call = read_paid(
            Some(Provider::Anthropic),
            "POST",
            "/v1/messages",
            3001,
            streamed,
            NOW,
        )
        .unwrap();
        // 25 at $4, 1,000 read at $0.20, 150 at $5, 50 at $8, 15 at $20.
        assert_eq!(
            (
                call.input,
                call.output,
                [call.cache_read, call.cache_write, call.cache_write_long],
                call.cost,
                call.unlisted
            ),
            (
                Some(1225),
                Some(15),
                [Some(1000), Some(150), Some(50)],
                Some(100 + 200 + 750 + 400 + 300),
                false
            )
        );
    }

    /// A Responses stream (slice 3) is counted from the usage its end
    /// gives, not estimated. `OpenAI` counts cached tokens in
    /// `input_tokens`, so they're counted once, and reasoning tokens in
    /// `output_tokens`.
    #[test]
    fn a_streamed_responses_replys_counts_are_read() {
        let streamed: &[u8] = br#"event: response.created
data: {"type":"response.created","sequence_number":0,"response":{"id":"resp_1","object":"response","model":"gpt-x","status":"in_progress","output":[],"usage":null}}

event: response.output_item.added
data: {"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","content":[]}}

event: response.output_text.delta
data: {"type":"response.output_text.delta","sequence_number":2,"output_index":0,"item_id":"msg_1","content_index":0,"delta":"hi"}

event: response.output_item.done
data: {"type":"response.output_item.done","sequence_number":3,"output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"hi"}]}}

event: response.completed
data: {"type":"response.completed","sequence_number":4,"response":{"id":"resp_1","object":"response","model":"gpt-x","status":"completed","output":[],"usage":{"input_tokens":1225,"input_tokens_details":{"cached_tokens":1024},"output_tokens":75,"output_tokens_details":{"reasoning_tokens":60},"total_tokens":1300}}}

"#;
        let call = read_reply("POST", "/v1/responses", 3001, streamed, NOW).unwrap();
        assert_eq!(
            (call.model.as_str(), call.input, call.output),
            ("gpt-x", Some(1225), Some(75))
        );
    }

    #[test]
    fn only_a_model_call_is_a_call() {
        for (method, path) in [
            ("POST", "/v1/chat/completions?x=1"),
            ("POST", "/v1/responses"),
            ("POST", "/v1/messages"),
        ] {
            assert!(
                read_reply(method, path, 0, OLLAMA.as_bytes(), NOW).is_some(),
                "{path}"
            );
        }
        for (method, path) in [
            ("GET", "/v1/chat/completions"),
            ("POST", "/v1/messages/count_tokens"),
            ("POST", "/v1/embeddings/x"),
            ("POST", "/v1/models"),
        ] {
            assert_eq!(
                read_reply(method, path, 0, OLLAMA.as_bytes(), NOW),
                None,
                "{method} {path}"
            );
        }
    }

    #[test]
    fn a_models_name_is_the_servers_bounded() {
        let read =
            |body: &str| read_reply("POST", "/chat/completions", 0, body.as_bytes(), NOW).unwrap();
        assert_eq!(read("not json").model, UNNAMED);
        assert_eq!(read(r#"{"model":42}"#).model, UNNAMED);
        assert_eq!(read(r#"{"model":"  \u0007 "}"#).model, UNNAMED);
        assert_eq!(read(r#"{"model":"a\nb"}"#).model, "ab");
        let long = format!(r#"{{"model":"{}"}}"#, "m".repeat(500));
        assert_eq!(read(&long).model.chars().count(), MAX_MODEL_CHARS);
    }

    /// What a server read from its cache is reported by day and by model,
    /// in each API's words; one that doesn't say read none from it, and
    /// none reads more from it than it read.
    #[test]
    fn what_was_read_from_the_cache_is_reported() {
        let dir = scratch("cached");
        let path = "/v1/chat/completions";
        let chat = r#"{"model":"a","usage":{"prompt_tokens":1000,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":600}}}"#;
        count(&dir, &request(path), &reply(200, chat), NOW);
        count(&dir, &request(path), &reply(200, chat), NOW - DAY);
        // Anthropic counts its cache apart from its input.
        let messages = r#"{"model":"b","usage":{"input_tokens":100,"cache_read_input_tokens":900,"output_tokens":5}}"#;
        let more = reply(200, messages);
        count(&dir, &request("/v1/messages"), &more, NOW);
        let unsaid = r#"{"model":"a","usage":{"prompt_tokens":50,"completion_tokens":5}}"#;
        count(&dir, &request(path), &reply(200, unsaid), NOW);
        let wrong = r#"{"model":"c","usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":999}}}"#;
        count(&dir, &request(path), &reply(200, wrong), NOW);

        let usage = report(&dir, NOW, Some("UTC"));
        let days: Vec<_> = usage
            .days
            .iter()
            .take(3)
            .map(|day| (day.input_tokens, day.cached_tokens))
            .collect();
        assert_eq!(days, [(2060, 1510), (1000, 600), (0, 0)]);
        let models: Vec<_> = usage
            .models
            .iter()
            .map(|model| {
                (
                    model.model.as_str(),
                    model.input_tokens,
                    model.cached_tokens,
                )
            })
            .collect();
        assert_eq!(models, [("a", 2050, 1200), ("b", 1000, 900), ("c", 10, 10)]);
    }

    #[test]
    fn calls_are_counted_by_day_and_model() {
        let dir = scratch("count");
        let path = "/v1/chat/completions";
        count(&dir, &request(path), &reply(200, OLLAMA), NOW);
        count(&dir, &request(path), &reply(200, OLLAMA), NOW + 60);
        count(
            &dir,
            &request(path),
            &reply(200, r#"{"model":"gemma4:12b"}"#),
            NOW - DAY,
        );
        count(
            &dir,
            &request(path),
            &reply(
                200,
                r#"{"model":"gemma4:12b","usage":{"prompt_tokens":5000,"completion_tokens":1}}"#,
            ),
            NOW - 2 * DAY,
        );
        // Not counted: a failure, another endpoint, a call too old.
        count(&dir, &request(path), &reply(500, OLLAMA), NOW);
        count(&dir, &request(path), &reply(199, OLLAMA), NOW);
        count(&dir, &request("/v1/models"), &reply(200, OLLAMA), NOW);
        count(&dir, &request(path), &reply(200, OLLAMA), NOW - 8 * DAY);

        let usage = report(&dir, NOW, Some("UTC"));
        assert!(usage.counted);
        let dates: Vec<&str> = usage.days.iter().map(|day| day.date.as_str()).collect();
        assert_eq!(
            dates,
            [
                "2026-11-03",
                "2026-11-02",
                "2026-11-01",
                "2026-10-31",
                "2026-10-30",
                "2026-10-29",
                "2026-10-28"
            ]
        );
        let today = usage.days.first().unwrap();
        assert_eq!(
            (
                today.calls,
                today.input_tokens,
                today.output_tokens,
                today.unreported
            ),
            (2, 2400, 600, 0)
        );
        let yesterday = usage.days.get(1).unwrap();
        assert_eq!(
            (
                yesterday.calls,
                yesterday.input_tokens,
                yesterday.unreported
            ),
            (1, 0, 1)
        );
        assert_eq!(usage.days.get(2).unwrap().input_tokens, 5000);
        assert_eq!(usage.days.get(3).unwrap().calls, 0);
        let models: Vec<(&str, u32, u64, u64)> = usage
            .models
            .iter()
            .map(|model| {
                (
                    model.model.as_str(),
                    model.calls,
                    model.input_tokens,
                    model.output_tokens,
                )
            })
            .collect();
        assert_eq!(
            models,
            [("gemma4:12b", 2, 5000, 1), ("qwen3.5:9b", 2, 2400, 600)]
        );

        // On a clock where it's still the 2nd, the day before's calls are
        // the 2nd's too.
        let west = report(&dir, NOW - 15 * 3600, Some("America/Los_Angeles"));
        assert_eq!(west.days.first().unwrap().date, "2026-11-02");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_counted_without_a_place() {
        let none = Path::new("");
        count(
            none,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        let usage = report(none, NOW, Some("UTC"));
        assert!(!usage.counted);
        assert_eq!(usage.days.len(), REPORT_DAYS);
        assert!(usage.days.iter().all(|day| day.calls == 0));
        assert!(usage.models.is_empty());
    }

    /// A count that can't be written waits to be; one that never can be,
    /// a call answered at a time out of range, doesn't.
    #[test]
    fn a_count_that_cant_be_written_waits_unless_it_never_can_be() {
        let dir = scratch("unwritable");
        std::fs::write(&dir, "a file, not a directory").unwrap();
        count(
            &dir,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        assert!(
            append(
                &dir.join("usage"),
                &read_reply("POST", "/chat/completions", 0, OLLAMA.as_bytes(), NOW).unwrap()
            )
            .is_err()
        );
        let out_of_range = Call {
            at: i64::MAX,
            model: String::from("m"),
            ..Call::default()
        };
        let fine = scratch("range");
        assert!(append(&fine, &out_of_range).is_err());
        let mut unwritten = UNWRITTEN.lock().unwrap();
        assert_eq!(unwritten.get(&dir).map(VecDeque::len), Some(1));
        assert_eq!(
            unwritten.get(&dir.join("usage")).map(VecDeque::len),
            Some(1)
        );
        assert!(!unwritten.contains_key(&fine));
        unwritten.remove(&dir);
        unwritten.remove(&dir.join("usage"));
        drop(unwritten);
        let _ = std::fs::remove_file(&dir);
        let _ = std::fs::remove_dir_all(&fine);
    }

    #[test]
    fn files_and_lines_that_dont_read_are_skipped() {
        let dir = scratch("unreadable");
        count(
            &dir,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        let file = dir.join("2026-11-03.jsonl");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("not a call\n{\"at\":1}\n");
        std::fs::write(&file, text).unwrap();
        assert_eq!(
            report(&dir, NOW, Some("UTC")).days.first().unwrap().calls,
            1
        );
        // Too large to read: the day isn't reported.
        let big = OpenOptions::new().append(true).open(&file).unwrap();
        big.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(
            report(&dir, NOW, Some("UTC")).days.first().unwrap().calls,
            0
        );
        assert_eq!(calls(&dir, "2026-11-02"), Vec::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_days_first_call_removes_the_days_past_keeping() {
        let dir = scratch("prune");
        std::fs::create_dir_all(&dir).unwrap();
        let oldest_kept = recent_dates(NOW, Some("UTC"), KEEP_DAYS).pop().unwrap();
        let too_old = recent_dates(NOW, Some("UTC"), KEEP_DAYS + 1).pop().unwrap();
        for name in [
            format!("{oldest_kept}.jsonl"),
            format!("{too_old}.jsonl"),
            String::from("2020-01-01.jsonl"),
            String::from("notes.jsonl"),
            String::from("2020-01-01.txt"),
            String::from("2020-1-001.jsonl"),
        ] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        count(
            &dir,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = vec![
            String::from("2020-01-01.txt"),
            String::from("2020-1-001.jsonl"),
            format!("{oldest_kept}.jsonl"),
            String::from("2026-11-03.jsonl"),
            String::from("notes.jsonl"),
        ];
        expected.sort();
        assert_eq!(left, expected);
        // A second call that day prunes nothing more.
        std::fs::write(dir.join("2020-01-01.jsonl"), "").unwrap();
        count(
            &dir,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        assert!(dir.join("2020-01-01.jsonl").exists());
        // Nothing to prune where the call's time is out of range, or with
        // no directory.
        prune(&dir, i64::MAX);
        prune(&dir.join("missing"), NOW);
        assert!(dir.join("2020-01-01.jsonl").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_date_is_yyyy_mm_dd() {
        assert!(is_date("2026-11-03"));
        for not in [
            "2026-11-3",
            "2026-11-033",
            "2026/11/03",
            "20261-1-03",
            "2026-1a-03",
            "abcd-ef-gh",
        ] {
            assert!(!is_date(not), "{not}");
        }
    }

    #[test]
    fn a_counted_file_is_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("modes");
        count(
            &dir,
            &request("/chat/completions"),
            &reply(200, OLLAMA),
            NOW,
        );
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("2026-11-03.jsonl")), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2026-11-01 00:00:00 UTC.
    const NOVEMBER: i64 = 1_793_491_200;

    const fn limited(daily: Option<u64>, monthly: Option<u64>) -> UsageLimits {
        UsageLimits {
            daily_tokens: daily,
            monthly_tokens: monthly,
            daily_spend_micro_usd: None,
            monthly_spend_micro_usd: None,
        }
    }

    /// Spend limits of `daily` and `monthly` millionths of a dollar, and no
    /// token limit.
    const fn spending(daily: Option<u64>, monthly: Option<u64>) -> UsageLimits {
        UsageLimits {
            daily_tokens: None,
            monthly_tokens: None,
            daily_spend_micro_usd: daily,
            monthly_spend_micro_usd: monthly,
        }
    }

    /// A paid call kept in `dir` at `at`: 100 tokens read, costing `cost`
    /// millionths of a dollar.
    fn paid_at(dir: &Path, at: i64, cost: u64) {
        let call = Call {
            at,
            model: String::from("m"),
            input: Some(100),
            cost: Some(cost),
            ..Call::default()
        };
        append(dir, &call).unwrap();
    }

    fn call_at(dir: &Path, at: i64) {
        count(dir, &request("/chat/completions"), &reply(200, OLLAMA), at);
    }

    #[test]
    fn limits_are_set_whole_and_read_back() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("limits");
        assert_eq!(limits(&dir), UsageLimits::default());
        set_limits(&dir, &limited(Some(5000), None)).unwrap();
        assert_eq!(limits(&dir), limited(Some(5000), None));
        set_limits(&dir, &limited(None, Some(MAX_LIMIT_TOKENS))).unwrap();
        assert_eq!(limits(&dir), limited(None, Some(MAX_LIMIT_TOKENS)));
        set_limits(&dir, &UsageLimits::default()).unwrap();
        assert_eq!(limits(&dir), UsageLimits::default());
        // Nothing is left beside, under this process's name or any.
        let beside = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(LIMITS_FILE))
            .count();
        assert_eq!(beside, 1, "only {LIMITS_FILE}");
        let mode = std::fs::metadata(dir.join(LIMITS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another process writing the limits at once, the broker or
    /// `use-hosted`, writes beside under a name of its own: this one's
    /// write neither writes into it nor puts it in place.
    #[test]
    fn another_processs_write_beside_is_left_as_it_is() {
        let dir = scratch("limits-beside");
        std::fs::create_dir_all(&dir).unwrap();
        let theirs = [
            format!("{LIMITS_FILE}.next"),
            format!("{LIMITS_FILE}.next-1"),
        ];
        for name in &theirs {
            std::fs::write(dir.join(name), b"theirs").unwrap();
        }
        set_limits(&dir, &limited(Some(5000), None)).unwrap();
        assert_eq!(limits(&dir), limited(Some(5000), None));
        for name in &theirs {
            assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"theirs", "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_limit_is_a_token_at_least_and_bounded() {
        let dir = scratch("invalid");
        for bad in [
            limited(Some(0), None),
            limited(None, Some(0)),
            limited(Some(MAX_LIMIT_TOKENS + 1), None),
            limited(Some(10), Some(MAX_LIMIT_TOKENS + 1)),
        ] {
            assert!(!valid(&bad), "{bad:?}");
            assert!(matches!(set_limits(&dir, &bad), Err(NotSet::Invalid)));
        }
        assert!(valid(&limited(Some(1), Some(1))));
        assert!(!dir.exists(), "nothing is written for a refused limit");
        assert!(matches!(
            set_limits(Path::new(""), &UsageLimits::default()),
            Err(NotSet::Off)
        ));
        assert_eq!(limits(Path::new("")), UsageLimits::default());
        std::fs::write(&dir, "a file, not a directory").unwrap();
        assert!(matches!(
            set_limits(&dir, &limited(Some(5), None)),
            Err(NotSet::Io(_))
        ));
        let _ = std::fs::remove_file(&dir);
    }

    /// The limit reached at `now`, of what holds a call back there: never
    /// that the limits can't be read.
    fn hit(dir: &Path, now: i64, tz: Option<&str>, paid: bool) -> Option<Reached> {
        reached_on(dir, now, tz, paid).map(|held| held.limit().unwrap())
    }

    /// Today's file in `dir`, by UTC.
    fn today(dir: &Path) -> PathBuf {
        dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 1).concat()
        ))
    }

    /// Counts [`OLLAMA`]'s reply, 1,500 tokens, at [`NOW`].
    fn count_one(dir: &Path) {
        assert_eq!(
            count(
                dir,
                &request("/v1/chat/completions"),
                &reply(200, OLLAMA),
                NOW
            ),
            Some((Some(1200), Some(300)))
        );
    }

    /// A call whose count can't be written waits to be, and while one
    /// does, the limits hold back every call they govern, and say why.
    /// Once it can be, it's written, and counted.
    #[test]
    fn a_count_that_cant_be_written_holds_the_limits_until_it_is() {
        let dir = scratch("unwritten");
        set_limits(&dir, &limited(Some(5_000), None)).unwrap();
        // Today's file can't be opened to write.
        std::fs::create_dir(today(&dir)).unwrap();
        let ledger = Ledger::new(dir.clone(), false);
        count_one(&dir);
        for paid in [false, true] {
            assert_eq!(
                reached_on(&dir, NOW, Some("UTC"), paid),
                Some(Held::Unwritten)
            );
        }
        let refused = ledger.allows(&Call::default()).unwrap_err();
        assert_eq!(refused, Refused::from(&Held::Unwritten));
        // A spend limit alone holds back a call it doesn't govern too, a
        // free one.
        let spend = UsageLimits {
            daily_spend_micro_usd: Some(5_000_000),
            ..UsageLimits::default()
        };
        set_limits(&dir, &spend).unwrap();
        assert_eq!(
            reached_on(&dir, NOW, Some("UTC"), false),
            Some(Held::Unwritten)
        );
        set_limits(&dir, &limited(Some(5_000), None)).unwrap();
        assert!(!refused.in_flight);
        assert!(
            refused
                .told
                .starts_with("Hatchling can't write down what a model call used")
        );
        assert_eq!(Held::Unwritten.limit(), None);
        // A second waits behind the first.
        count_one(&dir);
        assert_eq!(
            UNWRITTEN.lock().unwrap().get(&dir).map(VecDeque::len),
            Some(2)
        );
        // Once the file can be written, the next check writes both.
        std::fs::remove_dir(today(&dir)).unwrap();
        assert_eq!(reached_on(&dir, NOW, Some("UTC"), false), None);
        assert!(!UNWRITTEN.lock().unwrap().contains_key(&dir));
        assert_eq!(
            spent(&dir, NOW, Some("UTC")).map(|spent| spent.today),
            Some(3_000)
        );
        let ticket = ledger.allows(&Call::default()).unwrap();
        ledger.ended(ticket, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With no limit, a count that can't be written holds nothing back,
    /// and waits to be written with the next call, before it.
    #[test]
    fn a_count_that_cant_be_written_is_written_before_the_next() {
        let dir = scratch("unwritten-unlimited");
        std::fs::create_dir_all(today(&dir)).unwrap();
        count_one(&dir);
        assert_eq!(reached_on(&dir, NOW, Some("UTC"), true), None);
        std::fs::remove_dir(today(&dir)).unwrap();
        let later = r#"{"model":"later","usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
        assert!(
            count(
                &dir,
                &request("/v1/chat/completions"),
                &reply(200, later),
                NOW
            )
            .is_some()
        );
        let written = std::fs::read_to_string(today(&dir)).unwrap();
        let models: Vec<String> = written
            .lines()
            .map(|line| serde_json::from_str::<Call>(line).unwrap().model)
            .collect();
        assert_eq!(models, ["qwen3.5:9b", "later"]);
        assert!(!UNWRITTEN.lock().unwrap().contains_key(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// At most [`MAX_UNWRITTEN`] calls wait in one place: past that, the
    /// oldest is let go.
    #[test]
    fn at_most_max_unwritten_calls_wait() {
        let dir = scratch("unwritten-most");
        std::fs::create_dir_all(today(&dir)).unwrap();
        let oldest = Call {
            at: NOW,
            model: String::from("the oldest"),
            input: Some(7),
            ..Call::default()
        };
        assert!(append(&dir, &oldest).is_err());
        for _ in 0..MAX_UNWRITTEN {
            count_one(&dir);
        }
        assert_eq!(
            UNWRITTEN.lock().unwrap().get(&dir).map(VecDeque::len),
            Some(MAX_UNWRITTEN)
        );
        std::fs::remove_dir(today(&dir)).unwrap();
        assert!(all_written(&dir));
        let calls = u64::try_from(MAX_UNWRITTEN).unwrap();
        assert_eq!(
            spent(&dir, NOW, Some("UTC")).map(|spent| spent.today),
            Some(calls * 1_500)
        );
        let written = std::fs::read_to_string(today(&dir)).unwrap();
        assert!(!written.contains("the oldest"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A call whose line a failed write left torn, written again, is
    /// counted once: its line is finished, however far it got.
    #[test]
    fn a_call_written_again_after_a_torn_line_is_counted_once() {
        let call = Call {
            at: NOW,
            model: String::from("m"),
            input: Some(10),
            ..Call::default()
        };
        let text = serde_json::to_string(&call).unwrap();
        // Each in a place of its own: a file made again at a path just
        // emptied can get the inode it had, and be read as the same file.
        for (at, torn) in [
            text.as_str(),
            text.get(..9).unwrap(),
            text.get(..1).unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("torn-again-{at}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(today(&dir), format!("{text}\n{torn}")).unwrap();
            append(&dir, &call).unwrap();
            let written = std::fs::read_to_string(today(&dir)).unwrap();
            assert_eq!(written, format!("{text}\n{text}\n"), "{torn}");
            assert_eq!(
                spent(&dir, NOW, Some("UTC")).map(|spent| spent.today),
                Some(20),
                "{torn}"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
        // A file that's all one torn line, and one whose torn line is
        // longer than the call's.
        for (at, torn) in [
            text.get(..5).unwrap().to_owned(),
            "x".repeat(text.len() + 5),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("torn-alone-{at}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(today(&dir), &torn).unwrap();
            append(&dir, &call).unwrap();
            let written = std::fs::read_to_string(today(&dir)).unwrap();
            let lines = written.lines().count();
            assert_eq!(lines, usize::from(!text.starts_with(&torn)) + 1, "{torn}");
            assert_eq!(
                spent(&dir, NOW, Some("UTC")).map(|spent| spent.today),
                Some(10),
                "{torn}"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A day's file a full disk let be made but not written still has the
    /// days past keeping removed when it's first written, which may make
    /// the room.
    #[test]
    fn an_empty_days_file_still_removes_the_days_past_keeping() {
        let dir = scratch("empty-day");
        std::fs::create_dir_all(&dir).unwrap();
        let back = DAY * i64::try_from(KEEP_DAYS + 1).unwrap();
        let past = recent_dates(NOW - back, Some("UTC"), 1).concat();
        let past = dir.join(format!("{past}.jsonl"));
        std::fs::write(&past, "").unwrap();
        std::fs::write(today(&dir), "").unwrap();
        count_one(&dir);
        assert!(!past.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A last line a failed write left without its end is ended before
    /// the next call's is added, so that call is read and counted; a whole
    /// last line gets no empty one after it.
    #[test]
    fn a_call_after_a_torn_line_is_counted() {
        let dir = scratch("torn");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(today(&dir), r#"{"at":1793715200,"model":"torn","in"#).unwrap();
        count_one(&dir);
        count_one(&dir);
        assert_eq!(
            spent(&dir, NOW, Some("UTC")).map(|spent| spent.today),
            Some(3_000)
        );
        let written = std::fs::read_to_string(today(&dir)).unwrap();
        assert_eq!(written.lines().count(), 3, "{written}");
        assert!(!written.contains("\n\n"), "{written}");
        assert!(written.ends_with('\n'), "{written}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Limits that are there and don't read hold every model call back,
    /// paid or not, and say why: they're never taken as none (#1022).
    #[test]
    fn limits_that_dont_read_hold_every_call_back() {
        let dir = scratch("unread-limits");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(LIMITS_FILE);
        let ledger = Ledger::new(dir.clone(), false);
        for text in [
            String::new(),
            String::from("not json"),
            String::from(r#"{"daily_tokens":0}"#),
            String::from(r#"{"hourly_tokens":5}"#),
            format!(r#"{{"daily_tokens":5}}{}"#, " ".repeat(5000)),
        ] {
            std::fs::write(&file, &text).unwrap();
            assert_eq!(read_limits(&dir), Err(Unreadable), "{text:?}");
            assert_eq!(limits(&dir), UsageLimits::default(), "{text:?}");
            let shown = report(&dir, NOW, Some("UTC"));
            assert!(shown.limits_unread && !shown.spent_unread, "{text:?}");
            assert_eq!(shown.limits, UsageLimits::default(), "{text:?}");
            for paid in [false, true] {
                assert_eq!(
                    reached_on(&dir, NOW, Some("UTC"), paid),
                    Some(Held::Unreadable),
                    "{text:?}"
                );
            }
            assert_eq!(
                ledger.allows(&Call::default()),
                Err(Refused::from(&Held::Unreadable))
            );
        }
        assert!(
            Held::Unreadable
                .told()
                .starts_with("Hatchling can't read your usage limits")
        );
        assert_eq!(Held::Unreadable.limit(), None);
        std::fs::write(&file, r#"{"daily_tokens":5}"#).unwrap();
        assert_eq!(read_limits(&dir), Ok(limited(Some(5), None)));
        assert_eq!(reached_on(&dir, NOW, Some("UTC"), false), None);
        assert!(!report(&dir, NOW, Some("UTC")).limits_unread);
        let ticket = ledger.allows(&Call::default()).unwrap();
        ledger.ended(ticket, None);
        // One that can't be read, or opened: a directory, a link to
        // itself, a link to nothing.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(read_limits(&dir), Err(Unreadable));
        assert_eq!(
            reached_on(&dir, NOW, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        std::fs::remove_dir(&file).unwrap();
        for target in [file.clone(), dir.join("gone")] {
            std::os::unix::fs::symlink(&target, &file).unwrap();
            assert_eq!(read_limits(&dir), Err(Unreadable), "{target:?}");
            assert_eq!(
                reached_on(&dir, NOW, Some("UTC"), false),
                Some(Held::Unreadable)
            );
            std::fs::remove_file(&file).unwrap();
        }
        // None at all is no limit.
        assert_eq!(read_limits(&dir), Ok(UsageLimits::default()));
        assert_eq!(reached_on(&dir, NOW, Some("UTC"), true), None);
        assert!(!report(&dir, NOW, Some("UTC")).limits_unread);
        assert_eq!(read_limits(Path::new("")), Ok(UsageLimits::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that can't be read is logged with why, once until it reads
    /// again: it's met on every call.
    #[test]
    fn what_cant_be_read_is_logged_once_until_it_reads() {
        let once = AtomicBool::new(false);
        let logged = crate::test_log::captured(|| {
            log_unread(&once, "the usage limits", &"why one");
            log_unread(&once, "the usage limits", &"why two");
        });
        assert_eq!(
            logged.matches("the usage limits can't be read").count(),
            1,
            "{logged}"
        );
        assert!(logged.contains("why one"), "{logged}");
        assert!(!logged.contains("why two"), "{logged}");
        once.store(false, Ordering::Relaxed);
        let again = crate::test_log::captured(|| log_unread(&once, "a day's usage", &"why three"));
        assert!(again.contains("a day's usage can't be read"), "{again}");
        assert!(again.contains("why three"), "{again}");
    }

    /// A count that can't be written is logged with why, once until one
    /// writes again: it's tried again on every check.
    #[test]
    fn what_cant_be_written_is_logged_once_until_it_writes() {
        let once = AtomicBool::new(false);
        let logged = crate::test_log::captured(|| {
            log_unwritten(&once, &"why one");
            log_unwritten(&once, &"why two");
        });
        assert_eq!(
            logged.matches("usage can't be written").count(),
            1,
            "{logged}"
        );
        assert!(logged.contains("why one"), "{logged}");
        assert!(!logged.contains("why two"), "{logged}");
        once.store(false, Ordering::Relaxed);
        let again = crate::test_log::captured(|| log_unwritten(&once, &"why three"));
        assert!(again.contains("why three"), "{again}");
    }

    /// A day's count that can't be read holds back the calls a limit it
    /// counts toward governs, and only those; read again, it counts.
    #[test]
    fn a_count_that_cant_be_read_holds_back_what_it_counts_toward() {
        let dir = scratch("unread-count");
        set_limits(&dir, &limited(Some(3000), None)).unwrap();
        let today = dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 1).pop().unwrap()
        ));
        // A link to itself can't be opened, on any filesystem, as anyone.
        std::os::unix::fs::symlink(&today, &today).unwrap();
        assert_eq!(counted(&dir, NOW, Some("UTC"), false), Err(Unreadable));
        assert_eq!(spent(&dir, NOW, Some("UTC")), None);
        assert_eq!(
            reached_on(&dir, NOW, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        // The report says so, and shows nothing as spent.
        let shown = report(&dir, NOW, Some("UTC"));
        assert!(shown.spent_unread && !shown.limits_unread, "{shown:?}");
        assert_eq!(shown.spent, UsageSpent::default());
        assert_eq!(shown.limits, limited(Some(3000), None));
        // A link to nothing is there, and can't be read.
        std::fs::remove_file(&today).unwrap();
        std::os::unix::fs::symlink(dir.join("gone"), &today).unwrap();
        assert_eq!(
            reached_on(&dir, NOW, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        // One opened that can't be read: a directory, where its size isn't
        // 0 (btrfs reports 0, and so has nothing to read).
        std::fs::remove_file(&today).unwrap();
        std::fs::create_dir(&today).unwrap();
        if std::fs::metadata(&today).unwrap().len() > 0 {
            assert_eq!(counted(&dir, NOW, Some("UTC"), false), Err(Unreadable));
        }
        std::fs::remove_dir(&today).unwrap();
        std::os::unix::fs::symlink(&today, &today).unwrap();
        // A spend limit alone doesn't hold a free call, so needs no count.
        set_limits(&dir, &spending(Some(1), None)).unwrap();
        assert_eq!(reached_on(&dir, NOW, Some("UTC"), false), None);
        assert_eq!(
            reached_on(&dir, NOW, Some("UTC"), true),
            Some(Held::Unreadable)
        );
        // Readable again, it's counted from its start.
        std::fs::remove_file(&today).unwrap();
        set_limits(&dir, &limited(Some(3000), None)).unwrap();
        call_at(&dir, NOW);
        call_at(&dir, NOW + 1);
        assert_eq!(
            hit(&dir, NOW + 2, Some("UTC"), false).map(|r| r.spent),
            Some(3000)
        );
        let shown = report(&dir, NOW + 2, Some("UTC"));
        assert!(!shown.spent_unread, "{shown:?}");
        assert_eq!(shown.spent.today, 3000);
        // An earlier day this month that can't be read holds back what the
        // month's limits govern, not the day's: the 1st, two days back.
        let first = dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 3).pop().unwrap()
        ));
        std::os::unix::fs::symlink(&first, &first).unwrap();
        set_limits(&dir, &limited(Some(4000), None)).unwrap();
        assert_eq!(hit(&dir, NOW + 2, Some("UTC"), false), None);
        // The report counts the month, so says it couldn't.
        assert!(report(&dir, NOW + 2, Some("UTC")).spent_unread);
        assert_eq!(
            counted(&dir, NOW + 2, Some("UTC"), false).map(|s| s.map(|s| s.today)),
            Ok(Some(3000))
        );
        set_limits(&dir, &limited(None, Some(4000))).unwrap();
        assert_eq!(
            reached_on(&dir, NOW + 2, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        set_limits(&dir, &spending(None, Some(1))).unwrap();
        assert_eq!(reached_on(&dir, NOW + 2, Some("UTC"), false), None);
        assert_eq!(
            reached_on(&dir, NOW + 2, Some("UTC"), true),
            Some(Held::Unreadable)
        );
        // The day before today's is today's too, by some zones' clocks.
        std::fs::remove_file(&first).unwrap();
        let yesterday = dir.join(format!(
            "{}.jsonl",
            recent_dates(NOW, Some("UTC"), 2).pop().unwrap()
        ));
        std::os::unix::fs::symlink(&yesterday, &yesterday).unwrap();
        set_limits(&dir, &limited(Some(4000), None)).unwrap();
        assert_eq!(
            reached_on(&dir, NOW + 2, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        std::fs::remove_file(&yesterday).unwrap();
        assert_eq!(hit(&dir, NOW + 2, Some("UTC"), false), None);
        assert!(!report(&dir, NOW + 2, Some("UTC")).spent_unread);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A clock out of range checks nothing, so holds the call back, and the
    /// report says what's spent couldn't be read (#1022).
    #[test]
    fn a_clock_out_of_range_holds_back_and_reads_as_unread() {
        let dir = scratch("unread-clock");
        set_limits(&dir, &limited(Some(4000), None)).unwrap();
        assert_eq!(
            reached_on(&dir, i64::MAX, Some("UTC"), false),
            Some(Held::Unreadable)
        );
        let shown = report(&dir, i64::MAX, Some("UTC"));
        assert!(shown.spent_unread && !shown.limits_unread, "{shown:?}");
        assert!(!report(&dir, NOW, Some("UTC")).spent_unread);
        // With no place, nothing is counted, and nothing is unread.
        assert!(!report(Path::new(""), i64::MAX, Some("UTC")).spent_unread);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spent_is_today_and_this_month_on_a_zones_clock() {
        let dir = scratch("spent");
        call_at(&dir, NOW);
        call_at(&dir, NOW - DAY);
        // 2026-10-31 22:00 in New York: November by UTC only.
        call_at(&dir, NOVEMBER + 2 * 3600);
        // October everywhere.
        call_at(&dir, NOVEMBER - 6 * 3600);
        assert_eq!(
            spent(&dir, NOW, Some("UTC")),
            Some(UsageSpent {
                today: 1500,
                month: 4500,
                month_of: String::from("2026-11"),
                cost_today_micro_usd: 0,
                cost_month_micro_usd: 0,
            })
        );
        let east = spent(&dir, NOW, Some("America/New_York")).unwrap();
        assert_eq!((east.today, east.month), (1500, 3000));
        // On the 1st, the day is the month.
        let first = spent(&dir, NOVEMBER + 3 * 3600, Some("UTC")).unwrap();
        assert_eq!((first.today, first.month), (1500, 1500));
        assert_eq!(spent(Path::new(""), NOW, Some("UTC")), None);
        assert_eq!(spent(&dir, i64::MAX, Some("UTC")), None);
        assert_eq!(spent(&dir, NOW, Some("Mars/Olympus")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spent_reads_only_whole_lines_and_starts_over_on_a_new_file() {
        let dir = scratch("tally");
        let today = |dir: &Path| spent(dir, NOW, Some("UTC")).unwrap().today;
        assert_eq!(today(&dir), 0);
        call_at(&dir, NOW);
        assert_eq!(today(&dir), 1500);
        call_at(&dir, NOW + 60);
        assert_eq!(today(&dir), 3000);
        let file = dir.join("2026-11-03.jsonl");
        let mut half = OpenOptions::new().append(true).open(&file).unwrap();
        half.write_all(format!(r#"{{"at":{NOW},"model":"m","in":7"#).as_bytes())
            .unwrap();
        assert_eq!(today(&dir), 3000, "a line still being written waits");
        half.write_all(b"}\nnot a call\n").unwrap();
        assert_eq!(today(&dir), 3007);
        // Another file in its place is read from its start.
        let other = dir.join("other");
        std::fs::write(
            &other,
            format!("{{\"at\":{NOW},\"model\":\"m\",\"out\":4}}\n"),
        )
        .unwrap();
        std::fs::rename(&other, &file).unwrap();
        assert_eq!(today(&dir), 4);
        // So is one cut shorter, and one removed counts nothing.
        std::fs::write(&file, "").unwrap();
        assert_eq!(today(&dir), 0);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(today(&dir), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_limit_is_reached_at_it_and_the_months_is_told_first() {
        let dir = scratch("reached");
        call_at(&dir, NOW);
        assert_eq!(hit(&dir, NOW, Some("UTC"), true), None, "no limits");
        set_limits(&dir, &limited(Some(3000), None)).unwrap();
        assert_eq!(hit(&dir, NOW, Some("UTC"), true), None);
        call_at(&dir, NOW + 1);
        let day = hit(&dir, NOW + 2, Some("UTC"), false).unwrap();
        assert_eq!(
            day,
            Reached {
                span: Span::Day,
                unit: Unit::Tokens,
                spent: 3000,
                limit: 3000
            }
        );
        // The next day, the day's limit has turned.
        assert_eq!(hit(&dir, NOW + DAY, Some("UTC"), false), None);
        set_limits(&dir, &limited(Some(3000), Some(2999))).unwrap();
        let month = hit(&dir, NOW + 2, Some("UTC"), false).unwrap();
        assert_eq!(
            (month.span, month.spent, month.limit),
            (Span::Month, 3000, 2999)
        );
        assert_eq!(
            hit(&dir, NOW + DAY, Some("UTC"), false).map(|r| r.span),
            Some(Span::Month)
        );
        assert_eq!(
            month.told(),
            "You've reached the monthly limit you set: 3,000 of 2,999 tokens this month. Hatchling won't call the model again until the 1st, unless you raise the limit in Settings, under Usage."
        );
        assert!(
            day.told()
                .contains("daily limit you set: 3,000 of 3,000 tokens today")
        );
        assert!(day.told().contains("until midnight"));
        // On this machine's clock, both calls are November's too.
        assert_eq!(
            reached(&dir, NOW + 2, false)
                .and_then(Held::limit)
                .map(|r| r.span),
            Some(Span::Month)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A month's spend limit holds paid calls to the month's last second,
    /// and on the 1st they go again, what was spent the evening before
    /// left behind with its month (WO-066).
    #[test]
    fn a_months_spend_limit_holds_until_the_1st() {
        let dir = scratch("spend-month");
        let december = NOVEMBER + 30 * DAY;
        paid_at(&dir, december - 2, 600_000);
        set_limits(&dir, &spending(None, Some(600_000))).unwrap();
        assert_eq!(
            hit(&dir, december - 1, Some("UTC"), true).map(|r| (r.span, r.unit)),
            Some((Span::Month, Unit::MicroUsd))
        );
        assert_eq!(hit(&dir, december, Some("UTC"), true), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_spend_limit_holds_paid_calls_only_and_nothing_allows_none() {
        let dir = scratch("spend");
        paid_at(&dir, NOW, 600_000);
        call_at(&dir, NOW + 1);
        assert_eq!(
            spent(&dir, NOW + 2, Some("UTC")).map(|s| (
                s.cost_today_micro_usd,
                s.cost_month_micro_usd,
                s.today
            )),
            Some((600_000, 600_000, 1600)),
            "a free call costs nothing, and its tokens count"
        );
        set_limits(&dir, &spending(Some(600_000), None)).unwrap();
        assert_eq!(
            hit(&dir, NOW + 2, Some("UTC"), false),
            None,
            "a free call goes"
        );
        let day = hit(&dir, NOW + 2, Some("UTC"), true).unwrap();
        assert_eq!(
            day,
            Reached {
                span: Span::Day,
                unit: Unit::MicroUsd,
                spent: 600_000,
                limit: 600_000
            }
        );
        assert_eq!(
            day.told(),
            "You've reached the daily spend limit you set: $0.60 of $0.60 today. Hatchling won't call a paid model again until midnight, unless you raise the limit in Settings, under Usage."
        );
        // Under it by a millionth, a paid call goes; the next day, too.
        set_limits(&dir, &spending(Some(600_001), None)).unwrap();
        assert_eq!(hit(&dir, NOW + 2, Some("UTC"), true), None);
        set_limits(&dir, &spending(Some(600_000), None)).unwrap();
        assert_eq!(hit(&dir, NOW + DAY, Some("UTC"), true), None);
        // The month's is told first, and a token limit before a spend one.
        set_limits(&dir, &spending(Some(1), Some(599_999))).unwrap();
        let month = hit(&dir, NOW + DAY, Some("UTC"), true).unwrap();
        assert_eq!((month.span, month.unit), (Span::Month, Unit::MicroUsd));
        assert!(
            month
                .told()
                .contains("monthly spend limit you set: $0.60 of $0.60 this month")
        );
        assert!(month.told().contains("until the 1st"));
        set_limits(
            &dir,
            &UsageLimits {
                daily_tokens: Some(1),
                ..spending(Some(1), None)
            },
        )
        .unwrap();
        assert_eq!(
            hit(&dir, NOW + 2, Some("UTC"), true).map(|r| r.unit),
            Some(Unit::Tokens)
        );
        // Nothing allows no paid call, before any is made.
        set_limits(&dir, &spending(None, Some(0))).unwrap();
        let none = hit(&dir, NOVEMBER - DAY, Some("UTC"), true).unwrap();
        assert_eq!((none.spent, none.limit), (0, 0));
        assert_eq!(
            none.told(),
            "You've set a monthly spend limit of $0, so Hatchling makes no paid model calls. To allow them, raise the limit in Settings, under Usage."
        );
        assert_eq!(hit(&dir, NOVEMBER - DAY, Some("UTC"), false), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_spend_limit_may_be_nothing_up_to_its_most() {
        let dir = scratch("spend-limits");
        for limit in [0, 1, MAX_LIMIT_MICRO_USD] {
            let both = spending(Some(limit), Some(limit));
            assert!(valid(&both));
            set_limits(&dir, &both).unwrap();
            assert_eq!(limits(&dir), both);
        }
        assert!(!valid(&spending(Some(MAX_LIMIT_MICRO_USD + 1), None)));
        assert!(!valid(&spending(None, Some(MAX_LIMIT_MICRO_USD + 1))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dollars_are_whole_cents_rounded_up() {
        for (micro, text) in [
            (0, "$0.00"),
            (1, "$0.01"),
            (10_000, "$0.01"),
            (10_001, "$0.02"),
            (100_000_000, "$100.00"),
            (123_456_789_000, "$123,456.79"),
            (u64::MAX, "$18,446,744,073,709.56"),
        ] {
            assert_eq!(dollars(micro), text);
        }
    }

    #[test]
    fn a_number_is_grouped_by_thousands() {
        for (n, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (12_345, "12,345"),
            (1_234_567, "1,234,567"),
            (u64::MAX, "18,446,744,073,709,551,615"),
        ] {
            assert_eq!(grouped(n), text);
        }
    }

    #[test]
    fn the_report_carries_the_limits_and_whats_spent() {
        let dir = scratch("report-limits");
        call_at(&dir, NOW);
        set_limits(&dir, &limited(None, Some(10_000))).unwrap();
        let usage = report(&dir, NOW, Some("UTC"));
        assert_eq!(usage.limits, limited(None, Some(10_000)));
        assert_eq!((usage.spent.today, usage.spent.month), (1500, 1500));
        assert_eq!(usage.spent.month_of, "2026-11");
        paid_at(&dir, NOW, 7);
        let usage = report(&dir, NOW, Some("UTC"));
        assert_eq!(
            (
                usage.spent.cost_today_micro_usd,
                usage.spent.cost_month_micro_usd
            ),
            (7, 7)
        );
        let none = report(Path::new(""), NOW, Some("UTC"));
        assert_eq!(none.limits, UsageLimits::default());
        assert_eq!(none.spent, UsageSpent::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A call whose usage can't be read is counted, to a provider that
    /// charges, at no more than any model writes ([`MOST_WRITTEN`]), and,
    /// to any other server, at what its stream got to, never the most it
    /// said it may write: such a server bills nothing it didn't stream.
    #[test]
    fn a_call_whose_usage_cant_be_read_is_counted_at_no_more_than_it_was_billed() {
        let whole = |events| Answer::Whole {
            status: 200,
            body: None,
            length: 3_000,
            events,
        };
        // Cut off on a local vendor: its tokens, at no cost, so the token
        // limits hold it; 3,000 bytes sent are 1,000 tokens.
        let body = format!("{:<3000}", "{}");
        let local = Sent::of("localhost:11434", "POST", "/v1/messages", body.as_bytes()).unwrap();
        let cut = relayed(&local, Answer::Cut { events: 5 }, NOW).unwrap();
        assert_eq!(
            (cut.input, cut.output, cut.cost, cut.cut),
            (Some(1_000), Some(5), None, true)
        );
        let said = br#"{"max_tokens":9000000000000000000,"stream":true}"#;
        let unbound = Sent::of("localhost:11434", "POST", "/v1/messages", said).unwrap();
        for answer in [Answer::Cut { events: 5 }, whole(5)] {
            assert_eq!(relayed(&unbound, answer, NOW).unwrap().output, Some(5));
        }
        let unstreamed = br#"{"max_tokens":9000000000000000000}"#;
        let unstreamed = Sent::of("localhost:11434", "POST", "/v1/messages", unstreamed).unwrap();
        assert_eq!(cut_call(&unstreamed, 5, NOW, false).output, Some(5));
        // A paid one says no more than any model writes.
        let paid = Sent::of(
            "api.anthropic.com:443",
            "POST",
            "/v1/messages",
            br#"{"max_tokens":9000000000000000000}"#,
        )
        .unwrap();
        assert_eq!(cut_call(&paid, 5, NOW, false).output, Some(MOST_WRITTEN));
        let paid = Sent::of("api.anthropic.com:443", "POST", "/v1/messages", said).unwrap();
        for answer in [Answer::Cut { events: 5 }, whole(5)] {
            assert_eq!(
                relayed(&paid, answer, NOW).unwrap().output,
                Some(MOST_WRITTEN)
            );
        }
    }

    /// A paid call that doesn't say the most it may write, cut short by its
    /// harness or too large to read, is counted at the most its model
    /// writes ([`prices::LISTED_MOST`]), or at [`MOST_WRITTEN`] for a model
    /// off the list or none named: no provider says it stops billing a call
    /// its client left. One the egress cuts while it streams is counted at
    /// its events (WO-066).
    #[test]
    fn a_paid_call_that_says_no_most_is_counted_at_its_models_most_when_cut() {
        let sent = |destination: &str, path: &str, body: &str| {
            Sent::of(destination, "POST", path, body.as_bytes()).unwrap()
        };
        let large = |events| Answer::Whole {
            status: 200,
            body: None,
            length: 3_000,
            events,
        };
        let anthropic = "api.anthropic.com:443";
        let openrouter = "openrouter.ai:443";
        let chat = "/api/v1/chat/completions";
        for (destination, path, body, most) in [
            (
                anthropic,
                "/v1/messages",
                r#"{"model":"claude-opus-5-5","stream":true}"#,
                prices::LISTED_MOST,
            ),
            (
                "api.openai.com:443",
                "/v1/responses",
                r#"{"model":"gpt-6-luna","stream":true}"#,
                prices::LISTED_MOST,
            ),
            (
                openrouter,
                chat,
                r#"{"model":"anthropic/claude-opus-5.5","stream":true}"#,
                prices::LISTED_MOST,
            ),
            (
                openrouter,
                chat,
                r#"{"model":"openai/gpt-6-luna","stream":true}"#,
                prices::LISTED_MOST,
            ),
            (
                anthropic,
                "/v1/messages",
                r#"{"model":"claude-unknown","stream":true}"#,
                MOST_WRITTEN,
            ),
            (
                openrouter,
                chat,
                r#"{"model":"meta/some-model","stream":true}"#,
                MOST_WRITTEN,
            ),
            (
                anthropic,
                "/v1/messages",
                r#"{"stream":true}"#,
                MOST_WRITTEN,
            ),
        ] {
            let call = sent(destination, path, body);
            for answer in [Answer::Cut { events: 5 }, large(5)] {
                let counted = relayed(&call, answer, NOW).unwrap();
                assert_eq!(counted.output, Some(most), "{body}");
                assert!(counted.cost.is_some(), "{body}");
            }
            // More events than that: its events.
            let past = relayed(&call, Answer::Cut { events: most + 1 }, NOW).unwrap();
            assert_eq!(past.output, Some(most + 1), "{body}");
            // Dropped in the egress as its run ended: its events. Cut there
            // for any other cause: that most.
            assert_eq!(cut_call(&call, 5, NOW, true).output, Some(5), "{body}");
            assert_eq!(cut_call(&call, 5, NOW, false).output, Some(most), "{body}");
        }
    }

    /// A paid call that says no most and doesn't stream is billed whole,
    /// so the egress counts it, cut, at its model's most too; and a call
    /// to a model that costs nothing is counted at its events, said most
    /// or not (WO-066).
    #[test]
    fn a_cut_call_billed_whole_is_counted_at_its_most_and_a_free_one_at_its_events() {
        let sent = |destination: &str, path: &str, body: &str| {
            Sent::of(destination, "POST", path, body.as_bytes()).unwrap()
        };
        let large = |events| Answer::Whole {
            status: 200,
            body: None,
            length: 3_000,
            events,
        };
        let anthropic = "api.anthropic.com:443";
        let openrouter = "openrouter.ai:443";
        let chat = "/api/v1/chat/completions";
        let whole = sent(anthropic, "/v1/messages", r#"{"model":"claude-opus-5-5"}"#);
        for run_ended in [true, false] {
            let output = cut_call(&whole, 5, NOW, run_ended).output;
            assert_eq!(output, Some(prices::LISTED_MOST));
        }
        let unnamed = sent(anthropic, "/v1/messages", "{}");
        assert_eq!(cut_call(&unnamed, 5, NOW, true).output, Some(MOST_WRITTEN));
        // claude-opus-5-5: $4 a million in, $20 out. 3,000 bytes sent are
        // 1,000 tokens: $0.004 in, and $2.62144 for 131,072 out.
        let padded = format!("{:<3000}", r#"{"model":"claude-opus-5-5","stream":true}"#);
        let cut = relayed(
            &sent(anthropic, "/v1/messages", &padded),
            Answer::Cut { events: 0 },
            NOW,
        )
        .unwrap();
        assert_eq!(
            (cut.input, cut.cost, cut.unlisted),
            (Some(1_000), Some(2_625_440), false)
        );
        // A model that costs nothing bills nothing it didn't stream, whether
        // or not it said its most.
        for body in [
            r#"{"model":"nvidia/nemotron-3.5-super-vl:free","stream":true}"#,
            r#"{"model":"nvidia/nemotron-3.5-super-vl:free","stream":true,"max_tokens":4000}"#,
            r#"{"model":"nvidia/nemotron-3.5-super-vl:free"}"#,
        ] {
            let call = sent(openrouter, chat, body);
            for answer in [Answer::Cut { events: 5 }, large(5)] {
                let counted = relayed(&call, answer, NOW).unwrap();
                assert_eq!((counted.output, counted.cost), (Some(5), Some(0)), "{body}");
            }
            for run_ended in [true, false] {
                let output = cut_call(&call, 5, NOW, run_ended).output;
                assert_eq!(output, Some(5), "{body}");
            }
        }
        // A model's name that reading it would change is none: never free,
        // nor listed, nor priced as another.
        for body in [
            r#"{"model":"anthropic/claude-opus-5.5:free","stream":true}"#,
            r#"{"model":"x/y:free ","stream":true}"#,
            r#"{"model":" claude-opus-5-5","stream":true}"#,
        ] {
            let odd = sent(openrouter, chat, body);
            assert_eq!(odd.model, None, "{body}");
            let counted = relayed(&odd, Answer::Cut { events: 5 }, NOW).unwrap();
            assert_eq!(
                (counted.model.as_str(), counted.output, counted.unlisted),
                (UNNAMED, Some(MOST_WRITTEN), true),
                "{body}"
            );
        }
        // A most it said is counted, not its model's.
        let said = sent(
            anthropic,
            "/v1/messages",
            r#"{"model":"claude-opus-5-5","stream":true,"max_tokens":400}"#,
        );
        assert_eq!(
            relayed(&said, Answer::Cut { events: 5 }, NOW)
                .unwrap()
                .output,
            Some(400)
        );
    }

    /// A harness run's call is counted as its answer ended (WO-066): read
    /// from its answer when it came whole with success and was kept; from
    /// what was sent and its events, or its bytes, when too large to keep;
    /// as cut off when it broke off. An answer that isn't a success counts
    /// nothing, nor a call to an endpoint that isn't counted.
    #[test]
    fn a_relayed_call_is_counted_as_its_answer_ended() {
        const fn whole(status: u16, body: Option<&[u8]>, length: usize, events: u64) -> Answer<'_> {
            Answer::Whole {
                status,
                body,
                length,
                events,
            }
        }
        // claude-opus-5-5: $4 a million in, $20 out; 3,000 bytes sent are
        // 1,000 tokens. It may write 20.
        let body = format!(
            "{:<3000}",
            r#"{"model":"claude-opus-5-5","messages":[],"max_tokens":20}"#
        );
        let anthropic = "api.anthropic.com:443";
        let sent = Sent::of(anthropic, "POST", "/v1/messages?beta=true", body.as_bytes()).unwrap();
        for (method, path) in [
            ("POST", "/v1/messages/count_tokens"),
            ("GET", "/v1/models"),
            ("GET", "/v1/messages"),
        ] {
            assert_eq!(
                Sent::of(anthropic, method, path, body.as_bytes()),
                None,
                "{method} {path}"
            );
        }
        let reply =
            br#"{"model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":50}}"#;
        let read = relayed(&sent, whole(200, Some(reply), reply.len(), 0), NOW).unwrap();
        assert_eq!(
            (read.at, read.model.as_str(), read.input, read.output),
            (NOW, "claude-opus-5-5", Some(1_000), Some(50))
        );
        assert_eq!((read.cost, read.cut), (Some(5_000), false));
        assert!(relayed(&sent, whole(299, Some(reply), reply.len(), 0), NOW).is_some());
        for status in [199, 300, 429, 529] {
            assert_eq!(
                relayed(&sent, whole(status, Some(reply), reply.len(), 0), NOW),
                None,
                "{status}"
            );
        }
        // Too large to keep: from what was sent, and its events, or, with
        // none, its bytes.
        let large = relayed(&sent, whole(200, None, 3_000_000, 40), NOW).unwrap();
        assert_eq!(
            (large.model.as_str(), large.input, large.output),
            ("claude-opus-5-5", Some(1_000), Some(40))
        );
        assert_eq!((large.cost, large.cut), (Some(4_800), false));
        let quiet = relayed(&sent, whole(200, None, 3_000, 0), NOW).unwrap();
        assert_eq!(quiet.output, Some(1_000));
        // Cut off: as a call cut off in the egress is counted.
        let cut = relayed(&sent, Answer::Cut { events: 50 }, NOW).unwrap();
        assert_eq!(
            (cut.input, cut.output, cut.cost, cut.cut),
            (Some(1_000), Some(50), Some(5_000), true)
        );
        // Cut short, it's counted at the most it said it may write.
        let bounded = Sent::of(
            anthropic,
            "POST",
            "/v1/messages",
            br#"{"max_tokens":400,"stream":true}"#,
        )
        .unwrap();
        for (events, output) in [(50, 400), (900, 900)] {
            let cut = relayed(&bounded, Answer::Cut { events }, NOW).unwrap();
            assert_eq!(cut.output, Some(output), "{events}");
        }
        // Too large to keep, the same: its usage was never read.
        for (events, output) in [(40, 400), (900, 900)] {
            let large = relayed(&bounded, whole(200, None, 3_000_000, events), NOW).unwrap();
            assert_eq!(large.output, Some(output), "{events}");
        }
        // A local vendor's: counted when answered, at no cost.
        let local = Sent::of("localhost:11434", "POST", "/v1/messages", body.as_bytes()).unwrap();
        let answered = relayed(&local, whole(200, Some(reply), reply.len(), 0), NOW).unwrap();
        assert_eq!((answered.input, answered.cost), (Some(1_000), None));
        let large = relayed(&local, whole(200, None, 30, 0), NOW).unwrap();
        assert_eq!((large.output, large.cost), (Some(10), None));
        // A regional host costs a tenth more, however the answer ended.
        let asked = format!("{:<3000}", r#"{"model":"gpt-6.2-astra","input":"hi"}"#);
        let abroad = Sent::of(
            "eu.api.openai.com:443",
            "POST",
            "/v1/responses",
            asked.as_bytes(),
        );
        let home = Sent::of(
            "api.openai.com:443",
            "POST",
            "/v1/responses",
            asked.as_bytes(),
        );
        let (abroad, home) = (abroad.unwrap(), home.unwrap());
        let reply =
            br#"{"model":"gpt-6.2-astra","usage":{"input_tokens":1000,"output_tokens":50}}"#;
        for answer in [
            whole(200, Some(reply), reply.len(), 0),
            whole(200, None, 3_000, 50),
            Answer::Cut { events: 50 },
        ] {
            let there = relayed(&abroad, answer, NOW).unwrap().cost.unwrap();
            let here = relayed(&home, answer, NOW).unwrap().cost.unwrap();
            assert!(here > 0, "{answer:?}");
            assert_eq!(there, (here * 11).div_ceil(10), "{answer:?}");
        }
    }

    /// A paid call's estimate, before it goes: what it sends, at a token
    /// for every three bytes, and the most it may be billed for writing,
    /// at its model's price. To a server that doesn't charge, or a model
    /// that costs nothing, the most it said, or nothing; an embedding
    /// writes nothing.
    #[test]
    fn a_calls_estimate_is_what_it_sends_and_the_most_it_may_write() {
        let estimate = |destination: &str, path: &str, body: &str| {
            Sent::of(destination, "POST", path, body.as_bytes())
                .unwrap()
                .estimate(NOW)
        };
        let anthropic = "api.anthropic.com:443";
        // 41 bytes: 14 tokens in, and opus-5-5's 128K out.
        let opus = estimate(
            anthropic,
            "/v1/messages",
            r#"{"model":"claude-opus-5-5","stream":true}"#,
        );
        assert_eq!((opus.input, opus.output), (Some(14), Some(131_072)));
        assert_eq!(opus.cost, Some(14 * 4 + 131_072 * 20));
        assert_eq!(opus.at, NOW);
        assert!(!opus.cut);
        let bounded = estimate(
            "api.openai.com:443",
            "/v1/responses",
            r#"{"model":"gpt-6.2-astra","stream":true,"max_output_tokens":30}"#,
        );
        assert_eq!(bounded.output, Some(30));
        assert!(bounded.cost.unwrap() > 0);
        let local = estimate(
            "localhost:11434",
            "/v1/chat/completions",
            r#"{"model":"gemma4:12b","max_tokens":500}"#,
        );
        assert_eq!((local.output, local.cost), (Some(500), None));
        let unsaid = estimate(
            "localhost:11434",
            "/v1/chat/completions",
            r#"{"model":"gemma4:12b"}"#,
        );
        assert_eq!(unsaid.output, Some(0));
        let past = estimate(
            "localhost:11434",
            "/v1/chat/completions",
            r#"{"model":"gemma4:12b","max_tokens":99999999}"#,
        );
        assert_eq!(past.output, Some(MOST_WRITTEN));
        let free = estimate(
            "openrouter.ai:443",
            "/api/v1/chat/completions",
            r#"{"model":"nvidia/nemotron-3.5-super-vl:free","max_tokens":40}"#,
        );
        assert_eq!((free.output, free.cost), (Some(40), Some(0)));
        let embedding = estimate(
            "api.openai.com:443",
            "/v1/embeddings",
            r#"{"model":"text-embedding-3-small","max_tokens":40}"#,
        );
        assert_eq!(embedding.output, Some(0));
    }

    /// Calls in flight are held against the owner's limits at their
    /// estimates until they end: a call isn't let go while what's counted
    /// and those estimates reach a limit, and says so; it goes once they've
    /// ended. One alone goes while what's counted is under the limit,
    /// whatever its own estimate. A limit reached comes before one calls
    /// in flight may reach.
    #[test]
    fn calls_in_flight_are_held_against_the_limits_until_they_end() {
        let dir = scratch("in-flight");
        let tz = Some("UTC");
        let opus = Sent::of(
            "api.anthropic.com:443",
            "POST",
            "/v1/messages",
            br#"{"model":"claude-opus-5-5","stream":true}"#,
        )
        .unwrap()
        .estimate(NOW);
        let each = opus.cost.unwrap();
        assert_eq!(each, 2_621_496);
        // No limit: let go, and held all the same.
        let early = admit_on(&dir, NOW, tz, true, &opus).unwrap();
        assert!(early.ticket > 0);
        drop(early);
        assert!(!IN_FLIGHT.lock().unwrap().contains_key(&dir));
        set_limits(&dir, &spending(Some(5_000_000), None)).unwrap();
        let first = admit_on(&dir, NOW, tz, true, &opus).unwrap();
        let second = admit_on(&dir, NOW, tz, true, &opus).unwrap();
        assert_ne!(first.ticket, second.ticket);
        let flying = Reached {
            span: Span::Day,
            unit: Unit::MicroUsd,
            spent: 2 * each,
            limit: 5_000_000,
        };
        assert_eq!(
            admit_on(&dir, NOW, tz, true, &opus).unwrap_err(),
            Held::InFlight(flying.clone())
        );
        // Before a run starts, only what's counted: each of its calls is
        // held to the calls in flight as it goes.
        assert_eq!(reached_on(&dir, NOW, tz, true), None);
        assert_eq!(Held::InFlight(flying.clone()).limit(), None);
        assert_eq!(
            Held::InFlight(flying).told(),
            "Paid model calls already under way may take you to the daily spend limit you set: $5.25 of $5.00 today, counting them at the most they may cost. Hatchling won't start another paid call until they've ended."
        );
        // A spend limit holds only a paid call.
        drop(admit_on(&dir, NOW, tz, false, &opus).unwrap());
        // One ended: room again.
        drop(first);
        let third = admit_on(&dir, NOW, tz, true, &opus).unwrap();
        // Let go by its ticket, later, and only once.
        let ticket = third.into_ticket();
        assert!(admit_on(&dir, NOW, tz, true, &opus).is_err());
        release(&dir, ticket);
        release(&dir, ticket);
        release(&dir, 0);
        assert_eq!(reached_on(&dir, NOW, tz, true), None);
        // Counted past the limit: reached, before anything in flight.
        append(
            &dir,
            &Call {
                at: NOW,
                model: String::from("claude-opus-5-5"),
                cost: Some(5_000_000),
                ..Call::default()
            },
        )
        .unwrap();
        assert!(matches!(
            admit_on(&dir, NOW, tz, true, &opus),
            Err(Held::Reached(Reached {
                spent: 5_000_000,
                ..
            }))
        ));
        drop(second);
        assert!(!IN_FLIGHT.lock().unwrap().contains_key(&dir));
        // No usage directory: nothing held.
        let none = admit_on(Path::new(""), NOW, tz, true, &opus).unwrap();
        assert_eq!(none.into_ticket(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The token limits hold calls in flight too, those to a server that
    /// doesn't charge included, at what they send and the most they said
    /// they may write; the month's before the day's.
    #[test]
    fn calls_in_flight_are_held_to_the_token_limits() {
        let dir = scratch("in-flight-tokens");
        let tz = Some("UTC");
        let local = Sent::of(
            "localhost:11434",
            "POST",
            "/v1/chat/completions",
            br#"{"model":"gemma4:12b","max_tokens":500}"#,
        )
        .unwrap()
        .estimate(NOW);
        let each = local.input.unwrap() + 500;
        set_limits(&dir, &limited(Some(1000), Some(1000))).unwrap();
        let first = admit_on(&dir, NOW, tz, false, &local).unwrap();
        let second = admit_on(&dir, NOW, tz, false, &local).unwrap();
        let held = admit_on(&dir, NOW, tz, false, &local).unwrap_err();
        assert_eq!(
            held,
            Held::InFlight(Reached {
                span: Span::Month,
                unit: Unit::Tokens,
                spent: 2 * each,
                limit: 1000,
            })
        );
        assert!(held.told().starts_with(
            "Model calls already under way may take you to the monthly limit you set: 1,0"
        ));
        assert!(held.told().ends_with(" tokens this month, counting them at the most they may use. Hatchling won't start another call until they've ended."));
        drop((first, second));
        assert!(admit_on(&dir, NOW, tz, false, &local).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Calls asked together don't all slip in under a limit: checking and
    /// holding are one step, so of sixteen at once, only as many go as the
    /// limit has room for, one estimate past what's in flight.
    #[test]
    fn calls_asked_together_go_only_as_the_limit_has_room() {
        let dir = scratch("in-flight-together");
        let estimate = Sent::of(
            "api.openai.com:443",
            "POST",
            "/v1/responses",
            br#"{"model":"gpt-6.2-sol","stream":true}"#,
        )
        .unwrap()
        .estimate(NOW);
        // sol: $10 a million out, so 131,072 out is about $1.31.
        let each = estimate.cost.unwrap();
        assert!((1_310_720..1_320_000).contains(&each), "{each}");
        set_limits(&dir, &spending(Some(4_000_000), None)).unwrap();
        let start = std::sync::Barrier::new(16);
        let admitted: Vec<Admitted> = std::thread::scope(|scope| {
            // Every ask started before any is waited for: they meet at the
            // barrier.
            let mut asks = Vec::new();
            for _ in 0..16 {
                asks.push(scope.spawn(|| {
                    start.wait();
                    admit_on(&dir, NOW, Some("UTC"), true, &estimate).ok()
                }));
            }
            asks.into_iter()
                .filter_map(|ask| ask.join().unwrap())
                .collect()
        });
        // 0, 1.31 and 2.62 are under $4; 3.93 is too; 5.24 isn't.
        assert_eq!(admitted.len(), 4);
        drop(admitted);
        assert!(!IN_FLIGHT.lock().unwrap().contains_key(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ledger holds a call's estimate from when it's let go until it has
    /// ended, and lets it go only once what it's counted as is kept.
    #[test]
    fn a_ledger_holds_a_calls_estimate_until_it_has_ended() {
        let dir = scratch("ledger-in-flight");
        set_limits(&dir, &limited(Some(100), None)).unwrap();
        let ledger = Ledger::new(dir.clone(), false);
        let estimate = Call {
            input: Some(60),
            output: Some(40),
            ..Call::default()
        };
        let ticket = ledger.allows(&estimate).unwrap();
        let refused = ledger.allows(&estimate).unwrap_err();
        assert!(refused.in_flight, "{refused:?}");
        assert!(refused.told.contains("already under way"), "{refused:?}");
        ledger.ended(
            ticket,
            Some(Call {
                input: Some(30),
                output: Some(10),
                ..Call::default()
            }),
        );
        assert!(!IN_FLIGHT.lock().unwrap().contains_key(&dir));
        let ticket = ledger.allows(&estimate).unwrap();
        ledger.ended(
            ticket,
            Some(Call {
                input: Some(60),
                ..Call::default()
            }),
        );
        let refused = ledger.allows(&estimate).unwrap_err();
        assert!(!refused.in_flight, "{refused:?}");
        assert!(
            refused.told.contains("reached the daily limit"),
            "{refused:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A harness run's calls are held to the owner's limits and kept in
    /// the ledger (WO-066); a spend limit holds only a vendor that
    /// charges. A call that crossed from the egress authority has its
    /// model bounded here.
    #[test]
    fn a_ledger_holds_a_harness_runs_calls_and_keeps_them() {
        let dir = scratch("ledger");
        let now = Timestamp::now().as_second();
        let paid = Ledger::new(dir.clone(), true);
        let ticket = paid.allows(&Call::default()).unwrap();
        assert!(ticket > 0);
        paid.ended(
            ticket,
            Some(Call {
                at: now,
                model: String::from("claude\u{7}-opus"),
                input: Some(10),
                output: Some(5),
                cost: Some(2_000_000),
                ..Call::default()
            }),
        );
        paid.ended(
            0,
            Some(Call {
                at: now,
                model: String::from(" \u{1b} "),
                ..Call::default()
            }),
        );
        let day = recent_dates(now, Some("UTC"), 1).pop().unwrap();
        let kept = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap();
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(lines.len(), 2, "{kept}");
        let (first, second) = (lines.first().unwrap(), lines.get(1).unwrap());
        assert!(
            first.contains(r#""model":"claude-opus","in":10,"out":5"#),
            "{kept}"
        );
        assert!(second.contains(r#""model":"unnamed model""#), "{kept}");
        set_limits(&dir, &spending(Some(1_000_000), None)).unwrap();
        let told = paid.allows(&Call::default()).unwrap_err().told;
        assert!(told.contains("spend limit"), "{told}");
        let free = Ledger::new(dir.clone(), false);
        let ticket = free.allows(&Call::default()).unwrap();
        free.ended(ticket, None);
        set_limits(&dir, &limited(Some(15), None)).unwrap();
        let told = free.allows(&Call::default()).unwrap_err().told;
        assert!(told.contains("tokens"), "{told}");
        // A date from elsewhere: kept on this machine's clock, so it can't
        // put the days kept behind it.
        paid.ended(
            0,
            Some(Call {
                at: now + 400 * 86_400,
                ..Call::default()
            }),
        );
        let kept = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap();
        assert_eq!(kept.lines().count(), 3, "{kept}");
        // No ledger: nothing held, nothing kept.
        let none = Ledger::new(PathBuf::new(), true);
        assert_eq!(none.allows(&Call::default()), Ok(0));
        none.ended(0, Some(Call::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A counted request says whether its answer streams, and the most it
    /// may write, whichever name its API gives that: the largest, when it
    /// gives more than one. Cut off, one that streams is counted at its
    /// events; one that doesn't, at that most, or its events, when more.
    /// One that can't be counted says why: its answer asked for later, or,
    /// to a provider that charges, a most past [`MOST_WRITTEN`], or none
    /// when it doesn't stream (WO-066).
    #[test]
    fn a_sent_call_says_whether_it_streams_and_the_most_it_may_write() {
        let anthropic = "api.anthropic.com:443";
        let openai = "api.openai.com:443";
        let sent = |destination: &str, path: &str, body: &str| {
            Sent::of(destination, "POST", path, body.as_bytes()).unwrap()
        };
        let streamed = sent(
            anthropic,
            "/v1/messages",
            r#"{"model":"claude-opus-5-5","stream":true}"#,
        );
        assert_eq!(
            (streamed.streamed(), streamed.most, streamed.uncountable()),
            (true, None, None)
        );
        assert_eq!(streamed.model.as_deref(), Some("claude-opus-5-5"));
        let bounded = sent(
            anthropic,
            "/v1/messages",
            r#"{"max_tokens":64,"stream":false}"#,
        );
        assert_eq!(
            (bounded.streamed(), bounded.most, bounded.uncountable()),
            (false, Some(64), None)
        );
        let both = sent(
            openai,
            "/v1/chat/completions",
            r#"{"max_tokens":8,"max_completion_tokens":900}"#,
        );
        assert_eq!(both.most, Some(900));
        let first = sent(
            openai,
            "/v1/chat/completions",
            r#"{"max_tokens":900,"max_completion_tokens":8}"#,
        );
        assert_eq!(first.most, Some(900));
        let responses = sent(openai, "/v1/responses", r#"{"max_output_tokens":30}"#);
        assert_eq!(responses.most, Some(30));
        for body in [
            r#"{"model":"claude-opus-5-5"}"#,
            r#"{"max_tokens":-1}"#,
            r#"{"max_tokens":"64"}"#,
            r#"{"stream":"true"}"#,
            "not json",
        ] {
            let unread = sent(anthropic, "/v1/messages", body);
            assert!(
                !unread.streamed() && unread.most.is_none() && unread.uncountable().is_some(),
                "{body}"
            );
        }
        assert_eq!(
            sent("localhost:11434", "/v1/messages", "{}").uncountable(),
            None
        );
        assert_eq!(
            sent(openai, "/v1/embeddings", r#"{"input":"hi"}"#).uncountable(),
            None
        );
        assert!(sent(openai, "/v1/responses", "{}").uncountable().is_some());
        let cut = |sent: &Sent, events| cut_call(sent, events, NOW, true).output;
        assert_eq!(cut(&streamed, 7), Some(7));
        assert_eq!(cut(&bounded, 7), Some(64));
        assert_eq!(cut(&bounded, 100), Some(100));
        // Not streamed, its most unsaid and its model unnamed: the most
        // any model may write.
        assert_eq!(
            cut(&sent(anthropic, "/v1/messages", "{}"), 5),
            Some(MOST_WRITTEN)
        );
    }

    /// A call the relay can't count says why (WO-066): its answer asked
    /// for later, wherever it goes; a most that isn't a whole number of
    /// tokens; or, to a provider that charges, a most past [`MOST_WRITTEN`].
    #[test]
    fn a_call_that_cant_be_counted_says_why() {
        let anthropic = "api.anthropic.com:443";
        let openai = "api.openai.com:443";
        let sent = |destination: &str, path: &str, body: &str| {
            Sent::of(destination, "POST", path, body.as_bytes()).unwrap()
        };
        // Its answer later: nothing here would read it, wherever it goes.
        for body in [
            r#"{"background":true,"stream":true}"#,
            r#"{"background":"yes","max_output_tokens":9}"#,
        ] {
            let later = sent("localhost:11434", "/v1/responses", body);
            assert!(later.uncountable().is_some(), "{body}");
        }
        let now = sent(
            openai,
            "/v1/responses",
            r#"{"background":false,"stream":true}"#,
        );
        assert_eq!(now.uncountable(), None);
        // A most past any model's: refused, not counted at.
        let most = format!(r#"{{"max_tokens":{MOST_WRITTEN},"stream":true}}"#);
        assert_eq!(sent(anthropic, "/v1/messages", &most).uncountable(), None);
        let past = format!(r#"{{"max_tokens":{},"stream":true}}"#, MOST_WRITTEN + 1);
        assert!(
            sent(anthropic, "/v1/messages", &past)
                .uncountable()
                .is_some()
        );
        assert_eq!(
            sent("localhost:11434", "/v1/messages", &past).uncountable(),
            None
        );
        assert_eq!(MOST_WRITTEN, 1_048_576);
        // A most that isn't a whole number of tokens isn't taken for none.
        for body in [
            r#"{"max_tokens":64000.0,"stream":true}"#,
            r#"{"max_tokens":"64000","stream":true}"#,
            r#"{"max_output_tokens":1e6,"stream":true}"#,
            r#"{"max_completion_tokens":-1,"stream":true}"#,
            r#"{"max_tokens":8,"max_output_tokens":true,"stream":true}"#,
        ] {
            let odd = sent("localhost:11434", "/v1/messages", body);
            assert!(odd.uncountable().is_some(), "{body}");
        }
        let null = sent(
            anthropic,
            "/v1/messages",
            r#"{"max_tokens":null,"max_completion_tokens":8}"#,
        );
        assert_eq!((null.most, null.uncountable()), (Some(8), None));
    }
}
