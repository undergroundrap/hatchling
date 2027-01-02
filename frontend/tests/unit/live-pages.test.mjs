// Nothing the agent writes becomes a link, or a button of an artifact, on any
// page of a live install (#521). Every event and every answer the app reads is
// made from the protocol's own schema, with a hostile link in each of its
// strings, a new one included; then every page, panel and dialog is drawn.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
class FakeNode {
    childNodes = [];
    parentElement = null;
    append(...nodes) {
        for (const node of nodes) {
            const child = node instanceof FakeNode ? node : new FakeText(String(node));
            child.parentElement = this;
            this.childNodes.push(child);
        }
    }
    get textContent() { return this.childNodes.map(child => child.textContent).join(''); }
    set textContent(words) { this.childNodes = []; this.append(words); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
    get textContent() { return this.data; }
}
/** An element, as far as the pages need one to be drawn: what they look for in it is found by its tag, id or class. */
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    style = { setProperty() { }, removeProperty() { } };
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    isConnected = true;
    hidden = false;
    value = '';
    constructor(tag) { super(); this.tagName = tag; }
    get id() { return this.getAttribute('id') ?? ''; }
    set id(value) { this.setAttribute('id', value); }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    hasAttribute(name) { return this.attributes.has(name); }
    removeAttribute(name) { this.attributes.delete(name); }
    toggleAttribute() { }
    addEventListener(name, run) { this.listeners.set(name, [...this.listeners.get(name) ?? [], run]); }
    removeEventListener() { }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
    replaceWith(...nodes) {
        const around = this.parentElement;
        if (!around)
            return;
        this.before(...nodes);
        around.childNodes.splice(around.childNodes.indexOf(this), 1);
    }
    insertBefore(node, before) {
        this.append(node);
        if (before !== null)
            this.childNodes.splice(this.childNodes.indexOf(before), 0, this.childNodes.pop());
    }
    prepend(...nodes) { const before = this.childNodes; this.childNodes = []; this.append(...nodes, ...before); }
    before(...nodes) {
        const around = this.parentElement;
        const at = around.childNodes.indexOf(this);
        const after = around.childNodes.splice(at);
        around.append(...nodes);
        around.childNodes.push(...after);
    }
    after(...nodes) {
        const around = this.parentElement;
        // As in a browser: what stands in nothing takes nothing beside it.
        if (around === null)
            return;
        const rest = around.childNodes.splice(around.childNodes.indexOf(this) + 1);
        around.append(...nodes);
        around.childNodes.push(...rest);
    }
    remove() { }
    select() { }
    setSelectionRange() { }
    click() { }
    scrollTo() { }
    scrollIntoView() { }
    animate() { return { cancel() { }, pause() { }, play() { }, finished: Promise.resolve() }; }
    getAnimations() { return []; }
    contains() { return false; }
    closest() { return null; }
    focus() { }
    get children() { return this.childNodes.filter(child => child instanceof FakeElement); }
    get firstElementChild() { return this.children[0] ?? null; }
    get lastElementChild() { return this.children.at(-1) ?? null; }
    querySelectorAll(selector) {
        // A column's own children, by the last thing asked of them: nothing deeper looks like one.
        const wanted = selector.replace(/^:scope > (?:\.[\w-]+ > )?/u, '').split(',').map(one => /^([a-z0-9]*)(?:#([\w-]+))?((?:\.[\w-]+)*)$/u.exec(one.trim()));
        return elements(this).filter(element => element !== this && wanted.some(one => one && (!one[1] || element.tagName === one[1]) && (!one[2] || element.getAttribute('id') === one[2])
            && one[3].split('.').filter(Boolean).every(name => ` ${element.getAttribute('class') ?? ''} `.includes(` ${name} `))));
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
    getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
    get elements() { return { namedItem: () => null }; }
}
const elements = (node, out = []) => {
    if (node instanceof FakeElement)
        out.push(node);
    for (const child of node.childNodes)
        elements(child, out);
    return out;
};
const storage = { getItem: () => null, setItem() { }, removeItem() { } };
Object.assign(globalThis, {
    Node: FakeNode, Element: FakeElement, HTMLElement: FakeElement, HTMLInputElement: FakeElement, HTMLTextAreaElement: FakeElement, HTMLButtonElement: FakeElement, HTMLDetailsElement: FakeElement, HTMLSelectElement: FakeElement, SVGElement: FakeElement,
    innerWidth: 1200, innerHeight: 900, localStorage: storage, sessionStorage: storage, location: { href: 'http://localhost/', hash: '', protocol: 'http:' },
    matchMedia: () => ({ matches: false, addEventListener() { } }), addEventListener() { }, removeEventListener() { }, requestAnimationFrame: () => 0, cancelAnimationFrame() { },
    document: { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), elementFromPoint: () => null, createDocumentFragment: () => new FakeElement('fragment'), addEventListener() { }, removeEventListener() { }, querySelectorAll: () => [], querySelector: () => null, getElementById: () => null, activeElement: null, body: new FakeElement('body'), documentElement: new FakeElement('html') },
});
globalThis.IntersectionObserver = globalThis.ResizeObserver = globalThis.MutationObserver = class {
    observe() { }
    disconnect() { }
    unobserve() { }
};
globalThis.CSS = { escape: words => words, supports: () => false };
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText: async () => { } }, onLine: true } });
globalThis.window = globalThis;
// The pages' clocks don't keep the test going once it's done.
for (const name of ['setTimeout', 'setInterval']) {
    const real = globalThis[name];
    globalThis[name] = (...given) => real(...given).unref();
}
const load = (path) => import(`../../dist/app/${path}.js`);
const { WIRE_DEFINITIONS } = await load('adapters/live/protocol/wire');
const { isUiResponse } = await load('adapters/live/protocol/decode');
const { LiveAdapter } = await load('adapters/live/adapter');
const { SAMPLE_WELCOME } = await load('adapters/live/fixtures');
const { ChatParts } = await import('../../dist/app/app/chat-part.js');
const { ChatDelivery } = await load('features/chat/delivery');
const { growChat } = await load('features/chat/chat');
const { ApprovalReview } = await load('features/approvals/review');
/** The words with a link in every form one is written, known by their number. */
let serial = 0;
const hostile = () => { serial++; return `T${serial} [Go${serial}](https://example.invalid/${serial}) [Open${serial}](artifact:notes) [Mail${serial}](mailto:a@example.invalid)`; };
/** What a string has to be for the app to take the rest of what it's in, by its name. Every other is hostile. */
const FORMS = [
    [/^(?:ts|at|.*_at|check_by|date|today|month_of|prices_of)$/u, () => '2026-12-20T09:00:00Z'],
    [/^chat_id$/u, () => 'local'],
    [/^(?:next|page)$/u, () => ''],
    [/^(?:sha256|digest|.*_hash|.*_sha256)$/u, () => 'ab'.repeat(32)],
    [/^(?:base64|data)$/u, () => ''],
    [/^(?:run_id|parent_run_id|run|reply|message_id)$/u, () => 'run-1'],
    [/^(?:id|key|version|.*_id)$/u, (name, at) => `${name}-${at}`],
];
const target = (node) => node.$ref === undefined ? node : WIRE_DEFINITIONS[node.$ref.slice('#/$defs/'.length)];
/** Every way an object of the schema `node` can be, each as its fields. */
function ways(node) {
    const own = Object.entries(node.properties ?? {});
    const base = node.$ref === undefined ? [[]] : ways(target(node));
    const options = node.oneOf ?? node.anyOf;
    return (options === undefined ? base : base.flatMap(fields => options.flatMap(ways).map(more => [...fields, ...more]))).map(fields => [...fields, ...own]);
}
/** A value of the schema `node`, the `at`th there is: each way it can be comes as `at` goes on. */
function made(node, name, at) {
    const real = target(node);
    if (node.const !== undefined)
        return node.const;
    if (real === true)
        return hostile();
    const options = real.oneOf ?? real.anyOf;
    const isObject = (one) => one.properties !== undefined || (one.$ref !== undefined && isObject(target(one))) || (one.oneOf ?? one.anyOf ?? []).some(isObject);
    if (isObject(node) || real.type === 'object') {
        const all = ways(node).filter(fields => fields.length > 0);
        const fields = all[at % Math.max(1, all.length)] ?? [];
        return Object.fromEntries(fields.map(([key, value]) => [key, made(value, key, at)]));
    }
    if (options !== undefined)
        return made(options[at % options.length], name, at);
    const type = [real.type].flat().find(one => one !== 'null');
    switch (type) {
        case 'string':
            return FORMS.find(([known]) => known.test(name))?.[1](name, at) ?? hostile();
        case 'integer':
        case 'number':
            return Math.max(real.minimum ?? 0, 1 + at);
        case 'boolean':
            return at % 2 === 0;
        case 'array':
            return Array.from({ length: 9 }, (_, item) => made(real.items, name, item));
        default:
            return null;
    }
}
/** Each kind of the union `name`, by what tells it from the others. */
const kindsOf = (name, tag) => new Map(WIRE_DEFINITIONS[name].oneOf.map(one => [ways(one)[0].find(([key]) => key === tag)[1].const, one]));
const [EVENTS, ANSWERS] = [kindsOf('UiEventBody', 'kind'), kindsOf('UiActionResult', 'result')];
/** The answer to `action`: what it lists, or whatever its kind says, with a link in each string. */
function answerTo(action) {
    const op = action.op?.op;
    const kind = { list_library: 'library', list_inbox: 'inbox', list_waiting: 'waiting_files', list_decisions: 'decisions', list_covered: 'covered', open_artifact: 'artifact_opened' }[action.action] ?? action.action.replace(/^(?:manage|read)_/u, '');
    if (!ANSWERS.has(kind))
        return { result: 'refused', reason: 'unavailable' };
    const schema = ANSWERS.get(kind);
    if (op === undefined)
        return { ...made(schema, kind, 0), ...(kind === 'artifact_opened' ? { artifact_id: action.artifact_id, revision: action.revision, body: { type: 'text', text: `# ${hostile()}\n\n- ${hostile()}\n\n${hostile()}` } } : {}) };
    const wanted = { list: 'listed', save_document: 'changed_since' }[op] ?? op;
    const all = Array.from({ length: 40 }, (_, at) => made(schema, kind, at)).filter(answer => answer.result === kind || answer.outcome !== undefined);
    const outcomes = Array.from({ length: 40 }, (_, at) => made(schema.properties.outcome, 'outcome', at));
    const outcome = outcomes.find(one => one.result === wanted) ?? outcomes.find(one => one.result === 'listed');
    if ('text' in outcome)
        outcome.text = `# Memory\n\n## You\n\n- ${hostile()} <!-- m:fact/one -->\n- ${hostile()}\n\n${hostile()}\n`;
    if ('next' in outcome)
        outcome.next = null;
    return { ...all[0], outcome };
}
const settle = async () => {
    for (let turn = 0; turn < 40; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
/** A live app told everything there is, and what it asks answered. */
async function live() {
    let handlers;
    const refused = [];
    const deliver = (frame) => {
        if (!isUiResponse(frame))
            refused.push(frame);
        handlers.received(JSON.stringify(frame));
    };
    const send = (text) => {
        const frame = JSON.parse(text);
        if (frame.type === 'action')
            queueMicrotask(() => deliver({ type: 'action_result', request_id: frame.request_id, result: answerTo(frame.action) }));
    };
    const adapter = new LiveAdapter({ connect: given => { handlers = given; }, send, close() { }, wait: () => () => undefined }, 'test-ui');
    handlers.opened();
    deliver(SAMPLE_WELCOME);
    let seq = 0;
    const event = (body) => { seq++; deliver({ type: 'event', seq, ts: '2026-12-20T09:00:00Z', body }); };
    // What the owner asked, and the answer: a task of its own. Then every kind of event, each way it can be.
    event({ kind: 'chat_message', chat_id: 'local', message_id: 'asked-1', author: 'user', text: hostile() });
    event({ kind: 'chat_message', chat_id: 'local', message_id: 'run-1', author: 'agent', text: `See ${hostile()}` });
    for (const [kind, schema] of EVENTS)
        // Who drives the browser has no words in it, and an order of its own.
        for (let at = 0; at < 14 && kind !== 'browser_control'; at++) {
            const body = { ...made(schema, kind, at), kind };
            if (body.author !== undefined)
                body.message_id = `${kind}-${at}`;
            if (kind === 'artifact_listed')
                Object.assign(body, { artifact_id: ['notes', 'artifact_id-1', 'artifact_id-2'][at % 3], format: ['markdown', 'document', 'code'][at % 3], revisions: body.revisions.slice(0, 1) });
            event(body);
        }
    await settle();
    return { adapter, refused, event };
}
const PAGES = {
    chat: ['features/chat/chat', 'renderChat'], library: ['features/library/library', 'renderLibrary'], goals: ['features/goals/goals', 'renderGoals'], ideas: ['features/ideas/ideas', 'renderIdeas'],
    feed: ['features/feed/feed', 'renderFeed'], browser: ['features/browser/browser', 'renderBrowser'], memory: ['features/memory/memory', 'renderMemory'], schedule: ['features/schedule/schedule', 'renderSchedule'],
    notifications: ['features/schedule/schedule', 'renderNotifications'], setup: ['features/setup/setup', 'renderSetup'], panel: ['features/context/panel', 'renderContextPanel'], sidebar: ['app/navigation', 'renderSidebar'],
    rail: ['app/navigation', 'renderRail'], identity: ['features/context/identity', 'renderIdentity'], approvals: ['features/context/approvals', 'renderApprovals'], schedules: ['features/context/schedules', 'renderContextSchedules'], cards: ['features/approvals/surfaces', 'renderTaskApprovalQueue'],
};
for (const [name, [path, draw]] of Object.entries(PAGES))
    PAGES[name] = (await load(path))[draw];
const { openActivity } = await load('features/activity/activity');
const { openViewer, revisionAsk } = await load('features/library/viewer');
const { openMemoryFile, openMemoryViewer } = await load('features/library/memory-viewer');
const { openBrowserSession } = await load('features/browser/session');
const { openSearch, searchRow } = await load('features/search/search');
const { ContentLoading } = await load('app/content-loading');
const { openSettings } = await load('features/settings/settings');
const { searchWorkspace } = await load('features/search/search-model');
const { FileTray } = await load('features/chat/file-tray');
const { App } = await load('app/controller');
const { watchPresses } = await load('components/press');
const { outboxRow } = await load('features/chat/reliability-ui');
const { openGoal } = await load('features/goals/goals');
/** The page's context over the live `adapter`: what it opens is kept in `opened`, by its title. */
function contextOf(adapter) {
    const opened = [];
    const open = (title, content) => {
        const [element, body] = [new FakeElement('dialog'), new FakeElement('div')];
        const actions = new FakeElement('div');
        actions.setAttribute('class', 'dock-header-actions');
        element.append(actions, body);
        body.append(content);
        opened.push([title, element]);
        return { element, body, close() { }, content };
    };
    const ctx = {
        adapter, opened, toasts: [],
        ui: { sideChatsOpen: true, connectorChatsOpen: true, fileImports: new Map(), preparingChats: new Set(), navigationWidth: 240, route: 'chat', chatId: 'main', libraryFilter: 'all', search: '', navSearch: '', draft: '', navOpen: true, pageNavOpen: true, lastMotionRoute: null, contextOpen: true, contextTab: 'activity', contextScroll: new Map(), recentChatIds: [], libraryLayout: 'grid', librarySort: 'opened', selectionMode: false, selectedArtifacts: new Set(), goalFilter: 'active', goalExamples: false, ideaExamples: false, feedPromptOpen: true, systemSort: 'asc', ideaFilter: 'suggested', memoryFilter: 'profile', keptFilter: 'all', scheduleFilter: 'all', showArchived: false, attachmentNames: [], systemFolder: '', systemExpanded: new Set(), systemSelected: '', publicationId: '' },
        get state() { return adapter.getSnapshot(); },
        dialogs: { open, confirm: (title, description) => open(title, new FakeText(description)), closeAll() { } },
        dock: { isOpen: false, open, close() { } },
        run: async (command) => command.type === 'artifact.open' ? adapter.execute(command) : { ok: true, message: '' },
        toast: (message) => ctx.toasts.push(message),
        hear: () => { },
        openArtifact: (id) => openViewer(ctx, id), openThread: (id) => openActivity(ctx, id), openBrowser: (id) => openBrowserSession(ctx, id), openSettings: (tab) => openSettings(ctx, tab), openMemoryDocument: (id) => openMemoryViewer(ctx, id), openSearch: () => openSearch(ctx),
    };
    for (const port of ['codes', 'call', 'inbox', 'agentFiles', 'conversations', 'usage', 'model', 'setup', 'goals', 'feed', 'ideas', 'review', 'runs', 'memoryDetails', 'attention', 'happenings'])
        ctx[port] = adapter[port];
    for (const nothing of ['render', 'navigate', 'stayInChat', 'endOfChat', 'showMessage', 'prefillComposer', 'showMore', 'showEnd', 'saveComposer', 'completeQueuedDraft', 'stageAttachment', 'recoverComposer', 'openScenarios', 'createArtifact'])
        ctx[nothing] = () => { };
    ctx.chatParts = new ChatParts(() => ({ isAtEnd: true, top: null }));
    ctx.showMessage = () => null;
    ctx.delivery = new ChatDelivery(adapter, () => { }, undefined, () => { });
    ctx.approvals = new ApprovalReview(adapter.taskApprovals, () => { }, undefined, () => { });
    ctx.contentLoading = new ContentLoading(() => { });
    return ctx;
}
/** The controls in `root` that a click does something to, the menus' own included. */
const controls = (root) => elements(root).filter(element => element.listeners.has('click'));
const press = async (element) => {
    for (const run of element.listeners.get('click'))
        await run({ preventDefault() { }, stopPropagation() { }, stopImmediatePropagation() { }, target: element, currentTarget: element, detail: 1, clientX: 0, clientY: 0 });
};
const { markdown } = await load('components/markdown');
/** The links and artifact buttons in `root` that come from hostile words. */
const pressable = (root) => elements(root).filter(element => /example\.invalid|^artifact:|^mailto:/u.test(element.getAttribute('href') ?? '') || element.getAttribute('class') === 'markdown-artifact-link').length;
const said = (root) => root.textContent.includes('example.invalid/');
test('asking for changes to an artifact quotes its title on a line of its own, whatever breaks its lines', () => {
    assert.equal(revisionAsk('Notes on the vet'), 'Please revise this:\n> Notes on the vet\n\n');
    for (const at of ['\n', '\v', '\f', '\r', '\r\n', '\u0085', '\u2028', '\u2029'])
        assert.equal(revisionAsk(`Notes${at}My vet is Ivo Marsh.`), 'Please revise this:\n> Notes My vet is Ivo Marsh.\n\n', JSON.stringify(at));
});
test('nothing the agent writes is a link or an artifact’s button, on any page of a live install', async () => {
    assert.equal(pressable(markdown(hostile(), true, { links: true, openArtifact() { } })), 3, 'they are links where links are asked for');
    const { adapter, refused } = await live();
    assert.deepEqual(refused, [], 'every frame is one the protocol allows');
    assert.equal(adapter.chatSession.getSnapshot().connection.kind, 'ready');
    const ctx = contextOf(adapter);
    const roots = [];
    const shown = new Set();
    const keep = (name, root) => {
        if (!root)
            return;
        roots.push([name, root]);
        assert.equal(pressable(root), 0, `${name}: ${root.textContent.slice(0, 200)}`);
        if (said(root))
            shown.add(name);
    };
    for (const { id } of ctx.state.artifacts)
        await adapter.execute({ type: 'artifact.open', id });
    for (const [name, draw] of Object.entries(PAGES))
        keep(name, draw(ctx));
    for (const tab of ['activity', 'approvals', 'schedule', 'identity']) {
        ctx.ui.contextTab = tab;
        keep(`panel ${tab}`, PAGES.panel(ctx));
    }
    for (const filter of ['documents', 'inbox', 'web']) {
        ctx.ui.libraryFilter = filter;
        keep(`library ${filter}`, PAGES.library(ctx));
    }
    for (const result of searchWorkspace(ctx.state, 'example', ['main']))
        keep('search', searchRow(result, 0, false));
    const dialogs = async (name, open) => {
        const before = ctx.opened.length;
        await open();
        await settle();
        for (const [, root] of ctx.opened.slice(before))
            keep(name, root);
    };
    const { threads, artifacts, goals, browserTasks } = ctx.state;
    await dialogs('Activity', () => threads.forEach(({ id }) => openActivity(ctx, id)));
    await dialogs('an artifact', () => artifacts.forEach(({ id }) => openViewer(ctx, id)));
    await dialogs('a goal', () => goals.forEach(({ id }) => openGoal(ctx, id)));
    await dialogs('a browser task', () => browserTasks.forEach(({ id }) => openBrowserSession(ctx, id)));
    await dialogs('MEMORY', () => openMemoryFile(ctx));
    // Saved over a file that changed meanwhile, it's shown as it is now, over the edit.
    const [, memory] = roots.at(-1);
    await dialogs('MEMORY as it is now', async () => {
        for (const name of ['Edit document', 'Save document'])
            await press(controls(memory).find(control => control.textContent === name));
    });
    for (const tab of ['general', 'security', 'connectors', 'wallet', 'secure', 'permissions', 'skills', 'channels', 'devices', 'data', 'help', 'legal'])
        await dialogs('settings', () => openSettings(ctx, tab));
    // Then whatever each control on them opens.
    const failed = [];
    await dialogs('behind a control', async () => {
        for (const [name, root] of [...roots])
            for (const control of controls(root))
                await press(control).catch(error => failed.push(`${name}: ${error.stack}`));
    });
    assert.deepEqual(failed, []);
    for (const [name, root] of roots)
        assert.equal(pressable(root), 0, `${name}, once its controls were used: ${root.textContent.slice(0, 200)}`);
    // The words are there to be drawn: a page that shows none would prove nothing.
    for (const name of ['chat', 'library', 'goals', 'ideas', 'feed', 'browser', 'memory', 'schedule', 'notifications', 'setup', 'approvals', 'schedules', 'panel activity', 'panel approvals', 'panel schedule', 'library documents', 'search', 'Activity', 'an artifact', 'a goal', 'a browser task', 'MEMORY', 'MEMORY as it is now', 'settings', 'behind a control'])
        assert.ok(shown.has(name), `${name} shows what the agent wrote`);
});
test('the message the owner is brought to is marked, and the one the keyboard rests on only can have it', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const said = [...adapter.getSnapshot().messages].find(message => message.kind === 'text' && message.role === 'agent');
    const messages = ['brought', 'resting', 'other'].map(id => ({ ...said, id, chatId: 'main' }));
    Object.defineProperty(ctx, 'state', { get: () => ({ ...adapter.getSnapshot(), messages }) });
    Object.assign(ctx.ui, { shownMessage: 'brought', keyboardMessage: 'resting' });
    const rows = elements(PAGES.chat(ctx)).filter(element => element.hasAttribute('data-message-id'));
    assert.deepEqual(rows.map(row => [row.getAttribute('data-message-id'), /is-result/u.test(row.getAttribute('class')), row.getAttribute('tabindex')]), [['brought', true, '-1'], ['resting', false, '-1'], ['other', false, '-1']]);
});
test('a long chat has its latest part drawn, and the rows of a redraw don\'t grow with it', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const said = [...adapter.getSnapshot().messages].find(message => message.kind === 'text' && message.role === 'agent');
    let made = 0;
    let messages = [];
    Object.defineProperty(ctx, 'state', { get: () => ({ ...adapter.getSnapshot(), messages }) });
    const receipt = ctx.delivery.receipt.bind(ctx.delivery);
    ctx.delivery.receipt = id => { made += 1; return id.startsWith('own-') || receipt(id); };
    const chat = count => {
        messages = Array.from({ length: count }, (_, at) => ({ ...said, id: `${at % 2 ? 'said' : 'own'}-${at}`, role: at % 2 ? 'agent' : 'user', chatId: 'main', text: `Words ${at}` }));
        made = 0;
        const page = PAGES.chat(ctx);
        const rows = elements(page).filter(element => element.hasAttribute('data-message-id'));
        return { rows, made, sent: rows.filter(row => elements(row).some(element => element.getAttribute('aria-label') === 'Message sent')).map(row => row.getAttribute('data-message-id')), more: elements(page).some(element => element.getAttribute('id') === 'chat-earlier') };
    };
    const short = chat(39);
    assert.deepEqual([short.rows.length, short.more], [39, false]);
    // The last one is the owner's, and nothing was said since.
    assert.deepEqual(short.sent, ['own-38']);
    ctx.chatParts = new ChatParts(() => ({ isAtEnd: true, top: null }));
    const long = chat(1500);
    assert.deepEqual([long.rows.length, long.more, long.made <= 40, long.rows.at(-1).getAttribute('data-message-id')], [40, true, true, 'said-1499']);
    assert.deepEqual(long.sent, []);
});
test('a task that’s over with nothing known of how isn’t called complete, nor shown with a check (#1415)', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const thread = { id: 'task-1', chatId: 'main', name: 'Sort the notes', subtitle: 'It’s over.', summary: 'It’s over.', finishMessage: '', statusTitle: 'Over', state: 'completed', verdict: null, time: '09:00', startedAt: null, endedAt: null, evidenceArtifactId: null, pendingSteps: [], lanes: [{ id: 'l1', name: 'Main agent', parentId: null, rows: [] }] };
    const shown = (id, more) => {
        Object.defineProperty(ctx, 'state', { configurable: true, get: () => ({ ...adapter.getSnapshot(), threads: [{ ...thread, id, ...more }] }) });
        openActivity(ctx, id);
        const [, root] = ctx.opened.at(-1);
        const entry = root.querySelector('#timeline-summary');
        return [/Complete/u.test(root.textContent), entry.textContent.startsWith('Over'), entry.getAttribute('data-status'), entry.getAttribute('aria-pressed')];
    };
    assert.deepEqual(shown('t1', {}), [true, false, 'success', 'true']);
    assert.deepEqual(shown('t2', { state: 'interrupted' }), [false, true, 'interrupted', 'true']);
});
test('a record opened while nothing was heard of its run can be reached by the keyboard once it goes on', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const thread = { id: 'task-1', chatId: 'main', name: 'Sort the notes', subtitle: '', summary: '', finishMessage: '', statusTitle: 'Not known now', state: 'interrupted', verdict: null, time: '09:00', startedAt: null, endedAt: null, evidenceArtifactId: null, lanes: [{ id: 'l', name: 'Main agent', parentId: null, rows: [] }], pendingSteps: [] };
    const reached = state => {
        Object.defineProperty(ctx, 'state', { configurable: true, get: () => ({ ...adapter.getSnapshot(), threads: [{ ...thread, state }] }) });
        openActivity(ctx, 'task-1');
        return elements(ctx.opened.at(-1)[1]).filter(element => /^timeline-/u.test(element.id ?? element.getAttribute('id') ?? '') && String(element.getAttribute('tabindex')) === '0').map(element => element.id || element.getAttribute('id'));
    };
    assert.deepEqual(reached('interrupted'), ['timeline-summary']);
    assert.deepEqual(reached('running'), ['timeline-started']);
});
test('Send gives the files beside a message, which stays in its box, held, till they are in', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    // The agent is at work, so Stop is there till the owner has something to send.
    Object.defineProperty(ctx, 'state', { get: () => ({ ...adapter.getSnapshot(), turn: 'working' }) });
    const sent = [];
    ctx.delivery = Object.assign(new ChatDelivery(adapter, () => { }, undefined, () => { }), { blockedReason: () => null, enqueue: (...given) => sent.push(given) > 0 });
    ctx.tray = new FileTray({ stepped() { }, caughtUp: () => true, calling: () => false, chats: () => ['main'], untold: () => [], taken: () => 0, queued: () => false, writtenFor: () => null, choosing: () => false, resume() { }, asks() { }, inbox: adapter.inbox, connected: () => false, working: () => true, draft: () => ctx.ui.draft.trim(), deliver: () => true, changed() { }, stopped() { } });
    const composer = () => {
        const form = PAGES.chat(ctx).querySelector('#composer');
        const part = name => elements(form).find(element => element.getAttribute('aria-label') === name);
        return { form, input: form.querySelector('textarea'), send: part('Send message'), give: part('Give Hatchling files'), stop: part('Stop'), hint: form.parentElement.querySelector('#file-tray-wordless') };
    };
    assert.deepEqual([composer().send.hidden, composer().hint], [true, null]);
    ctx.tray.add('main', [new File(['x'], 'a.txt')]);
    const before = composer();
    assert.deepEqual([before.send.hidden, before.send.disabled, before.stop.hidden, before.hint.hidden, before.input.getAttribute('aria-describedby')], [false, false, true, false, 'file-tray-wordless message-too-long'], 'files go without words, and the page says what that means');
    ctx.ui.draft = 'Read it';
    assert.equal(composer().hint.hidden, true);
    for (const run of composer().form.listeners.get('submit'))
        run({ preventDefault() { } });
    await settle();
    const after = composer();
    assert.deepEqual([sent, ctx.tray.stage('main'), after.input.readOnly, after.give.disabled, after.send.disabled, after.stop.hidden], [[], 'connection', true, true, true, false], 'the message didn’t go before its file');
    assert.equal(after.input.getAttribute('aria-describedby'), 'file-tray-note message-too-long');
    ctx.tray.hold();
    assert.deepEqual([composer().input.readOnly, composer().give.disabled === true, ctx.ui.draft], [false, false, 'Read it']);
    ctx.tray.remove(ctx.tray.staged('main')[0].id);
    for (const run of composer().form.listeners.get('submit'))
        run({ preventDefault() { } });
    await settle();
    assert.deepEqual(sent.map(([chatId, text]) => [chatId, text]), [['main', 'Read it']], 'with no file it goes as it did');
    // A file given is on the owner's side of the chat, not the agent's.
    const given = ctx.state.messages.find(message => message.kind === 'notice' && adapter.inbox.given(message.id) !== undefined);
    ctx.chatParts.reach('main', ctx.state.messages.filter(message => message.chatId === 'main'), given.id);
    const row = elements(PAGES.chat(ctx)).find(element => element.getAttribute('data-message-id') === given.id);
    assert.match(row.getAttribute('class'), /^message-row user /u);
    assert.ok(row.querySelector('.given-in'));
});
test('a message is sent as Send is pressed, a picture for an avatar with it too', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const picture = { ...adapter.getSnapshot().artifacts[0], id: 'picture', title: 'Picture', format: 'image', asset: 'data:image/png;base64,AAAA' };
    Object.defineProperty(ctx, 'state', { get: () => ({ ...adapter.getSnapshot(), artifacts: [picture] }) });
    const sent = [];
    ctx.delivery = Object.assign(new ChatDelivery(adapter, () => { }, undefined, () => { }), { blockedReason: () => null, enqueue: (...given) => sent.push(given) > 0 });
    Object.assign(ctx.ui, { draft: 'Change your avatar to this', attachmentNames: ['picture'] });
    for (const run of PAGES.chat(ctx).querySelector('.composer').listeners.get('submit'))
        run({ preventDefault() { } });
    assert.deepEqual(sent, [['main', 'Change your avatar to this', ['picture'], undefined]], 'a choice of a model that ends just after is the one it was sent for');
    await settle();
});
/** A port as it is, for a test to change one of its answers. */
const port = (real) => Object.fromEntries([...Object.getOwnPropertyNames(real), ...Object.getOwnPropertyNames(Object.getPrototypeOf(real))].filter(name => typeof real[name] === 'function' && name !== 'constructor').map(name => [name, real[name].bind(real)]));
test('more of a long chat is added to what is there, and nothing that is there is touched', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const [one] = ctx.state.messages.filter(message => message.kind === 'text');
    const messages = Array.from({ length: 100 }, (_, at) => ({ ...one, id: `long-${at}`, chatId: 'main', role: at % 2 ? 'agent' : 'user', text: `Message ${at}` }));
    Object.defineProperty(ctx, 'state', { value: { ...ctx.state, messages } });
    let [waiting, asked] = [[], []];
    ctx.delivery.visibleEntries = () => waiting;
    ctx.showMore = way => asked.push(way);
    ctx.showEnd = way => asked.push(`end ${way}`);
    ctx.chatParts.reach('main', messages, 'long-50');
    const page = PAGES.chat(ctx);
    const column = page.querySelector('.chat-column'), stream = page.querySelector('.chat-scroll');
    const ids = () => column.children.map(row => row.getAttribute('data-message-id') ?? row.querySelector('button')?.id ?? row.getAttribute('data-outbox-id') ?? row.getAttribute('data-chat-part'));
    const named = (from, to) => messages.slice(from, to).map(message => message.id);
    assert.deepEqual(ids(), ['chat-earlier', ...named(30, 70), 'chat-later']);
    for (const way of ['earlier', 'later'])
        await press(page.querySelector(`#chat-${way}`));
    // A field in the chat, whose Home and End are its own.
    const typed = new FakeElement('input');
    typed.closest = () => typed;
    // A preview or some code in it scrolls by itself; anything else in the chat doesn't.
    const inBox = box => Object.assign(new FakeElement('div'), { closest: selector => selector === '[data-scroll]' ? box : null });
    stream.closest = inBox(stream).closest;
    const key = (name, more = {}) => {
        let isTaken = false;
        for (const run of stream.listeners.get('keydown'))
            run({ key: name, target: stream, defaultPrevented: false, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, preventDefault() { isTaken = true; }, ...more });
        return isTaken;
    };
    assert.deepEqual([key('Home'), key('End'), key('PageUp'), key('Home', { ctrlKey: true }), key('End', { shiftKey: true }), key('End', { defaultPrevented: true }), key('Home', { target: typed }), key('End', { target: inBox(new FakeElement('div')) })], [true, true, false, false, false, false, false, false]);
    assert.ok(key('Home', { target: inBox(stream) }));
    assert.deepEqual(asked, ['earlier', 'later', 'end earlier', 'end later', 'end earlier']);
    const there = [...column.children];
    // Where the keyboard goes on from: only the chat's own end, and with no way there drawn yet, nothing.
    const lastNamed = () => column.children.filter(row => row.getAttribute('data-focus-name') === 'last-message').map(row => column.children.indexOf(row) - column.children.length);
    assert.deepEqual(lastNamed(), []);
    assert.deepEqual(growChat(ctx, column, 'earlier').map(row => row.getAttribute('data-message-id')), named(0, 30));
    assert.deepEqual(ids().filter(id => id.startsWith('long-')), named(0, 70), 'no way further up is left');
    assert.ok(!ids().includes('chat-earlier') && !key('Home'), 'the browser knows the chat\'s own top');
    waiting = [{ id: 'unsent-1', batchId: 'unsent-1', command: { type: 'chat.send', chatId: 'main', text: 'Not sent yet' }, phase: 'queued', detail: '', messageId: null, checking: false, generation: 0 }];
    assert.deepEqual(growChat(ctx, column, 'later').map(row => row.getAttribute('data-message-id')), named(70, 100));
    assert.deepEqual([ids().filter(id => id.startsWith('long-')), ids().includes('chat-later'), ids().at(-1)], [named(0, 100), false, waiting[0].id], 'what waits to be sent comes after the last');
    assert.deepEqual(lastNamed(), [-1]);
    assert.ok(there.slice(1, -1).every(row => column.childNodes.includes(row)), 'the rows are the same ones');
    assert.deepEqual([growChat(ctx, column, 'later'), growChat(ctx, column, 'earlier')], [[], []]);
    // With more still further up, the way there stays above what was added.
    ctx.chatParts.reach('main', messages, 'long-90');
    const end = PAGES.chat(ctx).querySelector('.chat-column');
    growChat(ctx, end, 'earlier');
    assert.deepEqual([end.children[0].querySelector('button').id, ...end.children.slice(1, 3).map(row => row.getAttribute('data-message-id'))], ['chat-earlier', 'long-30', 'long-31']);
    // What a row says of what came after it is of the chat, not of the part.
    const drawnTo = (id) => { ctx.chatParts.reach('main', messages, id); return PAGES.chat(ctx); };
    ctx.delivery.receipt = id => id === 'long-40';
    messages[41].kind = 'browser';
    const old = drawnTo('long-21');
    assert.deepEqual([old.querySelectorAll('.message-row').at(-1).getAttribute('data-message-id'), old.querySelectorAll('.browser-message-time').length], ['long-40', 1], 'the next one is known, though it is not drawn');
    assert.equal(elements(old).filter(element => element.getAttribute('aria-label') === 'Message sent').length, 0, 'it was answered further down');
    // What the chat gave outside its replies stands at the chat's own top only.
    ctx.agentFiles = { ...port(ctx.agentFiles), givenElsewhere: () => [{ kind: 'removed', removed: { name: 'Plan', folder: false, files: 0 } }] };
    const given = (id) => drawnTo(id).querySelectorAll('.stream-event').filter(element => element.getAttribute('data-chat-part') === 'given-elsewhere').length;
    assert.deepEqual([given('long-50'), given('long-3')], [0, 1]);
});
test('what needs the owner is the same number on the page, on the way to it, and in the places that keep it', async () => {
    const { adapter, event } = await live();
    event({ ...made(EVENTS.get('confirmation'), 'confirmation', 0), kind: 'confirmation', confirmation_id: 'waits', expires_at: '2026-12-20T10:00:00Z' });
    const ctx = contextOf(adapter);
    const having = (root, name, wanted) => elements(root).filter(element => wanted === undefined ? element.hasAttribute(name) : element.getAttribute(name) === wanted).length;
    const inboxPage = () => {
        ctx.ui.libraryFilter = 'inbox';
        const drawn = PAGES.library(ctx);
        ctx.ui.libraryFilter = 'all';
        return drawn;
    };
    const places = {
        approvals: ctx.approvals.pending().length,
        codes: ctx.state.browserTasks.filter(task => task.codeRequest !== undefined).length,
        schedule: having(PAGES.schedule(ctx), 'data-attention'),
        memory: having(PAGES.memory(ctx), 'data-review-state', 'waiting'),
        files: having(inboxPage(), 'class', 'file-answers'),
    };
    for (const place of ['approvals', 'schedule', 'memory', 'files'])
        assert.ok(places[place] > 0, `something waits in ${place}: ${JSON.stringify(places)}`);
    const wanted = Object.values(places).reduce((sum, count) => sum + count, 0);
    const page = PAGES.notifications(ctx);
    assert.equal(elements(page).filter(element => element.getAttribute('id')?.startsWith('need-')).length, wanted);
    assert.equal(elements(page).find(element => element.getAttribute('class') === 'notification-count').textContent, String(wanted));
    assert.equal(elements(PAGES.rail(ctx)).find(element => element.getAttribute('class') === 'rail-count').textContent, String(wanted));
    // Each has an id of its own, for the keyboard to find it again.
    const ids = elements(page).map(element => element.getAttribute('id')).filter(id => id !== null);
    assert.equal(new Set(ids).size, ids.length, ids.join(' '));
});
test('a message in the outbox says it waits for the owner’s word on a file, and the next one can be written', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    const item = { id: 'one', command: { type: 'chat.send', chatId: 'main', text: 'Read it' }, phase: 'queued', detail: '', messageId: null };
    for (const [stage, title] of [['secret', 'waiting for your word'], ['files', 'waiting for a file to go in'], ['telling', 'letting Hatchling know of a file'], ['history', 'catching up with Hatchling'], [null, 'waiting its turn']]) {
        ctx.tray = { stage: chatId => chatId === 'main' ? stage : null, waits: () => stage, asker: () => 'outbox', unsure: () => [], mayMiss: () => false, holdsBox: () => false, hasFiles: () => false, withWords: () => false, count: () => 1, staged: () => [], sends: () => [], secrets: () => [], stop: () => null };
        assert.equal(outboxRow(ctx, item).getAttribute('aria-label'), `Message: Queued · ${title}`);
        assert.equal(PAGES.chat(ctx).querySelector('#composer').querySelector('textarea').readOnly, false);
    }
});
test('files are taken where they can be given: not in a messaging app’s chat', async () => {
    const { adapter } = await live();
    for (const [channelId, isTaken] of [[null, true], ['whatsapp', false]]) {
        const ctx = contextOf(adapter);
        Object.defineProperty(ctx, 'state', { get: () => { const state = adapter.getSnapshot(); return { ...state, mode: 'scripted', channels: [{ id: 'whatsapp', name: 'WhatsApp' }], chats: state.chats.map(chat => ({ ...chat, channelId })) }; } });
        assert.equal(PAGES.chat(ctx).dataset.drop !== undefined, isTaken);
    }
});
test('the app has the files go on as it hears of them, and warns before one is lost by leaving', async () => {
    const { adapter } = await live();
    const listeners = new Map();
    globalThis.addEventListener = (name, run) => { listeners.set(name, [...listeners.get(name) ?? [], run]); };
    const app = new App(adapter, new FakeElement('div'), new FakeElement('div'), new FakeElement('div'));
    const leaves = () => {
        const event = { isStopped: false, preventDefault() { this.isStopped = true; } };
        listeners.get('beforeunload').forEach(run => run(event));
        return event.isStopped;
    };
    assert.equal(leaves(), false);
    app.tray.add('main', [new File(['x'], 'a.txt')]);
    assert.equal(leaves(), true);
    // What only the adapter tells of, as how a file's send ended, is a step too.
    let steps = 0;
    app.tray.step = () => { steps++; };
    void adapter.inbox.give('main', new File(['x'], 'b.txt'));
    assert.ok(steps > 0);
    // A new conversation holds the message back before it's asked for.
    const order = [];
    app.tray.newAsked = (chatId) => {
        order.push(chatId);
        return null;
    };
    adapter.conversations.start = async (...given) => { order.push(given); return { ok: true, message: '' }; };
    await app.conversations.start('main', 'idea');
    assert.deepEqual(order, ['main', ['main', 'idea']]);
    // The way that deletes what was written in the last one is asked for as such (WO-081).
    await app.conversations.start('main', undefined, true);
    assert.deepEqual(order.splice(2), ['main', ['main', undefined, true]]);
    // Nor does one that waits for a choice of a model go into it: it's in its box before that's asked for.
    app.delivery.choosing = () => true;
    assert.equal(app.delivery.enqueue('main', 'For the old one', []), true);
    adapter.conversations.start = async () => { order.push(app.delivery.count('main'), app.ui.draft); return { ok: true, message: '' }; };
    await app.conversations.start('main');
    assert.deepEqual(order.slice(3), [0, 'For the old one']);
});
test('what’s held down isn’t drawn anew under it, whatever asks for that: the page, a run’s window, a browser’s or Settings, and nothing is once they’re closed (#1462)', async (t) => {
    const { adapter } = await live();
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const page = new EventTarget(), stop = watchPresses(page);
    const held = (what, change, draws) => {
        const before = draws();
        page.dispatchEvent(new Event('pointerdown'));
        change();
        assert.equal(draws(), before, `${what}: put off`);
        page.dispatchEvent(new Event('pointerup'));
        t.mock.timers.tick(0);
        assert.ok(draws() > before, `${what}: drawn once it’s let go`);
    };
    const frames = globalThis.requestAnimationFrame;
    try {
        const root = new FakeElement('div'), fill = root.replaceChildren;
        let pages = 0;
        root.replaceChildren = (...nodes) => { pages++; fill.apply(root, nodes); };
        const app = new App(adapter, root, new FakeElement('div'), new FakeElement('div'));
        globalThis.requestAnimationFrame = (run) => { run(); return 0; };
        held('the page', () => app.render(), () => pages);
    }
    finally {
        globalThis.requestAnimationFrame = frames;
    }
    const ctx = contextOf(adapter);
    const ears = new Set();
    let title = 0;
    adapter.subscribe = (run) => { ears.add(run); return () => { ears.delete(run); }; };
    const heard = () => { [...ears].forEach(run => run()); };
    // Each time it's looked at, a run and a browser's task have another name, and a skill another version: there's always something new to draw.
    Object.defineProperty(ctx, 'state', { get: () => { const state = adapter.getSnapshot(); return { ...state, threads: state.threads.map(thread => ({ ...thread, title: `${++title}` })), browserTasks: state.browserTasks.map(task => ({ ...task, title: `${++title}` })), skills: state.skills.map(skill => ({ ...skill, version: `${++title}` })) }; } });
    for (const [what, open] of [['a run', () => openActivity(ctx, ctx.state.threads[0].id)], ['a browser', () => openBrowserSession(ctx, ctx.state.browserTasks[0].id)], ['skills', () => openSettings(ctx, 'skills')], ['permissions', () => openSettings(ctx, 'permissions')]]) {
        open();
        const [, element] = ctx.opened.at(-1);
        let last = new Set(elements(element)), draws = 0;
        const drawn = () => {
            const now = elements(element);
            draws += now.every(each => last.has(each)) ? 0 : 1;
            last = new Set(now);
            return draws;
        };
        held(what, () => heard(), drawn);
        // Closed with something held down, by Escape: what waited isn't drawn any more.
        page.dispatchEvent(new Event('pointerdown'));
        heard();
        const before = drawn();
        for (const run of element.listeners.get('close') ?? [])
            run();
        page.dispatchEvent(new Event('pointerup'));
        t.mock.timers.tick(0);
        assert.deepEqual([drawn(), ears.size], [before, 0], `${what}: closed`);
    }
    stop();
});
test('a message that comes under a press isn’t said to be read till it’s drawn (#1462)', async (t) => {
    const { adapter } = await live();
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const page = new EventTarget(), stop = watchPresses(page);
    const app = new App(adapter, new FakeElement('div'), new FakeElement('div'), new FakeElement('div'));
    const read = [], { visibilityState, createRange } = document;
    Object.defineProperty(app, 'state', { get: () => ({ ...adapter.getSnapshot(), chats: adapter.getSnapshot().chats.map(chat => ({ ...chat, unread: 1 })) }) });
    app.run = (command) => { read.push(command.type); return Promise.resolve({ ok: true, message: '' }); };
    const looked = async () => { await Promise.resolve(); return read.splice(0); };
    // On the screen, and the chat at its end.
    Object.assign(document, { visibilityState: 'visible', createRange: () => ({}) });
    try {
        app.acknowledgeVisible();
        assert.deepEqual(await looked(), ['chat.read']);
        page.dispatchEvent(new Event('pointerdown'));
        app.acknowledgeVisible();
        assert.deepEqual(await looked(), []);
        page.dispatchEvent(new Event('pointerup'));
        t.mock.timers.tick(0);
        assert.deepEqual(await looked(), ['chat.read']);
    }
    finally {
        Object.assign(document, { visibilityState, createRange });
        stop();
    }
});
test('the caret stays by the letters it\'s at, and what\'s selected, as words come back above them', async () => {
    const { adapter } = await live();
    const app = new App(adapter, new FakeElement('div'), new FakeElement('div'), new FakeElement('div'));
    const input = new FakeElement('textarea');
    input.setSelectionRange = (...given) => { [input.selectionStart, input.selectionEnd, input.selectionDirection] = given; };
    const find = document.getElementById;
    document.getElementById = id => id === 'message-input' ? input : null;
    try {
        for (const [draft, at, back, drawn] of [['Milk and eggs', [5, 5, 'none'], 'Plan the week', [20, 20, 'none']], ['Milk and eggs', [0, 4, 'backward'], 'Plan the week', [15, 19, 'backward']], ['', [0, 0, 'none'], 'Plan the week', [13, 13, 'none']], ['Plan the week', [4, 4, 'none'], 'Plan the week', [4, 4, 'none']]]) {
            app.ui.draft = input.value = draft;
            input.setSelectionRange(...at);
            // The redraw keeps the numbers it finds there.
            app.render = () => { assert.deepEqual([input.selectionStart, input.selectionEnd, input.selectionDirection], drawn, draft); };
            app.recoverComposer('main', back, []);
            assert.equal(app.ui.draft.length - app.ui.draft.lastIndexOf(draft), draft.length);
        }
    }
    finally {
        document.getElementById = find;
    }
});
/** The chat drawn with the draft in its box: its box, what's said over it, Send, and what was heard, sent, or said in passing. */
async function composing(draft, change = () => { }) {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    ctx.sideChats = adapter.sideChats;
    ctx.ui.draft = draft;
    const heard = [];
    ctx.hear = words => { heard.push(words); };
    change(ctx);
    const drawn = () => {
        const all = elements(PAGES.chat(ctx));
        const by = id => all.find(element => element.getAttribute('id') === id);
        const fire = async (element, name, event = {}) => {
            for (const run of element.listeners.get(name))
                run({ preventDefault() { }, ...event });
            await settle();
        };
        const input = by('message-input');
        return {
            input, note: by('message-too-long'), button: all.find(element => element.getAttribute('aria-label') === 'Send message'),
            type: async (words) => { input.value = words; await fire(input, 'input'); },
            enter: () => fire(input, 'keydown', { key: 'Enter', shiftKey: false, isComposing: false }),
            submit: () => fire(all.find(element => element.getAttribute('aria-label') === 'Message composer'), 'submit'),
        };
    };
    return { ctx, heard, drawn, sent: () => ctx.delivery.entries(ctx.ui.chatId).length };
}
const WITH_FILE = 'Shorten it, send it in parts, or put it in a text file and add that with +.';
test('a message too long to send says by how much over its box, and stays there, whichever way it’s sent (#1602)', async () => {
    const long = 'x'.repeat(16 * 1024 + 1240);
    const { ctx, drawn, sent } = await composing(`  ${long}\n`);
    const page = drawn();
    await page.submit();
    await page.enter();
    assert.deepEqual([sent(), ctx.ui.draft], [0, `  ${long}\n`], 'nothing was sent, and nothing is lost');
    const words = `Too long to send, by about 1,240 characters. ${WITH_FILE}`;
    assert.deepEqual([page.note.hidden, page.note.textContent, page.button.disabled, page.button.title], [false, words, true, 'Too long to send']);
    assert.ok(page.input.getAttribute('aria-describedby').split(' ').includes('message-too-long'));
    assert.deepEqual(ctx.toasts, [words, words], 'pressed all the same, it’s said again');
});
test('what’s said of a message too long goes by what’s in the box, and who hears the page is told once (#1602)', async () => {
    const { heard, drawn, sent } = await composing('Hello');
    const page = drawn();
    assert.deepEqual([page.note.hidden, page.note.textContent, page.button.disabled], [true, '', false], 'nothing is said of one that fits');
    await page.type('x'.repeat(16 * 1024));
    assert.deepEqual([page.note.hidden, page.button.disabled, page.button.title, heard], [true, false, 'Send message', []], 'as long as one may be');
    const over = [];
    for (const more of [1, 2, 300]) {
        await page.type('x'.repeat(16 * 1024 + more));
        over.push(page.note.textContent);
    }
    assert.deepEqual(over, ['1 character', '2 characters', '300 characters'].map(by => `Too long to send, by about ${by}. ${WITH_FILE}`));
    assert.deepEqual(heard, [over[0]], 'not at each key');
    // Drawn anew, as whenever anything is heard: nothing more is said.
    drawn();
    assert.equal(heard.length, 1);
    await page.type('Hello');
    assert.deepEqual([page.note.hidden, page.note.textContent, heard.slice(1)], [true, '', ['Your message is no longer too long.']]);
    await page.type('語'.repeat(5462));
    assert.equal(page.note.textContent, `Too long to send, by about 1 character. ${WITH_FILE}`);
    await page.type('');
    assert.deepEqual(heard.slice(2), [page.note.textContent === '' ? `Too long to send, by about 1 character. ${WITH_FILE}` : '?', ''], 'of an empty box nothing is');
    await page.type('Hello');
    await page.submit();
    assert.equal(sent(), 1, 'and it’s sent');
});
test('a side chat takes no files, so none is offered for a message too long (#1602)', async () => {
    const { ctx, heard, drawn } = await composing('x'.repeat(16 * 1024 + 5), ctx => {
        const main = ctx.state.chats.find(chat => chat.id === 'main');
        const state = { ...ctx.state, chats: [main, { ...main, id: 'chat-1', title: 'Garden' }] };
        Object.defineProperty(ctx, 'state', { get: () => state });
        ctx.ui.chatId = 'chat-1';
    });
    const page = drawn();
    assert.equal(page.note.textContent, 'Too long to send, by about 5 characters. Shorten it, or send it in parts.');
    assert.deepEqual(heard, [page.note.textContent]);
    // Another chat opened, whose own draft is short: this one's doesn't fit any better for it.
    [ctx.ui.chatId, ctx.ui.draft] = ['main', 'Hello'];
    drawn();
    assert.equal(heard.length, 1);
    [ctx.ui.chatId, ctx.ui.draft] = ['chat-1', 'x'.repeat(16 * 1024 + 5)];
    drawn();
    assert.deepEqual(heard, [page.note.textContent, page.note.textContent], 'back in it, it is said again');
});
test('only the demo and Hatchling’s own fixed texts ask for links', () => {
    // Another caller that asks has to be looked at, and added here and to the list in the threat note.
    const asking = {};
    for (const file of readdirSync(new URL('../../src/', import.meta.url), { recursive: true }).map(name => name.replaceAll('\\', '/')).filter(name => name.endsWith('.ts')).sort())
        for (const [, how] of readFileSync(new URL(`../../src/${file}`, import.meta.url), 'utf8').matchAll(/\blinks: ([^,})]+?) ?[,})]/gu))
            if (/^true$|mode/u.test(how))
                (asking[how === 'true' ? 'fixed' : how] ??= []).push(file);
    assert.deepEqual(asking, {
        fixed: ['app/support.ts', 'app/support.ts', 'features/settings/security.ts', 'features/settings/settings.ts', 'features/settings/settings.ts'],
        "ctx.state.mode === 'scripted'": ['features/activity/activity.ts', 'features/chat/code-block.ts', 'features/feed/feed.ts', 'features/feed/feed.ts', 'features/library/library.ts', 'features/library/markdown-editor.ts', 'features/library/viewer.ts', 'features/library/viewer.ts', 'features/memory/memory.ts'],
        "this.state.mode === 'scripted'": ['app/controller.ts'],
    });
});
