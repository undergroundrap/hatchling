//! The broker's one way into the secrets store (WO-017, step 3).
//!
//! The secrets store holds the operator's credentials. The broker's own
//! reads (an egress credential, a harness vendor's key, a channel
//! account's credential, the gates' scan of held secrets) go through
//! [`Secrets::broker_read`], which names what each read is for and
//! records it in the vault's access log before releasing anything: a read
//! that can't be recorded releases nothing. No cell asks for anything in
//! the vault (#1282).
//!
//! This is the seam the keeper runs behind. With one running, as on every
//! install, it holds the secrets store's key in a process of its own, and
//! these reads are answered there. A broker with no keeper,
//! as in a test, runs them here over the keys it was handed.

use std::path::Path;

use hatchling_core::SecretName;
use hatchling_vault::{OpensStores, SealedVault, Secret};

use crate::Error;
use crate::vault_access::{Caller, Outcome};

/// The secrets store, opened with the broker's keys.
#[derive(Debug, Clone, Copy)]
pub struct Secrets<'k> {
    root: &'k Path,
    keys: &'k dyn OpensStores,
}

impl<'k> Secrets<'k> {
    /// The secrets store at `root` (the vault's), opened with `keys`.
    #[must_use]
    pub const fn new(root: &'k Path, keys: &'k dyn OpensStores) -> Self {
        Self { root, keys }
    }

    /// The broker's own read of `names`, for `purpose`: each name's
    /// secret, or `None` where nothing is stored under it.
    ///
    /// The read is recorded in the vault's access log as the broker's, as
    /// one access, before anything is returned. It is recorded as found
    /// when any secret was, not found when none was, and failed when the
    /// store couldn't be read. A read that can't be recorded returns
    /// nothing, and every secret it read is wiped.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Vault`] when the store can't be opened or a
    /// secret can't be read, and [`Error::VaultAccessLog`] when the read
    /// can't be recorded.
    pub fn broker_read(
        &self,
        purpose: &str,
        names: &[SecretName],
    ) -> Result<Vec<Option<Secret>>, Error> {
        // A broker that started a keeper asks it: the secrets store's key
        // is the keeper's alone.
        if let Some(keeper) = crate::keeper::keeper() {
            return keeper.read(purpose, names);
        }
        self.recorded_read(
            Caller::Broker {
                purpose: purpose.to_owned(),
            },
            names,
        )
    }

    /// Reads `names` for `caller`, recorded before anything is returned:
    /// as [`Self::broker_read`] without a keeper, for whoever `caller` is.
    /// The keeper reads with it for the broker and the egress authority.
    ///
    /// # Errors
    ///
    /// As [`Self::broker_read`].
    pub(crate) fn recorded_read(
        &self,
        caller: Caller,
        names: &[SecretName],
    ) -> Result<Vec<Option<Secret>>, Error> {
        let read = self.read(names);
        let outcome = match &read {
            Ok(found) if found.iter().any(Option::is_some) || found.is_empty() => Outcome::Allowed,
            Ok(_) => Outcome::NotFound,
            Err(_) => Outcome::Failed,
        };
        crate::vault_access::record(
            self.root,
            caller,
            "read",
            names.iter().map(|name| name.as_str().to_owned()).collect(),
            outcome,
        )?;
        read
    }

    /// Each of `names`, read from the store.
    fn read(&self, names: &[SecretName]) -> Result<Vec<Option<Secret>>, Error> {
        let vault =
            SealedVault::open(self.root, self.keys).map_err(|source| Error::Vault { source })?;
        names
            .iter()
            .map(|name| match vault.fetch(name) {
                Ok(secret) => Ok(Some(secret)),
                Err(hatchling_vault::Error::NotFound { .. }) => Ok(None),
                Err(source) => Err(Error::Vault { source }),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use hatchling_vault::{MasterKey, StoreKeys};

    use super::*;
    use crate::vault_access::{ACCESS_LOG, Access, read_log};

    fn name(text: &str) -> SecretName {
        text.parse().unwrap()
    }

    /// The access each read left, newest last.
    fn accesses(root: &Path) -> Vec<(Caller, String, Vec<String>, Outcome)> {
        read_log(root)
            .unwrap()
            .0
            .into_iter()
            .map(
                |Access {
                     caller,
                     action,
                     names,
                     outcome,
                     ..
                 }| (caller, action, names, outcome),
            )
            .collect()
    }

    /// A broker read is recorded, with what it was for and how it went,
    /// before anything is released; one that can't be recorded releases
    /// nothing.
    #[test]
    fn a_broker_read_is_recorded_before_anything_is_released() {
        let root =
            std::env::temp_dir().join(format!("hatchling-secrets-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        SealedVault::open(&root, &key)
            .unwrap()
            .store(&name("token"), &Secret::new(b"t".to_vec()).unwrap())
            .unwrap();
        let secrets = Secrets::new(&root, &key);
        let mut read = secrets
            .broker_read("egress", &[name("token"), name("absent")])
            .unwrap()
            .into_iter();
        assert_eq!(read.next().flatten().unwrap().as_bytes(), b"t");
        assert!(read.next().flatten().is_none());
        assert!(read.next().is_none());
        assert!(
            secrets
                .broker_read("harness", &[name("absent")])
                .unwrap()
                .into_iter()
                .all(|secret| secret.is_none())
        );
        let unheld = StoreKeys::unwrap(&key, &[]).unwrap();
        assert!(matches!(
            Secrets::new(&root, &unheld).broker_read("scan", &[name("token")]),
            Err(Error::Vault { .. })
        ));
        let broker = |purpose: &str| Caller::Broker {
            purpose: purpose.to_owned(),
        };
        let read = String::from("read");
        assert_eq!(
            accesses(&root),
            [
                (
                    broker("egress"),
                    read.clone(),
                    vec![String::from("token"), String::from("absent")],
                    Outcome::Allowed
                ),
                (
                    broker("harness"),
                    read.clone(),
                    vec![String::from("absent")],
                    Outcome::NotFound
                ),
                (
                    broker("scan"),
                    read,
                    vec![String::from("token")],
                    Outcome::Failed
                ),
            ]
        );
        // A log that can't be written: the read releases nothing.
        std::fs::remove_file(root.join(ACCESS_LOG)).unwrap();
        std::fs::create_dir(root.join(ACCESS_LOG)).unwrap();
        let unrecorded = secrets.broker_read("egress", &[name("token")]);
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(unrecorded, Err(Error::VaultAccessLog { .. })));
    }

    /// `recorded_read` records whoever it's given: the egress authority's
    /// read is recorded as the authority's.
    #[test]
    fn a_recorded_read_is_recorded_as_its_callers() {
        let root = std::env::temp_dir().join(format!(
            "hatchling-secrets-authority-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let key = MasterKey::generate().unwrap();
        SealedVault::open(&root, &key)
            .unwrap()
            .store(&name("search-brave"), &Secret::new(b"k".to_vec()).unwrap())
            .unwrap();
        let secrets = Secrets::new(&root, &key);
        let authority = Caller::Authority {
            purpose: String::from("search"),
        };
        let read = secrets
            .recorded_read(authority.clone(), &[name("search-brave")])
            .unwrap();
        let key = read.first().and_then(Option::as_ref).unwrap();
        assert_eq!(key.as_bytes(), b"k");
        let session = Caller::Session {
            uid: 7,
            cell: String::from("c"),
        };
        let absent = secrets
            .recorded_read(session.clone(), &[name("absent")])
            .unwrap();
        assert!(matches!(absent.as_slice(), [None]));
        let logged = accesses(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            logged,
            [
                (
                    authority,
                    String::from("read"),
                    vec![String::from("search-brave")],
                    Outcome::Allowed
                ),
                (
                    session,
                    String::from("read"),
                    vec![String::from("absent")],
                    Outcome::NotFound
                ),
            ]
        );
    }
}
