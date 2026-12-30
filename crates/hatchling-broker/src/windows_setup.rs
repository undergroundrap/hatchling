//! Whether the Windows setup made this install, and how to say things on one.
//!
//! The setup's account has no `sudo`, by design, and a person there opens
//! Hatchling from the Start menu, so what the broker says for a Linux shell
//! would send them nowhere. The marker is the setup's, written as root, and
//! only changes these words.

use std::path::Path;
use std::sync::OnceLock;

/// What the Windows setup leaves: the version it installed.
const MARKER: &str = "/etc/hatchling/windows-setup-version";

/// Where Windows says whether it keeps Hatchling running (WO-054).
///
/// It holds `on` or `off`, from whether the Startup shortcut is there. Setup
/// writes it, and so does each Open Hatchling, as root: nothing in the distro
/// but root can change it.
pub const KEEP_RUNNING: &str = "/etc/hatchling/windows-keep-running";

/// The setting WSL names the distro in.
const WSL_DISTRO_NAME: &str = crate::environment::WSL_DISTRO_NAME.name;

/// The distro Setup makes, unless the owner names another.
const DISTRO: &str = "hatchling-wsl";

/// What's said on a Linux shell, and what's said for it on Windows: the most
/// particular first, as each replaces what the next would match. Last comes any
/// other command, which needs the distro's name ([`said`]).
const SAID: [(&str, &str); 5] = [
    (
        "`sudo hatchling-broker unlock`",
        "Unlock (type it in the Start menu)",
    ),
    (
        "sudo hatchling-broker unlock",
        "Unlock (type it in the Start menu)",
    ),
    (
        "sudo hatchling-broker voice on",
        "Turn on voice (type it in the Start menu)",
    ),
    (
        "The app's address, as yourself: hatchling-host url",
        "Open Hatchling from the Start menu.",
    ),
    (
        "As yourself: hatchling-host url",
        "Open Hatchling from the Start menu.",
    ),
];

static INSTALLED: OnceLock<bool> = OnceLock::new();

/// Whether the Windows setup made this install. Read once: a broker asks
/// before it gives up what it needs to read it.
pub fn installed() -> bool {
    *INSTALLED.get_or_init(|| Path::new(MARKER).exists())
}

/// Whether Windows keeps Hatchling running, as the file at `path` says.
///
/// `path` is [`KEEP_RUNNING`]. `None` when Windows hasn't said, as off
/// Windows, or after a setup older than this. Read each time: the owner can
/// change it.
#[must_use]
pub fn keep_running(path: &Path) -> Option<bool> {
    match std::fs::read_to_string(path).ok()?.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// The distro's name, where WSL says it: to a command run in it, but not to a
/// service, nor through `sudo`.
#[must_use]
pub fn distro() -> Option<String> {
    std::env::var(WSL_DISTRO_NAME).ok()
}

/// Whether a distro's `name` can be pasted into a command as it is.
#[must_use]
pub fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// `text`, as it's said on this install.
#[must_use]
pub fn here(text: &str) -> String {
    if installed() {
        said(text, distro().as_deref())
    } else {
        text.to_owned()
    }
}

/// `text`, as it's said on Windows, for the distro of that name: Setup's own
/// where the name isn't known, or can't be pasted.
fn said(text: &str, distro: Option<&str>) -> String {
    let distro = distro.filter(|name| is_plain(name)).unwrap_or(DISTRO);
    let clicks = SAID.iter().fold(text.to_owned(), |text, (linux, windows)| {
        text.replace(linux, windows)
    });
    clicks.replace(
        "sudo hatchling-broker ",
        &format!("wsl -d {distro} -u root -- hatchling-broker "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `on` and `off`, as Windows writes them, and nothing else.
    #[test]
    fn keep_running_is_read_as_windows_writes_it() {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-test-keep-running-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("windows-keep-running");
        let mut read = Vec::new();
        for said in ["on\r\n", "off\n", "on", "yes\n", ""] {
            std::fs::write(&file, said).unwrap();
            read.push(keep_running(&file));
        }
        let missing = keep_running(&dir.join("none"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read, [Some(true), Some(false), Some(true), None, None]);
        assert_eq!(missing, None);
    }

    /// A command names the distro it was run in, and Setup's own where that
    /// isn't known or can't be pasted as it is.
    #[test]
    fn a_command_names_the_distro_hatchling_is_in() {
        let asked = "See: sudo hatchling-broker doctor";
        assert_eq!(
            said(asked, Some("My_box-2.0")),
            "See: wsl -d My_box-2.0 -u root -- hatchling-broker doctor"
        );
        for unknown in [None, Some(""), Some("my distro"), Some("a;b")] {
            assert_eq!(
                said(asked, unknown),
                "See: wsl -d hatchling-wsl -u root -- hatchling-broker doctor",
                "{unknown:?}"
            );
        }
    }

    /// The name is the one WSL gives the program: this test runs itself again
    /// in a distro of that name, and in none.
    #[test]
    fn the_distro_is_the_one_wsl_names() {
        const AGAIN: &str = "HATCHLING_TEST_DISTRO_NAMED";
        if let Ok(named) = std::env::var(AGAIN) {
            assert_eq!(distro().unwrap_or_default(), named);
            return;
        }
        for named in ["My_box-2.0", ""] {
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            again
                .args([
                    "--exact",
                    "windows_setup::tests::the_distro_is_the_one_wsl_names",
                ])
                .env(AGAIN, named)
                .env_remove(WSL_DISTRO_NAME);
            if !named.is_empty() {
                again.env(WSL_DISTRO_NAME, named);
            }
            let out = again.output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{said}");
            assert!(said.contains("1 passed"), "{said}");
        }
    }

    #[test]
    fn linux_is_left_as_it_is() {
        let text = "Run `sudo hatchling-broker unlock`, as yourself: hatchling-host url";
        if !installed() {
            assert_eq!(here(text), text);
        }
    }

    #[test]
    fn windows_is_told_where_to_click_or_what_to_type() {
        assert_eq!(
            said("the same: sudo hatchling-broker unlock", None),
            "the same: Unlock (type it in the Start menu)"
        );
        assert_eq!(
            said("Run `sudo hatchling-broker unlock`, and touch it", None),
            "Run Unlock (type it in the Start menu), and touch it"
        );
        assert_eq!(
            said(
                "Starting. The app's address, as yourself: hatchling-host url",
                None
            ),
            "Starting. Open Hatchling from the Start menu."
        );
        assert_eq!(
            said(
                "It needs its new address. As yourself: hatchling-host url",
                None
            ),
            "It needs its new address. Open Hatchling from the Start menu."
        );
        assert_eq!(
            said("To fetch them: sudo hatchling-broker voice on", None),
            "To fetch them: Turn on voice (type it in the Start menu)"
        );
        assert_eq!(
            said("See: sudo hatchling-broker doctor", None),
            "See: wsl -d hatchling-wsl -u root -- hatchling-broker doctor"
        );
    }

    #[test]
    fn a_linux_install_has_no_marker() {
        assert_eq!(installed(), Path::new(MARKER).exists());
    }
}
