//! A file that has to wait for the owner's yes (#1525), from the app's own
//! requests to the inbox.
//!
//! The threats: a file with a saved secret, or one that couldn't be checked,
//! is in the inbox before the owner said yes, or without a yes; a yes puts it
//! there twice; and the owner is told what isn't so, or never told.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine as _;
use hatchling_core::FileAnswer;
use hatchling_core::ui::{FileHeldState, WaitingFile};
use hatchling_vault::MasterKey;
use hatchling_vault::fault::{Step, fail_from, fail_no_more, stop_at};

use super::*;
use crate::api_auth::tests::Scratch;
use crate::config::SkillConfig;
use crate::waiting_files::WaitingFiles;
use crate::waiting_ops::{DAMAGED, NOT_KEPT, NOT_YET, NOWHERE, UNREAD, at_start};

/// What the inbox does with the next file, but for taking it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Put {
    Refuses,
    /// It isn't heard whether it took the file.
    Unheard,
    /// It answers with a name that isn't one of its own.
    NamesOddly,
    /// Hatchling is killed before it has the file, or once it does.
    KilledBefore,
    KilledAfter,
}

/// A stand-in for the Room's inbox. A secret is found in [`BYTES`] alone, or
/// that couldn't be checked, unless `holds` says otherwise.
struct Room {
    holds: fn(&[u8]) -> bool,
    files: Mutex<Vec<(String, Vec<u8>)>>,
    does: Mutex<Option<Put>>,
    is_there: bool,
    turn: &'static crate::file_in::Turns,
}

impl Room {
    fn new() -> Self {
        Self {
            holds: |text| text == BYTES,
            files: Mutex::new(Vec::new()),
            does: Mutex::new(None),
            is_there: true,
            turn: Box::leak(Box::new(crate::file_in::Turns::new())),
        }
    }

    fn next(&self, does: Put) {
        *self.does.lock().unwrap() = Some(does);
    }

    fn has(&self) -> Vec<(String, Vec<u8>)> {
        self.files.lock().unwrap().clone()
    }
}

impl Inbox for Room {
    fn turn(&self) -> &'static crate::file_in::Turns {
        self.turn
    }

    fn read_by_the_agent(&self) -> bool {
        self.is_there
    }

    fn open(&self) -> bool {
        self.is_there
    }

    fn put(&self, stem: &str, bytes: &[u8]) -> Result<String, String> {
        let does = self.does.lock().unwrap().take();
        match does {
            Some(Put::Refuses) => return Err(String::from(FULL)),
            Some(Put::KilledBefore) => std::panic::resume_unwind(Box::new("killed")),
            Some(Put::Unheard | Put::NamesOddly | Put::KilledAfter) | None => {}
        }
        let mut files = self.files.lock().unwrap();
        let name = format!("{:04}-{stem}", files.len() + 1);
        files.push((name.clone(), bytes.to_vec()));
        drop(files);
        match does {
            Some(Put::Unheard) => Err(format!("{}: timed out", crate::spawner::INBOX_UNHEARD)),
            Some(Put::NamesOddly) => Ok(String::from("0001-other.txt")),
            Some(Put::KilledAfter) => std::panic::resume_unwind(Box::new("killed")),
            _ => Ok(name),
        }
    }

    fn list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String> {
        Ok(Vec::new())
    }

    fn remove(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    fn holds_secret(&self, bytes: &[u8]) -> bool {
        (self.holds)(bytes)
    }
}

/// `room`, with `meanwhile` done as a file is being put in it.
struct During<'r> {
    room: &'r Room,
    meanwhile: Box<dyn Fn() + 'r>,
}

impl Inbox for During<'_> {
    fn turn(&self) -> &'static crate::file_in::Turns {
        self.room.turn()
    }

    fn read_by_the_agent(&self) -> bool {
        self.room.read_by_the_agent()
    }

    fn open(&self) -> bool {
        self.room.open()
    }

    fn put(&self, stem: &str, bytes: &[u8]) -> Result<String, String> {
        (self.meanwhile)();
        self.room.put(stem, bytes)
    }

    fn list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String> {
        self.room.list()
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        self.room.remove(name)
    }

    fn holds_secret(&self, bytes: &[u8]) -> bool {
        self.room.holds_secret(bytes)
    }
}

/// One of the inbox's own refusals.
const FULL: &str = "the Room's inbox is full: it holds 64 files";

/// The file these tests send, and the owner's name for it.
const BYTES: &[u8] = b"the bank's key: opens-it";
const NAME: &str = "bank key.txt";

/// What outlives a restart: the settings, the stores and the keys.
struct Install {
    config: Config,
    key: MasterKey,
    skills: Skills,
    _dir: Scratch,
}

/// A Hatchling that runs: its stream and its main chat, new at each start.
struct Running<'i> {
    of: &'i Install,
    hub: LocalHub,
    bus: Arc<Bus>,
}

impl Install {
    fn new(name: &str) -> Self {
        let (mut config, dir, key) = crate::conversation_store::tests::kept(name);
        config.scheduler.library = dir.0.join("library");
        let root = &config.scheduler.root;
        std::fs::create_dir_all(root).unwrap();
        std::fs::set_permissions(root, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        Self {
            config,
            key,
            skills: Skills::load(&SkillConfig::disabled()).unwrap(),
            _dir: dir,
        }
    }

    /// It, started: what a start does with what waits is done.
    fn start(&self) -> Running<'_> {
        let bus = Arc::new(Bus::starting_at(1));
        at_start(&self.config, &self.key, Some(&bus));
        Running {
            of: self,
            hub: LocalHub::new(hatchling_channel::OutputGate::disabled()),
            bus,
        }
    }

    fn log(&self) -> PathBuf {
        crate::run_trail::activity_log(&self.config).unwrap()
    }

    /// Activity's lines of files: how each ended, by whose word, and the
    /// inbox's name for it.
    fn activity(&self) -> Vec<(FileInEnded, Option<FileAnswer>, Option<String>)> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let event: ActivityEvent = serde_json::from_str(line).unwrap();
                if let SubagentEvent::FileIn {
                    ended,
                    answered,
                    name,
                    ..
                } = event.kind
                {
                    Some((ended, answered, name))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Whether anything of a file that waits is in the store.
    fn has_any(&self) -> bool {
        std::fs::read_dir(&self.config.scheduler.library)
            .unwrap()
            .any(|entry| {
                let name = entry.unwrap().file_name();
                name.to_string_lossy().contains("waiting-")
            })
    }
}

impl Running<'_> {
    fn ops(&self) -> Ops<'_> {
        Ops::new(
            &self.of.config,
            &self.of.key,
            &self.of.skills,
            Some(&self.hub),
            Arc::clone(&self.bus),
        )
    }

    /// What `action`, the owner's, is answered, through `room`.
    fn does(&self, room: &dyn Inbox, action: &UiAction) -> UiActionResult {
        self.ops().files(action, &mut Sending::default(), room).0
    }

    fn answers(&self, room: &dyn Inbox, id: &str, give: bool) -> UiActionResult {
        let action = UiAction::AnswerFile {
            upload_id: id.to_owned(),
            give,
        };
        self.does(room, &action)
    }

    /// Sends [`BYTES`] in: what its end was answered, and what Activity is
    /// asked to keep.
    fn sends(&self, room: &Room) -> (UiActionResult, Option<SubagentEvent>) {
        self.sends_as(room, NAME, BYTES)
    }

    /// Sends a file of `bytes`, called `name`, as [`Running::sends`] does.
    fn sends_as(
        &self,
        room: &Room,
        name: &str,
        bytes: &[u8],
    ) -> (UiActionResult, Option<SubagentEvent>) {
        let ops = self.ops();
        let mut sending = Sending::default();
        let mut does = |action| ops.files(&action, &mut sending, room).0;
        let begun = does(UiAction::BeginFileIn {
            chat_id: String::from(LOCAL_CHAT),
            name: name.to_owned(),
            bytes: u64::try_from(bytes.len()).unwrap(),
        });
        let UiActionResult::FileInBegun { upload_id, .. } = begun else {
            return (begun, None);
        };
        does(UiAction::FileInPart {
            upload_id: upload_id.clone(),
            seq: 0,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        let ended = does(UiAction::EndFileIn { upload_id });
        (ended, sending.take_crossed())
    }

    /// Sends one that waits: its id.
    fn keeps(&self, room: &Room) -> String {
        match self.sends(room) {
            (UiActionResult::FileInWaits { file }, None) => file.upload_id,
            other => unreachable!("{other:?}"),
        }
    }

    /// The files that wait: each has to be read.
    fn waiting(&self) -> Vec<WaitingFile> {
        let listed = self.ops().waits().list();
        let UiActionResult::WaitingFiles { files, unread: 0 } = listed else {
            unreachable!("{listed:?}")
        };
        files
    }

    /// What the stream has said of files, in its order: that one waits, what
    /// came of one that did, or the inbox's name for one that's in.
    fn told(&self) -> Vec<(String, Result<String, FileHeldState>)> {
        let of = |body| {
            if let UiEventBody::FileHeld(held) = body {
                Some((held.message_id, Err(held.state)))
            } else if let UiEventBody::FileIn(file) = body {
                assert!(file.holds_secret, "it waited, and it's shown as any other");
                Some((file.message_id, Ok(file.placed_as)))
            } else {
                None
            }
        };
        let events = self.bus.after(None).into_iter();
        events.filter_map(|event| of(event.body)).collect()
    }
}

fn answered(id: &str, give: bool) -> UiActionResult {
    UiActionResult::FileAnswered {
        upload_id: id.to_owned(),
        give,
    }
}

const fn not(reason: FileInRefusal) -> UiActionResult {
    UiActionResult::FileInRefused { reason }
}

fn said(words: &str) -> UiActionResult {
    not(FileInRefusal::Refused {
        said: words.to_owned(),
    })
}

/// The inbox's name for the `n`th file.
fn placed_as(n: u32) -> String {
    format!("{n:04}-bank_key.txt")
}

/// A file that has to wait is in the store and not in the inbox, its send says
/// so, the chat is told, and no run is. A yes puts it in, once, whole, and all
/// three are told; the answer is the last.
#[test]
fn a_file_waits_outside_the_inbox_until_the_yes() {
    let install = Install::new("flow-yes");
    let (running, room) = (install.start(), Room::new());
    let (ended, crossed) = running.sends(&room);
    let UiActionResult::FileInWaits { file } = ended else {
        unreachable!("{ended:?}")
    };
    assert_eq!((file.name.as_str(), file.bytes), (NAME, 24));
    assert_eq!(crossed, None, "Activity says how it ended before it did");
    let id = file.upload_id.clone();
    assert_eq!(running.waiting(), [file]);
    assert_eq!(running.told(), [(id.clone(), Err(FileHeldState::Waits))]);
    assert_eq!(room.has(), [], "it's in the inbox before the yes");
    assert!(running.hub.take_notes().is_empty(), "a run is told of it");
    assert_eq!(install.activity(), []);
    assert!(!room.turn.is_held(), "nothing else could be sent meanwhile");

    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert_eq!(room.has(), [(placed_as(1), BYTES.to_vec())]);
    assert_eq!(
        running.told(),
        [
            (id.clone(), Err(FileHeldState::Waits)),
            (id.clone(), Ok(placed_as(1)))
        ]
    );
    let line = crate::file_in::note(&placed_as(1), 24);
    assert_eq!(running.hub.take_notes(), [(placed_as(1), line)]);
    let given = (
        FileInEnded::Placed,
        Some(FileAnswer::Yes),
        Some(placed_as(1)),
    );
    assert_eq!(install.activity(), [given]);
    assert_eq!(running.waiting(), []);
    assert!(!install.has_any() && !room.turn.is_held());

    for give in [true, false] {
        let again = running.answers(&room, &id, give);
        assert_eq!(again, not(FileInRefusal::UnknownUpload));
    }
    assert_eq!(room.has().len(), 1, "a second yes put it in again");
}

/// A no: the broker's copy is gone, the chat and Activity say by whose word,
/// and it was never in the inbox. Of two files of one name each has its own
/// answer.
#[test]
fn a_no_deletes_it_and_only_it() {
    let install = Install::new("flow-no");
    let (running, room) = (install.start(), Room::new());
    let (first, second) = (running.keeps(&room), running.keeps(&room));
    assert_eq!(
        running.answers(&room, &first, false),
        answered(&first, false)
    );
    assert_eq!(room.has(), []);
    let told = running.told();
    assert_eq!(told.last(), Some(&(first, Err(FileHeldState::LetGo))));
    let ids: Vec<_> = running
        .waiting()
        .into_iter()
        .map(|of| of.upload_id)
        .collect();
    assert_eq!(ids, [second.as_str()]);
    let no = (FileInEnded::Abandoned, Some(FileAnswer::No), None);
    assert_eq!(install.activity(), [no]);
    assert_eq!(
        running.answers(&room, &second, true),
        answered(&second, true)
    );
    assert_eq!(room.has().len(), 1);
    assert!(running.hub.take_notes().len() == 1 && !install.has_any());
}

/// Where a file can't be kept to wait it's refused, with why: with the Library
/// off, with a store that can't be written, with too many that wait. It's
/// never let through, and nothing says that it waits.
#[test]
fn a_file_that_cant_be_kept_is_refused_and_never_let_through() {
    let mut off = Install::new("flow-off");
    off.config.scheduler.library = PathBuf::new();
    let full = Install::new("flow-full");
    let room = Room::new();
    let was_full = full.start();
    for _ in 0..crate::waiting_files::WAITING_FILES {
        was_full.keeps(&room);
    }
    let unwritable = Install::new("flow-unwritable");
    let words = crate::waiting_files::Full::Files.words();
    for (install, reason) in [(&off, NOWHERE), (&unwritable, NOT_KEPT), (&full, words)] {
        let running = install.start();
        let before = running.told().len();
        if reason == NOT_KEPT {
            fail_from(Step::TempWrite, 0, usize::MAX);
        }
        let (ended, crossed) = running.sends(&room);
        assert_eq!(fail_no_more(), reason == NOT_KEPT);
        assert_eq!(ended, said(reason));
        let refused = crate::file_in::crossing(None, 24, FileInEnded::Refused);
        assert_eq!(crossed, Some(refused));
        assert_eq!(room.has(), [], "{reason}: it's in the inbox");
        assert_eq!(running.told().len(), before, "{reason}: it's said to wait");
        assert!(running.hub.take_notes().is_empty() && !room.turn.is_held());
    }
    assert!(NOWHERE.contains("HATCHLING_LIBRARY_DIR"));
    // With the Library off nothing waits, and an answer finds nothing.
    let running = off.start();
    assert_eq!(running.waiting(), []);
    for give in [true, false] {
        let none = running.answers(&room, &format!("file-{:064x}", 1), give);
        assert_eq!(none, not(FileInRefusal::UnknownUpload));
    }
}

/// An inbox that refuses it has it wait on, for another yes; one that wasn't
/// heard may have it, so it's said that nobody knows, and it's not put again.
#[test]
fn what_the_inbox_says_of_it_is_what_the_owner_is_told() {
    let install = Install::new("flow-refused");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    room.next(Put::Refuses);
    assert_eq!(running.answers(&room, &id, true), said(FULL));
    assert_eq!((running.waiting().len(), install.activity()), (1, vec![]));
    let gone = Room {
        is_there: false,
        ..Room::new()
    };
    let none = not(FileInRefusal::NoRoom);
    assert_eq!(running.answers(&gone, &id, true), none);
    assert_eq!(running.waiting().len(), 1);
    // Another file is on its way in: one at a time.
    let turn = room.turn.take_now(Instant::now());
    let busy = not(FileInRefusal::Busy);
    assert_eq!(running.answers(&room, &id, true), busy);
    assert_eq!((running.waiting().len(), room.has().len()), (1, 0));
    drop(turn);

    room.next(Put::Unheard);
    let unknown = not(FileInRefusal::Unknown);
    assert_eq!(running.answers(&room, &id, true), unknown);
    let told = running.told();
    assert_eq!(
        told.last(),
        Some(&(id.clone(), Err(FileHeldState::Unconfirmed)))
    );
    let unknown = (FileInEnded::Unknown, Some(FileAnswer::Yes), None);
    assert_eq!(install.activity(), [unknown]);
    let again = running.answers(&room, &id, true);
    assert_eq!(again, not(FileInRefusal::UnknownUpload));
    assert_eq!(room.has().len(), 1, "it was put twice");
    assert!(running.hub.take_notes().is_empty() && !install.has_any());
}

/// A page that read the list while the file was being put hasn't got it. So an
/// inbox that refuses it has the chat told that it waits, once it does.
#[test]
fn a_page_that_missed_it_is_told_that_it_waits_on() {
    let install = Install::new("flow-missed");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    let before = Mutex::new(0);
    let during = During {
        room: &room,
        meanwhile: Box::new(|| {
            assert_eq!(running.waiting(), []);
            *before.lock().unwrap() = running.told().len();
        }),
    };
    room.next(Put::Refuses);
    assert_eq!(running.answers(&during, &id, true), said(FULL));
    let told = running.told();
    let since = told.get(*before.lock().unwrap()..);
    let waits = (id, Err(FileHeldState::Waits));
    assert_eq!(since, Some(&[waits][..]));
    assert_eq!(running.waiting().len(), 1);
}

/// While Activity can't be written a yes is done and told, once, and its line
/// is written later, by a sweep. Started again meanwhile, Hatchling knows that
/// the file is in, and never says that nobody does.
#[test]
fn a_yes_gets_its_line_once_activity_can_be_written() {
    let install = Install::new("flow-line");
    let (running, room) = (install.start(), Room::new());
    let [sure, unheard] = [running.keeps(&room), running.keeps(&room)];
    std::fs::create_dir_all(install.log()).unwrap();
    assert_eq!(running.answers(&room, &sure, true), answered(&sure, true));
    room.next(Put::Unheard);
    let unknown = running.answers(&room, &unheard, true);
    assert_eq!(unknown, not(FileInRefusal::Unknown));
    let first_told = (sure.clone(), Ok(placed_as(1)));
    let second_told = (unheard.clone(), Err(FileHeldState::Unconfirmed));
    let told = running.told();
    assert_eq!(
        told.get(2..),
        Some(&[first_told.clone(), second_told.clone()][..])
    );
    assert_eq!(running.waiting(), []);
    at_start(&install.config, &install.key, Some(&running.bus));
    assert_eq!(running.told().len(), 4, "a sweep told of them again");

    for id in [&sure, &unheard] {
        crate::waiting_files::forget(id);
    }
    let running = install.start();
    let mut told = running.told();
    told.sort_by_key(|(id, _)| *id != sure);
    assert_eq!(told, [first_told, second_told]);
    std::fs::remove_dir(install.log()).unwrap();
    let running = install.start();
    let placed = FileInEnded::Placed;
    let is_in = (placed, Some(FileAnswer::Yes), Some(placed_as(1)));
    let unknown = (FileInEnded::Unknown, Some(FileAnswer::Yes), None);
    let mut lines = install.activity();
    lines.sort_by_key(|(ended, ..)| *ended != placed);
    assert_eq!(lines, [is_in, unknown]);
    assert!(running.told().is_empty() && !install.has_any());
    assert_eq!(room.has().len(), 2);
}

/// Hatchling killed once the inbox confirmed the file and before anyone was
/// told: the next start says that it's in, in the chat and in Activity.
#[test]
fn a_yes_killed_before_it_was_told_is_told_as_in() {
    let install = Install::new("flow-confirmed");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    let waiting = WaitingFiles::of(&install.config, &install.key).unwrap();
    let crate::waiting_files::Given::Now(mut giving) = waiting.give(&id).unwrap() else {
        unreachable!("it waits")
    };
    giving.placed(&placed_as(1)).unwrap();
    drop(giving);
    for start in 0..2 {
        crate::waiting_files::forget(&id);
        let told = install.start().told();
        let expected = [(id.clone(), Ok(placed_as(1)))];
        assert_eq!(told, expected.get(start..).unwrap(), "{start}");
        let is_in = (
            FileInEnded::Placed,
            Some(FileAnswer::Yes),
            Some(placed_as(1)),
        );
        assert_eq!(install.activity(), [is_in]);
        assert!(!install.has_any());
    }
}

/// A saved secret, as [`Room::holds`] looks for it.
const SAVED: &str = "opens-the-bank";

/// A file whose bytes are harmless and whose name holds a saved secret waits,
/// as one whose bytes do: by the whole name as it was given, past where it's
/// cut to be shown, and by the name made of it. Before the yes nothing of it
/// is in the inbox, in what a run is told, in Activity or in a log.
#[test]
fn a_file_whose_name_holds_a_secret_waits() {
    let install = Install::new("flow-name");
    let (running, mut room) = (install.start(), Room::new());
    room.holds = |text| String::from_utf8_lossy(text).contains(SAVED);
    let harmless = b"nothing to see";
    let past = format!("{}{SAVED}.txt", "n".repeat(300));
    let folder = format!("{SAVED}/notes.txt");
    let logged = crate::test_log::captured(|| {
        for name in [
            "my opens-the-bank key.txt",
            "...opens-the-bank",
            &past,
            &folder,
        ] {
            let (ended, crossed) = running.sends_as(&room, name, harmless);
            assert!(
                matches!(ended, UiActionResult::FileInWaits { .. }),
                "{ended:?}"
            );
            assert_eq!(crossed, None);
        }
    });
    assert!(!logged.contains(SAVED), "a log has the name");
    assert_eq!(room.has(), []);
    assert!(running.hub.take_notes().is_empty());
    assert!(!install.log().exists(), "Activity has a line of it");
    assert_eq!(running.waiting().len(), 4);

    // The name made of it holds one that the owner's own doesn't.
    room.holds = |text| text == b"opens_the_bank";
    let made = running.sends_as(&room, "opens the bank", harmless).0;
    assert!(matches!(made, UiActionResult::FileInWaits { .. }));
    assert_eq!(room.has(), []);

    // Any other name goes in, and after a yes so does one that waited.
    let other = running.sends_as(&room, "notes.txt", harmless).0;
    assert!(matches!(other, UiActionResult::FileInPlaced { .. }));
    let waiting = running.waiting();
    let id = waiting.first().map(|file| file.upload_id.clone()).unwrap();
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert_eq!(room.has().len(), 2);
}

/// After the yes, Activity's line has the inbox's name for a file, so the owner
/// reads which it was, but where that name or the owner's own holds a saved
/// secret or couldn't be checked. What the file holds makes no difference to
/// that, and hides nothing of its name. The chat and the agent are told the
/// name each time. The same goes for a line that a later start writes.
#[test]
fn activity_leaves_out_a_name_that_holds_a_secret() {
    let install = Install::new("flow-clear");
    let (running, mut room) = (install.start(), Room::new());
    let holds = |text: &[u8]| {
        let text = String::from_utf8_lossy(text);
        [SAVED, "opens_the_vault"]
            .iter()
            .any(|saved| text.contains(saved))
    };
    room.holds = holds;
    let harmless: &[u8] = b"nothing to see";
    let own = format!("{SAVED}.txt");
    let mut log = String::new();
    let mut named = Vec::new();
    for (name, bytes) in [
        ("bank.txt", SAVED.as_bytes()),
        (&own, harmless),
        (&own, SAVED.as_bytes()),
        ("opens the vault", harmless),
    ] {
        let (ended, _) = running.sends_as(&room, name, bytes);
        let UiActionResult::FileInWaits { file } = ended else {
            unreachable!("{ended:?}")
        };
        let id = file.upload_id;
        log.push_str(&crate::test_log::captured(|| {
            assert_eq!(running.answers(&room, &id, true), answered(&id, true));
        }));
        named.extend(install.activity().pop().map(|(.., name)| name));
    }
    let only = [Some(String::from("0001-bank.txt")), None, None, None];
    assert_eq!(named, only);
    let text = std::fs::read_to_string(install.log()).unwrap();
    for text in [text, log] {
        assert!(!holds(text.as_bytes()), "it's there in the clear");
    }
    let told = running.told().into_iter().filter_map(|(_, told)| told.ok());
    let has = |name: &String| room.has().iter().any(|(there, _)| there == name);
    assert_eq!(told.filter(has).count(), 4);
    assert_eq!(running.hub.take_notes().len(), 4);

    // Its line is written by a later start, from what was kept of it.
    let ended = running.sends_as(&room, &own, harmless).0;
    let UiActionResult::FileInWaits { file } = ended else {
        unreachable!("{ended:?}")
    };
    let id = file.upload_id;
    let aside = install.log().with_extension("aside");
    std::fs::rename(install.log(), &aside).unwrap();
    std::fs::create_dir(install.log()).unwrap();
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    std::fs::remove_dir(install.log()).unwrap();
    crate::waiting_files::forget(&id);
    drop(install.start());
    let is_in = (FileInEnded::Placed, Some(FileAnswer::Yes), None);
    assert_eq!(install.activity(), [is_in]);
}

/// Hatchling stopped with the line written and its own copy not all gone: the
/// page that was never told is, at the next start, and Activity has one line.
#[test]
fn a_yes_stopped_after_its_line_is_told_at_the_next_start() {
    let install = Install::new("flow-lined");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    fail_from(Step::Remove, 1, 1);
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert!(fail_no_more());
    assert!(install.has_any(), "nothing of it was left to finish with");
    let told = |running: &Running<'_>| {
        let told = running.told().into_iter();
        told.filter(|(_, told)| told.is_ok()).count()
    };
    assert_eq!((told(&running), install.activity().len()), (1, 1));
    crate::waiting_files::forget(&id);
    let running = install.start();
    assert_eq!((told(&running), install.activity().len()), (1, 1));
    assert!(!install.has_any());
}

/// A saved secret that's shorter than what's looked for inside a text is found
/// where it's all that a file holds, with a line's end after it or space
/// around it too; not in a longer text, nor in white space alone.
#[test]
fn a_short_secret_alone_in_a_file_is_found_whatever_space_is_around_it() {
    let install = Install::new("flow-short");
    let (running, mut room) = (install.start(), Room::new());
    room.holds = |text| text == b"abc123" || text.is_empty();
    for (bytes, waits) in [
        (&b"abc123"[..], true),
        (b"abc123\n", true),
        (b"abc123\r\n", true),
        (b" \t abc123 \n\n", true),
        (b"abc 123\n", false),
        (b"say abc123\n", false),
        (b" \n", false),
    ] {
        let ended = running.sends_as(&room, NAME, bytes).0;
        let is_asked = matches!(ended, UiActionResult::FileInWaits { .. });
        assert_eq!(is_asked, waits, "{bytes:?}");
    }
}

/// An inbox that answers with a name that isn't one it gives: nobody is told
/// that name, and it's said that it isn't known whether the file is in.
#[test]
fn a_name_the_inbox_doesnt_give_is_never_told() {
    let install = Install::new("flow-odd");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    room.next(Put::NamesOddly);
    let unknown = not(FileInRefusal::Unknown);
    let logged = crate::test_log::captured(|| {
        assert_eq!(running.answers(&room, &id, true), unknown);
    });
    assert!(logged.contains("as the inbox doesn't") && !logged.contains("other.txt"));
    let told = running.told();
    assert_eq!(told.last(), Some(&(id, Err(FileHeldState::Unconfirmed))));
    let unknown = (FileInEnded::Unknown, Some(FileAnswer::Yes), None);
    assert_eq!(install.activity(), [unknown]);
    assert!(running.hub.take_notes().is_empty() && !install.has_any());
}

/// A no whose bytes can't be removed isn't said to be done: the owner reads
/// that it's written down and why the copy is there, and nothing is told. It
/// waits no longer, and a second no goes on.
#[test]
fn a_no_whose_copy_cant_go_says_so() {
    let install = Install::new("flow-stuck");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    fail_from(Step::Remove, 0, 1);
    let first = running.answers(&room, &id, false);
    assert!(fail_no_more());
    assert_eq!(first, said(NOT_YET));
    assert_eq!((running.told().len(), install.activity()), (1, vec![]));
    assert!(running.waiting().is_empty() && install.has_any());
    assert_eq!(running.answers(&room, &id, false), answered(&id, false));
    assert_eq!((running.told().len(), install.activity().len()), (2, 1));
    assert!(room.has().is_empty() && !install.has_any());
}

/// While it's being put, a second window's yes and no are told to wait, and its
/// list no longer has the file. The first yes counts, once.
#[test]
fn a_second_window_answers_while_the_first_yes_is_done() {
    let install = Install::new("flow-two");
    let running = install.start();
    let room = Room::new();
    let other = Room::new();
    let id = running.keeps(&room);
    let seen = Mutex::new(Vec::new());
    let meanwhile = Box::new(|| {
        // By the turn both windows' files share, and by the file itself.
        for room in [&room, &other] {
            for give in [true, false] {
                let said = running.answers(room, &id, give);
                seen.lock().unwrap().push(said);
            }
        }
        assert_eq!(running.waiting(), [], "it's asked about as it goes in");
    });
    let during = During {
        room: &room,
        meanwhile,
    };
    assert_eq!(running.answers(&during, &id, true), answered(&id, true));
    let busy = || not(FileInRefusal::Busy);
    assert_eq!(*seen.lock().unwrap(), [busy(), busy(), busy(), busy()]);
    assert_eq!((room.has().len(), other.has().len()), (1, 0));
}

/// Two windows' yeses at the same moment, over and over: the file is put once,
/// one of them is told that it's given, and one line says so.
#[test]
fn two_yeses_at_once_put_it_once() {
    let install = Install::new("flow-race");
    let (running, room) = (install.start(), Room::new());
    for round in 1..=25_usize {
        let id = running.keeps(&room);
        let gate = std::sync::Barrier::new(2);
        let yes = || {
            gate.wait();
            running.answers(&room, &id, true)
        };
        let answers = std::thread::scope(|scope| {
            [scope.spawn(yes), scope.spawn(yes)].map(|each| each.join().unwrap())
        });
        let given = answers.iter().filter(|of| **of == answered(&id, true));
        assert_eq!(given.count(), 1, "{answers:?}");
        assert_eq!((room.has().len(), install.activity().len()), (round, round));
    }
}

/// What a kill leaves is what a start finds: `kill` is one of a yes's points.
fn check_after_a_killed_yes(install: &Install, room: &Room, id: &str, kill: &str) -> bool {
    crate::waiting_files::forget(id);
    let running = install.start();
    let is_in = room.has().len() == 1;
    let waits = !running.waiting().is_empty();
    let told = running.told();
    let unknown = (id.to_owned(), Err(FileHeldState::Unconfirmed));
    if waits {
        assert!(!is_in, "{kill}: it's in, and it's asked about again");
        assert_eq!(install.activity(), [], "{kill}");
        assert_eq!(told, [(id.to_owned(), Err(FileHeldState::Waits))]);
        assert_eq!(running.answers(room, id, true), answered(id, true));
    } else {
        let lines = install.activity();
        assert_eq!(lines.len(), 1, "{kill}: {lines:?}");
        assert!(lines.iter().all(|(_, by, _)| *by == Some(FileAnswer::Yes)));
        // Said not to be known, but where Activity said that it's in: then
        // that it's in, where the store has it so.
        let is_known = lines
            .iter()
            .all(|(ended, ..)| *ended == FileInEnded::Placed);
        assert!(is_in || !is_known, "{kill}: said to be in, and it isn't");
        let placed = (id.to_owned(), Ok(placed_as(1)));
        let is_told = if is_known {
            told.is_empty() || told == [placed]
        } else {
            told == [unknown]
        };
        assert!(is_told, "{kill}: {told:?}");
        let again = running.answers(room, id, true);
        assert_eq!(again, not(FileInRefusal::UnknownUpload), "{kill}");
    }
    assert!(room.has().len() <= 1, "{kill}: it was put twice");
    assert!(!install.has_any(), "{kill}: something of it is left");
    waits
}

/// Hatchling killed at each thing a yes does, the store's writes and removals
/// and the inbox's put: the file is put at most once, nothing says it's in
/// when it isn't, its line is there once, and where the yes hadn't counted yet
/// it's asked about again.
#[test]
fn a_yes_killed_at_any_point_puts_it_at_most_once() {
    for kill in [Put::KilledBefore, Put::KilledAfter] {
        let install = Install::new(&format!("flow-{kill:?}"));
        let room = Room::new();
        let id = install.start().keeps(&room);
        room.next(kill);
        let running = install.start();
        let died = std::panic::catch_unwind(AssertUnwindSafe(|| running.answers(&room, &id, true)));
        assert!(died.is_err());
        let waits = check_after_a_killed_yes(&install, &room, &id, &format!("{kill:?}"));
        assert!(!waits);
    }
    let mut waited = 0;
    for step in 0.. {
        let install = Install::new(&format!("flow-step-{step}"));
        let room = Room::new();
        let running = install.start();
        let id = running.keeps(&room);
        stop_at(step);
        let _ = running.answers(&room, &id, true);
        if !fail_no_more() {
            assert!(step > 3, "a yes writes and removes more than that");
            break;
        }
        waited += usize::from(check_after_a_killed_yes(
            &install,
            &room,
            &id,
            &step.to_string(),
        ));
    }
    assert!(waited > 0, "never killed before the yes counted");
}

/// Hatchling killed at each thing a no does: the file is never in the inbox,
/// and once the no counted it's told by the next start, with one line.
#[test]
fn a_no_killed_at_any_point_is_told_once_in_activity() {
    let mut said_no = 0;
    for step in 0.. {
        let install = Install::new(&format!("flow-no-{step}"));
        let (running, room) = (install.start(), Room::new());
        let id = running.keeps(&room);
        stop_at(step);
        let _ = running.answers(&room, &id, false);
        let stopped = fail_no_more();
        crate::waiting_files::forget(&id);
        let running = install.start();
        let waits = !running.waiting().is_empty();
        let no = (FileInEnded::Abandoned, Some(FileAnswer::No), None);
        let lines = if waits { vec![] } else { vec![no] };
        assert_eq!(install.activity(), lines, "{step}");
        assert_eq!(install.has_any(), waits, "{step}");
        said_no += usize::from(!waits);
        assert_eq!(room.has(), []);
        if !stopped {
            break;
        }
    }
    assert!(said_no > 1, "never killed once the no counted");
}

/// On a full disk a yes isn't done, and says so: the file waits on. A no is.
#[test]
fn on_a_full_disk_a_yes_waits_and_a_no_is_done() {
    let install = Install::new("flow-disk");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    fail_from(Step::TempWrite, 0, usize::MAX);
    let yes = running.answers(&room, &id, true);
    assert_eq!((yes, room.has()), (said(UNREAD), vec![]));
    assert_eq!(running.waiting().len(), 1);
    assert_eq!(running.answers(&room, &id, false), answered(&id, false));
    assert!(fail_no_more());
    assert!(running.waiting().is_empty() && !install.has_any());
    assert_eq!(install.activity().len(), 1);
}

/// A file whose bytes aren't what was checked any more is never put. While a
/// key change is unfinished nobody can say so yet: the yes is refused for now,
/// and the list says that there's one it can't read, never that none waits.
#[test]
fn a_file_that_doesnt_read_back_is_never_put() {
    let install = Install::new("flow-damaged");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    let key = id.trim_start_matches("file-");
    let library = &install.config.scheduler.library;
    let spoil = |entry: String| {
        let path = library.join(entry);
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bytes).unwrap();
    };
    spoil(format!("waiting-{key}-0"));
    assert_eq!(running.answers(&room, &id, true), said(DAMAGED));
    assert_eq!(running.waiting().len(), 1);
    std::fs::write(library.join(hatchling_vault::STORE_KEY_NEXT), b"").unwrap();
    spoil(format!("waiting-{key}"));
    for give in [true, false] {
        assert_eq!(running.answers(&room, &id, give), said(UNREAD));
    }
    let listed = running.ops().waits().list();
    let unread = UiActionResult::WaitingFiles {
        files: Vec::new(),
        unread: 1,
    };
    assert_eq!(listed, unread);
    assert_eq!((room.has(), install.activity()), (vec![], vec![]));
}

/// A store that can't be opened is never told as one where nothing waits.
#[test]
fn a_list_that_cant_be_read_says_so() {
    let install = Install::new("flow-unread");
    let running = install.start();
    std::fs::remove_dir_all(&install.config.scheduler.library).unwrap();
    std::fs::write(&install.config.scheduler.library, b"no directory").unwrap();
    assert_eq!(running.ops().waits().list(), said(UNREAD));
}

/// An answer starts no run, paused or not: a yes during a pause puts the file
/// in and says so, and what the next run is told waits for it.
#[test]
fn a_yes_during_a_pause_starts_no_run() {
    let install = Install::new("flow-pause");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    let by = PausedBy::Owner;
    let scheduler = &install.config.scheduler;
    crate::pause_ops::pause(scheduler, &install.key, Timestamp::now(), by).unwrap();
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert_eq!(room.has().len(), 1);
    assert!(
        running.hub.take().is_none(),
        "something for a run to answer"
    );
    assert_eq!(running.hub.waiting(), Vec::<String>::new());
    assert_eq!(running.hub.take_notes().len(), 1);
    assert!(crate::pause_ops::pause_here(scheduler, &install.key).is_some());
}

/// Nothing asked from outside uses the way a file in the inbox was allowed
/// before: an answer lets go of no note held that way, whose file would be in
/// the inbox already.
#[test]
fn an_answer_reaches_only_what_waits_outside_the_inbox() {
    let install = Install::new("flow-old-way");
    let (running, room) = (install.start(), Room::new());
    let id = format!("file-{:064x}", 9);
    let line = String::from("a line");
    running.hub.hold_note(id.clone(), placed_as(1), line);
    for of in [&id, &placed_as(1)] {
        for give in [true, false] {
            let answer = running.answers(&room, of, give);
            assert_eq!(answer, not(FileInRefusal::UnknownUpload));
        }
    }
    assert!(running.hub.take_notes().is_empty(), "a held note is told");
    // It's there still: nothing took it.
    assert!(running.hub.allow_note(&id));
}

/// Anyone but the owner is refused, whether a file waits or not, and it waits
/// on, untold.
#[test]
fn only_the_owner_answers_for_it_or_sees_that_it_waits() {
    let install = Install::new("flow-others");
    let (running, room) = (install.start(), Room::new());
    let id = running.keeps(&room);
    let ops = running.ops();
    let whole = held_grants(&install.config);
    assert!(whole.len() > 1, "no caller can hold a part of them");
    // Someone with none of the owner's grants, one with all but one of them,
    // for each, and one with only one.
    let mut others = vec![BTreeSet::new()];
    for grant in &whole {
        let mut most = whole.clone();
        most.remove(grant);
        others.extend([most, BTreeSet::from([grant.clone()])]);
    }
    for grants in others {
        let other = Caller::new(String::from("uid 1001"), grants);
        for action in [
            UiAction::ListWaiting {},
            UiAction::AnswerFile {
                upload_id: id.clone(),
                give: true,
            },
            UiAction::AnswerFile {
                upload_id: id.clone(),
                give: false,
            },
        ] {
            let refused = UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            };
            let (result, outcome) = ops.handle(&other, &action, &mut Replies::default());
            assert_eq!((result, outcome), (refused, ApiOutcome::Refused));
        }
    }
    assert_eq!(running.waiting().len(), 1);
    assert_eq!((running.told().len(), room.has()), (1, vec![]));
}

/// After a whole key change the file is given as it was checked.
#[test]
fn a_file_waits_through_a_key_change() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut install = Install::new("flow-rekey");
    let room = Room::new();
    let id = install.start().keeps(&room);
    let keys = install.config.vault.root.with_file_name("keys");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
    let stores = [(
        hatchling_vault::Store::LIBRARY,
        install.config.scheduler.library.clone(),
    )];
    let new = keys.join("new");
    crate::vault_ops::rekey_vault(&stores, &install.key, &new).unwrap();
    install.key = hatchling_vault::FileKey::new(new).load().unwrap();
    let running = install.start();
    assert_eq!(running.waiting().len(), 1);
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert_eq!(room.has(), [(placed_as(1), BYTES.to_vec())]);
    let waiting = WaitingFiles::of(&install.config, &install.key).unwrap();
    assert!(waiting.list().unwrap().files.is_empty());
}

/// A file is given in the main chat, and that chat's runs alone are told of
/// one: a side chat takes none, and its run is told of none that waits, or
/// that the owner said yes to.
#[test]
fn no_side_chats_run_is_told_of_it() {
    use hatchling_core::ui::{SideChatOp, SideChatResult};
    let install = Install::new("flow-side");
    let (running, room) = (install.start(), Room::new());
    let keys = crate::conversation_store::tests::running(&install.config, &install.key);
    let sides = SideChats::at_start(&install.config, &keys, &running.hub);
    let ops = running.ops().with_sides(Some(&sides));
    let grants = held_grants(&install.config);
    let owner = Caller::new(String::from("uid 1000"), grants);
    let does = |action| ops.handle(&owner, &action, &mut Replies::default()).0;
    let opened = does(UiAction::ManageChats {
        op: SideChatOp::Open {
            title: String::from("Mine"),
            memory: ChatMemory::Shared,
        },
    });
    let UiActionResult::Chats {
        outcome: SideChatResult::Opened { chat },
    } = opened
    else {
        unreachable!("{opened:?}")
    };
    let there = does(UiAction::BeginFileIn {
        chat_id: chat.chat_id.clone(),
        name: String::from(NAME),
        bytes: 1,
    });
    let reason = ActionRefusal::MainChatOnly;
    assert_eq!(there, UiActionResult::Refused { reason });
    let side = sides.get(&chat.chat_id).unwrap();
    let id = running.keeps(&room);
    assert_eq!(side.hub.take_notes(), []);
    assert_eq!(running.answers(&room, &id, true), answered(&id, true));
    assert_eq!(side.hub.take_notes(), []);
    assert_eq!(running.hub.take_notes().len(), 1);
}
