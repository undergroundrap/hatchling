// The owner's standing grants (WO-036), as the broker keeps them: each a
// key, a scope (24 hours or always), when it was made and when it ends.
// Loaded when the connection opens and after the owner gives a standing yes;
// revoked only by the owner, here, by key. The list is the broker's, never
// this app's guess: until the broker answers it is empty.
//
// And the sites the owner blocked for good (WO-077), the same way: blocked
// from a card, lifted from the list, both the broker's to do.
import type { CommandResult } from '../../protocol/models.js';
import type { BlockedSites } from '../../session/blocked-sites.js';
import type { ListView } from '../../session/kept-lists.js';
import type { LiveClient, Reply } from './client.js';
import type { GrantOp, GrantResult, StandingGrant, UiEvent } from './protocol/generated.js';
const REVOKED = 'Revoked. The agent asks again the next time it wants a page on this site, in every task, running ones included.';
const GONE = 'This site was no longer allowed.';
const OFF = 'Hatchling keeps no standing grants: the operator has not given it a place to.';
const FAILED = "Hatchling couldn't change its standing grants, so nothing was revoked. Its log says why.";
const STORE_SHUT = "Hatchling couldn't block this site: it can't open the store it keeps blocked sites in. Run hatchling-broker doctor in your own terminal: it says how to mend it.";
const BLOCK_FAILED = "Hatchling couldn't block this site, or couldn't be sure of it. Check the list in Permissions, under Websites. Its log says why.";
const LIFT_FAILED = "Hatchling couldn't unblock this site, or couldn't be sure of it. Check the list in Permissions, under Websites. Its log says why.";
const BLOCKS_FULL = 'Hatchling keeps 100 blocked sites, and all are in use, so this one was not blocked. Unblock one first, in Permissions, under Websites.';
const NOT_A_SITE = "That isn't a website's address, so nothing was blocked.";
const LIFTED = 'Unblocked. The agent can ask you for it again.';
const NOT_BLOCKED = 'This site was no longer blocked.';
const NOT_ALLOWED = 'This connection may not block or unblock sites, so nothing was changed.';
const UNCONFIRMED_BLOCK = "Hatchling answered with something else, so it's not known whether this was done. Check the list in Permissions, under Websites.";
const UNCONFIRMED = 'Hatchling answered with something else, so the revoke is not confirmed. Check the list again.';
export class LiveSites {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #grants: readonly StandingGrant[] = [];
    #blocked: BlockedSites = { kind: 'loading' };
    #listed: ListView = 'unread';
    #ready = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        client.subscribe(() => this.#watch());
    }
    /** The standing grants, in the order the owner made them. */
    grants(): readonly StandingGrant[] {
        return this.#grants;
    }
    /** The sites blocked for good, by host. */
    blocked(): BlockedSites {
        return this.#blocked;
    }
    listed(): ListView {
        return this.#listed;
    }
    /** A standing yes changes the list, and a block on another device decides its card no: ask again. */
    observe(event: UiEvent): void {
        if (event.body.kind === 'confirmation_decided' && event.body.decision === 'deny')
            void this.refreshBlocked();
        if (event.body.kind === 'confirmation_decided' && (event.body.decision === 'approve_always' || event.body.decision === 'approve_day'))
            void this.refresh();
    }
    /** Ask the broker for the list. */
    async refresh(): Promise<void> {
        const outcome = await this.#ask({ op: 'list' });
        if (outcome?.result !== 'listed' && outcome?.result !== 'off') {
            this.#listed = 'failed';
            this.#changed();
            return;
        }
        this.#listed = 'read';
        this.#grants = outcome.result === 'off' ? [] : outcome.grants;
        this.#changed();
    }
    /** Ask the broker what is blocked: with no answer, what's known stays. */
    async refreshBlocked(): Promise<void> {
        const outcome = await this.#ask({ op: 'list_blocked' });
        if (outcome?.result === 'blocked_sites')
            this.#blocked = { kind: 'read', sites: outcome.sites.map(site => ({ host: site.host, blockedAt: site.blocked_at })) };
        else if (outcome?.result === 'off')
            this.#blocked = { kind: 'off' };
        else if (outcome?.result === 'failed')
            this.#blocked = { kind: 'unreadable' };
        else
            return;
        this.#changed();
    }
    /** Block `site` for good, as its card shows it. What was allowed there is gone with it. */
    async block(site: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'block', site });
        if ('ok' in outcome)
            return outcome;
        await Promise.all([this.refreshBlocked(), this.refresh()]);
        switch (outcome.result) {
            case 'blocked':
                return { ok: true, message: `Blocked for good: ${outcome.host} and every name under it.` };
            case 'blocks_full':
                return { ok: false, message: BLOCKS_FULL };
            case 'not_a_site':
                return { ok: false, message: NOT_A_SITE };
            case 'store_shut':
                return { ok: false, message: STORE_SHUT };
            case 'off':
                return { ok: false, message: OFF };
            case 'failed':
                return { ok: false, message: BLOCK_FAILED };
            case 'listed':
            case 'revoked':
            case 'not_found':
            case 'unblocked':
            case 'blocked_sites':
                return { ok: false, message: UNCONFIRMED_BLOCK };
        }
    }
    /** Lift the block of `host`, as listed. */
    async unblock(host: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'unblock', host });
        if ('ok' in outcome)
            return outcome;
        await this.refreshBlocked();
        switch (outcome.result) {
            case 'unblocked':
                return { ok: true, message: LIFTED };
            case 'not_found':
                return { ok: false, message: NOT_BLOCKED };
            case 'off':
                return { ok: false, message: OFF };
            case 'failed':
                return { ok: false, message: LIFT_FAILED };
            case 'listed':
            case 'revoked':
            case 'blocked':
            case 'blocked_sites':
            case 'blocks_full':
            case 'not_a_site':
            case 'store_shut':
                return { ok: false, message: UNCONFIRMED_BLOCK };
        }
    }
    /** The broker's answer to a block or a lift, or why there's none. */
    async #change(op: GrantOp): Promise<GrantResult | CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_grants', op });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_ALLOWED };
        return reply.result.result === 'grants' ? reply.result.outcome : { ok: false, message: UNCONFIRMED_BLOCK };
    }
    /** Revoke the grant for `site`, by its key, as listed: it covers nothing from then on. */
    async revoke(site: string): Promise<CommandResult> {
        // The key as listed; a site not listed is still the broker's to say.
        const key = this.#grants.find(entry => entry.target === site)?.key ?? `web.visit:${site}`;
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_grants', op: { op: 'revoke', key } });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const result = reply.result;
        if (result.result === 'refused')
            return { ok: false, message: 'This connection may not change the standing grants, so nothing was revoked.' };
        if (result.result !== 'grants')
            return { ok: false, message: UNCONFIRMED };
        switch (result.outcome.result) {
            case 'revoked':
                await this.refresh();
                return { ok: true, message: REVOKED };
            case 'not_found':
                await this.refresh();
                return { ok: false, message: GONE };
            case 'off':
                return { ok: false, message: OFF };
            case 'failed':
            case 'listed':
                return { ok: false, message: FAILED };
            case 'blocked':
            case 'unblocked':
            case 'blocked_sites':
            case 'blocks_full':
            case 'not_a_site':
            case 'store_shut':
                return { ok: false, message: UNCONFIRMED };
        }
    }
    /** Load the lists each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            // What the last connection couldn't, this one may.
            if (this.#listed === 'failed')
                this.#listed = 'unread';
            void this.refresh();
            void this.refreshBlocked();
        }
        this.#ready = ready;
    }
    async #ask(op: GrantOp): Promise<GrantResult | undefined> {
        const reply: Reply = await this.#client.request(this.#nextId(), { action: 'manage_grants', op });
        return reply.kind === 'answered' && reply.result.result === 'grants' ? reply.result.outcome : undefined;
    }
}
