// How long a call took to get ready the last time, which this browser
// remembers: the next one shows how far it is by that. Only a real time is
// ever kept or used, and without one the page says it doesn't know.
const KEY = 'hatchling-call-ready-ms';
/** The broker gives up on a call that isn't ready after two minutes. */
const LONGEST_MS = 120000;
const isReal = (value: unknown): value is number => typeof value === 'number' && value > 0 && value <= LONGEST_MS;
/** How long it took the last time, in milliseconds, or null where that isn't known. */
export function lastReady(): number | null {
    try {
        const kept: unknown = JSON.parse(window.localStorage.getItem(KEY) ?? 'null');
        return isReal(kept) ? kept : null;
    }
    catch {
        return null;
    }
}
/** Keeps `took` for the next call, if this browser keeps anything. */
export function keepReady(took: number): void {
    if (!isReal(took))
        return;
    try {
        window.localStorage.setItem(KEY, JSON.stringify(Math.round(took)));
    }
    catch {
        // This browser keeps nothing: the next call says it doesn't know.
        return;
    }
}
