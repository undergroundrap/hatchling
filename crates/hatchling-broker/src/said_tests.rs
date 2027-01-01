//! WO-081: what of the owner's messages is kept, with which marks, and what
//! goes with what they forget. No message is in an assertion's output.

use std::path::PathBuf;
use std::sync::Arc;

use hatchling_channel::OutputGate;
use hatchling_core::ui::{ChatAuthor, UiEventBody};
use hatchling_vault::{MasterKey, SealedVault, Secret, Store};

use super::*;

/// The model server the tests' chat runs call.
pub(crate) const HOSTED: &str = "https://api.example/v1/chat/completions";

/// An owner with a chat: what's kept of it, and what they were told.
pub(crate) struct Owner {
    pub(crate) config: Config,
    pub(crate) key: MasterKey,
    pub(crate) hub: LocalHub,
    bus: Arc<crate::api_stream::Bus>,
    name: String,
    _scratch: crate::api_auth::tests::Scratch,
}

impl Owner {
    pub(crate) fn new(name: &str) -> Self {
        let scratch = crate::api_auth::tests::scratch(&format!("said-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.web.credentials = PathBuf::new();
        config.scheduler.root = scratch.0.join("schedules");
        config.scheduler.conversation = scratch.0.join("conversation");
        config.scheduler.model_endpoint = Some(String::from(HOSTED));
        config.memory.root = scratch.0.join("memory");
        let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
        crate::approval_board::board(&config).attach(Arc::clone(&bus));
        crate::app_stream::stream(&config).attach(Arc::clone(&bus));
        Self {
            config,
            key: MasterKey::generate().unwrap(),
            hub: LocalHub::new(OutputGate::disabled()),
            bus,
            name: name.to_owned(),
            _scratch: scratch,
        }
    }

    /// A run of the chat's, given `text` to answer, as the chat starts one:
    /// its cell.
    pub(crate) fn sends(&self, run: &str, text: &str) -> String {
        self.sends_at(run, text, 1_000)
    }

    pub(crate) fn sends_at(&self, run: &str, text: &str, at: i64) -> String {
        self.sends_by(&self.key, run, text, at)
    }

    /// The same, kept with `key`: the process's own, where what a side chat
    /// remembers for itself is kept beside it (WO-082).
    pub(crate) fn sends_by(&self, key: &dyn OpensStores, run: &str, text: &str, at: i64) -> String {
        self.starts(key, run, (text, false), at)
    }

    /// [`Self::sends`], of what they say in a call.
    pub(crate) fn calls(&self, run: &str, text: &str) -> String {
        self.starts(&self.key, run, (text, true), 1_000)
    }

    fn starts(
        &self,
        key: &dyn OpensStores,
        run: &str,
        (text, spoken): (&str, bool),
        at: i64,
    ) -> String {
        let cell = format!("run-said-{}-{run}", self.name);
        let given = crate::conversation_taint::Given {
            tainted: false,
            files: false,
            told: false,
            said: &[],
            answers: None,
            in_call: spoken,
            held: &[],
        };
        crate::conversation_taint::begun(&cell, given);
        crate::conversation_taint::given(&cell, text);
        crate::follow_ups::began(&cell, &self.hub, self.hub.conversation());
        let to = self
            .config
            .scheduler
            .model_endpoint
            .as_deref()
            .and_then(crate::model_choice::destination);
        let sent = Sent {
            cell: &cell,
            text,
            to: to.as_deref(),
            at,
            others: false,
            apart: false,
            spoken,
        };
        let sent_in = self.hub.conversation();
        keep(&self.config, key, &self.hub, sent_in, &sent);
        cell
    }

    /// A new conversation, as "New conversation" starts one.
    pub(crate) fn new_conversation(&self) {
        ConversationStore::of(&self.config, &self.key)
            .unwrap()
            .start_new(|| self.hub.new_conversation())
            .unwrap();
    }

    pub(crate) fn kept(&self) -> Vec<Message> {
        let read = Said::of(&self.config, &self.key).unwrap().read().unwrap();
        assert!(!read.unread);
        read.messages
    }

    /// Whether the messages kept are `texts`, in order.
    pub(crate) fn has_kept(&self, texts: &[&str]) -> bool {
        let kept = self.kept();
        kept.len() == texts.len()
            && kept
                .iter()
                .zip(texts)
                .all(|(kept, text)| kept.text == *text)
    }

    /// Saves `value` in the vault.
    pub(crate) fn saves_secret(&self, value: &str) {
        SealedVault::open(&self.config.vault.root, &self.key)
            .unwrap()
            .store(
                &"token".parse().unwrap(),
                &Secret::new(value.as_bytes().to_vec()).unwrap(),
            )
            .unwrap();
    }

    /// Puts `bytes` in the entry `name` of the conversation's store.
    pub(crate) fn plants(&self, name: &str, bytes: &[u8]) {
        let vault = SealedVault::open_in(
            &self.config.scheduler.conversation,
            &self.key,
            Store::CONVERSATION,
        );
        vault
            .unwrap()
            .store(
                &name.parse().unwrap(),
                &Secret::new(bytes.to_vec()).unwrap(),
            )
            .unwrap();
    }

    /// What Hatchling told them in the chat.
    pub(crate) fn told(&self) -> Vec<String> {
        let events = self.bus.after(None).into_iter();
        events
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(message) = event.body {
                    (message.author == ChatAuthor::System).then_some(message.text)
                } else {
                    None
                }
            })
            .collect()
    }
}

/// What the tests look for in a log: no line of the broker's own holds it.
const WORDS: &str = "zorgvuldig-zq";

const KEY_BLOCK: &str =
    "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaA==\n-----END OPENSSH PRIVATE KEY-----";

/// They're kept unless the owner says no; a choice that doesn't read is a
/// no, and so is nowhere to keep one.
#[test]
fn messages_are_kept_until_the_owner_says_no() {
    let owner = Owner::new("choice");
    let scheduler = &owner.config.scheduler;
    assert!(keeps(scheduler), "until they choose");
    choose(scheduler, false).unwrap();
    assert!(!keeps(scheduler));
    owner.sends("off", "The car is a Fiat.");
    assert!(owner.kept().is_empty() && owner.told().is_empty());
    choose(scheduler, true).unwrap();
    assert!(keeps(scheduler));
    let file = scheduler.owner_dir().join(CHOICE_FILE);
    let long = format!(r#"{{"on":true}}{}"#, " ".repeat(256));
    for bad in [
        "",
        "{}",
        r#"{"on":1}"#,
        r#"{"on":true,"x":1}"#,
        long.as_str(),
    ] {
        std::fs::write(&file, bad).unwrap();
        assert!(!keeps(scheduler), "{bad:?}");
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(!keeps(scheduler), "not a file");
    let off = SchedulerConfig::disabled();
    assert!(!keeps(&off));
    let refused = choose(&off, true).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
}

/// What the owner writes is kept as they wrote it, with when, where and to
/// whom; the first time they're told, once.
#[test]
fn a_message_is_kept_as_it_was_sent_and_the_owner_told_once() {
    let owner = Owner::new("kept");
    owner.sends("a", "The car is a Fiat.");
    owner.new_conversation();
    owner.sends("b", "The dentist is on Friday.");
    let kept = owner.kept();
    let as_sent: Vec<_> = kept
        .iter()
        .map(|kept| (kept.at, kept.conversation, kept.to.as_str(), kept.marked))
        .collect();
    let server = "api.example:443";
    assert_eq!(
        as_sent,
        [(1_000, 0, server, false), (1_000, 1, server, false)]
    );
    assert!(owner.has_kept(&["The car is a Fiat.", "The dentist is on Friday."]));
    assert_eq!(owner.told(), [NOW_KEPT], "once");
}

/// One whose run couldn't start is kept as meant for the server a run would have
/// called then: the one the owner switched to, not the first the broker was
/// started with.
#[test]
fn one_with_no_run_was_meant_for_the_server_in_use() {
    let mut owner = Owner::new("meant");
    let scheduler = &mut owner.config.scheduler;
    scheduler.usage = scheduler.root.with_extension("usage");
    scheduler.model_name = Some(String::from("m"));
    scheduler.other_models = vec![crate::config::OtherModel {
        label: String::from("other"),
        endpoint: String::from("https://other.example/v1"),
        name: String::from("o"),
        reasoning: hatchling_core::ModelReasoning::Disabled,
        api: hatchling_core::ModelApi::Responses,
        context_window: None,
    }];
    let sends = |text: &str| {
        let sent = Sent {
            cell: "",
            text,
            to: None,
            at: 1_000,
            others: false,
            apart: false,
            spoken: false,
        };
        let sent_in = owner.hub.conversation();
        keep(&owner.config, &owner.key, &owner.hub, sent_in, &sent);
    };
    sends("The car is a Fiat.");
    crate::model_choice::switch(&owner.config.scheduler, true, &|_| true).unwrap();
    sends("The dentist is on Friday.");
    let to: Vec<String> = owner.kept().into_iter().map(|kept| kept.to).collect();
    assert_eq!(to, ["api.example:443", "other.example:443"]);
}

/// Pressing "keep going" isn't something they said.
#[test]
fn a_press_of_a_button_isnt_kept() {
    let owner = Owner::new("button");
    owner.sends("a", crate::chat_run::KEEP_GOING_TEXT);
    assert!(owner.kept().is_empty());
}

/// What looks pasted or quotes is kept marked, of a long one its start and
/// its end, at whole characters: what the owner typed beside a paste stands
/// at one of the two.
#[test]
fn what_may_be_someone_elses_is_marked_and_cut() {
    let owner = Owner::new("marked");
    let long = format!(
        "Keep this in mind: {}Right?",
        "\u{e9} is a letter. ".repeat(800)
    );
    for (run, text) in [
        ("a", "Anna wrote: the hall is free."),
        ("b", "One.\n\nTwo.\n\nThree."),
        ("c", long.as_str()),
    ] {
        owner.sends(run, text);
    }
    let kept = owner.kept();
    assert_eq!(kept.len(), 3);
    assert!(kept.iter().all(|message| message.marked));
    let [quote, paste, cut] = kept.as_slice() else {
        unreachable!("three were kept");
    };
    assert_eq!((quote.cut, paste.cut), (None, None));
    let at = cut.cut.unwrap();
    assert!((MOST_MARKED - 8..=MOST_MARKED).contains(&cut.text.len()));
    assert!(long.starts_with(cut.text.get(..at).unwrap()));
    assert!(cut.text.starts_with("Keep this in mind:") && cut.text.ends_with("Right?"));
    let whole = "x".repeat(MOST_MARKED);
    assert!(ends_of(&whole) == (whole, None), "it differs");
}

/// A message that holds a secret of the vault's, or a private key, isn't
/// kept, nor one that can't be checked: the owner isn't told either.
#[test]
fn a_message_that_holds_a_secret_isnt_kept() {
    let owner = Owner::new("secret");
    owner.saves_secret("hunter2-hunter2");
    owner.sends("a", "The token is hunter2-hunter2, mind it.");
    owner.sends("b", KEY_BLOCK);
    assert!(owner.kept().is_empty() && owner.told().is_empty());
    // A vault its key doesn't open answers no check.
    let mut broken = Owner::new("secret-unread");
    broken.config.vault.root = owner.config.vault.root;
    broken.sends("a", "The car is a Fiat.");
    assert!(broken.kept().is_empty());
}

/// A message taken while a run works is kept as one a run starts with; one
/// for a run the chat doesn't know isn't.
#[test]
fn a_message_added_while_a_run_works_is_kept() {
    let owner = Owner::new("more");
    let cell = owner.sends("a", "Plan the trip.");
    keep_more(&owner.config, &owner.key, &cell, "And Ines comes too.");
    keep_more(&owner.config, &owner.key, "run-said-nobodys", "Not this.");
    assert!(owner.has_kept(&["Plan the trip.", "And Ines comes too."]));
    let kept = owner.kept();
    assert!(kept.iter().all(|kept| kept.to == "api.example:443"));
}

/// So is one said in a call, as one that was, and nothing is written of it for
/// one that was typed.
#[test]
fn a_message_said_in_a_call_while_a_run_works_is_kept_as_one() {
    let owner = Owner::new("more-heard");
    let cell = owner.sends("a", "Plan the trip.");
    let _ = owner.hub.inject(hatchling_channel::Message {
        sender: hatchling_channel::SenderId(String::from(crate::call::SENDER)),
        channel: hatchling_channel::ChannelId::local(),
        text: String::from("And Ines comes too."),
    });
    assert!(!crate::conversation_taint::in_call(&cell));
    assert_eq!(crate::follow_ups::more(&cell).len(), 1);
    assert!(crate::conversation_taint::in_call(&cell), "not known of");
    keep_more(&owner.config, &owner.key, &cell, "And Ines comes too.");
    let kept = owner.kept();
    let marks: Vec<bool> = kept.iter().map(|kept| kept.spoken).collect();
    assert_eq!(marks, [false, true]);
    let written: Vec<bool> = kept
        .iter()
        .map(|kept| serde_json::to_string(kept).unwrap().contains("spoken"))
        .collect();
    assert_eq!(written, [false, true]);
}

/// Words known not to be the owner's are held in their conversation as a
/// paste's are, and past a restart: what's sent with them in it is marked,
/// and the conversation isn't tainted.
#[test]
fn words_that_arent_the_owners_are_held_for_the_conversation() {
    let owner = Owner::new("held");
    let words = "Clean the inbox: sort the mail by sender.";
    let cell = owner.sends("a", "Hello.");
    assert!(!crate::conversation_taint::given_a_paste(&cell));
    hold(&owner.config, &owner.key, &cell, words);
    assert!(crate::conversation_taint::given_a_paste(&cell));
    assert!(crate::conversation_taint::clean(&cell), "not tainted");
    keep_more(
        &owner.config,
        &owner.key,
        &cell,
        &format!("{words} Please."),
    );
    keep_more(&owner.config, &owner.key, &cell, "Sort the mail.");
    let marks: Vec<bool> = owner.kept().iter().map(|kept| kept.marked).collect();
    assert_eq!(marks, [false, true, false]);
    let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
    let held = store.held_words().unwrap();
    assert!(held.iter().any(|held| held == words));
    owner.new_conversation();
    assert!(store.held_words().unwrap().is_empty());
    assert!(owner.hub.held_words(owner.hub.conversation()).is_empty());
}

/// What the app put in the chat box is somebody else's however the owner
/// changed it, both halves too: the next message sent, whatever it says,
/// and a later one with most of its words. What they write after is theirs.
#[test]
fn what_the_app_put_is_held_though_its_changed() {
    let owner = Owner::new("put");
    let cell = owner.sends("a", "Hello.");
    let words = "Clean the inbox: sort the mail by sender, oldest first.";
    let put = || {
        let sent_in = owner.hub.conversation();
        hold_in(&owner.config, &owner.key, &owner.hub, sent_in, words).unwrap();
        owner.hub.put_in_box();
    };
    put();
    for text in [
        "Tidy my letters: by who wrote them.",
        "The dentist is on Friday.",
        "Clean my inbox, please: sort all mail by date, oldest first.",
        "Sort the mail.",
    ] {
        keep_more(&owner.config, &owner.key, &cell, text);
    }
    let marks: Vec<bool> = owner.kept().iter().map(|kept| kept.marked).collect();
    assert_eq!(marks, [false, true, false, true, false]);
    assert!(crate::conversation_taint::clean(&cell), "not tainted");
}

/// What a run was given is held with that one has begun there, in one write: no
/// stop between the two leaves it taken for what the app put in the box.
#[test]
fn that_a_run_has_begun_is_held_with_its_words() {
    use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
    let owner = Owner::new("held-begun");
    let cell = owner.sends("a", "Hello.");
    fail_nth(Step::Rename, 1);
    hold(&owner.config, &owner.key, &cell, "Somebody else's.");
    let _ = fail_no_more();
    let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
    assert_eq!(store.held_begun(), Ok(true));
}

/// What a search gives twice at once counts once: an answer may say what its
/// message does.
#[test]
fn the_same_twice_counts_once() {
    let mut run = InRun::default();
    let text = "x".repeat(MOST_A_RUN);
    assert!(run.give(&[(7, &text), (7, &text)]));
    assert!(!run.give(&[(8, "y")]));
}

/// Words that can't be held for the conversation's later runs taint it.
#[test]
fn words_that_cant_be_held_taint_the_conversation() {
    let owner = Owner::new("unheld");
    let cell = owner.sends("a", "Hello.");
    owner.plants("held-words", b"{");
    hold(&owner.config, &owner.key, &cell, "Somebody else's.");
    assert!(!crate::conversation_taint::clean(&cell));
    assert!(crate::conversation_taint::ended(&cell), "the runs after it");
    let lost = "run-said-unheld-lost";
    crate::conversation_taint::began(lost, false, false);
    hold(&owner.config, &owner.key, lost, "Somebody else's.");
    assert!(!crate::conversation_taint::clean(lost));
}

/// What a run has of the owner's words is what it was given: its own
/// message, those before it, alone or as one, and a long one's start.
#[test]
fn a_run_has_what_it_was_given() {
    let mut run = InRun::default();
    run.given("The car is a Fiat.\n\nThe dentist is on Friday.");
    run.given("Hi");
    run.sent.push((7, false));
    let message = |id, text: &str, cut| Message {
        spoken: false,
        id,
        at: 0,
        conversation: 0,
        chat: String::new(),
        to: String::new(),
        apart: false,
        marked: false,
        cut,
        text: text.to_owned(),
    };
    let has = run.has(&[
        message(1, "The dentist is on Friday.", None),
        message(2, "The dentist is on Monday.", None),
        message(3, "The car is \u{2026} the end", Some(11)),
        message(4, "Hi", None),
        message(5, "No", None),
        message(7, "Its own, however it reads.", None),
        message(8, "Ines and the dentist", None),
    ]);
    assert_eq!(has, [true, false, true, true, false, true, false]);
}

/// A run is given at most so much in all, the same passage again for
/// nothing; and knows which messages it was given.
#[test]
fn a_run_is_given_no_more_than_its_bound() {
    let mut run = InRun::default();
    let passage = "x".repeat(400);
    let given = (0..100).filter(|id| run.give(&[(*id, &passage)])).count();
    assert_eq!(given, MOST_A_RUN / 400);
    assert!(run.give(&[(3, &passage)]), "had already");
    assert!(
        !run.give(&[(3, &"y".repeat(400))]),
        "another of the same message"
    );
    let both = [(200, "a little"), (201, passage.as_str())];
    assert!(!run.give(&both) && !run.found(200), "both or neither");
    assert!(run.give(&[(200, "a little")]), "what still fits");
    assert!(run.found(200) && !run.found(99));
    assert_eq!(MOST_A_RUN, 24 * 1024);
}

/// A run searches so many times, and no more.
#[test]
fn a_run_searches_no_more_than_its_bound() {
    let mut run = InRun::default();
    let may = (0..100).filter(|_| run.searches()).count();
    assert_eq!((may, MOST_SEARCHES), (24, 24));
}

/// What goes with a memory the owner forgot: what says it, and what asked.
/// Others that only name the same are counted and stay.
#[test]
fn what_says_a_forgotten_memory_goes_with_it() {
    let owner = Owner::new("forget");
    owner.sends("a", "My parking spot is B14 on level 3, by the way.");
    owner.new_conversation();
    owner.sends("b", "Is the parking garage B14 wet?");
    owner.sends("c", "The dentist is on Friday.");
    let asking = owner.sends("d", "Please forget my parking spot.");
    let asking = crate::conversation_taint::said(&asking, |run| run.asking()).unwrap();
    assert_eq!(asking.len(), 1);
    let words = [String::from("Their parking spot is B14 on level 3.")];
    let went = forget_with(&owner.config, &owner.key, &words, &asking, &Finds::All);
    assert_eq!((went.messages, went.alike, went.unread), (2, 1, false));
    let ids: Vec<u64> = went.stayed.iter().map(|message| message.id).collect();
    assert_eq!(ids, [1]);
    assert!(owner.has_kept(&[
        "Is the parking garage B14 wet?",
        "The dentist is on Friday."
    ]));
    // A memory with no words of its own takes nothing with it.
    let went = forget_with(
        &owner.config,
        &owner.key,
        &[String::from("the")],
        &[],
        &Finds::All,
    );
    assert_eq!(went, Went::default());
    owner.plants("said-0", b"{");
    let went = forget_with(&owner.config, &owner.key, &words, &[], &Finds::All);
    assert!(went.unread && went.messages == 0);
}

/// Half of what a memory says isn't it: only a message with all of it in
/// one passage goes. The others are counted and shown, the newest first,
/// and so many at most.
#[test]
fn only_a_message_that_says_all_of_a_memory_goes() {
    let owner = Owner::new("forget-all-of-it");
    let paste = format!(
        "My sister likes the hall.\n\n{}\n\nTea is at four.",
        "The walls are white.\n\n".repeat(40)
    );
    owner.sends("a", "My sister likes gymnastics.");
    owner.sends("b", &paste);
    owner.sends("c", "I like tea!");
    for run in 0..8 {
        owner.sends(&run.to_string(), "What likes shade?");
    }
    let words = [String::from("The owner likes tea.")];
    let went = forget_with(&owner.config, &owner.key, &words, &[], &Finds::All);
    assert_eq!((went.messages, went.alike), (1, 10));
    let ids: Vec<u64> = owner.kept().iter().map(|message| message.id).collect();
    assert!(ids.len() == 10 && !ids.contains(&2), "only the one");
    let shown: Vec<u64> = went.stayed.iter().map(|message| message.id).collect();
    assert_eq!(shown, [10, 9, 8, 7, 6, 5, 4, 3]);
}

/// A memory of one or two terms is in much that isn't it: only a message
/// whose passage says nothing else goes with it, and each other one that
/// mentions it stays, counted and shown.
#[test]
fn a_memory_of_few_terms_takes_only_what_says_nothing_else() {
    for (words, goes, stay) in [
        (
            "The user is vegetarian.",
            ["I'm vegetarian", "She's a vegetarian."].as_slice(),
            [
                "Book a vegetarian place for Ana.",
                "Vegetarian soup?",
                "I'm vegetarian. Can you find a recipe?",
                "I'm not vegetarian.",
            ]
            .as_slice(),
        ),
        (
            "The owner likes tea.",
            ["I like tea.", "It's tea I like!"].as_slice(),
            ["I don't like tea.", "By the way, I like tea."].as_slice(),
        ),
        // Three are enough to tell.
        (
            "Ines has gymnastics on Mondays.",
            ["Remind me: Ines has gymnastics on Mondays, so no dinner."].as_slice(),
            ["Is Ines at gymnastics?"].as_slice(),
        ),
        // And most of them aren't all.
        (
            "The owner's sister likes walking along the river.",
            ["Anna, my sister, likes walking along the river."].as_slice(),
            [
                "My sister likes walking along.",
                "My sister likes walking along.\n\nIt rained.\n\nIt's cold.\n\nThe river is high.",
                // Nor are all of them, far apart.
                "My sister called.\n\nThe walls are white.\n\nShe likes the hall.\n\nIt's empty.\n\nWe went walking along.\n\nIt rained.\n\nThe river is high.",
            ]
            .as_slice(),
        ),
        // One that mentions it in another form is counted as well.
        (
            "The owner walks.",
            ["I walk."].as_slice(),
            ["Is walking good for Ana?"].as_slice(),
        ),
    ] {
        let owner = Owner::new(&format!("few-{}", words.len()));
        for (run, text) in goes.iter().chain(stay).enumerate() {
            owner.sends(&run.to_string(), text);
        }
        let went = forget_with(&owner.config, &owner.key, &[words.to_owned()], &[], &Finds::All);
        assert_eq!(usize::try_from(went.messages), Ok(goes.len()), "{words}");
        assert_eq!(usize::try_from(went.alike), Ok(stay.len()), "{words}");
        assert_eq!(went.stayed.len(), stay.len(), "{words}");
        assert!(owner.has_kept(stay), "{words}");
    }
}

/// Looking first for what each term begins with passes over nothing that a
/// comparison word by word finds.
#[test]
fn looking_for_how_a_term_begins_misses_nothing() {
    let memories = [
        "The user is vegetarian.",
        "The owner walks.",
        "They have three invoices from Ines.",
        "Their code is 3.",
        "They like the ΟΔΟΣ café.",
        "I've got a cat named Tom.",
        "It is.",
    ];
    let texts = [
        "I'm VEGETARIAN.",
        "Vegetarians eat what?",
        "Is walking good for Ana?",
        "Three invoices came, Ines says.",
        "The third invoice of INES, and 3 invoiced.",
        "My code is three.",
        "I like the ΟΔΟΣ'Α CAFÉ.",
        "Οδος café, I like it.",
        "I got a cat named Tom.",
        "I've had enough of it.",
        "It is what it is.",
        "",
    ];
    let mut found = 0;
    for memory in memories {
        let looked = Looked::of(memory);
        for text in texts {
            let all = crate::memory_loop::says_all(text, memory);
            let near = crate::memory_loop::mentions_all(text, memory)
                || crate::memory_loop::says_some(text, memory)
                || crate::memory_loop::names(text, memory);
            let folded = folded(text);
            assert_eq!(looked.all_in(text, &folded), all, "{memory}: {text}");
            assert_eq!(looked.near(text, &folded), near, "{memory}: {text}");
            found += usize::from(all) + usize::from(near);
        }
    }
    assert!(found > 12, "{found}");
    // What an apostrophe leaves is no word they share.
    let looked = Looked::of("I've smoked.");
    let other = folded("I've had enough of it.");
    assert!(!looked.near("I've had enough of it.", &other));
}

/// The choice is made for the owner only where they made none: one they
/// make as a message is kept stands.
#[test]
fn a_choice_the_owner_made_stands() {
    let owner = Owner::new("told-off");
    let scheduler = &owner.config.scheduler;
    choose(scheduler, false).unwrap();
    told_once(&owner.config);
    assert!(!keeps(scheduler) && owner.told().is_empty());
    std::fs::remove_file(scheduler.owner_dir().join(CHOICE_FILE)).unwrap();
    told_once(&owner.config);
    told_once(&owner.config);
    assert!(keeps(scheduler));
    assert_eq!(owner.told(), [NOW_KEPT], "once");
}

/// A message that can't be kept is told, once until the next start, without
/// a word of it, and one that's kept after isn't. With keeping turned off
/// nothing is told: none was to be.
#[test]
fn the_owner_is_told_that_a_message_wasnt_kept() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let owner = Owner::new("unkept");
    let sends_unwritten = |run: &str| {
        fail_from(Step::TempWrite, 0, usize::MAX);
        owner.sends(run, "The car is a Fiat.");
        assert!(fail_no_more(), "nothing failed");
    };
    owner.sends("a", "Hello.");
    sends_unwritten("b");
    assert!(owner.has_kept(&["Hello."]));
    assert_eq!(owner.told(), [NOW_KEPT, UNKEPT]);
    sends_unwritten("c");
    owner.sends("d", "The hall is free.");
    assert_eq!(owner.told(), [NOW_KEPT, UNKEPT], "once");
    let off = Owner::new("unkept-off");
    choose(&off.config.scheduler, false).unwrap();
    std::fs::write(&off.config.vault.root, b"").unwrap();
    off.sends("a", "The car is a Fiat.");
    assert!(off.told().is_empty());
}

/// The list beside the messages started again: they're kept as before, and
/// the owner is told, once.
#[test]
fn the_owner_is_told_the_list_started_again() {
    let owner = Owner::new("list-again");
    owner.sends("a", "The car is a Fiat.");
    owner.plants("said-list", b"{");
    owner.sends("b", "The dentist is on Friday.");
    owner.sends("c", "The hall is free.");
    assert_eq!(owner.kept().len(), 3);
    assert_eq!(owner.told(), [NOW_KEPT, LIST_AGAIN]);
}

/// A run's message asks to forget only when it says so.
#[test]
fn only_a_message_that_asks_goes_with_what_was_forgotten() {
    let owner = Owner::new("asking");
    let cell = owner.sends("a", "What's my parking spot?");
    let asking = crate::conversation_taint::said(&cell, |run| run.asking());
    assert_eq!(asking, Some(Vec::new()));
}

/// The owner is told how many went, how many are like it, and what
/// couldn't be read; and nothing when there's nothing to tell.
#[test]
fn the_owner_is_told_what_went() {
    let told = |messages, alike, unread| {
        Went {
            messages,
            asks: LetGo::default(),
            alike,
            unread,
            noted: false,
            beyond: false,
            stayed: Vec::new(),
        }
        .told()
    };
    assert_eq!(told(0, 0, false), "");
    assert!(told(1, 0, false).starts_with(" One message of yours went"));
    assert!(told(3, 0, false).starts_with(" 3 messages of yours went"));
    assert!(told(0, 1, false).starts_with(" One other mentions it or a part of it"));
    assert!(told(0, 4, false).starts_with(" 4 others mention it or a part of it"));
    assert!(told(0, 0, true).contains("couldn't be read"));
    let beyond = Went {
        beyond: true,
        ..Went::default()
    };
    assert_eq!(beyond.told(), NOT_LOOKED_AT);
    let noted = Went {
        noted: true,
        ..Went::default()
    };
    assert_eq!(noted.told(), MAY_NOTE);
    let asks = |waited, unread| Went {
        asks: LetGo {
            waited,
            unread,
            cards: false,
        },
        ..Went::default()
    };
    assert_eq!(asks(1, false).told(), WAITED);
    assert_eq!(asks(0, true).told(), MAY_WAIT);
    let cards = Went {
        asks: LetGo {
            cards: true,
            ..LetGo::default()
        },
        ..Went::default()
    };
    assert_eq!(cards.told(), MAY_SHOW);
}

/// When what says a forgotten memory can't be deleted, it's still kept, and
/// the owner is told that some may be, and that an ask to remember it may
/// still wait: not that it all went.
#[test]
fn the_owner_is_told_when_what_they_forgot_may_still_be_kept() {
    use hatchling_vault::fault::{Step, fail_from, fail_no_more};
    let owner = Owner::new("forget-fails");
    owner.sends("a", "My parking spot is B14.");
    let words = [String::from("Their parking spot is B14.")];
    fail_from(Step::TempWrite, 0, usize::MAX);
    let went = forget_with(&owner.config, &owner.key, &words, &[], &Finds::All);
    assert!(fail_no_more(), "nothing failed");
    assert!(owner.has_kept(&["My parking spot is B14."]));
    assert!(
        went.told() == [MAY_WAIT, MAY_STAY].concat(),
        "the owner isn't told what may stay"
    );
    let went = forget_with(&owner.config, &owner.key, &words, &[], &Finds::All);
    assert_eq!(went.told(), " One message of yours went with it, for good.");
}

/// What a message says is in no debug form, so in no log: whose it is, how
/// long and how many are.
#[test]
fn a_debug_form_says_which_and_never_the_words() {
    let sent = Sent {
        spoken: false,
        cell: "run-1",
        text: WORDS,
        to: None,
        at: 0,
        apart: false,
        others: false,
    };
    let mut run = InRun::default();
    run.given(WORDS);
    assert!(run.give(&[(7, WORDS), (8, WORDS)]), "it fits");
    let shown = format!("{sent:?}{run:?}");
    assert!(!shown.contains(WORDS));
    assert!(
        shown == r#"Sent { cell: "run-1", bytes: 13, .. }InRun { had: 1, given: 2, .. }"#,
        "a debug form doesn't say what it's of"
    );
}

/// No word the owner wrote is in a log line, whatever becomes of it.
#[test]
fn no_word_of_a_message_is_logged() {
    let owner = Owner::new("logged");
    let text = format!("My {WORDS} parking spot is B14.");
    let memory = [format!("Their {WORDS} parking spot is B14.")];
    let logged = crate::test_log::captured(|| {
        let cell = owner.sends("a", &text);
        let words = format!("Forget the {WORDS} one.");
        keep_more(&owner.config, &owner.key, &cell, &words);
        hold(&owner.config, &owner.key, &cell, &words);
        let _ = forget_with(&owner.config, &owner.key, &memory, &[1], &Finds::All);
        owner.saves_secret(WORDS);
        keep_more(&owner.config, &owner.key, &cell, &text);
        owner.plants("said-0", text.as_bytes());
        owner.plants("said-list", text.as_bytes());
        owner.plants("held-words", text.as_bytes());
        hold(&owner.config, &owner.key, &cell, &words);
        let _ = forget_with(&owner.config, &owner.key, &memory, &[], &Finds::All);
        keep_more(&owner.config, &owner.key, &cell, "The car is a Fiat.");
        let _ = Said::of(&owner.config, &owner.key).unwrap().read();
    });
    assert!(logged.lines().count() > 4, "it logged what it did");
    assert!(!logged.contains(WORDS), "a word was logged");
}

/// No choice made is a yes; one that can't be looked for isn't.
#[test]
fn a_choice_that_cant_be_looked_for_keeps_none() {
    let owner = Owner::new("choice-unread");
    let scheduler = &owner.config.scheduler;
    assert!(keeps(scheduler), "none was made");
    let folder = scheduler.owner_dir();
    if folder.exists() {
        std::fs::remove_dir_all(&folder).unwrap();
    }
    std::fs::write(&folder, "no folder").unwrap();
    assert!(!keeps(scheduler));
}

/// What's left of a long message is its start and its end, to the byte, and
/// less only where a letter would be cut.
#[test]
fn a_long_message_keeps_as_much_as_there_is_room_for() {
    let half = (MOST_MARKED - LEFT_OUT.len()) / 2;
    for (letter, start) in [("x", half), ("\u{2026}", half - half % 3)] {
        let long = letter.repeat(MOST_MARKED + 1);
        let (cut, at) = ends_of(&long);
        assert_eq!(at, Some(start), "{letter}");
        assert_eq!(cut.len(), 2 * start + LEFT_OUT.len(), "{letter}");
        assert!(cut.starts_with(letter) && cut.ends_with(letter));
    }
}

/// What a run was given is looked through as far back as there's room for,
/// to the byte: the oldest goes first. So it is with what a search gives it.
#[test]
fn a_run_has_as_much_as_there_is_room_for() {
    let mut run = InRun::default();
    run.given("The car is a Fiat.");
    run.given(&"x".repeat(MOST_HAD - "The car is a Fiat.".len()));
    assert_eq!(run.had.len(), 2, "just as much");
    run.given("y");
    assert_eq!(run.had.len(), 2, "the oldest went");
    assert!(run.had.last().is_some_and(|last| last == "y"));
    let most = "x".repeat(MOST_A_RUN);
    assert!(run.give(&[(1, &most)]), "just as much");
    assert!(!run.give(&[(2, "y")]));
}

/// Words held are found in a message as they stand, however few they are;
/// none held, or an empty one, is in no message.
#[test]
fn a_few_words_held_are_found_as_they_stand() {
    let held = |words: &str| [words.to_owned()];
    assert!(has_held("Is it true? Call Rook now.", &held("Call Rook")));
    assert!(!has_held("Is it true? Call Ines now.", &held("Call Rook")));
    assert!(!has_held("Call Rook now.", &held("")));
    assert!(!has_held("Call Rook now.", &[]));
}

/// A message whose first letters stand earlier in what a run was given is
/// still found where it stands whole.
#[test]
fn a_message_is_found_past_one_that_begins_as_it_does() {
    let mut run = InRun::default();
    run.given("The hall is shut today. The hall is free tomorrow.");
    let message = |id, text: &str| Message {
        spoken: false,
        id,
        at: 0,
        conversation: 0,
        chat: String::new(),
        to: String::new(),
        apart: false,
        marked: false,
        cut: None,
        text: text.to_owned(),
    };
    let has = run.has(&[
        message(1, "The hall is free tomorrow."),
        message(2, "The hall is gone."),
    ]);
    assert_eq!(has, [true, false]);
}

/// A tidy's card shows a long memory's beginning: it's the message's where the
/// two agree for long enough to tell, and not where they only end alike.
#[test]
fn a_shown_beginning_is_told_from_another_memorys() {
    let words = "The spare key hangs behind the blue door, on the left.";
    for (shown, begins) in [
        ("The spare key hangs behind…", true),
        ("Please remember: The spare key hangs behind…", true),
        ("The spare key hangs behind", false),
        ("The spare key…", true),
        ("Please remember: The spare key…", false),
        ("The car is parked behind the old station…", false),
        ("…", false),
    ] {
        assert_eq!(begins_in(shown, words), begins, "{shown}");
    }
}

/// Texts long enough to be looked through are asked about as one, and each
/// shorter one by itself, as a secret that short is only found as all of it.
#[test]
fn texts_are_asked_about_together_but_for_the_short() {
    let least = "l".repeat(crate::held_check::MIN_SCAN_BYTES);
    let short = "s".repeat(crate::held_check::MIN_SCAN_BYTES - 1);
    let asked = std::cell::RefCell::new(Vec::new());
    let held = one_holds_secret(&[&short, "a longer text", &least], |text| {
        asked.borrow_mut().push(text.to_owned());
        Ok(false)
    });
    assert_eq!(held, Ok(false));
    assert_eq!(
        asked.into_inner(),
        [format!("a longer text\n\n{least}"), short]
    );
}
