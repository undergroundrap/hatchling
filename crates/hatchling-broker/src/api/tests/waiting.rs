//! What waits for the owner's yes (#1525), as the app hears of it at a start.

use hatchling_core::ui::FileHeldState;
use hatchling_vault::fault::{Step, fail_no_more, fail_nth};

use super::*;
use crate::waiting_files::{LetGo, NewFile, WaitingFiles};

/// The threat: an owner who's never asked again about a file that waits, or
/// never told how one ended, as Hatchling was started anew. Before anyone is
/// let in, one that waits is asked about again, and one whose no was cut short
/// is told as gone, in the chat and in Activity.
#[test]
fn what_waits_is_on_the_stream_before_anyone_is_let_in() {
    let dir = scratch("waits-first");
    let mut config = config_in(&dir);
    config.scheduler.library = dir.0.join("library");
    let config: &'static Config = Box::leak(Box::new(config));
    let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
    let skills: &'static Skills =
        Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
    // No other test's: what is known of a file in memory goes by its id.
    let id = |n: u64| format!("file-{:032x}{n:032x}", 0x1525_a915);
    let waiting = WaitingFiles::of(config, key).unwrap();
    for n in [1, 2] {
        let new = NewFile {
            id: &id(n),
            name: "bank key.txt",
            stem: "bank_key.txt",
            bytes: b"the bank's key",
            is_name_clear: true,
        };
        let kept = waiting.keep(&new, 100, &mut |_| Ok(()), &mut |_| ());
        assert!(kept.unwrap().is_ok());
    }
    fail_nth(Step::Remove, 0);
    let cut_short = waiting.let_go(&id(2), &mut |_| Ok(()));
    assert!(fail_no_more());
    assert_eq!(cut_short, Ok(LetGo::NotYet));

    let api_socket = socket_path("waits-first-api");
    let _ = std::fs::remove_file(api_socket.as_path());
    let guard = TestSocket::new(api_socket.as_path().to_string_lossy());
    let settings = ApiConfig {
        socket: Some(api_socket.clone()),
        ui_socket: None,
        grants: BTreeSet::new(),
    };
    let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
    let client = UnixStream::connect(api_socket.as_path()).unwrap();
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    write(&client, &hello(None));
    std::thread::spawn(move || api.serve(config, key, skills, None, None));
    assert!(matches!(read(&client), UiResponse::Welcome { .. }));
    let (mut held, mut lines) = (Vec::new(), 0);
    for event in api.bus().after(None) {
        if let UiEventBody::FileHeld(file) = event.body {
            held.push((file.message_id, file.state));
        } else if let UiEventBody::Activity { event, .. } = event.body {
            lines += usize::from(matches!(event.kind, SubagentEvent::FileIn { .. }));
        }
    }
    let expected = [(id(2), FileHeldState::LetGo), (id(1), FileHeldState::Waits)];
    assert_eq!((held, lines), (expected.to_vec(), 1));
    drop(guard);
    drop(dir);
}
