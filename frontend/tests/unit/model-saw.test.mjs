// "What the model saw" in a run's evidence (WO-060): only for a live run's
// record; read only when asked; each state said plainly; each turn's words
// inert, hidden characters shown, thinking apart from the answer and closed.
// Over a minimal DOM that records listeners, so buttons can be pressed.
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
    listeners = new Map();
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.(); }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data) };
const { modelSaw, partsOf, NOTE_STARTS } = await import('../../dist/app/features/activity/model-saw.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const all = (node, predicate, found = []) => {
    if (node instanceof FakeElement && predicate(node))
        found.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            all(child, predicate, found);
    return found;
};
const tagged = (node, tag) => all(node, element => element.tagName === tag);
const pressed = (node, label) => {
    const button = all(node, element => element.tagName === 'button' && text(element) === label)[0];
    assert.ok(button, `no ${label} button`);
    button.fire('click');
};
/** A context whose runs port shows `trace` for thread `t-1`, and records loads. */
const context = trace => {
    const loads = [];
    return { loads, ctx: { runs: { has: id => id === 't-1', current: () => trace, load: id => loads.push(id) } } };
};
const turn = overrides => ({ number: 1, outcome: 'Answered', seconds: 3, kept: true, sent: [], tools: 0, thinking: '', answer: '', toolCalls: [], unread: '', ...overrides });
test('no section outside the live app, or for a record that isn\'t a run', () => {
    assert.equal(modelSaw({ runs: undefined }, 't-1'), null);
    assert.equal(modelSaw(context({ kind: 'unread' }).ctx, 'other'), null);
});
test('it is read only when asked, and a failure says why with a scoped retry', () => {
    const unread = context({ kind: 'unread' });
    const section = modelSaw(unread.ctx, 't-1');
    assert.equal(section.attributes.get('aria-label'), 'What the model saw');
    assert.match(text(section), /only you can open/);
    pressed(section, 'Show what the model saw');
    assert.deepEqual(unread.loads, ['t-1']);
    const failed = context({ kind: 'failed', detail: 'The connection closed.' });
    const shown = modelSaw(failed.ctx, 't-1');
    assert.match(text(shown), /The connection closed\./);
    pressed(shown, 'Try again');
    assert.deepEqual(failed.loads, ['t-1']);
    assert.match(text(modelSaw(context({ kind: 'none', detail: 'Hatchling kept no trace of this run.' }).ctx, 't-1')), /kept no trace/);
});
test('while it reads, it says how far it got, and only the skeleton is busy', () => {
    const section = modelSaw(context({ kind: 'loading', progress: 'Reading turn 2 of 5…' }).ctx, 't-1');
    assert.match(text(section), /Reading turn 2 of 5…/);
    const busy = all(section, element => element.attributes.get('aria-busy') === 'true');
    assert.equal(busy.length, 1);
    const status = all(section, element => element.attributes.get('role') === 'status');
    assert.equal(status.length, 1);
    assert.ok(!all(busy[0], element => element === status[0]).length, 'the status is outside the busy region');
});
test('Hatchling\'s note to the model is told apart from what you said', () => {
    const note = `${NOTE_STARTS[0]}: the run started 06:31.`;
    const user = text => partsOf({ role: 'user', text });
    const apart = [{ from: 'Hatchling’s note', text: note }, { from: 'You', text: 'Hi.\n\nTwo lines.' }];
    assert.deepEqual(user(`${note}\n\nHi.\n\nTwo lines.`), apart);
    assert.deepEqual(user(`${note}\nHi.\n\nTwo lines.`), apart, 'as an API that sends it in parts reads');
    assert.deepEqual(user(note), [{ from: 'Hatchling’s note', text: note }]);
    assert.deepEqual(user(`Hi. ${note}`), [{ from: 'You', text: `Hi. ${note}` }], 'only at the start');
    assert.deepEqual(partsOf({ role: 'tool', text: note }), [{ from: 'A tool’s result', text: note }]);
    const section = modelSaw(context({ kind: 'read', turns: [turn({ sent: [{ role: 'user', text: `${note}\n\nHi.` }] })] }).ctx, 't-1');
    const who = all(section, element => element.attributes.get('class') === 'model-saw-from').map(text);
    assert.deepEqual(who, ['Hatchling’s note', 'You']);
    // The words are the ones Hatchling sends.
    const source = ['hatchling-prompt/src/lib.rs', 'hatchling-agent/src/memory_claims.rs'].map(path => readFileSync(new URL(`../../../crates/${path}`, import.meta.url), 'utf8'));
    NOTE_STARTS.forEach((start, at) => assert.ok(source[at].includes(`"${start}`), start));
});
test('each turn: what was sent, the instructions closed, thinking apart and closed, the answer, and what it asked to run', () => {
    const { ctx, loads } = context({ kind: 'read', turns: [
            turn({ sent: [{ role: 'system', text: 'Be kind.' }, { role: 'user', text: 'What is 37 * 41?' }], tools: 18, thinking: 'Multiply them.', toolCalls: [{ name: 'run', arguments: '{"command":["python3"]}' }] }),
            turn({ number: 2, seconds: 1, sent: [{ role: 'tool', text: 'stdout: 1517' }, { role: 'other', text: 'x' }], tools: 1, answer: 'It is 1517.' }),
            turn({ number: 3, outcome: 'No reply came', kept: false }),
            turn({ number: 4, unread: 'What the model answered couldn’t be read.' }),
        ] });
    const section = modelSaw(ctx, 't-1');
    const turns = tagged(section, 'ol')[0].childNodes;
    assert.equal(turns.length, 4);
    const summaries = turns.map(item => text(tagged(item, 'summary')[0]));
    assert.deepEqual(summaries, ['Call 1: Answered, 3 seconds', 'Call 2: Answered, 1 second', 'Call 3: No reply came, 3 seconds', 'Call 4: Answered, 3 seconds']);
    const first = turns[0];
    const inner = tagged(first, 'details').slice(1).map(item => text(tagged(item, 'summary')[0]));
    assert.deepEqual(inner, ['The agent’s instructions (8 characters)', 'What it thought'], 'the instructions and the thinking are closed until asked');
    assert.equal(all(first, element => element.attributes.has('open')).length, 0);
    assert.match(text(first), /You.*What is 37 \* 41\?/s);
    assert.match(text(first), /offered 18 tools/);
    assert.match(text(first), /It asked to run.*run.*python3/s);
    assert.match(text(turns[1]), /A tool’s result.*stdout: 1517/s);
    assert.match(text(turns[1]), /other.*x/s, 'a role it doesn\'t know is named as sent');
    assert.match(text(turns[1]), /offered 1 tool\./);
    assert.match(text(turns[1]), /It answered.*It is 1517\./s);
    assert.match(text(turns[2]), /past the trace’s bounds/);
    assert.match(text(turns[3]), /couldn’t be read/);
    pressed(section, 'Read it again');
    assert.deepEqual(loads, ['t-1']);
});
test('the model\'s words are inert, in their own direction, with hidden characters shown', () => {
    const { ctx } = context({ kind: 'read', turns: [turn({ answer: 'safe‮evil' })] });
    const section = modelSaw(ctx, 't-1');
    const isolated = tagged(section, 'bdi');
    assert.ok(isolated.length >= 1);
    assert.match(text(section), /safe⟨U\+202E⟩evil/);
    assert.equal(tagged(section, 'button').length, 1, 'only the page\'s own control');
});
test('a trace with no calls says so', () => {
    assert.match(text(modelSaw(context({ kind: 'read', turns: [] }).ctx, 't-1')), /holds no calls/);
});
