//! The owner's memory as one Markdown document (WO-059): what the agent is
//! given about them, under the Memory page's kind headings, one bullet per
//! memory, as a `MEMORY.md` reads.
//!
//! Each bullet ends with its memory's reference, `<!-- m:user/<id> -->`,
//! which the app's editor keeps and its read view hides, so a save can say
//! which memory each bullet is. The document's version is a fingerprint of
//! the memories it was made from, so a save made from an older one can be
//! told apart (slice 2).
//!
//! Only the owner's scope: the agent's own project notes aren't theirs to
//! read as a file. It's the owner's alone, on their sockets: no session op
//! reaches it.

use hatchling_core::ui::KeptResult;
use hatchling_memory::{MemoryItem, MemoryKind, MemoryPrincipal, MemoryScope, MemoryStore, Tag};
use sha2::{Digest, Sha256};

use crate::memory_keep::RECALL_TAG;

/// The document's title.
pub const TITLE: &str = "# Memory";

/// Each kind's heading, in the document's order: the Memory page's words.
/// Memories of no kind come last, under [`OTHER`].
pub const HEADINGS: [(MemoryKind, &str); 4] = [
    (MemoryKind::Owner, "About you"),
    (MemoryKind::Guidance, "How you want it to work"),
    (MemoryKind::Work, "About your work"),
    (MemoryKind::Pointer, "Where something is"),
];

/// The heading of memories with no kind.
pub const OTHER: &str = "Other";

/// A bullet's reference to the memory `id`, as listed (`user/<id>`).
#[must_use]
pub fn reference(id: &str) -> String {
    format!("<!-- m:{id} -->")
}

/// The owner's memory, read from `store` as `principal` at `now`, as the
/// document and its version.
#[must_use]
pub fn document(store: &MemoryStore, principal: &MemoryPrincipal, now: u64) -> KeptResult {
    let Ok(recall) = RECALL_TAG.parse::<Tag>() else {
        return KeptResult::Failed;
    };
    match store.recall_by_tag(principal, &MemoryScope::User, &recall, now) {
        Ok(items) => {
            let listed: Vec<(String, MemoryItem)> = items
                .into_iter()
                .map(|item| (format!("user/{}", item.id), item))
                .collect();
            let (text, version) = render(&listed);
            KeptResult::Document { text, version }
        }
        Err(error) => {
            tracing::error!(%error, "the owner's memory couldn't be read as a document");
            KeptResult::Failed
        }
    }
}

/// The document of `listed`, each memory by its listed id, and its
/// version.
///
/// Under each heading, the oldest first, then by id, so the document reads
/// the same each time. A heading with nothing under it isn't written. A
/// memory's words are written as kept, its later lines indented to stay in
/// its bullet.
#[must_use]
pub fn render(listed: &[(String, MemoryItem)]) -> (String, String) {
    let mut sorted: Vec<&(String, MemoryItem)> = listed.iter().collect();
    sorted.sort_by(|(a_id, a), (b_id, b)| kept_at(a).cmp(&kept_at(b)).then_with(|| a_id.cmp(b_id)));
    let mut text = String::from(TITLE);
    text.push('\n');
    let sections = HEADINGS
        .iter()
        .map(|(kind, heading)| (Some(*kind), *heading))
        .chain(std::iter::once((None, OTHER)));
    for (kind, heading) in sections {
        let under: Vec<&&(String, MemoryItem)> = sorted
            .iter()
            .filter(|(_, item)| kind_of(item) == kind)
            .collect();
        if under.is_empty() {
            continue;
        }
        text.push_str("\n## ");
        text.push_str(heading);
        text.push_str("\n\n");
        for (id, item) in under {
            text.push_str("- ");
            text.push_str(&item.content.trim().replace('\n', "\n  "));
            text.push(' ');
            text.push_str(&reference(id));
            text.push('\n');
        }
    }
    (text, version(listed))
}

/// The version of a document made from `listed`: SHA-256 over each
/// memory's id and fingerprint, in id order, as hex. Any change to a
/// memory, one more or one fewer, changes it.
#[must_use]
pub fn version(listed: &[(String, MemoryItem)]) -> String {
    let mut prints: Vec<(&str, String)> = listed
        .iter()
        .map(|(id, item)| (id.as_str(), crate::memory_loop::fingerprint(item)))
        .collect();
    prints.sort();
    let body = serde_json::to_vec(&prints).unwrap_or_default();
    crate::approval::hex_token("", &Sha256::digest(body))
}

/// A memory's kind, from its record.
fn kind_of(item: &MemoryItem) -> Option<MemoryKind> {
    item.record.as_ref().and_then(|record| record.kind)
}

/// When a memory was kept: its record's, or when it was written.
fn kept_at(item: &MemoryItem) -> u64 {
    item.record
        .as_ref()
        .map_or(item.created_at_secs, |record| record.kept_at_secs)
}

#[cfg(test)]
#[path = "memory_document_tests.rs"]
mod tests;
