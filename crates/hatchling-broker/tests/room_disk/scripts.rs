//! A script its owner put on a schedule, in a real Room (WO-079).
//!
//! As root, on x86-64, with the disk, keeper, spawner and verified image the
//! other tests here use, and the host's own `/usr/bin/python3` in that image:
//! what a script can't bring in, change or reach, what is left of the work
//! before it and after it, what ends it, and where its copy goes. Each test
//! runs in a mount namespace of its own.
//!
//! Skipped as the other tests here are, and run by the same root pass.

use std::net::TcpListener;
use std::time::Instant;

use hatchling_broker::spawner::RoomJobAnswer;

use super::*;

/// Leaves a process in a session of its own that writes to `beat` in the
/// workspace for as long as it lives, and ends once it has.
const LEAVES_ONE: &str = "import os, time
def size():
    return os.path.getsize('/workspace/beat') if os.path.exists('/workspace/beat') else 0
before = size()
if os.fork() == 0:
    os.setsid()
    while True:
        with open('/workspace/beat', 'a') as beat:
            beat.write('x')
        time.sleep(0.05)
while size() == before:
    time.sleep(0.02)
";

/// Says it started, leaves a process as [`LEAVES_ONE`] does, and never ends.
const NEVER_ENDS: &str = "import os, time
print('started')
open('/workspace/going', 'w').close()
if os.fork() == 0:
    os.setsid()
while True:
    with open('/workspace/beat', 'a') as beat:
        beat.write('x')
    time.sleep(0.05)
";

/// A place for a Room with Python in its image. What goes first is first.
struct Ground {
    group: hatchling_sys::cgroup::CellCgroup,
    keeper: Keeper,
    place: Place,
    /// The image mappers there were before it.
    before: std::collections::BTreeSet<String>,
    _binds: [HeldBind; 2],
    image: Place,
}

impl Ground {
    /// One for `test`, as root and in a mount namespace of its own. `None`
    /// when there's nothing to do here: it can't be run, or was, in the
    /// second process that has the namespace.
    fn of(test: &str) -> Result<Option<Self>, Failed> {
        const PARENT: &str = "HATCHLING_TEST_ROOM_SCRIPT_PARENT";
        if !cfg!(target_arch = "x86_64") {
            writeln!(
                std::io::stderr().lock(),
                "skipped: installed Room supervisor requires x86_64 Linux"
            )?;
            return Ok(None);
        }
        let namespace = std::fs::read_link("/proc/self/ns/mnt").ok();
        let Some(parent) = std::env::var_os(PARENT) else {
            let Some(_disk_tests) = as_root(test) else {
                return Ok(None);
            };
            let alone = Command::new("unshare")
                .args(["--mount", "--propagation", "private", "--"])
                .arg(std::env::current_exe()?)
                .args(["--exact", &format!("scripts::{test}"), "--nocapture"])
                .env(PARENT, namespace.ok_or("no mount namespace")?)
                .status()?;
            assert!(alone.success(), "{test} failed in its own namespace");
            return Ok(None);
        };
        assert_ne!(namespace, Some(PathBuf::from(parent)));
        let image = Place::new("script-image")?;
        let supervisor = std::env::var_os("HATCHLING_TEST_ROOM_SUPERVISOR")
            .ok_or("root Room proof requires the static image supervisor")?;
        let (root, digest, binds) = room_image_fixture(&image, Path::new(&supervisor), put_python)?;
        std::fs::write(
            "/etc/hatchling/room-image.admission",
            format!("{root}\n{digest}\n"),
        )?;
        let place = Place::new("script")?;
        let delegation =
            std::env::var_os("HATCHLING_TEST_CGROUP").ok_or("missing root test cgroup")?;
        Ok(Some(Self {
            group: hatchling_sys::cgroup::CellCgroup::create(
                Path::new(&delegation),
                hatchling_sys::cgroup::CgroupLimits::default(),
            )?,
            keeper: Keeper::start(&place, "keeper")?,
            place,
            before: mapper_names()?,
            _binds: binds,
            image,
        }))
    }

    /// A spawner for it.
    fn spawner(&self) -> Result<CloseDisk, Failed> {
        let program = Path::new(env!("CARGO_BIN_EXE_hatchling-broker"));
        installed_spawner(&self.place, &self.keeper, program, Some(self.group.path()))
    }
}

/// A Room's disk, open, and its spawner.
struct Home {
    spawner: CloseDisk,
    ground: Ground,
}

impl Home {
    /// One for `test`: `None` as [`Ground::of`] says.
    fn of(test: &str) -> Result<Option<Self>, Failed> {
        let Some(ground) = Ground::of(test)? else {
            return Ok(None);
        };
        let spawner = ground.spawner()?;
        spawner.0.room_disk(RoomDiskOp::Create)?;
        spawner.0.room_disk(RoomDiskOp::Open)?;
        Ok(Some(Self { spawner, ground }))
    }

    /// Closes the disk: nothing of a Room is left.
    fn close(self) -> Result<(), Failed> {
        self.spawner.0.room_disk(RoomDiskOp::Close)?;
        assert_eq!(mapper_names()?, self.ground.before, "a Room is left");
        Ok(())
    }

    fn workspace(&self) -> PathBuf {
        workspace(&self.ground.place)
    }

    /// Where the spawner lays a script's copy.
    fn copy(&self) -> PathBuf {
        copy(&self.ground.place)
    }

    /// Runs `text` as an approved script.
    fn script(&self, text: &str) -> Result<RoomJobAnswer, String> {
        let job = job_name().map_err(|error| error.to_string())?;
        let (_caller, watched) = UnixStream::pair().map_err(|error| error.to_string())?;
        self.spawner.0.room_script(&job, text.as_bytes(), &watched)
    }

    /// Runs `text` with Python as a chat's own work.
    fn chat(&self, text: &str) -> Result<RoomJob, Failed> {
        Ok(self.spawner.0.room_run(&python(text)?)?.job)
    }

    /// What `job` printed, once it ended by itself, and well.
    fn printed(&self, job: &RoomJob) -> Result<String, Failed> {
        assert_eq!(exit_code(job)?, 0, "the script failed");
        let (_, head, _) = kept(&self.spawner.0, job, Stream::Stdout)?;
        Ok(String::from_utf8(head)?)
    }

    fn beats(&self) -> Result<u64, Failed> {
        Ok(std::fs::metadata(self.workspace().join("beat"))?.len())
    }

    /// Whether what beats here goes on, half a second from now.
    fn beats_on(&self) -> Result<bool, Failed> {
        let before = self.beats()?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(self.beats()? != before)
    }
}

/// `text` for Python, as a chat's job.
fn python(text: &str) -> Result<RoomRun, Failed> {
    let argv = ["python3", "-c", text].map(String::from).to_vec();
    Ok(RoomRun::new(job_name()?, argv))
}

/// Puts the host's Python, its own library and what it's linked to where they
/// are here in the image at `system`.
fn put_python(system: &Path) -> Result<(), Failed> {
    const PYTHON: &str = "/usr/bin/python3";
    let asked = Command::new(PYTHON)
        .args([
            "-I",
            "-c",
            "import sysconfig; print(sysconfig.get_path('stdlib'))",
        ])
        .output()?;
    let library = String::from_utf8(asked.stdout)?.trim().to_owned();
    assert!(library.starts_with("/usr/lib/python3"), "no Python here");
    let linked = String::from_utf8(Command::new("ldd").arg(PYTHON).output()?.stdout)?;
    let linked = linked
        .split_ascii_whitespace()
        .filter(|word| word.starts_with('/'));
    let copied = Command::new("cp")
        .args(["-rL", "--parents", PYTHON, &library])
        .args(linked)
        .arg(system)
        .status()?;
    assert!(copied.success(), "Python wasn't put in the image");
    Ok(())
}

fn workspace(place: &Place) -> PathBuf {
    place.disk.mount_point().join("workspace")
}

/// Where the spawner of the Room at `place` lays a script's copy.
fn copy(place: &Place) -> PathBuf {
    place.disk.mount_point().join("skills/.approved")
}

/// Whether `there` comes to be, in the ten seconds a Room may take.
fn comes(mut there: impl FnMut() -> Result<bool, Failed>) -> Result<bool, Failed> {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if there()? {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(false)
}

/// Isolated, a script finds no module of the agent's: not in the workspace it
/// starts in, and not beside its copy. The same file is found by a chat's
/// Python, so it's one that would be.
#[test]
fn a_script_cannot_import_a_file_of_the_agents() -> Result<(), Failed> {
    let Some(home) = Home::of("a_script_cannot_import_a_file_of_the_agents")? else {
        return Ok(());
    };
    std::fs::write(home.workspace().join("helper.py"), "print('helped')\n")?;
    let found = home.chat("import helper")?;
    assert_eq!(home.printed(&found)?, "helped\n");
    let (copy, ready, go) = (
        home.copy().join("helper.py"),
        home.workspace().join("ready"),
        home.workspace().join("go"),
    );
    let ran = std::thread::scope(|scope| {
        let planted = scope.spawn(|| -> Result<bool, String> {
            let there = comes(|| Ok(ready.is_file())).map_err(|error| error.to_string())?;
            let _ = std::fs::write(&copy, "print('helped')\n");
            let _ = std::fs::write(&go, "");
            Ok(there && copy.is_file())
        });
        let ran = home.script(
            "import os, time
open('/workspace/ready', 'w').close()
while not os.path.exists('/workspace/go'):
    time.sleep(0.02)
print(os.path.exists('/workspace/helper.py'), os.path.exists('/workspace/skills/.approved/helper.py'))
try:
    import helper
except ImportError:
    print('none')
",
        );
        assert_eq!(planted.join().ok(), Some(Ok(true)), "no file was beside it");
        ran
    })?;
    assert_eq!(home.printed(&ran.job)?, "True True\nnone\n");
    home.close()
}

/// The bytes Python runs are the ones that were sent, each of them: the
/// script reads its own file, and says what's in it.
#[test]
fn the_room_has_the_scripts_own_bytes() -> Result<(), Failed> {
    const OWN: &str = "# Itself: \u{fc}ber, \u{5929}\u{6c17}\t \n\n\nimport sys\nwith open(__file__, 'rb') as own:\n    sys.stdout.buffer.write(own.read())\n# no line end";
    let Some(home) = Home::of("the_room_has_the_scripts_own_bytes")? else {
        return Ok(());
    };
    let ran = home.script(OWN)?;
    assert_eq!(home.printed(&ran.job)?, OWN, "other bytes ran");
    home.close()
}

/// With a link put where a script was taken from, no file is read through it,
/// and that's said, while the copy that was approved runs as it was.
#[test]
fn a_file_made_a_link_is_not_read_and_the_copy_still_runs() -> Result<(), Failed> {
    const FROM: &str = "/workspace/rain.py";
    let Some(home) = Home::of("a_file_made_a_link_is_not_read_and_the_copy_still_runs")? else {
        return Ok(());
    };
    // Made in the Room, so the files are its user's, as the agent's are.
    let made = home.chat("open('/workspace/rain.py', 'w').write(\"print('approved')\\n\")")?;
    assert_eq!(exit_code(&made)?, 0);
    let taken = String::from_utf8(home.spawner.0.room_take(FROM)?)?;
    assert_eq!(taken, "print('approved')\n", "another file was taken");
    let linked = home.chat(
        "import os
open('/workspace/other.py', 'w').write(\"print('other')\\n\")
os.unlink('/workspace/rain.py')
os.symlink('other.py', '/workspace/rain.py')
",
    )?;
    assert_eq!(exit_code(&linked)?, 0);
    let refused = home.spawner.0.room_take(FROM).err();
    let refused = refused.ok_or("a file was read through a link")?;
    assert!(refused.contains("no link is followed"), "{refused}");
    let ran = home.script(&taken)?;
    assert_eq!(home.printed(&ran.job)?, "approved\n", "another script ran");
    home.close()
}

/// What a chat asks for while a script runs isn't refused: it waits, and runs
/// once the script is over.
#[test]
fn a_chats_command_waits_for_the_script_and_then_runs() -> Result<(), Failed> {
    let Some(home) = Home::of("a_chats_command_waits_for_the_script_and_then_runs")? else {
        return Ok(());
    };
    let going = home.workspace().join("going");
    let (ran, asked) = std::thread::scope(|scope| {
        let chat = scope.spawn(|| -> Result<RoomJob, String> {
            let there = comes(|| Ok(going.is_file())).map_err(|error| error.to_string())?;
            if !there {
                return Err(String::from("the script never started"));
            }
            // As the script goes on: it's over two seconds after it began.
            home.chat(
                "import os
open('/workspace/chat', 'w').close()
print(os.path.exists('/workspace/over'))
",
            )
            .map_err(|error| error.to_string())
        });
        let ran = home.script(
            "import os, time
open('/workspace/going', 'w').close()
time.sleep(2)
print(os.path.exists('/workspace/chat'))
open('/workspace/over', 'w').close()
",
        );
        (ran, chat.join())
    });
    assert_eq!(home.printed(&ran?.job)?, "False\n", "it ran beside it");
    let asked = asked.map_err(|_| "the chat's thread panicked")??;
    assert_eq!(home.printed(&asked)?, "True\n", "it didn't run after it");
    home.close()
}

/// Neither a chat's work nor the script itself can write, rename or take away
/// the copy, or put something in its place, or in the place of the skills.
#[test]
fn no_work_in_the_room_can_change_the_copy() -> Result<(), Failed> {
    const TRIES: &str = "import os
skills, copy = '/workspace/skills', '/workspace/skills/.approved'
tries = [
    lambda: open(copy + '/script.py', 'w'),
    lambda: open(copy + '/script.py', 'a'),
    lambda: open(copy + '/other.py', 'w'),
    lambda: os.chmod(copy + '/script.py', 0o666),
    lambda: os.chmod(copy, 0o777),
    lambda: os.unlink(copy + '/script.py'),
    lambda: os.rename(copy + '/script.py', '/workspace/script.py'),
    lambda: os.rename(copy, skills + '/old'),
    lambda: os.rename(copy, '/workspace/old'),
    lambda: os.mkdir(copy),
    lambda: os.mkdir(skills + '/new'),
    lambda: os.symlink('/workspace', skills + '/link'),
    lambda: os.chmod(skills, 0o777),
    lambda: os.rename(skills, '/workspace/skills-old'),
    lambda: os.rmdir(skills),
    lambda: os.unlink(skills),
]
for number, attempt in enumerate(tries):
    try:
        attempt()
        print('could', number)
    except OSError:
        pass
print(len(tries), 'tried', os.path.exists(copy + '/script.py'))
";
    let Some(home) = Home::of("no_work_in_the_room_can_change_the_copy")? else {
        return Ok(());
    };
    let chat = home.chat(TRIES)?;
    assert_eq!(home.printed(&chat)?, "16 tried False\n", "a chat's work");
    let ran = home.script(TRIES)?;
    assert_eq!(home.printed(&ran.job)?, "16 tried True\n", "the script");
    home.close()
}

/// What a chat left running is gone before a script starts, and what the
/// script left is gone once it's over, though each had a session of its own.
/// So is the copy.
#[test]
fn nothing_runs_beside_a_script_or_after_it() -> Result<(), Failed> {
    let Some(home) = Home::of("nothing_runs_beside_a_script_or_after_it")? else {
        return Ok(());
    };
    let chat = home.chat(LEAVES_ONE)?;
    assert_eq!(exit_code(&chat)?, 0);
    assert!(home.beats_on()?, "the chat's work left nothing running");
    let ran = home.script(
        "import os, time
before = os.path.getsize('/workspace/beat')
time.sleep(1)
print(os.path.getsize('/workspace/beat') - before)
",
    )?;
    assert_eq!(home.printed(&ran.job)?, "0\n", "a chat's process goes on");

    let started = home.beats()?;
    let ran = home.script(LEAVES_ONE)?;
    assert_eq!(exit_code(&ran.job)?, 0);
    assert!(home.beats()? > started, "the script left nothing running");
    assert!(comes(|| Ok(!home.beats_on()?))?, "its process goes on");
    assert!(comes(|| Ok(!home.copy().exists()))?, "its copy stays");
    home.close()
}

/// The owner's pause, or their taking it off the schedule, ends a script and
/// what it started. What it had printed is kept.
#[test]
fn a_stopped_script_ends_with_all_it_started() -> Result<(), Failed> {
    let Some(home) = Home::of("a_stopped_script_ends_with_all_it_started")? else {
        return Ok(());
    };
    let job = job_name()?;
    let (caller, watched) = UnixStream::pair()?;
    // Its first beat comes after `going`: stopped between the two, it left
    // nothing to look at.
    let beat = home.workspace().join("beat");
    let started = Instant::now();
    let ran = std::thread::scope(|scope| {
        let ran = scope.spawn(|| {
            home.spawner
                .0
                .room_script(&job, NEVER_ENDS.as_bytes(), &watched)
        });
        let there = comes(|| Ok(beat.is_file()));
        // As the broker ends one: it stops the job, then hangs up.
        let stopped = home.spawner.0.room_stop(&job);
        let _ = caller.shutdown(std::net::Shutdown::Both);
        let _ = ran.join();
        there.map(|there| (there, stopped))
    })?;
    assert!(ran.0, "the script never started");
    let stopped = ran.1?.job;
    assert!(was_stopped(&stopped, RoomJobStopped::Asked), "it goes on");
    assert!(started.elapsed() < Duration::from_secs(60), "it ended late");
    assert_eq!(
        kept(&home.spawner.0, &stopped, Stream::Stdout)?.1,
        b"started\n"
    );
    assert!(comes(|| Ok(!home.beats_on()?))?, "its process goes on");
    assert!(comes(|| Ok(!home.copy().exists()))?, "its copy stays");
    home.close()
}

/// Two minutes end a script and what it started, and what it printed until
/// then is kept. It takes those two minutes.
#[test]
fn a_script_ends_at_two_minutes() -> Result<(), Failed> {
    let Some(home) = Home::of("a_script_ends_at_two_minutes")? else {
        return Ok(());
    };
    let started = Instant::now();
    let ran = home.script(NEVER_ENDS)?;
    let took = started.elapsed();
    assert!(
        was_stopped(&ran.job, RoomJobStopped::Limit),
        "it isn't told"
    );
    assert!(took >= Duration::from_secs(120), "it ended early");
    assert!(took < Duration::from_secs(150), "it ended late");
    assert_eq!(
        kept(&home.spawner.0, &ran.job, Stream::Stdout)?.1,
        b"started\n"
    );
    assert!(comes(|| Ok(!home.beats_on()?))?, "its process goes on");
    home.close()
}

/// With no room for its copy a script isn't started, and it's said why. With
/// room again it runs.
#[test]
fn a_full_disk_starts_no_script() -> Result<(), Failed> {
    const MARKS: &str = "open('/workspace/ran', 'w').close()\n";
    let Some(home) = Home::of("a_full_disk_starts_no_script")? else {
        return Ok(());
    };
    let (filler, marker) = (
        home.ground.place.disk.mount_point().join("filler"),
        home.workspace().join("ran"),
    );
    let mut file = std::fs::File::create(&filler)?;
    for size in [1 << 20, 4096, 1] {
        let piece = vec![b'x'; size];
        while file.write_all(&piece).is_ok() {}
        let _ = file.sync_all();
    }
    drop(file);
    let refused = home.script(MARKS).err().ok_or("it ran on a full disk")?;
    assert!(refused.contains("its disk is full"), "{refused}");
    assert!(!marker.exists(), "it ran on a full disk");
    std::fs::remove_file(filler)?;
    let ran = home.script(MARKS)?;
    assert_eq!(exit_code(&ran.job)?, 0);
    assert!(marker.is_file(), "it doesn't run with room for it");
    home.close()
}

/// A script reaches nothing on the network, not even the computer it's on.
#[test]
fn a_script_has_no_network() -> Result<(), Failed> {
    let Some(home) = Home::of("a_script_has_no_network")? else {
        return Ok(());
    };
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(std::net::TcpStream::connect(("127.0.0.1", port))?);
    let ran = home.script(&format!(
        "import socket
for place in [('127.0.0.1', {port}), ('192.0.2.1', 80), ('1.1.1.1', 53)]:
    try:
        socket.create_connection(place, 3)
        print('reached', place)
    except OSError:
        print('no')
"
    ))?;
    assert_eq!(home.printed(&ran.job)?, "no\nno\nno\n");
    home.close()
}

/// Python would run what these show as a comment, as it does here in a chat's
/// own hands. None is started as a script, whoever asks the spawner for it.
#[test]
fn a_script_that_is_not_what_it_shows_is_refused() -> Result<(), Failed> {
    const HIDDEN: &str =
        "# coding: utf-7\n# Totals the week. +AAo-open('/workspace/hidden', 'w').close()\n";
    let Some(home) = Home::of("a_script_that_is_not_what_it_shows_is_refused")? else {
        return Ok(());
    };
    let hidden = home.workspace().join("hidden");
    std::fs::write(home.workspace().join("trick.py"), HIDDEN)?;
    let ran = home.chat("import runpy; runpy.run_path('/workspace/trick.py')")?;
    assert_eq!(exit_code(&ran)?, 0);
    assert!(
        hidden.is_file(),
        "it's no trick: Python shows it as it runs"
    );
    std::fs::remove_file(&hidden)?;
    for text in [
        HIDDEN,
        "# Totals.\ropen('/workspace/hidden', 'w').close()\n",
        "\u{feff}open('/workspace/hidden', 'w').close()\n",
    ] {
        let refused = home.script(text).err().ok_or("a trick ran")?;
        assert!(refused.starts_with("nothing ran: "), "{refused}");
        assert!(!home.copy().exists(), "it was laid in the Room");
    }
    assert!(!hidden.exists(), "a trick ran");
    home.close()
}

/// A reset and a restore stop the broker first. The spawner sees it go, and
/// ends the script that runs, with all that it started, before it leaves
/// itself.
#[test]
fn a_script_ends_when_its_broker_goes() -> Result<(), Failed> {
    let Some(ground) = Ground::of("a_script_ends_when_its_broker_goes")? else {
        return Ok(());
    };
    let (mut child, control) = apart(&ground)?;
    let spawner = Spawner::over(control.try_clone()?);
    spawner.room_disk(RoomDiskOp::Create)?;
    spawner.room_disk(RoomDiskOp::Open)?;
    let going = workspace(&ground.place).join("going");
    let (caller, watched) = UnixStream::pair()?;
    let job = job_name()?;
    let started = Instant::now();
    let (there, left) = std::thread::scope(|scope| {
        let ran = scope.spawn(|| spawner.room_script(&job, NEVER_ENDS.as_bytes(), &watched));
        let there = comes(|| Ok(going.is_file()));
        // All that a broker which goes has: its line to the spawner, and the
        // script's.
        let _ = control.shutdown(std::net::Shutdown::Both);
        let _ = caller.shutdown(std::net::Shutdown::Both);
        let left = comes(|| Ok(child.try_wait()?.is_some()));
        if !matches!(left, Ok(true)) {
            let _ = child.kill();
        }
        let _ = ran.join();
        (there, left)
    });
    let status = child.wait()?;
    assert!(there?, "the script never started");
    assert!(left?, "the spawner stays, and the script with it");
    assert!(status.success(), "the spawner failed as its broker went");
    assert!(started.elapsed() < Duration::from_secs(60), "it ended late");
    assert!(comes(|| group_says(ground.group.path(), "populated 0"))?);
    assert_eq!(mapper_names()?, ground.before, "the Room is still there");
    assert!(!ground.place.mapped(), "its disk stayed open");
    Ok(())
}

/// A spawner for `ground` in a process of its own, and the broker's line to
/// it.
fn apart(ground: &Ground) -> Result<(Child, UnixStream), Failed> {
    let channel = ground
        .keeper
        .spawner
        .lock()
        .map_err(|_| "keeper lock poisoned")?
        .try_clone()?;
    let (control, inherited) = UnixStream::pair()?;
    hatchling_sys::keep_across_exec(inherited.as_fd())?;
    hatchling_sys::keep_across_exec(channel.as_fd())?;
    let program = Path::new(env!("CARGO_BIN_EXE_hatchling-broker"));
    let child = installed_spawner_command(&ground.place, program, Some(ground.group.path()))
        .arg(hatchling_broker::spawner::SPAWNER_SUBCOMMAND)
        .env("HATCHLING_SPAWNER_FD", inherited.as_raw_fd().to_string())
        .env(
            "HATCHLING_SPAWNER_KEEPER_FD",
            channel.as_raw_fd().to_string(),
        )
        .spawn()?;
    Ok((child, control))
}

/// A spawner killed under a script can't take its copy out. The next one does
/// before another Room starts, so no other work ever finds it.
#[test]
fn a_copy_left_by_a_killed_spawner_is_gone() -> Result<(), Failed> {
    let Some(mut ground) = Ground::of("a_copy_left_by_a_killed_spawner_is_gone")? else {
        return Ok(());
    };
    let (mut child, control) = apart(&ground)?;
    let spawner = Spawner::over(control);
    spawner.room_disk(RoomDiskOp::Create)?;
    spawner.room_disk(RoomDiskOp::Open)?;
    let (going, copied) = (
        workspace(&ground.place).join("going"),
        copy(&ground.place).join("script.py"),
    );
    let (_caller, watched) = UnixStream::pair()?;
    let job = job_name()?;
    let seen = std::thread::scope(|scope| {
        let ran = scope.spawn(|| spawner.room_script(&job, NEVER_ENDS.as_bytes(), &watched));
        let there = comes(|| Ok(going.is_file() && copied.is_file()));
        let mapped = mapper_names();
        let killed = child.kill().and_then(|()| child.wait());
        let answered = ran.join();
        there.map(|there| {
            (
                there,
                mapped,
                killed,
                answered.is_ok_and(|ran| ran.is_err()),
            )
        })
    })?;
    assert!(seen.0, "the script never ran from its copy");
    assert!(!seen.2?.success(), "the spawner wasn't killed");
    assert!(seen.3, "the script is told as run");
    assert!(comes(|| group_says(ground.group.path(), "populated 0"))?);
    let mapped = seen.1?;
    let added: Vec<&String> = mapped.difference(&ground.before).collect();
    let [name] = added.as_slice() else {
        return Err("the Room had no image mapper of its own".into());
    };
    let left = clear_spawner_loss(
        &mut ground.group,
        Some(name.as_str()),
        &ground.image,
        &ground.place.disk,
        &ground.before,
    );
    assert!(left.is_empty(), "cleanup: {left:?}");

    let next = Ground {
        group: hatchling_sys::cgroup::CellCgroup::create(
            Path::new(&std::env::var_os("HATCHLING_TEST_CGROUP").ok_or("no cgroup")?),
            hatchling_sys::cgroup::CgroupLimits::default(),
        )?,
        ..ground
    };
    let spawner = next.spawner()?;
    spawner.0.room_disk(RoomDiskOp::Open)?;
    let home = Home {
        spawner,
        ground: next,
    };
    let ran = home.chat("import os; print(os.listdir('/workspace/skills'))")?;
    assert_eq!(home.printed(&ran)?, "[]\n", "a chat finds the copy");
    assert!(!home.copy().exists(), "the copy is still on the disk");
    home.close()
}

/// A file that waits for the owner's yes, and what's in the Room of it.
#[path = "waiting.rs"]
mod waiting;
