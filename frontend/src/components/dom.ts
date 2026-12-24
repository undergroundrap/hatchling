export type Child = Node | string | number | null | undefined | false;
export type Attributes = Record<string, string | number | boolean | null | undefined>;
/** Safe DOM construction. Strings are always text nodes, never HTML. */
export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attributes: Attributes = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
    const node = document.createElement(tag);
    for (const [key, value] of Object.entries(attributes)) {
        if (typeof value === 'boolean' && (key.startsWith('aria-') || key.startsWith('data-'))) {
            node.setAttribute(key, String(value));
            continue;
        }
        if (value === false || value === null || value === undefined)
            continue;
        node.setAttribute(key === 'className' ? 'class' : key, value === true ? '' : String(value));
    }
    for (const child of children)
        if (child !== null && child !== undefined && child !== false)
            node.append(child instanceof Node ? child : document.createTextNode(String(child)));
    return node;
}
/** Whether one lies over the other, as they're laid out now. */
export function overlap(one: Element, other: Element): boolean {
    const [a, b] = [one.getBoundingClientRect(), other.getBoundingClientRect()];
    return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}
/** Lets the keyboard have `region`, which scrolls, when nothing in it can: it couldn't be scrolled without. */
export function scrolledByKeyboard(region: HTMLElement): boolean {
    const alone = region.querySelector('button, a[href], input, select, textarea, summary, [tabindex="0"]') === null;
    if (alone)
        region.setAttribute('tabindex', '0');
    return alone;
}
/** What a place on the page is known by, when it's drawn again. */
const KEYS = ['id', 'data-message-id', 'data-artifact', 'data-goal'];
/** Those like `node` in the nearest place around it that's known by a key, or in `root`. */
function alike(root: HTMLElement, place: Element | null, node: HTMLElement): HTMLElement[] {
    const said = (each: HTMLElement): string => each.getAttribute('aria-label') ?? each.textContent ?? '';
    return [...(place ?? root).querySelectorAll<HTMLElement>(node.localName)].filter(each => said(each) === said(node));
}
/** Finds `active`, which has no id, once `root` is drawn again: by its place and its name, among as many as there were. */
function placeIn(root: HTMLElement, active: HTMLElement): () => HTMLElement | null {
    const place = active.parentElement?.closest(KEYS.map(key => `[${key}]`).join()) ?? null;
    const known = place !== null && place !== root && root.contains(place) ? place : null;
    const key = KEYS.find(each => known?.hasAttribute(each)) ?? '';
    const were = alike(root, known, active);
    return () => {
        const now = known === null ? null : [...root.querySelectorAll(`[${key}]`)].find(each => each.getAttribute(key) === known.getAttribute(key));
        // Another number of them: which of those is the one can't be told, and a key pressed next would use it.
        const are = now === undefined ? [] : alike(root, now, active);
        return are.length === were.length ? are[were.indexOf(active)] ?? null : null;
    };
}
/** Finds `active` once `root` is drawn again, by its id, or the key it's known by itself, or its place. */
export function findAgain(root: HTMLElement, active: HTMLElement): () => HTMLElement | null {
    if (active.id !== '')
        return () => document.getElementById(active.id);
    const key = KEYS.find(each => active.hasAttribute(each));
    if (key === undefined)
        return placeIn(root, active);
    const known = active.getAttribute(key);
    return () => [...root.querySelectorAll<HTMLElement>(`[${key}]`)].find(each => each.getAttribute(key) === known) ?? null;
}
/** What in `root` keeps its place through a redraw, by its key. */
function scrolledIn(root: HTMLElement): HTMLElement[] {
    return [...root.querySelectorAll<HTMLElement>('[data-scroll]')];
}
/** How much of `region` there still is under what's in sight. */
function below(region: HTMLElement): number { return region.scrollHeight - region.scrollTop - region.clientHeight; }
/** Whether `region`, scrolled, stands at its end. One that has it all in sight doesn't: nobody took it there. */
export function isAtEnd(region: HTMLElement): boolean { return region.scrollTop > 0 && below(region) <= 4; }
/** How each region that keeps its end was last seen: whether it was left there, and with how much of it in sight. */
const seen = new WeakMap<HTMLElement, {
    readonly isEnded: boolean;
    readonly room: number;
}>();
/** Looks at `region`, and says whether the owner left it at its end. With other room than it had, it may stand elsewhere by that alone: it's as it was left before. */
export function wasLeftAtEnd(region: HTMLElement): boolean {
    const last = seen.get(region), room = region.clientHeight;
    const isEnded = last === undefined || last.room === room ? isAtEnd(region) : last.isEnded;
    seen.set(region, { isEnded, room });
    return isEnded;
}
/** Whether something is typed in it. */
function isTextField(element: HTMLElement | null): boolean { return element instanceof HTMLTextAreaElement || element instanceof HTMLInputElement; }
/** Whether going there would bring up a phone's keyboard, over what the owner was reading. A narrow window with a keyboard of its own is none. */
export function opensKeyboard(element: HTMLElement | null): boolean {
    return isTextField(element) && matchMedia('(pointer: coarse)').matches;
}
/** What a control names to go on from: by its id, or, for one that has another or none, by the name it goes by for that. */
function named(name: string): HTMLElement | null {
    return name === '' ? null : document.getElementById(name) ?? document.querySelector<HTMLElement>(`[data-focus-name="${name}"]`);
}
/** Gives the keyboard, if `leaving` has it, to the first that's there of those it names to go on from. */
export function handKeyboardOn(leaving: HTMLElement): void {
    if (document.activeElement !== leaving)
        return;
    for (const id of (leaving.dataset['focusNext'] ?? '').split(' ')) {
        const next = named(id);
        next?.focus({ preventScroll: true });
        if (next !== null && document.activeElement === next)
            return;
    }
}
export function replacePreservingFocus(root: HTMLElement, ...content: HTMLElement[]): void {
    const active = document.activeElement;
    const isMoved = content.some(node => node.contains(active));
    const held = active instanceof HTMLElement && active !== root && (isMoved || root.contains(active)) ? active : null;
    const find = held === null ? null : isMoved ? () => held : findAgain(root, held);
    // A control that goes as it's used names those to go on from: the first that's there.
    const next = active instanceof HTMLElement ? (active.dataset['focusNext'] ?? '').split(' ') : [];
    const selection = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? [active.selectionStart, active.selectionEnd] : null;
    // Read in one go, and only what was scrolled is put back: a long chat has a box for each block of code.
    const scrolls = scrolledIn(root).map((element) => ({ key: element.dataset['scroll'], top: element.scrollTop, left: element.scrollLeft, atEnd: 'keepsEnd' in element.dataset && wasLeftAtEnd(element) })).filter(({ top, left }) => top !== 0 || left !== 0);
    root.replaceChildren(...content);
    // The first of each key, as they come.
    const targets = scrolls.length === 0 ? null : new Map(scrolledIn(root).reverse().map((element) => [element.dataset['scroll'], element]));
    for (const saved of scrolls) {
        const target = targets?.get(saved.key);
        if (target) {
            // One that asks to be kept at its end is there again, however much longer or shorter it is now.
            target.scrollTop = saved.atEnd ? target.scrollHeight : saved.top;
            target.scrollLeft = saved.left;
        }
    }
    if (find !== null) {
        // One that's out of reach doesn't take it.
        const goOn = next.map(named);
        const target = [find(), ...(isTextField(held) ? goOn : goOn.filter(found => !opensKeyboard(found)))].find((found) => {
            found?.focus({ preventScroll: true });
            return found !== null && document.activeElement === found;
        });
        if (selection && (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) && target.type !== 'number') {
            try {
                target.setSelectionRange(selection[0] ?? 0, selection[1] ?? 0);
            }
            catch { /* Some native input types do not expose a text selection. */ }
        }
    }
}
/** Puts `text` in `input`, which may have more before what's there: the caret, or what's selected, stays by the letters it's at. */
export function growBefore(input: HTMLTextAreaElement, text: string): void {
    const added = text.endsWith(input.value) ? text.length - input.value.length : text.length;
    const { selectionStart, selectionEnd, selectionDirection } = input;
    input.value = text;
    input.setSelectionRange(selectionStart + added, selectionEnd + added, selectionDirection);
}
export function valueOf(form: HTMLFormElement, name: string): string {
    const value = new FormData(form).get(name);
    return typeof value === 'string' ? value : '';
}
