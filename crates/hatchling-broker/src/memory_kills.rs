//! Whether a cell ended because the computer ran out of memory (#1335).
//!
//! A program the kernel stops says nothing of why: it ends as any killed
//! one does. The kernel counts those it stopped for want of memory, so a
//! cell that was killed, with that count gone up since its start, ended for
//! that. Two cells at once can't be told apart, and one killed by hand just
//! then is taken for it: nothing is decided by it but what's said.
//!
//! A speech cell and a browser each have a count of their own as well
//! ([`MemoryKills::of_cell`]). A browser is many programs, and any of them
//! may be the one stopped, with its controller living on (#1352). So for one
//! that failed the count alone is read, and not how it exited. It's the count
//! of the browser's own group, so another cell's program stopped meanwhile
//! isn't taken for the browser's, and no cell learns that another ran out.
//! That group goes with its cell: only for a browser that's gone whole, its
//! controller too, is the count for every cell read, as for any other cell,
//! and it's a guess as it is there.

use std::path::PathBuf;

/// What a program the kernel killed exits with: 128, and the signal's 9.
const KILLED: i32 = 128 + 9;

/// The kernel's count of the programs it stopped in cells for want of
/// memory, as it was found.
#[derive(Debug, Clone, Default)]
pub(crate) struct MemoryKills {
    /// The delegated group the cells' own is in; with none, nothing counts.
    parent: Option<PathBuf>,
    before: u64,
    /// The group of the cell's own, when it's known.
    own: Option<PathBuf>,
    own_before: u64,
}

impl MemoryKills {
    /// The count as it is, for cells under `parent`.
    pub(crate) fn now(parent: Option<PathBuf>) -> Self {
        let mut kills = Self {
            parent,
            before: 0,
            own: None,
            own_before: 0,
        };
        kills.again();
        kills
    }

    /// The same, for a cell just started in the group `own`: every program
    /// stopped in that since it was made was the cell's.
    pub(crate) fn of_cell(mut self, own: Option<PathBuf>) -> Self {
        self.own = own;
        self
    }

    /// Counts from now on.
    pub(crate) fn again(&mut self) {
        self.before = self.count();
        self.own_before = self.own_count().unwrap_or(0);
    }

    /// The count, 0 when nothing says: before the first cell there's none.
    fn count(&self) -> u64 {
        self.parent
            .as_deref()
            .and_then(hatchling_sys::cgroup::memory_kills)
            .unwrap_or(0)
    }

    /// The count of the cell's own group, when it's known and still there.
    fn own_count(&self) -> Option<u64> {
        self.own
            .as_deref()
            .and_then(hatchling_sys::cgroup::memory_kills_in)
    }

    /// Whether a cell started then, that exited `code`, was stopped for want
    /// of memory.
    pub(crate) fn ended(&self, code: i32) -> bool {
        code == KILLED && self.more()
    }

    /// Whether a program was stopped for want of memory since. A count
    /// that's lower began again: the memory controller was taken from the
    /// cells' group, and given back.
    fn more(&self) -> bool {
        went_up(self.before, self.count())
    }

    /// Whether a program of the cell's own was stopped for want of memory
    /// since. One whose group is gone, as it is for a cell that is `gone`
    /// whole, is told by the count for every cell.
    pub(crate) fn more_of_its_own(&self, gone: bool) -> bool {
        self.own_count().map_or_else(
            || gone && self.more(),
            |count| went_up(self.own_before, count),
        )
    }
}

/// Whether a count that was `before` and is `now` has one more in it.
const fn went_up(before: u64, now: u64) -> bool {
    now > 0 && now != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_killed_cell_with_one_more_stopped_for_memory_ended_for_that() {
        let parent = std::env::temp_dir().join(format!("hatchling-kills-{}", std::process::id()));
        let cells = hatchling_sys::cgroup::together(&parent);
        std::fs::create_dir_all(&cells).unwrap();
        let count = |kills: u32| {
            let events = format!("oom 9\noom_kill {kills}\noom_group_kill 9\n");
            std::fs::write(cells.join("memory.events"), events).unwrap();
        };
        // Before the first cell there's no count.
        let first = MemoryKills::now(Some(parent.clone()));
        assert!(!first.ended(137));
        count(0);
        assert!(!first.ended(137));
        count(1);
        assert!(first.ended(137));
        assert!(!first.ended(1) && !first.ended(0) && !first.ended(124));
        count(5);
        let later = MemoryKills::now(Some(parent.clone()));
        assert!(!later.ended(137), "those before it started");
        count(6);
        assert!(later.ended(137));
        count(0);
        assert!(!later.ended(137), "begun again, and none since");
        count(1);
        assert!(later.ended(137), "begun again, and one since");
        // With no cgroup nothing counts.
        assert!(!MemoryKills::now(None).ended(137));
        std::fs::remove_dir_all(parent).unwrap();
    }

    /// A cell whose own group is there is told by that group's count alone:
    /// another cell's program stopped meanwhile says nothing of it. One that's
    /// gone, with its group, is told by the count for them all, and one that
    /// lives on never is (#1352).
    #[test]
    fn another_cells_program_stopped_for_memory_is_not_this_ones() {
        let parent =
            std::env::temp_dir().join(format!("hatchling-own-kills-{}", std::process::id()));
        let cells = hatchling_sys::cgroup::together(&parent);
        let own = cells.join("cell-1");
        std::fs::create_dir_all(&own).unwrap();
        let count = |group: &std::path::Path, kills: u32| {
            std::fs::write(group.join("memory.events"), format!("oom_kill {kills}\n")).unwrap();
        };
        count(&cells, 1);
        count(&own, 0);
        let mut kills = MemoryKills::now(Some(parent.clone())).of_cell(Some(own.clone()));
        count(&cells, 2);
        for gone in [false, true] {
            assert!(!kills.more_of_its_own(gone), "another cell's: gone {gone}");
        }
        count(&own, 1);
        assert!(kills.more_of_its_own(false) && kills.more_of_its_own(true));
        kills.again();
        assert!(!kills.more_of_its_own(false), "none since");
        count(&own, 2);
        assert!(kills.more_of_its_own(false), "one more since");
        // Its group is gone with it, and one was stopped somewhere.
        std::fs::remove_dir_all(&own).unwrap();
        assert!(!kills.more_of_its_own(true), "none in any cell since");
        count(&cells, 3);
        assert!(kills.more_of_its_own(true));
        assert!(!kills.more_of_its_own(false), "it lives on: not known");
        // One stopped as the cell started is its own too.
        std::fs::create_dir(&own).unwrap();
        count(&own, 1);
        let young = MemoryKills::now(Some(parent.clone())).of_cell(Some(own));
        assert!(young.more_of_its_own(false));
        std::fs::remove_dir_all(parent).unwrap();
    }
}
