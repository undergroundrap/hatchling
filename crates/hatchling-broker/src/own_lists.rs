//! The lists of what the unit tests note of a model's server, each test's
//! own.
//!
//! The broker keeps one bounded list for the whole process, and the one noted
//! longest ago goes past its bound. The tests of one process note more
//! servers than that: on one list, one test's would go for another's.
//!
//! A list is a test's by its thread. A test whose other threads note too gives
//! them its own ([`mine`], [`Lists::use_here`]): without that they note in
//! lists of theirs, which the test doesn't see.
#![allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: test modules across the crate have these lists"
)]

use std::any::Any;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// A list of one test.
type Own = &'static (dyn Any + Send + Sync);

/// The lists of one test, each by the place of the broker's.
#[derive(Clone, Default)]
pub(crate) struct Lists(Arc<Mutex<Vec<(usize, Own)>>>);

thread_local! {
    static HERE: RefCell<Lists> = RefCell::default();
}

/// The lists that this thread notes in, for another one of the same test.
pub(crate) fn mine() -> Lists {
    HERE.with_borrow(Clone::clone)
}

impl Lists {
    /// Has this thread note in these from now on.
    pub(crate) fn use_here(self) {
        HERE.set(self);
    }
}

/// This test's list in the place of `shared`, the broker's, locked.
pub(crate) fn locked<T: Default + Send>(shared: &'static Mutex<T>) -> MutexGuard<'static, T> {
    let place = std::ptr::from_ref(shared).addr();
    let lists = mine();
    let mut lists = lists.0.lock().unwrap_or_else(PoisonError::into_inner);
    let known = lists.iter().find(|(of, _)| *of == place);
    let own = if let Some((_, own)) = known {
        *own
    } else {
        // Never freed: there are a few for each test, and the process ends.
        let own: &'static Mutex<T> = Box::leak(Box::default());
        lists.push((place, own));
        own
    };
    drop(lists);
    let own = own.downcast_ref::<Mutex<T>>().unwrap();
    own.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes 40 servers as another test beside this one does, on a thread of its
/// own: more than the broker's lists hold, and each later than any test's.
pub(crate) fn forty_servers_beside() {
    use crate::model_hold::{Connection, Why, answered, turned_away};
    const LATER: i64 = 4_000_000_000;
    let note = || {
        for n in 0..40 {
            let server = |kind: &str| {
                Connection::of(&format!("https://beside-{kind}-{n}.test/v1"), "m").unwrap()
            };
            let until = LATER + 3_600;
            turned_away(&server("used-up"), Why::UsedUp { until }, LATER, LATER);
            turned_away(&server("refused"), Why::Key, LATER, LATER);
            turned_away(&server("taken"), Why::Key, LATER, LATER);
            answered(&server("taken"), LATER + 1, LATER + 1);
        }
    };
    std::thread::scope(|scope| scope.spawn(note).join()).unwrap();
}
