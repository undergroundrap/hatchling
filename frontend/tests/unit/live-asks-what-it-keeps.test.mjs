// The live app over a fake transport, its pages on a minimal DOM (#1383): what
// the goal form asks is what Hatchling keeps and shows again, and an empty
// Library names only what can come to it. The demo's own stay as they are.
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
    // By tags alone.
    querySelector(selector) { return findAll(this, element => element !== this && selector.split(',').includes(element.tagName))[0] ?? null; }
    focus() { }
    get id() { return this.getAttribute('id'); }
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
const { icon } = await import('../../dist/app/components/icons.js');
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
        delivery: { connection: { kind: 'ready', detail: '' } },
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
test('a goal\'s field is named by the question over it, and its row by a plus', async () => {
    const live = app();
    await live.answer('list', { result: 'listed', goals: [] });
    const demo = app('scripted');
    const [row] = findAll(renderGoals(live.ctx), element => element.getAttribute('class') === 'goal-categories');
    const drawn = node => findAll(node, element => element.tagName === 'svg').map(symbol => JSON.stringify(symbol.childNodes));
    assert.equal(drawn(row)[0], JSON.stringify(icon('plus').childNodes));
    assert.notEqual(drawn(row)[0], JSON.stringify(icon('goal').childNodes));
    press(row, 'New goal');
    press(findAll(renderGoals(demo.ctx), element => element.getAttribute('class') === 'goal-categories')[0], 'Career');
    const name = body => {
        const field = body.querySelector('input,textarea');
        const ids = field.getAttribute('aria-labelledby').split(' ');
        return ids.map(id => text(findAll(body, element => element.id === id)[0])).join(' ');
    };
    const [liveForm, demoForm] = [live.dialogs[0], demo.dialogs[0]];
    const asked = form => [name(form.body), text(form.body.querySelector('h3'))];
    assert.deepEqual(asked(liveForm), ['What would you like to work toward? Your answer', 'What would you like to work toward?']);
    reply(liveForm, 'Run a 10k', 'Continue');
    assert.deepEqual(asked(liveForm), ['What would a useful result look like? Your answer', 'What would a useful result look like?']);
    // The demo asks for a date too, as it did.
    assert.equal(name(demoForm.body), 'What would you like to work toward? Your answer');
    reply(demoForm, 'A new job', 'Continue');
    assert.equal(name(demoForm.body), 'What would a useful result look like? Your answer');
    reply(demoForm, 'One I like', 'Continue');
    assert.equal(name(demoForm.body), 'Is there a date you’re working toward? Optional due date');
    assert.equal(demoForm.body.querySelector('input').getAttribute('type'), 'date');
    assert.deepEqual(buttons(demoForm.body), ['Back', 'Create goal']);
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
    for (const [filter, named] of [['documents', 'Documents'], ['images', 'Pictures']]) {
        const page = shown(filter);
        assert.match(text(page), new RegExp(`No ${named.toLowerCase()} here\\.${named} the agent gives you in the chat show here\\. Everything it gave you is in All artifacts\\.`));
        assert.doesNotMatch(text(page), /build|yet/i);
        press(page, 'Go to All artifacts');
    }
    assert.deepEqual(went, [['library', 'all'], ['library', 'all']]);
});
test('the demo\'s empty Library points to its own button, and Trash to nothing else', () => {
    const { ctx } = app('scripted');
    ctx.agentFiles = undefined;
    for (const filter of ['all', 'documents', 'trash']) {
        ctx.ui.libraryFilter = filter;
        const page = renderLibrary(ctx);
        assert.match(text(page), /Nothing here yet\.Create an artifact using the button above\./);
        assert.ok(buttons(page).includes('Create an artifact'));
        assert.equal(buttons(page).includes('Go to All artifacts'), false);
    }
});
