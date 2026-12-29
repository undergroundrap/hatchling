//! Lasting wishes beside side chats (WO-078, WO-082): the night keeps them of
//! the main chat alone, in the memory every chat shares, and a chat's own
//! exchanges, messages and memory neither make nor undo one.

use hatchling_core::ui::{ChatMemory, KeptOp, KeptResult};

use super::*;
use crate::conversation_store::side::SideChats;
use crate::memory_wish::Shared;

/// A side chat of an owner's, shared or separate, as its runs have it.
struct Side {
    id: String,
    config: Config,
    chat: Conversation,
}

impl Side {
    /// One `owner` opens, `separate` or not.
    fn open(owner: &Owner, separate: bool) -> Self {
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sides = SideChats::at_start(&owner.config, owner.key, &hub);
        let id = sides.open("Trip").unwrap().id;
        crate::approval_board::board(&owner.config).chat_opened(&id);
        let mut config = owner.config();
        config.scheduler.side_chat = Some(id.clone());
        if separate {
            sides.set_memory(&id, ChatMemory::Separate, &[]).unwrap();
            config.memory.own = Some(crate::config::OwnMemory {
                conversation: config.scheduler.conversation.clone(),
                chat: id.clone(),
            });
        }
        Self {
            id,
            config,
            chat: Conversation::default(),
        }
    }

    /// The owner sends `text` there at `at`, and it's answered.
    fn sends_at(&mut self, owner: &Owner, text: &str, at: i64) {
        let sent = New {
            spoken: false,
            chat: &self.id,
            apart: self.config.memory.own.is_some(),
            at,
            to: Some(LOCAL),
            marked: false,
            cut: None,
            text,
        };
        let said = Said::of(&self.config, owner.key).unwrap();
        said.keep(&sent, || true, || 0).unwrap();
        let exchange = ChatExchange {
            user: text.to_owned(),
            assistant: String::from("Noted."),
        };
        self.chat.push(exchange, &Bounds::MOST);
        let store = ConversationStore::of(&self.config, owner.key).unwrap();
        let kept = store.keep_if(|| true, &self.chat, None, None, Some(LOCAL));
        assert!(kept.unwrap());
    }

    /// How its own page, or what names it in the owner's app, answers `op`.
    fn asks(&self, op: impl Fn(String) -> KeptOp, id: &str) -> [KeptResult; 2] {
        let its = id.replacen("user", &self.id, 1);
        let shared = {
            let mut config = self.config.clone();
            config.memory.own = None;
            config
        };
        [
            crate::memory_keep::handle_kept_op(&self.config, &op(id.to_owned())),
            crate::memory_keep::handle_kept_op(&shared, &op(its)),
        ]
    }
}

/// A wish said in a side chat, sharing or separate, is no lasting one by
/// itself. The night isn't given it, and an exchange's number is its chat's: a
/// run that hands back the side chat's words for its exchange 1 is held to the
/// main chat's, and what's listed of that is the main chat's message.
#[test]
fn a_wish_said_in_a_side_chat_is_kept_by_no_night() {
    for separate in [false, true] {
        let mut owner = Owner::new(&format!("wish-side-{separate}"));
        let mut side = Side::open(&owner, separate);
        side.sends_at(&owner, "Thanks.", SAID + 10);
        side.sends_at(&owner, WISH, SAID + 20);
        owner.sends_at("My dog is called Rook.", false, SAID + 30);
        owner.sends_at("The hall is free.", false, SAID + 40);
        owner.new_conversation();
        let mut run = owner.run();
        let given = given(&run);
        assert_eq!(given.len(), 4);
        assert!(!given.values().any(|text| text.contains(WISH)));
        let said = answers(&[
            answer(0, &[], Some("only_that_day")),
            answer(1, &[WISH], None),
        ]);
        let applied = ends(&mut run, &said, "run-1");
        drop(run);
        assert_eq!((applied.kept, applied.waiting), (0, 0), "{separate}");
        assert_eq!(owner.guidance().len(), 0, "{separate}");
        let left = owner.state().left;
        let at: Vec<_> = left.iter().map(|left| (left.why, left.at)).collect();
        let main = |at: i64| u64::try_from(SAID + at).ok();
        let expected = [
            (LoopLeftWhy::OnlyThatDay, main(30)),
            (LoopLeftWhy::Unsaid, main(40)),
        ];
        assert_eq!(at, expected, "{separate}");
    }
}

/// A wish of the main chat is the main chat's: said again in a side chat, and
/// taken back there, it's kept all the same, with the day it was said in the
/// main one. That a separate chat has the same in its own memory makes it none
/// that's kept already.
#[test]
fn what_is_said_in_a_side_chat_changes_no_wish() {
    for separate in [false, true] {
        let mut owner = Owner::new(&format!("wish-side-back-{separate}"));
        let mut side = Side::open(&owner, separate);
        owner.sends(WISH, false);
        side.sends_at(&owner, WISH, SAID + 86_400);
        side.sends_at(&owner, "Never mind what I said.", SAID + 86_460);
        if separate {
            let proposal = crate::memory_proposal::check_wish(WISH).unwrap().0;
            let record = hatchling_memory::KeptRecord::owner_words(10);
            crate::memory_keep::keep_as(&side.config, &proposal, record, 10, None).unwrap();
        }
        owner.new_conversation();
        let mut run = owner.run();
        let applied = ends(&mut run, &answers(&[answer(0, &[WISH], None)]), "run-1");
        assert_eq!((applied.kept, applied.waiting), (1, 0), "{separate}");
        let kept = owner.guidance();
        let said = kept.first().unwrap().record.as_ref().unwrap().said_at_secs;
        assert_eq!(said, u64::try_from(SAID).ok(), "{separate}");
    }
}

/// The owner is told in the main chat, whatever others are open, with the way
/// back to the older wish. A separate chat is given neither wish. It doesn't
/// show the older one, nor bring it back or forget it, under its own name or
/// the shared one, and has none of its own to be brought back.
#[test]
fn a_wish_kept_is_told_in_the_main_chat_and_is_nothing_of_a_separate_ones() {
    let [german, english] = ["Answer in German.", "Answer in English."];
    let mut owner = Owner::new("wish-side-told");
    let bus = owner.starts();
    let (shares, apart) = (Side::open(&owner, false), Side::open(&owner, true));
    owner.sends(german, false);
    owner.new_conversation();
    let mut run = owner.run();
    ends(&mut run, &answers(&[answer(0, &[german], None)]), "run-1");
    drop(run);
    let older = format!("user/{}", owner.guidance().first().unwrap().id);
    for (seq, _) in Owner::told(&bus) {
        bus.sent(seq);
    }
    owner.sends_at(english, false, SAID + 86_400);
    owner.new_conversation();
    let mut run = owner.run();
    let mut newer = answer(1, &[english], None);
    let entry = newer.as_object_mut().unwrap();
    entry.insert(String::from("replaces"), json!(format!("memory:{older}")));
    ends(&mut run, &answers(&[newer]), "run-2");
    drop(run);
    let told = Owner::told(&bus);
    let chats: Vec<_> = told.iter().map(|(_, notice)| &*notice.chat_id).collect();
    assert_eq!(chats, [crate::api_ops::LOCAL_CHAT; 2]);
    let (_, notice) = told.last().unwrap();
    assert_eq!(notice.brings_back.as_ref(), Some(&older));

    let given = |config: &Config| {
        let given = crate::memory_keep::recalled(config, unix_now()).unwrap();
        let given = given.into_iter().map(|(_, item)| item.content);
        given.collect::<Vec<_>>()
    };
    assert_eq!(given(&shares.config), [english]);
    assert!(given(&apart.config).is_empty());
    assert!(Shared::of(&shares.config).is_some());
    assert!(Shared::of(&apart.config).is_none(), "none is written there");
    let listed = |config: &Config| {
        let page = KeptOp::List {
            after: None,
            chat_id: None,
        };
        let page = crate::memory_keep::handle_kept_op(config, &page);
        let KeptResult::Listed { kept, .. } = page else {
            return None;
        };
        let back = kept.iter().filter_map(|kept| kept.brings_back.clone());
        Some((kept.len(), back.collect::<Vec<_>>()))
    };
    let nothing = [KeptResult::NotFound, KeptResult::NotFound];
    // Nor once it has one of its own under the same id: that one is no wish.
    for its_own in [0, 1] {
        if its_own == 1 {
            let (principal, store) = crate::memory_keep::open(&apart.config).unwrap();
            let id = older.strip_prefix("user/").unwrap().parse().unwrap();
            let user = hatchling_memory::MemoryScope::User;
            let recall = [crate::memory_keep::RECALL_TAG.parse().unwrap()];
            let always = hatchling_memory::RetentionPolicy::Keep;
            store
                .write(&principal, &user, &id, "Its own.", &recall, always, 10)
                .unwrap();
        }
        assert_eq!(listed(&apart.config), Some((its_own, Vec::new())));
        assert_eq!(apart.asks(|id| KeptOp::Restore { id }, &older), nothing);
        assert_eq!(listed(&owner.config), Some((1, vec![older.clone()])));
    }
    // Nor does its own page's forget reach the one that's set aside.
    let forgets = |id: &str| apart.asks(|id| KeptOp::Forget { id }, id);
    let [gone, again] = forgets(&older);
    assert_eq!(gone, KeptResult::FORGOTTEN);
    assert_eq!(again, KeptResult::NotFound);
    assert_eq!(forgets(&older), nothing);
    assert_eq!(listed(&apart.config), Some((0, Vec::new())));
    assert_eq!(listed(&owner.config), Some((1, vec![older.clone()])));
    let done = crate::memory_keep::handle_kept_op(&owner.config, &KeptOp::Restore { id: older });
    assert_eq!(done, KeptResult::Restored);
    assert_eq!(listed(&owner.config), Some((2, Vec::new())));
    assert!(given(&apart.config).is_empty());
}

/// The other way round: what a separate chat's run forgot can be restored
/// there, and by no name in what every chat shares.
#[test]
fn what_a_separate_chat_forgot_is_restored_in_it_alone() {
    let owner = Owner::new("wish-side-own");
    let apart = Side::open(&owner, true);
    let now = unix_now();
    let proposal = crate::memory_proposal::check_wish("Answer in German.");
    let record = hatchling_memory::KeptRecord::owner_words(now);
    let at = i64::try_from(now).unwrap();
    let proposal = proposal.unwrap().0;
    crate::memory_keep::keep_as(&apart.config, &proposal, record, at, None).unwrap();
    let (principal, store) = crate::memory_keep::open(&apart.config).unwrap();
    let kept = crate::memory_keep::recalled(&apart.config, now).unwrap();
    let (id, item) = kept.first().unwrap();
    let place = apart.config.memory.place();
    assert!(crate::memory_sealed::note_forgotten(place, item, now).unwrap());
    let user = hatchling_memory::MemoryScope::User;
    assert!(store.remove(&principal, &user, &item.id).unwrap());
    let restore = |config: &Config| {
        let op = KeptOp::Restore { id: id.clone() };
        crate::memory_keep::handle_kept_op(config, &op)
    };
    assert_eq!(restore(&owner.config), KeptResult::NotFound);
    assert_eq!(owner.guidance().len(), 0);
    assert_eq!(restore(&apart.config), KeptResult::Restored);
    assert_eq!(owner.guidance().len(), 0);
}
