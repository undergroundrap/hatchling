// The owner coming back to this window, from another one or another tab: what
// changed without the app being told is read again then, not all the time.
/** One coming back can be told of twice, by the window shown and by its being given the keyboard: this long after the first, in milliseconds, it's the same one. */
const SAME = 500;
/** Calls `back` once when this window is given the keyboard again, or is shown again; what's returned ends that. */
export function whenBackInView(back: () => void): () => void {
    let last = Number.NEGATIVE_INFINITY;
    const seen = (): void => {
        const now = performance.now();
        if (document.hidden || now - last < SAME)
            return;
        last = now;
        back();
    };
    window.addEventListener('focus', seen);
    document.addEventListener('visibilitychange', seen);
    return () => {
        window.removeEventListener('focus', seen);
        document.removeEventListener('visibilitychange', seen);
    };
}
