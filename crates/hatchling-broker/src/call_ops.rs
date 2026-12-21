//! A call, as the app asks for it (WO-049): started, kept going, hushed and
//! ended, by the connection it belongs to.
//!
//! One call is on at a time, whoever's it is. It ends with its connection, and
//! what the page is told of it goes there only. What was said in it becomes a
//! message by the same code as one that was typed, and gives no more say: an
//! approval is still asked for on the page.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hatchling_core::subagent::SubagentEvent;
use hatchling_core::ui::{
    CALL_SOUND_BYTES, CallOver, CallRefusal, CallUpdate, UiAction, UiActionResult,
};

use crate::call_line::{Came, Line, Listens, Speaks};
use crate::cell::{CellIds, cgroup_parent, env_value};
use crate::error::Error;
use crate::speaker_cell::Spoken;
use crate::speech_cell::{Heard, SpeechLauncher, models, speech_program};
use crate::speech_files::{MODELS, voices};

/// The voice that reads the answers when the page names none.
pub const DEFAULT_VOICE: &str = "harper";

/// The memory that has to be free for a call's two cells: 3 GiB. They need
/// about two and a half, and what's left keeps the computer out of its swap.
const ROOM: u64 = 3_221_225_472;

/// How often it's looked whether Hatchling is paused.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The broker's calls, if it was set up to speak.
static CALLS: OnceLock<Calls> = OnceLock::new();

/// A call's two cells.
pub struct Cells {
    /// The one that listens.
    pub listener: Box<dyn Listens>,
    /// The one that speaks.
    pub speaker: Box<dyn Speaks>,
}

impl std::fmt::Debug for Cells {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cells").finish_non_exhaustive()
    }
}

/// Where a call's cells come from: this computer, or a test.
pub trait MakesCells: Send + Sync {
    /// Whether the files of the voice are all here, by their sizes: root's own
    /// command checked what they hold as it put them where only root writes.
    fn has_voice(&self) -> bool;

    /// The memory free for them, in bytes, if it can be told.
    fn free(&self) -> Option<u64>;

    /// Starts them, the speaker in `voice`. Neither is ready yet.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log.
    fn start(&self, voice: &str) -> Result<Cells, String>;
}

impl MakesCells for SpeechLauncher {
    fn has_voice(&self) -> bool {
        crate::speech_files::all_there(models(), &MODELS)
    }

    fn free(&self) -> Option<u64> {
        crate::model_window::memory().map(|(free, _)| free)
    }

    fn start(&self, voice: &str) -> Result<Cells, String> {
        let id = |kind| crate::approval::random_hex(kind).map_err(|error| error.to_string());
        Ok(Cells {
            listener: Box::new(self.listen(&id("listener-")?)?),
            speaker: Box::new(self.speak(&id("speaker-")?, voice)?),
        })
    }
}

impl Listens for Box<dyn Listens> {
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        (**self).ready(wait)
    }

    fn hear(&mut self, sound: &[u8], over: &AtomicBool) -> Result<Option<Heard>, String> {
        (**self).hear(sound, over)
    }
}

impl Speaks for Box<dyn Speaks> {
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        (**self).ready(wait)
    }

    fn say(&mut self, answer: &str) -> Result<(), String> {
        (**self).say(answer)
    }

    fn stop(&mut self) -> Result<(), String> {
        (**self).stop()
    }

    fn next(&mut self) -> Result<Option<Spoken>, String> {
        (**self).next()
    }
}

/// The calls of one broker: where their cells come from, and whether one is on.
pub struct Calls {
    cells: Box<dyn MakesCells>,
    on: AtomicBool,
}

impl std::fmt::Debug for Calls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Calls")
            .field("on", &self.on)
            .finish_non_exhaustive()
    }
}

impl Calls {
    /// Calls on cells that `cells` makes.
    #[must_use]
    pub fn new(cells: Box<dyn MakesCells>) -> Self {
        Self {
            cells,
            on: AtomicBool::new(false),
        }
    }
}

/// The one call that's on. Dropped, another may start.
struct Only(&'static AtomicBool);

impl Only {
    /// None, if a call is on already.
    fn take(on: &'static AtomicBool) -> Option<Self> {
        (!on.swap(true, Ordering::AcqRel)).then(|| Self(on))
    }
}

impl Drop for Only {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Sets up the broker's calls from its environment, its cells started by
/// `spawner`. Called once, at startup. Says whether there can be calls.
///
/// # Errors
///
/// [`Error::InvalidConfig`]: a bad setting.
pub fn configure_from_env(spawner: PathBuf) -> Result<bool, Error> {
    let found = launcher(spawner, &|key| env_value(std::env::var(key)))?;
    Ok(found.is_some_and(|cells| CALLS.set(Calls::new(Box::new(cells))).is_ok()))
}

/// What starts a call's cells, by the settings `get` reads. None without a
/// speech program, and none where cells have no resource group
/// (`HATCHLING_CELL_CGROUP`): a speech cell is bounded as a whole or not
/// started, and Hatchling does without calls there.
fn launcher(
    spawner: PathBuf,
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<SpeechLauncher>, Error> {
    let Some(program) = speech_program(get)? else {
        return Ok(None);
    };
    let Some(cgroup) = cgroup_parent(&get)? else {
        tracing::warn!("no calls: a call's cells need a cgroup (HATCHLING_CELL_CGROUP isn't set)");
        return Ok(None);
    };
    let ids = CellIds::parse(get)?;
    let models = models().to_path_buf();
    Ok(Some(SpeechLauncher::new(
        spawner, program, models, ids, cgroup,
    )))
}

/// What a call needs of the chat it's in.
pub trait Chat {
    /// Whether Hatchling is paused.
    fn paused(&self) -> bool;

    /// The place of the chat's last event, if it has any.
    fn last(&self) -> Option<u64>;

    /// What came after the event at `mark` that isn't the owner's, and the
    /// place of the last one looked at.
    fn came(&self, mark: Option<u64>) -> (Option<u64>, Vec<Came>);

    /// Sends what the owner said, and says whether the chat took it.
    fn send(&mut self, words: &str) -> bool;
}

/// The call a connection has on.
struct On {
    id: String,
    line: Line<Box<dyn Speaks>>,
    /// The place of the next piece of sound.
    next: u32,
    /// The last of the chat's events that was looked at.
    mark: Option<u64>,
    began: Instant,
    /// When it was last looked whether Hatchling is paused.
    looked: Instant,
    // Dropped last: the cells have ended when another call may start.
    _only: Only,
}

/// One connection's call, if it has one on.
#[derive(Default)]
pub struct Calling {
    on: Option<On>,
    /// What the page is to be told, with the call's id.
    news: Vec<(String, CallUpdate)>,
    /// How long one that has ended was, until it's kept in Activity.
    lasted: Option<Duration>,
    /// Where its cells come from: the broker's own, unless a test gives them.
    calls: Option<&'static Calls>,
}

impl std::fmt::Debug for Calling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Calling")
            .field("on", &self.on.is_some())
            .finish_non_exhaustive()
    }
}

impl Calling {
    /// This, its cells made by `calls`: the broker's own, for none.
    #[must_use]
    pub const fn on(mut self, calls: Option<&'static Calls>) -> Self {
        self.calls = calls;
        self
    }

    /// Whether a call is on.
    #[must_use]
    pub const fn is_on(&self) -> bool {
        self.on.is_some()
    }

    /// What the page is to be told now, each with its call's id.
    pub fn take_news(&mut self) -> Vec<(String, CallUpdate)> {
        std::mem::take(&mut self.news)
    }

    /// What Activity is to keep of a call that has ended: how long it was,
    /// and nothing of what was said.
    pub fn take_ended(&mut self) -> Option<SubagentEvent> {
        self.lasted.take().map(|lasted| SubagentEvent::Called {
            seconds: lasted.as_secs(),
        })
    }

    /// Ends the call, the connection having ended.
    pub fn hang_up(&mut self, now: Instant) {
        self.end(CallOver::Ended, now);
    }

    /// Does `action`, the owner's, in `chat`. None, if this broker has no
    /// calls, or it isn't an action on one.
    pub fn act(
        &mut self,
        action: &UiAction,
        chat: &mut dyn Chat,
        now: Instant,
    ) -> Option<UiActionResult> {
        let done = if let UiAction::StartCall { voice, .. } = action {
            let calls = self.calls.or_else(|| CALLS.get())?;
            let voice = voice.as_deref().unwrap_or(DEFAULT_VOICE);
            let started = self.start(calls, voice, chat, now);
            started.map(|call_id| UiActionResult::CallStarted { call_id })
        } else if let UiAction::CallSound { call_id, seq, data } = action {
            self.sound(call_id, (*seq, data), chat, now)
                .map(|()| taken(call_id))
        } else if let UiAction::StopSpeaking { call_id } = action {
            self.hush(call_id, now).map(|()| taken(call_id))
        } else if let UiAction::EndCall { call_id } = action {
            self.of(call_id).map(|_| ()).map(|()| {
                self.end(CallOver::Ended, now);
                taken(call_id)
            })
        } else {
            return None;
        };
        Some(done.unwrap_or_else(|reason| UiActionResult::CallRefused { reason }))
    }

    /// Starts a call that's read out in `voice`, and gives back its id.
    fn start(
        &mut self,
        calls: &'static Calls,
        voice: &str,
        chat: &dyn Chat,
        now: Instant,
    ) -> Result<String, CallRefusal> {
        if !voices().any(|one| one == voice) {
            return Err(CallRefusal::UnknownVoice);
        }
        if chat.paused() {
            return Err(CallRefusal::Paused);
        }
        let only = Only::take(&calls.on).ok_or(CallRefusal::Busy)?;
        if !calls.cells.has_voice() {
            return Err(CallRefusal::NoVoice);
        }
        if calls.cells.free().is_some_and(|free| free < ROOM) {
            return Err(CallRefusal::NoRoom);
        }
        let failed = |why: String| {
            tracing::warn!(%why, "a call couldn't be started");
            CallRefusal::Failed
        };
        let id = crate::approval::random_hex("call-").map_err(|error| failed(error.to_string()))?;
        let Cells { listener, speaker } = calls.cells.start(voice).map_err(failed)?;
        let line = Line::new(listener, speaker, now).map_err(failed)?;
        self.on = Some(On {
            id: id.clone(),
            line,
            next: 0,
            mark: chat.last(),
            began: now,
            looked: now,
            _only: only,
        });
        Ok(id)
    }

    /// The next piece of the microphone's sound, with its place.
    fn sound(
        &mut self,
        call_id: &str,
        (seq, data): (u32, &str),
        chat: &mut dyn Chat,
        now: Instant,
    ) -> Result<(), CallRefusal> {
        use base64::Engine as _;
        let on = self.of(call_id)?;
        // Before anything that can refuse the piece.
        if now.saturating_duration_since(on.looked) >= LOOK_EVERY {
            on.looked = now;
            if chat.paused() {
                self.end(CallOver::Paused, now);
                return Ok(());
            }
        }
        let due = on.next;
        on.next = due.max(seq.saturating_add(1));
        let sound = base64::engine::general_purpose::STANDARD.decode(data);
        let most = usize::try_from(CALL_SOUND_BYTES).unwrap_or(usize::MAX);
        let sound = sound
            .ok()
            .filter(|sound| seq == due && sound.len() <= most)
            .ok_or(CallRefusal::OutOfStep)?;
        let (mark, came) = chat.came(on.mark);
        on.mark = mark;
        let updates = on
            .line
            .sound(&sound, came, now, &mut |words| chat.send(words));
        self.tell(updates, now);
        Ok(())
    }

    /// Reads no more of any answer out.
    fn hush(&mut self, call_id: &str, now: Instant) -> Result<(), CallRefusal> {
        let updates = self.of(call_id)?.line.hush(now);
        self.tell(updates, now);
        Ok(())
    }

    /// The call that's on, if it's `call_id`.
    fn of(&mut self, call_id: &str) -> Result<&mut On, CallRefusal> {
        self.on
            .as_mut()
            .filter(|on| on.id == call_id)
            .ok_or(CallRefusal::UnknownCall)
    }

    fn end(&mut self, why: CallOver, now: Instant) {
        if let Some(on) = &mut self.on {
            let updates = on.line.end_for(why);
            self.tell(updates, now);
        }
    }

    /// Keeps `updates` for the page, and lets go of a call that's over.
    fn tell(&mut self, updates: Vec<CallUpdate>, now: Instant) {
        let Some(on) = &self.on else {
            return;
        };
        self.news
            .extend(updates.into_iter().map(|update| (on.id.clone(), update)));
        if on.line.over() {
            self.lasted = Some(now.saturating_duration_since(on.began));
            self.on = None;
        }
    }
}

fn taken(call_id: &str) -> UiActionResult {
    UiActionResult::CallTaken {
        call_id: call_id.to_owned(),
    }
}

#[cfg(test)]
#[path = "call_ops_tests.rs"]
mod tests;
