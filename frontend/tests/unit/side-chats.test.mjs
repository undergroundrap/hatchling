// What the app says of the owner's side chats (WO-078): the list and what
// each is at, what a message waits for, what asks for the owner elsewhere,
// and what a delete takes. Over a minimal DOM.
import test, { mock } from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.filter(node => node !== null && node !== undefined)); }
    prepend(...nodes) { this.childNodes.unshift(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    dataset = {};
    handlers = new Map();
    classList = { add() { }, toggle() { }, contains: () => false };
    style = {};
    constructor(tag) { super(); this.tagName = tag; }
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    get textContent() { return words(this); }
    set textContent(said) { this.childNodes = [new FakeText(said)]; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, run, options) {
        if (options?.capture !== true)
            this.handlers.set(name, run);
    }
    querySelector(what) { return what === '.main-chat-link' ? everything(this).find(node => node.getAttribute?.('class')?.includes('main-chat-link')) ?? null : null; }
    querySelectorAll() { return []; }
    focus() { }
    remove() { }
    replaceChildren(...nodes) { this.childNodes = nodes; }
}
Object.assign(globalThis, { Node: FakeNode, HTMLElement: FakeElement, innerWidth: 1200, window: { innerWidth: 1200, addEventListener() { } } });
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], querySelector: () => null, activeElement: null, body: null, getElementById: () => null };
const words = node => node instanceof FakeText ? node.data : node.childNodes.map(words).join('');
const everything = node => [node, ...node.childNodes.flatMap(everything)];
const labels = node => everything(node).flatMap(one => one.getAttribute?.('aria-label') ?? []);
const press = (node, label) => everything(node).find(one => one.tagName === 'button' && words(one) === label).handlers.get('click')({});
const chats = await import('../../dist/app/features/chat/side-chats.js');
const { renderSidebar } = await import('../../dist/app/app/navigation.js');
const { elapsedSince } = await import('../../dist/app/components/elapsed.js');
const { needsYou } = await import('../../dist/app/features/notifications/needs.js');
const { agentStatus } = await import('../../dist/app/features/context/agent-status.js');
const { renderContextPanel } = await import('../../dist/app/features/context/panel.js');
const statusShown = ctx => words(everything(renderContextPanel(ctx)).find(one => one.getAttribute?.('class') === 'agent-status-label'));
const CHATS = [['main', 'Main'], ['chat-taxes', 'Taxes'], ['chat-garden', 'Garden']].map(([id, title]) => ({ id, title, channelId: null, pinned: false, archived: false, unread: false }));
const asks = (id, chatId) => ({ id, chatId, title: `Ask ${id}`, description: `Ask ${id}`, status: 'pending', detail: '', askedAt: '' });
/** An app at `chatId`, of whose chats `more` says what they're at. */
function app({ chatId = 'main', list = { kind: 'read' }, waiting = {}, turns = {}, missed = {}, pending = [], connection = 'ready', draft = '', sides = CHATS } = {}) {
    const did = [];
    return {
        did,
        ui: { route: 'chat', chatId, draft, libraryFilter: 'all', navSearch: '', navOpen: true, sideChatsOpen: true, connectorChatsOpen: true, showArchived: false, preparingChats: new Set(), fileImports: new Map(), navigationWidth: 240 },
        state: { mode: 'live', turn: 'working', clock: '2026-12-23T00:00:00Z', chats: sides, settings: { keepChatPanelVisible: true }, threads: [], messages: [], purchases: [], connectors: [], memories: [], browserTasks: [] },
        delivery: { connection: { kind: connection, detail: '' }, count: () => 0, left: () => ({ unsent: [], unsure: [] }), attention: () => false, entries: () => [], savedDrafts: () => [] },
        approvals: { pending: id => pending.filter(one => id === undefined || one.chatId === id) },
        sideChats: { uses: () => [], usedBy: () => [], called: id => `“${id}”`, list: () => list, turn: id => turns[id] ?? 'idle', waitsFor: id => waiting[id] ?? null, missed: id => missed[id] ?? null, refresh: () => { did.push(['refresh']); return Promise.resolve(); }, mayHave: () => false, gone: () => [], sharing: () => 'shared' },
        navigate: (...where) => { did.push(['navigate', ...where]); },
        render: () => { },
        toast: (...said) => { did.push(['toast', ...said]); },
        dialogs: { confirm: (title, said, go, more) => { did.push(['confirm', title, said, more.label]); go(); }, open: (title, body) => { did.push(['open', title, words(body)]); return { body, hold: on => { did.push(['held', on]); }, close: () => { did.push(['closed']); } }; } },
    };
}
test('what went on as the connection ended is said as it was, and never that it goes on (#1497)', () => {
    const line = (missed, asks = false) => chats.missedWords({ ...app(), usage: { isAsking: () => asks } }, 'main', missed);
    const [run, waiting] = [null, 'chat-taxes'].map(waitedFor => at => ({ waitedFor, at }));
    assert.deepEqual([line(run('away')), line(run('catching up')), line(run('back')), line(run('away'), true), line(run('back'), true), line(waiting('away')), line(waiting('back'), true)], [
        'Hatchling was working when the connection ended. You’ll see what came of it once the app is connected again.',
        'Hatchling was working when the connection ended. You’ll see what came of it once the app has caught up.',
        'Hatchling was working when the connection ended, and hasn’t said since that it’s done.',
        'Hatchling was waiting for your answer when the connection ended. You can answer once the app is connected again.',
        'Hatchling was waiting for your answer when the connection ended, and hasn’t gone on since.',
        'Your message was waiting for the agent to finish in “Taxes” when the connection ended. You’ll see what came of it once the app is connected again.',
        'Your message was waiting for the agent to finish in “Taxes” when the connection ended. Nothing was heard of it since.',
    ]);
    assert.equal(chats.missedRun({ ...app(), sideChats: undefined }, 'main'), null, 'the demo has no connection to lose');
});
test('the list says whether there are none, they’re on their way, there can’t be any, or it couldn’t be read', () => {
    const note = (more, has = false) => { const said = chats.sideChatsNote(app(more), has); return said === null ? null : words(said); };
    assert.equal(note({}), 'Start a side chat to keep a topic separate.');
    assert.equal(note({}, true), null);
    assert.equal(note({ list: { kind: 'unread' } }), 'Getting your side chats.');
    assert.equal(note({ list: { kind: 'unread' }, connection: 'offline' }), 'Your side chats show here once Hatchling’s connected.');
    assert.equal(note({ list: { kind: 'unread' } }, true), null, 'those from before stay');
    assert.equal(note({ list: { kind: 'none', why: 'Only the main chat here.' } }), 'Only the main chat here.');
    for (const has of [false, true])
        assert.equal(note({ list: { kind: 'failed', why: 'It can’t be read.' } }, has), 'It can’t be read.Try again', 'said with those from before too');
    const failed = app({ list: { kind: 'failed', why: 'x' } });
    press(chats.sideChatsNote(failed, false), 'Try again');
    assert.deepEqual(failed.did, [['refresh']]);
    // The demo has no port, and says its own.
    assert.equal(chats.sideChatsNote({ ...app(), sideChats: undefined }, false), null);
    const offers = list => { const { isShown, canOpen } = chats.offersSideChats({ ...app(), sideChats: list && { list: () => list } }); return [isShown, canOpen]; };
    assert.deepEqual([undefined, { kind: 'read' }, { kind: 'unread' }, { kind: 'failed', why: 'x' }, { kind: 'none', why: 'x' }, { kind: 'none', why: '' }].map(offers), [[true, true], [true, true], [true, true], [true, true], [true, false], [false, false]]);
});
test('a chat that isn’t open says with its own button that it waits for the owner, works, or waits its turn, by a mark of its own shape, and each keeps its name', () => {
    const named = list => everything(list).filter(one => one.getAttribute?.('class')?.includes('chat-nav-title'));
    const marks = more => {
        const list = renderSidebar(app(more));
        assert.deepEqual(named(list).map(one => [words(one), one.getAttribute('aria-label')]), [['Taxes', null], ['Garden', null]], 'a chat is found by its name, whatever is new in it');
        return named(list).filter(one => one.getAttribute('aria-description')).map(one => [words(one), one.getAttribute('aria-description')]);
    };
    assert.deepEqual(marks({ turns: { 'chat-taxes': 'working', 'chat-garden': 'working' }, waiting: { 'chat-garden': 'chat-taxes' } }), [['Taxes', 'Hatchling is working.'], ['Garden', 'Waiting its turn.']]);
    assert.deepEqual(marks({ turns: { 'chat-taxes': 'working' }, pending: [asks('a', 'chat-taxes')] }), [['Taxes', 'Waiting for your answer.']]);
    assert.deepEqual(marks({ chatId: 'chat-taxes', turns: { 'chat-taxes': 'working' } }), []);
    // The mark is seen beside the button, and said once.
    const unread = CHATS.map(chat => chat.id === 'chat-taxes' ? { ...chat, unread: true } : chat);
    assert.deepEqual(marks({ sides: unread, pending: [asks('a', 'chat-taxes')] }), [['Taxes', 'Waiting for your answer. Unread.']]);
    const waits = app({ sides: unread });
    waits.delivery.count = id => id === 'chat-taxes' ? 2 : 0;
    const list = renderSidebar(waits);
    assert.equal(named(list)[0].getAttribute('aria-description'), 'Unread.');
    assert.ok(labels(list).includes('2 unsent messages'), 'which are in the button itself');
    assert.equal(everything(list).filter(one => one.getAttribute?.('class') === 'unread-dot').length, 1);
    // What each is made of, but for its color: the four are told apart by that alone.
    const drawn = (id, more) => {
        const [mark, ...others] = everything(renderSidebar(app(more))).filter(one => one.getAttribute?.('class')?.startsWith('chat-mark'));
        assert.deepEqual([others, mark.getAttribute('aria-hidden'), labels(mark)], [[], 'true', []], `${id} has one mark, which is not heard`);
        return everything(mark).slice(1).map(one => [one.tagName, one.getAttribute('d') ?? one.getAttribute('class')]);
    };
    for (const [id, title] of [['main', 'Main chat'], ['chat-taxes', 'Taxes']]) {
        const chatId = id === 'main' ? 'chat-garden' : 'main';
        const isNew = CHATS.map(chat => chat.id === id ? { ...chat, unread: true } : chat);
        const each = [{ sides: isNew }, { turns: { [id]: 'working' } }, { turns: { [id]: 'working' }, waiting: { [id]: 'chat-other' } }, { pending: [asks('a', id)] }].map(more => ({ chatId, ...more }));
        assert.equal(new Set(each.map(more => JSON.stringify(drawn(id, more)))).size, 4, id);
        const said = each.map(more => { const entry = everything(renderSidebar(app(more))).find(one => one.tagName === 'button' && words(one) === title); return [entry.getAttribute('aria-label'), entry.getAttribute('aria-description')]; });
        assert.deepEqual(said, ['Unread.', 'Hatchling is working.', 'Waiting its turn.', 'Waiting for your answer.'].map(state => [null, state]));
        assert.ok(drawn(id, { chatId, sides: isNew, turns: { [id]: 'working' } }).some(([, what]) => what === 'unread-dot'), 'both are seen');
    }
});
test('the time beside a run leaves out what it waited for the owner, and isn’t there where that isn’t known', (t) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    const now = () => Date.parse('2026-12-23T10:02:05Z');
    const shown = (since, ...away) => { const node = elapsedSince(since, ...away); return node === null ? null : words(node); };
    assert.equal(shown('2026-12-23T10:00:00Z', undefined, now), '· 2 min 5 s');
    assert.equal(shown('2026-12-23T10:00:00Z', 65000, now), '· 1 min 0 s');
    assert.equal(shown('2026-12-23T10:00:00Z', 600000, now), '· 0 s');
    assert.equal(shown('2026-12-23T10:00:00Z', null, now), null);
    assert.equal(shown('not a time', 0, now), null);
});
test('a message says which chat it waits for, with the way to what it waits on', () => {
    const waiting = app({ waiting: { main: 'chat-taxes' } });
    const line = chats.waitingWords(waiting, 'chat-taxes');
    assert.equal(words(line), 'Waiting for the agent to finish in “Taxes”Open that chat');
    press(line, 'Open that chat');
    assert.deepEqual(waiting.did, [['navigate', 'chat', 'chat-taxes']]);
    // Whether that run waits for the answer isn't known: what's said is so either way.
    for (const [id, name] of [['main', 'the main chat'], ['chat-taxes', '“Taxes”']])
        assert.equal(words(chats.waitingWords(app({ pending: [asks('a', id)], turns: { [id]: 'working' } }), id)), `The agent asks you something in ${name}. Your message goes once it’s done there.Review`);
    // Its chat was deleted, and its run is on its way out: there's nowhere to go.
    assert.equal(words(chats.waitingWords(app(), 'chat-gone')), 'Waiting for the agent to finish in a side chat');
});
test('what’s asked in other chats is said in this one, once, and not for a chat that’s gone', () => {
    const said = more => { const line = chats.askedElsewhere(app(more)); return line === null ? null : words(line); };
    const taxes = asks('a', 'chat-taxes'), garden = asks('b', 'chat-garden'), main = asks('c', 'main');
    assert.equal(said({ pending: [main] }), null, 'it’s in this one');
    assert.equal(said({ pending: [taxes, main] }), 'Hatchling needs your answer in “Taxes”.Review');
    assert.equal(said({ pending: [taxes, asks('d', 'chat-taxes')] }), 'Hatchling needs your answer in “Taxes”.Review', 'one chat, however much it asks');
    assert.equal(said({ pending: [taxes, garden] }), 'Hatchling needs your answer in “Taxes” and one more chat.Review');
    assert.equal(said({ chatId: 'chat-other', pending: [taxes, garden, main] }), 'Hatchling needs your answer in “Taxes” and 2 more chats.Review');
    assert.equal(said({ pending: [taxes], waiting: { main: 'chat-taxes' } }), null, 'said where the message waits for it');
    assert.equal(said({ pending: [asks('e', 'chat-gone')] }), null);
    assert.equal(chats.askedElsewhere({ ...app({ pending: [taxes] }), sideChats: undefined }), null);
});
test('a side chat’s request names its chat among what waits for the owner', () => {
    const details = needsYou(app({ pending: [asks('a', 'chat-taxes'), asks('b', 'main')] })).map(({ detail }) => /In “Taxes”\.$/u.test(detail));
    assert.deepEqual(details, [true, false]);
});
test('what a delete takes names what wasn’t sent, and what stays', () => {
    const left = (unsent = 0, unsure = 0) => ({ unsent: Array(unsent).fill({}), unsure: Array(unsure).fill({}) });
    const goes = (unsent, hasDraft, unsure) => /on all your devices(.*?)\. If/u.exec(words(chats.deletedWords(left(unsent, unsure), hasDraft)))[1];
    assert.deepEqual([goes(0, false), goes(0, true), goes(1, true), goes(3, false)], ['', ', and what you’ve written and not sent', ', the message you haven’t sent yet, and what’s in its message box', ', and the 3 messages you haven’t sent yet']);
    // One that may have arrived isn't said to be unsent.
    const unsure = ', and what you sent that may not have arrived';
    assert.deepEqual([goes(0, false, 1), goes(0, true, 1), goes(1, true, 1)], [unsure, `, what you’ve written and not sent${unsure}`, `, the message you haven’t sent yet, what’s in its message box${unsure}`]);
    // It's the same whatever the chat shares now, as it may have been otherwise before (WO-082).
    assert.match(words(chats.deletedWords(left(), false)), /What goes: .* If it was ever separate, what was kept for this chat alone goes too\.What stays: what Hatchling remembers for all your chats, also what it learned here while this chat shared, the schedules you asked for, and files Hatchling made\. What you decided in it stays too, without its words if it was separate then or is now\. What scheduled work or a follow-up from here was sent and answered stays for up to 7 days\. A backup made before still has the chat\.$/u);
});
test('a delete names the schedules that answer in the chat, and cancels them unless the owner says otherwise (#1494)', () => {
    const its = count => Array.from({ length: count }, (_, at) => ({ id: `sch-${at}`, called: `Task ${at + 1}`, when: 'Every day at 09:00 (UTC)' }));
    const told = [];
    const shown = count => chats.deletedSchedules(its(count), isOn => { told.push(isOn); });
    assert.equal(shown(0), null, 'with none, it’s as it always was');
    const rows = node => everything(node).filter(one => one.tagName === 'li').map(words);
    const task = at => `Task ${at}Every day at 09:00 (UTC)`;
    assert.deepEqual([1, 3, 4, 40].map(count => rows(shown(count))), [[task(1)], [task(1), task(2), task(3)], [task(1), task(2), task(3), 'and 1 more'], [task(1), task(2), task(3), 'and 37 more']]);
    assert.match(words(shown(1)), /^This schedule answers in it:.*Cancel it tooIf you keep it, this chat comes back, empty, with the next answer\.$/u);
    assert.match(words(shown(4)), /^These 4 schedules answer in it:.*Cancel them tooIf you keep them, this chat comes back, empty, with the next answer\.$/u);
    const box = everything(shown(2)).find(one => one.tagName === 'input');
    assert.equal(box.checked ?? box.getAttribute('checked') !== null, true, 'on till the owner says otherwise');
    assert.deepEqual(told, []);
    for (const isOn of [false, true]) {
        box.checked = isOn;
        box.handlers.get('change')({});
    }
    assert.deepEqual(told, [false, true]);
    assert.match(words(chats.deletedSchedules(null, () => { })), /^Hatchling couldn’t read which schedules answer in this chat\./u);
    const left = { unsent: [], unsure: [] };
    assert.match(words(chats.deletedWords(left, false, true)), /while this chat shared, the schedules you don’t cancel, and files/u);
});
test('deleting a chat asks by the schedules it has now, and cancels only those shown', async (t) => {
    globalThis.requestAnimationFrame = run => { run(0); };
    t.after(() => { delete globalThis.requestAnimationFrame; });
    const its = [{ id: 'sch-1', called: 'Call Ines', when: 'Every day at 09:00 (UTC)' }, { id: 'sch-2', called: 'Rates', when: 'Every day at 10:00 (UTC)' }];
    const pressDelete = ctx => everything(renderSidebar(ctx)).filter(one => one.tagName === 'button' && words(one) === 'Delete chat').at(-1).handlers.get('click')({ preventDefault() { }, stopPropagation() { }, currentTarget: null });
    const ask = async (more, answer = () => { }) => {
        const ctx = app();
        const did = [];
        Object.assign(ctx, { run: () => assert.fail('it goes by its port'), forgetChat: id => { did.push(['forgot', id]); }, toast: (...said) => { did.push(said); } });
        Object.assign(ctx.sideChats, { refresh: () => { did.push('read'); return Promise.resolve(); }, mayHave: () => true, schedules: () => its, remove: (...what) => { did.push(['remove', ...what]); return Promise.resolve({ ok: true, message: 'Side chat deleted.' }); } }, more);
        ctx.dialogs.confirm = (title, said, go, { detail }) => { did.push(title); answer(detail); go(); };
        // Pressed twice, it's asked once.
        pressDelete(ctx);
        pressDelete(ctx);
        await new Promise(resolve => setImmediate(resolve));
        return did;
    };
    const asked = await ask({});
    const id = asked.find(one => one[0] === 'remove')[1];
    assert.deepEqual(asked, ['read', asked[1], ['remove', id, ['sch-1', 'sch-2']], ['Side chat deleted.', false], ['forgot', id]]);
    const keeps = await ask({}, detail => {
        const box = everything(detail).find(one => one.tagName === 'input');
        box.checked = false;
        box.handlers.get('change')({});
    });
    assert.deepEqual(keeps[2], ['remove', id, []]);
    assert.deepEqual((await ask({ schedules: () => null }))[2], ['remove', id, []], 'what isn’t known isn’t cancelled');
    assert.deepEqual(await ask({ mayHave: () => false }), ['read'], 'it went meanwhile');
    const refused = await ask({ remove: () => Promise.resolve({ ok: false, message: 'No.' }) });
    assert.deepEqual(refused.at(-1), ['No.', true], 'nothing of it is let go of');
    // Before it's asked for, the owner is told which chats use it (#1494).
    let says;
    await ask({ usedBy: of => of === id ? ['chat-work', 'chat-trip'] : assert.fail('of another chat') }, detail => { says = words(detail); });
    assert.match(says, /You let “chat-work” and “chat-trip” use this chat, and that ends\. What was remembered there from here stays there\./u);
    await ask({}, detail => { says = words(detail); });
    assert.doesNotMatch(says, /You let/u);
});
test('that a chat’s delete is about to be asked about shows at once, is said when it takes a while, and isn’t asked once the owner went on to something else', async (t) => {
    globalThis.requestAnimationFrame = run => { run(0); };
    const page = { ...globalThis.document };
    t.after(() => { delete globalThis.requestAnimationFrame; Object.assign(globalThis.document, page); });
    const nameOf = (title, node) => everything(node).filter(one => one.tagName === 'summary' && one.getAttribute('aria-label') === `Manage chat ${title}`);
    const busy = node => ['Taxes', 'Garden'].filter(title => nameOf(title, node).some(one => one.getAttribute('aria-busy') === 'true'));
    const said = node => everything(node).filter(one => one.getAttribute?.('role') === 'status').map(words).join('');
    /** Presses “Delete chat” of Garden, and has the owner do `meanwhile` before Hatchling answers: whether they're asked. */
    const isAsked = async (meanwhile) => {
        const ctx = app();
        mock.timers.enable({ apis: ['setTimeout'] });
        const drawn = [];
        let answers;
        ctx.render = () => { drawn.push(busy(renderSidebar(ctx))); };
        Object.assign(ctx.sideChats, { refresh: () => new Promise(resolve => { answers = resolve; }), mayHave: () => true, schedules: () => [] });
        ctx.dialogs.confirm = title => { ctx.did.push(title); };
        everything(renderSidebar(ctx)).filter(one => one.tagName === 'button' && words(one) === 'Delete chat').at(-1).handlers.get('click')({ preventDefault() { }, stopPropagation() { }, currentTarget: null });
        assert.deepEqual(drawn, [['Garden']], 'its own row alone, at once');
        assert.equal(said(renderSidebar(ctx)), '', 'an answer that comes at once is all there is to hear');
        await meanwhile(ctx);
        answers();
        await new Promise(resolve => setImmediate(resolve));
        assert.deepEqual(drawn.at(-1), [], 'and no longer');
        assert.equal(said(renderSidebar(ctx)), '');
        Object.assign(globalThis.document, page);
        mock.timers.reset();
        return ctx.did.length === 1;
    };
    assert.equal(await isAsked(ctx => {
        mock.timers.tick(100);
        assert.equal(said(renderSidebar(ctx)), 'Looking up which schedules answer in “Garden”.');
    }), true);
    assert.equal(await isAsked(ctx => { ctx.ui.chatId = 'chat-taxes'; }), false, 'another chat');
    assert.equal(await isAsked(ctx => { ctx.ui.route = 'settings'; }), false, 'another page');
    /** The page has one thing open, which `matches` these, as a browser says. */
    const opens = (...matches) => () => { globalThis.document.querySelector = what => what.split(', ').some(one => matches.includes(one)) ? {} : null; };
    assert.equal(await isAsked(opens('dialog', 'dialog[open]', 'dialog:modal')), false, 'a dialog');
    assert.equal(await isAsked(opens('details.menu', 'details.menu[open]')), false, 'a menu');
    assert.equal(await isAsked(opens('dialog', 'dialog[open]')), true, 'the side panel is a dialog too, and stays open beside the chat');
    assert.equal(await isAsked(() => { globalThis.document.activeElement = { matches: what => what.split(', ').includes('textarea') }; }), false, 'a box they write in');
});
test('one deleted on another device is told, with what wasn’t sent in it held till it’s copied or let go', async (t) => {
    const none = app(), some = app();
    chats.deletedElsewhere(none, 'Taxes', { unsent: '  \n', unsure: '' }, false);
    assert.deepEqual(none.did, [['toast', '“Taxes” was deleted on another device.']]);
    let taken = null, isRefused = true;
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: text => { taken = text; return isRefused ? Promise.reject(new Error('no')) : Promise.resolve(); } } });
    t.after(() => { delete navigator.clipboard; });
    let body = null;
    const { open } = some.dialogs;
    some.dialogs.open = (title, content) => { body = content; return open(title, content); };
    chats.deletedElsewhere(some, 'Taxes', { unsent: 'And then', unsure: '' }, false);
    assert.equal(some.did[0][1], '“Taxes” was deleted');
    assert.match(some.did[0][2], /^It was deleted on another device\. What you hadn’t sent in it is only here now/u);
    assert.deepEqual(some.did.slice(1), [['held', true]]);
    // Leaving the page would lose them, and nothing in the other app.
    assert.deepEqual([some, none].map(chats.holdsUnsent), [true, false]);
    const box = everything(body).find(one => one.tagName === 'textarea');
    assert.deepEqual([box.value, box.getAttribute('autofocus')], ['And then', ''], 'what’s still being typed goes there, and changes nothing');
    box.select = () => { some.did.push(['selected']); };
    press(body, 'Copy');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual([taken, ...some.did.slice(2).map(([what]) => what)], ['And then', 'selected', 'toast'], 'not copied, it stays held');
    // Copied by the owner's own keys, a part of it isn't it.
    for (const [from, to] of [[0, 3], [4, 8], [3, 3]]) {
        Object.assign(box, { selectionStart: from, selectionEnd: to });
        box.handlers.get('copy')({});
    }
    assert.deepEqual([some.did.length, chats.holdsUnsent(some)], [4, true]);
    isRefused = false;
    press(body, 'Copy');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(some.did.slice(4), [['selected'], ['held', false], ['toast', 'Copied']], 'the words stay in sight until the owner closes them');
    assert.equal(chats.holdsUnsent(some), false);
    // Two chats' words at once, each let go by itself: one copied whole by the owner's keys, one discarded.
    const boxes = ['One', 'Two'].map(said => { chats.deletedElsewhere(some, said, { unsent: said, unsure: '' }, false); return body; });
    const first = everything(boxes[0]).find(one => one.tagName === 'textarea');
    Object.assign(first, { selectionStart: 0, selectionEnd: 3 });
    first.handlers.get('copy')({});
    assert.deepEqual([some.did.at(-1), chats.holdsUnsent(some)], [['held', false], true]);
    press(boxes[1], 'Discard');
    assert.deepEqual([some.did.at(-1), chats.holdsUnsent(some)], [['closed'], false]);
});
test('what may have arrived in a deleted chat is given apart from what wasn’t sent', async (t) => {
    let taken = null, body = null;
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: text => { taken = text; return Promise.resolve(); } } });
    t.after(() => { delete navigator.clipboard; });
    const told = left => {
        const ctx = app(), { open } = ctx.dialogs;
        ctx.dialogs.open = (title, content) => { body = content; return open(title, content); };
        chats.deletedElsewhere(ctx, 'Taxes', left, false);
        return { ctx, said: ctx.did[0][2], boxes: everything(body).filter(one => one.tagName === 'textarea') };
    };
    const seen = ({ boxes }) => boxes.map(box => [box.getAttribute('aria-label'), box.value]);
    const alone = told({ unsent: ' ', unsure: 'Pay the bill' });
    assert.match(alone.said, /^It was deleted on another device\. What you sent last may have arrived: Hatchling hadn’t said\. It’s only here now\. Copy it/u);
    assert.deepEqual(seen(alone), [['What may have arrived', 'Pay the bill']]);
    const both = told({ unsent: 'And then', unsure: 'Pay the bill' });
    assert.match(both.said, /^It was deleted on another device\. What you hadn’t sent in it is only here now, and so is what may have arrived: Hatchling hadn’t said\. Copy it/u);
    assert.deepEqual(seen(both), [['What you hadn’t sent', 'And then'], ['What may have arrived', 'Pay the bill']]);
    // One box copied whole isn't the other.
    const byKeys = box => { Object.assign(box, { selectionStart: 0, selectionEnd: box.value.length }); box.handlers.get('copy')({}); };
    byKeys(both.boxes[1]);
    assert.deepEqual([both.ctx.did.at(-1), chats.holdsUnsent(both.ctx)], [['held', true], true]);
    byKeys(both.boxes[0]);
    assert.deepEqual([both.ctx.did.at(-1), chats.holdsUnsent(both.ctx)], [['held', false], false]);
    const pressed = told({ unsent: 'And then', unsure: 'Pay the bill' });
    pressed.boxes[0].select = () => undefined;
    press(body, 'Copy');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual([taken, chats.holdsUnsent(pressed.ctx)], ['And then\n\nPay the bill', false]);
});
test('one the owner deleted here, though nothing answered, isn’t blamed on another device', () => {
    const none = app(), some = app();
    chats.deletedElsewhere(none, 'Taxes', { unsent: '', unsure: '' }, true);
    assert.deepEqual(none.did, [['toast', '“Taxes” was deleted.']]);
    chats.deletedElsewhere(some, 'Taxes', { unsent: 'And then', unsure: '' }, true);
    assert.match(some.did[0][2], /^It was deleted, as you asked\. What you hadn’t sent in it is only here now/u);
});
test('a side chat with nothing in it says what’s so of what Hatchling remembers', () => {
    const at = app({ chatId: 'chat-taxes' });
    const [, said] = chats.sideChatStart(at);
    assert.match(said, /What you tell it about yourself here may be remembered at once\. It doesn’t look back over this chat later, so ask it to remember what matters\./u);
    assert.doesNotMatch(said, /by itself/u);
    at.sideChats.sharing = () => 'separate';
    const [title, apart] = chats.sideChatStart(at);
    assert.equal(title, 'Kept to itself');
    assert.match(apart, /isn’t given anything from your other chats or its memory here\. .* goes when you delete it\. .* All chats use the same computer and browser\.$/u);
    // One that may use others says which, and claims nothing of keeping them out (#1494).
    at.sideChats.uses = id => id === 'chat-taxes' ? ['main', 'chat-garden'] : [];
    const [others, may] = chats.sideChatStart(at);
    assert.equal(others, 'Kept to itself, and may use others');
    assert.match(may, /^Hatchling can also look in “main” and “chat-garden” here, as you picked\. It only reads there\. .* goes when you delete it\. .* All chats use the same computer and browser\.$/u);
    assert.doesNotMatch(may, /isn’t given/u);
});
test('while a chat’s message waits for another’s run, the panel shows the run that’s on', () => {
    const thread = (id, chatId) => ({ id, chatId, state: 'running', name: id, title: id, subtitle: '', statusTitle: `At ${id}`, time: '', currentAction: '', nodes: [] });
    const at = app({ turns: { main: 'working', 'chat-taxes': 'working' }, waiting: { main: 'chat-taxes' } });
    Object.assign(at.state, { threads: [thread('waits', 'main'), thread('works', 'chat-taxes')], settings: { name: 'Hatchling' }, avatar: null, artifacts: [], jobs: [] });
    Object.assign(at.ui, { contextTab: 'activity', contextScroll: new Map() });
    at.approvals.requests = [];
    assert.equal(statusShown(at), 'At works');
    at.sideChats = undefined;
    assert.equal(statusShown(at), 'At waits', 'the demo says the first');
});
test('what only the main chat takes is said, with the way there', () => {
    for (const [what, title] of [['files', 'Files go in the main chat'], ['call', 'Calls are in the main chat']]) {
        const ctx = app({ chatId: 'chat-taxes' });
        chats.onlyInMain(ctx, what);
        assert.deepEqual([ctx.did[0][1], ctx.did[0][3], ctx.did[1]], [title, 'Open Main chat', ['navigate', 'chat', 'main']]);
    }
    const is = (id, more = {}) => chats.isSideChat({ ...app(), ...more }, id);
    assert.deepEqual([is('chat-taxes'), is('main'), is('chat-gone'), is('chat-taxes', { sideChats: undefined })], [true, false, false, false]);
});
test('a chat the app doesn’t know yet says why, and keeps what was written', () => {
    const said = more => words(chats.unknownChat(app({ chatId: 'chat-far', ...more })));
    assert.match(said({ list: { kind: 'unread' } }), /^Opening this chatGetting your side chats\.$/u);
    assert.match(said({ list: { kind: 'unread' }, connection: 'offline', draft: 'Half' }), /This chat isn’t here yetIt shows here once Hatchling’s connected\. What you’ve written in it is kept\.Open Main chat/u);
    const failed = app({ list: { kind: 'failed', why: 'It can’t be read.' } });
    const page = chats.unknownChat(failed);
    assert.match(words(page), /This chat can’t be shown nowIt can’t be read\.Try againOpen Main chat/u);
    press(page, 'Try again');
    press(page, 'Open Main chat');
    assert.deepEqual(failed.did, [['refresh'], ['navigate', 'chat', 'main']]);
});
test('what the agent does is the run that’s on, not the message that waits for it', () => {
    const thread = (id, chatId) => ({ id, chatId, state: 'running', title: id, statusTitle: id, currentAction: '', nodes: [] });
    const state = { ...app().state, threads: [thread('waits', 'main'), thread('works', 'chat-taxes')] };
    assert.equal(agentStatus(state, { kind: 'ready', detail: '' }, [], null, id => id === 'main').threadId, 'works');
    assert.equal(agentStatus(state, { kind: 'ready', detail: '' }).threadId, 'waits');
});
test('back after a break, the status doesn’t say that nothing runs while a run may', () => {
    const thread = { id: 'was', chatId: 'main', state: 'interrupted', name: 'was', statusTitle: 'Not known now', subtitle: 'Nothing heard of it since the connection was lost.' };
    const state = { ...app().state, chats: [{ id: 'main' }, { id: 'chat-taxes' }], threads: [thread], browserTasks: [], turn: 'idle' };
    const at = isUnheard => agentStatus(state, { kind: 'ready', detail: '' }, [], null, () => false, isUnheard);
    const { label, kind, threadId } = at(id => id === 'main');
    assert.deepEqual([label, kind, threadId], ['Not known now', 'waiting', 'was']);
    assert.equal(at(() => false).label, 'Connected');
    // What's done in that chat already isn't what isn't known.
    const endedAt = '2026-12-26T10:00:00Z';
    const done = { ...thread, id: 'done', state: 'completed', statusTitle: 'Answered' }, over = { ...thread, id: 'over', statusTitle: 'Over', endedAt };
    assert.equal(agentStatus({ ...state, threads: [done, over, thread] }, { kind: 'ready', detail: '' }, [], null, () => false, () => true).threadId, 'was');
    // What was asked there may be too old to be among the threads.
    const none = agentStatus({ ...state, threads: [done] }, { kind: 'ready', detail: '' }, [], null, () => false, id => id === 'chat-taxes');
    assert.deepEqual([none.label, none.kind, none.threadId], ['Not known now', 'waiting', null]);
    // Nor is it said who drives a browser that nothing is heard of, while one that is comes first.
    const drives = (id, was) => agentStatus({ ...state, threads: [thread, { id, state: was, statusTitle: '', subtitle: '' }], browserTasks: [{ id: 'web', chatId: 'main', state: 'running', controller: 'user', statusTitle: 'You have control', step: '' }] }, { kind: 'ready', detail: '' }, [], null, () => false, () => true).label;
    assert.deepEqual([drives('browser:web', 'interrupted'), drives('browser:web', 'completed'), drives('browser:other', 'interrupted')], ['Not known now', 'Waiting for you', 'Waiting for you']);
    // Work that's seen comes first.
    const works = { ...thread, id: 'works', chatId: 'chat-taxes', state: 'running', statusTitle: 'Thinking' };
    assert.equal(agentStatus({ ...state, threads: [thread, works] }, { kind: 'ready', detail: '' }, [], null, () => false, id => id === 'main').threadId, 'works');
});
