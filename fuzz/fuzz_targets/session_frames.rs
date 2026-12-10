//! The session's frames (`hatchling-core/src/framing.rs`): the input as the
//! bytes a peer sends, then closes.
//!
//! Checked: no panic; nothing sent reads as no frame; a frame read is the
//! length its prefix declares, at most `MAX_FRAME_BYTES`, and the bytes
//! after the prefix; a declared length over the bound is refused.
#![no_main]

use std::io::{Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

use hatchling_core::framing::{MAX_FRAME_BYTES, read_frame_or_eof};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (sender, reader) = UnixStream::pair().expect("a socket pair");
    let read = std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = (&sender).write_all(data);
            let _ = sender.shutdown(Shutdown::Write);
        });
        let read = read_frame_or_eof(&reader);
        // What's left is read too, so the sender finishes.
        let _ = (&reader).read_to_end(&mut Vec::new());
        read
    });
    let declared = data
        .get(..4)
        .map(|prefix| u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize);
    match read {
        Ok(None) => assert!(data.is_empty(), "something sent was read as nothing"),
        Ok(Some(frame)) => {
            let declared = declared.expect("a frame has a prefix");
            assert!(frame.len() <= MAX_FRAME_BYTES);
            assert_eq!(frame.len(), declared);
            assert_eq!(&frame[..], &data[4..4 + declared]);
        }
        Err(_) => assert!(
            declared.is_none_or(|declared| declared > MAX_FRAME_BYTES || data.len() < 4 + declared),
            "a whole frame within the bound was refused"
        ),
    }
});
