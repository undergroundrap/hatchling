/**
 * Answers that count only for what they were pressed for.
 *
 * A press takes a moment to get here. Meanwhile a card can come, go, change,
 * or be moved by what's around it, or what lay over it goes, and an answer
 * stands where something else, or another answer, stood a moment ago. One rule
 * holds for all of that: a press counts when the answer under it could be
 * pressed right there for the half second before. By the keyboard, which has
 * no place on the page, it counts when the answer was there for that long,
 * wherever it stood, and behind no dialog. And a press right where one on
 * something else was a moment ago is the other half of that one. Nothing is
 * said of a press that doesn't count, and the answers aren't drawn off for it.
 *
 * What the page isn't told of isn't known here: a list or a menu that the
 * browser itself draws over the page, or another window.
 */
const SETTLE_MS = 500;
/** The most there is between two points of an answer that are looked at for what lies over it, and how far in the first is. */
const STEP = 24, EDGE = 4;
/** How long what lies over them is taken for what it was while frames go by. Looking for it takes a phone long; where they stand is looked at on each. */
const COVER_MS = 100;
/** How near to a press on something else one on an answer still is its other half. */
const NEAR = 8;
/** The keys that press or close something by themselves. What another one does is seen when it changes the page. */
const PRESSING: ReadonlySet<string> = new Set(['Enter', ' ', 'Escape']);
type Point = readonly [
    x: number,
    y: number
];
/** A place on the screen, not on the page: what's zoomed in on moves there, and nothing on the page does. */
interface Box {
    readonly left: number;
    readonly top: number;
    readonly right: number;
    readonly bottom: number;
}
/** Where an answer stood from when: `null` until it was first looked at, and while a dialog kept it from any use. */
interface Place {
    readonly from: number;
    readonly box: Box | null;
    /** Those of its points where something else was, by their number. */
    readonly covered: readonly number[];
}
const stood = new WeakMap<Element, Place[]>();
/** Those on the page, each with what tells of a change around it once it's there. */
const watched = new Map<HTMLElement, ResizeObserver | null>();
/** The part of the page that's on the screen, and how much larger it is there. */
const view = (): Pick<VisualViewport, 'offsetLeft' | 'offsetTop' | 'scale'> => globalThis.visualViewport ?? { offsetLeft: 0, offsetTop: 0, scale: 1 };
/** Where on the screen `x`, `y` on the page is. */
function onScreen(x: number, y: number): Point {
    const { offsetLeft, offsetTop, scale } = view();
    return [(x - offsetLeft) * scale, (y - offsetTop) * scale];
}
/** Points all over `box`, on the screen. */
function pointsOf({ left, top, right, bottom }: Box): Point[] {
    const along = (from: number, to: number): number[] => {
        const steps = Math.max(1, Math.ceil((to - from - 2 * EDGE) / STEP));
        return Array.from({ length: steps + 1 }, (_, step) => from + EDGE + (to - from - 2 * EDGE) * step / steps);
    };
    return along(top, bottom).flatMap(y => along(left, right).map((x): Point => [x, y]));
}
/** Whether a press on the screen at `x`, `y` would be one on `answer` now. */
function isReached(answer: Element, x: number, y: number): boolean {
    const { offsetLeft, offsetTop, scale } = view();
    return answer.contains(document.elementFromPoint(x / scale + offsetLeft, y / scale + offsetTop));
}
/** Notes where each of `answers` stands now, and what's over it, or was when that was last looked for: whether that's another place than before. */
function look(answers: HTMLElement, isWhole = true): boolean {
    let isMoved = false;
    const isShut = [...document.querySelectorAll('dialog:modal')].some(dialog => !dialog.contains(answers));
    for (const answer of answers.children) {
        const places = stood.get(answer), last = places?.at(-1);
        if (places === undefined)
            continue;
        const on = answer.getBoundingClientRect(), [left, top] = onScreen(on.left, on.top), [right, bottom] = onScreen(on.right, on.bottom);
        const box = isShut ? null : { left, top, right, bottom };
        const covered = box === null ? [] : isWhole ? pointsOf(box).flatMap(([x, y], place) => isReached(answer, x, y) ? [] : [place]) : last?.covered ?? [];
        if (last?.box && box ? Math.max(Math.abs(last.box.left - left), Math.abs(last.box.top - top), Math.abs(last.box.right - right), Math.abs(last.box.bottom - bottom)) < 1 && String(last.covered) === String(covered) : last?.box === box)
            continue;
        const now = performance.now();
        places.push({ from: now, box, covered });
        // Long gone, but for a press that was held up on its way here.
        while ((places[1]?.from ?? now) < now - 20 * SETTLE_MS)
            places.shift();
        isMoved = true;
    }
    return isMoved;
}
/** Until when each frame is looked at, whether the next one is asked for, and which one last looked for what lies over them. */
let until = 0, isAsked = false, whole = 0;
/** The last press on something else than an answer. */
let elsewhere: {
    readonly at: number;
    readonly point: Point;
} | null = null;
/** Looks from now on until they've stood still for the half second: they glide to a new place. */
function lookOn(): void {
    until = performance.now() + SETTLE_MS;
    if (isAsked)
        return;
    isAsked = true;
    requestAnimationFrame(lookOnce);
}
/** Looks before what's pressed is heard of by what it closes, and from then on. */
function lookNow(event: PointerEvent | KeyboardEvent): void {
    if ('key' in event) {
        if (!PRESSING.has(event.key))
            return;
    }
    else if (![...watched.keys()].some(answers => event.target instanceof Node && answers.contains(event.target)))
        elsewhere = { at: event.timeStamp, point: onScreen(event.clientX, event.clientY) };
    for (const answers of watched.keys())
        look(answers);
    lookOn();
}
function lookOnce(): void {
    isAsked = false;
    const now = performance.now(), isWhole = now - whole >= COVER_MS;
    let isMoved = false;
    if (isWhole)
        whole = now;
    for (const [answers, sizes] of watched) {
        if (!answers.isConnected) {
            sizes?.disconnect();
            watched.delete(answers);
            continue;
        }
        if (sizes === null) {
            // Whatever is moved by what's beside it has something around it that's another size, or is scrolled.
            const around = new ResizeObserver(lookOn);
            for (let node: Element | null = answers; node !== null; node = node.parentElement)
                around.observe(node);
            watched.set(answers, around);
        }
        isMoved = look(answers, isWhole) || isMoved;
    }
    if (watched.size === 0) {
        stopListening?.();
        stopListening = null;
        return;
    }
    if (isMoved)
        until = now + SETTLE_MS;
    if (now < until) {
        isAsked = true;
        requestAnimationFrame(lookOnce);
    }
}
/** While there are answers on the page, what tells that something may lie over them, or go, or that they moved. */
let stopListening: (() => void) | null = null;
function listen(): () => void {
    const ear = new AbortController(), on = { capture: true, passive: true, signal: ear.signal };
    document.addEventListener('scroll', lookOn, on);
    window.addEventListener('pointerdown', lookNow, on);
    window.addEventListener('keydown', lookNow, on);
    for (const name of ['scroll', 'resize'])
        globalThis.visualViewport?.addEventListener(name, lookOn, on);
    const drawn = new MutationObserver(lookOn);
    drawn.observe(document.documentElement, { subtree: true, childList: true, attributes: true });
    return () => {
        ear.abort();
        drawn.disconnect();
    };
}
function watch(answers: HTMLElement): void {
    // There's nowhere to stand without a layout.
    if (typeof ResizeObserver !== 'function')
        return;
    stopListening ??= listen();
    watched.set(answers, null);
    lookOn();
}
/** Whether `event` was meant for `answer`, which stood in `places`. */
function isMeant(answer: Element, places: readonly Place[], event: MouseEvent): boolean {
    const start = event.timeStamp - SETTLE_MS, [x, y] = onScreen(event.clientX, event.clientY);
    // What was pressed there may have been smaller than what's seen between two points.
    if (event.detail !== 0 && elsewhere && event.timeStamp - elsewhere.at < SETTLE_MS && Math.hypot(x - elsewhere.point[0], y - elsewhere.point[1]) <= NEAR)
        return false;
    return places.every(({ box, covered }, index) => {
        if ((places[index + 1]?.from ?? Infinity) <= start)
            return true;
        // A key's click has no place.
        if (box === null || event.detail === 0)
            return box !== null;
        if (x <= box.left - 1 || x >= box.right + 1 || y <= box.top - 1 || y >= box.bottom + 1)
            return false;
        // What lies over a part of it all along, and still does, took nothing meant for the rest.
        const points = pointsOf(box);
        return !covered.some(place => {
            const point = points[place];
            return point !== undefined && Math.abs(point[0] - x) <= STEP && Math.abs(point[1] - y) <= STEP && isReached(answer, ...point);
        });
    });
}
/**
 * Takes no press on the buttons in `answers` that wasn't meant for them, nor
 * one by a key that's held down since before. `what` is what they answer, to
 * the revision: drawn again for the same, they're as they were.
 */
export function onlyWhenMeant(answers: HTMLElement, what: string): void {
    const name = (answer: Element): string => answer.id || (answer.textContent ?? '');
    const before = [...document.querySelectorAll<HTMLElement>('[data-answers]')].find(each => each.dataset['answers'] === what);
    if (before)
        look(before);
    const were = new Map([...before?.children ?? []].map(answer => [name(answer), stood.get(answer)]));
    const now = performance.now();
    for (const answer of answers.children)
        stood.set(answer, were.get(name(answer)) ?? [{ from: now, box: null, covered: [] }]);
    answers.dataset['answers'] = what;
    answers.addEventListener('click', event => {
        const pressed = [...answers.children].find(answer => event.target instanceof Node && answer.contains(event.target));
        const places = pressed && stood.get(pressed);
        // Moved just now, perhaps, and not looked at since.
        look(answers);
        if (places && !isMeant(pressed, places, event)) {
            event.preventDefault();
            event.stopPropagation();
        }
    }, { capture: true });
    answers.addEventListener('keydown', event => {
        if (event.repeat && (event.key === 'Enter' || event.key === ' '))
            event.preventDefault();
    });
    watch(answers);
}
