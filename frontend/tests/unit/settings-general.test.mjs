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
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createDocumentFragment: () => new FakeElement('fragment'), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: () => null, querySelectorAll: () => [], activeElement: null, body: null };
const { generalTab } = await import('../../dist/app/features/settings/general.js');
const { generalReads } = await import('../../dist/app/features/settings/general-standing.js');
const { securityTab } = await import('../../dist/app/features/settings/security.js');
const { siteShown } = await import('../../dist/app/session/site.js');
const { KEY_COMMANDS, MODEL_COMMANDS, MORE_MODEL_COMMANDS } = await import('../../dist/app/session/data-commands.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
function findAll(node, predicate, out = []) {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        findAll(child, predicate, out);
    return out;
}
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
        model: port('model'), setup: port('setup'), usage: port('usage'),
        memoryDetails: { mode: () => state.mode, listed: () => state.listed, refused: () => state.refused, retry: () => { asked.push('memory'); return Promise.resolve(); } },
        dialogs: { closeAll() { }, confirm() { } }, toast() { }, navigate() { }, run: () => Promise.resolve({ ok: true }),
    };
}
function navigation(detail = '') {
    const opened = [];
    return { opened, detail, id: '', open: place => { opened.push(place); }, back() { }, refresh() { } };
}
const general = (parts, connection, detail) => generalTab(context(parts, connection), navigation(detail));
test('what changes day to day comes first, then a row for each thing set up once', () => {
    const page = general();
    assert.deepEqual(headings(page), ['Model', 'Memory', 'Pause', 'Usage', 'Appearance', 'Interface size', 'Setup']);
    assert.deepEqual(commands(page), [MODEL.endpoint], 'no command is on the page itself');
    const rows = findAll(page, element => element.getAttribute('class') === 'data-row').map(row => text(findAll(row, element => element.tagName === 'strong')[0]));
    assert.deepEqual(rows, ['Setup checklist', 'Add a model', 'Security keys']);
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
    assert.match(row('totp'), /a stolen disk still opens it/u);
    assert.match(row('hardware_key'), /security key or a backup code/u);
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
test('the page is drawn again when the connection or how something was read changes, and not for what was read', () => {
    const ctx = context();
    const now = () => JSON.stringify(generalReads(ctx));
    const was = now();
    ctx.state_.usage = { kind: 'read', usage: { ...USAGE, days: [] } };
    assert.equal(now(), was);
    for (const change of [() => { ctx.state_.usage = { kind: 'unread' }; }, () => { ctx.state_.model = failed('No.'); }, () => { ctx.state_.model = failed('No.', 'may-not'); }, () => { ctx.state_.listed = 'failed'; }, () => { ctx.state_.setup = { kind: 'unread' }; }, () => { ctx.delivery.connection = { kind: 'unavailable', detail: 'Gone.' }; }]) {
        const before = now();
        change();
        assert.notEqual(now(), before, String(change));
    }
});
test('General\'s usage is where today and the month stand; the days and the limits are a place away', () => {
    const card = findAll(general(), element => /usage-card/u.test(element.getAttribute('class') ?? ''))[0];
    assert.match(text(card), /^Today1K of 2K tokensDecember1K tokensLast 7 days, models and limits$/u);
    const place = general({}, undefined, 'usage');
    assert.deepEqual(headings(place), ['Usage', 'Limits']);
    assert.ok(buttons(place).includes('Save limits'));
    const reached = text(general({ usage: { kind: 'read', usage: { ...USAGE, spent: { ...USAGE.spent, today: 2000 } } } }));
    assert.match(reached, /Limit reached\. Hatchling won’t call the model until midnight/u);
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
