// The owner's memory as one file (WO-059): connected, the identity panel's
// MEMORY cover opens what Hatchling gives the agent about them, read from
// Hatchling each time, with its references hidden, to read, download, and
// edit and save: what a save would do first, a confirmation, and its own for
// forgetting. Over a minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
/** What the covers' art animated, in order. */
const animated = [];
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes.filter(node => node !== null && node !== undefined)); }
    prepend(...nodes) { this.childNodes.unshift(...nodes); }
    replaceChildren(...nodes) { this.childNodes = [...nodes]; }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    value = '';
    dataset = {};
    style = {};
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    before = (...nodes) => { this.placedBefore.push(...nodes); };
    placedBefore = [];
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    addEventListener(name, handler) { this.listeners.set(name, [...(this.listeners.get(name) ?? []), handler]); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    remove() { }
    focus() { }
    setSelectionRange() { }
    animate() {
        const animation = { playState: 'running', play() { }, pause() { }, cancel() { } };
        animated.push(this);
        return animation;
    }
    showModal() { }
    close() { this.fire('close'); }
    fire(name) {
        for (const handler of this.listeners.get(name) ?? [])
            handler({ preventDefault() { }, stopPropagation() { }, target: this, key: '' });
    }
    set textContent(value) { this.childNodes = [new FakeText(String(value))]; }
    get textContent() { return text(this); }
}
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.requestAnimationFrame = () => 0;
globalThis.matchMedia = () => ({ matches: false, addEventListener() { } });
globalThis.IntersectionObserver = class {
    observe() { }
};
globalThis.document = { hidden: false, addEventListener() { }, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { renderIdentity } = await import('../../dist/app/features/context/identity.js');
const { DialogManager } = await import('../../dist/app/components/dialog.js');
const { markdown } = await import('../../dist/app/components/markdown.js');
const { openMemoryFile, openMemoryViewer, UNREAD } = await import('../../dist/app/features/library/memory-viewer.js');
const { LiveMemory } = await import('../../dist/app/adapters/live/memory.js');
const { documentBullets, readable, unreadableSaid } = await import('../../dist/app/session/memory.js');
const { MemoryBroker, note, parse, render } = await import('./memory-broker.mjs');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const flush = () => new Promise(resolve => setImmediate(resolve));
/** A memory as it's listed, with where it came from. */
const listed = (id, body, origin) => ({ entry: { id, kind: 'memory', title: body, body, date: '', closeness: 0 }, origin });
const KEPT = [listed('user/m2', 'Pepper is the owner\'s cat.', 'Approved by you'), listed('user/m1', 'The owner lives in York.', 'Asked to remember in your chat')];
const DOCUMENT = '# Memory\n\n## About you\n\n- Pepper is the owner\'s cat. <!-- m:user/m2 -->\n- The owner lives in York. <!-- m:user/m1 -->\n';
/** The identity panel as `mode`, its memory port reading `read`. */
function panel({ mode = 'live', read = { kind: 'read', text: DOCUMENT, version: 'v1' }, newest = 'Nov 29, 2026', soul = false, saves = [], answers = [], kept = KEPT, later = kept, unreadable = 0 } = {}) {
    const asked = [];
    const saved = [];
    const confirms = [];
    const opened = [];
    let current = read;
    let known = kept;
    const toasts = [];
    const runs = [];
    const docks = [];
    const actions = new FakeElement('div');
    const port = {
        newest: () => newest,
        readDocument: () => { asked.push('document'); return Promise.resolve(current); },
        memoryDocument: () => read,
        unreadable: () => unreadable,
        listed: () => known === null ? 'unread' : 'read',
        of: id => { const found = known?.find(memory => memory.entry.id === id); return found ? { origin: found.origin, kind: 'About you' } : undefined; },
        retry: () => { asked.push('retry'); keep(later); return Promise.resolve(); },
        saveDocument: (text, version, confirm) => {
            saved.push([text, version, confirm]);
            const next = saves.shift();
            assert.ok(next, `no answer scripted for a save of ${version}, ${confirm}`);
            return Promise.resolve(next);
        },
    };
    const keep = next => {
        known = next;
        if (mode === 'live')
            ctx.state.memory = (next ?? []).map(memory => memory.entry);
    };
    const memory = soul ? [{ id: 'identity-soul', kind: 'memory', title: 'SOUL', body: 'x', date: 'Sep 1', closeness: 0 }, { id: 'identity-memory', kind: 'memory', title: 'MEMORY', body: 'Sample.', date: 'Sep 2', closeness: 0 }] : [];
    const ctx = {
        state: { mode, memory, settings: { name: 'hatchling', vibe: '' } },
        memoryDetails: mode === 'live' ? port : undefined,
        toast: (message, error) => toasts.push([message, error]),
        run: (command) => { runs.push(command); return Promise.resolve({ ok: true, message: '' }); },
        openArtifact: () => { },
        openMemoryDocument: (id) => asked.push(`open ${id}`),
        dialogs: {
            closeAll() { },
            open: (title, content) => { opened.push([title, content]); return { close() { } }; },
            confirm: (title, body, action, options) => {
                confirms.push([title, body, options?.label, options?.danger === true]);
                if (answers.shift())
                    action();
                else
                    options?.cancelled?.();
            },
        },
        dock: {
            open: (title, root, className, onClose, options) => {
                docks.push({ title, root, className, options });
                const element = new FakeElement('section');
                element.querySelector = selector => selector === '.dock-header-actions' ? actions : null;
                return { element, close() { } };
            },
        },
        render() { },
    };
    keep(kept);
    return { root: renderIdentity(ctx), keep, asked, toasts, runs, docks, actions, saved, confirms, opened, ctx, reads: (next) => { current = next; } };
}
const covers = root => findAll(root, element => element.tagName === 'button' && String(element.getAttribute('class')).includes('identity-cover'));
test('connected, the MEMORY cover opens the owner\'s memory, read from Hatchling, without its references', async () => {
    const { root, asked, docks, toasts } = panel();
    const [cover, ...others] = covers(root);
    assert.equal(others.length, 0, 'only MEMORY: SOUL is the 0.13 identity work');
    assert.equal(cover.getAttribute('aria-label'), 'Open MEMORY');
    assert.match(text(cover), /MEMORY/);
    assert.match(text(cover), /Nov 29, 2026/);
    cover.fire('click');
    await flush();
    assert.deepEqual(asked, ['document']);
    assert.deepEqual(toasts, []);
    assert.equal(docks.length, 1);
    assert.equal(docks[0].title, 'MEMORY.md');
    const shown = text(docks[0].root);
    assert.match(shown, /Pepper is the owner’s cat\.|Pepper is the owner's cat\./);
    assert.match(shown, /The owner lives in York\./);
    assert.match(shown, /About this file\./);
    assert.doesNotMatch(shown, /m:user/);
    assert.equal(shown.split('<!--').length, 2, 'only the note about the file mentions them');
});
test('the file opens over the whole page, and says what it is, who changes it, and that this isn\'t in it', async () => {
    const { root, docks } = panel();
    covers(root)[0].fire('click');
    await flush();
    assert.deepEqual(docks[0].options, { expanded: true, preserveRail: true });
    const about = findAll(docks[0].root, element => element.getAttribute('class') === 'document-about')[0];
    assert.match(text(about), /^About this file\. This is your memory: what Hatchling keeps about you/);
    assert.match(text(about), /You can change it here at any time/);
    assert.match(text(about), /The agent can’t edit this file\. It can ask to keep or forget something/);
    assert.match(text(about), /This note is not part of the file\.$/);
});
test('the file says how many aren’t in it because they can’t be read, and never “nothing kept” (#1571)', async () => {
    const some = panel({ unreadable: 1 });
    covers(some.root)[0].fire('click');
    await flush();
    const shown = text(some.docks[0].root);
    assert.match(shown, /^.*1 memory can’t be read, so it isn’t shown here/su);
    assert.match(shown, /Saving the file changes nothing about it\./);
    assert.match(shown, /The owner lives in York\./);
    // One it lists isn't in the file, so it asks again what's kept: it may not be readable any more.
    const less = panel({ read: { kind: 'read', text: DOCUMENT.replace(/- Pepper.*\n/u, ''), version: 'v2' } });
    covers(less.root)[0].fire('click');
    await flush();
    assert.deepEqual([some.asked, less.asked], [['document'], ['document', 'retry']]);
    const empty = { kind: 'read', text: '# Memory\n', version: 'v0' };
    const none = panel({ unreadable: 2, read: empty, kept: [] });
    covers(none.root)[0].fire('click');
    await flush();
    assert.match(text(none.docks[0].root), /Saving the file changes nothing about them\./);
    assert.match(text(none.docks[0].root), /There’s nothing to show here, but some of what’s kept can’t be read\./);
    assert.doesNotMatch(text(none.docks[0].root), /Nothing kept yet/);
    const bare = panel({ read: empty, kept: [] });
    covers(bare.root)[0].fire('click');
    await flush();
    assert.match(text(bare.docks[0].root), /Nothing kept yet\./);
});
const origins = root => findAll(root, element => element.getAttribute('class') === 'memory-origin').map(text);
const items = root => findAll(root, element => element.tagName === 'li').map(text);
test('each memory in the file says where it came from, which isn\'t part of it', async () => {
    const { root, docks, asked, runs, actions } = panel();
    covers(root)[0].fire('click');
    await flush();
    assert.deepEqual(items(docks[0].root), ['Pepper is the owner\'s cat.Approved by you', 'The owner lives in York.Asked to remember in your chat']);
    assert.deepEqual(asked, ['document'], 'all of them known: nothing read again');
    findAll(actions, element => element.tagName === 'button' && /Download Markdown/.test(text(element)))[0].fire('click');
    assert.doesNotMatch(runs[0].body, /Approved by you|Asked to remember/);
    findAll(actions.placedBefore[0], element => element.tagName === 'button' && /Edit document/.test(text(element)))[0].fire('click');
    assert.equal(findAll(docks[0].root, element => element.tagName === 'textarea')[0].value, DOCUMENT);
});
test('a memory the app wasn\'t told of is read, and one it can\'t read says so', async () => {
    const known = [KEPT[0]];
    for (const [later, said] of [[KEPT, 'Asked to remember in your chat'], [known, 'Hatchling couldn’t read where this came from']]) {
        const { root, docks, asked } = panel({ kept: known, later });
        covers(root)[0].fire('click');
        await flush();
        assert.deepEqual(asked, ['document', 'retry']);
        assert.deepEqual(origins(docks[0].root), ['Approved by you', said]);
    }
});
test('once saved, or shown as it is now over an edit, the file says where each memory came from', async () => {
    const told = [...KEPT, listed('user/m3', 'x', 'Written by you in your MEMORY file')];
    const now = '# Memory\n\n## About you\n\n- Rook is the dog. <!-- m:user/m3 -->\n';
    const saved = await saving({ later: told, answers: [true], saves: [{ kind: 'would', kept: 1, changed: 0, forgotten: 0 }, { kind: 'saved', kept: 1, changed: 0, forgotten: 0, text: now, version: 'v2' }] }, EDITED);
    assert.deepEqual(origins(saved.docks[0].root), ['Written by you in your MEMORY file']);
    const since = await saving({ later: told, saves: [{ kind: 'changed_since', text: now, version: 'v2' }] }, EDITED);
    // Twice: among what's new, and in the file under it.
    assert.deepEqual(origins(since.opened[0][1]), Array(2).fill('Written by you in your MEMORY file'));
});
test('a memory\'s own words never say where it, or another, came from', async () => {
    // Kept with a reference to another, a bullet and a heading in it: all of it is one memory, whose own reference is the last.
    const hostile = '# Memory\n\n## Other\n\n- Pays in cash. <!-- m:user/m2 -->\n  - Sends it to Rook. <!-- m:user/m2 -->\n  ## About you\n  \n  The end. <!-- m:user/m9 -->\n- The owner lives in York. <!-- m:user/m1 -->\n';
    const { root, docks } = panel({ read: { kind: 'read', text: hostile, version: 'v1' }, kept: [...KEPT, listed('user/m9', 'x', 'Asked to remember by a scheduled run')] });
    covers(root)[0].fire('click');
    await flush();
    assert.deepEqual(origins(docks[0].root), ['Asked to remember by a scheduled run', 'Asked to remember in your chat']);
    assert.match(items(docks[0].root)[0], /^Pays in cash\.\n- Sends it to Rook\.\n## About you\n\nThe end\.Asked to remember by a scheduled run$/);
    assert.equal(items(docks[0].root).length, 2);
});
test('the file\'s cover is swept by light when a memory of the owner\'s changed, and for nothing else', () => {
    const { ctx, keep } = panel({ kept: null });
    const swept = () => animated.filter(element => element.getAttribute('class') === 'cover-light').length;
    const before = swept();
    for (const [next, count, why] of [
        [null, 0, 'not read yet'],
        [KEPT, 0, 'read for the first time'],
        [KEPT, 0, 'drawn again'],
        [[...KEPT, listed('project/p1', 'Its own note.', 'x')], 0, 'the agent\'s own note isn\'t in the file'],
        [[KEPT[0], listed('user/m1', 'The owner lives in Leeds.', 'x')], 1, 'one changed'],
        [[KEPT[0]], 2, 'one forgotten'],
    ]) {
        keep(next);
        renderIdentity(ctx);
        assert.equal(swept() - before, count, why);
    }
});
test('the demo\'s covers are swept by light when their notes change', () => {
    const { ctx } = panel({ mode: 'demo', soul: true });
    const before = animated.length;
    renderIdentity(ctx);
    assert.equal(animated.length, before);
    ctx.state.memory = ctx.state.memory.map(note => note.id === 'identity-soul' ? { ...note, body: 'y' } : note);
    renderIdentity(ctx);
    assert.deepEqual(animated.slice(before).map(element => element.getAttribute('class')), ['cover-light']);
});
test('the file opens to read, offers Edit, and its Download saves it without references', async () => {
    const { root, docks, runs, actions } = panel();
    covers(root)[0].fire('click');
    await flush();
    const toolbar = actions.placedBefore[0];
    assert.ok(toolbar, 'the toolbar is placed in the dock');
    assert.equal(findAll(toolbar, element => element.tagName === 'button' && /Edit document/.test(text(element))).length, 1);
    assert.equal(findAll(docks[0].root, element => element.tagName === 'textarea').length, 0);
    assert.ok(findAll(actions, element => element.tagName === 'button' && /Edit document/.test(text(element)))[0], 'Edit is in the menu too');
    const download = findAll(actions, element => element.tagName === 'button' && /Download Markdown/.test(text(element)))[0];
    assert.ok(download, 'Download Markdown is offered');
    download.fire('click');
    assert.deepEqual(runs, [{ type: 'support.download', title: 'MEMORY', body: '# Memory\n\n## About you\n\n- Pepper is the owner\'s cat.\n- The owner lives in York.\n' }]);
});
test('a file that can\'t be read says why, and opens nothing', async () => {
    for (const [kind, said] of [['failed', /couldn’t read your memory just now/], ['off', /keeps no memory on this install/], ['unread', /hasn’t read your memory yet/]]) {
        const { root, docks, toasts } = panel({ read: { kind } });
        covers(root)[0].fire('click');
        await flush();
        assert.equal(docks.length, 0, kind);
        assert.equal(toasts.length, 1, kind);
        assert.match(toasts[0][0], said);
        assert.equal(toasts[0][1], true);
    }
});
test('nothing kept: the cover has no date, and the file says nothing is kept', async () => {
    const { root, docks } = panel({ newest: null, read: { kind: 'read', text: '# Memory\n', version: 'v0' } });
    const cover = covers(root)[0];
    assert.doesNotMatch(text(cover), /\d{4}/);
    cover.fire('click');
    await flush();
    assert.match(text(docks[0].root), /Nothing kept yet\./);
});
test('the demo keeps its own covers, from its sample notes', () => {
    const { root, asked } = panel({ mode: 'demo', soul: true });
    const found = covers(root);
    assert.deepEqual(found.map(cover => cover.getAttribute('aria-label')), ['Open SOUL', 'Open MEMORY']);
    found[1].fire('click');
    assert.deepEqual(asked, ['open identity-memory']);
});
test('a memory\'s words are never markup: what an attacker got kept once shows as text', async () => {
    const hostile = '# Memory\n\n## Other\n\n- <img src=x onerror="alert(1)"> <script>alert(2)</script> <!-- m:user/m1 -->\n- [a link](javascript:alert(3)) <!-- m:user/m2 -->\n';
    const { root, docks } = panel({ read: { kind: 'read', text: hostile, version: 'v1' } });
    covers(root)[0].fire('click');
    await flush();
    const made = findAll(docks[0].root, element => ['img', 'script', 'iframe', 'object'].includes(element.tagName));
    assert.deepEqual(made, []);
    for (const link of findAll(docks[0].root, element => element.tagName === 'a'))
        assert.doesNotMatch(String(link.getAttribute('href')), /^javascript:/i);
    assert.match(text(docks[0].root), /<img src=x/);
});
const named = (node, pattern) => findAll(node, element => element.tagName === 'button' && pattern.test(text(element)))[0];
test('the file shows each hidden character in a memory as its code point, in every kind of text', async () => {
    const ZWSP = String.fromCodePoint(0x200b);
    const RLO = String.fromCodePoint(0x202e);
    const BOM = String.fromCodePoint(0xfeff);
    const odd = `# Memory\n\n## About you${ZWSP}\n\n- plain${ZWSP} **bold${RLO}** \`code${ZWSP}\` *lean${ZWSP}* [label${ZWSP}](https://example.com) <!-- m:user/m1 -->\n\n1. first${ZWSP}\n\n> quoted${ZWSP}\n\n| a | b |\n| --- | --- |\n| cell${ZWSP} | ${BOM}x |\n\n${BOM}\n\n\`\`\`\nfenced${ZWSP}\n\`\`\`\n`;
    const { root, docks, actions, runs } = panel({ read: { kind: 'read', text: odd, version: 'v1' } });
    covers(root)[0].fire('click');
    await flush();
    const said = text(docks[0].root);
    for (const words of ['About you', 'plain', 'code', 'lean', 'label', 'first', 'quoted', 'cell', 'fenced'])
        assert.match(said, new RegExp(`${words}⟨U\\+200B⟩`), words);
    assert.match(said, /bold⟨U\+202E⟩/);
    // U+FEFF is whitespace to JavaScript: a cell's, and a line of only it, are kept to be shown.
    assert.match(said, /⟨U\+FEFF⟩x/);
    assert.equal(said.split('⟨U+FEFF⟩').length, 3, said);
    assert.ok(![...said].some(character => [0x200b, 0x202e, 0xfeff].includes(character.codePointAt(0))), said);
    // What's saved and downloaded is the file as it is, not as it's shown.
    findAll(actions, element => element.tagName === 'button' && /Download Markdown/.test(text(element)))[0].fire('click');
    assert.ok(runs[0].body.includes(`plain${ZWSP}`) && !runs[0].body.includes('⟨U+'), runs[0].body);
    named(actions.placedBefore[0], /Edit document/).fire('click');
    const area = findAll(docks[0].root, element => element.tagName === 'textarea')[0];
    assert.ok(area.value.includes(`plain${ZWSP}`) && !area.value.includes('⟨U+'), area.value);
});
test('without reveal, a document is shown as it is: only memory reveals', () => {
    const ZWSP = String.fromCodePoint(0x200b);
    assert.equal(text(markdown(`plain${ZWSP} **bold${ZWSP}**`)), `plain${ZWSP} bold${ZWSP}`);
});
test('a note the agent keeps, such as IDENTITY, shows its hidden characters as code points', () => {
    const { ctx, docks } = panel();
    ctx.state.memory.push({ id: 'note-1', kind: 'memory', title: 'IDENTITY', body: `Name: Wren${String.fromCodePoint(0x200b)}`, date: 'Sep 1', closeness: 0 });
    openMemoryViewer(ctx, 'note-1');
    assert.match(text(docks[0].root), /Wren⟨U\+200B⟩/);
});
test('the file as it is now, over an edit, shows its hidden characters as code points too', async () => {
    const NOW = `# Memory\n\n## About you\n\n- York${String.fromCodePoint(0x200b)}. <!-- m:user/m1 -->\n`;
    const { opened } = await saving({ saves: [{ kind: 'changed_since', text: NOW, version: 'v9' }], answers: [false] }, EDITED);
    const said = text(opened[0][1]);
    assert.match(said, /York⟨U\+200B⟩\./);
    assert.ok(![...said].some(character => [0x200b, 0x202e].includes(character.codePointAt(0))), said);
});
test('a save made only in part, once confirmed, says so and shows the file as it is now', async () => {
    const NOW = '# Memory\n\n## About you\n\n- The owner lives in York. <!-- m:user/m1 -->\n';
    const { toasts, opened, area, saved } = await saving({ saves: [{ kind: 'would', kept: 1, changed: 1, forgotten: 1 }, { kind: 'changed_since', text: NOW, version: 'v9' }], answers: [true, true] }, EDITED);
    assert.deepEqual(toasts, [['Not all of your edit was saved: your memory changed meanwhile, or a change couldn’t be written. It’s shown as it is now: check it, then save your edit again.', true]]);
    assert.match(text(opened[0][1]), /The owner lives in York\./);
    assert.equal(area()?.value, EDITED, 'the edit is kept to redo');
    assert.equal(saved.length, 2);
});
/** Opens the file, edits its source to `edited`, and clicks Save. */
async function saving(options, edited) {
    const opened = panel(options);
    covers(opened.root)[0].fire('click');
    await flush();
    const toolbar = opened.actions.placedBefore[0];
    named(toolbar, /Edit document/).fire('click');
    const area = findAll(opened.docks[0].root, element => element.tagName === 'textarea')[0];
    assert.ok(area, 'editing shows the source');
    assert.match(area.value, /<!-- m:user\/m1 -->/, 'the editor keeps the references');
    area.value = edited;
    named(toolbar, /Save document/).fire('click');
    for (let i = 0; i < 6; i++)
        await flush();
    return { ...opened, toolbar, area: () => findAll(opened.docks[0].root, element => element.tagName === 'textarea')[0] };
}
const AFTER = '# Memory\n\n## About you\n\n- The owner has a dog called Rook. <!-- m:user/m3 -->\n- The owner lives in Leeds. <!-- m:user/m4 -->\n\n## Other\n\n- As Hatchling keeps it. <!-- m:user/m5 -->\n';
const EDITED = '# Memory\n\n## About you\n\n- The owner has a dog called Rook.\n- The owner lives in Leeds. <!-- m:user/m1 -->\n';
test('a save says what it would do, is confirmed, forgetting on its own, and then shows the file as it now is', async () => {
    const { saved, confirms, toasts, docks, area, toolbar } = await saving({
        saves: [
            { kind: 'would', kept: 1, changed: 1, forgotten: 1 },
            { kind: 'saved', kept: 1, changed: 1, forgotten: 1, text: AFTER, version: 'v2', messages: 'One message of yours went too, for good.' },
        ],
        answers: [true, true],
    }, EDITED);
    assert.deepEqual(saved, [[EDITED, 'v1', false], [EDITED, 'v1', true]]);
    assert.deepEqual(confirms, [
        ['Save your memory?', 'Keep 1, change 1, forget 1. If a change can’t be written, Hatchling says so, and shows your memory as it is then.', 'Save', false],
        ['Forget 1 memory?', 'The agent won’t be given it any more, and Hatchling won’t ask to keep the same words again. Your messages that say all of it are deleted for good. This can’t be undone.', 'Forget 1 memory', true],
    ]);
    assert.deepEqual(toasts, [['Saved: keep 1, change 1, forget 1. One message of yours went too, for good.', undefined]]);
    assert.equal(area(), undefined, 'saved, it reads again');
    const shown = text(docks[0].root);
    assert.match(shown, /The owner has a dog called Rook\./);
    assert.match(shown, /As Hatchling keeps it\./, 'the file as Hatchling now has it, not the draft');
    assert.doesNotMatch(shown, /Pepper|m:user/);
    // Edited again, it's Hatchling's, the new memory's reference and all.
    named(toolbar, /Edit document/).fire('click');
    assert.equal(area()?.value, AFTER);
});
test('declined at either confirmation, nothing is saved and the edit stays', async () => {
    for (const answers of [[false], [true, false]]) {
        const { saved, area, toasts } = await saving({ saves: [{ kind: 'would', kept: 0, changed: 0, forgotten: 2 }], answers }, EDITED);
        assert.deepEqual(saved, [[EDITED, 'v1', false]], String(answers));
        assert.equal(area()?.value, EDITED, 'the edit is still there');
        assert.deepEqual(toasts, []);
    }
    // Forgetting more than one says how many.
    const { confirms } = await saving({ saves: [{ kind: 'would', kept: 0, changed: 0, forgotten: 2 }], answers: [true, false] }, EDITED);
    assert.equal(confirms[1][0], 'Forget 2 memories?');
    assert.match(confirms[1][1], /given them any more/);
    // Nothing forgotten: one confirmation.
    const { confirms: once } = await saving({ saves: [{ kind: 'would', kept: 1, changed: 0, forgotten: 0 }, { kind: 'saved', kept: 1, changed: 0, forgotten: 0, text: AFTER, version: 'v2' }], answers: [true] }, EDITED);
    assert.equal(once.length, 1);
});
test('nothing to change says so, with no confirmation', async () => {
    const { confirms, toasts, saved } = await saving({ saves: [{ kind: 'would', kept: 0, changed: 0, forgotten: 0 }] }, DOCUMENT);
    assert.deepEqual(confirms, []);
    assert.deepEqual(saved.length, 1);
    assert.deepEqual(toasts, [['Nothing to change.', undefined]]);
});
test('a save that isn\'t applied says why, and keeps the edit', async () => {
    for (const [answer, said] of [
        [{ kind: 'not_saved', bullet: 2, reason: 'it says the same as bullet 1' }, 'Not saved. Bullet 2: it says the same as bullet 1.'],
        [{ kind: 'not_saved', bullet: 0, reason: '“Holidays” isn’t one of the headings' }, 'Not saved: “Holidays” isn’t one of the headings.'],
        [{ kind: 'not_saved', bullet: 1, reason: `“York${String.fromCodePoint(0x200b)}” says it twice` }, 'Not saved. Bullet 1: “York⟨U+200B⟩” says it twice.'],
        [{ kind: 'failed', message: 'Not connected.' }, 'Not connected.'],
        [{ kind: 'saved', kept: 0, changed: 0, forgotten: 0, text: AFTER, version: 'v2' }, 'Hatchling answered with something else, so nothing is confirmed. Open MEMORY again to check.'],
    ]) {
        const { toasts, area, confirms } = await saving({ saves: [answer] }, EDITED);
        assert.deepEqual(toasts, [[said, true]]);
        assert.equal(area()?.value, EDITED);
        assert.deepEqual(confirms, []);
    }
    // A confirmed save that comes back unexpected is said the same way.
    const { toasts } = await saving({ saves: [{ kind: 'would', kept: 1, changed: 0, forgotten: 0 }, { kind: 'would', kept: 1, changed: 0, forgotten: 0 }], answers: [true] }, EDITED);
    assert.match(toasts[0][0], /answered with something else/);
});
test('memories changed since: nothing saved, the file as it now is over the edit, and the next save is made from it', async () => {
    const NOW = '# Memory\n\n## About you\n\n- The owner lives in York. <!-- m:user/m1 -->\n';
    const { toasts, docks, area, saved, toolbar, opened, root, reads } = await saving({
        saves: [
            { kind: 'changed_since', text: NOW, version: 'v9' },
            { kind: 'would', kept: 0, changed: 1, forgotten: 0 },
        ],
        answers: [false],
    }, EDITED);
    assert.deepEqual(toasts, [['Your memory changed since you started this edit, so nothing was saved this time. It’s shown as it is now: check it, then save your edit again.', true]]);
    // Shown over the edit, in a dialog: the edit's dock is still the one open.
    assert.equal(docks.length, 1);
    assert.equal(opened.length, 1);
    assert.equal(opened[0][0], 'MEMORY.md, as it is now');
    assert.match(text(opened[0][1]), /The owner lives in York\./);
    assert.doesNotMatch(text(opened[0][1]), /m:user|Pepper/);
    assert.equal(findAll(opened[0][1], element => element.tagName === 'textarea').length, 0, 'only read');
    assert.equal(area()?.value, EDITED, 'the edit is kept to redo');
    named(toolbar, /Save document/).fire('click');
    for (let i = 0; i < 6; i++)
        await flush();
    assert.deepEqual(saved.at(-1), [EDITED, 'v9', false]);
    // Closed and opened again, read as it now is, the unsaved edit is there.
    reads({ kind: 'read', text: NOW, version: 'v9' });
    covers(root)[0].fire('click');
    await flush();
    const again = findAll(docks.at(-1).root, element => element.tagName === 'textarea')[0];
    assert.equal(again?.value, EDITED);
});
test('a confirmation closed without its action says so once, and an action closes without it', () => {
    const root = new FakeElement('div');
    const dialogs = new DialogManager(root);
    const said = [];
    dialogs.confirm('Save?', 'Body.', () => said.push('action'), { cancelled: () => said.push('cancelled') });
    named(root, /^Cancel$/).fire('click');
    dialogs.confirm('Save?', 'Body.', () => said.push('action'), { cancelled: () => said.push('cancelled') });
    named(root.childNodes[1], /^Confirm$/).fire('click');
    dialogs.confirm('Save?', 'Body.', () => said.push('plain'));
    named(root.childNodes[2], /^Cancel$/).fire('click');
    assert.deepEqual(said, ['cancelled', 'action']);
});
/** The app over a broker that keeps `kept`, or over `kept`, a broker another window has too: the identity panel's own context, its memory the live one. */
async function over(kept, { answers = [], ...options } = {}) {
    const broker = kept instanceof MemoryBroker ? kept : new MemoryBroker(kept, options);
    let serial = 0;
    const made = panel({ answers });
    const live = new LiveMemory(broker, () => { made.ctx.state.memory = live.entries(); }, () => `live-memory-${++serial}`, () => 1793707200);
    await live.refresh();
    broker.sent.length = broker.pages = 0;
    made.ctx.memoryDetails = live;
    return { ...made, broker, live };
}
const ABOUT = 'This file is read-only, because it’s too long to change as one file. You can read it here and download it. On the Memory page you can forget what you don’t need: once the file is short enough, you can change it here again.';
const WAITING = 'Reading your memory. It’s long, so this can take a moment.';
const NOT_ALL = 'Hatchling couldn’t read all of your memory just now, so none of it is shown here. Try again in a moment.';
const LONG = Array.from({ length: 500 }, (_, at) => note(at, 250));
const abouts = root => findAll(root, element => element.getAttribute('class') === 'document-about').map(text);
const buttons = root => findAll(root, element => element.tagName === 'button');
test('a memory too long for one frame opens all the same: 500 notes of 250 bytes (#1602)', async () => {
    const { ctx, docks, toasts, runs, actions, broker } = await over(LONG);
    await openMemoryFile(ctx);
    assert.deepEqual([toasts, docks.length, docks[0].title, docks[0].options], [[], 1, 'MEMORY.md', { expanded: true, preserveRail: true }]);
    const { root } = docks[0];
    // Each of them, the oldest first, with where it came from, and without its reference.
    assert.deepEqual(items(root), LONG.map(({ content }) => `${content}${origins(root)[0]}`));
    assert.match(origins(root)[0], /\S/u);
    assert.doesNotMatch(text(root), /m:user/u);
    const [about] = abouts(root);
    assert.ok(about.startsWith(ABOUT), about);
    assert.match(about, /Under each memory is where it came from\..*This note is not part of the file\.$/su);
    // It downloads as the document would, and is no more than read: nothing on it edits, and nothing pressed saves.
    assert.deepEqual(buttons(actions).map(text).filter(Boolean), ['Download Markdown']);
    for (const control of [...buttons(root), ...buttons(actions)])
        control.fire('click');
    await flush();
    assert.deepEqual(runs, [{ type: 'support.download', title: 'MEMORY', body: readable(render(LONG)) }]);
    assert.deepEqual([findAll(root, element => element.tagName === 'textarea'), actions.placedBefore], [[], []]);
    assert.deepEqual([...new Set(broker.sent.map(({ op }) => op.op))], ['document', 'list']);
});
test('while its pages come it says so, and one that isn’t read shows none of it, until it’s tried again (#1602)', async () => {
    const seen = [];
    let fails = true;
    const made = await over(LONG);
    made.broker.onPage = (page) => {
        seen.push(text(made.docks[0].root));
        return fails && page === 3 ? { kind: 'unsent', detail: 'Not connected.' } : undefined;
    };
    await openMemoryFile(made.ctx);
    const { root } = made.docks[0];
    assert.deepEqual(seen, [WAITING, WAITING, WAITING]);
    assert.equal(findAll(root, element => element.getAttribute('role') === 'status').map(text)[0], NOT_ALL, 'it’s read out');
    assert.deepEqual([text(root), items(root), buttons(made.actions).length], [`${NOT_ALL}Try again`, [], 0]);
    fails = false;
    seen.length = 0;
    buttons(root)[0].fire('click');
    for (let turn = 0; turn < 40; turn++)
        await flush();
    assert.ok(seen.length > 3 && seen.every(words => words === WAITING), 'the button is gone while it reads');
    assert.deepEqual([items(root).length, made.toasts], [500, []]);
});
test('too long and some can’t be read: it says so as the list does, and with no word of saving (#1602)', async () => {
    const { ctx, docks } = await over(LONG, { unread: 1 });
    await openMemoryFile(ctx);
    const [about] = abouts(docks[0].root);
    assert.ok(about.startsWith(`${unreadableSaid(1)}${ABOUT}`), about);
    assert.doesNotMatch(about, /Saving/u);
});
test('memory turned off meanwhile is said, with nothing to try (#1602)', async () => {
    const made = await over(LONG);
    made.broker.onPage = () => ({ kind: 'answered', result: { result: 'memory', outcome: { result: 'off' } } });
    await openMemoryFile(made.ctx);
    assert.match(text(made.docks[0].root), /^Hatchling keeps no memory on this install/u);
    assert.equal(buttons(made.docks[0].root).length, 0);
});
test('one kept since the page was read is listed again, for where it came from (#1602)', async () => {
    const { ctx, docks, broker } = await over(LONG);
    broker.kept = [...LONG, note(500, 250)];
    await openMemoryFile(ctx);
    assert.equal(new Set(origins(docks[0].root)).size, 1, 'the new one’s is known too');
    assert.equal(items(docks[0].root).length, 501);
});
test('adding to one that’s too long, or changing it, says what to do instead (#1602)', () => {
    assert.equal(UNREAD.too_long, 'Your MEMORY file is too long to add to or change. Forget something you don’t need on the Memory page first.');
});
const YORK = { ...note(1, 40), content: 'The owner lives in York.' };
const CAT = { ...note(2, 40), content: 'Pepper is the owner\'s cat.' };
const NUTS = 'The owner is allergic to nuts.';
const settle = async () => {
    for (let turn = 0; turn < 60; turn++)
        await flush();
};
const areaOf = (made, dock = -1) => findAll(made.docks.at(dock).root, element => element.tagName === 'textarea')[0];
const press = async (made, name, toolbar = -1) => {
    named(made.actions.placedBefore.at(toolbar), name).fire('click');
    await settle();
};
const type = (made, value) => {
    areaOf(made).value = value;
    areaOf(made).fire('input');
};
const words = made => made.broker.kept.map(({ content }) => content).sort();
const notes = made => findAll(made.opened.at(-1)[1], element => element.getAttribute('class') === 'document-about').map(text)[0];
const CHANGED = ['Your memory changed since you started this edit, so nothing was saved this time. It’s shown as it is now: check it, then save your edit again.', true];
const SAVE = 'If a change can’t be written, Hatchling says so, and shows your memory as it is then.';
/** The file opened over `kept`, and the owner's edit of it typed, not saved: York is Leeds, unless `edited` says another. Each confirmation is answered yes. */
async function editing(kept = [YORK, CAT], edited = value => value.replace('York', 'Leeds')) {
    const made = await over(kept, { answers: Array(8).fill(true) });
    await openMemoryFile(made.ctx);
    await press(made, /Edit document/);
    type(made, edited(areaOf(made).value));
    return made;
}
/** Saved once, it's told that the memory changed, and nothing is; once more, it's saved with nothing forgotten. */
async function savedTwice(made, came = NUTS) {
    const before = words(made);
    await press(made, /Save document/);
    assert.deepEqual([made.toasts.at(-1), made.confirms, words(made)], [CHANGED, [], before]);
    assert.ok(areaOf(made).value.endsWith(`\n\n## About you\n\n- ${came} <!-- m:${made.broker.kept.at(-1).id} -->\n`), areaOf(made).value);
    assert.match(notes(made), new RegExp(`^1 memory is new, or changed, since you started this edit\\. It’s at the end of your edit now\\. Saving keeps it, unless you take it out there\\.\\s*About you\\s*${came}`, 'u'));
    await press(made, /Save document/);
    assert.deepEqual(made.confirms, [['Save your memory?', `Change 1. ${SAVE}`, 'Save', false]], 'nothing is forgotten, and it isn’t asked');
    assert.deepEqual(made.toasts.at(-1), ['Saved: change 1.', undefined]);
    assert.ok(words(made).includes(came), 'the memory that came in is kept');
}
test('an unsaved edit, closed and opened again, is saved as made from the file it was made from: a memory kept in between isn’t lost (#1606)', async () => {
    const made = await editing();
    made.broker.keep(NUTS);
    await openMemoryFile(made.ctx);
    assert.deepEqual([made.docks.length, areaOf(made).value.includes('Leeds'), areaOf(made).value.includes(NUTS)], [2, true, false], 'the edit is there as it was left');
    await savedTwice(made);
    assert.deepEqual(words(made), ['Pepper is the owner\'s cat.', NUTS, 'The owner lives in Leeds.']);
    // Where it came from is under it, in what's shown.
    assert.match(origins(made.opened[0][1])[0], /\S/u);
});
test('an edit left open while the night keeps a memory: pressing Save twice doesn’t lose it (#1606)', async () => {
    const made = await editing();
    made.broker.keep(NUTS);
    await savedTwice(made);
    assert.equal(areaOf(made), undefined, 'saved, it reads again');
    // Changed again, it's made from what was saved: nothing has changed since.
    await press(made, /Edit document/);
    type(made, areaOf(made).value.replace('Leeds', 'Hull'));
    await press(made, /Save document/);
    assert.deepEqual([made.toasts.at(-1), words(made).includes('The owner lives in Hull.')], [['Saved: change 1.', undefined], true]);
    // And with another before each press: each is brought in, and none is forgotten.
    const often = await editing();
    for (const serial of [1, 2, 3]) {
        often.broker.keep(`One of the night, ${serial}.`);
        await press(often, /Save document/);
    }
    assert.deepEqual(often.confirms, []);
    await press(often, /Save document/);
    assert.deepEqual([often.confirms.map(([title]) => title), words(often).length], [['Save your memory?'], 5]);
});
test('two windows: what the other one saved is brought into this one’s edit, and neither loses a memory (#1606)', async () => {
    const one = await editing();
    const other = await over(one.broker, { answers: [true] });
    await openMemoryFile(other.ctx);
    await press(other, /Edit document/);
    type(other, `${areaOf(other).value}- ${NUTS}\n`);
    await press(other, /Save document/);
    assert.deepEqual(other.toasts, [['Saved: keep 1.', undefined]]);
    await savedTwice(one);
    assert.equal(words(one).length, 3);
});
test('an edit from before the file was too long to change is there when it’s short again, and loses nothing (#1606)', async () => {
    const made = await editing();
    const few = made.broker.kept;
    made.broker.kept = [...few, ...LONG.slice(3)];
    await openMemoryFile(made.ctx);
    assert.deepEqual([areaOf(made), abouts(made.docks.at(-1).root)[0].startsWith(ABOUT)], [undefined, true]);
    made.broker.kept = few;
    made.broker.keep(NUTS);
    await openMemoryFile(made.ctx);
    await savedTwice(made);
});
test('what the night corrected, forgot or moved goes from the edit, and what the owner wrote, moved or took out stays (#1606)', async () => {
    const at = (serial, content, kind = 'owner') => ({ ...note(serial, 40), content, kind });
    const ref = serial => `<!-- m:${note(serial, 40).id} -->`;
    const all = [at(1, 'Left alone.'), at(2, 'Corrected at night.'), at(3, 'Forgotten at night.'), at(4, 'Moved at night.'), at(5, 'Edited here, moved at night.'), at(6, 'Taken out here, moved at night.'), at(7, 'Taken out here.'), at(8, 'Moved here.')];
    const made = await editing(all, () => `# Memory\n\n## About you\n\n- Left alone. ${ref(1)}\n- Corrected at night. ${ref(2)}\n- Forgotten at night. ${ref(3)}\n- Moved at night. ${ref(4)}\n- Edited here. ${ref(5)}\n- Written here.\n\n## Other\n\n- Moved here. ${ref(8)}\n`);
    made.broker.kept = all.filter(({ content }) => !/^(Corrected|Forgotten)/u.test(content)).map(each => /moved at night|^Moved at/u.test(each.content) ? { ...each, kind: 'work' } : each);
    made.broker.keep('Corrected at night, in two lines.\n\nThe second.', 'guidance');
    made.broker.keep('New at night.', 'guidance');
    await press(made, /Save document/);
    const [corrected, fresh] = made.broker.kept.slice(-2).map(({ id }) => id);
    assert.equal(areaOf(made).value, `# Memory\n\n## About you\n\n- Left alone. ${ref(1)}\n- Edited here. ${ref(5)}\n- Written here.\n\n## Other\n\n- Moved here. ${ref(8)}\n\n## How you want it to work\n\n- Corrected at night, in two lines.\n  \n  The second. <!-- m:${corrected} -->\n- New at night. <!-- m:${fresh} -->\n\n## About your work\n\n- Moved at night. ${ref(4)}\n`);
    assert.equal(notes(made).replaceAll(/\s+/gu, ' ').replaceAll(origins(made.opened[0][1])[0], ''), '3 memories are new, or changed, since you started this edit. They’re at the end of your edit now. Saving keeps them, unless you take them out there.How you want it to workCorrected at night, in two lines. The second.New at night.About your workMoved at night.2 memories aren’t in the file any more. They’re taken out of your edit too.About youCorrected at night.Forgotten at night.');
    // Only what the owner did is left to save: one kept, two changed, and the two they took out.
    await press(made, /Save document/);
    assert.deepEqual(made.confirms.map(([title, body]) => [title, body.split('. ')[0]]), [['Save your memory?', 'Keep 1, change 2, forget 2'], ['Forget 2 memories?', 'The agent won’t be given them any more, and Hatchling won’t ask to keep the same words again']]);
    assert.deepEqual(words(made), ['Corrected at night, in two lines.\n\nThe second.', 'Edited here.', 'Left alone.', 'Moved at night.', 'Moved here.', 'New at night.', 'Written here.']);
});
test('one that’s forgotten elsewhere while the owner changes it here isn’t dropped unsaid: the save says so (#1606)', async () => {
    const made = await editing();
    made.broker.forget(YORK.id);
    await press(made, /Save document/);
    assert.deepEqual(made.toasts.at(-1), CHANGED);
    assert.match(notes(made), /^1 memory you changed or moved here was forgotten or corrected elsewhere\. It’s still in your edit: take it out there, unless you want it kept as new\.\s*About you\s*The owner lives in Leeds\.$/u);
    await press(made, /Save document/);
    assert.match(made.toasts.at(-1)[0], /^Not saved\. Bullet 1: it names a memory that isn't kept: take the part in <!-- --> off it to keep it as a new one/u);
    assert.match(areaOf(made).value, /Leeds/u);
    // Left as it was here, it's taken out of the edit, and that's said.
    const one = await editing([YORK, CAT], value => `${value}- ${NUTS}\n`);
    one.broker.forget(CAT.id);
    await press(one, /Save document/);
    assert.match(notes(one), /^1 memory isn’t in the file any more\. It’s taken out of your edit too\.\s*About you\s*Pepper is the owner.s cat\.$/u);
    await press(one, /Save document/);
    assert.deepEqual([words(one), one.confirms.length], [[NUTS, 'The owner lives in York.'], 1]);
});
test('a save made only in part, or whose answer was lost, goes on from what it made: nothing is kept twice or forgotten (#1606)', async () => {
    for (const lost of [false, true]) {
        // One corrected and one new, under another heading: the first is made, or both are and no answer comes.
        const made = await editing([YORK, CAT], value => `${value.replace('York', 'Leeds')}\n## Other\n\n-  ${NUTS}\n`);
        const { request } = made.broker;
        if (lost)
            made.broker.request = async (id, action) => {
                const answer = await request.call(made.broker, id, action);
                return action.op.confirm === true ? { kind: 'unknown', detail: 'The connection closed.' } : answer;
            };
        else
            made.broker.makes = 1;
        await press(made, /Save document/);
        made.broker.request = request;
        made.broker.makes = Infinity;
        if (lost) {
            assert.deepEqual(made.toasts, [['The connection closed.', true]]);
            await press(made, /Save document/);
        }
        else
            assert.match(made.toasts[0][0], /^Not all of your edit was saved/u);
        assert.equal(notes(made), undefined, 'both are the owner’s own, in the edit already');
        const ids = made.broker.kept.filter(({ id }) => id.startsWith('user/new')).map(({ id }) => id);
        assert.deepEqual(areaOf(made).value.match(/m:user\/new-\d/gu), ids.map(id => `m:${id}`));
        await press(made, /Save document/);
        assert.deepEqual(words(made), ['Pepper is the owner\'s cat.', NUTS, 'The owner lives in Leeds.']);
        assert.deepEqual(made.confirms.slice(1), lost ? [] : [['Save your memory?', `Keep 1. ${SAVE}`, 'Save', false]]);
        assert.deepEqual(made.toasts.at(-1), [lost ? 'Nothing to change.' : 'Saved: keep 1.', undefined]);
    }
});
test('the same words kept elsewhere meanwhile are one memory with the owner’s new ones, and never take the place of one that’s kept (#1606)', async () => {
    const spaced = NUTS.replace('allergic', ' allergic');
    const fresh = await editing([YORK, CAT], value => `${value}- ${spaced}\n`);
    fresh.broker.keep(NUTS);
    await press(fresh, /Save document/);
    assert.deepEqual([areaOf(fresh).value, notes(fresh)], [`${render([YORK, CAT])}- ${spaced} <!-- m:user/new-1 -->\n`, undefined]);
    // Written over another memory, it's still that one's bullet: the owner is told that two say the same.
    const over = await editing([YORK, CAT], value => value.replace('The owner lives in York.', NUTS));
    over.broker.keep(NUTS);
    await press(over, /Save document/);
    assert.match(areaOf(over).value, new RegExp(`- ${NUTS} <!-- m:${YORK.id} -->[^]*- ${NUTS} <!-- m:user/new-1 -->`, 'u'));
    await press(over, /Save document/);
    assert.deepEqual([over.toasts.at(-1)[0], words(over).length, over.confirms], ['Not saved. Bullet 3: it says the same as bullet 1: remove one of them.', 3, []]);
});
test('opened again while a save waits for its answer, the old text is never taken for made from the new file (#1606)', async () => {
    const made = await editing();
    made.broker.keep(NUTS);
    const { request } = made.broker;
    let answers = () => undefined;
    made.broker.request = async (id, action) => {
        if (action.op.op === 'save_document')
            await new Promise((resolve) => { answers = resolve; });
        return request.call(made.broker, id, action);
    };
    await press(made, /Save document/);
    await openMemoryFile(made.ctx);
    made.broker.request = request;
    answers();
    await settle();
    assert.equal(made.toasts.length, 1);
    // The one that's open shows the edit as it was: saved, it's told of the new memory too.
    assert.doesNotMatch(areaOf(made).value, /nuts/u);
    // What's typed there is what's kept of the two, when it's closed and opened again.
    type(made, areaOf(made).value.replace('Leeds', 'Hull'));
    await openMemoryFile(made.ctx);
    assert.match(areaOf(made).value, /Hull/u);
    await savedTwice(made);
    assert.ok(words(made).includes('The owner lives in Hull.'));
});
test('Cancel after the memory changed shows the file as it is now, and an edit of that is saved at once (#1606)', async () => {
    const made = await editing();
    made.broker.keep(NUTS);
    await openMemoryFile(made.ctx);
    await press(made, /Cancel edits/);
    assert.match(text(made.docks.at(-1).root), /allergic to nuts/u);
    await press(made, /Edit document/);
    assert.equal(areaOf(made).value, render(made.broker.kept));
    type(made, areaOf(made).value.replace('York', 'Leeds'));
    await press(made, /Save document/);
    assert.deepEqual([made.toasts, words(made).length], [[['Saved: change 1.', undefined]], 3]);
});
test('a memory that came in is the owner’s to take out: then it’s forgotten, and asked about first (#1606)', async () => {
    const made = await editing();
    made.broker.keep(NUTS);
    await press(made, /Save document/);
    type(made, areaOf(made).value.replace(/- The owner is allergic.*\n/u, ''));
    await press(made, /Save document/);
    assert.deepEqual([made.confirms.map(([title]) => title), words(made).includes(NUTS)], [['Save your memory?', 'Forget 1 memory?'], false]);
});
test('a file over what a save may have says so at its top, and by how much, until it’s shorter (#1602)', async () => {
    // Under one frame, and over 48 KB: it opens to change.
    const many = Array.from({ length: 100 }, (_, at) => note(at, 420));
    const over48 = Buffer.byteLength(render(many)) - 48 * 1024;
    assert.ok(over48 > 1000, String(over48));
    const made = await over(many, { answers: [true, true] });
    await openMemoryFile(made.ctx);
    const top = () => abouts(made.docks[0].root)[0];
    assert.ok(top().startsWith(`This file is about ${over48.toLocaleString('en')} characters too long to be saved. You can edit it here, but Save works only once it’s that much shorter. Shorten or remove memories here, or forget some on the Memory page.About this file.`), top());
    assert.match(top(), /To change it here, edit, add, move or remove memories, and Save says what will change first\./u);
    assert.doesNotMatch(top(), /at any time/u);
    // As it says, it can't be saved as it is, and can be once it's that much shorter.
    await press(made, /Edit document/);
    type(made, areaOf(made).value.replace(/- Note 0099.*\n/u, ''));
    await press(made, /Save document/);
    assert.match(made.toasts.at(-1)[0], /^Not saved: it's over 48 KiB/u);
    type(made, areaOf(made).value.replace(/- Note 009[0-8].*\n/gu, ''));
    await press(made, /Save document/);
    assert.deepEqual(made.toasts.at(-1), ['Saved: forget 10.', undefined]);
    assert.ok(top().startsWith('About this file.') && top().includes('You can change it here at any time: edit, add, move or remove memories, and Save says what will change first.'), top());
});
test('forgotten elsewhere, a memory whose reference was deleted here doesn’t come back: its bullet goes too, and that’s said (#1606)', async () => {
    const bare = value => {
        const [before, rest] = value.split('York. <!-- ');
        return `${before}York.${rest.slice(rest.indexOf(' -->') + ' -->'.length)}`;
    };
    const made = await editing([YORK, CAT], value => `${bare(value)}- ${NUTS}\n`);
    assert.match(areaOf(made).value, /York\.\n/u);
    made.broker.forget(YORK.id);
    await press(made, /Save document/);
    assert.match(notes(made), /^1 memory isn’t in the file any more\. It’s taken out of your edit too\.\s*About you\s*The owner lives in York\.$/u);
    assert.doesNotMatch(areaOf(made).value, /York/u);
    await press(made, /Save document/);
    assert.deepEqual([made.confirms.map(([, body]) => body.split('. ')[0]), words(made)], [['Keep 1'], [CAT.content, NUTS]]);
    // Moved to another heading, or spaced otherwise, it's the owner's: it stays, they're told, and then it's theirs to say.
    for (const changed of [value => `${value.replace(/- The owner lives in York\.\n/u, '')}\n## Other\n\n- The owner lives in York.\n`, value => value.replace('lives in', 'lives  in')]) {
        const moved = await editing([YORK, CAT], value => changed(bare(value)));
        const before = areaOf(moved).value;
        moved.broker.forget(YORK.id);
        await press(moved, /Save document/);
        assert.equal(areaOf(moved).value, before);
        assert.match(notes(moved), /^1 memory you changed or moved here was forgotten or corrected elsewhere\..*The owner lives +in York\.$/su);
        await press(moved, /Save document/);
        assert.deepEqual(moved.confirms.map(([, body]) => body.split('. ')[0]), ['Keep 1']);
    }
    // Only moved elsewhere, it goes from its old place and comes in at its new one, as with its reference; forgotten after that, it's gone.
    const elsewhere = await editing([YORK, CAT], bare);
    elsewhere.broker.kept = [{ ...YORK, kind: 'work' }, CAT];
    await press(elsewhere, /Save document/);
    assert.equal(areaOf(elsewhere).value, render([CAT, { ...YORK, kind: 'work' }]));
    assert.match(notes(elsewhere), /^1 memory is new, or changed(?:(?!any more)[^])*York\.Asked to remember in your chat$/u);
    elsewhere.broker.forget(YORK.id);
    await press(elsewhere, /Save document/);
    assert.doesNotMatch(areaOf(elsewhere).value, /York/u);
    // Moved here and elsewhere, it isn't said to be forgotten.
    const both = await editing([YORK, CAT], value => `${value.replace(/- The owner lives.*\n/u, '')}\n## Other\n\n- The owner lives in York.\n`);
    both.broker.kept = [{ ...YORK, kind: 'work' }, CAT];
    await press(both, /Save document/);
    assert.deepEqual([both.toasts.at(-1), notes(both)], [CHANGED, undefined]);
    // Two of them, and where the memory is still kept, or kept again by another, nothing is said to be gone.
    const two = await editing([YORK, CAT], value => value.replace('York', 'Leeds').replace('the owner\'s cat', 'a cat'));
    two.broker.kept = [];
    await press(two, /Save document/);
    assert.match(notes(two), /^2 memories you changed or moved here were forgotten or corrected elsewhere\. They’re still in your edit: take them out there, unless you want them kept as new\./u);
    const again = await editing([YORK, CAT], bare);
    again.broker.forget(YORK.id);
    again.broker.keep(YORK.content);
    await press(again, /Save document/);
    assert.deepEqual([notes(again), areaOf(again).value.match(/York\..*/gu)], [undefined, ['York. <!-- m:user/new-1 -->']]);
});
test('a copy of a bullet that was forgotten elsewhere goes, and the one the owner changed stays (#1606)', async () => {
    const made = await editing([YORK, CAT], value => value.replace(/- The owner lives.*\n/u, line => line + line.replace('York', 'Leeds')));
    made.broker.forget(YORK.id);
    await press(made, /Save document/);
    assert.deepEqual(areaOf(made).value.match(/lives in \w+/gu), ['lives in Leeds']);
    assert.match(notes(made), /^1 memory isn’t in the file any more\..*1 memory you changed or moved here/su);
});
test('an empty line in a bullet doesn’t end it: its reference is put at its end, and the save is made (#1606)', async () => {
    const tea = 'Likes tea.\n\nOnly green.';
    const made = await editing([YORK, CAT], value => `${value}- Likes tea.\n\n  Only green.\n\n`);
    made.broker.keep(tea);
    await press(made, /Save document/);
    assert.ok(areaOf(made).value.endsWith('- Likes tea.\n  \n  Only green. <!-- m:user/new-1 -->\n\n'), areaOf(made).value);
    await press(made, /Save document/);
    assert.deepEqual([made.toasts.at(-1), words(made).includes(tea)], [['Nothing to change.', undefined], true]);
    // And one of the night's goes whole, its lines with it, when an editor took the spaces from it.
    const gone = await editing([{ ...YORK, content: tea }, CAT], value => `${value.replace('\n  \n', '\n\n')}- ${NUTS}\n`);
    gone.broker.forget(YORK.id);
    await press(gone, /Save document/);
    assert.equal(areaOf(gone).value, `${render([CAT])}- ${NUTS}\n`);
});
test('the app reads a file’s bullets as the broker does, whatever the owner makes of their lines (#1606)', () => {
    const LINES = ['- One.', '* Two.', '-', '- ', '', '  ', ' ', '\t', '  More.', '    Deeper.', '  <!-- m:user/a -->', '- Three. <!-- m:user/b -->', '  - In it', '## Other', '# Memory', '- Names <!-- m:user/x --> one', '- Ends <!-- m:user/c -->  '];
    let [seed, read] = [1, 0];
    const some = (most) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor(seed / 65536) % most; };
    for (let run = 0; run < 20000; run++) {
        const file = `## About you\n${Array.from({ length: 1 + some(7) }, () => LINES[some(LINES.length)]).join('\n')}`;
        let theirs;
        try {
            theirs = parse(file);
        }
        catch {
            continue;
        }
        read++;
        assert.deepEqual(documentBullets(file).filter(({ id, words: said }) => id !== null || said !== ''), theirs.map(({ id, words: said }) => ({ id, words: said })), file);
    }
    assert.ok(read > 5000, String(read));
    // After its reference a bullet has ended: what's under an empty line there is none of it, which the broker refuses.
    assert.deepEqual(documentBullets('- One. <!-- m:user/a -->\n\n  More.'), [{ id: 'user/a', words: 'One.' }]);
});
test('a save on its way can’t be cancelled, and cancelled in the file opened again, the edit doesn’t come back (#1606)', async () => {
    const waiting = async () => {
        const made = await editing();
        made.broker.keep(NUTS);
        const { request } = made.broker;
        let goes = () => undefined;
        made.broker.request = async (id, action) => {
            if (action.op.op === 'save_document')
                await new Promise((resolve) => { goes = resolve; });
            return request.call(made.broker, id, action);
        };
        const cancel = () => named(made.actions.placedBefore.at(-1), /Cancel edits/);
        assert.equal(cancel().getAttribute('disabled'), null);
        await press(made, /Save document/);
        return { made, cancel, answers: async () => { made.broker.request = request; goes(); await settle(); } };
    };
    const one = await waiting();
    assert.notEqual(one.cancel().getAttribute('disabled'), null);
    one.cancel().fire('click');
    await settle();
    assert.match(areaOf(one.made)?.value ?? '', /Leeds/u, 'the edit is still open');
    await one.answers();
    assert.match(areaOf(one.made)?.value ?? '', /Leeds[^]*nuts/u);
    assert.equal(one.cancel().getAttribute('disabled'), null);
    await press(one.made, /Cancel edits/);
    assert.doesNotMatch(text(one.made.docks.at(-1).root), /Leeds/u);
    // Closed and opened again in that moment, it can be: then it's gone, whatever the save is answered.
    const two = await waiting();
    await openMemoryFile(two.made.ctx);
    await press(two.made, /Cancel edits/);
    await two.answers();
    assert.match(text(two.made.docks.at(-1).root), /York/u);
    await openMemoryFile(two.made.ctx);
    assert.deepEqual([areaOf(two.made), /Leeds/u.test(text(two.made.docks.at(-1).root))], [undefined, false]);
    // Changed there instead, what was typed is what's kept.
    const three = await waiting();
    await openMemoryFile(three.made.ctx);
    type(three.made, areaOf(three.made).value.replace('Leeds', 'Hull'));
    await three.answers();
    await openMemoryFile(three.made.ctx);
    assert.match(areaOf(three.made).value, /Hull/u);
    await savedTwice(three.made);
    // Left alone there, a save that was made is made: the edit isn't there to save again.
    const four = await editing();
    const { request } = four.broker;
    let goes = () => undefined;
    four.broker.request = async (id, action) => {
        if (action.op.confirm === true)
            await new Promise((resolve) => { goes = resolve; });
        return request.call(four.broker, id, action);
    };
    await press(four, /Save document/);
    await openMemoryFile(four.ctx);
    goes();
    await settle();
    await openMemoryFile(four.ctx);
    assert.deepEqual([areaOf(four), words(four)], [undefined, [CAT.content, 'The owner lives in Leeds.']]);
});
test('a save that wrote nothing failed, and a correction half made leaves both, which the owner is told (#1606)', async () => {
    const none = await editing();
    none.broker.makes = 0;
    await press(none, /Save document/);
    assert.match(none.toasts.at(-1)[0], /couldn’t/u);
    assert.deepEqual([none.opened, words(none), /Leeds/u.test(areaOf(none).value)], [[], [CAT.content, YORK.content], true]);
    const half = await editing();
    Object.assign(half.broker, { makes: 0, halves: true });
    await press(half, /Save document/);
    assert.match(half.toasts.at(-1)[0], /^Not all of your edit was saved/u);
    Object.assign(half.broker, { makes: Infinity, halves: false });
    await press(half, /Save document/);
    assert.match(half.toasts.at(-1)[0], /it says the same as bullet 1: remove one of them/u);
    type(half, areaOf(half).value.replace(/- The owner lives in Leeds\. <!-- m:user\/new-1 -->\n/u, ''));
    await press(half, /Save document/);
    assert.deepEqual(words(half), [CAT.content, 'The owner lives in Leeds.']);
});
