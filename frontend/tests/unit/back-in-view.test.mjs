// The owner back at this window (#526): given the keyboard again, or shown
// again, and not while it's hidden. Ended, nothing is called.
import test from 'node:test';
import assert from 'node:assert/strict';
const listeners = new Map();
const target = {
    addEventListener: (name, handler) => listeners.set(name, handler),
    removeEventListener: (name, handler) => {
        if (listeners.get(name) === handler)
            listeners.delete(name);
    },
};
globalThis.window = target;
globalThis.document = { ...target, hidden: false };
let now = 0;
Object.defineProperty(globalThis, 'performance', { value: { now: () => now }, configurable: true });
const { whenBackInView } = await import('../../dist/app/app/back-in-view.js');
test('coming back to the window is told of, going from it isn’t, and it can be ended', () => {
    let back = 0;
    const stop = whenBackInView(() => { back++; });
    listeners.get('focus')();
    document.hidden = true;
    listeners.get('visibilitychange')();
    assert.equal(back, 1);
    document.hidden = false;
    now += 5000;
    // The window shown and given the keyboard are told of one after the other: that's one coming back.
    listeners.get('visibilitychange')();
    now += 300;
    listeners.get('focus')();
    assert.equal(back, 2);
    now += 1000;
    listeners.get('focus')();
    assert.equal(back, 3);
    stop();
    assert.deepEqual([...listeners.keys()], []);
});
