//! WO-081: an exchange's number is given once, whatever of the store is lost
//! or can't be read, and whichever version ran in between.

use std::collections::{BTreeMap, BTreeSet};

use hatchling_core::conversation::{Bounds, ChatExchange, Conversation};
use hatchling_core::run_record::{JobState, RunRecord};
use hatchling_vault::{MasterKey, SealedVault, Secret, Store};

use super::super::said::{Before, Said, tests::new};
use super::super::{INDEX, tests::kept};
use super::*;
use crate::Config;

const OPEN: &str = "said-open";
const ASIDE: &str = "aside";

fn vault<'k>(config: &Config, key: &'k MasterKey) -> SealedVault<'k> {
    SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION).unwrap()
}

/// Keeps one more exchange, and says the number it was given.
fn keep(store: &ConversationStore<'_>, text: &str) -> u64 {
    let mut talk = Conversation::default();
    let exchange = ChatExchange {
        user: text.to_owned(),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::LEAST);
    assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
    store.last_number().unwrap().unwrap()
}

/// Loses each entry of `names` that's there.
fn loses(config: &Config, names: &[&str]) {
    for name in names {
        let path = config.scheduler.conversation.join(name);
        if path.exists() {
            std::fs::remove_file(path).unwrap();
        }
    }
}

/// What the entry says, and it's all it says.
fn noted(config: &Config, key: &MasterKey) -> u64 {
    let secret = vault(config, key).fetch(&NUMBERS.parse().unwrap()).unwrap();
    let Numbers { below } = serde_json::from_slice(secret.as_bytes()).unwrap();
    let all = format!("{{\"below\":{below}}}");
    assert!(secret.as_bytes() == all.as_bytes(), "one number");
    below
}

fn plants(config: &Config, key: &MasterKey, bytes: &[u8]) {
    let secret = Secret::new(bytes.to_vec()).unwrap();
    vault(config, key)
        .store(&NUMBERS.parse().unwrap(), &secret)
        .unwrap();
}

/// Whatever else is lost with the index, the next exchange has a number none
/// had: also where the last ones were deleted, and again and again.
#[test]
fn no_number_is_given_twice_when_the_index_is_lost() {
    for lost in [
        [INDEX].as_slice(),
        [INDEX, OPEN].as_slice(),
        [INDEX, OPEN, ASIDE].as_slice(),
        // As a store from before the entry.
        [INDEX, NUMBERS].as_slice(),
    ] {
        let (config, _scratch, key) = kept(&format!("numbers-{}", lost.join("-")));
        let store = ConversationStore::of(&config, &key).unwrap();
        let said = Said::of(&config, &key).unwrap();
        let mut given = BTreeSet::new();
        for round in 0..4 {
            for _ in 0..3 {
                said.keep(&new("The hall is free."), || true, || 0).unwrap();
                let number = keep(&store, "The hall is free.");
                assert!(given.last() < Some(&number), "{lost:?}, {round}: {number}");
                given.insert(number);
            }
            said.forget(|_| true).unwrap();
            loses(&config, lost);
            let next = store.next_number().unwrap();
            assert!(given.last() < Some(&next), "{lost:?}, {round}: {next}");
        }
        assert_eq!(given.len(), 12, "{lost:?}");
    }
}

/// A new conversation started where the index doesn't read goes on past them
/// too: one that's gone, and one that's damaged.
#[test]
fn a_new_conversation_goes_on_past_them() {
    for damaged in [false, true] {
        let (config, _scratch, key) = kept(&format!("numbers-new-{damaged}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let last = (0..5).map(|_| keep(&store, "It rains.")).max().unwrap();
        loses(&config, &[INDEX, OPEN, ASIDE]);
        if damaged {
            std::fs::write(config.scheduler.conversation.join(INDEX), b"broken").unwrap();
            // Still told while it's damaged.
            assert!(store.next_number().unwrap() > last);
        }
        store.start_new_with(|| {}, Before::Stays, &[]).unwrap();
        assert!(keep(&store, "It snows.") > last, "{damaged}");
    }
}

/// The entry is written ahead of the numbers, so once in many exchanges, and
/// always before one goes past it.
#[test]
fn it_is_written_ahead_and_seldom() {
    let (config, _scratch, key) = kept("numbers-ahead");
    let store = ConversationStore::of(&config, &key).unwrap();
    let path = config.scheduler.conversation.join(NUMBERS);
    let mut sealed = Vec::new();
    let mut writes = 0;
    for number in 0..AHEAD + 2 {
        assert_eq!(keep(&store, "It rains."), number);
        let now = std::fs::read(&path).unwrap();
        writes += u64::from(now != sealed);
        sealed = now;
        let below = noted(&config, &key);
        assert!(below > number, "{number}: {below}");
    }
    assert_eq!(writes, 2, "each write is sealed anew");
    // One number, and nothing of what was said.
    assert_eq!(noted(&config, &key), 1 + AHEAD + 1 + AHEAD);
}

/// While it can't be written or read, exchanges are kept all the same, and it
/// says so again once it can. With the index lost meanwhile nobody can tell
/// the next number: a new conversation is the way out.
#[test]
fn one_that_cant_be_noted_stops_no_exchange() {
    let (config, _scratch, key) = kept("numbers-unwritten");
    let store = ConversationStore::of(&config, &key).unwrap();
    assert_eq!(keep(&store, "It rains."), 0);
    loses(&config, &[NUMBERS]);
    std::fs::create_dir(config.scheduler.conversation.join(NUMBERS)).unwrap();
    assert_eq!(keep(&store, "It snows."), 1);
    loses(&config, &[INDEX]);
    assert!(store.next_number().is_err());
    assert!(store.loop_still_has(&[1], |_, _| true).is_err());
    store.start_new(|| {}).unwrap();
    let number = keep(&store, "It's dry.");
    std::fs::remove_dir(config.scheduler.conversation.join(NUMBERS)).unwrap();
    assert_eq!(keep(&store, "It's warm."), number + 1);
    assert_eq!(noted(&config, &key), number + 2 + AHEAD);
}

/// One that's damaged, or that a version from before it went past, is written
/// anew beside the next index.
#[test]
fn one_that_says_too_little_is_written_anew() {
    for says in [
        b"broken".as_slice(),
        br#"{"below":1}"#.as_slice(),
        br#"{"below":3}"#.as_slice(),
    ] {
        let (config, _scratch, key) = kept("numbers-little");
        let store = ConversationStore::of(&config, &key).unwrap();
        for _ in 0..3 {
            keep(&store, "It rains.");
        }
        plants(&config, &key, says);
        assert_eq!(keep(&store, "It snows."), 3);
        assert_eq!(noted(&config, &key), 4 + AHEAD);
        // Nor one that doesn't open: it's no sealed entry.
        let path = config.scheduler.conversation.join(NUMBERS);
        std::fs::write(path, says).unwrap();
        assert_eq!(keep(&store, "It's dry."), 4);
        assert_eq!(noted(&config, &key), 5 + AHEAD);
    }
}

/// What only the open conversation's entry names counts, where that's all
/// there is: what it was written beside, what was deleted and what's closed.
#[test]
fn what_is_noted_beside_the_conversation_counts() {
    for (open, next) in [
        (serde_json::json!({"next": 7, "kept": 0}), 7),
        (
            serde_json::json!({"next": 2, "kept": 0, "gone": [1, 8, 3]}),
            9,
        ),
        (serde_json::json!({"next": 2, "kept": 0, "shut": 11}), 11),
        // One that doesn't decode names none.
        (serde_json::json!({"next": 7}), 0),
    ] {
        let (config, _scratch, key) = kept("numbers-open");
        let store = ConversationStore::of(&config, &key).unwrap();
        let secret = Secret::new(serde_json::to_vec(&open).unwrap()).unwrap();
        vault(&config, &key)
            .store(&OPEN.parse().unwrap(), &secret)
            .unwrap();
        assert_eq!(store.next_number(), Ok(next), "{open}");
    }
}

/// So do the exchanges set aside, where nothing else is left that names one.
#[test]
fn what_is_set_aside_counts() {
    let (config, _scratch, key) = kept("numbers-aside");
    let store = ConversationStore::of(&config, &key).unwrap();
    let last = (0..3).map(|_| keep(&store, "It rains.")).max().unwrap();
    store.start_new(|| {}).unwrap();
    loses(&config, &[INDEX, OPEN, NUMBERS]);
    assert!(config.scheduler.conversation.join(ASIDE).exists());
    assert_eq!(store.next_number(), Ok(last + 1));
}

/// #866: when the owner went through their memory is told past every
/// exchange there was, also where the index is lost.
#[test]
fn the_owners_curation_is_past_what_a_lost_index_named() {
    let (config, _scratch, key) = kept("numbers-curated");
    let store = ConversationStore::of(&config, &key).unwrap();
    let last = (0..3).map(|_| keep(&store, "It rains.")).max().unwrap();
    loses(&config, &[INDEX, OPEN]);
    crate::memory_curated::mark_now(&config, &key);
    let before = crate::memory_curated::before(&config.scheduler.owners());
    assert!(before > Some(last), "{before:?}");
    // What's said after isn't from before it.
    assert!(before <= Some(keep(&store, "It snows.")));
}

/// The store with an index begun again at 0 that kept `exchanges`. The entry
/// says `below`.
fn begun_again(config: &Config, key: &MasterKey, exchanges: u64, below: u64) {
    let store = ConversationStore::of(config, key).unwrap();
    let mut talk = Conversation::default();
    for number in 0..exchanges {
        let exchange = ChatExchange {
            user: format!("It rains {number}."),
            assistant: String::from("Yes."),
        };
        talk.push(exchange, &Bounds::MOST);
        let kept = store.keep_if(|| true, &talk, None, None, None);
        assert_eq!(kept, Ok(true));
    }
    plants(config, key, format!("{{\"below\":{below}}}").as_bytes());
}

/// The numbers of the exchanges the memory loop reads.
fn read_by_the_loop(store: &ConversationStore<'_>) -> Vec<u64> {
    let read = store.for_loop().unwrap();
    read.into_iter().map(|(number, _)| number).collect()
}

/// Where the index was begun again lower, the next exchange goes on from what
/// the entry says, whether it's kept in the same conversation, after a restart or
/// in a new one. The conversation goes on as it was. What it holds isn't read by
/// the memory loop: when the owner last went through their memory can't be told
/// of it any more. What comes is.
#[test]
fn an_index_that_went_back_goes_on_past_them() {
    for way in ["kept", "restarted", "new"] {
        let (config, _scratch, key) = kept(&format!("numbers-back-{way}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        begun_again(&config, &key, 5, 128);
        assert_eq!(store.next_number(), Ok(5));
        if way == "restarted" {
            let talk = store.resume().unwrap();
            assert_eq!(talk.exchanges.len(), 5);
            assert!(store.next_number().unwrap() >= 133);
            assert!(store.resume().unwrap() == talk, "it's the same talk");
            assert_eq!(read_by_the_loop(&store), [0_u64; 0]);
        }
        if way == "new" {
            store.start_new(|| {}).unwrap();
        }
        goes_on_from(&config, &key, &store);
    }
}

/// The next exchanges are numbered from 133 on, past the five held, one after
/// the other, and are all the memory loop reads.
fn goes_on_from(config: &Config, key: &MasterKey, store: &ConversationStore<'_>) {
    let first = keep(store, "It snows.");
    assert!(first >= 133, "{first}");
    assert!(noted(config, key) > first);
    assert_eq!(keep(store, "It's dry."), first + 1);
    assert_eq!(read_by_the_loop(store), [first, first + 1]);
}

/// One that holds nothing goes on past them too, and nothing is noted of what
/// it holds.
#[test]
fn an_empty_conversation_that_went_back_notes_nothing_open() {
    let (config, _scratch, key) = kept("numbers-back-empty");
    let store = ConversationStore::of(&config, &key).unwrap();
    keep(&store, "It rains.");
    store.start_new(|| {}).unwrap();
    loses(&config, &[OPEN]);
    plants(&config, &key, br#"{"below":128}"#);
    assert!(store.resume().unwrap().exchanges.is_empty());
    assert!(store.next_number().unwrap() >= 128);
    assert!(!config.scheduler.conversation.join(OPEN).exists());
    assert!(keep(&store, "It snows.") >= 128);
}

/// It's as far ahead as it ever is after a write, and one further after a stop
/// between the entry and the index: both are believed, and the exchanges are
/// read as ever. One further than that says that the index went back.
#[test]
fn only_an_index_that_went_back_is_passed_over() {
    let (config, _scratch, key) = kept("numbers-edge");
    let store = ConversationStore::of(&config, &key).unwrap();
    begun_again(&config, &key, 5, 0);
    ConversationStore::reserve(&vault(&config, &key).into(), 6);
    assert_eq!(noted(&config, &key), 5 + 1 + AHEAD);
    assert_eq!(keep(&store, "It snows."), 5);
    for (ahead, back) in [(0, false), (1, false), (2, true)] {
        let (config, _scratch, key) = kept(&format!("numbers-edge-{ahead}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        let below = 5 + AHEAD + ahead;
        begun_again(&config, &key, 5, below);
        store.resume().unwrap();
        assert_eq!(read_by_the_loop(&store).is_empty(), back, "{ahead}");
        let number = keep(&store, "It snows.");
        assert_eq!(number >= below, back, "{ahead}: {number}");
        assert_eq!(number == 5, !back, "{ahead}: {number}");
    }
}

/// One that says more than anyone gets to is damaged: it leaves the next
/// exchange its number, and is written anew.
#[test]
fn one_that_says_too_much_is_written_anew() {
    for (below, believed) in [(MOST, true), (MOST + 1, false), (u64::MAX, false)] {
        let (config, _scratch, key) = kept(&format!("numbers-much-{below}"));
        let store = ConversationStore::of(&config, &key).unwrap();
        begun_again(&config, &key, 3, below);
        let number = keep(&store, "It snows.");
        assert_eq!(number >= MOST, believed, "{below}");
        assert_eq!(number == 3, !believed, "{below}");
        if !believed {
            assert_eq!(noted(&config, &key), 4 + AHEAD);
        }
    }
}

/// While it can't be written that the numbers went back, exchanges are kept
/// all the same, and the next one tries again.
#[test]
fn one_that_went_back_stops_no_exchange() {
    let (config, _scratch, key) = kept("numbers-back-unwritten");
    let store = ConversationStore::of(&config, &key).unwrap();
    begun_again(&config, &key, 5, 128);
    let open = config.scheduler.conversation.join(OPEN);
    let _ = std::fs::remove_file(&open);
    std::fs::create_dir(&open).unwrap();
    assert_eq!(store.resume().unwrap().exchanges.len(), 5);
    assert_eq!(store.next_number(), Ok(5));
    std::fs::remove_dir(&open).unwrap();
    goes_on_from(&config, &key, &store);
}

/// The store with an index begun again lower, and what a run that failed did
/// kept for the next one. `ahead`, it's for the exchange about to be kept.
fn carried_there(name: &str, ahead: bool) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    carried_beside(name, ahead, 2, 128)
}

/// The same with `exchanges` kept, and an entry that says `below`.
fn carried_beside(
    name: &str,
    ahead: bool,
    exchanges: u64,
    below: u64,
) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let (config, scratch, key) = kept(name);
    let store = ConversationStore::of(&config, &key).unwrap();
    begun_again(&config, &key, exchanges, below);
    let done = store.carry_if(|| true, &did(), false, ahead);
    assert_eq!(done, Ok(true));
    (config, scratch, key)
}

/// What a run that failed did: it began a command.
fn did() -> Vec<RunRecord> {
    vec![super::super::tests::jobs_of(
        1,
        &[("j1-1", JobState::Running)],
    )]
}

/// The next run continues it, and what became of its command is known.
fn goes_on_with_it(store: &ConversationStore<'_>, when: &str) {
    assert!(store.next_number().unwrap() >= 130, "{when}");
    assert!(store.carried().unwrap().records == did(), "{when}");
    assert!(
        store.job_states(true).unwrap().contains_key("j1-1"),
        "{when}"
    );
}

/// Stops the store at each step of `does`, one after the other: the next start
/// goes on with it, once.
fn goes_on_wherever_it_stops(ahead: bool, does: impl Fn(&ConversationStore<'_>)) {
    for stop in 0.. {
        let (config, _scratch, key) = carried_there(&format!("numbers-on-{ahead}-{stop}"), ahead);
        let store = ConversationStore::of(&config, &key).unwrap();
        hatchling_vault::fault::stop_at(stop);
        does(&store);
        let stopped = hatchling_vault::fault::fail_no_more();
        store.resume().unwrap();
        goes_on_with_it(&store, &format!("stopped at {stop}"));
        // Moved once: asked again, it's as it is.
        let next = store.next_number();
        store.resume().unwrap();
        assert_eq!(store.next_number(), next);
        goes_on_with_it(&store, &format!("again after {stop}"));
        if !stopped {
            break;
        }
    }
}

/// What the next run continues goes on with them: what a run that failed sent
/// already isn't sent again. So at a start, wherever a stop comes.
#[test]
fn what_the_next_run_continues_goes_on_at_a_start() {
    goes_on_wherever_it_stops(false, |store| drop(store.resume()));
}

/// So with an exchange kept right after it was carried.
#[test]
fn what_the_next_run_continues_goes_on_with_an_exchange() {
    goes_on_wherever_it_stops(true, |store| {
        let mut talk = Conversation::default();
        let exchange = ChatExchange {
            user: String::from("It snows."),
            assistant: String::from("Yes."),
        };
        talk.push(exchange, &Bounds::MOST);
        drop(store.keep_if(|| true, &talk, None, None, None));
    });
}

/// What's from before an exchange that's kept is over, as ever: also where the
/// numbers couldn't go on yet as it was kept.
#[test]
fn what_an_exchange_answered_doesnt_go_on() {
    let (config, _scratch, key) = carried_there("numbers-on-over", false);
    let store = ConversationStore::of(&config, &key).unwrap();
    keep(&store, "It snows.");
    assert!(store.carried().unwrap().records.is_empty(), "it answered");
    let (config, _scratch, key) = carried_there("numbers-on-over-later", false);
    let store = ConversationStore::of(&config, &key).unwrap();
    hatchling_vault::fault::fail_nth(hatchling_vault::fault::Step::TempWrite, 1);
    assert_eq!(keep(&store, "It snows."), 2);
    assert!(hatchling_vault::fault::fail_no_more());
    store.resume().unwrap();
    assert!(store.next_number().unwrap() >= 128);
    assert!(store.carried().unwrap().records.is_empty(), "it answered");
}

/// So where the numbers go on by fewer slots than they were about to as it was
/// kept, and where they can't yet: it isn't given to a run in between. Whether
/// the conversation carries none stays as it was.
#[test]
fn what_an_exchange_answered_is_over_however_far_the_numbers_go() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more, fail_nth};

    // Past the first of the 24 held by one more than five times the slots.
    let (config, _scratch, key) = carried_beside("numbers-on-fewer", false, 24, 126);
    let store = ConversationStore::of(&config, &key).unwrap();
    fail_nth(Step::TempWrite, 1);
    let first = store.resume().unwrap();
    assert!(fail_no_more());
    assert_eq!((store.next_number(), first.exchanges.len()), (Ok(24), 24));
    let mut talk = first;
    let exchange = ChatExchange {
        user: String::from("It snows."),
        assistant: String::from("Yes."),
    };
    talk.push(exchange, &Bounds::MOST);
    // What carries on is written whole; what's open then can't be.
    fail_from(Step::TempWrite, 1, 1);
    assert_eq!(store.keep_if(|| true, &talk, None, None, None), Ok(true));
    assert!(fail_no_more());
    assert_eq!(store.next_number(), Ok(25));
    // The next start: it can't go on yet, and then it can.
    fail_nth(Step::TempWrite, 1);
    store.resume().unwrap();
    assert!(fail_no_more());
    assert_eq!(store.next_number(), Ok(25));
    assert!(store.carried().unwrap().records.is_empty(), "it answered");
    store.resume().unwrap();
    assert_eq!(store.next_number(), Ok(150));
    assert!(store.carried().unwrap().records.is_empty(), "it answered");
}

/// Of one that's over, that a secret was held in the conversation still
/// stands.
#[test]
fn that_the_conversation_carries_none_goes_on_past_an_answer() {
    let (config, _scratch, key) = kept("numbers-on-withheld");
    let store = ConversationStore::of(&config, &key).unwrap();
    begun_again(&config, &key, 2, 128);
    assert_eq!(store.carry_if(|| true, &[], true, false), Ok(true));
    let vault = vault(&config, &key).into();
    let index = Index {
        next: 1,
        ..ConversationStore::index_or_new(&vault).unwrap()
    };
    // As far from it as one moved, then answered, is.
    let moved = Carried {
        next: 25,
        ..ConversationStore::carried_in(&vault).unwrap()
    };
    ConversationStore::write_side(&vault, CARRIED, &moved.fitted().unwrap()).unwrap();
    ConversationStore::carry_on(&vault, &index, 126).unwrap();
    let after = ConversationStore::carried_in(&vault).unwrap();
    assert!(after.withheld && after.next == 0, "none is carried on");
}

/// What was carried and answered since is over once the numbers go on: its
/// records go with it, or a later run would be given them again.
#[test]
fn what_was_answered_since_leaves_no_record_behind() {
    let (config, _scratch, key) = kept("numbers-on-answered");
    begun_again(&config, &key, 2, 128);
    let vault = vault(&config, &key).into();
    let index = Index {
        next: 1,
        ..ConversationStore::index_or_new(&vault).unwrap()
    };
    let answered = Carried {
        next: 25,
        records: did(),
        withheld: false,
    };
    assert!(!answered.records.is_empty());
    ConversationStore::write_side(&vault, CARRIED, &answered.fitted().unwrap()).unwrap();
    ConversationStore::carry_on(&vault, &index, 126).unwrap();
    let after = ConversationStore::carried_in(&vault).unwrap();
    assert!(after == Carried::default(), "nothing is left of it");
    // Nor in the store, where what's read passes over it.
    let stored = ConversationStore::read_json::<Carried>(&vault, CARRIED).unwrap();
    assert!(stored.is_some_and(|stored| stored == Ok(Carried::default())));
}

/// "Delete what I wrote in this one" still reaches what was written before the
/// numbers went on, and nothing of an earlier conversation.
#[test]
fn it_stays_the_conversation_the_messages_were_sent_in() {
    let (config, _scratch, key) = kept("numbers-back-said");
    let store = ConversationStore::of(&config, &key).unwrap();
    let said = Said::of(&config, &key).unwrap();
    let says = |text: &str| said.keep(&new(text), || true, || 0).unwrap();
    says("In an earlier one.");
    keep(&store, "In an earlier one.");
    store.start_new(|| {}).unwrap();
    says("Before.");
    keep(&store, "Before.");
    plants(&config, &key, br#"{"below":128}"#);
    store.resume().unwrap();
    assert!(store.next_number().unwrap() >= 128);
    says("After.");
    keep(&store, "After.");
    let gone = store.start_new_with(|| {}, Before::Goes, &[]).unwrap();
    assert_eq!((gone.messages, gone.maybe), (2, false));
    let left = said.read().unwrap().messages;
    let left: Vec<_> = left.iter().map(|message| &*message.text).collect();
    assert_eq!(left, ["In an earlier one."]);
}

/// Every file under `dir`, by its path there, and its bytes.
fn files(dir: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(at) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        for path in entries.map(|entry| entry.unwrap().path()) {
            if path.is_dir() {
                dirs.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap();
                all.insert(name.to_owned(), std::fs::read(&path).unwrap());
            }
        }
    }
    all
}

/// Of the files of `config`'s conversations and schedules, those that aren't
/// as they were `before`.
fn changed(config: &Config, before: &[BTreeMap<String, Vec<u8>>; 3]) -> BTreeSet<String> {
    let now = all_files(config);
    let differs = |(before, now): (&BTreeMap<_, _>, &BTreeMap<_, _>)| {
        let names: BTreeSet<String> = before.keys().chain(now.keys()).cloned().collect();
        let is = |name: &String| before.get(name) != now.get(name);
        names.into_iter().filter(is).collect::<Vec<_>>()
    };
    before.iter().zip(&now).flat_map(differs).collect()
}

/// What the conversations, the schedules and the owner's choices are kept in.
fn all_files(config: &Config) -> [BTreeMap<String, Vec<u8>>; 3] {
    [
        files(&config.scheduler.conversation),
        files(&config.scheduler.root),
        files(&config.scheduler.owner_dir()),
    ]
}

/// Each chat counts its own exchanges (WO-078): one whose index is lost, or
/// went back, goes on past its own numbers, however far another's got. Where a
/// side chat's go on, nothing of the main chat's changes, nor when the owner
/// last went through their memory, how far the memory loop read, or what a
/// separate chat remembers (WO-082).
#[test]
fn each_chat_goes_on_from_its_own() {
    use crate::memory_apply::{LoopState, keep_state};
    let (config, scratch, key) = kept("numbers-chats");
    let main = ConversationStore::of(&config, &key).unwrap();
    let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
    let chats = super::super::side::SideChats::at_start(&config, &key, &hub);
    let id = chats.open("a").unwrap().id;
    let side = ConversationStore::of(&config, &key).unwrap();
    let side = side.in_chat(Some(id.clone()));
    // What the chat remembers for itself.
    let me = hatchling_memory::MemoryPrincipal {
        peer_uid: 4242,
        session_id: "session-1".parse().unwrap(),
    };
    let notes = scratch.0.join("notes");
    let own = crate::memory_sealed::Place::of_chat(&notes, &config.scheduler.conversation, &id);
    let (user, item) = (hatchling_memory::MemoryScope::User, "kept-1".parse());
    let always = hatchling_memory::RetentionPolicy::Keep;
    let own = crate::memory_sealed::open(own, &key).unwrap();
    own.write(&me, &user, &item.unwrap(), "Its own.", &[], always, 10)
        .unwrap();
    for number in 0..3 {
        assert_eq!(keep(&main, "In the main one."), number);
    }
    assert_eq!(keep(&side, "In the side one."), 0);
    crate::memory_curated::mark(&config.scheduler, 2).unwrap();
    let read = LoopState {
        read_to: Some(1),
        ..LoopState::default()
    };
    keep_state(&config.scheduler, &key, &read).unwrap();

    // The main chat's count got far, and its side one's index is lost.
    plants(&config, &key, br#"{"below":900}"#);
    let before = all_files(&config);
    loses(&config, &[&format!("{id}-index")]);
    let number = keep(&side, "Goes on.");
    assert!((1..900).contains(&number), "{number}");
    // The side one's went back.
    let names = |raw: &str| format!("{id}-{raw}");
    let far = Secret::new(br#"{"below":5000}"#.to_vec()).unwrap();
    vault(&config, &key)
        .store(&names(NUMBERS).parse().unwrap(), &far)
        .unwrap();
    side.resume().unwrap();
    assert!(side.next_number().unwrap() >= 5000);
    side.start_new(|| {}).unwrap();
    assert!(keep(&side, "Goes on.") >= 5000);
    let changed = changed(&config, &before);
    assert!(changed.contains(&names(NUMBERS)) && changed.contains(&names(INDEX)));
    let others: Vec<_> = changed
        .iter()
        .filter(|name| !name.starts_with(&names("")))
        .collect();
    assert!(others.is_empty(), "{others:?}");
    // And the main one goes by its own alone.
    assert!((900..5000).contains(&keep(&main, "Goes on.")));
}
