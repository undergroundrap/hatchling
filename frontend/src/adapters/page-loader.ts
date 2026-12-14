// The page's own loader (#527). When a script the app needs doesn't load, as
// when the computer is short of network connections, the page reloads once on
// its own; if that fails too, it says so and offers Reload, rather than staying
// on "Opening Hatchling…" with nothing to press. It imports nothing, so it runs
// when the app's own files don't, and it runs before them, so it hears of their
// failure. It lives with the adapters because it keeps a note in the tab's
// session storage.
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
}
/** Whether `target`, an event's, is a script element. */
function isScript(target: EventTarget | null): boolean {
    return typeof target === 'object' && target !== null && 'tagName' in target && target.tagName === 'SCRIPT';
}
/**
 * Whether the page may reload on its own: not if it already has, and not
 * unless it can note that it is, as a reload it couldn't note could repeat on
 * every load. Storage it can't use never reloads.
 */
function mayReload(storage: Remembered | undefined): boolean {
    try {
        if (storage === undefined || storage.getItem(RELOADED) !== null)
            return false;
        storage.setItem(RELOADED, '1');
        return storage.getItem(RELOADED) === '1';
    }
    catch {
        return false;
    }
}
/** Forget the note, so a later failure reloads once again. A refusal leaves it as it was. */
function forget(storage: Remembered | undefined): void {
    try {
        storage?.removeItem(RELOADED);
    }
    catch {
        // Storage it can't use already counts as reloaded.
    }
}
/**
 * What the page shows when a reload on its own didn't help: what happened, and
 * Reload, in the page's main landmark. Made by hand, as the app's own builders
 * are in the files that may not have loaded.
 */
function failure(page: Page): {
    shown: HTMLElement;
    reload: HTMLButtonElement;
} {
    const doc = page.document;
    const shown = doc.createElement('main');
    shown.id = 'main';
    shown.className = 'preview-startup';
    const said = doc.createElement('div');
    said.setAttribute('role', 'alert');
    const title = doc.createElement('h1');
    title.textContent = 'Hatchling couldn’t load';
    const why = doc.createElement('p');
    why.textContent = 'One of the app’s files didn’t load, so it can’t start. This can happen when the computer is short of network connections. Hatchling itself is unaffected.';
    said.append(title, why);
    const reload = doc.createElement('button');
    reload.type = 'button';
    reload.className = 'button primary';
    reload.textContent = 'Reload';
    reload.addEventListener('click', () => { page.reload(); });
    shown.append(said, reload);
    return { shown, reload };
}
/**
 * Watch the page's scripts while it starts: they all load, or fail, before the
 * page has been read through. A script that fails reloads the page once; a
 * second failure shows what happened and a Reload button. A start that
 * completes forgets the reload, and stops watching, so a script added later
 * can't reload a running app.
 */
export function watchLoading(page: Page): void {
    const doc = page.document;
    let failed = false;
    const heard = (event: Event): void => {
        if (!isScript(event.target) || failed)
            return;
        failed = true;
        if (mayReload(page.storage)) {
            page.reload();
            return;
        }
        const { shown, reload } = failure(page);
        doc.getElementById('app')?.replaceChildren(shown);
        reload.focus();
    };
    doc.addEventListener('error', heard, true);
    doc.addEventListener('DOMContentLoaded', () => {
        doc.removeEventListener('error', heard, true);
        if (!failed)
            forget(page.storage);
    }, { once: true });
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
    watchLoading({ document, storage: tabStorage(), reload: () => { window.location.reload(); } });
