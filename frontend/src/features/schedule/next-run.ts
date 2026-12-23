// How long it is until a schedule runs next, beside the time it's planned
// for, with a thin line that fills towards it. It says only what's known: the
// time as Hatchling last said it, whether it's paused, and whether that time
// has gone by, counted from Hatchling's own clock where that's known. Nothing of it is told apart by the line alone, which is there
// only where the time before is known.
import type { AppContext } from '../../app/context.js';
import type { NextRun } from '../../session/attention.js';
import { h } from '../../components/dom.js';
import { isConnected } from '../connection/standing.js';
const MINUTE = 60000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;
/** How long after its time a schedule that isn't said to have started is asked after, once, and is overdue if it's still planned for then. */
const GRACE = MINUTE;
/** About how long `ms` is, a minute or more: `whole` makes whole minutes of it, up for what's to come, and down for what went by. */
function about(ms: number, whole: (minutes: number) => number): string {
    const minutes = whole(ms / MINUTE);
    if (minutes < 60)
        return minutes === 1 ? '1 minute' : `${minutes} minutes`;
    const hours = Math.round(ms / HOUR);
    if (hours < 24)
        return hours <= 1 ? 'about an hour' : `about ${hours} hours`;
    const days = Math.round(ms / DAY);
    return days <= 1 ? 'about a day' : `about ${days} days`;
}
/** How long it is until `next`, in words; due, or overdue, once that time has gone by. */
export function dueWords(next: Omit<NextRun, 'before'>): string {
    const left = next.at - next.now, by = next.byDevice ? ', by this device’s clock' : '';
    if (left > 0)
        return `in ${left <= MINUTE ? 'less than a minute' : about(left, Math.ceil)}${by}`;
    // Hatchling may have started it since it was asked: overdue is only what it still said a while after.
    if (next.readAt <= next.at + GRACE)
        return `due now${by}`;
    // It may only be that this device's clock is ahead of Hatchling's.
    if (next.heardAt <= next.at + GRACE)
        return `its time has passed${by}`;
    const ago = about(-left, Math.floor);
    return next.once ? `It was due ${ago} ago${by}. It may be running now.` : `Overdue: it was due ${ago} ago${by}.`;
}
/** How a schedule's next run stands now: its words, how far along the line is, whether to ask Hatchling after it, and after how long the words may be others. None when nothing's known. */
function standing(ctx: AppContext, id: string, at: number): {
    readonly words: string;
    readonly along: number | null;
    readonly ask: boolean;
    readonly wait: number;
} | null {
    const next = isConnected(ctx) ? ctx.attention?.nextRun?.(id) : undefined;
    const setup = ctx.setup?.current();
    // The time it was drawn beside is another now, or whether Hatchling is paused isn't known.
    if (next?.at !== at || setup?.kind !== 'read')
        return null;
    const { paused } = setup.setup;
    if (paused !== null && !(paused.by === 'away' && ctx.attention?.keepsRunning?.(id) === true))
        return { words: 'It won’t run while Hatchling is paused.', along: null, ask: false, wait: MINUTE };
    const { now } = next, isAhead = now < at;
    return {
        words: dueWords(next),
        along: isAhead && next.before !== null && next.before < at ? Math.max(0, (now - next.before) / (at - next.before)) : null,
        ask: !isAhead && next.readAt <= at + GRACE && now > at + GRACE,
        // As the minute turns, before it and after.
        wait: isAhead ? (at - now) % MINUTE || MINUTE : MINUTE - (now - at) % MINUTE,
    };
}
/** What each one on the page says anew, and after how long it does again. One that's left the page is forgotten with it. */
const looks = new WeakMap<Element, () => number>();
let timer: ReturnType<typeof setTimeout> | null = null;
let lookAt = 0;
/** Has the page looked at once more after `ms`, if it isn't to be sooner. */
function lookAfter(ms: number): void {
    const at = Date.now() + ms;
    if (timer !== null) {
        if (lookAt <= at)
            return;
        clearTimeout(timer);
    }
    lookAt = at;
    timer = setTimeout(() => {
        timer = null;
        for (const node of document.querySelectorAll('.next-run')) {
            const wait = looks.get(node)?.();
            if (wait !== undefined)
                lookAfter(wait);
        }
    }, ms);
}
/**
 * How long it is until the schedule `id` runs next, which is said beside that
 * time: nothing where it isn't known. It changes its own words once a minute
 * and draws nothing else, and asks Hatchling after a run whose time went by.
 */
export function nextRunNote(ctx: AppContext, id: string): HTMLElement | null {
    const at = ctx.attention?.nextRun?.(id)?.at;
    if (at === undefined)
        return null;
    const words = h('p', { class: 'next-run-words' });
    const fill = h('span');
    const line = h('div', { class: 'next-run-line', 'aria-hidden': 'true' }, fill);
    const note = h('div', { class: 'next-run' }, words, line);
    const look = (): number => {
        const said = standing(ctx, id, at);
        note.hidden = said === null;
        const along = said?.along ?? null;
        line.hidden = along === null;
        if (words.textContent !== (said?.words ?? ''))
            words.textContent = said?.words ?? '';
        if (along !== null)
            fill.style.scale = `${along.toFixed(3)} 1`;
        return Math.max(1000, said?.wait ?? MINUTE);
    };
    looks.set(note, () => {
        const wait = look();
        if (standing(ctx, id, at)?.ask === true)
            ctx.attention?.opened();
        return wait;
    });
    lookAfter(look());
    return note;
}
