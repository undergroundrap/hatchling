//! What the agent is told of the scripts it changed and hasn't run since
//! (#917): an answer given with one left is held once. What counts is
//! [`hatchling_core::unrun`]'s.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::unrun;

/// How many files are named.
const MOST: usize = 5;

/// The scripts a run changed since it last started a program that could have
/// used them.
#[derive(Debug, Default)]
pub struct Unrun(Mutex<unrun::Unrun>);

impl Unrun {
    /// None changed.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(unrun::Unrun::new()))
    }

    fn lock(&self) -> MutexGuard<'_, unrun::Unrun> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the file at `path` was changed.
    pub fn changed(&self, path: &str) {
        self.lock().changed(path);
    }

    /// Notes that the program `argv` was started.
    pub fn started(&self, argv: &[String]) {
        self.lock().started(argv);
    }

    /// What is left unrun, in words for the model, each file once until it
    /// is changed again; `None` when nothing is.
    pub fn told(&self) -> Option<String> {
        let unrun = std::mem::take(&mut *self.lock());
        let files = unrun.files();
        let named: Vec<&str> = files.iter().take(MOST).map(String::as_str).collect();
        let named = named.join(", ");
        let more = match files.len().saturating_sub(MOST) {
            0 if files.is_empty() => return None,
            0 => String::new(),
            more if unrun.more() => format!(" and at least {more} more"),
            more => format!(" and {more} more"),
        };
        Some(format!(
            "You changed {named}{more}, and have run nothing since that could have used it. Looking at a file, as with cat or git diff, doesn't run it, and what you ran before ran without the change. Run it, or the tests that use it, and read what comes out. If something is wrong, fix it and run it again. If it can't be run here, or the owner asked you not to run it, say in your answer that it wasn't run."
        ))
    }

    /// What a model that answers now is told; `None` when nothing it
    /// changed is left unrun.
    pub fn note(&self) -> Option<String> {
        let told = self.told()?;
        Some(format!(
            "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. {told} Then give your answer again, whole, and don't mention this check."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script changed after the last program was started is told of once,
    /// by name, until it's changed again.
    #[test]
    fn what_was_changed_since_the_last_program_is_told() {
        let unrun = Unrun::new();
        assert_eq!(unrun.note(), None);
        unrun.changed("a.py");
        let note = unrun.note().unwrap();
        assert!(note.contains("You changed a.py, and"), "{note}");
        assert!(note.starts_with("This is Hatchling's own check"), "{note}");
        assert_eq!(unrun.note(), None, "it's told once");
        for path in ["a.py", "b.sh", "b.sh", "c.d/e.mjs"] {
            unrun.changed(path);
        }
        let told = unrun.told().unwrap();
        assert!(
            told.contains("changed a.py, b.sh, c.d/e.mjs, and"),
            "{told}"
        );
        let many = ["1.js", "2.js", "3.js", "4.js", "5.js", "6.js", "7.js"];
        for (files, named) in [(5, ", 5.js, and"), (7, ", 5.js and 2 more, and")] {
            for path in many.iter().take(files) {
                unrun.changed(path);
            }
            assert!(unrun.told().unwrap().contains(named), "{files}");
        }
        for n in 0..=unrun::MAX_SCRIPTS {
            unrun.changed(&format!("{n}.py"));
        }
        let told = unrun.told().unwrap();
        assert!(told.contains(" and at least 252 more, and"), "{told}");
    }
}
