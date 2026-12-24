//! Nothing the browser sent is left in memory the host frees.
//!
//! A one-time code, or what's typed into a site, can pass through the host
//! on its way to the broker. The allocator below is the vault's
//! (`hatchling-vault/tests/freed_memory.rs`): it zeroes every block it
//! hands out, so a freed block holds only what was written in its own life;
//! copies on every `realloc`, as a growing buffer may; and, on a thread that
//! armed it, scans each block it frees for any [`WINDOW`]-byte stretch of
//! what was typed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::net::UnixListener;
use std::time::Duration;

use hatchling_host::websocket::{Frame, read_frame};

/// The shortest stretch of [`TYPED`] that counts as a copy.
const WINDOW: usize = 12;

/// What the browser sends. No stretch of it is anywhere else.
const TYPED: &[u8; 40] = b"plover-7f3a-91c2-0d4e-b6a8-nightjar-55e1";

/// How the browser masks it.
const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];

thread_local! {
    /// Whether this thread's frees are scanned.
    static ARMED: Cell<bool> = const { Cell::new(false) };
    /// Whether one of them held a stretch of what was typed.
    static FOUND: Cell<bool> = const { Cell::new(false) };
}

/// Scans the `size` bytes at `ptr` if this thread is armed.
#[allow(
    unsafe_code,
    reason = "reads a block its owner is freeing, from the test allocator below"
)]
fn scan(ptr: *mut u8, size: usize) {
    if !ARMED.try_with(Cell::get).unwrap_or(false) {
        return;
    }
    // SAFETY: the caller frees `size` bytes at `ptr`, which it allocated and
    // still owns; nothing else writes them meanwhile.
    let block = unsafe { std::slice::from_raw_parts(ptr, size) };
    let held = block
        .windows(WINDOW)
        .any(|at| TYPED.windows(WINDOW).any(|part| part == at));
    if held {
        FOUND.with(|found| found.set(true));
    }
}

/// The system allocator, scanning what armed threads free.
struct Scanning;

#[allow(
    unsafe_code,
    reason = "test-only GlobalAlloc: delegates to System, and reads each block it is handed back before freeing it"
)]
// SAFETY: every call delegates to the system allocator with the caller's
// layout; `realloc` allocates, copies and frees through it, which is a valid
// `realloc`; the scan only reads a block its owner is freeing.
unsafe impl GlobalAlloc for Scanning {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegation with the caller's layout.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        scan(ptr, layout.size());
        // SAFETY: delegation; `ptr` came from this allocator with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let Ok(grown) = Layout::from_size_align(new_size, layout.align()) else {
            return std::ptr::null_mut();
        };
        // SAFETY: delegation with a valid layout.
        let new = unsafe { System.alloc_zeroed(grown) };
        if !new.is_null() {
            // SAFETY: both blocks are live, distinct, and at least this long.
            unsafe { std::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size)) };
            // SAFETY: as `dealloc`: the old block is freed, after its scan.
            unsafe { self.dealloc(ptr, layout) };
        }
        new
    }
}

#[global_allocator]
static SCANNING: Scanning = Scanning;

/// Runs `operation` armed: whether a block it freed held what was typed.
fn leaves_a_copy(operation: impl FnOnce()) -> bool {
    FOUND.with(|found| found.set(false));
    ARMED.with(|armed| armed.set(true));
    operation();
    ARMED.with(|armed| armed.set(false));
    FOUND.with(Cell::get)
}

/// A browser's frame of `payload`, whole, its first byte `first`: the
/// payload is masked, so the frame itself holds nothing to find.
fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let length = u8::try_from(payload.len()).unwrap_or(125);
    let mut frame = vec![first, 0x80 + length];
    frame.extend_from_slice(&MASK);
    frame.extend(payload.iter().zip(MASK.iter().cycle()).map(|(b, k)| b ^ k));
    frame
}

#[test]
fn the_scanner_finds_a_copy_left_behind_and_not_one_wiped() {
    // A control: without it, a scanner that sees nothing passes everything.
    assert!(leaves_a_copy(|| drop(TYPED.to_vec())));
    assert!(!leaves_a_copy(|| drop(zeroize::Zeroizing::new(
        TYPED.to_vec()
    ))));
}

#[test]
fn a_frame_read_and_dropped_leaves_no_copy() {
    for (what, first) in [("text", 0x81), ("a ping", 0x89)] {
        let sent = frame(first, TYPED);
        let left = leaves_a_copy(|| {
            let whole = match read_frame(&mut &sent[..]) {
                Ok(Frame::Text(payload) | Frame::Ping(payload)) => payload.as_slice() == TYPED,
                Ok(Frame::Close | Frame::Pong) | Err(_) => false,
            };
            assert!(whole, "{what} wasn't read as it was sent");
        });
        assert!(!left, "{what} left a copy");
    }
}

#[test]
fn a_frame_refused_or_passed_over_leaves_no_copy() {
    let mut not_text = TYPED.to_vec();
    not_text.push(0xff);
    let mut unlike = frame(0x81, TYPED);
    // Sent as it is, under a mask that changes nothing, and cut short: what
    // had arrived is wiped too. A slice alone gives nothing of what it can't
    // give whole; chained, it gives what it has, as a connection does.
    unlike.splice(2..6, [0; 4]);
    unlike.truncate(6);
    unlike.extend_from_slice(TYPED.split_last().map_or(&[][..], |(_, most)| most));
    for (what, sent) in [
        ("text that isn't text", frame(0x81, &not_text)),
        ("a binary frame", frame(0x82, TYPED)),
        ("a pong", frame(0x8a, TYPED)),
        ("a close", frame(0x88, TYPED)),
        ("a frame cut short", unlike),
    ] {
        let left = leaves_a_copy(|| {
            drop(read_frame(&mut (&sent[..]).chain(std::io::empty())));
        });
        assert!(!left, "{what} left a copy");
    }
}

/// The whole way: from the browser's connection to the broker's socket, and
/// a ping's answer, nothing the bridge frees holds it.
#[test]
fn a_message_carried_to_the_broker_leaves_no_copy() {
    let dir = std::env::temp_dir().join(format!("hatchling-host-freed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("ui.sock");
    let broker = UnixListener::bind(&socket).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (ours, _) = listener.accept().unwrap();
    // What never comes fails the test, rather than hangs it.
    ours.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    for first in [0x81, 0x89, 0x88] {
        browser.write_all(&frame(first, TYPED)).unwrap();
    }
    let mut carried = false;
    let left = leaves_a_copy(|| {
        carried = hatchling_host::bridge::bridge(ours, &socket, Duration::from_secs(10)).is_ok();
    });
    assert!(carried, "the bridge didn't end with the browser's close");
    let (from_host, _) = broker.accept().unwrap();
    let arrived = hatchling_core::framing::read_frame(&from_host).unwrap();
    assert!(arrived == TYPED, "it didn't arrive as it was sent");
    assert!(!left, "carrying it left a copy");
    let _ = std::fs::remove_dir_all(&dir);
}
