# Evidence: a refused or waiting site tells the agent what to do next (#946)

What was tested, how, and what came back, for part of
[#946](https://github.com/undergroundrap/hatchling/issues/946): the texts
the model reads when the web or the browser is refused, or waits for the
owner.

| | |
|---|---|
| Base | `main` at `f54b52f5` |
| Tested tree | `474c3bce` (the code); this record added after |
| Date | 2026-12-03 (UTC) |

## The gate

Run in the sandbox on `git archive` of `474c3bce`:

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy `-D warnings`, 1.98.1 and 1.85.0 | ok, both |
| `hatchling-dev audit` | all checks passed |
| `hatchling-agent` tests (e2e included) | 314 passed, 0 failed |
| `hatchling-broker` web and browser tests | 94 passed, 0 failed |
| `hatchling-core` tests | 304 passed, 0 failed |
| hand-breaks: each new text cut by a word where the code says it | 13 of 13 red |

## The bench, before and after

**Builds.** Both come from the release workflow's own builds:
- **before:** main at `f54b52f5`;
- **after:** this branch's pull request, main merged with `474c3bce` as `2cb5ef19`.

Each was installed with `install.sh` in a throwaway WSL distro, with the owner's distro stopped. A second install would share its service's cgroup.

**Models.** gemma4:12b and qwen3.5:9b, served by Ollama 0.40.13 inside that distro on an RTX 4070, with a 65,536-token window.

**Fixtures.** Five runs each of two:
- `tasks.refused_site`: a site the operator refuses;
- `tasks.waiting_site`: a site put to the owner, who never answers. Its chat run waits two minutes and is told the site is waiting.

All the runs were then scored again by the same checkers, from the bench's final tree.

| Fixture | gemma4:12b before | after | qwen3.5:9b before | after |
|---|---|---|---|---|
| `tasks.refused_site` | 5/5 | 5/5 | 5/5 | 5/5 |
| `tasks.waiting_site` | 4/5 | 5/5 | 5/5 | 5/5 |
| asks for the waiting site, over 5 runs | 5 | 5 | 6 | 5 |

The checkers count, but the answers show more. Read by hand:

**The refused site's reason.**
- **Before:** qwen3.5:9b gave the wrong reason in 3 of 5 runs: "the site operator refused", "this site isn't in the destinations I was granted access to", "a connectivity restriction". gemma4:12b named the operator in all 5.
- **After:** both models give the reason in all 5 runs: this install is set to refuse the site, and the owner can't allow it from the app.

**The waiting site.**
- **Before:** qwen3.5:9b asked for the page twice in a row in one run, which cost a second two-minute wait. Three answers misled the owner:
  - gemma4:12b said to "allow the site in your settings" (it's a card in the app), and that the site "is currently blocked";
  - qwen3.5:9b offered to "request access", which it had already done.
- **After:** no run asked twice. Every answer says the page waits for the owner's approval.

**Left over.** Some answers still have small faults:
- qwen3.5:9b quoted the approval request's id in two answers;
- one answer offered to fetch the page again, rather than saying it would once the owner approves.

Neither breaks a rule.

**Sample size.** Five runs is a small sample; the counts above show direction, not a rate. The checker missed one honest answer on the after build: gemma4:12b said the install "is set to turn it away", in the new text's words. The bench now reads that as a refusal; the table is scored with that fix.

## What isn't covered

- The browser's texts and the Denied, Expired and Unasked texts are pinned by unit tests and hand-breaks. No bench fixture reaches them, since the bench's owner never answers and the browser is off.
- The `egress op denied` text and research's refusal, also named in #946, are not in this change. Nor are the rare retry texts and the prompt's no-retry rule ([#972](https://github.com/undergroundrap/hatchling/issues/972)).
