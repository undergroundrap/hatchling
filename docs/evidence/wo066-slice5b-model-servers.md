# WO-066, slice 5, second part: any number of model servers

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Slice 5 lets the owner set up any number of model providers and switch between them freely. The first part held each run to its own model's server. This part lets the operator set up more than two.

## What changed

- **More servers, as files.** Beside the two in the service's settings, the first (`HATCHLING_SCHEDULER_MODEL_*`) and the other (`HATCHLING_SCHEDULER_MODEL_OTHER_*`), the operator can set up any number more: one `<name>.json` file each, in the directory `HATCHLING_SCHEDULER_MODEL_SERVERS` names (`model_servers::load`). A file gives its server's endpoint and model, and optionally the API it speaks, how hard it thinks and its window. It names no key: the vault keeps each server's key under its host, as before.
- **Only the operator sets one up.** The directory and every file must be root's (or, for a process not running as root, its own user's), and writable by no one else, as harness manifests must. The directory is read without following a link at its name, a trailing slash included; a file must be a regular file, not a link, and is checked again once open. The directory holds at most 32 servers and a file at most 16 KiB. Every file in it must be a server.
- **Checked whole, at the start.** A file that's wrong stops the start, naming the file and the field. A refusal says where a file is wrong, by line and column, and never repeats what it held, so a key put in the wrong field doesn't reach the log.
- **The list.** `SchedulerConfig::other_model` became `other_models`, the other first, named `other`, then the files' servers by name. Each run's egress is narrowed against all of them (`model_choice::destinations`), so a run reaches its own model's server and none of the others.
- **The owner's switch names its server.** `model_choice::switch_to` switches to a server by name. The switch is kept by name and endpoint; one kept before servers had names is still the switch to `other`. The app's switch doesn't name a server yet: it goes between the first server and `other`, or with no `other`, the first file by name. Naming any of them, in the app and from a terminal, is the next part.
- **Doctor** checks the directory, and names each server egress doesn't grant, to runs or to the chat.
- **Docs:** [hosted-models.md](../hosted-models.md) has a section "More than two servers". The changelog entry is `changelog.d/added-534-model-servers.md`, and lists the breaking changes for `hatchling-broker`'s callers.

## Found before the gate

A fresh-context review read the change before the gate. It found no way for anyone but the operator to set up a server, and no caller missed by the change to a list. It found:

| Finding | Fix |
|---|---|
| The docs said a file could be the broker's user's. Every service process reads the settings, the keeper and the egress authority under their own users, so a file only the broker's user owns or reads stops their start. Harness manifests are read the same way. | The docs, the setting's description and the changelog say root's, readable by all and writable by no one else. Doctor, run as root, says "must be root's". |
| A switch kept by endpoint alone, from before servers had names, matched any server at that endpoint: a file's server there would be used though the owner never chose it. | It's the switch to `other`, as it was when kept; with no `other` at that endpoint, the first server is used. Tested. |
| A refusal repeated the JSON parser's message, which quotes a value in the wrong field. | Where the file is wrong, by line and column, never what it held. Tested with a key in the window's field and as a field's name. |
| A trailing slash on the setting followed a link at the directory's name. | The slash is taken off first. Tested, with and without it. |
| The docs said the app's switch goes back to the server last switched to; it doesn't. They also said the owner may switch to them all in the app, which waits on the next part. | Both say what it does now. |
| Untested: the label in a kept switch (no two servers shared an endpoint), a file another user owns, a link at the directory's name, and doctor's check of the directory. | `servers_sharing_an_endpoint_are_told_apart_by_name`, `only_root_or_the_process_owns_a_server`, `a_link_to_a_directory_is_refused`, `the_model_servers_are_checked_for_their_grants`. |

Not changed: a file in the directory that isn't a server, an editor's backup say, refuses the start, as for harness manifests. It fails closed, and the docs say to keep such files elsewhere.

## The gate

The gate ran on the final tree, `de28888f006bc1582a98ef25ce2ba65cee7772b9`: the change on main at `2fc848bd`. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. Only this record and the work order's link to it changed after the gate.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,377 passed, 0 failed, 0 skipped |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend or protocol file changed.

Code scanning then flagged one test's assertion message for printing a user id. The values were test cases, not anyone's id, but the cases now say who owns the file in words (`only_root_or_the_process_owns_a_server`), and the gate ran again from the start on that tree, the one above. Nothing else changed, so the hand-breaks and mutation below, run on the tree before (`340075aa`), still stand: they touch no line that changed.

Two earlier runs of the gate came before those. The first failed only clippy: a test cloned a string it then dropped. The second was green, but mutation then found four gaps (below), so tests were added and the gate run again from the start.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the broker's 2,368 library tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| A server's files are writable by no one else | another user may write them | `only_the_operator_may_set_up_a_server`, `only_root_or_the_process_owns_a_server` |
| A server's files are root's or the process's | anyone's | `only_root_or_the_process_owns_a_server` |
| The directory's owner is checked | it isn't | `only_the_operator_may_set_up_a_server` |
| Each file's owner is checked | it isn't | the same |
| A link at the directory's name isn't followed | it is | `a_link_to_a_directory_is_refused` |
| A trailing slash is taken off first | it isn't, so the link is followed | the same |
| A link at a file's name isn't followed | it is | `a_file_is_a_named_json_file_and_nothing_else` |
| The directory holds at most 32 | 33 | `the_directory_and_each_file_are_bounded` |
| A file holds at most 16 KiB | any size | the same |
| Every file is a `<name>.json` | any file is a server | `a_file_is_a_named_json_file_and_nothing_else` |
| A name is at most 32 bytes | 33 | the same |
| No file is named `other` | one may be | the same |
| The version is 1 | any version | `a_wrong_field_is_refused_by_name` |
| The endpoint is https, or http to localhost | any endpoint | the same |
| The model is a model's id | any text | the same |
| The window is at least what the loop needs | any window | the same, `a_window_may_be_as_small_as_the_loop_needs` |
| A field the format doesn't have, a key say, is refused | it's ignored | `a_wrong_field_is_refused_by_name`, `a_refusal_never_repeats_what_the_file_held` |
| A refusal never repeats what the file held | it repeats the parser's message | `a_refusal_never_repeats_what_the_file_held` |
| The settings read the directory | they don't | `the_model_servers_follow_the_other` |
| Every server's host is one a run is narrowed by | only the first of them | `the_owner_switches_to_any_server_the_operator_set_up` |
| A switch kept by endpoint alone is to `other` | to any server there | `a_switch_kept_by_endpoint_alone_still_holds` |
| A kept switch names its server | it's matched by endpoint alone | `a_switch_kept_by_endpoint_alone_still_holds`, `servers_sharing_an_endpoint_are_told_apart_by_name` |
| A switch names its server | any server is taken | `servers_sharing_an_endpoint_are_told_apart_by_name`, `the_owner_switches_to_any_server_the_operator_set_up` |
| A switch needs egress to grant its server | an ungranted one is taken | `the_owner_switches_to_any_server_the_operator_set_up`, `a_switch_is_to_a_granted_server_the_operator_set_up`, `api_ops`'s `only_the_owner_switches_the_models_server` |
| Switching to the server in use changes nothing | it forgets the model the owner chose there | `the_owner_switches_between_the_operators_two_servers` |
| Doctor names each server egress doesn't grant | it says each is granted | `the_model_servers_are_checked_for_their_grants` |

## Mutation

`cargo mutants --in-diff` ran on the change's diff from main, on the gated tree, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`, against the broker's `model_servers::`, `model_choice::`, `config::`, `doctor::` and `chat_run::` library tests.

| Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|
| 95 | 75 | 0 | 0 | 20 |

- **Found by an earlier run.** Run on the tree before, mutation missed four, all in `model_servers.rs`: the 16 KiB bound written as `16 + 1024` (the test padded a file by the constant itself), a file of exactly 16 KiB refused (`>` as `>=`), a window of exactly the least the loop needs refused (`<` as `<=`), and the refusal's wording for root and for another user swapped. `the_directory_and_each_file_are_bounded` now reads a file of 16 KiB and refuses one a byte longer, `a_window_may_be_as_small_as_the_loop_needs` tries the least window and one less, and `a_refusal_says_whose_the_files_may_be` checks both wordings. Run again, on the gated tree, all four were caught.
- **Unviable:** seventeen replace a function with `Default::default()` of a type that has none (`Chat`, `Bounds`, `Step`, `SchedulerConfig`, `OtherModel`, `Server`, `Finding`, `Error`, `Held`, and the settings' tuple). Three replace `model_choice::destinations` with an empty set, `{""}` and `{"xyzzy"}`, written as a bare `BTreeSet` the file doesn't import. Each was written by hand with the type's full path and run as a hand-break on the gated tree: each was caught by `the_owner_switches_to_any_server_the_operator_set_up`, `a_run_reaches_its_own_models_server_and_not_the_others` and `a_switch_mid_launch_is_the_next_runs`.

`outcomes.json` SHA-256: `586902cb6dd311104074fca0da9fbd7b3adb57638322364533b014281b36f130`. The mutation checkout and its build output were removed after each run.
