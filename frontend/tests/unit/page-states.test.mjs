// What a page connected to Hatchling says before its list is read, when it
// can't be, and when there's nothing in it (#612): never one for another, and
// each with something to do next. Over a minimal DOM.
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
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { renderFeed } = await import('../../dist/app/features/feed/feed.js');
const { renderIdeas } = await import('../../dist/app/features/ideas/ideas.js');
const { renderGoals } = await import('../../dist/app/features/goals/goals.js');
const { renderSchedule } = await import('../../dist/app/features/schedule/schedule.js');
const { historyPlaceholder } = await import('../../dist/app/features/chat/reliability-ui.js');
const { renderContextSchedules, openJobDetail } = await import('../../dist/app/features/context/schedules.js');
const { renderBrowser } = await import('../../dist/app/features/browser/browser.js');
const { renderHistory } = await import('../../dist/app/features/context/panel.js');
const { connectorsTab, walletTab } = await import('../../dist/app/features/settings/connections.js');
const { skillsTab } = await import('../../dist/app/features/settings/skills.js');
const { liveMemoryMode } = await import('../../dist/app/features/settings/general.js');
const { setupNotice } = await import('../../dist/app/features/setup/setup.js');
const { permissionsTab } = await import('../../dist/app/features/settings/permissions.js');
/** A fresh install's setup: its model chosen, its vault opened by nothing the owner holds. */
const SETUP = { tier: 'file', keys: 0, codes: 0, codesUnconfirmed: false, lastBackup: null };
const MODEL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false };
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
const named = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
const headings = node => findAll(node, element => element.tagName === 'h2').map(text);
const loading = node => findAll(node, element => element.getAttribute('aria-busy') === 'true' || /skeleton/u.test(element.getAttribute('class') ?? '')).length > 0;
const flush = () => new Promise(resolve => setImmediate(resolve));
/** An app's context connected to Hatchling, with nothing in it but what `parts` gives. */
function context(parts = {}, state = {}, ui = {}) {
    const went = [], shown = [];
    return {
        went, shown,
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', goals: [], jobs: [], ideas: [], posts: [], browserTasks: [], connectors: [], providers: [], skills: [], permissions: [], websitePermissions: [], signedInSites: [], artifacts: [], settings: {}, ...state },
        ui: { goalFilter: 'active', goalExamples: false, scheduleFilter: 'all', ideaFilter: 'suggested', ideaExamples: false, feedPromptOpen: false, libraryLayout: 'grid', ...ui },
        contentLoading: { read: () => ({ phase: 'ready', visible: false }) },
        dialogs: { open: (title, body) => { const ref = { title, body, close() { } }; shown.push(ref); return ref; }, confirm() { } },
        navigate: (...to) => went.push(to),
        render() { }, toast() { },
        ...parts,
    };
}
const GOAL = { id: 'g1', title: 'Read more', description: 'Twelve books', pulse: 'Twelve books', kind: 'user', status: 'active', sampleOnly: false, history: [], links: [], automations: [] };
const JOB = { id: 'sch-1', title: 'Stretch', kind: 'time', schedule: 'Every day at 08:00', recurring: true, limit: 'May post in this chat', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'Wed 08:00' };
/** Each page with a list of its own: how it's drawn from what its list is, and how the list is asked for again. */
const PAGES = {
    feed: (listed, asked) => renderFeed(context({ feed: { current: () => listed === 'failed' ? { kind: 'failed', detail: 'It said no.' } : { kind: 'unread' }, retry: () => { asked.push('feed'); return Promise.resolve(true); } } })),
    ideas: (listed, asked) => renderIdeas(context({ ideas: { current: () => listed === 'failed' ? { kind: 'failed', detail: 'It said no.' } : { kind: 'unread' }, opened: () => { asked.push('ideas'); return Promise.resolve(); } } })),
    goals: (listed, asked) => renderGoals(context({ goals: { listed: () => listed, opened: () => { asked.push('goals'); return Promise.resolve(); } } })),
    schedules: (listed, asked) => renderSchedule(context({ attention: { items: () => [], listed: () => listed, retry: () => { asked.push('schedules'); return Promise.resolve(true); } } })),
};
test('a chat with nothing in it is called empty only once its messages were read', () => {
    const says = standing => historyPlaceholder(context({ delivery: { connection: { kind: 'ready', detail: '' }, standing: () => standing } }, {}, { chatId: 'main' }));
    assert.match(text(says('read')), /A little space for a new thought/u);
    for (const [standing, words] of [['loading', /Loading your conversation/u], ['away', /Your messages aren’t here yet.*once Hatchling’s connected/u], ['failed', /This conversation couldn’t load/u]]) {
        assert.match(text(says(standing)), words);
        assert.doesNotMatch(text(says(standing)), /new thought/u);
    }
    assert.deepEqual(['read', 'loading', 'away', 'failed'].map(standing => loading(says(standing))), [false, true, false, false], 'nothing looks to be loading without a connection');
    assert.deepEqual(['away', 'failed'].map(standing => named(says(standing), 'Retry loading chat') !== undefined), [false, true]);
});
test('what asks for ideas stands as far from the first as they do from each other', () => {
    const css = readFileSync(new URL('../../src/styles/surfaces.css', import.meta.url), 'utf8');
    const between = /^\.ideas-page \.idea-row \{[^}]*margin: 0 0 (\d+px);/mu.exec(css)?.[1];
    assert.equal(/^\.ideas-page > \.action-row \{ margin-bottom: (\d+px); \}/mu.exec(css)?.[1], between);
});
test('a list that isn\'t read yet, or couldn\'t be, is never said to be empty, and one that couldn\'t be can be asked for again', async () => {
    for (const [name, page] of Object.entries(PAGES)) {
        const asked = [];
        const unread = page('unread', asked);
        assert.ok(loading(unread), `${name}: placeholder rows`);
        assert.match(text(unread), new RegExp(`Loading your ${name}…`, 'u'), `${name}: in words anyone can see`);
        assert.doesNotMatch(text(unread), /No goals|Nothing’s scheduled|No ideas|No digest/u, name);
        const failed = page('failed', asked);
        assert.match(text(failed), new RegExp(`Your ${name} couldn’t load`, 'u'), name);
        assert.doesNotMatch(text(failed), /No goals|Nothing’s scheduled|No ideas|No digest/u, name);
        const again = named(failed, 'Try again');
        assert.equal(again.getAttribute('data-focus-next'), 'main', `${name}: the keyboard goes on when it's read`);
        assert.deepEqual(asked, []);
        again.listeners.get('click')();
        assert.deepEqual(asked, [name]);
        await flush();
    }
});
test('goals and schedules last read stay in sight when the list can\'t be read again', () => {
    const goals = renderGoals(context({ goals: { listed: () => 'failed', opened() { } } }, { goals: [GOAL] }));
    assert.match(text(goals), /couldn’t load.*the goals it last read.*Read more/u);
    const schedules = renderSchedule(context({ attention: { items: () => [], listed: () => 'failed' } }, { jobs: [JOB] }));
    assert.match(text(schedules), /couldn’t load.*the ones it last read.*Stretch/u);
});
test('goals that are read say what to do first, and which are only closed; an install that keeps none says so, with no way to make one', () => {
    const page = (listed, state = {}, ui = {}) => renderGoals(context({ goals: { listed: () => listed, opened() { } } }, state, ui));
    assert.match(text(page('read')), /No goals yet\.Set one below/u);
    assert.match(text(page('read', { goals: [{ ...GOAL, status: 'closed' }] })), /No open goals\./u);
    assert.match(text(page('read', {}, { goalFilter: 'closed' })), /No closed goals yet\./u);
    assert.doesNotMatch(text(page('failed', {}, { goalFilter: 'closed' })), /No closed goals/u);
    assert.match(text(page('off')), /keeps no goals on this install/u);
    assert.equal(named(page('off'), 'New goal'), undefined);
    assert.ok(named(page('read'), 'New goal'));
});
test('nothing scheduled says what could be, and starts one; a filter with nothing in it says only that', () => {
    const attention = { items: () => [], listed: () => 'read' };
    const empty = context({ attention });
    const first = findAll(renderSchedule(empty), element => element.getAttribute('id') === 'schedule-first');
    assert.equal(first.length, 1);
    assert.match(text(renderSchedule(context({ attention }, {}, { scheduleFilter: 'hook' }))), /No scheduled work in this view\./u);
    // On the panel's tab too.
    assert.match(text(renderContextSchedules(context({ attention: { items: () => [], listed: () => 'unread' } }))), /Reading your schedules…/u);
    assert.match(text(renderContextSchedules(context({ attention: { items: () => [], listed: () => 'failed' } }))), /couldn’t read your schedules just now/u);
    assert.doesNotMatch(text(renderContextSchedules(context({ attention: { items: () => [], listed: () => 'failed' } }))), /No scheduled work/u);
});
test('a schedule\'s last run is shown only where it\'s known, and how it stands is said in words', () => {
    const attention = { items: () => [] };
    const page = job => text(renderSchedule(context({ attention }, { jobs: [{ ...JOB, ...job }] })));
    assert.doesNotMatch(page({}), /Last run|—/u);
    assert.match(page({ lastRun: 'A run was cut short' }), /Last runA run was cut short/u);
    for (const [health, words] of [['ok', 'Scheduled'], ['errored', 'Needs attention'], ['disabled', 'Paused']])
        assert.deepEqual(findAll(renderSchedule(context({ attention }, { jobs: [{ ...JOB, health }] })), element => /\bpill\b/u.test(element.getAttribute('class') ?? '')).map(text), [words]);
    const ctx = context({ attention }, { jobs: [JOB] });
    openJobDetail(ctx, 'sch-1');
    assert.doesNotMatch(text(ctx.shown[0].body), /Last run/u);
});
test('the Browser page says what it\'s for when nothing is browsing, and puts no heading over nothing', () => {
    const idle = context();
    const page = renderBrowser(idle);
    assert.match(text(page), /isn’t browsing right now\.When a job needs a website, you can watch it here/u);
    named(page, 'Go to the chat').listeners.get('click')();
    assert.deepEqual(idle.went, [['chat', 'main']]);
    const task = { id: 't1', title: 'Compare prices', step: 'Reading', site: 'shop.example', state: 'running', controller: 'agent', statusTitle: '', constraints: [], granted: [], attemptsRemaining: 0, credentialReference: null, challenge: 'none', continuedFrom: null, blocker: '', lastConfirmedState: '' };
    const one = renderBrowser(context({}, { browserTasks: [task], purchases: [] }));
    assert.deepEqual(headings(one).filter(words => /boundaries|grants|tasks|queue/iu.test(words)), []);
    assert.match(text(one), /Working/u);
    assert.doesNotMatch(text(one), /running/u);
    const two = renderBrowser(context({}, { browserTasks: [task, { ...task, id: 't2', state: 'queued' }], purchases: [] }));
    assert.ok(headings(two).includes('Browser tasks'));
    assert.match(text(two), /Waiting its turn/u);
});
test('the Activity tab says what will show there, and shows no markup marks', () => {
    const history = threads => renderHistory(context({ approvals: { pending: () => [], requests: [] } }, { threads, purchases: [], publications: [], devices: [], publicationRequests: [] }));
    assert.match(text(history([])), /Nothing yet\. What the agent does shows here/u);
    const thread = { id: 'r1', name: 'Seeds', subtitle: 'Order the **peas** and `spinach`', state: 'done', time: '09:00' };
    const row = history([thread]);
    assert.match(text(row), /Order the peas and spinach/u);
    assert.doesNotMatch(text(row), /\*\*|`|Nothing yet/u);
    // Live, one that was interrupted is said to be as its title says: nothing goes on from there (#1415).
    const described = mode => {
        const page = renderHistory(context({ approvals: { pending: () => [], requests: [] } }, { mode, threads: [{ ...thread, state: 'interrupted', statusTitle: 'Over' }], purchases: [], publications: [], devices: [], publicationRequests: [] }));
        return findAll(page, element => element.getAttribute('class') === 'activity-entry')[0].getAttribute('aria-description').split('.')[0];
    };
    assert.deepEqual([described('live'), described('scripted')], ['Over', 'interrupted']);
});
test('settings with nothing in them say what comes there; Permissions lists only what this install has', () => {
    const nav = { detail: null, id: null, open() { }, back() { }, refresh() { } };
    for (const [tab, words] of [[connectorsTab, /No apps are connected\.Connectors for mail/u], [walletTab, /can’t buy anything\.Payments aren’t part of this version/u], [skillsTab, /No skills yet\.A skill teaches the agent one kind of job/u]]) {
        const states = findAll(tab(context(), nav), element => /\bempty-state\b/u.test(element.getAttribute('class') ?? ''));
        assert.equal(states.length, 1);
        assert.match(text(states[0]), words);
    }
    const rows = findAll(permissionsTab(context(), nav), element => /permission-navigation/u.test(element.getAttribute('class') ?? '')).map(text);
    assert.deepEqual(rows, ['Websites0', 'Signed-in sites0', 'Scheduled tasks0']);
    const site = lastUsed => text(permissionsTab(context({}, { signedInSites: [{ id: 'p1', sites: ['a.example:443'], signedIn: true, lastUsed, signIns: [] }] }), { ...nav, detail: 'signed-in' }));
    assert.match(site('2026-12-20T12:00:00Z'), /a\.exampleSigned in · last used Dec 20, 2026/u);
    assert.match(site('some time'), /last used some time/u, 'what isn\'t a time is shown as given');
});
test('the memory setting is said to be read only while it is', () => {
    const said = (mode, listed, quiet) => text(liveMemoryMode(context({ memoryDetails: { mode: () => mode, listed: () => listed } }), () => { }, quiet));
    assert.match(said('unread', 'unread'), /Reading your memory setting…/u);
    assert.match(said('unread', 'failed'), /couldn’t read your memory setting just now/u);
    assert.match(said('off', 'off'), /keeps no memory on this install/u);
    assert.equal(said('unread', 'failed', true), 'MemoryIt shows here once it’s read.', 'why is said over the page');
});
test('the setup reminder gives way while something waits for a yes, and hands the keyboard on when it goes', () => {
    const setup = { current: () => ({ kind: 'read', setup: SETUP }), remembers: () => false, remember() { } };
    const model = { current: () => ({ kind: 'read', model: MODEL }) };
    const notice = waiting => setupNotice(context({ setup, model, approvals: { pending: () => waiting } }));
    const shown = notice([]);
    assert.match(text(shown), /Finish setting up/u);
    for (const action of findAll(shown, element => element.tagName === 'button'))
        assert.equal(action.getAttribute('data-focus-next'), 'message-input main');
    assert.equal(notice([{ id: 'a1' }]), null);
});
test('the app opens with the keyboard in no place it wasn\'t put: only a move to another chat takes it to the chat\'s button', () => {
    const controller = readFileSync(new URL('../../src/app/controller.ts', import.meta.url), 'utf8');
    assert.match(controller, /this\.readLocation\(\);\s+this\.placed = true;\s+this\.startFocus\(\);/u);
    assert.match(controller, /if \(this\.placed && [^\n]+\n\s+document\.getElementById\('chat-navigation-toggle'\)/u);
});
