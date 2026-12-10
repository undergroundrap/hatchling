//! What the fuzz targets share (WO-050).

use std::collections::HashSet;
use std::fmt;

use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};

/// Whether `bytes` is one JSON value, with no key twice in any object.
///
/// `serde_json`'s own `Value` keeps the last of two equal keys, so a check
/// that reads one and a server that reads the other would disagree: this
/// reads every key, unescaped, as a server would.
#[must_use]
pub fn json_once(bytes: &[u8]) -> bool {
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    Once.deserialize(&mut reader).is_ok() && reader.end().is_ok()
}

/// A JSON value read whole, refused at a key seen twice in one object.
struct Once;

impl<'de> DeserializeSeed<'de> for Once {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, reader: D) -> Result<(), D::Error> {
        reader.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Once {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        while items.next_element_seed(Once)?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<(), A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = entries.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(A::Error::custom("a key twice"));
            }
            entries.next_value_seed(Once)?;
        }
        Ok(())
    }
}

/// The input's first `N` lines, read as text, and the rest as bytes: how
/// a target splits one input into a request's parts.
#[must_use]
pub fn lines<const N: usize>(data: &[u8]) -> ([String; N], &[u8]) {
    let mut rest = data;
    let parts = std::array::from_fn(|_| {
        let (line, after) = match rest.iter().position(|byte| *byte == b'\n') {
            Some(end) => (&rest[..end], &rest[end + 1..]),
            None => (rest, &rest[rest.len()..]),
        };
        rest = after;
        String::from_utf8_lossy(line).into_owned()
    });
    (parts, rest)
}

/// The most a frames input is (`-max_len` in the fuzz workflow): one frame
/// at its bound, its prefix and a little over.
pub const MAX_SENT_BYTES: usize = 70_000;

/// `data` sent whole from the one thread, then closed, and the end it's
/// read from; none only when the socket pair can't hold it without
/// blocking, which [`MAX_SENT_BYTES`] or less always fits.
///
/// A thread per input to write it left that thread's thread-locals for the
/// leak check to find, after a scoped join returned (#1124).
///
/// # Panics
///
/// When the socket pair can't be made or set up, so a run that can't send
/// anything fails instead of passing having checked nothing.
#[cfg(unix)]
#[must_use]
pub fn sent_whole(data: &[u8]) -> Option<std::os::unix::net::UnixStream> {
    use std::io::{ErrorKind, Write as _};
    let (sender, reader) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    sender.set_nonblocking(true).expect("a non-blocking sender");
    match (&sender).write_all(data) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::WouldBlock => return None,
        Err(error) => panic!("an input couldn't be sent: {error}"),
    }
    sender
        .shutdown(std::net::Shutdown::Write)
        .expect("the sender closed");
    Some(reader)
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    /// The longest input the frames target is given goes whole, so none is
    /// passed over for not fitting; one far longer is passed over without
    /// blocking.
    #[cfg(unix)]
    #[test]
    fn the_longest_frames_input_is_sent_whole() {
        let data: Vec<u8> = (0..MAX_SENT_BYTES)
            .map(|n| u8::try_from(n % 251).unwrap())
            .collect();
        let reader = sent_whole(&data).expect("held without blocking");
        let mut read = Vec::new();
        (&reader).read_to_end(&mut read).unwrap();
        assert_eq!(read, data);
        assert!(sent_whole(&[]).is_some());
        assert!(sent_whole(&vec![0; 64 << 20]).is_none());
    }

    #[test]
    fn a_key_twice_anywhere_is_refused() {
        assert!(json_once(br#"{"a":1,"b":[{"c":2,"d":null}]}"#));
        assert!(!json_once(br#"{"a":1,"a":2}"#));
        assert!(!json_once(br#"{"b":[{"c":2,"c":3}]}"#));
        assert!(!json_once(b"{} {}"));
        assert!(!json_once(b"not json"));
    }

    #[test]
    fn an_input_splits_into_lines_then_the_rest() {
        let ([a, b], rest) = lines::<2>(b"one\ntwo\nthe\nrest");
        assert_eq!(
            (a.as_str(), b.as_str(), rest),
            ("one", "two", &b"the\nrest"[..])
        );
        let ([a, b], rest) = lines::<2>(b"only");
        assert_eq!((a.as_str(), b.as_str(), rest), ("only", "", &b""[..]));
    }
}
