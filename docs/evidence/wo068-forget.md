# WO-068 slice 2: the agent forgets at the owner's word, and it can be restored

Part of [#1117](https://github.com/undergroundrap/hatchling/issues/1117) and [#1112](https://github.com/undergroundrap/hatchling/issues/1112), [WO-068](../workorders/workorder-068-corrections-and-forgetting.md). Merged in [#1121](https://github.com/undergroundrap/hatchling/pull/1121) as `0f7baeba` on 2026-12-10, with follow-ups in [#1122](https://github.com/undergroundrap/hatchling/pull/1122), [#1130](https://github.com/undergroundrap/hatchling/pull/1130) and [#1132](https://github.com/undergroundrap/hatchling/pull/1132). Slice 1 is [wo068-recall-mark.md](wo068-recall-mark.md).

## What changed

- **`memory_forget`** (session protocol v42, `MemoryOp::Forget { id }`): the agent asks to forget one memory by the id its recall gave. It's asked under the user scope's `propose` grant.
- **Only a memory the run was given.** The session notes every memory id its recalls gave. Any other id is answered `Unasked`, and nothing is removed or queued.
- **Forgotten at once only at the owner's word.** That needs the chat's own run, a conversation that read nothing from outside and was given no paste, and the owner's last message asking to forget and naming the memory. Naming means one of its numbers or names, or two of its terms (half, when it has fewer). The chat says "Forgot: “…”".
- **A message that quotes someone doesn't count** ([#1130](https://github.com/undergroundrap/hatchling/pull/1130)). The owner's message must also be one line that quotes no one: no line breaks (Unicode ones included), no `>` lines, no quoted email's marks or headers. Otherwise the forget waits, and the chat says why.
- **Otherwise it waits** on the Memory page as a review item of kind `forget`, with its words and why it waits. At most 8 wait at once. Approved, the broker forgets it if it's still the memory the owner was shown; rejected, nothing changes.
- **Restore for 30 days.** A forgotten memory is kept sealed beside the items, never given to a run, the latest 48 at most. The Memory page lists them under "Forgotten by the agent", with Restore, which keeps the memory again as it was, with its record. Until then its words are refused for automatic keeping (#803).
- **Forgets can't cross other writes** ([#1122](https://github.com/undergroundrap/hatchling/pull/1122)). The broker removes a memory only if it's still as it was read (`MemoryStore::remove_as_read`), and a restore never writes over a keep beside it.
- **A forget the store failed on** ([#1132](https://github.com/undergroundrap/hatchling/pull/1132)):
  - a memory that's gone is treated as removed, and stays restorable;
  - a forget on the Memory page leaves nothing to restore.
- **The log** names the memory forgotten, or the one waiting and why, by id and a fixed reason, never its words. The run's trail counts a forget as a write to memory.
- **UI schema 41:** the review item kind `forget`, and `manage_memory`'s `recently_forgotten` and `restore`. `PROTOCOL-LOCK.json` is unchanged.

## Tests

| Rule | Test |
| --- | --- |
| Each condition for forgetting at once, and each reason one waits: a background run, read from outside, a paste, a message that doesn't name it, no grant, not given; a waiting forget is one item; approved, rejected, and approved after the memory changed | `hatchling-broker` `memory_forget::` |
| A forget before any recall is `Unasked`; after one it's `Forgotten`, and a second forget of the same id is `Unasked` | `serve::…a_run_forgets_only_what_its_session_was_given` |
| The sealed record, its bound and its 30 days; restore lifts the refusal | `memory_sealed::`, `memory_refused::` |
| Restore keeps the item as it was, with its record; its two size bounds are exact | `hatchling-memory` `store::` |
| A quoted note forgets nothing at once, and a plain ask still does | `memory_forget_tests::a_short_note_quoted_in_the_owners_message_forgets_nothing_at_once` |
| A memory changed since it was read isn't forgotten; a restore never writes over a keep | `memory_forget::tests::a_memory_changed_since_it_was_read_is_not_forgotten`, `store::tests::a_restore_never_writes_over_a_keep_beside_it` |
| A store that fails after taking a memory out; the page's Forget leaves nothing to restore | `memory_forget_tests::a_memory_the_store_failed_on_is_forgotten_only_if_its_gone`, `forgotten_on_the_memory_page_nothing_is_left_to_restore` |
| The call and each answer | `hatchling-agent` `memory_forget` tests |
| The Review page's forget item; the forgotten list and Restore | frontend tests |

## Checks

Each PR ran one full chain on its own head's tree. Each full gate was clean with `HATCHLING_REQUIRE_CELL=1`, with clippy, build, nextest and doc on both toolchains.

| PR | Tree | Hand-breaks | Mutation |
| --- | --- | --- | --- |
| #1121 | `ab56b6fe` | 34 of 34 | memory 8 caught; broker 95 caught, 26 unviable; agent 24 caught, 3 unviable; 0 missed |
| #1122 | `a57ef535` | 20 of 20 | memory 21 caught, 14 unviable; broker 26 caught, 17 unviable; 0 missed |
| #1130 | `a8e1631f` | 12 of 12 | 11 caught, 1 unviable; 0 missed |
| #1132 | `25e85131` | 5 of 5 | 12 caught, 2 unviable; 0 missed |

The frontend's `npm run check` was green on #1121, with live-adapter coverage at 100%.

Each PR also had a fresh-context review, and all its findings were fixed before the merge. #1121's had 17, among them a restore written over another memory and a message sharing only a number forgetting at once.

## Owed

Five items #1121 and #1122 left for later were checked against the code on 2026-12-11. One isn't a problem: lifting a refusal on restore goes by the words, but a restore is the owner asking for exactly those words. The other four are still true, plus one #1122 left that's still true too:

- [#1143](https://github.com/undergroundrap/hatchling/issues/1143): the owner can't forget anything once the forgotten list can't be read.
- [#1144](https://github.com/undergroundrap/hatchling/issues/1144): a forget the owner rejected is asked again by the next run.
- [#1145](https://github.com/undergroundrap/hatchling/issues/1145): two forgets of one memory at once can lose its restore copy.
- [#1146](https://github.com/undergroundrap/hatchling/issues/1146): a correction already kept can leave the memory it retires hidden from the owner.
- [#1147](https://github.com/undergroundrap/hatchling/issues/1147): a waiting forget outlives a restore of its memory.
