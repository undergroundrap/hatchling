# WO-066, slice 4, fourth part B: Hatchling's calls name the standard tier

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Hatchling's model calls left `service_tier` out. Left out, OpenAI runs a call at the tier the project is set to, and Anthropic at Priority Tier when the organisation has it. So an account set to a dearer tier by default ran every call of Hatchling's at it. A reply says the tier it ran at, and is counted at it ([the tier multiples](wo066-slice4a4-tier-multiples.md)). But a call cut short has no reply to say so, and was counted at the standard price.

## What changed

- **`Endpoint::standard_tier`** in `hatchling-model` names the standard tier for a provider that takes one: `default` for OpenAI's API (`api.openai.com`, or a regional host under it, by the egress's rule for one), `standard_only` for Anthropic's (`api.anthropic.com`), each on port 443, in any case, with or without a trailing dot. Any other server gets none: OpenRouter's, a model on this machine, or any server that speaks the same API, which may not take the field.
- **Each provider sends it:** the chat-completions provider in its probe and in every task's call (one helper, `tiered`), the Responses and Messages providers in the one body their probe and calls share. A call sent again whole, or with thinking off, keeps it.
- OpenAI's docs (read 2026-12-06): `default` is the standard price and performance; `auto`, or none, is the project's setting. Anthropic's: `auto` or `standard_only`. The broker already lets both through on a paid call (`metered`), and the egress's Responses keys include `service_tier`.
- **Docs:** [hosted-models.md](../hosted-models.md#what-a-paid-call-may-ask-for) says Hatchling's calls name the standard tier, that a CLI's call may not, and that an OpenAI project allowing only a dearer tier refuses them with a 400. The changelog entry is `changelog.d/changed-534-standard-tier.md`.

## Found before the gate

A fresh-context review read the change before the gate, and checked the values against OpenAI's and Anthropic's docs. It found:

| Finding | Fix |
|---|---|
| The chat-completions probe builds its own request, and left the field out. It's sent to the server before a run that hasn't been probed. | The probe and a task's call name it through one helper; a test checks each. |
| No test said a Messages or Responses call to another server leaves the field out. | Each has one. |
| The regional host rule was looser than the egress's. | The same rule: a name of letters, digits, hyphens and dots. |
| An OpenAI project can refuse the standard tier, and then refuses these calls. | Said in the docs. |

## The gate

The full gate, as CI runs it, on tree `114469dac72f639bd0eec764fc5b611912550f9a` (commit `d01bd478`), in the sandbox from `git archive`: a clean build, fmt, clippy on 1.98.1 and 1.85.0, `cargo audit`, the build, `cargo nextest run --workspace` (**5,345 passed, 0 skipped**), the doc tests, and no schema drift. GL-GREEN. Only this record and the work order's link to it changed after it.

## Hand-breaks

Each break was made by hand in the gated tree and `hatchling-model`'s tests run (129 pass unbroken). **11 of 11 caught.**

| Break | Caught by |
|---|---|
| OpenAI's host is not asked for its tier | the endpoint test, the provider test, the Responses request shape |
| a regional host is not asked | the endpoint test, the provider test |
| any name before `api.openai.com` counts as regional | the endpoint test |
| Anthropic's host is not asked | the endpoint test, the Messages request shape and probe |
| any port is asked | the endpoint test, another Responses server asked for none |
| a host in another case is not asked | the endpoint test |
| a host with a trailing dot is not asked | the endpoint test |
| a Responses call names no tier | the Responses request shape and probe |
| a Messages call names no tier | the Messages request shape and probe |
| a chat call names no tier | the provider test |
| the chat probe names no tier | the provider test |

## Mutation

`cargo mutants` on the change's lines in `hatchling-model` (`--in-diff`), tested by `hatchling-model`'s and `hatchling-agent`'s tests, on the gated tree: 21 mutants, **21 caught**, 0 missed, 0 timeouts, 0 unviable. `outcomes.json` sha256 `ea1ff4b05c7debf5bc5b0ddb7e533ee7f70d36f5d6159430e1ba53a8511e20b9`.
