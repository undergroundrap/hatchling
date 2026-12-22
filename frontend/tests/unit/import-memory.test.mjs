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
    getAttribute(name) { return this.attributes.get(name) ?? null; }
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
const { readable } = await import('../../dist/app/session/memory.js');
const said = node => node instanceof FakeText ? node.data : node.childNodes.map(said).join('');
/** What a confirm lists, in order: each heading, and each memory under it. */
const listed = node => node.childNodes.flatMap(child => !(child instanceof FakeElement) ? [] : child.tagName === 'h3' ? [`# ${said(child)}`] : child.tagName === 'li' ? [said(child)] : listed(child));
const words = text => importedMemories(text).map(memory => memory.words);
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
    assert.deepEqual(words('# Me\r\n\r\n- Has a cat.\r\n* Likes tea\n  with milk.\n\n• Runs on Sundays.\n---\nWorks in Leeds.\n- Has a cat.\n#hashtag kept'), ['Has a cat.', 'Likes tea\nwith milk.', 'Runs on Sundays.', 'Works in Leeds.', '#hashtag kept']);
    // A file can't name a memory that's kept, and so can't change or move one.
    assert.deepEqual(words('- Lives in Hull. <!-- m:user/m1 -->\n- <!-- m:user/m2 -->\n- Likes tea.'), ['Lives in Hull.', 'Likes tea.']);
    assert.deepEqual(words(' \n#\n***\n'), []);
    assert.equal(withImported(KEPT, [{ kind: 'About your work', memories: ['A.', 'B.\n\nMore of B.'] }, { kind: 'Where something is', memories: ['C.'] }]), `${KEPT}\n## About your work\n\n- A.\n- B.\n  \n  More of B.\n\n## Where something is\n\n- C.\n`);
});
test('a comment that isn’t closed is words, and nothing after it is lost', () => {
    assert.deepEqual(words('- Writes <!-- in HTML.\n- Has a cat.\nLikes tea.'), ['Writes <!-- in HTML.', 'Has a cat.', 'Likes tea.']);
    assert.deepEqual(words('- Writes <!-- too.\n- Has a cat.\n- Likes tea. <!-- gone -->\n- a --> b'), ['Writes <!-- too.', 'Has a cat.', 'Likes tea.', 'a --> b']);
    assert.deepEqual(words('- One <!-- gone --> left.\n- Ends with <!-- m:user/m3\n- Last.'), ['One  left.', 'Ends with <!-- m:user/m3', 'Last.']);
});
test('an indented line goes on only with a bullet or a number, and is a memory of its own otherwise', () => {
    assert.deepEqual(words('Has a cat.\n  Likes tea.\n\tRuns.'), ['Has a cat.', 'Likes tea.', 'Runs.']);
    assert.deepEqual(words('- Has a cat,\n  a black one.\n\n  She’s old.\n  Likes fish.\nLikes tea.\n  Runs.'), ['Has a cat,\na black one.\n\nShe’s old.\nLikes fish.', 'Likes tea.', 'Runs.']);
    assert.deepEqual(words('- Tabbed\n\tin here.\n - Beside it.\n1. First\n   goes on.\n2. Second'), ['Tabbed\nin here.', 'Beside it.', 'First\ngoes on.', 'Second']);
});
test('a bullet under a bullet belongs to it, and is kept as the MEMORY file keeps lines', async () => {
    const notes = '- Likes:\n  - tea\n    - green\n  - coffee\n- Has a cat.';
    assert.deepEqual(words(notes), ['Likes:\n- tea\n  - green\n- coffee', 'Has a cat.']);
    const made = opened({ answers: [would(2), saved(2)] });
    await made.give(notes);
    assert.ok(made.saves[0][0].endsWith('## About you\n\n- Likes:\n  - tea\n    - green\n  - coffee\n- Has a cat.\n'), made.saves[0][0]);
});
test('a number is taken off only in a list that counts from 1', () => {
    assert.deepEqual(words('3. Mai ist mein Geburtstag'), ['3. Mai ist mein Geburtstag']);
    assert.deepEqual(words('1. Mai ist frei\n3. Mai ist mein Geburtstag'), ['1. Mai ist frei', '3. Mai ist mein Geburtstag']);
    assert.deepEqual(words('1. One\n   - of it\n\n2. Two\n3) Three\n5. Mai\n4. April'), ['One\n- of it', 'Two', 'Three', '5. Mai', '4. April']);
    assert.deepEqual(words('2. First here\n3. Then'), ['2. First here', '3. Then']);
    assert.deepEqual(words('- 1. in a bullet\n- 2. in another'), ['1. in a bullet', '2. in another']);
});
/** The MEMORY file as Hatchling writes it (memory_document.rs, render). */
const written = groups => `# Memory\n${groups.map(([heading, memories]) => `\n## ${heading}\n\n${memories.map((memory, place) => `- ${memory.replaceAll('\n', '\n  ')} <!-- m:user/${heading.length}-${place} -->\n`).join('')}`).join('')}`;
test('Hatchling’s own MEMORY.md comes back whole, each memory under its heading', () => {
    const all = [
        ['About you', ['Lives in York.', 'Has two cats.\n\nThe black one is old.\nThe other isn’t.', '3. Mai is their birthday.']],
        ['How you want it to work', ['Plans as:\n- goal\n  - steps\n\n1. first\n2. second', '# Not a heading\n---\n## About you\nNothing kept yet.']],
        ['Where something is', ['* starred', 'Writes <!-- like this']],
    ];
    for (const file of [written(all), readable(written(all)), readable(written(all)).replaceAll('\n', '\r\n')])
        assert.deepEqual(importedMemories(file), all.flatMap(([kind, memories]) => memories.map(words => ({ kind, words }))));
    assert.deepEqual(importedMemories(readable('# Memory\n')), []);
    // Under Other, or a heading of the owner's own, it's the kind chosen; one below a kind's heading is within it.
    assert.deepEqual(importedMemories('## About you\n- A\n### Food\n- B\n## Other\n- C\n# About your work\n- D\n# Mine\n- E'), [['About you', 'A'], ['About you', 'B'], [null, 'C'], ['About your work', 'D'], [null, 'E']].map(([kind, words]) => ({ kind, words })));
});
test('what’s added is shown first, then added, and nothing else changes', async () => {
    const made = opened({ answers: [would(2), saved(2)] });
    assert.equal(made.dialog.title, 'Import memory');
    await made.give('- Has a cat.\n- Likes tea.', 'About your work');
    const text = `${KEPT}\n## About your work\n\n- Has a cat.\n- Likes tea.\n`;
    assert.deepEqual(made.saves, [[text, 'v1', false], [text, 'v1', true]]);
    const [asked] = made.confirms;
    assert.equal(asked.title, 'Add 2 memories?');
    assert.doesNotMatch(asked.body, /kept already/u);
    assert.deepEqual(listed(asked.options.detail), ['# Under “About your work”', 'Has a cat.', 'Likes tea.']);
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
    assert.deepEqual([all.dialog.closed, all.named('body').value], [false, '- Lives in York.'], 'nothing was added, so what was typed stays');
    const some = opened({ answers: [would(1), saved(1)] });
    await some.give('- Lives in York.\n- Has a cat.');
    assert.ok(some.saves[0][0].endsWith('## About you\n\n- Has a cat.\n'));
    assert.deepEqual(some.toasts, [['Added 1 memory.', false]]);
    assert.match(some.confirms[0].body, /1 of what you gave is kept already, so it’s left out: the end of the list says which\./u);
    assert.deepEqual(listed(some.confirms[0].options.detail), ['# Under “About you”', 'Has a cat.', '# Kept already, so left out', 'Lives in York.']);
});
test('kept already is said of whole memories, not of how they begin', async () => {
    const document = { kind: 'read', version: 'v1', text: '# Memory\n\n## About you\n\n- Has two cats.\n  \n  The black one is old. <!-- m:user/m1 -->\n- Lives in York. <!-- m:user/m2 -->\n' };
    const made = opened({ document, answers: [would(2), saved(2)] });
    await made.give('- Has two cats.\n- Lives in York.\n  In the old town.\n- Has two cats.\n\n  The black one is old.');
    assert.deepEqual(listed(made.confirms[0].options.detail), ['# Under “About you”', 'Has two cats.', 'Lives in York.\nIn the old town.', '# Kept already, so left out', 'Has two cats.\n\nThe black one is old.']);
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
test('a long import shows every memory whole, under the kind each goes to, in a list the keyboard reaches', async () => {
    const facts = Array.from({ length: 60 }, (_, place) => `Fact ${place} ${'that goes on '.repeat(20)}to its end.`);
    const made = opened({ answers: [would(62), saved(62)] });
    await made.give(`${facts.join('\n')}\n## Where something is\n- The key\u200b is\n  under the mat.\n## About you\n- Has a cat.`, 'About your work');
    const { body, options } = made.confirms[0];
    assert.deepEqual(listed(options.detail), ['# Under “About you”', 'Has a cat.', '# Under “About your work”', ...facts, '# Under “Where something is”', 'The key⟨U+200B⟩ is\nunder the mat.']);
    assert.doesNotMatch(body + said(options.detail), /\bmore\b/u);
    assert.deepEqual(['tabindex', 'role', 'aria-label'].map(name => options.detail.getAttribute(name)), ['0', 'region', 'What you’re adding']);
    assert.equal(options.label, 'Add 62 memories');
});
test('a refused memory is named by its place among those added, and by how it begins', async () => {
    const made = opened({ answers: [{ kind: 'not_saved', bullet: 3, reason: 'too long' }] });
    await made.give(`${'w'.repeat(90)}\n## About you\n- Has a cat.`, 'About your work');
    assert.deepEqual(made.toasts, [[`Nothing was added. “${'w'.repeat(80)}…”: too long.`, true]]);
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
