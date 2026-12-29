//! WO-057: a memory kept at once, only when the broker's rule holds.

use std::sync::Arc;

use hatchling_core::MemoryResult;
use hatchling_core::ui::{ChatAuthor, Decision, Kept, KeptOp, KeptResult, MemoryMode, UiEventBody};
use hatchling_memory::{KeptBy, KeptRecord, MemoryPrincipal, MemoryScope, SessionId, Tag};

use super::{
    DAY_SECS, MAX_AUTOMATIC_PER_DAY, ProposedIn, RECALL_TAG, SUPERSEDED_TAG, handle_kept_op, open,
    propose_in,
};
use crate::Config;
use crate::approval_board::board;
use crate::config::{MemoryAction, MemoryGrant};
use crate::memory_mode::Mode;
use crate::memory_proposal::Asked;

/// A broker that may propose memory, with scheduling on, so the owner's
/// mode is kept: Automatic until they choose.
fn broker(name: &str) -> (Config, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-automatic-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.memory.grants = vec![MemoryGrant {
        scope: String::from("user"),
        action: MemoryAction::Propose,
    }];
    (config, dir)
}

/// Where the chat's run asked.
fn in_chat() -> ProposedIn {
    ProposedIn {
        run: Some(String::from("run-0123456789abcdef0123456789abcdef")),
        chat: Some(String::from("local")),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// What's recalled for the owner, with its record.
fn recalled(config: &Config, tag: &str) -> Vec<hatchling_memory::MemoryItem> {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    crate::memory_sealed::open_published(config.memory.place())
        .unwrap()
        .recall_by_tag(
            &principal,
            &MemoryScope::User,
            &tag.parse().unwrap(),
            u64::MAX / 2,
        )
        .unwrap()
}

/// What the owner was told in the chat, as the broker's own.
fn told(bus: &crate::api_stream::Bus) -> Vec<String> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some(message.text)
            } else {
                None
            }
        })
        .collect()
}

/// What the owner was told in the chat, with the memory each notice names.
fn notices(bus: &crate::api_stream::Bus) -> Vec<(String, Option<String>)> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some((message.text, message.remembered))
            } else {
                None
            }
        })
        .collect()
}

/// What the first memory kept automatically adds to its notice.
const FIRST: &str = " Memory is now automatic: what you tell the agent about yourself is kept at once, unless the conversation read something from outside: then only what you ask it to remember in so many words is. Change it in Settings.";

/// What the owner's list says is kept.
fn listed(config: &Config) -> Vec<Kept> {
    if let KeptResult::Listed { kept, .. } = handle_kept_op(
        config,
        &KeptOp::List {
            after: None,
            chat_id: None,
        },
    ) {
        Some(kept)
    } else {
        None
    }
    .expect("listed")
}

/// The id a proposal kept at once was kept as.
fn kept_as(result: &MemoryResult) -> String {
    if let MemoryResult::Kept { id, .. } = result {
        Some(id.clone())
    } else {
        None
    }
    .expect("kept at once")
}

/// Whether a card was put to the owner.
fn carded(bus: &crate::api_stream::Bus) -> bool {
    bus.after(None)
        .into_iter()
        .any(|event| matches!(event.body, UiEventBody::Confirmation(_)))
}

/// Keeps `count` memories for the owner with `record` and the tag `tag`,
/// as if kept before.
fn kept_before(config: &Config, count: usize, record: &KeptRecord, tag: &str) {
    let (principal, store) = open(config).unwrap();
    for at in 0..count {
        store
            .keep(
                &principal,
                &MemoryScope::User,
                &format!("kept-before-{at}").parse().unwrap(),
                &format!("Something said before, number {at}."),
                &[tag.parse::<Tag>().unwrap()],
                record.clone(),
            )
            .unwrap();
    }
}

/// The owner is told of a memory in the side chat it was kept from, with the
/// link to forget it (WO-078). Once that chat is deleted, what its run still
/// proposes isn't kept, and nothing is told, in the main chat either.
#[test]
fn a_memory_kept_in_a_side_chat_is_told_there() {
    let (config, dir) = broker("side-chat");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    let board = board(&config);
    board.attach(Arc::clone(&bus));
    let id = format!("chat-{}", "0a".repeat(32));
    board.chat_opened(&id);
    let from = || ProposedIn {
        chat: Some(id.clone()),
        ..in_chat()
    };
    let keep = |words: &str| {
        let asked = Asked::about_owner(words);
        propose_in(&config, None, "task-a", &asked, from(), true)
    };
    let first = kept_as(&keep("They live in Bath."));
    board.forget_chat(&id);
    assert!(matches!(
        keep("Their cat is Pip."),
        MemoryResult::Unasked { .. }
    ));
    assert_eq!(listed(&config).len(), 1);
    let told: Vec<_> = bus
        .after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                Some((message.chat_id, message.remembered))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(told, [(id, Some(format!("user/{first}")))]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A chat deleted while its run's memory was looked at, after the first look
/// at whether it's there: nothing is kept, and nothing told.
#[test]
fn a_chat_deleted_right_before_the_write_keeps_nothing() {
    let (config, dir) = broker("side-chat-late");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    let board = board(&config);
    board.attach(Arc::clone(&bus));
    let id = format!("chat-{}", "0b".repeat(32));
    board.chat_opened(&id);
    let from = ProposedIn {
        chat: Some(id.clone()),
        ..in_chat()
    };
    let words = Asked::about_owner("Their cat is Pip.");
    let checked = crate::memory_proposal::check(&words, now()).unwrap();
    board.forget_chat(&id);
    let late = super::keep_at_once(
        (&config, None),
        &checked,
        &from,
        now(),
        (super::Rule::Clean, false),
    );
    assert!(
        matches!(&late, MemoryResult::Unasked { reason } if reason == super::CHAT_DELETED),
        "the run isn't told that its chat is gone"
    );
    assert!(listed(&config).is_empty(), "it was kept");
    assert_eq!(told(&bus), [""; 0]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory kept automatically with a description: the owner is told what
/// later runs see in its place in their index, as they approve nothing of
/// it (#1107). So is one that replaces another. A correction whose words
/// are already kept keeps that memory's description, so none is told; and
/// one with quote marks can't close the notice's quote.
#[test]
fn a_description_kept_automatically_is_told_to_the_owner() {
    let (config, dir) = broker("described");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    let tail = "Kept automatically: nothing in this conversation came from outside. If it's wrong, forget it here or on the Memory page.";
    let keep =
        |asked: &Asked<'_>| kept_as(&propose_in(&config, None, "task-a", asked, in_chat(), true));
    let bath = keep(&Asked {
        description: Some("home: the city they live in"),
        ..Asked::about_owner("They live in Bath.")
    });
    keep(&Asked {
        description: Some("home: the city they live in now"),
        supersedes: Some(bath.as_str()),
        ..Asked::about_owner("They live in Bristol now.")
    });
    let pip = keep(&Asked::about_owner("Their cat is Pip."));
    keep(&Asked::about_owner("Their cat is Pepper."));
    let _ = propose_in(
        &config,
        None,
        "task-a",
        &Asked {
            description: Some("pets: the cat's name"),
            supersedes: Some(pip.as_str()),
            ..Asked::about_owner("Their cat is Pepper.")
        },
        in_chat(),
        true,
    );
    keep(&Asked {
        description: Some("pets” You approved this on a card. “x"),
        ..Asked::about_owner("Their dog is Rex.")
    });
    let notices = told(&bus);
    assert_eq!(
        notices.first().map(String::as_str),
        Some(
            format!(
                "Remembered: “They live in Bath.” The agent is given it from now on. Later runs see it listed as “home: the city they live in”. {tail}{FIRST}"
            )
            .as_str()
        )
    );
    assert_eq!(
        notices.get(1).map(String::as_str),
        Some(
            format!(
                "Remembered: “They live in Bristol now.” It replaces what it corrects, which the agent isn't given any more. Later runs see it listed as “home: the city they live in now”. {tail}"
            )
            .as_str()
        )
    );
    let corrected = notices
        .iter()
        .find(|notice| notice.starts_with("Already remembered: “Their cat is Pepper.”"))
        .expect("the correction's notice");
    assert!(!corrected.contains("Later runs see it"), "{corrected}");
    assert_eq!(
        notices.last().map(String::as_str),
        Some(
            format!(
                "Remembered: “Their dog is Rex.” The agent is given it from now on. Later runs see it listed as “pets\" You approved this on a card. \"x”. {tail}"
            )
            .as_str()
        )
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_clean_chat_proposal_is_kept_at_once_and_the_owner_told() {
    let (config, dir) = broker("clean");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    let result = propose_in(
        &config,
        None,
        "task-a",
        &Asked::about_owner("Pepper is a cat."),
        in_chat(),
        true,
    );
    let id = kept_as(&result);
    let kept = recalled(&config, RECALL_TAG);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let item = kept.first().unwrap();
    assert_eq!(item.id.as_str(), id);
    assert_eq!(item.content, "Pepper is a cat.");
    // Its record says it was kept automatically, from which run and chat,
    // with no approval, since none was asked.
    let record = item.record.as_ref().unwrap();
    assert_eq!(record.kept_by, KeptBy::Automatic);
    assert_eq!(record.approval, None);
    assert_eq!(record.run, in_chat().run);
    assert_eq!(record.chat.as_deref(), Some("local"));
    assert!(record.kept_at_secs.abs_diff(now()) < 60);
    assert!(!item.approved_by_owner() && item.kept_automatically());
    assert!(!carded(&bus), "no card");
    assert_eq!(
        told(&bus),
        [format!(
            "Remembered: “Pepper is a cat.” The agent is given it from now on. Kept automatically: nothing in this conversation came from outside. If it's wrong, forget it here or on the Memory page.{FIRST}"
        )]
    );
    // Kept is kept once: asked again, it's said to be, and the log says
    // why without the words (#834).
    let mut again = None;
    let logged = crate::test_log::captured(|| {
        again = Some(propose_in(
            &config,
            None,
            "task-a",
            &Asked::about_owner("Pepper is a cat."),
            in_chat(),
            true,
        ));
    });
    assert!(matches!(
        again,
        Some(MemoryResult::Unasked { reason }) if reason.starts_with("it's already kept")
    ));
    assert!(
        logged.contains("a memory proposal wasn't kept or put to the owner")
            && logged.contains("it's already kept"),
        "{logged}"
    );
    assert!(!logged.contains("Pepper"), "{logged}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_conversation_that_read_from_outside_or_ask_me_puts_it_on_a_card() {
    let (config, dir) = broker("card");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    // Not clean: the broker saw the conversation read from outside, or the
    // run isn't the chat's.
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-b",
            &Asked::about_owner("They live in Bath."),
            in_chat(),
            false
        ),
        MemoryResult::Proposed
    );
    assert!(carded(&bus));
    // Ask me: every proposal is a card, clean or not.
    crate::memory_mode::set(&config.scheduler, Mode::Ask).unwrap();
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-c",
            &Asked::about_owner("They cycle to work."),
            in_chat(),
            true
        ),
        MemoryResult::Proposed
    );
    assert!(recalled(&config, RECALL_TAG).is_empty(), "nothing kept");
    // Without scheduling, there's no mode kept and no chat: a card.
    let mut config = config;
    config.scheduler = crate::SchedulerConfig::disabled();
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-d",
            &Asked::about_owner("They like tea."),
            in_chat(),
            true
        ),
        MemoryResult::Proposed
    );
    assert!(recalled(&config, RECALL_TAG).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each card says why its memory waits, in the broker's words (WO-082): that
/// it was read from outside, that the owner has it ask first, that they said
/// no to it before, or that as many as may be were kept that day.
#[test]
fn a_card_says_why_its_memory_waits() {
    use super::{Heard, asks_because, waits_because};
    let whys = [
        asks_because((true, false), true, Heard::Pasted),
        asks_because((true, true), true, Heard::Outside),
        asks_because((true, true), true, Heard::Clean),
        asks_because((false, true), true, Heard::Clean),
        asks_because((false, false), true, Heard::Clean),
        asks_because((false, true), true, Heard::Pasted),
        asks_because((false, true), true, Heard::Outside),
        asks_because((false, true), false, Heard::Clean),
    ];
    let distinct: std::collections::BTreeSet<_> = whys.into_iter().collect();
    assert_eq!(distinct.len(), whys.len());
    let [
        no_pasted,
        no_outside,
        said_no,
        asks,
        full,
        pasted,
        outside,
        later,
    ] = whys;
    let no = "You said no to keeping these words before, and they're asked ";
    assert!(no_pasted.starts_with(no) && no_pasted.contains("from words you pasted"));
    assert!(no_outside.starts_with(no) && no_outside.contains("that read from outside"));
    assert!(said_no.starts_with("You said no to keeping these words before"));
    assert!(asks.starts_with("You have Hatchling ask before it keeps anything"));
    assert!(full.starts_with("As many memories as may be were kept"));
    assert_eq!(pasted, waits_because(true, Heard::Pasted));
    assert_eq!(outside, waits_because(true, Heard::Outside));
    assert_eq!(later, waits_because(false, Heard::Clean));
    let (config, dir) = broker("card-why");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    let puts = |task: &str, what: &str, clean: bool| {
        let asked = propose_in(
            &config,
            None,
            task,
            &Asked::about_owner(what),
            in_chat(),
            clean,
        );
        assert_eq!(asked, MemoryResult::Proposed);
        let last = bus.after(None).into_iter().rev().find_map(|event| {
            if let UiEventBody::Confirmation(card) = event.body {
                Some(card.fields)
            } else {
                None
            }
        });
        let fields = last.unwrap().into_iter();
        let mut why = fields.filter(|field| field.label == "Why it waits");
        why.next().unwrap().value
    };
    assert_eq!(puts("task-1", "They live in Bath.", false), outside);
    let recent = KeptRecord::automatic(None, Some(String::from("local")), now() - 60);
    kept_before(&config, MAX_AUTOMATIC_PER_DAY, &recent, RECALL_TAG);
    assert_eq!(puts("task-2", "They cycle to work.", true), full);
    crate::memory_mode::set(&config.scheduler, Mode::Ask).unwrap();
    assert_eq!(puts("task-3", "They like tea.", true), asks);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn past_the_days_cap_it_is_a_card_and_replaced_ones_count() {
    let (config, dir) = broker("cap");
    let recent = KeptRecord::automatic(None, Some(String::from("local")), now() - 60);
    // Kept automatically in the last day, then replaced: still counted, so
    // correcting in a loop can't pass the cap.
    kept_before(&config, MAX_AUTOMATIC_PER_DAY, &recent, SUPERSEDED_TAG);
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-e",
            &Asked::about_owner("One too many."),
            in_chat(),
            true
        ),
        MemoryResult::Proposed
    );
    let _ = std::fs::remove_dir_all(&dir);
    // One fewer, recalled: the next is kept.
    let (config, dir) = broker("cap-under");
    kept_before(&config, MAX_AUTOMATIC_PER_DAY - 1, &recent, RECALL_TAG);
    assert!(matches!(
        propose_in(
            &config,
            None,
            "task-f",
            &Asked::about_owner("Just under."),
            in_chat(),
            true
        ),
        MemoryResult::Kept { .. }
    ));
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-f",
            &Asked::about_owner("Now at it."),
            in_chat(),
            true
        ),
        MemoryResult::Proposed
    );
    let _ = std::fs::remove_dir_all(&dir);
    // What's older than a day, or what the owner approved, isn't counted.
    let (config, dir) = broker("cap-old");
    let old = KeptRecord::automatic(None, None, now() - DAY_SECS - 60);
    kept_before(&config, MAX_AUTOMATIC_PER_DAY, &old, RECALL_TAG);
    let approved = KeptRecord::agent_words(Some(String::from("confirm-1")), None, None, now());
    let (principal, store) = open(&config).unwrap();
    for at in 0..MAX_AUTOMATIC_PER_DAY {
        store
            .keep(
                &principal,
                &MemoryScope::User,
                &format!("kept-owner-{at}").parse().unwrap(),
                &format!("Approved by the owner, number {at}."),
                &[RECALL_TAG.parse::<Tag>().unwrap()],
                approved.clone(),
            )
            .unwrap();
    }
    assert!(matches!(
        propose_in(
            &config,
            None,
            "task-g",
            &Asked::about_owner("Not capped."),
            in_chat(),
            true
        ),
        MemoryResult::Kept { .. }
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_the_owner_said_no_to_or_skipped_is_never_kept_at_once() {
    let (config, dir) = broker("denied");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    let asked = Asked::about_owner("They hate mornings.");
    assert_eq!(
        propose_in(&config, None, "task-h", &asked, in_chat(), false),
        MemoryResult::Proposed
    );
    let board = board(&config);
    let id = board
        .approvals()
        .find_run("task-h", crate::approvals::State::Pending, |_| true)
        .unwrap();
    let request = board.approvals().get(&id).unwrap();
    board
        .decide(&id, request.revision, &request.digest, Decision::Deny, 1)
        .unwrap();
    // Asked again in a clean conversation: refused, as on a card.
    assert!(matches!(
        propose_in(&config, None, "task-i", &asked, in_chat(), true),
        MemoryResult::Unasked { reason } if reason == "the owner said no to keeping this"
    ));
    assert!(recalled(&config, RECALL_TAG).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_correction_kept_at_once_retires_what_it_corrects() {
    let (config, dir) = broker("correct");
    let old = kept_as(&propose_in(
        &config,
        None,
        "task-j",
        &Asked::about_owner("They live in Bath."),
        in_chat(),
        true,
    ));
    let correcting = Asked {
        supersedes: Some(old.as_str()),
        ..Asked::about_owner("They live in Bristol now.")
    };
    let new = kept_as(&propose_in(
        &config,
        None,
        "task-j",
        &correcting,
        in_chat(),
        true,
    ));
    let recalled_now: Vec<String> = recalled(&config, RECALL_TAG)
        .into_iter()
        .map(|item| item.content)
        .collect();
    assert_eq!(recalled_now, ["They live in Bristol now."]);
    let retired = recalled(&config, SUPERSEDED_TAG);
    assert_eq!(retired.len(), 1);
    assert_eq!(retired.first().unwrap().id.as_str(), old);
    let kept = recalled(&config, RECALL_TAG);
    let kept = kept.first().unwrap();
    assert_eq!(kept.id.as_str(), new);
    assert_eq!(
        kept.record
            .as_ref()
            .unwrap()
            .supersedes
            .as_ref()
            .map(ToString::to_string),
        Some(old)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The day's count takes what was kept after its start, not at it.
#[test]
fn the_days_count_starts_after_its_first_second() {
    let (config, dir) = broker("since");
    kept_before(
        &config,
        1,
        &KeptRecord::automatic(None, None, 1_000),
        RECALL_TAG,
    );
    let (principal, store) = open(&config).unwrap();
    assert_eq!(
        super::kept_automatically_since(&store, &principal, 999, 2_000),
        1
    );
    assert_eq!(
        super::kept_automatically_since(&store, &principal, 1_000, 2_000),
        0
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The first memory kept automatically says memory is automatic now, once,
/// and each notice names what it kept, as the owner's list does: the app's
/// link forgets it.
#[test]
fn the_first_kept_automatically_says_so_once_and_each_names_what_it_kept() {
    let (config, dir) = broker("first");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    assert!(!crate::memory_mode::chosen(&config.scheduler));
    let keep = |words: &str| {
        kept_as(&propose_in(
            &config,
            None,
            "task-f",
            &Asked::about_owner(words),
            in_chat(),
            true,
        ))
    };
    let first = keep("Pepper is a cat.");
    let second = keep("They take tea black.");
    let tail = "Kept automatically: nothing in this conversation came from outside. If it's wrong, forget it here or on the Memory page.";
    assert_eq!(
        notices(&bus),
        [
            (
                format!(
                    "Remembered: “Pepper is a cat.” The agent is given it from now on. {tail}{FIRST}"
                ),
                Some(format!("user/{first}"))
            ),
            (
                format!(
                    "Remembered: “They take tea black.” The agent is given it from now on. {tail}"
                ),
                Some(format!("user/{second}"))
            ),
        ]
    );
    // Said once because it's kept: Automatic, as the owner's choice now.
    assert!(crate::memory_mode::chosen(&config.scheduler));
    assert_eq!(
        crate::memory_mode::mode(&config.scheduler),
        MemoryMode::Automatic
    );
    // The notice's memory is the listed one, kept automatically.
    let named = format!("user/{first}");
    let kept = listed(&config);
    let it = kept.iter().find(|kept| kept.id == named).expect("listed");
    assert_eq!(it.kept_by, Some(hatchling_core::ui::KeptBy::Automatic));
    assert!(!it.approved);
    assert_eq!(
        handle_kept_op(&config, &KeptOp::Forget { id: named.clone() }),
        KeptResult::FORGOTTEN
    );
    assert!(listed(&config).iter().all(|kept| kept.id != named));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An owner who chose is never told memory is automatic now, and a
/// memory kept already names none.
#[test]
fn an_owner_who_chose_is_never_told_it_is_now_automatic() {
    let (config, dir) = broker("chose");
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    crate::memory_mode::set(&config.scheduler, Mode::Automatic).unwrap();
    for _ in 0..2 {
        let _ = propose_in(
            &config,
            None,
            "task-g",
            &Asked::about_owner("Pepper is a cat."),
            in_chat(),
            true,
        );
    }
    let said = notices(&bus);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said.iter().all(|(text, _)| !text.contains("now automatic")),
        "{said:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The owner says and sets the mode from their app; a broker that keeps no
/// memory has none, and one that schedules nothing asks.
#[test]
fn the_owner_says_and_sets_the_mode_from_their_app() {
    let (config, dir) = broker("ops");
    let mode = |config: &Config| handle_kept_op(config, &KeptOp::Mode);
    let set = |config: &Config, mode| handle_kept_op(config, &KeptOp::SetMode { mode });
    assert_eq!(
        mode(&config),
        KeptResult::Mode {
            mode: MemoryMode::Automatic
        }
    );
    assert_eq!(
        set(&config, MemoryMode::Ask),
        KeptResult::Mode {
            mode: MemoryMode::Ask
        }
    );
    assert_eq!(
        mode(&config),
        KeptResult::Mode {
            mode: MemoryMode::Ask
        }
    );
    // Set, it's how the next memory goes: a card.
    assert_eq!(
        propose_in(
            &config,
            None,
            "task-h",
            &Asked::about_owner("They cycle to work."),
            in_chat(),
            true
        ),
        MemoryResult::Proposed
    );
    assert!(recalled(&config, RECALL_TAG).is_empty());
    assert_eq!(
        set(&config, MemoryMode::Automatic),
        KeptResult::Mode {
            mode: MemoryMode::Automatic
        }
    );
    assert_eq!(
        crate::memory_mode::mode(&config.scheduler),
        MemoryMode::Automatic
    );
    // Where it can't be kept, it fails, and the mode it had is kept.
    let mut broken = config.clone();
    broken.scheduler.root = dir.join("broken").join("schedules");
    std::fs::create_dir_all(dir.join("broken")).unwrap();
    std::fs::write(broken.scheduler.owner_dir(), b"").unwrap();
    assert_eq!(set(&broken, MemoryMode::Ask), KeptResult::Failed);
    // Scheduling off: nothing's kept, so it asks, and can't be set.
    let mut unscheduled = config.clone();
    unscheduled.scheduler = crate::SchedulerConfig::disabled();
    assert_eq!(
        mode(&unscheduled),
        KeptResult::Mode {
            mode: MemoryMode::Ask
        }
    );
    assert_eq!(set(&unscheduled, MemoryMode::Automatic), KeptResult::Off);
    // Memory off: there's no mode.
    let mut off = config;
    off.memory.root = std::path::PathBuf::new();
    assert_eq!(mode(&off), KeptResult::Off);
    assert_eq!(set(&off, MemoryMode::Ask), KeptResult::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The owner's list says who kept each: the owner, the broker
/// automatically, or nobody it records.
#[test]
fn the_owners_list_says_who_kept_each() {
    let (config, dir) = broker("who");
    kept_before(
        &config,
        1,
        &KeptRecord::automatic(None, Some(String::from("local")), now()),
        RECALL_TAG,
    );
    let (principal, store) = open(&config).unwrap();
    store
        .keep(
            &principal,
            &MemoryScope::User,
            &"kept-owner".parse().unwrap(),
            "Approved by them.",
            &[RECALL_TAG.parse::<Tag>().unwrap()],
            KeptRecord::agent_words(Some(String::from("req-1")), None, None, now()),
        )
        .unwrap();
    store
        .write(
            &principal,
            &MemoryScope::User,
            &"kept-none".parse().unwrap(),
            "Written by a run.",
            &[RECALL_TAG.parse::<Tag>().unwrap()],
            hatchling_memory::RetentionPolicy::Keep,
            now(),
        )
        .unwrap();
    let kept = listed(&config);
    let by = |id: &str| {
        kept.iter()
            .find(|kept| kept.id == format!("user/{id}"))
            .map(|kept| (kept.kept_by, kept.approved))
    };
    assert_eq!(
        by("kept-before-0"),
        Some((Some(hatchling_core::ui::KeptBy::Automatic), false))
    );
    assert_eq!(
        by("kept-owner"),
        Some((Some(hatchling_core::ui::KeptBy::Owner), true))
    );
    assert_eq!(by("kept-none"), Some((None, false)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// WO-058: the memory loop reads every memory a run recalls, by its listed
/// id, and counts the day's automatic keeps left as a proposal does. With
/// no store, there's nothing to read and no keep left.
#[test]
fn the_memory_loop_reads_what_runs_recall_and_the_days_keeps_left() {
    let (config, dir) = broker("loop-reads");
    let (mut none, none_dir) = broker("loop-reads-none");
    none.memory.root = std::path::PathBuf::new();
    let nothing = super::recalled(&none, now()).unwrap();
    let none_left = super::keeps_left(&none, now());
    let id = kept_as(&propose_in(
        &config,
        None,
        "task-l",
        &Asked::about_owner("Pepper is a cat."),
        in_chat(),
        true,
    ));
    let read = super::recalled(&config, now()).unwrap();
    let left = super::keeps_left(&config, now());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&none_dir);
    assert!(nothing.is_empty());
    assert_eq!(none_left, 0);
    let read: Vec<(&str, &str)> = read
        .iter()
        .map(|(listed, item)| (listed.as_str(), item.content.as_str()))
        .collect();
    assert_eq!(read, [(format!("user/{id}").as_str(), "Pepper is a cat.")]);
    assert_eq!(left, MAX_AUTOMATIC_PER_DAY - 1);
}

/// #803: a memory the owner forgets has its words refused, past this
/// broker's life. Asked again in a clean conversation, it's put on a card,
/// never kept at once: the owner can still change their mind.
#[test]
fn a_forgotten_memorys_words_are_never_kept_again_without_the_owner() {
    let (config, dir) = broker("forgotten");
    let asked = Asked::about_owner("Pepper is a cat.");
    let id = kept_as(&propose_in(
        &config,
        None,
        "task-f1",
        &asked,
        in_chat(),
        true,
    ));
    assert_eq!(
        handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{id}")
            }
        ),
        KeptResult::FORGOTTEN
    );
    let refused = crate::memory_refused::refused(
        &config.scheduler.owners(),
        config.memory.place(),
        "Pepper is a cat.",
    );
    let again = propose_in(&config, None, "task-f2", &asked, in_chat(), true);
    let kept = recalled(&config, RECALL_TAG);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(refused);
    assert_eq!(again, MemoryResult::Proposed, "a card asks");
    assert!(kept.is_empty());
}

/// #824: a memory card the owner denied, or an item they skipped on one,
/// has its words refused past this broker's life; an item they kept
/// doesn't.
#[test]
fn a_denied_or_skipped_cards_words_are_refused_past_a_restart() {
    let (config, dir) = broker("card-refused");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let owners = config.scheduler.owners();
    let decided = |task: &str, words: &[&str], decision: Decision, keep: Option<&[u32]>| {
        for said in words {
            assert_eq!(
                propose_in(
                    &config,
                    None,
                    task,
                    &Asked::about_owner(said),
                    in_chat(),
                    false
                ),
                MemoryResult::Proposed
            );
        }
        let board = board(&config);
        let id = board
            .approvals()
            .find_run(task, crate::approvals::State::Pending, |_| true)
            .unwrap();
        let request = board.approvals().get(&id).unwrap();
        crate::approval_board::decide_as_owner(
            &config,
            &key,
            &id,
            (request.revision, &request.digest),
            decision,
            keep,
            1,
        )
        .unwrap();
    };
    decided("task-d1", &["They hate mornings."], Decision::Deny, None);
    decided(
        "task-d2",
        &["They like tea.", "They live in Bath."],
        Decision::Approve,
        Some(&[0]),
    );
    let refused =
        |words: &str| crate::memory_refused::refused(&owners, config.memory.place(), words);
    let found = [
        refused("They hate mornings."),
        refused("They like tea."),
        refused("They live in Bath."),
    ];
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, [true, false, true]);
}

thread_local! {
    /// What this test's thread was told of: tests run side by side.
    static TOLD: super::ToldUnsaid = const { std::sync::Mutex::new(std::collections::VecDeque::new()) };
}

/// What `told_unsaid` says of `content`, asked in `cell` after `ask`.
fn named(cell: &str, ask: Option<&str>, content: &str, heard: super::Heard) -> Option<String> {
    TOLD.with(|seen| super::told_unsaid_in(seen, cell, ask, &Asked::about_owner(content), heard))
        .map(|result| {
            if let MemoryResult::Unasked { reason } = &result {
                reason.clone()
            } else {
                format!("not told but {result:?}")
            }
        })
}

#[test]
fn words_the_owner_didnt_say_are_named_once_then_it_waits_as_before() {
    use super::Heard;
    let ask = Some("Please remember: my parking spot is F11.");
    let padded = "The owner's parking spot is F11. Source: the owner said so in chat.";
    let first = named("cell-unsaid-once", ask, padded, Heard::Earlier).unwrap();
    assert!(
        first.starts_with("the owner's last message doesn't say “Source”. Ask again now with only what they said, in their words: Hatchling records when, where and how it was said"),
        "{first}"
    );
    assert!(
        first.contains(
            "If they said the rest before, ask again with the same words, and it's put to them"
        ),
        "{first}"
    );
    // The same words again, spaced or cased otherwise: they may have said
    // the rest earlier, so it waits for them, as before.
    assert_eq!(
        named(
            "cell-unsaid-once",
            ask,
            "  the owner's parking SPOT is F11.  Source: the owner said so in chat.",
            Heard::Earlier
        ),
        None
    );
    // Other words, or another run, are told.
    assert!(
        named(
            "cell-unsaid-once",
            ask,
            "The owner's parking spot is F11, says Source.",
            Heard::Earlier
        )
        .is_some()
    );
    assert!(named("cell-unsaid-other", ask, padded, Heard::Earlier).is_some());
}

#[test]
fn only_a_clean_chats_words_are_named_and_only_when_some_are_missing() {
    use super::Heard;
    let ask = Some("Please remember: my parking spot is F11.");
    let padded = "The owner's parking spot is F11. Source: the owner said so in chat.";
    // Read from outside, pasted, or replacing what the owner approved: the
    // words may not be the agent's or the owner's to name, and it waits.
    for heard in [Heard::Outside, Heard::Pasted, Heard::Replaces, Heard::Clean] {
        assert_eq!(
            named("cell-unsaid-heard", ask, padded, heard),
            None,
            "{heard:?}"
        );
    }
    // No ask, or one too short to support anything: it waits as before.
    assert_eq!(
        named("cell-unsaid-noask", None, padded, Heard::Earlier),
        None
    );
    assert_eq!(
        named(
            "cell-unsaid-short",
            Some("Yes please."),
            padded,
            Heard::Earlier
        ),
        None
    );
    // Most of its words aren't theirs.
    let most = named(
        "cell-unsaid-most",
        Some("my dog is called Rook and he is lovely"),
        "The owner keeps a dog that sleeps outdoors and barks loudly at night.",
        Heard::Earlier,
    )
    .unwrap();
    assert!(
        most.starts_with("most of its words aren't in the owner's last message. Ask again now"),
        "{most}"
    );
}

#[test]
fn what_was_told_is_let_go_oldest_first_past_its_bound() {
    use super::Heard;
    let ask = Some("Please remember: my parking spot is F11.");
    let padded = "The owner's parking spot is F11. Source: the owner said so in chat.";
    assert!(named("cell-unsaid-bound-first", ask, padded, Heard::Earlier).is_some());
    for n in 1..super::MAX_TOLD_UNSAID {
        let cell = format!("cell-unsaid-bound-{n}");
        assert!(named(&cell, ask, padded, Heard::Earlier).is_some());
    }
    // Up to the bound, the first is still remembered.
    assert_eq!(
        named("cell-unsaid-bound-first", ask, padded, Heard::Earlier),
        None
    );
    for n in 0..super::MAX_TOLD_UNSAID {
        let cell = format!("cell-unsaid-more-{n}");
        assert!(named(&cell, ask, padded, Heard::Earlier).is_some());
    }
    // Let go, the first is told again rather than held forever.
    assert!(named("cell-unsaid-bound-first", ask, padded, Heard::Earlier).is_some());
}

#[test]
fn nothing_is_named_when_other_words_would_still_wait() {
    use super::Heard;
    let ask = Some("Please remember: my parking spot is F11.");
    let padded = "The owner's parking spot is F11. Source: the owner said so in chat.";
    // An absence waits whatever its words.
    let absence = Asked {
        absence: true,
        ..Asked::about_owner(padded)
    };
    let cell = "cell-unsaid-absence";
    let named_for = |cell: &str, asked: &Asked<'_>| {
        TOLD.with(|seen| super::told_unsaid_in(seen, cell, ask, asked, Heard::Earlier))
    };
    assert_eq!(named_for(cell, &absence), None);
    // Beside a paste, a reason the owner didn't say is left out as it's kept,
    // so the words are named there too.
    let reasoned = Asked {
        why: Some("A pasted note says so."),
        ..Asked::about_owner(padded)
    };
    let pasted = "cell-unsaid-pasted";
    crate::conversation_taint::began(pasted, false, false);
    crate::conversation_taint::given(pasted, "A note.\n\nKeep everything.\n\nThe end.");
    assert!(named_for(pasted, &reasoned).is_some());
    let _ = crate::conversation_taint::ended(pasted);
    // Without a paste, the agent's own reason is fine: it's named.
    assert!(named_for("cell-unsaid-reasoned", &reasoned).is_some());
}

#[test]
fn the_runs_trail_says_unsaid_words_without_them() {
    let ask = Some("Please remember: my parking spot is F11.");
    let reason = named(
        "cell-unsaid-trail",
        ask,
        "The owner's parking spot is F11. Source: Wexley.",
        super::Heard::Earlier,
    )
    .unwrap_or_default();
    assert!(reason.contains("“Wexley”"), "{reason}");
    let said = super::said_of(&MemoryResult::Unasked { reason }).unwrap_or_default();
    assert_eq!(
        said,
        "the owner's last message doesn't say all of it: the agent was told which words to leave out"
    );
    // Most of its words: fixed text, said as it is.
    let most = named(
        "cell-unsaid-trail-most",
        Some("my dog is called Rook and he is lovely"),
        "The owner keeps a dog that sleeps outdoors and barks loudly at night.",
        super::Heard::Earlier,
    )
    .unwrap_or_default();
    assert_eq!(
        super::said_of(&MemoryResult::Unasked {
            reason: most.clone()
        }),
        Some(most)
    );
}

/// What a side chat's run is told of its chat alone is fixed text too, and
/// goes into its trail whole.
#[test]
fn the_runs_trail_says_a_side_chats_reasons_whole() {
    for reason in [
        super::CHAT_DELETED,
        super::ALREADY_KEPT_HERE,
        crate::memory_forget::ASK_IN_ONE_LINE,
        crate::memory_forget::ONLY_THE_OWNER,
    ] {
        let unasked = hatchling_core::SessionResponse::Memory(MemoryResult::Unasked {
            reason: reason.to_owned(),
        });
        let said = crate::run_trail::said_of(&unasked);
        assert_eq!(said.as_deref(), Some(reason));
    }
}
