//! A size limit says what carries the longest thing it allows (#1602).
//!
//! A limit on what's said and the limit of the frame, the sealed entry or
//! the environment string that holds it are two numbers, often in two
//! crates. Raise the first alone, and the longest thing allowed can no
//! longer be sent: a long answer wasn't shown, and the memory file stopped
//! opening. So every integer constant with `BYTES` or `CHARS` in its name is
//! tied to something, in one of these ways:
//!
//! - an assertion in the same file holds it to its carrier, as
//!   `const _: () = assert!(fits(…))` with `hatchling_core::carried`, or with
//!   `<` or `<=`, and it stands on the smaller side;
//! - it's defined from another limit;
//! - a comment right above it says [`CARRIED`] and the test that sends, or
//!   keeps, the longest there is;
//! - a comment right above it says [`READ`] and why nothing it bounds is
//!   sent on or kept.
//!
//! The limits from before this check stand in [`LIST`] with their values, as
//! they're written. One that's written another way now has to be tied, and a
//! line whose limit is tied or gone has to go. A new limit gets no line
//! there: that's a rule for whoever reads the change, as is a value changed
//! in the list.
//!
//! It's a scan of the source, not a proof. It looks at constants of the types
//! [`INTEGERS`], outside tests. What it doesn't see: a thing with no limit at
//! all, a limit by another name or on a count, one a macro makes, a limit
//! defined from one that's raised, or as ten of them, and a reason that isn't
//! true.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use syn::visit::Visit;

use super::{Finding, members};

const CHECK: &str = "limits";
/// What a limit says above it, before the test that sends its longest.
pub const CARRIED: &str = "carried-by:";
/// What a limit says above it, before why nothing it bounds is sent or kept.
pub const READ: &str = "only-read:";
/// The limits from before this check, each `<file> <NAME> = <value>`.
pub const LIST: &str = "crates/hatchling-dev/limits.txt";
/// The types a limit has.
const INTEGERS: [&str; 4] = ["usize", "u64", "u32", "u16"];
/// How a limit may be tied, as a finding says it.
const WAYS: &str = "assert in this file that it fits what carries it (`hatchling_core::carried`), define it from the limit that does, or say above it `// carried-by: <the test that sends the longest>` or `// only-read: <why nothing it bounds is sent or kept>`";

/// The findings for the crates under `root`, their tests aside.
///
/// # Errors
///
/// [`crate::Error::Io`] when a source or the list can't be read, and
/// [`crate::Error::Parse`] when a source isn't Rust.
pub fn run(root: &Path) -> Result<Vec<Finding>, crate::Error> {
    let (sources, functions) = scanned(root)?;
    let listed = match std::fs::read_to_string(root.join(LIST)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(crate::Error::Io(error)),
    };
    let mut old: BTreeMap<&str, &str> = listed
        .lines()
        .filter_map(|line| line.split_once(" = "))
        .collect();
    let mut findings = Vec::new();
    for source in &sources {
        for limit in &source.limits {
            let key = format!("{} {}", source.path, limit.name);
            let at = format!("{}:{}: {}", source.path, limit.line, limit.name);
            if let Some(test) = &limit.carried_by {
                if !functions.contains(test) {
                    findings.push(Finding::new(
                        CHECK,
                        format!("{at} says it's carried by `{test}`, and nothing has that name"),
                    ));
                }
                continue;
            }
            match old.remove(key.as_str()) {
                Some(value) if value == limit.value => {}
                Some(value) => findings.push(Finding::new(
                    CHECK,
                    format!(
                        "{at} was {value} and is {}: {WAYS}, and take its line out of {LIST}",
                        limit.value
                    ),
                )),
                None => findings.push(Finding::new(
                    CHECK,
                    format!(
                        "{at} = {} is a size limit tied to nothing: {WAYS}",
                        limit.value
                    ),
                )),
            }
        }
    }
    findings.extend(old.keys().map(|key| {
        Finding::new(
            CHECK,
            format!("{LIST} names `{key}`, which is tied now, or gone: take its line out"),
        )
    }));
    Ok(findings)
}

/// A size limit that nothing in its source ties, or that says which test
/// does.
#[derive(Debug, PartialEq, Eq)]
struct Limit {
    name: String,
    line: usize,
    /// What it's set to, as it's written, on one line.
    value: String,
    /// The test that sends, or keeps, the longest there is.
    carried_by: Option<String>,
}

/// What one source has of limits.
#[derive(Debug, PartialEq, Eq)]
struct Source {
    /// Where it is, from the root, with `/` between.
    path: String,
    limits: Vec<Limit>,
}

/// Every source under `root` that names a limit, and the name of every
/// function there is, the tests' included.
fn scanned(root: &Path) -> Result<(Vec<Source>, BTreeSet<String>), crate::Error> {
    let (mut sources, mut functions) = (Vec::new(), BTreeSet::new());
    for member in members(root)? {
        let mut paths = Vec::new();
        for folder in ["src", "tests"] {
            super::arch::collect_rs(&member.dir.join(folder), &mut paths)?;
        }
        paths.sort();
        for path in paths {
            let text = std::fs::read_to_string(&path)?;
            functions.extend(functions_in(&text));
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let apart = path.starts_with(member.dir.join("tests"))
                || name == "tests.rs"
                || name.ends_with("_tests.rs");
            // Parsing every source takes seconds.
            if apart || !(text.contains("BYTES") || text.contains("CHARS")) {
                continue;
            }
            let limits = limits_in(&text).map_err(|reason| crate::Error::Parse {
                path: path.clone(),
                reason,
            })?;
            let shown = path.strip_prefix(root).unwrap_or(&path);
            sources.push(Source {
                path: shown.display().to_string().replace('\\', "/"),
                limits,
            });
        }
    }
    Ok((sources, functions))
}

/// The names of the functions `text`, a source, has.
fn functions_in(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines()
        .filter_map(|line| line.trim_start().split_once("fn "))
        .filter_map(|(_, rest)| rest.split_once('('))
        .map(|(name, _)| name.to_owned())
}

/// Whether `name` is a size limit's.
fn is_limit(name: &str) -> bool {
    name.contains("BYTES") || name.contains("CHARS")
}

/// The limits in `text`, a Rust source, that no assertion in it holds.
fn limits_in(text: &str) -> Result<Vec<Limit>, String> {
    let file = syn::parse_file(text).map_err(|error| error.to_string())?;
    let mut scan = Scan {
        lines: text.lines().collect(),
        limits: Vec::new(),
        held: Names::default(),
    };
    scan.visit_file(&file);
    let Scan {
        mut limits, held, ..
    } = scan;
    limits.retain(|limit| !held.0.iter().any(|path| is_own(path, &limit.name)));
    Ok(limits)
}

/// Whether `path` is the constant `name` of its own file: by its name alone,
/// or by a type's. One by a module's may be another file's.
fn is_own(path: &str, name: &str) -> bool {
    path.rsplit_once("::").map_or(path == name, |(of, last)| {
        last == name && of.starts_with(char::is_uppercase)
    })
}

/// Every limit in a source, and what its assertions hold, but its tests'.
struct Scan<'a> {
    lines: Vec<&'a str>,
    limits: Vec<Limit>,
    held: Names,
}

impl Scan<'_> {
    /// What the comments right above line `line` say of it after `says`.
    fn said(&self, line: usize, says: &str) -> Option<&str> {
        self.lines
            .iter()
            .take(line.saturating_sub(1))
            .rev()
            .map(|line| line.trim_start())
            .take_while(|line| line.starts_with("//") || line.starts_with("#["))
            .filter_map(|line| line.split_once(says))
            .map(|(_, why)| why.trim())
            .find(|why| !why.is_empty())
    }

    /// The constant `name`, of type `ty`, set to `value`.
    fn constant(&mut self, name: &syn::Ident, ty: &syn::Type, value: &syn::Expr) {
        let of = name.to_string();
        let integer = matches!(ty, syn::Type::Path(path)
            if INTEGERS.iter().any(|integer| path.path.is_ident(integer)));
        if !integer || !is_limit(&of) {
            return;
        }
        let line = name.span().start().line;
        let mut names = Names::default();
        names.visit_expr(value);
        let from_another = names.0.iter().any(|name| is_limit(name));
        if from_another || self.said(line, READ).is_some() {
            return;
        }
        let carried_by = self.said(line, CARRIED).map(|test| {
            let test = test.split([' ', ',', '.']).next().unwrap_or_default();
            test.trim_matches('`').to_owned()
        });
        let value = self.written(line);
        self.limits.push(Limit {
            name: of,
            line,
            value,
            carried_by,
        });
    }

    /// What the constant named on line `line` is set to, as it's written: from
    /// its `=` to its `;`, each run of spaces as one.
    fn written(&self, line: usize) -> String {
        let text = self
            .lines
            .iter()
            .skip(line.saturating_sub(1))
            .flat_map(|line| line.split_whitespace())
            .scan(false, |over, word| {
                let now = *over;
                *over |= word.ends_with(';');
                (!now).then_some(word)
            })
            .collect::<Vec<_>>()
            .join(" ");
        let value = text.split_once("= ").map_or("", |(_, value)| value);
        value.trim_end_matches(';').to_owned()
    }
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if !super::retries::tests_only(&node.attrs) {
            syn::visit::visit_item_mod(self, node);
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if !super::retries::tests_only(&node.attrs) {
            syn::visit::visit_item_fn(self, node);
        }
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if !super::retries::tests_only(&node.attrs) {
            syn::visit::visit_item_impl(self, node);
        }
    }

    fn visit_impl_item_const(&mut self, node: &'ast syn::ImplItemConst) {
        if !super::retries::tests_only(&node.attrs) {
            self.constant(&node.ident, &node.ty, &node.expr);
        }
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        if super::retries::tests_only(&node.attrs) {
            return;
        }
        if node.ident != "_" {
            self.constant(&node.ident, &node.ty, &node.expr);
            return;
        }
        Asserts(&mut self.held).visit_expr(&node.expr);
    }
}

/// Each path in an expression, as `room::MAX`.
#[derive(Default)]
struct Names(BTreeSet<String>);

impl<'ast> Visit<'ast> for Names {
    fn visit_path(&mut self, node: &'ast syn::Path) {
        let path: Vec<String> = node
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        self.0.insert(path.join("::"));
        syn::visit::visit_path(self, node);
    }
}

/// What the `assert!`s of an expression hold to something larger.
struct Asserts<'a>(&'a mut Names);

impl<'ast> Visit<'ast> for Asserts<'_> {
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if !node.path.is_ident("assert") {
            return;
        }
        let parsed = node.parse_body_with(
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
        );
        if let Some(held) = parsed.ok().as_ref().and_then(|parts| parts.first()) {
            smaller(held, self.0);
        }
    }
}

/// What stands in `held`, which is asserted, on the smaller side: left of
/// `<`, right of `>`, and as the first two of what `fits` is given.
fn smaller(held: &syn::Expr, names: &mut Names) {
    if let syn::Expr::Paren(inner) = held {
        smaller(&inner.expr, names);
    } else if let syn::Expr::Binary(two) = held {
        if matches!(two.op, syn::BinOp::And(_)) {
            smaller(&two.left, names);
            smaller(&two.right, names);
        } else if matches!(two.op, syn::BinOp::Lt(_) | syn::BinOp::Le(_)) {
            names.visit_expr(&two.left);
        } else if matches!(two.op, syn::BinOp::Gt(_) | syn::BinOp::Ge(_)) {
            names.visit_expr(&two.right);
        }
    } else if let syn::Expr::Call(call) = held {
        let mut called = Names::default();
        called.visit_expr(&call.func);
        if called.0.iter().any(|path| path.ends_with("fits")) {
            for part in call.args.iter().take(2) {
                names.visit_expr(part);
            }
        }
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
