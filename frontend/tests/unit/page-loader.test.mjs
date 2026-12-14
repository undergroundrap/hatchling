// The page's own loader (#527), over a fake page: a script that fails to load
// reloads the page once; a second failure says so and offers Reload, never a
// reload loop; a load that completes forgets the reload.
import test from 'node:test';
import assert from 'node:assert/strict';
import { RELOADED, watchLoading } from '../../dist/app/adapters/page-loader.js';
class FakeElement {
    children = [];
    listeners = new Map();
    attributes = new Map();
    textContent = '';
    constructor(tagName) { this.tagName = tagName; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, listener) { this.listeners.set(name, listener); }
    append(...nodes) { this.children.push(...nodes); }
    replaceChildren(...nodes) { this.children = nodes; }
}
/** A page whose scripts can fail, and what the loader did to it. */
function page(storage) {
    const app = new FakeElement('DIV');
    const startup = new FakeElement('SECTION');
    app.append(startup);
    const listeners = [];
    const loaded = [];
    const seen = { reloads: 0, app, startup };
    const remembered = storage instanceof Map ? { getItem: key => storage.get(key) ?? null, setItem: (key, value) => { storage.set(key, value); }, removeItem: key => { storage.delete(key); } } : storage;
    watchLoading({
        document: {
            addEventListener: (name, listener, capture) => listeners.push({ name, listener, capture }),
            createElement: tag => new FakeElement(tag.toUpperCase()),
            getElementById: id => id === 'app' ? app : null,
        },
        storage: remembered,
        reload: () => { seen.reloads++; },
        loaded: listener => loaded.push(listener),
    });
    seen.fail = (tagName = 'SCRIPT') => {
        for (const { listener } of listeners)
            listener({ target: { tagName } });
    };
    seen.load = () => {
        for (const listener of loaded)
            listener();
    };
    seen.listeners = listeners;
    return seen;
}
const text = node => [node.textContent, ...node.children.map(text)].join(' ');
test('a script that fails to load reloads the page once, on its own', () => {
    const storage = new Map();
    const first = page(storage);
    assert.deepEqual(first.listeners.map(({ name, capture }) => [name, capture]), [['error', true]], 'heard as it happens: a failed load doesn\'t bubble');
    first.fail();
    assert.equal(first.reloads, 1);
    assert.equal(storage.get(RELOADED), '1');
    assert.deepEqual(first.app.children, [first.startup], 'nothing shown yet');
    first.fail();
    assert.equal(first.reloads, 1, 'one failure, one reload');
    assert.deepEqual(first.app.children, [first.startup], 'and nothing shown while it reloads');
});
test('failing again after that reload, it says so and offers Reload, never a reload loop', () => {
    const storage = new Map([[RELOADED, '1']]);
    const again = page(storage);
    again.fail();
    assert.equal(again.reloads, 0, 'no second reload on its own');
    const [shown] = again.app.children;
    assert.equal(shown.attributes.get('role'), 'alert');
    assert.match(text(shown), /Hatchling couldn’t load/);
    assert.match(text(shown), /short of network connections/);
    const button = shown.children.find(child => child.tagName === 'BUTTON');
    assert.equal(button.textContent, 'Reload');
    assert.equal(button.type, 'button');
    button.listeners.get('click')();
    assert.equal(again.reloads, 1, 'Reload reloads');
    again.load();
    assert.equal(storage.get(RELOADED), '1', 'a failed load is remembered as one');
});
test('a load that completes forgets the reload, so a later failure reloads once again', () => {
    const storage = new Map([[RELOADED, '1']]);
    page(storage).load();
    assert.equal(storage.has(RELOADED), false);
    const later = page(storage);
    later.fail();
    assert.equal(later.reloads, 1);
});
test('only a script\'s failure counts: a stylesheet or image that fails leaves the app to start', () => {
    const storage = new Map();
    const styled = page(storage);
    styled.fail('LINK');
    styled.fail('IMG');
    for (const listener of styled.listeners)
        listener.listener({ target: null });
    assert.equal(styled.reloads, 0);
    assert.equal(storage.size, 0);
});
test('with storage the browser refuses, it never reloads on its own: it says so at once', () => {
    const refused = { getItem() { throw new Error('denied'); }, setItem() { throw new Error('denied'); }, removeItem() { throw new Error('denied'); } };
    for (const storage of [undefined, refused]) {
        const shut = page(storage);
        shut.fail();
        assert.equal(shut.reloads, 0);
        assert.match(text(shut.app.children[0]), /Hatchling couldn’t load/);
        shut.load();
    }
    const unwritable = { getItem: () => null, setItem() { throw new Error('full'); }, removeItem() { throw new Error('full'); } };
    const full = page(unwritable);
    full.fail();
    assert.equal(full.reloads, 1, 'storage it reads but can\'t write: the reload still happens');
    page(unwritable).load();
});
