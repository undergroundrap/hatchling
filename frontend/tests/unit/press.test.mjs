// What's held down isn't drawn anew: a browser clicks only what's still there
// as it's let go. A pointer, and Space on a control, for a second at most.
import test from 'node:test';
import assert from 'node:assert/strict';
/** An element that says which selector's words it has. */
class FakeElement {
    constructor(name) { this.name = name; }
    matches(selector) { return selector.includes(this.name); }
}
globalThis.Element = FakeElement;
const { forgetWaiting, isPressed, unlessPressed, watchPresses } = await import('../../dist/app/components/press.js');
/** A page that tells what's pressed, and the test's own clock. */
function setup(t) {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const ears = new Map();
    const stop = watchPresses({ addEventListener: (name, run) => ears.set(name, run), removeEventListener: (name, run) => {
            if (ears.get(name) === run)
                ears.delete(name);
        } });
    t.after(stop);
    const runs = [];
    const tell = (name, event = {}) => ears.get(name)(event);
    const key = (target, more = {}) => ({ key: ' ', repeat: false, defaultPrevented: false, target: new FakeElement(target), ...more });
    return { ears, stop, tell, key, runs, run: () => { runs.push('ran'); }, tick: ms => t.mock.timers.tick(ms) };
}
test('with nothing held down, it runs at once', (t) => {
    const { runs, run } = setup(t);
    unlessPressed(run);
    assert.deepEqual([isPressed(), runs], [false, ['ran']]);
});
test('a pointer or Space on a control holds it off till it’s let go and clicked, and it runs once', (t) => {
    const { tell, key, runs, run, tick } = setup(t);
    for (const [down, up] of [[['pointerdown'], ['pointerup']], [['pointerdown'], ['pointercancel']], [['keydown', key('button')], ['keyup', key('button')]], [['keydown', key('checkbox')], ['keyup', key('checkbox')]]]) {
        tell(...down);
        unlessPressed(run);
        unlessPressed(run);
        tick(900);
        assert.deepEqual([isPressed(), runs], [true, []], down[0]);
        tell(...up);
        assert.deepEqual([isPressed(), runs], [false, []], 'the click comes first');
        tick(0);
        assert.deepEqual(runs.splice(0), ['ran']);
    }
});
test('a tap’s click, an event of its own after the release, is waited for too, and not for long', (t) => {
    const { tell, runs, run, tick } = setup(t);
    for (const pointerType of ['touch', 'pen']) {
        const finger = { pointerType };
        tell('pointerdown', finger);
        unlessPressed(run);
        tell('pointerup', finger);
        tick(399);
        // A script's, as a download makes one, is no tap.
        tell('click', { isTrusted: false });
        assert.deepEqual([isPressed(), runs], [true, []], pointerType);
        tell('click', { isTrusted: true });
        assert.deepEqual([isPressed(), runs], [false, []], 'what’s clicked runs first, and can draw at once');
        tick(0);
        assert.deepEqual(runs.splice(0), ['ran']);
        // A drag or a long press makes none.
        tell('pointerdown', finger);
        unlessPressed(run);
        tell('pointerup', finger);
        tick(400);
        tick(0);
        assert.deepEqual([isPressed(), runs.splice(0)], [false, ['ran']]);
        // Given up already, it's not waited for again.
        tell('pointerdown', finger);
        tick(1000);
        tell('pointerup', finger);
        assert.equal(isPressed(), false);
    }
});
test('a key that clicks nothing as it’s let go holds nothing off', (t) => {
    const { tell, key } = setup(t);
    for (const event of [key('textarea'), key('type="text"'), key('button', { key: 'Enter' }), key('button', { defaultPrevented: true }), key('button', { target: null })]) {
        tell('keydown', event);
        assert.equal(isPressed(), false, JSON.stringify(event));
    }
    // Another key let go meanwhile isn't the end of it.
    tell('keydown', key('button'));
    tell('keyup', key('button', { key: 'Shift' }));
    assert.equal(isPressed(), true);
});
test('a press whose release never comes puts it off for a second', (t) => {
    const { tell, key, runs, run, tick } = setup(t);
    for (const down of [['pointerdown'], ['keydown', key('button')]]) {
        tell(...down);
        unlessPressed(run);
        tick(999);
        assert.deepEqual(runs, [], down[0]);
        tick(1);
        tick(0);
        assert.deepEqual([isPressed(), runs.splice(0)], [false, ['ran']], down[0]);
    }
});
test('a key that’s held repeats: that’s the same press, and puts nothing off for longer', (t) => {
    const { tell, key, runs, run, tick } = setup(t);
    tell('keydown', key('button'));
    unlessPressed(run);
    for (let at = 0; at < 12; at++) {
        tick(100);
        tell('keydown', key('button', { repeat: true }));
    }
    assert.deepEqual([isPressed(), runs], [false, ['ran']]);
});
test('pressed again at once, it waits for that press too, and what’s given up never runs', (t) => {
    const { tell, runs, run, tick } = setup(t);
    tell('pointerdown');
    unlessPressed(run);
    tell('pointerup');
    tell('pointerdown');
    tick(0);
    assert.deepEqual(runs, []);
    tell('pointerup');
    tick(0);
    assert.deepEqual(runs, ['ran']);
    tell('pointerdown');
    unlessPressed(run);
    forgetWaiting(run);
    tell('pointerup');
    tick(0);
    assert.deepEqual(runs, ['ran']);
});
test('one that fails keeps nothing else from running', (t) => {
    const { tell, runs, run } = setup(t);
    const fails = () => { throw new Error('no page'); };
    tell('pointerdown');
    unlessPressed(fails);
    unlessPressed(run);
    // Each timer once, as a browser does it: the test's clock would start one that fails again.
    const timers = [];
    t.mock.method(globalThis, 'setTimeout', (made) => { timers.push(made); });
    tell('pointerup');
    let failed = 0;
    for (const made of timers)
        try {
            made();
        }
        catch {
            failed++;
        }
    assert.deepEqual([failed, runs], [1, ['ran']]);
});
test('watched no more, nothing is held, nothing waits and nothing listens', (t) => {
    const { ears, stop, tell, runs, run, tick } = setup(t);
    tell('pointerdown');
    unlessPressed(run);
    stop();
    tick(2000);
    assert.deepEqual([isPressed(), runs, ears.size], [false, [], 0]);
});
