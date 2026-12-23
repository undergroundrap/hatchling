// What the app says of the owner's side chats (WO-078): the list and what
// each is at, what a message waits for, what asks for the owner elsewhere,
// and what a delete takes. Over a minimal DOM.
import test from 'node:test';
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
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, run, options) {
        if (options?.capture !== true)
            this.handlers.set(name, run);
    }
    querySelector() { return null; }
    querySelectorAll() { return []; }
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
const { needsYou } = await import('../../dist/app/features/notifications/needs.js');
const { agentStatus } = await import('../../dist/app/features/context/agent-status.js');
const CHATS = [['main', 'Main'], ['chat-taxes', 'Taxes'], ['chat-garden', 'Garden']].map(([id, title]) => ({ id, title, channelId: null, pinned: false, archived: false, unread: false }));
const asks = (id, chatId) => ({ id, chatId, title: `Ask ${id}`, description: `Ask ${id}`, status: 'pending', detail: '', askedAt: '' });
/** An app at `chatId`, of whose chats `more` says what they're at. */
function app({ chatId = 'main', list = { kind: 'read' }, waiting = {}, turns = {}, pending = [], connection = 'ready', draft = '', sides = CHATS } = {}) {
    const did = [];
    return {
        did,
        ui: { route: 'chat', chatId, draft, libraryFilter: 'all', navSearch: '', navOpen: true, sideChatsOpen: true, connectorChatsOpen: true, showArchived: false, preparingChats: new Set(), fileImports: new Map(), navigationWidth: 240 },
        state: { mode: 'live', turn: 'working', clock: '2026-12-23T00:00:00Z', chats: sides, settings: { keepChatPanelVisible: true }, threads: [], messages: [], purchases: [], connectors: [], memories: [], browserTasks: [] },
        delivery: { connection: { kind: connection, detail: '' }, count: () => 0, attention: () => false, entries: () => [], savedDrafts: () => [] },
        approvals: { pending: id => pending.filter(one => id === undefined || one.chatId === id) },
        sideChats: { list: () => list, turn: id => turns[id] ?? 'idle', waitsFor: id => waiting[id] ?? null, refresh: () => { did.push(['refresh']); return Promise.resolve(); }, mayHave: () => false, gone: () => [] },
        navigate: (...where) => { did.push(['navigate', ...where]); },
        toast: (...said) => { did.push(['toast', ...said]); },
        dialogs: { confirm: (title, said, go, more) => { did.push(['confirm', title, said, more.label]); go(); }, open: (title, body) => { did.push(['open', title, words(body)]); } },
    };
}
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
test('a chat that isn’t open says in the list that it waits for the owner, or works; one that only waits its turn doesn’t', () => {
    const marks = more => labels(renderSidebar(app(more))).filter(label => /Waiting for your answer|is working/u.test(label));
    assert.deepEqual(marks({ turns: { 'chat-taxes': 'working', 'chat-garden': 'working' }, waiting: { 'chat-garden': 'chat-taxes' } }), ['Hatchling is working']);
    assert.deepEqual(marks({ turns: { 'chat-taxes': 'awaiting' }, pending: [asks('a', 'chat-taxes')] }), ['Waiting for your answer']);
    assert.deepEqual(marks({ chatId: 'chat-taxes', turns: { 'chat-taxes': 'working' } }), []);
});
test('a message says which chat it waits for, with the way to what it waits on', () => {
    const waiting = app({ waiting: { main: 'chat-taxes' } });
    const line = chats.waitingWords(waiting, 'chat-taxes');
    assert.equal(words(line), 'Waiting for the agent to finish in “Taxes”Open that chat');
    press(line, 'Open that chat');
    assert.deepEqual(waiting.did, [['navigate', 'chat', 'chat-taxes']]);
    assert.equal(words(chats.waitingWords(app({ pending: [asks('a', 'main')] }), 'main')), 'Waiting for your answer in the main chatReview');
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
    const goes = (unsent, hasDraft) => /on all your devices(.*?)\. If/u.exec(words(chats.deletedWords(unsent, hasDraft)))[1];
    assert.deepEqual([goes(0, false), goes(0, true), goes(1, true), goes(3, false)], ['', ', and what you’ve written and not sent', ', and the message you haven’t sent yet', ', and the 3 messages you haven’t sent yet']);
    assert.match(words(chats.deletedWords(0, false)), /What stays: what you approved in it, what Hatchling remembers, the schedules you asked for, and files Hatchling made\. A backup made before still has the chat\.$/u);
});
test('one deleted on another device is told, with what wasn’t sent in it to copy', () => {
    const none = app(), some = app();
    chats.deletedElsewhere(none, 'Taxes', '  \n');
    assert.deepEqual(none.did, [['toast', '“Taxes” was deleted on another device.']]);
    chats.deletedElsewhere(some, 'Taxes', 'And then');
    assert.equal(some.did[0][1], '“Taxes” was deleted');
    assert.match(some.did[0][2], /What you hadn’t sent in it is only here now/u);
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
