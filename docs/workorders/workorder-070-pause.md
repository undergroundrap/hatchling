# WO-070: Pause: everything that runs without the owner, at once, and on its own when they've been away

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (the pause, the dispatcher's schedules and follow-ups, the background clock's gate, Stop for runs in flight, the local API, the command line), `crates/hatchling-scheduler` (a schedule that must keep running), `crates/hatchling-core` (the pause's state, the owner's actions and settings on the wire), `frontend/` (the switch, the note on every page, what was paused), `docs/`
**Issue:** [#673](https://github.com/undergroundrap/hatchling/issues/673)
**Trust boundary:** yes

## Problem

Hatchling runs work the owner isn't watching: schedules they approved, follow-ups those runs set, the background loops (WO-054). An always-on agent should never keep spending, or acting, for someone who's stopped looking. Today the only way to stop it all is one schedule at a time, and nothing notices when the owner has been away for weeks.

WO-054's background clock already takes a pause as an input and honors it before each run and each step, but nothing sets one: the broker passes "not paused".

## Threat model

| Threat | What stops it |
|---|---|
| A run, or text it read, lifts the pause | Only the owner lifts it: their app connection or the command line on the machine. No session op reads or writes it, so a run can't. |
| Paused, something still runs and spends | The pause is checked where each kind starts: a schedule's fire, a follow-up, a background run, and before each background step. A run in flight that the owner didn't start is stopped, as Stop stops one (WO-051). A test starts each kind while paused. |
| Resumed, everything missed fires at once | On resume, each schedule's next fire is worked out from now. What was missed is listed for the owner, never run. |
| A run keeps Hatchling from noticing the owner is away | Only the owner's own actions count as being there: a message in the app's chat, an action through the app's connection, or the command line. A run's output, a channel's message or a schedule firing doesn't. |
| The away pause stops something the owner needs | A schedule the owner marks *keeps running* (a backup, say) is never paused by being away; the owner's own pause still pauses it. The away pause is a setting: 14 days by default, the owner's number, or never. |
| The owner doesn't know it's paused, or why | Paused, every page says so, since when and why (the owner's pause, or away since when), with the switch to resume. The next time the owner opens the app after an away pause, they're told what was paused and when. |
| The pause is lost in a restart, and work starts again | It's kept as one sealed entry beside the background clock's, under the vault's key, and read before the dispatcher's first tick. One that can't be read is taken as paused, and said. |

## Design

- **The pause** is one sealed entry in the schedule store: paused or not, since when, and why (`owner` or `away`). Set by the owner's `pause`, lifted by their `resume`; the away pause sets it with `away`.
- **What it holds back:** schedules' fires and the follow-ups they'd start, and the background clock (its gate's `paused`). Runs the owner starts in the chat aren't paused: they're the owner looking.
- **What it stops:** a scheduled, follow-up or background run in flight, through Stop (WO-051), so its record says it was stopped and why.
- **Resume:** each schedule's next fire is worked out from now, and the fires missed while paused are listed for the owner: which schedule, and when it would have fired. None of them runs.
- **Away:** the broker keeps when the owner was last there (as above). Past the setting's days, it pauses with `away`, except schedules marked *keeps running*. The owner's next action in the app is told what was paused and since when; resuming is theirs.
- **The command line:** `hatchling-broker pause`, `resume` and `paused`, for an owner at the machine, as other owner commands are.

**On the wire, for the maintainer's approval:**
- UI actions `pause` and `resume`, the owner's alone (refused on any other connection, as Stop is).
- The pause's state on the setup reply: paused, since, why, and the missed fires to list.
- The settings: the away days (a number, or never).
- A schedule's `keeps_running` flag, set by the owner on a schedule they approved.

**Slices:** (1) the pause and resume, what they hold back and stop, the command line; (2) the app's switch and the note on every page; (3) away, its setting and *keeps running*.

**Approved by the maintainer, 2026-12-12,** as written here, the protocol changes above included.

## Scope

**In scope:** the above.

**Not in scope:** pausing the owner's own chat; pausing a channel's incoming messages (they're answered by chat runs the owner's message starts); waking a sleeping machine.

## Acceptance criteria

- [x] Paused, no schedule fires, no follow-up starts, no background run starts and none takes another step; a test tries each kind. `paused_nothing_starts_and_what_ran_waits_for_the_resume` and `paused_a_due_followup_doesnt_start` (`hatchling-scheduler`, `tests/dispatcher.rs`), `paused_the_brokers_tick_starts_nothing` (`hatchling-broker`, `schedule_ops.rs`), `the_pause_holds_every_loop_and_each_catches_up_once` (`hatchling-scheduler`, `background_tests.rs`) and `the_owners_pause_holds_the_clock` (`hatchling-broker`, `background_ops.rs`).
- [x] Pausing stops a scheduled, follow-up or background run in flight, and its record says it was stopped by the pause; a chat run the owner started isn't stopped. `the_owners_pause_ends_a_scheduled_run_in_its_cell_and_not_a_chat_run` (`hatchling-broker`, `tests/schedule_run.rs`: a scheduled run and a follow-up's, in real cells, beside a chat run), `a_run_in_flight_as_the_owner_pauses_is_killed_and_ends_paused` (`run_launcher.rs`), `pausing_stops_the_runs_without_the_owner_and_those_launched_until_resumed` (`pause_ops/tests.rs`), `a_run_the_pause_stopped_is_said_to_be_the_pauses` (`chat_run.rs`) and `paused_a_landed_claim_is_settled_as_stopped_and_never_launched` (`hatchling-scheduler`, `dispatcher.rs`). **Except** a background loop's run: it's stopped at the clock's next step, and recorded as stopped, not as the pause's. That was left as it is in slice 1b's review (below), and is ticked as accepted.
- [x] Resumed, each schedule fires next from now, and the fires missed while paused are listed and none runs; a test pauses across several due times. `resumed_each_schedule_moves_on_from_now_and_its_missed_fires_are_listed`, `missed_fires_are_counted_to_their_bound` and `a_fire_retried_while_paused_stays_due_and_isnt_missed` (`pause_ops/tests.rs`).
- [x] No session op lifts or reads the pause; a test sends every op while paused. `no_session_op_lifts_or_reads_the_pause` (`hatchling-broker`, `serve.rs`): a run's session sends an op of every kind, and every schedule and hook op, as both are kept where the pause is. Its writes reach that store (a schedule, a feed, a follow-up and a hook are created and cancelled), and the pause is as it began. No session reply has a place for the pause. Every op of every kind isn't sent: the other kinds' stores don't hold it. Only the owner pauses or resumes, over the local API or at the command line: `only_the_owner_pauses_and_resumes` (`api_ops.rs`), `the_pause_commands_are_the_owners_own` (`cli.rs`).
- [x] The pause survives a restart; one that can't be read is taken as paused. `the_pause_survives_a_restart_and_one_unread_is_a_pause` (`pause_ops/tests.rs`).
- [x] After the setting's days with no action of the owner's, everything but *keeps running* schedules pauses, and the app says what was paused and since when; a run's or a channel's activity doesn't count as the owner's. Tests cover each. `away_past_the_setting_hatchling_pauses_itself_once` and `only_what_the_owner_does_counts_as_being_there` (`away/tests.rs`), `only_the_owner_sets_the_away_days_and_only_their_doing_is_seen` (`api_ops.rs`), `away_only_what_keeps_running_fires` (`tests/dispatcher.rs`), `the_away_pause_spares_the_runs_that_keep_running` (`pause_ops/tests.rs`); the app's in `live-setup.test.mjs` and `pause-note.test.mjs`.
- [x] Every page says when Hatchling is paused, since when and why, with the switch. (Slice 2 for the owner's pause; the away pause's note, which spares *keeps running* schedules, came with slice 3c.) `pause-note.test.mjs` and `live-setup.test.mjs`.
- [x] Each new guard fails its test when removed: every slice's hand-breaks were all caught (below).

## Gates

See [TEMPLATE.md](TEMPLATE.md#gates). It changes the UI protocol (above), stated here for the maintainer's approval with the design.

## Evidence

Each slice's full chain ran on its PR's head, and main's tree after each squash merge equals that head's. Hand-breaks remove one guard each; mutants are those in the slice's diff.

| Slice | PR | Hand-breaks | Mutants |
|---|---|---|---|
| 1a, the pause, resume and the command line | #1197 | 25 of 25 caught | 64 caught, 14 unviable, 0 missed |
| 1b, the pause stops what's in flight | #1198 | 24 of 24 caught | 55 caught, 14 unviable, 0 missed |
| 2, the app's switch and note | #1199 | 33 of 33 (app) | no Rust changed |
| 3a, *keeps running* | #1200 | 24 of 24 caught | 53 caught, 12 unviable, 0 missed |
| 3b, the away pause and its setting | #1201 | 26 of 26 caught | 47 caught, 9 unviable, 0 missed |
| 3c, the app's part | #1202 | 31 of 31 (app) | no Rust changed |
| The close: the tests no criterion had alone | this PR | 3 of 3 caught | tests only |

Each slice had a fresh-context review; its findings were fixed in the slice, or left as they are with the reason in the notes below.

## Notes

- **Slice 1a (the pause, what it holds back, resume, the command line):**
  - Paused, the dispatcher's tick still takes the runs in flight as they end, and tells of those that failed; an answer waits for the resume ([#1267](https://github.com/undergroundrap/hatchling/issues/1267)); it starts no fire, settled claim or hook. A channel's message that arrives while paused is taken, so it starts no hook when the pause is lifted.
  - A pause that can't be read is said as `by: unreadable`, with no `since`: the design's "one that can't be read is taken as paused, and said".
  - Pausing again keeps the pause as it began, except that the owner's pause takes the place of an away one, never the other way.
  - The fires missed are answered to `resume` (`resumed`), counted to 1000 a schedule. Showing them in the app, on the setup reply, comes with the app's switch (slice 2).
  - A fire the owner retries while paused is theirs: it stays due across the resume, runs once the pause is lifted, and isn't listed as missed.
  - Stopping a scheduled, follow-up or background run already in flight when the pause begins is slice 1b. It's also where these go, from slice 1a's review:
    - A claim made just before the pause whose write landed but wasn't confirmed is still the dispatcher's to settle, and would launch after the resume: 1b settles it as stopped by the pause.
    - A tick reads the pause before it fires: a pause that lands between that read and a launch answers `paused` while one run starts. 1b serializes the pause with the tick, or checks again just before a launch.
  - `hatchling-broker paused` reads the pause from what's set up, which needs the vault keeper: when the keeper can't say, neither can `paused`. Slice 2 gives the pause a read of its own if the app needs one.

- **Placement (the maintainer, 2026-12-12):** v0.13, "Always on", from `Later`. WO-054's last criterion, the pause, is this work order's: WO-054 closes when it lands.
- WO-054's clock already honors the pause in its tests (`the_pause_holds_every_loop_and_each_catches_up_once`); this builds what sets it.
- **Slice 1b (the pause stops what's in flight):**
  - Each scheduled, follow-up or hook run is held on a board by its schedule store while it runs. Pausing, once written, stops each one, its whole tree, as Stop stops a chat run. The board keeps that the store is paused until it's resumed, so a run launched as the pause lands, between a tick's read of it and the launch, is stopped as it's put on the board. That's 1a's review finding of a launch racing a pause.
  - A run the pause stopped ends `paused`: its result is kept as a failed run's, said as "You paused Hatchling, so it stopped this run.", and a follow-up it asked for is held for the owner, as for a Stop. It fires no hook on its schedule's finishing: it didn't finish.
  - A claim that may have landed before the pause (1a's other finding) is settled while paused: written as a run the pause stopped, so it's delivered as one and never launched after the resume. One whose write fails again stays unsettled, and nothing launches.
  - A background loop's run isn't on the board: the clock already stops it at its next step once it reads the pause (1a), and it runs again once nothing holds it.
  - A chat run the owner started isn't on the board, and runs on.
  - A claim left unsettled across a pause is the pause's even if the owner resumed before the next tick: the dispatcher is told how many times the owner has paused, and each unsettled claim remembers the count it was made under. The board is lifted before the resume is written, so a tick that reads the pause lifted never launches a run the board would stop.
  - From the slice's review, left as they are: a run launched as the pause lands starts its cell and is killed at once, rather than being refused before its cell starts (no escape, a cell start spent); the board stops every run without the owner whatever stopped it, so the away pause (slice 3) must pass why it paused and spare *keeps running* schedules; a background loop's run is recorded as stopped, not as stopped by the pause, and is stopped at the clock's next tick, within a minute; a run that ended but wasn't yet taken when the pause lands is taken as stopped by it, as with Stop (WO-051) (changed since: it keeps its answer, [#1267](https://github.com/undergroundrap/hatchling/issues/1267)).
- **Slice 2 (the app's switch and the note on every page):**
  - The pause is read from the setup reply (`paused`, since when and why), which the app reads as the connection opens, when the owner comes back to its window, and after each pause or resume. While paused, every page shows a note above its content, with Resume; the agent's status says Paused, and why when it's the away pause, in the place of Connected: anything of the owner's own (a run, an interrupted chat, an approval) is said first. **Settings › General › Pause** is the switch.
  - One pause or resume is asked at a time: a second click while one is in flight asks nothing. One asked with no answer (the connection closed first) is said as not confirmed, never as not done, and what's set up is read again. A pause or resume that may have been done reads the schedules again too: a resume moves them on and removes a one-shot that missed its fire, with no event of its own.
  - The missed fires are shown from the `resume` answer, once, as the owner resumes in the app: each schedule by its task when the owner wrote it ("Scheduled work" otherwise), how many runs it missed (to 1000, said as "1000 or more"), from when, and that none of them ran. Names are taken before the resume, as a one-shot that missed its fire is removed by it. The setup reply doesn't carry them: a resume from the command line lists them there, and the app doesn't list them again. Keeping them for the app after a resume elsewhere would be a protocol change, for the maintainer.
  - The setup reply is refused when the vault keeper can't say who opens the vault. Then the app shows no note, and Settings says it couldn't read whether Hatchling is paused, with Pause and Resume buttons, which don't need the keeper. The pause itself holds either way. A read of the pause of its own, for the app and `hatchling-broker paused`, would be a protocol change, for the maintainer.
  - The sample workspace has no broker, so no pause: the switch and the note are the connected app's.
- **Slice 3a (*keeps running*, before the away pause itself):** so that main never pauses a schedule the owner meant to keep running, the mark lands first, and the away pause (3b) and the app's part (3c) after it.
  - `ScheduleOp::KeepRunning` (v45), as `resolve` is the owner's alone: a cell's session is refused it. Only a schedule whose task the owner wrote can be marked, one they approved from a proposal included; any other is `not-found` (an agent's, a follow-up or a space's task included, a feed, or one stored before the broker recorded who wrote its task, which may be an agent's), so a run can't make work that outlasts the owner's absence. The mark moves the record's revision on, so a tick that read the schedule before it has its claim refused and reads it afresh. A listing says which keep running.
  - The dispatcher is told which pause is on: none, the away one, or one that holds everything (the owner's, or one that can't be read). Away, only marked schedules fire; no other fires, and no hook starts, on an event or on a marked run's end. A claim left unsettled across the away pause is the pause's, as for any pause, even a marked schedule's; one settled while it's on launches only if its schedule is marked.
  - A marked schedule's run says so to the launcher, and the board spares it while the away pause is on, in flight or launched. The owner's own pause, taking the away one's place, stops it as any.
  - Lifting the away pause leaves a marked schedule as it is, so one due then runs at the next tick and isn't listed as missed. Lifting the owner's moves it on as any.
  - Follow-ups and background loops are never spared: they're held by the away pause as by the owner's.
  - A pause that can't be read held everything back, so pausing for the owner's being away writes it afresh as the owner's, never as the away pause.
  - For 3b, from the review: the away pause is set once, as the owner's absence passes the setting, not again each tick: each pause settles an unsettled claim as its own, so pausing every tick would drop a marked schedule's fire whose claim was unsettled. A marked run in flight stays spared when the owner unmarks it; they're there, and can pause.
  - Nothing sets the away pause yet: that's 3b, with the owner's presence and the days setting. The command line's away wording already says marked schedules still run.
- **Slice 3b (the away pause, its setting, and the owner's presence):**
  - Being there is the owner's own doing through the local API, which the command line goes through too: each action is sorted as being there or not, by name, so a new action is sorted when it's added. Not being there: what the app reads by itself as it connects, refreshes or opens a page (`read_setup`, any listing, opening a file, the feed, the runs' trace), and anything a caller other than the owner does. Channels and runs don't go through the API's actions at all.
  - When the owner was last there is one sealed entry in the schedule store, beside the pause's, written at most every ten minutes per broker, so it's at most that far behind them. Never kept (an upgrade) or unreadable, it's counted from the broker's next check: a spoiled entry neither pauses Hatchling at once nor keeps it from pausing.
  - Before each tick, past the setting's days, the broker pauses with `away`, once: never over a pause already on, whoever's, so the owner's own pause, or one that can't be read, stays as it is. Resuming is the owner's, and counts as being there, so the count starts afresh.
  - The setting (`set_away`, v48) is the owner's, kept in the owner directory as the memory mode is: 1 to 365 days or never, two weeks until they choose, and when what's kept doesn't read or is out of range. The setup reply says it.
  - Left as it is: unlocking the vault after a restart isn't counted as being there (the unlock is the keeper's, before the broker starts). After a long time away with Hatchling stopped too, it pauses as it comes back; the note says so, and the owner resumes.
  - From the slice's review: a sighting kept by a clock that was ahead doesn't hold later ones back, and isn't counted from: past now by more than ten minutes, it's counted from now. Left as they are: something that can delete or spoil the sighting's entry each few days keeps the count from ending, but it could delete the pause's own entry as well; a resume whose sighting couldn't be written, though the pause's could, is paused again at the next tick, as the store fails one write and not the other; and a sighting that lands just after the tick that crosses the setting read it is paused once. Each is the owner's to see and resume. A channel-only owner is paused after the setting's days, as only the app and the command line say who's there; 3c's note should say so. The setting that can't be read falls back to two weeks, as documented, not to the shortest. The loop's call before each tick (`dispatch_forever`, which never returns) isn't reached by a test.
- **Slice 3c (the app's part):**
  - The away pause's note, on every page while it's on: Hatchling paused itself while you were away, since when, that only what the owner does in the app or at its command line counts, and that schedules they marked to keep running still run while everything else waits, with Resume.
  - **Settings › General › Pause** offers when Hatchling pauses itself: after a day, 3 days, a week, 2 weeks, 30 or 90 days, or never, with what counts as being there and what keeps running. Days set at the command line are offered among them. With scheduling off there's no setting, so none is offered. A setting that didn't take is said; one with no answer is said as not confirmed, and read again.
  - A schedule's menu offers **Keep running while I'm away**, or **Pause it while I'm away** once marked, and its card says it keeps running. Only one whose task the owner wrote offers it: the app asks the schedules' port, which answers from the broker's listing. The change is the schedules port's own, not an app command: the app's command union is frozen (PROTOCOL-LOCK), and the pause is the setup port's in the same way. The sample workspace has no broker, so neither.
  - From the slice's review: picking a choice saves nothing, as a keyboard stepping through them would set each in turn, Never among them; **Save** does, one at a time, and the choice is described by what counts as being there. Paused while the owner was away, Settings says what still runs and offers **Pause everything**, the owner's own pause taking the away one's place, and Resume, not a switch that reads as all paused. Unmarking reads *Pause it with everything else while I'm away*, not as pausing it now. A mark with no answer reads the listing again, as it may have been made; a refusal says it may be that scheduling is off; an away setting answered with something else is said as unconfirmed, and read again.
