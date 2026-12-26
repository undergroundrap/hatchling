//! Feed runs: a feed schedule's fire, answered by the broker.
//!
//! A feed's digest is rules applied to the user's own records, so it
//! needs no cell, no model, and no tools. [`FeedLauncher`] wraps the real
//! launcher: a run that carries a feed spec is generated here, at once,
//! and every other run goes to the wrapped launcher unchanged. The
//! dispatcher delivers a feed's digest like any run's output, with its
//! retry and parking.
//!
//! Generation reads only through [`StoreReader`], whose one method runs a
//! read-only [`FeedQuery`] ([`crate::goals_ops::read_feed`]), and only
//! for the sections whose read grant the run still holds: the
//! schedule's grants minus any revoked when it fired. The principal is
//! the agent's own uid, the user the broker serves.

use hatchling_core::FeedSpec;
use hatchling_feed::{Reader, Spec, Window, generate};
use hatchling_goals::{FeedItem, FeedQuery};
use hatchling_memory::{MemoryPrincipal, SessionId};
use hatchling_scheduler::{Launcher, Run, RunRequest};

use crate::Config;

/// The task text a feed schedule is stored with: what it is, for logs.
pub const FEED_TASK: &str = "feed digest";

/// The read-only path a digest is generated through.
#[derive(Debug)]
pub struct StoreReader<'c> {
    config: &'c Config,
    principal: MemoryPrincipal,
}

impl Reader for StoreReader<'_> {
    fn read(&self, query: &FeedQuery) -> Option<Vec<FeedItem>> {
        crate::goals_ops::read_feed(
            &self.config.goals,
            &self.config.memory,
            &self.principal,
            query,
        )
    }
}

/// The digest of `feed` for the run `request`, or why there is none.
///
/// # Errors
///
/// Returns why: an unusable spec, or no session id for the reads.
pub fn digest(config: &Config, request: &RunRequest, feed: &FeedSpec) -> Result<String, String> {
    let spec = Spec::parse(feed).ok_or_else(|| String::from("the feed spec is unusable"))?;
    let session_id =
        SessionId::generate().map_err(|error| format!("no session id for the feed: {error}"))?;
    let reader = StoreReader {
        config,
        principal: MemoryPrincipal {
            peer_uid: config.agent_uid.as_u32(),
            session_id,
        },
    };
    let window = Window::ending(request.due.as_second(), spec.lookback_secs());
    Ok(generate(&spec, &request.grants, window, &reader).render())
}

/// A run: a feed's digest, ready at once, or the wrapped launcher's run.
#[derive(Debug)]
pub enum FeedRun<R> {
    /// A feed's digest, or why there is none; taken by the first poll.
    Ready(Option<Result<String, String>>),
    /// Any other run.
    Other(R),
}

impl<R: Run> Run for FeedRun<R> {
    fn poll(&mut self) -> Option<Result<String, String>> {
        match self {
            Self::Ready(outcome) => outcome.take(),
            Self::Other(run) => run.poll(),
        }
    }

    /// The wrapped run's ending: every scheduled run passes through here,
    /// and how one failed is what its notice tells the person.
    fn ending(&self) -> Option<hatchling_scheduler::Ending> {
        match self {
            Self::Ready(_) => None,
            Self::Other(run) => run.ending(),
        }
    }

    /// The wrapped run's cell: a schedule's answer is delivered as coming from
    /// it, and its line in the chat opens that run's record (#1482).
    fn cell_id(&self) -> Option<String> {
        match self {
            Self::Ready(_) => None,
            Self::Other(run) => run.cell_id(),
        }
    }

    fn server(&self) -> Option<String> {
        match self {
            Self::Ready(_) => None,
            Self::Other(run) => run.server(),
        }
    }

    fn begun(&self) {
        match self {
            Self::Ready(_) => {}
            Self::Other(run) => run.begun(),
        }
    }

    fn apart(&self) -> bool {
        match self {
            Self::Ready(_) => false,
            Self::Other(run) => run.apart(),
        }
    }

    fn answered(&self) -> bool {
        match self {
            Self::Ready(_) => false,
            Self::Other(run) => run.answered(),
        }
    }
}

/// The real launcher, with feed runs answered by the broker.
#[derive(Debug)]
pub struct FeedLauncher<'c, L> {
    config: &'c Config,
    inner: L,
}

impl<'c, L> FeedLauncher<'c, L> {
    /// `inner`, with feed runs answered from `config`'s stores.
    #[must_use]
    pub const fn new(config: &'c Config, inner: L) -> Self {
        Self { config, inner }
    }
}

impl<L: Launcher> Launcher for FeedLauncher<'_, L> {
    type Run = FeedRun<L::Run>;

    fn launch(&self, request: RunRequest) -> Result<Self::Run, String> {
        match &request.feed {
            Some(feed) => Ok(FeedRun::Ready(Some(digest(self.config, &request, feed)))),
            None => self.inner.launch(request).map(FeedRun::Other),
        }
    }

    fn launch_last(&self, request: RunRequest) -> Result<Self::Run, String> {
        if request.feed.is_some() {
            return self.launch(request);
        }
        self.inner.launch_last(request).map(FeedRun::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run that failed as `self.0` says.
    struct Ended(hatchling_scheduler::Ending);

    impl Run for Ended {
        fn poll(&mut self) -> Option<Result<String, String>> {
            Some(Err(String::from("failed")))
        }

        fn ending(&self) -> Option<hatchling_scheduler::Ending> {
            Some(self.0)
        }

        fn cell_id(&self) -> Option<String> {
            Some(String::from("cell-7"))
        }

        fn server(&self) -> Option<String> {
            Some(String::from("server-7"))
        }

        fn apart(&self) -> bool {
            self.answered()
        }

        fn answered(&self) -> bool {
            self.0 == hatchling_scheduler::Ending::Exited(69)
        }
    }

    /// Starts runs that end at once, with how it was asked to.
    struct Asked;
    impl Launcher for Asked {
        type Run = Ended;
        fn launch(&self, _: RunRequest) -> Result<Ended, String> {
            Ok(Ended(hatchling_scheduler::Ending::Exited(1)))
        }
        fn launch_last(&self, _: RunRequest) -> Result<Ended, String> {
            Ok(Ended(hatchling_scheduler::Ending::Exited(2)))
        }
    }

    /// That it's a run's last try is passed on to what starts it (#1444).
    #[test]
    fn a_last_try_is_started_as_one() {
        let config = crate::api_auth::tests::owner_config(None);
        let launcher = FeedLauncher::new(&config, Asked);
        let request = crate::run_launcher::tests::request(Vec::new());
        let code = |run: Result<FeedRun<Ended>, String>| run.unwrap().ending();
        let exited = |code| Some(hatchling_scheduler::Ending::Exited(code));
        assert_eq!(code(launcher.launch(request.clone())), exited(1));
        assert_eq!(code(launcher.launch_last(request)), exited(2));
    }

    /// Found on a real install: a failed run's notice said only that
    /// something went wrong, because the wrapper every scheduled run
    /// passes through dropped how the run ended.
    #[test]
    fn a_wrapped_run_says_how_it_ended() {
        let ending = hatchling_scheduler::Ending::Exited(69);
        let mut wrapped = FeedRun::Other(Ended(ending));
        assert!(matches!(wrapped.poll(), Some(Err(_))));
        assert_eq!(wrapped.ending(), Some(ending));
        assert!(wrapped.answered(), "whether its model answered, too");
        assert_eq!(wrapped.cell_id().as_deref(), Some("cell-7"));
        assert_eq!(wrapped.server().as_deref(), Some("server-7"));
        assert!(
            wrapped.apart(),
            "nor is a separate chat's taken for another"
        );
        let other = FeedRun::Other(Ended(hatchling_scheduler::Ending::Exited(1)));
        assert!(!other.answered() && !other.apart());
        let feed = FeedRun::<Ended>::Ready(Some(Ok(String::from("digest"))));
        assert_eq!(feed.ending(), None, "a feed's digest has no run to end");
        assert!(!feed.answered(), "and calls no model");
        assert_eq!((feed.cell_id(), feed.server()), (None, None));
        assert!(!feed.apart());
    }

    /// The methods of [`Run`] have defaults, so a wrapper that leaves one out
    /// says nothing of the run it wraps, and nobody is told: `FeedRun` left
    /// out two (#1482). Each wrapper passes on each of them, by the sources.
    #[test]
    fn each_wrapper_passes_on_every_method_of_a_run() {
        let within = |source: &'static str, from: &str| {
            let (_, after) = source.split_once(from).unwrap();
            after.split_once("\n}\n").unwrap().0
        };
        let a_run = within(
            include_str!("../../hatchling-scheduler/src/dispatcher.rs"),
            "\npub trait Run {\n",
        );
        let methods: Vec<&str> = a_run
            .lines()
            .filter_map(|line| line.strip_prefix("    fn ")?.split_once('('))
            .map(|(name, _)| name)
            .collect();
        assert!(
            methods.contains(&"poll") && methods.contains(&"cell_id"),
            "{methods:?}"
        );
        for (wrapper, source) in [
            ("FeedRun", include_str!("feed_run.rs")),
            ("ScriptRun", include_str!("script_run.rs")),
        ] {
            let passed = within(source, &format!("\nimpl<R: Run> Run for {wrapper}<R> {{\n"));
            for method in &methods {
                let handed_on = format!("Self::Other(run) => run.{method}()");
                assert!(passed.contains(&handed_on), "{wrapper} leaves out {method}");
            }
        }
    }
}
