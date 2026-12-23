//! `use-hosted … --add` and `use-local … --add`: a model server set up
//! beside the one in use, for the owner to switch to (WO-066, slice 5).
//!
//! The installer sets up each provider after the first this way. A server
//! added is a file in the operator's directory of servers
//! ([`crate::model_servers`]), with its key in the vault and egress
//! allowing and granting its host, as a switch leaves the old server. The
//! server in use, and what the owner chose on it, stay as they were.
//!
//! 1. A server already set up, as the first or the other, is said so, and
//!    nothing changes.
//! 2. For a hosted one, the vault must hold its key, asked for at
//!    `secret add`'s prompt when it doesn't; for a paid one, a spend limit
//!    is set when none is, as a switch does. A local one's server must
//!    have the model.
//! 3. The directory, when there is one, must load as the broker will read
//!    it, every file readable by all, and hold no server at the same
//!    endpoint and model under another name; the directory holding it,
//!    where the file is written first, must be the operator's alone.
//! 4. Its file is written whole beside the directory, root's and readable
//!    by all, and moved in; the directory is made, root's and readable by
//!    all, when there's none. Then every server in it must load, or the
//!    file is put back as it was.
//! 5. The settings are backed up and written, naming the directory and
//!    reaching the server, and the broker restarted.

use std::io::Write as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};

use crate::config::OtherModel;
use crate::environment as env;
use crate::model_switch::{Steps, Target};

/// Where the servers go when the settings name no directory.
pub const DEFAULT_SERVERS: &str = "/etc/hatchling/models";

/// The servers' files and directory: root's, readable by all, as each of
/// the service's processes reads them under its own user.
const FILE_MODE: u32 = 0o644;
const DIR_MODE: u32 = 0o755;

/// The server in `settings` that `target` already is, by its endpoint and
/// model: `first`, `other`, or none.
fn already(
    settings: &std::collections::BTreeMap<String, String>,
    target: &Target,
) -> Option<&'static str> {
    let is = |endpoint: &str, name: &str| {
        settings.get(endpoint).map(|value| value.trim()) == Some(target.endpoint.as_str())
            && settings.get(name).map(|value| value.trim()) == Some(target.model.as_str())
    };
    if is(
        env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name,
        env::HATCHLING_SCHEDULER_MODEL_NAME.name,
    ) {
        Some(crate::model_servers::FIRST)
    } else if is(
        env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name,
        env::HATCHLING_SCHEDULER_MODEL_OTHER_NAME.name,
    ) {
        Some(crate::model_servers::OTHER)
    } else {
        None
    }
}

/// `target`'s server, as a file in the directory of servers says it.
#[must_use]
pub fn server_text(target: &Target) -> String {
    let mut server = serde_json::json!({
        "version": 1,
        "endpoint": target.endpoint,
        "model": target.model,
    });
    if let Some(fields) = server.as_object_mut() {
        if let Some(api) = target.api {
            fields.insert(String::from("api"), serde_json::json!(api));
        }
        if target.thinking_off {
            fields.insert(String::from("reasoning"), serde_json::json!("disabled"));
        }
        if let Some(window) = target.window {
            fields.insert(String::from("context_window"), serde_json::json!(window));
        }
    }
    format!("{server}\n")
}

/// The directory of servers `settings` name, a trailing slash taken off,
/// or [`DEFAULT_SERVERS`].
pub(crate) fn servers_dir(
    settings: &std::collections::BTreeMap<String, String>,
) -> Result<PathBuf, String> {
    let Some(named) = settings
        .get(crate::model_servers::SERVERS_KEY)
        .map(|dir| dir.trim())
        .filter(|dir| !dir.is_empty())
    else {
        return Ok(PathBuf::from(DEFAULT_SERVERS));
    };
    // A trailing slash would follow a link at the directory's name.
    let dir = PathBuf::from(named.trim_end_matches('/'));
    if !dir.is_absolute() {
        return Err(format!(
            "{} names {}, not a directory by its absolute path: nothing was changed",
            crate::model_servers::SERVERS_KEY,
            dir.display()
        ));
    }
    Ok(dir)
}

/// The settings to change, from `settings`, for `target` set up in the
/// directory `dir`: egress reaches its server, and the settings name the
/// directory when they didn't.
fn settings_changes(
    settings: &std::collections::BTreeMap<String, String>,
    target: &Target,
    dir: &str,
) -> Vec<(&'static str, Option<String>)> {
    let mut changes = crate::model_switch::reaching(settings, target);
    let named = settings
        .get(crate::model_servers::SERVERS_KEY)
        .is_some_and(|dir| !dir.trim().is_empty());
    if !named {
        changes.push((crate::model_servers::SERVERS_KEY, Some(dir.to_owned())));
    }
    changes
}

/// Why the file or directory at `path` can't be read.
fn unread(path: &Path, err: &std::io::Error) -> String {
    format!("can't read {}: {err}; nothing was changed", path.display())
}

/// Refuses `dir`, a directory of servers, when the directory holding it,
/// where a server's file is written before it's moved in, isn't the
/// operator's alone.
pub(crate) fn beside_is_ours(dir: &Path) -> Result<(), String> {
    let parent = dir.parent().unwrap_or(dir);
    let meta = std::fs::symlink_metadata(parent).map_err(|err| unread(parent, &err))?;
    // A link there is everyone's to write, as its mode says.
    if !crate::model_servers::trusted(meta.uid(), meta.mode(), hatchling_sys::euid()) {
        return Err(format!(
            "{} must be a directory root's alone, writable by no one else, as a server's file is \
             written there first: nothing was changed",
            parent.display()
        ));
    }
    Ok(())
}

/// The servers in `dir` already, as the broker will read them, or none
/// when there's no directory yet. The directory holding it, where a file
/// is written before it's moved in, must be the operator's alone, as the
/// directory itself must be; and each file readable by all, as each of
/// the service's processes reads them under its own user.
fn set_up_in(dir: &Path) -> Result<Option<Vec<OtherModel>>, String> {
    beside_is_ours(dir)?;
    match std::fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(unread(dir, &err)),
    }
    let servers = crate::model_servers::load(Some(&dir.to_string_lossy()))
        .map_err(|error| format!("{error}: fix that first; nothing was changed"))?;
    let unreadable = |path: &Path| {
        format!(
            "{} must be readable by all, as each of the service's processes reads the servers \
             under its own user (0755 for the directory, 0644 for a file): nothing was changed",
            path.display()
        )
    };
    let mode = |path: &Path| {
        std::fs::symlink_metadata(path)
            .map(|meta| meta.mode())
            .map_err(|err| unread(path, &err))
    };
    if mode(dir)? & 0o005 != 0o005 {
        return Err(unreadable(dir));
    }
    for entry in std::fs::read_dir(dir).map_err(|err| unread(dir, &err))? {
        let path = entry.map_err(|err| unread(dir, &err))?.path();
        if mode(&path)? & 0o004 == 0 {
            return Err(unreadable(&path));
        }
    }
    Ok(Some(servers))
}

/// The server in `servers`, under a name other than `label`, that
/// `target` already is, by its endpoint and model.
fn already_in<'a>(servers: &'a [OtherModel], target: &Target, label: &str) -> Option<&'a str> {
    servers
        .iter()
        .find(|server| {
            server.label != label
                && (server.endpoint.as_str(), server.name.as_str())
                    == (target.endpoint.as_str(), target.model.as_str())
        })
        .map(|server| server.label.as_str())
}

/// What was at a server's file before it was written, to put back.
enum Before {
    /// No file.
    Nothing,
    /// A file holding this.
    Held(Vec<u8>),
}

/// Makes `bytes` the server file `name` in `dir`, whole or not at all:
/// written beside the directory, in a file made new, and moved in.
pub(crate) fn place(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let parent = dir.parent().unwrap_or(dir);
    let next = parent.join(format!(".hatchling-server-{name}.next"));
    // One left by a write that stopped, never opened: a link there would
    // be followed. Anything there that can't be removed fails the write,
    // as the file is made new.
    let _ = std::fs::remove_file(&next);
    let put = || -> std::io::Result<()> {
        let mut written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(&next)?;
        written.write_all(bytes)?;
        written.set_permissions(std::fs::Permissions::from_mode(FILE_MODE))?;
        std::fs::rename(&next, dir.join(format!("{name}.json")))
    };
    put().inspect_err(|_| {
        let _ = std::fs::remove_file(&next);
    })
}

/// Writes `text` as the server file `name` in `dir`, with `found` the
/// servers [`set_up_in`] found there, or none and no directory, to make.
/// Answers what was there.
fn write_server(
    dir: &Path,
    name: &str,
    text: &str,
    found: Option<&[OtherModel]>,
) -> Result<Before, String> {
    let failed = |err: std::io::Error| {
        format!(
            "can't write the server's file in {}: {err}; nothing was changed",
            dir.display()
        )
    };
    let Some(found) = found else {
        // Made new, so never one someone else made first.
        std::fs::DirBuilder::new()
            .mode(DIR_MODE)
            .create(dir)
            .map_err(failed)?;
        // Readable by all, whatever the umask took off.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(DIR_MODE)).map_err(failed)?;
        place(dir, name, text.as_bytes()).map_err(failed)?;
        return Ok(Before::Nothing);
    };
    // Every file there loaded as a server, by its name: this one is there
    // when a server goes by it, a regular file, and small.
    let before = if found.iter().any(|server| server.label == name) {
        Before::Held(std::fs::read(dir.join(format!("{name}.json"))).map_err(failed)?)
    } else {
        Before::Nothing
    };
    place(dir, name, text.as_bytes()).map_err(failed)?;
    Ok(before)
}

/// Puts the server file `name` in `dir` back as it was `before`.
fn put_back(dir: &Path, name: &str, before: Before) -> Result<(), String> {
    let file = dir.join(format!("{name}.json"));
    let put = match before {
        Before::Nothing => std::fs::remove_file(&file),
        Before::Held(held) => place(dir, name, &held),
    };
    put.map_err(|err| format!("{} couldn't be put back as it was ({err})", file.display()))
}

/// Sets `target` up beside the server in use, in the settings at `path`,
/// with `steps`, saying what it did on `out`.
///
/// # Errors
///
/// Why not, in a sentence that says what was left as it was.
pub(crate) fn add_with(
    target: &Target,
    path: &Path,
    steps: &Steps<'_>,
    out: &mut dyn std::io::Write,
) -> Result<(), String> {
    let label = target
        .add
        .as_deref()
        .ok_or_else(|| String::from("a server set up beside the one in use needs its name"))?;
    let text = crate::service_settings::read_trusted_text(path, steps.owner)
        .map_err(|unread| format!("{}\n{}", unread.what, unread.fix))?;
    // A server named as 127.0.0.1 is written as localhost with this.
    let mended = crate::model_mend::mended(&crate::doctor::parse_settings(&text));
    let settings = mended.settings;
    if let Some(which) = already(&settings, target) {
        let _ = writeln!(
            out,
            "{} at {} is set up already, as the {which} server: nothing was changed.",
            target.model, target.endpoint
        );
        return Ok(());
    }
    let dir = servers_dir(&settings)?;
    let found = set_up_in(&dir)?;
    if let Some(other) = already_in(found.as_deref().unwrap_or_default(), target, label) {
        let _ = writeln!(
            out,
            "{} at {} is set up already, as the {other} server: nothing was changed.",
            target.model, target.endpoint
        );
        return Ok(());
    }
    let paid = crate::model_switch::paid(target)
        .map(|provider| {
            crate::model_switch::usage_dir(&settings, target).map(|usage| (provider, usage))
        })
        .transpose()?;
    if target.local {
        crate::model_switch::has_model(target)?;
    } else {
        let _ = writeln!(out, "The key for {}:", target.destination);
        (steps.ask_key)(&target.destination)?;
    }
    if let Some((provider, usage)) = paid {
        crate::model_switch::limit_spend(target, provider, &usage, steps, out)?;
    }
    let before = write_server(&dir, label, &server_text(target), found.as_deref())?;
    let replaced = matches!(before, Before::Held(_));
    // Every server there, as the broker will read them at its start.
    let dir_text = dir.to_string_lossy().into_owned();
    if let Err(error) = crate::model_servers::load(Some(&dir_text)) {
        let undone = put_back(&dir, label, before).err().unwrap_or_default();
        return Err(format!(
            "{error}: so {label} wasn't set up, and the settings weren't changed {undone}"
        )
        .trim_end()
        .to_owned());
    }
    let backup = match crate::model_switch::rewrite(
        path,
        &text,
        &crate::model_switch::with_mended(
            mended.changes,
            settings_changes(&settings, target, &dir_text),
        ),
    ) {
        Ok(backup) => backup,
        Err(why) => {
            let undone = put_back(&dir, label, before).err().unwrap_or_default();
            return Err(format!("{why} {undone}").trim_end().to_owned());
        }
    };
    for said in &mended.said {
        let _ = writeln!(out, "{said}");
    }
    let _ = writeln!(
        out,
        "{label}: {} at {} is {} beside the server in use, in {}. The old settings are in {}.",
        target.model,
        target.endpoint,
        if replaced { "set up again" } else { "set up" },
        dir.join(format!("{label}.json")).display(),
        backup.display()
    );
    let _ = writeln!(
        out,
        "The owner switches to it in the app, under Settings, General, Model, or with `hatchling-broker models use {label}`."
    );
    if !target.restart {
        let _ = writeln!(
            out,
            "Restart the broker to offer it: `sudo systemctl restart hatchling`."
        );
        return Ok(());
    }
    (steps.restart)()?;
    let _ = writeln!(out, "Restarted the broker.");
    Ok(())
}

#[cfg(test)]
#[path = "model_add_tests.rs"]
mod tests;
