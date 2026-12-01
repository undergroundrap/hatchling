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
//! (#902). A claim worded another way isn't caught, and one caught
//! wrongly costs a turn: an answer is held once at most, and never changed
//! by this.

/// What the model is told when its answer claims memory work that no
/// call to `memory_propose` in the run did.
pub const KEPT_NONE: &str = "Your answer says you noted, saved or will remember something about the owner, or asks them whether you may, but no memory_propose call went through in this turn: nothing was kept, and nothing waits for their approval. If they told you something worth keeping, call memory_propose now, one thing per call: it asks them in the app itself, so don't ask in words. Otherwise give your answer again without saying you kept or noted anything.";

/// What the model is told when its answer claims memory work and memory
/// is off on this install.
pub const MEMORY_OFF: &str = "Your answer says you noted, saved or will remember something about the owner, but you can't keep anything here: memory is off on this install. Give your answer again without saying you kept or noted anything.";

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

/// Words that do something with memory, when "I" does them.
const MEMORY_WORDS: [&str; 14] = [
    "remember",
    "remembered",
    "remembering",
    "note",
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
    let memory = words.iter().any(|word| MEMORY_WORDS.contains(word));
    let not = words.iter().any(|word| NOT.contains(word));
    mine && memory && !not
}

/// Whether `answer` tells the owner something about them was kept, noted
/// or will be remembered, or asks them in words whether it may be.
#[must_use]
pub fn says_remembered(answer: &str) -> bool {
    let said = answer.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    // A question isn't a claim: "did I ask you to remember?" is often the
    // owner's own words, quoted. Asking whether it may is a listed phrase.
    CLAIMS.iter().any(|claim| said.contains(claim))
        || said
            .split_inclusive(['.', '!', '?', '\n', ';'])
            .filter(|sentence| !sentence.trim_end().ends_with('?'))
            .any(first_person_memory)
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
    }
}
