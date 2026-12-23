// "Open result" on an answered idea: it's there when Hatchling named the run
// that answered it, and goes to the answer in the chat, or to the run's record
// when the chat no longer has it, or says that the app has neither.
import test from 'node:test';
import assert from 'node:assert/strict';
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
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    set id(value) { this.setAttribute('id', value); }
}
/** A message's row in the chat, as far as it is shown and focused. */
class FakeRow {
    did = [];
    classList = { add: name => this.did.push(name) };
    constructor(id) { this.id = id; }
    scrollIntoView(how) { this.did.push(how.block); }
    focus(how) { this.did.push(['focus', how.preventScroll]); }
}
let rows = [];
globalThis.innerWidth = 1400;
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null };
const { NOTHING_KEPT, ONLY_THE_RUN, STILL_LOADING, hasResult, openResult } = await import('../../dist/app/features/ideas/result.js');
const { renderIdeas } = await import('../../dist/app/features/ideas/ideas.js');
const { ideaOf } = await import('../../dist/app/adapters/live/ideas.js');
const { App } = await import('../../dist/app/app/controller.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const buttons = node => findAll(node, element => element.tagName === 'button');
const named = (node, label) => buttons(node).filter(element => text(element) === label);
const HERE = { message: { id: 'm-2', chatId: 'main' }, record: 'rec-1', loading: false };
/** The app as opening a result uses it, whose idea `idea-1` was answered as `answer` says, with Activity's records `records`. */
function app(answer, records = []) {
    const did = [];
    return {
        did,
        ideas: { current: () => ({ kind: 'read', suggesting: false }), answer: id => id === 'idea-1' ? answer : null, opened() { } },
        state: { threads: records.map(id => ({ id })), mode: 'live', ideas: [] },
        ui: { contextOpen: true, ideaFilter: 'active', ideaExamples: false },
        contentLoading: { read: () => ({ phase: 'ready' }) },
        dialogs: { open: (title, body) => { const ref = { title, body, close: () => did.push(['close', title]) }; did.push(['open', title, body]); return ref; } },
        navigate: (...where) => did.push(['navigate', ...where]),
        // The chat marks it as it draws it, and gives its row when it has it.
        showMessage: id => { did.push(['show', id]); return rows.find(row => row.id === id) ?? null; },
        openThread: id => did.push(['thread', id]),
        toast: (...said) => did.push(['toast', ...said]),
        delivery: { connection: { kind: 'ready' } },
        render() { },
        run: () => Promise.resolve({ ok: true, message: '' }),
    };
}
test('the page calls a part of life what Goals calls it', () => {
    const card = (id, state) => ideaOf({ suggestion_id: id, title: id, summary: 's', why: 'w', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state });
    const ctx = app(HERE);
    ctx.state.ideas = [card('idea-1', 'suggested'), { ...card('idea-2', 'suggested'), section: 'Career', domain: 'Career' }];
    ctx.ui.ideaFilter = 'suggested';
    const page = renderIdeas(ctx);
    assert.deepEqual(findAll(page, element => element.getAttribute('class') === 'idea-section-title').map(text), ['Health', 'Career']);
    named(page, 'idea-1')[0].listeners.get('click')();
    assert.match(text(ctx.did.at(-1)[2]), /^Health(?! &)/);
    assert.doesNotMatch(text(page), /fitness/);
});
test('the ring goes when another chat is opened, and stays while the same one is', () => {
    const drafts = { read: () => ({ text: 'A draft', attachments: [] }) };
    const made = Object.assign(Object.create(App.prototype), {
        ui: { chatId: 'main', shownMessage: 'm-2', recentChatIds: ['main'] },
        adapter: { getSnapshot: () => ({ chats: [{ id: 'main' }, { id: 'side' }] }) },
        delivery: { connection: { kind: 'ready' } }, drafts, saveComposer() { },
    });
    made.selectChat('main');
    assert.equal(made.ui.shownMessage, 'm-2');
    made.selectChat('side');
    assert.deepEqual([made.ui.chatId, made.ui.shownMessage], ['side', '']);
});
test('a result opens where it is: the answer in its chat, at its start, with the keyboard on it', () => {
    rows = [new FakeRow('m-1'), new FakeRow('m-2'), new FakeRow('m-3')];
    const ctx = app(HERE, ['rec-1']);
    openResult(ctx, 'idea-1');
    assert.deepEqual(ctx.did, [['navigate', 'chat', 'main'], ['show', 'm-2']], 'its chat, and no word more');
    assert.deepEqual(rows.map(row => row.did), [[], ['is-found', 'start', ['focus', true]], []]);
    // Beside a chat wide enough the side panel stays as it was; where it lies over the chat it goes. A row not drawn is no error.
    rows = [];
    for (const [width, before, after] of [[1400, true, true], [1101, true, true], [1100, true, false], [900, true, false], [1400, false, false], [1100, false, false]]) {
        globalThis.innerWidth = width;
        ctx.ui.contextOpen = before;
        openResult(ctx, 'idea-1');
        assert.equal(ctx.ui.contextOpen, after, `${width} wide, ${before ? 'open' : 'closed'} before`);
    }
    globalThis.innerWidth = 1400;
});
test('while the chat is still on its way, an answer that isn’t there yet isn’t said to be gone', () => {
    // Its record may have come first: the answer may still come, so it isn't gone to instead.
    for (const answer of [{ message: null, record: null, loading: true }, { message: null, record: 'rec-1', loading: true }]) {
        const early = app(answer, ['rec-1']);
        openResult(early, 'idea-1');
        assert.deepEqual(early.did, [['toast', STILL_LOADING]]);
    }
    assert.match(STILL_LOADING, /still loading/);
    // One that has come opens, whatever else is on its way.
    const come = app({ ...HERE, loading: true });
    openResult(come, 'idea-1');
    assert.deepEqual(come.did, [['navigate', 'chat', 'main'], ['show', 'm-2']]);
});
test('an answer the chat no longer has opens its run in Activity, and says why; one the app has nothing of says that', () => {
    const cleared = app({ message: null, record: 'rec-1', loading: false }, ['rec-0', 'rec-1']);
    openResult(cleared, 'idea-1');
    assert.deepEqual(cleared.did, [['toast', ONLY_THE_RUN], ['thread', 'rec-1']]);
    for (const [answer, records] of [[{ message: null, record: 'rec-1', loading: false }, ['rec-0']], [{ message: null, record: null, loading: false }, ['rec-0']], [null, []]]) {
        const gone = app(answer, records);
        openResult(gone, 'idea-1');
        assert.deepEqual(gone.did, [['toast', NOTHING_KEPT, true]]);
    }
    assert.match(NOTHING_KEPT, /isn’t in the app any more/);
});
test('an idea has a result once Hatchling names the run that answered it, on its row and in its dialog', () => {
    assert.equal(hasResult(app(HERE), 'idea-1'), true);
    assert.equal(hasResult(app({ message: null, record: null, loading: false }), 'idea-1'), true, 'one that is gone is said to be');
    assert.equal(hasResult(app(HERE), 'idea-2'), false);
    assert.equal(hasResult({ ideas: undefined }, 'idea-1'), false, 'a preview has none');
    const card = (id, state) => ideaOf({ suggestion_id: id, title: id, summary: 's', why: 'w', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state });
    const ctx = app(HERE);
    ctx.state.ideas = [card('idea-1', 'answered'), card('idea-2', 'answered'), card('idea-3', 'started')];
    rows = [];
    const articles = findAll(renderIdeas(ctx), element => element.getAttribute('data-idea-state') !== null);
    assert.deepEqual(articles.map(row => named(row, 'Open result').length), [1, 0, 0]);
    named(articles[0], 'Open result')[0].listeners.get('click')();
    assert.deepEqual(ctx.did, [['navigate', 'chat', 'main'], ['show', 'm-2']]);
    // In its dialog it comes first, and starting it again is still there.
    const dialog = (row, id) => {
        named(row, id)[0].listeners.get('click')();
        return ctx.did.at(-1)[2];
    };
    const answered = dialog(articles[0], 'idea-1');
    const variant = label => named(answered, label)[0].getAttribute('class');
    assert.match(variant('Open result'), /primary/);
    assert.match(variant('Let’s do this'), /secondary/);
    assert.match(text(answered), /“Let’s do this” starts another conversation/);
    named(answered, 'Open result')[0].listeners.get('click')();
    assert.deepEqual(ctx.did.slice(-3), [['close', 'idea-1'], ['navigate', 'chat', 'main'], ['show', 'm-2']]);
    const started = dialog(articles[2], 'idea-3');
    assert.equal(named(started, 'Open result').length, 0);
    assert.match(named(started, 'Let’s do this')[0].getAttribute('class'), /primary/);
    assert.match(text(started), /This starts a new conversation/);
    assert.doesNotMatch(text(started), /another conversation/);
    // Set aside, its answer is still where it was: the row and the dialog both say so, and starting it waits for Restore.
    ctx.state.ideas = [card('idea-1', 'dismissed'), card('idea-2', 'dismissed')];
    ctx.ui.ideaFilter = 'dismissed';
    const aside = findAll(renderIdeas(ctx), element => element.getAttribute('data-idea-state') !== null);
    assert.deepEqual(aside.map(row => named(row, 'Open result').length), [1, 0]);
    assert.deepEqual(['idea-1', 'idea-2'].map((id, at) => {
        const shown = dialog(aside[at], id);
        assert.match(text(shown), /Restore this idea/);
        return ['Open result', 'Let’s do this'].map(label => named(shown, label).length);
    }), [[1, 0], [0, 0]]);
});
