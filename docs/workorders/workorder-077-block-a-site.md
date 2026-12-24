# WO-077: Block a site for good

**Status:** CLOSED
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

- [x] A blocked site can't be reached by reading a page, opening it in the browser, asking to allow it, or from a page of another site: by redirect, frame, script or request. No card is made for it. Reading a page: `a_blocked_site_is_refused_unasked_until_its_lifted` (`hatchling-broker`, `web_ops.rs`); a redirect there to another site is given back to the agent, not followed, `redirects_on_the_site_are_followed_and_others_returned`. Opening it, and asking to allow it: `a_blocked_site_isnt_opened_or_asked_for` (`browser_ops.rs`). Each of these two looks for a card and finds none. A page's frame, script, request and redirect, in a real browser: `a_blocked_site_comes_in_by_no_redirect_frame_script_or_request` (`tests/browser_cell.rs`).
- [x] A browser that was on the site shows nothing of it after the block: no open page, none from its cache, none from a service worker, however it came there. The browser is closed, whether it's on the site's page, on one a link led to, or has left it: `a_block_closes_a_browser_that_was_ever_allowed_the_site`, `a_block_reaches_a_running_browser`; before the agent's next step is done, whatever it is and also when the block was lifted again, `a_block_closes_a_browser_before_it_does_anything_more`; while the owner drives, `a_block_reaches_a_browser_the_owner_drives`; blocked as its page opens, `a_site_blocked_as_its_page_opens_isnt_shown` and `a_site_blocked_as_its_page_opens_and_lifted_isnt_shown`. A page is judged by its own site, `a_page_of_a_blocked_site_isnt_given_by_its_own_site`. In a real browser (`tests/browser_cell.rs`), a page kept from before is shown without asking the site, and after the block neither that browser nor the next one shows it: `a_browser_shows_nothing_it_kept_of_a_site_once_its_blocked`. A service worker is shown in two steps, as no one test blocks a site while its worker answers: that browser is closed, as above, and a worker ends with its browser, `a_kept_session_is_its_cookies_alone_and_a_service_worker_dies_with_its_browser`.
- [x] A signed-in profile's own site, once blocked, is refused like any other. `a_signed_in_profiles_site_is_blocked_like_any_other`.
- [x] Every name under it, and every port, is covered. `notshop.example` isn't covered by `shop.example`. `a_block_covers_its_host_and_every_name_under_it` (`site_blocks_tests.rs`); on the way to a page, `a_blocked_site_is_refused_unasked_until_its_lifted`.
- [x] A tunnel that's open when the block is made is closed, in every session. `a_blocked_site_loses_its_tunnels_and_opens_none` and `a_site_blocked_as_its_tunnel_opens_isnt_tunnelled` (`browser_proxy.rs`); with three sessions, `a_block_closes_the_tunnels_of_every_session`.
- [x] An ask that waits is decided no on every device and stands in the list of decisions. A yes given just before the block, and not used yet, isn't used, nor is one to browse signed in whose card named the site. Such a card that still waits is withdrawn. The ask, the devices, the list and the yes: `a_block_answers_what_waits_and_takes_back_what_wasnt_used` (`web_ops.rs`), and in the app "a block made on another device decides its card no here, and the list is read again; a yes does not" (`live-blocked-sites.test.mjs`). A yes that lands with the block: `a_yes_that_comes_with_a_block_isnt_used`. Browsing signed in: `an_unused_yes_to_browse_signed_in_goes_with_a_block_of_any_of_its_sites`, `a_waiting_card_that_names_a_blocked_site_is_taken_back`.
- [x] A block and an "always" at the same moment, in either order: blocked, and no permission kept. One after the other, `a_block_wins_over_a_standing_yes_in_either_order`; one begun while the other is under way, `a_block_and_a_yes_at_the_same_moment_take_turns` (`site_blocks_tests.rs`).
- [x] It holds after a restart, after switching profiles, and for subagents, schedules and hooks. `a_block_holds_after_a_restart`; `a_new_profiles_browser_still_refuses_what_is_blocked`; with the settings the broker gives a chat's run, a schedule's, a hook's and a subagent's, `a_blocked_site_is_refused_to_a_run_of_every_kind` (`serve.rs`, through the session itself) and `every_kind_of_runs_browser_refuses_a_blocked_site` (`browser_ops.rs`).
- [x] A stop between writing the block and removing the permissions leaves the site refused, and lifting it afterwards asks again. `a_block_stopped_halfway_holds_and_lifting_it_gives_nothing_back`: once lifted the site is neither blocked nor allowed, and such a site makes a card, `a_blocked_site_is_refused_unasked_until_its_lifted`.
- [x] After lifting, the next visit makes a card. A no given on a card by itself still stands. `a_blocked_site_is_refused_unasked_until_its_lifted`, and in the browser `a_block_reaches_a_running_browser`; `a_no_on_a_card_outlives_a_block`, `lifting_a_block_leaves_a_pause_the_owners_own_no_made` (`approvals.rs`).
- [x] No list blocks nothing. A damaged one refuses every visit, and the owner can find out why. `a_store_that_cant_be_opened_refuses_every_site_only_if_it_keeps_a_list`, `without_a_store_blocking_is_off`; `a_damaged_list_refuses_every_site_until_its_mended`; `a_list_of_blocked_sites_that_cant_be_read_is_said` (`doctor.rs`), and in the app "with none blocked it says how, with an unreadable list that no site opens, and without a list nothing" (`block-site.test.mjs`).
- [x] The 101st block is refused and the first hundred stand. `a_hundred_sites_are_blocked_and_no_more`.
- [x] The kept permissions of an older version are unchanged, byte for byte. `the_grants_an_older_version_wrote_are_read_and_left_as_they_are`, from the words version 0.13 keeps; `a_block_leaves_the_grants_it_doesnt_cover_as_they_were`.
- [x] The agent hears the same words at each way in, with no date, no host list and no way to lift it. A blocked host isn't in the browser's list of sites it may ask for. The same words: `a_blocked_site_is_refused_unasked_until_its_lifted` reading a page, `a_blocked_site_isnt_opened_or_asked_for` opening one and asking to allow it, `a_block_answers_a_signed_in_ask_for_its_site` acting on one, `a_block_as_the_agent_waits_for_a_code_is_what_its_told` waiting for a code. What they say: `the_agents_words_hold_no_way_round`. The browser's list: `a_blocked_site_isnt_opened_or_asked_for`.
- [x] Looking at the list doesn't count as the owner being here. Blocking and lifting do. `blocking_a_site_counts_as_being_there_and_the_list_does_not` (`away/tests.rs`).

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [x] `cd frontend && npm ci && npm run check`.
- [x] The schema and the app's types generated from it are committed.
- [x] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md` (reading the web), `docs/local-api.md`, and `your-security.md`.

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

It landed in [#1450](https://github.com/undergroundrap/hatchling/pull/1450), `2e56dcc06` on main.

- **The full check, on the tree that was merged** (`648f76fc`)**:** 6726 tests on Rust 1.98.1, and the lints on 1.98.1 and 1.85.0.
- **Faults put in by hand:** 108, all caught ([on GitHub's machines](https://github.com/undergroundrap/hatchling/actions/runs/51500563679)), and 36 in the app, all caught.
- **Faults made by the tool:** 309, none missed; 43 of them did not compile ([on GitHub's machines](https://github.com/undergroundrap/hatchling/actions/runs/51500607176)). A first run had found twelve that no test saw, and each has its test now.
- **The app:** `npm run check` passed on that tree, and its browser tests in the pull request's checks.
- **The real browser's tests** (`tests/browser_cell.rs`) need a browser, and run in the pull request's checks with `HATCHLING_REQUIRE_BROWSER=1`, so they can't be skipped there.
- **The schema** is at API version 50, with the app's types made from it.
- **The docs:** `docs/arch/trust-boundary.md`, `docs/local-api.md` and `your-security.md` tell what a block does and what it doesn't.
- **Found while closing:** four parts had no test of their own, and each now has one that fails when the part is taken away: the tunnels of more than one session, a block and a yes begun at the same moment, the runs of a schedule, a hook and a subagent, and the permissions as an older version wrote them. A fault put in by hand had also got past every test: a blocked site's browser still did the agent's next step, and only the answer was held back. The code did it right, and `a_block_closes_a_browser_before_it_does_anything_more` now holds it.

## Notes

- **Why not a field in the kept permissions:** an older broker would write that record again without it, and every block would be lost. An older broker leaves an entry of its own alone. It doesn't hold it either: going back a version lifts the blocks until the newer one runs again, and the changelog says so.
- **One copy in memory for all ways in,** read before the first visit and replaced as each write lands, so they can't disagree, and the proxy needs no key.
- **Subagents, schedules and hooks** have no way in of their own: each runs in the broker's one session loop, where the page reads and the browser look at that same copy.
- **A deleted list is silent.** With no entry `blocked` nothing is blocked, as on a new install, and nothing says that there was one. Deleting it takes the broker's own user, who could also take away anything else it keeps. `reset everything` does it too, and says that it erases everything.
- **The operator's rule comes first, then an address that holds a kept secret, then a block.** An address with a secret in it still ends the run, blocked or not.
- **Two devices:** blocking twice keeps the first date. Lifting one that's gone says so.
- **Take control:** the owner drives the agent's browser through the same proxy, so a blocked site is blocked there too, and the app says it.
- **How it's tested:** each way in with a real proxy and a stand-in site, a block made while each is open or waiting, both orders of a block and a yes, and a stop after each write.
