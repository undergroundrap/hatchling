// A script on a schedule as its owner sees it (WO-079): whole on its card,
// whole again in Schedules, and why it can't be shown when it can't. Over a
// minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
    prepend(...nodes) { this.childNodes.unshift(...nodes); }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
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
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), getElementById: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { programLines, reviewFields } = await import('../../dist/app/features/approvals/fields.js');
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { openJobDetail } = await import('../../dist/app/features/context/schedules.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const named = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
const flush = () => new Promise(resolve => setImmediate(resolve));
const code = node => findAll(node, element => element.tagName === 'code').map(text);
const lines = node => findAll(node, element => element.tagName === 'li').map(text);
const JOB = { id: 'sch-1', title: 'Rain check', kind: 'time', schedule: 'Every day at 08:00', recurring: true, limit: 'Runs a script you approved', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'Wed 08:00' };
/** An app with one schedule, whose broker says `script` of it and reads it back as `shown`. */
function app(script, shown, asked = []) {
    const opened = [], said = [];
    const attention = { items: () => [], listed: () => 'read', script: id => id === JOB.id ? script : undefined, readScript: id => { asked.push(id); return Promise.resolve(shown); } };
    return {
        opened, said, attention,
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', goals: [], jobs: [JOB] },
        ui: { scheduleFilter: 'all' },
        contentLoading: { read: () => ({ phase: 'ready', visible: false }) },
        dialogs: { open: (title, body) => { opened.push({ title, body }); return { title, body, close() { } }; }, confirm() { } },
        navigate() { }, render() { }, toast: (...words) => said.push(words),
    };
}
test('a program on a card is every line of it, numbered, and what is hidden in it is shown', () => {
    const program = 'import json\n\n# <b>x</b> [Approve](https://x.example)\n\tprint(1)\n';
    const card = reviewFields([{ label: 'The script, all of it: 4 lines', value: program, source: 'agent', code: true }, { label: 'When', value: 'line one\nline two', source: 'broker' }]);
    assert.deepEqual(lines(card), ['import json', '', '# <b>x</b> [Approve](https://x.example)', '\tprint(1)']);
    const [list] = findAll(card, element => element.tagName === 'ol');
    assert.equal(list.getAttribute('aria-label'), 'The script, all of it: 4 lines');
    // Nothing folds it away or holds part of it back.
    assert.equal(findAll(card, element => ['details', 'button', 'summary'].includes(element.tagName)).length, 0);
    assert.match(text(card), /line one\nline two/u, 'a field that is no program is shown as before');
    assert.deepEqual(lines(programLines(`a${String.fromCodePoint(0x202e)}b`, 'x')), ['a⟨U+202E⟩b']);
    assert.deepEqual(lines(programLines('a\n\n', 'x')), ['a', ''], 'only the end of the last line is no line');
    const long = Array.from({ length: 1000 }, (_, at) => `print(${at})`);
    assert.deepEqual(lines(programLines(long.join('\n'), 'x')), long, 'a long one is cut');
});
test('Schedules says which file a script was taken from, and reads the approved copy back', async () => {
    const asked = [];
    const ctx = app({ file: '/workspace/rain.py', isStopped: false }, { kind: 'script', text: 'print(1)\nprint(2)\n' }, asked);
    const page = renderSchedule(ctx);
    assert.match(text(page), /Runs the copy you approved of \/workspace\/rain\.py\./u);
    named(page, 'Show script').listeners.get('click')();
    await flush();
    openJobDetail(ctx, JOB.id);
    named(ctx.opened[1].body, 'Show script').listeners.get('click')();
    await flush();
    assert.deepEqual(asked, [JOB.id, JOB.id]);
    assert.deepEqual([ctx.opened[0].title, code(ctx.opened[0].body)], ['The script you approved', ['print(1)', 'print(2)']]);
    assert.deepEqual(code(ctx.opened[2].body), ['print(1)', 'print(2)']);
    assert.deepEqual(ctx.said, []);
});
test('a script that can’t be shown says why, and an agent’s schedule has none to show', async () => {
    const why = 'The copy you approved is missing.';
    const ctx = app({ file: '/workspace/rain.py', isStopped: true }, { kind: 'none', why });
    named(renderSchedule(ctx), 'Show script').listeners.get('click')();
    await flush();
    assert.deepEqual([ctx.said, ctx.opened], [[[why, true]], []]);
    assert.equal(named(renderSchedule(app(undefined)), 'Show script'), undefined);
    const older = app({ file: '/workspace/rain.py', isStopped: false });
    delete older.attention.readScript;
    assert.equal(named(renderSchedule(older), 'Show script'), undefined);
});
