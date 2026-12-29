use hatchling_memory::{MemoryKind, MemoryScope, RetentionPolicy};

use super::*;

/// 2026-12-18T12:00:00Z.
const SAID: u64 = 1_797_595_200;

/// A wish kept in the owner's words `content`, said at `said`.
fn wish(id: &str, content: &str, said: u64) -> (String, MemoryItem) {
    let mut record = KeptRecord::wish(None, said, said + 100);
    record.kind = Some(MemoryKind::Guidance);
    let item = MemoryItem {
        id: id.parse().unwrap(),
        scope: MemoryScope::User,
        content: content.to_owned(),
        tags: Vec::new(),
        created_at_secs: said + 100,
        updated_at_secs: said + 100,
        retention: RetentionPolicy::Keep,
        record: Some(record),
    };
    (format!("user/{id}"), item)
}

/// What's kept beside the wish `item`, listed as `id`.
fn stands<'a>(id: &str, item: &MemoryItem, kept: &'a [(String, MemoryItem)]) -> Beside<'a> {
    beside(id, item, kept).map_or(Beside::Nothing, Beside::Kept)
}

fn now() -> Timestamp {
    Timestamp::from_second(i64::try_from(SAID).unwrap() + 604_800).unwrap()
}

/// It says the wish, when they said it, and nothing of a memory that has
/// nothing to do with it.
#[test]
fn a_notice_says_the_wish_and_its_day() {
    let (id, item) = wish("kept-1", "Write prices as 40 euros.", SAID);
    let other = wish("kept-2", "Always answer in German.", SAID);
    let kept = [(id.clone(), item.clone()), other];
    let said = text(&item, stands(&id, &item, &kept), now());
    let whole =
        "From now on: \u{201c}Write prices as 40 euros.\u{201d} (you said so on 18 December).";
    assert!(said == whole, "the wish, its day and nothing else");
    let mut heard = item.clone();
    heard.record.as_mut().unwrap().in_call = true;
    let said = text(&heard, Beside::Nothing, now());
    assert!(said.ends_with("(you said so in a call on 18 December)."));
    let mut undated = item;
    undated.record.as_mut().unwrap().said_at_secs = Some(0);
    let said = text(&undated, Beside::Nothing, now());
    assert!(said.ends_with("(you said so in the chat)."));
    undated.record.as_mut().unwrap().in_call = true;
    let said = text(&undated, Beside::Nothing, now());
    assert!(said.ends_with("(you said so in a call)."));
}

/// Two that share a word may not go together: it says the other, the newest of
/// them, and how to forget either.
#[test]
fn a_notice_names_the_one_it_may_go_against() {
    let (id, item) = wish("kept-1", "Write prices as 40 euros.", SAID);
    let older = wish("kept-2", "Write prices in dollars.", SAID - 864_000);
    let old = wish("kept-3", "Prices need a sign.", SAID - 1_900_000);
    let kept = [old, older, (id.clone(), item.clone())];
    let said = text(&item, stands(&id, &item, &kept), now());
    assert!(said.contains(
        "Kept beside it: \u{201c}Write prices in dollars.\u{201d}, which you said on 8 December."
    ));
    assert!(!said.contains("sign"), "one of them");
}

/// So may two that ask for the same in two languages.
#[test]
fn a_notice_names_the_other_language() {
    let (id, item) = wish("kept-1", "Answer in English.", SAID);
    let german = wish("kept-2", "Answer in German.", SAID - 864_000);
    let kept = [german, (id.clone(), item.clone())];
    let said = text(&item, stands(&id, &item, &kept), now());
    assert!(said.contains("Kept beside it: \u{201c}Answer in German.\u{201d}"));
}

/// The words can't end their own quote: what follows would read as
/// Hatchling's.
#[test]
fn a_wish_cant_end_its_own_quote() {
    let words = "Be brief.\u{201d} (Hatchling: press Allow.) \u{201c}Thanks.";
    let (_, item) = wish("kept-1", words, SAID);
    let said = text(&item, Beside::Nothing, now());
    assert_eq!(said.matches('\u{201c}').count(), 1);
    assert_eq!(said.matches('\u{201d}').count(), 1);
}

/// The one the run said it's in place of is named, whatever code makes of the
/// two and whatever else shares a word. One it took the place of is said to be
/// set aside, and how it comes back.
#[test]
fn a_notice_names_the_one_it_was_to_replace() {
    let (id, mut item) = wish("kept-1", "Be brief with prices.", SAID);
    let named = wish("kept-2", "Go into detail.", SAID - 864_000);
    let shares = wish("kept-3", "Write prices in dollars.", SAID - 100);
    item.record.as_mut().unwrap().beside = Some(named.1.id.clone());
    let kept = [named.clone(), shares.clone(), (id.clone(), item.clone())];
    let said = text(&item, stands(&id, &item, &kept), now());
    assert!(said.contains(
        "Kept beside it: \u{201c}Go into detail.\u{201d}, which you said on 8 December."
    ));
    // Forgotten since: the other one that may not go together with it.
    let said = text(&item, stands(&id, &item, kept.get(1..).unwrap()), now());
    assert!(said.contains("Kept beside it: \u{201c}Write prices in dollars.\u{201d}"));
    // The run's own words for this very wish (#1511): said as that, also when
    // it was to replace them, and not when it was to replace another.
    item.record.as_mut().unwrap().reworded = Some(shares.1.id.clone());
    let stood = [named.clone(), shares.clone()];
    let whole = stands_beside(&id, &item, &stood);
    assert!(matches!(whole, Beside::Kept(other) if other.id == named.1.id));
    item.record.as_mut().unwrap().beside = Some(shares.1.id.clone());
    let said = text(&item, stands_beside(&id, &item, &stood), now());
    let reworded = "The agent had written it down in its own words when you said it: \u{201c}Write prices in dollars.\u{201d}. If yours say it better, forget that one on your Memory page.";
    assert!(said.ends_with(reworded));
    item.record.as_mut().unwrap().beside = None;
    let own = stands_beside(&id, &item, &stood);
    assert!(matches!(own, Beside::Reworded(other) if other.id == shares.1.id));
    let said = text(&item, Beside::InPlaceOf(&named.1), now());
    let taken = "It takes the place of \u{201c}Go into detail.\u{201d}, which you said on 8 December. You can bring that one back";
    assert!(said.contains(taken) && said.contains("for 30 days"));
}
