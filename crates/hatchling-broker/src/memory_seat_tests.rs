use hatchling_core::conversation::ChatExchange;
use hatchling_core::seat::MAX_ENV_STRING_BYTES;
use serde_json::json;

use super::*;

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
        checks_left: 5,
        now: 1_795_000_000,
        holds_secret: &no_secret,
        refused: &not_refused,
        curated_before: None,
        read_before: None,
        described: &[],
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

/// What came of what a cell `said`.
fn judged(
    said: &str,
    snapshot: &Snapshot,
    facts: &Facts<'_>,
) -> Result<(Vec<Judged>, bool), NothingCame> {
    heard(said, snapshot, facts).came
}

/// What [`judged`] says, as a tally.
fn tallied(said: &str, snapshot: &Snapshot, facts: &Facts<'_>) -> Result<(Tally, bool), String> {
    judged(said, snapshot, facts)
        .map(|(judged, repaired)| (Tally::of(&judged), repaired))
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
    crate::memory_refused::refuse(&config.scheduler.owners(), "Pepper is a cat.").unwrap();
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
        trail: None,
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
        snapshot,
        given,
        unread: Vec::new(),
        ..ending(&config, &key, LoopState::default())
    };
    let verdicts = |run: &MemoryRun<'_, '_>| {
        run.judge_said(&finished(&keep(), false), 1_800_000_000)
            .came
            .map(|(judged, _)| {
                judged
                    .into_iter()
                    .map(|judged| judged.verdict)
                    .collect::<Vec<_>>()
            })
            .map_err(|came| came.to_string())
    };
    assert_eq!(verdicts(&run), Ok(vec![Verdict::Apply]));
    crate::memory_curated::mark(&config.scheduler.owners(), 8).unwrap();
    assert_eq!(
        verdicts(&run),
        Ok(vec![Verdict::Wait(
            crate::memory_loop::Waits::BeforeCuration
        )])
    );
}

/// What the seat makes of [`keep`], judged with `config`'s stores opened
/// with `key`.
fn seat_verdicts(
    config: &Config,
    key: &hatchling_vault::MasterKey,
) -> Result<Vec<Verdict>, String> {
    let (snapshot, given) = one_exchange();
    let run = MemoryRun {
        snapshot,
        given,
        unread: Vec::new(),
        ..ending(config, key, LoopState::default())
    };
    run.judge_said(&finished(&keep(), false), 1_800_000_000)
        .came
        .map(|(judged, _)| {
            judged
                .into_iter()
                .map(|judged| judged.verdict)
                .collect::<Vec<_>>()
        })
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
    assert_eq!(seat_verdicts(&config, &key), Ok(vec![Verdict::Apply]));
    store
        .describe(&[
            String::from("trains@1: Use for timetables."),
            String::from("pets@1: The owner's dog is called Rook."),
        ])
        .unwrap();
    let waits = Ok(vec![Verdict::Wait(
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
        snapshot,
        given,
        unread: vec![(5, false), (6, true), (7, true)],
        state,
        tainted_at_start: false,
        config,
        key,
        stopped: false,
        more: false,
        tally: None,
        applied: None,
    }
}

/// A run with nothing to read has no cell, and is over at once.
#[test]
fn a_run_with_nothing_to_read_is_over_when_its_asked() {
    let config = crate::api_auth::tests::owner_config(None);
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let mut run = ending(&config, &key, LoopState::default());
    let ended = background::Run::poll(&mut run);
    assert!(matches!(ended, Some(Outcome::NothingNew)), "{ended:?}");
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
    for _ in 0..MAX_FAILED_RUNS {
        ending(&config, &key, state).refused_for_window(&Noted::default());
        state = crate::memory_apply::state(&config.scheduler, &key).unwrap();
    }
    assert_eq!((kept(), held()), ((Some(7), vec![5]), vec![5]));
    // Done.
    crate::memory_apply::keep_state(&config.scheduler, &key, &start).unwrap();
    ending(&config, &key, start).done(Vec::new(), false, "background-memory", &Noted::default());
    assert_eq!((kept(), held()), ((Some(7), vec![5]), vec![5]));
}

/// Its scratch directory and a configuration with a memory store and a
/// schedule store in it.
fn seat_config(name: &str) -> (crate::api_auth::tests::Scratch, Config) {
    let scratch = crate::api_auth::tests::scratch(name);
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    config.scheduler.root = scratch.0.join("schedules");
    (scratch, config)
}

/// [`seat_config`], with a file where its schedule store's directory goes:
/// nothing can be kept there.
fn seat_config_with_no_state(name: &str) -> (crate::api_auth::tests::Scratch, Config) {
    let (scratch, config) = seat_config(name);
    std::fs::write(&config.scheduler.root, b"").unwrap();
    (scratch, config)
}

/// #792, #801: what a step's cell says it did is noted, held to what the
/// broker knows: no more records than it was given, no rule but its own.
/// A claim let go for a mistake is noted by its rules, and the rest judged.
#[test]
fn what_a_step_says_it_did_is_noted() {
    let (snapshot, given) = one_exchange();
    let facts = clean_facts(&given);
    let said = |ended: serde_json::Value| heard(&ended.to_string(), &snapshot, &facts);
    let with = |claims: serde_json::Value| json!({"claims": claims}).to_string();
    let good = keep().pointer("/claims/0").cloned().unwrap();
    let slip = json!({"claim": "keep", "words": " ", "kind": "owner",
                      "cites": [{"handle": "message:chat/7-owner"}]});
    let partly = said(
        json!({"ending": "finished", "output": with(json!([slip, good])), "repaired": true,
                             "trail": {"read": 1, "refused": ["cites_resolve", "My dog is Rook."]}}),
    );
    let (judged, repaired) = partly.came.unwrap();
    assert_eq!((Tally::of(&judged).apply, repaired), (1, true));
    assert_eq!(partly.noted.read, Some(1));
    assert_eq!(partly.noted.dropped, [Broke::named(["words_fit"])]);
    assert_eq!(
        partly.noted.refusals.to_string(),
        "cites_resolve 1, words_fit 1, unknown 1"
    );
    // Two records given: it can't have read more.
    let many = said(json!({"ending": "unfinished", "trail": {"read": 200, "refused": ["cites"]}}));
    assert_eq!(many.came, Err(NothingCame::Unfinished));
    assert_eq!(many.noted.read, Some(2));
    assert_eq!(many.noted.refusals.to_string(), "cites 1");
    // Refused in its cell twice, and by the broker: each is counted.
    let twice = said(
        json!({"ending": "failed", "reasons": ["cites: claim 0: cites nothing"],
                            "trail": {"read": 0, "refused": ["cites"]}}),
    );
    assert_eq!(twice.noted.refusals.of("cites"), 2);
    let here =
        said(json!({"ending": "finished", "output": with(json!([slip])), "repaired": false}));
    assert_eq!(here.noted.read, None, "a cell that doesn't say");
    assert_eq!(here.noted.refusals.to_string(), "words_fit 1");
    assert_eq!(said(json!({"ending": "applied"})).noted, Noted::default());
}

/// #792: the rules broken are kept, by name and added up, whatever a run
/// came to.
#[test]
fn refusals_are_kept_whatever_a_run_came_to() {
    let (_scratch, config) = seat_config("seat-refusals");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let kept = || crate::memory_apply::state(&config.scheduler, &key).unwrap();
    let mut noted = Noted {
        read: Some(1),
        dropped: vec![Broke::named(["cites"])],
        refusals: Refusals::default(),
    };
    noted.refusals.add(Broke::named(["cites"]));
    ending(&config, &key, kept()).unfinished(&Noted::default());
    assert_eq!(kept(), LoopState::default(), "nothing to count");
    ending(&config, &key, kept()).unfinished(&noted);
    assert_eq!(kept().refusals.of("cites"), 1);
    assert_eq!(kept().read_to, None, "and nothing read");
    ending(&config, &key, kept()).refused_for_window(&noted);
    assert_eq!(kept().refusals.of("cites"), 2);
    let mut run = ending(&config, &key, kept());
    run.done(Vec::new(), false, "background-memory", &noted);
    assert_eq!(kept().refusals.of("cites"), 3);
    // The claim let go is one of the run's dropped.
    assert_eq!(kept().applied.dropped, 1);
    assert_eq!(run.tally().map(|tally| tally.dropped), Some(1));
}

/// #798: a run that got somewhere and left exchanges it could have read
/// says so; one that read them all, left only those it may not, or got
/// nowhere, doesn't.
#[test]
fn a_run_says_whether_it_left_more_to_read() {
    use background::Run as _;
    let (_scratch, config) = seat_config("seat-more");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    // The run read to exchange 7.
    for (unread, more) in [
        (vec![(7, true), (8, true)], true),
        (vec![(7, true)], false),
        (vec![(5, false), (7, true), (8, false)], false),
    ] {
        let run = || MemoryRun {
            unread: unread.clone(),
            ..ending(&config, &key, LoopState::default())
        };
        let mut done = run();
        assert!(!done.more(), "not before it's done");
        done.done(Vec::new(), false, "background-memory", &Noted::default());
        assert_eq!(done.more(), more, "{unread:?}");
        // Refused, it got nowhere, until its window is skipped.
        let failing = |runs| LoopState {
            failing: Some(crate::memory_apply::Failing {
                from: None,
                first: Some(7),
                runs,
            }),
            ..LoopState::default()
        };
        for (before, says) in [(MAX_FAILED_RUNS - 2, false), (MAX_FAILED_RUNS - 1, more)] {
            let mut refused = MemoryRun {
                state: failing(before),
                ..run()
            };
            refused.refused_for_window(&Noted::default());
            assert_eq!(refused.more(), says, "{unread:?} after {before}");
        }
    }
    // With no exchange read, there's none to go on from.
    let mut nothing = MemoryRun {
        given: Given::default(),
        ..ending(&config, &key, LoopState::default())
    };
    nothing.done(Vec::new(), false, "background-memory", &Noted::default());
    assert!(!nothing.more());
}

/// #798: how far through the older memories a run got is kept once it did
/// its work, and once it's been refused too often, not before.
#[test]
fn the_older_memories_turn_moves_on_with_the_run() {
    let (_scratch, config) = seat_config("seat-turn");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let kept = || crate::memory_apply::state(&config.scheduler, &key).unwrap();
    let turn = |at: u64| Some((at, String::from("user/m1")));
    let run = |state: LoopState, to: u64| {
        let run = ending(&config, &key, state);
        MemoryRun {
            given: Given {
                looked_to: turn(to),
                ..run.given.clone()
            },
            ..run
        }
    };
    let nothing = Noted::default();
    run(LoopState::default(), 5).done(Vec::new(), false, "background-memory", &nothing);
    assert_eq!(kept().looked_to, turn(5));
    for refused in 1..=MAX_FAILED_RUNS {
        run(kept(), 9).refused_for_window(&nothing);
        let want = if refused < MAX_FAILED_RUNS { 5 } else { 9 };
        assert_eq!(kept().looked_to, turn(want), "{refused}");
    }
}

/// #800: what a run asks the owner is counted before it's asked, so a
/// broker that stops in between has counted it; what can't be counted
/// isn't asked.
#[test]
fn questions_are_counted_before_theyre_asked() {
    let (_scratch, config) = seat_config("seat-questions");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let kept = || crate::memory_apply::state(&config.scheduler, &key).unwrap();
    let claim = |claim| Judged {
        claim,
        verdict: Verdict::Apply,
        proposal: None,
    };
    let check = || {
        claim(LoopClaim::Check {
            memory: String::from("memory:user/m1"),
            why: String::from("It's old."),
            cites: Vec::new(),
        })
    };
    let merge = claim(LoopClaim::Merge {
        memories: Vec::new(),
        keep: String::new(),
        cites: Vec::new(),
    });
    let now = 1_800_000_000;
    let mut judged = vec![merge, check(), check()];
    let as_judged = judged.clone();
    ending(&config, &key, kept()).count_checks(&mut judged, now);
    assert_eq!(judged, as_judged);
    assert_eq!(kept().checks_left(now), 3);
    // The next run is given what's left.
    let run = ending(&config, &key, kept());
    let checks = json!({"claims": [{"claim": "check", "memory": "memory:user/m1", "why": "w",
                                    "cites": [{"handle": "message:chat/7-owner"}]}]});
    let refused = run.judge_said(&finished(&checks, false), now);
    assert!(refused.came.is_err(), "no such memory: nothing is asked");
    // With nowhere to keep the state.
    let (_broken, nowhere) = seat_config_with_no_state("seat-questions-nowhere");
    ending(&nowhere, &key, LoopState::default()).count_checks(&mut judged, now);
    let verdicts: Vec<Verdict> = judged.iter().map(|each| each.verdict).collect();
    // Said as what it is: the day may have had room.
    let dropped = Verdict::Drop(Dropped::Uncounted);
    assert_eq!(verdicts, [Verdict::Apply, dropped, dropped]);
    assert_eq!(kept().checks_left(now), 3);
}

/// Fills the owner's review queue up to where the loop adds no more.
fn fill_the_queue(config: &Config, key: &hatchling_vault::MasterKey) {
    for at in 0..crate::memory_keep::LOOP_WAITING_ROOM {
        let queued = crate::review_queue::propose(
            &config.scheduler.owners(),
            key,
            &crate::review_queue::Proposal {
                proposed_by: "a test",
                kind: hatchling_core::ui::ReviewKind::Guidance,
                target: None,
                change: &format!("change {at}"),
                why: "Asked.",
                evidence: &[String::from("run:run-1")],
            },
            hatchling_scheduler::Timestamp::now(),
        )
        .unwrap();
        assert!(matches!(queued, crate::review_queue::Proposed::Queued(_)));
    }
}

/// #800: a run whose results had no place with the owner reads its window
/// again, and at the third in a row it's skipped, as one refused too often
/// is. One that failed otherwise isn't counted so.
#[test]
fn a_window_with_no_place_for_what_it_gives_is_skipped_in_the_end() {
    let (_scratch, config) = seat_config("seat-no-place");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    fill_the_queue(&config, &key);
    let kept = || crate::memory_apply::state(&config.scheduler, &key).unwrap();
    let waits = |proposal| Judged {
        claim: LoopClaim::Keep {
            words: String::from("The owner has a dog called Rook."),
            kind: hatchling_core::memory_loop::Kind::Owner,
            why: None,
            how_to_apply: None,
            cites: Vec::new(),
        },
        verdict: Verdict::Wait(crate::memory_loop::Waits::ReadFromOutside),
        proposal,
    };
    let rook = || crate::memory_proposal::Checked::owner("The owner has a dog called Rook.");
    // How far through the older memories a run got is kept with its window
    // alone: until then it's shown the same ones again.
    let turn = Some((4, String::from("user/m1")));
    let run = |judged| {
        let mut run = ending(&config, &key, kept());
        run.given.looked_to.clone_from(&turn);
        run.done(judged, false, "background-memory", &Noted::default());
        background::Run::more(&run)
    };
    // Nothing to put to the owner: a failure, and not for want of a place.
    let _ = run(vec![waits(None)]);
    assert_eq!((kept().applied.failed, kept().applied.no_place), (1, 0));
    assert_eq!((kept().read_to, kept().failing), (None, None));
    assert_eq!(kept().looked_to, None);
    let _ = run(vec![waits(Some(rook()))]);
    assert_eq!(kept().failing.map(|failing| failing.runs), Some(1));
    let _ = run(vec![waits(None), waits(Some(rook()))]);
    assert_eq!((kept().applied.failed, kept().applied.no_place), (2, 1));
    assert_eq!(kept().failing, None, "the count starts again");
    for runs in 1..MAX_FAILED_RUNS {
        assert!(!run(vec![waits(Some(rook()))]), "it got nowhere");
        assert_eq!((kept().applied.failed, kept().applied.no_place), (1, 1));
        assert_eq!((kept().read_to, kept().looked_to), (None, None));
        assert_eq!(kept().failing.map(|failing| failing.runs), Some(runs));
    }
    let _ = run(vec![waits(Some(rook()))]);
    assert_eq!((kept().read_to, kept().failing), (Some(7), None));
    assert_eq!(kept().looked_to, turn);
    assert_eq!(kept().skipped.len(), 1);
    assert_eq!(kept().waiting, [5], "what it couldn't read still waits");
}

/// #800: a run's questions, asked, are counted in the state it leaves, on
/// top of the day's; one it couldn't ask isn't, and one it couldn't count
/// isn't asked.
#[test]
fn a_runs_questions_are_counted_in_what_it_leaves() {
    let (_scratch, config) = seat_config("seat-asked");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let asked = crate::memory_proposal::Asked {
        content: "Pepper is a cat.",
        kind: Some("owner"),
        why: None,
        how_to_apply: None,
        description: None,
        check_by: None,
        absence: false,
        supersedes: None,
    };
    let now = unix_now();
    let proposal = crate::memory_proposal::check(&asked, now).unwrap();
    let record = hatchling_memory::KeptRecord::automatic(
        Some(String::from("run-chat")),
        Some(String::from("local")),
        now,
    );
    let _ = crate::memory_keep::keep_as(
        &config,
        &proposal,
        record,
        i64::try_from(now).unwrap(),
        None,
    )
    .unwrap();
    let memories = crate::memory_keep::recalled(&config, now).unwrap();
    let (snapshot, given) = crate::memory_loop::snapshot(&memories, CHAT, &[]);
    let handle = given.memories.keys().next().unwrap().to_string();
    let ask = |memory: &str| Judged {
        claim: LoopClaim::Check {
            memory: memory.to_owned(),
            why: String::from("It's old."),
            cites: vec![hatchling_core::seat::Cited {
                handle: memory.to_owned(),
                quote: None,
            }],
        },
        verdict: Verdict::Apply,
        proposal: None,
    };
    let run = |config| MemoryRun {
        snapshot: snapshot.clone(),
        given: given.clone(),
        state: LoopState::default().having_asked(2, now),
        ..ending(config, &key, LoopState::default())
    };
    // Its state can't be kept: the question isn't counted, so it isn't
    // asked.
    let (_broken, nowhere) = seat_config_with_no_state("seat-asked-nowhere");
    let mut uncounted = run(&nowhere);
    uncounted.done(
        vec![ask(&handle)],
        false,
        "background-memory",
        &Noted::default(),
    );
    let tally = uncounted.tally().unwrap();
    assert_eq!((tally.apply, tally.dropped), (0, 1));
    // One asked, of a memory it was given, and one of a memory it wasn't.
    run(&config).done(
        vec![ask(&handle), ask("memory:user/gone")],
        false,
        "background-memory",
        &Noted::default(),
    );
    let kept = crate::memory_apply::state(&config.scheduler, &key).unwrap();
    assert_eq!(kept.applied.asked, 1);
    assert_eq!(kept.checks_left(unix_now()), 2, "two before, and this one");
}

/// #800: through the seat, a memory is asked about while the day has room
/// for it, and not past that.
#[test]
fn a_run_asks_only_what_the_day_has_left() {
    let (_scratch, config) = seat_config("seat-day");
    let key = hatchling_vault::MasterKey::generate().unwrap();
    let id = "m1".parse::<hatchling_memory::MemoryId>().unwrap();
    let item = hatchling_memory::MemoryItem {
        id,
        scope: hatchling_memory::MemoryScope::User,
        content: String::from("Pepper is a cat."),
        tags: Vec::new(),
        created_at_secs: 1,
        updated_at_secs: 1,
        retention: hatchling_memory::RetentionPolicy::Keep,
        record: None,
    };
    let (snapshot, given) =
        crate::memory_loop::snapshot(&[(String::from("user/m1"), item)], CHAT, &[]);
    let now = 1_800_000_000;
    let verdict = |asked: usize| {
        let run = MemoryRun {
            snapshot: snapshot.clone(),
            given: given.clone(),
            state: LoopState::default().having_asked(asked, now - 60),
            ..ending(&config, &key, LoopState::default())
        };
        let check = json!({"claims": [{"claim": "check", "memory": "memory:user/m1",
                                       "why": "It's old.", "cites": [{"handle": "memory:user/m1"}]}]});
        run.judge_said(&finished(&check, false), now)
            .came
            .map(|(judged, _)| judged.first().map(|each| each.verdict))
    };
    assert_eq!(verdict(4), Ok(Some(Verdict::Apply)));
    let spent = Verdict::Drop(Dropped::AskedEnoughToday);
    assert_eq!(verdict(5), Ok(Some(spent)));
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
            snapshot,
            given,
            ..ending(&config, &key, LoopState::default())
        };
        run.judge_said(&finished(&joined, false), 1_800_000_000)
            .came
            .map(|(judged, _)| judged.first().map(|each| each.verdict))
            .map_err(|came| came.to_string())
    };
    let apply = Ok(Some(Verdict::Apply));
    let wait = Ok(Some(Verdict::Wait(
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
            .came
            .map(|(judged, _)| judged.first().map(|each| each.verdict))
            .map_err(|came| came.to_string())
    };
    // It cites exchange 7.
    let late = Verdict::Wait(crate::memory_loop::Waits::BeforeCuration);
    assert_eq!(verdict(Some(6)), Ok(Some(Verdict::Apply)));
    assert_eq!(verdict(Some(7)), Ok(Some(late)));
    // What the owner last curated still counts.
    crate::memory_curated::mark(&config.scheduler.owners(), 8).unwrap();
    assert_eq!(verdict(Some(6)), Ok(Some(late)));
}
