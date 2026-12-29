//! What a separate chat may read of others (#1494), with every store real: a
//! run has the configuration a launch gives it, recalls and searches as its
//! session does, and forgets and keeps as it does.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use hatchling_channel::{LocalHub, OutputGate};
use hatchling_core::ui::ReviewKind;
use hatchling_core::{MemoryOp, MemoryResult, SaidHit, ScheduleGrant};
use hatchling_scheduler::{Past, RunRequest, Timestamp};

use super::*;
use crate::api_auth::tests::Scratch;
use crate::conversation_store::said::New;
use crate::conversation_store::side::SideChats;
use crate::memory_keep::{Keeping, ProposedIn};
use crate::memory_proposal::Asked;

const SEPARATE: ChatMemory = ChatMemory::Separate;
const SHARED: ChatMemory = ChatMemory::Shared;

/// What each of the owner's chats says of itself, and each memory.
const WORD: &str = "tandem";

/// An owner with a main chat and side chats, whose stores are all under the
/// keys their broker has.
struct Owner {
    config: Config,
    hub: LocalHub,
    _scratch: Scratch,
}

fn keys() -> &'static dyn OpensStores {
    crate::held_keys::published().unwrap()
}

fn owner(name: &str) -> Owner {
    let (mut config, scratch, _) = crate::conversation_store::tests::kept(&format!("picks-{name}"));
    config.memory.root = scratch.0.join("memory");
    config.scheduler.model_endpoint = Some(String::from(crate::said::tests::HOSTED));
    Owner {
        config,
        hub: LocalHub::new(OutputGate::disabled()),
        _scratch: scratch,
    }
}

/// A run asked for in the chat `side`, the main one when none: that chat's own
/// when `chat`, and with `ask` as what it answers.
fn request(side: Option<&str>, chat: bool, ask: &str) -> RunRequest {
    let memory = |action: &str| ScheduleGrant::Memory {
        scope: String::from("user"),
        action: action.to_owned(),
    };
    RunRequest {
        schedule_id: String::from("sch-1"),
        task: ask.to_owned(),
        grants: vec![memory("recall"), memory("propose")],
        due: Timestamp::UNIX_EPOCH,
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat,
        side: side.map(str::to_owned),
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: Past::Shared,
    }
}

impl Owner {
    fn sides(&self) -> SideChats<'_> {
        SideChats::at_start(&self.config, keys(), &self.hub)
    }

    /// Opens a chat called `title` that shares what `memory` says.
    fn opens(&self, title: &str, memory: ChatMemory) -> String {
        let id = self.sides().open_listed(title, memory).unwrap().0.id;
        crate::approval_board::board(&self.config).chat_opened(&id);
        id
    }

    fn uses(&self, id: &str, uses: &[&str]) {
        let uses: Vec<String> = uses.iter().map(|word| (*word).to_owned()).collect();
        self.sides().set_memory(id, SEPARATE, &uses).unwrap();
    }

    /// The configuration of a run for `request`, as a launch gives it now.
    fn launched(&self, request: &RunRequest) -> Config {
        let given = crate::chat_reach::Given::now(&self.config, keys(), request);
        let model = crate::model_choice::server(&self.config.scheduler);
        let request = given.reach().cut(request.clone());
        let mut config = crate::run_launcher::scoped_config_with(
            &self.config,
            &request,
            (&model, given.reach()),
            "run-0123456789abcdef01234567",
            "/run/hatchling/sock/run.sock".parse().unwrap(),
        );
        config.scheduler.used_others |= given.used_others();
        config
    }

    /// The run of the chat `side`, the main one when none, that answers `ask`.
    fn runs(&self, side: Option<&str>, ask: &str) -> Run {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let cell = format!("run-picks-{}", RUNS.fetch_add(1, Ordering::Relaxed));
        crate::conversation_taint::began(&cell, false, false);
        crate::conversation_taint::given(&cell, ask);
        let hub = side
            .and_then(|side| self.sides().get(side))
            .map_or_else(|| self.hub.clone(), |side| side.hub);
        crate::follow_ups::began(&cell, &hub, hub.conversation());
        Run {
            config: self.launched(&request(side, true, ask)),
            cell,
        }
    }

    /// Has the owner have written `text` in the chat `side`, the main one when
    /// none, and its runs remember `memory`: nothing when it's empty.
    fn has(&self, side: Option<&str>, text: &str, memory: &str) {
        let run = self.runs(side, "Hello.");
        run.writes(text, false);
        if !memory.is_empty() {
            run.keeps(memory);
        }
    }

    /// Every file of the store the shared memory is in, and of the entries of
    /// the side chat `id`, with its bytes, and what the owner wrote there.
    fn all_of(&self, id: Option<&str>) -> (BTreeMap<PathBuf, Vec<u8>>, Vec<Message>) {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.config.memory.root.clone()];
        folders.push(self.config.scheduler.conversation.clone());
        while let Some(folder) = folders.pop() {
            for file in std::fs::read_dir(&folder).into_iter().flatten() {
                let path = file.unwrap().path();
                let name = path.to_string_lossy().into_owned();
                let is_its = id.map_or_else(
                    || path.starts_with(&self.config.memory.root),
                    |id| name.contains(id),
                );
                if path.is_dir() {
                    folders.push(path);
                } else if is_its {
                    let bytes = std::fs::read(&path).unwrap();
                    files.insert(path, bytes);
                }
            }
        }
        let read = Said::of(&self.config, keys()).unwrap().read().unwrap();
        let mut messages = read.messages;
        messages.retain(|message| message.chat == id.unwrap_or(MAIN));
        (files, messages)
    }
}

/// A run at work, as its session has it.
struct Run {
    config: Config,
    cell: String,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = crate::conversation_taint::ended(&self.cell);
        let _ = crate::follow_ups::ended(&self.cell);
    }
}

/// What a recall or a search gave.
struct Got {
    result: MemoryResult,
    /// What the run may ask to forget.
    may_forget: BTreeSet<String>,
    /// The chats something was found in, as the run's summary has them.
    looked_in: BTreeSet<String>,
}

fn recall_op(query: Option<&str>, id: Option<&str>) -> MemoryOp {
    MemoryOp::RecallBudgeted {
        tag: String::from(crate::memory_keep::RECALL_TAG),
        index_bytes: 3072,
        full_bytes: 0,
        query: query.map(str::to_owned),
        id: id.map(str::to_owned),
    }
}

impl Run {
    fn gets(&self, op: &MemoryOp) -> Got {
        let config = &self.config;
        let mut reads = Reads::now(config, keys());
        let mut may_forget = BTreeSet::new();
        let recalled = crate::memory_ops::recall_budgeted_noting(
            &config.memory,
            &crate::memory_keep::principal(config).unwrap(),
            op,
            (
                None,
                &crate::memory_keep::waiting_corrections(config, keys(), &reads),
            ),
            &mut reads,
            &mut may_forget,
        );
        let asks = crate::said_search::Asks {
            cell: &self.cell,
            own: true,
        };
        let recalled = recalled.unwrap();
        let result = crate::said_search::with_said(config, keys(), asks, op, &mut reads, recalled);
        Got {
            result,
            may_forget,
            looked_in: reads.found().clone(),
        }
    }

    fn searches(&self, query: &str) -> Got {
        self.gets(&recall_op(Some(query), None))
    }

    fn writes(&self, text: &str, marked: bool) {
        let new = New {
            spoken: false,
            chat: crate::said::chat_of(&self.config),
            apart: self.config.memory.own.is_some(),
            at: Timestamp::now().as_second(),
            to: Some("api.example:443"),
            marked,
            cut: None,
            text,
        };
        let store = Said::of(&self.config, keys()).unwrap();
        store.keep(&new, || true, || 0).unwrap();
    }

    /// Keeps `text` in the memory its chat has: its id.
    fn keeps(&self, text: &str) -> String {
        let at = crate::memory_forget::now_secs();
        let proposal = crate::memory_proposal::check(&Asked::about_owner(text), at).unwrap();
        let record = hatchling_memory::KeptRecord::owner_words(at);
        let now = i64::try_from(at).unwrap();
        let kept = crate::memory_keep::keep_as(&self.config, &proposal, record, now, None);
        let Ok(Keeping::Kept { id }) = kept else {
            unreachable!("it isn't kept");
        };
        id.to_string()
    }

    fn from(&self) -> ProposedIn {
        ProposedIn {
            run: Some(self.cell.clone()),
            chat: self.config.scheduler.side_chat.clone(),
        }
    }

    /// Asks to forget `id`, one of those it `may`.
    fn forgets(&self, id: &str, may: &BTreeSet<String>) -> MemoryResult {
        let cell = (self.cell.as_str(), true);
        crate::memory_forget::forget_asked(&self.config, Some(keys()), cell, id, &self.from(), may)
    }

    /// Asks to keep `text`, as the correction of `old` when there's one.
    fn proposes(&self, text: &str, old: Option<&str>) -> MemoryResult {
        let asked = Asked {
            supersedes: old,
            ..Asked::about_owner(text)
        };
        let config = &self.config;
        crate::memory_keep::propose_asked(
            config,
            Some(keys()),
            "task-1",
            (&self.cell, &crate::held_check::HeldHit::default()),
            true,
            &asked,
            self.from(),
        )
    }
}

impl Got {
    /// The memories it gave, as the chat each is of, the run's own as "", in
    /// order: by the last word of each.
    fn memories(&self) -> Vec<(String, String)> {
        let MemoryResult::Recalled {
            index_json, from, ..
        } = &self.result
        else {
            unreachable!("it wasn't given any");
        };
        let of = |json: &String| {
            let entry: hatchling_memory::RecallEntry = serde_json::from_str(json).unwrap();
            let its = from.iter().find(|found| found.id == entry.id.as_str());
            let its = its.map(|found| found.chat.clone()).unwrap_or_default();
            (its, last_word(&entry.title))
        };
        index_json.iter().map(of).collect()
    }

    fn found(&self) -> &hatchling_core::SaidFound {
        let MemoryResult::Recalled {
            said: Some(found), ..
        } = &self.result
        else {
            unreachable!("nothing was searched");
        };
        found
    }

    /// The messages it gave, as [`Self::memories`] are.
    fn messages(&self) -> BTreeSet<(String, String)> {
        let of = |hit: &SaidHit| {
            assert_eq!(hit.from.is_some(), hit.elsewhere);
            (hit.from.clone().unwrap_or_default(), last_word(&hit.text))
        };
        let found = self.found();
        found.own.iter().chain(&found.pasted).map(of).collect()
    }

    /// The ids of the messages it gave from the chat called `name`.
    fn ids_from(&self, name: &str) -> Vec<String> {
        let of = |hit: &&SaidHit| hit.from.as_deref() == Some(name);
        let found = self.found().own.iter().filter(of);
        found.map(|hit| hit.id.clone()).collect()
    }

    /// The id of the memory it gave whose last word is `word`.
    fn id_of(&self, word: &str) -> String {
        let MemoryResult::Recalled { index_json, .. } = &self.result else {
            unreachable!("it wasn't given any");
        };
        let entries = index_json.iter().map(|json| {
            let entry: hatchling_memory::RecallEntry = serde_json::from_str(json).unwrap();
            entry
        });
        let mut entries = entries.filter(|entry| last_word(&entry.title) == word);
        entries.next().unwrap().id.to_string()
    }

    fn same_as(&self, other: &Self) -> bool {
        self.result == other.result && self.looked_in == other.looked_in
    }
}

fn last_word(text: &str) -> String {
    let words = text.trim_end_matches('.').rsplit(' ');
    words.map(str::to_owned).next().unwrap_or_default()
}

fn pairs<T: FromIterator<(String, String)>>(of: &[(&str, &str)]) -> T {
    let of = of.iter();
    of.map(|(chat, word)| ((*chat).to_owned(), (*word).to_owned()))
        .collect()
}

/// An owner with every kind of chat: the main one, a sharing one, two separate
/// ones and the one that asks, each with a message and, but the sharing one, a
/// memory. Their ids: sharing, separate, another separate, and the one that
/// asks.
fn every_kind(name: &str) -> (Owner, [String; 4]) {
    let owner = owner(name);
    let ids = [
        ("Trip", SHARED),
        ("Taxes", SEPARATE),
        ("Diary", SEPARATE),
        ("Shop", SEPARATE),
    ]
    .map(|(title, memory)| owner.opens(title, memory));
    let [trip, taxes, diary, shop] = &ids;
    let has = |side: Option<&String>, word: &str, remembers: bool| {
        let memory = if remembers {
            format!("The {WORD} is remembered in {word}.")
        } else {
            String::new()
        };
        let text = format!("My {WORD} was written of in {word}.");
        owner.has(side.map(String::as_str), &text, &memory);
    };
    has(None, "main", true);
    has(Some(trip), "trip", false);
    has(Some(taxes), "taxes", true);
    has(Some(diary), "diary", true);
    has(Some(shop), "shop", true);
    (owner, ids)
}

const TRIP: &str = "the chat “Trip”";
const TAXES: &str = "the chat “Taxes”";

/// Picks, and what they give: the chat and the last word of each memory, and of
/// each message.
type Cases<'a> = (
    &'a [&'a str],
    &'a [(&'a str, &'a str)],
    &'a [(&'a str, &'a str)],
);

/// Each pick gives what the owner was told it does, and nothing else: what the
/// sharing chats remember with what was written in them all; of one sharing
/// chat, the main one too, only what was written there; of a separate one,
/// both. With each comes the chat it's of, to the agent by its name and in
/// what the run did by its id alone.
#[test]
fn each_pick_gives_what_the_owner_is_told_it_does() {
    let (owner, [trip, taxes, _, shop]) = every_kind("table");
    let own = ("", "shop");
    let all = |picks: &[&str]| {
        owner.uses(&shop, picks);
        let got = owner.runs(Some(&shop), "Hello.").searches(WORD);
        let mut memories = got.memories();
        memories.sort_unstable();
        (memories, got.messages(), got.looked_in)
    };
    let cases: [Cases<'_>; 6] = [
        (&[], &[own], &[own]),
        (
            &[USES_SHARED],
            &[own, (SHARED_CALLED, "main")],
            &[own, (MAIN_CALLED, "main"), (TRIP, "trip")],
        ),
        (&[LOCAL_CHAT], &[own], &[own, (MAIN_CALLED, "main")]),
        (&[&trip], &[own], &[own, (TRIP, "trip")]),
        (
            &[&taxes],
            &[own, (TAXES, "taxes")],
            &[own, (TAXES, "taxes")],
        ),
        (
            &[&taxes, &trip],
            &[own, (TAXES, "taxes")],
            &[own, (TAXES, "taxes"), (TRIP, "trip")],
        ),
    ];
    for (at, (picks, memories, messages)) in cases.into_iter().enumerate() {
        let (got, written, looked_in) = all(picks);
        assert!(got == pairs::<Vec<_>>(memories), "the memories of {at}");
        assert!(
            written == pairs::<BTreeSet<_>>(messages),
            "what's written, {at}"
        );
        let picked: BTreeSet<String> = picks.iter().map(|word| (*word).to_owned()).collect();
        assert!(looked_in == picked, "where it looked, {at}");
    }
}

/// What a sharing chat wrote while it was separate isn't found from it by a
/// pick, as no other chat finds it. Made separate again, what it wrote while it
/// shared isn't found by the pick of the sharing ones either.
#[test]
fn a_sharing_chats_pick_gives_what_was_written_while_it_shared() {
    let owner = owner("while");
    let [trip, shop] =
        [("Trip", SEPARATE), ("Shop", SEPARATE)].map(|(title, memory)| owner.opens(title, memory));
    owner.has(Some(&trip), "My tandem was private.", "");
    owner.sides().set_memory(&trip, SHARED, &[]).unwrap();
    owner.has(Some(&trip), "My tandem was sold.", "");
    for picks in [trip.as_str(), USES_SHARED] {
        owner.uses(&shop, &[picks]);
        let got = owner.runs(Some(&shop), "Hello.").searches(WORD);
        assert_eq!(got.messages(), pairs(&[(TRIP, "sold")]));
    }
    owner.sides().set_memory(&trip, SEPARATE, &[]).unwrap();
    let got = owner.runs(Some(&shop), "Hello.").searches(WORD);
    assert!(got.messages().is_empty());
}

/// What a run is given as it starts, with nothing searched, is told of in what
/// it did too: the chats a memory came from, and no other pick.
#[test]
fn what_a_run_starts_with_says_where_it_is_from() {
    let (owner, [trip, taxes, _, shop]) = every_kind("start");
    let cases: [(&[&str], &[&str]); 3] = [
        (&[&taxes, &trip], &[&taxes]),
        (&[USES_SHARED, LOCAL_CHAT], &[USES_SHARED]),
        (&[&trip], &[]),
    ];
    for (at, (picks, from)) in cases.into_iter().enumerate() {
        owner.uses(&shop, picks);
        let got = owner
            .runs(Some(&shop), "Hello.")
            .gets(&recall_op(None, None));
        let from: BTreeSet<String> = from.iter().map(|word| (*word).to_owned()).collect();
        assert!(got.looked_in == from, "where it's from, {at}");
    }
}

/// What a run wrote into a picked chat's memory by itself, which the broker
/// never kept, isn't told of as remembered there.
#[test]
fn what_was_never_kept_in_a_picked_chat_isnt_told_of() {
    let (owner, [_, taxes, _, shop]) = every_kind("unkept");
    owner.uses(&shop, &[&taxes]);
    let there = owner.runs(Some(&taxes), "Hello.");
    let id = there.searches(WORD).id_of("taxes");
    let holds = || {
        let run = owner.runs(Some(&shop), "Hello.");
        Reads::now(&run.config, keys()).holds(&run.config, &id)
    };
    assert_eq!(holds().as_deref(), Some(TAXES));
    let (principal, store) = crate::memory_keep::open(&there.config).unwrap();
    let now = crate::memory_forget::now_secs();
    let its = store.recall(&principal, &MemoryScope::User, &id.parse().unwrap(), now);
    let unkept = MemoryItem {
        record: None,
        ..its.unwrap().unwrap()
    };
    let removed = store.remove(&principal, &MemoryScope::User, &unkept.id);
    assert!(removed.unwrap() && store.restore(&principal, &unkept).unwrap());
    assert_eq!(holds(), None);
}

/// What a pick gives is as the list says, and when in doubt nothing: a word
/// that isn't known, a chat that isn't there or is going, itself, one that uses
/// others, however that's written, and any pick of one that isn't separate.
#[test]
fn a_pick_that_isnt_plainly_right_reads_nothing() {
    let line = |id: &str, memory, uses: &[&str]| Listed {
        id: id.to_owned(),
        title: String::from("x"),
        opened_at: 0,
        going: false,
        memory,
        cancel: Vec::new(),
        uses: uses.iter().map(|word| (*word).to_owned()).collect(),
        used_others: false,
    };
    let gives = |uses: &[&str], chats: &[Listed]| {
        let mut all = vec![line("a", SEPARATE, uses)];
        all.extend(chats.iter().cloned());
        picks_in(&all, "a").0.into_iter().collect::<Vec<Pick>>()
    };
    let b = |memory| line("b", memory, &[]);
    let of = |chat: &str| chat.to_owned();
    assert_eq!(gives(&["b"], &[b(SHARED)]), [Pick::Messages(of("b"))]);
    assert_eq!(gives(&["b"], &[b(SEPARATE)]), [Pick::All(of("b"))]);
    assert_eq!(gives(&[LOCAL_CHAT], &[]), [Pick::Messages(of(MAIN))]);
    assert_eq!(gives(&[USES_SHARED], &[]), [Pick::Shared]);
    let going = Listed {
        going: true,
        ..b(SEPARATE)
    };
    let none: [(&[&str], Vec<Listed>); 8] = [
        (&[], vec![b(SEPARATE)]),
        (&["b"], vec![]),
        (&["b"], vec![going]),
        (&["a"], vec![]),
        (&["everything", "", "*", "Shared"], vec![b(SEPARATE)]),
        (
            &["b"],
            vec![line("b", SEPARATE, &["c"]), line("c", SEPARATE, &[])],
        ),
        (&["b"], vec![line("b", SEPARATE, &["everything"])]),
        (&["b"], vec![line("b", SHARED, &[USES_SHARED])]),
    ];
    for (at, (uses, chats)) in none.into_iter().enumerate() {
        assert_eq!(gives(uses, &chats), [], "{at}");
    }
    // Nor does the chat they'd be of, when it isn't separate, or is going.
    let is_there = |chat: Listed| picks_in(&[chat], "a").is_empty();
    assert!(!is_there(line("a", SEPARATE, &[USES_SHARED])));
    assert!(is_there(line("a", SHARED, &[USES_SHARED])));
    let going = Listed {
        going: true,
        ..line("a", SEPARATE, &[USES_SHARED])
    };
    assert!(is_there(going) && picks_in(&[], "a").is_empty());
}

/// Of three chats of which each uses the next, as only a list written by hand
/// says, the first reads nothing of the second, and so nothing of the third.
#[test]
fn a_chain_in_the_list_reads_nothing_through() {
    let (owner, [trip, taxes, _, shop]) = every_kind("chain");
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Hello.");
    let words = |got: &Got| -> BTreeSet<String> {
        let all = got.memories().into_iter().chain(got.messages());
        all.map(|(_, word)| word).collect()
    };
    let both = ["shop", "taxes"].map(str::to_owned).into();
    assert_eq!(words(&run.searches(WORD)), both);
    // Written as no setting writes it.
    let store = ConversationStore::of(&owner.config, keys()).unwrap();
    store.writes_uses(&taxes, &[trip.as_str()]).unwrap();
    for run in [run, owner.runs(Some(&shop), "Hello.")] {
        assert_eq!(
            words(&run.searches(WORD)),
            ["shop"].map(str::to_owned).into()
        );
    }
    let own = owner.runs(Some(&taxes), "Hello.").searches(WORD);
    assert_eq!(words(&own), ["taxes", "trip"].map(str::to_owned).into());
}

/// The list as it is now says what each look may read: a pick taken away is
/// gone at a run's next look, whether or not it was stopped, one added isn't
/// there till the next run, and with a list that can't be read there's nothing.
#[test]
fn each_look_goes_by_what_the_list_says_then() {
    let (owner, [_, taxes, diary, shop]) = every_kind("anew");
    let places = |run: &Run| {
        let got = run.searches(WORD);
        assert!(
            got.memories()
                .contains(&(String::new(), String::from("shop")))
        );
        got.looked_in.len()
    };
    let without = owner.runs(Some(&shop), "Hello.");
    owner.uses(&shop, &[&taxes]);
    let with = owner.runs(Some(&shop), "Hello.");
    assert_eq!((places(&without), places(&with)), (0, 1));
    owner.uses(&shop, &[&taxes, &diary]);
    assert_eq!((places(&without), places(&with)), (0, 1));
    owner.uses(&shop, &[]);
    assert_eq!(places(&with), 0);
    owner.uses(&shop, &[&taxes]);
    assert_eq!(places(&with), 1);
    let list = owner.config.scheduler.conversation.join("chats");
    std::fs::write(list, b"unread").unwrap();
    assert_eq!(places(&with), 0);
    assert_eq!(places(&owner.runs(Some(&shop), "Hello.")), 0);
}

/// What a search is told is the same whatever is in a chat the owner didn't
/// pick, or whether there's any there: no count of what was left out, held
/// back or wasn't read says a word of it.
#[test]
fn a_count_tells_nothing_of_a_chat_that_isnt_picked() {
    let (owner, [_, taxes, diary, shop]) = every_kind("counts");
    owner.uses(&shop, &[&taxes]);
    let looks = || {
        let run = owner.runs(Some(&shop), "Hello.");
        let small = MemoryOp::RecallBudgeted {
            tag: String::from(crate::memory_keep::RECALL_TAG),
            index_bytes: 300,
            full_bytes: 100,
            query: None,
            id: None,
        };
        [
            run.searches(WORD),
            run.gets(&recall_op(None, None)),
            run.gets(&small),
        ]
    };
    let before = looks();
    assert_eq!(before.first().unwrap().memories().len(), 2);
    let other = owner.runs(Some(&diary), "Hello.");
    for number in 0..12 {
        other.writes(
            &format!("My {WORD} number {number} is in the diary."),
            false,
        );
        other.keeps(&format!("The {WORD} number {number} is of the diary."));
    }
    // One that went to another model server is counted, but not here.
    let elsewhere = New {
        spoken: false,
        chat: &diary,
        apart: true,
        at: 5,
        to: Some("other.example:443"),
        marked: false,
        cut: None,
        text: "My tandem went elsewhere.",
    };
    let store = Said::of(&owner.config, keys()).unwrap();
    store.keep(&elsewhere, || true, || 0).unwrap();
    for (now, before) in looks().iter().zip(&before) {
        assert!(now.same_as(before), "it isn't the same");
    }
    owner.uses(&shop, &[&taxes, &diary]);
    let with = owner.runs(Some(&shop), "Hello.").searches(WORD);
    assert!(with.found().held_back == 1, "picked, it's counted");
}

/// All that's found is under the one bound there was, however many chats it's
/// from: as many messages as a search gives, and an index no longer.
#[test]
fn what_is_found_in_all_of_them_is_under_one_bound() {
    let (owner, [_, taxes, diary, shop]) = every_kind("bound");
    owner.uses(&shop, &[USES_SHARED, &taxes, &diary]);
    for side in [None, Some(&taxes), Some(&diary), Some(&shop)] {
        let run = owner.runs(side.map(String::as_str), "Hello.");
        for number in 0..12 {
            run.writes(&format!("My {WORD} number {number} was cleaned."), false);
            let long = "over and over ".repeat(6);
            run.keeps(&format!("The {WORD} number {number} squeaks {long}again."));
        }
    }
    let run = owner.runs(Some(&shop), "Hello.");
    for op in [recall_op(Some(WORD), None), recall_op(None, None)] {
        let got = run.gets(&op);
        let MemoryResult::Recalled {
            index_json,
            from,
            left_out,
            ..
        } = &got.result
        else {
            unreachable!("nothing recalled");
        };
        let line = |json: &String| {
            let entry: hatchling_memory::RecallEntry = serde_json::from_str(json).unwrap();
            let its = from.iter().find(|found| found.id == entry.id.as_str());
            let chat = its.map(|found| found.chat.as_str());
            entry.title.len() + chat.map_or(0, str::len)
        };
        assert!(index_json.iter().map(line).sum::<usize>() <= 4096);
        assert_eq!(index_json.len() + usize::try_from(*left_out).unwrap(), 52);
    }
    let found = run.searches(WORD).found().clone();
    assert!(found.own.len() <= crate::said_search::MOST_HITS);
    let bytes: usize = found.own.iter().map(|hit| hit.text.len()).sum();
    assert!(bytes <= crate::said_search::MOST_A_SEARCH);
}

/// At a run's start the chat's own come first: however full what it reads is,
/// not one of its own rules goes for want of room, nor is any said shorter.
#[test]
fn a_full_shared_memory_pushes_out_none_of_the_chats_own_rules() {
    let owner = owner("rules");
    let shop = owner.opens("Shop", SEPARATE);
    let own = owner.runs(Some(&shop), "Hello.");
    for number in 0..12 {
        own.keeps(&format!("Always answer rule number {number} of the shop."));
    }
    let main = owner.runs(None, "Hello.");
    for number in 0..60 {
        main.keeps(&format!("Always answer rule number {number} of them all."));
    }
    let at_start = |picks: &[&str]| {
        owner.uses(&shop, picks);
        let run = owner.runs(Some(&shop), "Hello.");
        run.gets(&recall_op(None, None)).memories()
    };
    let alone = at_start(&[]);
    let with = at_start(&[USES_SHARED]);
    assert_eq!(alone.len(), 12);
    assert!(with.starts_with(&alone), "its own aren't as they were");
    assert!(
        with.len() > 12 && with.len() < 60,
        "the others have what's left"
    );
}

/// Nothing of a run's goes back: after it kept, corrected, forgot and
/// searched, the chats it reads are byte for byte as they were, their
/// memories, their entries and what the owner wrote there.
#[test]
fn a_run_changes_nothing_in_the_chats_it_reads() {
    let (owner, [_, taxes, _, shop]) = every_kind("leak");
    owner.uses(&shop, &[USES_SHARED, &taxes]);
    let before = [None, Some(taxes.as_str())].map(|id| owner.all_of(id));
    assert!(before.iter().all(|(files, _)| files.len() > 1));
    let run = owner.runs(Some(&shop), "My lamp is green.");
    run.writes("My lamp is green.", false);
    let kept = run.proposes("The owner's lamp is green.", None);
    let MemoryResult::Kept { id, .. } = kept else {
        unreachable!("it isn't kept");
    };
    let got = run.searches(WORD);
    assert_eq!(got.looked_in.len(), 2);
    let run = owner.runs(Some(&shop), "My lamp is blue.");
    run.proposes("The owner's lamp is blue.", Some(&id));
    let run = owner.runs(Some(&shop), "Forget that the tandem is remembered in shop.");
    let got = run.searches(WORD);
    let mine = got.id_of("shop");
    assert!(got.may_forget.contains(&mine));
    assert!(!got.may_forget.contains(&got.id_of("taxes")));
    assert!(!got.may_forget.contains(&got.id_of("main")));
    let done = run.forgets(&mine, &got.may_forget);
    let MemoryResult::ForgottenHere { unread, .. } = done else {
        unreachable!("it isn't forgotten");
    };
    assert!(unread.is_empty());
    let after = [None, Some(taxes.as_str())].map(|id| owner.all_of(id));
    for ((files, written), (now, still)) in before.iter().zip(&after) {
        assert!(files.keys().eq(now.keys()), "not the files there were");
        assert!(files == now, "not as it was, byte for byte");
        assert!(written == still, "not all that was written");
    }
}

/// What's in a chat this one only reads is neither forgotten nor corrected
/// from here, by whichever id: the agent is told whose it is, and the trail
/// isn't told by name. It hears nothing of one that isn't picked.
#[test]
fn what_a_picked_chat_has_isnt_forgotten_or_corrected_from_here() {
    let (owner, [_, taxes, diary, shop]) = every_kind("only-read");
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Please forget my tandem.");
    let got = run.searches(WORD);
    let its = got.id_of("taxes");
    let message = got.ids_from(TAXES).pop().unwrap();
    // Whatever the session says that it was given.
    for may in [got.may_forget.clone(), BTreeSet::from([its.clone()])] {
        for (id, whose) in [(&its, may.contains(&its)), (&message, false)] {
            let refused = run.forgets(id, &may);
            let trail = crate::memory_keep::said_of(&refused);
            let MemoryResult::Unasked { reason } = refused else {
                unreachable!("it isn't refused");
            };
            assert_eq!(reason.contains(TAXES), !whose);
            assert!(whose || trail.as_deref() == Some(ELSEWHERE_LOGGED));
        }
    }
    let said = "The owner's tandem is red.";
    let refused = run.proposes(said, Some(&its));
    let trail = crate::memory_keep::said_of(&refused);
    assert_eq!(trail.as_deref(), Some(ELSEWHERE_LOGGED));
    let other = owner.runs(Some(&diary), "Hello.").searches(WORD);
    for id in [
        other.id_of("diary"),
        other.found().own.first().unwrap().id.clone(),
    ] {
        let refused = run.forgets(&id, &got.may_forget);
        let MemoryResult::Unasked { reason } = refused else {
            unreachable!("it isn't refused");
        };
        assert!(!reason.contains("chat"));
    }
    let there = owner.runs(Some(&taxes), "Hello.").searches(WORD);
    assert_eq!(there.memories().len(), 1);
}

/// What's forgotten here is told to be still there in each chat this one reads
/// that says it, to the agent and to the owner, and in no other's name.
#[test]
fn a_forget_says_which_chats_it_reads_still_say_it() {
    let words = "The owner's boiler code is 4711.";
    let owner = owner("still");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let ids = [("Taxes", SEPARATE), ("Diary", SEPARATE), ("Shop", SEPARATE)]
        .map(|(title, memory)| owner.opens(title, memory));
    let [taxes, diary, shop] = &ids;
    for side in [None, Some(taxes), Some(diary)] {
        owner.has(side.map(String::as_str), "My boiler code is 4711.", words);
    }
    let cases: [(&[&str], &[&str]); 4] = [
        (&[], &[]),
        (&[taxes], &[TAXES]),
        (&[LOCAL_CHAT], &[MAIN_CALLED]),
        (&[taxes, USES_SHARED], &[TAXES, SHARED_CALLED, MAIN_CALLED]),
    ];
    for (at, (picks, names)) in cases.into_iter().enumerate() {
        owner.uses(shop, picks);
        let mine = owner.runs(Some(shop), "Hello.").keeps(words);
        let run = owner.runs(Some(shop), "Please forget my boiler code 4711.");
        let got = run.gets(&recall_op(None, None));
        let done = run.forgets(&mine, &got.may_forget);
        let told = |told: &[String]| {
            let told: BTreeSet<&str> = told.iter().map(String::as_str).collect();
            told == names.iter().copied().collect()
        };
        let is_so = if let MemoryResult::ForgottenHere { also_in, unread } = &done {
            told(also_in) && unread.is_empty()
        } else {
            names.is_empty() && done == MemoryResult::Forgotten
        };
        assert!(is_so, "{at}: not told of as it is");
        let last = bus.after(None).into_iter().rev().find_map(|event| {
            let text = serde_json::to_string(&event.body).unwrap();
            text.contains("Forgot: ").then_some(text)
        });
        let last = last.unwrap();
        let named = |name: &&str| last.contains(*name);
        assert_eq!(names.iter().filter(|name| named(name)).count(), names.len());
        assert_eq!(
            last.contains("nothing there was deleted"),
            !names.is_empty()
        );
        assert!(!last.contains("Diary"));
        // That those it reads weren't looked at would be untrue.
        assert_eq!(
            last.contains("weren't looked at"),
            names.is_empty(),
            "{at}: the notice says otherwise"
        );
    }
}

impl Owner {
    /// Has the chat `side` keep `kept` and forget it again: what the run is
    /// told, and the notice the owner has of it on `bus`.
    fn forgets_in(&self, side: &str, kept: &str, bus: &crate::api_stream::Bus) -> (Still, String) {
        let mine = self.runs(Some(side), "Hello.").keeps(kept);
        let ask = format!("Please forget this: {kept}");
        let run = self.runs(Some(side), &ask);
        let may = run.gets(&recall_op(None, None)).may_forget;
        let done = run.forgets(&mine, &may);
        let MemoryResult::ForgottenHere { also_in, unread } = done else {
            unreachable!("the run isn't told that others may have it");
        };
        let notices = bus.after(None).into_iter().rev().find_map(|event| {
            let text = serde_json::to_string(&event.body).unwrap();
            text.contains("Forgot: ").then_some(text)
        });
        (Still { also_in, unread }, notices.unwrap())
    }
}

/// What's kept in other words there is named all the same (#1494), a short one
/// too: a search of this chat gives it still. Where nothing is near it, the run
/// is told that it forgot in this chat alone, and the owner of no other.
#[test]
fn a_forget_names_a_chat_that_says_something_near_it() {
    let owner = owner("near");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let [taxes, diary, trip, shop] =
        ["Taxes", "Diary", "Trip", "Shop"].map(|title| owner.opens(title, SEPARATE));
    owner.has(Some(&taxes), "My rent is 900.", "");
    owner.has(Some(&diary), "Hello.", "The owner pays 900 of rent.");
    let short = "Book a vegetarian place for Ana and me.";
    owner.has(Some(&trip), short, "");
    let [rent, food] = [
        "The owner's rent is 900 euros a month.",
        "The owner is vegetarian.",
    ];
    owner.uses(&shop, &[&taxes, &diary, &trip]);
    for (kept, names) in [
        (rent, vec!["the chat “Diary”", TAXES]),
        (food, vec![TRIP]),
        ("The owner's cat is called Pepper.", Vec::new()),
    ] {
        let (still, notice) = owner.forgets_in(&shop, kept, &bus);
        let of: BTreeSet<&str> = still.also_in.iter().map(String::as_str).collect();
        assert_eq!(of, names.iter().copied().collect());
        assert!(still.unread.is_empty());
        assert!(names.iter().all(|name| notice.contains(name)));
        assert_eq!(notice.contains("or something near it"), !names.is_empty());
        let nothing = notice.contains("so nothing there was deleted");
        assert_eq!(nothing, !names.is_empty());
        assert!(!notice.contains("may still be there"));
    }
}

/// What can't be looked through is said to be so, by name where it has one, and
/// costs none of the rest: neither what else that chat has, nor what's found by
/// its id there.
#[test]
fn a_forget_says_what_it_couldnt_look_through() {
    let owner = owner("unread");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    let rent = "The owner's rent is 900 euros a month.";
    let theirs = owner.runs(Some(&taxes), "Hello.").keeps(rent);
    let boat = owner.runs(Some(&taxes), "Hello.");
    let boat = boat.keeps("The owner has a boat.");
    owner.uses(&shop, &[&taxes]);
    let may_be = |notice: &str| notice.contains("may still be there");
    let (still, notice) = owner.forgets_in(&shop, rent, &bus);
    assert!(still.unread.is_empty() && !may_be(&notice));
    let (root, chats) = (
        &owner.config.memory.root,
        &owner.config.scheduler.conversation,
    );
    let place = Place::of_chat(root, chats, &taxes);
    crate::memory_sealed::damage(place, &boat.parse().unwrap()).unwrap();
    let (still, notice) = owner.forgets_in(&shop, rent, &bus);
    assert_eq!((still.also_in, still.unread), (named(TAXES), named(TAXES)));
    assert!(may_be(&notice) && notice.contains("or something near it"));
    let run = owner.runs(Some(&shop), "Hello.");
    let reads = Reads::now(&run.config, keys());
    assert_eq!(reads.holds(&run.config, &theirs).as_deref(), Some(TAXES));

    // A chat that has nothing near it is named too, when it can't tell.
    let (still, notice) = owner.forgets_in(&shop, "The owner's cat is Pepper.", &bus);
    assert_eq!((still.also_in, still.unread), (named(""), named(TAXES)));
    assert!(may_be(&notice) && notice.contains(TAXES));
    // A page of what the owner wrote that can't be read may be of any of them.
    let page = hatchling_vault::Secret::new(b"{".to_vec()).unwrap();
    let store = hatchling_vault::Store::CONVERSATION;
    let at = &owner.config.scheduler.conversation;
    hatchling_vault::SealedVault::open_in(at, crate::held_keys::published().unwrap(), store)
        .unwrap()
        .store(&"said-1".parse().unwrap(), &page)
        .unwrap();
    let (still, _) = owner.forgets_in(&shop, "The owner's cat is Pepper.", &bus);
    assert_eq!(still.unread, [TAXES, MESSAGES_CALLED]);
    // Nor is it kept back when the list of the chats can't be read.
    let run = owner.runs(Some(&shop), "Hello.");
    let list = owner.config.scheduler.conversation.join("chats");
    std::fs::write(list, b"unread").unwrap();
    let words = [String::from(rent)];
    let still = Still::of_run(&run.config, keys(), &words).unwrap();
    assert_eq!(
        (still.also_in, still.unread),
        (named(""), named(PICKED_CALLED))
    );
}

impl Owner {
    /// Has the owner forget the memory `id` of the chat `side` by themselves:
    /// whether what they wrote that says it may not all be gone, and the last
    /// notice on `bus` that they have of it there.
    fn forgets_by_hand(
        &self,
        side: &str,
        id: &str,
        bus: &crate::api_stream::Bus,
    ) -> (bool, Option<String>) {
        use hatchling_core::ui::{KeptOp, KeptResult};
        let before = bus.after(None).len();
        let id = format!("{side}/{id}");
        let forgot =
            crate::memory_loop_report::handle(&self.config, keys(), &KeptOp::Forget { id });
        let KeptResult::Forgotten { unread, .. } = forgot else {
            unreachable!("it isn't forgotten");
        };
        let notices = bus.after(None).into_iter().skip(before);
        let mut its = notices.filter_map(|event| {
            let text = serde_json::to_string(&event.body).unwrap();
            let is_it = text.contains("You had something forgotten in this chat.");
            (is_it && text.contains(side)).then_some(text)
        });
        (unread, its.next_back())
    }
}

/// The owner's own forget deletes their messages that say it in every chat, a
/// picked one's too (#1494). So its notice doesn't say that nothing there was
/// deleted, only that what's remembered there wasn't.
#[test]
fn the_owners_own_forget_doesnt_say_that_nothing_was_deleted() {
    let owner = owner("by-owner-all");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    let rent = "The owner's rent is 900 euros a month.";
    owner.has(Some(&taxes), rent, rent);
    owner.uses(&shop, &[&taxes]);
    let written = || owner.all_of(Some(&taxes)).1.len();
    assert_eq!(written(), 1);
    let id = owner.runs(Some(&shop), "Hello.").keeps(rent);
    let (_, notice) = owner.forgets_by_hand(&shop, &id, &bus);
    assert_eq!(written(), 0, "what they wrote there went");
    let notice = notice.unwrap();
    assert!(notice.contains(TAXES));
    assert!(!notice.contains("nothing there was deleted"));
    assert!(notice.contains("what's remembered there wasn't deleted"));
}

/// When what a memory said couldn't be read, nobody can look for it in the
/// chats this one reads: each is named as one that may still have it (#1494),
/// and none in a chat that reads no others.
#[test]
fn the_owners_own_forget_of_what_cant_be_read_names_each_it_reads() {
    let owner = owner("by-owner-unread");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    let trip = owner.opens("Trip", SHARED);
    for picks in [&[][..], &[&*taxes, &*trip]] {
        owner.uses(&shop, picks);
        let run = owner.runs(Some(&shop), "Hello.");
        let id = run.keeps("The owner has a ship.");
        crate::memory_sealed::damage(run.config.memory.place(), &id.parse().unwrap()).unwrap();
        let (unread, notice) = owner.forgets_by_hand(&shop, &id, &bus);
        assert!(unread);
        assert_eq!(notice.is_some(), !picks.is_empty());
        let names = [TAXES, TRIP, "may still be there"];
        assert!(notice.iter().all(|notice| {
            names.iter().all(|name| notice.contains(name))
                && !notice.contains("or something near it")
        }));
    }
}

/// The owner's own forget, of what a chat remembers for itself, says in that
/// chat which of those it reads still have it: nothing when none has, or it
/// reads none.
#[test]
fn the_owners_own_forget_says_it_too() {
    use hatchling_core::ui::{KeptOp, KeptResult};
    let owner = owner("by-owner");
    let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
    crate::approval_board::board(&owner.config).attach(std::sync::Arc::clone(&bus));
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    owner.has(Some(&taxes), "Hello.", "The owner pays 900 of rent.");
    for (picks, kept, is_told) in [
        (&[][..], "The owner's rent is 900 euros a month.", false),
        (&[&*taxes], "The owner's cat is called Pepper.", false),
        (&[&*taxes], "The owner's rent is 900 euros a month.", true),
    ] {
        owner.uses(&shop, picks);
        let id = owner.runs(Some(&shop), "Hello.").keeps(kept);
        let id = format!("{shop}/{id}");
        let op = KeptOp::Forget { id };
        let forgot = crate::memory_loop_report::handle(&owner.config, keys(), &op);
        assert!(matches!(forgot, KeptResult::Forgotten { .. }));
        let notices = bus.after(None).into_iter().filter_map(|event| {
            let text = serde_json::to_string(&event.body).unwrap();
            text.contains("You had something forgotten in this chat.")
                .then_some(text)
        });
        let notices: Vec<String> = notices.collect();
        assert_eq!(notices.len(), usize::from(is_told));
        let is_its = |text: &String| text.contains(TAXES) && text.contains(&shop);
        assert!(notices.iter().all(is_its));
    }
}

/// `name` alone, or none when it's empty.
fn named(name: &str) -> Vec<String> {
    let name = (!name.is_empty()).then(|| name.to_owned());
    name.into_iter().collect()
}

/// What an index has no room for is told by topic with the chat it's in, and
/// that counts as something found there (#1494): in what the run did too.
#[test]
fn a_topic_of_a_picked_chat_names_it_and_is_noted() {
    let owner = owner("topics");
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    owner.has(Some(&taxes), "Hello.", "Tax debt is paid in March.");
    let run = owner.runs(Some(&shop), "Hello.");
    for n in 0..60 {
        run.keeps(&format!("Always answer rule number {n} of the owner's."));
    }
    let gets = |run: &Run| {
        run.gets(&MemoryOp::RecallBudgeted {
            tag: String::from(crate::memory_keep::RECALL_TAG),
            index_bytes: 3072,
            full_bytes: 0,
            query: None,
            id: None,
        })
    };
    for picks in [&[][..], &[taxes.as_str()]] {
        owner.uses(&shop, picks);
        let got = gets(&owner.runs(Some(&shop), "Hello."));
        let MemoryResult::Recalled {
            from,
            subjects_json,
            ..
        } = &got.result
        else {
            unreachable!("nothing recalled");
        };
        assert!(from.is_empty(), "one has a line: this shows nothing");
        let topics = subjects_json.iter().map(|json| {
            let topic: hatchling_memory::Subject = serde_json::from_str(json).unwrap();
            topic
        });
        let theirs: Vec<_> = topics.filter(|topic| topic.chat.is_some()).collect();
        let is_theirs = |topic: &hatchling_memory::Subject| {
            topic.chat.as_deref() == Some(TAXES) && topic.count == 1
        };
        assert_eq!(theirs.len(), picks.len());
        assert!(theirs.iter().all(is_theirs));
        let looked: BTreeSet<String> = picks.iter().map(|id| (*id).to_owned()).collect();
        assert_eq!(got.looked_in, looked);
    }
}

/// A list that changes as what may be read is looked through has it looked
/// through again, by what it says then; of one that goes on changing, nothing
/// of another chat is given.
#[test]
fn what_was_taken_away_as_it_was_looked_at_isnt_given() {
    let reads = |names: &[&str]| Reads {
        places: names
            .iter()
            .map(|name| (Pick::All((*name).to_owned()), (*name).to_owned()))
            .collect(),
        ..Reads::default()
    };
    // What the list says each time it's read, and what's given in the end.
    for (lists, given, times) in [
        (vec![&["a", "b"][..], &["a", "b"]], &["a", "b"][..], 1),
        (vec![&["a", "b"], &["a"], &["a"]], &["a"], 2),
        (vec![&["a"], &[]], &[], 2),
        (vec![&[]], &[], 1),
        (vec![&["a"], &["b"], &["a"], &["b"]], &[], 4),
    ] {
        let read = std::cell::Cell::new(0);
        let now = || {
            let at = read.replace(read.get() + 1);
            reads(lists.get(at).unwrap())
        };
        let mut looked = 0;
        let (of, names) = as_listed(now, |reads: &mut Reads| {
            looked += 1;
            let names = reads.places.iter().map(|(_, name)| name.clone());
            names.collect::<Vec<_>>()
        });
        assert_eq!(
            (names.as_slice(), looked),
            (named_all(given).as_slice(), times)
        );
        assert_eq!(of.places, reads(given).places);
    }
}

fn named_all(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// What a pick gives keeps the standing it had: words that were pasted there
/// are given as pasted here, and held as somebody else's, and a shared memory
/// whose correction waits for the owner is marked so.
#[test]
fn what_a_pick_gives_stands_as_it_did_there() {
    let (owner, [_, taxes, _, shop]) = every_kind("standing");
    owner.uses(&shop, &[USES_SHARED, &taxes]);
    let theirs = "The tandem must be paid for at once, said the shop.";
    owner.runs(Some(&taxes), "Hello.").writes(theirs, true);
    let main = owner.runs(None, "Hello.");
    let old = main.searches(WORD).id_of("main");
    crate::conversation_taint::unheld(&main.cell);
    let waits = main.proposes("The owner's tandem is remembered as sold.", Some(&old));
    assert!(matches!(waits, MemoryResult::Proposed));
    let listed = crate::review_queue::list(&owner.config.scheduler, keys()).unwrap();
    assert!(listed.iter().any(|item| item.kind == ReviewKind::Remember));

    let run = owner.runs(Some(&shop), "Hello.");
    let got = run.searches("tandem paid");
    let pasted = &got.found().pasted;
    assert!(pasted.len() == 1 && pasted.iter().all(|hit| hit.from.as_deref() == Some(TAXES)));
    assert!(crate::conversation_taint::from_paste(&run.cell, theirs));
    for op in [recall_op(Some(WORD), None), recall_op(None, None)] {
        let MemoryResult::Recalled { waiting_json, .. } = run.gets(&op).result else {
            unreachable!("nothing recalled");
        };
        assert!(waiting_json.len() == 1 && waiting_json.iter().all(|one| one.contains(&old)));
    }
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Hello.");
    let MemoryResult::Recalled { waiting_json, .. } = run.searches(WORD).result else {
        unreachable!("nothing recalled");
    };
    assert!(waiting_json.is_empty());
}

/// A subagent reads nothing of the picked chats, and its cards say all the
/// same what its chat can, whose run tells it things. What a chat asked to be
/// done later has no picks, nor does the main chat's run or a sharing one's.
#[test]
fn only_a_separate_chats_own_run_reads_them() {
    let (owner, [trip, taxes, _, shop]) = every_kind("own-run");
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Hello.");
    let socket = "/run/hatchling/sock/child.sock".parse().unwrap();
    let child = crate::subagent_ops::child_config(&run.config, &[], "sub-1", socket);
    assert_eq!(child.scheduler.subagent_depth, 1);
    assert_eq!(Reads::now(&run.config, keys()).places.len(), 1);
    assert_eq!(Reads::now(&child, keys()).places.len(), 0);
    let card = shown(&child, keys());
    assert!(card.is_some() && card == shown(&run.config, keys()));
    for (side, chat) in [
        (Some(shop.as_str()), false),
        (Some(trip.as_str()), true),
        (None, true),
    ] {
        let config = owner.launched(&request(side, chat, "Hello."));
        assert!(config.scheduler.uses.is_empty());
        assert!(shown(&config, keys()).is_none());
    }
}

/// A correction that waits for the owner is told of to a separate chat's run
/// only when what it would replace is among what that chat reads.
#[test]
fn a_waiting_correction_is_told_of_where_its_memory_is_read() {
    let (owner, [_, taxes, _, shop]) = every_kind("waiting");
    let main = owner.runs(None, "Hello.");
    let old = main.keeps("The owner lives in Bath.");
    let answer = main.proposes("The owner lives in Bristol.", Some(&old));
    assert!(matches!(answer, MemoryResult::Proposed));
    for (pick, told) in [(USES_SHARED, 1), (taxes.as_str(), 0)] {
        owner.uses(&shop, &[pick]);
        let run = owner.runs(Some(&shop), "Hello.");
        let reads = Reads::now(&run.config, keys());
        assert_eq!(reads.places.len(), 1);
        let waiting = crate::memory_keep::waiting_corrections(&run.config, keys(), &reads);
        assert_eq!(waiting.len(), told);
    }
}

/// Only what the sharing chats remember counts as theirs, and only where it's
/// read.
#[test]
fn what_another_chat_has_doesnt_count_as_shared() {
    let (owner, [_, taxes, _, shop]) = every_kind("is-shared");
    for (picks, is) in [
        (&[USES_SHARED, taxes.as_str()][..], true),
        (&[taxes.as_str()], false),
    ] {
        owner.uses(&shop, picks);
        let reads = Reads::now(&owner.runs(Some(&shop), "Hello.").config, keys());
        assert_eq!(reads.is_shared(SHARED_CALLED), is);
        assert!(!reads.is_shared(TAXES));
    }
}

/// One of the shared memories, asked for by its id, doesn't bring what waits
/// to correct another.
#[test]
fn a_correction_comes_only_with_the_memory_it_is_of() {
    let (owner, [_, _, _, shop]) = every_kind("waiting-of");
    let main = owner.runs(None, "Hello.");
    let old = main.keeps("The owner lives in Bath.");
    let another = main.keeps("The owner has two cats.");
    let answer = main.proposes("The owner lives in Bristol.", Some(&old));
    assert!(matches!(answer, MemoryResult::Proposed));
    owner.uses(&shop, &[USES_SHARED]);
    let run = owner.runs(Some(&shop), "Hello.");
    for (id, told) in [(&old, 1), (&another, 0)] {
        let got = run.gets(&recall_op(None, Some(id)));
        assert!(got.looked_in.contains(USES_SHARED));
        let MemoryResult::Recalled { waiting_json, .. } = got.result else {
            unreachable!("it wasn't given any");
        };
        assert_eq!(waiting_json.len(), told);
    }
}

/// A card says what a run can read of others: each pick by its chat's name,
/// what of it that is, and where they can't be named, that there are some.
#[test]
fn a_card_names_what_a_run_can_also_read() {
    let (owner, [trip, taxes, _, shop]) = every_kind("card");
    let card = |picks: &[&str]| {
        owner.uses(&shop, picks);
        shown(&owner.runs(Some(&shop), "Hello.").config, keys())
    };
    assert_eq!(card(&[]), None);
    let of_taxes = format!("the chat “Taxes”. {USED_BEFORE}");
    assert_eq!(card(&[&taxes]).as_deref(), Some(of_taxes.as_str()));
    // Taken away, what it knows from there may still be with it.
    let none = format!("{NONE_NOW} {USED_BEFORE}");
    assert_eq!(card(&[]).as_deref(), Some(none.as_str()));
    assert_eq!(
        card(&[USES_SHARED, &trip, LOCAL_CHAT]).map(|told| told.matches(';').count()),
        Some(2)
    );
    let run = owner.runs(Some(&shop), "Hello.");
    let list = owner.config.scheduler.conversation.join("chats");
    std::fs::write(list, b"unread").unwrap();
    let unnamed = format!("{UNNAMED} {USED_BEFORE}");
    assert_eq!(shown(&run.config, keys()).as_deref(), Some(&*unnamed));
}

/// Neither a chat's name nor how many it reads is told where what a run may
/// read is logged.
#[test]
fn a_log_has_no_chats_name() {
    let (owner, [_, taxes, _, shop]) = every_kind("logged");
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Hello.");
    let reads = Reads::now(&run.config, keys());
    let shown = format!("{reads:?}");
    assert_eq!(shown, "Reads { places: 1, .. }");
    let refused = Refused::PickUsesOthers(Titled(String::from("Taxes")));
    let shown = format!("{refused:?}");
    assert!(!shown.contains("Taxes"));
}

/// A message of a picked chat that holds what the owner has as a secret since
/// isn't given here, and stays there: only a run of the chat it's of deletes
/// it.
#[test]
fn a_secret_said_in_a_picked_chat_isnt_given_or_deleted_from_here() {
    let owner = owner("secret");
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    owner.has(Some(&taxes), "My tandem lock is hunter2-hunter2.", "");
    owner.has(Some(&taxes), "My tandem is red.", "");
    owner.uses(&shop, &[&taxes]);
    let run = owner.runs(Some(&shop), "Hello.");
    let before = run.searches(WORD).messages();
    assert_eq!(before, pairs(&[(TAXES, "hunter2-hunter2"), (TAXES, "red")]));
    let vault = hatchling_vault::SealedVault::open(&owner.config.vault.root, keys()).unwrap();
    let secret = hatchling_vault::Secret::new(b"hunter2-hunter2".to_vec()).unwrap();
    vault.store(&"lock".parse().unwrap(), &secret).unwrap();
    let there = || owner.all_of(Some(&taxes)).1.len();
    assert_eq!(run.searches(WORD).messages(), pairs(&[(TAXES, "red")]));
    assert_eq!(there(), 2, "it stays");
    owner.runs(Some(&taxes), "Hello.").searches(WORD);
    assert_eq!(there(), 1, "its own chat's run deletes it");
}

/// What a chat's runs are told became of a schedule asked for there, and the
/// task it quotes, is no message of the owner's and nothing remembered: a chat
/// that reads that one finds none of it, and nor does its own search.
#[test]
fn a_note_of_a_picked_chats_schedule_isnt_found_from_here() {
    const TASK: &str = "Buy tandem oil from the zanzibar shop.";
    let owner = owner("noted");
    let [taxes, shop] = ["Taxes", "Shop"].map(|title| owner.opens(title, SEPARATE));
    owner.has(Some(&taxes), "My tandem is red.", "");
    // It read others as it asked, and doesn't since: only so can it be picked.
    owner.uses(&taxes, &[LOCAL_CHAT]);
    let board = crate::approval_board::board(&owner.config);
    let session = "session picks-noted";
    let there = board.of_chat(session, &taxes).apart(true);
    let by = board.asks_as(session, crate::schedule_told::AskedBy::later(true));
    let daily = hatchling_core::ScheduleSpec::Cron {
        expr: String::from("0 9 * * *"),
        tz: String::from("UTC"),
    };
    let now = Timestamp::now().as_second();
    let when = (&daily, "every day at 9:00");
    let asked = board.propose_schedule(when, TASK, &[], session, (true, None, None), now);
    let asked = asked.unwrap();
    drop((there, by));
    let shown = (asked.revision, &*asked.digest);
    let no = hatchling_core::ui::Decision::Deny;
    let decide = crate::approval_board::decide_as_owner;
    decide(&owner.config, keys(), &asked.id, shown, no, None, now).unwrap();
    owner.uses(&taxes, &[]);
    owner.uses(&shop, &[&taxes]);

    let store = ConversationStore::of_main(&owner.config, keys()).unwrap();
    let noted = store.in_chat(Some(taxes.clone())).schedules_said().unwrap();
    assert_eq!(noted.len(), 1);
    assert_eq!(noted.first().unwrap().asked.as_deref(), Some(TASK));
    for side in [&shop, &taxes] {
        let run = owner.runs(Some(side), "Hello.");
        let found = run.searches(WORD);
        assert_eq!(found.messages().len(), 1, "what the owner wrote is found");
        let all = [
            found,
            run.searches("zanzibar"),
            run.gets(&recall_op(None, None)),
        ];
        for got in all {
            let whole = format!("{:?}", got.result);
            assert!(!whole.contains("zanzibar"), "the task is found");
            assert!(!whole.contains("The owner said"), "the note is found");
        }
    }
}
