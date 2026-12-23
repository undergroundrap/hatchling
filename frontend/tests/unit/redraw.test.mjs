// What a redraw of the page keeps of what was scrolled, and what it costs: a
// long chat has a box that scrolls for each block of code (#521).
import test from 'node:test';
import assert from 'node:assert/strict';
class Element {
}
globalThis.HTMLElement = globalThis.HTMLInputElement = globalThis.HTMLTextAreaElement = Element;
globalThis.document = { activeElement: null };
const { replacePreservingFocus } = await import('../../dist/app/components/dom.js');
/** A box that scrolls, which counts what's asked of it. */
class Box {
    asked = { read: 0, set: 0 };
    #at;
    constructor(key, top = 0, left = 0, { height = 0, seen = 0, keepsEnd = false } = {}) {
        this.dataset = keepsEnd ? { scroll: key, keepsEnd: '' } : { scroll: key };
        this.#at = { top, left };
        this.scrollHeight = height;
        this.clientHeight = seen;
    }
    get scrollTop() { this.asked.read++; return this.#at.top; }
    set scrollTop(top) { this.asked.set++; this.#at.top = top; }
    get scrollLeft() { this.asked.read++; return this.#at.left; }
    set scrollLeft(left) { this.asked.set++; this.#at.left = left; }
    contains() { return false; }
}
/** A page of `boxes`, which becomes one of `next`, and how often it was searched. */
function page(boxes) {
    const root = { searched: 0, boxes, contains: () => false, querySelectorAll() { this.searched++; return this.boxes; }, replaceChildren(content) { this.boxes = content.boxes; } };
    return { root, redraw: next => replacePreservingFocus(root, { boxes: next, contains: () => false }) };
}
test('what was scrolled is where it was, by its key, and nothing else is touched', () => {
    const { redraw } = page([new Box('chat', 700), new Box('code-1', 0, 55), new Box('code-2'), new Box('gone', 9)]);
    const next = [new Box('code-2'), new Box('chat'), new Box('chat'), new Box('new'), new Box('code-1')];
    redraw(next);
    assert.deepEqual(next.map(box => box.asked.set), [0, 2, 0, 0, 2], 'the first by a key alone');
    assert.deepEqual([next[1].scrollTop, next[4].scrollLeft], [700, 55]);
});
test('what asks for it and was left at its end is there again, however long it is now; elsewhere it stays where the owner left it (#1424)', () => {
    const again = (top, keepsEnd, now = { height: 515, seen: 120 }) => {
        const next = new Box('dock', 0, 0, { ...now, keepsEnd });
        page([new Box('dock', top, 0, { height: 466, seen: 166, keepsEnd })]).redraw([next]);
        return next.scrollTop;
    };
    // The browser takes it as far as it goes: here, as asked.
    assert.deepEqual([again(300, true), again(296, true)], [515, 515], 'a little off counts');
    assert.deepEqual([again(295, true), again(60, true)], [295, 60]);
    assert.equal(again(300, false), 300, 'nothing else that scrolls does so');
    // With all of it in sight nobody took it to its end.
    const next = new Box('dock', 0, 0, { height: 515, seen: 120, keepsEnd: true });
    page([new Box('dock', 0, 0, { height: 100, seen: 166, keepsEnd: true })]).redraw([next]);
    assert.equal(next.scrollTop, 0);
});
test('a page of thousands is searched twice, and once when nothing was scrolled', () => {
    const many = (top = 0) => Array.from({ length: 4000 }, (_, at) => new Box(`code-${at}`, at === 3999 ? top : 0));
    for (const [top, searched] of [[0, 1], [40, 2]]) {
        const { root, redraw } = page(many(top));
        const next = many();
        redraw(next);
        assert.equal(root.searched, searched);
        assert.equal(next.reduce((all, box) => all + box.asked.set, 0), top === 0 ? 0 : 2);
        assert.equal(next.reduce((all, box) => all + box.asked.read, 0), 0, 'the new ones are never measured');
        assert.equal(next[3999].scrollTop, top);
    }
});
