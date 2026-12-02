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
const MODEL = { endpoint: 'https://openrouter.ai/api/v1', configured: 'gpt-x', chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false, reasoningConfigured: 'disabled', reasoningChosen: null };
/** The Model section for `model`, over a port that records each thinking choice. */
function section(model) {
    const sent = [];
    const toasts = [];
    const port = {
        current: () => ({ kind: 'read', model }),
        refresh: () => Promise.resolve(),
        choose: () => Promise.resolve({ ok: true, message: '' }),
        switchServer: () => Promise.resolve({ ok: true, message: '' }),
        chooseReasoning: (reasoning) => { sent.push(reasoning); return Promise.resolve({ ok: true, message: 'Done.' }); },
    };
    const ctx = { model: port, toast: (message, failed) => { toasts.push([message, failed]); }, dialogs: { confirm: () => { } } };
    let redrawn = 0;
    return { root: liveModel(ctx, () => { redrawn++; }), sent, toasts, redrawn: () => redrawn };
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
    form.fire('submit');
    // Choosing the setting Hatchling has is going back to it.
    picked = 'disabled';
    form.fire('submit');
    picked = 'nonsense';
    form.fire('submit');
    // The setting in use already: nothing is sent.
    picked = 'high';
    form.fire('submit');
    backButton(root)[0].fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(sent, ['max', null, null]);
    assert.ok(toasts.some(([message, failed]) => message === 'Choose how hard the model thinks.' && failed));
    assert.ok(toasts.some(([message, failed]) => message === 'Done.' && !failed));
    assert.ok(toasts.some(([message, failed]) => message === 'It already thinks that way.' && !failed));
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
