//! `mend-address`: a model's server on this machine that the settings name
//! as `127.0.0.1`, written as `localhost` instead (#1422).
//!
//! The agent and egress take a server on this machine as `localhost` alone,
//! so a chat can't use one written by number. Settings from before may hold
//! one: the installer and `use-local` took it and wrote it down as given.
//! The two are the same server, so this writes the name in place of the
//! number, wherever a model's address is:
//!
//! 1. Both endpoints. A second server that is then the first again, with
//!    the same model, window, API and thinking, is taken out. One used any
//!    other way stays: the owner may have switched to it.
//! 2. The allowlist, where a server is listed once: of two entries for one
//!    port, the one written `localhost` already stays, else the narrower,
//!    `local-keyless:`, which never sends a key. A `public:` one, a site's
//!    page to read, is taken out: this machine never is one.
//! 3. The grants of runs and of the app.
//! 4. The files of the servers set up beside those ([`crate::model_servers`]).
//!
//! Only text changes: it asks no server anything, and no other setting
//! changes. The vault keeps a server's key under its address, so one that
//! takes a key is said to need it again. It says each thing it changes or
//! takes out, keeps what was there in a file beside it, and changes nothing
//! when nothing is written by number. All that could refuse it is looked at
//! first, and each file is moved into place whole, so a stop part way, also
//! for lost power, leaves each as it was or as it will be, and running it
//! again does the rest.
//!
//! It's root's, run before the service's settings are taken on: by the
//! installer on settings it keeps, before `doctor` looks at them, or by the
//! owner. A switch mends what it changes the same way
//! ([`crate::model_switch::changes`]).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hatchling_core::{ModelApi, ModelReasoning};

use crate::environment as env;
use crate::model_switch::{allowed, as_localhost, by_number, same_server};

/// The command to write a model's address on this machine as `localhost`.
pub const MEND_ADDRESS: &str = "mend-address";

/// The settings of the second model's server.
const OTHER_SERVER: [&str; 5] = [
    env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name,
    env::HATCHLING_SCHEDULER_MODEL_OTHER_NAME.name,
    env::HATCHLING_SCHEDULER_MODEL_OTHER_REASONING.name,
    env::HATCHLING_SCHEDULER_MODEL_OTHER_API.name,
    env::HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW.name,
];

/// Settings with no model's address by number, and how they came to it.
#[derive(Debug, Default)]
pub(crate) struct Mended {
    /// The settings, mended.
    pub(crate) settings: BTreeMap<String, String>,
    /// Each setting changed, and its new value, or `None` for one taken out.
    pub(crate) changes: Vec<(&'static str, Option<String>)>,
    /// Each change, in a sentence.
    pub(crate) said: Vec<String>,
}

impl Mended {
    /// Sets `key` to `value`, or takes it out.
    fn set(&mut self, key: &'static str, value: Option<String>) {
        match &value {
            Some(value) => self.settings.insert(key.to_owned(), value.clone()),
            None => self.settings.remove(key),
        };
        self.changes.retain(|(changed, _)| *changed != key);
        self.changes.push((key, value));
    }

    /// Writes the server at the setting `key` by its name.
    fn endpoint(&mut self, key: &'static str) {
        let Some(given) = self.settings.get(key).cloned() else {
            return;
        };
        if let Some(written) = usable(&given) {
            self.said
                .push(format!("{key}: {} is now {written}", given.trim()));
            self.set(key, Some(written));
        }
    }

    /// Takes the second server out when it's the first again, used the same.
    fn one_of_each(&mut self) {
        if second_is_the_first(&self.settings) {
            self.said.push(String::from(
                "HATCHLING_SCHEDULER_MODEL_OTHER_*: taken out, as it was the first server and its model again, with the same settings",
            ));
            for key in OTHER_SERVER {
                if self.settings.contains_key(key) {
                    self.set(key, None);
                }
            }
        }
    }

    /// Puts what `mend` makes of the list at the setting `key` in its place.
    fn list(&mut self, key: &'static str, mend: impl Fn(&str) -> Option<(String, Vec<String>)>) {
        if let Some((list, said)) = self.settings.get(key).and_then(|list| mend(list)) {
            self.said
                .extend(said.into_iter().map(|said| format!("{key}: {said}")));
            self.set(key, Some(list));
        }
    }
}

/// `given`, with each address of a model's server on this machine written
/// as `localhost`.
pub(crate) fn mended(given: &BTreeMap<String, String>) -> Mended {
    let mut mended = Mended {
        settings: given.clone(),
        ..Mended::default()
    };
    mended.endpoint(env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name);
    mended.endpoint(env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name);
    if !mended.changes.is_empty() {
        mended.one_of_each();
    }
    mended.list(env::HATCHLING_EGRESS_ALLOWLIST.name, allowlist);
    mended.list(env::HATCHLING_EGRESS_GRANTS.name, grants);
    mended.list(env::HATCHLING_API_GRANTS.name, grants);
    mended
}

/// The settings that take the second server out of `settings`, when it's
/// the first again, used the same: the owner is never offered a switch that
/// changes nothing.
pub(crate) fn second_taken_out(
    settings: &BTreeMap<String, String>,
) -> Vec<(&'static str, Option<String>)> {
    if second_is_the_first(settings) {
        OTHER_SERVER.map(|key| (key, None)).to_vec()
    } else {
        Vec::new()
    }
}

/// Whether the second server in `settings` is the first again, and nothing
/// is lost without it: the same server and model, with the same window, API
/// and thinking. The owner may have switched to one that's used another way.
fn second_is_the_first(settings: &BTreeMap<String, String>) -> bool {
    let set = |key: &str| {
        settings
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let (Some(endpoint), Some(name), Some(other), Some(others)) = (
        set(env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name),
        set(env::HATCHLING_SCHEDULER_MODEL_NAME.name),
        set(env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name),
        set(env::HATCHLING_SCHEDULER_MODEL_OTHER_NAME.name),
    ) else {
        return false;
    };
    // One that isn't set is the default, also where the other says it.
    let api = |key: &str| set(key).unwrap_or(ModelApi::ChatCompletions.as_setting());
    let thinking = |key: &str| set(key).unwrap_or(ModelReasoning::ProviderDefault.as_setting());
    name == others
        && same_server(endpoint, other)
        && set(env::HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW.name)
            == set(env::HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW.name)
        && api(env::HATCHLING_SCHEDULER_MODEL_API.name)
            == api(env::HATCHLING_SCHEDULER_MODEL_OTHER_API.name)
        && thinking(env::HATCHLING_SCHEDULER_MODEL_REASONING.name)
            == thinking(env::HATCHLING_SCHEDULER_MODEL_OTHER_REASONING.name)
}

/// `endpoint`, a server at `127.0.0.1`, written as one a run can use. None
/// for any other, and for one no run could use by its name either.
pub(crate) fn usable(endpoint: &str) -> Option<String> {
    as_localhost(endpoint.trim())
        .filter(|written| hatchling_model::Endpoint::parse(written).is_ok())
}

/// The items of `list`, comma-separated.
fn items(list: &str) -> Vec<&str> {
    list.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect()
}

/// `item`, an allowlist entry or a grant, for this machine by its name.
fn renamed(item: &str) -> String {
    item.replacen("127.0.0.1:", "localhost:", 1)
}

/// An allowlist entry for a server on this machine, by its name. One with
/// no qualifier is for a server that takes a key, so it's `local:`.
fn entry(item: &str) -> String {
    let written = renamed(item);
    if by_number(item) && allowed(item) == item {
        format!("local:{written}")
    } else {
        written
    }
}

/// How `item`, an allowlist entry, ranks to be the one kept of those for
/// one server: first one that egress takes as it's written, then the
/// narrower, `local-keyless:`, which never sends a key.
fn rank(item: &str) -> (bool, usize) {
    let written = entry(item);
    let narrow = ["local-keyless:", "local:", "internal:"]
        .iter()
        .position(|kind| written.starts_with(kind));
    (
        by_number(item) || narrow.is_none(),
        narrow.unwrap_or(usize::MAX),
    )
}

/// The allowlist `list` with no server by number, and what changed: none
/// when it had none. A server is listed once, as egress refuses the whole
/// list for one listed as two kinds. Any other entry stays as it is.
fn allowlist(list: &str) -> Option<(String, Vec<String>)> {
    let items = items(list);
    if !items.iter().any(|item| by_number(item)) {
        return None;
    }
    // A public source is a site's page, which this machine never is.
    let (public, items): (Vec<&str>, Vec<&str>) = items
        .into_iter()
        .partition(|item| by_number(item) && item.starts_with("public:"));
    let mut said: Vec<String> = public
        .iter()
        .map(|item| format!("{item} is taken out: a public source is never on this machine"))
        .collect();
    let mut kept = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let written = entry(item);
        let rivals = || {
            items
                .iter()
                .enumerate()
                .filter(|(_, rival)| allowed(&entry(rival)) == allowed(&written))
        };
        if !rivals().any(|(_, rival)| by_number(rival)) {
            kept.push(written);
            continue;
        }
        let stays = rivals().min_by_key(|(at, rival)| (rank(rival), *at));
        match stays {
            Some((stays, _)) if stays == at => {
                if written.starts_with("local-keyless:") && by_number(item) {
                    said.push(format!("{item} is now {written}"));
                } else if by_number(item) {
                    said.push(format!(
                        "{item} is now {written}. If its server takes a key, give it again: `sudo hatchling-broker secret add --for {}`",
                        allowed(&written)
                    ));
                }
                kept.push(written);
            }
            Some((_, stays)) => said.push(format!(
                "{item} is taken out: the server is listed once, as {}",
                entry(stays)
            )),
            None => {}
        }
    }
    Some((kept.join(","), said))
}

/// The grants `list` with no server by number, and what changed: none when
/// it had none.
fn grants(list: &str) -> Option<(String, Vec<String>)> {
    let items = items(list);
    if !items.iter().any(|item| by_number(item)) {
        return None;
    }
    let mut kept: Vec<String> = Vec::new();
    let mut said = Vec::new();
    for item in &items {
        if !by_number(item) {
            kept.push((*item).to_owned());
            continue;
        }
        let written = renamed(item);
        if items.contains(&written.as_str()) || kept.contains(&written) {
            said.push(format!("{item} is taken out: {written} is there"));
        } else {
            said.push(format!("{item} is now {written}"));
            kept.push(written);
        }
    }
    Some((kept.join(","), said))
}

/// A server's file to write again.
struct ServerFile {
    /// The server's name.
    name: String,
    /// What it holds now.
    before: String,
    /// What it will hold.
    after: String,
    /// The change, in a sentence.
    said: String,
}

/// The files of the servers `settings` name a directory of, that hold one
/// by number, and the directory.
fn server_files(
    settings: &BTreeMap<String, String>,
) -> Result<Option<(PathBuf, Vec<ServerFile>)>, String> {
    let named = settings.get(crate::model_servers::SERVERS_KEY);
    let servers = crate::model_servers::load(named.map(String::as_str))
        .map_err(|error| format!("{error}: fix that first; nothing was changed"))?;
    let dir = crate::model_add::servers_dir(settings)?;
    let mut files = Vec::new();
    for server in servers {
        let Some(written) = usable(&server.endpoint) else {
            continue;
        };
        let path = dir.join(format!("{}.json", server.label));
        let unread =
            |why: String| format!("can't read {}: {why}; nothing was changed", path.display());
        let before = std::fs::read_to_string(&path).map_err(|err| unread(err.to_string()))?;
        let mut stored: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(&before).map_err(|err| unread(err.to_string()))?;
        let said = format!("{}: {} is now {written}", path.display(), server.endpoint);
        stored.insert(String::from("endpoint"), serde_json::json!(written));
        let after = serde_json::to_string(&stored).map_err(|err| unread(err.to_string()))? + "\n";
        files.push(ServerFile {
            name: server.label,
            before,
            after,
            said,
        });
    }
    if files.is_empty() {
        return Ok(None);
    }
    crate::model_add::beside_is_ours(&dir)?;
    Ok(Some((dir, files)))
}

/// Writes each model's server on this machine that the settings at `path`,
/// which `owner` must own, name by number as `localhost`, in them and in
/// the servers' files, saying each change on `out`.
///
/// # Errors
///
/// Why not, in a sentence that says what was left as it was.
pub(crate) fn mend(path: &Path, owner: u32, out: &mut dyn std::io::Write) -> Result<(), String> {
    let text = crate::service_settings::read_trusted_text(path, owner)
        .map_err(|unread| format!("{}\n{}", unread.what, unread.fix))?;
    let settings = crate::doctor::parse_settings(&text);
    let mended = mended(&settings);
    let servers = server_files(&settings)?;
    if mended.changes.is_empty() && servers.is_none() {
        let _ = writeln!(
            out,
            "No model's address is written as 127.0.0.1: nothing was changed."
        );
        return Ok(());
    }
    let _ = writeln!(
        out,
        "A model's server on this machine is written as localhost, the one name a chat can use it by:"
    );
    if !mended.changes.is_empty() {
        let backup = crate::model_switch::rewrite(path, &text, &mended.changes)?;
        for said in &mended.said {
            let _ = writeln!(out, "  {said}");
        }
        let _ = writeln!(out, "  The old settings are in {}.", backup.display());
    }
    for (dir, file) in servers
        .iter()
        .flat_map(|(dir, files)| files.iter().map(move |file| (dir, file)))
    {
        let beside = dir.parent().unwrap_or(dir);
        let backup =
            crate::model_switch::back_up(&beside.join(format!("{}.json", file.name)), &file.before)
                .and_then(|backup| {
                    crate::model_add::place(dir, &file.name, file.after.as_bytes())
                        .map(|()| backup)
                        .map_err(|err| format!("can't write {}'s file: {err}", file.name))
                })
                .map_err(|why| format!("{why}; it's as it was. Run this again to do the rest"))?;
        let _ = writeln!(
            out,
            "  {}\n  The old file is {}.",
            file.said,
            backup.display()
        );
    }
    let _ = writeln!(out, "The broker uses this from its next start.");
    Ok(())
}

/// Runs `mend-address` on the service's settings at `path`, which `owner`
/// (root) owns: `me`, who runs this, has to be them.
#[must_use]
pub fn mend_main(program: &str, path: &Path, owner: u32, me: u32) -> ExitCode {
    let done = if me == owner {
        mend(path, owner, &mut std::io::stdout().lock())
    } else {
        Err(String::from(
            "it changes the service's settings: run it with sudo",
        ))
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{program} {MEND_ADDRESS}: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "model_mend_tests.rs"]
mod tests;
