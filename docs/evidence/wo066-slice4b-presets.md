# WO-066, slice 4, second part: the OpenAI and Anthropic presets

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). `use-hosted` had one preset, OpenRouter. Someone with their own OpenAI or Anthropic key had to name the endpoint, the API, the model and its window by hand, and nothing set a spend limit, so a paid model could run up a bill with only the run's token budget in the way.

## What changed

- **`use-hosted openai`** switches to `https://api.openai.com/v1`, the Responses API, `gpt-6.2-astra`, a 272,000-token window and thinking on. **`use-hosted anthropic`** switches to `https://api.anthropic.com/v1`, the Messages API, `claude-opus-5-5`, a 1,000,000-token window and thinking on. Each is the model its maker's documentation says to start with, read 2026-12-05:
  - OpenAI: `gpt-6.2-astra` takes 922,000 tokens in, of a 1,050,000-token window, and costs twice as much to send above 272,000. The preset holds its window at 272,000 so a run stays at the standard price; `--window` sets another.
  - Anthropic: `claude-opus-5-5` has a 1,000,000-token window, and thinks adaptively, always.
  - `--model` and `--window` choose another of the maker's models. A preset with `--endpoint` is refused: the preset names its endpoint.
- **A switch to a paid model sets a spend limit.** Any switch to a model OpenAI, Anthropic or OpenRouter charges for (`paid`), by preset or `--endpoint`, sets a spend limit of $100 a month when no spend limit, a day's or a month's, is set. Token limits are kept. A limit already set stays as it is.
  - The limit is counted beside the scheduler's store (`HATCHLING_SCHEDULER_DIR`), as the broker counts it. A switch whose settings don't name that store as an absolute path is refused before the key is asked for, and nothing changes.
  - When the limit can't be read or written, the switch stops before the settings change, and says so.
  - `use-hosted` runs as root, and the usage directory is the broker's user's. The limit is written as that user, by the new **`hatchling_sys::as_user`**: a child that drops to the user before it does anything, so a link the user planted there reaches only what the user may. A directory that's already that user's is left as it is; one that isn't is handed to it first, as the broker does at start.
- **It says what one chat run could cost.** A chat run's calls stop once they've sent 2,000,000 tokens, and the call that passes that finishes, so a run sends at most that and one window more. At the prices of 2026-12-04 that's at most $24.00 on `claude-opus-5-5` and $22.72 on `gpt-6.2-astra` at its 272,000-token window. Each token is priced at the model's dearest way of sending one (input or cache write), and a window past the long-context threshold at the long price. One of OpenAI's regional hosts is 1.1x. A model off the price list is counted at its provider's dearest. For OpenRouter, which states each call's cost, it says the limit counts that.
- **It says who sees what's sent:** OpenAI, Anthropic, or OpenRouter and the provider it routes to, with a pointer to what each keeps.
- **`usage::set_limits`** writes beside under a name of each process's own, so the broker and `use-hosted` writing the limits at once can't write into one file.
- **Docs:** [hosted-models.md](../hosted-models.md#the-quick-way-on-a-service-install) covers both presets, the run's cost, the default limit and who sees what. The changelog entry is `changelog.d/added-534-presets.md`, and says `model_switch::Target` gains `api`, a breaking change for `hatchling-broker`'s callers.

The installer's choice of OpenAI or Anthropic is the next part (slice 4c).

## Found before the gate

A fresh-context review read the change before the gate. It found:

| Finding | Fix |
|---|---|
| `as_user`'s child could exit with a code that meant "couldn't become the user", and a child killed by a signal read as an answer. | Its answers are 0 to 252; 253, 254 and 255 mean too large an answer, a panic and no drop. A child that didn't exit is an error. |
| The run's cost left out the call that passes the budget, the regional 1.1x, and said "price" where the standard price is meant. | Each is counted; the text says standard. |
| The scheduler store was looked for after the key was asked for, and a failed limit said only why. | It's checked first; a failed limit says the settings weren't changed. |
| The root path, the limit written as the broker's user through a planted link, had no test. | `tests/spend_default.rs`, in the root pass, plants one. |
| Root handed over a directory already the broker's user's, so a hard link swapped in between could be handed too. | A directory already that user's isn't handed. |
| Two processes writing the limits at once used one name beside. | Each its own. |
| A relative scheduler store was taken. | Refused, as the broker refuses it. |
| The docs' thinking wording, and the changelog's for OpenRouter. | Rewritten. |

Not changed: `paid` looks at the switch's own target, not at the other server a switch keeps set up. So a switch to a free model sets no limit for a paid server set up earlier by hand. A limit, once set, holds every paid call, whichever server makes it. Switching between servers is slice 5's, which will hold each paid one to a limit.

## The gate

The gate ran on the final tree, `20ffd79666a2ea8b7b34a33b958b4e9a1263e4ce` (commit `277cbc1f`): the change with main merged in at `8ab10c5e`, after the standard tier fix. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. It first ran on tree `d65b8404` (commit `7512b2cb`, 5,347 passed). Since then, two test cases were added (the refusal's reason, and a directory another user's with the user's group), a root test's failure message names its case in words rather than by its ids, main was merged in, and the docs say a preset's run asks for the standard tier. Only this record changed after the gate.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,358 passed, 0 failed, 0 skipped |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed. The root tests, `tests/spend_default.rs` and `hatchling-sys`'s `tests/as_user.rs`, are in `scripts/root-pass.sh`, which CI's root pass runs.

## Hand-breaks

Each guard was broken alone, and every break failed a test. The tree was then restored. Unbroken, the 114 `model_switch::`, `prices::`, `usage::` and `limits_cli::` broker library tests passed, and the `as_user` tests of `hatchling-sys`.

| Guard | Broken to | Caught by |
|---|---|---|
| A `:free` OpenRouter model isn't paid | it is | `a_paid_model_is_one_its_provider_charges_for`, and two switch tests |
| A hosted provider's model is paid | none is | the same, `a_paid_switch_sets_the_spend_limit_and_says_what_a_run_could_cost`, `a_paid_switch_no_limit_could_hold_changes_nothing` |
| The scheduler store must be absolute | a relative one is taken | `a_paid_switch_no_limit_could_hold_changes_nothing` |
| It's looked for before the key is asked | after | the same |
| The limit is set before the settings change | after | the same |
| A limit that couldn't be set stops the switch | ignored | the same |
| Unreadable limits stop it | switch anyway | the same |
| An unwritten limit stops it | switch anyway | the same |
| A day's spend limit counts as set | only a month's | `the_default_spend_limit_is_set_only_where_none_is` |
| A set limit is kept | overwritten | the same, and the paid switch test |
| The token limits are kept | dropped | `the_default_spend_limit_is_set_only_where_none_is` |
| A child's answer is read as its own | one off | `what_was_done_is_answered_and_read_back` |
| The last call's window is counted | not | `what_one_run_could_cost_is_said_at_the_models_price`, the paid switch test |
| A regional host is 1.1x | the standard price | `what_one_run_could_cost_is_said_at_the_models_price` |
| A window past the threshold is at the long price | the short | the same |
| An unknown window is at the long price | the short | the same |
| Sending is at the dearest of input and cache writes | input alone | the same, the paid switch test, `a_million_tokens_costs_at_most_its_dearest_read_and_its_output` |
| The long rate starts above its threshold | at it | the same two |
| A preset's API is written | not | `a_presets_api_is_the_one_written`, the paid switch test |
| A preset with `--endpoint` is refused | the endpoint is taken | `openai_and_anthropic_are_their_own_apis_and_starting_models`, `what_isnt_asked_for_properly_is_refused` |
| `use-hosted` with no preset or endpoint asks which | it's sent to the local server's | `what_isnt_asked_for_properly_is_refused` |
| Each process writes the limits beside under its own name | one name | `another_processs_write_beside_is_left_as_it_is` |
| A child killed by a signal isn't an answer | it is | `as_users_answer_is_its_childs_exit_and_no_more` |

The guards only root reaches were broken the same way, each test binary built in the sandbox and run as root, as the CI root pass runs them. Unbroken, both passed.

| Guard | Broken to | Caught by |
|---|---|---|
| `as_user`'s child drops to the user before the work | doesn't | `work_done_as_a_user_reaches_only_what_that_user_may` |
| An answer past 252 isn't passed on | it is | the same |
| A panic isn't an answer | it's 0 | the same |
| The limit is written as the user | as root | `the_default_spend_limit_is_set_as_the_directorys_user` |
| A directory the user doesn't own is handed over | one that's a directory is kept | the same |
| One whose group isn't the user's is handed over | the group isn't looked at | the same |

One break isn't caught, and can't be: handing over a directory that's already the user's. `keeper::hand_to` changes it with `chown_tree`, which leaves a file with more than one name, and a link, as they are. So a root file the user hard-linked there stays root's either way, and the test holds that. Skipping it saves root walking a tree the user may be writing in.

## Mutation

`cargo mutants --in-diff` ran on the change's diff from main, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`: on the broker against its `model_switch::`, `prices::`, `usage::` and `limits_cli::` library tests and `tests/spend_default.rs`, and on `hatchling-sys` against its library tests and `tests/as_user.rs`. It ran on tree `13ea5c55`, before the tests the misses below led to; the code it mutated is the gated tree's.

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `hatchling-broker` | 50 | 34 | 6 | 0 | 10 |
| `hatchling-sys` | 7 | 6 | 1 | 0 | 0 |

- **Missed, as the sandbox's user, and caught as root:** five in `default_spend_limit_as`'s check that the directory is the user's already (each `==` to `!=`, each `&&` to `||`, and the `!` deleted), and `as_user`'s `answer <= AS_USER_MOST` to `>`. Only root reaches them. Each was built exactly as cargo-mutants wrote it and run as root against the root tests, and each failed one. The owner's `==` to `!=` was missed there too at first: no directory in the test was another user's with the user's group. It has one now, which catches it.
- **Missed, and now caught:** `target`'s `(None, None) if local` guard made `true`, which sent `use-hosted` with no preset or endpoint to the local server's address. It was refused either way, but no test said why. `what_isnt_asked_for_properly_is_refused` now checks it asks which.
- **Unviable:** each function replaced with `Default::default()` of a type that has none (`Preset`, `Target`, `Provider`, `Defaulted`, `Cost`, `Rates`, `PerMillion`).
- `default_spend_limit_as_broker`, which looks up the broker's user and calls `default_spend_limit_as`, has no test of its own; it's the step the drill runs on a real install (slice 4c).

`outcomes.json` SHA-256: broker `e1bdd5196a2d8fb9a1dd0eaa7b1c27b8da03e8e3160af4b2dc9cf6b3aa4a0e55`, sys `241ff0e197429fa454a0f4374d4c6c1b36c1d216a54fb20d3f6890d5d4f8ac8a`. The mutation checkout and its build output were removed after the run.
