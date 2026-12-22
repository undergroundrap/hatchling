// Bringing memories in on a real install (#526): each line one memory, added
// to the MEMORY file as an edit of it is saved, after the owner has seen
// what's added. What's kept is never changed or forgotten by it.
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
    files = null;
    disabled = false;
    value = '';
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { } }); }
    querySelector(sought) { return find(this, element => sought === `[name="${element.attributes.get('name')}"]`); }
}
class Input extends FakeElement {
}
class Area extends FakeElement {
}
class Select extends FakeElement {
}
globalThis.Node = FakeNode;
Object.assign(globalThis, { HTMLElement: FakeElement, HTMLInputElement: Input, HTMLTextAreaElement: Area, HTMLSelectElement: Select });
const OF = { input: Input, textarea: Area, select: Select };
globalThis.document = { createElement: tag => new (OF[tag] ?? FakeElement)(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data) };
globalThis.FormData = class {
    constructor(form) { this.form = form; }
    get(name) { return this.form.querySelector(`[name="${name}"]`)?.value ?? null; }
};
const { importMemory, importedMemories, withImported } = await import('../../dist/app/features/settings/import-memory.js');
function find(node, wanted) {
    for (const child of node.childNodes) {
        const found = child instanceof FakeElement ? wanted(child) ? child : find(child, wanted) : null;
        if (found)
            return found;
    }
    return null;
}
const flush = async () => {
    for (let turn = 0; turn < 4; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const KEPT = '# Memory\n\n## About you\n\n- Lives in York. <!-- m:user/m1 -->\n';
/** The import dialog of an install whose saves answer `answers`, in turn. */
function opened({ answers = [], document = { kind: 'read', text: KEPT, version: 'v1' }, agree = true } = {}) {
    const saves = [], toasts = [], confirms = [], dialog = { closed: false };
    const ctx = {
        memoryDetails: { readDocument: async () => document, saveDocument: async (...given) => { saves.push(given); return answers[saves.length - 1]; } },
        toast: (message, error) => toasts.push([message, error === true]),
        dialogs: {
            open: (title, form) => { Object.assign(dialog, { title, form }); return { close: () => { dialog.closed = true; } }; },
            confirm: (title, body, action, options) => { confirms.push({ title, body, options }); (agree ? action : options.cancelled)(); },
        },
    };
    importMemory(ctx);
    const named = name => dialog.form.querySelector(`[name="${name}"]`);
    const give = async (words, kind = 'About you') => { named('body').value = words; named('kind').value = kind; dialog.form.fire('submit'); await flush(); };
    return { ctx, dialog, saves, toasts, confirms, named, give, file: find(dialog.form, element => element.attributes.get('type') === 'file') };
}
const would = (kept, more = {}) => ({ kind: 'would', kept, changed: 0, forgotten: 0, ...more });
const saved = kept => ({ kind: 'saved', kept, changed: 0, forgotten: 0, text: '', version: 'v2' });
test('each line is a memory, without its bullet; headings, rules, comments and repeats are none', () => {
    assert.deepEqual(importedMemories('# Me\r\n\r\n- Has a cat.\r\n* Likes tea\n  with milk.\n\n1. Runs on Sundays.\n---\nWorks in Leeds.\n- Has a cat.\n#hashtag kept'), ['Has a cat.', 'Likes tea with milk.', 'Runs on Sundays.', 'Works in Leeds.', '#hashtag kept']);
    // A file can't name a memory that's kept, and so can't change or move one.
    assert.deepEqual(importedMemories('- Lives in Hull. <!-- m:user/m1 -->\n- <!-- m:user/m2 -->\nSafe <!-- m:user/m3'), ['Lives in Hull.', 'Safe']);
    assert.deepEqual(importedMemories(' \n#\n***\n'), []);
    assert.equal(withImported(KEPT, 'About your work', ['A.', 'B.']), `${KEPT}\n## About your work\n\n- A.\n- B.\n`);
});
test('what’s added is shown first, then added, and nothing else changes', async () => {
    const made = opened({ answers: [would(2), saved(2)] });
    assert.equal(made.dialog.title, 'Import memory');
    await made.give('- Has a cat.\n- Likes tea.', 'About your work');
    const text = `${KEPT}\n## About your work\n\n- Has a cat.\n- Likes tea.\n`;
    assert.deepEqual(made.saves, [[text, 'v1', false], [text, 'v1', true]]);
    const [asked] = made.confirms;
    assert.equal(asked.title, 'Add 2 memories?');
    assert.match(asked.body, /^Under “About your work”: “Has a cat\.”, “Likes tea\.”\./u);
    assert.deepEqual([made.toasts, made.dialog.closed], [[['Added 2 memories.', false]], true]);
});
test('not agreed to, or changing more than what’s added, nothing is saved and what was typed stays', async () => {
    const no = opened({ answers: [would(1)], agree: false });
    await no.give('Has a cat.');
    assert.deepEqual([no.saves.length, no.dialog.closed, no.toasts], [1, false, []]);
    for (const answer of [would(1, { changed: 1 }), would(1, { forgotten: 1 }), would(2)]) {
        const odd = opened({ answers: [answer] });
        await odd.give('Has a cat.');
        assert.deepEqual([odd.saves.length, odd.confirms.length, odd.dialog.closed], [1, 0, false]);
        assert.match(odd.toasts[0][0], /^Nothing was added/u);
    }
});
test('what’s kept already isn’t added again', async () => {
    const all = opened();
    await all.give('- Lives in York.');
    assert.deepEqual([all.saves, all.toasts], [[], [['Hatchling keeps all of that already, so nothing was added.', false]]]);
    const some = opened({ answers: [would(1), saved(1)] });
    await some.give('- Lives in York.\n- Has a cat.');
    assert.ok(some.saves[0][0].endsWith('## About you\n\n- Has a cat.\n'));
    assert.deepEqual(some.toasts, [['Added 1 memory.', false]]);
});
test('a save Hatchling refuses says which memory and why, or that nothing was added', async () => {
    const cases = [
        [[{ kind: 'not_saved', bullet: 3, reason: 'it holds a secret' }], 'Nothing was added. “Likes tea.”: it holds a secret.'],
        [[{ kind: 'not_saved', bullet: 0, reason: 'it’s over 48 KiB' }], 'Nothing was added: it’s over 48 KiB.'],
        [[{ kind: 'changed_since', text: '', version: 'v2' }], 'Your memory changed meanwhile, so nothing was added. Try again.'],
        [[would(2), { kind: 'failed', message: 'Not connected.' }], 'Not connected.'],
    ];
    for (const [answers, said] of cases) {
        const made = opened({ answers });
        await made.give('Has a cat.\nLikes tea.');
        assert.deepEqual([made.toasts, made.dialog.closed], [[[said, true]], false]);
    }
    for (const answers of [[saved(1)], [would(1), would(1)]]) {
        const odd = opened({ answers });
        await odd.give('Has a cat.');
        assert.match(odd.toasts[0][0], /nothing is confirmed/u);
        assert.equal(odd.dialog.closed, false);
    }
    const unread = opened({ document: { kind: 'failed' } });
    await unread.give('Has a cat.');
    assert.match(unread.toasts[0][0], /couldn’t read your memory/u);
    const blank = opened();
    await blank.give('# Only a heading');
    assert.deepEqual([blank.saves, blank.toasts], [[], [['Write at least one memory first.', true]]]);
});
test('a long import names the first few and counts the rest', async () => {
    const made = opened({ answers: [would(10), saved(10)] });
    await made.give(Array.from({ length: 10 }, (_, place) => `Fact ${place}.`).join('\n'));
    assert.match(made.confirms[0].body, /“Fact 7\.” and 2 more\./u);
});
test('a text file fills the words, and one too large isn’t read', async () => {
    const made = opened();
    made.file.files = [{ size: 10, text: async () => '- From a file.' }];
    made.file.fire('change');
    await flush();
    assert.equal(made.named('body').value, '- From a file.');
    made.file.files = [{ size: 49153, text: async () => 'too much' }];
    made.file.fire('change');
    await flush();
    assert.equal(made.named('body').value, '- From a file.');
    made.file.files = [{ size: 1, text: async () => { throw new Error('gone'); } }];
    made.file.fire('change');
    await flush();
    assert.deepEqual(made.toasts.map(([said]) => said), ['Choose a text file of at most 48 KB.', 'That file could not be read. Paste the notes instead.']);
    made.file.files = [];
    made.file.fire('change');
    importMemory({});
});
