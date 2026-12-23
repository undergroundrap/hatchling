/**
 * What moves as the page is drawn anew: another page settles in, a new message
 * rises from where it was written, rows glide to their new places when one
 * comes or goes, and the mark on the page's name slides along.
 *
 * Each redraw makes the page's elements anew, so a motion belongs to a row's
 * key, not to its element: one that's on its way goes on where it was. Nothing
 * moves unless something changed, and only `transform` and `opacity` do.
 */
/** A spring that goes a little too far and comes back: `--motion-spring`, for motions made here. A browser that doesn't know it would throw. */
const SPRING_CURVE = 'linear(0, .078, .246, .436, .611, .753, .859, .932, .978, 1.005, 1.017, 1.021, 1.02, 1.017, 1.013, 1.009, 1)';
const EASE = 'cubic-bezier(.2, .8, .2, 1)';
/** Rows after these come with the last of them: a long page doesn't trickle in. */
const STAGGERED = 7;
const STEP = 26;
const NEAR = 1;
interface Place {
    readonly x: number;
    readonly y: number;
}
interface Motion {
    readonly frames: Keyframe[];
    readonly options: KeyframeAnimationOptions;
    readonly began: number;
    /** Where the row ends, for one that glides there. */
    readonly to?: Place;
}
/** What was on the page before it's drawn anew. */
export interface Seen {
    readonly page: string | undefined;
    readonly mark: Place | undefined;
    readonly rows: ReadonlyMap<string, Place & {
        readonly seen: number;
    }>;
    /** Each by its name, and whether it waited to be sent. */
    readonly messages: ReadonlyMap<string, boolean>;
    /** Whether the chat was drawn to its end: if not, those that come below were said before. */
    readonly isToEnd: boolean;
}
/** Where a row stands: by its top. A waiting card grows and shrinks upwards, so it goes by the foot of what's in sight of it: its answers are there, and those don't move for it. */
function place(element: Element): Place {
    const { left, top, bottom } = element.getBoundingClientRect(), dock = element.closest('.task-approval-dock');
    return { x: left, y: dock === null ? top : Math.min(bottom, dock.getBoundingClientRect().bottom) };
}
const isSame = (one: Place, other: Place): boolean => Math.abs(one.x - other.x) <= NEAR && Math.abs(one.y - other.y) <= NEAR;
const from = (was: Place, now: Place): string => `translate(${was.x - now.x}px, ${was.y - now.y}px)`;
const messageKey = (row: HTMLElement): string => row.dataset['messageId'] ?? row.dataset['outboxId'] ?? '';
/** Takes `notice` away: it lifts off, and can't be pressed or read out meanwhile. */
export function leave(notice: HTMLElement): void {
    // On its way already: its time ran out as it was dismissed, or the other way round.
    if (notice.inert)
        return;
    if (matchMedia('(prefers-reduced-motion: reduce)').matches || document.hidden) {
        notice.remove();
        return;
    }
    notice.inert = true;
    const remove = (): void => { notice.remove(); };
    void notice.animate([{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'translateY(-10px) scale(.97)' }], { duration: 160, easing: 'ease-in', fill: 'forwards' }).finished.then(remove, remove);
}
export class PageMotion {
    readonly #spring = CSS.supports('transition-timing-function', SPRING_CURVE) ? SPRING_CURVE : EASE;
    readonly #reduced = matchMedia('(prefers-reduced-motion: reduce)');
    readonly #running = new Map<string, Motion>();
    /** What plays on the page that's there now. */
    readonly #playing = new Set<Animation>();
    constructor(private readonly root: HTMLElement) {
        this.#reduced.addEventListener('change', () => {
            if (!this.#reduced.matches)
                return;
            this.#running.clear();
            for (const animation of this.#playing)
                animation.cancel();
            this.#playing.clear();
        });
    }
    /** Reads the page as it is, right before it's replaced. */
    look(): Seen {
        const rows = new Map(this.#rows().map(row => {
            const key = row.dataset['motion'] ?? '';
            // One that's still coming in is only partly seen.
            return [key, { ...place(row), seen: this.#running.has(`row ${key}`) ? Number(getComputedStyle(row).opacity) : 1 }];
        }));
        return { page: this.#page()?.dataset['scroll'], mark: this.#markNow(), rows, messages: new Map(this.#messages().map(row => [messageKey(row), row.dataset['outboxId'] !== undefined])), isToEnd: this.root.querySelector('#chat-later') === null };
    }
    /** Moves what changed since `seen`. */
    move(seen: Seen): void {
        // Those of the page before went with it.
        this.#playing.clear();
        const page = this.#page();
        if (page === null || seen.page === undefined || this.#reduced.matches || document.hidden) {
            this.#running.clear();
            return;
        }
        this.#keepTurning();
        const now = performance.now();
        for (const [key, { options, began }] of this.#running)
            if (now - began >= Number(options.duration) + Number(options.delay ?? 0))
                this.#running.delete(key);
        this.#slideMark(seen, now);
        if (page.dataset['scroll'] !== seen.page) {
            this.#enter(page, now);
        }
        else {
            this.#play('page', page.lastElementChild, now);
            this.#moveRows(seen, now);
            this.#raiseMessages(seen, now);
        }
    }
    #page(): HTMLElement | null { return this.root.querySelector('.main-region'); }
    #mark(): HTMLElement | null { return this.root.querySelector('.rail-primary > .active'); }
    /** Where the mark is by now: it's a layer of its button, which stays where it is. */
    #markNow(): Place | undefined {
        const mark = this.#mark();
        if (mark === null)
            return undefined;
        const { x, y } = place(mark);
        return { x, y: this.#running.has('mark') ? y + new DOMMatrixReadOnly(getComputedStyle(mark, '::before').transform).m42 : y };
    }
    #rows(): HTMLElement[] { return [...this.root.querySelectorAll<HTMLElement>('[data-motion]')]; }
    #messages(): HTMLElement[] { return [...this.root.querySelectorAll<HTMLElement>('.message-row')]; }
    /** What turns or beats without end goes by one clock, so a redraw, which makes it anew, doesn't start it over. */
    #keepTurning(): void {
        for (const animation of this.root.getAnimations({ subtree: true }))
            if (animation instanceof CSSAnimation && animation.effect?.getTiming().iterations === Infinity)
                animation.startTime = 0;
    }
    /** Another page: it comes into view, and its rows one after the other. */
    #enter(page: HTMLElement, now: number): void {
        // The chat keeps its words where they are: it only comes into view.
        this.#start('page', page.lastElementChild, { frames: [{ opacity: 0 }, { opacity: 1 }], options: { duration: 180, easing: 'ease-out' }, began: now });
        const coming = this.#inView(this.#rows()).map(row => ({ row, to: place(row) }));
        for (const [at, { row, to }] of coming.entries())
            this.#start(`row ${row.dataset['motion'] ?? ''}`, row, { frames: [{ opacity: 0, transform: 'translateY(10px)' }, { opacity: 1, transform: 'none' }], options: { duration: 300, delay: Math.min(at, STAGGERED) * STEP, easing: EASE, fill: 'backwards' }, began: now, to });
    }
    #moveRows(seen: Seen, now: number): void {
        const rows = this.#rows();
        // Read in one go, before anything is moved.
        const places = rows.map(place);
        for (const [at, row] of rows.entries()) {
            const key = row.dataset['motion'] ?? '';
            const to = places[at] ?? { x: 0, y: 0 };
            const was = seen.rows.get(key);
            const running = this.#running.get(`row ${key}`);
            if (was === undefined) {
                if (this.#isNear(to))
                    this.#start(`row ${key}`, row, { frames: [{ opacity: 0, transform: 'translateY(-8px) scale(.985)' }, { opacity: 1, transform: 'none' }], options: { duration: 320, easing: EASE }, began: now, to });
            }
            else if (running !== undefined && isSame(running.to ?? to, to))
                this.#play(`row ${key}`, row, now);
            else if (!isSame(was, to) && this.#isNear(was) && this.#isNear(to))
                this.#start(`row ${key}`, row, { frames: was.seen < 1 ? [{ opacity: was.seen, transform: from(was, to) }, { opacity: 1, transform: 'none' }] : [{ transform: from(was, to) }, { transform: 'none' }], options: { duration: 440, easing: this.#spring }, began: now, to });
        }
    }
    /** A message that comes at the chat's end rises into it. Older ones that are read in, or another chat's, are just there. */
    #raiseMessages(seen: Seen, now: number): void {
        const rows = this.#messages();
        const keys = rows.map(messageKey);
        // Another chat's are none of those that were there. What waits to be sent stays below what comes, so it isn't the last.
        const last = rows.findLastIndex((row, at) => row.dataset['outboxId'] === undefined && seen.messages.has(keys[at] ?? ''));
        if (last < 0 || (last === rows.length - 1 && ![...this.#running.keys()].some(key => key.startsWith('message '))))
            return;
        // One that waited is the same message once it was sent: it goes on as it was.
        const there = new Set(keys);
        const sent = [...seen.messages].filter(([key, waited]) => waited && !there.has(key)).map(([key]) => key);
        for (const [at, row] of rows.entries()) {
            const key = `message ${keys[at] ?? ''}`;
            const isNew = seen.isToEnd && at > last && !seen.messages.has(keys[at] ?? '');
            const waited = isNew && row.classList.contains('user') ? sent.shift() : undefined;
            const rising = this.#running.get(`message ${waited ?? ''}`);
            if (waited !== undefined && rising !== undefined)
                this.#running.set(key, rising);
            if (this.#running.has(key))
                this.#play(key, row, now);
            else if (isNew && waited === undefined)
                this.#start(key, row, { frames: [{ opacity: 0, transform: row.classList.contains('user') ? 'translateY(18px) scale(.97)' : 'translateY(8px)' }, { opacity: 1, transform: 'none' }], options: { duration: 340, easing: EASE }, began: now });
        }
    }
    /** The round mark behind the page's name slides from the last one to this one. */
    #slideMark(seen: Seen, now: number): void {
        const mark = this.#mark();
        if (mark === null)
            return;
        const to = place(mark);
        const running = this.#running.get('mark');
        if (running !== undefined && isSame(running.to ?? to, to))
            this.#play('mark', mark, now);
        else if (seen.mark !== undefined && mark.offsetWidth > 0 && Math.abs(seen.mark.y - to.y) > (running === undefined ? mark.offsetHeight / 2 : NEAR))
            this.#start('mark', mark, { frames: [{ transform: from({ x: to.x, y: seen.mark.y }, to) }, { transform: 'none' }], options: { duration: 440, easing: this.#spring, pseudoElement: '::before' }, began: now, to });
    }
    #isNear({ y }: Place): boolean { return y > -200 && y < innerHeight + 200; }
    #inView(rows: readonly HTMLElement[]): HTMLElement[] {
        return rows.filter(row => { const { top, bottom } = row.getBoundingClientRect(); return bottom > 0 && top < innerHeight; });
    }
    #start(key: string, element: Element | null, motion: Motion): void {
        this.#running.set(key, motion);
        this.#play(key, element, motion.began);
    }
    /** On the element that's there now, from where the motion is by now. */
    #play(key: string, element: Element | null, now: number): void {
        const motion = this.#running.get(key);
        if (motion === undefined || element === null)
            return;
        const animation = element.animate(motion.frames, motion.options);
        animation.currentTime = now - motion.began;
        this.#playing.add(animation);
    }
}
