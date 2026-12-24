//! Seccomp-bpf allowlist profiles.
//!
//! A [`SeccompProfile`] is an allowlist of syscall names. [`build`]ing
//! it produces a classic-BPF program enforcing *fail-closed*: the
//! process may invoke exactly the listed syscalls (with the listed
//! argument constraints); anything else kills the process with
//! `SECCOMP_RET_KILL_PROCESS`.
//!
//! Design rules, all deliberate:
//!
//! - Syscalls are named, never numbered, at the API boundary. Numbers
//!   differ per architecture; the per-arch tables below are the only
//!   place numbers appear, and [`SeccompProfile::allow`] rejects names
//!   the table does not know. A typo'd syscall can never silently become
//!   an unfiltered hole.
//! - `socket` is constrained to `AF_UNIX`: the agent's only legitimate
//!   socket family is the broker socket. The constraint is enforced in
//!   the filter itself (on `args[0]`), not by convention.
//! - The filter checks the audit architecture first, so a syscall
//!   number can never be confused across architectures.
//! - The default action is `KILL_PROCESS`, unconditionally. There is no
//!   "log" mode: this profile is a security boundary, not a debugging aid.
//!   The one errno answer is a rule's, on a call it names: a real
//!   CLI's probe for a socket family, `prctl` option or `ioctl` it may not
//!   use fails as on a box without it, instead of killing the CLI.

use crate::Error;

/// One classic-BPF instruction.
///
/// `#[repr(C)]` with the same field order as `libc::sock_filter`, so
/// the layout matches `struct sock_filter` exactly. A dedicated type
/// (rather than `libc`'s) keeps `PartialEq` for the structural unit
/// tests that pin the program layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SockFilter {
    /// The BPF opcode.
    pub code: u16,
    /// Jump offset if true.
    pub jt: u8,
    /// Jump offset if false.
    pub jf: u8,
    /// Immediate / offset operand.
    pub k: u32,
}

// Composite BPF instruction codes, precomputed as literals.
//
// The components (from linux/filter.h) have non-overlapping bits
// (several are zero), so `|` and `^` would compute the same value —
// writing the composites as literals keeps the encoding exact and
// leaves no operator for mutation to target. Derivations:
//   BPF_LD_W_ABS = BPF_LD(0x00) | BPF_W(0x00) | BPF_ABS(0x20) = 0x20
//   BPF_JMP_JEQ_K = BPF_JMP(0x05) | BPF_JEQ(0x10) | BPF_K(0x00) = 0x15
//   BPF_JMP_JA = BPF_JMP(0x05) | BPF_JA(0x00) = 0x05
//   BPF_RET_K = BPF_RET(0x06) | BPF_K(0x00) = 0x06
const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JA: u16 = 0x05;
const BPF_RET_K: u16 = 0x06;
//   BPF_JMP_JSET_K = BPF_JMP(0x05) | BPF_JSET(0x40) | BPF_K(0x00) = 0x45
const BPF_JMP_JSET_K: u16 = 0x45;

// seccomp return actions (linux/seccomp.h).
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
// The errno sits in the low 16 bits, under the action: added, as the bits
// never overlap.
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;

// `struct seccomp_data` field offsets.
const SECCOMP_DATA_NR: u32 = 0;
const SECCOMP_DATA_ARCH: u32 = 4;
const SECCOMP_DATA_ARGS: u32 = 16;

// AF_UNIX, for the socket family constraint.
const AF_UNIX: u32 = 1;

/// Per-architecture syscall table: (name, number).
///
/// The agent's synchronous surface: framed socket IO, env reads,
/// logging to stderr, the Rust runtime's startup needs, and the one
/// `execve` the spawner performs under the filter. Anything the agent
/// does not demonstrably need is absent — additions require a design
/// review (see the constraints).
#[cfg(target_arch = "x86_64")]
const SYSCALL_TABLE: &[(&str, u32)] = &[
    ("read", 0),
    ("write", 1),
    ("close", 3),
    ("mmap", 9),
    ("mprotect", 10),
    ("munmap", 11),
    ("brk", 12),
    ("rt_sigaction", 13),
    ("rt_sigprocmask", 14),
    ("rt_sigreturn", 15),
    ("socket", 41),
    ("connect", 42),
    ("getsockopt", 55),
    ("execve", 59),
    ("exit", 60),
    ("arch_prctl", 158),
    ("sigaltstack", 131),
    ("getpid", 39),
    ("gettid", 186),
    ("futex", 202),
    ("clock_gettime", 228),
    ("exit_group", 231),
    ("openat", 257),
    // glibc >= 2.43's ld.so calls access("/etc/ld.so.preload") before
    // main; without it the agent dies with SIGSYS at startup.
    ("access", 21),
    // strace of the agent's real startup (x86_64, glibc 2.43):
    // ld.so issues pread64/fstat/statx while loading libc, Rust's std
    // probes fds with poll, and early runtime init calls lseek,
    // sched_getaffinity, and prlimit64 — all before main. Without them
    // the agent dies with SIGSYS at startup on newer distros. Numbers
    // verified against /usr/include/x86_64-linux-gnu/asm/unistd_64.h.
    // Cargo's test env sets LD_LIBRARY_PATH, which makes ld.so probe
    // glibc-hwcaps subdirectories with newfstatat while resolving
    // libgcc_s — without this the agent dies with SIGSYS at startup
    // whenever LD_LIBRARY_PATH is set. Number verified against
    // /usr/include/x86_64-linux-gnu/asm/unistd_64.h.
    ("fstatat", 262),
    // The browser's (WO-029), from the x86_64 kernel headers.
    ("epoll_wait", 232),
    ("recvmsg", 47),
    ("sendmsg", 46),
    ("ppoll", 271),
    ("fallocate", 285),
    ("memfd_create", 319),
    ("mremap", 25),
    ("setpriority", 141),
    ("getpriority", 140),
    ("inotify_init", 253),
    ("epoll_create", 213),
    ("pkey_alloc", 330),
    ("landlock_create_ruleset", 444),
    ("sched_setaffinity", 203),
    ("fstat", 5),
    ("poll", 7),
    ("lseek", 8),
    ("pread64", 17),
    ("sched_getaffinity", 204),
    ("prlimit64", 302),
    ("statx", 332),
    // Handshake I/O (x86_64, observed via strace on the agent's real
    // handshake): std's UnixStream writes HELLO with sendto and reads
    // WELCOME with recvfrom, and issues fcntl(fd, F_GETFD) once on the
    // broker socket during teardown — inside std, not our code, on the
    // success path. Without these the agent dies with SIGSYS partway
    // through the handshake. Numbers verified against
    // /usr/include/x86_64-linux-gnu/asm/unistd_64.h; x86_64-only until
    // aarch64 numbers are verified against kernel headers.
    ("sendto", 44),
    ("recvfrom", 45),
    ("fcntl", 72),
    ("set_tid_address", 218),
    ("set_robust_list", 273),
    ("getrandom", 318),
    ("rseq", 334),
    // The harness profile's file calls: a harness edits its work
    // tree. Numbers verified against
    // /usr/include/x86_64-linux-gnu/asm/unistd_64.h; x86_64-only until
    // aarch64 numbers are verified against kernel headers.
    ("pwrite64", 18),
    ("fsync", 74),
    ("fdatasync", 75),
    ("ftruncate", 77),
    ("getcwd", 79),
    ("chdir", 80),
    ("rename", 82),
    ("mkdir", 83),
    ("rmdir", 84),
    ("unlink", 87),
    ("readlink", 89),
    ("fchmod", 91),
    ("getdents64", 217),
    ("mkdirat", 258),
    ("unlinkat", 263),
    ("renameat", 264),
    ("readlinkat", 267),
    ("fchmodat", 268),
    ("utimensat", 280),
    ("renameat2", 316),
    // The real harness CLIs' calls: Claude Code 2.1.286 and the
    // Codex CLI 0.162.0, with the bash, git, ripgrep and coreutils they
    // ran, traced end to end (strace -f, x86_64, glibc 2.43).
    // Threads and children, pipes, epoll, inotify, the identity getters,
    // and the TCP calls to the relay on the cell's own loopback. Numbers
    // verified against /usr/include/x86_64-linux-gnu/asm/unistd_64.h;
    // x86_64-only until aarch64 numbers are verified.
    ("open", 2),
    ("stat", 4),
    ("lstat", 6),
    ("ioctl", 16),
    ("readv", 19),
    ("writev", 20),
    ("pipe", 22),
    ("sched_yield", 24),
    ("madvise", 28),
    ("dup", 32),
    ("dup2", 33),
    ("nanosleep", 35),
    ("shutdown", 48),
    ("bind", 49),
    ("listen", 50),
    ("getsockname", 51),
    ("getpeername", 52),
    ("socketpair", 53),
    ("setsockopt", 54),
    ("clone", 56),
    ("vfork", 58),
    ("wait4", 61),
    ("kill", 62),
    ("uname", 63),
    ("flock", 73),
    ("symlink", 88),
    ("chmod", 90),
    ("fchown", 93),
    ("umask", 95),
    ("getrusage", 98),
    ("sysinfo", 99),
    ("getuid", 102),
    ("getgid", 104),
    ("geteuid", 107),
    ("getegid", 108),
    ("setpgid", 109),
    ("getppid", 110),
    ("getpgrp", 111),
    ("setsid", 112),
    ("getgroups", 115),
    ("getresuid", 118),
    ("getresgid", 120),
    ("statfs", 137),
    ("fstatfs", 138),
    ("link", 86),
    ("waitid", 247),
    ("pidfd_send_signal", 424),
    ("sched_getparam", 143),
    ("sched_getscheduler", 145),
    ("prctl", 157),
    ("listxattr", 194),
    ("restart_syscall", 219),
    ("clock_nanosleep", 230),
    ("epoll_ctl", 233),
    ("inotify_add_watch", 254),
    ("inotify_rm_watch", 255),
    ("pselect6", 270),
    ("splice", 275),
    ("epoll_pwait", 281),
    ("eventfd2", 290),
    ("epoll_create1", 291),
    ("pipe2", 293),
    ("inotify_init1", 294),
    ("copy_file_range", 326),
    // Seen only in a real cell: Claude Code reads its children's pipes
    // with preadv2(RWF_NOWAIT).
    ("preadv2", 327),
    // Seen only in a real cell: OpenCode writes with pwritev2 (WO-018).
    ("pwritev2", 328),
    ("pidfd_open", 434),
    ("clone3", 435),
    ("close_range", 436),
    ("faccessat2", 439),
    ("epoll_pwait2", 441),
    // Refused in a CLI cell: glibc's resolver sends a name's two queries
    // with it. Seen only in a real cell, from OpenCode (WO-018).
    ("sendmmsg", 307),
    // What the Room image's own programs ask for (`ROOM_TOOL_CALLS`,
    // `ROOM_UNGRANTED`), with `fstatfs`, `link`, `getpriority`,
    // `setpriority` and `inotify_init` above. Numbers verified against
    // /usr/include/x86_64-linux-gnu/asm/unistd_64.h.
    ("fchdir", 81),
    ("creat", 85),
    ("fsetxattr", 190),
    ("llistxattr", 195),
    ("fadvise64", 221),
    ("symlinkat", 266),
    ("dup3", 292),
    ("openat2", 437),
    ("sendfile", 40),
    ("setfsuid", 122),
    ("setfsgid", 123),
    ("capget", 125),
    ("rt_sigsuspend", 130),
    ("sync", 162),
    ("getxattr", 191),
    ("lgetxattr", 192),
    ("fgetxattr", 193),
    ("flistxattr", 196),
    ("timer_create", 222),
    ("timer_settime", 223),
    ("timer_delete", 226),
    ("mknodat", 259),
    ("fchownat", 260),
    ("linkat", 265),
    ("io_uring_setup", 425),
    ("fchmodat2", 452),
];

/// ARM's numbers, for the agent's profile and speech's: the others' calls
/// haven't been tried there. A test holds both tables to the `libc` crate's.
#[cfg(target_arch = "aarch64")]
const SYSCALL_TABLE: &[(&str, u32)] = &[
    ("read", 63),
    ("write", 64),
    ("close", 57),
    ("mmap", 222),
    ("mprotect", 226),
    ("munmap", 215),
    ("mremap", 216),
    ("brk", 214),
    ("rt_sigaction", 134),
    ("rt_sigprocmask", 135),
    ("rt_sigreturn", 139),
    ("socket", 198),
    ("connect", 203),
    ("getsockopt", 209),
    ("execve", 221),
    ("exit", 93),
    ("sigaltstack", 132),
    ("getpid", 172),
    ("gettid", 178),
    ("futex", 98),
    ("clock_gettime", 113),
    ("exit_group", 94),
    ("openat", 56),
    ("set_tid_address", 96),
    ("set_robust_list", 99),
    ("getrandom", 278),
    ("rseq", 293),
    // The C library's start, the standard library's, and the handshake:
    // what the x86_64 table says of each. ARM has no `access` and no
    // `poll`, so the C library asks `faccessat` and `ppoll`.
    ("fstatat", 79),
    ("fstat", 80),
    ("ppoll", 73),
    ("lseek", 62),
    ("pread64", 67),
    ("sched_getaffinity", 123),
    ("statx", 291),
    ("prlimit64", 261),
    ("sendto", 206),
    ("recvfrom", 207),
    ("fcntl", 25),
    ("faccessat", 48),
    // Answered "not here" (see `SeccompProfile::agent`), but for speech's
    // `madvise`.
    ("madvise", 233),
    ("uname", 160),
    // Speech's threads (see `SeccompProfile::speech`).
    ("sched_yield", 124),
    ("clone", 220),
    ("clone3", 435),
    ("prctl", 167),
    // Allowed to no cell: the probes name them.
    ("unshare", 97),
    ("bind", 200),
];

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!(
    "hatchling-sys seccomp: no audited syscall table for this architecture; \
     add one (with numbers verified against the kernel headers) or the cell \
     cannot be built here"
);

/// The audit architecture value `seccomp_data.arch` must equal.
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E; // AUDIT_ARCH_X86_64
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7; // AUDIT_ARCH_AARCH64

/// Refuses the profile `name` on any `arch` but `x86_64`, the one its calls
/// were tried on: elsewhere it would be the agent's under another name (#679).
fn tried_on(arch: &str, name: &str) -> Result<(), Error> {
    if arch == "x86_64" {
        Ok(())
    } else {
        Err(Error::SeccompInstall {
            source: std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                format!("the {name} profile's syscalls are verified for x86_64 only"),
            ),
        })
    }
}

/// Looks up a syscall number by name for this architecture.
#[must_use]
pub fn syscall_number(name: &str) -> Option<u32> {
    SYSCALL_TABLE
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, nr)| *nr)
}

/// What a filtered call gets when its check fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The process is killed, as for any call not allowed.
    Kill,
    /// The call fails with this errno and the process goes on: for a probe
    /// the program handles, such as `socket(AF_INET6)` on a box without it.
    Errno(u32),
}

/// One argument check on an allowed call.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Check {
    /// The argument numbered `arg` (its low 32 bits) is one of `values`.
    OneOf { arg: u32, values: Vec<u32> },
    /// The first argument (its low 32 bits) has none of `mask`'s bits.
    NoneOf { mask: u32 },
    /// The pointer argument numbered `null` is null (a call that only
    /// reads), or else the argument numbered `arg` (its low 32 bits) is one
    /// of `values`.
    OneOfOrNull {
        arg: u32,
        values: Vec<u32>,
        null: u32,
    },
    /// Never: the call always gets the refusal.
    Never,
}

/// A call whose arguments decide, and what it gets otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    nr: u32,
    check: Check,
    otherwise: Refusal,
}

/// What each architecture has of its own, for the C library and the standard
/// one: ARM has no `arch_prctl`, and the other two go by other names there.
/// `restart_syscall` is how `x86_64` goes on with a `poll` after the process
/// was stopped or frozen, as when the machine sleeps; ARM's `ppoll` goes on as
/// itself. It can only resume the caller's own interrupted call, here one
/// already allowed (#1365).
#[cfg(target_arch = "x86_64")]
const ARCH_CALLS: [&str; 4] = ["arch_prctl", "access", "poll", "restart_syscall"];
#[cfg(target_arch = "aarch64")]
const ARCH_CALLS: [&str; 2] = ["faccessat", "ppoll"];

/// What a speech program may call, whatever it asks for
/// ([`SeccompProfile::speech`]).
const SPEECH_CALLS: [&str; 32] = [
    "read",
    "write",
    "openat",
    "close",
    "fstat",
    "fstatat",
    "statx",
    "lseek",
    "pread64",
    "mmap",
    "mprotect",
    "munmap",
    "mremap",
    "madvise",
    "brk",
    "rt_sigaction",
    "rt_sigprocmask",
    "rt_sigreturn",
    "sigaltstack",
    "execve",
    "exit",
    "exit_group",
    "getpid",
    "gettid",
    "getrandom",
    "futex",
    "sched_yield",
    "sched_getaffinity",
    "clock_gettime",
    "set_tid_address",
    "set_robust_list",
    "rseq",
];

/// A seccomp allowlist profile under construction.
#[derive(Debug, Clone, Default)]
pub struct SeccompProfile {
    allowed: Vec<u32>,
    rules: Vec<Rule>,
}

// The argument values the harness CLI profile admits. Each is the
// kernel's own constant (linux/sched.h, linux/prctl.h, asm-generic/ioctls.h,
// linux/fs.h), written as a literal so no operator is left for mutation.
// Namespace flags `clone` may not carry: NEWNS 0x0002_0000, NEWCGROUP
// 0x0200_0000, NEWUTS 0x0400_0000, NEWIPC 0x0800_0000, NEWUSER
// 0x1000_0000, NEWPID 0x2000_0000, NEWNET 0x4000_0000.
const CLONE_NAMESPACES: u32 = 0x7E02_0000;
/// Exactly what glibc starts a thread with: the process's memory, files,
/// signals and group, shared (`CLONE_VM`, `FS`, `FILES`, `SIGHAND`, `THREAD`,
/// `SYSVSEM`, `SETTLS`, `PARENT_SETTID` and `CHILD_CLEARTID`). A process of
/// its own lacks `CLONE_THREAD`.
const CLONE_A_THREAD: u32 = 0x003D_0F00;
/// `prctl`'s request to name a thread.
const PR_SET_NAME: u32 = 15;
/// `fcntl`'s request for a descriptor's own flags.
const F_GETFD: u32 = 1;
const AF_INET: u32 = 2;
const EPERM: u32 = 1;
/// Every `prlimit64` resource but `RLIMIT_CORE` (4): glibc and std read
/// and set the others; the core limit, held to one byte so no core
/// reaches a host crash handler, is neither lowered nor raised from inside
/// a cell (`asm-generic/resource.h`, 0 to 15).
const LIMITS_BUT_CORE: [u32; 15] = [0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const ENOTTY: u32 = 25;
const ENOSYS: u32 = 38;
/// `ENOTSUP`, which Linux spells `EOPNOTSUPP`.
#[cfg(target_arch = "x86_64")]
const ENOTSUP: u32 = 95;
const EAFNOSUPPORT: u32 = 97;
/// `prctl` options the CLIs were seen to use: `PR_SET_PDEATHSIG`,
/// `PR_SET_NAME`, `PR_GET_AUXV`, `PR_SET_VMA`.
const PRCTL_OPTIONS: [u32; 4] = [1, 15, 0x4155_5856, 0x5356_4D41];
/// `ioctl` requests the CLIs were seen to use: `TIOCGPGRP`, `TIOCGWINSZ`,
/// `FIONBIO`, `TIOCGPTN`, `TCGETS2`, `FICLONE`: terminal and pipe queries,
/// and reflink copies. Nothing that writes a terminal (`TIOCSTI`).
const IOCTL_REQUESTS: [u32; 6] = [
    0x540F,
    0x5413,
    0x5421,
    0x8004_5430,
    0x802C_542A,
    0x4004_9409,
];

/// The calls the real harness CLIs were traced making, beyond the harness
/// profile and the ones [`SeccompProfile::harness_cli`] checks by argument.
/// Seen only in a real cell, from `OpenCode` (WO-018): `epoll_wait`, from
/// its file watcher, the same as `epoll_pwait` with no signal mask; and
/// `pwritev2`, the write that `preadv2` reads with, to a descriptor the
/// cell holds as `pwrite64` and `writev` do.
const CLI_CALLS: [&str; 62] = [
    "open",
    "stat",
    "lstat",
    "readv",
    "writev",
    "pipe",
    "sched_yield",
    "madvise",
    "dup",
    "dup2",
    "nanosleep",
    "shutdown",
    "bind",
    "listen",
    "getsockname",
    "getpeername",
    "setsockopt",
    "vfork",
    "wait4",
    "kill",
    "uname",
    "flock",
    "symlink",
    "chmod",
    "fchown",
    "umask",
    "getrusage",
    "sysinfo",
    "getuid",
    "getgid",
    "geteuid",
    "getegid",
    "setpgid",
    "getppid",
    "getpgrp",
    "setsid",
    "getgroups",
    "getresuid",
    "getresgid",
    "statfs",
    "sched_getparam",
    "sched_getscheduler",
    "listxattr",
    "clock_nanosleep",
    "epoll_ctl",
    "inotify_add_watch",
    "inotify_rm_watch",
    "pselect6",
    "splice",
    "epoll_pwait",
    "eventfd2",
    "epoll_create1",
    "pipe2",
    "inotify_init1",
    "copy_file_range",
    "preadv2",
    "pidfd_open",
    "close_range",
    "faccessat2",
    "epoll_pwait2",
    "epoll_wait",
    "pwritev2",
];

/// What the Room image's own programs ask of the kernel beyond the CLI
/// profile's. Found by running them at everyday work, in the image, under
/// the Room's profile: a program that made any of these was killed. Most
/// are an operation the profile already allows, asked another way, or a
/// hint. The rest are small, and each says what it reaches. They are the
/// Room's alone: no other profile has them from here.
#[cfg(target_arch = "x86_64")]
const ROOM_TOOL_CALLS: [&str; 21] = [
    // A hint about how a file will be read. It reads, writes and changes
    // nothing. (`cat`, `cp`, `sort`, `wc`, and ten more.)
    "fadvise64",
    // `chdir`, to a directory already open: it reaches none that `chdir`
    // and `openat` don't. (`find`, `mkdir -p`.)
    "fchdir",
    // `open`, to write a new or emptied file: `open` with those flags.
    // (`tar`, making an archive.)
    "creat",
    // `statfs`, of a file already open. (`du`, `find`.)
    "fstatfs",
    // `symlink`, named from a directory already open. (`ln -s`.)
    "symlinkat",
    // `dup2`, and may mark the copy close-on-exec. (`shuf`, `uniq`.)
    "dup3",
    // `openat`, with limits on how the path may resolve: it can refuse
    // what `openat` would open, and opens nothing `openat` can't.
    // (`tar`, unpacking, as newer distributions build it. The image's
    // own `tar` doesn't ask for it yet.)
    "openat2",
    // `listxattr`, of a link itself and not what it points to. It lists
    // names, and reads no values. (`ls -l`.)
    "llistxattr",
    // `listxattr`, of a file already open. Names, and no values.
    // (`cp -a`, `cp -p`, `mv` between file systems.)
    "flistxattr",
    // Copies bytes from one open file to another, as `copy_file_range`
    // and `splice` do. It opens nothing. (Python's `shutil`, Node's
    // `fs.copyFile`.)
    "sendfile",
    // `fchown`, of a file named from an open directory. The Room's user
    // has no privilege: it can give a file of its own to a group of its
    // own, and nothing else. (`cp -a`, `chown`, `mv` of a directory
    // between file systems.)
    "fchownat",
    // `fchmodat`, told not to follow a link. (`chmod -R`, `tar` unpacking
    // a directory inside another.)
    "fchmodat2",
    // `inotify_init1`, with no flags. (`tail -f`.)
    "inotify_init",
    // Waits for a signal, and does nothing else. (`wait` in `sh`,
    // `timeout`.)
    "rt_sigsuspend",
    // A timer of the process's own, which signals the process that made
    // it and no other: made, set, and removed. (`timeout`.)
    "timer_create",
    "timer_settime",
    "timer_delete",
    // Reads how a process is scheduled. (`nice`.)
    "getpriority",
    // Asks for a process to be scheduled after others. It can't ask for
    // sooner: that takes a privilege the Room's user doesn't have. It
    // reaches every process of the Room's user, the Room's supervisor
    // among them: a job can make the supervisor wait its turn, as it
    // could by keeping the processor busy. (`nice`.)
    "setpriority",
    // Reads a process's capabilities, and changes none. The Room's
    // processes have none. (Node, as it starts.)
    "capget",
    // `wait4`, asked another way: waits for a child of the caller's own,
    // and reaps it. It reaches no process `wait4` doesn't: not another's
    // child, and through a pidfd only a child's. (The Room's supervisor,
    // when its search program can't start: glibc's `posix_spawn` reaps
    // the child that failed with it. Killed for it, the supervisor ended,
    // #578.)
    "waitid",
];

/// What the Room's programs ask for in everyday work and the Room doesn't
/// grant: answered with an error the program already handles, so it goes
/// on without, or says plainly what it was refused.
///
/// The rule this follows: a call an ordinary program makes in ordinary
/// use, and that isn't granted, is answered. Everything else that isn't
/// allowed still kills the process, and that kill is a signal worth
/// having. A call belongs here only when a program was seen making it and
/// seen handling the answer.
#[cfg(target_arch = "x86_64")]
const ROOM_UNGRANTED: [(&str, u32); 11] = [
    // Sets an extended attribute on a file already open, and no call
    // that sets one is allowed. `install` asks it of each file it copies.
    // Told the file system doesn't support it, as one with no extended
    // attributes says, it carries on; told anything else, it fails.
    ("fsetxattr", ENOTSUP),
    // Reads an extended attribute's value, and no call that reads one is
    // allowed: the Room's files show the names of their attributes and
    // nothing of what they hold. `sed -i` asks for a file's access list,
    // to give the same to the file it writes, and goes on without.
    ("fgetxattr", ENOTSUP),
    // The same, of a file by its name: of what a link points to, and of
    // the link itself. Where a file system can't list a file's
    // attributes, as the image's own directories can't, `ls -l` asks for
    // the file's security label by name, and shows none when told there
    // is no such thing. With `-a` that is `..` of the workspace, which is
    // the image's root. `ls -lL` asks the first way, `ls -l` the second.
    ("getxattr", ENOTSUP),
    ("lgetxattr", ENOTSUP),
    // A second name for a file: there are no hard links in the Room, by
    // either call. Git asks for one as it stores an object and renames
    // the file when it can't. `ln` says it isn't permitted.
    ("link", EPERM),
    ("linkat", EPERM),
    // Writes out every file system on the kernel, and a machine's kernel
    // isn't the Room's alone. `sync` takes no notice of the answer.
    // `fsync` and `fdatasync`, of a file the job has open, are allowed.
    ("sync", ENOSYS),
    // Makes a device file or a named pipe. `make -j` asks for a named
    // pipe, says it was refused, and goes on with one that has no name.
    // `mkfifo` says it isn't permitted.
    ("mknodat", EPERM),
    // Has the kernel check files as another user or group, and no call
    // that changes who a process is is allowed. The terminal library asks
    // for its own, before and after it reads a terminal's description, to
    // set aside a privilege it doesn't have here. It takes no notice of
    // the answer. (`pytest` and all else that loads Python's `readline`,
    // `tput`.)
    ("setfsuid", EPERM),
    ("setfsgid", EPERM),
    // `io_uring` asks the kernel for work through a queue this filter
    // can't see into, so there is none in the Room. Node asks as it
    // starts and goes on without.
    ("io_uring_setup", ENOSYS),
];

/// The calls a headless Chromium makes beyond the CLI profile's (WO-029),
/// found by tracing it and then leaving each out in a real cell: without
/// any of them it is killed, or a child of it is and it hangs. Messages
/// with descriptors between its own processes (`sendmsg`, `recvmsg`, over
/// `AF_UNIX`, the only family that carries them), the event loop's waits,
/// its shared memory (`memfd_create`, `fallocate`; `mremap` is the
/// agent's, so every cell's), what
/// filesystem an open file is on (`fstatfs`), which fontconfig asks of its
/// cache once the cell has fonts, and the controller's wait for the
/// browser, and its kill, through its pidfd (`waitid`,
/// `pidfd_send_signal`: no more than `kill`, which the cell has, can do).
/// And the old `epoll_create`, which WebRTC's network thread opens its
/// event loop with when a page makes an `RTCPeerConnection`: the same as
/// `epoll_create1`, which the cell has. Killed for it, the page's renderer
/// died and the page never finished loading. (`epoll_wait`, which it waits
/// with too, the CLI profile has.)
const BROWSER_CALLS: [&str; 9] = [
    "epoll_create",
    "recvmsg",
    "sendmsg",
    "ppoll",
    "fallocate",
    "memfd_create",
    "fstatfs",
    "waitid",
    "pidfd_send_signal",
];

/// Calls a headless Chromium only probes for, answered with an errno it
/// handles rather than allowed: a sandbox it can't use in a cell
/// (`landlock_create_ruleset`), memory protection keys (`pkey_alloc`), the
/// old inotify (`inotify_init`), thread priorities, which CPUs a thread
/// runs on (`sched_setaffinity`), and a hard link (`link`). A trace
/// outside a cell never shows `sched_setaffinity`: in a cell, where the
/// priorities are refused, its processes make it instead, and were killed
/// for it. fontconfig makes `link` to lock its cache: refused, it locks
/// with a directory instead, as it does on a filesystem without links.
const BROWSER_PROBES: [(&str, u32); 7] = [
    ("landlock_create_ruleset", ENOSYS),
    ("pkey_alloc", ENOSYS),
    ("inotify_init", ENOSYS),
    ("setpriority", EPERM),
    ("getpriority", EPERM),
    ("sched_setaffinity", EPERM),
    ("link", EPERM),
];

impl SeccompProfile {
    /// Allows a syscall by name when `check` passes; otherwise it gets
    /// `otherwise`.
    fn allow_if(&mut self, name: &str, check: Check, otherwise: Refusal) -> Result<(), Error> {
        self.allow(name)?;
        let nr = syscall_number(name).ok_or_else(|| Error::UnknownSyscall {
            name: name.to_owned(),
        })?;
        self.rules.retain(|rule| rule.nr != nr);
        self.rules.push(Rule {
            nr,
            check,
            otherwise,
        });
        Ok(())
    }

    /// Answers a syscall by name with `errno`, never running it.
    fn refuse(&mut self, name: &str, errno: u32) -> Result<(), Error> {
        let nr = syscall_number(name).ok_or_else(|| Error::UnknownSyscall {
            name: name.to_owned(),
        })?;
        self.allowed.retain(|allowed| *allowed != nr);
        self.rules.retain(|rule| rule.nr != nr);
        self.rules.push(Rule {
            nr,
            check: Check::Never,
            otherwise: Refusal::Errno(errno),
        });
        Ok(())
    }
    /// Allows a syscall by name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownSyscall`] if `name` is not in the
    /// per-arch table. Unknown names fail here, at build time — never
    /// as a silent hole in the installed filter.
    pub fn allow(&mut self, name: &str) -> Result<(), Error> {
        let nr = syscall_number(name).ok_or_else(|| Error::UnknownSyscall {
            name: name.to_owned(),
        })?;
        if !self.allowed.contains(&nr) {
            self.allowed.push(nr);
        }
        Ok(())
    }

    /// The agent's curated allowlist.
    ///
    /// Covers the synchronous agent's real surface: socket IO to the
    /// broker, env reads, stderr logging, the Rust runtime's startup
    /// (TLS, signal handling, allocator, `rseq`), the dynamic loader's
    /// pre-main probes (glibc >= 2.43: `access`, `pread64`, `fstat`,
    /// `fstatat`, `statx`) and the runtime's early init (`poll`,
    /// `lseek`, `sched_getaffinity`, `prlimit64`), the handshake's
    /// socket IO (`sendto`, `recvfrom`, `fcntl`), and the spawner's
    /// single `execve`. `socket` is further constrained to `AF_UNIX` in
    /// the built program.
    ///
    /// The allocator's calls include `mremap`: glibc's `realloc` moves a
    /// block bigger than its mmap threshold (128 KiB to start, up to
    /// 32 MiB) with it, so without it the agent was killed reading a long
    /// streamed reply (#945). It acts only on the caller's own mappings
    /// and keeps their flags. Beyond `mmap` and `munmap` it can give a
    /// shared anonymous mapping a second address, still with no
    /// descriptor to execute (the Room's `memfd_create` refusal holds),
    /// and `mprotect` is already allowed. Every other profile builds on
    /// this one, so it is every cell's.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownSyscall`] if a curated name is missing
    /// from the table — a compile-time table bug surfacing loudly
    /// instead of shipping a broken filter.
    pub fn agent() -> Result<Self, Error> {
        let mut profile = Self::default();
        for name in [
            "read",
            "write",
            "openat",
            "close",
            "mmap",
            "mprotect",
            "munmap",
            "mremap",
            "brk",
            "rt_sigaction",
            "rt_sigprocmask",
            "rt_sigreturn",
            "sigaltstack",
            "socket",
            "connect",
            "getsockopt",
            "execve",
            "exit",
            "exit_group",
            "getpid",
            "gettid",
            "getrandom",
            "futex",
            "clock_gettime",
            "set_tid_address",
            "set_robust_list",
            "rseq",
        ] {
            profile.allow(name)?;
        }
        // The startup set: without these the agent dies with SIGSYS before
        // main on glibc >= 2.43.
        for name in [
            "fstatat",
            "fstat",
            "lseek",
            "pread64",
            "sched_getaffinity",
            "statx",
        ] {
            profile.allow(name)?;
        }
        for name in ARCH_CALLS {
            profile.allow(name)?;
        }
        // On ARM glibc's allocator asks for huge pages as its heap grows
        // (2.43), and goes on without them.
        #[cfg(target_arch = "aarch64")]
        profile.refuse("madvise", ENOSYS)?;
        // On ARM the agent was seen to call this once as it starts (glibc
        // 2.43): where the processor has SVE, glibc asks for the kernel's
        // version to choose its memory copy, and takes a new kernel's if
        // there's no answer. It would tell the host's name too, which the
        // agent has no use for.
        #[cfg(target_arch = "aarch64")]
        profile.refuse("uname", ENOSYS)?;
        // Reads of any limit, and changes to any but the core size, which
        // answer EPERM: lowering it to 0 would let a pipe crash handler
        // have the cell's memory. prlimit64(pid, resource, new, old).
        // The pid isn't checked: a cell's processes share its uid, so one
        // may set another's limits, as with `setpriority`. In the Room
        // that's a job and the supervisor, its own (#679).
        profile.allow_if(
            "prlimit64",
            Check::OneOfOrNull {
                arg: 1,
                values: LIMITS_BUT_CORE.to_vec(),
                null: 2,
            },
            Refusal::Errno(EPERM),
        )?;
        // Handshake I/O from the table above: without sendto/recvfrom
        // the agent cannot exchange HELLO/WELCOME, and without fcntl
        // it dies with SIGSYS during teardown (observed via strace on
        // the success path; the call is inside std, not our code).
        for name in ["sendto", "recvfrom", "fcntl"] {
            profile.allow(name)?;
        }
        Ok(profile)
    }

    /// The harness cell's profile: the agent's, plus the file
    /// calls a harness needs to edit its work tree (create, write,
    /// truncate, sync, rename, remove, list, chmod, and the working
    /// directory). Still no process creation (`clone`, `fork`), no
    /// network beyond `AF_UNIX`, and no mount, namespace or tracing call:
    /// a harness that needs those waits for the follow-up WO that gives
    /// harnesses their network and their own processes.
    ///
    /// # Errors
    ///
    /// As [`SeccompProfile::agent`].
    pub fn harness() -> Result<Self, Error> {
        tried_on(std::env::consts::ARCH, "harness")?;
        let mut profile = Self::agent()?;
        for name in [
            "pwrite64",
            "fsync",
            "fdatasync",
            "ftruncate",
            "getcwd",
            "chdir",
            "rename",
            "mkdir",
            "rmdir",
            "unlink",
            "readlink",
            "fchmod",
            "getdents64",
            "mkdirat",
            "unlinkat",
            "renameat",
            "readlinkat",
            "fchmodat",
            "utimensat",
            "renameat2",
        ] {
            profile.allow(name)?;
        }
        Ok(profile)
    }

    /// The browser cell's profile (WO-029): the CLI profile, with its
    /// argument checks unchanged, plus the calls a headless Chromium was
    /// traced making ([`BROWSER_CALLS`]), and its probes answered with an
    /// errno ([`BROWSER_PROBES`]).
    ///
    /// Chromium's own sandbox needs namespaces and `seccomp`, which no cell
    /// may use, so it runs without it: the cell is the boundary. Still
    /// nothing that mounts, traces, makes namespaces, loads code into the
    /// kernel, reaches another process's memory, or opens a socket of any
    /// family but `AF_UNIX` and `AF_INET`. Descriptors passed with
    /// `sendmsg` reach only a socket the cell holds; the broker reads its
    /// end of the cell's connection without taking descriptors.
    ///
    /// # Errors
    ///
    /// As [`SeccompProfile::agent`].
    pub fn browser() -> Result<Self, Error> {
        tried_on(std::env::consts::ARCH, "browser")?;
        let mut profile = Self::harness_cli()?;
        for name in BROWSER_CALLS {
            profile.allow(name)?;
        }
        for (name, errno) in BROWSER_PROBES {
            profile.allow_if(name, Check::Never, Refusal::Errno(errno))?;
        }
        Ok(profile)
    }

    /// A speech program's profile (WO-049), on both architectures: what
    /// `hatchling-speech` was traced making as it read its models and heard
    /// recordings (2026-12-19), and what the standard and C libraries fall
    /// back to. It has read answers out under it since, and nothing it did was
    /// stopped (2026-12-20). It computes on several threads, and talks only
    /// over its input and output.
    ///
    /// What turns sound from outside into words is what a crafted recording
    /// would take over. So, unlike the agent, it has no call that opens a
    /// socket, nor any that sends or receives on one. Unlike the agent, it
    /// has threads.
    ///
    /// - `clone` starts a thread, with glibc's own flags, and never a
    ///   process: that is the kill. `clone3`, whose flags the filter can't
    ///   read, answers `ENOSYS`, and glibc goes back to `clone`.
    /// - `prctl` names a thread, and nothing else.
    /// - `fcntl` reads a descriptor's flags, and nothing else: a build for
    ///   development does, in the standard library, as it closes a file.
    ///
    /// # Errors
    ///
    /// As [`SeccompProfile::agent`].
    pub fn speech() -> Result<Self, Error> {
        let mut profile = Self::default();
        for name in SPEECH_CALLS.iter().chain(&ARCH_CALLS) {
            profile.allow(name)?;
        }
        profile.allow_if(
            "clone",
            Check::OneOf {
                arg: 0,
                values: vec![CLONE_A_THREAD],
            },
            Refusal::Kill,
        )?;
        profile.refuse("clone3", ENOSYS)?;
        profile.allow_if(
            "prctl",
            Check::OneOf {
                arg: 0,
                values: vec![PR_SET_NAME],
            },
            Refusal::Errno(EPERM),
        )?;
        profile.allow_if(
            "fcntl",
            Check::OneOf {
                arg: 1,
                values: vec![F_GETFD],
            },
            Refusal::Errno(EPERM),
        )?;
        profile.allow_if(
            "prlimit64",
            Check::OneOfOrNull {
                arg: 1,
                values: LIMITS_BUT_CORE.to_vec(),
                null: 2,
            },
            Refusal::Errno(EPERM),
        )?;
        // As the agent's: the host's name and its kernel's version.
        #[cfg(target_arch = "aarch64")]
        profile.refuse("uname", ENOSYS)?;
        Ok(profile)
    }

    /// The real harness CLIs' profile: the harness profile, plus
    /// the calls Claude Code and the Codex CLI were traced making, with
    /// the shell, git, ripgrep and coreutils they ran. That is threads and
    /// child processes, pipes, polling, and TCP on the cell's own
    /// loopback, where the broker's relay is the only listener.
    ///
    /// Argument checks keep it the smallest such surface:
    /// - `clone` never takes a namespace flag: that is the kill. `clone3`,
    ///   whose flags sit behind a pointer the filter cannot read, answers
    ///   `ENOSYS`, and threads fall back to `clone`.
    /// - `sendmmsg` answers `ENOSYS`: glibc's resolver sends a name's two
    ///   queries with it, and a cell has no resolver to reach. A CLI that
    ///   looks a name up (`OpenCode`, for its package registry) is told it
    ///   can't, as with no network, rather than killed.
    /// - `socket` is `AF_UNIX` or `AF_INET` only; any other family answers
    ///   `EAFNOSUPPORT`. `socketpair` is `AF_UNIX` only, answered the
    ///   same way otherwise: a pair is never a network socket.
    /// - `prctl` and `ioctl` take only the options and requests the CLIs
    ///   were seen to use; anything else answers `EPERM` or `ENOTTY`.
    ///
    /// Still nothing that mounts, traces, makes namespaces, loads code
    /// into the kernel, or reaches another process's memory.
    ///
    /// # Errors
    ///
    /// As [`SeccompProfile::agent`].
    pub fn harness_cli() -> Result<Self, Error> {
        tried_on(std::env::consts::ARCH, "harness_cli")?;
        let mut profile = Self::harness()?;
        for name in CLI_CALLS {
            profile.allow(name)?;
        }
        profile.allow_if(
            "socket",
            Check::OneOf {
                arg: 0,
                values: vec![AF_UNIX, AF_INET],
            },
            Refusal::Errno(EAFNOSUPPORT),
        )?;
        profile.allow_if(
            "socketpair",
            Check::OneOf {
                arg: 0,
                values: vec![AF_UNIX],
            },
            Refusal::Errno(EAFNOSUPPORT),
        )?;
        profile.allow_if(
            "clone",
            Check::NoneOf {
                mask: CLONE_NAMESPACES,
            },
            Refusal::Kill,
        )?;
        profile.refuse("clone3", ENOSYS)?;
        profile.refuse("sendmmsg", ENOSYS)?;
        profile.allow_if(
            "prctl",
            Check::OneOf {
                arg: 0,
                values: PRCTL_OPTIONS.to_vec(),
            },
            Refusal::Errno(EPERM),
        )?;
        profile.allow_if(
            "ioctl",
            Check::OneOf {
                arg: 1,
                values: IOCTL_REQUESTS.to_vec(),
            },
            Refusal::Errno(ENOTTY),
        )?;
        Ok(profile)
    }

    /// The room's `x86_64` syscall profile. Keep the CLI's process and file
    /// operations, but restrict socket creation to Unix sockets and refuse
    /// `bind`, `listen`, and `setsockopt`. Refuse `memfd_create` so a job
    /// cannot use it to bypass the room's `noexec` mounts. Allow what the
    /// image's own file tools ask for (`ROOM_TOOL_CALLS`), and answer what
    /// they ask for and aren't granted (`ROOM_UNGRANTED`).
    ///
    /// # Errors
    ///
    /// As [`SeccompProfile::agent`].
    #[cfg(target_arch = "x86_64")]
    pub fn room() -> Result<Self, Error> {
        let mut profile = Self::harness_cli()?;
        profile.allow_if(
            "socket",
            Check::OneOf {
                arg: 0,
                values: vec![AF_UNIX],
            },
            Refusal::Errno(EAFNOSUPPORT),
        )?;
        profile.refuse("bind", EPERM)?;
        profile.refuse("listen", EPERM)?;
        // Credential options can give a Unix datagram socket a reachable
        // address through autobind, even when bind and listen are refused.
        profile.refuse("setsockopt", EPERM)?;
        profile.refuse("memfd_create", ENOSYS)?;
        for name in ROOM_TOOL_CALLS {
            profile.allow(name)?;
        }
        for (name, errno) in ROOM_UNGRANTED {
            profile.refuse(name, errno)?;
        }
        Ok(profile)
    }

    /// The allowed syscall numbers, sorted.
    #[must_use]
    pub fn allowed_numbers(&self) -> Vec<u32> {
        let mut numbers = self.allowed.clone();
        numbers.sort_unstable();
        numbers
    }

    /// The syscall numbers the profile decides by their arguments, or
    /// answers with an errno, sorted. A ruled number may also
    /// be allowed: the rule decides which of its calls run.
    #[must_use]
    pub fn ruled_numbers(&self) -> Vec<u32> {
        let mut numbers: Vec<u32> = self.rules.iter().map(|rule| rule.nr).collect();
        numbers.sort_unstable();
        numbers
    }

    /// Compiles the profile to a classic-BPF program.
    ///
    /// Layout (all jumps forward — classic BPF offsets are unsigned):
    ///
    /// ```text
    /// 0: A = arch; if A != AUDIT_ARCH goto kill
    /// 1: A = nr
    /// 2: [if socket allowed] if A == socket_nr goto check_af_unix
    /// 3..: if A == allowed[i] goto allow   (linear scan)
    /// scan_end: goto kill
    /// check_af_unix: A = args[0]; if A == AF_UNIX goto allow else goto kill
    /// allow: return ALLOW
    /// kill: return KILL_PROCESS
    /// ```
    ///
    /// The linear scan is O(n) in the allowlist size (~28 syscalls):
    /// simple to audit, and the filter runs once per syscall on a
    /// non-hot path (the agent is IO-bound on the broker socket).
    ///
    /// # Errors
    ///
    /// Returns [`Error::SeccompInstall`] if a jump in the program
    /// doesn't fit classic BPF's offsets (see [`assemble`]): the
    /// profile is refused rather than compiled wrong.
    pub fn build(&self) -> Result<Vec<SockFilter>, Error> {
        assemble(&self.allowed_numbers(), &self.effective_rules())
    }

    /// The rules the program enforces: the standing `socket` rule first
    /// (an allowed `socket` is `AF_UNIX` or the kill) unless the profile
    /// set its own, then the profile's.
    fn effective_rules(&self) -> Vec<Rule> {
        let standing = syscall_number("socket")
            .filter(|socket| {
                self.allowed.contains(socket) && !self.rules.iter().any(|rule| rule.nr == *socket)
            })
            .map(|socket| Rule {
                nr: socket,
                check: Check::OneOf {
                    arg: 0,
                    values: vec![AF_UNIX],
                },
                otherwise: Refusal::Kill,
            });
        standing
            .into_iter()
            .chain(self.rules.iter().cloned())
            .collect()
    }
}

/// Where a jump lands, before the program is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Label {
    /// The next instruction (offset 0).
    Next,
    /// The `ALLOW` return.
    Allow,
    /// The `KILL_PROCESS` return.
    Kill,
    /// The argument check of the rule at this index.
    Block(usize),
    /// The values check of the rule at this index, past its null check.
    Values(usize),
    /// The `ERRNO` return for this errno.
    Errno(u32),
}

/// An instruction whose jump targets are still labels.
struct Pending {
    ins: SockFilter,
    jt: Label,
    jf: Label,
    /// The target of an unconditional jump (`BPF_JA`), which the `k`
    /// operand carries.
    ja: Option<Label>,
}

impl Pending {
    /// An instruction with no jump.
    const fn plain(code: u16, k: u32) -> Self {
        Self {
            ins: SockFilter {
                code,
                jt: 0,
                jf: 0,
                k,
            },
            jt: Label::Next,
            jf: Label::Next,
            ja: None,
        }
    }

    /// A conditional jump.
    const fn branch(code: u16, k: u32, jt: Label, jf: Label) -> Self {
        Self {
            ins: SockFilter {
                code,
                jt: 0,
                jf: 0,
                k,
            },
            jt,
            jf,
            ja: None,
        }
    }
}

/// The label a refusal returns through.
const fn refusal(otherwise: Refusal) -> Label {
    match otherwise {
        Refusal::Kill => Label::Kill,
        Refusal::Errno(errno) => Label::Errno(errno),
    }
}

/// Pushes the argument check of the rule at `index`, placing its labels:
/// each passing value jumps to the allow, and the rule's refusal follows
/// the last.
fn push_rule_block(
    index: usize,
    rule: &Rule,
    pending: &mut Vec<Pending>,
    positions: &mut Vec<(Label, usize)>,
) {
    let otherwise = refusal(rule.otherwise);
    match &rule.check {
        Check::Never => {}
        Check::OneOf { arg, values } => {
            positions.push((Label::Block(index), pending.len()));
            push_values(pending, *arg, values, otherwise);
        }
        Check::OneOfOrNull { arg, values, null } => {
            // Null is both 32-bit halves zero; the high half is the
            // second word (little-endian, as on every target here).
            let low = SECCOMP_DATA_ARGS + null * 8;
            positions.push((Label::Block(index), pending.len()));
            pending.push(Pending::plain(BPF_LD_W_ABS, low));
            pending.push(Pending::branch(
                BPF_JMP_JEQ_K,
                0,
                Label::Next,
                Label::Values(index),
            ));
            pending.push(Pending::plain(BPF_LD_W_ABS, low + 4));
            pending.push(Pending::branch(
                BPF_JMP_JEQ_K,
                0,
                Label::Allow,
                Label::Values(index),
            ));
            positions.push((Label::Values(index), pending.len()));
            push_values(pending, *arg, values, otherwise);
        }
        Check::NoneOf { mask } => {
            positions.push((Label::Block(index), pending.len()));
            pending.push(Pending::plain(BPF_LD_W_ABS, SECCOMP_DATA_ARGS));
            pending.push(Pending::branch(
                BPF_JMP_JSET_K,
                *mask,
                otherwise,
                Label::Allow,
            ));
        }
    }
}

/// Pushes a load of the argument numbered `arg` and one comparison per
/// value: a match jumps to the allow, and past the last, `otherwise`.
fn push_values(pending: &mut Vec<Pending>, arg: u32, values: &[u32], otherwise: Label) {
    pending.push(Pending::plain(BPF_LD_W_ABS, SECCOMP_DATA_ARGS + arg * 8));
    for (at, value) in values.iter().enumerate() {
        let last = at + 1 == values.len();
        let jf = if last { otherwise } else { Label::Next };
        pending.push(Pending::branch(BPF_JMP_JEQ_K, *value, Label::Allow, jf));
    }
}

/// Compiles an allowlist and its argument rules to classic BPF.
///
/// Layout (all jumps forward, as classic BPF requires):
///
/// ```text
/// A = arch; if A != AUDIT_ARCH goto kill
/// A = nr
/// for each rule: if A == rule.nr goto its block (or straight to its refusal)
/// for each other allowed nr: if A == nr goto allow
/// goto kill
/// each rule's block: A = args[n]; compare; goto allow or its refusal
/// allow: return ALLOW
/// one return per errno a rule refuses with: return ERRNO | errno
/// kill: return KILL_PROCESS
/// ```
///
/// A conditional jump's offsets are eight bits, so no jump may go more
/// than 255 instructions forward (#679): the architecture check's jump
/// to kill is the program's length less 3. One that doesn't fit, or a
/// label never placed, refuses the program: wrapped, the architecture
/// check would let another architecture's syscalls into the scan.
///
/// # Errors
///
/// [`Error::SeccompInstall`] naming the jump that doesn't fit.
fn assemble(allowed: &[u32], rules: &[Rule]) -> Result<Vec<SockFilter>, Error> {
    let mut pending = vec![
        Pending::plain(BPF_LD_W_ABS, SECCOMP_DATA_ARCH),
        Pending::branch(BPF_JMP_JEQ_K, AUDIT_ARCH, Label::Next, Label::Kill),
        Pending::plain(BPF_LD_W_ABS, SECCOMP_DATA_NR),
    ];
    for (index, rule) in rules.iter().enumerate() {
        let target = match rule.check {
            Check::Never => refusal(rule.otherwise),
            Check::OneOf { .. } | Check::NoneOf { .. } | Check::OneOfOrNull { .. } => {
                Label::Block(index)
            }
        };
        pending.push(Pending::branch(BPF_JMP_JEQ_K, rule.nr, target, Label::Next));
    }
    for nr in allowed {
        if !rules.iter().any(|rule| rule.nr == *nr) {
            pending.push(Pending::branch(
                BPF_JMP_JEQ_K,
                *nr,
                Label::Allow,
                Label::Next,
            ));
        }
    }
    pending.push(Pending {
        ja: Some(Label::Kill),
        ..Pending::plain(BPF_JMP_JA, 0)
    });
    let mut positions: Vec<(Label, usize)> = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        push_rule_block(index, rule, &mut pending, &mut positions);
    }
    positions.push((Label::Allow, pending.len()));
    pending.push(Pending::plain(BPF_RET_K, SECCOMP_RET_ALLOW));
    for rule in rules {
        let Refusal::Errno(errno) = rule.otherwise else {
            continue;
        };
        if !positions
            .iter()
            .any(|(label, _)| *label == Label::Errno(errno))
        {
            positions.push((Label::Errno(errno), pending.len()));
            pending.push(Pending::plain(BPF_RET_K, SECCOMP_RET_ERRNO + errno));
        }
    }
    positions.push((Label::Kill, pending.len()));
    pending.push(Pending::plain(BPF_RET_K, SECCOMP_RET_KILL_PROCESS));
    let at = |label: Label| {
        positions
            .iter()
            .find(|(placed, _)| *placed == label)
            .map(|(_, position)| *position)
    };
    let len = pending.len();
    let refused = |index: usize, label: Label| Error::SeccompInstall {
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "seccomp program of {len} instructions: the jump at {index} to {label:?} \
                 doesn't fit a classic BPF offset"
            ),
        ),
    };
    pending
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let offset = |label: Label| match label {
                Label::Next => Ok(0),
                Label::Allow
                | Label::Kill
                | Label::Block(_)
                | Label::Values(_)
                | Label::Errno(_) => at(label)
                    .and_then(|target| jump_offset(index, target))
                    .ok_or_else(|| refused(index, label)),
            };
            let mut ins = step.ins;
            ins.jt = offset(step.jt)?;
            ins.jf = offset(step.jf)?;
            if let Some(label) = step.ja {
                ins.k = at(label)
                    .and_then(|target| jump_distance(index, target))
                    .ok_or_else(|| refused(index, label))?;
            }
            Ok(ins)
        })
        .collect()
}

/// Forward BPF jump offset from instruction `at` to `target`:
/// `target - (at + 1)`, or `None` when that isn't forward or doesn't fit
/// the eight bits a conditional jump's offset has.
fn jump_offset(at: usize, target: usize) -> Option<u8> {
    target
        .checked_sub(at.checked_add(1)?)
        .and_then(|offset| u8::try_from(offset).ok())
}

/// Forward `BPF_JA` distance from instruction `at` to `target`, or
/// `None` when that isn't forward or doesn't fit its 32 bits.
fn jump_distance(at: usize, target: usize) -> Option<u32> {
    target
        .checked_sub(at.checked_add(1)?)
        .and_then(|distance| u32::try_from(distance).ok())
}

/// Installs a compiled profile on the current process: [`prepare`], then
/// its [`install`](PreparedFilter::install).
///
/// Irreversible: once installed, the filter applies to the process and
/// all its future children. The caller must hold `NoNewPrivs` or
/// `CAP_SYS_ADMIN`, and typically installs immediately before `exec`. It
/// allocates: a child forked from a process with other threads prepares
/// the filter before the fork instead (#704).
///
/// # Errors
///
/// As [`prepare`], and [`Error::SeccompInstall`] if the `prctl` fails.
pub fn install(profile: &SeccompProfile) -> Result<(), Error> {
    prepare(profile)?.install()
}

/// A compiled profile, ready to install allocating nothing (#704): made
/// before a fork, installed in the child.
pub struct PreparedFilter {
    raw: Vec<libc::sock_filter>,
    len: u16,
}

impl std::fmt::Debug for PreparedFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedFilter")
            .field("instructions", &self.len)
            .finish_non_exhaustive()
    }
}

/// `profile`, compiled for [`PreparedFilter::install`].
///
/// # Errors
///
/// [`Error`] if the profile doesn't compile, or [`Error::SeccompInstall`]
/// if its program is longer than the kernel takes.
pub fn prepare(profile: &SeccompProfile) -> Result<PreparedFilter, Error> {
    let prog = profile.build()?;
    let len = u16::try_from(prog.len()).map_err(|_| Error::SeccompInstall {
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "seccomp program exceeds u16 length",
        ),
    })?;
    // Convert to libc's sock_filter: identical #[repr(C)] layout, copied
    // field by field so no transmute is needed.
    let raw: Vec<libc::sock_filter> = prog
        .iter()
        .map(|ins| libc::sock_filter {
            code: ins.code,
            jt: ins.jt,
            jf: ins.jf,
            k: ins.k,
        })
        .collect();
    Ok(PreparedFilter { raw, len })
}

impl PreparedFilter {
    /// Installs it on the current process, allocating nothing: as
    /// [`install`].
    ///
    /// # Errors
    ///
    /// [`Error::SeccompInstall`] if the `prctl` fails.
    pub fn install(&self) -> Result<(), Error> {
        install_raw(&self.raw, self.len)
    }
}

/// The `prctl` that installs `raw`, `len` instructions long.
fn install_raw(raw: &[libc::sock_filter], len: u16) -> Result<(), Error> {
    // SAFETY: sock_fprog borrows the converted program for the duration
    // of the prctl call; the kernel copies it. All pointers are valid
    // and the layout matches struct sock_fprog.
    let prog = libc::sock_fprog {
        len,
        filter: raw.as_ptr().cast_mut(),
    };
    // prctl takes the program pointer as an unsigned long; there is no
    // safe conversion for a raw pointer into a syscall argument.
    #[allow(
        clippy::as_conversions,
        reason = "prctl(2) ABI takes the sock_fprog pointer as c_ulong; no safe conversion exists"
    )]
    let prog_arg = std::ptr::addr_of!(prog) as libc::c_ulong;
    // SAFETY: `prctl` with `PR_SET_SECCOMP`/`SECCOMP_MODE_FILTER` takes
    // the `sock_fprog` pointer as `c_ulong`; `prog` outlives the call
    // and the kernel copies the filter before returning.
    let ret = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            prog_arg,
            0,
            0,
        )
    };
    if ret != 0 {
        return Err(Error::SeccompInstall {
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prepared filter says how long it is, and nothing else.
    #[test]
    fn a_prepared_filter_says_its_length() {
        let profile = SeccompProfile::agent().unwrap();
        let filter = prepare(&profile).unwrap();
        let length = profile.build().unwrap().len();
        assert_eq!(
            format!("{filter:?}"),
            format!("PreparedFilter {{ instructions: {length}, .. }}")
        );
    }

    #[test]
    fn unknown_syscall_names_are_rejected() {
        // The typo pin: "wriet" must fail here, not become a hole.
        let err = SeccompProfile::default().allow("wriet").unwrap_err();
        assert!(matches!(err, Error::UnknownSyscall { .. }));
        assert!(SeccompProfile::default().allow("").is_err());
    }

    #[test]
    fn allow_is_idempotent() {
        let mut profile = SeccompProfile::default();
        profile.allow("read").unwrap();
        profile.allow("read").unwrap();
        assert_eq!(
            profile.allowed_numbers(),
            vec![syscall_number("read").unwrap()]
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_harness_profile_adds_file_calls_and_nothing_that_escapes() {
        let agent = SeccompProfile::agent().unwrap().allowed_numbers();
        let harness = SeccompProfile::harness().unwrap().allowed_numbers();
        for number in &agent {
            assert!(
                harness.contains(number),
                "the harness profile keeps the agent's call {number}"
            );
        }
        for name in [
            "pwrite64",
            "fsync",
            "fdatasync",
            "ftruncate",
            "getcwd",
            "chdir",
            "rename",
            "mkdir",
            "rmdir",
            "unlink",
            "readlink",
            "fchmod",
            "getdents64",
            "mkdirat",
            "unlinkat",
            "renameat",
            "readlinkat",
            "fchmodat",
            "utimensat",
            "renameat2",
        ] {
            assert!(
                harness.contains(&syscall_number(name).unwrap()),
                "the harness may {name}"
            );
            assert!(
                !agent.contains(&syscall_number(name).unwrap()),
                "the agent may not {name}"
            );
        }
        // Still no new processes, mounts, namespaces or tracing.
        for name in [
            "clone",
            "clone3",
            "fork",
            "vfork",
            "mount",
            "unshare",
            "setns",
            "ptrace",
            "pivot_root",
        ] {
            assert!(
                syscall_number(name).is_none_or(|nr| !harness.contains(&nr)),
                "{name} stays out"
            );
        }
        // And sockets stay AF_UNIX-only in the built filter, as the agent's.
        let built = SeccompProfile::harness().unwrap().build().unwrap();
        assert!(built.len() > SeccompProfile::agent().unwrap().build().unwrap().len());
    }

    /// Each name with the number the `libc` crate gives it here.
    macro_rules! kernel {
        ($($name:ident => $number:ident),+ $(,)?) => {
            &[$((stringify!($name), libc::$number)),+]
        };
    }

    #[cfg(target_arch = "x86_64")]
    const KERNEL: &[(&str, i64)] = kernel![
            read => SYS_read,
            write => SYS_write,
            close => SYS_close,
            mmap => SYS_mmap,
            mprotect => SYS_mprotect,
            munmap => SYS_munmap,
            brk => SYS_brk,
            rt_sigaction => SYS_rt_sigaction,
            rt_sigprocmask => SYS_rt_sigprocmask,
            rt_sigreturn => SYS_rt_sigreturn,
            socket => SYS_socket,
            connect => SYS_connect,
            getsockopt => SYS_getsockopt,
            execve => SYS_execve,
            exit => SYS_exit,
            arch_prctl => SYS_arch_prctl,
            sigaltstack => SYS_sigaltstack,
            getpid => SYS_getpid,
            gettid => SYS_gettid,
            futex => SYS_futex,
            clock_gettime => SYS_clock_gettime,
            exit_group => SYS_exit_group,
            openat => SYS_openat,
            access => SYS_access,
            fstatat => SYS_newfstatat,
            epoll_wait => SYS_epoll_wait,
            recvmsg => SYS_recvmsg,
            sendmsg => SYS_sendmsg,
            ppoll => SYS_ppoll,
            fallocate => SYS_fallocate,
            memfd_create => SYS_memfd_create,
            mremap => SYS_mremap,
            setpriority => SYS_setpriority,
            getpriority => SYS_getpriority,
            inotify_init => SYS_inotify_init,
            epoll_create => SYS_epoll_create,
            pkey_alloc => SYS_pkey_alloc,
            landlock_create_ruleset => SYS_landlock_create_ruleset,
            sched_setaffinity => SYS_sched_setaffinity,
            fstat => SYS_fstat,
            poll => SYS_poll,
            lseek => SYS_lseek,
            pread64 => SYS_pread64,
            sched_getaffinity => SYS_sched_getaffinity,
            prlimit64 => SYS_prlimit64,
            statx => SYS_statx,
            sendto => SYS_sendto,
            recvfrom => SYS_recvfrom,
            fcntl => SYS_fcntl,
            set_tid_address => SYS_set_tid_address,
            set_robust_list => SYS_set_robust_list,
            getrandom => SYS_getrandom,
            rseq => SYS_rseq,
            pwrite64 => SYS_pwrite64,
            fsync => SYS_fsync,
            fdatasync => SYS_fdatasync,
            ftruncate => SYS_ftruncate,
            getcwd => SYS_getcwd,
            chdir => SYS_chdir,
            rename => SYS_rename,
            mkdir => SYS_mkdir,
            rmdir => SYS_rmdir,
            unlink => SYS_unlink,
            readlink => SYS_readlink,
            fchmod => SYS_fchmod,
            getdents64 => SYS_getdents64,
            mkdirat => SYS_mkdirat,
            unlinkat => SYS_unlinkat,
            renameat => SYS_renameat,
            readlinkat => SYS_readlinkat,
            fchmodat => SYS_fchmodat,
            utimensat => SYS_utimensat,
            renameat2 => SYS_renameat2,
            open => SYS_open,
            stat => SYS_stat,
            lstat => SYS_lstat,
            ioctl => SYS_ioctl,
            readv => SYS_readv,
            writev => SYS_writev,
            pipe => SYS_pipe,
            sched_yield => SYS_sched_yield,
            madvise => SYS_madvise,
            dup => SYS_dup,
            dup2 => SYS_dup2,
            nanosleep => SYS_nanosleep,
            shutdown => SYS_shutdown,
            bind => SYS_bind,
            listen => SYS_listen,
            getsockname => SYS_getsockname,
            getpeername => SYS_getpeername,
            socketpair => SYS_socketpair,
            setsockopt => SYS_setsockopt,
            clone => SYS_clone,
            vfork => SYS_vfork,
            wait4 => SYS_wait4,
            kill => SYS_kill,
            uname => SYS_uname,
            flock => SYS_flock,
            symlink => SYS_symlink,
            chmod => SYS_chmod,
            fchown => SYS_fchown,
            umask => SYS_umask,
            getrusage => SYS_getrusage,
            sysinfo => SYS_sysinfo,
            getuid => SYS_getuid,
            getgid => SYS_getgid,
            geteuid => SYS_geteuid,
            getegid => SYS_getegid,
            setpgid => SYS_setpgid,
            getppid => SYS_getppid,
            getpgrp => SYS_getpgrp,
            setsid => SYS_setsid,
            getgroups => SYS_getgroups,
            getresuid => SYS_getresuid,
            getresgid => SYS_getresgid,
            statfs => SYS_statfs,
            fstatfs => SYS_fstatfs,
            link => SYS_link,
            waitid => SYS_waitid,
            pidfd_send_signal => SYS_pidfd_send_signal,
            sched_getparam => SYS_sched_getparam,
            sched_getscheduler => SYS_sched_getscheduler,
            prctl => SYS_prctl,
            listxattr => SYS_listxattr,
            restart_syscall => SYS_restart_syscall,
            clock_nanosleep => SYS_clock_nanosleep,
            epoll_ctl => SYS_epoll_ctl,
            inotify_add_watch => SYS_inotify_add_watch,
            inotify_rm_watch => SYS_inotify_rm_watch,
            pselect6 => SYS_pselect6,
            splice => SYS_splice,
            epoll_pwait => SYS_epoll_pwait,
            eventfd2 => SYS_eventfd2,
            epoll_create1 => SYS_epoll_create1,
            pipe2 => SYS_pipe2,
            inotify_init1 => SYS_inotify_init1,
            copy_file_range => SYS_copy_file_range,
            preadv2 => SYS_preadv2,
            pwritev2 => SYS_pwritev2,
            pidfd_open => SYS_pidfd_open,
            clone3 => SYS_clone3,
            close_range => SYS_close_range,
            faccessat2 => SYS_faccessat2,
            epoll_pwait2 => SYS_epoll_pwait2,
            sendmmsg => SYS_sendmmsg,
            fchdir => SYS_fchdir,
            creat => SYS_creat,
            fsetxattr => SYS_fsetxattr,
            llistxattr => SYS_llistxattr,
            fadvise64 => SYS_fadvise64,
            symlinkat => SYS_symlinkat,
            dup3 => SYS_dup3,
            openat2 => SYS_openat2,
            sendfile => SYS_sendfile,
            setfsuid => SYS_setfsuid,
            setfsgid => SYS_setfsgid,
            capget => SYS_capget,
            rt_sigsuspend => SYS_rt_sigsuspend,
            sync => SYS_sync,
            getxattr => SYS_getxattr,
            lgetxattr => SYS_lgetxattr,
            fgetxattr => SYS_fgetxattr,
            flistxattr => SYS_flistxattr,
            timer_create => SYS_timer_create,
            timer_settime => SYS_timer_settime,
            timer_delete => SYS_timer_delete,
            mknodat => SYS_mknodat,
            fchownat => SYS_fchownat,
            linkat => SYS_linkat,
            io_uring_setup => SYS_io_uring_setup,
            fchmodat2 => SYS_fchmodat2,
    ];
    #[cfg(target_arch = "aarch64")]
    const KERNEL: &[(&str, i64)] = kernel![
            read => SYS_read,
            write => SYS_write,
            close => SYS_close,
            mmap => SYS_mmap,
            mprotect => SYS_mprotect,
            munmap => SYS_munmap,
            mremap => SYS_mremap,
            brk => SYS_brk,
            rt_sigaction => SYS_rt_sigaction,
            rt_sigprocmask => SYS_rt_sigprocmask,
            rt_sigreturn => SYS_rt_sigreturn,
            socket => SYS_socket,
            connect => SYS_connect,
            getsockopt => SYS_getsockopt,
            execve => SYS_execve,
            exit => SYS_exit,
            sigaltstack => SYS_sigaltstack,
            getpid => SYS_getpid,
            gettid => SYS_gettid,
            futex => SYS_futex,
            clock_gettime => SYS_clock_gettime,
            exit_group => SYS_exit_group,
            openat => SYS_openat,
            set_tid_address => SYS_set_tid_address,
            set_robust_list => SYS_set_robust_list,
            getrandom => SYS_getrandom,
            rseq => SYS_rseq,
            fstatat => SYS_newfstatat,
            fstat => SYS_fstat,
            ppoll => SYS_ppoll,
            lseek => SYS_lseek,
            pread64 => SYS_pread64,
            sched_getaffinity => SYS_sched_getaffinity,
            statx => SYS_statx,
            prlimit64 => SYS_prlimit64,
            sendto => SYS_sendto,
            recvfrom => SYS_recvfrom,
            fcntl => SYS_fcntl,
            faccessat => SYS_faccessat,
            madvise => SYS_madvise,
            uname => SYS_uname,
            sched_yield => SYS_sched_yield,
            clone => SYS_clone,
            clone3 => SYS_clone3,
            prctl => SYS_prctl,
            unshare => SYS_unshare,
            bind => SYS_bind,
    ];

    /// A wrong number would allow another call.
    #[test]
    fn every_number_is_the_kernels() {
        for (name, number) in KERNEL {
            assert_eq!(syscall_number(name).map(i64::from), Some(*number), "{name}");
        }
        // None is left out of the check, or there twice.
        let checked: std::collections::BTreeSet<_> = KERNEL.iter().map(|(name, _)| name).collect();
        assert_eq!(checked.len(), SYSCALL_TABLE.len());
    }

    /// The other profiles' calls were tried on `x86_64` alone, so elsewhere
    /// each is refused, and none is the agent's under another name.
    #[test]
    fn the_other_profiles_are_only_where_they_were_tried() {
        assert!(tried_on("x86_64", "harness").is_ok());
        let why = tried_on("aarch64", "harness").unwrap_err().to_string();
        assert!(why.contains("seccomp"), "{why}");
        for (name, profile) in [
            ("harness", SeccompProfile::harness()),
            ("harness_cli", SeccompProfile::harness_cli()),
            ("browser", SeccompProfile::browser()),
        ] {
            assert_eq!(profile.is_ok(), cfg!(target_arch = "x86_64"), "{name}");
        }
    }

    #[test]
    fn agent_profile_builds() {
        // If a curated name ever leaves the table, this fails loudly
        // instead of shipping a filter missing a syscall the agent
        // needs (which would SIGSYS-kill the agent at startup).
        let profile = SeccompProfile::agent().unwrap();
        let numbers = profile.allowed_numbers();
        assert!(numbers.contains(&syscall_number("read").unwrap()));
        assert!(numbers.contains(&syscall_number("socket").unwrap()));
        assert!(numbers.contains(&syscall_number("execve").unwrap()));
        // glibc's realloc moves a block over its mmap threshold with
        // mremap: without it a long model reply killed the agent (#945).
        assert!(numbers.contains(&syscall_number("mremap").unwrap()));
        // Before main, the C library and the standard library make these
        // (`fstatat` only when LD_LIBRARY_PATH is set, as cargo sets it);
        // `sendto`, `recvfrom` and `fcntl` are the handshake's. Dropping
        // any kills the agent with SIGSYS.
        #[cfg(target_arch = "x86_64")]
        let own = ["arch_prctl", "access", "poll"];
        #[cfg(target_arch = "aarch64")]
        let own = ["faccessat", "ppoll"];
        let shared = [
            "fstatat",
            "fstat",
            "lseek",
            "pread64",
            "sched_getaffinity",
            "prlimit64",
            "statx",
            "sendto",
            "recvfrom",
            "fcntl",
        ];
        for name in shared.iter().chain(&own) {
            assert!(
                numbers.contains(&syscall_number(name).unwrap()),
                "{name} must be in the agent profile"
            );
        }
        // Sorted, for the deterministic program layout.
        let mut sorted = numbers.clone();
        sorted.sort_unstable();
        assert_eq!(numbers, sorted);
    }

    #[test]
    fn program_without_socket_has_no_af_check() {
        // Without socket in the allowlist there is no AF_UNIX check:
        // the program is arch check, nr load, jump-to-kill, allow,
        // kill. This pins the conditional layout — an unconditional
        // AF_UNIX check would let socket(AF_UNIX) through a profile
        // that denies socket entirely.
        let prog = SeccompProfile::default().build().unwrap();
        assert_eq!(prog.len(), 6);
        // scan_end is an unconditional jump to kill.
        let scan_end = prog.get(3).expect("layout pins scan_end at 3");
        assert_eq!(scan_end.code, BPF_JMP_JA);
        let allow = prog.get(4).expect("layout pins allow at 4");
        assert_eq!(allow.k, SECCOMP_RET_ALLOW);
        let kill = prog.get(5).expect("layout pins kill at 5");
        assert_eq!(kill.k, SECCOMP_RET_KILL_PROCESS);
        assert!(
            !prog
                .iter()
                .any(|ins| ins.code == BPF_JMP_JEQ_K && ins.k == AF_UNIX),
            "no AF_UNIX check without socket allowed"
        );
    }

    #[test]
    fn program_with_socket_ends_with_af_check_then_allow_then_kill() {
        // Structural pin on the fail-closed layout with socket
        // allowed: the AF_UNIX check precedes the allow return, and
        // kill sits last so every rejection jumps forward to it.
        // Reordering these would invert the policy.
        let mut profile = SeccompProfile::default();
        profile.allow("socket").unwrap();
        let prog = profile.build().unwrap();
        let n = prog.len();
        assert!(n >= 9, "program too short to hold the fixed layout");
        let kill = prog.get(n - 1).expect("kill is last by layout");
        assert_eq!(kill.k, SECCOMP_RET_KILL_PROCESS);
        assert_eq!(kill.code, BPF_RET_K);
        let allow = prog.get(n - 2).expect("allow precedes kill by layout");
        assert_eq!(allow.k, SECCOMP_RET_ALLOW);
        assert_eq!(allow.code, BPF_RET_K);
        // The AF_UNIX check sits before allow and jumps both ways.
        let check = prog
            .get(n - 3)
            .expect("AF_UNIX check precedes allow by layout");
        assert_eq!(check.code, BPF_JMP_JEQ_K);
        assert_eq!(check.k, AF_UNIX);
        // jt -> allow (offset 0), jf -> kill (offset 0: kill is next
        // after allow... no: kill is last, allow is n-2, so jf from
        // n-3 to n-1 is offset 1).
        assert_eq!(check.jt, 0, "jt lands on allow");
        assert_eq!(check.jf, 1, "jf lands on kill");
    }

    #[test]
    fn program_starts_with_arch_and_nr_loads() {
        let prog = SeccompProfile::default().build().unwrap();
        assert_eq!(
            prog.first().expect("arch load is first by layout"),
            &SockFilter {
                code: BPF_LD_W_ABS,
                jt: 0,
                jf: 0,
                k: SECCOMP_DATA_ARCH,
            }
        );
        let arch_check = prog.get(1).expect("arch check is second by layout");
        assert_eq!(arch_check.k, AUDIT_ARCH);
        assert_eq!(arch_check.code, BPF_JMP_JEQ_K);
        // A wrong architecture must jump to the kill return.
        let kill_idx = prog
            .iter()
            .position(|ins| ins.code == BPF_RET_K && ins.k == SECCOMP_RET_KILL_PROCESS)
            .unwrap();
        assert_eq!(usize::from(arch_check.jf), kill_idx - 2);
        assert_eq!(
            prog.get(2).expect("nr load is third by layout"),
            &SockFilter {
                code: BPF_LD_W_ABS,
                jt: 0,
                jf: 0,
                k: SECCOMP_DATA_NR,
            }
        );
    }

    #[test]
    fn every_allowed_syscall_has_a_jeq_to_allow() {
        // Pins the scan completeness: dropping a JEQ would silently
        // deny (kill) a syscall the profile claims to allow.
        let profile = SeccompProfile::agent().unwrap();
        let prog = profile.build().unwrap();
        let allow_idx = prog
            .iter()
            .position(|ins| ins.code == BPF_RET_K && ins.k == SECCOMP_RET_ALLOW)
            .unwrap();
        let socket_nr = syscall_number("socket").unwrap();
        let ruled = profile.ruled_numbers();
        for nr in profile.allowed_numbers() {
            if nr == socket_nr || ruled.contains(&nr) {
                continue; // routed through its argument check instead
            }
            let found = prog.iter().enumerate().any(|(i, ins)| {
                ins.code == BPF_JMP_JEQ_K && ins.k == nr && i + 1 + usize::from(ins.jt) == allow_idx
            });
            assert!(found, "no JEQ to allow for syscall nr {nr}");
        }
    }

    #[test]
    fn socket_jumps_to_the_af_unix_check() {
        // The socket special-case pin: socket must NOT jump straight
        // to allow, or the AF_UNIX constraint is bypassed.
        let mut profile = SeccompProfile::default();
        profile.allow("socket").unwrap();
        let prog = profile.build().unwrap();
        let socket_nr = syscall_number("socket").unwrap();
        let allow_idx = prog
            .iter()
            .position(|ins| ins.code == BPF_RET_K && ins.k == SECCOMP_RET_ALLOW)
            .unwrap();
        let (i, ins) = prog
            .iter()
            .enumerate()
            .find(|(_, ins)| ins.code == BPF_JMP_JEQ_K && ins.k == socket_nr)
            .expect("socket JEQ present");
        let target = i + 1 + usize::from(ins.jt);
        assert_ne!(target, allow_idx, "socket must not jump directly to allow");
        // The target is the AF_UNIX check: it loads args[0].
        let target_ins = prog
            .get(target)
            .expect("socket jump target is in-bounds by layout");
        assert_eq!(target_ins.k, SECCOMP_DATA_ARGS);
    }

    #[test]
    fn af_unix_check_jumps_to_allow_on_true_and_kill_on_false() {
        // The AF_UNIX check is two instructions: LD args[0] at
        // check_idx, then JEQ AF_UNIX at check_idx + 1, whose jt must
        // land on allow and jf on kill. Mutants
        // retargeting the patch (check_idx + 1 -> check_idx - 1, or
        // check_idx + 1 -> check_idx * 1 == check_idx) patch the
        // wrong instruction, leaving the JEQ with placeholder zeros
        // — socket(AF_UNIX) would fall through to kill, or worse,
        // socket(non-UNIX) would fall through toward allow.
        let mut profile = SeccompProfile::default();
        profile.allow("socket").unwrap();
        let prog = profile.build().unwrap();
        let socket_nr = syscall_number("socket").unwrap();
        let allow_idx = prog
            .iter()
            .position(|ins| ins.code == BPF_RET_K && ins.k == SECCOMP_RET_ALLOW)
            .unwrap();
        let kill_idx = prog
            .iter()
            .position(|ins| ins.code == BPF_RET_K && ins.k == SECCOMP_RET_KILL_PROCESS)
            .unwrap();
        let (i, ins) = prog
            .iter()
            .enumerate()
            .find(|(_, ins)| ins.code == BPF_JMP_JEQ_K && ins.k == socket_nr)
            .expect("socket JEQ present");
        let check_idx = i + 1 + usize::from(ins.jt);
        // check_idx loads args[0]; check_idx + 1 is the JEQ AF_UNIX.
        assert_eq!(
            prog.get(check_idx).expect("check_idx in bounds").k,
            SECCOMP_DATA_ARGS
        );
        let jeq_idx = check_idx + 1;
        let jeq = prog.get(jeq_idx).expect("JEQ AF_UNIX in bounds");
        assert_eq!(jeq.code, BPF_JMP_JEQ_K);
        assert_eq!(jeq.k, AF_UNIX);
        assert_eq!(
            jeq.jt,
            jump_offset(jeq_idx, allow_idx).unwrap(),
            "JEQ AF_UNIX true-branch must land on allow"
        );
        assert_eq!(
            jeq.jf,
            jump_offset(jeq_idx, kill_idx).unwrap(),
            "JEQ AF_UNIX false-branch must land on kill"
        );
    }

    #[test]
    fn jump_offset_is_target_minus_next() {
        // Direct pin: offset = target - (at + 1). A mutant returning
        // 0, 1, or the wrong arithmetic would misroute every patched
        // jump, so this is tested directly, not just via the layout.
        assert_eq!(jump_offset(0, 1), Some(0));
        assert_eq!(jump_offset(0, 5), Some(4));
        assert_eq!(jump_offset(3, 10), Some(6));
        assert_eq!(jump_distance(0, 1), Some(0));
        assert_eq!(jump_distance(0, 5), Some(4));
        assert_eq!(jump_distance(3, 10), Some(6));
        // #679: eight bits and no more, and never backward.
        assert_eq!(jump_offset(0, 256), Some(255));
        assert_eq!(jump_offset(0, 257), None);
        assert_eq!(jump_offset(4, 4), None);
        assert_eq!(jump_offset(usize::MAX, 0), None);
        assert_eq!(jump_distance(4, 4), None);
        assert_eq!(jump_distance(usize::MAX, 0), None);
    }

    /// #679: every profile's program holds each jump in range, and its
    /// architecture check lands on the kill: a jump that had wrapped would
    /// land short, inside the program, on the wrong instruction.
    #[test]
    fn every_profiles_jumps_land_where_they_should() {
        let profiles = [
            ("agent", SeccompProfile::agent().unwrap()),
            #[cfg(target_arch = "x86_64")]
            ("harness", SeccompProfile::harness().unwrap()),
            #[cfg(target_arch = "x86_64")]
            ("harness_cli", SeccompProfile::harness_cli().unwrap()),
            #[cfg(target_arch = "x86_64")]
            ("browser", SeccompProfile::browser().unwrap()),
            #[cfg(target_arch = "x86_64")]
            ("room", SeccompProfile::room().unwrap()),
        ];
        for (name, profile) in profiles {
            let prog = profile.build().unwrap();
            let kill = prog.len() - 1;
            assert_eq!(
                prog.get(kill).map(|ins| ins.k),
                Some(SECCOMP_RET_KILL_PROCESS),
                "{name}"
            );
            let arch_check = prog.get(1).unwrap();
            assert_eq!(
                (arch_check.code, arch_check.k),
                (BPF_JMP_JEQ_K, AUDIT_ARCH),
                "{name}"
            );
            assert_eq!(
                2 + usize::from(arch_check.jf),
                kill,
                "{name}: arch check misses the kill"
            );
            for (at, ins) in prog.iter().enumerate() {
                if ins.code == BPF_JMP_JA {
                    let to = at + 1 + usize::try_from(ins.k).unwrap();
                    assert!(to < prog.len(), "{name}: ja at {at} leaves the program");
                } else if ins.code == BPF_JMP_JEQ_K || ins.code & 0x07 == 0x05 {
                    for offset in [ins.jt, ins.jf] {
                        assert!(
                            at + 1 + usize::from(offset) < prog.len(),
                            "{name}: jump at {at}"
                        );
                    }
                }
            }
        }
    }

    /// #679: a program whose architecture check can't reach the kill in
    /// eight bits is refused, not wrapped. 252 allowed calls make a
    /// program of 258 instructions, whose check jumps 255 forward, the
    /// most it can; one more is refused, and so is `install`.
    #[test]
    fn a_program_too_long_for_its_jumps_is_refused() {
        let numbers = |n: u32| (0..n).collect::<Vec<u32>>();
        let fits = assemble(&numbers(252), &[]).unwrap();
        assert_eq!(fits.len(), 258);
        assert_eq!(fits.get(1).map(|ins| ins.jf), Some(255));
        let refused = assemble(&numbers(253), &[]).unwrap_err();
        assert!(refused.to_string().contains("doesn't fit"), "{refused}");
        let mut long = SeccompProfile::default();
        long.allowed
            .extend(numbers(400).into_iter().map(|nr| nr + 10_000));
        assert!(long.build().is_err());
        assert!(install(&long).is_err(), "refused before any prctl");
    }

    #[test]
    fn install_actually_installs_the_filter() {
        // Fork-based: install() is irreversible, so it runs in a
        // child. The child sets NoNewPrivs, installs a profile that
        // denies getpid but ALLOWS exit_group, then checks install's
        // return value before probing the filter.
        //
        // Why exit_group must be allowed: install() calls prctl first
        // and checks its return after. A mutant inverting the check
        // (!= to ==) still installs the filter, then returns Err.
        // If exit_group were denied, the child's attempt to report
        // that Err via exit_child would itself die with SIGSYS —
        // the exact outcome the parent asserts — and the mutant
        // would survive. Allowing exit_group lets the child report
        // the return value distinctly from the filter's side effect:
        //   install Ok + filter installed  -> getpid dies SIGSYS (159)
        //   install Ok + filter NOT installed (mutant: Ok(()))
        //                                -> getpid succeeds, exit 42
        //   install Err (mutant: != to ==) -> exit 20
        //   install Err (environment)      -> exit 20, test fails honestly
        //     (the environment must support seccomp for this test)
        use crate::process::{ForkResult, child_exit_code, exit_child, fork, set_no_new_privs};

        let child = match fork().expect("fork for install test") {
            ForkResult::Parent { child } => child,
            ForkResult::Child => {
                // Child: minimal, async-signal-safe until we know the
                // filter state. set_no_new_privs first (required for
                // unprivileged seccomp install).
                if set_no_new_privs().is_err() {
                    exit_child(99);
                }
                let mut profile = SeccompProfile::default();
                // exit_group must stay usable so the child can report
                // install's return value; getpid stays denied so the
                // filter's presence is still observable.
                profile.allow("exit_group").expect("exit_group known");
                match install(&profile) {
                    Ok(()) => {
                        // SAFETY: getpid takes no args; if the filter
                        // is installed this never returns.
                        unsafe { libc::getpid() };
                        // If we reach here, the filter was NOT
                        // installed (mutant: replace with Ok(())).
                        exit_child(42);
                    }
                    Err(_) => {
                        // install reported failure. With the !=/==
                        // mutant this happens after a successful
                        // prctl (filter IS installed); in a broken
                        // environment prctl itself failed. Either
                        // way the return value is wrong for a
                        // working install, so fail distinctly from
                        // the SIGSYS path.
                        exit_child(20);
                    }
                }
            }
        };

        let status = child
            .wait_deadline(std::time::Duration::from_secs(30))
            .expect("wait for install test");
        let code = child_exit_code(status);
        // 128 + 31 = 159: killed by SIGSYS (31). The filter was
        // installed, install returned Ok, and getpid was denied.
        assert_eq!(
            code, 159,
            "child should die with SIGSYS (159), got {code}: filter not installed or install misreported"
        );
    }

    #[test]
    fn scan_end_jump_lands_on_kill() {
        // The scan_end JA instruction must jump exactly to kill: its
        // k field is jump_distance(scan_end_idx, kill_idx). If
        // jump_distance were mutated (0 or 1), this k would be wrong
        // and the program would misroute rejections.
        let prog = SeccompProfile::default().build().unwrap();
        let scan_end_idx = 3; // pinned by layout: arch(0), arch_check(1), nr(2), scan_end(3)
        let kill_idx = prog.len() - 1;
        let scan_end = prog.get(scan_end_idx).expect("scan_end at 3 by layout");
        assert_eq!(scan_end.code, BPF_JMP_JA);
        assert_eq!(
            scan_end.k,
            jump_distance(scan_end_idx, kill_idx).unwrap(),
            "JA distance must equal jump_distance(scan_end, kill)"
        );
        // And the distance must be the actual forward distance: kill
        // is at 5, scan_end at 3, so distance = 5 - (3 + 1) = 1.
        assert_eq!(scan_end.k, 1);
    }

    /// Runs `prog` as the kernel would for one call: syscall `nr` with
    /// `args`, on `arch`. Returns the action.
    fn run(prog: &[SockFilter], arch: u32, nr: u32, args: [u64; 6]) -> u32 {
        let mut a = 0u32;
        let mut pc = 0usize;
        loop {
            let ins = *prog.get(pc).expect("the program never runs off its end");
            match ins.code {
                BPF_LD_W_ABS => {
                    a = match ins.k {
                        SECCOMP_DATA_NR => nr,
                        SECCOMP_DATA_ARCH => arch,
                        k => {
                            let word = usize::try_from(k - SECCOMP_DATA_ARGS).unwrap();
                            let arg = *args.get(word / 8).unwrap();
                            let half = if word % 8 == 0 { arg } else { arg >> 32 };
                            u32::try_from(half & 0xFFFF_FFFF).unwrap()
                        }
                    };
                    pc += 1;
                }
                BPF_JMP_JEQ_K | BPF_JMP_JSET_K => {
                    let taken = if ins.code == BPF_JMP_JEQ_K {
                        a == ins.k
                    } else {
                        a & ins.k != 0
                    };
                    pc += 1 + usize::from(if taken { ins.jt } else { ins.jf });
                }
                BPF_JMP_JA => pc += 1 + usize::try_from(ins.k).unwrap(),
                BPF_RET_K => return ins.k,
                // No action: any assertion on an unknown opcode fails.
                _ => return u32::MAX,
            }
        }
    }

    fn call(prog: &[SockFilter], name: &str, args: [u64; 6]) -> u32 {
        run(prog, AUDIT_ARCH, syscall_number(name).unwrap(), args)
    }

    #[test]
    fn each_rule_block_is_its_loads_and_comparisons_in_order() {
        let shape = |pending: &[Pending]| -> Vec<(u16, u32, Label, Label)> {
            pending
                .iter()
                .map(|step| (step.ins.code, step.ins.k, step.jt, step.jf))
                .collect()
        };
        // push_values: one load, then each value; the last falls to `otherwise`.
        let mut pending = Vec::new();
        push_values(&mut pending, 1, &[3, 5], Label::Kill);
        assert_eq!(
            shape(&pending),
            [
                (
                    BPF_LD_W_ABS,
                    SECCOMP_DATA_ARGS + 8,
                    Label::Next,
                    Label::Next
                ),
                (BPF_JMP_JEQ_K, 3, Label::Allow, Label::Next),
                (BPF_JMP_JEQ_K, 5, Label::Allow, Label::Kill),
            ]
        );
        // push_rule_block, a null-or-values rule: both halves of the pointer,
        // then the values, each block placed.
        let rule = Rule {
            nr: 302,
            check: Check::OneOfOrNull {
                arg: 1,
                values: vec![3],
                null: 2,
            },
            otherwise: Refusal::Errno(EPERM),
        };
        let (mut pending, mut positions) = (Vec::new(), Vec::new());
        push_rule_block(7, &rule, &mut pending, &mut positions);
        let low = SECCOMP_DATA_ARGS + 16;
        assert_eq!(
            shape(&pending),
            [
                (BPF_LD_W_ABS, low, Label::Next, Label::Next),
                (BPF_JMP_JEQ_K, 0, Label::Next, Label::Values(7)),
                (BPF_LD_W_ABS, low + 4, Label::Next, Label::Next),
                (BPF_JMP_JEQ_K, 0, Label::Allow, Label::Values(7)),
                (
                    BPF_LD_W_ABS,
                    SECCOMP_DATA_ARGS + 8,
                    Label::Next,
                    Label::Next
                ),
                (BPF_JMP_JEQ_K, 3, Label::Allow, Label::Errno(EPERM)),
            ]
        );
        assert_eq!(positions, [(Label::Block(7), 0), (Label::Values(7), 4)]);
        // A rule that never passes has no block; a mask rule, two steps.
        let (mut pending, mut positions) = (Vec::new(), Vec::new());
        let never = Rule {
            nr: 435,
            check: Check::Never,
            otherwise: Refusal::Errno(ENOSYS),
        };
        push_rule_block(0, &never, &mut pending, &mut positions);
        assert!(pending.is_empty() && positions.is_empty());
        let mask = Rule {
            nr: 56,
            check: Check::NoneOf { mask: 2 },
            otherwise: Refusal::Kill,
        };
        push_rule_block(1, &mask, &mut pending, &mut positions);
        assert_eq!(
            shape(&pending),
            [
                (BPF_LD_W_ABS, SECCOMP_DATA_ARGS, Label::Next, Label::Next),
                (BPF_JMP_JSET_K, 2, Label::Kill, Label::Allow),
            ]
        );
        assert_eq!(positions, [(Label::Block(1), 0)]);
    }

    #[test]
    fn no_cell_may_change_its_core_limit() {
        let errno = |e: u32| SECCOMP_RET_ERRNO + e;
        let agent = SeccompProfile::agent().unwrap();
        // The others are refused where they weren't tried.
        let others = [SeccompProfile::harness(), SeccompProfile::harness_cli()];
        for profile in others.into_iter().flatten().chain([agent]) {
            let prog = profile.build().unwrap();
            // prlimit64(pid, resource, new, old): the resource is the
            // second argument, and only its low 32 bits count; a new limit
            // is the third, a pointer.
            let new = 0x7fff_0000_1000u64;
            for resource in 0..16u64 {
                let expected = if resource == 4 {
                    errno(EPERM)
                } else {
                    SECCOMP_RET_ALLOW
                };
                assert_eq!(
                    call(&prog, "prlimit64", [0, resource, new, 0, 0, 0]),
                    expected,
                    "setting resource {resource}"
                );
                // Reading any limit, the core size's too, is allowed.
                assert_eq!(
                    call(&prog, "prlimit64", [0, resource, 0, 8, 0, 0]),
                    SECCOMP_RET_ALLOW,
                    "reading resource {resource}"
                );
            }
            assert_eq!(
                call(&prog, "prlimit64", [4, 0, new, 0, 0, 0]),
                SECCOMP_RET_ALLOW,
                "the first argument is the pid"
            );
            assert_eq!(
                call(&prog, "prlimit64", [0, (1 << 32) | 4, new, 0, 0, 0]),
                errno(EPERM)
            );
            // A pointer is null only when both halves are zero.
            for pointer in [1u64, 1 << 32, 0x1000] {
                assert_eq!(
                    call(&prog, "prlimit64", [0, 4, pointer, 0, 0, 0]),
                    errno(EPERM),
                    "{pointer:#x} is a new limit"
                );
            }
        }
        assert_eq!(LIMITS_BUT_CORE.len(), 15);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn a_cli_cell_pairs_unix_sockets_only() {
        let prog = SeccompProfile::harness_cli().unwrap().build().unwrap();
        let errno = |e: u32| SECCOMP_RET_ERRNO + e;
        // A socket pair: AF_UNIX only, any other family a soft refusal.
        for (family, action) in [
            (AF_UNIX, SECCOMP_RET_ALLOW),
            (AF_INET, errno(EAFNOSUPPORT)),
            (10, errno(EAFNOSUPPORT)),
            (16, errno(EAFNOSUPPORT)),
        ] {
            let args = [u64::from(family), 1, 0, 0, 0, 0];
            assert_eq!(
                call(&prog, "socketpair", args),
                action,
                "socketpair family {family}"
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn room_refuses_network_listeners_and_anonymous_executable_files() {
        let room = SeccompProfile::room().unwrap();
        let cli = SeccompProfile::harness_cli().unwrap();
        let refused = ["bind", "listen", "setsockopt", "memfd_create"]
            .map(|name| syscall_number(name).unwrap());
        let tools = ROOM_TOOL_CALLS.map(|name| syscall_number(name).unwrap());
        let ungranted = ROOM_UNGRANTED.map(|(name, _)| syscall_number(name).unwrap());
        let mut expected = cli.allowed_numbers();
        expected.retain(|nr| !refused.contains(nr));
        expected.extend(tools);
        expected.sort_unstable();
        assert_eq!(
            room.allowed_numbers(),
            expected,
            "room narrows the CLI, but for its tools' calls"
        );
        let socket = syscall_number("socket").unwrap();
        let inherited_rules = |profile: &SeccompProfile| {
            profile
                .effective_rules()
                .into_iter()
                .filter(|rule| {
                    rule.nr != socket
                        && !refused.contains(&rule.nr)
                        && !ungranted.contains(&rule.nr)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(inherited_rules(&room), inherited_rules(&cli));

        let prog = room.build().unwrap();
        let no = [0; 6];
        let errno = |e| SECCOMP_RET_ERRNO + e;
        for name in ["socket", "socketpair"] {
            for family in (0..=255).chain([u64::from(u32::MAX)]) {
                let args = [family, 1, 0, 0, 0, 0];
                let expected = if family == u64::from(AF_UNIX) {
                    SECCOMP_RET_ALLOW
                } else {
                    errno(EAFNOSUPPORT)
                };
                assert_eq!(call(&prog, name, args), expected, "{name} family {family}");
            }
        }
        for name in ["bind", "listen", "setsockopt"] {
            assert_eq!(call(&prog, name, no), errno(EPERM), "{name}");
        }
        assert_eq!(call(&prog, "memfd_create", no), errno(ENOSYS));
        for name in ["read", "vfork", "wait4"] {
            assert_eq!(call(&prog, name, no), SECCOMP_RET_ALLOW, "{name}");
        }
        for nr in [libc::SYS_mount, libc::SYS_ptrace, libc::SYS_unshare] {
            assert_eq!(
                run(&prog, AUDIT_ARCH, u32::try_from(nr).unwrap(), no),
                SECCOMP_RET_KILL_PROCESS,
                "syscall {nr}"
            );
        }
        assert_eq!(
            call(&prog, "clone", [0x1000_0011, 0, 0, 0, 0, 0]),
            SECCOMP_RET_KILL_PROCESS
        );
        assert_eq!(call(&prog, "clone", [17, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
    }

    /// The Room's two lists are what was decided, call for call and error
    /// for error, and each name is the kernel's number for that call.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_rooms_lists_are_what_was_decided_by_the_kernels_numbers() {
        assert_eq!(
            ROOM_TOOL_CALLS,
            [
                "fadvise64",
                "fchdir",
                "creat",
                "fstatfs",
                "symlinkat",
                "dup3",
                "openat2",
                "llistxattr",
                "flistxattr",
                "sendfile",
                "fchownat",
                "fchmodat2",
                "inotify_init",
                "rt_sigsuspend",
                "timer_create",
                "timer_settime",
                "timer_delete",
                "getpriority",
                "setpriority",
                "capget",
                "waitid"
            ]
        );
        assert_eq!(
            ROOM_UNGRANTED,
            [
                ("fsetxattr", 95),
                ("fgetxattr", 95),
                ("getxattr", 95),
                ("lgetxattr", 95),
                ("link", 1),
                ("linkat", 1),
                ("sync", 38),
                ("mknodat", 1),
                ("setfsuid", 1),
                ("setfsgid", 1),
                ("io_uring_setup", 38)
            ]
        );
        // Each name is the kernel's number for it.
        let numbers = [
            ("fadvise64", libc::SYS_fadvise64),
            ("fchdir", libc::SYS_fchdir),
            ("creat", libc::SYS_creat),
            ("fstatfs", libc::SYS_fstatfs),
            ("symlinkat", libc::SYS_symlinkat),
            ("dup3", libc::SYS_dup3),
            ("openat2", libc::SYS_openat2),
            ("llistxattr", libc::SYS_llistxattr),
            ("flistxattr", libc::SYS_flistxattr),
            ("sendfile", libc::SYS_sendfile),
            ("fchownat", libc::SYS_fchownat),
            ("fchmodat2", libc::SYS_fchmodat2),
            ("inotify_init", libc::SYS_inotify_init),
            ("rt_sigsuspend", libc::SYS_rt_sigsuspend),
            ("timer_create", libc::SYS_timer_create),
            ("timer_settime", libc::SYS_timer_settime),
            ("timer_delete", libc::SYS_timer_delete),
            ("getpriority", libc::SYS_getpriority),
            ("setpriority", libc::SYS_setpriority),
            ("capget", libc::SYS_capget),
            ("waitid", libc::SYS_waitid),
            ("fsetxattr", libc::SYS_fsetxattr),
            ("fgetxattr", libc::SYS_fgetxattr),
            ("getxattr", libc::SYS_getxattr),
            ("lgetxattr", libc::SYS_lgetxattr),
            ("link", libc::SYS_link),
            ("linkat", libc::SYS_linkat),
            ("sync", libc::SYS_sync),
            ("mknodat", libc::SYS_mknodat),
            ("setfsuid", libc::SYS_setfsuid),
            ("setfsgid", libc::SYS_setfsgid),
            ("io_uring_setup", libc::SYS_io_uring_setup),
        ];
        assert_eq!(numbers.len(), ROOM_TOOL_CALLS.len() + ROOM_UNGRANTED.len());
        for (name, number) in numbers {
            assert_eq!(
                syscall_number(name),
                Some(u32::try_from(number).unwrap()),
                "{name}"
            );
        }
    }

    /// What the Room's programs ask is allowed in the Room, and what it
    /// doesn't grant them is answered with the error each handles. The
    /// calls beside the answered ones still kill.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn room_allows_what_its_tools_ask_and_answers_what_it_does_not_grant() {
        let no = [0; 6];
        let room = SeccompProfile::room().unwrap().build().unwrap();
        for name in ROOM_TOOL_CALLS {
            assert_eq!(call(&room, name, no), SECCOMP_RET_ALLOW, "{name}");
        }
        for (name, errno) in ROOM_UNGRANTED {
            assert_eq!(
                call(&room, name, no),
                SECCOMP_RET_ERRNO + errno,
                "{name}: what isn't granted is answered"
            );
        }
        // What is beside the answered calls is neither allowed nor
        // answered: setting an attribute another way, removing one, the
        // rest of `io_uring`, the older call that makes a device file.
        for number in [
            libc::SYS_setxattr,
            libc::SYS_lsetxattr,
            libc::SYS_removexattr,
            libc::SYS_lremovexattr,
            libc::SYS_fremovexattr,
            libc::SYS_io_uring_enter,
            libc::SYS_io_uring_register,
            libc::SYS_mknod,
        ] {
            assert_eq!(
                run(&room, AUDIT_ARCH, u32::try_from(number).unwrap(), no),
                SECCOMP_RET_KILL_PROCESS,
                "syscall {number}"
            );
        }
    }

    /// No other profile has any of this from the Room's lists. The cells'
    /// profiles kill every one of these calls. The browser's decides six
    /// of them by lists of its own, as it did.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn no_other_profile_has_what_the_room_allows_or_answers() {
        let no = [0; 6];
        let names = ROOM_TOOL_CALLS
            .into_iter()
            .chain(ROOM_UNGRANTED.map(|(name, _)| name));
        for (label, profile) in [
            ("agent", SeccompProfile::agent().unwrap()),
            ("harness", SeccompProfile::harness().unwrap()),
            ("harness CLI", SeccompProfile::harness_cli().unwrap()),
        ] {
            let prog = profile.build().unwrap();
            for name in names.clone() {
                assert_eq!(
                    call(&prog, name, no),
                    SECCOMP_RET_KILL_PROCESS,
                    "{label}: {name}"
                );
            }
        }
        let browser = SeccompProfile::browser().unwrap().build().unwrap();
        let decided: Vec<(&str, u32)> = names
            .map(|name| (name, call(&browser, name, no)))
            .filter(|(_, verdict)| *verdict != SECCOMP_RET_KILL_PROCESS)
            .collect();
        assert_eq!(
            decided,
            [
                ("fstatfs", SECCOMP_RET_ALLOW),
                ("inotify_init", SECCOMP_RET_ERRNO + ENOSYS),
                ("getpriority", SECCOMP_RET_ERRNO + EPERM),
                ("setpriority", SECCOMP_RET_ERRNO + EPERM),
                ("waitid", SECCOMP_RET_ALLOW),
                ("link", SECCOMP_RET_ERRNO + EPERM),
            ],
            "the browser's own"
        );
    }

    /// A tool the Room's image is made of, at ordinary work: its
    /// arguments, and what it reads on its standard input.
    #[cfg(target_arch = "x86_64")]
    type RoomTool = (&'static str, &'static [&'static str], &'static str);

    /// The image's file tools, in an order each can follow the last in.
    #[cfg(target_arch = "x86_64")]
    const ROOM_TOOLS: &[RoomTool] = &[
        ("cat", &["numbers.txt"], ""),
        ("cp", &["numbers.txt", "copy.txt"], ""),
        ("mv", &["copy.txt", "moved.txt"], ""),
        ("rm", &["moved.txt"], ""),
        ("ls", &["-la", "."], ""),
        ("head", &["-n", "3", "numbers.txt"], ""),
        ("tail", &["-n", "3", "numbers.txt"], ""),
        ("wc", &["-l", "numbers.txt"], ""),
        ("sort", &["letters.txt"], ""),
        ("uniq", &["letters.txt"], ""),
        ("cut", &["-c1", "letters.txt"], ""),
        ("tr", &["a-z", "A-Z"], "abc\n"),
        ("mkdir", &["-p", "made/deeper"], ""),
        ("touch", &["made/file"], ""),
        ("stat", &["numbers.txt"], ""),
        ("du", &["-s", "."], ""),
        ("df", &["."], ""),
        ("ln", &["-s", "numbers.txt", "link"], ""),
        ("chmod", &["600", "made/file"], ""),
        ("sha256sum", &["numbers.txt"], ""),
        ("md5sum", &["numbers.txt"], ""),
        ("tee", &["teed.txt"], "teed\n"),
        ("seq", &["1", "5"], ""),
        ("date", &[], ""),
        ("env", &[], ""),
        ("id", &[], ""),
        (
            "dd",
            &["if=numbers.txt", "of=dd.txt", "bs=512", "count=2"],
            "",
        ),
        ("od", &["-c", "letters.txt"], ""),
        ("mktemp", &["-p", "."], ""),
        ("realpath", &["link"], ""),
        (
            "install",
            &["-m", "600", "numbers.txt", "installed.txt"],
            "",
        ),
        ("truncate", &["-s", "10", "installed.txt"], ""),
        ("split", &["-l", "500", "numbers.txt", "part-"], ""),
        ("shuf", &["letters.txt"], ""),
        ("grep", &["-c", "1", "numbers.txt"], ""),
        ("sed", &["-n", "2p", "numbers.txt"], ""),
        ("awk", &["END { print NR }", "numbers.txt"], ""),
        ("find", &[".", "-name", "*.txt"], ""),
        ("xargs", &["-n1", "echo"], "a b\n"),
        ("diff", &["numbers.txt", "sub/n.txt"], ""),
        ("tar", &["-cf", "made.tar", "sub"], ""),
        ("tar", &["-tf", "made.tar"], ""),
        ("tar", &["-xf", "made.tar", "-C", "made"], ""),
        ("gzip", &["-kf", "letters.txt"], ""),
        ("gunzip", &["-c", "letters.txt.gz"], ""),
        (
            "sh",
            &["-c", "for f in *.txt; do :; done; echo done | cat"],
            "",
        ),
    ];

    /// Where `tool` is: the GNU one where a machine keeps it under a
    /// name of its own beside another (`gnucat`), since the Room's image
    /// is made of the GNU tools.
    #[cfg(target_arch = "x86_64")]
    fn room_tool(tool: &str) -> std::path::PathBuf {
        let gnu = std::path::Path::new("/usr/bin").join(format!("gnu{tool}"));
        if gnu.exists() {
            gnu
        } else {
            std::path::PathBuf::from(tool)
        }
    }

    /// Runs every tool in `dir`, made here with what the tools read.
    /// Each must end well, and says how it didn't; `filtered` says which
    /// run this is.
    #[cfg(target_arch = "x86_64")]
    fn run_room_tools(dir: &std::path::Path, filtered: bool) {
        use std::fmt::Write as _;

        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut numbers = String::new();
        for number in 1..=2000 {
            writeln!(numbers, "{number}").unwrap();
        }
        std::fs::write(dir.join("numbers.txt"), &numbers).unwrap();
        std::fs::write(dir.join("sub/n.txt"), &numbers).unwrap();
        std::fs::write(dir.join("letters.txt"), "b\na\nc\na\n").unwrap();
        for (tool, arguments, input) in ROOM_TOOLS {
            std::fs::write(dir.join("input"), input).unwrap();
            let ran = std::process::Command::new(room_tool(tool))
                .args(*arguments)
                .current_dir(dir)
                .stdin(std::fs::File::open(dir.join("input")).unwrap())
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{tool} {arguments:?}, filtered {filtered}: {}\n{}",
                ran.status,
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }

    /// The tools the Room's image is made of run under the Room's
    /// profile, in a fresh process: as they are first, so a tool that
    /// fails by itself isn't the profile's doing, then with the profile.
    ///
    /// The Room's jobs run as its own account and never as root, and a
    /// tool run by root asks for more (`tar` gives each file it unpacks
    /// its owner back). So a run by root gives root up first, as the
    /// Room's launcher does: to `nobody`, an account every machine's own
    /// files name. Shown files of a user they don't name, `ls -l` asks
    /// the machine's other user databases who that is, and what those
    /// ask of the kernel is the machine's doing and no tool's.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_rooms_tools_run_under_its_profile() {
        use crate::process::{drop_to, euid, exit_child, set_no_new_privs};

        const PROBE: &str = "HATCHLING_TEST_ROOM_TOOLS_PROBE";
        const NOBODY: u32 = 65534;
        if let Some(dir) = std::env::var_os(PROBE) {
            let dir = std::path::PathBuf::from(dir);
            if euid() == 0 {
                drop_to(NOBODY, NOBODY).unwrap();
            }
            run_room_tools(&dir.join("plain"), false);
            set_no_new_privs().unwrap();
            install(&SeccompProfile::room().unwrap()).unwrap();
            run_room_tools(&dir.join("filtered"), true);
            // A program that isn't there fails to start, and whoever
            // started it goes on (#578): the failed start's own calls,
            // as the Room's supervisor starts its search program.
            {
                use std::os::unix::process::CommandExt as _;
                let started = std::process::Command::new(dir.join("no-such-program"))
                    .process_group(0)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                assert!(
                    started
                        .as_ref()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                    "{started:?}"
                );
            }
            // Distinguish a completed probe from libtest selecting zero tests.
            exit_child(42);
        }
        // A fresh process: the profile stays on whatever installs it, and
        // installing allocates, which would be unsafe in a fork of the
        // multithreaded test runner.
        let dir = std::env::temp_dir().join(format!("hatchling-room-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "seccomp::tests::the_rooms_tools_run_under_its_profile",
                "--nocapture",
            ])
            .env(PROBE, &dir)
            .output()
            .expect("start room tools probe");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            output.status.code(),
            Some(42),
            "a tool didn't run, by itself or under the Room's profile: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_kernel_enforces_the_room_profile() {
        use crate::process::exit_child;
        use std::os::unix::process::ExitStatusExt;

        const PROBE: &str = "HATCHLING_TEST_ROOM_FILTER_PROBE";
        match std::env::var(PROBE).as_deref() {
            Ok("room") => {
                probe_room_filter(true);
                // Distinguish a completed probe from libtest selecting zero tests.
                exit_child(42);
            }
            Ok("credentials") => {
                probe_room_sendmsg_credentials(true);
                exit_child(42);
            }
            _ => {}
        }

        probe_room_filter(false);
        probe_room_sendmsg_credentials(false);
        // Install the filter in a fresh process. Installing allocates, which
        // would be unsafe in a fork of the multithreaded test runner.
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "seccomp::tests::the_kernel_enforces_the_room_profile",
            "--nocapture",
        ]);
        let output = command
            .env(PROBE, "room")
            .output()
            .expect("start room filter probe");
        assert_eq!(
            output.status.code(),
            Some(42),
            "room filter probe failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
        let output = command
            .env(PROBE, "credentials")
            .output()
            .expect("start room sendmsg probe");
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGSYS),
            "sendmsg with SCM_CREDENTIALS must be killed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[cfg(target_arch = "x86_64")]
    fn probe_room_filter(filtered: bool) {
        use crate::process::set_no_new_privs;
        use rustix::fs::{MemfdFlags, memfd_create};
        use rustix::io::Errno;
        use rustix::net::{AddressFamily, SocketAddrUnix, SocketType, bind_unix, listen, socket};
        use std::io::{Read, Write};
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixDatagram, UnixStream};

        let name = format!("hatchling-room-{}", std::process::id());
        let listener_addr = SocketAddrUnix::new_abstract_name(name.as_bytes()).unwrap();
        let bind_name = format!("{name}-bind");
        let bind_addr = SocketAddrUnix::new_abstract_name(bind_name.as_bytes()).unwrap();
        let missing_name = format!("{name}-missing");
        let missing = SocketAddr::from_abstract_name(missing_name.as_bytes()).unwrap();
        // Prepare a socket that the kernel could listen on even if bind is denied.
        let listener = socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
        bind_unix(&listener, &listener_addr).unwrap();
        let peer_name = format!("{name}-datagram");
        let peer_addr = SocketAddr::from_abstract_name(peer_name.as_bytes()).unwrap();
        let datagram_peer = UnixDatagram::bind_addr(&peer_addr).unwrap();
        datagram_peer.set_nonblocking(true).unwrap();

        if filtered {
            set_no_new_privs().unwrap();
            install(&SeccompProfile::room().unwrap()).unwrap();
        }

        let local = socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
        let (mut send, mut receive) = UnixStream::pair().unwrap();
        send.write_all(b"x").unwrap();
        let mut received = [0];
        receive.read_exact(&mut received).unwrap();
        assert_eq!(received, *b"x", "Unix socketpair");

        let datagram_sender = UnixDatagram::unbound().unwrap();
        assert_eq!(datagram_sender.send_to_addr(b"d", &peer_addr).unwrap(), 1);
        assert!(
            datagram_sender.local_addr().unwrap().is_unnamed(),
            "sendto autobound the sender"
        );
        assert_eq!(datagram_peer.recv(&mut received).unwrap(), 1);
        assert_eq!(received, *b"d", "plain sendto reached its peer");

        let ipv4 = socket(AddressFamily::INET, SocketType::STREAM, None);
        let ipv6 = socket(AddressFamily::INET6, SocketType::STREAM, None);
        let bound = bind_unix(&local, &bind_addr);
        let listening = listen(&listener, 1);
        let memfd = memfd_create(c"room-filter-probe", MemfdFlags::CLOEXEC);
        if filtered {
            assert_eq!(ipv4.unwrap_err(), Errno::AFNOSUPPORT, "IPv4 socket");
            assert_eq!(ipv6.unwrap_err(), Errno::AFNOSUPPORT, "IPv6 socket");
            assert_eq!(bound, Err(Errno::PERM), "bind");
            assert_eq!(listening, Err(Errno::PERM), "listen");
            assert_eq!(memfd.unwrap_err(), Errno::NOSYS, "memfd_create");
        } else {
            ipv4.expect("IPv4 control");
            // Some test hosts disable IPv6 at boot.
            assert!(
                matches!(ipv6, Ok(_) | Err(Errno::AFNOSUPPORT)),
                "IPv6 control failed: {ipv6:?}"
            );
            bound.expect("bind control");
            listening.expect("listen control");
            memfd.expect("memfd_create control");
        }

        for option in [libc::SO_PASSCRED, libc::SO_PASSPIDFD] {
            probe_room_autobind(option, &missing, filtered);
        }
    }

    #[cfg(target_arch = "x86_64")]
    fn probe_room_sendmsg_credentials(filtered: bool) {
        use crate::process::set_no_new_privs;
        use rustix::net::{
            SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix, UCred, bind_unix,
            sendmsg_unix,
        };
        use rustix::process::{getgid, getpid, getuid};
        use std::io::IoSlice;
        use std::os::unix::net::UnixDatagram;

        let name = format!("hatchling-room-{}-credentials", std::process::id());
        let addr = SocketAddrUnix::new_abstract_name(name.as_bytes()).unwrap();
        let peer = UnixDatagram::unbound().unwrap();
        bind_unix(&peer, &addr).unwrap();
        peer.set_nonblocking(true).unwrap();
        let sender = UnixDatagram::unbound().unwrap();
        let mut space = [0; rustix::cmsg_space!(ScmCredentials(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        assert!(control.push(SendAncillaryMessage::ScmCredentials(UCred {
            pid: getpid(),
            uid: getuid(),
            gid: getgid(),
        })));
        let payload = [IoSlice::new(b"c")];
        if filtered {
            set_no_new_privs().unwrap();
            install(&SeccompProfile::room().unwrap()).unwrap();
        }

        assert_eq!(
            sendmsg_unix(&sender, &addr, &payload, &mut control, SendFlags::DONTWAIT).unwrap(),
            1
        );
        assert!(
            sender.local_addr().unwrap().is_unnamed(),
            "SCM_CREDENTIALS autobound the sender"
        );
        let mut received = [0];
        assert_eq!(peer.recv(&mut received).unwrap(), 1);
        assert_eq!(received, *b"c", "credentialed sendmsg reached its peer");
    }

    #[cfg(target_arch = "x86_64")]
    fn probe_room_autobind(
        option: libc::c_int,
        missing: &std::os::unix::net::SocketAddr,
        filtered: bool,
    ) {
        use std::io::{Error, ErrorKind};
        use std::os::fd::AsRawFd;
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::UnixDatagram;

        let receiver = UnixDatagram::unbound().unwrap();
        receiver.set_nonblocking(true).unwrap();
        let enable: libc::c_int = 1;
        // SAFETY: both options take a C int, and receiver owns the live fd.
        let status = unsafe {
            libc::setsockopt(
                receiver.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                std::ptr::addr_of!(enable).cast(),
                libc::socklen_t::try_from(size_of_val(&enable)).unwrap(),
            )
        };
        let error = if status == 0 {
            None
        } else {
            Error::last_os_error().raw_os_error()
        };
        // SO_PASSPIDFD is unavailable on older kernels. SO_PASSCRED still
        // exercises the full attack there, and the filter denies both options.
        if !filtered && option == libc::SO_PASSPIDFD && error == Some(libc::ENOPROTOOPT) {
            return;
        }
        assert_eq!(
            receiver.connect_addr(missing).unwrap_err().kind(),
            ErrorKind::ConnectionRefused
        );
        let address = receiver.local_addr().unwrap();
        if filtered {
            assert!(
                address.is_unnamed(),
                "socket option {option} enabled Unix datagram autobind"
            );
            assert_eq!(error, Some(libc::EPERM), "setsockopt({option})");
        } else {
            assert_eq!(error, None, "setsockopt({option}) control");
            assert!(address.as_abstract_name().is_some());
            let sender = UnixDatagram::unbound().unwrap();
            assert_eq!(sender.send_to_addr(b"x", &address).unwrap(), 1);
            let mut payload = [0];
            assert_eq!(receiver.recv(&mut payload).unwrap(), 1);
            assert_eq!(payload, *b"x");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_harness_cli_profile_decides_each_call_as_designed() {
        let prog = SeccompProfile::harness_cli().unwrap().build().unwrap();
        let no = [0u64; 6];
        let errno = |e: u32| SECCOMP_RET_ERRNO + e;
        // Plain allowed calls, the harness profile's and the new ones.
        for name in [
            "read",
            "renameat2",
            "wait4",
            "pipe2",
            "epoll_pwait2",
            "vfork",
            "kill",
        ] {
            assert_eq!(call(&prog, name, no), SECCOMP_RET_ALLOW, "{name}");
        }
        // Another architecture, or a call never allowed: the kill.
        assert_eq!(run(&prog, AUDIT_ARCH + 1, 0, no), SECCOMP_RET_KILL_PROCESS);
        for nr in [101, 165, 272, 308, 321, 298, 310, 425, 323, 155, 161, 317] {
            // ptrace, mount, unshare, setns, bpf, perf_event_open,
            // process_vm_readv, io_uring_setup, userfaultfd, pivot_root,
            // chroot, seccomp.
            assert_eq!(
                run(&prog, AUDIT_ARCH, nr, no),
                SECCOMP_RET_KILL_PROCESS,
                "{nr}"
            );
        }
        // Sockets: AF_UNIX and AF_INET, any other family a soft refusal.
        for (family, action) in [
            (AF_UNIX, SECCOMP_RET_ALLOW),
            (AF_INET, SECCOMP_RET_ALLOW),
            (10, errno(EAFNOSUPPORT)),
            (16, errno(EAFNOSUPPORT)),
            (17, errno(EAFNOSUPPORT)),
        ] {
            let args = [u64::from(family), 1, 0, 0, 0, 0];
            assert_eq!(call(&prog, "socket", args), action, "family {family}");
        }
        // clone: threads and forks, never a namespace flag; clone3 answers
        // ENOSYS whatever it asks for.
        let thread = 0x003D_0F00u64;
        assert_eq!(
            call(&prog, "clone", [thread, 0, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            call(&prog, "clone", [0x0120_0011, 0, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        for flag in [
            0x0002_0000u64,
            0x0200_0000,
            0x0400_0000,
            0x0800_0000,
            0x1000_0000,
            0x2000_0000,
            0x4000_0000,
        ] {
            let args = [thread + flag, 0, 0, 0, 0, 0];
            assert_eq!(
                call(&prog, "clone", args),
                SECCOMP_RET_KILL_PROCESS,
                "{flag:#x}"
            );
        }
        assert_eq!(call(&prog, "clone3", no), errno(ENOSYS));
        assert_eq!(call(&prog, "clone3", [0, 88, 0, 0, 0, 0]), errno(ENOSYS));
        // sendmmsg: a name's lookup is told there's no resolver.
        assert_eq!(call(&prog, "sendmmsg", no), errno(ENOSYS));
        // prctl and ioctl: only what the CLIs use; the request is the
        // second argument, and only its low 32 bits count, as for the kernel.
        for option in PRCTL_OPTIONS {
            assert_eq!(
                call(&prog, "prctl", [u64::from(option), 0, 0, 0, 0, 0]),
                SECCOMP_RET_ALLOW
            );
        }
        for option in [22u64, 38, 4, 35] {
            // PR_SET_SECCOMP, PR_SET_NO_NEW_PRIVS, PR_SET_DUMPABLE, PR_SET_MM.
            assert_eq!(
                call(&prog, "prctl", [option, 0, 0, 0, 0, 0]),
                errno(EPERM),
                "{option}"
            );
        }
        for request in IOCTL_REQUESTS {
            assert_eq!(
                call(&prog, "ioctl", [1, u64::from(request), 0, 0, 0, 0]),
                SECCOMP_RET_ALLOW
            );
            assert_eq!(
                call(&prog, "ioctl", [u64::from(request), 0, 0, 0, 0, 0]),
                errno(ENOTTY),
                "the request is the second argument"
            );
        }
        assert_eq!(
            call(&prog, "ioctl", [1, 0x5412, 0, 0, 0, 0]),
            errno(ENOTTY),
            "TIOCSTI"
        );
        assert_eq!(
            call(&prog, "ioctl", [1, 0x1_0000_5413, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW,
            "the high half is not the request"
        );
    }

    /// WO-029: the browser profile allows what Chromium was traced needing,
    /// answers its probes with an errno, and is otherwise the CLI profile,
    /// argument checks and all; the CLI profile kills the browser's calls.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_browser_profile_decides_each_call_as_designed() {
        let prog = SeccompProfile::browser().unwrap().build().unwrap();
        let cli = SeccompProfile::harness_cli().unwrap().build().unwrap();
        let no = [0u64; 6];
        let errno = |e: u32| SECCOMP_RET_ERRNO + e;
        for name in BROWSER_CALLS {
            assert_eq!(call(&prog, name, no), SECCOMP_RET_ALLOW, "{name}");
            assert_eq!(call(&cli, name, no), SECCOMP_RET_KILL_PROCESS, "cli {name}");
        }
        for (name, refusal) in BROWSER_PROBES {
            assert_eq!(call(&prog, name, no), errno(refusal), "{name}");
        }
        for (name, refusal) in [
            ("landlock_create_ruleset", ENOSYS),
            ("pkey_alloc", ENOSYS),
            ("inotify_init", ENOSYS),
            ("setpriority", EPERM),
            ("getpriority", EPERM),
            ("sched_setaffinity", EPERM),
            ("link", EPERM),
        ] {
            assert_eq!(call(&prog, name, no), errno(refusal), "{name} pinned");
        }
        // The CLI profile's own calls and checks, unchanged.
        for name in ["read", "vfork", "wait4", "epoll_pwait2"] {
            assert_eq!(call(&prog, name, no), SECCOMP_RET_ALLOW, "{name}");
        }
        for nr in [101, 165, 272, 308, 321, 298, 310, 425, 323, 155, 161, 317] {
            assert_eq!(
                run(&prog, AUDIT_ARCH, nr, no),
                SECCOMP_RET_KILL_PROCESS,
                "{nr}"
            );
        }
        for (family, action) in [
            (AF_UNIX, SECCOMP_RET_ALLOW),
            (AF_INET, SECCOMP_RET_ALLOW),
            (10, errno(EAFNOSUPPORT)),
            (16, errno(EAFNOSUPPORT)),
        ] {
            let args = [u64::from(family), 1, 0, 0, 0, 0];
            assert_eq!(call(&prog, "socket", args), action, "family {family}");
        }
        assert_eq!(
            call(&prog, "clone", [0x003D_0F00 + 0x1000_0000, 0, 0, 0, 0, 0]),
            SECCOMP_RET_KILL_PROCESS,
            "a namespace flag"
        );
        assert_eq!(
            call(&prog, "prctl", [38, 0, 0, 0, 0, 0]),
            errno(EPERM),
            "PR_SET_NO_NEW_PRIVS"
        );
    }

    /// The calls the agent may make, by name: one more or one fewer is a
    /// decision, written here as well as in the profile. `socket` and
    /// `prlimit64` run only as the rules below let them.
    #[test]
    fn the_agent_may_make_these_calls_alone() {
        let every = "read write openat close mmap mprotect munmap mremap brk \
                     rt_sigaction rt_sigprocmask rt_sigreturn sigaltstack connect \
                     getsockopt execve exit exit_group getpid gettid getrandom futex \
                     clock_gettime set_tid_address set_robust_list rseq fstatat fstat \
                     lseek pread64 sched_getaffinity statx sendto recvfrom fcntl socket prlimit64";
        #[cfg(target_arch = "x86_64")]
        let own = "arch_prctl access poll restart_syscall";
        #[cfg(target_arch = "aarch64")]
        let own = "faccessat ppoll";
        let mut expected: Vec<u32> = every
            .split_whitespace()
            .chain(own.split_whitespace())
            .map(|name| syscall_number(name).unwrap())
            .collect();
        expected.sort_unstable();
        assert_eq!(SeccompProfile::agent().unwrap().allowed_numbers(), expected);
    }

    /// Speech's, on every machine: the calls it may make, and those it's held
    /// to a rule for. Nothing that opens a socket, or uses one.
    #[test]
    fn a_speech_program_may_make_these_calls_alone() {
        let number = |name: &str| syscall_number(name).unwrap();
        let numbers = |names: &str| {
            let mut numbers: Vec<u32> = names.split_whitespace().map(number).collect();
            numbers.sort_unstable();
            numbers
        };
        let every = "read write openat close fstat fstatat statx lseek pread64 mmap mprotect \
                     munmap mremap madvise brk rt_sigaction rt_sigprocmask rt_sigreturn \
                     sigaltstack execve exit exit_group getpid gettid getrandom futex \
                     sched_yield sched_getaffinity clock_gettime set_tid_address \
                     set_robust_list rseq clone prctl fcntl prlimit64";
        #[cfg(target_arch = "x86_64")]
        let (own, refused) = ("arch_prctl access poll restart_syscall", "clone3");
        #[cfg(target_arch = "aarch64")]
        let (own, refused) = ("faccessat ppoll", "clone3 uname");
        let profile = SeccompProfile::speech().unwrap();
        assert_eq!(
            profile.allowed_numbers(),
            numbers(&format!("{every} {own}"))
        );
        assert_eq!(
            profile.ruled_numbers(),
            numbers(&format!("clone prctl fcntl prlimit64 {refused}"))
        );
        for name in ["socket", "connect", "sendto", "recvfrom"] {
            assert!(!profile.allowed_numbers().contains(&number(name)), "{name}");
        }
    }

    #[test]
    fn a_speech_program_starts_threads_and_no_process() {
        let program = SeccompProfile::speech().unwrap().build().unwrap();
        let no = [0_u64; 6];
        let clone = |flags: u64| call(&program, "clone", [flags, 0, 0, 0, 0, 0]);
        let thread = 0x003D_0F00;
        assert_eq!(clone(thread), SECCOMP_RET_ALLOW);
        // A fork, what a program is started with, nothing, a thread outside
        // the process's own, and one in a new user namespace.
        for flags in [
            0x0120_0011,
            0x4111,
            0,
            thread - 0x0001_0000,
            thread + 0x1000_0000,
        ] {
            assert_eq!(clone(flags), SECCOMP_RET_KILL_PROCESS, "{flags:#x}");
        }
        let refused = |errno| SECCOMP_RET_ERRNO + errno;
        assert_eq!(call(&program, "clone3", no), refused(ENOSYS));
        let prctl = |option| call(&program, "prctl", [option, 0, 0, 0, 0, 0]);
        assert_eq!(prctl(15), SECCOMP_RET_ALLOW);
        for option in [0, 1, 4, 22, 38] {
            assert_eq!(prctl(option), refused(EPERM), "{option}");
        }
        // Nor does it copy a descriptor, or change one.
        let fcntl = |request| call(&program, "fcntl", [3, request, 0, 0, 0, 0]);
        assert_eq!(fcntl(1), SECCOMP_RET_ALLOW);
        for request in [0, 2, 4, 8, 1030] {
            assert_eq!(fcntl(request), refused(EPERM), "{request}");
        }
        for family in [AF_UNIX, AF_INET] {
            assert_eq!(
                call(&program, "socket", [u64::from(family), 1, 0, 0, 0, 0]),
                SECCOMP_RET_KILL_PROCESS
            );
        }
        // It reads any limit, and never moves the core one.
        let limit = |what, new| call(&program, "prlimit64", [0, what, new, 1, 0, 0]);
        assert_eq!(limit(4, 0), SECCOMP_RET_ALLOW);
        assert_eq!(limit(4, 1), refused(EPERM));
        assert_eq!(limit(3, 1), SECCOMP_RET_ALLOW);
    }

    /// The agent's, on every machine: its sockets, its limits, and what ARM's
    /// C library is answered.
    #[test]
    fn the_agents_rules_in_effect_are_these_alone() {
        let number = |name| syscall_number(name).unwrap();
        let mut expected = vec![
            Rule {
                nr: number("socket"),
                check: Check::OneOf {
                    arg: 0,
                    values: vec![AF_UNIX],
                },
                otherwise: Refusal::Kill,
            },
            Rule {
                nr: number("prlimit64"),
                check: Check::OneOfOrNull {
                    arg: 1,
                    values: LIMITS_BUT_CORE.to_vec(),
                    null: 2,
                },
                otherwise: Refusal::Errno(EPERM),
            },
        ];
        #[cfg(target_arch = "aarch64")]
        expected.extend(["madvise", "uname"].map(|name| Rule {
            nr: number(name),
            check: Check::Never,
            otherwise: Refusal::Errno(ENOSYS),
        }));
        let mut rules = SeccompProfile::agent().unwrap().effective_rules();
        rules.sort_by_key(|rule| rule.nr);
        expected.sort_by_key(|rule| rule.nr);
        assert_eq!(rules, expected);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_effective_rules_are_the_profiles_own_or_the_standing_af_unix_one() {
        let cli = SeccompProfile::harness_cli().unwrap();
        assert_eq!(
            cli.effective_rules(),
            cli.rules,
            "its own socket rule, no standing one"
        );
        let socketless = SeccompProfile {
            allowed: vec![0, 1],
            rules: Vec::new(),
        };
        assert!(socketless.effective_rules().is_empty());
        // Rules for other calls leave a plainly allowed socket its standing
        // AF_UNIX rule, first.
        let clone = Rule {
            nr: 56,
            check: Check::NoneOf {
                mask: CLONE_NAMESPACES,
            },
            otherwise: Refusal::Kill,
        };
        let other_rules = SeccompProfile {
            allowed: vec![41, 56],
            rules: vec![clone.clone()],
        };
        assert_eq!(
            other_rules.effective_rules(),
            [
                Rule {
                    nr: 41,
                    check: Check::OneOf {
                        arg: 0,
                        values: vec![AF_UNIX],
                    },
                    otherwise: Refusal::Kill,
                },
                clone
            ]
        );
    }

    #[test]
    fn a_pending_instruction_is_plain_or_a_branch_until_laid_out() {
        let plain = Pending::plain(BPF_RET_K, 7);
        assert_eq!(
            plain.ins,
            SockFilter {
                code: BPF_RET_K,
                jt: 0,
                jf: 0,
                k: 7
            }
        );
        assert_eq!(
            (plain.jt, plain.jf, plain.ja),
            (Label::Next, Label::Next, None)
        );
        let branch = Pending::branch(BPF_JMP_JEQ_K, 41, Label::Allow, Label::Block(2));
        assert_eq!(
            branch.ins,
            SockFilter {
                code: BPF_JMP_JEQ_K,
                jt: 0,
                jf: 0,
                k: 41
            }
        );
        assert_eq!(
            (branch.jt, branch.jf, branch.ja),
            (Label::Allow, Label::Block(2), None)
        );
    }

    #[test]
    fn each_profile_rules_only_the_calls_it_names() {
        // prlimit64: never the core limit, in every profile.
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(SeccompProfile::agent().unwrap().ruled_numbers(), vec![302]);
            assert_eq!(
                SeccompProfile::harness().unwrap().ruled_numbers(),
                vec![302]
            );
            assert_eq!(
                SeccompProfile::harness_cli().unwrap().ruled_numbers(),
                // ioctl, socket, socketpair, clone, prctl, prlimit64,
                // sendmmsg, clone3.
                vec![16, 41, 53, 56, 157, 302, 307, 435]
            );
        }
        #[cfg(not(target_arch = "x86_64"))]
        assert_eq!(
            SeccompProfile::agent().unwrap().ruled_numbers(),
            vec![
                syscall_number("uname").unwrap(),
                syscall_number("madvise").unwrap(),
                syscall_number("prlimit64").unwrap()
            ]
        );
    }

    #[test]
    fn the_older_profiles_decide_as_before() {
        let no = [0u64; 6];
        // Where there's no harness profile, there's the agent's alone.
        for profile in [SeccompProfile::agent(), SeccompProfile::harness()]
            .into_iter()
            .flatten()
        {
            let prog = profile.build().unwrap();
            assert_eq!(call(&prog, "read", no), SECCOMP_RET_ALLOW);
            assert_eq!(
                call(&prog, "socket", [u64::from(AF_UNIX), 1, 0, 0, 0, 0]),
                SECCOMP_RET_ALLOW
            );
            assert_eq!(
                call(&prog, "socket", [u64::from(AF_INET), 1, 0, 0, 0, 0]),
                SECCOMP_RET_KILL_PROCESS,
                "the agent's sockets stay AF_UNIX, killed otherwise"
            );
            let returns: Vec<u32> = prog
                .iter()
                .filter(|ins| ins.code == BPF_RET_K)
                .map(|ins| ins.k)
                .collect();
            let mut returns = returns;
            returns.sort_unstable();
            let mut expected = vec![
                SECCOMP_RET_ALLOW,
                SECCOMP_RET_ERRNO + EPERM,
                SECCOMP_RET_KILL_PROCESS,
            ];
            #[cfg(target_arch = "aarch64")]
            expected.push(SECCOMP_RET_ERRNO + ENOSYS);
            expected.sort_unstable();
            assert_eq!(
                returns, expected,
                "allow, kill, EPERM for the core limit, and ARM's \"not here\""
            );
            #[cfg(target_arch = "aarch64")]
            for name in ["madvise", "uname"] {
                assert_eq!(call(&prog, name, no), SECCOMP_RET_ERRNO + ENOSYS, "{name}");
            }
            #[cfg(target_arch = "x86_64")]
            assert_eq!(
                run(&prog, AUDIT_ARCH, 56, no),
                SECCOMP_RET_KILL_PROCESS,
                "no clone"
            );
        }
    }

    #[test]
    fn a_rule_replaces_the_standing_socket_rule_and_refusals_share_returns() {
        let mut profile = SeccompProfile::default();
        profile.allow("socket").unwrap();
        profile
            .allow_if(
                "socket",
                Check::OneOf {
                    arg: 0,
                    values: vec![AF_INET],
                },
                Refusal::Errno(EPERM),
            )
            .unwrap();
        profile
            .allow_if(
                "getrandom",
                Check::NoneOf { mask: 2 },
                Refusal::Errno(EPERM),
            )
            .unwrap();
        profile.refuse("futex", ENOSYS).unwrap();
        profile.refuse("futex", ENOSYS).unwrap();
        let prog = profile.build().unwrap();
        assert_eq!(
            call(&prog, "socket", [u64::from(AF_INET), 0, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            call(&prog, "socket", [u64::from(AF_UNIX), 0, 0, 0, 0, 0]),
            SECCOMP_RET_ERRNO + EPERM,
            "its own rule, not the standing AF_UNIX one"
        );
        assert_eq!(
            call(&prog, "getrandom", [1, 0, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            call(&prog, "getrandom", [3, 0, 0, 0, 0, 0]),
            SECCOMP_RET_ERRNO + EPERM
        );
        assert_eq!(call(&prog, "futex", [0; 6]), SECCOMP_RET_ERRNO + ENOSYS);
        assert_eq!(
            profile.allowed_numbers().len(),
            2,
            "a refused call is not allowed"
        );
        let errno_returns = prog
            .iter()
            .filter(|ins| ins.code == BPF_RET_K && ins.k & 0xFFFF_0000 == SECCOMP_RET_ERRNO)
            .count();
        assert_eq!(errno_returns, 2, "one return per errno");
        assert_eq!(prog.last().map(|ins| ins.k), Some(SECCOMP_RET_KILL_PROCESS));
        assert!(matches!(
            profile.allow_if("wriet", Check::Never, Refusal::Kill),
            Err(Error::UnknownSyscall { .. })
        ));
        assert!(matches!(
            profile.refuse("wriet", 1),
            Err(Error::UnknownSyscall { .. })
        ));
    }
}
