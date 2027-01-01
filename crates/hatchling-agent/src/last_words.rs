//! What a run close to a limit is told on its last turn, by who hears it.
//!
//! The turn offers no tools, and what the model says in it is the run's
//! answer. In a chat its person is there, and can ask for the rest. A run
//! with nobody there (a schedule's, a hook's, a follow-up's) can't be asked
//! anything, so it says first what whoever goes on would need. A subagent's
//! answer goes to its parent, which can't send it back to work.

use crate::Config;
use crate::cell::{LAST_STEP, OUT_OF_ROOM, OUT_OF_TIME, OUT_OF_TOKENS, REPEATED};

/// What a run is told at each of its limits.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LastWords {
    /// Its time is nearly up.
    pub(crate) time: String,
    /// Its next call would cross its token budget.
    pub(crate) tokens: String,
    /// Its next request wouldn't fit the model's window.
    pub(crate) room: String,
    /// Its steps are used up.
    pub(crate) step: String,
    /// It kept making calls that fail the same way.
    pub(crate) repeated: String,
}

/// What the run `config` is for is told at its limits: by whether the broker
/// says it's a chat's, a subagent's, or neither, with nobody there.
pub(crate) fn of(config: &Config) -> LastWords {
    if config.run_chat {
        LastWords {
            time: String::from(OUT_OF_TIME),
            tokens: String::from(OUT_OF_TOKENS),
            room: String::from(OUT_OF_ROOM),
            step: String::from(LAST_STEP),
            repeated: String::from(REPEATED),
        }
    } else if config.run_subagent {
        LastWords {
            time: to_a_parent(OUT_OF_TIME),
            tokens: to_a_parent(OUT_OF_TOKENS),
            room: to_a_parent(OUT_OF_ROOM),
            step: to_a_parent(LAST_STEP),
            repeated: to_a_parent(REPEATED),
        }
    } else {
        LastWords {
            time: to_nobody(OUT_OF_TIME, "that you ran out of time before you finished"),
            tokens: to_nobody(
                OUT_OF_TOKENS,
                "that you reached this run's budget before you finished",
            ),
            room: to_nobody(OUT_OF_ROOM, "that you ran out of room before you finished"),
            step: to_nobody(LAST_STEP, "that you ran out of steps before you finished"),
            repeated: to_nobody(
                REPEATED,
                "what you were trying to do and the error that stopped you",
            ),
        }
    }
}

/// A chat's `words` without the offer to go on: a subagent ends with its
/// report, and its parent has no way to ask it for more.
fn to_a_parent(words: &str) -> String {
    before(words, " They can ask you to go on").to_owned()
}

/// A chat's `words` up to what to say, then what to say with nobody there:
/// what's done and what's left first, then `why` the run ends and what it
/// found. Nothing says that a later run reads it.
fn to_nobody(words: &str, why: &str) -> String {
    format!(
        "{} Nobody is there to answer you. Say first what is done, then what is left to do, so that whoever goes on with the work can begin there. After that, say plainly {why}, and what you found. Keep the whole answer under 3,000 characters.",
        before(words, " Tell the person")
    )
}

/// What stands in `words` before `mark`: all of them without one.
fn before<'w>(words: &'w str, mark: &str) -> &'w str {
    words.split_once(mark).map_or(words, |(first, _)| first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The five, in one order.
    fn all(words: &LastWords) -> [&str; 5] {
        [
            &words.time,
            &words.tokens,
            &words.room,
            &words.step,
            &words.repeated,
        ]
    }

    /// What a run is told, by what the broker says of it in its cell's
    /// environment.
    fn told(says: &[(&str, &str)]) -> LastWords {
        let vars = [
            ("HATCHLING_CELL_ID", "cell-01"),
            ("HATCHLING_BROKER_SOCKET", "/run/hatchling/broker.sock"),
            ("HATCHLING_BROKER_UID", "1000"),
        ];
        let config = Config::parse(|name| {
            vars.iter()
                .chain(says)
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        });
        of(&config.unwrap())
    }

    const CHAT: (&str, &str) = ("HATCHLING_RUN_CHAT", "1");
    const SUBAGENT: (&str, &str) = ("HATCHLING_RUN_SUBAGENT", "1");

    /// A chat's run is told what it always was, to the byte.
    #[test]
    fn a_chats_last_words_are_as_they_were() {
        let words = told(&[CHAT]);
        assert_eq!(
            all(&words),
            [
                "Your time is nearly up: Hatchling ends this run in a moment, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you ran out of time before you finished, what you did, what you found, and what is left to do. They can ask you to go on.",
                "Your token budget for this run is nearly spent: the next step would cross it, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you reached this run's budget before you finished, what you did, what you found, and what is left to do. They can ask you to go on.",
                "Your context is full: the next step wouldn't fit the model's window, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you ran out of room before you finished, what you did, what you found, and what is left to do. They can ask you to go on, or start a new conversation for the rest.",
                "This is your last step: you have no tool calls left in this reply, so don't call a tool. Tell the person plainly that you ran out of steps before you finished, what you did, what you found, and what is left to do. They can ask you to go on.",
                "You kept making calls that fail the same way, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly what you were trying to do, the error that stopped you, what you did before that, and what is left to do.",
            ]
        );
    }

    /// A run with nobody there is told the same of its limit, and then to say
    /// what's done and what's left, in that order, before all else.
    #[test]
    fn with_nobody_there_what_is_done_and_left_comes_first() {
        let words = told(&[]);
        assert_eq!(
            words.time,
            "Your time is nearly up: Hatchling ends this run in a moment, so you have no tool calls left in this reply; don't call a tool. Nobody is there to answer you. Say first what is done, then what is left to do, so that whoever goes on with the work can begin there. After that, say plainly that you ran out of time before you finished, and what you found. Keep the whole answer under 3,000 characters."
        );
        let whys = [
            "that you ran out of time before you finished",
            "that you reached this run's budget before you finished",
            "that you ran out of room before you finished",
            "that you ran out of steps before you finished",
            "what you were trying to do and the error that stopped you",
        ];
        let in_a_chat = told(&[CHAT]);
        for ((said, why), chat) in all(&words).into_iter().zip(whys).zip(all(&in_a_chat)) {
            let (limit, rest) = said.split_once(" Nobody is there").unwrap();
            assert!(chat.starts_with(&format!("{limit} Tell")), "{said}");
            // What the bench's stand-in model knows a last turn by.
            assert!(
                limit.contains("you have no tool calls left in this reply"),
                "{said}"
            );
            let places = [
                "first what is done",
                "what is left",
                why,
                "what you found",
                "under 3,000 characters",
            ]
            .map(|part| rest.find(part));
            assert!(places.iter().all(Option::is_some), "{said}");
            assert!(places.is_sorted(), "{said}");
            // Nobody can take the offer up, and no later run is given this.
            for untrue in ["the person", "They can", "ask", "go on", "next run"] {
                assert!(!rest.contains(untrue), "{untrue}: {said}");
            }
        }
    }

    /// A subagent is told what a chat's run is, but for the offer: its parent
    /// has no way to have it go on.
    #[test]
    fn a_subagent_is_not_told_that_it_can_be_asked_to_go_on() {
        let words = told(&[SUBAGENT]);
        let in_a_chat = told(&[CHAT]);
        let offers = [
            " They can ask you to go on.",
            " They can ask you to go on.",
            " They can ask you to go on, or start a new conversation for the rest.",
            " They can ask you to go on.",
            "",
        ];
        for ((said, offer), chat) in all(&words).into_iter().zip(offers).zip(all(&in_a_chat)) {
            assert_eq!(format!("{said}{offer}"), chat);
            assert!(said.ends_with("what is left to do."), "{said}");
        }
    }
}
