//! A lasting wish is kept once (#1511), also when the run it was said to kept or
//! asked for it already: over the owner's stores, night by night.

use hatchling_core::ui::{ReviewItem, ReviewKind, ReviewState};
use hatchling_memory::{KeptRecord, MemoryKind};

use super::*;

const FIRST: &str = "run-0123456789abcdef01234561";
const SECOND: &str = "run-0123456789abcdef01234562";
/// What the owner says, and what the run it's said to kept of it.
const CELSIUS: &str = "From today on, always give me temperatures in Celsius.";
const ITS_WORDS: &str = "Always give temperatures in Celsius.";

/// What the owner is told of a wish beside the agent's own words for it.
const REWORDED: &str = "The agent had written it down in its own words when you said it: ";

/// `words`, of `kind`, as an agent proposes to keep them.
fn proposed(kind: &str, words: &str, when: u64) -> crate::memory_proposal::Checked {
    let asked = crate::memory_proposal::Asked {
        content: words,
        kind: Some(kind),
        why: Some("They said so."),
        how_to_apply: Some("Always."),
        description: None,
        check_by: None,
        absence: false,
        supersedes: None,
    };
    crate::memory_proposal::check(&asked, when).unwrap()
}

impl Owner {
    /// The owner sends `text` at `at`, and the run `run` answers it.
    fn sends_to(&mut self, run: &str, text: &str, at: i64) {
        let sent = New {
            spoken: false,
            chat: "",
            apart: false,
            at,
            to: Some(LOCAL),
            marked: false,
            cut: None,
            text,
        };
        let said = Said::of(&self.config, self.key).unwrap();
        said.keep(&sent, || true, || 0).unwrap();
        self.answered_by(run, text);
    }

    /// The run `run` answers `text`, all the owner said to it.
    fn answered_by(&mut self, run: &str, text: &str) {
        let exchange = ChatExchange {
            user: text.to_owned(),
            assistant: String::from("Noted."),
        };
        self.chat.push(exchange, &Bounds::MOST);
        let kept = self
            .store()
            .keep_if(|| true, &self.chat, Some(run), None, Some(LOCAL));
        assert!(kept.unwrap());
    }

    /// The run `run` of the main chat keeps `words` at `at`, in place of the
    /// memory `older`. The id it has.
    fn run_keeps(&self, run: &str, words: &str, at: i64, older: Option<&str>) -> String {
        let when = u64::try_from(at).unwrap();
        let mut proposal = proposed("guidance", words, when);
        let there = self.guidance();
        let older = older.map(|id| there.iter().find(|item| item.id.as_str() == id).unwrap());
        proposal.supersedes = older.map(|older| crate::memory_proposal::Replaced {
            id: older.id.to_string(),
            content: older.content.clone(),
        });
        let record = KeptRecord::automatic(Some(run.to_owned()), Some(String::from("local")), when);
        let kept = crate::memory_keep::keep_as(&self.config, &proposal, record, at, None);
        match kept.unwrap() {
            crate::memory_keep::Keeping::Kept { id }
            | crate::memory_keep::Keeping::Replaced { id, .. } => id.to_string(),
            crate::memory_keep::Keeping::Already
            | crate::memory_keep::Keeping::Corrected { .. } => String::new(),
        }
    }

    /// The run `run` of the main chat asks to keep `words`, how the owner wants
    /// the agent to work: it waits.
    fn asks_for(&self, run: &str, words: &str) {
        self.asks_to_keep("guidance", run, words);
    }

    /// The same of words of any `kind`.
    fn asks_to_keep(&self, kind: &str, run: &str, words: &str) {
        let from = crate::memory_keep::ProposedIn {
            run: Some(run.to_owned()),
            chat: Some(String::from("local")),
        };
        let heard = crate::memory_keep::Heard::Clean;
        let proposal = proposed(kind, words, unix_now());
        let asked = crate::memory_keep::wait_for_review_said(
            (&self.config, self.key),
            &proposal,
            &from,
            (heard, None, false),
            false,
            &|| None,
        );
        assert!(asked.is_some());
    }

    /// The run `run` of the chat `chat` asks what `kind` says of `words`, with
    /// nothing kept of what for.
    fn asks_to(&self, kind: ReviewKind, run: &str, chat: &str, words: &str) {
        let proposal = crate::review_queue::Proposal {
            proposed_by: "chat",
            kind,
            target: None,
            change: words,
            why: "It waits.",
            evidence: &[format!("run:{run}"), format!("chat:{chat}")],
        };
        let now = hatchling_scheduler::Timestamp::now();
        let scheduler = self.config.scheduler.owners();
        crate::review_queue::propose(&scheduler, self.key, &proposal, now).unwrap();
    }

    /// Whether each ask waits still, the first asked first.
    fn still_asked(&self, words: &[&str]) -> Vec<bool> {
        let items = crate::review_queue::list(&self.config.scheduler.owners(), self.key).unwrap();
        let waits = |change: &&str| {
            let is = |item: &&ReviewItem| item.change == *change;
            items.iter().find(is).unwrap().state == ReviewState::Waiting
        };
        words.iter().map(waits).collect()
    }

    /// A night that finds `wishes` in exchange `number`, the last there is.
    fn night(&self, number: u64, wishes: &[&str], name: &str) -> Applied {
        let mut run = self.run();
        ends(&mut run, &answers(&[answer(number, wishes, None)]), name)
    }

    /// How many of the guidance kept say each of `words`.
    fn keeps(&self, words: &[&str]) -> Vec<usize> {
        let kept = self.guidance();
        let of = |words: &&str| kept.iter().filter(|item| item.content == *words).count();
        words.iter().map(of).collect()
    }
}

/// The played day: the run kept the wish as it was said, in its own words. The
/// night doesn't keep it again, the owner isn't told twice, and it's counted as
/// remembered already. In a conversation that goes on, and in one that's over.
#[test]
fn a_wish_its_run_kept_isnt_kept_again() {
    let others = "Celsius for temperatures, always, by default.";
    for (at, (words, is_over)) in [
        (ITS_WORDS, false),
        (ITS_WORDS, true),
        (others, false),
        (others, true),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-kept-{at}"));
        let bus = owner.starts();
        owner.sends_to(FIRST, CELSIUS, SAID);
        owner.run_keeps(FIRST, words, SAID + 9, None);
        if is_over {
            owner.new_conversation();
        }
        let applied = owner.night(0, &[CELSIUS], "run-1");
        let came = (applied.kept, applied.waiting, applied.reasons.known);
        assert_eq!(came, (0, 0, 1), "{at}");
        assert_eq!(owner.keeps(&[CELSIUS, words]), [0, 1], "{at}");
        assert_eq!(Owner::told(&bus).len(), 0, "{at}");
    }
}

/// Words that say all of it, but aren't the same in the same order, count only
/// from the run the wish was said to. Which that was is kept with an exchange
/// that's set aside, and let go with it.
#[test]
fn only_the_run_it_was_said_to_may_say_it_in_other_words() {
    let words = "Celsius for temperatures, always.";
    for is_over in [false, true] {
        let mut owner = Owner::new(&format!("once-other-run-{is_over}"));
        owner.sends_to(FIRST, CELSIUS, SAID);
        owner.sends_to(SECOND, "Thanks.", SAID + 60);
        owner.run_keeps(SECOND, words, SAID + 70, None);
        if is_over {
            owner.new_conversation();
        }
        let read = owner.store().for_loop().unwrap();
        let runs: Vec<Option<&str>> = read.iter().map(|(_, read)| read.run.as_deref()).collect();
        assert_eq!(runs, [Some(FIRST), Some(SECOND)], "{is_over}");
        let mut run = owner.run();
        let said = [answer(0, &[CELSIUS], None), answer(1, &[], Some("nothing"))];
        let applied = ends(&mut run, &answers(&said), "run-1");
        assert_eq!((applied.kept, applied.reasons.known), (1, 0), "{is_over}");
        let runs = owner.config.scheduler.conversation.join("aside-runs");
        assert!(!runs.exists(), "{is_over}: they're read");
    }
}

/// Kept at once as the owner asked for it in so many words, a wish isn't kept
/// again by the night, however much of the sentence that finds: the asking with
/// it, or without.
#[test]
fn asked_for_and_kept_a_wish_isnt_kept_again() {
    let before = "Always give me temperatures in Celsius.";
    let both = format!("{before} Please remember that.");
    let one = "Please remember that you always give me temperatures in Celsius.";
    for (at, (message, found)) in [(one, one), (both.as_str(), before), (&both, &both)]
        .into_iter()
        .enumerate()
    {
        let mut owner = Owner::new(&format!("once-asked-for-{at}"));
        owner.sends_to(FIRST, message, SAID);
        let kept = crate::memory_proposal::check_owners(message, MemoryKind::Guidance).unwrap();
        let when = u64::try_from(SAID + 9).unwrap();
        let record =
            KeptRecord::automatic(Some(FIRST.to_owned()), Some(String::from("local")), when);
        crate::memory_keep::keep_as(&owner.config, &kept, record, SAID + 9, None).unwrap();
        owner.new_conversation();
        let applied = owner.night(0, &[found], "run-1");
        let came = (applied.kept, applied.waiting, applied.reasons.known);
        assert_eq!(came, (0, 0, 1), "{at}");
        assert_eq!(owner.keeps(&[message]), [1], "{at}");
    }
}

/// What's said beside the asking isn't kept with what's there: found with it, it
/// goes on.
#[test]
fn asked_for_and_kept_what_is_said_beside_it_goes_on() {
    let kept = "Prices go in euros.";
    let found = "Please remember that prices go in euros. Never write dollars.";
    let mut owner = Owner::new("once-asked-beside");
    owner.sends_to(FIRST, found, SAID);
    owner.run_keeps(SECOND, kept, SAID - 100, None);
    let applied = owner.night(0, &[found], "run-1");
    assert_eq!(applied.reasons.known, 0);
    assert_eq!(applied.kept + applied.waiting, 1);
}

/// Two wishes in one message, of which the run kept the first: the second is
/// kept at night, and the first isn't kept again.
#[test]
fn the_second_wish_of_a_message_is_never_lost() {
    let (euros, plain) = ("Write prices in euros.", "Write prices without decimals.");
    let mut owner = Owner::new("once-second");
    let bus = owner.starts();
    owner.sends_to(FIRST, &format!("{euros} {plain}"), SAID);
    owner.run_keeps(FIRST, euros, SAID + 9, None);
    let applied = owner.night(0, &[euros, plain], "run-1");
    assert_eq!((applied.kept, applied.reasons.known), (1, 1));
    assert_eq!(owner.keeps(&[euros, plain]), [1, 1]);
    // The one beside it is the other wish, not this one in other words.
    let told = Owner::told(&bus);
    let (_, notice) = told.first().unwrap();
    assert!(notice.text.contains(plain) && !notice.text.contains(REWORDED));
}

/// What the run made of the wish says less, so it's kept too: the owner is told
/// that the other one is the agent's own words for it. Not when another run
/// kept those, nor once they're forgotten.
#[test]
fn a_reworded_wish_is_told_as_that() {
    let wish = "Answer in German when I write German.";
    let words = "Answer in German.";
    for (at, (by, is_there, says)) in [
        (FIRST, true, true),
        (SECOND, true, false),
        (FIRST, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-reworded-{at}"));
        owner.sends_to(FIRST, wish, SAID);
        let id = owner.run_keeps(by, words, SAID + 9, None);
        assert_eq!(owner.night(0, &[wish], "run-1").kept, 1, "{at}");
        if !is_there {
            let op = hatchling_core::ui::KeptOp::Forget {
                id: format!("user/{id}"),
            };
            let done = crate::memory_keep::handle_kept_op(&owner.config, &op);
            assert_eq!(done, hatchling_core::ui::KeptResult::FORGOTTEN);
        }
        // Told once an app is there, from what's kept then.
        let bus = owner.starts();
        crate::memory_told::tell(&owner.config);
        let told = Owner::told(&bus);
        let (_, notice) = told.first().unwrap();
        assert_eq!(notice.text.contains(REWORDED), says, "{at}");
        let asks = notice.text.contains("If only one of the two is right");
        assert_eq!(asks, is_there && !says, "{at}");
    }
}

/// What the run made of the wish has all its words, and holds for less: the wish is
/// kept beside it, and the notice says whose words the other one's are.
#[test]
fn what_holds_for_less_than_a_wish_is_kept_beside_it() {
    for (at, (wish, words)) in [
        (
            "From now on never use emojis.",
            "Never use emojis in mails.",
        ),
        ("From now on call me Sam.", "Call the owner Sam in mails."),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-less-{at}"));
        let bus = owner.starts();
        owner.sends_to(FIRST, wish, SAID);
        owner.run_keeps(FIRST, words, SAID + 9, None);
        let applied = owner.night(0, &[wish], "run-1");
        assert_eq!((applied.kept, applied.reasons.known), (1, 0), "{at}");
        assert_eq!(owner.keeps(&[wish, words]), [1, 1], "{at}");
        let told = Owner::told(&bus);
        let (_, notice) = told.first().unwrap();
        let of_the_agent = format!("{REWORDED}\u{201c}{words}\u{201d}");
        assert!(notice.text.contains(&of_the_agent), "{at}");
    }
}

/// "The owner" in a wish kept as they said it is another one: what they say of
/// themselves later is kept beside it.
#[test]
fn a_wish_about_another_owner_isnt_about_them() {
    let wishes = [
        "Write to the owner in German.",
        "Always write to me in German.",
    ];
    let mut owner = Owner::new("once-owner");
    for (number, wish) in (0_u64..).zip(wishes) {
        let run = if number == 0 { FIRST } else { SECOND };
        owner.sends_to(run, wish, SAID + i64::try_from(number).unwrap() * 60);
        let applied = owner.night(number, &[wish], &format!("run-{number}"));
        assert_eq!((applied.kept, applied.reasons.known), (1, 0), "{number}");
    }
    assert_eq!(owner.keeps(&wishes), [1, 1]);
}

/// In what the agent wrote "the owner" is them, whichever run kept it: nothing
/// was asked for since, so the wish isn't kept again.
#[test]
fn what_any_run_kept_of_them_says_the_wish() {
    let words = "Write to the owner in German.";
    let wish = "Always write to me in German.";
    let mut owner = Owner::new("once-of-them");
    owner.run_keeps(SECOND, words, SAID - 100, None);
    owner.sends_to(FIRST, wish, SAID);
    let applied = owner.night(0, &[wish], "run-1");
    assert_eq!((applied.kept, applied.reasons.known), (0, 1));
    assert_eq!(owner.keeps(&[wish, words]), [0, 1]);
}

/// What it's to replace was forgotten while the night's run worked: there's
/// nothing left to do for a wish that's kept already.
#[test]
fn a_wish_that_replaces_what_is_gone_is_known() {
    let fahrenheit = "Give temperatures in Fahrenheit.";
    let mut owner = Owner::new("once-replaces-gone");
    let older = owner.run_keeps(FIRST, fahrenheit, SAID - 100, None);
    owner.sends_to(SECOND, CELSIUS, SAID);
    owner.run_keeps(SECOND, ITS_WORDS, SAID + 9, None);
    let mut newer = answer(0, &[CELSIUS], None);
    let id = format!("user/{older}");
    if let Some(entry) = newer.as_object_mut() {
        entry.insert(String::from("replaces"), json!(format!("memory:{id}")));
    }
    let mut run = owner.run();
    let forget = hatchling_core::ui::KeptOp::Forget { id };
    let done = crate::memory_keep::handle_kept_op(&owner.config, &forget);
    assert_eq!(done, hatchling_core::ui::KeptResult::FORGOTTEN);
    let applied = ends(&mut run, &answers(&[newer]), "run-1");
    assert_eq!((applied.kept, applied.reasons.known), (0, 1));
    assert_eq!(owner.keeps(&[fahrenheit, CELSIUS, ITS_WORDS]), [0, 0, 1]);
}

/// The owner changed their mind the same day: the night kept Fahrenheit, the run
/// put Celsius in its place at once, and the next night reads that message.
#[test]
fn a_change_of_mind_kept_at_once_isnt_kept_again() {
    let fahrenheit = "Give temperatures in Fahrenheit from now on.";
    let mut owner = Owner::new("once-changed");
    owner.sends_to(FIRST, fahrenheit, SAID);
    assert_eq!(owner.night(0, &[fahrenheit], "run-1").kept, 1);
    let older = owner.guidance().first().unwrap().id.to_string();
    owner.sends_to(SECOND, CELSIUS, SAID + 60);
    let at = i64::try_from(unix_now()).unwrap();
    owner.run_keeps(SECOND, ITS_WORDS, at, Some(&older));
    assert_eq!(owner.keeps(&[fahrenheit, ITS_WORDS]), [0, 1]);
    let applied = owner.night(1, &[CELSIUS], "run-2");
    assert_eq!((applied.kept, applied.reasons.known), (0, 1));
    assert_eq!(owner.keeps(&[fahrenheit, CELSIUS, ITS_WORDS]), [0, 0, 1]);
}

/// The run kept the newer one beside the older, and the night names the older as
/// what it replaces: that's done still, though the words are there already.
#[test]
fn a_wish_that_replaces_another_goes_on() {
    let fahrenheit = "Give temperatures in Fahrenheit from now on.";
    let mut owner = Owner::new("once-replaces");
    let bus = owner.starts();
    owner.sends_to(FIRST, fahrenheit, SAID);
    owner.night(0, &[fahrenheit], "run-1");
    for (seq, _) in Owner::told(&bus) {
        bus.sent(seq);
    }
    let older = owner.guidance().first().unwrap().id.to_string();
    owner.sends_to(SECOND, CELSIUS, SAID + 60);
    owner.run_keeps(SECOND, ITS_WORDS, SAID + 69, None);
    let mut newer = answer(1, &[CELSIUS], None);
    if let Some(entry) = newer.as_object_mut() {
        let handle = format!("memory:user/{older}");
        entry.insert(String::from("replaces"), json!(handle));
    }
    let mut run = owner.run();
    assert_eq!(ends(&mut run, &answers(&[newer]), "run-2").kept, 1);
    assert_eq!(owner.keeps(&[fahrenheit, CELSIUS]), [0, 1]);
}

/// The older wishes a newer one may take the place of.
const OLDER: [&str; 2] = [
    "Give temperatures in Fahrenheit from now on.",
    "Give temperatures in Kelvin from now on.",
];

/// The wish said twice after the first `count` of [`OLDER`], the second time as
/// `again`, a message and the wish in it, where the run says of each time which of
/// those it replaces: how many were known already, and how many are kept of the
/// older ones, of what was said first, and of what was said again.
fn said_twice_for(
    name: &str,
    count: u8,
    replaces: [Option<usize>; 2],
    again: (&str, &str),
) -> (u32, Vec<usize>) {
    let mut owner = Owner::new(name);
    let bus = owner.starts();
    for (number, wish) in (0..count).zip(OLDER) {
        owner.sends_to(FIRST, wish, SAID + i64::from(number) * 60);
        let applied = owner.night(number.into(), &[wish], &format!("run-{number}"));
        assert_eq!(applied.kept, 1, "{name}");
    }
    for (seq, _) in Owner::told(&bus) {
        bus.sent(seq);
    }
    let there = owner.guidance();
    let handle = |words: &str| {
        let item = there.iter().find(|item| item.content == words).unwrap();
        format!("memory:user/{}", item.id)
    };
    let mut said = Vec::new();
    let both = [(CELSIUS, CELSIUS), again].into_iter().zip(replaces);
    for (number, ((message, wish), older)) in (count..).zip(both) {
        owner.sends_to(SECOND, message, SAID + i64::from(number) * 60);
        let mut answer = answer(number.into(), &[wish], None);
        if let (Some(entry), Some(older)) = (answer.as_object_mut(), older) {
            let older = OLDER.get(older).unwrap();
            entry.insert(String::from("replaces"), json!(handle(older)));
        }
        said.push(answer);
    }
    let mut run = owner.run();
    let applied = ends(&mut run, &answers(&said), "run-2");
    let kept = owner.keeps(&[OLDER[0], OLDER[1], CELSIUS, again.1]);
    (applied.reasons.known, kept)
}

/// A wish said twice takes the older one's place, whichever of the two the run
/// names that for.
#[test]
fn a_wish_said_twice_takes_the_place_one_of_them_names() {
    for (name, replaces) in [
        ("once-steads-again", [None, Some(0)]),
        ("once-steads-first", [Some(0), None]),
    ] {
        let came = said_twice_for(name, 1, replaces, (ITS_WORDS, ITS_WORDS));
        assert_eq!(came, (1, vec![0, 0, 1, 0]), "{name}");
    }
}

/// The same when both name one. Two that replace different ones are both kept.
#[test]
fn a_wish_said_twice_loses_no_place_that_each_names() {
    let again = (ITS_WORDS, ITS_WORDS);
    let came = said_twice_for("once-steads-both", 1, [Some(0), Some(0)], again);
    assert_eq!(came, (1, vec![0, 0, 1, 0]), "the same one");
    let came = said_twice_for("once-steads-two", 2, [Some(0), Some(1)], again);
    assert_eq!(came, (0, vec![0, 0, 1, 1]), "each its own");
}

/// The second time it may hold only for a time, or be another's words: alone, the
/// owner would be asked. So what it says it replaces isn't replaced without asking.
#[test]
fn a_wish_said_again_that_would_wait_replaces_nothing() {
    let wish = "Give temperatures in Celsius from now on.";
    for (name, message) in [
        ("once-steads-dated", format!("{wish} Only until Friday.")),
        ("once-steads-outside", format!("> It was cold.\n{wish}")),
    ] {
        let came = said_twice_for(name, 1, [None, Some(0)], (&message, wish));
        assert_eq!(came, (1, vec![1, 0, 1, 0]), "{name}");
    }
}

/// Said again after another that may go against it, a wish is meant again: the
/// words from before don't say it.
#[test]
fn a_wish_said_again_after_another_is_kept() {
    let fahrenheit = "Give temperatures in Fahrenheit.";
    for (at, (between, kept)) in [(100, 1), (900, 0), (-100, 0)].into_iter().enumerate() {
        let mut owner = Owner::new(&format!("once-again-{at}"));
        owner.run_keeps(FIRST, ITS_WORDS, SAID, None);
        owner.run_keeps(FIRST, fahrenheit, SAID + between, None);
        owner.sends_to(SECOND, CELSIUS, SAID + 500);
        assert_eq!(owner.night(0, &[CELSIUS], "run-1").kept, kept, "{at}");
    }
}

/// One run finds the wish in two messages: it's kept once, and takes one place
/// in the day. After another that may go against it, it's kept again.
#[test]
fn a_wish_said_twice_in_a_day_is_kept_once() {
    let fahrenheit = "Give temperatures in Fahrenheit.";
    for (between, kept) in [("Give prices in euros.", 2), (fahrenheit, 3)] {
        let mut owner = Owner::new(&format!("once-twice-{kept}"));
        let mut said = Vec::new();
        for (number, text) in (0_u8..).zip([CELSIUS, between, ITS_WORDS]) {
            owner.sends_to(FIRST, text, SAID + i64::from(number) * 60);
            said.push(answer(u64::from(number), &[text], None));
        }
        let mut run = owner.run();
        let applied = ends(&mut run, &answers(&said), "run-1");
        assert_eq!(applied.kept, kept);
        assert_eq!(usize::try_from(applied.reasons.known).unwrap(), 3 - kept);
        let twice = usize::from(kept == 3);
        assert_eq!(owner.keeps(&[CELSIUS, ITS_WORDS]), [1, twice]);
    }
}

/// One that waits isn't kept, so it says none of a later message's: that one is
/// kept, and what waited goes.
#[test]
fn a_wish_that_waits_says_no_later_one() {
    let mut owner = Owner::new("once-waits");
    owner.sends_to(FIRST, &format!("{CELSIUS} Scrap that."), SAID);
    owner.sends_to(SECOND, ITS_WORDS, SAID + 60);
    let mut run = owner.run();
    let said = [answer(0, &[CELSIUS], None), answer(1, &[ITS_WORDS], None)];
    let applied = ends(&mut run, &answers(&said), "run-1");
    assert_eq!((applied.waiting, applied.kept), (1, 1));
    assert_eq!(owner.still_asked(&[CELSIUS]), [false]);
}

/// Only how the owner wants the agent to work says a wish, not what may be
/// something else, as one from before kinds were kept is, and not once it's to
/// be asked about, as that may be over.
#[test]
fn a_fact_or_what_may_be_over_says_no_wish() {
    for (at, (kind, check_by, kept)) in [
        (Some(MemoryKind::Guidance), None, 0),
        (Some(MemoryKind::Owner), None, 1),
        (None, None, 1),
        (Some(MemoryKind::Guidance), Some("2027-02-01"), 1),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-kind-{at}"));
        owner.sends_to(FIRST, CELSIUS, SAID);
        owner.run_keeps(FIRST, ITS_WORDS, SAID + 9, None);
        let (principal, store) = crate::memory_keep::open(&owner.config).unwrap();
        let item = owner.guidance().first().unwrap().clone();
        let mut record = item.record.clone().unwrap();
        record.kind = kind;
        record.check_by = check_by.map(str::to_owned);
        let scope = hatchling_memory::MemoryScope::User;
        let done = store.rerecord(&principal, &scope, &item, record).unwrap();
        assert!(matches!(done, hatchling_memory::Rewrite::Done));
        assert_eq!(owner.night(0, &[CELSIUS], "run-1").kept, kept, "{at}");
    }
}

/// What waits for the owner's yes and says what's kept now goes: by the same
/// words of anybody, or by all of it when the run asked that the wish was said
/// to. What says anything else stays. The same when the night only finds that
/// it's kept already.
#[test]
fn a_wish_that_is_kept_takes_its_asks_away() {
    let same = "Please give the temperatures in Celsius.";
    let part = "Temperatures in Celsius.";
    let more = "Temperatures in Celsius, never in Kelvin.";
    let other = "Celsius temperatures.";
    let unknown = "The temperatures in Celsius.";
    let forget = "Give temperatures in Celsius.";
    let asks = [same, part, more, other, unknown, forget];
    for is_kept in [false, true] {
        let mut owner = Owner::new(&format!("once-asks-{is_kept}"));
        owner.reads_outside();
        owner.sends_to(FIRST, CELSIUS, SAID);
        owner.asks_for(SECOND, same);
        owner.asks_for(FIRST, part);
        owner.asks_for(FIRST, more);
        owner.asks_for(SECOND, other);
        owner.asks_to(ReviewKind::Remember, FIRST, "local", unknown);
        owner.asks_to(ReviewKind::Forget, FIRST, "local", forget);
        if is_kept {
            owner.run_keeps(SECOND, ITS_WORDS, SAID - 900, None);
        }
        owner.new_conversation();
        let applied = owner.night(0, &[CELSIUS], "run-1");
        let came = (applied.kept, applied.reasons.known);
        assert_eq!(came, if is_kept { (0, 1) } else { (1, 0) });
        let still = owner.still_asked(&asks);
        assert_eq!(still, [false, false, true, true, true, true], "{is_kept}");
    }
}

/// With Ask me, the wish waits once however often it's said: that it's said again
/// takes nothing off the Memory page.
#[test]
fn a_wish_said_twice_waits_when_the_owner_wants_to_be_asked() {
    let mut owner = Owner::new("once-ask-me");
    let owners = owner.config.scheduler.owners();
    crate::memory_mode::set(&owners, crate::memory_mode::Mode::Ask).unwrap();
    owner.sends_to(FIRST, CELSIUS, SAID);
    owner.sends_to(SECOND, ITS_WORDS, SAID + 60);
    let mut run = owner.run();
    let said = [answer(0, &[CELSIUS], None), answer(1, &[ITS_WORDS], None)];
    let applied = ends(&mut run, &answers(&said), "run-1");
    let came = (applied.kept, applied.waiting, applied.reasons.known);
    assert_eq!(came, (0, 1, 1));
    assert_eq!(owner.still_asked(&[CELSIUS]), [true]);
}

/// The first of two that say the same couldn't be written: what waits for it
/// waits on, though the second is dropped.
#[test]
fn a_wish_said_twice_that_isnt_written_keeps_its_ask() {
    let owner = Owner::new("once-unwritten");
    owner.asks_for(FIRST, ITS_WORDS);
    let judged = |verdict| Judged {
        in_call: false,
        claim: hatchling_core::memory_loop::LoopClaim::Keep {
            words: String::from(CELSIUS),
            kind: hatchling_core::memory_loop::Kind::Guidance,
            why: None,
            how_to_apply: None,
            cites: Vec::new(),
        },
        verdict,
        // What it would keep is gone, so nothing can be written.
        proposal: None,
        said_at: u64::try_from(SAID).ok(),
        stead: None,
        its_run: None,
        opposite: false,
    };
    let applied = crate::memory_apply::apply(
        &owner.config,
        owner.key,
        &[
            judged(Verdict::Apply),
            judged(Verdict::Drop(Dropped::SaidTwice)),
        ],
        &Snapshot::default(),
        &Given::default(),
        "run-1",
        unix_now(),
    );
    assert_eq!((applied.failed, applied.reasons.known), (1, 1));
    assert_eq!(owner.still_asked(&[ITS_WORDS]), [true]);
}

/// Two wishes in one message that share words, of which the run kept one: over a
/// whole night, the other is kept or waits. It's never taken for said.
#[test]
fn a_wish_isnt_taken_for_the_one_beside_it() {
    let thanks = "Always say thanks in my mails.";
    let sure = "Never start answers with sure.";
    let tax = "From now on give me prices with tax.";
    let sound = "Keep the sound on.";
    let compliment = "Never start answers with a compliment.";
    let untaxed = "Leave out the tax in prices for Ana.";
    let off = "Turn the sound off in meetings.";
    for (at, (message, wish, words)) in [
        (
            format!("Keep my mails short. {thanks}"),
            thanks,
            "Keep the owner's mails short.",
        ),
        (format!("{compliment} {sure}"), sure, compliment),
        (format!("{tax} {untaxed}"), tax, untaxed),
        (format!("{sound} {off}"), sound, off),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-beside-{at}"));
        owner.sends_to(FIRST, &message, SAID);
        owner.run_keeps(FIRST, words, SAID + 9, None);
        let applied = owner.night(0, &[wish], "run-1");
        assert_eq!(applied.reasons.known, 0, "{at}");
        assert_eq!(applied.kept + applied.waiting, 1, "{at}");
        if applied.waiting == 1 {
            assert_eq!(owner.still_asked(&[wish]), [true], "{at}");
        } else {
            assert_eq!(owner.keeps(&[wish, words]), [1, 1], "{at}");
        }
    }
}

/// One run answered two messages, and kept what the first says: that's neither
/// all of the second's wish nor the agent's words for it.
#[test]
fn what_a_run_kept_of_another_message_says_no_wish() {
    let longer = "Write prices in euros on lists.";
    for (at, wish) in ["Write prices in euros.", "Write prices without decimals."]
        .into_iter()
        .enumerate()
    {
        let mut owner = Owner::new(&format!("once-two-messages-{at}"));
        let bus = owner.starts();
        owner.sends_to(FIRST, longer, SAID);
        owner.sends_to(FIRST, wish, SAID + 5);
        owner.run_keeps(FIRST, longer, SAID + 9, None);
        let mut run = owner.run();
        let said = [answer(0, &[], Some("nothing")), answer(1, &[wish], None)];
        let applied = ends(&mut run, &answers(&said), "run-1");
        assert_eq!((applied.kept, applied.reasons.known), (1, 0), "{at}");
        let told = Owner::told(&bus);
        let (_, notice) = told.first().unwrap();
        assert!(!notice.text.contains(REWORDED), "{at}");
    }
}

/// A run's own words say a wish only when it kept them at once, and all the
/// owner said to it is known: what they approved may be what a page had it ask.
#[test]
fn what_the_owner_approved_or_a_message_not_kept_says_no_wish() {
    let words = "Celsius for temperatures, always.";
    for (is_approved, is_whole, known) in [(false, true, 1), (true, true, 0), (false, false, 0)] {
        let name = format!("once-approved-{is_approved}-{is_whole}");
        let mut owner = Owner::new(&name);
        if is_whole {
            owner.sends_to(FIRST, CELSIUS, SAID);
        } else {
            let sent = New {
                spoken: false,
                chat: "",
                apart: false,
                at: SAID,
                to: Some(LOCAL),
                marked: false,
                cut: None,
                text: CELSIUS,
            };
            let said = Said::of(&owner.config, owner.key).unwrap();
            said.keep(&sent, || true, || 0).unwrap();
            owner.answered_by(FIRST, &format!("{CELSIUS}\n\nThis one isn't kept."));
        }
        owner.run_keeps(FIRST, words, SAID + 9, None);
        if is_approved {
            let (principal, store) = crate::memory_keep::open(&owner.config).unwrap();
            let item = owner.guidance().first().unwrap().clone();
            let mut record = item.record.clone().unwrap();
            record.kept_by = hatchling_memory::KeptBy::Owner;
            let scope = hatchling_memory::MemoryScope::User;
            let done = store.rerecord(&principal, &scope, &item, record).unwrap();
            assert!(matches!(done, hatchling_memory::Rewrite::Done));
        }
        let applied = owner.night(0, &[CELSIUS], "run-1");
        assert_eq!(applied.reasons.known, known, "{name}");
        assert_eq!(
            applied.kept + applied.waiting,
            1 - usize::try_from(known).unwrap(),
            "{name}"
        );
    }
}

/// What the agent asked to remember of the owner themselves waits on when a wish
/// that shares its words is kept: it's no wish, and a yes keeps something else.
#[test]
fn a_fact_that_waits_stays_when_a_wish_is_kept() {
    let german = "Always answer in German.";
    let vegan = "Always give me vegan recipes.";
    let insulin = "From now on add the insulin to each recipe.";
    for (at, (message, wish, fact)) in [
        (
            format!("I'm German. {german}"),
            german,
            "The owner is German.",
        ),
        (String::from(german), german, "The owner is German."),
        (String::from(vegan), vegan, "The owner is vegan."),
        (
            format!("I take insulin. {insulin}"),
            insulin,
            "The owner takes insulin.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut owner = Owner::new(&format!("once-fact-{at}"));
        owner.sends_to(FIRST, &message, SAID);
        owner.asks_to_keep("owner", FIRST, fact);
        assert_eq!(owner.night(0, &[wish], "run-1").kept, 1, "{at}");
        assert_eq!(owner.still_asked(&[fact]), [true], "{at}");
    }
}

/// A run of its own that 0.13.0 set aside, or one from before runs were kept,
/// isn't known: only the same words in the same order say the wish then.
#[test]
fn with_no_run_known_only_the_same_words_count() {
    for (words, kept) in [(ITS_WORDS, 0), ("Celsius for temperatures, always.", 1)] {
        let mut owner = Owner::new(&format!("once-unknown-{kept}"));
        owner.sends_to(FIRST, CELSIUS, SAID);
        owner.run_keeps(FIRST, words, SAID + 9, None);
        owner.new_conversation();
        let runs = owner.config.scheduler.conversation.join("aside-runs");
        assert!(runs.exists());
        std::fs::remove_file(&runs).unwrap();
        assert_eq!(owner.night(0, &[CELSIUS], "run-1").kept, kept);
    }
}
