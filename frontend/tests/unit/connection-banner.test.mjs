// The connection banner over a fake DOM (#844): its button can always be
// pressed to try again, while the app is still connecting too, unless the
// browser itself is offline.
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
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { return this.listeners.get(name)?.({ preventDefault() { } }); }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data) };
const online = { onLine: true };
Object.defineProperty(globalThis, 'navigator', { value: online, configurable: true });
const { connectionBanner } = await import('../../dist/app/features/chat/reliability-ui.js');
/** All the text under `node`. */
function text(node) {
    return node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
}
/** Every element under `node` with `tag`. */
function all(node, tag) {
    const found = node.tagName === tag ? [node] : [];
    return found.concat(...node.childNodes.filter(child => child instanceof FakeElement).map(child => all(child, tag)));
}
/** The banner for `connection`, and how often its button asked to reconnect. */
function banner(connection) {
    const asked = { count: 0 };
    const ctx = { delivery: { connection, port: {}, reconnect: () => { asked.count++; return Promise.resolve(); } } };
    return { node: connectionBanner(ctx), asked };
}
test('while the app is still connecting, the owner can press Check connection to try again', () => {
    online.onLine = true;
    for (const kind of ['reconnecting', 'restarting', 'offline', 'unavailable', 'locked', 'sign-in-required']) {
        const { node, asked } = banner({ kind, detail: 'Hatchling didn’t answer the app, so it’s trying again.' });
        const [button] = all(node, 'button');
        assert.equal(button.getAttribute('disabled'), null, `${kind}: it can be pressed`);
        button.fire('click');
        assert.equal(asked.count, 1, kind);
    }
    const { node } = banner({ kind: 'reconnecting', detail: 'Hatchling didn’t answer the app, so it’s trying again.' });
    assert.match(text(node), /Check connection/);
    assert.match(text(node), /didn’t answer the app/, 'it says what it is waiting for');
});
test('with the browser offline, there is nothing to try yet', () => {
    online.onLine = false;
    const { node } = banner({ kind: 'reconnecting', detail: 'Connecting to Hatchling…' });
    assert.equal(all(node, 'button')[0].getAttribute('disabled'), '');
    online.onLine = true;
});
test('connected: no banner', () => {
    assert.equal(banner({ kind: 'ready', detail: '' }).node, null);
});
