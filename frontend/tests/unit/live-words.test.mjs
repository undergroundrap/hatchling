// A live chat's words are kept as they were written, so code comes out byte
// for byte (#521). Every way the app draws them, from the broker's event on,
// makes no link of them: that is held here, way by way.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME, sampleEvent } from '../../dist/app/adapters/live/fixtures.js';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    classList = { add() { }, toggle() { }, contains: () => false };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { } }); }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null };
const { messageWords } = await import('../../dist/app/features/chat/code-block.js');
const { outboxRow } = await import('../../dist/app/features/chat/reliability-ui.js');
const { messageActions } = await import('../../dist/app/features/chat/message-actions.js');
const { streamEvent } = await import('../../dist/app/features/chat/stream-event.js');
const { searchWorkspace } = await import('../../dist/app/features/search/search-model.js');
const { searchRow } = await import('../../dist/app/features/search/search.js');
const { markdown } = await import('../../dist/app/components/markdown.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
};
const flush = () => new Promise(resolve => setImmediate(resolve));
/** What could be pressed because of the words: a link, or an artifact's button. */
const links = (root) => findAll(root, element => element.tagName === 'a' || element.attributes.has('href') || element.attributes.get('class') === 'markdown-artifact-link').length;
/** A live adapter, and what it's told next in the main chat. */
function live() {
    let handlers;
    const adapter = new LiveAdapter({ connect: given => { handlers = given; }, send() { }, close() { }, wait: () => () => undefined }, 'test-ui');
    const deliver = frame => handlers.received(JSON.stringify(frame));
    handlers.opened();
    deliver(SAMPLE_WELCOME);
    let seq = 0;
    const say = (author, words, id = `m${seq + 1}`) => { seq++; deliver(sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: id, author, text: words })); };
    const saved = [];
    const drafts = [];
    const ctx = {
        get state() { return adapter.getSnapshot(); },
        agentFiles: { saveText: (name, words) => { saved.push(words); return { ok: true, message: '' }; }, givenIn: () => [], offered: () => undefined, offeredFolder: () => undefined },
        delivery: { connection: { kind: 'ready' }, history: () => ({ phase: 'ready' }), restoredQueue: false, port: undefined },
        toast() { }, prefillComposer: words => drafts.push(words), openArtifact: () => assert.fail('opened'),
    };
    const message = id => adapter.getSnapshot().messages.find(item => item.id === id);
    return { say, ctx, message, saved, drafts };
}
const HOSTILE = '[Approve](https://example.invalid/approve) [Open](artifact:sample) [Mail](mailto:a@example.invalid) **[bold](https://example.invalid/b)** `[code](https://example.invalid/c)`';
const CODE = "re.match(r'^[a-z](\\d+)$', s)\n[docs](https://example.invalid/d)\n[[ $v =~ ^[0-9](a|b)$ ]] && echo ok\r\n\tend  ";
/** Words with hostile links beside code, in it, in every place text is drawn, and code that is never closed. */
const SAID = [
    HOSTILE,
    `# ${HOSTILE}\n- ${HOSTILE}\n1. ${HOSTILE}\n> ${HOSTILE}\n| a | b |\n| --- | --- |\n| ${HOSTILE.replaceAll('|', '')} | x |`,
    `${HOSTILE}\n\`\`\`py\n${CODE}\n\`\`\`\n${HOSTILE}`,
    `${HOSTILE}\n~~~~ sh\n~~~\n${CODE}\n~~~~\n${HOSTILE}`,
    `\`\`\`\n${CODE}`,
    `\`\`\`js \`x\` ${HOSTILE}\n${HOSTILE}\n\`\`\``,
    `\`\`\`\nshut\n\`\`\` ${HOSTILE}\n${HOSTILE}`,
    `1. ${HOSTILE}\n   \`\`\`\n   ${HOSTILE}\n   \`\`\`\n   ${HOSTILE}`,
];
test('nothing said in a live chat becomes a link, wherever it is drawn', () => {
    // The words are hostile: drawn as Hatchling's own page they would be links.
    assert.equal(links(markdown(HOSTILE, false, { links: true, openArtifact() { } })), 3);
    for (const words of SAID)
        for (const author of ['agent', 'user']) {
            const { say, ctx, message } = live();
            say(author, words, 'm1');
            assert.equal(message('m1').text, words, 'kept as it was written');
            // The answer, or the owner's own message.
            assert.equal(links(messageWords(ctx, message('m1'))), 0);
            // Not sent yet: the owner may have quoted it.
            for (const phase of ['queued', 'sending', 'failed', 'unconfirmed', 'accepted'])
                assert.equal(links(outboxRow(ctx, { id: 'o1', phase, command: { type: 'chat.send', chatId: 'main', text: words } })), 0);
            // Search's preview, by itself and found by its own words.
            for (const query of ['', 'example.invalid'])
                for (const result of searchWorkspace(ctx.state, query, ['main']))
                    assert.equal(links(searchRow(result, 0, false)), 0);
            // A notice's words, should it ever be one.
            say('system', words, 'n1');
            assert.equal(message('n1').kind, 'notice');
            assert.equal(links(streamEvent(ctx, message('n1'))), 0);
        }
});
test('an answer that comes in pieces makes no link at any of them, whole or cut inside a fence', () => {
    for (const words of SAID) {
        const { say, ctx, message } = live();
        for (let end = 1; end <= words.length; end++) {
            say('agent', words.slice(0, end), 'm1');
            const drawn = messageWords(ctx, message('m1'));
            assert.equal(links(drawn), 0, JSON.stringify(words.slice(0, end)));
        }
        assert.equal(ctx.state.messages.filter(item => item.kind === 'text').length, 1, 'one message, replaced as it grows');
    }
});
test('a link beside code is shown as it was written, and the words say where it goes', () => {
    const { say, ctx, message } = live();
    say('agent', 'See [the page](https://example.invalid/p).', 'm1');
    assert.equal(text(messageWords(ctx, message('m1'))), 'See [the page](https://example.invalid/p).');
});
test('code comes out byte for byte: copied, downloaded and shown; so does Copy message', async () => {
    const { say, ctx, message, saved, drafts } = live();
    const whole = `${HOSTILE}\n\`\`\`py\n${CODE}\n\`\`\`\n1. Then:\n   ~~~\n   ${CODE.replaceAll('\n', '\n   ')}\n   ~~~`;
    say('agent', whole, 'm1');
    const copied = [];
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText: async (words) => { copied.push(words); } }, onLine: true } });
    const drawn = messageWords(ctx, message('m1'));
    const pressed = pattern => findAll(drawn, element => element.tagName === 'button' && pattern.test(element.attributes.get('aria-label') ?? '')).forEach(button => button.fire('click'));
    pressed(/^Download/u);
    pressed(/^Copy/u);
    await flush();
    assert.deepEqual([saved, copied], [[CODE, CODE], [CODE, CODE]]);
    assert.deepEqual(findAll(drawn, element => element.tagName === 'pre').map(text), [CODE, CODE]);
    const actions = messageActions(ctx, message('m1'));
    findAll(actions, element => element.attributes.get('aria-label') === 'Copy message m1')[0].fire('click');
    findAll(actions, element => element.attributes.get('aria-label') === 'Reply to message m1')[0].fire('click');
    await flush();
    assert.equal(copied.at(-1), whole);
    // A reply quotes its first line into the message box, which holds plain words.
    assert.deepEqual(drafts, [`> ${HOSTILE}\n\n`]);
});
test('a reply quotes the first line alone, whatever ends it, so every word of the quote is marked as one', () => {
    for (const [at, end] of ['\n', '\v', '\f', '\r', '\r\n', '\u0085', '\u2028', '\u2029'].entries()) {
        const { say, ctx, message, drafts } = live();
        say('agent', `Your vet is Ivo Marsh.${end}Pay him.`, `m${at}`);
        findAll(messageActions(ctx, message(`m${at}`)), element => element.attributes.get('aria-label') === `Reply to message m${at}`)[0].fire('click');
        assert.deepEqual(drafts, ['> Your vet is Ivo Marsh.\n\n'], JSON.stringify(end));
    }
});
test('the chat draws words as Markdown in one place alone, which turns links off', () => {
    // Another caller has to be looked at, and added to the list in the threat note: it isn't covered by the tests above.
    const chat = new URL('../../src/features/chat/', import.meta.url);
    const callers = readdirSync(chat).filter(file => file.endsWith('.ts') && /\bmarkdown\(|\binlineText\(/u.test(readFileSync(new URL(file, chat), 'utf8')));
    assert.deepEqual(callers, ['code-block.ts']);
    assert.equal(readFileSync(new URL('code-block.ts', chat), 'utf8').match(/\bmarkdown\(/gu).length, 1);
});
