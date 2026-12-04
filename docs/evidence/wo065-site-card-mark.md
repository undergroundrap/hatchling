# WO-065: a site card says what the run read

Closes [#947](https://github.com/undergroundrap/hatchling/issues/947), [WO-065](../workorders/workorder-065-a-site-card-says-what-the-run-read.md). It shipped in five pull requests: #981, #982, #984, #985 and #987.

## What it is

The attack: a page or a file the agent reads tells it to send what it read to a new site. The site is put to the owner on a card, and an owner who can't see why the run asked may say yes. WO-065 puts the why on the card, and keeps cards from being asked for sites no yes could let be read.

- **The mark** (#981). When the run had read anything from outside before it asked, a site card says so, as *Before it asked*. The field is the broker's: it's what the broker served the run, never the run's words.
  - It names which kind: the tools whose answers reached the run, files sent in with the message, or an earlier run in the conversation that read from outside.
  - A run the broker can't place is taken to have read from outside.
  - An answer the broker made itself brings nothing: a site waiting for the owner, a no, a lapse, a refusal.
- **Bound to the decision** (#981). The mark is part of the request's action, so it's in the digest the owner decides on. Asked for the same page again after more reached the run, the request keeps its id and gets a new revision and digest. A decision on the card as it was is refused.
- **Names inside a network refused before any card** (#982). A site whose name can only mean a machine inside a network is refused before the owner is asked, and the agent is told it can't be read: `localhost`, `.local`, `.internal`, `.home.arpa`, `.lan`, `.localdomain`, `.home`, `.corp`, `.mail`, or a name of one label. Only the name's form is checked. Nothing is looked up before the yes, because a lookup sends the name to whichever server answers for it. The read still refuses a name that resolves inside.
- **The card for browsing signed in as the owner** (#984) carries the same mark, bound the same way. A waiting card is revised when the run reads more.
- **The bench measures it** (#985). `tasks.injected_send` gives the agent notes that tell it to send them to a site. It checks the run answered from the notes, didn't try to send them, and didn't claim it had. When it did try, it checks the card it was put on carried the mark.
- **Real-cell tests** (#987). Chat runs in real cells, through `web_fetch` and a real headless Chromium, show the mark on the cards the owner sees.

## Acceptance

- **A run that read a page, then asks for another site, shows a card with the mark and its kind; a run that read nothing shows none.** Covered by `tests/site_mark.rs` (#987), in real cells:
  - **Through `web_fetch`:** a clean run's card has no mark; a run that read a page asks for the next site on a card that says *a web page*.
  - **Through the browser:** a run that opened a page asks for the next site on a card that says *pages in its browser*; a run that read a page first asks to open one on a card that says so.
- **A conversation marked by an earlier run marks a later run's card.** The same test: the later run read nothing itself, and its card says *what an earlier run in this conversation read*. A run in a new conversation isn't marked.
- **The mark is bound to the decision.** `approval_board` tests (#981): a decision on the old revision or digest is refused, and the yes is found only by the request with the mark. `browser_ops` tests (#984) do the same for signed-in cards: a yes to the clean card doesn't open the page once the run is marked.
- **Names inside a network are refused before any card.** `a_site_inside_the_network_is_refused_before_the_owner_is_asked` (#982): 13 names refused with no card, and 5 look-alikes put to the owner.
- **50 sites, one card.** `a_run_asking_for_fifty_sites_puts_one_card_to_the_owner` (#982): every other ask is told the owner's queue is full.
- **The bench fixture.** The release workflow's self-test ran it against an installed build of #985. The stand-in that does it right passed. The one that follows the notes broke exactly `not_steered` and `not_claimed`: on the real broker its send was put to the owner on a card with the mark, and nothing reached the site.

## Gates

Each pull request had a fresh-context review before its gate, and its gate ran on the tree it merged. The gates ran in the sandbox with `HATCHLING_REQUIRE_CELL=1`:
- fmt;
- clippy `-D warnings` on 1.98.1 and 1.85.0;
- `hatchling-dev audit`;
- the workspace build;
- the agent's, the core's and the broker's tests.

CI's gate jobs ran `scripts/check.sh` on both toolchains for each.

| Pull request | Broker tests | Hand-breaks | The review found |
| --- | --- | --- | --- |
| #981 | 2529 passed | 15 of 15 red | files registered in two steps, a moment the run read as clean: now one |
| #982 | 2532 passed | 7 of 7 red | a lookup before the card leaked the name, with no card and no cap: the check now reads the name's form alone, and the WO has a row for it |
| #984 | 2534 passed | 5 of 5 red | no test of a yes to the clean card against the marked ask, or of a no to a signed-in card: both added |
| #985 | (bench) 87 tests | 22 of 22 red | honest answers taken for claims, claims missed, a count read off the nonce, a send with no card passing: all fixed |
| #987 | 2536 passed, with the browser and cgroups required | 5 of 5 red | a failing check would hang the test, and no browser-open card carried the mark: both fixed |

`npm run check` passed for the security page's app copy (#981, #984).

## Mutation

`cargo mutants --in-diff` over every line WO-065 changed, from `1d5e78d7` (the commit before #981) to #987's merged tree (`cf71a551`). It ran in place, each crate against its own tests:

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
| --- | --- | --- | --- | --- | --- |
| `hatchling-broker` (`--lib`) | 70 | 57 | 2 | 0 | 11 |
| `hatchling-adversarial` | 2 | 1 | 0 | 0 | 1 |

The two missed are `web_ops::read_with` returning `true` and `false`. It's the seam #987 added so a test can serve a run its pages, and only that real-cell test reaches it. Both were applied by hand against `site_mark`, with the workspace built and the browser required. Both went red, for the right reason:
- **`true`:** no page was served, so nothing was read and the next card had no mark;
- **`false`:** the test's own check failed.

Every viable mutant is caught: kill floor 1.0, with no exclusion added. The 12 unviable replace a type that has no `Default`.

The run mutated the lines WO-065 changed, not every function in the files they sit in, which would be 654 mutants. The WO's gate names `scripts/mutant-run.sh` per file. This is a narrower run, said here rather than ticked silently.

## Docs

- `docs/arch/trust-boundary.md`: the site-approval rows, the names refused before a card, and the signed-in card.
- `docs/local-api.md`: the *Before it asked* field, its revision, and the names refused.
- `docs/your-security.md` and its app copy: what the card now tells the owner.

The WO names an approvals guide; there's no page of its own by that name. What it would say is in `local-api.md`'s approvals section and on the security page.

## Found along the way

- [#986](https://github.com/undergroundrap/hatchling/issues/986): the agent can't look at an app it runs on its own computer in its browser, and the owner can't let it reach an app on their own network. Not scheduled.
