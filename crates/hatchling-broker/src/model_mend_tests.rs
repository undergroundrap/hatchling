use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

/// Whether egress takes `list`, wherever its names are found.
fn taken(list: &str) -> bool {
    hatchling_egress::Allowlist::parse_with(list, |entry| {
        let ip = if entry.starts_with("localhost:") {
            [127, 0, 0, 1]
        } else {
            [1, 1, 1, 1]
        };
        Ok(vec![std::net::SocketAddr::from((ip, 1))])
    })
    .is_ok()
}

/// What an older installer wrote for a server given as `127.0.0.1`, with
/// what its owner set since.
const BY_NUMBER: &str = "# Hatchling, by hand: 127.0.0.1 is the model's\nHATCHLING_SCHEDULER_MODEL_ENDPOINT=http://127.0.0.1:11434/v1\nHATCHLING_SCHEDULER_MODEL_NAME=qwen3.5:9b\nHATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=65536\nHATCHLING_SCHEDULER_MODEL_REASONING=disabled\nHATCHLING_SCHEDULER_MODEL_API=responses\nHATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT=http://127.0.0.1:8080/v1\nHATCHLING_SCHEDULER_MODEL_OTHER_NAME=llama3.2\nHATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW=16384\nHATCHLING_EGRESS_ALLOWLIST=local-keyless:127.0.0.1:11434,local:127.0.0.1:8080,openrouter.ai:443\nHATCHLING_EGRESS_GRANTS=127.0.0.1:11434,127.0.0.1:8080,openrouter.ai:443\nHATCHLING_API_GRANTS=egress:127.0.0.1:11434,channel-send:local,egress:127.0.0.1:8080\n";

/// A service's settings, `text`, its servers in `models` beside them: the
/// directory, and the settings' path.
fn service(name: &str, text: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("hatchling-mend-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    for made in [dir.clone(), dir.join("models")] {
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = dir.join("hatchling.env");
    let servers = dir.join("models").display().to_string();
    write(
        &path,
        &format!("HATCHLING_SCHEDULER_MODEL_SERVERS={servers}\n{text}"),
        0o600,
    );
    (dir, path)
}

fn write(path: &Path, text: &str, mode: u32) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// [`mend`] on `path`, as its owner: what it answers, and what it says.
fn run(path: &Path) -> (Result<(), String>, String) {
    let mut said = Vec::new();
    let done = mend(path, hatchling_sys::euid(), &mut said);
    (done, String::from_utf8(said).unwrap())
}

/// Every file in `dir` and what it holds, by name.
fn files(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                std::fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect()
}

/// The backups among `files`, of the file `name`.
fn backups<'a>(files: &'a BTreeMap<String, String>, name: &str) -> Vec<&'a str> {
    let named = format!("{name}.before-");
    files
        .iter()
        .filter(|(file, _)| file.starts_with(&named))
        .map(|(_, held)| held.as_str())
        .collect()
}

/// The settings keep every line but the addresses, which egress and a run
/// then take; each change is said, and what was there is kept (#1422).
#[test]
fn an_address_by_number_is_written_as_localhost_and_nothing_else_changes() {
    let (dir, path) = service("settings", BY_NUMBER);
    let before = std::fs::read_to_string(&path).unwrap();
    let (done, said) = run(&path);
    assert_eq!(done, Ok(()));
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, before.replace("127.0.0.1:", "localhost:"));
    assert!(after.contains("by hand: 127.0.0.1 is"), "{after}");
    let settings = crate::doctor::parse_settings(&after);
    for key in [
        "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
        "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT",
    ] {
        let endpoint = settings.get(key).unwrap();
        assert!(
            hatchling_model::Endpoint::parse(endpoint).is_ok(),
            "{endpoint}"
        );
    }
    assert!(taken(settings.get("HATCHLING_EGRESS_ALLOWLIST").unwrap()));
    for change in [
        "HATCHLING_SCHEDULER_MODEL_ENDPOINT: http://127.0.0.1:11434/v1 is now http://localhost:11434/v1",
        "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT: http://127.0.0.1:8080/v1 is now http://localhost:8080/v1",
        "HATCHLING_EGRESS_ALLOWLIST: local-keyless:127.0.0.1:11434 is now local-keyless:localhost:11434",
        "HATCHLING_EGRESS_ALLOWLIST: local:127.0.0.1:8080 is now local:localhost:8080",
        "HATCHLING_EGRESS_GRANTS: 127.0.0.1:11434 is now localhost:11434",
        "HATCHLING_API_GRANTS: egress:127.0.0.1:8080 is now egress:localhost:8080",
    ] {
        assert!(said.contains(change), "{change} isn't in {said}");
    }
    // The vault keeps a key under its server's address: only for the server
    // that may take one.
    assert!(said.contains("secret add --for localhost:8080"), "{said}");
    assert!(!said.contains("--for localhost:11434"), "{said}");
    let kept = files(&dir);
    assert_eq!(backups(&kept, "hatchling.env"), [before.as_str()]);
    // Only the settings and what they were: nothing half written is left.
    assert_eq!(kept.len(), 2, "{kept:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run again, or on settings with nothing by number, it writes nothing at
/// all, not even a backup.
#[test]
fn with_nothing_to_mend_nothing_is_written() {
    let (dir, path) = service("twice", BY_NUMBER);
    assert_eq!(run(&path).0, Ok(()));
    let once = files(&dir);
    let (done, said) = run(&path);
    assert_eq!(done, Ok(()));
    assert!(said.contains("nothing was changed"), "{said}");
    assert_eq!(files(&dir), once);
    let _ = std::fs::remove_dir_all(&dir);
    // Lists as someone may write them, doubles and spaces, are theirs.
    for text in [
        "",
        "HATCHLING_EGRESS_ALLOWLIST= local:localhost:1 , a.example:443,a.example:443\nHATCHLING_EGRESS_GRANTS=localhost:1, localhost:1\n",
        "HATCHLING_SCHEDULER_MODEL_ENDPOINT=http://192.168.1.5:1/v1\nHATCHLING_SCHEDULER_MODEL_NAME=m\n",
        "HATCHLING_SCHEDULER_MODEL_ENDPOINT=http://localhost:1/v1\nHATCHLING_SCHEDULER_MODEL_NAME=m\nHATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT=http://localhost:1/v1\nHATCHLING_SCHEDULER_MODEL_OTHER_NAME=m\n",
    ] {
        let (dir, path) = service("nothing", text);
        let before = files(&dir);
        assert_eq!(run(&path).0, Ok(()));
        assert_eq!(files(&dir), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Egress refuses the whole list for a server listed as two kinds, so one
/// stays: the one written `localhost` already, else the narrower.
#[test]
fn a_server_is_allowed_once_as_it_was_or_the_narrower_way() {
    for (list, kept, out) in [
        (
            "local:127.0.0.1:1,local-keyless:127.0.0.1:1",
            "local-keyless:localhost:1",
            Some("local:127.0.0.1:1"),
        ),
        (
            "local-keyless:127.0.0.1:1,local:127.0.0.1:1",
            "local-keyless:localhost:1",
            Some("local:127.0.0.1:1"),
        ),
        (
            "local-keyless:127.0.0.1:1,a.example:443,local:localhost:1",
            "a.example:443,local:localhost:1",
            Some("local-keyless:127.0.0.1:1"),
        ),
        (
            "local:localhost:1,local:127.0.0.1:1",
            "local:localhost:1",
            Some("local:127.0.0.1:1"),
        ),
        (
            "local:127.0.0.1:1,local:127.0.0.1:2",
            "local:localhost:1,local:localhost:2",
            None,
        ),
        (
            "local:127.0.0.1:1,a.example:443,a.example:443",
            "local:localhost:1,a.example:443,a.example:443",
            None,
        ),
        // One no run could reach by its name either isn't the one kept.
        (
            "localhost:1,local:127.0.0.1:1",
            "local:localhost:1",
            Some("localhost:1"),
        ),
        ("127.0.0.1:1", "local:localhost:1", None),
        ("internal:127.0.0.1:1", "internal:localhost:1", None),
        (
            "public:127.0.0.1:1,b.example:443",
            "b.example:443",
            Some("public:127.0.0.1:1"),
        ),
    ] {
        let (mended, said) = allowlist(list).unwrap();
        assert_eq!(mended, kept, "{list}");
        assert!(taken(&mended), "{mended}");
        let gone = out.map(|out| format!("{out} is taken out"));
        let taken_out: Vec<&String> = said.iter().filter(|s| s.contains("taken out")).collect();
        assert_eq!(taken_out.len(), usize::from(gone.is_some()), "{said:?}");
        if let (Some(gone), Some(said)) = (gone, taken_out.first()) {
            assert!(said.starts_with(&gone), "{said}");
        }
    }
    for others in [
        "",
        "local:localhost:1",
        "local:127.0.0.11:1",
        "a.127.0.0.1:1",
    ] {
        assert_eq!(allowlist(others), None, "{others}");
    }
}

/// A grant by number is by name, once, and every other stays in its place.
#[test]
fn a_grant_is_given_once_by_name() {
    for (list, kept) in [
        ("127.0.0.1:1", "localhost:1"),
        ("127.0.0.1:1,a:443,localhost:1", "a:443,localhost:1"),
        ("127.0.0.1:1,127.0.0.1:1", "localhost:1"),
        (
            "egress:127.0.0.1:1,channel-send:local,goals:query-goals",
            "egress:localhost:1,channel-send:local,goals:query-goals",
        ),
    ] {
        let (mended, said) = grants(list).unwrap();
        assert_eq!(mended, kept, "{list}");
        assert!(!said.is_empty());
    }
    assert_eq!(grants("localhost:1,localhost:1"), None);
}

/// A second server that is the first again once both are by name, used the
/// same, is taken out, all of it. One with another model, or elsewhere,
/// stays.
#[test]
fn the_first_server_again_isnt_the_second() {
    let pair = |first: &str, second: &str, model: &str| {
        mended(&settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", first),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "m"),
            ("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW", "65536"),
            ("HATCHLING_SCHEDULER_MODEL_API", "chat-completions"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", second),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", model),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW", "65536"),
            (
                "HATCHLING_SCHEDULER_MODEL_OTHER_REASONING",
                "provider-default",
            ),
        ]))
    };
    let (name, number) = ("http://localhost:1/v1", "http://127.0.0.1:1/v1");
    for (first, second) in [
        (name, number),
        (number, name),
        (number, number),
        (number, "http://localhost:1/v1/"),
    ] {
        let mended = pair(first, second, "m");
        assert!(
            !mended
                .settings
                .keys()
                .any(|key| key.starts_with("HATCHLING_SCHEDULER_MODEL_OTHER_")),
            "{first} {second}: {:?}",
            mended.settings
        );
        assert_eq!(
            mended
                .settings
                .get("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW")
                .map(String::as_str),
            Some("65536")
        );
        assert!(mended.said.iter().any(|said| said.contains("taken out")));
    }
    for (second, model) in [(number, "n"), ("http://127.0.0.1:2/v1", "m")] {
        let mended = pair(number, second, model);
        assert_eq!(mended.changes.len(), 2, "{:?}", mended.changes);
        assert!(!mended.said.iter().any(|said| said.contains("taken out")));
    }
}

/// The first server again with another window, API or thinking stays, with
/// all it's set to: the owner may have switched to it for just that.
#[test]
fn the_first_server_used_another_way_stays() {
    for (key, first, second) in [
        ("CONTEXT_WINDOW", Some("65536"), Some("16384")),
        ("CONTEXT_WINDOW", None, Some("16384")),
        ("CONTEXT_WINDOW", Some("65536"), None),
        ("API", None, Some("responses")),
        ("REASONING", Some("disabled"), None),
    ] {
        let ours = format!("HATCHLING_SCHEDULER_MODEL_{key}");
        let others = format!("HATCHLING_SCHEDULER_MODEL_OTHER_{key}");
        let other_endpoint = "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT";
        let mut pairs = vec![
            (
                "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
                "http://localhost:1/v1",
            ),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "m"),
            (other_endpoint, "http://127.0.0.1:1/v1"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "m"),
        ];
        pairs.extend(first.map(|value| (ours.as_str(), value)));
        pairs.extend(second.map(|value| (others.as_str(), value)));
        let mut expected = settings(&pairs);
        expected.insert(
            other_endpoint.to_owned(),
            String::from("http://localhost:1/v1"),
        );
        let mended = mended(&settings(&pairs));
        assert_eq!(mended.settings, expected, "{key}: {first:?} {second:?}");
        assert!(second_taken_out(&mended.settings).is_empty());
    }
}

/// A server's file is written again with its address alone changed, as the
/// broker reads it, and what it held is kept outside the directory, where
/// every file must be a server.
#[test]
fn a_servers_file_is_mended_and_kept_beside_the_directory() {
    let (dir, path) = service("servers", "HATCHLING_EGRESS_GRANTS=localhost:1\n");
    let models = dir.join("models");
    let by_number = r#"{"version": 1, "endpoint": "http://127.0.0.1:1/v1", "model": "m", "api": "responses", "reasoning": "disabled", "context_window": 65536}"#;
    let hosted =
        r#"{"version": 1, "endpoint": "https://api.openai.com/v1", "model": "gpt-6.2-astra"}"#;
    write(&models.join("local.json"), by_number, 0o644);
    write(&models.join("openai.json"), hosted, 0o644);
    let named = models.display().to_string();
    let load = || crate::model_servers::load(Some(&named)).unwrap();
    let mut expected = load();
    expected.first_mut().unwrap().endpoint = String::from("http://localhost:1/v1");
    // Left by a run that stopped before the file was moved in.
    write(&dir.join(".hatchling-server-local.next"), "{", 0o644);
    let settings_before = std::fs::read_to_string(&path).unwrap();
    let (done, said) = run(&path);
    assert_eq!(done, Ok(()));
    assert_eq!(load(), expected);
    assert_eq!(files(&models).get("openai.json").unwrap(), hosted);
    let mode = std::fs::metadata(models.join("local.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
    let kept = files(&dir);
    assert_eq!(backups(&kept, "local.json"), [by_number]);
    // The settings had nothing to mend, so they weren't written.
    assert_eq!(kept.get("hatchling.env"), Some(&settings_before));
    assert!(backups(&kept, "hatchling.env").is_empty());
    assert_eq!(kept.len(), 2, "{kept:?}");
    let change = "local.json: http://127.0.0.1:1/v1 is now http://localhost:1/v1";
    assert!(said.contains(change), "{said}");
    assert!(run(&path).1.contains("nothing was changed"));
    assert_eq!(files(&dir), kept);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What would stop it is found before anything is written: a file that
/// isn't a server, and settings someone else could change.
#[test]
fn what_it_cant_do_leaves_everything_as_it_was() {
    let (dir, path) = service("refused", BY_NUMBER);
    write(&dir.join("models").join("local.json"), "[]", 0o644);
    let before = files(&dir);
    let why = run(&path).0.unwrap_err();
    assert!(why.contains("local.json"), "{why}");
    assert!(why.contains("nothing was changed"), "{why}");
    assert_eq!(files(&dir), before);
    std::fs::remove_file(dir.join("models").join("local.json")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
    let why = run(&path).0.unwrap_err();
    assert!(why.contains("can be changed by someone else"), "{why}");
    assert_eq!(files(&dir), before);
    // A directory anyone may write beside: a server's file isn't put there.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    write(
        &dir.join("models").join("local.json"),
        r#"{"version": 1, "endpoint": "http://127.0.0.1:1/v1", "model": "m"}"#,
        0o644,
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let why = run(&path).0.unwrap_err();
    assert!(why.contains("nothing was changed"), "{why}");
    assert_eq!(files(&dir), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stop between the settings and a server's file leaves each whole, and
/// running it again does the rest, over what the stop left half written.
#[test]
fn a_stop_part_way_is_finished_by_running_it_again() {
    let (dir, path) = service("stopped", BY_NUMBER);
    let server = dir.join("models").join("local.json");
    let by_number = r#"{"version": 1, "endpoint": "http://127.0.0.1:1/v1", "model": "m"}"#;
    write(&server, by_number, 0o644);
    write(&dir.join("hatchling.env.next"), "HATCHLING_SCHED", 0o600);
    // A directory where the file goes first: the settings are written, and
    // the server's file can't be.
    let next = dir.join(".hatchling-server-local.next");
    std::fs::create_dir(&next).unwrap();
    let (done, said) = run(&path);
    let why = done.unwrap_err();
    assert!(why.contains("Run this again"), "{why}");
    assert!(said.contains("The old settings are in"), "{said}");
    let settings = std::fs::read_to_string(&path).unwrap();
    assert!(!settings.contains("127.0.0.1:"), "{settings}");
    assert_eq!(std::fs::read_to_string(&server).unwrap(), by_number);
    std::fs::remove_dir(&next).unwrap();
    assert_eq!(run(&path).0, Ok(()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), settings);
    let mended = std::fs::read_to_string(&server).unwrap();
    assert!(mended.contains("http://localhost:1/v1"), "{mended}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The command mends the settings for the one who owns them, and says so in
/// its exit code. Anyone else is refused, and nothing is touched.
#[test]
fn only_the_settings_owner_may_mend_them() {
    let (dir, path) = service("command", BY_NUMBER);
    let before = std::fs::read_to_string(&path).unwrap();
    let held = files(&dir);
    let me = hatchling_sys::euid();
    assert_eq!(
        mend_main("hatchling-broker", &path, me, me.wrapping_add(1)),
        ExitCode::FAILURE
    );
    assert_eq!(files(&dir), held);
    assert_eq!(
        mend_main("hatchling-broker", &path, me, me),
        ExitCode::SUCCESS
    );
    let after = std::fs::read_to_string(&path).unwrap();
    assert!(
        after.contains("ENDPOINT=http://localhost:11434/v1"),
        "{after}"
    );
    assert_eq!(backups(&files(&dir), "hatchling.env"), [before.as_str()]);
    let _ = std::fs::remove_dir_all(&dir);
}
