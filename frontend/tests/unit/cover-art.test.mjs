// The SOUL and MEMORY covers' motion (#1377): shapes that drift slowly all
// the time, the same ones through every redraw; one sweep of light once the
// file changed; and still while nobody sees it or for less motion. Over fake
// animations that record what's done to them.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeAnimation {
    playState = 'running';
    constructor(target, frames, options) { Object.assign(this, { target, frames, options }); }
    play() { this.playState = 'running'; }
    pause() { this.playState = 'paused'; }
    cancel() { this.playState = 'idle'; }
}
const made = [], observers = [];
class FakeElement {
    attributes = new Map();
    childNodes = [];
    constructor(tag) { this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    append(...nodes) { this.childNodes.push(...nodes); }
    animate(frames, options) {
        const animation = new FakeAnimation(this, frames, options);
        made.push(animation);
        return animation;
    }
}
const listened = () => { const listeners = []; return { listeners, addEventListener: (name, listener) => { listeners.push([name, listener]); }, tell() { listeners.forEach(([, listener]) => listener()); } }; };
const reduced = Object.assign(listened(), { matches: false });
globalThis.Node = globalThis.HTMLElement = FakeElement;
globalThis.document = Object.assign(listened(), { hidden: false, createElement: tag => new FakeElement(tag) });
globalThis.matchMedia = query => { assert.equal(query, '(prefers-reduced-motion: reduce)'); return reduced; };
globalThis.IntersectionObserver = class {
    constructor(callback) { this.callback = callback; observers.push(this); }
    observe(element) { this.element = element; }
};
const { COVER_DRIFTS, coverArt } = await import('../../dist/app/features/context/cover-art.js');
/** A cover's art, its file at version `a`, and what's seen of it said by `see`. */
function drawn(kind = 'memory', { less = false, version = 'a' } = {}) {
    reduced.matches = less;
    document.hidden = false;
    const ctx = {}, before = made.length;
    const element = coverArt(ctx, kind, version);
    const drifts = made.slice(before), observer = observers.at(-1);
    assert.equal(observer.element, element);
    const from = made.length;
    return { element, drifts, draw: next => coverArt(ctx, kind, next), see: (...seen) => observer.callback(seen.map(isIntersecting => ({ isIntersecting }))), sweeps: () => made.slice(from) };
}
const states = animations => animations.map(animation => animation.playState);
test('each cover drifts there and back forever, 24 to 31 seconds a way, and only transform and opacity ever move', () => {
    for (const [kind, shapes] of [['soul', ['cover-fold', 'cover-glow']], ['memory', ['cover-pool']]]) {
        const { element, drifts, draw, sweeps } = drawn(kind);
        assert.equal(element.attributes.get('aria-hidden'), 'true');
        assert.deepEqual(drifts.map(drift => drift.target.attributes.get('class')), shapes.map(shape => `cover-shape ${shape}`));
        for (const [index, { options, frames }] of drifts.entries()) {
            assert.ok(options.duration >= 24000 && options.duration <= 31000, String(options.duration));
            assert.deepEqual([options.iterations, options.direction, options.easing], [Infinity, 'alternate', 'ease-in-out']);
            assert.deepEqual(frames, [{ transform: COVER_DRIFTS[kind][index].from }, { transform: COVER_DRIFTS[kind][index].to }]);
        }
        draw('b');
        for (const { frames } of [...drifts, ...sweeps()])
            for (const frame of frames)
                assert.deepEqual(Object.keys(frame).filter(name => !['transform', 'opacity'].includes(name)), []);
    }
});
test('a redraw has the same art, drifting on: nothing restarts', () => {
    const { element, draw, see, drifts, sweeps } = drawn('soul');
    see(true);
    assert.equal(draw('a'), element);
    assert.equal(draw(null), element);
    assert.deepEqual(sweeps(), []);
    assert.deepEqual(states(drifts), ['running', 'running']);
});
test('it moves only while it\'s seen: not once the panel closed, nor behind another window', () => {
    const { see, drifts } = drawn();
    assert.deepEqual(states(drifts), ['paused'], 'not seen yet');
    see(true);
    assert.deepEqual(states(drifts), ['running']);
    see(true, false);
    assert.deepEqual(states(drifts), ['paused'], 'gone from the page');
    see(false, true);
    document.hidden = true;
    document.tell();
    assert.deepEqual(states(drifts), ['paused'], 'the window is out of sight');
    document.hidden = false;
    document.tell();
    assert.deepEqual(states(drifts), ['running']);
});
test('with reduced motion it\'s still, sweep and all, whenever that\'s asked for', () => {
    const still = drawn('memory', { less: true });
    still.see(true);
    still.draw('b');
    assert.deepEqual(states(still.drifts), ['paused']);
    assert.deepEqual(still.sweeps(), []);
    const { see, draw, drifts, sweeps } = drawn();
    see(true);
    draw('b');
    reduced.matches = true;
    reduced.tell();
    assert.deepEqual(states([...drifts, ...sweeps()]), ['paused', 'idle']);
    reduced.matches = false;
    reduced.tell();
    assert.deepEqual(states([...drifts, ...sweeps()]), ['running', 'idle'], 'the drift goes on, and an old sweep doesn\'t come back');
});
test('light crosses the cover once for a change of the file, not for its first reading', () => {
    const { see, draw, sweeps } = drawn('memory', { version: null });
    see(true);
    draw('a');
    assert.deepEqual(sweeps(), [], 'read for the first time');
    draw(null);
    draw('a');
    assert.deepEqual(sweeps(), [], 'the same as before');
    draw('b');
    draw('b');
    assert.equal(sweeps().length, 1);
    const [sweep] = sweeps();
    assert.equal(sweep.target.attributes.get('class'), 'cover-light');
    assert.equal(sweep.options.iterations, undefined, 'once');
    assert.equal(sweep.playState, 'running');
    // Over, it doesn't come again when the cover is next seen.
    sweep.playState = 'finished';
    see(false);
    see(true);
    assert.equal(sweep.playState, 'finished');
    draw('c');
    assert.equal(sweeps().length, 2);
});
test('a file changed while its cover isn\'t seen: the light waits to be', () => {
    const { see, draw, sweeps } = drawn();
    see(true);
    see(false);
    draw('b');
    assert.deepEqual(states(sweeps()), ['paused']);
    see(true);
    assert.deepEqual(states(sweeps()), ['running']);
    // Changed again before it's over, there's one light, not two.
    draw('c');
    assert.deepEqual(states(sweeps()), ['idle', 'running']);
});
