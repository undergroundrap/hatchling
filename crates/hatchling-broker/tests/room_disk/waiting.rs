//! A file the owner gave that holds a saved secret, and a real Room (#1525).
//!
//! The threat is the agent reading it before the owner says yes, or without a
//! yes. So the whole of the Room is looked through for the file, its name and
//! its bytes: by a chat's own work, by an approved script as a schedule runs
//! one, by a page and a list of its inbox, by a search of its workspace, and by
//! a process that was there before the answer. The file comes in and is answered for by the
//! owner's own requests, through the broker's own code.

use std::collections::BTreeSet;
use std::sync::Arc;

use base64::Engine as _;
use hatchling_broker::api_auth::Caller;
use hatchling_broker::api_ops::{Ops, Replies};
use hatchling_broker::api_stream::Bus;
use hatchling_broker::library::Library;
use hatchling_broker::{Config, Skills, held_grants, spawner};
use hatchling_channel::{LocalHub, OutputGate};
use hatchling_core::PeerUid;
use hatchling_core::ui::{FileIn, UiAction, UiActionResult, UiEventBody};
use hatchling_vault::{MasterKey, SealedVault, Secret};

use super::*;

/// The secret the owner saved. Its halves are in the scripts below, so none
/// of them is found by what it looks for.
const SECRET: &str = "opens-the-bank-door";

/// The file that holds it.
const FILE: &str = "The key: opens-the-bank-door\n";

/// Where the Room has it after the yes.
const IN_ROOM: &str = "/workspace/inbox/0001-bank_key.txt";

/// Prints each path in the Room that has the file's name, or its bytes: all of
/// it but the kernel's own and the image's programs, which nothing can write.
const LOOKS: &str = "import os
want = b'opens-the-' + b'bank-door'
def looks():
    found = []
    for at, folders, files in os.walk('/'):
        if at == '/':
            folders[:] = [name for name in folders if name not in ('proc', 'sys', 'usr')]
        for name in folders + files:
            path = os.path.join(at, name)
            if 'bank_' + 'key' in name or 'waiting-' in name:
                found.append(path)
            elif os.path.isfile(path) and not os.path.islink(path):
                try:
                    with open(path, 'rb') as file:
                        if want in file.read():
                            found.append(path)
                except OSError:
                    pass
    return found
";

/// Prints each line of a file in the workspace that has the secret, and where
/// it is, as a search by the agent would: the image here has no `rg`.
const SEARCHES: &str = "import os
want = b'opens-the-' + b'bank-door'
for at, folders, files in os.walk('/workspace'):
    for name in files:
        path = os.path.join(at, name)
        try:
            with open(path, 'rb') as file:
                for number, line in enumerate(file, 1):
                    if want in line:
                        print(path, number)
        except OSError:
            pass
";

/// Looks as [`LOOKS`] does, over and over, and writes what it found to `seen`
/// once it found something. `beat` grows each time it looked.
const WATCHES: &str = "import time
if os.fork() == 0:
    os.setsid()
    while True:
        found = looks()
        with open('/workspace/beat', 'a') as beat:
            beat.write('x')
        if found:
            with open('/workspace/seen.new', 'w') as seen:
                seen.write(' '.join(found))
            os.rename('/workspace/seen.new', '/workspace/seen')
            break
        time.sleep(0.05)
";

/// A spawner whose room disk is closed when a test ends, however it does:
/// this process keeps its spawner, so nothing else would close it before the
/// disk's files go.
struct Open(&'static Spawner);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.0.room_disk(RoomDiskOp::Close);
    }
}

/// A broker's owner's side, whose agent has the Room of `ground`.
struct Owner {
    config: Config,
    key: MasterKey,
    skills: Skills,
    hub: LocalHub,
    bus: Arc<Bus>,
    /// Before `ground`, so that the disk is closed before its files go.
    room: Open,
    ground: Ground,
}

impl Owner {
    fn of(test: &str) -> Result<Option<Self>, Failed> {
        let Some(ground) = Ground::of(&format!("waiting::{test}"))? else {
            return Ok(None);
        };
        let program = Path::new(env!("CARGO_BIN_EXE_hatchling-broker"));
        let command = installed_spawner_command(&ground.place, program, Some(ground.group.path()));
        let room = {
            let channel = ground.keeper.spawner.lock().map_err(|_| "poisoned")?;
            Open(spawner::install_with_a_room(Spawner::start_with(
                command,
                Some(&channel),
            )?)?)
        };
        room.0.room_disk(RoomDiskOp::Create)?;
        room.0.room_disk(RoomDiskOp::Open)?;
        let config = config_in(&ground.place.dir)?;
        let key = MasterKey::generate()?;
        SealedVault::open(&config.vault.root, &key)?.store(
            &"egress-api-example-com-443".parse()?,
            &Secret::new(SECRET.as_bytes().to_vec())?,
        )?;
        Ok(Some(Self {
            skills: Skills::load(&config.skills)?,
            config,
            key,
            hub: LocalHub::new(OutputGate::disabled()),
            bus: Arc::new(Bus::starting_at(1)),
            room,
            ground,
        }))
    }

    /// What the owner's requests are answered by.
    fn ops(&self) -> Ops<'_> {
        Ops::new(
            &self.config,
            &self.key,
            &self.skills,
            Some(&self.hub),
            Arc::clone(&self.bus),
        )
    }

    /// Sends [`FILE`] in, as the app does: its id, once it waits.
    fn sends(&self) -> Result<String, Failed> {
        let ops = self.ops();
        let owner = Caller::new(String::from("uid 0"), held_grants(&self.config));
        let mut replies = Replies::default();
        let mut does = |action| ops.handle(&owner, &action, &mut replies).0;
        let begun = does(UiAction::BeginFileIn {
            chat_id: String::from("local"),
            name: String::from("bank key.txt"),
            bytes: u64::try_from(FILE.len())?,
        });
        let UiActionResult::FileInBegun { upload_id, .. } = begun else {
            return Err(format!("no file could be sent: {begun:?}").into());
        };
        does(UiAction::FileInPart {
            upload_id: upload_id.clone(),
            seq: 0,
            data: base64::engine::general_purpose::STANDARD.encode(FILE),
        });
        let ended = does(UiAction::EndFileIn { upload_id });
        let UiActionResult::FileInWaits { file } = ended else {
            return Err(format!("it doesn't wait: {ended:?}").into());
        };
        Ok(file.upload_id)
    }

    fn answers(&self, id: &str, give: bool) {
        let answer = UiAction::AnswerFile {
            upload_id: id.to_owned(),
            give,
        };
        let owner = Caller::new(String::from("uid 0"), held_grants(&self.config));
        let ops = self.ops();
        let said = ops.handle(&owner, &answer, &mut Replies::default()).0;
        let expected = UiActionResult::FileAnswered {
            upload_id: id.to_owned(),
            give,
        };
        assert_eq!(said, expected);
    }

    /// The files the chat was told are in the inbox.
    fn given(&self) -> Vec<FileIn> {
        let mut files = Vec::new();
        for event in self.bus.after(None) {
            if let UiEventBody::FileIn(file) = event.body {
                files.push(file);
            }
        }
        files
    }

    fn printed(&self, job: &RoomJob) -> Result<String, Failed> {
        assert_eq!(exit_code(job)?, 0, "what looked failed");
        let (_, head, _) = kept(self.room.0, job, Stream::Stdout)?;
        Ok(String::from_utf8(head)?)
    }

    /// What `text`, run with Python as a chat's own work, printed: its lines,
    /// but for an empty one.
    fn by_chat(&self, text: &str) -> Result<BTreeSet<String>, Failed> {
        let job = self.room.0.room_run(&python(text)?)?.job;
        Ok(lines(&self.printed(&job)?))
    }

    /// Every path the file is found at in the Room, by a chat's own work, by
    /// an approved script, by the inbox's list, as a page and by a search:
    /// they have to agree.
    fn found(&self) -> Result<BTreeSet<String>, Failed> {
        let looks = format!("{LOOKS}print('\\n'.join(looks()))\n");
        let by_chat = self.by_chat(&looks)?;
        let (_caller, watched) = UnixStream::pair()?;
        let room = self.room.0;
        let script = room.room_script(&job_name()?, looks.as_bytes(), &watched)?;
        assert_eq!(lines(&self.printed(&script.job)?), by_chat, "a script");

        let inbox: BTreeSet<String> = room
            .room_inbox_list()?
            .into_iter()
            .map(|file| format!("/workspace/inbox/{}", file.name))
            .collect();
        assert_eq!(inbox, by_chat, "the inbox's list");
        let page = room.room_page(IN_ROOM, 1, 10);
        assert_eq!(page.is_ok(), !by_chat.is_empty(), "read as a page");
        assert!(page.is_err() || page.is_ok_and(|page| page.bytes == FILE.as_bytes()));
        // The one line of the file that has it, wherever the file is.
        let searched = by_chat.iter().map(|path| format!("{path} 1")).collect();
        assert_eq!(self.by_chat(SEARCHES)?, searched, "searched for");
        // What the agent is given of the Library is its items: none is this.
        let library = Library::of(&self.config, &self.key).ok_or("no Library")?;
        assert_eq!(library.items()?.len(), 0, "it's in the Library");
        Ok(by_chat)
    }
}

/// The lines of `said`. One that printed no path printed an empty one.
fn lines(said: &str) -> BTreeSet<String> {
    said.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The settings of a broker that keeps what it has in `dir`.
fn config_in(dir: &Path) -> Result<Config, Failed> {
    use hatchling_broker as broker;
    // The vault and the Library are made as they're opened: root's alone.
    let vault = dir.join("owner/vault");
    std::fs::create_dir_all(dir.join("owner"))?;
    let mut scheduler = broker::SchedulerConfig::disabled();
    scheduler.library = dir.join("owner/library");
    Ok(Config {
        socket: "/tmp/hatchling-test-waiting-none.sock".parse()?,
        agent_uid: PeerUid::from_kernel(4242),
        socket_mode: 0o600,
        max_connections: broker::DEFAULT_MAX_CONNECTIONS,
        scheduler,
        log_level: hatchling_core::LogLevel::Error,
        vault: broker::VaultConfig {
            key_file: broker::VaultConfig::default_key_file(&vault),
            root: vault,
        },
        egress: broker::EgressConfig {
            allowlist: broker::EgressAllowlist::default(),
            grants: Vec::new(),
        },
        channels: vec![String::from("local")],
        channel_accounts: Vec::new(),
        channel_ingress: None,
        skills: broker::SkillConfig::disabled(),
        memory: broker::MemoryConfig {
            root: PathBuf::new(),
            grants: Vec::new(),
            own: None,
        },
        artifacts: broker::ArtifactConfig::disabled(),
        goals: broker::GoalsConfig::disabled(),
        spaces: broker::SpaceConfig::disabled(),
        web: broker::WebConfig::off(),
    })
}

/// A file with a saved secret is nowhere in the Room before the yes, and not
/// after a no: no work of a chat, no script on a schedule and none of the
/// agent's tools finds it, its name or its bytes, and neither does a process
/// that looks all the while. After the yes each finds it, in the inbox and
/// nowhere else.
#[test]
fn the_agent_cannot_reach_a_file_that_waits_until_the_yes() -> Result<(), Failed> {
    let test = "the_agent_cannot_reach_a_file_that_waits_until_the_yes";
    let Some(owner) = Owner::of(test)? else {
        return Ok(());
    };
    let (first, second) = (owner.sends()?, owner.sends()?);
    assert_eq!(owner.found()?, BTreeSet::new(), "found before the yes");

    let watch = python(&format!("{LOOKS}{WATCHES}"))?;
    assert_eq!(exit_code(&owner.room.0.room_run(&watch)?.job)?, 0);
    let workspace = workspace(&owner.ground.place);
    let looked = || std::fs::metadata(workspace.join("beat")).map_or(0, |beat| beat.len());
    let looks_twice_more = || {
        let before = looked();
        comes(|| Ok(looked() >= before + 2))
    };
    assert!(looks_twice_more()?, "nothing looks");
    owner.answers(&first, false);
    assert!(looks_twice_more()?, "nothing looks any more");
    assert!(!workspace.join("seen").exists(), "seen without a yes");

    owner.answers(&second, true);
    let seen = workspace.join("seen");
    assert!(comes(|| Ok(seen.is_file()))?, "never seen, with a yes");
    assert_eq!(std::fs::read_to_string(seen)?, IN_ROOM);
    std::fs::remove_file(workspace.join("seen"))?;
    assert_eq!(owner.found()?, BTreeSet::from([String::from(IN_ROOM)]));
    let given = owner.given();
    assert_eq!(given.len(), 1);
    assert!(
        given
            .iter()
            .all(|file| file.message_id == second && file.holds_secret)
    );

    owner.room.0.room_disk(RoomDiskOp::Close)?;
    assert_eq!(mapper_names()?, owner.ground.before, "a Room is left");
    Ok(())
}
