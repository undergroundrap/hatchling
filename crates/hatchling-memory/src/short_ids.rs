//! Short names for memories' ids, inside one run (#1538).
//!
//! The broker names a memory `kept-` and 64 hex digits. A model pays for
//! each of them every time one is named, and needs only to tell the
//! memories it's given apart. So a run names one by `kept-` and the first 8
//! of its digits, or more where that would name another too, and
//! [`ShortIds`] knows the id behind each name.
//!
//! **A short name stays inside its run.** Whatever a run hands out (a tool
//! call, its answer) has the ids themselves ([`ShortIds::full`]), so nothing
//! that's kept or shown elsewhere holds a name that only this run knows. A
//! traced model call does: it's what the model was sent and wrote.
//!
//! **One name, one memory.** The first memory a name is given to keeps it
//! for the whole run, and one met later that would be named the same is
//! given a longer name. A name that was never given is left as it is, and
//! the broker refuses it as it does any id it doesn't know.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use crate::{MemoryId, Recalled};

/// What the broker's own ids begin with.
const KEPT: &str = "kept-";

/// How many hex digits the broker's own ids have.
const DIGITS: usize = 64;

/// How many of them a short name has.
const SHOWN: usize = 8;

/// How many more it has each time that isn't enough to tell it apart.
const MORE: usize = 4;

/// Whether `id` is one the broker made, the only kind that's shortened.
fn is_long(id: &str) -> bool {
    id.strip_prefix(KEPT).is_some_and(|digits| {
        digits.len() == DIGITS
            && (digits.bytes()).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// How many bytes shorter `id` is as a run is shown it.
///
/// It's what a recall's room is counted by. Where two begin alike, one of
/// them is a few bytes longer than that.
pub(crate) fn saved(id: &str) -> usize {
    if is_long(id) { DIGITS - SHOWN } else { 0 }
}

/// Whether `c` can be part of an id.
const fn in_id(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// The names one run knows memories by: see [the module](self).
#[derive(Debug, Default)]
pub struct ShortIds(Mutex<Names>);

#[derive(Debug, Default)]
struct Names {
    /// The id behind each name given.
    ids: HashMap<String, String>,
    /// The name each id was given.
    names: HashMap<String, String>,
}

impl Names {
    /// What `id` is named, the same each time it's asked.
    fn name(&mut self, id: &str) -> String {
        if let Some(name) = self.names.get(id) {
            return name.clone();
        }
        let name = self.free(id);
        self.ids.insert(name.clone(), id.to_owned());
        self.names.insert(id.to_owned(), name.clone());
        name
    }

    /// A name for `id` that no other memory has.
    fn free(&self, id: &str) -> String {
        let is_free = |name: &&str| !self.ids.contains_key(*name);
        let shorter = (SHOWN..DIGITS)
            .step_by(MORE)
            .filter(|_| is_long(id))
            .filter_map(|digits| id.get(..KEPT.len() + digits));
        if let Some(name) = shorter.chain([id]).find(is_free) {
            return name.to_owned();
        }
        // An id that isn't the broker's, and is just what another memory was
        // named: a mark tells it apart, since the other keeps its name. One
        // more mark is tried than there are names, so one of them is free.
        (2..=self.ids.len().saturating_add(2))
            .map(|n| format!("{id}-{n}"))
            .find(|name| is_free(&name.as_str()))
            .unwrap_or_else(|| id.to_owned())
    }
}

impl ShortIds {
    /// The names, whatever became of a thread that had them.
    fn lock(&self) -> MutexGuard<'_, Names> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What this run names the memory `id`, from now on.
    ///
    /// An id the broker didn't make is named by itself.
    #[must_use]
    pub fn shown(&self, id: &str) -> String {
        self.lock().name(id)
    }

    /// `recalled` with each memory named as this run names it: what's given
    /// whole or listed, where it's from, and the corrections that wait.
    #[must_use]
    pub fn shown_recalled(&self, mut recalled: Recalled) -> Recalled {
        let mut names = self.lock();
        let whole = recalled.items.iter_mut().map(|item| &mut item.id);
        let listed = recalled.index.iter_mut().map(|entry| &mut entry.id);
        let from = recalled.from.iter_mut().map(|from| &mut from.id);
        let waiting = recalled.waiting.iter_mut().map(|waiting| &mut waiting.id);
        for id in whole.chain(listed).chain(from).chain(waiting) {
            // Every name is an id's own beginning, or an id with a mark.
            if let Ok(name) = names.name(id.as_str()).parse::<MemoryId>() {
                *id = name;
            }
        }
        drop(names);
        recalled
    }

    /// `text` with each id this run has a name for given by that name: what
    /// a tool answers about a memory the run knows.
    #[must_use]
    pub fn shown_in<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let names = self.lock();
        renamed(text, |word| names.names.get(word))
    }

    /// `text` with the id itself in place of each name this run gave, which
    /// is how anything leaves the run.
    #[must_use]
    pub fn full<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let names = self.lock();
        renamed(text, |word| names.ids.get(word))
    }

    /// [`full`](Self::full) of every text in `value`: a tool call's
    /// arguments.
    #[must_use]
    pub fn full_value(&self, value: Value) -> Value {
        each_text(value, &|text| self.full(text).into_owned())
    }

    /// [`shown_in`](Self::shown_in) of every text in `value`: what a tool
    /// answers.
    #[must_use]
    pub fn shown_value(&self, value: Value) -> Value {
        each_text(value, &|text| self.shown_in(text).into_owned())
    }
}

/// `value` with what `change` makes of each text in it, but for the names of
/// its fields.
fn each_text(value: Value, change: &dyn Fn(&str) -> String) -> Value {
    let each = |one| each_text(one, change);
    match value {
        Value::String(text) => Value::String(change(&text)),
        Value::Array(all) => all.into_iter().map(each).collect(),
        Value::Object(all) => (all.into_iter())
            .map(|(name, one)| (name, each(one)))
            .collect(),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
    }
}

/// `text` with each word `other` knows another for in its place: a word is as
/// long as an id could be there, so nothing is changed inside a longer one.
/// An id may have a `_`, which also sets words in italics: a word nothing is
/// known for is looked up without those around it too.
fn renamed<'t, 'n>(text: &'t str, other: impl Fn(&str) -> Option<&'n String>) -> Cow<'t, str> {
    if !text.contains(KEPT) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for part in text.split_inclusive(|c| !in_id(c)) {
        let word = part.trim_end_matches(|c| !in_id(c));
        let known = |word: &str| other(word).filter(|_| word.starts_with(KEPT));
        let bare = word.trim_matches('_');
        let found = known(word).map(|known| (word, known));
        let found = found.or_else(|| known(bare).map(|known| (bare, known)));
        if let Some((word, known)) = found.filter(|(word, known)| *known != word) {
            let start = part.find(word).unwrap_or_default();
            out.push_str(part.get(..start).unwrap_or_default());
            out.push_str(known);
            out.push_str(part.get(start + word.len()..).unwrap_or_default());
            changed = true;
        } else {
            out.push_str(part);
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
#[path = "short_ids_tests.rs"]
mod tests;
