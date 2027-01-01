//! The owner's Ideas page: what the agent suggests it could do for them.
//!
//! A suggestion is the agent's words, all of it: a title, what it would do,
//! why it would help, and where in their life. Nothing runs from one. It
//! waits on the page until the owner starts it (the app fills their chat box
//! with it, for them to read and send) or sets it aside.
//!
//! Only a run that speaks to the owner may suggest: a chat turn, or a run
//! for the Ideas page ([`IDEAS_PAGE`], which only the owner can point a
//! schedule at). A scheduled run working for them elsewhere, a hook's or a
//! subagent can't, so a page or message that misleads one of those can't
//! fill the owner's page. At most [`MAX_WAITING`] wait at once.
//!
//! A suggestion is kept only if the broker can check two things of it.
//! What it says it needs is something this install has: the tool groups
//! it names are ones a chat here could be given. And where it says it
//! comes from is there: one of the owner's open goals, by its id, read
//! under the run's own grant to read them. The broker checks what the
//! suggestion says, not what doing it would turn out to take. A run
//! puts at most [`MAX_PER_RUN`] on the page, however it asks.
//!
//! A suggestion that waits doesn't wait for ever. One still waiting
//! [`STALE_SECS`] after it was suggested, or last brought back, is
//! stale; one whose goal has been closed or removed has lost its
//! source. Both are the broker's findings, made when the owner's app
//! lists the page (staleness also when a run suggests), kept on the
//! page with why, and no longer counted as waiting. The agent has no
//! way to retire, set aside or remove a suggestion. The owner brings a
//! stale one back; one whose goal is closed stays as it is.
//!
//! The owner may keep for later what they asked in a chat whose run ran
//! out of steps ([`keep`]): a card in their own words, offered by the
//! hub while that conversation is open and kept only by their press.
//! No model writes it, and the agent has no op that keeps one. The card
//! also holds the run's own last answer, where it said it stopped, as
//! the agent wrote it (`run_said`): a claim the broker keeps apart from
//! the owner's words and never checks. Nothing gives it to a run: a run
//! started from the card is given the owner's words alone, and finds
//! for itself where things stand.
//!
//! A suggestion the owner started is answered when the run in the
//! conversation they started for it answers them, with steps to spare
//! ([`conversation_answered`]). Which conversation that is, the owner's
//! app says as it starts one; the hub keeps it in memory alone, so
//! after a restart a started suggestion stays started. The broker
//! knows an answer was shown, not that the idea was carried out. The
//! card keeps which run it was, for the owner's app to open: the run is
//! kept, never the conversation's number, which begins again with the
//! hub. Started again or brought back, the card is no longer answered,
//! and the run goes.
//!
//! The page is listed as it is kept, the newest first. Every idea kept
//! now has a source and goes on top, so those with a source come before
//! any kept before sources were, with nothing to sort.
//!
//! The page is one file in the broker's directory of the owner's records
//! (`<scheduler dir>.owner/ideas`), `0600`, rewritten whole through a
//! sibling `.next` file: the newest [`MAX_KEPT`]. What became of each
//! idea, from when it was put on the page, is kept beside it
//! ([`crate::idea_signals`]), once the page is written. What a card the page
//! lets go told is kept beside it too (`ideas-let-go`, the newest
//! [`MAX_LET_GO`]), so the memory loop knows an idea's words from the
//! owner's after it's gone ([`ideas`]).

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hatchling_core::run_tools::ToolGroup;
use hatchling_core::ui::{
    AnsweredIn, GoalOp, GoalResult, GoalState, Suggestion, SuggestionOp, SuggestionResult,
    SuggestionSource, SuggestionState,
};
use hatchling_core::{SuggestOp, SuggestResult, SuggestedFrom};
use hatchling_goals::{FeedBody, FeedQuery, GoalId, StatusFilter};
use hatchling_memory::MemoryPrincipal;

pub use hatchling_core::ui::IDEAS_PAGE;

use crate::Config;
use crate::api_ops::LOCAL_CHAT;
use crate::config::GoalsAction;
use crate::idea_signals::Event;
use crate::idea_words::{Ideas, plain};

/// How many suggestions the page keeps: the newest.
pub const MAX_KEPT: usize = 100;

/// How many may wait for the owner at once.
pub const MAX_WAITING: usize = 60;

/// How long a suggestion waits before it is stale: fourteen days.
pub const STALE_SECS: i64 = 14 * 24 * 60 * 60;

/// How many one run may put on the page.
pub const MAX_PER_RUN: usize = 3;

/// The longest title, in characters.
pub const MAX_TITLE_CHARS: usize = 80;

/// The longest summary, and the longest reason, in bytes.
pub const MAX_TEXT_BYTES: usize = 400;

/// The largest page file read.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// What the page let go, beside it: what its cards told, for the memory
/// loop (#1458), never shown.
const LET_GO_FILE: &str = "ideas-let-go";

/// What [`LET_GO_FILE`] is renamed to once it's damaged: the last one. While
/// it's there, what the memory loop finds waits, until it has read all that
/// was said before ([`drop_set_aside`]).
const SET_ASIDE_FILE: &str = "ideas-let-go.damaged";

/// How many cards past [`MAX_KEPT`] the owner may keep while what the page
/// lets go can't be kept.
const MAX_OVER: usize = 20;

/// What the agent is told of an idea it has when the page is full, and what
/// it would let go can't be kept.
const NO_ROOM: &str = "The Ideas page is full, and Hatchling couldn't put an old card away to make room for this one: it isn't kept. Hatchling's log says why.";

/// How many cards that is kept of: the newest.
const MAX_LET_GO: usize = 1000;

/// The largest file of it read: that many, each as long as may be, and
/// written the longest way.
const MAX_LET_GO_BYTES: u64 = 8_388_608;

/// The prefix of a suggestion's id.
const ID_PREFIX: &str = "idea-";

/// Serializes the broker's writers.
static WRITES: Mutex<()> = Mutex::new(());

/// What an Ideas page run is told: suggest ideas grounded in what the
/// agent can read about the owner.
#[must_use]
pub fn task(prompt: &str) -> String {
    format!(
        "Suggest ideas for the owner's Ideas page by calling idea_suggest, once per idea. Only ideas given to idea_suggest reach the page: anything you write in your answer is thrown away, unseen. They asked for this:\n\n{prompt}\n\nFirst read their open goals with your tools. Then call idea_suggest up to three times, one idea each: things Hatchling could do for them with the tools and settings it has here, that they haven't asked for. Every idea comes from one of their open goals: give that goal's id as from, exactly as it was shown to you, and say in needs which of your tools doing it would use. An idea with no open goal behind it, or that needs what this install doesn't have, isn't kept. If they have no open goals, or none of them suggests anything, call nothing: no ideas is a good answer. Say why in their terms, and don't invent facts about them. After the calls, answer in one short sentence."
    )
}

/// What this install has for an agent to work with, whoever asks: the
/// tool groups a chat here could be given. `room` says whether there is
/// a Room to offer.
///
/// It is what an idea's needs are held to. It is read from the
/// install's settings, as a run's session has them, and from no run's
/// own grants: the owner starts an idea in a chat of their own.
#[must_use]
pub(crate) fn here(config: &Config, browser: bool, room: bool) -> BTreeSet<ToolGroup> {
    let kept = config
        .scheduler
        .followup
        .as_ref()
        .is_some_and(|run| !run.root.as_os_str().is_empty());
    [
        (ToolGroup::Web, config.web.enabled),
        (ToolGroup::Search, config.web.search),
        (ToolGroup::Browser, browser),
        (ToolGroup::Skills, config.skills.is_enabled()),
        (ToolGroup::Goals, !config.goals.root.as_os_str().is_empty()),
        (
            ToolGroup::Memory,
            !config.memory.root.as_os_str().is_empty(),
        ),
        (ToolGroup::Schedule, kept || config.scheduler.enabled()),
        (ToolGroup::Suggest, kept || config.scheduler.enabled()),
        (ToolGroup::Room, room),
        (ToolGroup::Files, room && hands_over(config)),
    ]
    .into_iter()
    .filter_map(|(group, on)| on.then_some(group))
    .collect()
}

/// What an install without `group` is said to lack, to the agent.
const fn lacking(group: ToolGroup) -> &'static str {
    match group {
        ToolGroup::Web => "no way to read web pages",
        ToolGroup::Search => "no web search",
        ToolGroup::Browser => "no browser",
        ToolGroup::Skills => "no skills",
        ToolGroup::Goals => "no goals list",
        ToolGroup::Memory => "no memory",
        ToolGroup::Schedule => "no scheduled work",
        ToolGroup::Suggest => "no Ideas page",
        ToolGroup::Room => "no computer of its own",
        ToolGroup::Files => "no way to hand the owner a file",
    }
}

/// Whether files may be handed over here: the operator gave the broker a
/// Library (WO-041).
fn hands_over(config: &Config) -> bool {
    !config.scheduler.library.as_os_str().is_empty()
}

/// One of the owner's goals, as a suggestion's source is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GoalFound {
    /// It is there and open, with this title.
    Open(String),
    /// It is there, and closed.
    Closed,
    /// The owner has no such goal.
    Absent,
    /// The run asking may not read the owner's goals.
    Hidden,
    /// The goals couldn't be read.
    Unread,
}

/// The owner's goal `id`, as a run under `config` may see it: read only
/// under the run's own grant to read their goals.
pub(crate) fn goal_found(config: &Config, principal: &MemoryPrincipal, id: &str) -> GoalFound {
    if !config.goals.grants.contains(&GoalsAction::QueryGoals) {
        return GoalFound::Hidden;
    }
    let Ok(id) = id.parse::<GoalId>() else {
        return GoalFound::Absent;
    };
    let every = FeedQuery::Goals {
        status: StatusFilter::Any,
        updated_since_secs: None,
        after: None,
    };
    let Some(goals) = crate::goals_ops::read_feed(&config.goals, &config.memory, principal, &every)
    else {
        return GoalFound::Unread;
    };
    goals
        .iter()
        .find_map(|item| match item.body() {
            FeedBody::Goal(goal) if goal.id == id => Some(if goal.is_open() {
                GoalFound::Open(goal.title.clone())
            } else {
                GoalFound::Closed
            }),
            FeedBody::Goal(_) | FeedBody::Tracking(_) | FeedBody::Memory(_) => None,
        })
        .unwrap_or(GoalFound::Absent)
}

/// What a suggestion is checked against, as the broker finds it.
pub(crate) struct Ground<'a> {
    /// The run suggesting, as the owner's Activity names it.
    pub run: &'a str,
    /// What this install has ([`here`]).
    pub here: &'a BTreeSet<ToolGroup>,
    /// Looks up one of the owner's goals by its id ([`goal_found`]).
    pub goal: &'a dyn Fn(&str) -> GoalFound,
    /// The time now.
    pub now: hatchling_scheduler::Timestamp,
}

/// Retires what waits on `page` and shouldn't: a suggestion whose goal
/// isn't among the owner's `open` goals has lost its source, and one
/// that has waited more than [`STALE_SECS`] at `now` is stale. With no
/// `open` goals known (a run can't ask, or they couldn't be read) no
/// source is judged. Returns what it retired, as it now stands.
fn retire(
    page: &mut [Suggestion],
    now: hatchling_scheduler::Timestamp,
    open: Option<&BTreeSet<String>>,
) -> Vec<Suggestion> {
    let mut retired = Vec::new();
    for kept in page
        .iter_mut()
        .filter(|kept| kept.state == SuggestionState::Suggested)
    {
        let gone = open.is_some_and(|open| {
            kept.source
                .as_ref()
                .and_then(goal_id)
                .is_some_and(|id| !open.contains(id))
        });
        let stale = kept
            .suggested_at
            .parse::<hatchling_scheduler::Timestamp>()
            .is_ok_and(|since| now.as_second().saturating_sub(since.as_second()) > STALE_SECS);
        if gone {
            kept.state = SuggestionState::SourceGone;
        } else if stale {
            kept.state = SuggestionState::Stale;
        } else {
            continue;
        }
        retired.push(kept.clone());
    }
    retired
}

/// Keeps, beside the page at `path`, that each of `retired` was retired
/// at `now`: stale, or its source gone.
fn record_retired(path: &Path, retired: &[Suggestion], now: hatchling_scheduler::Timestamp) {
    for kept in retired {
        let event = if kept.state == SuggestionState::SourceGone {
            Event::SourceGone
        } else {
            Event::Stale
        };
        crate::idea_signals::record(path, kept, event, now);
    }
}

/// The ids of the owner's open goals, as their own goals page reads
/// them; none when the broker keeps no goals or couldn't read them.
fn open_goals(config: &Config) -> Option<BTreeSet<String>> {
    match crate::goal_ops::handle_goal_op(config, &GoalOp::List) {
        GoalResult::Listed { goals } => Some(
            goals
                .into_iter()
                .filter(|goal| goal.state == GoalState::Open)
                .map(|goal| goal.id)
                .collect(),
        ),
        GoalResult::Saved { .. }
        | GoalResult::NotFound
        | GoalResult::AlreadyClosed
        | GoalResult::Rejected
        | GoalResult::LimitReached
        | GoalResult::Off
        | GoalResult::Failed => None,
    }
}

/// Puts `op` on the owner's Ideas page, if the session `config` serves
/// speaks to the owner, the install has what the idea needs, and the
/// goal it comes from is one the run `run` may read and is open.
///
/// A run's own config is scoped: it doesn't name the schedule store. The
/// run's follow-up scope does, as the broker set it when it started the
/// run, so the page is found from there.
#[must_use]
pub fn suggest(
    config: &Config,
    principal: &MemoryPrincipal,
    run: &str,
    op: &SuggestOp,
) -> SuggestResult {
    let here = here(
        config,
        crate::browser_ops::configured().is_some(),
        crate::room_ops::open(),
    );
    let ground = Ground {
        run,
        here: &here,
        goal: &|id| goal_found(config, principal, id),
        now: hatchling_scheduler::Timestamp::now(),
    };
    let result = suggest_from(config, &ground, op);
    match &result {
        SuggestResult::Suggested => tracing::info!("an idea was suggested for the Ideas page"),
        SuggestResult::Unasked { reason } => {
            tracing::info!(%reason, "an idea wasn't kept on the Ideas page");
        }
    }
    result
}

/// Why an idea that says it needs `needs` isn't kept on an install that
/// has `here`; none when it has all of them, each named once.
fn unmet(needs: &[ToolGroup], here: &BTreeSet<ToolGroup>) -> Option<String> {
    let named: BTreeSet<ToolGroup> = needs.iter().copied().collect();
    if named.len() != needs.len() {
        return Some(String::from("Name each thing the idea needs once."));
    }
    let lacks: Vec<&str> = named
        .iter()
        .filter(|group| !here.contains(group))
        .map(|group| lacking(*group))
        .collect();
    (!lacks.is_empty()).then(|| {
        format!(
            "Hatchling can't do that on this install: it has {}. Suggest only what it can do with what it has here.",
            lacks.join(" and ")
        )
    })
}

/// The source of an idea that says it comes from `from`, as `ground`
/// finds it; or why it isn't kept.
fn sourced(from: &SuggestedFrom, ground: &Ground<'_>) -> Result<SuggestionSource, &'static str> {
    let SuggestedFrom::Goal(id) = from;
    match (ground.goal)(id) {
        GoalFound::Open(title) => Ok(SuggestionSource::Goal {
            id: id.clone(),
            title,
        }),
        GoalFound::Closed => {
            Err("That goal is closed: an idea comes from one of the owner's open goals.")
        }
        GoalFound::Absent => Err(
            "The owner has no goal with that id. Read their goals, and give one's id exactly as it is shown.",
        ),
        GoalFound::Hidden => {
            Err("This run may not read the owner's goals, so it can't suggest an idea from one.")
        }
        GoalFound::Unread => Err("Hatchling couldn't read the owner's goals; its log says why."),
    }
}

fn suggest_from(config: &Config, ground: &Ground<'_>, op: &SuggestOp) -> SuggestResult {
    let unasked = |reason: &str| SuggestResult::Unasked {
        reason: reason.to_owned(),
    };
    let Some(run) = config
        .scheduler
        .followup
        .as_ref()
        .filter(|run| run.channel == "local" || run.channel == IDEAS_PAGE)
        // Not from a side chat yet (WO-078), nor from what one asked to have
        // done later: the page is read by the main chat's runs.
        .filter(|_| config.scheduler.asked_in.is_none())
    else {
        return unasked("Only a chat, or a run for the Ideas page, may suggest ideas.");
    };
    if run.root.as_os_str().is_empty() {
        return unasked("Hatchling keeps no Ideas page here: scheduled work is off.");
    }
    let SuggestOp::Suggest {
        title,
        summary,
        why,
        area,
        needs,
        from,
    } = op;
    let (title, summary, why) = (title.trim(), summary.trim(), why.trim());
    if title.is_empty() || summary.is_empty() || why.is_empty() {
        return unasked("A suggestion needs a title, what it would do, and why.");
    }
    if title.chars().count() > MAX_TITLE_CHARS
        || summary.len() > MAX_TEXT_BYTES
        || why.len() > MAX_TEXT_BYTES
    {
        return unasked(
            "Say it in fewer words: a title of 80 characters, and 400 bytes each for what and why.",
        );
    }
    if let Some(reason) = unmet(needs, ground.here) {
        return unasked(&reason);
    }
    let source = match sourced(from, ground) {
        Ok(source) => source,
        Err(reason) => return unasked(reason),
    };
    let Ok(suggestion_id) = crate::approval::random_hex(ID_PREFIX) else {
        tracing::error!("suggestion id entropy unavailable");
        return unasked("Hatchling couldn't keep it; its log says why.");
    };
    // Where `SchedulerConfig::ideas_log` puts it, for the broker's store.
    let path = crate::config::owner_dir_of(&run.root).join("ideas");
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut page = match read(&path) {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be read");
            return unasked("Hatchling couldn't keep it; its log says why.");
        }
    };
    // What has waited too long no longer waits: a run can't ask after the
    // owner's goals, so no source is judged here.
    let retired = retire(&mut page, ground.now, None);
    let waiting = || {
        page.iter()
            .filter(|kept| kept.state == SuggestionState::Suggested)
    };
    if waiting().any(|kept| kept.title.to_lowercase() == title.to_lowercase()) {
        return unasked("It's already on the Ideas page.");
    }
    if waiting().count() >= MAX_WAITING {
        return unasked("The Ideas page is full of ideas the owner hasn't looked at yet.");
    }
    // Whatever became of them since: three is what one run may add.
    if page.iter().filter(|kept| kept.run == ground.run).count() >= MAX_PER_RUN {
        return unasked("This run has put three ideas on the page: that is all one run may.");
    }
    let suggested = Suggestion {
        suggestion_id,
        title: title.to_owned(),
        summary: summary.to_owned(),
        why: why.to_owned(),
        area: *area,
        suggested_at: ground.now.to_string(),
        state: SuggestionState::Suggested,
        needs: needs.clone(),
        source: Some(source),
        run: ground.run.to_owned(),
        run_said: None,
        answered_in: None,
    };
    page.insert(0, suggested.clone());
    if let Err(error) = trim(&path, &mut page) {
        tracing::warn!(%error, "what the Ideas page lets go couldn't be kept: an idea is refused");
        return unasked(NO_ROOM);
    }
    match write(&path, &page) {
        Ok(()) => {
            record_retired(&path, &retired, ground.now);
            crate::idea_signals::record(&path, &suggested, Event::Suggested, ground.now);
            SuggestResult::Suggested
        }
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be written");
            unasked("Hatchling couldn't keep it; its log says why.")
        }
    }
}

/// Keeps the page to [`MAX_KEPT`]: what the owner set aside or started
/// goes before what waits for them, the oldest first. What the cards it lets
/// go told is kept beside the page at `path` first.
///
/// # Errors
///
/// That couldn't be kept: `page` is as it was, too long by a card or more.
fn trim(path: &Path, page: &mut Vec<Suggestion>) -> std::io::Result<()> {
    let mut trimmed = page.clone();
    let mut gone = Vec::new();
    while trimmed.len() > MAX_KEPT {
        let oldest_done = trimmed
            .iter()
            .rposition(|kept| kept.state != SuggestionState::Suggested);
        let index = oldest_done.unwrap_or(trimmed.len() - 1);
        gone.push(trimmed.remove(index));
    }
    let_go(path, &gone)?;
    *page = trimmed;
    Ok(())
}

/// Does `op`, the owner's, on their Ideas page, retiring first what
/// waits there and shouldn't. `hub` holds the chat, whose conversation is
/// no longer one for an idea started again.
#[must_use]
pub fn handle(
    config: &Config,
    hub: Option<&hatchling_channel::LocalHub>,
    op: &SuggestionOp,
) -> SuggestionResult {
    let now = hatchling_scheduler::Timestamp::now();
    handle_at(config, hub, op, now, &|| open_goals(config))
}

/// [`handle`] at `now`, with the owner's open goals as `open` reads
/// them: asked only when the page is listed, or a suggestion whose
/// source was gone is brought back.
pub(crate) fn handle_at(
    config: &Config,
    hub: Option<&hatchling_channel::LocalHub>,
    op: &SuggestionOp,
    now: hatchling_scheduler::Timestamp,
    open: &dyn Fn() -> Option<BTreeSet<String>>,
) -> SuggestionResult {
    if !config.scheduler.enabled() {
        return SuggestionResult::Off;
    }
    let path = config.scheduler.ideas_log();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut page = match read(&path) {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be read");
            return SuggestionResult::Failed;
        }
    };
    let (id, state, event) = match op {
        SuggestionOp::List => {
            // A page that can't be written back is still shown as it
            // stands: the next reading finds the same.
            let retired = retire(&mut page, now, open().as_ref());
            if !retired.is_empty() {
                match write(&path, &page) {
                    Ok(()) => record_retired(&path, &retired, now),
                    Err(error) => tracing::warn!(%error, "the Ideas page couldn't be written"),
                }
            }
            return SuggestionResult::Listed { suggestions: page };
        }
        SuggestionOp::Start { id } => (id, SuggestionState::Started, Event::Fired),
        SuggestionOp::Dismiss { id } => (id, SuggestionState::Dismissed, Event::Dismissed),
        SuggestionOp::Restore { id } => (id, SuggestionState::Suggested, Event::Restored),
        // What a chat offers to keep is the hub's: kept through `keep`.
        SuggestionOp::Keep { .. } => return SuggestionResult::NotFound,
    };
    let Some(kept) = page.iter_mut().find(|kept| &kept.suggestion_id == id) else {
        return SuggestionResult::NotFound;
    };
    if state == SuggestionState::Suggested {
        // Brought back, it waits anew; but not while what it came from
        // is still gone: it is answered as it stands.
        if kept.state == SuggestionState::SourceGone && still_gone(kept, open().as_ref()) {
            return SuggestionResult::Changed {
                suggestion: Box::new(kept.clone()),
            };
        }
        kept.suggested_at = now.to_string();
    }
    if state != SuggestionState::Dismissed {
        // Its answer was to the last time it was started.
        kept.answered_in = None;
    }
    kept.state = state;
    let suggestion = kept.clone();
    match write(&path, &page) {
        Ok(()) => {
            // Started again, it's answered in the conversation the owner
            // starts for it next: not by a run still at work in this one.
            // Forgotten here, before that conversation begins, though the
            // app asks for it second and may not get it: the run could
            // answer in between, the idea would then stand answered, and
            // the new conversation wouldn't be for it. When none begins,
            // the idea stays started, and the owner can start it again.
            if let (SuggestionState::Started, Some(hub)) = (state, hub) {
                hub.forget_started_for(id);
            }
            crate::idea_signals::record(&path, &suggestion, event, now);
            SuggestionResult::Changed {
                suggestion: Box::new(suggestion),
            }
        }
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be written");
            SuggestionResult::Failed
        }
    }
}

/// Whether the owner has started the suggestion `id` and it stands as
/// they left it: what a new conversation may be started for.
#[must_use]
pub(crate) fn is_started(config: &Config, id: &str) -> bool {
    if !config.scheduler.enabled() {
        return false;
    }
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    read(&config.scheduler.ideas_log()).is_ok_and(|page| {
        page.iter()
            .any(|kept| kept.suggestion_id == id && kept.state == SuggestionState::Started)
    })
}

/// What the app puts in the owner's chat box for the suggestion `id`: its
/// title and what it would do, as `ideaText` writes them. Empty when it
/// isn't on the page.
#[must_use]
pub(crate) fn words_of(config: &Config, id: &str) -> String {
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    read(&config.scheduler.ideas_log())
        .ok()
        .and_then(|page| page.into_iter().find(|kept| kept.suggestion_id == id))
        .map(|kept| format!("{}: {}", kept.title, kept.summary))
        .unwrap_or_default()
}

/// Whether `answered` names a run, and the one chat there is: what the
/// broker writes, and all that's read back.
fn names_an_answer(answered: &AnsweredIn) -> bool {
    !answered.run.is_empty()
        && crate::library::is_reply(&answered.run)
        && answered.chat_id == LOCAL_CHAT
}

/// A run answered the owner in the local chat's `conversation`, was
/// shown, and had steps to spare: the suggestion that conversation was
/// started for, if it was for one and the owner left it started, is
/// answered, and names the run, when it has a name. Says whether one was.
pub(crate) fn conversation_answered(
    config: &Config,
    hub: &hatchling_channel::LocalHub,
    conversation: u64,
    run: Option<&str>,
) -> bool {
    if !config.scheduler.enabled() {
        return false;
    }
    let path = config.scheduler.ideas_log();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    // Asked with the page held: an idea started again as this waited is
    // no longer what the conversation was started for.
    let Some(id) = hub.started_for(conversation) else {
        return false;
    };
    let Ok(mut page) = read(&path) else {
        return false;
    };
    let Some(kept) = page
        .iter_mut()
        .find(|kept| kept.suggestion_id == id && kept.state == SuggestionState::Started)
    else {
        return false;
    };
    kept.state = SuggestionState::Answered;
    kept.answered_in = run
        .map(|run| AnsweredIn {
            run: run.to_owned(),
            chat_id: String::from(LOCAL_CHAT),
        })
        .filter(names_an_answer);
    let answered = kept.clone();
    match write(&path, &page) {
        Ok(()) => {
            crate::idea_signals::record(
                &path,
                &answered,
                Event::Answered,
                hatchling_scheduler::Timestamp::now(),
            );
            tracing::info!("an idea the owner started was answered");
            true
        }
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be written");
            false
        }
    }
}

/// What a card kept from a chat is called, in the broker's words: what it
/// would do is the owner's own.
pub const KEPT_TITLE: &str = "Pick up where a chat stopped";

/// [`KEPT_TITLE`] as starting the card puts it before what the owner asked.
pub(crate) const KEPT_TITLE_AS_STARTED: &str = "Pick up where a chat stopped: ";

/// Why a card kept from a chat is on the page, in the broker's words.
pub const KEPT_WHY: &str =
    "You asked for this in a chat, and its run stopped before it finished. You kept it for later.";

/// What ends words cut short to fit a card.
const ELLIPSIS: &str = "\u{2026}";

/// What the owner said, as a card kept from a chat holds it: trimmed, and
/// at most [`MAX_TEXT_BYTES`], cut short at a character with an
/// ellipsis.
#[must_use]
pub fn kept_words(said: &str) -> String {
    let said = said.trim();
    if said.len() <= MAX_TEXT_BYTES {
        return said.to_owned();
    }
    // The last character boundary that leaves room for the ellipsis.
    let room = MAX_TEXT_BYTES - ELLIPSIS.len();
    let end = (0..=room)
        .rev()
        .find(|&end| said.is_char_boundary(end))
        .unwrap_or_default();
    format!(
        "{}{ELLIPSIS}",
        said.get(..end).unwrap_or_default().trim_end()
    )
}

/// Keeps for later what the owner asked in the chat run `run`, whose
/// answer ran out of steps: a card in their own words, waiting on the
/// page. Only what `hub` offers, in the conversation open now: nothing
/// after a new conversation or a restart. The offer goes once the card
/// is kept. The cap on waiting ideas is the agent's: what the owner
/// keeps isn't refused for it.
pub(crate) fn keep(
    config: &Config,
    hub: Option<&hatchling_channel::LocalHub>,
    run: &str,
) -> SuggestionResult {
    keep_at(config, hub, run, hatchling_scheduler::Timestamp::now())
}

/// [`keep`] at `now`.
fn keep_at(
    config: &Config,
    hub: Option<&hatchling_channel::LocalHub>,
    run: &str,
    now: hatchling_scheduler::Timestamp,
) -> SuggestionResult {
    if !config.scheduler.enabled() {
        return SuggestionResult::Off;
    }
    let Some(hub) = hub else {
        return SuggestionResult::NotFound;
    };
    let Some((words, run_said)) = hub.offer_of(run).filter(|(words, _)| !words.is_empty()) else {
        return SuggestionResult::NotFound;
    };
    let path = config.scheduler.ideas_log();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut page = match read(&path) {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be read");
            return SuggestionResult::Failed;
        }
    };
    let Ok(suggestion_id) = crate::approval::random_hex(ID_PREFIX) else {
        tracing::error!("suggestion id entropy unavailable");
        return SuggestionResult::Failed;
    };
    let suggestion = Suggestion {
        suggestion_id,
        title: String::from(KEPT_TITLE),
        summary: words,
        why: String::from(KEPT_WHY),
        area: hatchling_core::SuggestionArea::Productivity,
        suggested_at: now.to_string(),
        state: SuggestionState::Suggested,
        needs: Vec::new(),
        source: Some(SuggestionSource::Chat),
        run: run.to_owned(),
        run_said: Some(run_said).filter(|said| !said.is_empty()),
        answered_in: None,
    };
    page.insert(0, suggestion.clone());
    if let Err(error) = trim(&path, &mut page) {
        // Theirs, so there's room past the page's end: for so many, as one
        // too large to read would be worse.
        let kept = page.len() <= MAX_KEPT + MAX_OVER;
        tracing::warn!(%error, kept, "what the Ideas page lets go couldn't be kept: every card stays");
        if !kept {
            return SuggestionResult::Failed;
        }
    }
    match write(&path, &page) {
        Ok(()) => {
            hub.withdraw(run);
            crate::idea_signals::record(&path, &suggestion, Event::Kept, now);
            tracing::info!("the owner kept an unfinished chat for later");
            SuggestionResult::Changed {
                suggestion: Box::new(suggestion),
            }
        }
        Err(error) => {
            tracing::warn!(%error, "the Ideas page couldn't be written");
            SuggestionResult::Failed
        }
    }
}

/// The goal `source` names, if it is one: what the owner kept from a
/// chat is theirs, with no goal to lose.
fn goal_id(source: &SuggestionSource) -> Option<&str> {
    match source {
        SuggestionSource::Goal { id, .. } => Some(id),
        SuggestionSource::Chat => None,
    }
}

/// Whether `kept`'s source is still gone, with the owner's open goals
/// as `open`: it is unless its goal is among them. A suggestion with no
/// source has none to be gone.
fn still_gone(kept: &Suggestion, open: Option<&BTreeSet<String>>) -> bool {
    kept.source
        .as_ref()
        .and_then(goal_id)
        .is_some_and(|id| !open.is_some_and(|open| open.contains(id)))
}

/// What `idea` puts in the owner's chat box when they start it that isn't
/// theirs, each as [`plain`] writes it: its title and its summary, which are
/// the agent's words, whatever it had read (#1458).
///
/// Of a card the owner kept from a chat, the summary is what they had asked:
/// theirs, unless it was cut short to fit, when it may be a paste's
/// beginning, too short to be told as one, or a line of it quotes someone.
fn tells(idea: &Suggestion) -> Vec<String> {
    // Kept again after it was started, it begins with the card's title.
    let quotes =
        |line: &str| crate::memory_loop::quotes(line.trim_start_matches(KEPT_TITLE_AS_STARTED));
    let said = if idea.source != Some(SuggestionSource::Chat) {
        vec![format!("{}:", plain(&idea.title)), plain(&idea.summary)]
    } else if idea.summary.ends_with(ELLIPSIS) || idea.summary.lines().any(quotes) {
        vec![plain(&idea.summary)]
    } else {
        Vec::new()
    };
    said.into_iter()
        .filter(|phrase| !matches!(phrase.as_str(), "" | ":"))
        .collect()
}

/// The words of the agent's ideas (#1458): of each card on the page, and of
/// those it let go, what starting one puts in the owner's chat box that isn't
/// theirs.
///
/// # Errors
///
/// The page, or what it let go, couldn't be read: which, and why, without a
/// word of it.
pub(crate) fn ideas(scheduler: &crate::SchedulerConfig) -> std::io::Result<Ideas> {
    if !scheduler.enabled() {
        return Ok(Ideas::none());
    }
    let (page, gone) = read_both(&scheduler.ideas_log()).map_err(|unread| {
        std::io::Error::other(format!("{}: {}", unread.path.display(), unread.error))
    })?;
    Ok(Ideas::of(page.iter().map(tells).chain(gone)))
}

/// A record of the page's that couldn't be read.
pub(crate) struct Unread {
    /// Which.
    pub(crate) path: std::path::PathBuf,
    /// Why, without a word of it.
    pub(crate) error: std::io::Error,
}

/// The page at `page`, and what it let go: or the first of the two that
/// couldn't be read.
fn read_both(page: &Path) -> Result<(Vec<Suggestion>, Vec<Vec<String>>), Unread> {
    let unread = |path: &Path, error| Unread {
        path: path.to_path_buf(),
        error,
    };
    // The page first: a card is kept as let go before it leaves it.
    let cards = read(page).map_err(|error| unread(page, error))?;
    let gone = let_go_beside(page);
    let told = read_let_go(&gone).map_err(|error| unread(&gone, error))?;
    Ok((cards, told))
}

/// The first of the page at `page` and what it let go that can't be read,
/// for `doctor`.
pub(crate) fn unread(page: &Path) -> Option<Unread> {
    read_both(page).err()
}

/// What the page at `page` let go, beside it.
fn let_go_beside(page: &Path) -> std::path::PathBuf {
    page.with_file_name(LET_GO_FILE)
}

/// Where what the page at `page` let go is set aside, once it's damaged.
pub(crate) fn set_aside_beside(page: &Path) -> std::path::PathBuf {
    page.with_file_name(SET_ASIDE_FILE)
}

/// When the damaged record of what the page let go was set aside, as the file
/// system says it: none when there's none. Another set aside in its place has
/// a time of its own.
///
/// # Errors
///
/// Whether there's one can't be told.
pub(crate) fn set_aside(scheduler: &crate::SchedulerConfig) -> std::io::Result<Option<(i64, i64)>> {
    use std::os::unix::fs::MetadataExt as _;
    if !scheduler.enabled() {
        return Ok(None);
    }
    match set_aside_beside(&scheduler.ideas_log()).symlink_metadata() {
        Ok(file) => Ok(Some((file.ctime(), file.ctime_nsec()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Removes the damaged record set aside at `when`, now that the memory loop
/// has read all that was said before: never one set aside since.
///
/// # Errors
///
/// It's there still.
pub(crate) fn drop_set_aside(
    scheduler: &crate::SchedulerConfig,
    when: (i64, i64),
) -> std::io::Result<()> {
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    if set_aside(scheduler)? == Some(when) {
        std::fs::remove_file(set_aside_beside(&scheduler.ideas_log()))?;
        tracing::info!(
            "the memory loop has read what was said before the Ideas page's damaged record was set aside: that's removed"
        );
    }
    Ok(())
}

/// Why JSON the broker keeps didn't read: never its words, which `error`
/// itself may say.
fn unreadable(error: &serde_json::Error) -> std::io::Error {
    error.io_error_kind().map_or_else(
        || {
            damaged(&format!(
                "damaged at line {}, column {}",
                error.line(),
                error.column()
            ))
        },
        Into::into,
    )
}

/// A file that was read, and isn't what the broker wrote: `what`.
fn damaged(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned())
}

/// What the page let go, kept at `path`, the oldest first: for each card,
/// what [`tells`] says of it. None when there's no file yet.
fn read_let_go(path: &Path) -> std::io::Result<Vec<Vec<String>>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() > MAX_LET_GO_BYTES {
        return Err(damaged("too large to read"));
    }
    serde_json::from_reader(std::io::BufReader::new(file)).map_err(|error| unreadable(&error))
}

/// Keeps what `gone`, which the page at `page` is letting go, told. What was
/// kept so before, when it's damaged, is set aside and begun anew: nothing
/// would mend it, and no card could be let go again.
fn let_go(page: &Path, gone: &[Suggestion]) -> std::io::Result<()> {
    let told: Vec<Vec<String>> = gone
        .iter()
        .map(tells)
        .filter(|told| !told.is_empty())
        .collect();
    if told.is_empty() {
        return Ok(());
    }
    let path = let_go_beside(page);
    let mut kept = match read_let_go(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            std::fs::rename(&path, set_aside_beside(page))?;
            tracing::warn!(%error, "what the Ideas page let go is damaged: it's set aside as {SET_ASIDE_FILE}, and begun anew");
            Vec::new()
        }
        read => read?,
    };
    kept.extend(told);
    let over = kept.len().saturating_sub(MAX_LET_GO);
    kept.drain(..over);
    write(&path, &kept)
}

/// The page at `path`: none when there's no file yet, or it's empty. A
/// card that names as its answer what isn't one names none.
fn read(path: &Path) -> std::io::Result<Vec<Suggestion>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    if len > MAX_FILE_BYTES {
        return Err(damaged("too large to read"));
    }
    // The install makes the file empty, for the broker's user to write.
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut page: Vec<Suggestion> = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|error| unreadable(&error))?;
    for kept in &mut page {
        kept.answered_in = kept.answered_in.take().filter(names_an_answer);
    }
    Ok(page)
}

/// Writes `page` at `path`, whole, through a sibling `.next` file.
fn write<T: serde::Serialize>(path: &Path, page: &[T]) -> std::io::Result<()> {
    crate::kept_log::ensure_parent(path)?;
    let next = crate::kept_log::next_path(path);
    let text = serde_json::to_vec(page)?;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?;
    file.write_all(&text)?;
    file.sync_all()?;
    std::fs::rename(&next, path)
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the chat's and the API's tests put ideas on a page"
)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::config::FollowupScope;
    use hatchling_core::SuggestionArea;

    /// A run that answered, as the broker names one.
    const RUN: &str = "run-0123456789abcdef01234567";

    pub(crate) fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-ideas-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A config whose scheduler keeps its store in `dir`, for a run
    /// delivering to `channel`, or for no run. A run's own config doesn't
    /// name the store, as [`crate::run_launcher::scoped_config`] makes it:
    /// only its follow-up scope does.
    pub(crate) fn config(dir: &Path, channel: Option<&str>) -> Config {
        let mut config =
            crate::api_auth::tests::owner_config(Some(&dir.join("schedules").to_string_lossy()));
        config.scheduler.followup = channel.map(|channel| FollowupScope {
            root: config.scheduler.root.clone(),
            run: String::from("run-1"),
            grants: Vec::new(),
            channel: channel.to_owned(),
            depth: 0,
            ask: String::new(),
        });
        config
    }

    fn idea(title: &str) -> SuggestOp {
        idea_of(title, &[], "g-open")
    }

    /// An idea that says it needs `needs` and comes from the goal `goal`.
    fn idea_of(title: &str, needs: &[ToolGroup], goal: &str) -> SuggestOp {
        SuggestOp::Suggest {
            title: title.to_owned(),
            summary: String::from("A week of short runs, on your calendar."),
            why: String::from("You set a goal to run 5k."),
            area: SuggestionArea::Health,
            needs: needs.to_vec(),
            from: SuggestedFrom::Goal(goal.to_owned()),
        }
    }

    /// An install that has every tool group.
    fn everything() -> BTreeSet<ToolGroup> {
        ToolGroup::ALL.into_iter().collect()
    }

    /// The owner's goals, as these tests have them.
    fn goals(id: &str) -> GoalFound {
        match id {
            "g-open" => GoalFound::Open(String::from("Run 5k by June")),
            "g-closed" => GoalFound::Closed,
            "g-hidden" => GoalFound::Hidden,
            "g-unread" => GoalFound::Unread,
            _ => GoalFound::Absent,
        }
    }

    /// A suggestion by the run `run`, on an install that has `here`.
    fn suggest_as(
        config: &Config,
        run: &str,
        here: &BTreeSet<ToolGroup>,
        op: &SuggestOp,
    ) -> SuggestResult {
        suggest_at(config, run, here, hatchling_scheduler::Timestamp::now(), op)
    }

    /// A suggestion by the run `run`, at `now`.
    fn suggest_at(
        config: &Config,
        run: &str,
        here: &BTreeSet<ToolGroup>,
        now: hatchling_scheduler::Timestamp,
        op: &SuggestOp,
    ) -> SuggestResult {
        let ground = Ground {
            run,
            here,
            goal: &goals,
            now,
        };
        suggest_from(config, &ground, op)
    }

    /// A suggestion by a run of its own, on an install with everything:
    /// what the tests of the page itself ask of it.
    fn suggest(config: &Config, op: &SuggestOp) -> SuggestResult {
        use std::sync::atomic::{AtomicU32, Ordering};
        static RUNS: AtomicU32 = AtomicU32::new(0);
        let run = format!("run-{}", RUNS.fetch_add(1, Ordering::Relaxed));
        suggest_as(config, &run, &everything(), op)
    }

    fn reason(result: &SuggestResult) -> &str {
        if let SuggestResult::Unasked { reason } = result {
            reason
        } else {
            ""
        }
    }

    fn listed(config: &Config) -> Vec<Suggestion> {
        if let SuggestionResult::Listed { suggestions } = handle(config, None, &SuggestionOp::List)
        {
            suggestions
        } else {
            Vec::new()
        }
    }

    /// An idea put on the page kept under `dir`, where it waits: its id.
    pub(crate) fn waiting(dir: &Path, title: &str) -> String {
        let chat = config(dir, Some("local"));
        assert_eq!(suggest(&chat, &idea(title)), SuggestResult::Suggested);
        listed(&chat)
            .iter()
            .find(|kept| kept.title == title)
            .map(|kept| kept.suggestion_id.clone())
            .unwrap_or_default()
    }

    /// A page kept for `config` as long as it may be, every card full: all
    /// answered but the oldest `waiting`. The newest first.
    pub(crate) fn full_page(config: &Config, waiting: usize) -> Vec<Suggestion> {
        let page: Vec<Suggestion> = (0..MAX_KEPT)
            .map(|each| {
                let waits = each >= MAX_KEPT - waiting;
                Suggestion {
                    suggestion_id: format!("idea-{each:024}"),
                    title: "t".repeat(MAX_TITLE_CHARS),
                    summary: "s".repeat(MAX_TEXT_BYTES),
                    why: "w".repeat(MAX_TEXT_BYTES),
                    area: SuggestionArea::Relationships,
                    suggested_at: hatchling_scheduler::Timestamp::now().to_string(),
                    state: if waits {
                        SuggestionState::Suggested
                    } else {
                        SuggestionState::Answered
                    },
                    needs: Vec::new(),
                    source: None,
                    run: String::from(RUN),
                    run_said: None,
                    answered_in: (!waits).then(|| AnsweredIn {
                        run: String::from(RUN),
                        chat_id: String::from(LOCAL_CHAT),
                    }),
                }
            })
            .collect();
        write(&config.scheduler.ideas_log(), &page).unwrap();
        page
    }

    /// An idea on the page kept under `dir` that the owner started: its
    /// id.
    pub(crate) fn started(dir: &Path, title: &str) -> String {
        let id = waiting(dir, title);
        let _ = handle(
            &config(dir, None),
            None,
            &SuggestionOp::Start { id: id.clone() },
        );
        id
    }

    /// A card the page lets go still tells of what it said, by its title, its
    /// summary and both; what the owner asked isn't kept so. When that can't
    /// be kept the card stays, and when it can't be read nobody's told there's
    /// nothing.
    #[test]
    fn what_the_page_let_go_is_still_told() {
        let dir = scratch("let-go");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        let mut page = full_page(&chat, 0);
        let mut oldest = page.pop().unwrap();
        oldest.title = String::from("Pay  the Vet");
        oldest.summary = String::from("He is Ivo Marsh.");
        let mut theirs = page.pop().unwrap();
        theirs.summary = String::from("My own words.");
        theirs.source = Some(SuggestionSource::Chat);
        page.extend([theirs, oldest]);
        write(&path, &page).unwrap();
        let told = |text: &str| {
            let ideas = ideas(&chat.scheduler).unwrap();
            (ideas.hold_in(text), ideas.say(text))
        };
        let all = || {
            told("Pay the vet: today") == (true, true)
                && told("He is Ivo Marsh. Good.") == (true, true)
                && told("The vet he is") == (false, true)
                && told("My own words.") == (false, false)
        };
        assert!(all());

        // It can't be kept: the card stays, and the new one doesn't come.
        let gone = let_go_beside(&path);
        std::fs::create_dir(&gone).unwrap();
        assert_eq!(reason(&suggest(&chat, &idea("One more"))), NO_ROOM);
        assert_eq!(read(&path).unwrap(), page);
        assert!(ideas(&chat.scheduler).is_err(), "it can't be read");
        std::fs::remove_dir(&gone).unwrap();
        // Nor when it can't be opened: that isn't a page that let nothing go.
        std::os::unix::fs::symlink(&gone, &gone).unwrap();
        assert!(ideas(&chat.scheduler).is_err());
        assert_eq!(reason(&suggest(&chat, &idea("One more"))), NO_ROOM);
        assert!(!set_aside_beside(&path).exists(), "it isn't damage");
        std::fs::remove_file(&gone).unwrap();
        assert!(all());

        assert_eq!(suggest(&chat, &idea("Another")), SuggestResult::Suggested);
        let kept = read(&path).unwrap();
        assert_eq!(kept.len(), MAX_KEPT);
        assert!(kept.iter().all(|card| card.title != "Pay  the Vet"));
        assert!(all(), "let go, and told");
        let text = std::fs::read_to_string(&gone).unwrap();
        assert!(!text.contains("my own words"), "the owner's: {text}");
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(&gone).unwrap().permissions()
            ) & 0o777,
            0o600
        );
        // The newest are kept, each as long as may be, and still read.
        std::fs::remove_file(&gone).unwrap();
        let mut long = page.pop().unwrap();
        long.title = "\u{1}".repeat(MAX_TITLE_CHARS);
        long.summary = "\u{1}".repeat(MAX_TEXT_BYTES);
        let mut many = vec![long; MAX_LET_GO];
        many.insert(0, page.remove(0));
        let_go(&path, &many).unwrap();
        let read = read_let_go(&gone).unwrap();
        assert_eq!(read.len(), MAX_LET_GO);
        assert!(
            !read.concat().contains(&"s".repeat(MAX_TEXT_BYTES)),
            "the oldest went"
        );
        assert_eq!((MAX_LET_GO, MAX_LET_GO_BYTES), (1000, 8 << 20));
        assert_eq!(KEPT_TITLE_AS_STARTED, format!("{KEPT_TITLE}: "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the page let go, damaged, is set aside as the page next lets a
    /// card go, and begun anew. The log says why, without a word of it.
    #[test]
    fn a_damaged_record_of_what_was_let_go_never_stops_the_page() {
        let dir = scratch("let-go-damaged");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        let (gone, aside) = (let_go_beside(&path), set_aside_beside(&path));
        let suggested = |title: &str| {
            crate::test_log::captured(|| {
                assert_eq!(suggest(&chat, &idea(title)), SuggestResult::Suggested);
            })
        };
        full_page(&chat, 0);
        for damage in ["[", "", "\"my own words\"", "[[\"my own words\"], 4]"] {
            std::fs::write(&gone, damage).unwrap();
            assert!(ideas(&chat.scheduler).is_err());
            let log = suggested(&format!("After {damage:?}"));
            assert!(log.contains("set aside as ideas-let-go.damaged"), "{log}");
            assert!(log.contains("damaged at line"), "{log}");
            assert!(!log.contains("my own words"), "{log}");
            assert_eq!(std::fs::read_to_string(&aside).unwrap(), damage);
            assert_eq!(read(&path).unwrap().len(), MAX_KEPT);
            assert_eq!(read_let_go(&gone).unwrap().len(), 1, "begun anew");
            assert!(ideas(&chat.scheduler).is_ok());
        }
        // One too large is damaged too.
        let file = std::fs::File::create(&gone).unwrap();
        file.set_len(MAX_LET_GO_BYTES + 1).unwrap();
        assert!(suggested("After too large").contains("too large to read"));
        let file = std::fs::File::create(&gone).unwrap();
        file.set_len(MAX_LET_GO_BYTES).unwrap();
        assert!(!suggested("After the largest").contains("too large to read"));
        assert_eq!(read(&path).unwrap().len(), MAX_KEPT);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The page is read up to its largest, and not past it.
    #[test]
    fn the_largest_page_is_read_and_one_larger_is_not() {
        let dir = scratch("largest-page");
        let path = config(&dir, Some("local")).scheduler.ideas_log();
        write::<Suggestion>(&path, &[]).unwrap();
        // An empty page, and spaces up to the size.
        let page = |len: u64| {
            let mut text = vec![b' '; usize::try_from(len).unwrap()];
            text.splice(..2, *b"[]");
            std::fs::write(&path, text).unwrap();
            read(&path)
        };
        assert!(page(MAX_FILE_BYTES).unwrap().is_empty());
        let over = page(MAX_FILE_BYTES + 1).unwrap_err().to_string();
        assert!(over.contains("too large to read"), "{over}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When what the page lets go reads and can't be written, a new idea of
    /// the agent's is refused, in words it can read, and nothing on the page
    /// goes. What the owner keeps is kept past the page's end, so many, and
    /// then not, for them to know: still nothing goes.
    #[test]
    fn a_full_page_that_can_let_nothing_go_refuses_what_is_new() {
        let dir = scratch("let-go-unwritten");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        let page = full_page(&chat, 0);
        // It's written through a file beside it: a directory is in its way.
        let gone = let_go_beside(&path);
        std::fs::write(&gone, "[]").unwrap();
        let blocked = crate::kept_log::next_path(&gone);
        std::fs::create_dir(&blocked).unwrap();
        assert!(read_let_go(&gone).unwrap().is_empty(), "it reads");
        let mut refused = SuggestResult::Suggested;
        let log = crate::test_log::captured(|| refused = suggest(&chat, &idea("One more")));
        assert!(log.contains("an idea is refused"), "{log}");
        assert!(reason(&refused).contains("The Ideas page is full"));
        assert!(reason(&refused).contains("it isn't kept"));
        assert_eq!(read(&path).unwrap(), page, "every card stays");

        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let now = hatchling_scheduler::Timestamp::now();
        let keeps = |run: String| {
            hub.offer(run.clone(), String::from("make it"), String::new(), 0);
            keep_at(&chat, Some(&hub), &run, now)
        };
        for over in 1..=MAX_OVER {
            let kept = kept_card(keeps(format!("run-kept-{over}")));
            assert!(kept.is_some());
        }
        let over = read(&path).unwrap();
        assert_eq!(over.len(), MAX_KEPT + MAX_OVER);
        assert_eq!(over.get(MAX_OVER..), Some(page.as_slice()));
        assert_eq!(
            keeps(String::from("run-kept-last")),
            SuggestionResult::Failed
        );
        assert_eq!(read(&path).unwrap(), over);
        assert!(!set_aside_beside(&path).exists(), "it isn't damage");

        // Mended, there's room again, and what goes is told.
        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(suggest(&chat, &idea("One more")), SuggestResult::Suggested);
        assert_eq!(read(&path).unwrap().len(), MAX_KEPT);
        assert_eq!(read_let_go(&gone).unwrap().len(), MAX_OVER + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A record set aside is removed by when it was, never another that took
    /// its place.
    #[test]
    fn a_record_set_aside_is_removed_by_when_it_was() {
        let dir = scratch("let-go-aside");
        let chat = config(&dir, Some("local"));
        let aside = set_aside_beside(&chat.scheduler.ideas_log());
        assert_eq!(set_aside(&chat.scheduler).unwrap(), None);
        assert!(drop_set_aside(&chat.scheduler, (0, 0)).is_ok());
        std::fs::create_dir_all(aside.parent().unwrap()).unwrap();
        std::fs::write(&aside, "[").unwrap();
        let when = set_aside(&chat.scheduler).unwrap().unwrap();
        drop_set_aside(&chat.scheduler, (when.0, when.1 + 1)).unwrap();
        assert!(aside.exists());
        drop_set_aside(&chat.scheduler, when).unwrap();
        assert!(!aside.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chat_or_an_ideas_run_suggests_and_the_owner_reads_it_newest_first() {
        let dir = scratch("kept");
        let chat = config(&dir, Some("local"));
        assert!(listed(&chat).is_empty(), "no page yet: none");
        assert_eq!(
            suggest(&chat, &idea("  A run plan  ")),
            SuggestResult::Suggested
        );
        // A run's config names no store but in its follow-up scope, as the
        // run launcher scopes it: the page is found from there.
        let mut run = config(&dir, Some(IDEAS_PAGE));
        run.scheduler.root = std::path::PathBuf::new();
        assert_eq!(
            suggest(&run, &idea("A reading list")),
            SuggestResult::Suggested
        );
        let page = listed(&chat);
        assert_eq!(
            page.iter()
                .map(|kept| kept.title.as_str())
                .collect::<Vec<_>>(),
            ["A reading list", "A run plan"],
            "trimmed, the newest first"
        );
        let first = page.last().unwrap();
        assert!(first.suggestion_id.starts_with(ID_PREFIX));
        assert_eq!(first.state, SuggestionState::Suggested);
        assert_eq!(first.area, SuggestionArea::Health);
        assert_eq!(first.why, "You set a goal to run 5k.");
        assert!(
            first
                .suggested_at
                .parse::<hatchling_scheduler::Timestamp>()
                .is_ok()
        );
        let path = chat.scheduler.ideas_log();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!crate::kept_log::next_path(&path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run that doesn't speak to the owner can't fill their page: a
    /// scheduled run for the chat's feed page, a hook's, or no run at all.
    /// Nor can a side chat's run yet (WO-078).
    #[test]
    fn only_a_run_that_speaks_to_the_owner_may_suggest() {
        let dir = scratch("speaks");
        for channel in [None, Some(crate::feed_page::FEED_PAGE), Some("signal")] {
            let result = suggest(&config(&dir, channel), &idea("A run plan"));
            assert!(
                reason(&result).starts_with("Only a chat"),
                "{channel:?}: {result:?}"
            );
        }
        // Nor from what one asked to have done later, for the chat or for the
        // page (WO-082).
        for channel in ["local", IDEAS_PAGE] {
            let mut beside = config(&dir, Some(channel));
            beside.scheduler.asked_in = Some(String::from("chat-1"));
            let result = suggest(&beside, &idea("A run plan"));
            assert!(reason(&result).starts_with("Only a chat"), "{result:?}");
        }
        assert!(listed(&config(&dir, None)).is_empty());
        let mut off = config(&dir, Some("local"));
        off.scheduler.root = std::path::PathBuf::new();
        assert_eq!(
            handle(&off, None, &SuggestionOp::List),
            SuggestionResult::Off
        );
        if let Some(run) = off.scheduler.followup.as_mut() {
            run.root = std::path::PathBuf::new();
        }
        assert!(reason(&suggest(&off, &idea("x"))).contains("scheduled work is off"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_long_or_repeated_suggestion_is_told_why() {
        let dir = scratch("refused");
        let chat = config(&dir, Some("local"));
        for (title, summary, why) in [("", "s", "w"), ("t", " ", "w"), ("t", "s", "")] {
            let op = SuggestOp::Suggest {
                title: title.to_owned(),
                summary: summary.to_owned(),
                why: why.to_owned(),
                area: SuggestionArea::Career,
                needs: Vec::new(),
                from: SuggestedFrom::Goal(String::from("g-open")),
            };
            assert!(reason(&suggest(&chat, &op)).contains("needs a title"));
        }
        let long = |title: String, summary: String, why: String| SuggestOp::Suggest {
            title,
            summary,
            why,
            area: SuggestionArea::Career,
            needs: Vec::new(),
            from: SuggestedFrom::Goal(String::from("g-open")),
        };
        let fits = |n| "x".repeat(n);
        assert_eq!(
            suggest(
                &chat,
                &long(
                    "é".repeat(MAX_TITLE_CHARS),
                    fits(MAX_TEXT_BYTES),
                    fits(MAX_TEXT_BYTES)
                )
            ),
            SuggestResult::Suggested,
            "at the bounds: kept"
        );
        for op in [
            long("t".repeat(MAX_TITLE_CHARS + 1), fits(1), fits(1)),
            long(fits(1), fits(MAX_TEXT_BYTES + 1), fits(1)),
            long(fits(1), fits(1), fits(MAX_TEXT_BYTES + 1)),
        ] {
            assert!(reason(&suggest(&chat, &op)).contains("fewer words"));
        }
        assert_eq!(
            suggest(&chat, &idea("A run plan")),
            SuggestResult::Suggested
        );
        assert!(reason(&suggest(&chat, &idea("a RUN plan"))).contains("already"));
        // Set aside, it may be suggested again.
        let id = listed(&chat).first().unwrap().suggestion_id.clone();
        assert!(matches!(
            handle(&chat, None, &SuggestionOp::Dismiss { id }),
            SuggestionResult::Changed { .. }
        ));
        assert_eq!(
            suggest(&chat, &idea("A run plan")),
            SuggestResult::Suggested
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_owner_starts_sets_aside_and_brings_back_a_suggestion() {
        let dir = scratch("owner");
        let chat = config(&dir, Some("local"));
        assert_eq!(
            suggest(&chat, &idea("A run plan")),
            SuggestResult::Suggested
        );
        let id = listed(&chat).first().unwrap().suggestion_id.clone();
        for (op, state) in [
            (
                SuggestionOp::Start { id: id.clone() },
                SuggestionState::Started,
            ),
            (
                SuggestionOp::Dismiss { id: id.clone() },
                SuggestionState::Dismissed,
            ),
            (
                SuggestionOp::Restore { id: id.clone() },
                SuggestionState::Suggested,
            ),
        ] {
            let SuggestionResult::Changed { suggestion } = handle(&chat, None, &op) else {
                return;
            };
            assert_eq!(
                (suggestion.suggestion_id.as_str(), suggestion.state),
                (id.as_str(), state)
            );
            assert_eq!(listed(&chat).first().unwrap().state, state, "kept");
        }
        assert_eq!(
            handle(
                &chat,
                None,
                &SuggestionOp::Start {
                    id: String::from("idea-none")
                }
            ),
            SuggestionResult::NotFound
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v29: a suggestion the owner started is answered when the
    /// conversation they started for it is, while they leave it
    /// started, and only a started one may have a conversation.
    #[test]
    fn a_started_suggestion_is_answered_with_the_conversation_started_for_it() {
        let dir = scratch("answered");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let plan = waiting(&dir, "A run plan");
        let list = waiting(&dir, "A reading list");
        let trip = waiting(&dir, "A trip");
        let state = |id: &str| {
            listed(&chat)
                .iter()
                .find(|kept| kept.suggestion_id == id)
                .map(|kept| kept.state)
        };
        let act = |op: SuggestionOp| {
            let _ = handle(&chat, None, &op);
        };
        // Only a started suggestion may have a conversation of its own.
        assert!(!is_started(&chat, &plan), "it waits");
        assert!(!is_started(&chat, "idea-none"), "not on the page");
        act(SuggestionOp::Start { id: plan.clone() });
        assert!(is_started(&chat, &plan));
        assert!(!is_started(&chat, &list), "one started isn't another");
        // No conversation was started for it yet.
        assert!(!conversation_answered(&chat, &hub, 0, Some(RUN)));
        // Another the owner started, later, isn't the one this
        // conversation is for.
        act(SuggestionOp::Start { id: trip.clone() });
        hub.new_conversation_for(plan.clone());
        assert!(
            !conversation_answered(&chat, &hub, 0, Some(RUN)),
            "the conversation before it"
        );
        assert_eq!(state(&plan), Some(SuggestionState::Started));
        assert!(conversation_answered(&chat, &hub, 1, Some(RUN)));
        assert_eq!(
            (state(&plan), state(&list)),
            (
                Some(SuggestionState::Answered),
                Some(SuggestionState::Suggested)
            )
        );
        assert_eq!(state(&trip), Some(SuggestionState::Started));
        assert!(!is_started(&chat, &plan), "answered, it isn't started");
        assert!(
            !conversation_answered(&chat, &hub, 1, Some(RUN)),
            "answered once"
        );
        // One the owner didn't start isn't answered, nor one they set
        // aside while its run worked.
        hub.new_conversation_for(list.clone());
        assert!(!conversation_answered(&chat, &hub, 2, Some(RUN)));
        assert_eq!(state(&list), Some(SuggestionState::Suggested));
        act(SuggestionOp::Start { id: list.clone() });
        act(SuggestionOp::Dismiss { id: list.clone() });
        assert!(!conversation_answered(&chat, &hub, 2, Some(RUN)));
        assert_eq!(state(&list), Some(SuggestionState::Dismissed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v29: an answered suggestion is still the owner's to start again,
    /// set aside or bring back. And where there is no page to ask, or
    /// one that can't be read, nothing is started and nothing answered.
    #[test]
    fn an_answered_suggestion_is_the_owners_and_no_page_answers_nothing() {
        let dir = scratch("answered-owner");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let plan = started(&dir, "A run plan");
        let state = |id: &str| {
            listed(&chat)
                .iter()
                .find(|kept| kept.suggestion_id == id)
                .map(|kept| kept.state)
        };
        let act = |op: SuggestionOp| {
            let _ = handle(&chat, None, &op);
        };
        hub.new_conversation_for(plan.clone());
        assert!(conversation_answered(&chat, &hub, 1, Some(RUN)));
        assert_eq!(state(&plan), Some(SuggestionState::Answered));
        for (op, then) in [
            (
                SuggestionOp::Start { id: plan.clone() },
                SuggestionState::Started,
            ),
            (
                SuggestionOp::Dismiss { id: plan.clone() },
                SuggestionState::Dismissed,
            ),
            (
                SuggestionOp::Restore { id: plan.clone() },
                SuggestionState::Suggested,
            ),
            (
                SuggestionOp::Start { id: plan.clone() },
                SuggestionState::Started,
            ),
        ] {
            act(op);
            assert_eq!(state(&plan), Some(then));
        }
        hub.new_conversation_for(plan.clone());
        // With scheduled work off there is no page to ask.
        let mut off = config(&dir, Some("local"));
        off.scheduler.root = std::path::PathBuf::new();
        assert!(!is_started(&off, &plan));
        assert!(!conversation_answered(&off, &hub, 2, Some(RUN)));
        // A page that can't be read answers nothing, and is left alone.
        let path = chat.scheduler.ideas_log();
        let kept = std::fs::read(&path).unwrap();
        std::fs::write(&path, "not a page").unwrap();
        assert!(!is_started(&chat, &plan));
        assert!(!conversation_answered(&chat, &hub, 2, Some(RUN)));
        assert_eq!(std::fs::read(&path).unwrap(), b"not a page");
        std::fs::write(&path, kept).unwrap();
        assert!(conversation_answered(&chat, &hub, 2, Some(RUN)));
        assert_eq!(state(&plan), Some(SuggestionState::Answered));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A start the page couldn't be written for changed nothing: the
    /// conversation is still the idea's, and its answer still marks it.
    #[test]
    fn a_start_that_isnt_kept_leaves_the_conversation_the_ideas() {
        let dir = scratch("start-unkept");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let plan = started(&dir, "A run plan");
        hub.new_conversation_for(plan.clone());
        // A directory where the page is written next: it can't be, by anyone.
        let next = crate::kept_log::next_path(&chat.scheduler.ideas_log());
        std::fs::create_dir(&next).unwrap();
        let start = SuggestionOp::Start { id: plan.clone() };
        assert_eq!(handle(&chat, Some(&hub), &start), SuggestionResult::Failed);
        assert_eq!(hub.started_for(1), Some(plan));
        std::fs::remove_dir(&next).unwrap();
        assert!(conversation_answered(&chat, &hub, 1, Some(RUN)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An answer that comes while the owner starts the idea again waits for
    /// that to be done, and only then asks what its conversation is for.
    #[test]
    fn an_answer_asks_what_its_conversation_is_for_once_the_page_is_its() {
        let dir = scratch("answer-waits");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let plan = started(&dir, "A run plan");
        hub.new_conversation_for(plan.clone());
        let held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        std::thread::scope(|scope| {
            let (asking, asks) = std::sync::mpsc::channel();
            let (chat, hub) = (&chat, &hub);
            let answer = scope.spawn(move || {
                asking.send(()).unwrap();
                conversation_answered(chat, hub, 1, Some(RUN))
            });
            asks.recv().unwrap();
            // Time enough to ask without the page, were it asked so.
            std::thread::sleep(std::time::Duration::from_millis(200));
            hub.forget_started_for(&plan);
            drop(held);
            assert!(!answer.join().unwrap());
        });
        assert!(is_started(&chat, &plan));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Where the card `id` was answered, as the page is read from its file.
    fn answered_in(config: &Config, id: &str) -> Option<AnsweredIn> {
        listed(config)
            .into_iter()
            .find(|kept| kept.suggestion_id == id)
            .unwrap()
            .answered_in
    }

    /// v50: an answered card names the run that answered it, from its
    /// file, so after a restart too: not the run that suggested it, and
    /// not once the owner starts it again or brings it back.
    #[test]
    fn an_answered_card_names_the_run_that_answered_it_until_it_is_started_again() {
        let dir = scratch("answered-in");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let plan = started(&dir, "A run plan");
        assert_eq!(answered_in(&chat, &plan), None, "not answered yet");
        let named = Some(AnsweredIn {
            run: String::from(RUN),
            chat_id: String::from("local"),
        });
        let act = |op: SuggestionOp| {
            let _ = handle(&chat, None, &op);
        };
        let mut conversation = 0;
        let mut answer = || {
            hub.new_conversation_for(plan.clone());
            conversation += 1;
            assert!(conversation_answered(&chat, &hub, conversation, Some(RUN)));
            assert_eq!(answered_in(&chat, &plan), named);
        };
        answer();
        // Set aside, its answer is still where it was,
        act(SuggestionOp::Dismiss { id: plan.clone() });
        assert_eq!(answered_in(&chat, &plan), named);
        // but brought back to wait, it hasn't one,
        act(SuggestionOp::Restore { id: plan.clone() });
        assert_eq!(answered_in(&chat, &plan), None);
        act(SuggestionOp::Start { id: plan.clone() });
        answer();
        // nor started again, whatever was said of it before.
        act(SuggestionOp::Start { id: plan.clone() });
        assert_eq!(answered_in(&chat, &plan), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v50: a run whose name is empty, or isn't a run's, still answers
    /// the idea, and the card names none; and one read from the
    /// file that isn't a run and its chat is none, with the rest of the
    /// page as it was.
    #[test]
    fn a_card_names_only_a_run_as_its_answer() {
        let dir = scratch("answered-in-form");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let mut conversation = 0;
        for run in [Some(""), Some("run-1")] {
            let id = started(&dir, &format!("Idea {conversation}"));
            hub.new_conversation_for(id.clone());
            conversation += 1;
            assert!(conversation_answered(&chat, &hub, conversation, run));
            let page = listed(&chat);
            let kept = page.iter().find(|kept| kept.suggestion_id == id).unwrap();
            assert_eq!(
                (kept.state, &kept.answered_in),
                (SuggestionState::Answered, &None),
                "{run:?}"
            );
        }
        let id = started(&dir, "The last");
        hub.new_conversation_for(id.clone());
        assert!(conversation_answered(
            &chat,
            &hub,
            conversation + 1,
            Some(RUN)
        ));
        let path = chat.scheduler.ideas_log();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(answered_in(&chat, &id).is_some());
        for (right, wrong) in [
            (RUN, "run-1"),
            (RUN, ""),
            (r#""chat_id":"local""#, r#""chat_id":"other""#),
            (r#""chat_id":"local""#, r#""chat":"local""#),
        ] {
            let damaged = text.replace(right, wrong);
            assert_ne!(damaged, text);
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(listed(&chat).len(), 3, "{wrong}");
            assert_eq!(answered_in(&chat, &id), None, "{wrong}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the owner said, as a kept card holds it: trimmed, whole when
    /// it fits, and cut short at a character, with an ellipsis, when it
    /// doesn't, with no space before the ellipsis.
    #[test]
    fn what_was_said_is_kept_trimmed_and_within_the_bound() {
        assert_eq!(kept_words("  make the tools \n"), "make the tools");
        let fits = "x".repeat(MAX_TEXT_BYTES);
        assert_eq!(kept_words(&fits), fits);
        let cut = kept_words(&"x".repeat(MAX_TEXT_BYTES + 1));
        let room = MAX_TEXT_BYTES - ELLIPSIS.len();
        assert_eq!(cut, format!("{}{ELLIPSIS}", "x".repeat(room)));
        assert_eq!(cut.len(), MAX_TEXT_BYTES);
        // A character isn't split: each \u{e9} is two bytes.
        let cut = kept_words(&"\u{e9}".repeat(MAX_TEXT_BYTES));
        assert!(cut.len() <= MAX_TEXT_BYTES, "{}", cut.len());
        assert_eq!(
            cut.strip_suffix(ELLIPSIS).map(|kept| kept.chars().count()),
            Some(room / 2)
        );
        let spaced = format!("{} {}", "y".repeat(room - 1), "z".repeat(40));
        assert_eq!(
            kept_words(&spaced),
            format!("{}{ELLIPSIS}", "y".repeat(room - 1))
        );
    }

    /// v30: the owner keeps what they asked in a chat that ran out of
    /// steps: a card in their own words, with the broker's title and
    /// why, from that chat, waiting at the top of the page, and the
    /// offer is gone. Nothing is kept that isn't offered, or that is
    /// empty, or with no chat or scheduled work off. The card has no
    /// goal to lose. It holds (v31) where the run said it stopped, apart
    /// from the owner's words; a run that said nothing leaves none.
    #[test]
    fn the_owner_keeps_an_unfinished_ask_as_a_card_of_their_own_words() {
        let dir = scratch("keep");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let now = hatchling_scheduler::Timestamp::now();
        // A card a run suggested is on the page already.
        let _ = waiting(&dir, "A run plan");
        hub.offer(
            String::from("run-1"),
            String::from("make three tools and run them"),
            String::from("Two tools made; the third is left."),
            0,
        );
        hub.offer(String::from("run-2"), String::new(), String::new(), 0);
        assert_eq!(
            keep_at(&chat, None, "run-1", now),
            SuggestionResult::NotFound,
            "no chat"
        );
        assert_eq!(
            keep_at(&chat, Some(&hub), "run-9", now),
            SuggestionResult::NotFound,
            "not offered"
        );
        assert_eq!(
            keep_at(&chat, Some(&hub), "run-2", now),
            SuggestionResult::NotFound,
            "nothing to keep"
        );
        let mut off = config(&dir, Some("local"));
        off.scheduler.root = std::path::PathBuf::new();
        assert_eq!(
            keep_at(&off, Some(&hub), "run-1", now),
            SuggestionResult::Off
        );
        assert_eq!(
            hub.offered("run-1").as_deref(),
            Some("make three tools and run them"),
            "still offered"
        );
        let kept = kept_card(keep_at(&chat, Some(&hub), "run-1", now)).unwrap();
        assert_eq!(
            (
                kept.title.as_str(),
                kept.summary.as_str(),
                kept.why.as_str()
            ),
            (KEPT_TITLE, "make three tools and run them", KEPT_WHY)
        );
        assert_eq!(
            (
                kept.area,
                kept.state,
                kept.source.clone(),
                kept.run.as_str()
            ),
            (
                SuggestionArea::Productivity,
                SuggestionState::Suggested,
                Some(SuggestionSource::Chat),
                "run-1"
            )
        );
        assert!(kept.needs.is_empty());
        assert_eq!(
            kept.run_said.as_deref(),
            Some("Two tools made; the third is left.")
        );
        assert_eq!(kept.suggested_at, now.to_string());
        assert!(
            kept.suggestion_id.starts_with(ID_PREFIX),
            "{}",
            kept.suggestion_id
        );
        let page = listed(&chat);
        assert_eq!(page.first(), Some(&kept), "at the top, as kept");
        assert_eq!(page.len(), 2);
        assert_eq!(hub.offered("run-1"), None, "kept once");
        assert_eq!(
            keep_at(&chat, Some(&hub), "run-1", now),
            SuggestionResult::NotFound
        );
        // A run that said nothing as it stopped leaves no line for it.
        hub.offer(
            String::from("run-3"),
            String::from("go on"),
            String::new(),
            0,
        );
        let quiet = kept_card(keep_at(&chat, Some(&hub), "run-3", now)).unwrap();
        assert_eq!((quiet.summary.as_str(), quiet.run_said), ("go on", None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The card a keep kept; none when it kept nothing.
    fn kept_card(result: SuggestionResult) -> Option<Suggestion> {
        match result {
            SuggestionResult::Changed { suggestion } => Some(*suggestion),
            SuggestionResult::Listed { .. }
            | SuggestionResult::NotFound
            | SuggestionResult::Off
            | SuggestionResult::Failed => None,
        }
    }

    /// v30: a card the owner kept from a chat has no goal to lose: with
    /// no goal open, a goal's card loses its source and this one waits
    /// still. And the page's own handling has no chat to keep from.
    #[test]
    fn a_kept_card_has_no_goal_to_lose() {
        let dir = scratch("keep-goal");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let now = hatchling_scheduler::Timestamp::now();
        let goal_card = waiting(&dir, "A run plan");
        hub.offer(
            String::from("run-1"),
            String::from("make the tools"),
            String::new(),
            0,
        );
        let kept = kept_card(keep_at(&chat, Some(&hub), "run-1", now)).unwrap();
        let state = |page: &SuggestionResult, id: &str| match page {
            SuggestionResult::Listed { suggestions } => suggestions
                .iter()
                .find(|card| card.suggestion_id == id)
                .map(|card| card.state),
            SuggestionResult::Changed { .. }
            | SuggestionResult::NotFound
            | SuggestionResult::Off
            | SuggestionResult::Failed => None,
        };
        let none_open = handle_at(&chat, None, &SuggestionOp::List, now, &|| Some(ids(&[])));
        assert_eq!(
            state(&none_open, &goal_card),
            Some(SuggestionState::SourceGone)
        );
        assert_eq!(
            state(&none_open, &kept.suggestion_id),
            Some(SuggestionState::Suggested)
        );
        // The page's own handling has no chat to keep from.
        assert_eq!(
            handle(
                &chat,
                None,
                &SuggestionOp::Keep {
                    run: String::from("run-1")
                }
            ),
            SuggestionResult::NotFound
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the owner keeps isn't held to the agent's cap on waiting
    /// ideas, and the page still keeps no more than its bound. A page
    /// that can't be read, or written, keeps nothing, and the offer
    /// stays.
    #[test]
    fn a_kept_card_is_not_capped_and_the_page_stays_bounded() {
        let dir = scratch("keep-full");
        let chat = config(&dir, Some("local"));
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let now = hatchling_scheduler::Timestamp::now();
        let path = chat.scheduler.ideas_log();
        let full: Vec<Suggestion> = (0..MAX_KEPT)
            .map(|n| Suggestion {
                suggestion_id: format!("idea-{n}"),
                title: format!("Idea {n}"),
                summary: String::from("A week of short runs."),
                why: String::from("You set a goal to run 5k."),
                area: SuggestionArea::Health,
                suggested_at: now.to_string(),
                state: SuggestionState::Suggested,
                needs: Vec::new(),
                source: None,
                run: String::from("run-0"),
                run_said: None,
                answered_in: None,
            })
            .collect();
        write(&path, &full).unwrap();
        hub.offer(
            String::from("run-1"),
            String::from("keep me"),
            String::new(),
            0,
        );
        let kept = kept_card(keep_at(&chat, Some(&hub), "run-1", now)).unwrap();
        let page = listed(&chat);
        assert_eq!(page.len(), MAX_KEPT);
        assert_eq!(page.first(), Some(&kept));
        assert!(
            page.iter()
                .filter(|card| card.state == SuggestionState::Suggested)
                .count()
                > MAX_WAITING,
            "not held to the agent's cap"
        );
        hub.offer(
            String::from("run-2"),
            String::from("keep me too"),
            String::new(),
            0,
        );
        std::fs::write(&path, "not a page").unwrap();
        assert_eq!(
            keep_at(&chat, Some(&hub), "run-2", now),
            SuggestionResult::Failed
        );
        assert_eq!(
            hub.offered("run-2").as_deref(),
            Some("keep me too"),
            "the offer stays"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(crate::kept_log::next_path(&path)).unwrap();
        assert_eq!(
            keep_at(&chat, Some(&hub), "run-2", now),
            SuggestionResult::Failed
        );
        assert_eq!(hub.offered("run-2").as_deref(), Some("keep me too"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_holds_so_many_waiting_and_keeps_the_newest() {
        let dir = scratch("bounded");
        let chat = config(&dir, Some("local"));
        for n in 0..MAX_WAITING {
            assert_eq!(
                suggest(&chat, &idea(&format!("Idea {n}"))),
                SuggestResult::Suggested
            );
        }
        assert!(reason(&suggest(&chat, &idea("One more"))).contains("full"));
        // Each set aside makes room; past the bound, what was set aside
        // goes first, the oldest first.
        for round in 0..MAX_KEPT {
            let id = listed(&chat)
                .iter()
                .find(|kept| kept.state == SuggestionState::Suggested)
                .unwrap()
                .suggestion_id
                .clone();
            let _ = handle(&chat, None, &SuggestionOp::Dismiss { id });
            assert_eq!(
                suggest(&chat, &idea(&format!("More {round}"))),
                SuggestResult::Suggested
            );
        }
        let page = listed(&chat);
        assert_eq!(page.len(), MAX_KEPT);
        assert_eq!(
            page.iter()
                .filter(|kept| kept.state == SuggestionState::Suggested)
                .count(),
            MAX_WAITING,
            "nothing waiting was dropped"
        );
        assert_eq!(
            page.first().map(|kept| kept.title.as_str()),
            Some(format!("More {}", MAX_KEPT - 1).as_str())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_that_cant_be_read_or_written_keeps_nothing() {
        let dir = scratch("broken");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        // The install makes it empty: an empty page, which takes ideas.
        crate::kept_log::ensure_parent(&path).unwrap();
        std::fs::write(&path, "").unwrap();
        assert!(listed(&chat).is_empty());
        assert_eq!(
            handle(&chat, None, &SuggestionOp::List),
            SuggestionResult::Listed {
                suggestions: Vec::new(),
            }
        );
        assert_eq!(suggest(&chat, &idea("x")), SuggestResult::Suggested);
        std::fs::write(&path, "not a page").unwrap();
        assert!(reason(&suggest(&chat, &idea("x"))).contains("couldn't keep it"));
        assert_eq!(
            handle(&chat, None, &SuggestionOp::List),
            SuggestionResult::Failed
        );
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert_eq!(
            handle(&chat, None, &SuggestionOp::List),
            SuggestionResult::Failed
        );
        // A page whose directory can't be made can't be kept, or read.
        std::fs::write(dir.join("missing"), "").unwrap();
        let gone = config(&dir.join("missing"), Some("local"));
        assert!(reason(&suggest(&gone, &idea("x"))).contains("couldn't keep it"));
        assert_eq!(
            handle(
                &gone,
                None,
                &SuggestionOp::Start {
                    id: String::from("idea-x")
                }
            ),
            SuggestionResult::Failed
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_task_carries_the_prompt_and_asks_for_grounded_suggestions() {
        let task = task("Things for my running.");
        assert!(task.contains("\n\nThings for my running.\n\n"));
        assert!(task.contains("idea_suggest"));
        assert!(task.contains("up to three"));
        assert!(task.contains("thrown away, unseen"));
        assert!(task.contains("don't invent facts"));
        // Every idea comes from an open goal, and none is a good answer.
        assert!(task.contains("First read their open goals"));
        assert!(task.contains("give that goal's id as from, exactly as it was shown to you"));
        assert!(task.contains("say in needs which of your tools doing it would use"));
        assert!(task.contains("isn't kept"));
        assert!(task.contains("call nothing: no ideas is a good answer"));
        assert!(
            !task.contains("asked you to remember"),
            "memory is no source yet"
        );
    }

    /// An idea is kept only if this install has each thing it says it
    /// needs, named once; the card keeps what it said.
    #[test]
    fn an_idea_is_kept_only_if_this_install_has_what_it_needs() {
        use ToolGroup::{Browser, Goals, Room, Search, Web};
        let dir = scratch("needs");
        let chat = config(&dir, Some("local"));
        let here = BTreeSet::from([Goals, Room]);
        let asked = |title: &str, needs: &[ToolGroup]| {
            suggest_as(&chat, title, &here, &idea_of(title, needs, "g-open"))
        };
        assert_eq!(asked("Needs nothing", &[]), SuggestResult::Suggested);
        assert_eq!(
            asked("Needs both", &[Room, Goals]),
            SuggestResult::Suggested
        );
        assert_eq!(
            reason(&asked("Needs search", &[Search])),
            "Hatchling can't do that on this install: it has no web search. Suggest only what it can do with what it has here."
        );
        // Each thing it lacks is named, in the groups' own order, whatever
        // else the idea needs.
        let lacks = asked("Needs much", &[Room, Browser, Search, Web]);
        assert!(
            reason(&lacks).contains(
                "it has no way to read web pages and no web search and no browser. Suggest"
            ),
            "{lacks:?}"
        );
        assert_eq!(
            reason(&asked("Twice", &[Room, Room])),
            "Name each thing the idea needs once."
        );
        let page = listed(&chat);
        assert_eq!(
            page.iter()
                .map(|kept| (kept.title.as_str(), kept.needs.clone()))
                .collect::<Vec<_>>(),
            [("Needs both", vec![Room, Goals]), ("Needs nothing", vec![])],
            "what wasn't kept isn't there"
        );
        // Every group has its own words for an install without it.
        let named: BTreeSet<&str> = ToolGroup::ALL.into_iter().map(lacking).collect();
        assert_eq!(named.len(), ToolGroup::ALL.len());
        assert!(named.iter().all(|words| words.starts_with("no ")));
        for (group, words) in [
            (Room, "no computer of its own"),
            (Goals, "no goals list"),
            (ToolGroup::Memory, "no memory"),
            (ToolGroup::Skills, "no skills"),
            (ToolGroup::Schedule, "no scheduled work"),
            (ToolGroup::Suggest, "no Ideas page"),
        ] {
            assert_eq!(lacking(group), words);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The id a run is shown is the id a goal is found by: what the
    /// broker serves a run that reads the owner's open goals names each
    /// by an id, and an idea that gives that id back names an open goal.
    #[test]
    fn the_id_a_run_is_shown_is_the_id_a_goal_is_found_by() {
        use std::str::FromStr as _;

        use hatchling_goals::GoalOutcome;
        use hatchling_memory::SessionId;
        let dir = scratch("store-shown");
        let principal = MemoryPrincipal {
            peer_uid: rustix::process::getuid().as_raw(),
            session_id: SessionId::from_str("sess-shown").unwrap(),
        };
        let mut chat = config(&dir, Some("local"));
        chat.goals.root = dir.join("goals");
        chat.goals.grants = vec![GoalsAction::QueryGoals];
        let store = crate::goals_sealed::open_published(&chat.goals.root).unwrap();
        let open = store
            .create_goal(&principal, "Run 5k by June", "", 10)
            .unwrap();
        let done = store.create_goal(&principal, "Read more", "", 11).unwrap();
        let _ = store
            .close_goal(&principal, &done.id, GoalOutcome::Achieved, 12)
            .unwrap();
        let asked = hatchling_core::QueryOp::Goals {
            status: String::from("open"),
            updated_since_secs: None,
            after: None,
        };
        let served =
            crate::goals_ops::handle_query_op(&chat.goals, &chat.memory, &asked, &principal)
                .ok()
                .and_then(|reply| match reply {
                    hatchling_core::QueryResult::Items { items_json, .. } => Some(items_json),
                    hatchling_core::QueryResult::Denied
                    | hatchling_core::QueryResult::QueryError => None,
                })
                .unwrap_or_default();
        let shown: Vec<String> = served
            .iter()
            .filter_map(|item| {
                serde_json::from_str::<serde_json::Value>(item)
                    .ok()?
                    .pointer("/item/goal/id")?
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(shown, [open.id.as_str()], "{served:?}");
        for id in &shown {
            assert_eq!(
                goal_found(&chat, &principal, id),
                GoalFound::Open(String::from("Run 5k by June"))
            );
            // And an idea that gives it back is kept, through the
            // broker's own door.
            assert_eq!(
                super::suggest(
                    &chat,
                    &principal,
                    "run-shown",
                    &idea_of("A run plan", &[], id)
                ),
                SuggestResult::Suggested
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An idea is kept only if the goal it says it comes from is one the
    /// broker finds, open; the card keeps the goal as the broker found it.
    #[test]
    fn an_idea_is_kept_only_if_the_goal_it_comes_from_is_open() {
        let dir = scratch("from");
        let chat = config(&dir, Some("local"));
        let asked = |title: &str, goal: &str| {
            suggest_as(&chat, title, &everything(), &idea_of(title, &[], goal))
        };
        for (goal, why) in [
            ("g-closed", "That goal is closed"),
            ("g-none", "The owner has no goal with that id"),
            ("", "The owner has no goal with that id"),
            ("g-hidden", "This run may not read the owner's goals"),
            ("g-unread", "couldn't read the owner's goals"),
        ] {
            let result = asked("From it", goal);
            assert!(
                reason(&result).starts_with(why) || reason(&result).contains(why),
                "{goal}: {result:?}"
            );
        }
        assert!(
            listed(&chat).is_empty(),
            "an idea with no goal behind it was kept"
        );
        assert_eq!(asked("From it", "g-open"), SuggestResult::Suggested);
        let page = listed(&chat);
        assert_eq!(page.len(), 1);
        assert_eq!(
            page.first().and_then(|kept| kept.source.clone()),
            Some(SuggestionSource::Goal {
                id: String::from("g-open"),
                title: String::from("Run 5k by June"),
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run puts three ideas on the page and no more, whatever became of
    /// them; another run has three of its own. Each card keeps its run.
    #[test]
    fn a_run_puts_three_ideas_on_the_page_and_no_more() {
        let dir = scratch("cap");
        let chat = config(&dir, Some("local"));
        let asked = |run: &str, title: &str| suggest_as(&chat, run, &everything(), &idea(title));
        for title in ["One", "Two", "Three"] {
            assert_eq!(asked("run-a", title), SuggestResult::Suggested);
        }
        assert_eq!(
            reason(&asked("run-a", "Four")),
            "This run has put three ideas on the page: that is all one run may."
        );
        // Set aside by the owner, one of them still counts for its run.
        let id = listed(&chat).first().unwrap().suggestion_id.clone();
        assert!(matches!(
            handle(&chat, None, &SuggestionOp::Dismiss { id }),
            SuggestionResult::Changed { .. }
        ));
        assert!(reason(&asked("run-a", "Four")).contains("three ideas"));
        assert_eq!(asked("run-b", "Four"), SuggestResult::Suggested);
        let page = listed(&chat);
        assert_eq!(
            page.iter()
                .map(|kept| (kept.title.as_str(), kept.run.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Four", "run-b"),
                ("Three", "run-a"),
                ("Two", "run-a"),
                ("One", "run-a")
            ]
        );
        assert_eq!(MAX_PER_RUN, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner is shown ideas with a source before those kept before
    /// sources were, the newest first among each: the order the page is
    /// kept in. A page kept before sources were is read, and its ideas
    /// have none.
    #[test]
    fn the_owner_is_shown_ideas_with_a_source_first() {
        let dir = scratch("ranked");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        crate::kept_log::ensure_parent(&path).unwrap();
        let old = |id: &str, title: &str| {
            format!(
                r#"{{"suggestion_id":"{id}","title":"{title}","summary":"s","why":"w","area":"career","suggested_at":"2026-11-01T08:00:00Z","state":"suggested"}}"#
            )
        };
        std::fs::write(
            &path,
            format!(
                "[{},{}]",
                old("idea-b", "Old, newer"),
                old("idea-a", "Old, older")
            ),
        )
        .unwrap();
        assert_eq!(
            listed(&chat)
                .iter()
                .map(|kept| (
                    kept.title.as_str(),
                    kept.source.is_none(),
                    kept.run.as_str()
                ))
                .collect::<Vec<_>>(),
            [("Old, newer", true, ""), ("Old, older", true, "")]
        );
        assert_eq!(
            suggest(&chat, &idea("New, older")),
            SuggestResult::Suggested
        );
        assert_eq!(
            suggest(&chat, &idea("New, newer")),
            SuggestResult::Suggested
        );
        assert_eq!(
            listed(&chat)
                .iter()
                .map(|kept| (kept.title.as_str(), kept.source.is_some()))
                .collect::<Vec<_>>(),
            [
                ("New, newer", true),
                ("New, older", true),
                ("Old, newer", false),
                ("Old, older", false)
            ]
        );
        // An idea with no source that the owner sets aside and brings
        // back stays where it was, behind the others.
        let _ = handle(
            &chat,
            None,
            &SuggestionOp::Dismiss {
                id: String::from("idea-a"),
            },
        );
        let _ = handle(
            &chat,
            None,
            &SuggestionOp::Restore {
                id: String::from("idea-a"),
            },
        );
        assert_eq!(
            listed(&chat).last().map(|kept| kept.title.clone()),
            Some(String::from("Old, older"))
        );
        // A run with no name of its own is not every older idea's run.
        assert_eq!(
            suggest_as(&chat, "", &everything(), &idea("By no run")),
            SuggestResult::Suggested
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What this install has is read from its settings, group by group,
    /// and from nothing a run was granted.
    #[test]
    fn what_this_install_has_is_read_from_its_settings() {
        use ToolGroup::{
            Browser, Files, Goals, Memory, Room, Schedule, Search, Skills, Suggest, Web,
        };
        let dir = scratch("here");
        let mut bare = config(&dir, Some("local"));
        bare.web.enabled = false;
        bare.web.search = false;
        bare.skills.skills_dir = std::path::PathBuf::new();
        bare.goals.root = std::path::PathBuf::new();
        bare.memory.root = std::path::PathBuf::new();
        assert_eq!(
            here(&bare, false, false),
            BTreeSet::from([Schedule, Suggest])
        );
        let with = |change: &dyn Fn(&mut Config), browser: bool, room: bool| {
            let mut config = bare.clone();
            change(&mut config);
            here(&config, browser, room)
                .into_iter()
                .filter(|group| ![Schedule, Suggest].contains(group))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            with(&|config| config.web.enabled = true, false, false),
            [Web]
        );
        assert_eq!(
            with(&|config| config.web.search = true, false, false),
            [Search]
        );
        assert_eq!(with(&|_| (), true, false), [Browser]);
        assert_eq!(with(&|_| (), false, true), [Room]);
        // Files are given where the broker keeps a Library, with a Room.
        let library = |config: &mut Config| config.scheduler.library = dir.join("library");
        assert_eq!(with(&library, false, true), [Room, Files]);
        assert_eq!(with(&library, false, false), []);
        assert_eq!(
            with(
                &|config| config.skills.skills_dir = dir.join("skills"),
                false,
                false
            ),
            [Skills]
        );
        assert_eq!(
            with(
                &|config| config.goals.root = dir.join("goals"),
                false,
                false
            ),
            [Goals]
        );
        assert_eq!(
            with(
                &|config| config.memory.root = dir.join("memory"),
                false,
                false
            ),
            [Memory]
        );
        // A run's own session names the schedule store only in its
        // follow-up scope; with neither there is no scheduled work, and
        // no page.
        let mut run = bare.clone();
        run.scheduler.root = std::path::PathBuf::new();
        assert_eq!(
            here(&run, false, false),
            BTreeSet::from([Schedule, Suggest])
        );
        if let Some(scope) = run.scheduler.followup.as_mut() {
            scope.root = std::path::PathBuf::new();
        }
        assert_eq!(here(&run, false, false), BTreeSet::new());
        run.scheduler.followup = None;
        assert_eq!(here(&run, false, false), BTreeSet::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A goal is found only by a run that may read the owner's goals, by
    /// its own id, as open or closed; and an idea asked for through the
    /// broker's own door is held to the store and to this install.
    #[test]
    fn a_goal_is_found_in_the_owners_store_by_a_run_that_may_read_it() {
        use std::str::FromStr as _;

        use hatchling_goals::GoalOutcome;
        use hatchling_memory::SessionId;
        let dir = scratch("store");
        let principal = MemoryPrincipal {
            peer_uid: rustix::process::getuid().as_raw(),
            session_id: SessionId::from_str("sess-ideas").unwrap(),
        };
        // A chat whose goals are kept at `root`, read under `grants`.
        let goals_at = |root: &str, grants: Vec<GoalsAction>| {
            let mut chat = config(&dir, Some("local"));
            chat.goals.root = dir.join(root);
            chat.goals.grants = grants;
            chat
        };
        let chat = goals_at("goals", vec![GoalsAction::QueryGoals]);
        let store = crate::goals_sealed::open_published(&chat.goals.root).unwrap();
        let open = store
            .create_goal(&principal, "Run 5k by June", "", 10)
            .unwrap();
        let done = store.create_goal(&principal, "Read more", "", 11).unwrap();
        let _ = store
            .close_goal(&principal, &done.id, GoalOutcome::Achieved, 12)
            .unwrap();
        assert_eq!(
            goal_found(&chat, &principal, open.id.as_str()),
            GoalFound::Open(String::from("Run 5k by June"))
        );
        assert_eq!(
            goal_found(&chat, &principal, done.id.as_str()),
            GoalFound::Closed
        );
        assert_eq!(goal_found(&chat, &principal, "0a1b"), GoalFound::Absent);
        assert_eq!(
            goal_found(&chat, &principal, "not an id!"),
            GoalFound::Absent
        );
        // Another person's goals aren't this one's.
        let other = MemoryPrincipal {
            peer_uid: principal.peer_uid + 1,
            session_id: principal.session_id.clone(),
        };
        assert_eq!(
            goal_found(&chat, &other, open.id.as_str()),
            GoalFound::Absent
        );
        // Without the grant nothing is read, there or not.
        let blind = goals_at("goals", Vec::new());
        assert_eq!(
            goal_found(&blind, &principal, open.id.as_str()),
            GoalFound::Hidden
        );
        assert_eq!(goal_found(&blind, &principal, "0a1b"), GoalFound::Hidden);
        // A store that can't be read is said as that.
        let broken = goals_at("a-file", vec![GoalsAction::QueryGoals]);
        std::fs::write(&broken.goals.root, "").unwrap();
        assert_eq!(
            goal_found(&broken, &principal, open.id.as_str()),
            GoalFound::Unread
        );
        // The broker's own door: the goal is looked up in the store, the
        // card keeps it and the run, and this process has no Room and no
        // browser to need.
        let through = |title: &str, needs: &[ToolGroup], goal: &str| {
            super::suggest(&chat, &principal, "run-door", &idea_of(title, needs, goal))
        };
        assert_eq!(
            through("A run plan", &[ToolGroup::Goals], open.id.as_str()),
            SuggestResult::Suggested
        );
        assert!(reason(&through("Old news", &[], done.id.as_str())).contains("closed"));
        assert!(
            reason(&through(
                "In my computer",
                &[ToolGroup::Room],
                open.id.as_str()
            ))
            .contains("no computer of its own")
        );
        assert!(
            reason(&through(
                "In a browser",
                &[ToolGroup::Browser],
                open.id.as_str()
            ))
            .contains("no browser")
        );
        let page = listed(&chat);
        assert_eq!(page.len(), 1);
        let kept = page.first().unwrap();
        assert_eq!(kept.run, "run-door");
        assert_eq!(kept.needs, [ToolGroup::Goals]);
        assert_eq!(
            kept.source,
            Some(SuggestionSource::Goal {
                id: open.id.as_str().to_owned(),
                title: String::from("Run 5k by June"),
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A time `secs` after a fixed one, in 2100: some of these tests list by
    /// the real clock too, and by that one no idea here may be stale yet.
    fn at(secs: i64) -> hatchling_scheduler::Timestamp {
        hatchling_scheduler::Timestamp::from_second(4_102_444_800 + secs).unwrap()
    }

    /// These ids, as a set of the owner's open goals.
    fn ids(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// The page as the owner's app lists it at `now`, with their open
    /// goals as `open` reads them: each idea's title and state.
    fn listed_at(
        config: &Config,
        now: hatchling_scheduler::Timestamp,
        open: &dyn Fn() -> Option<BTreeSet<String>>,
    ) -> Vec<(String, SuggestionState)> {
        if let SuggestionResult::Listed { suggestions } =
            handle_at(config, None, &SuggestionOp::List, now, open)
        {
            suggestions
                .into_iter()
                .map(|kept| (kept.title, kept.state))
                .collect()
        } else {
            Vec::new()
        }
    }

    /// An idea that has waited more than fourteen days is stale when the
    /// owner's app lists the page, and no sooner; one the owner started
    /// or set aside isn't judged. What is found is written back.
    #[test]
    fn an_idea_that_waited_fourteen_days_goes_stale_when_the_page_is_listed() {
        use SuggestionState::{Dismissed, Stale, Started, Suggested};
        let dir = scratch("stale");
        let chat = config(&dir, Some("local"));
        let all = everything();
        for (run, title) in [("r1", "Waits"), ("r2", "Was started"), ("r3", "Set aside")] {
            assert_eq!(
                suggest_at(&chat, run, &all, at(0), &idea(title)),
                SuggestResult::Suggested
            );
        }
        let id = |title: &str| {
            listed(&chat)
                .into_iter()
                .find(|kept| kept.title == title)
                .unwrap()
                .suggestion_id
        };
        let _ = handle_at(
            &chat,
            None,
            &SuggestionOp::Start {
                id: id("Was started"),
            },
            at(1),
            &|| None,
        );
        let _ = handle_at(
            &chat,
            None,
            &SuggestionOp::Dismiss {
                id: id("Set aside"),
            },
            at(1),
            &|| None,
        );
        let none = || Some(ids(&["g-open"]));
        let states = |now| {
            listed_at(&chat, now, &none)
                .into_iter()
                .map(|(_, state)| state)
                .collect::<Vec<_>>()
        };
        // Newest first: set aside, started, waiting.
        assert_eq!(
            states(at(STALE_SECS)),
            [Dismissed, Started, Suggested],
            "at fourteen days it still waits"
        );
        assert_eq!(states(at(STALE_SECS + 1)), [Dismissed, Started, Stale]);
        // Written back: read with no clock and no goals, it is still stale.
        assert_eq!(
            listed(&chat)
                .iter()
                .map(|kept| kept.state)
                .collect::<Vec<_>>(),
            [Dismissed, Started, Stale]
        );
        assert_eq!(STALE_SECS, 1_209_600);
        // A date that can't be read is no reason to retire an idea.
        let path = chat.scheduler.ideas_log();
        let mut page = read(&path).unwrap();
        for kept in &mut page {
            kept.state = Suggested;
            kept.suggested_at = String::from("not a date");
        }
        write(&path, &page).unwrap();
        assert_eq!(
            states(at(10 * STALE_SECS)),
            [Suggested, Suggested, Suggested]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An idea whose goal is closed or gone has lost its source, whatever
    /// its age; with the owner's goals unreadable no source is judged, and
    /// an idea kept before sources were has none to lose.
    #[test]
    fn an_idea_whose_goal_is_closed_has_lost_its_source() {
        use SuggestionState::{SourceGone, Stale, Suggested};
        let dir = scratch("gone");
        let chat = config(&dir, Some("local"));
        let path = chat.scheduler.ideas_log();
        crate::kept_log::ensure_parent(&path).unwrap();
        // One kept before sources were, as old as the page.
        std::fs::write(
            &path,
            format!(
                r#"[{{"suggestion_id":"idea-old","title":"No source","summary":"s","why":"w","area":"career","suggested_at":"{}","state":"suggested"}}]"#,
                at(0)
            ),
        )
        .unwrap();
        assert_eq!(
            suggest_at(&chat, "r1", &everything(), at(0), &idea("From a goal")),
            SuggestResult::Suggested
        );
        let titles =
            |now, goals: &dyn Fn() -> Option<BTreeSet<String>>| listed_at(&chat, now, goals);
        let both = |first, second| {
            vec![
                (String::from("From a goal"), first),
                (String::from("No source"), second),
            ]
        };
        // The goals couldn't be read: nothing is judged by its source.
        assert_eq!(titles(at(1), &|| None), both(Suggested, Suggested));
        // Its goal is open: it waits.
        assert_eq!(
            titles(at(1), &|| Some(ids(&["g-open", "g-other"]))),
            both(Suggested, Suggested)
        );
        // Its goal is no longer open: gone, at once; the one with no source waits.
        assert_eq!(
            titles(at(1), &|| Some(ids(&["g-other"]))),
            both(SourceGone, Suggested)
        );
        // Later the other goes stale; the first stays gone, and isn't judged again.
        assert_eq!(
            titles(at(STALE_SECS + 1), &|| Some(ids(&["g-open"]))),
            both(SourceGone, Stale)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stale and gone at once, an idea is said to have lost its source:
    /// that is what bringing it back depends on.
    #[test]
    fn an_idea_both_stale_and_without_its_goal_has_lost_its_source() {
        let dir = scratch("both");
        let chat = config(&dir, Some("local"));
        assert_eq!(
            suggest_at(&chat, "r1", &everything(), at(0), &idea("From a goal")),
            SuggestResult::Suggested
        );
        assert_eq!(
            listed_at(&chat, at(STALE_SECS + 1), &|| Some(ids(&[]))),
            [(String::from("From a goal"), SuggestionState::SourceGone)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Brought back, a stale idea waits anew from then; one whose goal is
    /// still closed stays as it is, and comes back once the goal is open
    /// again. The owner's goals are asked after only when they bear on it.
    #[test]
    fn the_owner_brings_back_a_stale_idea_and_not_one_whose_goal_is_closed() {
        use SuggestionState::{SourceGone, Stale, Suggested};
        let dir = scratch("back");
        let chat = config(&dir, Some("local"));
        let all = everything();
        assert_eq!(
            suggest_at(&chat, "r1", &all, at(0), &idea("Stale")),
            SuggestResult::Suggested
        );
        let later = STALE_SECS + 1;
        assert_eq!(
            listed_at(&chat, at(later), &|| Some(ids(&["g-open"]))),
            [(String::from("Stale"), Stale)]
        );
        let id = listed(&chat).first().unwrap().suggestion_id.clone();
        let restore = SuggestionOp::Restore { id: id.clone() };
        let asked = std::cell::Cell::new(0_u32);
        let unasked = || {
            asked.set(asked.get() + 1);
            None
        };
        let SuggestionResult::Changed { suggestion } =
            handle_at(&chat, None, &restore, at(later), &unasked)
        else {
            unreachable!("a stale idea wasn't brought back");
        };
        assert_eq!(suggestion.state, Suggested);
        assert_eq!(
            suggestion.suggested_at,
            at(later).to_string(),
            "it waits from now"
        );
        assert_eq!(asked.get(), 0, "a stale idea's goal was asked after");
        // It has a new fourteen days.
        assert_eq!(
            listed_at(&chat, at(later + STALE_SECS), &|| Some(ids(&["g-open"]))),
            [(String::from("Stale"), Suggested)]
        );
        // Its goal closes: gone; and it can't be brought back while it is.
        assert_eq!(
            listed_at(&chat, at(later + 5), &|| Some(ids(&[]))),
            [(String::from("Stale"), SourceGone)]
        );
        for closed in [Some(ids(&[])), Some(ids(&["g-other"])), None] {
            let SuggestionResult::Changed { suggestion } =
                handle_at(&chat, None, &restore, at(later + 6), &|| closed.clone())
            else {
                unreachable!("the idea wasn't answered as it stands");
            };
            assert_eq!(suggestion.state, SourceGone, "{closed:?}");
        }
        assert_eq!(
            listed(&chat).first().unwrap().state,
            SourceGone,
            "nothing was written"
        );
        // The goal is open again: it comes back, and waits from then.
        let SuggestionResult::Changed { suggestion } =
            handle_at(&chat, None, &restore, at(later + 7), &|| {
                Some(ids(&["g-open"]))
            })
        else {
            unreachable!("the idea wasn't brought back");
        };
        assert_eq!(suggestion.state, Suggested);
        assert_eq!(suggestion.suggested_at, at(later + 7).to_string());
        // The owner may still start one that is gone, or set it aside.
        let _ = listed_at(&chat, at(later + 8), &|| Some(ids(&[])));
        assert!(matches!(
            handle_at(&chat, None, &SuggestionOp::Start { id }, at(later + 9), &|| None),
            SuggestionResult::Changed { suggestion } if suggestion.state == SuggestionState::Started
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stale idea no longer counts as waiting: a run suggesting after
    /// it finds room, and the page keeps it, as stale. Sixty may wait.
    #[test]
    fn a_stale_idea_makes_room_for_a_run_that_suggests() {
        let dir = scratch("room");
        let chat = config(&dir, Some("local"));
        let all = everything();
        for n in 0..MAX_WAITING {
            assert_eq!(
                suggest_at(
                    &chat,
                    &format!("r{n}"),
                    &all,
                    at(0),
                    &idea(&format!("Idea {n}"))
                ),
                SuggestResult::Suggested
            );
        }
        assert!(
            reason(&suggest_at(
                &chat,
                "late",
                &all,
                at(STALE_SECS),
                &idea("No room")
            ))
            .contains("full")
        );
        assert_eq!(
            suggest_at(&chat, "late", &all, at(STALE_SECS + 1), &idea("Room now")),
            SuggestResult::Suggested
        );
        let page = listed(&chat);
        assert_eq!(page.len(), MAX_WAITING + 1);
        assert_eq!(
            page.iter()
                .filter(|kept| kept.state == SuggestionState::Stale)
                .count(),
            MAX_WAITING
        );
        assert_eq!(
            page.first().map(|kept| kept.state),
            Some(SuggestionState::Suggested)
        );
        assert_eq!(MAX_WAITING, 60);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's open goals are read from their own goals store, as
    /// their goals page reads them; with no store, or one that can't be
    /// read, there are none to judge by. Listed through the broker's own
    /// door, an idea whose goal was closed has lost its source.
    #[test]
    fn the_owners_open_goals_are_read_from_their_store() {
        use std::str::FromStr as _;

        use hatchling_goals::GoalOutcome;
        use hatchling_memory::SessionId;
        let dir = scratch("open-goals");
        let mut chat = config(&dir, Some("local"));
        assert_eq!(open_goals(&chat), None, "no store: none to judge by");
        chat.goals.root = dir.join("goals");
        let principal = MemoryPrincipal {
            peer_uid: chat.agent_uid.as_u32(),
            session_id: SessionId::from_str("sess-ideas").unwrap(),
        };
        let store = crate::goals_sealed::open_published(&chat.goals.root).unwrap();
        let kept_open = store
            .create_goal(&principal, "Run 5k by June", "", 10)
            .unwrap();
        let closed = store.create_goal(&principal, "Read more", "", 11).unwrap();
        let _ = store
            .close_goal(&principal, &closed.id, GoalOutcome::Abandoned, 12)
            .unwrap();
        assert_eq!(open_goals(&chat), Some(ids(&[kept_open.id.as_str()])));
        // An idea from each, kept while both were open.
        let ground = |goal: &str| {
            let goal = goal.to_owned();
            move |id: &str| {
                if id == goal {
                    GoalFound::Open(String::from("a goal"))
                } else {
                    GoalFound::Absent
                }
            }
        };
        for (run, title, goal) in [
            ("r1", "From the open one", kept_open.id.as_str()),
            ("r2", "From the closed one", closed.id.as_str()),
        ] {
            let found = ground(goal);
            let kept = suggest_from(
                &chat,
                &Ground {
                    run,
                    here: &everything(),
                    goal: &found,
                    now: hatchling_scheduler::Timestamp::now(),
                },
                &idea_of(title, &[], goal),
            );
            assert_eq!(kept, SuggestResult::Suggested);
        }
        let SuggestionResult::Listed { suggestions } = handle(&chat, None, &SuggestionOp::List)
        else {
            unreachable!("the page wasn't listed");
        };
        assert_eq!(
            suggestions
                .iter()
                .map(|kept| (kept.title.as_str(), kept.state))
                .collect::<Vec<_>>(),
            [
                ("From the closed one", SuggestionState::SourceGone),
                ("From the open one", SuggestionState::Suggested)
            ]
        );
        chat.goals.root = dir.join("a-file");
        std::fs::write(&chat.goals.root, "").unwrap();
        assert_eq!(open_goals(&chat), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The record kept beside the page at `path`, in order: each event,
    /// when, and the title the idea has on the page.
    fn signals(path: &Path) -> Vec<(Event, String, String)> {
        let page = read(path).unwrap();
        let title = |id: &str| {
            page.iter()
                .find(|kept| kept.suggestion_id == id)
                .map(|kept| kept.title.clone())
                .unwrap_or_default()
        };
        std::fs::read_to_string(crate::idea_signals::beside(path))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<crate::idea_signals::Signal>(line).unwrap())
            .map(|signal| (signal.event, title(&signal.idea), signal.at))
            .collect()
    }

    /// What became of each idea is kept beside the page as it happens,
    /// once the page is written: put there, kept from a chat, fired, set
    /// aside, brought back, stale, its source gone, answered. What
    /// changes nothing, or isn't written, keeps nothing.
    #[test]
    fn what_became_of_each_idea_is_kept_beside_the_page() {
        use crate::idea_signals::Event::{
            Answered, Dismissed, Fired, Kept, Restored, SourceGone, Stale, Suggested,
        };
        let dir = scratch("signals");
        let chat = config(&dir, Some("local"));
        let all = everything();
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let path = chat.scheduler.ideas_log();
        let id = |title: &str| {
            read(&path)
                .unwrap()
                .into_iter()
                .find(|kept| kept.title == title)
                .unwrap()
                .suggestion_id
        };
        let act =
            |op: SuggestionOp, now| handle_at(&chat, None, &op, now, &|| Some(ids(&["g-open"])));
        for (run, title) in [("r1", "Plan"), ("r2", "Waits")] {
            assert_eq!(
                suggest_at(&chat, run, &all, at(0), &idea(title)),
                SuggestResult::Suggested
            );
        }
        let refused = suggest_at(&chat, "r3", &all, at(0), &idea("Plan"));
        assert_ne!(refused, SuggestResult::Suggested, "already on the page");
        let _ = act(SuggestionOp::Start { id: id("Plan") }, at(1));
        let _ = act(SuggestionOp::Dismiss { id: id("Plan") }, at(2));
        let _ = act(SuggestionOp::Restore { id: id("Plan") }, at(3));
        let missing = act(
            SuggestionOp::Start {
                id: String::from("idea-none"),
            },
            at(3),
        );
        assert_eq!(missing, SuggestionResult::NotFound);
        // Nothing to retire yet; then "Waits" is stale, and "Plan",
        // brought back at 3, isn't; then its goal is closed.
        let _ = act(SuggestionOp::List, at(4));
        let _ = act(SuggestionOp::List, at(STALE_SECS + 1));
        let _ = handle_at(
            &chat,
            None,
            &SuggestionOp::List,
            at(STALE_SECS + 2),
            &|| Some(ids(&[])),
        );
        hub.offer(
            String::from("run-9"),
            String::from("finish the list"),
            String::new(),
            0,
        );
        let _ = keep_at(&chat, Some(&hub), "run-9", at(STALE_SECS + 3));
        let _ = act(
            SuggestionOp::Start { id: id(KEPT_TITLE) },
            at(STALE_SECS + 4),
        );
        hub.new_conversation_for(id(KEPT_TITLE));
        assert!(conversation_answered(&chat, &hub, 1, Some(RUN)));
        let mut kept = signals(&path);
        let answered = kept.pop().unwrap();
        assert_eq!((answered.0, answered.1.as_str()), (Answered, KEPT_TITLE));
        let event = |event, title: &str, now| (event, title.to_owned(), at(now).to_string());
        assert_eq!(
            kept,
            [
                event(Suggested, "Plan", 0),
                event(Suggested, "Waits", 0),
                event(Fired, "Plan", 1),
                event(Dismissed, "Plan", 2),
                event(Restored, "Plan", 3),
                event(Stale, "Waits", STALE_SECS + 1),
                event(SourceGone, "Plan", STALE_SECS + 2),
                event(Kept, KEPT_TITLE, STALE_SECS + 3),
                event(Fired, KEPT_TITLE, STALE_SECS + 4),
            ]
        );
        // A page that can't be written keeps nothing of what wasn't done.
        std::fs::create_dir_all(crate::kept_log::next_path(&path)).unwrap();
        let failed = act(SuggestionOp::Dismiss { id: id("Plan") }, at(STALE_SECS + 5));
        assert_eq!(failed, SuggestionResult::Failed);
        assert_eq!(signals(&path).len(), kept.len() + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
