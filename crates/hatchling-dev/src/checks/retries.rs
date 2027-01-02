//! A call that a signal interrupted is tried again, but not for ever.
//!
//! `loop { match read() { Err(e) if e.kind() == Interrupted => {} … } }` is
//! right while the signal comes and goes. Any other error taken for an
//! interrupt makes it a hang, and so does a call that a steady signal
//! interrupts each time: both were found, in the egress proxy's reads and in
//! a file's `fallocate` on tmpfs (#943). So a retry counts its tries, or ends
//! by a time, or says why it may go on, in a comment that holds [`ALLOWED`]
//! and the reason.
//!
//! It's a scan of the source, not a proof. It reads each `loop`, sees the
//! arm or `if` that goes round again on `ErrorKind::Interrupted` or
//! `Errno::INTR` written there, and takes any name with one of [`TIMED`] in
//! it for the time that ends the loop. What it doesn't see: a retry spread
//! over functions, in a `while`, or that goes round by leaving on every
//! other error (`if e.kind() != Interrupted { return … }`).

use std::path::Path;

use syn::visit::Visit;

use super::{Finding, members};

const CHECK: &str = "retries";
/// What a retry that may go on without a bound says, before why.
pub const ALLOWED: &str = "retry-unbounded:";
/// The names an interrupted call's error has.
const INTERRUPTS: [&str; 2] = ["INTR", "Interrupted"];
/// Parts of the names a loop that ends by a time reads it by.
const TIMED: [&str; 3] = ["deadline", "elapsed", "until"];

/// The findings for the crates under `root`, their tests aside.
///
/// # Errors
///
/// [`crate::Error::Io`] when a source can't be read, and
/// [`crate::Error::Parse`] when it isn't Rust.
pub fn run(root: &Path) -> Result<Vec<Finding>, crate::Error> {
    let mut findings = Vec::new();
    for member in members(root)? {
        let mut sources = Vec::new();
        super::arch::collect_rs(&member.dir.join("src"), &mut sources)?;
        sources.sort();
        for path in sources {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path)?;
            // Parsing every source takes seconds, and few name an interrupt.
            if !INTERRUPTS.iter().any(|name| text.contains(name)) {
                continue;
            }
            let shown = path.strip_prefix(root).unwrap_or(&path);
            for line in unbounded(&text).map_err(|reason| crate::Error::Parse {
                path: path.clone(),
                reason,
            })? {
                findings.push(Finding::new(
                    CHECK,
                    format!(
                        "{}:{line}: an interrupted call is tried again with no bound: count the tries, or say why it may go on in a comment there, `// {ALLOWED} <why>`",
                        shown.display()
                    ),
                ));
            }
        }
    }
    Ok(findings)
}

/// The lines of `text`, a Rust source, where a `loop` tries an interrupted
/// call again with no bound.
fn unbounded(text: &str) -> Result<Vec<usize>, String> {
    let file = syn::parse_file(text).map_err(|error| error.to_string())?;
    let mut scan = Scan {
        lines: text.lines().collect(),
        found: Vec::new(),
    };
    scan.visit_file(&file);
    Ok(scan.found)
}

/// Every `loop` in a source, but its tests'.
struct Scan<'a> {
    lines: Vec<&'a str>,
    found: Vec<usize>,
}

impl Scan<'_> {
    /// Whether a comment from the line above `from` to `to` allows it, with
    /// a reason.
    fn allowed(&self, from: usize, to: usize) -> bool {
        self.lines
            .iter()
            .take(to)
            .skip(from.saturating_sub(2))
            .filter_map(|line| line.split_once("//"))
            .filter_map(|(_, comment)| comment.split_once(ALLOWED))
            .any(|(_, why)| !why.trim().is_empty())
    }
}

/// Whether `attributes` make what they're on a test's alone.
pub(super) fn tests_only(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("test")
            || (attribute.path().is_ident("cfg")
                && attribute
                    .parse_args::<syn::Path>()
                    .is_ok_and(|path| path.is_ident("test")))
    })
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if !tests_only(&node.attrs) {
            syn::visit::visit_item_mod(self, node);
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if !tests_only(&node.attrs) {
            syn::visit::visit_item_fn(self, node);
        }
    }

    fn visit_expr_loop(&mut self, node: &'ast syn::ExprLoop) {
        let mut round = Round::default();
        round.visit_block(&node.body);
        if !round.timed {
            let from = node.loop_token.span.start().line;
            for line in round.again {
                if !self.allowed(from, line) {
                    self.found.push(line);
                }
            }
        }
        syn::visit::visit_expr_loop(self, node);
    }
}

/// One loop's body, the loops in it aside.
#[derive(Default)]
struct Round {
    /// The lines that go round again on an interrupt, with nothing counted.
    again: Vec<usize>,
    /// Whether it reads a time it ends by.
    timed: bool,
}

impl<'ast> Visit<'ast> for Round {
    fn visit_expr_loop(&mut self, _: &'ast syn::ExprLoop) {}
    fn visit_expr_while(&mut self, _: &'ast syn::ExprWhile) {}
    fn visit_expr_for_loop(&mut self, _: &'ast syn::ExprForLoop) {}

    fn visit_ident(&mut self, node: &'ast syn::Ident) {
        let name = node.to_string();
        self.timed |= TIMED.iter().any(|part| name.contains(part));
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        let mut tested = Tested::default();
        tested.visit_pat(&node.pat);
        if let Some((_, guard)) = &node.guard {
            tested.visit_expr(guard);
        }
        if tested.interrupt && !tested.counted && goes_round(&node.body) {
            let [arrow, _] = node.fat_arrow_token.spans;
            self.again.push(arrow.start().line);
        }
        syn::visit::visit_arm(self, node);
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        let mut tested = Tested::default();
        tested.visit_expr(&node.cond);
        if tested.interrupt && !tested.counted && ends_round(&node.then_branch) {
            self.again.push(node.if_token.span.start().line);
        }
        syn::visit::visit_expr_if(self, node);
    }
}

/// What an arm's pattern and guard, or an `if`, asks.
#[derive(Default)]
struct Tested {
    /// Whether the call was interrupted.
    interrupt: bool,
    /// Whether some count is still under its bound.
    counted: bool,
}

impl<'ast> Visit<'ast> for Tested {
    fn visit_path(&mut self, node: &'ast syn::Path) {
        let mut last = node.segments.iter().rev().map(|part| &part.ident);
        let (name, of) = (last.next(), last.next());
        self.interrupt |= name.is_some_and(|name| {
            name == "INTR" || (name == "Interrupted" && of.is_some_and(|of| of == "ErrorKind"))
        });
        syn::visit::visit_path(self, node);
    }

    fn visit_bin_op(&mut self, node: &'ast syn::BinOp) {
        self.counted |= matches!(
            node,
            syn::BinOp::Lt(_) | syn::BinOp::Le(_) | syn::BinOp::Gt(_) | syn::BinOp::Ge(_)
        );
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if !node.path.is_ident("matches") {
            return;
        }
        if let Ok((pattern, guard)) = node.parse_body_with(matched) {
            let mut inner = Self::default();
            inner.visit_pat(&pattern);
            if let Some(guard) = &guard {
                inner.visit_expr(guard);
            }
            self.interrupt |= inner.interrupt;
            self.counted |= inner.counted;
        }
    }
}

/// The pattern and the guard of a `matches!`.
fn matched(input: syn::parse::ParseStream<'_>) -> syn::Result<(syn::Pat, Option<syn::Expr>)> {
    input.parse::<syn::Expr>()?;
    input.parse::<syn::Token![,]>()?;
    let pattern = syn::Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.peek(syn::Token![if]) {
        input.parse::<syn::Token![if]>()?;
        Some(input.parse()?)
    } else {
        None
    };
    input.parse::<Option<syn::Token![,]>>()?;
    Ok((pattern, guard))
}

/// Whether a block may end the loop, or counts.
#[derive(Default)]
struct Ends(bool);

impl<'ast> Visit<'ast> for Ends {
    fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
        self.0 = true;
    }

    fn visit_expr_break(&mut self, _: &'ast syn::ExprBreak) {
        self.0 = true;
    }

    fn visit_expr_try(&mut self, _: &'ast syn::ExprTry) {
        self.0 = true;
    }

    fn visit_bin_op(&mut self, node: &'ast syn::BinOp) {
        self.0 |= matches!(node, syn::BinOp::AddAssign(_) | syn::BinOp::SubAssign(_));
    }
}

/// Whether `body`, an arm's, only goes round the loop again.
fn goes_round(body: &syn::Expr) -> bool {
    if let syn::Expr::Tuple(tuple) = body {
        return tuple.elems.is_empty();
    }
    if let syn::Expr::Block(block) = body {
        return block.block.stmts.is_empty() || ends_round(&block.block);
    }
    matches!(body, syn::Expr::Continue(_))
}

/// Whether `block` ends in a `continue`, with nothing before it that may end
/// the loop or counts.
fn ends_round(block: &syn::Block) -> bool {
    let mut ends = Ends::default();
    ends.visit_block(block);
    !ends.0
        && matches!(
            block.stmts.last(),
            Some(syn::Stmt::Expr(syn::Expr::Continue(_), _))
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function whose body is `body`.
    fn source(body: &str) -> String {
        format!("fn asked() -> usize {{\n{body}\n}}\n")
    }

    fn found(body: &str) -> Vec<usize> {
        unbounded(&source(body)).unwrap()
    }

    #[test]
    fn an_interrupted_call_tried_again_for_ever_is_found() {
        for body in [
            "loop {\nmatch read() {\nErr(e) if e.kind() == ErrorKind::Interrupted => {}\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(rustix::io::Errno::INTR) => continue,\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::AGAIN | Errno::INTR) => (),\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) => { continue }\nread => return read,\n}\n}",
            "loop {\nlet read = read();\nif read.is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted) { continue; }\nreturn read;\n}",
            "loop {\nlet read = read();\nif matches!(read, Err(Errno::INTR)) { continue; }\nreturn read;\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) => { say(); continue; }\nread => return read,\n}\n}",
            // Bytes still to read aren't a time.
            "loop {\nmatch read(remaining) {\nErr(Errno::INTR) => {}\nread => return read,\n}\n}",
        ] {
            assert_eq!(found(body), [4], "{body}");
        }
        // Inside another loop, it's that loop's alone.
        assert_eq!(
            found(
                "for _ in 0..3 {\nloop {\nmatch read() {\nErr(Errno::INTR) => {}\n_ => break,\n}\n}\n}"
            ),
            [5]
        );
    }

    #[test]
    fn a_retry_that_ends_or_says_why_it_may_go_on_is_not() {
        for body in [
            // Counted by the loop, or in the arm.
            "for _ in 0..16 {\nmatch read() {\nErr(Errno::INTR) => {}\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) if asked < tries => asked += 1,\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) if asked < tries => {}\nread => return read,\n}\n}",
            // Ended by a time.
            "loop {\nlet left = deadline.saturating_duration_since(now());\nmatch poll(left) {\nErr(Errno::INTR) => {}\n_ => return 1,\n}\n}",
            // Counted in the arm's block, or in a `matches!`.
            "loop {\nmatch read() {\nErr(Errno::INTR) => { asked += 1; continue; }\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) => { if stopped() { return 0; } continue; }\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) => { if stopped() { break; } continue; }\nread => return read,\n}\n}",
            "loop {\nmatch read() {\nErr(Errno::INTR) => { going()?; continue; }\nread => return read,\n}\n}",
            "loop {\nlet read = read();\nif matches!(read, Err(Errno::INTR) if asked < tries,) { continue; }\nreturn read;\n}",
            "loop {\nlet read = read();\nif matches!(read, Outcome::Interrupted) { continue; }\nreturn read;\n}",
            // It ends there.
            "loop {\nmatch read() {\nErr(Errno::INTR) => return 0,\nread => return read,\n}\n}",
            // Another thing by that name.
            "loop {\nmatch call() {\nOutcome::Interrupted => {}\n_ => return 1,\n}\n}",
            // Allowed, above the arm or the loop.
            "loop {\nmatch read() {\n// retry-unbounded: it waits for the owner.\nErr(Errno::INTR) => {}\nread => return read,\n}\n}",
            "// retry-unbounded: it waits for the owner.\nloop {\nmatch read() {\nErr(Errno::INTR) => {}\nread => return read,\n}\n}",
        ] {
            assert_eq!(found(body), Vec::<usize>::new(), "{body}");
        }
        // Allowed with no reason, or for another loop: found.
        for body in [
            "loop {\n// retry-unbounded:\nmatch read() {\nErr(Errno::INTR) => {}\n_ => return 1,\n}\n}",
            "// retry-unbounded: another's.\nother();\nloop { match read() {\nErr(Errno::INTR) => {}\n_ => return 1,\n}\n}",
        ] {
            assert_eq!(found(body), [5], "{body}");
        }
    }

    #[test]
    fn a_test_may_and_a_source_that_isnt_rust_is_an_error() {
        let retry = source("loop {\nmatch read() {\nErr(Errno::INTR) => {}\n_ => return 1,\n}\n}");
        assert_eq!(unbounded(&retry), Ok(vec![4]));
        let none = Ok(Vec::new());
        assert_eq!(
            unbounded(&format!("#[cfg(test)]\nmod tests {{\n{retry}}}")),
            none
        );
        assert_eq!(unbounded(&format!("#[test]\n{retry}")), none);
        // A module that's another system's alone is no test's.
        assert_eq!(
            unbounded(&format!("#[cfg(unix)]\nmod here {{\n{retry}}}")),
            Ok(vec![6])
        );
        assert!(unbounded("fn (").is_err());
    }

    #[test]
    fn a_tree_is_named_by_file_and_line_and_its_tests_files_are_passed_over() {
        let root = Path::new("/tmp").join(format!("hatchling-dev-retries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let one = root.join("crates/one");
        std::fs::create_dir_all(one.join("src/deeper")).unwrap();
        std::fs::write(one.join("Cargo.toml"), "[package]\nname = \"one\"\n").unwrap();
        let retry = source("loop {\nmatch read() {\nErr(Errno::INTR) => {}\n_ => return 1,\n}\n}");
        for file in ["src/deeper/a.rs", "src/deeper/tests.rs", "src/a_tests.rs"] {
            std::fs::write(one.join(file), &retry).unwrap();
        }
        let findings = run(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            findings.unwrap(),
            [Finding::new(
                CHECK,
                String::from(
                    "crates/one/src/deeper/a.rs:4: an interrupted call is tried again with no bound: count the tries, or say why it may go on in a comment there, `// retry-unbounded: <why>`"
                )
            )]
        );
    }
}
