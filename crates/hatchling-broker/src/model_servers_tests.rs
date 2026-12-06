use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::*;

/// A fresh directory of its own, the operator's alone.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hatchling-servers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// `text` written as `dir`'s `file`, writable by its owner alone.
fn put(dir: &Path, file: &str, text: &str) -> PathBuf {
    let path = dir.join(file);
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    path
}

const OPENAI: &str = r#"{"version": 1, "endpoint": "https://api.openai.com/v1", "model": "gpt-6.2-astra", "api": "responses", "reasoning": "high", "context_window": 272000}"#;
const LOCAL: &str =
    r#"{"version": 1, "endpoint": "http://localhost:11434/v1", "model": "qwen3.5:9b"}"#;

/// The field a refusal names.
fn field(result: Result<Vec<OtherModel>, Error>) -> String {
    match result {
        Err(Error::ModelServer { field, .. }) => field,
        other => format!("not a model server's refusal: {other:?}"),
    }
}

#[test]
fn none_is_set_up_when_the_setting_is_unset_or_blank() {
    assert!(load(None).unwrap().is_empty());
    assert!(load(Some("  ")).unwrap().is_empty());
    assert!(matches!(
        load(Some("relative/servers")),
        Err(Error::InvalidConfig { key, .. }) if key == SERVERS_KEY
    ));
}

/// Each file is a server, named by its file, in the order of the names,
/// with what it leaves out at its default.
#[test]
fn each_file_is_a_server_by_its_name() {
    let dir = scratch("each");
    put(&dir, "openai.json", OPENAI);
    put(&dir, "home-gpu.json", LOCAL);
    let servers = load(dir.to_str()).unwrap();
    assert_eq!(
        servers,
        [
            OtherModel {
                label: String::from("home-gpu"),
                endpoint: String::from("http://localhost:11434/v1"),
                name: String::from("qwen3.5:9b"),
                reasoning: hatchling_core::ModelReasoning::ProviderDefault,
                api: hatchling_core::ModelApi::ChatCompletions,
                context_window: None,
            },
            OtherModel {
                label: String::from("openai"),
                endpoint: String::from("https://api.openai.com/v1"),
                name: String::from("gpt-6.2-astra"),
                reasoning: hatchling_core::ModelReasoning::High,
                api: hatchling_core::ModelApi::Responses,
                context_window: Some(272_000),
            },
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A field that's wrong refuses the whole directory, naming the field.
#[test]
fn a_wrong_field_is_refused_by_name() {
    let dir = scratch("fields");
    for (text, named) in [
        (
            OPENAI.replace(r#""version": 1"#, r#""version": 2"#),
            "version",
        ),
        (
            OPENAI.replace("https://api.openai.com/v1", "ftp://api.openai.com/v1"),
            "endpoint",
        ),
        (
            OPENAI.replace("https://api.openai.com/v1", "http://api.openai.com/v1"),
            "endpoint",
        ),
        (OPENAI.replace("gpt-6.2-astra", "gpt 6"), "model"),
        (OPENAI.replace(r#""responses""#, r#""rest""#), "api"),
        (OPENAI.replace(r#""high""#, r#""hardest""#), "reasoning"),
        (OPENAI.replace("272000", "4096"), "context_window"),
        (
            OPENAI.replace(r#""version""#, r#""key": "sk-x", "version""#),
            "json",
        ),
        (String::from("not json"), "json"),
        (OPENAI.replace(r#", "model": "gpt-6.2-astra""#, ""), "json"),
    ] {
        put(&dir, "openai.json", &text);
        assert_eq!(field(load(dir.to_str())), named, "{text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file goes by its name, so a name must be one a server can have, and
/// not the service settings' two.
#[test]
fn a_file_is_a_named_json_file_and_nothing_else() {
    for (file, named) in [
        ("Open-AI.json", "name"),
        ("open_ai.json", "name"),
        ("-openai.json", "name"),
        ("openai-.json", "name"),
        ("1openai.json", "name"),
        ("other.json", "name"),
        ("first.json", "name"),
        ("openai.json.bak", "file"),
        ("openai", "file"),
    ] {
        let dir = scratch("names");
        put(&dir, file, OPENAI);
        assert_eq!(field(load(dir.to_str())), named, "{file}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    let long = "a".repeat(MAX_NAME_BYTES);
    assert!(check_name(&long).is_ok());
    assert!(check_name(&(long + "a")).is_err());
    // A link, or a directory, by a server's name, isn't one.
    let dir = scratch("kinds");
    let target = put(&scratch("target"), "openai.json", OPENAI);
    std::os::unix::fs::symlink(&target, dir.join("openai.json")).unwrap();
    assert_eq!(field(load(dir.to_str())), "file");
    std::fs::remove_file(dir.join("openai.json")).unwrap();
    std::fs::create_dir(dir.join("openai.json")).unwrap();
    assert_eq!(field(load(dir.to_str())), "file");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(target.parent().unwrap());
}

/// The threat is a server set up by someone other than the operator: the
/// directory and each file are refused when anyone else may write them.
#[test]
fn only_the_operator_may_set_up_a_server() {
    let dir = scratch("owner");
    let file = put(&dir, "openai.json", OPENAI);
    assert_eq!(load(dir.to_str()).unwrap().len(), 1);
    for mode in [0o664, 0o646] {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(field(load(dir.to_str())), "owner", "file {mode:o}");
    }
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    for mode in [0o775, 0o757] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(field(load(dir.to_str())), "owner", "directory {mode:o}");
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(load(dir.to_str()).unwrap().len(), 1);
    // A file is no directory.
    assert_eq!(field(load(file.to_str())), "directory");
    assert_eq!(field(load(dir.join("missing").to_str())), "directory");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_directory_and_each_file_are_bounded() {
    let dir = scratch("bounds");
    for n in 0..MAX_SERVERS {
        put(&dir, &format!("s{n}.json"), LOCAL);
    }
    assert_eq!(load(dir.to_str()).unwrap().len(), MAX_SERVERS);
    put(&dir, "one-more.json", LOCAL);
    assert_eq!(field(load(dir.to_str())), "directory");
    let _ = std::fs::remove_dir_all(&dir);
    let dir = scratch("big");
    let padded = LOCAL.replace(
        r#""version""#,
        &format!(
            "{}\"version\"",
            " ".repeat(usize::try_from(MAX_FILE_BYTES).unwrap())
        ),
    );
    put(&dir, "local.json", &padded);
    assert_eq!(field(load(dir.to_str())), "file");
    // 16 KiB is read, and a byte more isn't.
    let sized = |size: usize| {
        let pad = size - LOCAL.len();
        LOCAL.replace(r#""version""#, &(" ".repeat(pad) + r#""version""#))
    };
    put(&dir, "local.json", &sized(16 * 1024));
    assert_eq!(load(dir.to_str()).unwrap().len(), 1);
    put(&dir, "local.json", &sized(16 * 1024 + 1));
    assert_eq!(field(load(dir.to_str())), "file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A window as small as the agent's loop needs is taken; one token less
/// isn't.
#[test]
fn a_window_may_be_as_small_as_the_loop_needs() {
    let dir = scratch("window");
    let least = crate::config::MIN_CONTEXT_WINDOW;
    put(
        &dir,
        "openai.json",
        &OPENAI.replace("272000", &least.to_string()),
    );
    assert_eq!(
        load(dir.to_str())
            .unwrap()
            .first()
            .and_then(|server| server.context_window),
        Some(least)
    );
    put(
        &dir,
        "openai.json",
        &OPENAI.replace("272000", &(least - 1).to_string()),
    );
    assert_eq!(field(load(dir.to_str())), "context_window");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A refusal says whose the files may be.
#[test]
fn a_refusal_says_whose_the_files_may_be() {
    assert_eq!(owners(0), "root's");
    assert_eq!(owners(1000), "root's or uid 1000's");
}

/// Another user's file or directory is refused, whatever its mode; root's
/// and the process's own are taken when no one else may write them.
#[test]
fn only_root_or_the_process_owns_a_server() {
    // The process runs as 1000; each case is said in words.
    for (case, uid, mode, trust) in [
        ("root's, written by root alone", 0, 0o644, true),
        ("the process's own, private", 1000, 0o600, true),
        ("another user's", 1001, 0o644, false),
        ("another user's, private", 1001, 0o600, false),
        ("root's, group-writable", 0, 0o664, false),
        ("the process's own, world-writable", 1000, 0o646, false),
    ] {
        assert_eq!(trusted(uid, mode, 1000), trust, "{case}");
    }
    assert!(
        !trusted(1000, 0o644, 0),
        "a user's, when the process is root's"
    );
}

/// A link at the directory's name isn't the directory, with a trailing
/// slash or without.
#[test]
fn a_link_to_a_directory_is_refused() {
    let real = scratch("real-dir");
    put(&real, "openai.json", OPENAI);
    let link = std::env::temp_dir().join(format!("hatchling-servers-link-{}", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let named = link.to_str().unwrap();
    assert_eq!(field(load(Some(named))), "directory");
    assert_eq!(field(load(Some(&(named.to_owned() + "/")))), "directory");
    // The directory itself, with a trailing slash, is read.
    let real_named = real.to_str().unwrap();
    assert_eq!(load(Some(&(real_named.to_owned() + "/"))).unwrap().len(), 1);
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir_all(&real);
}

/// A refusal says where a file is wrong, never what it held: a key put in
/// the wrong field isn't written to the log.
#[test]
fn a_refusal_never_repeats_what_the_file_held() {
    let dir = scratch("echo");
    for text in [
        OPENAI.replace("272000", r#""sk-secret-value""#),
        OPENAI.replace(r#""version""#, r#""sk-secret-value": 1, "version""#),
        String::from(r#"{"sk-secret-value"#),
    ] {
        put(&dir, "openai.json", &text);
        let reason = load(dir.to_str()).unwrap_err().to_string();
        assert!(!reason.contains("sk-secret"), "{reason}");
        assert!(reason.contains("line 1"), "{reason}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
