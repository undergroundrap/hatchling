//! WO-081 where there are side chats (WO-078): the owner's messages are one
//! list, whose each says its chat, and what a chat has besides is its own.
//! No message is in an assertion's output.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use hatchling_core::MemoryResult;
use hatchling_core::conversation::{Bounds, ChatExchange};
use hatchling_core::ui::{ReviewItem, ReviewOp, ReviewResult, SaidOp, SaidResult};
use hatchling_vault::fault::{Step, fail_from, fail_no_more, fail_nth};
use hatchling_vault::{SealedVault, Secret, Store};

use super::*;
use crate::api_ops::{NEW_CONVERSATION_FORGOTTEN, NEW_CONVERSATION_KEPT};
use crate::config::{MemoryAction, MemoryGrant};
use crate::conversation_store::said::Said;
use crate::conversation_store::side::Side;
use crate::in_flight::Note;
use crate::memory_keep::ProposedIn;
use crate::said_search::{Asks, search};

/// The run at work in every chat [`Chat::has_all`] is asked of.
const AT_WORK: &str = "run-0123456789abcdef0123456789abcdef";

const HELD: &str = "Somebody else's words.";

/// A chat of the owner's, as its runs have it.
struct Chat<'w> {
    config: Config,
    key: &'w MasterKey,
    hub: LocalHub,
    /// As the app names it.
    id: String,
    talk: std::cell::RefCell<Conversation>,
}

impl Chat<'_> {
    fn store(&self) -> ConversationStore<'_> {
        ConversationStore::of(&self.config, self.key).unwrap()
    }

    /// The owner writes `text` there, and a run is given it: its cell.
    fn writes(&self, text: &str) -> String {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let cell = format!("run-said-sides-{}", RUNS.fetch_add(1, Ordering::Relaxed));
        crate::conversation_taint::began(&cell, false, false);
        crate::conversation_taint::given(&cell, text);
        let sent_in = self.hub.conversation();
        crate::follow_ups::began(&cell, &self.hub, sent_in);
        let sent = crate::said::Sent {
            spoken: false,
            cell: &cell,
            text,
            to: Some("api.example:443"),
            at: now(),
            others: false,
            apart: false,
        };
        crate::said::keep(&self.config, self.key, &self.hub, sent_in, &sent);
        cell
    }

    /// The run `run` answered `text`: whether it's kept.
    fn answered(&self, text: &str, run: Option<&str>) -> bool {
        let mut talk = self.talk.borrow_mut();
        let exchange = ChatExchange {
            user: text.to_owned(),
            assistant: String::from("Yes."),
        };
        talk.push(exchange, &Bounds::LEAST);
        let kept = self.store().keep_if(|| true, &talk, run, None, None);
        kept.unwrap()
    }

    /// The owner writes `text` there, and it's answered.
    fn says(&self, text: &str) {
        self.writes(text);
        assert!(self.answered(text, None));
    }

    /// What a run there keeps of the owner in `text`: its id.
    fn remembers(&self, text: &str) -> String {
        let at = u64::try_from(now()).unwrap();
        let proposal = crate::memory_proposal::Asked::about_owner(text);
        let proposal = crate::memory_proposal::check(&proposal, at).unwrap();
        let record = hatchling_memory::KeptRecord::owner_words(at);
        let kept = crate::memory_keep::keep_as(&self.config, &proposal, record, now(), None);
        let Ok(crate::memory_keep::Keeping::Kept { id }) = kept else {
            unreachable!("it wasn't kept");
        };
        id.to_string()
    }

    /// Of each kind that deleting them all takes: a message, its exchange,
    /// a run at work on another, and words held.
    fn has_all(&self, text: &str) {
        self.says(text);
        let note = Note::new(AT_WORK, "At work.", 100);
        self.store().begin_in_flight(&note, || false).unwrap();
        self.store().hold_if(|| true, HELD).unwrap();
    }

    /// The numbers of the exchanges a loop over this chat would read whose
    /// words are `text`, and of any others.
    fn loop_reads(&self, text: &str) -> (Vec<u64>, usize) {
        let read = self.store().for_loop().unwrap();
        let of = read.iter().filter(|(_, read)| read.exchange.user == text);
        let these: Vec<u64> = of.map(|(number, _)| *number).collect();
        let others = read.len() - these.len();
        (these, others)
    }

    /// What the run in `cell` finds for `query`, and whether it's of another
    /// chat.
    fn finds(&self, cell: &str, query: &str) -> Vec<(String, bool)> {
        let found = self.searches(cell, query);
        let hits = found.own.into_iter().chain(found.pasted);
        hits.map(|hit| (hit.text, hit.elsewhere)).collect()
    }
}

impl<'w> Chat<'w> {
    /// What the run in `cell` is told of a search for `query`.
    fn searches(&self, cell: &str, query: &str) -> hatchling_core::SaidFound {
        let asks = Asks { cell, own: true };
        search(
            &self.config,
            self.key,
            asks,
            (query, Timestamp::now()),
            &mut crate::chat_picks::Reads::now(&self.config, self.key),
        )
        .unwrap()
    }

    /// It, as its runs have it once the owner made it separate (WO-082).
    fn separate(&self, world: &World<'w>) -> Self {
        let separate = ChatMemory::Separate;
        world.sides.set_memory(&self.id, separate, &[]).unwrap();
        let mut config = self.config.clone();
        config.memory.own = Some(crate::config::OwnMemory {
            conversation: config.memory.root.with_file_name("own"),
            chat: self.id.clone(),
        });
        Self {
            config,
            key: self.key,
            hub: self.hub.clone(),
            id: self.id.clone(),
            talk: self.talk.clone(),
        }
    }

    /// What a run answering the owner there finds of all there is, sorted.
    fn finds_all(&self) -> Vec<String> {
        let cell = self.writes("Hello.");
        let found = self.finds(&cell, "Olsen");
        let mut texts: Vec<String> = found.into_iter().map(|(text, _)| text).collect();
        texts.sort_unstable();
        texts
    }
}

/// Has `act` use a broker with a main chat and two side chats, in this order.
fn sides(name: &str, act: impl FnOnce(&World<'_>, &[Chat<'_>; 3])) {
    let set = |config: &mut Config| {
        config.scheduler.model_endpoint = Some(String::from(crate::said::tests::HOSTED));
    };
    world_set(name, set, |world| {
        let chat = |id: String, side: Option<Side>| {
            let mut config = world.config.clone();
            config.scheduler.side_chat = side.as_ref().map(|side| side.id.clone());
            // Sealed with the runs' own key, so not in the world's stores.
            config.memory.root = config.vault.root.with_file_name("memory");
            std::fs::create_dir_all(&config.memory.root).unwrap();
            config.memory.grants = [MemoryAction::Propose, MemoryAction::Recall]
                .map(|action| MemoryGrant {
                    scope: String::from("user"),
                    action,
                })
                .to_vec();
            Chat {
                config,
                key: world.master,
                hub: side.map_or_else(|| world.hub.clone(), |side| side.hub),
                id,
                talk: std::cell::RefCell::new(Conversation::default()),
            }
        };
        let side = |title: &str| {
            let id = world.open(title);
            chat(id.clone(), world.sides.get(&id))
        };
        let (taxes, trip) = (side("Taxes"), side("Trip"));
        act(world, &[chat(String::from(LOCAL_CHAT), None), taxes, trip]);
    });
}

/// Puts `bytes` in the entry `name` of the conversations' store at `root`.
fn plant(root: &std::path::Path, key: &MasterKey, name: &str, bytes: &[u8]) {
    let vault = SealedVault::open_in(root, key, Store::CONVERSATION).unwrap();
    let secret = Secret::new(bytes.to_vec()).unwrap();
    vault.store(&name.parse().unwrap(), &secret).unwrap();
}

impl World<'_> {
    /// Whether the messages kept are `texts`, in order, and all of them read.
    fn has_kept(&self, texts: &[&str]) -> bool {
        let read = Said::of(self.config, self.key).unwrap().read().unwrap();
        let kept: Vec<&str> = read.messages.iter().map(|kept| &*kept.text).collect();
        !read.unread && kept == texts
    }

    fn of_the_messages(&self, op: SaidOp) -> SaidResult {
        let UiActionResult::Said { outcome } = self.does(&UiAction::ManageSaid { op }) else {
            unreachable!("the owner is turned away")
        };
        outcome
    }

    /// Whether the Memory page says that some may be left that aren't
    /// listed, and the chat of each that is.
    fn page(&self) -> (bool, Vec<String>) {
        let all = SaidOp::List {
            find: None,
            after: None,
        };
        let SaidResult::Listed {
            messages, unread, ..
        } = self.of_the_messages(all)
        else {
            unreachable!("they can't be listed")
        };
        let of = messages.into_iter().map(|message| message.chat_id);
        (unread, of.collect())
    }

    fn starts_anew(&self, chat: &Chat<'_>, forget: bool) {
        let new = UiAction::NewConversation {
            chat_id: chat.id.clone(),
            idea: None,
            forget,
        };
        let chat_id = chat.id.clone();
        let started = UiActionResult::ConversationStarted { chat_id };
        assert_eq!(self.does(&new), started);
        chat.talk.replace(Conversation::default());
    }

    /// The entries named `what` there are, of any chat.
    fn entries(&self, what: &str) -> usize {
        self.left_of(what).len()
    }

    fn waiting(&self) -> Vec<ReviewItem> {
        let ReviewResult::Listed { items } =
            crate::review_queue::handle(self.config, self.key, &ReviewOp::List)
        else {
            unreachable!("they can't be listed")
        };
        items
    }
}

/// What the owner writes in any chat is in one list, each with its chat, and
/// a run in any finds all of it, told which were written in another. They're
/// told once that it's kept, where they first wrote.
#[test]
fn what_is_written_in_each_chat_is_found_from_all() {
    sides("said-sides-list", |world, chats| {
        let texts = [
            "Ines Olsen has gymnastics on Mondays.",
            "Our accountant is called Ines Olsen.",
            "Ines Olsen comes along to Lisbon.",
        ];
        for (chat, text) in chats.iter().zip(texts).rev() {
            chat.writes(text);
        }
        for (chat, own) in chats.iter().zip(texts) {
            let cell = chat.writes("Hello.");
            let found = chat.finds(&cell, "Ines Olsen");
            assert_eq!(found.len(), 3);
            let is_told = |(text, elsewhere): &(String, bool)| *elsewhere == (text != own);
            assert!(found.iter().all(is_told), "one is said to be of another");
        }
        let [main, taxes, trip] = chats.each_ref().map(|chat| chat.id.clone());
        let newest_first = [&trip, &taxes, &main, &main, &taxes, &trip].map(String::clone);
        assert_eq!(world.page(), (false, Vec::from(newest_first)));
        for id in [&taxes, &trip] {
            let own = world.left_of(&format!("{id}-said-"));
            let named = |name: &String| name.ends_with("-open") || name.ends_with("-noted");
            assert!(own.iter().all(named), "{own:?}");
        }
        let told = String::from(crate::said::NOW_KEPT);
        assert_eq!(world.said(), [(trip, ChatAuthor::System, told)]);
    });
}

/// The first message kept, in a side chat, closes nothing of the main chat's
/// to the night's reading: what was said there before any was kept is read,
/// and so is what comes after.
#[test]
fn a_side_chats_first_message_leaves_the_mains_to_be_read() {
    sides("said-sides-first", |world, [main, taxes, _]| {
        let (before, after) = ("The hall is free.", "The dentist is on Friday.");
        assert!(main.answered(before, None));
        // Nothing was noted by a version from before messages were kept.
        for noted in ["said-open", "said-noted"] {
            let _ = std::fs::remove_file(world.config.scheduler.conversation.join(noted));
        }
        taxes.says("Our accountant is called Vera.");
        assert_eq!(main.loop_reads(before), (vec![0], 0));
        main.says(after);
        assert_eq!(main.loop_reads(after), (vec![1], 1));
        assert_eq!(taxes.loop_reads(before), (vec![], 1), "its own alone");
    });
}

/// "Delete everything" is of every chat: the messages, the exchanges that
/// wait to be read, the one each chat's run at work will make, and the words
/// held. What's said after is read as before.
#[test]
fn deleting_them_all_reaches_every_chat() {
    sides("said-sides-all", |world, chats| {
        for chat in chats {
            chat.has_all(&format!("Written in {}.", chat.id));
        }
        assert_eq!(
            world.of_the_messages(SaidOp::ForgetAll),
            SaidResult::Forgotten
        );
        assert!(world.has_kept(&[]));
        assert_eq!((world.page(), world.entries("going")), ((false, vec![]), 0));
        for chat in chats {
            assert_eq!(chat.store().for_loop().unwrap().len(), 0, "{}", chat.id);
            assert_eq!(chat.store().held_words().unwrap().len(), 0, "{}", chat.id);
            assert!(chat.answered("At work.", Some(AT_WORK)));
            assert_eq!(chat.store().for_loop().unwrap().len(), 0, "{}", chat.id);
            chat.says("The hall is free.");
            assert_eq!(chat.loop_reads("The hall is free."), (vec![2], 0));
        }
    });
}

/// A deletion of all finds the run at work in each chat, also one it isn't
/// finished beside: what each makes is read by no loop, though another's
/// ended meanwhile, and what comes after is.
#[test]
fn deleting_them_all_knows_the_run_at_work_in_each_chat() {
    for is_done in [true, false] {
        sides(&format!("said-sides-at-work-{is_done}"), |world, chats| {
            let runs = [0, 1, 2].map(|nth| format!("run-{nth:032x}"));
            for (chat, run) in chats.iter().zip(&runs) {
                chat.says("The hall is free.");
                let note = Note::new(run, "At work.", 100);
                chat.store().begin_in_flight(&note, || false).unwrap();
            }
            if !is_done {
                fail_from(Step::Remove, 0, usize::MAX);
            }
            let done = world.of_the_messages(SaidOp::ForgetAll) == SaidResult::Forgotten;
            assert_eq!((done, fail_no_more()), (is_done, !is_done));
            for (chat, run) in chats.iter().zip(&runs) {
                assert!(chat.answered("At work.", Some(run)));
                let read = chat.store().for_loop().unwrap().len();
                assert_eq!(read, 0, "{is_done}: {}", chat.id);
            }
            for chat in chats {
                chat.says("The car is a Fiat.");
                assert_eq!(chat.loop_reads("The car is a Fiat."), (vec![2], 0));
            }
        });
    }
}

/// A deletion of all whose notes don't say how far they reach hides nothing
/// said after it in any chat: a message in a side chat ends what it covers of
/// the messages, which are one list, and each chat's next exchange what it
/// covers there.
#[test]
fn a_deletion_without_an_end_hides_nothing_said_after_it_in_a_side_chat() {
    sides("said-sides-endless", |world, [main, taxes, trip]| {
        for chat in [main, taxes, trip] {
            chat.says("The hall is free.");
        }
        let root = &world.config.scheduler.conversation;
        for side in [None, Some(&taxes.id), Some(&trip.id)] {
            let name = side.map_or_else(|| "said-going".into(), |id| format!("{id}-said-going"));
            plant(root, world.master, &name, b"{}");
        }
        let reads = |text: &str| [main, taxes, trip].map(|chat| chat.loop_reads(text).0.len());
        assert_eq!(reads("The hall is free."), [0; 3]);
        let cell = taxes.writes("My aunt is called Vera.");
        assert_eq!(main.finds(&cell, "hall free").len(), 0);
        let asks = main.writes("Who is my aunt?");
        assert_eq!(main.finds(&asks, "aunt Vera").len(), 1);
        for chat in [main, taxes, trip] {
            assert!(chat.answered("The car is a Fiat.", None));
        }
        assert_eq!(reads("The car is a Fiat."), [1; 3]);
        assert_eq!(reads("The hall is free."), [0; 3], "what was there");
        assert!(world.page().0, "some may be left");
    });
}

/// That a message couldn't be kept is told in the chat it was written in.
#[test]
fn a_message_not_kept_is_told_of_where_it_was_written() {
    sides("said-sides-unkept", |world, [_, taxes, _]| {
        taxes.writes("Hello.");
        fail_from(Step::TempWrite, 0, usize::MAX);
        taxes.writes("The car is a Fiat.");
        assert!(fail_no_more(), "nothing failed");
        let last = world.said().pop().unwrap();
        assert!(last.0 == taxes.id && last.2 == crate::said::UNKEPT);
    });
}

/// Whichever removal fails, in whichever chat, nothing that was there is
/// given to a run or read at night, the page says that some may be left, and
/// asked again it's done.
#[test]
fn deleting_them_all_part_way_leaves_nothing_of_any_chat_to_learn() {
    let mut failed = 0;
    for nth in 0.. {
        let mut fired = false;
        sides(&format!("said-sides-part-{nth}"), |world, chats| {
            for chat in chats {
                chat.has_all("The hall is free.");
            }
            fail_nth(Step::Remove, nth);
            let done = world.of_the_messages(SaidOp::ForgetAll);
            fired = fail_no_more();
            let is_done = done == SaidResult::Forgotten;
            assert!(is_done || fired, "{nth}: nothing failed");
            failed += usize::from(!is_done);
            assert_eq!(world.page().0, !is_done, "{nth}");
            for chat in chats {
                assert_eq!(chat.store().for_loop().unwrap().len(), 0, "{nth}");
                let cell = chat.writes("Hello.");
                assert_eq!(chat.finds(&cell, "hall free").len(), 0, "{nth}");
            }
            let again = world.of_the_messages(SaidOp::ForgetAll);
            assert_eq!(again, SaidResult::Forgotten, "{nth}");
            assert_eq!(world.page(), (false, vec![]), "{nth}");
        });
        if !fired {
            break;
        }
    }
    assert!(failed > 6, "{failed}");
}

/// Deleting a side chat deletes what the owner wrote in it, and nothing they
/// wrote in another. What its run still takes, or was given of somebody
/// else's, is written nowhere once it's deleted.
#[test]
fn a_deleted_side_chats_messages_go_with_it() {
    sides("said-sides-gone", |world, [main, taxes, trip]| {
        for chat in [main, taxes, trip] {
            chat.has_all(&format!("Written in {}.", chat.id));
        }
        world.delete(&taxes.id);
        taxes.writes("Written late.");
        let sent_in = taxes.hub.conversation();
        let more = "More that somebody wrote.";
        crate::said::hold_in(&taxes.config, taxes.key, &taxes.hub, sent_in, more).unwrap();
        assert_eq!(taxes.store().held_words(), Ok(vec![String::from(HELD)]));
        world.sides.finish(&taxes.id);
        assert_eq!(world.left_of(&taxes.id), [""; 0]);
        let left = [main, trip].map(|chat| format!("Written in {}.", chat.id));
        assert!(world.has_kept(&left.each_ref().map(String::as_str)));
        for (chat, text) in [main, trip].into_iter().zip(&left) {
            assert_eq!(chat.loop_reads(text), (vec![0], 0));
            assert_eq!(chat.store().held_words(), Ok(vec![String::from(HELD)]));
        }
        // Not one more, from a run that ends after all of it went.
        taxes.writes("Written last.");
        assert_eq!(world.left_of(&taxes.id), [""; 0]);
        assert!(world.has_kept(&left.each_ref().map(String::as_str)));
    });
}

/// A side chat isn't gone while messages can't be read that may be its own:
/// the owner is told, and the next start does the rest. Those of a page that
/// was lost hold up nothing.
#[test]
fn messages_that_cant_be_read_hold_up_a_deleted_chat_till_they_can() {
    let going = |world: &World<'_>| -> usize {
        let store = ConversationStore::of(world.config, world.key).unwrap();
        store.side_chats().unwrap().len()
    };
    sides("said-sides-unread", |world, [main, taxes, _]| {
        main.writes("The hall is free.");
        taxes.writes("The dentist is on Friday.");
        let page = world.config.scheduler.conversation.join("said-0");
        let was = std::fs::read(&page).unwrap();
        std::fs::write(&page, b"unread").unwrap();
        world.delete(&taxes.id);
        world.sides.finish(&taxes.id);
        let told = world.said().pop().unwrap();
        assert_eq!(told.2, stayed("its name and its messages"));
        assert_eq!(going(world), 2);
        std::fs::write(&page, was).unwrap();
        let started = SideChats::at_start(world.config, world.key, world.hub);
        assert_eq!((started.all().len(), going(world)), (1, 1));
        assert!(world.has_kept(&["The hall is free."]));
    });
    sides("said-sides-lost", |world, [main, taxes, _]| {
        // Three to two pages.
        for chat in [main, main, taxes] {
            chat.writes(&"word ".repeat(2600));
        }
        std::fs::remove_file(world.config.scheduler.conversation.join("said-0")).unwrap();
        world.delete(&taxes.id);
        world.sides.finish(&taxes.id);
        assert_eq!(going(world), 1);
        assert_eq!(world.page(), (false, vec![]));
    });
}

/// "Delete what I wrote in this one" is about the chat it's pressed in, a
/// side chat or the main one, though each is in its first conversation. A
/// new conversation without it takes nothing of any chat. Each is told in
/// its own chat.
#[test]
fn what_i_wrote_in_this_one_is_of_the_chat_its_pressed_in() {
    sides("said-sides-this", |world, [main, taxes, trip]| {
        for chat in [main, taxes, trip] {
            chat.has_all(&format!("Written in {}.", chat.id));
        }
        let texts = [main, trip].map(|chat| format!("Written in {}.", chat.id));
        let [of_main, of_trip] = texts.each_ref().map(String::as_str);
        world.starts_anew(taxes, true);
        assert!(world.has_kept(&[of_main, of_trip]));
        assert_eq!(taxes.store().for_loop().unwrap().len(), 0);
        assert_eq!(taxes.store().held_words(), Ok(vec![]));
        assert_eq!(main.loop_reads(of_main), (vec![0], 0));
        assert_eq!(main.store().held_words().unwrap().len(), 1);
        world.starts_anew(main, false);
        assert!(world.has_kept(&[of_main, of_trip]));
        assert_eq!(main.loop_reads(of_main), (vec![0], 0), "set aside");
        main.says("The hall is free.");
        world.starts_anew(main, true);
        assert!(world.has_kept(&[of_main, of_trip]));
        assert_eq!(main.loop_reads(of_main), (vec![0], 0));
        assert_eq!(trip.loop_reads(of_trip), (vec![0], 0));
        assert_eq!(trip.store().held_words().unwrap().len(), 1);
        let told: Vec<(String, String)> = world
            .said()
            .into_iter()
            .skip(1)
            .map(|(chat, _, text)| (chat, text))
            .collect();
        let expected = [
            (&taxes.id, NEW_CONVERSATION_FORGOTTEN),
            (&main.id, NEW_CONVERSATION_KEPT),
            (&main.id, NEW_CONVERSATION_FORGOTTEN),
        ];
        assert_eq!(told, expected.map(|(id, text)| (id.clone(), text.into())));
    });
}

/// One message deleted takes its exchange from its own chat alone: another
/// chat's of the same number, that says the same, is read as before. What
/// says a forgotten memory goes from every chat's.
#[test]
fn a_deleted_messages_exchange_goes_from_its_own_chat() {
    sides("said-sides-one", |world, [main, taxes, trip]| {
        let text = "The dentist is on Friday.";
        for chat in [main, taxes, trip] {
            chat.says(text);
        }
        // The second message is the first side chat's.
        let one = SaidOp::Forget {
            id: String::from("said/1"),
        };
        assert_eq!(world.of_the_messages(one), SaidResult::Forgotten);
        assert_eq!(world.page().1, [trip.id.clone(), main.id.clone()]);
        let read = [main, taxes, trip].map(|chat| chat.loop_reads(text).0.len());
        assert_eq!(read, [1, 0, 1]);
        let said = Said::of(world.config, world.key).unwrap();
        said.forget_what_says(|_| false, move |said| said == text, &|_| true)
            .unwrap();
        let read = [main, taxes, trip].map(|chat| chat.loop_reads(text).0.len());
        assert_eq!(read, [0; 3]);
    });
}

/// The run in `cell` of `chat`, answering `ask`, asks to forget `id`.
fn forgets(chat: &Chat<'_>, cell: &str, ask: &str, id: &str) -> MemoryResult {
    forgets_given(chat, cell, (ask, &BTreeSet::new()), id)
}

/// [`forgets`], of a run that was given the memories `given`.
fn forgets_given(
    chat: &Chat<'_>,
    cell: &str,
    (ask, given): (&str, &BTreeSet<String>),
    id: &str,
) -> MemoryResult {
    let mut config = chat.config.clone();
    config.scheduler.followup = Some(crate::FollowupScope {
        root: config.scheduler.root.clone(),
        run: String::from(AT_WORK),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: String::from(ask),
    });
    let from = ProposedIn {
        run: Some(String::from(AT_WORK)),
        chat: Some(chat.id.clone()),
    };
    crate::memory_forget::forget_asked(&config, Some(chat.key), (cell, true), id, &from, given)
}

/// A message that a run in one chat deletes, at the owner's word there or
/// once they said yes, may be another chat's, and they're told in the chat
/// that asked.
#[test]
fn a_message_deleted_from_a_side_chat_is_told_there() {
    let ask = "Please forget my parking spot.";
    for waits in [false, true] {
        sides(&format!("said-sides-forget-{waits}"), |world, chats| {
            let [main, taxes, _] = chats;
            main.writes("My parking spot is B14 on level 3.");
            let cell = taxes.writes(ask);
            if waits {
                crate::conversation_taint::unheld(&cell);
            }
            assert_eq!(taxes.finds(&cell, "B14 level").len(), 1);
            let asked = forgets(taxes, &cell, ask, "said/0");
            if waits {
                assert_eq!(asked, MemoryResult::Proposed);
                let last = world.said().pop().unwrap();
                assert!(last.0 == taxes.id && last.2.contains("delete the message"));
                let op = ReviewOp::Decide {
                    item_id: world.waiting().pop().unwrap().item_id,
                    approve: true,
                };
                let _ = crate::review_queue::handle(&main.config, world.key, &op);
            } else {
                assert_eq!(asked, MemoryResult::Forgotten);
            }
            assert!(world.has_kept(&[]), "it, and the one that asked");
            let last = world.said().pop().unwrap();
            assert!(last.0 == taxes.id && last.2.starts_with("Deleted the message"));
        });
    }
}

/// Two chats ask for the same deletion, and the first is deleted: it still
/// waits, with the message that asked for it cited, and says so to the chat
/// that's left.
#[test]
fn a_deletion_two_chats_asked_for_keeps_what_it_cites() {
    let ask = "Please forget my parking spot.";
    sides("said-sides-both", |world, [main, taxes, trip]| {
        main.writes("My parking spot is B14 on level 3.");
        for chat in [taxes, trip] {
            let cell = chat.writes(ask);
            crate::conversation_taint::unheld(&cell);
            chat.finds(&cell, "B14 level");
            assert_eq!(forgets(chat, &cell, ask, "said/0"), MemoryResult::Proposed);
        }
        let cited = |item: &ReviewItem| -> Vec<String> {
            let cites = item.evidence.iter();
            cites
                .filter(|it| it.starts_with("said/"))
                .cloned()
                .collect()
        };
        let before = world.waiting().pop().unwrap();
        assert_eq!(cited(&before), ["said/1"]);
        world.delete(&taxes.id);
        world.sides.finish(&taxes.id);
        let after = world.waiting();
        let [item] = after.as_slice() else {
            unreachable!("{} wait", after.len())
        };
        assert_eq!(cited(item), ["said/1"]);
        assert!(!item.evidence.iter().any(|it| it.contains(&taxes.id)));
        let op = ReviewOp::Decide {
            item_id: item.item_id.clone(),
            approve: true,
        };
        let _ = crate::review_queue::handle(&main.config, world.key, &op);
        assert_eq!(world.page().1, [&*trip.id], "the first chat's went");
        assert_eq!(world.said().pop().unwrap().0, trip.id);
    });
}

/// The owner's messages in a chat kept separate are found in it alone, and it
/// finds no other's (WO-082). Once it shares, what was written in it while it
/// was separate is found by no run, not one of its own, which reaches what
/// every chat shares; what was written while it shared is found again.
/// With a list that can't be read, no side chat's is found from another, nor
/// anything of another from a side chat.
#[test]
fn what_is_written_in_a_separate_chat_is_found_there_alone() {
    let texts = [
        "1 Ines Olsen has gymnastics on Mondays.",
        "2 Our accountant is called Olsen.",
        "3 Mister Olsen comes along to Lisbon.",
        "4 The surprise is for Olsen.",
        "5 The other one is for Olsen too.",
    ];
    let of = |numbers: &[usize]| -> Vec<String> {
        let these = numbers.iter().map(|number| texts.get(number - 1).unwrap());
        these.map(|text| String::from(*text)).collect()
    };
    sides("said-sides-apart", |world, [main, taxes, trip]| {
        for (chat, text) in [main, taxes, trip].into_iter().zip(texts) {
            chat.writes(text);
        }
        let apart = trip.separate(world);
        apart.writes(texts[3]);
        // To a run that began before the change.
        trip.writes(texts[4]);
        assert_eq!(main.finds_all(), of(&[1, 2]));
        assert_eq!(taxes.finds_all(), of(&[1, 2]));
        assert_eq!(apart.finds_all(), of(&[3, 4, 5]));
        world
            .sides
            .set_memory(&trip.id, ChatMemory::Shared, &[])
            .unwrap();
        assert_eq!(main.finds_all(), of(&[1, 2, 3]));
        assert_eq!(taxes.finds_all(), of(&[1, 2, 3]));
        assert_eq!(trip.finds_all(), of(&[1, 2, 3]));
        let again = trip.separate(world);
        assert_eq!(again.finds_all(), of(&[3, 4, 5]), "it's separate again");
        let shares = ChatMemory::Shared;
        world.sides.set_memory(&trip.id, shares, &[]).unwrap();
        // The owner has them all on their own page.
        let mut listed = world.page().1;
        listed.retain(|chat| *chat == trip.id);
        assert_eq!(listed.len(), 6, "with three that say hello");
        let list = world.config.scheduler.conversation.join("chats");
        std::fs::write(list, b"unread").unwrap();
        assert_eq!(main.finds_all(), of(&[1]));
        assert_eq!(taxes.finds_all(), of(&[2]));
    });
}

/// A search says nothing of there being messages it left out for their chat:
/// not of one that went to another model server, one it has already, nor one
/// past what fits. A chat made separate as it ranks counts too.
#[test]
fn a_search_doesnt_say_that_a_separate_chat_has_any() {
    sides("said-sides-uncounted", |world, [main, _, trip]| {
        let cell = main.writes("Hello.");
        let nothing = main.searches(&cell, "surprise Olsen");
        let apart = trip.separate(world);
        let sent = |cell: &str, to: &str| {
            let sent = crate::said::Sent {
                spoken: false,
                cell,
                text: "The surprise is for Olsen.",
                to: Some(to),
                at: now(),
                others: false,
                apart: false,
            };
            let sent_in = apart.hub.conversation();
            crate::said::keep(&apart.config, apart.key, &apart.hub, sent_in, &sent);
        };
        let theirs = apart.writes("Hello.");
        sent(&theirs, "elsewhere.example:443");
        for _ in 0..12 {
            sent(&theirs, "api.example:443");
        }
        assert_eq!(main.searches(&cell, "surprise Olsen"), nothing);
        let next = apart.writes("Hello again.");
        let found = apart.searches(&next, "surprise Olsen");
        assert_eq!(found.held_back, 1, "in its own chat it's said");
        assert!(!found.own.is_empty());
    });
}

/// The night reads the main chat alone, and each chat numbers its own. So what
/// the owner forgets in a side chat that shares is marked by the main chat's
/// number, be the side chat's lower or higher: nothing said there before
/// brings it back, and what's said there since doesn't wait. A chat kept
/// separate marks nothing (WO-082).
#[test]
fn a_forget_in_a_side_chat_is_marked_as_the_main_chat_counts() {
    let ask = "Please forget my parking spot.";
    for (in_main, in_taxes) in [(3, 1), (1, 3)] {
        sides(&format!("said-sides-curated-{in_main}"), |world, chats| {
            let [main, taxes, trip] = chats;
            for (chat, count) in [(main, in_main), (taxes, in_taxes)] {
                for _ in 0..count {
                    chat.says("The hall is free.");
                }
            }
            let marked = || crate::memory_curated::before(&main.config.scheduler.owners());
            let forgets_one = |chat: &Chat<'_>| {
                let id = chat.remembers("Their parking spot is B14 on level 3.");
                let given = BTreeSet::from([id.clone(), format!("user/{id}")]);
                let forgot = forgets_given(chat, &chat.writes(ask), (ask, &given), &id);
                assert_eq!(forgot, MemoryResult::Forgotten);
            };
            forgets_one(&trip.separate(world));
            assert_eq!(marked(), None, "a separate chat's is none of the night's");
            forgets_one(taxes);
            assert_eq!(marked(), Some(in_main), "the side chat has {in_taxes}");
        });
    }
}

/// Also when those a chat may delete couldn't be, the owner is told that there
/// are others it didn't look at (WO-082).
#[test]
fn a_forget_that_fails_still_says_there_are_others() {
    const SAID: &str = "My parking spot is B14 on level 3.";
    sides("said-sides-reach-fails", |world, [main, _, trip]| {
        let apart = trip.separate(world);
        for chat in [main, &apart] {
            chat.writes(SAID);
        }
        let words = [String::from("Their parking spot is B14 on level 3.")];
        let finds = crate::said_finds::Finds::of(&main.config, main.key);
        fail_from(Step::TempWrite, 0, usize::MAX);
        let went = crate::said::forget_with(&main.config, main.key, &words, &[], &finds);
        assert!(fail_no_more(), "nothing failed");
        let both = format!("{}{}", crate::said::MAY_STAY, crate::said::NOT_LOOKED_AT);
        assert!(went.told() == both, "it says one of the two at most");
    });
}

/// A run that forgets a memory at the owner's word lets go of the messages it
/// could find itself, and the owner is told of those alone, and that there are
/// others (WO-082). On their own page it's every chat's.
#[test]
fn a_forget_reaches_the_messages_found_from_its_chat() {
    const PARKING: &str = "Their parking spot is B14 on level 3.";
    const SAID: &str = "My parking spot is B14 on level 3.";
    let ask = "Please forget my parking spot.";
    for in_apart in [false, true] {
        sides(&format!("said-sides-reach-{in_apart}"), |world, chats| {
            let [main, taxes, trip] = chats;
            let apart = trip.separate(world);
            for chat in [main, taxes, &apart] {
                chat.writes(SAID);
                // It's answered: a chat's exchange says it too.
                assert!(chat.answered(SAID, None));
            }
            let answered = || [main, taxes, &apart].map(|chat| !chat.loop_reads(SAID).0.is_empty());
            assert_eq!(answered(), [true; 3]);
            let from = if in_apart { &apart } else { main };
            let id = from.remembers(PARKING);
            let cell = from.writes(ask);
            let given = BTreeSet::from([id.clone(), format!("user/{id}")]);
            let forgot = forgets_given(from, &cell, (ask, &given), &id);
            assert_eq!(forgot, MemoryResult::Forgotten);
            let (left, went) = if in_apart {
                (vec![taxes.id.clone(), main.id.clone()], "2 messages")
            } else {
                (vec![apart.id.clone()], "3 messages")
            };
            assert_eq!(world.page().1, left);
            assert_eq!(answered(), [in_apart, in_apart, !in_apart]);
            let told = world.said().pop().unwrap().2;
            let gone = format!(" {went} of yours went with it");
            assert!(told.contains(&gone));
            assert!(told.ends_with(crate::said::NOT_LOOKED_AT), "it says so");
            // The owner's own page leaves none.
            let id = format!("user/{}", main.remembers(PARKING));
            let op = hatchling_core::ui::KeptOp::Forget { id };
            let done = crate::memory_loop_report::handle(&main.config, main.key, &op);
            let hatchling_core::ui::KeptResult::Forgotten { messages, .. } = done else {
                unreachable!("not forgotten")
            };
            assert_eq!(
                (messages, world.page().1.len()),
                (u32::try_from(left.len()).unwrap(), 0)
            );
        });
    }
}
