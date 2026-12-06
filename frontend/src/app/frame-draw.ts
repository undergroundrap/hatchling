/** What draws at the next frame: the page's window, or a test's. */
export interface Frames {
    requestAnimationFrame(callback: () => void): number;
    cancelAnimationFrame(handle: number): void;
}
/**
 * Draws a page at most once a frame for the changes it's told of, however many
 * arrive before the frame (#528). A long chat replays every event as it opens,
 * and drawing the whole page for each one froze it for minutes. A page that's
 * hidden runs no frames, so it draws when it's shown.
 */
export class FrameDraw {
    #frame: number | undefined;
    /** Whether the owner is pressing something, and whether a change waits for them to let go. */
    #held = false;
    #waiting = false;
    constructor(private readonly draw: () => void, private readonly frames: Frames) { }
    /** Something changed: draw it at the next frame, once. */
    readonly soon = (): void => {
        if (this.#held)
            this.#waiting = true;
        else if (this.#frame === undefined)
            this.#frame = this.frames.requestAnimationFrame(() => { this.#frame = undefined; this.draw(); });
    };
    /** Draw now what's waiting for the next frame, if anything is. */
    readonly flush = (): void => {
        if (this.#frame !== undefined || this.#waiting) {
            this.cancel();
            this.draw();
        }
    };
    /**
     * The owner pressed something: draw nothing they didn't do until they let
     * go. A button replaced between the press and the release is never
     * clicked, and an answer being written draws the page often (#766).
     */
    readonly hold = (): void => {
        this.#held = true;
        if (this.#frame !== undefined) {
            this.cancel();
            this.#waiting = true;
        }
    };
    /** They let go: draw what waited at the next frame, after the click it makes. */
    readonly release = (): void => {
        this.#held = false;
        if (this.#waiting) {
            this.#waiting = false;
            this.soon();
        }
    };
    /** What's waiting needn't wait: the page is being drawn now, or never will be again. */
    cancel(): void {
        this.#waiting = false;
        if (this.#frame !== undefined) {
            this.frames.cancelAnimationFrame(this.#frame);
            this.#frame = undefined;
        }
    }
}
