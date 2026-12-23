// What time it is by Hatchling's own clock, told by the times its events carry
// and by nothing else. An event can come late, never early: one that puts that
// clock before where it was is most likely an old one, held up on its way, and
// may be Hatchling's clock set back. A second one tells which.
/** The page's own count of time, which may stop while the device sleeps, and this device's clock, which may be set. In milliseconds, like every time here. */
export interface Moment {
    readonly page: number;
    readonly device: number;
}
/** How far apart two counts of the same time may go, and how long after the first a second event has to come to tell anything of its own. */
const APART_MS = 10000;
/** How far before this device's clock an event may be while nothing else is known. */
const BEHIND_MS = 60000;
export class HatchlingClock {
    /** How far the clock is ahead of the page's count: that of the last event it was told by. */
    #ahead = Number.NEGATIVE_INFINITY;
    /** How far it was ahead of this device's clock, once an event of this connection was believed. */
    #skew: number | null = null;
    /** The event that said it's earlier than it was thought to be, until another says so too, or that it isn't. */
    #doubt: {
        readonly ahead: number;
        readonly page: number;
    } | null = null;
    /** On a new connection nothing is known yet: Hatchling may have started again, with its clock set. */
    opened(): void {
        this.#skew = null;
        this.#doubt = null;
    }
    /** An event of the time `at` came now: as it happened, or, if not `isLive`, one that was kept, which may be of any age. */
    heard(at: number, isLive: boolean, now: Moment): void {
        if (Number.isNaN(at))
            return;
        const ahead = at - now.page;
        if (!isLive) {
            this.#ahead = ahead;
            return;
        }
        const earliest = this.#holds(now) ? this.clock(now.page) - APART_MS : now.device - BEHIND_MS;
        const agreed = this.#doubt !== null && Math.abs(this.#doubt.ahead - ahead) <= APART_MS ? this.#doubt : null;
        if (at >= earliest || agreed !== null && now.page - agreed.page >= APART_MS) {
            this.#ahead = ahead;
            this.#skew = at - now.device;
            this.#doubt = null;
            return;
        }
        if (agreed === null)
            this.#doubt = { ahead, page: now.page };
        this.#ahead = Math.max(this.#ahead, ahead);
    }
    /** The time by the newest event that was believed, and the time since it came. That may have been an old one: it's later than this, if anything. */
    clock(page: number): number {
        return page + this.#ahead;
    }
    /** What time it is, where that's known: not before an event came as it happened, nor while one is in doubt, nor once the device slept or its clock was set. */
    time(now: Moment): number | null {
        return this.#doubt === null && this.#holds(now) ? this.clock(now.page) : null;
    }
    /** Whether it was known on this connection, and both of this device's counts still say the same time since. */
    #holds(now: Moment): boolean {
        return this.#skew !== null && Math.abs(now.device + this.#skew - this.clock(now.page)) <= APART_MS;
    }
}
