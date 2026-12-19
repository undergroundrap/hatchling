//! Whether this WSL distro is cut off from Windows, as Windows Setup leaves
//! its own (WO-037, #1284): no Windows drive mounted, and no Windows program
//! startable from it.
//!
//! The drives are read from what's mounted: one can be any letter, mounted
//! anywhere. Whether Windows programs can be started is read from the distro's
//! own settings, and whether they were changed since it started. The kernel's
//! table of other systems' programs doesn't say: it's one for every WSL
//! distro, so it shows what another one put there, and an open distro can
//! start them with no entry in it.
//!
//! What can't be told is said to be so, and never to be cut off.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use super::Finding;

/// What doctor says of this distro's seal.
pub(super) fn check() -> Finding {
    wsl_seal_said(&WslSeal::here())
}

/// What doctor reads of a WSL distro's seal from Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WslSeal {
    /// Whether this is WSL.
    wsl: bool,
    /// Where the Windows drives are mounted, if that could be read.
    drives: Option<BTreeSet<String>>,
    /// Whether its settings have WSL mount the Windows drives.
    automount: bool,
    /// Whether its settings let it start Windows programs (WSL interop).
    interop: bool,
    /// Whether its settings were changed since it started, if that's known:
    /// WSL reads them only as it starts.
    changed: Option<bool>,
}

impl WslSeal {
    fn here() -> Self {
        let settings = Path::new("/etc/wsl.conf");
        // The service's mounts too, where they can be read: a terminal opened
        // as an administrator can have others.
        let mounts = std::fs::read("/proc/self/mountinfo").ok().map(|mut own| {
            own.push(b'\n');
            own.extend(std::fs::read("/proc/1/mountinfo").unwrap_or_default());
            own
        });
        Self::of(
            super::under_wsl(),
            mounts.as_deref(),
            &std::fs::read(settings).unwrap_or_default(),
            changed_since(settings, Path::new("/run")),
        )
    }

    /// The seal of a distro with these `mounts` and `settings`.
    fn of(wsl: bool, mounts: Option<&[u8]>, settings: &[u8], changed: Option<bool>) -> Self {
        // WSL may stop at a byte that isn't text, and leave the rest on.
        let settings = std::str::from_utf8(settings).unwrap_or_default();
        Self {
            wsl,
            drives: mounts.map(|mounts| {
                String::from_utf8_lossy(mounts)
                    .lines()
                    .filter_map(windows_drive)
                    .collect()
            }),
            automount: turned_on(settings, "automount"),
            interop: turned_on(settings, "interop"),
            changed,
        }
    }
}

/// Whether the file at `settings` was changed after `run` was made, which is
/// as the distro starts. `None` where that can't be told: a kernel older than
/// 5.18 doesn't say when `/run` was made. With no file there's no change.
///
/// Its change time is read, as a file moved into place keeps the time it was
/// written, and a link's own too, which can be pointed elsewhere.
fn changed_since(settings: &Path, run: &Path) -> Option<bool> {
    if !settings.exists() {
        return Some(false);
    }
    let started = std::fs::metadata(run).ok()?.created().ok()?;
    let started = started.duration_since(UNIX_EPOCH).ok()?;
    let mut changed = false;
    for found in [
        std::fs::metadata(settings),
        std::fs::symlink_metadata(settings),
    ] {
        let found = found.ok()?;
        let at = Duration::new(
            u64::try_from(found.ctime()).ok()?,
            u32::try_from(found.ctime_nsec()).ok()?,
        );
        changed |= at > started;
    }
    Some(changed)
}

/// What WSL takes for a space in its settings.
const SPACES: [char; 2] = [' ', '\t'];

/// Whether `wsl.conf` leaves `section` on, as WSL reads it: on unless it's
/// plainly turned off, and the first that's said counts. A line WSL would
/// pass over is never taken to turn it off.
fn turned_on(settings: &str, section: &str) -> bool {
    let mut here = false;
    for line in settings.lines() {
        // WSL ends a line here too, and this doesn't.
        if line.contains('\r') {
            return true;
        }
        let line = line.trim_matches(SPACES);
        if let Some(header) = line.strip_prefix('[') {
            let (name, rest) = header.split_once(']').unwrap_or_default();
            here = name.eq_ignore_ascii_case(section) && ends_here(rest);
        } else if let Some((key, value)) = line.split_once('=') {
            let key = key.trim_end_matches(SPACES);
            if here && key.eq_ignore_ascii_case("enabled") {
                return !says_off(value);
            }
        }
        // It goes on in the next line, which is then no line of its own.
        if line.ends_with('\\') {
            return true;
        }
    }
    true
}

/// Whether a setting's `value` is off, plainly: alone, or in quotes.
fn says_off(value: &str) -> bool {
    let value = value.trim_start_matches(SPACES);
    let (word, rest) = value.strip_prefix('"').map_or_else(
        || value.split_at(value.find([' ', '\t', '#']).unwrap_or(value.len())),
        |quoted| quoted.split_once('"').unwrap_or_default(),
    );
    (word == "0" || word.eq_ignore_ascii_case("false")) && ends_here(rest)
}

/// Whether `rest`, what's after a setting, is only spaces or a comment.
fn ends_here(rest: &str) -> bool {
    let rest = rest.trim_start_matches(SPACES);
    rest.is_empty() || rest.starts_with('#')
}

/// Where `mount`, a line of `mountinfo`, has a Windows drive or folder, if
/// it's one. WSL mounts them over 9P, over virtio where that's turned on, or
/// in WSL 1 by a file system of their own. What else it shares so, such as
/// its graphics drivers, isn't the owner's files.
fn windows_drive(mount: &str) -> Option<String> {
    let (place, file_system) = mount.split_once(" - ")?;
    let mut said = file_system.split(' ');
    let (kind, source) = (said.next()?, said.next()?);
    let options = said.next().unwrap_or_default();
    let windows = match kind {
        "9p" => options
            .split([',', ';'])
            .any(|option| option == "aname=drvfs"),
        // Named for what they are, or by a number WSL makes up.
        "virtiofs" => source.starts_with("drvfs") || made_up(source),
        _ => kind == "drvfs",
    };
    windows.then_some(place)?.split(' ').nth(4).map(unescaped)
}

/// Whether `name` is a number as WSL makes them up: a GUID.
fn made_up(name: &str) -> bool {
    name.len() == 36 && name.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
}

/// A path as `mountinfo` writes it, with its `\040` a space again.
fn unescaped(path: &str) -> String {
    let mut parts = path.split('\\');
    let mut whole = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let byte = part.get(..3).map(|digits| u8::from_str_radix(digits, 8));
        if let Some(Ok(byte)) = byte {
            whole.push(char::from(byte));
            whole.push_str(part.get(3..).unwrap_or_default());
        } else {
            whole.push('\\');
            whole.push_str(part);
        }
    }
    whole
}

/// What doctor says of a WSL distro's seal: cut off from the Windows drives
/// and Windows programs, as Windows Setup leaves it, or not. Only what's
/// known to be cut off is said to be: the rest is noted.
fn wsl_seal_said(seal: &WslSeal) -> Finding {
    if !seal.wsl {
        return Finding::Unchecked(String::from("not WSL"));
    }
    let Some(drives) = &seal.drives else {
        return Finding::Note {
            what: String::from(
                "this WSL distro may not be cut off from Windows: what's mounted here couldn't be read",
            ),
            fix: String::from("Run `mount` here, and look for your Windows drives"),
        };
    };
    let mut open = Vec::new();
    if !drives.is_empty() {
        let places: Vec<&str> = drives.iter().map(String::as_str).collect();
        let drives = if places.len() == 1 { "drive" } else { "drives" };
        open.push(format!(
            "it can read your Windows {drives} ({})",
            places.join(", ")
        ));
    } else if seal.automount {
        open.push(String::from(
            "your Windows drives are mounted when it next starts",
        ));
    }
    if seal.interop {
        open.push(String::from(
            "it can start Windows programs (WSL interop is on)",
        ));
    }
    let known = !open.is_empty();
    if !seal.interop && seal.changed == Some(true) {
        open.push(String::from(
            "it may still start Windows programs, as /etc/wsl.conf was changed since this distro started",
        ));
    } else if !seal.interop && seal.changed.is_none() {
        open.push(String::from(
            "it may still start Windows programs, as this kernel can't say whether /etc/wsl.conf was changed since this distro started",
        ));
    }
    if open.is_empty() {
        return Finding::Fine(String::from(
            "cut off from your Windows drives and Windows programs",
        ));
    }
    let fix = if seal.automount || seal.interop {
        "In /etc/wsl.conf set [automount] enabled=false and [interop] enabled=false, then run `wsl --terminate <distro>` in Windows. Windows Setup does this for its own distro"
    } else {
        match seal.changed {
            Some(true) => {
                "Its settings are right now, and count from its next start: run `wsl --terminate <distro>` in Windows"
            }
            None => {
                "Its settings are right, and count from its next start: if you changed them since the last one, run `wsl --terminate <distro>` in Windows. `wsl --update` brings a kernel that can say"
            }
            Some(false) => {
                "Its settings already keep WSL from mounting drives, so something else did: unmount it, and take it out of /etc/fstab if it's there"
            }
        }
    };
    Finding::Note {
        what: format!(
            "this WSL distro {} cut off from Windows: {}. Anything that escapes a cell here could reach them",
            if known { "isn't" } else { "may not be" },
            open.join(", and ")
        ),
        fix: String::from(fix),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As WSL 2.5 writes them, on a distro open to Windows.
    const DRIVERS: &str = "933 936 0:34 / /usr/lib/wsl/drivers ro,nosuid,nodev,noatime - 9p drivers ro,aname=drivers;fmask=222;dmask=222,cache=5,access=client,msize=65536,trans=fd,rfd=8,wfd=8";
    const C: &str = r"1001 936 0:147 / /mnt/c rw,noatime - 9p C:\134 rw,aname=drvfs;path=C:\;uid=1000;gid=1000;symlinkroot=/mnt/,cache=5,access=client,msize=65536,trans=fd,rfd=6,wfd=6";
    /// As Windows Setup writes it.
    const SEALED: &str = "[boot]\nsystemd=true\n\n[automount]\nenabled=false\n\n[interop]\nenabled=false\nappendWindowsPath=false\n";

    /// What doctor says of a WSL distro with these mounts and settings: its
    /// kind, its words, and what to do.
    fn said(mounts: &str, settings: &str, changed: Option<bool>) -> (&'static str, String, String) {
        let seal = WslSeal::of(true, Some(mounts.as_bytes()), settings.as_bytes(), changed);
        match wsl_seal_said(&seal) {
            Finding::Fine(words) => ("fine", words, String::new()),
            Finding::Unchecked(why) => ("unchecked", why, String::new()),
            Finding::Note { what, fix } => ("note", what, fix),
            Finding::Waits { what, fix } | Finding::Problem { what, fix } => ("other", what, fix),
        }
    }

    /// A distro open to Windows is said, by what's open; any other Linux has
    /// nothing to seal.
    #[test]
    fn a_wsl_distro_open_to_windows_is_said() {
        let before = Some(false);
        assert_eq!(said(DRIVERS, SEALED, before).0, "fine");
        let (kind, words, fix) = said(C, SEALED, before);
        assert_eq!(kind, "note");
        assert!(words.contains("Windows: it can read your Windows drive (/mnt/c). "));
        assert!(fix.contains("take it out of /etc/fstab"), "{fix}");
        let programs = SEALED.replace("[interop]\nenabled=false", "");
        let (kind, words, fix) = said(DRIVERS, &programs, before);
        assert_eq!(kind, "note");
        assert!(words.contains("Windows: it can start Windows programs (WSL interop is on). "));
        assert!(fix.starts_with("In /etc/wsl.conf set"), "{fix}");
        // Unmounted by hand, and back at the next start.
        let closed = SEALED.replace("[automount]\nenabled=false", "");
        let (kind, words, _) = said(DRIVERS, &closed, before);
        assert_eq!(kind, "note");
        assert!(words.contains("your Windows drives are mounted when it next starts. "));
        let both = format!("{C}\n{DRIVERS}\n{}\n{C}", C.replace("/mnt/c", "/work"));
        let (_, words, _) = said(&both, "", before);
        assert!(words.contains("drives (/mnt/c, /work), and it can start Windows programs"));
        assert_eq!(
            wsl_seal_said(&WslSeal::of(false, Some(C.as_bytes()), b"", before)),
            Finding::Unchecked(String::from("not WSL"))
        );
    }

    /// What can't be read is never said to be cut off, and a name that isn't
    /// text hides no drive.
    #[test]
    fn what_cant_be_told_is_not_cut_off() {
        let unread = WslSeal::of(true, None, SEALED.as_bytes(), Some(false));
        assert!(matches!(wsl_seal_said(&unread), Finding::Note { .. }));
        let (kind, words, fix) = said(DRIVERS, SEALED, None);
        assert_eq!(kind, "note");
        assert!(words.contains("may not be cut off from Windows: it may still start"));
        assert!(fix.contains("if you changed them since"), "{fix}");
        let (kind, words, fix) = said(C, SEALED, None);
        assert_eq!(kind, "note");
        assert!(words.contains("isn't cut off from Windows: it can read"));
        assert!(fix.contains("if you changed them since"), "{fix}");
        // WSL may stop reading at a name that isn't text, and leave it on.
        let named = [b"[user]\ndefault=ren\xe9\n".as_slice(), SEALED.as_bytes()].concat();
        let seal = WslSeal::of(true, Some(b""), &named, Some(false));
        assert!(seal.automount && seal.interop);
        let odd = [
            b"7 1 0:9 / /mnt/\xff rw - tmpfs x rw\n".as_slice(),
            C.as_bytes(),
        ]
        .concat();
        let seal = WslSeal::of(true, Some(&odd), SEALED.as_bytes(), Some(false));
        assert!(matches!(wsl_seal_said(&seal), Finding::Note { .. }));
    }

    /// WSL reads its settings as the distro starts: a seal written since
    /// isn't there yet, and it's told what's left to do.
    #[test]
    fn a_seal_counts_from_the_next_start() {
        let (kind, words, fix) = said(DRIVERS, SEALED, Some(true));
        assert_eq!(kind, "note");
        assert!(words.contains("may not be cut off from Windows: it may still start"));
        assert!(fix.starts_with("Its settings are right now"), "{fix}");
        for section in ["automount", "interop"] {
            let half = SEALED.replace(&format!("[{section}]\nenabled=false"), "");
            let (_, _, fix) = said(C, &half, Some(true));
            assert!(fix.starts_with("In /etc/wsl.conf set"), "{fix}");
        }
    }

    /// A change is told by when the file was changed, and by when a link to
    /// it was.
    #[test]
    fn a_change_since_the_start_is_seen() {
        let dir = std::env::temp_dir().join(format!("hatchling-seal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name);
        let pause = || std::thread::sleep(Duration::from_millis(30));
        std::fs::write(at("before"), SEALED).unwrap();
        std::os::unix::fs::symlink(at("before"), at("old-link")).unwrap();
        pause();
        std::fs::write(at("run"), "").unwrap();
        pause();
        std::fs::write(at("after"), SEALED).unwrap();
        std::os::unix::fs::symlink(at("before"), at("new-link")).unwrap();
        // A kernel older than 5.18 doesn't say when a file in memory was made.
        if std::fs::metadata(at("run")).unwrap().created().is_ok() {
            for (name, changed) in [
                ("before", false),
                ("old-link", false),
                ("none", false),
                ("after", true),
                ("new-link", true),
            ] {
                let said = changed_since(&at(name), &at("run"));
                assert_eq!(said, Some(changed), "{name}");
            }
        }
        assert_eq!(changed_since(&at("before"), &at("gone")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The settings are read as WSL reads them, and a line it passes over
    /// turns nothing off.
    #[test]
    fn the_settings_are_read_as_wsl_does() {
        for (settings, on) in [
            (SEALED, false),
            (
                " [Interop]\t# off\r\n\tEnabled = \"FALSE\" # off\r\n",
                false,
            ),
            ("[interop]\nenabled=0", false),
            ("[interop]\nenabled=false#off", false),
            ("", true),
            ("enabled=false", true),
            ("[interop]\nenabled=no", true),
            ("[interop]\n#enabled=false", true),
            ("[interop]\nappendWindowsPath=false", true),
            ("[interop]\nenabled=true\nenabled=false", true),
            ("[automount]\nenabled=false\n[interop]", true),
            ("[ interop ]\nenabled=false", true),
            ("[interop ]\nenabled=false", true),
            ("[interop] off\nenabled=false", true),
            ("[interop\nenabled=false", true),
            ("[interop]\nenabled=\"false", true),
            ("[interop]\nenabled=false\"", true),
            ("[interop]\nenabled=\" false \"", true),
            ("[interop]\nenabled=false off", true),
            ("[interop]\nenabled=\u{a0}false", true),
            ("[interop]\nx=1\r[boot]\nenabled=false", true),
            ("[boot]\ncommand=a \\\n[interop]\nenabled=false", true),
        ] {
            assert_eq!(turned_on(settings, "interop"), on, "{settings}");
        }
    }

    /// Every Windows drive counts, whatever its letter and wherever it's
    /// mounted, and nothing else WSL shares does.
    #[test]
    fn every_windows_drive_is_found_and_nothing_else_is() {
        assert_eq!(windows_drive(C).as_deref(), Some("/mnt/c"));
        assert_eq!(windows_drive(DRIVERS), None);
        let moved = C.replace("/mnt/c", r"/my\040\134files");
        assert_eq!(windows_drive(&moved).as_deref(), Some(r"/my \files"));
        assert_eq!(unescaped(r"/a\zz"), r"/a\zz", "no such escape");
        for (file_system, drive) in [
            ("virtiofs 0f8fad5b-d9cb-469f-a165-70867728950e rw", true),
            ("virtiofs drvfs rw", true),
            ("virtiofs drvfsa3 rw", true),
            ("virtiofs wslg rw", false),
            ("virtiofs a-name-of-thirty-six-characters-here rw", false),
            ("drvfs D: rw", true),
            ("ext4 /dev/sdb rw", false),
        ] {
            let mount = format!("7 1 0:9 / /mnt/d rw - {file_system}");
            assert_eq!(windows_drive(&mount).is_some(), drive, "{mount}");
        }
        assert_eq!(windows_drive("not a mount"), None);
    }
}
