//! Run the actual supervisor executable and its child under the room filter.
//! This test target has no libtest harness. Its main stays single-threaded
//! so the forked launch fixture may allocate while preparing exec and seccomp.
#![allow(
    clippy::unwrap_used,
    reason = "a failed fixture or proof must fail its test loudly"
)]

fn main() {
    // cargo-nextest lists a test binary's tests before it runs them:
    // this one is a single test, named for the binary, and none is
    // ignored. A run is the same however it is asked for.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--list") {
        if !args.iter().any(|arg| arg == "--ignored") {
            use std::io::Write as _;
            let _ = writeln!(std::io::stdout(), "room_supervisor: test");
        }
    } else {
        #[cfg(target_arch = "x86_64")]
        proof::run();
    }
}

#[cfg(target_arch = "x86_64")]
mod proof {
    use std::io::Write as _;
    use std::os::fd::AsFd as _;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::time::Duration;

    use hatchling_core::framing::{read_frame, write_frame};
    use hatchling_core::room::{
        Ask, Captured, Edited, End, Ended, JobId, NoEdit, NoPage, NoSearch, NoTake, NoWrite, Say,
        Stream, TAKE_BYTES, Wrote,
    };
    use hatchling_sys::{Child, ForkResult, SeccompProfile};
    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::process::{
        Pid, PidfdFlags, Signal, WaitOptions, getpid, pidfd_open, pidfd_send_signal,
        set_child_subreaper, waitpid,
    };

    #[allow(
        clippy::redundant_pub_crate,
        reason = "only the parent test entry point calls this proof"
    )]
    pub(super) fn run() {
        // Orphaned grandchildren must come here, so init cannot mask a missing wait.
        set_child_subreaper(Some(getpid())).unwrap();
        the_room_filter_allows_the_supervisor_to_run_stop_and_capture_real_jobs();
        the_supervisor_ends_on_what_it_cannot_read();
        the_supervisor_reaps_live_work_on_disconnect_or_bad_input();
        let _ = writeln!(
            std::io::stdout(),
            "three supervisor proofs passed under the room filter"
        );
    }

    /// A directory to stand for the Room's session directory, made anew.
    fn session(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-room-proof-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn boot(session: &Path) -> (Child, UnixStream) {
        let session = session.to_str().unwrap();
        let (peer, endpoint) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let profile = SeccompProfile::room().unwrap();
        // The binary under proof: this build's, or the one a release ships,
        // built in the snapshot's build root and named here (#517).
        let named = std::env::var("HATCHLING_ROOM_SUPERVISOR_BIN").ok();
        let path = named
            .as_deref()
            .unwrap_or(env!("CARGO_BIN_EXE_hatchling-room"));
        match hatchling_sys::fork().unwrap() {
            ForkResult::Parent { child } => {
                drop(endpoint);
                (child, peer)
            }
            ForkResult::Child => {
                drop(peer);
                let setup = hatchling_sys::place_across_exec(&[endpoint.as_fd()], 3)
                    .and_then(|()| hatchling_sys::set_no_new_privs());
                if setup.is_err() {
                    hatchling_sys::exit_child(120);
                }
                let _ = hatchling_sys::exec(
                    Path::new(path),
                    &[path, session],
                    &[("ROOM_TEST_PARENT", "set")],
                    || hatchling_sys::seccomp::install(&profile),
                );
                hatchling_sys::exit_child(121);
            }
        }
    }

    fn job(name: &str) -> JobId {
        name.parse().unwrap()
    }

    /// Asks, and takes the answer: it must echo the ask's nonce.
    fn ask(peer: &UnixStream, ask: &Ask) -> Say {
        write_frame(peer, &serde_json::to_vec(ask).unwrap()).unwrap();
        let said: Say = serde_json::from_slice(&read_frame(peer).unwrap()).unwrap();
        assert_eq!(said.nonce(), Some(ask.nonce()), "{said:?}");
        said
    }

    fn start(peer: &UnixStream, name: &str, argv: &[&str], dir: &Path, stdin: &[u8]) {
        let said = ask(
            peer,
            &Ask::Start {
                nonce: format!("start-{name}"),
                job: job(name),
                argv: argv.iter().map(|part| (*part).to_owned()).collect(),
                dir: dir.to_str().unwrap().to_owned(),
                stdin: stdin.to_vec(),
            },
        );
        assert!(matches!(said, Say::Started { .. }), "{said:?}");
    }

    /// The next thing said: the end of the job `name`.
    fn ended(peer: &UnixStream, name: &str) -> (Ended, Captured, Captured) {
        let said: Say = serde_json::from_slice(&read_frame(peer).unwrap()).unwrap();
        let Say::Ended {
            job: id,
            how,
            stdout,
            stderr,
        } = said
        else {
            unreachable!("{said:?} isn't the end of {name}");
        };
        assert_eq!(id, job(name));
        (how, stdout, stderr)
    }

    fn piece(peer: &UnixStream, name: &str, stream: Stream) -> Vec<u8> {
        let said = ask(
            peer,
            &Ask::Piece {
                nonce: format!("piece-{name}"),
                job: job(name),
                stream,
                end: End::Head,
            },
        );
        let Say::Piece { bytes, .. } = said else {
            unreachable!("{said:?} isn't a piece of {name}");
        };
        bytes
    }

    fn the_room_filter_allows_the_supervisor_to_run_stop_and_capture_real_jobs() {
        let dir = session("jobs");
        let (supervisor, peer) = boot(&dir);
        assert_eq!(
            read_frame(&peer).unwrap(),
            hatchling_core::room::readiness().as_bytes()
        );
        // A job gets none of the supervisor's descriptors or environment.
        let apart =
            "test ! -e /proc/self/fd/3 && test -z \"$ROOM_TEST_PARENT\" && exit 23; exit 24";
        start(&peer, "apart", &["/bin/sh", "-c", apart], &dir, b"");
        assert_eq!(ended(&peer, "apart").0, Ended::Exited(23));
        // A stop kills a job that is running.
        start(&peer, "sleeper", &["sleep", "60"], &dir, b"");
        let stopped = ask(
            &peer,
            &Ask::Stop {
                nonce: String::from("stop"),
                job: job("sleeper"),
            },
        );
        assert!(matches!(stopped, Say::Stopping { .. }), "{stopped:?}");
        assert_eq!(ended(&peer, "sleeper").0, Ended::Signaled(9));
        // What a job reads and writes is kept, in memory and in its
        // files, in the session directory. The job is the shell's own
        // words and no other program: the proof is of the supervisor, and
        // not of what one `cat` or another asks of the kernel.
        let both = "read -r line; echo \"$line\"; echo err >&2";
        start(&peer, "writer", &["sh", "-c", both], &dir, b"fed\n");
        let (how, stdout, stderr) = ended(&peer, "writer");
        assert_eq!(how, Ended::Exited(0));
        assert_eq!((stdout.head, stderr.head), (4, 4));
        stdout.check().unwrap();
        assert_eq!(piece(&peer, "writer", Stream::Stdout), b"fed\n");
        assert_eq!(piece(&peer, "writer", Stream::Stderr), b"err\n");
        let kept = dir.join("jobs");
        assert_eq!(std::fs::read(kept.join("writer.stdout")).unwrap(), b"fed\n");
        assert_eq!(std::fs::read(kept.join("writer.stderr")).unwrap(), b"err\n");
        assert!(!kept.join("writer.stdin").exists());
        the_supervisor_hands_back_pages(&peer, &dir);
        the_supervisor_answers_a_search(&peer, &dir);
        the_supervisor_writes_and_edits_a_file(&peer, &dir);
        the_supervisor_hands_back_a_file_from_the_workspace(&peer, &dir);
        drop(peer);
        assert_eq!(supervisor.wait_deadline(Duration::from_secs(4)).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The supervisor, under the filter, hands back a page of a file in
    /// `dir`'s jobs, and none of what isn't a file with lines.
    fn the_supervisor_hands_back_pages(peer: &UnixStream, dir: &Path) {
        let kept = dir.join("jobs");
        // A page of a file is read under the filter too: the supervisor
        // opens it without waiting, looks at what it is, and reads it. A
        // pipe nobody writes to is made here, outside the filter.
        let page = |path: &Path, from: u64| {
            let asked = Ask::Page {
                nonce: format!("page-{from}"),
                path: path.to_str().unwrap().to_owned(),
                from,
                lines: 5,
            };
            ask(peer, &asked)
        };
        let said = page(&kept.join("writer.stdout"), 1);
        let Say::Page { page: read, .. } = said else {
            unreachable!("{said:?} isn't a page");
        };
        assert_eq!(read.bytes, b"fed\n");
        assert_eq!((read.more, read.cut, read.size), (false, false, 4));
        let past = page(&kept.join("writer.stdout"), 2);
        assert!(
            matches!(
                past,
                Say::NoPage {
                    why: NoPage::PastEnd(1),
                    ..
                }
            ),
            "{past:?}"
        );
        let absent = page(&kept.join("absent"), 1);
        assert!(
            matches!(
                absent,
                Say::NoPage {
                    why: NoPage::NoSuchFile,
                    ..
                }
            ),
            "{absent:?}"
        );
        let pipe = dir.join("pipe");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &pipe,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        for other in [kept.as_path(), pipe.as_path()] {
            let said = page(other, 1);
            assert!(
                matches!(
                    said,
                    Say::NoPage {
                        why: NoPage::NotAFile,
                        ..
                    }
                ),
                "{said:?}"
            );
        }
    }

    /// The supervisor, under the filter, answers a search: it starts the
    /// search program, reads what it prints, ends it and waits for it,
    /// and goes on. On a machine that has the Room's search program where
    /// the Room's image keeps it, what it found is handed back; on one
    /// that hasn't, it is said that the search couldn't be run. Nothing
    /// at the path is said before any program is started.
    fn the_supervisor_answers_a_search(peer: &UnixStream, dir: &Path) {
        let kept = dir.join("jobs");
        let search = |nonce: &str, pattern: &str, path: &Path| {
            let asked = Ask::Search {
                nonce: nonce.to_owned(),
                pattern: pattern.to_owned(),
                path: path.to_str().unwrap().to_owned(),
                glob: Some(String::from("*.stdout")),
                ignore_case: true,
                literal: true,
            };
            ask(peer, &asked)
        };
        let said = search("search-1", "FED", &kept);
        if Path::new("/usr/bin/rg").exists() {
            let Say::Found { found, .. } = said else {
                unreachable!("{said:?} isn't what a search found");
            };
            let text = String::from_utf8(found.bytes).unwrap();
            assert_eq!(
                text,
                format!("{}:1:fed\n", kept.join("writer.stdout").display())
            );
            assert!(!found.more);
            let none = search("search-2", "no such words", &kept);
            assert!(
                matches!(&none, Say::Found { found, .. } if found.bytes.is_empty() && !found.more),
                "{none:?}"
            );
        } else {
            assert!(
                matches!(
                    said,
                    Say::NoSearch {
                        why: NoSearch::Failed,
                        ..
                    }
                ),
                "{said:?}"
            );
        }
        let absent = search("search-3", "fed", &kept.join("absent"));
        assert!(
            matches!(
                absent,
                Say::NoSearch {
                    why: NoSearch::NoSuchPath,
                    ..
                }
            ),
            "{absent:?}"
        );
    }

    /// The supervisor, under the filter, writes a file and makes an
    /// exact edit in it: it makes the directory the file is under, writes
    /// beside the file, gives what it wrote the file's name, keeps the
    /// mode of a file it replaces, and goes on. Whatever it asks of the
    /// kernel for that, the filter lets it ask: a supervisor the filter
    /// ended would answer nothing more.
    fn the_supervisor_writes_and_edits_a_file(peer: &UnixStream, dir: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("made/by/the/supervisor.txt");
        let named = path.to_str().unwrap().to_owned();
        let nonce = || String::from("change");
        let write = |bytes: &[u8], replace: bool| {
            let asked = Ask::Write {
                nonce: nonce(),
                path: named.clone(),
                bytes: bytes.to_vec(),
                replace,
            };
            ask(peer, &asked)
        };
        let edit = |old: &str, new: &str, all: bool| {
            let asked = Ask::Edit {
                nonce: nonce(),
                path: named.clone(),
                old: old.as_bytes().to_vec(),
                new: new.as_bytes().to_vec(),
                all,
            };
            ask(peer, &asked)
        };
        let written = |size: u64, replaced: bool| Say::Wrote {
            nonce: nonce(),
            wrote: Wrote { size, replaced },
        };
        let changed = |replaced: u32, line: u64, size: u64| Say::Edited {
            nonce: nonce(),
            edited: Edited {
                replaced,
                line,
                size,
            },
        };
        assert_eq!(write(b"one\ntwo\none\n", false), written(12, false));
        assert_eq!(std::fs::read(&path).unwrap(), b"one\ntwo\none\n");
        let there = Say::NoWrite {
            nonce: nonce(),
            why: NoWrite::Exists,
        };
        assert_eq!(write(b"again\n", false), there);
        let twice = Say::NoEdit {
            nonce: nonce(),
            why: NoEdit::Ambiguous {
                places: 2,
                lines: vec![1, 3],
            },
        };
        assert_eq!(edit("one", "1", false), twice);
        assert_eq!(edit("two", "2", false), changed(1, 2, 10));
        assert_eq!(edit("one", "1", true), changed(2, 1, 6));
        assert_eq!(std::fs::read(&path).unwrap(), b"1\n2\n1\n");
        // A file that is replaced keeps its mode.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(write(b"all new\n", true), written(8, true));
        assert_eq!(std::fs::read(&path).unwrap(), b"all new\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o750);
        // Nothing is left beside it, and it reads back as a page.
        let beside: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(beside, ["supervisor.txt"]);
        let asked = Ask::Page {
            nonce: String::from("page-made"),
            path: named.clone(),
            from: 1,
            lines: 5,
        };
        let Say::Page { page, .. } = ask(peer, &asked) else {
            unreachable!("what was written isn't a page");
        };
        assert_eq!(page.bytes, b"all new\n");
    }

    /// The supervisor, under the filter, hands back the pieces of a file
    /// in its workspace: it opens the workspace, opens the file beneath it
    /// through no link, looks at what it is, reads a piece from where it
    /// was asked, and looks again. Whatever it asks of the kernel for that,
    /// the filter lets it ask. A link and a step out of the workspace are
    /// refused, and a pipe isn't waited for.
    fn the_supervisor_hands_back_a_file_from_the_workspace(peer: &UnixStream, dir: &Path) {
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(workspace.join("out")).unwrap();
        let whole: Vec<u8> = (0..TAKE_BYTES + 3)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        std::fs::write(workspace.join("out/made.bin"), &whole).unwrap();
        std::os::unix::fs::symlink(dir.join("jobs/writer.stdout"), workspace.join("link")).unwrap();
        rustix::fs::mknodat(
            rustix::fs::CWD,
            workspace.join("pipe"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let take = |path: &str, at: u64| {
            let asked = Ask::Take {
                nonce: format!("take-{at}"),
                path: path.to_owned(),
                at,
            };
            ask(peer, &asked)
        };
        let mut taken = Vec::new();
        for at in [0, u64::try_from(TAKE_BYTES).unwrap()] {
            let said = take("/workspace/out/made.bin", at);
            let Say::Took { took, .. } = said else {
                unreachable!("{said:?} isn't a piece of a file");
            };
            took.check(at).unwrap();
            assert_eq!(took.size, u64::try_from(whole.len()).unwrap());
            taken.extend_from_slice(&took.bytes);
        }
        assert_eq!(taken, whole);
        for (path, why) in [
            ("/workspace/link", NoTake::Link),
            ("/workspace/../jobs/writer.stdout", NoTake::Outside),
            ("/workspace/pipe", NoTake::NotAFile),
            ("/workspace/out", NoTake::NotAFile),
            ("/workspace/absent", NoTake::NoSuchFile),
        ] {
            let said = take(path, 0);
            assert!(
                matches!(said, Say::NoTake { why: said_why, .. } if said_why == why),
                "{path}: {said:?}"
            );
        }
    }

    fn the_supervisor_ends_on_what_it_cannot_read() {
        let unnamed: &[u8] =
            br#"{"ask":"start","nonce":"n","job":"../j","argv":["true"],"dir":"/","stdin":""}"#;
        for request in [b"[".as_slice(), b"[\"start\",\"/bin/sh\"]", unnamed] {
            let dir = session("unread");
            let (supervisor, peer) = boot(&dir);
            assert_eq!(
                read_frame(&peer).unwrap(),
                hatchling_core::room::readiness().as_bytes()
            );
            write_frame(&peer, request).unwrap();
            assert!(read_frame(&peer).is_err());
            let status = supervisor.wait_deadline(Duration::from_secs(4)).unwrap();
            assert_eq!(hatchling_sys::child_exit_code(status), 1);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn the_supervisor_reaps_live_work_on_disconnect_or_bad_input() {
        for malformed in [false, true] {
            let dir = session("reaped");
            let (supervisor, peer) = boot(&dir);
            assert_eq!(
                read_frame(&peer).unwrap(),
                hatchling_core::room::readiness().as_bytes()
            );
            start(&peer, "sleeper", &["/bin/sleep", "60"], &dir, b"");
            let pid = supervisor.pid().get();
            let children =
                std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap();
            let child = Pid::from_raw(children.trim().parse().unwrap()).unwrap();
            let watched = pidfd_open(child, PidfdFlags::empty()).unwrap();

            if malformed {
                write_frame(&peer, b"[").unwrap();
            }
            drop(peer);
            let ended = supervisor.wait_deadline(Duration::from_secs(4));
            let adopted = waitpid(Some(child), WaitOptions::NOHANG);
            if matches!(adopted, Ok(None)) {
                // Clean up the exact adopted child before failing the proof.
                pidfd_send_signal(&watched, Signal::Kill).unwrap();
                let mut poll_child = [PollFd::new(&watched, PollFlags::IN)];
                assert_eq!(poll(&mut poll_child, 1000).unwrap(), 1);
                assert!(waitpid(Some(child), WaitOptions::NOHANG).unwrap().is_some());
            }
            assert!(
                matches!(adopted, Err(rustix::io::Errno::CHILD)),
                "the supervisor left its direct child for the test to reap: {adopted:?}"
            );
            assert_eq!(
                hatchling_sys::child_exit_code(ended.unwrap()),
                i32::from(malformed)
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
