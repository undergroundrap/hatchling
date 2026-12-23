/**
 * Answers that count only for what they were pressed for.
 *
 * A press takes a moment to get here. Meanwhile a card can come, go, change,
 * or be moved by what's around it, and an answer stands where something else,
 * or another answer, stood a moment ago. One rule holds for all of that: a
 * press counts when the answer under it stood there for the half second
 * before. By the keyboard, which has no place on the page, it counts when the
 * answer was there for that long, wherever it stood. Nothing is said of a
 * press that doesn't count, and the answers aren't drawn off for it.
 */
const SETTLE_MS = 500;
interface Box {
    readonly left: number;
    readonly top: number;
    readonly right: number;
    readonly bottom: number;
}
/** Since when an answer is there, and each place it stood in from when, `null` until it was first looked at. */
interface Stood {
    readonly since: number;
    readonly places: {
        readonly from: number;
        readonly box: Box | null;
    }[];
}
const stood = new WeakMap<Element, Stood>();
/** Those on the page, each with what tells of a change around it once it's there. */
const watched = new Map<HTMLElement, ResizeObserver | null>();
/** Notes where each of `answers` stands now: whether one of them moved. */
function look(answers: HTMLElement): boolean {
    let isMoved = false;
    for (const answer of answers.children) {
        const places = stood.get(answer)?.places, last = places?.at(-1)?.box;
        const { left, top, right, bottom } = answer.getBoundingClientRect();
        if (places === undefined || (last && Math.max(Math.abs(last.left - left), Math.abs(last.top - top), Math.abs(last.right - right), Math.abs(last.bottom - bottom)) < 1))
            continue;
        const now = performance.now();
        places.push({ from: now, box: { left, top, right, bottom } });
        // Long gone, but for a press that was held up on its way here.
        while ((places[1]?.from ?? now) < now - 20 * SETTLE_MS)
            places.shift();
        isMoved = true;
    }
    return isMoved;
}
/** Until when each frame is looked at, and whether the next one is asked for. */
let until = 0, isAsked = false;
/** Looks from now on until they've stood still for the half second: they glide to a new place. */
function lookOn(): void {
    until = performance.now() + SETTLE_MS;
    if (isAsked)
        return;
    isAsked = true;
    requestAnimationFrame(lookOnce);
}
function lookOnce(): void {
    isAsked = false;
    const now = performance.now();
    let isMoved = false;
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
        isMoved = look(answers) || isMoved;
    }
    if (isMoved)
        until = now + SETTLE_MS;
    if (watched.size > 0 && now < until) {
        isAsked = true;
        requestAnimationFrame(lookOnce);
    }
}
let isListening = false;
function watch(answers: HTMLElement): void {
    // There's nowhere to stand without a layout.
    if (typeof ResizeObserver !== 'function')
        return;
    if (!isListening)
        document.addEventListener('scroll', lookOn, { capture: true, passive: true });
    isListening = true;
    watched.set(answers, null);
    lookOn();
}
/** Whether `event` was meant for the answer that `at` tells of. */
function isMeant(at: Stood, event: MouseEvent): boolean {
    const start = event.timeStamp - SETTLE_MS;
    if (at.since > start)
        return false;
    // A key's click has no place.
    if (event.detail === 0)
        return true;
    const { clientX: x, clientY: y } = event;
    return at.places.every(({ box }, index) => (at.places[index + 1]?.from ?? Infinity) <= start || (box !== null && x > box.left - 1 && x < box.right + 1 && y > box.top - 1 && y < box.bottom + 1));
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
        stood.set(answer, were.get(name(answer)) ?? { since: now, places: [{ from: now, box: null }] });
    answers.dataset['answers'] = what;
    answers.addEventListener('click', event => {
        const pressed = [...answers.children].find(answer => event.target instanceof Node && answer.contains(event.target));
        const at = pressed && stood.get(pressed);
        // Moved just now, perhaps, and not looked at since.
        look(answers);
        if (at && !isMeant(at, event)) {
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
