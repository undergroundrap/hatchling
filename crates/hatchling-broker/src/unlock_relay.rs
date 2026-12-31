//! Unlocking the vault after a start with nobody at its terminal.
//!
//! A vault at the hardware-key tier opens only with an enrolled security
//! key (or a backup code), and one at the TOTP tier only with a current
//! code: a person has to be there. Started from a terminal, the vault
//! keeper asks on it. Started as a service, at boot, it has none: it used
//! to fail, and systemd started it again and again, so an always-on agent
//! protected by a security key never came back after a reboot.
//!
//! Now the keeper waits, locked, on a socket of its own
//! ([`socket_path`], 0600, in a directory only its user and root can list,
//! though anyone may look for the socket by its name, as the app does to
//! say it's locked), and the operator unlocks it with
//! `sudo hatchling-broker unlock`
//! ([`unlock_main`]), in their own terminal:
//!
//! 1. The command, as root, opens the security keys plugged in now (the
//!    keeper's user may not) and passes them to the keeper over the
//!    socket. A key plugged in, or attached to WSL, after the boot is
//!    found then.
//! 2. The keeper runs the same unlock as at a terminal
//!    ([`crate::vault_keyring::unlock_asking`]), each question it asks
//!    (the key's PIN among them) relayed to the command, which asks it in
//!    the operator's terminal, a secret one without echo, and relays the
//!    answer.
//! 3. Unlocked, the keeper carries on starting, and the command says so.
//!    Not unlocked (a wrong PIN, no touch, no key), the command says why,
//!    and the keeper waits for the next try: it doesn't exit, so systemd
//!    doesn't start it again.
//!
//! **What it holds against.** The master key never leaves the keeper:
//! the socket carries questions, answers and the keys' descriptors, and
//! the unlock happens where it always did. Only root may connect (the
//! peer's credentials are checked), as only root could start the broker
//! at a terminal. The PIN crosses a local socket between root's command
//! and the keeper, in frames and buffers wiped after. What this doesn't
//! reach: the terminal's and stdin's own buffers in the command, and, for
//! an answer with a character JSON escapes (a quote, a backslash, a control
//! character), the JSON parser's scratch buffer in the keeper. Anyone who
//! can't be root on this machine can't unlock it, and a stolen machine,
//! powered off, opens nothing without the key.

use std::fs::File;
use std::io::{IsTerminal as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use hatchling_core::SocketPath;
use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::ui::Concealed;
use hatchling_vault::{Keyring, MasterKey, Tier};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Error;
use crate::config::VaultConfig;
use crate::environment as env;
use crate::vault_keyring::{Devices, KeyringConfig};
use crate::wsl_held::{Held, held_open, once_settled};

/// The subcommand that unlocks a waiting vault.
pub const UNLOCK_SUBCOMMAND: &str = "unlock";

/// The socket's file, in [`unlock_dir`].
const SOCKET: &str = "unlock.sock";

/// How long one question waits for the operator's answer: long enough to
/// find a key and remember a PIN.
const ANSWER_WAIT: Duration = Duration::from_secs(300);

/// How long the operator's command waits for the keeper's next word: past
/// the keeper's own wait for an answer.
const OPERATOR_WAIT: Duration = Duration::from_secs(600);

/// The most security keys passed in one try.
const MAX_KEYS: usize = 8;

/// The longest answer relayed: past any PIN, code or backup code.
const MAX_ANSWER: usize = 256;

/// What the keeper says to the operator's command.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ToOperator {
    /// A question, to answer in the operator's terminal; a secret one
    /// (a PIN) isn't shown as it's typed.
    Ask { prompt: String, secret: bool },
    /// A line to show the operator, with no answer wanted.
    Say { message: String },
    /// The vault is open: the keeper carries on starting.
    Unlocked,
    /// This try didn't open it, and why; the keeper waits for the next.
    Failed { reason: String },
}

/// What the operator's command says to the keeper.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ToKeeper {
    /// The security keys it opened, by node: as many descriptors follow.
    Keys { nodes: Vec<String> },
    /// The answer to the last question, wiped when dropped: it can be a
    /// PIN or a code.
    Answer { text: Concealed },
}

/// The directory of the unlock socket: beside the vault, its keeper's
/// user's alone.
#[must_use]
pub fn unlock_dir(vault: &VaultConfig) -> PathBuf {
    vault.root.with_extension("unlock")
}

/// The unlock socket.
#[must_use]
pub fn socket_path(vault: &VaultConfig) -> PathBuf {
    unlock_dir(vault).join(SOCKET)
}

/// Whether the vault the keyring settings name needs a person to open it.
///
/// A code does at the TOTP tier, and a key or a backup code at the
/// hardware-key tier. Without a keyring, or one that doesn't load, it
/// doesn't (the unlock says why the keyring doesn't load).
#[must_use]
pub fn needs_a_person(keyring: &KeyringConfig) -> bool {
    keyring
        .keyring
        .as_deref()
        .and_then(|path| Keyring::load(path).ok())
        .is_some_and(|ring| matches!(ring.tier(), Tier::Totp | Tier::HardwareKey))
}

/// The master key, for the keeper's start: asked for at its terminal when
/// it has one, or nobody need be asked; else waited for, locked, until
/// the operator unlocks it ([`unlock_main`]).
///
/// # Errors
///
/// As [`crate::vault_keyring::unlock`] at a terminal; waiting, only when
/// the socket can't be made.
pub fn master_key_for_start(vault: &VaultConfig) -> Result<MasterKey, Error> {
    let keyring = KeyringConfig::from_env()?;
    if std::io::stdin().is_terminal() || !needs_a_person(&keyring) {
        return crate::vault_keyring::unlock(vault, &keyring);
    }
    let listener = listen(&socket_path(vault))?;
    tracing::warn!(
        socket = %socket_path(vault).display(),
        "the vault is locked: it opens with a security key or a code. Run `sudo hatchling-broker unlock` on this machine to unlock it"
    );
    let key = wait(&listener, 0, &mut |stream| {
        unlock_over(stream, vault, &keyring)
    });
    let _ = std::fs::remove_file(socket_path(vault));
    key
}

/// A fresh socket at `path`, its directory made private if it isn't
/// there, and a socket left by an earlier start replaced. Bound the way
/// every socket is ([`crate::listener::bind_socket`]): owner-only from the
/// moment it exists, and anything at `path` but a socket of this user's is
/// left where it is, and stops the wait.
fn listen(path: &Path) -> Result<UnixListener, Error> {
    let failed = |why: String| Error::Keeper {
        reason: format!("cannot wait to be unlocked at {}: {why}", path.display()),
    };
    if let Some(dir) = path.parent() {
        if std::fs::symlink_metadata(dir).is_err() {
            hatchling_sys::create_private_dir(dir).map_err(|e| failed(e.to_string()))?;
        }
    }
    let socket: SocketPath = path
        .to_str()
        .and_then(|path| path.parse().ok())
        .ok_or_else(|| failed(String::from("its path isn't one a socket can have")))?;
    let listener =
        crate::listener::bind_socket(&socket, 0o600).map_err(|e| failed(e.to_string()))?;
    // Past this directory, not into it: the app's host may see that the
    // socket is there, so the app can say it's locked. Only root may use it.
    if let Some(dir) = path.parent() {
        hatchling_sys::chmod_dir(dir, 0o711).map_err(|e| failed(e.to_string()))?;
    }
    Ok(listener)
}

/// Waits on `listener` until a try by a peer of uid `allowed` opens the
/// vault through `attempt`, telling each try how it went. A peer of
/// another uid is refused, and told so; a try that fails is told why.
///
/// # Errors
///
/// Only when the listener itself fails.
fn wait(
    listener: &UnixListener,
    allowed: u32,
    attempt: &mut dyn FnMut(&UnixStream) -> Result<MasterKey, Error>,
) -> Result<MasterKey, Error> {
    wait_answering(listener, allowed, attempt, ANSWER_WAIT)
}

/// [`wait`], each question waiting `answer` for the operator's answer.
fn wait_answering(
    listener: &UnixListener,
    allowed: u32,
    attempt: &mut dyn FnMut(&UnixStream) -> Result<MasterKey, Error>,
    answer: Duration,
) -> Result<MasterKey, Error> {
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) => {
                return Err(Error::Keeper {
                    reason: format!("cannot wait to be unlocked: {error}"),
                });
            }
        };
        if !admitted(&stream, allowed) || stream.set_read_timeout(Some(answer)).is_err() {
            continue;
        }
        match attempt(&stream) {
            Ok(key) => {
                let _ = tell(&stream, &ToOperator::Unlocked);
                tracing::info!("the vault was unlocked");
                return Ok(key);
            }
            Err(error) => {
                tracing::warn!(%error, "an unlock didn't open the vault: it waits for the next");
                let _ = tell(
                    &stream,
                    &ToOperator::Failed {
                        reason: plainly(&error),
                    },
                );
            }
        }
    }
}

/// Whether the peer on `stream` is of uid `allowed`; one that isn't is
/// told so.
fn admitted(stream: &UnixStream, allowed: u32) -> bool {
    let peer = hatchling_sys::socket_peercred(stream.as_fd()).map(|cred| cred.uid);
    if peer.as_ref().ok() == Some(&allowed) {
        return true;
    }
    tracing::warn!(peer = ?peer.ok(), "an unlock was refused: only root may unlock the vault");
    let _ = tell(
        stream,
        &ToOperator::Failed {
            reason: String::from("only root may unlock the vault: run it with sudo"),
        },
    );
    false
}

/// One try over `stream`: the keys the operator's command passed, then
/// the vault's own unlock with them.
fn unlock_over(
    stream: &UnixStream,
    vault: &VaultConfig,
    keyring: &KeyringConfig,
) -> Result<MasterKey, Error> {
    let keys = take_keys(stream)?;
    let pin = Rc::new(stream.try_clone().map_err(|e| io(&e))?);
    let saying = stream.try_clone().map_err(|e| io(&e))?;
    let bus = hatchling_fido2::linux::Hidraw::opened(
        keys,
        Box::new(move || {
            relay(&pin, crate::vault_keyring::PIN_PROMPT, true)
                .ok()
                .filter(|pin| !pin.is_empty())
        }),
    )
    .noticing(Box::new(move |touch| {
        let message = crate::vault_keyring::touch_said(touch).to_owned();
        let _ = tell(&saying, &ToOperator::Say { message });
    }));
    unlock_relayed(
        stream,
        vault,
        keyring,
        &mut crate::vault_keyring::keys_here(bus),
    )
}

/// The vault's own unlock, as at a terminal, with `devices`, each of its
/// questions relayed over `stream`.
pub(crate) fn unlock_relayed(
    stream: &UnixStream,
    vault: &VaultConfig,
    keyring: &KeyringConfig,
    devices: &mut dyn Devices,
) -> Result<MasterKey, Error> {
    let mut ask = |prompt: &str| {
        relay(
            stream,
            prompt,
            crate::vault_keyring::asks_for_a_code(prompt),
        )
    };
    crate::vault_keyring::unlock_asking(vault, keyring, &mut ask, devices)
}

/// One try over `stream`, as [`wait`] makes it, with `devices` for the
/// keys: the keys taken, the unlock relayed, and the operator told how it
/// went.
///
/// # Errors
///
/// Why the vault didn't open, as the operator is told.
#[cfg(test)]
pub(crate) fn one_try(
    stream: &UnixStream,
    vault: &VaultConfig,
    keyring: &KeyringConfig,
    devices: &mut dyn Devices,
) -> Result<MasterKey, Error> {
    let opened = take_keys(stream).and_then(|keys| {
        assert!(keys.is_empty(), "a test passes no keys");
        unlock_relayed(stream, vault, keyring, devices)
    });
    let told = match &opened {
        Ok(_) => ToOperator::Unlocked,
        Err(error) => ToOperator::Failed {
            reason: error.to_string(),
        },
    };
    let _ = tell(stream, &told);
    opened
}

/// The security keys the operator's command passed on `stream`.
fn take_keys(stream: &UnixStream) -> Result<Vec<(String, File)>, Error> {
    let frame = Zeroizing::new(read_frame(stream).map_err(|e| framing(&e))?);
    let Ok(ToKeeper::Keys { nodes }) = serde_json::from_slice(&frame) else {
        return Err(protocol("it didn't say which security keys it opened"));
    };
    if nodes.len() > MAX_KEYS || !nodes.iter().all(|node| valid_node(node)) {
        return Err(protocol("it named security keys that aren't ones"));
    }
    nodes
        .into_iter()
        .map(|node| {
            let fd = hatchling_sys::net::recv_fd(stream.as_fd())
                .map_err(|e| protocol(&format!("a security key didn't come: {e}")))?;
            Ok((node, File::from(fd)))
        })
        .collect()
}

/// Whether `node` is a hidraw node's name.
fn valid_node(node: &str) -> bool {
    node.strip_prefix("hidraw")
        .is_some_and(|n| !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Asks `prompt` of the operator over `stream`, and returns the answer.
fn relay(stream: &UnixStream, prompt: &str, secret: bool) -> Result<Zeroizing<String>, Error> {
    tell(
        stream,
        &ToOperator::Ask {
            prompt: prompt.to_owned(),
            secret,
        },
    )?;
    let frame = Zeroizing::new(read_frame(stream).map_err(|e| framing(&e))?);
    match serde_json::from_slice::<ToKeeper>(&frame) {
        Ok(ToKeeper::Answer { text }) if text.expose().len() <= MAX_ANSWER => {
            Ok(Zeroizing::new(text.expose().to_owned()))
        }
        _ => Err(protocol("its answer wasn't one")),
    }
}

fn tell(stream: &UnixStream, message: &ToOperator) -> Result<(), Error> {
    let bytes = serde_json::to_vec(message).map_err(|e| protocol(&e.to_string()))?;
    write_frame(stream, &bytes).map_err(|e| framing(&e))
}

/// Why a try failed, as the operator is told: the reason itself, without
/// the error's kind in front.
fn plainly(error: &Error) -> String {
    if matches!(
        error,
        Error::Vault {
            source: hatchling_vault::Error::RotationUnfinished
        }
    ) {
        return String::from(
            "a change to the vault's key was interrupted: run `sudo hatchling-broker vault-keyring setup` to finish it",
        );
    }
    if let Error::Usage { reason }
    | Error::Keeper { reason }
    | Error::Vault {
        source: hatchling_vault::Error::Authenticator { reason },
    } = error
    {
        reason.clone()
    } else {
        error.to_string()
    }
}

fn framing(error: &hatchling_core::Error) -> Error {
    protocol(&error.to_string())
}

fn io(error: &std::io::Error) -> Error {
    protocol(&error.to_string())
}

fn protocol(why: &str) -> Error {
    Error::Keeper {
        reason: format!("the unlock ended: {why}"),
    }
}

/// What `unlock` says of the cells' cgroup before it asks for anything:
/// nothing when nothing was wrong, a line to say and go on when it was
/// put right, and, as the error, the line to stop with when it wasn't.
fn limits_told(program: &str, limits: crate::doctor::CellLimits) -> Result<Option<String>, String> {
    use crate::doctor::CellLimits;
    match limits {
        CellLimits::Fine => Ok(None),
        CellLimits::Restored(controllers) => Ok(Some(format!(
            "{program} unlock: the service's cgroup had lost its {} controller, and has it back.",
            controllers.join(", ")
        ))),
        CellLimits::Problem(what, fix) => Err(format!(
            "{program} unlock: not asking for your key yet: {what}. {fix}"
        )),
    }
}

/// What `unlock` says before it asks for anything when this Linux will be
/// closed by Windows soon after this window, and the vault locked again with
/// it (#1575). It asks all the same: the owner may keep the window open.
/// `keeps` is whether an install of Windows Setup's, `windows`, is to be kept
/// running.
fn held_said(windows: bool, keeps: Option<bool>, held: Held) -> Option<String> {
    use crate::doctor::{HOLD_FIX, KEEP_RUNNING_FIX, NOTHING_HOLDS};
    (held == Held::WindowOnly).then(|| match (windows, keeps) {
        (false, _) => format!("{NOTHING_HOLDS}. {HOLD_FIX}."),
        (true, Some(true)) => String::from(
            "nothing holds Hatchling open yet: open it from the Start menu too, or it stops soon after this window closes and is locked again.",
        ),
        (true, _) => format!(
            "Hatchling stops soon after its last window closes, and is locked again. To keep it running: {KEEP_RUNNING_FIX}."
        ),
    })
}

/// The same, from what `look` finds: up to ten times more, `pause` apart,
/// where the Start menu starts what holds it just before this.
fn held_said_once_settled(
    windows: bool,
    keeps: Option<bool>,
    look: impl FnMut() -> Held,
    pause: Duration,
) -> Option<String> {
    let more = if windows && keeps == Some(true) {
        10
    } else {
        0
    };
    held_said(windows, keeps, once_settled(look, more, pause))
}

/// `sudo hatchling-broker unlock`: unlocks a vault waiting for it, asking
/// what it needs in this terminal.
#[must_use]
pub fn unlock_main(program: &str, vault: &VaultConfig) -> ExitCode {
    let mut stderr = std::io::stderr().lock();
    if hatchling_sys::euid() != 0 {
        let _ = writeln!(
            stderr,
            "{program} unlock: run it with sudo: only root may unlock the vault"
        );
        return ExitCode::FAILURE;
    }
    // The service's own cgroup, short of a controller, is put right here,
    // where it can be: the owner is at the terminal with their key, and
    // shouldn't be sent away for something root can do itself. A cgroup
    // named in this command's own settings isn't the service's unit's to
    // give back, and is only looked at.
    let named = std::env::var(env::HATCHLING_CELL_CGROUP.name).ok();
    let own = if named.is_none() {
        crate::doctor::service_cell_cgroup(crate::doctor::systemctl)
    } else {
        None
    };
    let limits = named.as_deref().map_or_else(
        || crate::doctor::cell_limits_restored(own.as_deref()),
        |named| crate::doctor::cell_limits_seen(Some(named)),
    );
    match limits_told(program, limits) {
        Ok(None) => {}
        Ok(Some(restored)) => {
            let _ = writeln!(stderr, "{restored}");
        }
        Err(refused) => {
            let _ = writeln!(stderr, "{refused}");
            return ExitCode::FAILURE;
        }
    }
    let path = socket_path(vault);
    let Ok(stream) = reach(&path) else {
        let _ = writeln!(
            stderr,
            "{program} unlock: Hatchling isn't waiting to be unlocked: it's unlocked already, it isn't running (sudo systemctl start hatchling), or its vault opens without a key (sudo hatchling-broker doctor)"
        );
        return ExitCode::FAILURE;
    };
    let windows = crate::windows_setup::installed();
    let keeps = crate::windows_setup::keep_running(Path::new(crate::windows_setup::KEEP_RUNNING));
    let wsl = crate::doctor::under_wsl();
    let look = || held_open(wsl);
    let pause = Duration::from_millis(200);
    if let Some(warned) = held_said_once_settled(windows, keeps, look, pause) {
        let _ = writeln!(stderr, "{program} unlock: {warned}");
    }
    let keys = crate::keeper::open_security_keys();
    let _ = writeln!(
        stderr,
        "Unlocking Hatchling's vault. {}",
        first_said(keys.len(), wsl)
    );
    drop(stderr);
    let service = service_running();
    // Another distro may start while the PIN is typed or the key is touched
    // (#1573), and the broker, once it has its keys, runs nothing as root to
    // take the controller back: it would stop. So it's looked after until the
    // service is seen to have stayed.
    let put_right = move || crate::doctor::cell_limits_restored(own.as_deref());
    let (went, limits) = kept_right(put_right, LOOKS, || {
        operate(&stream, &keys, &mut terminal_answer).map(|()| {
            std::thread::sleep(SETTLE);
            !service || service_running()
        })
    });
    if let Some(told) = limits_after(program, limits, &went) {
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            crate::windows_setup::here(&told)
        );
    }
    match went {
        Ok(stayed) => {
            let said = crate::windows_setup::here(unlocked_said(stayed));
            let _ = writeln!(std::io::stderr().lock(), "{said}");
            if let Ok(config) = KeyringConfig::from_env() {
                for line in unfinished(&config, crate::vault_keyring::now()) {
                    let line = crate::windows_setup::here(&line);
                    let _ = writeln!(std::io::stderr().lock(), "{line}");
                }
            }
            if stayed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(reason) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program} unlock: not unlocked: {reason}. Hatchling is still waiting: run this again to try again."
            );
            ExitCode::FAILURE
        }
    }
}

/// How long between two looks at the service's cgroup while the owner is
/// asked, and after one that found what it can't put right: each look then has
/// systemd read its settings again.
const LOOKS: (Duration, Duration) = (Duration::from_millis(250), Duration::from_secs(2));

/// What `wait` comes to, and what `put_right` last found that wasn't fine
/// meanwhile. It's called at once and again after each pause of `looks`, on a
/// thread of its own, for as long as `wait` takes.
///
/// `wait` is never held up by it: one that's still busy then ends by itself,
/// as asking systemd may take half a minute.
fn kept_right<T>(
    put_right: impl Fn() -> crate::doctor::CellLimits + Send + 'static,
    (pause, long_pause): (Duration, Duration),
    wait: impl FnOnce() -> T,
) -> (T, crate::doctor::CellLimits) {
    use crate::doctor::CellLimits;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    // Closed as this function ends, however it does.
    let (_waiting, over) = channel::<()>();
    let found = std::sync::Arc::new(std::sync::Mutex::new(CellLimits::Fine));
    let last = std::sync::Arc::clone(&found);
    std::thread::spawn(move || {
        loop {
            let limits = put_right();
            let pause = if matches!(limits, CellLimits::Problem(..)) {
                long_pause
            } else {
                pause
            };
            let mut last = last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // One it once couldn't put right, and that is fine now, is over.
            if limits != CellLimits::Fine || matches!(*last, CellLimits::Problem(..)) {
                *last = limits;
            }
            drop(last);
            if over.recv_timeout(pause) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    let went = wait();
    let found = found
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (went, found.clone())
}

/// What `unlock` says at its end of what [`kept_right`] found: that a
/// controller is back, or, where the service didn't stay up, what's wrong and
/// the fix.
fn limits_after(
    program: &str,
    limits: crate::doctor::CellLimits,
    went: &Result<bool, String>,
) -> Option<String> {
    match limits {
        crate::doctor::CellLimits::Problem(what, fix) => {
            matches!(went, Ok(false)).then(|| format!("{program} unlock: {what}. {fix}"))
        }
        found @ (crate::doctor::CellLimits::Fine | crate::doctor::CellLimits::Restored(_)) => {
            limits_told(program, found).ok().flatten()
        }
    }
}

/// What's still unfinished about the keys at `now`, said after an unlock.
pub(crate) fn unfinished(config: &KeyringConfig, now: u64) -> Vec<String> {
    let unconfirmed = config
        .keyring
        .as_deref()
        .is_some_and(crate::key_setup::codes_unconfirmed)
        .then(|| {
            String::from(
                "Your backup codes were never confirmed saved: sudo hatchling-broker vault-keyring setup makes a fresh set.",
            )
        });
    unconfirmed
        .into_iter()
        .chain(crate::key_seen::reminders(config, now))
        .collect()
}

/// An answer to `prompt` in this terminal; a secret one isn't shown.
fn terminal_answer(prompt: &str, secret: bool) -> Result<Zeroizing<String>, String> {
    crate::vault_keyring::terminal_answer(prompt, secret).map_err(|refused| plainly(&refused))
}

/// How long to watch a service that's just been unlocked: one that can't
/// run stops within this.
const SETTLE: Duration = Duration::from_secs(2);

/// Whether the service is running now.
fn service_running() -> bool {
    std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", "hatchling"])
        .status()
        .is_ok_and(|status| status.success())
}

/// What to say once the vault's open: only what's true of the service.
const fn unlocked_said(stayed: bool) -> &'static str {
    if stayed {
        "Unlocked: Hatchling is starting. The app's address, as yourself: hatchling-host url"
    } else {
        "The vault opened, but Hatchling stopped straight after, and it's locked again. See: sudo hatchling-broker doctor, and journalctl -u hatchling"
    }
}

/// How the operator answers a question: the prompt, and whether it's a
/// secret, in; the answer out.
pub(crate) type Answer<'a> = &'a mut dyn FnMut(&str, bool) -> Result<Zeroizing<String>, String>;

/// The operator's side over `stream`: `keys` passed, then each question
/// answered by `answer`, until the keeper says how it went.
pub(crate) fn operate(
    stream: &UnixStream,
    keys: &[(String, File)],
    answer: Answer<'_>,
) -> Result<(), String> {
    let gone = |e: hatchling_core::Error| format!("Hatchling stopped answering: {e}");
    // Past a question, the likely reason is the plain one: it waited, and gave up.
    let late = |e: hatchling_core::Error| {
        tracing::debug!(error = %e, "the keeper went after a question");
        String::from(
            "Hatchling stopped waiting: it gives each question 5 minutes. Nothing has changed",
        )
    };
    let nodes: Vec<String> = keys.iter().map(|(node, _)| node.clone()).collect();
    let keys_frame = serde_json::to_vec(&ToKeeper::Keys { nodes }).map_err(|e| e.to_string())?;
    if let Err(error) = write_frame(stream, &keys_frame) {
        // A keeper that refused this command said why before it closed.
        return Err(last_word(stream).unwrap_or_else(|| gone(error)));
    }
    for (_, key) in keys {
        hatchling_sys::net::send_fd(stream.as_fd(), key.as_fd()).map_err(|e| e.to_string())?;
    }
    let mut asked = false;
    loop {
        let frame = match read_frame(stream) {
            Ok(frame) => frame,
            Err(error) if asked => return Err(late(error)),
            Err(error) => return Err(gone(error)),
        };
        match serde_json::from_slice::<ToOperator>(&frame) {
            Ok(ToOperator::Ask { prompt, secret }) => {
                let text = answer(&prompt, secret)?;
                let reply = answer_frame(&text).map_err(|e| e.to_string())?;
                write_frame(stream, &reply).map_err(late)?;
                asked = true;
            }
            Ok(ToOperator::Say { message }) => {
                let _ = writeln!(std::io::stderr(), "{message}");
            }
            Ok(ToOperator::Unlocked) => return Ok(()),
            Ok(ToOperator::Failed { reason }) => return Err(reason),
            Err(_) => {
                return Err(String::from(
                    "Hatchling said something this command doesn't read",
                ));
            }
        }
    }
}

/// The keeper waiting at `path`, reached: it asks for each step within its
/// own wait, so past [`OPERATOR_WAIT`] it's gone quiet, and the command
/// says so rather than hang.
fn reach(path: &Path) -> std::io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    let _ = stream.set_read_timeout(Some(OPERATOR_WAIT));
    Ok(stream)
}

/// `text` as the frame that answers a question: in a buffer sized up
/// front, as no character takes more than six bytes in JSON, and wiped when
/// dropped, so a buffer that grew leaves no copy of a PIN behind.
fn answer_frame(text: &str) -> serde_json::Result<Zeroizing<Vec<u8>>> {
    let answer = ToKeeper::Answer {
        text: Concealed::new(text.to_owned()),
    };
    let room = text.len().saturating_mul(6).saturating_add(64);
    let mut frame = Zeroizing::new(Vec::with_capacity(room));
    serde_json::to_writer(&mut *frame, &answer)?;
    Ok(frame)
}

/// What the keeper said last on `stream`, if it said why it stopped.
fn last_word(stream: &UnixStream) -> Option<String> {
    let frame = read_frame(stream).ok()?;
    match serde_json::from_slice::<ToOperator>(&frame) {
        Ok(ToOperator::Failed { reason }) => Some(reason),
        _ => None,
    }
}

/// What `unlock` says first where no security key is plugged in. It can't
/// tell what opens the vault (the keyring is the keeper's to read), so it
/// names each thing that might be asked for: a vault an authenticator app
/// protects has no key to plug in.
const NO_KEY_PLUGGED: &str = "No security key is plugged in, so it asks for a code: your authenticator app's, or a backup code. To use a security key, plug it in and run this again.";

/// What `unlock` says first, with `keys` security keys open to it, in WSL
/// if `wsl`.
const fn first_said(keys: usize, wsl: bool) -> &'static str {
    match keys {
        0 if wsl => NO_KEY_ATTACHED,
        0 => NO_KEY_PLUGGED,
        _ => "It'll say when to touch your key.",
    }
}

/// [`NO_KEY_PLUGGED`] in WSL (#894), where a key plugged into Windows is
/// seen only once it's attached, and a restart of WSL takes that away.
/// What's asked next says how to attach it; no code is offered first.
const NO_KEY_ATTACHED: &str = "No security key is attached to WSL. If a key opens your vault, it says next how to attach it. If your authenticator app does, type its code when asked.";

#[cfg(test)]
mod tests;
