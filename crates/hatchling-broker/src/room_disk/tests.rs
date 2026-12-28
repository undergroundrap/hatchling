//! The room disk with stand-ins: a cryptsetup and an mke2fs this test
//! writes, which record what they're run with, and a keeper that answers
//! each ask with a key of the test's own. Run as anyone; nothing here is
//! root's, or mounts.

use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use hatchling_core::framing::read_frame_or_eof;

use super::*;

/// A key of the test's own, from the OS's randomness: what the keeper
/// stand-in gives every ask.
fn test_key() -> Vec<u8> {
    use std::io::Read as _;
    let mut key = vec![0u8; 64];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut key))
        .unwrap();
    key
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Runs a stand-in that was just written, once, until it starts. It does
/// nothing on this run: it is told so, and leaves at its first line.
///
/// A process another test forked while the file was open for writing
/// holds that descriptor until it goes on to its own program, and for as
/// long as anything holds one the kernel refuses to run the file ("text
/// file busy"). Once the file has started once, nothing holds it, and
/// nothing can come to: it is closed here.
fn settle(tool: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let ran = Command::new(tool)
            .env("HATCHLING_TEST_SETTLE", "1")
            .stdin(Stdio::null())
            .status();
        let busy = ran
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ExecutableFileBusy);
        if busy && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        assert!(ran.unwrap().success(), "a stand-in didn't leave at once");
        return;
    }
}

/// A stand-in that something still holds open for writing can't be run,
/// and settling waits that out: it returns only once the file starts.
#[test]
fn a_stand_in_is_settled_before_it_is_used() {
    let dir = std::env::temp_dir().join(format!("hatchling-settle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let tool = dir.join("tool");
    let script = "#!/bin/sh\n[ -n \"$HATCHLING_TEST_SETTLE\" ] && exit 0\nexit 7\n";
    std::fs::write(&tool, script).unwrap();
    mode(&tool, 0o755);
    // Held open for writing, as a forked child of another test holds it.
    let held = std::fs::OpenOptions::new().write(true).open(&tool).unwrap();
    let busy = Command::new(&tool).status().unwrap_err();
    assert_eq!(busy.kind(), std::io::ErrorKind::ExecutableFileBusy);
    let began = Instant::now();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    settle(&tool);
    assert!(
        began.elapsed() >= Duration::from_millis(300),
        "settled while the file was still held open"
    );
    holder.join().unwrap();
    // Settled, it runs as itself.
    assert_eq!(Command::new(&tool).status().unwrap().code(), Some(7));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_open_volume_requires_the_authenticated_device() {
    let bench = Bench::new("admission-device");
    bench.run(RoomDiskOp::Create).unwrap();
    let reason = with_open_volume(&bench.disk, |_, _| Ok(())).unwrap_err();
    assert!(reason.contains("isn't mapped"), "{reason}");
}

/// A Room session holds the disk's claim, and asks for the disk from
/// inside that hold: a status and a create are answered there, where an
/// ordinary request is refused, and a close or a wipe never is. Nothing
/// is closed or wiped under a live Room.
#[test]
fn a_held_disk_answers_its_holder_and_is_not_closed_under_it() {
    let bench = Bench::new("held-disk");
    bench.run(RoomDiskOp::Create).unwrap();
    let _claim = bench.disk.claim_operation().unwrap().unwrap();
    let reason = bench.run(RoomDiskOp::Status).unwrap_err();
    assert!(reason.contains("in use by another process"), "{reason}");
    let state = || {
        run_held(&bench.disk, &bench.keeper, RoomDiskOp::Status)
            .unwrap()
            .unwrap()
            .state
    };
    assert_eq!(state(), RoomDiskState::Closed);
    let reason = run_held(&bench.disk, &bench.keeper, RoomDiskOp::Create).unwrap_err();
    assert!(reason.contains("there already"), "{reason}");
    for op in [RoomDiskOp::Close, RoomDiskOp::Wipe] {
        assert_eq!(
            run_held(&bench.disk, &bench.keeper, op),
            Err(String::from(HELD))
        );
    }
    assert_eq!(state(), RoomDiskState::Closed, "a held disk was wiped");
}

#[test]
fn room_operations_share_the_kernel_claim() {
    let bench = Bench::new("operation-claim");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, _, _) = two_vault_keys(&bench);
    bench.forget_runs();
    let claim = bench.disk.claim_operation().unwrap().unwrap();
    assert!(hatchling_sys::claim_dir(&bench.root).is_none());
    for op in [
        RoomDiskOp::Create,
        RoomDiskOp::Open,
        RoomDiskOp::Close,
        RoomDiskOp::Status,
        RoomDiskOp::Wipe,
    ] {
        let reason = bench.run(op).unwrap_err();
        assert!(reason.contains("in use by another process"), "{reason}");
    }
    for reason in [
        with_open_volume(&bench.disk, |_, _| Ok(())).unwrap_err(),
        close(&bench.disk).unwrap_err(),
        wipe(&bench.disk).unwrap_err(),
        opens_with(&bench.disk, &old).unwrap_err(),
        rotate(&bench.disk, &old, &new).unwrap_err(),
        status(&bench.disk).unwrap_err(),
    ] {
        assert!(reason.contains("in use by another process"), "{reason}");
    }
    // A look at it is refused in the words doctor reads as a disk in use,
    // and not one that's broken.
    let looked = status(&bench.disk).unwrap_err();
    assert!(looked.starts_with(IN_USE), "{looked}");
    assert!(bench.ran().is_empty(), "a refused operation ran a tool");
    drop(claim);
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    let next = bench.disk.claim_operation().unwrap().unwrap();
    assert!(hatchling_sys::claim_dir(&bench.root).is_none());
    drop(next);
    assert!(hatchling_sys::claim_dir(&bench.root).is_some());
}

/// `close_waiting(disk, wait, pause)` in a thread of its own, failing the
/// test past `most`: a close that never stops retrying is a failure here,
/// not a hang.
fn close_within(
    disk: &RoomDisk,
    wait: Duration,
    pause: Duration,
    most: Duration,
) -> Result<(), String> {
    let disk = disk.clone();
    let (answer, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = answer.send(close_waiting(&disk, wait, pause));
    });
    answered
        .recv_timeout(most)
        .expect("the close was still trying past its wait")
}

/// The service's stop step closes the disk once a claim a process that's
/// ending held is let go (#930), and one that isn't let go is said with
/// who holds it, by id and name, after the wait and not forever.
#[test]
fn the_stop_steps_close_waits_for_a_claim_to_be_let_go() {
    let bench = Bench::new("close-waits");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.forget_runs();
    let claim = bench.disk.claim_operation().unwrap().unwrap();
    let name = std::fs::read_to_string("/proc/self/comm").unwrap();
    let held = format!("held by process {} ({})", std::process::id(), name.trim());
    let most = Duration::from_secs(20);
    let reason = close_within(&bench.disk, Duration::ZERO, Duration::ZERO, most).unwrap_err();
    assert!(
        reason.starts_with(IN_USE) && reason.contains(&held),
        "{reason}"
    );
    let started = Instant::now();
    let reason = close_within(
        &bench.disk,
        Duration::from_millis(300),
        Duration::from_millis(20),
        most,
    )
    .unwrap_err();
    assert!(reason.contains(&held), "{reason}");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(300) && waited < Duration::from_secs(5),
        "waited {waited:?}"
    );
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(claim);
    });
    close_within(
        &bench.disk,
        Duration::from_secs(10),
        Duration::from_millis(20),
        most,
    )
    .unwrap();
    letting_go.join().unwrap();
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    assert!(
        hatchling_sys::claim_dir(&bench.root).is_some(),
        "let go after"
    );
    assert!(CLOSE_WAIT >= Duration::from_secs(5) && CLOSE_PAUSE <= Duration::from_millis(250));
}

/// Once the claim is free, a mapping the ending service still has in use
/// is waited for too (#930); a failure waiting can't change is said at
/// once.
#[test]
fn the_stop_steps_close_waits_for_a_mapping_in_use_and_no_more() {
    let bench = Bench::new("close-waits-mapped");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.list_own_mapping();
    bench.switch("keep-mapped", true);
    let kept = bench.root.join("keep-mapped");
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(kept).unwrap();
    });
    let most = Duration::from_secs(20);
    close_within(
        &bench.disk,
        Duration::from_secs(10),
        Duration::from_millis(20),
        most,
    )
    .unwrap();
    letting_go.join().unwrap();
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    bench.list_own_mapping();
    bench.switch("fail-close", true);
    let started = Instant::now();
    let reason = close_within(
        &bench.disk,
        Duration::from_secs(10),
        Duration::from_millis(20),
        most,
    )
    .unwrap_err();
    assert!(reason.contains("the stand-in fails close"), "{reason}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "a close that can't pass was waited for: {:?}",
        started.elapsed()
    );
    bench.switch("fail-close", false);
    for passes in [
        format!("{IN_USE} (held by process 1); stop Hatchling and retry maintenance"),
        String::from(BUSY),
        String::from("hatchling-room-x is still mapped after it was closed"),
        String::from("cryptsetup close: Device hatchling-room-x is still in use."),
    ] {
        assert!(worth_waiting(&passes), "{passes}");
    }
    for stays in [
        "the stand-in fails close",
        "the room directory can't be trusted: it isn't root's",
        "the room disk can't be unmounted: invalid argument",
    ] {
        assert!(!worth_waiting(stays), "{stays}");
    }
}

#[test]
fn a_room_operation_claim_refuses_an_untrusted_parent() {
    let mut bench = Bench::new("operation-parent");
    mode(&bench.root, 0o777);
    assert!(bench.disk.claim_operation().is_err());
    mode(&bench.root, 0o755);
    let real = bench.root.join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, bench.root.join("link")).unwrap();
    bench.disk.dir = bench.root.join("link/room");
    assert!(bench.disk.claim_operation().is_err());
    bench.disk.dir = bench.root.join("missing/room");
    assert!(bench.disk.claim_operation().unwrap().is_none());
    assert!(!bench.root.join("missing").exists());
    assert!(bench.run(RoomDiskOp::Create).is_err());
    assert!(!bench.root.join("missing").exists());
    std::fs::write(bench.root.join("file"), b"not a directory").unwrap();
    bench.disk.dir = bench.root.join("file/room");
    assert!(bench.disk.claim_operation().is_err());
    // Stat itself must fail with ENOTDIR, independently of the later
    // trusted-chain refusal of an existing regular-file parent.
    bench.disk.dir = bench.root.join("file/child/room");
    assert!(bench.disk.claim_operation().is_err());
}

#[test]
fn a_room_operation_claim_ends_with_its_process() {
    const PARENT: &str = "HATCHLING_TEST_ROOM_CLAIM_PARENT";
    if let Some(parent) = std::env::var_os(PARENT) {
        let parent = PathBuf::from(parent);
        let mut disk = RoomDisk::at(parent.join("room"), MIN_SIZE).unwrap();
        disk.top = parent.clone();
        disk.trusted = vec![hatchling_sys::euid()];
        let _claim = disk.claim_operation().unwrap().unwrap();
        std::fs::write(parent.join("claimed"), b"ready").unwrap();
        std::thread::sleep(Duration::from_secs(10));
        return;
    }
    let bench = Bench::new("claim-process");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "room_disk::tests::a_room_operation_claim_ends_with_its_process",
        ])
        .env(PARENT, &bench.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !bench.root.join("claimed").exists()
        && child.try_wait().unwrap().is_none()
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let held =
        bench.root.join("claimed").exists() && hatchling_sys::claim_dir(&bench.root).is_none();
    let _ = child.kill();
    let status = child.wait().unwrap();
    assert!(held, "the other process did not hold the Room claim");
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(9)
    );
    assert!(
        bench.disk.claim_operation().unwrap().is_some(),
        "the dead process left a stale Room claim"
    );
}

#[test]
fn rotation_confirms_closure_before_changing_key_slots() {
    let bench = Bench::new("rotate-closed");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, old_key, new_key) = two_vault_keys(&bench);
    bench.slots(&[old_key.expose().as_slice()]);
    for failure in ["fail-close", "keep-mapped"] {
        bench.list_own_mapping();
        bench.switch(failure, true);
        bench.forget_runs();
        assert!(rotate(&bench.disk, &old, &new).is_err());
        assert_eq!(bench.slotted(), [hex(old_key.expose())]);
        assert_eq!(commands(&bench), ["close"]);
        assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Mapped);
        bench.switch(failure, false);
    }
    assert_eq!(rotate(&bench.disk, &old, &new).unwrap(), Rotated::Done);
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    assert_eq!(bench.slotted(), [hex(new_key.expose())]);
}

/// One program's run, as the stand-in recorded it.
#[derive(Debug)]
pub(crate) struct Ran {
    /// Its argument list, its own name first.
    pub argv: Vec<String>,
    /// Its environment, as it started.
    pub environ: Vec<String>,
    /// What it read on stdin.
    pub stdin: Vec<u8>,
    /// The second key it was given, on a pipe of its own: `luksAddKey`'s.
    pub new_key: Vec<u8>,
}

/// A room disk of stand-ins, in a scratch directory of its own, checked
/// from there down, owned by this process's user.
pub(crate) struct Bench {
    pub root: PathBuf,
    pub disk: RoomDisk,
    pub keeper: Arc<Mutex<UnixStream>>,
    /// Each ask the keeper stand-in took: the image, and what for.
    pub asked: Arc<Mutex<Vec<RoomKeyAsk>>>,
    pub key: Vec<u8>,
}

impl Bench {
    pub(crate) fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hatchling-room-disk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["", "tools", "sys", "log"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            mode(&root.join(dir), 0o755);
        }
        let (ours, keepers) = UnixStream::pair().unwrap();
        let key = test_key();
        let asked = Arc::new(Mutex::new(Vec::new()));
        std::thread::spawn({
            let key = key.clone();
            let asked = Arc::clone(&asked);
            move || keeper_stand_in(&keepers, &key, &asked)
        });
        let bench = Self {
            disk: RoomDisk {
                dir: root.join("room"),
                size: MIN_SIZE,
                cryptsetup: root.join("tools/cryptsetup"),
                mke2fs: root.join("tools/mke2fs"),
                resize2fs: root.join("tools/resize2fs"),
                trusted: vec![hatchling_sys::euid()],
                top: root.clone(),
                sys_block: root.join("sys"),
                timeout: Duration::from_secs(20),
            },
            root,
            keeper: Arc::new(Mutex::new(ours)),
            asked,
            key,
        };
        bench.write_tools();
        bench
    }

    /// The two stand-ins: each records its argument list, its environment
    /// and its stdin. cryptsetup also does what the real one would to the
    /// test's world: a format writes a LUKS2 header with the UUID it was
    /// given, an open lists a mapping, a close takes it away. A file
    /// `fail-<command>` fails that command; `hang` makes every one wait.
    fn write_tools(&self) {
        let root = self.root.display();
        let record = format!(
            "#!/bin/sh\n\
             [ -n \"$HATCHLING_TEST_SETTLE\" ] && exit 0\n\
             n=$(ls {root}/log | wc -l)\n\
             d={root}/log/$n\n\
             mkdir \"$d\"\n\
             printf '%s\\n' \"$0\" \"$@\" > \"$d/argv\"\n\
             cat /proc/$$/environ > \"$d/environ\"\n\
             cat > \"$d/stdin\"\n\
             [ -e {root}/hang ] && sleep 30\n\
             [ -e \"{root}/fail-$1\" ] && {{ echo \"the stand-in fails $1\" >&2; exit 3; }}\n\
             hex() {{ od -An -tx1 -v \"$1\" | tr -d ' \\n'; }}\n\
             slotted() {{ [ -e \"{root}/slots/$(hex \"$1\")\" ]; }}\n\
             case \" $* \" in *\" --test-passphrase \"*)\n\
               [ -d {root}/slots ] && {{ slotted \"$d/stdin\" && exit 0; exit 2; }}\n\
               [ -e {root}/no-key ] && exit 2; exit 0 ;; esac\n\
             [ \"$1\" = --version ] && [ -e {root}/quiet-version ] && exit 0\n\
             [ \"$1\" = --version ] && [ -e {root}/odd-version ] && {{ echo 'cryptsetup 2.8.4'; exit 1; }}\n\
             [ \"$1\" = --version ] && {{ echo 'cryptsetup 2.8.4 flags: STAND-IN'; exit 0; }}\n"
        );
        let cryptsetup = format!(
            "{record}\
             for last in \"$@\"; do :; done\n\
             case \"$1\" in\n\
             luksFormat)\n\
               uuid=$(printf '%s\\n' \"$@\" | grep -A1 -x -- --uuid | tail -n 1)\n\
               printf '%s' \"$uuid\" | tr -d - > {root}/uuid-hex\n\
               {{ printf 'LUKS\\272\\276\\000\\002'; head -c 160 /dev/zero; printf '%s' \"$uuid\"; }} | dd of=\"$last\" conv=notrunc status=none ;;\n\
             open)\n\
               mkdir -p {root}/sys/dm-7/dm\n\
               printf '%s\\n' \"$last\" > {root}/sys/dm-7/dm/name\n\
               printf 'CRYPT-LUKS2-%s-%s\\n' \"$(cat {root}/uuid-hex)\" \"$last\" > {root}/sys/dm-7/dm/uuid ;;\n\
             close)\n\
               [ -e {root}/keep-mapped ] || rm -rf {root}/sys/dm-7 ;;\n\
             luksAddKey)\n\
               slotted \"$d/stdin\" || exit 2\n\
               cat \"$last\" > \"$d/new-key\"\n\
               [ -e {root}/add-ignored ] || touch \"{root}/slots/$(hex \"$d/new-key\")\" ;;\n\
             luksRemoveKey)\n\
               slotted \"$d/stdin\" || exit 2\n\
               rm \"{root}/slots/$(hex \"$d/stdin\")\" ;;\n\
             esac\n\
             exit 0\n"
        );
        for (name, script) in [
            ("cryptsetup", cryptsetup),
            ("mke2fs", format!("{record}exit 0\n")),
            ("resize2fs", format!("{record}exit 0\n")),
        ] {
            let path = self.root.join("tools").join(name);
            std::fs::write(&path, script).unwrap();
            mode(&path, 0o755);
            settle(&path);
        }
    }

    /// Does `op`.
    pub(crate) fn run(&self, op: RoomDiskOp) -> Result<Option<RoomDiskStatus>, String> {
        run(&self.disk, &self.keeper, op)
    }

    /// Each program run so far, in order.
    pub(crate) fn ran(&self) -> Vec<Ran> {
        let count = std::fs::read_dir(self.root.join("log")).unwrap().count();
        (0..count)
            .map(|at| {
                let dir = self.root.join("log").join(at.to_string());
                let lines = |name: &str, split: char| -> Vec<String> {
                    std::fs::read_to_string(dir.join(name))
                        .unwrap()
                        .split(split)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned)
                        .collect()
                };
                Ran {
                    argv: lines("argv", '\n'),
                    environ: lines("environ", '\0'),
                    stdin: std::fs::read(dir.join("stdin")).unwrap(),
                    new_key: std::fs::read(dir.join("new-key")).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Forgets the programs run so far.
    pub(crate) fn forget_runs(&self) {
        std::fs::remove_dir_all(self.root.join("log")).unwrap();
        std::fs::create_dir(self.root.join("log")).unwrap();
    }

    /// Turns the cryptsetup stand-in's key slots on, holding `keys`: from
    /// now a key opens the image only from a slot, and `luksAddKey` and
    /// `luksRemoveKey` change them, each authorized by a key in one.
    pub(crate) fn slots(&self, keys: &[&[u8]]) {
        let dir = self.root.join("slots");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        for key in keys {
            std::fs::write(dir.join(hex(key)), b"").unwrap();
        }
    }

    /// The keys in the stand-in's slots, in hex, sorted.
    pub(crate) fn slotted(&self) -> Vec<String> {
        let mut keys: Vec<String> = std::fs::read_dir(self.root.join("slots"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        keys.sort();
        keys
    }

    /// Sets a stand-in's switch: `fail-<command>`, `hang` or `keep-mapped`.
    pub(crate) fn switch(&self, name: &str, on: bool) {
        let path = self.root.join(name);
        if on {
            std::fs::write(path, b"").unwrap();
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Lists a mapping named `name` with the device-mapper UUID `uuid`, as
    /// the kernel would.
    pub(crate) fn list_mapping(&self, name: &str, uuid: &str) {
        let dm = self.root.join("sys/dm-3/dm");
        std::fs::create_dir_all(&dm).unwrap();
        std::fs::write(dm.join("name"), format!("{name}\n")).unwrap();
        std::fs::write(dm.join("uuid"), format!("{uuid}\n")).unwrap();
    }

    /// Lists this image's own mapping, as an open of it would: the one the
    /// cryptsetup stand-in's close takes away. Its name.
    pub(crate) fn list_own_mapping(&self) -> String {
        let image = self.image_id();
        let name = mapping_name(&image);
        let dm = self.root.join("sys/dm-7/dm");
        std::fs::create_dir_all(&dm).unwrap();
        std::fs::write(dm.join("name"), format!("{name}\n")).unwrap();
        std::fs::write(dm.join("uuid"), format!("{}\n", dm_uuid(&image, &name))).unwrap();
        name
    }

    /// The image's UUID, as made.
    pub(crate) fn image_id(&self) -> RoomImageId {
        self.disk.image_id().unwrap()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The keeper, standing in: each ask is taken whole, and its pipe given
/// `key`.
fn keeper_stand_in(channel: &UnixStream, key: &[u8], asked: &Mutex<Vec<RoomKeyAsk>>) {
    while let Ok(Some(frame)) = read_frame_or_eof(channel) {
        let Ok(ask) = serde_json::from_slice::<RoomKeyAsk>(&frame) else {
            return;
        };
        let Ok(pipe) = hatchling_sys::net::recv_fd(channel.as_fd()) else {
            return;
        };
        asked.lock().unwrap().push(ask);
        let _ = hatchling_sys::write_whole_to_pipe(pipe, key);
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The settings: a plain absolute directory, and a size in bytes or whole
/// M or G, from 64M to 1024G. Unset or empty, the defaults.
#[test]
fn the_settings_are_a_plain_directory_and_a_size_in_bounds() {
    let parsed = |dir: Option<&str>, size: Option<&str>| {
        RoomDisk::parse(|key| match key {
            "HATCHLING_ROOM_DISK_DIR" => dir.map(str::to_owned),
            "HATCHLING_ROOM_DISK_SIZE" => size.map(str::to_owned),
            _ => None,
        })
    };
    let default = parsed(None, None).unwrap();
    assert_eq!(default.dir(), Path::new(DEFAULT_DIR));
    assert_eq!(default.size, DEFAULT_SIZE);
    assert_eq!(default, parsed(Some(" "), Some("")).unwrap());
    assert_eq!(default.trusted, [0], "the room disk isn't root's");
    assert_eq!(default.cryptsetup, Path::new("/usr/sbin/cryptsetup"));
    assert_eq!(default.mke2fs, Path::new("/usr/sbin/mke2fs"));
    assert_eq!(default.top, Path::new("/"));
    assert_eq!(
        default.image(),
        Path::new("/var/lib/hatchling/room/disk.img")
    );
    assert_eq!(
        default.mount_point(),
        Path::new("/var/lib/hatchling/room/mnt")
    );
    for (given, size) in [
        ("64M", MIN_SIZE),
        ("1024G", MAX_SIZE),
        ("10G", DEFAULT_SIZE),
        ("10737418240", DEFAULT_SIZE),
    ] {
        assert_eq!(parsed(None, Some(given)).unwrap().size, size, "{given}");
    }
    for refused in [
        "63M",
        "1025G",
        "10K",
        "1.5G",
        "-1",
        "G",
        "ten",
        "99999999999999999999G",
    ] {
        assert!(
            parsed(None, Some(refused)).is_err(),
            "{refused} was taken as a size"
        );
    }
    for refused in ["relative/room", "/var/lib/../room"] {
        assert!(
            parsed(Some(refused), None).is_err(),
            "{refused} was taken as the room directory"
        );
    }
    assert_eq!(parse_size(" 64M ").unwrap(), MIN_SIZE);
}

/// A LUKS2 header names its image by the UUID field, after its magic and
/// version; anything else isn't one of ours.
#[test]
fn an_image_is_named_by_its_headers_uuid() {
    let uuid = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
    let mut head = vec![0u8; 512];
    head.splice(..8, *b"LUKS\xba\xbe\x00\x02");
    head.splice(168..168 + 36, uuid.bytes());
    assert_eq!(header_id(&head).unwrap().as_str(), uuid);
    let mut luks1 = head.clone();
    luks1.splice(6..8, [0, 1]);
    assert!(header_id(&luks1).is_err(), "a LUKS1 header taken");
    assert!(
        header_id(head.get(..100).unwrap()).is_err(),
        "a header cut short taken"
    );
    let mut foreign = head.clone();
    foreign.splice(168..172, *b"ABCD");
    assert!(header_id(&foreign).is_err(), "a UUID not ours taken");
    assert!(header_id(&[0u8; 512]).is_err(), "no header taken");
}

/// A fresh image's UUID is a version 4 one, new each time, and its mapping
/// is named from it; the mapping's device-mapper UUID is cryptsetup's form.
#[test]
fn a_new_image_has_a_uuid_and_a_mapping_name_of_its_own() {
    let one = new_image_id().unwrap();
    let other = new_image_id().unwrap();
    assert_ne!(one, other, "two images had one UUID");
    let text = one.as_str();
    assert_eq!(text.chars().nth(14), Some('4'), "not version 4");
    assert!(
        text.chars()
            .nth(19)
            .is_some_and(|variant| "89ab".contains(variant)),
        "not the RFC 4122 variant"
    );
    let image: RoomImageId = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0".parse().unwrap();
    assert_eq!(mapping_name(&image), "hatchling-room-0f1e2d3c4b5a");
    assert_eq!(
        dm_uuid(&image, "hatchling-room-0f1e2d3c4b5a"),
        "CRYPT-LUKS2-0f1e2d3c4b5a49688776a5b4c3d2e1f0-hatchling-room-0f1e2d3c4b5a"
    );
}

/// The programs' argument lists are the decided ones, and nothing else: no
/// discards, PBKDF2 at its floor, the head at 16 MiB.
#[test]
fn the_programs_are_run_with_the_decided_arguments() {
    let image: RoomImageId = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0".parse().unwrap();
    let strings = |list: Vec<OsString>| -> Vec<String> {
        list.into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    };
    assert_eq!(
        strings(format_args(&image, Path::new("/r/disk.img.new"))),
        args(&[
            "luksFormat",
            "--batch-mode",
            "--type",
            "luks2",
            "--cipher",
            "aes-xts-plain64",
            "--key-size",
            "512",
            "--hash",
            "sha256",
            "--pbkdf",
            "pbkdf2",
            "--pbkdf-force-iterations",
            "1000",
            "--offset",
            "32768",
            "--uuid",
            "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0",
            "--label",
            "hatchling-room",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            "/r/disk.img.new",
        ])
    );
    assert_eq!(
        strings(open_args(Path::new("/r/disk.img"), "m")),
        args(&[
            "open",
            "--type",
            "luks2",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            "/r/disk.img",
            "m"
        ])
    );
    assert_eq!(
        strings(mkfs_args("m")),
        args(&[
            "-t",
            "ext4",
            "-q",
            "-m",
            "0",
            "-E",
            "nodiscard,root_owner=0:0",
            "-L",
            "hatchling-room",
            "/dev/mapper/m"
        ])
    );
    assert_eq!(
        HEADER_BYTES,
        32768 * 512,
        "the wipe isn't the header's size"
    );
}

/// Making a room disk runs exactly its four programs, in order, each with
/// only `PATH` and `LC_ALL`, and the key only on the stdin of the two that
/// take it, never in an argument or the environment. Each ask names the new
/// image, and what for. The image is put in place, private, at its size,
/// with its record; nothing of it is left as new.
#[test]
fn making_a_room_disk_runs_its_programs_with_the_key_on_stdin_alone() {
    let bench = Bench::new("create");
    assert_eq!(bench.run(RoomDiskOp::Create).unwrap(), None);
    let ran = bench.ran();
    let image = bench.image_id();
    let name = mapping_name(&image);
    let new = bench.disk.dir.join("disk.img.new");
    let cryptsetup = bench.disk.cryptsetup.display().to_string();
    let mke2fs = bench.disk.mke2fs.display().to_string();
    let argv: Vec<Vec<String>> = ran.iter().map(|ran| ran.argv.clone()).collect();
    let with = |program: &str, list: Vec<OsString>| -> Vec<String> {
        std::iter::once(program.to_owned())
            .chain(list.into_iter().map(|arg| arg.into_string().unwrap()))
            .collect()
    };
    assert_eq!(
        argv,
        [
            with(&cryptsetup, format_args(&image, &new)),
            with(&cryptsetup, open_args(&new, &name)),
            with(&mke2fs, mkfs_args(&name)),
            with(
                &cryptsetup,
                vec![OsString::from("close"), OsString::from(&name)]
            ),
        ],
        "not the programs a create runs"
    );
    for one in &ran {
        let mut environ = one.environ.clone();
        environ.sort();
        assert_eq!(
            environ,
            ["LC_ALL=C", "PATH=/usr/sbin:/usr/bin"],
            "a program's environment wasn't cleared"
        );
        assert!(
            !one.argv
                .iter()
                .any(|arg| arg.contains("discard") && arg != "nodiscard,root_owner=0:0"),
            "a program was asked to discard"
        );
    }
    let stdin: Vec<bool> = ran.iter().map(|ran| ran.stdin == bench.key).collect();
    assert_eq!(
        stdin,
        [true, true, false, false],
        "the key wasn't on the stdin of the format and the open alone"
    );
    assert!(
        ran.get(2..).unwrap().iter().all(|ran| ran.stdin.is_empty()),
        "a program without the key was given something on stdin"
    );
    let hex = bench.key.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    let anywhere = ran.iter().any(|ran| {
        ran.argv.iter().chain(&ran.environ).any(|text| {
            text.contains(&hex)
                || text
                    .as_bytes()
                    .windows(64)
                    .any(|window| window == bench.key)
        })
    });
    assert!(!anywhere, "the key was in an argument or the environment");
    let asked: Vec<(String, RoomKeyFor)> = bench
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|ask| (ask.image.clone(), ask.room_key))
        .collect();
    assert_eq!(
        asked,
        [
            (image.to_string(), RoomKeyFor::Create),
            (image.to_string(), RoomKeyFor::Open)
        ]
    );
    let meta = std::fs::symlink_metadata(bench.disk.image()).unwrap();
    assert_eq!(meta.len(), MIN_SIZE);
    assert_eq!(meta.mode() & 0o777, 0o600, "the image isn't private");
    assert_eq!(meta.nlink(), 1);
    assert!(!new.exists(), "the new image was left");
    bench.disk.check_record(&image).unwrap();
    assert_eq!(
        std::fs::metadata(bench.disk.dir.join("disk.json"))
            .unwrap()
            .mode()
            & 0o777,
        0o600,
        "the record isn't private"
    );
    assert_eq!(
        std::fs::metadata(&bench.disk.dir).unwrap().mode() & 0o777,
        0o700,
        "the room directory isn't private"
    );
}

/// A room disk is never made over one, and what a create cut short left is
/// wiped before another is made. A create that fails part way leaves no
/// image, new or old.
#[test]
fn a_room_disk_is_made_only_where_there_is_none() {
    let bench = Bench::new("create-twice");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.forget_runs();
    let said = bench.run(RoomDiskOp::Create).unwrap_err();
    assert!(
        said.contains("is there already"),
        "made over a room disk: {said}"
    );
    assert!(bench.ran().is_empty(), "a program ran for a refused create");

    let bench = Bench::new("create-leftover");
    bench.disk.ensure_dir().unwrap();
    let new = bench.disk.dir.join("disk.img.new");
    std::fs::write(&new, vec![7u8; 4096]).unwrap();
    mode(&new, 0o600);
    bench.run(RoomDiskOp::Create).unwrap();
    assert!(bench.disk.image().exists() && !new.exists());

    let bench = Bench::new("create-fails");
    bench.switch("fail-open", true);
    let said = bench.run(RoomDiskOp::Create).unwrap_err();
    assert!(said.contains("the stand-in fails open"), "{said}");
    assert!(
        !bench.disk.image().exists() && !new.exists(),
        "a create that failed left an image"
    );
}

/// Opening never formats, and opens without discards: here, where nothing
/// can be mounted, the open is followed by a close, and that's all.
#[test]
fn an_open_never_formats() {
    let bench = Bench::new("open");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.forget_runs();
    let said = bench.disk.open(&bench.keeper).unwrap_err();
    assert!(said.contains("can't be mounted"), "{said}");
    let image = bench.image_id();
    let name = mapping_name(&image);
    let commands: Vec<Vec<String>> = bench
        .ran()
        .into_iter()
        .map(|ran| ran.argv.into_iter().skip(1).collect())
        .collect();
    let strings = |list: Vec<OsString>| -> Vec<String> {
        list.into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    };
    assert_eq!(
        commands,
        [
            strings(open_args(&bench.disk.image(), &name)),
            args(&["close", &name])
        ],
        "an open ran something more than its open, and the close after"
    );
    assert_eq!(
        bench.ran().first().map(|ran| ran.stdin == bench.key),
        Some(true),
        "the open wasn't given the key"
    );
}

/// Each check stops the op before any program runs: an untrusted room
/// directory or one above it, a program that isn't root's alone, an image
/// that's a link, shared, or has another name, a record for another image,
/// a mapping of the same name that's another's, and a mount point in use.
#[test]
fn each_check_stops_the_op_before_a_program_runs() {
    let refused = |bench: &Bench, op: RoomDiskOp, why: &str| {
        bench.forget_runs();
        let said = bench.run(op).unwrap_err();
        assert!(said.contains(why), "refused for something else: {said}");
        assert!(
            bench.ran().is_empty(),
            "a program ran past a failed check: {why}"
        );
    };
    let made = |name: &str| {
        let bench = Bench::new(name);
        bench.run(RoomDiskOp::Create).unwrap();
        bench
    };

    let bench = made("check-dir");
    mode(&bench.disk.dir, 0o770);
    refused(&bench, RoomDiskOp::Open, "can't be trusted");
    mode(&bench.disk.dir, 0o711);
    refused(&bench, RoomDiskOp::Open, "isn't private");
    mode(&bench.disk.dir, 0o700);
    mode(&bench.root, 0o775);
    refused(&bench, RoomDiskOp::Open, "can't be trusted");
    refused(&bench, RoomDiskOp::Close, "can't be trusted");
    refused(&bench, RoomDiskOp::Status, "can't be trusted");
    mode(&bench.root, 0o755);

    let bench = made("check-programs");
    mode(&bench.disk.cryptsetup, 0o775);
    refused(&bench, RoomDiskOp::Open, "others can write to it");
    mode(&bench.disk.cryptsetup, 0o755);
    mode(&bench.root.join("tools"), 0o777);
    refused(&bench, RoomDiskOp::Open, "can't be run");
    mode(&bench.root.join("tools"), 0o755);
    let real = bench.root.join("tools/cryptsetup.real");
    std::fs::rename(&bench.disk.cryptsetup, &real).unwrap();
    std::os::unix::fs::symlink(&real, &bench.disk.cryptsetup).unwrap();
    refused(&bench, RoomDiskOp::Open, "isn't a regular file itself");
    std::fs::remove_file(&bench.disk.cryptsetup).unwrap();
    std::fs::rename(&real, &bench.disk.cryptsetup).unwrap();

    let bench = made("check-image");
    let image = bench.disk.image();
    mode(&image, 0o644);
    refused(&bench, RoomDiskOp::Open, "others may read or write it");
    mode(&image, 0o600);
    let other = bench.disk.dir.join("other");
    std::fs::hard_link(&image, &other).unwrap();
    refused(&bench, RoomDiskOp::Open, "has another name");
    std::fs::remove_file(&other).unwrap();
    let elsewhere = bench.disk.dir.join("elsewhere.img");
    std::fs::rename(&image, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &image).unwrap();
    refused(&bench, RoomDiskOp::Open, "isn't a regular file itself");
    refused(&bench, RoomDiskOp::Create, "isn't a regular file itself");
    refused(&bench, RoomDiskOp::Wipe, "isn't a regular file itself");
    std::fs::remove_file(&image).unwrap();
    std::fs::rename(&elsewhere, &image).unwrap();

    let bench = made("check-record");
    let record = bench.disk.dir.join("disk.json");
    let text = std::fs::read_to_string(&record).unwrap();
    let image = bench.image_id();
    let swapped = text.replace(image.as_str(), "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0");
    std::fs::write(&record, swapped).unwrap();
    refused(&bench, RoomDiskOp::Open, "isn't the one its record says");

    let bench = made("check-mapping");
    let name = mapping_name(&bench.image_id());
    bench.list_mapping(&name, &format!("CRYPT-LUKS2-{}-{name}", "0".repeat(32)));
    refused(&bench, RoomDiskOp::Open, "isn't this room disk's");
    refused(&bench, RoomDiskOp::Close, "isn't this room disk's");

    let bench = made("check-mount");
    let mount = bench.disk.mount_point();
    std::fs::create_dir(&mount).unwrap();
    mode(&mount, 0o700);
    std::fs::write(mount.join("left"), b"").unwrap();
    refused(&bench, RoomDiskOp::Open, "isn't empty");
    std::fs::remove_file(mount.join("left")).unwrap();
    mode(&mount, 0o755);
    refused(&bench, RoomDiskOp::Open, "isn't a private directory");
}

/// A program past its deadline is killed, and the op fails saying so,
/// within the deadline and not after the program's own time.
#[test]
fn a_program_past_its_deadline_is_killed() {
    let mut bench = Bench::new("deadline");
    bench.disk.timeout = Duration::from_secs(1);
    bench.switch("hang", true);
    let started = Instant::now();
    let done = bench.run(RoomDiskOp::Create);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the deadline didn't hold"
    );
    let said = done.unwrap_err();
    assert!(said.contains("didn't finish"), "{said}");
}

/// A close closes this image's mapping, and confirms it's gone; a mapping
/// still listed after its close fails it. Nothing open, nothing to close.
#[test]
fn a_close_closes_the_mapping_and_confirms_it_gone() {
    let bench = Bench::new("close");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.forget_runs();
    bench.disk.close().unwrap();
    assert!(
        bench.ran().is_empty(),
        "a close ran a program with nothing open"
    );
    let image = bench.image_id();
    let name = mapping_name(&image);
    bench.list_mapping(&name, &dm_uuid(&image, &name));
    bench.switch("keep-mapped", true);
    let said = bench.run(RoomDiskOp::Close).unwrap_err();
    assert!(said.contains("still mapped"), "{said}");
    bench.switch("keep-mapped", false);
    std::fs::remove_dir_all(bench.root.join("sys/dm-3")).unwrap();
    assert_eq!(bench.list_own_mapping(), name);
    bench.forget_runs();
    bench.run(RoomDiskOp::Close).unwrap();
    let commands: Vec<Vec<String>> = bench
        .ran()
        .into_iter()
        .map(|ran| ran.argv.into_iter().skip(1).collect())
        .collect();
    assert_eq!(commands, [args(&["close", &name])]);
    assert!(bench.disk.mapping_uuid(&name).unwrap().is_none());
}

/// A closed room disk grows (WO-040): its image to the size asked, all of
/// it reserved, its head and everything on it as it was, the grow marked
/// for the next open, and the record left at the size it was until then.
#[test]
fn a_closed_disk_grows_its_image_reserved_and_marked() {
    use std::os::unix::fs::MetadataExt as _;
    let bench = Bench::new("grows");
    bench.run(RoomDiskOp::Create).unwrap();
    let before = std::fs::read(bench.disk.image()).unwrap();
    bench.disk.grow(2 * MIN_SIZE).unwrap();
    let meta = std::fs::metadata(bench.disk.image()).unwrap();
    assert_eq!(meta.len(), 2 * MIN_SIZE, "not grown to the size asked");
    assert!(
        meta.blocks().saturating_mul(512) >= 2 * MIN_SIZE,
        "its space isn't reserved"
    );
    let after = std::fs::read(bench.disk.image()).unwrap();
    let (head, rest) = after.split_at(before.len());
    assert_eq!(head, before.as_slice(), "what it held was changed");
    assert!(rest.iter().all(|byte| *byte == 0));
    let grow: Grow =
        serde_json::from_slice(&std::fs::read(bench.disk.grow_marker()).unwrap()).unwrap();
    assert_eq!((grow.format, grow.size), (1, 2 * MIN_SIZE));
    assert_eq!(grow.image, bench.image_id().as_str());
    let record: Record =
        serde_json::from_slice(&std::fs::read(bench.disk.record()).unwrap()).unwrap();
    assert_eq!(
        record.size, MIN_SIZE,
        "recorded grown before its file system was"
    );
}

/// A grow is refused before anything changes: an open disk (close it
/// first), one no larger, one past a room disk's most, one past what the
/// disk below has free, and none at all.
#[test]
fn a_grow_is_refused_before_anything_changes() {
    let bench = Bench::new("grow-refused");
    assert!(
        bench
            .disk
            .grow(2 * MIN_SIZE)
            .unwrap_err()
            .contains("there's no room disk to grow")
    );
    bench.run(RoomDiskOp::Create).unwrap();
    let image = std::fs::read(bench.disk.image()).unwrap();
    let refused = |size: u64| bench.disk.grow(size).unwrap_err();
    assert!(
        refused(MIN_SIZE).contains("64 MiB already, and it only grows"),
        "{}",
        refused(MIN_SIZE)
    );
    assert!(refused(MIN_SIZE / 2).contains("it only grows"));
    assert!(refused(MAX_SIZE + 1).contains("a room disk is at most 1024 GiB"));
    let full = refused(MAX_SIZE);
    assert!(
        full.contains("growing the room disk to 1024 GiB needs ")
            && full.contains(" free here (")
            && full.contains(", and "),
        "{full}"
    );
    bench.list_own_mapping();
    assert!(refused(2 * MIN_SIZE).contains("the room disk is open: stop Hatchling first"));
    assert_eq!(
        std::fs::read(bench.disk.image()).unwrap(),
        image,
        "a refusal changed the image"
    );
    assert!(
        std::fs::symlink_metadata(bench.disk.grow_marker()).is_err(),
        "a refusal marked a grow"
    );
}

/// At the next open, a marked grow is finished: an image short of its size
/// is reserved to it first. A mark that's another image's, or doesn't
/// read, is undone; with no mark, nothing grows.
#[test]
fn a_marked_grow_is_finished_or_undone_at_the_next_open() {
    let bench = Bench::new("grow-marked");
    bench.run(RoomDiskOp::Create).unwrap();
    let image = bench.image_id();
    assert_eq!(
        bench.disk.grow_image_marked(&image),
        None,
        "no mark, and it grew"
    );
    let mark = |size: u64, of: &str| {
        let text = serde_json::to_vec(&Grow {
            format: 1,
            image: of.to_owned(),
            size,
        })
        .unwrap();
        hatchling_sys::replace_file(&bench.disk.grow_marker(), &text, None).unwrap();
    };
    // Cut short before its image grew: grown now.
    mark(3 * MIN_SIZE, image.as_str());
    assert_eq!(bench.disk.grow_image_marked(&image), Some(3 * MIN_SIZE));
    assert_eq!(
        std::fs::metadata(bench.disk.image()).unwrap().len(),
        3 * MIN_SIZE
    );
    assert!(
        bench.disk.grow_marker().exists(),
        "the mark goes once the file system grows"
    );
    // Another image's mark, or one that doesn't read: undone.
    mark(4 * MIN_SIZE, "00000000-0000-4000-8000-000000000000");
    assert_eq!(bench.disk.grow_image_marked(&image), None);
    assert!(!bench.disk.grow_marker().exists());
    std::fs::write(bench.disk.grow_marker(), b"{not a mark").unwrap();
    assert_eq!(bench.disk.grow_image_marked(&image), None);
    assert!(!bench.disk.grow_marker().exists());
    assert_eq!(
        std::fs::metadata(bench.disk.image()).unwrap().len(),
        3 * MIN_SIZE,
        "undoing changed it"
    );
    // More than can be reserved now: undone, at the size it is.
    mark(MAX_SIZE, image.as_str());
    assert_eq!(bench.disk.grow_image_marked(&image), None);
    assert!(!bench.disk.grow_marker().exists());
    assert_eq!(
        std::fs::metadata(bench.disk.image()).unwrap().len(),
        3 * MIN_SIZE
    );
}

/// A grow under way is read as doctor reads it, changing nothing: its own
/// image's mark alone. A grown disk's status says its new size.
#[test]
fn a_grow_under_way_is_read_without_changing_anything() {
    let bench = Bench::new("grow-read");
    let (absent, growing) = looked_at(&bench.disk).unwrap();
    assert_eq!(
        (absent.state, absent.cap, growing),
        (RoomDiskState::Absent, MIN_SIZE, None)
    );
    bench.run(RoomDiskOp::Create).unwrap();
    assert_eq!(
        bench.disk.growing_to(),
        None,
        "no mark, and a grow was read"
    );
    bench.disk.grow(2 * MIN_SIZE).unwrap();
    let (grown, growing) = looked_at(&bench.disk).unwrap();
    assert_eq!(
        (grown.state, grown.cap, grown.image_bytes, growing),
        (
            RoomDiskState::Closed,
            2 * MIN_SIZE,
            Some(2 * MIN_SIZE),
            Some(2 * MIN_SIZE)
        )
    );
    assert!(
        bench.disk.grow_marker().exists(),
        "reading the mark took it away"
    );
    let other = serde_json::to_vec(&Grow {
        format: 1,
        image: String::from("00000000-0000-4000-8000-000000000000"),
        size: 3 * MIN_SIZE,
    })
    .unwrap();
    hatchling_sys::replace_file(&bench.disk.grow_marker(), &other, None).unwrap();
    assert_eq!(
        bench.disk.growing_to(),
        None,
        "another image's mark was read as this one's"
    );
    std::fs::write(bench.disk.grow_marker(), b"{not a mark").unwrap();
    assert_eq!(bench.disk.growing_to(), None);
    assert!(
        bench.disk.grow_marker().exists(),
        "reading a mark changed it"
    );
}

/// Finishing a grow runs resize2fs on the open disk alone, then records the
/// new size and takes the mark away; one that fails leaves the mark and the
/// record for the next open.
#[test]
fn finishing_a_grow_grows_the_file_system_then_records_it() {
    let bench = Bench::new("grow-finish");
    bench.run(RoomDiskOp::Create).unwrap();
    let image = bench.image_id();
    bench.disk.grow(2 * MIN_SIZE).unwrap();
    let device = Path::new(MAPPER).join(mapping_name(&image));
    // resize2fs that can't be trusted: nothing run, nothing recorded.
    let resize2fs = bench.root.join("tools/resize2fs");
    mode(&resize2fs, 0o777);
    bench.forget_runs();
    bench.disk.finish_grow(&device, &image, 2 * MIN_SIZE);
    assert!(bench.ran().is_empty(), "an untrusted resize2fs ran");
    assert!(
        bench.disk.grow_marker().exists(),
        "a failed grow took its mark away"
    );
    let record = || -> Record {
        serde_json::from_slice(&std::fs::read(bench.disk.record()).unwrap()).unwrap()
    };
    assert_eq!(record().size, MIN_SIZE);
    mode(&resize2fs, 0o755);
    bench.disk.finish_grow(&device, &image, 2 * MIN_SIZE);
    let ran = bench.ran();
    assert_eq!(ran.len(), 1);
    assert_eq!(
        ran.first().and_then(|run| run.argv.get(1..)),
        Some([device.display().to_string()].as_slice()),
        "resize2fs not run on the disk alone"
    );
    assert_eq!(record().size, 2 * MIN_SIZE);
    assert_eq!(record().image, image.as_str());
    assert!(!bench.disk.grow_marker().exists(), "the mark stayed");
}

/// The operator's grow holds the room disk's claim and grows it; run by
/// anyone but root, it's refused before anything is read, and fails.
#[test]
fn the_operators_grow_holds_the_claim_and_is_roots_alone() {
    let bench = Bench::new("grow-operator");
    bench.run(RoomDiskOp::Create).unwrap();
    grow(&bench.disk, 2 * MIN_SIZE).unwrap();
    assert_eq!(
        std::fs::metadata(bench.disk.image()).unwrap().len(),
        2 * MIN_SIZE
    );
    assert!(bench.disk.grow_marker().exists());
    let held = bench.disk.claim_operation().unwrap();
    assert!(
        grow(&bench.disk, 3 * MIN_SIZE)
            .unwrap_err()
            .contains(IN_USE),
        "grown under a claim"
    );
    drop(held);
    assert_eq!(
        grown_as(1000, "20G").unwrap_err(),
        "run it with sudo: only root grows the room disk"
    );
    if hatchling_sys::euid() != 0 {
        assert_eq!(
            format!("{:?}", grow_main("hatchling-broker", "20G")),
            format!("{:?}", std::process::ExitCode::FAILURE),
            "a grow refused said it was done"
        );
    }
}

/// What's needed fits in what's free when it's no more: all of it may be
/// used.
#[test]
fn room_is_there_up_to_all_that_is_free() {
    assert!(room_for(10, 10));
    assert!(room_for(9, 10));
    assert!(!room_for(11, 10));
}

/// A size is said as a person reads it.
#[test]
fn a_size_is_said_in_gib_or_mib() {
    assert_eq!(said_size(64 * MIB), "64 MiB");
    assert_eq!(said_size(10 * GIB), "10 GiB");
    assert_eq!(said_size(GIB + GIB / 2), "1.5 GiB");
    assert_eq!(said_size(MIB + MIB / 4), "1.2 MiB");
    assert_eq!(said_size(0), "0 MiB");
}

/// The status is numbers alone: none made, then made and closed, at its
/// size, its space all held on the disk below (WO-040).
#[test]
fn the_status_says_how_it_is_in_numbers() {
    let bench = Bench::new("status");
    let absent = bench.disk.status().unwrap();
    assert_eq!(absent.state, RoomDiskState::Absent);
    assert_eq!(absent.cap, MIN_SIZE);
    assert_eq!((absent.image_bytes, absent.used), (None, None));
    assert!(absent.host_free.is_some());
    bench.run(RoomDiskOp::Create).unwrap();
    let closed = bench.run(RoomDiskOp::Status).unwrap().unwrap();
    assert_eq!(closed.state, RoomDiskState::Closed);
    assert_eq!(closed.image_bytes, Some(MIN_SIZE));
    assert!(
        closed.on_disk.is_some_and(|bytes| bytes >= MIN_SIZE),
        "the image's space isn't reserved: {:?}",
        closed.on_disk
    );
    assert_eq!((closed.used, closed.free), (None, None));
    let json = serde_json::to_string(&closed).unwrap();
    assert!(!json.contains('/'), "a status names a path: {json}");
}

/// A wipe closes, then overwrites the head where the key slots are, and
/// removes the image and its record. Nothing there is nothing to wipe.
#[test]
fn a_wipe_overwrites_the_head_and_removes_the_disk() {
    let bench = Bench::new("wipe");
    bench.run(RoomDiskOp::Wipe).unwrap();
    bench.run(RoomDiskOp::Create).unwrap();
    let held = std::fs::File::open(bench.disk.image()).unwrap();
    bench.run(RoomDiskOp::Wipe).unwrap();
    assert!(!bench.disk.image().exists(), "the image is still there");
    assert!(
        !bench.disk.dir.join("disk.json").exists(),
        "the record is still there"
    );
    let mut zeroed = vec![1u8; 512];
    std::os::unix::fs::FileExt::read_exact_at(&held, &mut zeroed, 0).unwrap();
    assert!(
        zeroed.iter().all(|byte| *byte == 0),
        "the header wasn't overwritten"
    );
    assert_eq!(
        bench.run(RoomDiskOp::Status).unwrap().unwrap().state,
        RoomDiskState::Absent
    );
}

/// The room directory must be apart from everything Hatchling keeps: one
/// that is, or holds, or is held by, a kept place is refused, through a
/// link too. A packaged install's places are all apart from the default.
#[test]
fn the_room_directory_is_apart_from_everything_kept() {
    let root = std::env::temp_dir().join(format!("hatchling-room-apart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state/vault")).unwrap();
    let vault = root.join("state/vault");
    let kept = [vault.clone(), root.join("state/memory")];
    assert!(check_apart(&root.join("state/room"), &kept).is_ok());
    for overlapping in [
        vault.clone(),
        vault.join("room"),
        root.join("state"),
        root.join("state/memory/deeper"),
    ] {
        assert!(
            check_apart(&overlapping, &kept).is_err(),
            "a room directory that overlaps a kept place was taken"
        );
    }
    let link = root.join("link");
    std::os::unix::fs::symlink(&vault, &link).unwrap();
    assert!(
        check_apart(&link.join("room"), &kept).is_err(),
        "a room directory in a kept place, through a link, was taken"
    );
    assert!(
        check_apart(&root.join("state/room"), &[link]).is_ok(),
        "a link to a kept place was taken as holding the room"
    );
    std::fs::remove_dir_all(&root).unwrap();

    // A packaged install, as install.sh writes it.
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/hatchling.env"),
    )
    .unwrap()
    .replace("@OWNER_UID@", "1000")
    .replace("hatchling-cell", "4242")
    .replace("@MODEL_ENDPOINT@", "http://localhost:11434/v1")
    .replace("@MODEL_NAME@", "model")
    .replace("@MODEL_HOSTPORT@", "localhost:11434");
    let settings = crate::doctor::parse_settings(&text);
    let get = |key: &str| settings.get(key).cloned();
    let config = crate::Config::parse(get).unwrap();
    let redaction = crate::RedactionConfig::parse(&config, get).unwrap();
    let keyring = crate::vault_keyring::KeyringConfig::parse(get).unwrap();
    let apart = kept_apart(&config, Some(&redaction), &keyring);
    assert!(apart.contains(&PathBuf::from("/var/lib/hatchling/vault")));
    assert!(apart.contains(&PathBuf::from("/var/lib/hatchling/sock")));
    assert!(apart.contains(&PathBuf::from("/var/lib/hatchling/memory")));
    // With tracing off, where it was kept is emptied: no place for the room.
    let traces = PathBuf::from("/var/lib/hatchling/schedules.trace");
    assert!(apart.contains(&traces));
    let mut off = config;
    off.scheduler.trace = PathBuf::new();
    assert!(kept_apart(&off, Some(&redaction), &keyring).contains(&traces));
    for place in &apart {
        assert!(
            check_apart(Path::new(DEFAULT_DIR), std::slice::from_ref(place)).is_ok(),
            "a packaged install's place overlaps the default room directory: {}",
            place.display()
        );
    }
}

/// Each part, by name: where the new image goes; the room directory, a
/// program, an image and the mount point each checked as the ops check
/// them; a program run and its error output read; a new image formatted and
/// put in place; a mapping closed; a wipe; and the close as the broker goes.
#[test]
fn each_part_does_what_it_says() {
    let bench = Bench::new("parts");
    let disk = &bench.disk;
    assert_eq!(disk.new_image(), disk.dir.join("disk.img.new"));
    assert!(
        disk.check_dir().is_err(),
        "a room directory not made yet passed"
    );
    disk.ensure_dir().unwrap();
    disk.check_dir().unwrap();
    disk.trusted_program(&disk.cryptsetup).unwrap();
    assert!(
        disk.trusted_program(&bench.root.join("tools/none"))
            .is_err(),
        "a program that isn't there passed"
    );
    assert!(disk.image_at(&disk.image()).unwrap().is_none());
    assert!(
        !disk.mount_point_mounted().unwrap(),
        "a mount point mounted"
    );
    assert!(disk.mount_point().is_dir(), "the mount point wasn't made");

    disk.run_tool(&disk.mke2fs, &[OsString::from("-V")], None)
        .unwrap();
    let ran = bench.ran();
    assert_eq!(ran.len(), 1);
    assert!(ran.first().unwrap().stdin.is_empty());
    bench.switch("fail--V", true);
    let said = disk
        .run_tool(&disk.mke2fs, &[OsString::from("-V")], None)
        .unwrap_err();
    assert!(
        said.contains("failed with status 3: the stand-in fails -V"),
        "a failure didn't say what the program said: {said}"
    );
    let (stderr, its_stderr) = UnixStream::pair().unwrap();
    let mut child = Command::new("/bin/sh")
        .args(["-c", "echo said >&2"])
        .stderr(Stdio::from(OwnedFd::from(its_stderr)))
        .spawn()
        .unwrap();
    child.wait().unwrap();
    assert_eq!(said_now(&stderr), "said\n");

    hatchling_sys::make_reserved_file(&disk.new_image(), disk.size).unwrap();
    let image = new_image_id().unwrap();
    let name = mapping_name(&image);
    disk.format(&bench.keeper, &image, &name).unwrap();
    assert!(disk.image_at(&disk.image()).unwrap().is_some());
    assert_eq!(bench.image_id(), image);
    bench.list_own_mapping();
    disk.close_mapping(&name).unwrap();
    assert!(disk.mapping_uuid(&name).unwrap().is_none());

    bench.list_own_mapping();
    bench.forget_runs();
    close_on_leaving(disk);
    assert_eq!(
        bench.ran().len(),
        1,
        "the close as the broker went didn't close"
    );
    disk.wipe().unwrap();
    assert!(disk.image_at(&disk.image()).unwrap().is_none());
}

/// What's missing is told from what can't be looked at: an image, or the
/// kernel's list of block devices, that isn't there is none, and one that
/// can't be reached is refused. A size that's a sign and digits isn't one.
/// A disk with no room below it isn't made. A busy unmount is said as busy,
/// and any other failure as itself. An open disk is told from a closed one
/// by its mount and its mapping, both.
#[test]
fn what_cant_be_looked_at_is_refused_and_what_isnt_there_is_none() {
    let mut bench = Bench::new("looked-at");
    bench.disk.ensure_dir().unwrap();
    let file = bench.disk.dir.join("file");
    std::fs::write(&file, b"").unwrap();
    assert!(
        bench
            .disk
            .image_at(&bench.disk.dir.join("none"))
            .unwrap()
            .is_none()
    );
    assert!(
        bench.disk.image_at(&file.join("disk.img")).is_err(),
        "an image that can't be looked at was taken as none"
    );
    let name = "hatchling-room-000000000000";
    assert_eq!(bench.disk.mapping_uuid(name).unwrap(), None);
    bench.disk.sys_block = bench.root.join("no-sys");
    assert_eq!(
        bench.disk.mapping_uuid(name).unwrap(),
        None,
        "no list of block devices wasn't taken as no mapping"
    );
    bench.disk.sys_block.clone_from(&file);
    assert!(
        bench.disk.mapping_uuid(name).is_err(),
        "a list of block devices that can't be read was taken as none"
    );
    bench.disk.sys_block = bench.root.join("sys");
    assert!(parse_size("+64M").is_err(), "a signed size was taken");

    let mut huge = Bench::new("no-room");
    huge.disk.size = MAX_SIZE;
    let below = hatchling_sys::space(&huge.root).unwrap().available;
    if below < MAX_SIZE {
        let said = huge.run(RoomDiskOp::Create).unwrap_err();
        assert!(
            said.contains("needs"),
            "a disk with no room below it was made: {said}"
        );
        assert!(huge.ran().is_empty());
    }

    let busy = |kind| {
        unmount_refusal(&hatchling_sys::Error::Mount {
            operation: "unmount",
            source: std::io::Error::from(kind),
        })
    };
    assert!(busy(std::io::ErrorKind::ResourceBusy).contains("busy"));
    let other = busy(std::io::ErrorKind::PermissionDenied);
    assert!(
        other.contains("can't be unmounted") && !other.contains("busy"),
        "an unmount that failed otherwise was said as busy: {other}"
    );

    bench.run(RoomDiskOp::Create).unwrap();
    bench.list_own_mapping();
    std::fs::create_dir(bench.disk.mount_point()).unwrap();
    assert_eq!(
        bench.run(RoomDiskOp::Status).unwrap().unwrap().state,
        RoomDiskState::Mapped,
        "a disk mapped but not mounted was said to be open, or closed"
    );
}

#[test]
fn workspace_pin_uses_the_expected_mapping_and_requires_a_mount_root() {
    let bench = Bench::new("workspace-pin");
    bench.run(RoomDiskOp::Create).unwrap();
    let name = bench.list_own_mapping();
    let mapping = bench.root.join("sys/dm-7");
    assert_eq!(bench.disk.mapping(&name).unwrap().unwrap().0, mapping);
    assert_eq!(
        bench.disk.mapped(&bench.image_id(), &name).unwrap(),
        Some(mapping.clone())
    );
    assert!(
        bench
            .disk
            .pin_workspace(&mapping)
            .unwrap_err()
            .contains("device")
    );
    std::fs::write(mapping.join("dev"), b"253:7\n").unwrap();
    std::fs::create_dir(bench.disk.mount_point()).unwrap();
    assert!(
        bench
            .disk
            .pin_workspace(&mapping)
            .unwrap_err()
            .contains("mount root"),
        "an ordinary directory was treated as a mount root"
    );
    assert!(
        bench
            .disk
            .prepare_workspace(&mapping)
            .unwrap_err()
            .contains("mount root")
    );
    assert!(!bench.disk.mount_point().join("inbox").exists());
}

/// An operator's command tests a vault's key against the image: the key it
/// derives goes on cryptsetup's stdin, and nothing is mapped. A no is
/// cryptsetup's own (status 2); any other failure is refused, never taken
/// as a wrong key. No image is no answer.
#[test]
fn a_vault_key_is_tested_against_the_image_with_its_own_key() {
    let bench = Bench::new("opens-with");
    let master = MasterKey::generate().unwrap();
    assert_eq!(opens_with(&bench.disk, &master).unwrap(), None);
    bench.run(RoomDiskOp::Create).unwrap();
    bench.forget_runs();
    assert_eq!(bench.disk.opens_with(&master).unwrap(), Some(true));
    let ran = bench.ran();
    let image = bench.disk.image().display().to_string();
    assert_eq!(
        ran.iter()
            .map(|ran| ran.argv.iter().skip(1).cloned().collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        [args(&[
            "open",
            "--test-passphrase",
            "--type",
            "luks2",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            &image
        ])]
    );
    let key = RoomRootKey::of(&master).image_key(&bench.image_id());
    assert!(
        ran.first().unwrap().stdin == key.expose(),
        "the test wasn't given the image's key from the vault's key"
    );
    bench.switch("no-key", true);
    assert_eq!(opens_with(&bench.disk, &master).unwrap(), Some(false));
    bench.switch("no-key", false);
    bench.switch("fail-open", true);
    assert!(
        opens_with(&bench.disk, &master).is_err(),
        "a test that failed for something else was taken as a wrong key"
    );
    assert!(
        bench
            .disk
            .mapping_uuid(&mapping_name(&bench.image_id()))
            .unwrap()
            .is_none(),
        "a test mapped the image"
    );
}

/// What an operator's command and doctor reach: a close, a wipe and a
/// status, one op at a time with the spawner's; cryptsetup's version; the
/// room disk this process's settings make; and `room-disk close`, refused
/// but as root.
#[test]
fn the_operators_entry_points_close_wipe_and_say() {
    let bench = Bench::new("entry-points");
    bench.run(RoomDiskOp::Create).unwrap();
    let name = bench.list_own_mapping();
    close(&bench.disk).unwrap();
    assert!(
        bench.disk.mapping_uuid(&name).unwrap().is_none(),
        "a close left the mapping"
    );
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    assert_eq!(cryptsetup_version(&bench.disk).unwrap(), "cryptsetup 2.8.4");
    assert_eq!(bench.disk.cryptsetup_version().unwrap(), "cryptsetup 2.8.4");
    for odd in ["quiet-version", "odd-version"] {
        bench.switch(odd, true);
        assert!(
            cryptsetup_version(&bench.disk).is_err(),
            "a version said with a failure, or none said, was taken as one"
        );
        bench.switch(odd, false);
    }
    bench.forget_runs();
    let (code, said) = bench
        .disk
        .run_tool_exit(&bench.disk.mke2fs, &[OsString::from("-V")], None)
        .unwrap();
    assert_eq!((code, said.as_str()), (0, ""));
    bench.switch("fail--V", true);
    let (code, said) = bench
        .disk
        .run_tool_exit(&bench.disk.mke2fs, &[OsString::from("-V")], None)
        .unwrap();
    assert_eq!(code, 3, "a program's own status wasn't said");
    assert!(said.contains("the stand-in fails -V"), "{said}");
    bench.switch("fail--V", false);
    wipe(&bench.disk).unwrap();
    assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Absent);
    assert!(here().is_ok(), "this process's settings make no room disk");
    if hatchling_sys::euid() != 0 {
        assert_eq!(
            format!("{:?}", close_main("hatchling-broker")),
            format!("{:?}", std::process::ExitCode::FAILURE),
            "room-disk close ran without root"
        );
    }
}

/// A program run leaves no thread behind: a broker's stale close runs
/// before its keeper starts, while it must have one thread. What a program
/// that failed said is read once it's done, without waiting for what it
/// started that still holds its error output. (In a child of one thread.)
#[test]
fn a_program_run_leaves_the_broker_one_thread() {
    use hatchling_sys::{ForkResult, child_exit_code, exit_child, fork};
    let bench = Bench::new("one-thread");
    let threads = || {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status
                    .lines()
                    .find_map(|line| line.strip_prefix("Threads:"))
                    .and_then(|threads| threads.trim().parse::<usize>().ok())
            })
    };
    let late = |code: u8| {
        [
            OsString::from("-c"),
            OsString::from(format!(
                "echo early >&2; (sleep 2; echo late >&2) & exit {code}"
            )),
        ]
    };
    match fork().unwrap() {
        ForkResult::Parent { child } => {
            let status = child.wait_deadline(Duration::from_secs(30)).unwrap();
            assert_eq!(
                child_exit_code(status),
                0,
                "1: a thread was left behind; 2: the run failed; 3: what it said was waited for, or not said"
            );
        }
        ForkResult::Child => {
            if threads() != Some(1) {
                exit_child(2);
            }
            let sh = Path::new("/bin/sh");
            match bench.disk.run_tool_exit(sh, &late(0), None) {
                Ok((0, said)) if said.is_empty() => {}
                _ => exit_child(2),
            }
            match bench.disk.run_tool_exit(sh, &late(3), None) {
                Ok((3, said)) if said == "early\n" => {}
                Ok(_) => exit_child(3),
                Err(_) => exit_child(2),
            }
            exit_child(i32::from(threads() != Some(1)));
        }
    }
}

/// A broker's start closes what an earlier one left open of the room disk,
/// as root alone, and says when it couldn't.
#[test]
fn a_stale_room_disk_is_closed_at_start_by_root_alone() {
    let bench = Bench::new("stale");
    bench.run(RoomDiskOp::Create).unwrap();
    bench.list_own_mapping();
    let mapped = || bench.root.join("sys/dm-7").exists();
    assert_eq!(close_stale(Ok(bench.disk.clone()), 1000), Stale::NotRoot);
    assert!(mapped(), "a broker that isn't root closed the room disk");
    assert_eq!(close_stale(Ok(bench.disk.clone()), 0), Stale::Closed);
    assert!(
        !mapped(),
        "a room disk left open wasn't closed at the start"
    );
    assert_eq!(close_stale(Ok(bench.disk.clone()), 0), Stale::Closed);
    bench.list_own_mapping();
    bench.switch("keep-mapped", true);
    assert_eq!(close_stale(Ok(bench.disk.clone()), 0), Stale::LeftOpen);
    bench.switch("keep-mapped", false);
    let unread = Error::Usage {
        reason: String::from("settings that don't parse"),
    };
    assert_eq!(close_stale(Err(unread), 0), Stale::LeftOpen);
}

/// `bytes` in hex, as the stand-in names its key slots.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// The image's keys from two vault keys, `old` and `new`, made here.
fn two_vault_keys(bench: &Bench) -> (MasterKey, MasterKey, RoomKey, RoomKey) {
    let (old, new) = (
        MasterKey::generate().unwrap(),
        MasterKey::generate().unwrap(),
    );
    let image = bench.image_id();
    let old_key = RoomRootKey::of(&old).image_key(&image);
    let new_key = RoomRootKey::of(&new).image_key(&image);
    (old, new, old_key, new_key)
}

/// What each program run was asked to do, in order.
fn commands(bench: &Bench) -> Vec<String> {
    bench
        .ran()
        .into_iter()
        .filter_map(|ran| ran.argv.get(1).cloned())
        .collect()
}

/// A change of the vault's key moves the room disk's key slot: the new key
/// is added first, authorized by the old, and each on a pipe of its own;
/// only once the new key opens the image is the old one taken out.
#[test]
fn a_rotation_adds_the_new_key_before_it_removes_the_old() {
    let bench = Bench::new("rotate");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, old_key, new_key) = two_vault_keys(&bench);
    bench.slots(&[old_key.expose().as_slice()]);
    bench.forget_runs();
    assert_eq!(rotate(&bench.disk, &old, &new).unwrap(), Rotated::Done);
    assert_eq!(
        bench.slotted(),
        [hex(new_key.expose())],
        "the room disk doesn't open with the new key alone"
    );
    assert_eq!(
        commands(&bench),
        [
            "open",
            "open",
            "luksAddKey",
            "open",
            "luksRemoveKey",
            "open"
        ],
        "the old key was taken out before the new one was seen to open it"
    );
    let ran = bench.ran();
    let image = bench.disk.image().display().to_string();
    let add = ran.get(2).unwrap();
    let (named, last) = add.argv.split_at(add.argv.len() - 1);
    assert_eq!(
        named,
        [
            bench.disk.cryptsetup.display().to_string().as_str(),
            "luksAddKey",
            "--batch-mode",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            "--pbkdf",
            "pbkdf2",
            "--pbkdf-force-iterations",
            "1000",
            "--new-keyfile-size",
            "64",
            image.as_str(),
        ]
    );
    assert!(
        last.first()
            .is_some_and(|path| path.starts_with("/dev/fd/")),
        "the new key wasn't named as a pipe of its own"
    );
    assert!(
        add.stdin == old_key.expose() && add.new_key == new_key.expose(),
        "the new key wasn't given on its own pipe, authorized by the old"
    );
    let remove = ran.get(4).unwrap();
    assert_eq!(
        remove
            .argv
            .iter()
            .skip(1)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "luksRemoveKey",
            "--batch-mode",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            image.as_str()
        ]
    );
    assert!(
        remove.stdin == old_key.expose(),
        "the key taken out wasn't the old one"
    );
    assert!(
        ran.iter()
            .all(|ran| ran.environ == ["LC_ALL=C", "PATH=/usr/sbin:/usr/bin"]),
        "a key-slot change ran with more than its own environment"
    );
}

/// A rotation picks up from wherever one stopped, by what opens the image:
/// added but not removed, only the removal; done, nothing. One neither key
/// opens is left alone, there's nothing to do with no image, and the same
/// key twice takes nothing out.
#[test]
fn a_rotation_picks_up_from_where_it_stopped() {
    let bench = Bench::new("rotate-resume");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, old_key, new_key) = two_vault_keys(&bench);
    for (slots, done, ran) in [
        (
            vec![old_key.expose().as_slice(), new_key.expose().as_slice()],
            Rotated::Done,
            vec!["open", "open", "luksRemoveKey", "open"],
        ),
        (
            vec![new_key.expose().as_slice()],
            Rotated::Done,
            vec!["open", "open"],
        ),
        (Vec::new(), Rotated::NeitherOpens, vec!["open", "open"]),
    ] {
        bench.slots(&slots);
        bench.forget_runs();
        let before = bench.slotted();
        assert_eq!(rotate(&bench.disk, &old, &new).unwrap(), done);
        assert_eq!(
            commands(&bench),
            ran,
            "a rotation didn't pick up where it stopped"
        );
        if done == Rotated::Done {
            assert_eq!(bench.slotted(), [hex(new_key.expose())]);
        } else {
            assert_eq!(
                bench.slotted(),
                before,
                "an image neither key opens was changed"
            );
        }
    }
    bench.slots(&[old_key.expose().as_slice()]);
    bench.forget_runs();
    assert_eq!(rotate(&bench.disk, &old, &old).unwrap(), Rotated::Done);
    assert_eq!(
        bench.slotted(),
        [hex(old_key.expose())],
        "the same key twice took the only one out"
    );
    assert!(commands(&bench).is_empty());
    {
        let maintenance = maintenance(&bench.disk).unwrap();
        assert!(rotate_with_vault(&maintenance, &old, &MasterKey::generate().unwrap()).is_ok());
    }
    wipe(&bench.disk).unwrap();
    bench.forget_runs();
    assert_eq!(rotate(&bench.disk, &old, &new).unwrap(), Rotated::NoImage);
    assert!(commands(&bench).is_empty());
}

/// A rotation that fails at any step leaves a key that opens the image,
/// and says the change isn't finished; run again, it finishes.
#[test]
fn a_rotation_that_fails_keeps_a_key_that_opens() {
    let bench = Bench::new("rotate-fails");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, old_key, new_key) = two_vault_keys(&bench);
    let old_only = [hex(old_key.expose())];
    for stop in ["fail-luksAddKey", "add-ignored", "fail-open"] {
        bench.slots(&[old_key.expose().as_slice()]);
        bench.switch(stop, true);
        let refused = {
            let maintenance = maintenance(&bench.disk).unwrap();
            rotate_with_vault(&maintenance, &old, &new)
                .unwrap_err()
                .to_string()
        };
        bench.switch(stop, false);
        assert!(refused.contains("isn't finished"), "{refused}");
        assert_eq!(
            bench.slotted(),
            old_only,
            "a rotation that failed left the room disk without the old key"
        );
    }
    bench.slots(&[old_key.expose().as_slice()]);
    bench.switch("fail-luksRemoveKey", true);
    assert!(rotate(&bench.disk, &old, &new).is_err());
    bench.switch("fail-luksRemoveKey", false);
    let mut both = vec![hex(old_key.expose()), hex(new_key.expose())];
    both.sort();
    assert_eq!(bench.slotted(), both);
    assert_eq!(rotate(&bench.disk, &old, &new).unwrap(), Rotated::Done);
    assert_eq!(bench.slotted(), [hex(new_key.expose())]);
}

/// Each step of a rotation on its own: a key tested, a key added on a pipe
/// of its own, the whole move, the arguments of a key-slot change, and the
/// runs under them.
#[test]
fn each_step_of_a_rotation_on_its_own() {
    let bench = Bench::new("rotate-steps");
    bench.run(RoomDiskOp::Create).unwrap();
    let (old, new, old_key, new_key) = two_vault_keys(&bench);
    bench.slots(&[old_key.expose().as_slice()]);
    assert!(bench.disk.opens(&old_key).unwrap());
    assert!(!bench.disk.opens(&new_key).unwrap());
    bench.disk.add_key(&old_key, &new_key).unwrap();
    assert!(
        bench.disk.opens(&new_key).unwrap(),
        "an added key doesn't open the image"
    );
    assert_eq!(bench.disk.rotate(&old, &new).unwrap(), Rotated::Done);
    assert_eq!(bench.slotted(), [hex(new_key.expose())]);
    assert_eq!(
        key_args("luksRemoveKey", Path::new("/room/disk.img")),
        [
            "luksRemoveKey",
            "--batch-mode",
            "--key-file",
            "-",
            "--keyfile-size",
            "64",
            "/room/disk.img"
        ]
    );
    let tool = &bench.disk.mke2fs;
    let version = [OsString::from("-V")];
    assert!(
        bench
            .disk
            .run_tool_giving(tool, &version, None, None)
            .is_ok()
    );
    assert_eq!(
        bench
            .disk
            .run_tool_keyed(tool, &version, None, None)
            .unwrap(),
        (0, String::new())
    );
}

/// The app is told the room disk in numbers and fixed reasons: how it is,
/// from the start and the spawner's status now, and why it's off when it
/// is. What a program said, and any path, never reaches it.
#[test]
fn the_app_is_told_numbers_and_fixed_reasons_alone() {
    let status = |state| RoomDiskStatus {
        state,
        cap: 10 << 30,
        image_bytes: Some(10 << 30),
        on_disk: Some(300 << 20),
        used: Some(1 << 30),
        free: Some(9 << 30),
        host_free: Some(100 << 30),
    };
    let leaked = "cryptsetup said: /var/lib/hatchling/room/disk.img: Device or resource busy";
    let open = view(
        Some(&AtStart::Opened),
        Ok(Some(status(RoomDiskState::Open))),
    );
    assert_eq!(
        open,
        RoomDiskView {
            state: RoomDiskCondition::Open,
            off: None,
            cap: Some(10 << 30),
            used: Some(1 << 30),
            free: Some(9 << 30),
            on_disk: Some(300 << 20),
            host_free: Some(100 << 30),
        }
    );
    for (state, said) in [
        (RoomDiskState::Absent, RoomDiskCondition::Absent),
        (RoomDiskState::Closed, RoomDiskCondition::Closed),
    ] {
        assert_eq!(
            view(Some(&AtStart::Made), Ok(Some(status(state)))).state,
            said
        );
        assert_eq!(view(None, Ok(Some(status(state)))).state, said);
    }
    let failed = view(
        Some(&AtStart::Off(String::from(leaked))),
        Ok(Some(status(RoomDiskState::Closed))),
    );
    assert_eq!(
        (failed.state, failed.off, failed.on_disk),
        (
            RoomDiskCondition::Off,
            Some(RoomDiskOff::NotOpened),
            Some(300 << 20)
        ),
        "a room disk that didn't open at the start wasn't said to be off, with its sizes"
    );
    for why in [NO_SPAWNER, NOT_HERE] {
        let started = AtStart::Off(String::from(why));
        assert_eq!(
            view(Some(&started), Err(String::from(why))).off,
            Some(RoomDiskOff::NotHere),
            "an install with no room disk was said to have one that failed"
        );
        assert_eq!(
            view(None, Err(String::from(why))).off,
            Some(RoomDiskOff::NotHere)
        );
    }
    let unread = view(Some(&AtStart::Opened), Err(String::from(leaked)));
    assert_eq!(
        (unread.state, unread.off, unread.cap),
        (RoomDiskCondition::Off, Some(RoomDiskOff::NotRead), None)
    );
    assert_eq!(view(None, Ok(None)).off, Some(RoomDiskOff::NotRead));
    for told in [open, failed, unread] {
        let json = serde_json::to_value(told).unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(
            keys.iter().all(|key| [
                "state",
                "off",
                "cap",
                "used",
                "free",
                "on_disk",
                "host_free"
            ]
            .contains(key)),
            "the app was told more than numbers and a reason"
        );
        let text = json.to_string();
        assert!(
            !text.contains('/') && !text.contains("cryptsetup") && !text.contains("busy"),
            "what a program said, or a path, reached the app"
        );
    }
    assert!(not_here(NOT_HERE) && not_here(NO_SPAWNER) && !not_here(leaked));
    // As this test runs: no spawner, so none here.
    assert_eq!(view_here().off, Some(RoomDiskOff::NotHere));
}

/// A close that leaves the mapping, decrypted, says so, and the room disk
/// is then never said to be closed, to the spawner's asker or to the app:
/// it's mapped until a close takes the mapping away.
#[test]
fn a_mapping_a_close_leaves_is_never_said_closed() {
    let bench = Bench::new("left-mapped");
    bench.run(RoomDiskOp::Create).unwrap();
    for left in ["keep-mapped", "fail-close"] {
        bench.list_own_mapping();
        bench.switch(left, true);
        assert!(
            close(&bench.disk).is_err(),
            "a close that left the mapping was said to have closed it"
        );
        let state = status(&bench.disk).unwrap().state;
        bench.switch(left, false);
        assert_eq!(
            state,
            RoomDiskState::Mapped,
            "a room disk whose mapping a close left was said to be closed"
        );
        let told = view(
            Some(&AtStart::Opened),
            Ok(Some(status(&bench.disk).unwrap())),
        );
        assert_eq!(told.state, RoomDiskCondition::Mapped);
        close(&bench.disk).unwrap();
        assert_eq!(status(&bench.disk).unwrap().state, RoomDiskState::Closed);
    }
}

/// A failed start can also fail to close its disk: show both facts.
#[test]
fn a_failed_start_never_hides_a_decrypted_disk() {
    for (state, expected) in [
        (RoomDiskState::Mapped, RoomDiskCondition::Mapped),
        (RoomDiskState::Open, RoomDiskCondition::Open),
    ] {
        let current = RoomDiskStatus {
            state,
            cap: 10 << 30,
            image_bytes: Some(10 << 30),
            on_disk: Some(300 << 20),
            used: None,
            free: None,
            host_free: Some(100 << 30),
        };
        let told = view(
            Some(&AtStart::Off(String::from("startup failed"))),
            Ok(Some(current)),
        );
        assert_eq!(
            (told.state, told.off),
            (expected, Some(RoomDiskOff::NotOpened)),
            "a failed start hid a currently decrypted disk, or lost why the room is off"
        );
    }
}

/// How the room disk came out of the start is kept for the app: one that
/// couldn't be opened is told as such afterwards, and a later start kept
/// doesn't take its place. (In a child: it's kept once a process.)
#[test]
fn how_the_start_went_is_kept_for_the_app() {
    const CHILD: &str = "HATCHLING_TEST_ROOM_START_CHILD";
    if std::env::var_os(CHILD).is_some() {
        remember_start(AtStart::Off(String::from("cryptsetup couldn't open it")));
        remember_start(AtStart::Opened);
        assert_eq!(
            view_here().off,
            Some(RoomDiskOff::NotOpened),
            "how the start went wasn't kept, or a later one took its place"
        );
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "room_disk::tests::how_the_start_went_is_kept_for_the_app",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

/// A file that may be left in the inbox is told as one nobody knows of, and
/// any other failure in its own words.
#[test]
fn a_put_that_may_have_left_a_file_says_that_nobody_knows() {
    use hatchling_sys::room_inbox::PutError;
    let failed = || hatchling_sys::Error::Mount {
        operation: "sync the room inbox",
        source: std::io::Error::other("no disk"),
    };
    let unsure = not_put(&PutError::Unsure(failed()));
    assert!(unsure.starts_with(crate::spawner::INBOX_UNHEARD));
    assert!(unsure.contains("sync the room inbox"), "{unsure}");
    let known = not_put(&PutError::Failed(failed()));
    assert!(!known.contains(crate::spawner::INBOX_UNHEARD), "{known}");
    assert_eq!(not_put(&PutError::Refused("full")), "full");
}
