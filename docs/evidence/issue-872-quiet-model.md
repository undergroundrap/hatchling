# #872, slice 2: the chat says when the model has gone quiet

Part of [#872](https://github.com/undergroundrap/hatchling/issues/872). Slice 1 ([issue-872-bound-output.md](issue-872-bound-output.md)) bounds a local model's calls. This slice is for the owner watching one.

## What it was

The chat's working line shows "Thinking", the time since the run began, and the tokens the model has written. The count comes from the run trail, which adds each call's `completion_tokens` when the call ends (`run_trail::count`). So during a long call nothing moves but the clock, and a model that's working looks the same as one that's stuck. In the trial behind #872, the owner watched a frozen count for four minutes.

## What it is

- **The broker already says when each wait on the model begins.** It sends an `agent_step` for the model as a call starts after a tool, and again after each reply (`run_trail::starting`, `count`), each event timed by the broker. So the time since the last such event is how long the current call has run. No broker or wire change.
- **`UsagePort::waitingSince(chat)`**: the live usage port keeps that time, beside the tokens it already keeps.
  - It's set by a model step with no tool, and not while the model is loading (the chat says "Loading <model>" then, #775).
  - It's cleared by a tool's step and by the run's answer.
  - It belongs to the main chat alone, as the token count does.
  - The demo's sample usage never waits.
- **`afterQuiet` (`components/elapsed.ts`)**: once `QUIET_MS` (a minute) has passed since that time, the chat shows one line under its working line: "No reply from the model for over a minute. If it seems stuck, Stop ends this answer."
  - It appears once and doesn't count up, so a screen reader reads it once.
  - The timer stops when the line leaves the page.
  - Ordinary calls in the trial took under 45 s.

## Tests

- `elapsed.test.mjs`: `quietLong` at 0, 59,999, 60,000 and 600,000 ms, and for a time that can't be read.
- `live-usage.test.mjs`: the wait begins at a model step's time, restarts with each reply, and isn't set by a tool, by loading, or by a step with no time. The owner's message doesn't end it; the answer does. Other chats have none.
- `live-adapter.test.mjs`: an `agent_step` from the broker sets the wait to the event's own time.
- **Seen in the demo build:** the usage port was changed by hand to report a wait from two minutes ago. The line showed under "Working on it · 2.1K tokens", beside Stop. Then the file was restored from a copy.

## The gate

- `npm run check` green.
- **Hand-breaks: all 7 caught**, each run on the built app, the file restored from a copy after:
  - loading counted as waiting;
  - a tool counted as waiting;
  - an answer not ending the wait;
  - every chat waiting;
  - a minute not being enough (`>=` as `>`);
  - an unreadable time counted as quiet;
  - the broker's time not passed to the port.

The Rust side is unchanged.
