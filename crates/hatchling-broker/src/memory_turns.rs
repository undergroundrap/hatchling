//! Which memories a run of the memory loop is shown when they don't all fit
//! (#798): the newest, and the older ones in turn.
//!
//! - **The newest take most of it:** three quarters of the places, and of
//!   the bytes. What the owner says is most often about those.
//! - **The rest is the older ones', in turn,** the oldest not yet looked at
//!   first. Where a run got to ([`Turn`]) is kept for the next, which starts
//!   after it, and past the last of them starts over from the oldest.
//! - **A turn always moves on:** an older one that doesn't fit beside the
//!   newest takes their room, or it would hold up all those after it.

/// How far through the older memories a run got: when the last one it was
/// shown was last changed, in Unix seconds, and its listed id.
pub type Turn = (u64, String);

/// The part of a run's places and bytes kept for the older memories.
const OLDER_PART: usize = 4;

/// A memory a run may be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct One<'a> {
    /// When it was last changed, Unix seconds.
    pub changed: u64,
    /// Its listed id.
    pub id: &'a str,
    /// What it takes of a run's bytes.
    pub bytes: usize,
}

impl One<'_> {
    /// Whether its turn comes after `turn`: the oldest first, and of two
    /// changed together, the later id.
    fn follows(&self, turn: &Turn) -> bool {
        self.changed > turn.0 || (self.changed == turn.0 && self.id < turn.1.as_str())
    }
}

/// Which of `memories` a run is shown, and how far the older ones got.
///
/// They come newest first, those changed together by id; the run has
/// `places` and `room` bytes for them, and the last one's older memories
/// got to `turn`. Each shown is said by where it is among them.
///
/// All of them, and no turn, when they fit. One larger than `room` by
/// itself is never shown.
#[must_use]
pub fn shown(
    memories: &[One<'_>],
    turn: Option<&Turn>,
    places: usize,
    room: usize,
) -> (Vec<usize>, Option<Turn>) {
    let total = memories
        .iter()
        .fold(0_usize, |sum, one| sum.saturating_add(one.bytes));
    if memories.len() <= places && total <= room {
        return ((0..memories.len()).collect(), None);
    }
    let fits: Vec<(usize, &One<'_>)> = memories
        .iter()
        .enumerate()
        .filter(|(_, one)| one.bytes <= room)
        .collect();
    let most = places.saturating_sub(places / OLDER_PART);
    let most_bytes = room.saturating_sub(room / OLDER_PART);
    let mut spent = 0_usize;
    let mut newest: Vec<(usize, usize)> = Vec::new();
    for (at, one) in &fits {
        if newest.len() == most || spent.saturating_add(one.bytes) > most_bytes {
            break;
        }
        spent = spent.saturating_add(one.bytes);
        newest.push((*at, one.bytes));
    }
    let mut older: Vec<(usize, &One<'_>)> = fits.into_iter().skip(newest.len()).collect();
    older.reverse();
    let next = turn
        .and_then(|turn| older.iter().position(|(_, one)| one.follows(turn)))
        .unwrap_or(0);
    older.rotate_left(next);
    let mut got_to = None;
    let mut looked: Vec<usize> = Vec::new();
    for (at, one) in older {
        while looked.is_empty() && spent.saturating_add(one.bytes) > room {
            let Some((_, bytes)) = newest.pop() else {
                break;
            };
            spent = spent.saturating_sub(bytes);
        }
        if newest.len().saturating_add(looked.len()) == places
            || spent.saturating_add(one.bytes) > room
        {
            break;
        }
        spent = spent.saturating_add(one.bytes);
        looked.push(at);
        got_to = Some((one.changed, one.id.to_owned()));
    }
    let shown = newest.into_iter().map(|(at, _)| at).chain(looked).collect();
    (shown, got_to.or_else(|| turn.cloned()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// `count` ids, the first the newest's.
    fn ids(count: usize) -> Vec<String> {
        (0..count).map(|at| format!("user/m{at:04}")).collect()
    }

    /// One memory per id, each a second older than the one before it, of
    /// `bytes`.
    fn each(ids: &[String], bytes: usize) -> Vec<One<'_>> {
        let newest = 999 + u64::try_from(ids.len()).unwrap();
        ids.iter()
            .zip(0_u64..)
            .map(|(id, older)| One {
                changed: newest - older,
                id,
                bytes,
            })
            .collect()
    }

    #[test]
    fn all_are_shown_when_they_fit() {
        let ids = ids(8);
        let turn = Some((1_003, String::from("user/m0004")));
        // At both bounds, exactly.
        let memories = each(&ids, 10);
        let all: Vec<usize> = (0..8).collect();
        assert_eq!(shown(&memories, turn.as_ref(), 8, 80), (all, None));
        // One past either, and some wait their turn.
        for (places, room) in [(7, 80), (8, 79)] {
            let (some, got_to) = shown(&memories, None, places, room);
            assert_eq!(some.len(), 7, "{places} {room}");
            assert!(got_to.is_some());
        }
        assert_eq!(shown(&[], turn.as_ref(), 8, 80), (Vec::new(), None));
    }

    /// The newest take three quarters, and the older ones the rest, the
    /// oldest first, each run after where the last got to.
    #[test]
    fn older_ones_are_shown_in_turn_the_oldest_first() {
        let ids = ids(14);
        let memories = each(&ids, 1);
        let mut turn = None;
        let mut turns = Vec::new();
        for _ in 0..5 {
            let (some, got_to) = shown(&memories, turn.as_ref(), 8, 100);
            assert_eq!(some.get(..6), Some(&[0, 1, 2, 3, 4, 5][..]));
            turns.push(some.get(6..).unwrap_or_default().to_vec());
            turn = got_to;
        }
        // 6 to 13 are the older ones: past the last, from the oldest again.
        assert_eq!(
            turns,
            [[13, 12], [11, 10], [9, 8], [7, 6], [13, 12]],
            "in turn"
        );
        // One whose place is gone, forgotten or changed since: the next.
        let gone = (1_003, String::from("user/gone"));
        let (some, _) = shown(&memories, Some(&gone), 8, 100);
        assert_eq!(some.get(6..), Some(&[9, 8][..]));
    }

    /// Every one of many is shown within as many runs as their turns take.
    #[test]
    fn every_memory_is_shown_in_the_end() {
        let ids = ids(1_000);
        let memories = each(&ids, 100);
        let mut turn = None;
        let mut seen = BTreeSet::new();
        let mut runs = 0;
        while seen.len() < memories.len() && runs < 100 {
            let (some, got_to) = shown(&memories, turn.as_ref(), 192, 49_152);
            assert_eq!(some.len(), 192);
            assert_eq!(some.iter().collect::<BTreeSet<_>>().len(), 192, "each once");
            seen.extend(some);
            turn = got_to;
            runs += 1;
        }
        assert_eq!((seen.len(), runs), (1_000, 18), "856 older, 48 a run");
    }

    /// Those changed in the same second are told apart by id, so a turn
    /// that ends among them goes on with the next.
    #[test]
    fn ones_changed_together_each_have_a_turn() {
        let ids = ids(12);
        let memories: Vec<One<'_>> = ids
            .iter()
            .map(|id| One {
                changed: 5,
                id,
                bytes: 1,
            })
            .collect();
        let mut turn = None;
        let mut seen = BTreeSet::new();
        for _ in 0..9 {
            let (some, got_to) = shown(&memories, turn.as_ref(), 4, 100);
            seen.extend(some);
            turn = got_to;
        }
        assert_eq!(seen.len(), 12);
    }

    /// Within the bytes, and an older one that takes more than the older
    /// ones' part still has its turn, in room the newest give up.
    #[test]
    fn a_large_older_one_still_has_its_turn() {
        let ids = ids(6);
        let mut memories = each(&ids, 20);
        // The oldest takes most of the room by itself, and the one before
        // it more than there is.
        if let Some(one) = memories.last_mut() {
            one.bytes = 90;
        }
        if let Some(one) = memories.get_mut(4) {
            one.bytes = 101;
        }
        let (some, turn) = shown(&memories, None, 10, 100);
        assert_eq!(some, [5], "the newest give it theirs");
        let (some, turn) = shown(&memories, turn.as_ref(), 10, 100);
        assert_eq!(some, [0, 1, 2, 3], "the one that never fits is passed");
        assert_eq!(turn, Some((1_002, String::from("user/m0003"))));
        // Exactly the room is taken, never more.
        if let Some(one) = memories.last_mut() {
            one.bytes = 100;
        }
        assert_eq!(shown(&memories, None, 10, 100).0, [5]);
        // With no room at all, none, and the turn stays where it was.
        let at = Some((1_002, String::from("user/m0003")));
        assert_eq!(shown(&memories, at.as_ref(), 10, 0), (Vec::new(), at));
    }
}
