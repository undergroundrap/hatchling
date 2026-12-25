//! WO-081: which of the owner's earlier messages a search finds, by words
//! alone. What a message says is in no assertion's output.

use super::*;

const fn own(text: &str) -> Said<'_> {
    Said { text, own: true }
}

const fn pasted(text: &str) -> Said<'_> {
    Said { text, own: false }
}

/// The places of what `query` finds in `messages`.
fn places(messages: &[Said<'_>], query: &str) -> Vec<usize> {
    let hits = find(messages, query);
    hits.into_iter().map(|hit| hit.at).collect()
}

/// A fact said beside others is found by its own sentence, however long
/// the message, and before one that only shares a common topic.
#[test]
fn a_fact_said_in_passing_is_found_by_its_passage() {
    let long = "Book the dentist. The garden needs water twice this week. \
                My sister Ines has gymnastics on Mondays. Also the car is loud. \
                Remind me about the bins. What was the film called?";
    let messages = [
        own("On Mondays the office is empty."),
        own(long),
        own("Nothing much today."),
    ];
    let hits = find(&messages, "When does Ines have gymnastics?");
    let best = hits.first().unwrap();
    assert_eq!(best.at, 1);
    let passage = long.get(best.passage.clone()).unwrap();
    assert!(passage.contains("Ines has gymnastics"));
    assert!(passage.len() < 100, "two sentences, not the message");
}

/// Two sentences of different paragraphs are no passage together, and a
/// paragraph's only sentence is one alone.
#[test]
fn a_passage_stays_in_its_paragraph() {
    let text = "Ines called.\n\nGymnastics is cancelled. The hall is wet.";
    let hits = find(&[own(text)], "Ines");
    assert_eq!(hits.first().unwrap().passage, 0..12);
    let hits = find(&[own(text)], "gymnastics");
    assert_eq!(hits.first().unwrap().passage, 14..text.len());
}

/// A number, however short, and a word of two letters are looked for; a
/// lone letter and the short words any message has aren't.
#[test]
fn short_words_and_numbers_are_found() {
    let messages = [
        own("The new TV is in the hall."),
        own("Platform 7, coach 42."),
        own("As we go, it is up to me."),
    ];
    for (query, at) in [("TV", 0), ("the tv", 0), ("42", 1), ("7", 1)] {
        assert_eq!(places(&messages, query), [at], "{query}");
    }
    for query in ["x", "is it", "we go up", "a"] {
        assert!(!askable(query), "{query}");
        assert!(places(&messages, query).is_empty(), "{query}");
    }
    assert!(askable("TV") && askable("is it 7?"));
}

/// Of a script written without spaces, two characters side by side are
/// found wherever they stand in a sentence, and its sentences end without
/// a space too.
#[test]
fn a_script_without_spaces_is_matched_by_pairs() {
    let chinese = "\u{6211}\u{59b9}\u{59b9}\u{661f}\u{671f}\u{4e00}\u{7ec3}\u{4f53}\u{64cd}\u{3002}\
                   \u{8f66}\u{5728}\u{8f66}\u{5e93}\u{3002}";
    let japanese = "TV\u{306f}\u{5c45}\u{9593}\u{306b}\u{3042}\u{308b}";
    let messages = [own(chinese), own("Ines swims."), own(japanese)];
    let hits = find(&messages, "\u{4f53}\u{64cd}");
    let [hit] = hits.as_slice() else {
        unreachable!("{} were found", hits.len());
    };
    assert_eq!(hit.at, 0);
    assert_eq!(places(&messages, "\u{5c45}\u{9593}"), [2]);
    assert_eq!(places(&messages, "tv"), [2], "beside them");
    assert_eq!(
        places(&messages, "\u{64cd}\u{4f53}"),
        [0_usize; 0],
        "in order"
    );
    assert!(!askable("\u{8f66}"), "a lone one");
    assert_eq!(sentences(chinese).len(), 2);
    let end = |c: char| sentences(&format!("a{c}b")).len();
    for (mark, many) in [
        ('\u{3002}', 2),
        ('\u{ff01}', 2),
        ('\u{ff1f}', 2),
        ('\u{ff61}', 2),
        ('\u{3001}', 1),
        ('.', 1),
    ] {
        assert_eq!(end(mark), many, "{mark}");
    }
}

/// A passage is two neighbouring sentences of a paragraph, or its only one.
#[test]
fn passages_are_two_sentences_or_a_paragraphs_only_one() {
    let read = passages("One. Two. Three.\n\nFour.\n\nFive. Six.");
    assert_eq!(read, ["One. Two.", "Two. Three.", "Four.", "Five. Six."]);
}

/// The newer comes right behind the one it's newer than, and that one says
/// which it is, also when both were found by rank.
#[test]
fn a_newer_one_stands_right_behind_its_older() {
    let mut messages = vec![own("Ines trains gymnastics Mondays.")];
    messages.extend([own("Gymnastics Mondays, says the trains board.")].repeat(8));
    messages.push(own(
        "Ines, by the way, has quit it for good and now prefers to swim with her cousin.",
    ));
    let hits = find(&messages, "Ines trains gymnastics Mondays");
    let [first, second, ..] = hits.as_slice() else {
        unreachable!("{} were found", hits.len());
    };
    assert_eq!((first.at, first.newer), (0, Some(9)));
    assert_eq!((second.at, second.newer), (9, None));
    let both = [
        own("Ines has gymnastics."),
        own("Ines has given gymnastics up."),
    ];
    let hits = find(&both, "Ines gymnastics");
    let pairs: Vec<_> = hits.iter().map(|hit| (hit.at, hit.newer)).collect();
    assert_eq!(pairs, [(0, Some(1)), (1, None)]);
}

/// Endings and case don't count, common and short words find nothing, and
/// letters of other languages are letters.
#[test]
fn words_are_compared_without_ending_case_or_language() {
    let messages = [
        own("The invoices were PAYED by Zoë's bakery."),
        own("Straße und Bäume."),
        own("Will it be the one for me?"),
    ];
    assert_eq!(places(&messages, "invoice"), [0]);
    assert_eq!(places(&messages, "paying"), [0]);
    assert_eq!(places(&messages, "ZOË"), [0]);
    assert_eq!(places(&messages, "BÄUME"), [1]);
    for nothing in ["", "the for of it", "by me", "?!", "plumber"] {
        assert!(places(&messages, nothing).is_empty(), "{nothing}");
    }
}

/// The same words are read of a text in plain ASCII as of any other.
#[test]
fn ascii_is_read_as_any_text_is() {
    let read = |text: &str| {
        let mut words = Vec::new();
        Reader::new().words(text, |word, at, long| words.push((word, at, long)));
        words
    };
    let text = "Invoices, 40 euros;  the PLUMBERS' van (AB12)\tcame.x on 2026-12-24";
    let ascii = read(text);
    assert_eq!(ascii.len(), 10);
    // With a letter that isn't, read a character at a time.
    let mut other = read(&format!("{text} \u{e9}"));
    assert_eq!(other, ascii);
    other.clear();
    assert_eq!(sentences("A b. C\n\nD: e"), sentences("A b. C\n\nD: e "));
    let accents = sentences("\u{c4} b. C\n\nD: e");
    let shift = |range: &Range<usize>| range.start.max(1) - 1..range.end - 1;
    let plain: Vec<_> = sentences("A b. C\n\nD: e");
    assert_eq!(accents.len(), plain.len());
    for (accent, plain) in accents.iter().zip(&plain) {
        assert_eq!(shift(&accent.range), plain.range);
        assert_eq!(accent.paragraph, plain.paragraph);
    }
}

/// A time and a date beside a word don't make its passage say less of it,
/// as other words do.
#[test]
fn a_time_or_a_date_doesnt_push_a_passage_down() {
    let messages = [
        own("The plumber comes on 24.12 at 9 or at 17:30, TV on or not."),
        own("The plumber comes tomorrow morning."),
    ];
    assert_eq!(places(&messages, "plumber"), [0, 1]);
}

/// A rare word weighs more than one in many passages.
#[test]
fn a_rare_word_weighs_more_than_a_usual_one() {
    let mut messages = vec![own("The boiler needs its pressure checked.")];
    messages.extend([own("The meeting about meetings is long.")].repeat(8));
    messages.push(own("The meeting went well."));
    assert_eq!(places(&messages, "meeting boiler").first(), Some(&0));
}

/// A year of messages is read in lots beside each other, and what's read is
/// the same, in however many, and where one has none that matches.
#[test]
fn messages_read_in_lots_are_read_the_same() {
    let messages: Vec<String> = (0..60)
        .map(|at| match at % 7 {
            0 => format!("The boiler hums. Room {at} is cold."),
            3 => format!("Code {at} opens it.\n\nThe boiler's code changed, says Ines."),
            _ => format!("Buy {at} apples, and call the plumber."),
        })
        .collect();
    let messages: Vec<Said<'_>> = messages.iter().map(|text| own(text)).collect();
    let asked = Reader::new().asked("boiler code");
    let whole = Passages::in_lots(&messages, &asked, 60);
    assert_eq!(whole.with, [18, 18]);
    for lot in [0, 1, 2, 7, 59] {
        assert!(Passages::in_lots(&messages, &asked, lot) == whole, "{lot}");
    }
}

/// At most six by rank and two newer, whatever matches.
#[test]
fn no_more_are_found_than_a_search_gives() {
    let mut messages = vec![own("The boiler's code is 4471 and the boiler hums.")];
    messages.extend([own("The boiler hums.")].repeat(40));
    let found = places(&messages, "boiler code hums");
    assert!(found.len() <= BEST + FOLLOWED, "{found:?}");
    assert!(found.len() >= BEST, "{found:?}");
    let mut once = found.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), found.len(), "each once");
}

/// What the owner said since about the same rare thing comes too, though
/// it ranks far below: "has given up" beside "is on Mondays". A paste
/// that names it doesn't stand in for it.
#[test]
fn the_newest_of_the_owners_own_comes_along() {
    let mut messages = vec![own("Ines trains gymnastics Mondays.")];
    // Better matches than the newer one, all of them.
    messages.extend([own("Gymnastics Mondays, says the trains board.")].repeat(8));
    let newer = "Ines, by the way, has quit it for good and now prefers to swim with \
                 her cousin in the lake behind the old mill whenever the weather allows it, \
                 which my mother finds a little worrying at this time of year.";
    messages.push(own(newer));
    messages.push(pasted("Ines wins the regional cup, reports the paper."));
    messages.push(own("Buy milk."));
    let found = places(&messages, "Ines trains gymnastics Mondays");
    assert_eq!(found.first(), Some(&0));
    assert!(found.contains(&9), "{found:?}");
    // By the rarest word, where no better match has that one alone.
    messages.retain(|said| said.own);
    let found = places(&messages, "Ines trains gymnastics Mondays");
    assert!(found.contains(&9), "{found:?}");
}

/// An excerpt shows its passage and as much around it as there's room for,
/// with an ellipsis where the message goes on.
#[test]
fn an_excerpt_shows_what_is_around_the_passage() {
    let text = "One is here. Two is here. Three is here. Four is here. Five is here.";
    let passage = 26..40;
    let shown = |most| excerpt(text, &passage, "three", most);
    assert!(shown(20) == "\u{2026}Three is here.\u{2026}", "it differs");
    assert!(
        shown(38) == "\u{2026}Three is here. Four is here.\u{2026}",
        "it differs"
    );
    assert!(
        shown(50) == "\u{2026}Three is here. Four is here. Five is here.",
        "it differs"
    );
    assert!(shown(400) == text, "it differs");
}

/// A passage too long is cut to where the word asked for stands, at whole
/// characters, and never past its bound.
#[test]
fn a_long_passage_is_cut_to_the_word_asked_for() {
    let text = format!("{} boiler {}", "ä".repeat(400), "ö ".repeat(400));
    for most in 12..160 {
        let shown = excerpt(&text, &(0..text.len()), "boiler", most);
        assert!(shown.len() <= most, "{} of {most}", shown.len());
        assert!(most < 30 || shown.contains("boiler"), "{most}");
    }
    let end = format!("{} boiler", "é".repeat(400));
    let shown = excerpt(&end, &(0..end.len()), "boiler", 60);
    assert!(shown.ends_with("boiler"));
}

/// What a message says is in no debug form, so in no log: how long it is,
/// and whether it's the owner's own, are.
#[test]
fn a_debug_form_says_which_and_never_the_words() {
    let shown = format!("{:?}{:?}", own("quillmere"), pasted("quill"));
    assert!(!shown.contains("quill"));
    assert!(
        shown == "Said { bytes: 9, own: true }Said { bytes: 5, own: false }",
        "a debug form doesn't say what it's of"
    );
}

/// What a word is compared by, worked out apart from the code: letters
/// alone, eight of them, eight and more, twice eight and more, and letters
/// of more than a byte.
#[test]
fn a_word_has_the_hash_it_always_had() {
    for (letters, hash) in [
        ("", 0x517c_c1b7_765e_cb22),
        ("tv", 0xd8ff_6f49_59ee_0be7),
        ("boiler", 0x64b1_9f4e_0b80_e014),
        ("gymnastics", 0xce87_a82c_9089_22bd),
        ("gymnastics on mondays", 0x1d8d_14f7_c95c_19cb),
        ("stra\u{df}e", 0xc6c3_1ddb_dfbc_aa12),
    ] {
        assert_eq!(hashed(letters), hash, "{letters}");
    }
}

/// How many words one sentence has that the one before hasn't.
#[test]
fn only_words_the_other_hasnt_are_new() {
    for (more, words, new) in [
        (&[][..], &[1, 2][..], 0),
        (&[1, 2], &[], 2),
        (&[1, 2], &[1, 2], 0),
        (&[1, 3, 5, 7], &[2, 3, 4, 7], 2),
        (&[4, 9], &[1, 2, 3, 9], 1),
        (&[1, 2, 9], &[8], 3),
    ] {
        assert_eq!(new_in(more, words), new, "{more:?} {words:?}");
    }
}

/// Two words asked whose hashes end alike share a bit, and both are looked
/// for.
#[test]
fn two_words_asked_that_share_a_bit_are_both_looked_for() {
    assert_eq!(Passages::of(&[5, 69]).maybe, 1 << 5);
    assert_eq!(Passages::of(&[1, 66, 63]).maybe, (1 << 63) | 0b110);
    let word = |at: u32| format!("word{at}");
    let last = |at: u32| hashed(&word(at)) & 63;
    let other = (1..500).find(|at| last(*at) == last(0)).unwrap();
    let both = [word(0), word(other)].join(" ");
    let messages = [own(&both)];
    for asked in [word(0), word(other), both.clone()] {
        assert_eq!(places(&messages, &asked), [0], "{asked}");
    }
    let has: Vec<u32> = Passages::in_lots(&messages, &Reader::new().asked(&both), 1)
        .matched
        .iter()
        .map(|passage| passage.has)
        .collect();
    assert_eq!(has, [0b11]);
}

/// Whether `a` and `b` are the same number, but for its last digits.
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// What a passage, a word and a message count, worked out by hand. Of four
/// passages with a word that counts, two have "boiler" and one "TV", and
/// they have two words each on average: "TV", two letters, is no word of a
/// passage's length. The fifth has none that counts, so it's no passage.
#[test]
fn passages_words_and_messages_weigh_what_they_should() {
    let messages = [
        own("The boiler hums. The boiler leaks."),
        own("TV."),
        own("Plumber called yesterday evening."),
        own("As we go."),
        own("The boiler."),
    ];
    let asked = Reader::new().asked("boiler TV");
    let passages = Passages::in_lots(&messages, &asked, 2);
    assert_eq!((passages.all, passages.words), (4, 8));
    assert_eq!(passages.with, [2, 1]);
    let read: Vec<_> = passages
        .matched
        .iter()
        .map(|passage| {
            (
                passage.at,
                passage.range.clone(),
                passage.has,
                passage.words,
            )
        })
        .collect();
    assert_eq!(read, [(0, 0..34, 1, 3), (1, 0..3, 2, 0), (4, 0..11, 1, 1)]);
    // ln(1 + (4 - 2 + 0.5) / 2.5) and ln(1 + (4 - 1 + 0.5) / 1.5).
    let weights = passages.weights();
    let [boiler, tv] = weights.as_slice() else {
        unreachable!("{} weigh something", weights.len());
    };
    assert!(near(*boiler, 2f64.ln()), "{boiler}");
    assert!(near(*tv, (10.0_f64 / 3.0).ln()), "{tv}");
    // Over 1 + 1.2 * (0.25 + 0.75 * words / 2).
    let ranked = ranked(passages, &weights);
    let scores = [
        (0, 2f64.ln() / 2.65),
        (1, (10.0_f64 / 3.0).ln() / 1.3),
        (4, 2f64.ln() / 1.75),
    ];
    assert_eq!(ranked.len(), scores.len());
    for (message, (at, score)) in ranked.iter().zip(scores) {
        assert_eq!(message.at, at);
        assert!(near(message.score, score), "{at}: {}", message.score);
    }
}

/// A message is as good as its best passage, the first of two as good, and
/// has each word any of them has. A word nothing has weighs nothing.
#[test]
fn a_message_counts_as_its_best_passage() {
    let passage = |at, start: usize, has| Passage {
        at,
        range: 10 * start..10 * start + 9,
        has,
        words: 1,
    };
    let passages = Passages {
        matched: vec![
            passage(3, 0, 0b001),
            passage(3, 1, 0b010),
            passage(3, 2, 0b001),
            passage(7, 0, 0b010),
            passage(7, 1, 0b010),
            passage(9, 0, 0b111),
            passage(9, 1, 0b100),
        ],
        all: 5,
        words: 5,
        with: vec![2, 1, 0],
        ..Passages::of(&[1, 2, 3])
    };
    assert!(
        passages
            .weights()
            .last()
            .is_some_and(|none| near(*none, 0.0))
    );
    let ranked = ranked(passages, &[1.1, 2.2, 0.0]);
    let read: Vec<_> = ranked
        .iter()
        .map(|message| (message.at, message.passage.start / 10, message.has))
        .collect();
    assert_eq!(read, [(3, 1, 0b011), (7, 0, 0b010), (9, 0, 0b111)]);
    for (message, score) in ranked.iter().zip([1.0, 1.0, 1.5]) {
        assert!(near(message.score, score), "{}", message.score);
    }
}

/// No word that any message has is looked for, however long it is, and past
/// the most words of a search none is.
#[test]
fn only_so_many_words_and_no_common_one_are_looked_for() {
    for word in SHORT
        .iter()
        .chain(&hatchling_memory::recall_index::STOP_WORDS)
    {
        assert!(!askable(word), "{word}");
        assert!(!askable(&format!("\u{e9}, {word}")), "{word}");
    }
    let word = |at: usize| format!("word{at}");
    let query: Vec<String> = (0..40).map(word).collect();
    let query = query.join(" ");
    assert_eq!(Reader::new().asked(&query).len(), MOST_WORDS);
    for (at, found) in [(MOST_WORDS - 1, 1), (MOST_WORDS, 0), (39, 0)] {
        assert_eq!(places(&[own(&word(at))], &query).len(), found, "{at}");
    }
}

/// Space before the first sentence is no sentence, and nor is no text.
#[test]
fn nothing_is_no_sentence() {
    let one = [Sentence {
        range: 3..7,
        paragraph: 1,
    }];
    assert_eq!(sentences("\n\n A b."), one);
    assert_eq!(
        sentences("\n\n \u{e4}."),
        [Sentence {
            range: 3..6,
            ..one[0].clone()
        }]
    );
    assert!(sentences("").is_empty() && sentences(" \n").is_empty());
}

/// Words enough to rank a message behind a short one.
const TAIL: &str = "though that was a while ago and much else happened since then as well.";

/// The places `query` finds in `messages`, each with that of its newer one.
fn followed(messages: &[String], query: &str) -> Vec<(usize, Option<usize>)> {
    let messages: Vec<Said<'_>> = messages.iter().map(|text| own(text)).collect();
    let hits = find(&messages, query);
    hits.iter().map(|hit| (hit.at, hit.newer)).collect()
}

/// The newest on the same thing comes with the best two, and with no more:
/// the one that has the rarest word of theirs, the first asked of two as
/// rare, not one that only has another.
#[test]
fn the_best_two_bring_the_newest_with_their_rarest_word() {
    let short = |word: &str| format!("{word}.");
    let long = |word: &str| format!("{word}, {TAIL}");
    let three = [
        short("Alpha"),
        short("Beta"),
        short("Gamma"),
        long("Alpha"),
        long("Beta"),
        long("Gamma"),
    ];
    assert_eq!(
        followed(&three, "alpha beta gamma"),
        [
            (2, Some(5)),
            (5, None),
            (1, Some(4)),
            (4, None),
            (0, None),
            (3, None)
        ]
    );
    let as_rare = [short("Alpha beta"), long("Alpha"), long("Beta")];
    assert_eq!(
        followed(&as_rare, "alpha beta"),
        [(0, Some(1)), (1, None), (2, None)]
    );
    let rarer = [
        short("Alpha beta"),
        long("Beta"),
        short("Alpha"),
        short("Alpha"),
    ];
    let hits = followed(&rarer, "alpha beta");
    assert_eq!(hits.get(..2), Some(&[(0, Some(1)), (1, None)][..]));
}

/// A long passage is shown from a quarter of the room before the word, and
/// before the first of them where it stands there twice.
#[test]
fn a_cut_passage_starts_a_little_before_the_word() {
    let once = format!("First. {}boiler{}", "ab ".repeat(40), " cd".repeat(40));
    let twice = format!("{once} boiler");
    for text in [once, twice] {
        let shown = excerpt(&text, &(7..text.len()), "boiler", 40);
        assert!(
            shown == "\u{2026}b ab ab boiler cd cd cd cd cd cd c\u{2026}",
            "it differs"
        );
    }
}
