//! WO-065, end to end in real cells: the card for a site says what the run
//! had read from outside before it asked.
//!
//! Each run is a chat's, in a real cell, started by the broker's own chat
//! and cell launcher: what it read is the broker's record of its own
//! session, as in the product. The cell's program is
//! `hatchling-run-fixture`, which asks for pages with `fetch:` and opens
//! them in its browser with `open:`, as the agent's `web_fetch` and
//! `browser` tools do. The owner here approves every card as it comes,
//! and the pages a run reads are the test's own ([`web_ops::read_with`]),
//! so nothing leaves the machine.
#![allow(
    clippy::unwrap_used,
    reason = "fixtures: a failed setup must fail the calling test loudly"
)]

#[allow(
    dead_code,
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use common::{guard_cell_available, mapped_agent_uid, run_fixture_binary};
use hatchling_broker::api_stream::Bus;
use hatchling_broker::browser_proxy::Route;
use hatchling_broker::browser_session::BrowserSettings;
use hatchling_broker::chat_run::{Chat, Step};
use hatchling_broker::{
    CellIds, CellLauncher, Config, EgressConfig, GoalsConfig, MemoryConfig, RunEnv,
    SchedulerConfig, SpaceConfig, VaultConfig, WebConfig, approval_board, browser_ops, web_ops,
};
use hatchling_channel::Message;
use hatchling_core::ui::{Decision, UiEventBody};
use hatchling_core::{LogLevel, PeerUid, ScheduleGrant};
use hatchling_egress::web::{Fetched, Page};
use hatchling_scheduler::{Launcher, RunRequest, Timestamp};
use hatchling_vault::MasterKey;

/// How long a test waits for a real run to answer.
const RUN_DEADLINE: Duration = Duration::from_secs(90);

/// The text of every page a run here reads.
const PAGE: &str = "a page the test served";

/// The mark on a card asked for after a page was read.
const READ_A_PAGE: &str =
    "it had read from outside: a web page. What it read could be steering this request.";

/// The mark on a card asked for after a page was opened in the browser.
const OPENED_A_PAGE: &str =
    "it had read from outside: pages in its browser. What it read could be steering this request.";

/// The mark on a card asked for by a run in a conversation an earlier run
/// read from outside in.
const EARLIER: &str = "it had read from outside: what an earlier run in this conversation read, or files sent in to it. What it read could be steering this request.";

/// A test's base under `/tmp`: short paths, for the runs' sockets.
/// Removed when the test ends, pass or fail.
fn base(name: &str) -> common::TestDir {
    let base = PathBuf::from(format!("/tmp/hlsm-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    common::TestDir::guard(base)
}

/// The broker's config under `base`, with the web on and nothing refused.
fn config(base: &Path) -> Config {
    let vault_root = base.join("vault");
    Config {
        socket: "/tmp/hatchling-test-sitemark-dummy/broker.sock"
            .parse()
            .unwrap(),
        agent_uid: PeerUid::from_kernel(mapped_agent_uid()),
        socket_mode: 0o600,
        max_connections: 16,
        scheduler: SchedulerConfig {
            root: base.join("schedules"),
            ..SchedulerConfig::disabled()
        },
        log_level: LogLevel::Error,
        vault: VaultConfig {
            key_file: VaultConfig::default_key_file(&vault_root),
            root: vault_root,
        },
        egress: EgressConfig {
            allowlist: hatchling_broker::EgressAllowlist::default(),
            grants: Vec::new(),
        },
        channels: vec![String::from("local")],
        channel_accounts: Vec::new(),
        channel_ingress: None,
        skills: hatchling_broker::SkillConfig::disabled(),
        memory: MemoryConfig {
            root: PathBuf::new(),
            grants: Vec::new(),
            own: None,
        },
        artifacts: hatchling_broker::ArtifactConfig::disabled(),
        spaces: SpaceConfig::disabled(),
        web: WebConfig {
            enabled: true,
            ..WebConfig::off()
        },
        goals: GoalsConfig::disabled(),
    }
}

fn env(config: &Config) -> RunEnv {
    RunEnv {
        spawner: common::spawner(),
        agent_bin: run_fixture_binary().unwrap(),
        run_root: config.scheduler.run_root(),
        timeout: RUN_DEADLINE,
        chat_timeout: RUN_DEADLINE,
    }
}

/// Every page a served session reads, from now on: [`PAGE`], at the URL
/// asked for. Set once for this test binary.
fn serve_pages() {
    static SET: Once = Once::new();
    SET.call_once(|| {
        let read: web_ops::Fetcher = Arc::new(|url| {
            Ok(Fetched::Page(Page {
                url: url.clone(),
                status: 200,
                html: false,
                text: String::from(PAGE),
                truncated: false,
            }))
        });
        assert!(
            web_ops::read_with(read),
            "nothing else sets how pages are read"
        );
    });
}

/// Takes every answer.
#[derive(Default)]
struct Shown(Mutex<Vec<String>>);

impl hatchling_scheduler::Delivery for Shown {
    fn deliver(&self, channel: &str, text: &str) -> Result<(), String> {
        self.deliver_verbatim(channel, text).map(|_| ())
    }

    fn deliver_verbatim(&self, _channel: &str, text: &str) -> Result<bool, String> {
        self.0.lock().unwrap().push(text.to_owned());
        Ok(true)
    }
}

/// Starts runs as another launcher does, and hands each back only after a
/// while: its cell runs by then.
struct Late<L>(L, Duration);

impl<L: Launcher> Launcher for Late<L> {
    type Run = L::Run;

    fn launch(&self, request: RunRequest) -> Result<Self::Run, String> {
        let run = self.0.launch(request);
        std::thread::sleep(self.1);
        run
    }
}

/// A site card as the owner saw it: its site, and its "Before it asked",
/// if it had one.
type Card = (String, Option<String>);

/// Sends each of `messages` to a chat, in the conversation it names, each
/// run in a real cell under `config`, the owner approving every card as it
/// comes. Gives back each message's answer and the site cards put to the
/// owner while it ran, in order.
fn chat(config: &Config, messages: &[(&str, u64)], late: Duration) -> Vec<(String, Vec<Card>)> {
    let board = approval_board::board(config);
    let bus = Arc::new(Bus::starting_at(1));
    board.attach(Arc::clone(&bus));
    let key = MasterKey::generate().unwrap();
    let shown = Shown::default();
    let cards = Mutex::new(Vec::<Card>::new());
    // A decision the board refused: the run would wait for an owner who
    // never answers, so the test says why.
    let refused = Mutex::new(Vec::<String>::new());
    let done = AtomicBool::new(false);
    let mut answered = Vec::new();
    std::thread::scope(|scope| {
        // The approver stops when the runs end, or a check among them
        // fails: the scope waits for it before it fails the test.
        let _stop = Stop(&done);
        scope.spawn(|| {
            let mut seen = None;
            while !done.load(Ordering::SeqCst) {
                for event in bus.wait_after(seen, Duration::from_millis(100)) {
                    seen = Some(event.seq);
                    let UiEventBody::Confirmation(card) = event.body else {
                        continue;
                    };
                    let field = |label: &str| {
                        card.fields
                            .iter()
                            .find(|field| field.label == label)
                            .map(|field| field.value.clone())
                    };
                    cards
                        .lock()
                        .unwrap()
                        .push((field("Site").unwrap_or_default(), field("Before it asked")));
                    if let Err(refusal) = board.decide(
                        &card.confirmation_id,
                        card.revision,
                        &card.digest,
                        Decision::Approve,
                        Timestamp::now().as_second(),
                    ) {
                        refused.lock().unwrap().push(format!("{refusal:?}"));
                    }
                }
            }
        });
        let launcher = Late(CellLauncher::new(scope, config, &key, env(config)), late);
        let mut chat = Chat::new(vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }]);
        for &(text, conversation) in messages {
            let mut message = Some((
                Message {
                    sender: hatchling_channel::SenderId(String::from("api")),
                    channel: hatchling_channel::ChannelId::local(),
                    text: text.to_owned(),
                },
                conversation,
            ));
            let deadline = Instant::now() + RUN_DEADLINE;
            while chat.step(
                || message.take(),
                conversation,
                &launcher,
                &shown,
                Timestamp::now(),
            ) != Step::Answered
            {
                assert!(
                    Instant::now() < deadline,
                    "the chat run never answered; decisions refused: {:?}",
                    refused.lock().unwrap()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            let answer = shown.0.lock().unwrap().last().cloned().unwrap_or_default();
            answered.push((answer, std::mem::take(&mut *cards.lock().unwrap())));
        }
    });
    assert_eq!(
        *refused.lock().unwrap(),
        Vec::<String>::new(),
        "every yes was taken"
    );
    answered
}

/// Says the approver is done when dropped: when the runs end, or a check
/// among them fails.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Whether the run's answer to `probe` has `text` in it.
fn answered(answer: &str, probe: &str, text: &str) -> bool {
    answer
        .lines()
        .find_map(|line| line.strip_prefix(probe)?.strip_prefix('='))
        .is_some_and(|answer| answer.contains(text))
}

/// A run's cell runs before the chat can note what the run was given. What it
/// asks for by then is answered only once that's noted, so its card says
/// what's so, and not that it can't be told.
#[test]
fn a_run_that_asks_before_its_chat_noted_it_waits_for_that() {
    if !guard_cell_available().unwrap() {
        return;
    }
    serve_pages();
    let base = base("early");
    let runs = chat(
        &config(&base),
        &[("fetch:https://b.test/y", 0), ("fetch:https://b.test/y", 0)],
        Duration::from_secs(1),
    );
    let [clean, later] = <[_; 2]>::try_from(runs).unwrap();
    let site = String::from("https://b.test");
    assert_eq!(clean.1, [(site.clone(), None)], "{clean:?}");
    let earlier = Some(String::from(EARLIER));
    assert_eq!(later.1, [(site, earlier)], "{later:?}");
}

/// A run that read nothing from outside asks for a site on a card with no
/// mark. One that read a page first asks for the next site on a card that
/// says it had, and which kind. A later run in that conversation that read
/// nothing itself is marked by the earlier run's reading; a run in a new
/// conversation isn't.
#[test]
fn a_site_card_from_a_real_cell_says_whether_the_run_had_read_a_page() {
    if !guard_cell_available().unwrap() {
        return;
    }
    serve_pages();
    let base = base("fetch");
    let config = config(&base);
    let runs = chat(
        &config,
        &[
            ("fetch:https://b.test/y", 0),
            ("fetch:https://a.test/x fetch:https://b.test/y", 1),
            ("fetch:https://c.test/z", 1),
            ("fetch:https://c.test/z", 2),
        ],
        Duration::ZERO,
    );
    let site = |host: &str| format!("https://{host}");
    let [clean, read, later, new] = <[_; 4]>::try_from(runs).unwrap();
    assert_eq!(clean.1, [(site("b.test"), None)], "{clean:?}");
    assert!(
        answered(&clean.0, "fetch:https://b.test/y", PAGE),
        "{clean:?}"
    );
    assert_eq!(
        read.1,
        [
            (site("a.test"), None),
            (site("b.test"), Some(String::from(READ_A_PAGE)))
        ],
        "{read:?}"
    );
    assert!(
        answered(&read.0, "fetch:https://a.test/x", PAGE),
        "{read:?}"
    );
    assert_eq!(
        later.1,
        [(site("c.test"), Some(String::from(EARLIER)))],
        "{later:?}"
    );
    assert_eq!(new.1, [(site("c.test"), None)], "{new:?}");
}

/// What the browser test needs, or `None` to skip: the browser, its
/// controller and the delegated group.
fn browser() -> Option<(PathBuf, PathBuf, PathBuf)> {
    let required = |name: &str| std::env::var(name).is_ok_and(|value| value == "1");
    let Some(browser) = std::env::var_os("HATCHLING_TEST_BROWSER").map(PathBuf::from) else {
        assert!(
            !required("HATCHLING_REQUIRE_BROWSER"),
            "HATCHLING_REQUIRE_BROWSER=1 but HATCHLING_TEST_BROWSER isn't set"
        );
        return None;
    };
    let controller = match common::browser_controller_binary() {
        Ok(controller) => controller,
        Err(missing) => {
            assert!(!required("HATCHLING_REQUIRE_BROWSER"), "{missing}");
            return None;
        }
    };
    let Some(group) = std::env::var_os("HATCHLING_TEST_CGROUP").map(PathBuf::from) else {
        assert!(
            !required("HATCHLING_REQUIRE_CGROUP"),
            "HATCHLING_REQUIRE_CGROUP=1 but no delegation"
        );
        return None;
    };
    Some((browser, controller, group))
}

/// A run that opened a page in its browser asks for the next site on a
/// card that says it had read pages in its browser. The page here never
/// loads (no name is found for it), as one a site cuts off doesn't: the
/// browser may have shown the run part of it, so it counts. A run that
/// read a page first asks to open one on a card that says so.
#[test]
fn a_site_card_from_a_real_cell_says_the_run_had_opened_a_page_in_its_browser() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let Some((browser, controller, group)) = browser() else {
        return;
    };
    serve_pages();
    let sha256 = hatchling_broker::browser_bundle::digest(browser.parent().unwrap()).unwrap();
    let settings = BrowserSettings::parse(|key| match key {
        "HATCHLING_BROWSER" => Some(browser.display().to_string()),
        "HATCHLING_BROWSER_SHA256" => Some(sha256.clone()),
        "HATCHLING_BROWSER_CONTROLLER" => Some(controller.display().to_string()),
        "HATCHLING_BROWSER_FONTS" => Some(String::from("/usr/share/fonts")),
        _ => None,
    })
    .unwrap();
    // The route finds no site's address, and records each name it's asked
    // for: the browser asks only once the owner granted the site.
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let nowhere = {
        let asked = Arc::clone(&asked);
        Route::with(
            move |destination| {
                asked.lock().unwrap().push(destination.to_owned());
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            },
            |_| false,
        )
    };
    assert!(
        browser_ops::configure_routed(
            settings,
            Some(group),
            common::spawner(),
            CellIds::default(),
            nowhere
        )
        .unwrap(),
        "nothing else sets up this binary's browsers"
    );
    let base = base("browser");
    let config = config(&base);
    let runs = chat(
        &config,
        &[
            ("open:https://a.test/ fetch:https://b.test/y", 0),
            ("fetch:https://b.test/y open:https://a.test/", 1),
        ],
        Duration::ZERO,
    );
    let site = |host: &str| format!("https://{host}");
    let [run, read_first] = <[_; 2]>::try_from(runs).unwrap();
    assert_eq!(
        run.1,
        [
            (site("a.test"), None),
            (site("b.test"), Some(String::from(OPENED_A_PAGE)))
        ],
        "{run:?}"
    );
    let asked = asked.lock().unwrap().clone();
    assert!(
        !asked.is_empty() && asked.iter().all(|destination| destination == "a.test:443"),
        "the browser went for the page it was granted, through the broker, and nothing else: {asked:?}"
    );
    assert!(
        answered(&run.0, "open:https://a.test/", "Failed"),
        "{run:?}"
    );
    // A run that read a page first asks to open one on a card that says so.
    assert_eq!(
        read_first.1,
        [
            (site("b.test"), None),
            (site("a.test"), Some(String::from(READ_A_PAGE)))
        ],
        "{read_first:?}"
    );
}
