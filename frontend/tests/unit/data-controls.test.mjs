// Data controls on a real install (#526): what Hatchling keeps, each with its
// use as the broker said it and nothing where it didn't, changed in place
// while the page is open; the ways to a copy, to bring memories in and back,
// and to start over, with what each clears; and a privacy note true of the
// model in use. Over a minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
let written = 0;
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    hidden = false;
    disabled = false;
    isConnected = true;
    value = '';
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { } }); }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    get textContent() { return text(this); }
    set textContent(value) { written++; this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
const page = { hidden: false, focused: [] };
globalThis.document = { get hidden() { return page.hidden; }, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), getElementById: id => ({ focus: () => page.focused.push(id) }) };
const { DATA_TITLES, liveDataControls, privacyNote, privacySaid } = await import('../../dist/app/features/settings/data-controls.js');
const { NO_SHRINK, ON_WINDOWS } = await import('../../dist/app/session/room-disk.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const all = (node, wanted, out = []) => {
    if (node instanceof FakeElement && wanted(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            all(child, wanted, out);
    return out;
};
const byId = (root, id) => all(root, element => element.getAttribute('id') === id)[0];
const flush = () => new Promise(resolve => setImmediate(resolve));
const GB = 1e9;
const DISK = { state: 'open', off: null, cap: 10 * GB, used: 1.2 * GB, free: 8.8 * GB, onDisk: 10 * GB, hostFree: 90 * GB };
const STANDING = { files: 5, fileLimit: 64, bytes: 2048, byteLimit: 268435456 };
/** An install that keeps some of everything: `keeps` is changed by a test, and `asked` says what was read again. */
function install(overrides = {}) {
    const keeps = { tokens: 2100, files: [{ name: '0001-a.txt', bytes: 1024 }], items: 12, forgotten: [], disk: DISK, tier: 'totp', windows: false, lastBackup: null, endpoint: 'https://openrouter.ai/api/v1', listed: 'read', ...overrides };
    const asked = [], went = [], opened = [], dialogs = [];
    return {
        keeps, asked, went, opened, dialogs,
        nested: { detail: '', id: '', open: detail => opened.push(detail), back() { }, refresh() { } },
        ctx: {
            state: { mode: 'live' },
            usage: { context: chat => chat === 'main' && keeps.tokens !== null ? { parts: { system: 1, tools: 1, memory: 1, conversation: keeps.tokens } } : null },
            agentFiles: { current: () => ({ kind: 'read', standing: STANDING }) },
            inbox: { current: () => ({ kind: 'read', files: keeps.files }) },
            memoryDetails: {
                listed: () => keeps.listed, usage: () => keeps.usage ?? { kind: 'read', items: keeps.items, size: '3.4 KB' },
                forgotten: () => ({ kind: 'read', entries: keeps.forgotten }),
                measure: () => { asked.push('memory'); return Promise.resolve(); },
            },
            setup: {
                current: () => keeps.disk === undefined ? { kind: 'unread' } : { kind: 'read', setup: { tier: keeps.tier, windowsSetup: keeps.windows, lastBackup: keeps.lastBackup, roomDisk: keeps.disk } },
                refresh: () => { asked.push('setup'); return Promise.resolve(); },
            },
            model: { current: () => keeps.endpoint === undefined ? { kind: 'unread' } : { kind: 'read', model: { endpoint: keeps.endpoint } } },
            navigate: (...to) => went.push(to),
            openSettings: section => went.push(['settings', section]),
            toast() { },
            dialogs: { closeAll: () => went.push(['closed']), open: (title, content) => { dialogs.push({ title, content }); return { close() { } }; } },
        },
    };
}
/** Data controls of `made` as it opens, and what ends its clock. */
const shown = (t, made) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    return liveDataControls(made.ctx, made.nested);
};
const rows = root => all(root, element => /kept-store/u.test(element.getAttribute('class') ?? '')).filter(row => !row.hidden);
const row = (root, name) => rows(root).find(each => text(each).startsWith(name));
test('a row for each thing kept says its use, how it goes, and leads to where it’s managed', (t) => {
    const made = install(), root = shown(t, made);
    assert.deepEqual(rows(root).map(each => text(all(each, element => element.tagName === 'h4')[0])), ['Your conversation', 'The Library', 'Given to the agent', 'Memory', 'Your agent’s computer']);
    for (const [name, use, goes, id, to] of [
        ['Your conversation', 'The last answer read about 2.1K tokens of conversation.', /until you start a new conversation, which clears it/u, 'kept-open-chat', ['chat', 'main']],
        ['The Library', '5 of 64 items, 2 KB of 256 MB.', /until you remove them or reset the agent/u, 'given-open-library', ['library']],
        ['Given to the agent', '1 file, 1 KB.', /until you remove them or reset the agent/u, 'kept-open-inbox', ['library', 'inbox']],
        ['Memory', '12 memories, 3.4 KB.', /for up to 30 days\. What you forget can’t be/u, 'kept-open-memory', ['memory']],
    ]) {
        const said = text(row(root, name));
        assert.ok(said.includes(use), said);
        assert.match(said, goes);
        byId(root, id).fire('click');
        assert.deepEqual(made.went.splice(0), [['closed'], to], name);
    }
    const computer = row(root, 'Your agent’s computer');
    assert.match(computer.getAttribute('class'), /\broom-disk\b/u);
    for (const words of ['It holds up to 10.0 GB, 1.2 GB of it in use, and takes 10.0 GB on this machine.', NO_SHRINK, 'until you protect your vault', 'until you reset the agent, which wipes it'])
        assert.ok(text(computer).includes(words), words);
    assert.ok(!text(computer).includes(ON_WINDOWS));
});
test('what wasn’t read has no number, and what this install doesn’t keep has no row', (t) => {
    const made = install({ tokens: null, usage: { kind: 'failed' }, disk: undefined }), root = shown(t, made);
    assert.doesNotMatch(text(row(root, 'Your conversation')), /tokens/u);
    assert.ok(text(row(root, 'Memory')).includes('Hatchling couldn’t measure your memory just now.'));
    assert.equal(row(root, 'Your agent’s computer'), undefined);
    const bare = install({ usage: { kind: 'off' }, listed: 'off', disk: null });
    Object.assign(bare.ctx, { agentFiles: undefined, inbox: undefined });
    const less = liveDataControls(bare.ctx, bare.nested);
    assert.deepEqual(rows(less).map(each => text(all(each, element => element.tagName === 'h4')[0])), ['Your conversation']);
    assert.equal(byId(less, 'data-import').hidden, true, 'nothing keeps an imported memory');
    const none = install({ items: 0, files: [], usage: undefined });
    assert.ok(text(row(liveDataControls(none.ctx, none.nested), 'Memory')).includes('No memories.'));
    const unread = install({ usage: { kind: 'unread' } });
    assert.ok(text(row(liveDataControls(unread.ctx, unread.nested), 'Memory')).includes('Measuring your memory…'));
});
test('the numbers change in place, and a control stays the one that was pressed', async (t) => {
    const made = install(), root = shown(t, made);
    await flush();
    const before = all(root, element => element.tagName === 'button' || element.tagName === 'a');
    const writes = written;
    t.mock.timers.tick(1000);
    assert.equal(written, writes, 'words that say the same aren’t written again');
    Object.assign(made.keeps, { tokens: 4000, files: [], items: 13, forgotten: [{ id: 'm' }], disk: { ...DISK, used: 2.5 * GB } });
    t.mock.timers.tick(1000);
    const said = text(root);
    for (const words of ['about 4K tokens', 'No files.', '13 memories', '2.5 GB of it in use'])
        assert.ok(said.includes(words), words);
    assert.equal(byId(root, 'data-recover').hidden, false);
    assert.deepEqual(all(root, element => element.tagName === 'button' || element.tagName === 'a'), before);
    // A disk with less to say of it, then more, says each line once.
    made.keeps.disk = { ...DISK, state: 'absent' };
    t.mock.timers.tick(1000);
    assert.match(text(row(root, 'Your agent’s computer')), /^Your agent’s computerIt hasn’t been made yet\. Hatchling makes it when it starts\.The disk/u);
});
test('what tells of no change is read again as the page opens and at times, and never once it’s gone', async (t) => {
    const made = install(), root = shown(t, made);
    assert.deepEqual(made.asked.splice(0), ['setup', 'memory']);
    await flush();
    t.mock.timers.tick(14000);
    assert.deepEqual(made.asked, []);
    t.mock.timers.tick(1000);
    assert.deepEqual(made.asked.splice(0), ['setup', 'memory']);
    await flush();
    page.hidden = true;
    t.mock.timers.tick(15000);
    page.hidden = false;
    assert.deepEqual(made.asked, [], 'nobody is looking');
    // An answer that hasn't come isn't asked for twice.
    made.ctx.setup.refresh = () => { made.asked.push('slow'); return new Promise(() => undefined); };
    t.mock.timers.tick(45000);
    assert.deepEqual(made.asked.splice(0), ['slow', 'memory']);
    root.isConnected = false;
    made.keeps.items = 99;
    t.mock.timers.tick(60000);
    assert.ok(!text(root).includes('99'));
    assert.deepEqual(made.asked, []);
});
test('a copy, freeing space and starting over each open a page of their own', (t) => {
    const made = install({ forgotten: [{ id: 'm' }], windows: true }), root = shown(t, made);
    for (const id of ['data-backup', 'data-space', 'data-reset'])
        byId(root, id).fire('click');
    assert.deepEqual(made.opened, ['data-backup', 'data-space', 'data-reset']);
    byId(root, 'data-recover').fire('click');
    assert.deepEqual([made.went, page.focused], [[['closed'], ['memory']], ['memory-forgotten']]);
    const linux = install(), there = liveDataControls(linux.ctx, linux.nested);
    assert.equal(byId(there, 'data-space').hidden, true, 'only the Windows setup’s tool frees space');
    assert.equal(byId(there, 'data-recover').hidden, true, 'nothing to recover');
});
/** The page within Data controls at `detail`. */
const at = (made, detail) => text(liveDataControls(made.ctx, { ...made.nested, detail }));
test('each reset says what it clears, that it can’t be undone, that it asks, and what its backup leaves out', () => {
    assert.equal(DATA_TITLES['data-reset'], 'Reset Hatchling');
    const said = at(install(), 'data-reset');
    assert.match(said, /A reset can’t be undone\. Each one asks you to confirm and makes a backup first\./u);
    assert.match(said, /doesn’t hold the files in your agent’s computer/u);
    for (const words of ['sudo hatchling-broker reset conversation', 'sudo hatchling-broker reset agent', 'sudo hatchling-broker reset everything', 'the Library, and everything in its computer: the files you gave it too', 'your sign-ins and what opens your vault'])
        assert.ok(said.includes(words), words);
    assert.match(at(install({ windows: true }), 'data-reset'), /open PowerShell from the Start menu yourself.*wsl -d hatchling-wsl -u root -- hatchling-broker reset agent/u);
});
test('the backup says when the last was made, what it leaves out, and that restoring replaces what’s here', () => {
    const now = Math.floor(Date.now() / 1000);
    assert.match(at(install(), 'data-backup'), /newest five are kept\. It doesn’t hold the files in your agent’s computer.*No backup has been made yet\..*sudo hatchling-broker backup.*in place of what’s here now\. That can’t be undone/u);
    assert.match(at(install({ lastBackup: now - 3 * 86400, windows: true }), 'data-backup'), /Your last backup was made 3 days ago\..*Hatchling Tools → Make a backup/u);
    assert.doesNotMatch(at(install({ disk: undefined }), 'data-backup'), /last backup was made|No backup/u, 'not read, nothing is said of it');
    assert.match(at(install({ windows: true }), 'data-space'), /Hatchling Tools → Free up disk space, in the Start menu.*never removes your data/u);
});
test('the privacy note is true of the model in use and the vault’s protection', (t) => {
    const LOCAL = 'http://localhost:11434/v1', HOSTED = 'https://openrouter.ai/api/v1';
    assert.match(privacySaid(HOSTED), /What you say, and what the agent reads, goes to your model, hosted at openrouter\.ai\./u);
    assert.match(privacySaid(LOCAL), /your model runs here too/u);
    assert.doesNotMatch(privacySaid(null), /runs here|hosted at/u);
    for (const endpoint of [HOSTED, LOCAL, null])
        assert.match(privacySaid(endpoint), /no Hatchling account or server, and no telemetry/u);
    assert.match(privacyNote(HOSTED, null), /Your model is hosted at openrouter\.ai\. It gets what you say/u);
    assert.doesNotMatch(privacyNote(null, null), /Your model is/u);
    // Neither that secrets are taken out of what the model gets, nor that all of it is encrypted.
    assert.doesNotMatch(privacyNote(HOSTED, null), /redact|everything is encrypted/iu);
    assert.match(privacyNote(HOSTED, null), /What isn’t\n\nThe agent’s session records and context log, feed posts, ideas, decisions/u);
    const made = install({ endpoint: undefined }), root = shown(t, made);
    assert.match(text(root), /goes to the model you choose/u);
    made.keeps.endpoint = LOCAL;
    t.mock.timers.tick(1000);
    assert.match(text(root), /your model runs here too/u, 'read since the page opened');
    all(root, element => element.tagName === 'button' && text(element) === 'Learn more')[0].fire('click');
    const [note] = made.dialogs;
    assert.equal(note.title, 'Your privacy');
    assert.match(text(note.content), /Your model is on this machine\..*opens with authenticator codes, so a stolen disk still opens it/u);
    all(note.content, element => element.tagName === 'button')[0].fire('click');
    assert.deepEqual(made.went, [['closed'], ['settings', 'security']]);
});
