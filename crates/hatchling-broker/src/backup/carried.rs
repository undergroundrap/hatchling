//! What a restore keeps of today.
//!
//! A backup is of its own day. What the owner has decided since on money,
//! sites and pausing would be undone by bringing it back whole, so where
//! today's stores are there:
//!
//! - **Usage limits and counted days** stay as they are. Of the backup's, only
//!   what today's directory lacks comes back, a spend limit where today's
//!   limits set none included: the backup's choice of model comes back too,
//!   and may be one that's paid for.
//! - **A site blocked today** stays blocked, beside the backup's blocks. A
//!   grant comes back only while today has it in force too.
//! - **A pause that's on** stays on.
//!
//! With nothing of today's, as on a new machine, the backup's come back as
//! they are. What's there and can't be read never stops a restore, since a
//! damaged store is what one mends: then the strict side holds, and the owner
//! is told ([`carry`]).
//!
//! It's all done in what's staged. Today's stores are read from copies there,
//! and nothing in place changes.

use std::path::Path;
use std::{fs, io};

use hatchling_core::ui::UsageLimits;
use hatchling_scheduler::Timestamp;
use hatchling_vault::{MasterKey, SealedVault, Store};

use super::{Place, drop_staging, staged_at, store_dirs};
use crate::config::{Config, SchedulerConfig};
use crate::model_choice::charges;
use crate::model_switch::DEFAULT_SPEND_MICRO_USD;
use crate::site_blocks::Listed;
use crate::site_grants::{self, Kept, SiteGrants};
use crate::usage::{LIMITS_FILE, Unreadable, dollars, read_limits, set_limits};
use crate::{Error, pause_ops, site_blocks};

/// Where the copies of today's stores are, in what's staged: no place has
/// this name.
const TODAY: &str = ".today";

/// What the owner is told of their schedules, when the backup has them.
const SCHEDULES: &str = "Schedules and hooks are as in the backup, ones you've removed since included: look through Schedules in the app, which shows a hook only while it's on hold.";

/// What's swapped in once today's has been carried over.
#[derive(Debug)]
pub(super) struct Carried {
    /// The places to swap in: today's usage directory isn't one, but each of
    /// its files that comes from the backup is. They go first: a restore cut
    /// short never leaves the backup's choice of a paid model without the
    /// limits it's to run under.
    pub(super) places: Vec<Place>,
    /// What the owner is told.
    pub(super) said: Vec<String>,
}

/// Carries over what holds of today, at `now`, into the backup of `places`
/// at `staging`, opened by its `key`.
///
/// # Errors
///
/// [`Error`] when what's staged can't be written: then nothing is to be
/// restored.
pub(super) fn carry(
    config: &Config,
    places: &[Place],
    staging: &Path,
    key: &MasterKey,
    now: Timestamp,
) -> Result<Carried, Error> {
    let mut said = schedules(&config.scheduler.root, places, staging, key, now)?;
    said.extend(
        sites(&config.web.grants, places, staging, key, now).map_err(|reason| Error::Usage {
            reason: format!(
                "the sites you've blocked couldn't be kept, so nothing was changed: {reason}"
            ),
        })?,
    );
    let (places, limits) = usage(&config.scheduler, places, staging)?;
    said.extend(limits);
    Ok(Carried { places, said })
}

/// Whether any of `names` is in `dir`, or can't be told not to be.
fn is_there(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| {
        !fs::symlink_metadata(dir.join(name))
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    })
}

/// Today's store `store` at `root`, copied under `staging` and opened by
/// `key`: its entries `names`, and its key.
///
/// # Errors
///
/// Why it can't be read.
fn todays<'k>(
    (root, store): (&Path, Store),
    names: &[&str],
    staging: &Path,
    key: &'k MasterKey,
) -> Result<SealedVault<'k>, String> {
    let copy = staging.join(TODAY).join(store.label());
    copied(root, &copy, names).map_err(|error| error.to_string())?;
    open(&copy, key, store)
}

fn open<'k>(root: &Path, key: &'k MasterKey, store: Store) -> Result<SealedVault<'k>, String> {
    SealedVault::open_in(root, key, store).map_err(|error| error.to_string())
}

/// Copies `names` and the dotfiles in `from`, a sealed store, to `to`. One
/// that isn't a file is no entry of a store's, and nothing is read through
/// a link.
fn copied(from: &Path, to: &Path, names: &[&str]) -> io::Result<()> {
    store_dirs(to).map_err(io::Error::other)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('.') && !names.contains(&name.as_ref()) {
            continue;
        }
        let mut file = hatchling_sys::open_regular_itself(&entry.path())?
            .ok_or_else(|| io::Error::other(format!("{name} isn't a file")))?;
        io::copy(
            &mut file,
            &mut fs::File::create(to.join(entry.file_name()))?,
        )?;
    }
    Ok(())
}

/// Keeps a pause that's on today, on in the schedules staged. What the owner
/// is told, of that and of the schedules.
fn schedules(
    root: &Path,
    places: &[Place],
    staging: &Path,
    key: &MasterKey,
    now: Timestamp,
) -> Result<Vec<String>, Error> {
    let Some(staged) = staged_at(root, places, staging) else {
        return Ok(Vec::new());
    };
    let mut said = Vec::new();
    if staged.is_dir() {
        said.push(String::from(SCHEDULES));
    }
    let names = [pause_ops::PAUSE];
    let mut told = if is_there(root, &names) {
        let today = todays((root, Store::SCHEDULES), &names, staging, key);
        if let Err(error) = &today {
            tracing::warn!(%error, "today's pause can't be read");
        }
        staged.parent().map_or(Ok(()), store_dirs)?;
        pause_ops::stays_on(today.as_ref().ok(), &staged, key, now)?
    } else {
        None
    };
    if told.is_none() && staged.is_dir() {
        told = pause_ops::comes_back(&staged, key);
    }
    said.extend(told.map(String::from));
    Ok(said)
}

/// The sites a store keeps: those blocked, and those allowed.
struct Lists {
    blocks: Result<Listed, String>,
    grants: Result<Kept, String>,
}

impl Lists {
    /// Those in `vault`, opened, or not.
    fn of(vault: Result<SealedVault<'_>, String>) -> Self {
        let lists = match vault {
            Ok(vault) => Self {
                blocks: site_blocks::read(&vault),
                grants: SiteGrants::moved_in(&vault),
            },
            Err(error) => Self {
                blocks: Err(error.clone()),
                grants: Err(error),
            },
        };
        let unread = [lists.blocks.as_ref().err(), lists.grants.as_ref().err()];
        for error in unread.into_iter().flatten() {
            tracing::warn!(%error, "a list of sites can't be read, today's or the backup's");
        }
        lists
    }
}

/// Keeps today's blocks in the sites staged, and of the backup's grants only
/// those in force today. What the owner is told.
///
/// Today's blocks stand without the backup's when those can't be read, and
/// the backup's without today's. When neither can be, the backup's stays as
/// it is, as a list that can't be read refuses every site, but its grants go:
/// the owner mends that list by deleting it, and none is to come in force
/// then.
fn sites(
    root: &Path,
    places: &[Place],
    staging: &Path,
    key: &MasterKey,
    now: Timestamp,
) -> Result<Vec<String>, String> {
    let Some(staged) = staged_at(root, places, staging) else {
        return Ok(Vec::new());
    };
    if !is_there(root, &site_grants::ENTRIES) {
        return Ok(Vec::new());
    }
    let mut today = Lists::of(todays(
        (root, Store::SITES),
        &site_grants::ENTRIES,
        staging,
        key,
    ));
    if today.blocks.is_err() && !is_there(root, &[site_blocks::ENTRY]) {
        // There for certain not: nothing is blocked.
        today.blocks = Ok(Listed::new());
    }
    let then = Lists::of(open(&staged, key, Store::SITES));
    let mut said = Vec::new();
    let Some(listed) = blocked(&today, &then, &mut said) else {
        for name in site_grants::ENTRIES {
            if name != site_blocks::ENTRY && is_there(&staged, &[name]) {
                fs::remove_file(staged.join(name)).map_err(|error| error.to_string())?;
            }
        }
        return Ok(said);
    };
    let held = allowed(&today, &then, (&listed, now), &mut said);
    if then.blocks.is_err() || then.grants.is_err() {
        // What can't be read may be sealed under a key that can't be, either.
        drop_staging(&staged);
    }
    let vault = open(&staged, key, Store::SITES)?;
    site_blocks::write(&vault, &listed)?;
    SiteGrants::write(&vault, &held)?;
    Ok(said)
}

/// The sites to be blocked, `today`'s and `then`'s, and in `said` what the
/// owner is told of them: `None` when neither list can be read.
fn blocked(today: &Lists, then: &Lists, said: &mut Vec<String>) -> Option<Listed> {
    match (&today.blocks, &then.blocks) {
        (Ok(today), Ok(then)) => {
            if today.keys().any(|host| !then.contains_key(host)) {
                said.push(String::from(
                    "Every site you've blocked since the backup is still blocked.",
                ));
            }
            let unblocked = then
                .keys()
                .filter(|host| !site_blocks::covers(today, host))
                .count();
            let (listed, left) = site_blocks::beside(today.clone(), then.clone());
            if unblocked > left {
                said.push(String::from(
                    "A site you'd blocked then and don't block today is blocked again: unblock it in Permissions, under Websites.",
                ));
            }
            if left > 0 {
                said.push(format!(
                    "The list of blocked sites is full, so {left} of the backup's didn't fit on it."
                ));
            }
            Some(listed)
        }
        (Err(_), Ok(then)) => {
            said.push(String::from(if then.is_empty() {
                "Today's list of blocked sites couldn't be read, and the backup has none, so no site is blocked: block them again in Permissions, under Websites."
            } else {
                "Today's list of blocked sites couldn't be read, so the backup's holds: block again any site you've blocked since."
            }));
            Some(then.clone())
        }
        (Ok(today), Err(_)) => {
            said.push(String::from(
                "The backup's list of blocked sites couldn't be read, so today's holds.",
            ));
            Some(today.clone())
        }
        (Err(_), Err(_)) => {
            said.push(String::from(
                "Neither today's list of blocked sites nor the backup's could be read, so the agent can't open any site: sudo hatchling-broker doctor says how to mend it. No site is allowed any more: once the list is mended, the agent asks you for each.",
            ));
            None
        }
    }
}

/// The grants to be put back: `then`'s that are in force today, and none that
/// `listed` covers. In `said`, what the owner is told of them.
///
/// None when a list they need can't be read. Today's blocks are one: a block
/// takes the grants under it away, so without them no grant is known to hold.
fn allowed(
    today: &Lists,
    then: &Lists,
    (listed, now): (&Listed, Timestamp),
    said: &mut Vec<String>,
) -> Kept {
    let (Ok(_), Ok(grants), Ok(then)) = (&today.blocks, &today.grants, &then.grants) else {
        said.push(String::from(
            "No site is allowed any more, as a list of sites couldn't be read: the agent asks you for each.",
        ));
        return Kept::default();
    };
    let held = then.held_to(grants, listed, now.as_second());
    if held.then {
        said.push(String::from(
            "A site you allowed then and don't allow today isn't allowed again: the agent asks you first.",
        ));
    }
    if held.since {
        said.push(String::from(
            "A site you've allowed since the backup isn't allowed any more: the agent asks you first.",
        ));
    }
    held.kept
}

/// What's swapped in, what's of usage first, and what the owner is told of
/// their limits.
///
/// When the usage directory holds anything today, it stays, and of what's
/// staged only the files it lacks are put in it, and the limits when they're
/// to change ([`limits`]).
///
/// # Errors
///
/// [`Error`] when the limits can't be staged: then nothing is to be restored.
fn usage(
    scheduler: &SchedulerConfig,
    places: &[Place],
    staging: &Path,
) -> Result<(Vec<Place>, Vec<String>), Error> {
    let dir = &scheduler.usage;
    let mut rest = places.to_vec();
    let Some(at) = places.iter().position(|place| place.path == *dir) else {
        return Ok((rest, Vec::new()));
    };
    let place = rest.remove(at);
    let staged = staging.join(&place.name);
    let is_used = fs::symlink_metadata(dir).is_ok_and(|kind| kind.is_dir())
        && fs::read_dir(dir).map_or(true, |mut inside| inside.next().is_some());
    let owner_dir = scheduler.owner_dir();
    let choice = staged_at(&owner_dir, places, staging).unwrap_or(owner_dir);
    let (changed, said) = limits(scheduler, is_used, (&staged, &choice));
    if let Some(limits) = &changed {
        set_limits(&staged, limits).map_err(|error| Error::Usage {
            reason: format!(
                "your usage limits couldn't be written, so nothing was changed: {error:?}"
            ),
        })?;
    }
    let mut first = if is_used {
        names_in(&staged)
            .into_iter()
            .filter(|file| !is_there(dir, &[file]) || (changed.is_some() && *file == LIMITS_FILE))
            .map(|file| Place {
                name: format!("{}/{file}", place.name),
                path: dir.join(file),
                part: place.part,
            })
            .collect()
    } else {
        vec![place]
    };
    first.append(&mut rest);
    Ok((first, said))
}

/// The limits to be put in place of those there, or `None` for as they are,
/// and what the owner is told. The backup's usage directory is `staged`, and
/// its choice of model is in `choice`; today's directory `is_used`.
///
/// Today's are kept. The backup's hold where there are none, and where they
/// can't be read and it sets some; with none set there either, today's stay
/// as they are, and hold every model call back until the owner sets them.
///
/// Whichever hold, a limit on spending is added when they've none: the
/// backup's, or the default one when its model is charged for and today's
/// isn't, as when the owner switches to such a one.
fn limits(
    scheduler: &SchedulerConfig,
    is_used: bool,
    (staged, choice): (&Path, &Path),
) -> (Option<UsageLimits>, Vec<String>) {
    let (dir, file) = (&scheduler.usage, scheduler.usage.join(LIMITS_FILE));
    let then = read_limits(staged);
    let today = (is_used && is_there(dir, &[LIMITS_FILE])).then(|| read_limits(dir));
    // Only a file gives way to one.
    let gives_way = fs::symlink_metadata(file).is_ok_and(|there| there.is_file());
    let none = UsageLimits::default();
    let mut said = Vec::new();
    let mut is_changed = false;
    let mut limits = match (today, then) {
        (Some(Ok(today)), _) => {
            said.push(String::from(
                "Your usage limits and what's been counted toward them are today's, not the backup's.",
            ));
            today
        }
        (Some(Err(Unreadable)), Ok(then)) if then != none && gives_way => {
            said.push(String::from(
                "What's been counted toward your usage limits is today's. Today's limits couldn't be read, so the backup's hold: look at them in Settings, under Usage.",
            ));
            is_changed = true;
            then
        }
        (Some(Err(Unreadable)), _) => {
            said.push(String::from(
                "Today's usage limits can't be read, and none could be taken from the backup, so Hatchling won't call a model until you set them again in Settings, under Usage.",
            ));
            return (None, said);
        }
        (None, Ok(then)) => {
            if is_used {
                said.push(String::from(if then == none {
                    "What's been counted toward your usage limits is today's, not the backup's."
                } else {
                    "What's been counted toward your usage limits is today's. The limits are the backup's, as none were set today."
                }));
            }
            then
        }
        (None, Err(Unreadable)) => {
            said.push(String::from(
                "The backup's usage limits can't be read, so Hatchling won't call a model until you set them in Settings, under Usage.",
            ));
            return (None, said);
        }
    };
    if spends(&limits) {
        return (is_changed.then_some(limits), said);
    }
    let was_free = matches!(today, Some(Err(_))) || !charges(scheduler, &scheduler.owner_dir());
    if let Some(then) = then.ok().filter(spends) {
        limits.daily_spend_micro_usd = then.daily_spend_micro_usd;
        limits.monthly_spend_micro_usd = then.monthly_spend_micro_usd;
        is_changed = true;
        said.push(String::from(
            "Today's set no limit on spending, so the backup's is added: look at it in Settings, under Usage.",
        ));
    } else if was_free && charges(scheduler, choice) {
        limits.monthly_spend_micro_usd = Some(DEFAULT_SPEND_MICRO_USD);
        is_changed = true;
        said.push(format!(
            "The model the backup brings back is paid for, and no limit on spending was set, so one of {} a month is: change it in Settings, under Usage.",
            dollars(DEFAULT_SPEND_MICRO_USD)
        ));
    }
    (is_changed.then_some(limits), said)
}

/// Whether `limits` hold spending, in a day or a month.
const fn spends(limits: &UsageLimits) -> bool {
    limits.daily_spend_micro_usd.is_some() || limits.monthly_spend_micro_usd.is_some()
}

/// The names of what's in `dir`: none when it isn't there.
fn names_in(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

#[cfg(test)]
mod tests;
