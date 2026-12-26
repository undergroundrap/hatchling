use super::*;

/// What every chat shares: its refusals are the owner's file, wherever it is.
fn shared() -> Place<'static> {
    Place::shared(Path::new(""))
}

fn scheduler(name: &str) -> (SchedulerConfig, crate::api_auth::tests::Scratch) {
    let scratch = crate::api_auth::tests::scratch(&format!("memory-refused-{name}"));
    let mut scheduler = SchedulerConfig::disabled();
    scheduler.root = scratch.0.join("schedules");
    (scheduler, scratch)
}

fn kept(scheduler: &SchedulerConfig) -> Vec<String> {
    read(&scheduler.owner_dir()).unwrap().digests
}

#[test]
fn words_are_refused_whatever_their_spacing_or_case() {
    assert_eq!(digest("Pepper is a cat."), digest("  pepper  IS a\ncat. "));
    assert_ne!(digest("Pepper is a cat."), digest("Pepper is a dog."));
    assert_eq!(digest("abc").len(), 64);
}

#[test]
fn a_refusal_is_kept_across_restarts_and_never_as_words() {
    let (scheduler, _scratch) = scheduler("kept");
    assert!(
        !refused(&scheduler, shared(), "Pepper is a cat."),
        "nothing yet"
    );
    refuse(&scheduler, shared(), "Pepper is a cat.").unwrap();
    refuse(&scheduler, shared(), "pepper is a  cat.").unwrap();
    // A fresh read, as a restarted broker's.
    assert!(refused(&scheduler, shared(), "Pepper is a cat."));
    assert!(!refused(&scheduler, shared(), "Pepper is a dog."));
    assert_eq!(kept(&scheduler), [digest("Pepper is a cat.")], "once");
    let written = std::fs::read_to_string(scheduler.owner_dir().join(REFUSED_FILE)).unwrap();
    assert!(!written.to_lowercase().contains("pepper"), "{written}");
}

#[test]
fn refusals_are_bounded_the_oldest_let_go() {
    let (scheduler, _scratch) = scheduler("bounded");
    for at in 0..MAX_REFUSED {
        refuse(&scheduler, shared(), &format!("Memory number {at}.")).unwrap();
    }
    assert_eq!(kept(&scheduler).len(), MAX_REFUSED);
    assert!(
        refused(&scheduler, shared(), "Memory number 0."),
        "exactly at the bound, all are kept"
    );
    refuse(&scheduler, shared(), "One more.").unwrap();
    assert_eq!(kept(&scheduler).len(), MAX_REFUSED);
    assert!(!refused(&scheduler, shared(), "Memory number 0."));
    assert!(refused(&scheduler, shared(), "Memory number 1."));
    assert!(refused(&scheduler, shared(), "One more."));
    assert_eq!(MAX_REFUSED, 1024);
}

#[test]
fn a_file_that_doesnt_read_refuses_everything_until_one_is_kept() {
    let (scheduler, _scratch) = scheduler("unreadable");
    let dir = scheduler.owner_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(REFUSED_FILE), b"not json").unwrap();
    assert!(refused(&scheduler, shared(), "Anything at all."));
    // Valid, and exactly at its size: read. One byte over: refused.
    let max = usize::try_from(MAX_FILE_BYTES).unwrap();
    let padded = |len: usize| {
        // `{"digests": [` and `]}`, without a brace in a literal.
        let empty = serde_json::json!({"digests": []}).to_string();
        let (open, close) = empty.split_at(empty.len() - 2);
        format!(
            "{open}{}{close}",
            " ".repeat(len - open.len() - close.len())
        )
    };
    std::fs::write(dir.join(REFUSED_FILE), padded(max)).unwrap();
    assert!(
        !refused(&scheduler, shared(), "Anything at all."),
        "at its size"
    );
    let valid = serde_json::json!({"digests": []}).to_string();
    let over = format!("{valid}{}", " ".repeat(max + 1 - valid.len()));
    assert_eq!(over.len(), max + 1);
    std::fs::write(dir.join(REFUSED_FILE), over).unwrap();
    assert!(
        refused(&scheduler, shared(), "Anything at all."),
        "over its size"
    );
    // Started over with the one refused.
    refuse(&scheduler, shared(), "Pepper is a cat.").unwrap();
    assert!(refused(&scheduler, shared(), "Pepper is a cat."));
    assert!(!refused(&scheduler, shared(), "Anything at all."));
}

#[test]
fn with_no_place_to_keep_them_nothing_is_refused_here() {
    let scheduler = SchedulerConfig::disabled();
    assert!(!refused(&scheduler, shared(), "Pepper is a cat."));
    assert_eq!(
        refuse(&scheduler, shared(), "Pepper is a cat.")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::Unsupported
    );
}

/// What's refused in a separate chat is refused there alone (WO-082), kept
/// sealed among its own entries, never as words nor as what they'd be known by,
/// and with no schedules' folder at all. One that can't be read refuses
/// everything there until one is kept.
#[test]
fn what_a_separate_chat_is_refused_is_its_own() {
    let (scheduler, scratch) = scheduler("places");
    let (root, talk) = (scratch.0.join("memory"), scratch.0.join("conversation"));
    let [one, two] = [1, 2].map(|n| format!("chat-{n:064x}"));
    let shared = Place::shared(&root);
    let places = [
        shared,
        Place::of_chat(&root, &talk, &one),
        Place::of_chat(&root, &talk, &two),
    ];
    let cat = "Pepper is a cat.";
    let refused_in = || places.map(|place| refused(&scheduler, place, cat));
    assert_eq!(refused_in(), [false; 3]);
    refuse(&scheduler, places[1], cat).unwrap();
    refuse(&scheduler, places[1], "pepper is a  CAT.").unwrap();
    assert_eq!(refused_in(), [false, true, false]);
    assert!(!refused(&scheduler, places[1], "Pepper is a dog."));
    assert!(!scheduler.owner_dir().join(REFUSED_FILE).exists());
    let kept = || crate::memory_sealed::refused(places[1]);
    assert_eq!(kept().unwrap(), [digest(cat)], "once");
    let entries: Vec<_> = std::fs::read_dir(&talk)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    assert!(!entries.is_empty());
    for path in &entries {
        let bytes = String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned();
        assert!(!bytes.contains(&digest(cat)) && !bytes.contains("Pepper"));
    }
    refuse(&scheduler, shared, cat).unwrap();
    assert!(lift(&scheduler, places[1], cat).unwrap());
    assert!(!lift(&scheduler, places[1], cat).unwrap(), "already");
    assert_eq!(refused_in(), [true, false, false]);
    let off = SchedulerConfig::disabled();
    refuse(&off, places[2], cat).unwrap();
    assert!(refused(&off, places[2], cat) && !refused(&off, shared, cat));
    crate::memory_sealed::change_refused(places[1], false, |kept| {
        *kept = (0..MAX_REFUSED).map(|n| n.to_string()).collect();
        true
    })
    .unwrap();
    refuse(&scheduler, places[1], cat).unwrap();
    assert_eq!(kept().unwrap().len(), MAX_REFUSED);
    assert!(!kept().unwrap().contains(&String::from("0")), "the oldest");
    // An entry that isn't one.
    for path in std::fs::read_dir(&talk)
        .unwrap()
        .map(|entry| entry.unwrap().path())
    {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if crate::memory_sealed::whose_own(&name) == Some(one.as_str()) {
            std::fs::write(&path, b"not sealed").unwrap();
        }
    }
    assert!(refused(&scheduler, places[1], "Anything at all."));
    assert!(lift(&scheduler, places[1], cat).is_err());
}

#[test]
fn a_file_that_cant_be_opened_refuses_everything() {
    // Its directory is a file: opening it fails, and not for want of it.
    let (not_a_dir, _first) = scheduler("not-a-dir");
    let dir = not_a_dir.owner_dir();
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"a file, not a directory").unwrap();
    assert!(refused(&not_a_dir, shared(), "Anything at all."));
    // The file is a directory: it opens, and doesn't read.
    let (a_dir, _second) = scheduler("a-dir");
    std::fs::create_dir_all(a_dir.owner_dir().join(REFUSED_FILE)).unwrap();
    assert!(refused(&a_dir, shared(), "Anything at all."));
}

/// A refusal the owner lifts (WO-068) is gone, and only it: whatever the
/// spacing or case, the others kept; one never kept lifts nothing; a file
/// that doesn't read keeps everything refused.
#[test]
fn a_lifted_refusal_is_gone_and_only_it() {
    let (scheduler, _scratch) = scheduler("lift");
    refuse(&scheduler, shared(), "Pepper is a cat.").unwrap();
    refuse(&scheduler, shared(), "They park in B14.").unwrap();
    assert!(lift(&scheduler, shared(), "pepper is A  cat.").unwrap());
    assert!(!refused(&scheduler, shared(), "Pepper is a cat."));
    assert!(refused(&scheduler, shared(), "They park in B14."));
    assert_eq!(kept(&scheduler), [digest("They park in B14.")]);
    assert!(
        !lift(&scheduler, shared(), "Pepper is a cat.").unwrap(),
        "already"
    );
    let dir = scheduler.owner_dir();
    std::fs::write(dir.join(REFUSED_FILE), b"not json").unwrap();
    assert!(lift(&scheduler, shared(), "They park in B14.").is_err());
    assert_eq!(std::fs::read(dir.join(REFUSED_FILE)).unwrap(), b"not json");
    assert!(refused(&scheduler, shared(), "They park in B14."));
    assert!(lift(&SchedulerConfig::disabled(), shared(), "They park in B14.").is_err());
}
