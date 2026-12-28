// The Notifications page of a live install: what needs the owner, what could do
// with their time, and what happened, each line leading to its place and none
// deciding anything; what wasn't read is said, never taken for nothing. And the
// number on the way to it. Over a minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => node instanceof FakeNode ? node : new FakeText(String(node)))); }
    get textContent() { return this.childNodes.map(child => child.textContent).join(''); }
    set textContent(words) { this.childNodes = [new FakeText(words)]; }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
    get textContent() { return this.data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    style = { setProperty() { }, removeProperty() { } };
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    constructor(tag) { super(); this.tagName = tag; }
    get children() { return this.childNodes.filter(child => child instanceof FakeElement); }
    set id(value) { this.attributes.set('id', value); }
    get id() { return this.attributes.get('id') ?? ''; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, run) { this.listeners.set(name, run); }
    prepend(...nodes) { const before = this.childNodes; this.childNodes = []; this.append(...nodes, ...before); }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
    querySelector(selector) { return all(this, node => node !== this && node.tagName === selector)[0] ?? null; }
    querySelectorAll() { return []; }
    scrollIntoView() { focused.push(`scrolled to ${this.id}`); }
    focus() { focused.push(this.id); }
}
const all = (node, wanted, out = []) => {
    if (node instanceof FakeElement && wanted(node))
        out.push(node);
    for (const child of node.childNodes)
        all(child, wanted, out);
    return out;
};
let focused = [];
/** What's on the page gone to: found by its id. */
let there = new Map();
Object.assign(globalThis, {
    Node: FakeNode, HTMLElement: FakeElement, HTMLDetailsElement: FakeElement, innerWidth: 1200, requestAnimationFrame: () => 0, matchMedia: () => ({ matches: false }),
    document: { hidden: false, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeNode(), getElementById: id => there.get(id) ?? null, querySelector: () => null, querySelectorAll: () => [...there.values()], activeElement: null, body: new FakeElement('body') },
});
globalThis.window = globalThis;
const load = path => import(`../../dist/app/${path}.js`);
const { renderNotifications } = await load('features/schedule/schedule');
const { MANY, askedOn, leftNotifications, openedNotifications } = await load('features/notifications/notifications');
const { needsYou } = await load('features/notifications/needs');
const { doubts, renderTaskApprovalQueue, reviewInChat, taskApprovalRecord, waits } = await load('features/approvals/surfaces');
const { dayOf } = await load('presentation/format');
const { renderRail } = await load('app/navigation');
const never = name => () => { throw new Error(`${name} was asked for from the page`); };
const approval = (id, more = {}) => ({ id, revision: 1, chatId: 'main', threadId: '', kind: 'tool', title: 'Hatchling asks', description: `Read ${id}`, resource: 'It waits.', detail: '', scopes: ['once'], status: 'pending', time: '09:00', report: '', ...more });
const held = (id, when = 'Mon 08:00') => ({ id, title: `Job ${id}`, detail: 'It waits.', when, result: null, actions: [] });
const entry = (id, state = 'waiting') => ({ id, kind: 'Something to remember', change: `Change ${id}`, why: '', date: 'Proposed Nov 10', state, outcome: '', atOnce: true, candidates: [], fields: [] });
const happened = (id, at, more = {}) => ({ id, at, kind: 'ran', title: `Title ${id}`, detail: `About ${id}`, opens: { page: 'schedule', item: '' }, ...more });
/** A live app with nothing waiting and everything read, but as `more` says. */
function context(more = {}) {
    const did = [];
    const given = { approvals: [], attention: [], view: 'read', review: { kind: 'read', entries: [] }, happened: [], missing: [], read: true, news: [], waiting: false, connection: 'ready', ideas: [], memory: [], due: [], browserTasks: [], threads: [], notices: [], isComing: false, ...more };
    const ctx = {
        did, given,
        state: { mode: 'live', chats: [], messages: [], purchases: [], browserTasks: given.browserTasks, ideas: given.ideas, memory: given.memory, threads: given.threads, settings: {} },
        ui: { route: 'notifications', chatId: 'main', navSearch: 'plan', ideaFilter: 'dismissed', keptFilter: 'work' },
        delivery: { connection: { kind: given.connection, detail: 'It went away.' }, port: {}, reconnect: () => { did.push('reconnect'); return Promise.resolve(); } }, dock: { keepsRail: false },
        approvals: { pending: chat => given.approvals.filter(one => chat === undefined || one.chatId === chat), notices: () => given.notices, isComing: given.isComing, state: () => undefined, requests: given.approvals, respond: never('respond') },
        attention: { items: () => given.attention, view: () => given.view, ...(given.unread === undefined ? {} : { missing: () => given.unread }), opened: () => did.push('attention'), act: never('act') },
        review: { current: () => given.review, opened: () => did.push('review'), decide: never('decide'), tidy: never('tidy') },
        ideas: { opened: () => did.push('ideas') }, feed: { opened: () => did.push('feed') },
        agentFiles: { refresh: () => { did.push('files'); return Promise.resolve(); } },
        memoryDetails: { of: id => ({ due: given.due.includes(id) }), retry: () => { did.push('memory'); return Promise.resolve(); } },
        happenings: { items: () => given.happened, missing: () => given.missing, read: () => given.read, opened: () => did.push('happenings'), isNew: item => given.news.includes(item.id), shown: () => did.push('shown'), waiting: () => given.waiting },
        navigate: (route, detail) => did.push(['go', route, ...(detail === undefined ? [] : [detail])]), render: () => did.push('drawn'), openThread: id => did.push(['thread', id]), openBrowser: id => did.push(['browser', id]), showMessage: id => [...there.values()].find(node => node.dataset?.messageId === id) ?? null, run: never('run'), toast: never('toast'),
    };
    return ctx;
}
const draw = (more) => { const ctx = context(more); return { ctx, page: renderNotifications(ctx) }; };
const lines = page => all(page, node => node.attributes.get('class') === 'notification-line');
const byId = (page, id) => all(page, node => node.id === id)[0];
const paragraphs = page => all(page, node => node.tagName === 'p').map(node => node.textContent);
const headings = page => all(page, node => /^h[123]$/u.test(node.tagName)).map(node => node.textContent);
const press = (page, id) => { focused = []; byId(page, id).listeners.get('click')(); return focused; };
const put = (...ids) => { there = new Map(ids.map(id => { const node = new FakeElement('article'); node.id = id; return [id, node]; })); };
test('what waits is listed from each place that keeps it, and the number on the way there is the same', () => {
    const task = { id: 'b1', challenge: 'none', codeRequest: { id: 'code-1', origin: 'https://shop.example' } };
    const { ctx, page } = draw({ approvals: [approval('a1', { askedAt: 'not a time' }), approval('a2')], attention: [held('held:s1'), held('hook:h1', '')], review: { kind: 'read', entries: [entry('r1'), entry('r2', 'approved')] }, browserTasks: [task] });
    assert.deepEqual(headings(page), ['Notifications', 'Needs you6', 'What happened']);
    assert.deepEqual(lines(page).map(line => line.id), ['need-a1', 'need-a2', 'need-code-1', 'need-held:s1', 'need-hook:h1', 'need-r1']);
    assert.equal(byId(page, 'need-a2').textContent, 'Read a2It waits.');
    assert.equal(byId(page, 'need-code-1').textContent, 'A site asks for a one-time codehttps://shop.example');
    assert.equal(byId(page, 'need-held:s1').textContent, 'Job held:s1It waits.Due Mon 08:00');
    assert.equal(byId(page, 'need-hook:h1').textContent, 'Job hook:h1It waits.', 'no time is made up for one that has none');
    assert.equal(byId(page, 'need-r1').textContent, 'Something to rememberChange r1Proposed Nov 10');
    assert.equal(needsYou(ctx).length, 6);
    const bell = byId(renderRail(ctx), 'rail-notifications');
    assert.deepEqual([bell.textContent, bell.getAttribute('aria-label'), bell.getAttribute('aria-description'), bell.getAttribute('aria-current')], ['6', 'Notifications', '6 things need you.', 'page']);
});
test('each line leads to where it’s decided, and pressing every one decides nothing', () => {
    const task = { id: 'b1', challenge: 'none', codeRequest: { id: 'code-1', origin: 'https://shop.example' } };
    const { ctx, page } = draw({
        approvals: [approval('a1'), approval('a2')], attention: [held('held:s1')], review: { kind: 'read', entries: [entry('r1')] }, browserTasks: [task],
        ideas: [{ state: 'suggested' }, { state: 'dismissed' }], memory: [{ id: 'user/1' }, { id: 'user/2' }], due: ['user/2'],
        happened: [
            happened('h1', '2026-11-10T12:00:00Z', { opens: { page: 'activity', item: 't1' } }), happened('h2', '2026-11-10T11:00:00Z', { opens: { page: 'chat', item: 'm1' } }), happened('h3', '2026-11-10T10:00:00Z', { opens: { page: 'chat', item: '' } }),
            happened('h4', '2026-11-10T09:00:00Z', { opens: { page: 'library', item: 'f1' } }), happened('h5', '2026-11-10T08:00:00Z', { opens: { page: 'feed', item: 'p1' } }), happened('h6', '2026-11-10T07:00:00Z'), happened('h7', '2026-11-10T06:00:00Z', { opens: { page: 'ideas', item: '' } }),
        ],
    });
    put('main', 'approval-scope-a2', 'attention-held:s1', 'review-r1', 'memory-entry-user/2', 'given-open-f1', 'feed-post-p1');
    there.get('main').dataset = { messageId: 'other' };
    there.get('review-r1').dataset = { messageId: 'm1' };
    const went = [];
    for (const { id } of lines(page)) {
        ctx.did.length = 0;
        went.push([id, press(page, id).join(), ...ctx.did.map(step => [step].flat().join(' '))]);
    }
    assert.deepEqual(went, [
        ['need-a1', '', 'go chat main'], ['need-a2', 'approval-scope-a2', 'go chat main'], ['need-code-1', '', 'browser b1'],
        ['need-held:s1', 'attention-held:s1', 'go schedule'], ['need-r1', 'review-r1', 'go memory'],
        ['notifications-ideas', 'main', 'go ideas'], ['notifications-due', 'memory-entry-user/2', 'go memory'],
        ['happened-h1', '', 'thread t1'], ['happened-h2', 'scrolled to review-r1,review-r1', 'go chat main'], ['happened-h3', '', 'go chat main'],
        ['happened-h4', 'given-open-f1', 'go library'], ['happened-h5', 'feed-post-p1', 'go feed'], ['happened-h6', 'main', 'go schedule'], ['happened-h7', 'main', 'go ideas'],
    ]);
    // Whatever was searched for or picked there before doesn't hide it.
    assert.deepEqual([ctx.ui.navSearch, ctx.ui.ideaFilter, ctx.ui.keptFilter], ['', 'suggested', 'all']);
    // There's nothing to press here but the lines.
    assert.deepEqual(all(page, node => node.tagName === 'button').map(node => node.id), lines(page).map(node => node.id));
});
test('a request that Hatchling may no longer have says so, on the page and on its card, and counts still', () => {
    const until = new Date(Date.now() - 1000).toISOString();
    const [late, missed] = [approval('late', { doubt: 'late', waitsUntil: until }), approval('missed', { doubt: 'missed' })];
    const ctx = context({ approvals: [late, missed], notices: [{ id: 'n1', chatId: 'main', title: 'Read n1', detail: 'It’s closed.' }, { id: 'n2', chatId: 'main', title: 'Read n2', detail: 'It may have.', isUnconfirmed: true }] });
    const [page, cards] = [renderNotifications(ctx), renderTaskApprovalQueue(ctx).textContent];
    for (const [id, words] of [['late', 'Its time seems to have run out, so Hatchling may have closed it.'], ['missed', 'Hatchling may no longer have this request. If so, your answer changes nothing.']]) {
        assert.ok(byId(page, `need-${id}`).textContent.includes(words), id);
        assert.ok(renderTaskApprovalQueue(context({ approvals: [id === 'late' ? late : missed] })).textContent.includes(words), id);
    }
    assert.match(cards, /This request waited for your answer until/u);
    assert.equal(needsYou(ctx).length, 2);
    // Decided before: what was done for that isn't taken back, so it isn't said that nothing will be.
    const decided = { id: 'n3', chatId: 'main', title: 'Read n3', detail: 'It was already decided.', isDecided: true };
    assert.match(renderTaskApprovalQueue(context({ notices: [decided] })).textContent, /^Already decided\. It was already decided\. How isn’t known here: look at what was done before you ask again\.Read n3/u);
    assert.match(renderTaskApprovalQueue(context({ notices: [{ ...decided, known: 'allowed-once' }] })).textContent, /What counts is: Allowed once\./u);
    assert.match(taskApprovalRecord(ctx, approval('n3', { status: 'decided' })).textContent, /Already decided/u);
    // Asked what came of an answer, the card says that alone: that one more counts, and that none may, aren't said together.
    const feedback = { phase: 'error', revision: 1, detail: 'Hatchling has no record of your answer. If you answer again, only one counts.', isUnrecorded: true };
    for (const [state, doubted] of [[feedback, false], [{ phase: 'error', revision: 1, detail: 'Not connected.' }, true]]) {
        const asked = context({ approvals: [missed] });
        asked.approvals.state = () => state;
        const words = renderTaskApprovalQueue(asked).textContent;
        assert.deepEqual([words.includes(state.detail), words.includes('may no longer have this request')], [true, doubted]);
    }
    // It's decided by now: there's nothing to doubt.
    assert.equal(doubts({ ...missed, status: 'denied' }), null);
    // What isn't known of an answer isn't called nothing.
    assert.match(cards, /Answer not taken\. It’s closed\. Nothing will be done for it\./u);
    assert.match(cards, /Answer not confirmed\. It may have\./u);
    assert.equal(cards.split('Nothing will be done for it.').length, 2);
});
test('an approval opens at its own card, whichever of several in the chat was up', () => {
    put();
    const ctx = context({ approvals: [approval('a1'), approval('a2')] });
    const up = () => all(renderTaskApprovalQueue(ctx), node => node.attributes.has('data-task-approval'))[0].getAttribute('data-task-approval');
    assert.equal(up(), 'a1');
    reviewInChat(ctx, approval('a2'));
    assert.equal(up(), 'a2');
    // The side panel lies over the chat on a narrow screen: it's out of the way first.
    globalThis.innerWidth = 390;
    ctx.ui.contextOpen = true;
    reviewInChat(ctx, approval('a1'));
    globalThis.innerWidth = 1200;
    assert.deepEqual([up(), ctx.ui.contextOpen], ['a1', false]);
});
test('that nothing needs the owner is said only when every list was read, connected', () => {
    const none = 'Nothing needs you.';
    const unsaid = 'Hatchling hasn’t said yet whether anything needs you.';
    assert.ok(paragraphs(draw().page).includes(none));
    for (const more of [{ view: 'unread' }, { review: { kind: 'unread', entries: [] } }, { isComing: true }, { connection: 'reconnecting' }]) {
        const said = paragraphs(draw(more).page);
        assert.deepEqual([said.includes(none), said.includes(unsaid)], [false, true], JSON.stringify(more));
    }
    for (const [more, what] of [[{ view: 'failed' }, 'your scheduled work'], [{ review: { kind: 'failed', detail: 'x', entries: [] } }, 'what waits on your Memory page'], [{ view: 'failed', review: { kind: 'failed', detail: 'x', entries: [] } }, 'your scheduled work or what waits on your Memory page'],
        [{ view: 'failed', unread: ['the results kept for you', 'what starts on an event'] }, 'the results kept for you or what starts on an event']]) {
        const { ctx, page } = draw({ ...more, approvals: [approval('a1')] });
        const said = paragraphs(page);
        assert.ok(said.includes(`Hatchling couldn’t read ${what}, so something there may need you too. Try again`), said.join('\n'));
        assert.equal(said.includes(none), false);
        assert.equal(lines(page).length, 1, 'what is known is still listed');
        ctx.did.length = 0;
        press(page, 'notifications-retry');
        assert.deepEqual(ctx.did, ['attention', 'review', 'ideas', 'feed', 'files', 'memory']);
    }
    const away = draw({ connection: 'offline' });
    assert.ok(!away.page.textContent.includes('what was last read'), 'nothing was');
    away.ctx.did.length = 0;
    press(away.page, 'reconnect-page');
    assert.deepEqual(away.ctx.did, ['reconnect'], 'the way back is on the page');
    assert.ok(paragraphs(draw({ connection: 'offline' }).page).every(words => !/Nothing/u.test(words)));
});
test('without a connection it says that what’s shown is what was last read, and offers no reading again', () => {
    for (const shown of [{ approvals: [approval('a1')] }, { ideas: [{ state: 'suggested' }] }, { happened: [happened('h1', '2026-11-10T12:00:00Z')] }]) {
        const { page } = draw({ connection: 'unavailable', view: 'failed', missing: ['your feed'], ...shown });
        assert.ok(paragraphs(page).includes('What you see here is what was last read.'), JSON.stringify(shown));
        assert.equal(lines(page).length, 1);
        assert.match(page.textContent, /couldn’t read your scheduled work.*couldn’t read your feed/u);
        assert.doesNotMatch(page.textContent, /Try again/u);
    }
});
test('a file that waits for the owner’s yes is among what needs them, and leads to it in the Library', () => {
    const waiting = [{ id: 'file-1', chatId: 'main', name: 'keys\u202Etxt.exe', bytes: 1, state: 'waits', answering: null }];
    const ctx = Object.assign(context({ approvals: [] }), { inbox: { waiting: () => waiting } });
    const page = renderNotifications(ctx);
    assert.deepEqual([lines(page).map(({ id }) => id), needsYou(ctx).length], [['need-file-1'], 1]);
    assert.match(byId(page, 'need-file-1').textContent, /^A file waits for your yeskeys⟨U\+202E⟩txt\.exe: the agent can’t reach it until you say yes\./u);
    ctx.did.length = 0;
    put('main', 'waiting-file-1-in-library');
    assert.deepEqual([press(page, 'need-file-1'), ctx.did], [['waiting-file-1-in-library'], [['go', 'library', 'inbox']]], 'to its card, not to an answer');
    put('main');
    assert.deepEqual(press(page, 'need-file-1'), ['main'], 'answered for meanwhile');
});
test('a message that waits for the owner’s word on a file is among what needs them, and leads to where it’s answered', () => {
    const tray = { chatId: 'plans', awaiting: () => [], asker: () => 'message', secrets: () => [{ name: 'keys\u202Etxt.exe' }], unsure: () => [], mayMiss: () => false, unsent: () => [] };
    const ctx = Object.assign(context({ approvals: [approval('a1')] }), { tray });
    ctx.ui.contextOpen = true;
    const page = renderNotifications(ctx);
    assert.deepEqual(lines(page).map(({ id }) => id), ['need-a1', 'need-files-plans']);
    const said = byId(page, 'need-files-plans').textContent;
    assert.match(said, /^Your message waits for your wordkeys/u);
    assert.doesNotMatch(said, /\u202E/u, 'nothing in a file’s name is hidden');
    assert.equal(needsYou(ctx).length, 2, 'it counts');
    ctx.did.length = 0;
    put('main', 'file-tray-note');
    // The words are gone to, not the answer under them.
    assert.deepEqual([press(page, 'need-files-plans'), ctx.did, ctx.ui.contextOpen], [['file-tray-note'], [['go', 'chat', 'plans']], true]);
    // On a narrow window the panel lies over the chat. Its message may have gone meanwhile.
    globalThis.innerWidth = 900;
    put('main');
    ctx.did.length = 0;
    assert.deepEqual([press(page, 'need-files-plans'), ctx.did, ctx.ui.contextOpen], [['main'], [['go', 'chat', 'plans'], 'drawn'], false]);
    globalThis.innerWidth = 1200;
    tray.asker = () => null;
    assert.equal(needsYou(ctx).length, 1);
    // One that never went is told of too, and leads to the same place: also beside a question about something else.
    Object.assign(tray, { hasFiles: () => false, unsent: () => [{ chatId: 'plans', why: 'lost' }] });
    put('main', 'file-tray-note');
    ctx.did.length = 0;
    const after = renderNotifications(ctx);
    assert.match(byId(after, 'need-unsent-plans').textContent, /^Your message hasn’t been sentThe connection was lost/u);
    assert.deepEqual([needsYou(ctx).length, press(after, 'need-unsent-plans'), ctx.did.filter(one => one !== 'shown')], [2, ['file-tray-note'], [['go', 'chat', 'plans']]]);
    assert.doesNotMatch(after.textContent, /Nothing needs you/u);
    tray.asker = () => 'press';
    assert.deepEqual(needsYou(ctx).map(({ id }) => id), ['need-a1', 'need-files-plans', 'need-unsent-plans']);
});
test('what was last said still counts while it can’t be read again, or isn’t yet', () => {
    for (const kind of ['unread', 'failed']) {
        const { ctx, page } = draw({ view: kind, attention: [held('held:s1')], review: { kind, detail: 'x', entries: [entry('r1'), entry('r2', 'approved')] } });
        assert.deepEqual([lines(page).length, needsYou(ctx).length], [2, 2], kind);
        assert.equal(paragraphs(page).includes('Nothing needs you.'), false);
    }
});
test('what happened is told by day, says what wasn’t read, and is never said to be nothing before it’s known', () => {
    const now = new Date();
    const hour = (days, at) => new Date(now.getFullYear(), now.getMonth(), now.getDate() - days, at).toISOString();
    const { page } = draw({ happened: [happened('x', hour(0, 0)), happened('y', hour(1, 9)), happened('z', hour(1, 8))], news: ['x'], missing: ['your feed'] });
    assert.deepEqual(headings(page), ['Notifications', 'Needs you', 'What happened', 'Today', 'Yesterday']);
    assert.match(byId(page, 'happened-x').textContent, /^Title xAbout x.*\d.*New$/u);
    assert.doesNotMatch(byId(page, 'happened-y').textContent, /New$/u);
    const said = paragraphs(page);
    assert.ok(said.includes('1 new since you last looked here, in this browser.'));
    assert.ok(said.includes('Hatchling couldn’t read your feed, so some of it may be missing here. Try again'));
    assert.ok(said.some(words => /^When Hatchling restarts, it forgets which scheduled work ran and which answers stopped at a limit\. After many newer events it forgets older ones too/u.test(words)));
    const nothing = 'Nothing has happened yet.';
    assert.ok(paragraphs(draw().page).includes(nothing));
    for (const more of [{ read: false }, { connection: 'offline' }, { missing: ['your feed'] }])
        assert.equal(paragraphs(draw(more).page).includes(nothing), false, JSON.stringify(more));
    assert.ok(paragraphs(draw({ read: false }).page).includes('Hatchling hasn’t said yet what happened.'));
    // An app that can't tell what happened says nothing of it.
    const without = context();
    without.happenings = undefined;
    assert.deepEqual(headings(renderNotifications(without)), ['Notifications', 'Needs you']);
});
test('a long list comes in parts, and the keyboard goes on to the first of the next', () => {
    const many = Array.from({ length: MANY + 5 }, (_, at) => happened(String(at), new Date(Date.UTC(2026, 10, 10, 12) - at * 60000).toISOString()));
    const ctx = context({ happened: many });
    openedNotifications(ctx);
    let page = renderNotifications(ctx);
    assert.equal(lines(page).length, MANY);
    put(`happened-${MANY}`);
    assert.deepEqual(press(page, 'notifications-older'), [`happened-${MANY}`]);
    page = renderNotifications(ctx);
    assert.equal(lines(page).length, MANY + 5);
    assert.equal(byId(page, 'notifications-older'), undefined, 'no button once there’s no more');
    openedNotifications(ctx);
    assert.equal(lines(renderNotifications(ctx)).length, MANY, 'opened again, it starts at the newest');
});
test('back from where a line here led, the page is as it was left, at that line', async () => {
    const ctx = context({ happened: Array.from({ length: MANY * 2 + 5 }, (_, at) => happened(String(at), new Date(Date.UTC(2026, 10, 10, 12) - at * 60000).toISOString())), attention: [held('held:s1')] });
    const go = ctx.navigate;
    ctx.navigate = (route, detail) => {
        ctx.ui.route = route;
        if (route !== 'notifications')
            leftNotifications();
        go(route, detail);
    };
    /** The page opened again, and where the keyboard is after it's drawn. */
    const back = async (isBack = true) => {
        ctx.ui.route = 'notifications';
        ctx.did.length = 0;
        focused = [];
        openedNotifications(ctx, isBack);
        const page = renderNotifications(ctx);
        await Promise.resolve();
        return { page, isNew: ctx.did.includes('happenings'), focused };
    };
    let { page } = await back();
    put('main', 'happened-41', 'notifications-happened', 'notifications-needs');
    press(page, 'notifications-older');
    press(renderNotifications(ctx), 'happened-41');
    assert.equal(ctx.ui.route, 'schedule');
    const returned = await back();
    assert.deepEqual([lines(returned.page).length, returned.isNew, returned.focused], [MANY * 2 + 1, false, ['scrolled to happened-41', 'happened-41']]);
    assert.ok(ctx.did.includes('attention'), 'it’s read again all the same');
    // By the bell, it opens afresh, from the top.
    press(returned.page, 'happened-41');
    const pressed = await back(false);
    assert.deepEqual([lines(pressed.page).length, pressed.isNew, pressed.focused], [MANY + 1, true, []]);
    press(pressed.page, 'notifications-older');
    returned.page = renderNotifications(ctx);
    // Another page opened from there: it's not a way back.
    press(returned.page, 'happened-41');
    ctx.navigate('feed');
    const later = await back();
    assert.deepEqual([lines(later.page).length, later.isNew, later.focused], [MANY + 1, true, []]);
    // A line that's gone since leaves the keyboard on its section.
    there.delete('happened-41');
    for (const [id, heading] of [['happened-3', 'notifications-happened'], ['need-held:s1', 'notifications-needs']]) {
        press(later.page, id);
        assert.deepEqual((await back()).focused, [heading]);
    }
    // One that opens over this page doesn't leave it.
    const over = context({ happened: [happened('h1', '2026-11-10T12:00:00Z', { opens: { page: 'activity', item: 't1' } })] });
    press(renderNotifications(over), 'happened-h1');
    openedNotifications(over, true);
    assert.ok(over.did.includes('happenings'));
});
test('what happened in a side chat opens that chat, at the message', () => {
    const { ctx, page } = draw({ happened: [happened('h1', '2026-11-10T12:00:00Z', { opens: { page: 'chat', item: 'm1', chat: 'chat-taxes' } })] });
    put('row-1');
    there.get('row-1').dataset = { messageId: 'm1' };
    ctx.did.length = 0;
    assert.equal(press(page, 'happened-h1').at(-1), 'row-1');
    assert.deepEqual(ctx.did, [['go', 'chat', 'chat-taxes']]);
});
test('the list of requests has a button that goes to the one in its chat', () => {
    const ctx = context({ approvals: [approval('a1'), approval('a2', { chatId: 'side' })] });
    document.getElementById('approval-scope-a2');
    put('approval-scope-a2');
    const record = taskApprovalRecord(ctx, approval('a2', { chatId: 'side' }));
    assert.equal(byId(record, 'review-approval-a2').textContent, 'Review in chat');
    assert.deepEqual(press(record, 'review-approval-a2'), ['approval-scope-a2']);
    assert.deepEqual(ctx.did, [['go', 'chat', 'side']]);
    assert.equal(byId(taskApprovalRecord(ctx, approval('a3', { status: 'expired' })), 'review-approval-a3'), undefined, 'one that waits no more has none');
});
test('opened, it asks again for what the app isn’t told of; behind another window, nothing counts as shown', () => {
    const ctx = context();
    openedNotifications(ctx, false);
    assert.deepEqual(ctx.did, ['happenings', 'attention', 'review', 'ideas', 'feed', 'files', 'memory']);
    // A list still on its way isn't asked for twice.
    ctx.did.length = 0;
    openedNotifications(ctx, false);
    assert.deepEqual(ctx.did, ['happenings', 'attention', 'review', 'ideas', 'feed']);
    const offline = context({ connection: 'offline' });
    openedNotifications(offline, false);
    assert.deepEqual(offline.did, ['happenings', 'attention', 'review', 'ideas', 'feed'], 'a list isn’t called unreadable for want of a connection');
    assert.deepEqual(draw().ctx.did, ['shown']);
    document.hidden = true;
    assert.deepEqual(draw().ctx.did, []);
    document.hidden = false;
});
test('a line that goes as it’s dealt with leaves the keyboard on the next, or on the heading', () => {
    const { page } = draw({ attention: [held('1'), held('2'), held('3')] });
    assert.deepEqual(['1', '2', '3'].map(id => byId(page, `need-${id}`).getAttribute('data-focus-next')), ['need-2 need-3 notifications-needs', 'need-3 need-1 notifications-needs', 'need-2 need-1 notifications-needs']);
    assert.equal(byId(page, 'notifications-needs').getAttribute('tabindex'), '-1');
    // So does Try again, which goes once the lists are read.
    const failed = draw({ view: 'failed', missing: ['your feed'] });
    for (const [id, next] of [['notifications-retry', 'notifications-needs'], ['notifications-reread', 'notifications-happened']]) {
        assert.equal(byId(failed.page, id).dataset.focusNext, next);
        assert.equal(byId(failed.page, next).getAttribute('tabindex'), '-1');
        failed.ctx.did.length = 0;
        press(failed.page, id);
        assert.ok(failed.ctx.did.includes('feed'), 'it reads them again');
    }
});
test('what the agent wrote is text: a character that would hide or turn it is shown', () => {
    const { page } = draw({ approvals: [approval('a1', { description: `Pay${String.fromCodePoint(0x202e)} <b>me</b>` })] });
    assert.match(byId(page, 'need-a1').textContent, /^Pay⟨U\+202E⟩ <b>me<\/b>/u);
    assert.deepEqual(all(page, node => node.tagName === 'b'), []);
});
test('ideas and memories to check are lines of their own, not counted as needing the owner', () => {
    const { ctx, page } = draw({ ideas: [{ state: 'suggested' }, { state: 'suggested' }, { state: 'activated' }], memory: [{ id: 'user/1' }, { id: 'user/2' }], due: ['user/1', 'user/2'] });
    assert.deepEqual(headings(page), ['Notifications', 'Needs you', 'When you have time', 'What happened']);
    assert.match(byId(page, 'notifications-ideas').textContent, /^2 ideas for you/u);
    assert.match(byId(page, 'notifications-due').textContent, /^2 memories to check/u);
    assert.equal(needsYou(ctx).length, 0);
});
test('the way there: a number, else a dot when something new happened, and the demo’s rail as it was', () => {
    const bell = more => { const ctx = context(more); ctx.ui.route = more.route ?? 'goals'; return byId(renderRail(ctx), 'rail-notifications'); };
    const dots = node => all(node, one => one.attributes.get('class') === 'rail-unread').length;
    const quiet = bell({});
    assert.deepEqual([quiet.textContent, quiet.getAttribute('aria-description'), quiet.getAttribute('aria-current'), dots(quiet)], ['', null, null, 0]);
    const news = bell({ waiting: true });
    assert.deepEqual([news.getAttribute('aria-description'), dots(news)], ['Something new happened.', 1]);
    assert.equal(dots(bell({ waiting: true, route: 'notifications' })), 0, 'they’re looking at it');
    const both = bell({ waiting: true, attention: [held('1')] });
    assert.deepEqual([both.textContent, both.getAttribute('aria-description'), dots(both)], ['1', '1 thing needs you. Something new happened.', 0]);
    // What couldn't be read has a mark of its own, beside the number or alone.
    const marks = node => all(node, one => one.attributes.get('class') === 'rail-unsure').length;
    const unsure = 'Hatchling couldn’t read everything that may need you.';
    const failed = bell({ view: 'failed', attention: [held('1')], waiting: true });
    assert.deepEqual([failed.textContent, failed.getAttribute('aria-description'), marks(failed)], ['1', `1 thing needs you. ${unsure} Something new happened.`, 1]);
    const alone = bell({ review: { kind: 'failed', detail: 'x', entries: [] } });
    assert.deepEqual([alone.textContent, alone.getAttribute('aria-description'), marks(alone)], ['', unsure, 1]);
    assert.deepEqual([marks(quiet), marks(both), marks(bell({ view: 'unread' }))], [0, 0, 0]);
    assert.equal(bell({ attention: Array.from({ length: 100 }, (_, at) => held(String(at))) }).textContent, '99+');
    const demo = context();
    demo.state.mode = 'scripted';
    const rail = renderRail(demo);
    assert.equal(byId(rail, 'rail-notifications'), undefined);
    assert.ok(all(rail, node => node.getAttribute('aria-label') === 'Downloads').length === 1);
});
test('days and times are the owner’s own', () => {
    const now = new Date(2026, 0, 2, 9);
    assert.deepEqual([dayOf(new Date(2026, 0, 2, 0), now), dayOf(new Date(2026, 0, 1, 23), now)], ['Today', 'Yesterday']);
    assert.match(dayOf(new Date(2025, 11, 30), now), /2025/u, 'another year is said');
    assert.doesNotMatch(dayOf(new Date(2026, 5, 3), new Date(2026, 5, 9)), /2026/u);
    assert.match(askedOn(new Date(2026, 0, 1, 20, 5).toISOString(), now), /^Asked yesterday at \d/u);
    assert.match(askedOn(new Date(2025, 11, 25, 20, 5).toISOString(), now), /^Asked on .+ at \d/u);
    assert.equal(askedOn('soon', now), '');
    assert.equal(dayOf(new Date(2026, 0, 3, 0), now), 'Tomorrow');
});
test('how long a request waits is said as on the day it’s read, on its card and here', () => {
    const until = new Date(2026, 10, 11, 9, 10);
    const words = day => waits(approval('a1', { waitsUntil: until.toISOString() }), new Date(2026, 10, day, 8));
    assert.match(words(10), /^This request waits for your answer until tomorrow at \d/u);
    assert.match(words(11), /^This request waits for your answer until today at \d/u);
    assert.match(words(8), /until \D+ 11 at \d/u);
    // Past its time it waits no longer, though nothing said yet that it's over.
    const at = minute => waits(approval('a1', { waitsUntil: until.toISOString() }), new Date(2026, 10, 11, 9, minute));
    assert.deepEqual([at(9), at(10)].map(said => /^This request (\w+) for your answer until today/u.exec(said)?.[1]), ['waits', 'waited']);
    assert.equal(waits(approval('a1')), 'It waits.', 'as its source words it, when it gives no time');
    const soon = approval('a1', { waitsUntil: new Date(Date.now() + 1000).toISOString() });
    const ctx = context({ approvals: [soon] });
    assert.ok(byId(renderNotifications(ctx), 'need-a1').textContent.includes(waits(soon)));
    assert.ok(renderTaskApprovalQueue(ctx).textContent.includes(waits(soon)));
});
