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
    replaceWith() { }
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
    after() { }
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
        const wanted = selector.split(',').map(one => /^([a-z0-9]*)(?:#([\w-]+))?((?:\.[\w-]+)*)$/u.exec(one.trim()));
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
const { ChatDelivery } = await load('features/chat/delivery');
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
    const kind = { list_library: 'library', list_inbox: 'inbox', list_decisions: 'decisions', list_covered: 'covered', open_artifact: 'artifact_opened' }[action.action] ?? action.action.replace(/^(?:manage|read)_/u, '');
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
const { openViewer } = await load('features/library/viewer');
const { openMemoryFile, openMemoryViewer } = await load('features/library/memory-viewer');
const { openBrowserSession } = await load('features/browser/session');
const { openSearch, searchRow } = await load('features/search/search');
const { ContentLoading } = await load('app/content-loading');
const { openSettings } = await load('features/settings/settings');
const { searchWorkspace } = await load('features/search/search-model');
const { FileTray } = await load('features/chat/file-tray');
const { App } = await load('app/controller');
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
        openArtifact: (id) => openViewer(ctx, id), openThread: (id) => openActivity(ctx, id), openBrowser: (id) => openBrowserSession(ctx, id), openSettings: (tab) => openSettings(ctx, tab), openMemoryDocument: (id) => openMemoryViewer(ctx, id), openSearch: () => openSearch(ctx),
    };
    for (const port of ['codes', 'call', 'inbox', 'agentFiles', 'conversations', 'usage', 'model', 'setup', 'goals', 'feed', 'ideas', 'review', 'runs', 'memoryDetails', 'attention', 'happenings'])
        ctx[port] = adapter[port];
    for (const nothing of ['render', 'navigate', 'stayInChat', 'endOfChat', 'prefillComposer', 'saveComposer', 'completeQueuedDraft', 'stageAttachment', 'recoverComposer', 'openScenarios', 'createArtifact'])
        ctx[nothing] = () => { };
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
test('Send gives the files beside a message, which stays in its box, held, till they are in', async () => {
    const { adapter } = await live();
    const ctx = contextOf(adapter);
    // The agent is at work, so Stop is there till the owner has something to send.
    Object.defineProperty(ctx, 'state', { get: () => ({ ...adapter.getSnapshot(), turn: 'working' }) });
    const sent = [];
    ctx.delivery = Object.assign(new ChatDelivery(adapter, () => { }, undefined, () => { }), { blockedReason: () => null, enqueue: (...given) => sent.push(given) > 0 });
    ctx.tray = new FileTray({ stepped() { }, caughtUp: () => true, calling: () => false, chats: () => ['main'], untold: () => [], taken: () => 0, queued: () => false, conversation: () => '', resume() { }, asks() { }, inbox: adapter.inbox, connected: () => false, working: () => true, draft: () => ctx.ui.draft.trim(), deliver: () => true, changed() { }, stopped() { } });
    const composer = () => {
        const form = PAGES.chat(ctx).querySelector('#composer');
        const part = name => elements(form).find(element => element.getAttribute('aria-label') === name);
        return { form, input: form.querySelector('textarea'), send: part('Send message'), give: part('Give Hatchling files'), stop: part('Stop'), hint: form.parentElement.querySelector('#file-tray-wordless') };
    };
    assert.deepEqual([composer().send.hidden, composer().hint], [true, null]);
    ctx.tray.add('main', [new File(['x'], 'a.txt')]);
    const before = composer();
    assert.deepEqual([before.send.hidden, before.send.disabled, before.stop.hidden, before.hint.hidden, before.input.getAttribute('aria-describedby')], [false, false, true, false, 'file-tray-wordless'], 'files go without words, and the page says what that means');
    ctx.ui.draft = 'Read it';
    assert.equal(composer().hint.hidden, true);
    for (const run of composer().form.listeners.get('submit'))
        run({ preventDefault() { } });
    await settle();
    const after = composer();
    assert.deepEqual([sent, ctx.tray.stage('main'), after.input.readOnly, after.give.disabled, after.send.disabled, after.stop.hidden], [[], 'connection', true, true, true, false], 'the message didn’t go before its file');
    assert.equal(after.input.getAttribute('aria-describedby'), 'file-tray-note');
    ctx.tray.hold();
    assert.deepEqual([composer().input.readOnly, composer().give.disabled === true, ctx.ui.draft], [false, false, 'Read it']);
    ctx.tray.remove(ctx.tray.staged('main')[0].id);
    for (const run of composer().form.listeners.get('submit'))
        run({ preventDefault() { } });
    await settle();
    assert.deepEqual(sent.map(([chatId, text]) => [chatId, text]), [['main', 'Read it']], 'with no file it goes as it did');
    // A file given is on the owner's side of the chat, not the agent's.
    const given = ctx.state.messages.find(message => message.kind === 'notice' && adapter.inbox.given(message.id) !== undefined);
    const row = elements(PAGES.chat(ctx)).find(element => element.getAttribute('data-message-id') === given.id);
    assert.match(row.getAttribute('class'), /^message-row user /u);
    assert.ok(row.querySelector('.given-in'));
});
test('what needs the owner is the same number on the page, on the way to it, and in the places that keep it', async () => {
    const { adapter, event } = await live();
    event({ ...made(EVENTS.get('confirmation'), 'confirmation', 0), kind: 'confirmation', confirmation_id: 'waits', expires_at: '2026-12-20T10:00:00Z' });
    const ctx = contextOf(adapter);
    const having = (root, name, wanted) => elements(root).filter(element => wanted === undefined ? element.hasAttribute(name) : element.getAttribute(name) === wanted).length;
    const places = {
        approvals: ctx.approvals.pending().length,
        codes: ctx.state.browserTasks.filter(task => task.codeRequest !== undefined).length,
        schedule: having(PAGES.schedule(ctx), 'data-attention'),
        memory: having(PAGES.memory(ctx), 'data-review-state', 'waiting'),
    };
    for (const place of ['approvals', 'schedule', 'memory'])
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
    for (const [stage, title] of [['secret', 'waiting for your word'], ['files', 'waiting for a file to go in'], ['history', 'catching up with Hatchling'], [null, 'waiting its turn']]) {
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
    app.tray.moved = chatId => order.push(chatId);
    adapter.conversations.start = async (...given) => { order.push(given); return { ok: true, message: '' }; };
    await app.conversations.start('main', 'idea');
    assert.deepEqual(order, ['main', ['main', 'idea']]);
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
