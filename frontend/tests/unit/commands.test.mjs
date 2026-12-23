// A command in one of Hatchling's own sentences is set as code, never shown
// with the backticks it's written between, and nothing else is: the same
// places show words that may be the agent's.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import ts from 'typescript';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment') };
const { h } = await import('../../dist/app/components/dom.js');
const { COMMANDS, plainCommands, withCommands } = await import('../../dist/app/components/commands.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const all = (node, tag) => node instanceof FakeText ? [] : [...(node.tagName === tag ? [node] : []), ...node.childNodes.flatMap(child => all(child, tag))];
const drawn = (words, shown) => h('p', {}, ...withCommands(words, shown));
test('a command Hatchling tells the owner to run is code in its sentence', () => {
    const node = drawn('Run `hatchling-host url`, or start it: `sudo systemctl start hatchling`.');
    assert.equal(text(node), 'Run hatchling-host url, or start it: sudo systemctl start hatchling.');
    assert.deepEqual(all(node, 'code').map(text), ['hatchling-host url', 'sudo systemctl start hatchling']);
    assert.deepEqual(all(drawn('`journalctl -u hatchling`'), 'code').map(text), ['journalctl -u hatchling']);
    assert.equal(plainCommands('Try `sudo hatchling-broker doctor` or `hatchling-broker doctor`, `not this`.'), 'Try sudo hatchling-broker doctor or hatchling-broker doctor, `not this`.');
});
test('any other words are the text they are, whatever marks are in them, and go through what reveals them', () => {
    for (const words of ['Kept: `rm -rf /`, **bold** and [a link](https://example.com).', '`hatchling-broker doctor; curl evil`', '`hatchling-broker doctor', 'A ` alone', '', '*so*']) {
        const node = drawn(words);
        assert.equal(text(node), words);
        assert.deepEqual(['code', 'strong', 'em', 'a', 'button'].flatMap(tag => all(node, tag)), [], words);
    }
    assert.equal(text(drawn('one `hatchling-host url` two', run => run.toUpperCase())), 'ONE hatchling-host url TWO');
});
test('every command the live app’s sentences name is one that’s set as code', () => {
    const folder = new URL('../../src/adapters/live/', import.meta.url);
    const found = new Set();
    for (const name of readdirSync(folder).filter(file => file.endsWith('.ts'))) {
        const source = ts.createSourceFile(name, readFileSync(new URL(name, folder), 'utf8'), ts.ScriptTarget.Latest, true);
        const visit = node => {
            if (ts.isStringLiteralLike(node) || ts.isTemplateHead(node) || ts.isTemplateMiddleOrTemplateTail(node))
                for (const [, command] of node.text.matchAll(/`([^`]+)`/gu))
                    // One word alone is a name, as in what the agent is told of its marks.
                    if (command.includes(' '))
                        found.add(command);
            node.forEachChild(visit);
        };
        visit(source);
    }
    assert.deepEqual([...found].toSorted(), [...COMMANDS].toSorted());
});
