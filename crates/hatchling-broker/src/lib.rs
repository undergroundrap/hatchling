//! `hatchling-broker`: the daemon agents connect to.
//!
//! Part of [Hatchling](https://github.com/undergroundrap/hatchling), published so
//! [`hatchling-runtime`](https://crates.io/crates/hatchling-runtime) can be
//! installed. It carries no stability promise on its own.
//!
//! Licensed AGPL-3.0-or-later, with the additional terms in
//! [NOTICE.md](https://github.com/undergroundrap/hatchling/blob/main/NOTICE.md).
//!
//! The broker owns the host side of the trust boundary. It binds the
//! Unix socket, authorizes every connecting peer against kernel-reported
//! credentials before reading a single byte of its traffic, and completes
//! the handshake. Everything security-relevant is typed; every failure is
//! fail-closed.
//!
//! The shared contract (framing, messages, identity types, peer
//! credentials) lives in [`hatchling_core`].

#![cfg_attr(
    test,
    allow(
        clippy::large_stack_arrays,
        clippy::large_stack_frames,
        reason = "the test harness's own list of this crate's tests passed 16 KiB at 2,048 tests, and 512,000 bytes at 2,561: clippy 1.85 flags that generated array, with no span"
    )
)]

pub mod activation;
pub use activation::{ConfirmError, confirm_activation};
pub mod api;
pub use api::{Api, open_api};
pub mod api_auth;
pub use api_auth::{ApiConfig, Caller, PeerProvider, Provider};
pub mod api_ops;
pub mod api_stream;
pub mod app_stream;
pub mod approval;
pub mod approval_board;
pub mod approvals;
pub mod approved_script;
pub mod approved_tools;
pub mod artifact_ops;
pub mod audit_log;
pub mod backup;
pub mod browser_board;
pub mod browser_bundle;
pub mod browser_cell;
pub mod browser_credentials;
pub mod browser_ops;
pub mod browser_profiles;
pub mod browser_proxy;
pub mod browser_session;
pub use artifact_ops::{SealedArtifactStore, handle_artifact_op, held_secrets, is_workspace_name};
pub mod call;
pub mod call_ear;
pub mod call_line;
pub mod call_ops;
pub mod cell;
pub use cell::{CellConfig, CellHandle, CellIds, CellLimits, ScheduledRun, SpeechPart, spawn_cell};
pub mod channel;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a private module's own; `pub` would trip `unreachable_pub`"
)]
mod chat_ops;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a private module's own; `pub` would trip `unreachable_pub`"
)]
mod chat_picks;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a private module's own; `pub` would trip `unreachable_pub`"
)]
mod chat_reach;
pub mod chat_run;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a private module's own; `pub` would trip `unreachable_pub`"
)]
mod chat_status;
pub mod cli;
pub mod conversation_store;
pub mod conversation_taint;
pub mod covered;
pub mod library;
pub use approval::{ApprovalLedger, ApprovalToken, MintError, Verdict};
pub use channel::{ChannelRegistry, handle_channel_op};
pub mod config;
pub mod connections;
pub use connections::{ConnectionSlots, Refused, Slot};
pub mod custody;
pub mod decisions;
pub mod device;
pub mod doctor;
pub mod egress_authority;
pub mod egress_pages;
pub mod egress_path;
pub mod goal_ops;
pub mod grant_reach;
pub mod idea_signals;
pub mod idea_words;
pub mod kept_log;
pub mod suggestions;
pub use custody::{AccountBook, HandleRejection};
pub use device::{DeviceEndpoint, open_device_endpoint, pairing_refusals, serve_device};
pub mod environment;
pub mod error;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the run's trail estimates by what's learned here"
)]
mod event_tokens;
pub mod feed_page;
pub mod feed_run;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the API's actions and its connections share a file on its way in"
)]
mod file_in;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the API's actions and its connections share a file on its way out"
)]
mod file_out;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a folder's hand-over reaches what a walk says"
)]
mod folder_walk;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a session's Room and its tests reach what a file out says and checks"
)]
mod hand_over;
pub use feed_run::{FEED_TASK, FeedLauncher, FeedRun};
pub mod away;
pub mod background_ops;
pub mod background_reads;
pub mod follow_ups;
pub mod goals_ops;
pub mod goals_sealed;
pub mod harness;
#[allow(
    clippy::redundant_pub_crate,
    reason = "a harness's run and the sweep share how a run's directory goes"
)]
mod harness_dirs;
pub mod harness_manifest;
pub mod harness_relay;
pub mod harness_tree;
pub mod held_check;
pub mod held_keys;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the scheduler's loop and doctor reach what is held"
)]
mod held_notice;
#[allow(
    clippy::redundant_pub_crate,
    reason = "`secret add` and the key prompts share the reader"
)]
mod hidden_input;
pub mod pause_ops;
pub use harness::{Harness, HarnessKind, Harnesses};
pub mod in_flight;
pub mod ingress;
pub use ingress::{Ingress, open_ingress};
pub mod listener;
pub mod machine;
pub mod memory_answered;
pub mod memory_apply;
pub mod memory_asked;
pub mod memory_curated;
pub mod memory_document;
pub mod memory_expiry;
pub mod memory_forget;
pub mod memory_keep;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the run launcher and the skill runner share it"
)]
mod memory_kills;
pub mod memory_lasting;
pub mod memory_loop;
pub mod memory_loop_report;
pub mod memory_mode;
pub mod memory_nothing;
pub mod memory_once;
pub mod memory_ops;
pub mod memory_proposal;
pub mod memory_refused;
pub mod memory_sealed;
pub mod memory_seat;
pub mod memory_stead;
pub mod memory_tidy;
pub mod memory_told;
pub mod memory_turned;
pub mod memory_usage;
pub mod memory_wish;
pub mod memory_yes;
pub mod metered;
pub mod model_add;
pub mod model_choice;
pub mod model_hold;
pub mod model_mend;
pub mod model_servers;
pub mod model_switch;
pub mod model_window;
pub mod models_cli;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the run's trail reads what a reply says"
)]
mod no_answer;
pub mod offered_prices;
pub mod operator;
pub mod output_gate;
pub mod outside_reads;
pub mod own_processes;
pub mod owner;
pub mod pause_cli;
pub mod warnings;
pub use output_gate::{RedactionConfig, Rules, RulesHandle, RulesWorker};
pub mod prices;
pub mod probe_memory;
pub mod prompt_parts;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the run's trail says a refusal in these words"
)]
mod refusal_words;
pub mod review_queue;
pub mod run_launcher;
pub mod run_note;
pub mod run_record;
pub mod run_trace;
pub mod run_trail;
pub use run_launcher::{AGENT_RUN_SUBCOMMAND, CellLauncher, RunEnv, agent_run_main, scoped_config};
pub mod redactions;
pub mod room_disk;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the launcher and spawner share a private exchange"
)]
mod room_job;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the broker's CLI and spawner share these internal entry points"
)]
mod room_launch;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the session loop and the run launcher share the session's Room"
)]
mod room_ops;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the spawner and the launcher share the kept session"
)]
mod room_session;
pub mod said;
pub mod said_answers;
pub mod said_finds;
pub mod said_given;
pub mod said_ops;
pub mod said_rank;
pub mod said_search;
pub mod secret_ops;
pub use redactions::{FileAudit, FileOverrides, run_operator, run_redactions};
pub mod broker_user;
#[allow(
    clippy::redundant_pub_crate,
    dead_code,
    reason = "build.rs includes this file and decides with it; the lib says the kind, and tests the decision"
)]
mod build_kind;
pub mod confine;
pub mod keeper;
pub mod key_seen;
pub mod key_setup;
pub mod limits_cli;
pub mod schedule_cli;
pub mod schedule_ops;
pub mod schedule_proposals;
pub mod schedule_runs;
pub mod schedule_told;
pub mod script_proposal;
pub mod script_run;
pub mod sealed_blobs;
pub mod secrets;
pub mod sign_in_cli;
pub mod skills_cli;
pub use schedule_ops::{
    Chats, HubDelivery, SealedScheduleStore, SideAsk, authenticated_channels, dispatch_in,
    dispatch_once, gather_in, gather_once, handle_hook_op, handle_schedule_op, held_grants,
};
pub mod serve;
pub mod service_settings;
pub mod site_blocks;
pub mod site_grants;
pub mod skill_cell;
pub mod skill_enablement;
pub mod skill_invoke;
pub mod skill_ops;
pub mod skill_room;
pub mod skill_run;
pub mod skills;
pub mod space_ops;
pub mod spawner;
pub mod speaker_cell;
pub mod speech_cell;
pub mod speech_files;
#[allow(
    unreachable_pub,
    reason = "the speech program's own file, the same in both"
)]
#[path = "speech/wire.rs"]
mod speech_wire;
pub mod subagent_ops;
pub mod sweep;
pub mod trace_store;
pub use space_ops::{EndAdmissions, MediaMeta, SealedSpaceStore, SpaceSession, handle_space_op};
#[cfg(test)]
mod own_lists;
#[cfg(test)]
mod test_log;
#[cfg(test)]
mod test_port;
#[cfg(test)]
mod test_socket;
#[cfg(test)]
mod test_source;
pub mod trust_roots;
pub mod unlock_relay;
pub mod usage;
pub mod used_up;
pub mod vault_access;
pub mod vault_keyring;
pub mod vault_ops;
pub mod version;
pub mod voice;
pub mod waiting_files;
#[allow(
    clippy::redundant_pub_crate,
    reason = "the API's actions, its start and the sweeps share what's done with a file that waits"
)]
mod waiting_ops;
pub mod web_ops;
pub mod windows_seal;
pub mod windows_setup;
#[allow(
    clippy::redundant_pub_crate,
    reason = "doctor and unlock both say what keeps this Linux open"
)]
mod wsl_held;

pub use config::{
    ArtifactConfig, ChannelAccountSpec, Config, DEFAULT_MAX_CONNECTIONS, EgressAllowlist,
    EgressConfig, FollowupScope, GoalsAction, GoalsConfig, MAX_MAX_CONNECTIONS, MemoryAction,
    MemoryConfig, MemoryGrant, OwnMemory, SchedulerConfig, SearchLog, SkillConfig, SpaceConfig,
    VaultConfig, WebConfig,
};
pub use error::Error;
pub use goals_ops::{handle_goals_op, handle_query_op};
pub use listener::{BIND_UMASK, OwnerOnlyListener, bind_listener, bind_socket};
pub use serve::{
    AgentCell, run_serve, serve_cell_connection, serve_cell_forever, serve_connection,
    serve_connection_with_ingress, serve_connection_with_runs, serve_forever, spawn_agent_cell,
};
pub use skill_invoke::{SkillDenial, check_skill_call};
pub use skill_ops::{handle_run_skill_op, handle_skill_op};
pub use skill_run::SkillRuntime;
pub use skills::{Reload, SkillSet, Skills};
pub use subagent_ops::{Ledger, Subagents, WITHHELD, check_spawn, child_config};
pub use trust_roots::TrustRoots;
pub use vault_ops::{
    check_sealed_stores, hand_store_keys, load_master_key, migrate_vault, rekey_vault,
    reseal_stores, run_migrate_vault, run_rekey_vault, sealed_stores, validate_sealed_vault,
};
