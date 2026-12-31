//! `doctor`: what stands between this machine and a working Hatchling,
//! each problem with its fix (WO-033).
//!
//! A first start fails on a handful of things: a setting that doesn't
//! parse, the agent's program missing, a kernel or `AppArmor` that won't
//! let the broker make a cell, a model server that isn't running or
//! hasn't the model named. The broker reports each as it meets it, one
//! at a time and in its own words; `doctor` checks them all at once and
//! says what to do about each.
//!
//! It reads the broker's settings from the environment, or, when the
//! environment holds none, from the service's file
//! ([`SERVICE_SETTINGS`]), which is root's: run it with `sudo` there. It
//! changes nothing. It takes no lock (a broker starting meanwhile must
//! not find one held), and writes only its cell probe's staging directory,
//! which it removes. It asks for no secret and doesn't open the vault; of
//! its keyring it reads how the vault opens. By then its memory is its own:
//! it's closed ([`hatchling_sys::set_not_dumpable`]) once the cell probe is
//! done, which needs it open. Its only connections are to the
//! model's address, and only to one in plain HTTP: a hosted model's key
//! is the vault's, and `doctor` doesn't ask for it. It asks the server
//! for its list of models, and Ollama for the window it gives the model
//! once that's loaded ([`crate::model_window`]).

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use hatchling_core::PeerUid;
use hatchling_isolation::{CellIdentity, Mapping};

use crate::Config;
use crate::environment as env;
use crate::room_launch::RoomMissing;
use crate::site_blocks::LastRead;
use crate::wsl_held::Held;

mod ideas;
mod stores;
#[allow(
    clippy::redundant_pub_crate,
    reason = "read by `windows-seal` too; `pub` would trip `unreachable_pub`"
)]
pub(crate) mod wsl_seal;

/// How the cell probe's staging directory is named, before its random
/// part.
const STAGE_PREFIX: &str = "hatchling-doctor-cell-";

/// The service's settings, as `scripts/install.sh` writes them.
pub const SERVICE_SETTINGS: &str = "/etc/hatchling/hatchling.env";

/// How long the model's server has to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// How long it has to answer, once connected.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The most of its answer read: a list of models is far smaller.
const MAX_ANSWER: u64 = 4 << 20;

/// How many of a server's models a problem names.
const MODELS_SHOWN: usize = 8;

/// What one check found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Finding {
    /// Nothing wrong, and what it saw.
    Fine(String),
    /// Something that stops Hatchling working, and how to fix it.
    Problem {
        /// What is wrong.
        what: String,
        /// What to do about it.
        fix: String,
    },
    /// Not checked, and why.
    Unchecked(String),
    /// Something of the owner's that waits for them. Hatchling works, so it's
    /// no problem: one would stop an update, which runs doctor first.
    Waits {
        /// What waits.
        what: String,
        /// What to do about it.
        fix: String,
    },
    /// Worth knowing, and not a problem: Hatchling works without it.
    Note {
        /// What there is to know.
        what: String,
        /// What to do, if it's wanted.
        fix: String,
    },
}

impl Finding {
    fn problem(what: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::Problem {
            what: what.into(),
            fix: fix.into(),
        }
    }
}

/// Where the settings came from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// The process's environment.
    Environment,
    /// A settings file, in systemd's `EnvironmentFile` form.
    File(PathBuf),
}

/// Runs `doctor` with `args`, the arguments after its name: none, or
/// `--env <file>`. Exits 0 when it found nothing wrong, 1 otherwise.
#[must_use]
pub fn doctor_main(args: &[String]) -> ExitCode {
    doctor_closing(args, hatchling_sys::set_not_dumpable)
}

/// [`doctor_main`], with `close` what keeps this process's memory to itself.
fn doctor_closing(
    args: &[String],
    close: impl FnOnce() -> Result<(), hatchling_sys::Error>,
) -> ExitCode {
    let environment_set = crate::service_settings::environment_set();
    let source = source(args, environment_set, Path::new(SERVICE_SETTINGS));
    if source == Source::Environment && !environment_set {
        let finding = Finding::problem(
            format!("none: the environment has none, and there is no {SERVICE_SETTINGS}"),
            "Install Hatchling as a service (docs/install.md), or set them as the README's quickstart does.",
        );
        return report("the environment", &[("settings", finding)]);
    }
    // The settings as one map, from either: the environment's as it is
    // now (the variables that aren't text can't be settings).
    let (label, settings) = match &source {
        Source::Environment => (
            String::from("the environment"),
            std::env::vars_os()
                .filter_map(|(key, value)| {
                    Some((key.into_string().ok()?, value.into_string().ok()?))
                })
                .collect::<BTreeMap<String, String>>(),
        ),
        // As the broker would read it: its runner's own, and nobody else's
        // to change.
        Source::File(path) => {
            match crate::service_settings::read_trusted(path, hatchling_sys::euid()) {
                Ok(settings) => (path.display().to_string(), settings),
                Err(unread) => {
                    let finding = Finding::problem(unread.what, unread.fix);
                    return report(&path.display().to_string(), &[("settings", finding)]);
                }
            }
        }
    };
    let lookup = |key: &str| settings.get(key).cloned();
    report(&label, &checked(&lookup, &source, check_cells, close))
}

/// What doctor finds with the settings in `lookup`, from `source`, in the
/// order it's printed.
///
/// `cells` tries a cell first: without root, the kernel lets nobody write
/// the id maps of a closed process's child. Then `close` keeps this
/// process's memory to itself, before anything else is looked at. Where it
/// can't, the vault's keyring isn't read, and the rest is checked all the
/// same.
fn checked(
    lookup: &dyn Fn(&str) -> Option<String>,
    source: &Source,
    cells: impl FnOnce(&dyn Fn(&str) -> Option<String>) -> Finding,
    close: impl FnOnce() -> Result<(), hatchling_sys::Error>,
) -> Vec<(&'static str, Finding)> {
    let cells = cells(lookup);
    let closed = close();
    let service = matches!(source, Source::File(path) if path == Path::new(SERVICE_SETTINGS));
    let cgroup = lookup(env::HATCHLING_CELL_CGROUP.name).or_else(|| service_cell_cgroup(systemctl));
    let checks = [
        ("settings", check_settings(lookup)),
        (
            "agent program",
            check_program(lookup(env::HATCHLING_AGENT_BIN.name).as_deref()),
        ),
        ("cells", cells),
        ("cell limits", check_cell_limits(cgroup.as_deref())),
        (
            "browser",
            browser_said(
                is_set(lookup(env::HATCHLING_BROWSER.name)),
                cgroup.is_some(),
                cfg!(target_arch = "x86_64"),
            ),
        ),
        (
            "voice",
            check_voice(lookup, cgroup.as_deref().map(Path::new)),
        ),
        ("agent uid", nobody_said(lookup)),
        ("model", model_checked(lookup)),
        ("other model", check_other(lookup)),
        ("model servers", check_servers(lookup)),
        ("egress", check_egress(lookup)),
        ("vault", vault_once_closed(closed, lookup)),
        ("stores", check_stores(lookup)),
        (
            "confinement",
            confinement_said(hatchling_sys::landlock::landlock_abi()),
        ),
        (
            "users",
            users_said(service, hatchling_sys::euid(), &|name| {
                hatchling_sys::subid::local_account(name).map_err(|e| e.to_string())
            }),
        ),
        ("output gate", output_gate_said(lookup)),
        ("decisions", decisions_said(lookup)),
        ("schedules", check_held(lookup)),
        ("blocked sites", check_blocked(lookup)),
        ("side chats", check_side_chats(lookup)),
        ("ideas", ideas::check(lookup)),
        ("room disk", check_room_disk(lookup)),
        ("the Room", check_room(cgroup.is_some())),
        ("windows seal", wsl_seal::check()),
        (
            "keep running",
            keep_running_said(
                crate::windows_setup::installed(),
                crate::windows_setup::keep_running(Path::new(crate::windows_setup::KEEP_RUNNING)),
                crate::wsl_held::held_open(under_wsl()),
            ),
        ),
        ("memory", check_memory(crate::model_window::memory())),
    ];
    let app = app_said(lookup, hatchling_sys::uid(), source).map(|found| ("the app", found));
    checks.into_iter().chain(app).collect()
}

/// [`check_vault`], once this process's memory is its own, which `closed`
/// says; where it isn't, nothing of the vault is read.
fn vault_once_closed(
    closed: Result<(), hatchling_sys::Error>,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Finding {
    match closed {
        Ok(()) => check_vault(lookup, &Machine::here()),
        Err(source) => Finding::Unchecked(format!(
            "doctor can't keep its memory to itself, so it didn't read the keyring: {source}"
        )),
    }
}

/// Where to read the settings: the file `--env` names; else the
/// environment, when it holds any; else the service's file, when there
/// is one.
fn source(args: &[String], environment_set: bool, service: &Path) -> Source {
    match args {
        [flag, file] if flag == "--env" => Source::File(PathBuf::from(file)),
        _ if environment_set || !service.exists() => Source::Environment,
        _ => Source::File(service.to_path_buf()),
    }
}

/// The settings in `text`, in systemd's `EnvironmentFile` form: a
/// `KEY=VALUE` a line, `#` and `;` lines comments, a value's surrounding
/// quotes not part of it.
pub(crate) fn parse_settings(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| {
            let value = value.trim();
            let unquoted = ['"', '\'']
                .into_iter()
                .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
                .unwrap_or(value);
            (key.trim().to_owned(), unquoted.to_owned())
        })
        .collect()
}

/// Whether the settings parse as the broker parses them.
fn check_settings(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    match Config::parse(lookup) {
        Ok(_) => Finding::Fine(String::from("they parse")),
        Err(err) => Finding::problem(
            err.to_string(),
            "Correct it: `hatchling-broker --help` describes every setting.",
        ),
    }
}

/// Whether the other model's server, when the operator set one up, is one
/// the app can switch to: egress grants it to runs, and to the chat, and
/// allows it.
fn check_other(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let set = |key: &str| lookup(key).filter(|value| !value.trim().is_empty());
    let (Some(endpoint), Some(name)) = (
        set(env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name),
        set(env::HATCHLING_SCHEDULER_MODEL_OTHER_NAME.name),
    ) else {
        return Finding::Fine(String::from(
            "none set up: `use-hosted` or `use-local` keeps the server it switches from, to switch back to in the app",
        ));
    };
    let Some(destination) = crate::model_choice::destination(&endpoint) else {
        return Finding::problem(
            format!("can't read {endpoint} as a model's address"),
            "Set HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT to an https:// API's base, or http://localhost:<port>/<path>.",
        );
    };
    if let Some(what) = unusable(&endpoint) {
        let what = format!("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT: {what}");
        return address_said(what, &endpoint, in_use(lookup).as_deref());
    }
    let server = [(name.as_str(), endpoint.as_str())];
    if !granted_to_both(lookup, &destination) {
        return Finding::problem(
            format!(
                "{name} at {endpoint} is set up, but egress doesn't grant {destination}: the app can't switch to it"
            ),
            format!(
                "Switch to it once with `use-hosted`/`use-local`, which grants it; or add {destination} to HATCHLING_EGRESS_GRANTS, and egress:{destination} to HATCHLING_API_GRANTS. {}",
                then_list(lookup, &server)
            ),
        );
    }
    unlisted(lookup, &server, in_use(lookup).as_deref()).unwrap_or_else(|| {
        Finding::Fine(format!(
            "{name} at {endpoint}: switch to it in the app, under Settings, General, Model"
        ))
    })
}

/// What's said of those of `servers`, each its name and address, that the
/// allowlist doesn't have: egress refuses them, whatever it grants. None
/// when it has each. It's a problem for the server `in_use` alone: chats
/// work without any other, so it's no reason to stop an update.
fn unlisted(
    lookup: &dyn Fn(&str) -> Option<String>,
    servers: &[(&str, &str)],
    in_use: Option<&str>,
) -> Option<Finding> {
    let list = lookup(env::HATCHLING_EGRESS_ALLOWLIST.name).unwrap_or_default();
    // A public source is a page to read, and never a model's server.
    let has = |destination: &str| {
        list.split(',')
            .map(str::trim)
            .filter(|entry| !entry.starts_with("public:"))
            .any(|entry| crate::model_switch::allowed(entry) == destination)
    };
    let left: Vec<(String, &str)> = servers
        .iter()
        .filter_map(|(name, endpoint)| {
            let destination = crate::model_choice::destination(endpoint)?;
            (!has(&destination)).then(|| (format!("{name} ({destination})"), *endpoint))
        })
        .collect();
    let named: Vec<&str> = left.iter().map(|(named, _)| named.as_str()).collect();
    let what = format!(
        "egress refuses {}: not in HATCHLING_EGRESS_ALLOWLIST, so no run can use it",
        named.join(", ")
    );
    let fix = String::from(LIST_ADDRESS);
    if left.is_empty() {
        None
    } else if left.iter().any(|(_, endpoint)| in_use == Some(*endpoint)) {
        Some(Finding::Problem { what, fix })
    } else {
        Some(Finding::Note {
            what: format!("{what}. It isn't the server in use"),
            fix,
        })
    }
}

/// What follows the grants for `servers`: the allowlist, for one it doesn't
/// have, and the restart. One it has is left as it's written there.
fn then_list(lookup: &dyn Fn(&str) -> Option<String>, servers: &[(&str, &str)]) -> &'static str {
    if unlisted(lookup, servers, None).is_some() {
        LIST_ADDRESS
    } else {
        "Then `sudo systemctl restart hatchling`."
    }
}

/// Whether egress grants `destination` to runs, and to the chat when
/// there is one: where a model the owner may switch to must be reached.
fn granted_to_both(lookup: &dyn Fn(&str) -> Option<String>, destination: &str) -> bool {
    let set = |key: &str| lookup(key).filter(|value| !value.trim().is_empty());
    let listed = |key: &str, item: &str| {
        set(key).is_some_and(|list| list.split(',').map(str::trim).any(|entry| entry == item))
    };
    let chat = set(env::HATCHLING_API_GRANTS.name).is_some_and(|grants| {
        grants
            .split(',')
            .map(str::trim)
            .any(|grant| grant == "channel-send:local")
    });
    listed(env::HATCHLING_EGRESS_GRANTS.name, destination)
        && (!chat
            || listed(
                env::HATCHLING_API_GRANTS.name,
                &format!("egress:{destination}"),
            ))
}

/// Whether the model servers set up in `HATCHLING_SCHEDULER_MODEL_SERVERS`
/// read, and egress grants and allows each, so the owner can switch to it.
fn check_servers(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let servers = match crate::model_servers::load(
        lookup(env::HATCHLING_SCHEDULER_MODEL_SERVERS.name).as_deref(),
    ) {
        Ok(servers) => servers,
        Err(error) => {
            return Finding::problem(
                error.to_string(),
                "Correct the file it names, or take it out: `hatchling-broker --help` describes HATCHLING_SCHEDULER_MODEL_SERVERS.",
            );
        }
    };
    if servers.is_empty() {
        return Finding::Fine(String::from("none set up"));
    }
    let in_use = in_use(lookup);
    let mut addresses = servers.iter().filter_map(|server| {
        let what = format!("{}: {}", server.label, unusable(&server.endpoint)?);
        Some(address_said(what, &server.endpoint, in_use.as_deref()))
    });
    let first = addresses.next();
    if let Some(problem) = first
        .iter()
        .cloned()
        .chain(addresses)
        .find(|said| matches!(said, Finding::Problem { .. }))
    {
        return problem;
    }
    let usable: Vec<(&str, &str)> = servers
        .iter()
        .map(|server| (server.label.as_str(), server.endpoint.as_str()))
        .filter(|(_, endpoint)| unusable(endpoint).is_none())
        .collect();
    let (ungranted, refused): (Vec<String>, Vec<(&str, &str)>) = usable
        .iter()
        .filter_map(|server| {
            let destination = crate::model_choice::destination(server.1)?;
            (!granted_to_both(lookup, &destination))
                .then(|| (format!("{} ({destination})", server.0), *server))
        })
        .unzip();
    let unlisted = unlisted(lookup, &usable, in_use.as_deref());
    if ungranted.is_empty() {
        // A problem before a note, and an address before the allowlist.
        let (problem, note): (Vec<Finding>, Vec<Finding>) = first
            .into_iter()
            .chain(unlisted)
            .partition(|said| matches!(said, Finding::Problem { .. }));
        if let Some(said) = problem.into_iter().chain(note).next() {
            return said;
        }
        let names: Vec<&str> = servers.iter().map(|server| server.label.as_str()).collect();
        return Finding::Fine(format!("{}: egress grants each", names.join(", ")));
    }
    Finding::problem(
        format!(
            "egress doesn't grant {}: the owner can't switch to it",
            ungranted.join(", ")
        ),
        format!(
            "Add each host:port to HATCHLING_EGRESS_GRANTS, and egress:<host:port> to HATCHLING_API_GRANTS. {}",
            then_list(lookup, &refused)
        ),
    )
}

/// What [`check_vault`] looks at on this machine, apart from the settings.
struct Machine {
    /// The security keys visible here, by hidraw node.
    keys: Vec<String>,
    /// Whether this is WSL, where a key must be attached to be seen.
    wsl: bool,
}

impl Machine {
    fn here() -> Self {
        Self {
            keys: hatchling_fido2::linux::Hidraw::new(Box::new(|| None))
                .nodes()
                .unwrap_or_default(),
            wsl: under_wsl(),
        }
    }
}

/// Whether this runs in WSL: its kernel says Microsoft.
pub(crate) fn under_wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|release| wsl_kernel(&release))
}

/// Whether the kernel `release` is WSL's, Microsoft's own.
pub(crate) fn wsl_kernel(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

/// `HATCHLING_CELL_CGROUP` in a unit's `Environment=`, which is where the
/// service's cgroup drop-in sets it: it isn't in the settings file.
fn cell_cgroup_in(environment: &str) -> Option<String> {
    environment
        .split_whitespace()
        .find_map(|setting| setting.strip_prefix("HATCHLING_CELL_CGROUP="))
        .map(str::to_owned)
}

/// The cgroup the service's unit gives its cells, if it does: `ask` asks
/// systemd ([`systemctl`]).
pub(crate) fn service_cell_cgroup(ask: impl FnOnce(&[&str]) -> Option<Vec<u8>>) -> Option<String> {
    let shown = ask(&["show", "hatchling", "-p", "Environment", "--value"])?;
    cell_cgroup_in(&String::from_utf8_lossy(&shown))
}

/// What `systemctl` printed for `arguments`, if it ended well in time.
pub(crate) fn systemctl(arguments: &[&str]) -> Option<Vec<u8>> {
    answered("systemctl", arguments, ANSWER_WITHIN)
}

/// What's wrong with the delegated cgroup at `parent`, if anything, and
/// the fix: a broker that can't bound its cells stops at once, so this is
/// worth saying before it's started, and before anyone unlocks it.
///
/// It's what can be seen without changing anything
/// ([`hatchling_sys::cgroup::delegation_problem`]). The service's cgroup
/// isn't there before the service's first start, nor between the starts
/// of one that keeps stopping, so one that isn't there is judged by the
/// tree it will be made in. One that holds another distro's Hatchling is
/// that one's, and nothing done here gives it back.
pub(crate) fn cell_limits_problem(parent: Option<&str>) -> Option<(String, &'static str)> {
    let parent = parent?;
    if another_here(Path::new(parent)) {
        return Some((String::from(ANOTHER_HERE), ANOTHER_HERE_FIX));
    }
    hatchling_sys::cgroup::delegation_problem(Path::new(parent))
        .map(|problem| cell_limits_said(parent, &problem))
}

/// Whether the service's cgroup at `parent` holds a process of another
/// distro's (#1099): every WSL distro shares one cgroup tree, so their
/// services have the same cgroup, and the kernel shows this distro a
/// process it has no number for as 0. The root of the tree is everyone's,
/// and has no `cgroup.events`.
fn another_here(parent: &Path) -> bool {
    if !parent.join("cgroup.events").is_file() {
        return false;
    }
    let mut left = vec![parent.to_path_buf()];
    while let Some(dir) = left.pop() {
        let held = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
        if held.lines().any(|pid| pid == "0") {
            return true;
        }
        left.extend(
            std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.path()),
        );
    }
    false
}

/// What's wrong where [`another_here`], and what to do.
const ANOTHER_HERE: &str = "another Hatchling is running on this machine, most likely in another WSL distro, and two can't run at once: this one won't start, or its cells won't";
const ANOTHER_HERE_FIX: &str =
    "Stop that one, then run `sudo systemctl restart hatchling` here. Or use that one.";

/// What became of the delegated cgroup, looked at by something that may
/// put it right ([`cell_limits_restored`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellLimits {
    /// Nothing is wrong, or cells aren't given a cgroup at all.
    Fine,
    /// It was short of these controllers, and has them back.
    Restored(Vec<&'static str>),
    /// Something is wrong still: what, and the fix.
    Problem(String, &'static str),
}

/// [`cell_limits_problem`], as what became of it: only looked at, and
/// nothing put right.
pub(crate) fn cell_limits_seen(parent: Option<&str>) -> CellLimits {
    cell_limits_problem(parent).map_or(CellLimits::Fine, |(what, fix)| {
        CellLimits::Problem(what, fix)
    })
}

/// How often the cgroup is looked at again once systemd was asked to
/// apply the unit's settings, and how long between: systemd may do it a
/// moment after it says it will.
const REAPPLIED_LOOKS: u32 = 20;
const REAPPLIED_PAUSE: Duration = Duration::from_millis(100);

/// [`cell_limits_problem`], having first put right what can be.
///
/// A service's cgroup that is there, and short of a controller its tree
/// offers, was left so by something outside Hatchling: under WSL, another
/// distro starting does it, since every distro shares one cgroup tree.
/// The unit asks for those controllers itself, so having systemd apply
/// its settings again gives them back, and nothing is restarted.
///
/// `unlock` calls this, at its owner's word, and the service itself as it
/// starts ([`cell_limits_at_start`]), both as root. `doctor` only looks. A
/// cgroup that another Hatchling holds isn't touched: systemd here would
/// take that one's controllers.
pub(crate) fn cell_limits_restored(parent: Option<&str>) -> CellLimits {
    let Some(parent) = parent else {
        return CellLimits::Fine;
    };
    if another_here(Path::new(parent)) {
        return CellLimits::Problem(String::from(ANOTHER_HERE), ANOTHER_HERE_FIX);
    }
    let look = || hatchling_sys::cgroup::delegation_problem(Path::new(parent));
    let (left, back) = restored(
        look(),
        || {
            ran("systemctl", "daemon-reload");
        },
        || {
            settled(
                look,
                || std::thread::sleep(REAPPLIED_PAUSE),
                REAPPLIED_LOOKS,
            )
        },
    );
    became(parent, left, back)
}

/// The service's cgroup put right as it starts, where that can be, and
/// said in its log. After Windows restarts, the distros start in any order:
/// one that came first has taken the controller already, and without this
/// the service would stop at every start until its owner ran a command.
///
/// Only as root (`uid` 0), which the service starts as, and only where
/// something is wrong with the cgroup its own unit gives it: any other isn't
/// systemd's to give back. What can't be put right is said with its fix, and
/// the spawner stops the broker over it once the vault is open.
pub(crate) fn cell_limits_at_start(parent: Option<&str>, uid: u32) {
    if uid == 0 {
        started_with(&right_at_start(
            cell_limits_seen(parent),
            parent,
            || service_cell_cgroup(systemctl),
            || cell_limits_restored(parent),
        ));
    }
}

/// What becomes of the limits `seen` as the broker starts: `restored`, where
/// something is wrong with them and `parent` is the cgroup the service's
/// unit gives (`own`).
fn right_at_start(
    seen: CellLimits,
    parent: Option<&str>,
    own: impl FnOnce() -> Option<String>,
    restored: impl FnOnce() -> CellLimits,
) -> CellLimits {
    if matches!(seen, CellLimits::Problem(..)) && own().as_deref() == parent {
        restored()
    } else {
        seen
    }
}

/// Says in the log what became of the cell limits at a start.
fn started_with(limits: &CellLimits) {
    match limits {
        CellLimits::Fine => {}
        CellLimits::Restored(controllers) => tracing::info!(
            controllers = %controllers.join(", "),
            "the service's cgroup had lost a controller cells need, and has it back"
        ),
        CellLimits::Problem(what, fix) => tracing::error!("cells can't be limited: {what}. {fix}"),
    }
}

/// What became of the cgroup at `parent`: `left` is what is wrong with
/// it still, and `back` the controllers it was given back.
fn became(
    parent: &str,
    left: Option<hatchling_sys::cgroup::DelegationProblem>,
    back: Vec<&'static str>,
) -> CellLimits {
    match left {
        Some(problem) => {
            let (what, fix) = cell_limits_said(parent, &problem);
            CellLimits::Problem(what, fix)
        }
        None if back.is_empty() => CellLimits::Fine,
        None => CellLimits::Restored(back),
    }
}

/// What is left wrong of `first` once what can be put right has been, and
/// the controllers that were given back.
///
/// Only a cgroup that is there and lacks a controller is tried: `reapply`
/// has systemd apply the unit's settings again, and `again` looks after
/// it, however that ended: a systemd that's slow to say so may do it yet.
/// Any other problem is left as it was found, and nothing is run.
fn restored(
    first: Option<hatchling_sys::cgroup::DelegationProblem>,
    reapply: impl FnOnce(),
    again: impl FnOnce() -> Option<hatchling_sys::cgroup::DelegationProblem>,
) -> (
    Option<hatchling_sys::cgroup::DelegationProblem>,
    Vec<&'static str>,
) {
    use hatchling_sys::cgroup::DelegationProblem;
    match first {
        Some(DelegationProblem::ParentLacks(missing)) => {
            reapply();
            match again() {
                None => (None, missing),
                still => (still, Vec::new()),
            }
        }
        other => (other, Vec::new()),
    }
}

/// Looks up to `looks` times, pausing between two looks, until nothing
/// is wrong: what the last look found.
fn settled<P>(
    mut look: impl FnMut() -> Option<P>,
    mut pause: impl FnMut(),
    looks: u32,
) -> Option<P> {
    let mut found = look();
    for _ in 1..looks {
        if found.is_none() {
            break;
        }
        pause();
        found = look();
    }
    found
}

/// How long a program asked here may take. A systemd that doesn't answer
/// must not hold up the service's start, which nobody could unlock then.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// How long between two looks at whether it's done.
const ANSWER_PAUSE: Duration = Duration::from_millis(20);

/// Runs `program` with the one argument, and says whether it ended well.
fn ran(program: &str, argument: &str) -> bool {
    answered(program, &[argument], ANSWER_WITHIN).is_some()
}

/// What `program` printed, if it ended well `within` that time: a few lines,
/// as one that prints more than a pipe holds never ends. Not done by then, it
/// is ended.
fn answered(program: &str, arguments: &[&str], within: Duration) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut child = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let begun = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if begun.elapsed() < within => std::thread::sleep(ANSWER_PAUSE),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut said = Vec::new();
    child.stdout.take()?.read_to_end(&mut said).ok()?;
    status.success().then_some(said)
}

/// What's said of `problem` with the cell cgroup at `parent`, and the fix.
fn cell_limits_said(
    parent: &str,
    problem: &hatchling_sys::cgroup::DelegationProblem,
) -> (String, &'static str) {
    use hatchling_sys::cgroup::DelegationProblem;
    match problem {
        DelegationProblem::ParentLacks(missing) => (
            format!(
                "the service's cgroup has no {} controller, and cells won't run without one",
                missing.join(", ")
            ),
            CELL_LIMITS_FIX,
        ),
        DelegationProblem::TreeLacks(missing) => (
            format!(
                "this machine's cgroups offer no {} controller, so cells can't have a cgroup of their own, and with HATCHLING_CELL_CGROUP set the broker stops at every start",
                missing.join(", ")
            ),
            NO_CONTROLLERS_FIX,
        ),
        DelegationProblem::NotCgroup2 => (
            format!(
                "HATCHLING_CELL_CGROUP ({parent}) isn't in a cgroup v2 tree, and the broker stops at every start"
            ),
            NOT_A_CGROUP_FIX,
        ),
    }
}

/// How to get the controllers back: a reload has systemd apply them again.
pub(crate) const CELL_LIMITS_FIX: &str =
    "Run `sudo systemctl daemon-reload`, then `sudo systemctl restart hatchling`.";

/// What to do on a machine whose cgroups offer no controller cells need.
const NO_CONTROLLERS_FIX: &str = "Run the installer again: on a machine like this it holds cells by process limits alone, and says so. Or do it by hand: remove /etc/systemd/system/hatchling.service.d/cgroup.conf, then `sudo systemctl daemon-reload` and `sudo systemctl restart hatchling`.";

/// What to do about a cell cgroup that isn't one.
const NOT_A_CGROUP_FIX: &str = "Set it to the service's own cgroup under /sys/fs/cgroup, or unset it to hold cells by process limits alone (README, Cell limits).";

/// What doctor says of cells with no cgroup of their own: it works, and
/// it's weaker, so it's said as something to know.
const PROCESS_LIMITS: &str = "cells are held by process limits alone (HATCHLING_CELL_CGROUP isn't set): nothing bounds a cell's memory or CPU as a whole, a cell that ends isn't killed as one, and the agent's computer (the Room) and its browser can't run, as each needs a cgroup";

/// How to give cells a cgroup, where the machine can.
const PROCESS_LIMITS_FIX: &str = "where this machine's cgroups offer the pids, memory and cpu controllers (`cat /sys/fs/cgroup/cgroup.controllers`), run the installer again, or see the README's Cell limits";

/// Whether cells can be bounded as the settings say.
fn check_cell_limits(parent: Option<&str>) -> Finding {
    cell_limits_found(
        parent.map(|parent| hatchling_sys::cgroup::held_together(Path::new(parent))),
        cell_limits_problem(parent),
    )
}

/// What doctor finds of cell limits, and the `problem` with them. `together`
/// is the memory all cells are held to, where they have a cgroup: nothing
/// says it before Hatchling's first start.
fn cell_limits_found(
    together: Option<hatchling_sys::cgroup::Together>,
    problem: Option<(String, &'static str)>,
) -> Finding {
    use hatchling_sys::cgroup::Together;
    match (together, problem) {
        (_, Some((what, fix))) => Finding::problem(what, fix),
        (Some(Together::NotYet), None) => {
            Finding::Fine(String::from("each cell has its own cgroup"))
        }
        (Some(Together::Held(bytes)), None) => Finding::Fine(format!(
            "each cell has its own cgroup, and all of them together hold at most {} of memory",
            crate::model_window::gigabytes(bytes)
        )),
        (Some(Together::Unlimited), None) => Finding::Fine(String::from(
            "each cell has its own cgroup, with no limit on the memory of all of them together (HATCHLING_ALL_CELLS_MAX_MEMORY)",
        )),
        (None, None) => Finding::Note {
            what: String::from(PROCESS_LIMITS),
            fix: String::from(PROCESS_LIMITS_FIX),
        },
    }
}

/// Whether the Room can start here, for cells with a `cgroup` or without.
fn check_room(cgroup: bool) -> Finding {
    room_image_said(crate::room_launch::missing_here(cgroup))
}

/// What doctor says of the agent's computer: whether it can start here, and
/// what's `missing` if it can't. Read, never started.
fn room_image_said(missing: Option<RoomMissing>) -> Finding {
    missing.map_or_else(
        || {
            Finding::Fine(String::from(
                "its image is installed: it starts when a run asks for it. If the app says it isn't on, restart Hatchling: it looks as it starts",
            ))
        },
        |missing| Finding::Note {
            what: format!(
                "the agent's computer (the Room) can't start here: {}",
                missing.said()
            ),
            fix: String::from(missing.fix()),
        },
    )
}

/// What doctor says of Windows keeping Hatchling running (WO-054): WSL
/// stops the distro soon after its last window closes, and background work
/// with it, unless the Startup shortcut holds it up. Off Windows, the
/// service keeps the broker up.
///
/// `held` is what's seen in WSL of what holds it open now (#1575): an install
/// made by hand has no shortcut of Setup's, and a restart of WSL ends what
/// the shortcut held until the next login.
fn keep_running_said(windows: bool, on: Option<bool>, held: Held) -> Finding {
    match (windows, on) {
        (false, _) => match held {
            Held::NotWsl => Finding::Unchecked(String::from(
                "not a Windows install: the broker's service keeps it running",
            )),
            Held::Open => Finding::Fine(String::from(
                "something in Windows, a window or a shortcut, holds this Linux open now: Hatchling runs as long as that does",
            )),
            Held::WindowOnly => Finding::Note {
                what: String::from(NOTHING_HOLDS),
                fix: String::from(HOLD_FIX),
            },
            Held::Unseen => Finding::Unchecked(String::from(
                "this wasn't run from a Windows window, so it can't tell whether Windows keeps this Linux open (docs/install.md, “Keep it running on Windows”)",
            )),
        },
        (true, Some(true)) if held == Held::WindowOnly => Finding::Note {
            what: String::from(
                "on, but nothing holds it now, as after a restart of WSL: Hatchling stops soon after its last window closes",
            ),
            fix: String::from("Open Hatchling from the Start menu: that holds it again"),
        },
        (true, Some(true)) => Finding::Fine(String::from(
            "on: Windows keeps Hatchling running while you're logged in, so background work wakes on time",
        )),
        (true, Some(false)) => Finding::Note {
            what: String::from(
                "off: Hatchling stops soon after its last window closes, so background work runs only while it's open",
            ),
            fix: String::from(KEEP_RUNNING_FIX),
        },
        (true, None) => Finding::Note {
            what: String::from("Windows hasn't said whether it keeps Hatchling running"),
            fix: String::from("Open Hatchling from the Start menu: it says, each time"),
        },
    }
}

/// That an install made by hand in WSL stops with this window (#1575).
pub(crate) const NOTHING_HOLDS: &str = "nothing but this window keeps this Linux open: Windows closes it soon after, Hatchling stops with it, and a vault that a security key or a code opens is locked again";

/// How the owner keeps such an install running.
pub(crate) const HOLD_FIX: &str = "To keep it running, add the shortcut in docs/install.md, “Keep it running on Windows”. If you have it, start it again: a restart of WSL ends it";

/// How the owner turns keeping Hatchling running on.
const KEEP_RUNNING_FIX: &str =
    "Run Hatchling Setup again, and keep “Keep Hatchling running while I'm logged in” ticked";

/// What the owner can do about a vault anyone with the disk can open.
const WEAKER_VAULT_FIX: &str =
    "Protect it with a security key: it can't be opened without one (docs/security-keys.md)";

/// What doctor says of the agent's browser: off, in a cell of its own, or
/// set where it can't start: on a machine its filter wasn't `tried` on, or with
/// cells held by process limits alone.
fn browser_said(set: bool, cgroup: bool, tried: bool) -> Finding {
    match (set, cgroup) {
        (true, _) if !tried => Finding::problem(
            "HATCHLING_BROWSER is set, but the agent's browser runs on x86_64 machines only, and this isn't one",
            "Take HATCHLING_BROWSER and the settings that go with it out of the configuration: the rest of the agent works here",
        ),
        (false, _) => Finding::Fine(String::from(
            "off: the agent has no browser (HATCHLING_BROWSER isn't set)",
        )),
        (true, false) => Finding::problem(
            "HATCHLING_BROWSER is set, but cells are held by process limits alone: the agent's browser can't start without a cgroup",
            PROCESS_LIMITS_FIX,
        ),
        (true, true) => Finding::Fine(String::from(
            "in a cell of its own, reaching only the sites its session holds, through the broker's proxy",
        )),
    }
}

/// How calls stand here, for cells with a `cgroup` or without. The setting is
/// read by what the broker reads it with, so it's refused here when it is there.
fn check_voice(lookup: &dyn Fn(&str) -> Option<String>, cgroup: Option<&Path>) -> Finding {
    use crate::{speech_cell, speech_cell::speech_program, speech_files};
    voice_said(
        speech_program(lookup).map_err(|error| error.to_string()),
        speech_files::all_there(speech_cell::models(), &speech_files::MODELS),
        cgroup.map(bounds_swap),
    )
}

/// Whether a cell's group in `cgroup` can be kept out of swap, as a call's are:
/// this kernel bounds swap wherever it bounds memory, or nowhere. One that isn't
/// there yet, or bounds no memory, says nothing of it.
fn bounds_swap(cgroup: &Path) -> bool {
    !cgroup.join("memory.max").exists() || cgroup.join("memory.swap.max").exists()
}

/// Whether there's a file at `path` that can be run.
pub(crate) fn is_program(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

/// What doctor says of calls: off, for want of the `program` that hears and
/// speaks or of its `models`; set so that the broker won't start; or on. Of the
/// cells' `cgroup`, if they have one, whether it bounds swap. The models go by
/// their sizes here: `voice status` reads them whole.
fn voice_said(
    program: Result<Option<PathBuf>, String>,
    models: bool,
    cgroup: Option<bool>,
) -> Finding {
    match program {
        Err(why) => Finding::problem(
            format!("{why}: Hatchling won't start"),
            "Set HATCHLING_SPEECH to the program's absolute path, or leave it empty: the rest works without calls",
        ),
        Ok(None) => Finding::Fine(String::from(
            "off: this install can't make calls (HATCHLING_SPEECH isn't set)",
        )),
        Ok(Some(_)) if cgroup.is_none() => Finding::Fine(String::from(
            "off: a call's cells need a cgroup, and cells here are held by process limits alone",
        )),
        Ok(Some(_)) if cgroup == Some(false) => Finding::Fine(String::from(
            "off: this kernel can't keep a call's cells out of swap (their cgroup has no memory.swap.max), so none is started",
        )),
        Ok(Some(program)) if !is_program(&program) => Finding::Note {
            what: format!("off: {} isn't there, or isn't a program", program.display()),
            fix: String::from(
                "To talk with Hatchling, install hatchling-speech there, or set HATCHLING_SPEECH to where it is",
            ),
        },
        Ok(Some(_)) if !models => Finding::Note {
            what: String::from("off: the speech models aren't here, or not all of them"),
            fix: String::from("To talk with Hatchling, fetch them: sudo hatchling-broker voice on"),
        },
        Ok(Some(_)) => Finding::Fine(String::from(
            "on: what hears a call and what speaks run in cells of their own, which can reach nothing",
        )),
    }
}

/// What doctor says of the agent's uid: one `nobody` shares with every
/// process running as nobody only where the operator accepted that.
fn nobody_said(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    match crate::api_auth::flag(
        lookup(env::HATCHLING_AGENT_ALLOW_NOBODY.name).as_deref(),
        "HATCHLING_AGENT_ALLOW_NOBODY",
    ) {
        Ok(false) => Finding::Fine(String::from("nobody isn't accepted as the agent's uid")),
        Ok(true) => Finding::Note {
            what: String::from(
                "HATCHLING_AGENT_ALLOW_NOBODY accepts nobody (65534) as the agent's uid: any process running as nobody could act as the agent",
            ),
            fix: String::from(
                "Give cells a uid of their own (HATCHLING_AGENT_UID), and unset HATCHLING_AGENT_ALLOW_NOBODY",
            ),
        },
        Err(_) => Finding::Unchecked(String::from("its setting doesn't parse (see settings)")),
    }
}

/// What a kernel without Landlock leaves the broker's own file access.
const NO_LANDLOCK: &str = "this kernel has no Landlock: the broker's own file access isn't confined, and a compromised broker reaches every file its user can";

/// What doctor says of the broker's own confinement, with the kernel's
/// Landlock `abi`, if it has one.
fn confinement_said(abi: Option<u32>) -> Finding {
    abi.map_or_else(
        || Finding::Note {
            what: String::from(NO_LANDLOCK),
            fix: String::from(
                "Use a kernel with Landlock on (Linux 5.13 or later; `cat /sys/kernel/security/lsm` lists landlock)",
            ),
        },
        |abi| Finding::Fine(format!("Landlock (ABI {abi}) confines the broker's own file access")),
    )
}

/// Whether a setting is set: given, and not blank.
fn is_set(value: Option<String>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}

/// The system users a broker run as root gives its parts, each a user of
/// its own (WO-017), with the part each is for.
const SERVICE_USERS: [(&str, &str); 3] = [
    (
        crate::broker_user::BROKER_USER,
        "the broker's, once started",
    ),
    (crate::keeper::KEEPER_USER, "the vault keeper's"),
    (
        crate::egress_authority::EGRESS_USER,
        "the egress authority's",
    ),
];

/// A local account's uid and gid by its name: none when there's no such
/// account, or why it couldn't be looked up.
type Account<'a> = dyn Fn(&str) -> Result<Option<(u32, u32)>, String> + 'a;

/// What doctor says of who the Keeper and the Broker run as: a user of
/// their own each, as the `service` or run as root (`euid` 0), so each of
/// [`SERVICE_USERS`] must be an `account` that isn't root (WO-033);
/// otherwise the owner's own.
fn users_said(service: bool, euid: u32, account: &Account<'_>) -> Finding {
    if service || euid == 0 {
        let wrong: Vec<String> = SERVICE_USERS
            .iter()
            .filter_map(|(name, part)| match account(name) {
                Ok(Some((0, _))) => Some(format!("{name}, {part} user, is root")),
                Ok(Some(_)) => None,
                Ok(None) => Some(format!("there's no {name}, {part} user")),
                Err(why) => Some(format!("{name} couldn't be looked up: {why}")),
            })
            .collect();
        if !wrong.is_empty() {
            return Finding::Problem {
                what: format!("{}: the broker won't start without it", wrong.join("; ")),
                fix: String::from(
                    "Each is a system user of its own. `sudo systemd-sysusers` makes them from /etc/sysusers.d/hatchling.conf, which the installer put there; or run the README's `useradd` line for each",
                ),
            };
        }
        Finding::Fine(String::from(
            "the Keeper and the Broker each run as a user of their own",
        ))
    } else {
        Finding::Note {
            what: String::from(
                "run by hand, not as root: the Keeper and the Broker run as your own user, so neither is kept apart from you or from each other",
            ),
            fix: String::from(
                "Install Hatchling as a service (docs/install.md), or run it as root, which gives each a user of its own",
            ),
        }
    }
}

/// What doctor says of the output gate: where the owner's keys and passwords
/// are, and what the agent's replies are checked for all the same.
fn output_gate_said(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let Ok(config) = Config::parse(lookup) else {
        return Finding::Unchecked(String::from("the settings don't parse (see settings)"));
    };
    let Ok(gate) = crate::output_gate::RedactionConfig::parse(&config, lookup) else {
        return Finding::Unchecked(String::from("its settings don't parse (see settings)"));
    };
    if !gate.enabled {
        return Finding::Note {
            what: String::from(
                "the agent's replies aren't checked before they go (HATCHLING_OUTPUT_GATE=off)",
            ),
            fix: String::from("Unset HATCHLING_OUTPUT_GATE, or set it to on"),
        };
    }
    let off: Vec<&str> = [
        (
            gate.builtins.secrets,
            "what a cell was given or stored under an older version",
        ),
        (gate.builtins.private_keys, "private keys"),
    ]
    .into_iter()
    .filter(|(on, _)| !on)
    .map(|(_, what)| what)
    .collect();
    if off.is_empty() {
        Finding::Fine(String::from(
            "your API keys and saved passwords are in the vault, which no cell can read; the agent's replies are checked all the same for private keys and for what a cell was given or stored under an older version",
        ))
    } else {
        Finding::Note {
            what: format!(
                "the agent's replies aren't checked for {} (HATCHLING_REDACTION_BUILTINS)",
                off.join(" or ")
            ),
            fix: String::from("Unset HATCHLING_REDACTION_BUILTINS to check for both"),
        }
    }
}

/// What doctor says of the app, or `None` where none is set up: what of its
/// settings, from `source`, the broker that `uid` runs won't start with, its owner being the
/// agent's own user among it (#1333), or the owner's grants it hasn't been
/// given (#1295). The app acts as the owner only with every grant the owner
/// holds, so one left out takes nearly all of it away. That can be meant, so
/// it's no problem.
fn app_said(lookup: &dyn Fn(&str) -> Option<String>, uid: u32, source: &Source) -> Option<Finding> {
    let Ok(config) = Config::parse(lookup) else {
        let any = [env::HATCHLING_API_SOCKET, env::HATCHLING_UI_SOCKET]
            .iter()
            .any(|socket| is_set(lookup(socket.name)));
        return any
            .then(|| Finding::Unchecked(String::from("the settings don't parse (see settings)")));
    };
    // As the broker reads them as it starts: one it refuses stops it, with
    // an app or without.
    let app = crate::api_auth::ApiConfig::parse(&config, lookup).and_then(|app| {
        app.check_sockets()?;
        if app.socket.is_some() {
            let owner = match source {
                // Its runner's own, or root's: who runs this runs it.
                Source::Environment => crate::owner::of_shell(&|key| lookup(key), uid)?,
                Source::File(_) => crate::owner::of_service(&|key| lookup(key), uid)?,
            };
            crate::api::refuse_the_agents(&config, PeerUid::from_kernel(owner))?;
        }
        Ok(app)
    });
    let given = match app {
        Ok(app) if app.socket.is_none() => return None,
        Ok(app) => app.grants,
        Err(error) => {
            return Some(Finding::problem(
                format!("Hatchling won't start: {error}"),
                "Correct it: `hatchling-broker --help` describes every setting.",
            ));
        }
    };
    let held = crate::schedule_ops::held_grants(&config);
    let left: Vec<String> = held
        .difference(&given)
        .map(hatchling_core::subagent::grant_label)
        .collect();
    if left.is_empty() {
        return Some(Finding::Fine(String::from(
            "it's given every grant you hold, so it can act as you",
        )));
    }
    let left = left.join(",");
    let can = if given.is_empty() {
        "It's given none at all, so it refuses everything you do in it"
    } else {
        "It acts as you only with all of them, so it won't send a message, decide a request, or open your memory, goals or settings"
    };
    Some(Finding::Note {
        what: format!("it isn't given these grants you hold: {left}. {can}"),
        fix: String::from(
            "To let it, add them to HATCHLING_API_GRANTS, with a comma between, and restart Hatchling. The agent has them too in the runs your messages start",
        ),
    })
}

/// What doctor says of the owner's decisions: kept where the scheduler is
/// on, and not otherwise.
fn decisions_said(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    if is_set(lookup(env::HATCHLING_SCHEDULER_DIR.name)) {
        Finding::Fine(String::from(
            "your decisions on the agent's requests are kept, and listed after a restart",
        ))
    } else {
        Finding::Note {
            what: String::from(
                "your decisions on the agent's requests aren't kept: the scheduler is off (HATCHLING_SCHEDULER_DIR isn't set), so the approvals history is empty after a restart",
            ),
            fix: String::from("Set HATCHLING_SCHEDULER_DIR (docs/install.md)"),
        }
    }
}

/// Whether the broker could read the list of the owner's side chats when it
/// last started (WO-078). The main chat works without it, so it's no problem
/// that would stop an update.
fn check_side_chats(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let root = lookup(env::HATCHLING_SCHEDULER_DIR.name).filter(|root| !root.trim().is_empty());
    let Some(root) = root.filter(|_| is_set(lookup(env::HATCHLING_CONVERSATION_DIR.name))) else {
        return Finding::Fine(String::from(
            "no conversation is kept: there's the main chat",
        ));
    };
    let dir = crate::config::owner_dir_of(Path::new(&root));
    match crate::conversation_store::side::unread_in(&dir) {
        Ok(false) => Finding::Fine(String::from("the list of them reads")),
        Ok(true) => Finding::Waits {
            what: String::from(
                "the list of your side chats can't be read: none is shown, opened or deleted, and nothing of theirs was removed. The main chat works",
            ),
            fix: String::from(
                "The service's log says why (journalctl -u hatchling). If the disk was at fault, mend it and restart the service. A damaged list doesn't mend itself: if you have a backup, `hatchling-broker restore <backup>` puts back your side chats as they were then, and the rest of what's in it",
            ),
        },
        Err(error) => Finding::Unchecked(format!(
            "whether the list of them reads isn't known: {error}"
        )),
    }
}

/// Whether schedules are held for the owner, on the disk as it is.
fn check_held(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    held_there(lookup, &hatchling_sys::is_read_only)
}

/// Whether schedules are held for the owner, as the broker last kept it.
/// `read_only` is whether the disk a path is on can't be written: one that
/// turned so keeps an old count, which may say none is (#1293).
fn held_there(
    lookup: &dyn Fn(&str) -> Option<String>,
    read_only: &dyn Fn(&Path) -> bool,
) -> Finding {
    let Some(root) =
        lookup(env::HATCHLING_SCHEDULER_DIR.name).filter(|root| !root.trim().is_empty())
    else {
        return Finding::Fine(String::from("scheduling is off"));
    };
    let dir = crate::config::owner_dir_of(Path::new(&root));
    if read_only(&dir) {
        return Finding::Waits {
            what: String::from(
                "none of your schedules runs, and what starts on an event may not either: the disk Hatchling saves to is read-only",
            ),
            fix: String::from(
                "Mount it to write again. One that turned read-only by itself may be failing: the system's log says why (journalctl -k)",
            ),
        };
    }
    held_said(crate::held_notice::kept_in(&dir))
}

/// Whether the broker could read which sites the owner blocked (WO-077), as
/// it last kept it: the list is sealed, and doctor holds no key.
fn check_blocked(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let set = |name: &str| lookup(name).filter(|value| !value.trim().is_empty());
    let Some(store) = set(env::HATCHLING_WEB_GRANTS_DIR.name) else {
        return Finding::Fine(String::from("none: no store is given for them"));
    };
    let Some(root) = set(env::HATCHLING_SCHEDULER_DIR.name) else {
        return Finding::Unchecked(String::from(
            "whether the list reads: with scheduling off, the service's log alone says (journalctl -u hatchling)",
        ));
    };
    let dir = crate::config::owner_dir_of(Path::new(&root));
    match crate::site_blocks::last_read_in(&dir) {
        Ok(LastRead::Fine) => Finding::Fine(String::from("the list reads")),
        Ok(LastRead::NeverKept) => Finding::Waits {
            what: String::from(
                "no site is blocked, but the store for them can't be opened, so none can be",
            ),
            fix: format!(
                "What you allowed for 24 hours or always is kept there too, so Hatchling asks for each site. The service's log says why (journalctl -u hatchling). If you have a backup, `hatchling-broker restore <backup>`, run as root, puts back all that's in it, as it was then, but the agent may ask you again for a site you'd allowed. Without one, move all that's in {store} elsewhere, its hidden files too, and run `sudo systemctl restart hatchling`: it starts with an empty one. It's tried again at the next visit, or when you open the app"
            ),
        },
        Ok(LastRead::Damaged) => Finding::Waits {
            what: String::from(
                "the agent can't open any site: Hatchling can't read which ones you blocked",
            ),
            fix: format!(
                "The service's log says why (journalctl -u hatchling). If you have a backup, `hatchling-broker restore <backup>`, run as root, puts back all that's in it, as it was then, the sites you'd blocked by then too, but none of those it allowed: the agent asks you for each. Without one, delete the file {store}/blocked: that lifts every block, so block those sites again in the app. It's read again at the next visit, or when you open the app"
            ),
        },
        Err(error) => Finding::Unchecked(format!("whether the list reads: {error}")),
    }
}

/// What doctor says of `waiting`, how much does, or why that isn't known.
fn held_said(waiting: std::io::Result<crate::held_notice::Count>) -> Finding {
    match waiting {
        Ok(count) if count.stuck && count.hooks_unread => Finding::Waits {
            what: String::from(
                "none of your schedules runs, and nothing that starts on an event does: Hatchling can't read them, or can't save to them",
            ),
            fix: String::from(
                "The service's log says why, for each (journalctl -u hatchling). A full or read-only disk: make room, or mount it to write. A damaged record: the log says which, and `hatchling-broker schedule remove <id>`, run as yourself, removes it alone. If the log names none, and you have a backup, `hatchling-broker restore <backup>`, run as root, puts back all that's in it, as it was then. If Hatchling doesn't start, the log says what to do first",
            ),
        },
        Ok(count) if count.stuck => Finding::Waits {
            what: String::from(
                "none of your schedules runs, and what starts on an event may not either: Hatchling can't read them, or can't save to them",
            ),
            fix: String::from(
                "The service's log says why (journalctl -u hatchling). A full or read-only disk: make room, or mount it to write. A damaged record: the log says which schedule and the command that removes it alone, for you to run as yourself. If you have a backup from when that schedule could still be read, `hatchling-broker restore <backup>`, run as root, brings it back instead, and everything else in the backup with it, as it was then. If Hatchling doesn't start, the log says what to do first",
            ),
        },
        Ok(count) if count.hooks_unread => Finding::Waits {
            what: format!(
                "nothing that starts on an event runs: Hatchling can't read what's set to. Besides that, {} on hold, and {} can't run yet",
                count.held, count.left
            ),
            fix: String::from(
                "The service's log says which and why (journalctl -u hatchling). A damaged record doesn't mend itself: `hatchling-broker schedule remove <id>`, run as yourself, removes it alone. If the log names none, and you have a backup, `hatchling-broker restore <backup>`, run as root, puts back all that's in it, as it was then. What's on hold is on the Schedule tab in the app, and in `hatchling-broker schedule list`, run as yourself",
            ),
        },
        Ok(count) if count.left > 0 => Finding::Waits {
            what: format!(
                "{} can't run yet: Hatchling was restarted during a run, and can't save that. {} on hold",
                count.left,
                match count.held {
                    0 => String::from("None is"),
                    1 => String::from("1 more is"),
                    held => format!("{held} more are"),
                }
            ),
            fix: String::from(
                "It tries again every minute. The service's log says which and why (journalctl -u hatchling). If the disk is nearly full, make room. If it goes on, `hatchling-broker schedule remove <id>` removes one. `hatchling-broker schedule list` says what's on hold and how to let it go. Run both as yourself",
            ),
        },
        Ok(crate::held_notice::Count { held: 0, .. }) => {
            Finding::Fine(String::from("none is on hold"))
        }
        Ok(count) => Finding::Waits {
            what: format!("{} on hold: not running until you look", count.held),
            fix: String::from(
                "Open the Schedule tab in the app: Needs you says why, and what you can do about each. Without the app, `hatchling-broker schedule list`, run as yourself, names them and says how",
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Finding::Unchecked(String::from(
                "not known: the broker says a minute after it starts. If it started before that, a full disk is the usual reason, and its log says (journalctl -u hatchling)",
            ))
        }
        Err(error) => Finding::Unchecked(format!("whether any is on hold doesn't read: {error}")),
    }
}

/// How the vault opens, and whether that needs the owner after a restart:
/// its key file does it by itself; a code or a security key needs them
/// (`sudo hatchling-broker unlock`). A vault waiting for that now is the
/// problem to fix.
fn check_vault(lookup: &dyn Fn(&str) -> Option<String>, machine: &Machine) -> Finding {
    let Ok(keyring) = crate::vault_keyring::KeyringConfig::parse(lookup) else {
        return Finding::Unchecked(String::from(
            "the keyring's settings don't parse (see settings)",
        ));
    };
    let Some(path) = keyring.keyring.as_deref() else {
        return Finding::Note {
            what: String::from(
                "opens with its key file, by itself after a restart: anyone with this disk can open it",
            ),
            fix: String::from(WEAKER_VAULT_FIX),
        };
    };
    // Run as root, the keyring is the keeper's user's: read as theirs,
    // and nothing is made or given to anyone.
    if let (Ok(Some((uid, _))), Some(dir)) = (crate::keeper::keeper_user(), path.parent()) {
        let _ = hatchling_vault::act_for(uid, &[dir]);
    }
    if !path.exists() {
        return unmade_keyring(path);
    }
    let ring = match hatchling_vault::Keyring::load(path) {
        Ok(ring) => ring,
        Err(error) => {
            return Finding::problem(
                format!("the keyring at {} doesn't load: {error}", path.display()),
                "Check HATCHLING_VAULT_KEYRING names the keyring, and that it's the vault keeper's (docs/security-keys.md).",
            );
        }
    };
    let waiting = Config::parse(lookup)
        .is_ok_and(|config| crate::unlock_relay::socket_path(&config.vault).exists());
    let found = vault_said(ring.tier(), ring.hardware_keys().len(), machine, waiting);
    match found {
        Finding::Fine(said) if crate::key_setup::codes_unconfirmed(path) => Finding::Fine(format!(
            "{said}. Your backup codes were never confirmed saved: vault-keyring setup makes a fresh set"
        )),
        other @ (Finding::Fine(_)
        | Finding::Problem { .. }
        | Finding::Unchecked(_)
        | Finding::Waits { .. }
        | Finding::Note { .. }) => other,
    }
}

/// The stores' directories (WO-038): each as its reader takes it, or
/// named with the commands that put it right.
fn check_stores(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    check_stores_as(lookup, hatchling_sys::euid())
}

/// [`check_stores`], run by `euid`.
fn check_stores_as(lookup: &dyn Fn(&str) -> Option<String>, euid: u32) -> Finding {
    let Ok(config) = Config::parse(lookup) else {
        return Finding::Unchecked(String::from("the settings don't parse (see settings)"));
    };
    let keyring = crate::vault_keyring::KeyringConfig::parse(lookup)
        .ok()
        .and_then(|keyring| keyring.keyring);
    let dirs = stores::store_dirs(&config, keyring.as_deref(), lookup);
    stores::said(&stores::check(&dirs, stores::owner(euid)), euid == 0)
}

/// What doctor says where the settings name a keyring at `path` and none
/// is there: a setup that was cut short before it made one. The keeper
/// stops at every start until it's finished.
fn unmade_keyring(path: &Path) -> Finding {
    Finding::problem(
        format!(
            "the settings name a keyring at {}, and none is there: a setup stopped before it made one, so Hatchling can't start",
            path.display()
        ),
        "Run `sudo hatchling-broker vault-keyring setup`: it carries on from where it stopped.",
    )
}

/// What doctor says of a vault at `tier` with `enrolled` security keys,
/// on `machine`, `waiting` to be unlocked or not.
fn vault_said(
    tier: hatchling_vault::Tier,
    enrolled: usize,
    machine: &Machine,
    waiting: bool,
) -> Finding {
    use hatchling_vault::Tier;
    if waiting {
        let fix = match (tier, machine.keys.is_empty(), machine.wsl) {
            (Tier::HardwareKey, true, true) => {
                "Attach your security key to WSL (in PowerShell: usbipd attach --wsl --busid <id>), then run `sudo hatchling-broker unlock` and touch it. A backup code works too."
            }
            (Tier::HardwareKey, _, _) => {
                "Run `sudo hatchling-broker unlock`, and touch your security key when it flashes. A backup code works too."
            }
            _ => {
                "Run `sudo hatchling-broker unlock`, with a current code from your authenticator app."
            }
        };
        return Finding::problem(
            "locked: it started with nobody to unlock it, and waits for you",
            fix,
        );
    }
    match tier {
        Tier::File => Finding::Note {
            what: String::from(
                "a keyring at the file tier: it opens by itself after a restart, and anyone with this disk can open it",
            ),
            fix: String::from(WEAKER_VAULT_FIX),
        },
        Tier::Totp => Finding::Note {
            what: String::from(
                "opens with a code from your authenticator app: after each restart, `sudo hatchling-broker unlock`. What makes the codes is on this disk, so anyone with this disk can open it",
            ),
            fix: String::from(WEAKER_VAULT_FIX),
        },
        Tier::HardwareKey => {
            let mut said = format!(
                "opens with {enrolled} security key{}: after each restart, `sudo hatchling-broker unlock` and a touch",
                if enrolled == 1 { "" } else { "s" }
            );
            if enrolled == 1 {
                said.push_str(". Only one key: add a second (vault-keyring add-key) and keep your backup codes, so losing it doesn't lock you out");
            }
            if machine.keys.is_empty() {
                said.push_str(if machine.wsl {
                    ". None is visible here now: in WSL, attach it with usbipd to unlock"
                } else {
                    ". None is plugged in now: plug one in to unlock"
                });
            }
            Finding::Fine(said)
        }
    }
}

/// The room disk (0.9): whether this machine can have one, and how it is.
fn check_room_disk(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let Ok(disk) = crate::room_disk::RoomDisk::parse(lookup) else {
        return Finding::problem(
            "its settings don't parse",
            "Check HATCHLING_ROOM_DISK_DIR and HATCHLING_ROOM_DISK_SIZE (hatchling-broker --help).",
        );
    };
    let waiting = Config::parse(lookup)
        .is_ok_and(|config| crate::unlock_relay::socket_path(&config.vault).exists());
    room_said(&RoomFacts::here(&disk, waiting))
}

/// What [`check_room_disk`] looks at on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RoomFacts {
    /// Whether doctor runs as root, where the room disk can be looked at.
    root: bool,
    /// cryptsetup's version, or why it can't be run.
    cryptsetup: Result<String, String>,
    /// What the kernel has of what the room disk needs.
    kernel: Kernel,
    /// How the room disk is, as root.
    status: Option<Result<crate::room_disk::RoomDiskStatus, String>>,
    /// The size a grow under way is growing the room disk to, as root.
    growing: Option<u64>,
    /// Whether the vault waits, locked, to be unlocked.
    waiting: bool,
}

impl RoomFacts {
    /// The facts here, of `disk`, with the vault `waiting` or not.
    fn here(disk: &crate::room_disk::RoomDisk, waiting: bool) -> Self {
        let root = hatchling_sys::euid() == 0;
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        let modules = Path::new("/lib/modules").join(release.trim());
        let (status, growing) = kept_of(root.then(|| crate::room_disk::looked_at(disk)));
        Self {
            root,
            cryptsetup: crate::room_disk::cryptsetup_version(disk),
            kernel: Kernel {
                mapper: Path::new("/dev/mapper/control").exists(),
                loop_control: Path::new("/dev/loop-control").exists(),
                dm_crypt: kernel_has_dm_crypt(Path::new("/sys/module/dm_crypt"), &modules),
            },
            status,
            growing,
            waiting,
        }
    }
}

/// The room disk's status, as root, or why there's none, and a grow under
/// way: what doctor keeps of [`crate::room_disk::looked_at`]'s answer
/// (`looked`, none unless it runs as root).
fn kept_of(
    looked: Option<Result<(crate::room_disk::RoomDiskStatus, Option<u64>), String>>,
) -> (
    Option<Result<crate::room_disk::RoomDiskStatus, String>>,
    Option<u64>,
) {
    match looked {
        None => (None, None),
        Some(Ok((status, growing))) => (Some(Ok(status)), growing),
        Some(Err(why)) => (Some(Err(why)), None),
    }
}

/// What the kernel has of what the room disk needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kernel {
    /// Whether `/dev/mapper/control` is there: device-mapper.
    mapper: bool,
    /// Whether `/dev/loop-control` is there: loop devices.
    loop_control: bool,
    /// Whether the kernel has `dm_crypt`, loaded or to load.
    dm_crypt: bool,
}

/// Whether the kernel has `dm_crypt`: loaded (`loaded`, its `/sys/module`
/// entry), or a module or built in, as `modules` (its `/lib/modules/<release>`)
/// lists it.
fn kernel_has_dm_crypt(loaded: &Path, modules: &Path) -> bool {
    let listed = |file: &str| {
        std::fs::read_to_string(modules.join(file)).is_ok_and(|text| text.contains("dm-crypt.ko"))
    };
    loaded.exists() || listed("modules.dep") || listed("modules.builtin")
}

/// Bytes, as a person reads them.
fn bytes_said(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        format!("{}.{} GiB", bytes / GIB, (bytes % GIB) * 10 / GIB)
    } else {
        format!("{} MiB", bytes / MIB)
    }
}

/// What doctor says of the room disk, from `facts`. Off is a note, not a
/// problem: Hatchling works without the agent's computer. Open while the
/// vault is locked is a problem: a locked install mustn't hold it open. In
/// use by another process is fine, and not looked at: the agent's computer
/// has its disk while it runs. In use while the vault is locked is a
/// problem: it can't be seen to be closed.
fn room_said(facts: &RoomFacts) -> Finding {
    use crate::room_disk::RoomDiskState;
    let off = |what: String, fix: &str| Finding::Note {
        what: format!("the agent's computer is off here: {what}"),
        fix: fix.to_owned(),
    };
    let version = match &facts.cryptsetup {
        Ok(version) => version.clone(),
        Err(why) => {
            return off(
                format!("no cryptsetup to encrypt its disk ({why})"),
                "sudo apt-get install cryptsetup-bin, then sudo systemctl restart hatchling",
            );
        }
    };
    if !facts.kernel.mapper || !facts.kernel.dm_crypt {
        return off(
            String::from("this kernel has no device-mapper or no dm_crypt"),
            "a kernel with dm_crypt (Ubuntu's and WSL's have it)",
        );
    }
    if !facts.kernel.loop_control {
        return off(
            String::from("this kernel has no loop devices"),
            "a kernel with loop devices (Ubuntu's and WSL's have them)",
        );
    }
    let Some(status) = &facts.status else {
        return Finding::Unchecked(format!(
            "{version}; the room disk is root's: run doctor with sudo to see it"
        ));
    };
    let status = match status {
        Ok(status) => status,
        // The agent's computer has its disk for as long as it runs, and
        // maintenance has it while it works: the disk can't be looked at
        // from here, and nothing is wrong with it. With the vault locked
        // nothing should have it, and that it is closed can't be seen.
        Err(why) if why.starts_with(crate::room_disk::IN_USE) => {
            if facts.waiting {
                return Finding::problem(
                    "the room disk is in use while the vault is locked, so it can't be seen to be closed",
                    "End any hatchling-broker command still running, then run doctor again; if none is, sudo systemctl restart hatchling.",
                );
            }
            return Finding::Fine(format!(
                "{version}; in use now, by the agent's computer or by maintenance, so it isn't looked at"
            ));
        }
        Err(why) => {
            return Finding::problem(
                format!("the room disk can't be used: {why}"),
                "Check HATCHLING_ROOM_DISK_DIR names a directory of root's alone, apart from Hatchling's other state.",
            );
        }
    };
    if facts.waiting && matches!(status.state, RoomDiskState::Open | RoomDiskState::Mapped) {
        let how = if status.state == RoomDiskState::Open {
            "open"
        } else {
            "unlocked, though not mounted,"
        };
        return Finding::problem(
            format!(
                "the room disk is {how} while the vault is locked, so a disk taken now could read it"
            ),
            "sudo hatchling-broker room-disk close",
        );
    }
    room_numbers_said(&version, status, facts.growing)
}

/// What doctor says of a room disk that's fine to look at, `status`, with
/// cryptsetup's `version` and a grow under way (`growing`): its state, its
/// size, what it holds, what it takes below and what's free there.
fn room_numbers_said(
    version: &str,
    status: &crate::room_disk::RoomDiskStatus,
    growing: Option<u64>,
) -> Finding {
    use crate::room_disk::RoomDiskState;
    let state = match status.state {
        RoomDiskState::Absent => "none made yet",
        RoomDiskState::Closed => "made, closed",
        RoomDiskState::Mapped => "unlocked but not mounted: it couldn't be closed",
        RoomDiskState::Open => "open",
    };
    let size = if status.state == RoomDiskState::Absent {
        format!("it's made at {}", bytes_said(status.cap))
    } else {
        bytes_said(status.cap)
    };
    let holds = status
        .used
        .zip(status.free)
        .map_or_else(String::new, |(used, free)| {
            format!(
                ", holding {} with {} free",
                bytes_said(used),
                bytes_said(free)
            )
        });
    let takes = status.on_disk.map_or_else(String::new, |bytes| {
        format!(", taking {} of the disk below", bytes_said(bytes))
    });
    let said = format!("{version}; {state}; {size}{holds}{takes}");
    let on_disk = status.on_disk.unwrap_or(0);
    if let Some(free) = status
        .host_free
        .filter(|&free| free < status.cap.saturating_sub(on_disk))
    {
        return Finding::Note {
            what: format!(
                "{said}; only {} free below, less than it can grow to, and writes in it fail when that runs out",
                bytes_said(free)
            ),
            fix: String::from(
                "free some space, or set HATCHLING_ROOM_DISK_SIZE smaller before the room disk is made",
            ),
        };
    }
    let said = match status.host_free {
        Some(free) => format!("{said}; {} free below", bytes_said(free)),
        None => said,
    };
    room_grow_said(said, status, growing)
}

/// The end of what doctor says of a room disk that's there, `said` so far:
/// a grow under way (`growing`), or too little free in it, with how to
/// grow it.
fn room_grow_said(
    said: String,
    status: &crate::room_disk::RoomDiskStatus,
    growing: Option<u64>,
) -> Finding {
    use crate::room_disk::RoomDiskState;
    if let Some(to) = growing {
        // Open, the open's grow didn't finish: a finished one takes its
        // mark away.
        if status.state == RoomDiskState::Open {
            return Finding::Note {
                what: format!(
                    "{said}; its grow to {} didn't finish, so its file system is the size it was",
                    bytes_said(to)
                ),
                fix: String::from(
                    "sudo systemctl restart hatchling tries again; journalctl -u hatchling says why it didn't",
                ),
            };
        }
        return Finding::Fine(format!(
            "{said}; growing to {}, which finishes when Hatchling starts",
            bytes_said(to)
        ));
    }
    if status.free.is_some_and(|free| free < status.cap / 10) {
        return Finding::Note {
            what: format!(
                "{said}; less than a tenth of it is free, and the agent's writes in it fail when it's full"
            ),
            fix: String::from(
                "grow it (docs/storage.md): sudo systemctl stop hatchling, sudo hatchling-broker room-disk grow <size>, sudo systemctl start hatchling",
            ),
        };
    }
    Finding::Fine(said)
}

/// Whether `bin`, the agent's program, is a program.
fn check_program(bin: Option<&str>) -> Finding {
    let Some(bin) = bin else {
        return Finding::problem(
            "HATCHLING_AGENT_BIN isn't set: a cell has no program to run",
            "Set it to the installed hatchling-agent, such as /usr/local/bin/hatchling-agent.",
        );
    };
    match std::fs::metadata(bin) {
        Err(err) => Finding::problem(
            format!("{bin}: {err}"),
            "Install hatchling-agent there, or set HATCHLING_AGENT_BIN to where it is.",
        ),
        Ok(found) if !found.is_file() || found.permissions().mode() & 0o111 == 0 => {
            Finding::problem(
                format!("{bin} isn't a program"),
                "Set HATCHLING_AGENT_BIN to the hatchling-agent program itself.",
            )
        }
        Ok(_) => Finding::Fine(bin.to_owned()),
    }
}

/// Whether this machine lets the broker make a cell, as the settings'
/// cell user.
fn check_cells(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    check_cells_in(lookup, &std::env::temp_dir())
}

/// [`check_cells`], staging the probe in `temp`.
fn check_cells_in(lookup: &dyn Fn(&str) -> Option<String>, temp: &Path) -> Finding {
    let identity = match crate::cell::agent_identity(&lookup) {
        Ok((identity, _)) => identity,
        Err(err) => {
            return Finding::problem(
                format!("the cells' user: {err}"),
                "The README's \"Running without root\" says how cells get a user of their own.",
            );
        }
    };
    // A name nobody can guess, in the shared temp directory: the probe
    // makes it exclusively, so one made there first stops only the probe.
    let stage = match crate::approval::random_hex(STAGE_PREFIX) {
        Ok(name) => temp.join(name),
        Err(err) => {
            return Finding::problem(
                format!("the cell probe can't name its directory: {err}"),
                "Check that /dev/urandom can be read.",
            );
        }
    };
    let probed = probe_cell(&identity, &stage);
    // Made as the cells' user, and empty: what the probe mounted went
    // with its mount namespace.
    let _ = std::fs::remove_dir(&stage);
    match probed {
        Ok(()) => cells_fine(identity.mapping, identity.principal),
        Err((step, errno)) => {
            let (what, fix) = cell_advice(step, errno, Facts::read());
            Finding::problem(what, fix)
        }
    }
}

/// What doctor says of cells that work, mapped as `mapping`, run as
/// `principal`.
fn cells_fine(mapping: Mapping, principal: u32) -> Finding {
    if mapping == Mapping::Subordinate {
        Finding::Fine(String::from(
            "namespaces and the syscall filter work (the range's map helpers aren't tried here)",
        ))
    } else {
        Finding::Fine(format!(
            "a cell runs as uid {principal}, behind its syscall filter"
        ))
    }
}

/// A step of making a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Its user namespace.
    User,
    /// Its id maps, which the broker writes from outside.
    Maps,
    /// Its mount namespace.
    Mount,
    /// Its network namespace.
    Net,
    /// Its IPC namespace.
    Ipc,
    /// Its own root filesystem.
    Root,
    /// Its pid namespace.
    Pid,
    /// None: the probe ended before saying which.
    Ended,
    /// No new privileges, then its syscall filter (WO-037).
    Filter,
}

impl Step {
    const ALL: [Self; 9] = [
        Self::User,
        Self::Maps,
        Self::Mount,
        Self::Net,
        Self::Ipc,
        Self::Root,
        Self::Pid,
        Self::Ended,
        Self::Filter,
    ];

    /// Its code on the probe's socket: 0 is "done".
    const fn code(self) -> u8 {
        match self {
            Self::User => 1,
            Self::Maps => 2,
            Self::Mount => 3,
            Self::Net => 4,
            Self::Ipc => 5,
            Self::Root => 6,
            Self::Pid => 7,
            Self::Ended => 8,
            Self::Filter => 9,
        }
    }

    fn from_code(code: u8) -> Self {
        Self::ALL
            .into_iter()
            .find(|step| step.code() == code)
            .unwrap_or(Self::Ended)
    }
}

/// A step that failed, and its errno when it had one.
type Failed = (Step, Option<i32>);

/// The errno under a `hatchling-sys` error.
fn errno(err: &hatchling_sys::Error) -> Option<i32> {
    std::error::Error::source(err)?
        .downcast_ref::<std::io::Error>()?
        .raw_os_error()
}

/// The errno as a byte for the probe's socket: every errno is under 256.
fn errno_byte(errno: Option<i32>) -> u8 {
    errno
        .and_then(|errno| u8::try_from(errno).ok())
        .unwrap_or(0)
}

/// Makes the environment-dependent half of a cell at `stage`, as the
/// spawn does, in a child that ends with it: a user namespace, its maps
/// written from outside, then the mount, network, IPC and pid
/// namespaces and the cell's own root. The child reports each step's
/// outcome on a socket; where one fails, it says which, and its errno.
///
/// A cell on a subordinate range is mapped by its helpers, which this
/// doesn't run: it maps the caller's own ids instead, to try the rest.
fn probe_cell(identity: &CellIdentity, stage: &Path) -> Result<(), Failed> {
    let (uid, gid) = match identity.mapping {
        Mapping::Direct => (identity.principal, identity.group),
        Mapping::Subordinate => (hatchling_sys::euid(), hatchling_sys::egid()),
    };
    let maps = hatchling_sys::IdMap::new(uid, 1)
        .and_then(|users| Ok((users, hatchling_sys::IdMap::new(gid, 1)?)))
        .map_err(|err| (Step::Maps, errno(&err)))?;
    let (mut ours, mut theirs) =
        UnixStream::pair().map_err(|err| (Step::Ended, err.raw_os_error()))?;
    match hatchling_sys::fork() {
        Ok(hatchling_sys::ForkResult::Child) => {
            drop(ours);
            let outcome = cell_child(&mut theirs, stage);
            let _ = theirs.write_all(&match outcome {
                Ok(()) => [0, 0],
                Err((step, errno)) => [step.code(), errno_byte(errno)],
            });
            hatchling_sys::exit_child(i32::from(outcome.is_err()));
        }
        Ok(hatchling_sys::ForkResult::Parent { child }) => {
            drop(theirs);
            let outcome = cell_parent(&mut ours, child.pid().get(), &maps);
            drop(ours);
            let exited = child.wait_deadline(Duration::from_secs(30));
            match (outcome, exited) {
                (Ok(()), Ok(status)) if hatchling_sys::child_exit_code(status) == 0 => Ok(()),
                (Ok(()), _) => Err((Step::Ended, None)),
                (Err(failed), _) => Err(failed),
            }
        }
        Err(err) => Err((Step::Ended, errno(&err))),
    }
}

/// The probe's side outside the cell: waits for its user namespace,
/// writes its maps, and reads how the rest went.
fn cell_parent(
    socket: &mut UnixStream,
    pid: i32,
    (users, groups): &(hatchling_sys::IdMap, hatchling_sys::IdMap),
) -> Result<(), Failed> {
    let mut said = [0u8; 2];
    socket
        .read_exact(&mut said)
        .map_err(|_| (Step::Ended, None))?;
    let [code, number] = said;
    if code != 0 {
        return Err((Step::from_code(code), Some(i32::from(number))));
    }
    let mapped = hatchling_sys::idmap::write_maps(pid, users, groups);
    let _ = socket.write_all(&[u8::from(mapped.is_ok())]);
    mapped.map_err(|err| (Step::Maps, errno(&err)))?;
    socket
        .read_exact(&mut said)
        .map_err(|_| (Step::Ended, None))?;
    match said {
        [0, _] => Ok(()),
        [code, number] => Err((Step::from_code(code), Some(i32::from(number)))),
    }
}

/// The probe's side in the cell, run in the forked child of a process
/// with one thread.
fn cell_child(socket: &mut UnixStream, stage: &Path) -> Result<(), Failed> {
    hatchling_sys::unshare_user().map_err(|err| (Step::User, errno(&err)))?;
    let mut mapped = [0u8; 1];
    let _ = socket.write_all(&[0, 0]);
    if socket.read_exact(&mut mapped).is_err() || mapped != [1] {
        return Err((Step::Maps, None));
    }
    hatchling_sys::unshare_mount().map_err(|err| (Step::Mount, errno(&err)))?;
    hatchling_sys::unshare_net().map_err(|err| (Step::Net, errno(&err)))?;
    hatchling_sys::unshare_ipc().map_err(|err| (Step::Ipc, errno(&err)))?;
    std::fs::create_dir(stage).map_err(|err| (Step::Root, err.raw_os_error()))?;
    hatchling_sys::MountPlan::new(stage.to_path_buf(), &HashSet::new(), Vec::new())
        .and_then(|plan| plan.apply())
        .map_err(|err| (Step::Root, errno(&err)))?;
    hatchling_sys::unshare_pid().map_err(|err| (Step::Pid, errno(&err)))?;
    // Last, as a cell does: no new privileges, then the agent's own
    // syscall filter, which a kernel without seccomp filtering refuses.
    hatchling_sys::set_no_new_privs().map_err(|err| (Step::Filter, errno(&err)))?;
    let profile = hatchling_sys::seccomp::SeccompProfile::agent()
        .map_err(|err| (Step::Filter, errno(&err)))?;
    hatchling_sys::seccomp::install(&profile).map_err(|err| (Step::Filter, errno(&err)))
}

/// What the kernel's settings say about making a user namespace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Restriction {
    /// Nothing they say stops one.
    #[default]
    None,
    /// `user.max_user_namespaces` is 0: nobody may make one.
    NoneAllowed,
    /// Ubuntu 23.10 and later: an unprivileged program needs an
    /// `AppArmor` profile that allows it.
    AppArmor,
    /// Debian's older kernels: only root may make one.
    RootOnly,
}

/// Who `doctor` runs as, and what the kernel allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Facts {
    /// Whether `doctor` runs as root, as a service's broker does.
    root: bool,
    /// The kernel's restriction, the first of them that holds.
    restriction: Restriction,
}

impl Facts {
    fn read() -> Self {
        let says = |path: &str, value: &str| {
            std::fs::read_to_string(path).is_ok_and(|read| read.trim() == value)
        };
        let restriction = if says("/proc/sys/user/max_user_namespaces", "0") {
            Restriction::NoneAllowed
        } else if says(
            "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
            "1",
        ) {
            Restriction::AppArmor
        } else if says("/proc/sys/kernel/unprivileged_userns_clone", "0") {
            Restriction::RootOnly
        } else {
            Restriction::None
        };
        Self {
            root: hatchling_sys::euid() == 0,
            restriction,
        }
    }
}

/// Run on the host or a VM, where a container's policy is the cause.
const NOT_IN_A_CONTAINER: &str =
    "Usually a container's or a hardened kernel's policy: run Hatchling on the host, or in a VM.";

/// Install as a service, whose broker runs as root.
const AS_A_SERVICE: &str =
    "Install Hatchling as a service (docs/install.md): its broker runs as root";

/// Whether `errno` is a refusal of permission (`EPERM` or `EACCES`).
fn refused_permission(errno: Option<i32>) -> bool {
    errno.is_some_and(|errno| {
        std::io::Error::from_raw_os_error(errno).kind() == std::io::ErrorKind::PermissionDenied
    })
}

/// What went wrong making a cell at `step`, and the fix.
fn cell_advice(step: Step, errno: Option<i32>, facts: Facts) -> (String, String) {
    let because = errno.map_or_else(String::new, |errno| {
        format!(": {}", std::io::Error::from_raw_os_error(errno))
    });
    let refused = |kind: &str| {
        (
            format!(
                "this machine gives a cell its user namespace, but not a {kind} namespace{because}"
            ),
            String::from(NOT_IN_A_CONTAINER),
        )
    };
    match step {
        Step::User if facts.restriction == Restriction::NoneAllowed => (
            String::from("this kernel allows no user namespaces (user.max_user_namespaces is 0)"),
            String::from(
                "Allow them: `sudo sysctl -w user.max_user_namespaces=15000`, and set it in /etc/sysctl.d to keep it.",
            ),
        ),
        // Ubuntu lets the namespace be made, without the capabilities to
        // use it: the refusal comes at whichever step needs one.
        step if !facts.root
            && facts.restriction == Restriction::AppArmor
            && step != Step::Ended
            && step != Step::Filter
            && (step == Step::User || refused_permission(errno)) =>
        {
            (
                String::from(
                    "AppArmor lets a program use a user namespace only with a profile that allows it (Ubuntu 23.10 and later), and the broker has none",
                ),
                format!(
                    "{AS_A_SERVICE}, or give the broker the profile in the README's \"Quickstart without root\"."
                ),
            )
        }
        Step::User if !facts.root && facts.restriction == Restriction::RootOnly => (
            String::from(
                "this kernel lets only root make a user namespace (kernel.unprivileged_userns_clone is 0)",
            ),
            format!(
                "{AS_A_SERVICE}, or allow them: `sudo sysctl -w kernel.unprivileged_userns_clone=1`."
            ),
        ),
        Step::User => (
            format!("this machine refused a cell its user namespace{because}"),
            String::from(NOT_IN_A_CONTAINER),
        ),
        Step::Maps => (
            format!("a cell's user couldn't be mapped into it{because}"),
            String::from(
                "As root, HATCHLING_AGENT_UID names the cells' user (the service's is hatchling-cell); without root, see the README's \"Running without root\".",
            ),
        ),
        Step::Mount => refused("mount"),
        Step::Net => refused("network"),
        Step::Ipc => refused("IPC"),
        Step::Pid => refused("pid"),
        Step::Root => (
            format!("a cell's own root filesystem couldn't be made{because}"),
            String::from(NOT_IN_A_CONTAINER),
        ),
        Step::Filter => (
            format!(
                "a cell couldn't take its syscall filter{because}: without seccomp filtering, no cell starts"
            ),
            String::from(
                "Use a kernel with seccomp filtering on (CONFIG_SECCOMP_FILTER, Linux 3.5 or later): `grep Seccomp /proc/self/status` shows a Seccomp_filters line where it is.",
            ),
        ),
        Step::Ended => (
            format!("the cell probe ended before saying how it went{because}"),
            String::from(
                "Run doctor again. If it says this again, report it with the output of `uname -a`.",
            ),
        ),
    }
}

/// `found`, the model check's finding, with the window the server at
/// `endpoint` gives the model `name` once it found it, when the server
/// says ([`crate::model_window`]).
fn with_window(found: Finding, endpoint: Option<&str>, name: Option<&str>) -> Finding {
    let (Finding::Fine(_), Some((authority, _)), Some(name)) =
        (&found, endpoint.and_then(plain_http), name)
    else {
        return found;
    };
    let loaded = crate::model_window::vouched(
        authority,
        name,
        crate::model_window::loaded_at(authority, name, CONNECT_TIMEOUT, ANSWER_TIMEOUT),
        CONNECT_TIMEOUT,
        ANSWER_TIMEOUT,
    );
    fitted(
        windowed(found, name, loaded.and_then(|loaded| loaded.window)),
        loaded,
    )
}

/// `found`, with how the loaded model fits, as its server says: all on
/// the GPU, or how much runs on the CPU, and what helps. A model on the
/// CPU still works, more slowly: never a problem.
fn fitted(found: Finding, loaded: Option<crate::model_window::Loaded>) -> Finding {
    use crate::model_window::gigabytes;
    let (Finding::Fine(seen), Some(loaded)) = (&found, loaded) else {
        return found;
    };
    if loaded.size == 0 {
        return found;
    }
    if loaded.on_cpu() == 0 {
        return Finding::Fine(format!(
            "{seen}, all on the GPU ({})",
            gigabytes(loaded.size)
        ));
    }
    Finding::Fine(format!(
        "{seen}, {} of its {} on the CPU, more slowly: free the GPU's memory, or give it a smaller window (OLLAMA_CONTEXT_LENGTH={})",
        gigabytes(loaded.on_cpu()),
        gigabytes(loaded.size),
        smaller_window(loaded.window)
    ))
}

/// A smaller window to try for a model that doesn't fit with `window`:
/// the recommended one, when it has more, else half of it, never under
/// the agent's floor.
fn smaller_window(window: Option<u32>) -> u32 {
    match window {
        Some(window) if window > RECOMMENDED_WINDOW => RECOMMENDED_WINDOW,
        Some(window) => (window / 2).max(crate::config::MIN_CONTEXT_WINDOW),
        None => RECOMMENDED_WINDOW / 2,
    }
}

/// The computer's memory: how much is free, and whether that's low.
fn check_memory(memory: Option<(u64, u64)>) -> Finding {
    use crate::model_window::{gigabytes, memory_low};
    let Some((available, total)) = memory else {
        return Finding::Unchecked(String::from("couldn't read /proc/meminfo"));
    };
    let free = format!("{} of {} free", gigabytes(available), gigabytes(total));
    if memory_low(available, total) {
        Finding::Fine(format!(
            "{free}: low. Other programs hold most of it, and Hatchling's answers slow down when it runs out"
        ))
    } else {
        Finding::Fine(free)
    }
}

/// The window Hatchling asks a model's server for.
///
/// Room for the agent's prompt, its tools, a working history and a
/// thinking model's answer. Less works, to the agent's floor, with less
/// of the conversation kept.
pub const RECOMMENDED_WINDOW: u32 = 32_768;

/// `found`, the model `name` found, with `window`, the window its server
/// gives it: one too small for an answer is a problem, and one under
/// [`RECOMMENDED_WINDOW`] says so.
fn windowed(found: Finding, name: &str, window: Option<u32>) -> Finding {
    match (found, window) {
        (_, Some(window)) if window < crate::config::MIN_CONTEXT_WINDOW => Finding::problem(
            format!(
                "the model's server gives {name} a {window}-token window, and one answer can take 6,000 tokens"
            ),
            "Give the model room: for Ollama, set OLLAMA_CONTEXT_LENGTH=32768 (docs/install.md, \"Give the model room\").",
        ),
        (Finding::Fine(seen), Some(window)) if window < RECOMMENDED_WINDOW => {
            Finding::Fine(format!(
                "{seen}, with a {window}-token window ({RECOMMENDED_WINDOW} or more works better)"
            ))
        }
        (Finding::Fine(seen), Some(window)) => {
            Finding::Fine(format!("{seen}, with a {window}-token window"))
        }
        (found, _) => found,
    }
}

/// The authority and path of the plain-HTTP model endpoint `endpoint`:
/// `None` for any other, a hosted one (`https`) among them.
#[must_use]
pub fn plain_http(endpoint: &str) -> Option<(&str, &str)> {
    endpoint
        .strip_prefix("http://")
        .map(|rest| rest.split_once('/').unwrap_or((rest, "")))
        .filter(|(authority, _)| !authority.is_empty() && !authority.contains('@'))
}

/// How an address, or an entry for egress, that names this machine as
/// `127.0.0.1` is put right: [`crate::model_mend`].
const MEND_ADDRESS: &str = "Run `sudo hatchling-broker mend-address`: it writes localhost in place of 127.0.0.1, the same server, says each thing it changes or takes out, and keeps the old file. Then `sudo systemctl restart hatchling`. In settings the service doesn't read, write it so yourself.";

/// How any other address no run can use is put right.
const WRITE_ADDRESS: &str = "Write the API's base: http://localhost:<port>/<path> on this machine, such as http://localhost:11434/v1, or https:// anywhere else (docs/hosted-models.md).";

/// How a server its allowlist doesn't have is put right. One entry that's
/// wrong refuses the whole list, and so does one server listed two ways.
const LIST_ADDRESS: &str = "Add its host:port to HATCHLING_EGRESS_ALLOWLIST: after local: for a server on this machine (local-keyless: when it takes no key), after internal: for one at a private address, and as it is for any other, in place of a public: entry for it, if there is one. Then `sudo systemctl restart hatchling`.";

/// What's wrong with `endpoint`, a model's address in the settings, when no
/// run can use it: the agent, which every run is, refuses it (#1422).
fn unusable(endpoint: &str) -> Option<String> {
    hatchling_model::Endpoint::parse(endpoint)
        .err()
        .map(|error| format!("no run can use {endpoint} ({error})"))
}

/// `what`, said of `endpoint`, an address no run can use: a problem for the
/// server `in_use`, which every chat needs. Any other server is worth
/// knowing of, and no reason to stop an update: chats work without it.
fn address_said(what: String, endpoint: &str, in_use: Option<&str>) -> Finding {
    let fix = String::from(if crate::model_mend::usable(endpoint).is_some() {
        MEND_ADDRESS
    } else {
        WRITE_ADDRESS
    });
    if in_use == Some(endpoint) {
        Finding::Problem { what, fix }
    } else {
        Finding::Note {
            what: format!("{what}. It isn't the server in use"),
            fix,
        }
    }
}

/// The address of the model's server in use: the first's, unless the owner
/// switched to another in the app.
fn in_use(lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    Config::parse(lookup)
        .ok()
        .and_then(|config| crate::model_choice::server(&config.scheduler).endpoint)
        .or_else(|| lookup(env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name))
}

/// What's found of the first model's server: first whether a run could use
/// its address at all, whatever answers there, then [`model_said`].
fn model_checked(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let endpoint = lookup(env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name);
    let name = lookup(env::HATCHLING_SCHEDULER_MODEL_NAME.name);
    if let Some(endpoint) = endpoint.as_deref().filter(|endpoint| !endpoint.is_empty()) {
        if let Some(what) = unusable(endpoint) {
            let what = format!("HATCHLING_SCHEDULER_MODEL_ENDPOINT: {what}");
            return address_said(what, endpoint, in_use(lookup).as_deref());
        }
    }
    model_said(endpoint.as_deref(), name.as_deref())
}

/// Whether egress takes the allowlist, it has the server in use, and the
/// grants name servers a run can reach. It refuses the whole list for one
/// entry that's wrong, and a server that isn't there, and then no chat
/// reaches its model: a problem. With no model set up yet, none is missed.
/// A grant for `127.0.0.1` is a problem only when the server in use has no
/// other; else it's left over.
fn check_egress(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let list = lookup(env::HATCHLING_EGRESS_ALLOWLIST.name).unwrap_or_default();
    // Each host's address as it should be: whether a name is found is for
    // the broker's start, and a network that's down is no wrong setting.
    let address = |entry: &str| {
        let ip = if entry.starts_with("localhost:") {
            [127, 0, 0, 1]
        } else {
            [1, 1, 1, 1]
        };
        Ok(vec![std::net::SocketAddr::from((ip, 1))])
    };
    let numbered = |list: &str| {
        list.split(',')
            .map(str::trim)
            .filter(|item| crate::model_switch::by_number(item))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    if let Err(error) = hatchling_egress::Allowlist::parse_with(&list, address) {
        return Finding::problem(
            format!("no chat can reach its model: HATCHLING_EGRESS_ALLOWLIST is refused ({error})"),
            if numbered(&list).is_empty() {
                "Correct that entry: `hatchling-broker --help` describes HATCHLING_EGRESS_ALLOWLIST."
            } else {
                MEND_ADDRESS
            },
        );
    }
    let in_use = in_use(lookup);
    // An address no run can use is said where its server is.
    if let Some(endpoint) = in_use
        .as_deref()
        .filter(|endpoint| unusable(endpoint).is_none())
    {
        let server = [("the server in use", endpoint)];
        if let Some(missing) = unlisted(lookup, &server, Some(endpoint)) {
            return missing;
        }
    }
    let needed = in_use.and_then(|endpoint| crate::model_choice::destination(&endpoint));
    let mut left = Vec::new();
    for (key, prefix) in [
        (env::HATCHLING_EGRESS_GRANTS.name, ""),
        (env::HATCHLING_API_GRANTS.name, "egress:"),
    ] {
        let grants = lookup(key).unwrap_or_default();
        let named = needed
            .as_ref()
            .and_then(|needed| Some((needed, needed.strip_prefix("localhost:")?)));
        for item in numbered(&grants) {
            if let Some((needed, port)) = named {
                let granted = format!("{prefix}{needed}");
                if item == format!("{prefix}127.0.0.1:{port}")
                    && !grants.split(',').any(|grant| grant.trim() == granted)
                {
                    return Finding::problem(
                        format!(
                            "{key} grants {item}, not {granted}, the server in use: no chat can reach it"
                        ),
                        MEND_ADDRESS,
                    );
                }
            }
            left.push(format!("{item} in {key}"));
        }
    }
    if left.is_empty() {
        Finding::Fine(String::from("the allowlist reads, and so do the grants"))
    } else {
        Finding::Note {
            what: format!(
                "no run can use {}: egress takes this machine as localhost",
                left.join(", or ")
            ),
            fix: String::from(MEND_ADDRESS),
        }
    }
}

/// All that's found of the model `name` on the server at `endpoint`: that
/// it's there, that it runs here, and its window and how it fits.
fn model_said(endpoint: Option<&str>, name: Option<&str>) -> Finding {
    let found = check_model(endpoint, name);
    with_window(kept_here(found, endpoint, name), endpoint, name)
}

/// What's wrong with `name`, a model the server at `endpoint`, on this
/// machine, runs on another.
fn runs_elsewhere(endpoint: &str, name: &str) -> Finding {
    Finding::problem(
        format!(
            "{name} at {endpoint} doesn't run on this machine: its server sends what it's asked to another"
        ),
        "Choose a model that runs here (`sudo hatchling-broker use-local --model <name>`), or a hosted one (docs/hosted-models.md).",
    )
}

/// `found`, unless the server at `endpoint` says it runs the model `name`
/// on another server: a name made here for such a model says nothing.
fn kept_here(found: Finding, endpoint: Option<&str>, name: Option<&str>) -> Finding {
    let (Finding::Fine(_), Some(endpoint), Some(name)) = (&found, endpoint, name) else {
        return found;
    };
    let Some((authority, _)) = plain_http(endpoint) else {
        return found;
    };
    let latest = format!("{name}:latest");
    let elsewhere = crate::model_window::elsewhere_at(authority, CONNECT_TIMEOUT, ANSWER_TIMEOUT);
    if elsewhere.iter().any(|id| id == name || *id == latest) {
        return runs_elsewhere(endpoint, name);
    }
    found
}

/// Whether the model's server at `endpoint` answers, and has the model
/// `name`.
fn check_model(endpoint: Option<&str>, name: Option<&str>) -> Finding {
    let (Some(endpoint), Some(name)) = (endpoint, name) else {
        return Finding::problem(
            "no model is set: the agent has nothing to answer with",
            "Set HATCHLING_SCHEDULER_MODEL_ENDPOINT and HATCHLING_SCHEDULER_MODEL_NAME (docs/install.md).",
        );
    };
    if endpoint.starts_with("https://") {
        return Finding::Unchecked(format!(
            "{endpoint} is a hosted model, whose key only the broker reads"
        ));
    }
    let Some((authority, path)) = plain_http(endpoint) else {
        return Finding::problem(
            format!("can't read {endpoint} as a model's address"),
            "Set HATCHLING_SCHEDULER_MODEL_ENDPOINT to the API's base, such as http://localhost:11434/v1.",
        );
    };
    if hatchling_egress::policy::cloud_model(name) {
        return runs_elsewhere(endpoint, name);
    }
    let models_path = format!("/{}/models", path.trim_end_matches('/'));
    let models_path = models_path.replace("//", "/");
    let answer = match ask(authority, &models_path) {
        Ok(answer) => answer,
        Err(err) => {
            return Finding::problem(
                format!("nothing answers at {authority}: {err}"),
                "Start the model's server: for Ollama, `ollama serve` (or `sudo systemctl start ollama`).",
            );
        }
    };
    let Some(ids) = model_ids(answer.as_deref()) else {
        return Finding::problem(
            format!("{authority} answers, but not with a list of models at {models_path}"),
            "Set HATCHLING_SCHEDULER_MODEL_ENDPOINT to an OpenAI-compatible API's base, such as http://localhost:11434/v1.",
        );
    };
    let latest = format!("{name}:latest");
    if ids.iter().any(|id| id == name || *id == latest) {
        return Finding::Fine(format!("{name} at {endpoint}"));
    }
    // The server's words, for a terminal: a control character in them
    // would be the terminal's command, not text.
    let has: Vec<String> = ids
        .iter()
        .take(MODELS_SHOWN)
        .map(|id| id.chars().flat_map(char::escape_debug).collect())
        .collect();
    let has = if has.is_empty() {
        String::from("none")
    } else {
        has.join(", ")
    };
    Finding::problem(
        format!("{endpoint} has no model {name} (it has: {has})"),
        format!(
            "Fetch it (for Ollama, `ollama pull {name}`), or set HATCHLING_SCHEDULER_MODEL_NAME to one it has."
        ),
    )
}

/// The answer to a plain-HTTP `GET path` at `authority`: its body when
/// its status is 200, `None` for any other.
fn ask(authority: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    ask_within(authority, path, CONNECT_TIMEOUT, ANSWER_TIMEOUT)
}

/// [`ask`], waiting `connect` to connect and `answer` for each read and
/// write: one bounded `GET` with no credential, its answer at most
/// [`MAX_ANSWER`] bytes.
///
/// # Errors
///
/// When nothing at `authority` connects, or the exchange fails.
pub fn ask_within(
    authority: &str,
    path: &str,
    connect: Duration,
    answer_within: Duration,
) -> Result<Option<Vec<u8>>, String> {
    let address = if authority.contains(':') && !authority.ends_with(']') {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    };
    let addresses = address.to_socket_addrs().map_err(|err| err.to_string())?;
    let mut last = String::from("no address");
    let mut stream = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, connect) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(err) => last = err.to_string(),
        }
    }
    let mut stream = stream.ok_or(last)?;
    stream
        .set_read_timeout(Some(answer_within))
        .and_then(|()| stream.set_write_timeout(Some(answer_within)))
        .and_then(|()| {
            // HTTP/1.0: the answer ends with the connection, never chunked.
            write!(
                stream,
                "GET {path} HTTP/1.0\r\nHost: {authority}\r\nAccept: application/json\r\n\r\n"
            )
        })
        .map_err(|err| err.to_string())?;
    let mut answer = Vec::new();
    stream
        .take(MAX_ANSWER)
        .read_to_end(&mut answer)
        .map_err(|err| err.to_string())?;
    Ok(body_if_ok(&answer))
}

/// The body of the HTTP answer `answer`, when its status is 200.
fn body_if_ok(answer: &[u8]) -> Option<Vec<u8>> {
    let end = answer.windows(4).position(|window| window == b"\r\n\r\n")?;
    let (head, body) = answer.split_at(end);
    let status = head.split(|byte| *byte == b' ').nth(1)?;
    (status == b"200").then(|| body.get(4..).unwrap_or_default().to_vec())
}

/// The ids of an OpenAI-compatible list of models, `{"data": [{"id"}]}`.
#[must_use]
pub fn model_ids(answer: Option<&[u8]>) -> Option<Vec<String>> {
    let list: serde_json::Value = serde_json::from_slice(answer?).ok()?;
    Some(
        list.get("data")?
            .as_array()?
            .iter()
            .filter_map(|model| model.get("id")?.as_str().map(str::to_owned))
            .collect(),
    )
}

/// Prints the findings, read from `source`, and exits 1 if any is a
/// problem.
fn report(source: &str, checks: &[(&str, Finding)]) -> ExitCode {
    let (text, problems) = rendered(source, checks);
    let text = crate::windows_setup::here(&text);
    let _ = write!(std::io::stdout().lock(), "{text}");
    if problems == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The report, and how many problems it names.
fn rendered(source: &str, checks: &[(&str, Finding)]) -> (String, usize) {
    let mut text = format!("Hatchling doctor, with the settings in {source}:\n\n");
    let mut problems = 0usize;
    let mut waits = false;
    let mut notes = 0usize;
    for (name, finding) in checks {
        let _ = match finding {
            Finding::Fine(seen) => writeln!(text, "  ok       {name:<14} {seen}"),
            Finding::Unchecked(why) => writeln!(text, "  skipped  {name:<14} {why}"),
            Finding::Note { what, fix } => {
                notes = notes.saturating_add(1);
                writeln!(
                    text,
                    "  note     {name:<14} {what}\n{:26}to change it: {fix}",
                    ""
                )
            }
            Finding::Waits { what, fix } => {
                waits = true;
                writeln!(
                    text,
                    "  WAITING  {name:<14} {what}\n{:26}for you: {fix}",
                    ""
                )
            }
            Finding::Problem { what, fix } => {
                problems = problems.saturating_add(1);
                writeln!(text, "  PROBLEM  {name:<14} {what}\n{:26}fix: {fix}", "")
            }
        };
    }
    // A protection that's off is a note. The last line is all some read, so
    // it doesn't say all's well over one.
    let to_read = match notes {
        0 => String::new(),
        1 => String::from(", with 1 note to read above"),
        many => format!(", with {many} notes to read above"),
    };
    let _ = match problems {
        0 if waits => writeln!(
            text,
            "\nNothing found wrong{to_read}, and something above waits for you."
        ),
        0 => writeln!(text, "\nNothing found wrong{to_read}."),
        1 => writeln!(text, "\n1 problem to fix."),
        many => writeln!(text, "\n{many} problems to fix."),
    };
    (text, problems)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// The stores' directories are checked as their readers take them:
    /// fine when right, and each wrong one named with its fix (WO-038).
    #[test]
    fn the_stores_are_checked_as_their_readers_take_them() {
        use std::os::unix::fs::PermissionsExt as _;
        let base = crate::api_auth::tests::scratch("doctor-stores");
        let at = |name: &str| base.0.join(name);
        let settings: BTreeMap<String, String> = [
            ("HATCHLING_BROKER_SOCKET", at("run/broker.sock")),
            ("HATCHLING_AGENT_UID", PathBuf::from("2001")),
            ("HATCHLING_VAULT_DIR", at("vault")),
            ("HATCHLING_MEMORY_DIR", at("memory")),
            ("HATCHLING_GOALS_DIR", at("goals")),
        ]
        .into_iter()
        .map(|(key, path)| (String::from(key), path.display().to_string()))
        .collect();
        let lookup = |key: &str| settings.get(key).cloned();
        let me = hatchling_sys::euid();
        let (kind, words) = said(&check_stores_as(&lookup, me));
        assert_eq!(kind, "fine", "{words}");
        assert!(words.starts_with("none made yet"), "{words}");
        for dir in ["vault", "memory/user/985", "goals/goals/985"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        let mode = |dir: &str, mode: u32| {
            std::fs::set_permissions(at(dir), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        for dir in [
            "vault",
            "memory",
            "memory/user",
            "memory/user/985",
            "goals",
            "goals/goals",
        ] {
            mode(dir, 0o700);
        }
        mode("goals/goals/985", 0o755);
        let (kind, words) = said(&check_stores_as(&lookup, me));
        assert_eq!(kind, "problem", "{words}");
        let wrong = at("goals/goals/985").display().to_string();
        assert!(words.contains(&format!("{wrong} (mode 755)")), "{words}");
        assert!(words.contains(&format!("`chmod 700 {wrong}`")), "{words}");
        mode("goals/goals/985", 0o700);
        assert_eq!(
            check_stores_as(&lookup, me),
            Finding::Fine(String::from(
                "7 directories checked: each its owner's alone, mode 700"
            ))
        );
        let broken = |key: &str| (key == "HATCHLING_VAULT_DIR").then(|| String::from("relative"));
        assert!(matches!(
            check_stores_as(&broken, me),
            Finding::Unchecked(_)
        ));
    }

    /// The vault's tiers a stolen disk opens are said so, with the
    /// stronger one: its key file, a keyring at the file tier, authenticator
    /// codes (WO-037).
    #[test]
    fn a_vault_a_stolen_disk_opens_is_said() {
        use hatchling_vault::Tier;
        let here = || Machine {
            keys: Vec::new(),
            wsl: false,
        };
        for tier in [Tier::File, Tier::Totp] {
            let (kind, words) = said(&vault_said(tier, 0, &here(), false));
            assert_eq!(kind, "note", "{words}");
            assert!(
                words.contains("anyone with this disk can open it"),
                "{words}"
            );
            assert!(words.contains("security key"), "{words}");
        }
        assert!(
            said(&vault_said(Tier::File, 0, &here(), false))
                .1
                .contains("by itself")
        );
        assert!(
            said(&vault_said(Tier::Totp, 0, &here(), false))
                .1
                .contains("authenticator app")
        );
        let none: BTreeMap<String, String> = BTreeMap::new();
        let (kind, words) = said(&check_vault(&|key: &str| none.get(key).cloned(), &here()));
        assert_eq!(kind, "note");
        assert!(
            words.contains("key file") && words.contains("anyone with this disk"),
            "{words}"
        );
    }

    /// The agent's computer, the Room: what stops it starting here is
    /// said, the first first; installed, it's fine (WO-037).
    #[test]
    fn a_room_that_cant_start_says_why() {
        use crate::room_launch::room_missing;
        use RoomMissing::{Admission, Arch, Cgroup, Image};
        let checks = |arch, admission, image, cgroup| {
            room_missing([
                (arch, Arch),
                (admission, Admission),
                (image, Image),
                (cgroup, Cgroup),
            ])
        };
        assert_eq!(checks(true, true, true, true), None);
        assert_eq!(checks(false, true, true, true), Some(Arch));
        assert_eq!(checks(true, false, true, true), Some(Admission));
        assert_eq!(checks(true, true, false, true), Some(Image));
        assert_eq!(checks(true, true, true, false), Some(Cgroup));
        assert_eq!(
            checks(false, false, true, true),
            Some(Arch),
            "the first first"
        );
        assert_eq!(said(&room_image_said(None)).0, "fine");
        // Each cause with the fix that answers it (#584): the installer and
        // Windows Setup only for a missing image, and no install advice
        // where an install wouldn't help.
        for (missing, why, fix) in [
            (
                Arch,
                "it needs x86_64 Linux",
                "| run Hatchling on an x86_64 machine",
            ),
            (
                Admission,
                "no image is installed",
                "| install a release that has its image, on x86_64: the installer adds it on Linux (docs/install.md), Windows Setup on Windows (docs/windows.md)",
            ),
            (
                Image,
                "its image isn't in place",
                "| install a release that has its image, on x86_64: the installer adds it on Linux",
            ),
            (Cgroup, "it needs a cgroup", "| give cells a cgroup"),
        ] {
            let (kind, words) = said(&room_image_said(Some(missing)));
            assert_eq!(kind, "note", "{words}");
            assert!(
                words.starts_with("the agent's computer (the Room) can't start here: ")
                    && words.contains(why)
                    && words.contains(fix),
                "{why}: {words}"
            );
            assert!(!words.contains("isn't packaged"), "{words}");
        }
    }

    /// Whether Windows keeps Hatchling running is said as Windows said it,
    /// and off Windows it isn't checked (WO-054).
    #[test]
    fn keeping_hatchling_running_is_said_as_windows_said_it() {
        for on in [None, Some(true), Some(false)] {
            let (kind, words) = said(&keep_running_said(false, on, Held::NotWsl));
            assert_eq!(kind, "unchecked", "{on:?}");
            assert!(words.contains("service keeps it running"), "{words}");
        }
        for held in [Held::NotWsl, Held::Unseen, Held::Open] {
            let (kind, words) = said(&keep_running_said(true, Some(true), held));
            assert_eq!(kind, "fine", "{held:?}");
            assert!(
                words.starts_with("on: ") && words.contains("wakes on time"),
                "{words}"
            );
        }
        let (kind, words) = said(&keep_running_said(true, Some(false), Held::Open));
        assert_eq!(kind, "note");
        assert!(
            words.starts_with("off: ")
                && words.contains("only while it's open")
                && words.contains(KEEP_RUNNING_FIX),
            "{words}"
        );
        let (kind, words) = said(&keep_running_said(true, None, Held::WindowOnly));
        assert_eq!(kind, "note");
        assert!(
            words.contains("hasn't said") && words.contains("Open Hatchling"),
            "{words}"
        );
    }

    /// In WSL, what's seen counts (#1575): an install made by hand is told
    /// when it stops with this window, one of Setup's when its shortcut holds
    /// nothing, and neither is told it's well when that can't be seen.
    #[test]
    fn a_linux_nothing_holds_open_is_told_so() {
        for on in [None, Some(true), Some(false)] {
            let by_hand = |held| said(&keep_running_said(false, on, held));
            let (kind, words) = by_hand(Held::WindowOnly);
            assert_eq!(kind, "note");
            assert_eq!(words, format!("{NOTHING_HOLDS} | {HOLD_FIX}"));
            let (kind, words) = by_hand(Held::Open);
            assert_eq!(kind, "fine");
            assert!(words.contains("as long as that does"), "{words}");
            let (kind, words) = by_hand(Held::Unseen);
            assert_eq!(kind, "unchecked");
            assert!(
                words.contains("can't tell") && !words.contains("service"),
                "{words}"
            );
        }
        let (kind, words) = said(&keep_running_said(true, Some(true), Held::WindowOnly));
        assert_eq!(kind, "note");
        assert!(
            words.starts_with("on, but nothing holds it now") && words.contains("Open Hatchling"),
            "{words}"
        );
    }

    /// What a finding says, by its kind and words.
    fn said(finding: &Finding) -> (&'static str, String) {
        match finding {
            Finding::Fine(what) => ("fine", what.clone()),
            Finding::Note { what, fix } => ("note", format!("{what} | {fix}")),
            Finding::Waits { what, fix } => ("waits", format!("{what} | {fix}")),
            Finding::Problem { what, fix } => ("problem", format!("{what} | {fix}")),
            Finding::Unchecked(why) => ("unchecked", why.clone()),
        }
    }

    /// Without Landlock, doctor says the broker's own file access isn't
    /// confined (WO-037).
    #[test]
    fn a_broker_without_landlock_is_said() {
        let (kind, words) = said(&confinement_said(None));
        assert_eq!(kind, "note");
        assert!(words.starts_with(NO_LANDLOCK), "{words}");
        assert!(words.contains("a compromised broker reaches every file its user can"));
        assert_eq!(
            said(&confinement_said(Some(4))),
            (
                "fine",
                String::from("Landlock (ABI 4) confines the broker's own file access")
            )
        );
    }

    /// Run by hand, not as root, doctor says the Keeper and the Broker run
    /// as the owner (WO-037).
    #[test]
    fn a_hand_run_install_says_who_runs_it() {
        let all = |_: &str| -> Result<Option<(u32, u32)>, String> { Ok(Some((990, 990))) };
        let (kind, words) = said(&users_said(false, 1000, &all));
        assert_eq!(kind, "note");
        assert!(words.contains("run as your own user"), "{words}");
        // Run by hand, the users aren't needed, so a missing one isn't asked after.
        let asked = |_: &str| -> Result<Option<(u32, u32)>, String> { Err(String::from("asked")) };
        assert_eq!(said(&users_said(false, 1000, &asked)).0, "note");
        for (service, euid) in [(true, 1000), (false, 0), (true, 0)] {
            assert_eq!(
                said(&users_said(service, euid, &all)).0,
                "fine",
                "{service} {euid}"
            );
        }
        // A setting is set when it's given and not blank.
        assert!(is_set(Some(String::from("/usr/bin/x"))));
        assert!(!is_set(Some(String::from("  "))));
        assert!(!is_set(None));
    }

    /// As the service or root, a system user that's missing, root, or
    /// can't be looked up is a problem naming it, and how to make it
    /// (WO-033); each of the three is asked after.
    #[test]
    fn a_missing_system_user_is_named() {
        let asked = std::cell::RefCell::new(Vec::new());
        let without = |gone: &'static str, root: &'static str| {
            move |name: &str| -> Result<Option<(u32, u32)>, String> {
                Ok(if name == gone {
                    None
                } else if name == root {
                    Some((0, 0))
                } else {
                    Some((990, 990))
                })
            }
        };
        let recording = |name: &str| -> Result<Option<(u32, u32)>, String> {
            asked.borrow_mut().push(name.to_owned());
            Ok(Some((990, 990)))
        };
        assert_eq!(said(&users_said(true, 0, &recording)).0, "fine");
        assert_eq!(
            *asked.borrow(),
            ["hatchling-broker", "hatchling-keeper", "hatchling-egress"]
        );
        for (service, euid) in [(true, 1000), (false, 0)] {
            let (kind, words) = said(&users_said(service, euid, &without("hatchling-keeper", "")));
            assert_eq!(kind, "problem", "{service} {euid}");
            assert!(
                words.contains("there's no hatchling-keeper, the vault keeper's user")
                    && words.contains("systemd-sysusers")
                    && !words.contains("hatchling-egress"),
                "{words}"
            );
        }
        let (kind, words) = said(&users_said(true, 0, &without("", "hatchling-egress")));
        assert_eq!(kind, "problem");
        assert!(
            words.contains("hatchling-egress, the egress authority's user, is root"),
            "{words}"
        );
        let both = without("hatchling-broker", "hatchling-egress");
        let (_, words) = said(&users_said(true, 0, &both));
        assert!(
            words.contains("there's no hatchling-broker")
                && words.contains("hatchling-egress, the egress"),
            "each is named: {words}"
        );
        let unreadable = |_: &str| -> Result<Option<(u32, u32)>, String> {
            Err(String::from("cannot read /etc/passwd"))
        };
        let (kind, words) = said(&users_said(true, 0, &unreadable));
        assert_eq!(kind, "problem");
        assert!(
            words.contains("couldn't be looked up: cannot read /etc/passwd"),
            "{words}"
        );
    }

    /// What doctor says of the app, with `extra` set beside what a broker
    /// needs and three grants the owner holds, for a service root runs.
    fn app_told(extra: &[(&str, &str)]) -> Option<(&'static str, String)> {
        app_told_for(0, extra)
    }

    /// [`app_told`], for a service `uid` runs.
    fn app_told_for(uid: u32, extra: &[(&str, &str)]) -> Option<(&'static str, String)> {
        app_told_of(uid, false, extra)
    }

    /// [`app_told`], for a broker `uid` runs, `by_hand` or as a service.
    fn app_told_of(
        uid: u32,
        by_hand: bool,
        extra: &[(&str, &str)],
    ) -> Option<(&'static str, String)> {
        let all: BTreeMap<&str, &str> = [
            (
                "HATCHLING_BROKER_SOCKET",
                "/run/hatchling-doctor-app/broker.sock",
            ),
            ("HATCHLING_AGENT_UID", "2001"),
            ("HATCHLING_VAULT_DIR", "/tmp/hatchling-doctor-app/vault"),
            ("HATCHLING_SCHEDULER_DIR", "/tmp/hatchling-doctor-app/s"),
            ("HATCHLING_GOALS_DIR", "/tmp/hatchling-doctor-app/goals"),
            ("HATCHLING_GOALS_GRANTS", "query-goals,goal-create"),
        ]
        .into_iter()
        .chain(extra.iter().copied())
        .collect();
        let found = app_said(
            &|key: &str| all.get(key).map(|value| (*value).to_owned()),
            uid,
            &if by_hand {
                Source::Environment
            } else {
                Source::File(PathBuf::from(SERVICE_SETTINGS))
            },
        );
        found.map(|found| said(&found))
    }

    /// A grant of the owner's that the app hasn't got is named, with the
    /// label to add and what the app can't do; it's a note, since it may
    /// be meant (#1295).
    #[test]
    fn grants_the_app_is_not_given_are_said() {
        let api = ("HATCHLING_API_SOCKET", "/run/hatchling-api.sock");
        let given = |grants| app_told(&[api, ("HATCHLING_API_GRANTS", grants)]).unwrap();
        let all = "channel-send:local,goals:query-goals,goals:goal-create";
        assert_eq!(given(all).0, "fine");
        let (kind, words) = given("channel-send:local,goals:query-goals");
        assert_eq!(kind, "note");
        assert!(
            words.contains("you hold: goals:goal-create. It acts"),
            "{words}"
        );
        assert!(words.contains("won't send a message"), "{words}");
        assert!(
            words.contains("add them to HATCHLING_API_GRANTS"),
            "{words}"
        );
        assert!(words.contains("The agent has them too"), "{words}");
        // Those named can be added as they're written.
        let (kind, words) = app_told(&[api]).unwrap();
        assert_eq!(kind, "note");
        assert!(words.contains("refuses everything"), "{words}");
        let named = words.split("you hold: ").nth(1).unwrap();
        assert_eq!(given(named.split(". ").next().unwrap()).0, "fine");
    }

    /// With no app nothing is said. What the broker won't start with is, app
    /// or not: a grant the owner doesn't hold, and a UI socket alone.
    #[test]
    fn an_app_that_is_not_there_or_not_right_is_told_apart() {
        let ui = ("HATCHLING_UI_SOCKET", "/run/hatchling-ui.sock");
        let api = ("HATCHLING_API_SOCKET", "/run/hatchling-api.sock");
        let agent = ("HATCHLING_AGENT_UID", "no-such-user-here");
        assert_eq!(app_told(&[]), None);
        assert_eq!(app_told(&[agent]), None, "the settings' own row says it");
        for socket in [ui, api] {
            assert_eq!(app_told(&[(socket.0, " ")]), None);
            assert_eq!(app_told(&[socket, agent]).unwrap().0, "unchecked");
        }
        let refused = ("HATCHLING_API_GRANTS", "goals:goal-close");
        for set in [&[refused][..], &[api, refused]] {
            let (kind, words) = app_told(set).unwrap();
            assert_eq!(kind, "problem", "{set:?}");
            assert!(words.contains("won't start"), "{words}");
            assert!(words.contains("goals:goal-close"), "{words}");
        }
        let (kind, words) = app_told(&[ui]).unwrap();
        assert_eq!(kind, "problem");
        assert!(words.contains("set HATCHLING_API_SOCKET too"), "{words}");
        assert_eq!(app_told(&[ui, api]).unwrap().0, "note");
    }

    /// An app whose owner is the agent's own user is refused at the start,
    /// and doctor says so in the start's words (#1333). The owner is worked
    /// out as the service would: from the settings, or else its own user.
    /// Whoever ran `sudo` to ask doctor isn't it.
    #[test]
    fn an_app_whose_owner_is_the_agent_is_said() {
        let api = ("HATCHLING_API_SOCKET", "/run/hatchling-api.sock");
        let owner = |uid| ("HATCHLING_OWNER_UID", uid);
        let sudo = |uid| ("SUDO_UID", uid);
        // The agent is 2001: named, or the user the service runs as.
        for (case, uid, set) in [
            ("named", 0, &[api, owner("2001")][..]),
            ("named, by sudo", 0, &[api, owner("2001"), sudo("1000")]),
            ("the service's", 2001, &[api]),
            ("the service's, by sudo", 2001, &[api, sudo("1000")]),
        ] {
            let (kind, words) = app_told_for(uid, set).unwrap();
            assert_eq!(kind, "problem", "{case}");
            assert!(
                words.contains("won't start: ")
                    && words.contains("the API serves uid 2001")
                    && words.contains("which is also the agent's")
                    && words.contains("give cells a uid of their own"),
                "{case}"
            );
        }
        for (case, uid, set) in [
            ("root's", 0, &[api][..]),
            ("the agent ran sudo", 0, &[api, sudo("2001")]),
            (
                "named, the agent ran sudo",
                0,
                &[api, owner("1000"), sudo("2001")],
            ),
            ("named, not the service's", 2001, &[api, owner("1000")]),
        ] {
            assert_eq!(app_told_for(uid, set).unwrap().0, "note", "{case}");
        }
        // Started by hand from a `sudo` shell, whoever ran sudo owns it.
        let by_hand = |set: &[(&str, &str)]| app_told_of(0, true, set).unwrap().0;
        assert_eq!(by_hand(&[api, sudo("2001")]), "problem");
        assert_eq!(by_hand(&[api, owner("2001"), sudo("1000")]), "problem");
        assert_eq!(by_hand(&[api, sudo("1000")]), "note");
        assert_eq!(by_hand(&[api, owner("1000"), sudo("2001")]), "note");
        // One who can't be worked out stops the start too; with no app,
        // nothing here is served.
        let (kind, words) = app_told(&[api, owner("no-such-account-here")]).unwrap();
        assert_eq!(kind, "problem");
        assert!(words.contains("HATCHLING_OWNER_UID"));
        assert_eq!(app_told(&[owner("2001")]), None);
    }

    /// The installer's own settings give the app every grant they give the
    /// owner: a fresh install gets no note.
    #[test]
    fn a_fresh_install_gives_the_app_every_grant() {
        let packaged = include_str!("../../../packaging/hatchling.env")
            .replace("@OWNER_UID@", "1000")
            .replace("hatchling-cell", "2001")
            .replace("@MODEL_HOSTPORT@", "localhost:11434")
            .replace("@MODEL_ENDPOINT@", "http://localhost:11434/v1")
            .replace("@MODEL_NAME@", "m");
        let settings = parse_settings(&packaged);
        let found = app_said(
            &|key: &str| settings.get(key).cloned(),
            0,
            &Source::File(PathBuf::from(SERVICE_SETTINGS)),
        )
        .unwrap();
        assert_eq!(said(&found).0, "fine", "{found:?}");
    }

    /// The output gate off, or a built-in check off, is said (WO-037).
    #[test]
    fn an_output_gate_turned_off_is_said() {
        let settings = |extra: &[(&str, &str)]| {
            let mut all = BTreeMap::from([
                (
                    String::from("HATCHLING_BROKER_SOCKET"),
                    String::from("/run/hatchling-doctor-gate/broker.sock"),
                ),
                (String::from("HATCHLING_AGENT_UID"), String::from("2001")),
                (
                    String::from("HATCHLING_VAULT_DIR"),
                    String::from("/tmp/hatchling-doctor-gate/vault"),
                ),
            ]);
            for (key, value) in extra {
                all.insert((*key).to_owned(), (*value).to_owned());
            }
            all
        };
        let found = |extra: &[(&str, &str)]| {
            let all = settings(extra);
            said(&output_gate_said(&|key: &str| all.get(key).cloned()))
        };
        let (kind, words) = found(&[]);
        assert_eq!(kind, "fine", "{words}");
        assert!(
            words.contains("private keys and for what a cell was given or stored under an older"),
            "{words}"
        );
        let (kind, words) = found(&[("HATCHLING_OUTPUT_GATE", "off")]);
        assert_eq!(kind, "note");
        assert!(words.contains("replies aren't checked before"), "{words}");
        let (kind, words) = found(&[("HATCHLING_REDACTION_BUILTINS", "none")]);
        assert_eq!(kind, "note");
        assert!(
            words.contains("stored under an older version or private keys"),
            "{words}"
        );
        let (kind, words) = found(&[("HATCHLING_REDACTION_BUILTINS", "secret")]);
        assert_eq!(kind, "note");
        assert!(
            words.contains("aren't checked for private keys ("),
            "{words}"
        );
        assert_eq!(found(&[("HATCHLING_OUTPUT_GATE", "maybe")]).0, "unchecked");
    }

    /// A browser set where cells have no cgroup can't start, and doctor
    /// says so; process limits say the Room and the browser can't run
    /// (WO-037).
    #[test]
    fn a_browser_without_a_cgroup_is_said() {
        let (kind, words) = said(&browser_said(true, false, true));
        assert_eq!(kind, "problem");
        assert!(words.contains("can't start without a cgroup"), "{words}");
        assert_eq!(said(&browser_said(true, true, true)).0, "fine");
        assert!(
            said(&browser_said(false, false, true))
                .1
                .starts_with("off:")
        );
        assert!(
            said(&browser_said(false, true, false))
                .1
                .starts_with("off:")
        );
        for cgroup in [true, false] {
            let (kind, words) = said(&browser_said(true, cgroup, false));
            assert_eq!(kind, "problem");
            assert!(words.contains("x86_64 machines only"), "{words}");
        }
        assert!(
            PROCESS_LIMITS.contains("the agent's computer (the Room) and its browser can't run")
        );
    }

    /// Calls are off until the program and its models are here, and on a
    /// machine whose cells have no cgroup (WO-049).
    #[test]
    fn how_calls_stand_is_said() {
        let there = || Ok(Some(std::env::current_exe().unwrap()));
        for cgroup in [Some(true), Some(false), None] {
            for models in [true, false] {
                let (kind, words) = said(&voice_said(Ok(None), models, cgroup));
                assert!(kind == "fine" && words.starts_with("off:"), "{words}");
                let (kind, words) = said(&voice_said(Err(String::from("bad")), models, cgroup));
                assert!(kind == "problem" && words.contains("bad: Hatchling won't start"));
            }
        }
        // Without a cgroup, or one that bounds swap, nothing is offered that
        // couldn't be used.
        for (cgroup, why) in [
            (None, "off: a call's cells need a cgroup"),
            (
                Some(false),
                "off: this kernel can't keep a call's cells out of",
            ),
        ] {
            for models in [true, false] {
                let (kind, words) = said(&voice_said(there(), models, cgroup));
                assert_eq!(kind, "fine");
                assert!(words.starts_with(why), "{words}");
                assert!(!words.contains("voice on"), "{words}");
            }
        }
        let (kind, words) = said(&voice_said(there(), false, Some(true)));
        assert_eq!(kind, "note");
        assert!(words.contains("hatchling-broker voice on"), "{words}");
        let (kind, words) = said(&voice_said(there(), true, Some(true)));
        assert!(kind == "fine" && words.starts_with("on:"), "{words}");
        // A program that isn't there, and one that's a folder or can't be run.
        let plain = std::env::temp_dir().join(format!("hatchling-plain-{}", std::process::id()));
        std::fs::write(&plain, "x").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        for program in [Path::new("/nonexistent/speech"), Path::new("/"), &plain] {
            let (kind, words) = said(&voice_said(
                Ok(Some(program.to_path_buf())),
                true,
                Some(true),
            ));
            assert_eq!(kind, "note", "{words}");
            assert!(words.contains("isn't a program"), "{words}");
        }
        std::fs::remove_file(&plain).unwrap();
    }

    /// A group that bounds memory but not swap can't hold a call's cells. One
    /// that isn't there, or bounds neither, isn't said to be so.
    #[test]
    fn a_group_that_cant_bound_swap_is_known() {
        let dir = std::env::temp_dir().join(format!("hatchling-swap-{}", std::process::id()));
        assert!(bounds_swap(&dir), "not there");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(bounds_swap(&dir), "bounds nothing");
        std::fs::write(dir.join("memory.max"), "max").unwrap();
        assert!(!bounds_swap(&dir));
        std::fs::write(dir.join("memory.swap.max"), "max").unwrap();
        assert!(bounds_swap(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whatever it's set to, doctor says the broker won't start exactly when it
    /// won't.
    #[test]
    fn a_speech_program_the_broker_refuses_is_said() {
        for path in [
            "bin/hatchling-speech",
            "",
            " ",
            "/opt/speech",
            " /opt/speech ",
        ] {
            let get = |key: &str| (key == "HATCHLING_SPEECH").then(|| path.to_owned());
            let refused = crate::speech_cell::speech_program(get).is_err();
            let (kind, words) = said(&check_voice(&get, Some(Path::new("/nonexistent"))));
            assert_eq!(kind == "problem", refused, "{path:?}: {words}");
            assert_eq!(refused, path == "bin/hatchling-speech", "{path:?}");
        }
        assert_eq!(said(&check_voice(&|_| None, None)).0, "fine");
    }

    /// Nobody accepted as the agent's uid is said (WO-037).
    #[test]
    fn nobody_as_the_agent_is_said() {
        let with = |value: Option<&str>| {
            let value = value.map(str::to_owned);
            said(&nobody_said(&|key: &str| {
                (key == "HATCHLING_AGENT_ALLOW_NOBODY")
                    .then(|| value.clone())
                    .flatten()
            }))
        };
        assert_eq!(with(None).0, "fine");
        assert_eq!(with(Some("false")).0, "fine");
        let (kind, words) = with(Some("true"));
        assert_eq!(kind, "note");
        assert!(
            words.contains("any process running as nobody could act as the agent"),
            "{words}"
        );
        assert_eq!(with(Some("perhaps")).0, "unchecked");
    }

    /// What waits: schedules held, and whether none can fire.
    const fn count(held: usize, stuck: bool) -> crate::held_notice::Count {
        crate::held_notice::Count {
            held,
            stuck,
            left: 0,
            hooks_unread: false,
        }
    }

    /// The chat's notice of a schedule that can't be read sends the owner here
    /// for how to restore a backup, so that's said, whether or not the hooks
    /// read, with what else that brings back (#1260).
    #[test]
    fn what_the_chat_says_doctor_tells_of_a_damaged_schedule_it_tells() {
        let notice = crate::held_notice::stuck_words(&[String::from("sch-1")]);
        assert!(
            notice.ends_with("If you have a backup, `hatchling-broker doctor`, run as root, says how to restore it instead."),
            "{notice}"
        );
        let of = |hooks_unread| {
            let mut waiting = count(0, true);
            waiting.hooks_unread = hooks_unread;
            let Finding::Waits { fix, .. } = held_said(Ok(waiting)) else {
                unreachable!("none runs");
            };
            fix
        };
        for fix in [of(false), of(true)] {
            for part in [
                "removes it alone",
                "`hatchling-broker restore <backup>`, run as root,",
            ] {
                assert!(fix.contains(part), "{fix}");
            }
        }
        // It takes root, and a backup that has the schedule; not everything
        // Hatchling keeps is in one (docs/backup-and-reset.md).
        let fix = of(false);
        assert!(
            fix.contains("If you have a backup from when that schedule could still be read, `hatchling-broker restore <backup>`, run as root, brings it back instead, and everything else in the backup with it, as it was then."),
            "{fix}"
        );
    }

    /// Hooks that can't be read are said, whatever else waits: none starts,
    /// and nothing else would say so (#1293).
    #[test]
    fn held_hooks_that_cannot_be_read_are_said() {
        for (held, left) in [(0, 0), (2, 0), (2, 1)] {
            let mut waiting = count(held, false);
            waiting.left = left;
            waiting.hooks_unread = true;
            let Finding::Waits { what, fix } = held_said(Ok(waiting)) else {
                unreachable!("none starts");
            };
            assert!(
                what.starts_with("nothing that starts on an event runs: "),
                "{what}"
            );
            let rest = format!(" {held} on hold, and {left} can't run yet");
            assert!(what.ends_with(&rest), "{what}");
            assert!(fix.contains("journalctl -u hatchling"), "{fix}");
            assert!(
                fix.contains("restore <backup>`, run as root, puts back all that's in it"),
                "{fix}"
            );
            waiting.stuck = true;
            let Finding::Waits { what, .. } = held_said(Ok(waiting)) else {
                unreachable!("none runs");
            };
            let both = "none of your schedules runs, and nothing that starts on an event does: ";
            assert!(what.starts_with(both), "{what}");
        }
    }

    /// Doctor says when the broker couldn't read which sites the owner
    /// blocked (WO-077), and how to mend it: told, and no problem, as one
    /// would stop an update.
    #[test]
    fn a_list_of_blocked_sites_that_cant_be_read_is_said() {
        let dir = scratch("blocked-unread");
        let mut scheduler = crate::config::SchedulerConfig::disabled();
        scheduler.root = dir.join("schedules");
        let settings = |scheduling: bool| {
            let root = scheduler.root.display().to_string();
            move |name: &str| {
                if name == env::HATCHLING_WEB_GRANTS_DIR.name {
                    Some(String::from("/srv/sites"))
                } else if name == env::HATCHLING_SCHEDULER_DIR.name && scheduling {
                    Some(root.clone())
                } else {
                    None
                }
            }
        };
        assert_eq!(
            check_blocked(&|_| None),
            Finding::Fine(String::from("none: no store is given for them"))
        );
        assert!(matches!(
            check_blocked(&settings(false)),
            Finding::Unchecked(why) if why.contains("journalctl")
        ));
        assert_eq!(
            check_blocked(&settings(true)),
            Finding::Fine(String::from("the list reads"))
        );
        let owner = scheduler.owner_dir();
        std::fs::create_dir_all(&owner).unwrap();
        let file = owner.join("blocked-sites-unread");
        let never = b"no site is blocked, and the store can't be opened\n";
        for (kept, says, mends) in [
            (
                &b""[..],
                "can't open any site",
                [
                    "restore <backup>`, run as root, puts back all that's in it",
                    "delete the file /srv/sites/blocked",
                ],
            ),
            (
                &never[..],
                "no site is blocked, but the store for them can't be opened",
                [
                    "restore <backup>`, run as root, puts back all that's in it",
                    "move all that's in /srv/sites elsewhere",
                ],
            ),
        ] {
            std::fs::write(&file, kept).unwrap();
            let Finding::Waits { what, fix } = check_blocked(&settings(true)) else {
                unreachable!("not said");
            };
            assert!(what.contains(says), "{what}");
            assert!(fix.contains("journalctl"), "{fix}");
            for part in mends {
                assert!(fix.contains(part), "{fix}");
            }
        }
    }

    /// A list of side chats the broker couldn't read waits for the owner, and
    /// is no problem that would stop an update (WO-078): the main chat works.
    #[test]
    fn a_list_of_side_chats_that_cant_be_read_is_said() {
        let dir = scratch("chats-unread");
        let root = dir.join("schedules").display().to_string();
        let owner = crate::config::owner_dir_of(Path::new(&root));
        std::fs::create_dir_all(&owner).unwrap();
        let fine = Finding::Fine(String::from("the list of them reads"));
        assert_eq!(check_side_chats(&|_| Some(root.clone())), fine);
        std::fs::write(owner.join("chats-unread"), "").unwrap();
        let found = check_side_chats(&|_| Some(root.clone()));
        let (text, problems) = rendered("here", &[("side chats", found)]);
        assert_eq!(problems, 0);
        assert!(
            text.contains("WAITING  side chats     the list of your side chats can't be read"),
            "{text}"
        );
        assert!(text.contains("The main chat works"), "{text}");
        for unset in [
            env::HATCHLING_SCHEDULER_DIR.name,
            env::HATCHLING_CONVERSATION_DIR.name,
        ] {
            let found = check_side_chats(&|name| (name != unset).then(|| root.clone()));
            assert!(matches!(found, Finding::Fine(_)), "{found:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Doctor reads the count the broker keeps, where the broker keeps it.
    #[test]
    fn held_schedules_wait_for_the_owner_and_an_unknown_count_is_said() {
        assert_eq!(
            held_said(Ok(count(0, false))),
            Finding::Fine(String::from("none is on hold"))
        );
        // Told, and no problem: one would stop an update.
        let dir = scratch("held-kept");
        let mut scheduler = crate::config::SchedulerConfig::disabled();
        scheduler.root = dir.join("schedules");
        crate::held_notice::keep(&scheduler.owner_dir(), count(2, false)).unwrap();
        let root = scheduler.root.display().to_string();
        let held = check_held(&|_| Some(root.clone()));
        let (text, problems) = rendered("here", &[("schedules", held)]);
        assert_eq!(problems, 0);
        let line = "  WAITING  schedules      2 on hold: not running until you look\n";
        assert!(text.contains(line), "{text}");
        assert!(text.contains("for you: Open the Schedule tab"), "{text}");
        let end = "\nNothing found wrong, and something above waits for you.\n";
        assert!(text.ends_with(end), "{text}");
        let Finding::Waits { what, .. } = held_said(Ok(count(2, true))) else {
            unreachable!("stuck, none fires");
        };
        assert_eq!(
            what,
            "none of your schedules runs, and what starts on an event may not either: Hatchling can't read them, or can't save to them"
        );
        for (kind, said) in [
            (std::io::ErrorKind::NotFound, "a minute after it starts"),
            (std::io::ErrorKind::InvalidData, "doesn't read"),
        ] {
            let Finding::Unchecked(why) = held_said(Err(kind.into())) else {
                unreachable!("not known");
            };
            assert!(why.contains(said), "{why}");
        }
        assert_eq!(
            check_held(&|_| None),
            Finding::Fine(String::from("scheduling is off"))
        );
    }

    /// On a disk turned read-only the count kept is an old one, so it isn't
    /// said. One that can't be held is told beside what is (#1293).
    #[test]
    fn an_old_count_on_a_read_only_disk_is_not_said() {
        let dir = scratch("held-read-only");
        let mut scheduler = crate::config::SchedulerConfig::disabled();
        scheduler.root = dir.join("schedules");
        crate::held_notice::keep(&scheduler.owner_dir(), count(0, false)).unwrap();
        let root = scheduler.root.display().to_string();
        let turned = |path: &Path| {
            assert_eq!(path, scheduler.owner_dir());
            true
        };
        let Finding::Waits { what, .. } = held_there(&|_| Some(root.clone()), &turned) else {
            unreachable!("none runs");
        };
        assert!(what.contains("read-only"), "{what}");
        let events = "and what starts on an event may not either";
        assert!(what.contains(events), "{what}");
        let unseen = |_: &Path| hatchling_sys::is_read_only(&dir.join("none"));
        assert_eq!(
            held_there(&|_| Some(root.clone()), &unseen),
            Finding::Fine(String::from("none is on hold"))
        );
        let mut waiting = count(2, false);
        waiting.left = 1;
        let Finding::Waits { what, .. } = held_said(Ok(waiting)) else {
            unreachable!("one can't run");
        };
        assert!(what.starts_with("1 can't run yet: "), "{what}");
        assert!(what.ends_with(" 2 more are on hold"), "{what}");
        for (held, said) in [(0, " None is on hold"), (1, " 1 more is on hold")] {
            waiting.held = held;
            let Finding::Waits { what, .. } = held_said(Ok(waiting)) else {
                unreachable!("one can't run");
            };
            assert!(what.ends_with(said), "{what}");
        }
    }

    /// Decisions aren't kept where the scheduler is off, and doctor says
    /// so (WO-037).
    #[test]
    fn decisions_not_kept_are_said() {
        let none = |_: &str| None;
        let (kind, words) = said(&decisions_said(&none));
        assert_eq!(kind, "note");
        assert!(words.contains("aren't kept"), "{words}");
        let set = |key: &str| (key == "HATCHLING_SCHEDULER_DIR").then(|| String::from("/srv/s"));
        assert_eq!(said(&decisions_said(&set)).0, "fine");
        let blank = |key: &str| (key == "HATCHLING_SCHEDULER_DIR").then(|| String::from(" "));
        assert_eq!(said(&decisions_said(&blank)).0, "note");
    }

    /// How the vault opens, in each case: by itself, or after each restart
    /// with the owner; and, waiting now, what to do.
    /// The drop-in's setting is found among the unit's, and only that one.
    #[test]
    fn the_units_cell_cgroup_is_read_from_its_environment() {
        assert_eq!(
            cell_cgroup_in("A=1 HATCHLING_CELL_CGROUP=/sys/fs/cgroup/x B=2"),
            Some(String::from("/sys/fs/cgroup/x"))
        );
        assert_eq!(cell_cgroup_in("A=1 B=2"), None);
        assert_eq!(cell_cgroup_in(""), None);
    }

    /// A cgroup short of a controller is found before anyone unlocks.
    #[test]
    fn a_cgroup_without_its_controllers_is_a_problem() {
        use hatchling_sys::cgroup::DelegationProblem;
        use hatchling_sys::cgroup::Together;
        // One that's there and lacks a controller: a reload gets it back.
        let (what, fix) = cell_limits_said("/c", &DelegationProblem::ParentLacks(vec!["cpu"]));
        assert_eq!(
            what,
            "the service's cgroup has no cpu controller, and cells won't run without one"
        );
        assert!(fix.contains("daemon-reload"), "{fix}");
        let found = cell_limits_found(Some(Together::NotYet), Some((what.clone(), fix)));
        assert_eq!(problem(found), (what, fix.to_owned()));
        for (together, said) in [
            (Together::NotYet, "each cell has its own cgroup"),
            (
                Together::Held(4_000_000_000),
                "each cell has its own cgroup, and all of them together hold at most 4.0 GB of memory",
            ),
            (
                Together::Unlimited,
                "each cell has its own cgroup, with no limit on the memory of all of them together (HATCHLING_ALL_CELLS_MAX_MEMORY)",
            ),
        ] {
            assert_eq!(
                cell_limits_found(Some(together), None),
                Finding::Fine(String::from(said))
            );
        }
    }

    /// A service's cgroup with a process this distro has no number for is
    /// another Hatchling's: that's said, with what helps, and nothing is run
    /// to put it right (#1099). The whole tree's root holds everyone's.
    #[test]
    fn a_cgroup_another_hatchling_holds_is_said_and_left_alone() {
        let dir = scratch("another-here");
        let cells = dir.join("cells").join("one");
        std::fs::create_dir_all(&cells).unwrap();
        let parent = dir.to_string_lossy().into_owned();
        let holds = |own: &str, cell: &str| {
            std::fs::write(dir.join("cgroup.procs"), own).unwrap();
            std::fs::write(cells.join("cgroup.procs"), cell).unwrap();
            another_here(&dir)
        };
        assert!(!holds("0\n", "0\n"), "a tree's root");
        std::fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
        assert!(!holds("", ""), "empty");
        assert!(!holds("100\n20\n", "10\n"), "this distro's own");
        assert!(holds("100\n0\n", "10\n"), "in the service's own");
        assert!(holds("100\n", "10\n0\n"), "in a cell's");
        let told = cell_limits_problem(Some(&*parent)).unwrap();
        assert_eq!(told, (String::from(ANOTHER_HERE), ANOTHER_HERE_FIX));
        assert_eq!(
            cell_limits_restored(Some(&*parent)),
            CellLimits::Problem(told.0, told.1)
        );
    }

    /// The installer's own doctor said cells each had a cgroup on a machine
    /// whose cgroups offered no controllers, and the broker then stopped at
    /// every start. A machine like that is a problem while the settings ask
    /// for a cgroup, and the fix is the installer's own.
    #[test]
    fn a_machine_with_no_controllers_is_a_problem_before_the_first_start() {
        use hatchling_sys::cgroup::DelegationProblem;
        let lacking = DelegationProblem::TreeLacks(vec!["pids", "memory", "cpu"]);
        let (what, fix) = cell_limits_said("/c", &lacking);
        assert!(
            what.starts_with("this machine's cgroups offer no pids, memory, cpu controller")
                && what.ends_with("the broker stops at every start"),
            "{what}"
        );
        assert!(
            fix.starts_with("Run the installer again")
                && fix.contains("hatchling.service.d/cgroup.conf"),
            "{fix}"
        );
        // A path that's no cgroup at all, by the filesystem itself.
        let (what, fix) = cell_limits_said("/c", &DelegationProblem::NotCgroup2);
        assert_eq!(
            what,
            "HATCHLING_CELL_CGROUP (/c) isn't in a cgroup v2 tree, and the broker stops at every start"
        );
        assert!(fix.contains("unset it"), "{fix}");
        let dir = scratch("not-a-cgroup");
        let (what, _) = problem(check_cell_limits(Some(&*dir.to_string_lossy())));
        assert!(what.contains("isn't in a cgroup v2 tree"), "{what}");
        // And one that isn't there yet is judged all the same: the
        // service's cgroup isn't, before the service's first start.
        let unmade = dir.join("not").join("made");
        let (what, _) = problem(check_cell_limits(Some(&*unmade.to_string_lossy())));
        assert!(what.contains("isn't in a cgroup v2 tree"), "{what}");
        // And a real one that offers every controller has nothing wrong.
        let offered =
            std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").unwrap_or_default();
        if ["pids", "memory", "cpu"]
            .iter()
            .all(|needed| offered.split_whitespace().any(|name| name == *needed))
        {
            assert_eq!(cell_limits_problem(Some("/sys/fs/cgroup")), None);
        }
    }

    /// A cgroup that is there and short of a controller is put right by
    /// having systemd apply the unit's settings again, and said to have
    /// been; one that isn't put right, and any other problem, is left as
    /// it was found, with nothing run for the others.
    #[test]
    fn a_cgroup_short_of_a_controller_is_given_it_back() {
        use hatchling_sys::cgroup::DelegationProblem::{NotCgroup2, ParentLacks, TreeLacks};
        use std::cell::Cell;
        let lacks = || Some(ParentLacks(vec!["cpu"]));
        // Put right: nothing is left, and what came back is named.
        let (reapplied, looked) = (Cell::new(0), Cell::new(0));
        let reapply = || reapplied.set(reapplied.get() + 1);
        let again = |found: Option<hatchling_sys::cgroup::DelegationProblem>| {
            let looked = &looked;
            move || {
                looked.set(looked.get() + 1);
                found
            }
        };
        assert_eq!(restored(lacks(), reapply, again(None)), (None, vec!["cpu"]));
        assert_eq!((reapplied.get(), looked.get()), (1, 1));
        // Asked, and still short: what the second look found is left.
        let still = Some(ParentLacks(vec!["cpu", "memory"]));
        assert_eq!(
            restored(lacks(), reapply, again(still.clone())),
            (still, Vec::new())
        );
        assert_eq!((reapplied.get(), looked.get()), (2, 2));
        // Nothing wrong, or something a reload can't give: nothing is run.
        for other in [None, Some(NotCgroup2), Some(TreeLacks(vec!["cpu"]))] {
            assert_eq!(
                restored(other.clone(), reapply, again(None)),
                (other, Vec::new())
            );
        }
        assert_eq!((reapplied.get(), looked.get()), (2, 2));
    }

    /// After systemd is asked, the cgroup is looked at until nothing is
    /// wrong or the looks run out, with a pause between two looks and none
    /// after the last.
    #[test]
    fn the_cgroup_is_looked_at_until_it_is_right_or_the_looks_run_out() {
        use std::cell::Cell;
        let run = |clear_at: u32, looks: u32| {
            let (looked, paused) = (Cell::new(0_u32), Cell::new(0_u32));
            let found = settled(
                || {
                    looked.set(looked.get() + 1);
                    (looked.get() < clear_at).then_some("short")
                },
                || paused.set(paused.get() + 1),
                looks,
            );
            (found, looked.get(), paused.get())
        };
        assert_eq!(run(1, 5), (None, 1, 0), "right at the first look");
        assert_eq!(run(3, 5), (None, 3, 2), "right at the third");
        assert_eq!(run(9, 3), (Some("short"), 3, 2), "never right");
        assert_eq!(run(4, 3), (Some("short"), 3, 2), "right a look too late");
        assert_eq!(run(9, 1), (Some("short"), 1, 0), "one look");
        assert_eq!((REAPPLIED_LOOKS, REAPPLIED_PAUSE.as_millis()), (20, 100));
    }

    /// A program is said to have ended well only when it did.
    #[test]
    fn a_program_is_said_to_have_ended_well_only_when_it_did() {
        assert!(ran("true", "daemon-reload"));
        assert!(!ran("false", "daemon-reload"));
        assert!(!ran("/no/such/hatchling-program", "daemon-reload"));
    }

    /// What became of a cgroup is one of three things: nothing was wrong,
    /// it was given controllers back, or something is wrong still.
    #[test]
    fn what_became_of_a_cgroup_is_said_as_one_of_three_things() {
        use hatchling_sys::cgroup::DelegationProblem::ParentLacks;
        assert_eq!(became("/c", None, Vec::new()), CellLimits::Fine);
        assert_eq!(
            became("/c", None, vec!["cpu"]),
            CellLimits::Restored(vec!["cpu"])
        );
        let lacks = ParentLacks(vec!["cpu"]);
        let (what, fix) = cell_limits_said("/c", &lacks);
        assert_eq!(
            became("/c", Some(lacks), Vec::new()),
            CellLimits::Problem(what, fix)
        );
        assert_eq!(fix, CELL_LIMITS_FIX);
    }

    /// Looked at and not put right, a problem is said as it is found.
    #[test]
    fn a_cgroup_only_looked_at_is_said_as_it_is_found() {
        assert_eq!(cell_limits_seen(None), CellLimits::Fine);
        let (what, fix) = cell_limits_problem(Some("/proc/not-a-cgroup")).unwrap();
        assert_eq!(
            cell_limits_seen(Some("/proc/not-a-cgroup")),
            CellLimits::Problem(what, fix)
        );
    }

    /// At a start, what was given back is said, and what can't be is said
    /// with its fix; nothing wrong says nothing. Only root looks.
    #[test]
    fn a_start_says_what_became_of_the_cell_limits() {
        let said = |limits| crate::test_log::captured(|| started_with(&limits));
        assert!(said(CellLimits::Fine).is_empty());
        let back = said(CellLimits::Restored(vec!["cpu", "pids"]));
        assert!(
            back.contains("INFO") && back.contains("controllers=cpu, pids"),
            "{back}"
        );
        let left = said(CellLimits::Problem(String::from("no cpu"), CELL_LIMITS_FIX));
        assert!(
            left.contains("ERROR") && left.contains("no cpu. Run `sudo systemctl"),
            "{left}"
        );
        let at = |uid| {
            crate::test_log::captured(|| cell_limits_at_start(Some("/proc/not-a-cgroup"), uid))
        };
        assert!(at(0).contains("ERROR"));
        assert!(at(1000).is_empty(), "only root can put it right");
        assert!(crate::test_log::captured(|| cell_limits_at_start(None, 0)).is_empty());
    }

    /// Only what's wrong with the service's own cgroup is put right as it
    /// starts, and where nothing is wrong, nothing is asked of systemd.
    #[test]
    fn a_start_puts_right_only_the_services_own_cgroup() {
        let asked = std::cell::Cell::new(0);
        let start = |seen: CellLimits, own: Option<&str>| {
            asked.set(0);
            right_at_start(
                seen,
                Some("/c"),
                || {
                    asked.set(asked.get() + 1);
                    own.map(String::from)
                },
                || CellLimits::Restored(vec!["cpu"]),
            )
        };
        let wrong = || CellLimits::Problem(String::from("no cpu"), CELL_LIMITS_FIX);
        assert_eq!(start(CellLimits::Fine, Some("/c")), CellLimits::Fine);
        assert_eq!(asked.get(), 0, "systemd is asked nothing");
        assert_eq!(start(wrong(), Some("/d")), wrong(), "one made by hand");
        assert_eq!(start(wrong(), None), wrong(), "the unit gives none");
        assert_eq!(
            start(wrong(), Some("/c")),
            CellLimits::Restored(vec!["cpu"])
        );
    }

    /// The service's cgroup is what systemd says of the unit, and none
    /// where it says nothing of one, or doesn't answer.
    #[test]
    fn the_services_cgroup_is_asked_of_systemd() {
        let told = |says: Option<&str>| {
            service_cell_cgroup(|asked| {
                assert_eq!(asked.first(), Some(&"show"), "only looked at");
                assert!(asked.contains(&"hatchling") && asked.contains(&"Environment"));
                says.map(|says| says.as_bytes().to_vec())
            })
        };
        assert_eq!(
            told(Some("A=1 HATCHLING_CELL_CGROUP=/c\n")).as_deref(),
            Some("/c")
        );
        assert_eq!(told(Some("A=1\n")), None);
        assert_eq!(told(None), None);
        // Asked as any program is; one that isn't there gives nothing.
        assert_eq!(
            systemctl(&["--version"]),
            answered("systemctl", &["--version"], ANSWER_WITHIN)
        );
    }

    /// A program that doesn't end is waited for only so long, and ended.
    #[test]
    fn a_program_that_never_answers_holds_nothing_up() {
        let soon = Duration::from_millis(100);
        let begun = std::time::Instant::now();
        assert_eq!(answered("sleep", &["60"], soon), None);
        assert!(begun.elapsed() < Duration::from_secs(20));
        assert_eq!(
            answered("echo", &["cpu"], ANSWER_WITHIN),
            Some(b"cpu\n".to_vec())
        );
        assert_eq!(answered("false", &[], ANSWER_WITHIN), None);
        assert_eq!(answered("/no/such/program", &[], ANSWER_WITHIN), None);
    }

    /// The broker's start puts its cgroup right before the vault keeper
    /// starts, so while it has no key, and before the spawner, which stops
    /// it when a controller is missing.
    #[test]
    fn the_start_puts_the_cgroup_right_before_it_has_a_key() {
        let start = crate::test_source::shipped(include_str!("serve.rs"));
        let at = |step: &str| start.find(step).unwrap();
        let right = at("doctor::cell_limits_at_start(");
        assert!(
            at("sweep::take_lock(config)") < right,
            "one broker at a time"
        );
        assert!(right < at("broker_user::act_for_broker(config)"), "as root");
        assert!(right < at("keeper::start()"));
        assert!(right < at("spawner::start(spawners)"));
    }

    /// With no cgroup set, or one that has nothing wrong, nothing is done;
    /// one that isn't a cgroup is a problem still, with nothing run.
    #[test]
    fn what_needs_no_putting_right_is_left_alone() {
        assert_eq!(cell_limits_restored(None), CellLimits::Fine);
        let CellLimits::Problem(what, fix) = cell_limits_restored(Some("/proc/not-a-cgroup"))
        else {
            return assert_eq!(
                cell_limits_restored(Some("/proc/not-a-cgroup")),
                CellLimits::Problem(String::new(), "")
            );
        };
        assert!(what.contains("isn't in a cgroup v2 tree"), "{what}");
        assert_eq!(fix, NOT_A_CGROUP_FIX);
        let offered =
            std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").unwrap_or_default();
        if ["pids", "memory", "cpu"]
            .iter()
            .all(|needed| offered.split_whitespace().any(|name| name == *needed))
        {
            assert_eq!(
                cell_limits_restored(Some("/sys/fs/cgroup")),
                CellLimits::Fine
            );
        }
    }

    /// Cells held by process limits alone work, and are weaker: said as
    /// something to know, with how to change it, not as nothing.
    #[test]
    fn process_limits_alone_are_noted_as_weaker() {
        assert_eq!(cell_limits_problem(None), None);
        let Finding::Note { what, fix } = check_cell_limits(None) else {
            return assert_eq!(
                check_cell_limits(None),
                Finding::problem("", ""),
                "not a note"
            );
        };
        assert!(
            what.starts_with("cells are held by process limits alone")
                && what.contains("nothing bounds a cell's memory or CPU as a whole"),
            "{what}"
        );
        assert!(fix.contains("run the installer again"), "{fix}");
    }

    #[test]
    fn the_vault_says_how_it_opens_after_a_restart() {
        use hatchling_vault::Tier;
        let here = |keys: &[&str], wsl: bool| Machine {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            wsl,
        };
        let fine = |finding: Finding| match finding {
            Finding::Fine(said) => said,
            other @ (Finding::Problem { .. }
            | Finding::Unchecked(_)
            | Finding::Waits { .. }
            | Finding::Note { .. }) => {
                format!("not fine: {other:?}")
            }
        };
        let fix = |finding: Finding| match finding {
            Finding::Problem { what, fix } => format!("{what} | {fix}"),
            other @ (Finding::Fine(_)
            | Finding::Unchecked(_)
            | Finding::Waits { .. }
            | Finding::Note { .. }) => {
                format!("not a problem: {other:?}")
            }
        };
        let two = fine(vault_said(
            Tier::HardwareKey,
            2,
            &here(&["hidraw0"], false),
            false,
        ));
        assert!(
            two.starts_with("opens with 2 security keys: after each restart"),
            "{two}"
        );
        assert!(
            !two.contains("Only one key") && !two.contains("None is"),
            "{two}"
        );
        let one = fine(vault_said(Tier::HardwareKey, 1, &here(&[], true), false));
        assert!(one.starts_with("opens with 1 security key:"), "{one}");
        assert!(one.contains("Only one key: add a second"), "{one}");
        assert!(one.contains("in WSL, attach it with usbipd"), "{one}");
        assert!(
            fine(vault_said(Tier::HardwareKey, 2, &here(&[], false), false))
                .contains("None is plugged in now")
        );
        // Waiting to be unlocked is the problem, with the way out.
        let waiting = fix(vault_said(Tier::HardwareKey, 2, &here(&[], true), true));
        assert!(waiting.starts_with("locked:"), "{waiting}");
        assert!(
            waiting.contains("usbipd attach --wsl")
                && waiting.contains("sudo hatchling-broker unlock"),
            "{waiting}"
        );
        let plugged = fix(vault_said(
            Tier::HardwareKey,
            2,
            &here(&["hidraw0"], true),
            true,
        ));
        assert!(
            !plugged.contains("usbipd") && plugged.contains("touch your security key"),
            "{plugged}"
        );
        assert!(
            fix(vault_said(Tier::Totp, 0, &here(&[], false), true)).contains("authenticator app")
        );
        // A keyring that doesn't load: the problem.
        let dir = std::env::temp_dir().join(format!(
            "hatchling-doctor-broken-keyring-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let keyring = dir.join("keyring");
        let named = BTreeMap::from([(
            String::from("HATCHLING_VAULT_KEYRING"),
            keyring.display().to_string(),
        )]);
        let found = || check_vault(&|key: &str| named.get(key).cloned(), &here(&[], false));
        // One the settings name that was never made: the setup finishes it.
        let (what, fix) = problem(found());
        assert!(
            what.contains("none is there") && what.contains(&*keyring.to_string_lossy()),
            "{what}"
        );
        assert!(fix.contains("vault-keyring setup"), "{fix}");
        // One that's there and isn't a keyring.
        std::fs::write(&keyring, b"not a keyring").unwrap();
        let (what, _) = problem(found());
        assert!(what.contains("doesn't load"), "{what}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The servers in their directory are each checked for their grants,
    /// and one that's wrong is a problem that names it; none is fine.
    #[test]
    fn the_model_servers_are_checked_for_their_grants() {
        use std::os::unix::fs::PermissionsExt as _;
        let servers = |pairs: &[(&str, &str)]| {
            let map: BTreeMap<String, String> = pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            check_servers(&|key: &str| map.get(key).cloned())
        };
        assert!(matches!(servers(&[]), Finding::Fine(seen) if seen == "none set up"));
        let dir =
            std::env::temp_dir().join(format!("hatchling-doctor-servers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.join("openai.json");
        std::fs::write(
            &file,
            r#"{"version": 1, "endpoint": "https://api.openai.com/v1", "model": "gpt-6.2-astra"}"#,
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let named = ("HATCHLING_SCHEDULER_MODEL_SERVERS", dir.to_str().unwrap());
        assert!(matches!(
            servers(&[named]),
            Finding::Problem { what, .. } if what.contains("egress doesn't grant openai (api.openai.com:443)")
        ));
        let egress = ("HATCHLING_EGRESS_GRANTS", "api.openai.com:443");
        let listed = ("HATCHLING_EGRESS_ALLOWLIST", "api.openai.com:443");
        assert!(matches!(
            servers(&[named, egress, listed]),
            Finding::Fine(seen) if seen == "openai: egress grants each"
        ));
        // With a chat, its grants must reach it too.
        let chat = ("HATCHLING_API_GRANTS", "channel-send:local");
        assert!(matches!(
            servers(&[named, egress, chat]),
            Finding::Problem { .. }
        ));
        assert!(matches!(
            servers(&[
                named,
                egress,
                listed,
                (
                    "HATCHLING_API_GRANTS",
                    "channel-send:local,egress:api.openai.com:443"
                )
            ]),
            Finding::Fine(_)
        ));
        std::fs::write(&file, "[]").unwrap();
        assert!(matches!(
            servers(&[named, egress]),
            Finding::Problem { what, .. } if what.contains("openai.json")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A server egress grants and its allowlist doesn't have is refused: the
    /// app isn't said to switch to it. It's a problem only for the server in
    /// use, and a note for any other.
    #[test]
    fn a_server_the_allowlist_doesnt_have_is_named() {
        let endpoint = "http://localhost:1/v1";
        let pairs = |list: &'static str| {
            [
                ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", endpoint),
                ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "m"),
                ("HATCHLING_EGRESS_GRANTS", "localhost:1"),
                ("HATCHLING_EGRESS_ALLOWLIST", list),
            ]
        };
        for missing in [
            "",
            "openrouter.ai:443",
            "public:localhost:1",
            "local:localhost:11",
        ] {
            assert!(
                matches!(
                    check_other(&set(&pairs(missing))),
                    Finding::Note { what, fix } if what.contains("egress refuses m (localhost:1)")
                        && fix == LIST_ADDRESS
                ),
                "{missing}"
            );
        }
        for listed in ["local:localhost:1", "a:443, local-keyless:localhost:1"] {
            assert!(
                matches!(check_other(&set(&pairs(listed))), Finding::Fine(_)),
                "{listed}"
            );
        }
        let servers = [("a", endpoint), ("b", "https://b.example/v1")];
        let refused = |list: &str, in_use: Option<&str>| {
            let pairs = [("HATCHLING_EGRESS_ALLOWLIST", list)];
            let settings = set(&pairs);
            unlisted(&settings, &servers, in_use)
        };
        assert_eq!(
            refused("local:localhost:1,b.example:443", Some(endpoint)),
            None
        );
        assert!(matches!(
            refused("b.example:443", Some(endpoint)),
            Some(Finding::Problem { what, .. }) if what.contains("a (localhost:1)") && !what.contains("b.example")
        ));
        assert!(matches!(
            refused("local:localhost:1", Some(endpoint)),
            Some(Finding::Note { what, .. }) if what.contains("b (b.example:443)")
        ));
    }

    /// What's said of a server the allowlist doesn't have can be done to
    /// the letter: the list still reads, and has it. A public source is in
    /// its way, and a server beside it that isn't granted says the same.
    #[test]
    fn a_server_is_listed_by_the_letter_of_the_fix() {
        let hosted = "https://openrouter.ai/api/v1";
        let local = "http://localhost:1/v1";
        for (list, endpoint, qualifier) in [
            (
                "local-keyless:localhost:11434,public:openrouter.ai:443",
                hosted,
                "",
            ),
            (
                "local-keyless:localhost:11434,public:gw.corp:443",
                "https://gw.corp/v1",
                "internal:",
            ),
            ("local-keyless:localhost:11434", hosted, ""),
            ("local-keyless:localhost:11434", local, "local:"),
            ("openrouter.ai:443", local, "local-keyless:"),
            ("", local, "local:"),
        ] {
            let said = |list: &str, grants: &str| {
                let pairs = [
                    ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", endpoint),
                    ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "m"),
                    ("HATCHLING_EGRESS_GRANTS", grants),
                    ("HATCHLING_EGRESS_ALLOWLIST", list),
                ];
                let settings = set(&pairs);
                (check_other(&settings), check_egress(&settings))
            };
            let destination = crate::model_choice::destination(endpoint).unwrap();
            assert!(
                matches!(said(list, &destination).0, Finding::Note { fix, .. } if fix == LIST_ADDRESS)
            );
            let (_, fix) = problem(said(list, "").0);
            assert!(fix.ends_with(LIST_ADDRESS), "{fix}");
            assert!(LIST_ADDRESS.contains(qualifier));
            assert!(LIST_ADDRESS.contains("in place of a public: entry for it"));
            let public = format!("public:{destination}");
            let mut entries: Vec<&str> = list
                .split(',')
                .filter(|entry| !entry.is_empty() && *entry != public)
                .collect();
            let added = format!("{qualifier}{destination}");
            entries.push(&added);
            let followed = entries.join(",");
            let (other, egress) = said(&followed, &destination);
            assert!(matches!(other, Finding::Fine(_)), "{followed}: {other:?}");
            assert!(matches!(egress, Finding::Fine(_)), "{followed}: {egress:?}");
            // It's in the list already, so only the grants are to be added.
            let (_, fix) = problem(said(&followed, "").0);
            assert!(!fix.contains("ALLOWLIST"), "{fix}");
        }
    }

    /// The server in use is one the allowlist must have, whatever else reads
    /// well: without it no chat reaches its model. An install whose chats
    /// work is told nothing, whichever server it uses, and so is a hosted
    /// one with no model yet.
    #[test]
    fn the_server_in_use_must_be_in_the_allowlist() {
        let dir =
            std::env::temp_dir().join(format!("hatchling-doctor-in-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |name: &str| dir.join(name).display().to_string();
        let (socket, vault, schedules) = (at("sock/broker.sock"), at("vault"), at("schedules"));
        let (hosted, local) = ("https://openrouter.ai/api/v1", "http://localhost:11434/v1");
        let settings = |first: &str, other: &str, list: &str| {
            let named = |endpoint: &str| if endpoint.is_empty() { "" } else { "m" };
            let pairs = [
                ("HATCHLING_BROKER_SOCKET", socket.as_str()),
                ("HATCHLING_AGENT_UID", "1000"),
                ("HATCHLING_VAULT_DIR", vault.as_str()),
                ("HATCHLING_SCHEDULER_DIR", schedules.as_str()),
                ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", first),
                ("HATCHLING_SCHEDULER_MODEL_NAME", named(first)),
                ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", other),
                ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", named(other)),
                ("HATCHLING_EGRESS_ALLOWLIST", list),
            ];
            set(&pairs)
        };
        let both = "openrouter.ai:443, local-keyless:localhost:11434";
        for (first, other, list) in [
            (local, "", "local-keyless:localhost:11434"),
            (local, "", "local:localhost:11434"),
            ("http://localhost/v1", "", "local:localhost:80"),
            (hosted, "", "openrouter.ai:443"),
            (
                hosted,
                "",
                "public:example.org:443,internal:openrouter.ai:443",
            ),
            (hosted, local, both),
            (hosted, local, "openrouter.ai:443"),
            ("", "", ""),
            ("", "", "public:example.org:443"),
            // Said of the model, with the fix for its address.
            ("http://127.0.0.1:11434/v1", "", ""),
        ] {
            let found = check_egress(&settings(first, other, list));
            assert!(
                matches!(found, Finding::Fine(_)),
                "{first}, {list}: {found:?}"
            );
        }
        for (first, other, list, missing) in [
            (local, "", "", "localhost:11434"),
            (local, "", "openrouter.ai:443", "localhost:11434"),
            (hosted, "", "public:openrouter.ai:443", "openrouter.ai:443"),
            (hosted, local, "local:localhost:11434", "openrouter.ai:443"),
        ] {
            let (what, fix) = problem(check_egress(&settings(first, other, list)));
            assert!(
                what.contains(&format!("refuses the server in use ({missing})")),
                "{what}"
            );
            assert_eq!(fix, LIST_ADDRESS);
        }
        // Switched to the other in the app: that one is needed, not the first.
        let config = Config::parse(settings(hosted, local, both)).unwrap();
        crate::model_choice::switch(&config.scheduler, true, &|_: &str| true).unwrap();
        for list in [both, "local-keyless:localhost:11434"] {
            let settings = settings(hosted, local, list);
            assert_eq!(in_use(&settings).as_deref(), Some(local));
            assert!(
                matches!(check_egress(&settings), Finding::Fine(_)),
                "{list}"
            );
        }
        let (what, _) = problem(check_egress(&settings(hosted, local, "openrouter.ai:443")));
        assert!(
            what.contains("the server in use (localhost:11434)"),
            "{what}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A server at an address no run can use is worth knowing, granted or
    /// not, and a problem only when it's the one in use. It hides nothing
    /// that is a problem beside it.
    #[test]
    fn a_model_server_no_run_can_use_is_named() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir =
            std::env::temp_dir().join(format!("hatchling-doctor-number-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.join("openai.json");
        let named = ("HATCHLING_SCHEDULER_MODEL_SERVERS", dir.to_str().unwrap());
        std::fs::write(
            &file,
            r#"{"version": 1, "endpoint": "http://127.0.0.1:1/v1", "model": "m"}"#,
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        for grants in ["127.0.0.1:1", ""] {
            assert!(matches!(
                check_servers(&set(&[named, ("HATCHLING_EGRESS_GRANTS", grants)])),
                Finding::Note { what, fix } if what.starts_with("openai: no run can use http://127.0.0.1:1/v1")
                    && fix == MEND_ADDRESS
            ));
        }
        let first = (
            "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
            "http://127.0.0.1:1/v1",
        );
        assert!(matches!(
            check_servers(&set(&[named, first])),
            Finding::Problem { .. }
        ));
        // One egress refuses is a note beside it, and a problem in use.
        let ungranted = dir.join("anthropic.json");
        std::fs::write(
            &ungranted,
            r#"{"version": 1, "endpoint": "https://api.anthropic.com/v1", "model": "m"}"#,
        )
        .unwrap();
        std::fs::set_permissions(&ungranted, std::fs::Permissions::from_mode(0o644)).unwrap();
        let granted = ("HATCHLING_EGRESS_GRANTS", "api.anthropic.com:443");
        let used = (
            "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
            "https://api.anthropic.com/v1",
        );
        assert!(matches!(
            check_servers(&set(&[named, granted, used])),
            Finding::Problem { what, .. } if what.contains("egress refuses anthropic")
        ));
        assert!(matches!(
            check_servers(&set(&[named, granted])),
            Finding::Note { fix, .. } if fix == MEND_ADDRESS
        ));
        // It hides nothing that is a problem beside it.
        assert!(matches!(
            check_servers(&set(&[named])),
            Finding::Problem { what, .. } if what.contains("anthropic (api.anthropic.com:443)")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The other model's server is one the app can switch to when egress
    /// grants it, to runs and to the chat; none set up is fine.
    #[test]
    fn the_other_server_is_checked_for_its_grants() {
        let other = |pairs: &[(&str, &str)]| {
            let map: BTreeMap<String, String> = pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            check_other(&|key: &str| map.get(key).cloned())
        };
        assert!(matches!(other(&[]), Finding::Fine(seen) if seen.starts_with("none set up")));
        let set_up = [
            (
                "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT",
                "https://openrouter.ai/api/v1",
            ),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "nemotron"),
        ];
        let with = |more: &[(&'static str, &'static str)]| {
            let mut pairs = set_up.to_vec();
            pairs.extend_from_slice(more);
            other(&pairs)
        };
        assert!(matches!(
            with(&[]),
            Finding::Problem { what, .. } if what.contains("egress doesn't grant openrouter.ai:443")
        ));
        let egress = (
            "HATCHLING_EGRESS_GRANTS",
            "localhost:11434, openrouter.ai:443",
        );
        let listed = (
            "HATCHLING_EGRESS_ALLOWLIST",
            "local-keyless:localhost:11434, openrouter.ai:443",
        );
        assert!(
            matches!(with(&[egress, listed]), Finding::Fine(seen) if seen.contains("switch to it in the app"))
        );
        // With a chat, its grants must reach it too.
        assert!(matches!(
            with(&[
                egress,
                (
                    "HATCHLING_API_GRANTS",
                    "channel-send:local,egress:localhost:11434"
                )
            ]),
            Finding::Problem { .. }
        ));
        assert!(matches!(
            with(&[
                egress,
                listed,
                (
                    "HATCHLING_API_GRANTS",
                    "channel-send:local,egress:openrouter.ai:443"
                )
            ]),
            Finding::Fine(_)
        ));
        assert!(matches!(
            other(&[
                ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", "ftp://models.example/v1"),
                ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "m"),
            ]),
            Finding::Problem { what, .. } if what.contains("can't read")
        ));
        // At an address no run can use, and not in use: worth knowing.
        assert!(matches!(
            other(&[
                ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", "http://127.0.0.1:11434/v1"),
                ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "m"),
                ("HATCHLING_EGRESS_GRANTS", "127.0.0.1:11434"),
            ]),
            Finding::Note { what, fix } if what.contains("no run can use http://127.0.0.1:11434/v1")
                && what.contains("isn't the server in use")
                && fix == MEND_ADDRESS
        ));
    }
    use crate::test_port::RefusingPort;

    /// What `found` says is wrong, and the fix: it must be a problem.
    fn problem(found: Finding) -> (String, String) {
        match found {
            Finding::Problem { what, fix } => (what, fix),
            other @ (Finding::Fine(_)
            | Finding::Unchecked(_)
            | Finding::Waits { .. }
            | Finding::Note { .. }) => {
                assert_eq!(other, Finding::problem("", ""), "not a problem");
                (String::new(), String::new())
            }
        }
    }

    /// The room disk's facts on a machine that has all it needs, with a
    /// room disk made and closed.
    fn room_facts() -> RoomFacts {
        RoomFacts {
            root: true,
            cryptsetup: Ok(String::from("cryptsetup 2.8.4")),
            kernel: Kernel {
                mapper: true,
                loop_control: true,
                dm_crypt: true,
            },
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                state: crate::room_disk::RoomDiskState::Closed,
                cap: 10 * 1024 * 1024 * 1024,
                image_bytes: Some(10 * 1024 * 1024 * 1024),
                on_disk: Some(300 * 1024 * 1024),
                used: None,
                free: None,
                host_free: Some(100 * 1024 * 1024 * 1024),
            })),
            growing: None,
            waiting: false,
        }
    }

    /// The room disk's facts, open, holding `used` of its 10 GiB with
    /// `free` free in it, all of it reserved below.
    fn room_open(used: u64, free: u64) -> RoomFacts {
        RoomFacts {
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                state: crate::room_disk::RoomDiskState::Open,
                on_disk: Some(10 * 1024 * 1024 * 1024 + 4096),
                used: Some(used),
                free: Some(free),
                ..room_facts().status.unwrap().unwrap()
            })),
            ..room_facts()
        }
    }

    /// The room disk's facts, with the room below it `host_free`.
    fn room_with_free(host_free: u64) -> RoomFacts {
        RoomFacts {
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                host_free: Some(host_free),
                ..room_facts().status.unwrap().unwrap()
            })),
            ..room_facts()
        }
    }

    /// What a note says, `what | fix`; anything else, that it isn't one.
    fn note_said(facts: &RoomFacts) -> String {
        match room_said(facts) {
            Finding::Note { what, fix } | Finding::Waits { what, fix } => {
                format!("{what} | {fix}")
            }
            other @ (Finding::Fine(_) | Finding::Unchecked(_) | Finding::Problem { .. }) => {
                format!("not a note: {other:?}")
            }
        }
    }

    /// The room disk off, for want of cryptsetup, device-mapper, `dm_crypt`
    /// or loop devices, is a note and not a problem: an install doesn't
    /// stop at it, and a report with one says nothing's wrong. Open while
    /// the vault is locked is a problem, and so is a room disk that can't
    /// be used.
    #[test]
    fn the_room_disk_off_is_a_note_and_open_while_locked_a_problem() {
        use crate::room_disk::RoomDiskState;
        let without = RoomFacts {
            cryptsetup: Err(String::from("no such file")),
            ..room_facts()
        };
        let said = note_said(&without);
        assert!(said.contains("cryptsetup-bin"), "{said}");
        let kernel = room_facts().kernel;
        for missing in [
            Kernel {
                mapper: false,
                ..kernel
            },
            Kernel {
                dm_crypt: false,
                ..kernel
            },
        ] {
            let said = note_said(&RoomFacts {
                kernel: missing,
                ..room_facts()
            });
            assert!(said.contains("dm_crypt"), "{said}");
        }
        let said = note_said(&RoomFacts {
            kernel: Kernel {
                loop_control: false,
                ..kernel
            },
            ..room_facts()
        });
        assert!(said.contains("loop devices"), "{said}");
        let not_root = RoomFacts {
            root: false,
            status: None,
            ..room_facts()
        };
        assert!(matches!(room_said(&not_root), Finding::Unchecked(said) if said.contains("sudo")));
        let unusable = RoomFacts {
            status: Some(Err(String::from("can't be trusted"))),
            ..room_facts()
        };
        assert!(problem(room_said(&unusable)).0.contains("can't be trusted"));
        let open = |waiting| RoomFacts {
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                state: RoomDiskState::Open,
                ..room_facts().status.unwrap().unwrap()
            })),
            waiting,
            ..room_facts()
        };
        let (what, fix) = problem(room_said(&open(true)));
        assert!(what.contains("open while the vault is locked"), "{what}");
        assert_eq!(fix, "sudo hatchling-broker room-disk close");
        assert!(matches!(room_said(&open(false)), Finding::Fine(said) if said.contains("; open;")));
        let mapped = |waiting| RoomFacts {
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                state: RoomDiskState::Mapped,
                ..room_facts().status.unwrap().unwrap()
            })),
            waiting,
            ..room_facts()
        };
        let (what, _) = problem(room_said(&mapped(true)));
        assert!(
            what.contains("unlocked, though not mounted, while the vault is locked"),
            "{what}"
        );
        assert!(
            matches!(room_said(&mapped(false)), Finding::Fine(said) if said.contains("unlocked but not mounted"))
        );
        // A note isn't a problem, and the last line says there is one.
        let (text, problems) = rendered("here", &[("room disk", note_of(&without))]);
        assert_eq!(problems, 0, "a note was counted as a problem");
        assert!(text.contains("  note     room disk"), "{text}");
        let end = "\nNothing found wrong, with 1 note to read above.\n";
        assert!(text.ends_with(end), "{text}");
        let waits = Finding::Waits {
            what: String::from("2 on hold"),
            fix: String::from("look"),
        };
        let note = || ("room disk", note_of(&without));
        let (text, _) = rendered("here", &[note(), ("schedules", waits), note()]);
        let end = "\nNothing found wrong, with 2 notes to read above, and something above waits for you.\n";
        assert!(text.ends_with(end), "{text}");
    }

    /// A room disk another process has is fine, and said so: the agent's
    /// computer has its disk while it runs, and a report with it says
    /// nothing's wrong. With the vault locked nothing should have the
    /// disk, and that is a problem. A refusal that only goes on to say so
    /// is a room disk that can't be used, as any other refusal is.
    #[test]
    fn a_room_disk_in_use_is_fine_unless_the_vault_is_locked() {
        let in_use = |waiting| RoomFacts {
            status: Some(Err(format!(
                "{}; stop Hatchling and retry maintenance",
                crate::room_disk::IN_USE
            ))),
            waiting,
            ..room_facts()
        };
        assert_eq!(
            room_said(&in_use(false)),
            Finding::Fine(String::from(
                "cryptsetup 2.8.4; in use now, by the agent's computer or by maintenance, so it isn't looked at"
            ))
        );
        let (text, problems) = rendered("here", &[("room disk", room_said(&in_use(false)))]);
        assert_eq!(problems, 0, "a room disk in use was counted as a problem");
        assert!(text.contains("  ok       room disk"), "{text}");
        assert!(text.contains("Nothing found wrong."), "{text}");
        let (what, fix) = problem(room_said(&in_use(true)));
        assert!(what.contains("in use while the vault is locked"), "{what}");
        assert!(fix.contains("sudo systemctl restart hatchling"), "{fix}");
        let other = RoomFacts {
            status: Some(Err(format!(
                "the room directory can't be trusted: {}",
                crate::room_disk::IN_USE
            ))),
            ..room_facts()
        };
        let (what, fix) = problem(room_said(&other));
        assert!(what.starts_with("the room disk can't be used: "), "{what}");
        assert!(fix.contains("HATCHLING_ROOM_DISK_DIR"), "{fix}");
    }

    /// A room disk that's fine is said in numbers: cryptsetup's version,
    /// its state, its cap, what it holds of the disk, and what's free
    /// below. Less room below than it can grow to is a note; room for all
    /// of it, to the byte, is enough.
    #[test]
    fn the_room_disk_is_said_in_numbers_and_too_little_room_is_a_note() {
        assert_eq!(
            room_said(&room_facts()),
            Finding::Fine(String::from(
                "cryptsetup 2.8.4; made, closed; 10.0 GiB, taking 300 MiB of the disk below; 100.0 GiB free below"
            ))
        );
        let none = RoomFacts {
            status: Some(Ok(crate::room_disk::RoomDiskStatus {
                state: crate::room_disk::RoomDiskState::Absent,
                image_bytes: None,
                on_disk: None,
                ..room_facts().status.unwrap().unwrap()
            })),
            ..room_facts()
        };
        assert_eq!(
            room_said(&none),
            Finding::Fine(String::from(
                "cryptsetup 2.8.4; none made yet; it's made at 10.0 GiB; 100.0 GiB free below"
            ))
        );
        let said = note_said(&room_with_free(1024 * 1024 * 1024));
        assert!(said.contains("less than it can grow to"), "{said}");
        assert!(
            matches!(
                room_said(&room_with_free(10 * 1024 * 1024 * 1024 - 300 * 1024 * 1024)),
                Finding::Fine(_)
            ),
            "room below for all the room disk can grow to was said to be too little"
        );
        assert_eq!(bytes_said(5 * 1024 * 1024), "5 MiB");
        assert_eq!(bytes_said(3 * 1024 * 1024 * 1024 / 2), "1.5 GiB");
    }

    /// Open, the room disk says what it holds and what's free in it; less
    /// than a tenth free is a note that says how to grow it, and a tenth,
    /// to the byte, is enough.
    #[test]
    fn an_open_room_disk_says_what_it_holds_and_nearly_full_says_to_grow_it() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(
            room_said(&room_open(3 * GIB / 2, 8 * GIB)),
            Finding::Fine(String::from(
                "cryptsetup 2.8.4; open; 10.0 GiB, holding 1.5 GiB with 8.0 GiB free, taking 10.0 GiB of the disk below; 100.0 GiB free below"
            ))
        );
        let said = note_said(&room_open(9 * GIB, GIB - 1));
        assert!(said.contains("less than a tenth of it is free"), "{said}");
        assert!(said.contains("room-disk grow <size>"), "{said}");
        assert!(
            matches!(room_said(&room_open(9 * GIB, GIB)), Finding::Fine(_)),
            "a tenth free was said to be too little"
        );
    }

    /// Doctor keeps the room disk's status and a grow under way from what
    /// it's told, as root; not as root, or with no status, there's no grow.
    #[test]
    fn doctor_keeps_the_status_and_a_grow_under_way() {
        let status = room_facts().status.unwrap().unwrap();
        assert_eq!(kept_of(None), (None, None));
        assert_eq!(
            kept_of(Some(Ok((status, Some(7))))),
            (Some(Ok(status)), Some(7))
        );
        assert_eq!(kept_of(Some(Ok((status, None)))), (Some(Ok(status)), None));
        assert_eq!(
            kept_of(Some(Err(String::from("in use")))),
            (Some(Err(String::from("in use"))), None)
        );
    }

    /// A grow under way is said: closed, it finishes when Hatchling starts;
    /// open, it didn't finish, and that's a note that says what to do.
    #[test]
    fn a_grow_under_way_is_said_and_one_left_unfinished_is_a_note() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let closed = RoomFacts {
            growing: Some(20 * GIB),
            ..room_facts()
        };
        assert_eq!(
            room_said(&closed),
            Finding::Fine(String::from(
                "cryptsetup 2.8.4; made, closed; 10.0 GiB, taking 300 MiB of the disk below; 100.0 GiB free below; growing to 20.0 GiB, which finishes when Hatchling starts"
            ))
        );
        let open = RoomFacts {
            growing: Some(20 * GIB),
            ..room_open(9 * GIB, GIB / 2)
        };
        let said = note_said(&open);
        assert!(
            said.contains("its grow to 20.0 GiB didn't finish"),
            "{said}"
        );
        assert!(said.contains("systemctl restart hatchling"), "{said}");
    }

    /// `dm_crypt` is loaded, or a module, or built in; or it isn't there.
    #[test]
    fn dm_crypt_is_seen_loaded_as_a_module_or_built_in() {
        let dir = crate::api_auth::tests::scratch("doctor-dm-crypt");
        let (loaded, modules) = (dir.0.join("dm_crypt"), dir.0.join("modules"));
        std::fs::create_dir(&modules).unwrap();
        assert!(!kernel_has_dm_crypt(&loaded, &modules));
        let list = |file: &str, text: &str| std::fs::write(modules.join(file), text).unwrap();
        list("modules.dep", "kernel/drivers/md/dm-mod.ko:\n");
        assert!(
            !kernel_has_dm_crypt(&loaded, &modules),
            "dm-mod taken for dm-crypt"
        );
        std::fs::create_dir(&loaded).unwrap();
        assert!(
            kernel_has_dm_crypt(&loaded, &modules),
            "a loaded dm_crypt wasn't seen"
        );
        std::fs::remove_dir(&loaded).unwrap();
        list(
            "modules.dep",
            "kernel/drivers/md/dm-crypt.ko: kernel/drivers/md/dm-mod.ko\n",
        );
        assert!(
            kernel_has_dm_crypt(&loaded, &modules),
            "a dm_crypt module wasn't seen"
        );
        std::fs::remove_file(modules.join("modules.dep")).unwrap();
        list("modules.builtin", "kernel/drivers/md/dm-crypt.ko\n");
        assert!(
            kernel_has_dm_crypt(&loaded, &modules),
            "a built-in dm_crypt wasn't seen"
        );
    }

    /// Doctor looks at the room disk here, as this test runs, and says what
    /// it finds; with settings that can't be read, it says so, and fails.
    #[test]
    fn doctor_looks_at_the_room_disk_here() {
        let here = RoomFacts::here(&crate::room_disk::RoomDisk::parse(|_| None).unwrap(), false);
        assert_eq!(here.root, hatchling_sys::euid() == 0);
        let _ = check_room_disk(&|_| None);
        assert_eq!(
            format!(
                "{:?}",
                doctor_main(&args(&["--env", "/nonexistent/hatchling.env"]))
            ),
            format!("{:?}", ExitCode::FAILURE)
        );
    }

    /// The cell probe comes first, then doctor's memory is closed, and only
    /// then is anything else looked at; the report's order is its own. Where
    /// the memory can't be closed, the keyring isn't read.
    #[test]
    fn doctor_tries_a_cell_then_closes_its_memory_then_reads_the_keyring() {
        let dir = scratch("closing");
        let keyring = dir.join("keyring.json");
        let lookup =
            |key: &str| (key == "HATCHLING_VAULT_KEYRING").then(|| keyring.display().to_string());
        let source = Source::File(dir.join("hatchling.env"));
        let tried = std::cell::Cell::new(false);
        let cells = |_: &dyn Fn(&str) -> Option<String>| {
            assert!(!keyring.exists(), "it closed before it tried a cell");
            tried.set(true);
            Finding::Fine(String::from("tried"))
        };
        let place = |checks: &[(&str, Finding)], name: &str| {
            checks.iter().position(|(check, _)| *check == name).unwrap()
        };
        // A keyring is put there as the memory is closed, so what's said of
        // it tells whether it was looked at before.
        let checks = checked(&lookup, &source, cells, || {
            assert!(tried.get(), "it closed before it tried a cell");
            std::fs::write(&keyring, b"not a keyring").unwrap();
            Ok(())
        });
        assert_eq!(place(&checks, "settings"), 0);
        assert_eq!(place(&checks, "agent program"), 1);
        assert_eq!(place(&checks, "cells"), 2);
        assert_eq!(place(&checks, "cell limits"), 3);
        let vault = &checks.get(place(&checks, "vault")).unwrap().1;
        assert!(
            matches!(vault, Finding::Problem { what, .. } if what.contains("doesn't load")),
            "the keyring was looked at before the memory was closed"
        );
        // It can't be closed: that's said, not what the keyring holds, and
        // the other checks are made.
        let checks = checked(
            &lookup,
            &source,
            |_| Finding::Fine(String::new()),
            || {
                Err(hatchling_sys::Error::Process {
                    operation: "prctl(SET_DUMPABLE)",
                    source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
                })
            },
        );
        let vault = &checks.get(place(&checks, "vault")).unwrap().1;
        assert!(
            matches!(vault, Finding::Unchecked(why) if why.contains("can't keep its memory to itself")),
            "the keyring was read by a process that isn't closed"
        );
        assert_eq!(place(&checks, "stores"), place(&checks, "vault") + 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What the program itself runs: after doctor, the process isn't
    /// dumpable. In a process of its own, as the tests' must stay so.
    #[test]
    fn doctor_leaves_its_process_not_dumpable() {
        use rustix::process::{DumpableBehavior, dumpable_behavior};
        let name = "doctor::tests::doctor_leaves_its_process_not_dumpable";
        let Some(code) = crate::own_processes::tests::in_its_own_process(name) else {
            let dir = scratch("dumpable");
            let settings = dir.join("hatchling.env");
            std::fs::write(&settings, "").unwrap();
            std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                dumpable_behavior().unwrap(),
                DumpableBehavior::Dumpable,
                "as it starts"
            );
            let _ = doctor_main(&args(&["--env", &settings.display().to_string()]));
            assert_eq!(
                dumpable_behavior().unwrap(),
                DumpableBehavior::NotDumpable,
                "after doctor"
            );
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        };
        assert_eq!(code, 0, "in its own process, it failed");
    }

    /// `facts`' finding, as it stands.
    fn note_of(facts: &RoomFacts) -> Finding {
        room_said(facts)
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-doctor-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_come_from_the_named_file_the_environment_or_the_service() {
        let dir = scratch("source");
        let service = dir.join("hatchling.env");
        let named = args(&["--env", "/etc/other.env"]);
        // No service file: the environment, set or not.
        assert_eq!(source(&[], false, &service), Source::Environment);
        std::fs::write(&service, "").unwrap();
        assert_eq!(source(&[], false, &service), Source::File(service.clone()));
        assert_eq!(source(&[], true, &service), Source::Environment);
        for set in [false, true] {
            assert_eq!(
                source(&named, set, &service),
                Source::File("/etc/other.env".into())
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_settings_file_reads_as_systemd_reads_it() {
        let read = parse_settings(
            "# a comment\n; another\n\n  HATCHLING_A=one\nHATCHLING_B = \"two words\"\nHATCHLING_C='three'\nHATCHLING_D=a=b\nno value here\nHATCHLING_E=\"unclosed\n",
        );
        let expected: BTreeMap<String, String> = [
            ("HATCHLING_A", "one"),
            ("HATCHLING_B", "two words"),
            ("HATCHLING_C", "three"),
            ("HATCHLING_D", "a=b"),
            ("HATCHLING_E", "\"unclosed"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
        assert_eq!(read, expected);
    }

    #[test]
    fn settings_that_dont_parse_are_named() {
        let (what, _) = problem(check_settings(&|_: &str| None));
        assert!(what.contains("HATCHLING_BROKER_SOCKET"), "{what}");
    }

    #[test]
    fn the_agent_program_must_be_a_program() {
        let dir = scratch("program");
        let program = dir.join("hatchling-agent");
        let missing = program.to_str().unwrap();
        assert!(matches!(check_program(None), Finding::Problem { .. }));
        assert!(matches!(
            check_program(Some(missing)),
            Finding::Problem { .. }
        ));
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            check_program(Some(missing)),
            Finding::Problem { .. }
        ));
        assert!(matches!(
            check_program(dir.to_str()),
            Finding::Problem { .. }
        ));
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            check_program(Some(missing)),
            Finding::Fine(missing.to_owned())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_cell_probe_says_whether_a_cell_can_be_made_and_leaves_nothing() {
        // The machine's own answer, either way: it must be fine where
        // cells are required to work, and a named problem where not.
        // As root, the cells' own user, as a service's; else one's own.
        let agent = if hatchling_sys::euid() == 0 {
            String::from("hatchling-cell")
        } else {
            hatchling_sys::euid().to_string()
        };
        let uid = crate::config::agent_uid_value(&agent).ok();
        let lookup = |key: &str| (key == env::HATCHLING_AGENT_UID.name).then(|| agent.clone());
        // Shared, as the temp directory is: the probe makes its directory
        // as the cells' user.
        let temp = scratch("probe-temp");
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o1777)).unwrap();
        let found = check_cells_in(&lookup, &temp);
        let required = std::env::var("HATCHLING_REQUIRE_CELL").is_ok_and(|value| value == "1");
        match &found {
            Finding::Fine(seen) => {
                assert_eq!(
                    seen,
                    &format!(
                        "a cell runs as uid {}, behind its syscall filter",
                        uid.unwrap()
                    )
                );
            }
            Finding::Problem { what, fix } => {
                assert!(!required, "cells are required: {what}");
                assert!(!what.is_empty() && !fix.is_empty());
            }
            Finding::Unchecked(why) => assert_eq!(why, "", "cells are always checked"),
            Finding::Note { what, .. } | Finding::Waits { what, .. } => {
                assert_eq!(what, "", "cells are never a note");
            }
        }
        // Its staging directory, randomly named, is gone.
        let left: Vec<_> = std::fs::read_dir(&temp)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert!(left.is_empty(), "the probe left {left:?}");
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn a_cell_the_kernel_refuses_is_named_by_its_step() {
        // Without root, a process maps only its own uid: another's map is
        // refused, wherever namespaces work.
        let euid = hatchling_sys::euid();
        if euid == 0 {
            return;
        }
        let stage =
            std::env::temp_dir().join(format!("hatchling-doctor-refused-{}", std::process::id()));
        let refused = probe_cell(&CellIdentity::direct(euid.saturating_add(1), 1), &stage);
        assert!(!stage.exists());
        let required = std::env::var("HATCHLING_REQUIRE_CELL").is_ok_and(|value| value == "1");
        if required {
            assert_eq!(refused, Err((Step::Maps, Some(1))));
        } else {
            assert!(refused.is_err());
        }
    }

    #[test]
    fn each_cell_step_has_its_own_advice() {
        let facts = |root, restriction| Facts { root, restriction };
        let user = facts(false, Restriction::None);
        let what = cell_advice;
        let (said, fix) = what(Step::User, Some(1), facts(false, Restriction::AppArmor));
        assert!(
            said.contains("AppArmor") && fix.contains("Quickstart without root"),
            "{said}"
        );
        // Ubuntu 24.04 makes the namespace, then refuses its first use:
        // a refusal of permission at any step is AppArmor's.
        for step in [
            Step::Maps,
            Step::Mount,
            Step::Net,
            Step::Ipc,
            Step::Root,
            Step::Pid,
        ] {
            for errno in [1, 13] {
                let (said, _) = what(step, Some(errno), facts(false, Restriction::AppArmor));
                assert!(said.starts_with("AppArmor"), "{step:?} {errno}: {said}");
            }
            // Another failure is the step's own.
            let (said, _) = what(step, Some(28), facts(false, Restriction::AppArmor));
            assert!(!said.starts_with("AppArmor"), "{step:?}: {said}");
        }
        let (said, _) = what(Step::Mount, None, facts(false, Restriction::AppArmor));
        assert!(said.ends_with("not a mount namespace"), "{said}");
        let (said, _) = what(Step::Ended, Some(1), facts(false, Restriction::AppArmor));
        assert!(said.starts_with("the cell probe ended"), "{said}");
        // Root is let through AppArmor: that isn't the cause there.
        let (said, _) = what(Step::Mount, Some(1), facts(true, Restriction::AppArmor));
        assert!(said.contains("not a mount namespace"), "{said}");
        let (said, fix) = what(Step::User, Some(1), facts(true, Restriction::AppArmor));
        assert!(
            said.ends_with(": Operation not permitted (os error 1)"),
            "{said}"
        );
        assert_eq!(fix, NOT_IN_A_CONTAINER);
        // Nor root, where none is allowed.
        for root in [false, true] {
            let (said, fix) = what(Step::User, None, facts(root, Restriction::NoneAllowed));
            assert!(
                said.contains("max_user_namespaces") && fix.contains("sysctl"),
                "{said}"
            );
        }
        let (said, fix) = what(Step::User, None, facts(false, Restriction::RootOnly));
        assert!(said.contains("unprivileged_userns_clone") && fix.starts_with(AS_A_SERVICE));
        let (said, _) = what(Step::User, None, facts(true, Restriction::RootOnly));
        assert!(!said.contains("unprivileged_userns_clone"), "{said}");
        let (said, fix) = what(Step::User, Some(1), user);
        assert!(
            said.starts_with("this machine refused a cell its user namespace: "),
            "{said}"
        );
        assert_eq!(fix, NOT_IN_A_CONTAINER);
        assert!(what(Step::Maps, None, user).1.contains("hatchling-cell"));
        for (step, kind) in [
            (Step::Mount, "mount"),
            (Step::Net, "network"),
            (Step::Ipc, "IPC"),
            (Step::Pid, "pid"),
        ] {
            let (said, fix) = what(step, None, user);
            assert!(said.ends_with(&format!("not a {kind} namespace")), "{said}");
            assert_eq!(fix, NOT_IN_A_CONTAINER);
        }
        assert!(what(Step::Root, None, user).0.contains("root filesystem"));
        assert!(what(Step::Ended, None, user).1.contains("uname -a"));
    }

    /// Cells that work say how they're mapped, behind their filter
    /// (WO-037).
    #[test]
    fn working_cells_say_how_theyre_mapped() {
        assert_eq!(
            said(&cells_fine(Mapping::Direct, 2001)),
            (
                "fine",
                String::from("a cell runs as uid 2001, behind its syscall filter")
            )
        );
        assert!(
            said(&cells_fine(Mapping::Subordinate, 2001))
                .1
                .starts_with("namespaces and the syscall filter work")
        );
    }

    /// A filter refused is a kernel without seccomp filtering, never put
    /// down to `AppArmor` (WO-037).
    #[test]
    fn a_filter_refused_has_its_own_advice() {
        let facts = |root, restriction| Facts { root, restriction };
        let (said, fix) = cell_advice(Step::Filter, Some(22), facts(false, Restriction::None));
        assert!(said.contains("couldn't take its syscall filter"), "{said}");
        assert!(
            said.contains("without seccomp filtering, no cell starts"),
            "{said}"
        );
        assert!(fix.contains("CONFIG_SECCOMP_FILTER"), "{fix}");
        let (said, _) = cell_advice(Step::Filter, Some(1), facts(false, Restriction::AppArmor));
        assert!(said.contains("syscall filter"), "{said}");
    }

    #[test]
    fn step_codes_go_both_ways() {
        for step in Step::ALL {
            assert_ne!(step.code(), 0);
            assert_eq!(Step::from_code(step.code()), step);
        }
        assert_eq!(Step::from_code(200), Step::Ended);
        assert_eq!(errno_byte(Some(13)), 13);
        assert_eq!(errno_byte(Some(300)), 0);
        assert_eq!(errno_byte(None), 0);
    }

    /// A server at a free local port that answers one request with
    /// `answer`, and the request it got.
    ///
    /// It waits at most 10 seconds for the request: one that never comes
    /// fails the test, rather than hanging it.
    fn server(answer: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let served = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if std::time::Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => return format!("no request: {err}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                request.extend_from_slice(&byte);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (address, served)
    }

    const MODELS: &str = "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"object\":\"list\",\"data\":[{\"id\":\"llama3.2:latest\"},{\"id\":\"qwen\\u001b[2J\"}]}";

    #[test]
    fn the_model_is_found_by_its_name_or_its_latest_tag() {
        for name in ["llama3.2", "llama3.2:latest"] {
            let (address, served) = server(MODELS);
            let endpoint = format!("http://{address}/v1/");
            assert_eq!(
                check_model(Some(&endpoint), Some(name)),
                Finding::Fine(format!("{name} at {endpoint}"))
            );
            let request = served.join().unwrap();
            assert!(
                request.starts_with(&format!("GET /v1/models HTTP/1.0\r\nHost: {address}\r\n")),
                "{request}"
            );
        }
    }

    /// The settings `pairs`, as a check looks them up.
    fn set(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    /// The first model's server at `endpoint`, as [`model_checked`] finds it.
    fn first_at(endpoint: &str) -> Finding {
        model_checked(&set(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", endpoint),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "m"),
        ]))
    }

    /// The address of the server in use is a problem when no run can use
    /// it, whatever answers there, and the fix keeps every other setting;
    /// one a run can use is asked about, though its server listens on
    /// 127.0.0.1 alone (#1422).
    #[test]
    fn an_address_no_run_can_use_is_named_with_its_fix() {
        let (what, fix) = problem(first_at("http://127.0.0.1:11434/v1"));
        assert!(
            what.contains("no run can use http://127.0.0.1:11434/v1 ("),
            "{what}"
        );
        assert_eq!(fix, MEND_ADDRESS);
        let command = format!("sudo hatchling-broker {}`", crate::model_mend::MEND_ADDRESS);
        assert!(fix.contains(&command), "{fix}");
        // Not this machine by number, so nothing here can write it right.
        for other in ["http://192.168.1.5:1/v1", "http://127.0.0.1:1/v1?x=1"] {
            let (what, fix) = problem(first_at(other));
            assert!(what.contains(other), "{what}");
            assert_eq!(fix, WRITE_ADDRESS);
        }
        let (what, _) = problem(first_at(""));
        assert!(!what.contains("no run can use"), "{what}");
        assert!(matches!(
            first_at("https://api.example/v1"),
            Finding::Unchecked(_)
        ));
        let refusing = RefusingPort::new();
        let port = refusing.addr().port();
        let (what, _) = problem(first_at(&format!("http://localhost:{port}/v1")));
        assert!(what.starts_with("nothing answers at localhost:"), "{what}");
        let (address, served) = server(MODELS);
        let port = address.rsplit_once(':').unwrap().1;
        let endpoint = format!("http://localhost:{port}/v1");
        assert_eq!(
            check_model(Some(&endpoint), Some("llama3.2")),
            Finding::Fine(format!("llama3.2 at {endpoint}"))
        );
        served.join().unwrap();
    }

    /// Any other server's address is worth knowing and no problem: an
    /// update runs doctor first, and chats work without it.
    #[test]
    fn an_address_of_a_server_not_in_use_stops_nothing() {
        let endpoint = "http://127.0.0.1:1/v1";
        let what = || String::from("no run can use it");
        assert!(matches!(
            address_said(what(), endpoint, Some(endpoint)),
            Finding::Problem { .. }
        ));
        for in_use in [None, Some("https://api.openai.com/v1")] {
            assert!(matches!(
                address_said(what(), endpoint, in_use),
                Finding::Note { fix, .. } if fix == MEND_ADDRESS
            ));
        }
    }

    /// One entry egress refuses refuses the whole allowlist, so no chat has
    /// its model: a problem, though the endpoint was put right by hand. A
    /// grant left over is worth knowing, and a problem when it's the only
    /// one the server in use has.
    #[test]
    fn an_entry_for_egress_no_run_can_use_is_named() {
        let endpoint = (
            "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
            "http://localhost:11434/v1",
        );
        let egress = |list: &str, runs: &str, app: &str| {
            check_egress(&set(&[
                endpoint,
                ("HATCHLING_EGRESS_ALLOWLIST", list),
                ("HATCHLING_EGRESS_GRANTS", runs),
                ("HATCHLING_API_GRANTS", app),
            ]))
        };
        let list = "local-keyless:localhost:11434,api.example:443,internal:gw.corp:443";
        let app = "channel-send:local,egress:localhost:11434";
        assert!(matches!(
            egress(list, "localhost:11434,api.example:443", app),
            Finding::Fine(_)
        ));
        let (what, fix) = problem(egress("", "", ""));
        assert!(what.contains("the server in use (localhost:11434)"));
        assert_eq!(fix, LIST_ADDRESS);
        for left in [
            "local-keyless:127.0.0.1:11434",
            "local-keyless:localhost:11434,local-keyless:127.0.0.1:11434",
            "127.0.0.1:1",
        ] {
            let (what, fix) = problem(egress(left, "localhost:11434", app));
            assert!(what.contains("HATCHLING_EGRESS_ALLOWLIST"), "{what}");
            assert!(what.contains("127.0.0.1:"), "{what}");
            assert_eq!(fix, MEND_ADDRESS);
        }
        for wrong in ["local:gw.corp:1", "*.example:443", "localhost:11434"] {
            let (what, fix) = problem(egress(wrong, "localhost:11434", app));
            assert!(what.contains("is refused"), "{what}");
            assert!(!fix.contains("mend-address"), "{fix}");
        }
        assert!(matches!(
            egress(list, "localhost:11434,127.0.0.1:11434,127.0.0.1:8080", app),
            Finding::Note { what, fix } if what.contains("127.0.0.1:11434 in HATCHLING_EGRESS_GRANTS")
                && what.contains("127.0.0.1:8080 in HATCHLING_EGRESS_GRANTS")
                && fix == MEND_ADDRESS
        ));
        let (what, _) = problem(egress(list, "127.0.0.1:11434", app));
        assert!(what.starts_with("HATCHLING_EGRESS_GRANTS grants"), "{what}");
        let (what, _) = problem(egress(
            list,
            "localhost:11434",
            "channel-send:local,egress:127.0.0.1:11434",
        ));
        assert!(what.starts_with("HATCHLING_API_GRANTS grants"), "{what}");
    }

    /// A model its server runs somewhere else is a problem: by its name,
    /// with nothing asked, or by what the server says of it.
    #[test]
    fn a_model_that_doesnt_run_here_is_a_problem() {
        use crate::model_window::answering;
        let refusing = RefusingPort::new();
        let (what, fix) = problem(check_model(
            Some(&format!("http://{}/v1", refusing.addr())),
            Some("gpt-oss:120b-cloud"),
        ));
        assert!(
            what.starts_with("gpt-oss:120b-cloud at http://")
                && what.contains("doesn't run on this machine"),
            "{what}"
        );
        assert!(fix.contains("use-local"), "{fix}");
        let tags = |name: &str, more: &str| {
            format!(
                r#"HTTP/1.0 200 OK{}{{"models":[{{"name":"{name}"{more}}}]}}"#,
                "\r\n\r\n"
            )
        };
        let remote = r#","remote_host":"https://ollama.com:443""#;
        for (name, listed, more, here) in [
            ("mine", "mine:latest", remote, false),
            ("mine:latest", "mine:latest", remote, false),
            ("mine", "other:latest", remote, true),
            ("mine", "mine:latest", "", true),
        ] {
            let (address, served) = answering(vec![tags(listed, more)]);
            let endpoint = format!("http://{address}/v1");
            let fine = Finding::Fine(String::from("as it was"));
            let found = kept_here(fine, Some(&endpoint), Some(name));
            served.join().unwrap();
            if here {
                assert_eq!(found, Finding::Fine(String::from("as it was")));
            } else {
                let start = format!("{name} at {endpoint} ");
                assert!(problem(found).0.starts_with(&start));
            }
        }
        // As doctor says it: found, and then found to run elsewhere.
        let (address, served) =
            answering(vec![String::from(MODELS), tags("llama3.2:latest", remote)]);
        let endpoint = format!("http://{address}/v1");
        let (what, _) = problem(model_said(Some(&endpoint), Some("llama3.2")));
        served.join().unwrap();
        assert!(what.contains("doesn't run on this machine"), "{what}");
        // A hosted model, or one already wrong, isn't asked about.
        let hosted = Finding::Fine(String::from("hosted"));
        assert_eq!(
            kept_here(hosted, Some("https://models.example/v1"), Some("m")),
            Finding::Fine(String::from("hosted"))
        );
        let (what, _) = problem(kept_here(
            Finding::problem("wrong", "fix"),
            Some("http://localhost:1/v1"),
            Some("m"),
        ));
        assert_eq!(what, "wrong");
    }

    #[test]
    fn a_missing_model_is_named_with_what_the_server_has() {
        let (address, served) = server(MODELS);
        let (what, fix) = problem(check_model(
            Some(&format!("http://{address}")),
            Some("mistral"),
        ));
        served.join().unwrap();
        // The server's escape reaches the terminal as text.
        assert!(
            what.ends_with("has no model mistral (it has: llama3.2:latest, qwen\\u{1b}[2J)"),
            "{what}"
        );
        assert!(!what.contains('\u{1b}'));
        assert!(fix.contains("ollama pull mistral"));
    }

    #[test]
    fn a_server_that_isnt_a_model_api_is_a_problem() {
        for answer in [
            "HTTP/1.0 404 Not Found\r\n\r\n{\"data\":[]}",
            "HTTP/1.0 200 OK\r\n\r\nnot json",
            "HTTP/1.0 200 OK\r\n\r\n{\"models\":[]}",
            "no head at all",
        ] {
            let (address, served) = server(answer);
            let found = check_model(Some(&format!("http://{address}/v1")), Some("llama3.2"));
            served.join().unwrap();
            let (what, _) = problem(found);
            assert!(
                what.contains("not with a list of models at /v1/models"),
                "{what}"
            );
        }
    }

    /// Once the model is found, Ollama is asked the window it gives it:
    /// one big enough is shown, and one too small is a problem with its
    /// fix. A model not found, or a hosted one, isn't asked about.
    #[test]
    fn a_found_models_window_is_shown_and_too_small_is_a_problem() {
        use crate::model_window::{answering, loaded};
        for (window, seen) in [(32768, true), (4096, false)] {
            let ps = loaded(&format!(
                r#"{{"name":"llama3.2:latest","context_length":{window}}}"#
            ));
            let (address, served) = answering(vec![String::from(MODELS), ps]);
            let endpoint = format!("http://{address}/v1");
            let found = with_window(
                check_model(Some(&endpoint), Some("llama3.2")),
                Some(&endpoint),
                Some("llama3.2"),
            );
            let heads = served.join().unwrap();
            assert!(
                heads
                    .get(1)
                    .is_some_and(|head| head.starts_with("GET /api/ps HTTP/1.0")),
                "{heads:?}"
            );
            if seen {
                assert_eq!(
                    found,
                    Finding::Fine(format!("llama3.2 at {endpoint}, with a 32768-token window"))
                );
            } else {
                let (what, fix) = problem(found);
                assert!(
                    what.ends_with(
                        "gives llama3.2 a 4096-token window, and one answer can take 6,000 tokens"
                    ),
                    "{what}"
                );
                assert!(fix.contains("OLLAMA_CONTEXT_LENGTH=32768"), "{fix}");
            }
        }
        let (address, served) = answering(vec![String::from(MODELS), loaded("")]);
        let endpoint = format!("http://{address}/v1");
        let missing = with_window(
            check_model(Some(&endpoint), Some("mistral")),
            Some(&endpoint),
            Some("mistral"),
        );
        assert!(matches!(missing, Finding::Problem { .. }));
        // The window's answer is still there for the next asker: doctor
        // didn't ask for it.
        assert_eq!(
            ask(&address, "/mine").unwrap(),
            Some(b"{\"models\":[]}".to_vec())
        );
        let heads = served.join().unwrap();
        assert!(
            heads
                .get(1)
                .is_some_and(|head| head.starts_with("GET /mine ")),
            "a missing model isn't asked about: {heads:?}"
        );
        let hosted = Finding::Unchecked(String::from("hosted"));
        assert_eq!(
            with_window(hosted.clone(), Some("https://api.example/v1"), Some("m")),
            hosted
        );
    }

    /// A loaded model's fit joins a model found: all on the GPU, or how
    /// much is on the CPU and what helps; a server that doesn't say adds
    /// nothing.
    #[test]
    fn a_found_models_fit_is_said() {
        use crate::model_window::Loaded;
        let fine = Finding::Fine(String::from("m at http://h/v1, with a 32768-token window"));
        let loaded = |size, on_gpu| {
            Some(Loaded {
                window: Some(32768),
                size,
                on_gpu,
            })
        };
        assert_eq!(
            fitted(fine.clone(), loaded(6_600_000_000, 6_600_000_000)),
            Finding::Fine(String::from(
                "m at http://h/v1, with a 32768-token window, all on the GPU (6.6 GB)"
            ))
        );
        assert_eq!(
            fitted(fine.clone(), loaded(10_700_000_000, 9_800_000_000)),
            Finding::Fine(String::from(
                "m at http://h/v1, with a 32768-token window, 0.9 GB of its 10.7 GB on the CPU, more slowly: free the GPU's memory, or give it a smaller window (OLLAMA_CONTEXT_LENGTH=16384)"
            ))
        );
        assert_eq!(fitted(fine.clone(), None), fine);
        assert_eq!(fitted(fine.clone(), loaded(0, 0)), fine, "no size, no fit");
        let missing = Finding::problem("missing", "fetch it");
        assert_eq!(fitted(missing.clone(), loaded(1, 0)), missing);
    }

    /// The smaller window to try is the recommended one when the model
    /// has more, else half, never under the agent's floor.
    #[test]
    fn a_smaller_window_is_one_that_helps() {
        assert_eq!(smaller_window(Some(131_072)), 32_768);
        assert_eq!(smaller_window(Some(32_769)), 32_768);
        assert_eq!(smaller_window(Some(32_768)), 16_384);
        assert_eq!(smaller_window(Some(16_384)), 8_192);
        assert_eq!(smaller_window(Some(12_000)), 8_192, "never under the floor");
        assert_eq!(smaller_window(None), 16_384);
    }

    /// The computer's memory is said, and low memory named.
    #[test]
    fn memory_is_said_and_low_named() {
        assert_eq!(
            check_memory(Some((12_300_000_000, 32_000_000_000))),
            Finding::Fine(String::from("12.3 GB of 32.0 GB free"))
        );
        let low = check_memory(Some((2_000_000_000, 32_000_000_000)));
        assert!(
            matches!(&low, Finding::Fine(seen) if seen.starts_with("2.0 GB of 32.0 GB free: low.")),
            "low memory is said, and is no problem: {low:?}"
        );
        assert!(matches!(check_memory(None), Finding::Unchecked(_)));
    }

    /// The window joins a model found, and nothing else; when the server
    /// doesn't say, the finding stands.
    #[test]
    fn a_window_joins_only_a_found_model() {
        let fine = Finding::Fine(String::from("m at http://h/v1"));
        assert_eq!(windowed(fine.clone(), "m", None), fine);
        assert_eq!(
            windowed(fine.clone(), "m", Some(8192)),
            Finding::Fine(String::from(
                "m at http://h/v1, with a 8192-token window (32768 or more works better)"
            ))
        );
        assert_eq!(
            windowed(fine.clone(), "m", Some(32767)),
            Finding::Fine(String::from(
                "m at http://h/v1, with a 32767-token window (32768 or more works better)"
            ))
        );
        assert_eq!(
            windowed(fine, "m", Some(32768)),
            Finding::Fine(String::from("m at http://h/v1, with a 32768-token window"))
        );
        let missing = Finding::problem("missing", "fetch it");
        assert_eq!(windowed(missing.clone(), "m", Some(16384)), missing);
        let (what, _) = problem(windowed(Finding::Fine(String::new()), "m", Some(8191)));
        assert!(what.contains("a 8191-token window"), "{what}");
    }

    #[test]
    fn no_model_server_unset_or_unreadable_is_a_problem_and_hosted_isnt_reached() {
        let refusing = RefusingPort::new();
        let address = refusing.addr();
        let (what, fix) = problem(check_model(
            Some(&format!("http://{address}/v1")),
            Some("llama3.2"),
        ));
        assert!(
            what.starts_with(&format!("nothing answers at {address}: ")),
            "{what}"
        );
        assert!(fix.contains("ollama serve"));
        for (endpoint, name) in [
            (None, Some("llama3.2")),
            (Some("http://localhost:1/v1"), None),
        ] {
            let (what, _) = problem(check_model(endpoint, name));
            assert!(what.starts_with("no model is set"));
        }
        for endpoint in ["localhost:11434/v1", "http://", "http://user@localhost/v1"] {
            let (what, _) = problem(check_model(Some(endpoint), Some("x")));
            assert!(what.starts_with("can't read"), "{what}");
        }
        assert!(matches!(
            check_model(Some("https://api.example/v1"), Some("x")),
            Finding::Unchecked(_)
        ));
    }

    #[test]
    fn a_status_is_read_from_the_head_only() {
        assert_eq!(
            body_if_ok(b"HTTP/1.1 200 OK\r\n\r\nbody"),
            Some(b"body".to_vec())
        );
        assert_eq!(body_if_ok(b"HTTP/1.1 200 OK\r\n\r\n"), Some(Vec::new()));
        assert_eq!(body_if_ok(b"HTTP/1.1 500 Error\r\n\r\n200"), None);
        assert_eq!(body_if_ok(b"HTTP/1.1 200 OK\r\n"), None);
    }

    #[test]
    fn the_report_counts_its_problems_and_shows_each_fix() {
        let fine = ("settings", Finding::Fine(String::from("they parse")));
        let skipped = ("model", Finding::Unchecked(String::from("hosted")));
        let problem = ("cells", Finding::problem("refused", "run elsewhere"));
        let (text, problems) = rendered("/etc/h.env", &[fine.clone(), skipped.clone()]);
        assert_eq!(problems, 0);
        assert_eq!(
            text,
            "Hatchling doctor, with the settings in /etc/h.env:\n\n  ok       settings       they parse\n  skipped  model          hosted\n\nNothing found wrong.\n"
        );
        let (text, problems) = rendered("x", &[fine, problem.clone()]);
        assert_eq!(problems, 1);
        let shown = format!(
            "  PROBLEM  cells          refused\n{}fix: run elsewhere\n",
            " ".repeat(26)
        );
        assert!(text.contains(&shown), "{text}");
        assert!(text.ends_with("\n1 problem to fix.\n"));
        let (text, problems) = rendered("x", &[problem.clone(), problem]);
        assert_eq!(problems, 2);
        assert!(text.ends_with("\n2 problems to fix.\n"));
        assert_eq!(report("x", &[skipped]), ExitCode::SUCCESS);
    }
}
