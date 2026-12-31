//! What keeps this Linux open in WSL (#1575).
//!
//! Windows closes a distro soon after the last thing it started in it ends,
//! whatever its services do, and a Hatchling that a security key protects is
//! locked again with it. Each thing Windows started here is the child of a
//! process of WSL's own that passes on what it reads and writes, `Relay(<its
//! id>)`: a terminal's shell, or the idle process a shortcut holds.

use std::path::Path;

/// How WSL names the process between Windows and what it started here.
const RELAY: &str = "Relay(";

/// A process, by what its line in `/proc` says.
#[derive(Debug, PartialEq, Eq)]
struct Process {
    id: u32,
    parent: u32,
    name: String,
}

/// What keeps this Linux open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    /// This isn't WSL, so nothing has to.
    NotWsl,
    /// Something Windows started, beside what this command was run in.
    Open,
    /// Only what this command was run in: soon after that ends, so does this.
    WindowOnly,
    /// It can't be told: this wasn't started from Windows, or WSL names its
    /// own processes in another way than it did.
    Unseen,
}

/// What keeps this Linux open now, in WSL if `wsl`.
pub(crate) fn held_open(wsl: bool) -> Held {
    if !wsl {
        return Held::NotWsl;
    }
    match held(&processes(Path::new("/proc")), std::process::id()) {
        Some(true) => Held::Open,
        Some(false) => Held::WindowOnly,
        None => Held::Unseen,
    }
}

/// Whether another thing of Windows' than what the process `me` was run in is
/// among those in `all`. `None` where `me` isn't seen to be Windows'.
fn held(all: &[Process], me: u32) -> Option<bool> {
    let of = |id: u32| all.iter().find(|process| process.id == id);
    let relay = |id: u32| of(id).is_some_and(|process| process.name.starts_with(RELAY));
    let mut at = of(me)?;
    // No further than there are processes: ids read one after another may be
    // of two that had the same, and then lead round.
    let mine = all.iter().find_map(|_| {
        let parent = at.parent;
        at = of(parent).unwrap_or(at);
        relay(parent).then_some(parent)
    })?;
    Some(
        all.iter()
            .any(|process| process.parent != mine && relay(process.parent)),
    )
}

/// The processes `proc` lists. One that ends meanwhile is left out.
fn processes(proc: &Path) -> Vec<Process> {
    std::fs::read_dir(proc)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|byte| byte.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read(entry.path().join("stat")).ok())
        .filter_map(|line| process(&String::from_utf8_lossy(&line)))
        .collect()
}

/// The process a `stat` line is of: its id, its name in brackets, its state
/// and its parent. A name may hold brackets and spaces of its own, so it ends
/// at the last.
fn process(line: &str) -> Option<Process> {
    let (id, rest) = line.split_once(" (")?;
    let (name, rest) = rest.rsplit_once(") ")?;
    Some(Process {
        id: id.parse().ok()?,
        parent: rest.split(' ').nth(1)?.parse().ok()?,
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The processes of `lines`: id, parent, name.
    fn all(lines: &[(u32, u32, &str)]) -> Vec<Process> {
        lines
            .iter()
            .map(|&(id, parent, name)| Process {
                id,
                parent,
                name: name.to_owned(),
            })
            .collect()
    }

    /// As WSL 2.5 lays them out: systemd, WSL's own, the logins it makes for
    /// itself, and this command, 40, in a window through `sudo`.
    const WINDOW: [(u32, u32, &str); 9] = [
        (1, 0, "systemd"),
        (2, 1, "init-systemd(Ub"),
        (9, 2, "login"),
        (10, 9, "bash"),
        (20, 1, "hatchling-broke"),
        (30, 2, "SessionLeader"),
        (31, 30, "Relay(32)"),
        (32, 31, "bash"),
        (39, 32, "sudo"),
    ];

    #[test]
    fn a_window_alone_doesnt_hold_its_linux_open_past_itself() {
        let mut lines = WINDOW.to_vec();
        lines.push((40, 39, "hatchling-broke"));
        // What else runs in the same window goes with it.
        lines.push((41, 32, "sleep"));
        assert_eq!(held(&all(&lines), 40), Some(false));
    }

    #[test]
    fn another_window_or_the_shortcut_holds_it_open() {
        let mut lines = WINDOW.to_vec();
        lines.push((40, 39, "hatchling-broke"));
        lines.extend([(50, 2, "SessionLeader"), (51, 50, "Relay(52)")]);
        assert_eq!(
            held(&all(&lines), 40),
            Some(false),
            "a relay whose program ended holds nothing"
        );
        lines.push((52, 51, "sleep"));
        assert_eq!(held(&all(&lines), 40), Some(true));
    }

    /// A command that Windows didn't start, one that isn't in the list, and
    /// ids that lead round: none is taken for "nothing holds it".
    #[test]
    fn what_cant_be_told_isnt_said() {
        let mut lines = WINDOW.to_vec();
        lines.extend([(50, 31, "sleep"), (40, 1, "hatchling-broke")]);
        assert_eq!(held(&all(&lines), 40), None, "a service");
        assert_eq!(held(&all(&lines), 77), None, "not listed");
        let round = all(&[(40, 41, "a"), (41, 40, "b"), (31, 2, "Relay(32)")]);
        assert_eq!(held(&round, 40), None, "round");
    }

    #[test]
    fn a_process_is_read_from_its_line_whatever_its_name() {
        let read = |line| process(line).map(|found| (found.id, found.parent, found.name));
        assert_eq!(
            read("31 (Relay(32)) S 30 30 30 0 -1"),
            Some((31, 30, String::from("Relay(32)")))
        );
        assert_eq!(
            read("7 (a) b (c) R 5 7"),
            Some((7, 5, String::from("a) b (c")))
        );
        for broken in ["", "x (a) S 1 2", "7 (a) S x 2", "7 (a) S", "7 a S 1"] {
            assert_eq!(read(broken), None, "{broken}");
        }
    }

    #[test]
    fn off_wsl_nothing_has_to_hold_it() {
        assert_eq!(held_open(false), Held::NotWsl);
        assert_ne!(held_open(true), Held::NotWsl);
    }

    /// The machine's own list: this test's process is in it, with its parent.
    #[test]
    fn this_process_is_among_those_listed() {
        let listed = processes(Path::new("/proc"));
        let me = listed
            .iter()
            .find(|process| process.id == std::process::id())
            .unwrap();
        assert_eq!(me.parent, std::os::unix::process::parent_id());
        assert_eq!(processes(Path::new("/nowhere")), []);
    }
}
