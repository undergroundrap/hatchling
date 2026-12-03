//! How far a streamed model reply has got, counted as its body is read
//! (WO-064).
//!
//! A server-sent event stream is a run of lines. Each `data:` line but the
//! closing `data: [DONE]` carries part of the reply, so their count says
//! how much the model has written. The count is all this reads: it parses
//! no JSON and keeps no bytes past the start of the line it's in, and what
//! it reports is a number, never the reply.

use std::time::{Duration, Instant};

/// The least time between two reports of the count, whatever the server
/// sends: at most two a second, then one at the end.
pub const REPORT_EVERY: Duration = Duration::from_millis(500);

/// The most of a line's start kept to tell what the line is:
/// `data: [DONE]`, with room for the spaces around it.
const HEAD_BYTES: usize = 16;

/// Counts the `data:` lines of a stream's body as it's read, and reports
/// the count to `report` at most every [`REPORT_EVERY`], and once more at
/// [`EventCount::finish`] if it changed.
pub struct EventCount<'a> {
    report: &'a dyn Fn(u64),
    events: u64,
    reported: u64,
    last: Option<Instant>,
    /// The start of the line being read, up to [`HEAD_BYTES`].
    head: [u8; HEAD_BYTES],
    /// How many bytes of the line being read have come, whether kept in
    /// `head` or not.
    line: usize,
}

impl<'a> EventCount<'a> {
    /// A count that reports to `report`.
    #[must_use]
    pub fn new(report: &'a dyn Fn(u64)) -> Self {
        Self {
            report,
            events: 0,
            reported: 0,
            last: None,
            head: [0; HEAD_BYTES],
            line: 0,
        }
    }

    /// Reads the next `bytes` of the body.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                self.end_line();
            } else {
                if let Some(slot) = self.head.get_mut(self.line) {
                    *slot = byte;
                }
                self.line = self.line.saturating_add(1);
            }
        }
        let due = self.last.is_none_or(|last| last.elapsed() >= REPORT_EVERY);
        if self.events != self.reported && due {
            self.say();
        }
    }

    /// Ends the body: a last line without its line end is counted, and a
    /// count not yet reported is.
    pub fn finish(mut self) {
        self.end_line();
        if self.events != self.reported {
            self.say();
        }
    }

    /// The `data:` lines counted so far.
    #[must_use]
    pub const fn events(&self) -> u64 {
        self.events
    }

    fn end_line(&mut self) {
        let kept = self.line.min(HEAD_BYTES);
        let head = self.head.get(..kept).unwrap_or_default();
        if let Some(rest) = head.strip_prefix(b"data:") {
            // A line longer than the head can't be `[DONE]`.
            if self.line > HEAD_BYTES || rest.trim_ascii() != b"[DONE]" {
                self.events = self.events.saturating_add(1);
            }
        }
        self.line = 0;
    }

    fn say(&mut self) {
        (self.report)(self.events);
        self.reported = self.events;
        self.last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The counts `bytes` reports, fed in pieces of `piece` bytes.
    fn reports(bytes: &[u8], piece: usize) -> Vec<u64> {
        let said = RefCell::new(Vec::new());
        let report = |events| said.borrow_mut().push(events);
        let mut count = EventCount::new(&report);
        for part in bytes.chunks(piece) {
            count.feed(part);
        }
        count.finish();
        said.into_inner()
    }

    #[test]
    fn data_lines_are_counted_and_nothing_else() {
        let body = b": keep-alive\n\nevent: message\ndata: {\"a\":1}\n\ndata:{\"b\":2}\r\n\r\nid: 7\nretry: 10\ndata: {\"c\":3}\ndata: [DONE]\n\n";
        for piece in [1, 2, 3, 5, 7, 64, body.len()] {
            assert_eq!(
                reports(body, piece).last(),
                Some(&3),
                "in pieces of {piece}"
            );
        }
    }

    #[test]
    fn only_done_itself_is_left_out() {
        let count = |body: &[u8]| reports(body, 1).last().copied().unwrap_or(0);
        assert_eq!(count(b"data: [DONE]\n"), 0);
        assert_eq!(count(b"data:[DONE]\r\n"), 0);
        assert_eq!(count(b"data:  [DONE] \n"), 0);
        assert_eq!(count(b"data: [DONE] and more\n"), 1);
        assert_eq!(count(b"data: [DONE]x\n"), 1);
        // Its head is `[DONE]` and spaces, but the line runs on past it.
        assert_eq!(count(b"data: [DONE]     x\n"), 1);
        // A line just as long as the head is read whole.
        assert_eq!(count(b"data: [DONE]    \n"), 0);
        assert_eq!(count(b"data: [DON\n"), 1);
        assert_eq!(count(b"data:\n"), 1);
        // A long event whose head is cut off is still an event.
        let long = [b"data: ".as_slice(), &[b'x'; 100], b"\n"].concat();
        assert_eq!(count(&long), 1);
        // A line that only ends with `data:` isn't one.
        assert_eq!(count(b" data: x\nxdata: y\nDATA: z\n"), 0);
    }

    #[test]
    fn a_last_line_without_its_end_is_counted() {
        assert_eq!(reports(b"data: {}\n\ndata: {}", 4), [1, 2]);
        assert!(reports(b"", 1).is_empty(), "no events, no report");
        assert!(reports(b": only a comment\n\n", 1).is_empty());
    }

    #[test]
    fn a_flood_is_reported_at_most_twice_a_second() {
        let body = b"data: {}\n\n".repeat(10_000);
        let said = reports(&body, 10);
        // The first event is said at once; the rest come well within
        // REPORT_EVERY, so only the end says them.
        assert_eq!(said, [1, 10_000]);
    }

    #[test]
    fn a_count_is_reported_again_once_the_wait_has_passed() {
        let said = RefCell::new(Vec::new());
        let report = |events| said.borrow_mut().push(events);
        let mut count = EventCount::new(&report);
        count.feed(b"data: 1\n");
        count.feed(b"data: 2\n");
        assert_eq!(*said.borrow(), [1]);
        std::thread::sleep(REPORT_EVERY + Duration::from_millis(50));
        count.feed(b"data: 3\n");
        assert_eq!(*said.borrow(), [1, 3]);
        assert_eq!(count.events(), 3);
        // Nothing new since: the end says nothing more.
        count.finish();
        assert_eq!(*said.borrow(), [1, 3]);
    }
}
