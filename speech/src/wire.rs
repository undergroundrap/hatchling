//! What goes between Hatchling's broker and its speech program.
//!
//! It goes over the program's input and output, in pieces: each its length in
//! four bytes, the lowest first, and then that many bytes. An empty one says the
//! program is ready.
//!
//! Both programs have this file, the same in each, and a test of the speech
//! program's holds them to it.

use std::io::{Error, ErrorKind, Read, Write};

/// A second of sound, in bytes: 16,000 samples of 16 bits.
pub const SECOND: usize = 32_000;
/// The longest recording taken at once, in bytes: a minute.
pub const MOST: usize = 1_920_000;
/// How the answer to a recording starts, with the words heard after it.
pub const HEARD: u8 = 0;
/// How it starts when none were, with why after it.
pub const UNHEARD: u8 = 1;
/// How some of the sound of what's said starts: 24,000 samples a second of 16
/// bits are after it.
pub const SOUND: u8 = 2;
/// The most sound sent at once, in bytes: two seconds of it.
pub const SOUNDS: usize = 96_000;
/// The most said of why a sentence wasn't.
pub const WHY: usize = 512;
/// How it starts when a sentence wasn't said, with why after it.
pub const UNSAID: u8 = 3;
/// All that's sent when the whole of an answer has been said, or it was
/// stopped.
pub const SAID: u8 = 4;
/// How a piece of an answer to say starts, with some of its text after it.
pub const SAY: u8 = 5;
/// The answer's end: all that's sent then.
pub const END: u8 = 6;
/// Its end too, and no more of it is to be said.
pub const STOP: u8 = 7;
/// The most text taken at once, in bytes.
pub const TEXT: usize = 65_536;

/// The most bytes of words in a second of sound, and what an answer may have
/// beside them. Quick speech is about 20 letters a second, and no letter of the
/// languages heard takes more than two bytes.
const BYTES_A_SECOND: usize = 128;
const BYTES_BESIDE: usize = 256;

/// The most an answer to `bytes` of sound may hold, with how it starts.
#[must_use]
pub const fn most_said(bytes: usize) -> usize {
    bytes
        .div_ceil(SECOND)
        .saturating_mul(BYTES_A_SECOND)
        .saturating_add(BYTES_BESIDE)
}

/// The next piece, which may be at most `most` bytes. None when there are no
/// more.
///
/// # Errors
///
/// When it can't be read, stops partway, or says it's longer than `most`: what
/// follows can't be told from it any more.
pub fn read(from: &mut impl Read, most: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    let (first, rest) = length.split_at_mut(1);
    loop {
        match from.read(first) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            // retry-unbounded: it waits for the next piece, however long that takes.
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    from.read_exact(rest)?;
    let length = u32::from_le_bytes(length);
    let wanted = usize::try_from(length)
        .ok()
        .filter(|length| *length <= most)
        .ok_or_else(|| {
            let why = format!("a piece of {length} bytes, and {most} is the most");
            Error::new(ErrorKind::InvalidData, why)
        })?;
    // No more than has come is held, whatever the length says.
    let mut piece = Vec::new();
    from.by_ref()
        .take(u64::from(length))
        .read_to_end(&mut piece)?;
    if piece.len() < wanted {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(piece))
}

/// Writes `piece`, and sends it on its way.
///
/// # Errors
///
/// When it can't be written, or its length doesn't go in four bytes.
pub fn write(to: &mut impl Write, piece: &[u8]) -> std::io::Result<()> {
    let length = u32::try_from(piece.len()).map_err(|_| Error::from(ErrorKind::InvalidInput))?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(piece)?;
    to.flush()
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
