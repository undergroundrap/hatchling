// The search finds the Library's files by name (#612): those the agent gave,
// and those the owner gave it, each opened where it is. What wasn't listed
// is said not to be searched. Over a minimal DOM that records listeners.
import test, { beforeEach } from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    parent = null;
    append(...nodes) {
        for (const node of nodes)
            this.insertBefore(node, null);
    }
    insertBefore(node, before) {
        node.remove();
        this.childNodes.splice(before === null ? this.childNodes.length : this.childNodes.indexOf(before), 0, node);
        node.parent = this;
    }
    remove() {
        this.parent?.childNodes.splice(this.parent.childNodes.indexOf(this), 1);
        this.parent = null;
    }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    classList = { toggle: (name, on) => this.setAttribute('class', on ? `search-result ${name}` : 'search-result ') };
    get id() { return this.getAttribute('id'); }
    value = '';
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector(selector) { return findAll(this, element => element.tagName === selector)[0] ?? null; }
    querySelectorAll(selector) { return selector === '[role="option"]' ? options(this) : []; }
    scrollIntoView() { looked.push(this); }
    /** Where it is in the dialog, as a page says it: the list is some way down, and each row in it 49 px high. */
    get offsetTop() { return this.getAttribute('role') === 'option' ? this.parent.offsetTop + this.parent.childNodes.indexOf(this) * 49 : 500; }
    offsetHeight = 49;
    clientHeight = 98;
    scrollTop = 0;
    focus() { focused.push(this); document.activeElement = this; }
    /** Whether the browser still does what it does by itself. */
    fire(name, event = {}) { let does = true; this.listeners.get(name)?.({ preventDefault() { does = false; }, ...event }); return does; }
    get children() { return this.childNodes; }
    contains(node) { return findAll(this, element => element === node).length > 0; }
    get textContent() { return text(this); }
    set textContent(value) { said.push(value); this.childNodes = []; this.append(new FakeText(value)); }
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
/** Every text an element was given since it was drawn, and what waits for a time. */
let said = [];
const timers = new Map();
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
    setTimeout(run, after) { timers.set(timers.size + 1, { run, after }); return timers.size; },
    clearTimeout(handle) { timers.delete(handle); },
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
const { watchPresses } = await import('../../dist/app/components/press.js');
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
    timers.clear();
    document.activeElement = null;
    focused = [];
    said = [];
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
        connection: 'ready', histories: {}, standings: {}, listeners: new Set(), heard: new Set(), asked: [], fresh: true,
        adapter: { subscribe: listener => { ctx.listeners.add(listener); return () => ctx.listeners.delete(listener); } },
        /** The app is told that something changed, as each adapter tells it. */
        changed: () => {
            for (const listener of ctx.listeners)
                listener();
        },
        /** The connection or a chat's history changed: no adapter says so. */
        connected: (kind) => {
            ctx.connection = kind;
            for (const listener of ctx.heard)
                listener();
        },
        delivery: { subscribe: listener => { ctx.heard.add(listener); return () => ctx.heard.delete(listener); }, get connection() { return { kind: ctx.connection, detail: '' }; }, history: id => ({ phase: ctx.histories[id] ?? 'ready', hasCache: false, detail: '' }), standing: id => ctx.standings[id] ?? 'read' },
        goals: { listed: () => lists.goals ?? 'read', fresh: () => ctx.fresh, opened: async () => { ctx.asked.push('goals'); } },
        memoryDetails: { listed: () => lists.memory ?? 'read', unreadable: () => lists.unreadable ?? 0, fresh: () => ctx.fresh },
        agentFiles: { current: () => lists.given, fresh: () => ctx.fresh, downloading: () => false, downloadProgress: () => null, chosen: () => new Set(), look: () => undefined, closeLook() { }, clearChosen() { } },
        inbox: { waiting: () => [], waitingUnread: () => 0, waitingFailed: () => false, held: () => undefined, current: () => lists.inbox, fresh: () => ctx.fresh, opened: async () => { ctx.asked.push('inbox'); } },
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
    assert.equal(both.unsearched(), 'Not searched, as Hatchling hasn’t listed them: files the agent gave you and files you gave the agent. Searched only as far as Hatchling has sent them: your chats.');
    assert.equal(search(app({ given: given(), inbox: { kind: 'unread' } }), 'x').unsearched(), 'Not searched, as Hatchling hasn’t listed them: files you gave the agent. Searched only as far as Hatchling has sent them: your chats.');
    assert.equal(search(app({ given: { kind: 'unread' }, inbox: inbox() }), '').unsearched(), '', 'nothing is searched yet');
    // The demo has none of the lists, and has its chats whole once they've loaded.
    const demo = app();
    Object.assign(demo, { agentFiles: undefined, inbox: undefined, goals: undefined, memoryDetails: undefined });
    demo.state.mode = 'scripted';
    const found = search(demo, 'x');
    assert.equal(found.unsearched(), '');
    demo.histories.main = 'error';
    demo.connected('ready');
    nextFrame();
    assert.equal(found.unsearched(), 'Not searched, as Hatchling hasn’t listed them: your chats.');
    // An archived chat isn't searched at all.
    demo.histories = { old: 'error' };
    demo.state.chats.push({ id: 'old', title: 'Old', archived: true });
    demo.connected('ready');
    nextFrame();
    assert.equal(found.unsearched(), '');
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
    const PART = 'Searched only as far as Hatchling has sent them: your chats.';
    for (const memory of ['failed', 'unread'])
        assert.equal(says(empty, { memory }), `Not searched, as Hatchling hasn’t listed them: your memory. ${PART}`, memory);
    assert.equal(says(() => { }, { unreadable: 1 }), `Some of your memory can’t be read, so it wasn’t searched. ${PART}`);
    assert.equal(says(() => { }, { memory: 'failed' }), `Searched as last read, so newer ones may be missing: your memory. ${PART}`);
    // Read, and there was none: that's not a list that Hatchling never gave.
    assert.equal(says(ctx => { empty(ctx); ctx.state.goals = []; ctx.fresh = false; }), `Searched as last read, so newer ones may be missing: files the agent gave you, files you gave the agent, your goals and your memory. ${PART}`);
    // There's none on this install: nothing was missed. The chats are never said to be searched whole.
    assert.equal(says(empty, { memory: 'off', goals: 'off' }), PART);
    assert.equal(says(() => { }, { goals: 'failed' }), `Not searched, as Hatchling hasn’t listed them: your goals. ${PART}`);
    assert.equal(says(ctx => { ctx.state.goals = [{ id: 'g', title: 'Run', description: '' }]; }, { goals: 'failed' }), `Searched as last read, so newer ones may be missing: your goals. ${PART}`);
    // Not connected yet, and no longer.
    assert.equal(says(ctx => { ctx.connection = 'reconnecting'; empty(ctx); }, { given: { kind: 'unread' }, inbox: { kind: 'unread' }, goals: 'unread', memory: 'unread' }), 'Not searched, as Hatchling hasn’t listed them: your chats, files the agent gave you, files you gave the agent, your goals and your memory.');
    assert.equal(says(ctx => { ctx.connection = 'offline'; ctx.state.messages.push({ id: 'x', chatId: 'main', text: 'Hello' }); }, { goals: 'off' }), 'Searched as last read, so newer ones may be missing: your chats, files the agent gave you, files you gave the agent and your memory.');
});
test('what’s said follows the connection as it goes and comes back, and a list is as last read until it’s read again', () => {
    const ctx = app();
    const { unsearched } = search(ctx, 'garden');
    const older = 'Searched as last read, so newer ones may be missing: files the agent gave you, files you gave the agent, your goals and your memory.';
    ctx.state.goals = [];
    assert.equal(unsearched(), '');
    ctx.connected('offline');
    assert.equal(nextFrame(), 1);
    assert.match(unsearched(), /^Not searched, as Hatchling hasn’t listed them: your chats\. Searched as last read/u);
    // Back, and nothing read yet on this connection.
    ctx.fresh = false;
    ctx.connected('ready');
    nextFrame();
    assert.equal(unsearched(), `${older} Searched only as far as Hatchling has sent them: your chats.`);
    ctx.fresh = true;
    ctx.changed();
    nextFrame();
    assert.equal(unsearched(), '');
});
test('a list that arrives while the search is open is searched too, with the keyboard, the choice and its place left alone', () => {
    const ctx = app({ given: { kind: 'unread' }, inbox: inbox() });
    ctx.state.goals = [{ id: 'g', title: 'Plant the garden', description: '', pulse: '' }];
    const { dialog, input, row, titles, unsearched } = search(ctx, 'garden');
    const list = findAll(dialog, element => element.getAttribute('id') === 'workspace-search-results')[0];
    const chosen = () => options(dialog).filter(option => option.getAttribute('aria-selected') === 'true').map(option => option.getAttribute('aria-label'));
    input.fire('keydown', { key: 'ArrowDown' });
    input.fire('keydown', { key: 'ArrowDown' });
    assert.deepEqual([titles().indexOf('Their garden faces north.'), chosen()], [2, ['Their garden faces north.']]);
    list.scrollTop = 40;
    const before = new Map(options(dialog).map(option => [option.getAttribute('aria-label'), option]));
    const active = input.getAttribute('aria-activedescendant');
    said = [];
    ctx.lists.given = given();
    ctx.changed();
    ctx.changed();
    assert.equal(titles().length, 3, 'not before the next frame');
    assert.equal(nextFrame(), 1, 'and once, however much changed');
    assert.equal(titles().length, 5);
    assert.equal(unsearched(), '');
    assert.deepEqual(chosen(), ['Their garden faces north.']);
    // Those that were there are the same rows, each by the id it had.
    for (const [title, was] of before)
        assert.ok(row(title) === was, title);
    assert.equal(new Set(options(dialog).map(option => option.id)).size, 5);
    assert.deepEqual([input.getAttribute('aria-activedescendant'), row('Their garden faces north.').id], [active, active]);
    assert.equal(list.scrollTop, 40 + 2 * 49, 'two rows came before it: it’s where it was in sight');
    assert.equal(input.value, 'garden');
    assert.equal(focused.length, 1, 'only as it opened');
    // Nothing new for it: nothing is drawn or said again.
    said = [];
    ctx.changed();
    nextFrame();
    assert.deepEqual([said, list.scrollTop], [[], 40 + 2 * 49]);
    // Only the one that changed is drawn again.
    const others = options(dialog).filter(option => option !== row('garden-plan.pdf'));
    const plan = row('garden-plan.pdf');
    ctx.lists.given = given([{ ...FILE, bytes: 4096 }]);
    ctx.changed();
    nextFrame();
    assert.ok(row('garden-plan.pdf') !== plan && row('garden-plan.pdf').id === plan.id);
    assert.ok(options(dialog).filter(option => option !== row('garden-plan.pdf')).every((option, at) => option === others[at]));
    // The one chosen has gone: the one in its place, or the last.
    ctx.state.memory = [];
    ctx.changed();
    nextFrame();
    assert.deepEqual(chosen(), ['Plant the garden']);
    // The owner's own typing starts at the top again.
    input.fire('input');
    assert.deepEqual([chosen(), list.scrollTop], [[titles()[0]], 0]);
});
test('the one chosen stays in sight when what’s said makes the list shorter, and is left alone otherwise', () => {
    const ctx = app();
    const { dialog, input, row, unsearched } = search(ctx, 'garden');
    const list = findAll(dialog, element => element.getAttribute('id') === 'workspace-search-results')[0];
    Object.defineProperty(list, 'clientHeight', { get: () => unsearched() ? 100 : 400 });
    input.fire('keydown', { key: 'ArrowDown' });
    const chosen = row(options(dialog).find(option => option.getAttribute('aria-selected') === 'true').getAttribute('aria-label'));
    looked.length = 0;
    ctx.connected('offline');
    nextFrame();
    assert.deepEqual(looked.map(one => one === chosen), [true]);
    // As tall as it was, or taller again: nothing moves.
    ctx.changed();
    nextFrame();
    ctx.connected('ready');
    nextFrame();
    assert.equal(looked.length, 1);
    // Scrolled away from it by the owner: it isn't brought back.
    input.fire('keydown', { key: 'ArrowUp' });
    looked.length = 0;
    list.scrollTop = 60;
    ctx.connected('offline');
    nextFrame();
    assert.equal(looked.length, 0);
});
test('scrolled away from the one chosen, the rows in sight stay where they are', () => {
    const ctx = app({ given: { kind: 'unread' }, inbox: inbox(Array.from({ length: 12 }, (_, at) => ({ name: `00${at + 10}-garden.txt`, bytes: 1 }))) });
    // The one chosen is above what comes: it stays where it is.
    ctx.state.chats[0].title = 'Garden plans';
    const { dialog, titles } = search(ctx, 'garden');
    const list = findAll(dialog, element => element.getAttribute('id') === 'workspace-search-results')[0];
    list.scrollTop = 6 * 49 + 10;
    const first = titles()[6];
    ctx.lists.given = given();
    ctx.changed();
    nextFrame();
    assert.equal(list.scrollTop, titles().indexOf(first) * 49 + 10);
    assert.equal(titles().indexOf(first), 8);
});
test('the one chosen stays, and is what Enter opens, when newer files leave no room for it', () => {
    const files = count => given(Array.from({ length: count }, (_, at) => ({ ...FILE, id: `f${count - at}`, name: `garden-${count - at}.pdf` })), []);
    const ctx = app({ given: files(38), inbox: inbox([]) });
    ctx.openArtifact = () => { };
    const { dialog, input, titles, unsearched } = search(ctx, 'garden');
    assert.deepEqual([titles().length, unsearched()], [39, '']);
    input.fire('keydown', { key: 'ArrowUp' });
    input.fire('keydown', { key: 'ArrowUp' });
    const chosen = () => options(dialog).find(option => option.getAttribute('aria-selected') === 'true').getAttribute('aria-label');
    assert.equal(chosen(), 'garden-1.pdf');
    ctx.lists.given = files(60);
    ctx.changed();
    nextFrame();
    assert.deepEqual([titles().length, chosen(), titles().at(-1)], [40, 'garden-1.pdf', 'Their garden faces north.']);
    assert.equal(unsearched(), 'Not every result is listed. Add a word to find the others.');
    input.fire('keydown', { key: 'Enter' });
    assert.match(text(ctx.dialogs.shown[1].content), /^garden-1\.pdf/u);
});
test('a press on a result leaves the keyboard in the input, and a redraw puts it back there', () => {
    const ctx = app();
    const { dialog, input, row } = search(ctx, 'garden');
    const list = findAll(dialog, element => element.getAttribute('id') === 'workspace-search-results')[0];
    assert.equal(list.fire('mousedown'), false, 'the browser gives no row the keyboard');
    assert.ok(options(dialog).every(option => Number(option.getAttribute('tabindex')) === -1));
    // One that has it all the same, as a screen reader can give it.
    row('garden-plan.pdf').focus();
    ctx.lists.given = given([]);
    ctx.changed();
    nextFrame();
    assert.ok(document.activeElement === input);
    // Elsewhere, it's left where it is.
    const elsewhere = new FakeElement('button');
    elsewhere.focus();
    ctx.lists.given = given();
    ctx.changed();
    nextFrame();
    assert.ok(document.activeElement === elsewhere);
});
test('goals and the inbox are asked for as it opens, never for a key', () => {
    const ctx = app();
    const { input } = search(ctx, 'garden');
    input.fire('input');
    ctx.changed();
    nextFrame();
    assert.deepEqual(ctx.asked, ['goals', 'inbox']);
});
test('with nothing found there’s no list to go into, and what’s said of it stands beside it', () => {
    const ctx = app();
    const { dialog, input } = search(ctx, 'nowhere');
    const [list] = findAll(dialog, element => element.getAttribute('role') === 'listbox');
    const [empty] = findAll(dialog, element => element.getAttribute('class') === 'search-empty');
    const stands = () => [list.hidden, input.getAttribute('aria-expanded'), text(empty)];
    assert.deepEqual(stands(), [true, 'false', 'No results for “nowhere”']);
    assert.equal(empty.getAttribute('role'), 'status');
    assert.equal(list.contains(empty), false);
    input.value = 'garden';
    input.fire('input');
    assert.deepEqual(stands(), [false, 'true', '']);
    assert.ok(list.children.every(row => row.getAttribute('role') === 'option'));
    // With no words typed, nothing was looked for.
    ctx.ui.recentChatIds = [];
    input.value = '';
    input.fire('input');
    assert.deepEqual(stands(), [true, 'false', 'No recent chats.']);
});
test('a chat is said to have no messages only when they were read', () => {
    const ctx = app();
    const { row } = search(ctx, '');
    const says = standing => {
        ctx.standings.main = standing;
        ctx.connected('ready');
        nextFrame();
        return row('Main chat').getAttribute('aria-description').trim();
    };
    assert.deepEqual(['read', 'loading', 'away', 'failed'].map(says), ['No messages yet', 'Its messages are still loading', 'Its messages aren’t here yet', 'Its messages couldn’t be read']);
    ctx.state.messages = [{ id: 'm', chatId: 'main', kind: 'text', role: 'user', text: 'Plant the beans', time: '09:00' }];
    assert.equal(says('loading'), 'Plant the beans 09:00');
});
test('nothing is drawn under a press, nor once the search is closed', (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    t.after(watchPresses(window));
    const ctx = app({ given: { kind: 'unread' }, inbox: inbox() });
    const { dialog, titles } = search(ctx, 'plan');
    assert.deepEqual(titles(), []);
    pointers.get('pointerdown')();
    ctx.lists.given = given();
    ctx.changed();
    assert.equal(nextFrame(), 0);
    pointers.get('pointerup')({});
    t.mock.timers.tick(0);
    assert.equal(nextFrame(), 1);
    assert.deepEqual(titles(), ['garden-plan.pdf']);
    // A list or menu of the system's can take the release: a second is the most it waits.
    pointers.get('pointerdown')();
    ctx.lists.given = given([]);
    ctx.changed();
    t.mock.timers.tick(999);
    assert.equal(nextFrame(), 0);
    t.mock.timers.tick(2);
    assert.equal(nextFrame(), 1);
    assert.deepEqual(titles(), []);
    ctx.changed();
    ctx.dialogs.shown[0].close();
    assert.equal(nextFrame(), 0);
    assert.equal(ctx.listeners.size + ctx.heard.size + timers.size, 0);
});
