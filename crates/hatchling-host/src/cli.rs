//! The host's command line.
//!
//! Thin by design, as the other commands are: settings, the token, the
//! listener, then serve. Output goes through `io::Write`; the outcome is
//! a returned [`ExitCode`].

use std::io::{IsTerminal as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::process::ExitCode;

use hatchling_core::cli::{EX_USAGE, help_requested, render_help};

use crate::{Error, Settings, address, bind, machine_address, read_token, serve};

/// Runs the host's command line: `args` after the program's name.
#[must_use]
pub fn main(program: &str, args: &[String]) -> ExitCode {
    if help_requested(args) {
        let _ = write!(std::io::stdout().lock(), "{}", help(program));
        return ExitCode::SUCCESS;
    }
    match args {
        [] => {}
        [url] if url == "url" => return print_url(program, Page::App),
        [url, machine] if url == "url" && machine == "machine" => {
            return print_url(program, Page::Machine);
        }
        _ => {
            let _ = write!(std::io::stderr().lock(), "{}", help(program));
            return ExitCode::from(EX_USAGE);
        }
    }
    match start() {
        Ok(never) => match never {},
        Err(error) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program}: failed to start: {error}"
            );
            ExitCode::FAILURE
        }
    }
}

/// The host's help, from its settings' declarations.
#[must_use]
pub fn help(program: &str) -> String {
    render_help(
        program,
        "[url [machine]] | --help | -h",
        "Serves Hatchling's UI on 127.0.0.1 and carries its channel to the broker's\nUI socket, message for message. To a terminal it prints the address to open:\nthe token in its fragment is what the broker asks of every UI connection, and\na browser never sends a fragment to a server. To a file, a pipe or a\nservice's log it says only which port it serves on. With the operator socket,\nit serves the Machine view too, at an address of its own. The host decides\nnothing; the broker does.\n\nurl prints the address to open now. The broker makes a new token each time\nit starts, so after a restart an open app goes offline: open this address\ninstead. With no settings, it reads the installed broker's socket.\nThe address holds a key to the agent, so it's printed only when the program\nserving the port is of the account that key is for, or root's.\n\nurl machine prints the Machine view's address in the same way.",
        crate::environment::ENVIRONMENT,
    )
}

/// A page the host serves, each at an address with a token of its own.
#[derive(Debug, Clone, Copy)]
enum Page {
    /// The app.
    App,
    /// The Machine view.
    Machine,
}

/// Prints `page`'s address with the broker's token now, or why it can't.
fn print_url(program: &str, page: Page) -> ExitCode {
    match url(page, |key| std::env::var(key).ok(), crate::port::sockets) {
        Ok(address) => {
            let _ = writeln!(std::io::stdout().lock(), "{address}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = writeln!(std::io::stderr().lock(), "{program}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `page`'s address with the broker's token now: the socket and port
/// `get` names, or the installed broker's socket and the default port.
///
/// None when what listens on that port, as `sockets` lists it, is neither root's
/// nor of the account the token is for: the one the broker gave its file to, which the
/// host runs as, whoever asks here (root may, with `sudo`).
fn url(
    page: Page,
    get: impl Fn(&str) -> Option<String>,
    sockets: impl FnOnce() -> Result<String, Error>,
) -> Result<String, Error> {
    let (key, installed) = match page {
        Page::App => (
            crate::environment::HATCHLING_UI_SOCKET.name,
            INSTALLED_UI_SOCKET,
        ),
        Page::Machine => (
            crate::environment::HATCHLING_OPERATOR_SOCKET.name,
            INSTALLED_OPERATOR_SOCKET,
        ),
    };
    let socket = get(key).map_or_else(
        || std::path::PathBuf::from(installed),
        std::path::PathBuf::from,
    );
    let port = match get(crate::environment::HATCHLING_HOST_PORT.name) {
        None => crate::DEFAULT_PORT,
        Some(raw) => raw
            .trim()
            .parse()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| Error::Invalid {
                key: "HATCHLING_HOST_PORT",
                reason: format!("must be the port the host serves on, not {raw:?}"),
            })?,
    };
    let token = read_token(&socket, key)?;
    let owner = std::fs::metadata(crate::token_path(&socket))?.uid();
    crate::port::served_by(&sockets()?, port, owner)?;
    Ok(match page {
        Page::App => address(port, &token),
        Page::Machine => machine_address(port, &token),
    })
}

/// Where `scripts/install.sh` has the broker put its UI socket.
const INSTALLED_UI_SOCKET: &str = "/var/lib/hatchling/ui.sock";

/// Where `scripts/install.sh` has the broker put its operator socket.
const INSTALLED_OPERATOR_SOCKET: &str = "/var/lib/hatchling/operator.sock";

/// What the host says as it starts to serve on `port`.
///
/// To a `terminal`, the addresses to open: the app's with `token`, and the
/// Machine view's with the `operator`'s, when it serves that. To anything
/// else, the port, and the command that prints each address.
fn serving(port: u16, token: &str, operator: Option<&str>, terminal: bool) -> String {
    let (app, machine) = if terminal {
        (
            format!("Hatchling's UI: open {}\n", address(port, token)),
            operator.map(|operator| {
                format!(
                    "Hatchling's Machine view: open {}\n",
                    machine_address(port, operator)
                )
            }),
        )
    } else {
        (
            format!(
                "Hatchling's UI is served on port {port}. To print its address: hatchling-host url\n"
            ),
            operator.map(|_| {
                String::from(
                    "Hatchling's Machine view is too. To print its address: hatchling-host url machine\n",
                )
            }),
        )
    };
    app + &machine.unwrap_or_default()
}

/// Reads the settings and the token, binds, says where to go, and serves.
fn start() -> Result<std::convert::Infallible, Error> {
    let settings = Settings::parse(|key| std::env::var(key).ok())?;
    let token = read_token(&settings.ui_socket, "HATCHLING_UI_SOCKET")?;
    let operator = settings
        .operator_socket
        .as_deref()
        .map(|socket| read_token(socket, "HATCHLING_OPERATOR_SOCKET"))
        .transpose()?;
    let listener = bind(settings.port)?;
    let port = listener.local_addr()?.port();
    let mut out = std::io::stdout().lock();
    let said = serving(port, &token, operator.as_deref(), out.is_terminal());
    let _ = out.write_all(said.as_bytes());
    drop(out);
    serve(&listener, &settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's list with a program of `account`'s listening on `port`.
    fn listening(port: u16, account: u32) -> String {
        let here = u32::from_ne_bytes([127, 0, 0, 1]);
        format!("0: {here:08X}:{port:04X} 00000000:0000 0A 0:0 00:0 0 {account} 0 1\n")
    }

    /// The account the test runs as, which the files it writes are of.
    fn own() -> u32 {
        std::fs::metadata("/proc/self").unwrap().uid()
    }

    #[test]
    fn url_reads_the_token_now_from_the_socket_named_or_installed() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-url-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ui.sock");
        let named = socket.to_str().unwrap().to_owned();
        let get = |port: Option<&'static str>| {
            let named = named.clone();
            move |key: &str| match key {
                "HATCHLING_UI_SOCKET" => Some(named.clone()),
                "HATCHLING_HOST_PORT" => port.map(String::from),
                _ => None,
            }
        };
        let served = |port| move || Ok(listening(port, own()));
        assert!(
            url(Page::App, get(None), served(7340)).is_err(),
            "no token yet"
        );
        std::fs::write(crate::token_path(&socket), "first\n").unwrap();
        assert_eq!(
            url(Page::App, get(None), served(7340)).unwrap(),
            "http://127.0.0.1:7340/#hatchling-ui=first"
        );
        // A restart's new token, read again.
        std::fs::write(crate::token_path(&socket), "second\n").unwrap();
        assert_eq!(
            url(Page::App, get(Some("7400")), served(7400)).unwrap(),
            "http://127.0.0.1:7400/#hatchling-ui=second"
        );
        for port in ["0", "x", "70000"] {
            assert!(
                matches!(
                    url(Page::App, get(Some(port)), served(7340)),
                    Err(Error::Invalid {
                        key: "HATCHLING_HOST_PORT",
                        ..
                    })
                ),
                "{port}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
        // With no settings, the installed broker's socket.
        for (page, token) in [
            (Page::App, "/var/lib/hatchling/ui.sock.token"),
            (Page::Machine, "/var/lib/hatchling/operator.sock.token"),
        ] {
            if std::path::Path::new(token).exists() {
                continue;
            }
            let installed = url(page, |_| None, served(7340)).unwrap_err().to_string();
            assert!(installed.contains(token), "{installed}");
        }
    }

    /// The Machine view's address holds the operator's token, read from
    /// the operator socket's own file, and never the app's.
    #[test]
    fn the_machine_views_url_holds_the_operators_token() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-both-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (app, operator) = (dir.join("ui.sock"), dir.join("operator.sock"));
        std::fs::write(crate::token_path(&app), "apps\n").unwrap();
        std::fs::write(crate::token_path(&operator), "operators\n").unwrap();
        let get = |key: &str| match key {
            "HATCHLING_UI_SOCKET" => Some(app.to_str().unwrap().to_owned()),
            "HATCHLING_OPERATOR_SOCKET" => Some(operator.to_str().unwrap().to_owned()),
            "HATCHLING_HOST_PORT" => Some(String::from("7400")),
            _ => None,
        };
        let served = || Ok(listening(7400, own()));
        assert_eq!(
            url(Page::Machine, get, served).unwrap(),
            "http://127.0.0.1:7400/machine.html#hatchling-operator=operators"
        );
        assert_eq!(
            url(Page::App, get, served).unwrap(),
            "http://127.0.0.1:7400/#hatchling-ui=apps"
        );
        // What's wrong names the Machine view's own setting.
        std::fs::remove_file(crate::token_path(&operator)).unwrap();
        assert!(matches!(
            url(Page::Machine, get, served),
            Err(Error::Invalid {
                key: "HATCHLING_OPERATOR_SOCKET",
                ..
            })
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Neither address is given while nothing of the owner's serves the port,
    /// and what's said instead holds no token.
    #[test]
    fn no_url_is_given_unless_the_owners_program_serves_the_port() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-whose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (app, operator) = (dir.join("ui.sock"), dir.join("operator.sock"));
        for socket in [&app, &operator] {
            std::fs::write(crate::token_path(socket), "quillmere\n").unwrap();
        }
        // The test's own listener, as the kernel lists it.
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let get = |key: &str| match key {
            "HATCHLING_UI_SOCKET" => Some(app.to_str().unwrap().to_owned()),
            "HATCHLING_OPERATOR_SOCKET" => Some(operator.to_str().unwrap().to_owned()),
            "HATCHLING_HOST_PORT" => Some(port.to_string()),
            _ => None,
        };
        for page in [Page::App, Page::Machine] {
            assert!(url(page, get, crate::port::sockets).is_ok(), "{page:?}");
            let another = url(page, get, || Ok(listening(port, own() + 1))).unwrap_err();
            let another = another.to_string();
            assert!(another.starts_with("a program of another account"));
            let address = format!("127.0.0.1:{port}");
            assert!(another.contains(&address) && !another.contains("quill"));
            let none = url(page, get, || Ok(String::new()))
                .unwrap_err()
                .to_string();
            assert!(none.contains("isn't being served"), "{none}");
            assert!(none.contains("journalctl") && !none.contains("quill"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The host prints its address with the token only to a terminal.
    #[test]
    fn the_addresses_go_only_to_a_terminal() {
        assert_eq!(
            serving(7400, "apps", Some("operators"), true),
            "Hatchling's UI: open http://127.0.0.1:7400/#hatchling-ui=apps\n\
             Hatchling's Machine view: open http://127.0.0.1:7400/machine.html#hatchling-operator=operators\n"
        );
        assert_eq!(
            serving(7400, "apps", None, true),
            "Hatchling's UI: open http://127.0.0.1:7400/#hatchling-ui=apps\n"
        );
        assert_eq!(
            serving(7400, "apps", Some("operators"), false),
            "Hatchling's UI is served on port 7400. To print its address: hatchling-host url\n\
             Hatchling's Machine view is too. To print its address: hatchling-host url machine\n"
        );
        assert_eq!(
            serving(7400, "apps", None, false),
            "Hatchling's UI is served on port 7400. To print its address: hatchling-host url\n"
        );
    }

    /// `url` prints the address, anything else is misuse, and no
    /// arguments serve, which fails at once without the host's settings.
    /// A test process has none of the host's settings, so `url` reads the
    /// installed broker's token: there only where Hatchling is installed, and
    /// given only while its host serves it.
    #[test]
    fn main_serves_prints_the_url_or_refuses() {
        let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        if std::env::var_os("HATCHLING_UI_SOCKET").is_some() {
            return;
        }
        assert_eq!(main("hatchling-host", &args(&[])), ExitCode::FAILURE);
        let given = |page| url(page, |_| None, crate::port::sockets).is_ok();
        assert_eq!(
            main("hatchling-host", &args(&["url"])),
            if given(Page::App) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        );
        assert_eq!(
            main("hatchling-host", &args(&["url", "machine"])),
            if given(Page::Machine) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        );
        for misuse in [
            &["serve"][..],
            &["url", "now"],
            &["URL"],
            &["machine"],
            &["now", "machine"],
            &["url", "machine", "now"],
        ] {
            assert_eq!(
                main("hatchling-host", &args(misuse)),
                ExitCode::from(EX_USAGE),
                "{misuse:?}"
            );
        }
    }

    #[test]
    fn help_names_every_setting_and_the_usage() {
        let text = help("hatchling-host");
        assert!(text.starts_with("Usage: hatchling-host [url [machine]] | --help | -h\n"));
        for variable in crate::environment::ENVIRONMENT {
            assert!(text.contains(variable.name), "{}", variable.name);
        }
    }
}
