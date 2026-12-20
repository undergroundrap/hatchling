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

/// How a distro stands, for whoever would seal it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stands {
    /// Cut off, or not WSL.
    Sealed,
    /// Its settings leave it open, and can be changed.
    Open,
    /// Not known to be cut off, and sealing it wouldn't settle that: its
    /// settings are right already, or can't be followed.
    Unsure,
}

/// How this distro stands, and what doctor says of it.
pub(crate) fn status() -> (Stands, String) {
    let seal = WslSeal::here();
    let (what, fix) = match wsl_seal_said(&seal) {
        Finding::Fine(said) | Finding::Unchecked(said) => return (Stands::Sealed, said),
        Finding::Note { what, fix }
        | Finding::Waits { what, fix }
        | Finding::Problem { what, fix } => (what, fix),
    };
    (
        seal.stands(),
        crate::windows_setup::here(&format!("{what}\n{fix}")),
    )
}

/// What doctor reads of a WSL distro's seal from Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WslSeal {
    /// Whether this is WSL.
    wsl: bool,
    /// Where the Windows drives are mounted, if that could be read.
    drives: Option<BTreeSet<String>>,
    /// Whether its settings have WSL mount the Windows drives, if that can be
    /// told.
    automount: Option<bool>,
    /// Whether its settings let it start Windows programs (WSL interop), if
    /// that can be told.
    interop: Option<bool>,
    /// Whether its settings were changed since it started, if that's known:
    /// WSL reads them only as it starts.
    changed: Option<bool>,
}

/// The settings at `path`: none of them if there's no file, and `None` if it
/// can't be read.
fn settings_at(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        read => read.ok(),
    }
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
        let said = settings_at(settings);
        Self::of(
            super::under_wsl(),
            mounts.as_deref(),
            said.as_deref(),
            changed_since(settings, Path::new("/run")),
        )
    }

    /// The seal of a distro with these `mounts` and `settings`, each `None`
    /// if it couldn't be read.
    fn of(
        wsl: bool,
        mounts: Option<&[u8]>,
        settings: Option<&[u8]>,
        changed: Option<bool>,
    ) -> Self {
        // WSL may stop at a byte that isn't text, and leave the rest on.
        let settings = settings.and_then(|bytes| std::str::from_utf8(bytes).ok());
        Self {
            wsl,
            drives: mounts.map(|mounts| {
                String::from_utf8_lossy(mounts)
                    .lines()
                    .filter_map(windows_drive)
                    .collect()
            }),
            automount: settings.and_then(|said| turned_on(said, "automount", "enabled").ok()),
            interop: settings.and_then(|said| turned_on(said, "interop", "enabled").ok()),
            changed,
        }
    }

    /// What to do about a distro that isn't known to be cut off.
    const fn what_to_do(&self) -> &'static str {
        match (self.stands(), self.changed) {
            (Stands::Open, _) => {
                "Cut it off with `sudo hatchling-broker windows-seal on`, then restart the distro as that says. Windows Setup does this for its own distro"
            }
            _ if self.automount.is_none() || self.interop.is_none() => {
                "`sudo hatchling-broker windows-seal on` cuts it off, or says what in /etc/wsl.conf is in the way"
            }
            (_, Some(true)) => {
                "Its settings are right now, and count from its next start: run `wsl --terminate <distro>` in Windows"
            }
            (_, None) => {
                "Its settings are right, and count from its next start: if you changed them since the last one, run `wsl --terminate <distro>` in Windows. `wsl --update` brings a kernel that can say"
            }
            (_, Some(false)) => {
                "Its settings already keep WSL from mounting drives, so something else did: unmount it, and take it out of /etc/fstab if it's there"
            }
        }
    }

    /// How a distro that isn't known to be cut off stands.
    const fn stands(&self) -> Stands {
        match (self.automount, self.interop) {
            (Some(true), Some(_)) | (Some(_), Some(true)) => Stands::Open,
            _ => Stands::Unsure,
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
        // At the same moment may be just after it was read.
        changed |= at >= started;
    }
    Some(changed)
}

/// What WSL takes for a space in its settings.
const SPACES: [char; 2] = [' ', '\t'];

/// Whether `wsl.conf` leaves `key` of `section` on, as WSL reads it: on, as
/// all that's asked for here are, unless it's turned off, and the first that's said counts. Where what's written can't be
/// followed as WSL would, that's neither on nor off.
///
/// # Errors
///
/// The number of the line that can't be followed.
pub(crate) fn turned_on(settings: &str, section: &str, key: &str) -> Result<bool, usize> {
    let mut here = false;
    for (line, at) in settings.lines().zip(1..) {
        // A comment ends with its line, whatever is in it.
        let text = line.trim_start_matches(SPACES);
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        // WSL ends a line at a `\r` of its own, and goes on with the next one
        // after a `\`.
        if line.contains('\r') || line.ends_with('\\') {
            return Err(at);
        }
        if text.starts_with('[') {
            // One that WSL refuses leaves it in no section that can be told.
            here = opens(line).ok_or(at)?.eq_ignore_ascii_case(section);
        } else if let Some(value) = value_of(line, key).filter(|_| here) {
            return plainly(value).map(|(on, _)| on).ok_or(at);
        }
    }
    Ok(true)
}

/// The section `line` opens, if it opens one as WSL takes it.
pub(crate) fn opens(line: &str) -> Option<&str> {
    let header = line.trim_start_matches(SPACES).strip_prefix('[')?;
    let (name, rest) = header.split_once(']')?;
    let named = name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric());
    (named && ends_here(rest)).then_some(name)
}

/// What `line` sets `key` to, if it does.
pub(crate) fn value_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (named, value) = line.split_once('=')?;
    named
        .trim_matches(SPACES)
        .eq_ignore_ascii_case(key)
        .then_some(value)
}

/// `line`, a setting, with it set to `on`, and all else in it as it was.
/// `None` if it isn't set plainly.
pub(crate) fn set_to(line: &str, on: bool) -> Option<String> {
    let (key, value) = line.split_once('=')?;
    let (_, rest) = plainly(value)?;
    let word = value.trim_start_matches(SPACES);
    let space = value.get(..value.len().checked_sub(word.len())?)?;
    Some(format!("{key}={space}{on}{rest}"))
}

/// Whether a setting's `value` is on or off, said plainly: alone, or in
/// quotes. With what's after it: spaces, a comment, the line's end.
fn plainly(value: &str) -> Option<(bool, &str)> {
    let value = value.trim_start_matches(SPACES);
    let (word, rest) = match value.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => value.split_at(
            value
                .find([' ', '\t', '#', '\r', '\n'])
                .unwrap_or(value.len()),
        ),
    };
    let is = |said: [&str; 2]| said.iter().any(|said| word.eq_ignore_ascii_case(said));
    let on = is(["1", "true"]);
    ((on || is(["0", "false"])) && ends_here(rest)).then_some((on, rest))
}

/// Whether `rest`, what's after a setting, is only spaces or a comment.
fn ends_here(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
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
    } else if seal.automount == Some(true) {
        open.push(String::from(
            "your Windows drives are mounted when it next starts",
        ));
    }
    if seal.interop == Some(true) {
        open.push(String::from(
            "it can start Windows programs (WSL interop is on)",
        ));
    }
    let known = !open.is_empty();
    if seal.automount.is_none() || seal.interop.is_none() {
        open.push(String::from("what /etc/wsl.conf sets couldn't be told"));
    } else if seal.interop == Some(false) && seal.changed == Some(true) {
        open.push(String::from(
            "it may still start Windows programs, as /etc/wsl.conf was changed since this distro started",
        ));
    } else if seal.interop == Some(false) && seal.changed.is_none() {
        open.push(String::from(
            "it may still start Windows programs, as this kernel can't say whether /etc/wsl.conf was changed since this distro started",
        ));
    }
    if open.is_empty() {
        return Finding::Fine(String::from(
            "cut off from your Windows drives and Windows programs",
        ));
    }
    Finding::Note {
        what: format!(
            "this WSL distro {} cut off from Windows: {}. Anything that escapes a cell here could reach them",
            if known { "isn't" } else { "may not be" },
            open.join(", and ")
        ),
        fix: String::from(seal.what_to_do()),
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
        let seal = WslSeal::of(
            true,
            Some(mounts.as_bytes()),
            Some(settings.as_bytes()),
            changed,
        );
        told(&seal)
    }

    /// What doctor says of `seal`, as [`said`] gives it.
    fn told(seal: &WslSeal) -> (&'static str, String, String) {
        match wsl_seal_said(seal) {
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
        assert!(fix.starts_with("Cut it off with"), "{fix}");
        // Unmounted by hand, and back at the next start.
        let closed = SEALED.replace("[automount]\nenabled=false", "");
        let (kind, words, _) = said(DRIVERS, &closed, before);
        assert_eq!(kind, "note");
        assert!(words.contains("your Windows drives are mounted when it next starts. "));
        let both = format!("{C}\n{DRIVERS}\n{}\n{C}", C.replace("/mnt/c", "/work"));
        let (_, words, _) = said(&both, "", before);
        assert!(words.contains("drives (/mnt/c, /work), and it can start Windows programs"));
        assert_eq!(
            wsl_seal_said(&WslSeal::of(false, Some(C.as_bytes()), Some(b""), before)),
            Finding::Unchecked(String::from("not WSL"))
        );
    }

    /// What can't be read is never said to be cut off, and a name that isn't
    /// text hides no drive.
    #[test]
    fn what_cant_be_told_is_not_cut_off() {
        let unread = WslSeal::of(true, None, Some(SEALED.as_bytes()), Some(false));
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
        for settings in [Some(named.as_slice()), None] {
            let seal = WslSeal::of(true, Some(b""), settings, Some(false));
            assert_eq!((seal.automount, seal.interop), (None, None));
            assert_eq!(seal.stands(), Stands::Unsure);
        }
        let (kind, words, fix) = said(DRIVERS, "[boot]\ncommand=a \\\nb\n", Some(false));
        assert_eq!(kind, "note");
        assert!(words.contains("may not be cut off from Windows: what /etc/wsl.conf sets"));
        assert!(!words.contains("it can"), "{words}");
        assert!(
            fix.contains("or says what in /etc/wsl.conf is in the way"),
            "{fix}"
        );
        let odd = [
            b"7 1 0:9 / /mnt/\xff rw - tmpfs x rw\n".as_slice(),
            C.as_bytes(),
        ]
        .concat();
        let seal = WslSeal::of(true, Some(&odd), Some(SEALED.as_bytes()), Some(false));
        assert!(matches!(wsl_seal_said(&seal), Finding::Note { .. }));
    }

    /// No settings file is WSL's own defaults; one that can't be read isn't.
    #[test]
    fn no_settings_are_told_from_unread_ones() {
        let file =
            std::env::temp_dir().join(format!("hatchling-wsl-settings-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(settings_at(&file), Some(Vec::new()));
        std::fs::write(&file, SEALED).unwrap();
        assert_eq!(settings_at(&file), Some(SEALED.as_bytes().to_vec()));
        assert_eq!(settings_at(&file.join("wsl.conf")), None);
        std::fs::remove_file(&file).unwrap();
    }

    /// One setting that can't be told is enough not to call the distro cut
    /// off, whichever it is.
    #[test]
    fn either_setting_untold_is_said() {
        for (automount, interop) in [(None, Some(false)), (Some(false), None)] {
            let seal = WslSeal {
                wsl: true,
                drives: Some(BTreeSet::new()),
                automount,
                interop,
                changed: Some(false),
            };
            let (kind, what, fix) = told(&seal);
            assert_eq!(kind, "note");
            assert!(what.contains("what /etc/wsl.conf sets couldn't be told"));
            assert!(
                fix.contains("or says what in /etc/wsl.conf is in the way"),
                "{fix}"
            );
        }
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
            assert!(fix.starts_with("Cut it off with"), "{fix}");
        }
    }

    /// Only a distro whose settings are to be changed is called open: the
    /// installer asks about that one alone.
    #[test]
    fn only_settings_that_leave_it_open_are_called_open() {
        let of = |settings: &str| {
            let seal = WslSeal::of(true, Some(b""), Some(settings.as_bytes()), None);
            seal.stands()
        };
        assert_eq!(of(""), Stands::Open);
        assert_eq!(of("[interop]\nenabled=false"), Stands::Open);
        assert_eq!(of("[automount]\nenabled=false"), Stands::Open);
        assert_eq!(of(SEALED), Stands::Unsure);
        assert_eq!(of("[boot]\ncommand=a \\\nb"), Stands::Unsure);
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
                ("run", true),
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
        let (off, on, untold) = (Ok(false), Ok(true), Err);
        for (settings, said) in [
            (SEALED, off),
            (" [Interop]\t# off\r\n\tEnabled = \"FALSE\" # off\r\n", off),
            ("[interop]\nenabled=0", off),
            ("[interop]\nenabled=false#off", off),
            ("# C:\\\n[interop]\n # a\rb\nenabled=false", off),
            ("", on),
            ("enabled=false", on),
            ("[interop]\n#enabled=false", on),
            ("[interop]\nappendWindowsPath=false", on),
            ("[interop]\nenabled=true\nenabled=false", on),
            ("[interop]\nenabled=\"1\"", on),
            ("[automount]\nenabled=false\n[interop]", on),
            ("[interop]\nenabled=no", untold(2)),
            ("[ interop ]\nenabled=false", untold(1)),
            ("[interop ]\nenabled=false", untold(1)),
            ("[interop] off\nenabled=false", untold(1)),
            ("[interop\nenabled=false", untold(1)),
            ("[]\n[interop]\nenabled=false", untold(1)),
            // WSL takes this first `enabled` for interop's: the name is as long.
            (
                "[network]\nhostname=x\n[interop ]\nenabled=true\n[interop]\nenabled=false",
                untold(3),
            ),
            // It passes over the first, and the second counts.
            ("[interop]\nenabled=\"false\nenabled=false", untold(2)),
            ("[interop]\nenabled=false\"", untold(2)),
            ("[interop]\nenabled=\" false \"", untold(2)),
            ("[interop]\nenabled=false off", untold(2)),
            ("[interop]\nenabled=\u{a0}false", untold(2)),
            ("[interop]\nx=1\r[boot]\nenabled=false", untold(2)),
            ("[boot]\ncommand=a \\\n[interop]\nenabled=false", untold(2)),
        ] {
            assert_eq!(
                turned_on(settings, "interop", "enabled"),
                said,
                "{settings}"
            );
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
