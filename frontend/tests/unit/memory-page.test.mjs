// The live Memory page says only what it read (#835): what's kept, once
// listed; that it couldn't read, with a way to try again, never "nothing
// kept"; and a mode's words only once the broker has said which. Over a
// minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    focus() { }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { } }); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { renderMemory } = await import('../../dist/app/features/memory/memory.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const buttonNamed = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
const ENTRY = { id: 'user/a', kind: 'memory', title: 'Sam is vegetarian.', body: 'Sam is vegetarian.', date: 'Kept automatically, Nov 29, 2026', closeness: 0 };
const AUTOMATIC_INTRO = /kept at once, and the chat says so/;
const ASK_INTRO = /kept only once you approve the words/;
/** The page as live, its memory port saying `mode` and `listed`. */
function page({ mode = 'automatic', listed = 'read', memory = [] } = {}) {
    const asked = [];
    const port = {
        mode: () => mode,
        listed: () => listed,
        of: () => undefined,
        retry: () => { asked.push('retry'); return Promise.resolve(); },
        opened: () => Promise.resolve(),
        setMode: () => Promise.resolve({ ok: true, message: '' }),
        confirm: () => Promise.resolve({ ok: true, message: '' }),
    };
    const ctx = {
        state: { mode: 'live', memory },
        ui: { keptFilter: 'all', memoryFilter: 'memory' },
        memoryDetails: port,
        review: undefined,
        render: () => { },
        toast: () => { },
        dialogs: { confirm: () => { }, open: () => ({ close() { } }) },
        run: () => Promise.resolve({ ok: true, message: '' }),
    };
    return { root: renderMemory(ctx), asked };
}
test('read and empty, it says nothing is kept, in the mode the broker said', () => {
    const automatic = text(page().root);
    assert.match(automatic, /Nothing kept yet\./);
    assert.match(automatic, AUTOMATIC_INTRO);
    assert.match(automatic, /it’s kept, and the chat says so/);
    const ask = text(page({ mode: 'ask' }).root);
    assert.match(ask, /Nothing kept yet\./);
    assert.match(ask, ASK_INTRO);
    assert.match(ask, /it asks to remember it, and you approve/);
});
test('a mode not yet said is described as neither', () => {
    const said = text(page({ mode: 'unread' }).root);
    assert.match(said, /Nothing kept yet\./);
    assert.doesNotMatch(said, AUTOMATIC_INTRO);
    assert.doesNotMatch(said, ASK_INTRO);
    assert.doesNotMatch(said, /it asks to remember it|the chat says so/);
});
test('a list it could not read is said to be, never "nothing kept", and can be read again', () => {
    for (const mode of ['automatic', 'ask', 'unread']) {
        const { root, asked } = page({ mode, listed: 'failed' });
        const said = text(root);
        assert.match(said, /Hatchling couldn’t read your memory\./, mode);
        assert.doesNotMatch(said, /Nothing kept yet/, mode);
        buttonNamed(root, 'Try again').fire('click');
        assert.deepEqual(asked, ['retry'], mode);
    }
});
test('not read yet, it says so and can be read now', () => {
    const { root, asked } = page({ mode: 'unread', listed: 'unread' });
    const said = text(root);
    assert.match(said, /Hatchling hasn’t read your memory yet\./);
    assert.doesNotMatch(said, /Nothing kept yet/);
    assert.doesNotMatch(said, AUTOMATIC_INTRO);
    assert.doesNotMatch(said, ASK_INTRO);
    buttonNamed(root, 'Try again').fire('click');
    assert.deepEqual(asked, ['retry']);
});
test('read once and not again, what was read stays, said as last read', () => {
    const { root, asked } = page({ listed: 'failed', memory: [ENTRY] });
    const said = text(root);
    assert.match(said, /Sam is vegetarian\./);
    assert.match(said, /couldn’t read your memory just now\. This is what it last read\./);
    buttonNamed(root, 'Try again').fire('click');
    assert.deepEqual(asked, ['retry']);
    // Read, the same list says nothing of reading.
    const fresh = page({ memory: [ENTRY] });
    assert.doesNotMatch(text(fresh.root), /couldn’t read|Nothing kept yet/);
    assert.equal(buttonNamed(fresh.root, 'Try again'), undefined);
});
test('no memory on this install says so, and lists nothing', () => {
    const said = text(page({ mode: 'off', listed: 'off' }).root);
    assert.match(said, /Hatchling keeps no memory on this install\./);
    assert.doesNotMatch(said, /Nothing kept yet|couldn’t read/);
});
