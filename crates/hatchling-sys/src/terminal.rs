//! Typing that isn't shown: a terminal read a key at a time while a
//! secret, such as a security key's PIN, is typed at it, for a reader that
//! shows a mark in its place.

use std::os::fd::BorrowedFd;

use rustix::termios::{
    LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr,
};

/// A terminal read a key at a time, nothing echoed, and put back as it
/// was when this drops.
///
/// Each key reaches the reader as it's pressed, a pasted key all at once:
/// no line editing, and Ctrl-C and Ctrl-Z as keys, not signals. So the
/// reader shows what it chooses for each (a mark for a character of a
/// secret), handles Backspace, Ctrl-U and Ctrl-C itself, and no key can
/// end the process with the terminal still held. A signal sent by another
/// program can: `stty sane` puts the terminal right after one. Keys pressed
/// and not read by then are dropped as it's put back: they may be the rest
/// of a secret, and would be the next reader's, or shown. On anything
/// that isn't a terminal nothing changes.
#[must_use = "the terminal comes back as soon as this is dropped"]
pub struct KeyByKey<'fd> {
    fd: BorrowedFd<'fd>,
    saved: Option<Termios>,
}

impl<'fd> KeyByKey<'fd> {
    /// Reads `fd` a key at a time, when it's a terminal.
    pub fn on(fd: BorrowedFd<'fd>) -> Self {
        let saved = tcgetattr(fd).ok().and_then(|saved| {
            let mut keys = saved.clone();
            keys.local_modes.remove(
                LocalModes::ECHO
                    | LocalModes::ECHONL
                    | LocalModes::ICANON
                    | LocalModes::ISIG
                    | LocalModes::IEXTEN,
            );
            keys.special_codes[SpecialCodeIndex::VMIN] = 1;
            keys.special_codes[SpecialCodeIndex::VTIME] = 0;
            tcsetattr(fd, OptionalActions::Now, &keys)
                .ok()
                .map(|()| saved)
        });
        Self { fd, saved }
    }

    /// This process's standard input, a key at a time, when it's a
    /// terminal.
    pub fn on_stdin() -> KeyByKey<'static> {
        KeyByKey::on(rustix::stdio::stdin())
    }

    /// Whether the terminal is read a key at a time: `fd` is a terminal.
    #[must_use]
    pub const fn held(&self) -> bool {
        self.saved.is_some()
    }
}

impl Drop for KeyByKey<'_> {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            let _ = tcsetattr(self.fd, OptionalActions::Flush, saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    use super::*;

    fn modes(file: &std::fs::File) -> LocalModes {
        tcgetattr(file).unwrap().local_modes
    }

    #[test]
    fn stdin_is_held_exactly_when_it_is_a_terminal() {
        // A test's stdin may or may not be a terminal; either way, it's
        // held exactly when it is one.
        let is_terminal = tcgetattr(rustix::stdio::stdin()).is_ok();
        assert_eq!(KeyByKey::on_stdin().held(), is_terminal);
    }

    #[test]
    fn keys_are_read_one_at_a_time_while_held_and_as_it_was_after() {
        let main = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&main).unwrap();
        unlockpt(&main).unwrap();
        let name = ptsname(&main, Vec::new()).unwrap();
        let terminal = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(name.to_str().unwrap())
            .unwrap();
        let before = tcgetattr(&terminal).unwrap();
        assert!(
            before
                .local_modes
                .contains(LocalModes::ICANON | LocalModes::ISIG)
        );
        {
            let keys = KeyByKey::on(terminal.as_fd());
            assert!(keys.held());
            let held = tcgetattr(&terminal).unwrap();
            for mode in [
                LocalModes::ECHO,
                LocalModes::ECHONL,
                LocalModes::ICANON,
                LocalModes::ISIG,
                LocalModes::IEXTEN,
            ] {
                assert!(!held.local_modes.contains(mode), "{mode:?} is off");
            }
            assert_eq!(held.special_codes[SpecialCodeIndex::VMIN], 1);
            assert_eq!(held.special_codes[SpecialCodeIndex::VTIME], 0);
        }
        assert_eq!(modes(&terminal), before.local_modes, "put back as it was");
        assert_eq!(
            tcgetattr(&terminal).unwrap().special_codes[SpecialCodeIndex::VMIN],
            before.special_codes[SpecialCodeIndex::VMIN]
        );
        // What's typed and not read while it's held is gone after.
        let waiting = || rustix::io::ioctl_fionread(&terminal).unwrap();
        {
            let _keys = KeyByKey::on(terminal.as_fd());
            rustix::io::write(&main, b"left").unwrap();
            let began = std::time::Instant::now();
            while waiting() < 4 && began.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(waiting(), 4, "it arrived");
        }
        let _keys = KeyByKey::on(terminal.as_fd());
        assert_eq!(waiting(), 0, "and is dropped with the hold");
        let null = std::fs::File::open("/dev/null").unwrap();
        assert!(!KeyByKey::on(null.as_fd()).held());
    }
}
