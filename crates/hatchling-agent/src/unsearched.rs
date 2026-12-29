//! A chat answer that says the agent has no record of something, in a run
//! that never searched for it.
//!
//! A run is given an index of the owner's memory and what best matches the
//! request. What they said in passing, in this chat or another, isn't in it,
//! nor what the agent answered in another: `memory_search` finds that, and its description says to search before
//! saying it isn't known. Small models answer "I don't have any record of
//! that" all the same, of something the owner told them that morning. So code
//! reads the answer for it, and when nothing was searched in the run, the
//! model is told so once, and asked again.
//!
//! It reads only the answer's own words, by a few phrases in English. One
//! worded another way isn't caught, and one caught wrongly costs a turn or two:
//! an answer is held once at most, and stands if no other comes.

/// What the model is told when its answer says it has no record of something
/// and it hasn't searched.
pub const SEARCH_FIRST: &str = "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. It says you don't know something, or have no record of it, but you haven't searched in this turn: what you were given is only part of what they told you. Call memory_search now, with a name or a word of what it's about: it also finds messages they wrote earlier, and what you answered to one in another chat. Then give your whole answer again, with what the search gives. If it gives nothing on it, or it's nothing they could have told you, give the same answer again, whole. Give only the answer, and don't mention this check.";

/// Words that say the agent has nothing on something. Matched in lower case,
/// once [`plain`] has made the ways of saying "not" one.
const NOTHING: [&str; 40] = [
    "i don't have any record",
    "i don't have a record",
    "on record where",
    "i don't see a record of",
    "i don't see any record",
    "i can't find a record",
    "i can't find any record",
    "i can't find anything about",
    "i can't find any mention",
    "i have no record",
    "i have no information",
    "i have no memory of",
    "i don't have any memory",
    "i don't have any information",
    "i don't have information",
    "i don't have that information",
    "i don't have any details",
    "i don't have any notes",
    "nothing in my memory",
    "nothing in what i remember",
    "nothing i remember",
    "isn't in my memory",
    "not in my memory",
    "i don't remember",
    "i don't recall",
    "i don't know your",
    "i don't know who",
    "i don't know what you",
    "i don't know when you",
    "i don't know where you",
    "you haven't told me",
    "you haven't mentioned",
    "you haven't said",
    "you didn't mention",
    "you didn't tell me",
    "you never told me",
    "you never mentioned",
    "you've never told me",
    "i never gave you",
    "i never suggested",
];

/// `said` in lower case, with straight apostrophes and "not" drawn to the word
/// before it, as in most answers.
fn plain(said: &str) -> String {
    let said = said.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    [
        ("do not ", "don't "),
        ("did not ", "didn't "),
        ("have not ", "haven't "),
        ("is not ", "isn't "),
        ("cannot ", "can't "),
        ("couldn't ", "can't "),
        ("could not ", "can't "),
        ("you have never ", "you've never "),
        // Their words aren't clear: asking them does more than a search.
        ("what you mean", "what it means"),
        ("actually ", ""),
        ("currently ", ""),
    ]
    .into_iter()
    .fold(said, |said, (apart, drawn)| said.replace(apart, drawn))
}

/// Whether `answer` tells the owner that the agent has nothing on something.
#[must_use]
pub fn says_nothing_is_known(answer: &str) -> bool {
    let said = plain(answer);
    NOTHING.iter().any(|nothing| said.contains(nothing))
}

/// What the model is told of `answer`, in a run that `searched` or didn't,
/// where the search is offered (`memory_on`) or not: `None` when it may stand.
#[must_use]
pub fn note(answer: &str, searched: bool, memory_on: bool) -> Option<String> {
    if searched || !memory_on || !says_nothing_is_known(answer) {
        return None;
    }
    tracing::info!("an answer said nothing is known, and nothing was searched: held once");
    Some(String::from(SEARCH_FIRST))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a small model answered on 2026-12-28 of things the owner had
    /// written in another chat, and ways of saying it like those: each is seen
    /// by one phrase alone, and each phrase sees one.
    #[test]
    fn an_answer_that_says_nothing_is_known_is_seen() {
        let answers = [
            "I don't have any record of a boat.",
            "I don't have a record of having picked one.",
            "I don't have a response on record where I named it.",
            "I don't see a record of having chosen one.",
            "I don't see any record of it.",
            "I couldn't find a record of it.",
            "I could not find any record of that.",
            "I can't find anything about a choir.",
            "I cannot find any mention of a choir.",
            "I have no record of a choir.",
            "I have no information on that.",
            "I have no memory of a choir.",
            "I don't have any memory of that.",
            "I don't have any information about Ingrid.",
            "I don't currently have information about your boathouse.",
            "I don't have that information.",
            "I don't have any details on your mooring.",
            "I don't have any notes on that.",
            "There's nothing in my memory on that.",
            "Hm. Nothing in what I remember mentions it.",
            "Nothing I remember says so.",
            "That is not in my memory.",
            "It's not in my memory.",
            "I don't actually remember that.",
            "I do not recall a choir.",
            "I don't know your budget.",
            "I don't know who Ingrid is.",
            "I don't know what you pay for it.",
            "I don't know when you water it.",
            "I don't know where you moor it.",
            "You haven\u{2019}t told me your budget, so I took 100.",
            "You haven't mentioned one.",
            "You have not said which.",
            "You didn't mention a name.",
            "You did not tell me.",
            "You never told me.",
            "You never mentioned it.",
            "You have never told me that.",
            "I never gave you a number for tulip bulbs.",
            "I never suggested a name.",
        ];
        for said in answers {
            let by = NOTHING.iter().filter(|one| plain(said).contains(*one));
            assert_eq!(by.count(), 1, "{said}");
            assert!(says_nothing_is_known(said), "{said}");
        }
        for one in NOTHING {
            assert!(
                answers.iter().any(|said| plain(said).contains(one)),
                "{one}"
            );
        }
        assert!(says_nothing_is_known(
            "Sorry! I DON'T HAVE ANY RECORD of it."
        ));
    }

    /// Answers that know something, or whose "don't" is about something else.
    #[test]
    fn an_answer_about_something_else_is_left_alone() {
        for said in [
            "You pay 340 a year for your mooring.",
            "The record shows 340 a year.",
            "I don't think rain is likely tomorrow.",
            "Don't forget to water the greenhouse.",
            "If you don't remember your password, reset it on the sign-in page.",
            "If you don't know your blood type, ask your doctor.",
            "I don't see a record for www in your DNS settings.",
            "The log has no record of that request.",
            "I don't know what you mean by the third one.",
            "Dear Ingrid, I haven't shared this with the others yet.",
            "Nothing in memory leaks: the buffer is freed.",
        ] {
            assert!(!says_nothing_is_known(said), "{said}");
        }
    }

    /// It's held only when a search could still find it: one is offered, and
    /// none was made.
    #[test]
    fn it_is_held_only_when_a_search_is_offered_and_none_was_made() {
        let unknown = "I don't have any record of that.";
        assert_eq!(note(unknown, false, true).as_deref(), Some(SEARCH_FIRST));
        assert_eq!(note(unknown, true, true), None);
        assert_eq!(note(unknown, false, false), None);
        assert_eq!(note("It's 340.", false, true), None);
        assert!(SEARCH_FIRST.starts_with("This is Hatchling's own check, not the owner's words."));
        assert!(SEARCH_FIRST.contains("whole") && SEARCH_FIRST.contains("Give only the answer"));
    }
}
