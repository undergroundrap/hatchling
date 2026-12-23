// The Notifications page of a live install: what waits for the owner, and what
// happened while they were away. Every line is something the broker said, says
// when if that's known, and opens the place where it's dealt with. What wasn't
// read is said to be, never taken for nothing.
import type { AppContext } from '../../app/context.js';
import type { IconName } from '../../protocol/models.js';
import type { Happening } from '../../session/happenings.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, pill } from '../../components/ui.js';
import { clock, dayOf, dayWords } from '../../presentation/format.js';
import { connectionNote } from '../connection/standing.js';
import { revealedRun } from '../approvals/fields.js';
import { postId } from '../feed/feed.js';
import { entryId } from '../memory/note.js';
import { lead, needsNotRead, needsYou, readNeeds } from './needs.js';
import type { Need } from './needs.js';
import { withCommands } from '../../components/commands.js';
/** How many of what happened are shown at first, and how many more each time. */
export const MANY = 40;
const NEEDS_ID = 'notifications-needs';
const HAPPENED_ID = 'notifications-happened';
const PICTURES: Readonly<Record<Happening['kind'], IconName>> = { ran: 'clock', unfinished: 'warning', file: 'file', post: 'feed', stopped: 'stop' };
let many = MANY;
/** The line that took the owner to another page, until they open one more from there. */
let left: string | null = null;
const FORGETS = 'When Hatchling restarts, it forgets which scheduled work ran and which answers stopped at a limit. After many newer events it forgets older ones too: all but the files and posts it keeps.';
const listed = (items: readonly string[]): string => items.join(' or ');
/** When something was asked, in words: empty when its time isn't one. */
export function askedOn(asked: string, now: Date): string {
    const at = new Date(asked);
    if (Number.isNaN(at.getTime()))
        return '';
    const day = dayWords(at, now);
    return `Asked ${day === dayOf(at, now) ? 'on ' : ''}${day} at ${clock(at)}`;
}
/**
 * The owner opened the page: what's new is told from now, and what the app
 * isn't told of is read again. Back, by the browser's way back, from where a
 * line here took them, the page is as they left it, at that line, if it's still
 * there. A press on the bell opens it afresh.
 */
export function openedNotifications(ctx: AppContext, isBack: boolean): void {
    const from = isBack ? left : null;
    left = null;
    if (from === null) {
        many = MANY;
        ctx.happenings?.opened();
    }
    else {
        // Once it's drawn.
        queueMicrotask(() => {
            const row = document.getElementById(from);
            row?.scrollIntoView({ block: 'center', behavior: 'instant' });
            (row ?? document.getElementById(from.startsWith('happened-') ? HAPPENED_ID : NEEDS_ID))?.focus({ preventScroll: true });
        });
    }
    readNeeds(ctx);
}
/** The owner opened another page: what they come back from is that one, not a line here. */
export function leftNotifications(): void {
    left = null;
}
/** A line that opens the place of what it says, and is come back to from there. Its words may be the agent's: text alone, in its own direction, nothing in it hidden. */
function line(ctx: AppContext, at: {
    readonly id: string;
    readonly picture: IconName;
    readonly title: string;
    readonly detail: string;
    readonly when: string;
    readonly isNew: boolean;
    readonly next: string;
}, open: () => void): HTMLElement {
    const words = (text: string): HTMLElement => h('bdi', { dir: 'auto' }, revealedRun(text));
    const row = h('button', { type: 'button', class: 'notification-line', id: at.id, 'data-focus-next': at.next }, h('span', { class: 'row-icon' }, icon(at.picture, 20)), h('span', { class: 'notification-words' }, h('strong', {}, words(at.title)), h('span', { class: 'notification-detail' }, h('bdi', { dir: 'auto' }, ...withCommands(at.detail, revealedRun))), at.when === '' ? null : h('span', { class: 'notification-when' }, at.when)), at.isNew ? pill('New', 'attention') : null, icon('chevron', 14));
    row.addEventListener('click', () => {
        open();
        if (ctx.ui.route !== 'notifications')
            left = at.id;
    });
    return h('li', { 'data-motion': at.id }, row);
}
const lines = (...items: HTMLElement[]): HTMLElement => h('ul', { class: 'notification-list' }, ...items);
/** Reads it all again. It goes once that's done: the keyboard goes on to `next`, its section's heading. None with no connection to read it over. */
function again(ctx: AppContext, id: string, next: string): HTMLElement | null {
    if (ctx.delivery.connection.kind !== 'ready')
        return null;
    const node = button('Try again', () => readNeeds(ctx), { variant: 'link', id });
    node.dataset['focusNext'] = next;
    return node;
}
function needsSection(ctx: AppContext, needs: readonly Need[], isConnected: boolean): HTMLElement[] {
    const heading = h('h2', { id: NEEDS_ID, 'data-motion': NEEDS_ID, tabindex: -1 }, 'Needs you', needs.length ? h('span', { class: 'notification-count' }, String(needs.length)) : null);
    const { coming, missing } = needsNotRead(ctx);
    const said: HTMLElement[] = [];
    if (needs.length)
        said.push(lines(...needs.map((need, at) => line(ctx, { id: need.id, picture: need.icon, title: need.title, detail: need.detail, when: need.asked === '' ? need.when : askedOn(need.asked, new Date()), isNew: false, next: [...needs.slice(at + 1), ...needs.slice(0, at).reverse()].slice(0, 3).map(({ id }) => id).concat(NEEDS_ID).join(' ') }, need.open))));
    if (missing.length)
        said.push(h('p', { class: 'notice' }, `Hatchling couldn’t read ${listed(missing)}, so something there may need you too. `, again(ctx, 'notifications-retry', NEEDS_ID)));
    else if (!needs.length)
        said.push(h('p', { class: 'muted' }, coming || !isConnected ? 'Hatchling hasn’t said yet whether anything needs you.' : 'Nothing needs you.'));
    return [heading, ...said];
}
/** What could do with the owner's time, though nothing stands still for it: not counted as needing them. */
function whenever(ctx: AppContext): HTMLElement[] {
    const ideas = ctx.state.ideas.filter(idea => idea.state === 'suggested').length;
    const due = ctx.state.memory.filter(entry => ctx.memoryDetails?.of(entry.id)?.due);
    const [first] = due;
    const items = [
        ideas === 0 ? null : line(ctx, { id: 'notifications-ideas', picture: 'idea', title: ideas === 1 ? '1 idea for you' : `${ideas} ideas for you`, detail: 'Nothing starts until you start it.', when: '', isNew: false, next: 'main' }, () => { ctx.ui.ideaFilter = 'suggested'; lead(ctx, 'ideas'); }),
        first === undefined ? null : line(ctx, { id: 'notifications-due', picture: 'memory', title: due.length === 1 ? '1 memory to check' : `${due.length} memories to check`, detail: 'It may not be so any more. Say whether it still is.', when: '', isNew: false, next: 'main' }, () => { ctx.ui.keptFilter = 'all'; lead(ctx, 'memory', entryId(first.id)); }),
    ].filter(item => item !== null);
    return items.length ? [h('h2', { 'data-motion': 'notifications-whenever' }, 'When you have time'), lines(...items)] : [];
}
/** Takes the owner to where `item` is dealt with, or can be seen. */
function openPlace(ctx: AppContext, { opens }: Happening): void {
    switch (opens.page) {
        case 'activity':
            ctx.openThread(opens.item);
            return;
        case 'chat': {
            ctx.navigate('chat', 'main');
            const message = opens.item === '' ? undefined : [...document.querySelectorAll<HTMLElement>('[data-message-id]')].find(row => row.dataset['messageId'] === opens.item);
            if (message === undefined)
                return;
            message.tabIndex = -1;
            message.scrollIntoView({ block: 'center', behavior: 'instant' });
            message.focus({ preventScroll: true });
            return;
        }
        case 'library':
            ctx.ui.navSearch = '';
            lead(ctx, 'library', `given-open-${opens.item}`);
            return;
        case 'feed':
            lead(ctx, 'feed', postId(opens.item));
            return;
        case 'schedule':
        case 'ideas':
            lead(ctx, opens.page);
            return;
    }
}
function happenedSection(ctx: AppContext, isConnected: boolean): HTMLElement[] {
    const port = ctx.happenings;
    if (port === undefined)
        return [];
    const [items, missing, now] = [port.items(), port.missing(), new Date()];
    const recent = items.filter(item => port.isNew(item)).length;
    const page: HTMLElement[] = [h('h2', { id: HAPPENED_ID, 'data-motion': HAPPENED_ID, tabindex: -1 }, 'What happened')];
    if (recent)
        page.push(h('p', { class: 'muted' }, `${recent} new since you last looked here, in this browser.`));
    if (missing.length)
        page.push(h('p', { class: 'notice' }, `Hatchling couldn’t read ${listed(missing)}, so some of it may be missing here. `, again(ctx, 'notifications-reread', HAPPENED_ID)));
    if (!items.length && !missing.length)
        page.push(port.read() && isConnected ? emptyState('bell', 'Nothing has happened yet.', 'Work that ran on its own, files the agent gave you and new posts are listed here.') : h('p', { class: 'muted' }, 'Hatchling hasn’t said yet what happened.'));
    const row = (item: Happening): string => `happened-${item.id}`;
    let day = '';
    let list = lines();
    for (const item of items.slice(0, many)) {
        const at = new Date(item.at);
        const on = dayOf(at, now);
        if (on !== day) {
            day = on;
            list = lines();
            page.push(h('h3', { 'data-motion': `day-${on}` }, on), list);
        }
        list.append(line(ctx, { id: row(item), picture: PICTURES[item.kind], title: item.title, detail: item.detail, when: clock(at), isNew: port.isNew(item), next: 'main' }, () => openPlace(ctx, item)));
    }
    const next = items[many];
    if (next !== undefined)
        page.push(button('Show older', () => {
            many += MANY;
            ctx.render();
            document.getElementById(row(next))?.focus();
        }, { id: 'notifications-older', variant: 'ghost' }));
    if (items.length)
        page.push(h('p', { class: 'muted text-small notification-note' }, FORGETS));
    return page;
}
export function liveNotifications(ctx: AppContext): HTMLElement {
    const isConnected = ctx.delivery.connection.kind === 'ready';
    const page = h('div', { class: 'page notifications-page reading-wide', 'data-scroll': 'notifications' }, h('header', { class: 'page-header' }, h('h1', {}, 'Notifications')));
    const [needs, later] = [needsYou(ctx), whenever(ctx)];
    const note = connectionNote(ctx, needs.length > 0 || later.length > 0 || (ctx.happenings?.items().length ?? 0) > 0);
    if (note !== null)
        page.append(note);
    page.append(...needsSection(ctx, needs, isConnected), ...later, ...happenedSection(ctx, isConnected));
    // Behind another tab or window, nobody was shown it.
    if (!document.hidden)
        ctx.happenings?.shown();
    return page;
}
