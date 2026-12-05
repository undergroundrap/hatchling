//! `hatchling-broker limits`: the owner's usage limits, from a terminal
//! (WO-066).
//!
//! For a headless install, or when the app isn't open. A client of the
//! local API, as `skills` and `schedule` are: run as the owner, without
//! `sudo`. It reads the report Settings › Usage shows (`read_usage`), and
//! sets a limit with the action Settings uses (`set_usage_limits`), so the
//! same checks hold, the owner's connection alone among them.
//!
//! That action sets every limit at once. A change reads the limits first,
//! on the same connection, and sends them back with the one changed, so a
//! limit changed in the app in the instant between is replaced, as it
//! would be by a second Settings window.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use hatchling_core::cli::EX_USAGE;
use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::ui::{
    ActionRefusal, UI_SCHEMA_VERSION, UiAction, UiActionResult, UiRequest, UiResponse, UsageLimits,
    UsageReport,
};

use crate::schedule_cli::socket;
use crate::usage::{MAX_LIMIT_MICRO_USD, MAX_LIMIT_TOKENS, dollars, grouped};

/// How long the broker has to answer each request.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The usage, for a command that doesn't parse.
pub const USAGE: &str = "\
Usage:
  hatchling-broker limits
  hatchling-broker limits set day-spend | month-spend <dollars>
  hatchling-broker limits set day-tokens | month-tokens <tokens>
  hatchling-broker limits clear day-spend | month-spend | day-tokens | month-tokens

Run it as yourself, not with sudo. With nothing after it, it shows what model
calls have cost and used today and this month, against each limit you set.
A spend limit is in US dollars, as 100 or 12.50, and holds only calls to
OpenAI's, Anthropic's or OpenRouter's API; 0 allows none. A token limit is a
number of tokens, as 2000000, 2M or 1.5K, and holds every model call. `clear`
takes a limit away. These are the limits in Settings › Usage.";

/// One of the owner's four limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// What paid calls may cost in a day.
    DaySpend,
    /// What paid calls may cost in a calendar month.
    MonthSpend,
    /// The most tokens in a day.
    DayTokens,
    /// The most tokens in a calendar month.
    MonthTokens,
}

impl Limit {
    /// The limit called `name` on the command line.
    fn named(name: &str) -> Option<Self> {
        match name {
            "day-spend" => Some(Self::DaySpend),
            "month-spend" => Some(Self::MonthSpend),
            "day-tokens" => Some(Self::DayTokens),
            "month-tokens" => Some(Self::MonthTokens),
            _ => None,
        }
    }

    /// Whether it's in dollars.
    const fn is_spend(self) -> bool {
        matches!(self, Self::DaySpend | Self::MonthSpend)
    }

    /// Its place among `limits`.
    const fn of(self, limits: &mut UsageLimits) -> &mut Option<u64> {
        match self {
            Self::DaySpend => &mut limits.daily_spend_micro_usd,
            Self::MonthSpend => &mut limits.monthly_spend_micro_usd,
            Self::DayTokens => &mut limits.daily_tokens,
            Self::MonthTokens => &mut limits.monthly_tokens,
        }
    }

    /// What it's called, in a sentence.
    const fn words(self) -> &'static str {
        match self {
            Self::DaySpend => "daily spend limit",
            Self::MonthSpend => "monthly spend limit",
            Self::DayTokens => "daily token limit",
            Self::MonthTokens => "monthly token limit",
        }
    }

    /// `amount` in its unit, as the owner reads it.
    fn shown(self, amount: u64) -> String {
        if self.is_spend() {
            limit_dollars(amount)
        } else {
            format!("{} tokens", grouped(amount))
        }
    }
}

/// A spend limit of `micro` millionths of a dollar, as the app shows one.
///
/// Whole dollars plain, a fraction to the digit it was set to, cents at
/// least (`$100`, `$12.50`, `$0.001`). Never rounded, so a limit is never
/// shown as more than it is.
#[must_use]
pub fn limit_dollars(micro: u64) -> String {
    let (whole, fraction) = (micro / 1_000_000, micro % 1_000_000);
    if fraction == 0 {
        return format!("${}", grouped(whole));
    }
    let digits = format!("{fraction:06}");
    let digits = digits.trim_end_matches('0');
    format!("${}.{digits:0<2}", grouped(whole))
}

/// One parsed `limits` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Show the usage and the limits.
    Show,
    /// Set `limit` to `to`: millionths of a dollar for a spend limit,
    /// tokens for a token limit.
    Set {
        /// Which.
        limit: Limit,
        /// To what.
        to: u64,
    },
    /// Take `limit` away.
    Clear {
        /// Which.
        limit: Limit,
    },
}

/// Parses the arguments after `limits`.
///
/// # Errors
///
/// When they aren't a command, saying why.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let limit = |name: &str| {
        Limit::named(name).ok_or_else(|| {
            format!(
                "there's no limit called {name}: it's day-spend, month-spend, day-tokens or month-tokens"
            )
        })
    };
    match words.as_slice() {
        [] => Ok(Command::Show),
        ["set", name, amount] => {
            let limit = limit(name)?;
            let to = if limit.is_spend() {
                parse_dollars(amount).ok_or_else(|| {
                    format!(
                        "{amount} isn't an amount in dollars: write it as 100 or 12.50, from 0 up to {}",
                        dollars(MAX_LIMIT_MICRO_USD)
                    )
                })?
            } else {
                parse_tokens(amount).ok_or_else(|| {
                    format!(
                        "{amount} isn't a number of tokens: write it as 2000000 or 2M, from 1 up to {}",
                        grouped(MAX_LIMIT_TOKENS)
                    )
                })?
            };
            Ok(Command::Set { limit, to })
        }
        ["clear", name] => Ok(Command::Clear {
            limit: limit(name)?,
        }),
        _ => Err(String::from("that isn't a limits command")),
    }
}

/// A spend limit as the owner wrote it, in millionths of a dollar.
///
/// It's read as the app reads one: a dollar sign read past, commas only
/// between thousands (so `12,50` is no limit of $1,250), and up to six
/// decimals. None for what isn't one, or is past [`MAX_LIMIT_MICRO_USD`].
#[must_use]
pub fn parse_dollars(text: &str) -> Option<u64> {
    let written = text.trim();
    let written = written.strip_prefix('$').unwrap_or(written);
    let (whole, fraction) = written.split_once('.').unwrap_or((written, ""));
    if written.contains('.') && !(1..=6).contains(&fraction.len()) {
        return None;
    }
    let groups: Vec<&str> = whole.split(',').collect();
    let grouped_right = groups.len() == 1
        || (groups
            .first()
            .is_some_and(|first| (1..=3).contains(&first.len()))
            && groups.iter().skip(1).all(|group| group.len() == 3));
    let digits: String = groups.concat();
    if digits.is_empty()
        || !grouped_right
        || !digits
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let micro = digits
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(format!("{fraction:0<6}").parse::<u64>().ok()?)?;
    (micro <= MAX_LIMIT_MICRO_USD).then_some(micro)
}

/// A token limit as the owner wrote it.
///
/// It's read as the app reads one: thousands may be set apart with
/// commas, underscores or spaces, and K, M or B multiply, a fraction
/// rounded to the nearest token (`1.5K` is 1,500). The app works in
/// floating point; this is exact, with at most 18 decimals, so a fraction
/// a hair from half a token may round the other way. None for what isn't
/// one, or is past [`MAX_LIMIT_TOKENS`].
#[must_use]
pub fn parse_tokens(text: &str) -> Option<u64> {
    let written: String = text
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, ',' | '_') && !c.is_whitespace())
        .collect();
    let (number, times): (&str, u128) = [('k', 1_000), ('m', 1_000_000), ('b', 1_000_000_000)]
        .into_iter()
        .find_map(|(suffix, times)| Some((written.strip_suffix(suffix)?, times)))
        .unwrap_or((written.as_str(), 1));
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty()
        || (number.contains('.') && fraction.is_empty())
        || fraction.len() > 18
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let scale = 10_u128.pow(u32::try_from(fraction.len()).ok()?);
    let part = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u128>().ok()?
    };
    // Half a token and up rounds up, as the app's Math.round does.
    let tokens = whole
        .parse::<u128>()
        .ok()?
        .checked_mul(times)?
        .checked_add((part * times * 2 + scale) / (scale * 2))?;
    u64::try_from(tokens)
        .ok()
        .filter(|tokens| (1..=MAX_LIMIT_TOKENS).contains(tokens))
}

/// A connection to the broker, said hello on, that asks one action at a
/// time and takes its own answer.
pub struct Session<'a> {
    stream: &'a UnixStream,
    asked: u32,
}

impl<'a> Session<'a> {
    /// Says hello on `stream`.
    ///
    /// # Errors
    ///
    /// What went wrong, in a sentence.
    pub fn open(stream: &'a UnixStream) -> Result<Self, String> {
        let session = Self { stream, asked: 0 };
        session.send(&UiRequest::Hello {
            schema_version: UI_SCHEMA_VERSION,
            client: String::from("hatchling-broker limits"),
            token: None,
        })?;
        match session.receive()? {
            UiResponse::Welcome { .. } => Ok(session),
            UiResponse::Incompatible { message, .. } => Err(message),
            UiResponse::Event(_) | UiResponse::ActionResult { .. } => {
                Err(String::from("the broker didn't say hello"))
            }
        }
    }

    /// Asks `action`, and its answer.
    ///
    /// # Errors
    ///
    /// What went wrong, in a sentence.
    pub fn ask(&mut self, action: UiAction) -> Result<UiActionResult, String> {
        self.asked += 1;
        let request_id = format!("limits-{}", self.asked);
        self.send(&UiRequest::Action {
            request_id: request_id.clone(),
            action,
        })?;
        loop {
            match self.receive()? {
                UiResponse::ActionResult {
                    request_id: answered,
                    result,
                } if answered == request_id => return Ok(result),
                // Nothing is subscribed to, but whatever else arrives
                // isn't the answer.
                UiResponse::Welcome { .. }
                | UiResponse::Incompatible { .. }
                | UiResponse::Event(_)
                | UiResponse::ActionResult { .. } => {}
            }
        }
    }

    /// Sends `request`.
    fn send(&self, request: &UiRequest) -> Result<(), String> {
        let bytes = serde_json::to_vec(request).map_err(|error| error.to_string())?;
        write_frame(self.stream, &bytes)
            .map_err(|error| format!("couldn't reach the broker: {error}"))
    }

    /// The next response.
    fn receive(&self) -> Result<UiResponse, String> {
        let bytes = read_frame(self.stream).map_err(|error| {
            String::from(if waited_out(&error) {
                "the broker didn't answer in time: it may be busy, or its log says why"
            } else {
                "the broker closed the connection: run this as Hatchling's owner, without sudo"
            })
        })?;
        serde_json::from_slice(&bytes)
            .map_err(|_| String::from("the broker answered with something this command can't read"))
    }
}

/// The usage report in `result`, or why there's none.
///
/// # Errors
///
/// When the broker refused, or answered with something else, saying why.
pub fn usage_of(result: UiActionResult) -> Result<UsageReport, String> {
    if let UiActionResult::Usage { usage } = result {
        return Ok(usage);
    }
    let UiActionResult::Refused { reason } = result else {
        return Err(String::from("the broker answered with something else"));
    };
    Err(String::from(match reason {
        ActionRefusal::NotGranted | ActionRefusal::NotConnected => {
            "this connection may not read or set the limits: run this as Hatchling's owner"
        }
        ActionRefusal::BadRequest => {
            "the broker doesn't keep a limit like that, so nothing changed"
        }
        ActionRefusal::Unavailable => {
            "Hatchling couldn't read or set its limits, so nothing changed: scheduling may be off, or its log says why"
        }
    }))
}

/// One line of the report: what's `used` against `limit`.
fn against(name: &str, used: &str, limit: Option<String>) -> String {
    format!(
        "{name:<18} {used}, {}",
        limit.map_or_else(
            || String::from("no limit"),
            |limit| format!("limit {limit}")
        )
    )
}

/// The usage and the limits in `report`, as the owner reads them.
#[must_use]
pub fn describe(report: &UsageReport) -> Vec<String> {
    if !report.counted {
        return vec![String::from(
            "Hatchling isn't counting model usage here: scheduling is off, so it runs no chats or scheduled work, and no limit applies.",
        )];
    }
    let (limits, spent) = (&report.limits, &report.spent);
    let spend_limit = |limit: Option<u64>| {
        limit.map(|limit| {
            if limit == 0 {
                String::from("$0, no paid calls")
            } else {
                limit_dollars(limit)
            }
        })
    };
    // A $0 limit is said above as no paid calls: it doesn't turn.
    let reached =
        |used: u64, limit: Option<u64>| limit.is_some_and(|limit| limit > 0 && used >= limit);
    let mut lines = vec![
        against(
            "Spend today:",
            &dollars(spent.cost_today_micro_usd),
            spend_limit(limits.daily_spend_micro_usd),
        ),
        against(
            "Spend this month:",
            &dollars(spent.cost_month_micro_usd),
            spend_limit(limits.monthly_spend_micro_usd),
        ),
        against(
            "Tokens today:",
            &grouped(spent.today),
            limits.daily_tokens.map(grouped),
        ),
        against(
            "Tokens this month:",
            &grouped(spent.month),
            limits.monthly_tokens.map(grouped),
        ),
    ];
    if reached(spent.cost_today_micro_usd, limits.daily_spend_micro_usd)
        || reached(spent.cost_month_micro_usd, limits.monthly_spend_micro_usd)
    {
        lines.push(String::from(
            "A spend limit is reached: Hatchling makes no paid model call until it turns, or you raise it.",
        ));
    }
    if reached(spent.today, limits.daily_tokens) || reached(spent.month, limits.monthly_tokens) {
        lines.push(String::from(
            "A token limit is reached: Hatchling makes no model call until it turns, or you raise it.",
        ));
    }
    let month = if spent.month_of.is_empty() {
        String::new()
    } else {
        format!("This month is {}. ", spent.month_of)
    };
    lines.push(format!(
        "{month}A day turns at midnight and a month on the 1st, on this machine's clock."
    ));
    if !report.prices_of.is_empty() {
        lines.push(format!(
            "Costs are at the providers' list prices of {}.",
            report.prices_of
        ));
    }
    lines
}

/// Whether `error` is a read that waited its time out, not a close.
fn waited_out(error: &hatchling_core::Error) -> bool {
    matches!(
        error,
        hatchling_core::Error::FrameIo { source }
            if matches!(source.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
    )
}

/// Carries out `command`, asking the broker with `ask`.
fn run(
    command: Command,
    mut ask: impl FnMut(UiAction) -> Result<UiActionResult, String>,
) -> Result<Vec<String>, String> {
    let report = usage_of(ask(UiAction::ReadUsage {})?)?;
    let (limit, to) = match command {
        Command::Show => return Ok(describe(&report)),
        Command::Set { limit, to } => (limit, Some(to)),
        Command::Clear { limit } => (limit, None),
    };
    if !report.counted {
        return Err(describe(&report).concat());
    }
    let mut limits = report.limits;
    *limit.of(&mut limits) = to;
    let now = usage_of(ask(UiAction::SetUsageLimits { limits }).map_err(|why| {
        format!("{why}. The change may or may not have been made: run this with nothing after `limits` to see")
    })?)?;
    let mut kept = now.limits;
    let said = match *limit.of(&mut kept) {
        None => format!("The {} is cleared.", limit.words()),
        Some(0) if limit.is_spend() => format!(
            "The {} is now $0: Hatchling makes no paid model call.",
            limit.words()
        ),
        Some(set) => format!("The {} is now {}.", limit.words(), limit.shown(set)),
    };
    let mut lines = vec![said];
    lines.extend(describe(&now));
    Ok(lines)
}

/// Runs `command` against the broker at the API socket `path`, on a
/// connection of its own.
fn run_at(path: &Path, command: Command, answer_within: Duration) -> Result<Vec<String>, String> {
    let stream = UnixStream::connect(path).map_err(|error| {
        format!(
            "can't reach Hatchling's API at {} ({error}): is it running, with HATCHLING_API_SOCKET set if it's elsewhere?",
            path.display()
        )
    })?;
    stream
        .set_read_timeout(Some(answer_within))
        .map_err(|error| error.to_string())?;
    let mut session = Session::open(&stream)?;
    run(command, |action| session.ask(action))
}

/// Runs `limits` with `args`, the arguments after it.
#[must_use]
pub fn limits_main(program: &str, args: &[String]) -> ExitCode {
    let command = match parse(args) {
        Ok(command) => command,
        Err(why) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program} limits: {why}\n\n{USAGE}"
            );
            return ExitCode::from(EX_USAGE);
        }
    };
    match run_at(
        &socket(|key| std::env::var(key).ok()),
        command,
        ANSWER_TIMEOUT,
    ) {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{program} limits: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
