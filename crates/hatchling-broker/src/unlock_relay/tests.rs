use std::io::{Read as _, Seek as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use hatchling_vault::MasterKey;
use zeroize::Zeroizing;

use super::*;
use crate::doctor::CellLimits;

/// With no key plugged in, `unlock` told the owner of a vault an
/// authenticator app protects to plug one in. It names each thing that
/// might open the vault without one.
#[test]
fn with_no_key_plugged_in_unlock_names_what_else_opens_the_vault() {
    assert!(
        NO_KEY_PLUGGED.contains("your authenticator app's, or a backup code")
            && NO_KEY_PLUGGED.contains("To use a security key, plug it in"),
        "{NO_KEY_PLUGGED}"
    );
}

/// In WSL with no key attached (#894), `unlock` says so, and offers no
/// code first: what's asked next says how to attach it.
#[test]
fn in_wsl_unlock_says_the_key_isnt_attached() {
    assert!(NO_KEY_ATTACHED.starts_with("No security key is attached to WSL."));
    assert!(NO_KEY_ATTACHED.contains("says next how to attach it"));
    assert!(!NO_KEY_ATTACHED.contains("backup code"));
    assert!(
        !NO_KEY_PLUGGED.contains("WSL"),
        "outside WSL, nothing of it"
    );
    assert_eq!(first_said(0, true), NO_KEY_ATTACHED);
    assert_eq!(first_said(0, false), NO_KEY_PLUGGED);
    for wsl in [true, false] {
        assert_eq!(first_said(1, wsl), "It'll say when to touch your key.");
    }
}

/// Where nothing waits to be unlocked, `unlock` fails, whoever runs it:
/// another user is told it's root's, and root that nothing is waiting.
#[test]
fn unlock_fails_where_nothing_waits_to_be_unlocked() {
    let dir = scratch("nothing-waiting");
    let root = dir.join("vault");
    let vault = VaultConfig {
        key_file: VaultConfig::default_key_file(&root),
        root,
    };
    assert_eq!(unlock_main("hatchling-broker", &vault), ExitCode::FAILURE);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Before it asks for anything, `unlock` says nothing of a cgroup with
/// nothing wrong, says one line and goes on when a controller was given
/// back, and stops with what is wrong, and the fix, when it wasn't.
#[test]
fn unlock_says_what_became_of_the_cells_cgroup() {
    assert_eq!(limits_told("hatchling-broker", CellLimits::Fine), Ok(None));
    assert_eq!(
        limits_told("hatchling-broker", CellLimits::Restored(vec!["cpu"])),
        Ok(Some(String::from(
            "hatchling-broker unlock: the service's cgroup had lost its cpu controller, and has it back."
        )))
    );
    assert_eq!(
        limits_told("hb", CellLimits::Restored(vec!["memory", "cpu"])),
        Ok(Some(String::from(
            "hb unlock: the service's cgroup had lost its memory, cpu controller, and has it back."
        )))
    );
    assert_eq!(
        limits_told(
            "hatchling-broker",
            CellLimits::Problem(String::from("it is short"), "Do this.")
        ),
        Err(String::from(
            "hatchling-broker unlock: not asking for your key yet: it is short. Do this."
        ))
    );
}

/// What's found while `unlock` waits for the owner, over as many looks as
/// `finds` has. The last of them is found again by any look after it.
fn found_over(finds: &[CellLimits]) -> CellLimits {
    let (looked, seen) = std::sync::mpsc::channel();
    let looks = finds.len();
    let finds = finds.to_vec();
    let at = std::sync::atomic::AtomicUsize::new(0);
    let look = move || {
        let _ = looked.send(());
        let now = at.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        finds.get(now).or_else(|| finds.last()).unwrap().clone()
    };
    // One look more than `finds` has begins once the last of them is noted.
    let (went, found) = kept_right(look, (SOON, SOON), || {
        for _ in 0..=looks {
            seen.recv_timeout(Duration::from_secs(20)).unwrap();
        }
        "opened"
    });
    assert_eq!(went, "opened");
    found
}

const SOON: Duration = Duration::from_millis(1);

fn back() -> CellLimits {
    CellLimits::Restored(vec!["cpu"])
}

fn short() -> CellLimits {
    CellLimits::Problem(String::from("it is short"), "Do this.")
}

/// A controller that goes while the owner types their PIN or touches their key
/// is given back then (#1573). What was last found counts: one that went
/// for good isn't said to be back, nor one that's back to be gone.
#[test]
fn a_controller_lost_while_the_owner_is_asked_is_given_back() {
    use CellLimits::Fine;
    assert_eq!(found_over(&[Fine, Fine]), Fine);
    assert_eq!(found_over(&[back(), Fine, Fine]), back());
    assert_eq!(found_over(&[Fine, Fine, back()]), back());
    assert_eq!(found_over(&[back(), Fine, short()]), short());
    assert_eq!(found_over(&[short(), back()]), back());
    assert_eq!(found_over(&[Fine, short(), Fine]), Fine);
}

/// After a look that found what it can't put right, the next is a longer
/// pause away: each has systemd read its settings again.
#[test]
fn what_cant_be_put_right_is_tried_again_less_often() {
    let never = Duration::from_secs(600);
    for (found, pauses) in [(short(), (SOON, never)), (CellLimits::Fine, (never, SOON))] {
        let (looked, seen) = std::sync::mpsc::channel();
        let look = move || {
            let _ = looked.send(());
            found.clone()
        };
        let (again, _) = kept_right(look, pauses, || {
            seen.recv_timeout(Duration::from_secs(20)).unwrap();
            seen.recv_timeout(Duration::from_millis(200))
        });
        assert!(again.is_err(), "{pauses:?}");
    }
}

/// The looking ends with the wait, also with one that broke off, and `unlock`
/// doesn't wait for a look that's still busy.
#[test]
fn the_looking_ends_with_the_wait_and_never_holds_it_up() {
    let (looked, looks) = std::sync::mpsc::channel();
    let ended = |looks: &std::sync::mpsc::Receiver<()>| {
        let begun = std::time::Instant::now();
        while begun.elapsed() < Duration::from_secs(20) {
            if let Err(why) = looks.recv_timeout(Duration::from_secs(20)) {
                return why == std::sync::mpsc::RecvTimeoutError::Disconnected;
            }
        }
        false
    };
    let look = move || {
        std::thread::sleep(SOON);
        let _ = looked.send(());
        CellLimits::Fine
    };
    let broke = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        kept_right(look, (SOON, SOON), || {
            std::panic::resume_unwind(Box::new("broke off"))
        })
    }));
    assert!(broke.is_err());
    assert!(ended(&looks), "it looks on");

    let (busy, held) = std::sync::mpsc::channel::<()>();
    let look = move || {
        let _ = held.recv_timeout(Duration::from_secs(60));
        back()
    };
    let begun = std::time::Instant::now();
    assert_eq!(kept_right(look, (SOON, SOON), || 7), (7, CellLimits::Fine));
    assert!(begun.elapsed() < Duration::from_secs(30), "held up");
    drop(busy);
}

/// At its end `unlock` says that a controller is back, and of one that isn't
/// only where the service stopped.
#[test]
fn unlock_says_at_its_end_what_was_found_meanwhile() {
    let refused = Err(String::from("wrong PIN"));
    for went in [Ok(true), Ok(false), refused.clone()] {
        assert_eq!(limits_after("hb", CellLimits::Fine, &went), None);
        assert_eq!(
            limits_after("hb", back(), &went).unwrap(),
            "hb unlock: the service's cgroup had lost its cpu controller, and has it back."
        );
    }
    assert_eq!(limits_after("hb", short(), &Ok(true)), None);
    assert_eq!(limits_after("hb", short(), &refused), None);
    assert_eq!(
        limits_after("hb", short(), &Ok(false)).unwrap(),
        "hb unlock: it is short. Do this."
    );
}

/// `unlock` has the cgroup put right for as long as it asks, and until the
/// service is seen to have stayed up.
#[test]
fn unlock_keeps_the_cgroup_right_while_it_asks() {
    let shipped = crate::test_source::shipped(include_str!("../unlock_relay.rs"));
    let words: Vec<&str> = shipped.split_whitespace().collect();
    assert!(words.join(" ").contains(
        "kept_right(put_right, LOOKS, || { operate(&stream, &keys, &mut terminal_answer).map(|()| { std::thread::sleep(SETTLE); !service || service_running() }) })"
    ));
}

/// "Unlocked" is said only of a service still running.
#[test]
fn unlocked_is_said_only_of_a_running_service() {
    assert!(unlocked_said(true).starts_with("Unlocked"));
    assert!(!unlocked_said(false).starts_with("Unlocked"));
    assert!(unlocked_said(false).contains("doctor"));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hatchling-unlock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A connected pair whose reads give up after ten seconds: a side that
/// goes quiet fails the test, rather than hanging it.
fn pair() -> (UnixStream, UnixStream) {
    let (one, other) = UnixStream::pair().unwrap();
    for end in [&one, &other] {
        end.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    }
    (one, other)
}

/// What the operator's side heard: each question, and whether it was a
/// secret one.
type Heard = Vec<(String, bool)>;

/// The operator's side on its own thread: `answers` given in turn.
fn operator(
    stream: UnixStream,
    answers: Vec<&'static str>,
) -> std::thread::JoinHandle<(Result<(), String>, Heard)> {
    // A keeper that goes quiet fails the test, rather than hanging it.
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    std::thread::spawn(move || {
        let mut heard = Vec::new();
        let mut answers = answers.into_iter();
        let result = operate(&stream, &[], &mut |prompt, secret| {
            heard.push((prompt.to_owned(), secret));
            Ok(Zeroizing::new(
                answers.next().unwrap_or_default().to_owned(),
            ))
        });
        (result, heard)
    })
}

/// A try that takes the keys, asks for a code, and opens with `good`.
fn code_try(good: &'static str) -> impl FnMut(&UnixStream) -> Result<MasterKey, Error> {
    move |stream| {
        let keys = take_keys(stream)?;
        assert!(keys.is_empty());
        let code = relay(stream, "Current code:", false)?;
        if code.as_str() == good {
            Ok(MasterKey::generate().unwrap())
        } else {
            Err(Error::Usage {
                reason: String::from("that code did not match"),
            })
        }
    }
}

#[test]
fn a_try_that_fails_is_told_why_and_the_next_one_unlocks() {
    let dir = scratch("tries");
    let path = dir.join("unlock.sock");
    let listener = listen(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let me = hatchling_sys::euid();
    let waiting = std::thread::spawn(move || {
        let mut tried = code_try("123456");
        wait(&listener, me, &mut |stream| {
            assert_eq!(stream.read_timeout().unwrap(), Some(ANSWER_WAIT));
            tried(stream)
        })
    });

    let wrong = operator(UnixStream::connect(&path).unwrap(), vec!["000000"]);
    let (result, heard) = wrong.join().unwrap();
    assert_eq!(result, Err(String::from("that code did not match")));
    assert_eq!(heard, vec![(String::from("Current code:"), false)]);

    let right = operator(UnixStream::connect(&path).unwrap(), vec!["123456"]);
    assert_eq!(right.join().unwrap().0, Ok(()));
    assert!(waiting.join().unwrap().is_ok(), "the keeper carries on");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A try whose operator says nothing is given up on at its wait, told
/// so, and the next one unlocks; the operator's side waits past the
/// keeper's own wait for its next word, then says it stopped answering
/// (#1226). Milliseconds stand for their minutes.
#[test]
fn a_quiet_side_of_an_unlock_is_given_up_on_at_its_wait() {
    assert_eq!(ANSWER_WAIT, Duration::from_secs(300));
    assert_eq!(OPERATOR_WAIT, Duration::from_secs(600));
    let dir = scratch("quiet");
    let path = dir.join("unlock.sock");
    let listener = listen(&path).unwrap();
    let me = hatchling_sys::euid();
    let waiting = std::thread::spawn(move || {
        wait_answering(
            &listener,
            me,
            &mut code_try("123456"),
            Duration::from_millis(300),
        )
    });
    let started = std::time::Instant::now();
    let quiet = reach(&path).unwrap();
    assert_eq!(quiet.read_timeout().unwrap(), Some(OPERATOR_WAIT));
    quiet
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let told: ToOperator = serde_json::from_slice(&read_frame(&quiet).unwrap()).unwrap();
    assert!(matches!(told, ToOperator::Failed { .. }), "{told:?}");
    // A socket's wait counts in the kernel's ticks, and can end a little early.
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert!(started.elapsed() < Duration::from_secs(8), "at its wait");
    let right = operator(reach(&path).unwrap(), vec!["123456"]);
    assert_eq!(right.join().unwrap().0, Ok(()));
    assert!(waiting.join().unwrap().is_ok(), "the keeper carries on");
    // The operator's side, its keeper quiet past its wait.
    let (_keeper, operator_end) = pair();
    operator_end
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let said = operate(&operator_end, &[], &mut |_, _| {
        Ok(Zeroizing::new(String::new()))
    });
    assert!(
        said.as_ref()
            .is_err_and(|why| why.starts_with("Hatchling stopped answering")),
        "{said:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_socket_left_by_an_earlier_start_is_replaced_and_only_its_being_there_shows() {
    let dir = scratch("stale");
    let path = dir.join("fresh").join("unlock.sock");
    let first = listen(&path).unwrap();
    drop(first);
    assert!(path.exists(), "a socket outlives its listener");
    let again = listen(&path).unwrap();
    let mode = std::fs::metadata(dir.join("fresh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o711);
    drop(again);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The socket is 0600, and only a stale socket is replaced: a file or a
/// link at its path stops the wait, and is left as it was.
#[test]
fn only_a_socket_is_replaced_and_it_is_the_owners_alone() {
    let dir = scratch("not-a-socket");
    let path = dir.join("fresh").join("unlock.sock");
    drop(listen(&path).unwrap());
    let mode = |path: &Path| {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&path), 0o600);
    std::fs::remove_file(&path).unwrap();

    std::fs::write(&path, b"kept").unwrap();
    assert!(listen(&path).is_err(), "a file was replaced");
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");
    std::fs::remove_file(&path).unwrap();

    let target = dir.join("target");
    std::fs::write(&target, b"untouched").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(listen(&path).is_err(), "a link was replaced");
    assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
    assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The waiting socket's directory is opened, not looked up: with a link in
/// its place, what it points at keeps its mode.
#[test]
fn the_sockets_directory_is_never_reached_through_a_link() {
    let dir = scratch("linked-dir");
    let target = dir.join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    let linked = dir.join("linked");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    assert!(listen(&linked.join("unlock.sock")).is_err());
    let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_allowed_user_is_admitted_and_another_is_told() {
    let (keeper, operator) = pair();
    let me = hatchling_sys::euid();
    assert!(admitted(&keeper, me));
    assert!(!admitted(&keeper, me.wrapping_add(1)));
    let told: ToOperator = serde_json::from_slice(&read_frame(&operator).unwrap()).unwrap();
    assert_eq!(
        told,
        ToOperator::Failed {
            reason: String::from("only root may unlock the vault: run it with sudo")
        }
    );
}

#[test]
fn the_pin_is_asked_as_a_secret_and_answers_go_back_in_turn() {
    let (keeper, operator_end) = pair();
    let asking = operator(operator_end, vec!["1234", "yes"]);
    assert!(take_keys(&keeper).unwrap().is_empty());
    assert_eq!(
        relay(&keeper, crate::vault_keyring::PIN_PROMPT, true)
            .unwrap()
            .as_str(),
        "1234"
    );
    assert_eq!(relay(&keeper, "Go on?", false).unwrap().as_str(), "yes");
    tell(&keeper, &ToOperator::Unlocked).unwrap();
    let (result, heard) = asking.join().unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(
        heard,
        vec![
            (String::from(crate::vault_keyring::PIN_PROMPT), true),
            (String::from("Go on?"), false)
        ]
    );
}

#[test]
fn a_key_passed_arrives_open_under_its_node() {
    let (keeper, operator_end) = pair();
    let dir = scratch("keys");
    let mut file = File::options()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(dir.join("key"))
        .unwrap();
    file.write_all(b"a key").unwrap();
    file.rewind().unwrap();
    let keys = vec![(String::from("hidraw3"), file)];
    let sending = std::thread::spawn(move || {
        let frame = serde_json::to_vec(&ToKeeper::Keys {
            nodes: vec![String::from("hidraw3")],
        })
        .unwrap();
        write_frame(&operator_end, &frame).unwrap();
        for (_, key) in &keys {
            hatchling_sys::net::send_fd(operator_end.as_fd(), key.as_fd()).unwrap();
        }
    });
    let taken = take_keys(&keeper).unwrap();
    sending.join().unwrap();
    assert_eq!(taken.len(), 1);
    let (node, mut key) = taken.into_iter().next().unwrap();
    assert_eq!(node, "hidraw3");
    let mut read = String::new();
    key.read_to_string(&mut read).unwrap();
    assert_eq!(read, "a key");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keys_that_arent_ones_are_refused_before_any_is_taken() {
    let too_many: Vec<String> = (0..=MAX_KEYS).map(|n| format!("hidraw{n}")).collect();
    for nodes in [
        vec![String::from("../hidraw0")],
        vec![String::from("hidraw")],
        vec![String::from("hidraw12345")],
        vec![String::from("sda")],
        too_many,
    ] {
        let (keeper, operator_end) = pair();
        let frame = serde_json::to_vec(&ToKeeper::Keys {
            nodes: nodes.clone(),
        })
        .unwrap();
        write_frame(&operator_end, &frame).unwrap();
        // A descriptor for each, as a command would pass them: refused for
        // the names, not for keys that never came.
        let stand_in = File::open("/dev/null").unwrap();
        for _ in &nodes {
            hatchling_sys::net::send_fd(operator_end.as_fd(), stand_in.as_fd()).unwrap();
        }
        assert!(
            matches!(take_keys(&keeper), Err(Error::Keeper { .. })),
            "{nodes:?}"
        );
    }
    // The same, named as keys are, are taken.
    let (keeper, operator_end) = pair();
    let nodes: Vec<String> = (0..MAX_KEYS).map(|n| format!("hidraw{n}")).collect();
    let frame = serde_json::to_vec(&ToKeeper::Keys { nodes }).unwrap();
    write_frame(&operator_end, &frame).unwrap();
    let stand_in = File::open("/dev/null").unwrap();
    for _ in 0..MAX_KEYS {
        hatchling_sys::net::send_fd(operator_end.as_fd(), stand_in.as_fd()).unwrap();
    }
    assert_eq!(take_keys(&keeper).unwrap().len(), MAX_KEYS);
    // Something else first is no try.
    let (keeper, operator_end) = pair();
    let answer = serde_json::to_vec(&ToKeeper::Answer {
        text: Concealed::new(String::from("x")),
    })
    .unwrap();
    write_frame(&operator_end, &answer).unwrap();
    assert!(matches!(take_keys(&keeper), Err(Error::Keeper { .. })));
}

#[test]
fn what_stopped_a_try_is_said_plainly() {
    let said = |source| plainly(&Error::Vault { source });
    assert_eq!(
        said(hatchling_vault::Error::Authenticator {
            reason: String::from("the PIN is wrong: 7 tries left before the key locks itself")
        }),
        "the PIN is wrong: 7 tries left before the key locks itself"
    );
    assert!(said(hatchling_vault::Error::RotationUnfinished).contains("vault-keyring setup"));
    assert_eq!(
        plainly(&Error::Usage {
            reason: String::from("stopped")
        }),
        "stopped"
    );
    assert!(said(hatchling_vault::Error::UnlockFailed).contains("vault"));
}

#[test]
fn a_node_is_hidraw_and_a_number() {
    for node in ["hidraw0", "hidraw12", "hidraw9999"] {
        assert!(valid_node(node), "{node}");
    }
    for node in [
        "hidraw",
        "hidraw10000",
        "hidraw1a",
        "Hidraw1",
        "/dev/hidraw0",
        "hidraw-1",
        "",
    ] {
        assert!(!valid_node(node), "{node}");
    }
}

/// An answer's frame reads back as the answer, and however many of its
/// characters JSON escapes, it's made in the one buffer it started in.
#[test]
fn an_answers_frame_never_grows_its_buffer() {
    for text in [
        "1234",
        "",
        "\"\\\u{1}".repeat(40).as_str(),
        "x".repeat(256).as_str(),
    ] {
        let frame = answer_frame(text).unwrap();
        assert_eq!(
            frame.capacity(),
            text.len().saturating_mul(6).saturating_add(64),
            "it grew"
        );
        let Ok(ToKeeper::Answer { text: read }) = serde_json::from_slice(&frame) else {
            unreachable!("not an answer");
        };
        assert_eq!(read.expose(), text);
    }
}

#[test]
fn an_answer_too_long_or_not_an_answer_ends_the_try() {
    for reply in [
        serde_json::to_vec(&ToKeeper::Answer {
            text: Concealed::new("9".repeat(MAX_ANSWER + 1)),
        })
        .unwrap(),
        serde_json::to_vec(&ToKeeper::Keys { nodes: Vec::new() }).unwrap(),
        b"{\"kind\":\"answer\",\"text\":\"1\",\"more\":1}".to_vec(),
    ] {
        let (keeper, operator_end) = pair();
        let answering = std::thread::spawn(move || {
            let _ = read_frame(&operator_end).unwrap();
            write_frame(&operator_end, &reply).unwrap();
        });
        assert!(matches!(
            relay(&keeper, "Code:", false),
            Err(Error::Keeper { .. })
        ));
        answering.join().unwrap();
    }
    let (keeper, operator_end) = pair();
    let answering = std::thread::spawn(move || {
        let _ = read_frame(&operator_end).unwrap();
        write_frame(
            &operator_end,
            &serde_json::to_vec(&ToKeeper::Answer {
                text: Concealed::new("9".repeat(MAX_ANSWER)),
            })
            .unwrap(),
        )
        .unwrap();
    });
    assert_eq!(relay(&keeper, "Code:", false).unwrap().len(), MAX_ANSWER);
    answering.join().unwrap();
}

#[test]
fn the_operators_side_stops_on_what_it_doesnt_read_or_a_keeper_gone() {
    let (keeper, operator_end) = pair();
    let speaking = std::thread::spawn(move || {
        let _ = read_frame(&keeper).unwrap();
        write_frame(&keeper, b"{\"kind\":\"shout\"}").unwrap();
    });
    let result = operate(&operator_end, &[], &mut |_, _| {
        Ok(Zeroizing::new(String::new()))
    });
    assert_eq!(
        result,
        Err(String::from(
            "Hatchling said something this command doesn't read"
        ))
    );
    speaking.join().unwrap();
    let (keeper, operator_end) = pair();
    drop(keeper);
    assert!(
        operate(&operator_end, &[], &mut |_, _| Ok(Zeroizing::new(
            String::new()
        )))
        .is_err_and(|why| why.starts_with("Hatchling stopped answering"))
    );
}

#[test]
fn a_keeper_gone_after_a_question_says_it_gave_up_waiting() {
    let (keeper, operator_end) = pair();
    let asking = std::thread::spawn(move || {
        tell(
            &keeper,
            &ToOperator::Ask {
                prompt: String::from("PIN"),
                secret: true,
            },
        )
        .unwrap();
        // Takes the answer, and goes, as a wait that ran out does.
        let keys = read_frame(&keeper).unwrap();
        assert!(!keys.is_empty());
        let answer = read_frame(&keeper).unwrap();
        assert!(!answer.is_empty());
    });
    let said = operate(&operator_end, &[], &mut |_, _| {
        Ok(Zeroizing::new(String::from("1234")))
    });
    asking.join().unwrap();
    assert_eq!(
        said,
        Err(String::from(
            "Hatchling stopped waiting: it gives each question 5 minutes. Nothing has changed"
        ))
    );
}

#[test]
fn a_vault_with_no_keyring_needs_nobody() {
    assert!(!needs_a_person(&KeyringConfig::default()));
    let missing = KeyringConfig {
        keyring: Some(PathBuf::from("/nonexistent/hatchling/keyring")),
        ..KeyringConfig::default()
    };
    assert!(!needs_a_person(&missing));
}

#[test]
fn the_socket_is_beside_the_vault_in_a_directory_of_its_own() {
    let vault = VaultConfig {
        root: PathBuf::from("/var/lib/hatchling/vault"),
        key_file: PathBuf::from("/var/lib/hatchling/vault.key/key"),
    };
    assert_eq!(
        unlock_dir(&vault),
        PathBuf::from("/var/lib/hatchling/vault.unlock")
    );
    assert_eq!(
        socket_path(&vault),
        PathBuf::from("/var/lib/hatchling/vault.unlock/unlock.sock")
    );
}

/// What a listener that nobody admits does with a try: tells it, and
/// waits on.
#[test]
fn a_refused_peer_never_reaches_the_unlock() {
    let dir = scratch("refused");
    let path = dir.join("unlock.sock");
    let listener: UnixListener = listen(&path).unwrap();
    let nobody = hatchling_sys::euid().wrapping_add(1);
    std::thread::spawn(move || {
        let _ = wait(&listener, nobody, &mut |_| {
            Err(Error::Usage {
                reason: String::from("a refused peer reached the unlock"),
            })
        });
    });
    let (result, heard) = operator(UnixStream::connect(&path).unwrap(), vec![])
        .join()
        .unwrap();
    assert_eq!(
        result,
        Err(String::from(
            "only root may unlock the vault: run it with sudo"
        ))
    );
    assert!(heard.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `unlock` says so before it asks for a key when Windows will close this
/// Linux with the window (#1575), and says nothing where something holds it,
/// where that can't be told, or outside WSL.
#[test]
fn an_unlock_that_wont_last_is_said_before_it_asks() {
    for keeps in [None, Some(false), Some(true)] {
        for held in [Held::NotWsl, Held::Unseen, Held::Open] {
            assert_eq!(held_said(false, keeps, held), None, "{keeps:?} {held:?}");
            assert_eq!(held_said(true, keeps, held), None, "{keeps:?} {held:?}");
        }
        let by_hand = held_said(false, keeps, Held::WindowOnly).unwrap();
        assert!(
            by_hand.starts_with("nothing but this window keeps this Linux open")
                && by_hand.contains("locked again. To keep it running"),
            "{by_hand}"
        );
    }
    let kept = held_said(true, Some(true), Held::WindowOnly).unwrap();
    assert!(kept.contains("from the Start menu"), "{kept}");
    // The Start menu holds nothing for an owner who left that off.
    for off in [None, Some(false)] {
        let said = held_said(true, off, Held::WindowOnly).unwrap();
        assert!(
            said.contains("Run Hatchling Setup again") && !said.contains("Start menu"),
            "{said}"
        );
    }
}

/// It looks again only where the Start menu starts what holds this Linux just
/// before, and says nothing once that is there.
#[test]
fn an_unlock_that_wont_last_is_looked_at_again_after_the_start_menu() {
    for (windows, keeps, times) in [
        (true, Some(true), 11),
        (true, Some(false), 1),
        (true, None, 1),
        (false, Some(true), 1),
        (false, None, 1),
    ] {
        let mut looked = 0;
        let look = || {
            looked += 1;
            Held::WindowOnly
        };
        let said = held_said_once_settled(windows, keeps, look, Duration::ZERO);
        assert!(said.is_some(), "{windows} {keeps:?}");
        assert_eq!(looked, times, "{windows} {keeps:?}");
    }
    let mut found = [Held::WindowOnly, Held::WindowOnly, Held::Open].into_iter();
    let look = || found.next().unwrap();
    let said = held_said_once_settled(true, Some(true), look, Duration::ZERO);
    assert_eq!(said, None);
}

/// `unlock` asks in its own terminal, and answers the keeper with what was
/// typed there; a try that was stopped is said in plain words. A process of
/// its own asks, since it's that process's stdin that's read.
#[test]
fn what_the_keeper_asks_is_answered_from_this_terminal() {
    const ASKED: &str = "HATCHLING_TEST_UNLOCK_ASKED";
    if let Some(secret) = std::env::var_os(ASKED) {
        let answer = terminal_answer("Your code?", secret == "secret");
        let said = answer.map_or_else(|refused| refused, |typed| typed.as_str().to_owned());
        let mut out = std::io::stdout();
        writeln!(out, "answered: {said}").unwrap();
        return;
    }
    for (secret, typed, answered) in [
        ("shown", &b"482913\n"[..], "answered: 482913"),
        ("secret", b"correct horse\n", "answered: correct horse"),
        ("shown", b"\xff\n", "stream did not contain valid UTF-8"),
    ] {
        let mut asking = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "unlock_relay::tests::what_the_keeper_asks_is_answered_from_this_terminal",
                "--exact",
                "--nocapture",
            ])
            .env(ASKED, secret)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Dropped once written: past the answer there's nothing to wait for.
        asking.stdin.take().unwrap().write_all(typed).unwrap();
        let output = asking.wait_with_output().unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(said.contains(answered), "{typed:?}: {said}");
        let asked = String::from_utf8(output.stderr).unwrap();
        assert!(asked.contains("Your code?"), "{asked}");
    }
}
