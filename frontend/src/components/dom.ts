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
export function replacePreservingFocus(root: HTMLElement, ...content: HTMLElement[]): void {
    const active = document.activeElement;
    const isMoved = content.some(node => node.contains(active));
    const activeId = active instanceof HTMLElement && (isMoved || root.contains(active)) ? active.id : '';
    // A control that goes as it's used names those to go on from: the first that's there.
    const next = active instanceof HTMLElement ? (active.dataset['focusNext'] ?? '').split(' ') : [];
    const selection = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? [active.selectionStart, active.selectionEnd] : null;
    // A page and what's in it may share a key: they're told apart by which comes first.
    const keyed = (key: string | undefined): HTMLElement[] => [...root.querySelectorAll<HTMLElement>('[data-scroll]')].filter(element => element.dataset['scroll'] === key);
    const scrolls = [...root.querySelectorAll<HTMLElement>('[data-scroll]')].map((element) => ({ key: element.dataset['scroll'], place: keyed(element.dataset['scroll']).indexOf(element), top: element.scrollTop, left: element.scrollLeft }));
    root.replaceChildren(...content);
    for (const saved of scrolls) {
        const target = keyed(saved.key)[saved.place];
        if (target) {
            target.scrollTop = saved.top;
            target.scrollLeft = saved.left;
        }
    }
    if (activeId) {
        // One that's out of reach doesn't take it.
        const target = [activeId, ...next].map(id => id === '' ? null : document.getElementById(id)).find((found) => {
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
export function valueOf(form: HTMLFormElement, name: string): string {
    const value = new FormData(form).get(name);
    return typeof value === 'string' ? value : '';
}
