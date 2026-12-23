// A press on an answer counts only when the answer stood there for the half
// second before: whatever moved it, a draw, a resize, a scroll, or a glide to
// its new place. Over boxes, frames and a clock of the test's own.
import test from 'node:test';
import assert from 'node:assert/strict';
let now = 1000, frames = [], heard = [], box = { left: 0, top: 100 }, page = [];
class FakeNode {
}
class FakeElement extends FakeNode {
    dataset = {};
    listeners = new Map();
    isConnected = true;
    parentElement = null;
    children = [];
    constructor(id = '') { super(); this.id = id; this.textContent = id; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    contains(node) { return node === this || this.children.includes(node); }
    getBoundingClientRect() { return { ...box, right: box.left + 80, bottom: box.top + 40 }; }
}
const scrolled = [];
const observers = new Set();
globalThis.Node = FakeNode;
globalThis.document = { querySelectorAll: () => page, addEventListener: (name, handler) => {
        if (name === 'scroll')
            scrolled.push(handler);
    } };
globalThis.requestAnimationFrame = look => { frames.push(look); };
globalThis.ResizeObserver = class {
    constructor(look) { this.look = look; this.nodes = []; observers.add(this); }
    observe(node) { this.nodes.push(node); }
    disconnect() { observers.delete(this); }
};
const { onlyWhenMeant } = await import('../../dist/app/components/settled.js');
/** Frames go by for `time`, one each 20 ms, as many as are asked for. */
function pass(time) {
    for (const end = now + time; now < end;) {
        now += 20;
        for (const look of frames.splice(0))
            look(now);
    }
}
const around = new FakeElement('around');
/** A row with one answer to `what`, drawn in place of what was on the page. */
function draw(what, id = 'yes') {
    const row = new FakeElement(), answer = new FakeElement(id);
    row.children = [answer];
    row.parentElement = around;
    onlyWhenMeant(row, what);
    for (const old of page)
        old.isConnected = false;
    page = [row];
    return row;
}
/** Whether a press in the middle of the answer's place now, or at \`y\`, counts. */
function counts(row, y = box.top + 20, event = {}) {
    heard = [];
    row.listeners.get('click')({ target: row.children[0], detail: 1, clientX: box.left + 40, clientY: y, timeStamp: now, preventDefault: () => heard.push('prevented'), stopPropagation: () => heard.push('stopped'), ...event });
    return heard.length === 0;
}
const start = t => {
    t.mock.method(performance, 'now', () => now);
    box = { left: 0, top: 100 };
    for (const old of page)
        old.isConnected = false;
    page = [];
    scrolled[0]?.();
    pass(2000);
};
test('an answer counts once it has stood there for half a second, and from then on', t => {
    start(t);
    const row = draw('a');
    assert.equal(counts(row), false);
    assert.deepEqual(heard, ['prevented', 'stopped']);
    pass(480);
    assert.equal(counts(row), false);
    pass(40);
    assert.equal(counts(row), true);
    assert.equal(counts(row, 160), false, 'beside it');
    pass(9000);
    assert.equal(counts(row), true);
    // One that was held up on its way is judged by when it was made.
    assert.equal(counts(row, 120, { timeStamp: now - 9300 }), false);
});
test('drawn again for the same, an answer is as it was; for another, or another answer, it isn\'t', t => {
    start(t);
    draw('a');
    pass(600);
    let row = draw('a');
    assert.equal(counts(row), true);
    row = draw('b');
    pass(60);
    assert.equal(counts(row), false);
    assert.equal(counts(row, 120, { detail: 0 }), false, 'nor by the keyboard');
    pass(600);
    row = draw('b', 'another');
    assert.equal(counts(row), false);
    // Gone for a while, it's one that comes.
    page[0].isConnected = false;
    page = [];
    pass(3000);
    row = draw('b', 'another');
    pass(60);
    assert.equal(counts(row), false);
});
test('whatever moves an answer, a press counts only where it stood all the while', t => {
    start(t);
    const row = draw('a');
    pass(1200);
    assert.deepEqual(frames, [], 'nothing is looked at while nothing happens');
    const [sizes] = observers;
    assert.deepEqual(sizes.nodes, [row, around]);
    for (const moved of [() => sizes.look(), () => scrolled[0](), () => { }]) {
        box = { left: 0, top: box.top + 10 };
        moved();
        pass(100);
        assert.equal(counts(row, box.top + 38), false, 'where it wasn\'t');
        assert.equal(counts(row, box.top + 20), true, 'where it was before and is now');
        assert.equal(counts(row, box.top + 38, { detail: 0 }), true, 'a key has no place');
        pass(600);
        assert.equal(counts(row, box.top + 38), true);
        pass(1200);
    }
    // It glides there: each place on the way is one, and it's looked at until it stands still, however long.
    sizes.look();
    for (let step = 0; step < 40; step++) {
        box = { left: 0, top: box.top + 10 };
        pass(20);
    }
    assert.equal(counts(row, box.top + 38), false);
    pass(480);
    assert.equal(counts(row, box.top + 38), false);
    pass(60);
    assert.equal(counts(row, box.top + 38), true);
    // The first press on it once it has stood there counts, with none before that would have shown where it was.
    const moves = { 'at once': 1, 'in a glide': 40 };
    for (const [how, steps] of Object.entries(moves)) {
        pass(1200);
        sizes.look();
        for (let step = 0; step < steps; step++) {
            box = { left: 0, top: box.top + 10 };
            pass(20);
        }
        box = { left: 0, top: box.top + 50 };
        if (steps === 1)
            sizes.look();
        pass(560);
        assert.equal(counts(row, box.top + 38), true, how);
    }
});
test('what left the page is let go of', t => {
    start(t);
    const row = draw('a');
    pass(100);
    assert.equal(observers.size, 1);
    row.isConnected = false;
    page = [];
    scrolled[0]();
    pass(40);
    assert.equal(observers.size, 0);
    assert.equal(scrolled.length, 1, 'one ear for all of them');
});
test('a key that\'s held down since before gives no answer', t => {
    start(t);
    const row = draw('a');
    const isDropped = (key, repeat) => { let dropped = false; row.listeners.get('keydown')({ key, repeat, preventDefault() { dropped = true; } }); return dropped; };
    assert.deepEqual([isDropped('Enter', false), isDropped('Enter', true), isDropped(' ', true), isDropped('Tab', true)], [false, true, true, false]);
});
