//! The requests the owner's standing grants covered (WO-036): kept, the
//! owner's alone, in a log of its own with the owner's records.
//!
//! A standing site grant is a standing outbound channel: the address the
//! agent asks for carries whatever it puts there. So what a grant covered
//! is kept with that address, and the owner sees it in Activity.
//!
//! - **Its own log** ([`log_path`]), bounded as every
//!   [`crate::kept_log`] is, with a bound of its own ([`MAX_KEPT`]). Never
//!   the activity log or the decisions log: a looping agent mustn't flush
//!   either.
//! - **Where the broker may write.** It was beside the grants store, whose
//!   directory is root's on an install: no record could be kept there, and
//!   the owner was asked each time. What's there still is moved as the broker
//!   starts ([`move_in`]), and is read where it can't be.
//! - **Aggregated** by task and grant. A task's first [`FIRST_KEPT`] requests
//!   under a grant are each kept, with their address. Past those, a record
//!   that counts them is kept only as the count reaches a power of two, so
//!   a task that loops adds a few records, not one per request.
//! - **Kept, or not covered.** A request the grant would cover whose record
//!   can't be kept isn't covered: the owner is asked.

use std::path::{Path, PathBuf};

use hatchling_core::ui::CoveredRecord;

use crate::Config;

/// How many records are kept, and listed: the newest.
pub const MAX_KEPT: usize = 1000;

/// How many lines the log may grow to before it's cut back to
/// [`MAX_KEPT`].
pub const MAX_LINES: usize = 2 * MAX_KEPT;

/// How many of a task's requests under one grant are each kept with their
/// address.
pub const FIRST_KEPT: u64 = 20;

/// The log's name among the owner's records.
const FILE: &str = "covered";

/// The log `config`'s grants are recorded in: with the owner's records, or
/// beside the grants store when there's no scheduler to keep them. `None`
/// when the broker keeps no grants.
#[must_use]
pub fn log_path(config: &Config) -> Option<PathBuf> {
    let beside = beside(config)?;
    let records = &config.web.records;
    Some(if records.as_os_str().is_empty() {
        beside
    } else {
        records.join(FILE)
    })
}

/// Beside the grants store, `<grants dir>.covered`: where the log is with no
/// scheduler, and was for every broker before 0.14.
pub(crate) fn beside(config: &Config) -> Option<PathBuf> {
    let grants = &config.web.grants;
    if grants.as_os_str().is_empty() {
        return None;
    }
    let mut name = grants.file_name()?.to_os_string();
    name.push(".covered");
    Some(grants.with_file_name(name))
}

/// The log an older broker left beside the grants store, while it's there
/// and that isn't where it's kept: a file, never through a link.
pub(crate) fn left_beside(config: &Config) -> Option<PathBuf> {
    let left = beside(config).filter(|left| log_path(config).as_ref() != Some(left))?;
    std::fs::symlink_metadata(&left)
        .is_ok_and(|found| found.is_file())
        .then_some(left)
}

/// Moves what [`left_beside`] finds to where the log is kept, when none is
/// there yet: at the broker's start, as its own user, before it's held to
/// its paths. One it can't move, or couldn't keep on with, stays, and is
/// still listed.
pub(crate) fn move_in(config: &Config) {
    let (Some(left), Some(log)) = (left_beside(config), log_path(config)) else {
        return;
    };
    let is_free = std::fs::symlink_metadata(&log)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    if !is_free {
        return;
    }
    let moved = crate::kept_log::goes_on(&left)
        .and_then(|()| crate::kept_log::ensure_parent(&log))
        .and_then(|()| std::fs::rename(&left, &log));
    if let Err(error) = moved {
        tracing::warn!(%error, left = %left.display(), "the addresses the owner's grants covered stay where an older Hatchling kept them");
    }
}

/// Whether a task's `count`th request under one grant is kept: each of the
/// first [`FIRST_KEPT`], then each that reaches a power of two.
#[must_use]
pub const fn kept(count: u64) -> bool {
    count <= FIRST_KEPT || count.is_power_of_two()
}

/// Keeps `record` at `path`.
///
/// # Errors
///
/// Why it couldn't be kept: the request it records isn't covered.
pub fn record(path: &Path, record: &CoveredRecord) -> std::io::Result<()> {
    crate::kept_log::append_within(path, record, MAX_LINES, MAX_KEPT)
}

/// The records `config` keeps, the newest first, then those still where an
/// older broker kept them; none when it keeps no grants.
#[must_use]
pub fn list(config: &Config) -> Vec<CoveredRecord> {
    let mut listed: Vec<CoveredRecord> = log_path(config).map_or_else(Vec::new, |path| {
        crate::kept_log::list_within(&path, MAX_KEPT)
    });
    if let Some(left) = left_beside(config) {
        let room = MAX_KEPT.saturating_sub(listed.len());
        listed.extend(crate::kept_log::list_within::<CoveredRecord>(&left, room));
    }
    listed
}

#[cfg(test)]
mod tests {
    use hatchling_core::ui::{CoveredVia, GrantScope};

    use super::*;

    /// The first requests are each kept, then as the count doubles.
    #[test]
    fn a_tasks_requests_are_kept_first_then_as_they_double() {
        assert_eq!(FIRST_KEPT, 20);
        let kept: Vec<u64> = (1..=300).filter(|count| kept(*count)).collect();
        let mut expected: Vec<u64> = (1..=20).collect();
        expected.extend([32, 64, 128, 256]);
        assert_eq!(kept, expected);
    }

    /// With the owner's records, beside the grants store when there's no
    /// place for those, and none where there's no store.
    #[test]
    fn the_log_is_with_the_owners_records() {
        let mut config = crate::api_auth::tests::owner_config(None);
        assert_eq!(log_path(&config), None);
        assert!(list(&config).is_empty());
        config.web.grants = PathBuf::from("/var/lib/hatchling/sites");
        assert_eq!(
            log_path(&config),
            Some(PathBuf::from("/var/lib/hatchling/sites.covered"))
        );
        assert_eq!(left_beside(&config), None, "it's where it's kept");
        config.web.records = PathBuf::from("/var/lib/hatchling/schedules.owner");
        assert_eq!(
            log_path(&config),
            Some(PathBuf::from("/var/lib/hatchling/schedules.owner/covered"))
        );
    }

    /// What an older broker left beside the grants is moved in once, as the
    /// broker starts. What can't be, as there's one already, or it's a link,
    /// or it couldn't be kept on with, stays as it is, and stops no record.
    #[test]
    fn a_log_left_beside_the_grants_is_moved_in_once() {
        let scratch = crate::api_auth::tests::scratch("covered-left");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.web.grants = scratch.0.join("sites");
        let left = log_path(&config).unwrap();
        config.web.records = scratch.0.join("schedules.owner");
        let log = log_path(&config).unwrap();
        let one = |count: u64| CoveredRecord {
            key: String::from("web.visit:https://a.example"),
            scope: GrantScope::Always,
            url: None,
            via: CoveredVia::Fetch,
            task: String::from("t"),
            count,
            at: String::from("2026-11-20T08:00:00Z"),
        };
        let counts = || -> Vec<u64> { list(&config).iter().map(|kept| kept.count).collect() };
        move_in(&config);
        assert!(!log.exists(), "nothing was left");
        record(&left, &one(1)).unwrap();
        assert_eq!(counts(), [1], "listed where it was left");
        move_in(&config);
        assert!(!left.exists() && log.exists());
        record(&log, &one(2)).unwrap();
        assert_eq!(counts(), [2, 1]);
        // There's one already: both stay, and both are listed.
        record(&left, &one(3)).unwrap();
        move_in(&config);
        assert!(left.exists());
        assert_eq!(counts(), [2, 1, 3]);
        // A link isn't followed, moved or listed.
        let target = scratch.0.join("target");
        std::fs::rename(&left, &target).unwrap();
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&target, &left).unwrap();
        move_in(&config);
        assert!(std::fs::symlink_metadata(&left).unwrap().is_symlink());
        assert!(!log.exists() && counts().is_empty());
        // One no record could be added to would have the owner asked each
        // time from its new place.
        std::fs::remove_file(&left).unwrap();
        std::fs::write(&left, [0xff, b'\n']).unwrap();
        move_in(&config);
        assert!(left.exists() && !log.exists());
        record(&log, &one(4)).unwrap();
        assert_eq!(counts(), [4]);
    }

    /// It's moved as the broker's own user, never as root, and before the
    /// broker is held to its paths, beside its grants not among them.
    #[test]
    fn the_start_moves_it_in_as_the_brokers_user() {
        let start = crate::test_source::shipped(include_str!("serve.rs"));
        let at = |step: &str| start.find(step).unwrap();
        let moved = at("covered::move_in(config);");
        assert!(at("broker_user::drop_to_broker()") < moved);
        assert!(moved < at("confine::confine_broker(config"));
    }

    /// Kept, listed the newest first, within its own bound.
    #[test]
    fn records_are_kept_and_listed_within_their_own_bound() {
        let scratch = crate::api_auth::tests::scratch("covered-log");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.web.grants = scratch.0.join("sites");
        let path = log_path(&config).unwrap();
        let one = |count: u64| CoveredRecord {
            key: String::from("web.visit:https://a.example"),
            scope: GrantScope::Always,
            url: Some(format!("https://a.example/{count}")),
            via: CoveredVia::Fetch,
            task: String::from("t"),
            count,
            at: String::from("2026-11-20T08:00:00Z"),
        };
        for count in 1..=3 {
            record(&path, &one(count)).unwrap();
        }
        let listed = list(&config);
        assert_eq!(
            listed.iter().map(|record| record.count).collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(MAX_LINES, 2 * MAX_KEPT);
        assert_eq!(
            (MAX_KEPT, crate::kept_log::MAX_KEPT),
            (1000, 200),
            "a bound of its own"
        );
    }
}
