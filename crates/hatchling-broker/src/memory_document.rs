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
//!
//! **A save** ([`save`], slice 2) reads the edited document back
//! ([`parse`]), works out what it changes ([`plan`]), and makes those changes
//! one after the other, only when all of them can be made and the memories are
//! still what its version says. When one can't be written after all, those
//! before it stand: the owner is told so, and given the document as it is. A
//! changed bullet is the owner's correction, which retires the old memory;
//! a removed one is forgotten, as Forget does; a new one is kept as the
//! owner's own words; a moved one changes kind. Every word it keeps is
//! checked as the agent's are, and for the vault's secrets.

use hatchling_core::ui::KeptResult;
use hatchling_memory::{
    KeptRecord, MemoryId, MemoryItem, MemoryKind, MemoryPrincipal, MemoryScope, MemoryStore, Tag,
};
use hatchling_vault::OpensStores;
use sha2::{Digest, Sha256};

use crate::Config;
use crate::memory_keep::{Keeping, RECALL_TAG, Retired};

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
    match listed(store, principal, now) {
        Ok((current, _)) => {
            let (text, version) = render(&current);
            KeptResult::Document { text, version }
        }
        Err(result) => result,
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

/// The most bytes a saved document holds: with its JSON, inside one frame
/// of the local API (#863).
pub const MAX_SAVE_BYTES: usize = 48 * 1024;

/// The most bullets a saved document holds.
pub const MAX_BULLETS: usize = 500;

/// Why a save isn't applied: the bullet it's about, counted from 1 (none
/// for a line that isn't one), and why, in the owner's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSaved {
    /// The bullet, from 1; 0 when it's about another line.
    pub bullet: u32,
    /// Why.
    pub reason: String,
}

impl NotSaved {
    fn of(bullet: u32, reason: impl Into<String>) -> Self {
        Self {
            bullet,
            reason: reason.into(),
        }
    }
}

/// One bullet of a saved document, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bullet {
    /// Its number, from 1.
    pub number: u32,
    /// The kind of the heading it's under: none under Other, or under no
    /// heading.
    pub kind: Option<MemoryKind>,
    /// Its words, without its reference.
    pub words: String,
    /// The memory it's a bullet of, as listed (`user/<id>`): none for a new
    /// one.
    pub reference: Option<String>,
}

/// A bullet's words and its reference, read from its text (WO-059): the
/// reference is the last thing in it, in exactly the shape [`reference`]
/// writes, and anything else is its words.
///
/// # Errors
///
/// A bullet that ends in something shaped like a reference that isn't one.
fn words_and_reference(said: &str, number: u32) -> Result<(String, Option<String>), NotSaved> {
    let said = said.trim_end();
    let Some(start) = said.rfind("<!--") else {
        return Ok((said.trim().to_owned(), None));
    };
    let (words, tail) = said.split_at(start);
    // A comment at the end that starts `m:` is meant as a reference: it's
    // one exactly, or the save is refused. Any other is the owner's words.
    let meant = tail
        .strip_prefix("<!--")
        .and_then(|inner| inner.strip_suffix("-->"))
        .is_some_and(|inner| inner.trim_start().starts_with("m:"));
    if !meant {
        return Ok((said.trim().to_owned(), None));
    }
    let id = tail
        .strip_prefix("<!-- m:")
        .and_then(|rest| rest.strip_suffix(" -->"))
        .filter(|id| {
            id.strip_prefix("user/")
                .is_some_and(|bare| bare.parse::<MemoryId>().is_ok())
        });
    id.map_or_else(
        || {
            Err(NotSaved::of(
                number,
                "its reference to a memory isn't one Hatchling wrote: undo the change to the part in <!-- -->",
            ))
        },
        |id| Ok((words.trim().to_owned(), Some(id.to_owned()))),
    )
}

/// One of the document's headings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heading {
    /// A kind's.
    Kind(MemoryKind),
    /// Other: memories kept with no kind.
    Other,
}

impl Heading {
    /// The kind of the memories under it.
    const fn kind(self) -> Option<MemoryKind> {
        match self {
            Self::Kind(kind) => Some(kind),
            Self::Other => None,
        }
    }
}

/// The heading `name` names, if it's one of the document's.
fn heading_named(name: &str) -> Option<Heading> {
    if name == OTHER {
        return Some(Heading::Other);
    }
    HEADINGS
        .iter()
        .find(|(_, heading)| *heading == name)
        .map(|(kind, _)| Heading::Kind(*kind))
}

/// A bullet being read: the kind of the heading it's under, and its lines.
type Open = Option<(Option<MemoryKind>, Vec<String>)>;

/// Ends the bullet `open`, if one is, adding it to `bullets`: an empty one
/// naming no memory is nothing, and isn't added.
fn finish(open: &mut Open, bullets: &mut Vec<Bullet>) -> Result<(), NotSaved> {
    let Some((under, lines)) = open.take() else {
        return Ok(());
    };
    let number = u32::try_from(bullets.len().saturating_add(1)).unwrap_or(u32::MAX);
    let (words, reference) = words_and_reference(&lines.join("\n"), number)?;
    if words.is_empty() && reference.is_none() {
        return Ok(());
    }
    if bullets.len() >= MAX_BULLETS {
        return Err(NotSaved::of(
            number,
            format!("a memory file holds at most {MAX_BULLETS} memories"),
        ));
    }
    bullets.push(Bullet {
        number,
        kind: under,
        words,
        reference,
    });
    Ok(())
}

/// A blank `line`, which may be one of the bullet `open`'s words, as
/// [`render`] writes a memory of several paragraphs. After the bullet's
/// reference, it ends the bullet.
fn blank(line: &str, open: &mut Open, bullets: &mut Vec<Bullet>) -> Result<(), NotSaved> {
    match open {
        Some((_, lines)) if !lines.iter().any(|said| said.contains("<!-- m:")) => {
            lines.push(line.strip_prefix("  ").unwrap_or_default().to_owned());
            Ok(())
        }
        Some(_) | None => finish(open, bullets),
    }
}

/// The bullets of a saved document (WO-059), in order.
///
/// A `# ` line is the title. A `## ` line is one of the document's
/// headings. A line starting `- ` or `* ` starts a bullet, a line indented
/// two spaces continues it, after a blank line too unless the bullet's
/// reference has been read. Anything else isn't read past: no line of the
/// owner's is dropped unsaid.
///
/// # Errors
///
/// Which line or bullet can't be read, and why.
pub fn parse(text: &str) -> Result<Vec<Bullet>, NotSaved> {
    let text = text.replace("\r\n", "\n");
    let mut bullets: Vec<Bullet> = Vec::new();
    let mut kind: Option<MemoryKind> = None;
    let mut open: Open = None;
    for line in text.split('\n') {
        if let Some(name) = line.strip_prefix("## ") {
            finish(&mut open, &mut bullets)?;
            let name = name.trim();
            kind = heading_named(name).map(Heading::kind).ok_or_else(|| {
                NotSaved::of(
                    0,
                    format!(
                        "“{name}” isn't one of the headings: use About you, How you want it to work, About your work, Where something is, or Other"
                    ),
                )
            })?;
        } else if line == "#" || line.starts_with("# ") {
            finish(&mut open, &mut bullets)?;
        } else if let Some(first) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            finish(&mut open, &mut bullets)?;
            open = Some((kind, vec![first.to_owned()]));
        } else if line == "-" || line == "*" {
            finish(&mut open, &mut bullets)?;
            open = Some((kind, vec![String::new()]));
        } else if line.trim().is_empty() {
            blank(line, &mut open, &mut bullets)?;
        } else if let (Some(more), Some((_, lines))) = (line.strip_prefix("  "), open.as_mut()) {
            lines.push(more.to_owned());
        } else {
            return Err(NotSaved::of(
                0,
                format!(
                    "“{}” isn't a memory or a heading: start a memory with “- ”, and indent its later lines two spaces",
                    bounded(line.trim(), 60)
                ),
            ));
        }
    }
    finish(&mut open, &mut bullets)?;
    Ok(bullets)
}

/// `text` within `most` characters, with an ellipsis when cut.
fn bounded(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let cut: String = text.chars().take(most).collect();
    format!("{cut}…")
}

/// One change a save makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A new memory, the owner's, of `kind`.
    Keep {
        /// The bullet it's from.
        bullet: u32,
        /// Its words, checked.
        proposal: crate::memory_proposal::Checked,
    },
    /// A memory's words changed: the owner's correction, which retires it.
    Correct {
        /// The bullet it's from.
        bullet: u32,
        /// The correction, naming what it replaces.
        proposal: crate::memory_proposal::Checked,
    },
    /// A memory moved to another heading: its kind changes.
    Rekind {
        /// It, as listed.
        id: String,
        /// Its kind now.
        kind: MemoryKind,
    },
    /// A memory removed: forgotten, as Forget does.
    Forget {
        /// It, as listed.
        id: String,
    },
}

/// What a save would do: each change, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The changes.
    pub changes: Vec<Change>,
}

impl Plan {
    /// How many it keeps, changes and forgets.
    #[must_use]
    pub fn counts(&self) -> (u32, u32, u32) {
        let count = |pick: fn(&Change) -> bool| {
            u32::try_from(self.changes.iter().filter(|change| pick(change)).count())
                .unwrap_or(u32::MAX)
        };
        (
            count(|change| matches!(change, Change::Keep { .. })),
            count(|change| matches!(change, Change::Correct { .. } | Change::Rekind { .. })),
            count(|change| matches!(change, Change::Forget { .. })),
        )
    }
}

/// What it takes to keep `words` as a memory of `kind` that the owner
/// wrote: what the agent's are checked for, not empty, within its bound and
/// no day relative to today, with the bullet `number` it's said of.
fn checked(
    words: &str,
    kind: MemoryKind,
    number: u32,
) -> Result<crate::memory_proposal::Checked, NotSaved> {
    crate::memory_proposal::check_owners(words, kind)
        .map_err(|unfit| NotSaved::of(number, unfit.told()))
}

/// What a save of `bullets` does to `current`, the memories its document
/// was made from (WO-059).
///
/// - A bullet naming a memory, in the same words and under its kind's
///   heading: nothing.
/// - Its words changed: the owner's correction, under the heading it's
///   under, keeping the memory's reasons.
/// - Only its heading changed: its kind does.
/// - A bullet naming no memory: a new one, of its heading's kind.
/// - A memory no bullet names: forgotten.
///
/// # Errors
///
/// The first bullet that can't be saved, and why: nothing is applied.
pub fn plan(bullets: &[Bullet], current: &[(String, MemoryItem)]) -> Result<Plan, NotSaved> {
    let mut changes = Vec::new();
    let mut named: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
    // Two bullets that say the same are one memory: which stays is the
    // owner's to say.
    let mut said: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
    for bullet in bullets {
        if let Some(first) = said.insert(bullet.words.as_str(), bullet.number) {
            return Err(NotSaved::of(
                bullet.number,
                format!("it says the same as bullet {first}: remove one of them"),
            ));
        }
    }
    let headed = |bullet: &Bullet| {
        bullet.kind.ok_or_else(|| {
            NotSaved::of(
                bullet.number,
                "put it under one of the headings, so Hatchling knows what kind of thing it is: Other is for memories kept with no kind",
            )
        })
    };
    for bullet in bullets {
        let Some(reference) = bullet.reference.as_deref() else {
            let kind = headed(bullet)?;
            changes.push(Change::Keep {
                bullet: bullet.number,
                proposal: checked(&bullet.words, kind, bullet.number)?,
            });
            continue;
        };
        if let Some(first) = named.insert(reference, bullet.number) {
            return Err(NotSaved::of(
                bullet.number,
                format!(
                    "it names the same memory as bullet {first}: remove one, or take the part in <!-- --> off the new one"
                ),
            ));
        }
        let Some((_, item)) = current.iter().find(|(id, _)| id == reference) else {
            return Err(NotSaved::of(
                bullet.number,
                "it names a memory that isn't kept: take the part in <!-- --> off it to keep it as a new one",
            ));
        };
        let same_words = item.content.trim() == bullet.words;
        let same_kind = kind_of(item) == bullet.kind;
        if same_words && same_kind {
            continue;
        }
        let kind = headed(bullet)?;
        if same_words {
            changes.push(Change::Rekind {
                id: reference.to_owned(),
                kind,
            });
            continue;
        }
        let record = item.record.as_ref();
        let proposal = crate::memory_proposal::Checked {
            why: record.and_then(|record| record.why.clone()),
            how_to_apply: record.and_then(|record| record.how_to_apply.clone()),
            absence: record.is_some_and(|record| record.absence),
            supersedes: Some(crate::memory_proposal::Replaced {
                id: item.id.to_string(),
                content: item.content.clone(),
            }),
            ..checked(&bullet.words, kind, bullet.number)?
        };
        changes.push(Change::Correct {
            bullet: bullet.number,
            proposal,
        });
    }
    // Forgotten first, then moved, then kept: words a forgotten memory held
    // are free to keep in another bullet.
    let forgets = current
        .iter()
        .filter(|(id, _)| !named.contains_key(id.as_str()))
        .map(|(id, _)| Change::Forget { id: id.clone() });
    let (moves, keeps): (Vec<Change>, Vec<Change>) = changes
        .into_iter()
        .partition(|change| matches!(change, Change::Rekind { .. }));
    Ok(Plan {
        changes: forgets.chain(moves).chain(keeps).collect(),
    })
}

/// Saves the owner's edit of their memory document (WO-059 slice 2).
///
/// `text` is the document as they edited it, made from the document at
/// `version`; `key` opens the vault for its check. Unconfirmed, it says
/// what it would do, and changes nothing.
///
/// It's applied only when nothing changed since `version`, every bullet
/// can be read and kept, and no memory it would keep holds a secret
/// Hatchling keeps. Otherwise nothing is.
///
/// Before the first change it's marked that the owner curated their memory
/// ([`crate::memory_curated`]), so a stop or a fault part way leaves that said.
#[must_use]
pub fn save(
    config: &Config,
    key: &dyn OpensStores,
    text: &str,
    version: &str,
    confirm: bool,
) -> KeptResult {
    let holds = |words: &str| {
        // Not known is yes: a check that can't be made refuses the save.
        crate::held_check::check(
            crate::keeper::keeper(),
            config,
            key,
            crate::held_check::CheckFor::MemoryEdit,
            None,
            words.as_bytes(),
        )
        .unwrap_or(true)
    };
    // The owner's messages that say one taken out go with it (WO-081).
    // They read it in the chat too, whatever this is answered to.
    let took_out = |words: &[String]| {
        let went =
            crate::said::forget_with(config, key, words, &[], &crate::said_finds::Finds::All);
        let told = went.told();
        if !told.is_empty() {
            crate::approval_board::board(config)
                .tell_owner(&format!("You took something out of your memory.{told}"));
        }
        went
    };
    let begins = || crate::memory_curated::mark_now(config, key);
    save_checked(config, text, version, confirm, &holds, &begins, &took_out)
}

/// What the owner is told, in the chat, of a save that failed part way.
const SAVED_IN_PART: &str = "Your edited memory file was saved only in part, because Hatchling couldn't write every change. Your Memory page shows what it remembers now. The broker's log says why.";

/// The same, when not one change was made whole.
const NOT_WRITTEN: &str = "Hatchling couldn't write the changes in your edited memory file. Your Memory page shows what it remembers now. The broker's log says why.";

/// [`save`], with `holds` saying whether words hold a secret Hatchling keeps,
/// `begins` called right before the first change, and `took_out` given the
/// words of the memories it forgot, if it did any: what became of the owner's
/// messages that say them.
fn save_checked(
    config: &Config,
    text: &str,
    version: &str,
    confirm: bool,
    holds: &dyn Fn(&str) -> bool,
    begins: &dyn Fn(),
    took_out: &dyn Fn(&[String]) -> crate::said::Went,
) -> KeptResult {
    if config.memory.root.as_os_str().is_empty() {
        return KeptResult::Off;
    }
    if text.len() > MAX_SAVE_BYTES {
        return not_saved(&NotSaved::of(
            0,
            format!(
                "it's over {} KiB: Hatchling saves a memory file up to that size",
                MAX_SAVE_BYTES / 1024
            ),
        ));
    }
    let (principal, store) = match crate::memory_keep::open(config) {
        Ok(opened) => opened,
        Err(error) => {
            tracing::error!(%error, "the owner's memory couldn't be opened to save");
            return KeptResult::Failed;
        }
    };
    let now = now();
    let (current, unread) = match listed(&store, &principal, now) {
        Ok(read) => read,
        Err(result) => return result,
    };
    if self::version(&current) != version {
        return changed_since(&current);
    }
    let checked = parse(text).and_then(|bullets| {
        names_none_of(&bullets, &unread)?;
        plan(&bullets, &current)
    });
    let planned = match checked {
        Ok(planned) => planned,
        Err(refusal) => return not_saved(&refusal),
    };
    for (number, words) in planned.kept_words() {
        if holds(words) {
            return not_saved(&NotSaved::of(
                number,
                "it holds something Hatchling keeps as a secret: take it out, and keep secrets in Settings, never in memory",
            ));
        }
    }
    let (kept, changed, forgotten) = planned.counts();
    if !confirm {
        return KeptResult::WouldSave {
            kept,
            changed,
            forgotten,
        };
    }
    // Read again just before writing: a change since the check is caught.
    match listed(&store, &principal, now) {
        Ok((again, _)) if self::version(&again) == version => {}
        Ok((again, _)) => return changed_since(&again),
        Err(result) => return result,
    }
    let store = (&store, &principal);
    made(config, store, (&planned, version), now, begins, took_out)
}

/// Makes the changes `planned`, which the owner confirmed, to their memory in
/// `store`, at `now`, when its document's version is `before`: the save's
/// answer. `begins` and `took_out` are [`save_checked`]'s.
///
/// When one can't be written, the changes before it are made. The words of what
/// they forgot go all the same, the owner is told in the chat, and the answer
/// is the document as it is now. When none is made, it's that it failed.
fn made(
    config: &Config,
    (store, principal): (&MemoryStore, &MemoryPrincipal),
    (planned, before): (&Plan, &str),
    now: u64,
    begins: &dyn Fn(),
    took_out: &dyn Fn(&[String]) -> crate::said::Went,
) -> KeptResult {
    let Some(out) = planned
        .changes
        .iter()
        .filter_map(|change| match change {
            Change::Forget { id } => {
                Some(crate::memory_keep::words_of(config, id).map(|words| (id, words)))
            }
            Change::Keep { .. } | Change::Correct { .. } | Change::Rekind { .. } => None,
        })
        .collect::<Option<Vec<(&String, Vec<String>)>>>()
    else {
        tracing::error!("the owner's memory file wasn't saved: what it leaves out can't be read");
        return KeptResult::Failed;
    };
    // Before anything changes: what a run is asked to keep may be what they
    // correct here.
    crate::conversation_taint::forgot(config.scheduler.owners().owner_dir());
    let says: Vec<String> = out.iter().flat_map(|(_, words)| words.clone()).collect();
    crate::said::no_yes_keeps(config, &says);
    begins();
    let applied = apply(config, store, principal, planned, now);
    let is_out = |id: &str| {
        let bare = id.strip_prefix("user/").unwrap_or(id);
        applied.is_ok() || crate::memory_keep::is_gone(config, bare)
    };
    let gone = out.into_iter().filter(|(id, _)| is_out(id));
    let out: Vec<String> = gone.flat_map(|(_, words)| words).collect();
    let went = if out.is_empty() {
        crate::said::Went::default()
    } else {
        took_out(&out)
    };
    let after = listed(store, principal, now);
    if let Err((made, error)) = applied {
        tracing::error!(%error, "a change to the owner's memory file couldn't be made, nor those after it");
        let answer = match after {
            Ok((after, _)) if version(&after) == before => return KeptResult::Failed,
            Ok((after, _)) => changed_since(&after),
            Err(result) => result,
        };
        crate::approval_board::board(config).tell_owner(if made == 0 {
            NOT_WRITTEN
        } else {
            SAVED_IN_PART
        });
        return answer;
    }
    let (kept, changed, forgotten) = planned.counts();
    match after {
        Ok((after, _)) => {
            let (text, version) = render(&after);
            let room = crate::memory_keep::PAGE_BYTES
                .saturating_sub(crate::memory_keep::sent_bytes(&text));
            KeptResult::Saved {
                messages: went.messages,
                alike: went.alike,
                unread: went.unread,
                stayed: crate::said_ops::that_fit(&went.stayed, room),
                kept,
                changed,
                forgotten,
                text,
                version,
            }
        }
        Err(result) => result,
    }
}

/// Refuses a bullet that names one of `unread`, the memories that can't be
/// read: [`plan`] would say that it isn't kept.
fn names_none_of(bullets: &[Bullet], unread: &[String]) -> Result<(), NotSaved> {
    let names = |bullet: &&Bullet| {
        let named = bullet.reference.as_ref();
        named.is_some_and(|named| unread.contains(named))
    };
    bullets.iter().find(names).map_or(Ok(()), |bullet| {
        Err(NotSaved::of(
            bullet.number,
            "it names a memory Hatchling can't read, so it can't be changed: take this one out to save the rest, and that memory stays as it is",
        ))
    })
}

/// The save's answer when it isn't applied.
fn not_saved(refusal: &NotSaved) -> KeptResult {
    KeptResult::NotSaved {
        bullet: refusal.bullet,
        reason: refusal.reason.clone(),
    }
}

/// The save's answer when `current` isn't what the document was made
/// from: the document as it is now.
fn changed_since(current: &[(String, MemoryItem)]) -> KeptResult {
    let (text, version) = render(current);
    KeptResult::ChangedSince { text, version }
}

/// Now, in Unix seconds.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Each memory by the id it's listed as, as the document lists them.
type ById = Vec<(String, MemoryItem)>;

/// The owner's memories, as the document lists them, and the ids, as listed,
/// of those that can't be read, which it doesn't: a save changes nothing of
/// them. Or the answer when the store can't be read.
fn listed(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    now: u64,
) -> Result<(ById, Vec<String>), KeptResult> {
    let recall = RECALL_TAG.parse::<Tag>().map_err(|_| KeptResult::Failed)?;
    let listed_as = |id: &MemoryId| format!("user/{id}");
    store
        .recall_by_tag_with_unread(principal, &MemoryScope::User, &recall, now)
        .map(|(items, unread)| {
            let items = items.into_iter().map(|item| (listed_as(&item.id), item));
            (items.collect(), unread.iter().map(listed_as).collect())
        })
        .map_err(|error| {
            tracing::error!(%error, "the owner's memory couldn't be read as a document");
            KeptResult::Failed
        })
}

/// Applies `planned` to the owner's memory in `store`, at `now`: each new
/// memory and correction kept as the owner's own words, each move
/// rerecorded, each removal forgotten as Forget does.
///
/// # Errors
///
/// The first write that failed, with how many changes were made before it.
fn apply(
    config: &Config,
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    planned: &Plan,
    now: u64,
) -> Result<(), (usize, String)> {
    for (made, change) in planned.changes.iter().enumerate() {
        apply_one(config, (store, principal), change, now).map_err(|error| (made, error))?;
    }
    Ok(())
}

/// Applies one `change` of [`apply`]'s.
fn apply_one(
    config: &Config,
    (store, principal): (&MemoryStore, &MemoryPrincipal),
    change: &Change,
    now: u64,
) -> Result<(), String> {
    match change {
        Change::Keep { proposal, .. } | Change::Correct { proposal, .. } => {
            let record = KeptRecord::owner_words(now);
            let at = i64::try_from(now).unwrap_or(i64::MAX);
            let kept = crate::memory_keep::keep_as(config, proposal, record, at, None)
                .map_err(|error| error.to_string())?;
            // Kept, and what it corrects still given to runs: half a change.
            if let Keeping::Replaced {
                retired: Retired::Failed,
                ..
            }
            | Keeping::Corrected {
                retired: Retired::Failed,
                ..
            } = kept
            {
                return Err(String::from("what a memory corrects is still recalled"));
            }
        }
        Change::Rekind { id, kind } => {
            let bare = bare_id(id)?;
            let item = store
                .recall(principal, &MemoryScope::User, &bare, now)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| String::from("a memory to move is gone"))?;
            let record = item
                .record
                .clone()
                .ok_or_else(|| String::from("a memory to move has no record"))?;
            let moved = KeptRecord {
                kind: Some(*kind),
                ..record
            };
            match store
                .rerecord(principal, &MemoryScope::User, &item, moved)
                .map_err(|error| error.to_string())?
            {
                hatchling_memory::Rewrite::Done => {}
                hatchling_memory::Rewrite::Changed | hatchling_memory::Rewrite::Gone => {
                    return Err(String::from("a memory to move changed meanwhile"));
                }
            }
        }
        Change::Forget { id } => {
            let forgot = crate::memory_keep::handle_kept_op(
                config,
                &hatchling_core::ui::KeptOp::Forget { id: id.clone() },
            );
            if !matches!(forgot, KeptResult::Forgotten { .. } | KeptResult::NotFound) {
                return Err(String::from("a memory to forget wasn't forgotten"));
            }
        }
    }
    Ok(())
}

/// The memory id of `listed`, `user/<id>`.
fn bare_id(listed: &str) -> Result<MemoryId, String> {
    listed
        .strip_prefix("user/")
        .and_then(|bare| bare.parse().ok())
        .ok_or_else(|| String::from("a memory's reference isn't the owner's"))
}

impl Plan {
    /// The words each new memory and correction keeps, by bullet: what's
    /// checked before anything is written.
    fn kept_words(&self) -> impl Iterator<Item = (u32, &str)> {
        self.changes.iter().filter_map(|change| match change {
            Change::Keep { bullet, proposal } | Change::Correct { bullet, proposal } => {
                Some((*bullet, proposal.content.as_str()))
            }
            Change::Rekind { .. } | Change::Forget { .. } => None,
        })
    }
}

#[cfg(test)]
#[path = "memory_document_tests.rs"]
mod tests;
