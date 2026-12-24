// What the owner holds down: a pointer, or Space on a control. A browser makes
// a click only of what's still there as they let go, so whatever draws a page
// anew for something they didn't do waits for that (#766, #1462).
/** The most holding something down puts anything off: a native list or menu can take the release. A key held for longer repeats, and so presses what's drawn then. */
const MOST_MS = 1000;
/** How long after a finger's release its click can still come: a drag or a long press makes none. */
const TAP_MS = 400;
/** What waits, each once. */
const waiting = new Set<() => void>();
/** Ends a press whose release never comes. There's one while something's held. */
let ending: ReturnType<typeof setTimeout> | undefined;
/** Whether something is held down. */
export function isPressed(): boolean {
    return ending !== undefined;
}
/** Runs `run` now, or, while something is held down, once it's let go and its click is made: once, however often it's asked for. */
export function unlessPressed(run: () => void): void {
    if (isPressed())
        waiting.add(run);
    else
        run();
}
/** `run` needn't run any more. */
export function forgetWaiting(run: () => void): void {
    waiting.delete(run);
}
function letGo(): void {
    if (ending === undefined)
        return;
    clearTimeout(ending);
    ending = undefined;
    // What's clicked runs first: a mouse's click, and a key's, comes with the release, before any timer.
    // Pressed again meanwhile, each waits for that release. Each has a timer of its own, so one that fails stops no other.
    for (const run of waiting)
        setTimeout(() => {
            if (!isPressed() && waiting.delete(run))
                run();
        }, 0);
}
function press(): void {
    clearTimeout(ending);
    ending = setTimeout(letGo, MOST_MS);
}
/** Whether Space, let go, clicks `target`. In a field it writes, and Enter clicks as it goes down. */
function isClickedBySpace(target: EventTarget | null): boolean {
    return target instanceof Element && target.matches('button, summary, input:is([type="checkbox"], [type="radio"], [type="button"], [type="submit"], [type="reset"], [type="file"], [type="color"])');
}
/** Watches `page` for what's held down, until what's given back is called. */
export function watchPresses(page: Window): () => void {
    // A finger's click is an event of its own, that comes a while after: it's held down till then.
    const pointerup = (event: PointerEvent): void => {
        if (event.pointerType !== 'touch' && event.pointerType !== 'pen')
            letGo();
        else if (isPressed()) {
            clearTimeout(ending);
            ending = setTimeout(letGo, TAP_MS);
        }
    };
    // As it begins, so that what it does is drawn at once. One a script makes is no release.
    const click = (event: MouseEvent): void => {
        if (event.isTrusted)
            letGo();
    };
    // A key that did something of its own as it went down makes no click. Held, it repeats: that's the same press.
    const keydown = (event: KeyboardEvent): void => {
        if (event.key === ' ' && !event.repeat && !event.defaultPrevented && isClickedBySpace(event.target))
            press();
    };
    const keyup = (event: KeyboardEvent): void => {
        if (event.key === ' ')
            letGo();
    };
    page.addEventListener('pointerdown', press, true);
    page.addEventListener('pointerup', pointerup, true);
    page.addEventListener('click', click, true);
    page.addEventListener('pointercancel', letGo, true);
    page.addEventListener('keydown', keydown);
    page.addEventListener('keyup', keyup, true);
    return () => {
        page.removeEventListener('pointerdown', press, true);
        page.removeEventListener('pointerup', pointerup, true);
        page.removeEventListener('click', click, true);
        page.removeEventListener('pointercancel', letGo, true);
        page.removeEventListener('keydown', keydown);
        page.removeEventListener('keyup', keyup, true);
        clearTimeout(ending);
        ending = undefined;
        waiting.clear();
    };
}
