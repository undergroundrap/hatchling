use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::*;
use crate::model_switch::{Defaulted, USE_HOSTED, USE_LOCAL, target};

fn s(text: &str) -> String {
    text.to_owned()
}

/// A service's settings, a local model in use, its servers in `models`
/// beside them, with `extra` lines: the directory and the settings' path.
fn service(name: &str, extra: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("hatchling-add-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.join("hatchling.env");
    std::fs::write(
        &path,
        String::from("# Hatchling\nHATCHLING_SCHEDULER_DIR=")
            + &dir.join("schedules").display().to_string()
            + "\nHATCHLING_SCHEDULER_MODEL_SERVERS="
            + &dir.join("models").display().to_string()
            + "\nHATCHLING_SCHEDULER_MODEL_ENDPOINT=http://localhost:11434/v1\nHATCHLING_SCHEDULER_MODEL_NAME=qwen3.5:9b\nHATCHLING_EGRESS_ALLOWLIST=local-keyless:localhost:11434\nHATCHLING_EGRESS_GRANTS=localhost:11434\n"
            + extra,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    (dir, path)
}

fn settings_of(path: &Path) -> BTreeMap<String, String> {
    crate::doctor::parse_settings(&std::fs::read_to_string(path).unwrap())
}

fn backups(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|entry| {
            entry.as_ref().is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("hatchling.env.before-")
            })
        })
        .count()
}

/// What the steps were asked: keys, spend limits and restarts.
#[derive(Default)]
struct Asked {
    keys: RefCell<Vec<String>>,
    limits: Cell<u32>,
    restarts: Cell<u32>,
}

/// A provider is set up beside the one in use: its key asked for, a spend
/// limit set, its file written as the broker reads it, root's and readable
/// by all, egress reaching it, and the broker restarted. The server in use
/// is as it was.
#[test]
fn a_provider_is_set_up_beside_the_one_in_use() {
    let (dir, path) = service("beside", "");
    let asked = Asked::default();
    let steps = Steps {
        owner: hatchling_sys::euid(),
        ask_key: &|destination| {
            asked.keys.borrow_mut().push(destination.to_owned());
            Ok(())
        },
        spend_limit: &|_| {
            asked.limits.set(asked.limits.get() + 1);
            Ok(Defaulted::Set)
        },
        restart: &|| {
            asked.restarts.set(asked.restarts.get() + 1);
            Ok(())
        },
    };
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    let mut said = Vec::new();
    add_with(&anthropic, &path, &steps, &mut said).unwrap();
    let said = String::from_utf8(said).unwrap();
    assert_eq!(*asked.keys.borrow(), ["api.anthropic.com:443"]);
    assert_eq!((asked.limits.get(), asked.restarts.get()), (1, 1));
    assert!(
        said.contains("hatchling-broker models use anthropic"),
        "{said}"
    );
    let file = dir.join("models").join("anthropic.json");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        server_text(&anthropic)
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&dir.join("models")), mode(&file)), (0o755, 0o644));
    let servers =
        crate::model_servers::load(Some(&dir.join("models").display().to_string())).unwrap();
    assert_eq!(
        servers
            .iter()
            .map(|server| (
                server.label.as_str(),
                server.endpoint.as_str(),
                server.name.as_str()
            ))
            .collect::<Vec<_>>(),
        [(
            "anthropic",
            "https://api.anthropic.com/v1",
            "claude-opus-5-5"
        )]
    );
    let settings = settings_of(&path);
    let get = |key: &str| settings.get(key).map(String::as_str);
    assert_eq!(
        get("HATCHLING_SCHEDULER_MODEL_ENDPOINT"),
        Some("http://localhost:11434/v1")
    );
    assert_eq!(get("HATCHLING_SCHEDULER_MODEL_NAME"), Some("qwen3.5:9b"));
    assert_eq!(
        get("HATCHLING_EGRESS_ALLOWLIST"),
        Some("local-keyless:localhost:11434,api.anthropic.com:443")
    );
    assert_eq!(
        get("HATCHLING_EGRESS_GRANTS"),
        Some("localhost:11434,api.anthropic.com:443")
    );
    assert_eq!(backups(&dir), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server already set up, as the first or the other, is said so: no key
/// asked for, no file, no change.
#[test]
fn a_server_set_up_already_changes_nothing() {
    let (dir, path) = service(
        "already",
        "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT=https://api.anthropic.com/v1\nHATCHLING_SCHEDULER_MODEL_OTHER_NAME=claude-opus-5-5\n",
    );
    let before = std::fs::read_to_string(&path).unwrap();
    let steps = Steps {
        owner: hatchling_sys::euid(),
        ask_key: &|_| Err(s("no key is asked for")),
        spend_limit: &|_| Err(s("no limit is set")),
        restart: &|| Err(s("nothing is restarted")),
    };
    for (args, which) in [
        (&["--model", "qwen3.5:9b", "--add"][..], "first"),
        (
            &["--model", "qwen3.5:9b", "--add", "--name", "spare"][..],
            "first",
        ),
    ] {
        let mut said = Vec::new();
        add_with(&target(USE_LOCAL, args).unwrap(), &path, &steps, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains(&format!("as the {which} server: nothing was changed")),
            "{said}"
        );
    }
    let mut said = Vec::new();
    add_with(
        &target(USE_HOSTED, &["anthropic", "--add"]).unwrap(),
        &path,
        &steps,
        &mut said,
    )
    .unwrap();
    assert!(
        String::from_utf8(said)
            .unwrap()
            .contains("as the other server")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert!(!dir.join("models").exists());
    assert_eq!(backups(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key not given, or a spend limit that can't be set, stops it before
/// anything is written.
#[test]
fn no_key_or_no_limit_changes_nothing() {
    let (dir, path) = service("refused", "");
    let before = std::fs::read_to_string(&path).unwrap();
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    let no_key = Steps {
        owner: hatchling_sys::euid(),
        ask_key: &|_| Err(s("the key wasn't stored, so nothing was changed")),
        spend_limit: &|_| Ok(Defaulted::Set),
        restart: &|| Ok(()),
    };
    let why = add_with(&anthropic, &path, &no_key, &mut Vec::new()).unwrap_err();
    assert!(why.contains("the key wasn't stored"), "{why}");
    let no_limit = Steps {
        ask_key: &|_| Ok(()),
        spend_limit: &|_| Ok(Defaulted::Unreadable),
        ..no_key
    };
    let why = add_with(&anthropic, &path, &no_limit, &mut Vec::new()).unwrap_err();
    assert!(why.contains("no spend limit could be set"), "{why}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert!(!dir.join("models").exists());
    assert_eq!(backups(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Steps that ask nothing, set nothing and restart nothing, and allow it.
macro_rules! allowing {
    () => {
        Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Ok(()),
            spend_limit: &|_| Ok(Defaulted::Kept),
            restart: &|| Ok(()),
        }
    };
}

/// Writes `text` as `path`, readable by all.
fn put(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// A local server must have the model: nothing is asked or written when
/// nothing there lists it.
#[test]
fn a_local_server_without_the_model_changes_nothing() {
    let (dir, path) = service("local", "");
    let before = std::fs::read_to_string(&path).unwrap();
    let steps = Steps {
        owner: hatchling_sys::euid(),
        ask_key: &|_| Err(s("no key is asked for")),
        spend_limit: &|_| Err(s("no limit is set")),
        restart: &|| Err(s("nothing is restarted")),
    };
    let spare = target(
        USE_LOCAL,
        &[
            "--model",
            "qwen3.5:9b",
            "--endpoint",
            "http://localhost:9/v1",
            "--add",
            "--name",
            "spare",
        ],
    )
    .unwrap();
    let why = add_with(&spare, &path, &steps, &mut Vec::new()).unwrap_err();
    assert!(why.contains("lists its models"), "{why}");
    assert!(!dir.join("models").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A directory that wouldn't load is refused before anything is written; a
/// server that, with the others there, wouldn't load at the broker's start
/// is taken back out, and the settings left alone; one set up again
/// replaces its file.
#[test]
fn a_server_that_wouldnt_load_is_taken_back_out() {
    let (dir, path) = service("unloaded", "");
    let steps = allowing!();
    let first = target(USE_HOSTED, &["openrouter", "--add", "--no-restart"]).unwrap();
    add_with(&first, &path, &steps, &mut Vec::new()).unwrap();
    let models = dir.join("models");
    let file = models.join("openrouter.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    let settings = std::fs::read_to_string(&path).unwrap();
    // Another file there that isn't a server.
    put(&models.join("broken.json"), "{}");
    let again = target(
        USE_HOSTED,
        &[
            "openrouter",
            "--model",
            "google/gemma-4-31b-it:free",
            "--add",
        ],
    )
    .unwrap();
    let why = add_with(&again, &path, &steps, &mut Vec::new()).unwrap_err();
    assert!(
        why.contains("broken.json") && why.contains("fix that first"),
        "{why}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), kept);
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    assert!(add_with(&anthropic, &path, &steps, &mut Vec::new()).is_err());
    assert!(!models.join("anthropic.json").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
    // As many servers as the broker takes: one more is taken back out.
    std::fs::remove_file(models.join("broken.json")).unwrap();
    let most = crate::model_servers::MAX_SERVERS;
    for spare in 1..most {
        put(&models.join(format!("spare{spare}.json")), &kept);
    }
    let why = add_with(&anthropic, &path, &steps, &mut Vec::new()).unwrap_err();
    assert!(why.contains("anthropic wasn't set up"), "{why}");
    assert!(!models.join("anthropic.json").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
    // Set up again, with room: the file is replaced.
    for spare in 1..most {
        std::fs::remove_file(models.join(format!("spare{spare}.json"))).unwrap();
    }
    let mut said = Vec::new();
    add_with(&again, &path, &steps, &mut said).unwrap();
    assert!(String::from_utf8(said).unwrap().contains("is set up again"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), server_text(&again));
    // The same again, under its own name, is no other server's.
    let mut said = Vec::new();
    add_with(&again, &path, &steps, &mut said).unwrap();
    assert!(String::from_utf8(said).unwrap().contains("is set up again"));
    // Nothing half-written is left beside the directory.
    assert!(!dir.join(".hatchling-server-openrouter.next").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Settings that can't be written put the server's file back as it was,
/// or take it out.
#[test]
fn a_server_is_put_back_when_the_settings_cant_be_written() {
    let (dir, path) = service("unwritten", "");
    let steps = allowing!();
    let first = target(USE_HOSTED, &["openrouter", "--add", "--no-restart"]).unwrap();
    add_with(&first, &path, &steps, &mut Vec::new()).unwrap();
    let file = dir.join("models").join("openrouter.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    // Where the settings are written first, a directory.
    std::fs::create_dir(path.with_extension("env.next")).unwrap();
    let again = target(
        USE_HOSTED,
        &[
            "openrouter",
            "--model",
            "google/gemma-4-31b-it:free",
            "--add",
        ],
    )
    .unwrap();
    let why = add_with(&again, &path, &steps, &mut Vec::new()).unwrap_err();
    assert!(why.contains("can't write"), "{why}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), kept);
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    assert!(add_with(&anthropic, &path, &steps, &mut Vec::new()).is_err());
    assert!(!dir.join("models").join("anthropic.json").exists());
    assert!(!dir.join(".hatchling-server-openrouter.next").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server is written only in a directory the broker would load, readable
/// by all, inside one the operator alone may write; a link left where its
/// file is written first is never followed.
#[test]
fn only_the_operators_directory_is_written_in() {
    let (dir, path) = service("trusted", "");
    let steps = allowing!();
    let anthropic = target(USE_HOSTED, &["anthropic", "--add", "--no-restart"]).unwrap();
    let models = dir.join("models");
    let refused = |why: &str| {
        let said = add_with(&anthropic, &path, &steps, &mut Vec::new()).unwrap_err();
        assert!(said.contains(why), "{said}");
        assert!(!models.join("anthropic.json").exists());
    };
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // The directory holding it, writable by others.
    mode(&dir, 0o777);
    refused("must be a directory root's alone");
    assert!(!models.exists());
    mode(&dir, 0o755);
    // The directory, a link to another.
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    mode(&elsewhere, 0o755);
    std::os::unix::fs::symlink(&elsewhere, &models).unwrap();
    refused("is not a directory");
    assert!(!elsewhere.join("anthropic.json").exists());
    std::fs::remove_file(&models).unwrap();
    // Not readable by all: the directory, then a file in it.
    std::fs::create_dir(&models).unwrap();
    mode(&models, 0o700);
    refused("must be readable by all");
    mode(&models, 0o755);
    let openai = target(USE_HOSTED, &["openai", "--add"]).unwrap();
    put(&models.join("openai.json"), &server_text(&openai));
    mode(&models.join("openai.json"), 0o600);
    refused("must be readable by all");
    std::fs::remove_file(models.join("openai.json")).unwrap();
    // A link where the file is written first.
    let victim = dir.join("victim");
    std::fs::write(&victim, "kept").unwrap();
    std::os::unix::fs::symlink(&victim, dir.join(".hatchling-server-anthropic.next")).unwrap();
    add_with(&anthropic, &path, &steps, &mut Vec::new()).unwrap();
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "kept");
    assert_eq!(
        std::fs::read_to_string(models.join("anthropic.json")).unwrap(),
        server_text(&anthropic)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A directory that can't be looked up is never taken for one that isn't
/// there.
#[test]
fn a_directory_that_cant_be_looked_up_is_refused() {
    let (dir, path) = service("unlooked", "");
    let long = "m".repeat(300);
    let text = std::fs::read_to_string(&path).unwrap().replace(
        &format!("{}\n", dir.join("models").display()),
        &format!("{}\n", dir.join(&long).display()),
    );
    std::fs::write(&path, text).unwrap();
    let steps = allowing!();
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    let why = add_with(&anthropic, &path, &steps, &mut Vec::new()).unwrap_err();
    assert!(why.starts_with("can't read"), "{why}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server in the directory under another name, at the same endpoint and
/// model, is said so, and nothing changes.
#[test]
fn a_server_in_the_directory_under_another_name_changes_nothing() {
    let (dir, path) = service("named", "");
    let steps = allowing!();
    // Through the switch, as `use-hosted --add` runs it: the model in use
    // stays.
    let work = target(USE_HOSTED, &["openai", "--add", "--name", "work"]).unwrap();
    crate::model_switch::switch_with(&work, &path, &steps, &mut Vec::new()).unwrap();
    assert!(dir.join("models").join("work.json").exists());
    let settings = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        settings_of(&path)
            .get("HATCHLING_SCHEDULER_MODEL_ENDPOINT")
            .map(String::as_str),
        Some("http://localhost:11434/v1")
    );
    let no = Steps {
        owner: hatchling_sys::euid(),
        ask_key: &|_| Err(s("no key is asked for")),
        spend_limit: &|_| Err(s("no limit is set")),
        restart: &|| Err(s("nothing is restarted")),
    };
    let mut said = Vec::new();
    add_with(
        &target(USE_HOSTED, &["openai", "--add"]).unwrap(),
        &path,
        &no,
        &mut said,
    )
    .unwrap();
    let said = String::from_utf8(said).unwrap();
    assert!(
        said.contains("as the work server: nothing was changed"),
        "{said}"
    );
    assert!(!dir.join("models").join("openai.json").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file says what the broker needs of the server, and nothing it
/// doesn't.
#[test]
fn a_server_file_says_its_server() {
    let hosted = |args: &[&str]| server_text(&target(USE_HOSTED, args).unwrap());
    assert_eq!(
        hosted(&["openrouter", "--add"]),
        "{\"context_window\":1000000,\"endpoint\":\"https://openrouter.ai/api/v1\",\"model\":\"nvidia/nemotron-3-ultra-550b-a55b:free\",\"reasoning\":\"disabled\",\"version\":1}\n"
    );
    assert_eq!(
        hosted(&["openai", "--add"]),
        "{\"api\":\"responses\",\"context_window\":272000,\"endpoint\":\"https://api.openai.com/v1\",\"model\":\"gpt-6.2-astra\",\"version\":1}\n"
    );
    assert_eq!(
        hosted(&[
            "--endpoint",
            "https://models.example/v1",
            "--model",
            "m",
            "--add",
            "--name",
            "work"
        ]),
        "{\"endpoint\":\"https://models.example/v1\",\"model\":\"m\",\"version\":1}\n"
    );
}

/// The directory is the settings', a trailing slash taken off, else the
/// default; a relative one is refused. A server set up names it in the
/// settings when they didn't.
#[test]
fn the_directory_is_the_settings_or_the_default() {
    let settings = |dir: &str| BTreeMap::from([(s(crate::model_servers::SERVERS_KEY), s(dir))]);
    assert_eq!(
        servers_dir(&BTreeMap::new()).unwrap(),
        PathBuf::from(DEFAULT_SERVERS)
    );
    assert_eq!(
        servers_dir(&settings(" /srv/models/ ")).unwrap(),
        PathBuf::from("/srv/models")
    );
    assert_eq!(
        servers_dir(&settings("")).unwrap(),
        PathBuf::from(DEFAULT_SERVERS)
    );
    for wrong in ["models", "/"] {
        assert!(servers_dir(&settings(wrong)).is_err(), "{wrong}");
    }
    let anthropic = target(USE_HOSTED, &["anthropic", "--add"]).unwrap();
    let named = |changes: &[(&str, Option<String>)]| {
        changes
            .iter()
            .find(|(key, _)| *key == crate::model_servers::SERVERS_KEY)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        named(&settings_changes(
            &BTreeMap::new(),
            &anthropic,
            DEFAULT_SERVERS
        )),
        Some(Some(s(DEFAULT_SERVERS)))
    );
    assert_eq!(
        named(&settings_changes(
            &settings("/srv/models"),
            &anthropic,
            "/srv/models"
        )),
        None
    );
    // A blank setting is none: the broker would read no directory.
    assert_eq!(
        named(&settings_changes(
            &settings(" "),
            &anthropic,
            DEFAULT_SERVERS
        )),
        Some(Some(s(DEFAULT_SERVERS)))
    );
}

/// `--add` names the server: `--name`, the preset's, or `local`. A name is
/// a server's, never the settings' own two, and only `--add` takes one.
#[test]
fn add_names_its_server() {
    let label = |command, args: &[&str]| target(command, args).map(|target| target.add);
    assert_eq!(
        label(USE_HOSTED, &["openai", "--add"]),
        Ok(Some(s("openai")))
    );
    assert_eq!(
        label(USE_HOSTED, &["openai", "--add", "--name", "work"]),
        Ok(Some(s("work")))
    );
    assert_eq!(
        label(USE_LOCAL, &["--model", "qwen3.5:9b", "--add"]),
        Ok(Some(s("local")))
    );
    assert_eq!(label(USE_HOSTED, &["openai"]), Ok(None));
    assert!(target(USE_HOSTED, &["openai"]).is_ok_and(|target| target.add.is_none()));
    for wrong in [
        &["openai", "--name", "work"][..],
        &["openai", "--add", "--name", "first"],
        &["openai", "--add", "--name", "other"],
        &["openai", "--add", "--name", "Work"],
        &[
            "--endpoint",
            "https://models.example/v1",
            "--model",
            "m",
            "--add",
        ],
    ] {
        assert!(target(USE_HOSTED, wrong).is_err(), "{wrong:?}");
    }
}
