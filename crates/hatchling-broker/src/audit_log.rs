//! The broker's audit trails, kept within a bound.
//!
//! The activity log and the vault's access log are appended a line at a
//! time (a line of the access log that counts is written over in place,
//! [`rewrite`]), and kept for whoever looks into what happened, so they aren't
//! cut to their newest lines. Once a log would pass [`MAX_BYTES`], what it
//! holds moves to its older copy ([`older`]), replacing the copy before,
//! and the log starts again. Between them they keep at least the newest
//! [`MAX_BYTES`] and at most twice that (#1216, #1217).
//!
//! The log moves by copying, not by renaming: the activity log sits in
//! the state directory, which is root's, where the broker's user can't
//! make or rename a file. Its older copy is made at start, with the log
//! ([`crate::broker_user::state_files`]). Each append holds the log's
//! `flock`, so no writer's line lands between the copy and the emptying.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{FileExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// How large a log grows before it moves to its older copy: 16 MiB.
pub const MAX_BYTES: u64 = 16 << 20;

/// Whether a log that couldn't move has said so: once, not at each line.
static STUCK_SAID: AtomicBool = AtomicBool::new(false);

/// The older copy of the log at `log`: its name with `.1` after it.
#[must_use]
pub fn older(log: &Path) -> PathBuf {
    let mut name = log.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// Appends `line` and a newline to the log at `log`, first moving what
/// the log holds to its older copy if the line would take it past
/// [`MAX_BYTES`].
///
/// # Errors
///
/// The error if the log can't be opened, locked or written. A log that
/// can't move to its older copy is written all the same, so no line is
/// lost, and the move is tried again at the next line.
pub fn append(log: &Path, line: &str) -> io::Result<()> {
    append_at(log, line).map(|_| ())
}

/// [`append`], and where in the log the line begins, for [`rewrite`].
///
/// # Errors
///
/// As [`append`].
pub fn append_at(log: &Path, line: &str) -> io::Result<u64> {
    append_within(log, line, MAX_BYTES, &STUCK_SAID)
}

/// Writes `line` over the line `was`, as long, which begins at `at` in the
/// log at `log`.
///
/// Whether it was there to write over: not once the log has moved to its older copy, or is gone, and then nothing is written.
///
/// # Errors
///
/// The error if the log can't be opened, locked, read or written.
pub fn rewrite(log: &Path, at: u64, was: &str, line: &str) -> io::Result<bool> {
    if was.len() != line.len() {
        return Ok(false);
    }
    // Not opened to append: what is would be written at its end.
    let file = match OpenOptions::new().read(true).write(true).open(log) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    hatchling_sys::flock_exclusive(&file)?;
    let mut there = vec![0_u8; was.len()];
    match file.read_exact_at(&mut there, at) {
        Ok(()) if there == was.as_bytes() => {}
        Ok(()) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(error) => return Err(error),
    }
    file.write_all_at(line.as_bytes(), at)?;
    Ok(true)
}

/// [`append`], moving the log once it would pass `max_bytes`, and setting
/// `said` when it first says a log couldn't move. Where the line begins.
fn append_within(log: &Path, line: &str, max_bytes: u64, said: &AtomicBool) -> io::Result<u64> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .open(log)?;
    // Let go when the file is closed, at the end.
    hatchling_sys::flock_exclusive(&file)?;
    let held = file.metadata()?.len();
    let adding = u64::try_from(line.len())
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    if held > 0 && held.saturating_add(adding) > max_bytes {
        if let Err(error) = move_to_older(&mut file, log) {
            if !said.swap(true, Ordering::Relaxed) {
                tracing::warn!(%error, log = %log.display(), "an audit log couldn't move to its older copy: it grows until it can");
            }
        }
    }
    let end = file.metadata()?.len();
    let torn = ends_torn(&file, end);
    let mut text = String::with_capacity(line.len().saturating_add(2));
    if torn {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    file.write_all(text.as_bytes())?;
    Ok(end.saturating_add(u64::from(torn)))
}

/// Whether `file`, `held` bytes long, ends part way through a line: its
/// writer was stopped, or the disk was full. The next line starts afresh,
/// so it's read whole and only the torn one is lost.
fn ends_torn(file: &File, held: u64) -> bool {
    let mut last = *b"\n";
    held.checked_sub(1)
        .is_some_and(|at| file.read_exact_at(&mut last, at).is_ok() && last != *b"\n")
}

/// Copies what `file`, the log at `log`, holds over its older copy, then
/// empties it. The copy is opened first, so a log that can't move costs
/// no read of it, and the older copy is left as it was.
fn move_to_older(file: &mut File, log: &Path) -> io::Result<()> {
    let mut copy = hatchling_sys::open_to_replace(&older(log))?;
    file.seek(SeekFrom::Start(0))?;
    io::copy(file, &mut copy)?;
    copy.sync_data()?;
    file.set_len(0)?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("hatchling-audit-log-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn the_older_copy_is_the_name_with_one_after_it() {
        assert_eq!(
            older(Path::new("/var/lib/hatchling/schedules.activity")),
            Path::new("/var/lib/hatchling/schedules.activity.1")
        );
        assert_eq!(
            older(Path::new("vault/.access.log")),
            Path::new("vault/.access.log.1")
        );
    }

    /// A log at its bound moves whole to its older copy, replacing the one
    /// before, and starts again with the line: nothing newer is lost.
    #[test]
    fn a_log_that_would_pass_its_bound_moves_to_its_older_copy() {
        let dir = Dir::new("moves");
        let log = dir.0.join("schedules.activity");
        // Twelve bytes a line: three fit in 36, a fourth would pass it.
        for line in ["line 000001", "line 000002", "line 000003"] {
            append_within(&log, line, 36, &AtomicBool::new(false)).unwrap();
        }
        assert_eq!(read(&older(&log)), "", "within its bound, it stays");
        append_within(&log, "line 000004", 36, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            read(&older(&log)),
            "line 000001\nline 000002\nline 000003\n"
        );
        assert_eq!(read(&log), "line 000004\n");
        for line in ["line 000005", "line 000006", "line 000007"] {
            append_within(&log, line, 36, &AtomicBool::new(false)).unwrap();
        }
        assert_eq!(
            read(&older(&log)),
            "line 000004\nline 000005\nline 000006\n",
            "the copy before is replaced"
        );
        assert_eq!(read(&log), "line 000007\n");
        let mode = |path: &Path| {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode(&log), mode(&older(&log))), (0o600, 0o600));
    }

    /// A line cut short by a crash or a full disk doesn't take the next one
    /// with it.
    #[test]
    fn a_line_after_a_torn_one_is_read_whole() {
        let dir = Dir::new("torn");
        let log = dir.0.join("log");
        append(&log, "whole").unwrap();
        assert_eq!(read(&log), "whole\n");
        std::fs::write(&log, "whole\n{\"cut\":").unwrap();
        append(&log, "next").unwrap();
        append(&log, "last").unwrap();
        assert_eq!(read(&log), "whole\n{\"cut\":\nnext\nlast\n");
    }

    /// A line is written over in place, the lines after it left as they
    /// were, and only where it still is: a log that moved is left alone.
    #[test]
    fn a_line_is_written_over_only_where_it_still_is() {
        let dir = Dir::new("rewrite");
        let log = dir.0.join("log");
        assert_eq!(append_at(&log, "first").unwrap(), 0);
        let at = append_at(&log, "count 1").unwrap();
        append(&log, "after").unwrap();
        assert!(rewrite(&log, at, "count 1", "count 2").unwrap());
        assert_eq!(read(&log), "first\ncount 2\nafter\n");
        assert!(!rewrite(&log, at, "count 1", "count 3").unwrap());
        assert!(!rewrite(&log, at, "count 2", "count 10").unwrap());
        std::fs::write(&log, "new\n").unwrap();
        assert!(!rewrite(&log, at, "count 2", "count 3").unwrap());
        assert_eq!(read(&log), "new\n");
        std::fs::write(&log, "cut short").unwrap();
        let next = append_at(&log, "count 1").unwrap();
        assert!(rewrite(&log, next, "count 1", "count 2").unwrap());
        assert_eq!(read(&log), "cut short\ncount 2\n");
        std::fs::remove_file(&log).unwrap();
        assert!(!rewrite(&log, 0, "count 2", "count 3").unwrap());
        assert!(!log.exists(), "a log that's gone isn't made here");
        // Only a log too short says the line isn't there. One that can't be
        // read, here from past any file's end, is an error.
        append(&log, "count 1").unwrap();
        assert!(!rewrite(&log, 1_000, "count 1", "count 2").unwrap());
        assert!(rewrite(&log, u64::MAX, "count 1", "count 2").is_err());
        assert_eq!(read(&log), "count 1\n");
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        assert!(rewrite(&log, 0, "count 2", "count 3").is_err());
    }

    /// One line longer than the bound is still kept, alone.
    #[test]
    fn a_line_longer_than_the_bound_is_kept() {
        let dir = Dir::new("long");
        let log = dir.0.join("log");
        append_within(
            &log,
            "a line far past the bound",
            8,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(read(&log), "a line far past the bound\n");
        assert!(!older(&log).exists(), "an empty log doesn't move");
        append_within(&log, "next", 8, &AtomicBool::new(false)).unwrap();
        assert_eq!(read(&older(&log)), "a line far past the bound\n");
        assert_eq!(read(&log), "next\n");
    }

    /// An older copy that can't be written leaves every line in the log,
    /// and says so once, at the first line that couldn't move it.
    #[test]
    fn a_log_that_cant_move_keeps_every_line() {
        let dir = Dir::new("stuck");
        let log = dir.0.join("log");
        std::fs::create_dir(older(&log)).unwrap();
        let said = AtomicBool::new(false);
        let logged: Vec<String> = ["one", "two", "three"]
            .into_iter()
            .map(|line| {
                crate::test_log::captured(|| {
                    append_within(&log, line, 6, &said).unwrap();
                })
            })
            .collect();
        assert_eq!(read(&log), "one\ntwo\nthree\n");
        let saying: Vec<bool> = logged
            .iter()
            .map(|lines| lines.contains("couldn't move to its older copy"))
            .collect();
        assert_eq!(
            saying,
            [false, true, false],
            "said once, when it first couldn't move"
        );
    }

    /// A writer waits while another holds the log, as a reader of it
    /// does: no line lands between a move's copy and its emptying.
    #[test]
    fn a_writer_waits_for_the_log_held() {
        let dir = Dir::new("held");
        let log = dir.0.join("log");
        std::fs::write(&log, b"").unwrap();
        let held = File::open(&log).unwrap();
        hatchling_sys::flock_exclusive(&held).unwrap();
        std::thread::scope(|scope| {
            let writer =
                scope.spawn(|| append_within(&log, "after", 400, &AtomicBool::new(false)).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert_eq!(read(&log), "", "nothing written while it's held");
            drop(held);
            writer.join().unwrap();
        });
        assert_eq!(read(&log), "after\n");
    }

    /// Writers in separate threads, each opening the log as separate
    /// processes do, lose no line across the moves.
    #[test]
    fn writers_at_once_lose_no_line_across_the_moves() {
        let dir = Dir::new("writers");
        let log = dir.0.join("log");
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let log = &log;
                scope.spawn(move || {
                    for n in 0..500 {
                        append_within(
                            log,
                            &format!("w{writer} {n:04}"),
                            6000,
                            &AtomicBool::new(false),
                        )
                        .unwrap();
                    }
                });
            }
        });
        let mut kept: Vec<String> = read(&older(&log))
            .lines()
            .chain(read(&log).lines())
            .map(str::to_owned)
            .collect();
        let count = kept.len();
        kept.sort();
        kept.dedup();
        assert_eq!(kept.len(), count, "no line twice");
        // The log moved twice, when it would pass 6000 bytes of 8-byte
        // lines: what the copy holds is the second's, and nothing since is
        // left out.
        assert!(count >= 749, "{count} lines kept");
        assert!(
            read(&log).len() <= 6000 && read(&older(&log)).len() <= 6000,
            "each within its bound"
        );
        // Every line from the oldest kept on is there: none lost to a move.
        for writer in 0..4 {
            let mine: Vec<u32> = kept
                .iter()
                .filter_map(|line| line.strip_prefix(&format!("w{writer} ")))
                .map(|n| n.parse().unwrap())
                .collect();
            let Some(&first) = mine.first() else {
                continue;
            };
            assert_eq!(mine, (first..500).collect::<Vec<u32>>(), "writer {writer}");
        }
    }
}
