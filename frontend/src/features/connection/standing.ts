// Where a page stands when what it shows isn't simply there (#612). Not
// connected, the page says the connection's own words, with a way back, and
// whether what's under them is what was last read: never placeholder rows,
// which nothing would ever fill. Connected, it says that its list is being
// read, or that it couldn't be. One component for every page, so none is
// left saying something of its own.
import type { AppContext } from '../../app/context.js';
import type { SkeletonKind } from '../../components/skeleton.js';
import type { ListView } from '../../session/kept-lists.js';
import { listFailed, listUnread, loadingEnded, type Again } from '../../components/content-state.js';
import { connectionBanner } from '../chat/reliability-ui.js';
/** What a page says over what it shows when the connection's gone. */
const LAST_READ = 'What you see here is what was last read.';
/** Whether the app can ask Hatchling for anything now. The demo always can. */
export function isConnected(ctx: AppContext): boolean {
    return ctx.state.mode !== 'live' || ctx.delivery.connection.kind === 'ready';
}
/** Connected to Hatchling no longer, or not yet: the connection's own words, with a way back; `isRead`, that what's under them is what was last read. None while there is a connection. */
export function connectionNote(ctx: AppContext, isRead: boolean, id = 'reconnect-page'): HTMLElement | null {
    if (isConnected(ctx))
        return null;
    const note = connectionBanner(ctx, { id, more: isRead ? LAST_READ : null });
    note?.setAttribute('data-motion', 'connection');
    return note;
}
/** Told of each change of the connection: without one nothing's being read, whatever page is open, and the next wait starts anew. */
export function connectionSeen(ctx: AppContext): void {
    if (!isConnected(ctx))
        loadingEnded();
}
/** Where the list `name` stands, `listed` as it was last read: none when it's all there. `shown` is whether rows of it are on the page anyway. */
export function listStanding(ctx: AppContext, list: {
    readonly name: string;
    readonly listed: ListView;
    readonly shown: boolean;
    /** Why it couldn't be read, or what's shown meanwhile. */
    readonly detail: string;
    readonly again: Again;
    readonly kind: SkeletonKind;
    readonly layout?: 'grid' | 'list';
    /** The button's, when it isn't by the list's name. */
    readonly id?: string;
    /** What it says it couldn't, when that isn't the list's name. */
    readonly title?: string;
}): HTMLElement | null {
    if (!isConnected(ctx))
        return connectionNote(ctx, list.shown || list.listed === 'read');
    if (list.listed === 'failed')
        return listFailed(list.name, list.detail, list.again, list.id, list.title);
    return list.listed === 'unread' && !list.shown ? listUnread(`your ${list.name}`, list.kind, list.layout) : null;
}
