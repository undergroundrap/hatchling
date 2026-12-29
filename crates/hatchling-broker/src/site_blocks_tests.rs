use hatchling_core::ui::{Decision, GrantOp};
use hatchling_vault::{MasterKey, Store};

use super::*;
use crate::site_grants::handle_grant_op;

/// A time things are done at in these tests.
const T: i64 = 1_790_000_000;

/// A config whose grants and blocks are kept in a scratch directory.
fn kept(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("blocks-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = scratch.0.join("vault");
    config.web.grants = scratch.0.join("sites");
    (config, scratch, MasterKey::generate().unwrap())
}

/// The owner's `op`, as the app sends it.
pub(crate) fn as_owner(config: &Config, keys: &dyn OpensStores, op: &GrantOp) -> GrantResult {
    handle_grant_op(
        config,
        keys,
        op,
        hatchling_scheduler::Timestamp::now().as_second(),
    )
}

/// The owner blocks `site`, as on its card.
pub(crate) fn blocks(config: &Config, keys: &dyn OpensStores, site: &str) -> GrantResult {
    as_owner(
        config,
        keys,
        &GrantOp::Block {
            site: site.to_owned(),
        },
    )
}

/// The owner lifts the block of `host`, as listed.
pub(crate) fn lifts(config: &Config, keys: &dyn OpensStores, host: &str) -> GrantResult {
    as_owner(
        config,
        keys,
        &GrantOp::Unblock {
            host: host.to_owned(),
        },
    )
}

/// As a broker started again: its copy of the list is gone.
fn restarted(config: &Config) {
    KNOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&config.web.grants);
}

fn is_blocked(host: &str) -> GrantResult {
    GrantResult::Blocked {
        host: host.to_owned(),
    }
}

/// The settings `config` gives each kind of run, as the broker starts one: a
/// chat's, a side chat's, a schedule's, a hook's, and a subagent's of the first
/// three.
pub(crate) fn runs_under(config: &Config) -> Vec<(&'static str, Config)> {
    let request = |chat, side: Option<&str>, event| hatchling_scheduler::RunRequest {
        schedule_id: String::from("sch-1"),
        task: String::from("t"),
        grants: Vec::new(),
        due: hatchling_scheduler::Timestamp::UNIX_EPOCH,
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event,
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
        past: hatchling_scheduler::Past::Shared,
    };
    let socket: hatchling_core::SocketPath =
        "/tmp/hatchling-blocked-run/broker.sock".parse().unwrap();
    let run = |chat, side, event| {
        let request = request(chat, side, event);
        crate::run_launcher::scoped_config(config, &request, "run-1", socket.clone())
    };
    let helper =
        |parent: &Config| crate::subagent_ops::child_config(parent, &[], "run-2", socket.clone());
    let hook = hatchling_core::HookSource::ChannelMessage {
        channel: String::from("local"),
    };
    let (chat, schedule) = (run(true, None, None), run(false, None, None));
    let side = run(true, Some("chat-1"), None);
    assert_eq!(side.scheduler.side_chat.as_deref(), Some("chat-1"));
    vec![
        ("a chat's subagent", helper(&chat)),
        ("a side chat's subagent", helper(&side)),
        ("a schedule's subagent", helper(&schedule)),
        ("a chat", chat),
        ("a side chat", side),
        ("a schedule", schedule),
        ("a hook", run(false, None, Some(hook))),
    ]
}

/// The hosts listed, with when each was blocked.
fn listed(config: &Config, keys: &dyn OpensStores) -> Vec<(String, String)> {
    let answer = handle_grant_op(config, keys, &GrantOp::ListBlocked, T);
    let GrantResult::BlockedSites { sites } = answer else {
        unreachable!("not a list: {answer:?}");
    };
    sites
        .into_iter()
        .map(|site| (site.host, site.blocked_at))
        .collect()
}

/// What each spelling blocks: the host, less a leading `www.` where two
/// labels remain, whatever the case and the port.
#[test]
fn each_spelling_blocks_its_host() {
    for (written, host) in [
        ("https://shop.example", Some("shop.example")),
        ("HTTPS://Shop.Example/", Some("shop.example")),
        ("https://shop.example:8443", Some("shop.example")),
        ("https://www.shop.example", Some("shop.example")),
        ("https://www.www.shop.example", Some("www.shop.example")),
        ("https://www.example", Some("www.example")),
        ("https://wwwshop.example", Some("wwwshop.example")),
        ("https://mail.shop.example", Some("mail.shop.example")),
        ("https://shop.example.", None),
        ("https://192.0.2.7", None),
        ("https://[2001:db8::7]", None),
        ("https://\u{449}op.example", None),
        ("http://shop.example", None),
        ("https://you@shop.example", None),
        ("shop.example", None),
        ("", None),
    ] {
        assert_eq!(host_of(written).as_deref(), host, "{written:?}");
    }
}

/// What a block covers: its host and every name under it, ending at a dot.
#[test]
fn a_block_covers_its_host_and_every_name_under_it() {
    for (host, covered) in [
        ("shop.example", true),
        ("www.shop.example", true),
        ("m.shop.example", true),
        ("a.b.shop.example", true),
        ("notshop.example", false),
        ("example", false),
        ("shop.example.com", false),
        ("other.example", false),
    ] {
        assert_eq!(is_or_under(host, "shop.example"), covered, "{host}");
        for port in ["443", "8443"] {
            assert_eq!(
                covers_destination("shop.example", &format!("{host}:{port}")),
                covered,
                "{host}:{port}"
            );
        }
        assert_eq!(
            covers_site("shop.example", &format!("https://{host}:8443")),
            covered
        );
    }
    assert!(!covers_site("shop.example", "shop.example"), "not a site");
    assert!(
        !is_or_under("shop.example", "mail.shop.example"),
        "a parent"
    );
}

/// Blocked, listed with its first date, and lifted once; what isn't a site
/// blocks nothing.
#[test]
fn a_site_is_blocked_listed_and_lifted() {
    let (config, _scratch, keys) = kept("list");
    let block = |site: &str, at| {
        handle_grant_op(
            &config,
            &keys,
            &GrantOp::Block {
                site: site.to_owned(),
            },
            at,
        )
    };
    assert!(any(&config), "not read yet: none can say");
    assert_eq!(listed(&config, &keys), []);
    assert!(!any(&config), "read, and none");
    assert_eq!(
        block("https://www.shop.example:8443", T),
        is_blocked("shop.example")
    );
    assert!(any(&config), "one");
    assert_eq!(
        block("https://shop.example", T + 60),
        is_blocked("shop.example")
    );
    assert_eq!(
        block("https://news.example", T + 61),
        is_blocked("news.example")
    );
    assert_eq!(block("shop.example", T), GrantResult::NotASite);
    assert_eq!(
        listed(&config, &keys),
        [
            (String::from("news.example"), rfc3339(T + 61)),
            (String::from("shop.example"), rfc3339(T)),
        ],
        "the first date kept"
    );
    assert_eq!(look(&config, &keys, "m.shop.example"), Some(OWNER_BLOCKED));
    assert_eq!(look(&config, &keys, "notshop.example"), None);
    assert_eq!(
        lifts(&config, &keys, "https://shop.example"),
        GrantResult::NotFound,
        "the host as listed, alone"
    );
    assert_eq!(
        lifts(&config, &keys, "shop.example"),
        GrantResult::Unblocked
    );
    assert_eq!(lifts(&config, &keys, "shop.example"), GrantResult::NotFound);
    assert_eq!(look(&config, &keys, "shop.example"), None);
    assert_eq!(look(&config, &keys, "news.example"), Some(OWNER_BLOCKED));
}

/// What `doctor` is told of the list is there or it isn't. A note that can't
/// be read or taken away is an error, and never good news.
#[test]
fn a_note_for_doctor_that_cant_be_read_isnt_good_news() {
    let scratch = crate::api_auth::tests::scratch("blocks-note");
    let dir = scratch.0.join("owner");
    assert!(noted(&dir, LastRead::Fine).is_ok(), "no note to take away");
    assert_eq!(last_read_in(&dir).unwrap(), LastRead::Fine);
    noted(&dir, LastRead::Damaged).unwrap();
    assert_eq!(last_read_in(&dir).unwrap(), LastRead::Damaged);
    noted(&dir, LastRead::Fine).unwrap();
    assert_eq!(last_read_in(&dir).unwrap(), LastRead::Fine);
    // A directory in its place is neither read nor taken away.
    std::fs::create_dir(dir.join(UNREAD_FILE)).unwrap();
    assert!(noted(&dir, LastRead::Fine).is_err());
    assert!(last_read_in(&dir).is_err());
}

/// A name with two `www.` in front keeps one, and the list still reads.
#[test]
fn a_block_of_a_www_name_is_read_back() {
    let (config, _scratch, keys) = kept("www");
    assert_eq!(
        blocks(&config, &keys, "https://www.www.shop.example"),
        is_blocked("www.shop.example")
    );
    restarted(&config);
    assert_eq!(look(&config, &keys, "shop.example"), None);
    assert_eq!(
        look(&config, &keys, "www.shop.example"),
        Some(OWNER_BLOCKED)
    );
}

/// With no store given nothing is kept, and nothing is blocked.
#[test]
fn without_a_store_blocking_is_off() {
    let config = crate::api_auth::tests::owner_config(None);
    let keys = MasterKey::generate().unwrap();
    assert!(!of(&config).refuses("shop.example:443"));
    assert_eq!(
        blocks(&config, &keys, "https://shop.example"),
        GrantResult::Off
    );
    assert_eq!(lifts(&config, &keys, "shop.example"), GrantResult::Off);
    assert_eq!(
        as_owner(&config, &keys, &GrantOp::ListBlocked),
        GrantResult::Off
    );
    assert_eq!(look(&config, &keys, "shop.example"), None);
    assert_eq!(asking(&config, "shop.example", || 1), Ok(1));
}

/// The hundred first stand, and the next is refused: none is dropped to
/// make room. The longest list fits an entry and a frame, and one blocked
/// already can be blocked again.
#[test]
fn a_hundred_sites_are_blocked_and_no_more() {
    let (config, _scratch, keys) = kept("full");
    let label = "a".repeat(61);
    let host = |n: usize| {
        let first = format!("{n:03}{}", "b".repeat(58));
        format!("{first}.{label}.{label}.{label}.ab")
    };
    for n in 0..MAX_BLOCKED {
        let name = host(n);
        assert!(name.len() > 245, "a long name: {}", name.len());
        assert_eq!(
            blocks(&config, &keys, &format!("https://{name}")),
            is_blocked(&name)
        );
    }
    assert_eq!(
        blocks(&config, &keys, "https://shop.example"),
        GrantResult::BlocksFull
    );
    assert_eq!(
        blocks(&config, &keys, &format!("https://{}", host(7))),
        is_blocked(&host(7)),
        "blocked already"
    );
    restarted(&config);
    let answer = as_owner(&config, &keys, &GrantOp::ListBlocked);
    assert!(hatchling_core::fits_one_frame(&answer));
    assert_eq!(listed(&config, &keys).len(), MAX_BLOCKED);
    for n in [0, 50, MAX_BLOCKED - 1] {
        assert_eq!(look(&config, &keys, &host(n)), Some(OWNER_BLOCKED));
    }
    assert_eq!(look(&config, &keys, "shop.example"), None);
    assert_eq!(lifts(&config, &keys, &host(0)), GrantResult::Unblocked);
    assert_eq!(
        blocks(&config, &keys, "https://shop.example"),
        is_blocked("shop.example")
    );
}

/// Kept: a broker started again refuses it all the same.
#[test]
fn a_block_holds_after_a_restart() {
    let (config, _scratch, keys) = kept("restart");
    blocks(&config, &keys, "https://shop.example");
    restarted(&config);
    assert_eq!(look(&config, &keys, "shop.example"), Some(OWNER_BLOCKED));
    assert_eq!(look(&config, &keys, "other.example"), None);
}

/// Until the list has been read, the proxy refuses every site.
#[test]
fn a_list_not_read_yet_refuses_every_site() {
    let (config, _scratch, keys) = kept("unread");
    let blocks = of(&config);
    assert!(blocks.refuses("other.example:443"));
    assert!(
        Blocks::default().refuses("other.example:443"),
        "nor one made by itself"
    );
    assert_eq!(asking(&config, "other.example", || ()), Err(UNREADABLE));
    assert_eq!(look(&config, &keys, "other.example"), None, "read now");
    assert!(!blocks.refuses("other.example:443"));
}

/// A damaged list's error says where, never what it holds.
#[test]
fn a_damaged_lists_error_says_nothing_it_holds() {
    let (config, _scratch, keys) = kept("damaged-unsaid");
    let vault = SealedVault::open_in(&config.web.grants, &keys, Store::SITES).unwrap();
    vault
        .store(&name().unwrap(), &crate::error::marked::record())
        .unwrap();
    let error = read(&vault).unwrap_err();
    crate::error::marked::is_unsaid_in(&error, "the blocked sites are corrupt");
}

/// A damaged list refuses every site, the app's list fails, nothing is
/// written over it, and doctor's note says so, until it's mended: seen
/// without a restart.
#[test]
fn a_damaged_list_refuses_every_site_until_its_mended() {
    let (mut config, scratch, keys) = kept("damaged");
    config.scheduler.root = scratch.0.join("schedules");
    let owner = config.scheduler.owner_dir();
    blocks(&config, &keys, "https://shop.example");
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::Fine);
    let file = config.web.grants.join(ENTRY);
    let whole = std::fs::read(&file).unwrap();
    let vault = SealedVault::open_in(&config.web.grants, &keys, Store::SITES).unwrap();
    let sealed = |text: &str| {
        vault
            .store(
                &name().unwrap(),
                &Secret::new(text.as_bytes().to_vec()).unwrap(),
            )
            .unwrap();
        std::fs::read(&file).unwrap()
    };
    let crowd: Vec<String> = (0..=MAX_BLOCKED)
        .map(|n| format!("\"n{n}.example\":1"))
        .collect();
    for bytes in [
        b"nothing sealed".to_vec(),
        sealed("not a list"),
        sealed("{\"b\":{\"Shop.example\":1}}"),
        sealed("{\"b\":{\"shop.example:8443\":1}}"),
        sealed("{\"b\":{\"shop.example\":-1}}"),
        sealed(&format!("{{\"b\":{{{}}}}}", crowd.join(","))),
    ] {
        std::fs::write(&file, &bytes).unwrap();
        restarted(&config);
        read_at_start(&config, &keys);
        assert_eq!(
            last_read_in(&owner).unwrap(),
            LastRead::Fine,
            "the web is off: not read"
        );
        config.web.enabled = true;
        read_at_start(&config, &keys);
        config.web.enabled = false;
        assert_eq!(
            last_read_in(&owner).unwrap(),
            LastRead::Damaged,
            "doctor can say so"
        );
        for host in ["shop.example", "other.example"] {
            assert_eq!(look(&config, &keys, host), Some(UNREADABLE));
        }
        assert!(of(&config).refuses("other.example:443"));
        for op in [
            GrantOp::ListBlocked,
            GrantOp::Block {
                site: String::from("https://news.example"),
            },
            GrantOp::Unblock {
                host: String::from("shop.example"),
            },
        ] {
            assert_eq!(as_owner(&config, &keys, &op), GrantResult::Failed);
        }
        let grants = SiteGrants::of(&config, &keys).unwrap();
        assert!(grants.allow("https://other.example", T).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), bytes, "left as it is");
        std::fs::write(&file, &whole).unwrap();
        assert_eq!(look(&config, &keys, "shop.example"), Some(OWNER_BLOCKED));
        assert_eq!(look(&config, &keys, "other.example"), None);
        assert_eq!(last_read_in(&owner).unwrap(), LastRead::Fine, "mended");
    }
}

/// Once read, the list holds whatever becomes of its store: the blocked site
/// stays blocked, and no other is refused for it.
#[test]
fn a_list_once_read_stands_though_its_store_cant_be_opened_since() {
    let (mut config, scratch, keys) = kept("stands");
    config.scheduler.root = scratch.0.join("schedules");
    blocks(&config, &keys, "https://shop.example");
    let stranger = MasterKey::generate().unwrap();
    assert_eq!(
        as_owner(&config, &stranger, &GrantOp::ListBlocked),
        GrantResult::Failed
    );
    // As the proxy asks, which reads nothing again.
    assert!(of(&config).refuses("shop.example:443"));
    assert!(!of(&config).refuses("other.example:443"));
    assert_eq!(
        last_read_in(&config.scheduler.owner_dir()).unwrap(),
        LastRead::Fine
    );
}

/// A damaged list is said once, not again with each visit it refuses.
#[test]
fn a_damaged_list_is_said_once() {
    let (mut config, scratch, keys) = kept("said-once");
    config.scheduler.root = scratch.0.join("schedules");
    let owner = config.scheduler.owner_dir();
    blocks(&config, &keys, "https://shop.example");
    std::fs::write(config.web.grants.join(ENTRY), b"nothing sealed").unwrap();
    restarted(&config);
    assert_eq!(look(&config, &keys, "other.example"), Some(UNREADABLE));
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::Damaged);
    noted(&owner, LastRead::Fine).unwrap();
    assert_eq!(look(&config, &keys, "other.example"), Some(UNREADABLE));
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::Fine, "not again");
}

/// A key that can't open the store closes the web only when a list is there:
/// an owner who never blocked a site is asked for each, as before. Nothing is
/// listed, a block says that the store can't be opened, and doctor does too.
#[test]
fn a_store_that_cant_be_opened_refuses_every_site_only_if_it_keeps_a_list() {
    let (mut config, scratch, keys) = kept("stranger");
    config.scheduler.root = scratch.0.join("schedules");
    let owner = config.scheduler.owner_dir();
    let stranger = MasterKey::generate().unwrap();
    SiteGrants::of(&config, &keys)
        .unwrap()
        .allow("https://other.example", T)
        .unwrap();
    restarted(&config);
    assert_eq!(look(&config, &stranger, "shop.example"), None);
    assert!(!of(&config).refuses("shop.example:443"));
    assert_eq!(asking(&config, "shop.example", || 1), Ok(1));
    assert_eq!(listed(&config, &stranger), []);
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::NeverKept);
    assert_eq!(
        blocks(&config, &stranger, "https://shop.example"),
        GrantResult::StoreShut
    );
    assert!(!config.web.grants.join(ENTRY).exists());
    assert_eq!(look(&config, &stranger, "shop.example"), None);

    // The key that opens it again: what's asked for next sees it.
    assert_eq!(look(&config, &keys, "shop.example"), None);
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::Fine);
    blocks(&config, &keys, "https://shop.example");
    restarted(&config);
    for host in ["shop.example", "other.example"] {
        assert_eq!(look(&config, &stranger, host), Some(UNREADABLE), "{host}");
    }
    assert!(of(&config).refuses("other.example:443"));
    assert_eq!(last_read_in(&owner).unwrap(), LastRead::Damaged);
    let list = as_owner(&config, &stranger, &GrantOp::ListBlocked);
    assert_eq!(list, GrantResult::Failed);
    let block = blocks(&config, &stranger, "https://news.example");
    assert_eq!(block, GrantResult::Failed);
}

/// A store that couldn't be opened and kept no list is looked at again each
/// time. Put back with a list in it while the broker runs, the list holds
/// from the next look, whichever that is, and a block adds to it.
#[test]
fn a_list_that_comes_back_as_the_broker_runs_holds() {
    let list = GrantOp::ListBlocked;
    let block = GrantOp::Block {
        site: String::from("https://news.example"),
    };
    for (name, first) in [
        ("look", None),
        ("list", Some(&list)),
        ("block", Some(&block)),
    ] {
        let (mut config, scratch, keys) = kept(&format!("back-{name}"));
        config.scheduler.root = scratch.0.join("schedules");
        let owner = config.scheduler.owner_dir();
        let stranger = MasterKey::generate().unwrap();
        blocks(&config, &keys, "https://shop.example");
        let file = config.web.grants.join(ENTRY);
        let kept_before = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        restarted(&config);
        assert_eq!(look(&config, &stranger, "shop.example"), None, "{name}");
        // As a browser's proxy that runs has it.
        let proxy = of(&config);
        std::fs::write(&file, &kept_before).unwrap();
        if let Some(op) = first {
            let _ = as_owner(&config, &keys, op);
        } else {
            // There, and still not opened: no longer nothing.
            assert_eq!(look(&config, &stranger, "other.example"), Some(UNREADABLE));
            assert_eq!(last_read_in(&owner).unwrap(), LastRead::Damaged);
            assert_eq!(look(&config, &keys, "other.example"), None);
        }
        assert!(proxy.refuses("shop.example:443"), "{name}");
        assert_eq!(last_read_in(&owner).unwrap(), LastRead::Fine, "{name}");
        restarted(&config);
        let hosts: Vec<String> = listed(&config, &keys)
            .into_iter()
            .map(|(host, _)| host)
            .collect();
        let blocked: &[&str] = if name == "block" {
            &["news.example", "shop.example"]
        } else {
            &["shop.example"]
        };
        assert_eq!(hosts, blocked, "{name}");
    }
}

/// A write that failed leaves the list to be read again: what's kept is
/// what holds.
#[test]
fn after_a_write_that_failed_the_list_is_read_again() {
    let (config, _scratch, keys) = kept("write-fails");
    blocks(&config, &keys, "https://shop.example");
    let vault = SealedVault::open_in(&config.web.grants, &keys, Store::SITES).unwrap();
    let copy = of(&config);
    let too_long = Listed::from([("a".repeat(hatchling_vault::MAX_SECRET_BYTES), T)]);
    assert!(copy.replaced(&vault, too_long).is_err());
    assert!(copy.refuses("other.example:443"), "not read since");
    assert_eq!(look(&config, &keys, "other.example"), None);
    assert_eq!(look(&config, &keys, "shop.example"), Some(OWNER_BLOCKED));
}

/// A block that's in the list holds, though the last step of saving it
/// failed: the running sessions are told, and the grants under it go, as
/// with any other. The owner isn't told that it's done until a write of it
/// went well, a later one of the same block too.
#[test]
fn a_block_that_landed_though_its_write_failed_is_told_like_any_other() {
    use hatchling_vault::fault::{Step, fail_next};
    let (config, _scratch, keys) = kept("landed");
    let grants = SiteGrants::of(&config, &keys).unwrap();
    grants.allow("https://m.shop.example", T).unwrap();
    let session = crate::grant_reach::join(&config).unwrap();
    for (step, landed) in [
        (Step::TempWrite, false),
        (Step::Rename, false),
        (Step::DirSync, true),
        (Step::DirSync, true),
    ] {
        fail_next(step);
        let answer = blocks(&config, &keys, "https://shop.example");
        assert_eq!(answer, GrantResult::Failed, "{step:?}");
        let refused = look(&config, &keys, "shop.example");
        assert_eq!(refused, landed.then_some(OWNER_BLOCKED), "{step:?}");
        let told = session.take_blocked();
        assert_eq!(told.contains_key("shop.example"), landed, "{step:?}");
        let left = grants.list(T).unwrap();
        assert_eq!(left.is_empty(), landed, "the grants under it, {step:?}");
        assert_eq!(look(&config, &keys, "other.example"), None, "{step:?}");
    }
    let answer = blocks(&config, &keys, "https://shop.example");
    assert_eq!(answer, is_blocked("shop.example"));
}

/// The grants an older version kept are as they were, byte for byte, when a
/// block covers none of them.
#[test]
fn a_block_leaves_the_grants_it_doesnt_cover_as_they_were() {
    let (config, _scratch, keys) = kept("bytes");
    let grants = SiteGrants::of(&config, &keys).unwrap();
    grants.allow("https://notshop.example", T).unwrap();
    let file = config.web.grants.join("grants");
    let before = std::fs::read(&file).unwrap();
    blocks(&config, &keys, "https://shop.example");
    lifts(&config, &keys, "shop.example");
    blocks(&config, &keys, "https://shop.example");
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

/// A block and an always, in either order: blocked, and no grant kept, of
/// the site, a name under it or another port. Its neighbours keep theirs.
#[test]
fn a_block_wins_over_a_standing_yes_in_either_order() {
    let (config, _scratch, keys) = kept("both");
    let grants = SiteGrants::of(&config, &keys).unwrap();
    let under = [
        "https://shop.example",
        "https://m.shop.example",
        "https://shop.example:8443",
    ];
    for site in under {
        grants.allow(site, T).unwrap();
    }
    grants.allow("https://notshop.example", T).unwrap();
    blocks(&config, &keys, "https://shop.example");
    let neighbour = [(String::from("https://notshop.example"), T)];
    assert_eq!(grants.list(T).unwrap(), neighbour, "the yes first");
    for site in under {
        for decision in [Decision::ApproveDay, Decision::ApproveAlways] {
            let kept = crate::site_grants::keep_decision(&config, &keys, site, decision, T);
            assert!(kept.is_err(), "{site}: a yes was kept");
        }
    }
    assert_eq!(grants.list(T).unwrap(), neighbour, "the block first");
    restarted(&config);
    assert!(
        grants.allow("https://shop.example", T).is_err(),
        "started again"
    );
    lifts(&config, &keys, "shop.example");
    grants.allow("https://shop.example", T).unwrap();
}

/// A key that has `other` done on another thread as it first opens a store,
/// and gives it a second to get ahead.
#[derive(Debug)]
struct AsItOpens {
    key: Arc<MasterKey>,
    config: Config,
    other: fn(&Config, &MasterKey),
    begun: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl OpensStores for AsItOpens {
    fn key_for(
        &self,
        vault: &Vault,
        root: &Path,
        store: Store,
    ) -> Result<hatchling_vault::OpenedKey<'_>, hatchling_vault::Error> {
        let mut begun = self.begun.lock().unwrap();
        if begun.is_none() {
            let (config, key) = (self.config.clone(), Arc::clone(&self.key));
            let other = self.other;
            let other = std::thread::spawn(move || other(&config, &key));
            for _ in 0..100 {
                if other.is_finished() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!other.is_finished(), "done between the first one's steps");
            *begun = Some(other);
        }
        drop(begun);
        self.key.key_for(vault, root, store)
    }

    fn keys_of(
        &self,
        stores: &[(Store, &Path)],
    ) -> Result<hatchling_vault::StoreKeys, hatchling_vault::Error> {
        self.key.keys_of(stores)
    }
}

/// A block and an always at the same moment take turns: whichever is begun
/// first, the other waits until it's done, and the site ends up blocked, with
/// no grant kept.
#[test]
fn a_block_and_a_yes_at_the_same_moment_take_turns() {
    let site = "https://shop.example";
    for block_first in [false, true] {
        let (config, _scratch, key) = kept(&format!("at-once-{block_first}"));
        let key = Arc::new(key);
        let as_it_opens = AsItOpens {
            key: Arc::clone(&key),
            config: config.clone(),
            other: if block_first {
                |config, key| {
                    let grants = SiteGrants::of(config, key).unwrap();
                    assert!(grants.allow("https://shop.example", T).is_err());
                }
            } else {
                |config, key| {
                    let answer = blocks(config, key, "https://shop.example");
                    assert_eq!(answer, is_blocked("shop.example"));
                }
            },
            begun: Mutex::new(None),
        };
        if block_first {
            let answer = blocks(&config, &as_it_opens, site);
            assert_eq!(answer, is_blocked("shop.example"));
        } else {
            let grants = SiteGrants::of(&config, &as_it_opens).unwrap();
            grants.allow(site, T).unwrap();
        }
        let other = as_it_opens.begun.lock().unwrap().take().unwrap();
        other.join().unwrap();
        restarted(&config);
        let refused = look(&config, key.as_ref(), "shop.example");
        assert_eq!(refused, Some(OWNER_BLOCKED), "{block_first}");
        let grants = SiteGrants::of(&config, key.as_ref()).unwrap();
        assert_eq!(grants.list(T).unwrap(), [], "{block_first}");
    }
}

/// The grants as version 0.13 wrote them, from before there were blocks: a
/// block, a lift and a restart leave every byte, and they cover what they
/// did.
#[test]
fn the_grants_an_older_version_wrote_are_read_and_left_as_they_are() {
    let (config, _scratch, keys) = kept("older");
    let vault = SealedVault::open_in(&config.web.grants, &keys, Store::SITES).unwrap();
    let written = concat!(
        r#"{"g":[{"k":"web.visit","t":"https://notshop.example","s":"always","m":1789000000},"#,
        r#"{"k":"web.visit","t":"https://news.example:8443","s":"day","m":1790000000}],"#,
        r#""h":1790000000}"#,
    );
    let entry = "grants".parse().unwrap();
    let written = Secret::new(written.as_bytes().to_vec()).unwrap();
    vault.store(&entry, &written).unwrap();
    let file = config.web.grants.join("grants");
    let before = std::fs::read(&file).unwrap();
    blocks(&config, &keys, "https://shop.example");
    restarted(&config);
    lifts(&config, &keys, "shop.example");
    blocks(&config, &keys, "https://shop.example");
    let covered = [
        (String::from("https://notshop.example"), 1_789_000_000),
        (String::from("https://news.example:8443"), T),
    ];
    let grants = SiteGrants::of(&config, &keys).unwrap();
    assert_eq!(grants.list(T).unwrap(), covered);
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

/// Stopped between writing the block and removing the grants: refused all
/// the same, and lifting gives nothing back.
#[test]
fn a_block_stopped_halfway_holds_and_lifting_it_gives_nothing_back() {
    let (config, _scratch, keys) = kept("halfway");
    let grants = SiteGrants::of(&config, &keys).unwrap();
    grants.allow("https://m.shop.example", T).unwrap();
    let vault = grants.vault().unwrap();
    write(&vault, &Listed::from([(String::from("shop.example"), T)])).unwrap();
    restarted(&config);
    assert_eq!(look(&config, &keys, "m.shop.example"), Some(OWNER_BLOCKED));
    assert_eq!(grants.list(T).unwrap().len(), 1, "what the stop left");
    assert_eq!(
        lifts(&config, &keys, "shop.example"),
        GrantResult::Unblocked
    );
    assert_eq!(look(&config, &keys, "m.shop.example"), None);
    assert_eq!(grants.list(T).unwrap(), []);
}

/// Grants that can't be removed keep a block from being lifted, not from
/// being made.
#[test]
fn a_block_isnt_lifted_while_the_grants_cant_be_read() {
    let (config, _scratch, keys) = kept("grants-damaged");
    blocks(&config, &keys, "https://news.example");
    std::fs::write(config.web.grants.join("grants"), b"nothing sealed").unwrap();
    assert_eq!(
        blocks(&config, &keys, "https://shop.example"),
        is_blocked("shop.example")
    );
    assert_eq!(lifts(&config, &keys, "shop.example"), GrantResult::Failed);
    restarted(&config);
    assert_eq!(look(&config, &keys, "shop.example"), Some(OWNER_BLOCKED));
}

/// Nothing is asked for a blocked site, and anything else is.
#[test]
fn nothing_is_asked_of_a_blocked_site() {
    let (config, _scratch, keys) = kept("asking");
    blocks(&config, &keys, "https://shop.example");
    let mut asked = 0;
    let answer = asking(&config, "m.shop.example", || asked += 1);
    assert_eq!(answer, Err(OWNER_BLOCKED));
    assert_eq!(asking(&config, "other.example", || asked += 10), Ok(()));
    assert_eq!(asked, 10);
}

/// What the agent is told gives it nothing to go on: no date, no address,
/// no way to lift it, nobody to ask.
#[test]
fn the_agents_words_hold_no_way_round() {
    for words in [OWNER_BLOCKED, UNREADABLE] {
        assert!(words.contains("Don't try it again"), "{words}");
        for clue in ["https://", "Settings", "unblock", "lift", "ask the owner"] {
            assert!(!words.contains(clue), "{clue}: {words}");
        }
        assert!(!words.bytes().any(|byte| byte.is_ascii_digit()), "{words}");
    }
}
