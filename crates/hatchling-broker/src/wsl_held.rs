//! What keeps this Linux open in WSL (#1575).
//!
//! Windows closes a distro soon after the last thing it started in it ends,
//! whatever its services do, and a Hatchling that a security key protects is
//! locked again with it. Each thing Windows started here is the child of a
//! process of WSL's own that passes on what it reads and writes, `Relay(<its
//! id>)`: a terminal's shell, or the idle process a shortcut holds. That one
//! outlives its window where the window left jobs behind, takes them over, and
//! holds nothing open any more: so it counts while what it names is there. WSL
//! runs them as root, so another account's process of such a name isn't one.

use std::path::Path;
use std::time::Duration;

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
    if wsl {
        held(&processes(Path::new("/proc")), std::process::id())
    } else {
        Held::NotWsl
    }
}

/// What `look` finds, looked at up to `more` times again, `pause` apart, while
/// it's this window alone: what holds it may have been started just before.
pub(crate) fn once_settled(mut look: impl FnMut() -> Held, more: u32, pause: Duration) -> Held {
    let mut held = look();
    for _ in 0..more {
        if held != Held::WindowOnly {
            break;
        }
        std::thread::sleep(pause);
        held = look();
    }
    held
}

/// What of the processes in `all` keeps this Linux open, for the one of the id
/// `me`.
fn held(all: &[Process], me: u32) -> Held {
    let of = |id: u32| all.iter().find(|process| process.id == id);
    let holds = |relay: &Process| {
        relay
            .started()
            .and_then(of)
            .is_some_and(|started| started.parent == relay.id)
    };
    // No further up than there are processes: ids read one after another may
    // be of two that had the same, and then lead round.
    let mut at = of(me);
    let mine = all.iter().find_map(|_| {
        at = of(at?.parent);
        at.filter(|process| process.started().is_some())
    });
    match mine {
        Some(mine) if holds(mine) => {
            if all.iter().any(|other| other.id != mine.id && holds(other)) {
                Held::Open
            } else {
                Held::WindowOnly
            }
        }
        _ => Held::Unseen,
    }
}

impl Process {
    /// The id of what Windows started through this one, if it's WSL's relay.
    fn started(&self) -> Option<u32> {
        let named = self.name.strip_prefix("Relay(")?.strip_suffix(')')?;
        named.parse().ok()
    }
}

/// The processes `proc` lists. One that ends meanwhile is left out, and so is
/// one named as WSL's relay that root didn't start.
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
        .filter_map(|entry| {
            let read = |name| std::fs::read(entry.path().join(name)).ok();
            let found = process(&String::from_utf8_lossy(&read("stat")?))?;
            let relay = found.started().is_some();
            (!relay || roots(&String::from_utf8_lossy(&read("status")?))).then_some(found)
        })
        .collect()
}

/// Whether root started the process that `status` is of. Who owns its folder in
/// `/proc` doesn't say so: any process can have that be root.
fn roots(status: &str) -> bool {
    let started_by = status.lines().find_map(|line| line.strip_prefix("Uid:"));
    started_by.and_then(|all| all.split_whitespace().next()) == Some("0")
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
        assert_eq!(held(&all(&lines), 40), Held::WindowOnly);
    }

    #[test]
    fn another_window_or_the_shortcut_holds_it_open() {
        let mut lines = WINDOW.to_vec();
        lines.push((40, 39, "hatchling-broke"));
        lines.extend([(50, 2, "SessionLeader"), (51, 50, "Relay(52)")]);
        assert_eq!(held(&all(&lines), 40), Held::WindowOnly, "nothing under it");
        lines.push((52, 51, "sleep"));
        assert_eq!(held(&all(&lines), 40), Held::Open);
    }

    /// A window that closed leaves its relay behind with the jobs it had in
    /// the background, seen on WSL 2.5: Windows closes the Linux all the same.
    #[test]
    fn jobs_a_closed_window_left_hold_nothing() {
        let mut lines = WINDOW.to_vec();
        lines.push((40, 39, "hatchling-broke"));
        lines.extend([(51, 1, "Relay(52)"), (53, 51, "sleep")]);
        assert_eq!(held(&all(&lines), 40), Held::WindowOnly);
        // From such a job, it can't be told which window it's looked at in.
        assert_eq!(held(&all(&lines), 53), Held::Unseen);
        // Nor does another process that has the id by now.
        lines.push((52, 1, "cron"));
        assert_eq!(held(&all(&lines), 40), Held::WindowOnly);
    }

    /// What was started a moment ago is waited for, and nothing else is.
    #[test]
    fn a_hold_just_started_is_waited_for() {
        let looks = |found: &[Held], more| {
            let mut left = found.iter().copied();
            let settled = once_settled(|| left.next().unwrap(), more, Duration::ZERO);
            (settled, left.count())
        };
        let (only, open) = (Held::WindowOnly, Held::Open);
        assert_eq!(looks(&[only, only, open, only], 3), (open, 1));
        assert_eq!(looks(&[only, only, only, open], 2), (only, 1));
        assert_eq!(looks(&[Held::Unseen, open], 3), (Held::Unseen, 1));
        assert_eq!(looks(&[only, open], 0), (only, 1));
    }

    /// A command that Windows didn't start, one that isn't in the list, and
    /// ids that lead round: none is taken for "nothing holds it".
    #[test]
    fn what_cant_be_told_isnt_said() {
        let mut lines = WINDOW.to_vec();
        lines.extend([(50, 31, "sleep"), (40, 1, "hatchling-broke")]);
        assert_eq!(held(&all(&lines), 40), Held::Unseen, "a service");
        assert_eq!(held(&all(&lines), 77), Held::Unseen, "not listed");
        let round = all(&[(40, 41, "a"), (41, 40, "b"), (31, 2, "Relay(32)")]);
        assert_eq!(held(&round, 40), Held::Unseen, "round");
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

    /// A program of another account can take a relay's name: it's left out of
    /// the list, and so is one that doesn't say whose it is.
    #[test]
    fn only_roots_own_relay_counts() {
        let scratch = crate::suggestions::tests::scratch("wsl-held");
        let put = |id: u32, name: &str, status: Option<&str>| {
            let dir = scratch.join(id.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("stat"), format!("{id} ({name}) S 2 2 2")).unwrap();
            if let Some(status) = status {
                std::fs::write(dir.join("status"), status).unwrap();
            }
        };
        put(
            31,
            "Relay(32)",
            Some("Name:\tRelay(32)\nUid:\t0\t0\t0\t0\n"),
        );
        put(
            41,
            "Relay(42)",
            Some("Name:\tRelay(42)\nUid:\t1000\t0\t0\t0\n"),
        );
        put(51, "Relay(52)", Some("Name:\tRelay(52)\n"));
        put(61, "Relay(62)", None);
        put(71, "bash", None);
        let mut listed: Vec<u32> = processes(&scratch)
            .iter()
            .map(|process| process.id)
            .collect();
        listed.sort_unstable();
        let _ = std::fs::remove_dir_all(&scratch);
        assert_eq!(listed, [31, 71]);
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
