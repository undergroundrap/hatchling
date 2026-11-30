// The owner's memory as one file (WO-059 slice 1): connected, the identity
// panel's MEMORY cover opens what Hatchling gives the agent about them, read
// from Hatchling each time, to read and download, never edit yet; its
// references are hidden. Over a minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.filter(node => node !== null && node !== undefined)); }
    prepend(...nodes) { this.childNodes.unshift(...nodes); }
    replaceChildren(...nodes) { this.childNodes = [...nodes]; }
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
    before = (...nodes) => { this.placedBefore.push(...nodes); };
    placedBefore = [];
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    remove() { }
    focus() { }
    fire(name) { return this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { }, target: this }); }
    set textContent(value) { this.childNodes = [new FakeText(String(value))]; }
    get textContent() { return text(this); }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { renderIdentity } = await import('../../dist/app/features/context/identity.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const flush = () => new Promise(resolve => setImmediate(resolve));
const DOCUMENT = '# Memory\n\n## About you\n\n- Pepper is the owner\'s cat. <!-- m:user/m2 -->\n- The owner lives in York. <!-- m:user/m1 -->\n';
/** The identity panel as `mode`, its memory port reading `read`. */
function panel({ mode = 'live', read = { kind: 'read', text: DOCUMENT, version: 'v1' }, newest = 'Nov 29, 2026', soul = false } = {}) {
    const asked = [];
    const toasts = [];
    const runs = [];
    const docks = [];
    const actions = new FakeElement('div');
    const port = {
        newest: () => newest,
        readDocument: () => { asked.push('document'); return Promise.resolve(read); },
        memoryDocument: () => read,
    };
    const memory = soul ? [{ id: 'identity-soul', kind: 'memory', title: 'SOUL', body: 'x', date: 'Sep 1', closeness: 0 }, { id: 'identity-memory', kind: 'memory', title: 'MEMORY', body: 'Sample.', date: 'Sep 2', closeness: 0 }] : [];
    const ctx = {
        state: { mode, memory, settings: { name: 'hatchling', vibe: '' } },
        memoryDetails: mode === 'live' ? port : undefined,
        toast: (message, error) => toasts.push([message, error]),
        run: (command) => { runs.push(command); return Promise.resolve({ ok: true, message: '' }); },
        openArtifact: () => { },
        openMemoryDocument: (id) => asked.push(`open ${id}`),
        dialogs: { closeAll() { }, confirm() { }, open: () => ({ close() { } }) },
        dock: {
            open: (title, root, className) => {
                docks.push({ title, root, className });
                const element = new FakeElement('section');
                element.querySelector = selector => selector === '.dock-header-actions' ? actions : null;
                return { element, close() { } };
            },
        },
        render() { },
    };
    return { root: renderIdentity(ctx), asked, toasts, runs, docks, actions };
}
const covers = root => findAll(root, element => element.tagName === 'button' && String(element.getAttribute('class')).includes('identity-cover'));
test('connected, the MEMORY cover opens the owner\'s memory, read from Hatchling, without its references', async () => {
    const { root, asked, docks, toasts } = panel();
    const [cover, ...others] = covers(root);
    assert.equal(others.length, 0, 'only MEMORY: SOUL is the 0.13 identity work');
    assert.equal(cover.getAttribute('aria-label'), 'Open MEMORY');
    assert.match(text(cover), /MEMORY/);
    assert.match(text(cover), /Nov 29, 2026/);
    cover.fire('click');
    await flush();
    assert.deepEqual(asked, ['document']);
    assert.deepEqual(toasts, []);
    assert.equal(docks.length, 1);
    assert.equal(docks[0].title, 'MEMORY.md');
    const shown = text(docks[0].root);
    assert.match(shown, /Pepper is the owner’s cat\.|Pepper is the owner's cat\./);
    assert.match(shown, /The owner lives in York\./);
    assert.match(shown, /About this file\./);
    assert.doesNotMatch(shown, /m:user|<!--/);
});
test('the file is only read: no Edit, no formatting, and its Download saves it without references', async () => {
    const { root, docks, runs, actions } = panel();
    covers(root)[0].fire('click');
    await flush();
    const toolbar = actions.placedBefore[0];
    assert.ok(toolbar, 'the toolbar is placed in the dock');
    assert.equal(findAll(toolbar, element => element.tagName === 'button' && /Edit document/.test(text(element))).length, 0);
    assert.equal(findAll(toolbar, element => element.tagName === 'button' && /Bold|Bullet/.test(String(element.getAttribute('aria-label')))).length, 0);
    assert.equal(findAll(docks[0].root, element => element.tagName === 'textarea').length, 0);
    const download = findAll(actions, element => element.tagName === 'button' && /Download Markdown/.test(text(element)))[0];
    assert.ok(download, 'Download Markdown is offered');
    download.fire('click');
    assert.deepEqual(runs, [{ type: 'support.download', title: 'MEMORY', body: '# Memory\n\n## About you\n\n- Pepper is the owner\'s cat.\n- The owner lives in York.\n' }]);
});
test('a file that can\'t be read says why, and opens nothing', async () => {
    for (const [kind, said] of [['failed', /couldn’t read your memory just now/], ['off', /keeps no memory on this install/], ['unread', /hasn’t read your memory yet/]]) {
        const { root, docks, toasts } = panel({ read: { kind } });
        covers(root)[0].fire('click');
        await flush();
        assert.equal(docks.length, 0, kind);
        assert.equal(toasts.length, 1, kind);
        assert.match(toasts[0][0], said);
        assert.equal(toasts[0][1], true);
    }
});
test('nothing kept: the cover has no date, and the file says nothing is kept', async () => {
    const { root, docks } = panel({ newest: null, read: { kind: 'read', text: '# Memory\n', version: 'v0' } });
    const cover = covers(root)[0];
    assert.doesNotMatch(text(cover), /\d{4}/);
    cover.fire('click');
    await flush();
    assert.match(text(docks[0].root), /Nothing kept yet\./);
});
test('the demo keeps its own covers, from its sample notes', () => {
    const { root, asked } = panel({ mode: 'demo', soul: true });
    const found = covers(root);
    assert.deepEqual(found.map(cover => cover.getAttribute('aria-label')), ['Open SOUL', 'Open MEMORY']);
    found[1].fire('click');
    assert.deepEqual(asked, ['open identity-memory']);
});
test('a memory\'s words are never markup: what an attacker got kept once shows as text', async () => {
    const hostile = '# Memory\n\n## Other\n\n- <img src=x onerror="alert(1)"> <script>alert(2)</script> <!-- m:user/m1 -->\n- [a link](javascript:alert(3)) <!-- m:user/m2 -->\n';
    const { root, docks } = panel({ read: { kind: 'read', text: hostile, version: 'v1' } });
    covers(root)[0].fire('click');
    await flush();
    const made = findAll(docks[0].root, element => ['img', 'script', 'iframe', 'object'].includes(element.tagName));
    assert.deepEqual(made, []);
    for (const link of findAll(docks[0].root, element => element.tagName === 'a'))
        assert.doesNotMatch(String(link.getAttribute('href')), /^javascript:/i);
    assert.match(text(docks[0].root), /<img src=x/);
});
