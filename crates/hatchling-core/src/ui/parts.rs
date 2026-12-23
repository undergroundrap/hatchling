//! An answer too long for one frame, sent as several.
//!
//! What the owner's app asks for is answered in one frame
//! ([`MAX_FRAME_BYTES`]), unless its lists have grown past that: then the
//! same answer goes as parts, each a frame of its own. Every part but the
//! last is an [`UiResponse::ActionPart`], and the last is the
//! [`UiResponse::ActionResult`] that ends every answer. Each part is the
//! whole answer but for its lists, which go on in the next one where they
//! ended: a list of the result, or of a value directly in it. A client puts
//! them back together with [`Parts`]. The parts are of one reading, so
//! nothing that changes meanwhile is told twice or missed.

use serde_json::map::Entry;
use serde_json::{Map, Value, json};

use super::{UiActionResult, UiResponse};
use crate::MAX_FRAME_BYTES;

/// The lists in `answer` that go on from part to part, in a fixed order.
fn lists(answer: &mut Value) -> Vec<&mut Vec<Value>> {
    let Value::Object(answer) = answer else {
        return Vec::new();
    };
    let mut lists = Vec::new();
    for value in answer.values_mut() {
        match value {
            Value::Array(list) => lists.push(list),
            Value::Object(inner) => {
                lists.extend(inner.values_mut().filter_map(Value::as_array_mut));
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
    lists
}

/// How many bytes `value` is sent as.
fn sent(value: &Value) -> Option<usize> {
    serde_json::to_vec(value).ok().map(|bytes| bytes.len())
}

/// `result` as the parts that answer `request_id`, each short enough for one
/// frame: itself alone when it's short enough.
///
/// None when that can't be done: what isn't a list is too long, or one entry
/// of a list is.
#[must_use]
pub fn in_parts(request_id: &str, result: UiActionResult) -> Option<Vec<UiActionResult>> {
    let mut bare = serde_json::to_value(&result).ok()?;
    // What a frame holds beside its result, for which `0` stands here.
    let around = json!({"type": "action_result", "request_id": request_id, "result": 0});
    let most = MAX_FRAME_BYTES.checked_sub(sent(&around)?.saturating_sub(1))?;
    if sent(&bare)? <= most {
        return Some(vec![result]);
    }
    let taken: Vec<Vec<Value>> = lists(&mut bare).into_iter().map(std::mem::take).collect();
    let room = most.checked_sub(sent(&bare)?)?;
    let mut parts = vec![bare.clone()];
    let mut left = room;
    for (place, list) in taken.into_iter().enumerate() {
        for entry in list {
            // As it's sent, with the comma after it.
            let bytes = sent(&entry)?.saturating_add(1);
            left = if let Some(left) = left.checked_sub(bytes) {
                left
            } else {
                parts.push(bare.clone());
                room.checked_sub(bytes)?
            };
            let part = parts.last_mut()?;
            lists(part).into_iter().nth(place)?.push(entry);
        }
    }
    parts
        .into_iter()
        .map(|part| serde_json::from_value(part).ok())
        .collect()
}

/// Adds the part `next` to `whole`: its lists go on where those of `whole`
/// ended, and `inner` says whether so do those of the values in it.
fn go_on(whole: &mut Map<String, Value>, next: Map<String, Value>, inner: bool) {
    for (key, value) in next {
        match whole.entry(key) {
            Entry::Vacant(new) => {
                new.insert(value);
            }
            Entry::Occupied(mut kept) => match (kept.get_mut(), value) {
                (Value::Array(list), Value::Array(more)) => list.extend(more),
                (Value::Object(kept), Value::Object(more)) if inner => go_on(kept, more, false),
                (kept, value) => *kept = value,
            },
        }
    }
}

/// The parts of one answer a client has so far.
#[derive(Debug, Default)]
pub struct Parts(Map<String, Value>);

impl Parts {
    /// The whole answer to the request `request_id`, once `response` ends
    /// it. None before that: when it's a part of the answer, which is kept,
    /// or something else, which isn't.
    pub fn take(&mut self, request_id: &str, response: UiResponse) -> Option<UiActionResult> {
        match response {
            UiResponse::ActionPart {
                request_id: answered,
                result,
            } if answered == request_id => {
                if let Ok(Value::Object(part)) = serde_json::to_value(&result) {
                    go_on(&mut self.0, part, true);
                }
                None
            }
            UiResponse::ActionResult {
                request_id: answered,
                result,
            } if answered == request_id => Some(std::mem::take(self).ended(result)),
            UiResponse::Welcome { .. }
            | UiResponse::Incompatible { .. }
            | UiResponse::Event(_)
            | UiResponse::ActionPart { .. }
            | UiResponse::ActionResult { .. }
            | UiResponse::Call { .. } => None,
        }
    }

    /// The whole answer, which ends in `last`: `last` alone when there were
    /// no parts, or when it says something else than they did, as a refusal
    /// does.
    fn ended(mut self, last: UiActionResult) -> UiActionResult {
        let Ok(Value::Object(end)) = serde_json::to_value(&last) else {
            return last;
        };
        // A refusal after parts is read as itself: what they left over, it
        // has no name for.
        go_on(&mut self.0, end, true);
        serde_json::from_value(Value::Object(self.0)).unwrap_or(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fits_one_frame;
    use crate::ui::{ActionRefusal, FeedPost, KeptResult};

    /// A request's id as long as the app's own is, and longer.
    fn asked() -> String {
        "r".repeat(64)
    }

    fn feed(sizes: &[usize]) -> UiActionResult {
        UiActionResult::Feed {
            posts: sizes
                .iter()
                .enumerate()
                .map(|(each, bytes)| FeedPost {
                    post_id: format!("post-{each:04}"),
                    written_at: String::from("2026-12-01T08:00:00Z"),
                    text: "x".repeat(*bytes),
                })
                .collect(),
        }
    }

    /// `whole` sent in parts, each in a frame, and put back together: how
    /// many parts there were.
    fn come_back(whole: &UiActionResult) -> usize {
        let mut parts = in_parts(&asked(), whole.clone()).unwrap();
        let count = parts.len();
        let last = parts.pop().unwrap();
        let mut got = Parts::default();
        for result in parts {
            let part = UiResponse::ActionPart {
                request_id: asked(),
                result,
            };
            assert!(fits_one_frame(&part));
            assert_eq!(got.take(&asked(), part), None);
        }
        let end = UiResponse::ActionResult {
            request_id: asked(),
            result: last,
        };
        assert!(fits_one_frame(&end));
        assert_eq!(got.take(&asked(), end).as_ref(), Some(whole));
        count
    }

    fn of(result: Value) -> UiActionResult {
        serde_json::from_value(result).unwrap()
    }

    fn list(entry: &Value, count: usize) -> Value {
        Value::Array(vec![entry.clone(); count])
    }

    /// Only the lists that are cut go on: one that stands deeper is in every
    /// part whole, so it's kept as it is, once.
    #[test]
    fn a_list_that_isnt_cut_isnt_told_twice() {
        let part = json!({"cut": [1], "within": {"cut": [2], "deeper": {"whole": [3]}}});
        let mut whole = part.as_object().unwrap().clone();
        go_on(&mut whole, part.as_object().unwrap().clone(), true);
        assert_eq!(
            Value::Object(whole),
            json!({"cut": [1, 1], "within": {"cut": [2, 2], "deeper": {"whole": [3]}}})
        );
    }

    /// What one frame just holds is sent whole; one byte more, and an
    /// answer with two entries goes in two parts, while one with a single
    /// entry can't go at all.
    #[test]
    fn an_answer_is_cut_only_when_a_frame_cant_hold_it() {
        let frame = |result: &UiActionResult| {
            serde_json::to_vec(&UiResponse::ActionResult {
                request_id: asked(),
                result: result.clone(),
            })
            .unwrap()
            .len()
        };
        let one = MAX_FRAME_BYTES - frame(&feed(&[0]));
        let two = MAX_FRAME_BYTES - frame(&feed(&[0, 0]));
        for (sizes, parts) in [
            (vec![], Some(1)),
            (vec![one], Some(1)),
            (vec![one + 1], None),
            (vec![9, one + 1], None),
            (vec![two - 9, 9], Some(1)),
            (vec![two - 8, 9], Some(2)),
        ] {
            let cut = in_parts(&asked(), feed(&sizes));
            assert_eq!(cut.map(|parts| parts.len()), parts, "{sizes:?}");
        }
        let words = UiActionResult::Memory {
            outcome: KeptResult::Document {
                text: "x".repeat(MAX_FRAME_BYTES),
                version: String::new(),
            },
        };
        assert_eq!(in_parts(&asked(), words), None, "no list to cut");
        assert_eq!(in_parts(&"r".repeat(MAX_FRAME_BYTES), feed(&[])), None);
    }

    /// Entries of every size come back in their order, a part starting only
    /// where the last had no room for the next entry.
    #[test]
    fn a_list_goes_on_where_the_part_before_ended() {
        let sizes: Vec<usize> = (0..400).map(|each| each * 7919 % 9001).collect();
        let whole = feed(&sizes);
        assert!(come_back(&whole) > 20);
        let parts: Vec<Vec<FeedPost>> = in_parts(&asked(), whole)
            .unwrap()
            .into_iter()
            .map(|part| {
                let UiActionResult::Feed { posts } = part else {
                    unreachable!("not the feed");
                };
                posts
            })
            .collect();
        for (part, next) in parts.iter().zip(parts.iter().skip(1)) {
            let mut fuller = part.clone();
            fuller.push(next.first().unwrap().clone());
            // The bytes an entry is counted as have its comma, which the
            // last one of a part is sent without.
            fuller.push(FeedPost {
                post_id: String::new(),
                written_at: String::new(),
                text: String::new(),
            });
            assert!(!fits_one_frame(&UiResponse::ActionResult {
                request_id: asked(),
                result: UiActionResult::Feed { posts: fuller },
            }));
        }
    }

    /// `count` of `entry`, as the list `key` of a `listed` answer.
    fn listed(result: &str, key: &str, entry: &Value, count: usize) -> Value {
        json!({"result": result, "outcome": {"result": "listed", key: list(entry, count)}})
    }

    const DAY: &str = "2026-12-01T08:00:00.123456789Z";

    /// A site's address at its longest.
    fn site() -> String {
        "s".repeat(259)
    }

    /// What's kept of the owner's and the agent's words, at the most and
    /// largest, and in how many parts each list goes.
    fn words_kept() -> Vec<(&'static str, Value, usize)> {
        let id = "f".repeat(64);
        let run = "r".repeat(28);
        let goal = json!({"id": "f".repeat(32), "title": "t".repeat(256),
            "detail": "\"".repeat(4096), "state": "open", "created_at": i64::MAX,
            "updated_at": i64::MAX, "category": "relationships"});
        let idea = json!({"suggestion_id": id, "title": "t".repeat(80),
            "summary": "\"".repeat(400), "why": "\"".repeat(400), "area": "relationships",
            "suggested_at": DAY, "state": "answered", "needs": [], "run": run,
            "run_said": "\"".repeat(400),
            "answered_in": {"run": run, "chat_id": "local"}});
        let post = json!({"post_id": id, "written_at": DAY, "text": "\"".repeat(16 * 1024)});
        let field = json!({"label": "What it would remember", "value": "v".repeat(8000),
            "source": "agent"});
        let decided = json!({"confirmation_id": id, "summary": "Remember these?",
            "fields": list(&field, 5), "decision": "approve", "decided_at": DAY});
        let covered = json!({"key": format!("web.visit:https://{}", site()),
            "scope": "always", "url": "u".repeat(2048), "via": "browser",
            "task": "t".repeat(64), "count": u64::MAX, "at": DAY});
        let item = json!({"item_id": id, "proposed_by": id, "kind": "unresolved",
            "change": "\"".repeat(2048), "why": "\"".repeat(1024),
            "evidence": list(&json!(id), 8), "proposed_at": DAY, "state": "waiting"});
        let posts = json!({"result": "feed", "posts": list(&post, 200)});
        let decisions = json!({"result": "decisions", "decisions": list(&decided, 200)});
        let requests = json!({"result": "covered", "covered": list(&covered, 1000)});
        vec![
            ("goals", listed("goals", "goals", &goal, 256), 37),
            ("ideas", listed("suggestions", "suggestions", &idea, 100), 5),
            ("feed", posts, 200),
            ("decisions", decisions, 200),
            ("covered", requests, 40),
            ("review", listed("review", "items", &item, 256), 29),
        ]
    }

    /// What's kept of an install, at the most and largest, and in how many
    /// parts each list goes: a model's name and how many there are, and how
    /// many skills, are bounded by no one, so many are taken.
    fn install_kept() -> Vec<(&'static str, Value, usize)> {
        let id = "f".repeat(64);
        let (run, name) = ("r".repeat(28), "n".repeat(64));
        let profile = json!({"profile_id": id, "sites": list(&json!(site()), 16),
            "signed_in": true, "created_at": DAY, "last_used": DAY});
        let sign_in = json!({"sign_in_id": id, "profile_id": id, "origin": site(),
            "label": "\"".repeat(64), "created_at": DAY});
        let skill = json!({"name": name, "version": "1".repeat(32),
            "description": "\"".repeat(512), "signer": id, "digest": id, "capabilities": [],
            "instructions": "SKILL.md", "program": "program", "state": "waiting",
            "files": list(&json!({"path": "p".repeat(64), "bytes": u64::MAX}), 64)});
        let folder = json!({"id": id, "name": name, "files": u32::MAX,
            "bytes": u64::MAX, "sha256": id, "kept_at": "\"".repeat(40),
            "conversation": u64::MAX, "reply": run,
            "left_out": {"links": u32::MAX, "mounts": u32::MAX, "others": u32::MAX}});
        let removed = json!({"id": id, "name": name, "folder": true,
            "files": u32::MAX, "bytes": u64::MAX, "reply": run});
        let standing = json!({"files": 64, "file_limit": 64, "bytes": u64::MAX,
            "byte_limit": u64::MAX, "given": 16, "given_limit": 16, "off": false,
            "files_in_all": 4096, "files_in_all_limit": 4096, "read": u64::MAX,
            "read_limit": u64::MAX, "conversation": u64::MAX});
        let library = json!({"result": "library", "files": [], "folders": list(&folder, 64),
            "removed": list(&removed, 16), "standing": standing});
        let day = json!({"date": "2026-12-01", "calls": u32::MAX, "input_tokens": u64::MAX,
            "output_tokens": u64::MAX, "unreported": u32::MAX, "cached_tokens": u64::MAX,
            "cost_micro_usd": u64::MAX});
        let used = json!({"model": "\"".repeat(100), "calls": u32::MAX,
            "input_tokens": u64::MAX, "output_tokens": u64::MAX, "cached_tokens": u64::MAX,
            "cost_micro_usd": u64::MAX, "unlisted": true});
        let usage = json!({"result": "usage", "usage": {"counted": true,
            "days": list(&day, 40), "models": list(&used, 200), "limits": {},
            "spent": {"today": 1, "month": 2, "month_of": "2026-12",
                "cost_today_micro_usd": 3, "cost_month_micro_usd": 4},
            "prices_of": "2026-11-30"}});
        let server = json!({"label": "l".repeat(64), "endpoint": site(), "name": "n".repeat(32)});
        let models = json!({"result": "model", "model": {"chosen": "one",
            "available": list(&json!("m".repeat(100)), 1000), "servers": list(&server, 32)}});
        vec![
            ("profiles", listed("profiles", "profiles", &profile, 32), 3),
            ("sign-ins", listed("sign_ins", "sign_ins", &sign_in, 64), 1),
            ("skills", listed("skills", "skills", &skill, 64), 8),
            ("library", library, 1),
            ("usage", usage, 2),
            ("models", models, 2),
        ]
    }

    /// Each list the owner's app reads whole comes back whole, with the
    /// most and largest records the broker's own bounds let it hold: one
    /// that goes in one part never outgrew a frame.
    #[test]
    fn the_longest_lists_come_back_whole() {
        let mut long = words_kept();
        long.extend(install_kept());
        let mut sent = Vec::new();
        for (name, whole, _) in &long {
            sent.push((*name, come_back(&of(whole.clone()))));
        }
        let expected: Vec<(&str, usize)> = long
            .iter()
            .map(|(name, _, parts)| (*name, *parts))
            .collect();
        assert_eq!(sent, expected);
    }

    /// Another request's part or answer, and what isn't an answer, are
    /// passed over. An answer that says something else than its parts did
    /// is itself alone, and so is one that came in no parts, or after one
    /// that ended.
    #[test]
    fn an_answer_is_put_together_from_its_own_parts() {
        let part = |id: &str, sizes: &[usize]| UiResponse::ActionPart {
            request_id: String::from(id),
            result: feed(sizes),
        };
        let end = |id: &str, result| UiResponse::ActionResult {
            request_id: String::from(id),
            result,
        };
        let refused = || UiActionResult::Refused {
            reason: ActionRefusal::TooBig,
        };
        let welcome = UiResponse::Welcome {
            schema_version: 1,
            session_protocol: 1,
            grants: Vec::new(),
            kept_to: None,
        };
        let sizes = |got: Option<UiActionResult>| {
            let Some(UiActionResult::Feed { posts }) = got else {
                unreachable!("not the feed");
            };
            posts.iter().map(|post| post.text.len()).collect::<Vec<_>>()
        };
        let mut parts = Parts::default();
        for other in [
            part("a", &[1, 2]),
            part("b", &[3]),
            end("b", feed(&[4])),
            welcome,
            part("a", &[]),
            part("a", &[5]),
        ] {
            assert_eq!(parts.take("a", other), None);
        }
        assert_eq!(sizes(parts.take("a", end("a", feed(&[6])))), [1, 2, 5, 6]);
        assert_eq!(sizes(parts.take("a", end("a", feed(&[7])))), [7]);
        assert_eq!(parts.take("a", part("a", &[8])), None);
        assert_eq!(parts.take("a", end("a", refused())), Some(refused()));
        assert_eq!(parts.take("a", end("a", refused())), Some(refused()));
    }
}
