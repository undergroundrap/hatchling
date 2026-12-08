// Settings' Usage over a fake DOM and usage port (#1022): limits, or a count
// toward them, that couldn't be read are said first, and the limits form then
// starts empty, says so, and sends only what the owner writes.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    classList = { toggle() { } };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { } }); }
}
/** What the form's fields hold when it's read. */
let written = {};
globalThis.Node = FakeNode;
globalThis.FormData = class {
    get(name) { return written[name] ?? ''; }
};
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { liveUsage, unreadNote } = await import('../../dist/app/features/settings/usage.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const NONE = { daily: null, monthly: null, dailySpend: null, monthlySpend: null };
const USAGE = {
    counted: true,
    days: [{ date: '2026-12-05', calls: 1, inputTokens: 900, outputTokens: 100, unreported: 0, cachedTokens: 0, costMicroUsd: 0 }],
    models: [],
    limits: NONE,
    spent: { today: 0, month: 0, monthOf: '', costToday: 0, costMonth: 0 },
    pricesOf: '',
    limitsUnread: false,
    spentUnread: false,
};
/** The Usage section for `usage`, over a port that records each set of limits. */
function section(usage) {
    const sent = [];
    const port = {
        current: () => ({ kind: 'read', usage }),
        setLimits: (limits) => { sent.push(limits); return Promise.resolve({ ok: true, message: 'Limits saved.' }); },
    };
    const ctx = { usage: port, toast: () => { } };
    return { root: liveUsage(ctx, () => { }), sent };
}
const statuses = root => findAll(root, element => element.tagName === 'p' && element.getAttribute('role') === 'status').map(text);
const form = root => findAll(root, element => element.tagName === 'form')[0];
const inputs = root => findAll(form(root), element => element.tagName === 'input').map(input => [input.getAttribute('name'), input.getAttribute('value')]);
test('limits that couldn\'t be read are said first, and the form starts empty and says it sets all four', () => {
    // Even from a broker that sent some: they're never shown as the owner's.
    const limits = { ...USAGE, limits: { daily: 500000, monthly: 9, dailySpend: 0, monthlySpend: 100000000 }, limitsUnread: true };
    const { root, sent } = section(limits);
    const said = statuses(root);
    assert.equal(said[0], unreadNote(limits), 'the usage group opens with it');
    assert.equal(said[1], 'Your limits couldn’t be read, so none is filled in here. Saving sets all four as you write them.');
    assert.equal(said.length, 2);
    assert.deepEqual(inputs(root), [['daily', ''], ['monthly', ''], ['dailySpend', ''], ['monthlySpend', '']]);
    // Saved, only what the owner wrote is sent.
    written = { dailySpend: '5' };
    form(root).fire('submit');
    written = {};
    assert.deepEqual(sent, [{ ...NONE, dailySpend: 5000000 }]);
});
test('a count that couldn\'t be read is said, in each meter too, and the limits that read are kept in the form', () => {
    const counted = { ...USAGE, limits: { ...NONE, daily: 500000, monthlySpend: 100000000 }, spentUnread: true };
    const { root } = section(counted);
    assert.deepEqual(statuses(root), [unreadNote(counted)]);
    assert.deepEqual(inputs(root), [['daily', '500K'], ['monthly', ''], ['dailySpend', ''], ['monthlySpend', '100']]);
    const used = findAll(root, element => element.getAttribute('class') === 'quota-used').map(text);
    assert.deepEqual(used.slice(0, 3), ['couldn’t be read · limit 500K tokens', 'couldn’t be read', 'couldn’t be read · limit $100']);
    assert.deepEqual(findAll(root, element => element.tagName === 'meter'), [], 'no meter reads as nothing spent');
});
test('usage that read says nothing of it', () => {
    const { root } = section({ ...USAGE, limits: { ...NONE, daily: 500000 } });
    assert.deepEqual(statuses(root), []);
    assert.ok(!text(root).includes('couldn’t'), text(root));
    assert.deepEqual(inputs(root)[0], ['daily', '500K']);
    assert.equal(findAll(root, element => element.tagName === 'meter').length, 1, 'the day\'s limit has its meter');
});
