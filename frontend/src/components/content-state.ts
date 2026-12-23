import type { AppContext } from '../app/context.js';
import type { ContentResource } from '../app/content-loading.js';
import { h } from './dom.js';
import { icon } from './icons.js';
import { button } from './ui.js';
import { loadingRegion, type SkeletonKind } from './skeleton.js';
import { withCommands } from './commands.js';
const names: Record<ContentResource, string> = { ideas: 'ideas', feed: 'feed', library: 'artifacts' };
/** How long a list may take before the page says it's slow, as the demo's do. */
const SLOW_MS = 10000;
/** Since when each list has been on a page unread, through the redraws. */
const waitedSince = new Map<string, number>();
/** Nothing's being read any more: a list that's asked for again starts its wait anew. */
export function loadingEnded(): void { waitedSince.clear(); }
/** Connected to Hatchling, a page's list before it's first read: said over placeholder rows, and, when it's slow, that it is. */
export function listUnread(name: string, kind: SkeletonKind, layout: 'grid' | 'list' = 'grid', now = Date.now()): HTMLElement {
    const since = waitedSince.get(name) ?? now;
    waitedSince.set(name, since);
    const slow = `Loading ${name} is taking longer than usual. It shows here once it’s read.`;
    const left = since + SLOW_MS - now;
    const region = loadingRegion(left > 0 ? `Loading ${name}…` : slow, kind, layout, true);
    region.setAttribute('data-motion', `loading-${name}`);
    // On the page only once it's drawn: one that never is has nothing to say later.
    queueMicrotask(() => {
        if (left > 0 && region.isConnected)
            setTimeout(() => region.querySelector('[role="status"]')?.replaceChildren(slow), left);
    });
    return region;
}
/** Asks for something again: whether it could be read, once that's known. */
export type Again = () => Promise<boolean>;
/** How each Try again goes, by its button's id: kept through the redraws, and told to the one that's on the page now. */
const attempts = new Map<string, {
    isTrying: boolean;
    isSlow: boolean;
    /** When it was last tried and still couldn't be. */
    failedAt: string | null;
    /** The one on the page, or the last that was. */
    button: HTMLElement | null;
    draw: () => void;
}>();
/**
 * The button `id` that asks for something again, and what it says of how that
 * went. While it's read the button is off, and says so: a second press starts
 * nothing. It keeps the keyboard, so it isn't disabled.
 */
export function tryAgain(id: string, again: Again): {
    readonly button: HTMLElement;
    readonly said: HTMLElement;
} {
    const attempt = attempts.get(id) ?? { isTrying: false, isSlow: false, failedAt: null, button: null, draw: () => undefined };
    attempts.set(id, attempt);
    // Its button went off the page since: it was read, or the page was left, and what was tried before says nothing of now.
    if (attempt.button?.isConnected === false)
        attempt.failedAt = null;
    const press = (): void => {
        if (attempt.isTrying)
            return;
        attempt.isTrying = true;
        attempt.draw();
        const slow = setTimeout(() => { attempt.isSlow = true; attempt.draw(); }, SLOW_MS);
        const ended = (isRead: boolean): void => {
            clearTimeout(slow);
            attempt.isTrying = false;
            attempt.isSlow = false;
            attempt.failedAt = isRead ? null : new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
            attempt.draw();
        };
        again().then(ended, () => ended(false));
    };
    const label = (): string => attempt.isTrying ? 'Trying…' : 'Try again';
    const how = (): string => attempt.isTrying ? attempt.isSlow ? 'It’s taking longer than usual. It shows here once it’s read.' : '' : attempt.failedAt === null ? '' : `Tried again at ${attempt.failedAt}, and it still couldn’t be read.`;
    const retry = button(label(), press, { icon: 'refresh', id });
    attempt.button = retry;
    // Read, the button goes away: the keyboard goes on from the page.
    retry.setAttribute('data-focus-next', 'main');
    retry.setAttribute('aria-disabled', String(attempt.isTrying));
    const said = h('span', { class: 'tried-again', role: 'status' }, how());
    attempt.draw = () => {
        retry.replaceChildren(icon('refresh', 16), label());
        retry.setAttribute('aria-disabled', String(attempt.isTrying));
        said.replaceChildren(how());
    };
    return { button: retry, said };
}
/** A page's list that couldn't be read: that it couldn't, why, and a way to ask again. Never said as an empty list. */
export function listFailed(name: string, detail: string, again: Again, id = `retry-${name}`, title = `Your ${name} couldn’t load`): HTMLElement {
    const retry = tryAgain(id, again);
    return h('section', { class: 'content-state list-failed', 'data-motion': `failed-${name}` }, h('div', { class: 'content-state-copy' }, icon('warning', 17), h('div', {}, h('div', { role: 'status' }, h('strong', {}, title), h('p', {}, ...withCommands(detail))), retry.said)), retry.button);
}
/** Returns true only when the not-yet-loaded content must be withheld. Cached rows remain readable. */
export function appendContentState(ctx: AppContext, host: HTMLElement, resource: ContentResource): boolean {
    const state = ctx.contentLoading.read(resource);
    if (state.phase === 'ready' || !state.visible)
        return false;
    const name = names[resource];
    const loading = state.phase === 'loading';
    const title = loading ? state.slow ? 'Taking longer than usual' : state.cached ? `Updating your ${name}` : `Loading your ${name}` : state.cached ? `Couldn’t update your ${name}` : `Your ${name} couldn’t load`;
    const notice = h('section', { class: `content-state ${state.cached ? 'content-state-cached' : ''} ${loading && !state.cached && !state.slow ? 'content-state-initial' : ''}`, 'data-content-resource': resource, 'data-content-phase': state.phase }, h('div', { class: 'content-state-copy', role: 'status', 'aria-live': 'polite' }, icon(loading ? 'clock' : 'warning', 17), h('div', {}, h('strong', {}, title), state.cached || !loading || state.slow ? h('p', {}, state.cached ? 'Your last loaded content stays visible.' : loading ? 'You can keep using the rest of the workspace.' : 'Try again. Your other work is still here.') : null)));
    if (!loading)
        notice.append(button(`Retry loading ${name}`, () => {
            if (state.demo)
                ctx.contentLoading.preview(resource, state.cached ? 'refresh' : 'loading');
            else if (resource === 'feed')
                void ctx.run({ type: 'feed.generate' });
        }, { icon: 'refresh', variant: 'ghost' }));
    if (state.demo)
        notice.append(h('div', { class: 'content-preview-caption' }, h('span', {}, 'Loading preview · local demo'), button('End preview', () => ctx.contentLoading.endPreview(resource), { variant: 'ghost', id: `end-loading-preview-${resource}` })));
    host.append(notice);
    if (loading && !state.cached) {
        const region = loadingRegion(`Loading ${name}`, resource, ctx.ui.libraryLayout);
        // The visible notice already announces this region; don't announce each row twice.
        region.querySelector('[role="status"]')?.remove();
        host.append(region);
    }
    return !state.cached;
}
