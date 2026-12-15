# WO-072: A compressed soak: a month of use in an hour, watching what grows

**Status:** CLOSED
**Area:** `bench/` (a soak driver and judge), `.github/workflows/` (a soak job), and whichever crates hold the timers listed below
**Issue:** [#1084](https://github.com/undergroundrap/hatchling/issues/1084)
**Trust boundary:** no <!-- a timer a soak may shorten can only be shortened, never lengthened or turned off -->

## Problem

Hatchling is meant to run for months, and no test runs it for longer than minutes. What grows slowly isn't seen: memory, open files, threads, processes left behind, logs and stores on disk, and the tokens each run costs.

Running an install for real days is slow, and on this machine it can't run beside the always-on demo. But most of what grows over months grows with use, not with hours: memory per chat, files per run, rows per memory pass, processes per Room command. So the soak plays a month of an owner's use in an hour or two and measures growth against the number of operations done.

What compressing use can't reach is what the clock drives: idle and time limits, schedules, retention by age, the memory loop's cadence. Hatchling has no clock a test can speed up, and about 45 long durations live in its non-test code. Each needs its own answer.

## Scope

**In scope:**

- **A soak driver** (`bench/`). Against an install with a scripted model that costs nothing, it does what an owner would, at speed: chats (new and continued), scheduled work, memory-loop passes, the agent's computer (commands, file reads, handovers), background runs, a pause and resume, and restarts of the service. It counts each kind of operation.
- **A sampler.** At fixed steps of operations, it takes the broker's, the agent's and the host's memory, open files and threads; the processes and cgroups left behind; the bytes each store and log holds on disk; and the tokens each run sent to the model.
- **A judge.** Each measure has a stated limit, or must level off: its growth per operation over the second half must be within a stated share of the first half's. One that keeps growing fails, naming what grew and by how much.
- **An idle stretch.** Minutes with nothing asked, measuring CPU time and wakeups per minute, so the cost of leaving it on can be stated per day.
- **A CI job** that runs the compressed soak on every release candidate and on demand, keeps its results as an artifact, and compares them with the last release's.
- **The timer inventory.** Every long duration in non-test code is listed in this work order's evidence with its treatment: a setting the soak may shorten (never lengthen), or a test of its own that it fires and that what it leaves behind is cleaned up.

**Not in scope:**

- **A real multi-day run.** It's done once before 1.0, to check that the compressed results hold, and recorded then. It isn't routine.
- **Putting failures into the run.** That's #1082.
- **Fixing what the soak finds.** Each finding gets an issue of its own.

## Acceptance criteria

- [x] One command runs the compressed soak on a CI runner in under two hours, with no paid model and no network beyond the runner.
- [x] Every measure listed above is sampled. A measure seeded to grow (a test that leaks a file per chat) fails the judge, naming the measure. A clean run passes.
- [x] The idle stretch reports CPU time and wakeups per minute, and the run states them per day.
- [x] The CI job runs on release candidates and on demand, keeps its results, and prints the change from the last release's for each measure.
- [x] Every long timer in non-test code is listed with its treatment, and each treatment exists: a setting the soak shortens, or a passing test.

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0** on each changed `.rs` file, if any: `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [x] The driver's and judge's Python tests pass (`python3 -m unittest discover -s bench/tests`).
- [x] Docs that describe the changed behavior are updated in the same change.

## Evidence

Landed in #1215 (the soak, squash 294601bc) and the timer inventory's pull requests: #1221, #1223, #1224, #1225, #1228, #1230 and #1235. Two issues the soak found are fixed: #1216 and #1217, by #1218.

**The soak.**
- **One command,** on a throwaway machine, as root (`docs/soak.md`): `sudo python3 -m hatchling_bench soak --release DIR --log install.log --out soak.json`. On a CI runner, a run of 150 rounds takes 46 to 52 minutes with the stand-in model: four runs on #1215, and the run on `main` below. The soak itself reaches nothing beyond the runner. The job fetches its build tools and the last release.
- **Every measure is sampled each round,** per service:
  - its own memory (`anon`, not the kernel's file cache);
  - its CPU time, from its cgroup, so processes that ended count;
  - its processes, threads, open files, and every thread's context switches, across its cgroup and the groups under it;
  - each state-folder entry on disk, and what's in use inside the agent's disk;
  - the size of a new conversation's first request to the model.
- **The judge fails a measure that keeps growing, and names it.** `bench/tests/test_soak.py` has 41 tests. A store seeded to grow per chat fails by name. Steady growth, late growth, and growth after a warm-up all fail. Levelling off, noise, and one wild sample all pass. The same floor holds at 20, 40 and 160 rounds, and a leak emptied by early restarts is caught after them.
- **The idle stretch:** ten minutes untouched, reported per day. On #1215's runs the broker idled at about 67 CPU seconds and 2 million context switches a day, about 23 a second. The run on `main`: about 77 CPU seconds and 2.0 million context switches a day.
- **The CI job** (`.github/workflows/soak.yml`) runs on a release's pull request (the only kind that changes `CHANGELOG.md`), on a change to the soak or to what it drives the install with, and on demand. It keeps its record as the `soak` artifact. It prints each measure's change from the last release's record in `docs/evidence/soak/`, and `docs/releasing.md` adds each release's record there. v0.13.0 keeps the first, so the comparison prints from v0.14.0 on. Until then each measure prints without a change from before.
- **The run on `main`** after the soak and the first timer fixes (#1221 to #1228) landed: [run 49485438463](https://github.com/undergroundrap/hatchling/actions/runs/49485438463), on demand, on 97ca9331, in 47 minutes.
  - 150 rounds, 1867 operations, and 5 restarts, all in the first third.
  - The broker used 25.8 CPU seconds and 151,250 context switches per 1000 operations.
  - Judged: "nothing kept growing".
  - Its record is the run's `soak` artifact.

**What the runs found.**
- The activity log and the vault's access log grew without a bound. Fixed by #1218: each is kept within 16 MiB, with one older copy.
- The broker's memory levels off at about 18 MiB once restarts stop.
- A first run stopped when the Library filled. The soak's owner now clears it, as an owner must.

**The timer inventory.** A search of the product's non-test code on 2026-12-14 and 2026-12-15 found every duration of a minute or more that bounds or schedules something. `hatchling-dev` (the gate's own tools) and `hatchling-adversarial`'s fixtures were left out. Each is listed below with its treatment. None is a setting the soak shortens. Each has a test of its own that it fires and of what it leaves: the clock is moved, or a short value stands in for the real one with the real value pinned. Two rows are a ceiling on a setting, and their test is of the ceiling.

| Timer | Where | Test of its effect |
| --- | --- | --- |
| `DECIDE_SECS` 900, `UNWAITED_DECIDE_SECS` 86400 | `approvals.rs` | `an_undecided_request_lapses_and_can_no_longer_be_approved`, `a_request_waits_for_as_long_as_its_proposal_says`, `a_request_that_stops_waiting_is_told_to_the_app` |
| `DENIAL_COOLDOWN_SECS` 600, `MAX_REQUESTS_PER_HOUR` | `approvals.rs` | `a_denial_sticks_and_pauses_the_task_it_denied`, `each_revision_counts_against_the_hour` |
| `APPROVAL_TTL_SECS` 300 | `approval.rs` | `expiry_is_exact`, `an_expired_approval_is_denied` |
| `CONFIRMATION_TTL_SECS` 300 | `activation.rs` | `a_confirmation_is_good_once_for_exactly_its_activation_until_it_expires` |
| `SEEN_EVERY_SECS` 600, away days | `away.rs` | `the_owner_seen_is_kept_at_most_every_ten_minutes`, `away_past_the_setting_hatchling_pauses_itself_once` |
| `CODE_LIFETIME` 300 s | `browser_board.rs` | `a_code_is_declined_once_and_expires_unanswered_each_shown_to_the_app` |
| file in and out idle 60 s, sweep 5 s | `file_in.rs`, `file_out.rs` | `one_file_is_on_its_way_in_at_a_time_until_it_goes_idle`, `the_sweeper_lets_go_of_a_copy_left_idle` |
| `FOLDER_TIME` 300 s | `hand_over.rs` | `a_folder_that_takes_too_long_is_refused_where_it_is` |
| `MAX_AUTOMATIC_PER_DAY` | `memory_keep.rs` | `past_the_days_cap_it_is_a_card_and_replaced_ones_count` |
| `QUIET_SECS` 3600 | `memory_seat_tests.rs`, `hatchling-scheduler` `background_tests.rs` | `the_memory_loop_waits_for_an_hour_of_quiet_after_a_chat`, `a_loop_after_activity_waits_for_quiet_and_runs_once` |
| `RESTORE_SECS` 30 days | `memory_sealed.rs` | `what_the_agent_forgot_is_kept_sealed_for_30_days` |
| unused memory 90 days | `memory_usage.rs` | `unused_is_past_ninety_days` |
| a memory's own time | `hatchling-memory` `store.rs` | `purge_expired_removes_only_expired_items`, and #1221's hourly removal tests |
| price fresh 600 s, retry 60 s | `offered_prices.rs` | `a_price_is_asked_once_while_its_fresh` |
| `PASS_SECS` 86400 | `probe_memory.rs` | `a_pass_lasts_a_day` |
| Room session 3600 s, idle 900 s | `room_session.rs` | `an_idle_session_ends_at_its_idle_limit_counted_from_its_last_job`, `a_session_ends_at_its_time_limit_whatever_it_is_doing` |
| Room job 120 s, ceiling 600 s | `room_job.rs` | `a_job_past_its_limit_is_stopped_and_the_session_goes_on` |
| run 600 s, chat 1800 s | `run_launcher.rs` | `a_run_is_clocked_by_its_kind_and_told_its_deadline`, `a_hung_run_blocks_the_next_fire_until_the_timeout_reaps_it` (real cells) |
| a day's site grant | `site_grants.rs`, `web_ops.rs` | `a_day_grant_covers_for_a_day`, `a_day_grants_end_is_said_by_the_monotonic_clock` |
| `END_CHECK` 60 s | `browser_proxy.rs` | `a_sites_end_by_the_brokers_clock_is_seen_within_a_check` (#1228) |
| `IDLE_TIMEOUT` 300 s | `browser_proxy.rs` | `a_tunnel_with_nothing_passing_ends_at_its_idle_time` (#1228) |
| `WAIT_FOR_OWNER` 120 s, `FETCH_DEADLINE` 60 s | `web_ops.rs` | `a_wait_for_the_owner_ends_at_its_time` (#1228, its value pinned by #1235), `a_slow_or_failed_read_is_refused` |
| stale idea 14 days | `suggestions.rs` | `an_idea_that_waited_fourteen_days_goes_stale_when_the_page_is_listed` |
| traces 7 days | `trace_store.rs` | `runs_older_than_seven_days_are_pruned` |
| usage days 40, spend by date | `usage.rs` | `a_days_first_call_removes_the_days_past_keeping`, `spent_is_today_and_this_month_on_a_zones_clock` |
| a key quiet after 90 days | `key_seen.rs` | `a_key_goes_quiet_after_ninety_days_and_not_a_moment_before` |
| research run 3600 s | `hatchling-research` `bounds.rs` | `the_run_stops_at_its_time_bound_and_does_not_synthesize_past_it` |
| missed-fire grace 60 s, gaps 180 s, follow-up ceiling a day | `hatchling-scheduler` | `lateness_under_the_grace_is_on_time_and_at_it_is_missed`, `only_real_gaps_are_kept_and_only_the_newest`, `a_followup_delay_is_bounded` |
| admission 900 s, pairing 300 s | `hatchling-space` | `a_sweep_drops_only_expired_admissions`, `a_code_pairs_once_and_only_before_it_expires` |
| browser lifetime 1800 s | `browser_ops.rs`, `tests/browser_cell.rs` | `a_browser_past_its_lifetime_takes_no_command_and_ends_whole` (#1224), `a_browser_lives_half_an_hour` (#1235) |
| harness 600 s, at most 3600 s | `harness.rs` | `a_hung_harness_is_stopped_at_its_timeout`, `a_hung_harness_leaves_nothing_behind` (#1223) |
| relay serving, at most 7200 s | `egress_authority.rs`, `harness_relay.rs` | `a_relay_serves_what_it_asks_up_to_two_hours` (#1225), `serving_ends_at_its_deadline_or_its_stop` |
| cell runtime 3600 s, the wait on it 3630 s | `hatchling-isolation` `spawn.rs`, `hatchling-sys` `process.rs` | `an_agent_past_its_runtime_is_killed_and_the_cell_exits_124` (#1228), `wait_deadline_kills_and_reaps_on_timeout` |
| cell handshakes: ready, release and relay, 60 s each | `hatchling-isolation` `spawn.rs` | `a_child_that_never_says_its_ready_is_killed_at_its_wait`, `a_child_never_released_gives_up_at_its_wait` (#1235), `a_relay_listener_arrives_only_as_a_listening_socket_in_time` |
| run wrap-up 90 s | `hatchling-agent` `cell.rs` | `a_run_wraps_up_90_seconds_before_its_deadline` |
| model surrogate 3600 s, research surrogate 60 s | `hatchling-agent` `model.rs`, `research.rs`; broker `serve.rs`; `hatchling-egress` `surrogate.rs` | `the_models_surrogate_is_asked_for_an_hour` (#1235), `a_surrogate_lives_at_most_an_hour` (#1228), `expired_surrogate_rejected` |
| a turned-away request's wait, at most 120 s | `hatchling-agent` `model.rs` | `a_request_turned_away_waits_a_bounded_while` |
| local model I/O 300 s, forward 1200 s; https forward 600 s | `hatchling-egress` | `a_trickling_answer_ends_at_the_forwards_time`. A socket's wait is pinned, and the forward's deadline bounds it. |
| Room wait, at most 60 s (a ceiling) | `hatchling-core` `messages.rs`, broker `room_ops/tests.rs` | `a_wait_is_bounded` |
| classifier timeout, at most 60 s (a ceiling) | `output_gate.rs` | its ceiling pinned, and a longer setting refused. `the_worker_judges_and_keeps_for_the_gate_until_its_handles_go` gives a 50 ms one and sees it fire. |
| unlock: an answer 300 s, the operator 600 s | `unlock_relay.rs` | `a_quiet_side_of_an_unlock_is_given_up_on_at_its_wait` (#1230) |
| browser cell's reply 90 s | `browser_cell.rs` | `a_cell_that_doesnt_reply_in_time_ends_the_commands` (#1230) |
| harness relay I/O 300 s, handoff 60 s | `harness_relay.rs` | `a_quiet_client_is_given_up_on_at_its_wait` (#1230), `a_handoff_wait_ends_at_its_deadline_or_its_stop` |
| egress authority's start 60 s | `egress_authority.rs` | `a_quiet_authority_is_given_up_on_at_its_wait` (#1230) |
| egress authority's answer 330 s | `egress_authority.rs` | `a_quiet_authoritys_answer_is_given_up_on_at_its_wait` (#1235) |
| keeper's check 120 s | `keeper.rs` | `a_check_the_keeper_doesnt_answer_in_time_fails` (#1230) |
| tree helper 120 s | `harness_tree.rs` | `a_helper_still_running_at_its_wait_didnt_finish` (#1230) |
| spawner trees 150 s, Room disk 1500 s, take and list 120 and 180 s | `spawner.rs` | `a_spawner_that_doesnt_answer_in_time_is_given_up_on` (#1230), `a_file_that_takes_too_long_is_let_go`, `a_folder_the_spawner_lists_is_held_to_its_time` |
| a disk tool 300 s | `room_disk.rs` | `a_program_past_its_deadline_is_killed` |

**Gates.** Each slice's pull request gave its own evidence:
- a quick check with clippy on 1.98.1 and 1.85.0 and every test;
- a full chain run with real cells required (`HATCHLING_REQUIRE_CELL=1`), `GL-GREEN`;
- hand-breaks, every one caught;
- mutants in the diff, 0 missed;
- a fresh-context review, its findings handled.

#1215 changed no Rust. Its 43 hand-breaks were caught, and `bench/tests` pass. `docs/soak.md` and `docs/releasing.md` changed with it.

## Notes

- Two slices. The first is the soak: the driver, sampler and judge (`bench/hatchling_bench/soak.py`), the idle stretch, the `soak` workflow, and [docs/soak.md](../soak.md). Its first runs set the floors and allowances, which start as guesses. The second is the timer inventory, each timer with its treatment.
- The owner chose this design on 2026-12-14: a compressed soak routinely in CI, the clock-driven parts covered timer by timer, and one real long run before 1.0.
- Growth is judged per operation, not per hour, so a slow runner and a fast one judge the same.
- The driver reuses what CI's "install as a service" job already does, a release installed on a runner with a stand-in model, and the bench harness's way of driving the agent.
