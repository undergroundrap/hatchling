# WO-066, slice 5, third part: switching to any server by its name

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Slice 5 lets the owner set up any number of model providers and switch between them freely. The second part let the operator set up any number of servers, as files. This part lets the owner switch to any of them by name: in Settings, and from a terminal.

## What changed

- **The protocol, version 35.** `read_model` lists every server set up, `servers`, the first first, each with its `label` (`first`, `other`, or its file's name), endpoint and model, and names the one in use, `server`. Both are left out with one server, and with scheduling off. `switch_model_server` takes a `server`, by its label, and with it the `endpoint` the owner was told it answers at.
- **Where the owner agreed, and only there.** A switch by name carries the endpoint the owner was shown, and the broker refuses a server the operator has since moved (`model_choice::NotSet::Moved`, answered `bad_request`). So if the operator changes a server while the owner's dialog is open, the owner's words don't go to a host the dialog never named. A switch by name is checked against egress as the other is, for runs and for the chat.
- **Settings** lists every other server by its model and where it answers. It tells apart two servers whose models share a name, and asks before each switch, naming where the owner's words would go. The single-other view, kept for brokers before v35, is gone: the handshake takes only v35, and from v35 `other` is set only when `servers` are listed.
- **`hatchling-broker models`**, run as the owner, lists the servers and marks the one in use. `hatchling-broker models use <name>` says where the owner's words would go and switches only when they type yes, as `skills enable` does. It's a client of the local API, as `limits` is, so the same checks hold. What it prints from the operator's settings has anything a terminal would act on escaped.
- **Docs:** [hosted-models.md](../hosted-models.md), [local-api.md](../local-api.md), [install.md](../install.md) and [windows.md](../windows.md). The changelog entry is `changelog.d/added-534-switch-by-name.md`, with the breaking changes for `hatchling-core` and `hatchling-broker`.

## Found before the gate

A fresh-context review read the change before the gate. It found the switch went to the right server, `first` included, never half-set the new fields, and refused anyone but the owner. The UI can't inject markup, and the generated schema and TypeScript match the Rust types. It found:

| Finding | Fix |
|---|---|
| `models use` switched at once, and its answer named the server and model but not where the words go. A mistyped name would send the owner's words to a hosted provider. | It says where they'd go, the endpoint and model, and switches only on a typed yes. Tested: no yes switches nothing, and only `yes` on its own line, read from a bounded line, is a yes. |
| A switch was tied to the server's name, not to the host the dialog named. If the operator changed a server's endpoint while the dialog was open, Switch went to a host the owner never agreed to. | The switch carries the endpoint shown, from Settings and the terminal both, and the broker refuses one that moved. Tested in `api_ops` and both frontend paths. |
| With scheduling off, the terminal said only one server was set up, however many were. | It says none is listed, because only one is set up or scheduling is off, and that `doctor` says which. `local-api.md` says both leave the lists out. |
| No test showed a switch by name was checked against egress: each ran after both hosts were granted. | `a_switch_by_name_goes_only_where_the_owner_agreed` tries it with neither granted, then only the first. |
| No test showed Settings waited for the owner's yes: its dialog always said yes. | A dialog that says no, and nothing is sent. |
| The fallback for brokers before v35 couldn't run, as the handshake takes only v35. | Removed, with its test. |
| The earlier part's changelog still said the app's switch didn't name a server; there was no changelog entry for this part, and the shell command lists didn't name `models`. | All three fixed. |
| The first server's endpoint and model, which are only trimmed, were printed to the terminal raw. Only root sets them. | Printed with anything a terminal would act on escaped. Tested. |
| A refused switch's log didn't name the server. | It does. |

## The gate

The gate ran on the final tree, `fe9fa7a30ddd39fb132a9766fe3511a4df034d8c`: the change on #1036's head, `790b7a96`. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. Only this record and the work order's link to it changed after the gate.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,390 passed, 0 failed, 0 skipped |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

The frontend's `npm run check`, on Windows, passed: typecheck, lint, design, the protocol and seam checks against the regenerated schema, format, and 728 unit tests with the live adapter at 100% coverage.

An earlier run of the gate, on the tree before, was green, but a hand-break then found a gap (below), so a test was added and the gate run again from the start.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the broker's 2,380 library tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| A switch by name needs egress to grant its server | any server is taken | `a_switch_by_name_goes_only_where_the_owner_agreed` |
| The broker hears where the owner was shown the server | it doesn't | the same |
| A server that moved since is refused | it's switched to | the same |
| `first` is the first, not another server | it's looked for among the others | `only_the_owner_switches_the_models_server` |
| With scheduling off, no server is listed | they're listed | `with_scheduling_off_no_server_is_offered` |
| The first is named in use when it is | `other` is | `only_the_owner_switches_the_models_server`, `the_owner_switches_between_the_operators_two_servers` |
| The terminal switches only on a yes | without one | `no_yes_switches_nothing`, `use_switches_by_name_on_the_owners_yes` |
| Only `yes` is a yes | any case of it | `only_yes_is_a_yes` |
| The answer is read from a bounded line | 4 KiB | the same |
| The operator's settings are printed escaped | raw | `a_setting_is_never_printed_for_the_terminal_to_act_on` |
| The terminal sends where the owner was shown the server | it doesn't | `use_switches_by_name_on_the_owners_yes` |
| A server without a name is never marked in use | it is, when none is in use | `the_servers_are_listed_by_name` |
| The server in use isn't asked about again | it is | `only_a_server_set_up_is_switched_to` |
| Only a server by that name is switched to | any is | `only_a_server_set_up_is_switched_to`, `use_switches_by_name_on_the_owners_yes` |
| Back to the first is no other | it's sent as other | `use_switches_by_name_on_the_owners_yes` |
| `models` is a command | it isn't | `the_models_command_is_the_owners` |

The first run of these, on the tree before, didn't catch the scheduling-off listing: no test had scheduling off with servers set up. `with_scheduling_off_no_server_is_offered` was added.

In the frontend, each broken alone and run against the unit tests:

| Guard | Broken to | Caught by |
|---|---|---|
| Settings switches only on the owner's yes | it switches when asked | "a switch the owner doesn't agree to is never sent" |
| Settings sends where the dialog said the words go | it sends no endpoint | "every other server the operator set up is offered by name…" |
| The adapter sends the endpoint | it doesn't | "a switch is answered with the model as it stands…", "a switch to a server by its name sends the name, and where it was shown" |
| Back to the first is no other | it's sent as other | "a switch is answered with the model as it stands…" |
| The server in use isn't offered | it is | "every other server…", "a switch the owner doesn't agree to is never sent" |

## Mutation

`cargo mutants --in-diff` ran on the change's diff from #1036's head, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`, against the broker's `model_choice::`, `api_ops::`, `models_cli::`, `limits_cli::` and `cli::` library tests. It ran on `c4173731`, whose code is the gated tree's: since then the base gained #1036's test relabelling, and this part gained the scheduling-off test.

| Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|
| 57 | 49 | 0 | 0 | 8 |

- **Unviable:** all eight replace a function's result with `Default::default()` of a type that has none: the four model actions' `(UiActionResult, ApiOutcome)`, `models_cli::parse`'s `Command`, and `Session`'s `open`, `open_as` and `ask`.

`outcomes.json` SHA-256: `5f3c97861a500e8b9e0462780de1a2c9a39d69cfd5a00844638eae3beb21831a`. The mutation checkout and its build output were removed after the run.
