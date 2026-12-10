//! The session's frames (`hatchling-core/src/framing.rs`): the input as the
//! bytes a peer sends, then closes.
//!
//! Checked: no panic; nothing sent reads as no frame; a frame read is the
//! length its prefix declares, at most `MAX_FRAME_BYTES`, and the bytes
//! after the prefix; a declared length over the bound is refused.
//!
//! The input is sent whole before it's read, from the one thread
//! ([`hatchling_fuzz::sent_whole`], #1124). One too long to hold isn't
//! tried; one within the workflow's `-max_len` always fits, or it's a crash.
#![no_main]

use hatchling_core::framing::{MAX_FRAME_BYTES, read_frame_or_eof};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some(reader) = hatchling_fuzz::sent_whole(data) else {
        assert!(
            data.len() > hatchling_fuzz::MAX_SENT_BYTES,
            "an input within the bound couldn't be sent whole"
        );
        return;
    };
    let read = read_frame_or_eof(&reader);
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
