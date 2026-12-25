// Settings' General, connected to Hatchling (#612): what changes day to day
// comes first, what's set up once is a row each with a place of its own, and
// what couldn't be read for one reason is said once. Over a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.map(node => typeof node === 'string' ? new FakeText(node) : node)); }
    replaceChildren(...nodes) { this.childNodes = []; this.append(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    classList = { add() { }, toggle() { } };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    get id() { return this.getAttribute('id') ?? ''; }
    remove() { this.isGone = true; }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
}
globalThis.Node = FakeNode;
globalThis.FormData = class {
    constructor(form) { this.form = form; }
    get(name) { return held(findAll(this.form, element => element.getAttribute('name') === name)[0]); }
};
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createDocumentFragment: () => new FakeElement('fragment'), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: id => ({ id }), querySelectorAll: () => [], activeElement: null, body: null };
const { generalTab } = await import('../../dist/app/features/settings/general.js');
const { generalReads } = await import('../../dist/app/features/settings/general-standing.js');
const { securityTab } = await import('../../dist/app/features/settings/security.js');
const { liveModel } = await import('../../dist/app/features/settings/model.js');
const { modelAsked, watchAsked } = await import('../../dist/app/features/settings/model-asking.js');
const { whoAnswers } = await import('../../dist/app/session/model.js');
const { siteShown } = await import('../../dist/app/session/site.js');
const { KEY_COMMANDS, MODEL_COMMANDS, MORE_MODEL_COMMANDS } = await import('../../dist/app/session/data-commands.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && !node.isGone && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
/** What a field holds: what was picked or typed, else what it came with. */
const held = field => field.value ?? (field.tagName === 'select' ? findAll(field, element => element.getAttribute('selected') === '')[0].getAttribute('value') : field.getAttribute('value'));
const byId = (node, id) => findAll(node, element => element.getAttribute('id') === id)[0];
const buttons = node => findAll(node, element => element.tagName === 'button').map(text);
const headings = node => findAll(node, element => element.tagName === 'h3').map(text);
const commands = node => findAll(node, element => element.tagName === 'code').map(text);
const times = (words, of) => words.split(of).length - 1;
const MODEL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', chosen: null, available: ['gemma4:12b'], window: null, size: null, onCpu: null, other: null, switched: false, servers: [], server: null, reasoningConfigured: 'provider-default', reasoningChosen: null };
const SETUP = { tier: 'file', keys: 0, codes: 0, codesUnconfirmed: false, lastBackup: null, windowsSetup: false, processLimitsOnly: false, paused: null, away: null };
const DAY = { date: '2026-12-23', calls: 3, inputTokens: 900, outputTokens: 100, unreported: 0, cachedTokens: 0, costMicroUsd: 0 };
const USAGE = { counted: true, days: [DAY], models: [], limits: { daily: 2000, monthly: null, dailySpend: null, monthlySpend: null }, spent: { today: 1000, month: 1000, monthOf: '2026-12', costToday: 0, costMonth: 0 }, pricesOf: '', limitsUnread: false, spentUnread: false };
const read = { model: { kind: 'read', model: MODEL }, setup: { kind: 'read', setup: SETUP }, usage: { kind: 'read', usage: USAGE }, mode: 'ask', listed: 'read', refused: null };
const failed = (detail, refused) => ({ kind: 'failed', detail, ...(refused === undefined ? {} : { refused }) });
/** Every part refused, each in its own words, as the live ports say them. */
const refusedAll = refused => ({ model: failed('This connection may not read the model.', refused), setup: failed('Hatchling couldn’t say what’s set up.', refused), usage: failed('This connection may not read the usage.', refused), mode: 'unread', listed: 'failed', refused });
/** Connected to Hatchling, with what `parts` says was read; `state` can be changed after, as a read would. */
function context(parts = {}, connection = { kind: 'ready', detail: '' }) {
    const state = { ...read, ...parts };
    const asked = [];
    const port = (name, more = {}) => ({ current: () => state[name], refresh: () => { asked.push(name); return Promise.resolve(); }, ...more });
    return {
        asked, state_: state,
        delivery: { connection, port: {}, reconnect() { } },
        state: { mode: 'live', settings: { theme: 'dark', accent: 'white', avatar: '', interfaceSize: 'comfortable' }, jobs: [] },
        model: port('model', { check: () => Promise.resolve(state.model), settling: () => () => { } }), setup: port('setup'), usage: port('usage'),
        memoryDetails: { mode: () => state.mode, listed: () => state.listed, refused: () => state.refused, retry: () => { asked.push('memory'); return Promise.resolve(); } },
        dialogs: { closeAll() { }, confirm() { } }, toast() { }, navigate() { }, run: () => Promise.resolve({ ok: true }),
    };
}
function navigation(detail = '', unapplied = new Map()) {
    const opened = [];
    return { opened, detail, unapplied, id: '', open: place => { opened.push(place); }, back() { }, refresh() { } };
}
const general = (parts, connection, detail) => generalTab(context(parts, connection), navigation(detail));
test('what changes day to day comes first, then a row for each thing set up once', () => {
    const page = general();
    assert.deepEqual(headings(page), ['Model', 'Memory', 'Pause', 'Usage', 'Appearance', 'Interface size', 'Setup']);
    assert.deepEqual(commands(page), [MODEL.endpoint], 'no command is on the page itself');
    const rows = findAll(page, element => element.getAttribute('class') === 'data-row').map(row => text(findAll(row, element => element.tagName === 'strong')[0]));
    assert.deepEqual(rows, ['Setup checklist', 'Add a model', 'Security keys']);
});
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
/** Chooses `value` in the field `id` of `page`, as the owner would. */
function choose(page, id, value) {
    byId(page, id).value = value;
    formOf(page, id).listeners.get('input')();
}
const formOf = (page, id) => findAll(page, element => element.tagName === 'form' && byId(element, id) !== undefined)[0];
const press = (page, id) => formOf(page, id).listeners.get('submit')({ preventDefault() { } });
/** The page with ports that take a choice, or don't, and what they were sent. */
function choosing(more = {}) {
    const ctx = context({ model: { kind: 'read', model: { ...MODEL, available: ['gemma4:12b', 'qwen3.5:9b'], ...more } }, setup: { kind: 'read', setup: { ...SETUP, away: 7 } } });
    const sent = [], said = [], madeFor = [], answer = { ok: true };
    const model = () => ctx.state_.model.model;
    const take = (what, change) => (value, shown) => {
        sent.push([what, value]);
        if (shown !== undefined)
            madeFor.push([shown.server, shown.endpoint]);
        if (answer.ok)
            change(value);
        return Promise.resolve({ ok: answer.ok, message: answer.ok ? 'Done.' : 'It said no.' });
    };
    Object.assign(ctx.model, {
        choose: take('model', chosen => { ctx.state_.model = { kind: 'read', model: { ...model(), chosen } }; }),
        chooseReasoning: take('thinking', reasoningChosen => { ctx.state_.model = { kind: 'read', model: { ...model(), reasoningChosen } }; }),
    });
    ctx.setup.setAway = after => take('away', away => { ctx.state_.setup = { kind: 'read', setup: { ...SETUP, away } }; })(after).then(({ ok }) => ok ? { kind: 'set' } : { kind: 'failed', detail: 'It said no.' });
    ctx.toast = message => { said.push(message); };
    ctx.dialogs.open = title => { said.push(title); };
    ctx.render = () => { };
    const unapplied = new Map();
    return { ctx, sent, said, madeFor, answer, unapplied, draw: () => generalTab(ctx, navigation('', unapplied)) };
}
const CHOICES = [['model', 'field-model', 'use-this-model', 'gemma4:12b', 'qwen3.5:9b', 'qwen3.5:9b'], ['thinking', 'field-reasoning', 'think-this-way', 'provider-default', 'high', 'high'], ['away', 'field-away-after', 'save-away-after', '7', '30', 30]];
test('a choice\'s button is quiet, and says so, until something else is chosen than what\'s set', async () => {
    for (const [what, field, button, set, other, value] of CHOICES) {
        const { sent, draw } = choosing(), page = draw(), control = byId(page, button);
        const quiet = is => {
            assert.equal(control.getAttribute('aria-disabled'), is ? 'true' : null, what);
            for (const name of ['aria-description', 'data-tooltip'])
                assert.match(control.getAttribute(name) ?? '', is ? /already\. Choose another first\.$/u : /^$/u, what);
            // It keeps the keyboard, which `disabled` would lose.
            assert.equal(control.getAttribute('disabled'), null);
        };
        quiet(true);
        press(page, field);
        assert.deepEqual(sent, [], 'pressed, it does nothing');
        choose(page, field, other);
        quiet(false);
        choose(page, field, set);
        quiet(true);
        choose(page, field, other);
        press(page, field);
        await settle();
        assert.deepEqual(sent, [[what, value]]);
        assert.equal(byId(draw(), button).getAttribute('aria-disabled'), 'true', 'now it\'s set');
    }
});
test('each closed list has a line of its own for what\'s chosen, which can be cut, and its choices whole', () => {
    const page = choosing().draw();
    for (const [what, field] of CHOICES) {
        const [line, ...options] = byId(page, field).childNodes;
        assert.deepEqual([line.tagName, line.getAttribute('type'), line.getAttribute('class')], ['button', 'button', 'chosen-line'], what);
        // The browser puts the choice there: nothing is said twice here.
        assert.deepEqual([line.childNodes.map(node => node.tagName), text(line)], [['selectedcontent'], ''], what);
        assert.equal(options.length > 1 && options.every(option => option.tagName === 'option' && text(option) !== ''), true, what);
    }
});
test('what\'s chosen and not applied is there when the page is drawn again, until it\'s set', async () => {
    for (const [what, field, button, set, other] of CHOICES) {
        const { answer, unapplied, draw, said } = choosing();
        let page = draw();
        choose(page, field, other);
        page = draw();
        assert.equal(held(byId(page, field)), other, what);
        assert.equal(byId(page, button).getAttribute('aria-disabled'), null, what);
        // One that wasn't taken can be tried again.
        answer.ok = false;
        press(page, field);
        await settle();
        assert.equal(said.length, 1);
        assert.equal(held(byId(draw(), field)), other, what);
        answer.ok = true;
        press(page, field);
        await settle();
        assert.equal(unapplied.size, 0, 'nothing waits once it\'s set');
        page = draw();
        choose(page, field, set);
        choose(page, field, other);
        assert.equal(unapplied.size, 0, 'nor when it\'s back to what\'s set');
    }
});
test('something chosen while another choice is on its way still waits', async () => {
    const { draw, sent } = choosing({ available: ['gemma4:12b', 'qwen3.5:9b', 'third'] });
    const page = draw();
    choose(page, 'field-model', 'qwen3.5:9b');
    press(page, 'field-model');
    choose(page, 'field-model', 'third');
    await settle();
    assert.deepEqual(sent, [['model', 'qwen3.5:9b']]);
    assert.equal(held(byId(draw(), 'field-model')), 'third');
});
test('a choice for another server, or one its server no longer has, isn\'t shown as this one\'s', () => {
    const { ctx, draw } = choosing(), page = draw(), was = ctx.state_.model.model;
    choose(page, 'field-model', 'qwen3.5:9b');
    choose(page, 'field-reasoning', 'high');
    const now = more => { ctx.state_.model = { kind: 'read', model: { ...was, ...more } }; return draw(); };
    const elsewhere = now({ endpoint: 'https://openrouter.ai/api/v1', configured: 'glm', available: null });
    assert.deepEqual(['field-model', 'field-reasoning'].map(id => held(byId(elsewhere, id))), ['glm', 'provider-default']);
    assert.equal(byId(elsewhere, 'use-this-model').getAttribute('aria-disabled'), 'true');
    assert.equal(held(byId(now({ available: ['gemma4:12b'] }), 'field-model')), 'gemma4:12b');
});
test('with nothing known to be set there\'s nothing to compare, and the button can be pressed', async () => {
    for (const available of [null, ['gemma4:12b']]) {
        const { draw, sent, said } = choosing({ configured: null, available });
        const page = draw();
        assert.equal(byId(page, 'use-this-model').getAttribute('aria-disabled'), null);
        assert.equal(held(byId(page, 'field-model')), '');
        assert.doesNotMatch(text(page), /not on the server/u);
        press(page, 'field-model');
        assert.deepEqual([sent, said], [[], ['Choose a model, or type its id on the server.']]);
        choose(page, 'field-model', 'gemma4:12b');
        press(page, 'field-model');
        await settle();
        assert.deepEqual(sent, [['model', 'gemma4:12b']]);
    }
});
test('going back to the installed model lets go of what was chosen', async () => {
    const { ctx, draw, sent } = choosing({ chosen: 'gemma4:12b', configured: 'third' });
    const page = draw();
    choose(page, 'field-model', 'qwen3.5:9b');
    findAll(page, element => element.tagName === 'button' && text(element) === 'Back to third')[0].listeners.get('click')();
    await settle();
    assert.deepEqual(sent, [['model', null]]);
    assert.equal(ctx.state_.model.model.chosen, null);
    assert.equal(held(byId(draw(), 'field-model')), 'third');
});
test('who answers is said in few words, and only when it\'s certain', () => {
    const who = (endpoint, size = null) => whoAnswers({ endpoint, size });
    assert.equal(who('http://localhost:11434/v1', 8e9), 'Ollama on this machine');
    assert.equal(who('http://127.0.0.1:11434/v1/chat/completions', 8e9), 'Ollama on this machine');
    assert.equal(who('http://localhost:11434/v1'), 'localhost:11434 on this machine', 'it hasn\'t said it\'s Ollama');
    assert.equal(who('http://localhost:8080/v1', 8e9), 'localhost:8080 on this machine', 'nor is this Ollama\'s port');
    assert.equal(who('https://openrouter.ai/api/v1'), 'OpenRouter');
    assert.equal(who('https://OpenRouter.AI:443/api/v1'), 'OpenRouter');
    assert.equal(who('https://api.openai.com/v1'), 'OpenAI');
    assert.equal(who('https://eu.api.openai.com/v1'), 'OpenAI');
    assert.equal(who('https://api.anthropic.com/v1'), 'Anthropic');
    // Named like one, on another port, or without HTTPS, it isn't known to be.
    for (const [endpoint, host] of [['https://openrouter.ai.example.com/v1', 'openrouter.ai.example.com'], ['https://notapi.openai.com/v1', 'notapi.openai.com'], ['https://openrouter.ai:8443/v1', 'openrouter.ai:8443'], ['http://openrouter.ai/v1', 'openrouter.ai'], ['https://models.example:8443/v1', 'models.example:8443'], ['http://192.168.1.5:11434/v1', '192.168.1.5:11434'],
        // Nor is one that only looks like this machine said to be it.
        ['http://[::1]:11434/v1', '[::1]:11434'], ['http://127.0.0.2:11434/v1', '127.0.0.2:11434'], ['http://localhost.evil.example:11434/v1', 'localhost.evil.example:11434'], ['http://localhost:11434@evil.example/v1', 'evil.example'], ['https://openrouter.ai@evil.example/v1', 'evil.example']])
        assert.equal(who(endpoint, 8e9), host);
    assert.equal(who('odd'), 'odd');
    assert.equal(who(null), 'No server');
});
test('the full address is a step away, whole, and can be copied', async () => {
    const endpoint = 'https://openrouter.ai/api/v1/chat/completions', copied = [], said = [];
    const before = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
    let works = true;
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText: words => { copied.push(words); return works ? Promise.resolve() : Promise.reject(new Error('no')); } } } });
    try {
        const ctx = { ...context({ model: { kind: 'read', model: { ...MODEL, endpoint } } }), toast: (message, failed) => { said.push([message, failed]); } };
        const group = liveModel(ctx, () => { }), address = byId(group, 'model-address');
        const [summary] = findAll(address, element => element.tagName === 'summary');
        assert.equal(text(summary), 'OpenRouter, its full address');
        assert.equal(address.getAttribute('open'), null, 'closed at first');
        assert.deepEqual(commands(address), [endpoint]);
        assert.equal(times(text(group), endpoint), 1, 'and nowhere else');
        const [copy] = findAll(address, element => element.tagName === 'button');
        copy.listeners.get('click')();
        await settle();
        works = false;
        copy.listeners.get('click')();
        await settle();
        assert.deepEqual(copied, [endpoint, endpoint]);
        assert.deepEqual(said, [['Copied.', undefined], ['That couldn’t be copied. Select the address instead.', true]]);
    }
    finally {
        Object.defineProperty(globalThis, 'navigator', before);
    }
});
test('the colors say their own names, with no note about them under Setup', () => {
    const page = general();
    assert.doesNotMatch(text(page), /default theme color|avatar palette/u);
    assert.ok(text(page).endsWith('Open'), 'the last row is the end');
    const names = findAll(page, element => /^accent-/u.test(element.getAttribute('id') ?? '')).map(swatch => swatch.getAttribute('aria-label'));
    assert.ok(names.includes('White') && names.includes('Match my avatar'));
    const demo = context();
    demo.state.mode = 'scripted';
    assert.match(text(generalTab(demo, navigation())), /Local scripted account\. Usage and reset dates are reference fixtures, not live entitlements\.$/u);
});
test('each row opens its own place, and is named by it', () => {
    const nav = navigation(), page = generalTab(context(), nav);
    for (const [id, name, place] of [['open-add-model', 'Open Add a model', 'add-model'], ['open-vault-keys', 'Open Security keys', 'vault-keys'], ['open-usage', null, 'usage']]) {
        const row = byId(page, id);
        assert.equal(row.getAttribute('aria-label'), name);
        row.listeners.get('click')();
        assert.equal(nav.opened.at(-1), place);
    }
});
test('adding a model and the vault\'s keys have every word and command they had, each with its Copy', () => {
    for (const [detail, title, given, says] of [
        ['add-model', 'More models to switch between', MORE_MODEL_COMMANDS, /switch between them in General, under Model\./u],
        ['vault-keys', 'Who can open your vault', KEY_COMMANDS, /a stolen disk opens it\. Protect your vault changes that\./u],
    ]) {
        const place = general({}, undefined, detail);
        assert.deepEqual(headings(place), [title]);
        assert.deepEqual(commands(place), given.map(item => item.command));
        assert.equal(buttons(place).filter(name => name === 'Copy').length, given.length);
        for (const item of given)
            assert.ok(text(place).includes(`${item.title}${item.note}`), item.title);
        assert.match(text(place), /Run these in a terminal you opened yourself\. Anything secret you type there goes to Hatchling, and to nothing else\./u);
        assert.match(text(place), says);
    }
    assert.match(text(general({ setup: { kind: 'read', setup: { ...SETUP, windowsSetup: true } } }, undefined, 'vault-keys')), /open PowerShell from the Start menu.*You don’t need Linux or sudo/u);
});
test('the vault\'s keys are reached from Your security too, and say how the vault opens only once it\'s read', () => {
    const nav = navigation(), page = securityTab(context(), nav);
    byId(page, 'open-vault-keys').listeners.get('click')();
    assert.deepEqual(nav.opened, ['vault-keys']);
    assert.deepEqual(commands(securityTab(context(), navigation('vault-keys'))), KEY_COMMANDS.map(item => item.command));
    const row = tier => text(general({ setup: tier === null ? { kind: 'unread' } : { kind: 'read', setup: { ...SETUP, tier } } })).split('Security keys')[1].split('Open')[0];
    assert.match(row('file'), /a stolen disk opens it/u);
    assert.match(row('totp'), /What makes the app’s codes is on the same disk, so a stolen disk still opens it/u);
    // The place, its row and Your security say the same of the keys, and never a backup code that isn't there.
    for (const [more, said] of [[{ codes: 8 }, /2 security keys open your vault, with 8 backup codes to fall back on\./u], [{ codes: 0 }, /2 security keys open your vault, and no backup codes are left\./u], [{ codes: 8, codesUnconfirmed: true }, /2 security keys open your vault, but your backup codes were never confirmed saved\./u]]) {
        const setup = { kind: 'read', setup: { ...SETUP, tier: 'hardware_key', keys: 2, ...more } };
        for (const shown of [general({ setup }), general({ setup }, undefined, 'vault-keys'), securityTab(context({ setup }), navigation())])
            assert.match(text(shown), said);
    }
    // One that couldn't be read is said to be, in the place as in Your security.
    const unread = { setup: failed('No.', 'could-not') };
    for (const shown of [general(unread, undefined, 'vault-keys'), securityTab(context(unread), navigation('vault-keys')), securityTab(context(unread), navigation())])
        assert.match(text(shown), /couldn't read how this install is protected/u);
    assert.doesNotMatch(row(null), /opens? it|None|codes/u);
    const demo = context();
    demo.state.mode = 'scripted';
    assert.equal(byId(securityTab(demo, navigation()), 'open-vault-keys'), undefined, 'the demo has no vault');
});
test('with no model at all, setting one up is first and open, and no row hides it', () => {
    for (const none of [{ ...MODEL, endpoint: null, configured: null }, { ...MODEL, endpoint: null }, { ...MODEL, configured: null }]) {
        const page = general({ model: { kind: 'read', model: none } });
        assert.equal(headings(page)[0], 'Where your model runs');
        assert.deepEqual(commands(page).slice(0, 2), MODEL_COMMANDS.map(item => item.command));
        assert.equal(byId(page, 'open-add-model'), undefined);
        assert.doesNotMatch(text(page), /The model Hatchling was installed with/u, 'none was');
    }
    for (const model of [{ kind: 'unread' }, failed('It said no.')])
        assert.ok(byId(general({ model }), 'open-add-model'), 'one that wasn\'t read isn\'t said to be missing');
});
test('several that couldn\'t be read for one reason are said once, with what helps, and each keeps quiet', () => {
    for (const [refused, why] of [['may-not', 'This connection may not read them.'], ['could-not', 'Hatchling couldn’t say what they are.']]) {
        const page = general(refusedAll(refused)), words = text(page);
        assert.ok(words.startsWith(`Your model, memory setting, pause and usage couldn’t be read${why}`), words.slice(0, 160));
        assert.match(words, /hatchling-broker doctor, run as root, checks everything/u);
        assert.equal(times(words, 'may not read'), refused === 'may-not' ? 1 : 0);
        assert.equal(times(words, 'doctor'), 1);
        assert.equal(times(words, 'It shows here once it’s read.'), 3);
        assert.equal(buttons(page).filter(name => name === 'Try again').length, 1);
        // Pausing doesn't need what couldn't be read.
        assert.match(words, /Whether it’s paused isn’t known/u);
        assert.ok(buttons(page).includes('Pause') && buttons(page).includes('Resume'));
        assert.doesNotMatch(words, /No model is set|keeps no memory|\b0 tokens/u);
    }
});
test('one that failed alone, or for another reason, says so itself', () => {
    const alone = text(general({ usage: failed('It took too long.') }));
    assert.match(alone, /^Modelgemma4:12b/u);
    assert.match(alone, /couldn’t say what your model used: It took too long\./u);
    const mixed = general({ model: failed('It took too long.'), usage: failed('It took too long.'), setup: failed('Something else.'), mode: 'unread', listed: 'failed' }), words = text(mixed);
    assert.match(words, /^Your model and usage couldn’t be readIt took too long\./u);
    assert.match(words, /couldn’t say whether it’s pausedSomething else\./u);
    assert.match(words, /couldn’t read your memory setting just now/u, 'why isn\'t known, so it isn\'t said to be the same');
});
test('Try again asks for each of them again, and says so when one still can\'t be', async () => {
    const ctx = context(refusedAll('may-not'));
    const page = generalTab(ctx, navigation());
    const again = byId(page, 'retry-general-0');
    again.listeners.get('click')();
    assert.deepEqual(ctx.asked, ['model', 'memory', 'setup', 'usage']);
    await new Promise(resolve => setImmediate(resolve));
    assert.match(text(page), /Tried again at .*, and it still couldn’t be read/u);
    // Drawn again as the model alone was read, it's the same button.
    ctx.state_.model = read.model;
    assert.ok(byId(generalTab(ctx, navigation()), 'retry-general-0'));
});
test('not connected, that\'s said once in the app\'s own words, and what was read before stays', () => {
    const lost = { kind: 'offline', detail: 'The connection to Hatchling ended.' };
    const kept = text(general({}, lost));
    assert.match(kept, /^Not connectedThe connection to Hatchling ended\.What you see here is what was last read\./u);
    assert.match(kept, /gemma4:12b.*1K of 2K tokens/u);
    const never = general({ model: { kind: 'unread' }, setup: { kind: 'unread' }, usage: failed('Not connected.'), mode: 'unread', listed: 'unread' }, lost), words = text(never);
    assert.doesNotMatch(words, /last read\.|Reading|couldn’t/u);
    assert.equal(times(words, 'Not connected'), 1);
    assert.equal(times(words, 'It shows here once it’s read.'), 4);
    assert.ok(!buttons(never).includes('Pause'), 'nothing to press that can\'t be done');
});
test('the page is drawn again when what it shows changes: the connection, how each was read, and what was read', () => {
    const ctx = context();
    const now = () => JSON.stringify(generalReads(ctx));
    const model = more => { ctx.state_.model = { kind: 'read', model: { ...MODEL, ...more } }; };
    const setup = more => { ctx.state_.setup = { kind: 'read', setup: { ...SETUP, ...more } }; };
    const was = now();
    setup({ roomDisk: { state: 'open', used: 5 }, lastBackup: 9 });
    assert.equal(now(), was, 'what isn\'t shown here draws nothing');
    for (const change of [() => model({ endpoint: 'https://openrouter.ai/api/v1' }), () => model({ chosen: 'other' }), () => model({ reasoningChosen: 'high' }), () => model({ size: 5 }), () => model({ available: ['a', 'b'] }), () => model({ servers: [{ label: 'first', endpoint: null, name: null }] }),
        () => setup({ away: 'never' }), () => setup({ paused: { since: 60, by: 'owner' } }), () => setup({ tier: 'hardware_key', keys: 2 }), () => setup({ tier: 'hardware_key', keys: 2, codes: 8 }), () => setup({ processLimitsOnly: true }),
        () => { ctx.state_.usage = { kind: 'read', usage: { ...USAGE, days: [] } }; }, () => { ctx.state_.mode = 'automatic'; },
        () => { ctx.state_.usage = { kind: 'unread' }; }, () => { ctx.state_.model = failed('No.'); }, () => { ctx.state_.model = failed('No.', 'may-not'); }, () => { ctx.state_.listed = 'failed'; }, () => { ctx.state_.setup = { kind: 'unread' }; }, () => { ctx.delivery.connection = { kind: 'unavailable', detail: 'Gone.' }; }]) {
        const before = now();
        change();
        assert.notEqual(now(), before, String(change));
    }
});
test('a choice goes only to the server and model the page shows: changed somewhere else, nothing is sent, and that\'s said', async () => {
    const elsewhere = { endpoint: 'https://openrouter.ai/api/v1', server: 'openrouter' };
    for (const changed of [elsewhere, { server: 'other' }, { endpoint: elsewhere.endpoint }, { chosen: 'qwen3.5:9b' }, { reasoningConfigured: 'low' }]) {
        const { ctx, sent, said, draw } = choosing(), page = draw();
        choose(page, 'field-reasoning', 'high');
        // Only a fresh reading tells: the page was drawn before it.
        ctx.model.check = () => { ctx.state_.model = { kind: 'read', model: { ...ctx.state_.model.model, ...changed } }; return Promise.resolve(ctx.state_.model); };
        press(page, 'field-reasoning');
        await settle();
        assert.equal(sent.length, 0, JSON.stringify(changed));
        assert.match(said[0], /^Nothing was sent: the model or its server was changed somewhere else/u);
    }
    for (const [back, shown, changed] of [['Back to gemma4:12b', { chosen: 'qwen3.5:9b' }, { configured: 'third' }], ['Back to Hatchling’s setting', { reasoningChosen: 'high' }, elsewhere]]) {
        const { ctx, sent, said, draw } = choosing(shown), page = draw();
        ctx.model.check = () => { ctx.state_.model = { kind: 'read', model: { ...ctx.state_.model.model, ...changed } }; return Promise.resolve(ctx.state_.model); };
        findAll(page, element => element.tagName === 'button' && text(element) === back)[0].listeners.get('click')();
        await settle();
        assert.deepEqual([sent, said.length], [[], 1], back);
    }
});
test('a model chosen by its name goes with the server the page shows: refused as another answers, the card shows that one, and says so', async () => {
    const SERVER = [null, MODEL.endpoint];
    for (const [changed, says] of [[{ endpoint: 'https://openrouter.ai/api/v1', server: 'openrouter', configured: 'glm' }, /^Nothing was changed: another server answers now than the one you were shown\. It’s glm, hosted at openrouter\.ai\./u], [{ chosen: 'third' }, /^It said no\.$/u]]) {
        const { ctx, sent, said, madeFor, draw } = choosing(), page = draw(), taken = ctx.model.choose;
        // What Hatchling has by then, and the page doesn't know.
        ctx.model.check = () => { ctx.state_.model = { kind: 'read', model: { ...ctx.state_.model.model, ...changed } }; return Promise.resolve(ctx.state_.model); };
        ctx.model.choose = (_, shown) => { madeFor.push([shown.server, shown.endpoint]); return Promise.resolve({ ok: false, message: 'It said no.', refused: 'as-asked' }); };
        choose(page, 'field-model', 'qwen3.5:9b');
        press(page, 'field-model');
        await settle();
        assert.deepEqual([madeFor, said.length], [[SERVER], 1]);
        assert.match(said[0], says);
        assert.match(text(draw()), changed.chosen === undefined ? /^.*glm.*OpenRouter/u : /third/u);
        ctx.model.choose = taken;
        assert.deepEqual(sent, []);
    }
    // For the one that answers, it's taken at once: nothing is read before it.
    const { ctx, sent, madeFor, draw } = choosing(), page = draw();
    ctx.model.check = () => { throw new Error('read'); };
    choose(page, 'field-model', 'qwen3.5:9b');
    press(page, 'field-model');
    await settle();
    assert.deepEqual([sent, madeFor], [[['model', 'qwen3.5:9b']], [SERVER]]);
});
test('a choice made when the model can\'t be read again isn\'t sent: the card and the choice stay, and why is said beside the button', async () => {
    const cases = [['field-model', 'use-this-model', 'gemma4:12b'], ['field-reasoning', 'think-this-way', 'high'], [null, 'model-as-set-up'], [null, 'think-as-set-up']];
    for (const [failure, why] of [[failed('Not connected.'), /^Nothing was sent, as Hatchling didn’t say which model it uses now\. Try again once it answers\.$/u], [failed('This connection may not read the model.', 'may-not'), /^Nothing was sent\. This connection may not read the model\.$/u]])
        for (const [field, button, value] of cases) {
            const { ctx, sent, said, draw, unapplied } = choosing(field === null ? { chosen: 'third', reasoningChosen: 'low' } : field === 'field-model' ? { chosen: 'third' } : {}), page = draw(), was = text(page), check = ctx.model.check;
            ctx.model.check = () => Promise.resolve(failure);
            if (field === null)
                byId(page, button).listeners.get('click')();
            else {
                choose(page, field, value);
                press(page, field);
            }
            await settle();
            assert.deepEqual([sent, said], [[], []], button);
            const now = draw(), note = byId(now, `${button}-unsent`);
            assert.match(text(note), why);
            assert.equal(byId(now, button).getAttribute('aria-describedby'), `${button}-unsent`);
            assert.equal(text(now).replace(text(note), ''), was, 'the rest of the card is as it was');
            assert.equal(findAll(now, element => element.getAttribute('class') === 'choice-said').length, 1);
            if (field === null)
                continue;
            assert.equal(held(byId(now, field)), value);
            // Read again, it's not so any more; and it can be tried again.
            ctx.state_.model = { ...ctx.state_.model };
            assert.equal(byId(draw(), `${button}-unsent`), undefined);
            ctx.model.check = check;
            press(now, field);
            await settle();
            assert.equal(sent.length, 1);
            assert.equal(unapplied.size, 0);
        }
});
test('while one change to the model is on its way none of the card\'s buttons can be pressed, and the pressed one says what\'s happening', async () => {
    const servers = [{ label: 'first', endpoint: MODEL.endpoint, name: 'gemma4:12b' }, { label: 'other', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }];
    const others = ['use-this-model', 'model-refresh', 'model-as-set-up', 'think-this-way', 'think-as-set-up', 'switch-to-other'];
    const asks = { 'use-this-model': page => press(page, 'field-model'), 'think-this-way': page => press(page, 'field-reasoning') };
    for (const pressed of others.filter(id => id !== 'model-refresh')) {
        const { ctx, sent, said, draw } = choosing({ servers, server: 'first', configured: 'gemma4:12b', chosen: 'third', available: ['gemma4:12b', 'qwen3.5:9b', 'third'], reasoningChosen: 'low' }), was = ctx.state_.model;
        const switched = [], drawn = [];
        let answerCheck, answerSwitch;
        ctx.model.check = () => new Promise(resolve => { answerCheck = resolve; });
        ctx.model.switchServer = (...to) => { switched.push(to); return new Promise(resolve => { answerSwitch = resolve; }); };
        ctx.dialogs.confirm = (title, description, confirmed) => { confirmed(); };
        const before = JSON.stringify(generalReads(ctx)), stop = watchAsked(() => { drawn.push(modelAsked(ctx.model)?.step ?? null); });
        const page = draw();
        // The one set up, which is read again before it's gone back to.
        choose(page, 'field-model', 'gemma4:12b');
        choose(page, 'field-reasoning', 'high');
        const ask = id => (asks[id] ?? (on => byId(on, id).listeners.get('click')()));
        ask(pressed)(page);
        assert.notEqual(JSON.stringify(generalReads(ctx)), before, 'Settings is drawn again as it sets out');
        const now = draw();
        for (const id of others) {
            const button = byId(now, id);
            assert.equal(button.getAttribute('aria-disabled'), 'true', id);
            assert.equal(button.getAttribute('disabled'), null, 'it keeps the keyboard');
            assert.match(button.getAttribute('aria-description'), id === pressed ? /^(Checking that|Your choice is sent)/u : /^Another change to your model is on its way/u, id);
            assert.equal(/(Checking|Sending)…$/u.test(text(button)), id === pressed, id);
            ask(id)(now);
        }
        // Pressed in a page from before it set out, one that's let go says so; the same one twice is on its way already.
        assert.deepEqual(said, []);
        ask(pressed)(page);
        assert.deepEqual(said, []);
        for (const id of others.filter(each => each !== pressed && each !== 'model-refresh'))
            ask(id)(page);
        assert.deepEqual(said, Array(4).fill('That wasn’t sent: another change to your model is still on its way. Choose again once it’s done.'));
        assert.deepEqual([sent, switched.length, ctx.asked], [[], pressed === 'switch-to-other' ? 1 : 0, []]);
        if (pressed === 'switch-to-other')
            answerSwitch({ ok: true, message: 'Switched.' });
        else
            answerCheck(was);
        await settle();
        stop();
        assert.deepEqual(drawn, pressed === 'switch-to-other' ? ['sending', null] : ['checking', 'sending', null]);
        assert.equal(sent.length + switched.length, 1, pressed);
        assert.equal(byId(draw(), 'model-refresh').getAttribute('aria-disabled'), null, 'and then they can be');
        const heard = drawn.length;
        choose(page, 'field-model', 'third');
        ask('switch-to-other')(draw());
        assert.equal(drawn.length, heard, 'Settings closed hears no more');
        answerSwitch({ ok: true, message: 'Switched.' });
        await settle();
    }
});
test('a model that changes between the reading and the sending, as far as the app knows, is sent nothing', async () => {
    const level = page => { choose(page, 'field-reasoning', 'high'); press(page, 'field-reasoning'); }, back = page => byId(page, 'model-as-set-up').listeners.get('click')();
    for (const [ask, changed] of [[level, { server: 'other' }], [level, { endpoint: 'https://openrouter.ai/api/v1' }], [level, { chosen: 'qwen3.5:9b' }], [back, { chosen: 'qwen3.5:9b' }]]) {
        const { ctx, sent, said, draw } = choosing({ chosen: 'third' }), page = draw(), was = ctx.state_.model;
        ctx.model.check = () => { ctx.state_.model = { kind: 'read', model: { ...was.model, ...changed } }; return Promise.resolve(was); };
        ask(page);
        await settle();
        assert.deepEqual(sent, [], JSON.stringify(changed));
        assert.match(said[0], /^Nothing was sent: the model or its server was changed/u);
    }
    // Nor when what's known by then is that it couldn't be read.
    const { ctx, sent, draw } = choosing(), page = draw(), was = ctx.state_.model;
    ctx.model.check = () => { ctx.state_.model = failed('No.'); return Promise.resolve(was); };
    level(page);
    await settle();
    assert.deepEqual(sent, []);
});
test('what was chosen for another model or server, and never applied, is said rather than gone without a word', async () => {
    const { ctx, draw, unapplied } = choosing(), page = draw(), was = ctx.state_.model.model;
    choose(page, 'field-reasoning', 'high');
    choose(page, 'field-model', 'qwen3.5:9b');
    press(page, 'field-model');
    await settle();
    const said = on => findAll(on, element => element.getAttribute('class') === 'choice-said').map(text);
    const HIGH = 'You’d chosen “High” for another model. It wasn’t applied.';
    assert.deepEqual(said(draw()), [HIGH]);
    const now = more => { ctx.state_.model = { kind: 'read', model: { ...was, ...more } }; return draw(); };
    assert.deepEqual(said(now({})), [], 'back at the model it was for, it\'s there itself');
    assert.deepEqual(said(now({ chosen: 'qwen3.5:9b', reasoningChosen: 'high' })), [], 'nor where it\'s what\'s set');
    choose(now({ chosen: 'qwen3.5:9b', reasoningChosen: 'high' }), 'field-reasoning', 'low');
    assert.deepEqual(said(now({ chosen: 'qwen3.5:9b' })), [], 'nor beside what\'s chosen here');
    unapplied.delete([...unapplied.keys()].at(-1));
    choose(now({}), 'field-model', 'qwen3.5:9b');
    const other = now({ server: 'other', configured: 'glm', available: null });
    assert.deepEqual(said(other), ['You’d chosen qwen3.5:9b on another server. It wasn’t applied.', HIGH]);
    // Something chosen here takes its place.
    choose(other, 'field-reasoning', 'low');
    assert.deepEqual(said(other), ['You’d chosen qwen3.5:9b on another server. It wasn’t applied.']);
    assert.deepEqual(said(draw()), ['You’d chosen qwen3.5:9b on another server. It wasn’t applied.']);
    assert.deepEqual([...unapplied.values()], ['qwen3.5:9b', 'low']);
});
test('a choice waits for the server and model it was made for, by the server\'s name too', () => {
    const { ctx, draw } = choosing({ server: 'first' }), page = draw(), was = ctx.state_.model.model;
    choose(page, 'field-model', 'qwen3.5:9b');
    choose(page, 'field-reasoning', 'high');
    const shown = more => { ctx.state_.model = { kind: 'read', model: { ...was, ...more } }; const drawn = draw(); return ['field-model', 'field-reasoning'].map(id => held(byId(drawn, id))); };
    assert.deepEqual(shown({ server: 'second' }), ['gemma4:12b', 'provider-default'], 'another server at the same address');
    assert.deepEqual(shown({ endpoint: 'https://openrouter.ai/api/v1' }), ['gemma4:12b', 'provider-default'], 'or the same one moved to another');
    assert.deepEqual(shown({ configured: 'third' }), ['qwen3.5:9b', 'provider-default'], 'another model on the same server');
    assert.deepEqual(shown({}), ['qwen3.5:9b', 'high'], 'and is there for its own');
});
test('with no first server but others set up, each can be switched to', async () => {
    const servers = [{ label: 'first', endpoint: null, name: null }, { label: 'openrouter', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }];
    const none = { ...MODEL, endpoint: null, configured: null, server: 'first' };
    const switched = [], ctx = { ...context({ model: { kind: 'read', model: { ...none, servers } } }) };
    ctx.model.switchServer = (...to) => { switched.push(to); return Promise.resolve({ ok: true, message: 'Switched.' }); };
    ctx.dialogs.confirm = (title, description, confirmed) => { confirmed(); };
    const page = generalTab(ctx, navigation());
    assert.match(text(page), /No model is setSwitch to one below, or set one up with a command above, then refresh\..*Also set up\./u);
    findAll(page, element => element.tagName === 'button' && text(element) === 'Switch to glm')[0].listeners.get('click')();
    await settle();
    assert.deepEqual(switched, [['openrouter', 'https://openrouter.ai/api/v1']]);
    // With none but the first, there's nothing to switch to, and nothing says there is.
    for (const alone of [[], servers.slice(0, 1)])
        assert.match(text(general({ model: { kind: 'read', model: { ...none, servers: alone } } })), /No model is setSet one up with a command above, then refresh\.(?!.*Also set up)/u);
    assert.doesNotMatch(text(general({ model: { kind: 'read', model: { ...MODEL, server: 'first', servers: servers.slice(0, 1) } } })), /Also set up/u);
});
test('limits being written are there when the page is drawn again, beside what was read since, until they\'re saved or left', async () => {
    const ctx = context(), unapplied = new Map(), nav = navigation('usage', unapplied), sent = [], answer = { ok: false, message: 'No.' };
    ctx.usage.setLimits = limits => { sent.push(limits); return Promise.resolve({ ...answer }); };
    const draw = () => generalTab(ctx, nav), values = page => ['field-daily', 'field-monthly'].map(id => held(byId(page, id)));
    let page = draw();
    choose(page, 'field-daily', '750K');
    ctx.state_.usage = { kind: 'read', usage: { ...USAGE, limits: { ...USAGE.limits, daily: 3000, monthly: 9000000 } } };
    page = draw();
    assert.deepEqual(values(page), ['750K', '9M']);
    press(page, 'field-daily');
    await settle();
    assert.deepEqual(values(draw()), ['750K', '9M'], 'one that wasn\'t taken can be tried again');
    answer.ok = true;
    press(page, 'field-daily');
    await settle();
    assert.equal(sent.length, 2);
    assert.equal(unapplied.size, 0);
    // What's written while a save is on its way wasn't in it.
    choose(page, 'field-daily', '1');
    press(page, 'field-daily');
    choose(page, 'field-daily', '12');
    await settle();
    assert.deepEqual([...unapplied.values()], ['12']);
    // Written back to what's set, nothing waits.
    choose(page, 'field-daily', held(byId(draw(), 'field-monthly')) === '9M' ? '3K' : '');
    assert.equal(unapplied.size, 0);
    choose(page, 'field-daily', '1');
    byId(generalTab(ctx, navigation('', unapplied)), 'open-usage').listeners.get('click')();
    assert.equal(unapplied.size, 0, 'left and come back to, they\'re the ones that are set');
});
test('General\'s usage is where today and the month stand; the days and the limits are a place away', () => {
    const card = findAll(general(), element => /usage-card/u.test(element.getAttribute('class') ?? ''))[0];
    assert.match(text(card), /^Today1K of 2K tokensDecember1K tokensLast 7 days, models and limits$/u);
    const place = general({}, undefined, 'usage');
    assert.deepEqual(headings(place), ['Usage', 'Limits']);
    assert.ok(buttons(place).includes('Save limits'));
    const reached = text(general({ usage: { kind: 'read', usage: { ...USAGE, spent: { ...USAGE.spent, today: 2000 } } } }));
    assert.match(reached, /Limit reached\. Hatchling won’t call the model until midnight/u);
    // Limits, or a count, that couldn't be read are said on the page itself: calls are held back for them.
    for (const [more, said] of [[{ limitsUnread: true }, /Your limits couldn’t be read, so Hatchling makes no model call until they can/u], [{ spentUnread: true }, /What’s been counted this month couldn’t all be read/u]])
        assert.match(text(findAll(general({ usage: { kind: 'read', usage: { ...USAGE, ...more } } }), element => /usage-card/u.test(element.getAttribute('class') ?? ''))[0]), said);
    assert.equal(byId(general({ usage: { kind: 'read', usage: { ...USAGE, counted: false } } }), 'open-usage'), undefined, 'no way to limits this install can\'t keep');
});
test('a site is shown without the port its scheme has anyway, and with any other', () => {
    for (const [site, shown] of [
        ['https://a.example:443', 'https://a.example'], ['https://a.example:443/path', 'https://a.example/path'], ['a.example:443', 'a.example'], ['http://a.example:80', 'http://a.example'],
        ['https://a.example:8443', 'https://a.example:8443'], ['a.example:4430', 'a.example:4430'], ['https://a.example:80', 'https://a.example:80'], ['http://a.example:443', 'http://a.example:443'],
        ['a.example:80', 'a.example:80'], ['[::1]:443', '[::1]'], ['a.example', 'a.example'], ['https://a.example/x:443', 'https://a.example/x:443'],
    ])
        assert.equal(siteShown(site), shown, site);
});
test('on a phone each thing to press in General is a finger high', () => {
    const css = readFileSync(new URL('../../src/styles/refinements.css', import.meta.url), 'utf8');
    assert.match(css, /\.settings-pane\[data-section='general'\] :is\(\.button, select, input:not\(\[type='checkbox'\]\)\),[^{]*\{\s*min-height: var\(--control-touch\);/u);
});
test('while a message waits for another chat\'s run, the model says that it answers with what\'s in use then, and Settings is drawn again as that ends', () => {
    const ctx = context(), waits = {};
    const facts = () => { const line = byId(generalTab(ctx, navigation()), 'model-waits'); return line === undefined ? null : text(line); };
    assert.equal(facts(), null, 'nothing is said of it where there are no side chats');
    ctx.state.chats = [{ id: 'main', title: 'Main' }, { id: 'chat-taxes', title: 'Taxes' }, { id: 'chat-garden', title: 'Garden' }];
    ctx.sideChats = { waitsFor: id => waits[id] ?? null, turn: () => 'working' };
    const seen = () => JSON.stringify(generalReads(ctx)), atRest = seen();
    assert.equal(facts(), null, 'one that\'s answered now has its model already');
    waits['chat-taxes'] = 'main';
    assert.equal(facts(), 'What you sent in “Taxes” waits its turn. The model in use then answers it.');
    const one = seen();
    assert.notEqual(one, atRest);
    waits['chat-garden'] = 'main';
    assert.equal(facts(), 'What you sent in 2 chats waits its turn. The model in use then answers it.');
    assert.notEqual(seen(), one);
    Object.assign(waits, { main: 'chat-taxes', 'chat-taxes': null, 'chat-garden': null });
    assert.equal(facts(), 'What you sent in the main chat waits its turn. The model in use then answers it.');
    waits.main = null;
    assert.deepEqual([facts(), seen()], [null, atRest]);
});
