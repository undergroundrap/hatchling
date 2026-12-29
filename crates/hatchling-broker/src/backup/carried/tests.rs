use std::collections::BTreeMap;

use hatchling_core::ui::{GrantOp, GrantResult, PausedBy};

use super::super::tests::reset_agent;
use super::super::{
    ArchiveReader, Level, Part, archive_keyring, clear_for, make_backup, places as places_of,
    put_back, restored_words,
};
use super::*;
use crate::config::OtherModel;
use crate::pause_ops::pause_here;
use crate::site_blocks::MAX_BLOCKED;
use crate::site_grants::{GrantKey, Scope, handle_grant_op};
use crate::usage::{Unreadable, set_limits};

/// An install whose backup is made, and whose owner goes on.
struct World {
    config: Config,
    dir: crate::api_auth::tests::Scratch,
    /// Its key, and its keyring's bytes.
    keys: (MasterKey, Vec<u8>),
}

impl World {
    fn new(name: &str) -> Self {
        let dir = crate::api_auth::tests::scratch(&format!("carried-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = dir.0.join("vault");
        config.web.grants = dir.0.join("sites");
        config.scheduler.root = dir.0.join("schedules");
        config.scheduler.usage = dir.0.join("schedules.usage");
        fs::create_dir_all(&config.vault.root).unwrap();
        let keys = (MasterKey::generate().unwrap(), b"ring".to_vec());
        Self { config, dir, keys }
    }

    fn file(&self) -> std::path::PathBuf {
        self.dir.0.join("made.backup")
    }

    fn backs_up(&self) {
        make_backup(&self.config, &self.keys, Some(&self.file())).unwrap();
    }

    /// Brings the backup back, closing the room disk with `close`, and what
    /// the owner is told.
    fn restores_with(
        &self,
        close: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Vec<String>, Error> {
        let mut opened = fs::File::open(self.file()).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, &self.keys.0, b"ring").unwrap();
        let places = places_of(&self.config).unwrap();
        let staging = self.dir.0.join("vault.restoring");
        let put = put_back(
            &self.config,
            &places,
            &staging,
            (&mut reader, &self.keys.0),
            close,
        );
        put.map(|(_, said)| said)
    }

    fn restores(&self) -> Vec<String> {
        self.restores_with(|| Ok(())).unwrap()
    }

    fn owner(&self, op: &GrantOp) {
        let now = Timestamp::now().as_second();
        let done = handle_grant_op(&self.config, &self.keys.0, op, now);
        assert!(
            matches!(
                done,
                GrantResult::Blocked { .. } | GrantResult::Unblocked | GrantResult::Revoked
            ),
            "{done:?}"
        );
    }

    fn blocks(&self, site: &str) {
        self.owner(&GrantOp::Block {
            site: site.to_owned(),
        });
    }

    fn grants(&self) -> SiteGrants<'_> {
        SiteGrants::of(&self.config, &self.keys.0).unwrap()
    }

    fn allows(&self, site: &str, scope: Scope) {
        let now = Timestamp::now().as_second();
        let key = GrantKey::site(site).unwrap();
        self.grants().grant(&key, scope, now).unwrap();
    }

    /// The store of sites, opened.
    fn sites(&self) -> SealedVault<'_> {
        open(&self.config.web.grants, &self.keys.0, Store::SITES).unwrap()
    }

    /// Allows `site` as it was kept before WO-036.
    fn allowed_before(&self, site: &str) {
        let kept = serde_json::json!([{"site": site, "allowed_at": 1}]);
        let kept = hatchling_vault::Secret::new(kept.to_string().into_bytes()).unwrap();
        let name = "allowed-sites".parse().unwrap();
        self.sites().store(&name, &kept).unwrap();
    }

    fn resumes(&self) {
        let now = Timestamp::now();
        pause_ops::resume(&self.config.scheduler, &self.keys.0, now).unwrap();
    }

    /// Goes to the paid server set up beside the one on this machine, or
    /// back. Either way there's no limit on spending after.
    fn goes_paid(&self, is_paid: bool) {
        crate::model_choice::switch(&self.config.scheduler, is_paid, &|_: &str| true).unwrap();
        self.limits_are(&UsageLimits::default());
    }

    fn is_paid(&self) -> bool {
        charges(&self.config.scheduler, &self.config.scheduler.owner_dir())
    }

    fn limits_are(&self, limits: &UsageLimits) {
        set_limits(&self.config.scheduler.usage, limits).unwrap();
    }

    fn revokes(&self, site: &str) {
        self.owner(&GrantOp::Revoke {
            key: GrantKey::site(site).unwrap().to_string(),
        });
    }

    /// The hosts blocked, as the store in place has them, or `None` when
    /// they can't be read.
    fn blocked(&self) -> Option<Vec<String>> {
        let vault = open(&self.config.web.grants, &self.keys.0, Store::SITES).ok()?;
        let listed = site_blocks::read(&vault).ok()?;
        Some(listed.into_keys().collect())
    }

    /// The sites allowed now, each with whether it's for good.
    fn allowed(&self) -> Vec<(String, bool)> {
        let now = Timestamp::now().as_second();
        let standing = self.grants().standing(now).unwrap();
        standing
            .into_iter()
            .map(|one| (one.key.target().to_owned(), one.scope == Scope::Always))
            .collect()
    }

    fn limits_to(&self, dollars: u64) {
        let limits = UsageLimits {
            monthly_spend_micro_usd: Some(dollars),
            ..UsageLimits::default()
        };
        self.limits_are(&limits);
    }

    /// The month's spend limit.
    fn limit(&self) -> Result<Option<u64>, Unreadable> {
        let limits = read_limits(&self.config.scheduler.usage)?;
        Ok(limits.monthly_spend_micro_usd)
    }

    fn counts(&self, day: &str, lines: &str) {
        fs::create_dir_all(&self.config.scheduler.usage).unwrap();
        fs::write(self.day(day), lines).unwrap();
    }

    fn day(&self, day: &str) -> std::path::PathBuf {
        self.config.scheduler.usage.join(format!("{day}.jsonl"))
    }

    fn pauses(&self, by: PausedBy) {
        let now = Timestamp::now();
        pause_ops::pause(&self.config.scheduler, &self.keys.0, now, by).unwrap();
    }

    fn paused(&self) -> Option<PausedBy> {
        pause_here(&self.config.scheduler, &self.keys.0).map(|pause| pause.by)
    }

    /// Every file there is but what's staged, with what's in it.
    fn all(&self) -> BTreeMap<String, Vec<u8>> {
        let mut found = Vec::new();
        super::super::files_in(&self.dir.0, "", &mut found).unwrap();
        found
            .into_iter()
            .filter(|(name, _)| !name.starts_with("/vault.restoring"))
            .map(|(name, path)| (name, fs::read(path).unwrap()))
            .collect()
    }
}

fn is_told(said: &[String], words: &str) -> bool {
    said.iter().any(|said| said.contains(words))
}

fn with_all(world: &World) {
    world.limits_to(10);
    world.counts("2026-12-01", "then\n");
    world.allows("https://kept.example", Scope::Always);
    world.allows("https://gone.example", Scope::Always);
    world.blocks("https://then.example");
}

/// `reset agent` leaves the owner's limits and what's counted toward them, as
/// it leaves the paid model and its key, and says so. Only `reset
/// everything` clears them, and it says that too.
#[test]
fn a_reset_of_the_agent_keeps_the_usage_limits_and_what_is_counted() {
    let world = World::new("reset");
    world.limits_to(10);
    world.counts("2026-12-01", "a call\n");
    clear_for(&world.config, Level::Conversation).unwrap();
    reset_agent(&world.config);
    assert_eq!(world.limit(), Ok(Some(10)));
    assert_eq!(fs::read(world.day("2026-12-01")).unwrap(), b"a call\n");
    assert!(
        Level::Agent
            .takes()
            .ends_with("stay, and so do your usage limits and what's been counted toward them.")
    );
    let places = places_of(&world.config).unwrap();
    let cleared: Vec<&str> = places
        .iter()
        .filter(|place| place.part == Part::Keys)
        .map(|place| place.name.as_str())
        .collect();
    assert!(cleared.contains(&"schedules.usage"), "{cleared:?}");
    assert!(!cleared.contains(&"schedules.owner"), "{cleared:?}");

    clear_for(&world.config, Level::Everything).unwrap();
    assert_eq!(world.limit(), Ok(None));
    assert!(!world.day("2026-12-01").exists());
    assert!(
        Level::Everything
            .takes()
            .contains("your usage limits with what's been counted toward them")
    );
}

/// Today's limits and counted days stay, though the backup has others; a
/// day only the backup has comes back.
#[test]
fn a_restore_keeps_todays_usage_limits_and_counts() {
    let world = World::new("usage");
    world.limits_to(100);
    world.counts("2026-12-01", "one call\n");
    world.counts("2026-11-30", "a day before\n");
    world.backs_up();
    world.limits_to(10);
    world.counts("2026-12-01", "one call\nand another\n");
    world.counts("2026-12-02", "since\n");
    fs::remove_file(world.day("2026-11-30")).unwrap();
    let said = world.restores();
    assert_eq!(world.limit(), Ok(Some(10)));
    let read = |day| fs::read(world.day(day)).unwrap();
    assert_eq!(read("2026-12-01"), b"one call\nand another\n");
    assert_eq!(read("2026-12-02"), b"since\n");
    assert_eq!(read("2026-11-30"), b"a day before\n");
    assert!(is_told(&said, "are today's, not the backup's"), "{said:?}");
}

/// Today's limits that can't be read give way to the backup's, and it's
/// said. With none set there they stay as they are: the calls they govern
/// are held back, and never let go as though there were no limit.
#[test]
fn limits_that_cant_be_read_are_the_backups_or_hold_everything_back() {
    let world = World::new("limits-unread");
    let limits = world.config.scheduler.usage.join(LIMITS_FILE);
    world.counts("2026-12-01", "then\n");
    world.backs_up();
    fs::write(&limits, b"").unwrap();
    world.counts("2026-12-01", "then\nsince\n");
    let said = world.restores();
    assert_eq!(world.limit(), Err(Unreadable), "they're taken as none");
    assert!(is_told(&said, "until you set them again"), "{said:?}");

    world.limits_to(100);
    world.backs_up();
    fs::write(&limits, b"").unwrap();
    let said = world.restores();
    assert_eq!(world.limit(), Ok(Some(100)));
    let day = fs::read(world.day("2026-12-01")).unwrap();
    assert_eq!(day, b"then\nsince\n");
    assert!(is_told(&said, "so the backup's hold"), "{said:?}");

    // Calls counted since, and no limit ever set: the backup's comes back.
    fs::remove_file(&limits).unwrap();
    let said = world.restores();
    assert_eq!(world.limit(), Ok(Some(100)));
    assert!(is_told(&said, "as none were set today"), "{said:?}");
}

/// With nothing of today's, as after `reset everything` or on a new machine,
/// all of it comes back as the backup has it, and nothing is said to have
/// been carried over.
#[test]
fn with_nothing_of_todays_the_backups_comes_back_as_it_is() {
    let world = World::new("anew");
    with_all(&world);
    world.pauses(PausedBy::Away);
    world.backs_up();
    let is_back = |said: Vec<String>| {
        let again = "Hatchling was paused when the backup was made, so it's paused again: resume it when you're ready.";
        assert_eq!(said, [SCHEDULES, again]);
        assert_eq!(world.limit(), Ok(Some(10)));
        assert_eq!(fs::read(world.day("2026-12-01")).unwrap(), b"then\n");
        assert_eq!(world.blocked().unwrap(), ["then.example"]);
        let both = ["https://kept.example", "https://gone.example"];
        assert_eq!(world.allowed(), both.map(|site| (site.to_owned(), true)));
        assert_eq!(world.paused(), Some(PausedBy::Away));
    };
    clear_for(&world.config, Level::Everything).unwrap();
    is_back(world.restores());
    for store in [
        &world.config.web.grants,
        &world.config.scheduler.root,
        &world.config.scheduler.usage,
    ] {
        fs::remove_dir_all(store).unwrap();
    }
    is_back(world.restores());
}

/// A site blocked since stays blocked beside the backup's, and only a grant
/// that's in force today comes back, for no longer than it is today.
#[test]
fn a_restore_keeps_todays_blocks_and_no_grant_taken_back_since() {
    let world = World::new("sites");
    with_all(&world);
    world.allows("https://day.example", Scope::Always);
    world.allows("https://now-blocked.example", Scope::Always);
    world.backs_up();
    world.blocks("https://since.example");
    world.blocks("https://now-blocked.example");
    world.revokes("https://gone.example");
    world.revokes("https://day.example");
    world.allows("https://day.example", Scope::Day);
    world.allows("https://new.example", Scope::Always);
    let said = world.restores();
    assert_eq!(
        world.blocked().unwrap(),
        ["now-blocked.example", "since.example", "then.example"]
    );
    assert_eq!(
        world.allowed(),
        [
            (String::from("https://kept.example"), true),
            (String::from("https://day.example"), false)
        ]
    );
    assert!(is_told(&said, "blocked since the backup is still blocked"));
    assert!(is_told(&said, "isn't allowed again"), "{said:?}");

    // Nothing decided since: nothing is said of the sites.
    world.backs_up();
    let said = world.restores();
    assert!(!is_told(&said, "blocked") && !is_told(&said, "allow"));
}

/// A site the backup blocks and today allows is blocked, and has no grant
/// that would come back with its lifting.
#[test]
fn a_grant_of_today_never_stands_under_a_block_of_the_backups() {
    let world = World::new("under");
    world.allows("https://m.shop.example", Scope::Always);
    world.backs_up();
    let vault = open(&world.config.web.grants, &world.keys.0, Store::SITES).unwrap();
    let kept = SiteGrants::moved_in(&vault).unwrap();
    world.blocks("https://shop.example");
    // As a block that stopped before it took the grants under it.
    SiteGrants::write(&vault, &kept).unwrap();
    world.restores();
    assert_eq!(world.blocked().unwrap(), ["shop.example"]);
    assert_eq!(world.allowed(), []);
}

/// Today's sites that can't be read never stop a restore. The blocks are then
/// the backup's, none of its grants comes back, and it's said.
#[test]
fn sites_that_cant_be_read_today_bring_no_grant_back() {
    let world = World::new("sites-unread");
    with_all(&world);
    world.backs_up();
    let entry = |name: &str| world.config.web.grants.join(name);
    for (spoiled, told) in [
        (site_blocks::ENTRY, "Today's list of blocked sites"),
        (".store-key", "Today's list of blocked sites"),
        ("grants", "No site is allowed any more"),
    ] {
        world.blocks("https://since.example");
        fs::write(entry(spoiled), b"damaged").unwrap();
        let said = world.restores();
        let mut blocks = vec!["then.example"];
        if spoiled == "grants" {
            blocks.insert(0, "since.example");
        }
        assert_eq!(world.blocked().unwrap(), blocks, "{spoiled}");
        assert_eq!(world.allowed(), [], "{spoiled}");
        assert!(is_told(&said, told), "{spoiled}: {said:?}");
        let none = "No site is allowed any more";
        assert!(is_told(&said, none), "{spoiled}: {said:?}");
    }
    // With no list of blocks there, a store that can't be opened has none to lose.
    fs::remove_file(entry(site_blocks::ENTRY)).unwrap();
    fs::write(entry(".store-key"), b"damaged").unwrap();
    let said = world.restores();
    assert!(!is_told(&said, "Today's list"), "{said:?}");
    assert_eq!(world.allowed(), []);
}

/// A backup whose own list of sites is damaged gives way to today's blocks;
/// with neither readable, its stays, and refuses every site as it did. Its
/// grants don't: none is in force once the owner has mended the list, as
/// `doctor` says to, by deleting it.
#[test]
fn a_backups_sites_that_cant_be_read_give_way_to_todays_blocks() {
    let world = World::new("then-unread");
    with_all(&world);
    let blocked = world.config.web.grants.join(site_blocks::ENTRY);
    let whole = fs::read(&blocked).unwrap();
    fs::write(&blocked, b"damaged").unwrap();
    world.backs_up();
    fs::write(&blocked, &whole).unwrap();
    let said = world.restores();
    assert_eq!(world.blocked().unwrap(), ["then.example"]);
    assert!(is_told(&said, "The backup's list of blocked sites"));

    // Its store's own key damaged, nothing can be written beside the rest.
    let store_key = world.config.web.grants.join(".store-key");
    let whole = fs::read(&store_key).unwrap();
    fs::write(&store_key, b"damaged").unwrap();
    world.backs_up();
    fs::write(&store_key, whole).unwrap();
    let said = world.restores();
    assert_eq!(world.blocked().unwrap(), ["then.example"]);
    assert!(is_told(&said, "The backup's list of blocked sites"));

    world.allows("https://gone.example", Scope::Always);
    world.allowed_before("https://before.example");
    fs::write(&blocked, b"damaged").unwrap();
    world.backs_up();
    fs::write(&blocked, b"damaged too").unwrap();
    let said = world.restores();
    assert_eq!(fs::read(&blocked).unwrap(), b"damaged");
    assert!(is_told(&said, "Neither today's"), "{said:?}");
    assert!(is_told(&said, "No site is allowed any more"), "{said:?}");
    fs::remove_file(&blocked).unwrap();
    assert_eq!(world.allowed(), []);
}

/// A backup whose grants can't be read brings none back, nor any site it had
/// allowed in the list from before, which would be in force once it was moved
/// in.
#[test]
fn a_backups_grants_that_cant_be_read_bring_back_no_older_ones() {
    let world = World::new("then-grants-unread");
    with_all(&world);
    world.allowed_before("https://before.example");
    let grants = world.config.web.grants.join("grants");
    let whole = fs::read(&grants).unwrap();
    fs::write(&grants, b"damaged").unwrap();
    world.backs_up();
    fs::write(&grants, whole).unwrap();
    fs::remove_file(world.config.web.grants.join("allowed-sites")).unwrap();
    let said = world.restores();
    assert_eq!(world.allowed(), []);
    assert_eq!(world.blocked().unwrap(), ["then.example"]);
    assert!(is_told(&said, "No site is allowed any more"), "{said:?}");
}

/// The two lists make one a broker reads: past its most, today's stay, and
/// how many of the backup's didn't fit is said, but for one that a block of
/// today's covers.
#[test]
fn a_full_list_of_blocks_keeps_todays_first() {
    let world = World::new("full");
    world.blocks("https://then-1.example");
    world.blocks("https://then-2.example");
    world.blocks("https://m.z1.example");
    world.backs_up();
    let vault = open(&world.config.web.grants, &world.keys.0, Store::SITES).unwrap();
    let today: Listed = (1..=MAX_BLOCKED)
        .map(|n| (format!("z{n}.example"), 1))
        .collect();
    site_blocks::write(&vault, &today).unwrap();
    let said = world.restores();
    let blocked = world.blocked().unwrap();
    assert_eq!(blocked.len(), MAX_BLOCKED);
    assert!(today.keys().all(|host| blocked.contains(host)));
    assert!(is_told(&said, "so 2 of the backup's"), "{said:?}");
    assert!(!is_told(&said, "is blocked again"), "{said:?}");
}

/// A pause that's on stays on, also when it can't be read; one lifted since
/// is as the backup has it.
#[test]
fn a_restore_never_lifts_a_pause() {
    let world = World::new("pause");
    let root = &world.config.scheduler.root;
    world.backs_up();
    world.pauses(PausedBy::Away);
    let said = world.restores();
    assert_eq!(world.paused(), Some(PausedBy::Away));
    assert!(is_told(&said, "it still is"), "{said:?}");

    fs::write(root.join(pause_ops::PAUSE), b"damaged").unwrap();
    let said = world.restores();
    assert_eq!(world.paused(), Some(PausedBy::Owner));
    assert!(is_told(&said, "couldn't be read, so it's paused"));

    // The owner's own, in the backup, isn't made an away one.
    world.backs_up();
    world.resumes();
    world.pauses(PausedBy::Away);
    world.restores();
    assert_eq!(world.paused(), Some(PausedBy::Owner));

    // Ended since, it's on again, and the owner hears that.
    world.resumes();
    let said = world.restores();
    assert_eq!(world.paused(), Some(PausedBy::Owner));
    assert!(is_told(&said, "so it's paused again"), "{said:?}");
    let pause = root.join(pause_ops::PAUSE);
    fs::write(&pause, b"damaged").unwrap();
    world.backs_up();
    world.resumes();
    let said = world.restores();
    assert_eq!(world.paused(), Some(PausedBy::Unreadable));
    assert!(is_told(&said, "was made couldn't be read"), "{said:?}");

    world.resumes();
    world.backs_up();
    let said = world.restores();
    assert_eq!(world.paused(), None);
    assert!(!is_told(&said, "paused"), "{said:?}");
}

/// The owner hears that schedules and hooks are the backup's when it has
/// them, and where to look; an install without them hears nothing.
#[test]
fn the_owner_is_told_whose_the_schedules_are() {
    let world = World::new("told");
    world.backs_up();
    assert_eq!(world.restores(), <[&str; 0]>::default());
    world.pauses(PausedBy::Owner);
    world.backs_up();
    let said = world.restores();
    assert_eq!(said.first().map(String::as_str), Some(SCHEDULES));
}

/// Stopped between the staging and the swap, a restore has changed nothing,
/// and the next one finds today's as it was.
#[test]
fn a_restore_stopped_before_the_swap_changes_nothing() {
    let world = World::new("stopped");
    with_all(&world);
    world.pauses(PausedBy::Owner);
    world.backs_up();
    world.limits_to(5);
    world.blocks("https://since.example");
    world.revokes("https://gone.example");
    let before = world.all();
    let stopped = world.restores_with(|| {
        assert!(world.all() == before, "something in place has changed");
        Err(super::super::ring::stopped())
    });
    assert!(stopped.is_err());
    assert!(world.all() == before, "something in place has changed");
    world.restores();
    assert_eq!(world.limit(), Ok(Some(5)));
    assert_eq!(world.blocked().unwrap(), ["since.example", "then.example"]);
    assert_eq!(world.allowed().len(), 1);
}

/// Stopped in the middle of the swap, a restore has left the sites as today's
/// or as carried over, and never with nothing blocked.
#[test]
fn a_swap_cut_short_leaves_the_sites_blocked() {
    let world = World::new("cut-short");
    with_all(&world);
    world.backs_up();
    world.blocks("https://since.example");
    world.revokes("https://gone.example");
    // More of a tree in the store than a clear takes whole, so it stops there.
    // How much is cleared before it goes by the directory's own order: by the
    // names on some disks, so there are a dozen, and by age on others, newest
    // first, so the blocks are written after it.
    for name in 0..12 {
        let top = world.config.web.grants.join(format!("top-{name}"));
        let deep = (0..=hatchling_sys::MAX_DEPTH + 1).fold(top.clone(), |path, _| path.join("d"));
        fs::create_dir_all(deep).unwrap();
        world.blocks(&format!("https://more-{name}.example"));
        let why = world.restores_with(|| Ok(())).unwrap_err().to_string();
        assert!(why.contains(&format!("top-{name} wasn't removed")), "{why}");
        let blocked = world.blocked().unwrap();
        for site in ["since.example", "then.example"] {
            assert!(blocked.iter().any(|host| host == site), "{name}: {site}");
        }
        assert_eq!(world.allowed().len(), 1, "{name}");
        fs::remove_dir_all(top).unwrap();
    }
}

/// The backup's choice of a paid model never comes back to run without a
/// limit on spending because today's, for a free one, set none: the backup's
/// is added, or the default one, as when the owner switches to such a model.
#[test]
fn a_paid_model_of_the_backups_comes_back_with_a_limit_on_spending() {
    let mut world = World::new("paid");
    world.config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
    world.config.scheduler.other_models = vec![OtherModel {
        label: String::from("other"),
        endpoint: String::from("https://openrouter.ai/api/v1"),
        name: String::from("openai/gpt-6.2-sol"),
        reasoning: hatchling_core::ModelReasoning::ProviderDefault,
        api: hatchling_core::ModelApi::ChatCompletions,
        context_window: None,
    }];
    let tokens = UsageLimits {
        daily_tokens: Some(5),
        ..UsageLimits::default()
    };
    let limits = || read_limits(&world.config.scheduler.usage).unwrap();
    world.goes_paid(true);
    world.limits_to(100);
    world.backs_up();
    world.goes_paid(false);
    world.limits_are(&tokens);
    let said = world.restores();
    let of_both = UsageLimits {
        monthly_spend_micro_usd: Some(100),
        ..tokens
    };
    assert_eq!((world.is_paid(), limits()), (true, of_both));
    assert!(is_told(&said, "so the backup's is added"), "{said:?}");
    // One that today sets, a day's too, is the owner's.
    let own = UsageLimits {
        daily_spend_micro_usd: Some(7),
        ..tokens
    };
    world.limits_are(&own);
    let said = world.restores();
    assert_eq!(limits(), own);
    assert!(!is_told(&said, "spending"), "{said:?}");

    // The backup has none either, as 0.13.0 let it be.
    let default = UsageLimits {
        monthly_spend_micro_usd: Some(DEFAULT_SPEND_MICRO_USD),
        ..UsageLimits::default()
    };
    let told = "one of $100.00 a month is";
    world.goes_paid(true);
    world.backs_up();
    world.goes_paid(false);
    assert!(is_told(&world.restores(), told));
    assert_eq!((world.is_paid(), limits()), (true, default));
    // Paid today with none, the owner has it so.
    world.limits_are(&tokens);
    assert!(!is_told(&world.restores(), "spending"));
    assert_eq!(limits(), tokens);
    clear_for(&world.config, Level::Everything).unwrap();
    assert!(is_told(&world.restores(), told));
    assert_eq!((world.is_paid(), limits()), (true, default));

    // Cut short once the choice is in place, the limit is there.
    world.goes_paid(false);
    let top = world.config.scheduler.owner_dir().join("top");
    let deep = (0..=hatchling_sys::MAX_DEPTH + 1).fold(top, |path, _| path.join("d"));
    fs::create_dir_all(deep).unwrap();
    assert!(world.restores_with(|| Ok(())).is_err());
    assert_eq!((world.is_paid(), limits()), (true, default));
}

/// Limits of the backup's that can't be read take no place of today's. Where
/// today has none they hold everything back, and the owner hears that.
#[test]
fn a_backups_limits_that_cant_be_read_are_said() {
    let world = World::new("then-limits");
    let limits = world.config.scheduler.usage.join(LIMITS_FILE);
    world.counts("2026-12-01", "then\n");
    fs::write(&limits, b"").unwrap();
    world.backs_up();
    world.limits_to(10);
    let said = world.restores();
    assert_eq!(world.limit(), Ok(Some(10)));
    assert!(!is_told(&said, "can't be read"), "{said:?}");
    fs::remove_file(&limits).unwrap();
    for _ in ["counted since", "a new machine"] {
        let said = world.restores();
        assert_eq!(world.limit(), Err(Unreadable));
        let told = "The backup's usage limits can't be read, so Hatchling won't call a model";
        assert!(is_told(&said, told), "{said:?}");
        clear_for(&world.config, Level::Everything).unwrap();
    }
}

/// What's in a store isn't read through a link, nor waited for, by root: it
/// can't be read, and a restore goes on.
#[test]
fn a_link_or_a_pipe_in_todays_stores_is_never_read() {
    let world = World::new("planted");
    with_all(&world);
    world.pauses(PausedBy::Away);
    world.backs_up();
    let limits = world.config.scheduler.usage.join(LIMITS_FILE);
    let aside = world.dir.0.join("aside");
    let pipe = |at: &Path| {
        let mode = rustix::fs::Mode::from_raw_mode(0o600);
        let kind = rustix::fs::FileType::Fifo;
        rustix::fs::mknodat(rustix::fs::CWD, at, kind, mode, 0).unwrap();
    };
    fs::rename(&limits, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, &limits).unwrap();
    assert_eq!(world.limit(), Err(Unreadable));
    assert!(is_told(&world.restores(), "until you set them again"));
    assert!(fs::symlink_metadata(&limits).unwrap().is_symlink());
    fs::remove_file(&limits).unwrap();
    pipe(&limits);
    let blocked = world.config.web.grants.join(site_blocks::ENTRY);
    fs::remove_file(&blocked).unwrap();
    pipe(&blocked);
    let said = world.restores();
    assert!(is_told(&said, "until you set them again"), "{said:?}");
    assert!(is_told(&said, "Today's list of blocked sites"));
    assert_eq!(world.blocked().unwrap(), ["then.example"]);
    assert_eq!(world.allowed(), []);
}

/// Today's list can't be read and the backup, as one of 0.13.0, has none: no
/// site is blocked, and the owner hears it in so many words.
#[test]
fn a_backup_without_blocks_is_said_to_have_none() {
    let world = World::new("no-blocks");
    world.allows("https://kept.example", Scope::Always);
    world.backs_up();
    world.blocks("https://since.example");
    fs::write(world.config.web.grants.join(site_blocks::ENTRY), b"damaged").unwrap();
    let said = world.restores();
    assert_eq!(world.blocked().unwrap(), <[&str; 0]>::default());
    assert_eq!(world.allowed(), []);
    assert!(is_told(
        &said,
        "and the backup has none, so no site is blocked"
    ));
}

/// Today's stores under a key the backup's doesn't open can't be read: the
/// strict side holds, and the restore goes on.
#[test]
fn todays_stores_under_another_key_are_ones_that_cant_be_read() {
    let mut world = World::new("another-key");
    with_all(&world);
    world.pauses(PausedBy::Away);
    world.backs_up();
    fs::remove_dir_all(&world.config.web.grants).unwrap();
    fs::remove_dir_all(&world.config.scheduler.root).unwrap();
    let then = std::mem::replace(&mut world.keys.0, MasterKey::generate().unwrap());
    let since = Listed::from([(String::from("since.example"), 1)]);
    site_blocks::write(&world.sites(), &since).unwrap();
    world.pauses(PausedBy::Away);
    world.limits_to(5);
    world.keys.0 = then;
    let said = world.restores();
    assert_eq!(world.blocked().unwrap(), ["then.example"]);
    assert_eq!(world.allowed(), []);
    assert_eq!(world.paused(), Some(PausedBy::Owner));
    assert_eq!(world.limit(), Ok(Some(5)));
    assert!(is_told(&said, "block again any site"), "{said:?}");
    assert!(is_told(&said, "couldn't be read, so it's paused"));
}

/// A backup without the stores of sites and schedules lifts nothing.
#[test]
fn a_backup_without_the_stores_lifts_no_block_and_no_pause() {
    let world = World::new("no-stores");
    world.backs_up();
    world.blocks("https://since.example");
    world.allows("https://new.example", Scope::Always);
    world.pauses(PausedBy::Owner);
    let said = world.restores();
    assert_eq!(world.blocked().unwrap(), ["since.example"]);
    assert_eq!(world.allowed(), []);
    assert_eq!(world.paused(), Some(PausedBy::Owner));
    assert!(!is_told(&said, SCHEDULES), "{said:?}");
}

/// A day's grant that the clock, gone back, holds back today doesn't come
/// back from a backup made before it did.
#[test]
fn a_clock_gone_back_brings_no_days_grant_back() {
    let world = World::new("clock");
    world.allows("https://day.example", Scope::Day);
    world.backs_up();
    let kept = SiteGrants::moved_in(&world.sites()).unwrap();
    let mut later = serde_json::to_value(kept).unwrap();
    let seen = Timestamp::now().as_second() + 1_000;
    let entries = later.as_object_mut().unwrap();
    entries.insert(String::from("h"), seen.into());
    let later: Kept = serde_json::from_value(later).unwrap();
    SiteGrants::write(&world.sites(), &later).unwrap();
    let said = world.restores();
    assert_eq!(world.allowed(), []);
    assert!(is_told(&said, "isn't allowed again"), "{said:?}");
}

/// Sites kept as they were before WO-036 count as grants, today's and the
/// backup's.
#[test]
fn sites_allowed_before_grants_count_on_either_side() {
    let world = World::new("before");
    let kept = "https://kept.example";
    world.allowed_before(kept);
    world.backs_up();
    fs::remove_dir_all(&world.config.web.grants).unwrap();
    world.allows(kept, Scope::Always);
    world.restores();
    assert_eq!(world.allowed(), [(kept.to_owned(), true)]);
    world.backs_up();
    fs::remove_dir_all(&world.config.web.grants).unwrap();
    world.allowed_before(kept);
    world.restores();
    assert_eq!(world.allowed(), [(kept.to_owned(), true)]);
    // Taken back since, the old form brings none back either.
    fs::remove_dir_all(&world.config.web.grants).unwrap();
    world.allowed_before("https://other.example");
    world.restores();
    assert_eq!(world.allowed(), []);
}

/// What `restore` prints: a line for each thing the owner should know, in one
/// order, and nothing between when nothing was carried over.
#[test]
fn a_restore_says_all_it_kept_and_all_it_undid() {
    let from = Path::new("/a.backup");
    let world = World::new("words");
    world.backs_up();
    let plain = restored_words(from, 3, &world.restores(), "Next.");
    assert_eq!(plain, "Restored 3 files from /a.backup.\nNext.");

    with_all(&world);
    world.pauses(PausedBy::Owner);
    world.backs_up();
    world.owner(&GrantOp::Unblock {
        host: String::from("then.example"),
    });
    world.blocks("https://since.example");
    world.revokes("https://gone.example");
    world.allows("https://new.example", Scope::Always);
    let full = restored_words(from, 3, &world.restores(), "Next.");
    let lines = [
        "Restored 3 files from /a.backup.",
        SCHEDULES,
        "Hatchling was paused, and it still is.",
        "Every site you've blocked since the backup is still blocked.",
        "A site you'd blocked then and don't block today is blocked again: unblock it in Permissions, under Websites.",
        "A site you allowed then and don't allow today isn't allowed again: the agent asks you first.",
        "A site you've allowed since the backup isn't allowed any more: the agent asks you first.",
        "Your usage limits and what's been counted toward them are today's, not the backup's.",
        "Next.",
    ];
    assert_eq!(full.lines().collect::<Vec<_>>(), lines);
}
