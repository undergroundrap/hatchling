use super::*;

const LOCAL: &str = "http://localhost:11434/v1";
const HOSTED: &str = "https://openrouter.ai/api/v1";
const OTHER: &str = "https://api.openai.com/v1";

fn scheduler(name: &str) -> (SchedulerConfig, crate::api_auth::tests::Scratch) {
    let scratch = crate::api_auth::tests::scratch(&format!("background-reads-{name}"));
    let mut scheduler = SchedulerConfig::disabled();
    scheduler.root = scratch.0.join("schedules");
    scheduler.model_endpoint = Some(String::from(HOSTED));
    (scheduler, scratch)
}

/// #806: a run on a hosted server is given what went to that server alone;
/// one on this machine, anything; one with no server, nothing.
#[test]
fn a_background_run_is_given_what_went_to_its_own_server() {
    let (scheduler, _scratch) = scheduler("own");
    let read = |endpoint| {
        let reader = Reader::at(&scheduler, endpoint);
        [
            "openrouter.ai:443",
            "api.openai.com:443",
            "localhost:11434",
            "",
        ]
        .map(|went_to| reader.may_read(went_to))
    };
    assert_eq!(read(Some(HOSTED)), [true, false, false, false]);
    assert_eq!(read(Some(OTHER)), [false, true, false, false]);
    assert_eq!(read(Some(LOCAL)), [true; 4]);
    assert_eq!(read(None), [false; 4]);
    // Plain HTTP elsewhere isn't a server Hatchling calls.
    assert_eq!(read(Some("http://openrouter.ai/v1")), [false; 4]);
    let elsewhere = |endpoint| {
        Reader::at(&scheduler, Some(endpoint))
            .elsewhere()
            .map(str::to_owned)
    };
    assert_eq!(elsewhere(HOSTED).as_deref(), Some("openrouter.ai:443"));
    assert_eq!(elsewhere(LOCAL), None);
}

/// The owner allows a server any message, and takes it back: that server
/// alone, and only one of the install's.
#[test]
fn the_owner_allows_a_server_any_message() {
    let (scheduler, _scratch) = scheduler("allowed");
    let reader = || Reader::at(&scheduler, Some(HOSTED));
    assert!(!reader().allowed());
    set(&scheduler, "openrouter.ai:443", true).unwrap();
    assert!(reader().allowed());
    assert!(reader().may_read("localhost:11434") && reader().may_read(""));
    assert!(!Reader::at(&scheduler, Some(OTHER)).may_read("localhost:11434"));
    let refused = set(&scheduler, "api.openai.com:443", true).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    // One no longer the install's can still be taken back.
    set(&scheduler, "api.openai.com:443", false).unwrap();
    assert!(reader().allowed(), "another's isn't this one's");
    set(&scheduler, "openrouter.ai:443", false).unwrap();
    assert!(!reader().allowed() && !reader().may_read("localhost:11434"));
}

/// With nowhere to keep it, or a file that doesn't read, nothing is
/// allowed.
#[test]
fn what_cant_be_read_allows_nothing() {
    let (mut scheduler, _scratch) = scheduler("unread");
    set(&scheduler, "openrouter.ai:443", true).unwrap();
    let file = scheduler.owner_dir().join(READS_FILE);
    let whole = std::fs::read(&file).unwrap();
    let allowed = |scheduler: &SchedulerConfig| Reader::at(scheduler, Some(HOSTED)).allowed();
    for broken in [
        b"{".to_vec(),
        br#"{"servers": ["openrouter.ai:443"], "more": 1}"#.to_vec(),
        [whole.clone(), vec![b' '; 16 * 1024]].concat(),
    ] {
        std::fs::write(&file, broken).unwrap();
        assert!(!allowed(&scheduler));
    }
    std::fs::write(
        &file,
        [whole.clone(), vec![b' '; 16 * 1024 - whole.len()]].concat(),
    )
    .unwrap();
    assert!(allowed(&scheduler), "as long as it may be");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(!allowed(&scheduler));
    scheduler.root = std::path::PathBuf::new();
    assert!(!allowed(&scheduler));
    let refused = set(&scheduler, "openrouter.ai:443", true).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
}
