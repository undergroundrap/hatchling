//! What a script on a schedule is asked with, what the yes binds to, and
//! what it makes.

use std::cell::RefCell;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use hatchling_core::room::{Found, JobId, Page};
use hatchling_core::ui::{ConfirmationRequest, Decision, UiEventBody};
use hatchling_scheduler::Store as _;
use hatchling_vault::MasterKey;

use super::*;
use crate::SealedScheduleStore;
use crate::api_stream::Bus;
use crate::room_job::{End, RoomJobAnswer, RoomRun, Stream};
use crate::spawner::{RoomChange, RoomChanged, RoomSearch};

const SCRIPT: &str =
    "import json\n\n# <b>not bold</b> [Approve](https://x.example)\nprint('dry')\n";

/// A stand-in for the agent's computer, with one file.
struct Computer {
    file: RefCell<Result<Vec<u8>, String>>,
    asked: RefCell<Vec<String>>,
}

impl Computer {
    fn with(text: &str) -> Self {
        Self {
            file: RefCell::new(Ok(text.as_bytes().to_vec())),
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl Rooms for Computer {
    fn run(&self, _: &RoomRun, _: Option<&UnixStream>) -> Result<RoomJobAnswer, String> {
        unreachable!("asking runs nothing")
    }
    fn job(&self, _: &JobId, _: u32, _: Option<&UnixStream>) -> Result<RoomJobAnswer, String> {
        unreachable!("asking runs nothing")
    }
    fn stop(&self, _: &JobId) -> Result<RoomJobAnswer, String> {
        unreachable!("asking runs nothing")
    }
    fn output(&self, _: &JobId, _: Stream, _: End) -> Result<Vec<u8>, String> {
        unreachable!("asking runs nothing")
    }
    fn page(&self, _: &str, _: u64, _: u32) -> Result<Page, String> {
        unreachable!("the file is taken whole")
    }
    fn search(&self, _: &RoomSearch) -> Result<Found, String> {
        unreachable!("nothing is searched")
    }
    fn change(&self, _: &RoomChange) -> Result<RoomChanged, String> {
        unreachable!("nothing is changed")
    }
    fn take(&self, path: &str) -> Result<Vec<u8>, String> {
        self.asked.borrow_mut().push(path.to_owned());
        self.file.borrow().clone()
    }
    fn list(&self, _: &str) -> Result<crate::spawner::Listing, String> {
        unreachable!("no folder is listed")
    }
}

/// A chat's session, whose owner is there.
struct World {
    config: Config,
    key: MasterKey,
    bus: Arc<Bus>,
    dir: crate::api_auth::tests::Scratch,
}

/// Noon on 2026-11-11, UTC.
fn noon() -> Timestamp {
    "2026-11-11T12:00:00Z".parse().unwrap()
}

impl World {
    fn new(name: &str) -> Self {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch(&format!("script-asks-{name}"));
        config.vault.root = dir.0.join("vault");
        config.channels = vec![String::from("local")];
        config.web.attended = true;
        config.scheduler.followup = Some(crate::FollowupScope {
            root: dir.0.join("schedules"),
            run: String::from("run-1"),
            grants: Vec::new(),
            channel: String::from("local"),
            depth: 0,
            ask: String::new(),
        });
        let bus = Arc::new(Bus::starting_at(1));
        board(&config).attach(Arc::clone(&bus));
        Self {
            config,
            key: MasterKey::generate().unwrap(),
            bus,
            dir,
        }
    }

    /// Puts `text`, from `path`, on the owner's schedule at noon, each day at
    /// 09:00.
    fn approved(&self, path: &str, text: &str) {
        let script = ProposedScript::read(path, text.as_bytes().to_vec()).unwrap();
        let when = hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 9 * * *"),
            tz: String::from("UTC"),
        };
        let mut owners = self.config.clone();
        owners.scheduler = owners.scheduler.owners();
        let made = crate::schedule_ops::script::create(
            (&owners, &self.key),
            &when,
            ("Rain check", None),
            &script,
            noon(),
        );
        assert!(matches!(made, ScheduleResult::Created { .. }), "not made");
    }

    fn ask(&self, computer: &Computer, name: &str, before: Option<&str>) -> ScheduleResult {
        propose_at(
            (&self.config, &self.key),
            "task-1",
            ("daily", "07:30"),
            (name, "rain.py"),
            before,
            Some(computer),
            (noon(), "UTC"),
        )
    }

    /// Asks as another chat, `session`, now: for "Rain check", each day at
    /// 07:30.
    fn ask_by(&self, session: &str, computer: &Computer) -> ScheduleResult {
        propose_at(
            (&self.config, &self.key),
            session,
            ("daily", "07:30"),
            ("Rain check", "rain.py"),
            None,
            Some(computer),
            (Timestamp::now(), "UTC"),
        )
    }

    /// The broker's own configuration, which its worker has, not a session's.
    fn brokers(&self) -> Config {
        let mut config = self.config.clone();
        config.scheduler = crate::SchedulerConfig {
            root: self.dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        config
    }

    /// What the owner is told of what the worker finds approved, if it finds
    /// something.
    fn worked(&self) -> Option<String> {
        let skills = crate::Skills::default();
        crate::approval_board::run_next(&self.brokers(), &self.key, &skills, None, Duration::ZERO)
    }

    fn cards(&self) -> Vec<ConfirmationRequest> {
        let events = self.bus.after(None).into_iter();
        events
            .filter_map(|event| {
                let UiEventBody::Confirmation(card) = event.body else {
                    return None;
                };
                Some(card)
            })
            .collect()
    }

    fn refused(&self, computer: &Computer, name: &str) -> String {
        let ScheduleResult::Unasked { reason } = self.ask(computer, name, None) else {
            return String::from("it was asked");
        };
        reason
    }
}

/// The card, word for word: the broker's fields first, and the script whole,
/// as code, each marked with whose words it is.
#[test]
fn the_card_shows_the_whole_script_and_what_it_cannot_promise() {
    let world = World::new("card");
    let computer = Computer::with(SCRIPT);
    let asked = world.ask(
        &computer,
        "  Rain check ",
        Some("a page of weather.example"),
    );
    let when = "Every day at 07:30 (UTC)";
    assert!(matches!(asked, ScheduleResult::Proposed { when: said } if said == when));
    assert_eq!(*computer.asked.borrow(), ["/workspace/rain.py"], "not once");
    let cards = world.cards();
    let [card] = &cards[..] else {
        unreachable!("one card")
    };
    assert_eq!(card.summary, "Run this script on a schedule?");
    assert_eq!(card.approve.as_deref(), Some("Schedule it"));
    let fields: Vec<(&str, &str, bool, bool)> = card
        .fields
        .iter()
        .map(|field| {
            let brokers = field.source == FieldSource::Broker;
            (
                field.label.as_str(),
                field.value.as_str(),
                brokers,
                field.code,
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("When", when, true, false),
            ("What it may do", MAY_DO, true, false),
            ("What can't be promised", GAP, true, false),
            ("The copy you approve", COPY, true, false),
            ("Before it asked", "a page of weather.example", true, false),
            ("What the agent calls it", "Rain check", false, false),
            ("Its file", "/workspace/rain.py", false, false),
            ("The script, all of it: 4 lines", SCRIPT, false, true),
        ],
        "the card has other words"
    );
}

/// A script a chat asks for that may read others (#1494) says so on its card,
/// in the broker's words, also when they can't be named.
#[test]
fn a_scripts_card_says_what_the_chat_can_also_read() {
    let mut world = World::new("reads");
    world.config.scheduler.uses = crate::chat_picks::Picks::of_the_shared();
    let asked = world.ask(&Computer::with(SCRIPT), "Rain check", None);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }));
    let cards = world.cards();
    let told: Vec<_> = cards
        .iter()
        .flat_map(|card| &card.fields)
        .filter(|field| field.label == crate::approval_board::ALSO_READS)
        .map(|field| {
            (
                field.source,
                field.value.contains("Other chats that you picked"),
            )
        })
        .collect();
    assert_eq!(told, [(FieldSource::Broker, true)]);
}

/// A script of a file that has one on the schedule already says so on its
/// card, in the broker's words, with when that was approved and when it runs;
/// and each card says what a yes does to one. Another file's isn't named.
#[test]
fn the_card_says_which_script_it_replaces() {
    let world = World::new("replaces");
    world.approved("/workspace/rain.py", "print('old')\n");
    world.approved("/workspace/other.py", "print('other')\n");
    let asked = world.ask(&Computer::with(SCRIPT), "Rain check", None);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    let cards = world.cards();
    let fields = &cards.first().unwrap().fields;
    let said: Vec<&ConfirmationField> = fields
        .iter()
        .filter(|field| field.label == "Already on your schedule")
        .collect();
    let [said] = &said[..] else {
        unreachable!("it isn't said, or another one is")
    };
    let zone = hatchling_scheduler::system_zone().unwrap();
    let on = hatchling_scheduler::local_time(noon().as_second(), &zone).unwrap();
    assert_eq!(
        said.value,
        format!("This replaces the one you approved on {on}, which runs every day at 09:00 (UTC).")
    );
    assert!(
        said.source == FieldSource::Broker,
        "it's told as the agent's"
    );
    assert!(COPY.ends_with("this one takes its place."));
    // A stopped one is told as stopped.
    let root = &world.config.scheduler.owners().root;
    let store = SealedScheduleStore::new(root, &world.key);
    assert_eq!(store.stop_restored().unwrap(), Some(2));
    let old = store.scripts_of_file("/workspace/rain.py").unwrap();
    assert!(replaces(old.first().unwrap()).ends_with(", and is stopped now."));
}

/// A whole word of letters that look like others is somebody's language, so
/// it makes a card, which says in the broker's words where to look.
#[test]
fn the_card_says_where_letters_may_mislead() {
    let world = World::new("letters");
    let script = "# Итоги\nprint(1)\n# ок\n";
    let asked = world.ask(&Computer::with(script), "Rain check", None);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    let cards = world.cards();
    let said = cards
        .first()
        .and_then(|card| {
            card.fields
                .iter()
                .find(|field| field.label == "Letters to look at")
        })
        .unwrap();
    assert!(
        said.value
            .starts_with("Lines 1, 3 have letters that aren't plain ones")
    );
    assert!(said.source == FieldSource::Broker, "the agent says so");
    assert_eq!(other_letters(&[]), None);
    let one = other_letters(&[7]).unwrap();
    assert!(one.starts_with("Line 7 has letters"));
    let many: Vec<usize> = (1..=14).collect();
    let many = other_letters(&many).unwrap();
    assert!(many.starts_with("Lines 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12 and 2 more have"));
}

/// The path is in what the owner is told, in the broker's words: one that
/// isn't what it looks like, or isn't one line, is asked for no script.
#[test]
fn a_path_the_owner_cannot_be_shown_is_not_asked() {
    let world = World::new("path");
    let good = Computer::with(SCRIPT);
    for (name, path) in [
        ("two lines", "rain.py\nIt ran.py"),
        ("a turned direction", "rain\u{202e}yp.py"),
        ("a tab", "rain\t.py"),
        ("nothing seen", "rain\u{200b}.py"),
        ("another line end", "rain\u{2028}.py"),
        ("a blank that isn't one", "rain\u{a0}.py"),
        // Another path to a file that may be on the schedule already.
        ("a step that goes nowhere", "./rain.py"),
        ("one within", "/workspace/./rain.py"),
        ("a step back", "jobs/../rain.py"),
        ("an empty step", "/workspace//rain.py"),
        ("an empty step at the end", "rain.py/"),
        // Another file, that looks like one that may be there already.
        ("a letter of another alphabet", "r\u{430}in.py"),
        ("a folder with one", "/workspace/j\u{43e}bs/rain.py"),
        ("a dotless i", "ra\u{131}n.py"),
    ] {
        let asked = propose_at(
            (&world.config, &world.key),
            "task-1",
            ("daily", "07:30"),
            ("Rain", path),
            None,
            Some(&good),
            (noon(), "UTC"),
        );
        assert!(matches!(asked, ScheduleResult::Unasked { .. }), "{name}");
    }
    assert!(good.asked.borrow().is_empty(), "its file was taken");
    assert!(world.cards().is_empty(), "the owner was asked");
}

/// A path all in another alphabet is somebody's language, so it's asked
/// about, and the card says in the broker's words that it isn't plain. One
/// that's plain, or East Asian text, has no such line.
#[test]
fn the_card_says_when_a_path_has_letters_to_look_at() {
    for (name, path, says) in [
        ("letters", "\u{441}\u{43e}\u{440}\u{443}.py", true),
        ("accents", "th\u{1edd}i.py", true),
        ("plain", "rain.py", false),
        ("east-asian", "\u{5929}\u{6c17}.py", false),
    ] {
        let world = World::new(&format!("path-{name}"));
        let asked = propose_at(
            (&world.config, &world.key),
            "task-1",
            ("daily", "07:30"),
            ("Rain", path),
            None,
            Some(&Computer::with(SCRIPT)),
            (noon(), "UTC"),
        );
        assert!(matches!(asked, ScheduleResult::Proposed { .. }), "{name}");
        let cards = world.cards();
        let of_the_path = |field: &&ConfirmationField| field.label == "Letters in its path";
        let said = cards.first().unwrap().fields.iter().find(of_the_path);
        assert_eq!(said.is_some(), says, "{name}");
        let ours = said.is_none_or(|field| field.source == FieldSource::Broker);
        assert!(ours, "{name}: the agent says so");
    }
}

/// The longest script there may be is on the card to its last byte.
#[test]
fn the_longest_script_is_on_the_card_whole() {
    let world = World::new("longest");
    let long = format!("{}#", "print(1)\n".repeat(1_820));
    let long = format!("{long}{}", "x".repeat(16_384 - long.len()));
    let asked = world.ask(&Computer::with(&long), "Long", None);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    let cards = world.cards();
    let shown = cards.first().unwrap().fields.last().unwrap();
    assert!(shown.value == long, "the card has less than the script");
}

/// What makes no card says why to the agent, and the owner isn't asked.
#[test]
fn what_cannot_be_shown_or_run_is_not_asked() {
    let world = World::new("refused");
    let good = Computer::with(SCRIPT);
    for name in ["", " \n ", "two\nlines", "hid\u{200b}den", &"x".repeat(201)] {
        let said = world.refused(&good, name);
        assert!(said.contains("one line, at most 200 bytes"), "it was asked");
    }
    assert!(good.asked.borrow().is_empty(), "the file was taken first");
    // The longest one is asked.
    let longest = "x".repeat(NAME_BYTES);
    assert_eq!(named(&longest), Ok(longest.as_str()), "it's too long");
    let hidden = Computer::with("print(1)\u{202e}\n");
    let said = world.refused(&hidden, "Rain");
    assert!(said.contains("a character the owner wouldn't see"), "asked");
    let gone = Computer {
        file: RefCell::new(Err(String::from("there's no such file"))),
        asked: RefCell::new(Vec::new()),
    };
    assert_eq!(world.refused(&gone, "Rain"), "there's no such file");
    let outside = propose_at(
        (&world.config, &world.key),
        "task-1",
        ("daily", "07:30"),
        ("Rain", "/etc/passwd"),
        None,
        Some(&good),
        (noon(), "UTC"),
    );
    assert!(matches!(outside, ScheduleResult::Unasked { .. }), "asked");
    assert!(good.asked.borrow().is_empty(), "a file outside was taken");
    assert!(world.cards().is_empty(), "the owner was asked");
}

/// Only a chat asks: a run without its owner, and one without a computer,
/// hear that, and nothing is taken.
#[test]
fn only_a_chat_with_a_computer_asks() {
    let mut world = World::new("chat");
    let computer = Computer::with(SCRIPT);
    let without = propose_at(
        (&world.config, &world.key),
        "task-1",
        ("daily", "07:30"),
        ("Rain", "rain.py"),
        None,
        None,
        (noon(), "UTC"),
    );
    assert!(matches!(without, ScheduleResult::Unasked { .. }));
    world.config.web.attended = false;
    let said = world.refused(&computer, "Rain");
    assert!(
        said.starts_with("only a chat with the owner"),
        "it was asked"
    );
    assert!(computer.asked.borrow().is_empty(), "its file was taken");
    assert!(world.cards().is_empty(), "the owner was asked");
}

/// The yes is for this script at this time: another text, or another time,
/// is another request, and the same one is the card that waits.
#[test]
fn the_yes_is_for_this_script_at_this_time() {
    let world = World::new("binds");
    let computer = Computer::with(SCRIPT);
    let digests = |world: &World| {
        let cards = world.cards();
        cards
            .into_iter()
            .map(|card| card.digest)
            .collect::<Vec<_>>()
    };
    // A session has one request waiting at a time, so each asks by another.
    let ask = |session: &str, time: &str| {
        let asked = propose_at(
            (&world.config, &world.key),
            session,
            ("daily", time),
            ("Rain check", "rain.py"),
            None,
            Some(&computer),
            (noon(), "UTC"),
        );
        assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    };
    ask("task-1", "07:30");
    ask("task-1", "07:30");
    assert_eq!(digests(&world).len(), 1, "the same ask made another card");
    // As long as the first, so only its text tells them apart. Asked by the
    // session whose first one waits, it isn't taken for that one.
    *computer.file.borrow_mut() = Ok(SCRIPT.replace("dry", "wet").into_bytes());
    let said = world.refused(&computer, "Rain check");
    assert!(said.contains("already wait"), "it's told the first is it");
    ask("task-2", "07:30");
    ask("task-3", "08:30");
    let mut digests = digests(&world);
    assert_eq!(digests.len(), 3, "a change was taken for the same ask");
    digests.sort();
    digests.dedup();
    assert_eq!(digests.len(), 3, "two asks have one digest");
}

/// The two of them: a yes sent for one card with the digest of another, whose
/// script isn't the one that waits there, is no yes. Nothing is scheduled of
/// either. The one with its own is, and it's that script that's kept.
#[test]
fn a_yes_for_one_script_schedules_no_other() {
    let world = World::new("crossed");
    let computer = Computer::with(SCRIPT);
    let wet = SCRIPT.replace("dry", "wet");
    let asked = world.ask_by("task-1", &computer);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    *computer.file.borrow_mut() = Ok(wet.clone().into_bytes());
    let asked = world.ask_by("task-2", &computer);
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    let cards = world.cards();
    let [dry, second] = &cards[..] else {
        unreachable!("two cards")
    };
    let yes = |digest: &str| {
        let (id, revision) = (&second.confirmation_id, second.revision);
        let now = Timestamp::now().as_second();
        board(&world.config).decide(id, revision, digest, Decision::Approve, now)
    };
    let kept = || {
        let brokers = world.brokers();
        let store = SealedScheduleStore::new(&brokers.scheduler.root, &world.key);
        let ids: Vec<String> = store.load().unwrap().into_iter().map(|s| s.id).collect();
        ids
    };
    assert!(yes(&dry.digest).is_err(), "it was taken for a yes");
    assert_eq!(world.worked(), None, "something waits to be scheduled");
    assert!(kept().is_empty(), "something is on the schedule");
    assert!(yes(&second.digest).is_ok(), "its own yes was refused");
    assert!(world.worked().is_some(), "nothing came of the yes");
    let ids = kept();
    let [id] = &ids[..] else {
        unreachable!("one schedule")
    };
    let read = crate::schedule_ops::script::read(&world.brokers(), &world.key, id);
    assert!(
        matches!(read, hatchling_core::ui::ScheduleScript::Script { text } if text == wet),
        "the other script is kept"
    );
}

/// While a script is asked for, approved and put on the schedule, the log has
/// which one it was, and nothing of its text.
#[test]
fn the_log_has_no_word_of_a_script_that_is_asked_for() {
    let world = World::new("log");
    // One of this file's is there already, so what the yes does is logged.
    world.approved("/workspace/rain.py", "print('giraffe')\n");
    let logged = crate::test_log::captured(|| {
        let asked = world.ask_by("task-1", &Computer::with(SCRIPT));
        assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
        let card = world.cards().pop().unwrap();
        let (id, now) = (&card.confirmation_id, Timestamp::now().as_second());
        let yes =
            board(&world.config).decide(id, card.revision, &card.digest, Decision::Approve, now);
        assert!(yes.is_ok(), "the yes was refused");
        assert!(world.worked().is_some(), "nothing came of the yes");
    });
    assert!(
        logged.contains("a script's schedule was replaced"),
        "nothing of the yes is logged here"
    );
    for word in ["not bold", "print(", "'dry'", "giraffe"] {
        assert!(!logged.contains(word), "the log has a script's text");
    }
}

/// A no is for this script at this time, whatever the agent calls it: it
/// isn't asked for again, by any session, and another script still is.
#[test]
fn a_no_holds_for_this_script_and_no_other() {
    let world = World::new("no");
    let computer = Computer::with(SCRIPT);
    let now = Timestamp::now();
    let ask = |session: &str, name: &str| {
        propose_at(
            (&world.config, &world.key),
            session,
            ("daily", "07:30"),
            (name, "rain.py"),
            None,
            Some(&computer),
            (now, "UTC"),
        )
    };
    let first = ask("task-1", "Rain check");
    assert!(matches!(first, ScheduleResult::Proposed { .. }), "refused");
    let card = world.cards().pop().unwrap();
    let no = board(&world.config).decide(
        &card.confirmation_id,
        card.revision,
        &card.digest,
        Decision::Deny,
        now.as_second(),
    );
    assert!(no.is_ok(), "the no was refused");
    let again = ask("task-2", "Another name");
    assert!(
        matches!(again, ScheduleResult::Unasked { .. }),
        "the owner was asked again"
    );
    *computer.file.borrow_mut() = Ok(SCRIPT.replace("dry", "wet").into_bytes());
    let other = ask("task-3", "Rain check");
    assert!(
        matches!(other, ScheduleResult::Proposed { .. }),
        "a no to one script refused another"
    );
}

/// From the card to the store: what's kept is what was on the card, whatever
/// became of the file by the time the owner said yes, and what the history
/// of decisions keeps of it is its hash.
#[test]
fn a_yes_keeps_the_copy_that_was_on_the_card() {
    let world = World::new("yes");
    let computer = Computer::with(SCRIPT);
    let decided = world.dir.0.join("decisions.jsonl");
    let board = board(&world.config);
    board.keep_decisions(decided.clone());
    let now = Timestamp::now();
    let asked = propose_at(
        (&world.config, &world.key),
        "task-1",
        ("daily", "07:30"),
        ("Rain check", "rain.py"),
        None,
        Some(&computer),
        (now, "UTC"),
    );
    assert!(matches!(asked, ScheduleResult::Proposed { .. }), "refused");
    *computer.file.borrow_mut() = Ok(b"print('something else')\n".to_vec());
    let card = world.cards().pop().unwrap();
    let yes = board.decide(
        &card.confirmation_id,
        card.revision,
        &card.digest,
        Decision::Approve,
        now.as_second(),
    );
    assert!(yes.is_ok(), "the yes was refused");
    let told = world.worked();
    let (brokers, key) = (world.brokers(), world.key);
    let store = SealedScheduleStore::new(&brokers.scheduler.root, &key);
    let made = store.load().unwrap().into_iter().next().unwrap();
    assert_eq!(made.called(), "Rain check");
    assert!(told.unwrap().contains("Rain check"), "the owner isn't told");
    let read = crate::schedule_ops::script::read(&brokers, &key, &made.id);
    assert!(
        matches!(read, hatchling_core::ui::ScheduleScript::Script { text } if text == SCRIPT),
        "another script is kept"
    );
    let history = std::fs::read_to_string(decided).unwrap();
    assert!(
        history.contains("Its SHA-256 is"),
        "nothing says which it was"
    );
    assert!(!history.contains("not bold"), "the history keeps its text");
}

/// The card promises what Hatchling gives a script, and not what's in a file the
/// owner gave the agent, which it can read.
#[test]
fn the_card_says_a_script_can_read_what_the_owner_gave() {
    assert!(MAY_DO.contains("Hatchling gives it none of your passwords or keys"));
    assert!(MAY_DO.contains("with whatever is in the ones you gave the agent"));
}
