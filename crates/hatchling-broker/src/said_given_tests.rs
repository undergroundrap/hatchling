//! What becomes of what a search found while it's being given (WO-081, #1494),
//! with every store real. No word of it is in an assertion's output.

use super::*;
use crate::conversation_store::said::{New, Read, Said};
use crate::conversation_store::side::SideChats;
use crate::said::InRun;
use crate::said::tests::Owner;
use crate::said_answers::look_up;
use crate::said_answers::tests::{ASKS_FOR_IT, Chat, SERVER};
use hatchling_core::ui::ChatMemory;
use hatchling_vault::fault::{Step, fail_no_more, fail_nth};

/// What is said of the boat in its chat, and answered.
const SAID: [(&str, &str); 3] = [
    ("The boat is blue.", "Kittiwake would suit it."),
    ("The boat is small.", "Then Puffin."),
    ("The boat is old.", "Gannet is an old name."),
];

fn kept(owner: &Owner) -> Read {
    let said = Said::of(&owner.config, &owner.key).unwrap();
    said.read().unwrap()
}

/// All of `read`, chosen for the run in `cell` of `main`, and given to it while
/// `lands` is done each time words were held, told how often.
fn given<'m>(
    main: &Chat<'_>,
    cell: &str,
    read: &'m Read,
    mut lands: impl FnMut(usize),
) -> (Chosen<'m>, Result<(), String>) {
    let run = main.run(cell);
    let talks = run.talks(read);
    let passages = read.messages.iter().map(|of| (of, of.text.clone()));
    let mut chosen = Chosen {
        passages: passages.collect(),
        ..Chosen::default()
    };
    let found = look_up(run, &talks, read.messages.iter());
    found.choose(&mut InRun::default(), &mut chosen, "boat");
    let mut nth = 0;
    let hold = |words: &str| {
        let new = crate::said::hold(run.config, run.keys, run.cell, words);
        nth += 1;
        lands(nth);
        new
    };
    let done = give(run, &talks, &mut chosen, hold);
    (chosen, done)
}

/// Which of [`SAID`]'s answers `words` have a piece of.
fn of(words: &[String]) -> Vec<usize> {
    let has = |at: &usize| {
        let answer = SAID.get(*at).map_or("", |(_, answer)| answer);
        words.iter().any(|words| words.contains(answer))
    };
    (0..SAID.len()).filter(has).collect()
}

fn pieces(chosen: &Chosen<'_>) -> Vec<String> {
    chosen.pieces.iter().map(|of| of.text.clone()).collect()
}

/// What the owner may do while a search gives what it found.
#[derive(Debug, Clone, Copy)]
enum Does {
    Forgets,
    DeletesTheMessage,
    DeletesTheChat,
    MakesItSeparate,
}

/// What the owner forgets, deletes or keeps separate while a search holds what
/// it found isn't given, whether its own words are held by then or not. It
/// isn't left on the disk of the chat that asked, nor counted as given. The
/// rest is given, and held.
#[test]
fn what_goes_while_its_held_is_neither_given_nor_kept() {
    for (does, stays) in [
        (Does::Forgets, vec![0, 2]),
        (Does::DeletesTheMessage, vec![0, 2]),
        (Does::DeletesTheChat, vec![]),
        (Does::MakesItSeparate, vec![]),
    ] {
        // After the first answer is held, the one that goes, and the last.
        for lands in 1..=SAID.len() {
            let owner = Owner::new(&format!("given-{does:?}-{lands}"));
            let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
            for (asks, answer) in SAID {
                boat.says(asks, answer);
            }
            let said = Said::of(&owner.config, &owner.key).unwrap();
            let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
            let act = || match does {
                Does::Forgets => {
                    let says = |text: &str| text.contains("Puffin");
                    said.forget_what_says(|_| false, says, &|_| true).unwrap();
                }
                Does::DeletesTheMessage => {
                    said.forget(|message| message.text == SAID[1].0).unwrap();
                }
                Does::DeletesTheChat => {
                    sides.remove(&boat.id, &[]).unwrap();
                    sides.finish(&boat.id);
                }
                Does::MakesItSeparate => {
                    let apart = sides.set_memory(&boat.id, ChatMemory::Separate, &[]);
                    apart.unwrap();
                }
            };
            let read = kept(&owner);
            let cell = main.runs(ASKS_FOR_IT);
            let (chosen, done) = given(&main, &cell, &read, |held| {
                if held == lands {
                    act();
                }
            });
            assert!(done.is_ok() && !chosen.unread, "{does:?} {lands}");
            assert_eq!(of(&pieces(&chosen)), stays, "{does:?} {lands}");
            let on_disk = main.store().held_words().unwrap();
            assert_eq!(of(&on_disk), stays, "{does:?} {lands}");
            // A memory that only the answer says leaves the message there.
            let there: Vec<u64> = chosen.passages.iter().map(|(of, _)| of.id).collect();
            let expected = match does {
                Does::Forgets => vec![0, 1, 2],
                Does::DeletesTheMessage => vec![0, 2],
                Does::DeletesTheChat | Does::MakesItSeparate => vec![],
            };
            assert_eq!(there, expected, "{does:?} {lands}");
            let counted = |id| crate::conversation_taint::said(&cell, |run| run.found(id));
            let counted: Vec<u64> = (0..3).filter(|id| counted(*id) == Some(true)).collect();
            assert_eq!(counted, expected, "{does:?} {lands}");
        }
    }
}

/// When the chat that asked is made separate or deleted meanwhile, its run is
/// given nothing of any other chat, neither an answer nor the owner's own
/// messages. Its own it still has.
#[test]
fn a_chat_that_shares_no_longer_is_given_nothing_of_another() {
    for goes in [false, true] {
        for lands in 1..=2 {
            let owner = Owner::new(&format!("given-asker-{goes}-{lands}"));
            let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
            let trip = Chat::side(&owner, "Trip");
            let [first, second, third] = SAID;
            main.says(first.0, first.1);
            boat.says(second.0, second.1);
            trip.says(third.0, third.1);
            let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
            let read = kept(&owner);
            let cell = trip.runs(ASKS_FOR_IT);
            let (chosen, done) = given(&trip, &cell, &read, |held| {
                if held == lands && goes {
                    sides.remove(&trip.id, &[]).unwrap();
                } else if held == lands {
                    let apart = sides.set_memory(&trip.id, ChatMemory::Separate, &[]);
                    apart.unwrap();
                }
            });
            assert!(done.is_ok() && !chosen.unread, "{goes} {lands}");
            let there: Vec<u64> = chosen.passages.iter().map(|(of, _)| of.id).collect();
            assert_eq!((there, chosen.pieces.len()), (vec![2], 0), "{goes} {lands}");
            let on_disk = trip.store().held_words().unwrap();
            assert!(on_disk.is_empty(), "{goes} {lands}");
        }
    }
}

/// A list of side chats that can't be read as it's all looked at once more
/// leaves the others' out, and the run is told that something may be missing.
#[test]
fn a_list_that_cant_be_read_meanwhile_is_told_of() {
    let owner = Owner::new("given-no-list");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, second, _] = SAID;
    boat.says(first.0, first.1);
    main.says(second.0, second.1);
    let read = kept(&owner);
    let cell = main.runs(ASKS_FOR_IT);
    let (chosen, done) = given(&main, &cell, &read, |_| owner.plants("chats", b"{"));
    assert!(done.is_ok() && chosen.unread);
    assert_eq!((chosen.passages.len(), chosen.pieces.len()), (1, 0));
}

/// A message that may be a paste is let go of as an answer is, and the chat that
/// asked doesn't count as one that read from outside for what it wasn't given.
#[test]
fn a_marked_message_that_goes_meanwhile_isnt_left_held() {
    let owner = Owner::new("given-marked");
    let main = Chat::main(&owner);
    let said = Said::of(&owner.config, &owner.key).unwrap();
    for text in ["The hall is free.", "The hall is red."] {
        let new = New {
            spoken: false,
            chat: "",
            at: 1_000,
            to: Some(SERVER),
            apart: false,
            marked: true,
            cut: None,
            text,
        };
        said.keep(&new, || true, || 0).unwrap();
    }
    let read = kept(&owner);
    let cell = main.runs(ASKS_FOR_IT);
    let (chosen, done) = given(&main, &cell, &read, |held| {
        // The second isn't held yet, so the deletion finds nothing of it.
        if held == 1 {
            said.forget(|message| message.id == 1).unwrap();
        }
    });
    let ids: Vec<u64> = chosen.passages.iter().map(|(of, _)| of.id).collect();
    assert!(done.is_ok() && ids == [0]);
    let on_disk = main.store().held_words().unwrap();
    assert!(on_disk == ["The hall is free."], "only what stands");
    assert_eq!(main.store().tainted(), Ok(false));
}

/// When it can't be told what's there still nothing is given, and nothing this
/// search held stays held. What an earlier one gave does.
#[test]
fn what_cant_be_told_again_isnt_given() {
    let owner = Owner::new("given-untold");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, second, _] = SAID;
    boat.says(first.0, first.1);
    let cell = main.runs(ASKS_FOR_IT);
    let read = kept(&owner);
    assert!(given(&main, &cell, &read, |_| {}).1.is_ok());
    boat.says(second.0, second.1);
    let read = kept(&owner);
    let (chosen, done) = given(&main, &cell, &read, |held| {
        if held == 2 {
            owner.plants("said-0", b"{");
        }
    });
    assert!(done.is_err() && chosen.passages.is_empty() && chosen.pieces.is_empty());
    assert_eq!(of(&main.store().held_words().unwrap()), [0]);
    // Nor to a run that's over, whose room can't be counted any more.
    let over = Owner::new("given-over");
    let main = Chat::main(&over);
    main.says(first.0, first.1);
    let read = kept(&over);
    let (chosen, done) = given(&main, "run-that-is-over", &read, |_| {});
    assert!(done.is_err() && chosen.passages.is_empty());
}

/// An answer that can't be told, or isn't what it was, isn't given though its
/// message is, and the run is told that one may be missing.
#[test]
fn an_answer_that_changes_meanwhile_isnt_given() {
    for can_be_told in [true, false] {
        let owner = Owner::new(&format!("given-changed-{can_be_told}"));
        let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
        let [first, ..] = SAID;
        boat.says(first.0, first.1);
        let read = kept(&owner);
        let cell = main.runs(ASKS_FOR_IT);
        let (chosen, done) = given(&main, &cell, &read, |_| {
            if can_be_told {
                // Its conversation reads from outside: the run isn't marked so.
                boat.store().taint_if(|| true).unwrap();
            } else {
                let entry = format!("{}-assistant-0", boat.id);
                owner.plants(&entry, b"\xff");
            }
        });
        let there = (done.is_ok(), chosen.passages.len(), chosen.pieces.len());
        assert_eq!(there, (true, 1, 0), "{can_be_told}");
        assert!(chosen.unread, "{can_be_told}");
        assert!(main.store().held_words().unwrap().is_empty());
    }
}

/// All the owner asked to delete, and that isn't all gone yet, is given to no
/// run: nor when they ask while a search is at work.
#[test]
fn what_is_to_go_meanwhile_isnt_given() {
    let owner = Owner::new("given-to-go");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, ..] = SAID;
    boat.says(first.0, first.1);
    let read = kept(&owner);
    let cell = main.runs(ASKS_FOR_IT);
    let (chosen, done) = given(&main, &cell, &read, |_| owner.plants("said-going", b"{}"));
    assert!(done.is_ok() && chosen.passages.is_empty() && chosen.pieces.is_empty());
    assert!(main.store().held_words().unwrap().is_empty());
}

/// A write whose last step failed may have put the words there: they're let go
/// of too.
#[test]
fn what_may_have_been_held_is_let_go_of() {
    let owner = Owner::new("given-half-held");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, second, _] = SAID;
    boat.says(first.0, first.1);
    boat.says(second.0, second.1);
    let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
    let read = kept(&owner);
    let cell = main.runs(ASKS_FOR_IT);
    let (chosen, done) = given(&main, &cell, &read, |held| {
        if held == 1 {
            let apart = sides.set_memory(&boat.id, ChatMemory::Separate, &[]);
            apart.unwrap();
            fail_nth(Step::DirSync, 0);
        }
    });
    assert!(fail_no_more(), "the second's write was to fail");
    assert!(done.is_ok() && chosen.pieces.is_empty());
    assert!(main.store().held_words().unwrap().is_empty());
}

/// What isn't given is let go of with the store still locked, as it was looked
/// at: the owner can forget nothing between.
#[test]
fn what_isnt_given_goes_before_the_owner_can_do_more() {
    let owner = Owner::new("given-locked");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, ..] = SAID;
    boat.says(first.0, first.1);
    let store = main.store();
    store.hold_if(|| true, "Gannet.").unwrap();
    let read = kept(&owner);
    let talks = main.run("run-given-locked").talks(&read);
    let (config, key) = (&owner.config, &owner.key);
    let (lands, landed) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let judges = |now: AtOnce| {
            assert_eq!(now.messages.len(), 1);
            scope.spawn(move || {
                let said = Said::of(config, key).unwrap();
                said.forget(|message| message.id == 0).unwrap();
                let held = ConversationStore::of(config, key).unwrap().held_words();
                lands.send(held.unwrap().is_empty()).unwrap();
            });
            let wait = std::time::Duration::from_millis(200);
            assert!(landed.recv_timeout(wait).is_err(), "it was locked");
            vec![String::from("Gannet.")]
        };
        store.at_once(&[0], &[], &talks, judges).unwrap();
        assert!(landed.recv().unwrap(), "it went first");
    });
}

/// Words that can't be let go of are held still, and nothing else goes wrong.
#[test]
fn what_cant_be_let_go_of_stays_held() {
    let owner = Owner::new("given-stays");
    let (main, boat) = (Chat::main(&owner), Chat::side(&owner, "Boat"));
    let [first, ..] = SAID;
    boat.says(first.0, first.1);
    let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
    let read = kept(&owner);
    let cell = main.runs(ASKS_FOR_IT);
    let (chosen, done) = given(&main, &cell, &read, |_| {
        let apart = sides.set_memory(&boat.id, ChatMemory::Separate, &[]);
        apart.unwrap();
        fail_nth(Step::Remove, 0);
    });
    assert!(fail_no_more(), "it was to let go of them");
    assert!(done.is_ok() && chosen.pieces.is_empty());
    assert_eq!(of(&main.store().held_words().unwrap()), [0]);
}
