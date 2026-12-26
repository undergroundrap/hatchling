use super::*;

/// Each of `wishes` is taken as `lasting`. Those that aren't are named by their
/// places in the list.
fn all_are(wishes: &[&str], lasting: bool) {
    let each = wishes.iter().enumerate();
    let others: Vec<usize> = each
        .filter(|(_, wish)| is_lasting(wish) != lasting)
        .map(|(at, _)| at)
        .collect();
    assert!(others.is_empty(), "wishes {others:?}");
}

#[test]
fn a_wish_for_a_time_isnt_lasting() {
    all_are(
        &[
            "From now on until Friday answer briefly.",
            "For the next two weeks answer in French.",
            "This evening answer briefly.",
            "Answer in English for now.",
            "Now answer in English.",
            "Answer briefly until I'm home.",
            "Answer briefly as long as I'm at work.",
            "For the time being, answer briefly.",
            "Answer briefly the time being.",
            "Answer briefly for some time.",
            "Answer briefly for a bit.",
            "Answer in French for a week.",
            "Answer in French for the whole long week.",
            "Answer in French for 14 days.",
            "One week, answer in French.",
            "Answer in French in the summer.",
            "Answer in French during the trip.",
            "Answer briefly while I'm travelling.",
            "Answer in French till May.",
            "Please answer briefly the rest of the day.",
            "HERE, answer in English.",
            "After the exam answer briefly.",
            "Before the trip answer briefly.",
            "Answer in English, and later in French.",
            "Soon answer in French.",
            "Once I'm home answer briefly.",
            "Whilst I'm away answer briefly.",
            "Answer briefly within the hour.",
            "Answer briefly within ten minutes of lunch.",
            "Use the metric system for the current trip.",
            "The week I'm in Rome answer in Italian.",
            "Answer briefly the day I travel.",
            "The day of the exam answer briefly.",
            "Answer briefly for 5 min.",
            "This fall answer in French.",
            "In fall answer in French.",
            "By fall answer in French.",
            "Answer in French through the fall.",
            "After Thanksgiving answer briefly.",
            "After moving house write to the new address.",
            "After you finish the thesis answer briefly.",
            "Answer briefly before you hear from Ana.",
            "Answer briefly after you send it.",
            "While coding use tabs.",
            "Once you're done, tell me.",
            "Use the metric system with the current car.",
            "Use the metric system in my current job.",
            "Always use the current prices.",
            "On the current trip answer briefly.",
            "Answer briefly at lunch.",
            "The day John arrives answer briefly.",
            "The day goes badly, so keep it short.",
            "The day goes on and on, so keep it short.",
            "The week comes with exams, so be brief.",
            "The week first exams start, keep it short.",
            "The week in Rome answer in Italian.",
            "From now on, the week Ana visits, answer in Spanish.",
        ],
        false,
    );
}

#[test]
fn a_wish_that_starts_on_a_day_isnt_lasting() {
    all_are(
        &[
            "From Monday on write prices in euros.",
            "From Monday write prices in euros.",
            "From tomorrow write prices in euros.",
            "From the exam write prices in euros.",
            "Write prices in euros from the exam on.",
            "From the exam on, write prices in euros.",
            "Starting 5th write prices in euros.",
            "From now on, from 31.12. write prices in euros.",
            "Write prices in euros as of 12/31.",
            "Write prices in euros as of 31.12.",
            "Write prices in euros as of 2027.",
            "Write prices in euros as of 2026-12-31.",
            "After the holidays write prices in euros.",
            "Write prices in euros from here onwards.",
            "Write prices in euros in 2027.",
            "Write prices in euros by late 2027.",
            "2026-12-31 on, write prices in euros.",
            "Write prices in euros on 1.5.",
            "1.5 on, write prices in euros.",
            "2027 on, write prices in euros.",
            "Never call me on Monday.",
            "Never call me on Mondays.",
        ],
        false,
    );
}

#[test]
fn a_wish_with_no_time_in_it_is_lasting() {
    all_are(
        &[
            "From now on write prices as 40 euros.",
            "From now onwards, answer in English.",
            "From today on write prices as 40 euros.",
            "FROM TODAY ON, answer in English.",
            "Always answer in German.",
            "Answer in English everywhere.",
            "Be brief.",
            "Use tables.",
            "Don\u{2019}t use emojis.",
            "Write dates with the day first.",
            "Give me one idea every day.",
            "You may use tables.",
            "Write 40.50, not 40,50.",
            "Please don't give me lists, not now and not later.",
            "Never quote from books.",
            "Ask me before you delete anything.",
            "Always ask me before any change.",
            "After each change run the tests.",
            "Once every test is green, tell me.",
            "Always use the current version.",
            "Always ask for the current version.",
            "Keep answers within three sentences.",
            "Keep replies under 2000 words.",
            "Keep replies under 2048 words.",
            "Stay under 1.5 pages.",
            "Give me a summary every morning.",
            "Give me a summary every Monday.",
            "Always be polite. Sign emails as Ocean.",
            "Write times as 6 pm, not 18:00.",
            "Please change 6 pm to 18:00.",
            "Write the month in letters.",
            "Write the month in words.",
            "Write the year in full.",
            "Put the month in capitals.",
            "The day goes first in dates.",
            "The month comes first in dates.",
            "The day first, then the month.",
            "The day first in dates.",
            "The day first.",
            "The year goes last in dates.",
            "Write times in 24h format.",
            "Write times in 12h format.",
            "Don't fall back to English.",
            "Never suggest fall colours.",
            "Write phone numbers as 555-12-34.",
            "Write phone numbers as 555-1234.",
            "Round prices up from 2.60.",
            "Round prices up from 40.20.",
            "Round prices up from 25.00.",
            "Round fractions up from 45/60.",
            "Change my times from am to pm.",
            "Keep the packing list up-to-date.",
            "From now on 19:30, please, like on a station clock.",
            "Write 19:30, please, like on a station clock. That goes for everything you write me: am and pm only mix me up.",
            "No am and pm for me, ever, they only mix me up. 19:30, like on a station clock.",
            "No lists, though: I have your answers read out to me in the car, so I only ever want whole sentences.",
        ],
        true,
    );
}

/// In a language the lists don't have, a day can't be told from any other
/// word: it waits, each piece of it by itself.
#[test]
fn a_wish_in_another_language_isnt_told_to_be_lasting() {
    all_are(
        &[
            "Ab Montag auf Deutsch.",
            "Bis Freitag kurz antworten.",
            "Kr\u{f3}tko.",
            "Ab jetzt immer auf Deutsch.",
            "Do pi\u{105}tku kr\u{f3}tko.",
            "Cuma g\u{fc}n\u{fc}ne kadar k\u{131}sa yaz.",
            "\u{4ece}\u{661f}\u{671f}\u{4e00}\u{8d77}\u{7528}\u{82f1}\u{8bed}\u{3002}",
            "Always answer briefly. Do pi\u{105}tku po polsku.",
            "Use tablas hasta el viernes.",
            "No tablas hasta ma\u{f1}ana.",
            "Answer briefly bis Freitag.",
        ],
        false,
    );
}

/// A name or a "Danke!" beside a wish holds no time. Two words that don't read as
/// English may.
#[test]
fn a_piece_of_two_words_is_told_by_itself() {
    all_are(&["Rook! From now on be brief."], true);
    all_are(&["From now on be brief! Tylko dzi\u{15b}."], false);
}

/// The month isn't the verb.
#[test]
fn may_is_a_month_unless_somebody_may() {
    all_are(&["Answer in French till the end of May."], false);
    all_are(&["In May answer in French."], false);
    all_are(&["Answers may be long, and you may use tables."], true);
}

#[test]
fn each_word_that_bounds_a_wish_does() {
    for word in BOUNDS.iter().chain(&DAYS).chain(&ELSEWHERE) {
        assert!(
            !is_lasting(&format!("Answer in English, {word}.")),
            "a word of the list"
        );
    }
    for span in SPANS {
        let said = format!("Answer in English for a {span}.");
        assert!(!is_lasting(&said), "with a span");
        let said = format!("Answer in English, busy {span}s.");
        assert!(!is_lasting(&said), "with a span");
        let said = format!("Answer in English every {span}.");
        assert!(is_lasting(&said), "with a span");
    }
}

#[test]
fn a_message_reads_when_its_english_or_short() {
    for (said, reads) in [
        ("What's the weather like?", true),
        ("Danke dir!", true),
        ("My dog is called Rook.", true),
        ("To byl on i jego pies.", true),
        ("Een hond is een hond.", false),
        ("Das mit dem Deutsch.", false),
        ("Das mit dem Deutsch doch nicht.", false),
    ] {
        assert_eq!(is_read(said), reads, "one of them");
    }
}

#[test]
fn the_lists_of_words_are_sorted_and_said_once() {
    let sorted = |list: &[&str]| list.is_sorted_by(|one, next| one < next);
    for (at, list) in [
        &BOUNDS[..],
        &DAYS[..],
        &SPANS[..],
        &MEASURES[..],
        &WHICH[..],
        &PLACED[..],
        &ANY[..],
        &ACTS[..],
        &FALL[..],
        &CURRENT[..],
        &ONLY[..],
        &TELLS[..],
        &WHEN[..],
        &EACH[..],
        &MAY_DO[..],
        &COMMON[..],
        &ELSEWHERE[..],
        &ENGLISH[..],
    ]
    .into_iter()
    .enumerate()
    {
        assert!(sorted(list), "list {at}");
    }
}

/// An hour bounds a wish when a word before it says so; without one it's how to
/// write it.
#[test]
fn an_hour_of_the_day_bounds_a_wish() {
    all_are(
        &[
            "Starting at 6 pm answer briefly.",
            "Answer briefly from 17:00.",
            "Answer briefly at 17:00-19:00.",
            "Answer briefly at 6pm.",
            "Answer briefly by 6:30pm.",
            "Answer briefly at 6 p.m.",
            "Answer briefly around six o'clock.",
            "Answer briefly between 5 and 7 pm.",
            "Answer briefly from 5 to 7 pm.",
            "Answer briefly by 17.30.",
            "Answer briefly for 48h.",
            "Answer briefly for 24h.",
            "Answer briefly up to 6 pm.",
            "Never answer past 6 pm.",
            "Answer briefly through 6 pm.",
        ],
        false,
    );
    all_are(
        &[
            "Write 17:00, never 5 pm.",
            "Write prices at 40.50, never less.",
            "Never answer in more than 5 to 7 sentences.",
            "Give me the names in 2 to 3 words.",
        ],
        true,
    );
}

/// What the agent does itself isn't a time, and nothing else after "you" is.
#[test]
fn only_what_the_agent_does_goes_after_before_you() {
    for act in ACTS {
        let said = format!("Ask me before you {act} anything.");
        assert!(is_lasting(&said), "one of them");
        let said = format!("Always ask, after you {act} it.");
        assert!(!is_lasting(&said), "only with before");
    }
    all_are(
        &[
            "Always ask before you leave.",
            "Tell me before they send anything.",
            "Always ask before you.",
        ],
        false,
    );
}

/// The sentence just before or after says how long a wish holds, when it's short
/// or starts so.
#[test]
fn a_time_in_the_sentence_beside_it_bounds_a_wish() {
    let wish = "From now on write prices in euros.";
    for (at, (before, after, bounds)) in [
        ("", " Only until Friday.", true),
        ("", "\n\nOnly until Friday, please, as I said to you.", true),
        ("", " But this is for the two weeks that I'm in Rome.", true),
        ("", " Just while we are all away on our trip to Rome.", true),
        ("", " Until Friday, that is, when we all get home.", true),
        ("", " Till Friday, that is, when we all get home.", true),
        ("", " For the two weeks that I'm in Rome, I mean.", true),
        ("", " This week, please.", true),
        ("This week. ", "", true),
        ("Only until Friday, when we all get home again: ", "", true),
        ("", " We fly to Rome on Friday morning.", false),
        ("We fly to Rome on Friday morning. ", "", false),
        ("", " Only prices.", false),
        // What only greets, thanks or takes leave says nothing of it.
        ("Good morning! ", "", false),
        ("Good evening, Rook. ", "", false),
        ("Thanks for this. ", "", false),
        ("", " Thank you for this!", false),
        ("", " Thanks for this answer.", false),
        ("", " Thanks for this help!", false),
        ("", " Thanks for this one.", false),
        ("", " Have a nice day!", false),
        ("", " Thanks, have a great week!", false),
        ("", " Thank you, good night.", false),
        // With more it may, and in doubt it waits: "Thanks, for today."
        ("Good day until Friday. ", "", true),
        ("Good for this week. ", "", true),
        ("Good today. ", "", true),
        ("Good morning dear friend. ", "", true),
        ("Good morning, today. ", "", true),
        ("Good morning, just today. ", "", true),
        ("Good morning Rook, just this week. ", "", true),
        ("Good morning, just for this week. ", "", true),
        ("Hi Rook, thanks, just this week. ", "", true),
        ("", " Have a week.", true),
        ("", " Thank you for today!", true),
        ("", " Thanks for this week.", true),
        ("", " Thanks for this short week.", true),
        ("", " Thanks, this week.", true),
        ("", " Thank you, for now.", true),
        ("", " Thanks, while I'm in Rome.", true),
        ("", " Thanks, for the rest of this week.", true),
        ("", " Thank you, but not after Friday.", true),
        ("", " Thanks Rook, till we get home on Friday.", true),
        ("", " OK, but only until Friday please.", true),
        ("", " That's only until Friday, thank you.", true),
        ("", " Thanks, this is only for the week.", true),
        ("", " You can stop doing so on Friday.", true),
        ("Go back to dollars after this week. ", "", true),
        ("", " I need that for the next two weeks.", true),
        ("", " We can talk about it again after the exam.", true),
        ("", " I need it no longer than this week.", true),
        ("", " We do not need it after this week.", true),
        ("", " It is a temporary thing while I'm in Rome.", true),
        // A longer one with a time in it is about something else.
        ("", " Thanks for your help with Ana on Friday.", false),
        ("", " We wait for Ana to come on Friday.", false),
        ("", " The hall is free. Only until Friday.", false),
        ("Only until Friday. The hall is free. ", "", false),
        ("", "", false),
    ]
    .into_iter()
    .enumerate()
    {
        let message = format!("{before}{wish}{after}");
        assert_eq!(has_a_time_beside(&message, wish), bounds, "case {at}");
    }
}
