//! More model servers the owner may switch to (WO-066, slice 5).
//!
//! The operator sets up the first model's server in the service's
//! settings (`HATCHLING_SCHEDULER_MODEL_*`), and may set up a second
//! there (`HATCHLING_SCHEDULER_MODEL_OTHER_*`). Any number more are files:
//! one JSON file, `<name>.json`, in the directory
//! `HATCHLING_SCHEDULER_MODEL_SERVERS` names, each saying the server's
//! endpoint, the model on it, the API it speaks, and how hard it thinks
//! and its window when the operator says. The owner switches between them
//! all ([`crate::model_choice`]).
//!
//! **Who may set one up.** The threat is the owner's words going to a
//! server the operator didn't allow, so only the operator sets one up:
//! the directory and every file must be root's (or, for a process not
//! running as root, its own user's), and writable by no one else, as
//! harness manifests must ([`crate::harness_manifest`]). A file names no key: the vault keeps
//! each server's key under its destination, and egress reaches only the
//! hosts the operator allows and grants.
//!
//! **Read at the start.** Each of the service's processes reads them as
//! it reads its settings, under its own user, so they must be readable by
//! all of them. Each file is checked whole: a field that's wrong refuses
//! the start, naming the file and the field, so the owner never switches
//! to a server half set up. Every file in the directory must be a server:
//! anything else there, an editor's backup among them, refuses it too.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Error;
use crate::config::OtherModel;

/// The setting naming the directory.
pub const SERVERS_KEY: &str = crate::environment::HATCHLING_SCHEDULER_MODEL_SERVERS.name;

/// The name the second server in the service's settings goes by
/// (`HATCHLING_SCHEDULER_MODEL_OTHER_*`): no file may take it.
pub const OTHER: &str = "other";

/// The name the first server goes by, the operator's own
/// (`HATCHLING_SCHEDULER_MODEL_*`): no file may take it.
pub const FIRST: &str = "first";

/// The file format's version.
const VERSION: u32 = 1;

/// The most a file may hold.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// The most servers the directory may hold.
pub const MAX_SERVERS: usize = 32;

/// The longest server name.
const MAX_NAME_BYTES: usize = 32;

/// A file, as it's written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    /// [`VERSION`].
    version: u32,
    /// The API's base URL.
    endpoint: String,
    /// The model's id on it.
    model: String,
    /// The API it speaks; chat completions when unset.
    #[serde(default)]
    api: Option<String>,
    /// How hard it thinks; the provider's default when unset.
    #[serde(default)]
    reasoning: Option<String>,
    /// Its window in tokens, when the operator declares it.
    #[serde(default)]
    context_window: Option<u32>,
}

/// A refusal naming the file and its field.
fn refused(path: &Path, field: &str, reason: impl Into<String>) -> Error {
    Error::ModelServer {
        path: path.to_path_buf(),
        field: field.to_owned(),
        reason: reason.into(),
    }
}

/// Whether a file or directory with `uid` and `mode` may set up a server
/// for a process running as `euid`: root's or `euid`'s, and writable by
/// no one else.
pub(crate) const fn trusted(uid: u32, mode: u32, euid: u32) -> bool {
    (uid == euid || uid == 0) && mode & 0o022 == 0
}

/// Checks `meta`, `path`'s, is the operator's alone, for a process
/// running as `euid`.
fn check_owner(path: &Path, meta: &std::fs::Metadata, euid: u32) -> Result<(), Error> {
    if trusted(meta.uid(), meta.mode(), euid) {
        return Ok(());
    }
    let whose = owners(euid);
    Err(refused(
        path,
        "owner",
        format!(
            "must be {whose}, and writable by no one else: a server another user can set up \
             could take the owner's words where the operator didn't allow"
        ),
    ))
}

/// Whose a server's files may be, for a process running as `euid`.
fn owners(euid: u32) -> String {
    if euid == 0 {
        String::from("root's")
    } else {
        format!("root's or uid {euid}'s")
    }
}

/// Why `error` refused a file, without the text that was in it: a value
/// in the wrong field could be a key.
fn json_reason(error: &serde_json::Error) -> String {
    let at = format!("at line {}, column {}", error.line(), error.column());
    match error.classify() {
        serde_json::error::Category::Data => {
            format!("a field is missing, unknown, or of the wrong type, {at}")
        }
        serde_json::error::Category::Io
        | serde_json::error::Category::Syntax
        | serde_json::error::Category::Eof => format!("isn't JSON, {at}"),
    }
}

/// The servers set up in the directory `raw` names, each checked, in the
/// order of their names. None when `raw` is unset or blank.
///
/// # Errors
///
/// [`Error::InvalidConfig`] for a directory that isn't absolute;
/// [`Error::ModelServer`], naming the file and its field, for a
/// directory or file that isn't the operator's alone, or a file that's
/// wrong in any way.
pub fn load(raw: Option<&str>) -> Result<Vec<OtherModel>, Error> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(Vec::new());
    };
    // A trailing slash would follow a link at the directory's name.
    let dir = PathBuf::from(raw.trim_end_matches('/'));
    if !dir.is_absolute() {
        return Err(Error::InvalidConfig {
            key: SERVERS_KEY,
            reason: format!("must be an absolute directory: {raw}"),
        });
    }
    let euid = hatchling_sys::euid();
    let meta = std::fs::symlink_metadata(&dir)
        .map_err(|error| refused(&dir, "directory", format!("is unreadable: {error}")))?;
    if !meta.file_type().is_dir() {
        return Err(refused(&dir, "directory", "is not a directory"));
    }
    check_owner(&dir, &meta, euid)?;
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(&dir)
        .map_err(|error| refused(&dir, "directory", format!("is unreadable: {error}")))?
    {
        let entry =
            entry.map_err(|error| refused(&dir, "directory", format!("is unreadable: {error}")))?;
        paths.push(entry.path());
        if paths.len() > MAX_SERVERS {
            return Err(refused(
                &dir,
                "directory",
                format!("holds more than {MAX_SERVERS} files"),
            ));
        }
    }
    paths.sort();
    // Each name is its file's, so no two servers share one.
    paths.iter().map(|path| read(path, euid)).collect()
}

/// The server at `path`, read and checked.
fn read(path: &Path, euid: u32) -> Result<OtherModel, Error> {
    use std::io::Read as _;
    let stem = path
        .extension()
        .filter(|extension| *extension == "json")
        .and_then(|_| path.file_stem())
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            refused(
                path,
                "file",
                "a model server is a <name>.json file, and nothing else",
            )
        })?;
    check_name(stem).map_err(|reason| refused(path, "name", reason))?;
    let unreadable =
        |error: std::io::Error| refused(path, "file", format!("is unreadable: {error}"));
    let meta = std::fs::symlink_metadata(path).map_err(unreadable)?;
    if !meta.file_type().is_file() {
        return Err(refused(path, "file", "is not a regular file"));
    }
    check_owner(path, &meta, euid)?;
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let opened = file.metadata().map_err(unreadable)?;
    if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
        return Err(refused(path, "file", "changed as it was read"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Err(refused(
            path,
            "file",
            format!("is over {MAX_FILE_BYTES} bytes"),
        ));
    }
    let stored: Stored = serde_json::from_slice(&bytes)
        .map_err(|error| refused(path, "json", json_reason(&error)))?;
    check(path, stem, stored)
}

/// The server `stored` sets up, named `name`, every field checked.
fn check(path: &Path, name: &str, stored: Stored) -> Result<OtherModel, Error> {
    if stored.version != VERSION {
        return Err(refused(
            path,
            "version",
            format!("must be {VERSION}, not {}", stored.version),
        ));
    }
    if crate::model_choice::destination(&stored.endpoint).is_none() {
        return Err(refused(
            path,
            "endpoint",
            "expected https://<host>/<path>, or http://localhost:<port>/<path>",
        ));
    }
    if !crate::model_choice::valid_name(&stored.model) {
        return Err(refused(path, "model", "not a model's id"));
    }
    let api = match stored.api {
        None => hatchling_core::ModelApi::ChatCompletions,
        Some(raw) => hatchling_core::ModelApi::parse(&raw)
            .ok_or_else(|| refused(path, "api", hatchling_core::ModelApi::EXPECTED))?,
    };
    let reasoning = match stored.reasoning {
        None => hatchling_core::ModelReasoning::ProviderDefault,
        Some(raw) => hatchling_core::ModelReasoning::parse(&raw)
            .ok_or_else(|| refused(path, "reasoning", hatchling_core::ModelReasoning::EXPECTED))?,
    };
    if stored
        .context_window
        .is_some_and(|window| window < crate::config::MIN_CONTEXT_WINDOW)
    {
        return Err(refused(
            path,
            "context_window",
            format!(
                "at least {} tokens, what the agent's loop needs",
                crate::config::MIN_CONTEXT_WINDOW
            ),
        ));
    }
    Ok(OtherModel {
        label: name.to_owned(),
        endpoint: stored.endpoint,
        name: stored.model,
        reasoning,
        api,
        context_window: stored.context_window,
    })
}

/// Checks `name` is one a server can go by: up to [`MAX_NAME_BYTES`]
/// lower-case letters, digits and inner dashes, starting with a letter,
/// and not [`FIRST`] or [`OTHER`], the service settings' two.
///
/// # Errors
///
/// Why it can't.
pub fn check_name(name: &str) -> Result<(), String> {
    let well_formed = name.len() <= MAX_NAME_BYTES
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !well_formed {
        return Err(format!(
            "{name:?} isn't a server's name: up to {MAX_NAME_BYTES} lower-case letters, digits \
             and inner dashes, starting with a letter"
        ));
    }
    if name == FIRST || name == OTHER {
        return Err(format!(
            "{name:?} is the name of a server in the service's settings"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "model_servers_tests.rs"]
mod tests;
