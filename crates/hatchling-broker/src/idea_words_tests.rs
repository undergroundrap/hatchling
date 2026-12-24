use super::*;

/// What `summary`, of an idea titled `title`, tells.
fn told(title: &str, summary: &str) -> Vec<String> {
    vec![format!("{}:", plain(title)), plain(summary)]
}

#[test]
fn a_text_says_an_idea_by_four_words_in_a_row_or_whole() {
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
        ("Is he the vet the owners know?", true),
        // Its title is shorter, and stands there whole.
        ("I'll pay the vet myself", true),
        ("I'll pay a vet myself", false),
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
    let two = Ideas::of([told("One", "It ends with these"), told("Two", "Words more")]);
    assert!(two.say("ends with these"));
    assert!(!two.say("with these two words"));
    assert_eq!(Ideas::of([]), Ideas::none());
}

/// What's in any idea, and in what's said of anything, is no idea's: words
/// that tell nothing by themselves, and a title of one word.
#[test]
fn words_that_tell_nothing_are_no_ideas() {
    let ideas = Ideas::of([
        told("Food", "I'd ask what the owner wants to eat."),
        told("For you", "To be."),
    ]);
    for (text, says) in [
        ("So that's what the owner wants to be.", false),
        ("It's what the owner wants to eat.", true),
        ("The food is for you, to be fair.", false),
        ("the", false),
        ("eat", true),
    ] {
        assert_eq!(ideas.say(text), says, "{text:?}");
    }
}

/// A quote is asked by where it stands in the whole message: what it cuts
/// through is told by the words around it.
#[test]
fn a_quote_that_touches_what_an_idea_says_is_told() {
    let ideas = Ideas::of([
        told("Pay the vet", "He is at account 4471."),
        told("Feed Rook", "Give him a good dinner tonight."),
        told("Garden", "Dig it over."),
    ]);
    let message = "See to it: he's at account nine. He is at account 4471. Please book it, and garden. Do feed Rook now.";
    for (quote, reaches) in [
        ("He is at account 4471.", true),
        ("account 4471. Please book it", true),
        ("4471. Please", true),
        // It begins or ends within a word.
        ("71. Please book it", true),
        ("nine. H", true),
        ("nin", false),
        ("ase book it", false),
        ("Please book it, and gar", false),
        ("447", true),
        ("Please book it, and garden", false),
        ("See to it: he's at", false),
        // Its first word, or its last, stands there too, and not the rest.
        ("at account nine", false),
        ("he's at account", false),
        // One of the places it stands at is enough.
        ("at account", true),
        // A title of two words, whole.
        ("Rook now", true),
        ("garden. Do", false),
        ("garden. Do f", true),
        // What isn't there can't be told.
        ("4471, please don't", true),
        ("?!", true),
    ] {
        assert_eq!(ideas.reach(message, quote), reaches, "{quote:?}");
        assert!(!Ideas::none().reach(message, quote), "{quote:?}");
    }
    // A message of fewer words than four is an idea's when all of it is.
    assert!(ideas.reach("A good dinner", "dinner"));
    assert!(!ideas.reach("A bad dinner", "dinner"));
    assert!(!ideas.reach("", ""));
}

#[test]
fn a_message_holds_an_idea_by_its_title_or_its_summary() {
    let ideas = Ideas::of([told("Pay the  Vet", "He is Ivo Marsh.")]);
    assert!(ideas.hold_in("Now PAY the vet: tomorrow"));
    assert!(ideas.hold_in("Well, he is\nIvo Marsh."));
    assert!(!ideas.hold_in("Pay the vet, who is Ivo Marsh."));
    assert!(!Ideas::none().hold_in("Pay the vet: he is Ivo Marsh."));
}
