# WO-066, slice 5, fifth part: more providers in Windows Setup

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). The [fourth part](wo066-slice5d-several-at-install.md) let `install.sh` and `get-hatchling.sh` set up several providers at once. This part does the same in Windows Setup, and gives the app the commands that add one later.

## What changed

- **Windows Setup has a page of more models**, after the model it uses: OpenRouter, OpenAI and Anthropic, any number ticked. The one chosen on the page before can't be ticked. An update skips both pages.
- **`setup.ps1 -Add openai,anthropic`** is what the page passes. A provider Hatchling doesn't know, one named twice, or the one used stops Setup before it touches WSL. Every parameter is taken by its name alone.
- **They're set up after the install**, by `use-hosted <provider> --add`, which asks for each key at its own prompt. One with no key is skipped: Hatchling is installed and running either way, and Setup ends with the command that sets it up later. A key is read only as it's typed, as in `install.sh`: piped input could be another provider's.
- **One restart, then a check.** The broker restarts once for all of them, and Setup watches it past systemd's own restart time. If it doesn't stay up, Setup fails and says so.
- **Settings** lists the commands that set up another model beside the one in use. With no model set up, it lists the ones that set up the first, as before.
- **Docs:** [windows.md](../windows.md) and [hosted-models.md](../hosted-models.md). The changelog entry is `changelog.d/added-534-windows-several.md`. No Rust changed, nor `install.sh` or `get-hatchling.sh`.

## Found before the push

A fresh-context review read the change. It found no way for a key to reach a script or another provider's host at a console, and no way to inject an argument. It found:

| Finding | Fix |
|---|---|
| Each add restarted the broker, so a restart that failed was said as "wasn't set up", and nothing checked the broker after. | The adds don't restart it; one restart follows, and Setup checks it stays up. Tested. |
| An install that failed partway lost the providers ticked: run again, it updates and skips the pages. | Setup says which weren't set up, and the command for each. Tested. |
| `-Add openai anthropic`, with a space, took `anthropic` for the distro's name. | Parameters are named only. Tested. |
| Piped input had no guard, as `install.sh` has. | It's never read for a provider added. Tested. |
| Settings listed commands that switch beside ones that add: using both could list a server twice. | It lists one or the other. Tested. |
| `setup.ps1`'s own steps weren't tested. | A test runs the whole script with a stand-in for WSL. |

That last test caught the third fix breaking Setup outright: in Windows PowerShell, a script with `CmdletBinding` doesn't know `$PSScriptRoot` in its parameters' defaults, so it couldn't find its release files. The default is set in the body now, and tested.

**Left as it was:** a plain `use-hosted <provider>`, typed for a provider already added, still leaves both listed.

## Tests

| What | Where | Result |
|---|---|---|
| The providers parsed and refused, each added in turn, piped input, the restart, what's said | `installer/windows/tests/common.tests.ps1`, Windows PowerShell 5.1 | 12 passed |
| The wizard's choices; the parameters as it passes them; `setup.ps1` run whole: fresh, with a key missing, updating, the install failing, the broker not starting, bad providers | `installer/windows/tests/setup.tests.ps1`, the same | 15 passed |
| The app's commands, and which Settings lists | the frontend's unit tests, with its type, lint, format, design and protocol checks | 730 passed |

**The wizard itself** was compiled with Inno Setup 6.7.1, and a copy of it that stops before installing anything tried all 32 combinations of the two pages. Each gave the arguments it should, with the chosen provider unticked and disabled. With Hatchling found installed, both pages were skipped and nothing was passed.

## Hand-breaks

Each guard was broken alone in a copy of `installer/windows`, and both test files run: **31 of 31 caught**, unbroken green. The first run caught 29. The two missed, a restart not waited for and the release folder's default, were tests too weak to tell; both were tightened.

| Where | Broken |
|---|---|
| The providers | the model used is added again; one named twice is taken; commas aren't split; a refusal names the wrong option |
| Adding them | a piped key is read; the console never is; each add restarts; it switches instead; one with no key counts as set up |
| What's said | one not set up is said set up; one not set up isn't said |
| The restart | not waited for; a broker that keeps stopping, or has stopped, counts as up |
| `setup.ps1` | none are added; an update adds them; no restart; always one; a broker that doesn't start passes; done is said when it isn't; a failed install doesn't say; providers aren't checked; a stray word is a distro; no default release folder |
| The wizard | the page isn't skipped on an update; the chosen model stays ticked, can be ticked, or is passed; a model on this PC takes none; a provider is passed as another; one isn't offered |

## The install drill

On 2026-12-06, with the maintainer's yes for the downloads, `setup.ps1` as it is on this branch ran in a throwaway WSL distro, `hatchling-drill`, which it made from Ubuntu 26.04.1. Its release folder held the programs and app from this PR's release run (`47672311309`, whose tree is `cb8b699f`'s), and `hatchling-installer.tar.gz` and `SHA256SUMS` made from that commit, without the Room image. The keys were stand-ins, so no call was paid for. The distro was unregistered after, and its keep-running process stopped.

| Step | What happened |
|---|---|
| `-Hosted openai -Add anthropic,openrouter`, with no input to read | It made the distro, sealed it from Windows and installed, and stopped where OpenAI's key was missing: exit 1. It said Anthropic's and OpenRouter's weren't set up, with the command for each. The model and egress settings stayed empty, and the broker wasn't started. |
| The same again, in a console of its own, each key typed at its prompt: OpenAI's, Anthropic's, and Enter alone for OpenRouter's | It carried on. Hatchling was installed and running on OpenAI before Anthropic's key was asked for. Each key showed as stars. OpenRouter was skipped, the broker restarted once, and it ended: "Done", "Set up to switch to: Anthropic's own API", and the command for OpenRouter. |
| What it left | `gpt-6.2-astra` at `https://api.openai.com/v1` in use; `/etc/hatchling/models/anthropic.json`, root's, with `claude-opus-5-5`, `messages` and a window of 1,000,000; egress for those two hosts alone, in the allowlist, the grants and the app's grants; one spend limit of $100 a month, mode 600; no key in a file outside the vault, nor in the journal. The broker was up, with no restart of systemd's own. |
| The command it gave for OpenRouter, run in PowerShell, with the key typed | Set up beside the others, its host added to egress, and the broker restarted: exit 0. |
| `hatchling-broker models use anthropic`, then `openrouter`, as the owner | Each switched, at a yes. Without one, nothing changed. |
| `-Add openai` on the distro that now had Hatchling | It updated: exit 0. The three providers, and OpenRouter in use, stayed as they were. It added nothing, and gave the command for OpenAI. |
| That command, for the provider already set up first | "is set up already, as the first server: nothing was changed". |

**What it doesn't cover:** the wizard passes `-BundledRoom` too, which needs the Room image and a distro prepared for it. The providers' steps are the same with it.

Seen on the way, as it was before this change: adding a second paid provider in the same install says "Your spend limit stays as you set it", when it's the one the install set.
