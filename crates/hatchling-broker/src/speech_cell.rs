//! The cell that hears the owner (WO-049): a call's recordings go in, and the
//! words in them come out.
//!
//! The program is Hatchling's own (`hatchling-speech`), and its model is one
//! this program pins ([`crate::speech_files`]). What it works on isn't: a
//! recording is whatever was said near a microphone, and turning it into words
//! is a lot of arithmetic on it. So it's taken as something a crafted sound may
//! one day take over, and has nothing to take:
//!
//! - no network, no broker, no vault, no other program and no folder it can
//!   write: its input, its output and its models, read-only;
//! - a filter of its own ([`hatchling_isolation::Filter::Speech`]): no call that
//!   opens a socket or uses one, and none that starts a process, though it may
//!   start threads;
//! - memory, threads and processors of its own, and it isn't started without
//!   the group that holds it to them;
//! - the spawner starts only the program the settings name, on the folder
//!   `hatchling-broker voice on` fills, whatever the broker asks for.
//!
//! What it says back is outside text. So much sound can only hold so many
//! words, and more than that ends it; so does anything that isn't text, and
//! characters nobody would see are dropped. One that was taken over could still
//! put words in the owner's mouth. They're shown as they were heard, and no
//! words, spoken or typed, approve anything.
//!
//! The same program speaks, in a cell of its own ([`crate::speaker_cell`]).
//!
//! It takes a while to start, so it stays up between recordings. Any cell ends
//! after an hour, and a call before its cells do.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use hatchling_core::LogLevel;
use hatchling_core::ui::operator::CellKind;

use crate::browser_cell::Helper;
use crate::memory_kills::MemoryKills;
use crate::run_launcher::{BROKER_PID_ENV, take_spec, watch_broker};
use crate::skill_run::RunDir;
use crate::spawner::{HelperKind, Input, start_helper};
use crate::speaker_cell::SpeakerCell;
use crate::speech_wire::{HEARD, MOST, SECOND, UNHEARD, most_said, read, write};
use crate::{CellConfig, CellIds, CellLimits, Error, SpeechPart, environment as env, spawn_cell};

/// The broker subcommand the speech cell's helper runs as.
pub const SPEECH_CELL_SUBCOMMAND: &str = "speech-cell";

/// A speech cell's memory, as a whole, in bytes: 2.5 GiB. The listener was
/// seen to hold 1.7 at most, as its model is made ready.
pub const SPEECH_MEMORY: u64 = 2_684_354_560;

/// The same for one that speaks: 1 GiB. It was seen to hold 290 MB at most.
pub const SPEAKER_MEMORY: u64 = 1_073_741_824;

/// Its threads: the listener works on eight at most.
pub const SPEECH_TASKS: u64 = 32;

/// Its files open at once.
const SPEECH_FILES: u64 = 64;

/// The most processors it's given, whatever the machine has.
const MOST_PROCESSORS: usize = 8;

/// The most one that speaks is. More make it no quicker.
const SPEAKER_PROCESSORS: usize = 4;

/// The least time it has to hear a recording in. A longer one has twice its
/// own length more.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// How often it's looked whether an answer is still wanted.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The speech program `get` names, if it names one. A setting left empty
/// names none: it's how an owner keeps calls off.
///
/// # Errors
///
/// [`Error::InvalidConfig`] for a path that isn't absolute.
pub fn speech_program(get: impl Fn(&str) -> Option<String>) -> Result<Option<PathBuf>, Error> {
    let key = env::HATCHLING_SPEECH.name;
    let named = get(key).unwrap_or_default();
    if named.trim().is_empty() {
        return Ok(None);
    }
    let program = PathBuf::from(named.trim());
    if program.is_absolute() {
        Ok(Some(program))
    } else {
        Err(Error::InvalidConfig {
            key,
            reason: String::from("isn't an absolute path"),
        })
    }
}

/// The limits of a speech cell with this `part`.
///
/// They're its own memory, threads and files, and half of this machine's
/// processors, of which the program makes a thread each. The rest of the
/// machine is in use during a call.
#[must_use]
pub fn speech_limits(part: &SpeechPart) -> CellLimits {
    let processors = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    limits_on(processors, part.voice.is_some())
}

/// [`speech_limits`], on a machine with so many `processors`.
fn limits_on(processors: usize, speaks: bool) -> CellLimits {
    let (memory, most) = if speaks {
        (SPEAKER_MEMORY, SPEAKER_PROCESSORS)
    } else {
        (SPEECH_MEMORY, MOST_PROCESSORS)
    };
    let half = processors.div_ceil(2).clamp(1, most);
    CellLimits {
        processes: Some(SPEECH_TASKS),
        memory: Some(memory),
        open_files: Some(SPEECH_FILES),
        cpu_millis: u64::try_from(half)
            .ok()
            .map(|half| half.saturating_mul(1000)),
        ..CellLimits::default()
    }
}

/// What speech cells start from.
#[derive(Debug, Clone)]
pub struct SpeechLauncher {
    spawner: PathBuf,
    program: PathBuf,
    models: PathBuf,
    ids: CellIds,
    cgroup: PathBuf,
}

impl SpeechLauncher {
    /// Starts `spawner` (the broker's own binary) as each cell's helper, for
    /// the speech `program` on the models in `models`, on the ids `ids`, in a
    /// group of its own under the delegated `cgroup`.
    #[must_use]
    pub const fn new(
        spawner: PathBuf,
        program: PathBuf,
        models: PathBuf,
        ids: CellIds,
        cgroup: PathBuf,
    ) -> Self {
        Self {
            spawner,
            program,
            models,
            ids,
            cgroup,
        }
    }

    /// Whether the models are all here, by their sizes: root's own command
    /// checked what they hold as it put them where only root writes.
    #[must_use]
    pub fn has_models(&self) -> bool {
        crate::speech_files::all_there(&self.models, &crate::speech_files::MODELS)
    }

    /// Starts a cell, `cell_id`, that listens. It isn't ready yet
    /// ([`ListenerCell::ready`]).
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log: the cell couldn't be made or started.
    pub fn listen(&self, cell_id: &str) -> Result<ListenerCell, String> {
        let (to, from, held) = self.start(cell_id, None)?;
        Ok(ListenerCell {
            talk: Talk::over(to, from),
            held,
        })
    }

    /// Starts one that speaks in `voice`, one of
    /// [`crate::speech_files::voices`]. It isn't ready yet
    /// ([`SpeakerCell::ready`]).
    ///
    /// # Errors
    ///
    /// As [`SpeechLauncher::listen`].
    pub fn speak(&self, cell_id: &str, voice: &str) -> Result<SpeakerCell, String> {
        let (to, from, held) = self.start(cell_id, Some(voice))?;
        Ok(SpeakerCell::over_in(to, from, held))
    }

    /// The cell's input, its output and the rest of it.
    fn start(&self, cell_id: &str, voice: Option<&str>) -> Result<(File, File, Held), String> {
        let part = SpeechPart {
            models: self.models.clone(),
            voice: voice.map(String::from),
        };
        let config = CellConfig::speech(
            cell_id,
            self.ids,
            self.program.clone(),
            part,
            self.cgroup.clone(),
        )
        .map_err(|error| error.to_string())?;
        let kind = if voice.is_some() {
            CellKind::Speaking
        } else {
            CellKind::Listening
        };
        let running = crate::machine::Running::start(cell_id, kind, &config.limits);
        let kills = MemoryKills::now(Some(self.cgroup.clone()));
        let (config, group) = config
            .supervised_cgroup()
            .map_err(|error| error.to_string())?;
        let spec = serde_json::to_string(&config)
            .map_err(|error| format!("cannot encode the cell spec: {error}"))?;
        let run_dir = RunDir::create()?;
        let started = start_helper(
            &self.spawner,
            HelperKind::SpeechCell,
            &spec,
            run_dir.path(),
            Input::Piped,
            true,
        )?;
        let helper = Helper::of(started.process, started.stderr);
        let (Some(to), Some(from)) = (started.stdin, started.stdout) else {
            return Err(helper.failed("the speech cell came without its input or output"));
        };
        let held = Held {
            kills: kills.of_cell(helper.group(group.as_ref())),
            helper,
            _group: group,
            _running: running,
            _run_dir: run_dir,
        };
        Ok((to, from, held))
    }
}

/// A running speech cell, but for what's said to it. Dropped, it ends: its
/// helper is killed, with the cell; then its group and run directory are
/// removed.
pub(crate) struct Held {
    // Dropped in this order.
    kills: MemoryKills,
    helper: Helper,
    _group: Option<hatchling_sys::cgroup::CellCgroup>,
    _running: crate::machine::Running,
    _run_dir: RunDir,
}

impl Held {
    /// It did what it was asked: what was stopped for want of memory before now
    /// was another cell's.
    pub(crate) fn lives(&mut self) {
        self.kills.again();
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.helper.has_ended()
    }

    /// `why`, for the broker's log, and what the cell said. One that `may_know`
    /// what the owner or the agent said isn't quoted: its words could be
    /// theirs. It's stopped: it may still be at work on what it was asked.
    pub(crate) fn ended(&mut self, why: String, may_know: bool) -> String {
        // It ended, or is about to: its group may be gone with it.
        let why = if self.kills.more_of_its_own(true) {
            format!("{why}: it ran out of memory")
        } else {
            why
        };
        let why = if may_know {
            why
        } else {
            self.helper.ended_saying(&why)
        };
        self.helper.stop();
        why
    }
}

/// What was heard in a recording. The words are the owner's own, and the broker
/// puts them in no log: not even this, written out, has them.
#[derive(Clone, PartialEq, Eq)]
pub enum Heard {
    /// These words: none, if nothing was said.
    Words(String),
    /// It couldn't be heard, and why.
    Not(String),
}

impl std::fmt::Debug for Heard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Words(words) => write!(f, "Words({} bytes)", words.len()),
            Self::Not(why) => write!(f, "Not({why:?})"),
        }
    }
}

/// A running listener, as the broker holds it. Dropped, it ends, and all that
/// was its own is removed.
pub struct ListenerCell {
    // Dropped in this order.
    talk: Talk,
    held: Held,
}

impl std::fmt::Debug for ListenerCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListenerCell")
            .field("ready", &self.talk.ready)
            .field("over", &self.talk.over)
            .finish_non_exhaustive()
    }
}

impl ListenerCell {
    /// Whether it's ready to hear, waiting up to `wait` for it to be.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log: it ended first, and hears nothing.
    pub fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        if self.talk.ready && self.held.has_ended() {
            self.talk.over = true;
        }
        let ready = self.talk.ready(wait);
        if ready.is_ok() {
            self.held.lives();
        }
        ready.map_err(|why| self.ended(why))
    }

    /// What's heard in `sound`: 16-bit samples, 16,000 a second, a minute at
    /// most.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log. After most of them the cell is over,
    /// and hears no more ([`ListenerCell::over`]): an answer that came late
    /// would be taken for the next recording's.
    pub fn hear(&mut self, sound: &[u8]) -> Result<Heard, String> {
        self.hear_until(sound, &AtomicBool::new(false))
            .and_then(whole)
    }

    /// As [`ListenerCell::hear`], unless it's `over` first: then there's no
    /// answer, and the cell hears no more.
    ///
    /// # Errors
    ///
    /// As [`ListenerCell::hear`].
    pub fn hear_until(&mut self, sound: &[u8], over: &AtomicBool) -> Result<Option<Heard>, String> {
        let heard = self.talk.hear_until(sound, ANSWER_WITHIN, over);
        if heard.is_ok() {
            self.held.lives();
        }
        heard.map_err(|why| self.ended(why))
    }

    /// Whether it hears no more. It may have ended since it was last asked
    /// anything: its hour was up, or it was stopped.
    #[must_use]
    pub fn over(&self) -> bool {
        self.talk.over || self.held.has_ended()
    }

    /// `why`, and what the cell said if that ended it.
    fn ended(&mut self, why: String) -> String {
        if self.talk.over {
            self.held.ended(why, self.talk.ready)
        } else {
            why
        }
    }
}

/// One recording and its answer at a time, over the cell's input and output.
struct Talk {
    asks: mpsc::Sender<Vec<u8>>,
    answers: mpsc::Receiver<Result<Vec<u8>, String>>,
    ready: bool,
    over: bool,
}

impl Talk {
    /// Over `to` and `from`, which a thread of its own holds: either can be
    /// waited on for good, and the broker isn't to be. It ends when the cell
    /// does, or when this is dropped and it next has something to say.
    fn over(mut to: File, mut from: File) -> Self {
        let (asks, asked) = mpsc::channel::<Vec<u8>>();
        let (answer, answers) = mpsc::channel();
        std::thread::spawn(move || {
            let mut said = next(&mut from, 0, "listener");
            loop {
                let over = said.is_err();
                if answer.send(said).is_err() || over {
                    return;
                }
                let Ok(sound) = asked.recv() else {
                    return;
                };
                said = write(&mut to, &sound)
                    .map_err(|error| format!("the listener took no recording: {error}"))
                    .and_then(|()| next(&mut from, most_said(sound.len()), "listener"));
            }
        });
        Self {
            asks,
            answers,
            ready: false,
            over: false,
        }
    }

    /// As [`ListenerCell::ready`].
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        if self.ready && !self.over {
            return Ok(true);
        }
        self.ready = self.answer(wait)?.is_some();
        Ok(self.ready)
    }

    /// As [`ListenerCell::hear_until`], with `wait` the least time it has.
    fn hear_until(
        &mut self,
        sound: &[u8],
        wait: Duration,
        over: &AtomicBool,
    ) -> Result<Option<Heard>, String> {
        if !self.ready && !self.over {
            return Err(String::from("the listener isn't ready yet"));
        }
        if sound.is_empty() || sound.len() > MOST || sound.len() % 2 != 0 {
            return Err(format!("{} bytes isn't a recording", sound.len()));
        }
        // It has gone if this fails, and the answer says so.
        let _ = self.asks.send(sound.to_vec());
        let wait = wait.saturating_add(length(sound.len()).saturating_mul(2));
        let asked = Instant::now();
        let said = loop {
            if over.load(Ordering::Relaxed) {
                self.over = true;
                return Ok(None);
            }
            let left = wait.saturating_sub(asked.elapsed());
            if let Some(said) = self.answer(left.min(LOOK_EVERY))? {
                break Ok(said);
            }
            if left.is_zero() {
                break Err(format!(
                    "the listener didn't answer in {} s",
                    wait.as_secs()
                ));
            }
        };
        let heard = said.and_then(|said| heard(&said));
        self.over = heard.is_err();
        heard.map(Some)
    }

    /// The next answer, waiting up to `wait` for it. None, if it hasn't come.
    fn answer(&mut self, wait: Duration) -> Result<Option<Vec<u8>>, String> {
        let gone = || String::from("the listener has ended");
        let answer = if self.over {
            Err(gone())
        } else {
            match self.answers.recv_timeout(wait) {
                Ok(said) => said.map(Some),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(gone()),
            }
        };
        self.over = answer.is_err();
        answer
    }
}

/// The answer to a recording that nobody stopped waiting for.
fn whole(heard: Option<Heard>) -> Result<Heard, String> {
    heard.ok_or_else(|| String::from("the listener's answer wasn't waited for"))
}

/// The next piece the cell says, of `most` bytes at most. `who` it is, for why
/// there's none.
pub(crate) fn next(from: &mut File, most: usize, who: &str) -> Result<Vec<u8>, String> {
    read(from, most)
        .map_err(|error| format!("what the {who} said: {error}"))?
        .ok_or_else(|| format!("the {who} ended"))
}

/// How long `bytes` of sound last.
fn length(bytes: usize) -> Duration {
    Duration::from_secs(u64::try_from(bytes.div_ceil(SECOND)).unwrap_or(u64::MAX))
}

/// What the cell `said` of a recording: text on one line, without characters
/// nobody would see.
fn heard(said: &[u8]) -> Result<Heard, String> {
    let Some((start, text)) = said.split_first() else {
        return Err(String::from("the listener's answer is empty"));
    };
    let text = std::str::from_utf8(text)
        .map_err(|_| String::from("the listener's answer isn't text"))
        .map(hatchling_memory::recall_index::one_line)?;
    match *start {
        HEARD => Ok(Heard::Words(text)),
        UNHEARD => Ok(Heard::Not(text)),
        _ => Err(String::from("the listener's answer is of no kind known")),
    }
}

/// The helper: `hatchling-broker speech-cell <spec-file>`.
///
/// Spawns the speech cell the spec describes, which takes its input and output
/// from this process, waits for it, and exits with its code. Runs in a fresh
/// process, before any thread exists, which is what makes the fork inside
/// [`spawn_cell`] sound. Refuses a spec that isn't a speech cell.
#[must_use]
pub fn speech_cell_main(spec: Option<&str>) -> ExitCode {
    match run_helper(spec) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "hatchling-broker speech-cell: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_helper(spec: Option<&str>) -> Result<i32, Error> {
    let spec = take_spec(spec, SPEECH_CELL_SUBCOMMAND)?;
    let config: CellConfig = serde_json::from_str(&spec).map_err(|err| Error::Usage {
        reason: format!("speech-cell spec is not a cell config: {err}"),
    })?;
    if !HelperKind::SpeechCell.starts(&config) {
        return Err(Error::Usage {
            reason: String::from("speech-cell spawns speech cells only"),
        });
    }
    let watch = watch_broker(std::env::var_os(BROKER_PID_ENV))?;
    let cell = spawn_cell(&config, LogLevel::Error)?;
    watch.exit_with_parent(1);
    Ok(cell.wait_exit()?.code)
}

/// Where the models are in an install: the folder `voice on` fills.
#[must_use]
pub fn models() -> &'static Path {
    Path::new(crate::speech_files::SPEECH_DIR)
}

#[cfg(test)]
#[path = "speech_cell_tests.rs"]
mod tests;
