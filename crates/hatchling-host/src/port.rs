//! Whose program serves the app's port on this machine.
//!
//! The address `url` prints holds the key to the agent, and a browser hands it
//! to whatever answers on that port. Any account on the machine may listen
//! there while the host doesn't. So the address is printed only when the
//! program listening is of the account the token is for, or of root, which can
//! read the token anyway, as the kernel's list of listeners says.

use std::net::Ipv4Addr;

use crate::Error;

/// The kernel's list of this network namespace's TCP sockets.
const SOCKETS: &str = "/proc/net/tcp";

/// The state it gives a socket that listens.
const LISTENS: &str = "0A";

/// Root's account.
const ROOT: u32 = 0;

/// The kernel's list of TCP sockets now.
///
/// # Errors
///
/// [`Error::Io`] when it can't be read.
pub fn sockets() -> Result<String, Error> {
    Ok(std::fs::read_to_string(SOCKETS)?)
}

/// Whether what listens on `port` of 127.0.0.1, as `sockets` lists it, is of
/// the account `owner`, or of root.
///
/// # Errors
///
/// [`Error::NotServed`] when nothing listens there, and
/// [`Error::AnotherAccounts`] when a program of another account does.
pub fn served_by(sockets: &str, port: u16, owner: u32) -> Result<(), Error> {
    // One that listens on every address takes what's sent to this one too, when
    // nothing listens on this one alone.
    let on = |address: Ipv4Addr| {
        // The kernel writes the address as this machine holds the number.
        let here = format!("{:08X}:{port:04X}", u32::from_ne_bytes(address.octets()));
        listening(sockets, &here)
    };
    let mut accounts = on(Ipv4Addr::LOCALHOST);
    if accounts.is_empty() {
        accounts = on(Ipv4Addr::UNSPECIFIED);
    }
    if accounts.is_empty() {
        return Err(Error::NotServed { port });
    }
    let trusted = |account: &Option<u32>| account.is_some_and(|uid| uid == owner || uid == ROOT);
    if accounts.iter().all(trusted) {
        Ok(())
    } else {
        Err(Error::AnotherAccounts { port })
    }
}

/// The account of each socket that listens on `here`: none for one whose
/// account doesn't read.
fn listening(sockets: &str, here: &str) -> Vec<Option<u32>> {
    let lines = sockets.lines().map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        // Its number, then: the address, the other end's, the state, the
        // queues, the timer, the retransmits, the account.
        (fields.next(), fields.nth(1), fields.nth(3))
    });
    lines
        .filter(|(address, state, _)| *address == Some(here) && *state == Some(LISTENS))
        .map(|(_, _, account)| account?.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's list, with a socket at each of `sockets`: its address and
    /// port, its state and its account.
    fn list(sockets: &[(&str, &str, &str)]) -> String {
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let line = |(at, (here, state, account)): (usize, &(&str, &str, &str))| {
            format!(
                "   {at}: {here} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000  {account}        0 20481 1 0000000000000000 100 0 0 10 0\n"
            )
        };
        head.to_owned() + &sockets.iter().enumerate().map(line).collect::<String>()
    }

    /// As the kernel writes 127.0.0.1 and port 7340 on this machine.
    fn here() -> String {
        format!("{:08X}:1CAC", u32::from_ne_bytes([127, 0, 0, 1]))
    }

    #[test]
    fn the_port_is_the_owners_only_when_their_own_program_listens() {
        let here = here();
        let owners = list(&[(&here, "0A", "1000")]);
        assert!(served_by(&owners, 7340, 1000).is_ok());
        assert!(matches!(
            served_by(&owners, 7340, 1001),
            Err(Error::AnotherAccounts { port: 7340 })
        ));
        assert!(matches!(
            served_by(&owners, 7341, 1000),
            Err(Error::NotServed { port: 7341 })
        ));
        // Two that share it: one of another account is enough.
        let shared = list(&[(&here, "0A", "1000"), (&here, "0A", "1001")]);
        assert!(matches!(
            served_by(&shared, 7340, 1000),
            Err(Error::AnotherAccounts { .. })
        ));
        // Root's serves it too, and an account like it in part doesn't.
        assert!(served_by(&list(&[(&here, "0A", "0")]), 7340, 1000).is_ok());
        assert!(served_by(&owners, 7340, 0).is_err());
        // An account that doesn't read is nobody's.
        let unread = list(&[(&here, "0A", "x")]);
        assert!(matches!(
            served_by(&unread, 7340, 1000),
            Err(Error::AnotherAccounts { .. })
        ));
    }

    #[test]
    fn a_connection_or_another_address_isnt_one_that_serves_it() {
        let here = here();
        let connected = list(&[(&here, "01", "1000"), ("0A00000A:1CAC", "0A", "1000")]);
        for sockets in ["", connected.as_str()] {
            assert!(matches!(
                served_by(sockets, 7340, 1000),
                Err(Error::NotServed { .. })
            ));
        }
    }

    #[test]
    fn one_on_every_address_serves_it_when_none_is_on_this_one() {
        let every = list(&[("00000000:1CAC", "0A", "1001")]);
        assert!(served_by(&every, 7340, 1001).is_ok());
        assert!(matches!(
            served_by(&every, 7340, 1000),
            Err(Error::AnotherAccounts { .. })
        ));
        let here = here();
        let both = list(&[("00000000:1CAC", "0A", "1001"), (&here, "0A", "1000")]);
        assert!(served_by(&both, 7340, 1000).is_ok());
    }
}
