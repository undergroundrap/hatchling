import { h } from './dom.js';
/** How long `ms` is, in a few words: `45 s`, `2 min 5 s`, `1 h 4 min`. */
export function elapsedWords(ms: number): string {
    const seconds = Math.floor(ms / 1000);
    if (seconds < 60)
        return `${seconds} s`;
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60)
        return `${minutes} min ${seconds % 60} s`;
    return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}
/** How long a model may go without replying before the chat says so (#872): ordinary calls take under a minute. */
export const QUIET_MS = 60000;
/** Whether, at `now`, it has been `QUIET_MS` or more since `since`: never for a time that can't be read. */
export function quietLong(since: string, now: number): boolean {
    const started = Date.parse(since);
    return !Number.isNaN(started) && now - started >= QUIET_MS;
}
/**
 * `words`, said once it has been quiet long enough since `since` ([`quietLong`]),
 * and nothing before: a line that appears once and then stays as it is, so
 * it is read out once. It stops looking when it leaves the page.
 */
export function afterQuiet(since: string, words: string, now: () => number = Date.now): HTMLElement {
    const node = h('p', { class: 'composer-caption', role: 'status' });
    const look = (): boolean => {
        if (!quietLong(since, now()))
            return false;
        node.textContent = words;
        return true;
    };
    if (!look()) {
        const timer = setInterval(() => {
            if (!node.isConnected || look())
                clearInterval(timer);
        }, 1000);
    }
    return node;
}
/**
 * The time since `since`, counted up each second beside a status that says
 * what is going on. It is a real time, from when the broker said the work
 * began, never a progress figure. It isn't read out: the status beside it
 * is, when it changes. It stops counting when it leaves the page. With a
 * time that can't be read there is nothing to show. `away`, in milliseconds,
 * isn't part of it: the time it waited for the owner, or `null` where that
 * isn't known, and then there's nothing to show either.
 */
export function elapsedSince(since: string, away: number | null = 0, now: () => number = Date.now): HTMLElement | null {
    const started = away === null ? NaN : Date.parse(since) + away;
    if (Number.isNaN(started))
        return null;
    const node = h('span', { class: 'turn-elapsed', 'aria-hidden': 'true' });
    const show = (): void => {
        node.textContent = `· ${elapsedWords(Math.max(0, now() - started))}`;
    };
    show();
    const timer = setInterval(() => {
        if (node.isConnected)
            show();
        else
            clearInterval(timer);
    }, 1000);
    return node;
}
