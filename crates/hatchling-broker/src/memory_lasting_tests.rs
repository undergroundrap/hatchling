use super::*;

/// Each of `wishes` is taken as `lasting`. Which one isn't is said by its
/// place in the list.
fn all_are(wishes: &[&str], lasting: bool) {
    for (at, wish) in wishes.iter().enumerate() {
        assert_eq!(is_lasting(wish), lasting, "wish {at}");
    }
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
            "The day John arrives answer briefly.",
            "Answer briefly for 5 min.",
            "This fall answer in French.",
            "Answer briefly at lunch.",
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
            "Once you're done, tell me.",
            "While coding use tabs.",
            "Always use the current version.",
            "Keep answers within three sentences.",
            "Keep replies under 2000 words.",
            "Keep replies under 2048 words.",
            "Stay under 1.5 pages.",
            "Give me a summary every morning.",
            "Give me a summary every Monday.",
            "Always be polite. Sign emails as Ocean.",
            "Write times as 6 pm, not 18:00.",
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
