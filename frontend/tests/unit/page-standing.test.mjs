// Where a page stands without a connection, or while its list is read (#612):
// the connection's own words with a way back, words anyone can see while it's
// read, a Try again that says how it goes, and nothing said or offered that
// isn't known. And the answers to an approval, kept in sight of what they
// answer. Over a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
/** Where one stands, as a test says. */
let boxOf = () => ({ left: 0, top: 0, right: 0, bottom: 0 });
/** What's on the page. */
let page = null;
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
    names = new Set();
    isConnected = false;
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    classList = { add: name => this.names.add(name), remove: name => this.names.delete(name), toggle: (name, on) => { on ? this.names.add(name) : this.names.delete(name); }, contains: name => this.names.has(name) };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector(selector) { const role = /^\[role="(\w+)"\]$/u.exec(selector)?.[1]; return role === undefined ? null : findAll(this, element => element.getAttribute('role') === role)[0] ?? null; }
    getBoundingClientRect() { return boxOf(this); }
    contains(node) { return node === this || this.childNodes.some(child => child instanceof FakeElement && child.contains(node)); }
    querySelectorAll() { return []; }
    focus() { document.activeElement = this; }
    get id() { return this.attributes.get('id') ?? ''; }
    set id(value) { this.attributes.set('id', value); }
    get textContent() { return text(this); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
class TextArea extends FakeElement {
    selectionStart = 0;
    selectionEnd = 0;
    setSelectionRange() { }
}
let isTouch = false;
const byId = new Map();
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.HTMLTextAreaElement = TextArea;
globalThis.HTMLInputElement = class extends FakeElement {
};
globalThis.HTMLDetailsElement = class extends FakeElement {
};
globalThis.innerWidth = 1200;
globalThis.requestAnimationFrame = () => 0;
globalThis.matchMedia = query => ({ matches: /pointer: coarse/u.test(query) && isTouch });
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: id => byId.get(id) ?? null, querySelector: sought => byId.get(sought) ?? null, elementFromPoint: () => null, querySelectorAll: sought => page === null || sought !== '[data-answers]' ? [] : findAll(page, element => element.dataset.answers !== undefined), activeElement: null, body: null, addEventListener() { } };
const { handKeyboardOn, isAtEnd, replacePreservingFocus, wasLeftAtEnd } = await import('../../dist/app/components/dom.js');
const { listFailed, listUnread, loadingEnded } = await import('../../dist/app/components/content-state.js');
const { connectionSeen } = await import('../../dist/app/features/connection/standing.js');
const { renderFeed } = await import('../../dist/app/features/feed/feed.js');
const { renderIdeas } = await import('../../dist/app/features/ideas/ideas.js');
const { renderGoals } = await import('../../dist/app/features/goals/goals.js');
const { renderMemory } = await import('../../dist/app/features/memory/memory.js');
const { liveNotifications } = await import('../../dist/app/features/notifications/notifications.js');
const { createJob, renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { attentionSection, renderContextSchedules } = await import('../../dist/app/features/context/schedules.js');
const { renderHistory } = await import('../../dist/app/features/context/panel.js');
const { renderBrowser } = await import('../../dist/app/features/browser/browser.js');
const { openBrowserSession } = await import('../../dist/app/features/browser/session.js');
const { renderLibrary } = await import('../../dist/app/features/library/library.js');
const { skillsTab } = await import('../../dist/app/features/settings/skills.js');
const { permissionsTab } = await import('../../dist/app/features/settings/permissions.js');
const { renderTaskApprovalQueue, taskApprovalRecord } = await import('../../dist/app/features/approvals/surfaces.js');
const { domainApprovalNotice } = await import('../../dist/app/features/approvals/domain.js');
const { purchaseCard } = await import('../../dist/app/features/chat/purchase-card.js');
const { DialogManager } = await import('../../dist/app/components/dialog.js');
const { leaveLibrary } = await import('../../dist/app/app/library-place.js');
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
const byIdIn = (node, id) => findAll(node, element => element.getAttribute('id') === id)[0];
const press = node => node.listeners.get('click')({ preventDefault() { }, stopPropagation() { } });
const flush = () => new Promise(resolve => setImmediate(resolve));
const LOST = { kind: 'unavailable', detail: 'Hatchling isn’t answering.' };
const READY = { kind: 'ready', detail: '' };
/** The app on a live install, its connection as `connection`. */
function context(connection, parts = {}, state = {}, ui = {}) {
    const shown = { reconnects: 0, went: [], drawn: 0, dialogs: [] };
    return {
        shown,
        state: { mode: 'live', goals: [], jobs: [], ideas: [], posts: [], memory: [], browserTasks: [], purchases: [], connectors: [], providers: [], skills: [], permissions: [], websitePermissions: [], signedInSites: [], artifacts: [], chats: [], publications: [], threads: [], settings: {}, ...state },
        ui: { chatId: 'main', goalFilter: 'active', scheduleFilter: 'all', ideaFilter: 'suggested', feedPromptOpen: false, libraryFilter: 'all', libraryLayout: 'grid', librarySort: 'opened', navSearch: '', selectionMode: false, selectedArtifacts: new Set(), keptFilter: 'all', ...ui },
        delivery: { connection, port: {}, reconnect: () => { shown.reconnects++; return Promise.resolve(); } },
        contentLoading: { read: () => ({ phase: 'ready', visible: false }) },
        approvals: { pending: () => [], requests: [], notices: () => [], state: () => null },
        dialogs: { open: (title, body) => { const ref = { title, body, close() { } }; shown.dialogs.push(ref); return ref; }, confirm() { } },
        navigate: (...to) => shown.went.push(to), render: () => { shown.drawn++; }, toast() { },
        ...parts,
    };
}
const GOAL = { id: 'g1', title: 'Read more', description: '', pulse: '', kind: 'user', status: 'active', sampleOnly: false, history: [], links: [], automations: [] };
const JOB = { id: 'sch-1', title: 'Stretch', kind: 'time', schedule: 'Every day at 08:00', recurring: true, limit: '', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'Wed 08:00' };
const TASK = { id: 't1', title: 'Compare prices', step: 'Reading', site: 'shop.example', state: 'running', controller: 'agent', statusTitle: '', constraints: [], granted: [], attemptsRemaining: 0, credentialReference: null, challenge: 'none', continuedFrom: null, blocker: '', lastConfirmedState: '' };
const NAV = { detail: null, id: null, open() { }, back() { }, refresh() { } };
const yes = () => Promise.resolve(true);
const files = kind => ({ waiting: () => [], waitingUnread: () => 0, waitingFailed: () => false, held: () => undefined, current: () => kind === 'failed' ? { kind, detail: 'It said no.' } : { kind }, retry: yes, refresh: yes, clearChosen() { }, downloadProgress: () => null, chosen: () => new Set() });
const memory = listed => ({ mode: () => 'automatic', listed: () => listed, loop: () => ({ kind: 'unread' }), usage: () => ({ kind: 'unread' }), forgotten: () => ({ kind: 'unread' }), inChats: () => [], of: () => undefined, retry: yes });
/** Every page with a list of its own, the list as `listed`. */
const PAGES = {
    goals: (connection, listed) => renderGoals(context(connection, { goals: { listed: () => listed, opened: yes } })),
    ideas: (connection, listed) => renderIdeas(context(connection, { ideas: { current: () => ({ kind: listed, detail: '' }), opened: yes } })),
    feed: (connection, listed) => renderFeed(context(connection, { feed: { current: () => ({ kind: listed, detail: '' }), retry: yes } })),
    notifications: (connection, listed) => liveNotifications(context(connection, { attention: { items: () => [], view: () => listed }, happenings: { items: () => [], missing: () => listed === 'failed' ? ['your feed'] : [], read: () => false, isNew: () => false, shown() { } } })),
    schedule: (connection, listed) => renderSchedule(context(connection, { attention: { items: () => [], listed: () => listed, retry: yes } })),
    memory: (connection, listed) => renderMemory(context(connection, { memoryDetails: memory(listed) })),
    library: (connection, listed) => renderLibrary(context(connection, { agentFiles: files(listed) })),
    documents: (connection, listed) => renderLibrary(context(connection, { agentFiles: files(listed) }, {}, { libraryFilter: 'documents' })),
    inbox: (connection, listed) => renderLibrary(context(connection, { inbox: files(listed) }, {}, { libraryFilter: 'inbox' })),
    skills: (connection, listed) => skillsTab(context(connection, { keptLists: { listed: () => listed, retry: yes } }), NAV),
    websites: (connection, listed) => permissionsTab(context(connection, { keptLists: { listed: () => listed, retry: yes } }), { ...NAV, detail: 'websites' }),
    'signed-in sites': (connection, listed) => permissionsTab(context(connection, { keptLists: { listed: () => listed, retry: yes } }), { ...NAV, detail: 'signed-in' }),
    'scheduled permissions': (connection, listed) => permissionsTab(context(connection, { attention: { items: () => [], listed: () => listed, retry: yes } }), { ...NAV, detail: 'permission-scheduled' }),
};
test('without a connection every page says the connection\'s own words once, with a way back, and no page loads for ever', () => {
    for (const [name, page] of Object.entries(PAGES))
        for (const listed of ['unread', 'failed'])
            for (const [connection, label, action] of [[LOST, 'Service is unavailable', 'Reconnect'], [{ kind: 'locked', detail: 'Unlock it.' }, 'Hatchling is locked', 'Check again'], [{ kind: 'reconnecting', detail: 'One moment.' }, 'Reconnecting', 'Check connection']]) {
                const root = page(connection, listed), said = text(root), where = `${name}, ${listed}, ${connection.kind}`;
                assert.equal(said.split(label).length, 2, `${where}: ${said}`);
                assert.ok(said.includes(connection.detail), where);
                assert.equal(named(root, action).length, 1, where);
                assert.equal(findAll(root, element => element.getAttribute('aria-busy') === 'true').length, 0, `${where}: nothing loads`);
                assert.doesNotMatch(said, /Loading|No goals|No ideas|No skills|Nothing yet|Nothing kept|Nothing’s scheduled|No pictures|No documents|what was last read|Try again/u, where);
            }
});
test('Reconnect on a page reconnects', () => {
    const ctx = context(LOST, { goals: { listed: () => 'unread', opened: yes } });
    const again = byIdIn(renderGoals(ctx), 'reconnect-page');
    press(again);
    assert.equal(ctx.shown.reconnects, 1);
    assert.equal(again.getAttribute('data-focus-next'), 'main');
});
test('after a drop, lists already read stay, said to be the last ones read; connected or in the demo nothing is said', () => {
    const goals = connection => text(renderGoals(context(connection, { goals: { listed: () => 'read', opened: yes } }, { goals: [GOAL] })));
    assert.match(goals(LOST), /What you see here is what was last read\..*Read more/u);
    assert.doesNotMatch(goals(READY), /last read|unavailable/u);
    assert.match(text(renderSchedule(context(LOST, { attention: { items: () => [], listed: () => 'read' } }, { jobs: [JOB] }))), /what was last read\..*Stretch/u);
    assert.match(text(renderBrowser(context(LOST, {}, { browserTasks: [TASK] }))), /what was last read/u);
    const demo = context(LOST, {}, { mode: 'scripted' });
    assert.doesNotMatch(text(renderBrowser(demo)), /unavailable/u);
});
test('the Browser page says it isn\'t browsing only when that\'s known, and offers no Take over with no connection to send it over', () => {
    assert.match(text(renderBrowser(context(READY))), /isn’t browsing right now/u);
    assert.doesNotMatch(text(renderBrowser(context(LOST))), /isn’t browsing/u);
    const at = connection => named(renderBrowser(context(connection, {}, { browserTasks: [TASK] })), 'Take over').length;
    assert.deepEqual([at(READY), at(LOST)], [1, 0]);
    const stops = connection => buttons(renderBrowser(context(connection, {}, { browserTasks: [TASK] }))).map(text).filter(words => /Take over|Hand|Cancel|Stop/u.test(words)).length;
    assert.ok(stops(READY) > 0);
    assert.equal(stops(LOST), 0);
});
test('the browser beside the chat, its connection gone, offers nothing that wouldn\'t reach it, and does again once it\'s back', () => {
    for (const task of [TASK, { ...TASK, challenge: 'waiting' }, { ...TASK, controller: 'user', codeRequest: { origin: 'https://shop.example' } }]) {
        const header = new FakeElement('header'), body = new FakeElement('div');
        let changed = null;
        const ctx = context(READY, {
            codes: { give: yes },
            adapter: { subscribe: listener => { changed = listener; return () => { }; } },
            dock: { open: (title, content) => { body.append(content); return { element: { querySelector: () => header, append() { }, addEventListener() { } }, close() { } }; } },
        }, { browserTasks: [task] });
        const offers = () => [...buttons(header), ...buttons(body)].map(button => text(button) || button.getAttribute('aria-label')).filter(words => words !== 'Close browser session');
        openBrowserSession(ctx, 't1');
        const all = offers();
        assert.ok(all.includes('Stop') && all.length > 1, all.join(', '));
        ctx.delivery.connection = LOST;
        changed();
        assert.deepEqual(offers(), []);
        assert.match(text(header), /Not connected: this is what it last showed\./u);
        ctx.delivery.connection = READY;
        changed();
        assert.deepEqual(offers(), all);
        assert.doesNotMatch(text(header), /Not connected/u);
    }
});
test('what stands for a list moves as its rows do, by a key of its own', () => {
    const keys = node => findAll(node, element => element.getAttribute('data-motion') !== null).map(element => element.getAttribute('data-motion'));
    assert.deepEqual(keys(PAGES.goals(READY, 'unread'))[0], 'loading-your goals');
    assert.deepEqual(keys(PAGES.goals(READY, 'failed'))[0], 'failed-goals');
    assert.deepEqual(keys(PAGES.goals(LOST, 'unread'))[0], 'connection');
    assert.ok(keys(PAGES.goals(READY, 'read')).some(key => /^empty-No goals yet/u.test(key)));
    const library = keys(renderLibrary(context(READY, { agentFiles: { ...files('read'), current: () => ({ kind: 'read', files: [{ id: 'f1', name: 'a.pdf', bytes: 1, sha256: '', keptAt: '2026-11-17T09:00:00Z', reply: null, conversation: 1 }], folders: [], unnamed: [], standing: { conversation: 1, given: 0, givenLimit: 16, read: 0, readLimit: 134217728, files: 1, fileLimit: 64, filesInAll: 1, filesInAllLimit: 4096, bytes: 1, byteLimit: 268435456, off: false } }), downloading: () => false, look: () => undefined } }, {}, { navSearch: 'a' })));
    for (const key of ['library-search-note', 'given-f1', 'given-standing', 'given-provenance'])
        assert.ok(library.includes(key), `${key}: ${library.join(', ')}`);
    assert.equal(new Set(library).size, library.length);
});
test('while a list is read that\'s said in sight, and after ten seconds that it\'s slow, through the redraws', () => {
    loadingEnded();
    const said = now => findAll(listUnread('your goals', 'ideas', 'grid', now), element => element.getAttribute('role') === 'status')[0];
    assert.equal(text(said(1000)), 'Loading your goals…');
    assert.doesNotMatch(said(1000).getAttribute('class') ?? '', /sr-only/u);
    assert.equal(text(said(10999)), 'Loading your goals…');
    assert.match(text(said(11000)), /taking longer than usual/u);
    // A drop ends the wait, whatever page is open: once back it starts anew. A change of a connection that's there doesn't.
    connectionSeen(context(READY));
    assert.match(text(said(19999)), /taking longer than usual/u);
    connectionSeen(context(LOST));
    assert.equal(text(said(20000)), 'Loading your goals…');
});
test('Try again says that it\'s trying, starts nothing a second time, and says when it failed again', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    let asked = 0, end = null;
    const again = () => { asked++; return new Promise((resolve, reject) => { end = { resolve, reject }; }); };
    const draw = () => listFailed('test list', 'It said no.', again);
    // As the page is: what's drawn takes the place of what was there once it's all there.
    let there = null;
    const show = root => {
        for (const on of [false, true]) {
            if (there !== null)
                for (const element of findAll(there, () => true))
                    element.isConnected = on;
            there = root;
        }
        return root;
    };
    const state = root => { const [button] = buttons(root); return [text(button), button.getAttribute('aria-disabled'), button.getAttribute('disabled')]; };
    let page = show(draw());
    assert.deepEqual(state(page), ['Try again', 'false', null]);
    assert.doesNotMatch(text(page), /Tried again/u);
    press(buttons(page)[0]);
    // It keeps the keyboard, so it's off by what it says and does.
    assert.deepEqual(state(page), ['Trying…', 'true', null]);
    press(buttons(page)[0]);
    // Drawn again meanwhile it's the same one, still trying.
    page = show(draw());
    assert.deepEqual(state(page), ['Trying…', 'true', null]);
    // One that takes long says so, through a redraw too, and no more once it has ended.
    t.mock.timers.tick(9999);
    assert.doesNotMatch(text(page), /longer/u);
    t.mock.timers.tick(1);
    assert.match(text(page), /It’s taking longer than usual\. It shows here once it’s read\./u);
    page = show(draw());
    assert.match(text(page), /taking longer than usual/u);
    press(buttons(page)[0]);
    assert.equal(asked, 1);
    end.resolve(false);
    await flush();
    assert.deepEqual(state(page), ['Try again', 'false', null]);
    assert.match(text(page), /Tried again at .+, and it still couldn’t be read\./u);
    assert.doesNotMatch(text(page), /longer/u);
    page = show(draw());
    assert.match(text(page), /still couldn’t be read/u, 'and through a redraw');
    // Read by itself since, or the page left: what was tried before says nothing of the next time.
    show(new FakeElement('main'));
    page = show(draw());
    assert.doesNotMatch(text(page), /still couldn’t/u);
    press(buttons(page)[0]);
    assert.doesNotMatch(text(page), /longer/u, 'the next try starts a wait of its own');
    end.resolve(false);
    await flush();
    press(buttons(page)[0]);
    assert.doesNotMatch(text(page), /still couldn’t/u, 'not while it tries');
    t.mock.timers.tick(9000);
    end.reject(new Error('lost'));
    await flush();
    t.mock.timers.tick(9000);
    assert.match(text(page), /still couldn’t be read/u);
    press(buttons(page)[0]);
    assert.doesNotMatch(text(page), /longer/u, 'nor does a wait that ended go on');
    end.resolve(true);
    await flush();
    assert.doesNotMatch(text(draw()), /still couldn’t/u, 'read, the next failure starts anew');
});
test('without the schedules the Feed shows no form and no Save, says so, and asks for them again', async () => {
    const asked = [];
    const page = (schedules, connection = READY) => renderFeed(context(connection, { feed: { current: () => ({ kind: 'read', schedules, setup: null, writing: false }), retry: () => { asked.push('retry'); return Promise.resolve(true); }, save: () => { asked.push('save'); return Promise.resolve({ ok: true, message: '' }); } } }));
    const forms = root => findAll(root, element => element.tagName === 'form' || element.tagName === 'textarea').length;
    assert.ok(forms(page('read')) > 0);
    for (const schedules of ['unread', 'failed']) {
        assert.equal(forms(page(schedules)), 0, schedules);
        assert.doesNotMatch(text(page(schedules)), /Tell Hatchling what to write|Save/u, schedules);
        // Nor over a connection that went before they were read.
        assert.equal(forms(page(schedules, LOST)), 0, schedules);
    }
    assert.match(text(page('unread')), /Loading your feed prompt…/u);
    const failed = page('failed');
    assert.match(text(failed), /Hatchling couldn’t read your feed prompt/u);
    press(named(failed, 'Try again')[0]);
    await flush();
    assert.deepEqual(asked, ['retry']);
});
test('skills that couldn\'t be read aren\'t said to be none, nor are sites; Permissions counts only what was read', async () => {
    const lists = listed => ({ listed: () => listed, retry: yes });
    assert.match(text(skillsTab(context(READY, { keptLists: lists('read') }), NAV)), /No skills yet/u);
    // Switched off, it says that, and nothing of how one would run.
    const off = connection => text(skillsTab(context(connection, { keptLists: lists('off') }), NAV));
    assert.match(off(READY), /^Your skillsSkills are switched off on this install\./u);
    assert.doesNotMatch(off(READY), /No skills yet|once you enable|only after you enable/u);
    assert.match(off(LOST), /what was last read\..*switched off/u);
    // Without a connection the counts were read, or nothing on the page was.
    const intro = (...listed) => text(permissionsTab(context(LOST, { keptLists: { listed: list => list === 'sites' ? listed[0] : listed[1], retry: yes }, attention: { items: () => [], listed: () => listed[2] } }), NAV));
    for (const none of [['unread', 'unread', 'unread'], ['failed', 'unread', 'failed']])
        assert.doesNotMatch(intro(...none), /last read/u);
    for (const some of [['read', 'failed', 'failed'], ['failed', 'read', 'unread'], ['unread', 'unread', 'read']])
        assert.match(intro(...some), /What you see here is what was last read\./u);
    for (const listed of ['unread', 'failed']) {
        assert.doesNotMatch(text(skillsTab(context(READY, { keptLists: lists(listed) }), NAV)), /No skills yet/u, listed);
        const rows = findAll(permissionsTab(context(READY, { keptLists: lists(listed), attention: { items: () => [], listed: () => listed } }), NAV), element => /permission-navigation/u.test(element.getAttribute('class') ?? '')).map(text);
        assert.deepEqual(rows, ['Websites', 'Signed-in sites', 'Scheduled tasks'], listed);
        for (const detail of ['websites', 'signed-in']) {
            const page = text(permissionsTab(context(READY, { keptLists: lists(listed) }), { ...NAV, detail }));
            assert.match(page, listed === 'failed' ? /couldn’t load/u : /Loading your/u, detail);
            assert.doesNotMatch(page, /No sites|haven’t|None yet|no signed-in/iu, detail);
        }
    }
    assert.match(text(skillsTab(context(READY, { keptLists: lists('failed') }), NAV)), /Your skills couldn’t load/u);
    const scheduled = listed => text(permissionsTab(context(READY, { attention: { items: () => [], listed: () => listed, retry: yes } }), { ...NAV, detail: 'permission-scheduled' }));
    assert.match(scheduled('failed'), /Your schedules couldn’t load/u);
    assert.doesNotMatch(scheduled('read'), /couldn’t/u);
});
test('schedules that couldn\'t be read are said beside something else that needs the owner, and what Hatchling can\'t read has a Try again', async () => {
    const held = { id: 'hook:hk-1', title: 'Held', detail: 'Why it waits.', when: '', result: null, actions: ['resolve'] };
    let asked = 0;
    const port = items => ({ items: () => items, listed: () => 'failed', retry: () => { asked++; return Promise.resolve(false); } });
    for (const render of [renderSchedule, renderContextSchedules]) {
        const page = render(context(READY, { attention: port([held]) }));
        assert.match(text(page), /Held/u);
        assert.match(text(page), /couldn’t (?:load|read your schedules)/u);
    }
    const unread = { id: 'unread:schedules', title: 'Your schedules', detail: 'Hatchling can’t read its schedules.', when: '', result: null, actions: [] };
    for (const render of [renderSchedule, renderContextSchedules]) {
        const page = render(context(READY, { attention: port([unread]) }));
        assert.equal(named(page, 'Try again').length, 1, 'one, and it\'s said once');
        assert.doesNotMatch(text(page), /couldn’t (?:load|read your schedules)/u);
        press(named(page, 'Try again')[0]);
        await flush();
    }
    assert.equal(asked, 2);
});
test('Schedule something opens the form for it', () => {
    const ctx = context(READY, { attention: { items: () => [], listed: () => 'read' } });
    press(byIdIn(renderSchedule(ctx), 'schedule-first'));
    assert.equal(ctx.shown.dialogs.length, 1);
    assert.ok(findAll(ctx.shown.dialogs[0].body, element => element.tagName === 'form').length + (ctx.shown.dialogs[0].body.tagName === 'form' ? 1 : 0) > 0);
});
test('what\'s searched for in the Library ends as it\'s left, and not before', () => {
    const at = (route, next) => { const ui = { route, navSearch: 'budget' }; leaveLibrary(ui, next); return ui.navSearch; };
    assert.deepEqual([at('library', 'chat'), at('library', 'library'), at('goals', 'chat')], ['', 'budget', 'budget']);
});
test('the Activity tab takes out marks in pairs or cut off, and keeps what was said with them', () => {
    const said = words => text(renderHistory(context(READY, {}, { threads: [{ id: 'r1', name: 'Run', subtitle: words, state: 'done', time: '09:00' }] })));
    for (const [words, shown] of [['Order the **peas** and `kale`', 'Order the peas and kale'], ['2**8 is 256', '2**8 is 256'], ['2**8 and 2**9', '2**8 and 2**9'], ['A **long line cut…', 'A long line cut…'], ['Run `npm te…', 'Run npm te…'], ['a ` alone', 'a ` alone']])
        assert.ok(said(words).includes(shown), `${words}: ${said(words)}`);
});
/** The chat's dock with one request in it. */
function dock(request = {}) {
    const asked = { id: 'a1', chatId: 'main', title: 'Read a page?', description: 'On example.org.', scopes: ['once'], fields: [], digest: 'd', status: 'pending', revision: 1, evidence: [], impact: [], consequence: '', details: [], risk: 'low', category: 'network', ...request };
    return context(READY, { approvals: { pending: () => [asked], requests: [asked], notices: () => [], state: () => undefined } });
}
test('an approval\'s answers are its last part, stuck to the dock\'s foot, which says while there\'s more to read', () => {
    const observed = [];
    globalThis.ResizeObserver = class {
        constructor(look) { this.look = look; }
        observe(node) { observed.push([node, this.look]); }
    };
    // Nothing is said to who listens for what moves the answers.
    globalThis.MutationObserver = class {
        observe() { }
    };
    globalThis.window = { addEventListener() { } };
    const root = renderTaskApprovalQueue(dock({ id: 'long', revision: 3 }));
    assert.equal(root.getAttribute('data-scroll'), 'approval-3-long', 'another revision starts at its top');
    for (const name of ['ResizeObserver', 'MutationObserver', 'window'])
        delete globalThis[name];
    const [card] = findAll(root, element => /\btask-approval-card\b/u.test(element.getAttribute('class') ?? ''));
    const foot = card.childNodes.at(-1), more = byIdIn(foot, 'more-of-task-approval');
    const goes = () => [!more.hidden, foot.names.has('has-room'), foot.names.has('has-more')];
    assert.equal(foot.getAttribute('class'), 'task-approval-foot');
    assert.deepEqual(named(foot, 'Deny').length, 1);
    assert.deepEqual(observed.map(([node]) => node), [root, card]);
    const [, look] = observed[0];
    Object.assign(root, { scrollHeight: 500, clientHeight: 300, scrollTop: 0, scrollTo: ({ top }) => { root.scrollTop = top; } });
    const [actions] = findAll(foot, element => element.getAttribute('class') === 'task-approval-actions');
    actions.offsetHeight = 60;
    more.offsetHeight = 30;
    // With the room around them: what's among the words was left 2 px behind it, counted without.
    foot.offsetHeight = 100;
    Object.assign(root, { offsetWidth: 552, clientWidth: 542 });
    const over = {};
    root.style.setProperty = (name, value) => { over[name] = value; };
    look();
    assert.deepEqual([goes(), root.names.has('is-tight'), over], [[true, true, true], false, { '--approval-over': '100px', '--approval-bar': '10px' }]);
    more.focus();
    press(more);
    assert.equal(root.scrollTop, 168, 'as much as can be seen above the answers, but a line');
    root.scrollTop = 200;
    root.listeners.get('scroll')();
    assert.deepEqual(goes(), [true, true, false], 'at the end its room is kept, so nothing comes where it stood');
    assert.equal(document.activeElement, card, 'the keyboard isn\'t left on what\'s gone');
    // With under 80 px left for the words, the answers come after them.
    for (const [clientHeight, isTight] of [[172, false], [171, true]]) {
        root.scrollTop = 0;
        root.listeners.get('scroll')();
        root.clientHeight = clientHeight;
        look();
        assert.equal(root.names.has('is-tight'), isTight, String(clientHeight));
    }
    assert.equal(over['--approval-over'], '30px');
    // The answers are 400 down. It goes on to right above them, and then past them: one never stops where it stands itself.
    boxOf = element => ({ left: 0, right: 0, bottom: 0, top: element === actions ? 400 - root.scrollTop : 0 });
    const stops = [];
    for (let presses = 0; presses < 4; presses++) {
        press(more);
        stops.push(root.scrollTop);
    }
    assert.deepEqual(stops, [109, 218, 229, 329]);
    // What Tab went to among the words, but behind what's over them, comes out from there. The answers don't.
    boxOf = element => ({ left: 0, right: 0, top: 0, bottom: element === root ? 171 : 150 });
    const tabTo = (target, key = 'Tab') => { root.scrollTop = 0; root.listeners.get('keyup')({ key, target }); return root.scrollTop; };
    assert.deepEqual([tabTo(byIdIn(card, 'approval-scope-long')), tabTo(byIdIn(card, 'approval-scope-long'), 'a'), tabTo(actions), tabTo(card)], [17, 0, 0, 0]);
    boxOf = () => ({ left: 0, top: 0, right: 0, bottom: 0 });
    // All of it in sight, there's nothing to give way to.
    Object.assign(root, { scrollHeight: 171, scrollTop: 0 });
    look();
    assert.deepEqual([goes(), root.names.has('is-tight')], [[false, false, false], false]);
    const css = readFileSync(new URL('../../src/styles/approvals.css', import.meta.url), 'utf8');
    assert.match(css, /\.task-approval-foot \{[^}]*position: sticky; bottom: 1px;[^}]*margin: 0 [^;]* calc\(-1 \* var\(--approval-pad\)\) [^;]*; padding: 0 [^;]* var\(--approval-pad\) /u, 'as far from the dock\'s end whether the card fits or not');
    assert.doesNotMatch(css, /\.has-(?:room|more) \{[^}]*(?:margin|padding)/u);
    assert.match(css, /\.task-approval-foot:not\(\.has-more\) > \.task-approval-more \{ visibility: hidden; \}/u);
    assert.match(css, /\.is-tight \.task-approval-card::after \{ content: ''; display: block; height: calc\(32px/u);
    assert.match(css, /\.composer-area:has\(> \.task-approval-dock\) \{[^}]*flex-shrink: 1; min-height: 0;/u);
});
test('an approval read to its end stays there as its room changes, and one left elsewhere stays where it was (#1424)', () => {
    let look = () => undefined;
    globalThis.ResizeObserver = class {
        constructor(run) { look = run; }
        observe() { }
    };
    globalThis.MutationObserver = class {
        observe() { }
    };
    globalThis.window = { addEventListener() { } };
    const drawn = (at) => {
        const root = renderTaskApprovalQueue(dock({ id: 'long', revision: 3 }));
        const [card] = findAll(root, element => /\btask-approval-card\b/u.test(element.getAttribute('class') ?? ''));
        const foot = card.childNodes.at(-1), [actions] = findAll(foot, element => element.getAttribute('class') === 'task-approval-actions');
        actions.offsetHeight = 60;
        root.style.setProperty = () => undefined;
        // With the answers under the words it's longer, and it goes no further than its end, as in a browser.
        let top = 0;
        const reach = to => Math.max(0, Math.min(to, root.scrollHeight - root.clientHeight));
        root.opened = 0;
        Object.defineProperties(root, { scrollHeight: { get: () => (root.names.has('is-tight') ? 515 : 466) + root.opened }, scrollTop: { get: () => top = reach(top), set: to => { top = reach(to); } } });
        root.clientHeight = 300;
        root.scrollTop = at;
        return { root, foot };
    };
    const { root, foot } = drawn(999);
    assert.equal(root.getAttribute('data-keeps-end'), '');
    look();
    assert.equal(root.scrollTop, 166);
    // The agent stops, and there's less room: the answers go under the words in the same go.
    root.clientHeight = 120;
    look();
    assert.deepEqual([root.names.has('is-tight'), root.scrollTop, foot.names.has('has-more')], [true, 395, false]);
    root.clientHeight = 300;
    look();
    assert.equal(root.scrollTop, 166);
    // The browser may scroll it by itself as the room changes, before it's looked at.
    root.clientHeight = 250;
    root.listeners.get('scroll')();
    assert.equal(root.scrollTop, 216);
    // Drawn anew before it's looked at, it's still one that was left at its end; and in the same room, it's as it stands.
    root.clientHeight = 200;
    assert.deepEqual([wasLeftAtEnd(root), isAtEnd(root)], [true, false]);
    assert.equal(wasLeftAtEnd(root), false);
    root.scrollTop = 999;
    look();
    root.clientHeight = 300;
    look();
    assert.equal(root.scrollTop, 166);
    // The owner goes back up: it's left there from then on.
    root.scrollTop = 60;
    root.listeners.get('scroll')();
    root.clientHeight = 120;
    look();
    assert.deepEqual([root.scrollTop, foot.names.has('has-more')], [60, true]);
    const middle = drawn(60).root;
    look();
    middle.clientHeight = 120;
    look();
    assert.equal(middle.scrollTop, 60);
    // One that was all in sight was never taken to its end: with less room it's read from its top.
    const whole = drawn(0).root;
    whole.clientHeight = 500;
    look();
    whole.clientHeight = 300;
    look();
    assert.equal(whole.scrollTop, 0);
    // Opened at its end, by whatever hand or key, it's longer in the same room: it stays where it was pressed, and so from then on.
    const opened = drawn(999).root;
    look();
    opened.opened = 60;
    look();
    assert.equal(opened.scrollTop, 166);
    opened.clientHeight = 120;
    look();
    assert.equal(opened.scrollTop, 166);
    // Read on to its end, it's kept there again.
    opened.scrollTop = 999;
    opened.listeners.get('scroll')();
    opened.clientHeight = 300;
    look();
    assert.equal(opened.scrollTop, 226);
    // Opened in the room there is by now, whatever there was at first.
    opened.clientHeight = 120;
    look();
    assert.equal(opened.scrollTop, 455);
    opened.opened = 120;
    look();
    assert.equal(opened.scrollTop, 455);
    for (const name of ['ResizeObserver', 'MutationObserver', 'window'])
        delete globalThis[name];
});
/** The chat's dock over requests that come and go, by a clock of the test's. Its answers stand side by side at `top`, the arrows 50 under them. */
function queue(t) {
    let now = 1000;
    page = null;
    boxOf = element => {
        const row = page === null ? undefined : findAll(page, each => each.dataset.answers !== undefined && each.children.includes(element))[0];
        const left = 100 * (row?.children.indexOf(element) ?? 0), top = at.top + (row?.dataset.answers === 'approval arrows' ? 50 : 0);
        return { left, top, right: left + 90, bottom: top + 40 };
    };
    t.after(() => { page = null; boxOf = () => ({ left: 0, top: 0, right: 0, bottom: 0 }); });
    t.mock.method(performance, 'now', () => now);
    const asked = [], answers = [];
    const ctx = context(READY, { approvals: { pending: () => asked, requests: asked, notices: () => [], state: () => undefined, respond: (request, decision, keep) => { answers.push([request.id, request.revision, decision, keep]); return Promise.resolve(); } } });
    ctx.ui.contextOpen = false;
    const at = { ctx, asked, answers, root: null, top: 200 };
    at.wait = time => { now += time; };
    // Twice: a draw looks where what it replaces stands, as the frame after one does on the page.
    at.draw = () => { page = renderTaskApprovalQueue(ctx); at.root = page = renderTaskApprovalQueue(ctx); return at.root; };
    at.ask = (id, more = {}) => {
        const request = { id, revision: 1, chatId: 'main', title: id, description: '', resource: '', detail: '', scopes: ['once'], status: 'pending', fields: [], ...more }, place = asked.findIndex(other => other.id === id);
        if (place === -1)
            asked.unshift(request);
        else
            asked[place] = request;
        at.draw();
    };
    at.card = () => findAll(at.root, element => element.getAttribute('data-task-approval') !== null)[0]?.getAttribute('data-task-approval');
    /** A click in the middle of a button, or what `event` says, as the page gives it: to what's around it first. */
    at.press = (button, event = {}) => {
        const [row] = findAll(at.root, element => element.dataset.answers !== undefined && element.contains(button)), { left, top } = boxOf(button);
        let isStopped = false;
        row.listeners.get('click')({ target: button, detail: 1, clientX: left + 45, clientY: top + 20, timeStamp: now, preventDefault() { }, stopPropagation() { isStopped = true; }, ...event });
        if (!isStopped)
            press(button);
    };
    at.answer = (label, event) => at.press(named(at.root, label)[0], event);
    return at;
}
test('the request on the screen stays until it\'s answered or the owner goes to another; one that comes only changes the count', t => {
    const at = queue(t);
    at.ask('a');
    at.ask('b');
    assert.equal(at.card(), 'a');
    assert.match(text(at.root), /2 of 2 requests/u);
    at.ask('c');
    assert.equal(at.card(), 'a');
    // Its arrows come where the answers were: a press meant for those goes nowhere. Then they're used as fast as the owner likes.
    const turn = id => {
        at.press(buttons(at.root).find(button => button.id === id));
        at.draw();
    };
    at.wait(499);
    turn('previous-task-approval');
    assert.equal(at.card(), 'a');
    at.wait(1);
    turn('next-task-approval');
    assert.equal(at.card(), 'c');
    turn('next-task-approval');
    assert.equal(at.card(), 'b');
    // The arrows are under the answers, in the part that stays: no answer comes to where one was.
    const [foot] = findAll(at.root, element => element.getAttribute('class') === 'task-approval-foot');
    assert.deepEqual(foot.children.slice(-2).map(part => part.dataset.answers), ['approval 1 b', 'approval arrows']);
    at.ask('d');
    assert.equal(at.card(), 'b');
    // It goes, answered or run out: the newest takes its place, and stays.
    at.asked.splice(at.asked.findIndex(({ id }) => id === 'b'), 1);
    at.draw();
    assert.equal(at.card(), 'd');
    at.ask('e');
    assert.equal(at.card(), 'd');
    // From the history the owner goes to the one they press.
    at.ctx.navigate = () => at.draw();
    press(named(taskApprovalRecord(at.ctx, at.asked.find(({ id }) => id === 'a')), 'Review in chat')[0]);
    assert.equal(at.card(), 'a');
});
test('for half a second a press on a card that came, changed or moved is no answer to it', t => {
    const at = queue(t);
    at.ask('a');
    at.answer('Allow once');
    at.wait(499);
    at.answer('Allow once');
    assert.deepEqual(at.answers, [], 'the first of all too');
    at.wait(1);
    at.answer('Allow once');
    assert.deepEqual(at.answers.splice(0), [['a', 1, 'once', undefined]]);
    // Another comes, and the answers move up over the line that counts them.
    at.top = 150;
    at.ask('b');
    at.answer('Deny');
    at.wait(499);
    at.draw();
    at.answer('Deny');
    assert.deepEqual(at.answers, []);
    // By the keyboard it's meant for the card, wherever that stands.
    at.answer('Deny', { detail: 0, clientX: 0, clientY: 0 });
    assert.deepEqual(at.answers.splice(0), [['a', 1, 'deny', undefined]]);
    at.wait(1);
    at.answer('Deny');
    assert.deepEqual(at.answers.splice(0), [['a', 1, 'deny', undefined]]);
    // One that comes and moves nothing takes no press meant for this one.
    at.ask('c');
    at.asked.shift();
    at.answer('Deny');
    assert.deepEqual(at.answers.splice(0), [['a', 1, 'deny', undefined]]);
    // The same half second for one that goes, one that changes, and one that comes after the last went.
    at.asked.splice(1, 1);
    at.draw();
    assert.equal(at.card(), 'b');
    at.answer('Allow once');
    at.wait(500);
    at.ask('b', { revision: 2 });
    at.answer('Allow once');
    at.wait(500);
    at.asked.length = 0;
    assert.equal(at.draw(), null);
    at.wait(400);
    at.draw();
    at.ask('c');
    at.answer('Allow once');
    assert.deepEqual(at.answers, []);
    // By when the press was made, not when it's heard of.
    at.wait(600);
    at.answer('Allow once', { timeStamp: 100 });
    assert.deepEqual(at.answers, []);
    at.asked.length = 0;
    at.draw();
    at.wait(5000);
    at.ask('d');
    at.answer('Allow once');
    at.answer('Allow once', { detail: 0 });
    assert.deepEqual(at.answers, []);
    // The buttons aren't drawn off meanwhile, so nothing blinks and the keyboard stays.
    at.ask('d', { revision: 2 });
    assert.equal(named(at.root, 'Allow once')[0].getAttribute('disabled'), null);
});
test('an answer that was taken gives the keyboard to the message box, on a phone to the page, and never takes it from where it is', async (t) => {
    const main = new FakeElement('main'), box = new TextArea('textarea'), other = new FakeElement('button');
    byId.set('main', main).set('message-input', box);
    const after = async (touch, held) => {
        const at = queue(t);
        isTouch = touch;
        at.ask('a');
        document.activeElement = held;
        at.wait(500);
        at.answer('Allow once');
        await flush();
        t.mock.restoreAll();
        return document.activeElement;
    };
    assert.equal(await after(false, null), box);
    assert.equal(await after(true, null), main, 'a phone\'s keyboard stays down');
    assert.equal(await after(true, other), other);
    isTouch = false;
    byId.clear();
});
test('what goes out of sight with the keyboard on it gives it to the first that\'s there of those it names', () => {
    const jump = new FakeElement('button'), last = new FakeElement('div'), main = new FakeElement('main');
    jump.dataset.focusNext = 'last-message main';
    byId.set('main', main);
    document.activeElement = null;
    handKeyboardOn(jump);
    assert.equal(document.activeElement, null, 'nothing, when it hasn\'t got it');
    jump.focus();
    handKeyboardOn(jump);
    assert.equal(document.activeElement, main);
    byId.set('last-message', last);
    jump.focus();
    handKeyboardOn(jump);
    assert.equal(document.activeElement, last);
    byId.clear();
});
test('a key held down gives no answer after its first', t => {
    const at = queue(t);
    at.ask('a');
    const [actions] = findAll(at.root, element => element.getAttribute('class') === 'task-approval-actions');
    const isDropped = (key, repeat) => { let dropped = false; actions.listeners.get('keydown')({ key, repeat, preventDefault() { dropped = true; } }); return dropped; };
    assert.deepEqual([isDropped('Enter', false), isDropped('Enter', true), isDropped(' ', true), isDropped('Tab', true)], [false, true, true, false]);
});
test('a memory that comes to a card that waits is kept only if the owner ticks it, and the rest stay as they were', t => {
    const at = queue(t), boxes = () => findAll(at.root, element => element.getAttribute('type') === 'checkbox');
    /** A revision with `these`, each as its name, or as its name and how it got there. */
    const ask = (revision, ...these) => at.ask('a', { revision, items: these.map(([value]) => [{ label: 'Memory', value, source: 'agent' }]), origins: these.map(([id, arrived = 'first']) => ({ id, arrived })) });
    const kept = () => boxes().map(box => box.getAttribute('checked') !== null);
    const says = () => findAll(at.root, element => element.tagName === 'li').map(item => findAll(item, element => element.getAttribute('class') === 'task-approval-added').map(text).join());
    const tick = (place, on) => { const box = boxes()[place]; box.checked = on; box.listeners.get('change')(); at.draw(); };
    const NEW = 'New on this card. Tick it to keep it.', LATE = 'This card changed before it got to this page. Tick it to keep it.';
    ask(1, ['one'], ['two'], ['three']);
    assert.deepEqual([kept(), says()], [[true, true, true], ['', '', '']]);
    tick(0, false);
    // One comes first, one goes, and one that's unticked stays that.
    ask(2, ['new', 'later'], ['one'], ['three']);
    assert.deepEqual([kept(), says()], [[false, false, true], [NEW, '', '']]);
    at.wait(500);
    at.answer('Keep 1');
    assert.deepEqual(at.answers.splice(0), [['a', 2, 'once', [2]]]);
    // What the owner ticked stays ticked, wherever it is on the next.
    tick(0, true);
    ask(3, ['one'], ['newer', 'later'], ['three'], ['new', 'later']);
    assert.deepEqual([kept(), says()], [[false, false, true, true], ['', NEW, '', NEW]]);
    // One of which nothing's known from before starts with none, says why, and has no yes until one is ticked.
    at.asked.length = 0;
    at.ask('z', { revision: 4, items: [[{ label: 'Memory', value: 'x', source: 'agent' }]], origins: [{ id: '4-0', arrived: 'unknown' }] });
    assert.deepEqual([kept(), says()], [[false], [LATE]]);
    assert.notEqual(named(at.root, 'Keep 0')[0].getAttribute('disabled'), null);
    // The demo's says nothing of where its come from: they were all there.
    at.asked.length = 0;
    at.ask('y', { items: [[{ label: 'Memory', value: 'x', source: 'agent' }]] });
    assert.deepEqual([kept(), says()], [[true], ['']]);
});
test('wherever the agent asks for a yes, a press on what was there a moment ago isn\'t one', () => {
    let changed = null;
    const quote = { id: 'q1', revision: 2, taskId: 't1', total: 9, subtotal: 9, tax: 0, fees: 0, shippingCost: 0, items: [], state: 'proposed' }, demo = { mode: 'scripted' }, waiting = { ...TASK, challenge: 'waiting', attemptsRemaining: 1 };
    const inDock = () => {
        const body = new FakeElement('div');
        openBrowserSession(context(READY, { adapter: { subscribe: listener => { changed = listener; return () => { }; } }, dock: { open: (title, content) => { body.append(content); return { element: { querySelector: () => null, append() { }, addEventListener() { } }, close() { } }; } } }, { ...demo, browserTasks: [waiting] }), 't1');
        return body;
    };
    const entry = { id: 'r1', state: 'waiting', change: 'Has a cat', date: '', kind: 'Memory', why: '', fields: [], candidates: [] }, asked = [];
    const waits = (id, actions) => ({ attention: { items: () => [{ id, title: 'Water the plants', detail: '', when: '', result: null, actions }], listed: () => 'read' } });
    const notice = { id: 'n1', chatId: 'main', title: 'Read a page', detail: 'It’s closed.' };
    const answers = [
        ['Dismiss', renderSchedule(context(READY, waits('parked:a', ['dismiss'])))],
        ['Run again', renderSchedule(context(READY, waits('held:a', ['retry', 'resolve'])))],
        ['Mark resolved', renderContextSchedules(context(READY, waits('held:a', ['retry', 'resolve'])))],
        ['Dismiss', renderTaskApprovalQueue(context(READY, { approvals: { pending: () => [], notices: () => [notice], state: () => null } }))],
        ['Approve $9.00', purchaseCard(context(READY, {}, demo), quote)],
        ['Decline', purchaseCard(context(READY, {}, demo), quote)],
        ['Submit sample order once', purchaseCard(context(READY, {}, demo), { ...quote, state: 'approved' })],
        ['Allow this challenge', renderBrowser(context(READY, {}, { ...demo, browserTasks: [waiting] }))],
        ['Allow this challenge once', inDock()],
        ['Allow challenge once', domainApprovalNotice(context(READY, {}, { ...demo, messages: [{ kind: 'browser', taskId: 't1', chatId: 'main' }], browserTasks: [waiting] }))],
        ['Approve', renderMemory(context(READY, { memoryDetails: memory('read'), review: { current: () => ({ kind: 'read', entries: [entry] }), opened() { } }, dialogs: { open() { }, confirm: (...given) => { asked.push(given); } } }))],
    ];
    for (const [label, root] of answers) {
        const button = named(root, label).at(-1), [row] = findAll(root, element => element.dataset.answers !== undefined && element.children.includes(button));
        assert.ok(row, label);
        let isStopped = false;
        row.listeners.get('click')({ target: button, detail: 0, timeStamp: performance.now(), preventDefault() { }, stopPropagation() { isStopped = true; } });
        assert.equal(isStopped, true, label);
        if (label === 'Approve')
            press(button);
    }
    // Memory's yes is the dialog's own, and so is what the agent's review opens.
    assert.equal(asked[0][3].isAnswer, true);
    const open = new DialogManager(new FakeElement('div')), shown = [];
    open.open = (title, body) => { shown.push(body); return { element: new FakeElement('dialog'), body, close() { } }; };
    open.confirm('Remember this?', '', () => { }, { label: 'Approve', isAnswer: true });
    open.confirm('Forget it?', '', () => { }, { label: 'Forget' });
    assert.deepEqual(shown.map(body => findAll(body, element => element.dataset.answers !== undefined).length), [1, 0]);
    assert.match(readFileSync('src/automation/bridge.ts', 'utf8'), /const answers = h\('div', \{ class: 'dialog-actions' \}, cancel, approve\);\n\s+onlyWhenMeant\(answers, id\);/u);
});
test('the same item on the Schedule page and in the panel beside it has its own answers in each, and one that can\'t be read has none', () => {
    const item = (id, actions) => ({ attention: { items: () => [{ id, title: 'Water the plants', detail: '', when: '', result: null, actions }] } });
    const names = ['page', 'panel'].map(where => findAll(attentionSection(context(READY, item('parked:a', ['dismiss'])), where), element => element.dataset.answers !== undefined).map(element => element.dataset.answers).join());
    assert.equal(new Set(names).size, 2, names.join(' '));
    // Held again, for another time or another reason, it's asked anew: a press meant for what was there isn't one.
    const named = more => findAll(attentionSection(context(READY, { attention: { items: () => [{ id: 'held:a', title: '', detail: 'It was cut short.', when: 'Mon 08:00', result: null, actions: ['retry'], ...more }] } }), 'page'), element => element.dataset.answers !== undefined)[0].dataset.answers;
    assert.equal(new Set([named({}), named({ when: 'Tue 08:00' }), named({ detail: 'It was stopped.' })]).size, 3);
    assert.equal(named({}), named({}));
    assert.equal(findAll(attentionSection(context(READY, item('unread:hooks', [])), 'page'), element => element.dataset.answers !== undefined).length, 0);
});
test('an answer to what waits is sent once, however often it\'s pressed and wherever, until it\'s known what came of it', async () => {
    const asked = [], told = [];
    let end;
    const attention = { items: () => ['a', 'b'].map(id => ({ id: `held:${id}`, title: '', detail: '', when: '', result: null, actions: ['retry', 'resolve'] })), act: (...of) => { asked.push(of.join(' ')); return new Promise(resolve => { end = resolve; }); } };
    const ctx = context(READY, { attention, toast: (...of) => told.push(of) });
    const drawn = where => attentionSection(ctx, where), off = root => buttons(root).map(element => element.getAttribute('aria-disabled'));
    const page = drawn('page');
    press(named(page, 'Run again')[0]);
    press(named(page, 'Run again')[0]);
    press(named(page, 'Mark resolved')[0]);
    press(named(drawn('panel'), 'Mark resolved')[0]);
    assert.deepEqual([asked, ctx.shown.drawn], [['held:a retry'], 1]);
    assert.deepEqual(off(drawn('panel')), ['true', 'true', null, null], 'the other item\'s aren\'t off');
    press(named(drawn('page'), 'Mark resolved')[1]);
    assert.deepEqual(asked, ['held:a retry', 'held:b resolve']);
    end({ ok: true, message: 'Marked resolved.' });
    await flush();
    assert.deepEqual([told, off(drawn('page'))], [[['Marked resolved.', false]], ['true', 'true', null, null]]);
    // What wasn't taken may be pressed again.
    press(named(drawn('page'), 'Run again')[1]);
    end({ ok: false, message: 'Not connected.' });
    await flush();
    assert.deepEqual([told[1], off(drawn('page'))[2], asked.length], [['Not connected.', true], null, 3]);
});
test('as an item that waits goes, the keyboard goes on to the next one\'s words, on the page and in the panel apart', () => {
    const attention = { items: () => ['a', 'b', 'c'].map(id => ({ id: `parked:${id}`, title: '', detail: '', when: '', result: null, actions: ['dismiss'] })) };
    for (const [where, prefix, last] of [['page', 'attention-', 'main'], ['panel', 'panel-attention-', 'context-tab-schedule main']]) {
        const section = attentionSection(context(READY, { attention }), where);
        const goes = named(section, 'Dismiss').map(element => element.getAttribute('data-focus-next'));
        assert.deepEqual(goes, [['b', 'c'], ['c', 'a'], ['b', 'a']].map(ids => `${ids.map(id => `${prefix}parked:${id}`).join(' ')} ${last}`));
        for (const id of ['a', 'b', 'c'])
            assert.equal(byIdIn(section, `${prefix}parked:${id}`).getAttribute('tabindex'), '-1');
    }
});
test('a list of what waits that couldn\'t be read can be asked for again, where it\'s named and there\'s a connection', async () => {
    let asked = 0;
    const roots = [];
    const attention = { items: () => [], listed: () => 'read', missing: () => ['the results kept for you'], retry: () => { asked++; return Promise.resolve(false); } };
    const ids = [renderSchedule, renderContextSchedules].map(render => {
        const root = render(context(READY, { attention }));
        const [button] = named(root, 'Try again');
        press(button);
        roots.push(root);
        assert.equal(named(render(context(LOST, { attention })), 'Try again').length, 0);
        return button.getAttribute('id');
    });
    await flush();
    assert.deepEqual([asked, new Set(ids).size], [2, 2], 'each of its own');
    for (const root of roots)
        assert.match(text(root), /Tried again at .* still couldn’t be read/u);
});
test('where Hatchling runs no scheduled work, that\'s said, not that it couldn\'t be read, and none is offered', () => {
    const off = { items: () => [], listed: () => 'failed', missing: () => [], isOff: () => true, retry: yes };
    const feed = { current: () => ({ kind: 'read', schedules: 'off', setup: null, writing: false }), retry: yes };
    const pages = { page: ctx => renderSchedule(ctx), panel: ctx => renderContextSchedules(ctx), feed: ctx => renderFeed(ctx), settings: ctx => permissionsTab(ctx, { ...NAV, detail: 'permission-scheduled' }) };
    for (const [name, render] of Object.entries(pages)) {
        for (const jobs of name === 'feed' ? [[]] : [[], [JOB]]) {
            const root = render(context(READY, { attention: off, feed }, { jobs })), words = text(root);
            assert.equal(words.split('Scheduled work isn’t turned on in Hatchling’s settings, so nothing runs at a set time.').length, 2, name);
            assert.doesNotMatch(words, /couldn’t|Loading|Reading|Nothing’s scheduled|No scheduled work|Hatchling runs these|Tell Hatchling what/u, name);
            assert.equal(/what it last read/u.test(words), jobs.length > 0, name);
            assert.equal(buttons(root).filter(element => /New schedule|Add scheduled|Schedule something|Try again/u.test(`${text(element)}${element.getAttribute('aria-label') ?? ''}`)).length, 0, name);
        }
    }
    // Without a connection, the page says that instead.
    assert.doesNotMatch(text(renderSchedule(context(LOST, { attention: off }))), /turned on/u);
    const on = context(READY, { attention: { ...off, isOff: () => false, listed: () => 'read' } });
    assert.equal(named(renderSchedule(on), 'New schedule').length, 1);
    assert.equal(named(renderContextSchedules(on), 'Add scheduled work').length, 1);
});
test('New schedule opens on what should happen, and another repeat leaves the keyboard on what chose it', () => {
    const ctx = context(READY);
    let body = null;
    const first = () => findAll(body, element => element.getAttribute('autofocus') !== null).map(element => element.id);
    ctx.dialogs.open = (title, content) => { body = content; assert.deepEqual(first(), ['field-title'], 'it\'s there as the dialog opens'); return { close() { } }; };
    globalThis.FormData = class {
        get(name) { return name === 'repeat' ? 'weekly' : ''; }
    };
    createJob(ctx);
    const repeat = byIdIn(body, 'field-repeat'), form = body.childNodes[0];
    repeat.focus();
    byId.set('field-repeat', { focus() { byIdIn(body, 'field-repeat').focus(); } });
    findAll(form, element => element.listeners.has('change') && element.contains(repeat) && element !== form)[0].listeners.get('change')();
    assert.notEqual(body.childNodes[0], form);
    assert.ok(byIdIn(body, 'field-day'), 'the form is for a day of the week now');
    assert.equal(document.activeElement, byIdIn(body, 'field-repeat'));
    byId.clear();
    delete globalThis.FormData;
});
test('what takes a control\'s place never opens a phone\'s keyboard, unless it was being typed on', () => {
    const main = new FakeElement('main'), box = new TextArea('textarea');
    byId.set('main', main).set('message-input', box);
    const go = held => {
        const root = new FakeElement('div'), next = new FakeElement('div');
        root.querySelectorAll = () => [];
        held.id = 'gone';
        held.dataset.focusNext = 'message-input main';
        root.append(held);
        document.activeElement = held;
        replacePreservingFocus(root, next);
        return document.activeElement;
    };
    assert.equal(go(new FakeElement('button')), box);
    isTouch = true;
    assert.equal(go(new FakeElement('button')), main);
    assert.equal(go(new TextArea('textarea')), box);
    isTouch = false;
    byId.clear();
});
