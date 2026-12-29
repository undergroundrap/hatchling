//! The sites the owner blocked for good (WO-077).
//!
//! - **A block is a host, every name under it, and every port.** A grant is
//!   narrow, one origin; a no has to be wide, or the agent asks for
//!   `m.shop.example` next. It's the operator's rule for a host
//!   ([`is_or_under`]), shared with [`crate::config::WebConfig::refuses`]. A
//!   leading `www.` is dropped where two labels remain, so the bare name
//!   isn't a way round.
//! - **Kept in an entry of its own,** beside the owner's grants in the same
//!   sealed store, written under the same lock ([`crate::site_grants`]). Not
//!   a field of the grants' record: an older broker would write that again
//!   without it, and every block would be lost.
//! - **One copy in memory for every way in** ([`Blocks`]), read before the
//!   first visit and replaced as each write lands, so the ways can't
//!   disagree, and the browser's proxy needs no key. The proxy is the lock;
//!   the looks before a visit and before a card ([`look`], [`asking`]) are
//!   there so the agent hears of it early, in the same words.
//! - **A list that can't be read refuses every site.** Read as empty, or put
//!   to the owner as a question, it would undo their no without a word. The
//!   broker's log says why, the app's list fails, and a note is kept for
//!   `hatchling-broker doctor` ([`last_read_in`]).
//! - **A store that can't be opened and keeps no list** has no block to lose:
//!   it refuses nothing, and the owner is asked, as for its grants. Nothing
//!   can be blocked there, which a block and doctor say. It's looked at again
//!   each time, so a list that comes back holds from the next look.
//! - **Only the owner blocks, lifts or lists.** No session op reaches this,
//!   and what the agent is told names no other site, no date and no way to
//!   lift one.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hatchling_core::SecretName;
use hatchling_core::ui::{BlockedSite, GrantResult};
use hatchling_egress::web::WebUrl;
use hatchling_vault::{OpensStores, SealedVault, Secret, Vault};
use serde::{Deserialize, Serialize};

use crate::Config;
use crate::error::damaged_at;
use crate::site_grants::{LATEST, SiteGrants, rfc3339};

/// The most sites the owner may block: at the longest host names, still
/// within one sealed entry and one frame.
pub const MAX_BLOCKED: usize = 100;

/// The store's entry for them, beside the grants' own.
pub(crate) const ENTRY: &str = "blocked";

/// The file in the owner's directory that says the list couldn't be read,
/// for `doctor`, which holds no key.
const UNREAD_FILE: &str = "blocked-sites-unread";

/// What [`UNREAD_FILE`] holds when there's no list and the store can't be
/// opened. Anything else there is a list that can't be read.
const NEVER_KEPT: &[u8] = b"no site is blocked, and the store can't be opened\n";

/// What the agent is told of a site the owner blocked, at every way in.
pub(crate) const OWNER_BLOCKED: &str = "the owner blocked this site, so it can't be opened and they won't be asked. Don't try it again, here or by another address: carry on without it, and say it's blocked";

/// What the agent is told of any site while the list can't be read.
pub(crate) const UNREADABLE: &str = "Hatchling can't read which sites the owner blocked, so it opens none, and the owner wasn't asked. Don't try it again in this run: carry on without it, and tell the owner that hatchling-broker doctor says how to mend it";

/// The sites blocked, by host, each with when, in Unix seconds.
pub(crate) type Listed = BTreeMap<String, i64>;

/// The list as kept.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(rename = "b")]
    blocked: Listed,
}

/// Whether `host` is `name`, or a name under it: the match ends at a dot,
/// so `notshop.example` isn't under `shop.example`.
pub(crate) fn is_or_under(host: &str, name: &str) -> bool {
    host.strip_suffix(name)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// The host a block of `site` covers, with every name under it: `None` for
/// what isn't an `https` address. A leading `www.` is dropped when two
/// labels remain.
fn host_of(site: &str) -> Option<String> {
    let url = WebUrl::parse(site).ok()?;
    let host = url.origin().host();
    let bare = host
        .strip_prefix("www.")
        .filter(|rest| rest.contains('.'))
        .unwrap_or(host);
    Some(bare.to_owned())
}

/// Whether `host` is a host in the form [`WebUrl`] gives one.
fn is_host(host: &str) -> bool {
    WebUrl::parse(&format!("https://{host}")).is_ok_and(|url| url.origin().host() == host)
}

/// Whether a block of `host` covers `site`, an origin.
pub(crate) fn covers_site(host: &str, site: &str) -> bool {
    WebUrl::parse(site).is_ok_and(|url| is_or_under(url.origin().host(), host))
}

/// Whether a block of `host` covers `destination`, `host:port` as the
/// browser's proxy has it.
pub(crate) fn covers_destination(host: &str, destination: &str) -> bool {
    is_or_under(host_in(destination), host)
}

/// The host in `destination`, `host:port`.
pub(crate) fn host_in(destination: &str) -> &str {
    destination
        .rsplit_once(':')
        .map_or(destination, |(host, _)| host)
}

/// What the broker knows of the list.
#[derive(Debug, Default)]
enum Known {
    /// It hasn't been read yet, or not since a write that failed.
    #[default]
    Unread,
    /// It couldn't be read.
    Damaged,
    /// The store can't be opened, and keeps no list. Looked at again each
    /// time: a store that's put back may hold one.
    NeverKept,
    /// What it says.
    Read(Listed),
}

impl Known {
    /// Why no agent may reach `host`, as the agent is told; `None` when it
    /// isn't blocked. A list that isn't read refuses every host.
    fn refuses(&self, host: &str) -> Option<&'static str> {
        match self {
            Self::Unread | Self::Damaged => Some(UNREADABLE),
            Self::NeverKept => None,
            Self::Read(blocked) => blocked
                .keys()
                .any(|name| is_or_under(host, name))
                .then_some(OWNER_BLOCKED),
        }
    }
}

/// The one copy in memory of a store's blocked sites, which every way to a
/// site looks at. [`of`] gives it; one made any other way hasn't been read,
/// and refuses every site.
#[derive(Debug, Default)]
pub struct Blocks(Mutex<Known>);

impl Blocks {
    /// The list of a broker with no store to keep one in: nothing is blocked,
    /// and nothing can be.
    pub(crate) const fn none() -> Self {
        Self(Mutex::new(Known::Read(Listed::new())))
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `destination`, `host:port`, is refused: blocked, or the list
    /// can't be read. What the browser's proxy asks.
    pub(crate) fn refuses(&self, destination: &str) -> bool {
        self.known().refuses(host_in(destination)).is_some()
    }

    /// The list, if it has been read.
    fn listed(&self) -> Option<Listed> {
        match &*self.known() {
            Known::Read(listed) => Some(listed.clone()),
            Known::Unread | Known::Damaged | Known::NeverKept => None,
        }
    }

    /// Whether nothing is blocked because the store, which can't be opened,
    /// keeps no list. As it was last looked at ([`Self::opened`]).
    fn never_kept(&self) -> bool {
        matches!(*self.known(), Known::NeverKept)
    }

    /// The list, from `vault` if it hasn't been read. Called with the
    /// store's lock held.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    fn listed_in(&self, vault: &SealedVault<'_>) -> Result<Listed, String> {
        self.listed().map_or_else(|| read(vault), Ok)
    }

    /// Opens the store of `grants`, with its lock held, and reads the list
    /// if it hasn't been. A change in whether it can be read is logged, and
    /// kept for `doctor` under `config`.
    fn opened<'k>(
        &self,
        config: &Config,
        grants: &SiteGrants<'k>,
    ) -> Result<(SealedVault<'k>, Listed), String> {
        let opened = grants
            .vault()
            .and_then(|vault| self.listed_in(&vault).map(|listed| (vault, listed)));
        let mut known = self.known();
        match &opened {
            Ok((_, listed)) => {
                if matches!(*known, Known::Read(_)) {
                    return opened;
                }
                if matches!(*known, Known::Damaged) {
                    tracing::info!("the sites the owner blocked can be read again");
                }
                *known = Known::Read(listed.clone());
                drop(known);
                note(config, LastRead::Fine);
            }
            // The copy stands, whatever became of the store since.
            Err(_) if matches!(*known, Known::Read(_)) => {}
            Err(error) if keeps_none(&config.web.grants) => {
                if matches!(*known, Known::NeverKept) {
                    return opened;
                }
                *known = Known::NeverKept;
                drop(known);
                tracing::error!(%error, "the store of the sites the owner blocked can't be opened; it keeps no list, so none is blocked and none can be: hatchling-broker doctor says how to mend it");
                note(config, LastRead::NeverKept);
            }
            Err(_) if matches!(*known, Known::Damaged) => {}
            Err(error) => {
                *known = Known::Damaged;
                drop(known);
                tracing::error!(%error, "the sites the owner blocked can't be read, so every site is refused: hatchling-broker doctor says how to mend it");
                note(config, LastRead::Damaged);
            }
        }
        opened
    }

    /// Writes `listed` to `vault`, then has every way in see it. A write
    /// that failed may have landed, so the list is read again before the
    /// next visit.
    fn replaced(&self, vault: &SealedVault<'_>, listed: Listed) -> Result<(), String> {
        let written = write(vault, &listed);
        *self.known() = if written.is_ok() {
            Known::Read(listed)
        } else {
            Known::Unread
        };
        written
    }
}

/// Each store's copy, by the store's root.
static KNOWN: Mutex<BTreeMap<PathBuf, Arc<Blocks>>> = Mutex::new(BTreeMap::new());

/// The copy for the store at `root`.
fn at(root: &Path) -> Arc<Blocks> {
    Arc::clone(
        KNOWN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(root.to_path_buf())
            .or_default(),
    )
}

/// The copy every way to a site under `config` looks at. With no store to
/// keep one in, as the operator may leave it, nothing is blocked.
#[must_use]
pub fn of(config: &Config) -> Arc<Blocks> {
    let root = config.web.grants.as_path();
    if root.as_os_str().is_empty() {
        Arc::new(Blocks::none())
    } else {
        at(root)
    }
}

/// Whether the store at `root` keeps no list, as it does until the owner's
/// first block: there for certain, and its entry for certain not.
fn keeps_none(root: &Path) -> bool {
    Vault::open(root).is_ok()
        && std::fs::symlink_metadata(root.join(ENTRY))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// The list `vault` keeps; empty when it keeps none.
///
/// # Errors
///
/// Why it can't be read.
pub(crate) fn read(vault: &SealedVault<'_>) -> Result<Listed, String> {
    let kept: Kept = match vault.fetch(&name()?) {
        Ok(secret) => serde_json::from_slice(secret.as_bytes())
            .map_err(|error| format!("the blocked sites are corrupt: {}", damaged_at(&error)))?,
        Err(hatchling_vault::Error::NotFound { .. }) => Kept::default(),
        Err(error) => return Err(format!("the blocked sites can't be read: {error}")),
    };
    let sound = kept.blocked.len() <= MAX_BLOCKED
        && kept
            .blocked
            .iter()
            .all(|(host, at)| is_host(host) && (0..=LATEST).contains(at));
    if sound {
        Ok(kept.blocked)
    } else {
        Err(String::from("the blocked sites hold what they can't"))
    }
}

/// Keeps `listed` in `vault`, whole.
///
/// # Errors
///
/// Why it can't be written.
pub(crate) fn write(vault: &SealedVault<'_>, listed: &Listed) -> Result<(), String> {
    let bytes = serde_json::to_vec(&Kept {
        blocked: listed.clone(),
    })
    .map_err(|error| format!("the blocked sites don't encode: {error}"))?;
    let secret =
        Secret::new(bytes).map_err(|error| format!("the blocked sites don't fit: {error}"))?;
    vault
        .store(&name()?, &secret)
        .map_err(|error| format!("the blocked sites can't be written: {error}"))
}

/// Whether one of `listed` blocks `host`, itself or as a name under it.
pub(crate) fn covers(listed: &Listed, host: &str) -> bool {
    listed.keys().any(|known| is_or_under(host, known))
}

/// `today`'s blocks, with a backup's `then` beside them while there's room,
/// and how many of those there wasn't room for and nothing there covers: a
/// list past [`MAX_BLOCKED`] is one no broker reads.
pub(crate) fn beside(mut today: Listed, then: Listed) -> (Listed, usize) {
    let mut left = 0_usize;
    for (host, at) in then {
        if today.contains_key(&host) {
            continue;
        }
        if today.len() < MAX_BLOCKED {
            today.insert(host, at);
        } else if !covers(&today, &host) {
            left = left.saturating_add(1);
        }
    }
    (today, left)
}

fn name() -> Result<SecretName, String> {
    ENTRY
        .parse()
        .map_err(|_| format!("the blocked sites' entry name {ENTRY:?} is invalid"))
}

/// Why `site` can't be granted from the store at `root`, whose `vault` is
/// open with its lock held: the owner blocked it, or the list can't be read.
///
/// # Errors
///
/// That.
pub(crate) fn grantable(root: &Path, vault: &SealedVault<'_>, site: &str) -> Result<(), String> {
    let listed = at(root).listed_in(vault)?;
    if listed.keys().any(|host| covers_site(host, site)) {
        return Err(String::from("the owner blocked this site"));
    }
    Ok(())
}

/// Why the agent can't reach `host` under `config`, as it's told: the owner
/// blocked it, or the list can't be read. `None` when it isn't blocked.
///
/// The list is read with `keys` the first time, and again while it couldn't
/// be, so one that's mended is seen without a restart.
pub(crate) fn look(config: &Config, keys: &dyn OpensStores, host: &str) -> Option<&'static str> {
    let grants = SiteGrants::of(config, keys)?;
    let blocks = of(config);
    if blocks.listed().is_none() {
        let serial = crate::site_grants::serial();
        let _ = blocks.opened(config, &grants);
        drop(serial);
    }
    blocks.known().refuses(host)
}

/// Whether the owner blocks any site under `config`, or none can say yet.
pub(crate) fn any(config: &Config) -> bool {
    of(config).listed().is_none_or(|listed| !listed.is_empty())
}

/// Reads the list as the broker starts, when the web is on: a damaged one
/// is in the log and `doctor` before anything asks for a site.
pub(crate) fn read_at_start(config: &Config, keys: &dyn OpensStores) {
    if config.web.enabled {
        // Any name does: what's wanted is the reading.
        let _ = look(config, keys, "");
    }
}

/// What `ask` answers, unless `host` is blocked under `config`: then why, as
/// the agent is told, and nothing is asked.
///
/// The list can't change while `ask` runs, so a card is never made for a
/// site as it's blocked: it's there before the block, which answers it, or
/// it isn't made. `ask` takes no lock of the store's, and doesn't wait.
///
/// # Errors
///
/// Why it's refused.
pub(crate) fn asking<T>(
    config: &Config,
    host: &str,
    ask: impl FnOnce() -> T,
) -> Result<T, &'static str> {
    let blocks = of(config);
    let known = blocks.known();
    if let Some(why) = known.refuses(host) {
        return Err(why);
    }
    let asked = ask();
    drop(known);
    Ok(asked)
}

/// Blocks `site`'s host, every name under it and every port, at `now`.
///
/// In order: the block is written, and every way in refuses the site from
/// then; the standing grants under it are removed; every running session
/// lets it go and each ask waiting for it is decided no
/// ([`crate::grant_reach::block`]). Stopped after the first, the site is
/// refused all the same, and [`unblock`] removes what the rest left.
///
/// A block made again keeps its first date, and is written again: the write
/// before may have failed.
///
/// # Errors
///
/// Why the list can't be read or written. A write that failed may have
/// landed: then the block holds, and the rest was done as for any other, but
/// it isn't sure to outlast a power cut.
pub(crate) fn block(
    config: &Config,
    keys: &dyn OpensStores,
    site: &str,
    now: i64,
) -> Result<GrantResult, String> {
    let Some(grants) = SiteGrants::of(config, keys) else {
        return Ok(GrantResult::Off);
    };
    let blocks = of(config);
    let Some(host) = host_of(site) else {
        return Ok(GrantResult::NotASite);
    };
    let serial = crate::site_grants::serial();
    let (vault, mut listed) = match blocks.opened(config, &grants) {
        Ok(opened) => opened,
        Err(error) if blocks.never_kept() => {
            tracing::error!(%error, %host, "a site couldn't be blocked: the store can't be opened");
            return Ok(GrantResult::StoreShut);
        }
        Err(error) => return Err(error),
    };
    if !listed.contains_key(&host) && listed.len() >= MAX_BLOCKED {
        return Ok(GrantResult::BlocksFull);
    }
    listed
        .entry(host.clone())
        .or_insert_with(|| now.clamp(0, LATEST));
    let written = blocks.replaced(&vault, listed);
    if let Err(error) = &written {
        let (_, kept) = blocks.opened(config, &grants)?;
        if !kept.contains_key(&host) {
            return Err(error.clone());
        }
    }
    if let Err(error) = SiteGrants::drop_under(&vault, &host, now) {
        // They cover nothing while it's blocked, and go before it's lifted.
        tracing::error!(%error, %host, "a blocked site's standing grants couldn't be removed");
    }
    crate::grant_reach::block(config, &host, now);
    drop(serial);
    if let Err(error) = written {
        return Err(format!(
            "{host} is blocked, but it isn't sure to be after a power cut: {error}"
        ));
    }
    tracing::info!(%host, "the owner blocked a site");
    Ok(GrantResult::Blocked { host })
}

/// Lifts the block of `host`, as listed, at `now`. It gives nothing back:
/// the standing grants a stopped block left are removed first, and the next
/// visit asks.
///
/// # Errors
///
/// Why the list or the grants can't be read or written: the block stands.
pub(crate) fn unblock(
    config: &Config,
    keys: &dyn OpensStores,
    host: &str,
    now: i64,
) -> Result<GrantResult, String> {
    let Some(grants) = SiteGrants::of(config, keys) else {
        return Ok(GrantResult::Off);
    };
    let blocks = of(config);
    let serial = crate::site_grants::serial();
    let (vault, mut listed) = blocks.opened(config, &grants)?;
    if listed.remove(host).is_none() {
        return Ok(GrantResult::NotFound);
    }
    SiteGrants::drop_under(&vault, host, now)?;
    blocks.replaced(&vault, listed)?;
    crate::approval_board::board(config)
        .approvals()
        .lifted(host);
    drop(serial);
    tracing::info!(%host, "the owner lifted a site's block");
    Ok(GrantResult::Unblocked)
}

/// The sites blocked, by host, each with when: none while the store can't be
/// opened and keeps no list.
///
/// # Errors
///
/// Why the list can't be read.
pub(crate) fn list(config: &Config, keys: &dyn OpensStores) -> Result<GrantResult, String> {
    let Some(grants) = SiteGrants::of(config, keys) else {
        return Ok(GrantResult::Off);
    };
    let blocks = of(config);
    let serial = crate::site_grants::serial();
    let listed = match blocks.opened(config, &grants) {
        Ok((_, listed)) => listed,
        Err(_) if blocks.never_kept() => Listed::new(),
        Err(error) => return Err(error),
    };
    drop(serial);
    Ok(GrantResult::BlockedSites {
        sites: listed
            .into_iter()
            .map(|(host, at)| BlockedSite {
                host,
                blocked_at: rfc3339(at),
            })
            .collect(),
    })
}

/// How the list was last read, as the broker keeps it for `doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastRead {
    /// It reads, or the broker never tried.
    Fine,
    /// It couldn't be read: every site is refused.
    Damaged,
    /// There's none, and the store can't be opened: nothing is blocked, and
    /// nothing can be.
    NeverKept,
}

/// Keeps for `doctor` how the list was `read`, in the owner's directory.
/// Without one, or when that fails, the log alone says.
fn note(config: &Config, read: LastRead) {
    if config.scheduler.root.as_os_str().is_empty() {
        return;
    }
    if let Err(error) = noted(&config.scheduler.owner_dir(), read) {
        tracing::warn!(%error, "whether the blocked sites can be read wasn't kept for doctor");
    }
}

fn noted(dir: &Path, read: LastRead) -> std::io::Result<()> {
    let file = dir.join(UNREAD_FILE);
    let says: &[u8] = match read {
        LastRead::Fine => {
            return match std::fs::remove_file(&file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                Ok(()) | Err(_) => Ok(()),
            };
        }
        LastRead::Damaged => b"the blocked sites can't be read\n",
        LastRead::NeverKept => NEVER_KEPT,
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&file)?
        .write_all(says)
}

/// How the broker last read the list, as it kept it in `dir`, the owner's
/// directory.
///
/// # Errors
///
/// Why that isn't known.
pub(crate) fn last_read_in(dir: &Path) -> std::io::Result<LastRead> {
    match std::fs::read(dir.join(UNREAD_FILE)) {
        Ok(says) if says == NEVER_KEPT => Ok(LastRead::NeverKept),
        Ok(_) => Ok(LastRead::Damaged),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(LastRead::Fine),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[allow(clippy::redundant_pub_crate)] // helpers shared with the tests of the ways in
#[path = "site_blocks_tests.rs"]
pub(crate) mod tests;
