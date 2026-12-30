//! WO-081: a newer wish in the older one's place, only by every condition, and
//! the way back.

use hatchling_core::ui::{Kept, KeptOp, KeptResult};

use super::*;
use crate::memory_keep::{Keeping, handle_kept_op};
use crate::memory_wish::Shared;

/// 2026-12-18T12:00:00Z.
const SAID: u64 = 1_797_595_200;
/// A day.
const DAY: u64 = 86_400;

const OLDER: &str = "Answer in German.";
const NEWER: &str = "Answer in English.";

fn install(name: &str) -> (Config, crate::api_auth::tests::Scratch) {
    let (mut config, scratch, _key) = crate::conversation_store::tests::kept(name);
    config.vault.root = scratch.0.join("vault");
    config.memory.root = scratch.0.join("memory");
    (config, scratch)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Keeps the wish `words`, said at `said`, in place of `older` when it may:
/// the id it's kept as. The owner is told of it when `told` says so.
fn wishes(config: &Config, words: &str, said: u64, older: Option<&str>, told: bool) -> String {
    let older = older.map(|older| item(config, older).unwrap());
    let proposal = crate::memory_proposal::check_wish(words).unwrap().0;
    let record = KeptRecord::wish(Some(String::from("loop:run-1")), said, now());
    let at = i64::try_from(now()).unwrap();
    let kept = crate::memory_wish::keep(
        Shared::of(config).unwrap(),
        &proposal,
        record,
        at,
        older.as_ref(),
    );
    let id = if let Ok(Keeping::Kept { id }) = kept {
        Some(format!("user/{id}"))
    } else {
        None
    };
    let id = id.unwrap();
    if told {
        crate::memory_told::told(config, &id);
    }
    id
}

/// The memory listed as `id`, however it's tagged.
fn item(config: &Config, id: &str) -> Option<MemoryItem> {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let id = id.strip_prefix("user/").unwrap().parse().unwrap();
    store
        .recall(&principal, &MemoryScope::User, &id, now())
        .unwrap()
}

/// The owner's list, by id.
fn listed(config: &Config) -> Vec<Kept> {
    let page = handle_kept_op(
        config,
        &KeptOp::List {
            after: None,
            chat_id: None,
        },
    );
    let list = if let KeptResult::Listed { kept, .. } = page {
        Some(kept)
    } else {
        None
    };
    list.unwrap()
}

/// The ids of those a run started now is given.
fn given(config: &Config) -> BTreeSet<String> {
    crate::memory_keep::recalled(config, now())
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

fn restore(config: &Config, id: &str) -> KeptResult {
    let id = id.to_owned();
    handle_kept_op(config, &KeptOp::Restore { id })
}

fn forget(config: &Config, id: &str) -> KeptResult {
    let id = id.to_owned();
    handle_kept_op(config, &KeptOp::Forget { id })
}

/// The ids the owner can restore of what was forgotten.
fn restorable(config: &Config) -> Vec<String> {
    let page = handle_kept_op(config, &KeptOp::RecentlyForgotten { chat_id: None });
    let list = if let KeptResult::RecentlyForgotten { forgotten } = page {
        Some(forgotten)
    } else {
        None
    };
    list.unwrap()
        .into_iter()
        .map(|forgotten| forgotten.id)
        .collect()
}

/// The way back the owner's list names for `id`.
fn way_back(config: &Config, id: &str) -> Option<String> {
    let kept = listed(config);
    kept.into_iter().find(|kept| kept.id == id)?.brings_back
}

/// The older one is given to no run, the newer names it, and one press brings
/// it back: then both stay, and it's never replaced again.
#[test]
fn a_newer_wish_takes_the_older_ones_place_and_it_comes_back() {
    let (config, _scratch) = install("stead");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    assert_eq!(given(&config), BTreeSet::from([newer.clone()]));
    let list = listed(&config);
    let shown = list.first().unwrap();
    assert_eq!((list.len(), shown.brings_back.as_ref()), (1, Some(&older)));
    assert!(shown.replaces.as_deref() == Some(OLDER), "its words");
    // What said the older one doesn't go with the newer one.
    let goes = crate::memory_keep::words_of(&config, &newer).unwrap();
    assert!(goes.iter().eq([NEWER]), "its own words alone");
    assert_eq!(restore(&config, &older), KeptResult::Restored);
    let both = BTreeSet::from([older.clone(), newer]);
    assert_eq!(given(&config), both);
    assert!(
        listed(&config)
            .iter()
            .all(|kept| kept.brings_back.is_none() && kept.replaces.is_none())
    );
    // It's done: the button is gone, and asked again there's nothing.
    assert_eq!(restore(&config, &older), KeptResult::NotFound);
    assert!(item(&config, &older).unwrap().approved_by_owner());
    // Neither that one nor another takes its place any more.
    let again = wishes(
        &config,
        "Answer in French.",
        SAID + 2 * DAY,
        Some(&older),
        true,
    );
    assert!(given(&config).is_superset(&both) && given(&config).contains(&again));
    assert_eq!(way_back(&config, &again), None);
}

/// Every condition by itself: with one of them missing, both stay.
#[test]
fn when_any_condition_isnt_met_both_stay() {
    let (config, _scratch) = install("stead-rule");
    let id = wishes(&config, OLDER, SAID, None, true);
    let older = item(&config, &id).unwrap();
    let later = SAID + DAY;
    assert!(may_replace(&older, NEWER, later));
    let changed = |change: fn(&mut KeptRecord)| {
        let mut older = older.clone();
        change(older.record.as_mut().unwrap());
        may_replace(&older, NEWER, later)
    };
    assert!(
        !changed(|record| record.kind = Some(MemoryKind::Owner)),
        "no guidance"
    );
    assert!(!changed(|record| record.kept_by = KeptBy::Owner), "theirs");
    assert!(
        !changed(|record| record.words = Words::Owner),
        "they wrote it"
    );
    assert!(!changed(|record| record.confirmed_at_secs += 1), "still so");
    assert!(!changed(|record| record.untold = true), "not told of it");
    assert!(!changed(|record| record.said_at_secs = None), "no wish");
    assert!(!changed(|record| record.said_at_secs = Some(0)), "no day");
    let mut bare = older.clone();
    bare.record = None;
    assert!(!may_replace(&bare, NEWER, later), "from before records");
    // Not said later.
    assert!(!may_replace(&older, NEWER, SAID) && !may_replace(&older, NEWER, SAID - 1));
    // Code can't see that they may not go together.
    for goes_together in ["Answer briefly.", "Answer in English and French."] {
        assert!(!may_replace(&older, goes_together, later));
    }
    // A shared word is enough, once the run named it: the language too.
    assert!(may_replace(&older, "Never answer in German.", later));
    let mut dollars = older.clone();
    dollars.content = String::from("Write prices in dollars.");
    assert!(may_replace(&dollars, "Write prices as 40 euros.", later));
}

/// A wish of one moment retires no standing one.
#[test]
fn a_wish_of_a_moment_takes_no_place() {
    let (config, _scratch) = install("stead-moment");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(
        &config,
        "Answer in English for now.",
        SAID + DAY,
        Some(&older),
        true,
    );
    assert_eq!(given(&config), BTreeSet::from([older, newer]));
}

/// Of three said in one evening, only the first is set aside: the owner wasn't
/// told of the second yet.
#[test]
fn a_chain_in_one_night_stops_at_what_the_owner_saw() {
    let (config, _scratch) = install("stead-chain");
    let first = wishes(&config, OLDER, SAID, None, true);
    let second = wishes(&config, NEWER, SAID + DAY, Some(&first), false);
    let third = wishes(
        &config,
        "Answer in French.",
        SAID + DAY + 60,
        Some(&second),
        false,
    );
    assert_eq!(
        given(&config),
        BTreeSet::from([second.clone(), third.clone()])
    );
    assert_eq!(way_back(&config, &third), None);
    // Told of both, a fourth may take one's place, and each names its own.
    crate::memory_told::told(&config, &second);
    let fourth = wishes(
        &config,
        "Answer in Dutch.",
        SAID + 3 * DAY,
        Some(&second),
        true,
    );
    assert_eq!(given(&config), BTreeSet::from([third, fourth.clone()]));
    assert_eq!(way_back(&config, &fourth), Some(second.clone()));
    assert_eq!(
        restore(&config, &first),
        KeptResult::NotFound,
        "it's behind another"
    );
    assert_eq!(restore(&config, &second), KeptResult::Restored);
    assert_eq!(way_back(&config, &second), Some(first.clone()));
    assert_eq!(restore(&config, &first), KeptResult::Restored);
}

/// One the owner changed since the run read it stays as it is, and the newer
/// names nothing.
#[test]
fn one_changed_meanwhile_isnt_set_aside() {
    let (config, _scratch) = install("stead-changed");
    let older = wishes(&config, OLDER, SAID, None, true);
    let as_read = item(&config, &older).unwrap();
    let newer = wishes(&config, NEWER, SAID + DAY, None, true);
    let id: MemoryId = newer.strip_prefix("user/").unwrap().parse().unwrap();
    let confirm = KeptOp::Confirm { id: older.clone() };
    assert_eq!(handle_kept_op(&config, &confirm), KeptResult::Confirmed);
    // By the second, it may have been confirmed as it was kept.
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let raw: MemoryId = older.strip_prefix("user/").unwrap().parse().unwrap();
    assert!(renamed(&store, &principal, &raw, now(), |record| {
        KeptRecord {
            confirmed_at_secs: record.confirmed_at_secs + 1,
            ..record
        }
    }));
    assert!(!set_aside(&config, &as_read, &id, now()));
    assert_eq!(given(&config), BTreeSet::from([older, newer.clone()]));
    assert_eq!(
        item(&config, &newer).unwrap().record.unwrap().supersedes,
        None
    );
}

/// Forgotten, the newer one takes nothing with it: those it replaced wait to be
/// restored, each by itself, and none comes back by itself.
#[test]
fn forgetting_the_newer_one_loses_no_older_one() {
    let (config, _scratch) = install("stead-forget");
    let first = wishes(&config, OLDER, SAID, None, true);
    let second = wishes(&config, NEWER, SAID + DAY, Some(&first), true);
    let third = wishes(
        &config,
        "Answer in French.",
        SAID + 2 * DAY,
        Some(&second),
        true,
    );
    assert_eq!(forget(&config, &third), KeptResult::FORGOTTEN);
    assert!(given(&config).is_empty(), "none by itself");
    let mut waiting = restorable(&config);
    waiting.sort();
    let mut both = vec![first.clone(), second.clone()];
    both.sort();
    assert_eq!(waiting, both);
    let refused = |words: &str| {
        crate::memory_refused::refused(&config.scheduler.owners(), config.memory.place(), words)
    };
    assert!(refused("Answer in French.") && !refused(OLDER) && !refused(NEWER));
    for id in [&first, &second] {
        assert_eq!(restore(&config, id), KeptResult::Restored);
        assert!(item(&config, id).unwrap().approved_by_owner());
        assert_eq!(way_back(&config, id), None);
    }
    assert_eq!(given(&config), BTreeSet::from([first, second]));
}

/// The page's forget fails somewhere. Then the newer one is always still there,
/// to be forgotten again, and what it took the place of isn't listed as
/// forgotten (#803). Once it's gone they are, as nothing else has them, unless
/// they couldn't be read to be listed.
#[test]
fn a_forget_that_fails_leaves_the_newer_and_lists_no_older_one() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let mut there = 0;
    for step in [
        Step::Remove,
        Step::TempWrite,
        Step::Rename,
        Step::DirSync,
        Step::Read,
    ] {
        for nth in 0.. {
            let (config, _scratch) = install(&format!("stead-forget-fails-{step:?}-{nth}"));
            let first = wishes(&config, OLDER, SAID, None, true);
            let second = wishes(&config, NEWER, SAID + DAY, Some(&first), true);
            let french = "Answer in French.";
            let third = wishes(&config, french, SAID + 2 * DAY, Some(&second), true);
            fail_from(step, nth, 1);
            let forgot = forget(&config, &third);
            let hit = fail_no_more();
            let mut listed = restorable(&config);
            listed.sort();
            let is_there = item(&config, &third).is_some();
            if is_there {
                assert_eq!(forgot, KeptResult::Failed);
                assert!(listed.is_empty(), "none was forgotten: {step:?} {nth}");
                there += 1;
            } else {
                assert_eq!(forgot, KeptResult::FORGOTTEN, "it's gone: {step:?} {nth}");
                if !hit || step != Step::Read {
                    let mut both = vec![first, second];
                    both.sort();
                    assert_eq!(listed, both, "each can be restored: {step:?} {nth}");
                }
            }
            if !hit {
                assert!(!is_there);
                break;
            }
            assert!(nth < 100, "it never ends");
        }
    }
    assert!(there > 0, "it failed with the memory there");
}

/// The page shows the day a wish was said, and none when that isn't known.
#[test]
fn a_day_that_isnt_known_is_not_shown() {
    for (said, shown) in [(SAID, Some(SAID)), (0, None)] {
        let (config, _scratch) = install(&format!("stead-day-{said}"));
        wishes(&config, OLDER, said, None, true);
        let days: Vec<Option<u64>> = listed(&config).iter().map(|kept| kept.said_at).collect();
        assert_eq!(days, [shown]);
    }
}

/// Nor does the correction of the newer one, forgotten: what it corrected goes
/// with it, as ever, and the wish that was set aside before waits to be
/// restored.
#[test]
fn forgetting_a_correction_of_the_newer_one_loses_no_older_one() {
    let (config, _scratch) = install("stead-forget-corrected");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    let mut proposal = crate::memory_proposal::check_wish("Answer in simple English.")
        .unwrap()
        .0;
    proposal.supersedes = Some(crate::memory_proposal::Replaced {
        id: newer.strip_prefix("user/").unwrap().to_owned(),
        content: String::from(NEWER),
    });
    let record = KeptRecord::automatic(None, None, now());
    let at = i64::try_from(now()).unwrap();
    let kept = crate::memory_keep::keep_as(&config, &proposal, record, at, None);
    assert!(matches!(
        kept,
        Ok(Keeping::Replaced {
            retired: crate::memory_keep::Retired::Yes,
            ..
        })
    ));
    let kept = given(&config);
    let correction = kept.first().unwrap();
    assert!(kept.len() == 1 && *correction != newer);
    assert_eq!(way_back(&config, correction), None);
    assert_eq!(restore(&config, &older), KeptResult::NotFound);
    assert_eq!(forget(&config, correction), KeptResult::FORGOTTEN);
    assert_eq!(restorable(&config), std::slice::from_ref(&older));
    let refused = |words: &str| {
        crate::memory_refused::refused(&config.scheduler.owners(), config.memory.place(), words)
    };
    assert!(refused(NEWER) && !refused(OLDER));
    assert_eq!(restore(&config, &older), KeptResult::Restored);
    assert_eq!(given(&config), BTreeSet::from([older]));
}

/// The owner forgets the older one from its place: it's gone for good, and the
/// newer one offers no way back to it.
#[test]
fn forgetting_the_older_one_from_its_place_ends_the_way_back() {
    let (config, _scratch) = install("stead-forget-older");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    assert_eq!(way_back(&config, &newer), Some(older.clone()));
    assert_eq!(forget(&config, &older), KeptResult::FORGOTTEN);
    assert_eq!(way_back(&config, &newer), None);
    assert_eq!(restore(&config, &older), KeptResult::NotFound);
    assert!(restorable(&config).is_empty());
    assert_eq!(given(&config), BTreeSet::from([newer]));
}

/// Only a wish set aside is brought back: not what a correction retired, not a
/// wish that's kept, and not one that isn't there.
#[test]
fn nothing_else_is_brought_back() {
    let (config, _scratch) = install("stead-not");
    let wish = wishes(&config, OLDER, SAID, None, true);
    let other = wishes(&config, NEWER, SAID + DAY, None, true);
    for id in [
        wish.as_str(),
        other.as_str(),
        "user/kept-none",
        "said/1",
        "",
    ] {
        assert_eq!(restore(&config, id), KeptResult::NotFound);
    }
    // Corrected, not by a wish: retired as a correction retires.
    let mut proposal = crate::memory_proposal::check_wish("Answer in Latin.")
        .unwrap()
        .0;
    proposal.supersedes = Some(crate::memory_proposal::Replaced {
        id: wish.strip_prefix("user/").unwrap().to_owned(),
        content: OLDER.to_owned(),
    });
    let record = KeptRecord::automatic(None, Some(String::from("local")), now());
    let at = i64::try_from(now()).unwrap();
    let kept = crate::memory_keep::keep_as(&config, &proposal, record, at, None);
    let correction = if let Ok(Keeping::Replaced {
        id,
        retired: crate::memory_keep::Retired::Yes,
    }) = kept
    {
        Some(format!("user/{id}"))
    } else {
        None
    };
    let correction = correction.unwrap();
    let both = BTreeSet::from([other.clone(), correction.clone()]);
    assert_eq!(given(&config), both);
    assert_eq!(way_back(&config, &correction), None);
    assert_eq!(restore(&config, &wish), KeptResult::NotFound);
    // Nor what isn't a wish, though one names it.
    let raw = |id: &str| -> MemoryId { id.strip_prefix("user/").unwrap().parse().unwrap() };
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    assert!(renamed(&store, &principal, &raw(&other), now(), |record| {
        KeptRecord {
            supersedes: Some(raw(&correction)),
            ..record
        }
    }));
    assert_eq!(restore(&config, &correction), KeptResult::NotFound);
}

/// Cut short after the older one is given to runs again, it's finished when
/// it's asked for once more.
#[test]
fn one_cut_short_as_it_came_back_is_finished() {
    let (config, _scratch) = install("stead-cut");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    assert!(recalled_again(
        &store,
        &principal,
        &item(&config, &older).unwrap(),
        now()
    ));
    assert_eq!(way_back(&config, &newer), None, "it's back");
    assert_eq!(restore(&config, &older), KeptResult::Restored);
    assert_eq!(
        item(&config, &newer).unwrap().record.unwrap().supersedes,
        None
    );
}

/// What's noted of it is no word more for a run: neither which one it's beside
/// nor that the owner has yet to be told.
#[test]
fn a_run_is_given_none_of_it() {
    let (config, _scratch) = install("stead-run");
    let older = wishes(&config, "Go into detail.", SAID, None, true);
    let newer = wishes(&config, "Be brief.", SAID + DAY, Some(&older), false);
    let record = item(&config, &newer).unwrap().record.unwrap();
    assert!(record.untold && record.beside.is_some());
    let shared = record.shareable();
    assert!(!shared.untold && shared.beside.is_none());
}

/// Damages the memory listed as `id`.
fn damage(config: &Config, id: &str) {
    let id = id.strip_prefix("user/").unwrap().parse().unwrap();
    crate::memory_sealed::damage(config.memory.place(), &id).unwrap();
}

/// A memory that can't be read keeps no wish from coming back, and no
/// forgotten one from being restored (#1571).
#[test]
fn a_wish_comes_back_beside_a_damaged_memory() {
    let (config, _scratch) = install("stead-beside-damaged");
    let other = wishes(&config, "Write prices in dollars.", SAID, None, true);
    let gone = wishes(&config, "Show times in UTC.", SAID, None, true);
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    let forgotten = item(&config, &gone).unwrap();
    crate::memory_sealed::note_forgotten(config.memory.place(), &forgotten, now()).unwrap();
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let removed = store.remove_as_read(&principal, &MemoryScope::User, &forgotten);
    assert!(matches!(removed, Ok(Rewrite::Done)));
    damage(&config, &other);
    assert_eq!(restore(&config, &older), KeptResult::Restored);
    assert_eq!(way_back(&config, &newer), None);
    assert_eq!(restore(&config, &gone), KeptResult::Restored);
    let given: BTreeSet<String> = listed(&config).into_iter().map(|kept| kept.id).collect();
    assert_eq!(given, BTreeSet::from([older.clone(), newer, gone]));
    // Neither is behind another now, and that's known all the same.
    assert_eq!(restore(&config, &older), KeptResult::NotFound);
}

/// The one in its place can't be read: the wish isn't brought back, and the
/// owner isn't told that there's none (#1571).
#[test]
fn a_wish_behind_a_damaged_one_isnt_said_to_be_gone() {
    let (config, _scratch) = install("stead-damaged-newer");
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    damage(&config, &newer);
    assert_eq!(restore(&config, &older), KeptResult::Failed);
    assert!(is_set_aside(&item(&config, &older).unwrap()));
}

/// Of what a memory about to be forgotten took the place of, the wish that can
/// be read is kept to be restored though another there can't be (#1571).
#[test]
fn a_wish_is_kept_to_be_restored_beside_a_damaged_one() {
    let (config, _scratch) = install("stead-history-damaged");
    let place = config.memory.place();
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    let other = wishes(&config, "Write prices in dollars.", SAID, None, true);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let same = item(&config, &other).unwrap();
    assert!(tagged(&store, &principal, &same, SUPERSEDED_TAG));
    let id = item(&config, &newer).unwrap().id;
    let merged = vec![same.id];
    assert!(renamed(&store, &principal, &id, now(), |record| {
        KeptRecord {
            merged: merged.clone(),
            ..record
        }
    }));
    damage(&config, &other);
    let item = item(&config, &newer).unwrap();
    let logged = crate::test_log::captured(|| {
        let stay = keep_restorable(place, (&store, &principal), &item, now()).unwrap();
        let stay: Vec<String> = stay.iter().map(|old| format!("user/{}", old.id)).collect();
        assert_eq!(stay, std::slice::from_ref(&older));
    });
    assert!(logged.contains(other.strip_prefix("user/").unwrap()));
    assert!(!logged.contains("dollars") && !logged.contains("German"));
    let waiting = crate::memory_sealed::forgotten(place, now()).unwrap();
    assert_eq!(waiting.len(), 1);
}

/// The one in its place is forgotten for good beside a damaged memory: the
/// wish doesn't go with it, and can be restored (#1571).
#[test]
fn a_wish_is_restored_after_a_forget_beside_a_damaged_memory() {
    let (config, _scratch) = install("stead-forget-beside-damaged");
    let other = wishes(&config, "Write prices in dollars.", SAID, None, true);
    let older = wishes(&config, OLDER, SAID, None, true);
    let newer = wishes(&config, NEWER, SAID + DAY, Some(&older), true);
    damage(&config, &other);
    assert_eq!(forget(&config, &newer), KeptResult::FORGOTTEN);
    assert_eq!(restorable(&config), std::slice::from_ref(&older));
    assert_eq!(restore(&config, &older), KeptResult::Restored);
    let given: Vec<String> = listed(&config).into_iter().map(|kept| kept.id).collect();
    assert_eq!(given, [older]);
}

/// A wish whose record can't be read to be written is named in the log.
#[test]
fn a_damaged_wish_isnt_renamed_and_the_log_says_so() {
    let (config, _scratch) = install("stead-renamed-damaged");
    let wish = wishes(&config, OLDER, SAID, None, true);
    damage(&config, &wish);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let bare = wish.strip_prefix("user/").unwrap();
    let id: MemoryId = bare.parse().unwrap();
    let logged = crate::test_log::captured(|| {
        assert!(!renamed(&store, &principal, &id, now(), |record| record));
    });
    assert!(logged.contains(bare) && logged.contains("couldn't be read"));
}
