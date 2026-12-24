// The Machine view's page (`machine.ts`), as the browser runs it: what the
// host answers while something is held down is shown once it's let go (#1462).
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeElement extends FakeNode {
    dataset = {};
    setAttribute() { }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    querySelectorAll() { return []; }
    contains() { return false; }
}
const text = (node) => node.data ?? node.childNodes.map(text).join(' ');
test('an answer that comes under a press is shown once it’s let go, the last one only', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
    const root = new FakeElement(), page = new EventTarget();
    let socket;
    Object.assign(globalThis, {
        Node: FakeNode, Element: FakeElement, HTMLElement: FakeElement, HTMLInputElement: FakeElement, HTMLTextAreaElement: FakeElement, window: page,
        location: { hash: `#hatchling-operator=${'0123456789abcdef'.repeat(2)}`, pathname: '/machine.html', search: '', protocol: 'http:', host: '127.0.0.1:1' }, history: { replaceState() { } },
        document: { activeElement: null, getElementById: id => id === 'app' ? root : null, createElement: () => new FakeElement(), createTextNode: data => Object.assign(new FakeNode(), { data }) },
        WebSocket: class extends EventTarget {
            constructor() { super(); socket = this; }
            send() { }
            close() { }
        },
    });
    await import('../../dist/app/machine.js');
    const say = frame => socket.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(frame) }));
    const version = said => say({ type: 'answer', request_id: 'q', answer: { answer: 'broker', version: said, started_at: '2026-12-24T09:00:00Z', uptime_secs: 61 } });
    assert.match(text(root), /Connecting to Hatchling/u);
    socket.dispatchEvent(new Event('open'));
    say({ type: 'welcome' });
    version('0.13.0');
    assert.match(text(root), /Live, .*0\.13\.0/u);
    page.dispatchEvent(new Event('pointerdown'));
    const shown = root.childNodes[0];
    version('0.13.1');
    version('0.13.2');
    assert.equal(root.childNodes[0], shown, 'what’s pressed isn’t replaced');
    page.dispatchEvent(new Event('pointerup'));
    t.mock.timers.tick(0);
    assert.match(text(root), /0\.13\.2/u);
    page.dispatchEvent(new Event('pagehide'));
});
