//! A scheduled run's cell names its vault grants to the spawner, which
//! hands the cell's vault channel to the keeper with them (WO-031).
//!
//! A test binary of its own: the spawner a broker starts its cells through
//! is process-wide, and one installed here would take every other test's
//! cells (#1000). The spawner is played on the other end of its control
//! socket: it reads each helper request, keeps its cell spec and refuses it
//! by hanging up, so no cell starts and none is needed.
#![allow(
    clippy::unwrap_used,
    reason = "fixtures: a failed setup must fail the calling test loudly"
)]

#[allow(
    dead_code,
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::mapped_agent_uid;
use hatchling_broker::spawner::{Spawner, install};
use hatchling_broker::{
    CellLauncher, Config, EgressConfig, GoalsConfig, MemoryConfig, RunEnv, SchedulerConfig,
    SpaceConfig, VaultConfig, VaultGrant, WebConfig,
};
use hatchling_core::{LogLevel, PeerUid, ScheduleGrant, VaultAction};
use hatchling_scheduler::{Launcher as _, RunRequest, Timestamp};
use hatchling_vault::MasterKey;

/// A run test's base under `/tmp`, removed when the test ends.
fn base(name: &str) -> common::TestDir {
    let base = PathBuf::from(format!("/tmp/hlvc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    common::TestDir::guard(base)
}

/// A broker whose vault grants are `vault_grants`, to store.
fn config(base: &Path, vault_grants: &[&str]) -> Config {
    let vault_root = base.join("vault");
    Config {
        socket: "/tmp/hatchling-test-vaultchan-dummy/broker.sock"
            .parse()
            .unwrap(),
        agent_uid: PeerUid::from_kernel(mapped_agent_uid()),
        socket_mode: 0o600,
        max_connections: 16,
        scheduler: SchedulerConfig {
            root: base.join("schedules"),
            ..SchedulerConfig::disabled()
        },
        log_level: LogLevel::Error,
        vault: VaultConfig {
            key_file: VaultConfig::default_key_file(&vault_root),
            root: vault_root,
            grants: vault_grants
                .iter()
                .map(|name| VaultGrant {
                    action: VaultAction::Store,
                    name: name.parse().unwrap(),
                })
                .collect(),
        },
        egress: EgressConfig {
            allowlist: hatchling_broker::EgressAllowlist::default(),
            grants: Vec::new(),
        },
        channels: vec![String::from("local")],
        channel_accounts: Vec::new(),
        channel_ingress: None,
        skills: hatchling_broker::SkillConfig::disabled(),
        memory: MemoryConfig {
            root: PathBuf::new(),
            grants: Vec::new(),
        },
        artifacts: hatchling_broker::ArtifactConfig::disabled(),
        spaces: SpaceConfig::disabled(),
        web: WebConfig::off(),
        goals: GoalsConfig::disabled(),
    }
}

/// A scheduled run that holds `grants`.
fn request(id: &str, grants: Vec<ScheduleGrant>) -> RunRequest {
    RunRequest {
        schedule_id: id.to_owned(),
        task: String::from("t"),
        grants,
        due: Timestamp::UNIX_EPOCH,
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat: false,
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
    }
}

/// The spawner, played on `control`: the cell spec of each of `count`
/// helper requests, each refused by hanging up.
fn specs_asked_for(control: &UnixStream, count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|_| {
            let connection =
                UnixStream::from(hatchling_sys::net::recv_fd(control.as_fd()).unwrap());
            connection
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            let asked: serde_json::Value =
                serde_json::from_slice(&hatchling_core::framing::read_frame(&connection).unwrap())
                    .unwrap();
            assert_eq!(asked.get("request"), Some(&serde_json::json!("helper")));
            let spec = asked
                .get("spec")
                .and_then(serde_json::Value::as_str)
                .unwrap();
            serde_json::from_str(spec).unwrap()
        })
        .collect()
}

/// Under a spawner that hands vault channels to the keeper, a run's cell
/// names exactly the vault grants its session holds: the run's own, as the
/// operator still grants them, and not the operator's other grants. A run
/// that holds none still gets a vault channel, naming none.
#[test]
fn a_scheduled_runs_cell_names_its_vault_grants_to_the_spawner() {
    let (ours, control) = UnixStream::pair().unwrap();
    install(Spawner::handing_vaults(ours)).unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let base = base("grants");
    let config = config(&base, &["app-token", "other-token"]);
    let key = MasterKey::generate().unwrap();
    let env = RunEnv {
        spawner: common::spawner(),
        // No cell starts, so no agent runs: any program that exists.
        agent_bin: std::env::current_exe().unwrap(),
        run_root: config.scheduler.run_root(),
        timeout: Duration::from_secs(60),
        chat_timeout: Duration::from_secs(60),
    };
    let vault = ScheduleGrant::Vault {
        action: String::from("store"),
        name: String::from("app-token"),
    };
    let specs = std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env);
        let asked = scope.spawn(|| specs_asked_for(&control, 2));
        assert!(launcher.launch(request("holds", vec![vault])).is_err());
        assert!(launcher.launch(request("holds-none", Vec::new())).is_err());
        asked.join().unwrap()
    });
    let [holds, holds_none] = <[serde_json::Value; 2]>::try_from(specs).unwrap();
    assert_eq!(
        holds.get("vault_grants"),
        Some(&serde_json::json!(["store:app-token"])),
        "{holds}"
    );
    assert_eq!(
        holds_none.get("vault_grants"),
        Some(&serde_json::json!([])),
        "{holds_none}"
    );
}
