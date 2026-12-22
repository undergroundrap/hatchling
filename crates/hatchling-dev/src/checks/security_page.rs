//! The app's copy of the security page, generated from the docs page.
//!
//! The app shows `docs/your-security.md` from a TypeScript file, since it
//! serves no docs. Kept by hand, a sentence added to the page was missing
//! from the app until CI's frontend checks said so (#978). So [`COPY`] is
//! written from [`PAGE`] by `hatchling-dev your-security --write`, and the
//! audit names a copy that's behind, with that command.

use std::path::Path;

use super::Finding;
use crate::Error;

const CHECK: &str = "your-security";
/// The page, from the workspace root.
pub const PAGE: &str = "docs/your-security.md";
/// The app's copy of it, from the workspace root.
pub const COPY: &str = "frontend/src/features/settings/your-security-text.ts";
/// The page's title, which the app's own dialog has already.
const TITLE: &str = "# Your security\n\n";
/// Where the page's own links lead from the app.
const REPO: &str = "https://github.com/undergroundrap/hatchling/blob/main";

/// The app's copy of `page`: a line of TypeScript for each of its lines.
#[must_use]
pub fn generate(page: &str) -> String {
    let page = page.replace("\r\n", "\n");
    let shown = links(page.strip_prefix(TITLE).unwrap_or(&page).trim_end());
    let mut text = format!(
        "// Generated from {PAGE} by `hatchling-dev your-security --write`. Edit the page, not this file.\nexport const YOUR_SECURITY = [\n"
    );
    for line in shown.split('\n') {
        text.push_str("    ");
        text.push_str(&serde_json::Value::from(line).to_string());
        text.push_str(",\n");
    }
    text.push_str("].join('\\n');\n");
    text
}

/// `page` with each link that leads elsewhere in the repository leading
/// there from the app too.
fn links(page: &str) -> String {
    let mut parts = page.split("](");
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        shown.push_str("](");
        if part.starts_with("https:") {
            shown.push_str(part);
            continue;
        }
        shown.push_str(REPO);
        if let Some(rest) = part.strip_prefix("../") {
            shown.push('/');
            shown.push_str(rest);
        } else if part.starts_with('#') {
            shown.push('/');
            shown.push_str(PAGE);
            shown.push_str(part);
        } else {
            shown.push_str("/docs/");
            shown.push_str(part);
        }
    }
    shown
}

/// Checks (or with `write`, rewrites) the app's copy under `root`.
///
/// # Errors
///
/// [`Error::Io`] when the page or its copy can't be read, or the copy can't
/// be written.
pub fn run(root: &Path, write: bool) -> Result<Vec<Finding>, Error> {
    let path = root.join(COPY);
    let page = match std::fs::read_to_string(root.join(PAGE)) {
        Ok(page) => page,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(vec![Finding::new(CHECK, format!("{PAGE} is missing"))]);
        }
        Err(error) => return Err(Error::Io(error)),
    };
    let current = generate(&page);
    if write {
        std::fs::write(&path, current)?;
        return Ok(Vec::new());
    }
    let kept = match std::fs::read_to_string(&path) {
        Ok(kept) => kept,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Error::Io(error)),
    };
    if kept == current {
        return Ok(Vec::new());
    }
    Ok(vec![Finding::new(
        CHECK,
        format!(
            "{COPY} isn't what {PAGE} says: run `cargo run -p hatchling-dev -- your-security --write`"
        ),
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root(std::path::PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn root(name: &str) -> Root {
        let root = Path::new("/tmp").join(format!(
            "hatchling-dev-your-security-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for file in [PAGE, COPY] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        }
        Root(root)
    }

    #[test]
    fn a_line_added_to_the_page_is_a_finding_until_its_written_to_the_copy() {
        let root = root("stale");
        let says = || run(&root.0, false).unwrap();
        let stale = format!(
            "{COPY} isn't what {PAGE} says: run `cargo run -p hatchling-dev -- your-security --write`"
        );
        std::fs::write(root.0.join(PAGE), "# Your security\n\nOne.\n").unwrap();
        assert_eq!(says(), [Finding::new(CHECK, stale.clone())], "no copy yet");
        assert!(!root.0.join(COPY).exists(), "a check never writes");
        assert_eq!(run(&root.0, true).unwrap(), []);
        assert_eq!(says(), []);
        std::fs::write(root.0.join(PAGE), "# Your security\n\nOne.\n\nTwo.\n").unwrap();
        assert_eq!(says(), [Finding::new(CHECK, stale)]);
        assert_eq!(run(&root.0, true).unwrap(), []);
        assert_eq!(says(), []);
        let copy = std::fs::read_to_string(root.0.join(COPY)).unwrap();
        assert!(
            copy.contains("\"One.\",\n    \"\",\n    \"Two.\",\n]"),
            "{copy}"
        );
    }

    #[test]
    fn a_tree_with_no_page_is_a_finding() {
        let root = root("none");
        assert_eq!(
            run(&root.0, false).unwrap(),
            [Finding::new(CHECK, format!("{PAGE} is missing"))]
        );
    }

    /// One that's there and can't be read isn't taken for one that's missing.
    #[test]
    fn a_page_or_copy_that_cant_be_read_is_an_error() {
        let page = root("unread-page");
        std::fs::create_dir(page.0.join(PAGE)).unwrap();
        assert!(matches!(run(&page.0, false), Err(Error::Io(_))));
        let copy = root("unread-copy");
        std::fs::write(copy.0.join(PAGE), "# Your security\n\nOne.\n").unwrap();
        std::fs::create_dir(copy.0.join(COPY)).unwrap();
        assert!(matches!(run(&copy.0, false), Err(Error::Io(_))));
    }

    #[test]
    fn the_copy_has_no_title_and_its_links_lead_to_the_repository() {
        let page = "# Your security\r\n\r\nSee [a](windows.md#b), [c](../SECURITY.md), [d](#e)\r\nand [f](https://example.com/g). It says \"no\\yes\".\r\n\r\n";
        assert_eq!(
            generate(page),
            "// Generated from docs/your-security.md by `hatchling-dev your-security --write`. Edit the page, not this file.\n\
             export const YOUR_SECURITY = [\n    \
             \"See [a](https://github.com/undergroundrap/hatchling/blob/main/docs/windows.md#b), [c](https://github.com/undergroundrap/hatchling/blob/main/SECURITY.md), [d](https://github.com/undergroundrap/hatchling/blob/main/docs/your-security.md#e)\",\n    \
             \"and [f](https://example.com/g). It says \\\"no\\\\yes\\\".\",\n\
             ].join('\\n');\n"
        );
    }
}
