//! The vault keeper as the broker starts it (WO-017, step 4): the real
//! binary as `vault-keeper`, on a socket pair, with an operator's
//! environment.

use std::io;
use std::os::fd::{AsFd as _, AsRawFd as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_vault::{SealedVault, Store, StoreKeys};

/// A scratch directory of this test's own.
fn scratch(name: &str) -> io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("hatchling-keeper-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sock"))?;
    Ok(dir)
}

/// The environment of a broker with one egress grant and artifacts on.
fn environment(scratch: &Path) -> Vec<(&'static str, String)> {
    let path = |name: &str| scratch.join(name).to_string_lossy().into_owned();
    vec![
        ("TMPDIR", path("tmp")),
        ("HATCHLING_BROKER_SOCKET", path("sock/broker.sock")),
        (
            "HATCHLING_AGENT_UID",
            rustix::process::getuid().as_raw().to_string(),
        ),
        ("HATCHLING_LOG_LEVEL", String::from("error")),
        ("HATCHLING_VAULT_DIR", path("vault")),
        ("HATCHLING_EGRESS_GRANTS", String::from("localhost:18089")),
        ("HATCHLING_ARTIFACT_DIR", path("artifacts")),
    ]
}

/// The keeper, started as the broker starts it, the broker's end, and the
/// egress authority's.
fn start(scratch: &Path) -> io::Result<(Child, UnixStream, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    let (authoritys, keepers) = UnixStream::pair()?;
    for end in [theirs.as_fd(), keepers.as_fd()] {
        hatchling_sys::keep_across_exec(end).map_err(io::Error::other)?;
    }
    let child = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .arg("vault-keeper")
        .envs(environment(scratch))
        .env("HATCHLING_KEEPER_FD", theirs.as_raw_fd().to_string())
        .env(
            "HATCHLING_KEEPER_AUTHORITY_FD",
            keepers.as_raw_fd().to_string(),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    drop(theirs);
    drop(keepers);
    for end in [&ours, &authoritys] {
        end.set_read_timeout(Some(Duration::from_secs(20)))?;
    }
    Ok((child, ours, authoritys))
}

/// Waits for the keeper to leave, at most 10 seconds.
fn exits(mut child: Child) -> io::Result<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(io::Error::other("the keeper didn't leave"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A connection to the keeper, handed to it on `control`: each request
/// has its own.
fn connected(control: &UnixStream) -> io::Result<UnixStream> {
    let (ours, theirs) = UnixStream::pair()?;
    ours.set_read_timeout(Some(Duration::from_secs(20)))?;
    hatchling_sys::net::send_fd(control.as_fd(), theirs.as_fd()).map_err(io::Error::other)?;
    Ok(ours)
}

/// Sends `request`, and reads the reply.
fn ask(stream: &UnixStream, request: &str) -> io::Result<String> {
    write_frame(stream, request.as_bytes()).map_err(io::Error::other)?;
    let reply = read_frame(stream).map_err(io::Error::other)?;
    String::from_utf8(reply).map_err(io::Error::other)
}

/// Seals `secrets` in the vault under `dir` the way an operator does,
/// with `migrate-vault`, which also makes the vault's key.
fn sealed_vault(dir: &Path, secrets: &[(&str, &str)]) -> io::Result<PathBuf> {
    let vault = dir.join("vault");
    std::fs::create_dir(&vault)?;
    std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o700))?;
    for (name, value) in secrets {
        std::fs::write(vault.join(name), value)?;
    }
    let migrated = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .arg("migrate-vault")
        .envs(environment(dir))
        .env_remove("HATCHLING_AGENT_BIN")
        .output()?;
    if !migrated.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&migrated.stderr).into_owned(),
        ));
    }
    Ok(vault)
}

/// The keeper hands the broker every store's key but the secrets', from
/// the keys the broker read of its stores; reads a configured credential
/// to the egress authority and refuses it to the broker, refuses any
/// other, records each, keeps its memory closed, and leaves when the
/// broker does.
#[test]
fn the_keeper_keeps_the_secrets_and_releases_only_what_is_configured() {
    let dir = scratch("serve").unwrap();
    let vault = sealed_vault(
        &dir,
        &[
            ("egress-localhost-18089", "credential"),
            ("unlisted", "kept"),
        ],
    )
    .unwrap();
    let artifacts = dir.join("artifacts");
    let (child, stream, authoritys) = start(&dir).unwrap();
    let first = read_frame(&stream).unwrap();
    let (kind, asking) = first.split_first().unwrap();
    assert_eq!(*kind, 2, "{}", String::from_utf8_lossy(asking));
    let asked = hatchling_vault::handoff::asked(asking).unwrap();
    assert_eq!(asked, [(Store::ARTIFACTS, artifacts)]);
    let kept: Vec<_> = asked
        .iter()
        .map(|(store, root)| hatchling_vault::wrapped_store_key(root, *store).unwrap())
        .collect();
    write_frame(
        &stream,
        &hatchling_vault::handoff::kept_bytes(&kept).unwrap(),
    )
    .unwrap();
    let answer = read_frame(&stream).unwrap();
    let (kind, handed) = answer.split_first().unwrap();
    assert_eq!(*kind, 0, "{}", String::from_utf8_lossy(handed));
    let keys = StoreKeys::from_bytes(handed).unwrap();
    assert_eq!(
        keys.stores().map(|(store, _)| store).collect::<Vec<_>>(),
        [Store::ARTIFACTS]
    );
    assert!(
        SealedVault::open(&vault, &keys).is_err(),
        "the broker can open the secrets"
    );
    // Its memory is closed to processes of the same user.
    if rustix::process::getuid().as_raw() != 0 {
        let mem = std::fs::metadata(format!("/proc/{}/mem", child.id())).unwrap();
        assert_eq!(mem.uid(), 0, "the keeper is dumpable");
    }
    // A configured credential, read for its purpose by the authority.
    let credential = r#"{"request":"read","purpose":"egress","names":["egress-localhost-18089"]}"#;
    let asking = connected(&authoritys).unwrap();
    let reply = ask(&asking, credential).unwrap();
    assert_eq!(reply, r#"{"reply":"read","found":[true]}"#);
    assert_eq!(read_frame(&asking).unwrap(), b"credential");
    // The broker asking for it is refused, and so is anything else.
    let reply = ask(&connected(&stream).unwrap(), credential).unwrap();
    assert!(reply.starts_with(r#"{"reply":"refused""#), "{reply}");
    for refused in [
        r#"{"request":"read","purpose":"egress","names":["unlisted"]}"#,
        r#"{"request":"read","purpose":"anything","names":["unlisted"]}"#,
    ] {
        let reply = ask(&connected(&authoritys).unwrap(), refused).unwrap();
        assert!(reply.starts_with(r#"{"reply":"refused""#), "{reply}");
        assert!(!reply.contains("kept"), "{reply}");
    }
    let log = std::fs::read_to_string(vault.join(".access.log")).unwrap();
    let lines =
        |name: &str| -> Vec<&str> { log.lines().filter(|line| line.contains(name)).collect() };
    let released = lines("egress-localhost-18089");
    assert_eq!(released.len(), 2, "{log}");
    assert!(
        released
            .first()
            .is_some_and(|line| line.contains("authority") && line.contains("allowed")),
        "{log}"
    );
    assert!(
        released
            .get(1)
            .is_some_and(|line| line.contains("broker") && line.contains("denied")),
        "{log}"
    );
    let refused = lines("unlisted");
    assert_eq!(refused.len(), 2, "{log}");
    assert!(refused.iter().all(|line| line.contains("denied")), "{log}");
    drop(stream);
    assert!(exits(child).unwrap().success());
    drop(authoritys);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A keeper stuck on an answer, as on an access log somebody else holds,
/// still ends soon after the broker has gone: the service starts nothing
/// again while it runs (#1242).
#[test]
fn a_keeper_stuck_on_an_answer_still_ends_after_the_broker() {
    let dir = scratch("stuck").unwrap();
    let vault = sealed_vault(&dir, &[("unlisted", "kept")]).unwrap();
    let (child, stream, _authoritys) = start(&dir).unwrap();
    let first = read_frame(&stream).unwrap();
    let (_, asking) = first.split_first().unwrap();
    let kept: Vec<_> = hatchling_vault::handoff::asked(asking)
        .unwrap()
        .iter()
        .map(|(store, root)| hatchling_vault::wrapped_store_key(root, *store).unwrap())
        .collect();
    let kept = hatchling_vault::handoff::kept_bytes(&kept).unwrap();
    write_frame(&stream, &kept).unwrap();
    assert_eq!(read_frame(&stream).unwrap().first(), Some(&0));
    // Refused, and recorded: the log is there to hold.
    let denied = r#"{"request":"read","purpose":"egress","names":["unlisted"]}"#;
    let reply = ask(&connected(&stream).unwrap(), denied).unwrap();
    assert!(reply.starts_with(r#"{"reply":"refused""#), "{reply}");
    let log = std::fs::File::open(vault.join(".access.log")).unwrap();
    hatchling_sys::flock_exclusive(&log).unwrap();
    let stuck = connected(&stream).unwrap();
    stuck
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    assert!(ask(&stuck, denied).is_err(), "it wasn't stuck");
    let gone = Instant::now();
    drop(stream);
    assert!(exits(child).unwrap().success());
    assert!(gone.elapsed() > Duration::from_secs(3), "it waits a while");
    drop(log);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One keeper start, answered as the broker answers it: each store's key
/// as the store keeps it. With `close`, each store there is closed to
/// everyone from when the broker has read its key until the keeper
/// answers: a keeper that opened one would stop on its mode.
fn keys_from(dir: &Path, close: bool) -> io::Result<StoreKeys> {
    let vault = |error: hatchling_vault::Error| io::Error::other(error.to_string());
    let (child, stream, _authoritys) = start(dir)?;
    let asking = read_frame(&stream).map_err(io::Error::other)?;
    let Some((&2, asking)) = asking.split_first() else {
        return Err(io::Error::other(format!("not an asking: {asking:?}")));
    };
    let asked = hatchling_vault::handoff::asked(asking).map_err(vault)?;
    let kept = asked
        .iter()
        .map(|(store, root)| hatchling_vault::wrapped_store_key(root, *store))
        .collect::<Result<Vec<_>, _>>()
        .map_err(vault)?;
    let closed: Vec<&PathBuf> = asked
        .iter()
        .map(|(_, root)| root)
        .filter(|root| close && root.exists())
        .collect();
    if close && closed.is_empty() {
        return Err(io::Error::other("no store was there to close"));
    }
    let mode = |mode: u32| {
        closed.iter().try_for_each(|root| {
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode))
        })
    };
    mode(0o000)?;
    let answered = hatchling_vault::handoff::kept_bytes(&kept)
        .map_err(vault)
        .and_then(|kept| write_frame(&stream, &kept).map_err(io::Error::other))
        .and_then(|()| read_frame(&stream).map_err(io::Error::other));
    mode(0o700)?;
    let answer = answered?;
    let Some((&0, handed)) = answer.split_first() else {
        return Err(io::Error::other(
            String::from_utf8_lossy(&answer).into_owned(),
        ));
    };
    let keys = StoreKeys::from_bytes(handed).map_err(vault)?;
    drop(stream);
    if !exits(child)?.success() {
        return Err(io::Error::other("the keeper failed"));
    }
    Ok(keys)
}

/// A store's key, as the store keeps it, is unwrapped by the keeper
/// without its opening the store: closed to everyone once the broker has
/// read the key, the store still gets its key, and it opens the store.
#[test]
fn the_keeper_unwraps_a_kept_key_without_opening_its_store() {
    let dir = scratch("kept").unwrap();
    sealed_vault(&dir, &[]).unwrap();
    let artifacts = dir.join("artifacts");
    let name: hatchling_vault::SecretName = "kept".parse().unwrap();
    // A first start gives the store a key, which the broker keeps.
    let keys = keys_from(&dir, false).unwrap();
    SealedVault::open_in(&artifacts, &keys, Store::ARTIFACTS)
        .unwrap()
        .store(&name, &hatchling_vault::Secret::new(b"a".to_vec()).unwrap())
        .unwrap();
    let keys = keys_from(&dir, true).unwrap();
    assert_eq!(
        SealedVault::open_in(&artifacts, &keys, Store::ARTIFACTS)
            .unwrap()
            .fetch(&name)
            .unwrap()
            .as_bytes(),
        b"a"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Started by anything but the broker, the keeper doesn't run.
#[test]
fn the_keeper_runs_only_as_the_broker_starts_it() {
    let dir = scratch("alone").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .arg("vault-keeper")
        .envs(environment(&dir))
        .env_remove("HATCHLING_KEEPER_FD")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("only the broker starts it"), "{stderr}");
}

/// The broker's end of the keeper: a read for a purpose the
/// configuration gives it comes back as the secret, and any other is
/// refused. A cell's vault op, on the cell's own channel the spawner hands
/// over, is answered under the grants both the configuration and the
/// cell's session hold: a run's session, holding fewer than the agent, is
/// refused the rest. What a cell stores is held, and gates scan for it.
#[test]
fn the_brokers_end_reads_through_the_keeper() {
    use hatchling_broker::keeper::Keeper;
    use hatchling_core::{SecretB64, SessionRequest, SessionResponse, VaultOp, VaultResult};
    let dir = scratch("client").unwrap();
    sealed_vault(
        &dir,
        &[("egress-localhost-18089", "credential"), ("token", "t")],
    )
    .unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    program
        .envs(environment(&dir))
        .env("HATCHLING_VAULT_GRANTS", "store:token")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let (keeper, keys, authoritys, spawners) = Keeper::start_with(program).unwrap();
    assert!(keys.stores().all(|(store, _)| store != Store::SECRETS));
    let name = |text: &str| -> hatchling_core::SecretName { text.parse().unwrap() };
    let authority = Keeper::over(authoritys).unwrap();
    let mixed = authority
        .read("egress", &[name("egress-localhost-18089"), name("token")])
        .map(|read| read.len());
    assert!(
        matches!(mixed, Err(hatchling_broker::Error::Keeper { .. })),
        "egress read a vault grant's secret: {mixed:?}"
    );
    assert!(
        keeper
            .read("egress", &[name("egress-localhost-18089")])
            .is_err(),
        "the broker read an egress credential"
    );
    let mut read = authority
        .read("egress", &[name("egress-localhost-18089")])
        .unwrap()
        .into_iter();
    assert_eq!(read.next().flatten().unwrap().as_bytes(), b"credential");
    assert!(read.next().is_none());
    // A cell's vault channel, handed over as the spawner hands it, named
    // with the grants its session holds.
    let ask = |grants: &[&str], secret: &str| {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let named = serde_json::json!({ "cell": "cell-keeper", "uid": 1000, "grants": grants });
        write_frame(&spawners, named.to_string().as_bytes()).unwrap();
        hatchling_sys::net::send_fd(spawners.as_fd(), theirs.as_fd()).unwrap();
        drop(theirs);
        let store = SessionRequest::Vault(VaultOp::Store {
            name: secret.to_owned(),
            secret_b64: SecretB64::encode(b"st0red"),
        });
        write_frame(&ours, &serde_json::to_vec(&store).unwrap()).unwrap();
        let reply = read_frame(&ours).unwrap();
        let Ok(SessionResponse::Vault(result)) = serde_json::from_slice(&reply) else {
            unreachable!("not a vault reply");
        };
        result
    };
    assert_eq!(ask(&["store:token"], "token"), VaultResult::Stored);
    // A run whose schedule granted no secret, or another one, is refused
    // the agent's.
    for held in [&[][..], &["store:other"][..]] {
        assert_eq!(
            ask(held, "token"),
            VaultResult::Denied,
            "a run stored a secret its session wasn't granted"
        );
    }
    // A session's grant the configuration doesn't make is no grant.
    assert_eq!(
        ask(&["store:egress-localhost-18089"], "egress-localhost-18089"),
        VaultResult::Denied
    );
    let mut read = authority
        .read("egress", &[name("egress-localhost-18089")])
        .unwrap()
        .into_iter();
    assert_eq!(read.next().flatten().unwrap().as_bytes(), b"credential");
    drop(keeper);
    // The cell's store was recorded: a new keeper's gates scan for it.
    let mut program = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    program
        .envs(environment(&dir))
        .env("HATCHLING_VAULT_GRANTS", "store:token")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let (keeper, _, _, _) = Keeper::start_with(program).unwrap();
    let scanned: Vec<Vec<u8>> = keeper
        .scan("output-gate")
        .unwrap()
        .iter()
        .map(|secret| secret.as_bytes().to_vec())
        .collect();
    assert!(
        scanned.contains(&b"st0red".to_vec()),
        "{} values",
        scanned.len()
    );
    assert!(
        !scanned.contains(&b"credential".to_vec()),
        "a scan handed the broker an egress credential"
    );
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A gate scans for a held secret only once a cell has had it.
#[test]
fn a_gate_scans_only_for_what_a_cell_has_had() {
    use hatchling_broker::keeper::Keeper;
    let dir = scratch("scan").unwrap();
    sealed_vault(&dir, &[("token", "never-given")]).unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    program
        .envs(environment(&dir))
        .env("HATCHLING_VAULT_GRANTS", "store:token")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let (keeper, _, _, _) = Keeper::start_with(program).unwrap();
    assert!(keeper.scan("output-gate").unwrap().is_empty());
    assert!(keeper.scan("egress").is_err());
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cell's vault channel is its own (WO-031): the real keeper answers a
/// cell's store and removal on the channel the spawner handed it, under
/// the grants it was named with, and another cell's channel, named with
/// none, is denied the same ops, before the store and after it. An op
/// names no cell: a channel can't speak for another. No channel reads a
/// secret, not even the one that stored it.
#[test]
fn a_cells_vault_channel_is_answered_under_its_own_grants_alone() {
    use hatchling_broker::keeper::Keeper;
    use hatchling_core::SecretB64;
    use hatchling_core::messages::{SessionRequest, SessionResponse, VaultOp, VaultResult};
    let dir = scratch("cell-channels").unwrap();
    sealed_vault(&dir, &[("token", "t0ken-value")]).unwrap();
    let (keeper, _, _, spawner) = Keeper::start_with(program(
        &dir,
        &[("HATCHLING_VAULT_GRANTS", "store:kept,remove:kept")],
    ))
    .unwrap();
    let hand = |cell: &str, grants: &[&str]| {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let named = serde_json::json!({ "cell": cell, "uid": 7, "grants": grants });
        write_frame(&spawner, named.to_string().as_bytes()).unwrap();
        hatchling_sys::net::send_fd(spawner.as_fd(), theirs.as_fd()).unwrap();
        ours
    };
    let ask = |channel: &UnixStream, op: VaultOp| {
        let request = serde_json::to_vec(&SessionRequest::Vault(op)).unwrap();
        write_frame(channel, &request).unwrap();
        let SessionResponse::Vault(result) =
            serde_json::from_slice(&read_frame(channel).unwrap()).unwrap()
        else {
            unreachable!("not a vault answer");
        };
        result
    };
    let fetch = |name: &str| VaultOp::Fetch {
        name: name.to_owned(),
    };
    let store = || VaultOp::Store {
        name: String::from("kept"),
        secret_b64: SecretB64::encode(b"st0red-value"),
    };
    let remove = || VaultOp::Remove {
        name: String::from("kept"),
    };
    let granted = hand("run-a", &["store:kept", "remove:kept"]);
    let other = hand("run-b", &[]);
    assert!(
        matches!(ask(&other, store()), VaultResult::Denied),
        "another cell's store"
    );
    assert!(matches!(ask(&granted, store()), VaultResult::Stored));
    for op in [store(), remove()] {
        assert!(
            matches!(ask(&other, op), VaultResult::Denied),
            "another cell's op, after the store"
        );
    }
    for name in ["kept", "token"] {
        for channel in [&granted, &other] {
            assert!(
                matches!(ask(channel, fetch(name)), VaultResult::Denied),
                "a cell's fetch of {name}"
            );
        }
    }
    assert!(
        matches!(ask(&granted, remove()), VaultResult::Removed),
        "the denied ops took what it stored"
    );
    let log = std::fs::read_to_string(dir.join("vault/.access.log")).unwrap();
    assert!(log.contains("run-a") && log.contains("run-b"), "{log}");
    drop(keeper);
}

/// A store that doesn't go ahead releases nothing and still leaves a line.
/// A cell holding `store:kept` and sending bad base64, or a value past the
/// bound, or asking while the vault can't be opened, stored nothing: it
/// mustn't put the name on the keeper's record, or the old value, which no
/// cell had, would be handed to the broker in every gate's scan. The real
/// keeper, on a cell's channel as the spawner hands it.
#[test]
fn a_store_that_fails_releases_nothing_and_leaves_a_line() {
    use hatchling_broker::keeper::Keeper;
    use hatchling_broker::vault_access::{Caller, Outcome, read_log};
    use hatchling_core::SecretB64;
    use hatchling_core::framing::read_frame_or_eof;
    use hatchling_core::messages::{SessionRequest, SessionResponse, VaultOp, VaultResult};
    let dir = scratch("failed-stores").unwrap();
    let vault = sealed_vault(&dir, &[("kept", "the-old-value")]).unwrap();
    let (keeper, _, _, spawner) =
        Keeper::start_with(program(&dir, &[("HATCHLING_VAULT_GRANTS", "store:kept")])).unwrap();
    let hand = |cell: &str| {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let named = serde_json::json!({ "cell": cell, "uid": 7, "grants": ["store:kept"] });
        write_frame(&spawner, named.to_string().as_bytes()).unwrap();
        hatchling_sys::net::send_fd(spawner.as_fd(), theirs.as_fd()).unwrap();
        ours
    };
    let ask = |channel: &UnixStream, op: VaultOp| {
        let request = serde_json::to_vec(&SessionRequest::Vault(op)).unwrap();
        write_frame(channel, &request).unwrap();
        let SessionResponse::Vault(result) =
            serde_json::from_slice(&read_frame(channel).unwrap()).unwrap()
        else {
            unreachable!("not a vault answer");
        };
        result
    };
    // That the last line is this cell's store of `kept`, gone as `outcome`.
    let lined = |cell: &str, outcome: Outcome| {
        let (accesses, _) = read_log(&vault).unwrap();
        let last = accesses.last().unwrap();
        assert_eq!(
            last.caller,
            Caller::Session {
                uid: 7,
                cell: cell.to_owned()
            }
        );
        assert_eq!(
            (last.action.as_str(), last.names.as_slice()),
            ("store", [String::from("kept")].as_slice())
        );
        assert_eq!(last.outcome, outcome, "how {cell}'s store went");
    };
    let scanned = || {
        keeper
            .scan("output-gate")
            .unwrap()
            .iter()
            .map(|secret| secret.as_bytes().to_vec())
            .collect::<Vec<_>>()
    };
    let nothing_released = |after: &str| {
        assert!(scanned().is_empty(), "{after} put a value in the scan");
        assert!(
            !vault.join("keeper-released").exists(),
            "{after} put the name on the record"
        );
    };

    let malformed = hand("run-malformed");
    let bad = br#"{"kind":"vault","op":"store","name":"kept","secret_b64":"not base64!"}"#;
    write_frame(&malformed, bad).unwrap();
    assert!(
        matches!(read_frame_or_eof(&malformed), Ok(None)),
        "a malformed store ends its channel"
    );
    lined("run-malformed", Outcome::Failed);
    nothing_released("bad base64");

    let large = hand("run-large");
    let value = vec![b'x'; hatchling_vault::MAX_SECRET_BYTES + 1];
    let too_long = VaultOp::Store {
        name: String::from("kept"),
        secret_b64: SecretB64::encode(&value),
    };
    assert!(matches!(ask(&large, too_long), VaultResult::VaultError));
    lined("run-large", Outcome::Failed);
    nothing_released("a value past the bound");

    // A vault open to others doesn't open, and the log beside it still takes
    // the line.
    let shut = hand("run-shut");
    let store = || VaultOp::Store {
        name: String::from("kept"),
        secret_b64: SecretB64::encode(b"st0red-value"),
    };
    std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(ask(&shut, store()), VaultResult::VaultError));
    std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o700)).unwrap();
    lined("run-shut", Outcome::Failed);
    nothing_released("a vault that can't be opened");

    // A store that goes ahead does release: what's above isn't luck.
    assert!(matches!(ask(&shut, store()), VaultResult::Stored));
    lined("run-shut", Outcome::Allowed);
    assert_eq!(scanned(), [b"st0red-value".to_vec()]);
    assert!(vault.join("keeper-released").exists());
    drop(keeper);
}

/// The sign-ins are the keeper's (WO-031): the real keeper hands the
/// broker the profiles' key and not theirs, and keeps one the broker asks
/// it to. It fills it into a profile's browser on the channel the spawner
/// handed it, named with the profile, recorded in the vault's log first;
/// the broker is told the fill's nonce, and no secret.
#[test]
fn the_keeper_holds_the_sign_ins_and_hands_the_broker_no_key_to_them() {
    use hatchling_broker::browser_credentials::{SignIn, SignInAnswer, SignInRequest};
    use hatchling_broker::keeper::Keeper;
    use hatchling_core::ui::Concealed;
    let dir = scratch("sign-ins").unwrap();
    sealed_vault(&dir, &[]).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let (profiles, sign_ins) = (path("profiles"), path("sign-ins"));
    let (keeper, keys, _, spawner) = Keeper::start_with(program(
        &dir,
        &[
            ("HATCHLING_BROWSER_PROFILES_DIR", profiles.as_str()),
            ("HATCHLING_BROWSER_CREDENTIALS_DIR", sign_ins.as_str()),
        ],
    ))
    .unwrap();
    let stores: Vec<Store> = keys.stores().map(|(store, _)| store).collect();
    assert!(stores.contains(&Store::PROFILES), "{stores:?}");
    assert!(
        !stores.contains(&Store::CREDENTIALS) && !stores.contains(&Store::SECRETS),
        "the broker was handed a key of the keeper's: {stores:?}"
    );
    assert!(SealedVault::open_in(Path::new(&sign_ins), &keys, Store::CREDENTIALS).is_err());
    let secret = SignIn {
        username: Concealed::new(String::from("zoe-user")),
        password: Concealed::new(String::from("hunter2-secret")),
    };
    let keep = SignInRequest::Keep {
        profile_id: String::from("profile-1"),
        origin: String::from("https://a.example"),
        label: String::from("Work"),
        sign_in: secret,
        now: 1,
    };
    let Ok(SignInAnswer::Kept { sign_in: kept }) = keeper.sign_ins(keep) else {
        unreachable!("the sign-in wasn't kept");
    };
    let fill = || keeper.fill(&kept.id, "browser-1", "https://a.example");
    assert!(fill().is_err(), "no browser's channel yet");
    // The spawner hands it the browser's channel, named with its profile.
    let (browser, theirs) = UnixStream::pair().unwrap();
    browser
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let named = serde_json::json!({
        "cell": "browser-1", "uid": 7, "grants": [], "profile": "profile-1",
    });
    write_frame(&spawner, named.to_string().as_bytes()).unwrap();
    hatchling_sys::net::send_fd(spawner.as_fd(), theirs.as_fd()).unwrap();
    drop(theirs);
    // Held once the keeper has read it.
    let deadline = Instant::now() + Duration::from_secs(10);
    let nonce = loop {
        match fill() {
            Ok(nonce) => break nonce,
            Err(error) => {
                assert!(Instant::now() < deadline, "never filled: {error}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    let sent: serde_json::Value = serde_json::from_slice(&read_frame(&browser).unwrap()).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "nonce": nonce, "origin": "https://a.example" })
    );
    assert_eq!(read_frame(&browser).unwrap(), b"zoe-user");
    assert_eq!(read_frame(&browser).unwrap(), b"hunter2-secret");
    assert!(
        keeper
            .fill(&kept.id, "browser-1", "https://b.example")
            .is_err(),
        "another site's"
    );
    let log = std::fs::read_to_string(dir.join("vault/.access.log")).unwrap();
    assert!(
        log.contains("browser-fill") && log.contains("\"fill\"") && log.contains(&kept.id),
        "{log}"
    );
    assert!(!log.contains("hunter2"), "the log holds a secret");
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The broker's start, as it starts the keeper (and the egress authority
/// with its `search`), with `env` beside the usual.
fn program(dir: &Path, env: &[(&str, &str)]) -> Command {
    let mut program = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    program
        .envs(environment(dir))
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    program
}

/// The egress authority's channel (WO-017, step 2): the keeper releases
/// search's key and the egress credentials on it, never on the broker's,
/// and nothing of the broker's on it.
#[test]
fn the_authoritys_reads_are_released_on_its_channel_alone() {
    use hatchling_broker::keeper::Keeper;
    let dir = scratch("authority-channel").unwrap();
    sealed_vault(
        &dir,
        &[
            ("search-brave", "k-brave"),
            ("egress-localhost-18089", "credential"),
        ],
    )
    .unwrap();
    let (keeper, _, authoritys, _) =
        Keeper::start_with(program(&dir, &[("HATCHLING_SEARCH", "brave")])).unwrap();
    let name = |text: &str| -> hatchling_core::SecretName { text.parse().unwrap() };
    let refused = format!("{:?}", keeper.read("search", &[name("search-brave")]));
    assert!(
        refused.contains("no such read"),
        "the broker read search's key"
    );
    let authority = Keeper::over(authoritys).unwrap();
    let read = authority.read("search", &[name("search-brave")]).unwrap();
    let key = read.first().and_then(Option::as_ref).unwrap();
    assert_eq!(key.as_bytes(), b"k-brave");
    let read = authority
        .read("egress", &[name("egress-localhost-18089")])
        .unwrap();
    let credential = read.first().and_then(Option::as_ref).unwrap();
    assert_eq!(credential.as_bytes(), b"credential");
    assert!(
        keeper
            .read("egress", &[name("egress-localhost-18089")])
            .is_err(),
        "the broker read an egress credential"
    );
    assert!(authority.scan("output-gate").is_err());
    // The broker's channel goes on after the authority's.
    drop(authority);
    assert!(keeper.scan("output-gate").is_ok());
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The egress authority, started as the broker starts it: it searches
/// only while search is on, and with the key it reads from the keeper.
#[test]
fn the_egress_authority_searches_with_what_the_keeper_gives_it() {
    use hatchling_broker::egress_authority::Authority;
    use hatchling_broker::keeper::Keeper;
    let dir = scratch("authority").unwrap();
    sealed_vault(&dir, &[]).unwrap();
    let searching = [("HATCHLING_SEARCH", "brave")];
    let (keeper, _, authoritys, _) = Keeper::start_with(program(&dir, &searching)).unwrap();
    let authority = Authority::start_with(program(&dir, &searching), &authoritys).unwrap();
    drop(authoritys);
    assert_eq!(
        authority.search("rust"),
        Err(String::from(
            "no search key is stored: keep it in the vault as search-brave"
        ))
    );
    drop(authority);
    drop(keeper);
    let (keeper, _, authoritys, _) = Keeper::start_with(program(&dir, &[])).unwrap();
    let authority = Authority::start_with(program(&dir, &[]), &authoritys).unwrap();
    drop(authoritys);
    assert_eq!(authority.search("rust"), Err(String::from("search is off")));
    drop(authority);
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The broker waits for the egress authority's word that it started: one
/// that can't (its CA bundle isn't there) is refused at once, with its
/// reason, not found out at its first request.
#[test]
fn an_egress_authority_that_cannot_start_is_refused_with_its_reason() {
    use hatchling_broker::egress_authority::Authority;
    use hatchling_broker::keeper::Keeper;
    let dir = scratch("authority-refused").unwrap();
    sealed_vault(&dir, &[]).unwrap();
    let missing = dir.join("no-such-ca.pem");
    let bundle = [("HATCHLING_EGRESS_CA_BUNDLE", missing.to_str().unwrap())];
    let (keeper, _, authoritys, _) = Keeper::start_with(program(&dir, &[])).unwrap();
    let Err(refused) = Authority::start_with(program(&dir, &bundle), &authoritys) else {
        unreachable!("an authority without its CA bundle started");
    };
    let refused = refused.to_string();
    assert!(refused.contains("no-such-ca.pem"), "{refused}");
    drop(authoritys);
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The egress authority runs only as the broker starts it.
#[test]
fn the_egress_authority_refuses_to_run_unless_the_broker_started_it() {
    let output = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
        .arg("egress-authority")
        .env_remove("HATCHLING_AUTHORITY_FD")
        .env_remove("HATCHLING_AUTHORITY_KEEPER_FD")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("only the broker starts it"), "{stderr}");
}

/// What a one-request upstream was sent.
type Upstream = std::thread::JoinHandle<io::Result<Vec<u8>>>;

/// A one-request upstream on loopback: it answers `reply`, and returns
/// what it was sent.
fn upstream(reply: &'static [u8]) -> io::Result<(u16, Upstream)> {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut seen = Vec::new();
        let mut byte = [0_u8; 1];
        while !seen.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            seen.extend_from_slice(&byte);
        }
        let length: usize = String::from_utf8_lossy(&seen)
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .and_then(|length| length.trim().parse().ok())
            .unwrap_or(0);
        let mut body = vec![0; length];
        stream.read_exact(&mut body)?;
        seen.extend_from_slice(&body);
        stream.write_all(reply)?;
        Ok(seen)
    });
    Ok((port, handle))
}

/// A session's egress through the real keeper and authority, started as
/// the broker starts them (WO-017, step 2): the authority mints the
/// surrogate, reads the destination's credential from the keeper, puts it
/// in, and scrubs it from the answer; the broker's own read of it is
/// refused, and the access log names the authority.
#[test]
fn a_sessions_egress_goes_through_the_authority_with_its_credential() {
    use hatchling_broker::egress_authority::Authority;
    use hatchling_broker::egress_path::EgressPath as _;
    use hatchling_broker::keeper::Keeper;
    let (port, served) =
        upstream(b"HTTP/1.1 200 OK\r\nContent-Length: 22\r\n\r\necho: Bearer cred-qz-9").unwrap();
    let destination = format!("localhost:{port}");
    let secret = format!("egress-localhost-{port}");
    let dir = scratch("authority-egress").unwrap();
    sealed_vault(&dir, &[(secret.as_str(), "cred-qz-9")]).unwrap();
    let allowlist = format!("local:{destination}");
    let env = [
        ("HATCHLING_EGRESS_ALLOWLIST", allowlist.as_str()),
        ("HATCHLING_EGRESS_GRANTS", destination.as_str()),
    ];
    let (keeper, _, authoritys, _) = Keeper::start_with(program(&dir, &env)).unwrap();
    let authority = Authority::start_with(program(&dir, &env), &authoritys).unwrap();
    drop(authoritys);
    let name: hatchling_core::SecretName = secret.parse().unwrap();
    assert!(
        keeper.read("egress", &[name]).is_err(),
        "the broker read the credential"
    );
    let link = authority.connect().unwrap().egress().unwrap();
    let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
    let request = hatchling_egress::EgressRequest {
        method: String::from("GET"),
        destination: destination.clone(),
        path: String::from("/v1/models"),
        headers: Vec::new(),
        body: Vec::new(),
        surrogate_b64,
    };
    let answer = link.forward(1000, &request).unwrap();
    let seen = String::from_utf8(served.join().unwrap().unwrap()).unwrap();
    assert!(
        seen.contains("\r\nAuthorization: Bearer cred-qz-9\r\n"),
        "the credential wasn't put in"
    );
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body.len(), 22);
    assert!(
        !String::from_utf8_lossy(&answer.body).contains("cred-qz-9"),
        "the credential came back"
    );
    drop((link, authority, keeper));
    let log = std::fs::read_to_string(dir.join("vault").join(".access.log")).unwrap();
    let reads: Vec<&str> = log.lines().filter(|line| line.contains(&secret)).collect();
    assert_eq!(reads.len(), 2, "{log}");
    assert!(
        reads
            .first()
            .is_some_and(|line| line.contains("broker") && line.contains("denied")),
        "{log}"
    );
    assert!(
        reads
            .get(1)
            .is_some_and(|line| line.contains("authority") && line.contains("allowed")),
        "{log}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The settings of a Claude Code harness under `dir`, relaying to a
/// vendor on `port`: a stand-in binary, pinned; a project root; and the
/// artifact workspace its patches go to.
fn harness_settings(dir: &Path, port: u16) -> io::Result<Vec<(&'static str, String)>> {
    for sub in ["bin", "project", "workspace"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    let binary = dir.join("bin").join("claude");
    std::fs::write(&binary, b"#!/bin/sh\nexit 0\n")?;
    let pin = hatchling_skill::CodeHash::of(&std::fs::read(&binary)?).to_string();
    let path = |sub: &str| dir.join(sub).display().to_string();
    Ok(vec![
        (
            "HATCHLING_HARNESS_CLAUDE_CODE",
            binary.display().to_string(),
        ),
        ("HATCHLING_HARNESS_CLAUDE_CODE_SHA256", pin),
        (
            "HATCHLING_HARNESS_CLAUDE_CODE_API",
            format!("local:localhost:{port}"),
        ),
        (
            "HATCHLING_HARNESS_ROOTS",
            format!("project={}", path("project")),
        ),
        ("HATCHLING_ARTIFACT_WORKSPACE", path("workspace")),
    ])
}

/// A harness relay through the real keeper and authority (WO-017, step
/// 2): the authority finds the harness's vendor in its own configuration
/// and reads the vendor key, the cell's surrogate is swapped for it on
/// the way to the vendor, and the keeper refuses the broker's own read of
/// it. A harness with no vendor configured is refused.
#[test]
fn a_harness_relay_runs_in_the_authority_with_the_key_it_reads() {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixListener;

    use hatchling_broker::egress_authority::Authority;
    use hatchling_broker::keeper::Keeper;
    let (port, vendor) = upstream(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
    let dir = scratch("authority-relay").unwrap();
    sealed_vault(&dir, &[("harness-claude-code", "sk-real-qz-3")]).unwrap();
    let settings = harness_settings(&dir, port).unwrap();
    let env: Vec<(&str, &str)> = settings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let (keeper, _, authoritys, _) = Keeper::start_with(program(&dir, &env)).unwrap();
    let authority = Authority::start_with(program(&dir, &env), &authoritys).unwrap();
    drop(authoritys);
    let name: hatchling_core::SecretName = "harness-claude-code".parse().unwrap();
    assert!(
        keeper.read("harness", &[name]).is_err(),
        "the broker read a vendor key"
    );
    let refused = authority
        .connect()
        .unwrap()
        .relay("codex-cli", "sk-surrogate")
        .unwrap()
        .unwrap_err();
    assert_eq!(
        refused,
        "\"codex-cli\" is not a harness with a vendor API configured"
    );
    let pending = authority
        .connect()
        .unwrap()
        .relay("claude-code", "sk-surrogate-qz")
        .unwrap()
        .unwrap();
    let handoff_path = dir.join("relay.sock");
    let handoff = UnixListener::bind(&handoff_path).unwrap();
    // The run's calls are held to the owner's limits and kept in the
    // ledger, which the broker writes, from what the authority tells it.
    let usage = dir.join("usage");
    let ledger = hatchling_broker::usage::Ledger::new(usage.clone(), false);
    let relay = pending
        .start(
            &handoff,
            Duration::from_secs(30),
            std::sync::Arc::new(ledger),
        )
        .unwrap();
    // The cell hands its listener over; the CLI asks through it.
    let cell = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let cell_port = cell.local_addr().unwrap().port();
    let to_handoff = UnixStream::connect(&handoff_path).unwrap();
    hatchling_sys::net::send_fd(to_handoff.as_fd(), cell.as_fd()).unwrap();
    let mut cli = std::net::TcpStream::connect(("127.0.0.1", cell_port)).unwrap();
    cli.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    cli.write_all(
        b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-surrogate-qz\r\nContent-Length: 2\r\n\r\n{}",
    )
    .unwrap();
    let mut answer = String::new();
    cli.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("ok"), "{answer}");
    let seen = String::from_utf8(vendor.join().unwrap().unwrap()).unwrap();
    assert!(seen.contains("x-api-key: sk-real-qz-3\r\n"), "{seen}");
    assert!(!seen.contains("sk-surrogate-qz"), "{seen}");
    let (count, problem) = relay.finish();
    assert_eq!((count.forwarded, count.refused, problem), (1, 0, None));
    let days: Vec<PathBuf> = std::fs::read_dir(&usage)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(days.len(), 1, "{days:?}");
    let kept = std::fs::read_to_string(days.first().unwrap()).unwrap();
    assert_eq!(kept.lines().count(), 1, "{kept}");
    assert!(kept.contains(r#""model":"unnamed model""#), "{kept}");
    drop((to_handoff, cell, authority, keeper));
    let log = std::fs::read_to_string(dir.join("vault").join(".access.log")).unwrap();
    let reads: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("harness-claude-code"))
        .collect();
    assert_eq!(reads.len(), 2, "{log}");
    assert!(
        reads
            .first()
            .is_some_and(|line| line.contains("broker") && line.contains("denied")),
        "{log}"
    );
    assert!(
        reads
            .get(1)
            .is_some_and(|line| line.contains("authority") && line.contains("allowed")),
        "{log}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The real keeper derives the room disks' keys from the vault's master
/// key at its start (0.9): asked on the spawner's channel, an image's key
/// goes into the pipe handed over, and it is the key the master key in
/// the vault's key file derives for that image. The ask is in the access
/// log as the spawner's.
#[test]
fn the_keeper_gives_a_room_disks_key_on_the_spawners_channel() {
    use std::io::Read as _;
    use std::sync::mpsc;

    use hatchling_broker::keeper::Keeper;
    use hatchling_vault::{FileKey, RoomRootKey};
    let dir = scratch("room-key").unwrap();
    sealed_vault(&dir, &[]).unwrap();
    let (keeper, _, _, spawner) = Keeper::start_with(program(&dir, &[])).unwrap();
    let image = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
    let ask = |channel: &UnixStream| {
        let (read, write) = hatchling_sys::pipe().unwrap();
        let asked = serde_json::json!({ "image": image, "room_key": "open" });
        write_frame(channel, asked.to_string().as_bytes()).unwrap();
        hatchling_sys::net::send_fd(channel.as_fd(), write.as_fd()).unwrap();
        drop(write);
        // Read on a thread of its own, so a keeper that holds the pipe
        // fails this test rather than hang it.
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = std::fs::File::from(read).read_to_end(&mut bytes);
            let _ = sent.send(read.map(|_| bytes));
        });
        got.recv_timeout(Duration::from_secs(20))
            .expect("the keeper held the pipe")
            .unwrap()
    };
    let master = FileKey::new(dir.join("vault.key/key")).load().unwrap();
    let expected = RoomRootKey::of(&master)
        .image_key(&image.parse().unwrap())
        .expose()
        .to_vec();
    assert!(
        ask(&spawner) == expected,
        "the spawner's pipe didn't get the image's key from the vault's master key"
    );
    let log = std::fs::read_to_string(dir.join("vault/.access.log")).unwrap();
    let line = log.lines().last().unwrap_or_default();
    assert!(
        line.contains(r#""caller":"spawner""#)
            && line.contains(r#""action":"room-key""#)
            && line.contains(image),
        "the ask isn't the access log's last line: {line}"
    );
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}
