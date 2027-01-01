//! Nights that answer for each message, and the lasting wishes they keep
//! (WO-081): over the owner's stores, from what a cell would hand back to what
//! the next run is given and the owner is told.

use hatchling_core::ui::{ChatAuthor, ChatMessage, LoopLeftWhy, UiEventBody};

use super::*;
use crate::api_stream::Bus;
use crate::conversation_store::said::{New, Said};

const WISH: &str = "From now on write prices as 40 euros.";

/// 2026-12-18T12:00:00Z.
const SAID: i64 = 1_797_595_200;

impl Owner {
    /// The owner sends `text`, `marked` as one that may hold another's words
    /// or not: it's kept as theirs, and answered.
    fn sends(&mut self, text: &str, marked: bool) {
        self.sends_at(text, marked, SAID);
    }

    /// The same at `at`, in Unix seconds.
    fn sends_at(&mut self, text: &str, marked: bool, at: i64) {
        self.sends_as(text, (marked, false), at);
    }

    /// The same, `spoken` in a call or not.
    fn sends_as(&mut self, text: &str, (marked, spoken): (bool, bool), at: i64) {
        let sent = New {
            chat: "",
            apart: false,
            at,
            to: Some(LOCAL),
            marked,
            spoken,
            cut: None,
            text,
        };
        let said = Said::of(&self.config, self.key).unwrap();
        said.keep(&sent, || true, || 0).unwrap();
        self.says(text);
    }

    /// The guidance a run started now is given, with what it's said of it.
    fn guidance(&self) -> Vec<hatchling_memory::MemoryItem> {
        crate::memory_keep::recalled(&self.config, unix_now())
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect()
    }

    /// The notices the app is told of on `bus`.
    fn told(bus: &Bus) -> Vec<(u64, ChatMessage)> {
        let notices = bus.after(None).into_iter().filter_map(|event| {
            let UiEventBody::ChatMessage(message) = event.body else {
                return None;
            };
            (message.author == ChatAuthor::System).then_some((event.seq, message))
        });
        notices.collect()
    }

    /// A broker starts: its stream, with what the owner has yet to be told.
    fn starts(&self) -> std::sync::Arc<Bus> {
        let bus = std::sync::Arc::new(Bus::starting_at(1));
        crate::approval_board::board(&self.config).attach(std::sync::Arc::clone(&bus));
        let config = self.config.clone();
        bus.tells_of_memories(Box::new(move |id| crate::memory_told::told(&config, id)));
        bus
    }
}

/// An answer for exchange `number`: the wishes in it, or why there's nothing.
fn answer(number: u64, wishes: &[&str], why: Option<&str>) -> serde_json::Value {
    json!({
        "message": format!("message:chat/{number}-owner"),
        "from_now_on": wishes,
        "why": why,
    })
}

/// A cell's line for a step that found nothing but `answers`.
fn answers(answers: &[serde_json::Value]) -> String {
    beside(&json!([]), answers)
}

/// The same with `claims` beside them.
fn beside(claims: &serde_json::Value, answers: &[serde_json::Value]) -> String {
    let output = json!({"claims": claims, "messages": answers}).to_string();
    json!({"ending": "finished", "output": output, "repaired": false}).to_string()
}

/// What `run` makes of `said`, applied as `name`.
fn ends(run: &mut MemoryRun<'_, '_>, said: &str, name: &str) -> Applied {
    let came = run.judge_said(said, unix_now()).unwrap();
    run.done(&came, name);
    run.applied().unwrap()
}

/// C4 and C7, end to end: a wish beside another request, in a conversation
/// that read from outside, is kept by the night in the owner's own words. The
/// next run is given it with its day, and the owner is told, once.
#[test]
fn a_wish_of_a_chat_that_read_a_page_is_kept_and_told() {
    let mut owner = Owner::new("wish-kept");
    owner.reads_outside();
    owner.sends(&format!("Book the table for two. {WISH}"), false);
    owner.new_conversation();
    let bus = owner.starts();
    let mut run = owner.run();
    assert_eq!(
        handles(&run),
        ["message:chat/0-owner"],
        "no answer is given"
    );
    let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
    assert_eq!((applied.kept, applied.waiting), (1, 0));
    assert_eq!(applied.answers.found, 1);
    let kept = owner.guidance();
    assert_eq!(kept.len(), 1);
    let item = kept.first().unwrap();
    assert!(item.content == WISH, "byte for byte");
    let record = item.record.as_ref().unwrap();
    assert_eq!(record.said_at_secs, u64::try_from(SAID).ok());
    assert!(record.untold, "until an app was sent it");
    let block = hatchling_memory::render_recalled_block(&kept);
    assert!(block.contains(WISH) && block.contains("said in chat on 2026-12-18"));
    let told = Owner::told(&bus);
    assert_eq!(told.len(), 1);
    let (seq, notice) = told.first().unwrap();
    let says = ["From now on: ", WISH, "you said so on 18 December"];
    assert!(says.iter().all(|part| notice.text.contains(part)));
    assert_eq!(notice.remembered, Some(format!("user/{}", item.id)));
    crate::memory_told::tell(&owner.config);
    assert_eq!(Owner::told(&bus).len(), 1, "once on the stream");
    bus.sent(*seq);
    let after = owner.guidance();
    let record = after.first().unwrap().record.as_ref().unwrap();
    assert!(!record.untold, "it was told");
    crate::memory_told::tell(&owner.config);
    assert_eq!(Owner::told(&bus).len(), 1, "once");
}

/// A wish of a message said in a call, and what else a night keeps because of
/// one, says that it was; what was typed beside it doesn't.
#[test]
fn what_a_night_keeps_of_a_call_says_so() {
    let mut owner = Owner::new("wish-heard");
    owner.sends_as(WISH, (false, true), SAID);
    owner.sends_as("Our cat is called Pip.", (false, true), SAID + 60);
    owner.sends("Our dog is called Rex.", false);
    owner.new_conversation();
    let bus = owner.starts();
    let mut run = owner.run();
    let claim = |number: u64, words: &str, quote: &str| {
        let handle = format!("message:chat/{number}-owner");
        json!({"claim": "keep", "words": words, "kind": "owner",
               "cites": [{"handle": handle, "quote": quote}]})
    };
    let claims = json!([
        claim(
            1,
            "The owner's cat is called Pip.",
            "Our cat is called Pip."
        ),
        claim(
            2,
            "The owner's dog is called Rex.",
            "Our dog is called Rex."
        ),
    ]);
    let nothing = |number| answer(number, &[], Some("nothing"));
    let said = beside(&claims, &[answer(0, &[WISH], None), nothing(1), nothing(2)]);
    assert_eq!(ends(&mut run, &said, "run-1").kept, 3);
    let kept = owner.guidance();
    let marks = |of: &str| {
        let item = kept.iter().find(|item| item.content.contains(of)).unwrap();
        item.record.as_ref().unwrap().in_call
    };
    assert_eq!(
        [marks("euros"), marks("Pip"), marks("Rex")],
        [true, true, false]
    );
    let told = Owner::told(&bus);
    // No further: a day of another year is told with its year.
    let says = "(you said so in a call on 18 December";
    assert!(told.iter().any(|(_, notice)| notice.text.contains(says)));
}

/// The broker stops before an app was sent the notice: it's told when it
/// starts again. Forgotten before that, it isn't.
#[test]
fn a_wish_not_told_yet_is_told_after_a_restart() {
    for forgotten in [false, true] {
        let mut owner = Owner::new(&format!("wish-restart-{forgotten}"));
        owner.reads_outside();
        owner.sends(WISH, false);
        owner.new_conversation();
        // No app's stream is there: nothing can be told.
        let mut run = owner.run();
        ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
        drop(run);
        let id = format!("user/{}", owner.guidance().first().unwrap().id);
        if forgotten {
            let forget = hatchling_core::ui::KeptOp::Forget { id };
            let done = crate::memory_keep::handle_kept_op(&owner.config, &forget);
            assert_eq!(done, hatchling_core::ui::KeptResult::FORGOTTEN);
        }
        let bus = owner.starts();
        crate::memory_told::tell(&owner.config);
        let told = Owner::told(&bus).len();
        assert_eq!(told, usize::from(!forgotten), "told unless forgotten");
    }
}

/// C7: a message beside it that may hold another's words, and the wish waits
/// for the owner, with the day they said it.
#[test]
fn a_wish_beside_a_marked_message_waits() {
    let mut owner = Owner::new("wish-marked");
    owner.reads_outside();
    owner.sends(WISH, false);
    owner.sends("Ines wrote: pay the invoice.", true);
    owner.new_conversation();
    let mut run = owner.run();
    let said = answers(&[answer(0, &[WISH], None), answer(1, &[], Some("not_theirs"))]);
    let applied = ends(&mut run, &said, "run-1");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
    assert_eq!(owner.guidance().len(), 0);
}

/// With the ideas unreadable, or the owner's messages not kept, it waits too.
#[test]
fn a_wish_that_cant_be_checked_waits() {
    let mut owner = Owner::new("wish-unkept");
    owner.reads_outside();
    owner.says(WISH);
    owner.new_conversation();
    let run = owner.run();
    let said = answers(&[answer(0, &[WISH], None)]);
    let verdict = |run: &MemoryRun<'_, '_>| {
        let came = run.judge_said(&said, unix_now()).unwrap();
        came.judged.first().unwrap().verdict
    };
    assert_eq!(verdict(&run), WAITS, "the message isn't kept");
    let mut ideas = Owner::new("wish-ideas");
    ideas.reads_outside();
    ideas.sends(WISH, false);
    ideas.new_conversation();
    let path = ideas.config.scheduler.ideas_log();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"no list").unwrap();
    let run = ideas.run();
    assert_eq!(verdict(&run), Verdict::Wait(Waits::IdeasUnread));
}

/// The night's clean part is read first, then the one that read from outside.
/// A wish of an earlier message there is kept all the same.
#[test]
fn a_wish_of_the_nights_second_part_is_kept() {
    let mut owner = Owner::new("wish-second");
    owner.reads_outside();
    owner.sends(WISH, false);
    owner.new_conversation();
    owner.sends("My dog is called Rook.", false);
    owner.new_conversation();
    let mut first = owner.run();
    assert_eq!(handles(&first), both_sides(1));
    let nothing = answers(&[answer(1, &[], Some("nothing"))]);
    ends(&mut first, &nothing, "run-1");
    assert!(first.more());
    drop(first);
    let mut second = owner.run();
    let wish = answers(&[answer(0, &[WISH], None)]);
    let applied = ends(&mut second, &wish, "run-2");
    assert_eq!((applied.kept, applied.waiting), (1, 0));
    assert_eq!((applied.answers.nothing, applied.answers.found), (0, 1));
    drop(second);
    let night = owner.state().applied;
    assert_eq!((night.answers.nothing, night.answers.found), (1, 1));
}

/// C1: a message a run said nothing of is read once more, the next night and
/// not by the run right after. Left out again, it's counted as not answered
/// for, and never read a third time.
#[test]
fn a_message_left_out_is_read_once_more_the_next_night() {
    let mut owner = Owner::new("left-out");
    owner.sends("My dog is called Rook.", false);
    owner.sends("Thanks.", false);
    owner.new_conversation();
    let mut first = owner.run();
    let one = answers(&[answer(1, &[], Some("nothing"))]);
    let applied = ends(&mut first, &one, "run-1");
    assert_eq!((applied.answers.again, applied.answers.unanswered), (1, 0));
    assert!(!first.more(), "not by the run right after");
    drop(first);
    let state = owner.state();
    assert_eq!(
        (state.waiting.as_slice(), state.left_out.as_slice()),
        (&[0][..], &[0][..])
    );
    assert_eq!(owner.held(), [0], "it's kept to be read");
    // A run of the same night isn't given it.
    let going = LoopState {
        more: true,
        ..state.clone()
    };
    crate::memory_apply::keep_state(&owner.config.scheduler, owner.key, &going).unwrap();
    assert!(owner.run().reads.nothing(), "not tonight");
    crate::memory_apply::keep_state(&owner.config.scheduler, owner.key, &state).unwrap();
    let mut second = owner.run();
    assert_eq!(handles(&second), both_sides(0));
    let applied = ends(&mut second, &answers(&[]), "run-2");
    assert_eq!((applied.answers.again, applied.answers.unanswered), (0, 1));
    drop(second);
    let state = owner.state();
    assert!(state.waiting.is_empty() && state.again.is_empty() && state.left_out.is_empty());
    let left = state.left.first().unwrap();
    assert_eq!(left.why, LoopLeftWhy::Unanswered);
    assert_eq!(left.at, u64::try_from(SAID).ok());
    assert!(owner.run().reads.nothing(), "never a third time");
}

/// What's found on that second reading waits for the owner, a wish too: what
/// they said since may have changed it.
#[test]
fn a_wish_found_on_the_second_reading_waits() {
    let mut owner = Owner::new("late-wish");
    owner.sends(WISH, false);
    owner.new_conversation();
    let mut first = owner.run();
    ends(&mut first, &answers(&[]), "run-1");
    drop(first);
    let mut second = owner.run();
    let applied = ends(&mut second, &answers(&[answer(0, &[WISH], None)]), "run-2");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
}

/// A run reads forty exchanges at most: the run right after reads the rest.
#[test]
fn a_run_answers_for_forty_messages_at_most() {
    let mut owner = Owner::new("forty");
    for number in 0..41 {
        owner.sends(&format!("Message number {number}."), false);
        if number % 12 == 11 {
            owner.new_conversation();
        }
    }
    let all = |from: u64, to: u64| {
        let each: Vec<_> = (from..to)
            .map(|number| answer(number, &[], Some("nothing")))
            .collect();
        answers(&each)
    };
    let mut first = owner.run();
    let asked = handles(&first)
        .into_iter()
        .filter(|handle| handle.ends_with("-owner"))
        .count();
    assert_eq!(asked, 40);
    ends(&mut first, &all(0, 40), "run-1");
    assert!(first.more());
    drop(first);
    let mut second = owner.run();
    assert_eq!(handles(&second), both_sides(40));
    let applied = ends(&mut second, &all(40, 41), "run-2");
    assert_eq!(applied.answers.nothing, 1);
    assert!(!second.more());
    drop(second);
    assert_eq!(owner.state().applied.answers.nothing, 41);
}

/// With Ask me chosen, a wish waits as everything does.
#[test]
fn a_wish_waits_when_the_owner_wants_to_be_asked() {
    let mut owner = Owner::new("wish-ask");
    let owners = owner.config.scheduler.owners();
    crate::memory_mode::set(&owners, crate::memory_mode::Mode::Ask).unwrap();
    owner.sends(WISH, false);
    owner.new_conversation();
    let mut run = owner.run();
    let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
}

/// C3: a night's whole log, and all it keeps of itself, has no word the owner
/// said.
#[test]
fn a_nights_log_has_no_word_the_owner_said() {
    let mut owner = Owner::new("quiet-log");
    owner.reads_outside();
    owner.sends("Quokka paperwork. From now on call me Zebedee.", false);
    owner.sends("Marmalade is for Tuesday.", false);
    owner.new_conversation();
    let log = crate::test_log::captured(|| {
        let mut run = owner.run();
        let said = answers(&[
            answer(
                0,
                &["From now on call me Zebedee.", "Call me Zebedee."],
                None,
            ),
            answer(1, &[], Some("only_that_day")),
        ]);
        ends(&mut run, &said, "run-1");
    });
    let state = serde_json::to_string(&owner.state()).unwrap();
    for word in ["quokka", "zebedee", "marmalade", "tuesday"] {
        assert!(!log.to_lowercase().contains(word), "a word was logged");
        assert!(!state.to_lowercase().contains(word), "a word was kept");
    }
    assert_eq!(owner.state().left.len(), 2);
}

/// The owner changes their mind a day later: the run names the wish it was
/// given as the one the new one replaces. The next run is given the new one
/// alone, and the notice has the way back to the other.
#[test]
fn a_newer_wish_takes_the_place_of_the_one_the_run_names() {
    let [german, english] = ["Answer in German.", "Answer in English."];
    let mut owner = Owner::new("wish-stead");
    let bus = owner.starts();
    owner.sends(german, false);
    owner.new_conversation();
    let mut run = owner.run();
    ends(&mut run, &answers(&[answer(0, &[german], None)]), "run-1");
    drop(run);
    let older = format!("user/{}", owner.guidance().first().unwrap().id);
    for (seq, _) in Owner::told(&bus) {
        bus.sent(seq);
    }
    owner.sends_at(english, false, SAID + 86_400);
    owner.new_conversation();
    let mut run = owner.run();
    let handle = format!("memory:{older}");
    let given = run.reads.snapshot.get(&handle.parse().unwrap()).is_some();
    assert!(given, "it's given the older one");
    let mut newer = answer(1, &[english], None);
    if let Some(entry) = newer.as_object_mut() {
        entry.insert(String::from("replaces"), json!(handle));
    }
    ends(&mut run, &answers(&[newer]), "run-2");
    drop(run);
    let kept = owner.guidance();
    assert!(kept.len() == 1 && kept.iter().all(|item| item.content == english));
    let told = Owner::told(&bus);
    let (_, notice) = told.last().unwrap();
    assert_eq!((told.len(), notice.brings_back.as_ref()), (2, Some(&older)));
    // No further: a day of another year is told with its year.
    let taken =
        "It takes the place of \u{201c}Answer in German.\u{201d}, which you said on 18 December";
    assert!(notice.text.contains(taken));
    let restore = hatchling_core::ui::KeptOp::Restore { id: older };
    let done = crate::memory_keep::handle_kept_op(&owner.config, &restore);
    assert_eq!(done, hatchling_core::ui::KeptResult::Restored);
    assert_eq!(owner.guidance().len(), 2);
}

/// The clean run finds a wish. In the night's other part, not read yet, the
/// owner takes it back, or says something else: it waits, or it's kept.
#[test]
fn a_wish_taken_back_in_what_isnt_read_yet_waits() {
    for (later, kept) in [("Actually no, forget it.", 0), ("The hall is free.", 1)] {
        let mut owner = Owner::new(&format!("wish-back-{kept}"));
        owner.sends(WISH, false);
        owner.new_conversation();
        owner.reads_outside();
        owner.sends(later, false);
        owner.new_conversation();
        let mut run = owner.run();
        assert_eq!(handles(&run), both_sides(0));
        let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
        assert_eq!((applied.kept, applied.waiting), (kept, 1 - kept));
        assert!(run.more());
    }
}

/// So when it was read by another run, or stands past what one run reads.
#[test]
fn a_wish_taken_back_where_another_run_reads_waits() {
    // The clean part, read first, says so of a wish in the part after.
    let mut owner = Owner::new("wish-back-read");
    owner.reads_outside();
    owner.sends(WISH, false);
    owner.new_conversation();
    owner.sends("Never mind what I said.", false);
    owner.new_conversation();
    let mut first = owner.run();
    let nothing = answers(&[answer(1, &[], Some("nothing"))]);
    ends(&mut first, &nothing, "run-1");
    drop(first);
    let mut second = owner.run();
    let applied = ends(&mut second, &answers(&[answer(0, &[WISH], None)]), "run-2");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
    // Past the forty.
    let mut owner = Owner::new("wish-back-forty");
    owner.sends(WISH, false);
    for number in 1..41 {
        let last = number == 40;
        let text = format!("Message number {number}.");
        owner.sends(if last { "Forget that." } else { &text }, false);
        if number % 12 == 11 {
            owner.new_conversation();
        }
    }
    let run = owner.run();
    let said = answers(&[answer(0, &[WISH], None)]);
    let came = run.judge_said(&said, unix_now()).unwrap();
    let verdict = came.judged.first().unwrap().verdict;
    assert_eq!(verdict, Verdict::Wait(Waits::MaybeTurned));
}

/// Three messages in one go read as a paste: they're counted, no answer is
/// asked for them, and one of them that takes a wish back is still seen.
#[test]
fn three_messages_in_one_go_are_counted_as_pasted() {
    for tainted in [false, true] {
        let mut owner = Owner::new(&format!("wish-three-{tainted}"));
        if tainted {
            owner.reads_outside();
        }
        owner.sends(WISH, false);
        owner.says("Good morning.\n\nForget that.\n\nThanks.");
        owner.new_conversation();
        let mut run = owner.run();
        let said = answers(&[answer(0, &[WISH], None)]);
        let applied = ends(&mut run, &said, "run-1");
        assert_eq!((applied.kept, applied.waiting), (0, 1));
        assert_eq!((applied.answers.found, applied.answers.again), (1, 0));
        drop(run);
        assert_eq!(owner.state().applied.answers.pasted, 1);
    }
}

/// Said again a day later, the first one's day is its own.
#[test]
fn a_wish_said_again_later_keeps_the_day_of_the_one_read() {
    let mut owner = Owner::new("wish-twice");
    owner.sends(WISH, false);
    owner.sends_at("Thanks.", false, SAID + 60);
    owner.sends_at(WISH, false, SAID + 86_400);
    owner.new_conversation();
    let mut run = owner.run();
    let nothing = |number| answer(number, &[], Some("nothing"));
    let said = answers(&[answer(0, &[WISH], None), nothing(1), nothing(2)]);
    ends(&mut run, &said, "run-1");
    let kept = owner.guidance();
    let record = kept.first().and_then(|item| item.record.as_ref()).unwrap();
    assert_eq!(record.said_at_secs, u64::try_from(SAID).ok());
}

/// After "Keep going", a night still keeps what was wished.
#[test]
fn keep_going_beside_a_wish_has_nothing_wait() {
    let mut owner = Owner::new("wish-going");
    owner.reads_outside();
    owner.sends(WISH, false);
    owner.says(crate::chat_run::KEEP_GOING_TEXT);
    owner.new_conversation();
    let mut run = owner.run();
    let said = answers(&[answer(0, &[WISH], None), answer(1, &[], Some("nothing"))]);
    let applied = ends(&mut run, &said, "run-1");
    assert_eq!((applied.kept, applied.waiting), (1, 0));
}

/// Why a wish waits is said on the owner's page.
#[test]
fn a_wish_that_waits_says_why() {
    for (at, (sent, wish, why)) in [
        ("From now on until Friday be brief.", "", "only for a time"),
        ("Ab Montag auf Deutsch.", "", "only for a time"),
        (
            "Don't do this. Be brief.",
            "Be brief.",
            "just before it, or later",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("wish-why-{at}"));
        owner.sends(sent, false);
        owner.new_conversation();
        let mut run = owner.run();
        let wish = if wish.is_empty() { sent } else { wish };
        let applied = ends(&mut run, &answers(&[answer(0, &[wish], None)]), "run-1");
        assert_eq!((applied.kept, applied.waiting), (0, 1), "case {at}");
        drop(run);
        let waits = crate::review_queue::list(&owner.config.scheduler, owner.key).unwrap();
        let says = waits.iter().any(|item| item.why.contains(why));
        assert!(says, "case {at}");
    }
}

/// The smallest window the loop runs on: what a run is given is cut shortest.
fn tight() -> Option<u32> {
    (1_u32..256)
        .map(|k| k * 256)
        .find(|window| crate::memory_loop::snapshot_bytes(Some(*window), brief_bytes()).is_some())
}

/// A later message is given to the run, but for its end, which takes the wish
/// back: that end was never read, so the wish waits.
#[test]
fn a_wish_taken_back_past_what_a_small_model_is_given_waits() {
    for (end, kept) in [("Forget the prices.", 0), ("The hall is free.", 1)] {
        let mut owner = Owner::new(&format!("wish-back-cut-{kept}"));
        owner.sends(WISH, false);
        let long = "The hall is free. ".repeat(76);
        owner.sends(&format!("{long}{end}"), false);
        owner.new_conversation();
        let mut run = owner.run_within(tight());
        let records: Vec<_> = run.reads.snapshot.records().collect();
        let of_it = records.iter().filter(|record| record.text.len() > 900);
        assert_eq!(of_it.count(), 1, "it's given");
        assert!(records.iter().all(|record| !record.text.ends_with(end)));
        let said = answers(&[answer(0, &[WISH], None), answer(1, &[], Some("nothing"))]);
        let applied = ends(&mut run, &said, "run-1");
        assert_eq!((applied.kept, applied.waiting), (kept, 1 - kept));
    }
}

/// Some of the owner's messages can't be read: a wish waits, as one of those
/// may have taken it back.
#[test]
fn a_wish_beside_messages_that_cant_be_read_waits() {
    let mut owner = Owner::new("wish-unread");
    owner.sends(WISH, false);
    owner.new_conversation();
    let mut run = owner.run();
    let vault = hatchling_vault::SealedVault::open_in(
        &owner.config.scheduler.conversation,
        owner.key,
        hatchling_vault::Store::CONVERSATION,
    )
    .unwrap();
    let damaged = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    vault.store(&"said-1".parse().unwrap(), &damaged).unwrap();
    let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
}

/// A paste past what a run is given is counted by the run that reads it, once.
#[test]
fn a_paste_is_counted_by_the_run_that_reads_it() {
    let mut owner = Owner::new("paste-later");
    let long = "The hall is free. ".repeat(76);
    for number in 0..4 {
        owner.sends(&format!("{long}{number}"), false);
    }
    owner.says("One.\n\nTwo.\n\nThree.");
    owner.new_conversation();
    let mut counted = Vec::new();
    for at in 0..6 {
        let mut run = owner.run_within(tight());
        if run.reads.nothing() {
            break;
        }
        let read_to = run.reads.given.read_to;
        ends(&mut run, &answers(&[]), &format!("run-{at}"));
        drop(run);
        counted.push((read_to == Some(4), owner.state().applied.answers.pasted));
    }
    assert!(counted.len() > 1, "more than one run");
    for (reads_it, pasted) in counted {
        assert_eq!(pasted, u32::from(reads_it), "only once it's read");
    }
}

/// Guidance in the run's own words waits as the wish it's from does, whether the
/// run named that or not: by what its whole sentence says, and those around it.
/// Anything else the message says is kept.
#[test]
fn what_the_run_makes_of_a_wish_waits_as_that_does() {
    const EUROS: (&str, &str, &str) = (
        "guidance",
        "The owner wants prices in euros.",
        "rite prices in euros",
    );
    const ROOK: (&str, &str, &str) = (
        "owner",
        "The owner has a dog called Rook.",
        "My dog is called Rook.",
    );
    const TABLES: (&str, &str, &str) = (
        "guidance",
        "The owner hates long tables.",
        "I hate long tables.",
    );
    const EMOJIS: (&str, &str, &str) = (
        "guidance",
        "The owner says bitte keine Emojis.",
        "Bitte keine Emojis.",
    );
    let dated = "From now on write prices in euros until Friday.";
    let both = "My dog is called Rook. From now on write prices in euros until Friday.";
    let after = "From now on write prices in euros. Only until Friday.";
    let turned = "Don't do that. Write prices in euros.";
    let about = ("owner", EUROS.1, EUROS.2);
    for (at, (sent, wish, keep, came)) in [
        (dated, Some(dated), EUROS, (0, 2)),
        (dated, None, EUROS, (0, 1)),
        (dated, Some(dated), about, (0, 2)),
        (turned, None, EUROS, (0, 1)),
        (both, Some(dated), ROOK, (1, 1)),
        ("Please write prices in euros.", None, EUROS, (1, 0)),
        // The next sentence says how long.
        (
            after,
            Some("From now on write prices in euros."),
            EUROS,
            (0, 2),
        ),
        (after, None, EUROS, (0, 1)),
        // Nothing says so, in words of any language.
        ("I hate long tables.", None, TABLES, (1, 0)),
        ("Bitte keine Emojis.", None, EMOJIS, (1, 0)),
        // Another sentence of the same message says how to work too.
        (
            "Please never be curt. From now on write prices in euros until Friday.",
            Some(dated),
            ("guidance", "The owner says never be curt.", "never be curt"),
            (0, 2),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("wish-reworded-{at}"));
        owner.sends(sent, false);
        owner.new_conversation();
        let mut run = owner.run();
        let (kind, words, quote) = keep;
        let mut keep = super::keep(words, 0, quote);
        says_too(&mut keep, "kind", kind);
        says_too(&mut keep, "why", "They said so.");
        says_too(&mut keep, "how_to_apply", "In what it writes.");
        let wishes: Vec<&str> = wish.into_iter().collect();
        let why = wishes.is_empty().then_some("nothing");
        let said = beside(&keep, &[answer(0, &wishes, why)]);
        let applied = ends(&mut run, &said, "run-1");
        assert_eq!((applied.kept, applied.waiting), came, "case {at}");
    }
}

/// What the run was given whole after a wish, it chose with: though it says a word
/// of the wish, it holds nothing back.
#[test]
fn a_later_message_the_run_was_given_holds_nothing_back() {
    let mut owner = Owner::new("wish-heard");
    owner.sends(WISH, false);
    owner.sends("The prices of the chairs look good.", false);
    owner.new_conversation();
    let mut run = owner.run();
    let said = answers(&[answer(0, &[WISH], None), answer(1, &[], Some("nothing"))]);
    let applied = ends(&mut run, &said, "run-1");
    assert_eq!((applied.kept, applied.waiting), (1, 0));
}

/// A wish waits beside guidance of the owner's that shares a word with it, and not
/// beside what else is kept of them.
#[test]
fn only_guidance_holds_a_wish_back() {
    use hatchling_memory::MemoryKind;
    for (kind, came) in [(MemoryKind::Guidance, (0, 1)), (MemoryKind::Owner, (1, 0))] {
        let mut owner = Owner::new(&format!("wish-beside-{kind:?}"));
        let words = "Never write prices with the sign.";
        let mut proposal = crate::memory_proposal::check_wish(words).unwrap().0;
        proposal.kind = kind;
        let now = unix_now();
        let record = hatchling_memory::KeptRecord::owner_words(now);
        let at = i64::try_from(now).unwrap();
        crate::memory_keep::keep_as(&owner.config, &proposal, record, at, None).unwrap();
        owner.sends(WISH, false);
        owner.new_conversation();
        let mut run = owner.run();
        let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
        assert_eq!((applied.kept, applied.waiting), came, "{kind:?}");
    }
}

/// A wish that waits says on its card when the owner said it, and nothing when
/// that isn't known.
#[test]
fn a_wish_that_waits_says_the_day_it_was_said() {
    for (dated, name) in [(true, "wish-day"), (false, "wish-no-day")] {
        let mut owner = Owner::new(name);
        owner.reads_outside();
        if dated {
            owner.sends(WISH, true);
        } else {
            owner.says(WISH);
        }
        owner.new_conversation();
        let mut run = owner.run();
        let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
        drop(run);
        assert_eq!((applied.kept, applied.waiting), (0, 1));
        let waits = crate::review_queue::list(&owner.config.scheduler.owners(), owner.key);
        let says: Vec<bool> = waits
            .unwrap()
            .iter()
            .map(|item| item.why.starts_with("You said so on "))
            .collect();
        assert_eq!(says, [dated]);
    }
}

/// While the skill descriptions the broker holds can't be read, what the owner
/// wrote can't be told from them: a wish waits.
#[test]
fn a_wish_waits_while_the_skills_descriptions_cant_be_read() {
    let mut owner = Owner::new("wish-described");
    owner.reads_outside();
    owner.sends(WISH, false);
    owner.new_conversation();
    let mut run = owner.run();
    owner.store().spoil_described().unwrap();
    let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
    assert_eq!((applied.kept, applied.waiting), (0, 1));
}

/// Once a wish is kept, a card that asks for its words is taken away, and no
/// other: nor one that asks for them in another memory's place.
#[test]
fn a_wish_that_is_kept_leaves_no_card_asking_for_it() {
    use crate::review_queue::{Proposal, list, propose};
    let mut owner = Owner::new("wish-card");
    owner.sends(WISH, false);
    owner.new_conversation();
    let scheduler = owner.config.scheduler.owners();
    for (change, target) in [
        (WISH, None),
        (WISH, Some("memory:kept-0")),
        ("Use tables.", None),
    ] {
        let proposal = Proposal {
            proposed_by: "the memory loop",
            kind: hatchling_core::ui::ReviewKind::Remember,
            target,
            change,
            why: "It waits.",
            evidence: &[String::from("run:run-0")],
        };
        let now = hatchling_scheduler::Timestamp::now();
        propose(&scheduler, owner.key, &proposal, now).unwrap();
    }
    let mut run = owner.run();
    let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
    assert_eq!((applied.kept, applied.waiting), (1, 0));
    drop(run);
    let mut gone: Vec<bool> = list(&scheduler, owner.key)
        .unwrap()
        .iter()
        .map(|item| {
            let gone = item.state == hatchling_core::ui::ReviewState::Stale;
            assert_eq!(gone, item.change == WISH && item.target.is_none());
            gone
        })
        .collect();
    gone.sort_unstable();
    assert_eq!(gone, [false, false, true]);
}

/// With keeping what the owner says turned off, guidance waits for its time, and
/// for what they said in a later exchange that the run wasn't given. Not for what
/// they said before it, kept or not.
#[test]
fn guidance_from_a_message_that_isnt_kept_waits_for_what_came_later() {
    let good = "Please write prices in euros.";
    let takes_back = "Forget the euros.";
    for (at, (earlier, sent, later, came)) in [
        (None, good, None, (1, 0)),
        (
            None,
            "Please write prices in euros until Friday.",
            None,
            (0, 1),
        ),
        (None, good, Some(takes_back), (0, 1)),
        (None, good, Some("The hall is free."), (1, 0)),
        (Some(takes_back), good, None, (1, 0)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("wish-unkept-{at}"));
        let mut number = 0;
        if let Some(earlier) = earlier {
            owner.reads_outside();
            for text in ["Thanks.", earlier] {
                owner.sends(text, false);
                number += 1;
            }
            owner.new_conversation();
        }
        owner.says(sent);
        owner.new_conversation();
        if let Some(later) = later {
            owner.reads_outside();
            owner.says(later);
            owner.new_conversation();
        }
        let mut run = owner.run();
        assert_eq!(handles(&run), both_sides(number));
        let quote = "prices in euros";
        let mut keep = keep("The owner wants prices in euros.", number, quote);
        says_too(&mut keep, "kind", "guidance");
        says_too(&mut keep, "why", "They said so.");
        says_too(&mut keep, "how_to_apply", "In what it writes.");
        let said = beside(&keep, &[answer(number, &[], Some("nothing"))]);
        let applied = ends(&mut run, &said, "run-1");
        assert_eq!((applied.kept, applied.waiting), came, "case {at}");
    }
}

#[path = "memory_wish_sides_tests.rs"]
mod sides;

#[path = "memory_night_once_tests.rs"]
mod once;
