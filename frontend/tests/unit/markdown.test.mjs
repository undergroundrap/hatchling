// What Markdown makes of words (#521): where a fence begins and ends, that no
// line of the text is ever missing from the page, and that code is exactly what
// was written.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    addEventListener() { }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('') };
const { markdown } = await import('../../dist/app/components/markdown.js');
/** What's drawn, its tags as they are with the number of a list or an item, and a block's language. */
const show = (node) => {
    if (node instanceof FakeText)
        return node.data;
    const inside = node.childNodes.map(show).join('');
    if (['', 'div', 'code'].includes(node.tagName))
        return inside;
    const said = ['data-language', 'start', 'value'].flatMap(name => node.attributes.has(name) ? [node.attributes.get(name)] : []).join();
    return `<${node.tagName}${said && ` ${said}`}>${inside}</>`;
};
const drawn = (text) => show(markdown(text, false));
/** Each block of code in `text`, as it's given to its frame. */
const blocks = (text) => {
    const found = [];
    markdown(text, false, { codeBlock: (language, code) => { found.push(code); return new FakeElement('pre'); } });
    return found;
};
test('a fence opens on a list item’s own line, and the list goes on after it', () => {
    for (const [text, expected] of [
        ['To install:\n\n1. ```bash\n   npm install\n   ```\n2. Then run it.\n\nDo NOT delete it.', '<p>To install:</><ol><li><pre bash>npm install</></><li>Then run it.</></><p>Do NOT delete it.</>'],
        ['- ```js\n  let a = 1;\n  ```\n- second\n\nLast words.', '<ul><li><pre js>let a = 1;</></><li>second</></><p>Last words.</>'],
        ['* ~~~\n  a\n  ~~~\n* b', '<ul><li><pre text>a</></><li>b</></>'],
        ['• ```\n  a\n  ```\n• b', '<ul><li><pre text>a</></><li>b</></>'],
        ['9. ```\n   a\n   ```\n10. ```\n    b\n    ```\n11. c', '<ol 9><li><pre text>a</></><li><pre text>b</></><li>c</></>'],
        ['1. one\n\n   ```\n   a\n   ```\n2. two\n4. four\n5. five', '<ol><li>one<pre text>a</></><li>two</><li 4>four</><li>five</></>'],
        // After an empty line it's a list of its own, as ever, with the numbers that were written.
        ['1. ```\n   a\n   ```\n\n2. two\n2. two', '<ol><li><pre text>a</></></><ol 2><li>two</><li>two</></>'],
        // The marks the lists here don't have are read before a fence all the same.
        ['+ ```\n  a\n  ```\nafter', '<ul><li><pre text>a</></></><p>after</>'],
        ['1) ```\n   a\n   ```\nafter', '<ol><li><pre text>a</></></><p>after</>'],
        ['- 1. ```\n     a\n     ```\n- b', '<ul><li><ol><li><pre text>a</></></></><li>b</></>'],
        // Nothing closes it: the words stay.
        ['1. ```bash\n   npm install\n2. Then run it.', '<ol><li>```bash</></><p>   npm install</><ol 2><li>Then run it.</></>'],
    ])
        assert.equal(drawn(text), expected, text);
});
test('a line of tildes under a mistake, a heading of them and struck-out words aren’t fences', () => {
    for (const text of [
        'main.c:3:5: error\n    x = foo(1);\n    ~~~~~^~~~\n\nFix the call.',
        'It fails with:\n    return a / b\n           ~~^~~\nZeroDivisionError\n\nCheck b first.',
        '    total = items[0] + n\n            ~~~~~~~~~^~~\nTypeError\n\nThe fix is easy.',
        'x = 1\n~~~^~~\nafter',
        '~~~~\nafter\n\nmore',
        '    ~~~~\n    ~~~~\nafter',
        '~~~ Part 1 ~~~\nhello\n\nmore',
        // Though a line further on would close it.
        'x = 1\n~~~^~~\ny = 2\n~~~\nafter',
        'abc(x)\n~~~^^^\ny = 2\n~~~\nafter',
        '~~~ Part 1 ~~~\nhello\n~~~\nmore',
        '~~~old~~~ new text\n~~~\nmore',
        '~~~old~~~ new text\n\nmore',
        // Set in, and never closed; or set in further than a fence can be, with no list.
        'Write this in the file:\n\n    ```\n    code\n\nThat is all.\n\nBye.',
        '    ```\n    code\n    ```\nafter',
        '  ```\n  code\n\nafter',
    ]) {
        assert.doesNotMatch(drawn(text), /<pre/u, text);
        assert.equal(drawn(text).replaceAll(/<p>|<\/>/gu, ''), text.replaceAll('\n\n', ''), 'every line is on the page as it is');
    }
    // Under a list item, four columns or more are its own.
    assert.equal(drawn('- a\n\n    ```\n    code\n    ```\nafter'), '<ul><li>a<pre text>code</></></><p>after</>');
    assert.equal(drawn('- a\n  - b\n\n        ```\n        code\n        ```\n- c'), '<ul><li>a</></><p>  - b</><pre text>code</><ul><li>c</></>');
    assert.equal(drawn('- It fails:\n    x = 1\n    ~~~^~~\n    y = 2\n    ~~~~\nafter'), '<ul><li>It fails:</></><p>    x = 1\n    ~~~^~~\n    y = 2\n    ~~~~\nafter</>');
    // An answer that's still being written: its code is code already.
    assert.equal(drawn('```js\nlet a'), '<pre js>let a</>');
});
test('a block set in loses what its fence is set in by, and no tab of its own', () => {
    for (const [text, code] of [
        ['1. x\n   ```make\n   all:\n\techo hi\n   ```', 'all:\n\techo hi'],
        ['1. x\n   ```make\n   all:\n   \techo hi\n   ```', 'all:\n\techo hi'],
        ['1. ```make\n   all:\n   \techo hi\n   ```\n2. y', 'all:\n\techo hi'],
        ['- x\n\t```make\n\tall:\n\t\techo hi\n\t```', 'all:\n\techo hi'],
        ['- x\n  - y\n\n    ```make\n    all:\n\techo hi\n    ```', 'all:\n\techo hi'],
        ['1. x\n   ```\n  a\n     b\n\n   c\n   ```', 'a\n  b\n\nc'],
        ['```make\nall:\n\techo hi\n```', 'all:\n\techo hi'],
        ['1. ```\r\n   a\r\n   \tb\r\n   ```\r\n', 'a\r\n\tb'],
    ])
        assert.deepEqual(blocks(text), [code], text);
});
/** The same numbers every time, from `seed`. */
const random = (seed) => () => {
    seed = Math.imul(seed ^ seed >>> 15, seed | 1) ^ (seed + 0x6d2b79f5);
    seed = seed + Math.imul(seed ^ seed >>> 7, seed | 61) ^ seed;
    return ((seed ^ seed >>> 14) >>> 0) / 4294967296;
};
test('no word is ever missing from the page, whatever the lines are', () => {
    const next = random(521);
    const one = (from) => from[Math.floor(next() * from.length)];
    // The start of a line, what a mark may be, and what may come after: every way they go together.
    const starts = ['', '', '', ' ', '  ', '   ', '    ', '     ', '        ', '\t', ' \t', '- ', '* ', '+ ', '• ', '1. ', '2. ', '10. ', '1) ', '- - ', '1. - ', '  - ', '   1. ', '> ', '# ', '###### ', '| ', '-', '1.', '\uFEFF'];
    const marks = ['', '', '', '', '', '```', '```', '````', '~~~', '~~~~~', '``', '~~', '`', '**', '*', '[', '|', '|---|', '~~~~^~~', '--', '***'];
    const ends = ['', '', '', '', ' ', ' |', ' ```', ' ~~~', '`', '**', '](https://example.invalid/x)', ' ^~~', '\r', '\t', '---', '|---|', '\u00a0'];
    let [words, fences] = [0, 0];
    for (let text = 0; text < 12000; text++) {
        const lines = Array.from({ length: 1 + Math.floor(next() * 14) }, () => next() < .3 ? one(['', '', ' ', '\r', '\t', '   ```', '```', '```', '~~~']) : `${one(starts)}${one(marks)}${one(['', ' '])}${next() < .75 ? `w${++words}w` : ''}${one(ends)}`);
        const given = lines.join('\n');
        const [allowed, how] = [next() < .5, one([{}, {}, { links: true }, { underBullet: () => null }, { codeBlock: (language, code) => { const pre = new FakeElement('pre'); pre.append(code); return pre; } }])];
        const page = show(markdown(given, allowed, how));
        const missing = (given.match(/w\d+w/gu) ?? []).filter(word => !page.includes(word));
        // A fence's own line has its language on it, in the block's name: nothing else may be gone.
        const bare = missing.filter(word => !/^(?:[ \t]*(?:[-*+•]|\d+[.)])(?=[ \t]))*[ \t]*(?:```+[^`]*|~~~+[^~^]*)$/u.test(lines.find(line => line.includes(word))));
        assert.deepEqual(bare, [], JSON.stringify(given));
        // And it's a fence's own line only when there's a block for it.
        assert.ok(missing.length <= (page.match(/<pre/gu) ?? []).length, JSON.stringify(given));
        fences += (page.match(/<pre/gu) ?? []).length;
    }
    assert.ok(words > 40000 && fences > 2000, `${words} words, ${fences} blocks`);
});
test('code comes out byte for byte, wherever its fence is', () => {
    const next = random(1);
    const one = (from) => from[Math.floor(next() * from.length)];
    const bits = ['a', '\t', ' ', '  ', '    ', '    \t', '`', '``', '~~~^', '- ', '1. ', '> ', '# ', '|', '[x](https://example.invalid/x)', '\\', '<b>', '\u00a0', '\uFEFF', '\u202e', '- ```', '~~~~ x', '\u{1F600}'];
    // How a block is set in: its fence's line, what's before each line of it, and what goes before and after.
    const places = [
        ['', '', 'Words.\n', 'More.'], ['', '', '', ''], ['   ', '   ', 'Words.\n', 'More.'],
        ['   ', '   ', '1. x\n', '2. y'], ['  ', '  ', '- x\n\n', '- y'], ['1. ', '   ', '', '2. y'], ['- ', '  ', '- x\n', '- y'], ['10. ', '    ', '9. x\n', '11. y'],
        ['\t', '\t', '- x\n', '- y'], ['     ', '     ', '- 1. x\n', '- y'], ['- 1. ', '     ', '', '- y'], ['      ', '      ', '- x\n  - y\n    - z\n', 'More.'],
    ];
    for (let turn = 0; turn < 12000; turn++) {
        const [open, inside, before, after] = one(places);
        const mark = one(['```', '~~~', '`````', '~~~~']);
        const end = one(['\n', '\n', '\r\n']);
        // Any line but one that would close it.
        const code = Array.from({ length: 1 + Math.floor(next() * 5) }, () => Array.from({ length: Math.floor(next() * 5) }, () => one(bits)).join('')).filter(line => !/^\s*(?:`{3,}|~{3,})\s*$/u.test(line));
        if (code.length === 0)
            continue;
        const text = `${before.replaceAll('\n', end)}${open}${mark}${one(['', 'js', ' make x'])}${end}${code.map(line => `${inside}${line}`).join(end)}${end}${inside}${mark}${end}${after}`;
        assert.deepEqual(blocks(text), [code.join(end)], JSON.stringify(text));
        assert.equal(show(markdown(text, false)).endsWith(after === '' ? '</>' : `${after.replace(/^\d+\. |^- /u, '')}${/^[\d-]/u.test(after) ? '</></>' : '</>'}`), true, JSON.stringify(text));
    }
});
test('a long text is read in one go, whatever it is made of', () => {
    for (const [name, text] of Object.entries({
        ticks: '`'.repeat(100000), tildes: `${'~'.repeat(99999)}x`, trailing: `\`\`\`\n${`\`\`\`${' '.repeat(50000)}x\n`.repeat(20)}`, 'set in': `${' '.repeat(5000)}x\n`.repeat(200), open: '```aaaaaaaaa\n'.repeat(20000), brackets: '['.repeat(20000),
        'open, set in': '- ```\n'.repeat(20000), 'open tildes': '~~~ a\n'.repeat(20000), marks: `${'- '.repeat(20000)}\`\`\``, 'every width': Array.from({ length: 3000 }, (_, at) => `- ${'`'.repeat(3 + at % 60)}${' '.repeat(at % 7)}a`).join('\n'), small: '- ```\n  a\n  ```\n'.repeat(60000), numbers: '1. '.repeat(20000),
    })) {
        const start = performance.now();
        markdown(text, false);
        const took = performance.now() - start;
        assert.ok(took < 2000, `${name}: ${Math.round(took)} ms`);
    }
});
