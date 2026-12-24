//! The broker's command line, shared by the `hatchling-broker` binary and
//! `hatchling broker` (the `hatchling-runtime` crate).
//!
//! Thin by design: parse config, dispatch an operator subcommand or
//! serve agents until killed. Everything else lives in the library.
//!
//! Subcommands (operator actions, run instead of serving):
//! - `migrate-vault`: encrypt a plaintext store into sealed envelopes.
//! - `rekey-vault [<new-key-file>]`: rotate the master key, inside the
//!   keyring if there is one, else to the new key file.
//! - `vault-keyring <action>`: adopt, enroll or inspect the vault keyring.
//! - `redactions <action>`, `vault-audit`: redaction review, credential access.
//! - `tools <action>`: the approved tools a CLI cell may run (WO-019).
//! - `doctor [--env <file>]`: what stops Hatchling working on this
//!   machine, and the fix for each ([`crate::doctor`]).
//! - `windows-seal on | off | status`: a WSL distro cut off from Windows, or
//!   opened again ([`crate::windows_seal`]).
//! - `voice on | off | status`: the speech models put in place, or taken away
//!   ([`crate::voice`]).
//! - `secret add <name> | --for <host:port> [--replace]`: a key into the
//!   vault, typed unseen or piped in ([`crate::secret_ops`]).
//!
//! Internal: `skill-cell <spec-file>` and `agent-run <spec-file>` are the spawner
//! helpers the broker starts, by re-running its own executable, to run
//! one skill cell or one scheduled run (see [`crate::skill_run`] and
//! [`crate::run_launcher`]). They read no broker configuration.
//!
//! An operator command from a shell with no settings, where Hatchling is
//! installed as a service, runs with the service's ([`crate::service_settings`]).
//!
//! A command keeps its memory to itself (no core dump, and nothing without
//! `CAP_SYS_PTRACE` reads it) before it reads anything: the vault, a key, a
//! PIN, a code or a password among it. It's done here for every command, so
//! a new one has it too; [`closes_memory`] names what sees to it later. The
//! helpers ([`HELPERS`]) run before it: of them, the vault's keeper and the
//! egress authority each close their own.
//!
//! Note the denied lints: no `println!`/`eprint!`/`process::exit`. Startup
//! diagnostics go to stderr via `io::Write`, and the process outcome is a
//! returned [`ExitCode`].

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use hatchling_core::cli::{EX_USAGE, help_requested, render_help};

use crate::browser_bundle::{BROWSER_DIGEST_SUBCOMMAND, browser_digest_main};
use crate::browser_cell::{BROWSER_CELL_SUBCOMMAND, browser_cell_main};
use crate::egress_authority::{EGRESS_AUTHORITY_SUBCOMMAND, egress_authority_main};
use crate::harness_tree::{HARNESS_TREE_SUBCOMMAND, harness_tree_main};
use crate::keeper::{VAULT_KEEPER_SUBCOMMAND, vault_keeper_main};
use crate::skill_run::{SKILL_CELL_SUBCOMMAND, skill_cell_main};
use crate::spawner::{ROOM_MOUNT_SUBCOMMAND, SPAWNER_SUBCOMMAND, spawner_main};
use crate::speech_cell::{SPEECH_CELL_SUBCOMMAND, speech_cell_main};
use crate::speech_files::{SPEECH_FETCH_SUBCOMMAND, fetch_main};
use crate::vault_keyring::run_keyring;
use crate::{AGENT_RUN_SUBCOMMAND, agent_run_main, run_operator};
use crate::{Config, Error, run_migrate_vault, run_rekey_vault, run_serve};

/// What a helper runs, given the words after its name.
pub type HelperMain = fn(&[String]) -> ExitCode;

/// What the broker runs its own program again as: fresh, single-threaded
/// processes for a cell, a run, the vault's keeper and the like, started before
/// any configuration is read.
///
/// The one list of them, each with what it runs. `hatchling`, which is the
/// broker too, hands on what's here: a helper left out works in neither
/// program, so it can't work in one and fail in the other.
pub const HELPERS: [(&str, HelperMain); 10] = [
    (SKILL_CELL_SUBCOMMAND, |rest| skill_cell_main(first(rest))),
    (AGENT_RUN_SUBCOMMAND, |rest| agent_run_main(first(rest))),
    (BROWSER_CELL_SUBCOMMAND, |rest| {
        browser_cell_main(first(rest))
    }),
    (SPEECH_CELL_SUBCOMMAND, |rest| speech_cell_main(first(rest))),
    (HARNESS_TREE_SUBCOMMAND, harness_tree_main),
    (VAULT_KEEPER_SUBCOMMAND, |_| vault_keeper_main()),
    (EGRESS_AUTHORITY_SUBCOMMAND, |_| egress_authority_main()),
    (SPAWNER_SUBCOMMAND, |_| spawner_main()),
    (ROOM_MOUNT_SUBCOMMAND, |_| {
        crate::room_launch::helper_main(hatchling_sys::take_stdin)
    }),
    (SPEECH_FETCH_SUBCOMMAND, fetch_main),
];

/// What `word` runs, if it's one of [`HELPERS`].
#[must_use]
pub fn helper(word: &str) -> Option<HelperMain> {
    HELPERS
        .iter()
        .find_map(|(name, run)| (*name == word).then_some(*run))
}

/// The first of `words`.
fn first(words: &[String]) -> Option<&str> {
    words.first().map(String::as_str)
}

/// Runs the broker's command line.
///
/// `args` are the arguments after the program name; `program` is how
/// the broker was invoked (`hatchling-broker`, or `hatchling broker`),
/// used in usage text and as the prefix of a startup error.
#[must_use]
pub fn main(program: &str, args: &[String]) -> ExitCode {
    main_closing(program, args, hatchling_sys::set_not_dumpable)
}

/// [`main`], with `close` what keeps this process's memory to itself.
fn main_closing(
    program: &str,
    args: &[String],
    close: impl FnOnce() -> Result<(), hatchling_sys::Error>,
) -> ExitCode {
    if help_requested(args) {
        let _ = write!(std::io::stdout().lock(), "{}", help(program));
        return ExitCode::SUCCESS;
    }
    if version_requested(args) {
        let _ = write!(
            std::io::stdout().lock(),
            "{}",
            crate::version::describe(program)
        );
        return ExitCode::SUCCESS;
    }
    if !valid_args(args) {
        let _ = write!(std::io::stderr().lock(), "{}", help(program));
        return ExitCode::from(EX_USAGE);
    }
    // The words after the subcommand.
    let rest = args.get(1..).unwrap_or_default();
    if let Some(run) = first(args).and_then(helper) {
        return run(rest);
    }
    if closes_memory(args) {
        if let Err(source) = close() {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program}: this command can't keep its memory to itself, so it stopped before reading or changing anything: {source}"
            );
            return ExitCode::FAILURE;
        }
    }
    command(program, args)
}

/// Whether what `args` ask for keeps this process's memory to itself: every
/// command, whether it reads a secret or not, so none has to be named here
/// to have it. The helpers have run by now. Not:
///
/// - serving, which holds neither the vault's key nor a hosted model's: the
///   keeper and the egress authority do, and each closes its own;
/// - `doctor`, which closes its own once it has tried a cell in a child of
///   its own: without root, the kernel lets nobody write the id maps of a
///   process that's closed. It does so before it reads the vault's keyring,
///   or doesn't read it.
fn closes_memory(args: &[String]) -> bool {
    !matches!(first(args), None | Some("doctor"))
}

/// Runs the command `args` ask for, or serves, once its memory is its own.
fn command(program: &str, args: &[String]) -> ExitCode {
    let rest = args.get(1..).unwrap_or_default();
    match first(args) {
        // The operator's, and like the helpers it reads no configuration.
        Some(BROWSER_DIGEST_SUBCOMMAND) => {
            return browser_digest_main(first(rest));
        }
        // The installer's: how a loaded model fits, from its server; it
        // reads no settings.
        Some(crate::model_window::MODEL_FIT_SUBCOMMAND) => {
            return crate::model_window::model_fit_main(rest);
        }
        // It reads the settings itself, and reports one that doesn't
        // parse rather than stopping at it.
        Some("doctor") => return crate::doctor::doctor_main(rest),
        // It's about the distro, and reads no settings of Hatchling's.
        Some(crate::windows_seal::WINDOWS_SEAL) => {
            return crate::windows_seal::windows_seal_main(rest);
        }
        // The files are the program's own choice. It only looks in the
        // settings for what would use them.
        Some(crate::voice::VOICE) => {
            return crate::voice::voice_main(rest);
        }
        // Root's, before the service's settings are taken on: it writes the
        // file they're read from, and restarts the service.
        Some(crate::model_switch::USE_HOSTED | crate::model_switch::USE_LOCAL) => {
            return crate::model_switch::switch_main(program, args);
        }
        // Root's too, and for the same reason: it writes that file, and asks
        // no server anything.
        Some(crate::model_mend::MEND_ADDRESS) => {
            let settings = Path::new(crate::doctor::SERVICE_SETTINGS);
            return crate::model_mend::mend_main(program, settings, 0, hatchling_sys::euid());
        }
        Some(_) | None => {}
    }
    if let Some(code) = owners_client(program, args) {
        return code;
    }
    // The guided setup, and the authenticator enrollment on a service
    // install, are root's, on a service install: said before
    // anything is read. It changes nothing yet: the service is stopped and
    // its settings added to once the setup itself starts.
    let service = Path::new(crate::doctor::SERVICE_SETTINGS);
    if crate::key_setup::for_service(args, service.exists()) {
        let ready = crate::key_setup::installed(None, |service| {
            crate::key_setup::ready(hatchling_sys::euid(), service)
        });
        if let Err(why) = ready {
            let _ = writeln!(std::io::stderr().lock(), "{program} vault-keyring: {why}");
            return ExitCode::FAILURE;
        }
    }
    // An operator command from a shell with no settings, on a service
    // install, and the guided setup from any shell: it runs again with the
    // service's (the call returns only when it can't).
    if let Some(unread) = crate::service_settings::rerun_if_wanted(args, service, 0) {
        let _ = writeln!(
            std::io::stderr().lock(),
            "{program}: {}\n{}",
            unread.what,
            unread.fix
        );
        return ExitCode::FAILURE;
    }
    // Root's, with the service's settings alone: what stopping the service
    // runs, so it reads nothing else and acts for no other user.
    if args.iter().map(String::as_str).eq(["room-disk", "close"]) {
        return crate::room_disk::close_main(program);
    }
    // Root's, with the service stopped (WO-040): it grows the closed disk's
    // image, and the next start grows its file system.
    if let Some(size) = grow_requested(args) {
        return crate::room_disk::grow_main(program, size);
    }
    // Root's, as itself: it opens the security keys the keeper may not,
    // so it acts for no other user.
    if args.first().map(String::as_str) == Some(crate::unlock_relay::UNLOCK_SUBCOMMAND) {
        return match Config::from_env() {
            Ok(config) => crate::unlock_relay::unlock_main(program, &config.vault),
            Err(err) => {
                let _ = writeln!(std::io::stderr().lock(), "{program}: {err}");
                ExitCode::FAILURE
            }
        };
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{program}: {err}");
            if matches!(err, Error::Usage { .. }) {
                // What's wrong was just said: the whole manual after it
                // would bury it.
                let _ = writeln!(stderr, "{}", see_help(program));
                ExitCode::from(EX_USAGE)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

/// Where the commands and settings are listed, said after a usage error.
fn see_help(program: &str) -> String {
    format!("`{program} --help` lists every command and setting.")
}

/// Help for either broker invocation, generated from its reader declarations.
#[must_use]
pub fn help(program: &str) -> String {
    render_help(
        program,
        "[subcommand] | --help | -h | --version | -V",
        "Serve agents with no subcommand. Operator subcommands:\n  doctor [--env <file>]   (what stops it working here, and the fix)\n  windows-seal on | off | status   (in WSL: cut this distro off from Windows, or open it)\n  voice on | off | status   (the speech models, 796 MB, fetched or taken away,\n    with sudo; a call to Hatchling, from the app's chat, needs them)\n  migrate-vault\n  rekey-vault [<new-key-file>]   (no file with a keyring)\n  vault-keyring <action>\n    setup   (security keys, guided; run again, it carries on)\n    lost-key   (a key that's lost or stolen, guided)\n    change-pin   (a new PIN on the key plugged in)\n    reminders-off, reminders-on   (the reminder to try a key that's gone quiet)\n    init, enroll-totp, enroll-keys, use-file-tier, backup-codes,\n    status, add-key, remove-key, label-key\n  unlock   (a vault with a security key or codes waits, locked, after a\n    start as a service: open it here, with the key or a code)\n  redactions list | stats | categories\n  redactions show <id> | raw <id> | override <id> [--any-scope]\n  vault-audit [log [count]]\n  tools list | add <path> | remove <path>   (what a CLI cell may run)\n  secret add <name> | --for <host:port> [--replace | --if-missing]   (a key, shown as *)\n  use-hosted openrouter | openai | anthropic | --endpoint <url> [--model <id>] [--window <tokens>]\n    [--thinking off|on] [--add [--name <name>]]\n  use-local --model <name> [--endpoint <url>] [--window <tokens>] [--thinking off|on]\n    [--add [--name <name>]]\n    (switch the model, its server and its egress together, and restart; with\n    --add, set one up beside the one in use instead, for the owner to switch to)\n  mend-address   (a model's server on this machine that the settings name as 127.0.0.1,\n    written as localhost, the one name a chat can use it by)\n  clean [--dry-run]   (a dead broker's leftovers; never your data)\n  lock   (the vault's key out of memory and the room disk closed, now, until it's unlocked)\n  room-disk close   (the agent's room disk closed, now: what stopping the service does)\n  room-disk grow <size>   (a closed room disk grown, keeping what's on it: 20G, or bytes)\n  backup [<file>]   (one sealed file)\n  restore <file>\n  reset conversation | agent | everything [--yes] [--no-backup]\n  schedule list | add <task> <when> | remove <id> | retry <id> | resolve <id>\n    (as yourself, not sudo)\n  skills list | enable <name> | disable <name>   (as yourself, not sudo)\n  limits | set <limit> <amount> | clear <limit>   (spend and token limits, as yourself)\n  models | use <name>   (the model servers set up, and the one in use, as yourself)\n  pause | resume | paused   (hold back all that runs without you, and lift it, as yourself)\n  browser-digest <browser>   (the digest HATCHLING_BROWSER_SHA256 pins)\n\nThe broker builds and supervises the agent's cell. Internal spawner\ncommands skill-cell <spec-file>, agent-run <spec-file>, browser-cell <spec-file>,\nspeech-cell <spec-file>, harness-tree, vault-keeper, egress-authority,\nroom-mount-helper, speech-fetch and spawner are broker-owned.",
        crate::environment::ENVIRONMENT,
    )
}

/// `--version` or `-V`, alone: the release, the commit and how this build
/// was made, read from nothing but the program itself.
fn version_requested(args: &[String]) -> bool {
    matches!(args, [flag] if flag == "--version" || flag == "-V")
}

/// The size `room-disk grow <size>` asks for, when that's what `args` are.
fn grow_requested(args: &[String]) -> Option<&str> {
    match args {
        [verb, op, size] if verb == "room-disk" && op == "grow" => Some(size),
        _ => None,
    }
}

/// Runs an owner's command that's a client of the local API, which reads
/// no settings and runs without sudo; none for another command.
fn owners_client(program: &str, args: &[String]) -> Option<ExitCode> {
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("schedule") => Some(crate::schedule_cli::schedule_main(program, rest)),
        Some("sign-in") => Some(crate::sign_in_cli::sign_in_main(program, rest)),
        Some("skills") => Some(crate::skills_cli::skills_main(program, rest)),
        Some("limits") => Some(crate::limits_cli::limits_main(program, rest)),
        Some("models") => Some(crate::models_cli::models_main(program, rest)),
        Some(verb @ ("pause" | "resume" | "paused")) => {
            Some(crate::pause_cli::pause_main(program, verb, rest))
        }
        Some(_) | None => None,
    }
}

/// Rejects unknown top-level arguments before reading any configuration.
pub(crate) fn valid_args(args: &[String]) -> bool {
    let values: Vec<&str> = args.iter().map(String::as_str).collect();
    match values.as_slice() {
        []
        | [
            "backup"
            | "lock"
            | "migrate-vault"
            | "vault-audit"
            | "rekey-vault"
            | "clean"
            | "doctor"
            | crate::model_mend::MEND_ADDRESS
            | crate::unlock_relay::UNLOCK_SUBCOMMAND,
        ]
        | ["clean", "--dry-run"]
        | ["room-disk", "close"]
        | ["room-disk", "grow", _]
        | ["doctor", "--env", _]
        | [
            crate::windows_seal::WINDOWS_SEAL | crate::voice::VOICE,
            "on" | "off" | "status",
        ]
        | [
            "backup" | "restore" | "rekey-vault" | BROWSER_DIGEST_SUBCOMMAND,
            _,
        ]
        | [
            crate::model_window::MODEL_FIT_SUBCOMMAND | SPEECH_FETCH_SUBCOMMAND,
            _,
            _,
        ]
        | [
            "vault-keyring",
            "setup" | "lost-key" | "change-pin" | "init" | "enroll-totp" | "enroll-keys"
            | "use-file-tier" | "backup-codes" | "status" | "add-key" | "remove-key" | "label-key"
            | "reminders-off" | "reminders-on",
        ]
        | ["redactions", "list" | "stats" | "categories"]
        | ["redactions", "show" | "raw" | "override", _]
        | ["redactions", "override", _, "--any-scope"]
        | ["vault-audit", "log"]
        | ["tools", "list"]
        | [
            "reset"
            | "limits"
            | "models"
            | "pause"
            | "resume"
            | "paused"
            | "schedule"
            | "sign-in"
            | "skills"
            | crate::model_switch::USE_HOSTED
            | crate::model_switch::USE_LOCAL,
            ..,
        ]
        | ["tools", "add" | "remove", _]
        | ["secret", "add", _]
        | ["secret", "add", _, _]
        | ["secret", "add", "--for", _, "--replace" | "--if-missing"]
        | [
            HARNESS_TREE_SUBCOMMAND,
            "give" | "reclaim" | "empty",
            _,
            _,
            ..,
        ] => true,
        [
            VAULT_KEEPER_SUBCOMMAND
            | EGRESS_AUTHORITY_SUBCOMMAND
            | SPAWNER_SUBCOMMAND
            | ROOM_MOUNT_SUBCOMMAND,
        ] => args.len() == 1,
        ["vault-audit", "log", count] => count.parse::<usize>().is_ok(),
        [
            SKILL_CELL_SUBCOMMAND
            | AGENT_RUN_SUBCOMMAND
            | BROWSER_CELL_SUBCOMMAND
            | SPEECH_CELL_SUBCOMMAND,
            ..,
        ] => args.len() <= 2,
        _ => false,
    }
}

/// Parses configuration, then either runs an operator subcommand or
/// serves agents until killed.
///
/// # Errors
///
/// Propagates [`Error`] from config parsing, subcommand misuse, or the
/// dispatched library action.
fn run(args: &[String]) -> Result<(), Error> {
    let config = Config::from_env()?;
    // Operator subcommands act on the vault directly and never bind
    // the socket; run as root, they act for the keeper's user there, and
    // for the broker's in its stores. Anything else falls through to
    // serving.
    if args.first().is_some_and(|command| command != "clean") {
        crate::keeper::act_for_keeper(&config)?;
        crate::broker_user::act_for_broker(&config)?;
    }
    match args.first().map(String::as_str) {
        Some("migrate-vault") => run_migrate_vault(&config),
        Some("rekey-vault") => run_rekey_vault(&config, args.get(1).map(Path::new)),
        Some("vault-keyring") => run_keyring(&config, args.get(1).map(String::as_str)),
        Some("clean") => crate::sweep::run_clean(&config, args.get(1..).unwrap_or_default()),
        Some("backup") => crate::backup::run_backup(&config, args.get(1).map(Path::new)),
        Some("lock") => crate::backup::run_lock(&config),
        Some("restore") => args.get(1).map_or_else(
            || {
                Err(Error::Usage {
                    reason: String::from("usage: hatchling-broker restore <file>"),
                })
            },
            |from| crate::backup::run_restore(&config, Path::new(from)),
        ),
        Some("reset") => crate::backup::run_reset(&config, args.get(1..).unwrap_or_default()),
        Some(other) => run_operator(other, &config, args.iter().skip(1).cloned()),
        None => run_serve(&config),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    /// [`super::main`], the tests' own process left as it is: closed, it
    /// couldn't write its children's id maps, which other tests here do.
    fn main(program: &str, args: &[String]) -> ExitCode {
        main_closing(program, args, || Ok(()))
    }

    /// Every command keeps its memory to itself, one that doesn't exist yet
    /// too, before it runs; serving and `doctor` aren't closed here.
    #[test]
    fn every_command_closes_its_memory() {
        for given in [
            &["secret", "add", "x"][..],
            &["sign-in", "add"],
            &["vault-keyring", "setup"],
            &["vault-keyring", "change-pin"],
            &["unlock"],
            &["migrate-vault"],
            &["rekey-vault"],
            &["redactions", "raw", "x"],
            &["backup"],
            &["restore", "/file"],
            &["reset", "everything"],
            &["room-disk", "grow", "20G"],
            &["use-hosted", "openai"],
            &["one-added-later"],
        ] {
            assert!(closes_memory(&args(given)), "{given:?}");
        }
        assert!(!closes_memory(&[]), "serving");
        assert!(!closes_memory(&args(&["doctor"])));
    }

    /// Where its memory can't be kept to itself, a command says so and stops
    /// there, before it looks at what it was asked.
    #[test]
    fn a_command_whose_memory_cant_be_closed_does_nothing() {
        let given = args(&["models", "switch"]);
        assert_eq!(main("hatchling-broker", &given), ExitCode::from(EX_USAGE));
        let refused = || {
            Err(hatchling_sys::Error::Process {
                operation: "prctl(SET_DUMPABLE)",
                source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            })
        };
        assert_eq!(
            main_closing("hatchling-broker", &given, refused),
            ExitCode::FAILURE,
            "it stopped before its own usage error"
        );
        // Help reads nothing, and a helper runs before it.
        assert_eq!(
            main_closing("hatchling-broker", &args(&["--help"]), refused),
            ExitCode::SUCCESS
        );
        let asked = std::cell::Cell::new(false);
        let _ = main_closing("hatchling-broker", &args(&[SKILL_CELL_SUBCOMMAND]), || {
            asked.set(true);
            Ok(())
        });
        assert!(!asked.get(), "a helper's memory was closed for it");
    }

    /// What the program itself runs: after a command, the process isn't
    /// dumpable. In a process of its own, as the tests' must stay so.
    #[test]
    fn a_command_leaves_its_process_not_dumpable() {
        use rustix::process::{DumpableBehavior, dumpable_behavior};
        let name = "cli::tests::a_command_leaves_its_process_not_dumpable";
        let Some(code) = crate::own_processes::tests::in_its_own_process(name) else {
            assert_eq!(
                dumpable_behavior().unwrap(),
                DumpableBehavior::Dumpable,
                "as it starts"
            );
            let used = super::main("hatchling-broker", &args(&["models", "switch"]));
            assert_eq!(used, ExitCode::from(EX_USAGE));
            assert_eq!(
                dumpable_behavior().unwrap(),
                DumpableBehavior::NotDumpable,
                "after a command"
            );
            return;
        };
        assert_eq!(code, 0, "in its own process, it failed");
    }

    #[test]
    fn the_spawner_helpers_refuse_without_a_spec() {
        // Each helper is reached before any configuration is read, and
        // fails closed when the broker didn't hand it a cell spec.
        for helper in [
            SKILL_CELL_SUBCOMMAND,
            AGENT_RUN_SUBCOMMAND,
            BROWSER_CELL_SUBCOMMAND,
            SPEECH_CELL_SUBCOMMAND,
        ] {
            assert_eq!(
                main("hatchling-broker", &args(&[helper])),
                ExitCode::FAILURE
            );
        }
    }

    /// Each helper is found by its own name, and nothing else is one.
    #[test]
    fn a_helper_is_found_by_its_name() {
        for (name, _) in HELPERS {
            assert!(helper(name).is_some(), "{name}");
        }
        assert!(helper("doctor").is_none());
        assert_eq!(first(&args(&["a", "b"])), Some("a"));
        assert_eq!(first(&[]), None);
    }

    /// A usage error is followed by where the manual is, not by all of
    /// it: what's wrong was just said.
    #[test]
    fn a_usage_error_points_at_the_help() {
        assert_eq!(
            see_help("hatchling broker"),
            "`hatchling broker --help` lists every command and setting."
        );
    }

    /// The owner's models command is its own, as `limits` is: any
    /// arguments reach it, and it says its own usage for ones it doesn't
    /// take.
    #[test]
    fn the_models_command_is_the_owners() {
        assert!(help("hatchling broker").contains("models | use <name>"));
        assert!(valid_args(&args(&["models", "use", "anthropic"])));
        assert_eq!(
            main("hatchling broker", &args(&["models", "switch"])),
            ExitCode::from(EX_USAGE)
        );
    }

    /// The pause commands are the owner's own (WO-070): the help lists
    /// them, and each says its usage for arguments it doesn't take.
    #[test]
    fn the_pause_commands_are_the_owners_own() {
        let text = help("hatchling-broker");
        assert!(text.contains("pause | resume | paused"));
        for verb in ["pause", "resume", "paused"] {
            assert!(valid_args(&args(&[verb])));
            assert_eq!(
                main("hatchling broker", &args(&[verb, "now"])),
                ExitCode::from(EX_USAGE)
            );
        }
    }

    #[test]
    fn help_and_usage_work_before_configuration() {
        for flag in ["--help", "-h"] {
            assert_eq!(main("hatchling-broker", &args(&[flag])), ExitCode::SUCCESS);
        }
        for invalid in [
            &["--unknown"][..],
            &["--help", "extra"],
            &["migrate-vault", "extra"],
            &["mend-address", "extra"],
            &["rekey-vault", "a", "b"],
        ] {
            assert_eq!(
                main("hatchling broker", &args(invalid)),
                ExitCode::from(EX_USAGE)
            );
        }
        let text = help("hatchling broker");
        assert!(text.starts_with("Usage: hatchling broker "));
        assert!(text.contains("migrate-vault"));
        assert!(text.contains("rekey-vault [<new-key-file>]"));
        assert!(text.contains("vault-keyring <action>"));
        assert!(text.contains("browser-digest <browser>"));
        assert!(text.contains("doctor [--env <file>]"));
        assert!(text.contains("secret add <name> | --for <host:port> [--replace | --if-missing]"));
        assert!(text.contains("use-hosted openrouter | openai | anthropic | --endpoint <url>"));
        assert!(text.contains("use-local --model <name>"));
        assert!(text.contains("\n  mend-address   ("));
        assert!(text.contains("[--add [--name <name>]]"));
        assert!(text.contains("limits | set <limit> <amount> | clear <limit>"));
        // The owner's limits command is its own: any arguments reach it,
        // and it says its own usage for ones it doesn't take.
        assert!(valid_args(&args(&["limits", "set", "day-spend", "5"])));
        assert!(valid_args(&args(&["limits"])));
        assert_eq!(
            main("hatchling broker", &args(&["limits", "set"])),
            ExitCode::from(EX_USAGE)
        );
        // The digest is the operator's to ask for before any setting.
        assert_eq!(
            main(
                "hatchling broker",
                &args(&[BROWSER_DIGEST_SUBCOMMAND, "/nonexistent/chrome"])
            ),
            ExitCode::FAILURE
        );
        for variable in crate::environment::ENVIRONMENT {
            assert!(text.contains(variable.name), "missing {}", variable.name);
            assert!(text.contains(variable.requirement));
            assert!(text.contains(variable.description));
        }
    }

    #[test]
    fn version_is_asked_for_alone() {
        assert!(version_requested(&args(&["--version"])));
        assert!(version_requested(&args(&["-V"])));
        for not in [
            vec![],
            args(&["--version", "x"]),
            args(&["doctor", "--version"]),
            args(&["-v"]),
            args(&["version"]),
        ] {
            assert!(!version_requested(&not), "{not:?}");
        }
    }

    #[test]
    fn room_disk_grow_is_asked_for_with_its_size_alone() {
        assert_eq!(
            grow_requested(&args(&["room-disk", "grow", "20G"])),
            Some("20G")
        );
        for not in [
            args(&["room-disk", "grow"]),
            args(&["room-disk", "grow", "20G", "more"]),
            args(&["room-disk", "close", "20G"]),
            args(&["disk", "grow", "20G"]),
        ] {
            assert_eq!(grow_requested(&not), None, "{not:?}");
        }
    }

    #[test]
    fn valid_args_preserves_operator_and_helper_commands() {
        for given in [
            vec![],
            args(&["migrate-vault"]),
            args(&["rekey-vault", "/new.key"]),
            args(&["rekey-vault"]),
            args(&["vault-keyring", "status"]),
            args(&["redactions", "show", "event"]),
            args(&["redactions", "list"]),
            args(&["redactions", "stats"]),
            args(&["redactions", "categories"]),
            args(&["redactions", "raw", "id"]),
            args(&["redactions", "override", "id"]),
            args(&["redactions", "override", "id", "--any-scope"]),
            args(&["vault-audit"]),
            args(&["vault-audit", "log"]),
            args(&["vault-audit", "log", "12"]),
            args(&["secret", "add", "search-brave"]),
            args(&["secret", "add", "search-brave", "--replace"]),
            args(&["secret", "add", "--for", "openrouter.ai:443"]),
            args(&["secret", "add", "--for", "openrouter.ai:443", "--replace"]),
            args(&["clean"]),
            args(&["clean", "--dry-run"]),
            args(&["room-disk", "close"]),
            args(&["room-disk", "grow", "20G"]),
            args(&["doctor"]),
            args(&["mend-address"]),
            args(&["doctor", "--env", "/etc/hatchling/hatchling.env"]),
            args(&["windows-seal", "on"]),
            args(&["windows-seal", "off"]),
            args(&["windows-seal", "status"]),
            args(&["voice", "on"]),
            args(&["voice", "off"]),
            args(&["voice", "status"]),
            args(&[SKILL_CELL_SUBCOMMAND]),
            args(&[SPEECH_CELL_SUBCOMMAND, "/spec"]),
            args(&[ROOM_MOUNT_SUBCOMMAND]),
            args(&[AGENT_RUN_SUBCOMMAND, "/spec"]),
            args(&[BROWSER_DIGEST_SUBCOMMAND, "/opt/chrome/chrome"]),
        ] {
            assert!(valid_args(&given), "{given:?}");
        }
        assert!(valid_args(&args(&["vault-audit", "log", "0"])));
        assert!(valid_args(&args(&[
            "vault-audit",
            "log",
            &usize::MAX.to_string()
        ])));
        for count in ["--unknown", "-1", "", "184467440737095516160"] {
            assert!(!valid_args(&args(&["vault-audit", "log", count])));
        }
        for action in [
            "init",
            "enroll-totp",
            "enroll-keys",
            "use-file-tier",
            "backup-codes",
            "add-key",
            "remove-key",
            "label-key",
        ] {
            assert!(valid_args(&args(&["vault-keyring", action])));
        }
        for given in [
            args(&["bogus"]),
            args(&[BROWSER_DIGEST_SUBCOMMAND]),
            args(&[BROWSER_DIGEST_SUBCOMMAND, "/a", "/b"]),
            args(&["migrate-vault", "extra"]),
            args(&["rekey-vault", "/new.key", "extra"]),
            args(&["vault-keyring"]),
            args(&["vault-keyring", "bogus"]),
            args(&["redactions", "bogus"]),
            args(&["redactions", "override", "id", "--bogus"]),
            args(&["vault-audit", "stats"]),
            args(&["secret"]),
            args(&["secret", "add"]),
            args(&["secret", "list"]),
            args(&["secret", "add", "a", "b", "c"]),
            args(&["clean", "--force"]),
            args(&["clean", "--dry-run", "extra"]),
            args(&["room-disk"]),
            args(&["room-disk", "open"]),
            args(&["room-disk", "close", "extra"]),
            args(&["room-disk", "grow"]),
            args(&["room-disk", "grow", "20G", "extra"]),
            args(&["doctor", "--env"]),
            args(&["windows-seal"]),
            args(&["windows-seal", "maybe"]),
            args(&["windows-seal", "on", "off"]),
            args(&["voice"]),
            args(&["voice", "maybe"]),
            args(&["voice", "on", "off"]),
            args(&["doctor", "--fix"]),
            args(&["doctor", "--env", "/a", "/b"]),
            args(&[SKILL_CELL_SUBCOMMAND, "/spec", "extra"]),
            args(&[SPEECH_CELL_SUBCOMMAND, "/spec", "extra"]),
        ] {
            assert!(!valid_args(&given), "{given:?}");
        }
    }

    #[test]
    fn run_still_reports_missing_configuration() {
        assert!(run(&[]).is_err());
    }
}
