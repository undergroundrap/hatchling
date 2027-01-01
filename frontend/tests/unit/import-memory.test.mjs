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
/** What was given the keyboard, in turn. */
const focused = [];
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
    removeAttribute(name) { this.attributes.delete(name); }
    isConnected = true;
    focus() { focused.push(this); }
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
const { documentBullets, readable, withBullet, withoutBullet } = await import('../../dist/app/session/memory.js');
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
    const saves = [], toasts = [], confirms = [], reads = [], dialog = { closed: false };
    const ctx = {
        memoryDetails: { readDocument: async () => document, saveDocument: async (...given) => { saves.push(given); return answers[saves.length - 1]; }, opened: async () => { reads.push('opened'); } },
        toast: (message, error) => toasts.push([message, error === true]),
        dialogs: {
            open: (title, form) => { Object.assign(dialog, { title, form }); return { close: () => { dialog.closed = true; } }; },
            confirm: (title, body, action, options) => { confirms.push({ title, body, options }); (agree ? action : options.cancelled)(); },
        },
    };
    importMemory(ctx);
    const named = name => dialog.form.querySelector(`[name="${name}"]`);
    const give = async (words, kind = 'About you') => { named('body').value = words; named('kind').value = kind; dialog.form.fire('submit'); await flush(); };
    return { ctx, dialog, saves, toasts, confirms, reads, named, give, submit: find(dialog.form, element => element.attributes.get('type') === 'submit'), file: find(dialog.form, element => element.attributes.get('type') === 'file') };
}
const would = (kept, more = {}) => ({ kind: 'would', kept, changed: 0, forgotten: 0, ...more });
const saved = kept => ({ kind: 'saved', kept, changed: 0, forgotten: 0, text: '', version: 'v2' });
test('each line is a memory, without its bullet; headings, rules and comments are none', () => {
    assert.deepEqual(words('# Me\r\n\r\n- Has a cat.\r\n* Likes tea\n  with milk.\n\n• Runs on Sundays.\n---\nWorks in Leeds.\n- Has a cat.\n#hashtag kept'), ['Has a cat.', 'Likes tea\nwith milk.', 'Runs on Sundays.', 'Works in Leeds.', 'Has a cat.', '#hashtag kept']);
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
    assert.deepEqual(importedMemories(readable('# Memory\n', 1)), [], 'nor what the file says while some can’t be read');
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
    assert.match(some.confirms[0].body, /1 of what you gave is kept already or given twice, so it’s left out: the end of the list says which\./u);
    assert.deepEqual(listed(some.confirms[0].options.detail), ['# Under “About you”', 'Has a cat.', '# Kept already or given twice, so left out', 'Lives in York.']);
});
test('kept already is said of whole memories, not of how they begin', async () => {
    const document = { kind: 'read', version: 'v1', text: '# Memory\n\n## About you\n\n- Has two cats.\n  \n  The black one is old. <!-- m:user/m1 -->\n- Lives in York. <!-- m:user/m2 -->\n' };
    const made = opened({ document, answers: [would(2), saved(2)] });
    await made.give('- Has two cats.\n- Lives in York.\n  In the old town.\n- Has two cats.\n\n  The black one is old.');
    assert.deepEqual(listed(made.confirms[0].options.detail), ['# Under “About you”', 'Has two cats.', 'Lives in York.\nIn the old town.', '# Kept already or given twice, so left out', 'Has two cats.\n\nThe black one is old.']);
});
test('a save Hatchling refuses says which memory and why, or that nothing was added', async () => {
    const cases = [
        [[{ kind: 'not_saved', bullet: 3, reason: 'it holds a secret' }], 'Nothing was added. “Likes tea.”: it holds a secret.'],
        [[{ kind: 'not_saved', bullet: 0, reason: 'it’s over 48 KiB' }], 'Nothing was added: it’s over 48 KiB.'],
        [[{ kind: 'changed_since', text: '', version: 'v2' }], 'Your memory changed meanwhile, so nothing was added. Try again.'],
        [[{ kind: 'failed', message: 'Not connected.' }], 'Not connected.'],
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
    made.file.value = 'C:\\fakepath\\notes.md';
    made.file.files = [{ size: 10, text: async () => '- From a file.' }];
    made.file.fire('change');
    await flush();
    assert.equal(made.named('body').value, '- From a file.');
    assert.equal(made.file.value, '', 'the same file can be chosen again');
    made.file.value = 'C:\\fakepath\\large.md';
    made.file.files = [{ size: 49153, text: async () => 'too much' }];
    made.file.fire('change');
    await flush();
    assert.equal(made.named('body').value, '- From a file.');
    made.file.files = [{ size: 1, text: async () => { throw new Error('gone'); } }];
    made.file.fire('change');
    await flush();
    assert.equal(made.file.value, '');
    assert.deepEqual(made.toasts.map(([said]) => said), ['Choose a text file of at most 48 KB.', 'That file could not be read. Paste the notes instead.']);
    made.file.files = [];
    made.file.fire('change');
    importMemory({});
});
test('memories that differ only in spacing are one, as the broker has it: against what’s kept, and within an import', async () => {
    const document = { kind: 'read', version: 'v1', text: '# Memory\n\n## About you\n\n- Has two cats.\n  \n  The black one is old. <!-- m:user/m1 -->\n' };
    const made = opened({ document, answers: [would(3), saved(3)] });
    await made.give('- Has  two cats. The black\u00a0one\n  is old.\n- Likes tea.\n- Likes\u0085tea.\n- likes tea.\n- Likes\ufefftea.');
    assert.deepEqual(listed(made.confirms[0].options.detail), ['# Under “About you”', 'Likes tea.', 'likes tea.', 'Likes⟨U+FEFF⟩tea.', '# Kept already or given twice, so left out', 'Has  two cats. The black\u00a0one\nis old.', 'Likes⟨U+0085⟩tea.']);
    assert.match(made.confirms[0].body, /2 of what you gave are kept already or given twice, so they’re left out/u);
});
test('a tab becomes spaces, and what’s trimmed is what the broker trims', () => {
    assert.deepEqual(words('- Likes:\n\t- tea\n\t\t- green\ttea\n  \tplain\nHas\ta cat.\u0085\n-\tRuns.\n1.\tOne\n\tof it\n2.\tTwo'), ['Likes:\n- tea\n    - green tea\n  plain', 'Has a cat.', 'Runs.', 'One\nof it', 'Two']);
});
test('a memory longer than the broker keeps is named before anything is sent, and what was typed stays', async () => {
    const reason = 'is longer than one memory can be: split it, or make its sub-points lines of their own.';
    for (const [given, said] of [
        [`- Likes tea.\n- Notes on tea\n  ${'x'.repeat(988)}`, `Nothing was added. “Notes on tea” ${reason}`],
        ['é'.repeat(501), `Nothing was added. “${'é'.repeat(80)}…” ${reason}`],
        [`${'a'.repeat(1001)}\n${'b'.repeat(1001)}`, `Nothing was added. “${'a'.repeat(80)}…” ${reason} So is 1 other.`],
        [`${'a'.repeat(1001)}\n${'b'.repeat(1001)}\n${'c'.repeat(1001)}`, `Nothing was added. “${'a'.repeat(80)}…” ${reason} So are 2 others.`],
    ]) {
        const made = opened();
        await made.give(given);
        assert.deepEqual([made.toasts, made.saves, made.dialog.closed, made.named('body').value], [[[said, true]], [], false, given]);
    }
    const whole = opened({ answers: [would(2), saved(2)] });
    await whole.give(`${'é'.repeat(500)}\n${'x'.repeat(1000)}`);
    assert.equal(whole.saves.length, 2, 'as long as one can be is kept');
    assert.match(said(whole.dialog.form), /One memory holds about 1,000 letters, fewer with accents, emoji or other scripts\./u);
    assert.match(said(whole.dialog.form), /anything else, Other too, goes under the one you choose/u);
});
test('while it’s busy the button keeps the keyboard and sends nothing twice, and it’s ready again after a no or a refusal', async () => {
    for (const [answers, agree] of [[[would(1)], false], [[{ kind: 'failed', message: 'Not connected.' }], true]]) {
        const made = opened({ answers, agree });
        focused.length = 0;
        made.named('body').value = 'Has a cat.';
        made.dialog.form.fire('submit');
        assert.deepEqual([made.submit.disabled, made.submit.getAttribute('aria-disabled'), focused], [false, 'true', [made.submit]]);
        made.dialog.form.fire('submit');
        await flush();
        assert.deepEqual([made.saves.length, made.submit.getAttribute('aria-disabled'), made.dialog.closed], [1, null, false]);
    }
});
test('closed while Hatchling is still answering, nothing is asked and nothing is said', async () => {
    const nothing = made => assert.deepEqual([made.confirms, made.toasts], [[], []]);
    const early = opened({ document: { kind: 'failed' } });
    early.named('body').value = 'Has a cat.';
    early.dialog.form.fire('submit');
    early.dialog.form.isConnected = false;
    await flush();
    nothing(early);
    for (const answer of [would(1), { kind: 'failed', message: 'Not connected.' }]) {
        const late = opened();
        late.ctx.memoryDetails.saveDocument = async () => { late.dialog.form.isConnected = false; return answer; };
        await late.give('Has a cat.');
        nothing(late);
    }
});
test('a save made only in part after the yes says that some may have been added, too', async () => {
    const made = opened({ answers: [would(2), { kind: 'changed_since', text: '', version: 'v2' }] });
    await made.give('Has a cat.\nLikes tea.');
    assert.deepEqual(made.toasts, [['The save didn’t finish, and some memories may have been added. Look at the Memory page before you try again.', true]]);
    assert.deepEqual([made.reads, made.dialog.closed], [['opened'], false]);
});
test('a save that fails after the yes may have added some: it says so, and reads the memories again', async () => {
    const made = opened({ answers: [would(1), { kind: 'failed', message: 'Hatchling couldn’t change your memory.' }] });
    await made.give('Has a cat.');
    assert.deepEqual(made.toasts, [['The save didn’t finish, and some memories may have been added. Look at the Memory page before you try again. Hatchling couldn’t change your memory.', true]]);
    assert.deepEqual([made.reads, made.dialog.closed], [['opened'], false]);
});
/** A note of 124 bytes, as the owner's may be, and no other like it. */
const note = at => `Note ${String(at).padStart(4, '0')} ${'about the garden '.repeat(7)}`.slice(0, 123).trimEnd().padEnd(124, '.');
const notes = (count, from = 0) => Array.from({ length: count }, (_, at) => note(at + from));
/** An answer too long for one frame, as the app has it. */
const TOO_LONG = { kind: 'failed', message: 'Hatchling’s answer was too long to send here.', tooLong: true };
test('more memories than the MEMORY file has room for aren’t sent, and it says how many fit (#1602)', async () => {
    const made = opened({ answers: [would(320), TOO_LONG] });
    await made.give(notes(320).join('\n'));
    const [[said, isError]] = made.toasts;
    const [, fit, all, last] = /^Nothing was added: your MEMORY file has room for the first (\d+) of the (\d+) new memories, down to “(.*)…”\. Take out what comes after, or forget something you don’t need first\.$/u.exec(said) ?? [];
    assert.deepEqual([made.saves, made.confirms, made.toasts.length, isError, made.dialog.closed], [[], [], 1, true, false], said);
    assert.equal(made.named('body').value, notes(320).join('\n'), 'what was typed stays');
    assert.equal(all, '320');
    assert.ok(note(Number(fit) - 1).startsWith(last), `${fit}: ${last}`);
    // As many as it said are taken, and one more isn't.
    const whole = opened({ answers: [would(Number(fit)), saved(Number(fit))] });
    await whole.give(notes(Number(fit)).join('\n'));
    assert.deepEqual([whole.saves.length, whole.toasts], [2, [[`Added ${fit} memories.`, false]]]);
    const more = opened();
    await more.give(notes(Number(fit) + 1).join('\n'));
    assert.deepEqual([more.saves.length, more.toasts.length], [0, 1]);
});
/** The MEMORY file as the broker writes it once the memories `given` are added to KEPT, each with its reference. */
const keptWith = given => `${KEPT}${given.map((words, at) => `- ${words} <!-- m:user/kept-${String(at).padStart(64, '0')} -->\n`).join('')}`;
/** How many of the `given` it says there's room for. */
async function roomSaid(given) {
    const made = opened();
    await made.give(given.join('\n'));
    return Number(/has room for the first (\d+) of/u.exec(made.toasts[0][0])[1]);
}
test('once as many are in as fit, a memory can still be edited (#1602)', async () => {
    const fit = await roomSaid(notes(320));
    const file = keptWith(notes(fit));
    const [, first] = documentBullets(file);
    assert.equal(first.words, note(0));
    // As a memory's edit is saved on the Memory page (note.ts).
    const edited = withBullet(withoutBullet(file, first.id), 'About you', note(0).replace('garden', 'kitchen'), first.id);
    assert.ok(Buffer.byteLength(edited) <= 48 * 1024, `${fit}: ${Buffer.byteLength(edited)}`);
    assert.ok(Buffer.byteLength(keptWith(notes(fit + 1))) > 48 * 1024 - 32, 'and hardly fewer than could be');
});
test('a file full of quotes still comes back in one frame (#1602)', async () => {
    // Of several lengths, so that it isn't one that happens to leave room for what's around the file.
    for (let length = 95; length < 105; length++) {
        const given = Array.from({ length: 300 }, (_, at) => `${at} ${'"'.repeat(length)}`);
        const fit = await roomSaid(given);
        const answer = JSON.stringify({ type: 'action_result', request_id: 'live-memory-1234567', result: { result: 'memory', outcome: { result: 'saved', kept: fit, changed: 0, forgotten: 0, text: keptWith(given.slice(0, fit)), version: 'f'.repeat(64) } } });
        assert.ok(Buffer.byteLength(answer) <= 64 * 1024, `${length}: ${fit}, ${Buffer.byteLength(answer)}`);
        assert.ok(Buffer.byteLength(answer) > 63 * 1024, 'and hardly fewer than could be');
    }
});
test('a MEMORY file has 500 memories at most, those kept already among them (#1602)', async () => {
    const lines = Array.from({ length: 600 }, (_, at) => `Tea ${at}.`);
    const made = opened();
    await made.give(lines.join('\n'));
    assert.deepEqual([made.saves, made.toasts], [[], [['Nothing was added: your MEMORY file has room for the first 499 of the 600 new memories, down to “Tea 498.”. Take out what comes after, or forget something you don’t need first.', true]]]);
    const whole = opened({ answers: [would(499), saved(499)] });
    await whole.give(lines.slice(0, 499).join('\n'));
    assert.deepEqual(whole.toasts, [['Added 499 memories.', false]]);
});
test('the room is what’s left beside what’s kept, in bytes, and what’s kept already takes none (#1602)', async () => {
    // The file's own size is the end of it, which is 48 KiB, with what Hatchling writes after each.
    const long = at => `${at} `.padEnd(4, ' ') + 'é'.repeat(498);
    const [all, room, each] = [Array.from({ length: 60 }, (_, at) => long(at)), 48 * 1024 - Buffer.byteLength(`${KEPT}\n## About you\n\n`), 1003 + 86];
    const made = opened();
    await made.give(['- Lives in York.', ...all].join('\n'));
    assert.match(made.toasts[0][0], new RegExp(`has room for the first ${Math.floor(room / each)} of the 60 new memories, down to “${Math.floor(room / each) - 1} `, 'u'));
    // Quotes and line ends take twice their size on the way.
    const quotes = opened();
    await quotes.give(Array.from({ length: 45 }, (_, at) => `${at} ${'"'.repeat(990)}`).join('\n'));
    const fit = Number(/the first (\d+) of the 45/u.exec(quotes.toasts[0][0])[1]);
    assert.ok(fit > 30 && fit < 33, String(fit));
    const full = { kind: 'read', version: 'v1', text: `# Memory\n\n## About you\n\n- ${'x'.repeat(48 * 1024 - 40)}\n` };
    const none = opened({ document: full });
    await none.give('- Likes tea.\n- Has a cat.');
    assert.deepEqual([none.saves, none.toasts], [[], [['Nothing was added: your MEMORY file has no room for “Likes tea.”. Forget something you don’t need first.', true]]]);
});
test('a save whose answer was too long may have added some, and what’s kept is read again (#1602)', async () => {
    const made = opened({ answers: [would(2), TOO_LONG] });
    await made.give('Has a cat.\nLikes tea.');
    assert.deepEqual([made.toasts, made.dialog.closed, made.reads], [[[`The save didn’t finish, and some memories may have been added. Look at the Memory page before you try again. ${TOO_LONG.message}`, true]], false, ['opened']]);
    // Asked what it would do, it did nothing.
    const asked = opened({ answers: [TOO_LONG] });
    await asked.give('Has a cat.');
    assert.deepEqual([asked.saves.length, asked.toasts], [1, [['Nothing was added: Hatchling’s answer was too long to send here. Your memory may have changed meanwhile. Try again.', true]]]);
});
