//! Component: a cell's session asks the vault for nothing (v46, #1282).
//!
//! The real [`serve_connection`](hatchling_broker::serve_connection)
//! pipeline runs on a background thread over a socketpair, and the test
//! client speaks raw frames. The session protocol has no vault kind: a
//! cell that asks to store, remove or read a secret ends its session,
//! answered nothing, and the vault is as it was. The peer gate still
//! fires before anything is read.
//!
//! Reads carry a timeout so a broker regression fails the test instead
//! of hanging the suite.

use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use hatchling_broker::{Config, EgressConfig, VaultConfig, serve_connection};
use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::{AgentMessage, BrokerMessage, LogLevel, PeerUid, SocketPath};
use hatchling_vault::{MasterKey, SealedVault, Secret};

/// Fresh bytes for a master key the test keeps a copy of: random for
/// each run, so no key is written in the source.
fn fresh_key_bytes() -> [u8; 32] {
    let state = RandomState::new();
    std::array::from_fn(|index| u8::try_from(state.hash_one(index) & 0xFF).unwrap_or_default())
}

fn real_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

fn frame_io(error: hatchling_core::Error) -> io::Error {
    io::Error::other(error)
}

fn spawn_session_keyed(
    name: &str,
    agent_uid: u32,
    key: MasterKey,
) -> io::Result<(UnixStream, PathBuf)> {
    let vault_root = std::env::temp_dir().join(format!(
        "hatchling-test-vault-session-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&vault_root);
    let key_file = VaultConfig::default_key_file(&vault_root);
    let config = Config {
        socket: "/tmp/hatchling-test-vault-session-dummy.sock"
            .parse::<SocketPath>()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?,
        agent_uid: PeerUid::from_kernel(agent_uid),
        socket_mode: 0o600,
        max_connections: hatchling_broker::DEFAULT_MAX_CONNECTIONS,
        scheduler: hatchling_broker::SchedulerConfig::disabled(),
        log_level: LogLevel::Error,
        vault: VaultConfig {
            root: vault_root.clone(),
            key_file,
        },
        egress: EgressConfig {
            allowlist: hatchling_broker::EgressAllowlist::default(),
            grants: Vec::new(),
        },
        channels: Vec::new(),
        channel_accounts: Vec::new(),
        channel_ingress: None,
        skills: hatchling_broker::SkillConfig::disabled(),
        memory: hatchling_broker::MemoryConfig {
            root: PathBuf::new(),
            grants: Vec::new(),
            own: None,
        },
        artifacts: hatchling_broker::ArtifactConfig::disabled(),
        spaces: hatchling_broker::SpaceConfig::disabled(),
        web: hatchling_broker::WebConfig::off(),
        goals: hatchling_broker::GoalsConfig::disabled(),
    };
    let (client, server) = UnixStream::pair()?;
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    std::thread::spawn(move || {
        let _ = serve_connection(&server, &config, &key, &hatchling_broker::Skills::default());
    });
    Ok((client, vault_root))
}

/// Performs the client side of the handshake; asserts WELCOME.
fn handshake(client: &UnixStream) -> io::Result<()> {
    let hello = AgentMessage::Hello {
        v: hatchling_core::PROTOCOL_VERSION,
        cell_id: String::from("cell-01"),
    };
    let payload = serde_json::to_vec(&hello)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_frame(client, &payload).map_err(frame_io)?;
    let reply = read_frame(client).map_err(frame_io)?;
    let message: BrokerMessage = serde_json::from_slice(&reply)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    assert!(
        matches!(message, BrokerMessage::Welcome { .. }),
        "expected WELCOME, got {message:?}"
    );
    Ok(())
}

fn cleanup(root: &PathBuf) {
    let _ = std::fs::remove_dir_all(root);
}

/// Each frame a cell sent to the vault before v46, as it sent it.
const RETIRED: [&[u8]; 3] = [
    br#"{"kind":"vault","op":"fetch","name":"app-token"}"#,
    br#"{"kind":"vault","op":"store","name":"app-token","secret_b64":"YW5vdGhlcg=="}"#,
    br#"{"kind":"vault","op":"remove","name":"app-token"}"#,
];

#[test]
fn a_vault_request_ends_the_session_and_leaves_the_vault_as_it_was() {
    for (index, frame) in RETIRED.iter().enumerate() {
        // A test's own key: the session gets one copy, the test another.
        let master = fresh_key_bytes();
        let held = MasterKey::from_bytes(master);
        let (mut client, root) = spawn_session_keyed(
            &format!("retired-{index}"),
            real_uid(),
            MasterKey::from_bytes(master),
        )
        .unwrap();
        let vault = SealedVault::open(&root, &held).unwrap();
        vault
            .store(
                &"app-token".parse().unwrap(),
                &Secret::new(b"s3cret".to_vec()).unwrap(),
            )
            .unwrap();
        let before = std::fs::read(root.join("app-token")).unwrap();
        handshake(&client).unwrap();
        write_frame(&client, frame).unwrap();
        let mut buf = [0u8; 64];
        assert_eq!(
            client.read(&mut buf).unwrap(),
            0,
            "answered: {}",
            String::from_utf8_lossy(frame)
        );
        assert_eq!(std::fs::read(root.join("app-token")).unwrap(), before);
        cleanup(&root);
    }
}

/// The owner's word that a file may be told of is an action of the app's
/// (#612): a cell that says it, as the app would or as a request of its own,
/// has its session ended without an answer.
#[test]
fn a_cell_that_allows_a_file_has_its_session_ended() {
    for (index, frame) in [
        br#"{"action":"answer_file","upload_id":"file-1","give":true}"#.as_slice(),
        br#"{"kind":"answer_file","upload_id":"file-1","give":true}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let key = MasterKey::generate().unwrap();
        let (mut client, root) =
            spawn_session_keyed(&format!("tell-of-file-{index}"), real_uid(), key).unwrap();
        handshake(&client).unwrap();
        write_frame(&client, frame).unwrap();
        let mut buf = [0u8; 64];
        assert_eq!(
            client.read(&mut buf).unwrap(),
            0,
            "answered: {}",
            String::from_utf8_lossy(frame)
        );
        cleanup(&root);
    }
}

#[test]
fn wrong_uid_peer_never_reaches_vault() {
    // The kernel reports our real uid; the broker expects another. The
    // peer gate fires before the handshake, so the vault dir is never
    // even created.
    let key = MasterKey::generate().unwrap();
    let (mut client, root) =
        spawn_session_keyed("wrong-uid", real_uid().wrapping_add(1), key).unwrap();

    let mut buf = [0u8; 64];
    assert_eq!(client.read(&mut buf).unwrap(), 0);
    assert!(
        !root.exists(),
        "unauthorized peer must not cause vault creation"
    );

    cleanup(&root);
}
