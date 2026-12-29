//! A bounded log the broker keeps for the owner.
//!
//! One JSON record per line in one file, `0600`, newest last. Past
//! [`MAX_LINES`] lines it's cut back to the newest [`MAX_KEPT`], through a
//! sibling `.next` file renamed over it. The owner's decisions
//! ([`crate::decisions`]) and their Feed page's posts
//! ([`crate::feed_page`]) are kept this way, and what became of the ideas
//! on their Ideas page ([`crate::idea_signals`]), with a bound of its own.

use std::fs::OpenOptions;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// How many records are kept, and listed: the newest.
pub const MAX_KEPT: usize = 200;

/// How many lines a file may grow to before it's cut back to
/// [`MAX_KEPT`].
pub const MAX_LINES: usize = 2 * MAX_KEPT;

/// The largest file read.
pub const MAX_FILE_BYTES: u64 = 8 << 20;

/// Serializes the broker's writers.
static WRITES: Mutex<()> = Mutex::new(());

/// Appends `record` to the log at `path`, cutting it back if it's grown
/// past [`MAX_LINES`].
///
/// # Errors
///
/// Returns the error if the record can't be written, or the log can't be
/// read back or cut.
pub fn append<T: Serialize>(path: &Path, record: &T) -> std::io::Result<()> {
    append_within(path, record, MAX_LINES, MAX_KEPT)
}

/// Appends `record` to the log at `path`, cutting it back to the newest
/// `kept` lines if it's grown past `max_lines`: [`append`] with a bound
/// of the log's own.
///
/// # Errors
///
/// Returns the error if the record can't be written, or the log can't be
/// read back or cut.
pub fn append_within<T: Serialize>(
    path: &Path,
    record: &T,
    max_lines: usize,
    kept: usize,
) -> std::io::Result<()> {
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    ensure_parent(path)?;
    let mut line = serde_json::to_string(record)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?
        .write_all(line.as_bytes())?;
    let lines = lines(path)?;
    if lines.len() > max_lines {
        let newest = lines
            .get(lines.len().saturating_sub(kept)..)
            .unwrap_or_default();
        replace(path, newest)?;
    }
    Ok(())
}

/// Whether a record could be added to the log at `path`, which is there: it
/// reads, and it opens to be written.
///
/// # Errors
///
/// Why not.
pub(crate) fn goes_on(path: &Path) -> std::io::Result<()> {
    lines(path)?;
    OpenOptions::new().append(true).open(path).map(drop)
}

/// Puts `lines` in place of all the log at `path` has, whole or not at all.
fn replace(path: &Path, lines: &[String]) -> std::io::Result<()> {
    let next = next_path(path);
    let mut text = lines.join("\n");
    text.push('\n');
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(text.as_bytes())?;
    std::fs::rename(&next, path)
}

/// Changes the records of the log at `path` by `change`, each for what it
/// gives in its place: none leaves it as it is, as is a line that doesn't
/// read. A log that isn't there has none.
///
/// # Errors
///
/// Returns the error if the log can't be read or written: then it's as it was.
pub fn change<T: Serialize + DeserializeOwned>(
    path: &Path,
    change: impl Fn(&T) -> Option<T>,
) -> std::io::Result<()> {
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut lines = match lines(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        read => read?,
    };
    let mut changed = false;
    for line in &mut lines {
        let new = serde_json::from_str(line)
            .ok()
            .and_then(|record| change(&record));
        if let Some(new) = new {
            *line = serde_json::to_string(&new)?;
            changed = true;
        }
    }
    if changed {
        replace(path, &lines)?;
    }
    Ok(())
}

/// Makes `path`'s directory, the owner's alone (`0700`), if it's missing:
/// the install makes it for the broker's user; a broker run without root
/// makes it here.
///
/// # Errors
///
/// Returns the error if it can't be made.
pub fn ensure_parent(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && !parent.is_dir() => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
        }
        _ => Ok(()),
    }
}

/// Where a cut-back log is written before it's renamed over `path`.
#[must_use]
pub fn next_path(path: &Path) -> PathBuf {
    let extension = path.extension().map_or_else(String::new, |extension| {
        format!("{}.", extension.to_string_lossy())
    });
    path.with_extension(format!("{extension}next"))
}

/// The file's lines, if it's small enough to read.
fn lines(path: &Path) -> std::io::Result<Vec<String>> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::other("the log is too large to read"));
    }
    BufReader::new(file).lines().collect()
}

/// The records kept at `path`, the newest first; none when there's no
/// file or it can't be read. A line that doesn't read is skipped.
#[must_use]
pub fn list<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    list_within(path, MAX_KEPT)
}

/// The newest `kept` records at `path`, the newest first: [`list`] for a
/// log with a bound of its own.
#[must_use]
pub fn list_within<T: DeserializeOwned>(path: &Path, kept: usize) -> Vec<T> {
    let Ok(lines) = lines(path) else {
        return Vec::new();
    };
    lines
        .iter()
        .rev()
        .filter_map(|line| serde_json::from_str(line).ok())
        .take(kept)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-kept-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_are_kept_and_listed_newest_first() {
        let dir = scratch("kept");
        let path = dir.join("schedules.feed");
        assert!(list::<u32>(&path).is_empty(), "no file: none");
        append(&path, &1_u32).unwrap();
        append(&path, &2_u32).unwrap();
        assert_eq!(list::<u32>(&path), [2, 1]);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // One is changed where it is, and the rest is left as it was.
        change(&path, |n: &u32| (*n == 1).then_some(7)).unwrap();
        assert_eq!(list::<u32>(&path), [2, 7]);
        change(&dir.join("none"), |n: &u32| Some(*n)).unwrap();
        assert!(!dir.join("none").exists());
        // A line that doesn't read is skipped, and a change leaves it.
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("not a number\n");
        std::fs::write(&path, text).unwrap();
        assert_eq!(list::<u32>(&path), [2, 7]);
        change(&path, |n: &u32| (*n == 7).then_some(1)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "1\n2\nnot a number\n");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(change(&path, |n: &u32| Some(*n)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_is_bounded_to_the_newest() {
        let dir = scratch("bounded");
        let path = dir.join("schedules.feed");
        for n in 0..=MAX_LINES {
            append(&path, &n).unwrap();
        }
        let listed = list::<usize>(&path);
        assert_eq!(listed.len(), MAX_KEPT);
        assert_eq!(listed.first(), Some(&MAX_LINES));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().lines().count(),
            MAX_KEPT,
            "cut back past {MAX_LINES} lines"
        );
        assert!(!next_path(&path).exists(), "nothing left over");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "the cut-back file is the owner's alone too"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_log_with_a_bound_of_its_own_is_cut_back_to_it() {
        let dir = scratch("own-bound");
        let path = dir.join("idea-signals");
        for n in 0..5_u32 {
            append_within(&path, &n, 5, 3).unwrap();
        }
        assert_eq!(list::<u32>(&path), [4, 3, 2, 1, 0], "not past its bound");
        append_within(&path, &5_u32, 5, 3).unwrap();
        assert_eq!(
            list::<u32>(&path),
            [5, 4, 3],
            "past it: the newest it keeps"
        );
        assert!(!next_path(&path).exists(), "nothing left over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_next_file_sits_beside_the_log() {
        assert_eq!(
            next_path(Path::new("/var/lib/hatchling/schedules.decisions")),
            Path::new("/var/lib/hatchling/schedules.decisions.next")
        );
        assert_eq!(
            next_path(Path::new("/var/lib/hatchling/feed")),
            Path::new("/var/lib/hatchling/feed.next")
        );
    }

    #[test]
    fn a_log_that_cant_be_written_or_read_keeps_nothing() {
        let dir = scratch("broken");
        // Its directory can't be made where a file stands.
        std::fs::write(dir.join("missing"), "").unwrap();
        let path = dir.join("missing").join("schedules.feed");
        assert!(append(&path, &1_u32).is_err());
        // A missing directory is made, the owner's alone.
        let made = dir.join("owner").join("feed");
        append(&made, &1_u32).unwrap();
        assert_eq!(
            std::fs::metadata(dir.join("owner"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(list::<u32>(&path).is_empty());
        let big = dir.join("big.feed");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(list::<u32>(&big).is_empty());
        assert!(append(&big, &1_u32).is_err(), "too large to read back");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
