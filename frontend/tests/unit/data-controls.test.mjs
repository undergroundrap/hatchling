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
const seeing = new Set();
const target = { addEventListener: (name, handler) => seeing.add(handler), removeEventListener: (name, handler) => seeing.delete(handler) };
/** The owner comes back to this window. */
let now = 0;
Object.defineProperty(globalThis, 'performance', { value: { now: () => now }, configurable: true });
/** The owner comes back to the window, a while after the last time. */
const back = () => { now += 60000; [...seeing].forEach(handler => handler()); };
globalThis.window = target;
globalThis.document = { ...target, get hidden() { return page.hidden; }, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), getElementById: id => ({ focus: () => page.focused.push(id) }) };
const { DATA_TITLES, liveDataControls, privacyNote, privacySaid } = await import('../../dist/app/features/settings/data-controls.js');
const { watchPresses } = await import('../../dist/app/components/press.js');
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
            inbox: { waiting: () => keeps.waiting ?? [], waitingUnread: () => 0, waitingFailed: () => false, held: () => undefined, current: () => ({ kind: 'read', files: keeps.files }), opened: () => { asked.push('inbox'); return Promise.resolve(); } },
            memoryDetails: {
                listed: () => keeps.listed, usage: () => keeps.usage ?? { kind: 'read', items: keeps.items, size: '3.4 KB', unreadable: keeps.unreadable ?? 0 },
                forgotten: () => ({ kind: 'read', entries: keeps.forgotten }),
                measure: () => { asked.push('memory'); return Promise.resolve(); },
            },
            setup: {
                current: () => keeps.disk === undefined ? { kind: 'unread' } : { kind: 'read', setup: { tier: keeps.tier, keys: 0, codes: 0, codesUnconfirmed: false, windowsSetup: keeps.windows, lastBackup: keeps.lastBackup, roomDisk: keeps.disk } },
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
test('with side chats, the conversation’s row says how long each is kept', (t) => {
    const says = list => {
        const made = install();
        made.ctx.sideChats = list && { list: () => list };
        return /Each side chat keeps its own, until you start a new conversation there or delete the chat\./u.test(text(row(shown(t, made), 'Your conversation')));
    };
    assert.deepEqual([{ kind: 'read' }, { kind: 'none', why: '' }, undefined].map(list => { const said = says(list); t.mock.timers.reset(); return said; }), [true, false, false]);
});
test('what they’ve said is counted, said to stay after a new conversation, and leads to where it’s deleted (WO-081)', (t) => {
    const said = (listed, keeping = null, detail = '') => ({ listed: () => listed, keeping: () => keeping, detail: () => detail, measure: () => Promise.resolve() });
    const keeping = (more = {}) => ({ isOn: true, count: 40, since: 'Nov 1, 2026', isFull: false, isSomeUnread: false, ...more });
    const made = install();
    const asked = [];
    made.ctx.whatYouSaid = { ...said('read', keeping({ isSomeUnread: true })), measure: () => { asked.push('said'); return Promise.resolve(); } };
    const root = shown(t, made);
    assert.deepEqual(asked, ['said'], 'counted as it opens');
    t.mock.timers.tick(120000);
    assert.deepEqual(asked, ['said'], 'and not each minute: all of it is read for that');
    const words = text(row(root, 'What you’ve said'));
    assert.match(words, /40 messages, from Nov 1, 2026 on\. Some may be there that can’t be listed\./u);
    assert.match(words, /Kept until you delete them, there’s no more room for the oldest, or you reset the conversation or the agent\./u);
    assert.match(text(row(root, 'Your conversation')), /What you wrote in it stays, below, unless you choose to delete that too\./u);
    page.focused.length = 0;
    byId(root, 'kept-open-said').fire('click');
    assert.deepEqual([made.went, page.focused.splice(0)], [[['closed'], ['memory']], ['memory-said']]);
    for (const [port, use] of [
        [said('unread'), 'Counting your messages…'],
        [said('failed', keeping(), 'No answer came.'), 'No answer came.'],
        [said('read', keeping({ isOn: false, count: 0 })), 'Off: what you write isn’t kept for later.'],
        [said('read', keeping({ count: 0, since: null })), 'No messages.'],
    ]) {
        const one = install();
        one.ctx.whatYouSaid = port;
        assert.ok(text(row(liveDataControls(one.ctx, one.nested), 'What you’ve said')).includes(use), use);
    }
    const none = install();
    none.ctx.whatYouSaid = said('off');
    assert.equal(row(liveDataControls(none.ctx, none.nested), 'What you’ve said'), undefined);
    // What goes to a model, and what's sealed, names them too.
    assert.match(privacyNote(null, null), /what you wrote in earlier conversations/u);
    assert.match(privacyNote(null, null), /the conversation, what you wrote in earlier ones, the Library/u);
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
    const damaged = install({ items: 0, unreadable: 1 });
    const said = text(row(liveDataControls(damaged.ctx, damaged.nested), 'Memory'));
    assert.ok(said.includes('1 memory can’t be read') && !said.includes('No memories.'), said);
    const beside = install({ unreadable: 1 });
    assert.match(text(row(liveDataControls(beside.ctx, beside.nested), 'Memory')), /12 memories, 3\.4 KB\..*1 memory can’t be read/su);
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
test('what’s set up is read as the page opens and at times; memory and the inbox as it opens and as the owner comes back; none once it’s gone', async (t) => {
    seeing.clear();
    const made = install(), root = shown(t, made);
    assert.deepEqual(made.asked.splice(0), ['setup', 'memory', 'inbox']);
    await flush();
    t.mock.timers.tick(14000);
    assert.deepEqual(made.asked, []);
    t.mock.timers.tick(1000);
    assert.deepEqual(made.asked.splice(0), ['setup'], 'measuring memory reads all of it: not every 15 seconds');
    await flush();
    back();
    assert.deepEqual(made.asked.splice(0), ['memory', 'inbox']);
    await flush();
    page.hidden = true;
    t.mock.timers.tick(15000);
    back();
    page.hidden = false;
    assert.deepEqual(made.asked, [], 'nobody is looking');
    // An answer that hasn't come isn't asked for twice, and holds up nothing else.
    made.ctx.setup.refresh = () => { made.asked.push('slow'); return new Promise(() => undefined); };
    t.mock.timers.tick(45000);
    back();
    back();
    assert.deepEqual(made.asked.splice(0), ['slow', 'memory', 'inbox']);
    await flush();
    root.isConnected = false;
    made.keeps.items = 99;
    back();
    t.mock.timers.tick(60000);
    assert.ok(!text(root).includes('99'));
    assert.deepEqual([made.asked, seeing.size], [[], 0]);
});
test('memory is measured each minute the page is looked at, and not once it’s hidden or gone', async (t) => {
    seeing.clear();
    const made = install(), root = shown(t, made);
    await flush();
    const minute = async () => {
        made.asked.length = 0;
        for (let second = 0; second < 60; second++) {
            t.mock.timers.tick(1000);
            await flush();
        }
        return made.asked.filter(asked => asked !== 'setup');
    };
    assert.deepEqual([await minute(), await minute()], [['memory'], ['memory']]);
    page.hidden = true;
    const unseen = await minute();
    page.hidden = false;
    assert.deepEqual(unseen, []);
    root.isConnected = false;
    assert.deepEqual([await minute(), made.asked], [[], []]);
    const nested = liveDataControls(made.ctx, { ...made.nested, detail: 'data-backup' });
    assert.deepEqual(await minute(), [], 'a page that shows no memory measures none');
    nested.isConnected = false;
});
test('a read that failed is made good as the owner comes back', async (t) => {
    seeing.clear();
    const made = install({ usage: { kind: 'failed' } }), root = shown(t, made);
    await flush();
    assert.match(text(row(root, 'Memory')), /couldn’t measure your memory/u);
    made.ctx.memoryDetails.measure = () => { made.keeps.usage = undefined; return Promise.resolve(); };
    back();
    await flush();
    assert.match(text(row(root, 'Memory')), /12 memories, 3\.4 KB\./u);
});
test('more room is offered only where the computer is on and the page’s commands are this install’s', (t) => {
    const made = install(), root = shown(t, made), link = () => byId(root, 'kept-grow');
    assert.equal(link().hidden, false);
    for (const [keeps, why] of [[{ disk: { ...DISK, state: 'off', off: 'not_here' } }, 'off'], [{ disk: { ...DISK, off: 'not_opened' } }, 'failed to start, left open'], [{ disk: { ...DISK, state: 'absent' } }, 'not there'], [{ disk: { ...DISK, state: 'closed' } }, 'closed'], [{ disk: DISK, windows: true }, 'the Windows setup’s, whose terminal has no sudo']]) {
        Object.assign(made.keeps, keeps);
        t.mock.timers.tick(1000);
        assert.deepEqual([link().hidden, row(root, 'Your agent’s computer') === undefined], [true, false], why);
        Object.assign(made.keeps, { disk: DISK, windows: false });
        t.mock.timers.tick(1000);
        assert.equal(link().hidden, false);
    }
});
test('the pages within keep up: a backup made in a terminal is said once what’s set up is read again', async (t) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    const made = install({ disk: undefined }), root = liveDataControls(made.ctx, { ...made.nested, detail: 'data-backup' });
    assert.deepEqual(made.asked.splice(0), ['setup'], 'it shows no memory and no inbox');
    assert.match(text(root), /with sudo/u);
    await flush();
    Object.assign(made.keeps, { disk: DISK, windows: true });
    t.mock.timers.tick(1000);
    assert.match(text(root), /No backup has been made yet.*open PowerShell.*wsl -d hatchling-wsl -u root -- hatchling-broker backup/u);
    const before = all(root, element => element.tagName === 'button');
    t.mock.timers.tick(14000);
    assert.deepEqual(made.asked, ['setup']);
    made.keeps.lastBackup = Math.floor(Date.now() / 1000) - 120;
    await flush();
    assert.match(text(root), /Your last backup was made today\./u);
    assert.deepEqual(all(root, element => element.tagName === 'button'), before, 'a control stays the one that was pressed');
    const reset = liveDataControls(made.ctx, { ...made.nested, detail: 'data-reset' });
    made.keeps.windows = false;
    t.mock.timers.tick(1000);
    assert.match(text(reset), /with sudo.*sudo hatchling-broker reset agent/u);
});
test('what’s found to be another way isn’t put under a press, and is once it’s let go (#1462)', async (t) => {
    t.mock.timers.enable({ apis: ['setInterval', 'setTimeout'] });
    const page = new EventTarget(), stop = watchPresses(page);
    t.after(stop);
    for (const by of ['the clock', 'a read']) {
        const made = install(), root = liveDataControls(made.ctx, { ...made.nested, detail: 'data-reset' });
        // It looks each second, and once what it reads as it opens is read: that hasn't ended yet, for the second.
        if (by === 'the clock') {
            await flush();
            t.mock.timers.tick(500);
        }
        assert.match(text(root), /with sudo/u);
        page.dispatchEvent(new Event('pointerdown'));
        made.keeps.windows = true;
        if (by === 'the clock')
            t.mock.timers.tick(500);
        await flush();
        assert.match(text(root), /with sudo/u, by);
        page.dispatchEvent(new Event('pointerup'));
        t.mock.timers.tick(0);
        assert.doesNotMatch(text(root), /with sudo/u, by);
    }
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
const at = (made, detail) => {
    const root = liveDataControls(made.ctx, { ...made.nested, detail }), said = text(root);
    // Its clock ends with it.
    root.isConnected = false;
    return said;
};
test('each reset says what it clears, that it can’t be undone, that it asks, and what its backup leaves out', (t) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    assert.equal(DATA_TITLES['data-reset'], 'Reset Hatchling');
    const said = at(install(), 'data-reset');
    assert.match(said, /A reset can’t be undone\. Each one asks you to confirm and makes a backup first\./u);
    assert.match(said, /doesn’t hold the files in your agent’s computer/u);
    for (const words of ['Clears the main chat and every side chat, what you wrote in earlier conversations, and the records of what the model was sent', 'Clears the main chat and every side chat, what you wrote in earlier conversations, its memory, goals', 'sudo hatchling-broker reset conversation', 'sudo hatchling-broker reset agent', 'sudo hatchling-broker reset everything', 'the Library, and everything in its computer: the files you gave it too', 'your sign-ins, the sites you allowed or blocked', 'its memory, goals, schedules and work, the list of addresses it opened', 'the output gate’s log and your overrides of it', 'and what opens your vault'])
        assert.ok(said.includes(words), words);
    assert.match(at(install({ windows: true }), 'data-reset'), /open PowerShell from the Start menu yourself.*wsl -d hatchling-wsl -u root -- hatchling-broker reset agent/u);
});
test('the backup says when the last was made, what it leaves out, and that restoring replaces what’s here', (t) => {
    t.mock.timers.enable({ apis: ['setInterval'] });
    const now = Math.floor(Date.now() / 1000);
    assert.match(at(install(), 'data-backup'), /newest five are kept\. It doesn’t hold the files in your agent’s computer.*No backup has been made yet\..*sudo hatchling-broker backup.*in place of what’s here now\. That can’t be undone/u);
    assert.match(at(install({ lastBackup: now - 3 * 86400, windows: true }), 'data-backup'), /Your last backup was made 3 days ago\..*Hatchling Tools → Make a backup/u);
    assert.doesNotMatch(at(install({ disk: undefined }), 'data-backup'), /last backup was made|No backup/u, 'not read, nothing is said of it');
    assert.match(at(install({ windows: true }), 'data-space'), /Hatchling Tools → Free up disk space, in the Start menu.*never removes your data/u);
});
test('the privacy note is true of the model in use and the vault’s protection', (t) => {
    const LOCAL = 'http://localhost:11434/v1', HOSTED = 'https://api.openai.com/v1', THROUGH = 'https://openrouter.ai/api/v1';
    assert.match(privacySaid(HOSTED), /What you say, and what the agent reads, goes to your model, hosted at api\.openai\.com\./u);
    assert.match(privacyNote(HOSTED, null), /With a hosted model, it goes to that company\./u);
    // OpenRouter passes it on: both are said, and no other host is taken for it.
    for (const endpoint of [THROUGH, 'https://eu.openrouter.ai/api/v1']) {
        assert.match(privacySaid(endpoint), /What you say, and what the agent reads, goes to OpenRouter and the model’s host\./u);
        assert.match(privacyNote(endpoint, null), /All of it goes to OpenRouter and the model’s host, the company that runs the model there\./u);
        assert.doesNotMatch(privacyNote(endpoint, null), /that company|on this machine keeps/u);
    }
    assert.doesNotMatch(privacySaid('https://notopenrouter.ai/v1'), /OpenRouter/u);
    assert.match(privacyNote(null, null), /it goes to that company; through OpenRouter, to OpenRouter and the model’s host/u);
    assert.match(privacySaid(LOCAL), /your model runs here too/u);
    assert.doesNotMatch(privacySaid(null), /runs here|hosted at/u);
    for (const endpoint of [HOSTED, THROUGH, LOCAL, null])
        assert.match(privacySaid(endpoint), /no Hatchling account or server, and no telemetry/u);
    assert.match(privacyNote(HOSTED, null), /Your model is hosted at api\.openai\.com\. It gets what you say/u);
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
    assert.match(text(note.content), /Your model is on this machine\..*a code from your authenticator app opens your vault, and no backup codes are left\. What makes the app’s codes is on the same disk, so a stolen disk still opens it/u);
    all(note.content, element => element.tagName === 'button')[0].fire('click');
    assert.deepEqual(made.went, [['closed'], ['settings', 'security']]);
});
