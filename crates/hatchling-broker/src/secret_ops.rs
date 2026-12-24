//! `secret add`: a key into the vault, typed where nothing keeps it.
//!
//! A hosted model's key, or a search API's, goes into the vault under the
//! name the broker reads it by. The docs had the owner run a script that
//! wrote the key as a plaintext file and then sealed the vault: the key
//! sat on disk unsealed between the two, and the broker had to be
//! stopped meanwhile. Here it's read at a prompt that doesn't show it, or
//! from a pipe (a password manager's), and never from an argument or the
//! environment, which the process table and the shell's history keep. It's
//! sealed at once, in memory wiped after. The keeper reads the vault at
//! each request, so a running broker uses it from its next request.
//!
//! While it adds one, it holds the vault, before its key is read until the
//! secret is sealed: a command that re-seals the vault under a new key
//! (`rekey-vault`, `migrate-vault`, a guided setup) is refused meanwhile,
//! and one running refuses it, so no secret is sealed under a key that's
//! being replaced.
//!
//! What it adds or replaces has a line in the vault's access log, as each
//! read has: the secret's name, and which it was
//! ([`crate::vault_access::record_added`]).

use std::fmt::Write as _;
use std::io::{BufRead, IsTerminal as _, Read, Write};
use std::path::Path;

use hatchling_vault::{MAX_SECRET_BYTES, MasterKey, SealedVault, Secret, SecretName};
use zeroize::Zeroizing;

use crate::hidden_input::{self, Mark};
use crate::vault_access::Outcome;
use crate::{Config, Error};

/// How `secret` is used.
const USAGE: &str = "usage: hatchling-broker secret add <name> [--replace] | secret add --for <host:port> [--replace | --if-missing]";

/// What to do when the name is in the vault already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// Refuse, before anything is read.
    Refuse,
    /// Ask, and replace it.
    Replace,
    /// Keep it, and ask nothing: the command succeeds with it.
    Keep,
}

/// Runs `secret` with `args`, for the vault `config` names.
///
/// # Errors
///
/// [`Error::Usage`] for arguments it doesn't take, [`Error::Secret`] for
/// a name that's taken (without `--replace`), a secret that isn't one
/// line, or one that could be neither sealed nor recorded, and the vault's
/// errors.
pub fn run_secret(config: &Config, args: impl IntoIterator<Item = String>) -> Result<(), Error> {
    let said = seal(config, args, read_secret)?;
    writeln!(std::io::stdout().lock(), "{said}")
        .map_err(|err| refused(format!("cannot write the report: {err}")))
}

/// Seals what `read` gives as `args` say, and what's said of it.
fn seal(
    config: &Config,
    args: impl IntoIterator<Item = String>,
    read: impl FnOnce(&str) -> Result<Secret, Error>,
) -> Result<String, Error> {
    let args: Vec<String> = args.into_iter().collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (name, taken) = target(&args)?;
    let _writing = writing(&config.vault.root)?;
    let key = crate::vault_ops::load_master_key(&config.vault)?;
    let said = add(&config.vault.root, &key, &name, taken, read)?;
    // One kept if it was there may be the one refused.
    if taken != Taken::Keep && opens_a_model(&config.scheduler, &name) {
        say_changed(config);
    }
    Ok(said)
}

/// Whether `name` is the key of one of the owner's model servers: another
/// secret, a search key say, changes nothing for what waits on a model.
fn opens_a_model(scheduler: &crate::SchedulerConfig, name: &SecretName) -> bool {
    let first = scheduler.model_endpoint.as_deref();
    let others = scheduler.other_models.iter();
    first
        .into_iter()
        .chain(others.map(|other| other.endpoint.as_str()))
        .filter_map(crate::model_choice::destination)
        .any(|server| crate::serve::destination_to_secret_name(&server) == name.as_str())
}

/// Says to a running broker that a key was changed: what waits because one
/// was refused goes on at its next look (#1444). The key is in the vault
/// whether or not it can be said, and then what waits goes on within the
/// hour.
fn say_changed(config: &Config) {
    let now = hatchling_scheduler::Timestamp::now();
    let said = crate::broker_user::broker_user()
        .map_err(|error| error.to_string())
        .and_then(|owner| {
            crate::model_hold::key_changed(&config.scheduler, owner, now)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = said {
        tracing::warn!(%error, "the running broker wasn't told of the new key: what waits for it goes on within the hour");
    }
}

/// What `secret add` says while a command re-seals, restores or resets
/// the vault.
const RESEALING: &str = "the vault is being re-sealed, restored or reset (rekey-vault, migrate-vault, a guided setup, restore or reset): run this again once it's done; nothing was added";

/// Whether the vault's directory is at `root`, made as the vault makes it
/// when it isn't and the directory above it is: so `secret add` and a
/// command that re-seals lock the same directory even on a host with no
/// vault yet. A vault that can't be made is left to its opener to say so.
pub(crate) fn vault_dir(root: &Path) -> bool {
    if root.parent().is_some_and(Path::is_dir) {
        let _ = hatchling_vault::Vault::open(root);
    }
    std::fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir())
}

/// Holds the vault at `root` as one that writes it, until dropped: a
/// command that re-seals it ([`crate::backup::alone_to_reseal`]) is refused
/// meanwhile, and one re-sealing it refuses this. With no vault there, and
/// none made, there's nothing to hold.
fn writing(root: &Path) -> Result<Option<hatchling_sys::HeldLock>, Error> {
    if !vault_dir(root) {
        return Ok(None);
    }
    match hatchling_sys::hold_dir(root) {
        Ok(held) => Ok(Some(held)),
        Err(hatchling_sys::Error::Lock { source, .. })
            if source.kind() == std::io::ErrorKind::WouldBlock =>
        {
            Err(refused(RESEALING))
        }
        Err(error) => Err(refused(format!(
            "the vault can't be held while a secret is added: {error}"
        ))),
    }
}

fn refused(reason: impl Into<String>) -> Error {
    Error::Secret {
        reason: reason.into(),
    }
}

/// The secret's name, and what to do when it's in the vault already.
fn target(args: &[&str]) -> Result<(SecretName, Taken), Error> {
    let usage = || Error::Usage {
        reason: String::from(USAGE),
    };
    let (name, rest) = match args {
        ["add", "--for", destination, rest @ ..] => {
            (egress_name(destination).ok_or_else(usage)?, rest)
        }
        ["add", name, rest @ ..] if !name.starts_with('-') => ((*name).to_owned(), rest),
        _ => return Err(usage()),
    };
    let taken = match rest {
        [] => Taken::Refuse,
        ["--replace"] => Taken::Replace,
        ["--if-missing"] => Taken::Keep,
        _ => return Err(usage()),
    };
    let parsed = name
        .parse::<SecretName>()
        .map_err(|err| refused(format!("{name:?} can't name a secret: {err}")))?;
    Ok((parsed, taken))
}

/// The name a hosted API's key at `destination` (`host:port`) is kept
/// under: the broker's own mapping, so it's the name its egress reads.
fn egress_name(destination: &str) -> Option<String> {
    let (host, port) = destination.rsplit_once(':')?;
    (!host.is_empty() && port.parse::<u16>().is_ok_and(|port| port != 0))
        .then(|| crate::serve::destination_to_secret_name(destination))
}

/// Seals what `read` gives as `name` in the vault at `root`, and records it
/// in the access log. A name already there is refused before anything is
/// read, unless `replace`. One that's sealed and can't be recorded is in use
/// all the same, so that succeeds, and says the log has no line of it. When
/// neither can be done, the error says both.
fn add(
    root: &Path,
    key: &MasterKey,
    name: &SecretName,
    taken: Taken,
    read: impl FnOnce(&str) -> Result<Secret, Error>,
) -> Result<String, Error> {
    let vault = SealedVault::open(root, key).map_err(|source| Error::Vault { source })?;
    let had = vault.exists(name);
    match (had, taken) {
        (true, Taken::Refuse) => {
            return Err(refused(format!(
                "{} is in the vault already: --replace replaces it",
                name.as_str()
            )));
        }
        (true, Taken::Keep) => {
            return Ok(format!(
                "{} is in the vault already: it's used as it is (`secret add --for ... --replace` changes it).",
                name.as_str()
            ));
        }
        (true, Taken::Replace) | (false, _) => {}
    }
    let secret = read(&format!(
        "The secret for {} (each character shows as *, never itself; Enter when done):",
        name.as_str()
    ))?;
    let stored = vault.store(name, &secret);
    drop(secret);
    let outcome = if stored.is_ok() {
        Outcome::Allowed
    } else {
        Outcome::Failed
    };
    let recorded = crate::vault_access::record_added(root, name, had, outcome);
    if let Err(source) = stored {
        return Err(match recorded {
            Ok(()) => Error::Vault { source },
            Err(error) => refused(format!(
                "{} couldn't be sealed in the vault: {source}. The vault's access log has no line of it either: {error}",
                name.as_str()
            )),
        });
    }
    let done = if had { "Replaced" } else { "Sealed" };
    let mut said = format!("{done} {} in the vault.", name.as_str());
    if let Err(error) = recorded {
        let _ = write!(said, " The vault's access log has no line of it: {error}");
    }
    Ok(said)
}

/// The secret: at a prompt that doesn't show it, when stdin is a
/// terminal; else all of stdin.
pub(crate) fn read_secret(prompt: &str) -> Result<Secret, Error> {
    let stdin = std::io::stdin();
    let terminal = stdin.is_terminal();
    let mut input = stdin.lock();
    let mut said = std::io::stderr();
    if !terminal {
        return secret_from(&mut input, &mut said);
    }
    let _ = write!(said, "{prompt} ");
    let _ = said.flush();
    let read = {
        let _keys = hatchling_sys::KeyByKey::on_stdin();
        typed(&mut input, &mut said)
    };
    let _ = writeln!(said);
    finish(read?, &mut said)
}

/// The secret typed at the prompt, a mark `*` shown on `shown` for each
/// character: past the longest secret, characters are counted, not kept,
/// and one too many is enough to refuse it.
fn typed(input: &mut impl BufRead, shown: &mut impl Write) -> Result<Zeroizing<Vec<u8>>, Error> {
    let room = MAX_SECRET_BYTES.saturating_add(1);
    hidden_input::line(input, shown, room, Mark::Each)
        .map_err(|err| refused(format!("cannot read the secret: {err}")))?
        .ok_or_else(|| refused("cancelled: nothing was stored"))
}

/// A secret from a pipe, `input`: all of it, its trailing line breaks
/// not part of it. Read into a buffer sized up front and wiped after, so
/// no copy is left by one that grew; what's read is said on `said`.
fn secret_from(input: &mut impl BufRead, said: &mut impl Write) -> Result<Secret, Error> {
    // Room for the longest secret and a line ending: anything past that
    // is too long, and isn't read.
    let room = MAX_SECRET_BYTES.saturating_add(2);
    let mut bytes = Zeroizing::new(Vec::with_capacity(room));
    let mut bounded = input.take(u64::try_from(room).unwrap_or(u64::MAX));
    bounded
        .read_to_end(&mut bytes)
        .map_err(|err| refused(format!("cannot read the secret: {err}")))?;
    finish(bytes, said)
}

/// The secret `bytes` read, once checked: its trailing line breaks taken
/// off, a copy's stray ones, and then one line with no control character
/// but tab, which no request's header could carry (#959), from 1 byte to
/// the longest a secret may be. How many characters were read is said on
/// `said`, which shows a paste that went wrong without showing it.
fn finish(mut bytes: Zeroizing<Vec<u8>>, said: &mut impl Write) -> Result<Secret, Error> {
    while matches!(bytes.last(), Some(b'\n' | b'\r')) {
        bytes.pop();
    }
    if bytes.is_empty() {
        return Err(refused("no secret was given: nothing was stored"));
    }
    if bytes.contains(&b'\n') || bytes.contains(&b'\r') {
        return Err(refused(
            "the secret is more than one line: nothing was stored",
        ));
    }
    if bytes
        .iter()
        .any(|byte| byte.is_ascii_control() && *byte != b'\t')
    {
        return Err(refused(
            "the secret holds a control character, such as a NUL: nothing was stored",
        ));
    }
    if bytes.len() > MAX_SECRET_BYTES {
        return Err(refused(format!(
            "the secret is longer than {MAX_SECRET_BYTES} bytes: nothing was stored"
        )));
    }
    // A character is each byte that doesn't continue one before it.
    let characters = bytes.iter().filter(|byte| **byte & 0xc0 != 0x80).count();
    let _ = writeln!(
        said,
        "Read {characters} character{}.",
        if characters == 1 { "" } else { "s" }
    );
    Secret::new(std::mem::take(&mut *bytes)).map_err(|source| Error::Vault { source })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_secret_is_named_or_found_by_its_destination() {
        let named =
            |list: &[&str]| target(list).map(|(name, taken)| (name.as_str().to_owned(), taken));
        assert_eq!(
            named(&["add", "search-brave"]).unwrap(),
            ("search-brave".into(), Taken::Refuse)
        );
        assert_eq!(
            named(&["add", "search-brave", "--replace"]).unwrap(),
            ("search-brave".into(), Taken::Replace)
        );
        // A hosted model's key, under the name its egress reads.
        assert_eq!(
            named(&["add", "--for", "openrouter.ai:443"]).unwrap(),
            ("egress-openrouter-ai-443".into(), Taken::Refuse)
        );
        assert_eq!(
            named(&["add", "--for", "api.example:8443", "--replace"]).unwrap(),
            ("egress-api-example-8443".into(), Taken::Replace)
        );
        assert_eq!(
            named(&["add", "--for", "openrouter.ai:443", "--if-missing"]).unwrap(),
            ("egress-openrouter-ai-443".into(), Taken::Keep)
        );
        for wrong in [
            &["add"][..],
            &["add", "--for"],
            &["add", "--for", "openrouter.ai"],
            &["add", "--for", ":443"],
            &["add", "--for", "host:0"],
            &["add", "--for", "host:http"],
            &["add", "--replace"],
            &["add", "name", "--force"],
            &["add", "name", "--replace", "extra"],
            &[
                "add",
                "--for",
                "openrouter.ai:443",
                "--replace",
                "--if-missing",
            ],
            &["list"],
        ] {
            assert!(
                matches!(named(wrong), Err(Error::Usage { .. })),
                "{wrong:?}"
            );
        }
        assert!(matches!(named(&["add", "a/b"]), Err(Error::Secret { .. })));
    }

    #[test]
    fn a_piped_secret_is_one_line_without_its_endings() {
        let read = |text: &str| {
            let mut said = Vec::new();
            let secret = secret_from(&mut text.as_bytes(), &mut said)
                .map(|secret| secret.as_bytes().to_vec());
            (secret, String::from_utf8(said).unwrap())
        };
        for given in [
            "sk-or-v1-key",
            "sk-or-v1-key\n",
            "sk-or-v1-key\r\n",
            "sk-or-v1-key\r\n\r\n",
            "sk-or-v1-key\n\n\n",
        ] {
            let (secret, said) = read(given);
            assert_eq!(secret.unwrap(), b"sk-or-v1-key", "{given:?}");
            assert_eq!(said, "Read 12 characters.\n");
        }
        for nothing in ["", "\n", "\r\n"] {
            assert!(matches!(read(nothing).0, Err(Error::Secret { .. })));
        }
        assert_eq!(read("a\tb").0.unwrap(), b"a\tb");
        for broken in [
            "a\rb",
            "first\nsecond\n",
            "\nkey",
            "key\0",
            "\0",
            "k\x1b[31mey",
            "k\x7fey",
        ] {
            let (secret, said) = read(broken);
            assert!(matches!(secret, Err(Error::Secret { .. })), "{broken:?}");
            assert_eq!(said, "", "nothing is said of a secret refused");
        }
        assert_eq!(read("k").1, "Read 1 character.\n");
        assert_eq!(
            read("\u{e9}t\u{e9}").1,
            "Read 3 characters.\n",
            "characters, not bytes"
        );
        // Built before the asserts: a format! in one trips 1.85's clippy.
        let longest = "k".repeat(MAX_SECRET_BYTES) + "\n";
        let too_long = "k".repeat(MAX_SECRET_BYTES + 1) + "\n";
        assert_eq!(read(&longest).0.unwrap().len(), MAX_SECRET_BYTES);
        assert!(matches!(read(&too_long).0, Err(Error::Secret { .. })));
    }

    /// What's typed, a key at a time, and what's shown for it.
    fn type_in(keys: &[u8]) -> (Result<Vec<u8>, Error>, Vec<u8>) {
        let mut shown = Vec::new();
        let typed = typed(&mut &keys[..], &mut shown).map(|bytes| bytes.to_vec());
        (typed, shown)
    }

    #[test]
    fn each_key_typed_shows_a_mark_and_enter_ends_it() {
        let (typed, shown) = type_in(b"abc\r");
        assert_eq!(typed.unwrap(), b"abc");
        assert_eq!(shown, b"***");
        // A paste arrives at once, its line break ending it.
        let (typed, shown) = type_in(b"sk-or-v1-key\r\nleft over");
        assert_eq!(typed.unwrap(), b"sk-or-v1-key");
        assert_eq!(shown, b"************");
        assert_eq!(type_in(b"abc\n").0.unwrap(), b"abc");
        assert_eq!(type_in(b"abc").0.unwrap(), b"abc", "the input ended");
        assert_eq!(type_in(b"abc\x04").0.unwrap(), b"abc", "Ctrl-D ends it");
    }

    #[test]
    fn backspace_and_ctrl_u_take_back_what_was_typed() {
        let (typed, shown) = type_in(b"abx\x7fc\r");
        assert_eq!(typed.unwrap(), b"abc");
        assert_eq!(shown, b"***\x08 \x08*");
        let (typed, shown) = type_in(b"ab\x08\x08\x08c\r");
        assert_eq!(typed.unwrap(), b"c");
        assert_eq!(
            shown, b"**\x08 \x08\x08 \x08*",
            "nothing to take back, nothing shown"
        );
        let (typed, shown) = type_in(b"xyz\x15abc\r");
        assert_eq!(typed.unwrap(), b"abc");
        assert_eq!(shown, b"***\x08 \x08\x08 \x08\x08 \x08***");
    }

    #[test]
    fn ctrl_c_cancels_and_arrows_and_controls_are_passed_over() {
        for keys in [&b"ab\x03"[..], b"\x03", b"\x04"] {
            let (typed, _) = type_in(keys);
            assert!(
                matches!(&typed, Err(Error::Secret { reason }) if reason.starts_with("cancelled")),
                "{keys:?}: {typed:?}"
            );
        }
        let (typed, shown) = type_in(b"\x1b[Aa\x1bOBb\x1b[1;5Cc\x1bd\t\x01e\r");
        assert_eq!(typed.unwrap(), b"abcde");
        assert_eq!(shown, b"*****");
        assert!(
            type_in(b"\x1b[").0.unwrap().is_empty(),
            "an escape cut short"
        );
    }

    #[test]
    fn past_the_longest_secret_a_typed_one_is_counted_not_kept() {
        let mut keys = vec![b'k'; MAX_SECRET_BYTES + 50];
        keys.push(b'\r');
        let (typed, shown) = type_in(&keys);
        let typed = typed.unwrap();
        assert_eq!(typed.len(), MAX_SECRET_BYTES + 1);
        assert_eq!(shown.len(), MAX_SECRET_BYTES + 50, "a mark for each");
        let mut said = Vec::new();
        assert!(matches!(
            finish(Zeroizing::new(typed), &mut said),
            Err(Error::Secret { .. })
        ));
        assert!(said.is_empty());
    }

    /// A vault root under a fresh owner-only directory, and its key.
    fn vault(name: &str) -> (std::path::PathBuf, MasterKey) {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-secret-ops-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir.join("vault"), MasterKey::generate().unwrap())
    }

    fn secret(bytes: &[u8]) -> Secret {
        Secret::new(bytes.to_vec()).unwrap()
    }

    /// A key changed is said to the running broker, which holds what waits
    /// for it (#1444): when, and nothing of the key.
    #[test]
    fn a_changed_key_is_said_to_the_broker() {
        let scratch = crate::api_auth::tests::scratch("secret-changed");
        let root = scratch.0.join("schedules");
        let config = crate::api_auth::tests::owner_config(root.to_str());
        let owners = config.scheduler.owner_dir();
        say_changed(&config);
        assert!(!owners.exists(), "it makes no directory");
        std::fs::create_dir_all(&owners).unwrap();
        let before = hatchling_scheduler::Timestamp::now().as_second();
        say_changed(&config);
        let said = std::fs::read_to_string(owners.join("keys-changed")).unwrap();
        assert!(said.parse::<i64>().unwrap() >= before, "{said}");
    }

    /// `secret add` says it for the key of a model server, whichever is in
    /// use, once it's sealed: not for another secret, nor for one kept as it
    /// was (#1444).
    #[test]
    fn only_a_model_servers_key_is_said_as_changed() {
        let (root, _key) = vault("models");
        let schedules = root.with_file_name("schedules");
        let mut config = crate::api_auth::tests::owner_config(schedules.to_str());
        config.vault.root = root.clone();
        config.vault.key_file = crate::VaultConfig::default_key_file(&root);
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://other.example:8443/v1"),
            name: String::from("m"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        let owners = config.scheduler.owner_dir();
        std::fs::create_dir_all(&owners).unwrap();
        let mark = owners.join("keys-changed");
        let says = |args: &[&str]| {
            let _ = std::fs::remove_file(&mark);
            let args = args.iter().map(|arg| String::from(*arg));
            seal(&config, args, |_| Ok(secret(b"sk-test"))).unwrap();
            mark.exists()
        };
        assert!(says(&["add", "--for", "models.example:443"]));
        assert!(says(&["add", "--for", "models.example:443", "--replace"]));
        assert!(!says(&[
            "add",
            "--for",
            "models.example:443",
            "--if-missing"
        ]));
        assert!(says(&["add", "--for", "other.example:8443"]));
        assert!(!says(&["add", "search-brave"]));
        assert!(!says(&["add", "--for", "elsewhere.example:443"]));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    /// No secret is sealed beside a re-seal: while one re-seals the vault,
    /// `secret add` refuses before it reads the key; while one adds a
    /// secret, every command that re-seals refuses, and runs once it's done.
    #[test]
    fn a_secret_is_never_added_beside_a_reseal() {
        let (root, _key) = vault("reseal");
        std::fs::create_dir_all(&root).unwrap();
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = root.clone();
        config.socket = root
            .with_file_name("no-broker")
            .join("broker.sock")
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let add = || run_secret(&config, [String::from("add"), String::from("search-brave")]);
        let next_key = root.with_file_name("next.key");
        let resealing = hatchling_sys::claim_dir(&root).unwrap();
        let said = add().unwrap_err();
        assert!(
            matches!(&said, Error::Secret { reason } if reason == RESEALING),
            "{said:?}"
        );
        drop(resealing);
        // With no vault yet, adding makes it, as opening it would, and holds
        // it all the same.
        std::fs::remove_dir(&root).unwrap();
        let adding = writing(&root).unwrap();
        assert!(adding.is_some() && root.is_dir());
        for reseal in [
            crate::backup::alone_to_reseal(&config).map(drop),
            crate::backup::alone_once_stopped(&config).map(drop),
            crate::vault_ops::run_migrate_vault(&config),
            crate::vault_ops::run_rekey_vault(&config, Some(next_key.as_path())),
        ] {
            let said = reseal.unwrap_err().to_string();
            assert!(said.contains("secret add"), "{said}");
        }
        drop(adding);
        // A re-seal makes it too, with none there.
        std::fs::remove_dir(&root).unwrap();
        let alone = crate::backup::alone_to_reseal(&config).unwrap();
        assert!(root.is_dir());
        assert!(matches!(add().unwrap_err(), Error::Secret { reason } if reason == RESEALING));
        drop(alone);
        // Where no vault can be made, there's nothing to hold.
        let nowhere = root.with_file_name("missing").join("vault");
        assert!(writing(&nowhere).unwrap().is_none() && !nowhere.exists());
        // A vault that can't be opened is said to be so, not re-sealing
        // (root opens through the mode, so only as another user).
        if !rustix::process::geteuid().is_root() {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
            let said = writing(&root).unwrap_err();
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(
                matches!(&said, Error::Secret { reason } if reason.contains("can't be held")),
                "{said:?}"
            );
        }
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    /// What `secret add` adds or replaces has a line in the vault's access
    /// log: its name and which it was, in the fields and the kinds that
    /// 0.13.0 reads, and nothing of what it holds. One refused or kept as it
    /// is has none.
    #[test]
    fn a_secret_added_or_replaced_has_a_line_in_the_access_log() {
        let (root, key) = vault("logged");
        let name: SecretName = "search-brave".parse().unwrap();
        let give = |bytes: &'static [u8]| move |_: &str| Ok(secret(bytes));
        add(
            &root,
            &key,
            &name,
            Taken::Refuse,
            give(b"first-key-of-17.."),
        )
        .unwrap();
        assert!(add(&root, &key, &name, Taken::Refuse, give(b"unused")).is_err());
        add(&root, &key, &name, Taken::Keep, give(b"unused")).unwrap();
        add(&root, &key, &name, Taken::Replace, give(b"second")).unwrap();
        let text = std::fs::read_to_string(root.join(crate::vault_access::ACCESS_LOG)).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let expected: Vec<serde_json::Value> = ["add", "replace"]
            .iter()
            .zip(&lines)
            .map(|(action, line)| {
                serde_json::json!({
                    "at": line.get("at").unwrap(),
                    "caller": "broker",
                    "purpose": "secret add",
                    "action": action,
                    "names": ["search-brave"],
                    "outcome": "allowed",
                })
            })
            .collect();
        assert_eq!(lines.len(), 2, "one line for each of the two");
        assert!(lines == expected, "a line isn't what it should be");
        let config = {
            let mut config = crate::api_auth::tests::owner_config(None);
            config.vault.root.clone_from(&root);
            config
        };
        let shown = crate::vault_access::command(&config, &["log"]).unwrap();
        assert!(
            shown.contains("broker (secret add) add allowed: search-brave")
                && shown.ends_with("broker (secret add) replace allowed: search-brave"),
            "vault-audit doesn't say it"
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    /// A secret that can't be sealed is recorded as that; one that's sealed
    /// and can't be recorded is in use, and what's said says so.
    #[test]
    fn what_came_of_an_added_secret_is_recorded_or_said() {
        let (root, key) = vault("unlogged");
        let name: SecretName = "search-brave".parse().unwrap();
        let log = root.join(crate::vault_access::ACCESS_LOG);
        // A directory where its file goes: it can't be sealed.
        let blocked = add(&root, &key, &name, Taken::Refuse, |_| {
            std::fs::create_dir(root.join(name.as_str())).unwrap();
            Ok(secret(b"key"))
        });
        assert!(matches!(blocked, Err(Error::Vault { .. })));
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.contains(r#""action":"add""#) && text.contains(r#""outcome":"failed""#),
            "what failed isn't recorded as failed"
        );
        std::fs::remove_dir(root.join(name.as_str())).unwrap();
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        let told = add(&root, &key, &name, Taken::Refuse, |_| Ok(secret(b"key"))).unwrap();
        assert!(
            told.starts_with(
                "Sealed search-brave in the vault. The vault's access log has no line of it: "
            ),
            "it isn't said that the log has no line"
        );
        // Neither can be done: both are said.
        let other: SecretName = "search-other".parse().unwrap();
        let neither = add(&root, &key, &other, Taken::Refuse, |_| {
            std::fs::create_dir(root.join(other.as_str())).unwrap();
            Ok(secret(b"key"))
        });
        let why = neither.unwrap_err().to_string();
        assert!(
            why.contains("search-other couldn't be sealed in the vault: ")
                && why.contains("The vault's access log has no line of it either: "),
            "one of the two isn't said"
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    /// Run as root on a vault that's another user's, the log is that user's
    /// too: the keeper, who answers no read it can't record, can write it.
    #[test]
    fn root_records_an_added_secret_as_the_vaults_user() {
        use std::os::unix::fs::MetadataExt as _;
        /// A user and group no account has, as the other root tests use.
        const OTHER: u32 = 4343;
        let name = "secret_ops::tests::root_records_an_added_secret_as_the_vaults_user";
        if !rustix::process::geteuid().is_root() {
            return;
        }
        // In a process of its own: it forks.
        if let Some(code) = crate::own_processes::tests::in_its_own_process(name) {
            assert_eq!(code, 0, "in its own process, it failed");
            return;
        }
        let (root, _key) = vault("theirs");
        let dir = root.parent().unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o711)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::chown(&root, Some(OTHER), Some(OTHER)).unwrap();
        let record = || {
            crate::vault_access::record_added(
                &root,
                &"search-brave".parse().unwrap(),
                false,
                Outcome::Allowed,
            )
        };
        record().unwrap();
        let log = root.join(crate::vault_access::ACCESS_LOG);
        let meta = std::fs::metadata(&log).unwrap();
        assert_eq!((meta.uid(), meta.gid()), (OTHER, OTHER));
        // A link planted at its name reaches only what that user may.
        let roots = dir.join("roots");
        std::fs::write(&roots, b"").unwrap();
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&roots, &log).unwrap();
        assert!(record().is_err());
        assert_eq!(std::fs::metadata(&roots).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_secret_is_sealed_and_one_there_is_replaced_only_when_asked() {
        let (root, key) = vault("add");
        let name: SecretName = "egress-openrouter-ai-443".parse().unwrap();
        let fetched = || {
            SealedVault::open(&root, &key)
                .and_then(|vault| vault.fetch(&name))
                .unwrap()
                .as_bytes()
                .to_vec()
        };
        let said = add(&root, &key, &name, Taken::Refuse, |prompt| {
            assert!(prompt.contains("egress-openrouter-ai-443"), "{prompt}");
            Ok(secret(b"first-key"))
        })
        .unwrap();
        assert_eq!(said, "Sealed egress-openrouter-ai-443 in the vault.");
        assert_eq!(fetched(), b"first-key");
        // Taken: refused before anything is read, and left as it was.
        let asked = Cell::new(false);
        let taken = add(&root, &key, &name, Taken::Refuse, |_| {
            asked.set(true);
            Ok(secret(b"second-key"))
        });
        assert!(matches!(taken, Err(Error::Secret { .. })));
        assert!(!asked.get());
        assert_eq!(fetched(), b"first-key");
        let said = add(&root, &key, &name, Taken::Replace, |_| {
            Ok(secret(b"second-key"))
        })
        .unwrap();
        assert_eq!(said, "Replaced egress-openrouter-ai-443 in the vault.");
        assert_eq!(fetched(), b"second-key");
        // Kept: nothing is asked, and it succeeds with the one there.
        let asked = Cell::new(false);
        let kept = add(&root, &key, &name, Taken::Keep, |_| {
            asked.set(true);
            Ok(secret(b"third-key"))
        })
        .unwrap();
        assert!(
            kept.starts_with("egress-openrouter-ai-443 is in the vault already"),
            "{kept}"
        );
        assert!(!asked.get());
        assert_eq!(fetched(), b"second-key");
        // Nothing read, nothing stored.
        let other: SecretName = "search-brave".parse().unwrap();
        let unread = add(&root, &key, &other, Taken::Refuse, |_| {
            Err(refused("no secret"))
        });
        assert!(matches!(unread, Err(Error::Secret { .. })));
        assert!(!SealedVault::open(&root, &key).unwrap().exists(&other));
        // Missing, kept asks for it.
        let said = add(&root, &key, &other, Taken::Keep, |_| {
            Ok(secret(b"search-key"))
        })
        .unwrap();
        assert_eq!(said, "Sealed search-brave in the vault.");
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }
}
