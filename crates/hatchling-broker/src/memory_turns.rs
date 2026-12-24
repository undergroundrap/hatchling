//! Which memories a run of the memory loop is shown when they don't all fit
//! (#798): some in turn, and the newest.
//!
//! - **Every memory has its turn,** the oldest first. Each run takes the
//!   next few, up to a quarter of its places and bytes, and always at least
//!   one, so within as many runs as there are memories each has been shown,
//!   whatever their sizes. That holds while memories aren't added faster
//!   than the turn moves: a new one is the newest, and it comes last. Where
//!   a run got to ([`Turn`]) is kept for the next, which starts after it,
//!   and past the newest from the oldest again.
//! - **The newest take the rest,** those that fit: what the owner says is
//!   most often about those. One left out for want of room has its turn.

/// How far through the memories a run got: when the last one shown in its
/// turn was last changed, in Unix seconds, and its listed id.
pub type Turn = (u64, String);

/// The part of a run's places and bytes for the memories whose turn it is.
const TURNS_PART: usize = 4;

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

/// Which of `memories` a run is shown, and how far their turns got.
///
/// They come newest first, those changed together by id; the run has
/// `places` and `room` bytes for them, and the last one's turns got to
/// `turn`. Each shown is said by where it is among them.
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
    // All that can ever be shown, the oldest first, from after the turn.
    let mut ring: Vec<(usize, &One<'_>)> = memories
        .iter()
        .enumerate()
        .filter(|(_, one)| one.bytes <= room)
        .collect();
    ring.reverse();
    let next = turn
        .and_then(|turn| ring.iter().position(|(_, one)| one.follows(turn)))
        .unwrap_or(0);
    ring.rotate_left(next);
    let mut spent = 0_usize;
    let mut got_to = None;
    let mut looked: Vec<usize> = Vec::new();
    for (at, one) in ring {
        let after = spent.saturating_add(one.bytes);
        // The first is taken whatever its size, so the turn always moves on.
        if !looked.is_empty() && (looked.len() >= places / TURNS_PART || after > room / TURNS_PART)
        {
            break;
        }
        spent = after;
        looked.push(at);
        got_to = Some((one.changed, one.id.to_owned()));
    }
    let mut shown: Vec<usize> = Vec::new();
    for (at, one) in memories.iter().enumerate() {
        let after = spent.saturating_add(one.bytes);
        let place = shown.len().saturating_add(looked.len()) < places;
        if place && after <= room && !looked.contains(&at) {
            spent = after;
            shown.push(at);
        }
    }
    shown.append(&mut looked);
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

    /// Each that fits by itself is shown within as many runs as there are,
    /// whatever their sizes, and a run stays within its bounds. A long older
    /// one once kept a newer one out of every run.
    #[test]
    fn every_memory_is_shown_whatever_their_sizes() {
        let holds = |sizes: &[usize], places: usize, room: usize| {
            let ids = ids(sizes.len());
            let mut memories = each(&ids, 0);
            for (one, bytes) in memories.iter_mut().zip(sizes) {
                one.bytes = *bytes;
            }
            let mut turn = None;
            let mut seen = BTreeSet::new();
            for _ in 0..sizes.len() {
                let (some, got_to) = shown(&memories, turn.as_ref(), places, room);
                let bytes: usize = some.iter().filter_map(|at| sizes.get(*at)).sum();
                assert!(bytes <= room && some.len() <= places, "{sizes:?}");
                assert_eq!(some.iter().collect::<BTreeSet<_>>().len(), some.len());
                seen.extend(some);
                turn = got_to;
            }
            let fit: BTreeSet<usize> = (0..sizes.len())
                .filter(|at| sizes.get(*at).is_some_and(|bytes| *bytes <= room))
                .collect();
            assert_eq!(seen, fit, "{sizes:?} in {places} places and {room} bytes");
        };
        holds(&[1_150; 12], 192, 2_048);
        holds(&[1_500, 600, 600, 600, 1_500, 1_500], 192, 2_048);
        // Sizes of every kind, the same each time.
        let mut seed = 7_u64;
        let mut next = |most: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from((seed >> 33) % most).unwrap()
        };
        for _ in 0..2_000 {
            let count = 1 + next(30);
            let most = [40, 400, 1_200].get(next(3)).copied().unwrap();
            let sizes: Vec<usize> = (0..count).map(|_| 1 + next(most)).collect();
            holds(&sizes, 1 + next(20), 100 + next(1_000));
        }
    }

    /// A quarter is for those whose turn it is, the oldest first, each run
    /// after where the last got to, and the rest for the newest.
    #[test]
    fn older_ones_are_shown_in_turn_the_oldest_first() {
        let ids = ids(14);
        let memories = each(&ids, 1);
        let mut turn = None;
        let mut turns = Vec::new();
        for _ in 0..8 {
            let (some, got_to) = shown(&memories, turn.as_ref(), 8, 100);
            assert!((0..6).all(|newest| some.contains(&newest)), "{some:?}");
            turns.push(some.get(6..).unwrap_or_default().to_vec());
            turn = got_to;
        }
        // Past the newest, from the oldest again.
        assert_eq!(
            turns,
            [
                [13, 12],
                [11, 10],
                [9, 8],
                [7, 6],
                [5, 4],
                [3, 2],
                [1, 0],
                [13, 12]
            ],
            "in turn"
        );
        // One whose place is gone, forgotten or changed since: the next.
        let gone = (1_003, String::from("user/gone"));
        let (some, _) = shown(&memories, Some(&gone), 8, 100);
        assert_eq!(some.get(6..), Some(&[9, 8][..]));
    }

    /// Those whose turn it is may take their quarter of the bytes to the last.
    #[test]
    fn a_turn_may_fill_its_quarter_exactly() {
        let ids = ids(30);
        let (some, _) = shown(&each(&ids, 5), None, 200, 100);
        let newest: Vec<usize> = (0..15).collect();
        assert_eq!(some.get(..15), Some(&newest[..]));
        assert_eq!(some.get(15..), Some(&[29, 28, 27, 26, 25][..]));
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
        assert_eq!((seen.len(), runs), (1_000, 18), "48 more a run");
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

    /// Within the bytes, and one that takes more than the turns' part still
    /// has its turn, the newest having less.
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
