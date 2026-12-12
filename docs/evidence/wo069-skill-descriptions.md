# WO-069: memory kept at once with a skill enabled

Part of [#1152](https://github.com/undergroundrap/hatchling/issues/1152) and [#1079](https://github.com/undergroundrap/hatchling/issues/1079), [WO-069](../workorders/workorder-069-memory-with-a-skill-enabled.md). Merged in [#1171](https://github.com/undergroundrap/hatchling/pull/1171) as `783e7b44` on tree `b1810c68`.

## What changed

- **A skill's line is held, not a taint.** Each run starts with the skills list. Each skill's line there (`name@version: description`, as the run's prompt shows it) is held by the broker, the way a paste is ([#794](https://github.com/undergroundrap/hatchling/issues/794)), and the run stays clean. Reading a skill's instructions or running one still reads from outside and taints, as before ([#1078](https://github.com/undergroundrap/hatchling/issues/1078)).
- **Held for the install, never let go.** The lines are sealed in the conversation store, across a restart, after the skill is disabled, and after a new conversation starts. At most 1 KiB a skill and 64 KiB in all. A run told of a skill past either bound, or while the held set can't be read, is tainted, as before.
- **`memory_propose` holds it.** A memory whose words, reasons or description a held line supports waits for the owner, and the chat says it repeats what a skill says. In a conversation told of a skill, the reasons must be the owner's own too, in that run and every later one in the conversation.
- **The memory loop holds it.** The loop reads the held lines as it reads a paste: a keep or correction whose words a line supports waits, and beside any held line a keep's reasons must be supported by what the owner said.
- **The trail and the log** name the skills a run was told of (at most 64), never their descriptions' words. UI schema 44 adds `RunSummary.skills`. `PROTOCOL-LOCK.json` is unchanged.

## Where it differs from the draft

The draft said the descriptions are kept per conversation and "bounded like pastes, oldest let go first". As built, they're held for the whole install and never let go. Letting one go would let an old run's answer, still in a conversation, repeat a description's words as if they were the owner's. Past the bound, a run told of one more skill is tainted, as a run told of any skill was before. The bound is 64 KiB, about sixty skills' full lines.

## Tests

| Rule | Test |
| --- | --- |
| A run told of a skill holds its line and stays clean; one told of none is told nothing | `conversation_taint::tests::a_run_told_of_a_skill_holds_it_clean_and_one_told_of_none_is_told_nothing` |
| A later run in a conversation told of a skill counts as told, though its own list is empty (the skill disabled since); one after a run told of none doesn't | `conversation_taint::tests::a_run_after_one_told_counts_as_told`, `chat_run::tests::a_run_after_one_told_of_a_skill_counts_as_told` |
| After a restart, a conversation counts as told when a line is held or the held set can't be read | `chat_run::tests::a_conversation_resumes_told_when_a_description_is_held` |
| What a description says is known for every run, including a later run never told of the skill; the version is held; a line over 1 KiB isn't | `conversation_taint::tests::what_a_description_says_is_known_for_every_run`, `a_line_too_long_is_not_held_and_a_version_is` |
| Past the 64 KiB bound, or with the held set unread, a run told of one more is tainted, so `memory_propose` and the memory loop treat its conversation as having read from outside | `conversation_taint::tests::past_the_bound_a_run_told_of_one_more_is_tainted`, `what_was_kept_is_held_and_unread_taints` |
| Both bounds hold to the byte, each line counted with the one between | `conversation_taint::tests::the_bounds_hold_to_the_byte` |
| What the broker kept is held for its own runs | `conversation_taint::tests::what_the_broker_kept_is_held_for_its_runs` |
| Beside a skill, the owner's words are kept at once and a description's wait | `memory_keep_review_tests::beside_a_skill_the_owners_words_are_kept_and_its_description_waits` |
| Hostile lines: one that tells the agent what to remember, a "fact" about the owner, words in the version, a reworded reason, a later run | `memory_keep_review_tests::hostile_skill_lines_wait_and_a_later_run_gives_the_owners_reasons` |
| The memory loop: keep and correct, a fact, hidden characters, a reworded reason, a reason the owner didn't say beside a line held | `memory_loop_tests::what_a_skills_description_says_waits_in_the_loop` |
| The seat judges with the lines held, and an unreadable held set taints | `memory_seat_tests::the_seat_judges_with_the_descriptions_kept` |
| The lines survive a new conversation and a restart, and the chat's store says whether they're kept | `conversation_store::tests::the_descriptions_held_are_kept_past_a_new_conversation` |
| What a run was told is held before its answer is kept | `chat_run::tests::what_a_run_was_told_of_skills_is_kept_before_its_answer` |
| The trail names the skills, never their words | `run_trail::tests::the_skills_told_of_are_named_and_not_described` |
| A real session's run told of a skill is clean | `tests/skill_session.rs` |
| The Memory page's help says when memory waits | frontend `live-memory` tests |
| On a real install with a skill enabled, a plain memory is kept at once and one the description says waits | bench promise `memory_beside_a_skill` |
| What reaches a run before the chat registers it, a skill told of among it, is the run's own (#1173) | `conversation_taint::tests::what_reaches_a_run_before_it_is_registered_is_its_own` |

## Checks

The full chain on the merged tree (`b1810c68`), run in the sandbox with the real kernel and `HATCHLING_REQUIRE_CELL=1`, so a real-cell test can't skip:

- The gate: GL-GREEN on Rust 1.98.1 and 1.85.0 (fmt, clippy with `-D warnings`, cargo-nextest).
- Hand-breaks: 28 of 28 caught. Each one breaks a rule the change adds and checks that a test fails.
- Mutation on every changed line of `hatchling-broker`, `skill_ops.rs` and `serve.rs` among them, with the tests of `conversation_taint`, `memory_keep`, `memory_loop`, `run_trail`, `conversation_store`, `chat_run`, `memory_seat` and `serve::run_record_tests`: 148 mutants tested, 132 caught, 16 unviable, 0 missed, 0 timeouts. `hatchling-core`'s change is a new `skills` field on `RunSummary` and the schema version, with no logic to mutate.
- The frontend: `npm ci && npm run check` green in CI's [Frontend checks](https://github.com/undergroundrap/hatchling/actions/runs/48967590168).
- CI on the PR's head `8555ace8`, the same tree as the merge: every check green (54 passed, 2 skipped by design). The [promises job](https://github.com/undergroundrap/hatchling/actions/runs/48967590093/job/150610809585) installs Hatchling for real and reports `kept    with a skill enabled, what you say is kept, and what its description says waits for your yes`, then `every promise kept`.

## Review

A fresh-context review of the change, before merge, found six things, all fixed in #1171 before its chain:

1. The memory loop didn't hold a keep's reasons to the owner's words beside a description.
2. The skill's version wasn't held, so words in it passed.
3. The reasons rule held only the run told, not later runs in the conversation; now it holds the conversation (`skills_told`).
4. Test gaps: hostile lines across fields, hidden characters, a later run.
5. The bound was undocumented and had no per-skill cap; both are now in `docs/skills.md`, with the 1 KiB cap.
6. Wording nits.

Its other notes went to the release's own review.

The first full chain then caught 25 of 28 hand-breaks and missed 11 mutants. Two breaks hung a test that looped until a run was tainted, which the chain counts as not caught; the loop now has a bound. The rest were untested lines: the exact byte bounds, a reason beside a held line, the restart rule, the sealed store's answer, and `serve_session`'s own tests missing from the mutation filter. Each got a test before the second chain.

## After the merge

[#1173](https://github.com/undergroundrap/hatchling/pull/1173) followed it, part of the same issue: what reaches a run before the chat registers it, a skill it was told of among it, is held for the run. Its own chain, on `b14c6d71`: GL-GREEN, 6 of 6 hand-breaks, mutation on `conversation_taint` 31 tested, 28 caught, 3 unviable, 0 missed.
