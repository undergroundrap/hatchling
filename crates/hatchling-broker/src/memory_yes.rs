//! The owner's yeses to a memory that aren't acted on yet.
//!
//! Between a yes and the memory it keeps, the worker may be at another one,
//! and the keeper is asked whether the words hold a secret of theirs
//! ([`crate::memory_keep::keep_approved`]): that can take minutes. What they
//! ask to have forgotten in that time isn't kept by the yes from before. So
//! each yes is noted here from when it's given, a forget takes out those of
//! what it forgets ([`crate::said::no_yes_keeps`]), and only one that's still
//! here is kept.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::config::OwnMemory;

/// Those that aren't acted on yet.
#[derive(Debug, Default)]
pub struct Yeses(Mutex<Vec<Yes>>);

/// One of them.
#[derive(Debug)]
struct Yes {
    /// The request or the item it was given in.
    approval: String,
    /// The side chat whose own memory it's for: none for the one every chat
    /// shares.
    chat: Option<String>,
    /// The words it keeps.
    words: String,
}

impl Yeses {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn all(&self) -> MutexGuard<'_, Vec<Yes>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The owner said yes to `words`, in the request or item `approval`: for
    /// the memory a chat has of its `own`, or the shared one.
    pub(crate) fn given(&self, approval: &str, own: Option<&OwnMemory>, words: &str) {
        self.all().push(Yes {
            approval: String::from(approval),
            chat: own.map(|own| own.chat.clone()),
            words: String::from(words),
        });
    }

    /// The owner forgets what `says` tells of a text, of the memory a chat has
    /// of its `own`, or of the shared one: no yes from before keeps it there.
    pub(crate) fn forgets(&self, own: Option<&OwnMemory>, says: impl Fn(&str) -> bool) {
        let chat = own.map(|own| own.chat.as_str());
        self.all()
            .retain(|yes| yes.chat.as_deref() != chat || !says(&yes.words));
    }

    /// Whether the yes to `words` in `approval` still stands.
    pub(crate) fn stands(&self, approval: &str, words: &str) -> bool {
        self.all()
            .iter()
            .any(|yes| yes.approval == approval && yes.words == words)
    }

    /// What was said yes to in `approval` was acted on, or won't be.
    pub(crate) fn over(&self, approval: &str) {
        self.all().retain(|yes| yes.approval != approval);
    }
}
