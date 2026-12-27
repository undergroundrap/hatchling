use super::*;

/// Holds `of` to what's said of each pair, by its place in the list: no words
/// in what a failure shows.
fn holds(pairs: &[(&str, &str, bool)], of: impl Fn(&str, &str) -> bool) {
    let wrong: Vec<usize> = (0..)
        .zip(pairs)
        .filter(|(_, (one, other, is))| of(one, other) != *is)
        .map(|(at, _)| at)
        .collect();
    assert!(wrong.is_empty(), "pairs {wrong:?}");
}

/// Holds `of` to each pair, either way round.
fn holds_both_ways(pairs: &[(&str, &str, bool)], of: impl Fn(&str, &str) -> bool) {
    holds(pairs, |one, other| {
        assert_eq!(of(one, other), of(other, one), "either way");
        of(one, other)
    });
}

/// How it begins, "please" and "the" say nothing of a wish.
#[test]
fn the_same_words_in_the_same_order_are_one_wish() {
    let celsius = "Always give temperatures in Celsius.";
    let pairs = [
        (
            "From today on, always give me temperatures in Celsius.",
            celsius,
            true,
        ),
        ("Please give the temperature in Celsius!", celsius, true),
        (
            "Going forward, I want you to give me temperatures in Celsius, please.",
            celsius,
            true,
        ),
        (
            "I\u{2019}d like you to answer in German from now on.",
            "Always answer in German.",
            true,
        ),
        ("Never use tables.", "Please don't use tables.", true),
        ("Do not use tables.", "Never use a table.", true),
        (
            "Use six bullets at most.",
            "Always use 6 bullets at most.",
            true,
        ),
        (
            "Translate mails for me.",
            "Always translate the mails.",
            true,
        ),
        // Something else.
        ("Give temperatures in Fahrenheit.", celsius, false),
        ("Give them in Celsius.", celsius, false),
        (
            "Always write times, not dates.",
            "Always write prices, not dates.",
            false,
        ),
        ("From now on.", "Always, please.", false),
        ("Call me Ana.", "Call Ana.", false),
    ];
    holds_both_ways(&pairs, same);
}

/// "The owner" is who says the wish only in what the agent writes. A user never
/// is: the owner may have some.
#[test]
fn who_speaks_is_the_owner_in_what_the_agent_writes() {
    let to_me = "Always write to me in German.";
    let to_owner = "Write to the owner in German.";
    let pairs = [
        (to_owner, to_me, true),
        (
            "The owner would like you to always answer in German.",
            "I'd like you to answer in German from now on.",
            true,
        ),
        ("Call the owner Ana.", "From now on call me Ana.", true),
        (
            "Keep the owner's mails short.",
            "Keep my mails short.",
            true,
        ),
        // Theirs is about another.
        (to_owner, "Always write to the owner in German.", false),
        (
            "Write error messages for the user in German.",
            "Write error messages for me in German.",
            false,
        ),
    ];
    holds(&pairs, same_by_agent);
    assert!(!same(to_owner, to_me), "both are theirs");
}

/// A quote mark may stand by itself. A word is cut by its "s" only when it's
/// long enough and doesn't end in two. "I" is "me", and "the owner's" is "my"
/// only in what the agent writes.
#[test]
fn small_words_and_marks_that_stand_alone_are_read_right() {
    let pairs = [
        (
            "Always put \" notes \" at the end.",
            "Always put \" note \" at the end.",
            false,
        ),
        ("Always check its price.", "Always check it price.", false),
        ("Never order glass.", "Never order glas.", false),
        ("Always check prices.", "Always check the price.", true),
    ];
    holds_both_ways(&pairs, same);
    let by_agent = [
        (
            "Ask when the owner leaves.",
            "Always ask when I leave.",
            true,
        ),
        // Theirs is about another who owns something.
        (
            "Keep the owner's mails short.",
            "Always keep the owner's mails short.",
            false,
        ),
    ];
    holds(&by_agent, same_by_agent);
}

/// One that corrects another isn't the same: how a name is written, and a word
/// that's named, is what they're about.
#[test]
fn a_correction_is_no_repeat() {
    let pairs = [
        (
            "Always write my last name as Robert.",
            "Always write my last name as Roberts.",
            false,
        ),
        ("Call me Alexi.", "Call me Alexis.", false),
        (
            "Always write internet.",
            "From now on write Internet.",
            false,
        ),
        (
            "Give temperatures in celsius.",
            "Give temperatures in Celsius.",
            false,
        ),
        (
            "Write The Hague, not Hague.",
            "Write Hague, not The Hague.",
            false,
        ),
        ("Write the Hague.", "Write Hague.", false),
        ("Call my band Team A.", "Call my band Team.", false),
        ("Never say going forward.", "Never say always.", false),
        // They may write of another who's the owner of something.
        (
            "The owner wants you to answer in German.",
            "Answer in German.",
            false,
        ),
        ("Never say please.", "Never say always.", false),
        ("Never play Always at night.", "Never play at night.", false),
        (
            "Write error messages for the user in German.",
            "Write error messages for me in German.",
            false,
        ),
        ("Always say table there.", "Always say tables there.", false),
        ("Write six in words.", "Write 6 in words.", false),
        // A sentence's first capital may hide it.
        (
            "Roberts is never my brother.",
            "Robert is never my brother.",
            false,
        ),
        // What stands in quote marks is named.
        ("Write it with 'please'.", "Write it with 'Please'.", false),
        (
            "Never end mails 'I am always yours'.",
            "Never end mails 'I am yours'.",
            false,
        ),
        (
            "Never write 'all tables here'.",
            "Never write 'all table here'.",
            false,
        ),
        (
            "Write \u{201c}tables\u{201d} in German.",
            "Write \u{201c}table\u{201d} in German.",
            false,
        ),
        // Names are typed in small letters too.
        ("always call me alexi", "from now on call me alexis", false),
        (
            "from now on my name is robert",
            "from now on my name is roberts",
            false,
        ),
        ("my name's robert", "my name's roberts", false),
        ("spell my name robert", "spell my name roberts", false),
        ("use the name robert", "use the name roberts", false),
        // The same name is.
        ("Please call me Alexis.", "Call me Alexis.", true),
    ];
    holds_both_ways(&pairs, same);
}

/// What turns a wish stays in its place, and so does every other word.
#[test]
fn what_turns_a_wish_is_part_of_it() {
    let pairs = [
        ("Write the sign.", "Never write the sign.", false),
        (
            "Write prices with the sign, not the word.",
            "Write prices with the word, not the sign.",
            false,
        ),
        (
            "Convert euros to dollars.",
            "Convert dollars to euros.",
            false,
        ),
        ("Answer in German.", "Don't always answer in German.", false),
        (
            "Don't always answer in German.",
            "Don't answer in German.",
            false,
        ),
        ("Only use tables.", "Use tables.", false),
        ("Use tables without lines.", "Use tables with lines.", false),
        ("Stop using tables.", "Use tables.", false),
        ("No, tables please.", "No tables please.", false),
        (
            "Answer in German when I write German.",
            "Answer in German.",
            false,
        ),
        // Where the one stands who speaks says something.
        ("When I want you to, answer.", "When, answer.", false),
    ];
    holds(&pairs, same);
}

/// How something is written may be what a wish is about.
#[test]
fn how_a_word_is_written_is_part_of_it() {
    let pairs = [
        ("Write my name as OCEAN.", "Write my name as Ocean.", false),
        ("Write Ocean, not ocean.", "Write ocean, not Ocean.", false),
        ("Always write iPhone.", "Always write iphone.", false),
        (
            "Write Ocean, not ocean.",
            "Always write Ocean, not ocean.",
            true,
        ),
        ("Use table, not tables.", "Use tables, not table.", false),
        ("Write prices as \u{20ac}40.", "Write prices as $40.", false),
        ("Write prices as 40.50.", "Write prices as 40,50.", false),
        ("Write times as 20:30.", "Write times as 20.30.", false),
        ("Answer in C++.", "Answer in C.", false),
        (
            "Write halves as .5 always.",
            "Write halves as 5 always.",
            false,
        ),
        ("Use ; and nothing else.", "Use . and nothing else.", false),
        // The same letters are the same, whatever is in them.
        ("Write Ocean, not ocean.", " Write Ocean, not ocean. ", true),
    ];
    holds(&pairs, same);
}

/// In another language a word left out here may say something: only the same
/// letters are the same.
#[test]
fn in_another_language_only_the_same_letters_are() {
    let german = "Bitte immer auf Deutsch antworten.";
    let pairs = [
        (german, german, true),
        (german, "bitte immer auf Deutsch antworten", false),
    ];
    holds(&pairs, same);
    // In what may be one, a word more may turn it.
    let pairs = [
        ("Keine Emojis in Mails.", "Always emojis in mails.", false),
        ("Emojis in mails.", "Always emojis in mails.", true),
        ("Preise nie auf Deutsch.", "Preise auf Deutsch.", false),
    ];
    holds(&pairs, says_alone);
    let wish = "Keine Emojis in Mails.";
    assert!(!is_all_in(wish, "Emojis in mails.", &[wish.to_owned()]));
}

/// Whether `kept` says all of `wish`, which is all the owner said.
fn says_alone(kept: &str, wish: &str) -> bool {
    is_in_its_words(kept, wish, &[wish.to_owned()])
}

/// What the agent kept in its own words says all of a wish when it has each word
/// that says something, and turns the same ones.
#[test]
fn what_has_all_of_a_wish_says_it() {
    let pairs = [
        (
            "Temperatures: always Celsius, by default.",
            "From today on, always give me temperatures in Celsius.",
            true,
        ),
        (
            "The owner wants prices written with the euro sign, never the word.",
            "Write prices with the euro sign, not the word.",
            true,
        ),
        (
            "The owner doesn't want any tables.",
            "No tables, please.",
            true,
        ),
        (
            "The owner wants their prices shown in euros.",
            "Give my prices in euros.",
            true,
        ),
        // Less than the wish.
        (
            "Write prices in euros.",
            "Write prices without decimals.",
            false,
        ),
        (
            "Answer in German.",
            "Answer in German when I write German.",
            false,
        ),
        ("Give times.", "Give times in s.", false),
        ("Give prices.", "Give prices as \u{20ac}40.", false),
        // It turns something else, or something more.
        (
            "Write prices with the euro word, not the sign.",
            "Write prices with the euro sign, not the word.",
            false,
        ),
        ("The owner wants no tables.", "No, tables please.", false),
        ("Never write the sign.", "Write the sign.", false),
        ("Write the sign.", "Never write the sign.", false),
        (
            "Answer in German when the owner is at work.",
            "Answer in German.",
            false,
        ),
        // It's over some day.
        (
            "Write prices in euros in December.",
            "Write prices in euros.",
            false,
        ),
        // Nothing is said.
        (
            "Write prices in euros.",
            "Always, please, from now on.",
            false,
        ),
        // What an apostrophe leaves isn't a word that has to be there.
        ("Write prices in euros.", "I'd like prices in euros.", true),
        // Of another owner, or a name that ends otherwise.
        (
            "Write the owner's mails in German.",
            "Write mails to the owner in German.",
            false,
        ),
        (
            "Write the name as Robert.",
            "Write the name as Roberts.",
            false,
        ),
        (
            "Give temperatures in Celsius.",
            "Temperatures in celsius.",
            true,
        ),
    ];
    holds(&pairs, says_alone);
}

/// A word more than the wish has may have it hold for less: then it doesn't say all
/// of it.
#[test]
fn what_holds_for_less_than_a_wish_doesnt_say_it() {
    let pairs = [
        (
            "Temperatures: always Celsius, also in weather reports.",
            "From today on, always give me temperatures in Celsius.",
            false,
        ),
        (
            "Never use emojis in mails.",
            "From now on never use emojis.",
            false,
        ),
        (
            "Use bullet points in summaries.",
            "Always use bullet points.",
            false,
        ),
        (
            "Answer Ana's mails in German.",
            "Always answer mails in German.",
            false,
        ),
        (
            "Answer their mails in German.",
            "Always answer mails in German.",
            false,
        ),
        (
            "Use metric units in recipes.",
            "From now on use metric units.",
            false,
        ),
        (
            "Call the owner Sam in mails.",
            "From now on call me Sam.",
            false,
        ),
    ];
    holds(&pairs, says_alone);
}

/// A name typed in small letters is another one when the run ended it otherwise.
#[test]
fn a_name_the_run_ended_otherwise_isnt_theirs() {
    let pairs = [
        ("Call the owner Alexi.", "call me alexis", false),
        ("Call the owner Alexis.", "call me alexi", false),
        (
            "Always call the owner Alexi.",
            "always call me alexis",
            false,
        ),
        (
            "always call the owner alexi",
            "always call me alexis",
            false,
        ),
        (
            "always call the owner alexis",
            "always call me alexi",
            false,
        ),
        (
            "Always call the owner Alexis.",
            "always call me alexis",
            true,
        ),
        ("Address the owner as Alexi.", "address me as alexis", false),
        // With a capital it's a name wherever it stands.
        (
            "Always answer Roberts in German.",
            "Always answer Robert in German.",
            false,
        ),
        (
            "Always answer Roberts in German.",
            "always answer Roberts in German",
            true,
        ),
    ];
    holds(&pairs, says_alone);
}

/// A word that says nothing in one place is what the wish is about in another.
#[test]
fn a_word_that_is_named_has_to_be_there() {
    let pairs = [
        // Manners, set off by a mark or not.
        (
            "Write prices in euros.",
            "Hey, sure, write prices in euros.",
            true,
        ),
        (
            "Write prices in euros.",
            "Hey, write prices in euros, thanks.",
            true,
        ),
        (
            "Keep the owner's mails short.",
            "Say thanks in my short mails.",
            false,
        ),
        (
            "Never start answers.",
            "Never start answers with sure.",
            false,
        ),
        ("Never write hey.", "Never write hey, thanks.", false),
        (
            "Keep mails in German.",
            "Thanks in German in my mails, please.",
            false,
        ),
        ("End mails.", "End mails with: thanks.", false),
        ("Answer in German.", "Answer her in German.", false),
        (
            "Write error messages in German.",
            "Write error messages for the user in German.",
            false,
        ),
        // How a wish begins.
        (
            "Never write to clients.",
            "Never say always to clients.",
            false,
        ),
        ("Sort the mails.", "Going forward, sort my mails.", true),
        // Taken away, whatever the word and wherever it stands.
        ("Skip the tax in prices.", "Give prices without tax.", true),
        (
            "Leave out the tax in prices.",
            "From now on give me prices with tax.",
            false,
        ),
        (
            "Turn the sound off in meetings.",
            "Keep the sound on.",
            false,
        ),
        ("Use tables.", "Use just tables.", false),
        // In quote marks.
        (
            "Sign the owner's mails.",
            "Sign my mails with 'cheers'.",
            false,
        ),
        (
            "Sign the owner's mails with cheers.",
            "Sign my mails with \u{201c}Cheers\u{201d}.",
            true,
        ),
        (
            "Write cheers in mails.",
            "Write 'cheers' in all my mails.",
            true,
        ),
        (
            "End mails with love.",
            "End mails with 'love to you'.",
            false,
        ),
        ("The owner said \"never use tables\".", "Use tables.", false),
    ];
    holds(&pairs, says_alone);
    let wish = "Always write \"never use tables\" there.";
    assert!(!is_all_in(wish, "Use tables.", &[wish.to_owned()]));
}

/// A memory is a wish in other words when no other sentence the owner said to
/// that run is nearer to it, in whatever message it stands.
#[test]
fn a_reworded_wish_is_told_from_the_one_beside_it() {
    let (euros, decimals) = ("Write prices in euros.", "Write prices without decimals.");
    let both = [format!("{euros} {decimals}")];
    let apart = [String::from(euros), String::from(decimals)];
    let kept = "The owner wants prices in euros on every list.";
    for sent in [&both[..], &apart[..]] {
        assert!(rewords(kept, euros, sent));
        assert!(!rewords(kept, decimals, sent), "it's the other one's");
    }
    let alone = [String::from(decimals)];
    assert!(rewords(kept, decimals, &alone), "there is no other");
    assert!(!rewords(kept, euros, &alone), "it isn't there");
    assert!(!rewords(kept, euros, &[]), "nothing is known");
    let euros_alone = [String::from(euros)];
    assert!(!rewords("Call the owner Ana.", euros, &euros_alone));
    let twice = [String::from(
        "Write prices in euros. Write prices in dollars.",
    )];
    assert!(
        !rewords("Prices matter.", euros, &twice),
        "it can't be told"
    );
    let again = [format!("{euros} Always write prices in euros.")];
    assert!(rewords(kept, euros, &again), "it's the same one");
}

/// Each rule for a run's own words needs both: that they say all of it, and that
/// they're nearest to it.
#[test]
fn what_a_run_kept_or_asked_says_a_wish_only_when_nearest_to_it() {
    let (short, long) = ("Write prices in euros.", "Write prices in euros on bills.");
    let both = [format!("{short} {long}")];
    let alone = [String::from(short)];
    let its_own = "Prices in euros.";
    assert!(!is_in_its_words(its_own, short, &both));
    assert!(is_in_its_words(its_own, short, &alone));
    assert!(!is_in_its_words(long, short, &alone), "it holds for less");
    assert!(!is_in_its_words("Prices matter.", short, &alone));
    let both = [format!("{long} {short}")];
    let alone = [String::from(long)];
    assert!(!is_all_in(long, "Prices.", &both));
    assert!(is_all_in(long, "Prices in euros.", &alone));
    assert!(!is_all_in(long, "Prices in euros on lists.", &alone));
    let dated = "Write prices in euros in December.";
    let alone = [String::from(dated)];
    assert!(
        !is_all_in(dated, "Prices in euros.", &alone),
        "it's for a time"
    );
}

/// The lists are sorted, and how a wish begins is let go as it's listed.
#[test]
fn the_lists_of_words_are_as_they_are_looked_for() {
    let lists = [
        &NO[..],
        &AWAY[..],
        &BOUND[..],
        &NAMES[..],
        &SAY_NOTHING[..],
        &WHO[..],
        &MANNERS[..],
        &ADD_NOTHING[..],
        &THEY[..],
        &MAY_NAME[..],
    ];
    for list in lists {
        assert!(list.is_sorted_by(|a, b| a < b));
    }
    for (at, phrase) in BEGINS.iter().chain(&AGENT_BEGINS).enumerate() {
        assert!(wished(&phrase.join(" "), true).is_empty(), "phrase {at}");
    }
}
