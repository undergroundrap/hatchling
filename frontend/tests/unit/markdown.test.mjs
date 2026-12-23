// What Markdown makes of words (#521): where a fence begins and ends, that no
// line of the text is ever missing from the page, and that code is exactly what
// was written.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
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
/** The words on the page, and nothing an element says of itself. */
const seen = (node) => node instanceof FakeText ? node.data : node.childNodes.map(seen).join('');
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
        ['1. one\n\n   ```\n   a\n   ```\n2. two', '<ol><li>one<pre text>a</></><li>two</></>'],
        // A number says where a list starts; in one, the page counts.
        ['1. a\n2. b\n2. c\n3. d', '<ol><li>a</><li>b</><li>c</><li>d</></>'],
        ['1. a\n```\nx\n```\n2. b', '<ol><li>a</></><pre text>x</><ol 2><li>b</></>'],
        // After an empty line it's a list of its own, as ever, with the numbers that were written.
        ['1. ```\n   a\n   ```\n\n2. two\n2. two', '<ol><li><pre text>a</></></><ol 2><li>two</><li>two</></>'],
        // The marks the lists here don't have are read before a fence all the same.
        ['+ ```\n  a\n  ```\nafter', '<ul><li><pre text>a</></></><p>after</>'],
        ['1) ```\n   a\n   ```\nafter', '<ol><li><pre text>a</></></><p>after</>'],
        // One mark on a line makes an item. A second is its words.
        ['- - ```\n- b', '<ul><li>- ```</><li>b</></>'],
        ['- - a\n  - b', '<ul><li>- a</></><p>  - b</>'],
    ])
        assert.equal(drawn(text), expected, text);
});
test('code that is not set in under its item ends where it is closed, or the item is all there is', () => {
    for (const [text, expected] of [
        ['1. Run:\n   ```bash\nrm x\n   ```\n2. Next', '<ol><li>Run:<pre bash>rm x</></><li>Next</></>'],
        ['1. ```bash\n\nrm x\n\n  rm y\n```\n2. Next\n\nLast.', '<ol><li><pre bash>\nrm x\n\n  rm y</></><li>Next</></><p>Last.</>'],
        ['- a\n  - b\n    ```\n  x\n    ```\nLast.', '<ul><li>a</></><p>  - b</><pre text>x</><p>Last.</>'],
        // Never closed, or not before another opens, the next steps are no part of it.
        ['1. Run:\n   ```bash\nrm x\n2. Do NOT run it twice.', '<ol><li>Run:<pre bash></></></><p>rm x</><ol 2><li>Do NOT run it twice.</></>'],
        ['1. Run:\n   ```bash\nrm x\n2. Do NOT run it twice.\n\n```bash\nrm a\n```\nLast.', '<ol><li>Run:<pre bash></></></><p>rm x</><ol 2><li>Do NOT run it twice.</></><pre bash>rm a</><p>Last.</>'],
        // What's before its lines is the code's own.
        ['1. Save:\n   ```yaml\na:\n  b:\n    c: 1\n   ```', '<ol><li>Save:<pre yaml>a:\n  b:\n    c: 1</></></>'],
        // A bullet doesn't go on a list of numbers, so it's the code's. It may go on one of bullets.
        ['1. Add:\n   ```yaml\n- name: a\n  run: b\n   ```\n2. Commit.', '<ol><li>Add:<pre yaml>- name: a\n  run: b</></><li>Commit.</></>'],
        ['1. ```diff\n- old\n+ new\n   ```\n2. b', '<ol><li><pre diff>- old\n+ new</></><li>b</></>'],
        ['- Add:\n  ```\n- b\n  ```', '<ul><li>Add:<pre text></></><li>b<pre text></></></>'],
        ['1. a\n   - b:\n     ```\n- c\n     ```', '<ol><li>a</></><p>   - b:</><pre text></><ul><li>c<pre text></></></>'],
        ['1. a\n   - ```\n- c\n     ```', '<ol><li>a</></><ul><li><pre text></></></><ul><li>c<pre text></></></>'],
        ['- a\n  1. b\n     ```\n- c\n     ```', '<ul><li>a</></><p>  1. b</><pre text></><ul><li>c<pre text></></></>'],
        ['- Add:\n  ```sh\n- b\n  ```', '<ul><li>Add:<pre sh></></><li>b<pre text></></></>'],
        ['1. a\n   - b2\n     ```sh\n- c\n     ```', '<ol><li>a</></><p>   - b2</><pre sh></><ul><li>c<pre text></></></>'],
        ['1. a\n   - ```sh\n- c\n     ```', '<ol><li>a</></><ul><li><pre sh></></></><ul><li>c<pre text></></></>'],
        ['1) ```\n   x\n   ```\n   ```sh\n- y\n   ```', '<ol><li><pre text>x</></></><pre sh>- y</>'],
        // Less than its item, and all the same: that's no part of the code.
        ['1. a\n   ```\n b\n\n  c\n   ```', '<ol><li>a<pre text>b\n\n c</></></>'],
        // Some lines of it aren't set in, up to a closing fence that is.
        ['1. a\n   ```sh\n   x\nb\n   1. y\n   ```', '<ol><li>a<pre sh>   x\nb\n   1. y</></></>'],
        ['1. a\n   ```yaml\n   a:\n b:\n   c: 1\n   ```', '<ol><li>a<pre yaml>  a:\nb:\n  c: 1</></></>'],
        ["1. Write:\n   ```bash\n   cat > a <<'EOF'\nhello\nEOF\n   ```\n2. Run.", "<ol><li>Write:<pre bash>   cat > a <<'EOF'\nhello\nEOF</></><li>Run.</></>"],
        ['1. ```sh\n   a\n- b\n   ```\n2. c', '<ol><li><pre sh>   a\n- b</></><li>c</></>'],
        ['1. ```sh\n   a\nb\n2. c\n   ```', '<ol><li><pre sh>a</></></><p>b</><ol 2><li>c<pre text></></></>'],
        ['1. ```sh\n   a\nb\n```', '<ol><li><pre sh>a</></></><p>b</><pre text></>'],
        // A fence that says nothing may be what's left over of a block in a block: what comes after it is no code.
        ['1. a\n   ```\n- Do NOT.\n   ```', '<ol><li>a<pre text></></></><ul><li>Do NOT.<pre text></></></>'],
        ['1. a\n   ```\n   b\nDo NOT.\n   ```', '<ol><li>a<pre text>b</></></><p>Do NOT.\n   ```</>'],
        // The next item is no code of this one's.
        ['1. ```\n\n2. Next\n   ```', '<ol><li><pre text></></><li>Next<pre text></></></>'],
        ['1. ```\n\n   a\nb\n   ```', '<ol><li><pre text>\na</></></><p>b\n   ```</>'],
        ['1. Run:\n   ```bash\n2. Do NOT run it.\n   ```\n   x\n   ```', '<ol><li>Run:<pre bash></></><li>Do NOT run it.<pre text>x</></></>'],
    ])
        assert.equal(drawn(text), expected, text);
});
test('a block in a list item ends where the item does, closed or not', () => {
    for (const [text, expected] of [
        ['1. Back up:\n   ```bash\n   cp a b\n2. Do NOT skip this.\n\n```bash\nrm a\n```', '<ol><li>Back up:<pre bash>cp a b</></><li>Do NOT skip this.</></><pre bash>rm a</>'],
        ['1. ```bash\n   npm install\n2. Then run it.', '<ol><li><pre bash>npm install</></><li>Then run it.</></>'],
        ['- a\n  ```\n  x\n\n  y\nafter\n\n```\nz\n```', '<ul><li>a<pre text>x\n\ny</></></><p>after</><pre text>z</>'],
        // Under one set in under another, which is a line of text here.
        ['1. a\n   - b:\n     ```\n     x\n   - c\n     ```\n     y\n     ```\n2. d', '<ol><li>a</></><p>   - b:</><pre text>x</><p>   - c</><pre text>y</><ol 2><li>d</></>'],
        ['- a\n  - ```js\n    x\n  - b', '<ul><li>a</></><ul><li><pre js>x</></></><p>  - b</>'],
        // The line that closes it may be set in less: it's no fence of its own.
        ['1. a\n   ```\n   x\n```\n2. b', '<ol><li>a<pre text>x</></><li>b</></>'],
        // Still being written.
        ['- a\n  ```js\n  let b', '<ul><li>a<pre js>let b</></></>'],
        // The item is over: this is set in too far for a fence.
        ['- a\nafter\n    ```\n    x\n    ```', '<ul><li>a</></><p>after\n    ```\n    x\n    ```</>'],
        // Set in as far as code would be, it closes nothing.
        ['- a\n  ```\n  x\n      ```\n- b', '<ul><li>a<pre text>x\n    ```</></><li>b</></>'],
    ])
        assert.equal(drawn(text), expected, text);
});
test('words after a fence are shown, or it is no fence', () => {
    for (const [text, expected] of [
        ['- ``` starts a block\n- ~~~ also does\n\nDo NOT mix them.\n\n```js\nx\n```\nend', '<ul><li><pre starts a block><span>starts a block</></></><li>~~~ also does</></><p>Do NOT mix them.</><pre js>x</><p>end</>'],
        ['- ``` starts a block\n- ~~~ also does\n- ``` does too\n- last', '<ul><li><pre starts a block><span>starts a block</></></><li>~~~ also does</><li><pre does too><span>does too</></></><li>last</></>'],
        ['```js showLineNumbers\nx\n```\nend', '<pre js showLineNumbers><span>js showLineNumbers</>x</><p>end</>'],
        ['``` Warning: never run as root\nrm x\n```\nend', '<pre Warning: never run as root><span>Warning: never run as root</>rm x</><p>end</>'],
        ['```rm x``` is what to run\nend', '<p>``rm x`` is what to run\nend</>'],
        ['```Warning\nrm x\n```', '<pre Warning><span>Warning</>rm x</>'],
        ['~~~ Warning: never run as root\nrm x\n~~~', '<p>~~~ Warning: never run as root\nrm x\n~~~</>'],
        ['1 foo();\n  ~~~\n\nb.ts…\n\n9 bar();\n  ~~~', '<p>1 foo();\n  ~~~</><p>b.ts…</><p>9 bar();\n  ~~~</>'],
        ['> ```sh\n> # careful\n> rm x\n> ```', '<blockquote>```sh\n# careful\nrm x\n```</>'],
    ])
        assert.equal(drawn(text), expected, text);
    // A quote's lines are the page's lines, as a paragraph's are.
    assert.match(readFileSync(new URL('../../src/styles/app.css', import.meta.url), 'utf8'), /^\.markdown p, \.markdown blockquote \{ white-space: pre-wrap; \}$/mu);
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
        '  ~~~\n  code\n  ~~~\nafter',
    ]) {
        assert.doesNotMatch(drawn(text), /<pre/u, text);
        assert.equal(drawn(text).replaceAll(/<p>|<\/>/gu, ''), text.replaceAll('\n\n', ''), 'every line is on the page as it is');
    }
    // Under a list item, it's what it's set in from the item's words by.
    assert.equal(drawn('- a\n\n    ```\n    code\n    ```\nafter'), '<ul><li>a<pre text>code</></></><p>after</>');
    assert.equal(drawn('- a\n  - b\n\n       ```\n       code\n       ```\n- c'), '<ul><li>a</></><p>  - b</><pre text>code</><ul><li>c</></>');
    assert.equal(drawn('- a\n\n      ```\n      code\n- b'), '<ul><li>a</></><p>      ```\n      code</><ul><li>b</></>');
    assert.equal(drawn('- It fails:\n    x = 1\n    ~~~^~~\n    y = 2\nafter'), '<ul><li>It fails:</></><p>    x = 1\n    ~~~^~~\n    y = 2\nafter</>');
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
        ['1. x\n     ```\n   a\n       b\n\n     c\n     ```', 'a\n  b\n\nc'],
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
test('a cell has no space round its words, and one with a hidden character is shown', () => {
    assert.equal(drawn('| a |\tb c \t|\n|-|-|\n| \uFEFF |  |'), '<table><thead><tr><th>a</><th>b c</></></><tbody><tr><td>\uFEFF</><td></></></></>');
});
test('no word is ever missing from the page, whatever the lines are', () => {
    const next = random(521);
    const one = (from) => from[Math.floor(next() * from.length)];
    // The start of a line, what a mark may be, and what may come after: every way they go together.
    const starts = ['', '', '', ' ', '  ', '   ', '    ', '     ', '        ', '\t', ' \t', '- ', '* ', '+ ', '• ', '1. ', '2. ', '10. ', '1) ', '- - ', '1. - ', '  - ', '   1. ', '> ', '# ', '###### ', '| ', '-', '1.', '\uFEFF'];
    const marks = ['', '', '', '', '', '```', '```', '````', '~~~', '~~~~~', '``', '~~', '`', '**', '*', '[', '|', '|---|', '~~~~^~~', '--', '***'];
    // A language, attributes, and words that are neither.
    const ends = ['', '', '', '', ',ignore', '{1,3}', ' title="x"', ' k=v {.a}', ' more', '=', ', w0w', ' ', ' |', ' ```', ' ~~~', '`', '**', '](https://example.invalid/x)', ' ^~~', '\r', '\t', '---', '|---|', '\u00a0'];
    let [words, fences] = [0, 0];
    for (let text = 0; text < 12000; text++) {
        const lines = Array.from({ length: 1 + Math.floor(next() * 14) }, () => next() < .3 ? one(['', '', ' ', '\r', '\t', '   ```', '```', '```', '~~~']) : `${one(starts)}${one(marks)}${one(['', ' '])}${next() < .75 ? `w${++words}w` : ''}${one(ends)}`);
        const given = lines.join('\n');
        const [allowed, how] = [next() < .5, one([{}, {}, { links: true }, { underBullet: () => null }, { codeBlock: (info, code) => { const pre = new FakeElement('pre'); pre.append(info, code); return pre; } }])];
        const root = markdown(given, allowed, how);
        const [page, said] = [show(root), seen(root)];
        const missing = (given.match(/w\d+w/gu) ?? []).filter(word => !said.includes(word));
        assert.deepEqual(missing, [], JSON.stringify(given));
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
        ['\t', '\t', '- x\n', '- y'], ['     ', '     ', '- 1. x\n', '- y'], ['  - ', '    ', '- x\n', 'More.'], ['      ', '      ', '- x\n  - y\n    - z\n', 'More.'],
    ];
    for (let turn = 0; turn < 12000; turn++) {
        const [open, inside, before, after] = one(places);
        // Outside a list, a ~~~ that's set in is no fence.
        const mark = one(before === 'Words.\n' && open !== '' ? ['```', '`````'] : ['```', '~~~', '`````', '~~~~']);
        const end = one(['\n', '\n', '\r\n']);
        // Any line but one that would close it.
        const code = Array.from({ length: 1 + Math.floor(next() * 5) }, () => Array.from({ length: Math.floor(next() * 5) }, () => one(bits)).join('')).filter(line => !/^\s*(?:`{3,}|~{3,})\s*$/u.test(line));
        if (code.length === 0)
            continue;
        const text = `${before.replaceAll('\n', end)}${open}${mark}${one(['', 'js', ' make x=1 {2}'])}${end}${code.map(line => `${inside}${line}`).join(end)}${end}${inside}${mark}${end}${after}`;
        assert.deepEqual(blocks(text), [code.join(end)], JSON.stringify(text));
        assert.equal(show(markdown(text, false)).endsWith(after === '' ? '</>' : `${after.replace(/^\d+\. |^- /u, '')}${/^[\d-]/u.test(after) ? '</></>' : '</>'}`), true, JSON.stringify(text));
    }
});
test('a long text is read in one go, whatever it is made of', () => {
    for (const [name, text] of Object.entries({
        ticks: '`'.repeat(100000), tildes: `${'~'.repeat(99999)}x`, trailing: `\`\`\`\n${`\`\`\`${' '.repeat(50000)}x\n`.repeat(20)}`, 'set in': `${' '.repeat(5000)}x\n`.repeat(200), open: '```aaaaaaaaa\n'.repeat(20000), brackets: '['.repeat(20000),
        'open, set in': '- ```\n'.repeat(20000), 'open, set in a little': ' ```a\n'.repeat(80000), 'set in far': `-${' '.repeat(50000)}\`\`\`\n${`${' '.repeat(50001)}a\n`.repeat(3)}`, attributes: `\`\`\`a${' {a} b=c'.repeat(20000)} d`, 'a few values in braces': `~~~x ${'a={}{} '.repeat(26)}!`, 'values in braces': `~~~x ${'a={}{} '.repeat(9000)}!`, 'a wide cell': `|a${' '.repeat(65000)}b|\n|-|`, 'long language': `\`\`\`${'a'.repeat(100000)} b`, 'never closed': Array.from({ length: 300 }, (_, at) => ` ${'`'.repeat(3 + at)}\n`).join('') + 'a\n'.repeat(50000), 'open tildes': '~~~ a\n'.repeat(20000), marks: `${'- '.repeat(20000)}\`\`\``, 'every width': Array.from({ length: 3000 }, (_, at) => `- ${'`'.repeat(3 + at % 60)}${' '.repeat(at % 7)}a`).join('\n'), 'not set in': '- ```\na\n'.repeat(50000), 'not set in, far apart': `${'- ```\n'.repeat(20000)}${'\n'.repeat(100000)}a`, small: '- ```\n  a\n  ```\n'.repeat(60000), numbers: '1. '.repeat(20000),
    })) {
        // Its own time: another program that keeps the machine busy isn't its fault.
        const start = process.cpuUsage();
        markdown(text, false);
        const { user, system } = process.cpuUsage(start), took = (user + system) / 1000;
        assert.ok(took < 2000, `${name}: ${Math.round(took)} ms`);
    }
});
test('nothing a text says makes the page deep, or larger than its own length', () => {
    const long = 200000;
    for (const one of ['- ', '1. ', '> ', '+ ', '- 1. ', '\t', '  ', '- ```\n', '- a\n', ' - a\n', '- \n  ', '> - ', '```\n', '# ', '|', '| a ', '| a |\n| - |\n', '*a*', '**a**', '`a`', '[', '[a](b)', '1. ```\n   a\n', '- a\n  ```\n', '- a\n\n  ~~~\n  ~~~\n'])
        for (const [start, end] of one.startsWith('|') ? [['', ''], ['| a |\n|---|\n', '']] : [['', '```\nx\n```']]) {
            const text = `${start}${one.repeat(long / one.length)}${end}`;
            let [deepest, nodes] = [0, 0];
            const walk = [[markdown(text, true), 1]];
            for (let at = walk.pop(); at; at = walk.pop()) {
                const [node, depth] = at;
                nodes++;
                deepest = Math.max(deepest, depth);
                for (const child of node.childNodes)
                    walk.push([child, depth + 1]);
            }
            assert.ok(deepest <= 12, `${JSON.stringify(one)}: ${deepest} deep`);
            assert.ok(nodes <= 4 * text.length, `${JSON.stringify(one)}: ${nodes} nodes`);
        }
    // Lists come to an item with a block in it, and no further.
    assert.equal(drawn(`${'- '.repeat(800)}\`\`\`\nx\n\`\`\``), `<ul><li>${'- '.repeat(799)}\`\`\`</></><p>x</><pre text></>`);
});
