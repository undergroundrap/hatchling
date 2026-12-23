// A press on an answer counts only when the answer stood there for the half
// second before: whatever moved it, a draw, a resize, a scroll, or a glide to
// its new place, and whatever lay over it. Over boxes, frames and a clock of
// the test's own.
import test from 'node:test';
import assert from 'node:assert/strict';
let now = 1000, frames = [], heard = [], box = { left: 0, top: 100 }, page = [], over = [], dialogs = [], hits = 0;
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
const observers = new Set();
/** What's listened for, and by whom, until it's let go of. */
const ears = new Set();
const heardBy = where => ({ addEventListener: (name, handler, { signal, capture }) => {
        assert.equal(capture, true);
        const ear = { what: `${where} ${name}`, handler };
        ears.add(ear);
        signal.addEventListener('abort', () => { ears.delete(ear); });
    } });
const tell = (what, event) => {
    for (const ear of [...ears])
        if (ear.what === what)
            ear.handler(event);
};
const inside = ({ left, top, right, bottom }, x, y) => x >= left && x < right && y >= top && y < bottom;
globalThis.Node = FakeNode;
globalThis.document = { documentElement: 'all of it', querySelectorAll: sought => sought === 'dialog:modal' ? dialogs : page, ...heardBy('document'),
    // What's over it comes first; then the answer that's there, and what's around it.
    elementFromPoint: (x, y) => ++hits && (over.find(each => inside(each, x, y)) ?? page.flatMap(row => row.children).find(answer => inside(answer.getBoundingClientRect(), x, y)) ?? null) };
globalThis.window = heardBy('window');
/** The page isn't zoomed in on until a test does. */
globalThis.visualViewport = { offsetLeft: 0, offsetTop: 0, scale: 1, ...heardBy('view') };
globalThis.MutationObserver = class {
    constructor(look) { this.ear = { what: 'drawn', handler: look }; }
    observe(node, what) { assert.deepEqual([node, what], ['all of it', { subtree: true, childList: true, attributes: true }]); ears.add(this.ear); }
    disconnect() { ears.delete(this.ear); }
};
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
const around = new FakeElement('around'), elsewhere = new FakeElement('elsewhere');
/** A press on something else, out of the way unless it's said where. */
const pressed = (event = {}) => { tell('window pointerdown', { target: elsewhere, clientX: 500, clientY: 500, timeStamp: now, ...event }); };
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
/** Whether a press in the middle of the answer's place now, or at `y`, counts. */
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
    page = over = dialogs = [];
    Object.assign(visualViewport, { offsetLeft: 0, offsetTop: 0, scale: 1 });
    tell('document scroll');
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
    for (const moved of [() => sizes.look(), () => tell('document scroll'), () => tell('drawn'), () => tell('view scroll'), () => { }]) {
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
test('a press never goes through what lay over an answer a moment ago', t => {
    const all = { left: -900, top: -900, right: 900, bottom: 900 }, item = { left: 26, top: 106, right: 54, bottom: 134 };
    // By a press or a key, it's looked at before that's heard of by what it closes; and what goes by itself was seen as it came, and as it went.
    const ways = {
        'closed by the press before': cover => { over = [cover]; pressed(); over = []; },
        ...Object.fromEntries(['Escape', 'Enter', ' '].map(key => [`closed by the key '${key}'`, cover => { over = [cover]; tell('window keydown', { key }); over = []; }])),
        'gone by itself': cover => { over = [cover]; tell('drawn'); pass(3000); over = []; tell('drawn'); },
    };
    for (const [how, goes] of Object.entries(ways)) {
        for (const cover of [all, item]) {
            start(t);
            const row = draw('a');
            pass(1200);
            goes(cover);
            pass(120);
            assert.equal(counts(row), false, how);
            assert.equal(counts(row, 120, { detail: 0 }), true, 'a menu keeps no key from it');
            pass(500);
            assert.equal(counts(row), true, how);
        }
    }
    // It held nothing meant for the rest of the answer, and what lies over a part of it to stay holds nothing beside it.
    start(t);
    const row = draw('a');
    pass(1200);
    over = [{ ...item, right: 34 }];
    pressed();
    over = [];
    pass(100);
    assert.deepEqual([counts(row), counts(row, 120, { clientX: 72 })], [false, true]);
    pass(700);
    over = [{ ...all, left: 45 }];
    tell('drawn');
    pass(100);
    assert.equal(counts(row, 120, { clientX: 42 }), true);
});
test('a press is never the other half of one on something too small to have been seen over an answer', t => {
    start(t);
    const row = draw('a');
    pass(1200);
    pressed({ clientX: 43, clientY: 120 });
    pass(100);
    assert.deepEqual([counts(row), counts(row, 120, { clientX: 51 }), counts(row, 120, { clientX: 52 }), counts(row, 120, { detail: 0 })], [false, false, true, true]);
    // One that was held up on its way is judged by when it was made.
    assert.equal(counts(row, 120, { timeStamp: now + 420 }), true);
    pass(380);
    assert.equal(counts(row), false);
    pass(40);
    assert.equal(counts(row), true);
    // A box that's ticked further off, or a first press on the answers themselves, holds up none.
    pressed({ clientX: 40, clientY: 80 });
    assert.equal(counts(row), true);
    for (const target of [row, row.children[0]]) {
        pressed({ target, clientX: 40, clientY: 120 });
        assert.equal(counts(row), true);
    }
});
test('what lies over an answer is looked for now and then, where it stands on each frame, and no key that does nothing by itself asks for either', t => {
    start(t);
    const row = draw('a'), each = 12;
    pass(1200);
    hits = 0;
    for (const key of ['a', 'Tab', 'ArrowDown', 'Backspace'])
        tell('window keydown', { key });
    assert.deepEqual([hits, frames], [0, []]);
    for (const key of ['Enter', ' ', 'Escape']) {
        hits = 0;
        tell('window keydown', { key });
        assert.equal(hits, each, key);
        pass(1200);
    }
    hits = 0;
    tell('drawn');
    for (let step = 0; step < 50; step++) {
        box = { left: 0, top: box.top + 10 };
        pass(20);
    }
    assert.equal(hits, 10 * each, 'ten times in a second');
    pass(1200);
    // There for no more than a frame between two of those, a place is still one.
    tell('drawn');
    pass(40);
    box = { left: 0, top: box.top - 10 };
    pass(20);
    box = { left: 0, top: box.top + 10 };
    pass(20);
    assert.equal(counts(row, box.top + 38), false);
    pass(700);
    assert.equal(counts(row, box.top + 38), true);
    // What lies there to stay isn't gone in between: it's looked at until nothing has changed for the half second.
    over = [{ left: 0, top: box.top, right: 30, bottom: box.top + 40 }];
    tell('drawn');
    pass(700);
    assert.deepEqual(frames, []);
    over = [];
});
test('an answer behind a dialog takes no press or key meant for that', t => {
    start(t);
    const row = draw('a');
    pass(1200);
    dialogs = [{ contains: () => false }];
    tell('drawn');
    pass(1200);
    dialogs = [];
    tell('drawn');
    pass(100);
    assert.deepEqual([counts(row), counts(row, 120, { detail: 0 })], [false, false]);
    pass(500);
    assert.deepEqual([counts(row), counts(row, 120, { detail: 0 })], [true, true]);
    // Its own dialog keeps nothing from it.
    dialogs = [{ contains: node => node === row }];
    tell('drawn');
    pass(100);
    assert.equal(counts(row), true);
});
test('zoomed in on, an answer stands where it is on the screen', t => {
    start(t);
    const row = draw('a');
    pass(1200);
    Object.assign(visualViewport, { offsetLeft: 10, offsetTop: 90, scale: 2 });
    tell('view resize');
    pass(700);
    assert.equal(counts(row), true);
    // Panned: nothing on the page moved, and another place of it is under the finger.
    visualViewport.offsetTop = 110;
    assert.equal(counts(row, 115), false);
    tell('view scroll');
    pass(600);
    assert.equal(counts(row, 115), true);
    // What's over it is looked for where that is on the page.
    over = [{ left: 0, top: 130, right: 80, bottom: 140 }];
    pressed();
    over = [];
    pass(100);
    assert.equal(counts(row, 135), false);
    // How far one press is from another is told on the screen too.
    pass(700);
    pressed({ clientX: 36, clientY: 115 });
    assert.deepEqual([counts(row, 115), counts(row, 115, { clientX: 41 })], [false, true]);
});
test('what left the page is let go of, and nothing is listened for once all has', t => {
    start(t);
    const row = draw('a');
    pass(100);
    assert.equal(observers.size, 1);
    const all = ['document scroll', 'drawn', 'view resize', 'view scroll', 'window keydown', 'window pointerdown'], listened = () => [...ears].map(ear => ear.what).sort();
    assert.deepEqual(listened(), all);
    const next = draw('b');
    pass(100);
    assert.deepEqual([observers.size, listened()], [1, all], 'one ear for all of them');
    next.isConnected = false;
    page = [];
    tell('drawn');
    pass(40);
    assert.deepEqual([observers.size, listened(), frames], [0, [], []]);
    // Another is listened for again.
    draw('c');
    assert.deepEqual(listened(), all);
});
test('a key that\'s held down since before gives no answer', t => {
    start(t);
    const row = draw('a');
    const isDropped = (key, repeat) => { let dropped = false; row.listeners.get('keydown')({ key, repeat, preventDefault() { dropped = true; } }); return dropped; };
    assert.deepEqual([isDropped('Enter', false), isDropped('Enter', true), isDropped(' ', true), isDropped('Tab', true)], [false, true, true, false]);
});
