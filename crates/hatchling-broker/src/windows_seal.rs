//! `hatchling-broker windows-seal on | off | status`: cuts a WSL distro off
//! from Windows, as Windows Setup does with its own, or opens it again
//! (#1284).
//!
//! The cells can't see the Windows drives either way. This is the wall behind
//! them, for whatever gets out of one without root: root in the distro can
//! mount a drive again.
//!
//! It's the owner's distro, so it's never done unasked, and only three settings
//! in `/etc/wsl.conf` are touched. What's written is read back as WSL reads
//! it before it's put in place, so a file this can't follow is left alone.

use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::ExitCode;

use crate::doctor::wsl_seal::{self, Stands};
use crate::windows_setup::here;

/// The command, as typed.
pub const WINDOWS_SEAL: &str = "windows-seal";

/// The settings WSL reads as a distro starts.
const SETTINGS: &str = "/etc/wsl.conf";

/// The sections that open a distro to Windows, each by its `enabled`: the
/// drives, and starting Windows programs.
const OPENINGS: [&str; 2] = ["automount", "interop"];

/// What has WSL look for the programs on Windows' own path as each terminal
/// opens, under `interop`. With the drives gone it finds none, and prints a
/// warning for each: some fifty lines, every time.
const WINDOWS_PATH: &str = "appendWindowsPath";

/// What marks that setting as turned off here, so that only then is it turned
/// on again: owners turn it off themselves too.
const OURS: &str = " # by windows-seal";

/// The setting WSL names the distro in.
const WSL_DISTRO_NAME: &str = crate::environment::WSL_DISTRO_NAME.name;

/// Runs `windows-seal` with `args`, the words after it.
#[must_use]
pub fn windows_seal_main(args: &[String]) -> ExitCode {
    let word = args.first().map(String::as_str);
    match answer(word, Path::new(SETTINGS), &Machine::this()) {
        Ok((code, said)) => {
            let _ = writeln!(std::io::stdout().lock(), "{said}");
            ExitCode::from(code)
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{WINDOWS_SEAL}: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Does what `word` asks of the distro whose settings are at `path`: the code
/// to end with and what to say, or why it wasn't done.
fn answer(word: Option<&str>, path: &Path, machine: &Machine) -> Result<(u8, String), String> {
    if word == Some("status") {
        let (stands, said) = wsl_seal::status();
        return Ok((code(stands), said));
    }
    set(path, word == Some("on"), machine)
        .map(|said| (0, here(&said)))
        .map_err(|why| here(&why))
}

/// What `status` ends with. The installer asks about an open one, and only
/// that.
const fn code(stands: Stands) -> u8 {
    match stands {
        Stands::Sealed => 0,
        Stands::Open => 1,
        Stands::Unsure => 2,
    }
}

/// Where the command runs.
#[derive(Debug)]
struct Machine {
    /// Whether this is WSL.
    wsl: bool,
    /// Whether it runs as root.
    root: bool,
    /// Whether Windows Setup made this install, in a distro of its own.
    by_windows_setup: bool,
    /// The distro's name, where the shell says it: `sudo` doesn't pass it on.
    distro: Option<String>,
}

impl Machine {
    fn this() -> Self {
        Self {
            wsl: crate::doctor::under_wsl(),
            root: hatchling_sys::euid() == 0,
            by_windows_setup: crate::windows_setup::installed(),
            distro: std::env::var(WSL_DISTRO_NAME).ok(),
        }
    }
}

/// Seals the distro whose settings are at `path`, or opens it: what to say.
fn set(path: &Path, sealed: bool, machine: &Machine) -> Result<String, String> {
    if !machine.wsl {
        return Err(String::from(
            "this isn't WSL, so there's no Windows to cut it off from",
        ));
    }
    if machine.by_windows_setup && !sealed {
        return Err(String::from(
            "Windows Setup keeps its own distro cut off from Windows, and won't update one that isn't. To work with Windows files, use another distro",
        ));
    }
    if !machine.root {
        return Err(format!(
            "it changes {SETTINGS}, so run it as root: sudo hatchling-broker {WINDOWS_SEAL} {}",
            if sealed { "on" } else { "off" }
        ));
    }
    let before = read(path)?;
    let after = changed(&before, sealed).map_err(|line| {
        format!(
            "WSL may not read line {line} of {SETTINGS} as it looks, so nothing was changed. Put that line right, or take it out, and run this again"
        )
    })?;
    let restart = restart(machine.distro.as_deref());
    if after == before {
        return Ok(format!(
            "Nothing to change: {SETTINGS} already leaves this distro so. If it was changed since this distro last started, it still waits for the next start.\n{restart}"
        ));
    }
    write(path, &after)?;
    Ok(if sealed {
        let undo = if machine.by_windows_setup {
            String::new()
        } else {
            format!(
                "\nTo open it to Windows, drives and programs both: sudo hatchling-broker {WINDOWS_SEAL} off"
            )
        };
        format!(
            "This distro is set to be cut off from Windows: your Windows drives won't be mounted in it, and it won't start Windows programs. That's for everything in it, not only Hatchling. Root in it could still mount a drive again.\n{restart}{undo}"
        )
    } else {
        format!(
            "This distro is set to be open to Windows: your Windows drives are mounted in it, and it can start Windows programs.\n{restart}\nTo cut it off: sudo hatchling-broker {WINDOWS_SEAL} on"
        )
    })
}

/// How to restart the distro, which is when WSL reads its settings, and what
/// that stops. With its name where it's known, and is safe to paste.
fn restart(distro: Option<&str>) -> String {
    let plain = |name: &&str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    let command = distro.filter(plain).map_or_else(
        || {
            String::from(
                "`wsl --terminate NAME`, with this distro's name for NAME (`wsl -l -v` lists them)",
            )
        },
        |name| format!("`wsl --terminate {name}`"),
    );
    format!(
        "It counts from the distro's next start. Restarting it stops everything running in it, so save your work first. Then, in PowerShell, run {command}, and open the distro again: Hatchling starts with it. If your vault opens with a security key or an authenticator app, it waits for you then: sudo hatchling-broker unlock. If you have Windows keep Hatchling running, open its shortcut in your Startup folder again, or it stops with your last terminal."
    )
}

/// The settings at `path`, or none if there's no file. A link isn't followed:
/// something else keeps that file, and would put it back.
fn read(path: &Path) -> Result<String, String> {
    let unread = |why: &dyn std::fmt::Display| format!("{SETTINGS} couldn't be read: {why}");
    match std::fs::symlink_metadata(path) {
        Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(why) => return Err(unread(&why)),
        Ok(found) if !found.is_file() => {
            return Err(if found.is_symlink() {
                format!("{SETTINGS} is a link, so change the file it leads to")
            } else {
                unread(&"it isn't a file")
            });
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|why| unread(&why))?;
    String::from_utf8(bytes).map_err(|_| unread(&"it has bytes that aren't text"))
}

/// Puts `settings` at `path` in one step, with the owner and mode of the file
/// there. Half a file would take the rest of the distro's settings with it.
fn write(path: &Path, settings: &str) -> Result<(), String> {
    let failed = |why: &dyn std::fmt::Display| {
        format!("{SETTINGS} couldn't be written, and is as it was: {why}")
    };
    let new = path.with_extension("conf.hatchling-new");
    let found = std::fs::metadata(path).ok();
    let owner = found.as_ref().map(|found| (found.uid(), found.gid()));
    let mode = found.map_or(0o644, |found| found.mode() & 0o777);
    hatchling_sys::replace_file(&new, settings.as_bytes(), owner)
        .map_err(|why| failed(&why))
        .and_then(|()| {
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(mode))
                .and_then(|()| std::fs::rename(&new, path))
                .map_err(|why| failed(&why))
        })
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&new);
        })
}

/// `settings` with the distro cut off, or open. The number of the line in the
/// way when they can't be followed.
fn changed(settings: &str, sealed: bool) -> Result<String, usize> {
    let after = OPENINGS
        .iter()
        .try_fold(settings.to_owned(), |now, section| {
            with(&now, section, "enabled", !sealed)
        })?;
    // Only what's printed hangs on the path, so it's never in the way.
    Ok(quiet(&after, sealed).unwrap_or(after))
}

/// `settings` with [`WINDOWS_PATH`] turned off and marked as [`OURS`], or on
/// again where it's so marked. `None` when there's nothing to do, or it can't
/// be followed.
fn quiet(settings: &str, sealed: bool) -> Option<String> {
    let [_, section] = OPENINGS;
    if wsl_seal::turned_on(settings, section, WINDOWS_PATH).ok()? != sealed {
        return None;
    }
    let mut lines = if sealed {
        split(&with(settings, section, WINDOWS_PATH, false).ok()?)
    } else {
        split(settings)
    };
    let (_, said) = find(&lines, section, WINDOWS_PATH);
    let line = lines.get_mut(said?)?;
    let bare = line.trim_end_matches(['\r', '\n']);
    let end = line.get(bare.len()..)?;
    *line = if sealed {
        format!("{bare}{OURS}{end}")
    } else {
        let opened = wsl_seal::set_to(bare.strip_suffix(OURS)?, true)?;
        format!("{opened}{end}")
    };
    let after = lines.concat();
    (wsl_seal::turned_on(&after, section, WINDOWS_PATH) == Ok(!sealed)).then_some(after)
}

/// `settings` with `key` under `section` set to `on`, and all else as it was.
/// The number of the line in the way when it can't be followed, or WSL
/// wouldn't read the result so.
fn with(settings: &str, section: &str, key: &str, on: bool) -> Result<String, usize> {
    if wsl_seal::turned_on(settings, section, key)? == on {
        return Ok(settings.to_owned());
    }
    let wanted = format!("{key}={on}");
    let mut lines = split(settings);
    let (header, said) = find(&lines, section, key);
    let place = said
        .or(header)
        .map_or(lines.len(), |at| at.saturating_add(1));
    if let Some(line) = said.and_then(|at| lines.get_mut(at)) {
        *line = wsl_seal::set_to(line, on).ok_or(place)?;
    } else if let Some(at) = header {
        if let Some(line) = lines.get_mut(at).filter(|line| !line.ends_with('\n')) {
            line.push('\n');
        }
        lines.insert(at.saturating_add(1), format!("{wanted}\n"));
    } else {
        let gap = match settings {
            "" => "",
            ended if ended.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        lines.push(format!("{gap}[{section}]\n{wanted}\n"));
    }
    let after = lines.concat();
    if wsl_seal::turned_on(&after, section, key)? == on {
        Ok(after)
    } else {
        Err(place)
    }
}

/// The lines of `settings`, each with its end.
fn split(settings: &str) -> Vec<String> {
    settings.split_inclusive('\n').map(str::to_owned).collect()
}

/// Where `lines` first open `section`, and where it first sets `key`.
fn find(lines: &[String], section: &str, key: &str) -> (Option<usize>, Option<usize>) {
    let (mut here, mut header) = (false, None);
    for (at, line) in lines.iter().enumerate() {
        if let Some(named) = wsl_seal::opens(line) {
            here = named.eq_ignore_ascii_case(section);
            if here && header.is_none() {
                header = Some(at);
            }
        } else if here && wsl_seal::value_of(line, key).is_some() {
            return (header, Some(at));
        }
    }
    (header, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A distro's own settings, as an owner leaves them.
    const OWN: &str = "# mine\n[boot]\nsystemd=true\n\n[user]\ndefault=ren\n";

    fn sealed(settings: &str) -> Result<String, usize> {
        changed(settings, true)
    }

    const fn machine() -> Machine {
        Machine {
            wsl: true,
            root: true,
            by_windows_setup: false,
            distro: None,
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-seal-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("wsl.conf")
    }

    /// Each word does its own thing, and the code says how it went.
    #[test]
    fn each_word_is_answered() {
        let path = scratch("words");
        std::fs::write(&path, OWN).unwrap();
        let (ended, said) = answer(Some("on"), &path, &machine()).unwrap();
        assert_eq!(ended, 0);
        assert!(
            said.starts_with("This distro is set to be cut off"),
            "{said}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            sealed(OWN).unwrap()
        );
        let (ended, said) = answer(Some("off"), &path, &machine()).unwrap();
        assert_eq!(ended, 0);
        assert!(said.starts_with("This distro is set to be open"), "{said}");

        let (stands, says) = wsl_seal::status();
        assert_eq!(
            answer(Some("status"), &path, &machine()),
            Ok((code(stands), says))
        );
        assert_eq!(
            [Stands::Sealed, Stands::Open, Stands::Unsure].map(code),
            [0, 1, 2]
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Without root nothing is changed, and the command ends as a failure.
    #[test]
    fn it_fails_without_root() {
        let root = std::fs::metadata("/proc/self").unwrap().uid() == 0;
        assert_eq!(Machine::this().root, root);
        if root {
            return; // It would change this machine's own settings.
        }
        let ended = windows_seal_main(&[String::from("on")]);
        assert_eq!(format!("{ended:?}"), format!("{:?}", ExitCode::FAILURE));
    }

    /// Settings that can't be looked at aren't taken as none: they'd be
    /// written over.
    #[test]
    fn settings_that_cant_be_looked_at_are_said() {
        let file = scratch("unlooked");
        assert_eq!(read(&file), Ok(String::new()));
        std::fs::write(&file, OWN).unwrap();
        let why = read(&file.join("wsl.conf")).unwrap_err();
        assert!(why.contains("couldn't be read"), "{why}");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// Only those settings change: what else the file says stays, in its
    /// place and as it was written.
    #[test]
    fn a_seal_changes_its_settings_and_keeps_the_rest() {
        let end = "\n[automount]\nenabled=false\n\n[interop]\nappendWindowsPath=false # by windows-seal\nenabled=false\n";
        assert_eq!(sealed(OWN).unwrap(), format!("{OWN}{end}"));
        assert_eq!(sealed("").unwrap(), end.trim_start());
        assert_eq!(
            sealed("[user]\ndefault=ren").unwrap(),
            format!("[user]\ndefault=ren\n{end}")
        );
        assert_eq!(
            sealed("[automount]\nroot = /win/\r\n[Interop]\r\nEnabled = true # for now\r\nappendWindowsPath=false\r\n[user]\ndefault=ren\n").unwrap(),
            "[automount]\nenabled=false\nroot = /win/\r\n[Interop]\r\nEnabled = false # for now\r\nappendWindowsPath=false\r\n[user]\ndefault=ren\n"
        );
        assert_eq!(
            sealed("[interop]").unwrap(),
            "[interop]\nappendWindowsPath=false # by windows-seal\nenabled=false\n\n[automount]\nenabled=false\n"
        );
        // Again changes nothing.
        let once = sealed(OWN).unwrap();
        assert_eq!(sealed(&once).unwrap(), once);
    }

    /// Opening it turns on what's off, and a file that can't be followed is
    /// left, whichever way it's asked for.
    #[test]
    fn it_opens_again_and_leaves_what_it_cant_follow() {
        let opened = |settings: &str| changed(settings, false);
        assert_eq!(
            opened(&sealed(OWN).unwrap()).unwrap(),
            format!(
                "{OWN}\n[automount]\nenabled=true\n\n[interop]\nappendWindowsPath=true\nenabled=true\n"
            )
        );
        assert_eq!(opened(OWN).unwrap(), OWN, "open as it is");
        // A comment is followed, whatever it ends in.
        let off = "# drive is C:\\\n[automount]\nenabled=false\n[interop]\nappendWindowsPath=false\nenabled=false\n";
        assert_eq!(sealed(off).unwrap(), off);
        // The owner's own setting for the path is theirs.
        assert_eq!(
            opened(off).unwrap(),
            off.replace("enabled=false", "enabled=true")
        );
        let noted = "[automount]\r\nenabled=0\r\n[interop]\r\nappendWindowsPath = 1 # mine\r\n";
        let quieted = sealed(noted).unwrap();
        assert!(quieted.contains("appendWindowsPath = false # mine # by windows-seal\r\n"));
        assert!(
            opened(&quieted)
                .unwrap()
                .contains("appendWindowsPath = true # mine\r\n")
        );
        // What's in the way of the path alone doesn't keep it open.
        let after = "[automount]\nenabled=1\n[interop]\nenabled=1\n[boot]\ncommand=a \\\nb\n";
        assert_eq!(sealed(after).unwrap(), after.replace('1', "false"));

        for (odd, line) in [
            ("[boot]\ncommand=a \\\nb\n", 2),
            ("[boot]\rsystemd=true\n", 1),
            ("[network]\nhostname=x\n[interop ]\nenabled=true\n", 3),
            ("[automount]\nenabled=\"false\nenabled=false\n", 2),
        ] {
            for settings in [odd.to_owned(), format!("{odd}{off}")] {
                assert_eq!(sealed(&settings), Err(line), "{settings}");
                assert_eq!(opened(&settings), Err(line), "{settings}");
            }
        }
    }

    /// The file is replaced whole, with its mode, and the owner is told what
    /// it means and how to go back.
    #[test]
    fn the_file_is_put_in_place_and_the_owner_told() {
        let path = scratch("put");
        std::fs::write(&path, OWN).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let said = set(&path, true, &machine()).unwrap();
        for part in [
            "your Windows drives won't be mounted",
            "not only Hatchling",
            "Root in it could still mount a drive again",
            "stops everything running in it",
            "`wsl --terminate NAME`",
            "`wsl -l -v` lists them",
            "sudo hatchling-broker unlock",
            "Startup folder",
            "windows-seal off",
        ] {
            assert!(said.contains(part), "{said}");
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            sealed(OWN).unwrap()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o640);
        let left = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "nothing left beside it");
        let named = Machine {
            distro: Some(String::from("Ubuntu")),
            ..machine()
        };
        let again = set(&path, true, &named).unwrap();
        assert!(again.contains("Nothing to change"), "{again}");
        assert!(again.contains("run `wsl --terminate Ubuntu`,"), "{again}");
        for odd in ["", "my distro", "a;b"] {
            assert!(restart(Some(odd)).contains("--terminate NAME"), "{odd}");
        }
        let said = set(&path, false, &machine()).unwrap();
        assert!(said.contains("set to be open to Windows"), "{said}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A file made anew can be read by all, as WSL's own is.
    #[test]
    fn with_no_file_one_is_made() {
        let path = scratch("new");
        set(&path, true, &machine()).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o644);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Where it can't or mustn't be done, nothing is changed and it's said.
    #[test]
    fn where_it_cant_be_done_nothing_changes() {
        let path = scratch("refused");
        std::fs::write(&path, OWN).unwrap();
        let refused = |sealed, machine: Machine| set(&path, sealed, &machine).unwrap_err();
        let not_wsl = Machine {
            wsl: false,
            ..machine()
        };
        assert!(refused(true, not_wsl).contains("isn't WSL"));
        let user = || Machine {
            root: false,
            ..machine()
        };
        assert!(refused(true, user()).ends_with("windows-seal on"));
        assert!(refused(false, user()).ends_with("windows-seal off"));
        let setup = || Machine {
            by_windows_setup: true,
            ..machine()
        };
        assert!(refused(false, setup()).contains("use another distro"));
        let user_of_setup = Machine {
            root: false,
            ..setup()
        };
        assert!(refused(false, user_of_setup).contains("use another distro"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OWN);
        let said = set(&path, true, &setup()).unwrap();
        assert!(!said.contains("windows-seal off"), "{said}");

        std::fs::write(&path, b"[user]\ndefault=ren\xe9\n").unwrap();
        assert!(refused(true, machine()).contains("aren't text"));
        std::fs::write(&path, "[boot]\ncommand=a \\\nb\n").unwrap();
        assert!(refused(true, machine()).contains("line 2 of /etc/wsl.conf"));
        let link = path.with_file_name("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let said = set(&link, true, &machine()).unwrap_err();
        assert!(said.contains("is a link"), "{said}");
        let said = set(path.parent().unwrap(), true, &machine()).unwrap_err();
        assert!(said.contains("it isn't a file"), "{said}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
