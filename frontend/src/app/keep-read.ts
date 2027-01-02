// What the app reads again, or draws again, without being told by Hatchling:
// as a page opens, as the owner comes back to this window, as another tab shows
// them something, and as the day they see ends.
import type { AppContext, Route } from './context.js';
import { leftNotifications, openedNotifications } from '../features/notifications/notifications.js';
import { readNeeds, readWaiting } from '../features/notifications/needs.js';
import { saidOpened } from '../features/memory/said.js';
import { whenBackInView } from './back-in-view.js';
/**
 * Pages Hatchling changes without the app being told, read as the owner opens
 * one, however they got there: a click, a link, back or forward, or a reload.
 * Notifications; the Ideas page; on the Schedule page, where runs got to, as
 * that goes by itself; and the Memory page's waiting changes, its mode, what the memory loop did (WO-058) and what they've said (WO-081).
 * `how` is `address` when the
 * browser went there, as back and forward do.
 */
export function readOnOpen(app: AppContext, route: Route, how: 'press' | 'address'): void {
    if (route !== 'memory')
        app.whatYouSaid?.left();
    if (route === 'notifications') {
        openedNotifications(app, how === 'address');
        return;
    }
    leftNotifications();
    if (route === 'ideas')
        app.ideas?.opened();
    if (route === 'schedule')
        void app.attention?.readNotes?.();
    if (route === 'memory') {
        app.review?.opened();
        void app.memoryDetails?.opened();
        saidOpened(app);
    }
}
/** How long until the day changes, on the owner's clock. */
const untilTomorrow = (now: Date): number => new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime() - now.getTime();
/** Keeps what the app shows of what waits and what happened as it is by now, on whatever page the owner is. What's returned ends that. */
export function keepRead(app: AppContext): () => void {
    // The inbox may have changed, or be readable again, without the app being told (#526).
    // So may what waits for the owner: the number on the way to Notifications is read again.
    const stopSeeing = whenBackInView(() => {
        void app.inbox?.opened();
        if (app.ui.route === 'notifications')
            readNeeds(app);
        else
            readWaiting(app);
    });
    const elsewhere = (): void => {
        if (app.happenings?.shownElsewhere() === true)
            app.render();
    };
    window.addEventListener('storage', elsewhere);
    // What was said to be today's is yesterday's then.
    let midnight = 0;
    const awaitMidnight = (): void => {
        midnight = window.setTimeout(() => {
            app.render();
            awaitMidnight();
        }, untilTomorrow(new Date()));
    };
    awaitMidnight();
    return () => {
        stopSeeing();
        window.removeEventListener('storage', elsewhere);
        window.clearTimeout(midnight);
    };
}
