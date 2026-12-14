// The page's own loader (#527). When a script the app needs doesn't load, as
// when the computer is short of network connections, the page reloads once on
// its own; if that fails too, it says so and offers Reload, rather than staying
// on "Opening Hatchling…" with nothing to press. It imports nothing, so it runs
// when the app's own files don't, and it runs before them, so it hears of their
// failure.
/** Kept for the tab while the one reload the page makes on its own is under way. */
export const RELOADED = 'hatchling-reloaded-after-a-failed-load';
/** The parts of the tab's session storage the loader uses. */
export type Remembered = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;
/** What the loader needs of the page, so a test can stand in for it. */
export interface Page {
    readonly document: Document;
    /** The tab's session storage; `undefined` where the browser refuses it. */
    readonly storage: Remembered | undefined;
    reload(): void;
    /** Calls `listener` once the page and every script it named have loaded. */
    loaded(listener: () => void): void;
}
/** Whether `target`, an event's, is a script element. */
function isScript(target: EventTarget | null): boolean {
    return typeof target === 'object' && target !== null && 'tagName' in target && target.tagName === 'SCRIPT';
}
/** Whether the page already reloaded on its own. Storage it can't read counts as yes, so the page never reloads in a loop. */
function reloadedAlready(storage: Remembered | undefined): boolean {
    try {
        return storage === undefined || storage.getItem(RELOADED) !== null;
    }
    catch {
        return true;
    }
}
/** Remember, or forget, that the page reloaded on its own. A refusal leaves it as it was. */
function remember(storage: Remembered | undefined, reloaded: boolean): void {
    try {
        if (reloaded)
            storage?.setItem(RELOADED, '1');
        else
            storage?.removeItem(RELOADED);
    }
    catch {
        // Unreadable storage already counts as reloaded.
    }
}
/** What the page shows when a reload on its own didn't help: what happened, and Reload. */
function failure(page: Page): HTMLElement {
    const doc = page.document;
    const section = doc.createElement('section');
    section.className = 'preview-startup';
    section.setAttribute('role', 'alert');
    const title = doc.createElement('h1');
    title.textContent = 'Hatchling couldn’t load';
    const why = doc.createElement('p');
    why.textContent = 'One of the app’s files didn’t load, so it can’t start. This can happen when the computer is short of network connections. Hatchling itself is unaffected.';
    const reload = doc.createElement('button');
    reload.type = 'button';
    reload.className = 'button primary';
    reload.textContent = 'Reload';
    reload.addEventListener('click', () => { page.reload(); });
    section.append(title, why, reload);
    return section;
}
/**
 * Watch the page's scripts. A script that fails to load reloads the page once;
 * a second failure shows what happened and a Reload button. A load that
 * completes forgets the reload, so a later failure reloads once again.
 */
export function watchLoading(page: Page): void {
    let failed = false;
    page.document.addEventListener('error', (event) => {
        if (!isScript(event.target) || failed)
            return;
        failed = true;
        if (!reloadedAlready(page.storage)) {
            remember(page.storage, true);
            page.reload();
            return;
        }
        page.document.getElementById('app')?.replaceChildren(failure(page));
    }, true);
    page.loaded(() => {
        if (!failed)
            remember(page.storage, false);
    });
}
/** The tab's session storage, or `undefined` where reading it throws. */
function tabStorage(): Remembered | undefined {
    try {
        return window.sessionStorage;
    }
    catch {
        return undefined;
    }
}
if (typeof window !== 'undefined')
    watchLoading({ document, storage: tabStorage(), reload: () => { window.location.reload(); }, loaded: listener => { window.addEventListener('load', listener, { once: true }); } });
