//! How large the block of an owner with many short memories is, part by part.

use std::fmt::Write as _;

use sha2::{Digest as _, Sha256};

use crate::recall_index::{LABELS_BYTES, choose};
use crate::{KeptRecord, MemoryItem, MemoryKind, RecallEntry, Recalled};

/// What short memories say: 40 to 90 letters, as an owner's are.
const SAYINGS: [&str; 12] = [
    "They live in Bristol and work from home on Fridays.",
    "Their sister Ines trains gymnastics on Mondays at the sports hall.",
    "Always give prices in euros, without cents, in every table.",
    "The dentist is Dr Lee on Mill Road, open until six.",
    "They have no car and take the train to work.",
    "The quarterly report is due on the second Tuesday of the quarter.",
    "The plan for the garden is in Documents, garden, plan.md.",
    "They don't eat shellfish, and their son is allergic to peanuts.",
    "Keep answers short unless they ask for the long version of something.",
    "The team's meeting moved to Wednesdays at half past ten, in room four.",
    "Their flour supplier is Miller & Sons, who deliver on Thursdays.",
    "The spare keys are with the neighbour at number 12, Mrs Okafor.",
];

/// An id as the broker makes them: `kept-` and 64 hex digits.
fn id_of(n: usize) -> String {
    let mut id = String::from("kept-");
    for byte in Sha256::digest(n.to_le_bytes()) {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// `count` memories of `sayings` sayings each: a quarter guidance, half
/// approved and half from what the owner said, kept on different days, a few
/// confirmed again since.
fn many(count: usize, sayings: usize) -> Vec<MemoryItem> {
    let mut items = Vec::new();
    for (n, says) in (0..count).zip(SAYINGS.iter().cycle()) {
        let day = 1_795_651_200 + 86_400 * u64::try_from(n % 30).unwrap();
        let kind = match n % 4 {
            0 => MemoryKind::Guidance,
            1 | 2 => MemoryKind::Owner,
            _ => MemoryKind::Work,
        };
        let record = if n % 2 == 0 {
            KeptRecord::agent_words(None, None, None, day)
        } else {
            KeptRecord::automatic(None, None, day)
        };
        let more = SAYINGS.iter().cycle().skip(n + 1).take(sayings - 1);
        let more: String = more.flat_map(|says| [" ", *says]).collect();
        let again = if n % 10 == 0 { 86_400 * 40 } else { 0 };
        items.push(MemoryItem {
            id: id_of(n).parse().unwrap(),
            scope: crate::MemoryScope::User,
            content: format!("{says} ({n}){more}"),
            tags: vec!["recall".parse().unwrap()],
            created_at_secs: day,
            updated_at_secs: day + again,
            retention: crate::RetentionPolicy::Keep,
            record: Some(KeptRecord {
                kind: Some(kind),
                confirmed_at_secs: day + again,
                ..record
            }),
        });
    }
    items
}

/// What a run is given of `items` at its start.
fn given(items: &[MemoryItem]) -> Recalled {
    let entries: Vec<RecallEntry> = items.iter().map(RecallEntry::of).collect();
    let chosen = choose(&entries, &[], 3072, 5120);
    let pick = |at: &usize| items.get(*at).cloned();
    Recalled {
        index: (chosen.index.iter())
            .filter_map(|&at| entries.get(at).cloned())
            .collect(),
        items: chosen.whole.iter().filter_map(pick).collect(),
        left_out: chosen.left_out,
        subjects: chosen.subjects,
        ..Recalled::default()
    }
}

/// The bytes of a block's parts, and about how many tokens it is.
#[derive(Debug, Default, PartialEq, Eq)]
struct Parts {
    listed: usize,
    whole: usize,
    all: usize,
    heading: usize,
    index: usize,
    labels: usize,
    ids: usize,
    words: usize,
    tokens: usize,
}

fn parts(found: &Recalled, block: &str) -> Parts {
    let mut parts = Parts {
        listed: found.index.len(),
        whole: found.items.len(),
        all: block.len(),
        ..Parts::default()
    };
    for line in block.split_inclusive('\n') {
        let id = line.split_once("id kept-").map_or(0, |(_, rest)| {
            rest.bytes().take_while(u8::is_ascii_hexdigit).count() + "kept-".len()
        });
        parts.ids += id;
        let part = if line.starts_with("- id ") {
            &mut parts.index
        } else if line.starts_with("item ") {
            &mut parts.labels
        } else if found
            .items
            .iter()
            .any(|item| line.trim_end() == item.content)
        {
            &mut parts.words
        } else {
            &mut parts.heading
        };
        *part += line.len() - id;
    }
    // A code's digits take about a token for each 1.75, words one for each 4.
    parts.tokens = (parts.all - parts.ids) / 4 + parts.ids * 4 / 7;
    parts
}

/// The most a block can be, by what `full_bytes` its memories' words may take
/// (#1538): what's said of any block, the sentence before its index, 3 KiB of
/// index, and the memories given whole with their labels.
fn most(full_bytes: usize) -> usize {
    let empty = crate::render_recalled(&Recalled::default()).len();
    let sentence = "The index of what else is kept, 999 listed, 9999 more not listed, by id; the 999 items after it are given whole:\n";
    empty + sentence.len() + 3072 + full_bytes + LABELS_BYTES
}

/// The block of an owner with many short memories stays within its limits,
/// 3 KiB of index, 5 KiB of the words of memories given whole, and 16 KiB of
/// those with their labels (#1538), however many there are and however short.
/// An id of the broker's is 69 bytes, and a digit costs a model more than a
/// letter.
#[test]
fn a_block_of_short_memories_stays_within_its_limits() {
    assert_eq!((most(5120), 5120 + LABELS_BYTES), (20_479, 16_384));
    for (count, terse, tokens) in [
        (40, false, 2_200),
        (120, false, 5_000),
        (300, false, 5_400),
        (300, true, 5_800),
    ] {
        let mut items = many(count, 1);
        for item in items.iter_mut().filter(|_| terse) {
            item.content = String::from("Tea at four.");
        }
        let found = given(&items);
        let lines = found.index.iter();
        let lines = lines.map(|entry| crate::prompt::index_line_bytes(entry, None));
        let counted: usize = lines.sum();
        let found = crate::ShortIds::default().shown_recalled(found);
        let block = crate::render_recalled(&found);
        let parts = parts(&found, &block);
        assert!(parts.all <= most(5120), "{count}: {parts:?}");
        assert!(parts.tokens <= tokens, "{count}: {parts:?}");
        let (named, id) = (parts.listed + parts.whole, "kept-01234567".len());
        // A name for each, and hardly ever a few digits more.
        assert!(
            (named * id..=named * id + 8).contains(&parts.ids),
            "{count}: {parts:?}"
        );
        // What isn't given whole is listed, or else counted.
        assert_eq!(named + found.left_out, count, "{parts:?}");
        let whole = parts.whole * id + parts.labels + parts.words;
        assert!(whole <= 5120 + LABELS_BYTES, "{count}: {parts:?}");
        assert!(parts.words <= 5120 + parts.whole, "{count}: {parts:?}");
        let listed = parts.listed * id + parts.index;
        assert!(listed <= 3072, "{count}: {parts:?}");
        // The index's room is counted by the lines as they're written.
        assert_eq!(counted, listed, "{count}: {parts:?}");
        // Of the shortest, the labels fill their room before the words do.
        let full = whole + 200 > 5120 + LABELS_BYTES;
        assert_eq!(full, terse, "{count}: {parts:?}");
    }
}

/// What a run was given when labels had ids in full, and the index listed
/// those given whole too, by how many sayings each memory has and how long its
/// description is: how many were kept, how many of them were given whole or
/// listed, how many whole, and the block's bytes.
type Was = ((usize, usize), [(usize, usize, usize, usize); 8]);
const WAS: [Was; 8] = [
    (
        (1, 0),
        [
            (20, 20, 20, 8_883),
            (30, 30, 30, 11_473),
            (40, 40, 40, 14_029),
            (50, 50, 50, 16_637),
            (60, 60, 60, 19_235),
            (78, 78, 78, 23_841),
            (120, 79, 79, 24_167),
            (300, 84, 84, 25_535),
        ],
    ),
    (
        (3, 0),
        [
            (20, 20, 20, 11_362),
            (30, 27, 27, 14_087),
            (40, 27, 27, 14_049),
            (50, 27, 27, 14_176),
            (60, 27, 27, 14_191),
            (78, 27, 27, 14_231),
            (120, 27, 27, 14_385),
            (300, 27, 27, 14_444),
        ],
    ),
    (
        (9, 0),
        [
            (20, 13, 9, 10_557),
            (30, 13, 9, 10_537),
            (40, 13, 9, 10_545),
            (50, 13, 9, 10_583),
            (60, 13, 9, 10_637),
            (78, 13, 9, 10_629),
            (120, 13, 9, 10_678),
            (300, 13, 9, 10_717),
        ],
    ),
    (
        (1, 70),
        [
            (20, 20, 20, 8_842),
            (30, 30, 30, 11_441),
            (40, 40, 40, 13_994),
            (50, 50, 50, 16_596),
            (60, 60, 60, 19_161),
            (78, 78, 78, 23_761),
            (120, 79, 79, 24_072),
            (300, 84, 84, 25_427),
        ],
    ),
    (
        (1, 100),
        [
            (20, 20, 20, 8_694),
            (30, 30, 30, 11_266),
            (40, 40, 40, 13_859),
            (50, 50, 50, 16_441),
            (60, 60, 60, 19_006),
            (78, 78, 78, 23_606),
            (120, 79, 79, 23_917),
            (300, 84, 84, 25_272),
        ],
    ),
    (
        (1, 160),
        [
            (20, 20, 20, 8_645),
            (30, 30, 30, 11_222),
            (40, 40, 40, 13_795),
            (50, 50, 50, 16_377),
            (60, 60, 60, 18_942),
            (78, 78, 78, 23_542),
            (120, 79, 79, 23_853),
            (300, 84, 84, 25_208),
        ],
    ),
    (
        (3, 160),
        [
            (20, 20, 20, 11_101),
            (30, 27, 27, 13_803),
            (40, 27, 27, 13_782),
            (50, 27, 27, 13_873),
            (60, 27, 27, 13_855),
            (78, 27, 27, 13_882),
            (120, 27, 27, 14_024),
            (300, 27, 27, 14_073),
        ],
    ),
    (
        (9, 160),
        [
            (20, 9, 9, 10_296),
            (30, 9, 9, 10_253),
            (40, 9, 9, 10_278),
            (50, 9, 9, 10_280),
            (60, 9, 9, 10_301),
            (78, 9, 9, 10_280),
            (120, 9, 9, 10_317),
            (300, 9, 9, 10_346),
        ],
    ),
];

/// What a run described the `n`th memory as being about, in `bytes` bytes:
/// words the memory doesn't have.
fn about(n: usize, bytes: usize) -> Option<String> {
    let line = format!("Errand {n}, household paperwork and ");
    let line = line.chars().cycle().take(bytes.checked_sub(1)?);
    Some(line.chain(['x']).collect())
}

/// Saying less of each memory takes none away (#1538): of many kinds and
/// counts, a run is given at least as many whole, and at least as many whole
/// or listed, as [`WAS`] says, and no block is larger than it was.
#[test]
fn as_many_memories_are_given_as_when_labels_were_longer() {
    for ((sayings, described), was) in WAS {
        for (count, named, whole, bytes) in was {
            let mut items = many(count, sayings);
            for (n, item) in items.iter_mut().enumerate() {
                item.record.as_mut().unwrap().description = about(n, described);
            }
            let found = crate::ShortIds::default().shown_recalled(given(&items));
            let parts = parts(&found, &crate::render_recalled(&found));
            let which = format!("{sayings} {described} {count}: {parts:?}");
            assert!(parts.whole >= whole, "{which}");
            assert!(parts.whole + parts.listed >= named, "{which}");
            assert!(parts.all < bytes, "{which}");
        }
    }
}
