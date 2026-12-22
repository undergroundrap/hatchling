//! A test doesn't take a port, give it back, and count on nobody having it.
//!
//! `TcpListener::bind("127.0.0.1:0").unwrap().local_addr()` drops the
//! listener where it stands. The kernel gives that port to the next program
//! that asks for one, and with thousands of tests at once that's another
//! test: a connection meant to be refused is answered. It failed two tests of
//! the browser's proxy, and later one of the relay, which was written the same
//! way. A socket that's bound and never listens refuses as well, and keeps its
//! port: `test_port::RefusingPort` in the broker, `held_dead` in the egress.
//!
//! It's a scan of the source. It sees a socket that's bound and asked for its
//! address in one expression, in tests too. It doesn't see one that's kept
//! under a name and dropped before its port is used, nor one inside a macro.

use std::path::Path;

use syn::visit::Visit;

use super::{Finding, members};

const CHECK: &str = "ports";
/// The sockets that take a port as they're bound.
const SOCKETS: [&str; 2] = ["TcpListener", "UdpSocket"];

/// The findings for the crates under `root`, their tests with them.
///
/// # Errors
///
/// [`crate::Error::Io`] when a source can't be read, and
/// [`crate::Error::Parse`] when it isn't Rust.
pub fn run(root: &Path) -> Result<Vec<Finding>, crate::Error> {
    let mut findings = Vec::new();
    for member in members(root)? {
        let mut sources = Vec::new();
        for folder in ["src", "tests"] {
            super::arch::collect_rs(&member.dir.join(folder), &mut sources)?;
        }
        sources.sort();
        for path in sources {
            let text = std::fs::read_to_string(&path)?;
            // Parsing every source takes seconds, and few bind a port.
            if !SOCKETS.iter().any(|name| text.contains(name)) {
                continue;
            }
            let shown = path.strip_prefix(root).unwrap_or(&path);
            for line in given_back(&text).map_err(|reason| crate::Error::Parse {
                path: path.clone(),
                reason,
            })? {
                findings.push(Finding::new(
                    CHECK,
                    format!(
                        "{}:{line}: this port is given back before it's used, and another test may get it: keep the socket for as long as the port is used, or for a port that refuses, bind one that never listens",
                        shown.display()
                    ),
                ));
            }
        }
    }
    Ok(findings)
}

/// The lines of `text`, a Rust source, where a socket is bound, asked for its
/// address and dropped.
fn given_back(text: &str) -> Result<Vec<usize>, String> {
    let file = syn::parse_file(text).map_err(|error| error.to_string())?;
    let mut scan = Scan(Vec::new());
    scan.visit_file(&file);
    Ok(scan.0)
}

/// The lines found.
struct Scan(Vec<usize>);

impl<'ast> Visit<'ast> for Scan {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "local_addr" {
            self.0.extend(bound(&node.receiver));
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

/// The line where `socket` is bound, when it's a new one with nothing done to
/// it but taking it out of its result.
fn bound(socket: &syn::Expr) -> Option<usize> {
    match socket {
        syn::Expr::MethodCall(call) if call.method == "unwrap" || call.method == "expect" => {
            bound(&call.receiver)
        }
        syn::Expr::Try(tried) => bound(&tried.expr),
        syn::Expr::Call(call) => {
            let syn::Expr::Path(function) = &*call.func else {
                return None;
            };
            let mut last = function.path.segments.iter().rev().map(|part| &part.ident);
            let bind = last.next().filter(|name| *name == "bind")?;
            let of = last.next()?;
            SOCKETS
                .iter()
                .any(|name| of == name)
                .then(|| bind.span().start().line)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(body: &str) -> Vec<usize> {
        given_back(&format!(
            "#[cfg(test)]\nmod tests {{\nfn a() {{\n{body}\n}}\n}}\n"
        ))
        .unwrap()
    }

    #[test]
    fn a_port_given_back_is_found() {
        for body in [
            "let port = TcpListener::bind(\"127.0.0.1:0\").unwrap().local_addr().unwrap().port();",
            "let port = std::net::TcpListener::bind(\"127.0.0.1:0\")\n.unwrap()\n.local_addr()\n.unwrap();",
            "let addr = TcpListener::bind(any)?.local_addr()?;",
            "let addr = UdpSocket::bind(any).expect(\"a port\").local_addr();",
            "call(&TcpListener::bind(any).unwrap().local_addr().unwrap());",
        ] {
            assert_eq!(found(body), [4], "{body}");
        }
    }

    #[test]
    fn a_port_that_is_kept_is_not() {
        for body in [
            "let kept = TcpListener::bind(any).unwrap();\nlet port = kept.local_addr().unwrap().port();",
            "let addr = RefusingPort::bind(any).unwrap().local_addr();",
            "let addr = TcpListener::from(socket).local_addr();",
            "let addr = TcpStream::connect(any).unwrap().local_addr();",
            "let addr = bind(any).unwrap().local_addr();",
            "let addr = (made())(any).local_addr();",
            "let addr = TcpListener::bind(any).unwrap().kept().local_addr();",
            "let own = TcpListener::bind(any).unwrap().ttl();",
        ] {
            assert_eq!(found(body), Vec::<usize>::new(), "{body}");
        }
        assert!(given_back("fn (").is_err());
    }

    #[test]
    fn a_tree_is_named_by_file_and_line_its_tests_too() {
        let root = Path::new("/tmp").join(format!("hatchling-dev-ports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bad = "fn a() {\nlet a = TcpListener::bind(any).unwrap().local_addr();\n}\n";
        for (name, folders) in [("one", ["src", "tests/common"]), ("two", ["src", "src/b"])] {
            let member = root.join("crates").join(name);
            for folder in folders {
                std::fs::create_dir_all(member.join(folder)).unwrap();
            }
            let manifest = format!("[package]\nname = \"{name}\"\n");
            std::fs::write(member.join("Cargo.toml"), manifest).unwrap();
        }
        std::fs::write(root.join("crates/one/src/a.rs"), bad).unwrap();
        std::fs::write(root.join("crates/one/tests/common/mod.rs"), bad).unwrap();
        std::fs::write(root.join("crates/two/src/b/c.rs"), "fn a() {}\n").unwrap();
        let findings = run(&root);
        let _ = std::fs::remove_dir_all(&root);
        let said: Vec<String> = findings
            .unwrap()
            .into_iter()
            .map(|one| one.message)
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        for (said, place) in said.iter().zip(["src/a.rs:2:", "tests/common/mod.rs:2:"]) {
            assert!(
                said.contains(&format!("crates/one/{place} this port")),
                "{said}"
            );
        }
    }
}
