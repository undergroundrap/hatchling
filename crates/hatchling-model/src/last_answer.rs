//! Where a conversation's earlier exchanges end in what a run sends (#1594).
//!
//! An Anthropic model reads from its cache only up to a place a request
//! marked. What follows the exchanges is another for each message: what
//! schedules said, the runs' records, the time, the request and the run's
//! own calls. So the place to mark for the next message to read is the last
//! exchange's answer.

use hatchling_loop::Message;

/// The place in `messages` of the answer that ends the last whole exchange
/// before this run's own: a [`Message::Assistant`] right after a
/// [`Message::User`], ahead of when the run started and its request. What
/// schedules said and the records are the agent's too, and come after it.
///
/// A chat whose exchanges were all too long to be given has only what the
/// owner said earlier, and what follows that is taken for the answer. It's
/// another next time, so the mark is of no use then, and does no harm.
///
/// None when there's no such answer, or when nothing says when the run started:
/// an answer of this run's own that was held is followed by a note as well,
/// and goes back as it came.
pub(crate) fn last_answer(messages: &[Message]) -> Option<usize> {
    let started = messages
        .iter()
        .position(|message| matches!(message, Message::Note(_) | Message::ToolUse { .. }))?;
    let (earlier, run) = messages.split_at_checked(started)?;
    matches!(run, [Message::Note(_), Message::User(_), ..]).then_some(())?;
    earlier
        .windows(2)
        .rposition(|pair| matches!(pair, [Message::User(_), Message::Assistant(_)]))
        .map(|asked| asked + 1)
}
