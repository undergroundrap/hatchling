// The search finds the Library's files by name (#612): those the agent gave,
// and those the owner gave it, each opened where it is. What wasn't listed
// is said not to be searched. Over a minimal DOM that records listeners.
import test, { beforeEach } from 'node:test';
import assert from 'node:assert/strict';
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
    dataset = {};
    classList = { toggle() { } };
    value = '';
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector(selector) { return findAll(this, element => element.tagName === selector)[0] ?? null; }
    querySelectorAll(selector) { return selector === '[role="option"]' ? options(this) : []; }
    scrollIntoView() { looked.push(this); }
    /** Where a result's row is in its list, as each is 49 px high. */
    get offsetTop() { return Number(/^search-option-(\d+)$/.exec(this.getAttribute('id'))?.[1] ?? 0) * 49; }
    scrollTop = 0;
    focus() { focused.push(this); }
    fire(name, event = {}) { this.listeners.get(name)?.({ preventDefault() { }, ...event }); }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    get textContent() { return text(this); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
};
const options = (root) => findAll(root, element => element.getAttribute('role') === 'option');
let focused = [];
let looked = [];
/** The page as drawn: what's looked for in it is found by its id, or as a card of the inbox. */
let drawn = new FakeElement('main');
globalThis.Node = FakeNode;
/** The window: what waits for its next frame, and who listens. */
const frames = new Map();
const pointers = new Map();
globalThis.window = {
    requestAnimationFrame(callback) { frames.set(frames.size + 1, callback); return frames.size; },
    cancelAnimationFrame(handle) { frames.delete(handle); },
    addEventListener(name, handler) { pointers.set(name, handler); },
    removeEventListener(name, handler) {
        if (pointers.get(name) === handler)
            pointers.delete(name);
    },
};
/** Runs what waits for the next frame, and says how many did. */
const nextFrame = () => { const waiting = [...frames.values()]; frames.clear(); waiting.forEach(run => run()); return waiting.length; };
globalThis.requestAnimationFrame = () => 0;
globalThis.setInterval = () => 0;
globalThis.document = {
    createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'),
    activeElement: null, body: null, querySelector: () => null,
    getElementById: id => findAll(drawn, element => element.getAttribute('id') === id)[0] ?? null,
    querySelectorAll: selector => selector === '[data-inbox]' ? findAll(drawn, element => element.getAttribute('data-inbox') !== null).map(element => Object.assign(element, { dataset: { inbox: element.getAttribute('data-inbox') } })) : [],
};
const { openSearch, searchRow } = await import('../../dist/app/features/search/search.js');
const { renderLibrary } = await import('../../dist/app/features/library/library.js');
const FILE = { id: 'f1', name: 'garden-plan.pdf', bytes: 2048, sha256: 'ab', keptAt: '2026-12-01T09:00:00Z', reply: 'run-1', conversation: 1 };
const FOLDER = { id: 'd1', name: 'garden-photos', files: 3, bytes: 4096, sha256: 'cd', leftOut: { links: 0, mounts: 0, others: 0 }, keptAt: '2026-12-02T00:00:00Z', reply: 'run-2', conversation: 1 };
const STANDING = { files: 2, fileLimit: 64, bytes: 2048, byteLimit: 268435456, given: 1, givenLimit: 16, off: false, filesInAll: 1, filesInAllLimit: 4096, read: 2048, readLimit: 134217728, conversation: 1 };
const given = (files = [FILE], folders = [FOLDER]) => ({ kind: 'read', files, folders, unnamed: [], standing: STANDING });
const inbox = (files = [{ name: '0001-seeds.csv', bytes: 100 }, { name: '0002-garden.txt', bytes: 300 }]) => ({ kind: 'read', files });
beforeEach(() => {
    frames.clear();
    pointers.clear();
    focused = [];
    looked = [];
    drawn = new FakeElement('main');
});
/** The app live, its two lists as `lists` says now: what it was asked is recorded. */
function app(lists = { given: given(), inbox: inbox() }) {
    const [went, toasts, dialogs] = [[], [], []];
    const ctx = {
        went, toasts, dialogs, lists,
        state: { mode: 'live', chats: [{ id: 'main', title: 'Main chat', archived: false }], messages: [], artifacts: [], goals: [], memory: [{ id: 'm1', kind: 'memory', title: 'Their garden faces north.', body: 'Their garden faces north.' }] },
        ui: { recentChatIds: ['main'], libraryLayout: 'grid', libraryFilter: 'all', librarySort: 'opened', navSearch: '', selectionMode: false, selectedArtifacts: new Set(), keptFilter: 'work', memoryFilter: 'profile' },
        connection: 'ready', histories: {}, listeners: new Set(),
        adapter: { subscribe: listener => { ctx.listeners.add(listener); return () => ctx.listeners.delete(listener); } },
        /** The app is told that something changed, as each adapter tells it. */
        changed: () => {
            for (const listener of ctx.listeners)
                listener();
        },
        delivery: { get connection() { return { kind: ctx.connection, detail: '' }; }, history: id => ({ phase: ctx.histories[id] ?? 'ready', hasCache: false, detail: '' }) },
        goals: { listed: () => lists.goals ?? 'read' },
        memoryDetails: { listed: () => lists.memory ?? 'read' },
        agentFiles: { current: () => lists.given, downloading: () => false, downloadProgress: () => null, chosen: () => new Set(), look: () => undefined, closeLook() { }, clearChosen() { } },
        inbox: { current: () => lists.inbox },
        render() { },
        navigate: (route, detail) => {
            went.push(detail === undefined ? route : `${route}/${detail}`);
            ctx.ui.libraryFilter = detail ?? 'all';
            drawn = route === 'library' ? renderLibrary(ctx) : new FakeElement('main');
        },
        toast: (message, error) => toasts.push([message, error === true]),
        contentLoading: { read: () => ({ kind: 'idle' }) },
    };
    ctx.dialogs = {
        shown: dialogs,
        open: (title, content) => { const element = new FakeElement('dialog'); element.append(content); const ref = { title, element, content, closed: false, close: () => { ref.closed = true; element.fire('close'); } }; dialogs.push(ref); return ref; },
        confirm() { },
    };
    return ctx;
}
/** Opens the search over `ctx` and types `words`. */
function search(ctx, words) {
    openSearch(ctx);
    const dialog = ctx.dialogs.shown.at(-1).element;
    const input = findAll(dialog, element => element.getAttribute('id') === 'workspace-search')[0];
    input.value = words;
    input.fire('input');
    const row = (title) => options(dialog).find(option => option.getAttribute('aria-label') === title);
    return { dialog, input, row, titles: () => options(dialog).map(option => option.getAttribute('aria-label')), unsearched: () => text(findAll(dialog, element => element.getAttribute('class') === 'search-unsearched')[0]) };
}
test('files and folders the agent gave and files it was given are found by name, each saying which it is', () => {
    const { row, titles, unsearched } = search(app(), 'GARDEN');
    assert.deepEqual(titles().toSorted(), ['0002-garden.txt', 'Their garden faces north.', 'garden-photos', 'garden-plan.pdf']);
    assert.match(row('garden-plan.pdf').getAttribute('aria-description'), /^The agent gave you this file, 2 KB Library$/u);
    assert.match(row('garden-photos').getAttribute('aria-description'), /^The agent gave you this folder, 4 KB Library$/u);
    assert.match(row('0002-garden.txt').getAttribute('aria-description'), /^You gave the agent this file, 300 bytes Library$/u);
    assert.equal(unsearched(), '');
    // Only by its name, and nothing before there are words.
    assert.deepEqual(search(app(), '2 KB').titles(), []);
    assert.deepEqual(search(app(), '').titles(), ['Main chat']);
    // A name Hatchling never gives is no file of the Library.
    assert.deepEqual(search(app({ given: given([{ ...FILE, name: '../garden.exe' }], []), inbox: inbox([{ name: 'garden.txt', bytes: 1 }]) }), 'garden').titles(), ['Their garden faces north.']);
});
test('what the agent gave opens on the Library page, what Hatchling knows of it over its card', () => {
    const ctx = app();
    search(ctx, 'plan').row('garden-plan.pdf').fire('click');
    assert.deepEqual(ctx.went, ['library']);
    const [searching, details] = ctx.dialogs.shown;
    assert.equal(searching.closed, true);
    assert.equal(details.title, 'A file the agent gave you');
    assert.match(text(details.content), /^garden-plan\.pdf/u);
    // Closed, the keyboard is on its card.
    assert.equal(focused.at(-1).getAttribute('id'), 'given-open-f1');
    assert.equal(looked.at(-1), focused.at(-1));
    const folder = app();
    const found = search(folder, 'photos');
    found.input.fire('keydown', { key: 'Enter' });
    assert.equal(folder.dialogs.shown[1].title, 'A folder the agent gave you');
});
test('what the owner gave the agent is shown on its page, the keyboard on its card', () => {
    const ctx = app();
    search(ctx, 'seeds').row('0001-seeds.csv').fire('click');
    assert.deepEqual(ctx.went, ['library/inbox']);
    assert.equal(focused.at(-1).getAttribute('aria-label'), 'Actions for 0001-seeds.csv');
    assert.equal(looked.at(-1).getAttribute('data-inbox'), '0001-seeds.csv');
    assert.equal(ctx.dialogs.shown.length, 1, 'nothing opens one');
});
test('one gone since it was found is said to be', () => {
    for (const [words, title, gone, says] of [['plan', 'garden-plan.pdf', { given: given([], []) }, 'It isn’t in Hatchling’s Library any more.'], ['seeds', '0001-seeds.csv', { inbox: inbox([]) }, 'It isn’t in the agent’s inbox any more.']]) {
        focused = [];
        const ctx = app();
        const found = search(ctx, words).row(title);
        Object.assign(ctx.lists, gone);
        found.fire('click');
        assert.deepEqual(ctx.toasts, [[says, true]]);
        assert.equal(ctx.dialogs.shown.length, 1);
        assert.equal(focused.length, 1, 'only the search’s own field was given the keyboard');
    }
});
test('files not listed yet, or that couldn’t be, are said not to be searched, never not to be there', () => {
    const both = search(app({ given: { kind: 'failed', detail: 'x' }, inbox: { kind: 'unread' } }), 'nothing like it');
    assert.equal(both.unsearched(), 'Not searched, as Hatchling hasn’t listed them: files the agent gave you and files you gave the agent.');
    assert.equal(search(app({ given: given(), inbox: { kind: 'unread' } }), 'x').unsearched(), 'Not searched, as Hatchling hasn’t listed them: files you gave the agent.');
    assert.equal(search(app({ given: { kind: 'unread' }, inbox: inbox() }), '').unsearched(), '', 'nothing is searched yet');
    // The demo has neither list.
    assert.equal(search({ ...app(), agentFiles: undefined, inbox: undefined, goals: undefined, memoryDetails: undefined }, 'x').unsearched(), '');
});
test('a memory found is listed on the page, whatever kind the page last showed', () => {
    const ctx = app();
    search(ctx, 'north').row('Their garden faces north.').fire('click');
    assert.deepEqual(ctx.went, ['memory']);
    assert.equal(ctx.ui.keptFilter, 'all');
});
test('a hidden character in a file’s name shows, and is read aloud, by its code point', () => {
    const name = 'plan\u202Efdp.exe';
    for (const kind of ['given', 'inbox']) {
        const row = searchRow({ id: 'f', kind, title: name, preview: 'A file', time: 'Library', icon: 'file' }, 0, false);
        assert.ok(!text(row).includes('\u202E') && text(row).includes('U+202E'), text(row));
        assert.match(row.getAttribute('aria-label'), /202E/i);
    }
});
test('memory, goals and chats that weren’t read are said not to be searched, and what’s kept of them to be as last read', () => {
    const says = (change, lists = {}) => {
        const ctx = app({ given: given(), inbox: inbox(), ...lists });
        change(ctx);
        const found = search(ctx, 'nothing like it');
        assert.match(text(found.dialog), /No results for “nothing like it”/u);
        return found.unsearched();
    };
    const empty = ctx => { ctx.state.memory = []; };
    for (const memory of ['failed', 'unread'])
        assert.equal(says(empty, { memory }), 'Not searched, as Hatchling hasn’t listed them: your memory.', memory);
    assert.equal(says(() => { }, { memory: 'failed' }), 'Searched as last read, so newer ones may be missing: your memory.');
    // There's none on this install: nothing was missed.
    assert.equal(says(empty, { memory: 'off', goals: 'off' }), '');
    assert.equal(says(() => { }, { goals: 'failed' }), 'Not searched, as Hatchling hasn’t listed them: your goals.');
    assert.equal(says(ctx => { ctx.state.goals = [{ id: 'g', title: 'Run', description: '' }]; }, { goals: 'failed' }), 'Searched as last read, so newer ones may be missing: your goals.');
    assert.equal(says(ctx => { ctx.histories.main = 'error'; }), 'Not searched, as Hatchling hasn’t listed them: your chats.');
    // An archived chat isn't searched at all.
    assert.equal(says(ctx => { ctx.histories.old = 'error'; ctx.state.chats.push({ id: 'old', title: 'Old', archived: true }); }), '');
    // Not connected yet, and no longer.
    assert.equal(says(ctx => { ctx.connection = 'reconnecting'; empty(ctx); }, { given: { kind: 'unread' }, inbox: { kind: 'unread' }, goals: 'unread', memory: 'unread' }), 'Not searched, as Hatchling hasn’t listed them: your chats, files the agent gave you, files you gave the agent, your goals and your memory.');
    assert.equal(says(ctx => { ctx.connection = 'offline'; ctx.state.messages.push({ id: 'x', chatId: 'main', text: 'Hello' }); }), 'Searched as last read, so newer ones may be missing: your chats, files the agent gave you, files you gave the agent, your goals and your memory.');
});
test('a list that arrives while the search is open is searched too, with the keyboard, the choice and its place left alone', () => {
    const ctx = app({ given: { kind: 'unread' }, inbox: inbox() });
    ctx.state.goals = [{ id: 'g', title: 'Plant the garden', description: '', pulse: '' }];
    const { dialog, input, titles, unsearched } = search(ctx, 'garden');
    const list = findAll(dialog, element => element.getAttribute('id') === 'workspace-search-results')[0];
    const chosen = () => options(dialog).filter(option => option.getAttribute('aria-selected') === 'true').map(option => option.getAttribute('aria-label'));
    input.fire('keydown', { key: 'ArrowDown' });
    input.fire('keydown', { key: 'ArrowDown' });
    assert.deepEqual([titles().indexOf('Their garden faces north.'), chosen()], [2, ['Their garden faces north.']]);
    list.scrollTop = 40;
    ctx.lists.given = given();
    ctx.changed();
    ctx.changed();
    assert.equal(titles().length, 3, 'not before the next frame');
    assert.equal(nextFrame(), 1, 'and once, however much changed');
    assert.equal(titles().length, 5);
    assert.equal(unsearched(), '');
    assert.deepEqual(chosen(), ['Their garden faces north.']);
    assert.equal(input.getAttribute('aria-activedescendant'), 'search-option-4');
    assert.equal(list.scrollTop, 40 + 2 * 49, 'two rows came before it: it’s where it was in sight');
    assert.equal(input.value, 'garden');
    assert.equal(focused.length, 1, 'only as it opened');
    // Nothing new for it: nothing is drawn, so nothing is said again.
    const rows = options(dialog);
    ctx.changed();
    nextFrame();
    assert.ok(options(dialog).every((row, at) => row === rows[at]));
    // The one chosen has gone: the one in its place, or the last.
    ctx.state.memory = [];
    ctx.changed();
    nextFrame();
    assert.deepEqual(chosen(), ['Plant the garden']);
    // The owner's own typing starts at the top again.
    input.fire('input');
    assert.deepEqual(chosen(), [titles()[0]]);
});
test('nothing is drawn under a press, nor once the search is closed', () => {
    const ctx = app({ given: { kind: 'unread' }, inbox: inbox() });
    const { dialog, titles } = search(ctx, 'plan');
    assert.deepEqual(titles(), []);
    dialog.fire('pointerdown');
    ctx.lists.given = given();
    ctx.changed();
    assert.equal(nextFrame(), 0);
    pointers.get('pointerup')();
    assert.equal(nextFrame(), 1);
    assert.deepEqual(titles(), ['garden-plan.pdf']);
    ctx.lists.given = given([]);
    ctx.changed();
    ctx.dialogs.shown[0].close();
    assert.equal(nextFrame(), 0);
    assert.equal(ctx.listeners.size + pointers.size, 0);
});
