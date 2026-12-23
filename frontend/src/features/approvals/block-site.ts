// Blocking a site for good, from the card that asks for it (WO-077): which
// cards offer it, and what the block covers, said before it's made. The
// broker works out what is covered; this says the same, by the same rule.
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
/** What the card offers to block: nothing where the broker keeps no list, as it hasn't a place to. */
export function offersBlock(ctx: AppContext, request: TaskApproval): {
    readonly site: string;
    readonly host: string;
} | null {
    const site = siteOf(request);
    const host = site === null ? null : hostBlocked(site);
    return site === null || host === null || ctx.blocks?.blocked().kind !== 'read' ? null : { site, host };
}
/** Says what the block covers, and makes it once the owner says so. */
export function askToBlock(ctx: AppContext, site: string, host: string): void {
    ctx.dialogs.confirm(`Block ${host} for good?`, `This covers ${host} and every name under it, on every port. The agent can’t open it in any task, running ones included, and you aren’t asked about it again. It’s blocked in the agent’s browser when you take control, too.`, () => { void ctx.run({ type: 'permission.website', host: site, policy: 'block' }); }, { label: 'Block for good', danger: true, detail: h('p', { class: 'block-limits' }, 'It holds for web pages and the browser. A search result can still quote the site, and a service Hatchling is set up to use isn’t affected. You can unblock it in Permissions, under Websites.') });
}
