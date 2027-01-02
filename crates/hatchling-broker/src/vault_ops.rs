//! One-shot vault operator actions: master-key loading, plaintext
//! migration, and key rotation.
//!
//! These are not session ops — they run before the broker serves (or
//! via the `migrate-vault` / `rekey-vault` subcommands) and never touch
//! the protocol. They transform files in place without returning secret
//! material to any caller. Others list the store directory's names (the
//! owner's audit, and the keeper's check of a text): none of them hands a
//! value on.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use hatchling_vault::{
    FileKey, KeySource, MasterKey, MigrateReport, RekeyReport, SealedVault, Store, StoreKeys,
};

use crate::vault_keyring::KeyringConfig;
use crate::{Config, Error, RedactionConfig, VaultConfig};

/// Loads the broker's master key from the configured key file,
/// provisioning it with fresh `OsRng` bytes on first run.
///
/// Fail-closed on any key-file problem: the broker never serves with
/// a missing-but-uncreatable, unreadable, mispermissioned, or corrupt
/// key. See [`FileKey`] for the threat model and the operational
/// hazard of deleting the key file.
///
/// # Errors
///
/// Returns [`Error::Vault`] if the key cannot be loaded or created.
pub fn load_master_key(vault_config: &VaultConfig) -> Result<MasterKey, Error> {
    // With a keyring the key file no longer holds the key:
    // the keyring module unlocks it through the vault's tier.
    crate::vault_keyring::unlock(vault_config, &KeyringConfig::from_env()?)
}

/// Validates that the sealed vault opens under `key`.
///
/// Checks the root's `0700`/owner discipline plus a readable store.
/// Called once at startup so a misconfigured vault stops the broker
/// before it binds, not on the first agent connection.
///
/// # Errors
///
/// Returns [`Error::Vault`] if the vault root cannot be opened.
pub fn validate_sealed_vault(vault_config: &VaultConfig, key: &MasterKey) -> Result<(), Error> {
    SealedVault::open(&vault_config.root, key)
        .map(|_| ())
        .map_err(|source| Error::Vault { source })
}

/// Every sealed store the broker keeps, as configured: its label and root.
///
/// The secrets always; the schedules when scheduling is on; the
/// artifacts, the spaces, the web's stores, the conversation, the
/// Library, the skills' enablements, the runs' traces, the schedules' notes,
/// memory and goals when each is on (a store that is off has no root); the raw text of redaction records when there is
/// an output gate (`redaction`).
///
/// Every store listed must open: a start and a rekey stop at one whose key
/// doesn't. So one a setting turned off is never listed, whatever is left of
/// it: with tracing off, what was traced is removed instead, unopened.
#[must_use]
pub fn sealed_stores(
    config: &Config,
    redaction: Option<&RedactionConfig>,
) -> Vec<(Store, PathBuf)> {
    let mut stores = vec![(Store::SECRETS, config.vault.root.clone())];
    if config.scheduler.enabled() {
        stores.push((Store::SCHEDULES, config.scheduler.root.clone()));
    }
    for (store, root) in [
        (Store::ARTIFACTS, &config.artifacts.root),
        (Store::SPACES, &config.spaces.root),
        (Store::SITES, &config.web.grants),
        (Store::PROFILES, &config.web.profiles),
        (Store::CREDENTIALS, &config.web.credentials),
        (Store::CONVERSATION, &config.scheduler.conversation),
        (Store::LIBRARY, &config.scheduler.library),
        (Store::SKILLS, &config.skills.enablements),
        (Store::TRACE, &config.scheduler.trace),
        (Store::NOTES, &config.scheduler.notes),
    ] {
        if !root.as_os_str().is_empty() {
            stores.push((store, root.clone()));
        }
    }
    // Memory and goals, each in the sealed directory of its root (WO-047).
    stores.extend(crate::held_keys::stores(config));
    if let Some(redaction) = redaction {
        stores.push((
            Store::REDACTIONS,
            redaction.dir.join(crate::output_gate::RAW_DIR),
        ));
    }
    stores
}

/// The stores the vault keeper holds the keys of, and the broker doesn't:
/// the vault (WO-017) and the sign-ins (WO-031).
pub(crate) const KEEPERS_STORES: [Store; 2] = [Store::SECRETS, Store::CREDENTIALS];

/// The broker's own sealed stores: [`sealed_stores`] but the keeper's,
/// [`KEEPERS_STORES`].
#[must_use]
pub(crate) fn broker_stores(
    config: &Config,
    redaction: Option<&RedactionConfig>,
) -> Vec<(Store, PathBuf)> {
    let mut stores = sealed_stores(config, redaction);
    stores.retain(|(store, _)| !KEEPERS_STORES.contains(store));
    stores
}

/// The keys of `stores`, unwrapped under `master`, which is dropped here,
/// zeroized: what the broker serves with (WO-017). Each store's root is
/// made if absent, and a store without a key is given one.
///
/// # Errors
///
/// Returns [`Error::Vault`] for the first store whose key doesn't unwrap
/// or can't be made.
pub fn hand_store_keys(master: MasterKey, stores: &[(Store, PathBuf)]) -> Result<StoreKeys, Error> {
    let stores: Vec<(Store, &Path)> = stores
        .iter()
        .map(|(store, root)| (*store, root.as_path()))
        .collect();
    let keys = StoreKeys::unwrap(&master, &stores);
    drop(master);
    keys.map_err(|source| Error::Vault { source })
}

/// Refuses to serve while any of `stores` holds stale sealed files.
///
/// Old envelopes, an unknown version or plaintext are named, with their
/// store. A store whose root doesn't exist yet holds nothing, and is left
/// as it is.
///
/// # Errors
///
/// Returns [`Error::Vault`] with the first such store's names.
pub fn check_sealed_stores(stores: &[(Store, PathBuf)]) -> Result<(), Error> {
    for (store, root) in stores {
        if root.is_dir() {
            hatchling_vault::check(root, *store).map_err(|source| Error::Vault { source })?;
        }
    }
    Ok(())
}

/// One-shot migration of every existing store in `stores` to current
/// sealed envelopes: plaintext sealed, old envelopes re-sealed, each
/// bound to its store and name. Returns each store's report.
///
/// Operator action, run when adopting the sealed vault and after an
/// upgrade. See [`hatchling_vault::migrate`] for the exact semantics
/// (current envelopes are verified, not assumed; one file at a time, so
/// an interruption leaves every file readable and re-running resumes).
///
/// # Errors
///
/// Returns [`Error::Vault`] if a store cannot be migrated.
pub fn migrate_vault(
    stores: &[(Store, PathBuf)],
    key: &MasterKey,
) -> Result<Vec<(&'static str, MigrateReport)>, Error> {
    stores
        .iter()
        .filter(|(_, root)| root.is_dir())
        .map(|(store, root)| {
            hatchling_vault::migrate(root, key, *store)
                .map(|report| (store.label(), report))
                .map_err(|source| Error::Vault { source })
        })
        .collect()
}

/// One-shot master-key rotation.
///
/// `new_key_file` holds (or will hold) the replacement key: it is
/// created with fresh randomness if absent, via the same `0600`
/// discipline as the broker's own key file. The path is the
/// operator's explicit choice and may be relative to the operator's
/// cwd; the daemon's configured key path stays absolute-only. See
/// [`hatchling_vault::rekey`] for the exact semantics (two-phase,
/// resumable).
///
/// The room disk's key slot moves with the stores, once they're all under
/// the new key.
///
/// # Errors
///
/// Returns [`Error::Vault`] if the new key cannot be loaded/created
/// or the rotation fails, and [`Error::Usage`] if the room disk's
/// settings don't parse or its key can't be moved: a rerun with the same
/// new key file finishes it.
pub fn rekey_vault(
    stores: &[(Store, PathBuf)],
    old_key: &MasterKey,
    new_key_file: &Path,
) -> Result<Vec<(&'static str, RekeyReport)>, Error> {
    let room = crate::room_disk::here()?;
    rekey_vault_with(stores, old_key, new_key_file, &room)
}

/// [`rekey_vault`], with the room disk `room`.
pub(crate) fn rekey_vault_with(
    stores: &[(Store, PathBuf)],
    old_key: &MasterKey,
    new_key_file: &Path,
    room: &crate::room_disk::RoomDisk,
) -> Result<Vec<(&'static str, RekeyReport)>, Error> {
    let maintenance = crate::room_disk::maintenance(room)?;
    rekey_vault_claimed(stores, old_key, new_key_file, &maintenance)
}

/// File-key rotation under the operator's already acquired Room claim.
pub(crate) fn rekey_vault_claimed(
    stores: &[(Store, PathBuf)],
    old_key: &MasterKey,
    new_key_file: &Path,
    maintenance: &crate::room_disk::Maintenance<'_>,
) -> Result<Vec<(&'static str, RekeyReport)>, Error> {
    let new_key = FileKey::new(new_key_file.to_path_buf())
        .load_or_create()
        .map_err(|source| Error::Vault { source })?;
    let reports = reseal_stores(stores, old_key, &new_key)?;
    crate::room_disk::rotate_with_vault(maintenance, old_key, &new_key)?;
    Ok(reports)
}

/// Re-seals every existing store in `stores` from `old_key` to `new_key`,
/// each with [`hatchling_vault::rekey`] (resumable: a file already under
/// `new_key` is skipped). Returns each store's report.
///
/// The notes of where schedules' runs got to may be thrown away
/// ([`crate::run_note`]): with their store's key lost, they're emptied,
/// unopened, rather than holding up the rest. Only once another store's key
/// opened, so never for a master key that isn't this vault's.
///
/// # Errors
///
/// Returns [`Error::Vault`] if a store cannot be re-sealed.
pub fn reseal_stores(
    stores: &[(Store, PathBuf)],
    old_key: &MasterKey,
    new_key: &MasterKey,
) -> Result<Vec<(&'static str, RekeyReport)>, Error> {
    let mut reports = Vec::new();
    let mut opened = false;
    for (store, root) in stores.iter().filter(|(_, root)| root.is_dir()) {
        let rekey = || hatchling_vault::rekey(root, old_key, new_key, *store);
        let report = match rekey() {
            Err(error) if opened && *store == Store::NOTES && crate::run_note::lost_key(&error) => {
                crate::run_note::empty_unopened(root, &error)
                    .map_err(|source| hatchling_vault::Error::Io { source })
                    .and_then(|()| rekey())
            }
            done => done,
        };
        let report = report.map_err(|source| Error::Vault { source })?;
        opened |= root.join(hatchling_vault::STORE_KEY_FILE).is_file();
        reports.push((store.label(), report));
    }
    Ok(reports)
}

/// Which way `rekey-vault` rotates: inside the keyring, which takes no
/// key file, or to the plain key file given, which a vault without a
/// keyring needs. Anything else is refused, and nothing is created.
fn rekey_target<'a>(
    keyring: &KeyringConfig,
    new_key_file: Option<&'a Path>,
) -> Result<Option<&'a Path>, Error> {
    match (keyring.keyring.as_deref(), new_key_file) {
        (Some(path), Some(file)) => Err(Error::Usage {
            reason: format!(
                "this vault's key is in the keyring at {} (HATCHLING_VAULT_KEYRING): rekey-vault rotates it there and takes no key file; {} was not created",
                path.display(),
                file.display()
            ),
        }),
        (Some(_), None) => Ok(None),
        (None, Some(file)) => Ok(Some(file)),
        (None, None) => Err(Error::Usage {
            reason: String::from(
                "rekey-vault requires a new key file path without a keyring: hatchling-broker rekey-vault <new-key-file>",
            ),
        }),
    }
}

/// The output gate's settings, when there is an ingress for it to guard.
pub(crate) fn redaction_config(config: &Config) -> Result<Option<RedactionConfig>, Error> {
    config
        .channel_ingress
        .as_ref()
        .map(|_| RedactionConfig::from_env(config))
        .transpose()
}

/// Runs the `migrate-vault` operator subcommand.
///
/// Loads the master key and brings every sealed store the broker keeps
/// to current envelopes, in place. Prints each store's report to stdout
/// (via `io::Write`, not `println!` — the workspace denies
/// `print_stdout`).
///
/// # Errors
///
/// Returns [`Error`] from key loading, the redaction settings, or
/// migration, and refuses while a broker serves (#1157).
pub fn run_migrate_vault(config: &Config) -> Result<(), Error> {
    let _alone = crate::backup::alone_to_reseal(config)?;
    let key = load_master_key(&config.vault)?;
    let reports = migrate_vault(
        &sealed_stores(config, redaction_config(config)?.as_ref()),
        &key,
    )?;
    let mut stdout = std::io::stdout().lock();
    for (store, report) in reports {
        let _ = writeln!(
            stdout,
            "migrate-vault: {store}: sealed {}, re-sealed {} old, skipped {} file(s)",
            report.encrypted, report.upgraded, report.skipped
        );
    }
    Ok(())
}

/// Runs the `rekey-vault <new-key-file>` operator subcommand.
///
/// Rotates the master key, creating the new key file with fresh
/// randomness if absent. Prints the rekey report to stdout.
///
/// # Errors
///
/// Returns [`Error`] from key loading/creation or rotation, and refuses
/// while a broker serves (#1157).
pub fn run_rekey_vault(config: &Config, new_key_file: Option<&Path>) -> Result<(), Error> {
    let _alone = crate::backup::alone_to_reseal(config)?;
    let keyring = KeyringConfig::from_env()?;
    let target = rekey_target(&keyring, new_key_file)?;
    let stores = sealed_stores(config, redaction_config(config)?.as_ref());
    let room = crate::room_disk::here()?;
    let maintenance = crate::room_disk::maintenance(&room)?;
    let (reports, codes) = match target {
        None => {
            crate::vault_keyring::run_rekey_claimed(&config.vault, &keyring, &stores, &maintenance)?
        }
        Some(new_key_file) => {
            let old_key = load_master_key(&config.vault)?;
            // Old envelopes or plaintext stop it before any store is touched.
            check_sealed_stores(&stores)?;
            (
                rekey_vault_claimed(&stores, &old_key, new_key_file, &maintenance)?,
                None,
            )
        }
    };
    let mut stdout = std::io::stdout().lock();
    for (store, report) in reports {
        let _ = writeln!(
            stdout,
            "rekey-vault: {store}: re-sealed {} under the new key, skipped {} file(s)",
            report.rekeyed, report.skipped
        );
    }
    crate::vault_keyring::new_codes(&mut stdout, codes.as_ref());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use hatchling_vault::{Secret, SecretName};

    use super::*;

    /// Every store the broker can have fits one handoff from the keeper:
    /// with each one configured, the Library and the skills' enablements
    /// among them, there are no more than a handoff carries (#638).
    #[test]
    fn the_brokers_stores_fit_one_handoff() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let root = PathBuf::from("/srv/hatchling");
        config.scheduler.root = root.join("schedules");
        config.artifacts.root = root.join("artifacts");
        config.spaces.root = root.join("spaces");
        config.web.grants = root.join("sites");
        config.web.profiles = root.join("profiles");
        config.web.credentials = root.join("credentials");
        config.scheduler.conversation = root.join("conversation");
        config.scheduler.library = root.join("library");
        config.skills.enablements = root.join("skills-enabled");
        config.memory.root = root.join("memory");
        config.goals.root = root.join("goals");
        let redaction = RedactionConfig {
            enabled: true,
            dir: root.join("redactions"),
            keep_raw: true,
            timeout: std::time::Duration::from_secs(1),
            builtins: crate::output_gate::Builtins::ALL,
        };
        let stores = broker_stores(&config, Some(&redaction));
        let labels: Vec<&str> = stores.iter().map(|(store, _)| store.label()).collect();
        assert!(labels.contains(&"library"), "{labels:?}");
        assert!(labels.contains(&"skills"), "{labels:?}");
        assert!(labels.contains(&"memory"), "{labels:?}");
        assert!(labels.contains(&"goals"), "{labels:?}");
        assert_eq!(
            stores.len(),
            11,
            "every store the broker can have: {labels:?}"
        );
        assert!(
            stores.len() <= hatchling_vault::handoff::MAX_HANDED,
            "{labels:?}"
        );
        // And handed over: the keeper's handoff writes and reads them all.
        let master = MasterKey::generate().unwrap();
        let asked: Vec<(Store, &Path)> = stores
            .iter()
            .map(|(store, root)| (*store, root.as_path()))
            .collect();
        let keys = StoreKeys::unwrap(&master, &asked).unwrap();
        let bytes = keys.to_bytes().unwrap();
        let handed = StoreKeys::from_bytes(&bytes).unwrap();
        assert_eq!(handed.stores().count(), stores.len());
    }

    #[test]
    fn the_master_key_loads_the_same_each_start() {
        let dir = std::env::temp_dir().join(format!("hatchling-vault-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.join("vault");
        let vault = VaultConfig {
            key_file: VaultConfig::default_key_file(&root),
            root,
        };
        let first = load_master_key(&vault).unwrap();
        validate_sealed_vault(&vault, &first).unwrap();
        let name: SecretName = "probe".parse().unwrap();
        SealedVault::open(&vault.root, &first)
            .unwrap()
            .store(&name, &Secret::new(b"p".to_vec()).unwrap())
            .unwrap();
        let again = load_master_key(&vault).unwrap();
        assert!(
            SealedVault::open(&vault.root, &again)
                .and_then(|vault| vault.fetch(&name))
                .is_ok(),
            "the same key, again"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_sealed_store_is_checked_and_migrated_under_its_own_label() {
        let dir = crate::api_auth::tests::scratch("vault-ops-stores");
        let mut config =
            crate::api_auth::tests::owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.vault.root = dir.0.join("vault");
        config.artifacts.root = dir.0.join("artifacts");
        config.spaces.root = dir.0.join("spaces");
        let redaction = RedactionConfig {
            enabled: true,
            dir: dir.0.join("red"),
            keep_raw: true,
            timeout: std::time::Duration::from_secs(1),
            builtins: crate::output_gate::Builtins::ALL,
        };
        let stores = sealed_stores(&config, Some(&redaction));
        assert_eq!(
            stores
                .iter()
                .map(|(store, root)| (store.label(), root.clone()))
                .collect::<Vec<_>>(),
            [
                ("secrets", dir.0.join("vault")),
                ("schedules", dir.0.join("schedules")),
                ("artifacts", dir.0.join("artifacts")),
                ("spaces", dir.0.join("spaces")),
                ("redactions", dir.0.join("red").join("raw"))
            ]
        );
        // Nothing exists yet: nothing to check, nothing created.
        assert!(check_sealed_stores(&stores).is_ok());
        assert!(
            migrate_vault(&stores, &MasterKey::generate().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(!dir.0.join("spaces").exists());
        // A plaintext file in the spaces store stops the broker, by name.
        let key = MasterKey::generate().unwrap();
        hatchling_vault::Vault::open(&dir.0.join("spaces")).unwrap();
        let planted = dir.0.join("spaces").join("team-7");
        std::fs::write(&planted, b"members").unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
        SealedVault::open(&config.vault.root, &key)
            .unwrap()
            .store(
                &"probe".parse().unwrap(),
                &Secret::new(b"p".to_vec()).unwrap(),
            )
            .unwrap();
        let refused = check_sealed_stores(&stores).unwrap_err();
        let shown = refused.to_string();
        assert!(
            shown.contains("spaces") && shown.contains("team-7"),
            "{shown}"
        );
        // migrate-vault seals it into the spaces store, bound to it.
        let reports = migrate_vault(&stores, &key).unwrap();
        assert_eq!(
            reports
                .iter()
                .map(|(store, report)| (*store, report.encrypted, report.skipped))
                .collect::<Vec<_>>(),
            [("secrets", 0, 1), ("spaces", 1, 0)]
        );
        assert!(check_sealed_stores(&stores).is_ok());
        let spaces = SealedVault::open_in(&dir.0.join("spaces"), &key, Store::SPACES).unwrap();
        assert_eq!(
            spaces.fetch(&"team-7".parse().unwrap()).unwrap().as_bytes(),
            b"members"
        );
        // Under another store's label, it does not open.
        assert!(
            SealedVault::open(&dir.0.join("spaces"), &key)
                .and_then(|vault| vault.fetch(&"team-7".parse().unwrap()))
                .is_err()
        );
        // Runs' traces, off here, are none, though some were kept once.
        let traces = dir.0.join("schedules.trace");
        std::fs::create_dir(&traces).unwrap();
        let kept: Vec<_> = sealed_stores(&config, None);
        assert!(kept.iter().all(|(store, _)| *store != Store::TRACE));
        config.scheduler.trace = traces.clone();
        assert!(sealed_stores(&config, None).contains(&(Store::TRACE, traces)));
        // Nor are the notes of where schedules' runs got to, in a run's session.
        let notes = dir.0.join("schedules.notes");
        assert!(kept.iter().all(|(store, _)| *store != Store::NOTES));
        config.scheduler.notes = notes.clone();
        assert!(sealed_stores(&config, None).contains(&(Store::NOTES, notes)));
        // Scheduling off and no output gate: those two aren't kept.
        config.scheduler = crate::SchedulerConfig::disabled();
        let labels: Vec<_> = sealed_stores(&config, None)
            .iter()
            .map(|(store, _)| store.label())
            .collect();
        assert_eq!(labels, ["secrets", "artifacts", "spaces"]);
    }

    /// Every setting that keeps a store, with where it is under a folder.
    const STORES: [(&str, &str); 11] = [
        ("HATCHLING_SCHEDULER_DIR", "schedules"),
        ("HATCHLING_ARTIFACT_DIR", "artifacts"),
        ("HATCHLING_SPACE_DIR", "spaces"),
        ("HATCHLING_WEB_GRANTS_DIR", "sites"),
        ("HATCHLING_BROWSER_PROFILES_DIR", "profiles"),
        ("HATCHLING_BROWSER_CREDENTIALS_DIR", "sign-ins"),
        ("HATCHLING_CONVERSATION_DIR", "conversation"),
        ("HATCHLING_LIBRARY_DIR", "library"),
        ("HATCHLING_SKILLS_DIR", "skills"),
        ("HATCHLING_MEMORY_DIR", "memory"),
        ("HATCHLING_GOALS_DIR", "goals"),
    ];

    /// What an install under `dir` keeps with every setting on but `off`: its
    /// configuration, and its stores. The output gate is on unless it's `off`.
    fn install(dir: &Path, off: &str) -> (Config, Vec<(Store, PathBuf)>) {
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let mut vars: std::collections::BTreeMap<&str, String> = STORES
            .into_iter()
            .map(|(setting, name)| (setting, at(name)))
            .collect();
        vars.insert("HATCHLING_BROKER_SOCKET", at("run/broker.sock"));
        vars.insert("HATCHLING_AGENT_UID", String::from("1000"));
        vars.insert("HATCHLING_VAULT_DIR", at("vault"));
        vars.insert("HATCHLING_SKILL_TRUST_ROOTS", at("trust-roots"));
        vars.insert("HATCHLING_SKILL_ENABLEMENTS_DIR", at("skills-enabled"));
        if off == "HATCHLING_TRACE" {
            vars.insert(off, String::from("off"));
        } else {
            vars.remove(off);
        }
        // These two are kept beside the schedules, and not without them.
        if off == "HATCHLING_SCHEDULER_DIR" {
            vars.remove("HATCHLING_CONVERSATION_DIR");
            vars.remove("HATCHLING_LIBRARY_DIR");
        }
        let config = Config::parse(|key| vars.get(key).cloned()).unwrap();
        let redaction = (off != "the output gate").then(|| RedactionConfig {
            enabled: true,
            dir: dir.join("red"),
            keep_raw: true,
            timeout: std::time::Duration::from_secs(1),
            builtins: crate::output_gate::Builtins::ALL,
        });
        let stores = sealed_stores(&config, redaction.as_ref());
        (config, stores)
    }

    /// What may have become of a store nothing looked after since its setting
    /// was turned off.
    #[derive(Debug, Clone, Copy)]
    enum Damage {
        OlderKey,
        ShortKey,
        NoKey,
        Link,
        Open,
    }

    /// Does `damage` to the store at `root`, whose key was `store`'s.
    fn damaged(root: &Path, store: Store, damage: Damage) {
        let key = root.join(".store-key");
        match damage {
            Damage::OlderKey => {
                std::fs::remove_dir_all(root).unwrap();
                let older = MasterKey::generate().unwrap();
                SealedVault::open_in(root, &older, store).unwrap();
            }
            Damage::ShortKey => std::fs::write(&key, b"short").unwrap(),
            Damage::NoKey => std::fs::remove_file(&key).unwrap(),
            Damage::Link => {
                let mut aside = root.as_os_str().to_owned();
                aside.push(".aside");
                std::fs::rename(root, &aside).unwrap();
                std::os::unix::fs::symlink(&aside, root).unwrap();
            }
            Damage::Open => {
                let open = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(root, open).unwrap();
            }
        }
    }

    /// Whichever store a setting turns off, and whatever became of its folder
    /// since, a start opens every other store, and a rekey moves every other.
    /// So a store must not be listed for being there: only while its setting
    /// is on. A store added later must be in one of these settings.
    #[test]
    fn a_damaged_store_that_is_off_stops_no_start_and_no_rekey() {
        let name: SecretName = "record".parse().unwrap();
        let mut tried = std::collections::BTreeSet::from(["secrets"]);
        let settings = STORES
            .map(|(setting, _)| setting)
            .into_iter()
            .chain(["HATCHLING_TRACE", "the output gate"]);
        for (at, setting) in settings.enumerate() {
            for damage in [
                Damage::OlderKey,
                Damage::ShortKey,
                Damage::NoKey,
                Damage::Link,
                Damage::Open,
            ] {
                let dir = crate::api_auth::tests::scratch(&format!("vault-ops-off-{at}"));
                let (_, all) = install(&dir.0, "");
                assert_eq!(all.len(), Store::ALL.len(), "each store is on");
                let key = MasterKey::generate().unwrap();
                for (store, root) in &all {
                    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
                    let held = Secret::new(store.label().as_bytes().to_vec()).unwrap();
                    SealedVault::open_in(root, &key, *store)
                        .unwrap()
                        .store(&name, &held)
                        .unwrap();
                }
                let (config, on) = install(&dir.0, setting);
                let off = all.iter().filter(|store| !on.contains(store));
                let mut turned_off = 0;
                for (store, root) in off {
                    damaged(root, *store, damage);
                    tried.insert(store.label());
                    turned_off += 1;
                }
                assert!(turned_off > 0, "{setting} turns no store off");
                let case = format!("{setting} off, {damage:?}");
                // A start: every store's check, then its key.
                assert!(check_sealed_stores(&on).is_ok(), "{case}");
                let roots: Vec<_> = on.iter().map(|(it, root)| (*it, root.as_path())).collect();
                assert!(StoreKeys::unwrap(&key, &roots).is_ok(), "{case}");
                // A rekey, with it still there.
                let new = MasterKey::generate().unwrap();
                let moved = reseal_stores(&on, &key, &new);
                assert_eq!(moved.map(|it| it.len()).ok(), Some(on.len()), "{case}");
                for (store, root) in &on {
                    let read = SealedVault::open_in(root, &new, *store)
                        .and_then(|vault| vault.fetch(&name));
                    let held = read.map(|held| held.as_bytes() == store.label().as_bytes());
                    assert!(matches!(held, Ok(true)), "{case}: {}", store.label());
                }
                // And what a start does of its own with what tracing left.
                let left = crate::trace_store::remove_left(&config);
                assert!(left.is_ok(), "{case}");
            }
        }
        let every = Store::ALL.map(Store::label);
        assert_eq!(tried, std::collections::BTreeSet::from(every));
    }

    #[test]
    fn the_operator_commands_migrate_and_rekey_the_configured_vault() {
        let dir = crate::api_auth::tests::scratch("vault-ops-commands");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.socket = dir.0.join("broker.sock").to_str().unwrap().parse().unwrap();
        config.vault.root = dir.0.join("vault");
        config.vault.key_file = VaultConfig::default_key_file(&config.vault.root);
        config.artifacts.root = dir.0.join("artifacts");
        config.spaces.root = dir.0.join("spaces");
        hatchling_vault::Vault::open(&config.vault.root).unwrap();
        let planted = config.vault.root.join("tok");
        std::fs::write(&planted, b"plaintext").unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
        let name: SecretName = "tok".parse().unwrap();
        let fetch = |key: &MasterKey| {
            SealedVault::open(&config.vault.root, key)
                .and_then(|vault| vault.fetch(&name))
                .map(|secret| secret.as_bytes().to_vec())
        };
        // migrate-vault seals the configured store under the configured key.
        assert!(check_sealed_stores(&sealed_stores(&config, None)).is_err());
        run_migrate_vault(&config).unwrap();
        assert!(check_sealed_stores(&sealed_stores(&config, None)).is_ok());
        let first = load_master_key(&config.vault).unwrap();
        assert_eq!(fetch(&first).unwrap(), b"plaintext");
        // rekey-vault moves it from the configured key to a new one.
        let keys = dir.0.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
        run_rekey_vault(&config, Some(&keys.join("second"))).unwrap();
        let second = FileKey::new(keys.join("second")).load().unwrap();
        assert!(fetch(&first).is_err(), "the old key still opens it");
        assert_eq!(fetch(&second).unwrap(), b"plaintext");
        // And on from that key, reporting what it did.
        let reports =
            rekey_vault(&sealed_stores(&config, None), &second, &keys.join("third")).unwrap();
        assert_eq!(
            reports
                .iter()
                .map(|(store, report)| (*store, report.rekeyed, report.skipped))
                .collect::<Vec<_>>(),
            [("secrets", 1, 0)]
        );
        let third = FileKey::new(keys.join("third")).load().unwrap();
        assert!(fetch(&second).is_err());
        assert_eq!(fetch(&third).unwrap(), b"plaintext");
    }

    #[test]
    fn rekey_vault_reseals_every_store_under_the_new_key_and_none_under_the_old() {
        let dir = crate::api_auth::tests::scratch("vault-ops-rekey-all");
        let roots = ["secrets", "schedules", "artifacts", "spaces", "redactions"]
            .map(|name| dir.0.join(name));
        let stores: Vec<(Store, PathBuf)> = [
            Store::SECRETS,
            Store::SCHEDULES,
            Store::ARTIFACTS,
            Store::SPACES,
            Store::REDACTIONS,
        ]
        .into_iter()
        .zip(roots)
        .collect();
        let old = MasterKey::generate().unwrap();
        let name: SecretName = "record".parse().unwrap();
        for (store, root) in &stores {
            SealedVault::open_in(root, &old, *store)
                .unwrap()
                .store(
                    &name,
                    &Secret::new(store.label().as_bytes().to_vec()).unwrap(),
                )
                .unwrap();
        }
        let keys = dir.0.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
        let reports = rekey_vault(&stores, &old, &keys.join("new")).unwrap();
        assert_eq!(
            reports
                .iter()
                .map(|(store, report)| (*store, report.rekeyed, report.skipped))
                .collect::<Vec<_>>(),
            [
                ("secrets", 1, 0),
                ("schedules", 1, 0),
                ("artifacts", 1, 0),
                ("spaces", 1, 0),
                ("redactions", 1, 0)
            ]
        );
        let new = FileKey::new(keys.join("new")).load().unwrap();
        for (store, root) in &stores {
            let under = |key: &MasterKey| {
                SealedVault::open_in(root, key, *store).and_then(|vault| vault.fetch(&name))
            };
            assert_eq!(under(&new).unwrap().as_bytes(), store.label().as_bytes());
            assert!(
                matches!(
                    under(&old),
                    Err(hatchling_vault::Error::StoreKeyRefused { .. })
                ),
                "{} still opens under the old key",
                store.label()
            );
        }
    }

    #[test]
    fn rekey_vault_rotates_inside_a_keyring_and_to_a_key_file_without_one() {
        let plain = KeyringConfig::default();
        let keyring = KeyringConfig {
            keyring: Some(PathBuf::from("/srv/hatchling/vault.key/keyring")),
            ..KeyringConfig::default()
        };
        let file = Path::new("/srv/hatchling/new.key");
        assert_eq!(rekey_target(&plain, Some(file)).unwrap(), Some(file));
        assert_eq!(rekey_target(&keyring, None).unwrap(), None);
        let refused = rekey_target(&keyring, Some(file)).unwrap_err().to_string();
        assert!(
            refused.contains("/srv/hatchling/vault.key/keyring")
                && refused.contains("HATCHLING_VAULT_KEYRING")
                && refused.contains("/srv/hatchling/new.key"),
            "{refused}"
        );
        let missing = rekey_target(&plain, None).unwrap_err().to_string();
        assert!(missing.contains("rekey-vault <new-key-file>"), "{missing}");
    }

    #[test]
    fn the_output_gate_settings_follow_the_ingress() {
        let mut config = crate::api_auth::tests::owner_config(None);
        assert!(config.channel_ingress.is_none());
        assert!(redaction_config(&config).unwrap().is_none());
        // With an ingress, the gate's raw records are a store to rekey.
        config.channel_ingress = Some("/run/hatchling-test/ingress.sock".parse().unwrap());
        let redaction = redaction_config(&config).unwrap().unwrap();
        assert_eq!(
            sealed_stores(&config, Some(&redaction))
                .last()
                .map(|(store, _)| store.label()),
            Some("redactions")
        );
    }

    /// The files under `root`, by path, with their bytes.
    fn files_under(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut found = std::collections::BTreeMap::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    found.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        found
    }

    /// `rekey-vault` and `migrate-vault` beside a broker that serves refuse,
    /// and change nothing: every file is as it was, and no key is made
    /// (#1157). Once none serves, they run, and let the lock go after.
    #[test]
    fn rekey_and_migrate_beside_a_serving_broker_change_nothing() {
        let dir = crate::api_auth::tests::scratch("vault-ops-serving");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.socket = dir
            .0
            .join("sock/broker.sock")
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        std::fs::create_dir_all(dir.0.join("sock")).unwrap();
        config.vault.root = dir.0.join("vault");
        config.vault.key_file = VaultConfig::default_key_file(&config.vault.root);
        config.artifacts.root = dir.0.join("artifacts");
        config.spaces.root = dir.0.join("spaces");
        let key = load_master_key(&config.vault).unwrap();
        let name: SecretName = "tok".parse().unwrap();
        SealedVault::open(&config.vault.root, &key)
            .unwrap()
            .store(&name, &Secret::new(b"kept".to_vec()).unwrap())
            .unwrap();
        let serving = crate::sweep::take_lock(&config).unwrap();
        let refused = |said: Result<(), Error>| {
            let said = said.unwrap_err().to_string();
            assert!(
                said.contains("Hatchling is running") && said.contains("Nothing was changed"),
                "{said}"
            );
        };
        // A vault a rekey would rotate: refused, no key made, nothing changed.
        let before = files_under(&dir.0);
        let new_key = dir.0.join("new.key");
        refused(run_rekey_vault(&config, Some(&new_key)));
        assert!(!new_key.exists(), "a new key was made");
        assert_eq!(
            files_under(&dir.0),
            before,
            "a file changed beside a serving broker"
        );
        // And one more the migration would seal.
        let planted = config.vault.root.join("loose");
        std::fs::write(&planted, b"plaintext").unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = files_under(&dir.0);
        refused(run_migrate_vault(&config));
        assert_eq!(
            files_under(&dir.0),
            before,
            "a file changed beside a serving broker"
        );
        drop(serving);
        run_migrate_vault(&config).unwrap();
        assert!(check_sealed_stores(&sealed_stores(&config, None)).is_ok());
        drop(crate::sweep::take_lock(&config).unwrap());
    }

    #[test]
    fn rekey_vault_stops_before_touching_anything_when_a_store_is_stale() {
        let dir = crate::api_auth::tests::scratch("vault-ops-rekey-stale");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.socket = dir.0.join("broker.sock").to_str().unwrap().parse().unwrap();
        config.vault.root = dir.0.join("vault");
        config.vault.key_file = VaultConfig::default_key_file(&config.vault.root);
        config.artifacts.root = dir.0.join("artifacts");
        config.spaces.root = dir.0.join("spaces");
        let key = load_master_key(&config.vault).unwrap();
        let name: SecretName = "tok".parse().unwrap();
        SealedVault::open(&config.vault.root, &key)
            .unwrap()
            .store(&name, &Secret::new(b"kept".to_vec()).unwrap())
            .unwrap();
        // The spaces store, after the secrets, still holds plaintext.
        hatchling_vault::Vault::open(&config.spaces.root).unwrap();
        let planted = config.spaces.root.join("team-7");
        std::fs::write(&planted, b"members").unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
        let new_key = dir.0.join("new.key");
        let refused = run_rekey_vault(&config, Some(&new_key))
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("spaces") && refused.contains("team-7"),
            "{refused}"
        );
        assert!(!new_key.exists(), "no new key was made");
        assert_eq!(
            SealedVault::open(&config.vault.root, &key)
                .and_then(|vault| vault.fetch(&name))
                .unwrap()
                .as_bytes(),
            b"kept",
            "the secrets are still under the old key"
        );
    }

    #[test]
    fn resealing_moves_each_existing_store_and_skips_what_is_moved() {
        let dir = crate::api_auth::tests::scratch("vault-ops-reseal");
        let (old, new) = (
            MasterKey::generate().unwrap(),
            MasterKey::generate().unwrap(),
        );
        let name: SecretName = "record".parse().unwrap();
        SealedVault::open_in(&dir.0.join("spaces"), &old, Store::SPACES)
            .unwrap()
            .store(&name, &Secret::new(b"x".to_vec()).unwrap())
            .unwrap();
        let stores = [
            (Store::SECRETS, dir.0.join("absent")),
            (Store::SPACES, dir.0.join("spaces")),
        ];
        let moved = reseal_stores(&stores, &old, &new).unwrap();
        assert_eq!(
            moved
                .iter()
                .map(|(store, report)| (*store, report.rekeyed, report.skipped))
                .collect::<Vec<_>>(),
            [("spaces", 1, 0)]
        );
        assert!(!dir.0.join("absent").exists());
        let again = reseal_stores(&stores, &old, &new).unwrap();
        assert_eq!(again.first().map(|(_, report)| report.skipped), Some(1));
        assert!(
            SealedVault::open_in(&dir.0.join("spaces"), &new, Store::SPACES)
                .and_then(|vault| vault.fetch(&name))
                .is_ok()
        );
    }

    /// A rekey goes on without the key of the notes' store, which it empties,
    /// unopened. Not for another store's, nor for a master key that opens none:
    /// then nothing is thrown away.
    #[test]
    fn a_rekey_empties_the_notes_whose_key_is_lost() {
        use crate::run_note::tests::KeyLost;
        let name: SecretName = "record".parse().unwrap();
        let [old, new, another] = [(); 3].map(|()| MasterKey::generate().unwrap());
        for lost in KeyLost::ALL {
            for (at, from, emptied) in [
                (Store::NOTES, &old, true),
                (Store::SPACES, &old, false),
                (Store::NOTES, &another, false),
            ] {
                let dir = crate::api_auth::tests::scratch("vault-ops-notes-key");
                let stores = [Store::SCHEDULES, Store::SPACES, Store::NOTES]
                    .map(|store| (store, dir.0.join(store.label())));
                for (store, root) in &stores {
                    let held = Secret::new(b"x".to_vec()).unwrap();
                    let vault = SealedVault::open_in(root, &old, *store).unwrap();
                    vault.store(&name, &held).unwrap();
                }
                let damaged = dir.0.join(at.label());
                lost.befalls(&damaged, at);
                let case = format!("{lost:?}, {}", at.label());
                let moved = reseal_stores(&stores, from, &new);
                assert_eq!(moved.is_ok(), emptied, "{case}");
                assert_eq!(!damaged.join("record").exists(), emptied, "{case}");
                if emptied {
                    let reports = moved.unwrap().len();
                    assert_eq!(reports, stores.len(), "{case}");
                    let opened = SealedVault::open_in(&damaged, &new, at);
                    assert!(opened.is_ok(), "{case}");
                }
            }
            // By themselves: nothing says then that the key is this vault's.
            let dir = crate::api_auth::tests::scratch("vault-ops-notes-alone");
            let root = dir.0.join("notes");
            SealedVault::open_in(&root, &old, Store::NOTES)
                .unwrap()
                .store(&name, &Secret::new(b"x".to_vec()).unwrap())
                .unwrap();
            lost.befalls(&root, Store::NOTES);
            let moved = reseal_stores(&[(Store::NOTES, root.clone())], &old, &new);
            assert!(moved.is_err() && root.join("record").exists(), "{lost:?}");
        }
    }

    /// A rekey to a key file moves the room disk's key slot once the stores
    /// are under the new key; one that can't says the change isn't
    /// finished, and the same command again finishes it.
    #[test]
    fn a_rekey_to_a_key_file_moves_the_room_disks_key_after_the_stores() {
        use crate::room_disk::tests::{Bench, hex};
        let dir = crate::api_auth::tests::scratch("vault-ops-rekey-room");
        let old = MasterKey::generate().unwrap();
        let name: SecretName = "record".parse().unwrap();
        SealedVault::open_in(&dir.0.join("spaces"), &old, Store::SPACES)
            .unwrap()
            .store(&name, &Secret::new(b"x".to_vec()).unwrap())
            .unwrap();
        let stores = [(Store::SPACES, dir.0.join("spaces"))];
        let bench = Bench::new("rekey-room");
        bench.run(crate::room_disk::RoomDiskOp::Create).unwrap();
        let image = bench.image_id();
        let room_key = |master: &MasterKey| {
            hex(hatchling_vault::RoomRootKey::of(master)
                .image_key(&image)
                .expose())
        };
        std::fs::create_dir(bench.root.join("slots")).unwrap();
        std::fs::write(bench.root.join("slots").join(room_key(&old)), b"").unwrap();
        let new_file = dir.0.join("new.key");
        let envelope = stores.first().unwrap().1.join("record");
        let old_envelope = std::fs::read(&envelope).unwrap();
        let claim = hatchling_sys::claim_dir(&bench.root).unwrap();
        let reason = rekey_vault_with(&stores, &old, &new_file, &bench.disk)
            .unwrap_err()
            .to_string();
        assert!(reason.contains("in use by another process"), "{reason}");
        assert!(!new_file.exists(), "busy rekey created the new key file");
        assert!(
            std::fs::read(&envelope).unwrap() == old_envelope,
            "busy rekey changed a store"
        );
        assert_eq!(bench.slotted(), [room_key(&old)]);
        drop(claim);
        bench.switch("fail-luksAddKey", true);
        let refused = rekey_vault_with(&stores, &old, &new_file, &bench.disk)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("isn't finished"), "{refused}");
        let new = FileKey::new(new_file.clone()).load().unwrap();
        assert!(
            SealedVault::open_in(&dir.0.join("spaces"), &new, Store::SPACES)
                .and_then(|vault| vault.fetch(&name))
                .is_ok(),
            "the room disk's key moved before the stores"
        );
        assert_eq!(
            bench.slotted(),
            [room_key(&old)],
            "a rekey that failed took the old key out"
        );
        bench.switch("fail-luksAddKey", false);
        {
            let maintenance = crate::room_disk::maintenance(&bench.disk).unwrap();
            rekey_vault_claimed(&stores, &old, &new_file, &maintenance).unwrap();
        }
        assert_eq!(bench.slotted(), [room_key(&new)]);
    }

    /// The broker's keys hold its configured stores, and open no other;
    /// a store whose key the master key doesn't unwrap stops the start.
    #[test]
    fn hand_store_keys_holds_the_configured_stores_alone() {
        let scratch =
            std::env::temp_dir().join(format!("hatchling-hand-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir(&scratch).unwrap();
        let (secrets, spaces) = (scratch.join("vault"), scratch.join("spaces"));
        let stores = vec![
            (Store::SECRETS, secrets.clone()),
            (Store::SPACES, spaces.clone()),
        ];
        let master = MasterKey::generate().unwrap();
        SealedVault::open_in(&spaces, &master, Store::SPACES).unwrap();
        let keys = hand_store_keys(master, &stores).unwrap();
        let held: Vec<_> = keys
            .stores()
            .map(|(store, root)| (store, root.to_path_buf()))
            .collect();
        assert_eq!(held, stores);
        assert!(SealedVault::open(&secrets, &keys).is_ok());
        assert!(SealedVault::open_in(&spaces, &keys, Store::SPACES).is_ok());
        let refused = SealedVault::open_in(&scratch.join("artifacts"), &keys, Store::ARTIFACTS);
        let other = hand_store_keys(MasterKey::generate().unwrap(), &[(Store::SPACES, spaces)]);
        let _ = std::fs::remove_dir_all(&scratch);
        assert!(matches!(
            refused,
            Err(hatchling_vault::Error::StoreNotHeld { store: "artifacts" })
        ));
        assert!(matches!(
            other,
            Err(Error::Vault {
                source: hatchling_vault::Error::StoreKeyRefused { store: "spaces" }
            })
        ));
    }

    /// The stores the broker keeps: the secrets always, the others only
    /// when they're on.
    #[test]
    fn sealed_stores_lists_only_the_stores_that_are_on() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let labels = |config: &Config| -> Vec<&'static str> {
            sealed_stores(config, None)
                .into_iter()
                .map(|(store, _)| store.label())
                .collect()
        };
        config.artifacts.root = PathBuf::new();
        config.spaces.root = PathBuf::new();
        assert_eq!(labels(&config), ["secrets"]);
        config.artifacts.root = PathBuf::from("/srv/artifacts");
        config.spaces.root = PathBuf::from("/srv/spaces");
        assert_eq!(labels(&config), ["secrets", "artifacts", "spaces"]);
        config.web.grants = PathBuf::from("/srv/sites");
        assert_eq!(labels(&config), ["secrets", "artifacts", "spaces", "sites"]);
        let brokers: Vec<_> = broker_stores(&config, None)
            .into_iter()
            .map(|(store, _)| store.label())
            .collect();
        assert_eq!(brokers, ["artifacts", "spaces", "sites"]);
        // The sign-ins are a store, and the keeper's (WO-031).
        config.web.credentials = PathBuf::from("/srv/sign-ins");
        assert_eq!(
            labels(&config),
            ["secrets", "artifacts", "spaces", "sites", "credentials"]
        );
        let brokers: Vec<_> = broker_stores(&config, None)
            .into_iter()
            .map(|(store, _)| store.label())
            .collect();
        assert_eq!(brokers, ["artifacts", "spaces", "sites"]);
        // The conversation is a store, and the broker's (WO-026).
        config.web.credentials = PathBuf::new();
        config.scheduler.conversation = PathBuf::from("/srv/conversation");
        let brokers: Vec<_> = broker_stores(&config, None)
            .into_iter()
            .map(|(store, _)| store.label())
            .collect();
        assert_eq!(brokers, ["artifacts", "spaces", "sites", "conversation"]);
        // The skills the owner enabled are a store, and the broker's (WO-046).
        config.skills.enablements = PathBuf::from("/srv/skills-enabled");
        let brokers: Vec<_> = broker_stores(&config, None)
            .into_iter()
            .map(|(store, _)| store.label())
            .collect();
        assert_eq!(
            brokers,
            ["artifacts", "spaces", "sites", "conversation", "skills"]
        );
    }
}
