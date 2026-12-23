// Blocking a site for good, from the card that asks for it or from its row in
// Permissions (WO-077): where it's offered, and what the block covers, said
// before it's made. The broker works out what is covered; this says the same,
// by the same rule.
import type { AppContext } from '../../app/context.js';
import type { TaskApproval } from '../../session/task-approvals.js';
import { h } from '../../components/dom.js';
const SITE_KEY = 'web.visit:';
/** The site a request asks for, `https://host[:port]`: none on any other request. */
export function siteOf(request: TaskApproval): string | null {
    const key = request.grantKey ?? '';
    return key.startsWith(SITE_KEY) ? key.slice(SITE_KEY.length) : null;
}
/** The host a block of `site` covers, with every name under it: a leading `www.` goes when two labels remain. */
export function hostBlocked(site: string): string | null {
    if (!URL.canParse(site))
        return null;
    const host = new URL(site).hostname;
    const bare = host.startsWith('www.') ? host.slice('www.'.length) : host;
    return bare.includes('.') ? bare : host;
}
/** A site to block, `https://host[:port]`, and the host its block covers. */
export interface Blockable {
    readonly site: string;
    readonly host: string;
}
/** What can be blocked of `site`: nothing where the broker keeps no list, as it hasn't a place to. */
export function blockable(ctx: AppContext, site: string | null): Blockable | null {
    const host = site === null ? null : hostBlocked(site);
    return site === null || host === null || ctx.blocks?.blocked().kind !== 'read' ? null : { site, host };
}
/** What the card offers to block. */
export function offersBlock(ctx: AppContext, request: TaskApproval): Blockable | null {
    return blockable(ctx, siteOf(request));
}
/** Whether the list already covers `host`: by its own name, or by one it's under. */
export function isBlocked(ctx: AppContext, host: string): boolean {
    const blocked = ctx.blocks?.blocked();
    return blocked?.kind === 'read' && blocked.sites.some(item => host === item.host || host.endsWith(`.${item.host}`));
}
/** Says what the block covers, and makes it once the owner says so; then `done`. */
export function askToBlock(ctx: AppContext, { site, host }: Blockable, done?: () => void): void {
    // The bare name takes in more than the address asked for, so it's said by itself.
    const wider = new URL(site).hostname === host ? null : h('p', { class: 'block-wider' }, `This blocks all of ${host}: the www. at the front of the address is left off.`);
    ctx.dialogs.confirm(`Block ${host} for good?`, `This covers ${host} and every name under it, on every port. The agent can’t open it in any task, running ones included, and you aren’t asked about it again. It’s blocked in the agent’s browser when you take control, too.`, () => { void ctx.run({ type: 'permission.website', host: site, policy: 'block' }).then(done); }, { label: 'Block for good', danger: true, detail: h('div', {}, wider, h('p', { class: 'block-limits' }, 'It holds for web pages and the browser. A search result can still quote the site, and a service Hatchling is set up to use isn’t affected. You can unblock it in Permissions, under Websites.')) });
}
