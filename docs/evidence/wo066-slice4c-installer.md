# WO-066, slice 4, third part: OpenAI's and Anthropic's own APIs at install

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). `use-hosted openai` and `use-hosted anthropic` came in [slice 4's second part](wo066-slice4b-presets.md). Until this part, an install could be hosted only on OpenRouter: OpenAI or Anthropic was a `use-hosted` after it.

## What changed

- **`install.sh` and `get-hatchling.sh`** take `--hosted openai` and `--hosted anthropic` beside `--hosted openrouter`, and hand each to `use-hosted`, which asks for the key at its own prompt and sets the spend limit when none is set. Any other name is refused, naming the three.
- **`get-hatchling.sh` ends with the command for every other model**: `use-local` after a hosted install, and each hosted provider but the one installed. "Set one of these up": the broker keeps the model in use and the one before it, so the app switches between two. Any number, at install or after, is slice 5.
- **Windows Setup's model page offers all four**: a model on this PC, OpenRouter, OpenAI's own API and Anthropic's, the paid two saying so and that a $100-a-month spend limit is set. Its subtitle says another can be set up and switched to later. `setup.ps1 -Hosted` takes the provider's name, checked against the three; `common.ps1`'s `Get-HostedModel` gives the name `install.sh` takes, in lower case, and the words Setup says.
- **Docs:** [install.md](../install.md), [hosted-models.md](../hosted-models.md#the-quick-way-on-a-service-install) and [windows.md](../windows.md). The changelog entry is `changelog.d/added-534-install-paid-presets.md`, which says a bare `-Hosted` is now refused.

**Not in this part:** setting up more than one model at install. The work order's installer item asks for it, and its acceptance criterion stays unticked until [slice 5](../workorders/workorder-066-openai-and-anthropic-keys.md) lets the broker keep any number.

## Tests

| What | Where | Result |
|---|---|---|
| Each provider goes to `install.sh` by name; the others are named after; an unknown one, or one in another case, is refused; without Ollama, all three are offered | `scripts/test_get.py`, as CI's `get-hatchling.sh` step runs it, in a distro with systemd | 24 passed |
| `Get-HostedModel`: each name, lower-cased, and its words; an unknown one, an empty one and one with a space refused | `installer/windows/tests/common.tests.ps1`, Windows PowerShell 5.1 | 5 passed |
| The wizard offers four and passes `-Hosted openrouter`, `openai`, `anthropic` in order; `setup.ps1` binds each as the wizard passes it (`-File`), and refuses another and a bare `-Hosted` | `installer/windows/tests/setup.tests.ps1` (new, and a CI step) | 4 passed |
| A real install, as root under systemd, of each paid preset with a stand-in key piped to the prompt: the six model and egress settings, the key in the vault and nowhere else, the spend limit in a usage directory made for it, owned by the broker's user, and doctor finding nothing wrong; then back to OpenRouter | CI's install job, the new step after the OpenRouter install | on the PR |

The Windows wizard's script compiles with Inno Setup's compiler (the review below ran it).

## Found before the push

A fresh-context review read the change and the code it relies on. It found no defect in the scripts, Setup or CI's assertions, and found:

| Finding | Fix |
|---|---|
| The docs and changelog said "the installer" ends by naming each other model, but only `get-hatchling.sh` does. | They say `get-hatchling.sh` does, and Setup's model page says another can be set up. |
| Three commands, then "switch between the two", when the broker keeps two. | "Set one of these up." |
| CI's install wrote the limit into a usage directory the broker had already made, not as a first install does. | The directory is removed before each preset, and checked to be made as the broker's user. |
| The bench's `--hosted` help named only OpenRouter. | It names the three. |

## Hand-breaks

Each break was made alone in the tested tree, the tests run, and the file restored from a copy. **15 of 15 caught.**

| Break | Caught by |
|---|---|
| `get-hatchling.sh` takes only `openrouter` | the providers test, the refusals test |
| every hosted install goes to the installer as `openrouter` | the providers test |
| a hosted install names no local model to switch to | the hosted test, the providers test, the local install test |
| the provider installed is named to switch to | the providers test |
| no other hosted provider is named | the providers test, the local install test |
| only OpenRouter is named | the providers test, the local install test |
| without Ollama, OpenAI and Anthropic aren't offered | the without-Ollama test |
| an unknown provider's refusal doesn't list the three | the refusals test |
| `setup.ps1` takes no `anthropic` | setup: each provider the wizard passes |
| `setup.ps1` takes any provider | setup: another provider refused |
| the wizard passes a bare `-Hosted` for OpenAI | setup: the wizard's four |
| the wizard offers no Anthropic | setup: the wizard's four |
| a provider goes to `install.sh` in the case given | common: each provider by its own name |
| an unknown provider is taken | common: an unknown one refused |
| OpenAI is said as OpenRouter | common: each provider by its own name |

The first run of these caught 14: the name's check compared without case, as PowerShell's `-ne` does. It's compared with `-cne` now.

`install.sh`'s own acceptance of the two names is tested only by CI's install job, which needs root and systemd on a machine of its own.

## The install drill

The work order's gate asks the installer slice for the install drill: Windows Setup's script run in a throwaway WSL distro, from the release this PR builds. It needs the PR's release files and a fresh distro, both downloads, so it waits for the maintainer's yes, and this record says what it found when it's run.
