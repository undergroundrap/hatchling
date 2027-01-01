use super::*;

/// How many words of each of `texts` say no, where it isn't `count`.
fn other_than(count: usize, texts: &[&str]) -> Vec<(String, usize)> {
    let counted = texts.iter().map(|text| ((*text).to_owned(), noes(text)));
    counted.filter(|(_, noes)| *noes != count).collect()
}

#[test]
fn each_word_that_says_no_counts_once() {
    let none = [
        "We hire out a tent.",
        "Another note for Anna, noon at the station.",
        "",
    ];
    assert_eq!(other_than(0, &none), []);
    let one = [
        "Don't pay the old account.",
        "DONT ring after nine.",
        "Leo mustnt have nuts.",
        "He couldn't swim.",
        "Nobody's to use the back stairs.",
        "I stopped eating meat.",
        "She missed the old flat.",
        "We're done with the tandem hire.",
        "I used to work at the bank.",
        "I no longer eat meat.",
        "Leo is allergic to peanuts\u{2014}not eggs.",
        "The train instead of the car.",
    ];
    assert_eq!(other_than(1, &one), []);
    let two = [
        "Don't forget the keys.",
        "I'm never without my glasses.",
        "No nuts and no eggs.",
    ];
    assert_eq!(other_than(2, &two), []);
}

/// Each mark that somebody may type for an apostrophe is one.
#[test]
fn any_apostrophe_does() {
    for mark in ['\'', '\u{2018}', '\u{2019}', '`', '\u{b4}'] {
        let said = format!("I shan{mark}t, she {mark}won{mark}t{mark}.");
        assert_eq!(noes(&said), 2);
        assert_eq!(words(&format!("Ana{mark}s")), ["ana"]);
    }
}

#[test]
fn a_memory_looks_turned_when_it_says_no_more_or_less_often() {
    let turned = [
        ("They work on Fridays.", "I don't work on Fridays."),
        ("They don't hire out a tent.", "We hire out a tent."),
        ("Leo can have eggs.", "Leo can't have milk, eggs or nuts."),
        (
            "The owner is vegetarian.",
            "My wife is, I'm definitely not.",
        ),
        (
            "The owner eats meat.",
            "My wife eats meat, I don't eat meat.",
        ),
        ("They need the keys.", "Don't forget the keys."),
        (
            "Leo has a problem with nuts.",
            "Leo has no problem with nuts.",
        ),
        (
            "The owner can wait longer than ten minutes.",
            "I can't wait longer than ten minutes.",
        ),
        ("Only Ana has a key.", "Not only Ana has a key."),
    ];
    for (at, (memory, said)) in turned.into_iter().enumerate() {
        assert!(looks_turned(memory, said), "the pair {at}");
    }
    let same = [
        (
            "The owner doesn't work on Fridays.",
            "I don't work on Fridays.",
        ),
        ("They hire out a tent.", "We hire out a tent."),
        (
            "The owner has stopped eating meat.",
            "I no longer eat meat.",
        ),
        ("They avoid the old flat.", "I never go to the old flat."),
    ];
    for (at, (memory, said)) in same.into_iter().enumerate() {
        assert!(!looks_turned(memory, said), "the pair {at}");
    }
}

/// Two memories say the opposite when they're the same but for a no, whichever
/// has it. Where one tells more, or the noes even out, they don't.
#[test]
fn two_memories_say_the_opposite_when_only_a_no_is_between_them() {
    for (one, other, opposite) in [
        ("They don't eat nuts.", "They eat nuts.", true),
        ("They no longer eat meat.", "They eat meat.", true),
        (
            "They don\u{2019}t eat meat any more.",
            "The owner: they eat meat.",
            true,
        ),
        ("They used to live in York.", "They live in York.", true),
        ("Coffee without sugar.", "Coffee with sugar.", true),
        (
            "They never skip breakfast.",
            "They don't have breakfast.",
            true,
        ),
        ("They don't eat nuts.", "They never eat nuts.", false),
        ("They eat nuts.", "They eat nuts.", false),
        ("Don't forget the keys.", "The keys.", false),
        ("They don't work 3 days.", "They work 4 days.", false),
        ("They don't work three days.", "They work 3 days.", true),
        ("Use Celsius, not Fahrenheit.", "Use Celsius.", false),
        (
            "They don't usually work Fridays.",
            "They don't work Fridays.",
            false,
        ),
    ] {
        assert_eq!(opposed(one, other), opposite, "{one:?} and {other:?}");
        assert_eq!(opposed(other, one), opposite, "{other:?} and {one:?}");
    }
}
