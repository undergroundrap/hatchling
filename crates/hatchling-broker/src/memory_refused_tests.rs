use super::*;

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
    assert!(!refused(&scheduler, "Pepper is a cat."), "nothing yet");
    refuse(&scheduler, "Pepper is a cat.").unwrap();
    refuse(&scheduler, "pepper is a  cat.").unwrap();
    // A fresh read, as a restarted broker's.
    assert!(refused(&scheduler, "Pepper is a cat."));
    assert!(!refused(&scheduler, "Pepper is a dog."));
    assert_eq!(kept(&scheduler), [digest("Pepper is a cat.")], "once");
    let written = std::fs::read_to_string(scheduler.owner_dir().join(REFUSED_FILE)).unwrap();
    assert!(!written.to_lowercase().contains("pepper"), "{written}");
}

#[test]
fn refusals_are_bounded_the_oldest_let_go() {
    let (scheduler, _scratch) = scheduler("bounded");
    for at in 0..MAX_REFUSED {
        refuse(&scheduler, &format!("Memory number {at}.")).unwrap();
    }
    assert_eq!(kept(&scheduler).len(), MAX_REFUSED);
    assert!(
        refused(&scheduler, "Memory number 0."),
        "exactly at the bound, all are kept"
    );
    refuse(&scheduler, "One more.").unwrap();
    assert_eq!(kept(&scheduler).len(), MAX_REFUSED);
    assert!(!refused(&scheduler, "Memory number 0."));
    assert!(refused(&scheduler, "Memory number 1."));
    assert!(refused(&scheduler, "One more."));
    assert_eq!(MAX_REFUSED, 1024);
}

#[test]
fn a_file_that_doesnt_read_refuses_everything_until_one_is_kept() {
    let (scheduler, _scratch) = scheduler("unreadable");
    let dir = scheduler.owner_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(REFUSED_FILE), b"not json").unwrap();
    assert!(refused(&scheduler, "Anything at all."));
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
    assert!(!refused(&scheduler, "Anything at all."), "at its size");
    let valid = serde_json::json!({"digests": []}).to_string();
    let over = format!("{valid}{}", " ".repeat(max + 1 - valid.len()));
    assert_eq!(over.len(), max + 1);
    std::fs::write(dir.join(REFUSED_FILE), over).unwrap();
    assert!(refused(&scheduler, "Anything at all."), "over its size");
    // Started over with the one refused.
    refuse(&scheduler, "Pepper is a cat.").unwrap();
    assert!(refused(&scheduler, "Pepper is a cat."));
    assert!(!refused(&scheduler, "Anything at all."));
}

#[test]
fn with_no_place_to_keep_them_nothing_is_refused_here() {
    let scheduler = SchedulerConfig::disabled();
    assert!(!refused(&scheduler, "Pepper is a cat."));
    assert_eq!(
        refuse(&scheduler, "Pepper is a cat.").unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
}

#[test]
fn a_file_that_cant_be_opened_refuses_everything() {
    // Its directory is a file: opening it fails, and not for want of it.
    let (scheduler, _scratch) = scheduler("not-a-dir");
    let dir = scheduler.owner_dir();
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"a file, not a directory").unwrap();
    assert!(refused(&scheduler, "Anything at all."));
    // The file is a directory: it opens, and doesn't read.
    let (scheduler, _scratch) = scheduler("a-dir");
    std::fs::create_dir_all(scheduler.owner_dir().join(REFUSED_FILE)).unwrap();
    assert!(refused(&scheduler, "Anything at all."));
}
