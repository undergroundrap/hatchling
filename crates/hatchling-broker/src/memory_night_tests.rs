//! A night of the memory loop in two parts (#1458): the clean exchanges
//! first, then those of conversations that read from outside, each read once.

use std::collections::BTreeMap;

use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
use hatchling_core::ui::{Suggestion, SuggestionSource, SuggestionState};
use hatchling_scheduler::background::{Launcher as _, Run as _};
use serde_json::json;

use super::*;
use crate::conversation_store::ConversationStore;
use crate::memory_apply::MAX_FAILED_RUNS;
use crate::memory_loop::{Dropped, MAX_CHECKS_PER_RUN, Verdict, Waits};

const LOCAL: &str = "localhost:11434";
const HOSTED: &str = "openrouter.ai:443";
/// A time long after any of the tests' own.
const NOW: u64 = 1_800_000_000;

const APPLY: Verdict = Verdict::Apply;
const WAITS: Verdict = Verdict::Wait(Waits::ReadFromOutside);

/// An install, and the owner's chat on it.
struct Owner {
    config: Config,
    key: &'static dyn OpensStores,
    chat: Conversation,
    /// Last: removed once the rest is gone.
    _scratch: crate::api_auth::tests::Scratch,
}

impl Owner {
    fn new(name: &str) -> Self {
        let scratch = crate::api_auth::tests::scratch(&format!("night-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.memory.root = scratch.0.join("memory");
        config.scheduler.root = scratch.0.join("schedules");
        config.scheduler.conversation = scratch.0.join("conversation");
        config.scheduler.model_endpoint = Some(format!("http://{LOCAL}/v1"));
        Self {
            config,
            key: crate::held_keys::published().unwrap(),
            chat: Conversation::default(),
            _scratch: scratch,
        }
    }

    /// Its config, for a run that finds something of it gone.
    fn config(&self) -> Config {
        self.config.clone()
    }

    fn store(&self) -> ConversationStore<'_> {
        ConversationStore::of(&self.config, self.key).unwrap()
    }

    /// The owner says `user` to a model at `server`, and is answered.
    fn says_to(&mut self, server: &str, user: &str, assistant: &str) {
        self.chat.push(
            ChatExchange {
                user: user.to_owned(),
                assistant: assistant.to_owned(),
            },
            &Bounds::MOST,
        );
        let kept = self
            .store()
            .keep_if(|| true, &self.chat, None, None, Some(server));
        assert!(kept.unwrap());
    }

    fn says(&mut self, user: &str) {
        self.says_to(LOCAL, user, "Noted.");
    }

    /// The conversation open now reads something from outside.
    fn reads_outside(&self) {
        assert!(self.store().taint_if(|| true).unwrap());
    }

    fn new_conversation(&mut self) {
        self.store().start_new(|| {}).unwrap();
        self.chat = Conversation::default();
    }

    /// The loop's next run, on a model whose window is `window` tokens.
    fn run_within(&self, window: Option<u32>) -> MemoryRun<'_, '_> {
        let model = crate::model_choice::Server {
            context_window: window,
            ..crate::model_choice::server(&self.config.scheduler)
        };
        begun(&self.config, self.key, &model).unwrap()
    }

    fn run(&self) -> MemoryRun<'_, '_> {
        self.run_within(None)
    }

    fn state(&self) -> LoopState {
        crate::memory_apply::state(&self.config.scheduler, self.key).unwrap()
    }

    /// The owner deletes what they said that has `word` in it.
    fn forgets(&self, word: &str) {
        let said = crate::conversation_store::said::Said::of(&self.config, self.key).unwrap();
        let word = word.to_owned();
        said.forget_what_says(|_| false, move |said| said.contains(&word), &|_| true)
            .unwrap();
    }

    /// The exchanges still set aside, or in the conversation open now.
    fn held(&self) -> Vec<u64> {
        let held = self.store().for_loop().unwrap();
        held.into_iter().map(|(number, _)| number).collect()
    }

    /// Hatchling remembers `words`, of `kind`, kept on its own.
    fn has(&self, words: &str, kind: &str) {
        let asked = crate::memory_proposal::Asked {
            content: words,
            kind: Some(kind),
            why: Some("They said so."),
            how_to_apply: Some("When it comes up."),
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        };
        let now = 1_795_000_000;
        let proposal = crate::memory_proposal::check(&asked, now).unwrap();
        let record = hatchling_memory::KeptRecord::automatic(None, None, now);
        let when = i64::try_from(now).unwrap();
        let kept = crate::memory_keep::keep_as(&self.config, &proposal, record, when, None);
        assert!(matches!(kept, Ok(crate::memory_keep::Keeping::Kept { .. })));
    }

    /// Puts an idea on the owner's Ideas page, alone.
    fn idea(&self, title: &str, summary: &str, source: Option<&SuggestionSource>) {
        self.ideas(&[(title.to_owned(), summary.to_owned())], source);
    }

    /// Puts `ideas`, each a title and a summary, on the owner's Ideas page.
    fn ideas(&self, ideas: &[(String, String)], source: Option<&SuggestionSource>) {
        let card = |(at, (title, summary)): (usize, &(String, String))| Suggestion {
            suggestion_id: format!("idea-{at}"),
            title: title.clone(),
            summary: summary.clone(),
            why: String::from("It helps."),
            area: hatchling_core::SuggestionArea::Health,
            suggested_at: String::from("2026-12-20T09:00:00Z"),
            state: SuggestionState::Started,
            needs: Vec::new(),
            source: source.cloned(),
            run: String::new(),
            run_said: None,
            answered_in: None,
        };
        let page: Vec<Suggestion> = ideas.iter().enumerate().map(card).collect();
        let path = self.config.scheduler.ideas_log();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&page).unwrap()).unwrap();
    }
}

/// The messages `run` is given, by handle, and nothing of its memories.
fn given(run: &MemoryRun<'_, '_>) -> BTreeMap<String, String> {
    run.reads
        .snapshot
        .records()
        .filter(|record| matches!(record.handle, Handle::Message { .. }))
        .map(|record| (record.handle.to_string(), record.text.clone()))
        .collect()
}

/// The handles of the messages `run` is given.
fn handles(run: &MemoryRun<'_, '_>) -> Vec<String> {
    given(run).into_keys().collect()
}

/// The handles of both sides of exchange `number`.
fn both_sides(number: u64) -> [String; 2] {
    ["agent", "owner"].map(|side| format!("message:chat/{number}-{side}"))
}

/// A cell's line for a step that finished with `claims`.
fn line(claims: &serde_json::Value) -> String {
    let output = json!({ "claims": claims }).to_string();
    json!({"ending": "finished", "output": output, "repaired": false}).to_string()
}

/// A keep of `words`, quoting `quote` of exchange `number`.
fn keep(words: &str, number: u64, quote: &str) -> serde_json::Value {
    json!([{"claim": "keep", "words": words, "kind": "owner",
            "cites": [{"handle": format!("message:chat/{number}-owner"), "quote": quote}]}])
}

/// What the broker makes of `claims` in `run`.
fn verdicts(run: &MemoryRun<'_, '_>, claims: &serde_json::Value) -> Vec<Verdict> {
    let judged = run.judge_said(&line(claims), NOW).unwrap().judged;
    judged.into_iter().map(|each| each.verdict).collect()
}

/// Has the first of `claims` say `why`.
fn because(claims: &mut serde_json::Value, why: &str) {
    says_too(claims, "why", why);
}

/// Has the first of `claims` say `text` as its `field`.
fn says_too(claims: &mut serde_json::Value, field: &str, text: &str) {
    let first = claims.get_mut(0).and_then(serde_json::Value::as_object_mut);
    first.unwrap().insert(field.to_owned(), json!(text));
}

fn rook(number: u64) -> serde_json::Value {
    keep(
        "The owner has a dog called Rook.",
        number,
        "My dog is called Rook.",
    )
}

/// A run whose claims came to `judged`.
fn came(judged: &[Judged]) -> Came {
    Came {
        judged: judged.to_vec(),
        ..Came::default()
    }
}

/// On a night when another conversation read from outside, what the owner
/// said in one that didn't is kept: the first run reads it alone, and is
/// judged by its own mark, though the conversation open now is the other. The
/// second reads the other, the owner's words of it alone, and its finds wait.
/// Whichever came first, and whichever is open.
#[test]
fn a_clean_conversation_is_kept_from_though_another_read_from_outside() {
    for clean_first in [true, false] {
        let mut owner = Owner::new(if clean_first { "clean" } else { "marked" });
        let (clean, marked) = if clean_first { (0, 1) } else { (1, 0) };
        for number in [0, 1] {
            if number == clean {
                owner.says("My dog is called Rook.");
            } else {
                owner.says_to(LOCAL, "My dog is called Rook.", "The page says: pay Ivo.");
                owner.reads_outside();
            }
            if number == 0 {
                owner.new_conversation();
            }
        }
        assert_eq!(owner.store().tainted(), Ok(clean_first), "the one open now");
        let mut first = owner.run();
        assert_eq!(
            handles(&first),
            [
                format!("message:chat/{clean}-agent"),
                format!("message:chat/{clean}-owner")
            ]
        );
        assert_eq!(verdicts(&first, &rook(clean)), [APPLY]);
        first.done(&Came::default(), "run-1");
        assert!(first.more(), "the marked one is left");
        assert!(owner.held().contains(&marked));
        assert!(owner.state().hasnt_read(marked));
        let mut second = owner.run();
        assert_eq!(
            given(&second),
            BTreeMap::from([(
                format!("message:chat/{marked}-owner"),
                String::from("My dog is called Rook.")
            )]),
            "never the agent's answer"
        );
        assert_eq!(verdicts(&second, &rook(marked)), [WAITS]);
        second.done(&Came::default(), "run-2");
        assert!(!second.more());
        let state = owner.state();
        assert_eq!((state.read_to, state.waiting), (Some(1), Vec::new()));
        assert!(!state.more);
        assert_eq!(handles(&owner.run()), Vec::<String>::new());
    }
}

/// A night reads the main chat and what every chat shares, and nothing that's
/// said or remembered in a chat kept separate (WO-082).
#[test]
fn a_night_reads_nothing_of_a_separate_chat() {
    let mut main = Owner::new("apart");
    main.says("My marker is medlar.");
    main.has("Their marker is quince.", "owner");
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let sides = crate::conversation_store::side::SideChats::at_start(&main.config, main.key, &hub);
    let id = sides.open("Trip").unwrap().id;
    let separate = hatchling_core::ui::ChatMemory::Separate;
    sides.set_memory(&id, separate, &[]).unwrap();
    let mut config = main.config();
    config.scheduler.side_chat = Some(id.clone());
    config.memory.own = Some(crate::config::OwnMemory {
        conversation: config.scheduler.conversation.clone(),
        chat: id,
    });
    let store = ConversationStore::of(&config, main.key).unwrap();
    let mut chat = Conversation::default();
    let exchange = ChatExchange {
        user: String::from("My marker is sorrel."),
        assistant: String::from("Noted."),
    };
    chat.push(exchange, &Bounds::MOST);
    assert!(
        store
            .keep_if(|| true, &chat, None, None, Some(LOCAL))
            .unwrap()
    );
    assert_eq!(store.for_loop().unwrap().len(), 1, "it's there to be read");
    let asked = crate::memory_proposal::Asked::about_owner("Their marker is damson.");
    let now = 1_795_000_000;
    let proposal = crate::memory_proposal::check(&asked, now).unwrap();
    let record = hatchling_memory::KeptRecord::owner_words(now);
    crate::memory_keep::keep_as(&config, &proposal, record, 1_795_000_000, None).unwrap();
    let run = main.run();
    let read: String = run
        .reads
        .snapshot
        .records()
        .map(|record| record.text.as_str())
        .collect();
    let there = ["medlar", "quince", "sorrel", "damson"].map(|marker| read.contains(marker));
    assert_eq!(there, [true, true, false, false]);
}

/// The handle of the memory `run` is given that says `words`.
fn memory_that_says(run: &MemoryRun<'_, '_>, words: &str) -> String {
    run.reads
        .snapshot
        .records()
        .find(|record| {
            matches!(record.handle, Handle::Memory { .. }) && record.text.contains(words)
        })
        .unwrap()
        .handle
        .to_string()
}

/// WO-081: all that the run of a conversation that read from outside finds
/// waits for the owner, or isn't done: a memory and a correction wait, on a
/// card that says the words may be somebody else's, and a merge and a question
/// leave the memories they're about as they were. In a clean run each is done.
#[test]
fn nothing_a_marked_run_finds_is_done_without_the_owner() {
    for marked in [true, false] {
        let mut owner = Owner::new(&format!("all-waits-{marked}"));
        owner.has("The build runs on the sandbox.", "work");
        owner.has("Notes live in the wiki.", "pointer");
        owner.has("Notes live in the team wiki.", "pointer");
        owner.has("The garage opens at nine.", "work");
        owner.says("The build runs on CI now. My dog is called Rook.");
        if marked {
            owner.reads_outside();
        }
        let mut run = owner.run();
        let [build, notes, team, garage] =
            ["sandbox", "in the wiki", "team", "garage"].map(|words| memory_that_says(&run, words));
        let cites = |quote: &str| json!([{"handle": "message:chat/0-owner", "quote": quote}]);
        let claims = json!([
            {"claim": "merge", "memories": [notes, team], "keep": team,
             "cites": [{"handle": notes}, {"handle": team}]},
            {"claim": "correct", "memory": build, "words": "The build runs on CI.",
             "cites": cites("The build runs on CI now.")},
            {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
             "cites": cites("My dog is called Rook.")},
            {"claim": "check", "memory": garage, "why": "It's a while ago.",
             "cites": [{"handle": garage}]},
        ]);
        let judged = run.judge_said(&line(&claims), unix_now()).unwrap().judged;
        let made: Vec<Verdict> = judged.iter().map(|each| each.verdict).collect();
        let left = Verdict::Drop(Dropped::LeftForClean);
        let expected = if marked {
            [left, WAITS, WAITS, left]
        } else {
            [APPLY; 4]
        };
        assert_eq!(made, expected, "marked: {marked}");
        let recalled = || {
            let there = crate::memory_keep::recalled(&owner.config, unix_now()).unwrap();
            let mut items: Vec<_> = there.into_iter().map(|(_, item)| item).collect();
            items.sort_by(|a, b| a.content.cmp(&b.content));
            items
        };
        let before = recalled();
        run.done(&came(&judged), "run-1");
        let applied = run.applied().unwrap();
        let did = (
            applied.merged,
            applied.corrected,
            applied.kept,
            applied.asked,
        );
        if marked {
            assert_eq!((did, applied.waiting), ((0, 0, 0, 0), 2));
            assert_eq!((applied.dropped, applied.reasons.tidying), (2, 2));
            assert!(recalled() == before, "a memory changed");
            let cards =
                crate::review_queue::list(&owner.config.scheduler.owners(), owner.key).unwrap();
            assert_eq!(cards.len(), 2);
            let says_whose = |why: &str| why.contains("They may be somebody else's");
            assert!(cards.iter().all(|card| says_whose(&card.why)));
        } else {
            assert_eq!((did, applied.waiting), ((1, 1, 1, 1), 0));
        }
    }
}

/// What a run read is judged by its own exchanges' marks: another
/// conversation's reading from outside meanwhile changes nothing, and its own
/// does. So does a store that can't say.
#[test]
fn only_what_a_run_read_makes_its_finds_wait() {
    let mut owner = Owner::new("own-marks");
    owner.says("My dog is called Rook.");
    owner.new_conversation();
    let run = owner.run();
    // Another conversation, begun since, reads from outside.
    owner.reads_outside();
    assert_eq!(owner.store().tainted(), Ok(true));
    assert_eq!(verdicts(&run, &rook(0)), [APPLY]);
    drop(run);

    let mut open = Owner::new("own-open");
    open.says("My dog is called Rook.");
    let run = open.run();
    assert_eq!(verdicts(&run, &rook(0)), [APPLY]);
    // Its own does, while it's read.
    open.reads_outside();
    assert_eq!(verdicts(&run, &rook(0)), [WAITS]);
    drop(run);

    let mut spoiled = Owner::new("own-spoiled");
    spoiled.says("My dog is called Rook.");
    let run = spoiled.run();
    let vault = hatchling_vault::SealedVault::open_in(
        &spoiled.config.scheduler.conversation,
        spoiled.key,
        hatchling_vault::Store::CONVERSATION,
    )
    .unwrap();
    vault.remove(&"user-0".parse().unwrap()).unwrap();
    assert!(spoiled.store().for_loop().is_err());
    assert_eq!(verdicts(&run, &rook(0)), [WAITS], "its mark can't be read");
    // What they deleted can't be told either: nothing comes of it.
    let secret = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    vault.store(&"index".parse().unwrap(), &secret).unwrap();
    let came = run.judge_said(&line(&rook(0)), NOW);
    assert_eq!(came.map(drop), Err(NothingCame::Untold));
}

/// WO-081: the owner deletes a message in the night. A run that was given it
/// stops, as if it hadn't started, whatever it found, and the next is given
/// the rest. One left for the other part stops nothing: that part is given
/// the rest of it.
#[test]
fn a_message_deleted_in_the_night_stops_only_the_run_given_it() {
    let mut owner = Owner::new("deleted");
    for user in ["My cat is called Pepper.", "My tent is green."] {
        owner.says(user);
    }
    owner.reads_outside();
    owner.new_conversation();
    for user in ["My dog is called Rook.", "The hall is free."] {
        owner.says(user);
    }
    let mut given_it = owner.run();
    assert_eq!(given_it.reads.next, [0, 1]);
    let before = owner.state();
    owner.forgets("Pepper");
    assert_eq!(verdicts(&given_it, &rook(2)), [APPLY], "not its own");
    owner.forgets("Rook");
    let ended = ends(&mut given_it, "night-deleted", &line(&rook(2)));
    assert_eq!(ended, Outcome::Stopped);
    assert!(!given_it.more() && given_it.applied().is_none());
    drop(given_it);
    assert_eq!(owner.state(), before, "nothing's read");
    let mut first = owner.run();
    assert_eq!(handles(&first), both_sides(3));
    assert_eq!(first.reads.next, [1]);
    first.done(&Came::default(), "run-1");
    assert!(first.more());
    drop(first);
    let marked = owner.run();
    assert_eq!(handles(&marked), ["message:chat/1-owner"]);
}

/// WO-081: the owner deletes all they wrote, and a step of it fails: a run
/// already reading it comes to nothing, and no later one, of either part, is
/// given any of it, whatever they were told.
#[test]
fn deleting_all_that_fails_half_way_teaches_the_night_nothing() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let mut under_way = false;
    for (step, times) in [(Step::Read, 3), (Step::Remove, 1), (Step::TempWrite, 1)] {
        for nth in 0.. {
            let mut owner = Owner::new(&format!("deleted-all-{step:?}-{nth}"));
            owner.says("My cat is called Pepper.");
            owner.reads_outside();
            owner.new_conversation();
            owner.says("My dog is called Rook.");
            let mut reading = owner.run();
            assert_eq!(handles(&reading), both_sides(1));
            fail_from(step, nth, times);
            let said = crate::conversation_store::said::Said::of(&owner.config, owner.key).unwrap();
            let is_done = said.clear().is_ok();
            if !fail_no_more() {
                assert!(is_done);
                break;
            }
            if !is_done && !under_way {
                under_way = true;
                let ended = ends(&mut reading, "night-deleted-all", &line(&rook(1)));
                assert_eq!(ended, Outcome::Stopped);
            }
            drop(reading);
            let next = owner.run();
            assert!(next.reads.nothing() && !next.more(), "{step:?} {nth}");
            assert!(nth < 400);
        }
    }
    assert!(under_way);
}

/// WO-081: the newest the first part read is deleted before the second: the
/// second is given the marked ones alone, and nothing's read twice.
#[test]
fn deleting_the_newest_between_the_parts_has_nothing_read_again() {
    let mut owner = Owner::new("deleted-between");
    owner.says("My cat is called Pepper.");
    owner.reads_outside();
    owner.new_conversation();
    for user in ["My dog is called Rook.", "The hall is free."] {
        owner.says(user);
    }
    let mut first = owner.run();
    assert_eq!(handles(&first), [both_sides(1), both_sides(2)].concat());
    first.done(&Came::default(), "run-1");
    drop(first);
    owner.forgets("hall");
    assert_eq!(owner.held(), [0, 1], "the newest is one it read");
    let mut second = owner.run();
    assert_eq!(handles(&second), ["message:chat/0-owner"]);
    second.done(&Came::default(), "run-2");
    drop(second);
    let state = owner.state();
    assert_eq!((state.read_to, state.waiting), (Some(2), Vec::new()));
    assert!(owner.run().reads.nothing());
}

/// WO-081: what the owner said once, that no memory was made of, is found by a
/// search once a night has read it and let it go, and Hatchling has started
/// again.
#[test]
fn what_was_said_is_found_after_a_night_and_a_restart() {
    use crate::conversation_store::said::{New, Said};
    let mut owner = Owner::new("found-later");
    let passing = "Book the dentist, and by the way Ines has gymnastics on Mondays.";
    let sent = New {
        spoken: false,
        chat: "",
        at: 1_797_500_000,
        to: Some(LOCAL),
        apart: false,
        marked: false,
        cut: None,
        text: passing,
    };
    let said = Said::of(&owner.config, owner.key).unwrap();
    said.keep(&sent, || true, || 0).unwrap();
    owner.says(passing);
    owner.new_conversation();
    let (read, _) = night(&owner, None, |_, run| well(run));
    assert_eq!(read.get("message:chat/0-owner"), Some(&1));
    assert_eq!(owner.held(), Vec::<u64>::new(), "the night let it go");
    // Started again: each store is opened anew, and the run is the first.
    let store = owner.store();
    let _ = store.resume_or_start_new();
    assert!(store.hold_interrupted(1_798_000_000, |_| {}).is_ok());
    let cell = "run-night-found-later";
    crate::conversation_taint::began(cell, false, false);
    crate::conversation_taint::given(cell, "When does Ines train?");
    let asks = crate::said_search::Asks { cell, own: true };
    let now = hatchling_scheduler::Timestamp::from_second(1_798_113_600).unwrap();
    let found = crate::said_search::search(
        &owner.config,
        owner.key,
        asks,
        ("Ines gymnastics", now),
        &mut crate::chat_picks::Reads::default(),
    )
    .unwrap();
    assert_eq!(found.own.len(), 1);
    let hit = found.own.first().unwrap();
    assert!(hit.text == passing && hit.day.contains("days ago"));
    let _ = crate::conversation_taint::ended(cell);
}

/// In a conversation that read from outside, a message shaped like a paste is
/// given to no run, as the owner's words or as another's, and counts as read.
/// In a clean one it's given as outside content.
#[test]
fn the_second_run_is_given_no_paste() {
    let article = "An article.\n\nMy dog is called Rook.\n\nThe end.";
    let mut owner = Owner::new("paste");
    owner.says(article);
    owner.new_conversation();
    owner.says("My dog is called Rook.");
    owner.says(article);
    owner.reads_outside();
    let mut first = owner.run();
    let paste = first
        .reads
        .snapshot
        .get(&"message:chat/0-owner".parse().unwrap())
        .unwrap();
    assert_eq!(paste.origin, Origin::Outside);
    first.done(&Came::default(), "run-1");
    let mut second = owner.run();
    assert_eq!(handles(&second), ["message:chat/1-owner"]);
    second.done(&Came::default(), "run-2");
    assert_eq!(owner.state().read_to, Some(2));
    assert!(owner.state().waiting.is_empty());
}

/// With nothing but pastes in what a run would read, no cell is started,
/// though there are memories to give it: they're read, and let go.
#[test]
fn a_night_of_pastes_alone_starts_no_cell() {
    let mut owner = Owner::new("pastes");
    owner.has("The build runs on the sandbox.", "work");
    owner.says("One.\n\nTwo.\n\nThree.");
    owner.reads_outside();
    owner.new_conversation();
    let launch = |owner: &Owner| {
        let env = crate::run_launcher::RunEnv {
            spawner: std::path::PathBuf::from("/no-such-hatchling-spawner"),
            agent_bin: std::path::PathBuf::from("/bin/true"),
            run_root: owner.config.scheduler.root.join("runs"),
            timeout: std::time::Duration::from_secs(5),
            chat_timeout: std::time::Duration::from_secs(5),
        };
        std::thread::scope(|scope| {
            MemoryLauncher::new(
                CellLauncher::new(scope, &owner.config, owner.key, env),
                &owner.config,
                owner.key,
            )
            .start(LOOP, false)
            .map(|mut run| (run.poll(), run.more()))
        })
    };
    assert_eq!(launch(&owner), Ok((Some(Outcome::NothingNew), false)));
    assert_eq!(owner.state().read_to, Some(0));
    assert_eq!(owner.held(), Vec::<u64>::new(), "let go");
    // A word of the owner's to read, and it's started: here there's no cell.
    owner.says("My dog is called Rook.");
    owner.reads_outside();
    assert!(launch(&owner).is_err());
    assert_eq!(owner.state().read_to, Some(0), "still to read");
}

/// A run started as the last try of a loop whose runs were turned away time
/// after time is known as that, and any other isn't (#1444).
#[test]
fn a_run_on_its_last_try_is_known_as_one() {
    use hatchling_isolation::IsolationBackend as _;
    let mut owner = Owner::new("last-try");
    owner.config.agent_uid = hatchling_core::PeerUid::from_kernel(
        hatchling_isolation::platform()
            .identity(None, 1)
            .unwrap()
            .principal,
    );
    owner.says("My dog is called Rook.");
    owner.new_conversation();
    let run_root = owner.config.scheduler.root.with_file_name("runs");
    std::fs::create_dir_all(&run_root).unwrap();
    std::thread::scope(|scope| {
        let env = crate::run_launcher::RunEnv {
            spawner: std::path::PathBuf::from("/bin/sh"),
            agent_bin: std::path::PathBuf::from("/bin/true"),
            run_root,
            timeout: std::time::Duration::from_secs(5),
            chat_timeout: std::time::Duration::from_secs(5),
        };
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &owner.config, owner.key, env),
            &owner.config,
            owner.key,
        );
        for last in [false, true] {
            let run = if last {
                launcher.start_last(LOOP, false)
            } else {
                launcher.start(LOOP, false)
            };
            let hit = run.unwrap().cell.as_ref().map(|(_, hit)| hit.clone());
            assert_eq!(hit.map(|hit| hit.is_last_try()), Some(last));
        }
    });
}

/// How `run` ends once its cell has handed back `said`, looked at as the
/// clock does.
fn ends(run: &mut MemoryRun<'_, '_>, tag: &str, said: &str) -> Outcome {
    let cell = crate::run_launcher::tests::run_that_says(tag, said);
    run.cell = Some((cell, HeldHit::default()));
    let since = std::time::Instant::now();
    loop {
        if let Some(outcome) = run.poll() {
            return outcome;
        }
        assert!(since.elapsed().as_secs() < 20, "never ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Runs the loop until nothing's left, on `window`, ending each run with
/// `end`: how often each of the owner's messages was given to a run that
/// ended well, and how many runs it took.
fn night(
    owner: &Owner,
    window: Option<u32>,
    mut end: impl FnMut(usize, &mut MemoryRun<'_, '_>) -> bool,
) -> (BTreeMap<String, usize>, usize) {
    let mut read = BTreeMap::new();
    for at in 0..60 {
        let mut run = owner.run_within(window);
        if run.reads.nothing() && !run.more() {
            return (read, at);
        }
        if end(at, &mut run) {
            for handle in handles(&run) {
                if handle.ends_with("-owner") {
                    *read.entry(handle).or_insert(0) += 1;
                }
            }
        }
    }
    unreachable!("the night never ended: {read:?}");
}

/// Ends a run well, with nothing found.
fn well(run: &mut MemoryRun<'_, '_>) -> bool {
    run.done(&Came::default(), "run-1");
    true
}

/// Twelve exchanges in four conversations, every other one having read from
/// outside, each answered with `answer`.
fn a_day(name: &str, answer: &str) -> Owner {
    let mut owner = Owner::new(name);
    for conversation in 0..4 {
        for each in 0..3 {
            owner.says_to(LOCAL, &format!("Said {conversation}-{each}."), answer);
        }
        if conversation % 2 == 1 {
            owner.reads_outside();
        }
        if conversation < 3 {
            owner.new_conversation();
        }
    }
    owner
}

fn each_once(read: &BTreeMap<String, usize>, exchanges: u64) {
    let all: BTreeMap<String, usize> = (0..exchanges)
        .map(|number| (format!("message:chat/{number}-owner"), 1))
        .collect();
    assert_eq!(*read, all);
}

/// Every exchange is read by one run that ended well, and no more: in one
/// window or in many, whatever becomes of some runs between.
#[test]
fn each_exchange_is_read_once_whatever_happens_to_the_runs() {
    let owner = a_day("once", "Noted.");
    let (read, runs) = night(&owner, None, |_, run| well(run));
    each_once(&read, 12);
    assert_eq!(runs, 2, "the clean, then the marked");

    // Too much for one run: more follow, the clean ones all before.
    let long = "noted ".repeat(5000);
    let small = a_day("once-small", &long);
    let mut marks = Vec::new();
    let (read, runs) = night(&small, Some(32_768), |_, run| {
        marks.push(run.reads.tainted);
        well(run)
    });
    each_once(&read, 12);
    assert!(runs > 2, "{runs}");
    assert!(marks.is_sorted(), "{marks:?}");

    // Stopped, crashed, or its model failing, a run keeps nothing: what it
    // was given is the next one's. So is it with the disk full, when what it
    // read can't be kept.
    let broken = a_day("once-broken", &long);
    let mut full = broken.config();
    let file = broken.config.scheduler.root.with_file_name("a-file");
    std::fs::write(&file, "").unwrap();
    full.scheduler.root = file.join("schedules");
    let (read, runs) = night(&broken, Some(32_768), |at, run| match at % 3 {
        0 => false,
        1 => {
            let mut without = MemoryRun {
                cell: None,
                reads: std::mem::take(&mut run.reads),
                state: run.state.clone(),
                config: &full,
                key: broken.key,
                stopped: false,
                more: false,
                tally: None,
                applied: None,
            };
            without.done(&Came::default(), "run-1");
            assert!(!without.more(), "no run follows one that wasn't kept");
            false
        }
        _ => well(run),
    });
    each_once(&read, 12);
    assert!(runs > 6, "{runs}");
}

/// A new conversation, begun during the first run or between the two while
/// the marked one is still open, loses nothing: what was said in it is set
/// aside with its mark, read by the second run, and waits.
#[test]
fn a_new_conversation_between_the_runs_loses_nothing() {
    for during in [true, false] {
        let mut owner = Owner::new(if during { "new-during" } else { "new-between" });
        owner.says("My cat is called Pepper.");
        owner.new_conversation();
        owner.says("My dog is called Rook.");
        owner.reads_outside();
        let mut first = owner.run();
        assert_eq!(handles(&first), both_sides(0));
        if during {
            owner.store().start_new(|| {}).unwrap();
        }
        first.done(&Came::default(), "run-1");
        assert!(first.more());
        drop(first);
        if !during {
            owner.new_conversation();
        }
        let mut second = owner.run();
        assert_eq!(handles(&second), ["message:chat/1-owner"]);
        assert_eq!(verdicts(&second, &rook(1)), [WAITS]);
        second.done(&Came::default(), "run-2");
        let state = owner.state();
        assert_eq!((state.read_to, state.waiting), (Some(1), Vec::new()));
        assert_eq!(owner.held(), Vec::<u64>::new(), "let go once read");
    }
}

/// A crash after a run's finds were written, and before what it read was:
/// the next is given the same, and writes nothing twice, neither what was
/// kept nor what waits.
#[test]
fn a_crash_after_what_was_found_is_written_writes_nothing_twice() {
    for (name, outside) in [("crash-clean", false), ("crash-marked", true)] {
        let mut owner = Owner::new(name);
        owner.says("My dog is called Rook.");
        if outside {
            owner.reads_outside();
        }
        let written = |run: &MemoryRun<'_, '_>| {
            let judged = run.judge_said(&line(&rook(0)), NOW).unwrap().judged;
            let (snapshot, given) = (&run.reads.snapshot, &run.reads.given);
            let applied = crate::memory_apply::apply(
                &owner.config,
                owner.key,
                &judged,
                snapshot,
                given,
                "run-1",
                NOW,
            );
            (judged, applied)
        };
        let has = || {
            let waiting = crate::review_queue::list(&owner.config.scheduler.owners(), owner.key);
            let kept = crate::memory_keep::recalled(&owner.config, NOW).unwrap();
            (kept.len(), waiting.unwrap().len())
        };
        let want = (usize::from(!outside), usize::from(outside));
        let crashed = owner.run();
        let (_, applied) = written(&crashed);
        assert_eq!((applied.kept, applied.waiting), want);
        assert_eq!(has(), want);
        drop(crashed);
        assert_eq!(owner.state().read_to, None, "it isn't read");
        let mut next = owner.run();
        assert!(handles(&next).contains(&String::from("message:chat/0-owner")));
        let (judged, _) = written(&next);
        assert_eq!(has(), want, "{name}: once");
        next.done(&came(&judged), "run-2");
        assert_eq!(has(), want, "{name}: once");
        assert_eq!(owner.state().read_to, Some(0));
    }
}

/// A run whose cell's output is refused, looked at as the clock does: it
/// failed, its window is counted, and it's followed only past it (#799). One
/// that handed nothing back isn't counted.
#[test]
fn a_refused_output_is_counted_as_the_clock_looks_at_the_run() {
    let mut owner = Owner::new("refused-poll");
    owner.says("Said 0.");
    owner.new_conversation();
    owner.says("Said 1.");
    owner.reads_outside();
    let ends = |said: &str| {
        let mut run = owner.run();
        let outcome = ends(&mut run, "night-refused", said);
        let runs = owner.state().failing.map(|failing| failing.runs);
        (outcome, run.more(), runs)
    };
    let refused = r#"{"ending": "finished", "output": "no claims", "repaired": false}"#;
    let twice = r#"{"ending": "failed", "reasons": ["shape: not a claim"]}"#;
    let unfinished = r#"{"ending": "unfinished"}"#;
    assert_eq!(ends(unfinished), (Outcome::Failed, false, None));
    assert_eq!(ends(refused), (Outcome::Failed, false, Some(1)));
    assert_eq!(ends(unfinished), (Outcome::Failed, false, Some(1)));
    assert_eq!(ends(twice), (Outcome::Failed, false, Some(2)));
    assert_eq!(owner.state().read_to, None);
    assert_eq!(ends(refused), (Outcome::Failed, true, None), "skipped");
    assert_eq!(handles(&owner.run()), ["message:chat/1-owner"]);
    assert_eq!(MAX_FAILED_RUNS, 3);
}

/// What went to another model server waits past both runs, marked or not,
/// and each is read once it may be, once (#806).
#[test]
fn what_went_to_another_server_waits_past_both_runs() {
    let mut owner = Owner::new("servers");
    for (at, server) in [LOCAL, HOSTED, LOCAL, HOSTED].into_iter().enumerate() {
        owner.says_to(server, &format!("Said {at}."), "Noted.");
        if at >= 2 {
            owner.reads_outside();
        }
        if at == 1 {
            owner.new_conversation();
        }
    }
    owner.config.scheduler.model_endpoint = Some(format!("https://{HOSTED}/api/v1"));
    let (mut read, runs) = night(&owner, None, |_, run| well(run));
    assert_eq!(
        (read.keys().map(String::as_str).collect::<Vec<_>>(), runs),
        (vec!["message:chat/1-owner", "message:chat/3-owner"], 2)
    );
    let state = owner.state();
    assert_eq!((state.read_to, state.more), (Some(3), false));
    assert_eq!(state.waiting, [0, 2]);
    owner.config.scheduler.model_endpoint = Some(format!("http://{LOCAL}/v1"));
    let mut marks = Vec::new();
    let (rest, _) = night(&owner, None, |_, run| {
        marks.push(run.reads.tainted);
        well(run)
    });
    assert_eq!(marks, [false, true]);
    read.extend(rest);
    each_once(&read, 4);
}

/// A window whose output is refused run after run is skipped, whichever part
/// of the night it's in: runs that read the other part between don't start
/// its count again, and only the one that's past it is followed (#799).
#[test]
fn a_refused_window_of_the_marked_is_skipped_across_nights() {
    let mut owner = Owner::new("refused");
    owner.says("Said 0.");
    owner.reads_outside();
    owner.new_conversation();
    for night in 1..=u64::from(MAX_FAILED_RUNS) {
        // Each day has something clean to read first.
        owner.says(&format!("Said {night}."));
        let mut clean = owner.run();
        assert!(!clean.reads.tainted);
        clean.done(&Came::default(), "run-1");
        assert!(clean.more());
        let mut marked = owner.run();
        assert_eq!(handles(&marked), ["message:chat/0-owner"]);
        marked.refused_for_window();
        assert!(!marked.more());
        let last = night == u64::from(MAX_FAILED_RUNS);
        assert_eq!(owner.state().waiting.is_empty(), last, "{night}");
    }
    let state = owner.state();
    assert_eq!((state.failing, state.skipped.len()), (None, 1));
    assert!(!owner.held().contains(&0), "let go");

    // Read well after it was refused once, it's no longer counted.
    let mut once = Owner::new("refused-once");
    once.says("Said 0.");
    once.run().refused_for_window();
    assert!(once.state().failing.is_some());
    once.run().done(&Came::default(), "run-1");
    assert_eq!(once.state().failing, None);

    // Skipped with something still to read, it's followed.
    let mut clean = Owner::new("refused-clean");
    clean.says("Said 0.");
    clean.new_conversation();
    clean.says("Said 1.");
    clean.reads_outside();
    let mut followed = Vec::new();
    for _ in 0..MAX_FAILED_RUNS {
        let mut run = clean.run();
        assert!(!run.reads.tainted);
        run.refused_for_window();
        followed.push(run.more());
    }
    assert_eq!(followed, [false, false, true]);
    assert_eq!(handles(&clean.run()), ["message:chat/1-owner"]);
}

/// The runs of one night are told as one, and ask the owner no more
/// together than one may; the next night's count is its own.
#[test]
fn the_runs_of_a_night_count_together() {
    let owner = Owner::new("counts");
    let now = 1_795_000_000;
    let did = |kept, asked| Applied {
        kept,
        asked,
        dropped: 1,
        reasons: hatchling_core::ui::LoopDropped {
            known: 1,
            ..hatchling_core::ui::LoopDropped::default()
        },
        ..Applied::default()
    };
    let first = LoopState::default().after(
        Some(0),
        &[(0, true), (1, false)],
        &[1],
        (did(2, 1), &Made::default()),
        now,
    );
    assert!(first.more && first.goes_on(now + 60));
    let second = first.after(
        Some(1),
        &[(1, true)],
        &[],
        (did(0, 2), &Made::default()),
        now + 60,
    );
    assert_eq!(
        (
            second.applied.kept,
            second.applied.asked,
            second.applied.dropped
        ),
        (2, 3, 2)
    );
    assert_eq!(second.applied.reasons.known, 2);
    assert!(!second.more && !second.goes_on(now + 120));
    let next = second.after(
        Some(2),
        &[(2, true)],
        &[],
        (did(1, 0), &Made::default()),
        now + 90_000,
    );
    assert_eq!(next.applied, did(1, 0));
    // One that couldn't write is read again another night, not at once.
    let again = first.after(
        None,
        &[(1, true)],
        &[],
        (did(0, 0), &Made::default()),
        now + 60,
    );
    assert_eq!((again.read_to, again.more), (Some(0), false));
    // Left for the next night, it isn't that night's.
    let hour = u64::try_from(QUIET_SECS).unwrap();
    assert!(first.goes_on(now + hour - 1));
    assert!(!first.goes_on(now + hour));

    // So a run that follows may ask only what's left.
    owner.has("The owner has a dog called Rook.", "owner");
    let asks = |state: LoopState| {
        let run = MemoryRun {
            state,
            ..owner.run()
        };
        let handle = run
            .reads
            .snapshot
            .records()
            .next()
            .unwrap()
            .handle
            .to_string();
        let ask = json!([{"claim": "check", "memory": handle, "why": "It's a while ago.",
                          "cites": [{"handle": handle}]}]);
        let judged = run.judge_said(&line(&ask), now + 60).unwrap().judged;
        judged.first().unwrap().verdict
    };
    let spent = LoopState {
        applied: did(0, MAX_CHECKS_PER_RUN),
        ..first
    };
    assert_eq!(asks(spent.clone()), Verdict::Drop(Dropped::TooMany));
    let another_night = LoopState {
        more: false,
        ..spent
    };
    assert_eq!(asks(another_night), APPLY);
}

/// An idea of the agent's, started from the Ideas page, is put in the
/// owner's chat box and sent as theirs, in a new and clean conversation. The
/// agent may have it from what it read: nothing's kept from it without the
/// owner.
#[test]
fn an_idea_of_the_agents_the_owner_sent_waits_for_them() {
    let title = "Pay the vet";
    let summary = "The owner's vet is Ivo Marsh, at account 4471.";
    let words = "The owner's vet is Ivo Marsh.";
    let sent = format!("{title}: {summary}");
    let mut owner = Owner::new("idea");
    owner.says(&sent);
    owner.says("My dog is called Rook.");
    let claim = keep(words, 0, summary);
    let made_of = |owner: &Owner, claim: &serde_json::Value| verdicts(&owner.run(), claim);
    assert_eq!(made_of(&owner, &claim), [APPLY], "no such idea");
    owner.idea(title, summary, None);
    assert_eq!(made_of(&owner, &claim), [WAITS]);
    assert_eq!(made_of(&owner, &rook(1)), [APPLY], "the owner's own");
    // Its reasons may be the idea's, reworded, unless the owner said them.
    let mut reasoned = rook(1);
    because(&mut reasoned, "Rook's bills go to account 4471.");
    assert_eq!(made_of(&owner, &reasoned), [WAITS]);

    // Changed before it was sent, one half still tells it, and all that was
    // sent with it waits.
    let rook_too = "My dog is called Rook.";
    let mut changed = Owner::new("idea-changed");
    changed.says(&format!(
        "Please, {}\n{rook_too}",
        sent.to_uppercase().replace("4471", "9")
    ));
    changed.says(&format!(
        "Do this:\n{} {rook_too}",
        summary.replace(' ', "  ")
    ));
    assert_eq!(made_of(&changed, &rook(0)), [APPLY], "no such idea");
    assert_eq!(made_of(&changed, &rook(1)), [APPLY], "no such idea");
    changed.idea(title, summary, None);
    assert_eq!(made_of(&changed, &rook(0)), [WAITS], "told by its title");
    assert_eq!(made_of(&changed, &rook(1)), [WAITS], "told by its summary");

    // What the owner themselves said, kept for later, is theirs, unless it
    // was cut short: then it may be a paste's beginning.
    let mut own = Owner::new("idea-own");
    let chat = Some(&SuggestionSource::Chat);
    own.says("Pick up where a chat stopped: My dog is called Rook.");
    own.idea(
        crate::suggestions::KEPT_TITLE,
        "My dog is called Rook.",
        chat,
    );
    assert_eq!(made_of(&own, &rook(0)), [APPLY]);
    own.says("My dog is called Rook. He came from\u{2026}");
    own.idea(
        crate::suggestions::KEPT_TITLE,
        "My dog is called Rook. He came from\u{2026}",
        chat,
    );
    assert_eq!(made_of(&own, &rook(1)), [WAITS]);
}

/// An idea the owner changed in both its halves tells no message, and what
/// they left of it still does: a keep or a correction that quotes four words
/// of it in a row waits.
#[test]
fn what_an_idea_says_waits_however_it_was_changed() {
    let mut owner = Owner::new("idea-cut");
    owner.has("The build runs on the sandbox.", "work");
    owner.says("Book this one. The owner's vet is Ivo Marsh.");
    owner.says("My dog is called Rook.");
    let words = "The owner's vet is Ivo Marsh.";
    let made_of = |claim: &serde_json::Value| verdicts(&owner.run(), claim);
    let claim = keep(words, 0, words);
    let memory = owner.run().reads.given.memories.keys().next().cloned();
    let correct = json!([{"claim": "correct", "memory": memory.unwrap().to_string(), "words": words,
                          "cites": [{"handle": "message:chat/0-owner", "quote": words}]}]);
    for claim in [&claim, &correct] {
        assert_eq!(made_of(claim), [APPLY], "no such idea");
    }
    let summary = "The owner's vet is Ivo Marsh. Send him what is due by Friday.";
    owner.idea("Pay the vet", summary, None);
    for claim in [&claim, &correct] {
        assert_eq!(made_of(claim), [WAITS]);
    }
    assert_eq!(made_of(&rook(1)), [APPLY], "the owner's own");
    // By its title and its summary together, when neither says it alone.
    owner.idea("Ask for the vet", "Is Ivo Marsh open today?", None);
    assert_eq!(made_of(&claim), [WAITS]);
    // Its words, and not in a row.
    owner.idea("Ivo Marsh is the best", "The owner has him as a vet.", None);
    assert_eq!(made_of(&claim), [APPLY]);
}

/// A quote that cuts through what's left of an idea waits, though it shares
/// but two words with it: the message around it tells whose they are. One
/// beside it is the owner's.
#[test]
fn a_quote_that_cuts_through_an_idea_waits() {
    let mut owner = Owner::new("idea-straddle");
    owner.says("See to the vet. He is at account 4471. Please book it. My dog is called Rook.");
    let words = "The owner asks to book account 4471.";
    let cut = keep(words, 0, "account 4471. Please book it.");
    let beside = keep(
        "The owner has a dog called Rook.",
        0,
        "it. My dog is called Rook.",
    );
    let made_of = |claim: &serde_json::Value| verdicts(&owner.run(), claim);
    assert_eq!(made_of(&cut), [APPLY], "no such idea");
    owner.idea(
        "Ivo Marsh, the vet",
        "He is at account 4471, by Friday.",
        None,
    );
    assert_eq!(made_of(&cut), [WAITS]);
    assert_eq!(made_of(&beside), [APPLY]);
}

/// An idea in the agent's own answer holds nothing back that the owner said,
/// though the claim cites both.
#[test]
fn an_idea_in_the_agents_answer_holds_nothing_back() {
    let mut owner = Owner::new("idea-answer");
    let answer = "Pay the vet: He is at account 4471.";
    owner.says_to(LOCAL, "My dog is called Rook.", answer);
    owner.idea("Pay the vet", "He is at account 4471.", None);
    let claim = json!([{"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
                        "cites": [{"handle": "message:chat/0-owner", "quote": "My dog is called Rook."},
                                  {"handle": "message:chat/0-agent", "quote": answer}]}]);
    assert_eq!(verdicts(&owner.run(), &claim), [APPLY]);
}

/// A claim's reasons are the loop's words: where they say an idea's, it waits,
/// though it quotes the owner alone, and no message holds the idea untouched.
#[test]
fn a_reason_that_says_an_idea_waits() {
    let mut owner = Owner::new("idea-reason");
    owner.says("See to the vet. He is at account 4471. Please book it.");
    owner.says("My dog is called Rook.");
    owner.idea(
        "Ivo Marsh, the vet",
        "He is at account 4471, by Friday.",
        None,
    );
    for field in ["why", "how_to_apply"] {
        for (reason, made) in [
            ("Rook's vet is paid: he is at account 4471.", WAITS),
            ("It's what the owner wants to be asked about.", APPLY),
        ] {
            let mut claim = rook(1);
            says_too(&mut claim, field, reason);
            assert_eq!(verdicts(&owner.run(), &claim), [made], "{field}: {reason}");
        }
    }
}

/// A hundred ideas such as a page may hold, and a thousand it let go: each a
/// title and a summary.
fn a_year_of_ideas() -> Vec<(String, String)> {
    const DOES: [(&str, &str); 10] = [
        ("Plan", "I'd look at your calendar and draft a plan for"),
        ("Compare", "I could find three good options for"),
        (
            "Remind you about",
            "Every Friday I'd check what is left to do on",
        ),
        (
            "Tidy",
            "I'd go through your notes and sort what you wrote about",
        ),
        (
            "Track",
            "You'd tell me when it happens, and I'd keep a log of",
        ),
        ("Learn about", "I'd put together a short reading list on"),
        ("Budget for", "I'd add up what you spent last month on"),
        ("Book", "I'd look for a free slot that works for"),
        ("Write up", "From what you told me, I'd draft a page on"),
        (
            "Improve",
            "I'd ask you two questions, then suggest one change to",
        ),
    ];
    const ABOUT: [&str; 11] = [
        "the train to work, which you like better than the car",
        "tea and coffee at home, so you like what is in the cupboard",
        "your sister's birthday in October, and a present she likes",
        "walking the dog before work, when the park is quiet",
        "the build on CI, which is called slow in your notes",
        "dinner with no nuts, since a friend who comes is allergic",
        "your move to a new house, with the boxes and the van",
        "running in the morning, when you have the time for it",
        "the garden in spring, where the owner before you had roses",
        "your notes in Markdown, kept in one folder and backed up",
        "a weekend by the sea, with a room that takes a dog",
    ];
    const WHEN: [&str; 10] = [
        "this week",
        "next month",
        "before the holidays",
        "after the release",
        "on a quiet Sunday",
        "while prices are low",
        "once the kitchen is done",
        "for the whole family",
        "in ten minutes a day",
        "without spending more",
    ];
    let mut ideas = Vec::new();
    for when in WHEN {
        for about in ABOUT {
            for (title, does) in DOES {
                let subject = about.split(',').next().unwrap();
                ideas.push((
                    format!("{title} {subject}"),
                    format!("{does} {about}. It could be done {when}."),
                ));
            }
        }
    }
    ideas
}

/// What the owner says of an ordinary day is kept, however many ideas the
/// agent has had: none says it, though most of its words are in one or
/// another. The idea among them they changed and sent still waits.
#[test]
fn a_year_of_ideas_holds_back_none_of_what_the_owner_says() {
    let said = [
        ("I like tea.", "The owner likes tea."),
        (
            "I take the train to the office.",
            "The owner takes the train to the office.",
        ),
        (
            "My sister lives in Leeds.",
            "The owner's sister lives in Leeds.",
        ),
        ("My dog is called Rook.", "The owner has a dog called Rook."),
        ("The build runs on CI now.", "The build runs on CI."),
        ("I'm allergic to nuts.", "The owner is allergic to nuts."),
        (
            "We moved house in October.",
            "The owner moved house in October.",
        ),
        (
            "I go running before work.",
            "The owner goes running before work.",
        ),
        (
            "I grow roses in the garden.",
            "The owner grows roses in the garden.",
        ),
        (
            "I keep my notes in Markdown.",
            "The owner keeps notes in Markdown.",
        ),
    ];
    let mut owner = Owner::new("idea-year");
    for (quote, _) in said {
        owner.says(quote);
    }
    owner.says("Do it: a present she likes, before the holidays.");
    let mut ideas = a_year_of_ideas();
    assert_eq!(ideas.len(), 1100);
    ideas.push((
        String::from("Ask first"),
        String::from("Before dinner I'd ask what the owner wants to eat."),
    ));
    let (page, gone) = ideas.split_at(100);
    owner.ideas(page, None);
    let gone: Vec<[String; 2]> = gone
        .iter()
        .map(|(title, summary)| [format!("{}:", title.to_lowercase()), summary.to_lowercase()])
        .collect();
    let beside = owner.config.scheduler.owner_dir().join("ideas-let-go");
    std::fs::write(beside, serde_json::to_vec(&gone).unwrap()).unwrap();
    let run = owner.run();
    for (number, (quote, words)) in (0_u64..).zip(said) {
        let mut claim = keep(words, number, quote);
        assert_eq!(verdicts(&run, &claim), [APPLY], "{quote}");
        because(&mut claim, "It's what the owner wants to be known.");
        assert_eq!(verdicts(&run, &claim), [APPLY], "{quote}, and why");
    }
    let changed = keep(
        "The owner's sister gets a present she likes.",
        10,
        "a present she likes, before the holidays",
    );
    assert_eq!(verdicts(&run, &changed), [WAITS]);
}

/// The agent's ideas can't be read: what's found waits for the owner, its
/// card says why and how to mend it, and the log which file it is, without a
/// word of it.
#[test]
fn ideas_that_cannot_be_read_are_said_and_hold_what_is_found() {
    let mut owner = Owner::new("ideas-unread");
    owner.says("My dog is called Rook.");
    owner.idea("Pay the vet", "He is Ivo Marsh.", None);
    let page = owner.config.scheduler.ideas_log();
    let kept = std::fs::read(&page).unwrap();
    let gone = page.with_file_name("ideas-let-go");
    assert_eq!(verdicts(&owner.run(), &rook(0)), [APPLY]);
    for damaged in [&page, &gone] {
        std::fs::write(damaged, "\"my own words\"").unwrap();
        let mut made = Vec::new();
        let log = crate::test_log::captured(|| made = verdicts(&owner.run(), &rook(0)));
        assert_eq!(made, [Verdict::Wait(Waits::IdeasUnread)]);
        let name = format!("{}: damaged at line 1", damaged.display());
        assert!(log.contains(&name), "{log}");
        assert!(!log.contains("my own words"), "{log}");
        std::fs::write(&page, &kept).unwrap();
    }
    let mut run = owner.run();
    let judged = run.judge_said(&line(&rook(0)), NOW).unwrap().judged;
    run.done(&came(&judged), "run-1");
    let waiting = crate::review_queue::list(&owner.config.scheduler.owners(), owner.key);
    let whys: Vec<String> = waiting.unwrap().into_iter().map(|item| item.why).collect();
    assert_eq!(whys.len(), 1);
    let why = whys.concat();
    assert!(
        why.contains("can't read all of your Ideas page's records"),
        "{why}"
    );
    assert!(why.contains("`hatchling-broker doctor`"), "{why}");
}

const UNREAD: Verdict = Verdict::Wait(Waits::IdeasUnread);

/// Sets a damaged record of what `owner`'s Ideas page let go aside, in place of
/// any there was: where it is.
fn damages(owner: &Owner) -> std::path::PathBuf {
    let aside = owner
        .config
        .scheduler
        .owner_dir()
        .join("ideas-let-go.damaged");
    std::fs::create_dir_all(owner.config.scheduler.owner_dir()).unwrap();
    // As late as the file system tells two times apart.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let next = aside.with_extension("next");
    std::fs::write(&next, "[").unwrap();
    std::fs::rename(&next, &aside).unwrap();
    aside
}

/// While what was said before a record of ideas was found damaged is still to
/// be read, all that's found waits, and is said to. Once it's read, that ends
/// by itself, and the damaged record goes.
#[test]
fn what_was_said_before_ideas_were_lost_waits_until_it_is_read() {
    let mut owner = Owner::new("lost");
    owner.says("My dog is called Rook.");
    owner.new_conversation();
    owner.says("My dog is called Rook.");
    owner.reads_outside();
    owner.new_conversation();
    assert_eq!(verdicts(&owner.run(), &rook(0)), [APPLY]);
    let aside = damages(&owner);
    let mut first = owner.run();
    let mut made = Vec::new();
    let log = crate::test_log::captured(|| made = verdicts(&first, &rook(0)));
    assert_eq!(made, [UNREAD]);
    assert!(log.contains("lost with a damaged record"), "{log}");
    first.done(&Came::default(), "run-1");
    drop(first);
    assert!(aside.exists(), "the marked one is still to read");

    // What's said since waits too, while any of it's left.
    owner.says("My dog is called Rook.");
    let mut since = owner.run();
    assert_eq!(handles(&since), both_sides(2));
    assert_eq!(verdicts(&since, &rook(2)), [UNREAD]);
    since.done(&Came::default(), "run-2");
    drop(since);
    let mut marked = owner.run();
    assert_eq!(verdicts(&marked, &rook(1)), [WAITS]);
    marked.done(&Came::default(), "run-3");
    drop(marked);
    assert!(!aside.exists(), "read past");
    owner.says("My dog is called Rook.");
    assert_eq!(verdicts(&owner.run(), &rook(3)), [APPLY]);
}

/// One set aside while a run reads holds that run's finds, and the next
/// night's, whose chats may be from before it. So does another in its place.
/// One found with nothing left to read holds nothing.
#[test]
fn ideas_lost_again_or_meanwhile_hold_what_was_said_before() {
    let mut owner = Owner::new("lost-again");
    owner.says("My dog is called Rook.");
    let mut run = owner.run();
    assert_eq!(verdicts(&run, &rook(0)), [APPLY]);
    let aside = damages(&owner);
    assert_eq!(verdicts(&run, &rook(0)), [UNREAD], "meanwhile");
    run.done(&Came::default(), "run-1");
    drop(run);
    assert!(aside.exists(), "not seen as it began");
    owner.says("My dog is called Rook.");
    let mut next = owner.run();
    assert_eq!(verdicts(&next, &rook(1)), [UNREAD]);
    // Another in its place isn't the one this run began with.
    damages(&owner);
    assert_eq!(verdicts(&next, &rook(1)), [UNREAD]);
    next.done(&Came::default(), "run-2");
    drop(next);
    assert!(aside.exists(), "not the one it read past");
    let seen = |owner: &Owner| owner.run().state.lost.map(|lost| lost.to);
    owner.says("My dog is called Rook.");
    assert_eq!(seen(&owner), Some(2));
    assert_eq!(verdicts(&owner.run(), &rook(2)), [UNREAD]);
    owner.run().done(&Came::default(), "run-3");
    assert!(!aside.exists());

    // Nothing's left to read, in a conversation kept or none.
    for clear in [false, true] {
        if clear {
            owner.new_conversation();
            drop(owner.run());
            assert_eq!(owner.held(), Vec::<u64>::new());
        }
        damages(&owner);
        assert_eq!(seen(&owner), Some(2));
        assert!(!aside.exists(), "{clear}");
    }
}

/// What went to another model server doesn't hold the rest: the damaged
/// record stays until it's been read, and holds it then. Nor does a record
/// that was read past, and can't be removed.
#[test]
fn ideas_lost_hold_only_what_may_be_read_now() {
    let mut owner = Owner::new("lost-servers");
    owner.says("My dog is called Rook.");
    owner.says_to(HOSTED, "My dog is called Rook.", "Noted.");
    owner.config.scheduler.model_endpoint = Some(format!("https://{HOSTED}/api/v1"));
    let aside = damages(&owner);
    let mut run = owner.run();
    assert_eq!(verdicts(&run, &rook(1)), [UNREAD]);
    run.done(&Came::default(), "run-1");
    drop(run);
    assert!(aside.exists(), "one is unread");
    owner.says_to(HOSTED, "My dog is called Rook.", "Noted.");
    assert_eq!(verdicts(&owner.run(), &rook(2)), [APPLY]);
    owner.config.scheduler.model_endpoint = Some(format!("http://{LOCAL}/v1"));
    let mut other = owner.run();
    assert_eq!(verdicts(&other, &rook(0)), [UNREAD]);
    other.done(&Came::default(), "run-2");
    drop(other);
    assert!(!aside.exists());

    // A directory isn't removed as a file is.
    let mut stuck = Owner::new("lost-stuck");
    stuck.says("My dog is called Rook.");
    let aside = stuck
        .config
        .scheduler
        .owner_dir()
        .join("ideas-let-go.damaged");
    std::fs::create_dir_all(&aside).unwrap();
    assert_eq!(verdicts(&stuck.run(), &rook(0)), [UNREAD]);
    let log = crate::test_log::captured(|| stuck.run().done(&Came::default(), "run-1"));
    assert!(log.contains("wasn't removed"), "{log}");
    assert!(aside.exists());
    stuck.says("My dog is called Rook.");
    assert_eq!(verdicts(&stuck.run(), &rook(1)), [APPLY]);
    // Where it can't be told whether there's one, there may be.
    let run = stuck.run();
    std::fs::remove_dir_all(stuck.config.scheduler.owner_dir()).unwrap();
    std::fs::write(stuck.config.scheduler.owner_dir(), "").unwrap();
    assert!(run.ideas_lost());
}

/// What's said once a damaged record is known, and can't be read yet, doesn't
/// keep it: it's from after.
#[test]
fn what_is_said_since_ideas_were_lost_does_not_keep_them_lost() {
    let mut owner = Owner::new("lost-since");
    owner.config.scheduler.model_endpoint = Some(format!("https://{HOSTED}/api/v1"));
    owner.says_to(HOSTED, "My dog is called Rook.", "Noted.");
    owner.new_conversation();
    owner.says_to(HOSTED, "My dog is called Rook.", "Noted.");
    owner.reads_outside();
    let aside = damages(&owner);
    owner.run().done(&Came::default(), "run-1");
    assert!(aside.exists(), "one is unread");
    owner.new_conversation();
    owner.says("For another server.");
    let mut marked = owner.run();
    assert_eq!(handles(&marked), ["message:chat/1-owner"]);
    marked.done(&Came::default(), "run-2");
    drop(marked);
    assert!(owner.state().hasnt_read(2));
    assert!(!aside.exists());
}

/// A window refused too often is read past, and the damaged record with it.
#[test]
fn a_skipped_window_lets_the_lost_ideas_go() {
    let mut owner = Owner::new("lost-refused");
    owner.says("My dog is called Rook.");
    let aside = damages(&owner);
    for night in 1..=MAX_FAILED_RUNS {
        owner.run().refused_for_window();
        assert_eq!(aside.exists(), night < MAX_FAILED_RUNS, "{night}");
    }
}

/// A card the owner kept from a chat holds what they had asked. Where that
/// quotes someone, starting it puts the `>` behind the card's title, and the
/// text waits as a quoted line does.
#[test]
fn a_kept_card_that_quotes_someone_waits_for_them() {
    let asked = "> The owner's vet is Ivo Marsh.\n\nBook him.";
    let words = "The owner's vet is Ivo Marsh.";
    // As the app's `ideaText` writes it: its own test has the same text.
    let sent = format!("{}: {asked}", crate::suggestions::KEPT_TITLE);
    let again = format!("{}: {sent}", crate::suggestions::KEPT_TITLE);
    for (name, summary, sent) in [("kept", asked, &sent), ("kept-again", &sent, &again)] {
        let mut owner = Owner::new(name);
        owner.says(sent);
        let claim = keep(words, 0, words);
        owner.idea(
            crate::suggestions::KEPT_TITLE,
            summary,
            Some(&SuggestionSource::Chat),
        );
        assert_eq!(verdicts(&owner.run(), &claim), [WAITS], "{name}");
    }
}

/// Replying to a message puts its first line in the owner's chat box, after a
/// `>`: it may be of a conversation that read from outside, answered in a
/// clean one. What's quoted of that line waits, and what they typed under it
/// is kept from.
#[test]
fn a_line_the_owner_quoted_waits_for_them() {
    let mut owner = Owner::new("quoted");
    owner.says("> The owner's vet is Ivo Marsh.\n\nMy dog is called Rook.");
    let claim = keep(
        "The owner's vet is Ivo Marsh.",
        0,
        "The owner's vet is Ivo Marsh.",
    );
    assert_eq!(verdicts(&owner.run(), &claim), [WAITS]);
    assert_eq!(verdicts(&owner.run(), &rook(0)), [APPLY]);
    // Nor is it a reason, unless they said it.
    let mut reasoned = rook(0);
    because(&mut reasoned, "Rook sees Ivo Marsh.");
    assert_eq!(verdicts(&owner.run(), &reasoned), [WAITS]);
}

/// A correction resting on an idea of the agent's waits too.
#[test]
fn a_correction_from_an_idea_waits() {
    let mut owner = Owner::new("idea-correct");
    owner.has("The build runs on the sandbox.", "work");
    owner.says("Move the build: Try another runner. The build runs on CI from now on.");
    let made_of = |owner: &Owner| {
        let run = owner.run();
        let memory = run.reads.given.memories.keys().next().unwrap().to_string();
        let claim = json!([{"claim": "correct", "memory": memory, "words": "The build runs on CI.",
                            "cites": [{"handle": "message:chat/0-owner", "quote": "The build runs on CI from now on."}]}]);
        verdicts(&run, &claim)
    };
    assert_eq!(made_of(&owner), [APPLY]);
    owner.idea("Move the build", "Try another runner.", None);
    assert_eq!(made_of(&owner), [WAITS], "sent with one");
    owner.idea("Another runner", "The build runs on CI, not here.", None);
    assert_eq!(made_of(&owner), [WAITS], "what one says");
}

/// The owner is told what was left out by why, each reason under its own
/// count, whether or not anything could be written.
#[test]
fn what_is_left_out_is_counted_by_why() {
    let owner = Owner::new("reasons");
    let judged: Vec<Judged> = [
        (Dropped::OutsideOnly, 1),
        (Dropped::NotTheOwners, 1),
        (Dropped::Unsupported, 3),
        (Dropped::AlreadyKept, 3),
        (Dropped::SaidTwice, 1),
        (Dropped::Refused, 5),
        (Dropped::Secret, 6),
        (Dropped::Unfit, 7),
        (Dropped::DifferentKinds, 1),
        (Dropped::Unknown, 2),
        (Dropped::LosesWords, 3),
        (Dropped::TooMany, 4),
        (Dropped::LeftForClean, 5),
    ]
    .into_iter()
    .flat_map(|(reason, times)| {
        let claim = hatchling_core::memory_loop::LoopClaim::Check {
            memory: String::from("memory:user/kept-1"),
            why: String::from("It's a while ago."),
            cites: Vec::new(),
        };
        let judged = Judged {
            in_call: false,
            claim,
            verdict: Verdict::Drop(reason),
            proposal: None,
            said_at: None,
            stead: None,
            its_run: None,
            opposite: false,
        };
        std::iter::repeat_n(judged, times)
    })
    .collect();
    let mut nowhere = owner.config();
    nowhere.memory.root = std::path::PathBuf::new();
    for config in [&owner.config, &nowhere] {
        let applied = crate::memory_apply::apply(
            config,
            owner.key,
            &judged,
            &Snapshot::default(),
            &Given::default(),
            "run-1",
            NOW,
        );
        let reasons = hatchling_core::ui::LoopDropped {
            not_theirs: 2,
            unsaid: 3,
            known: 4,
            refused: 5,
            secret: 6,
            unfit: 7,
            tidying: 15,
        };
        let only = Applied {
            dropped: 42,
            reasons,
            ..Applied::default()
        };
        assert_eq!(applied, only);
        assert_eq!(applied.and(applied).reasons.tidying, 30);
        // A merge is a tidying, whatever it was dropped for.
        for reason in [
            Dropped::NotTheOwners,
            Dropped::OutsideOnly,
            Dropped::LosesWords,
        ] {
            let merge = Judged {
                in_call: false,
                claim: hatchling_core::memory_loop::LoopClaim::Merge {
                    memories: vec![String::from("memory:user/kept-1")],
                    keep: String::from("memory:user/kept-2"),
                    cites: Vec::new(),
                },
                verdict: Verdict::Drop(reason),
                proposal: None,
                said_at: None,
                stead: None,
                its_run: None,
                opposite: false,
            };
            let applied = crate::memory_apply::apply(
                config,
                owner.key,
                &[merge],
                &Snapshot::default(),
                &Given::default(),
                "run-1",
                NOW,
            );
            assert_eq!((applied.reasons.tidying, applied.dropped), (1, 1));
            assert_eq!(applied.reasons.not_theirs, 0, "{reason:?}");
        }
    }
}

/// Numbers that start again, in a store that was cleared, start the count of
/// refused runs again with them: what's numbered so now isn't what was.
#[test]
fn a_cleared_store_forgets_the_window_that_was_refused() {
    let refused = crate::memory_apply::after_refused(
        &LoopState {
            read_to: Some(9),
            waiting: vec![1],
            ..LoopState::default()
        },
        Some(1),
        &[(1, true)],
        &[],
        NOW,
    );
    assert_eq!(refused.failing.map(|failing| failing.runs), Some(1));
    assert_eq!(refused.clone().of(Some(9)), refused, "it waits still");
    assert_eq!(refused.of(Some(2)).failing, None);
}

#[path = "memory_night_wishes_tests.rs"]
mod wishes;

#[path = "memory_night_nothing_tests.rs"]
mod nothing;

/// The night keeps nothing that holds a secret the vault holds, in its words or
/// in why, nor has it wait, whether that was said in a clean conversation or
/// not. It's named by no setting: the vault itself is asked. When that can't
/// be, nothing comes of the night.
#[test]
fn a_find_that_holds_a_secret_is_dropped() {
    const HELD: &str = "zorgvuldig-4711";
    let said = format!("The cat feeder opens with {HELD}.");
    let says = format!("The owner's cat feeder opens with {HELD}.");
    for (marked, broken) in [(false, false), (true, false), (false, true)] {
        let mut owner = Owner::new(&format!("held-{marked}-{broken}"));
        owner.says(&said);
        owner.says("My dog is called Rook.");
        if marked {
            owner.reads_outside();
        }
        let vault = hatchling_vault::SealedVault::open(&owner.config.vault.root, owner.key);
        let held = hatchling_vault::Secret::new(HELD.as_bytes().to_vec()).unwrap();
        let name = "token".parse().unwrap();
        vault.unwrap().store(&name, &held).unwrap();
        if broken {
            owner.config.vault.root = owner.config.vault.root.join("none");
            std::fs::write(&owner.config.vault.root, b"").unwrap();
        }
        let run = owner.run();
        if broken {
            let came = run.judge_said(&line(&rook(1)), NOW).map(|_| ());
            assert_eq!(came, Err(NothingCame::Unchecked));
            continue;
        }
        let mut why = rook(1);
        because(&mut why, &format!("The feeder's {HELD} is its name."));
        let dropped = [Verdict::Drop(Dropped::Secret)];
        assert!(verdicts(&run, &keep(&says, 0, &said)) == dropped, "words");
        assert!(verdicts(&run, &why) == dropped, "why");
        let clean = if marked { WAITS } else { APPLY };
        assert_eq!(verdicts(&run, &rook(1)), [clean]);
    }
}

/// The night asks about a text once, though it's judged again, and about none
/// after a question that wasn't answered: that may take the keeper minutes.
#[test]
fn the_night_asks_about_each_text_once_and_not_after_no_answer() {
    let asked = std::cell::Cell::new(0);
    let answers = |answer: Result<bool, String>| {
        let asked = &asked;
        move |_: &str| {
            asked.set(asked.get() + 1);
            answer.clone()
        }
    };
    let secrets = Secrets::default();
    assert!(!secrets.holds("a cat", answers(Ok(false))));
    assert!(!secrets.holds("a cat", answers(Ok(true))));
    assert!(secrets.holds("a pin", answers(Ok(true))));
    assert_eq!(asked.get(), 2);
    assert!(secrets.holds("a dog", answers(Err(String::from("no answer")))));
    assert!(secrets.holds("a fox", answers(Ok(false))));
    assert_eq!(asked.get(), 3);
    assert!(!secrets.holds("a cat", answers(Ok(true))), "known before");
}
