//! A script the agent proposes for a schedule (WO-079): taken out of its
//! computer once, checked, and put to the owner whole.
//!
//! Only a chat asks, as only a chat has a computer: a scheduled run, a
//! hook's and a subagent hear that. The card says when the script runs, what
//! it may do at most, what can't be promised and what the chat had read from
//! outside before it asked, all in the broker's words. The script is on it
//! whole, line by line. What the owner says yes to is that copy.

use hatchling_core::ScheduleResult;
use hatchling_core::ui::{ConfirmationField, FieldSource};
use hatchling_scheduler::{Schedule, ScheduledScript, Timestamp};
use hatchling_vault::OpensStores;

use crate::approval_board::{ScriptAsk, board};
use crate::approved_script::{ProposedScript, two_alphabets};
use crate::room_ops::Rooms;
use crate::schedule_proposals::{Asked, timed, told, unasked};
use crate::{Config, SealedScheduleStore};

/// The longest a script's name may be, in bytes: one line on the card.
const NAME_BYTES: usize = 200;

/// What a script may do at most: on every card, in the same words.
pub(crate) const MAY_DO: &str = "It runs by itself at that time, with nobody there and no AI reading along, for two minutes at most. It has the agent's computer to itself: no internet, and Hatchling gives it none of your passwords or keys. It can read, change and delete the files there, with whatever is in the ones you gave the agent. What it prints is posted in your chat, 8 KiB at most.";

/// What the yes can't promise: on every card, in the same words.
pub(crate) const GAP: &str = "It reads the files in the agent's computer as they are that day, and can run code it finds in them. The agent can change those files.";

/// What becomes of the file it was taken from: on every card.
pub(crate) const COPY: &str = "What you see below is what runs. If the agent changes its file later, this copy still runs, and you're told. If a script of the same file is on your schedule when you say yes, this one takes its place.";

/// How many lines the card names that have letters to look at.
const LINES_NAMED: usize = 12;

/// Puts the script in the file at `path` to the owner, to run as `timing`
/// says, called `name`, for session task `asking` in a session configured by
/// `config`, whose owner's schedules `key` opens: what the agent is told.
/// `rooms` has the agent's computer, and `before` is what the run had read
/// from outside until now.
pub(crate) fn propose(
    (config, key): (&Config, &dyn OpensStores),
    asking: &str,
    timing: (&str, &str),
    (name, path): (&str, &str),
    before: Option<&str>,
    rooms: Option<&dyn Rooms>,
) -> ScheduleResult {
    let zone = hatchling_scheduler::system_zone().unwrap_or_else(|| String::from("UTC"));
    let now = Timestamp::now();
    propose_at(
        (config, key),
        asking,
        timing,
        (name, path),
        before,
        rooms,
        (now, &zone),
    )
}

/// [`propose`], at the time and on the clock of the zone `clock` has.
fn propose_at(
    (config, key): (&Config, &dyn OpensStores),
    asking: &str,
    timing: (&str, &str),
    (name, path): (&str, &str),
    before: Option<&str>,
    rooms: Option<&dyn Rooms>,
    clock: (Timestamp, &str),
) -> ScheduleResult {
    if !crate::room_ops::attended(config) {
        return unasked("only a chat with the owner can ask for a script on a schedule");
    }
    let Some(rooms) = rooms else {
        return unasked("there's no computer here to run a script in");
    };
    if !crate::schedule_proposals::posts(config) {
        return ScheduleResult::Denied;
    }
    let name = match named(name) {
        Ok(name) => name,
        Err(reason) => return unasked(reason),
    };
    let Asked { when, words } = match timed(timing, clock) {
        Ok(asked) => asked,
        Err(reason) => return unasked(&reason),
    };
    let script = match taken(rooms, path) {
        Ok(script) => script,
        Err(reason) => return unasked(&reason),
    };
    let replaced = SealedScheduleStore::new(&config.scheduler.owners().root, key)
        .scripts_of_file(script.path())
        .unwrap_or_else(|error| {
            // The card says what a yes does to one there, whichever it is.
            tracing::error!(%error, "a script already on the schedule couldn't be looked for");
            Vec::new()
        });
    let reads = crate::chat_picks::shown(config, key);
    let ask = ScriptAsk {
        script: &script,
        when: &when,
        words: &words,
        name,
        before,
        reads: reads.as_deref(),
        replaced: &replaced,
    };
    told(
        board(config).propose_script(&ask, asking, clock.0.as_second()),
        words.clone(),
    )
}

/// What a yes to another script of `old`'s file replaces, on the clock of
/// this machine's zone.
fn replaces(old: &Schedule) -> String {
    let approved = old.script.as_ref().map_or(0, |script| script.approved_at);
    let on = hatchling_scheduler::system_zone()
        .and_then(|zone| hatchling_scheduler::local_time(approved, &zone))
        .map_or_else(|| String::from("before"), |at| format!("on {at}"));
    let runs = crate::schedule_cli::describe(&old.when);
    let mut words = runs.chars();
    let runs: String = words
        .next()
        .into_iter()
        .flat_map(char::to_lowercase)
        .chain(words)
        .collect();
    let stopped = old.script.as_ref().is_some_and(ScheduledScript::stopped);
    let now = if stopped { ", and is stopped now" } else { "" };
    format!("This replaces the one you approved {on}, which runs {runs}{now}.")
}

/// Whether the owner can be shown `text` as it is, on one line: what they're
/// told in the broker's words has it.
fn on_a_line(text: &str) -> bool {
    !text.contains(|c| c == '\t' || crate::approved_script::unshown(c))
}

/// `name`, trimmed, when the owner can be shown it on one line.
fn named(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() || name.len() > NAME_BYTES || !on_a_line(name) {
        return Err(
            "for a script, the task is what the owner will know it by: one line, at most 200 bytes, with no hidden characters",
        );
    }
    Ok(name)
}

/// The script in the file at `path`, taken out of the agent's computer, once.
fn taken(rooms: &dyn Rooms, path: &str) -> Result<ProposedScript, String> {
    let placed = crate::room_ops::placed(path);
    hatchling_core::room::check_take(&placed, 0).map_err(String::from)?;
    // One file has one path here, so a second script of it replaces the
    // first whatever it was called.
    let plain = |path: &str| {
        path.split('/')
            .skip(1)
            .all(|step| hatchling_core::room::is_name(step.as_bytes()))
    };
    if !plain(&placed) {
        return Err(String::from(
            "name the script's file by its plain path: no `.`, `..` or empty step in it",
        ));
    }
    if !on_a_line(&placed) {
        return Err(String::from(
            "the owner is shown the script's path: rename the file, so it's one line with no hidden characters",
        ));
    }
    if two_alphabets(&placed) {
        // Another file than the one its owner reads, which would be on the
        // schedule beside that one, and not in its place.
        return Err(String::from(
            "the script's path has a word with plain letters and one that may be taken for a plain letter: rename the file, so each word is in one alphabet",
        ));
    }
    ProposedScript::read(&placed, rooms.take(&placed)?)
}

/// What's said of `lines`, those of a script with letters that may be taken
/// for plain ones: it may be somebody's language, and the owner is to look.
/// Of many the first [`LINES_NAMED`] are named: the app marks each letter in
/// the script itself, so none is out of sight.
fn other_letters(lines: &[usize]) -> Option<String> {
    let named: Vec<String> = lines
        .iter()
        .take(LINES_NAMED)
        .map(usize::to_string)
        .collect();
    let which = match (named.as_slice(), lines.len().saturating_sub(named.len())) {
        ([], _) => return None,
        ([one], 0) => format!("Line {one} has"),
        (many, 0) => format!("Lines {} have", many.join(", ")),
        (many, more) => format!("Lines {} and {more} more have", many.join(", ")),
    };
    Some(format!(
        "{which} letters that aren't plain ones, and some letters look like those. A word there may not be the one it looks like."
    ))
}

/// What's said of a file whose path has such letters.
const PATH_LETTERS: &str = "The path of its file has letters that aren't plain ones, and some letters look like those. It may not be the file it looks like.";

/// The card's fields for `ask`: the broker's own first, then what the agent
/// calls it, and its script, whole.
pub(crate) fn fields(ask: &ScriptAsk<'_>) -> Vec<ConfirmationField> {
    let field = |label: &str, value: &str, source: FieldSource| ConfirmationField {
        label: label.to_owned(),
        value: value.to_owned(),
        source,
        code: false,
    };
    let broker = |label: &str, value: &str| field(label, value, FieldSource::Broker);
    let mut fields = vec![
        broker("When", ask.words),
        broker("What it may do", MAY_DO),
        broker("What can't be promised", GAP),
        broker("The copy you approve", COPY),
    ];
    for old in ask.replaced {
        fields.push(broker("Already on your schedule", &replaces(old)));
    }
    if let Some(before) = ask.before {
        fields.push(broker("Before it asked", before));
    }
    if let Some(reads) = ask.reads {
        fields.push(broker(crate::approval_board::ALSO_READS, reads));
    }
    if let Some(letters) = other_letters(&ask.script.look_alikes()) {
        fields.push(broker("Letters to look at", &letters));
    }
    if ask.script.path_looks_alike() {
        fields.push(broker("Letters in its path", PATH_LETTERS));
    }
    fields.push(field(
        "What the agent calls it",
        ask.name,
        FieldSource::Agent,
    ));
    fields.push(field("Its file", ask.script.path(), FieldSource::Agent));
    let lines = match ask.script.lines() {
        1 => String::from("The script, all of it: 1 line"),
        lines => format!("The script, all of it: {lines} lines"),
    };
    fields.push(ConfirmationField {
        code: true,
        ..field(&lines, ask.script.text(), FieldSource::Agent)
    });
    fields
}

#[cfg(test)]
#[path = "script_proposal_tests.rs"]
mod tests;
