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
const { openMemoryViewer } = await import('../../dist/app/features/library/memory-viewer.js');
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
    assert.deepEqual(origins(since.opened[0][1]), ['Written by you in your MEMORY file']);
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
    assert.deepEqual(toasts, [['Your memory changed since you opened it, so nothing was saved. It’s shown as it is now: check it, then save your edit again.', true]]);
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
