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

Not run yet.
