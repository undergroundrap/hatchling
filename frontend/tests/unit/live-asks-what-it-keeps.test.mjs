// The live app over a fake transport, its pages on a minimal DOM (#1383): what
// the goal form asks is what Hatchling keeps and shows again, and an empty
// Library names only what can come to it.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME } from '../../dist/app/adapters/live/fixtures.js';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
    replaceChildren(...nodes) { this.childNodes = nodes; }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    focus() { }
    fire(name) { this.listeners.get(name)({ preventDefault() { } }); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
/** A form's fields, as its submit reads them. */
class FakeFormData {
    constructor(form) { this.fields = findAll(form, element => element.getAttribute('name') !== null); }
    get(name) { return this.fields.find(field => field.getAttribute('name') === name)?.value ?? null; }
}
globalThis.Node = FakeNode;
globalThis.FormData = FakeFormData;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { renderGoals, openGoal } = await import('../../dist/app/features/goals/goals.js');
const { renderLibrary } = await import('../../dist/app/features/library/library.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const buttons = node => findAll(node, element => element.tagName === 'button').map(text);
const press = (node, label) => {
    const found = findAll(node, element => element.tagName === 'button' && text(element) === label);
    assert.equal(found.length, 1, `${label}: ${found.length} of them`);
    found[0].fire('click');
};
const flush = () => new Promise(resolve => setImmediate(resolve));
const GOAL = { id: 'g1', title: '', detail: '', state: 'open', created_at: 1793707200, updated_at: 1793707200 };
const STANDING = { files: 0, file_limit: 64, bytes: 0, byte_limit: 268435456, given: 0, given_limit: 16, off: false, files_in_all: 0, files_in_all_limit: 4096, read: 0, read_limit: 134217728, conversation: 1 };
/** The live app, connected, with `mode` its own unless a demo's is asked for. */
function app(mode) {
    const sent = [];
    let handlers;
    const adapter = new LiveAdapter({ connect(to) { handlers = to; }, send(frame) { sent.push(JSON.parse(frame)); }, close() { }, wait: () => () => { } }, 'test-ui');
    handlers.opened();
    handlers.received(JSON.stringify(SAMPLE_WELCOME));
    const dialogs = [];
    const went = [];
    const ctx = {
        get state() { return { ...adapter.getSnapshot(), mode: mode ?? adapter.getSnapshot().mode }; },
        ui: { goalFilter: 'active', goalExamples: true, libraryFilter: 'all', librarySort: 'opened', libraryLayout: 'grid', navSearch: '', selectionMode: false, selectedArtifacts: new Set() },
        agentFiles: adapter.agentFiles,
        contentLoading: { read: () => ({ phase: 'ready' }) },
        dialogs: { open: (title, body) => { const ref = { title, body, closed: false, close() { ref.closed = true; } }; dialogs.push(ref); return ref; } },
        render() { },
        navigate: (...to) => went.push(to),
        toast() { },
        run: command => adapter.execute(command),
    };
    const last = op => sent.filter(frame => frame.action?.action === 'manage_goals' && frame.action.op.op === op).at(-1);
    const give = async (frame, result) => { handlers.received(JSON.stringify({ type: 'action_result', request_id: frame.request_id, result })); await flush(); };
    const answer = (op, outcome) => give(last(op), { result: 'goals', outcome });
    const emptyLibrary = () => give(sent.findLast(frame => frame.action?.action === 'list_library'), { result: 'library', files: [], folders: [], removed: [], standing: STANDING });
    return { ctx, dialogs, went, last, answer, emptyLibrary };
}
/** Answers the question the form asks now, and goes on. */
function reply(dialog, words, next) {
    const [form] = findAll(dialog.body, element => element.tagName === 'form');
    findAll(form, element => element.getAttribute('name') === 'answer')[0].value = words;
    assert.ok(buttons(form).includes(next), buttons(form).join(', '));
    form.fire('submit');
}
test('every question a new goal is asked has its answer kept, and shown again on the goal', async () => {
    const { ctx, dialogs, last, answer } = app();
    await answer('list', { result: 'listed', goals: [] });
    const page = renderGoals(ctx);
    press(findAll(page, element => element.getAttribute('class') === 'goal-categories')[0], 'New goal');
    const [form] = dialogs;
    const asked = [];
    const ask = () => asked.push(...findAll(form.body, element => element.tagName === 'h3').map(text));
    ask();
    reply(form, 'Run a 10k', 'Continue');
    ask();
    reply(form, 'Under an hour', 'Create goal');
    assert.deepEqual(asked, ['What would you like to work toward?', 'What would a useful result look like?']);
    const { op } = last('create').action;
    assert.deepEqual(op, { op: 'create', title: 'Run a 10k', detail: 'Under an hour' });
    await answer('create', { result: 'saved', goal: { ...GOAL, title: op.title, detail: op.detail } });
    await answer('list', { result: 'listed', goals: [{ ...GOAL, title: op.title, detail: op.detail }] });
    assert.equal(form.closed, true);
    assert.match(text(renderGoals(ctx)), /Run a 10k/);
    openGoal(ctx, 'g1');
    assert.equal(dialogs[1].title, 'Run a 10k');
    assert.match(text(dialogs[1].body), /Under an hour/);
});
test('no page or form of the live app names a part of life, and the way back stops at the first question', async () => {
    const { ctx, dialogs, answer } = app();
    await answer('list', { result: 'listed', goals: [{ ...GOAL, title: 'Run a 10k' }] });
    const page = renderGoals(ctx);
    press(findAll(page, element => element.getAttribute('class') === 'goal-categories')[0], 'New goal');
    const [form] = dialogs;
    const said = [text(page), text(form.body)];
    assert.deepEqual(buttons(form.body), ['Continue']);
    reply(form, 'Read more', 'Continue');
    said.push(text(form.body));
    press(form.body, 'Back');
    assert.deepEqual(buttons(form.body), ['Continue']);
    openGoal(ctx, 'g1');
    said.push(text(dialogs[1].body));
    for (const words of said)
        assert.doesNotMatch(words, /Which part of life|Something else|Interests|Health|Relationships|Finance|Career|Productivity/);
});
test('the demo still asks which part of life a goal is for, and keeps it on the way', () => {
    const { ctx, dialogs } = app('scripted');
    const page = renderGoals(ctx);
    const [section] = findAll(page, element => element.getAttribute('class') === 'goal-categories');
    assert.deepEqual(buttons(section), ['Health', 'Relationships', 'Finance', 'Career', 'Interests', 'Productivity', 'Something else']);
    press(section, 'Career');
    assert.match(text(dialogs[0].body), /^Career/);
    press(dialogs[0].body, 'Back');
    assert.match(text(dialogs[0].body), /^START WITH WHAT MATTERSWhich part of life is this for\?/);
});
test('an empty Library names what can come to it: what the agent gave, and never a build', async () => {
    const { ctx, went, emptyLibrary } = app();
    await emptyLibrary();
    assert.deepEqual(ctx.state.artifacts, []);
    const shown = filter => { ctx.ui.libraryFilter = filter; return renderLibrary(ctx); };
    assert.match(text(shown('all')), /Files and folders the agent gives you in the chat show here\./);
    assert.doesNotMatch(text(shown('all')), /build/i);
    for (const filter of ['documents', 'images']) {
        const page = shown(filter);
        assert.match(text(page), /Nothing here\.Files and folders the agent gives you in the chat show in All artifacts\./);
        assert.doesNotMatch(text(page), /build|yet/i);
        press(page, 'Go to All artifacts');
    }
    assert.deepEqual(went, [['library', 'all'], ['library', 'all']]);
});
