use super::*;

/// Gives its bytes one at a time, with an interruption before each.
struct Slow<'b>(&'b [u8], bool);

impl Read for Slow<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.1 = !self.1;
        if self.1 {
            return Err(ErrorKind::Interrupted.into());
        }
        let Some(((first, rest), slot)) = self.0.split_first().zip(into.first_mut()) else {
            return Ok(0);
        };
        *slot = *first;
        self.0 = rest;
        Ok(1)
    }
}

#[test]
fn what_is_written_is_read_back() {
    let mut line = Vec::new();
    for piece in [&b"hello"[..], b"", b"you"] {
        write(&mut line, piece).unwrap();
    }
    assert_eq!(line.get(..9), Some(&b"\x05\0\0\0hello"[..]));
    let mut from = Slow(&line, false);
    assert_eq!(read(&mut from, 5).unwrap().unwrap(), b"hello");
    assert_eq!(read(&mut from, 5).unwrap().unwrap(), b"");
    assert_eq!(read(&mut from, 5).unwrap().unwrap(), b"you");
    assert!(read(&mut from, 5).unwrap().is_none());
    assert!(read(&mut from, 5).unwrap().is_none());
}

#[test]
fn a_piece_too_long_is_refused_before_it_is_read() {
    let mut from = &b"\x06\0\0\0hello!"[..];
    let why = read(&mut from, 5).unwrap_err();
    assert_eq!(why.kind(), ErrorKind::InvalidData);
    assert!(why.to_string().contains("6 bytes, and 5"), "{why}");
    assert_eq!(from, b"hello!");
    assert_eq!(
        read(&mut &b"\xff\xff\xff\xff"[..], 5).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn one_that_stops_partway_is_an_error() {
    for cut in [&b"\x05"[..], b"\x05\0\0", b"\x05\0\0\0", b"\x05\0\0\0hell"] {
        let error = read(&mut &*cut, 5).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "{cut:?}");
    }
}

/// Fails once, as a pipe that's broken does, and then has nothing.
struct Broken(bool);

impl Read for Broken {
    fn read(&mut self, _into: &mut [u8]) -> std::io::Result<usize> {
        if std::mem::replace(&mut self.0, true) {
            Ok(0)
        } else {
            Err(ErrorKind::BrokenPipe.into())
        }
    }
}

/// Only an interruption is tried again.
#[test]
fn one_that_cant_be_read_is_an_error_and_not_the_end() {
    let error = read(&mut Broken(false), 5).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BrokenPipe);
}

#[test]
fn an_answer_holds_so_much_for_each_second_begun() {
    assert_eq!(most_said(2), 384);
    assert_eq!(most_said(SECOND), 384);
    assert_eq!(most_said(SECOND + 2), 512);
    assert_eq!(most_said(MOST), 7936);
}
