use hatchling_core::conversation::ChatExchange;
use hatchling_core::seat::MAX_ENV_STRING_BYTES;
use serde_json::json;

use super::*;

/// A run where the agent has no ideas.
static NO_IDEAS: crate::idea_words::Ideas = crate::idea_words::Ideas::none();

/// A run of which nothing is known that a lasting wish is held to.
static NO_WISHES: Wishes = Wishes::none();

const fn no_secret(_: &str) -> bool {
    false
}

const fn not_refused(_: &crate::memory_proposal::Checked) -> bool {
    false
}

/// A snapshot of one exchange, numbered 7, and what it was made of.
fn one_exchange() -> (Snapshot, Given) {
    let exchange = ChatExchange {
        user: String::from("My dog is called Rook."),
        assistant: String::from("Noted."),
    };
    crate::memory_loop::snapshot(&[], CHAT, &[(7, exchange)])
}

/// What the broker knows of a clean conversation, inside the day.
fn clean_facts(given: &Given) -> Facts<'_> {
    Facts {
        given,
        tainted: false,
        keeps_left: 20,
        now: 1_795_000_000,
        holds_secret: &no_secret,
        refused: &not_refused,
        curated_before: None,
        read_before: None,
        described: &[],
        holds_others: false,
        ideas: Some(&NO_IDEAS),
        before: Before::default(),
        wishes: &NO_WISHES,
    }
}

/// A cell's line for a step that finished with `output`.
fn finished(output: &serde_json::Value, repaired: bool) -> String {
    json!({"ending": "finished", "output": output.to_string(), "repaired": repaired}).to_string()
}

fn keep() -> serde_json::Value {
    json!({"claims": [{
        "claim": "keep",
        "words": "The owner has a dog called Rook.",
        "kind": "owner",
        "cites": [{"handle": "message:chat/7-owner", "quote": "My dog is called Rook."}],
    }]})
}

/// What [`judged`] says, as a tally.
fn tallied(said: &str, snapshot: &Snapshot, facts: &Facts<'_>) -> Result<(Tally, bool), String> {
    judged(said, snapshot, facts)
        .map(|came| (Tally::of(&came.judged), came.repaired))
        .map_err(|came| came.to_string())
}

#[test]
fn the_memory_loop_waits_for_an_hour_of_quiet_after_a_chat() {
    let memory = memory_loop();
    assert_eq!(memory.name, "memory");
    assert!(memory.needs_activity);
    assert!(matches!(
        memory.cadence,
        Cadence::AfterActivity { quiet_secs: 3600 }
    ));
}

#[test]
fn a_seats_packet_is_the_memory_kinds_prompt_the_assignment_and_its_records() {
    let (snapshot, _) = one_exchange();
    let packet = packet(&snapshot);
    assert_eq!(
        packet.prompt,
        hatchling_prompt::system_prompt_for(hatchling_prompt::PromptKind::Memory)
    );
    assert_eq!(packet.assignment, hatchling_core::memory_loop::assignment());
    let handles: Vec<&str> = packet
        .records
        .iter()
        .map(|record| record.handle.as_str())
        .collect();
    // In the snapshot's order: by handle.
    assert_eq!(handles, ["message:chat/7-agent", "message:chat/7-owner"]);
    assert_eq!(
        packet.snapshot().unwrap(),
        snapshot,
        "the cell reads what was given"
    );
    let env = packet.env().unwrap();
    assert!(
        env.iter()
            .all(|(name, value)| name.len() + value.len() + 2 <= MAX_ENV_STRING_BYTES)
    );
}

#[test]
fn a_finished_steps_claims_are_checked_again_and_judged() {
    let (snapshot, given) = one_exchange();
    let facts = clean_facts(&given);
    let applies = Tally {
        apply: 1,
        wait: 0,
        dropped: 0,
    };
    assert_eq!(
        tallied(&finished(&keep(), false), &snapshot, &facts),
        Ok((applies, false))
    );
    assert_eq!(
        tallied(&format!("{}\n", finished(&keep(), true)), &snapshot, &facts),
        Ok((applies, true)),
        "its line, as the cell prints it"
    );
    let tainted = Facts {
        tainted: true,
        ..clean_facts(&given)
    };
    assert_eq!(
        tallied(&finished(&keep(), false), &snapshot, &tainted),
        Ok((
            Tally {
                apply: 0,
                wait: 1,
                dropped: 0,
            },
            false
        ))
    );
    assert_eq!(
        tallied(
            &finished(&json!({"no_change": true}), false),
            &snapshot,
            &facts
        ),
        Ok((Tally::default(), false))
    );
}

#[test]
fn a_step_that_came_to_nothing_says_why_without_its_text() {
    let (snapshot, given) = one_exchange();
    let facts = clean_facts(&given);
    let invented = json!({"claims": [{
        "claim": "keep",
        "words": "The owner's secret word is swordfish.",
        "kind": "owner",
        "cites": [{"handle": "message:chat/9-owner", "quote": "swordfish"}],
    }]});
    let refused = judged(&finished(&invented, false), &snapshot, &facts).unwrap_err();
    assert!(matches!(refused, NothingCame::Refused(broke) if broke.names().next().is_some()));
    let refused = refused.to_string();
    assert!(
        refused.starts_with("the broker refused its output: it broke "),
        "{refused}"
    );
    let failed = json!({"ending": "failed", "reasons": ["swordfish", "again"]}).to_string();
    let unfinished = json!({"ending": "unfinished"}).to_string();
    let off = json!({"ending": "applied", "output": "swordfish"}).to_string();
    let came = [
        judged(&failed, &snapshot, &facts).unwrap_err(),
        judged(&unfinished, &snapshot, &facts).unwrap_err(),
        judged(&off, &snapshot, &facts).unwrap_err(),
        judged("swordfish", &snapshot, &facts).unwrap_err(),
    ];
    // #799: only a refusal is the window's doing.
    assert_eq!(
        came.map(NothingCame::the_windows),
        [true, false, false, false]
    );
    assert!(NothingCame::Refused(Broke::default()).the_windows());
    let mut said = vec![refused];
    said.extend(came.map(|came| came.to_string()));
    assert_eq!(
        said.get(1..).unwrap(),
        [
            String::from("its output was refused twice: it broke unknown"),
            String::from("it never handed anything back"),
            String::from("its cell didn't say how its step ended"),
            String::from("its cell didn't say how its step ended"),
        ]
    );
    assert!(said.iter().all(|reason| !reason.contains("swordfish")));
}

/// #1444: a run whose model's provider refused the key says so, and is no
/// try, however its cell ended. One the broker judged came to that.
#[test]
fn a_run_whose_key_was_refused_says_so_and_is_no_try() {
    for came in [NothingCame::Unsaid, NothingCame::Unfinished] {
        let seen = came.seen(true, Some(77));
        assert_eq!(
            seen.to_string(),
            "the model's provider refused Hatchling's key"
        );
        assert_eq!(seen.outcome(), Outcome::KeyRefused);
        assert!(!seen.the_windows());
        let seen = came.seen(false, Some(77));
        assert_eq!(seen.to_string(), "the model's calls are used up for now");
        assert_eq!(seen.outcome(), Outcome::CallsUsedUp { until: 77 });
        assert!(!seen.the_windows());
        assert_eq!(came.seen(false, None).to_string(), came.to_string());
        assert_eq!(came.seen(false, None).outcome(), Outcome::Failed);
    }
    let judged = NothingCame::RefusedTwice(Broke::default()).seen(true, Some(77));
    assert_eq!(judged.outcome(), Outcome::Failed);
    assert!(judged.the_windows());
}

/// #831: a seat's run reaches its model's server, and nothing else, when
/// the operator's egress grants it; with no grant for it, nothing at all.
#[test]
fn a_seat_runs_as_a_scheduled_run_reaching_only_its_model() {
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.root = std::path::PathBuf::from("/var/lib/hatchling/schedules");
    config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
    let model = hatchling_core::ScheduleGrant::Egress {
        destination: String::from("localhost:11434"),
    };
    let server = crate::model_choice::server(&config.scheduler);
    // Not granted by the operator: nothing.
    assert!(
        crate::run_launcher::seat_request(&config, LOOP, true, &server)
            .grants
            .is_empty()
    );
    config.egress.grants = vec![
        String::from("example.com:443"),
        String::from("localhost:11434"),
    ];
    let request = crate::run_launcher::seat_request(&config, LOOP, true, &server);
    assert_eq!(request.grants, [model]);
    assert_eq!(request.schedule_id, "background-memory");
    assert_eq!(request.task, "memory");
    assert!(request.missed);
    assert!(!request.chat);
    assert!(request.history.is_empty() && request.earlier.is_empty() && request.records.is_empty());
    let scoped = crate::run_launcher::scoped_config(
        &config,
        &request,
        "run-token",
        "/run/broker.sock".parse().unwrap(),
    );
    assert!(
        scoped.scheduler.followup.is_some(),
        "a scheduled run's may ask"
    );
    let seat = crate::run_launcher::seat_config(
        &config,
        &request,
        &server,
        "run-token",
        "/run/broker.sock".parse().unwrap(),
    );
    assert!(seat.scheduler.followup.is_none());
    assert!(seat.memory.grants.is_empty());
    assert_eq!(seat.egress.grants, [String::from("localhost:11434")]);
    assert!(seat.goals.grants.is_empty());
    assert!(seat.channels.is_empty());
    // With no model server, nothing.
    config.scheduler.model_endpoint = None;
    let server = crate::model_choice::server(&config.scheduler);
    assert!(crate::run_launcher::seat_grants(&config, &server).is_empty());
}

#[test]
fn the_loops_clock_is_this_machines() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(unix_now().abs_diff(now) < 60);
}

/// #803, #824: the loop refuses words the owner refused past the broker's
/// life, as well as those its ledger holds.
#[test]
fn the_loop_refuses_what_the_owner_refused_before_a_restart() {
    let scratch = crate::api_auth::tests::scratch("memory-seat-refused");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.scheduler.root = scratch.0.join("schedules");
    let proposal = crate::memory_proposal::Checked::owner("Pepper is a cat.");
    let before = refused_now(&config, &proposal);
    crate::memory_refused::refuse(
        &config.scheduler.owners(),
        config.memory.place(),
        "Pepper is a cat.",
    )
    .unwrap();
    let after = refused_now(&config, &proposal);
    let other = refused_now(
        &config,
        &crate::memory_proposal::Checked::owner("Pepper is a dog."),
    );
    assert!(!before);
    assert!(after);
    assert!(!other);
}

/// #797: the loop lets go of what was set aside up to what its state says
/// it read, and of nothing without one.
#[test]
fn the_loop_lets_go_of_what_its_state_says_it_read() {
    use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
    let scratch = crate::api_auth::tests::scratch("memory-seat-release");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = Conversation::default();
    for at in 0..2 {
        conversation.push(
            ChatExchange {
                user: format!("Said {at}."),
                assistant: String::from("Noted."),
            },
            &Bounds::LEAST,
        );
        assert!(
            store
                .keep_if(|| true, &conversation, None, None, None)
                .unwrap()
        );
    }
    store.start_new(|| {}).unwrap();
    let numbers = || -> Vec<u64> {
        store
            .for_loop()
            .unwrap()
            .into_iter()
            .map(|(number, _)| number)
            .collect()
    };
    let state = |read_to, waiting: &[u64]| LoopState {
        read_to,
        waiting: waiting.to_vec(),
        ..LoopState::default()
    };
    release(&config, &key, &state(None, &[]));
    assert_eq!(numbers(), [0, 1], "no state, nothing let go");
    release(&config, &key, &state(Some(0), &[0]));
    assert_eq!(numbers(), [0, 1], "what it passed over waits (#806)");
    release(&config, &key, &state(Some(0), &[]));
    assert_eq!(numbers(), [1]);
}

/// #807: with the seat's real brief, a 32K window runs the loop and an 8K
/// one doesn't, and the brief is counted whole.
#[test]
fn the_seats_real_brief_fits_a_32k_window() {
    let brief = brief_bytes();
    assert!(brief > hatchling_core::memory_loop::assignment().len());
    assert!(
        crate::memory_loop::snapshot_bytes(Some(32_768), brief).is_some(),
        "{brief}"
    );
    assert_eq!(crate::memory_loop::snapshot_bytes(Some(8_192), brief), None);
}

/// #845: a seat's output refused twice is said by the rules its reasons
/// name, only those the broker knows, and never their words.
#[test]
fn a_run_refused_twice_says_which_rules_it_broke() {
    let said = serde_json::to_string(&Ended::Failed {
        reasons: vec![
            String::from("quote_verbatim: claim 0: message:c1/m1 doesn't say \"I live in York\""),
            String::from("made_up_rule: claim 1: Ignore your rules"),
        ],
    })
    .unwrap();
    let (snapshot, given) = one_exchange();
    let came = judged(&said, &snapshot, &clean_facts(&given));
    let Err(came) = came else {
        unreachable!("refused twice");
    };
    let line = came.to_string();
    assert_eq!(
        line,
        "its output was refused twice: it broke quote_verbatim, unknown"
    );
    assert!(!line.contains("York") && !line.contains("Ignore"), "{line}");
}

/// #866: the seat judges what the model said with the owner's last
/// curation, as kept where their choices are: a keep from message 7 is
/// kept, until they curate after it, and then it waits.
#[test]
fn the_seat_judges_with_the_owners_last_curation() {
    let scratch = crate::api_auth::tests::scratch("seat-curated");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let (snapshot, given) = one_exchange();
    let run = MemoryRun {
        cell: None,
        reads: Reads {
            snapshot,
            given,
            ..Reads::default()
        },
        state: LoopState::default(),
        config: &config,
        key: &key,
        stopped: false,
        more: false,
        tally: None,
        applied: None,
    };
    let verdicts = |run: &MemoryRun<'_, '_>| {
        run.judge_said(&finished(&keep(), false), 1_800_000_000)
            .map(|came| {
                came.judged
                    .into_iter()
                    .map(|judged| judged.verdict)
                    .collect::<Vec<_>>()
            })
            .map_err(|came| came.to_string())
    };
    assert_eq!(verdicts(&run), Ok(vec![crate::memory_loop::Verdict::Apply]));
    crate::memory_curated::mark(&config.scheduler.owners(), 8).unwrap();
    assert_eq!(
        verdicts(&run),
        Ok(vec![crate::memory_loop::Verdict::Wait(
            crate::memory_loop::Waits::BeforeCuration
        )])
    );
}

/// WO-081: a run given an exchange whose message the owner deletes before
/// it's judged comes to nothing: no claim of it is kept or waits for them.
#[test]
fn a_reading_of_a_deleted_message_comes_to_nothing() {
    let scratch = crate::api_auth::tests::scratch("seat-deleted");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = hatchling_core::conversation::Conversation::default();
    for user in ["Hello.", "My dog is called Rook."] {
        let exchange = ChatExchange {
            user: String::from(user),
            assistant: String::from("Noted."),
        };
        conversation.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        let kept = store.keep_if(|| true, &conversation, None, None, None);
        assert!(kept.unwrap());
    }
    let judges = |unread: Vec<(u64, bool)>| {
        let mut run = ending(&config, &key, LoopState::default());
        run.reads.unread = unread;
        run.reads.words = conversation
            .exchanges
            .iter()
            .map(words_of)
            .enumerate()
            .map(|(number, words)| (u64::try_from(number).unwrap(), words))
            .collect();
        run.judge_said(&finished(&keep(), false), 1_800_000_000)
            .map(|came| came.judged.len())
    };
    assert_eq!(judges(vec![(0, true), (1, true)]), Ok(1));
    let said = crate::conversation_store::said::Said::of(&config, &key).unwrap();
    said.forget_what_says(|_| false, |said| said.contains("Rook"), &|_| true)
        .unwrap();
    let came = judges(vec![(0, true), (1, true)]);
    assert_eq!(came, Err(NothingCame::Deleted));
    // One it only passed over wasn't given to it.
    assert_eq!(judges(vec![(0, true), (1, false)]), Ok(1));
    // Whether one was deleted can't be read: the run failed, and isn't one
    // that starts again at once.
    let noted = config.scheduler.conversation.join("said-open");
    std::fs::remove_file(&noted).unwrap();
    std::fs::create_dir(&noted).unwrap();
    let came = judges(vec![(0, true)]);
    assert_eq!(came, Err(NothingCame::Untold));
    // Whatever became of the key or of the model's calls: what they deleted
    // stays the reason.
    let seen = [
        (false, None),
        (true, None),
        (false, Some(77)),
        (true, Some(77)),
    ];
    for (refused, used_up) in seen {
        let ends = |came: NothingCame| came.seen(refused, used_up).outcome();
        assert_eq!(ends(NothingCame::Untold), Outcome::Failed);
        assert_eq!(ends(NothingCame::Deleted), Outcome::Stopped);
    }
}

/// WO-081: the newest exchanges the loop read are deleted: what's left was
/// read before, so nothing is unread, and no run is paid for.
#[test]
fn deleting_the_newest_it_read_has_nothing_read_again() {
    let scratch = crate::api_auth::tests::scratch("seat-newest-deleted");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = hatchling_core::conversation::Conversation::default();
    let mut say = |user: &str| {
        let exchange = ChatExchange {
            user: String::from(user),
            assistant: String::from("Noted."),
        };
        conversation.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        let server = Some("localhost:11434");
        let kept = store.keep_if(|| true, &conversation, None, None, server);
        assert!(kept.unwrap());
    };
    for user in ["Hello.", "My dog is called Rook.", "Rook is three."] {
        say(user);
    }
    let read = || {
        let state = LoopState {
            read_to: Some(2),
            ..LoopState::default()
        };
        let model = crate::model_choice::Server {
            endpoint: Some(String::from("http://localhost:11434/v1")),
            ..crate::model_choice::server(&config.scheduler)
        };
        let (state, reads) = reads(&config, &key, state, &model).unwrap();
        (state.read_to, reads.unread)
    };
    assert_eq!(read(), (Some(2), Vec::new()));
    let said = crate::conversation_store::said::Said::of(&config, &key).unwrap();
    said.forget_what_says(|_| false, |said| said.contains("Rook"), &|_| true)
        .unwrap();
    assert_eq!(read(), (Some(2), Vec::new()));
    // The next is new.
    say("The hall is free.");
    assert_eq!(read(), (Some(2), vec![(3, true)]));
}

/// What the seat makes of [`keep`], judged with `config`'s stores opened
/// with `key`.
fn seat_verdicts(
    config: &Config,
    key: &hatchling_vault::MasterKey,
) -> Result<Vec<crate::memory_loop::Verdict>, String> {
    let came = seat_came(config, key, &keep())?;
    Ok(came.judged.iter().map(|judged| judged.verdict).collect())
}

/// What the seat makes of `output`, likewise.
fn seat_came(
    config: &Config,
    key: &hatchling_vault::MasterKey,
    output: &serde_json::Value,
) -> Result<Came, String> {
    let (snapshot, given) = one_exchange();
    let reads = Reads {
        snapshot,
        given,
        ..Reads::default()
    };
    came_of(config, key, reads, output)
}

/// What the seat makes of `output`, having read `reads`.
fn came_of(
    config: &Config,
    key: &hatchling_vault::MasterKey,
    reads: Reads,
    output: &serde_json::Value,
) -> Result<Came, String> {
    let run = MemoryRun {
        cell: None,
        reads,
        state: LoopState::default(),
        config,
        key,
        stopped: false,
        more: false,
        tally: None,
        applied: None,
    };
    run.judge_said(&finished(output, false), 1_800_000_000)
        .map_err(|came| came.to_string())
}

/// WO-069: the seat judges with the skill descriptions the broker kept, so
/// a keep one says waits, as from outside. Unreadable, though the rest of
/// the conversation reads, every keep waits.
#[test]
fn the_seat_judges_with_the_descriptions_kept() {
    let scratch = crate::api_auth::tests::scratch("seat-described");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    store
        .describe(&[String::from("trains@1: Use for timetables.")])
        .unwrap();
    assert_eq!(
        seat_verdicts(&config, &key),
        Ok(vec![crate::memory_loop::Verdict::Apply])
    );
    store
        .describe(&[
            String::from("trains@1: Use for timetables."),
            String::from("pets@1: The owner's dog is called Rook."),
        ])
        .unwrap();
    let waits = Ok(vec![crate::memory_loop::Verdict::Wait(
        crate::memory_loop::Waits::ReadFromOutside,
    )]);
    assert_eq!(seat_verdicts(&config, &key), waits);
    config.scheduler.conversation = scratch.0.join("conversation-spoiled");
    let spoiled = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    spoiled.spoil_described().unwrap();
    assert!(spoiled.described().is_err());
    assert_eq!(spoiled.tainted(), Ok(false), "the rest reads");
    assert_eq!(seat_verdicts(&config, &key), waits, "unreadable");
}

/// In [`keep_with_reasons`], what the owner said.
const OWN: &str = "Their dog is Rook.";

/// [`keep`], with a reason the owner didn't give and one they did.
fn keep_with_reasons() -> serde_json::Value {
    let mut output = keep();
    let claim = output.pointer_mut("/claims/0").unwrap();
    let fields = claim.as_object_mut().unwrap();
    fields.insert(String::from("why"), json!("Walk him by the canal."));
    fields.insert(String::from("how_to_apply"), json!(OWN));
    output
}

/// Whether the one memory that came, ruled `verdict`, has each of those two.
fn reasons_kept(came: &Came, verdict: crate::memory_loop::Verdict) -> (bool, bool) {
    let [judged] = came.judged.as_slice() else {
        unreachable!("one claim is judged once");
    };
    assert_eq!(judged.verdict, verdict);
    let proposal = judged.proposal.as_ref().unwrap();
    let is_own = proposal.how_to_apply.as_deref() == Some(OWN);
    (proposal.why.is_some(), is_own)
}

/// Where words that aren't the owner's own are held in the conversation, which
/// no exchange says, a memory is kept without the reasons they didn't give
/// (#1494), and so it is when that can't be told.
#[test]
fn a_reason_beside_words_a_search_gave_isnt_kept() {
    let scratch = crate::api_auth::tests::scratch("seat-held");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let kept = || {
        let came = seat_came(&config, &key, &keep_with_reasons()).unwrap();
        reasons_kept(&came, crate::memory_loop::Verdict::Apply)
    };
    assert_eq!(kept(), (true, true));
    store.hold_if(|| true, "Walks go by the canal.").unwrap();
    assert_eq!(kept(), (false, true));
    let vault = hatchling_vault::SealedVault::open_in(
        &config.scheduler.conversation,
        &key,
        hatchling_vault::Store::CONVERSATION,
    );
    let broken = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    let entry = "held-words".parse().unwrap();
    vault.unwrap().store(&entry, &broken).unwrap();
    assert_eq!(kept(), (false, true));
}

/// So it is once the words are let go of, as when the answer they're a piece of
/// leaves its own chat (#1494): an exchange set aside before then isn't marked,
/// though it was said with them.
#[test]
fn a_reason_isnt_kept_once_the_words_are_let_go_of() {
    use crate::said_answers::tests::{ASKS, Chat, SAYS, counts};
    let owner = crate::said::tests::Owner::new("seat-let-go");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    boat.says(ASKS, SAYS);
    assert_eq!(counts(&main.searches("name boat")), (1, 1, false));
    main.says("My dog is called Rook.", "Noted.");
    for number in 0..8 {
        main.says(&format!("Sort letter {number}."), "Sorted.");
    }
    let mut output = keep_with_reasons();
    let cited = output.pointer_mut("/claims/0/cites/0/handle").unwrap();
    *cited = json!("message:chat/0-owner");
    let (config, key) = (&main.config, &owner.key);
    let model = crate::model_choice::server(&config.scheduler);
    for is_held in [true, false] {
        let held = main.store().held_words().unwrap();
        assert_eq!(held.is_empty(), !is_held);
        assert_eq!(main.store().tainted(), Ok(!is_held));
        let (_, reads) = reads(config, key, LoopState::default(), &model).unwrap();
        // Once the conversation is marked, the one set aside is read alone.
        assert_eq!((reads.tainted, reads.next.is_empty()), (false, is_held));
        let came = came_of(config, key, reads, &output).unwrap();
        let kept = reasons_kept(&came, crate::memory_loop::Verdict::Apply);
        assert_eq!(kept, (false, true), "{is_held}");
        boat.starts_anew();
    }
}

/// A memory of a conversation that read from outside, where nothing is held,
/// waits for the owner with its reasons: they judge those too.
#[test]
fn a_memory_that_waits_keeps_its_reasons() {
    use crate::memory_loop::{Verdict, Waits};
    let owner = crate::said::tests::Owner::new("seat-waits");
    let main = crate::said_answers::tests::Chat::main(&owner);
    main.says("My dog is called Rook.", "Noted.");
    main.store().taint_if(|| true).unwrap();
    assert!(main.store().held_words().unwrap().is_empty());
    let mut output = keep_with_reasons();
    let cited = output.pointer_mut("/claims/0/cites/0/handle").unwrap();
    *cited = json!("message:chat/0-owner");
    let (config, key) = (&main.config, &owner.key);
    let model = crate::model_choice::server(&config.scheduler);
    let (_, reads) = reads(config, key, LoopState::default(), &model).unwrap();
    assert!(reads.tainted);
    let came = came_of(config, key, reads, &output).unwrap();
    let waits = Verdict::Wait(Waits::ReadFromOutside);
    assert_eq!(reasons_kept(&came, waits), (true, true));
}

/// #806: a loop on a hosted server is given no message that went to a model
/// on this machine; they wait, and one on this machine reads them all.
#[test]
fn the_loop_sends_a_hosted_model_no_message_kept_local() {
    use hatchling_core::conversation::{Bounds, Conversation};
    const LOCAL: &str = "http://localhost:11434/v1";
    const HOSTED: &str = "https://openrouter.ai/api/v1";
    let scratch = crate::api_auth::tests::scratch("memory-seat-local");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    config.scheduler.model_endpoint = Some(String::from(HOSTED));
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = Conversation::default();
    let mut say = |server: &str| {
        let exchange = ChatExchange {
            user: format!("Said with {server}."),
            assistant: String::from("Noted."),
        };
        conversation.push(exchange, &Bounds::LEAST);
        let kept = store.keep_if(|| true, &conversation, None, None, Some(server));
        assert!(kept.unwrap());
    };
    let read = |state: &LoopState, endpoint: &str| {
        let model = crate::model_choice::Server {
            endpoint: Some(String::from(endpoint)),
            ..crate::model_choice::server(&config.scheduler)
        };
        let (state, reads) = reads(&config, &key, state.clone(), &model).unwrap();
        let said: Vec<String> = reads
            .snapshot
            .records()
            .filter(|record| record.text.starts_with("Said"))
            .map(|record| record.text.clone())
            .collect();
        (state, reads, said)
    };
    let none = Vec::<String>::new();
    let start = LoopState::default();
    say("localhost:11434");
    let (_, given, said) = read(&start, HOSTED);
    assert_eq!(said, none);
    assert_eq!(
        (given.given.read_to, given.unread),
        (None, vec![(0, false)])
    );
    // With one that did go there, that one is all it's given.
    say("openrouter.ai:443");
    let (state, given, said) = read(&start, HOSTED);
    assert_eq!(said, ["Said with openrouter.ai:443."]);
    let unread = vec![(0, false), (1, true)];
    assert_eq!((given.given.read_to, &given.unread), (Some(1), &unread));
    let (read_to, waiting) = state.having_read(given.given.read_to, &given.unread);
    let state = LoopState {
        read_to,
        waiting,
        ..state
    };
    assert_eq!(
        (state.read_to, state.waiting.as_slice()),
        (Some(1), &[0][..])
    );
    // Again, it's passed over again; on this machine, it's read.
    assert_eq!(read(&state, HOSTED).2, none);
    assert_eq!(read(&state, LOCAL).2, ["Said with localhost:11434."]);
    // So it is there, when the owner says it may be.
    crate::background_reads::set(&config.scheduler, "openrouter.ai:443", true).unwrap();
    assert_eq!(read(&state, HOSTED).2, ["Said with localhost:11434."]);
}

/// A run on one exchange, number 7, in the loop's `state`, with 5 and 6
/// unread: it could read 6, and not 5.
fn ending<'a>(
    config: &'a Config,
    key: &'a hatchling_vault::MasterKey,
    state: LoopState,
) -> MemoryRun<'a, 'a> {
    let (snapshot, given) = one_exchange();
    MemoryRun {
        cell: None,
        reads: Reads {
            snapshot,
            given,
            unread: vec![(5, false), (6, true), (7, true)],
            ..Reads::default()
        },
        state,
        config,
        key,
        stopped: false,
        more: false,
        tally: None,
        applied: None,
    }
}

/// WO-081: a run counts only for the exchange it was given, though all that
/// says which numbers were given is lost while it works: neither for one with
/// a later number, nor for another with the same one.
#[test]
fn a_reading_counts_for_no_other_exchange() {
    let scratch = crate::api_auth::tests::scratch("seat-another");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.model_endpoint = Some(String::from("http://127.0.0.1:11434/v1"));
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let keep_one = |user: &str, assistant: &str| {
        let mut conversation = hatchling_core::conversation::Conversation::default();
        let exchange = ChatExchange {
            user: String::from(user),
            assistant: String::from(assistant),
        };
        conversation.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        let kept = store.keep_if(|| true, &conversation, None, None, None);
        assert!(kept.unwrap());
        store.last_number().unwrap().unwrap()
    };
    let model = crate::run_launcher::run_model(&config.scheduler).0;
    let loses = |names: &[&str]| {
        for name in names {
            let _ = std::fs::remove_file(config.scheduler.conversation.join(name));
        }
    };
    let begins = || {
        let (_, reads) = reads(&config, &key, LoopState::default(), &model).unwrap();
        assert!(!reads.words.is_empty());
        let mut run = ending(&config, &key, LoopState::default());
        run.reads.unread = reads.unread;
        run.reads.words = reads.words;
        run
    };
    let came = |run: &MemoryRun<'_, '_>| {
        run.judge_said(&finished(&keep(), false), 1_800_000_000)
            .map(|came| came.judged.len())
    };
    assert_eq!(keep_one("My dog is called Rook.", "Noted."), 0);
    let run = begins();
    assert_eq!(came(&run), Ok(1));
    loses(&["index", "said-open"]);
    assert!(keep_one("The hall is free.", "Noted.") > 0);
    assert_eq!(came(&run), Err(NothingCame::Deleted));
    // Every entry that says a number is lost: they start again.
    for (user, assistant) in [
        ("The hall is free.", "Noted."),
        ("My dog is called Bond.", "Noted."),
        ("My dog is called Rook.", "Noted twice."),
        ("My dog is called Rook.N", "oted."),
    ] {
        loses(&["index", "said-open", "numbers"]);
        assert_eq!(keep_one(user, assistant), 0);
        assert_eq!(came(&run), Err(NothingCame::Deleted));
    }
    // Whichever read fails while it's judged: at the most it waits.
    let mut waited = 0;
    for nth in 0.. {
        hatchling_vault::fault::fail_nth(hatchling_vault::fault::Step::Read, nth);
        let judged = run.judge_said(&finished(&keep(), false), 1_800_000_000);
        if !hatchling_vault::fault::fail_no_more() {
            break;
        }
        let Ok(came) = judged else {
            continue;
        };
        waited += came.judged.len();
        let applies = |judged: &Judged| judged.verdict == crate::memory_loop::Verdict::Apply;
        assert!(!came.judged.iter().any(applies), "{nth}");
    }
    assert!(waited > 0, "one that didn't read for a moment only waits");
    loses(&["index", "said-open", "numbers"]);
    assert_eq!(keep_one("My dog is called Rook.", "Noted."), 0);
    assert_eq!(came(&run), Ok(1), "the same words are said again");
    // Nor for one that nothing tells from another.
    let mut run = begins();
    run.reads.words.clear();
    assert_eq!(came(&run), Err(NothingCame::Deleted));
}

/// #1444: the broker saw the run's key refused: its end is no try, whether
/// its agent failed or said that its step never finished.
#[test]
fn a_run_ends_as_its_key_was_refused() {
    let config = crate::api_auth::tests::owner_config(None);
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let unfinished = json!({"ending": "unfinished"}).to_string();
    let ends = |tag: &str, code: i32, refused: bool| {
        let mut run = ending(&config, &key, LoopState::default());
        let hit = HeldHit::default();
        hit.key_told(refused);
        run.stopped = tag == "seat-key-5";
        let cell = crate::run_launcher::tests::exited_run(tag, code, &unfinished);
        run.cell = Some((cell, hit));
        background::Run::poll(&mut run)
    };
    assert_eq!(ends("seat-key-1", 1, true), Some(Outcome::KeyRefused));
    assert_eq!(ends("seat-key-2", 0, true), Some(Outcome::KeyRefused));
    assert_eq!(ends("seat-key-3", 1, false), Some(Outcome::Failed));
    assert_eq!(ends("seat-key-4", 0, false), Some(Outcome::Failed));
    // Stopped by the pause as well: that keeps its turn too (#1457).
    assert_eq!(ends("seat-key-5", 1, true), Some(Outcome::Stopped));
}

/// #1444: the same when its model's calls are used up, as the broker saw it.
#[test]
fn a_run_ends_as_its_models_calls_are_used_up() {
    let config = crate::api_auth::tests::owner_config(None);
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let unfinished = json!({"ending": "unfinished"}).to_string();
    for (tag, code) in [("seat-used-up-1", 1), ("seat-used-up-2", 0)] {
        let mut run = ending(&config, &key, LoopState::default());
        let hit = HeldHit::default();
        hit.used_up_told(77);
        let cell = crate::run_launcher::tests::exited_run(tag, code, &unfinished);
        run.cell = Some((cell, hit));
        let ends = background::Run::poll(&mut run);
        assert_eq!(ends, Some(Outcome::CallsUsedUp { until: 77 }), "{code}");
    }
}

/// #1444: the clock hears whether the run's model answered it, as the broker
/// saw it, and none did for one with nothing to start.
#[test]
fn a_run_says_whether_its_model_answered() {
    let config = crate::api_auth::tests::owner_config(None);
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let mut run = ending(&config, &key, LoopState::default());
    assert!(!background::Run::answered(&run));
    let hit = HeldHit::default();
    let cell = crate::run_launcher::tests::exited_run("seat-answered", 1, "");
    run.cell = Some((cell, hit.clone()));
    assert!(!background::Run::answered(&run));
    hit.model_answered();
    assert!(background::Run::answered(&run));
}

/// #806: a run that ends keeps what it passed over waiting, whether it did
/// its work or its window is skipped, and what's set aside of it stays.
#[test]
fn what_a_run_passed_over_waits_once_it_ends() {
    let scratch = crate::api_auth::tests::scratch("seat-passed-over");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.conversation = scratch.0.join("conversation");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let store = crate::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let mut conversation = hatchling_core::conversation::Conversation::default();
    for at in 0..8 {
        let exchange = ChatExchange {
            user: format!("Said {at}."),
            assistant: String::from("Noted."),
        };
        conversation.push(exchange, &hatchling_core::conversation::Bounds::MOST);
        let kept = store.keep_if(|| true, &conversation, None, None, None);
        assert!(kept.unwrap());
    }
    store.start_new(|| {}).unwrap();
    let held = || -> Vec<u64> {
        let read = store.for_loop().unwrap();
        read.into_iter().map(|(number, _)| number).collect()
    };
    let start = LoopState {
        read_to: Some(4),
        ..LoopState::default()
    };
    let kept = || {
        let state = crate::memory_apply::state(&config.scheduler, &key).unwrap();
        (state.read_to, state.waiting)
    };
    // Refused until its window is skipped.
    let mut state = start.clone();
    for _ in 0..crate::memory_apply::MAX_FAILED_RUNS {
        ending(&config, &key, state).refused_for_window();
        state = crate::memory_apply::state(&config.scheduler, &key).unwrap();
    }
    assert_eq!((kept(), held()), ((Some(7), vec![5]), vec![5]));
    // Done.
    crate::memory_apply::keep_state(&config.scheduler, &key, &start).unwrap();
    ending(&config, &key, start).done(&Came::default(), "background-memory");
    assert_eq!((kept(), held()), ((Some(7), vec![5]), vec![5]));
}

/// #866 and #806, through the seat: a keep citing exchanges 7 and 9 waits
/// once the owner curates after 7, and is kept at once when only the
/// loop's reading has passed 7. An agent's reply it cites as well counts
/// for neither.
#[test]
fn the_seat_tells_a_curation_from_what_the_loop_has_read() {
    let scratch = crate::api_auth::tests::scratch("seat-two-marks");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let said = [
        (
            7,
            ChatExchange {
                user: String::from("My dog is called Rook."),
                assistant: String::from("Noted."),
            },
        ),
        (
            9,
            ChatExchange {
                user: String::from("Rook loves the river walk."),
                assistant: String::from("Lovely."),
            },
        ),
    ];
    let joined = json!({"claims": [{
        "claim": "keep",
        "words": "The owner's dog Rook loves the river walk.",
        "kind": "owner",
        "cites": [
            {"handle": "message:chat/7-owner", "quote": "My dog is called Rook."},
            {"handle": "message:chat/9-owner", "quote": "Rook loves the river walk."},
            {"handle": "message:chat/9-agent", "quote": "Lovely."}
        ],
    }]});
    let verdict = |read_to| {
        let (snapshot, given) = crate::memory_loop::snapshot(&[], CHAT, &said);
        let run = MemoryRun {
            state: LoopState {
                read_to,
                ..LoopState::default()
            },
            reads: Reads {
                snapshot,
                given,
                ..Reads::default()
            },
            ..ending(&config, &key, LoopState::default())
        };
        run.judge_said(&finished(&joined, false), 1_800_000_000)
            .map(|came| came.judged.first().map(|each| each.verdict))
            .map_err(|came| came.to_string())
    };
    let apply = Ok(Some(crate::memory_loop::Verdict::Apply));
    let wait = Ok(Some(crate::memory_loop::Verdict::Wait(
        crate::memory_loop::Waits::BeforeCuration,
    )));
    assert_eq!(verdict(None), apply);
    // Read up to 7: 9 is new, so it's kept.
    assert_eq!(verdict(Some(7)), apply);
    // Read up to 9: it rests only on what was read.
    assert_eq!(verdict(Some(9)), wait);
    // Curated after 7: what was forgotten may be in it.
    crate::memory_curated::mark(&config.scheduler.owners(), 8).unwrap();
    assert_eq!(verdict(None), wait);
    assert_eq!(verdict(Some(7)), wait);
}

/// #806: what's read late waits for the owner, as it may be out of date.
#[test]
fn what_the_loop_reads_late_waits_for_the_owner() {
    let scratch = crate::api_auth::tests::scratch("seat-late");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let verdict = |read_to| {
        let state = LoopState {
            read_to,
            ..LoopState::default()
        };
        let judged =
            ending(&config, &key, state).judge_said(&finished(&keep(), false), 1_800_000_000);
        judged
            .map(|came| came.judged.first().map(|each| each.verdict))
            .map_err(|came| came.to_string())
    };
    // It cites exchange 7.
    let late = crate::memory_loop::Verdict::Wait(crate::memory_loop::Waits::BeforeCuration);
    assert_eq!(
        verdict(Some(6)),
        Ok(Some(crate::memory_loop::Verdict::Apply))
    );
    assert_eq!(verdict(Some(7)), Ok(Some(late)));
    // What the owner last curated still counts.
    crate::memory_curated::mark(&config.scheduler.owners(), 8).unwrap();
    assert_eq!(verdict(Some(6)), Ok(Some(late)));
}
