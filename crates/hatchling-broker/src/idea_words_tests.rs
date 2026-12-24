use super::*;

/// What `summary`, of an idea titled `title`, tells.
fn told(title: &str, summary: &str) -> Vec<String> {
    vec![format!("{}:", plain(title)), plain(summary)]
}

#[test]
fn a_quote_is_an_ideas_by_four_words_in_a_row_or_whole() {
    let vet = Ideas::of([told(
        "Pay the vet",
        "The owner's vet is Ivo Marsh. Send him what is due by Friday.",
    )]);
    for (quote, says) in [
        ("The owner's vet is Ivo Marsh.", true),
        // Whatever stands around them, and however they're written.
        ("I think my VET, is \"ivo\" (Marsh), isn't he?", true),
        ("the owner\u{2019}s vet  is nice", true),
        // Its summary reads on from its title.
        ("Please pay the vet the money", true),
        // Three are too few, in a quote of more words.
        ("My vet is Ivo Smith.", false),
        ("The owner's vet was Ivo Marsh.", false),
        // All its words, in another order.
        ("Friday is due: what vet is him?", false),
        // One of fewer words is its own when the whole of it stands there.
        ("Ivo Marsh", true),
        ("due by Friday", true),
        ("due on Friday", false),
        ("Ivo", true),
        ("Iv", false),
        ("", false),
        ("?!", false),
    ] {
        assert_eq!(vet.say(quote), says, "{quote:?}");
        assert!(!Ideas::none().say(quote), "{quote:?}");
    }
    // One idea's end and the next one's beginning aren't one idea.
    let two = Ideas::of([told("One", "Ends with these"), told("Two words", "More")]);
    assert!(two.say("ends with these"));
    assert!(!two.say("with these two words"));
    assert_eq!(Ideas::of([]), Ideas::none());
}

#[test]
fn a_message_holds_an_idea_by_its_title_or_its_summary() {
    let ideas = Ideas::of([told("Pay the  Vet", "He is Ivo Marsh.")]);
    assert!(ideas.hold_in("Now PAY the vet: tomorrow"));
    assert!(ideas.hold_in("Well, he is\nIvo Marsh."));
    assert!(!ideas.hold_in("Pay the vet, who is Ivo Marsh."));
    assert!(!Ideas::none().hold_in("Pay the vet: he is Ivo Marsh."));
}
