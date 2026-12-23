# WO-077: Block a site for good

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-core` (three owner's actions and their answers), `crates/hatchling-broker` (the kept list, and a look at it before every way to a site), `frontend/` (the site's card, and the list in Settings)
**Issue:** [#1412](https://github.com/undergroundrap/hatchling/issues/1412), part of [#612](https://github.com/undergroundrap/hatchling/issues/612)
**Trust boundary:** yes <!-- a new kept record decides what the browser's proxy lets through -->

## Problem

The owner can say yes to a site for a day or for always. They can say no only to the one request in front of them. The next run asks again, for that site or for another name of it, and the owner has to say no again. There's no way to say: never.

## Scope

**In scope:**
- **Three actions beside the standing permissions:** block a site, lift a block, list the blocks. They're the owner's alone, in the app's protocol. The session protocol doesn't change.
- **A block covers the host, every name under it, and every port.** A yes is narrow (one origin), and a no has to be wide, or `m.shop.example` is asked for next. It's the rule the operator's own list has already, as one shared function. A leading `www.` is dropped where two labels remain, so the bare name isn't a way round. `mail.shop.example` covers itself and what's under it, and not `shop.example`: the app says exactly what's covered.
- **A list of its own,** sealed, in the store the permissions are in. At most 100. The next one is refused, and none is dropped to make room.
- **The browser's proxy is the lock.** It refuses a blocked host for a page, a redirect, a frame, a script or a page's own request. The looks before a visit or an ask are there so that the agent hears of it early, in the same words.
- **A block takes effect at once.** It's written first. Then the standing permissions for the host and what's under it are removed, tunnels to it are closed in every running session, a signed-in profile's too, a request for a one-time code there is dropped, and each ask that waits for it is decided no, on every device.
- **What a browser kept of it goes too.** An open page, a cached one and a site's service worker need no proxy to answer. A browser that was ever allowed the site is closed, and what it kept is deleted with it. A page is looked at by its own site before the agent gets it. While the owner drives, the browser is closed at their next input.
- **Lifting gives nothing back:** the next visit asks. For that, the no's that the block itself recorded are forgotten. A no the owner gave on a card stays as it does today.
- **The app:** "Block for good" on a site's card, under its scope, and on the rows of the sites the owner allowed or signed in to. A dialog says what it covers, and that the `www.` is left off when it is. A list with "Unblock" is where the permissions are.
- **A damaged list** refuses every visit, and says so in the log, in the app's list and in `hatchling-broker doctor`. A store that can't be opened and keeps no list refuses nothing: the list is empty, and a block and doctor say that nothing can be blocked until it opens.

**Not in scope:**
- **Destinations the operator allows for egress** (`HATCHLING_EGRESS_*`: the model, a harness's vendor, research sources). They're the operator's list, which the owner's app doesn't rule. The app says that a block holds for web pages and the browser.
- **Search results.** The question goes to the search provider, never to the site, and a result may still quote it.
- **The same words on another site:** a cache, an archive, a translation. That's another site, and it asks.
- **Any way for the agent to block, lift or list.**
- **A kept sign-in.** It stays, and doesn't open the site while it's blocked. The owner deletes it by itself, under Signed-in sites.

## Acceptance criteria

- [ ] A blocked site can't be reached by reading a page, opening it in the browser, asking to allow it, or from a page of another site: by redirect, frame, script or request. No card is made for it.
- [ ] A browser that was on the site shows nothing of it after the block: no open page, none from its cache, none from a service worker, however it came there.
- [ ] A signed-in profile's own site, once blocked, is refused like any other.
- [ ] Every name under it, and every port, is covered. `notshop.example` isn't covered by `shop.example`.
- [ ] A tunnel that's open when the block is made is closed, in every session.
- [ ] An ask that waits is decided no on every device and stands in the list of decisions. A yes given just before the block, and not used yet, isn't used, nor is one to browse signed in whose card named the site. Such a card that still waits is withdrawn.
- [ ] A block and an "always" at the same moment, in either order: blocked, and no permission kept.
- [ ] It holds after a restart, after switching profiles, and for subagents, schedules and hooks.
- [ ] A stop between writing the block and removing the permissions leaves the site refused, and lifting it afterwards asks again.
- [ ] After lifting, the next visit makes a card. A no given on a card by itself still stands.
- [ ] No list blocks nothing. A damaged one refuses every visit, and the owner can find out why.
- [ ] The 101st block is refused and the first hundred stand.
- [ ] The kept permissions of an older version are unchanged, byte for byte.
- [ ] The agent hears the same words at each way in, with no date, no host list and no way to lift it. A blocked host isn't in the browser's list of sites it may ask for.
- [ ] Looking at the list doesn't count as the owner being here. Blocking and lifting do.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] The schema and the app's types generated from it are committed.
- [ ] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md` (reading the web), `docs/local-api.md`, and `your-security.md`.

## Threat model

| Attack | What stops it |
|---|---|
| A page steers a run to ask for a refused site again and again, until the owner gives in | A blocked site makes no card: it's looked at before every ask |
| The run goes round the no by another name, port or spelling | The block covers every name under the host and every port. A trailing dot, an address in numbers and letters outside ASCII are refused at the block and at every visit |
| Another page brings the site in: a redirect, a frame, a script | The browser's proxy refuses the host itself, whatever led to it |
| Work already under way goes on | Open tunnels are closed, waiting asks are decided no, a yes not yet used is withdrawn, a code's request is dropped |
| The browser shows the site from what it kept, without the proxy | A browser that was ever allowed the site is closed, its cache and workers with it, and a page is looked at by the site the browser keeps for it, not its address |
| A new session or profile starts with an empty list | The set of sites can't be made without the blocks: its constructor takes them |
| The kept list is damaged, and a no turns into a question without a word | Every visit is refused until it's mended, and `doctor` says so |
| Something blocks sites to break the agent's work | Only the owner can. Each block is listed with its date, and a block only takes and never gives |
| A caller that holds less than the owner blocks or lifts | Refused, as for the standing permissions |

## Evidence

Filled in at close.

## Notes

- **Why not a field in the kept permissions:** an older broker would write that record again without it, and every block would be lost. An older broker leaves an entry of its own alone. It doesn't hold it either: going back a version lifts the blocks until the newer one runs again, and the changelog says so.
- **One copy in memory for all ways in,** read before the first visit and replaced as each write lands, so they can't disagree, and the proxy needs no key.
- **Subagents, schedules and hooks** have no way in of their own: each runs in the broker's one session loop, where the page reads and the browser look at that same copy.
- **A deleted list is silent.** With no entry `blocked` nothing is blocked, as on a new install, and nothing says that there was one. Deleting it takes the broker's own user, who could also take away anything else it keeps. `reset everything` does it too, and says that it erases everything.
- **The operator's rule comes first, then an address that holds a kept secret, then a block.** An address with a secret in it still ends the run, blocked or not.
- **Two devices:** blocking twice keeps the first date. Lifting one that's gone says so.
- **Take control:** the owner drives the agent's browser through the same proxy, so a blocked site is blocked there too, and the app says it.
- **How it's tested:** each way in with a real proxy and a stand-in site, a block made while each is open or waiting, both orders of a block and a yes, and a stop after each write.
