//! How many tokens a model's streamed event carries, learned from the counts
//! its server gives (#961).
//!
//! While a reply comes, the egress proxy says how many events its stream has
//! got to, and nothing of what's in them. The chat's app is told how much the
//! model has written from that, as an estimate. A server on this computer
//! sends about a token in each event, but a hosted one may send ten. So as a
//! streamed call ends, what its server says it wrote is set against its
//! events, by server and model, and the next call's estimate goes by it.
//!
//! In memory, for the [`MOST`] models last heard from: the first call of a
//! model since Hatchling started counts each event as a token. It's for what
//! the app shows only: what a call is counted as, and what holds it to a
//! limit, is worked out apart ([`crate::usage`]).

use std::sync::Mutex;

use crate::model_hold::{Connection, locked};

/// How many models it's known of.
const MOST: usize = 32;

/// The most tokens an event is taken to carry: a server's word past that is
/// of something its stream doesn't show, as thinking it keeps to itself.
const MOST_AN_EVENT: u64 = 32;

/// What this broker learned.
static LEARNED: Mutex<Learned> = Mutex::new(Learned(Vec::new()));

/// What each model's server said, the last heard from at the end.
#[derive(Debug, Default)]
struct Learned(Vec<(Connection, Rate)>);

impl Learned {
    fn learn(&mut self, own: &Connection, tokens: u64, events: u64) {
        if tokens == 0 || events == 0 {
            return;
        }
        let tokens = tokens.min(events.saturating_mul(MOST_AN_EVENT));
        let known = self.0.iter().position(|(model, _)| model == own);
        let rate = known.map_or(Rate { tokens, events }, |at| {
            self.0.remove(at).1.and(tokens, events)
        });
        if self.0.len() >= MOST {
            self.0.remove(0);
        }
        self.0.push((own.clone(), rate));
    }

    fn of(&self, own: &Connection) -> Rate {
        let known = self.0.iter().find(|(model, _)| model == own);
        known.map_or(Rate::ONE_EACH, |(_, rate)| *rate)
    }
}

/// Tokens for so many events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rate {
    tokens: u64,
    events: u64,
}

impl Rate {
    /// A token in each event, until more is known.
    pub(crate) const ONE_EACH: Self = Self {
        tokens: 1,
        events: 1,
    };

    /// About how many tokens `events` events carry.
    pub(crate) const fn tokens_in(self, events: u64) -> u64 {
        match events.saturating_mul(self.tokens).checked_div(self.events) {
            Some(tokens) => tokens,
            None => events,
        }
    }

    /// This, and a call that wrote `tokens` in `events`: what was known before
    /// counts for half, so a server that changes is followed, and a long
    /// reply counts for more than a short one.
    const fn and(self, tokens: u64, events: u64) -> Self {
        Self {
            tokens: (self.tokens / 2).saturating_add(tokens),
            events: (self.events / 2).saturating_add(events),
        }
    }
}

/// Learns from a call to `own` that its server says wrote `tokens`, streamed
/// in `events`. Of none of either there's nothing to learn.
pub(crate) fn learn(own: &Connection, tokens: u64, events: u64) {
    locked(&LEARNED).learn(own, tokens, events);
}

/// What an event of `own`'s carries, as far as it's known.
pub(crate) fn of(own: &Connection) -> Rate {
    locked(&LEARNED).of(own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Connection {
        Connection::of("https://event-tokens.test/v1", name).unwrap()
    }

    /// Nothing is known of a model until one of its calls was counted, and
    /// then of that one alone, at that server alone.
    #[test]
    fn an_event_is_a_token_until_its_server_says_otherwise() {
        let own = model("learned");
        assert_eq!(of(&own), Rate::ONE_EACH);
        assert_eq!(of(&own).tokens_in(7), 7);
        learn(&own, 0, 4);
        learn(&own, 4, 0);
        assert_eq!(of(&own), Rate::ONE_EACH, "nothing to learn of");
        learn(&own, 4_049, 1_518);
        assert_eq!(of(&own).tokens_in(1_518), 4_049);
        assert_eq!(of(&own).tokens_in(759), 2_024);
        assert_eq!(of(&own).tokens_in(0), 0);
        assert_eq!(of(&model("another")), Rate::ONE_EACH);
        let elsewhere = Connection::of("https://event-tokens-2.test/v1", "learned").unwrap();
        assert_eq!(of(&elsewhere), Rate::ONE_EACH);
    }

    /// The last call counts for more than those before it, and a long one for
    /// more than a short one. A server's word is taken up to a bound.
    #[test]
    fn a_later_call_counts_for_more() {
        let own = model("changing");
        learn(&own, 200, 200);
        learn(&own, 600, 100);
        assert_eq!(of(&own).tokens_in(200), 700);
        learn(&own, 1, 2);
        assert_eq!(of(&own).tokens_in(102), 351, "a short one changes little");
        let wild = model("wild");
        learn(&wild, u64::MAX, 10);
        assert_eq!(of(&wild).tokens_in(10), 320);
        learn(&wild, u64::MAX, u64::MAX);
        assert!(of(&wild).tokens_in(u64::MAX) > 0);
    }

    /// Of so many models the one longest unheard from is forgotten, and none
    /// before that.
    #[test]
    fn the_model_longest_unheard_from_is_forgotten() {
        let mut learned = Learned(Vec::new());
        let many: Vec<_> = (0..=MOST).map(|n| model(&format!("many-{n}"))).collect();
        let (Some((last, known)), Some(first)) = (many.split_last(), many.first()) else {
            unreachable!();
        };
        for model in known {
            learned.learn(model, 30, 10);
        }
        assert_eq!(learned.0.len(), MOST);
        learned.learn(first, 30, 10);
        assert!(
            known
                .iter()
                .all(|model| learned.of(model) != Rate::ONE_EACH)
        );
        learned.learn(last, 30, 10);
        assert_eq!(learned.0.len(), MOST);
        assert_eq!(learned.of(first).tokens_in(1), 3, "heard from again");
        let forgotten = |model: &&Connection| learned.of(model) == Rate::ONE_EACH;
        let gone: Vec<_> = many.iter().filter(forgotten).collect();
        assert_eq!(gone, [&model("many-1")]);
    }
}
