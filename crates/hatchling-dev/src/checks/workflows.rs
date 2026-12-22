//! CI's workflows, held to the one way they update apt's package lists.
//!
//! A plain `apt-get update` fails its whole job when one of the runner
//! image's sources answers badly, and can hang until the job's own limit
//! (#1279). `scripts/ci-apt-update.sh` sets the source nothing here uses
//! aside, bounds each try and tries again, so the workflows, the actions
//! they use and the scripts named for CI call that instead.

use std::path::{Path, PathBuf};

use super::Finding;

const CHECK: &str = "workflows";
/// Where the workflows and their actions are, from the workspace root.
pub const CI_DIRS: [&str; 2] = [".github/workflows", ".github/actions"];
/// The one script that updates the lists, from the workspace root.
pub const UPDATE: &str = "scripts/ci-apt-update.sh";

/// The findings for the workflows under `root`: none when it has none.
///
/// # Errors
///
/// [`crate::Error::Io`] when a workflow, or a folder of them, can't be read.
pub fn run(root: &Path) -> Result<Vec<Finding>, crate::Error> {
    let mut files = Vec::new();
    for dir in CI_DIRS {
        add_files(&root.join(dir), &mut files)?;
    }
    let mut scripts = Vec::new();
    add_files(&root.join("scripts"), &mut scripts)?;
    scripts.retain(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("ci-") && *path != root.join(UPDATE)
    });
    files.append(&mut scripts);
    files.sort();
    let mut findings = Vec::new();
    for path in files {
        let bytes = std::fs::read(&path)?;
        for command in plain_updates(&String::from_utf8_lossy(&bytes)) {
            let shown = path.strip_prefix(root).unwrap_or(&path).display();
            findings.push(Finding::new(
                CHECK,
                format!("{shown} runs `{command}`: call `bash {UPDATE}` instead"),
            ));
        }
    }
    Ok(findings)
}

/// Adds every file in `dir`, and in the folders in it, to `files`.
fn add_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), crate::Error> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            add_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// The lines of `text`, a line that goes on in the next counted as one, that
/// update apt's lists. A comment isn't a command, and nor is a step's name.
fn plain_updates(text: &str) -> Vec<String> {
    let whole = text.replace("\\\r\n", " ").replace("\\\n", " ");
    whole
        .lines()
        .map(str::trim)
        .map(|line| line.split_once(" #").map_or(line, |(before, _)| before))
        .filter(|line| {
            let line = line.trim_start_matches("- ");
            !line.starts_with('#') && !line.starts_with("name:")
        })
        .filter(|line| line.split(['&', '|', ';']).any(updates))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Whether the one command `command` is apt's or apt-get's `update`, with
/// any options before the word.
fn updates(command: &str) -> bool {
    let mut words = command
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'', '(', ')', '`', '$']));
    words.any(|word| matches!(word.rsplit('/').next(), Some("apt" | "apt-get")))
        && words.any(|word| word == "update")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root(PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Root {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "hatchling-dev-workflows-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            Self(root)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn findings(&self) -> Vec<String> {
            run(&self.0)
                .unwrap()
                .into_iter()
                .map(|finding| finding.message)
                .collect()
        }
    }

    #[test]
    fn a_plain_update_is_named_wherever_ci_would_run_it() {
        let root = Root::new("named");
        let step = "    steps:\n      - run: |\n          sudo apt-get update\n          sudo apt-get install -y x\n";
        root.write(".github/workflows/ci.yml", step);
        root.write(
            ".github/actions/debs/action.yml",
            "  - run: sudo apt update\n",
        );
        root.write(
            "scripts/ci-debs.sh",
            "apt-get -qq update && apt-get install x\n",
        );
        assert_eq!(
            root.findings(),
            [
                ".github/actions/debs/action.yml runs `- run: sudo apt update`: call `bash scripts/ci-apt-update.sh` instead",
                ".github/workflows/ci.yml runs `sudo apt-get update`: call `bash scripts/ci-apt-update.sh` instead",
                "scripts/ci-debs.sh runs `apt-get -qq update && apt-get install x`: call `bash scripts/ci-apt-update.sh` instead",
            ]
        );
    }

    #[test]
    fn the_script_itself_and_a_script_for_someones_own_computer_may_update() {
        let root = Root::new("allowed");
        root.write(UPDATE, "sudo timeout 150 apt-get update\n");
        root.write("scripts/install.sh", "apt-get update -qq\n");
        root.write(
            ".github/workflows/ci.yml",
            "  - run: bash scripts/ci-apt-update.sh\n",
        );
        assert_eq!(root.findings(), Vec::<String>::new());
    }

    #[test]
    fn a_tree_with_no_workflows_has_nothing_to_say() {
        let root = Root::new("none");
        root.write("README.md", "apt-get update\n");
        assert_eq!(root.findings(), Vec::<String>::new());
    }

    #[test]
    fn an_update_is_found_however_its_written_and_nothing_else_is() {
        for plain in [
            "sudo apt-get update",
            "run: 'sudo apt-get update'",
            "timeout 300 sudo apt-get update -qq",
            "sudo apt-get -o Acquire::Retries=3 update",
            "sudo apt-get \\\n  update",
            "true; /usr/bin/apt-get update; true",
            "if ! (sudo apt update); then",
            "sudo apt-get update # the lists",
        ] {
            assert_eq!(plain_updates(plain).len(), 1, "{plain}");
        }
        for other in [
            "# sudo apt-get update",
            "- name: Bring apt up to date (apt-get update)",
            "echo x # never a plain apt-get update",
            "sudo apt-get install -y update-manager",
            "sudo apt-get install -y curl && npm update",
            "bash scripts/ci-apt-update.sh",
            "rustup update",
        ] {
            assert_eq!(plain_updates(other), Vec::<String>::new(), "{other}");
        }
    }
}
