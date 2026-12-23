// Where a page stands without a connection, or while its list is read (#612):
// the connection's own words with a way back, words anyone can see while it's
// read, a Try again that says how it goes, and nothing said or offered that
// isn't known. And the answers to an approval, kept in sight of what they
// answer. Over a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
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
    contains(node) { return node === this || this.childNodes.some(child => child instanceof FakeElement && child.contains(node)); }
    querySelectorAll() { return []; }
    focus() { document.activeElement = this; }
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
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: id => byId.get(id) ?? null, querySelectorAll: () => [], activeElement: null, body: null };
const { replacePreservingFocus } = await import('../../dist/app/components/dom.js');
const { listFailed, listUnread, loadingEnded } = await import('../../dist/app/components/content-state.js');
const { renderFeed } = await import('../../dist/app/features/feed/feed.js');
const { renderIdeas } = await import('../../dist/app/features/ideas/ideas.js');
const { renderGoals } = await import('../../dist/app/features/goals/goals.js');
const { renderMemory } = await import('../../dist/app/features/memory/memory.js');
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { renderContextSchedules } = await import('../../dist/app/features/context/schedules.js');
const { renderHistory } = await import('../../dist/app/features/context/panel.js');
const { renderBrowser } = await import('../../dist/app/features/browser/browser.js');
const { openBrowserSession } = await import('../../dist/app/features/browser/session.js');
const { renderLibrary } = await import('../../dist/app/features/library/library.js');
const { skillsTab } = await import('../../dist/app/features/settings/skills.js');
const { permissionsTab } = await import('../../dist/app/features/settings/permissions.js');
const { renderTaskApprovalQueue } = await import('../../dist/app/features/approvals/surfaces.js');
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
const files = kind => ({ current: () => kind === 'failed' ? { kind, detail: 'It said no.' } : { kind }, retry: yes, refresh: yes, clearChosen() { }, downloadProgress: () => null, chosen: () => new Set() });
const memory = listed => ({ mode: () => 'automatic', listed: () => listed, loop: () => ({ kind: 'unread' }), usage: () => ({ kind: 'unread' }), forgotten: () => ({ kind: 'unread' }), of: () => undefined, retry: yes });
/** Every page with a list of its own, the list as `listed`. */
const PAGES = {
    goals: (connection, listed) => renderGoals(context(connection, { goals: { listed: () => listed, opened: yes } })),
    ideas: (connection, listed) => renderIdeas(context(connection, { ideas: { current: () => ({ kind: listed, detail: '' }), opened: yes } })),
    feed: (connection, listed) => renderFeed(context(connection, { feed: { current: () => ({ kind: listed, detail: '' }), retry: yes } })),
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
    // A drop ends the wait: once back it starts anew.
    renderGoals(context(LOST, { goals: { listed: () => 'unread', opened: yes } }));
    assert.equal(text(said(20000)), 'Loading your goals…');
});
test('Try again says that it\'s trying, starts nothing a second time, and says when it failed again', async () => {
    let asked = 0, end = null;
    const again = () => { asked++; return new Promise((resolve, reject) => { end = { resolve, reject }; }); };
    const draw = () => listFailed('test list', 'It said no.', again);
    const state = root => { const [button] = buttons(root); return [text(button), button.getAttribute('aria-disabled'), button.getAttribute('disabled')]; };
    let page = draw();
    assert.deepEqual(state(page), ['Try again', 'false', null]);
    assert.doesNotMatch(text(page), /Tried again/u);
    press(buttons(page)[0]);
    // It keeps the keyboard, so it's off by what it says and does.
    assert.deepEqual(state(page), ['Trying…', 'true', null]);
    press(buttons(page)[0]);
    // Drawn again meanwhile it's the same one, still trying.
    page = draw();
    assert.deepEqual(state(page), ['Trying…', 'true', null]);
    press(buttons(page)[0]);
    assert.equal(asked, 1);
    end.resolve(false);
    await flush();
    assert.deepEqual(state(page), ['Try again', 'false', null]);
    assert.match(text(page), /Tried again at .+, and it still couldn’t be read\./u);
    page = draw();
    assert.match(text(page), /still couldn’t be read/u, 'and through a redraw');
    press(buttons(page)[0]);
    assert.doesNotMatch(text(page), /still couldn’t/u, 'not while it tries');
    end.reject(new Error('lost'));
    await flush();
    assert.match(text(page), /still couldn’t be read/u);
    press(buttons(page)[0]);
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
    const controller = readFileSync(new URL('../../src/app/controller.ts', import.meta.url), 'utf8');
    assert.equal(controller.match(/leaveLibrary\(this\.ui, /gu).length, 2, 'by a link here, and by the address');
    assert.match(controller, /library: this\.ui\.libraryFilter/u, 'each of its pages starts at its top');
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
    const root = renderTaskApprovalQueue(dock());
    delete globalThis.ResizeObserver;
    const [card] = findAll(root, element => /\btask-approval-card\b/u.test(element.getAttribute('class') ?? ''));
    const foot = card.childNodes.at(-1), more = byIdIn(foot, 'more-of-task-approval');
    assert.equal(foot.getAttribute('class'), 'task-approval-foot');
    assert.deepEqual(named(foot, 'Deny').length, 1);
    assert.deepEqual(observed.map(([node]) => node), [root, card]);
    const [, look] = observed[0];
    Object.assign(root, { scrollHeight: 500, clientHeight: 300, scrollTop: 0, scrollBy: ({ top }) => { root.scrollTop += top; } });
    foot.offsetHeight = 90;
    look();
    assert.deepEqual([more.hidden, foot.names.has('has-more'), root.style.scrollPaddingBottom], [false, true, '90px']);
    more.focus();
    press(more);
    assert.equal(root.scrollTop, 186, 'as much as can be seen above the answers');
    root.scrollTop = 200;
    root.listeners.get('scroll')();
    assert.deepEqual([more.hidden, foot.names.has('has-more')], [true, false]);
    assert.equal(document.activeElement, card, 'the keyboard isn\'t left on what\'s gone');
    const css = readFileSync(new URL('../../src/styles/approvals.css', import.meta.url), 'utf8');
    assert.match(css, /\.task-approval-foot \{[^}]*position: sticky; bottom: 0;/u);
    assert.match(css, /\.composer-area:has\(> \.task-approval-dock\) \{[^}]*flex-shrink: 1; min-height: 0;/u);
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
