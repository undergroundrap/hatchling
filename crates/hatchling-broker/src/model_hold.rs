//! What the broker knows against calling a model, and what waits for it
//! (#1444).
//!
//! A provider that refuses Hatchling's key (it's wrong, out of credit, or
//! over a spending limit) refuses it again at every call until somebody
//! changes something. A run nobody waits for would be begun again and again,
//! to be refused and do nothing. So the broker notes the refusal, and until
//! it's let go none is begun with that connection: they wait, still due.
//!
//! - **The broker's own word, never the cell's.** Only the status that came
//!   back through the broker's proxy counts, for a run's own model on its own
//!   server ([`crate::run_trail::Trail::key_told`]). What an agent writes, or
//!   exits with, neither makes a note nor clears one. A 403 can also be a
//!   refusal of what the request says, which an agent writes: one that isn't
//!   plainly about the caller is no refusal of the key ([`refuses_key`]).
//! - **Only a run's first call tells of the key.** Once a run has had an
//!   answer, a refusal may be of that one call, too large for what credit is
//!   left, say: the run fails as any, and the next one's first call tells.
//! - **One connection at a time.** A note is of one model on one server
//!   (WO-066): another provider's runs go on.
//! - **Chats are never held.** Their owner is there, and may try.
//! - **Let go** when a call sent since is answered with success, when the
//!   owner changes a key ([`key_changed`]), the model or its server
//!   ([`let_go`]), and for one run an hour ([`TRY_SECS`]), so that a limit
//!   raised elsewhere is noticed. Those that wait take turns at it
//!   ([`hold_schedules`]): one run alone may be too large for what's left.
//! - **Over once it stays so.** What waited starts as soon as a call is
//!   answered, and the owner is told that it's over a while later
//!   ([`OVER_SECS`]): refused again by then, by that one run too large, say,
//!   it's the refusal they know of. What they change themselves is answered
//!   at once.
//! - **In memory only.** After a restart what's due starts, and the first
//!   refused notes it anew: the owner is told again, since then, and not that
//!   the one before is over. An event that waited is lost, as any is.
//! - **Told once** ([`Notice`]), in the chat, and once when it's over.
//!
//! Calls that are used up until a time the provider gives hold the same,
//! until then ([`crate::used_up`]): another [`Why`], with a note of its own,
//! so that neither one's end is taken for the other's. While both are known
//! the refused key goes first. A provider that counts a call against such a
//! limit took the key: calls used up since the key was refused let go of that.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use hatchling_scheduler::{ModelHold, Timestamp};

use crate::{Config, SchedulerConfig};

/// How long after the last refusal, or the last try, one run is begun to
/// find out: an hour.
const TRY_SECS: u64 = 3600;

/// How long after a call was answered the owner is told that it's over, if
/// none was refused again: ten minutes.
pub(crate) const OVER_SECS: u64 = 600;

/// How far behind a note's last call the clock may be, in seconds, before it
/// was put back since. Two calls that end at once may be noted out of order,
/// and a clock is set right by seconds now and then.
pub(crate) const PUT_BACK_SECS: i64 = 120;

/// The most connections noted: the one refused longest ago goes past it.
pub(crate) const MAX_NOTES: usize = 32;

/// The file in the owner's directory that says when a key was last changed,
/// in Unix seconds. `secret add` is a program of its own, and the broker
/// can't read the vault's.
const KEYS_FILE: &str = "keys-changed";

/// The most read of [`KEYS_FILE`].
const MAX_FILE_BYTES: u64 = 32;

/// A model on a server, as the broker tells one connection from another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Connection {
    /// The server, as the egress names it (`host:port`).
    destination: String,
    /// The model.
    name: String,
}

impl Connection {
    /// The model `name` at `endpoint`; none when that names no server.
    pub(crate) fn of(endpoint: &str, name: &str) -> Option<Self> {
        Some(Self {
            destination: crate::model_choice::destination(endpoint)?,
            name: name.to_owned(),
        })
    }

    /// What a run started now would call.
    fn in_use(scheduler: &SchedulerConfig) -> Option<Self> {
        let server = crate::model_choice::server(scheduler);
        Self::of(server.endpoint.as_deref()?, server.name.as_deref()?)
    }

    /// Whether `destination` is its server.
    pub(crate) fn is_at(&self, destination: &str) -> bool {
        self.destination == destination
    }

    /// Its server, as the egress names it.
    pub(crate) fn destination(&self) -> &str {
        &self.destination
    }

    /// Its model.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Who runs its server, as the owner is told: the provider's name when
    /// it's a known one, else the server's address.
    pub(crate) fn who(&self) -> &str {
        crate::prices::provider_of(&self.destination)
            .map_or(self.destination.as_str(), |provider| provider.name())
    }
}

/// Why its provider turns Hatchling away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// It refuses the key: wrong, out of credit, or over a limit.
    Key,
    /// The model's calls are used up until then, in Unix seconds, as it says
    /// itself ([`crate::used_up::until`]).
    UsedUp {
        /// When it says to come back.
        until: i64,
    },
}

/// Whose run is begun to find out whether the key is taken again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tries {
    /// A schedule's, or a hook's.
    Schedules,
    /// One of Hatchling's own background work.
    Background,
}

/// What's known of one connection whose key is refused, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Note {
    /// When it was first turned away.
    first: i64,
    /// When it last was.
    last: i64,
    /// When the newest of the calls turned away was sent, with the key there
    /// was then.
    sent: i64,
    /// When a run was last begun to find out, and whose.
    tried: Option<(i64, Tries)>,
    /// Whether the background's work waited too, as it was last looked at.
    background_waits: bool,
}

impl Note {
    /// Whether one run may be begun at `now` to find out. A clock set far
    /// back doesn't hold it until it has caught up.
    fn try_due(self, now: i64) -> bool {
        let tried = self.tried.map(|(at, _)| at);
        let from = tried.map_or(self.last, |tried| tried.max(self.last));
        now.abs_diff(from) >= TRY_SECS
    }
}

static NOTES: Mutex<BTreeMap<Connection, Note>> = Mutex::new(BTreeMap::new());

fn notes() -> MutexGuard<'static, BTreeMap<Connection, Note>> {
    locked(&NOTES)
}

/// `list`, kept for the whole process, locked.
#[cfg(not(test))]
pub(crate) fn locked<T>(list: &'static Mutex<T>) -> MutexGuard<'static, T> {
    list.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) use crate::own_lists::locked;

/// The call that let a connection go, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Answer {
    /// When it was answered.
    at: i64,
    /// When the newest of the calls turned away before it was sent: a key
    /// changed since is what it was answered for.
    refused: i64,
}

/// The call that let a connection go, for each whose last note went for
/// that, and not for what the owner changed.
static ANSWERED: Mutex<BTreeMap<Connection, Answer>> = Mutex::new(BTreeMap::new());

fn answers() -> MutexGuard<'static, BTreeMap<Connection, Answer>> {
    locked(&ANSWERED)
}

/// Takes the note of `connection` out of `notes`, and keeps why: a call
/// `answered` then, or `None` for anything else. Whoever finds the note gone
/// finds why too, as `notes` is locked until both are done.
fn forget(notes: &mut BTreeMap<Connection, Note>, connection: &Connection, answered: Option<i64>) {
    let gone = notes.remove(connection);
    let mut answers = answers();
    answers.remove(connection);
    if let Some(at) = answered {
        if answers.len() >= MAX_NOTES {
            let oldest = answers.iter().min_by_key(|(_, answer)| answer.at);
            if let Some(oldest) = oldest.map(|(connection, _)| connection.clone()) {
                answers.remove(&oldest);
            }
        }
        let refused = gone.map_or(at, |note| note.sent);
        answers.insert(connection.clone(), Answer { at, refused });
    }
}

/// Whether a reply of `status` with `body` refuses the key, or what the key
/// may do.
///
/// A 401 and a 402 do. A 403 may be a refusal of what was asked, by the
/// provider's moderation, a firewall before it, or a server it passed the
/// request on to: it's the key's only as an API's own error object that names
/// nothing flagged and no other server. Its words are read for that alone,
/// and never kept, logged or shown.
pub(crate) fn refuses_key(status: u16, body: &[u8]) -> bool {
    if status != 403 {
        return hatchling_model::refused_key(status);
    }
    let Ok(reply) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    let Some(error) = reply.get("error").and_then(serde_json::Value::as_object) else {
        return false;
    };
    let metadata = error.get("metadata");
    !["reasons", "flagged_input", "raw", "provider_name"]
        .iter()
        .any(|name| metadata.is_some_and(|metadata| metadata.get(name).is_some()))
}

/// Notes that `connection`'s provider turned a call sent at `sent` away at
/// `at`, for `why`.
pub(crate) fn turned_away(connection: &Connection, why: Why, sent: i64, at: i64) {
    if let Why::UsedUp { until } = why {
        crate::used_up::turned_away(connection, until, sent, at);
        // It took the key, to count the call: what waits, waits for the time.
        if key_taken(connection, sent, at) {
            tracing::info!(
                server = %connection.destination,
                model = %connection.name,
                "the model's provider takes Hatchling's key again, and its calls are used up"
            );
        }
        return;
    }
    let mut notes = notes();
    if let Some(note) = notes.get_mut(connection) {
        note.last = at;
        note.sent = note.sent.max(sent);
        return;
    }
    if notes.len() >= MAX_NOTES {
        let oldest = notes.iter().min_by_key(|(_, note)| note.last);
        if let Some(oldest) = oldest.map(|(connection, _)| connection.clone()) {
            forget(&mut notes, &oldest, None);
        }
    }
    tracing::warn!(
        server = %connection.destination,
        model = %connection.name,
        "the model's provider refuses Hatchling's key: what nobody waits for waits until it takes it again"
    );
    notes.insert(
        connection.clone(),
        Note {
            first: at,
            last: at,
            sent,
            tried: None,
            background_waits: false,
        },
    );
}

/// Lets `connection` go: a call to it sent at `sent` was answered with
/// success at `at`. One that was on its way as another was turned away says
/// nothing about now.
pub(crate) fn answered(connection: &Connection, sent: i64, at: i64) {
    crate::used_up::answered(connection, sent, at);
    if key_taken(connection, sent, at) {
        tracing::info!(
            server = %connection.destination,
            model = %connection.name,
            "the model's provider takes Hatchling's key again: what waited can run"
        );
    }
}

/// Lets go of `connection`'s refused key, as a call sent at `sent` and
/// answered at `at` shows it was taken, and returns whether there was one.
/// Not for one that was on its way as another was refused, unless the clock
/// was put back since.
fn key_taken(connection: &Connection, sent: i64, at: i64) -> bool {
    let mut notes = notes();
    let taken = notes
        .get(connection)
        .is_some_and(|note| sent > note.last || at < note.last.saturating_sub(PUT_BACK_SECS));
    if taken {
        forget(&mut notes, connection, Some(at));
    }
    drop(notes);
    taken
}

/// Lets go what runs call now, as the owner chose the model or its server:
/// whatever was known against it, they've looked at it since.
pub(crate) fn let_go(scheduler: &SchedulerConfig) {
    if let Some(connection) = Connection::in_use(scheduler) {
        forget(&mut notes(), &connection, None);
        crate::used_up::let_go(&connection);
    }
}

/// Whether what nobody waits for may be begun at `now`, with the connection
/// a run would use: not while its key is refused, but for one try an hour,
/// nor while its calls are used up, when there's none.
pub(crate) fn hold(scheduler: &SchedulerConfig, now: Timestamp) -> ModelHold {
    let Some(connection) = Connection::in_use(scheduler) else {
        return ModelHold::Off;
    };
    let changed = keys_changed(&scheduler.owner_dir());
    let key = hold_for_key(&connection, changed, now);
    if key != ModelHold::Off {
        return key;
    }
    if crate::used_up::holds(&connection, changed, now.as_second()) {
        ModelHold::On
    } else {
        ModelHold::Off
    }
}

/// [`hold`] for a refused key alone. A key `changed` since the refused call
/// was sent lets it go, however late that call was answered; a change dated
/// later than now says nothing, or it would let go every time.
fn hold_for_key(connection: &Connection, changed: Option<i64>, now: Timestamp) -> ModelHold {
    let mut notes = notes();
    let Some(note) = notes.get(connection).copied() else {
        return ModelHold::Off;
    };
    if changed.is_some_and(|changed| changed >= note.sent && changed <= now.as_second()) {
        forget(&mut notes, connection, None);
        drop(notes);
        tracing::info!(server = %connection.destination, "a key was changed since the model's provider refused it: what waited can run");
        return ModelHold::Off;
    }
    if note.try_due(now.as_second()) {
        ModelHold::OneTry
    } else {
        ModelHold::On
    }
}

/// [`hold`], for the schedules and hooks, which are looked at first: every
/// other try is left to the background's work when that waits too, or one
/// schedule whose run is always refused would take each.
pub(crate) fn hold_schedules(scheduler: &SchedulerConfig, now: Timestamp) -> ModelHold {
    let hold = hold(scheduler, now);
    let note = Connection::in_use(scheduler).and_then(|own| notes().get(&own).copied());
    let left = note.is_some_and(|note| {
        note.background_waits && matches!(note.tried, Some((_, Tries::Schedules)))
    });
    if hold == ModelHold::OneTry && left {
        ModelHold::On
    } else {
        hold
    }
}

/// Notes that a run was begun at `now` to find out whether the provider
/// still turns Hatchling away, and whose: the next is an hour on.
pub(crate) fn tried(scheduler: &SchedulerConfig, now: Timestamp, whose: Tries) {
    if let Some(connection) = Connection::in_use(scheduler) {
        if let Some(note) = notes().get_mut(&connection) {
            note.tried = Some((now.as_second(), whose));
        }
    }
}

/// Notes whether the background's work `waits` for the model, each time it's
/// looked at. Offered a try it has no use for, it doesn't: the schedules have
/// that one a minute later.
pub(crate) fn background_waits(scheduler: &SchedulerConfig, waits: bool) {
    if let Some(connection) = Connection::in_use(scheduler) {
        if let Some(note) = notes().get_mut(&connection) {
            note.background_waits = waits;
        }
    }
}

/// Notes that something due waits for the model, whose calls may be used up:
/// the owner hears of that only then ([`crate::used_up`]).
pub(crate) fn waits(scheduler: &SchedulerConfig) {
    if let Some(connection) = Connection::in_use(scheduler) {
        crate::used_up::waits(&connection);
    }
}

/// What a run started now would call: the model, its server, and the key there
/// is, as far as when one was last changed says. To be compared with another
/// alone: how often a run was turned away says nothing of what it calls next
/// ([`hatchling_scheduler::Dispatcher::runs_call`]).
pub(crate) fn runs_call(scheduler: &SchedulerConfig) -> String {
    let changed = keys_changed(&scheduler.owner_dir());
    format!("{:?} {changed:?}", Connection::in_use(scheduler))
}

/// When a key was last changed, as [`KEYS_FILE`] in `dir` says.
fn keys_changed(dir: &Path) -> Option<i64> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(dir.join(KEYS_FILE))
        .ok()?
        .take(MAX_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    text.trim().parse().ok()
}

/// Says a key was changed at `now`, for the running broker to find: what a
/// refused key holds then goes on at its next look, not in an hour. Nothing
/// with no schedules, as then nothing waits. It says when, and never which.
pub(crate) fn key_changed(
    scheduler: &SchedulerConfig,
    owner: Option<(u32, u32)>,
    now: Timestamp,
) -> Result<(), hatchling_sys::Error> {
    let dir = scheduler.owner_dir();
    if !scheduler.enabled() || !dir.is_dir() {
        return Ok(());
    }
    let said = now.as_second().to_string();
    hatchling_sys::replace_file(&dir.join(KEYS_FILE), said.as_bytes(), owner)
}

/// What the owner was told of a provider that turns Hatchling away, by this
/// broker.
#[derive(Debug, Default)]
pub(crate) struct Notice {
    /// The connection they were told of, and since when it was turned away:
    /// they haven't been told that it's over.
    told: Option<(Connection, i64)>,
    /// What they were told of calls used up.
    used_up: crate::used_up::Told,
}

impl Notice {
    /// Looks at `now` at what runs call, and tells the owner what they're to
    /// know of it: that its provider refuses the key, or that its calls are
    /// used up, and when that's over.
    pub(crate) fn look(&mut self, config: &Config, now: Timestamp) {
        if !config.scheduler.enabled() {
            return;
        }
        let own = Connection::in_use(&config.scheduler);
        let own = own.as_ref();
        let used_up = own.is_some_and(|own| crate::used_up::holds(own, None, now.as_second()));
        self.look_at_key(config, own, used_up, now);
        let refused = own.is_some_and(|own| notes().contains_key(own));
        self.used_up.look(config, own, refused, now);
        if used_up && !refused && self.used_up.waiting() {
            // What waited for the key waits for that now: its end is theirs.
            self.told = None;
        }
    }

    /// Looks at `now` at the key of `own`: tells the owner once that its
    /// provider refuses the key, and once when that's over. While no app can
    /// be told it's tried again, and what's over by then is never told of.
    /// Over because a call was answered, it's told of [`OVER_SECS`] later;
    /// refused again before that, it's the refusal they were told of. Not
    /// while its calls are `used_up`: what waited can't run yet.
    fn look_at_key(
        &mut self,
        config: &Config,
        own: Option<&Connection>,
        used_up: bool,
        now: Timestamp,
    ) {
        let refused = own.and_then(|connection| {
            let first = notes().get(connection)?.first;
            Some((connection.clone(), first))
        });
        if refused == self.told || (refused.is_none() && used_up) {
            return;
        }
        if let Some(answered) = self.answered(config, own, now) {
            // Until when: it was refused again, or now.
            let until = refused
                .as_ref()
                .map_or(now.as_second(), |(_, first)| *first);
            if until.abs_diff(answered) < OVER_SECS {
                if refused.is_some() {
                    self.told = refused;
                }
                return;
            }
        }
        let zone = hatchling_scheduler::system_zone();
        let text = match (&refused, &self.told) {
            (Some((connection, first)), _) => {
                refused_words(connection.who(), *first, now.as_second(), zone.as_deref())
            }
            (None, Some((connection, _))) => over_words(connection.who()),
            (None, None) => return,
        };
        if crate::held_notice::tell(config, &text) {
            self.told = refused;
        }
    }

    /// When a call was answered that let go what they were told of: none
    /// once runs call another connection than `own`, or the owner changed a
    /// key since the last call that was refused, as they then wait to hear.
    fn answered(&self, config: &Config, own: Option<&Connection>, now: Timestamp) -> Option<i64> {
        let (told, _) = self.told.as_ref()?;
        if own != Some(told) {
            return None;
        }
        let Answer { at, refused } = answers().get(told).copied()?;
        let changed = keys_changed(&config.scheduler.owner_dir());
        let since = changed.is_some_and(|changed| changed >= refused && changed <= now.as_second());
        (!since).then_some(at)
    }
}

/// What the owner is told as `who` refuses the key, `since` then, read in
/// `zone`: UTC when the machine's isn't known.
fn refused_words(who: &str, since: i64, now: i64, zone: Option<&str>) -> String {
    let when = said_time(since, now, zone);
    format!(
        "{who} has refused Hatchling's key since {when}. What runs on its own waits until the key is taken again: what you scheduled, what starts on an event, and keeping your memory. A script you approved needs no model, and still runs. Look at the key, or its spending limit, at {who}. Hatchling tries again once an hour, and at once when you give it a new key. You can go on trying in the chat."
    )
}

/// What the owner is told once `who` is no longer known to refuse the key.
fn over_words(who: &str) -> String {
    format!("What waited because {who} refused Hatchling's key can run again.")
}

/// `since` as the owner's clock shows it ([`clock`]).
fn said_time(since: i64, now: i64, zone: Option<&str>) -> String {
    clock(since, now, zone).unwrap_or_else(|| String::from("a while ago"))
}

/// The time `at` as the owner's clock shows it, in `zone`, or in UTC when
/// that isn't known: the time alone on the day of `now`, with the date before
/// it on another. `None` when there's no such time.
pub(crate) fn clock(at: i64, now: i64, zone: Option<&str>) -> Option<String> {
    let read = |at| {
        zone.and_then(|zone| Some((hatchling_scheduler::local_time(at, zone)?, "")))
            .or_else(|| Some((hatchling_scheduler::local_time(at, "UTC")?, " UTC")))
    };
    let ((at, suffix), (now, _)) = (read(at)?, read(now)?);
    let today = now.split_once(' ').map(|(day, _)| day);
    let said = at
        .split_once(' ')
        .filter(|(day, _)| Some(*day) == today)
        .map_or(at.as_str(), |(_, time)| time);
    Some(format!("{said}{suffix}"))
}

#[cfg(test)]
#[path = "model_hold_tests.rs"]
mod tests;
