// A real install shows only what it can do (#611), and a message's Sent mark
// goes once it's answered (#586). Over a minimal DOM.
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
    classList = { add() { }, toggle() { }, contains: () => false };
    style = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener() { }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    remove() { }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.innerWidth = 1200;
globalThis.window = { innerWidth: 1200, addEventListener() { } };
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], querySelector: () => null, activeElement: null, body: null, getElementById: () => null };
const { renderSidebar } = await import('../../dist/app/app/navigation.js');
const { offersFilter, libraryNames, libraryView } = await import('../../dist/app/features/library/library.js');
const { permissionsTab } = await import('../../dist/app/features/settings/permissions.js');
/** Everything a node says: its text, and what its elements are labelled. */
const said = node => node instanceof FakeText ? [node.data] : [...(node.getAttribute?.('aria-label') ? [node.getAttribute('aria-label')] : []), ...node.childNodes.flatMap(said)];
const SIDE = { id: 'chat-1', title: 'Conversation', channelId: null, pinned: false, archived: false, unread: false };
const context = (mode, route) => ({
    ui: { route, chatId: 'main', libraryFilter: 'all', navSearch: '', navOpen: true, sideChatsOpen: true, connectorChatsOpen: true, showArchived: false, preparingChats: new Set(), fileImports: new Map(), navigationWidth: 240 },
    state: { mode, clock: '2026-12-07T00:00:00Z', chats: [{ ...SIDE, id: 'main', title: 'Main' }, SIDE], settings: { keepChatPanelVisible: true }, connectors: [], websitePermissions: [], signedInSites: [], artifacts: [], publications: [], jobs: [], permissions: [] },
    delivery: { connection: { kind: 'ready', detail: '' }, count: () => 0, attention: () => false },
    approvals: { pending: () => [] },
    ...(mode === 'live' ? { sideChats: { list: () => ({ kind: 'read' }), turn: () => 'idle', waitsFor: () => null, missed: () => null, sharing: () => 'shared' } } : {}),
});
test('a real install’s side chats can be added, renamed and deleted, and not pinned or archived yet, as the demo’s can', () => {
    const live = said(renderSidebar(context('live', 'chat')));
    assert.ok(live.includes('Conversation'), live.join(', '));
    const demo = said(renderSidebar(context('scripted', 'chat')));
    for (const control of ['Manage chat Conversation', 'New side chat', 'Rename chat', 'Delete chat'])
        assert.ok(live.includes(control) && demo.includes(control), control);
    for (const control of ['Pin', 'Archive chat', 'Show archived chats'])
        assert.ok(!live.includes(control) && demo.includes(control), control);
});
test('a real install’s Library lists only what it can hold', () => {
    const live = said(renderSidebar(context('live', 'library')));
    for (const shown of ['All artifacts', 'Documents', 'Images', 'Hide navigation'])
        assert.ok(live.includes(shown), shown);
    for (const hidden of ['Web artifacts', 'Videos', 'Podcasts', 'System files', 'Trash'])
        assert.ok(!live.includes(hidden), hidden);
    const demo = said(renderSidebar(context('scripted', 'library')));
    for (const shown of ['Web artifacts', 'Videos', 'Podcasts', 'System files', 'Trash'])
        assert.ok(demo.includes(shown), shown);
});
test('the Library leads to what was given to the agent only where there’s an inbox', () => {
    const inbox = {}, shown = (mode, more) => said(renderSidebar({ ...context(mode, 'library'), ...more }));
    assert.ok(shown('live', { inbox }).includes('Given to the agent'));
    assert.ok(shown('live', { inbox }).includes('From you'));
    for (const [mode, more] of [['live', {}], ['scripted', { inbox }]])
        assert.deepEqual(shown(mode, more).filter(words => /Given to the agent|From you/u.test(words)), [], mode);
    const at = (mode, more) => { const ctx = { ...context(mode, 'library'), ...more }; ctx.ui.libraryFilter = 'inbox'; return libraryView(ctx); };
    assert.equal(at('live', { inbox }), 'inbox');
    assert.deepEqual([at('live', {}), at('scripted', { inbox })], ['all', 'all'], 'a kept link opens everything instead');
});
test('a kept link to a list a real install lacks isn’t offered, so it opens everything', () => {
    assert.deepEqual(Object.keys(libraryNames).filter(filter => offersFilter(true, filter)), ['all', 'documents', 'images', 'inbox']);
    // The demo keeps no inbox.
    assert.deepEqual(Object.keys(libraryNames).filter(filter => !offersFilter(false, filter)), ['inbox']);
});
test('a real install’s Permissions has no Connectors row, and the demo’s does', () => {
    const nav = { detail: null, open() { }, refresh() { } };
    const live = said(permissionsTab(context('live', 'chat'), nav));
    assert.ok(live.includes('Websites'), live.join(', '));
    assert.ok(!live.includes('Connectors'));
    assert.ok(said(permissionsTab(context('scripted', 'chat'), nav)).includes('Connectors'));
});
