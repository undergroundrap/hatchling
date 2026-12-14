// The page's own loader (#527), over a fake page: a script that fails to load
// while the page starts reloads it once; a second failure says so and offers
// Reload, never a reload loop; a start that completes forgets the reload and
// stops watching.
import test from 'node:test';
import assert from 'node:assert/strict';
import { RELOADED, watchLoading } from '../../dist/app/adapters/page-loader.js';
class FakeElement {
    children = [];
    listeners = new Map();
    attributes = new Map();
    textContent = '';
    focused = false;
    constructor(tagName) { this.tagName = tagName; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, listener) { this.listeners.set(name, listener); }
    append(...nodes) { this.children.push(...nodes); }
    replaceChildren(...nodes) { this.children = nodes; }
    focus() { this.focused = true; }
}
/** Storage over `map`. */
const kept = map => ({ getItem: key => map.get(key) ?? null, setItem: (key, value) => { map.set(key, value); }, removeItem: key => { map.delete(key); } });
/** A page whose scripts can fail, and what the loader did to it. */
function page(storage) {
    const app = new FakeElement('DIV');
    const startup = new FakeElement('SECTION');
    app.append(startup);
    const listeners = [];
    const seen = { reloads: 0, app, startup, listeners };
    watchLoading({
        document: {
            addEventListener: (name, listener, options) => listeners.push({ name, listener, options }),
            removeEventListener: (name, listener, capture) => {
                const at = listeners.findIndex(entry => entry.name === name && entry.listener === listener && entry.options === capture);
                if (at >= 0)
                    listeners.splice(at, 1);
            },
            createElement: tag => new FakeElement(tag.toUpperCase()),
            getElementById: id => id === 'app' ? app : null,
        },
        storage,
        reload: () => { seen.reloads++; },
    });
    const fire = (name, event) => {
        for (const entry of listeners.filter(each => each.name === name)) {
            if (entry.options?.once === true)
                listeners.splice(listeners.indexOf(entry), 1);
            entry.listener(event);
        }
    };
    seen.fail = (tagName = 'SCRIPT') => fire('error', { target: { tagName } });
    seen.started = () => fire('DOMContentLoaded', {});
    return seen;
}
const text = node => [node.textContent, ...node.children.map(text)].join(' ');
const find = (node, tagName) => node.tagName === tagName ? node : node.children.map(child => find(child, tagName)).find(Boolean);
test('a script that fails to load reloads the page once, on its own', () => {
    const storage = new Map();
    const first = page(kept(storage));
    assert.deepEqual(first.listeners.map(({ name, options }) => [name, options]), [['error', true], ['DOMContentLoaded', { once: true }]], 'heard as it happens: a failed load doesn\'t bubble');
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
    const again = page(kept(storage));
    again.fail();
    assert.equal(again.reloads, 0, 'no second reload on its own');
    const [shown] = again.app.children;
    assert.equal(shown.tagName, 'MAIN', 'in the page\'s main landmark');
    assert.equal(shown.id, 'main', 'where the skip link goes');
    assert.equal(shown.className, 'preview-startup');
    const said = shown.children.find(child => child.attributes.get('role') === 'alert');
    assert.match(text(said), /Hatchling couldn’t load/);
    assert.match(text(said), /short of network connections/);
    const button = find(shown, 'BUTTON');
    assert.equal(button.textContent, 'Reload');
    assert.equal(button.type, 'button');
    assert.ok(button.focused, 'Reload has the focus');
    button.listeners.get('click')();
    assert.equal(again.reloads, 1, 'Reload reloads');
    again.started();
    assert.equal(storage.get(RELOADED), '1', 'a failed start is remembered as one');
});
test('a start that completes forgets the reload and stops watching: a script that fails later leaves the app running', () => {
    const storage = new Map([[RELOADED, '1']]);
    const running = page(kept(storage));
    running.started();
    assert.equal(storage.has(RELOADED), false);
    assert.deepEqual(running.listeners.map(({ name }) => name), [], 'no longer listening');
    running.fail();
    assert.equal(running.reloads, 0);
    assert.deepEqual(running.app.children, [running.startup]);
    const later = page(kept(storage));
    later.fail();
    assert.equal(later.reloads, 1, 'a later failure reloads once again');
});
test('only a script\'s failure counts: a stylesheet or image that fails leaves the app to start', () => {
    const storage = new Map();
    const styled = page(kept(storage));
    styled.fail('LINK');
    styled.fail('IMG');
    for (const { listener } of styled.listeners.filter(entry => entry.name === 'error'))
        listener({ target: null });
    assert.equal(styled.reloads, 0);
    assert.equal(storage.size, 0);
});
test('storage it can\'t read, or can\'t keep a note in, never reloads on its own: it says so at once', () => {
    const refused = { getItem() { throw new Error('denied'); }, setItem() { throw new Error('denied'); }, removeItem() { throw new Error('denied'); } };
    const full = { getItem: () => null, setItem() { throw new Error('full'); }, removeItem() { throw new Error('full'); } };
    const forgetful = { getItem: () => null, setItem() { }, removeItem() { } };
    for (const storage of [undefined, refused, full, forgetful]) {
        const shut = page(storage);
        shut.fail();
        assert.equal(shut.reloads, 0, 'a reload it couldn\'t note could repeat on every load');
        assert.match(text(shut.app.children[0]), /Hatchling couldn’t load/);
        page(storage).started();
    }
});
