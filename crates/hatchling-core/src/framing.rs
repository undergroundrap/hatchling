//! Protocol framing: the wire format both ends speak.
//!
//! Clean-room framing, hatchling's own: every frame is a 4-byte
//! big-endian length prefix followed by that many bytes of UTF-8 JSON.
//! Frames larger than [`MAX_FRAME_BYTES`] are rejected before any
//! allocation, so a malicious or broken peer cannot make either side grow
//! its heap. The agent speaks first; anything ambiguous is fail-closed.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use crate::Error;

/// Protocol version spoken on the wire. Bumped only with a migration
/// path; a peer speaking anything else is a protocol violation, not a
/// negotiation.
///
/// v47 lets a proposal of scheduled work name a Python file, which the
/// broker then runs by itself, with no agent (`ScheduleOp::Propose`'s
/// `script`, WO-079), and a listing says what an approved one is and how it
/// has gone (`ScheduleSummary`'s `script`). And a run's memory search is
/// given the owner's own earlier messages (`MemoryResult::Recalled`'s
/// `said`, WO-081), and beside one sent in another chat a piece of what was
/// answered there (`SaidFound`'s `answered`, #1494). In a separate chat that may use chats its owner picks
/// (#1494), what's found in one says so (`Recalled`'s `from`, `SaidHit`'s
/// `from`), and so does a forget of what one still has
/// (`MemoryResult::ForgottenHere`). And a memory kept at once in the owner's
/// own sentence, not in the run's words, is answered with it
/// (`MemoryResult::Kept`'s `words`).
/// v46 retires the vault session (#1282): a cell asks for nothing in the
/// vault, so `SessionRequest::Vault`, `SessionResponse::Vault`, `VaultOp`,
/// `VaultResult` and `VaultAction` are gone, and a `vault` frame is an
/// unknown kind that ends the session. A browser stopped for want of memory
/// is told as that (`BrowserFailure::OutOfMemory`, #1352). And the owner's
/// app lists the hooks on hold (`ScheduleOp::ListHeldHooks`, answered
/// `ScheduleResult::HeldHooks`), refused to a cell's session, and a schedule
/// on hold with grants it lacks (`ScheduleSummary`'s `grants_not_shown`,
/// #1293).
/// v45 lets the owner mark a schedule they created to keep running while
/// Hatchling is paused for their being away (`ScheduleOp::KeepRunning`,
/// answered `ScheduleResult::KeepsRunning`, WO-070), and a listing says
/// which do (`ScheduleSummary`'s `keeps_running`).
/// v44 says what the memories a run's recall index can't list are about
/// (`MemoryResult::Recalled`'s `subjects_json`, #1108): the words their
/// lines begin with, and how many begin with them.
/// v43 lets a run describe a memory it proposes in one line
/// (`MemoryOp::Propose`'s `description`, #1107), which its index shows in
/// place of the first words.
/// v42 lets a run forget a memory it was given (`MemoryOp::Forget`,
/// WO-068): at once only at the owner's word (`MemoryResult::Forgotten`),
/// otherwise waiting for their approval.
/// v41 says which recalled memories have a correction waiting for the
/// owner's approval (`MemoryResult::Recalled`'s `waiting_json`, WO-068): its
/// words only when they came from the owner's own chat.
/// v40 says a memory proposal was kept at once (`MemoryResult::Kept`,
/// WO-057): the owner chose automatic memory, and the broker's rule held.
/// v39 ranks a run's recall by what it's for, and lets it search its
/// memory by words or read one item whole (`MemoryOp::RecallBudgeted`'s
/// `query` and `id`, WO-048).
/// v38 gives a run its recalled memory within a budget
/// (`MemoryOp::RecallBudgeted`, `MemoryResult::Recalled`, WO-048): an index
/// of every recalled item and the items given whole, the broker reading only
/// what it gives.
/// v37 lets a memory proposal correct a recalled one (`MemoryOp::Propose`'s
/// `supersedes`, WO-048): the owner is shown what it replaces, and once
/// they approve, the one it replaces isn't recalled any more.
/// v36 lets a memory proposal record a settled negative
/// (`MemoryOp::Propose`'s `absence`, WO-048): kept and recalled as known
/// not to be so, never as something missing.
/// v35 has a memory proposal say what kind of thing it is, why and when
/// it applies, and a day to check it again (`MemoryOp::Propose`'s `kind`,
/// `why`, `how_to_apply`, `check_by`, WO-048): checked by the broker,
/// shown to the owner, and kept in the item's record once they approve.
/// Its words and reasons name dates as dates.
/// v34 adds listing and reading the skills the owner enabled
/// (`SkillOp::List`, `SkillOp::Read`, `SkillResult::Listed`,
/// `SkillResult::Text`, `NoSuchFile`, `TooLarge`, `NotText`, WO-046): a
/// skill's playbook, or a file it lists, fenced and labelled by the
/// broker, granting nothing.
/// v33 adds handing the owner a folder (`RoomOp::HandOverFolder`,
/// `RoomResult::FolderHandedOver`, WO-043): a folder in the workspace,
/// walked, each file copied out whole, every path and byte checked for
/// the secrets the broker keeps, and kept in the Library as one item.
/// v32 adds handing the owner a file (`RoomOp::HandOver`,
/// `RoomResult::HandedOver`, `RoomResult::NotHandedOver`, WO-041): a file
/// in the workspace, copied out whole, checked for the secrets the broker
/// keeps, and kept in the Library for the owner.
/// v31 has a card the owner kept from a chat say where its run said it
/// stopped (`Suggestion::run_said`): the agent's own last answer, a
/// claim. No session op changes.
/// v30 has a chat answer say whether its run ran out of steps
/// (`ChatMessage::out_of_steps`), lets the owner keep what they asked
/// in it for later (`SuggestionOp::Keep`), and names a card they kept
/// so (`SuggestionSource::Chat`). No session op changes.
/// v29 has the owner's app say which idea a new conversation is for
/// (`UiAction::NewConversation`'s `idea`), and adds the state of an idea
/// whose conversation was answered (`SuggestionState::Answered`). An
/// agent that answered as its steps ran out exits with a status of its
/// own (`run_failure::ANSWERED_OUT_OF_STEPS`). No session op changes.
/// v28 adds two states a kept suggestion may be in, told to the owner's
/// app (`SuggestionState::Stale`, `SuggestionState::SourceGone`): one
/// that waited too long, and one whose goal is closed or gone. No
/// session op changes.
/// v27 has a suggested idea say what it needs and where it comes from
/// (`SuggestOp::Suggest`'s `needs` and `from`, `SuggestedFrom`): the
/// tool groups doing it would use, and one of the owner's open goals,
/// by its id. The broker keeps an idea only if this install has what it
/// needs and the goal is one it can find.
/// v26 adds writing and editing the files in the agent's computer
/// (`RoomOp::Write`, `RoomOp::Edit`, `RoomResult::Wrote`,
/// `RoomResult::Edited`, `RoomResult::NoChange`): a file written whole,
/// or one exact piece of its text replaced, by the Room's supervisor,
/// with no command run for it.
/// v25 adds searching the files in the agent's computer
/// (`RoomOp::Search`, `RoomResult::Found`, `RoomResult::NoSearch`): the
/// lines that match a pattern, found by the Room's own search program,
/// with no command run for it.
/// v24 adds the owner's further messages for the chat run in flight
/// (`SessionRequest::Chat`, `ChatOp::More`, `ChatResult::More`), and the
/// app is told how many the run took (`UiEventBody::MessagesJoined`).
/// v23 adds the step a working agent just started, told to the owner's
/// app (`UiEventBody::AgentStep`): the tool in use, or none while it
/// waits for its model. No session op changes.
/// v22 adds reading a file in the agent's computer (`RoomOp::Read`,
/// `RoomResult::Page`, `RoomResult::NoPage`): a page of its lines, read
/// by the Room's supervisor, with no command run for it.
/// v21 adds the agent's computer (`SessionRequest::Room`, `RoomOp`,
/// `RoomResult`): a command run in the Room, for a session with its
/// person there.
/// v20 adds the agent's suggestions (`SessionRequest::Suggest`,
/// `SuggestOp::Suggest`, `SuggestResult`): ideas for the owner's Ideas
/// page, which run nothing until the owner starts one themselves.
/// v19 adds the agent's schedule proposal (`ScheduleOp::Propose`,
/// `ScheduleResult::Proposed` / `Unasked`): scheduled work it suggests is
/// put to the owner, and created as theirs only if they approve.
/// v18 adds the agent's memory proposal (`MemoryOp::Propose`,
/// `MemoryResult::Proposed` / `Unasked`): what it asks to keep about the
/// owner is put to them, and kept only if they approve.
/// v17 adds the browser's one-time code (`BrowserOp::Code`,
/// `BrowserResult::CodeWaiting` / `CodeDeclined` / `CodeExpired`, WO-030):
/// the owner types it in the app, and the agent never sees it.
/// v16 adds the browser's sign-in (`BrowserOp::SignIn`, WO-030): the
/// broker fills a sign-in the owner keeps, and the agent never sees it.
/// v15 adds the browser session (`BrowserOp` / `BrowserResult`, WO-029):
/// a real browser the agent drives, in a cell of its own, reaching only
/// the sites the session holds.
/// v14 adds the web session (`WebOp` / `WebResult`, WO-028): a page
/// read through the broker, from a site the owner allows.
/// v13 carries egress bodies larger than a frame in parts
/// (`EgressOp::Stage` / `EgressResult::Staged` for a request,
/// `EgressOp::Read` / `EgressResult::Part` for an answer), with
/// `EgressOp::Egress`'s `staged` and `EgressResult::Ok`'s `more`.
/// v12 adds the read-only schedule list (`ScheduleOp::List` /
/// `ScheduleResult::Listed`), and `ScheduleSpec`'s `tz` is required
/// in the type. v11 adds the output gate's redaction result
/// (`ChannelResult::Redacted`). v10 adds spaces (`SpaceOp` / `SpaceResult`). v9 adds artifacts
/// (`ArtifactOp` / `ArtifactResult`). v8 adds hooks (`HookOp` / `HookResult`) and the run-scoped follow-up
/// op (`ScheduleOp::Followup`). v7 adds the schedule session
/// (`ScheduleOp` / `ScheduleResult`). v6 adds the goals session (`GoalsOp` / `GoalsResult`) and the
/// read-only query session (`QueryOp` / `QueryResult`). v5 adds the
/// post-handshake skill session (`SkillOp` /
/// `SkillResult`). v4 adds the post-handshake channel session
/// (`ChannelOp` / `ChannelResult`). v3 adds the post-handshake egress session
/// (`EgressOp` / `EgressResult`). v2 adds the post-handshake vault
/// session (`VaultOp` / `VaultResult`). v1 peers fail closed at the
/// version check, in both directions.
pub const PROTOCOL_VERSION: u16 = 47;

/// Largest single frame accepted, in bytes. Bounds allocation against a
/// malicious or broken peer before any heap grows.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

/// Whether `message`, as JSON, is a payload one frame carries: at most
/// [`MAX_FRAME_BYTES`]. A message that isn't is sent another way (an
/// egress body in parts) or not at all.
pub fn fits_one_frame(message: &impl serde::Serialize) -> bool {
    serde_json::to_vec(message).is_ok_and(|payload| payload.len() <= MAX_FRAME_BYTES)
}

/// Length prefix size in bytes (a big-endian `u32`).
const LEN_PREFIX: usize = 4;

/// Writes one length-prefixed frame.
///
/// The bound is symmetric: a payload larger than [`MAX_FRAME_BYTES`],
/// which the peer's [`read_frame`] would reject as a protocol violation,
/// is refused here, before a single byte is written. The error then
/// belongs to the op that built the payload, and the session survives.
///
/// # Errors
///
/// Returns [`Error::FrameTooLarge`] for a payload above
/// [`MAX_FRAME_BYTES`] (nothing is sent), [`Error::FrameIo`] if the
/// write fails, or [`Error::FrameProtocol`] if the payload is too large
/// to length-prefix.
pub fn write_frame(stream: &UnixStream, payload: &[u8]) -> Result<(), Error> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(Error::FrameTooLarge {
            len: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| Error::FrameProtocol {
        reason: format!("frame too large to length-prefix: {} bytes", payload.len()),
    })?;
    // `&UnixStream` implements `Write`; the local binding makes the
    // `&mut` autoref explicit.
    let mut stream = stream;
    stream
        .write_all(&len.to_be_bytes())
        .map_err(|source| Error::FrameIo { source })?;
    stream
        .write_all(payload)
        .map_err(|source| Error::FrameIo { source })?;
    Ok(())
}

/// Reads one frame, or reports a clean EOF.
///
/// Returns `Ok(None)` when the peer closed the connection before sending
/// any byte of a new frame. A truncated frame — length prefix or payload
/// cut short — is still an error, not a clean close: only a zero-byte
/// read at a frame boundary counts as EOF.
///
/// # Errors
///
/// Returns [`Error::FrameIo`] if the read fails or a frame is truncated,
/// [`Error::FrameProtocol`] if the declared length exceeds the maximum
/// (rejected before allocating).
pub fn read_frame_or_eof(stream: &UnixStream) -> Result<Option<Vec<u8>>, Error> {
    let mut stream = stream;
    let mut first = [0u8; 1];
    let n = read_uninterrupted(stream, &mut first).map_err(|source| Error::FrameIo { source })?;
    if n == 0 {
        return Ok(None);
    }
    let mut rest = [0u8; LEN_PREFIX - 1];
    stream
        .read_exact(&mut rest)
        .map_err(|source| Error::FrameIo { source })?;
    let mut len_buf = [0u8; LEN_PREFIX];
    len_buf[0] = first[0];
    len_buf[1..].copy_from_slice(&rest);
    read_frame_body(stream, len_buf).map(Some)
}

/// One `read`, retried while a signal interrupts it (`EINTR`), as
/// `read_exact` and `write_all` retry. A socket with a receive timeout
/// returns `EINTR` whenever a signal handler runs or the process is
/// stopped and continued, even under `SA_RESTART` (signal(7)): that is
/// no reason to end a session.
fn read_uninterrupted(mut reader: impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match reader.read(buf) {
            // retry-unbounded: a session waits for its peer, however long that takes.
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

/// Reads one length-prefixed frame, enforcing [`MAX_FRAME_BYTES`].
///
/// A clean close by the peer surfaces as [`Error::FrameIo`] with
/// [`ErrorKind::UnexpectedEof`](std::io::ErrorKind::UnexpectedEof): during
/// the handshake any close is premature.
///
/// # Errors
///
/// Returns [`Error::FrameIo`] if the read fails or the peer closes early,
/// [`Error::FrameProtocol`] if the declared length exceeds the maximum
/// (rejected before allocating).
pub fn read_frame(stream: &UnixStream) -> Result<Vec<u8>, Error> {
    read_frame_or_eof(stream)?.map_or_else(
        || {
            Err(Error::FrameIo {
                source: std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "peer closed the connection",
                ),
            })
        },
        Ok,
    )
}

/// Reads a frame body once the 4-byte length prefix is known.
fn read_frame_body(stream: &UnixStream, len_buf: [u8; LEN_PREFIX]) -> Result<Vec<u8>, Error> {
    let mut stream = stream;
    let len = u32::from_be_bytes(len_buf);
    let len = usize::try_from(len).map_err(|_| Error::FrameProtocol {
        reason: String::from("frame length does not fit in usize"),
    })?;
    if len > MAX_FRAME_BYTES {
        return Err(Error::FrameProtocol {
            reason: format!("frame length {len} exceeds maximum {MAX_FRAME_BYTES}"),
        });
    }
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .map_err(|source| Error::FrameIo { source })?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    use crate::test_socket::TestSocket;

    fn test_path(name: &str) -> TestSocket {
        TestSocket::new(format!(
            "/tmp/hatchling-test-fr-{}-{name}.sock",
            std::process::id()
        ))
    }

    fn bind_listener(name: &str) -> (UnixListener, TestSocket) {
        let path = test_path(name);
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        (listener, path)
    }

    /// Connected client/server pair with a read timeout on the server.
    /// The timeout turns a neutered `write_frame` into a fast test
    /// failure instead of a hung suite.
    fn connected_pair(name: &str) -> (UnixStream, UnixStream, TestSocket) {
        let (listener, path) = bind_listener(name);
        let client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        (client, server, path)
    }

    #[test]
    fn frame_round_trip() {
        let (client, server, _path) = connected_pair("frame");

        write_frame(&client, b"hello-frame").unwrap();
        assert_eq!(read_frame(&server).unwrap(), b"hello-frame");
    }

    #[test]
    fn max_size_frame_is_accepted() {
        // Boundary: a frame of exactly 64 KiB must be accepted. The
        // literal is deliberate, not MAX_FRAME_BYTES: the test pins the
        // constant's value, so it kills the `*` -> `+` mutant on the
        // constant itself as well as the `>` -> `>=` mutant on the check.
        let (client, server, _path) = connected_pair("max-frame");

        assert_eq!(MAX_FRAME_BYTES, 65_536);
        let payload = vec![0xABu8; 65_536];
        write_frame(&client, &payload).unwrap();
        assert_eq!(read_frame(&server).unwrap().len(), 65_536);
    }

    #[test]
    fn a_message_fits_one_frame_up_to_exactly_its_bound() {
        // A JSON string's payload is its text and two quotes.
        let exactly = "x".repeat(MAX_FRAME_BYTES - 2);
        assert!(fits_one_frame(&exactly));
        let over = "x".repeat(MAX_FRAME_BYTES - 1);
        assert!(!fits_one_frame(&over));
        assert!(fits_one_frame(&"small"));
    }

    #[test]
    fn an_oversize_frame_is_refused_before_any_byte_is_sent() {
        // The send-side counterpart of `max_size_frame_is_accepted`: one
        // byte over the bound is refused with a typed error, and nothing
        // reaches the wire — the next frame is the first the peer reads.
        let (client, server, _path) = connected_pair("send-oversize");

        let err = write_frame(&client, &vec![0u8; 65_537]).unwrap_err();
        assert!(
            matches!(
                err,
                Error::FrameTooLarge {
                    len: 65_537,
                    max: 65_536
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "frame of 65537 bytes exceeds the maximum 65536; nothing was sent"
        );
        write_frame(&client, b"next").unwrap();
        assert_eq!(read_frame(&server).unwrap(), b"next");
    }

    #[test]
    fn oversize_frame_is_rejected_before_allocating() {
        let (client, mut server, _path) = connected_pair("oversize");

        // Declare a huge length, then close: the reader must refuse on
        // the length alone, without waiting for (or allocating) the body.
        let huge = u32::MAX.to_be_bytes();
        server.write_all(&huge).unwrap();
        drop(server);

        let err = read_frame(&client).unwrap_err();
        assert!(
            matches!(err, Error::FrameProtocol { .. }),
            "expected FrameProtocol, got {err:?}"
        );
    }

    #[test]
    fn clean_close_reports_none() {
        let (client, server, _path) = connected_pair("eof");

        drop(client);
        assert!(read_frame_or_eof(&server).unwrap().is_none());
    }

    #[test]
    fn clean_close_during_handshake_is_an_io_error() {
        // `read_frame` keeps the old contract: any close is premature and
        // surfaces as an I/O error, not a protocol violation.
        let (listener, path) = bind_listener("eof-strict");
        let client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();

        drop(client);
        let err = read_frame(&server).unwrap_err();
        assert!(
            matches!(err, Error::FrameIo { .. }),
            "expected FrameIo, got {err:?}"
        );
    }

    #[test]
    fn truncated_prefix_is_not_a_clean_close() {
        let (listener, path) = bind_listener("truncated");
        let client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();

        // One byte of the prefix, then vanish: not a frame boundary.
        let mut client = client;
        client.write_all(&[0x00]).unwrap();
        drop(client);

        let err = read_frame_or_eof(&server).unwrap_err();
        assert!(
            matches!(err, Error::FrameIo { .. }),
            "expected FrameIo, got {err:?}"
        );
    }

    /// A reader that returns `script`'s results in order, then EOF.
    struct Scripted {
        script: std::collections::VecDeque<std::io::Result<u8>>,
        reads: usize,
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            match self.script.pop_front() {
                Some(Ok(byte)) => {
                    if let Some(slot) = buf.first_mut() {
                        *slot = byte;
                    }
                    Ok(1)
                }
                Some(Err(error)) => Err(error),
                None => Ok(0),
            }
        }
    }

    fn scripted(script: Vec<std::io::Result<u8>>) -> Scripted {
        Scripted {
            script: script.into(),
            reads: 0,
        }
    }

    #[test]
    fn an_interrupted_read_is_retried_and_nothing_else_is() {
        let interrupted = || std::io::Error::from(std::io::ErrorKind::Interrupted);
        let mut reader = scripted(vec![Err(interrupted()), Err(interrupted()), Ok(7)]);
        let mut buf = [0u8; 1];
        assert_eq!(read_uninterrupted(&mut reader, &mut buf).unwrap(), 1);
        assert_eq!((buf, reader.reads), ([7], 3), "two signals, then the byte");
        let mut eof = scripted(vec![Err(interrupted())]);
        assert_eq!(
            read_uninterrupted(&mut eof, &mut buf).unwrap(),
            0,
            "then a clean EOF"
        );
        let mut timed_out = scripted(vec![
            Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
            Ok(1),
        ]);
        let error = read_uninterrupted(&mut timed_out, &mut buf).unwrap_err();
        assert_eq!(
            (error.kind(), timed_out.reads),
            (std::io::ErrorKind::WouldBlock, 1),
            "a timeout is not retried"
        );
    }
}
