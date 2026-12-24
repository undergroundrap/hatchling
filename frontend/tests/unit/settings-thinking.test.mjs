// The Settings control for how hard the model thinks (WO-063): what it says,
// what it offers, and what each choice sends, over a fake DOM and model port.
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
    removeAttribute(name) { this.attributes.delete(name); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    focus() { }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { } }); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
/** What the form's select holds when it's read. */
let picked = '';
globalThis.Node = FakeNode;
globalThis.FormData = class {
    get(name) { return name === 'reasoning' ? picked : ''; }
};
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { liveModel, thinkingLine, thinkingLabel, reasoningOf, THINKING_NOTE } = await import('../../dist/app/features/settings/model.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const MODEL = { endpoint: 'https://openrouter.ai/api/v1', configured: 'gpt-x', chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false, servers: [], server: null, reasoningConfigured: 'disabled', reasoningChosen: null };
/** The Model section for `model`, over a port that records each thinking choice; the owner answers each ask with `yes`. */
function section(model, yes = true) {
    const sent = [];
    const toasts = [];
    const switched = [];
    const asked = [];
    const port = {
        current: () => ({ kind: 'read', model }),
        refresh: () => Promise.resolve(),
        settling: () => () => { },
        check: () => Promise.resolve({ kind: 'read', model }),
        choose: () => Promise.resolve({ ok: true, message: '' }),
        switchServer: (server, endpoint) => { switched.push([server, endpoint]); return Promise.resolve({ ok: true, message: 'Switched.' }); },
        chooseReasoning: (reasoning) => { sent.push(reasoning); return Promise.resolve({ ok: true, message: 'Done.' }); },
    };
    const ctx = { model: port, toast: (message, failed) => { toasts.push([message, failed]); }, dialogs: { confirm: (title, description, confirmed) => {
                asked.push(title);
                if (yes)
                    confirmed();
            } } };
    let redrawn = 0;
    return { root: liveModel(ctx, () => { redrawn++; }), sent, toasts, switched, asked, redrawn: () => redrawn };
}
const thinkingForm = root => findAll(root, element => element.tagName === 'form' && element.getAttribute('aria-label') === 'Choose how hard the model thinks')[0];
const backButton = root => findAll(root, element => element.tagName === 'button' && text(element) === 'Back to Hatchling’s setting');
test('the setting is said in words, whose it is, and what a level costs', () => {
    assert.equal(thinkingLine(MODEL), 'It thinks as Hatchling is set up: off.');
    assert.equal(thinkingLine({ ...MODEL, reasoningChosen: 'xhigh' }), 'You chose extra high for this model; Hatchling is set up with off.');
    assert.equal(thinkingLabel('provider-default'), 'Default (the model decides)');
    assert.equal(thinkingLabel('xhigh'), 'Extra high');
    assert.equal(thinkingLabel('max'), 'The most');
    assert.equal(reasoningOf('high'), 'high');
    assert.equal(reasoningOf('loud'), null);
    assert.equal(reasoningOf(''), null);
    assert.match(THINKING_NOTE, /costs more/);
    assert.match(THINKING_NOTE, /output limit/);
    assert.match(THINKING_NOTE, /refuses the request, and the chat says so/);
});
test('the control offers every setting, the one in use chosen, and each choice sends its own', async () => {
    const { root, sent, toasts, redrawn } = section({ ...MODEL, reasoningChosen: 'high' });
    assert.match(text(root), /You chose high for this model/);
    const form = thinkingForm(root);
    const options = findAll(form, element => element.tagName === 'option');
    assert.deepEqual(options.map(option => option.getAttribute('value')), ['provider-default', 'disabled', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']);
    assert.deepEqual(options.filter(option => option.getAttribute('selected') !== null).map(option => option.getAttribute('value')), ['high']);
    picked = 'max';
    const settle = () => new Promise(resolve => setImmediate(resolve));
    form.fire('submit');
    await settle();
    // Choosing the setting Hatchling has is going back to it.
    picked = 'disabled';
    form.fire('submit');
    await settle();
    picked = 'nonsense';
    form.fire('submit');
    // The setting in use already: nothing is sent.
    picked = 'high';
    form.fire('submit');
    backButton(root)[0].fire('click');
    await settle();
    assert.deepEqual(sent, ['max', null, null]);
    assert.ok(toasts.some(([message, failed]) => message === 'Choose how hard the model thinks.' && failed));
    assert.ok(toasts.some(([message, failed]) => message === 'Done.' && !failed));
    assert.equal(redrawn(), 3, 'Settings is drawn again after each answer');
});
test('with no choice of the owner\'s, there is nothing to go back from', () => {
    const { root } = section(MODEL);
    assert.match(text(root), /It thinks as Hatchling is set up: off\./);
    assert.equal(backButton(root).length, 0);
    const selected = findAll(thinkingForm(root), element => element.tagName === 'option' && element.getAttribute('selected') !== null);
    assert.deepEqual(selected.map(option => option.getAttribute('value')), ['disabled']);
});
test('with no model or server set there is nothing to choose for', () => {
    for (const model of [{ ...MODEL, endpoint: null }, { ...MODEL, configured: null, chosen: null }]) {
        const { root } = section(model);
        assert.equal(thinkingForm(root), undefined);
    }
});
const switchButtons = root => findAll(root, element => element.tagName === 'button' && text(element).startsWith('Switch to'));
test('every other server the operator set up is offered by name, each switch asked first and sent by name', async () => {
    const servers = [
        { label: 'first', endpoint: 'http://localhost:11434/v1', name: 'qwen3.5:9b' },
        { label: 'other', endpoint: 'https://openrouter.ai/api/v1', name: 'gpt-x' },
        { label: 'openai', endpoint: 'https://api.openai.com/v1', name: 'gpt-x' },
        { label: 'spare', endpoint: null, name: null },
    ];
    const { root, switched, asked, toasts, redrawn } = section({ ...MODEL, servers, server: 'other', switched: true });
    const buttons = switchButtons(root);
    // A name two servers share is told apart by the server's own.
    assert.deepEqual(buttons.map(text), ['Switch to qwen3.5:9b', 'Switch to gpt-x (openai)', 'Switch to another model']);
    assert.match(text(root), /qwen3\.5:9b, on this machine\./);
    for (const each of buttons) {
        each.fire('click');
        await new Promise(resolve => setImmediate(resolve));
    }
    assert.deepEqual(asked, ['Switch to qwen3.5:9b, on this machine?', 'Send your words to api.openai.com?', 'Send your words to its server?']);
    // Each to where its ask said the words go.
    assert.deepEqual(switched, [['first', 'http://localhost:11434/v1'], ['openai', 'https://api.openai.com/v1'], ['spare', null]]);
    assert.ok(toasts.every(([message, failed]) => message === 'Switched.' && !failed));
    assert.equal(redrawn(), 3);
});
test('a switch the owner doesn’t agree to is never sent', async () => {
    const servers = [
        { label: 'first', endpoint: 'http://localhost:11434/v1', name: 'qwen3.5:9b' },
        { label: 'openai', endpoint: 'https://api.openai.com/v1', name: 'gpt-x' },
    ];
    const { root, switched, asked, toasts } = section({ ...MODEL, servers, server: 'first' }, false);
    for (const each of switchButtons(root))
        each.fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['Send your words to api.openai.com?']);
    assert.deepEqual(switched, []);
    assert.deepEqual(toasts, []);
});
test('with no servers listed, there is nothing to switch to', () => {
    assert.deepEqual(switchButtons(section(MODEL).root), []);
});
