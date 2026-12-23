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
const { codeKind } = await import('../../dist/app/components/code-kind.js');
const { messageWords } = await import('../../dist/app/features/chat/code-block.js');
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
test('a fence\'s language picks the file\'s ending from a list; any other words on its line are shown as the agent\'s', () => {
    assert.deepEqual(codeKind('Python'), { name: 'Python', file: 'code.py' });
    assert.deepEqual(codeKind('c++'), { name: 'C++', file: 'code.cpp' });
    assert.deepEqual(codeKind('js showLineNumbers'), { name: null, file: 'code.js' });
    for (const language of ['', 'exe', 'Verified-by-Hatchling', 'constructor', '__proto__', '../x', 'x js', 'code.exe js'])
        assert.deepEqual(codeKind(language), { name: null, file: 'code.txt' }, language);
    // The whole line, as text in the face of code, its hidden characters by their codes; the box is named by it too.
    const root = messageWords(context(), answer('``` Verified <b>by</b> \u202eHatchling [x](https://example.invalid/)\nx\n```'));
    const [label] = findAll(root, element => element.attributes.get('class') === 'code-block-label');
    const said = 'Verified <b>by</b> \u27e8U+202E\u27e9Hatchling [x](https://example.invalid/)';
    assert.deepEqual([label.childNodes.map(node => node.tagName), text(label), label.childNodes[0].childNodes.length], [['code'], said, 1]);
    assert.equal(findAll(root, element => element.attributes.get('class') === 'code-block-text')[0].attributes.get('aria-label'), `Code, ${said}`);
});
/** Each block an answer has: its label, the file it would be, and its words. */
function blocks(words) {
    const ctx = context();
    const root = messageWords(ctx, answer(words));
    return findAll(root, element => element.attributes.get('class') === 'code-block').map(frame => {
        findAll(frame, element => element.tagName === 'button' && element.attributes.get('aria-label')?.startsWith('Download'))[0].fire('click');
        const [name, said] = ctx.shown.saved.at(-1);
        return [text(findAll(frame, element => element.attributes.get('class') === 'code-block-label')[0]), name, said];
    });
}
test('the first word after a fence is its language, and all of its line is said', () => {
    for (const [info, label, file] of [['c#', 'C#', 'code.cs'], ['C++', 'C++', 'code.cpp'], ['f#', 'F#', 'code.fs'], ['js title="a.js"', 'js title="a.js"', 'code.js'], ['js showLineNumbers', 'js showLineNumbers', 'code.js'], ['rust,ignore', 'rust,ignore', 'code.rs'], ['ts{1,3}', 'ts{1,3}', 'code.ts'], ['starts a block', 'starts a block', 'code.txt'], [' python ', 'Python', 'code.py'], [' {.python .x}', '{.python .x}', 'code.txt'], ['text', 'Text', 'code.txt'], ['  ', 'Text', 'code.txt'], ['', 'Text', 'code.txt']])
        assert.deepEqual(blocks(`\`\`\`${info}\nx\n\`\`\``), [[label, file, 'x']], info);
});
test('a fence closes at a line of its own mark, as long or longer, with nothing after', () => {
    // A longer one holds shorter ones, and one of another mark.
    assert.deepEqual(blocks('````md\n# A\n```js\nlet a;\n```\n~~~~\nrest\n`````  \nafter'), [['Markdown', 'code.md', '# A\n```js\nlet a;\n```\n~~~~\nrest']]);
    assert.deepEqual(blocks('~~~js\n```\n~~\nx\n~~~'), [['JavaScript', 'code.js', '```\n~~\nx']]);
    // With words after it, it's a line of the code; so is one set in as far as code would be.
    assert.deepEqual(blocks('```\n``` js\n    ```\nx\n   ```\ny'), [['Text', 'code.txt', '``` js\n    ```\nx']]);
    // After ~~~, with any word on it but a language and attributes it isn't one.
    for (const info of [' starts a block', 'js and more', ' Warning: x', 'js showLines', 'js title="a', 'js {1', 'js, x', 'a=b c'])
        assert.deepEqual(blocks(`~~~${info}\nx\n~~~`), [], info);
    for (const info of ['js', 'js,ignore', 'js{1,3}', ' js {1} title="a b"'])
        assert.deepEqual(blocks(`~~~${info}\nx\n~~~`).map(([, file, code]) => [file, code]), [['code.js', 'x']], info);
    // Never closed, it goes to the end.
    assert.deepEqual(blocks('```py\nx\n\n# y'), [['Python', 'code.py', 'x\n\n# y']]);
    // Code in a line isn't a fence.
    assert.deepEqual(blocks('```x``` and\nmore'), []);
    assert.deepEqual(blocks('Said\n~~~\nx\n~~~\nand'), [['Text', 'code.txt', 'x']]);
});
test('a fence under a list item has the frame, its lines set out by as much as it is set in', () => {
    assert.deepEqual(blocks('1. Run:\n   ```bash\n   if a\n     b\n   c\n   ```\n2. Then:\n\t~~~\n\tx\n\t  y\n\t~~~'), [['Shell', 'code.sh', 'if a\n  b\nc'], ['Text', 'code.txt', 'x\n  y']]);
});
test('only an answer in the live chat has the frame, and only with a Library is there Download', () => {
    const words = '```js\nx\n```';
    const frames = (root) => findAll(root, element => element.attributes.get('class') === 'code-block').length;
    assert.deepEqual([frames(messageWords(context(), answer(words))), frames(messageWords(context(), answer(words, 'user'))), frames(messageWords(context({ mode: 'scripted' }), answer(words)))], [1, 0, 0]);
    const alone = messageWords(context({ agentFiles: null }), answer(words));
    assert.deepEqual([named(alone, 'Copy code').length, named(alone, 'Download code as code.js').length], [1, 0]);
});
