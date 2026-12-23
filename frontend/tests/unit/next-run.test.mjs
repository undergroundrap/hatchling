// How long it is until a schedule's next run, said beside its time with a
// thin line that fills towards it: only what's known, its own words changed
// at most once a minute, and nothing else of the page. Over a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    style = {};
    hidden = false;
    /** How often its words were set. */
    said = 0;
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    get textContent() { return this.childNodes.map(node => node instanceof FakeText ? node.data : node.textContent).join(''); }
    set textContent(value) { this.said++; this.childNodes = [new FakeText(value)]; }
}
let onPage = [];
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: selector => selector === '.next-run' ? onPage : [] };
const { dueWords, nextRunNote } = await import('../../dist/app/features/schedule/next-run.js');
const MINUTE = 60000, HOUR = 60 * MINUTE, NOON = Date.parse('2026-12-23T12:00:00Z');
/** The app with one schedule, planned for `at`, as `parts` says it stands. */
function app(parts = {}) {
    const ctx = {
        asked: 0, drawn: 0, kind: 'ready', paused: null, keeps: false, setupKind: 'read',
        next: { at: NOON + 28 * MINUTE, before: NOON - 32 * MINUTE, readAt: NOON },
        state: { mode: 'live' }, render() { ctx.drawn++; },
        delivery: { get connection() { return { kind: ctx.kind, detail: '' }; } },
        // Hatchling's clock is `skew` ahead of this device's.
        skew: 0,
        attention: { nextRun: id => id === 'a' ? { now: Date.now() + ctx.skew, byDevice: false, heardAt: ctx.next.readAt, ...ctx.next } : undefined, keepsRunning: () => ctx.keeps, opened: () => { ctx.asked++; } },
        setup: { current: () => ({ kind: ctx.setupKind, setup: { paused: ctx.paused } }) },
        ...parts,
    };
    return ctx;
}
/** What `note` says: nothing where it's hidden, and how far its line is, if it's there. */
const said = note => note === null || note.hidden ? null : [note.childNodes[0].textContent, note.childNodes[1].hidden ? null : note.childNodes[1].childNodes[0].style.scale];
/** Lets `ms` go by, a second at a time, so that what waits for a time after another comes due at its own. */
function pass(t, ms) {
    for (let left = ms; left > 0; left -= 1000)
        t.mock.timers.tick(Math.min(1000, left));
}
/** What it says as the page is drawn at noon. */
function shown(t, parts) {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: NOON });
    const note = nextRunNote(app(parts), 'a');
    onPage = [];
    t.mock.timers.runAll();
    t.mock.timers.reset();
    return said(note);
}
test('how long it is until a run is said in a few words, and one that didn’t come is overdue only once Hatchling still says so', () => {
    const at = NOON, due = (now, readAt, more = {}) => dueWords({ at, now, readAt, byDevice: false, heardAt: readAt, once: false, ...more });
    for (const [before, words] of [
        [28 * MINUTE, 'in 28 minutes'], [27 * MINUTE + 1000, 'in 28 minutes'], [2 * MINUTE, 'in 2 minutes'], [MINUTE + 1, 'in 2 minutes'], [MINUTE, 'in less than a minute'], [1, 'in less than a minute'],
        [59 * MINUTE, 'in 59 minutes'], [HOUR, 'in about an hour'], [89 * MINUTE, 'in about an hour'], [90 * MINUTE, 'in about 2 hours'], [23 * HOUR, 'in about 23 hours'],
        [24 * HOUR, 'in about a day'], [35 * HOUR, 'in about a day'], [36 * HOUR, 'in about 2 days'], [7 * 24 * HOUR, 'in about 7 days'],
    ])
        assert.equal(due(at - before, 0), words);
    // Asked before then, Hatchling may have started it since.
    for (const readAt of [at - HOUR, at, at + MINUTE])
        assert.equal(due(at + 5 * MINUTE, readAt), 'due now');
    // No more minutes have gone by than are over.
    for (const [after, ago] of [[MINUTE + 1, '1 minute'], [5 * MINUTE, '5 minutes'], [5 * MINUTE + 1000, '5 minutes'], [6 * MINUTE - 1, '5 minutes'], [HOUR - 1, '59 minutes'], [HOUR, 'about an hour'], [3 * HOUR, 'about 3 hours']])
        assert.equal(due(at + after, at + MINUTE + 1), `Overdue: it was due ${ago} ago.`);
    // By this device's clock alone it's not said, whichever kind it is: that may be ahead of Hatchling's.
    for (const heardAt of [Number.NEGATIVE_INFINITY, at - 3 * MINUTE, at + MINUTE])
        for (const once of [true, false])
            assert.equal(due(at + 5 * MINUTE, at + 5 * MINUTE, { heardAt, once, byDevice: true }), 'its time has passed, by this device’s clock');
    // Whatever's said by that one alone says so.
    for (const [now, readAt, more, words] of [
        [at - 7 * MINUTE, 0, {}, 'in 7 minutes, by this device’s clock'], [at - 1, 0, {}, 'in less than a minute, by this device’s clock'], [at + MINUTE, at, {}, 'due now, by this device’s clock'],
        [at + 5 * MINUTE, at + 5 * MINUTE, {}, 'Overdue: it was due 5 minutes ago, by this device’s clock.'], [at + 5 * MINUTE, at + 5 * MINUTE, { once: true }, 'It was due 5 minutes ago, by this device’s clock. It may be running now.'],
    ])
        assert.equal(due(now, readAt, { byDevice: true, ...more }), words);
    // Hatchling gives the same time for one that runs once while it runs.
    assert.equal(due(at + 5 * MINUTE, at + MINUTE + 1, { once: true }), 'It was due 5 minutes ago. It may be running now.');
});
test('a run is said to be on its way only while that’s known: not without a connection, a list, or whether Hatchling is paused', t => {
    assert.deepEqual(shown(t), ['in 28 minutes', '0.533 1']);
    assert.equal(nextRunNote(app(), 'other'), null);
    assert.equal(nextRunNote(app({ attention: { items: () => [] } }), 'a'), null, 'the demo has no such time');
    assert.equal(nextRunNote(app({ attention: undefined }), 'a'), null);
    for (const parts of [{ kind: 'offline' }, { setupKind: 'unread' }, { setupKind: 'failed' }, { setup: undefined }])
        assert.equal(shown(t, parts), null, JSON.stringify(parts));
    // Nothing says when it was planned for before: no line that would mean something.
    for (const before of [null, NOON + 28 * MINUTE])
        assert.deepEqual(shown(t, { next: { at: NOON + 28 * MINUTE, before, readAt: NOON } }), ['in 28 minutes', null]);
    // Not yet at the time before: it hasn't begun to fill.
    assert.deepEqual(shown(t, { next: { at: NOON + 48 * HOUR, before: NOON + 24 * HOUR, readAt: NOON } }), ['in about 2 days', '0.000 1']);
});
test('it’s counted from the clock Hatchling’s is known to be, and not from this device’s', t => {
    // Due in two minutes there, with this device's clock five minutes ahead, and five behind.
    for (const skew of [-5 * MINUTE, 5 * MINUTE]) {
        const now = NOON + skew;
        assert.deepEqual(shown(t, { skew, next: { at: now + 2 * MINUTE, before: now - 2 * MINUTE, readAt: now } }), ['in 2 minutes', '0.500 1']);
    }
});
test('paused, a schedule isn’t said to run at its time, but for one that keeps running while the owner is away', t => {
    const waits = ['It won’t run while Hatchling is paused.', null];
    for (const by of ['owner', 'unreadable'])
        for (const keeps of [true, false])
            assert.deepEqual(shown(t, { paused: { since: 1, by }, keeps }), waits, by);
    assert.deepEqual(shown(t, { paused: { since: 1, by: 'away' }, keeps: false }), waits);
    assert.deepEqual(shown(t, { paused: { since: 1, by: 'away' }, keeps: true }), ['in 28 minutes', '0.533 1']);
});
test('it says anew as the minute turns, draws nothing else, and stops once it’s off the page', t => {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: NOON });
    const ctx = app({ next: { at: NOON + 3 * MINUTE + 20000, before: null, readAt: NOON } });
    const note = nextRunNote(ctx, 'a');
    // Several of them on the page are looked at together, each by its own time.
    onPage = [note, nextRunNote(ctx, 'a')];
    const words = note.childNodes[0];
    assert.deepEqual([said(note)[0], words.said], ['in 4 minutes', 1]);
    pass(t, 19999);
    assert.equal(words.said, 1);
    pass(t, 1);
    assert.deepEqual([said(note)[0], words.said], ['in 3 minutes', 2]);
    pass(t, 2 * MINUTE);
    assert.deepEqual([said(note)[0], words.said, ctx.drawn], ['in less than a minute', 4, 0]);
    onPage = [];
    pass(t, 10 * MINUTE);
    assert.equal(words.said, 4);
    // The next one drawn starts it again.
    const other = nextRunNote(app(), 'a');
    onPage = [other];
    pass(t, MINUTE);
    assert.equal(said(other)[0], 'in 15 minutes');
    // Hours off, the same words stay as they are, and only the line goes on.
    const far = nextRunNote(app({ next: { at: Date.now() + 5 * HOUR, before: Date.now() - 5 * HOUR, readAt: NOON } }), 'a');
    onPage = [far];
    pass(t, 6 * MINUTE);
    assert.deepEqual([said(far), far.childNodes[0].said], [['in about 5 hours', '0.510 1'], 1]);
    onPage = [];
    pass(t, MINUTE);
});
test('one whose time went by is asked after once, a minute on, and says what it’s told then', t => {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: NOON });
    const at = NOON + MINUTE, ctx = app({ next: { at, before: null, readAt: NOON } });
    const note = nextRunNote(ctx, 'a');
    onPage = [note];
    pass(t, MINUTE);
    assert.deepEqual([said(note), ctx.asked], [['due now', null], 0]);
    pass(t, MINUTE);
    assert.equal(ctx.asked, 0, 'it may be just starting');
    ctx.attention.opened = () => { ctx.asked++; ctx.next = { at, before: null, readAt: Date.now() }; };
    pass(t, MINUTE);
    assert.equal(ctx.asked, 1);
    pass(t, 3 * MINUTE);
    assert.equal(ctx.asked, 1, 'and no more once it’s known');
    assert.equal(said(note)[0], 'Overdue: it was due 5 minutes ago.');
    // The minutes that went by turn as they're over, by that clock.
    ctx.skew = 20000;
    pass(t, MINUTE);
    assert.equal(said(note)[0], 'Overdue: it was due 6 minutes ago.');
    pass(t, 39000);
    assert.equal(said(note)[0], 'Overdue: it was due 6 minutes ago.');
    pass(t, 1000);
    assert.equal(said(note)[0], 'Overdue: it was due 7 minutes ago.');
    // Planned for another time now, this one's beside a time that isn't it any more.
    ctx.next = { at: at + HOUR, before: null, readAt: Date.now() };
    pass(t, MINUTE);
    assert.equal(said(note), null);
    onPage = [];
    pass(t, MINUTE);
});
test('the line is for the eye alone, and nothing in it moves by itself', () => {
    const note = nextRunNote(app(), 'a');
    assert.equal(note.childNodes[1].attributes.get('aria-hidden'), 'true');
    const css = readFileSync(new URL('../../src/styles/app.css', import.meta.url), 'utf8');
    const rules = [...css.matchAll(/^\.next-run[^{]*\{[^}]*\}/gmu)].map(([rule]) => rule);
    assert.ok(rules.length >= 3);
    for (const rule of rules)
        assert.doesNotMatch(rule, /transition|animation/u);
});
