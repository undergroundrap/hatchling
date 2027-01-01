//! Keeps a credential out of what an upstream sends back.
//!
//! The proxy and the harness relay put the real credential into a
//! request at the boundary. An upstream that echoes it (an error message
//! quoting the request, a debugging endpoint) would hand it to the cell,
//! so every response is scrubbed: each verbatim occurrence of the
//! credential is overwritten with [`MASK`], byte for byte. The length is
//! kept, so `Content-Length` and chunk sizes stay right.
//!
//! A byte scan finds only the forms it looks for. So responses are
//! requested uncompressed, and a compressed one is refused (see
//! [`is_identity`]): compression would otherwise hide an echo.
//!
//! **The escaped forms ([`Forms`], #683).** A credential holding a byte
//! that JSON or URL-encoding may rewrite (anything but letters, digits and
//! `-._~`: a base64 token's `+`, `/` and `=`, a Basic credential's `:`)
//! is also looked for as an upstream may echo it:
//! - JSON-escaped, with `\/` for `/`;
//! - each such byte as `\u00XX`;
//! - percent-encoded.
//!
//! Each hex form is looked for in either case. A credential of letters,
//! digits, `-` and `_`, like today's model keys, has no other form.
//!
//! An upstream that re-encodes what it echoes otherwise (base64, hex) is
//! beyond a byte scan; that is a matter for the request policy, not this
//! module.
//!
//! **A reply as the agent reads it ([`echoed_in_reply`], WO-064).** An
//! echo split across a stream's events, which no one event holds whole,
//! or written in JSON escapes, is looked for in the reply put back
//! together by the agent's own assembler, its strings decoded.

use hatchling_core::{chat_stream, messages_stream, responses_stream};
use serde_json::Value;
use zeroize::Zeroizing;

/// The byte a scrubbed credential is overwritten with.
pub const MASK: u8 = b'*';

/// Whether URL- or JSON-encoding may rewrite `byte`: anything but the
/// bytes URL-encoding leaves as they are.
const fn rewritten(byte: u8) -> bool {
    !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~'))
}

/// `secret` with each byte `escape` rewrites written as it says, the rest
/// as they are: one of a credential's echoed forms.
fn written(secret: &[u8], escape: impl Fn(u8) -> Option<String>) -> Zeroizing<Vec<u8>> {
    let mut form = Zeroizing::new(Vec::with_capacity(secret.len().saturating_mul(6)));
    for &byte in secret {
        match escape(byte) {
            Some(escaped) => form.extend_from_slice(escaped.as_bytes()),
            None => form.push(byte),
        }
    }
    form
}

/// Every form of a credential an upstream may echo, the verbatim one
/// first: each a copy of the credential, wiped when dropped.
pub struct Forms {
    forms: Vec<Zeroizing<Vec<u8>>>,
}

impl Forms {
    /// The forms of `secret`: itself, and when it holds a byte JSON or
    /// URL-encoding may rewrite, its escaped forms too. None for an empty
    /// secret, which matches nothing.
    #[must_use]
    pub fn of(secret: &[u8]) -> Self {
        let mut forms = Vec::new();
        if secret.is_empty() {
            return Self { forms };
        }
        forms.push(Zeroizing::new(secret.to_vec()));
        if secret.iter().copied().any(rewritten) {
            // JSON's own escapes, `/` as `\/`; a control byte as `\u00XX`.
            forms.push(written(secret, |byte| match byte {
                b'"' => Some(String::from("\\\"")),
                b'\\' => Some(String::from("\\\\")),
                b'/' => Some(String::from("\\/")),
                byte if byte < 0x20 => Some(format!("\\u{byte:04x}")),
                _ => None,
            }));
            for upper in [false, true] {
                let hex = |byte: u8| {
                    if upper {
                        format!("{byte:02X}")
                    } else {
                        format!("{byte:02x}")
                    }
                };
                forms.push(written(secret, |byte| {
                    rewritten(byte).then(|| format!("\\u00{}", hex(byte)))
                }));
                forms.push(written(secret, |byte| {
                    rewritten(byte).then(|| format!("%{}", hex(byte)))
                }));
            }
        }
        let mut seen: Vec<Zeroizing<Vec<u8>>> = Vec::with_capacity(forms.len());
        for form in forms {
            if !seen.iter().any(|kept| **kept == *form) {
                seen.push(form);
            }
        }
        Self { forms: seen }
    }

    /// The longest form's length: what a stream must hold back, less one.
    #[must_use]
    pub fn longest(&self) -> usize {
        self.forms.iter().map(|form| form.len()).max().unwrap_or(0)
    }

    /// Overwrites every occurrence of every form in `bytes` with [`MASK`],
    /// and says whether there was one.
    pub fn scrub(&self, bytes: &mut [u8]) -> bool {
        let mut found = false;
        for form in &self.forms {
            found |= scrub_form(bytes, form);
        }
        found
    }
}

/// Overwrites every occurrence of `secret`, in each form an upstream may
/// echo it ([`Forms`]), in `bytes` with [`MASK`], and says whether there was
/// one. An empty secret matches nothing.
pub fn scrub(bytes: &mut [u8], secret: &[u8]) -> bool {
    Forms::of(secret).scrub(bytes)
}

/// Overwrites every verbatim occurrence of `secret` in `bytes`.
fn scrub_form(bytes: &mut [u8], secret: &[u8]) -> bool {
    if secret.is_empty() {
        return false;
    }
    let mut found = false;
    let mut start = 0;
    while let Some(at) = bytes.get(start..).and_then(|rest| {
        rest.windows(secret.len())
            .position(|window| window == secret)
    }) {
        let from = start.saturating_add(at);
        let to = from.saturating_add(secret.len());
        if let Some(hit) = bytes.get_mut(from..to) {
            hit.fill(MASK);
        }
        found = true;
        start = to;
    }
    found
}

/// [`scrub`] for text, such as a header line. The mask is ASCII, so text
/// stays text.
pub fn scrub_text(text: &mut String, secret: &[u8]) -> bool {
    let mut bytes = std::mem::take(text).into_bytes();
    let found = scrub(&mut bytes, secret);
    *text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    found
}

/// Whether a reply says `secret` in what the agent reads of it, once
/// put back together (WO-064 slice 3).
///
/// [`Forms::scrub`] finds an echo within the bytes. One split across a
/// stream's events, `"sk-or-v1-0a"` in one delta and the rest in the
/// next, the agent puts back together inside the cell; and one written
/// in JSON escapes (a letter as `\u0073`) the agent decodes. So the reply
/// is read as the agent reads it: a stream (by its body, as the agent
/// tells one, whatever its `Content-Type` says) put back together by the
/// very assemblers the agent uses ([`chat_stream::assemble`],
/// [`messages_stream::assemble`] and [`responses_stream::assemble`],
/// each, WO-066), anything
/// else read as JSON. What either says in pieces that a client shows as one
/// is read joined, too. Each string of that is looked for each of the
/// secret's [`Forms`], decoded, one at a time.
///
/// A string the agent decodes again is read again: a tool call's
/// arguments, JSON written inside a string, which the agent parses for
/// the tool. So any string that is itself JSON is read as JSON too, its
/// strings and its keys, [`MAX_INNER`] deep. No answer goes deeper: one
/// that does is taken to say the secret, where nothing reads.
///
/// A stream that doesn't assemble says what the agent would say of it:
/// its error, which for an error the provider sent mid-stream is the
/// provider's own words, decoded, and becomes the run's failure reason.
/// A body that isn't JSON says nothing here: the agent fails on it
/// without quoting it, and its bytes have had their scrub. Each string is
/// wiped when it's dropped; the assembler's own buffers are not, in the
/// authority that holds the credential itself.
///
/// It reads one reply: an upstream that splits the credential across two
/// replies, each said whole to the agent, is beyond it.
#[must_use]
pub fn echoed_in_reply(body: &[u8], secret: &[u8]) -> bool {
    let forms = Forms::of(secret);
    if chat_stream::is_stream(body) {
        // Read both ways: as a chat-completions stream and as a Messages
        // one (WO-066). Which one the agent reads it as is its provider's
        // setting, not the reply's say, so neither is left unread.
        let read = |reply: Result<Value, chat_stream::StreamError>| match reply {
            Ok(reply) => says(reply, &forms),
            Err(error) => says(Value::String(error.to_string()), &forms),
        };
        // Each is read joined too: a chat-completions one's thinking in
        // parts (#996), a Messages one (WO-066), a Responses one (slice 3).
        let chat = chat_stream::assemble(body);
        let thought = chat.as_ref().is_ok_and(|reply| joined_says(reply, &forms));
        let messages = messages_stream::assemble(body);
        let joined = messages
            .as_ref()
            .is_ok_and(|reply| joined_says(reply, &forms));
        let responses = responses_stream::assemble(body);
        let answered = responses
            .as_ref()
            .is_ok_and(|reply| joined_says(reply, &forms));
        // And each event whole, as JSON: what a reader that shows a stream
        // as it comes sees, whatever an assembler leaves out of the reply
        // it makes (an item as it was added, a text's own end, an end's
        // own output, or all a failed stream sent before it failed).
        read(chat)
            || thought
            || read(messages)
            || joined
            || read(responses)
            || answered
            || events_say(body, &forms)
    } else {
        // Joined as a stream's is: the agent reads both alike.
        serde_json::from_slice::<Value>(body)
            .is_ok_and(|reply| joined_says(&reply, &forms) || says(reply, &forms))
    }
}

/// Whether what `reply` says in pieces says a form of the secret once they're
/// joined, as a client shows them: a Messages reply's text blocks, and its
/// thinking; a Responses one's answer, text and refusal parts, its reasoning
/// summaries and its reasoning text; a chat-completions one's thinking in
/// parts ([`chat_stream::THINKING_PARTS`]), their text and their summaries.
/// What else a chat-completions reply says, it says as one string.
fn joined_says(reply: &Value, forms: &Forms) -> bool {
    let blocks = reply.get("content");
    let thinking = reply
        .pointer("/choices/0/message")
        .and_then(|message| message.get(chat_stream::THINKING_PARTS));
    [
        (blocks, "text"),
        (blocks, "thinking"),
        (thinking, "text"),
        (thinking, "summary"),
    ]
    .into_iter()
    .any(|(blocks, field)| says(Value::String(blocks_joined(blocks, field)), forms))
        || [
            ("message", "content"),
            ("reasoning", "summary"),
            ("reasoning", "content"),
        ]
        .into_iter()
        .any(|(kind, list)| says(Value::String(parts_joined(reply, kind, list)), forms))
}

/// The `field` of each of `blocks` that has one, joined in order: of a
/// Messages reply's content, a text block's `text`, a thinking block's
/// `thinking`.
fn blocks_joined(blocks: Option<&Value>, field: &str) -> String {
    blocks
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get(field).and_then(Value::as_str))
        .collect()
}

/// Each part in `list` of each of a Responses reply's output items of
/// type `kind`, its `text` or `refusal`, joined in order: every message's
/// text and refusals, every reasoning item's summary, or its text.
fn parts_joined(reply: &Value, kind: &str, list: &str) -> String {
    reply
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some(kind))
        .filter_map(|item| item.get(list).and_then(Value::as_array))
        .flatten()
        .filter_map(|part| {
            part.get("text")
                .or_else(|| part.get("refusal"))
                .and_then(Value::as_str)
        })
        .collect()
}

/// Whether any event of the stream `body`, its data read as JSON, says a
/// form of the secret in any string or key. An event whose data isn't
/// JSON says nothing here, as the assemblers read it.
fn events_say(body: &[u8], forms: &Forms) -> bool {
    // A line ends at `\r\n`, `\n` or a `\r` alone, as server-sent events
    // allow; an event's data lines are joined by a line break.
    let text = String::from_utf8_lossy(body)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut found = false;
    let mut data: Vec<&str> = Vec::new();
    for line in text.split('\n').chain(std::iter::once("")) {
        if line.is_empty() {
            if !data.is_empty() {
                if let Ok(event) = serde_json::from_str::<Value>(&data.join("\n")) {
                    found |= says(event, forms);
                }
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    found
}

/// How many times over JSON written inside a string is read: a tool call's
/// arguments are one, and a JSON file they write is two.
const MAX_INNER: usize = 8;

/// Whether any string or key in `value` says a form of the secret, as it
/// is or, when it is JSON itself, decoded again; or is JSON written inside
/// strings past [`MAX_INNER`]. Each string is taken out, wiped when
/// dropped, and scanned on its own.
///
/// A list of what's left to read, not a call within a call: how deep a
/// reply goes is its sender's to say, and a thread's stack isn't.
fn says(value: Value, forms: &Forms) -> bool {
    // A number says nothing, and a reply may hold millions.
    let speaks = |value: &Value| value.is_string() || value.is_array() || value.is_object();
    let mut left = vec![(value, 0_usize)];
    let mut found = false;
    while let Some((value, inner)) = left.pop() {
        let text = match value {
            Value::String(text) => text,
            Value::Array(items) => {
                left.extend(items.into_iter().filter(speaks).map(|item| (item, inner)));
                continue;
            }
            Value::Object(fields) => {
                for (name, field) in fields {
                    left.push((Value::String(name), inner));
                    if speaks(&field) {
                        left.push((field, inner));
                    }
                }
                continue;
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => continue,
        };
        let decoded = (inner <= MAX_INNER && text.trim_start().starts_with(['{', '[', '"']))
            .then(|| serde_json::from_str::<Value>(&text).ok())
            .flatten();
        if let Some(decoded) = decoded {
            // Past the bound it's refused, its strings wiped all the same.
            found |= inner == MAX_INNER;
            left.push((decoded, inner + 1));
        }
        let mut bytes = Zeroizing::new(text.into_bytes());
        found |= forms.scrub(&mut bytes);
    }
    found
}

/// Whether a `Content-Encoding` value leaves the body as it is, so a
/// scrub can see it.
#[must_use]
pub fn is_identity(content_encoding: &str) -> bool {
    content_encoding.trim().eq_ignore_ascii_case("identity")
}

/// Scrubs a stream that arrives in pieces.
///
/// A credential split across two pieces is still found, in any of its
/// [`Forms`]: up to the longest form's length less one is held back until
/// the next piece shows it doesn't start one.
pub struct Scrubber {
    forms: Forms,
    held: Zeroizing<Vec<u8>>,
    found: bool,
}

impl Scrubber {
    /// A scrubber for `secret`.
    #[must_use]
    pub fn new(secret: &[u8]) -> Self {
        Self {
            forms: Forms::of(secret),
            held: Zeroizing::new(Vec::new()),
            found: false,
        }
    }

    /// Takes the next piece. Returns the bytes that are now safe to pass
    /// on, scrubbed.
    ///
    /// Every buffer that holds unscrubbed bytes is made at the size it
    /// needs and never grown, so no copy of an echo is freed unwiped by a
    /// reallocation (#683): each is wiped when it's dropped.
    pub fn push(&mut self, piece: &[u8]) -> Vec<u8> {
        let mut joined = Zeroizing::new(Vec::with_capacity(
            self.held.len().saturating_add(piece.len()),
        ));
        joined.extend_from_slice(&self.held);
        joined.extend_from_slice(piece);
        self.found |= self.forms.scrub(&mut joined);
        let keep = self.forms.longest().saturating_sub(1).min(joined.len());
        let ready = joined.len().saturating_sub(keep);
        let (out, tail) = joined.split_at(ready);
        self.held = Zeroizing::new(tail.to_vec());
        out.to_vec()
    }

    /// Whether any piece so far held the credential.
    #[must_use]
    pub const fn found(&self) -> bool {
        self.found
    }

    /// Ends the stream: the bytes still held back, scrubbed.
    #[must_use]
    pub fn finish(mut self) -> Vec<u8> {
        std::mem::take(&mut *self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = b"sk-real-key-123";

    /// [`KEY`] as JSON text with its first letter escaped: what a JSON
    /// reader decodes to the key, though the bytes never say it.
    const ECHO: &str = r"\u0073k-real-key-123";

    #[test]
    fn every_occurrence_is_masked_and_the_length_kept() {
        let mut bytes = b"a sk-real-key-123 b sk-real-key-123sk-real-key-123 c".to_vec();
        let length = bytes.len();
        assert!(scrub(&mut bytes, KEY));
        assert_eq!(bytes.len(), length);
        assert_eq!(
            bytes,
            b"a *************** b ****************************** c".to_vec()
        );
    }

    #[test]
    fn nothing_to_scrub_leaves_the_bytes_alone() {
        let mut bytes = b"sk-real-key-12 sk-real-key-124 SK-REAL-KEY-123".to_vec();
        let before = bytes.clone();
        assert!(!scrub(&mut bytes, KEY));
        assert_eq!(bytes, before);
        // An empty secret matches nothing, and a secret longer than the
        // bytes can't be in them.
        assert!(!scrub(&mut bytes, b""));
        assert!(!scrub(&mut b"short".to_vec(), KEY));
        assert_eq!(bytes, before);
    }

    #[test]
    fn text_is_scrubbed_and_stays_text() {
        let mut header = String::from("X-Echo: Bearer sk-real-key-123, ünïcode");
        assert!(scrub_text(&mut header, KEY));
        assert_eq!(header, "X-Echo: Bearer ***************, ünïcode");
        let mut clean = String::from("X-Other: fine");
        assert!(!scrub_text(&mut clean, KEY));
        assert_eq!(clean, "X-Other: fine");
    }

    #[test]
    fn only_identity_counts_as_uncompressed() {
        for identity in ["identity", " Identity ", "IDENTITY"] {
            assert!(is_identity(identity), "{identity}");
        }
        for compressed in ["gzip", "br", "deflate", "zstd", "gzip, identity", ""] {
            assert!(!is_identity(compressed), "{compressed}");
        }
    }

    #[test]
    fn a_credential_split_across_any_two_pieces_is_found() {
        let stream = b"before sk-real-key-123 after";
        for split in 0..=stream.len() {
            let (first, second) = stream.split_at(split);
            let mut scrubber = Scrubber::new(KEY);
            let mut out = scrubber.push(first);
            out.extend(scrubber.push(second));
            assert!(scrubber.found(), "split at {split}");
            out.extend(scrubber.finish());
            assert_eq!(
                out,
                b"before *************** after".to_vec(),
                "split at {split}"
            );
        }
    }

    #[test]
    fn a_stream_byte_by_byte_comes_out_whole_and_scrubbed() {
        let stream = b"sk-real-key-123 then sk-real-key-12 then sk-real-key-123";
        let mut scrubber = Scrubber::new(KEY);
        let mut out = Vec::new();
        for byte in stream {
            out.extend(scrubber.push(std::slice::from_ref(byte)));
            // Never more than the credential's length less one is held.
            assert!(scrubber.held.len() < KEY.len());
        }
        out.extend(scrubber.finish());
        assert_eq!(
            out,
            b"*************** then sk-real-key-12 then ***************".to_vec()
        );
    }

    #[test]
    fn a_clean_stream_passes_unchanged_and_is_not_found() {
        let mut scrubber = Scrubber::new(KEY);
        let mut out = scrubber.push(b"hello ");
        out.extend(scrubber.push(b"world"));
        assert!(!scrubber.found());
        out.extend(scrubber.finish());
        assert_eq!(out, b"hello world".to_vec());
        // With no secret, nothing is held back.
        let mut open = Scrubber::new(b"");
        assert_eq!(open.push(b"abc"), b"abc".to_vec());
        assert!(open.finish().is_empty());
    }

    /// A token holding what JSON and URL-encoding rewrite (#683).
    const TOKEN: &[u8] = b"tok+en/abc==";

    /// Each form an upstream may echo the token in, as it would write it.
    const ECHOES: [&[u8]; 6] = [
        b"tok+en/abc==",
        b"tok+en\\/abc==",
        b"tok\\u002ben\\u002fabc\\u003d\\u003d",
        b"tok%2ben%2fabc%3d%3d",
        b"tok\\u002Ben\\u002Fabc\\u003D\\u003D",
        b"tok%2Ben%2Fabc%3D%3D",
    ];

    #[test]
    fn a_credential_with_bytes_that_get_escaped_has_each_escaped_form() {
        let forms = Forms::of(TOKEN);
        let kept: Vec<&[u8]> = forms.forms.iter().map(|form| form.as_slice()).collect();
        assert_eq!(kept, ECHOES);
        assert_eq!(forms.longest(), ECHOES[2].len());
        // Letters, digits, `-` and `_` (today's model keys): itself alone,
        // scanned as before.
        let plain = Forms::of(KEY);
        assert_eq!(plain.forms.len(), 1);
        assert_eq!(plain.longest(), KEY.len());
        assert_eq!(
            Forms::of(b"a.b~c").forms.len(),
            1,
            "unreserved bytes aren't rewritten"
        );
        assert_eq!(Forms::of(b"").longest(), 0);
        // JSON's own escapes for a quote, a backslash and a control byte.
        let json = Forms::of(b"a\"b\\c\x01d");
        assert!(
            json.forms
                .iter()
                .any(|form| form.as_slice() == b"a\\\"b\\\\c\\u0001d"),
            "JSON-escaped"
        );
        // A space is no control byte: JSON leaves it as it is.
        let spaced = Forms::of(b"a b/c");
        assert_eq!(
            spaced.forms.get(1).map(|form| form.as_slice()),
            Some(&b"a b\\/c"[..])
        );
    }

    /// Each escaped form is masked whole, its length kept.
    #[test]
    fn each_escaped_echo_is_masked() {
        for echo in ECHOES {
            let mut bytes = [b"{\"error\":\"", echo, b"\"}"].concat();
            let length = bytes.len();
            assert!(
                scrub(&mut bytes, TOKEN),
                "{}",
                String::from_utf8_lossy(echo)
            );
            assert_eq!(bytes.len(), length);
            let masked = [b"{\"error\":\"".as_slice(), &vec![MASK; echo.len()], b"\"}"].concat();
            assert_eq!(bytes, masked, "{}", String::from_utf8_lossy(echo));
            let mut text = String::from_utf8(echo.to_vec()).unwrap();
            assert!(scrub_text(&mut text, TOKEN));
            assert!(text.bytes().all(|byte| byte == MASK));
        }
    }

    /// And found split across any two pieces of a stream.
    #[test]
    fn each_escaped_echo_split_anywhere_is_found() {
        for echo in ECHOES {
            let stream = [b"before ".as_slice(), echo, b" after"].concat();
            let masked = [b"before ".as_slice(), &vec![MASK; echo.len()], b" after"].concat();
            for split in 0..=stream.len() {
                let (first, second) = stream.split_at(split);
                let mut scrubber = Scrubber::new(TOKEN);
                let mut out = scrubber.push(first);
                out.extend(scrubber.push(second));
                assert!(scrubber.found(), "split at {split}");
                out.extend(scrubber.finish());
                assert_eq!(out, masked, "split at {split}");
            }
        }
    }

    /// What's held between pieces is made at its size and never grown, so
    /// a reallocation never frees an unwiped copy of an echo (#683).
    #[test]
    fn what_is_held_is_never_grown() {
        let mut scrubber = Scrubber::new(TOKEN);
        let stream = [b"a long preamble ".as_slice(), ECHOES[2], b" and more"].concat();
        let mut out = Vec::new();
        for piece in stream.chunks(3) {
            out.extend(scrubber.push(piece));
            assert_eq!(
                scrubber.held.capacity(),
                scrubber.held.len(),
                "held exactly"
            );
            assert!(scrubber.held.len() < ECHOES[2].len());
        }
        out.extend(scrubber.finish());
        assert!(scrubber_found_in(&out));
    }

    /// Whether `out` shows a masked echo where the token's `\u` form was.
    fn scrubber_found_in(out: &[u8]) -> bool {
        out.windows(ECHOES[2].len())
            .any(|window| window.iter().all(|&byte| byte == MASK))
    }

    /// A stream whose events say `pieces`, one a delta of the first
    /// choice's content, then `[DONE]`.
    fn deltas(pieces: &[&str]) -> Vec<u8> {
        let mut chunks: Vec<Value> = pieces
            .iter()
            .map(|piece| {
                serde_json::json!({
                    "id": "gen-1",
                    "choices": [{"index": 0, "delta": {"content": piece}}],
                })
            })
            .collect();
        chunks.push(Value::from("[DONE]"));
        sent(&chunks)
    }

    /// A stream of `chunks`, each an event: a string as its text, anything
    /// else as JSON.
    fn sent(chunks: &[Value]) -> Vec<u8> {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            if let Value::String(text) = chunk {
                body.push_str(text);
            } else {
                body.push_str(&chunk.to_string());
            }
            body.push_str("\n\n");
        }
        body.into_bytes()
    }

    /// An echo split across events, which no event holds whole, is found
    /// in the events joined, wherever it's split; a clean stream isn't
    /// (WO-064 slice 3).
    #[test]
    fn an_echo_split_across_a_streams_events_is_found() {
        let key = std::str::from_utf8(KEY).unwrap();
        for at in 1..key.len() {
            let (first, rest) = key.split_at(at);
            let mut body = deltas(&["the key is ", first, rest, "."]);
            assert!(!scrub(&mut body, KEY), "no event holds it whole");
            assert!(echoed_in_reply(&body, KEY), "split at {at}");
        }
        let clean = deltas(&["sk-real", "-key-12", " and sk-real-key-12"]);
        assert!(!echoed_in_reply(&clean, KEY));
        assert!(!echoed_in_reply(&deltas(&["a", "b"]), b""));
    }

    /// So is one split across the pieces of a stream's thinking in parts, and
    /// its signature's: the agent joins them, and sends them back (#996).
    #[test]
    fn an_echo_split_across_thinking_in_parts_is_found() {
        let key = std::str::from_utf8(KEY).unwrap();
        let (first, rest) = key.split_at(5);
        let part = |part: Value| serde_json::json!({"choices": [{"index": 0, "delta": {"reasoning_details": [part]}}]});
        for (kind, field) in [("reasoning.text", "text"), ("reasoning.summary", "summary")] {
            let piece = |said: &str| part(serde_json::json!({"type": kind, field: said}));
            let body = sent(&[piece(first), piece(rest), Value::from("[DONE]")]);
            assert!(echoed_in_reply(&body, KEY), "{kind}");
            let clean = sent(&[piece(first), piece("."), Value::from("[DONE]")]);
            assert!(!echoed_in_reply(&clean, KEY), "{kind}");
        }
        let sealed = part(serde_json::json!({"type": "reasoning.encrypted", "data": key}));
        assert!(echoed_in_reply(
            &sent(&[sealed, Value::from("[DONE]")]),
            KEY
        ));
    }

    /// And one split across two parts, which no part says whole: read joined,
    /// as a Messages reply's blocks are, streamed or not, whatever stands
    /// between them.
    #[test]
    fn an_echo_split_across_separate_parts_of_thinking_is_found() {
        let key = std::str::from_utf8(KEY).unwrap();
        for (kind, field) in [("reasoning.text", "text"), ("reasoning.summary", "summary")] {
            let part = |said: &str, mark: &str| serde_json::json!({"type": kind, field: said, "signature": mark});
            let sealed = serde_json::json!({"type": "reasoning.encrypted", "data": "AAAA"});
            for at in 1..key.len() {
                let (first, rest) = key.split_at(at);
                for (rest, found) in [(rest, true), (".", false)] {
                    let parts = serde_json::json!([part(first, "s1"), sealed, part(rest, "s2")]);
                    let thinking = serde_json::json!({"reasoning_details": parts});
                    let whole = serde_json::json!({"choices": [{"message": thinking}]});
                    let stream = sent(&[
                        serde_json::json!({"choices": [{"index": 0, "delta": thinking}]}),
                        Value::from("[DONE]"),
                    ]);
                    for body in [whole.to_string().into_bytes(), stream] {
                        assert_eq!(echoed_in_reply(&body, KEY), found, "{kind} at {at}");
                    }
                }
            }
        }
    }

    /// A string is read as JSON says it, every escape decoded: a letter
    /// written `s` is an `s`, which the byte scan doesn't look for.
    #[test]
    fn an_echo_written_in_json_escapes_is_found() {
        let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"\\u0073k-real-key-\\u0031\\u00323\"}}]}\n\ndata: [DONE]\n\n";
        let mut scanned = body.to_vec();
        assert!(!scrub(&mut scanned, KEY), "no form the byte scan knows");
        assert!(echoed_in_reply(body, KEY));
        // A token with bytes JSON rewrites, escaped two ways and split.
        let split = b"data: {\"choices\":[{\"delta\":{\"content\":\"tok\\u002ben\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"\\/abc\\u003D=\"}}]}\n\ndata: [DONE]\n\n";
        let mut scanned = split.to_vec();
        assert!(!scrub(&mut scanned, TOKEN));
        assert!(echoed_in_reply(split, TOKEN));
    }

    /// JSON written inside a string is read inside as many strings as
    /// [`MAX_INNER`]; inside one more, the reply is refused unread.
    #[test]
    fn json_inside_strings_is_read_to_its_bound_and_refused_past_it() {
        let inside = |levels: usize, said: &str| {
            let mut json = format!("[\"{said}\"]");
            for _ in 0..levels {
                json = serde_json::json!([json]).to_string();
            }
            json.into_bytes()
        };
        for levels in 0..=MAX_INNER {
            assert!(!echoed_in_reply(&inside(levels, "hello"), KEY), "{levels}");
            assert!(echoed_in_reply(&inside(levels, ECHO), KEY), "{levels}");
        }
        assert!(echoed_in_reply(&inside(MAX_INNER + 1, "hello"), KEY));
        // However deep it goes: written as escapes, a level inside another
        // costs its sender little, and each is lists within lists too.
        let (open, close) = ("[".repeat(100), "]".repeat(100));
        let mut deep = String::from("[]");
        while deep.len() < 1 << 20 {
            let escaped = deep.replace('\\', "\\u005c").replace('"', "\\u0022");
            deep = format!("{open}\"{escaped}\"{close}");
        }
        assert!(echoed_in_reply(deep.as_bytes(), KEY));
        // Arrays in arrays, as deep as JSON is read, say nothing.
        let nested = format!("{open}{close}");
        assert!(!echoed_in_reply(nested.as_bytes(), KEY));
    }

    /// A chunk whose first choice has `delta`, at index 0.
    fn delta(delta: &Value) -> Value {
        serde_json::json!({"choices": [{"index": 0, "delta": delta}]})
    }

    /// A chunk carrying the tool-call parts `parts`.
    fn calls(parts: &Value) -> Value {
        delta(&serde_json::json!({ "tool_calls": parts }))
    }

    /// `chunks`, ended with `[DONE]`.
    fn done(chunks: &[Value]) -> Vec<u8> {
        let mut all = chunks.to_vec();
        all.push(Value::from("[DONE]"));
        sent(&all)
    }

    /// Each part of the reply is joined on its own, as the agent joins
    /// it: content split around thinking in between, a tool call's
    /// arguments split around another call's. The same halves in two
    /// parts aren't joined: the agent keeps them apart too.
    #[test]
    fn each_part_is_joined_as_the_agent_joins_it() {
        let thinking = done(&[
            delta(&serde_json::json!({"content": "sk-real-"})),
            delta(&serde_json::json!({"reasoning": "a thought"})),
            delta(&serde_json::json!({"content": "key-123"})),
        ]);
        assert!(echoed_in_reply(&thinking, KEY));
        let call = |index: u64, arguments: &str| {
            calls(&serde_json::json!([{"index": index, "function": {"arguments": arguments}}]))
        };
        let split = done(&[
            call(1, "{\"k\":\"sk-re"),
            call(2, "{}"),
            call(1, "al-key-123\"}"),
        ]);
        assert!(echoed_in_reply(&split, KEY));
        let apart = done(&[
            delta(&serde_json::json!({"content": "sk-real-"})),
            delta(&serde_json::json!({"reasoning": "key-123"})),
        ]);
        assert!(!echoed_in_reply(&apart, KEY));
    }

    /// Choices are taken as the agent takes them: the first at index 0,
    /// a later one at index 0 ignored, and one without an index taken
    /// for index 0 wherever it stands.
    #[test]
    fn choices_are_taken_as_the_agent_takes_them() {
        let twice = done(&[
            serde_json::json!({"choices": [
                {"index": 0, "delta": {"content": "sk-real-"}},
                {"index": 0, "delta": {"content": "noise"}},
            ]}),
            delta(&serde_json::json!({"content": "key-123"})),
        ]);
        assert!(
            echoed_in_reply(&twice, KEY),
            "the second index 0 is not joined in"
        );
        let unnumbered = done(&[
            serde_json::json!({"choices": [
                {"index": 1, "delta": {"content": "other"}},
                {"delta": {"content": "sk-real-"}},
            ]}),
            delta(&serde_json::json!({"content": "key-123"})),
        ]);
        assert!(
            echoed_in_reply(&unnumbered, KEY),
            "an unnumbered choice is index 0"
        );
    }

    /// A tool-call part is joined to the call the agent joins it to: by
    /// its id when it has no index, wherever it stands in its chunk.
    #[test]
    fn a_tool_call_part_is_joined_to_its_call() {
        let by_id = done(&[
            calls(&serde_json::json!([
                {"id": "z", "function": {"name": "f", "arguments": "{}"}},
                {"id": "a", "function": {"name": "g", "arguments": "{\"k\":\"sk-re"}},
            ])),
            calls(&serde_json::json!([{"id": "a", "function": {"arguments": "al-key-123\"}"}}])),
        ]);
        assert!(echoed_in_reply(&by_id, KEY));
    }

    /// Only what the agent reads is read: a field it never takes says
    /// nothing, wherever it comes.
    #[test]
    fn a_field_the_agent_never_reads_says_nothing() {
        let junk = done(&[
            serde_json::json!({"x": "sk-real-", "choices": []}),
            serde_json::json!({"x": "key-123", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
        ]);
        assert!(!echoed_in_reply(&junk, KEY));
    }

    /// What the agent decodes a second time is read a second time: a tool
    /// call's arguments, JSON inside a string, whose escapes only the
    /// agent's parse of them undoes, the secret as a value or as a key.
    #[test]
    fn a_tool_calls_arguments_are_read_as_the_agent_decodes_them() {
        let slash = char::from(92_u8);
        let as_value = format!("{{\"text\":\"{slash}u0073k-real-key-123\"}}");
        let as_key = format!("{{\"{slash}u0073k-real-key-123\":1}}");
        for arguments in [as_value, as_key] {
            let streamed = done(&[calls(
                &serde_json::json!([{"index": 0, "id": "a", "function": {"name": "f", "arguments": arguments}}]),
            )]);
            let mut scanned = streamed.clone();
            assert!(!scrub(&mut scanned, KEY), "no form the byte scan knows");
            assert!(echoed_in_reply(&streamed, KEY), "{arguments}");
            let whole = serde_json::json!({"choices": [{"message": {"tool_calls": [
                {"id": "a", "function": {"name": "f", "arguments": arguments}},
            ]}}]});
            assert!(
                echoed_in_reply(whole.to_string().as_bytes(), KEY),
                "{arguments}"
            );
        }
        // A key says what a value does.
        assert!(echoed_in_reply(b"{\"sk-real-key-123\":1}", KEY));
        // A string that isn't JSON is read once.
        assert!(!echoed_in_reply(b"{\"a\":\"{sk-real\"}", KEY));
    }

    /// The secret said more than once is still said: in two strings, in a
    /// key and its value, in two fields.
    #[test]
    fn a_secret_said_twice_is_said() {
        assert!(echoed_in_reply(
            b"[\"sk-real-key-123\",\"sk-real-key-123\"]",
            KEY
        ));
        assert!(echoed_in_reply(
            b"{\"sk-real-key-123\":\"sk-real-key-123\"}",
            KEY
        ));
        assert!(echoed_in_reply(
            b"{\"a\":\"sk-real-key-123\",\"b\":\"sk-real-key-123\"}",
            KEY
        ));
    }

    /// A stream that fails on an error the provider sends mid-stream says
    /// that error's words, decoded, as the agent's failure reason would:
    /// its message, or the whole error when it has no message.
    #[test]
    fn an_error_sent_mid_stream_says_what_the_agent_would() {
        let slash = char::from(92_u8);
        let message =
            format!("data: {{\"error\":{{\"message\":\"{slash}u0073k-real-key-123\"}}}}\n\n");
        let object = format!("data: {{\"error\":{{\"{slash}u0073k-real-key-123\":1}}}}\n\n");
        for body in [message, object] {
            let mut scanned = body.clone().into_bytes();
            assert!(!scrub(&mut scanned, KEY), "no form the byte scan knows");
            assert!(echoed_in_reply(body.as_bytes(), KEY), "{body}");
        }
        assert!(!echoed_in_reply(
            b"data: {\"error\":{\"message\":\"upstream failed\"}}\n\n",
            KEY
        ));
    }

    /// A reply the agent can't read says nothing: a stream that doesn't
    /// assemble (it fails there too, saying none of it), a body that isn't
    /// JSON. An unstreamed reply is read as JSON, its strings decoded.
    #[test]
    fn a_reply_the_agent_cannot_read_says_nothing() {
        assert!(!echoed_in_reply(
            b"data: sk-real\n\ndata: -key-123\n\n",
            KEY
        ));
        assert!(!echoed_in_reply(b"sk-real-key-123 is not JSON", KEY));
        let slash = char::from(92_u8);
        let whole = format!("{{\"error\":{{\"message\":\"{slash}u0073k-real-key-123\"}}}}");
        assert!(echoed_in_reply(whole.as_bytes(), KEY));
        assert!(!echoed_in_reply(
            b"{\"error\":{\"message\":\"sk-real\"}}",
            KEY
        ));
    }

    /// A Messages stream (WO-066): each event's data, typed, as the API
    /// sends them, starting the message and ending it.
    fn messages(events: &[Value]) -> Vec<u8> {
        let mut all = vec![serde_json::json!({"type": "message_start", "message": {
            "id": "msg_1", "role": "assistant", "content": [], "model": "claude-x", "usage": {"input_tokens": 3}
        }})];
        all.extend_from_slice(events);
        all.push(
            serde_json::json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
        );
        all.push(serde_json::json!({"type": "message_stop"}));
        let mut body = String::new();
        for event in &all {
            body.push_str("event: x\ndata: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        body.into_bytes()
    }

    /// A Messages block at `index`, started as `block`, with `deltas`.
    fn block(index: u64, block: &Value, deltas: &[Value]) -> Vec<Value> {
        let mut events = vec![
            serde_json::json!({"type": "content_block_start", "index": index, "content_block": block}),
        ];
        events.extend(
            deltas
                .iter()
                .map(|delta| serde_json::json!({"type": "content_block_delta", "index": index, "delta": delta})),
        );
        events.push(serde_json::json!({"type": "content_block_stop", "index": index}));
        events
    }

    /// An echo in a Messages stream is found as the agent's Messages
    /// provider would join it, wherever it's split (WO-066): in text, in
    /// thinking, in a tool call's input, escaped, and in an error.
    #[test]
    fn an_echo_in_a_messages_stream_is_found_however_its_split() {
        let key = std::str::from_utf8(KEY).unwrap();
        let text = serde_json::json!({"type": "text", "text": ""});
        let thinking = serde_json::json!({"type": "thinking", "thinking": "", "signature": ""});
        let call =
            serde_json::json!({"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}});
        for at in 1..key.len() {
            let (first, rest) = key.split_at(at);
            let piece = |kind: &str, field: &str, part: &str| serde_json::json!({"type": kind, field: part});
            for (start, kind, field) in [
                (&text, "text_delta", "text"),
                (&thinking, "thinking_delta", "thinking"),
                (&thinking, "signature_delta", "signature"),
            ] {
                let mut body = messages(&block(
                    0,
                    start,
                    &[piece(kind, field, first), piece(kind, field, rest)],
                ));
                assert!(!scrub(&mut body, KEY), "no event holds it whole");
                assert!(echoed_in_reply(&body, KEY), "{kind} split at {at}");
            }
            // A tool call's input, split as JSON text: the key a value, or
            // a key of the input.
            for (head, tail) in [
                (format!("{{\"k\": \"{first}"), format!("{rest}\"}}")),
                (format!("{{\"{first}"), format!("{rest}\": 1}}")),
            ] {
                let body = messages(&block(
                    0,
                    &call,
                    &[
                        piece("input_json_delta", "partial_json", &head),
                        piece("input_json_delta", "partial_json", &tail),
                    ],
                ));
                assert!(echoed_in_reply(&body, KEY), "input split at {at}");
            }
        }
        // Escaped, so the bytes never say it: a letter as `\u0073`.
        let escaped = messages(&block(
            0,
            &call,
            &[
                serde_json::json!({"type": "input_json_delta", "partial_json": r#"{"k": "\u0073k-real-key-123"}"#}),
            ],
        ));
        let mut scanned = escaped.clone();
        assert!(!scrub(&mut scanned, KEY));
        assert!(echoed_in_reply(&escaped, KEY));
        // A block that came whole, and an error the provider sent mid-stream.
        let whole = messages(&block(
            0,
            &serde_json::json!({"type": "text", "text": "sk-real-key-123"}),
            &[],
        ));
        assert!(echoed_in_reply(&whole, KEY));
        let error = br#"event: error
data: {"type":"error","error":{"type":"api_error","message":"bad key sk-real-\u006bey-123"}}

"#;
        assert!(echoed_in_reply(error, KEY));
    }

    #[test]
    fn a_messages_replys_blocks_are_read_joined_as_a_client_shows_them() {
        let text = serde_json::json!({"type": "text", "text": ""});
        let thinking = serde_json::json!({"type": "thinking", "thinking": "", "signature": ""});
        // A clean Messages stream; halves in two text blocks, or two
        // thinking blocks, which a client shows as one; and halves in a
        // text block and a thinking one, which it keeps apart.
        let clean = messages(&block(
            0,
            &text,
            &[serde_json::json!({"type": "text_delta", "text": "sk-real and key-123"})],
        ));
        assert!(!echoed_in_reply(&clean, KEY));
        let mut apart = block(
            0,
            &text,
            &[serde_json::json!({"type": "text_delta", "text": "sk-real-"})],
        );
        apart.extend(block(
            1,
            &text,
            &[serde_json::json!({"type": "text_delta", "text": "key-123"})],
        ));
        assert!(echoed_in_reply(&messages(&apart), KEY));
        let mut thought = block(
            0,
            &thinking,
            &[serde_json::json!({"type": "thinking_delta", "thinking": "sk-real-"})],
        );
        thought.extend(block(
            1,
            &text,
            &[serde_json::json!({"type": "text_delta", "text": "no"})],
        ));
        thought.extend(block(
            2,
            &thinking,
            &[serde_json::json!({"type": "thinking_delta", "thinking": "key-123"})],
        ));
        assert!(echoed_in_reply(&messages(&thought), KEY));
        // Both joined readings say it: still said.
        let mut both = apart.clone();
        both.extend(block(
            2,
            &thinking,
            &[serde_json::json!({"type": "thinking_delta", "thinking": "sk-real-"})],
        ));
        both.extend(block(
            3,
            &thinking,
            &[serde_json::json!({"type": "thinking_delta", "thinking": "key-123"})],
        ));
        assert!(echoed_in_reply(&messages(&both), KEY));
        let mut mixed = block(
            0,
            &thinking,
            &[serde_json::json!({"type": "thinking_delta", "thinking": "sk-real-"})],
        );
        mixed.extend(block(
            1,
            &text,
            &[serde_json::json!({"type": "text_delta", "text": "key-123"})],
        ));
        assert!(!echoed_in_reply(&messages(&mixed), KEY));
    }

    /// A Responses stream (slice 3): each event's data, typed, as the API
    /// sends them, starting the response, then `items`, each added, its
    /// deltas and finished, then completing it.
    fn responses(items: &[(Value, Vec<Value>, Value)]) -> Vec<u8> {
        let response = serde_json::json!({"id": "resp_1", "object": "response", "model": "gpt-x", "status": "in_progress", "output": []});
        let mut all = vec![serde_json::json!({"type": "response.created", "response": response})];
        for (index, (started, deltas, whole)) in items.iter().enumerate() {
            all.push(serde_json::json!({"type": "response.output_item.added", "output_index": index, "item": started}));
            for delta in deltas {
                let mut delta = delta.clone();
                if let Some(fields) = delta.as_object_mut() {
                    fields.insert(String::from("output_index"), serde_json::json!(index));
                }
                all.push(delta);
            }
            all.push(serde_json::json!({"type": "response.output_item.done", "output_index": index, "item": whole}));
        }
        let mut end = response;
        if let Some(fields) = end.as_object_mut() {
            fields.insert(String::from("status"), serde_json::json!("completed"));
            fields.insert(
                String::from("usage"),
                serde_json::json!({"input_tokens": 3, "output_tokens": 2}),
            );
        }
        all.push(serde_json::json!({"type": "response.completed", "response": end}));
        let mut body = String::new();
        for event in &all {
            body.push_str("event: x\ndata: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        body.into_bytes()
    }

    /// A Responses delta of `kind`, its part at `part` when it names one.
    fn spelled(kind: &str, part: Option<(&str, u64)>, text: &str) -> Value {
        let mut delta =
            serde_json::json!({"type": format!("response.{kind}.delta"), "delta": text});
        if let (Some((field, index)), Some(fields)) = (part, delta.as_object_mut()) {
            fields.insert(String::from(field), serde_json::json!(index));
        }
        delta
    }

    /// An item as it starts, its delta's kind and part, and the item
    /// finished.
    type Spelled = (Value, &'static str, Option<(&'static str, u64)>, Value);

    /// Each item kind whose deltas spell a part out, finished saying
    /// `said`.
    fn spelled_items(said: &str) -> Vec<Spelled> {
        vec![
            (
                serde_json::json!({"type": "message", "id": "msg_1", "role": "assistant", "content": []}),
                "output_text",
                Some(("content_index", 0)),
                serde_json::json!({"type": "message", "id": "msg_1", "role": "assistant",
                                   "content": [{"type": "output_text", "text": said}]}),
            ),
            (
                serde_json::json!({"type": "message", "id": "msg_1", "role": "assistant", "content": []}),
                "refusal",
                Some(("content_index", 0)),
                serde_json::json!({"type": "message", "id": "msg_1", "role": "assistant",
                                   "content": [{"type": "refusal", "refusal": said}]}),
            ),
            (
                serde_json::json!({"type": "reasoning", "id": "rs_1", "summary": []}),
                "reasoning_summary_text",
                Some(("summary_index", 0)),
                serde_json::json!({"type": "reasoning", "id": "rs_1",
                                   "summary": [{"type": "summary_text", "text": said}]}),
            ),
            (
                serde_json::json!({"type": "reasoning", "id": "rs_1", "summary": []}),
                "reasoning_text",
                Some(("content_index", 0)),
                serde_json::json!({"type": "reasoning", "id": "rs_1", "summary": [],
                                   "content": [{"type": "reasoning_text", "text": said}]}),
            ),
            (
                serde_json::json!({"type": "custom_tool_call", "id": "ct_1", "call_id": "c", "name": "n", "input": ""}),
                "custom_tool_call_input",
                None,
                serde_json::json!({"type": "custom_tool_call", "id": "ct_1", "call_id": "c", "name": "n", "input": said}),
            ),
        ]
    }

    /// An echo in a Responses stream is found as the agent's Responses
    /// provider would read it, wherever it's split (slice 3): in text, a
    /// refusal, reasoning, a custom tool's input, a function call's
    /// arguments, escaped, and in an error. A finished item must say what
    /// its deltas spelled out, so one split across deltas is whole in it
    /// too; the parts joined across items are read in the next test.
    #[test]
    fn an_echo_in_a_responses_stream_is_found_however_its_split() {
        let key = std::str::from_utf8(KEY).unwrap();
        let call = |arguments: &str| {
            serde_json::json!({"type": "function_call", "id": "fc_1", "call_id": "call_1",
                               "name": "f", "arguments": arguments})
        };
        for at in 1..key.len() {
            let (first, rest) = key.split_at(at);
            for (started, kind, part, whole) in spelled_items(key) {
                let mut body = responses(&[(
                    started,
                    vec![spelled(kind, part, first), spelled(kind, part, rest)],
                    whole,
                )]);
                assert!(echoed_in_reply(&body, KEY), "{kind} split at {at}");
                // The finished item holds it whole, so the bytes say it too.
                assert!(scrub(&mut body, KEY), "{kind}");
            }
            // A function call's arguments, split as JSON text: the key a
            // value, or a key of the arguments.
            for (head, tail) in [
                (format!("{{\"k\": \"{first}"), format!("{rest}\"}}")),
                (format!("{{\"{first}"), format!("{rest}\": 1}}")),
            ] {
                let body = responses(&[(
                    call(""),
                    vec![
                        spelled("function_call_arguments", None, &head),
                        spelled("function_call_arguments", None, &tail),
                    ],
                    call(&format!("{head}{tail}")),
                )]);
                assert!(echoed_in_reply(&body, KEY), "arguments split at {at}");
            }
        }
        // Escaped, so the bytes never say it: a letter as `\u0073`.
        let arguments = r#"{"k": "\u0073k-real-key-123"}"#;
        let escaped = responses(&[(
            call(""),
            vec![spelled("function_call_arguments", None, arguments)],
            call(arguments),
        )]);
        let mut scanned = escaped.clone();
        assert!(!scrub(&mut scanned, KEY));
        assert!(echoed_in_reply(&escaped, KEY));
        // An error the provider sent mid-stream, and a response that failed.
        let error = br#"event: error
data: {"type":"error","code":"server_error","message":"bad key sk-real-\u006bey-123"}

"#;
        assert!(echoed_in_reply(error, KEY));
        let failed = br#"event: response.failed
data: {"type":"response.failed","response":{"status":"failed","error":{"code":"server_error","message":"bad key sk-real-\u006bey-123"}}}

"#;
        assert!(echoed_in_reply(failed, KEY));
    }

    #[test]
    fn a_responses_replys_answer_and_summaries_are_read_joined_as_a_client_shows_them() {
        let message = |parts: &[&str]| {
            let content: Vec<Value> = parts
                .iter()
                .map(|text| serde_json::json!({"type": "output_text", "text": text}))
                .collect();
            serde_json::json!({"type": "message", "role": "assistant", "content": content})
        };
        let summary = |parts: &[&str]| {
            let summary: Vec<Value> = parts
                .iter()
                .map(|text| serde_json::json!({"type": "summary_text", "text": text}))
                .collect();
            serde_json::json!({"type": "reasoning", "summary": summary})
        };
        let whole = |item: Value| (item.clone(), Vec::new(), item);
        // Clean; halves in two text parts, or in two messages, or in two
        // summary parts, which a client shows as one; and halves in the
        // answer and a summary, which it keeps apart.
        let clean = responses(&[whole(message(&["sk-real and key-123"]))]);
        assert!(!echoed_in_reply(&clean, KEY));
        for joined in [
            responses(&[whole(message(&["sk-real-", "key-123"]))]),
            responses(&[
                whole(message(&["sk-real-"])),
                whole(summary(&["no"])),
                whole(message(&["key-123"])),
            ]),
            responses(&[whole(summary(&["sk-real-", "key-123"]))]),
            responses(&[
                whole(summary(&["sk-real-"])),
                whole(message(&["no"])),
                whole(summary(&["key-123"])),
            ]),
        ] {
            let mut bytes = joined.clone();
            assert!(!scrub(&mut bytes, KEY), "no string holds it whole");
            assert!(echoed_in_reply(&joined, KEY));
        }
        let mixed = responses(&[whole(summary(&["sk-real-"])), whole(message(&["key-123"]))]);
        assert!(!echoed_in_reply(&mixed, KEY));
        // A refusal is shown with the answer's text; reasoning text parts
        // are shown as one.
        let refused = serde_json::json!({"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": "sk-real-"},
            {"type": "refusal", "refusal": "key-123"}
        ]});
        let thought = serde_json::json!({"type": "reasoning", "summary": [], "content": [
            {"type": "reasoning_text", "text": "sk-real-"},
            {"type": "reasoning_text", "text": "key-123"}
        ]});
        for joined in [responses(&[whole(refused)]), responses(&[whole(thought)])] {
            let mut bytes = joined.clone();
            assert!(!scrub(&mut bytes, KEY), "no string holds it whole");
            assert!(echoed_in_reply(&joined, KEY));
        }
    }

    /// A reply that isn't a stream is read joined as a stream's is: halves in
    /// two of what a client shows as one, for each API, and none for what it
    /// keeps apart.
    #[test]
    fn a_reply_that_isnt_a_stream_is_read_joined_too() {
        let messages = |blocks: Value| serde_json::json!({"type": "message", "content": blocks});
        let responses = |items: Value| serde_json::json!({"status": "completed", "output": items});
        // An item of a Responses reply, its `list` holding each of `parts`.
        let item = |kind: &str, list: &str, field: &str, parts: &[&str]| {
            let parts: Vec<Value> = parts
                .iter()
                .map(|part| serde_json::json!({field: part}))
                .collect();
            serde_json::json!({"type": kind, list: parts})
        };
        let (one, two) = ("sk-real-", "key-123");
        for reply in [
            messages(serde_json::json!([{"type": "text", "text": one},
                {"type": "tool_use", "input": {}}, {"type": "text", "text": two}])),
            messages(serde_json::json!([{"type": "thinking", "thinking": one},
                {"type": "text", "text": "no"}, {"type": "thinking", "thinking": two}])),
            responses(serde_json::json!([item(
                "message",
                "content",
                "text",
                &[one, two]
            )])),
            responses(serde_json::json!([
                item("message", "content", "text", &[one]),
                item("reasoning", "summary", "text", &["no"]),
                item("message", "content", "refusal", &[two])
            ])),
            responses(serde_json::json!([item(
                "reasoning",
                "summary",
                "text",
                &[one, two]
            )])),
            responses(serde_json::json!([item(
                "reasoning",
                "content",
                "text",
                &[one, two]
            )])),
            // A chat completion says it in one string.
            serde_json::json!({"choices": [{"message": {"content": "sk-real-key-123"}}]}),
        ] {
            let said = echoed_in_reply(reply.to_string().as_bytes(), KEY);
            assert!(said, "{reply}");
        }
        for reply in [
            messages(serde_json::json!([{"type": "thinking", "thinking": one},
                {"type": "text", "text": two}])),
            responses(serde_json::json!([
                item("reasoning", "summary", "text", &[one]),
                item("message", "content", "text", &[two])
            ])),
            serde_json::json!({"choices": [{"message": {"content": "sk-real and key-123"}}]}),
        ] {
            let said = echoed_in_reply(reply.to_string().as_bytes(), KEY);
            assert!(!said, "{reply}");
        }
    }

    /// An echo the assembled reply leaves out is found in the event that
    /// says it (slice 3): in an item as it was added, in a text's own end,
    /// in an end's own output, or before a response that failed. Each is
    /// written with a JSON escape, so the bytes never say it.
    #[test]
    fn an_echo_in_any_event_of_a_stream_is_found() {
        let sse = |events: &[Value]| {
            let mut body = String::new();
            for event in events {
                body.push_str("data: ");
                body.push_str(&event.to_string());
                body.push_str("\n\n");
            }
            body.replace("ESCAPED", ECHO).into_bytes()
        };
        let message = |said: &str| {
            serde_json::json!({"type": "message", "id": "msg_1", "role": "assistant",
                               "content": [{"type": "output_text", "text": said}]})
        };
        let created =
            serde_json::json!({"type": "response.created", "response": {"status": "in_progress"}});
        let added = |item: Value| serde_json::json!({"type": "response.output_item.added", "output_index": 0, "item": item});
        let done = serde_json::json!({"type": "response.output_item.done", "output_index": 0, "item": message("ok")});
        let completed = |output: Value| serde_json::json!({"type": "response.completed", "response": {"status": "completed", "output": output}});
        for body in [
            sse(&[
                created.clone(),
                added(message("ESCAPED")),
                done.clone(),
                completed(serde_json::json!([])),
            ]),
            sse(&[
                created.clone(),
                added(message("")),
                serde_json::json!({"type": "response.output_text.done", "output_index": 0, "text": "ESCAPED"}),
                done,
                completed(serde_json::json!([])),
            ]),
            sse(&[
                created.clone(),
                completed(serde_json::json!([message("ESCAPED")])),
            ]),
            sse(&[
                created,
                added(message("ESCAPED")),
                serde_json::json!({"type": "response.failed", "response": {"status": "failed"}}),
            ]),
        ] {
            let shown = String::from_utf8_lossy(&body).into_owned();
            assert!(shown.contains(ECHO), "{shown}");
            let mut bytes = body.clone();
            assert!(!scrub(&mut bytes, KEY), "the bytes never say it: {shown}");
            assert!(echoed_in_reply(&body, KEY), "{shown}");
        }
    }
}
