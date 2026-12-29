//! `hatchling-sys`: the one crate that may contain `unsafe`.
//!
//! Part of [Hatchling](https://github.com/undergroundrap/hatchling), published so
//! [`hatchling-runtime`](https://crates.io/crates/hatchling-runtime) can be
//! installed. It carries no stability promise on its own.
//!
//! Licensed AGPL-3.0-or-later, with the additional terms in
//! [NOTICE.md](https://github.com/undergroundrap/hatchling/blob/main/NOTICE.md).
//!
//! Every other crate in the workspace denies `unsafe_code`. This crate
//! owns the entire unsafe surface of the cell boundary: process forking,
//! Linux namespaces, mount-table construction, and seccomp-bpf filter
//! installation. Each module exposes a thin *safe* wrapper whose
//! contract is documented; the `unsafe` blocks inside are small,
//! audited, and each carries a `SAFETY` comment explaining why the call
//! is sound.
//!
//! The wrappers are deliberately low-level: policy (which id map, which
//! mounts, which syscall allowlist) lives in the caller
//! (`hatchling-broker`'s cell spawner). This crate answers "how", never
//! "what".

#![allow(
    unsafe_code,
    reason = "hatchling-sys is the single sanctioned unsafe crate (repo AGENTS.md): it wraps fork/execve/prctl, which rustix does not expose, and every unsafe block carries a SAFETY comment"
)]
#![warn(missing_docs)]

pub mod cgroup;
pub mod copy;
pub mod error;
pub mod fds;
pub mod idmap;
pub mod landlock;
pub mod lock;
pub mod locked_mount;
pub mod mounts;
pub mod namespaces;
pub mod net;
pub mod ownership;
pub mod peercred;
pub mod process;
pub mod room_image;
pub mod room_inbox;
pub mod room_mounts;
pub mod room_skills;
pub mod seccomp;
pub mod subid;
pub mod sync_pipe;
pub mod terminal;
#[cfg(test)]
mod test_socket;
pub mod tree;
pub mod umask;

pub use copy::{
    TreeEntry, TreeLimits, copy_tree, open_regular, open_regular_itself, open_to_replace,
    sync_filesystem,
};
pub use error::Error;
pub use fds::{
    PIPE_ATOMIC_BYTES, StdioKind, cloexec_fds_above_stderr, close_fds_above_stderr_except,
    fd_flags, inherited_device, is_pipe, keep_across_exec, open_fds, pipe, place_across_exec,
    stdio_kind, take_stdin, wait_readable, wait_readable_for, write_whole_to_pipe,
};
pub use idmap::IdMap;
pub use lock::{
    HeldLock, claim_dir, flock_exclusive, flock_holders, flock_shared, hold_dir, in_use, try_lock,
};
pub use locked_mount::{
    Space, is_mount_point, is_read_only, mount_locked_down, share_below, space, unmount_strict,
    unshare_below, verify_locked_down,
};
pub use mounts::{BindMount, MountPlan};
pub use namespaces::{unshare_ipc, unshare_mount, unshare_net, unshare_pid, unshare_user};
pub use ownership::{
    DirShare, FileKind, chmod_dir, chmod_socket, create_private_dir, dir_share, ensure_private_dir,
    give_dir_to, give_to, hand_file_to, hand_over_socket, make_reserved_file, owner_traverses,
    read_file_head, remove_file_of, replace_file, reserve_file_to, share_dir_with_cell,
    trusted_dir_chain, trusted_dir_chain_from, wipe_file_of, wipe_head_of, write_file,
    write_new_file_for,
};
pub use peercred::{RawPeerCred, socket_peercred};
pub use process::{
    AS_USER_MOST, Child, ChildPid, ChildWatch, ForkResult, Limit, ParentWatch, PreparedExec,
    as_user, become_cell_user, child_exit_code, clear_groups, drop_capabilities, drop_to, egid,
    euid, exec, exit_child, fork, hold_core_dumps_off, hold_to, own_session, pause, pid_alive,
    reap_as_init, reap_as_init_with_owner, self_pidfd, set_host_name, set_no_new_privs,
    set_not_dumpable, set_pdeathsig, stop_pidfd_and_confirm_exit, supplementary_groups, uid,
    watch_child, watch_parent,
};
pub use seccomp::{PreparedFilter, SeccompProfile, SockFilter};
pub use sync_pipe::{ChildToParent, ParentToChild, handshake_pipes};
pub use terminal::KeyByKey;
pub use tree::{
    DirId, EMPTY_LIMIT, MAX_CHOWN_ENTRIES, MAX_DEPTH, Removed, chown_tree, chown_tree_beneath,
    empty_tree, empty_tree_beneath, remove_dir_tree, remove_dir_tree_of, remove_tree,
};
pub use umask::{current_umask, with_umask};
