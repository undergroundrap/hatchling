//! The owner's view of the agent's browser (WO-029, part 4): what the
//! broker tells the owner's app about each browser, and the owner's stop.
//!
//! A browser cell is one session in the app's browser view (WO-021), by its
//! cell id. As the agent drives it, the broker publishes on the app's
//! stream: the session (its site, where it stands, the step it's on), each
//! action in the owner's words, for the action log, and a frame of the
//! page after each one, a picture checked to be a JPEG. Everything that
//! came from the page is untrusted text, and the app shows it as such.
//! Nothing is published that the stream couldn't carry in one frame: an
//! event too big would end the app's stream, and stay to end it again.
//!
//! The owner can stop a browser, whoever drives it. Its sites are sealed
//! at once ([`Sites::seal`]): every one revoked, every tunnel closed, and
//! none granted again, so it reaches nothing more even while the agent's
//! op is in flight. The agent's next op closes it, and the agent is told
//! the owner stopped it.
//!
//! The owner can take control, and hand it back. Control moves only as
//! [`Control::after`] allows, the table the app applies too, and each move
//! is published as its handoff:
//!
//! - **Taking it**, only from the agent: `Takeover`, then `Granted` once
//!   no op of the agent's is in flight, at once or when the op ends. The
//!   agent's ops are refused while the owner drives or control changes
//!   hands.
//! - **Handing it back**, only from the latest frame the owner saw:
//!   `HandBack`, then `Resumed` once the agent has looked at the page
//!   afresh, with the frame it took. Its next op isn't done: it's told the
//!   page changed under it, and given the page as it is now.
//!
//! While the owner drives, their own input reaches the browser: a click at
//! a point of the page, text typed or a key pressed where its focus is, or
//! a scroll. Each is shown in the action log in their words, never the
//! text typed, and a frame of the page after it follows. The board and the
//! agent's session share the browser ([`Driven`]); only whoever has
//! control sends it anything. Frames are numbered here, for both.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hatchling_core::browser::{
    BrowserCommand, BrowserFailure, BrowserReply, MAX_CODE_CHARS, MAX_FRAME_JPEG_BASE64,
    MAX_TYPED_CHARS, OwnerInput, VIEWPORT,
};
use hatchling_core::ui::{
    Actor, BrowserAction, BrowserFrame, BrowserSession, CodeRefusal, CodeState, Concealed, Control,
    ControlRefusal, Handoff,
};
use hatchling_core::ui::{ImageType, InlineImage, UiEvent, UiEventBody, UiResponse};
use hatchling_scheduler::Timestamp;

use crate::Config;
use crate::api_stream::Bus;
use crate::browser_ops::Driven;
use crate::browser_proxy::Sites;

/// The boards, by the vault root of the broker each belongs to.
static BOARDS: Mutex<BTreeMap<String, Arc<BrowserBoard>>> = Mutex::new(BTreeMap::new());

/// The browser board of the broker `config` configures.
#[must_use]
pub fn board(config: &Config) -> Arc<BrowserBoard> {
    Arc::clone(
        BOARDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(config.vault.root.display().to_string())
            .or_insert_with(|| Arc::new(BrowserBoard::default())),
    )
}

/// The browsers the owner can see and stop, and the stream they're shown
/// on.
#[derive(Debug, Default)]
pub struct BrowserBoard {
    bus: Mutex<Option<Arc<Bus>>>,
    sessions: Mutex<BTreeMap<String, Watched>>,
    /// Woken when the owner answers a code request (WO-030).
    codes: Condvar,
}

/// How long the owner has to give a one-time code a page asks for.
pub const CODE_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// A one-time code a browser's page asks for (WO-030): its field, its
/// origin, and the owner's answer once they give it.
struct CodeAsk {
    id: String,
    element: u32,
    origin: String,
    asked: Instant,
    answer: Option<CodeAnswer>,
}

/// The owner's answer to a code request.
enum CodeAnswer {
    Given(Concealed),
    Declined,
}

/// What a browser's code request came to, for the agent's op.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CodeTurn {
    /// The owner gave it: type it into `element`, on `origin`. The request
    /// is gone; settle it once typed.
    Given {
        request: String,
        element: u32,
        origin: String,
        code: Concealed,
    },
    /// The owner declined.
    Declined,
    /// Nobody answered in time.
    Expired,
    /// Asked, not answered yet.
    Waiting { origin: String },
    /// No code is asked for.
    None,
}

/// A browser the owner can stop, and drive.
struct Watched {
    sites: Sites,
    stopped: Arc<AtomicBool>,
    /// Who drives it.
    control: Control,
    /// The latest frame shown of it.
    latest: u64,
    /// Whether an op of the agent's is in flight.
    acting: bool,
    /// The browser, which the owner drives once control is theirs.
    browser: Driven,
    /// The page's title, as the latest frame showed it.
    title: String,
    /// The site it's visiting, `host:port`.
    visit: Option<String>,
    /// The signed-in profile it runs (WO-030), if one, and how many times
    /// the owner had signed it out when the browser took it.
    profile: Option<(String, u64)>,
    /// The one-time code its page asks for (WO-030), if one.
    code: Option<CodeAsk>,
    /// Set once it failed under the owner's input, and was closed: whether
    /// it ran out of memory.
    broke: Option<bool>,
}

impl std::fmt::Debug for Watched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watched")
            .field("sites", &self.sites)
            .field("stopped", &self.stopped)
            .field("control", &self.control)
            .field("latest", &self.latest)
            .field("acting", &self.acting)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// What the owner does to a browser from the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerAct<'a> {
    /// Take control of it.
    Take(&'a str),
    /// Hand it back, from the frame seen.
    Return(&'a str, u64),
    /// Stop it.
    Stop(&'a str),
    /// Give it their own input.
    Input(&'a str, &'a OwnerInput),
    /// Keep its sign-in (WO-030).
    Keep(&'a str),
    /// Give the code a request of it asks for (WO-030).
    GiveCode(&'a str, &'a str, &'a Concealed),
    /// Decline a code request of it (WO-030).
    DeclineCode(&'a str, &'a str),
}

/// Why the owner's input wasn't done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRefusal {
    /// Control isn't the owner's, or the browser isn't there.
    Control(ControlRefusal),
    /// The browser didn't do it.
    Browser(BrowserFailure),
}

/// What the agent's next op may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// Act: the agent drives.
    Act,
    /// Nothing: the owner drives, or control is passing to them.
    Wait,
    /// Look at the page afresh first: the owner has handed it back.
    Resume,
}

impl BrowserBoard {
    /// Shows the browsers to the owner's app on `bus`.
    pub fn attach(&self, bus: Arc<Bus>) {
        *self.bus.lock().unwrap_or_else(PoisonError::into_inner) = Some(bus);
    }

    /// Whether an app is attached to watch: frames are taken only then.
    #[must_use]
    pub fn watching(&self) -> bool {
        self.bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The browser `session_id`, which begins, is shown in the chat `chat_id`
    /// (WO-078): the first thing said of it names no chat.
    /// It `goes_on` without that chat when it's of a run the chat had done
    /// later (#1494).
    pub(crate) fn shown_in(&self, session_id: &str, chat_id: &str, goes_on: bool) {
        let bus = self.bus.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(bus) = bus.as_ref() {
            bus.browser_in(session_id, chat_id, goes_on);
        }
    }

    /// The browser `session_id`, `browser`, begins, reaching `sites`: the
    /// owner may stop it, and drive it. What its session reads to learn it
    /// was stopped.
    pub(crate) fn begin(&self, session_id: &str, sites: Sites, browser: Driven) -> Arc<AtomicBool> {
        let stopped = Arc::new(AtomicBool::new(false));
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                session_id.to_owned(),
                Watched {
                    sites,
                    stopped: Arc::clone(&stopped),
                    control: Control::Agent,
                    latest: 0,
                    acting: false,
                    browser,
                    title: String::new(),
                    visit: None,
                    profile: None,
                    code: None,
                    broke: None,
                },
            );
        stopped
    }

    /// The page of the browser `session_id` asks for a one-time code, for
    /// `element` on `origin` (WO-030): the owner is asked, and any request
    /// before it is gone. The request's id; none for a browser there isn't.
    pub(crate) fn ask_code(&self, session_id: &str, element: u32, origin: &str) -> Option<String> {
        let id = crate::approval::random_hex("code-").ok()?;
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions.get_mut(session_id)?;
        watched.code = Some(CodeAsk {
            id: id.clone(),
            element,
            origin: origin.to_owned(),
            asked: Instant::now(),
            answer: None,
        });
        drop(sessions);
        self.code_moved(session_id, &id, origin, CodeState::Asked);
        Some(id)
    }

    /// The owner gives `code` for the request `request_id` of the browser
    /// `session_id`: taken while it waits, and not yet answered or expired.
    ///
    /// # Errors
    ///
    /// [`CodeRefusal::Empty`] or [`CodeRefusal::TooLong`] for the code
    /// itself; [`CodeRefusal::NoRequest`] when no such request waits.
    pub fn give_code(
        &self,
        session_id: &str,
        request_id: &str,
        code: &Concealed,
    ) -> Result<(), CodeRefusal> {
        let length = code.expose().chars().count();
        if length == 0 {
            return Err(CodeRefusal::Empty);
        }
        if length > MAX_CODE_CHARS {
            return Err(CodeRefusal::TooLong);
        }
        self.answer_code(session_id, request_id, CodeAnswer::Given(code.clone()))
    }

    /// The owner declines the request `request_id` of the browser
    /// `session_id`.
    ///
    /// # Errors
    ///
    /// [`CodeRefusal::NoRequest`] when no such request waits.
    pub fn decline_code(&self, session_id: &str, request_id: &str) -> Result<(), CodeRefusal> {
        self.answer_code(session_id, request_id, CodeAnswer::Declined)
    }

    /// Drops every code request for a page `host` covers, as a block of it
    /// does (WO-077), answered or not: the app is told it's declined, and an
    /// op waiting on one goes on without it. How many.
    pub(crate) fn drop_codes(&self, host: &str) -> usize {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let dropped: Vec<(String, CodeAsk)> = sessions
            .iter_mut()
            .filter_map(|(session_id, watched)| {
                let covered = watched
                    .code
                    .as_ref()
                    .is_some_and(|ask| crate::site_blocks::covers_site(host, &ask.origin));
                let ask = covered.then(|| watched.code.take()).flatten()?;
                Some((session_id.clone(), ask))
            })
            .collect();
        drop(sessions);
        self.codes.notify_all();
        for (session_id, ask) in &dropped {
            self.code_moved(session_id, &ask.id, &ask.origin, CodeState::Declined);
        }
        dropped.len()
    }

    fn answer_code(
        &self,
        session_id: &str,
        request_id: &str,
        answer: CodeAnswer,
    ) -> Result<(), CodeRefusal> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let ask = sessions
            .get_mut(session_id)
            .and_then(|watched| watched.code.as_mut())
            .filter(|ask| {
                ask.id == request_id && ask.answer.is_none() && ask.asked.elapsed() < CODE_LIFETIME
            })
            .ok_or(CodeRefusal::NoRequest)?;
        ask.answer = Some(answer);
        drop(sessions);
        self.codes.notify_all();
        Ok(())
    }

    /// The code request of the browser `session_id`, waited on up to `wait`
    /// for the owner's answer. An answered or expired request is gone once
    /// told: given, the caller types it and settles it.
    pub(crate) fn code_turn(&self, session_id: &str, wait: Duration) -> CodeTurn {
        let deadline = Instant::now() + wait;
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let Some(watched) = sessions.get_mut(session_id) else {
                return CodeTurn::None;
            };
            let Some(ask) = watched.code.as_ref() else {
                return CodeTurn::None;
            };
            let expired = ask.answer.is_none() && ask.asked.elapsed() >= CODE_LIFETIME;
            if ask.answer.is_some() || expired {
                let Some(ask) = watched.code.take() else {
                    return CodeTurn::None;
                };
                drop(sessions);
                return match (ask.answer, expired) {
                    (Some(CodeAnswer::Given(code)), false) => CodeTurn::Given {
                        request: ask.id,
                        element: ask.element,
                        origin: ask.origin,
                        code,
                    },
                    (Some(CodeAnswer::Declined), false) => {
                        self.code_moved(session_id, &ask.id, &ask.origin, CodeState::Declined);
                        CodeTurn::Declined
                    }
                    (Some(_) | None, true) | (None, false) => {
                        self.code_moved(session_id, &ask.id, &ask.origin, CodeState::Expired);
                        CodeTurn::Expired
                    }
                };
            }
            let now = Instant::now();
            if now >= deadline {
                return CodeTurn::Waiting {
                    origin: ask.origin.clone(),
                };
            }
            sessions = self
                .codes
                .wait_timeout(sessions, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Tells the owner's app the code request `request_id` of the browser
    /// `session_id`, for `origin`, is now `state`.
    pub(crate) fn code_moved(
        &self,
        session_id: &str,
        request_id: &str,
        origin: &str,
        state: CodeState,
    ) {
        self.publish(UiEventBody::BrowserCode {
            session_id: session_id.to_owned(),
            request_id: request_id.to_owned(),
            origin: origin.to_owned(),
            state,
        });
    }

    /// Ages the browser `session_id`'s code request past its lifetime.
    #[cfg(test)]
    pub(crate) fn age_code(&self, session_id: &str) {
        if let Some(ask) = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(session_id)
            .and_then(|watched| watched.code.as_mut())
        {
            ask.asked = Instant::now()
                .checked_sub(CODE_LIFETIME)
                .unwrap_or(ask.asked);
        }
    }

    /// The browser `session_id` is visiting `site`, `host:port`.
    pub(crate) fn visiting(&self, session_id: &str, site: &str) {
        if let Some(watched) = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(session_id)
        {
            watched.visit = Some(site.to_owned());
        }
    }

    /// The browser `session_id` runs the signed-in profile `profile_id`,
    /// taken when it had been signed out `signed_out` times (WO-030): its
    /// session is kept when the owner hands it back, until it's signed out
    /// again.
    pub(crate) fn profiled(&self, session_id: &str, profile_id: &str, signed_out: u64) {
        if let Some(watched) = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(session_id)
        {
            watched.profile = Some((profile_id.to_owned(), signed_out));
        }
    }

    /// The signed-in profile the browser `session_id` runs, how many times
    /// it had been signed out when the browser took it, and the browser,
    /// to read its session from: `None` unless it runs one.
    #[must_use]
    pub(crate) fn profile_of(&self, session_id: &str) -> Option<(String, u64, Driven)> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let held = sessions.get(session_id).and_then(|watched| {
            let (profile, signed_out) = watched.profile.clone()?;
            Some((profile, signed_out, Arc::clone(&watched.browser)))
        });
        drop(sessions);
        held
    }

    /// What the owner keeps when they keep the sign-in of the browser
    /// `session_id` (WO-030): its sites, the one it's visiting first, and
    /// the browser, to read its session from. Only while they drive it:
    /// they signed in on it themselves.
    ///
    /// # Errors
    ///
    /// As for [`BrowserBoard::hand_back`]: control isn't the owner's, or
    /// the browser isn't there; and [`ControlRefusal::NotAllowed`] for a
    /// browser that has visited no site.
    pub(crate) fn sign_in_of(
        &self,
        session_id: &str,
    ) -> Result<(Vec<String>, Driven), ControlRefusal> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions
            .get(session_id)
            .ok_or(ControlRefusal::UnknownSession)?;
        Self::open_to_control(watched, Control::User)?;
        let visit = watched.visit.clone().ok_or(ControlRefusal::NotAllowed)?;
        let mut sites = vec![visit];
        for site in watched.sites.granted() {
            if !sites.contains(&site) {
                sites.push(site);
            }
        }
        let browser = Arc::clone(&watched.browser);
        drop(sessions);
        Ok((sites, browser))
    }

    /// The browser `session_id` has ended: there's nothing to stop.
    pub(crate) fn end(&self, session_id: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session_id);
    }

    /// The owner stops the browser `session_id`: its sites sealed now, and
    /// the browser closed at the agent's next op.
    ///
    /// # Errors
    ///
    /// [`ControlRefusal::UnknownSession`] for a browser there isn't, or
    /// that has ended; [`ControlRefusal::Finished`] for one already
    /// stopped.
    pub fn stop(&self, session_id: &str) -> Result<(), ControlRefusal> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions
            .get(session_id)
            .ok_or(ControlRefusal::UnknownSession)?;
        if watched.stopped.swap(true, Ordering::SeqCst) {
            return Err(ControlRefusal::Finished);
        }
        let closed = watched.sites.seal();
        drop(sessions);
        tracing::info!(session = session_id, closed, "the owner stopped a browser");
        Ok(())
    }

    /// The owner takes control of the browser `session_id`, from the
    /// agent: `Takeover`, then `Granted` at once if no op of the agent's is
    /// in flight, or when it ends.
    ///
    /// # Errors
    ///
    /// [`ControlRefusal::UnknownSession`] for a browser there isn't;
    /// [`ControlRefusal::Finished`] for one stopped;
    /// [`ControlRefusal::Switching`] while control changes hands;
    /// [`ControlRefusal::NotAllowed`] when the owner already drives.
    pub fn take(&self, session_id: &str) -> Result<(), ControlRefusal> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions
            .get_mut(session_id)
            .ok_or(ControlRefusal::UnknownSession)?;
        Self::open_to_control(watched, Control::Agent)?;
        self.hand(session_id, watched, Handoff::Takeover);
        if !watched.acting {
            self.hand(session_id, watched, Handoff::Granted);
        }
        drop(sessions);
        Ok(())
    }

    /// The owner hands the browser `session_id` back, from frame `seen`,
    /// which must be the latest shown: `HandBack`, and `Resumed` when the
    /// agent has looked afresh.
    ///
    /// # Errors
    ///
    /// As [`BrowserBoard::take`], with [`ControlRefusal::NotAllowed`] when
    /// the agent drives, and [`ControlRefusal::StaleFrame`] when `seen`
    /// isn't the latest frame.
    pub fn hand_back(&self, session_id: &str, seen: u64) -> Result<(), ControlRefusal> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions
            .get_mut(session_id)
            .ok_or(ControlRefusal::UnknownSession)?;
        Self::open_to_control(watched, Control::User)?;
        if seen != watched.latest {
            return Err(ControlRefusal::StaleFrame);
        }
        self.hand(session_id, watched, Handoff::HandBack);
        drop(sessions);
        Ok(())
    }

    /// Whether `watched` may be handed over from `from`, where it must be.
    fn open_to_control(watched: &Watched, from: Control) -> Result<(), ControlRefusal> {
        if watched.stopped.load(Ordering::SeqCst) {
            return Err(ControlRefusal::Finished);
        }
        match watched.control {
            Control::ToUser | Control::ToAgent => Err(ControlRefusal::Switching),
            current if current == from => Ok(()),
            Control::Agent | Control::User => Err(ControlRefusal::NotAllowed),
        }
    }

    /// Moves `watched` by `handoff`, if the table allows it, and tells the
    /// app, at the latest frame.
    fn hand(&self, session_id: &str, watched: &mut Watched, handoff: Handoff) {
        if let Some(next) = watched.control.after(handoff) {
            watched.control = next;
            self.publish(UiEventBody::BrowserControl {
                session_id: session_id.to_owned(),
                handoff,
                frame_sequence: watched.latest,
            });
        }
    }

    /// What the agent's next op on `session_id` may do. One that may act
    /// or resume is in flight until [`BrowserBoard::done`].
    pub(crate) fn turn(&self, session_id: &str) -> Turn {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(watched) = sessions.get_mut(session_id) else {
            return Turn::Act;
        };
        let turn = match watched.control {
            Control::Agent => Turn::Act,
            Control::ToAgent => Turn::Resume,
            Control::User | Control::ToUser => Turn::Wait,
        };
        watched.acting = turn != Turn::Wait;
        drop(sessions);
        turn
    }

    /// The agent's op on `session_id` is done: a takeover asked for while
    /// it was in flight is granted now.
    pub(crate) fn done(&self, session_id: &str) {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watched) = sessions.get_mut(session_id) {
            watched.acting = false;
            if watched.control == Control::ToUser {
                self.hand(session_id, watched, Handoff::Granted);
            }
        }
    }

    /// The agent has looked at `session_id`'s page afresh, after the owner
    /// handed it back: it drives again, from the latest frame.
    pub(crate) fn resumed(&self, session_id: &str) {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watched) = sessions.get_mut(session_id) {
            self.hand(session_id, watched, Handoff::Resumed);
        }
    }

    /// Shows `session` as it is now.
    pub(crate) fn show(&self, session: BrowserSession) {
        self.publish(UiEventBody::BrowserSession(session));
    }

    /// Logs the agent's action on `session_id`, in the owner's words.
    pub(crate) fn act(&self, session_id: &str, narration: String) {
        self.told(session_id, Actor::Agent, narration);
    }

    /// Logs `by`'s action on `session_id`, `narration`.
    fn told(&self, session_id: &str, by: Actor, narration: String) {
        self.publish(UiEventBody::BrowserAction(BrowserAction {
            session_id: session_id.to_owned(),
            by,
            narration,
        }));
    }

    /// Shows the next frame of `session_id`'s page, titled `title`, from
    /// `jpeg`, which the cell sent: only if it's a JPEG within the bound,
    /// and of a browser on the board. Whether it was shown.
    pub(crate) fn frame(&self, session_id: &str, title: &str, jpeg: &str) -> bool {
        let Some(image) = jpeg_image(jpeg) else {
            tracing::warn!(session = session_id, "a frame that isn't a JPEG: not shown");
            return false;
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(watched) = sessions.get_mut(session_id) else {
            return false;
        };
        let sequence = watched.latest.saturating_add(1);
        let shown = self.publish(UiEventBody::BrowserFrame(BrowserFrame {
            session_id: session_id.to_owned(),
            sequence,
            captured_at: Timestamp::now().to_string(),
            title: title.to_owned(),
            image: Some(image),
        }));
        if shown {
            watched.latest = sequence;
            title.clone_into(&mut watched.title);
        }
        drop(sessions);
        shown
    }

    /// The owner's `input` to the browser `session_id`, which they drive:
    /// done, shown in the action log in their words (never the text typed),
    /// and a frame of the page after it shown.
    ///
    /// # Errors
    ///
    /// [`InputRefusal::Control`] when control isn't the owner's, as for
    /// [`BrowserBoard::hand_back`]; [`InputRefusal::Browser`] when the
    /// browser didn't do it. One that answers out of turn, or not at all,
    /// is closed: it isn't trusted with another command. So is one that says
    /// it's gone, as it would to every command after. When a program of the
    /// browser's was stopped for want of memory, any failure is told as that
    /// instead, by the kernel's count and never by what its controller said
    /// (#1352): the page was lost, whatever the controller made of it, and
    /// what they did may have gone through.
    ///
    /// Once the owner blocks a site the browser had been allowed, nothing
    /// more is done on it and no more of it shown, even if the block landed
    /// as this input ran: [`ControlRefusal::SiteBlocked`], and it's the
    /// caller's to close, by [`BrowserBoard::close`].
    pub fn input(&self, session_id: &str, input: &OwnerInput) -> Result<(), InputRefusal> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let watched = sessions
            .get(session_id)
            .ok_or(InputRefusal::Control(ControlRefusal::UnknownSession))?;
        Self::open_to_control(watched, Control::User).map_err(InputRefusal::Control)?;
        let browser = Arc::clone(&watched.browser);
        let sites = watched.sites.clone();
        drop(sessions);
        let shut = || {
            let refusal = InputRefusal::Control(ControlRefusal::SiteBlocked);
            sites.shut().map_or(Ok(()), |_| Err(refusal))
        };
        shut()?;
        if !within_bounds(input) {
            return Err(InputRefusal::Browser(BrowserFailure::NotPossible));
        }
        let command = BrowserCommand::Input {
            input: input.clone(),
        };
        let mut slot = browser.lock().unwrap_or_else(PoisonError::into_inner);
        let jpeg = match slot.as_mut().map(|browser| browser.command(&command)) {
            Some(Ok(BrowserReply::Frame { jpeg })) => jpeg,
            Some(Ok(BrowserReply::Failed { failure })) if !crate::browser_ops::ends(failure) => {
                let out_of_memory = slot
                    .as_ref()
                    .is_some_and(|browser| browser.ran_out_of_memory());
                return Err(InputRefusal::Browser(if out_of_memory {
                    BrowserFailure::OutOfMemory
                } else {
                    failure
                }));
            }
            None => return Err(InputRefusal::Browser(BrowserFailure::BrowserGone)),
            Some(
                Ok(
                    BrowserReply::Failed { .. }
                    | BrowserReply::Page { .. }
                    | BrowserReply::Hidden { .. }
                    | BrowserReply::Closed
                    | BrowserReply::Cookies { .. }
                    | BrowserReply::CookiesSet,
                )
                | Err(_),
            ) => {
                tracing::warn!(
                    session = session_id,
                    "the browser took no more of the owner's input: closed"
                );
                let mut out_of_memory = false;
                if let Some(broken) = slot.take() {
                    // Said before it's closed, which can take a while: the
                    // agent's next op waits on the slot, and then reads it.
                    out_of_memory = broken.ran_out_of_memory();
                    self.broke_under_input(session_id, out_of_memory);
                    broken.finish();
                }
                return Err(InputRefusal::Browser(crate::browser_ops::gone(
                    out_of_memory,
                )));
            }
        };
        drop(slot);
        self.told(session_id, Actor::User, owner_said(input));
        shut()?;
        let title = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session_id)
            .map(|watched| watched.title.clone())
            .unwrap_or_default();
        self.frame(session_id, &title, &jpeg);
        Ok(())
    }

    /// Closes the browser `session_id`, one [`BrowserBoard::input`] refused
    /// for a site the owner blocked. The agent is told why at its next op,
    /// and the app then.
    pub(crate) fn close(&self, session_id: &str) {
        let browser = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session_id)
            .map(|watched| Arc::clone(&watched.browser));
        let running = browser.and_then(|browser| {
            browser
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        if let Some(running) = running {
            running.finish();
        }
    }

    /// The browser `session_id` failed under the owner's input, and whether
    /// for want of memory: its session says so as it ends.
    fn broke_under_input(&self, session_id: &str, out_of_memory: bool) {
        if let Some(watched) = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(session_id)
        {
            watched.broke = Some(out_of_memory);
        }
    }

    /// Whether the browser `session_id` failed under the owner's input and
    /// was closed, and if so whether it ran out of memory (#1352).
    pub(crate) fn broke(&self, session_id: &str) -> Option<bool> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session_id)
            .and_then(|watched| watched.broke)
    }

    /// Pushes `body` to the owner's app, if one is attached and the stream
    /// can carry it: as the stream sends it, numbered as high as a number
    /// goes, it fits one frame. Whether it was pushed.
    fn publish(&self, body: UiEventBody) -> bool {
        let bus = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(bus) = bus else {
            return false;
        };
        let ts = Timestamp::now().to_string();
        let sent = UiResponse::Event(UiEvent {
            seq: u64::MAX,
            ts: ts.clone(),
            body,
        });
        if !hatchling_core::fits_one_frame(&sent) {
            tracing::warn!("a browser event too big for the app's stream: not shown");
            return false;
        }
        let UiResponse::Event(event) = sent else {
            return false;
        };
        bus.push(ts, event.body);
        true
    }
}

/// Whether `input` is within what the browser takes: a point inside the
/// viewport, and text no longer than the agent itself may type.
fn within_bounds(input: &OwnerInput) -> bool {
    match input {
        OwnerInput::Click { x, y } => {
            let (width, height) = VIEWPORT;
            *x < width && *y < height
        }
        OwnerInput::Type { text } => text.chars().count() <= MAX_TYPED_CHARS,
        OwnerInput::Key { .. } | OwnerInput::Scroll { .. } => true,
    }
}

/// The owner's `input`, in words for the action log: never the text typed.
fn owner_said(input: &OwnerInput) -> String {
    match input {
        OwnerInput::Click { x, y } => format!("Clicked at {x}, {y}"),
        OwnerInput::Type { text } => format!("Typed {} characters", text.chars().count()),
        OwnerInput::Key { key } => format!("Pressed {key:?}"),
        OwnerInput::Scroll { down: true } => String::from("Scrolled down"),
        OwnerInput::Scroll { down: false } => String::from("Scrolled up"),
    }
}

/// `base64` as an inline JPEG, if it's at most [`MAX_FRAME_JPEG_BASE64`]
/// and standard base64 of a JPEG (it begins `FF D8 FF`).
fn jpeg_image(base64: &str) -> Option<InlineImage> {
    use base64::Engine as _;
    if base64.len() > MAX_FRAME_JPEG_BASE64 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64)
        .ok()?;
    bytes.starts_with(&[0xFF, 0xD8, 0xFF]).then(|| InlineImage {
        media_type: ImageType::Jpeg,
        base64: base64.to_owned(),
    })
}

#[cfg(test)]
mod tests {

    use base64::Engine as _;
    use hatchling_core::ui::BrowserState;

    use super::*;

    fn encoded(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// A board watched through a bus of its own.
    fn watched() -> (BrowserBoard, Arc<Bus>) {
        let board = BrowserBoard::default();
        let bus = Arc::new(Bus::starting_now());
        board.attach(Arc::clone(&bus));
        (board, bus)
    }

    /// What `bus` has carried.
    fn carried(bus: &Bus) -> Vec<UiEventBody> {
        bus.wait_after(None, Duration::ZERO)
            .into_iter()
            .map(|event| event.body)
            .collect()
    }

    #[test]
    fn a_frame_is_shown_only_if_its_a_jpeg_within_the_bound() {
        let jpeg = encoded(&[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]);
        assert_eq!(
            jpeg_image(&jpeg),
            Some(InlineImage {
                media_type: ImageType::Jpeg,
                base64: jpeg.clone()
            })
        );
        for refused in [
            encoded(b"<svg onload=alert(1)>"),
            encoded(&[0x89, b'P', b'N', b'G']),
            String::from("/9j/ not base64 \"'><"),
            encoded(&[&[0xFF_u8, 0xD8, 0xFF][..], &vec![0; MAX_FRAME_JPEG_BASE64]].concat()),
        ] {
            assert_eq!(
                jpeg_image(&refused),
                None,
                "{}",
                refused.chars().take(40).collect::<String>()
            );
        }
        let (board, bus) = watched();
        assert!(!board.frame("browser-a", "A", &jpeg), "not on the board");
        let _stopped = board.begin("browser-a", Sites::default(), Driven::default());
        assert!(board.frame("browser-a", "A", &jpeg));
        assert!(!board.frame("browser-a", "A", &encoded(b"GIF89a")));
        let shown = carried(&bus);
        assert_eq!(shown.len(), 1, "only the JPEG");
        let Some(UiEventBody::BrowserFrame(frame)) = shown.first() else {
            unreachable!("{shown:?}");
        };
        assert_eq!(
            (
                frame.session_id.as_str(),
                frame.sequence,
                frame.title.as_str()
            ),
            ("browser-a", 1, "A")
        );
    }

    #[test]
    fn sessions_and_actions_reach_the_app_once_one_watches() {
        let unwatched = BrowserBoard::default();
        assert!(!unwatched.watching());
        unwatched.act("browser-a", String::from("Opened a page"));
        let (board, bus) = watched();
        assert!(board.watching());
        let session = BrowserSession {
            session_id: String::from("browser-a"),
            chat_id: None,
            title: String::from("check the order"),
            site: String::from("a.example"),
            state: BrowserState::Running,
            step: String::from("Opened https://a.example/"),
            last_confirmed: String::from("A"),
        };
        board.show(session.clone());
        board.act("browser-a", String::from("Clicked button \"Go\""));
        board.told("browser-a", Actor::User, String::from("Scrolled down"));
        assert_eq!(
            carried(&bus),
            [
                UiEventBody::BrowserSession(session),
                UiEventBody::BrowserAction(BrowserAction {
                    session_id: String::from("browser-a"),
                    by: Actor::Agent,
                    narration: String::from("Clicked button \"Go\""),
                }),
                UiEventBody::BrowserAction(BrowserAction {
                    session_id: String::from("browser-a"),
                    by: Actor::User,
                    narration: String::from("Scrolled down"),
                }),
            ]
        );
    }

    #[test]
    fn nothing_the_stream_couldnt_carry_is_published() {
        let (board, bus) = watched();
        // A page's title, a site and a step are the page's: one could be
        // made as long as a frame.
        let session = |title: String| BrowserSession {
            session_id: String::from("browser-a"),
            chat_id: None,
            title,
            site: String::from("a.example"),
            state: BrowserState::Running,
            step: String::new(),
            last_confirmed: String::new(),
        };
        board.show(session(
            "x".repeat(hatchling_core::framing::MAX_FRAME_BYTES),
        ));
        assert!(carried(&bus).is_empty(), "too big: not shown");
        board.show(session(String::from("fits")));
        assert_eq!(carried(&bus).len(), 1);
        // A frame at its bound, as the stream sends it, still fits.
        let mut at_bound = vec![0xFF_u8, 0xD8, 0xFF];
        at_bound.resize(MAX_FRAME_JPEG_BASE64 / 4 * 3, 0);
        let jpeg = encoded(&at_bound);
        assert!(jpeg.len() <= MAX_FRAME_JPEG_BASE64);
        let _stopped = board.begin("browser-a", Sites::default(), Driven::default());
        assert!(board.frame("browser-a", &"t".repeat(120), &jpeg));
        assert_eq!(carried(&bus).len(), 2, "a frame at its bound is shown");
    }

    #[test]
    fn the_owner_stops_a_browser_once_and_its_sites_are_sealed() {
        let board = BrowserBoard::default();
        let sites = Sites::default();
        sites.grant("a.example:443");
        let stopped = board.begin("browser-a", sites.clone(), Driven::default());
        assert!(!stopped.load(Ordering::SeqCst));
        assert_eq!(board.stop("browser-a"), Ok(()));
        assert!(stopped.load(Ordering::SeqCst), "its session is told");
        assert!(!sites.holds("a.example:443"), "revoked now");
        sites.grant("b.example:443");
        assert!(!sites.holds("b.example:443"), "and none granted after");
        assert_eq!(board.stop("browser-a"), Err(ControlRefusal::Finished));
        board.end("browser-a");
        assert_eq!(board.stop("browser-a"), Err(ControlRefusal::UnknownSession));
        assert_eq!(board.stop("browser-z"), Err(ControlRefusal::UnknownSession));
    }

    /// The handoffs `bus` carried for `session_id`, with their frames.
    fn handoffs(bus: &Bus) -> Vec<(Handoff, u64)> {
        carried(bus)
            .into_iter()
            .filter_map(|body| {
                if let UiEventBody::BrowserControl {
                    handoff,
                    frame_sequence,
                    ..
                } = body
                {
                    Some((handoff, frame_sequence))
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn the_owner_takes_control_from_the_agent_and_hands_it_back_from_the_latest_frame() {
        let (board, bus) = watched();
        let _stopped = board.begin("browser-c", Sites::default(), Driven::default());
        let jpeg = encoded(&[0xFF, 0xD8, 0xFF, 0xE0]);
        assert!(board.frame("browser-c", "A", &jpeg));
        assert_eq!(board.turn("browser-c"), Turn::Act);
        board.done("browser-c");
        // Taken while the agent's idle: granted at once.
        assert_eq!(board.take("browser-c"), Ok(()));
        assert_eq!(
            handoffs(&bus),
            [(Handoff::Takeover, 1), (Handoff::Granted, 1)]
        );
        assert_eq!(board.turn("browser-c"), Turn::Wait, "the agent waits");
        assert_eq!(board.take("browser-c"), Err(ControlRefusal::NotAllowed));
        // Handed back only from the latest frame.
        assert_eq!(
            board.hand_back("browser-c", 0),
            Err(ControlRefusal::StaleFrame)
        );
        assert_eq!(board.hand_back("browser-c", 1), Ok(()));
        assert_eq!(
            board.hand_back("browser-c", 1),
            Err(ControlRefusal::Switching)
        );
        assert_eq!(board.take("browser-c"), Err(ControlRefusal::Switching));
        assert_eq!(board.turn("browser-c"), Turn::Resume, "look afresh first");
        assert!(board.frame("browser-c", "A", &jpeg));
        board.resumed("browser-c");
        board.done("browser-c");
        assert_eq!(
            handoffs(&bus),
            [
                (Handoff::Takeover, 1),
                (Handoff::Granted, 1),
                (Handoff::HandBack, 1),
                (Handoff::Resumed, 2),
            ],
            "resumed from the frame the agent took"
        );
        assert_eq!(board.turn("browser-c"), Turn::Act);
        assert_eq!(
            board.hand_back("browser-c", 2),
            Err(ControlRefusal::NotAllowed)
        );
    }

    /// A browser at `control`, at frame 3.
    fn at(control: Control) -> Watched {
        Watched {
            sites: Sites::default(),
            stopped: Arc::new(AtomicBool::new(false)),
            control,
            latest: 3,
            acting: false,
            browser: Driven::default(),
            title: String::new(),
            visit: None,
            profile: None,
            code: None,
            broke: None,
        }
    }

    #[test]
    fn control_moves_only_from_where_it_must_be_and_never_once_stopped() {
        use ControlRefusal::{Finished, NotAllowed, Switching};
        for (control, from, expected) in [
            (Control::Agent, Control::Agent, Ok(())),
            (Control::User, Control::User, Ok(())),
            (Control::User, Control::Agent, Err(NotAllowed)),
            (Control::Agent, Control::User, Err(NotAllowed)),
            (Control::ToUser, Control::Agent, Err(Switching)),
            (Control::ToAgent, Control::User, Err(Switching)),
        ] {
            assert_eq!(
                BrowserBoard::open_to_control(&at(control), from),
                expected,
                "at {control:?}, from {from:?}"
            );
        }
        let stopped = at(Control::Agent);
        stopped.stopped.store(true, Ordering::SeqCst);
        assert_eq!(
            BrowserBoard::open_to_control(&stopped, Control::Agent),
            Err(Finished)
        );
    }

    #[test]
    fn a_handoff_moves_control_as_the_table_allows_and_tells_the_app_at_the_latest_frame() {
        let (board, bus) = watched();
        let mut browser = at(Control::Agent);
        board.hand("browser-h", &mut browser, Handoff::HandBack);
        assert_eq!(browser.control, Control::Agent, "the table refuses it");
        assert!(handoffs(&bus).is_empty(), "and the app isn't told");
        board.hand("browser-h", &mut browser, Handoff::Takeover);
        assert_eq!(browser.control, Control::ToUser);
        assert_eq!(handoffs(&bus), [(Handoff::Takeover, 3)]);
    }

    #[test]
    fn a_takeover_during_the_agents_op_is_granted_when_it_ends() {
        let (board, bus) = watched();
        let _stopped = board.begin("browser-d", Sites::default(), Driven::default());
        assert_eq!(board.turn("browser-d"), Turn::Act);
        assert_eq!(board.take("browser-d"), Ok(()));
        assert_eq!(
            handoffs(&bus),
            [(Handoff::Takeover, 0)],
            "not while it acts"
        );
        assert_eq!(board.turn("browser-d"), Turn::Wait);
        board.done("browser-d");
        assert_eq!(
            handoffs(&bus),
            [(Handoff::Takeover, 0), (Handoff::Granted, 0)]
        );
    }

    #[test]
    fn control_is_refused_for_a_browser_there_isnt_or_that_was_stopped() {
        let (board, _) = watched();
        assert_eq!(board.take("browser-z"), Err(ControlRefusal::UnknownSession));
        assert_eq!(
            board.hand_back("browser-z", 0),
            Err(ControlRefusal::UnknownSession)
        );
        assert_eq!(
            board.turn("browser-z"),
            Turn::Act,
            "an unwatched browser acts"
        );
        let _stopped = board.begin("browser-e", Sites::default(), Driven::default());
        assert_eq!(board.stop("browser-e"), Ok(()));
        assert_eq!(board.take("browser-e"), Err(ControlRefusal::Finished));
        assert_eq!(
            board.hand_back("browser-e", 0),
            Err(ControlRefusal::Finished)
        );
    }

    #[test]
    fn a_frame_too_big_for_the_stream_isnt_the_latest() {
        let (board, bus) = watched();
        let _stopped = board.begin("browser-f", Sites::default(), Driven::default());
        assert!(board.frame("browser-f", "A", &encoded(&[0xFF, 0xD8, 0xFF])));
        // A title too long for one frame with it: not shown, not the latest.
        let long = "t".repeat(hatchling_core::framing::MAX_FRAME_BYTES);
        assert!(!board.frame("browser-f", &long, &encoded(&[0xFF, 0xD8, 0xFF])));
        assert_eq!(board.take("browser-f"), Ok(()));
        assert_eq!(handoffs(&bus).first(), Some(&(Handoff::Takeover, 1)));
    }

    /// A browser that answers every command with `reply`, keeping what
    /// it was sent, and saying when it's closed.
    struct Scripted {
        reply: Result<BrowserReply, String>,
        sent: Arc<Mutex<Vec<BrowserCommand>>>,
        closed: Arc<AtomicBool>,
        out_of_memory: bool,
    }

    impl crate::browser_ops::Browser for Scripted {
        fn command(&mut self, command: &BrowserCommand) -> Result<BrowserReply, String> {
            self.sent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(command.clone());
            self.reply.clone()
        }

        fn ran_out_of_memory(&self) -> bool {
            self.out_of_memory
        }

        fn finish(self: Box<Self>) {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    /// A [`Scripted`] browser, shared as the board holds it, and what it
    /// was sent, and whether it was closed.
    fn scripted(
        reply: Result<BrowserReply, String>,
    ) -> (Driven, Arc<Mutex<Vec<BrowserCommand>>>, Arc<AtomicBool>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let browser: Box<dyn crate::browser_ops::Browser> = Box::new(Scripted {
            reply,
            sent: Arc::clone(&sent),
            closed: Arc::clone(&closed),
            out_of_memory: false,
        });
        (Arc::new(Mutex::new(Some(browser))), sent, closed)
    }

    #[test]
    fn the_owners_input_reaches_the_browser_only_while_they_drive_and_never_its_text() {
        let (board, bus) = watched();
        let jpeg = encoded(&[0xFF, 0xD8, 0xFF, 0xE0]);
        let (browser, sent, _) = scripted(Ok(BrowserReply::Frame { jpeg }));
        let _stopped = board.begin("browser-i", Sites::default(), browser);
        let typed = OwnerInput::Type {
            text: String::from("hunter2"),
        };
        let control = |reason| Err(InputRefusal::Control(reason));
        assert_eq!(
            board.input("browser-i", &typed),
            control(ControlRefusal::NotAllowed),
            "the agent drives"
        );
        assert_eq!(
            board.input("browser-z", &typed),
            control(ControlRefusal::UnknownSession)
        );
        assert_eq!(board.take("browser-i"), Ok(()));
        assert_eq!(board.input("browser-i", &typed), Ok(()));
        assert_eq!(
            *sent.lock().unwrap(),
            [BrowserCommand::Input {
                input: typed.clone()
            }]
        );
        let shown = carried(&bus);
        let wire = serde_json::to_string(&shown).unwrap();
        assert!(!wire.contains("hunter2"), "never the text typed: {wire}");
        let told = UiEventBody::BrowserAction(BrowserAction {
            session_id: String::from("browser-i"),
            by: Actor::User,
            narration: String::from("Typed 7 characters"),
        });
        assert!(shown.contains(&told), "{shown:?}");
        let frames: Vec<u64> = shown
            .iter()
            .filter_map(|body| {
                if let UiEventBody::BrowserFrame(frame) = body {
                    Some(frame.sequence)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(frames, [1], "the frame after it, numbered on");
        // Past what the browser takes: never sent.
        let not_possible = Err(InputRefusal::Browser(BrowserFailure::NotPossible));
        assert_eq!(
            board.input("browser-i", &OwnerInput::Click { x: 1280, y: 0 }),
            not_possible
        );
        let long = OwnerInput::Type {
            text: "x".repeat(MAX_TYPED_CHARS + 1),
        };
        assert_eq!(board.input("browser-i", &long), not_possible);
        assert_eq!(sent.lock().unwrap().len(), 1);
        // Handed back from that frame: the owner's input waits on the agent.
        assert_eq!(board.hand_back("browser-i", 1), Ok(()));
        assert_eq!(
            board.input("browser-i", &typed),
            control(ControlRefusal::Switching)
        );
        assert_eq!(board.stop("browser-i"), Ok(()));
        assert_eq!(
            board.input("browser-i", &typed),
            control(ControlRefusal::Finished)
        );
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_browser_that_fails_the_owners_input_says_why_and_one_out_of_turn_is_closed() {
        let (board, _) = watched();
        let scroll = OwnerInput::Scroll { down: true };
        let refused = BrowserReply::Failed {
            failure: BrowserFailure::NotPossible,
        };
        let page = BrowserReply::Page {
            snapshot: hatchling_core::browser::PageSnapshot::default(),
            site: None,
        };
        let gone = BrowserReply::Failed {
            failure: BrowserFailure::BrowserGone,
        };
        for (id, reply, failure, closes) in [
            ("browser-j", Ok(refused), BrowserFailure::NotPossible, false),
            ("browser-k", Ok(page), BrowserFailure::BrowserGone, true),
            ("browser-n", Ok(gone), BrowserFailure::BrowserGone, true),
            (
                "browser-l",
                Ok(BrowserReply::Closed),
                BrowserFailure::BrowserGone,
                true,
            ),
            (
                "browser-m",
                Err(String::from("gone")),
                BrowserFailure::BrowserGone,
                true,
            ),
        ] {
            let (browser, _, closed) = scripted(reply);
            let _stopped = board.begin(id, Sites::default(), Arc::clone(&browser));
            assert_eq!(board.take(id), Ok(()));
            assert_eq!(
                board.input(id, &scroll),
                Err(InputRefusal::Browser(failure)),
                "{id}"
            );
            assert_eq!(closed.load(Ordering::SeqCst), closes, "{id}");
            assert_eq!(browser.lock().unwrap().is_none(), closes, "{id}");
        }
        assert_eq!(
            board.input("browser-k", &scroll),
            Err(InputRefusal::Browser(BrowserFailure::BrowserGone)),
            "closed, it takes nothing more"
        );
    }

    /// The owner's input that failed says it was memory when the kernel's
    /// count does, and never because its controller says so: of a browser
    /// that's gone, which is closed, and of one that lives on with its page
    /// lost, whatever its controller says of that (#1352).
    #[test]
    fn the_owners_input_is_told_of_memory_by_the_count_alone() {
        let (board, _) = watched();
        let scroll = OwnerInput::Scroll { down: true };
        let memory = BrowserFailure::OutOfMemory;
        let gone = BrowserFailure::BrowserGone;
        for (id, said, out_of_memory, told, closes) in [
            ("browser-o", gone, true, memory, true),
            ("browser-p", memory, false, gone, true),
            ("browser-q", BrowserFailure::Timeout, true, memory, false),
            ("browser-r", BrowserFailure::NoPage, true, memory, false),
            (
                "browser-s",
                BrowserFailure::NotPossible,
                true,
                memory,
                false,
            ),
            (
                "browser-t",
                BrowserFailure::UnknownElement,
                true,
                memory,
                false,
            ),
            (
                "browser-u",
                BrowserFailure::Timeout,
                false,
                BrowserFailure::Timeout,
                false,
            ),
        ] {
            let closed = Arc::new(AtomicBool::new(false));
            let browser: Box<dyn crate::browser_ops::Browser> = Box::new(Scripted {
                reply: Ok(BrowserReply::Failed { failure: said }),
                sent: Arc::default(),
                closed: Arc::clone(&closed),
                out_of_memory,
            });
            let _stopped = board.begin(id, Sites::default(), Arc::new(Mutex::new(Some(browser))));
            assert_eq!(board.take(id), Ok(()));
            assert_eq!(
                board.input(id, &scroll),
                Err(InputRefusal::Browser(told)),
                "{id}"
            );
            assert_eq!(closed.load(Ordering::SeqCst), closes, "{id}");
        }
    }

    #[test]
    fn the_owners_input_is_bounded_and_told_in_their_words() {
        for (input, within) in [
            (OwnerInput::Click { x: 1279, y: 799 }, true),
            (OwnerInput::Click { x: 1280, y: 0 }, false),
            (OwnerInput::Click { x: 0, y: 800 }, false),
            (
                OwnerInput::Type {
                    text: "\u{e9}".repeat(MAX_TYPED_CHARS),
                },
                true,
            ),
            (
                OwnerInput::Type {
                    text: "\u{e9}".repeat(MAX_TYPED_CHARS + 1),
                },
                false,
            ),
            (
                OwnerInput::Key {
                    key: hatchling_core::browser::Key::Enter,
                },
                true,
            ),
            (OwnerInput::Scroll { down: false }, true),
        ] {
            assert_eq!(within_bounds(&input), within, "{input:?}");
        }
        for (input, said) in [
            (OwnerInput::Click { x: 12, y: 34 }, "Clicked at 12, 34"),
            (
                OwnerInput::Type {
                    text: String::from("s3cret"),
                },
                "Typed 6 characters",
            ),
            (
                OwnerInput::Key {
                    key: hatchling_core::browser::Key::Tab,
                },
                "Pressed Tab",
            ),
            (OwnerInput::Scroll { down: true }, "Scrolled down"),
            (OwnerInput::Scroll { down: false }, "Scrolled up"),
        ] {
            assert_eq!(owner_said(&input), said);
        }
    }

    #[test]
    fn a_sign_in_is_kept_only_while_the_owner_drives_with_its_visit_first() {
        let (board, _) = watched();
        let sites = Sites::default();
        sites.grant("idp.example:443");
        sites.grant("a.example:443");
        assert_eq!(
            sites.granted(),
            [
                String::from("a.example:443"),
                String::from("idp.example:443")
            ],
            "in order"
        );
        let _stopped = board.begin("browser-s", sites, Driven::default());
        board.visiting("browser-s", "a.example:443");
        assert_eq!(
            board.sign_in_of("browser-s").map(|(sites, _)| sites),
            Err(ControlRefusal::NotAllowed),
            "the agent drives"
        );
        assert_eq!(board.take("browser-s"), Ok(()));
        assert_eq!(
            board.sign_in_of("browser-s").map(|(sites, _)| sites),
            Ok(vec![
                String::from("a.example:443"),
                String::from("idp.example:443")
            ]),
            "the visit first, then the rest, each once"
        );
        assert_eq!(
            board.sign_in_of("browser-z").map(|(sites, _)| sites),
            Err(ControlRefusal::UnknownSession)
        );
        assert!(board.profile_of("browser-s").is_none());
        board.profiled("browser-s", "profile-1", 2);
        assert_eq!(
            board
                .profile_of("browser-s")
                .map(|(profile, signed_out, _)| (profile, signed_out)),
            Some((String::from("profile-1"), 2))
        );
        board.visiting("browser-z", "x.example:443");
        board.profiled("browser-z", "profile-2", 0);
        assert!(board.profile_of("browser-z").is_none(), "no such browser");
        // Driven by the owner, but nowhere yet; then stopped.
        let _other = board.begin("browser-n", Sites::default(), Driven::default());
        assert_eq!(board.take("browser-n"), Ok(()));
        assert_eq!(
            board.sign_in_of("browser-n").map(|(sites, _)| sites),
            Err(ControlRefusal::NotAllowed),
            "no site visited"
        );
        assert_eq!(board.stop("browser-n"), Ok(()));
        board.visiting("browser-n", "a.example:443");
        assert_eq!(
            board.sign_in_of("browser-n").map(|(sites, _)| sites),
            Err(ControlRefusal::Finished)
        );
    }

    #[test]
    fn a_code_is_given_once_while_it_waits_and_only_for_the_request_that_waits() {
        let (board, _) = watched();
        let _stopped = board.begin("browser-c", Sites::default(), Driven::default());
        assert_eq!(board.code_turn("browser-c", Duration::ZERO), CodeTurn::None);
        assert_eq!(
            board.ask_code("browser-z", 1, "https://a.example"),
            None,
            "no such browser"
        );
        let first = board.ask_code("browser-c", 1, "https://a.example").unwrap();
        let second = board.ask_code("browser-c", 2, "https://a.example").unwrap();
        let code = |text: &str| Concealed::new(text.to_owned());
        assert_eq!(
            board.give_code("browser-c", &first, &code("123")),
            Err(CodeRefusal::NoRequest),
            "the first is gone"
        );
        assert_eq!(
            board.give_code("browser-c", &second, &code("")),
            Err(CodeRefusal::Empty)
        );
        assert_eq!(
            board.give_code("browser-c", &second, &code(&"9".repeat(MAX_CODE_CHARS + 1))),
            Err(CodeRefusal::TooLong)
        );
        assert_eq!(
            board.code_turn("browser-c", Duration::from_millis(20)),
            CodeTurn::Waiting {
                origin: String::from("https://a.example")
            }
        );
        // Given while the agent waits: it wakes with it.
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| board.code_turn("browser-c", Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(
                board.give_code("browser-c", &second, &code("481516")),
                Ok(())
            );
            assert_eq!(
                waiting.join().unwrap(),
                CodeTurn::Given {
                    request: second.clone(),
                    element: 2,
                    origin: String::from("https://a.example"),
                    code: code("481516"),
                }
            );
        });
        assert_eq!(
            board.code_turn("browser-c", Duration::ZERO),
            CodeTurn::None,
            "gone once told"
        );
        assert_eq!(
            board.give_code("browser-c", &second, &code("1")),
            Err(CodeRefusal::NoRequest)
        );
    }

    /// A block's host covers a code asked for a page of it or of a name under
    /// it, answered or not, on every browser: it's gone, the app is told
    /// it's declined, and the op that waited on it goes on. Another site's
    /// stays.
    #[test]
    fn a_blocked_hosts_codes_are_dropped() {
        let (board, bus) = watched();
        let ask = |id: &str, origin: &str| {
            let _stopped = board.begin(id, Sites::default(), Driven::default());
            board.ask_code(id, 1, origin).unwrap()
        };
        ask("browser-a", "https://shop.example");
        let given = ask("browser-b", "https://m.shop.example:8443");
        ask("browser-c", "https://notshop.example");
        let _none = board.begin("browser-d", Sites::default(), Driven::default());
        let code = Concealed::new(String::from("481516"));
        assert_eq!(board.give_code("browser-b", &given, &code), Ok(()));
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| board.code_turn("browser-a", Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(50));
            let since = Instant::now();
            assert_eq!(board.drop_codes("shop.example"), 2);
            assert_eq!(waiting.join().unwrap(), CodeTurn::None);
            assert!(since.elapsed() < Duration::from_secs(5), "woken");
        });
        assert_eq!(board.code_turn("browser-b", Duration::ZERO), CodeTurn::None);
        assert!(matches!(
            board.code_turn("browser-c", Duration::ZERO),
            CodeTurn::Waiting { .. }
        ));
        assert_eq!(
            code_states(&bus),
            [
                CodeState::Asked,
                CodeState::Asked,
                CodeState::Asked,
                CodeState::Declined,
                CodeState::Declined
            ]
        );
        assert_eq!(board.drop_codes("shop.example"), 0);
    }

    /// The code states the stream carried.
    fn code_states(bus: &Bus) -> Vec<CodeState> {
        carried(bus)
            .into_iter()
            .filter_map(|body| {
                if let UiEventBody::BrowserCode { state, .. } = body {
                    Some(state)
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn a_code_is_declined_once_and_expires_unanswered_each_shown_to_the_app() {
        let (board, bus) = watched();
        let _stopped = board.begin("browser-c", Sites::default(), Driven::default());
        let code = |text: &str| Concealed::new(text.to_owned());
        let third = board.ask_code("browser-c", 3, "https://a.example").unwrap();
        assert_eq!(board.decline_code("browser-c", &third), Ok(()));
        assert_eq!(
            board.decline_code("browser-c", &third),
            Err(CodeRefusal::NoRequest),
            "once"
        );
        assert_eq!(
            board.code_turn("browser-c", Duration::ZERO),
            CodeTurn::Declined
        );
        let fourth = board.ask_code("browser-c", 4, "https://a.example").unwrap();
        board.age_code("browser-c");
        assert_eq!(
            board.give_code("browser-c", &fourth, &code("1")),
            Err(CodeRefusal::NoRequest)
        );
        assert_eq!(
            board.code_turn("browser-c", Duration::ZERO),
            CodeTurn::Expired
        );
        board.age_code("browser-z");
        assert_eq!(
            code_states(&bus),
            [
                CodeState::Asked,
                CodeState::Declined,
                CodeState::Asked,
                CodeState::Expired
            ]
        );
        // Answered directly: only the request that waits.
        let fifth = board.ask_code("browser-c", 5, "https://a.example").unwrap();
        assert_eq!(
            board.answer_code("browser-c", "code-other", CodeAnswer::Declined),
            Err(CodeRefusal::NoRequest)
        );
        assert_eq!(
            board.answer_code("browser-c", &fifth, CodeAnswer::Given(code("7"))),
            Ok(())
        );
        board.code_moved(
            "browser-c",
            "code-x",
            "https://a.example",
            CodeState::Filled,
        );
        assert!(matches!(
            carried(&bus).last(),
            Some(UiEventBody::BrowserCode {
                state: CodeState::Filled,
                ..
            })
        ));
    }

    #[test]
    fn a_broker_has_one_board() {
        let config = crate::web_ops::tests::web_config("browser-board");
        assert!(Arc::ptr_eq(&board(&config), &board(&config)));
        let other = crate::web_ops::tests::web_config("browser-board-other");
        assert!(!Arc::ptr_eq(&board(&config), &board(&other)));
    }
}
