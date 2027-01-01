// The Schedule page shows which schedule works now, with a Stop for that run
// alone (#1584). Over a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    style = {};
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    focus() { }
    get parentElement() { return null; }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join(' ');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const flush = () => new Promise(resolve => setImmediate(resolve));
const job = (id, title) => ({ id, title, kind: 'time', schedule: 'Every day at 08:00', recurring: true, limit: 'May post in this chat', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'Wed 08:00' });
const cards = page => findAll(page, element => element.tagName === 'article');
const stops = node => findAll(node, element => element.tagName === 'button' && /^schedule-stop-/u.test(element.getAttribute('id') ?? ''));
/** An app with two schedules, of which those in `going` work now, by the name of the run. */
function app(going, more = {}) {
    const asked = [], said = [], drawn = { times: 0 };
    let answer;
    const attention = {
        items: () => [], listed: () => 'read',
        running: id => going[id] === undefined ? undefined : { run: going[id], since: 'Wed 09:02' },
        stopRun: (id, run) => { asked.push([id, run]); return new Promise(resolve => { answer = resolve; }); },
        ...more,
    };
    return {
        asked, said, drawn, attention, answer: result => answer(result),
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', goals: [], jobs: [job('sch-1', 'Rain check'), job('sch-2', 'News')] },
        ui: { scheduleFilter: 'all' },
        contentLoading: { read: () => ({ phase: 'ready', visible: false }) },
        dialogs: { open() { }, confirm: (...words) => said.push(words) },
        navigate() { }, render() { drawn.times++; }, toast: (...words) => said.push(words),
    };
}
test('the schedule that works now says so, since when, with Stop, and no other does', () => {
    const [working, resting] = cards(renderSchedule(app({ 'sch-1': 'run-1' })));
    assert.match(text(working), /Working now.*Started Wed 09:02.*Stop/u);
    assert.doesNotMatch(text(working), /Scheduled/u);
    assert.equal(stops(working).length, 1);
    assert.doesNotMatch(text(resting), /Working now|Started/u);
    assert.match(text(resting), /Scheduled/u);
    assert.equal(stops(resting).length, 0);
    for (const ctx of [app({}), app({ 'sch-1': 'run-1' }, { stopRun: undefined })])
        assert.equal(stops(renderSchedule(ctx)).length, 0);
});
test('Stop is a button the keyboard reaches, that says which schedule it’s for and hands the keyboard on to its card', () => {
    const [working] = cards(renderSchedule(app({ 'sch-1': 'run-1' })));
    const [stop] = stops(working);
    assert.equal(stop.getAttribute('aria-label'), 'Stop this run of Rain check');
    assert.equal(stop.getAttribute('disabled'), null);
    assert.equal(stop.getAttribute('data-focus-next'), 'schedule-card-sch-1 main');
    assert.equal(working.getAttribute('id'), 'schedule-card-sch-1');
    assert.equal(working.getAttribute('tabindex'), '-1');
});
test('Stop asks once for the run that was shown, says what came of it, and can be pressed again after', async () => {
    const ctx = app({ 'sch-1': 'run-1' });
    const [stop] = stops(renderSchedule(ctx));
    stop.listeners.get('click')();
    stop.listeners.get('click')();
    const [again] = stops(renderSchedule(ctx));
    assert.equal(again.getAttribute('aria-disabled'), 'true', 'it can’t be told that it’s on its way');
    again.listeners.get('click')();
    assert.deepEqual(ctx.asked, [['sch-1', 'run-1']]);
    ctx.answer({ ok: false, message: 'Hatchling can’t stop it right now, so the run goes on.' });
    await flush();
    assert.deepEqual(ctx.said, [['Hatchling can’t stop it right now, so the run goes on.', true]]);
    assert.ok(ctx.drawn.times >= 2);
    const [after] = stops(renderSchedule(ctx));
    assert.equal(after.getAttribute('aria-disabled'), null);
    after.listeners.get('click')();
    ctx.answer({ ok: true, message: 'Stopped.' });
    await flush();
    assert.deepEqual(ctx.said.at(-1), ['Stopped.', false]);
});
test('removing a schedule says that its run going on now stops', () => {
    const ctx = app({ 'sch-1': 'run-1' });
    const [remove] = findAll(renderSchedule(ctx), element => element.tagName === 'button' && /Remove schedule/u.test(text(element)));
    remove.listeners.get('click')({ preventDefault() { }, stopPropagation() { } });
    assert.match(ctx.said[0][1], /a run that’s going on now stops/u);
});
