// Block for good, on a site's card and on its row in Permissions, and the list
// with Unblock there (WO-077): what offers it, and that what it covers is said
// before it's made.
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
    listeners = new Map();
    dataset = {};
    classList = { add() { }, toggle() { }, contains: () => false };
    style = { setProperty() { } };
    constructor(tag) { super(); this.tagName = tag; }
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, run) { this.listeners.set(name, run); }
}
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.HTMLDetailsElement = class extends FakeElement {
};
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: () => null, querySelector: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { askToBlock, hostBlocked, isBlocked, offersBlock, siteOf } = await import('../../dist/app/features/approvals/block-site.js');
const { renderTaskApprovalQueue } = await import('../../dist/app/features/approvals/surfaces.js');
const { permissionsTab } = await import('../../dist/app/features/settings/permissions.js');
const texts = node => node instanceof FakeText ? [node.data] : node.childNodes.flatMap(texts);
const said = node => texts(node).join(' ');
const all = node => node instanceof FakeElement ? [node, ...node.childNodes.flatMap(all)] : [];
const buttons = node => all(node).filter(each => each.tagName === 'button');
const press = (node, label) => buttons(node).find(each => said(each) === label).listeners.get('click')();
const card = (more = {}) => ({ id: 'c1', revision: 1, chatId: 'main', threadId: '', kind: 'tool', title: 't', description: 'd', resource: 'r', detail: 'x', scopes: ['once', 'task', 'day', 'always'], grantKey: 'web.visit:https://www.shop.example:8443', status: 'pending', time: '09:00', report: '', fields: [], ...more });
function context(blockedSites, request = card(), more = {}) {
    const ran = [];
    const confirms = [];
    return {
        ran, confirms,
        ui: { chatId: 'main' },
        state: { mode: 'live', chats: [{ id: 'main', archived: false }], settings: {}, websitePermissions: [], signedInSites: [] },
        blocks: blockedSites === undefined ? undefined : { blocked: () => blockedSites, refresh: () => Promise.resolve() },
        delivery: { connection: { kind: 'ready' } },
        approvals: { notices: () => [], pending: () => [request], state: () => undefined },
        dialogs: { confirm: (title, description, action, options) => confirms.push({ title, description, action, options }) },
        run: command => { ran.push(command); return Promise.resolve({ ok: true, message: '' }); },
        render() { },
        ...more,
    };
}
const READ = { kind: 'read', sites: [] };
test('the host that is said is the one the broker blocks: its own table of spellings', () => {
    for (const [site, host] of [
        ['https://shop.example', 'shop.example'],
        ['https://shop.example:8443', 'shop.example'],
        ['https://www.shop.example', 'shop.example'],
        ['https://www.www.shop.example', 'www.shop.example'],
        ['https://www.example', 'www.example'],
        ['https://wwwshop.example', 'wwwshop.example'],
        ['https://mail.shop.example', 'mail.shop.example'],
        ['shop.example', null],
        ['', null],
    ])
        assert.equal(hostBlocked(site), host, site);
});
test('only a site’s card offers it, and only where the broker keeps a list', () => {
    assert.deepEqual(offersBlock(context(READ), card()), { site: 'https://www.shop.example:8443', host: 'shop.example' });
    // A page with a warning is a site's card too, though it can be allowed once alone.
    assert.notEqual(offersBlock(context(READ), card({ scopes: ['once'] })), null);
    for (const grantKey of [undefined, 'memory:any', 'page.read:https://shop.example', 'web.visit:', 'web.visit:shop.example'])
        assert.equal(offersBlock(context(READ), card({ grantKey })), null, String(grantKey));
    assert.equal(siteOf(card({ grantKey: undefined })), null);
    for (const blocked of [undefined, { kind: 'loading' }, { kind: 'off' }, { kind: 'unreadable' }])
        assert.equal(offersBlock(context(blocked), card()), null, blocked?.kind);
});
test('on the card it stands under the scope, not among the answers, and a press asks first: nothing is blocked yet', () => {
    const ctx = context(READ);
    const drawn = renderTaskApprovalQueue(ctx);
    const part = name => all(drawn).find(each => each.getAttribute('class') === name);
    assert.deepEqual(buttons(part('task-approval-actions')).map(said), ['Deny', 'Allow always', 'Allow for 24 hours', 'Allow for task', 'Allow once']);
    const last = part('task-approval-details').children.at(-1);
    assert.equal(said(last), 'Block for good', 'after the scope’s text');
    assert.match(buttons(last)[0].getAttribute('class'), /\blink\b/, 'quiet');
    // A press meant for another request, or for what stood there before, isn't one on it.
    assert.equal(last.dataset.answers, 'block 1 c1');
    press(drawn, 'Block for good');
    assert.deepEqual(ctx.ran, []);
    const [asked] = ctx.confirms;
    assert.equal(asked.title, 'Block shop.example for good?');
    assert.match(asked.description, /shop\.example and every name under it, on every port/);
    assert.match(asked.description, /when you take control/);
    assert.match(said(asked.options.detail), /^This blocks all of shop\.example: the www\. at the front of the address is left off\..*search result can still quote.*service Hatchling is set up to use isn’t affected.*unblock it in Permissions/);
    asked.action();
    assert.deepEqual(ctx.ran, [{ type: 'permission.website', host: 'https://www.shop.example:8443', policy: 'block' }], 'the site as its card shows it');
    assert.ok(!said(renderTaskApprovalQueue(context({ kind: 'off' }))).includes('Block for good'));
});
test('it can’t be pressed while the card’s answers can’t', () => {
    const off = ctx => buttons(renderTaskApprovalQueue(ctx)).find(each => said(each) === 'Block for good').getAttribute('disabled') !== null;
    assert.equal(off(context(READ)), false);
    assert.equal(off(context(READ, card(), { delivery: { connection: { kind: 'offline' } } })), true);
    assert.equal(off(context(READ, card(), { state: { mode: 'live', chats: [{ id: 'main', archived: true }], settings: {} } })), true);
    for (const [phase, closed] of [['submitting', true], ['checking', true], ['unknown', true], ['error', false]])
        assert.equal(off(context(READ, card(), { approvals: { notices: () => [], pending: () => [card()], state: () => ({ phase, detail: '' }) } })), closed, phase);
});
const NAV = { detail: 'websites', open() { }, refresh() { } };
test('Permissions lists what is blocked, says what each covers, and lifts it once asked', () => {
    const ctx = context({ kind: 'read', sites: [{ host: 'shop.example', blockedAt: '2026-12-23T12:00:00Z' }] });
    const page = permissionsTab(ctx, NAV);
    assert.match(said(page), /Websites you've blocked.*shop\.example.*And every name under it · since .*23/);
    press(page, 'Unblock');
    assert.deepEqual(ctx.ran, []);
    assert.equal(ctx.confirms[0].title, 'Unblock shop.example?');
    assert.match(ctx.confirms[0].description, /What you allowed there before doesn’t come back\. A kept sign-in stays; delete it under Signed-in sites\./);
    ctx.confirms[0].action();
    assert.deepEqual(ctx.ran, [{ type: 'permission.website', host: 'shop.example', policy: 'ask' }]);
});
test('with none blocked it says how, with an unreadable list that no site opens, and without a list nothing', () => {
    const page = blocked => said(permissionsTab(context(blocked), NAV));
    assert.match(page(READ), /No sites yet\..*open Review scope on its request and choose Block for good/);
    assert.match(page({ kind: 'unreadable' }), /can’t read the list.*can’t open any website until it can.*hatchling-broker doctor/);
    for (const blocked of [undefined, { kind: 'loading' }, { kind: 'off' }])
        assert.ok(!page(blocked).includes('blocked'), blocked?.kind);
});
test('an address without a www. says nothing of one', () => {
    const ctx = context(READ);
    askToBlock(ctx, { site: 'https://a.example', host: 'a.example' });
    assert.equal(ctx.confirms[0].options.danger, true);
    assert.equal(ctx.confirms[0].options.label, 'Block for good');
    assert.match(said(ctx.confirms[0].options.detail), /^It holds for web pages/);
});
const LISTED = { kind: 'read', sites: [{ host: 'shop.example', blockedAt: '2026-12-23T12:00:00Z' }] };
test('what the list covers is its hosts and the names under them', () => {
    for (const [host, covered] of [['shop.example', true], ['m.shop.example', true], ['notshop.example', false], ['example', false]])
        assert.equal(isBlocked(context(LISTED), host), covered, host);
    for (const blocked of [undefined, READ, { kind: 'unreadable' }])
        assert.equal(isBlocked(context(blocked), 'shop.example'), false);
});
const OWN = { websitePermissions: [{ host: 'https://a.example:8443', policy: 'allow', grant: { scope: 'always', madeAt: '2026-12-01T00:00:00Z', endsAt: null, covering: true } }], signedInSites: [{ id: 'p1', sites: ['b.example:443', 'idp.example:443'], signedIn: true, lastUsed: 'today', signIns: [] }] };
const own = (blocked, detail) => {
    const ctx = context(blocked);
    Object.assign(ctx.state, OWN);
    let refreshed = 0;
    const page = permissionsTab(ctx, { detail, open() { }, refresh() { refreshed += 1; } });
    return { ctx, page, refreshed: () => refreshed };
};
test('a site you allowed or signed in to is blocked from its row, once asked, and the page is drawn again', async () => {
    for (const [detail, site, host] of [['websites', 'https://a.example:8443', 'a.example'], ['signed-in', 'https://b.example:443', 'b.example']]) {
        const { ctx, page, refreshed } = own(READ, detail);
        press(page, 'Block for good');
        assert.deepEqual(ctx.ran, []);
        assert.equal(ctx.confirms[0].title, `Block ${host} for good?`);
        ctx.confirms[0].action();
        assert.deepEqual(ctx.ran, [{ type: 'permission.website', host: site, policy: 'block' }]);
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(refreshed(), 1, detail);
    }
});
test('a row offers no block where the broker keeps no list, or once the site is blocked, which a sign-in’s row says', () => {
    const offers = (blocked, detail) => buttons(own(blocked, detail).page).some(each => said(each) === 'Block for good');
    for (const detail of ['websites', 'signed-in'])
        for (const blocked of [undefined, { kind: 'loading' }, { kind: 'off' }, { kind: 'unreadable' }])
            assert.equal(offers(blocked, detail), false, `${detail}: ${blocked?.kind}`);
    const listed = { kind: 'read', sites: [{ host: 'example', blockedAt: '2026-12-23T12:00:00Z' }] };
    assert.equal(offers(listed, 'websites'), false);
    assert.equal(offers(listed, 'signed-in'), false);
    assert.match(said(own(listed, 'signed-in').page), /Signed in · last used today · blocked for good/);
    assert.doesNotMatch(said(own(READ, 'signed-in').page), /blocked for good/);
});
test('opening Websites asks for the list again, and draws the page again only if it changed', async () => {
    const settled = () => new Promise(resolve => setImmediate(resolve));
    for (const [after, redrawn] of [[READ, 0], [LISTED, 1]]) {
        const ctx = context(READ);
        Object.assign(ctx.state, { artifacts: [], jobs: [] });
        let known = READ;
        let asked = 0;
        ctx.blocks = { blocked: () => known, refresh: () => { asked += 1; known = after; return Promise.resolve(); } };
        let refreshed = 0;
        const nav = { detail: '', open(detail) { this.detail = detail; }, refresh() { refreshed += 1; } };
        const row = buttons(permissionsTab(ctx, nav)).find(each => said(each).startsWith('Websites'));
        row.listeners.get('click')();
        assert.equal(nav.detail, 'websites');
        await settled();
        assert.equal(asked, 1);
        assert.equal(refreshed, redrawn);
        // Left before the answer, the page now open isn't drawn over.
        known = READ;
        row.listeners.get('click')();
        nav.detail = 'signed-in';
        await settled();
        assert.equal(refreshed, redrawn);
    }
});
