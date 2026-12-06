# WO-066, slice 5, fourth part: more providers set up beside the model in use

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Slice 5 lets the owner set up any number of model providers and switch between them freely. The second part let the operator set up any number of servers, as files; the third let the owner switch to any of them by name. This part sets them up: one command per server, and at install, several at once.

## What changed

- **`use-hosted … --add` and `use-local … --add`** set a server up beside the one in use, and change nothing about the model in use. The server is a file in the operator's directory of servers, `/etc/hatchling/models` unless the settings name another, named for the provider, `local`, or `--name`. As a switch does, it asks for the key at its prompt when the vault holds none, sets a spend limit for a paid model when none is set, and lets egress allow and grant the host, for runs and for the chat. A local server must have the model. `--endpoint … --add` needs `--name`.
- **Nothing half-done.** The file is written whole beside the directory, in a file made new, and moved in. Then every server in the directory must load as the broker will read it, or the file is put back as it was. The settings are backed up and written whole after; if that fails, the file is put back too. A server set up already is said so, and nothing changes: as the first, the other, or under another name in the directory, by its endpoint and model.
- **Only the operator's directory.** Before anything is written, the directory must load as the broker would load it, root's and writable by no one else, every file in it readable by all (as each of the service's processes reads them under its own user). The directory holding it, where the file is written first, must be root's alone too. A link left where the file is written first is removed, never followed. A blank directory setting is none, so the add names the directory it wrote in.
- **The installer and `get-hatchling.sh`** take `--add <providers>`: `--hosted openrouter --add openai,anthropic` sets up OpenRouter's model and the other two beside it, each asking for its key in turn at a terminal. With the input piped, only the model used reads it; a provider added then needs its key in the vault already, or is set up after. A provider named twice, or the one used, is refused before anything is installed, by `get-hatchling.sh` before anything is downloaded. `get-hatchling.sh` ends with the `--add` command for each provider not set up.
- **Docs:** [hosted-models.md](../hosted-models.md) and [install.md](../install.md); the broker's operator help. The changelog entry is `changelog.d/added-534-several-at-install.md`, with the breaking change for `hatchling-broker`.

## Found before the gate

A fresh-context review read the change before the gate. It found `reaching` only adds the server's host to egress and never removes one, the add never touches the model in use or the owner's choices, the settings are left as they were on every failure, and `--add` can't inject an argument in either script. It found:

| Finding | Fix |
|---|---|
| Run again as it said, with a key piped, the installer could seal the first provider's key for an added provider's host: the first's key already in the vault, its `secret add` read nothing, and the added one's read the pipe. | An added provider reads a key only at a terminal; piped, it reads nothing, and one whose key isn't in the vault stops the install, saying how to set it up after. The message names what to do. |
| An existing directory wasn't checked before writing, and its parent, where the file is written first, never: a broker-writable parent could point the write, through a link, at any file. | The directory must load as the broker loads it before anything is written, and its parent must be root's alone. A link at the temporary file is removed and the file made new. The file is put back the same way it's written. Tested, each. |
| A blank directory setting wrote to the default directory but left the setting blank, so the broker never offered the server. | A blank setting is none: the add names the directory. Tested. |
| A directory root can read but the service's processes can't passed the check, and the broker would then fail to start. | Every file there must be readable by all, and the directory too. Tested. |
| A server already in the directory under another name was set up twice. | It's said so, and nothing changes. Tested. |
| CI didn't show the broker offers the servers added, and didn't print the restore's log on failure. | The owner lists them with `hatchling-broker models` in CI; the log is printed. |
| `get-hatchling.sh` checked only the characters of `--add`, so a wrong one failed after the download. | It checks each provider as the installer does. Tested. |
| The operator help didn't list `--add`, OpenAI or Anthropic. | It does. Tested. |

## The gate

The gate ran on the final tree, `c48b0d1bcb22495c2fb05586f12aec7dd356ab53`: the change on `main` at #1037's merge, `3b6a358a`. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. Only this record, the work order's link to it, and one line of CI's new step changed after the gate: its retry loop's unused counter, which the workflow lint refused, became `_`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,402 passed, 0 failed, 0 skipped |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

`scripts/test_get.py`, which needs systemd and so skips in the gate's jail, ran beside it in the same distro as an unprivileged user: 25 passed, none skipped. `sh -n` passed on both scripts. The frontend is unchanged.

Two earlier runs of the gate went before. The first was green, but mutation then found four checks no test could reach, so the code was changed to take what it had loaded; the second was red on one line rustfmt wanted joined. Both are gone from the tree.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the broker's 2,392 library tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| A server set up as the first or the other is said so | it's set up again | `a_server_set_up_already_changes_nothing` |
| …and one in the directory under another name | it's set up again | `a_server_in_the_directory_under_another_name_changes_nothing` |
| The same server under its own name isn't another's | it's said set up already | `a_server_that_wouldnt_load_is_taken_back_out` |
| The directory holding it is the operator's alone | anyone's | `only_the_operators_directory_is_written_in` |
| The directory loads before anything is written | it isn't loaded | `a_server_in_the_directory_under_another_name_changes_nothing`, `a_server_is_put_back_when_the_settings_cant_be_written`, `a_server_that_wouldnt_load_is_taken_back_out` |
| The directory is readable by all | it need not be | `only_the_operators_directory_is_written_in` |
| Each file there is readable by all | it need not be | the same |
| A link where the file is written first is removed | it stays | the same |
| A file there is put back as it was | it's taken for none | `a_server_is_put_back_when_the_settings_cant_be_written`, `a_server_that_wouldnt_load_is_taken_back_out` |
| A replaced file is put back | it isn't | `a_server_is_put_back_when_the_settings_cant_be_written` |
| A new file is taken out | it isn't | the same, `a_server_that_wouldnt_load_is_taken_back_out` |
| The servers load after the write | they aren't loaded | `a_server_that_wouldnt_load_is_taken_back_out` |
| Settings that can't be written put the file back | they leave it | `a_server_is_put_back_when_the_settings_cant_be_written` |
| A blank directory setting is none | it counts as named | `the_directory_is_the_settings_or_the_default` |
| A relative directory is refused | it's taken | the same |
| A hosted server's key is asked for | it isn't | `a_provider_is_set_up_beside_the_one_in_use`, `no_key_or_no_limit_changes_nothing` |
| A paid server's spend limit is set | it isn't | the same |
| The broker is restarted | it isn't | `a_provider_is_set_up_beside_the_one_in_use` |
| Egress reaches the server | it doesn't | the same |
| A local server has the model | it need not | `a_local_server_without_the_model_changes_nothing` |
| `--name` needs `--add` | it doesn't | `add_names_its_server` |
| A name is a server's | any is taken | the same |
| `--endpoint --add` needs `--name` | it doesn't | the same |
| `--add` sets up beside, through the switch | it switches | `a_server_in_the_directory_under_another_name_changes_nothing` |

In `get-hatchling.sh`, each broken alone and run against `scripts/test_get.py`:

| Guard | Broken to | Caught by |
|---|---|---|
| A provider named twice, or the one used, is refused | it's taken | "what isn't asked for properly is refused" |
| An empty item is refused | it's taken | the same |
| An unknown provider is refused | it's taken | the same |
| `--add` goes to the installer | it doesn't | "more providers go to the installer and aren't offered again" |
| A provider added isn't offered again | it is | the same |
| The local model is offered beside a hosted one | it isn't | three tests of the hosted providers' closing lines |

The installer's own guards are proven in CI's install job, which runs it as root on a real service. Its check that an added provider reads a key only at a terminal isn't broken there: every key in that job is in the vault already, so no read happens either way. It's the one line that chooses the input, `[ -t 0 ]`.

## Mutation

`cargo mutants --in-diff` ran on the change's diff from `3b6a358a`, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`, against the broker's `model_add::`, `model_switch::`, `model_servers::` and `cli::` library tests. It ran on `46d4b5e2`, whose code is the gated tree's but for one line rustfmt joined.

| Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|
| 75 | 72 | 0 | 0 | 3 |

- **Unviable:** each replaces a function's result with a `Default::default()` its type has none of: `set_up_in`'s servers, `write_server`'s `Before`, and `model_switch::target`'s `Target`.
- **The run before** found 4 missed, of 82, each a check that an I/O error was "not found" made to take any error. Three could happen only in a race: the directory and a server's file were looked up again after they'd been loaded, and a stale temporary file's removal was checked though making the new one fails anyway. Those are now taken from what was loaded, or left to the new file. The fourth, the directory's own lookup, gained a test with a name too long to look up.

`outcomes.json` SHA-256: `e163c8ffbe11cb467e6c5d22335beea5bad4e95fe4be677a3a07b9372835c934`. The mutation checkout and its build output were removed after the run.
