//! Why a run's agent failed, by its exit status, so the broker can tell
//! the person in plain words rather than point them at a log.
//!
//! The status is the agent's word, read from the kernel: it picks one of
//! these messages and nothing else. What the agent wrote stays in the
//! broker's log. Two are the broker's own, for a run whose agent got no
//! answer from its model when the broker saw the server give one that said
//! why ([`RunFailure::NoSuchModel`], [`RunFailure::ServerFault`]): no agent
//! exits with them.

/// A failure the person can do something about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunFailure {
    /// The model couldn't be reached, or answered with something that
    /// isn't a model's reply.
    ModelUnavailable,
    /// The model's server refused a request as it was written (HTTP 400
    /// or 422): a setting it doesn't take, such as how hard the model was
    /// asked to think (WO-063). The server is there.
    RequestRefused,
    /// The model's server didn't take the key (HTTP 401, 402 or 403):
    /// wrong, out of credit, or over a spending limit (#926). The server
    /// is there.
    KeyRefused,
    /// The model doesn't call tools: it answered the capability probe
    /// without its tool call, every time. Nothing the task asked for ran.
    ModelIncapable,
    /// The model answered, but with nothing, no text and no tool call,
    /// every time it was asked.
    ModelSilent,
    /// The model thought and then answered with nothing, every time it
    /// was asked, with its thinking turned off too where its server
    /// would take that.
    ModelThoughtOnly,
    /// The model kept calling tools it wasn't offered, or with arguments
    /// that don't fit them, or making calls that fail the same way (#1051).
    ToolsMisused,
    /// The run used all its steps without an answer.
    OutOfSteps,
    /// The model's reply was cut off at its limit: its context window is
    /// too small, or its thinking filled it.
    OutOfRoom,
    /// The run's time was nearly up, and its last turn, with no tools,
    /// wasn't an answer (WO-051).
    OutOfTime,
    /// The run's token budget was nearly spent, and its last turn, with no
    /// tools, wasn't an answer (WO-051).
    OutOfTokens,
    /// The model declined to answer the request (WO-066): its provider
    /// said so, rather than failing. Rephrasing it, or another model, may
    /// get an answer.
    ModelDeclined,
    /// The model's server has too many requests (HTTP 429), and still had
    /// when the run could wait no longer (#656).
    ModelBusy,
    /// The model's server answered that it found nothing (HTTP 404), as the
    /// broker saw it (#1276): most often it doesn't have the model, or not
    /// for this account. The broker says so in place of
    /// [`Self::ModelUnavailable`].
    NoSuchModel,
    /// The model's server answered with a fault of its own (HTTP 5xx), as
    /// the broker saw it (#1276), said in place of
    /// [`Self::ModelUnavailable`] too.
    ServerFault,
}

impl RunFailure {
    /// Every failure, in order.
    pub const ALL: [Self; 15] = [
        Self::ModelUnavailable,
        Self::RequestRefused,
        Self::KeyRefused,
        Self::ModelIncapable,
        Self::ModelSilent,
        Self::ModelThoughtOnly,
        Self::ToolsMisused,
        Self::OutOfSteps,
        Self::OutOfRoom,
        Self::OutOfTime,
        Self::OutOfTokens,
        Self::ModelDeclined,
        Self::ModelBusy,
        Self::NoSuchModel,
        Self::ServerFault,
    ];

    /// The run's exit status for it: `sysexits.h` codes that don't
    /// collide with a usage error (64) or a plain failure (1).
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            // EX_UNAVAILABLE
            Self::ModelUnavailable => 69,
            // EX_NOUSER, unused by the agent: its server won't take the
            // request as it was written.
            Self::RequestRefused => 67,
            // EX_NOHOST, unused by the agent: its server won't take the key.
            Self::KeyRefused => 68,
            // EX_NOINPUT: the probe got no tool call from it.
            Self::ModelIncapable => 66,
            // EX_DATAERR: its reply held nothing to use.
            Self::ModelSilent => 65,
            // EX_IOERR: its answer never came out of its thinking.
            Self::ModelThoughtOnly => 74,
            // EX_PROTOCOL
            Self::ToolsMisused => 76,
            // EX_TEMPFAIL
            Self::OutOfSteps => 75,
            // EX_CONFIG: the model server's window is set too small.
            Self::OutOfRoom => 78,
            // EX_NOPERM's neighbour, unused by sysexits: the run's clock.
            Self::OutOfTime => 79,
            // EX_NOPERM: the run's budget allows no more.
            Self::OutOfTokens => 77,
            // Past the statuses of an answer at a limit, unused by
            // sysexits: the model said no.
            Self::ModelDeclined => 84,
            // Past them too: the model's server said not now.
            Self::ModelBusy => 86,
            // The broker's own, past every status an agent exits with.
            Self::NoSuchModel => 87,
            Self::ServerFault => 88,
        }
    }

    /// The failure an agent's exit status names, if it names one.
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|failure| i32::from(failure.code()) == code)
    }
}

/// The status an agent exits with when it answered as its steps ran out.
///
/// That is: on its last step, told it was the last, or with an answer that
/// was held back until none were left. The answer is the run's, whole, on
/// its standard output as any answer is. It is no failure, and
/// [`RunFailure`] has no word for it: the broker takes the answer as it
/// takes any, and knows the run may have left work undone. It is the
/// agent's word, like every status here.
pub const ANSWERED_OUT_OF_STEPS: u8 = 80;

/// The status an agent exits with when it answered as its context filled.
///
/// Its next request wouldn't have fit the model's window, so it was told
/// to answer with no tools (WO-051). As with [`ANSWERED_OUT_OF_STEPS`],
/// the answer is the run's, and no failure.
pub const ANSWERED_OUT_OF_ROOM: u8 = 81;

/// The status an agent exits with when it answered as its time was nearly
/// up.
///
/// It was told to answer with no tools, inside its last 90 seconds
/// (WO-051). As with [`ANSWERED_OUT_OF_STEPS`], the answer is the run's,
/// and no failure.
pub const ANSWERED_OUT_OF_TIME: u8 = 82;

/// The status an agent exits with when it answered as its token budget
/// was nearly spent.
///
/// Its next call would have crossed the budget, so it was told to answer
/// with no tools (WO-051). As with [`ANSWERED_OUT_OF_STEPS`], the answer
/// is the run's, and no failure.
pub const ANSWERED_OUT_OF_TOKENS: u8 = 83;

/// The status an agent exits with when it answered after it kept making
/// calls that fail the same way.
///
/// It was told to answer with no tools (#1051). As with
/// [`ANSWERED_OUT_OF_STEPS`], the answer is the run's, and no failure.
pub const ANSWERED_REPEATING: u8 = 85;

/// Whether an agent's exit status says it answered as its steps ran out.
#[must_use]
pub fn answered_out_of_steps(code: i32) -> bool {
    code == i32::from(ANSWERED_OUT_OF_STEPS)
}

/// Whether an agent's exit status says it answered as one of its limits
/// came, so its answer may leave work undone.
///
/// The limit is its steps ([`ANSWERED_OUT_OF_STEPS`]), its room
/// ([`ANSWERED_OUT_OF_ROOM`]), its time ([`ANSWERED_OUT_OF_TIME`]), its
/// tokens ([`ANSWERED_OUT_OF_TOKENS`]), or how often it may repeat itself
/// ([`ANSWERED_REPEATING`]).
#[must_use]
pub fn answered_at_a_limit(code: i32) -> bool {
    answered_out_of_steps(code)
        || code == i32::from(ANSWERED_OUT_OF_ROOM)
        || code == i32::from(ANSWERED_OUT_OF_TIME)
        || code == i32::from(ANSWERED_OUT_OF_TOKENS)
        || code == i32::from(ANSWERED_REPEATING)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_has_its_own_code_and_reads_back() {
        for failure in RunFailure::ALL {
            assert_eq!(RunFailure::from_code(failure.code().into()), Some(failure));
            assert!(![0, 1, 64].contains(&failure.code()), "{failure:?}");
        }
        let codes: std::collections::BTreeSet<u8> =
            RunFailure::ALL.into_iter().map(RunFailure::code).collect();
        assert_eq!(codes.len(), RunFailure::ALL.len());
        for other in [-1, 0, 1, 64, 70, 85, 255] {
            assert_eq!(RunFailure::from_code(other), None, "{other}");
        }
    }

    /// The two the broker ends a run with are stored by their number, which a
    /// later version reads back: neither ever changes (#1276).
    #[test]
    fn what_the_broker_ends_a_run_with_keeps_its_number() {
        assert_eq!(RunFailure::NoSuchModel.code(), 87);
        assert_eq!(RunFailure::ServerFault.code(), 88);
    }

    /// Answering as the steps ran out has a status of its own: no
    /// failure's, and none a run exits with for another reason.
    #[test]
    fn answering_as_the_steps_ran_out_has_a_status_of_its_own() {
        assert_eq!(ANSWERED_OUT_OF_STEPS, 80);
        assert!(answered_out_of_steps(ANSWERED_OUT_OF_STEPS.into()));
        assert_eq!(RunFailure::from_code(ANSWERED_OUT_OF_STEPS.into()), None);
        for other in [-1, 0, 1, 64, 79, 81, 255] {
            assert!(!answered_out_of_steps(other), "{other}");
        }
        for failure in RunFailure::ALL {
            assert!(!answered_out_of_steps(failure.code().into()), "{failure:?}");
        }
    }

    /// Answering as the room ran out has a status of its own too, and
    /// both are answers at a limit; nothing else is.
    #[test]
    fn answering_at_a_limit_is_either_status_and_nothing_else() {
        assert_eq!(ANSWERED_OUT_OF_ROOM, 81);
        assert_eq!(ANSWERED_OUT_OF_TIME, 82);
        assert_eq!(ANSWERED_OUT_OF_TOKENS, 83);
        assert_eq!(ANSWERED_REPEATING, 85);
        for at_a_limit in [
            ANSWERED_OUT_OF_ROOM,
            ANSWERED_OUT_OF_TIME,
            ANSWERED_OUT_OF_TOKENS,
            ANSWERED_REPEATING,
        ] {
            assert_eq!(RunFailure::from_code(at_a_limit.into()), None);
            assert!(!answered_out_of_steps(at_a_limit.into()));
        }
        assert!(answered_at_a_limit(ANSWERED_OUT_OF_STEPS.into()));
        assert!(answered_at_a_limit(ANSWERED_OUT_OF_ROOM.into()));
        assert!(answered_at_a_limit(ANSWERED_OUT_OF_TIME.into()));
        assert!(answered_at_a_limit(ANSWERED_OUT_OF_TOKENS.into()));
        assert!(answered_at_a_limit(ANSWERED_REPEATING.into()));
        for other in [-1, 0, 1, 64, 79, 84, 86, 255] {
            assert!(!answered_at_a_limit(other), "{other}");
        }
        for failure in RunFailure::ALL {
            assert!(!answered_at_a_limit(failure.code().into()), "{failure:?}");
        }
    }
}
