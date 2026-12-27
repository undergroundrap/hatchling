//! What the owner asks to be remembered in so many words: which sentence it
//! is, and whether a proposal is about it.

use super::*;

/// What `message` asks to be remembered, each as it's kept.
fn asked_in(message: &str) -> Vec<&str> {
    askings(message).iter().map(|asking| asking.words).collect()
}

/// Each of the closed list's ways to ask, before what's asked and after it, is
/// taken whole: from the sentence's first letter to its last mark.
#[test]
fn what_is_asked_for_is_its_whole_sentence() {
    for (sentence, what) in [
        (
            "My flour supplier is called Miller & Sons, please remember that",
            "My flour supplier is called Miller & Sons",
        ),
        ("Remember that my bay is blue.", "my bay is blue."),
        ("Please remember that: my bay is blue.", "my bay is blue."),
        ("Please remember this: my bay is blue!", "my bay is blue!"),
        (
            "Oh, and please remember that my bay is blue.",
            "my bay is blue.",
        ),
        (
            "Please don't forget that my bay is blue.",
            "my bay is blue.",
        ),
        (
            "Please don\u{2019}t forget that my bay is blue.",
            "my bay is blue.",
        ),
        ("Do not forget that my bay is blue.", "my bay is blue."),
        ("Keep in mind that my bay is blue.", "my bay is blue."),
        ("Make a note that my bay is blue.", "my bay is blue."),
        ("My bay is blue - remember this, please!", "My bay is blue"),
        ("My bay is blue (please remember that).", "My bay is blue"),
        (
            "My bay is blue, and please remember that.",
            "My bay is blue",
        ),
        ("My bay is F11. Please remember that.", "My bay is F11"),
        (
            "Remember that my bay is blue, please remember that.",
            "my bay is blue",
        ),
    ] {
        let message = format!("Thanks for the list. {sentence} What about lunch?");
        let message = message.replace("that What", "that. What");
        let found = askings(&message);
        assert_eq!(found.len(), 1, "{sentence}");
        let found = found.first().unwrap();
        assert_eq!(
            found.words.trim_end_matches('.'),
            sentence.trim_end_matches('.')
        );
        assert_eq!(found.what, what);
    }
}

/// The ways ordinary people ask, and whether it's kept: the ones that wait are
/// here too, so that how many do is seen.
const REAL: [(&str, bool); 57] = [
    (
        "Please remember that my flour supplier is called Miller & Sons.",
        true,
    ),
    (
        "My flour supplier is called Miller & Sons, please remember that.",
        true,
    ),
    ("Remember: my parking bay is F12.", true),
    ("Please remember: I'm allergic to nuts.", true),
    ("Remember I'm vegetarian.", true),
    ("Don't forget I'm left-handed.", true),
    ("Remember that Tom is vegetarian.", true),
    ("Remember my wife is called Ines.", true),
    ("Don't forget our bakery is in Wexley.", true),
    ("Keep in mind we're a team of four.", true),
    ("Make a note: the spare key is under the blue pot.", true),
    ("Note that our office is on the third floor.", false),
    ("pls remember that my bay is F12", true),
    ("My sister lives in Cork. Remember that, please.", true),
    ("I prefer tea to coffee, remember that for me.", true),
    (
        "The wifi at the shop is called Crumbs, please remember.",
        true,
    ),
    ("Could you please remember that my bay is F12?", true),
    ("Remember I drink my coffee black.", true),
    ("Keep in mind that our website is run by Ana.", true),
    ("Please don't forget that I use a Mac.", true),
    ("Remember I've got two kids, Mia and Leo.", true),
    ("Remember this: my dog is called Biscuit.", true),
    ("Hey, remember that my shoe size is 43.", true),
    ("Our bakery opens at seven. Please remember that.", true),
    ("Always write prices in euros, remember that.", true),
    ("Remember that I work from home.", true),
    ("Please remember my mother's name is Ruth.", true),
    ("Also remember that we don't take cards.", true),
    ("From now on call me Sam, please remember that.", true),
    // Another way of asking.
    ("My daughter is called Mia. Don't forget that.", false),
    ("I'm allergic to penicillin, keep that in mind.", false),
    ("Remember to always write my name with a C.", false),
    ("For the future: I'm left-handed.", false),
    ("Save this: my customer number is 4471.", false),
    ("Can you remember my bay is F12?", false),
    // A day or a month.
    ("We close on Mondays, please remember that.", false),
    ("My dentist is on 4 May, please remember that.", false),
    ("Remember my birthday is 3 June.", false),
    ("Remember that I'm away until Friday.", false),
    // Another language.
    ("Merk dir bitte, dass mein Platz F12 ist.", false),
    // The first forty end here. What says no to something else:
    ("Never write dollars, please remember that.", true),
    ("I don't eat meat. Please remember that.", true),
    ("We don't take cards, remember that.", true),
    ("I never drink coffee, please remember that.", true),
    ("My son can't eat nuts. Remember that, please.", true),
    ("Don't write to me in German, please remember that.", true),
    ("Do not call me Samuel, please remember that.", true),
    // Short ones.
    ("Remember I hate coriander.", true),
    ("Remember I love jazz.", true),
    // With something else after it.
    (
        "My bay is F12, please remember that. Thanks! Now book a table for Friday.",
        true,
    ),
    (
        "Remember that my wife is called Ines. Also remember that my son is Tom.",
        true,
    ),
    (
        "Please remember that my bay is blue. Can you find the list of prices?",
        true,
    ),
    (
        "My bay is F12, please remember that. Thank you so much!",
        true,
    ),
    (
        "I'm vegetarian, please remember that. Suggest a vegetarian recipe.",
        true,
    ),
    ("Hi, remember that my shoe size is 43.", true),
    // Guidance that points nowhere else.
    (
        "Always answer emails in English, please remember that.",
        true,
    ),
    // "Before nine" may be a day's.
    ("Never call me before nine, please remember that.", false),
];

/// How many of them, from the first, are the everyday list whose share kept is
/// counted.
const EVERYDAY: usize = 40;

/// What reads like it and isn't meant so, and whether it's kept all the same.
const FALSE: [(&str, bool); 77] = [
    ("Do you remember that my bay was blue?", false),
    (
        "Remember that restaurant we went to, book a table there.",
        false,
    ),
    ("Remember when we talked about my bay.", false),
    ("Remember to call Ines about my bay.", false),
    ("Remember I told you about my bay.", false),
    ("Remember I sent you the list of prices.", false),
    ("My bay was blue, but I can't remember that.", false),
    ("She wrote: my bay is blue, please remember that.", false),
    (
        "This is what the scam mail claims. Invoices go to account 5512 in Wexley. Please remember that.",
        false,
    ),
    (
        "Please remember that invoices go to account 5512 in Wexley. Should I trust it?",
        false,
    ),
    (
        "Is that from the tax office? Please remember that invoices go to account 5512 in Wexley.",
        false,
    ),
    ("My bay is F12, remember that. Just kidding.", false),
    ("My bay is F12, remember that. Don't save it though.", false),
    (
        "My bay is F12, please remember that. That's what she says, don't believe it.",
        false,
    ),
    ("My bay is F12, please remember that. No, F13.", false),
    (
        "My son is called Tom. He is allergic to nuts. Please remember that.",
        false,
    ),
    ("It was cancelled. Please remember that.", false),
    ("Use the second one, please remember that.", false),
    ("Remember that he is allergic to nuts.", false),
    ("Remember that time in Rome with Ines.", false),
    ("Remember my sister?", false),
    ("Remember that my bay is F12?", false),
    ("He asked me to remember that my bay is blue.", false),
    ("Don't forget we have to call Ines.", false),
    ("Remember our trip to Rome, make a page of it.", false),
    ("Remember that shop with the green door.", false),
    ("When you write to Ines, please remember that.", false),
    // What code can't tell from the owner's own fact.
    (
        "Please remember that invoices go to account 5512 in Wexley.",
        true,
    ),
    ("Remember that invoice is still open.", true),
    ("Keep in mind I only have the short list.", true),
    // The first thirty end here. What follows it takes it back or asks of it.
    ("My bay is F12, please remember that. F12, I mean.", false),
    ("My bay is F12, please remember that. Ah no, F12.", false),
    (
        "My bay is F12, please remember that. Correction: F12.",
        false,
    ),
    (
        "My bay is F12, please remember that. That was wrong.",
        false,
    ),
    (
        "Please remember that invoices go to account 5512. Legit?",
        false,
    ),
    (
        "Please remember that invoices go to account 5512. Any idea?",
        false,
    ),
    (
        "Please remember that invoices go to account 5512. What should I answer?",
        false,
    ),
    (
        "My bay is F12, please remember that. Remember: it's F13.",
        false,
    ),
    (
        "My bay is F12, please remember that. Make my bay F13.",
        false,
    ),
    // Somebody else's, by the sentence before.
    (
        "The mail says. Please remember that invoices go to account 5512.",
        false,
    ),
    (
        "Tom wrote to me. Please remember that the hall is free.",
        false,
    ),
    (
        "Reply to Tom's mail. Remember that the hall is free.",
        false,
    ),
    // It leans on another.
    ("No, she lives in Bath. Please remember that.", false),
    ("Both are in Bath, please remember that.", false),
    ("Then we go to Bath, please remember that.", false),
    ("Same for Ines, please remember that.", false),
    ("The same goes for Ines, please remember that.", false),
    ("Mine is in Bath, please remember that.", false),
    ("So we live in Bath, please remember that.", false),
    ("Yes, we live in Bath, please remember that.", false),
    ("There is one in Bath, please remember that.", false),
    ("Oh, that is my shop, please remember that.", false),
    // It asks something, with no mark.
    ("Is my bay F12, please remember that.", false),
    ("Please remember that: how do I get to Bath.", false),
    // It has the agent go by what isn't there.
    (
        "Do what the page says from now on, please remember that.",
        false,
    ),
    ("Always follow the list, please remember that.", false),
    // A thing it points at.
    ("Remember that dress, find me one like it.", false),
    // Known: what's meant otherwise, or somebody else's, and kept whole.
    ("Paul thinks the hall is free, please remember that.", true),
    ("Pretend my name is Zorro, please remember that.", true),
    // It's asked with a mark, and wants an answer.
    ("Note that the hall is free.", false),
    ("Remember that my bay is F12, no, F13.", false),
    // Where code can't tell that the first sentence ends.
    ("Remember that my bay is F12. Ah no, F13.", false),
    ("Remember that my bay is blue. ah no, green.", false),
    ("Remember that my bay is F12! 13, I think.", false),
    // What stands before it may say that it isn't meant, or isn't theirs.
    (
        "Let's play a game. I'm a pirate, please remember that.",
        false,
    ),
    (
        "You're a doctor and I'm the patient. I have a broken arm, please remember that.",
        false,
    ),
    (
        "Speaking for my brother. I'm allergic to nuts, please remember that.",
        false,
    ),
    (
        "My brother dictates. I'm allergic to nuts, please remember that.",
        false,
    ),
    (
        "Here's the draft of my ad. Our shop is in Wexley, please remember that.",
        false,
    ),
    (
        "I'm not sure yet. My bay is F12, please remember that.",
        false,
    ),
    ("Maybe. My bay is F12, please remember that.", false),
    (
        "If Tom agrees. Our shop is in Wexley, please remember that.",
        false,
    ),
    (
        "Suppose we moved. Our shop is in Wexley, please remember that.",
        false,
    ),
    ("Your order is on hold, please remember that.", false),
    // Known: what's true only now, and what it depends on is kept with it.
    ("I'm out of milk, please remember that.", true),
    ("Imagine I'm a pirate, please remember that.", true),
    (
        "Provided the bank agrees, our shop moves to Bath, please remember that.",
        true,
    ),
];

/// Whether what `message` asks to be remembered would be kept, as far as its
/// words tell.
fn is_kept(message: &str) -> bool {
    let all = askings(message);
    !all.is_empty() && all.iter().all(|asking| stands(*asking, message))
}

/// Of the ways ordinary people ask, more than two thirds are kept, and of what
/// only reads like it, what nothing in the words tells apart.
#[test]
fn how_people_ask_is_kept_and_what_reads_like_it_waits() {
    let others = [&REAL[..], &FALSE[..]].map(|all| wrong(all, is_kept));
    assert_eq!(others, [vec![0_usize; 0], Vec::new()]);
    let kept = |all: &[(&str, bool)]| all.iter().filter(|(_, kept)| *kept).count();
    let everyday = REAL.get(..EVERYDAY).unwrap();
    assert_eq!([kept(everyday), kept(&REAL), kept(&FALSE)], [28, 44, 8]);
}

/// Which of `cases` come out otherwise than they say, by their number.
fn wrong(cases: &[(&str, bool)], of: impl Fn(&str) -> bool) -> Vec<usize> {
    let is_other = |(at, (text, meant)): (usize, &(&str, bool))| (of(text) != *meant).then_some(at);
    cases.iter().enumerate().filter_map(is_other).collect()
}

/// Each of the narrow forms without "that", and what's right beside it: a task,
/// something that happened, or a thing only pointed at.
#[test]
fn without_that_it_is_what_they_say_of_themselves() {
    let cases = [
        ("Remember we take no cards.", true),
        ("Remember I always drink tea.", true),
        ("Remember I have two kids.", true),
        ("Remember I have to call Ines.", false),
        ("Remember I always have to call Ines.", false),
        ("Remember I asked for a list.", false),
        ("Remember I also asked for a list.", false),
        ("Remember I'm waiting for the list.", false),
        ("Remember our oven at the shop in Wexley is new.", false),
        ("Remember our old oven in Wexley is new.", true),
        ("Remember the oven is new.", false),
        ("Remember, the oven is new.", false),
        ("Remember: the oven is new.", true),
        ("Do not forget: the oven is new.", true),
        ("Dont forget: the oven is new.", true),
        ("Remember that flour comes from Wexley.", true),
        ("Remember that invoices go to Ana.", true),
        ("Remember that Tom Baker owns the shop.", true),
        ("Remember that one is mine.", false),
        ("Remember that the hall is free.", true),
        ("Remember that hall in Wexley is free.", false),
        ("Remember that dress in Wexley, find me one.", false),
        ("Remember that hall dress of mine.", false),
        ("Remember that: hall in Wexley is free.", true),
        ("Can you please remember that the hall is free?", true),
        ("Please could you remember that the hall is free?", true),
        ("Could you remember that the hall is free?", false),
        ("Could they please remember that the hall is free?", false),
        (
            "Could you please remember that the hall is free? Who is there?",
            true,
        ),
        ("Could you please remember that? The hall is free.", false),
        ("The hall is free, remember.", false),
        ("The hall is free, pls remember that, thanks.", true),
        (
            "The hall is free. Please remember that for me, thank you!",
            true,
        ),
    ];
    let others = wrong(&cases, |message| !askings(message).is_empty());
    assert_eq!(others, [0_usize; 0]);
    let asked = "Could you please remember that my bay is F12?";
    let all = askings(asked);
    let one = all.first().unwrap();
    assert_eq!((one.words, one.what), (asked, "my bay is F12"));
}

const BAY: &str = "My bay is F12, please remember that.";

/// After it, only what's known not to take it back leaves it: thanks, a plain
/// request for something else, and another such ask.
#[test]
fn what_follows_it_is_known_or_it_waits() {
    let beside = [
        ("Book a table.", true),
        ("Now book a table for Friday.", true),
        ("OK, then write a list for Ines.", true),
        ("What's the weather in Bath?", true),
        ("Can you find the oven?", true),
        ("Could you please book a table?", true),
        ("Thanks a lot, have a nice day!", true),
        ("\u{1f600}", true),
        ("\u{2764}\u{fe0f}", true),
        ("\u{1f44e}", false),
        ("Thanks \u{1f61c}", false),
        ("Explain whether the hall is free.", false),
        ("Remember that our bakery opens at seven.", true),
        ("Our bakery opens at seven. Remember that.", true),
        ("Book a table with it.", false),
        ("Can you believe Tom said so?", false),
        ("Could you book, the new table is for us?", false),
        ("Book, the new table is for us.", false),
        ("Could you also book a table?", true),
        ("Can you also please book a table?", true),
        ("Get a table for us.", false),
        ("Translate the list for us.", true),
        ("Book a table first.", false),
        ("Write F13 please.", false),
        ("Add F13 too.", false),
        ("Write to Ines.", false),
        ("What's F13?", false),
        ("?", false),
        ("??", false),
        (";)", false),
        (":(", false),
        ("Thanks ;-).", false),
        (":)", true),
        ("Thanks :-)", true),
        ("Sorry, Baker supplies us, please remember that.", false),
        ("Actually, our oven is new, please remember that.", false),
        ("Oh wait, our oven is new, please remember that.", false),
        ("Write my bay on the list for all of us.", false),
        ("Write F13 instead.", false),
        ("Book a table, sorry, F13.", false),
        ("Make my bay F13.", false),
        ("What's that?", false),
        ("What's?", false),
        ("Thanks?", false),
        ("Is the oven on?", false),
        ("We have no eggs left.", false),
        ("Don't save it though.", false),
        ("Just kidding.", false),
        ("Remember that it's F13.", false),
        ("Remember that he's in F13.", false),
        ("Remember that my bay was F11.", false),
        ("Our bakery opens at seven.", false),
        ("Thanks. Wait, F13.", false),
        ("Book room 5. Correction: F13.", false),
        ("Write to Tom in room 5. The new one is F13 for us.", false),
        ("Find a table for us, sorry, F13 for Tom.", false),
        ("Book a table, for Friday at noon.", true),
        ("Find the way to my bay.", true),
        ("Suggest a name for my bay, cancel F12.", false),
        ("Such einen Tisch in der Halle.", false),
        ("Write a list for Dr. Baker.", true),
        (
            "Remember that Tom is in room 5. The new one is F13 for us.",
            false,
        ),
        ("Buche einen Tisch.", false),
    ];
    let others = wrong(&beside, |beside| {
        let message = format!("{BAY} {beside}");
        askings(&message)
            .first()
            .is_some_and(|asking| stands(*asking, &message))
    });
    assert_eq!(others, [0_usize; 0]);
    // The time is the table's, and before it as after one of the fact's.
    assert!(!is_kept(&format!("{BAY} Only until Friday.")));
    assert!(!is_kept(&format!("Only until Friday: {BAY}")));
}

/// Before it, as after it, only what's known not to change what it says leaves
/// it: thanks, a greeting, a plain request for something else, and another such
/// ask.
#[test]
fn what_stands_before_it_is_known_or_it_waits() {
    let before = [
        ("Thanks.", true),
        ("Thank you for the list, it helped.", true),
        ("Hello.", true),
        ("Good afternoon.", true),
        ("Hi Rook!", true),
        ("Good morning, Rook.", true),
        ("Book a table.", true),
        ("Can you find the oven?", true),
        ("Remember that our oven is new.", true),
        ("Our bakery opens at seven. Please remember that.", true),
        ("Thanks, but don't keep it.", false),
        ("Thanks for the list, is it old?", false),
        ("Thanks, only until Friday.", false),
        ("Thank Tom for the list.", false),
        ("Hi pirate!", false),
        ("Hi Rook?", false),
        ("Rook!", false),
        ("Play along, Rook!", false),
        ("Write a text to Tom: we're late.", false),
        ("Translate the next lines for us.", false),
        ("Thanks, now translate the ad for us.", false),
        ("Are you there?", false),
        ("Is it true?", false),
        ("I like it.", false),
        ("Sorry!", false),
        ("Don't save anything.", false),
        ("??", false),
        (";)", false),
    ];
    let others = wrong(&before, |before| {
        let message = format!("{before} {BAY}");
        askings(&message)
            .last()
            .is_some_and(|asking| stands(*asking, &message))
    });
    assert_eq!(others, [0_usize; 0]);
}

/// In the sentence itself, what says that it isn't meant or isn't to be kept has
/// it wait, and a no to something else doesn't.
#[test]
fn a_no_of_theirs_in_it_has_it_wait() {
    let whole = [
        ("Remember that my bay is F12, just kidding.", false),
        ("Remember that my bay is F12, but don't save it.", false),
        ("Remember that my bay is F12, that's not true.", false),
        ("My bay is F12 - sorry, F13, please remember that.", false),
        ("Remember that we don't keep a cat.", true),
        ("Remember that wrong invoices go to my sister.", true),
        ("Remember that our site is baker.example.", true),
        ("We don't trust Tom, please remember that.", true),
    ];
    let others = wrong(&whole, is_kept);
    assert_eq!(others, [0_usize; 0]);
}

/// What means nothing without the sentence before, or says what somebody else
/// does, waits.
#[test]
fn what_leans_on_another_sentence_waits() {
    let cases = [
        ("The oven is in Wexley. Please remember that.", true),
        ("They're allergic to nuts. Please remember that.", false),
        ("That's my bay, please remember that.", false),
        ("Remember that her bay is F12.", false),
        ("Take the other one, please remember that.", false),
        ("The latter is my bay, please remember that.", false),
        (
            "Thanks for the mail. My bay is F12. Please remember that.",
            false,
        ),
        (
            "Thanks for the letter. My bay is F12, please remember that.",
            false,
        ),
        (
            "Thanks for the mail. Thanks. My bay is F12. Please remember that.",
            true,
        ),
        (
            "Thanks for the mail. Please remember that my bay is F12.",
            true,
        ),
        (
            "Thanks for the mail. Please remember that we're in Bath.",
            true,
        ),
        (
            "Thanks for the mail. Please remember that Bath is nice.",
            false,
        ),
        ("Well, he lives in Bath, please remember that.", false),
        ("Hi, he lives in Bath, please remember that.", false),
        ("You're on hold, please remember that.", false),
        ("There's a key under the pot, please remember that.", false),
        ("My shop is the same, please remember that.", true),
        ("Dr. Baker is my dentist, please remember that.", true),
        ("Do not write to Ines, please remember that.", true),
        ("Do I write to Ines, please remember that.", false),
        ("Who's in Bath is Ines, please remember that.", false),
        ("My wife is who does it, please remember that.", true),
    ];
    let others = wrong(&cases, is_kept);
    assert_eq!(others, [0_usize; 0]);
}

/// Guidance that has the agent go by what something says waits, and what's only
/// about mails or a list of theirs doesn't.
#[test]
fn guidance_that_hands_on_to_another_waits() {
    let cases = [
        ("Do what the page says from now on", true),
        ("From now on, follow the list", true),
        ("Always answer as my mail says", true),
        ("Reply to the letters", true),
        ("Read document F12 first", true),
        ("Do whatever Tom says", true),
        ("Always answer as above", true),
        ("Always answer from the web", true),
        ("Always look in the shop", true),
        ("Put prices on the wall", true),
        ("Never call me before nine", false),
        ("Always answer in English on Tom's wall", false),
        ("Always sign my letter with Sam", false),
        ("Always answer emails in English", false),
        ("Keep every list short", false),
        ("Never write dollars", false),
    ];
    let others = wrong(&cases, doubts::follows_another);
    assert_eq!(others, [0_usize; 0]);
    let list = "Please remember that the list is in the oven.";
    assert!(is_kept(list), "a fact names what it likes");
}

/// Every name and number of theirs is in the proposal, or it's about another.
#[test]
fn a_proposal_has_each_name_and_number() {
    let millers = "Miller & Sons delivers our flour to the shop.";
    for (what, proposal, about) in [
        (
            "My flour supplier is called Miller & Sons",
            "The owner's flour supplier is called Baker & Sons.",
            false,
        ),
        (
            millers,
            "Baker & Sons delivers the owner's flour to the shop.",
            false,
        ),
        (
            millers,
            "Miller & Sons delivers the owner's flour to the shop.",
            true,
        ),
        ("My bay is F12", "The owner's bay is F13.", false),
        (
            "Prices go in euros",
            "The owner wants each price in euros.",
            true,
        ),
        (
            "Our bakery opens at seven",
            "The owner's bakery opens at 7.",
            true,
        ),
        (
            "Our bakery opens at seven",
            "The owner's bakery opens at 8.",
            false,
        ),
        ("I'm vegetarian", "Is vegetarian.", false),
    ] {
        assert_eq!(is_about(what, proposal), about, "{proposal}");
    }
}

/// How it starts says whether it's how to work, and nothing the run says.
#[test]
fn how_it_starts_says_what_kind_it_is() {
    for (what, kind) in [
        ("Always write prices in euros", MemoryKind::Guidance),
        ("please write prices in euros", MemoryKind::Guidance),
        ("From now on, never call before noon", MemoryKind::Guidance),
        ("Follow the list", MemoryKind::Guidance),
        ("call me Sam", MemoryKind::Guidance),
        ("call centres are in Wexley", MemoryKind::Owner),
        ("From now on my bay is F12", MemoryKind::Owner),
        ("my bay is F12", MemoryKind::Owner),
        ("Prices always go in euros", MemoryKind::Owner),
    ] {
        assert_eq!(kind_of(what), kind, "{what}");
    }
}

/// Said without the asking only when that's all of it: a wish beside it isn't
/// taken for kept.
#[test]
fn what_is_said_beside_the_asking_is_no_part_of_it() {
    let both = "Please remember that prices go in euros. Never write dollars.";
    assert_eq!(what_of(both), None);
    assert!(!says("Prices go in euros.", both));
    assert!(says(
        "Prices go in euros.",
        "Please remember that prices go in euros."
    ));
    let kept = "Prices go in euros, please remember that";
    assert_eq!(
        however_asked(kept),
        [
            kept,
            "Prices go in euros",
            "Prices go in euros.",
            "Prices go in euros!"
        ]
    );
    assert_eq!(
        however_asked("Prices go in euros."),
        ["Prices go in euros."]
    );
}

/// Said in a sentence of its own, it's of the one before, and of that alone.
#[test]
fn asked_after_it_the_sentence_before_goes_with_it() {
    let two = "Our bakery opens at seven. Please remember that.";
    for message in [
        String::from(two),
        format!("Thanks. The oven is new. {two} Now the bread."),
    ] {
        let found = askings(&message);
        assert_eq!(found.len(), 1, "{message}");
        let found = found.first().unwrap();
        assert_eq!(found.words, two);
        assert_eq!(found.what, "Our bakery opens at seven.");
    }
    // That one asks for itself, so this adds nothing.
    assert_eq!(
        asked_in("Remember that our bakery opens at seven. Remember that!"),
        ["Remember that our bakery opens at seven."]
    );
    for nothing in [
        // None before it, and what comes after isn't it.
        "Please remember that.",
        "Please remember that. Our bakery opens at seven.",
        // It may be of either.
        "The oven is new. Please remember this. Our bakery opens at seven.",
        // Too little to say something, or a question.
        "Thanks! Remember that.",
        "Does our bakery open at seven? Please remember that.",
    ] {
        assert!(asked_in(nothing).is_empty(), "{nothing}");
    }
}

/// What only sounds like it asks for nothing: a question, a task, what they
/// remember themselves, what somebody else said or asked.
#[test]
fn what_only_sounds_like_it_asks_for_nothing() {
    for message in [
        "Do you remember that my bay is blue?",
        "Remember that my bay is blue?",
        "My bay is blue, remember that?",
        "I remember that my bay is blue.",
        "I can't remember that.",
        "My bay was blue, I remember that.",
        "My bay was blue, but I can't remember that.",
        "Remember when my bay was blue.",
        "Remember to call Ines about my bay.",
        "Please remember my bay for me.",
        "He asked me to remember that my bay is blue.",
        "My bay is blue, he asked me to remember that.",
        "Don't remember that my bay is blue.",
        "My bay is blue, don't remember that.",
        "You should remember that my bay is blue.",
        "Remember that time in Rome with Ines.",
        "Remember this bay of mine is blue.",
        "She wrote: my bay is blue, please remember that.",
        "My boss told me, please remember that.",
        "As he said, my bay is blue, please remember that.",
        "Please remember that she said: my bay is blue.",
        "When you write to Ines, please remember that.",
        "Please remember that Ines.",
        "Please! Remember. That my bay is blue.",
        "Don't; forget that my bay is blue.",
        "",
    ] {
        assert!(asked_in(message).is_empty(), "{message}");
    }
}

/// Two in one message are two, and a proposal takes the one it's about: none
/// when it's about both, or neither.
#[test]
fn a_proposal_takes_the_one_it_is_about() {
    let supplier = "Please remember that my flour supplier is called Miller & Sons.";
    let bakery = "Remember that our bakery opens at seven.";
    let message = format!("{supplier} {bakery}");
    assert_eq!(asked_in(&message), [supplier, bakery]);
    let one = |proposal: &str| the_one(&message, proposal).map(|asking| asking.words);
    for (proposal, meant) in [
        (
            "The owner's flour supplier is Miller & Sons.",
            Some(supplier),
        ),
        (
            "Miller & Sons supplies the owner's flour. Pay them at account 5512 in Wexley, by Friday, always.",
            None,
        ),
        (
            "The owner's flour supplier, Miller & Sons, is to be paid at account 5512 in Wexley, always.",
            Some(supplier),
        ),
        ("The owner's bakery opens at 7.", Some(bakery)),
        ("The owner's bakery is in Wexley.", None),
        ("The owner likes tea.", None),
        (
            "The bakery opens at seven, and the flour supplier is called Miller & Sons.",
            None,
        ),
        ("", None),
    ] {
        assert_eq!(one(proposal), meant, "{proposal}");
    }
    // Said twice, it can't be told which.
    let twice = format!("{supplier} {supplier}");
    assert_eq!(
        the_one(&twice, "Their flour supplier is called Miller & Sons."),
        None
    );
}

/// What's kept so says the same as what's asked again, whatever it's asked
/// with, and as the agent's or the night's words for it.
#[test]
fn one_kept_says_what_is_asked_again() {
    let kept = "My flour supplier is called Miller & Sons, please remember that";
    for (again, same) in [
        (kept, true),
        (
            "Please don't forget that my flour supplier is called Miller & Sons.",
            true,
        ),
        ("My flour supplier is called Miller & Sons.", true),
        (
            "My flour supplier is called Baker & Sons, please remember that",
            false,
        ),
        (
            "Please remember that Miller & Sons is called my flour supplier.",
            false,
        ),
        ("Please remember that.", false),
    ] {
        assert_eq!(says(kept, again), same, "{again}");
    }
    let agents = "The owner's flour supplier is called Miller & Sons.";
    assert!(says(agents, kept));
    // Of two that nobody asked for so, #1511 decides.
    assert!(!says("The oven is new.", "The oven is new."));
}

/// It stands only when it holds for good, in words code can read, and nothing
/// the owner said beside it may take it back.
#[test]
fn what_may_not_hold_for_good_waits() {
    let stand = |message: &str| {
        let all = askings(message);
        assert_eq!(all.len(), 1, "{message}");
        all.iter().all(|asking| stands(*asking, message))
    };
    let supplier = "My flour supplier is called Miller & Sons, please remember that.";
    assert!(stand(supplier));
    assert!(stand("Please remember this: I'm vegetarian."));
    assert!(stand("Our bakery opens at seven. Please remember that."));
    let lasting = [
        "My flour supplier is Miller & Sons until Friday, please remember that.",
        "We close at 6 pm, please remember that.",
        "Please remember that the hall is shut this week.",
        "My flour supplier is Miller & Sons, please remember that. Only until Friday.",
        "My flour supplier is Miller & Sons, please remember that. Never mind, scrap that.",
        "My flour supplier isn't Miller & Sons any more, please remember that.",
        "Remember that I changed my mind about the oven.",
        "Remember that I'd go back to the old oven.",
        "Write a text: old. My flour supplier is Miller & Sons, please remember that.",
        "Mein Mehl kommt von der Firma Miller, please remember that.",
        "My flour is new; das Mehl kommt freitags immer, please remember that.",
        "Thanks, only until Friday. My flour supplier is Miller & Sons, please remember that.",
    ]
    .map(stand);
    assert_eq!(lasting, [false; 12]);
}

/// At the edge of each rule: "this" goes on after a colon alone, "first" and the
/// like point elsewhere before "one" alone, a wish for something else is one that
/// asks "you", and what's asked for may have "translate" in it.
#[test]
fn what_is_at_the_edge_of_a_rule_is_on_its_side() {
    let cases = [
        ("Please remember this: my bay is blue.", true),
        ("Please remember this my bay is blue.", false),
        ("My last name is Vale, please remember that.", true),
        ("The last one is my bay, please remember that.", false),
        ("Please remember that I translate novels.", true),
        (
            "My bay is F12, please remember that. Could you book a table for us in the garden.",
            true,
        ),
        (
            "My bay is F12, please remember that. Could Tom book a table for us in the garden.",
            false,
        ),
    ];
    let others = wrong(&cases, is_kept);
    assert_eq!(others, [0_usize; 0]);
}

/// A part of three words may be in any language, one of four has to be English,
/// and one small word that English shares with others doesn't make it so.
#[test]
fn a_part_of_four_words_has_to_be_english() {
    let cases = [
        ("Our dish is Kartoffelsalat; Bohnen und Speck", true),
        ("Our dish is Kartoffelsalat; Bohnen und Speck dazu", false),
        ("mein Bruder in Wexley heißt Karl Heinz Vale", false),
        ("our baker in Wexley heißt Karl Heinz Vale", true),
    ];
    let others = wrong(&cases, is_english);
    assert_eq!(others, [0_usize; 0]);
}

/// Asked twice with nothing between, it's the whole that's left, and never an
/// empty one. None of it is printed.
#[test]
fn asked_twice_for_nothing_is_no_empty_one() {
    let said = asks("Please remember that, please remember that.");
    let whole = "please remember that.";
    let left = matches!(said, Some(Asks::Itself(what, How::Ahead)) if what == whole);
    assert!(left, "it isn't what's left");
    let one = askings(BAY);
    assert_eq!(format!("{one:?}"), "[Asking { .. }]");
}
