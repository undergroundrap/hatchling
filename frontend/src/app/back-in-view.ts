// The owner coming back to this window, from another one or another tab: what
// changed without the app being told is read again then, not all the time.
/** Calls `back` when this window is given the keyboard again, or is shown again; what's returned ends that. */
export function whenBackInView(back: () => void): () => void {
    const seen = (): void => {
        if (!document.hidden)
            back();
    };
    window.addEventListener('focus', seen);
    document.addEventListener('visibilitychange', seen);
    return () => {
        window.removeEventListener('focus', seen);
        document.removeEventListener('visibilitychange', seen);
    };
}
