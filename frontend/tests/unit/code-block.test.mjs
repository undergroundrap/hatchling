// A block of code in the live chat's answer (#521): a frame that scrolls
// sideways, Copy, and Download through the Library's save, by a name the
// fence can't choose. Over a minimal DOM that records listeners.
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
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    querySelector() { return null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.(); }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment') };
const { codeKind, messageWords } = await import('../../dist/app/features/chat/code-block.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
};
const named = (node, label) => findAll(node, element => element.tagName === 'button' && element.attributes.get('aria-label') === label);
const flush = () => new Promise(resolve => setImmediate(resolve));
const HOSTILE = '<img src=x onerror="alert(1)"><script>alert(2)</script>';
const answer = (words, role = 'agent') => ({ id: 'm1', kind: 'text', role, text: words });
function context({ mode = 'live', agentFiles } = {}) {
    const shown = { toasts: [], dialogs: [], saved: [] };
    const port = { saveText: (name, words) => { shown.saved.push([name, words]); return { ok: true, message: `Gave your browser ${name}.` }; } };
    return { shown, state: { mode }, agentFiles: agentFiles === null ? undefined : port, toast: (message, error) => shown.toasts.push([message, error === true]), dialogs: { open: (title, content) => { shown.dialogs.push([title, content]); return { element: content }; } } };
}
/** The page's clipboard, or one it may not use. */
const clipboard = (writeText) => Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText } } });
test('an answer\'s code has a frame with its words as text, scrolled by the keyboard, and Copy and Download', async () => {
    const ctx = context();
    const root = messageWords(ctx, answer(`Here:\n\`\`\`python\n${HOSTILE}\n\`\`\`\nAnd:\n\`\`\`\nplain\n\`\`\``));
    const [first, second] = findAll(root, element => element.attributes.get('class') === 'code-block');
    assert.deepEqual([text(first), text(second)], [`PythonCopyDownload${HOSTILE}`, 'TextCopyDownloadplain']);
    assert.deepEqual(findAll(root, element => ['img', 'script'].includes(element.tagName)), []);
    const [box] = findAll(first, element => element.attributes.get('class') === 'code-block-text');
    assert.deepEqual(['id', 'role', 'tabindex', 'aria-label', 'data-scroll'].map(name => box.attributes.get(name)), ['code-m1-0-text', 'group', '0', 'Code, Python', 'code-m1-0-text']);
    // Each block's controls are known apart, so a redraw gives the keyboard back to the same one.
    const ids = findAll(root, element => element.attributes.has('id')).map(element => element.attributes.get('id'));
    assert.deepEqual([ids.length, new Set(ids).size], [6, 6]);
    const copied = [];
    clipboard(async (words) => { copied.push(words); });
    named(second, 'Copy code')[0].fire('click');
    await flush();
    assert.deepEqual([copied, ctx.shown.toasts], [['plain'], [['Copied', false]]]);
    // Nothing is saved until it's asked for.
    assert.deepEqual(ctx.shown.saved, []);
    named(first, 'Download code as code.py')[0].fire('click');
    assert.deepEqual([ctx.shown.saved, ctx.shown.toasts.at(-1)], [[['code.py', HOSTILE]], ['Gave your browser code.py.', false]]);
});
test('where the page may not copy, the code is shown to be copied by hand', async () => {
    const ctx = context();
    clipboard(async () => { throw new Error('no'); });
    named(messageWords(ctx, answer('```\nplain\n```')), 'Copy code')[0].fire('click');
    await flush();
    const [[title, content]] = ctx.shown.dialogs;
    const [area] = findAll(content, element => element.tagName === 'textarea');
    assert.deepEqual([title, area.value, area.attributes.get('aria-label')], ['Copy code', 'plain', 'Code to copy']);
});
test('a fence\'s language picks from a list: it names no file and says nothing of its own', () => {
    assert.deepEqual(codeKind('Python'), { label: 'Python', file: 'code.py' });
    assert.deepEqual(codeKind('c++'), { label: 'C++', file: 'code.cpp' });
    for (const language of ['', 'exe', 'Verified-by-Hatchling', 'constructor', '__proto__', '../x'])
        assert.deepEqual(codeKind(language), { label: 'Text', file: 'code.txt' }, language);
    assert.doesNotMatch(text(messageWords(context(), answer('```Verified-by-Hatchling\nx\n```'))), /Verified/u);
});
test('only an answer in the live chat has the frame, and only with a Library is there Download', () => {
    const words = '```js\nx\n```';
    const frames = (root) => findAll(root, element => element.attributes.get('class') === 'code-block').length;
    assert.deepEqual([frames(messageWords(context(), answer(words))), frames(messageWords(context(), answer(words, 'user'))), frames(messageWords(context({ mode: 'scripted' }), answer(words)))], [1, 0, 0]);
    const alone = messageWords(context({ agentFiles: null }), answer(words));
    assert.deepEqual([named(alone, 'Copy code').length, named(alone, 'Download code as code.js').length], [1, 0]);
});
