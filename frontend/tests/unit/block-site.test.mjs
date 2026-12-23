// Block for good, on a site's card, and the list with Unblock in Permissions
// (WO-077): what offers it, and that what it covers is said before it's made.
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
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: () => null, activeElement: null, body: null };
const { askToBlock, hostBlocked, offersBlock, siteOf } = await import('../../dist/app/features/approvals/block-site.js');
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
        blocks: blockedSites === undefined ? undefined : { blocked: () => blockedSites },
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
test('on the card it stands beside Deny, and a press asks first: nothing is blocked yet', () => {
    const ctx = context(READ);
    const drawn = renderTaskApprovalQueue(ctx);
    const labels = buttons(drawn).map(said);
    assert.equal(labels.indexOf('Block for good'), labels.indexOf('Deny') + 1, labels.join(', '));
    press(drawn, 'Block for good');
    assert.deepEqual(ctx.ran, []);
    const [asked] = ctx.confirms;
    assert.equal(asked.title, 'Block shop.example for good?');
    assert.match(asked.description, /shop\.example and every name under it, on every port/);
    assert.match(asked.description, /when you take control/);
    assert.match(said(asked.options.detail), /search result can still quote.*service Hatchling is set up to use isn’t affected.*unblock it in Permissions/);
    asked.action();
    assert.deepEqual(ctx.ran, [{ type: 'permission.website', host: 'https://www.shop.example:8443', policy: 'block' }], 'the site as its card shows it');
    assert.ok(!said(renderTaskApprovalQueue(context({ kind: 'off' }))).includes('Block for good'));
});
test('it can’t be pressed while the card’s answers can’t', () => {
    const off = ctx => buttons(renderTaskApprovalQueue(ctx)).find(each => said(each) === 'Block for good').getAttribute('disabled') !== null;
    assert.equal(off(context(READ)), false);
    assert.equal(off(context(READ, card(), { delivery: { connection: { kind: 'offline' } } })), true);
    assert.equal(off(context(READ, card(), { approvals: { notices: () => [], pending: () => [card()], state: () => ({ phase: 'submitting', detail: '' }) } })), true);
});
const NAV = { detail: 'websites', open() { }, refresh() { } };
test('Permissions lists what is blocked, says what each covers, and lifts it once asked', () => {
    const ctx = context({ kind: 'read', sites: [{ host: 'shop.example', blockedAt: '2026-12-23T12:00:00Z' }] });
    const page = permissionsTab(ctx, NAV);
    assert.match(said(page), /Websites you've blocked.*shop\.example.*And every name under it · since .*23/);
    press(page, 'Unblock');
    assert.deepEqual(ctx.ran, []);
    assert.equal(ctx.confirms[0].title, 'Unblock shop.example?');
    assert.match(ctx.confirms[0].description, /Nothing it was allowed there before comes back/);
    ctx.confirms[0].action();
    assert.deepEqual(ctx.ran, [{ type: 'permission.website', host: 'shop.example', policy: 'ask' }]);
});
test('with none blocked it says how, with an unreadable list that no site opens, and without a list nothing', () => {
    const page = blocked => said(permissionsTab(context(blocked), NAV));
    assert.match(page(READ), /No sites yet\..*choose Block for good on its request/);
    assert.match(page({ kind: 'unreadable' }), /can’t read the list.*can’t open any website until it can.*hatchling-broker doctor/);
    for (const blocked of [undefined, { kind: 'loading' }, { kind: 'off' }])
        assert.ok(!page(blocked).includes('blocked'), blocked?.kind);
});
test('asking to block from elsewhere says the same', () => {
    const ctx = context(READ);
    askToBlock(ctx, 'https://a.example', 'a.example');
    assert.equal(ctx.confirms[0].options.danger, true);
    assert.equal(ctx.confirms[0].options.label, 'Block for good');
});
