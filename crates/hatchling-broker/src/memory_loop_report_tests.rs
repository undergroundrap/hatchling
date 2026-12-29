use hatchling_core::ui::{
    Kept, KeptBy, KeptFrom, KeptOp, KeptResult, LoopAnswers, LoopDropped, LoopLeft, LoopLeftWhy,
    LoopReport,
};
use hatchling_memory::{KeptRecord, MemoryId};
use hatchling_scheduler::background::Store as _;
use hatchling_vault::MasterKey;

use super::*;
use crate::memory_apply::{Applied, LoopState};
use crate::memory_keep::Keeping;
use crate::memory_proposal::Asked;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn broker(name: &str) -> (Config, std::path::PathBuf, MasterKey) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-loop-report-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    (config, dir, MasterKey::generate().unwrap())
}

fn report(config: &Config, key: &MasterKey, op: &KeptOp) -> Option<LoopReport> {
    if let KeptResult::Loop { report } = handle(config, key, op) {
        Some(*report)
    } else {
        None
    }
}

/// Keeps `words` as the owner's, recorded as `record`: its id.
fn kept_as(config: &Config, words: &str, record: KeptRecord) -> String {
    let proposal = crate::memory_proposal::check(&Asked::about_owner(words), now()).unwrap();
    match crate::memory_keep::keep_as(
        config,
        &proposal,
        record,
        i64::try_from(now()).unwrap(),
        None,
    )
    .unwrap()
    {
        Keeping::Kept { id } => id.to_string(),
        Keeping::Already | Keeping::Replaced { .. } | Keeping::Corrected { .. } => String::new(),
    }
}

fn listed(config: &Config, key: &MasterKey) -> Vec<Kept> {
    if let KeptResult::Listed { kept, .. } = handle(
        config,
        key,
        &KeptOp::List {
            after: None,
            chat_id: None,
        },
    ) {
        kept
    } else {
        Vec::new()
    }
}

/// The Memory page's report: what the loop's last run did, from its state,
/// and whether it runs; before its first run, that it hasn't.
#[test]
fn the_report_says_what_the_last_run_did() {
    let (config, dir, key) = broker("report");
    assert_eq!(
        report(&config, &key, &KeptOp::Loop),
        Some(LoopReport {
            on: true,
            elsewhere: Some(0),
            ..LoopReport::default()
        }),
        "on, and never run"
    );
    let answers = LoopAnswers {
        found: 3,
        unanswered: 1,
        ..LoopAnswers::default()
    };
    let left = vec![LoopLeft {
        why: LoopLeftWhy::Unanswered,
        at: Some(1_794_000_000),
        message: Some(String::from("said/1025")),
    }];
    let ran = LoopState {
        last_run: Some(1_795_000_000),
        applied: Applied {
            merged: 2,
            corrected: 1,
            kept: 3,
            asked: 4,
            waiting: 5,
            held: 6,
            dropped: 7,
            reasons: LoopDropped {
                known: 2,
                unsaid: 5,
                ..LoopDropped::default()
            },
            answers,
            stale: 8,
            failed: 9,
        },
        more: true,
        left: left.clone(),
        ..LoopState::default()
    };
    crate::memory_apply::keep_state(&config.scheduler, &key, &ran).unwrap();
    let said = report(&config, &key, &KeptOp::Loop);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        said,
        Some(LoopReport {
            on: true,
            last_run: Some(1_795_000_000),
            merged: 2,
            corrected: 1,
            kept: 3,
            asked: 4,
            waiting: 5,
            elsewhere: Some(0),
            dropped: LoopDropped {
                known: 2,
                unsaid: 5,
                ..LoopDropped::default()
            },
            more: true,
            answers,
            left,
            ..LoopReport::default()
        })
    );
}

/// #806: the report says how many messages wait for another model server,
/// and the owner lets the one in use be given them, or not.
#[test]
fn the_report_says_what_waits_for_another_server() {
    let (mut config, dir, key) = broker("elsewhere");
    config.scheduler.conversation = dir.join("conversation");
    config.scheduler.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = hatchling_core::conversation::Conversation::default();
    for server in [
        Some("localhost:11434"),
        Some("openrouter.ai:443"),
        None,
        Some("localhost:11434"),
    ] {
        conversation.push(
            hatchling_core::conversation::ChatExchange {
                user: String::from("Hello."),
                assistant: String::from("Hi."),
            },
            &hatchling_core::conversation::Bounds::LEAST,
        );
        let kept = store.keep_if(|| true, &conversation, None, None, server);
        assert!(kept.unwrap());
    }
    let said = |config: &Config, op: &KeptOp| {
        report(config, &key, op)
            .map(|report| (report.elsewhere, report.server, report.reads_all))
            .unwrap()
    };
    let reads = |server: &str, on| KeptOp::SetLoopReads {
        server: String::from(server),
        on,
    };
    let hosted = || Some(String::from("openrouter.ai:443"));
    assert_eq!(said(&config, &KeptOp::Loop), (Some(3), hosted(), false));
    // What it read isn't waiting, and what it passed over is.
    let state = LoopState {
        read_to: Some(2),
        waiting: vec![0],
        ..LoopState::default()
    };
    crate::memory_apply::keep_state(&config.scheduler, &key, &state).unwrap();
    let two = (Some(2), hosted(), false);
    assert_eq!(said(&config, &KeptOp::Loop), two);
    let on = reads("openrouter.ai:443", true);
    assert_eq!(said(&config, &on), (Some(0), hosted(), true));
    let off = reads("openrouter.ai:443", false);
    assert_eq!(said(&config, &off), two);
    // The newest it read is deleted: the others are no less read.
    conversation.push(
        hatchling_core::conversation::ChatExchange {
            user: String::from("My dog is called Rook."),
            assistant: String::from("Hi."),
        },
        &hatchling_core::conversation::Bounds::LEAST,
    );
    let kept = store.keep_if(|| true, &conversation, None, None, None);
    assert!(kept.unwrap());
    let all = LoopState {
        read_to: Some(4),
        ..state
    };
    crate::memory_apply::keep_state(&config.scheduler, &key, &all).unwrap();
    let kept = crate::conversation_store::said::Said::of(&config, &key).unwrap();
    kept.forget_what_says(|_| false, |said| said.contains("Rook"), &|_| true)
        .unwrap();
    assert_eq!(said(&config, &KeptOp::Loop), (Some(1), hosted(), false));
    // Only one of the install's servers may be given more.
    let other = handle(&config, &key, &reads("api.openai.com:443", true));
    assert_eq!(other, KeptResult::Failed);
    // On this machine, nothing waits, and there's nothing to allow.
    config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
    assert_eq!(said(&config, &KeptOp::Loop), (Some(0), None, false));
    // A conversation that can't be read can't be counted, and what the
    // owner asked is done all the same.
    let vault = hatchling_vault::SealedVault::open_in(
        &config.scheduler.conversation,
        &key,
        hatchling_vault::Store::CONVERSATION,
    )
    .unwrap();
    let secret = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    vault.store(&"index".parse().unwrap(), &secret).unwrap();
    let uncounted = report(&config, &key, &KeptOp::SetLoop { on: false }).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((uncounted.on, uncounted.elsewhere), (false, None));
}

/// The owner's switch: off, the clock doesn't run the loop and the report
/// says so; on again, it does. Only the memory loop is switched.
#[test]
fn the_owner_switches_the_loop_off_and_on() {
    let (config, dir, key) = broker("switch");
    let off = report(&config, &key, &KeptOp::SetLoop { on: false });
    let read = report(&config, &key, &KeptOp::Loop);
    let clock = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key)
        .read()
        .unwrap();
    let on = report(&config, &key, &KeptOp::SetLoop { on: true });
    let again = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key)
        .read()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(off.map(|report| report.on), Some(false));
    assert_eq!(read.map(|report| report.on), Some(false));
    assert!(!clock.on(LOOP) && !clock.off, "the loop alone: {clock:?}");
    assert_eq!(on.map(|report| report.on), Some(true));
    assert!(again.on(LOOP));
}

/// With no memory, there's no loop to report; with no schedule store, it
/// never runs and can't be switched; every other op is the list's.
#[test]
fn no_memory_or_no_schedule_store_says_so() {
    let (mut config, dir, key) = broker("none");
    let root = config.scheduler.root.clone();
    config.scheduler.root = std::path::PathBuf::new();
    assert_eq!(
        report(&config, &key, &KeptOp::Loop),
        Some(LoopReport::default())
    );
    assert_eq!(
        handle(&config, &key, &KeptOp::SetLoop { on: true }),
        KeptResult::Failed
    );
    config.scheduler.root = root;
    assert_eq!(listed(&config, &key), Vec::new());
    config.memory.root = std::path::PathBuf::new();
    for op in [
        KeptOp::Loop,
        KeptOp::SetLoop { on: false },
        KeptOp::List {
            after: None,
            chat_id: None,
        },
    ] {
        assert_eq!(handle(&config, &key, &op), KeptResult::Off, "{op:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Asked without the schedule store's key, the loop can't be said.
#[test]
fn without_the_key_the_loop_fails() {
    let (config, dir, _key) = broker("keyless");
    let loop_ = crate::memory_keep::handle_kept_op(&config, &KeptOp::Loop);
    let switch = crate::memory_keep::handle_kept_op(&config, &KeptOp::SetLoop { on: true });
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(loop_, KeptResult::Failed);
    assert_eq!(switch, KeptResult::Failed);
}

/// A state that can't be read is a failure, not a loop that never ran.
#[test]
fn an_unreadable_state_fails() {
    let (config, dir, key) = broker("unreadable");
    crate::memory_apply::keep_state(&config.scheduler, &key, &LoopState::default()).unwrap();
    let other = MasterKey::generate().unwrap();
    let said = handle(&config, &other, &KeptOp::Loop);
    let switched = handle(&config, &other, &KeptOp::SetLoop { on: false });
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(said, KeptResult::Failed);
    assert_eq!(switched, KeptResult::Failed);
}

/// A memory the loop merged duplicates into is kept automatically, from a
/// run, with their words; one a chat kept is from the chat, and one the
/// owner approved is theirs, with none merged.
#[test]
fn a_memory_the_loop_kept_or_merged_says_so() {
    let (config, dir, key) = broker("labels");
    let at = now();
    let cat = kept_as(
        &config,
        "Pepper is a cat.",
        KeptRecord::automatic(
            Some(String::from("run-chat")),
            Some(String::from("local")),
            at,
        ),
    );
    let pet = kept_as(
        &config,
        "Their cat is Pepper.",
        KeptRecord::agent_words(Some(String::from("approval-1")), None, None, at),
    );
    let mut merging = KeptRecord::automatic(Some(String::from("run-loop")), None, at);
    merging.merged = vec![
        cat.parse::<MemoryId>().unwrap(),
        pet.parse::<MemoryId>().unwrap(),
    ];
    let merged = kept_as(&config, "The owner's cat is called Pepper.", merging);
    let list = listed(&config, &key);
    let _ = std::fs::remove_dir_all(&dir);
    let of = |id: &str| list.iter().find(|kept| kept.id.ends_with(id)).cloned();
    let merged = of(&merged).unwrap();
    assert_eq!(
        (merged.kept_by, merged.from),
        (Some(KeptBy::Automatic), KeptFrom::Run)
    );
    assert_eq!(merged.merged, ["Pepper is a cat.", "Their cat is Pepper."]);
    let cat = of(&cat).unwrap();
    assert_eq!(
        (cat.kept_by, cat.from.clone()),
        (
            Some(KeptBy::Automatic),
            KeptFrom::Chat {
                chat: String::from("local")
            }
        )
    );
    let pet = of(&pet).unwrap();
    assert_eq!(pet.kept_by, Some(KeptBy::Owner));
    for other in [cat, pet] {
        assert!(other.merged.is_empty(), "{other:?}");
    }
}

/// #846: the owner runs the loop now: it's due now, and their asking is
/// the activity it runs on, so the clock starts it at its next tick even
/// right after a run. Off, it isn't made due, and the answer says it's
/// off; with no schedule store, or no key, it can't be run.
#[test]
fn the_owner_runs_the_loop_now() {
    let (config, dir, key) = broker("now");
    let before = hatchling_scheduler::Timestamp::now().as_second();
    let now = report(&config, &key, &KeptOp::RunLoop);
    let clock = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key)
        .read()
        .unwrap();
    let after = hatchling_scheduler::Timestamp::now().as_second();
    let kept = clock.loops.get(LOOP).cloned().unwrap_or_default();
    assert_eq!(now.map(|report| report.on), Some(true));
    assert!(
        kept.due.is_some_and(|due| (before..=after).contains(&due)),
        "{kept:?}"
    );
    assert_eq!(
        kept.activity, kept.due,
        "the owner's asking is its activity"
    );
    assert!(kept.asked, "and it waits for no memory");
    // Off: not made due.
    let _ = report(&config, &key, &KeptOp::SetLoop { on: false });
    crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key)
        .update(&mut |state| {
            if let Some(kept) = state.loops.get_mut(LOOP) {
                kept.due = None;
                kept.activity = None;
            }
        })
        .unwrap();
    let off = report(&config, &key, &KeptOp::RunLoop);
    let clock = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key)
        .read()
        .unwrap();
    let kept = clock.loops.get(LOOP).cloned().unwrap_or_default();
    assert_eq!(off.map(|report| report.on), Some(false));
    assert_eq!(
        (kept.due, kept.activity),
        (None, None),
        "off, nothing is made due"
    );
    let keyless = crate::memory_keep::handle_kept_op(&config, &KeptOp::RunLoop);
    let mut none = config;
    none.scheduler.root = std::path::PathBuf::new();
    let storeless = handle(&none, &key, &KeptOp::RunLoop);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(keyless, KeptResult::Failed);
    assert_eq!(storeless, KeptResult::Failed);
}

/// #866: forgetting a memory, or saving the MEMORY file, is the owner
/// curating it: what the conversation said before is marked as before.
/// A forget of nothing isn't.
#[test]
fn a_forget_or_a_save_marks_the_owners_curation() {
    let (mut config, dir, key) = broker("curated");
    config.scheduler.conversation = dir.join("conversation");
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = hatchling_core::conversation::Conversation::default();
    for n in 0..3_u64 {
        conversation.push(
            hatchling_core::conversation::ChatExchange {
                user: format!("Message {n}."),
                assistant: String::from("Noted."),
            },
            &hatchling_core::conversation::Bounds::LEAST,
        );
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, None)
                .unwrap()
        );
    }
    let owners = config.scheduler.owners();
    let id = kept_as(
        &config,
        "They live in York.",
        KeptRecord::agent_words(None, None, None, now()),
    );
    assert_eq!(
        handle(
            &config,
            &key,
            &KeptOp::Forget {
                id: String::from("user/none")
            }
        ),
        KeptResult::NotFound
    );
    assert_eq!(
        crate::memory_curated::before(&owners),
        None,
        "nothing was forgotten"
    );
    assert_eq!(
        handle(
            &config,
            &key,
            &KeptOp::Forget {
                id: format!("user/{id}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    assert_eq!(crate::memory_curated::before(&owners), Some(3));
    // A save marks it too, once the conversation has gone on.
    let _ = kept_as(
        &config,
        "Pepper is a cat.",
        KeptRecord::agent_words(None, None, None, now()),
    );
    conversation.push(
        hatchling_core::conversation::ChatExchange {
            user: String::from("Message 3."),
            assistant: String::from("Noted."),
        },
        &hatchling_core::conversation::Bounds::LEAST,
    );
    assert!(
        store
            .keep_if(|| true, &conversation, None, None, None)
            .unwrap()
    );
    let KeptResult::Document { version, .. } = handle(&config, &key, &KeptOp::Document) else {
        return;
    };
    let saved = handle(
        &config,
        &key,
        &KeptOp::SaveDocument {
            text: String::from("# Memory\n"),
            version,
            confirm: true,
        },
    );
    assert!(
        matches!(saved, KeptResult::Saved { forgotten: 1, .. }),
        "{saved:?}"
    );
    assert_eq!(crate::memory_curated::before(&owners), Some(4));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1539: after a restart the page is told of the last try that came to nothing,
/// beside what the last run that applied did; and when it's tried again, but not
/// while Hatchling's paused.
#[test]
fn the_report_says_that_the_last_try_came_to_nothing() {
    use hatchling_core::ui::{LoopAgain, LoopFailed, LoopNothing};
    let (config, dir, key) = broker("nothing");
    let at = now();
    let ran = LoopState {
        last_run: Some(at - 86_400),
        applied: Applied {
            kept: 3,
            ..Applied::default()
        },
        nothing: Some(crate::memory_nothing::Nothing::after(
            None,
            (LoopNothing::Unfinished, true),
            at,
        )),
        ..LoopState::default()
    };
    crate::memory_apply::keep_state(&config.scheduler, &key, &ran).unwrap();
    let clock = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, &key);
    clock
        .update(&mut |state| {
            let kept = state.loops.entry(LOOP.to_owned()).or_default();
            kept.started = i64::try_from(at - 60).ok();
            kept.ended = i64::try_from(at).ok();
            kept.outcome = Some(hatchling_scheduler::background::Outcome::Failed);
        })
        .unwrap();
    let said = |op: &KeptOp| report(&config, &key, op).unwrap();
    let failed = |again| {
        Some(LoopFailed {
            at,
            why: LoopNothing::Unfinished,
            again,
        })
    };
    let page = said(&KeptOp::Loop);
    assert_eq!(page.failed, failed(Some(LoopAgain::AfterNextChat)));
    assert_eq!((page.last_run, page.kept), (Some(at - 86_400), 3));
    let sent = serde_json::to_value(&page).unwrap();
    let words = serde_json::json!({"at": at, "why": "unfinished", "again": "after_next_chat"});
    assert_eq!(sent.get("failed"), Some(&words));
    assert_eq!(
        said(&KeptOp::SetLoop { on: false }).failed,
        failed(None),
        "off, it isn't tried"
    );
    assert_eq!(said(&KeptOp::SetLoop { on: true }).failed, page.failed);
    let asked = said(&KeptOp::RunLoop);
    assert_eq!(asked.failed, failed(Some(LoopAgain::Soon)));
    let moment = hatchling_scheduler::Timestamp::now();
    let by = hatchling_core::ui::PausedBy::Owner;
    crate::pause_ops::pause(&config.scheduler, &key, moment, by).unwrap();
    assert_eq!(said(&KeptOp::Loop).failed, failed(None), "paused");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Keeps `words` where nothing says who had them kept, so they can't be moved
/// to another heading.
fn kept_with_no_record(config: &Config, words: &str) {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let written = store.write(
        &principal,
        &hatchling_memory::MemoryScope::User,
        &"mem-older".parse().unwrap(),
        words,
        &[crate::memory_keep::RECALL_TAG.parse().unwrap()],
        hatchling_memory::RetentionPolicy::Keep,
        now(),
    );
    assert!(written.is_ok());
}

fn document(config: &Config, key: &MasterKey) -> (String, String) {
    if let KeptResult::Document { text, version } = handle(config, key, &KeptOp::Document) {
        Some((text, version))
    } else {
        None
    }
    .unwrap()
}

/// A save of the memory file that fails half way: what it forgot is gone with
/// what says it, that the owner curated their memory is kept, they're told that
/// it was saved in part, and the app is given the document as it is now.
#[test]
fn a_save_that_fails_half_way_finishes_what_it_began_and_says_so() {
    let owner = crate::said::tests::Owner::new("save-in-part");
    let (config, key) = (&owner.config, &owner.key);
    let mut chat = hatchling_core::conversation::Conversation::default();
    chat.push(
        hatchling_core::conversation::ChatExchange {
            user: String::from("Hello."),
            assistant: String::from("Hello."),
        },
        &hatchling_core::conversation::Bounds::MOST,
    );
    let store = crate::conversation_store::ConversationStore::of(config, key).unwrap();
    assert!(store.keep_if(|| true, &chat, None, None, None).unwrap());
    owner.sends("a", "My parking spot is B14.");
    owner.sends("b", "The dentist is on Friday.");
    let _ = kept_as(
        config,
        "Their parking spot is B14.",
        KeptRecord::owner_words(now()),
    );
    kept_with_no_record(config, "An older note.");
    let (text, version) = document(config, key);
    let curated = || crate::memory_curated::before(&config.scheduler.owners());
    assert_eq!(curated(), None);
    let moved = text.replace("## Other", "## About your work");
    assert_ne!(moved, text);
    let hands_in = |text: &str| {
        let op = KeptOp::SaveDocument {
            text: text.to_owned(),
            version: version.clone(),
            confirm: true,
        };
        handle(config, key, &op)
    };
    let in_part = |told: &String| told.contains("was saved only in part");
    // Nothing of it was made: that's all there's to say.
    let told = owner.told().len();
    assert_eq!(hands_in(&moved), KeptResult::Failed);
    assert_eq!(owner.told().len(), told);
    let lines = moved.lines().filter(|line| !line.contains("parking"));
    let edit = lines.fold(String::new(), |all, line| all + line + "\n");
    let answer = hands_in(&edit);
    let (text, version) = document(config, key);
    assert!(!text.contains("parking") && text.contains("An older note."));
    assert_eq!(answer, KeptResult::ChangedSince { text, version });
    assert!(owner.has_kept(&["The dentist is on Friday."]));
    assert_eq!(owner.told().iter().filter(|told| in_part(told)).count(), 1);
    assert_eq!(curated(), Some(1));
}
