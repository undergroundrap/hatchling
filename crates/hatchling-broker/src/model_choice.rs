//! The model the owner chose in the app, used over the one the operator
//! set: what every run from then on calls.
//!
//! The operator sets the model's server and a model
//! (`HATCHLING_SCHEDULER_MODEL_ENDPOINT`, `HATCHLING_SCHEDULER_MODEL_NAME`).
//! The owner may choose another model on the same server, from the app,
//! with no file to edit and no restart. Only the model's name changes:
//! the server, which is where the owner's words go, stays the operator's
//! (its grant, its allowlist, its credential).
//!
//! The choice is kept in the broker-owned owner directory
//! ([`crate::config::SchedulerConfig::owner_dir`]), written whole beside
//! and put in place, and read when each run starts. A name is checked
//! before it's kept ([`valid_name`]), and, when the server lists its
//! models, must be one of them.
//!
//! **More servers.** The operator may set up other model servers too
//! ([`OtherModel`]): a second in the service's settings, and any number
//! more in [`crate::model_servers`]: a local one and hosted ones, say.
//! The owner may then switch between them from the app ([`switch_to`]),
//! as the work needs, again with no file to edit and no restart. Which
//! one the owner uses is kept beside the model's choice ([`SERVER_FILE`]),
//! by its name and endpoint.
//!
//! The threat is the owner's words going somewhere the operator didn't
//! allow. So the owner chooses between the servers the operator set up,
//! in root-owned settings and files, and no other; a switch is refused
//! unless egress grants the server, for runs and for the chat both; and
//! the app asks the owner before a switch, saying where their words will
//! go. A model chosen on one server is one of its own, so a switch
//! forgets it. Nor is a choice made for one server ever kept for another:
//! it says which server the owner was [`Shown`], and is refused once
//! another answers, however late it comes (#1441). The server is kept with
//! the choice too ([`MODEL_FOR_FILE`]): one kept as the operator's settings
//! change under it isn't used on whatever server they name next. One an
//! older version kept says none, so the broker holds it to the server in
//! use as it starts ([`hold_to_its_server`]).
//!
//! **A model that's charged for has a spend limit** (#1465). Going to one
//! from a model that costs nothing sets the limit `use-hosted` sets, when
//! the owner has none, before the choice is kept. When that can't be done
//! the model stays as it was ([`NotSet::NoLimit`]).

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hatchling_core::ui::{ModelServer, ModelState};

use crate::config::{OtherModel, SchedulerConfig};

/// The file in the owner directory that holds the choice.
pub const MODEL_FILE: &str = "model.json";

/// The file in the owner directory that says which server the choice in
/// [`MODEL_FILE`] is for (#1441).
///
/// A file of its own, as 0.13.0 reads [`MODEL_FILE`] and refuses it whole
/// with a field it doesn't know: going back to it must not lose the choice.
/// It's written before the choice, and names the models it's said of, so
/// that one 0.13.0 chose since isn't taken for one of them.
pub const MODEL_FOR_FILE: &str = "model-for.json";

/// The largest [`MODEL_FOR_FILE`] read: a server and two models' names.
const MAX_FOR_BYTES: u64 = 16 * 1024;

/// Where a switch sets the choice aside until it's done.
const MODEL_ASIDE: &str = "model.json.aside";

/// The file in the owner directory that says the owner switched to
/// another server: its name and endpoint. None, and the operator's first
/// one is used.
pub const SERVER_FILE: &str = "server.json";

/// The file in the owner directory that holds how hard the owner chose
/// each model to think (WO-063), by server and model.
pub const REASONING_FILE: &str = "reasoning.json";

/// The most models a thinking choice is kept for: the earliest chosen go
/// first.
pub const MAX_REASONING_CHOICES: usize = 16;

/// The largest thinking choices file read: [`MAX_REASONING_CHOICES`] of
/// them, each a server, a model's name and an effort.
const MAX_REASONING_BYTES: u64 = 16 * 1024;

/// The longest name kept: far past any model's id.
pub const MAX_NAME: usize = 200;

/// The largest choice file read.
const MAX_FILE_BYTES: u64 = 1024;

/// How long the app waits to connect to the model's server for its list.
const CONNECT: Duration = Duration::from_secs(1);

/// How long it waits for the list.
const ANSWER: Duration = Duration::from_secs(3);

/// One write at a time.
static WRITES: Mutex<()> = Mutex::new(());

/// Holds every other write back until it's dropped. What a choice depends
/// on is read after this, or another write may land in between.
fn writing() -> MutexGuard<'static, ()> {
    #[cfg(test)]
    tests::meanwhile();
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The choice, as it's kept.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    name: String,
}

/// Which server the choice of a model is for, as it's kept.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptFor {
    /// Where it answers: none when none was set. Two servers at one address
    /// are one to a model's name, so a choice is held to the address alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    /// The models it's said of: the one chosen, and, until that's in place,
    /// the one before it, which stays in use as long.
    names: Vec<String>,
}

/// How hard the owner chose models to think, as it's kept: the latest
/// chosen last.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptReasoning {
    chosen: Vec<ReasoningChoice>,
}

/// How hard the owner chose one model on one server to think.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReasoningChoice {
    endpoint: String,
    model: String,
    reasoning: hatchling_core::ModelReasoning,
}

/// The server the owner switched to, as it's kept.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptServer {
    endpoint: String,
    /// Its name ([`OtherModel::label`]); none in a file kept before there
    /// was more than one other, which names the one at its endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

/// Whether `name` is one a model's id can be.
///
/// Letters, digits and `. _ : / - @ +`, at most [`MAX_NAME`] long: what a
/// server lists, and nothing that could be read as anything but a name,
/// in a log or a request.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-@+".contains(&byte))
}

/// The `host:port` egress reaches `endpoint` at: an `https://` server's,
/// or an `http://` one's on this machine, at port 80 unless it says, as
/// the agent reads it. None for any other.
#[must_use]
pub fn destination(endpoint: &str) -> Option<String> {
    let Some(rest) = endpoint.strip_prefix("http://") else {
        return crate::model_switch::destination_of(endpoint, false).ok();
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let port = if authority.contains(':') { "" } else { ":80" };
    crate::model_switch::destination_of(&format!("http://{authority}{port}{path}"), true).ok()
}

/// Where the operator's model servers are reached: the first's and each
/// other's `host:port`. A run is granted only its own model's of these.
#[must_use]
pub fn destinations(scheduler: &SchedulerConfig) -> std::collections::BTreeSet<String> {
    scheduler
        .model_endpoint
        .as_deref()
        .into_iter()
        .chain(
            scheduler
                .other_models
                .iter()
                .map(|other| other.endpoint.as_str()),
        )
        .filter_map(destination)
        .collect()
}

/// What `file` in `owner_dir` keeps, read whole: none when it isn't
/// there, or doesn't read (logged as `what`).
fn kept<T: serde::de::DeserializeOwned>(owner_dir: &Path, file: &str, what: &str) -> Option<T> {
    kept_within(owner_dir, file, what, MAX_FILE_BYTES)
}

/// [`kept`], from a file of at most `max` bytes.
fn kept_within<T: serde::de::DeserializeOwned>(
    owner_dir: &Path,
    file: &str,
    what: &str,
    max: u64,
) -> Option<T> {
    read_back(held(owner_dir, file, max), what, max)
        .ok()
        .flatten()
}

/// A file that's there and doesn't read.
struct Unread;

/// What a file holds, up to a byte more than is read back: none when it
/// isn't there.
type Held = std::io::Result<Option<Vec<u8>>>;

/// What `file` in `owner_dir` holds, up to a byte past `max`. A link, or
/// anything else that isn't a file itself, can't be read: a restore reads it
/// as root.
fn held(owner_dir: &Path, file: &str, max: u64) -> Held {
    let file = match hatchling_sys::open_regular_itself(&owner_dir.join(file)) {
        Ok(Some(file)) => file,
        Ok(None) => return Err(std::io::Error::other("it isn't a file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = Vec::new();
    file.take(max + 1).read_to_end(&mut text)?;
    Ok(Some(text))
}

/// What's kept in a file that `held` this, telling one that isn't there
/// from one that doesn't read, or is longer than `max` (logged as `what`).
fn read_back<T: serde::de::DeserializeOwned>(
    held: Held,
    what: &str,
    max: u64,
) -> Result<Option<T>, Unread> {
    let text = match held {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(error) => {
            tracing::error!(error = %error, "{what} can't be read: the configured one is used");
            return Err(Unread);
        }
    };
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= max);
    match serde_json::from_slice::<T>(&text) {
        Ok(kept) if whole => Ok(Some(kept)),
        _ => {
            tracing::error!("{what} doesn't read: the configured one is used");
            Err(Unread)
        }
    }
}

/// Whether `kept`, a server's endpoint in an owner's choice, is `endpoint`.
/// This machine is one, written as `127.0.0.1` or as `localhost`: a choice
/// made while the settings named it one way holds once they name it the
/// other ([`crate::model_mend`]).
fn chosen_at(kept: &str, endpoint: &str) -> bool {
    let written = |one: &str, other: &str| {
        crate::model_mend::usable(one).is_some_and(|written| written == other)
    };
    kept == endpoint || written(kept, endpoint) || written(endpoint, kept)
}

/// [`chosen_at`], where either may have no address: with none, only none
/// is the same.
fn same_address(kept: Option<&str>, endpoint: Option<&str>) -> bool {
    match (kept, endpoint) {
        (Some(kept), Some(endpoint)) => chosen_at(kept, endpoint),
        (kept, endpoint) => kept == endpoint,
    }
}

/// What [`MODEL_FOR_FILE`], which `held` this, says of the choice.
fn said_for(held: Held) -> Result<Option<KeptFor>, Unread> {
    read_back(held, "the server the chosen model is for", MAX_FOR_BYTES)
}

/// Whether the choice of `name` is for the server at `endpoint`, as
/// [`MODEL_FOR_FILE`], which `held` this, says.
///
/// A choice it says nothing of was made with 0.13.0, or before, and counts
/// as it did there: for the server in use, until the broker starts and holds
/// it to that one ([`hold_to_its_server`]). With one that doesn't read it
/// isn't known, so the choice isn't used.
fn is_for(held: Held, name: &str, endpoint: Option<&str>) -> bool {
    said_for(held).is_ok_and(|kept| {
        kept.is_none_or(|kept| {
            !kept.names.iter().any(|named| named == name)
                || same_address(kept.endpoint.as_deref(), endpoint)
        })
    })
}

/// The model the owner chose, kept in `owner_dir`, for whichever server:
/// none when they haven't, or it doesn't read (logged).
#[must_use]
pub fn chosen(owner_dir: &Path) -> Option<String> {
    chosen_in(held(owner_dir, MODEL_FILE, MAX_FILE_BYTES))
}

/// [`chosen`], of what [`MODEL_FILE`] `held`.
fn chosen_in(held: Held) -> Option<String> {
    let kept = read_back::<Kept>(held, "the chosen model", MAX_FILE_BYTES)
        .ok()
        .flatten()?;
    if valid_name(&kept.name) {
        Some(kept.name)
    } else {
        tracing::error!("the chosen model doesn't read: the configured one is used");
        None
    }
}

/// Whether `name`, on the server at `endpoint`, is a model that server, on
/// this machine, runs somewhere else: the egress policy refuses its calls.
#[must_use]
pub fn elsewhere(endpoint: Option<&str>, name: &str) -> bool {
    endpoint.is_some_and(|endpoint| endpoint.starts_with("http://"))
        && hatchling_egress::policy::cloud_model(name)
}

/// The model the owner chose ([`chosen`]) for the server in use, at
/// `endpoint`. For one they chose for another server ([`is_for`]), or that
/// this one runs [`elsewhere`], none: the configured one is used.
fn chosen_on(owner_dir: &Path, endpoint: Option<&str>) -> Option<String> {
    let choice = ChoiceHeld::read(owner_dir)?;
    chosen_in(choice.name)
        .filter(|name| !elsewhere(endpoint, name) && is_for(choice.server, name, endpoint))
}

/// How often the two files of a choice are read again when one of them
/// changed in between: far more than the writes of any choice.
const READ_AGAIN: usize = 32;

/// What the two files a choice is kept in hold: which model, and the server
/// it's for.
struct ChoiceHeld {
    name: Held,
    server: Held,
}

impl ChoiceHeld {
    /// Both as they stood at one moment, or a choice just made would be read
    /// with the server of the one before it: read until twice the same. The
    /// writes aren't held back for this, as another program may ask, and so
    /// may one that is writing. None when they never stand still (logged):
    /// it isn't known whose the choice is, so it isn't used.
    fn read(owner_dir: &Path) -> Option<Self> {
        let mut last = Self::once(owner_dir);
        for _ in 0..READ_AGAIN {
            let again = Self::once(owner_dir);
            if again.is_as(&last) {
                return Some(again);
            }
            last = again;
        }
        tracing::error!(
            "the chosen model kept changing as it was read: the configured one is used"
        );
        None
    }

    /// One after the other, as each stands when it's read.
    fn once(owner_dir: &Path) -> Self {
        let server = held(owner_dir, MODEL_FOR_FILE, MAX_FOR_BYTES);
        #[cfg(test)]
        tests::between_the_files();
        Self {
            name: held(owner_dir, MODEL_FILE, MAX_FILE_BYTES),
            server,
        }
    }

    /// Whether both hold what `other`'s do.
    fn is_as(&self, other: &Self) -> bool {
        self.name.as_ref().ok() == other.name.as_ref().ok()
            && self.server.as_ref().ok() == other.server.as_ref().ok()
    }
}

/// Holds an older choice to the server in use, at the broker's start.
///
/// That's one [`MODEL_FOR_FILE`] says nothing of, as 0.13.0 kept it. From
/// then on it isn't used on another server that takes this one's place
/// (#1441). When it can't be written, it's used as it was (logged).
///
/// A choice that isn't used on this server, as one it runs [`elsewhere`],
/// isn't held to it; nor is any when [`SERVER_FILE`] doesn't read, as the
/// owner may have switched to another than the one in use then. The next
/// start looks again.
pub fn hold_to_its_server(scheduler: &SchedulerConfig) {
    if !scheduler.enabled() {
        return;
    }
    let dir = scheduler.owner_dir();
    let _held = writing();
    let switch = held(&dir, SERVER_FILE, MAX_FILE_BYTES);
    if read_back::<KeptServer>(switch, "the server switched to", MAX_FILE_BYTES).is_err() {
        return;
    }
    let endpoint = server(scheduler).endpoint;
    let Some(name) = chosen_on(&dir, endpoint.as_deref()) else {
        return;
    };
    let said = said_for(held(&dir, MODEL_FOR_FILE, MAX_FOR_BYTES));
    if said.is_ok_and(|kept| kept.is_none_or(|kept| !kept.names.contains(&name))) {
        let tied = beside_for(&dir, endpoint.as_deref(), vec![name])
            .and_then(|()| in_place(&dir, MODEL_FOR_FILE).map_err(NotSet::Io));
        if let Err(error) = tied {
            tracing::warn!(
                ?error,
                "which server the chosen model is for couldn't be kept: it's used on any the settings name"
            );
        }
    }
}

/// How hard the owner chose the model `model` on the server at `endpoint`
/// to think, kept in `owner_dir` (WO-063): none when they haven't, or it
/// doesn't read (logged).
#[must_use]
pub fn reasoning_chosen(
    owner_dir: &Path,
    endpoint: &str,
    model: &str,
) -> Option<hatchling_core::ModelReasoning> {
    let kept = kept_within::<KeptReasoning>(
        owner_dir,
        REASONING_FILE,
        "the chosen thinking effort",
        MAX_REASONING_BYTES,
    )?;
    kept.chosen
        .into_iter()
        .rev()
        .find(|choice| chosen_at(&choice.endpoint, endpoint) && choice.model == model)
        .map(|choice| choice.reasoning)
}

/// The other server the owner switched to, of `others`.
///
/// It's the one `owner_dir` keeps the name and endpoint of. A server the
/// operator no longer sets up, or now sets up at another endpoint, is
/// none: the first server is used.
#[must_use]
pub fn switched<'a>(owner_dir: &Path, others: &'a [OtherModel]) -> Option<&'a OtherModel> {
    if others.is_empty() {
        return None;
    }
    let kept = kept::<KeptServer>(owner_dir, SERVER_FILE, "the server switched to")?;
    others.iter().find(|other| {
        // A switch kept before servers had names was to the other.
        chosen_at(&kept.endpoint, &other.endpoint)
            && kept.label.as_deref().unwrap_or(crate::model_servers::OTHER) == other.label
    })
}

/// The model's server runs use, and how: the operator's first one, or the
/// other, when the owner switched to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// The API's base URL.
    pub endpoint: Option<String>,
    /// The model runs call on it: the owner's choice, else the operator's.
    pub name: Option<String>,
    /// Its thinking mode.
    pub reasoning: hatchling_core::ModelReasoning,
    /// The API it speaks (WO-066).
    pub api: hatchling_core::ModelApi,
    /// Its window in tokens, as the operator declared it.
    pub context_window: Option<u32>,
    /// Whether it's the other server: the owner switched to it.
    pub other: bool,
}

/// The server, and model, runs use: what [`switched`] and [`chosen`]
/// keep, when scheduling keeps them, over what the operator set.
#[must_use]
pub fn server(scheduler: &SchedulerConfig) -> Server {
    let owner = scheduler.enabled().then(|| scheduler.owner_dir());
    let other = owner
        .as_deref()
        .and_then(|dir| switched(dir, &scheduler.other_models));
    let endpoint = other.map_or(scheduler.model_endpoint.as_deref(), |other| {
        Some(other.endpoint.as_str())
    });
    let chosen = owner.as_deref().and_then(|dir| chosen_on(dir, endpoint));
    let mut server = match other {
        Some(other) => Server {
            endpoint: Some(other.endpoint.clone()),
            name: chosen.or_else(|| Some(other.name.clone())),
            reasoning: other.reasoning,
            api: other.api,
            context_window: other.context_window,
            other: true,
        },
        None => Server {
            endpoint: scheduler.model_endpoint.clone(),
            name: chosen.or_else(|| scheduler.model_name.clone()),
            reasoning: scheduler.model_reasoning,
            api: scheduler.model_api,
            context_window: scheduler.model_context_window,
            other: false,
        },
    };
    // How hard the owner chose this model to think, over the operator's
    // (WO-063): every run reaches its model through here.
    if let (Some(dir), Some(endpoint), Some(name)) = (
        owner.as_deref(),
        server.endpoint.as_deref(),
        server.name.as_deref(),
    ) {
        if let Some(reasoning) = reasoning_chosen(dir, endpoint, name) {
            server.reasoning = reasoning;
        }
    }
    server
}

/// The model runs call: the owner's choice, when scheduling keeps one,
/// else the operator's, on the server in use ([`server`]).
#[must_use]
pub fn in_use(scheduler: &SchedulerConfig) -> Option<String> {
    server(scheduler).name
}

/// Whether the server at `endpoint` charges for its calls: its host is a
/// provider [`crate::prices`] prices.
#[must_use]
pub fn paid(endpoint: Option<&str>) -> bool {
    endpoint
        .and_then(destination)
        .is_some_and(|destination| crate::prices::provider_of(&destination).is_some())
}

/// Whether calls to `model` on the server at `endpoint` are charged for:
/// the server charges ([`paid`]), and the model isn't one it gives for
/// nothing. A model with no name counts as charged for.
#[must_use]
pub fn charged(endpoint: Option<&str>, model: Option<&str>) -> bool {
    endpoint
        .and_then(destination)
        .and_then(|destination| crate::prices::provider_of(&destination))
        .is_some_and(|provider| !model.is_some_and(|model| crate::prices::is_free(provider, model)))
}

/// Whether calls are [`charged`] for with the choice of model and server kept
/// in `owner_dir`, `scheduler`'s own or one a restore has staged.
pub(crate) fn charges(scheduler: &SchedulerConfig, owner_dir: &Path) -> bool {
    let owner_dir = scheduler.enabled().then_some(owner_dir);
    let (first, others) = (
        scheduler.model_endpoint.as_deref(),
        &scheduler.other_models[..],
    );
    let model = named(owner_dir, first, scheduler.model_name.as_deref(), others);
    charged(
        endpoint(owner_dir, first, others).as_deref(),
        model.as_deref(),
    )
}

/// Before the owner goes from the model in use to `model` at `endpoint`:
/// whether the default spend limit was set, as one costs nothing, the
/// other is charged for and no limit was there (#1465).
///
/// With no usage directory nothing is counted, and no limit would hold.
///
/// # Errors
///
/// [`NotSet::NoLimit`]: it couldn't be read or set.
fn limited(
    scheduler: &SchedulerConfig,
    endpoint: Option<&str>,
    model: Option<&str>,
) -> Result<bool, NotSet> {
    use crate::model_switch::Defaulted;
    if scheduler.usage.as_os_str().is_empty()
        || charges(scheduler, &scheduler.owner_dir())
        || !charged(endpoint, model)
    {
        return Ok(false);
    }
    match crate::model_switch::default_spend_limit(&scheduler.usage) {
        Defaulted::Set => Ok(true),
        Defaulted::Kept => Ok(false),
        Defaulted::Unreadable | Defaulted::NotWritten => Err(NotSet::NoLimit),
    }
}

/// The endpoint of the server in use, found as [`named`] finds its model:
/// the other's the owner switched to, of `others`, else `configured`.
#[must_use]
pub fn endpoint(
    owner_dir: Option<&Path>,
    configured: Option<&str>,
    others: &[OtherModel],
) -> Option<String> {
    owner_dir.and_then(|dir| switched(dir, others)).map_or_else(
        || configured.map(str::to_owned),
        |other| Some(other.endpoint.clone()),
    )
}

/// The model the chat names when a run fails, as [`in_use`] says.
///
/// It's found from the owner directory `owner_dir` (none when scheduling
/// keeps nothing), the operator's first server's `endpoint` and model
/// `configured`, and their `others`.
#[must_use]
pub fn named(
    owner_dir: Option<&Path>,
    endpoint: Option<&str>,
    configured: Option<&str>,
    others: &[OtherModel],
) -> Option<String> {
    let other = owner_dir.and_then(|dir| switched(dir, others));
    let endpoint = other.map_or(endpoint, |other| Some(other.endpoint.as_str()));
    let chosen = owner_dir.and_then(|dir| chosen_on(dir, endpoint));
    match other {
        Some(other) => chosen.or_else(|| Some(other.name.clone())),
        None => chosen.or_else(|| configured.map(str::to_owned)),
    }
}

/// The window of the server in use, as the operator declared it: what a
/// chat sizes the conversation it keeps by (#595).
///
/// The server is found as [`named`] finds it, from the owner directory
/// `owner_dir`, the first server's window `configured`, and the `others`.
#[must_use]
pub fn window(
    owner_dir: Option<&Path>,
    configured: Option<u32>,
    others: &[OtherModel],
) -> Option<u32> {
    owner_dir
        .and_then(|dir| switched(dir, others))
        .map_or(configured, |other| other.context_window)
}

/// The server the owner was shown as they chose, as [`state`] says it:
/// what a choice is for. It has no default, as a choice that doesn't say
/// can't be checked.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    /// Its name ([`ModelState::server`]): none when no other is set up, so
    /// it's the first.
    pub server: Option<&'a str>,
    /// Where it answers ([`ModelState::endpoint`]).
    pub endpoint: Option<&'a str>,
}

/// The name of the server in use, for the owner to tell it by: `current`'s,
/// the other they switched to, else the first's. None when there's no other
/// to switch to.
fn label_in_use(scheduler: &SchedulerConfig, current: Option<&OtherModel>) -> Option<String> {
    (scheduler.enabled() && !scheduler.other_models.is_empty()).then(|| {
        current.map_or_else(
            || String::from(crate::model_servers::FIRST),
            |other| other.label.clone(),
        )
    })
}

/// Refuses a choice made for a server that isn't the one in use. Asked
/// while [`writing`], so that no switch lands between this and the choice.
///
/// One shown with no name was alone, so it's the first, and still is once
/// the operator sets up a second. Its address may have been written by
/// number then ([`chosen_at`]).
///
/// # Errors
///
/// [`NotSet::Moved`]: another answers now. The log says which, by its name.
///
/// Else says where the one in use answers, as the settings have it.
fn still_in_use(scheduler: &SchedulerConfig, shown: Shown<'_>) -> Result<Option<String>, NotSet> {
    let current = switched(&scheduler.owner_dir(), &scheduler.other_models);
    let label = label_in_use(scheduler, current);
    let endpoint = current.map_or(scheduler.model_endpoint.as_deref(), |other| {
        Some(other.endpoint.as_str())
    });
    let first = crate::model_servers::FIRST;
    if label.as_deref().unwrap_or(first) == shown.server.unwrap_or(first)
        && same_address(shown.endpoint, endpoint)
    {
        return Ok(endpoint.map(str::to_owned));
    }
    tracing::warn!(
        in_use = label,
        "a choice for a model server that isn't the one in use any more was refused"
    );
    Err(NotSet::Moved)
}

/// Why a choice wasn't kept.
#[derive(Debug)]
pub enum NotSet {
    /// Scheduling is off: there's no place to keep it.
    Off,
    /// The operator set up no other server to switch to, or none by the
    /// name asked for.
    NoOther,
    /// Egress doesn't grant the server: runs, or the chat, couldn't
    /// reach it.
    NotGranted,
    /// The name is none a model's can be ([`valid_name`]).
    Invalid,
    /// The server lists its models, and this isn't one of them.
    NotOnServer,
    /// There's no model in use to choose for: no server or model is set.
    NoModel,
    /// The server named isn't where the owner was told it answers: the
    /// operator moved it since. Or a choice, or the list it was made from,
    /// is for a server that isn't the one in use any more ([`Shown`]).
    Moved,
    /// It's charged for, the owner has no spend limit, and none could be
    /// set (#1465).
    NoLimit,
    /// It couldn't be written.
    Io(std::io::Error),
    /// It couldn't be written, and the default spend limit had been set for
    /// it by then (#1465): the limit stays, and the owner is told.
    OnlyLimited(std::io::Error),
}

/// Why a choice whose file couldn't be put in place wasn't kept, once a
/// spend limit was `limited` for it or not.
const fn unkept(error: std::io::Error, limited: bool) -> NotSet {
    if limited {
        NotSet::OnlyLimited(error)
    } else {
        NotSet::Io(error)
    }
}

/// Writes `kept` whole beside `file` in the owner directory `dir`: all
/// that needs room on the disk, done before anything in use changes. It's
/// on the disk by then, or a machine cut off right after the file is put in
/// its place could be left with an empty one.
fn beside(dir: &Path, file: &str, kept: &impl serde::Serialize) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut next = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(dir.join(format!("{file}.next")))?;
    next.write_all(&serde_json::to_vec(kept)?)?;
    next.sync_all()
}

/// `done`, with a file that wasn't there no failure.
fn unless_missing(done: std::io::Result<()>) -> std::io::Result<()> {
    match done {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Writes beside [`MODEL_FOR_FILE`], in `dir`, that the models `names` are
/// chosen for the server at `endpoint`.
///
/// # Errors
///
/// [`NotSet::Invalid`]: it's too long to be read back.
fn beside_for(dir: &Path, endpoint: Option<&str>, names: Vec<String>) -> Result<(), NotSet> {
    let kept = KeptFor {
        endpoint: endpoint.map(str::to_owned),
        names,
    };
    let bytes = serde_json::to_vec(&kept).map_err(|error| NotSet::Io(error.into()))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_FOR_BYTES) {
        return Err(NotSet::Invalid);
    }
    beside(dir, MODEL_FOR_FILE, &kept).map_err(NotSet::Io)
}

/// Puts what [`beside_for`] wrote in `dir` in its place, for a choice on
/// the server at `endpoint`. A choice that isn't in use there goes first:
/// it's for another server, and what says so is written over.
fn for_in_place(dir: &Path, endpoint: Option<&str>) -> std::io::Result<()> {
    if chosen_on(dir, endpoint).is_none() {
        unless_missing(std::fs::remove_file(dir.join(MODEL_FILE)))?;
    }
    in_place(dir, MODEL_FOR_FILE)
}

/// Puts what's written beside `file` in `dir` in its place.
fn in_place(dir: &Path, file: &str) -> std::io::Result<()> {
    #[cfg(test)]
    tests::before_each_step();
    std::fs::rename(dir.join(format!("{file}.next")), dir.join(file))
}

/// Keeps `name` as the owner's choice, or forgets it with `None`.
///
/// With none, the operator's model is used again. A choice is written
/// whole beside, then put in place. `listed` is what a server lists, when it
/// does: a name must be one of them, or one with `:latest` added, and it
/// must be the list of the server in use. The choice is for the server the
/// owner was `shown`, and no other. Says whether a spend limit was set
/// first, as the module's docs say.
///
/// # Errors
///
/// [`NotSet`] says why not.
pub fn set(
    scheduler: &SchedulerConfig,
    name: Option<&str>,
    listed: Option<&Listed>,
    shown: Shown<'_>,
) -> Result<bool, NotSet> {
    if !scheduler.enabled() {
        return Err(NotSet::Off);
    }
    let dir = scheduler.owner_dir();
    let _held = writing();
    let endpoint = still_in_use(scheduler, shown)?;
    let Some(name) = name else {
        let operators = switched(&dir, &scheduler.other_models)
            .map_or(scheduler.model_name.as_deref(), |other| {
                Some(other.name.as_str())
            });
        let limited = limited(scheduler, endpoint.as_deref(), operators)?;
        unless_missing(std::fs::remove_file(dir.join(MODEL_FILE)))
            .map_err(|error| unkept(error, limited))?;
        // Said of no choice any more: left behind, it changes nothing here.
        let _ = std::fs::remove_file(dir.join(MODEL_FOR_FILE));
        return Ok(limited);
    };
    if !valid_name(name) {
        return Err(NotSet::Invalid);
    }
    // One that runs elsewhere isn't on this machine's, listed or not.
    if elsewhere(endpoint.as_deref(), name) {
        return Err(NotSet::NotOnServer);
    }
    if let Some(listed) = listed {
        if !same_address(Some(&listed.endpoint), endpoint.as_deref()) {
            return Err(NotSet::Moved);
        }
        let latest = format!("{name}:latest");
        if !listed.models.iter().any(|id| id == name || *id == latest) {
            return Err(NotSet::NotOnServer);
        }
    }
    let kept = Kept {
        name: name.to_owned(),
    };
    // The one in use stays so until this one is in its place, which it may
    // yet fail to be: until then the server is said of both.
    let before = chosen_on(&dir, endpoint.as_deref()).filter(|before| before != name);
    let is_alone = before.is_none();
    let both = before.into_iter().chain([name.to_owned()]).collect();
    beside(&dir, MODEL_FILE, &kept).map_err(NotSet::Io)?;
    beside_for(&dir, endpoint.as_deref(), both)?;
    let limited = limited(scheduler, endpoint.as_deref(), Some(name))?;
    for_in_place(&dir, endpoint.as_deref())
        .and_then(|()| in_place(&dir, MODEL_FILE))
        .map_err(|error| unkept(error, limited))?;
    if !is_alone {
        // The choice is kept by now. Were the one before it named still,
        // choosing that again with 0.13.0, on another server, wouldn't count.
        let alone = beside_for(&dir, endpoint.as_deref(), vec![name.to_owned()])
            .and_then(|()| in_place(&dir, MODEL_FOR_FILE).map_err(NotSet::Io));
        if let Err(error) = alone {
            tracing::warn!(
                ?error,
                "the model chosen before is still kept beside the new one"
            );
        }
    }
    Ok(limited)
}

/// Keeps `reasoning` as how hard the model in use thinks, from the next
/// run on, or forgets the choice with `None`, going back to the operator's
/// (WO-063).
///
/// It's kept for the server and model in use ([`server`]), never
/// any other: the owner names the effort, and the server they were `shown`,
/// which must still be the one in use. At most [`MAX_REASONING_CHOICES`]
/// are kept, the earliest chosen going first.
///
/// # Errors
///
/// [`NotSet`] says why not.
pub fn set_reasoning(
    scheduler: &SchedulerConfig,
    reasoning: Option<hatchling_core::ModelReasoning>,
    shown: Shown<'_>,
) -> Result<(), NotSet> {
    if !scheduler.enabled() {
        return Err(NotSet::Off);
    }
    // The model in use as it is while nothing else is written: a switch
    // of model or server can't land between reading it and keeping this.
    let _held = writing();
    still_in_use(scheduler, shown)?;
    let in_use = server(scheduler);
    let (Some(endpoint), Some(model)) = (in_use.endpoint, in_use.name) else {
        return Err(NotSet::NoModel);
    };
    let dir = scheduler.owner_dir();
    let mut kept = kept_within::<KeptReasoning>(
        &dir,
        REASONING_FILE,
        "the chosen thinking effort",
        MAX_REASONING_BYTES,
    )
    .unwrap_or_default();
    kept.chosen
        .retain(|choice| !chosen_at(&choice.endpoint, &endpoint) || choice.model != model);
    if let Some(reasoning) = reasoning {
        kept.chosen.push(ReasoningChoice {
            endpoint,
            model,
            reasoning,
        });
    }
    let over = kept.chosen.len().saturating_sub(MAX_REASONING_CHOICES);
    kept.chosen.drain(..over);
    // Within what's read back, or every choice would be lost: the earliest
    // go first, and one too long to keep alone isn't kept.
    let mut bytes = serde_json::to_vec(&kept).map_err(|error| NotSet::Io(error.into()))?;
    while u64::try_from(bytes.len()).map_or(true, |len| len > MAX_REASONING_BYTES) {
        if kept.chosen.len() <= 1 {
            return Err(NotSet::Invalid);
        }
        kept.chosen.remove(0);
        bytes = serde_json::to_vec(&kept).map_err(|error| NotSet::Io(error.into()))?;
    }
    let write = || -> std::io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let next = dir.join(format!("{REASONING_FILE}.next"));
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)?
            .write_all(&bytes)?;
        std::fs::rename(&next, dir.join(REASONING_FILE))
    };
    write().map_err(NotSet::Io)
}

/// Switches to another of the operator's servers with `to_other`, or
/// back to their first, from the next run on; `granted` says whether
/// egress grants a `host:port`, for runs and for the chat both.
///
/// Another is the one the owner switched to already, else the first of
/// the others: the app switches between two until it names any of them.
/// Says what [`switch_to`] does.
///
/// # Errors
///
/// [`NotSet`] says why not: there's no other server, or egress doesn't
/// grant the one switched to.
pub fn switch(
    scheduler: &SchedulerConfig,
    to_other: bool,
    granted: &dyn Fn(&str) -> bool,
) -> Result<bool, NotSet> {
    if !scheduler.enabled() {
        return Err(NotSet::Off);
    }
    let Some(first) = scheduler.other_models.first() else {
        return Err(NotSet::NoOther);
    };
    let label = to_other.then(|| {
        switched(&scheduler.owner_dir(), &scheduler.other_models)
            .unwrap_or(first)
            .label
            .clone()
    });
    switch_to(scheduler, label.as_deref(), None, granted)
}

/// Switches to the operator's server named `label`, from the next run on.
///
/// With no `label`, to their first ([`OtherModel::label`] names the
/// others). `granted` says whether egress grants a `host:port`, for runs
/// and for the chat both.
///
/// The model chosen on the old server is forgotten: it was one of its
/// own. Switching to the server in use changes nothing. With `shown`, the
/// endpoint the owner was told it answers at, a server now elsewhere is
/// refused: the owner agreed to that one. Says whether a spend limit was
/// set first, as the module's docs say.
///
/// # Errors
///
/// [`NotSet`] says why not: there's no server by that name, it moved, or
/// egress doesn't grant it.
pub fn switch_to(
    scheduler: &SchedulerConfig,
    label: Option<&str>,
    shown: Option<&str>,
    granted: &dyn Fn(&str) -> bool,
) -> Result<bool, NotSet> {
    if !scheduler.enabled() {
        return Err(NotSet::Off);
    }
    let target = match label {
        None => None,
        Some(label) => Some(
            scheduler
                .other_models
                .iter()
                .find(|other| other.label == label)
                .ok_or(NotSet::NoOther)?,
        ),
    };
    let endpoint = target.map_or(scheduler.model_endpoint.as_deref(), |other| {
        Some(other.endpoint.as_str())
    });
    if shown.is_some() && !same_address(shown, endpoint) {
        return Err(NotSet::Moved);
    }
    let reached = endpoint
        .and_then(destination)
        .is_some_and(|destination| granted(&destination));
    if !reached {
        return Err(NotSet::NotGranted);
    }
    let dir = scheduler.owner_dir();
    let _held = writing();
    let now = switched(&dir, &scheduler.other_models).map(|other| other.label.as_str());
    if now == target.map(|other| other.label.as_str()) {
        return Ok(false);
    }
    let model = target.map_or(scheduler.model_name.as_deref(), |other| {
        Some(other.name.as_str())
    });
    if let Some(target) = target {
        let kept = KeptServer {
            endpoint: target.endpoint.clone(),
            label: Some(target.label.clone()),
        };
        beside(&dir, SERVER_FILE, &kept).map_err(NotSet::Io)?;
    }
    let limited = limited(scheduler, endpoint, model)?;
    // From here on files are only renamed or removed. The choice is set
    // aside, not removed: a switch that then fails puts it back, or the
    // server in use would run its operator's model, which may be charged
    // for when the owner's choice isn't.
    let (choice, aside) = (dir.join(MODEL_FILE), dir.join(MODEL_ASIDE));
    // One an earlier switch left behind isn't this one's to put back.
    unless_missing(std::fs::remove_file(&aside))
        .and_then(|()| unless_missing(std::fs::rename(&choice, &aside)))
        .map_err(|error| unkept(error, limited))?;
    let switched = if target.is_some() {
        in_place(&dir, SERVER_FILE)
    } else {
        unless_missing(std::fs::remove_file(dir.join(SERVER_FILE)))
    };
    if let Err(error) = switched {
        if let Err(error) = unless_missing(std::fs::rename(&aside, &choice)) {
            tracing::error!(%error, "the chosen model couldn't be put back: the configured one is used");
        }
        return Err(unkept(error, limited));
    }
    // One left behind is read by nothing, and the next switch removes it.
    let _ = std::fs::remove_file(&aside);
    let _ = std::fs::remove_file(dir.join(MODEL_FOR_FILE));
    Ok(limited)
}

/// The models the server at the plain-HTTP `endpoint` lists, by id.
///
/// The same bounded `GET <endpoint>/models` with no credential that doctor
/// makes. None for a hosted endpoint, or a server that doesn't list them.
/// A model the server runs somewhere else isn't listed: the owner chooses
/// from the ones on this machine, where the app says their words stay.
#[must_use]
pub fn available(endpoint: &str) -> Option<Vec<String>> {
    let (authority, path) = crate::doctor::plain_http(endpoint)?;
    let models_path = format!("/{}/models", path.trim_end_matches('/')).replace("//", "/");
    let answer = crate::doctor::ask_within(authority, &models_path, CONNECT, ANSWER).ok()??;
    let mut ids = crate::doctor::model_ids(Some(&answer))?;
    ids.retain(|id| valid_name(id) && !hatchling_egress::policy::cloud_model(id));
    if !ids.is_empty() {
        let elsewhere = crate::model_window::elsewhere_at(authority, CONNECT, CONNECT);
        ids.retain(|id| !elsewhere.contains(id));
    }
    ids.sort();
    ids.dedup();
    Some(ids)
}

/// The models a server lists ([`available`]), and where it answers: a list
/// is one server's, and asking for it takes a while.
#[derive(Debug, Clone)]
pub struct Listed {
    endpoint: String,
    models: Vec<String>,
}

/// What the server in use lists, when it does.
#[must_use]
pub fn listed(scheduler: &SchedulerConfig) -> Option<Listed> {
    listed_at(server(scheduler).endpoint?)
}

/// What the server at `endpoint` lists, when it does.
fn listed_at(endpoint: String) -> Option<Listed> {
    let models = available(&endpoint)?;
    Some(Listed { endpoint, models })
}

/// What the server the owner was `shown` lists, when it does: only while
/// it's the one in use, so nothing is asked of an address a caller made up.
///
/// # Errors
///
/// [`NotSet::Moved`]: another answers now. [`NotSet::Off`]: scheduling is off.
pub fn listed_for(scheduler: &SchedulerConfig, shown: Shown<'_>) -> Result<Option<Listed>, NotSet> {
    if !scheduler.enabled() {
        return Err(NotSet::Off);
    }
    Ok(still_in_use(scheduler, shown)?.and_then(listed_at))
}

/// The model as it stands, with what its server `listed`, when it does:
/// what the app shows the owner.
///
/// The list of a server that isn't the one in use any more is left out, and
/// so is what one said of its model.
#[must_use]
pub fn state(scheduler: &SchedulerConfig, listed: Option<Listed>) -> ModelState {
    let asked = server(scheduler);
    let loaded = asked
        .endpoint
        .as_deref()
        .zip(asked.name.as_deref())
        .and_then(|(endpoint, name)| crate::model_window::learned(endpoint, name));
    // It takes a while to answer: what's in use is read after that.
    let server = server(scheduler);
    let loaded =
        loaded.filter(|_| (&server.endpoint, &server.name) == (&asked.endpoint, &asked.name));
    let first = ModelServer {
        label: Some(String::from(crate::model_servers::FIRST)),
        endpoint: scheduler.model_endpoint.clone(),
        name: scheduler.model_name.clone(),
    };
    let shown = |other: &OtherModel| ModelServer {
        label: Some(other.label.clone()),
        endpoint: Some(other.endpoint.clone()),
        name: Some(other.name.clone()),
    };
    // Every server, the first first, when the owner may switch at all.
    let servers: Vec<ModelServer> = if scheduler.enabled() && !scheduler.other_models.is_empty() {
        std::iter::once(first.clone())
            .chain(scheduler.other_models.iter().map(shown))
            .collect()
    } else {
        Vec::new()
    };
    // The other in use, when the owner switched to one.
    let current = scheduler
        .enabled()
        .then(|| scheduler.owner_dir())
        .and_then(|dir| switched(&dir, &scheduler.other_models));
    let label = label_in_use(scheduler, current);
    // The one the owner may switch to: the first, from another; else the
    // first of the others.
    let (in_use, switch_to) = match current {
        Some(other) => (shown(other), Some(first)),
        None => (first, scheduler.other_models.first().map(shown)),
    };
    let chosen = scheduler
        .enabled()
        .then(|| chosen_on(&scheduler.owner_dir(), in_use.endpoint.as_deref()))
        .flatten();
    let available = listed
        .filter(|listed| in_use.endpoint.as_ref() == Some(&listed.endpoint))
        .map(|listed| listed.models);
    ModelState {
        endpoint: in_use.endpoint,
        configured: in_use.name,
        chosen,
        available,
        window: loaded
            .and_then(|loaded| loaded.window)
            .or(server.context_window),
        size: loaded.map(|loaded| loaded.size).filter(|size| *size > 0),
        on_cpu: loaded
            .filter(|loaded| loaded.size > 0)
            .map(|loaded| loaded.on_cpu()),
        other: switch_to.filter(|_| scheduler.enabled()),
        switched: server.other,
        servers,
        server: label,
        // The operator's, for the server in use, and the owner's for the
        // model in use (WO-063).
        reasoning_configured: current.map_or(scheduler.model_reasoning, |other| other.reasoning),
        reasoning_chosen: scheduler
            .enabled()
            .then(|| scheduler.owner_dir())
            .zip(server.endpoint.as_deref().zip(server.name.as_deref()))
            .and_then(|(dir, (endpoint, name))| reasoning_chosen(&dir, endpoint, name)),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        /// What happens on this thread right before it next holds the
        /// writes: another change, landing in the very moment.
        static MEANWHILE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// What [`writing`] does first: once, so that what happens may write.
    pub(super) fn meanwhile() {
        if let Some(happens) = MEANWHILE.take() {
            happens();
        }
    }

    thread_local! {
        /// What looks on this thread each time a file is about to be put in
        /// its place, as if the broker stopped there.
        static STOPPED: RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { RefCell::new(None) };
    }

    /// What [`in_place`] does first.
    pub(super) fn before_each_step() {
        let looks = STOPPED.with_borrow(Clone::clone);
        if let Some(looks) = looks {
            looks();
        }
    }

    thread_local! {
        /// What happens on this thread between the reading of the two files
        /// a choice is kept in.
        static BETWEEN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// What [`ChoiceHeld::once`] does halfway: once, so that what happens
    /// may read them too.
    pub(super) fn between_the_files() {
        if let Some(happens) = BETWEEN.take() {
            happens();
        }
    }

    /// [`super::set`], for the server in use, as the owner is shown it, and
    /// the models it lists.
    fn set(
        scheduler: &SchedulerConfig,
        name: Option<&str>,
        available: Option<&[String]>,
    ) -> Result<bool, NotSet> {
        let now = state(scheduler, None);
        let listed = available.map(|models| Listed {
            endpoint: now.endpoint.clone().unwrap_or_default(),
            models: models.to_vec(),
        });
        super::set(scheduler, name, listed.as_ref(), shown(&now))
    }

    /// [`super::set_reasoning`], for the server in use, as it's shown.
    fn set_reasoning(
        scheduler: &SchedulerConfig,
        reasoning: Option<hatchling_core::ModelReasoning>,
    ) -> Result<(), NotSet> {
        let now = state(scheduler, None);
        super::set_reasoning(scheduler, reasoning, shown(&now))
    }

    /// The server `model` shows the owner.
    fn shown(model: &ModelState) -> Shown<'_> {
        Shown {
            server: model.server.as_deref(),
            endpoint: model.endpoint.as_deref(),
        }
    }

    /// What the owner directory of `scheduler` keeps: each file's name and
    /// what's in it.
    fn everything_kept(scheduler: &SchedulerConfig) -> Vec<(std::ffi::OsString, Vec<u8>)> {
        let mut kept: Vec<_> = std::fs::read_dir(scheduler.owner_dir())
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
            .collect();
        kept.sort();
        kept
    }

    fn scheduler(dir: &Path) -> SchedulerConfig {
        SchedulerConfig {
            root: dir.join("schedules"),
            model_endpoint: Some(String::from("https://models.example/v1")),
            model_name: Some(String::from("qwen3.5:9b")),
            model_context_window: Some(16384),
            ..SchedulerConfig::disabled()
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-model-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The operator's other server: a local one, beside the hosted first.
    fn local() -> OtherModel {
        OtherModel {
            label: String::from("other"),
            endpoint: String::from("http://localhost:11434/v1"),
            name: String::from("gemma4:12b"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: Some(65536),
        }
    }

    /// How hard the owner chose a model to think is used for that model
    /// on that server alone, over the operator's, from the next run; none
    /// goes back to the operator's; at most [`MAX_REASONING_CHOICES`] are
    /// kept, the latest; a file that doesn't read is the operator's
    /// (WO-063).
    #[test]
    fn the_owner_chooses_how_hard_each_model_thinks() {
        use hatchling_core::ModelReasoning::{Disabled, High, Low, ProviderDefault};
        let dir = scratch("reasoning");
        let mut config = scheduler(&dir);
        config.model_reasoning = Disabled;
        assert!(matches!(
            set_reasoning(&SchedulerConfig::disabled(), Some(High)),
            Err(NotSet::Off)
        ));
        let nameless = SchedulerConfig {
            model_name: None,
            ..config.clone()
        };
        assert!(matches!(
            set_reasoning(&nameless, Some(High)),
            Err(NotSet::NoModel)
        ));
        let serverless = SchedulerConfig {
            model_endpoint: None,
            ..config.clone()
        };
        assert!(matches!(
            set_reasoning(&serverless, Some(High)),
            Err(NotSet::NoModel)
        ));
        assert_eq!(server(&config).reasoning, Disabled);
        set_reasoning(&config, Some(High)).unwrap();
        assert_eq!(server(&config).reasoning, High);
        let now = state(&config, None);
        assert_eq!(
            (now.reasoning_configured, now.reasoning_chosen),
            (Disabled, Some(High))
        );
        // Another model on the same server: the operator's, then its own.
        set(&config, Some("big"), None).unwrap();
        assert_eq!(server(&config).reasoning, Disabled);
        assert_eq!(state(&config, None).reasoning_chosen, None);
        set_reasoning(&config, Some(Low)).unwrap();
        assert_eq!(server(&config).reasoning, Low);
        set(&config, None, None).unwrap();
        assert_eq!(server(&config).reasoning, High, "each model keeps its own");
        // The other server: its operator's, then its own.
        config.other_models = vec![local()];
        switch(&config, true, &|_| true).unwrap();
        let switched = state(&config, None);
        assert_eq!(
            (switched.reasoning_configured, switched.reasoning_chosen),
            (ProviderDefault, None)
        );
        set_reasoning(&config, Some(Low)).unwrap();
        assert_eq!(server(&config).reasoning, Low);
        switch(&config, false, &|_| true).unwrap();
        assert_eq!(server(&config).reasoning, High);
        // Chosen again, it's kept once; none goes back to the operator's.
        let count = || {
            kept_within::<KeptReasoning>(
                &config.owner_dir(),
                REASONING_FILE,
                "",
                MAX_REASONING_BYTES,
            )
            .map_or(0, |kept| kept.chosen.len())
        };
        let before = count();
        set_reasoning(&config, Some(Low)).unwrap();
        set_reasoning(&config, Some(High)).unwrap();
        assert_eq!(count(), before);
        set_reasoning(&config, None).unwrap();
        assert_eq!(server(&config).reasoning, Disabled);
        assert_eq!(count(), before - 1);
        // At most the latest MAX_REASONING_CHOICES.
        for at in 0..MAX_REASONING_CHOICES + 2 {
            set(&config, Some(&format!("m{at:02}")), None).unwrap();
            set_reasoning(&config, Some(High)).unwrap();
        }
        let kept: KeptReasoning =
            kept_within(&config.owner_dir(), REASONING_FILE, "", MAX_REASONING_BYTES).unwrap();
        assert_eq!(kept.chosen.len(), MAX_REASONING_CHOICES);
        let first = MAX_REASONING_CHOICES + 2 - MAX_REASONING_CHOICES;
        assert_eq!(
            kept.chosen.first().map(|choice| choice.model.clone()),
            Some(format!("m{first:02}"))
        );
        assert_eq!(server(&config).reasoning, High);
        // A file that doesn't read: the operator's.
        std::fs::write(
            config.owner_dir().join(REASONING_FILE),
            br#"{"chosen":[{"endpoint":1}]}"#,
        )
        .unwrap();
        assert_eq!(server(&config).reasoning, Disabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A choice says which server it's for: made for another than the one
    /// in use, by its name or by its address alone, or for none, it changes
    /// nothing, and the log names the one in use. For the one in use it's
    /// kept (#1441).
    #[test]
    fn a_choice_is_only_for_the_server_it_was_made_for() {
        use hatchling_core::ModelReasoning::{High, Low};
        let dir = scratch("made-for");
        let mut config = scheduler(&dir);
        // Two that share an address, so that only the name tells them apart.
        config.other_models = vec![
            local(),
            OtherModel {
                label: String::from("twin"),
                ..local()
            },
        ];
        switch_to(&config, Some("twin"), None, &|_| true).unwrap();
        set(&config, Some("big"), None).unwrap();
        set_reasoning(&config, Some(Low)).unwrap();
        let before = everything_kept(&config);
        let (twin, here) = (Some("twin"), Some("http://localhost:11434/v1"));
        for (server, endpoint) in [
            (Some("first"), Some("https://models.example/v1")),
            (Some("first"), here),
            (Some("other"), here),
            (twin, Some("https://models.example/v1")),
            (None, here),
            (twin, None),
            (None, None),
        ] {
            let shown = Shown { server, endpoint };
            let mut refused = Vec::new();
            let logged = crate::test_log::captured(|| {
                refused = vec![
                    super::set(&config, Some("small"), None, shown).map(drop),
                    super::set(&config, None, None, shown).map(drop),
                    super::set_reasoning(&config, Some(High), shown),
                    super::set_reasoning(&config, None, shown),
                ];
            });
            for refused in refused {
                assert!(
                    matches!(refused, Err(NotSet::Moved)),
                    "a choice for another server was let through"
                );
            }
            assert!(
                everything_kept(&config) == before,
                "a choice for another server changed what's kept"
            );
            assert!(
                logged.contains("in_use=\"twin\"") && !logged.contains("localhost"),
                "the log names the server in use, and not where it is"
            );
        }
        let shown = Shown {
            server: twin,
            endpoint: here,
        };
        super::set(&config, Some("small"), None, shown).unwrap();
        super::set_reasoning(&config, Some(High), shown).unwrap();
        let now = state(&config, None);
        assert_eq!(now.chosen.as_deref(), Some("small"));
        assert_eq!(now.reasoning_chosen, Some(High));
        super::set(&config, None, None, shown).unwrap();
        assert_eq!(state(&config, None).chosen, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch that lands in the very moment a choice is about to be kept
    /// is seen: the choice was for the server before it, and changes nothing
    /// on the one after (#1441).
    #[test]
    fn a_switch_in_the_very_moment_refuses_the_choice() {
        use hatchling_core::ModelReasoning::High;
        let dir = scratch("very-moment");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        let was = state(&config, None);
        let first = shown(&was);
        let choices: [&dyn Fn() -> Result<(), NotSet>; 3] = [
            &|| super::set(&config, Some("small"), None, first).map(drop),
            &|| super::set(&config, None, None, first).map(drop),
            &|| super::set_reasoning(&config, Some(High), first),
        ];
        for choose in choices {
            switch(&config, false, &|_| true).unwrap();
            let switching = config.clone();
            MEANWHILE.set(Some(Box::new(move || {
                switch(&switching, true, &|_| true).unwrap();
                // One made for the new server is that server's own.
                set(&switching, Some("theirs"), None).unwrap();
            })));
            assert!(
                matches!(choose(), Err(NotSet::Moved)),
                "a choice for the server before the switch was let through"
            );
            let now = state(&config, None);
            assert_eq!(now.server.as_deref(), Some("other"), "it was switched");
            assert_eq!(now.chosen.as_deref(), Some("theirs"), "and keeps its own");
            assert_eq!(now.reasoning_chosen, None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One server alone has no name. Shown so, it's the first: once the
    /// operator sets up a second, a choice made before is still for it, and
    /// not for the second. So is one shown the address by number, which the
    /// settings name since. With one alone, the log has no name to say.
    #[test]
    fn a_choice_for_the_server_that_was_alone_is_for_the_first() {
        use hatchling_core::ModelReasoning::High;
        let dir = scratch("was-alone");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        let by_number = Shown {
            server: None,
            endpoint: Some("http://127.0.0.1:11434/v1"),
        };
        let by_name = Shown {
            server: None,
            endpoint: Some("http://localhost:11434/v1"),
        };
        super::set(&config, Some("alone"), None, by_number).unwrap();
        assert_eq!(state(&config, None).chosen.as_deref(), Some("alone"));
        let elsewhere = Shown {
            server: None,
            endpoint: Some("http://localhost:11435/v1"),
        };
        let logged = crate::test_log::captured(|| {
            assert!(
                matches!(
                    super::set(&config, None, None, elsewhere),
                    Err(NotSet::Moved)
                ),
                "a choice for another address was let through"
            );
        });
        assert!(
            logged.contains("was refused")
                && !logged.contains("in_use")
                && !logged.contains("localhost"),
            "with one server alone the log names none"
        );
        // A second is set up, and shares the address.
        config.other_models = vec![local()];
        super::set(&config, Some("small"), None, by_name).unwrap();
        super::set_reasoning(&config, Some(High), by_number).unwrap();
        let now = state(&config, None);
        assert_eq!(now.server.as_deref(), Some("first"));
        assert_eq!(now.chosen.as_deref(), Some("small"));
        assert_eq!(now.reasoning_chosen, Some(High));
        switch(&config, true, &|_| true).unwrap();
        assert!(
            matches!(
                super::set(&config, Some("small"), None, by_name),
                Err(NotSet::Moved)
            ),
            "the server that was alone isn't the second"
        );
        // And the other way round: the second is gone, the first alone again.
        switch(&config, false, &|_| true).unwrap();
        config.other_models.clear();
        let first = Shown {
            server: Some("first"),
            ..by_name
        };
        super::set(&config, Some("again"), None, first).unwrap();
        assert_eq!(state(&config, None).chosen.as_deref(), Some("again"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the app, a run and the chat each say `config`'s model is, when
    /// they agree.
    fn told(config: &SchedulerConfig) -> Option<String> {
        let name = server(config).name;
        let state = state(config, None);
        assert_eq!(state.chosen.or(state.configured), name);
        assert_eq!(
            named(
                Some(&config.owner_dir()),
                config.model_endpoint.as_deref(),
                config.model_name.as_deref(),
                &config.other_models,
            ),
            name
        );
        name
    }

    /// A choice kept for one server isn't used on another, whichever way it
    /// comes to be in use: the broker that kept it was about to restart with
    /// other settings, the first server's address was edited, or the server
    /// it was made on was taken out. Back on its own, it's used again
    /// (#1441).
    #[test]
    fn a_kept_choice_counts_on_its_own_server_alone() {
        let dir = scratch("kept-for");
        let before = scheduler(&dir);
        let operators = Some(String::from("qwen3.5:9b"));
        set(&before, Some("big"), None).unwrap();
        assert_eq!(told(&before).as_deref(), Some("big"));
        let at = |endpoint: Option<&str>| SchedulerConfig {
            model_endpoint: endpoint.map(str::to_owned),
            ..before.clone()
        };
        let after = at(Some("https://other.example/v1"));
        assert_eq!(told(&after), operators, "another server took the choice");
        assert_eq!(told(&at(None)), operators);
        assert_eq!(told(&before).as_deref(), Some("big"));
        // One chosen there is that one's, and the other's is gone.
        set(&after, Some("small"), None).unwrap();
        assert_eq!(told(&after).as_deref(), Some("small"));
        assert_eq!(told(&before), operators);
        // The server in use is taken out: the first doesn't take its choice.
        let two = SchedulerConfig {
            other_models: vec![local()],
            ..before.clone()
        };
        switch(&two, true, &|_| true).unwrap();
        assert!(
            !before.owner_dir().join(MODEL_FOR_FILE).exists(),
            "a switch leaves nothing said of a choice it forgot"
        );
        set(&two, Some("theirs"), None).unwrap();
        assert_eq!(told(&two).as_deref(), Some("theirs"));
        assert_eq!(told(&before), operators, "the first took the other's");
        // Chosen while the settings named this machine by number.
        set(&at(Some("http://127.0.0.1:11434/v1")), Some("here"), None).unwrap();
        let here = at(Some("http://localhost:11434/v1"));
        assert_eq!(told(&here).as_deref(), Some("here"));
        assert_eq!(told(&at(Some("http://localhost:11435/v1"))), operators);
        // And the other way round.
        set(&here, Some("there"), None).unwrap();
        let by_number = at(Some("http://127.0.0.1:11434/v1"));
        assert_eq!(told(&by_number).as_deref(), Some("there"));
        assert_eq!(told(&at(Some("http://127.0.0.1:11435/v1"))), operators);
        // Going back leaves nothing.
        set(&here, None, None).unwrap();
        assert_eq!(told(&here), operators);
        assert!(!here.owner_dir().join(MODEL_FOR_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 0.13.0 opens the choice this version keeps, and one it kept counts as
    /// it did there, also once this version had kept another. When what says
    /// which server a choice is for doesn't read, the choice isn't used.
    #[test]
    fn the_choice_is_0_13_0s_to_read_and_its_own_counts_as_before() {
        /// 0.13.0's `Kept`, which refuses a field it doesn't know.
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Released {
            name: String,
        }
        let dir = scratch("released");
        let config = scheduler(&dir);
        let after = SchedulerConfig {
            model_endpoint: Some(String::from("https://other.example/v1")),
            ..config.clone()
        };
        let owner = config.owner_dir();
        set(&config, Some("big"), None).unwrap();
        let text = std::fs::read(owner.join(MODEL_FILE)).unwrap();
        assert!(text.len() < 1024, "0.13.0 reads no more");
        let released: Released = serde_json::from_slice(&text).unwrap();
        assert_eq!(released.name, "big");
        // 0.13.0 chose one since, and leaves the file it doesn't know.
        std::fs::write(owner.join(MODEL_FILE), r#"{"name":"since"}"#).unwrap();
        assert_eq!(told(&config).as_deref(), Some("since"));
        assert_eq!(told(&after).as_deref(), Some("since"));
        std::fs::remove_file(owner.join(MODEL_FOR_FILE)).unwrap();
        assert_eq!(told(&after).as_deref(), Some("since"));
        for text in ["", "not json", r#"{"names":["since"],"extra":1}"#] {
            std::fs::write(owner.join(MODEL_FOR_FILE), text).unwrap();
            assert_eq!(told(&config), config.model_name, "{text:?}");
        }
        // One that's there and can't be opened isn't one that's missing: a
        // link to itself, which root can't open either.
        std::fs::remove_file(owner.join(MODEL_FOR_FILE)).unwrap();
        assert_eq!(told(&config).as_deref(), Some("since"));
        std::os::unix::fs::symlink(MODEL_FOR_FILE, owner.join(MODEL_FOR_FILE)).unwrap();
        assert_eq!(
            told(&config),
            config.model_name,
            "not known whose it is, it counted"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A choice 0.13.0 kept says no server. The broker's start holds it to
    /// the one the settings name then, so that it isn't used once the address
    /// is edited by hand; also one 0.13.0 chose after this version had kept
    /// another. One that's held already stays as it is, and so does
    /// everything when which server it's for isn't known (#1441).
    #[test]
    fn a_choice_0_13_0_kept_is_held_to_its_server_at_the_start() {
        let dir = scratch("held-at-start");
        let config = scheduler(&dir);
        let edited = SchedulerConfig {
            model_endpoint: Some(String::from("https://other.example/v1")),
            ..config.clone()
        };
        let owner = config.owner_dir();
        let released = |name: &str| {
            std::fs::create_dir_all(&owner).unwrap();
            std::fs::write(owner.join(MODEL_FILE), format!(r#"{{"name":"{name}"}}"#)).unwrap();
        };
        hold_to_its_server(&SchedulerConfig::disabled());
        hold_to_its_server(&config);
        assert!(!owner.exists(), "with nothing chosen, nothing is written");
        released("old");
        hold_to_its_server(&config);
        assert_eq!(told(&config).as_deref(), Some("old"));
        // Held already, it isn't written at every start.
        STOPPED.set(Some(std::rc::Rc::new(|| unreachable!("written again"))));
        hold_to_its_server(&config);
        STOPPED.set(None);
        hold_to_its_server(&edited);
        assert_eq!(told(&edited), config.model_name, "another server took it");
        assert_eq!(told(&config).as_deref(), Some("old"));
        // 0.13.0 again, which leaves the file it doesn't know.
        released("since");
        hold_to_its_server(&edited);
        assert_eq!(told(&edited).as_deref(), Some("since"));
        assert_eq!(told(&config), config.model_name);
        // Not known whose it is: the start doesn't say it's this one's.
        std::fs::write(owner.join(MODEL_FOR_FILE), "not json").unwrap();
        hold_to_its_server(&edited);
        assert_eq!(told(&edited), config.model_name);
        // A choice that lands as the start is about to write is the one held.
        released("old");
        std::fs::remove_file(owner.join(MODEL_FOR_FILE)).unwrap();
        let choosing = config.clone();
        MEANWHILE.set(Some(Box::new(move || {
            set(&choosing, Some("landed"), None).unwrap();
        })));
        hold_to_its_server(&config);
        assert_eq!(told(&config).as_deref(), Some("landed"));
        assert_eq!(told(&edited), config.model_name);
        // It can't be written: logged, and used as it was.
        released("since");
        std::fs::remove_file(owner.join(MODEL_FOR_FILE)).unwrap();
        let next = owner.join(format!("{MODEL_FOR_FILE}.next"));
        std::fs::create_dir_all(&next).unwrap();
        let logged = crate::test_log::captured(|| hold_to_its_server(&config));
        assert!(
            logged.contains("couldn't be kept") && !logged.contains("models.example"),
            "the log says it, and not where the server is"
        );
        assert_eq!(told(&config).as_deref(), Some("since"));
        assert_eq!(told(&edited).as_deref(), Some("since"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner had switched, and which server they switched to can't be
    /// read as the broker starts: the first is used, and the older choice
    /// isn't held to it. The next start, which reads it, holds it to the
    /// server really in use.
    #[test]
    fn a_start_that_cant_read_the_switch_holds_no_choice() {
        let dir = scratch("held-unread-switch");
        let config = SchedulerConfig {
            other_models: vec![local()],
            ..scheduler(&dir)
        };
        let owner = config.owner_dir();
        switch(&config, true, &|_| true).unwrap();
        std::fs::write(owner.join(MODEL_FILE), r#"{"name":"old"}"#).unwrap();
        let (file, aside) = (owner.join(SERVER_FILE), dir.join("aside"));
        std::fs::rename(&file, &aside).unwrap();
        let unheld = || {
            hold_to_its_server(&config);
            assert!(
                !owner.join(MODEL_FOR_FILE).exists(),
                "the start held it to a server that may be another"
            );
        };
        std::fs::write(&file, "not json").unwrap();
        unheld();
        std::fs::remove_file(&file).unwrap();
        // One that can't be opened, by root either.
        std::os::unix::fs::symlink(SERVER_FILE, &file).unwrap();
        unheld();
        std::fs::remove_file(&file).unwrap();
        std::fs::rename(&aside, &file).unwrap();
        hold_to_its_server(&config);
        assert_eq!(told(&config).as_deref(), Some("old"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(told(&config), config.model_name, "the first took it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model a hosted server runs, chosen with 0.13.0, isn't used while
    /// the settings name this machine, and a start then doesn't hold it to
    /// it: back on the hosted server it's used again, and held to that one.
    #[test]
    fn a_choice_that_isnt_used_on_a_server_isnt_held_to_it() {
        let dir = scratch("held-unused");
        let config = scheduler(&dir);
        let at = |endpoint: &str| SchedulerConfig {
            model_endpoint: Some(endpoint.to_owned()),
            ..config.clone()
        };
        let here = at("http://localhost:11434/v1");
        let owner = config.owner_dir();
        std::fs::create_dir_all(&owner).unwrap();
        std::fs::write(owner.join(MODEL_FILE), r#"{"name":"glm:cloud"}"#).unwrap();
        hold_to_its_server(&here);
        assert!(!owner.join(MODEL_FOR_FILE).exists());
        assert_eq!(told(&here), config.model_name);
        assert_eq!(told(&config).as_deref(), Some("glm:cloud"));
        hold_to_its_server(&config);
        assert_eq!(told(&config).as_deref(), Some("glm:cloud"));
        assert_eq!(told(&at("https://other.example/v1")), config.model_name);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What's written beside a file is on the disk before it's put in its
    /// place: when it can't be, as on `/dev/null`, which takes any write and
    /// no sync, nothing that's in use changes.
    #[test]
    fn a_choice_that_cant_be_synced_isnt_put_in_its_place() {
        let dir = scratch("unsynced");
        let config = scheduler(&dir);
        let owner = config.owner_dir();
        set(&config, Some("big"), None).unwrap();
        for file in [MODEL_FILE, MODEL_FOR_FILE] {
            let next = owner.join(format!("{file}.next"));
            let _ = std::fs::remove_file(&next);
            std::os::unix::fs::symlink("/dev/null", &next).unwrap();
            assert!(
                matches!(set(&config, Some("small"), None), Err(NotSet::Io(_))),
                "{file} was put in its place, on the disk or not"
            );
            assert_eq!(told(&config).as_deref(), Some("big"), "{file}");
            std::fs::remove_file(&next).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The broker's start holds an older choice to its server as its own
    /// user, whose file it is, and before it confines itself and starts a
    /// thread that may ask which model is in use.
    #[test]
    fn the_start_holds_an_older_choice_before_anything_asks() {
        let start = crate::test_source::shipped(include_str!("serve.rs"));
        let at = |step: &str| start.find(step).unwrap();
        let held = at("model_choice::hold_to_its_server(&config.scheduler);");
        assert!(at("broker_user::drop_to_broker()") < held);
        assert!(held < at("confine::confine_broker(config"));
        assert!(held < at("own_processes::exit_when_one_ends();"));
    }

    /// Once a choice is in its place, what says which server it's for names
    /// it alone: the one before it, chosen again with 0.13.0, isn't held to
    /// where it was chosen before.
    #[test]
    fn only_the_choice_in_use_is_said_to_be_for_a_server() {
        let dir = scratch("alone");
        let config = scheduler(&dir);
        let owner = config.owner_dir();
        let names = || {
            said_for(held(&owner, MODEL_FOR_FILE, MAX_FOR_BYTES))
                .ok()
                .flatten()
                .map(|kept| kept.names)
        };
        set(&config, Some("big"), None).unwrap();
        // Until the new one is in its place, both are named.
        let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
        let (looked, there) = (std::rc::Rc::clone(&seen), owner.clone());
        STOPPED.set(Some(std::rc::Rc::new(move || {
            let kept = said_for(held(&there, MODEL_FOR_FILE, MAX_FOR_BYTES));
            let names = kept.ok().flatten().map_or(0, |kept| kept.names.len());
            looked.borrow_mut().push((chosen(&there), names));
        })));
        set(&config, Some("small"), None).unwrap();
        // Chosen again, it's named once all the way.
        set(&config, Some("small"), None).unwrap();
        STOPPED.set(None);
        let one = |name: &str| Some(name.to_owned());
        assert_eq!(
            *seen.borrow(),
            [
                (one("big"), 1),
                (one("big"), 2),
                (one("small"), 2),
                (one("small"), 1),
                (one("small"), 1),
            ]
        );
        assert_eq!(names(), Some(vec![String::from("small")]));
        let after = SchedulerConfig {
            model_endpoint: Some(String::from("https://other.example/v1")),
            ..config
        };
        std::fs::write(owner.join(MODEL_FILE), r#"{"name":"big"}"#).unwrap();
        assert_eq!(told(&after).as_deref(), Some("big"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The two files a choice is kept in are read as one. The owner switches
    /// and chooses there between the reading of the first and the second: the
    /// new server's model isn't taken for one of the old server's (#1441).
    #[test]
    fn a_choice_made_as_it_is_read_is_no_other_servers() {
        let dir = scratch("one-pair");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        let owner = config.owner_dir();
        // As it's read the first time, and as it's read again.
        for again in [false, true] {
            switch(&config, false, &|_| true).unwrap();
            set(&config, Some("big"), None).unwrap();
            let switching = config.clone();
            let lands = move || {
                switch(&switching, true, &|_| true).unwrap();
                set(&switching, Some("theirs"), None).unwrap();
            };
            BETWEEN.set(Some(if again {
                Box::new(move || BETWEEN.set(Some(Box::new(lands))))
            } else {
                Box::new(lands)
            }));
            assert_eq!(
                chosen_on(&owner, config.model_endpoint.as_deref()),
                None,
                "the new server's choice was read as the old one's"
            );
            assert_eq!(told(&config).as_deref(), Some("theirs"));
        }
        // It never stands still: it isn't known whose it is.
        #[allow(clippy::items_after_statements, reason = "beside its one use")]
        fn changing(owner: std::path::PathBuf, at: usize) {
            BETWEEN.set(Some(Box::new(move || {
                let text = format!(r#"{{"name":"m{at}"}}"#);
                std::fs::write(owner.join(MODEL_FILE), text).unwrap();
                changing(owner, at + 1);
            })));
        }
        changing(owner.clone(), 0);
        let logged = crate::test_log::captured(|| {
            assert_eq!(chosen_on(&owner, Some("http://localhost:11434/v1")), None);
        });
        BETWEEN.set(None);
        assert!(logged.contains("kept changing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model is looked for on the list of the server in use: one from
    /// another's list is refused, whatever the owner was shown, and nothing
    /// changes. This machine's address is one, by number and by name.
    #[test]
    fn a_choice_from_another_servers_list_is_refused() {
        let dir = scratch("their-list");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        set(&config, Some("big"), None).unwrap();
        let before = everything_kept(&config);
        let now = state(&config, None);
        let from = |endpoint: &str| {
            let listed = Listed {
                endpoint: endpoint.to_owned(),
                models: vec![String::from("small")],
            };
            super::set(&config, Some("small"), Some(&listed), shown(&now))
        };
        assert!(matches!(
            from("http://localhost:11435/v1"),
            Err(NotSet::Moved)
        ));
        assert!(everything_kept(&config) == before, "it changed what's kept");
        from("http://127.0.0.1:11434/v1").unwrap();
        assert_eq!(told(&config).as_deref(), Some("small"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The server the owner agreed to switch to is told by its address,
    /// which names this machine by number or by name alike.
    #[test]
    fn a_switch_takes_this_machines_address_either_way() {
        let dir = scratch("either-way");
        let mut config = scheduler(&dir);
        for (set_up, shown) in [("localhost", "127.0.0.1"), ("127.0.0.1", "localhost")] {
            let at = |host: &str, port: u16| format!("http://{host}:{port}/v1");
            config.other_models = vec![OtherModel {
                endpoint: at(set_up, 11434),
                ..local()
            }];
            switch(&config, false, &|_| true).unwrap();
            assert!(matches!(
                switch_to(&config, Some("other"), Some(&at(shown, 11435)), &|_| true),
                Err(NotSet::Moved)
            ));
            switch_to(&config, Some("other"), Some(&at(shown, 11434)), &|_| true).unwrap();
            assert!(server(&config).other, "it was switched");
            // Written the other way since, it's still the one switched to.
            config.other_models = vec![OtherModel {
                endpoint: at(shown, 11434),
                ..local()
            }];
            assert!(server(&config).other, "it's the same server");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whatever stops a choice halfway, no choice comes to count on a
    /// server it wasn't made for: the one in use stays in use, and one that
    /// was another server's is gone.
    #[test]
    fn a_choice_stopped_halfway_leaves_none_on_another_server() {
        let dir = scratch("halfway");
        let config = scheduler(&dir);
        let operators = config.model_name.clone();
        let after = SchedulerConfig {
            model_endpoint: Some(String::from("https://other.example/v1")),
            ..config.clone()
        };
        let owner = config.owner_dir();
        // As `set` does, as far as the last step.
        let halfway = |config: &SchedulerConfig, name: &str| {
            let endpoint = config.model_endpoint.as_deref();
            let names = chosen_on(&owner, endpoint)
                .into_iter()
                .chain([name.to_owned()])
                .collect();
            beside_for(&owner, endpoint, names).unwrap();
            for_in_place(&owner, endpoint).unwrap();
        };
        set(&config, Some("big"), None).unwrap();
        halfway(&config, "small");
        assert_eq!(told(&config).as_deref(), Some("big"));
        assert_eq!(told(&after), operators);
        halfway(&after, "small");
        assert_eq!(told(&after), operators, "another server's choice counts");
        assert_eq!(told(&config), operators);
        // Something stands where it's written: what's in use stays.
        set(&config, Some("big"), None).unwrap();
        let next = owner.join(format!("{MODEL_FOR_FILE}.next"));
        std::fs::create_dir_all(&next).unwrap();
        assert!(matches!(
            set(&config, Some("small"), None),
            Err(NotSet::Io(_))
        ));
        std::fs::remove_dir(&next).unwrap();
        assert_eq!(told(&config).as_deref(), Some("big"));
        // Stopped right before either file is put in its place, the choice
        // made for the new server isn't the old one's.
        let steps = std::rc::Rc::new(std::cell::Cell::new(0));
        let (counted, old, new) = (std::rc::Rc::clone(&steps), config.clone(), after.clone());
        STOPPED.set(Some(std::rc::Rc::new(move || {
            counted.set(counted.get() + 1);
            assert_ne!(
                told(&old).as_deref(),
                Some("small"),
                "a choice counts on a server it wasn't made for"
            );
            assert_ne!(told(&new).as_deref(), Some("big"));
        })));
        set(&after, Some("small"), None).unwrap();
        STOPPED.set(None);
        assert_eq!(steps.get(), 2, "both files are put in their place");
        assert_eq!(told(&after).as_deref(), Some("small"));
        assert_eq!(told(&config), operators);
        // What it's for can't be put in place: the choice isn't kept.
        set(&config, Some("big"), None).unwrap();
        let at = owner.join(MODEL_FOR_FILE);
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir_all(at.join("in the way")).unwrap();
        assert!(set(&config, Some("small"), None).is_err());
        assert_ne!(chosen(&owner).as_deref(), Some("small"));
        std::fs::remove_dir_all(&at).unwrap();
        set(&config, Some("big"), None).unwrap();
        // An address too long to be read back is refused, and changes nothing.
        let long = SchedulerConfig {
            model_endpoint: Some(format!("https://{}.example/v1", "m".repeat(16 * 1024))),
            ..config
        };
        assert!(matches!(
            set(&long, Some("small"), None),
            Err(NotSet::Invalid)
        ));
        assert_eq!(told(&scheduler(&dir)).as_deref(), Some("big"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What says which server a choice is for is kept as long as it's read
    /// back, to the byte: one longer is refused, and one that's longer on
    /// the disk doesn't read, so its choice isn't used.
    #[test]
    fn what_a_choice_is_for_is_kept_as_long_as_it_is_read_back() {
        let dir = scratch("for-size");
        let empty = serde_json::to_vec(&KeptFor {
            endpoint: Some(String::new()),
            names: vec![String::from("big")],
        });
        let most = usize::try_from(MAX_FOR_BYTES).unwrap() - empty.unwrap().len();
        let at = |long: usize| SchedulerConfig {
            model_endpoint: Some("m".repeat(long)),
            ..scheduler(&dir)
        };
        assert!(matches!(
            set(&at(most + 1), Some("big"), None),
            Err(NotSet::Invalid)
        ));
        let config = at(most);
        set(&config, Some("big"), None).unwrap();
        let file = config.owner_dir().join(MODEL_FOR_FILE);
        let mut kept = std::fs::read(&file).unwrap();
        assert_eq!(u64::try_from(kept.len()).unwrap(), MAX_FOR_BYTES);
        assert!(told(&config).as_deref() == Some("big"), "it's read back");
        kept.push(b' ');
        std::fs::write(&file, kept).unwrap();
        assert!(told(&config) == config.model_name, "too long, it counted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A list is one server's: asked for as the owner switches away, it
    /// isn't shown as the new server's. And no list is asked for at an
    /// address that isn't the server in use's, whatever a choice says.
    #[test]
    fn a_list_is_only_ever_its_own_servers() {
        let dir = scratch("listed-for");
        let config = std::sync::Arc::new(std::sync::OnceLock::<SchedulerConfig>::new());
        let switching = std::sync::Arc::clone(&config);
        let list = || String::from("HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"big\"}]}");
        let none = || String::from("HTTP/1.0 404 Not Found\r\n\r\n");
        // The list, twice, and what the model takes once: before the second
        // list is answered, the owner switches.
        let (address, served) = crate::model_window::answering_and(
            vec![list(), none(), none(), list(), none()],
            move |answered| {
                if answered == 3 {
                    switch(switching.get().unwrap(), true, &|_| true).unwrap();
                }
            },
        );
        let config = config.get_or_init(|| SchedulerConfig {
            model_endpoint: Some(format!("http://{address}/v1")),
            other_models: vec![OtherModel {
                endpoint: String::from("https://other.example/v1"),
                ..local()
            }],
            ..scheduler(&dir)
        });
        let first = Shown {
            server: Some("first"),
            endpoint: config.model_endpoint.as_deref(),
        };
        let list = listed_for(config, first).unwrap();
        assert_eq!(
            state(config, list).available,
            Some(vec![String::from("big")])
        );
        let late = listed(config);
        assert_eq!(served.join().unwrap().len(), 5);
        assert_eq!(late.as_ref().map(|late| late.models.len()), Some(1));
        let now = state(config, late);
        assert_eq!(now.server.as_deref(), Some("other"));
        assert_eq!(now.available, None, "it's the old server's list");
        // Nothing is asked where the choice says it was shown.
        let stranger = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        stranger.set_nonblocking(true).unwrap();
        let there = format!("http://{}/v1", stranger.local_addr().unwrap());
        let elsewhere = Shown {
            server: Some("other"),
            endpoint: Some(&there),
        };
        assert!(matches!(listed_for(config, elsewhere), Err(NotSet::Moved)));
        assert!(stranger.accept().is_err(), "an address made up was asked");
        assert!(matches!(
            listed_for(&SchedulerConfig::disabled(), elsewhere),
            Err(NotSet::Off)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a server says of its model is only ever said of that one: asked
    /// as the owner switches away, it isn't the new server's window or size.
    #[test]
    fn what_a_model_takes_is_only_ever_its_own() {
        let dir = scratch("window-for");
        let config = std::sync::Arc::new(std::sync::OnceLock::<SchedulerConfig>::new());
        let switching = std::sync::Arc::clone(&config);
        let takes = || {
            crate::model_window::loaded(
                r#"{"name":"qwen3.5:9b","context_length":4096,"size":5,"size_vram":5}"#,
            )
        };
        let (address, served) =
            crate::model_window::answering_and(vec![takes(), takes()], move |answered| {
                if answered == 1 {
                    switch(switching.get().unwrap(), true, &|_| true).unwrap();
                }
            });
        let config = config.get_or_init(|| SchedulerConfig {
            model_endpoint: Some(format!("http://{address}/v1")),
            other_models: vec![OtherModel {
                endpoint: String::from("https://other.example/v1"),
                ..local()
            }],
            ..scheduler(&dir)
        });
        let was = state(config, None);
        assert_eq!(
            (was.window, was.size, was.switched),
            (Some(4096), Some(5), false)
        );
        let now = state(config, None);
        assert_eq!(served.join().unwrap().len(), 2);
        assert_eq!(now.server.as_deref(), Some("other"));
        assert_eq!(
            (now.window, now.size, now.switched),
            (Some(65536), None, true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The choices file stays within what's read back, whatever the
    /// operator's endpoint: the earliest go first, the latest is kept, and
    /// one too long to keep alone isn't (WO-063).
    #[test]
    fn the_choices_stay_within_what_is_read_back() {
        use hatchling_core::ModelReasoning::High;
        let dir = scratch("reasoning-size");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(format!("https://{}.example/v1", "a".repeat(1500)));
        for at in 0..MAX_REASONING_CHOICES {
            set(&config, Some(&format!("m{at:02}")), None).unwrap();
            set_reasoning(&config, Some(High)).unwrap();
            assert_eq!(server(&config).reasoning, High, "the latest is read back");
        }
        let bytes = std::fs::metadata(config.owner_dir().join(REASONING_FILE))
            .unwrap()
            .len();
        assert!(bytes <= MAX_REASONING_BYTES, "{bytes}");
        let kept: KeptReasoning =
            kept_within(&config.owner_dir(), REASONING_FILE, "", MAX_REASONING_BYTES).unwrap();
        assert!(kept.chosen.len() < MAX_REASONING_CHOICES);
        // A file exactly at the cap reads back, so it's kept.
        let base = serde_json::to_vec(&KeptReasoning {
            chosen: vec![ReasoningChoice {
                endpoint: String::new(),
                model: String::from("qwen3.5:9b"),
                reasoning: High,
            }],
        })
        .unwrap()
        .len();
        let edge_dir = scratch("reasoning-edge");
        let edge = SchedulerConfig {
            model_endpoint: Some("e".repeat(usize::try_from(MAX_REASONING_BYTES).unwrap() - base)),
            ..scheduler(&edge_dir)
        };
        set_reasoning(&edge, Some(High)).unwrap();
        assert_eq!(
            std::fs::metadata(edge.owner_dir().join(REASONING_FILE))
                .unwrap()
                .len(),
            MAX_REASONING_BYTES
        );
        assert_eq!(server(&edge).reasoning, High);
        let _ = std::fs::remove_dir_all(&edge_dir);
        let huge = SchedulerConfig {
            model_endpoint: Some(format!("https://{}.example/v1", "b".repeat(20_000))),
            ..config
        };
        assert!(matches!(
            set_reasoning(&huge, Some(High)),
            Err(NotSet::Invalid)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each server is reached over the API its own setting names: the
    /// first's, until the owner switches to the other (WO-066).
    #[test]
    fn each_server_speaks_its_own_api() {
        use hatchling_core::ModelApi;
        let dir = scratch("api");
        let mut config = scheduler(&dir);
        config.model_api = ModelApi::Messages;
        config.other_models = vec![local()];
        assert_eq!(server(&config).api, ModelApi::Messages);
        switch(&config, true, &|_| true).unwrap();
        assert!(server(&config).other);
        assert_eq!(server(&config).api, ModelApi::ChatCompletions);
        config.other_models = vec![OtherModel {
            label: String::from("other"),
            api: ModelApi::Messages,
            ..local()
        }];
        config.model_api = ModelApi::ChatCompletions;
        assert_eq!(server(&config).api, ModelApi::Messages);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With more servers set up, the owner switches to any of them by
    /// name, and only to one egress grants; each run's model is the one
    /// switched to, and every server's host is a model server's.
    #[test]
    fn the_owner_switches_to_any_server_the_operator_set_up() {
        let dir = scratch("any");
        let mut config = scheduler(&dir);
        let openai = OtherModel {
            label: String::from("openai"),
            endpoint: String::from("https://api.openai.com/v1"),
            name: String::from("gpt-6.2-astra"),
            reasoning: hatchling_core::ModelReasoning::High,
            api: hatchling_core::ModelApi::Responses,
            context_window: Some(272_000),
        };
        let anthropic = OtherModel {
            label: String::from("anthropic"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("claude-opus-5-5"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::Messages,
            context_window: Some(1_000_000),
        };
        config.other_models = vec![local(), openai, anthropic];
        assert_eq!(
            destinations(&config),
            [
                "api.anthropic.com:443",
                "api.openai.com:443",
                "localhost:11434",
                "models.example:443"
            ]
            .map(String::from)
            .into_iter()
            .collect()
        );
        let granted = |destination: &str| destination != "api.anthropic.com:443";
        assert!(matches!(
            switch_to(&config, Some("anthropic"), None, &granted),
            Err(NotSet::NotGranted)
        ));
        assert!(matches!(
            switch_to(&config, Some("nowhere"), None, &granted),
            Err(NotSet::NoOther)
        ));
        assert!(!server(&config).other);
        switch_to(&config, Some("openai"), None, &granted).unwrap();
        let now = server(&config);
        assert!(now.other);
        assert_eq!(
            (now.endpoint.as_deref(), now.name.as_deref(), now.api),
            (
                Some("https://api.openai.com/v1"),
                Some("gpt-6.2-astra"),
                hatchling_core::ModelApi::Responses
            )
        );
        let shown = state(&config, None);
        assert!(shown.switched);
        assert_eq!(shown.endpoint.as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(
            shown.reasoning_configured,
            hatchling_core::ModelReasoning::High
        );
        // Every server is shown, the first first, and the one in use by
        // its name.
        assert_eq!(shown.server.as_deref(), Some("openai"));
        assert_eq!(
            shown
                .servers
                .iter()
                .map(|server| (server.label.as_deref(), server.name.as_deref()))
                .collect::<Vec<_>>(),
            [
                (Some("first"), Some("qwen3.5:9b")),
                (Some("other"), Some("gemma4:12b")),
                (Some("openai"), Some("gpt-6.2-astra")),
                (Some("anthropic"), Some("claude-opus-5-5")),
            ]
        );
        // A switch that names none: from another, back to
        // the first; to another, the one already in use stays.
        switch(&config, true, &granted).unwrap();
        assert_eq!(server(&config).name.as_deref(), Some("gpt-6.2-astra"));
        switch(&config, false, &granted).unwrap();
        assert!(!server(&config).other);
        assert!(!config.owner_dir().join(SERVER_FILE).exists());
        switch(&config, true, &granted).unwrap();
        assert_eq!(server(&config).name.as_deref(), Some("gemma4:12b"));
        // Each other is named apart, even on one host: a server whose
        // endpoint the operator moved is no longer the one switched to.
        switch_to(&config, Some("openai"), None, &granted).unwrap();
        config.other_models.get_mut(1).unwrap().endpoint =
            String::from("https://eu.api.openai.com/v1");
        assert!(!server(&config).other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch kept before there were more than two servers names its
    /// endpoint alone: it's still the one at that endpoint.
    #[test]
    fn a_switch_kept_by_endpoint_alone_still_holds() {
        let dir = scratch("kept-endpoint");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        std::fs::create_dir_all(config.owner_dir()).unwrap();
        std::fs::write(
            config.owner_dir().join(SERVER_FILE),
            r#"{"endpoint":"http://localhost:11434/v1"}"#,
        )
        .unwrap();
        assert!(server(&config).other);
        assert_eq!(server(&config).name.as_deref(), Some("gemma4:12b"));
        // Written again, it names the server too.
        switch(&config, false, &|_| true).unwrap();
        switch(&config, true, &|_| true).unwrap();
        let kept = std::fs::read_to_string(config.owner_dir().join(SERVER_FILE)).unwrap();
        assert_eq!(
            kept,
            r#"{"endpoint":"http://localhost:11434/v1","label":"other"}"#
        );
        // It was a switch to the other: with no other, and a file's server
        // at that endpoint, it's the first that's used, not the file's.
        std::fs::write(
            config.owner_dir().join(SERVER_FILE),
            r#"{"endpoint":"http://localhost:11434/v1"}"#,
        )
        .unwrap();
        config.other_models = vec![OtherModel {
            label: String::from("home-gpu"),
            ..local()
        }];
        assert!(!server(&config).other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two servers on one endpoint, two models on one local server say,
    /// are each switched to by name.
    #[test]
    fn servers_sharing_an_endpoint_are_told_apart_by_name() {
        let dir = scratch("shared-endpoint");
        let mut config = scheduler(&dir);
        config.other_models = vec![
            local(),
            OtherModel {
                label: String::from("small"),
                name: String::from("gemma4:4b"),
                ..local()
            },
        ];
        switch_to(&config, Some("small"), None, &|_| true).unwrap();
        assert_eq!(server(&config).name.as_deref(), Some("gemma4:4b"));
        switch_to(&config, Some("other"), None, &|_| true).unwrap();
        assert_eq!(server(&config).name.as_deref(), Some("gemma4:12b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner switches between the operator's two servers, and only
    /// to one egress grants; a model chosen on one stays its own.
    /// With scheduling off there's nowhere to keep a switch: no server is
    /// listed, named or offered, however many the operator set up.
    #[test]
    fn with_scheduling_off_no_server_is_offered() {
        let config = SchedulerConfig {
            root: std::path::PathBuf::new(),
            other_models: vec![local()],
            ..scheduler(&scratch("off"))
        };
        assert!(!config.enabled());
        let model = state(&config, None);
        assert!(model.servers.is_empty(), "{model:?}");
        assert_eq!(model.server, None);
        assert_eq!(model.other, None);
    }

    #[test]
    fn the_owner_switches_between_the_operators_two_servers() {
        let dir = scratch("switch");
        let mut config = scheduler(&dir);
        config.model_reasoning = hatchling_core::ModelReasoning::Disabled;
        let granted =
            |destination: &str| matches!(destination, "localhost:11434" | "models.example:443");
        assert!(matches!(
            switch(&config, true, &granted),
            Err(NotSet::NoOther)
        ));
        // With one server, there's none to list or name.
        let alone = state(&config, None);
        assert!(alone.servers.is_empty() && alone.server.is_none());
        config.other_models = vec![local()];
        let first = Server {
            endpoint: Some(String::from("https://models.example/v1")),
            name: Some(String::from("qwen3.5:9b")),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: Some(16384),
            other: false,
        };
        assert_eq!(server(&config), first);
        let state_now = state(&config, None);
        assert!(!state_now.switched);
        assert_eq!(
            state_now.other,
            Some(ModelServer {
                label: Some(String::from("other")),
                endpoint: Some(String::from("http://localhost:11434/v1")),
                name: Some(String::from("gemma4:12b")),
            })
        );
        assert_eq!(state_now.server.as_deref(), Some("first"));
        assert_eq!(
            state_now
                .servers
                .iter()
                .map(|server| server.label.as_deref())
                .collect::<Vec<_>>(),
            [Some("first"), Some("other")]
        );

        // A model chosen on the first server is forgotten by a switch.
        set(&config, Some("big"), None).unwrap();
        switch(&config, true, &granted).unwrap();
        let other = Server {
            endpoint: Some(String::from("http://localhost:11434/v1")),
            name: Some(String::from("gemma4:12b")),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: Some(65536),
            other: true,
        };
        assert_eq!(server(&config), other);
        assert_eq!(chosen(&config.owner_dir()), None);
        let state_now = state(&config, None);
        assert!(state_now.switched);
        assert_eq!(
            (
                state_now.endpoint.as_deref(),
                state_now.configured.as_deref()
            ),
            (Some("http://localhost:11434/v1"), Some("gemma4:12b"))
        );
        assert_eq!(state_now.window, Some(65536));
        assert_eq!(
            state_now.other,
            Some(ModelServer {
                label: Some(String::from("first")),
                endpoint: Some(String::from("https://models.example/v1")),
                name: Some(String::from("qwen3.5:9b")),
            })
        );
        assert_eq!(state_now.server.as_deref(), Some("other"));
        assert_eq!(state_now.servers.len(), 2);
        assert_eq!(
            named(
                Some(&config.owner_dir()),
                config.model_endpoint.as_deref(),
                Some("qwen3.5:9b"),
                &[local()]
            )
            .as_deref(),
            Some("gemma4:12b"),
            "the chat names the model in use"
        );
        assert_eq!(
            window(Some(&config.owner_dir()), Some(16384), &[local()]),
            local().context_window,
            "the chat sizes by the window of the server in use"
        );
        assert_eq!(window(None, Some(16384), &[local()]), Some(16384));

        // One chosen on the other is its own; switching to it again keeps it.
        set(&config, Some("llama3.2"), None).unwrap();
        assert_eq!(in_use(&config).as_deref(), Some("llama3.2"));
        switch(&config, true, &granted).unwrap();
        assert_eq!(in_use(&config).as_deref(), Some("llama3.2"));

        // Back to the first, as the operator set it.
        switch(&config, false, &granted).unwrap();
        assert_eq!(server(&config), first);
        assert!(!config.owner_dir().join(SERVER_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A spend limit holds the server in use when it charges: the
    /// operator's, or the other the owner switched to (WO-066).
    #[test]
    fn what_charges_follows_the_server_in_use() {
        for (endpoint, charges) in [
            (None, false),
            (Some("http://localhost:11434/v1"), false),
            (Some("https://models.example/v1"), false),
            (Some("not an endpoint"), false),
            (Some("https://api.openai.com/v1"), true),
            (Some("https://api.anthropic.com/v1"), true),
            (Some("https://openrouter.ai/api/v1"), true),
        ] {
            assert_eq!(paid(endpoint), charges, "{endpoint:?}");
        }
        let dir = scratch("charges");
        let mut config = scheduler(&dir);
        let anthropic = OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            ..local()
        };
        config.other_models = vec![anthropic];
        let configured = config.model_endpoint.as_deref();
        let owner = config.owner_dir();
        let in_use = |config: &SchedulerConfig| {
            endpoint(Some(&owner), configured, config.other_models.as_slice())
        };
        assert_eq!(in_use(&config).as_deref(), configured);
        assert!(!paid(server(&config).endpoint.as_deref()));
        switch(&config, true, &|_: &str| true).unwrap();
        assert_eq!(
            in_use(&config).as_deref(),
            Some("https://api.anthropic.com/v1")
        );
        assert_eq!(in_use(&config), server(&config).endpoint);
        assert!(paid(server(&config).endpoint.as_deref()));
        assert_eq!(
            endpoint(None, configured, config.other_models.as_slice()).as_deref(),
            configured,
            "no owner, no switch"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What's charged for: a provider's model that isn't one it gives for
    /// nothing. One without a name counts as charged for.
    #[test]
    fn a_free_model_is_not_charged_for() {
        let openrouter = Some("https://openrouter.ai/api/v1");
        for (endpoint, model, is) in [
            (openrouter, Some("nvidia/nemotron-3.5-super-vl:free"), false),
            (openrouter, Some("deepseek/deepseek-v4.1-flash-1214"), true),
            (openrouter, None, true),
            (Some("https://api.openai.com/v1"), Some("x:free"), true),
            (Some("http://localhost:11434/v1"), Some("gemma4:12b"), false),
            (None, Some("gpt-6.2-astra"), false),
        ] {
            assert_eq!(charged(endpoint, model), is, "{endpoint:?} {model:?}");
        }
    }

    /// Going from a model that costs nothing to one that's charged for sets
    /// the default spend limit when the owner has none, and says so; no
    /// other choice touches the limits (#1465).
    #[test]
    fn a_model_that_is_charged_for_has_a_spend_limit() {
        use crate::model_switch::DEFAULT_SPEND_MICRO_USD;
        let dir = scratch("limited");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
        config.model_name = Some(String::from("nvidia/nemotron-3.5-super-vl:free"));
        config.usage = dir.join("usage");
        config.other_models = vec![local()];
        let limits = || crate::usage::read_limits(&config.usage).unwrap();
        let month = || limits().monthly_spend_micro_usd;
        let forget = || std::fs::remove_file(config.usage.join(crate::usage::LIMITS_FILE)).unwrap();
        let granted = |_: &str| true;

        // Free to free, and free to this machine: nothing to spend.
        assert!(!set(&config, Some("google/gemma-4-31b-it:free"), None).unwrap());
        assert!(!switch(&config, true, &granted).unwrap());
        assert!(!switch(&config, false, &granted).unwrap());
        assert_eq!(month(), None);
        // Free to paid, on the same server.
        assert!(set(&config, Some("deepseek/deepseek-v4.1-flash-1214"), None).unwrap());
        assert_eq!(month(), Some(DEFAULT_SPEND_MICRO_USD));
        // Taken away by the owner since: another paid one doesn't set it again.
        forget();
        assert!(!set(&config, Some("openai/gpt-6.2-sol"), None).unwrap());
        assert_eq!(month(), None);
        // This machine's to a paid one the operator set.
        config.model_name = Some(String::from("openai/gpt-6.2-sol"));
        switch(&config, true, &granted).unwrap();
        assert!(switch(&config, false, &granted).unwrap());
        assert_eq!(month(), Some(DEFAULT_SPEND_MICRO_USD));
        // A free choice given up for the operator's paid one.
        set(&config, Some("google/gemma-4-31b-it:free"), None).unwrap();
        forget();
        assert!(set(&config, None, None).unwrap());
        assert_eq!(month(), Some(DEFAULT_SPEND_MICRO_USD));
        // The owner's own stays as it is, a day's too.
        set(&config, Some("google/gemma-4-31b-it:free"), None).unwrap();
        let own = hatchling_core::ui::UsageLimits {
            daily_spend_micro_usd: Some(5_000_000),
            ..hatchling_core::ui::UsageLimits::default()
        };
        crate::usage::set_limits(&config.usage, &own).unwrap();
        assert!(!set(&config, None, None).unwrap());
        assert_eq!(limits(), own);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The operator's other server, chosen on, goes back to its own model:
    /// that one's price is what counts, not the first server's.
    #[test]
    fn going_back_to_the_other_servers_paid_model_sets_a_limit() {
        let dir = scratch("limited-other");
        let mut config = scheduler(&dir);
        // The first server's would cost nothing there.
        config.model_name = Some(String::from("nvidia/nemotron-3.5-super-vl:free"));
        config.usage = dir.join("usage");
        config.other_models = vec![OtherModel {
            endpoint: String::from("https://openrouter.ai/api/v1"),
            name: String::from("deepseek/deepseek-v4.1-flash-1214"),
            ..local()
        }];
        assert!(switch(&config, true, &|_: &str| true).unwrap());
        set(&config, Some("google/gemma-4-31b-it:free"), None).unwrap();
        std::fs::remove_file(config.usage.join(crate::usage::LIMITS_FILE)).unwrap();
        assert!(set(&config, None, None).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A choice that can't be put in place after its limit was set says so,
    /// and one that can't even be written sets none.
    #[test]
    fn a_limit_set_for_a_choice_that_failed_is_said() {
        let dir = scratch("limited-failed");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
        config.model_name = Some(String::from("nvidia/nemotron-3.5-super-vl:free"));
        config.usage = dir.join("usage");
        let paid = Some("deepseek/deepseek-v4.1-flash-1214");
        let month = || {
            crate::usage::read_limits(&config.usage)
                .unwrap()
                .monthly_spend_micro_usd
        };
        // A folder stands where the file is written beside: nothing's done.
        let next = config.owner_dir().join(format!("{MODEL_FILE}.next"));
        std::fs::create_dir_all(&next).unwrap();
        assert!(matches!(set(&config, paid, None), Err(NotSet::Io(_))));
        assert_eq!(month(), None);
        std::fs::remove_dir(&next).unwrap();
        // One stands where it's put in place: the limit is set by then.
        std::fs::create_dir_all(config.owner_dir().join(MODEL_FILE).join("in the way")).unwrap();
        assert!(matches!(
            set(&config, paid, None),
            Err(NotSet::OnlyLimited(_))
        ));
        assert_eq!(month(), Some(crate::model_switch::DEFAULT_SPEND_MICRO_USD));
        assert!(matches!(set(&config, paid, None), Err(NotSet::Io(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch that fails leaves the model the owner chose in use, never
    /// the one the operator set on that server, which may be charged for;
    /// one that's done forgets the choice.
    #[test]
    fn a_switch_that_fails_leaves_the_chosen_model() {
        let dir = scratch("switch-failed");
        let mut config = scheduler(&dir);
        config.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
        config.model_name = Some(String::from("deepseek/deepseek-v4.1-flash-1214"));
        config.other_models = vec![local()];
        set(&config, Some("google/gemma-4-31b-it:free"), None).unwrap();
        let before = server(&config);
        let granted = |_: &str| true;
        for in_the_way in [
            format!("{SERVER_FILE}.next"),
            String::from(SERVER_FILE),
            String::from(MODEL_ASIDE),
        ] {
            let at = config.owner_dir().join(in_the_way);
            std::fs::create_dir_all(at.join("in the way")).unwrap();
            assert!(matches!(
                switch(&config, true, &granted),
                Err(NotSet::Io(_))
            ));
            assert_eq!(server(&config), before);
            std::fs::remove_dir_all(&at).unwrap();
        }
        switch(&config, true, &granted).unwrap();
        assert!(!config.owner_dir().join(MODEL_ASIDE).exists());
        switch(&config, false, &granted).unwrap();
        assert_eq!(server(&config).name, config.model_name);
        // One left aside by a broker that stopped halfway is never put back.
        let left = config.owner_dir().join(MODEL_ASIDE);
        std::fs::write(&left, r#"{"name":"openai/gpt-6.2-sol"}"#).unwrap();
        let at = config.owner_dir().join(SERVER_FILE);
        std::fs::create_dir_all(at.join("in the way")).unwrap();
        assert!(switch(&config, true, &granted).is_err());
        assert_eq!(server(&config).name, config.model_name);
        std::fs::remove_dir_all(&at).unwrap();
        assert!(!config.owner_dir().join(MODEL_ASIDE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When the limits can't be read, a model that's charged for isn't
    /// chosen, and what was in use stays. With no usage directory nothing is
    /// counted, and the choice is as it was.
    #[test]
    fn no_limit_no_model_that_is_charged_for() {
        let dir = scratch("unlimited");
        let mut config = scheduler(&dir);
        let paid = "deepseek/deepseek-v4.1-flash-1214";
        config.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
        config.model_name = Some(String::from("nvidia/nemotron-3.5-super-vl:free"));
        config.other_models = vec![OtherModel {
            endpoint: String::from("https://api.anthropic.com/v1"),
            ..local()
        }];
        config.usage = dir.join("usage");
        std::fs::create_dir_all(&config.usage).unwrap();
        std::fs::write(config.usage.join(crate::usage::LIMITS_FILE), "not limits").unwrap();
        let before = server(&config);
        assert!(matches!(
            set(&config, Some(paid), None),
            Err(NotSet::NoLimit)
        ));
        assert!(matches!(
            switch(&config, true, &|_: &str| true),
            Err(NotSet::NoLimit)
        ));
        assert_eq!(server(&config), before);
        config.usage = std::path::PathBuf::new();
        assert!(!set(&config, Some(paid), None).unwrap());
        assert_eq!(server(&config).name.as_deref(), Some(paid));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch reaches only a server egress grants, and one the operator
    /// sets up, and only where scheduling keeps it.
    #[test]
    fn a_switch_is_to_a_granted_server_the_operator_set_up() {
        let dir = scratch("switch-granted");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        let first = server(&config);
        assert!(!first.other);
        let granted =
            |destination: &str| matches!(destination, "localhost:11434" | "models.example:443");

        // A server egress doesn't grant, for runs or the chat, is refused,
        // and nothing changes; so is going back to one it doesn't.
        let only_first = |destination: &str| destination == "models.example:443";
        assert!(matches!(
            switch(&config, true, &only_first),
            Err(NotSet::NotGranted)
        ));
        assert_eq!(server(&config), first);
        let only_other = |destination: &str| destination == "localhost:11434";
        switch(&config, true, &only_other).unwrap();
        assert!(matches!(
            switch(&config, false, &only_other),
            Err(NotSet::NotGranted)
        ));
        assert!(server(&config).other);

        // A switch to a server the operator no longer sets up is none.
        config.other_models = vec![OtherModel {
            label: String::from("other"),
            endpoint: String::from("http://localhost:8080/v1"),
            ..local()
        }];
        assert_eq!(server(&config), first);
        assert_eq!(
            named(
                Some(&config.owner_dir()),
                config.model_endpoint.as_deref(),
                Some("qwen3.5:9b"),
                config.other_models.as_slice()
            )
            .as_deref(),
            Some("qwen3.5:9b")
        );
        assert_eq!(
            window(
                Some(&config.owner_dir()),
                Some(16384),
                config.other_models.as_slice()
            ),
            Some(16384),
            "a server no longer set up is no window"
        );
        config.other_models = Vec::new();
        assert_eq!(server(&config), first);
        assert!(state(&config, None).other.is_none());

        // With scheduling off, there's nowhere to keep it, and nothing to
        // switch to is shown.
        let off = SchedulerConfig {
            other_models: vec![local()],
            ..SchedulerConfig::disabled()
        };
        assert!(matches!(switch(&off, true, &granted), Err(NotSet::Off)));
        assert!(state(&off, None).other.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A kept switch that doesn't read is none: the first server is used.
    #[test]
    fn a_switch_that_doesnt_read_is_none() {
        let dir = scratch("unread-switch");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        std::fs::create_dir_all(config.owner_dir()).unwrap();
        for text in [
            "",
            "{",
            r#"{"endpoint":"http://localhost:11434/v1","more":1}"#,
            r#"{"name":"gemma4:12b"}"#,
        ] {
            std::fs::write(config.owner_dir().join(SERVER_FILE), text).unwrap();
            assert!(!server(&config).other, "{text:?}");
        }
        let long = format!(
            r#"{{"endpoint":"http://localhost:11434/v1"}}{}"#,
            " ".repeat(1100)
        );
        std::fs::write(config.owner_dir().join(SERVER_FILE), long).unwrap();
        assert!(!server(&config).other, "too long");
        std::fs::write(
            config.owner_dir().join(SERVER_FILE),
            r#"{"endpoint":"http://localhost:11434/v1"}"#,
        )
        .unwrap();
        assert!(server(&config).other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the owner chose while the settings named a server as 127.0.0.1
    /// holds once they name it as localhost: the server switched to, and how
    /// hard its model thinks, which can still be taken back. No other
    /// server takes the choice (#1422).
    #[test]
    fn a_choice_made_by_number_holds_by_name() {
        let dir = scratch("by-number");
        let mut config = scheduler(&dir);
        config.other_models = vec![local()];
        let owner = config.owner_dir();
        std::fs::create_dir_all(&owner).unwrap();
        std::fs::write(
            owner.join(SERVER_FILE),
            r#"{"endpoint":"http://127.0.0.1:11434/v1","label":"other"}"#,
        )
        .unwrap();
        let kept = KeptReasoning {
            chosen: vec![ReasoningChoice {
                endpoint: String::from("http://127.0.0.1:11434/v1"),
                model: String::from("gemma4:12b"),
                reasoning: hatchling_core::ModelReasoning::Disabled,
            }],
        };
        std::fs::write(
            owner.join(REASONING_FILE),
            serde_json::to_vec(&kept).unwrap(),
        )
        .unwrap();
        let now = server(&config);
        assert!(now.other);
        assert_eq!(now.reasoning, hatchling_core::ModelReasoning::Disabled);
        set_reasoning(&config, None).unwrap();
        assert_eq!(server(&config).reasoning, local().reasoning);
        for other in [
            "http://localhost:11435/v1",
            "http://localhost:11434/v2",
            "https://127.0.0.1:11434/v1",
        ] {
            config.other_models.first_mut().unwrap().endpoint = String::from(other);
            assert!(!server(&config).other, "{other}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A name is what a model's id can be, and nothing else.
    #[test]
    fn only_a_models_name_is_one() {
        for name in [
            "qwen3.5:9b",
            "nvidia/nemotron-3-ultra-550b-a55b:free",
            "llama3.2",
            "a@b+c_d",
        ] {
            assert!(valid_name(name), "{name}");
        }
        let long = "m".repeat(MAX_NAME);
        assert!(valid_name(&long));
        for name in [
            "",
            "two words",
            "line\nbreak",
            "quote\"",
            "back\\slash",
            "café",
            "a;b",
            &format!("{long}m"),
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
    }

    /// The owner's choice is kept, used over the operator's, and
    /// forgotten again; with scheduling off there's no place, and the
    /// operator's is used.
    #[test]
    fn a_choice_is_kept_used_and_forgotten() {
        let dir = scratch("kept");
        let config = scheduler(&dir);
        assert_eq!(in_use(&config).as_deref(), Some("qwen3.5:9b"));
        set(&config, Some("gemma4:12b"), None).unwrap();
        assert_eq!(chosen(&config.owner_dir()).as_deref(), Some("gemma4:12b"));
        assert_eq!(in_use(&config).as_deref(), Some("gemma4:12b"));
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(config.owner_dir().join(MODEL_FILE))
                .unwrap()
                .permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        assert!(!config.owner_dir().join("model.json.next").exists());
        set(&config, None, None).unwrap();
        assert_eq!(in_use(&config).as_deref(), Some("qwen3.5:9b"));
        set(&config, None, None).unwrap();
        let off = SchedulerConfig {
            model_name: Some(String::from("qwen3.5:9b")),
            ..SchedulerConfig::disabled()
        };
        assert!(matches!(
            set(&off, Some("gemma4:12b"), None),
            Err(NotSet::Off)
        ));
        assert_eq!(in_use(&off).as_deref(), Some("qwen3.5:9b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A name that isn't one, or one the server doesn't list, isn't kept;
    /// a listed name is, with or without its `latest` tag.
    #[test]
    fn a_choice_must_be_a_name_the_server_has() {
        let dir = scratch("listed");
        let config = scheduler(&dir);
        let listed = vec![String::from("gemma4:12b"), String::from("llama3.2:latest")];
        assert!(matches!(
            set(&config, Some("a b"), Some(&listed)),
            Err(NotSet::Invalid)
        ));
        assert!(matches!(
            set(&config, Some("mistral"), Some(&listed)),
            Err(NotSet::NotOnServer)
        ));
        assert_eq!(chosen(&config.owner_dir()), None);
        set(&config, Some("llama3.2"), Some(&listed)).unwrap();
        assert_eq!(chosen(&config.owner_dir()).as_deref(), Some("llama3.2"));
        set(&config, Some("gemma4:12b"), Some(&listed)).unwrap();
        assert_eq!(chosen(&config.owner_dir()).as_deref(), Some("gemma4:12b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that doesn't read, or names no model, is no choice.
    #[test]
    fn a_choice_that_doesnt_read_is_none() {
        let dir = scratch("unread");
        let owner = dir.join("owner");
        std::fs::create_dir_all(&owner).unwrap();
        for text in [
            String::new(),
            String::from("not json"),
            String::from(r#"{"name":"two words"}"#),
            String::from(r#"{"name":"m","extra":1}"#),
            format!(r#"{{"name":"{}"}}"#, "m".repeat(2000)),
        ] {
            std::fs::write(owner.join(MODEL_FILE), &text).unwrap();
            assert_eq!(chosen(&owner), None, "{text:.40}");
        }
        std::fs::write(owner.join(MODEL_FILE), r#"{"name":"m"}"#).unwrap();
        assert_eq!(chosen(&owner).as_deref(), Some("m"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The server's list is read as doctor reads it, sorted, and only
    /// names that are names; a hosted endpoint isn't asked.
    #[test]
    fn the_servers_list_is_its_model_ids() {
        let (address, served) = crate::model_window::answering(vec![String::from(
            "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"qwen3.5:9b\"},{\"id\":\"bad name\"},{\"id\":\"gemma4:12b\"},{\"id\":\"qwen3.5:9b\"}]}",
        )]);
        assert_eq!(
            available(&format!("http://{address}/v1")),
            Some(vec![String::from("gemma4:12b"), String::from("qwen3.5:9b")])
        );
        let heads = served.join().unwrap();
        assert!(
            heads
                .first()
                .is_some_and(|head| head.starts_with("GET /v1/models HTTP/1.0")),
            "{heads:?}"
        );
        assert_eq!(available("https://models.example/v1"), None);
        let refusing = crate::test_port::RefusingPort::new();
        assert_eq!(available(&format!("http://{}/v1", refusing.addr())), None);
    }

    /// A model that runs elsewhere isn't chosen on a server on this
    /// machine, listed or not, and one chosen before that isn't used. A
    /// hosted server's model may be called what it likes.
    #[test]
    fn a_model_that_runs_elsewhere_is_not_the_owners_choice_here() {
        let dir = scratch("elsewhere");
        let hosted = scheduler(&dir);
        let cloud = "gpt-oss:120b-cloud";
        set(&hosted, Some(cloud), None).unwrap();
        assert_eq!(server(&hosted).name.as_deref(), Some(cloud));
        assert_eq!(state(&hosted, None).chosen.as_deref(), Some(cloud));
        let told = |config: &SchedulerConfig| {
            named(
                Some(&config.owner_dir()),
                config.model_endpoint.as_deref(),
                config.model_name.as_deref(),
                &config.other_models,
            )
        };
        assert_eq!(told(&hosted).as_deref(), Some(cloud));
        let local = SchedulerConfig {
            model_endpoint: Some(String::from("http://localhost:11434/v1")),
            ..scheduler(&dir)
        };
        // Kept from when it was let be chosen, by 0.13.0 or before.
        std::fs::remove_file(hosted.owner_dir().join(MODEL_FOR_FILE)).unwrap();
        assert_eq!(server(&local).name.as_deref(), Some("qwen3.5:9b"));
        assert_eq!(state(&local, None).chosen, None);
        assert_eq!(told(&local).as_deref(), Some("qwen3.5:9b"));
        for available in [None, Some([String::from(cloud)])] {
            assert!(matches!(
                set(
                    &local,
                    Some(cloud),
                    available.as_ref().map(<[String; 1]>::as_slice)
                ),
                Err(NotSet::NotOnServer)
            ));
        }
        set(&local, Some("gemma4:12b"), None).unwrap();
        assert_eq!(server(&local).name.as_deref(), Some("gemma4:12b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model the server runs somewhere else isn't listed: by its name,
    /// or, when it's called something else here, by what the server says.
    #[test]
    fn a_model_the_server_runs_elsewhere_is_not_listed() {
        let models = r#"{"data":[{"id":"qwen3.5:9b"},{"id":"gpt-oss:120b-cloud"},{"id":"mine:latest"},{"id":"qwen3.5:cloud"}]}"#;
        let tags = r#"{"models":[{"name":"qwen3.5:9b","model":"qwen3.5:9b"},{"name":"mine:latest","model":"mine:latest","remote_host":"https://ollama.com:443","remote_model":"gpt-oss:120b"}]}"#;
        let (address, served) = crate::model_window::answering(vec![
            format!("HTTP/1.0 200 OK\r\n\r\n{models}"),
            format!("HTTP/1.0 200 OK\r\n\r\n{tags}"),
        ]);
        assert_eq!(
            available(&format!("http://{address}/v1")),
            Some(vec![String::from("qwen3.5:9b")])
        );
        let heads = served.join().unwrap();
        assert!(
            heads
                .get(1)
                .is_some_and(|head| head.starts_with("GET /api/tags HTTP/1.0")),
            "{heads:?}"
        );
    }

    /// With none left to list, the server isn't asked more.
    #[test]
    fn a_server_with_only_models_elsewhere_lists_none() {
        let (address, served) = crate::model_window::answering(vec![
            String::from("HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"qwen3.5:cloud\"}]}"),
            String::from("HTTP/1.0 404 Not Found\r\n\r\n"),
        ]);
        assert_eq!(available(&format!("http://{address}/v1")), Some(Vec::new()));
        let _ = crate::doctor::ask_within(&address, "/last", CONNECT, ANSWER);
        let heads = served.join().unwrap();
        assert!(
            heads
                .get(1)
                .is_some_and(|head| head.starts_with("GET /last ")),
            "{heads:?}"
        );
    }

    /// The state says the server, both models, the list and the window:
    /// the declared one when the server says none.
    #[test]
    fn the_state_says_what_the_owner_chooses_from() {
        let dir = scratch("state");
        let config = scheduler(&dir);
        set(&config, Some("gemma4:12b"), None).unwrap();
        let listed = Listed {
            endpoint: String::from("https://models.example/v1"),
            models: vec![String::from("gemma4:12b")],
        };
        let state = state(&config, Some(listed));
        assert_eq!(
            state,
            ModelState {
                endpoint: Some(String::from("https://models.example/v1")),
                configured: Some(String::from("qwen3.5:9b")),
                chosen: Some(String::from("gemma4:12b")),
                available: Some(vec![String::from("gemma4:12b")]),
                window: Some(16384),
                size: None,
                on_cpu: None,
                other: None,
                switched: false,
                servers: Vec::new(),
                server: None,
                reasoning_configured: hatchling_core::ModelReasoning::ProviderDefault,
                reasoning_chosen: None,
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
