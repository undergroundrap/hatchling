// One list's reads under way. Whoever asks for the list again meanwhile, as
// Try again does, waits for the newest of them and starts no other.
export class Reading {
    #newest: Promise<void> | null = null;
    /** Whether one is under way. */
    get isUnderWay(): boolean {
        return this.#newest !== null;
    }
    /** Takes `read`, which has just started, as the newest until it ends. */
    start(read: Promise<void>): Promise<void> {
        const reading: Promise<void> = read.finally(() => {
            if (this.#newest === reading)
                this.#newest = null;
        });
        this.#newest = reading;
        return reading;
    }
    /** The newest under way, or the one `read` starts. */
    join(read: () => Promise<void>): Promise<void> {
        return this.#newest ?? read();
    }
}
