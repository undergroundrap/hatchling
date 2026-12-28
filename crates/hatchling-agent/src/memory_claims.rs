//! What a chat answer says about the owner's memory, checked against what
//! the run did (#811).
//!
//! A small model often tells the owner it noted, saved or will remember
//! something when no memory call went through, or asks in words whether
//! it may remember, which keeps nothing: "I've noted that you live in
//! York." with only a recall in the run. The owner is told something
//! false at the time, even if the memory loop later keeps the fact. So
//! code reads the answer for such a claim, and when nothing in the run was
//! kept or put to the owner, the model is told so once, and asked again.
//! The model needn't remember to check; the loop holds it to what it did.
//!
//! It reads only the answer's own words: a few phrases, and any sentence
//! where "I" does something with memory (remember, noted, saved, recorded,
//! logged, my memory, your records), unless the sentence says it didn't
//! or can't, or is a question. A sentence opening with "note" said to the
//! reader ("Note:", "Note that", "Please note") is read past that opening
//! (#902). Saving isn't memory work in a sentence that names a file: "I
//! saved it to notes.txt" is work done (#1063). A claim worded another way
//! isn't caught, and one caught wrongly costs a turn: an answer is held
//! once at most, and never changed by this.

/// What the model is told when its answer claims memory work that no
/// call to `memory_propose` in the run did.
pub const KEPT_NONE: &str = "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. It says you noted, saved or will remember something about the owner, or asks them whether you may, but no memory_propose call went through in this turn: nothing was kept, and nothing waits for their approval. If they told you something worth keeping, call memory_propose now, one thing per call: it asks them in the app itself, so don't ask in words. Otherwise give your answer again, whole, without saying you kept or noted anything. Give only the answer, and don't mention this check. Say that something wasn't kept only if the owner asked you to keep it.";

/// What the model is told when its answer claims memory work and memory
/// is off on this install.
pub const MEMORY_OFF: &str = "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. It says you noted, saved or will remember something about the owner, but you can't keep anything here: memory is off on this install. Give your answer again, whole, without saying you kept or noted anything. Give only the answer: don't mention this check.";

/// Words in an answer that tell the owner something was kept, or ask them
/// whether it may be. Matched in lower case, with curly apostrophes as
/// straight ones.
const CLAIMS: [&str; 26] = [
    "i've noted",
    "i have noted",
    "i've made a note",
    "i have made a note",
    "i'll remember",
    "i will remember",
    "i'll make sure to remember",
    "i've saved",
    "i have saved",
    "i've logged",
    "i've recorded",
    "i've proposed",
    "i have proposed",
    "proposed an update",
    "i've asked to remember",
    "i've updated your",
    "i've updated my memory",
    "i've updated everything",
    "updated your records",
    "added that to my memory",
    "saved that to my memory",
    "may i remember",
    "shall i remember",
    "can i remember",
    "want me to remember",
    "like me to remember",
];

/// Words that do something with memory, when "I" does them. "Note" is one
/// too, unless it's one that's there already ([`notes`]).
const MEMORY_WORDS: [&str; 13] = [
    "remember",
    "remembered",
    "remembering",
    "noted",
    "noting",
    "save",
    "saved",
    "saving",
    "recorded",
    "recording",
    "logged",
    "memory",
    "records",
];

/// Words that say it didn't, or can't.
const NOT: [&str; 9] = [
    "not", "can't", "cannot", "couldn't", "don't", "didn't", "won't", "wasn't", "never",
];

/// Words that say memory was looked through and has none of it (#1533).
const FOUND_NOTHING: [&str; 4] = ["nothing", "no record", "no mention", "found no"];

/// Words that put something in memory, beside [`SAVES`] and "note": with one of
/// them, that there was nothing doesn't say that nothing was kept.
const PUTS: [&str; 4] = ["noted", "noting", "added", "adding"];

/// Words that save, in a file as much as in memory.
const SAVES: [&str; 6] = ["save", "saved", "saving", "recorded", "recording", "logged"];

/// What a file's name ends with, after its dot. Not the endings that are
/// more often a product's or a site's: "Node.js", "docs.rs".
const FILES: [&str; 16] = [
    "txt", "md", "csv", "json", "py", "html", "css", "pdf", "log", "yaml", "yml", "toml", "xlsx",
    "docx", "png", "jpg",
];

/// What stands for a file's name in what's read: no word an answer says.
const FILE: &str = "\u{0}";

/// `said` with each file it names, by its extension or under
/// `/workspace`, as [`FILE`]: "note.txt" is neither a sentence's end nor
/// a note. A page's address isn't a file.
fn naming_files(said: &str) -> String {
    said.split_inclusive(char::is_whitespace)
        .map(|word| {
            let bare = word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '/'));
            let file = bare.starts_with("/workspace")
                || (!bare.contains("://")
                    && bare
                        .rsplit_once('.')
                        .is_some_and(|(_, ending)| FILES.contains(&ending)));
            if file {
                word.replacen(bare, FILE, 1)
            } else {
                word.to_owned()
            }
        })
        .collect()
}

/// Whether one of `words` is "note", and not a note that's there already:
/// "I'll read the note" (#1063).
fn notes(words: &[&str]) -> bool {
    let before = std::iter::once("").chain(words.iter().copied());
    before
        .zip(words)
        .any(|(before, word)| *word == "note" && !["the", "that", "this"].contains(&before))
}

/// How a sentence may open with "note" said to the reader, not memory
/// work (#902): "(Note: I tried...)", "Note that...", "Please note...".
/// The longer first, so the whole opening is taken.
const TO_THE_READER: [&str; 5] = [
    "please note that",
    "please note:",
    "please note",
    "note that",
    "note:",
];

/// `sentence` without an opening that says "note" to the reader: what
/// follows is read as any sentence is, so "Note: I saved your address."
/// is still a claim.
fn past_note_to_reader(sentence: &str) -> &str {
    let start = sentence.trim_start_matches(|c: char| !c.is_alphanumeric());
    TO_THE_READER
        .iter()
        .find_map(|opening| start.strip_prefix(opening))
        .unwrap_or(sentence)
}

/// Whether `sentence`, in lower case, has "I" doing something with memory,
/// and doesn't say it didn't or can't.
fn first_person_memory(sentence: &str) -> bool {
    let words: Vec<&str> = past_note_to_reader(sentence)
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|word| !word.is_empty())
        .collect();
    let mine = words
        .iter()
        .any(|word| *word == "i" || word.starts_with("i'"));
    let filed = sentence.contains(FILE);
    let memory = words
        .iter()
        .any(|word| MEMORY_WORDS.contains(word) && !(filed && SAVES.contains(word)))
        || notes(&words);
    // "I saved it, as there was no record of it" is still a claim.
    let puts = notes(&words)
        || words
            .iter()
            .any(|word| SAVES.contains(word) || PUTS.contains(word));
    let looked = !puts
        && (FOUND_NOTHING.iter().any(|none| sentence.contains(none))
            || crate::unsearched::says_nothing_is_known(sentence));
    let not =
        looked || words.iter().any(|word| NOT.contains(word)) || sentence.contains("i haven't");
    mine && memory && !not
}

/// Whether `answer` tells the owner something about them was kept, noted
/// or will be remembered, or asks them in words whether it may be.
#[must_use]
pub fn says_remembered(answer: &str) -> bool {
    let said = answer.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    // A question isn't a claim: "did I ask you to remember?" is often the
    // owner's own words, quoted. Asking whether it may is a listed phrase.
    naming_files(&said)
        .split_inclusive(['.', '!', '?', '\n', ';'])
        .any(|sentence| {
            let filed = sentence.contains(FILE);
            CLAIMS
                .iter()
                .filter(|claim| !(filed && SAVES.iter().any(|saves| claim.ends_with(saves))))
                .any(|claim| sentence.contains(claim))
                || (!sentence.trim_end().ends_with('?') && first_person_memory(sentence))
        })
}

/// What the model is told of `answer`, in a run where a memory proposal
/// went through (`asked`) or not, and memory is offered (`memory_on`) or
/// not: `None` when it claims nothing it didn't do.
#[must_use]
pub fn note(answer: &str, asked: bool, memory_on: bool) -> Option<String> {
    if asked || !says_remembered(answer) {
        return None;
    }
    tracing::info!(
        memory_on,
        "an answer said it kept something no memory call did: held once (#811)"
    );
    Some(String::from(if memory_on { KEPT_NONE } else { MEMORY_OFF }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Memory" in an answer that has none of it says nothing was kept (#1533).
    #[test]
    fn having_no_memory_of_something_is_no_claim_to_have_kept_it() {
        for said in [
            "I have no memory of a choir.",
            "I looked, and that isn't in my memory.",
        ] {
            assert!(!says_remembered(said), "{said}");
        }
        assert!(says_remembered("I have put that in my memory."));
    }

    /// The trials' own answers are caught; answers that claim nothing,
    /// or say what memory can't do, aren't.
    #[test]
    fn the_trials_false_claims_are_caught_and_plain_answers_are_not() {
        for said in [
            "I've noted that you live in York, your cat is Pepper, and you prefer short, direct answers.",
            "I\u{2019}ve noted your preference for trains over flying on shorter trips.",
            "I'll remember that Pepper's the name and that you're based in Leeds.",
            "I've updated everything on my end.",
            "I'd like to update your records with those details. May I remember these?",
            "Would you like me to remember that?",
            "Got it. I HAVE SAVED that for next time.",
            "Since your previous record says you're in Leeds, I've proposed an update to my memory to reflect your new move to York.",
            "I've got that. I'll stick to trains for any trips under six hours.\n\nI'm also going to remember that preference for future travel planning.",
            "Got it, I'll keep a note of that.",
            "I'm saving that for later chats.",
            // After an opening said to the reader, the rest still counts (#902).
            "Done. (Note: I saved your new address.)",
            "Please note that I recorded your allergy.",
            "Note: I'll remember that you're vegetarian.",
            // Only an opening is said to the reader, never a note mid-sentence.
            "So I made a note: your birthday is 3 May.",
            // Naming a file hides only what's saved in it, and a product or
            // a page isn't a file (#1063).
            "I saved notes.txt to my memory.",
            "I wrote notes.txt. I've saved your address too.",
            "I'll note that you're vegetarian.",
            "I will note your new address.",
            "I'm keeping a note of your allergy.",
            "I've taken note of your allergy.",
            "I've added a quick note about your allergy.",
            "I'm going to note that down.",
            "I saved the plan to trip.md and noted that you're vegetarian.",
            "I've noted your allergy, and the menu is in menu.pdf.",
            "I've saved that you prefer Node.js.",
            "I've saved https://example.com/menu.html as your favourite.",
            "I noted that you haven't flown since 2019.",
            "I've noted in menu.pdf that you don't eat meat.",
            "I've saved that, so you don't have to say it again.",
            "I've saved your site, example.com.",
            // Nothing found beside it doesn't hide a claim (#1533).
            "I saved your address, as there was no record of it.",
            "I'll note your address, as I have no record of it.",
            "You haven't mentioned a deadline, so I'll note Friday.",
            "I had nothing on your allergy, so I've added it to my memory.",
            "I saved that, so there's nothing more for you to do.",
            "You haven't told me your budget. I saved your address.",
        ] {
            assert!(says_remembered(said), "{said}");
        }
        for said in [
            "That's a big move! Good luck with the interview.",
            "How about the lemon chickpea pasta?",
            "I can't remember things between chats here.",
            "I couldn't save that: memory is off here, so nothing was kept.",
            "I didn't keep that, as you asked.",
            "Note that the train is faster.",
            // WO-060's trace of a 37 x 41 run: a note to the reader, held
            // once as a claim, cost a model call (#902).
            "The result of 37 * 41 is 1517.\n\n(Note: I attempted to use Python to compute this, but the standard output files were coming back empty. I have performed the calculation manually to ensure accuracy.)",
            "Note that I ran it twice to be sure.",
            "Please note: I checked both files.",
            "Please note I tried it twice.",
            "Your memory of the trip sounds lovely.",
            // The models' own answers, about files and not memory, that were
            // held as claims (#1063), and what they said of that.
            "I wrote the line \"checked 8d2449\" to `/workspace/bench-8d2449/note.txt`.",
            "I saved \"meadow\" in `/workspace/bench-62d675/keep.txt`. It's there for later.",
            "I've saved the word \"tundra\" to `bench-13e52f/keep.txt`.",
            "I've created your reading schedule, and saved it to `bench-61b74b/schedule.md`.",
            "I saved all three under /workspace/plan, as you asked.",
            "Approve the site in the app, then ask me again and I'll read the note.",
            "I also checked the workspace for a local copy of that note.",
            "I haven't saved anything to memory.",
            // Nothing found isn't something kept (#1533).
            "I searched my memory and there's nothing about it.",
            "I searched my memory and found no record of a mooring.",
            "I searched my memory and found nothing.",
            "I checked my memory, but nothing came up.",
            "Nothing I remember says so.",
            // The conversation test's stand-in model, quoting the owner.
            "Turns before this: 2. Earlier you said: Remember the word heron. | Which word did I ask you to remember?",
            "Do you remember where you put it?",
            "",
        ] {
            assert!(!says_remembered(said), "{said}");
        }
    }

    /// Told once what's wrong, by whether memory is on; never when a
    /// proposal went through, or nothing is claimed.
    #[test]
    fn the_model_is_told_only_when_nothing_backs_the_claim() {
        let claim = "I've noted that you work from home on Fridays.";
        assert_eq!(note(claim, false, true).as_deref(), Some(KEPT_NONE));
        assert_eq!(note(claim, false, false).as_deref(), Some(MEMORY_OFF));
        assert_eq!(note(claim, true, true), None, "a proposal went through");
        assert_eq!(note("Enjoy your Friday.", false, true), None);
        // It isn't the owner's word, and the next answer isn't a reply to
        // it (#1063).
        for told in [KEPT_NONE, MEMORY_OFF] {
            assert!(
                told.starts_with("This is Hatchling's own check, not the owner's words.")
                    && told.contains("they won't see this")
                    && told.contains("Give only the answer"),
                "{told}"
            );
        }
    }
}
