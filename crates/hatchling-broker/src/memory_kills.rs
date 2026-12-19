//! Whether a cell ended because the computer ran out of memory (#1335).
//!
//! A program the kernel stops says nothing of why: it ends as any killed
//! one does. The kernel counts those it stopped for want of memory, so a
//! cell that was killed, with that count gone up since its start, ended for
//! that. Two cells at once can't be told apart, and one killed by hand just
//! then is taken for it: nothing is decided by it but what's said.
//!
//! A browser is many programs, and any of them may be the one stopped, with
//! its controller living on (#1352). So for one that failed the count alone
//! is read, and not how it exited. It's still every cell's: the group of a
//! cell's own is the spawner's, and gone once the cell is. And it's since
//! the browser's page was last seen, which can be a while: another cell's
//! program stopped in that time is taken for the browser's.

use std::path::PathBuf;

/// What a program the kernel killed exits with: 128, and the signal's 9.
const KILLED: i32 = 128 + 9;

/// The kernel's count of the programs it stopped in cells for want of
/// memory, as it was found.
#[derive(Debug, Default)]
pub(crate) struct MemoryKills {
    /// The delegated group the cells' own is in; with none, nothing counts.
    parent: Option<PathBuf>,
    before: u64,
}

impl MemoryKills {
    /// The count as it is, for cells under `parent`.
    pub(crate) fn now(parent: Option<PathBuf>) -> Self {
        let mut kills = Self { parent, before: 0 };
        kills.again();
        kills
    }

    /// Counts from now on.
    pub(crate) fn again(&mut self) {
        self.before = self.count();
    }

    /// The count, 0 when nothing says: before the first cell there's none.
    fn count(&self) -> u64 {
        self.parent
            .as_deref()
            .and_then(hatchling_sys::cgroup::memory_kills)
            .unwrap_or(0)
    }

    /// Whether a cell started then, that exited `code`, was stopped for want
    /// of memory.
    pub(crate) fn ended(&self, code: i32) -> bool {
        code == KILLED && self.more()
    }

    /// Whether a program was stopped for want of memory since. A count
    /// that's lower began again: the memory controller was taken from the
    /// cells' group, and given back.
    pub(crate) fn more(&self) -> bool {
        let count = self.count();
        count > 0 && count != self.before
    }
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
}
