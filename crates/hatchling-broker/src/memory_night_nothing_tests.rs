//! Runs of the memory loop that came to nothing (#1539): what's noted of each,
//! by how it ended.

use hatchling_core::ui::{KeptOp, KeptResult, LoopFailed};

use super::*;
use crate::conversation_store::said::Said;

const REFUSED: &str = r#"{"ending": "finished", "output": "no claims", "repaired": false}"#;
const UNFINISHED: &str = r#"{"ending": "unfinished"}"#;

/// A cell's line for a step that found nothing to change.
fn no_change() -> String {
    let output = json!({"claims": [], "no_change": true}).to_string();
    json!({"ending": "finished", "output": output, "repaired": false}).to_string()
}

impl Owner {
    /// Why the loop's last try came to nothing, and how many nights did.
    fn noted(&self) -> Option<(LoopNothing, u32)> {
        let nothing = self.state().nothing?;
        Some((nothing.why, nothing.nights))
    }

    /// Starts the loop as the clock does, with no cells to be had, and looks at
    /// it once.
    fn starts_cell_less(&self) -> Result<Option<Outcome>, String> {
        let env = crate::run_launcher::RunEnv {
            spawner: std::path::PathBuf::from("/no-such-hatchling-spawner"),
            agent_bin: std::path::PathBuf::from("/bin/true"),
            run_root: self.config.scheduler.root.join("runs"),
            timeout: std::time::Duration::from_secs(5),
            chat_timeout: std::time::Duration::from_secs(5),
        };
        std::thread::scope(|scope| {
            let cells = CellLauncher::new(scope, &self.config, self.key, env);
            MemoryLauncher::new(cells, &self.config, self.key)
                .start(LOOP, false)
                .map(|mut run| run.poll())
        })
    }

    /// What the Memory page is told of the last try.
    fn page_says(&self) -> Option<LoopFailed> {
        let report = crate::memory_loop_report::handle(&self.config, self.key, &KeptOp::Loop);
        if let KeptResult::Loop { report } = report {
            report.failed
        } else {
            unreachable!("the loop is reported")
        }
    }
}

/// Each end that came to nothing is noted by its reason alone, and none of what
/// was read or written stands in it. A night that works takes it away.
#[test]
fn each_end_is_noted_by_its_reason_and_a_night_that_works_clears_it() {
    let mut owner = Owner::new("nothing-ends");
    owner.says("My dog is called Rook.");
    let twice = r#"{"ending": "failed", "reasons": ["shape: Rook isn't a claim"]}"#;
    for (said, why) in [
        (UNFINISHED, LoopNothing::Unfinished),
        ("I read of Rook.", LoopNothing::Stopped),
        (REFUSED, LoopNothing::Refused),
        (twice, LoopNothing::Refused),
    ] {
        let outcome = ends(&mut owner.run(), "nothing-ends", said);
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(owner.noted(), Some((why, 1)), "one night's");
        let written = serde_json::to_string(&owner.state()).unwrap();
        for word in ["Rook", "claim", "shape"] {
            assert!(!written.contains(word), "{word}");
        }
        let page = owner.page_says();
        assert_eq!(page.map(|failed| failed.why), Some(why));
    }
    assert_eq!(owner.state().failing.map(|failing| failing.runs), Some(2));
    let outcome = ends(&mut owner.run(), "nothing-ends", &no_change());
    assert_eq!(outcome, Outcome::Done);
    assert_eq!((owner.noted(), owner.page_says()), (None, None));
    assert!(owner.state().last_run.is_some());
}

/// The first part of a night worked and the one that follows it came to nothing:
/// what the first did stays, with that something is left.
#[test]
fn a_follower_that_fails_leaves_what_the_first_did() {
    let mut owner = Owner::new("nothing-follower");
    owner.says("Said 0.");
    owner.new_conversation();
    owner.says("Said 1.");
    owner.reads_outside();
    let first = ends(&mut owner.run(), "nothing-first", &no_change());
    assert_eq!(first, Outcome::Done);
    let before = owner.state();
    assert!(before.more);
    for said in [UNFINISHED, REFUSED] {
        let outcome = ends(&mut owner.run(), "nothing-second", said);
        assert_eq!(outcome, Outcome::Failed);
        let after = owner.state();
        assert!(after.nothing.is_some());
        assert_eq!((after.last_run, after.more), (before.last_run, true));
        assert!(after.applied == before.applied && after.left == before.left);
    }
}

/// One turned away by its model's provider is said, and counts as no night, but
/// on its last try, which the clock takes for a failure.
#[test]
fn a_run_turned_away_is_said_and_counts_only_on_its_last_try() {
    let mut owner = Owner::new("nothing-turned-away");
    owner.says("My dog is called Rook.");
    let turned_away = |key: bool, last: bool| {
        let hit = HeldHit::default();
        if last {
            hit.last_try();
        }
        if key {
            hit.key_told(true);
        } else {
            hit.used_up_told(1_900_000_000);
        }
        let mut run = owner.run();
        let cell = crate::run_launcher::tests::exited_run("nothing-turned-away", 1, UNFINISHED);
        run.cell = Some((cell, hit));
        let _ = run.poll();
        owner.noted()
    };
    assert_eq!(turned_away(true, false), Some((LoopNothing::KeyRefused, 0)));
    let used_up = LoopNothing::CallsUsedUp;
    assert_eq!(turned_away(false, false), Some((used_up, 0)));
    assert_eq!(turned_away(false, true), Some((used_up, 1)));
}

/// A run stopped for a chat or a pause, and one whose words the owner deleted
/// while it read them, came to no failure: nothing is noted.
#[test]
fn a_run_stopped_or_deleted_from_is_not_noted() {
    let mut owner = Owner::new("nothing-stopped");
    owner.says("My dog is called Rook.");
    let mut run = owner.run();
    let cell = crate::run_launcher::tests::exited_run("nothing-stopped", 1, UNFINISHED);
    run.cell = Some((cell, HeldHit::default()));
    run.stop();
    assert_eq!(run.poll(), Some(Outcome::Stopped));
    assert_eq!(owner.noted(), None);
    let config = owner.config();
    let model = crate::model_choice::server(&config.scheduler);
    let mut run = begun(&config, owner.key, &model).unwrap();
    let said = Said::of(&owner.config, owner.key).unwrap();
    said.forget_what_says(|_| false, |said| said.contains("Rook"), &|_| true)
        .unwrap();
    let outcome = ends(&mut run, "nothing-deleted", &no_change());
    assert_eq!(outcome, Outcome::Stopped);
    assert_eq!(owner.noted(), None);
}

/// A night that couldn't start is noted too: with no cell to be had, or as what
/// it reads can't be read. What was read before is as it was.
#[test]
fn a_night_that_cant_start_is_noted() {
    let mut owner = Owner::new("nothing-start");
    owner.says("My dog is called Rook.");
    assert!(owner.starts_cell_less().is_err());
    assert_eq!(owner.noted(), Some((LoopNothing::NotStarted, 1)));
    assert_eq!(owner.state().read_to, None, "still to read");
    let root = &owner.config.scheduler.conversation;
    let store = hatchling_vault::Store::CONVERSATION;
    let vault = hatchling_vault::SealedVault::open_in(root, owner.key, store).unwrap();
    let damaged = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    vault.store(&"index".parse().unwrap(), &damaged).unwrap();
    assert!(owner.starts_cell_less().is_err());
    assert_eq!(owner.noted(), Some((LoopNothing::Unreadable, 1)));
}

/// A model whose window can't hold what a run needs: that's said, as nothing
/// runs. With nothing to read there's nothing to say, and what was said goes.
#[test]
fn a_window_too_small_is_noted_while_there_is_something_to_read() {
    let mut owner = Owner::new("nothing-window");
    owner.config.scheduler.model_context_window = Some(8_192);
    let nothing_new = Ok(Some(Outcome::NothingNew));
    assert_eq!(owner.starts_cell_less(), nothing_new);
    assert_eq!(owner.noted(), None, "there's nothing to read");
    owner.says("My dog is called Rook.");
    assert_eq!(owner.starts_cell_less(), nothing_new);
    assert_eq!(owner.noted(), Some((LoopNothing::TooSmall, 1)));
    let page = owner.page_says().map(|failed| failed.why);
    assert_eq!(page, Some(LoopNothing::TooSmall));
    owner.new_conversation();
    owner.forgets("Rook");
    assert_eq!(owner.starts_cell_less(), nothing_new);
    assert_eq!(owner.noted(), None, "nothing is left to try");
}

/// A run whose finds couldn't be written, not one of them, came to nothing: it
/// says so, not that nothing changed, and it's all read again.
#[test]
fn a_run_none_of_whose_finds_could_be_written_came_to_nothing() {
    let mut owner = Owner::new("nothing-kept");
    owner.says("My dog is called Rook.");
    let mut run = owner.run();
    // The place memories are kept isn't one any more.
    let kept = owner.config.memory.root.clone();
    let _ = std::fs::remove_dir_all(&kept);
    std::fs::write(&kept, b"").unwrap();
    let outcome = ends(&mut run, "nothing-kept", &line(&rook(0)));
    std::fs::remove_file(&kept).unwrap();
    assert_eq!(outcome, Outcome::Failed);
    let state = owner.state();
    assert_eq!(owner.noted(), Some((LoopNothing::NotKept, 1)));
    assert_eq!((state.last_run, state.read_to), (None, None));
    let outcome = ends(&mut owner.run(), "nothing-kept", &line(&rook(0)));
    assert_eq!((outcome, owner.noted()), (Outcome::Done, None));
    assert_eq!(owner.state().applied.kept, 1);
}

/// A night whose finds couldn't be checked for a secret came to nothing, and
/// says so: nothing of it is kept or dropped, however often it happens. The next
/// that gets an answer is given the same messages, and keeps what's in them.
#[test]
fn a_run_whose_finds_couldnt_be_checked_is_read_again() {
    let mut owner = Owner::new("nothing-unchecked");
    owner.says("My dog is called Rook.");
    owner.says("My cat is called Pip.");
    let there = owner.config.vault.root.clone();
    let broken = owner.config.scheduler.root.with_extension("no-vault");
    std::fs::write(&broken, b"").unwrap();
    owner.config.vault.root.clone_from(&broken);
    let given = |owner: &Owner| -> Vec<u64> {
        let run = owner.run();
        run.reads.unread.iter().map(|(number, _)| *number).collect()
    };
    let first = given(&owner);
    assert_eq!(first.len(), 2);
    // More often than a window that's refused is read (#799).
    for _ in 0..4 {
        let outcome = ends(&mut owner.run(), "nothing-unchecked", &line(&rook(0)));
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(
            owner.noted(),
            Some((LoopNothing::Unchecked, 1)),
            "one night's"
        );
        let state = owner.state();
        assert_eq!((state.last_run, state.read_to), (None, None));
        assert_eq!((state.skipped.len(), state.left.len()), (0, 0));
        assert_eq!(given(&owner), first);
    }
    let page = owner.page_says().map(|failed| failed.why);
    assert_eq!(page, Some(LoopNothing::Unchecked));
    std::fs::remove_file(&broken).unwrap();
    owner.config.vault.root = there;
    let outcome = ends(&mut owner.run(), "nothing-unchecked", &line(&rook(0)));
    assert_eq!((outcome, owner.noted()), (Outcome::Done, None));
    assert_eq!(owner.state().applied.kept, 1);
}

/// Runs refused for a window are in a row only while none between them had its
/// output taken, though nothing of that could be written: the window isn't
/// skipped unread (#799).
#[test]
fn a_run_whose_finds_werent_kept_ends_the_refused_ones_in_a_row() {
    let mut owner = Owner::new("nothing-in-a-row");
    owner.says("My dog is called Rook.");
    let root = owner.config.memory.root.clone();
    let ends = |said: &str, written: bool| {
        let mut run = owner.run();
        if !written {
            let _ = std::fs::remove_dir_all(&root);
            std::fs::write(&root, b"").unwrap();
        }
        let outcome = ends(&mut run, "nothing-in-a-row", said);
        if !written {
            std::fs::remove_file(&root).unwrap();
        }
        assert_eq!(outcome, Outcome::Failed);
        let state = owner.state();
        assert_eq!((state.read_to, state.skipped.len()), (None, 0));
        state.failing.map(|failing| failing.runs)
    };
    assert_eq!(ends(REFUSED, true), Some(1));
    assert_eq!(ends(REFUSED, true), Some(2));
    assert_eq!(ends(&line(&rook(0)), false), None, "its output was taken");
    assert_eq!(ends(REFUSED, true), Some(1));
}

/// A night that works before any app was sent the notice takes it back.
#[test]
fn a_night_that_works_takes_back_what_no_app_was_sent() {
    let mut owner = Owner::new("nothing-taken-back");
    owner.says("My dog is called Rook.");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let came = (LoopNothing::Unfinished, true);
    for ago in [3, 2, 1] {
        let at = unix_now() - ago * 86_400;
        crate::memory_nothing::note(&owner.config, owner.key, came, at);
    }
    assert_eq!(bus.after(None).len(), 1);
    let outcome = ends(&mut owner.run(), "nothing-taken-back", &no_change());
    assert_eq!(outcome, Outcome::Done);
    assert!(bus.after(None).is_empty());
}

/// A memory from before records can't be asked about, however often it's tried:
/// what was read with it is taken as read, and nothing is said to have failed.
#[test]
fn a_memory_without_a_record_leaves_no_window_to_read_again() {
    let mut owner = Owner::new("nothing-no-record");
    crate::memory_apply::tests::kept_before_records(&owner.config, "old", "They like tea.");
    owner.says("My dog is called Rook.");
    let claims = json!([{"claim": "check", "memory": "memory:user/old", "why": "It's old.",
                         "cites": [{"handle": "memory:user/old"}]}]);
    let outcome = ends(&mut owner.run(), "nothing-no-record", &line(&claims));
    assert_eq!((outcome, owner.noted()), (Outcome::Done, None));
    let state = owner.state();
    assert_eq!((state.read_to, state.applied.stale), (Some(0), 1));
}

/// That it came to nothing can't be written: the run ends as it would, and what
/// it leaves is what was there.
#[test]
fn an_end_that_cant_be_noted_ends_all_the_same() {
    let mut owner = Owner::new("nothing-unwritten");
    owner.says("My dog is called Rook.");
    let mut run = owner.run();
    let before = owner.state();
    let cell = crate::run_launcher::tests::exited_run("nothing-unwritten", 1, "");
    run.cell = Some((cell, HeldHit::default()));
    let step = hatchling_vault::fault::Step::TempWrite;
    hatchling_vault::fault::fail_from(step, 0, 9);
    assert_eq!(run.poll(), Some(Outcome::Failed));
    assert!(hatchling_vault::fault::fail_no_more());
    assert_eq!(owner.state(), before);
}
