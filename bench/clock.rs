//! A clock that one program sees, so the harness can have a throwaway
//! install's broker take what its owner said weeks ago on the days they
//! said it (`said_run`).
//!
//! Preloaded (`LD_PRELOAD`), it adds the seconds that stand in the file
//! `BENCH_CLOCK` names, as eight bytes, to the time of day the
//! program asks for. The harness changes the file as the days go by. No
//! other program's clock moves, nor the machine's, and nothing that measures
//! how long something took does. Hatchling has no part of this: it's the C
//! library's own function that's answered for.
//!
//! No step of the bench builds it. On Linux, with the pinned toolchain:
//!
//! ```text
//! rustc --edition 2024 -O -C panic=abort --crate-type cdylib bench/clock.rs -o libclock.so
//! ```
#![no_std]

use core::ffi::{c_char, c_int, c_long, c_void};
use core::sync::atomic::{AtomicI64, AtomicPtr, Ordering};

#[repr(C)]
pub struct Timespec {
    sec: i64,
    nsec: c_long,
}

type Asked = unsafe extern "C" fn(c_int, *mut Timespec) -> c_int;

unsafe extern "C" {
    fn dlsym(of: *mut c_void, name: *const c_char) -> *mut c_void;
    fn getenv(name: *const c_char) -> *const c_char;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(file: c_int) -> c_int;
    fn mmap(
        at: *mut c_void,
        bytes: usize,
        may: c_int,
        how: c_int,
        file: c_int,
        from: i64,
    ) -> *mut c_void;
}

/// `RTLD_NEXT`, `O_CLOEXEC`, `PROT_READ` and `MAP_SHARED`.
const NEXT: *mut c_void = -1_isize as *mut c_void;
const CLOEXEC: c_int = 0o2_000_000;
const READ: c_int = 1;
const SHARED: c_int = 1;
/// `CLOCK_REALTIME` and `CLOCK_REALTIME_COARSE`: the time of day.
const OF_DAY: [c_int; 2] = [0, 5];

static REAL: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
static MORE: AtomicPtr<AtomicI64> = AtomicPtr::new(core::ptr::null_mut());

#[panic_handler]
fn stop(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[used]
#[unsafe(link_section = ".init_array")]
static BEGIN: extern "C" fn() = begin;

extern "C" fn begin() {
    unsafe {
        let path = getenv(c"BENCH_CLOCK".as_ptr());
        if path.is_null() {
            return;
        }
        let file = open(path, CLOEXEC);
        if file < 0 {
            return;
        }
        let at = mmap(core::ptr::null_mut(), 8, READ, SHARED, file, 0);
        close(file);
        if at as isize != -1 {
            MORE.store(at.cast(), Ordering::Release);
        }
    }
}

/// The C library's own, with the seconds added.
///
/// # Safety
///
/// As the C library's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_gettime(clock: c_int, now: *mut Timespec) -> c_int {
    unsafe {
        let mut real = REAL.load(Ordering::Acquire);
        if real.is_null() {
            real = dlsym(NEXT, c"clock_gettime".as_ptr());
            if real.is_null() {
                return -1;
            }
            REAL.store(real, Ordering::Release);
        }
        let real: Asked = core::mem::transmute(real);
        let done = real(clock, now);
        let more = MORE.load(Ordering::Acquire);
        if done == 0 && OF_DAY.contains(&clock) && !more.is_null() {
            (*now).sec += (*more).load(Ordering::Relaxed);
        }
        done
    }
}
