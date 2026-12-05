# WO-066, slice 4, fourth part B: a harness run's paid calls held to the standard tier

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Since slice 4a-3 ([wo066-slice4a3-metered-requests.md](wo066-slice4a3-metered-requests.md)), the egress refuses a paid model call the agent writes when it asks for more than its count would see. A Claude Code or Codex CLI run's calls go through the harness relay instead ([wo066-slice4a4-relay-counted.md](wo066-slice4a4-relay-counted.md)), which didn't apply that check. So a CLI could ask for fast mode, a region or a priority tier and be counted at the standard price. The relay reads no `speed` or `inference_geo` from a reply, so even a whole answer counted at standard. A priority tier counted at standard when it was cut short, or too large to read.

## What changed

- **`usage::Sent::asks_more(body)`** gives the [`metered::check`](../../crates/hatchling-broker/src/metered.rs) refusal for a counted call to a provider that charges (`prices::provider_of`), and none for any other. That matches the egress's `paid && counted`.
- **The relay's `admitted`** refuses such a call with a 400 saying why, after its `uncountable` check and before the owner's meter is asked, so nothing is reserved or counted for it. A warning goes to the broker's log.
- **The check sees the bytes that go:** `Sent` is built from the same body the relay writes upstream, after a chunked body is decoded. A body that doesn't parse as strict JSON (a repeated key, a compressed body) is refused earlier, by `policy::check_body`.
- **Docs:** [hosted-models.md](../hosted-models.md#what-a-paid-call-may-ask-for) says the relay holds a CLI's calls to it, and lists `auto` among the tiers allowed, as the code does. The relay paragraph under "A spend limit" names the refusal. The changelog entry is `changelog.d/fixed-534-relay-tier.md`.

## Found before the gate

A fresh-context review read the change before the gate. It found nothing wrong with the code: the check sees the forwarded bytes, paths are handled the same as in the egress, and it runs before the meter. The relay serves only `/v1/messages` and `/v1/responses`, so a path that would dodge the check is answered with a 404 first. Its findings, all fixed:

| Finding | Fix |
|---|---|
| The changelog file had no number, which `scripts/changelog-gather.py` refuses. | Renamed `fixed-534-relay-tier.md`, with the issue link. |
| The changelog named a chat-completions refusal the relay can never make: it serves no chat-completions path. | Dropped. |
| The changelog understated what went uncounted before: only a call cut short, when a whole fast-mode or regional reply was counted at standard too. | Said as it was. |
| The relay paragraph in hosted-models.md listed its 400 refusals without the new one. | Added, with a link. |
| A sentence read as though the agent's own refused calls get a 400; only the relay answers one. Older: the `service_tier` list left out `auto`. | Split, and `auto` listed. |
| The test checked that nothing was asked of the meter, but not that nothing was counted. | It checks both. |

## The gate

The gate ran on tree `08feeb4c`, commit `9cbe294d`, on top of main at `76b0008f` ([#1024](https://github.com/undergroundrap/hatchling/pull/1024)). It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,635 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed `a_paid_call_asking_for_a_dearer_tier_is_refused_before_it_goes`. The tree was then restored. Unbroken, the 111 `harness_relay::`, `usage::` and `metered::` tests passed.

| Guard | Broken to | Failed at |
|---|---|---|
| `asks_more`: only a paid destination | every destination | the free vendor isn't forwarded |
| `asks_more`: `metered::check`'s refusal | none | a dearer tier is let through (502, not 400) |
| `admitted`: the refusal is acted on | ignored | the same |
| `admitted`: the refusal is answered | no answer | no 400 |
| `admitted`: the refused call stops | goes on to the meter | the meter was asked |

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate. It ran against the `harness_relay::`, `usage::` and `metered::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `08feeb4c` (gated) | 7 | 7 | 0 | 0 | 0 |

`outcomes.json` SHA-256: `7aee4860725cb84a6ffd7deb45650142145a5181b2faa6c30d2413e7c9810da2`. The mutation checkout and its build output were removed after the run.
