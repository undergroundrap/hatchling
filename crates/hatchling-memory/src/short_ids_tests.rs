use serde_json::json;

use super::*;
use crate::{FoundIn, MemoryItem, MemoryScope, RecallEntry, RetentionPolicy, WaitingCorrection};

/// An id as the broker makes them: `start`, then `rest` over and over.
fn long(start: &str, rest: char) -> String {
    let digits = DIGITS - start.len();
    format!("{KEPT}{start}{}", rest.to_string().repeat(digits))
}

/// A memory the broker named is known in a run by its first 8 digits, and
/// what leaves the run has its id. Any other id is as it was.
#[test]
fn a_run_names_a_memory_by_its_first_digits() {
    let ids = ShortIds::default();
    let dentist = long("0123abcd", 'e');
    assert_eq!(ids.shown(&dentist), "kept-0123abcd");
    assert_eq!(ids.shown(&dentist), "kept-0123abcd", "each time");
    assert_eq!(ids.full("kept-0123abcd"), dentist);
    assert_eq!(ids.full(&dentist), dentist, "its id still works");
    let upper = dentist.to_uppercase().replace("KEPT", "kept");
    for other in [
        "kept-1",
        "kept-0d71a1e5c0ffee00",
        "by-a-run",
        "user/plan",
        "said/14",
        &format!("{dentist}0"),
        &upper,
        "",
    ] {
        assert_eq!(ids.shown(other), other);
        assert_eq!(ids.full(other), other);
        assert_eq!(saved(other), 0);
    }
    assert_eq!(saved(&dentist), dentist.len() - "kept-0123abcd".len());
}

/// Two that begin alike are told apart, however late the second is met, and
/// the first keeps the name it was given.
#[test]
fn a_name_never_comes_to_mean_another_memory() {
    let ids = ShortIds::default();
    let [first, second, third] =
        [('a', "0123abcd"), ('b', "0123abcd"), ('c', "0123abcdbbbb")].map(|(r, s)| long(s, r));
    let name = ids.shown(&first);
    assert_eq!(name, "kept-0123abcd");
    assert_eq!(ids.shown(&second), "kept-0123abcdbbbb");
    assert_eq!(ids.shown(&third), "kept-0123abcdbbbbcccc");
    for id in [&first, &second, &third] {
        assert_eq!(ids.full(&ids.shown(id)), id.as_str());
    }
    assert_eq!(ids.shown(&first), name, "as it was");
    // One a little longer or shorter was never given, and is left as it is:
    // the broker knows no memory by it.
    for made_up in ["kept-0123abc", "kept-0123abcda", "kept-0123abcdbbb"] {
        assert_eq!(ids.full(made_up), made_up);
    }
}

/// As many digits as it takes, to all of them.
#[test]
fn a_name_has_as_many_digits_as_it_takes() {
    let ids = ShortIds::default();
    for digits in (SHOWN..=DIGITS).step_by(MORE) {
        let id = long(&"0".repeat(digits), 'f');
        let name = ids.shown(&id);
        assert_eq!(name.len(), KEPT.len() + digits);
        assert_eq!(ids.full(&name), id);
    }
}

/// An id that isn't the broker's and is just the name another memory has is
/// given a mark, so neither is taken for the other. Met first, it's the other
/// that has more digits.
#[test]
fn an_id_that_is_anothers_name_is_told_apart() {
    let ids = ShortIds::default();
    let dentist = long("0123abcd", 'e');
    let name = ids.shown(&dentist);
    assert_eq!(ids.shown("kept-0123abcd-2"), "kept-0123abcd-2");
    let marked = ids.shown(&name);
    assert_eq!(marked, "kept-0123abcd-3");
    assert_eq!(ids.full(&marked), name);
    assert_eq!(ids.full(&name), dentist);

    let ids = ShortIds::default();
    assert_eq!(ids.shown(&name), name);
    assert_eq!(ids.shown(&dentist), "kept-0123abcdeeee");
    assert_eq!(ids.full(&name), name);
}

/// Ids are put back wherever a text has a name, and names wherever it has an
/// id the run knows: whole words alone, and nothing else is touched.
#[test]
fn names_and_ids_change_places_as_whole_words() {
    let ids = ShortIds::default();
    let (tea, rent) = (long("0123abcd", 'e'), long("4567", '8'));
    let names = [ids.shown(&tea), ids.shown(&rent)];
    assert_eq!(names, ["kept-0123abcd", "kept-45678888"]);
    for (inside, outside) in [
        (
            String::from("Correct (kept-0123abcd), “kept-45678888”: é kept-0123abcd."),
            format!("Correct ({tea}), “{rent}”: é {tea}."),
        ),
        (String::from("kept-0123abcd"), tea.clone()),
        (String::from("\nkept-0123abcd\n"), format!("\n{tea}\n")),
        (
            String::from("_kept-0123abcd_, __kept-0123abcd__ or kept-0123abcd_."),
            format!("_{tea}_, __{tea}__ or {tea}_."),
        ),
        (
            String::from("*kept-0123abcd* **kept-45678888** `kept-0123abcd` _`kept-45678888`_"),
            format!("*{tea}* **{rent}** `{tea}` _`{rent}`_"),
        ),
    ] {
        assert_eq!(ids.full(&inside), outside);
        assert_eq!(ids.shown_in(&outside), inside);
    }
    for same in [
        "xkept-0123abcd kept-0123abcde kept-0123abcd-x kept-0123abcd_x",
        "kept- kept-ffffffff, and what's kept",
        "é",
        "",
    ] {
        assert!(matches!(ids.full(same), Cow::Borrowed(text) if text == same));
        assert!(matches!(ids.shown_in(same), Cow::Borrowed(text) if text == same));
    }
    // One the run was never given stays as it is.
    let unmet = long("9999", '9');
    assert_eq!(ids.shown_in(&unmet), unmet);
    let inside =
        json!({"kept-0123abcd": ["kept-45678888", 7, null, true, {"id": "kept-0123abcd"}]});
    let outside = json!({"kept-0123abcd": [rent, 7, null, true, {"id": tea}]});
    assert_eq!(ids.full_value(inside.clone()), outside);
    assert_eq!(ids.shown_value(outside), inside);
}

/// An id that ends in a `_` of its own is that memory's, not one in italics.
#[test]
fn an_id_with_a_line_under_it_is_its_own() {
    let ids = ShortIds::default();
    let tea = long("0123abcd", 'e');
    let name = ids.shown(&tea);
    let own = format!("{name}_");
    assert_eq!(ids.shown(&own), own);
    assert_eq!(ids.full(&own), own);
    assert_eq!(ids.full(&format!("{own} {name}")), format!("{own} {tea}"));
}

/// A recall names each memory the same way wherever it has it.
#[test]
fn a_recall_names_a_memory_one_way() {
    let ids = ShortIds::default();
    let item = |id: &str| MemoryItem {
        id: id.parse().unwrap(),
        scope: MemoryScope::User,
        content: String::from("Tea."),
        tags: Vec::new(),
        created_at_secs: 1,
        updated_at_secs: 1,
        retention: RetentionPolicy::Keep,
        record: None,
    };
    let (whole, line) = (item(&long("0123abcd", 'e')), item(&long("0123abcd", 'f')));
    let waiting = |id: &MemoryId| WaitingCorrection {
        id: id.clone(),
        words: None,
    };
    let from = |id: &MemoryId| FoundIn {
        id: id.clone(),
        chat: String::from("the chat “Trip”"),
    };
    let found = ids.shown_recalled(Recalled {
        index: vec![RecallEntry::of(&line)],
        items: vec![whole.clone(), item("by-a-run")],
        waiting: vec![waiting(&whole.id), waiting(&line.id)],
        from: vec![from(&line.id)],
        ..Recalled::default()
    });
    let names = [
        found.items.first().map(|item| item.id.as_str()),
        found.waiting.first().map(|waiting| waiting.id.as_str()),
    ];
    assert_eq!(names, [Some("kept-0123abcd"); 2]);
    let names = [
        found.index.first().map(|entry| entry.id.as_str()),
        found.waiting.get(1).map(|waiting| waiting.id.as_str()),
        found.from.first().map(|from| from.id.as_str()),
    ];
    assert_eq!(names, [Some("kept-0123abcdffff"); 3]);
    let own = found.items.get(1).map(|item| item.id.as_str());
    assert_eq!(own, Some("by-a-run"));
}
