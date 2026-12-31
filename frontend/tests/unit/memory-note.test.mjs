// A memory the owner writes or changes on the Memory page (#612): what's sent
// is an edit of the MEMORY file that adds or changes that one memory, nothing
// is said to be saved before the broker says so, and the keyboard always has
// somewhere to be. Over a minimal DOM that records listeners.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
const byId = new Map();
/** The dialog in front, if any. */
let modal = null;
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    isConnected = true;
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    get id() { return this.getAttribute('id') ?? ''; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { } }); }
    focus() { document.activeElement = this; }
    replaceChildren(...nodes) { this.childNodes = nodes; }
    contains(sought) { return sought !== null && (sought === this || find(this, element => element === sought) !== null); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
    querySelector(sought) { return find(this, element => sought === `[name="${element.getAttribute('name')}"]`); }
}
class Area extends FakeElement {
    value = '';
}
class Select extends FakeElement {
    chosen = null;
    get value() { return this.chosen ?? find(this, element => element.attributes.has('selected'))?.getAttribute('value') ?? ''; }
    set value(value) { this.chosen = value === '' ? this.chosen : value; }
}
globalThis.Node = FakeNode;
Object.assign(globalThis, { HTMLElement: FakeElement, HTMLTextAreaElement: Area, HTMLSelectElement: Select });
const OF = { textarea: Area, select: Select };
globalThis.document = { createElement: tag => new (OF[tag] ?? FakeElement)(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), getElementById: id => byId.get(id) ?? null, querySelector: sought => sought === 'dialog:modal' ? modal : null, activeElement: null };
globalThis.FormData = class {
    constructor(form) { this.form = form; }
    get(name) { return this.form.querySelector(`[name="${name}"]`)?.value ?? null; }
};
const { ADD_ID, addNote, correctNote, entryId, forgetting, hasUnsavedNotes, isOpening, opening, roomFor } = await import('../../dist/app/features/memory/note.js');
const { watchPresses } = await import('../../dist/app/components/press.js');
const { documentBullets, withBullet, withoutBullet } = await import('../../dist/app/session/memory.js');
const said = node => node instanceof FakeText ? node.data : node.childNodes.map(said).join('');
function find(node, wanted) {
    for (const child of node.childNodes) {
        const found = child instanceof FakeElement ? wanted(child) ? child : find(child, wanted) : null;
        if (found)
            return found;
    }
    return null;
}
const flush = async () => {
    for (let turn = 0; turn < 6; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const KEPT = `# Memory

## About you

- Lives in York. <!-- m:user/m1 -->
- Has two cats.
${'  '}
  The black one is old. <!-- m:user/m2 -->

## About your work

- Teaches maths. <!-- m:user/m3 -->

## Other

- An old one. <!-- m:user/m4 -->
`;
const would = (more = {}) => ({ kind: 'would', kept: 1, changed: 0, forgotten: 0, ...more });
const changes = { kept: 0, changed: 1 };
/** The file once `words` are kept, as `id`, in place of `old` if given. */
const after = (words, { id = 'user/new', kind = 'About you', old = null } = {}) => withBullet(old === null ? KEPT : withoutBullet(KEPT, old), kind, words, id);
const saved = (words, how) => ({ kind: 'saved', kept: 1, changed: 0, forgotten: 0, version: 'v2', text: after(words, how) });
/** The Memory page's form, over a broker whose saves answer `answers`, in turn. */
async function opened({ id = null, answers = [], document: file = { kind: 'read', text: KEPT, version: 'v1' }, listed = [], filter = 'all', connection = 'ready', details = {}, unreadable = 0 } = {}) {
    byId.clear();
    modal = null;
    document.activeElement = null;
    const saves = [], toasts = [], reads = [], renders = [], listeners = new Set(), dialog = { closed: false, form: null };
    const delivery = { connection: { kind: connection }, reconnects: 0, subscribe: (listener) => { listeners.add(listener); return () => listeners.delete(listener); }, reconnect: async () => { delivery.reconnects++; } };
    const port = { file, readDocument: async () => { reads.push('file'); return port.file; }, saveDocument: async (...given) => { saves.push(given); return answers[saves.length - 1]; }, opened: async () => { reads.push('list'); }, listed: () => 'read', unreadable: () => unreadable, of: each => details[each] };
    const ctx = {
        delivery,
        memoryDetails: port,
        state: { memory: listed.map(each => ({ id: each, body: `Listed ${each}` })) },
        ui: { route: 'memory', keptFilter: filter },
        render: () => {
            renders.push(isOpening('user/m1'));
            byId.set(ADD_ID, Object.assign(new FakeElement('button'), { name: ADD_ID }));
            for (const each of listed)
                byId.set(entryId(each), Object.assign(new FakeElement('article'), { name: each }));
        },
        toast: (message, error) => toasts.push([message, error === true]),
        dialogs: {
            open: (title, form) => {
                Object.assign(dialog, { title, form, closed: false });
                modal = form;
                return { close: () => { dialog.closed = true; form.isConnected = false; modal = null; } };
            },
        },
    };
    if (id === null)
        addNote(ctx, port);
    else
        await correctNote(ctx, port, id);
    const named = name => dialog.form.querySelector(`[name="${name}"]`);
    const within = wanted => find(dialog.form, wanted);
    return {
        ctx, port, dialog, saves, toasts, reads, renders, delivery, named, listeners,
        get form() { return dialog.form; },
        get submit() { return within(element => element.getAttribute('type') === 'submit'); },
        close: () => { dialog.closed = true; dialog.form.isConnected = false; modal = null; },
        /** The list as the page has read it since: each memory's id and words, under `kind`. */
        lists: (memories, kind = 'About you') => { ctx.state.memory = memories.map(([each, body]) => ({ id: each, body })); port.of = () => ({ kind, recorded: true }); },
        forget: (each, how) => forgetting(ctx, port, [each], how),
        add: () => addNote(ctx, port),
        edit: each => correctNote(ctx, port, each),
        button: label => within(element => element.tagName === 'button' && said(element) === label),
        type: (words) => { named('body').value = words; named('body').fire('input'); },
        said: () => said(within(element => element.id === 'memory-note-said')),
        room: () => said(within(element => element.id === 'memory-note-room')),
        reconnect: () => within(element => element.tagName === 'button' && said(element) === 'Reconnect'),
        connect: (kind) => {
            delivery.connection = { kind };
            for (const listener of [...listeners])
                listener();
        },
        give: async (words, kind = '') => { named('body').value = words; named('kind').value = kind; dialog.form.fire('submit'); await flush(); },
    };
}
test('a note is asked of the broker first, then saved as one new memory under its kind', async () => {
    const made = await opened({ answers: [would(), saved('Plays\n- chess')], listed: ['user/new'] });
    assert.equal(made.dialog.title, 'Add a note');
    assert.match(said(made.form), /Never include passwords, codes, tokens, or card and account numbers\./u);
    await made.give('  Plays\r\n-\tchess \n', 'About your work');
    const text = `${KEPT}\n## About your work\n\n- Plays\n  - chess\n`;
    assert.deepEqual(made.saves, [[text, 'v1', false], [text, 'v1', true]]);
    assert.deepEqual([made.dialog.closed, made.toasts, document.activeElement.name], [true, [['Added to your memory.', false]], 'user/new']);
});
test('it’s shown whatever kind the page was showing, and when it isn’t listed yet, that’s said', async () => {
    const other = await opened({ answers: [would(), saved('Likes tea.')], listed: ['user/new'], filter: 'guidance' });
    await other.give('Likes tea.');
    assert.equal(other.ctx.ui.keptFilter, 'all');
    const same = await opened({ answers: [would(), saved('Likes tea.')], listed: ['user/new'], filter: 'work' });
    await same.give('Likes tea.', 'About your work');
    assert.equal(same.ctx.ui.keptFilter, 'work');
    const unlisted = await opened({ answers: [would(), saved('Likes tea.')] });
    await unlisted.give('Likes tea.');
    assert.deepEqual([unlisted.toasts, document.activeElement.name], [[['Added to your memory. It’s listed here once Hatchling reads your memory again.', false]], ADD_ID]);
});
test('what can’t be kept is said beside the words before anything is sent, and the words stay', async () => {
    for (const [words, why] of [
        [' \n\t', 'Write the note first.'],
        ['x'.repeat(1001), 'Too long by about 1 letter. Shorten it, or make it two notes.'],
        ['é'.repeat(501), 'Too long by about 2 letters. Shorten it, or make it two notes.'],
        ['Likes tea. <!-- m:user/m1 -->', 'Take out “<!-- m:”: Hatchling marks the memories in your MEMORY file with it.'],
    ]) {
        const made = await opened();
        await made.give(words);
        assert.deepEqual([made.said(), made.saves, made.reads, made.dialog.closed, made.named('body').value], [why, [], [], false, words]);
    }
    const most = await opened({ answers: [would(), saved('é'.repeat(500))] });
    await most.give('é'.repeat(500));
    assert.equal(most.saves.length, 2, 'as long as one can be is kept');
});
test('the room left is counted as it’s written, and read out with the field', async () => {
    const made = await opened();
    assert.equal(made.room(), 'Room for about 1000 letters more. Accents, emoji and other scripts take more room.');
    made.named('body').value = 'é'.repeat(3);
    made.named('body').fire('input');
    assert.equal(made.room(), roomFor('é'.repeat(3)));
    assert.match(made.room(), /about 994 letters/u);
    assert.equal(made.named('body').getAttribute('aria-describedby'), 'memory-note-room memory-note-said');
    assert.equal(find(made.form, element => element.id === 'memory-note-said').getAttribute('role'), 'alert');
});
test('words kept already, however they’re spaced, aren’t sent', async () => {
    const made = await opened();
    await made.give('Has  two cats. The black one is old.');
    assert.deepEqual([made.said(), made.saves], ['Hatchling keeps those words already, spaced differently, so there’s nothing to save.', []]);
    const same = await opened();
    await same.give('Teaches maths.');
    assert.deepEqual([same.said(), same.saves], ['Hatchling keeps those words already, so there’s nothing to save.', []]);
});
test('a refusal says why, or which other memory it’s about', async () => {
    const reason = 'it holds \u202ea secret';
    for (const [answers, why] of [
        [[{ kind: 'not_saved', bullet: 5, reason }], 'Not saved: it holds ⟨U+202E⟩a secret.'],
        [[{ kind: 'not_saved', bullet: 0, reason: 'it’s over 48 KiB' }], 'Not saved: it’s over 48 KiB.'],
        [[{ kind: 'not_saved', bullet: 2, reason }], 'Not saved, because of another memory, “Has two cats.”: it holds ⟨U+202E⟩a secret.'],
        [[{ kind: 'changed_since', text: '', version: 'v2' }], 'Your memory changed just now, so nothing was saved. Try again.'],
        [[{ kind: 'failed', message: 'Hatchling couldn’t change your memory.' }], 'Nothing was saved. Hatchling couldn’t change your memory.'],
        [[would(), { kind: 'changed_since', text: '', version: 'v2' }], 'Your memory changed just now, so nothing was saved. Try again.'],
        [[would(), { kind: 'not_saved', bullet: 5, reason: 'no' }], 'Not saved: no.'],
    ]) {
        const made = await opened({ answers });
        await made.give('Likes tea.');
        assert.deepEqual([made.said(), made.saves.length, made.dialog.closed, made.toasts, made.reconnect()], [why, answers.length, false, [], null]);
    }
    const long = await opened({ document: { kind: 'read', version: 'v1', text: `# Memory\n\n## About you\n\n- ${'w'.repeat(61)} <!-- m:user/m1 -->\n` }, answers: [{ kind: 'not_saved', bullet: 1, reason: 'no' }] });
    await long.give('Likes tea.');
    assert.equal(long.said(), `Not saved, because of another memory, “${'w'.repeat(60)}…”: no.`);
});
test('a save that would do more than add this one is never sent', async () => {
    for (const answer of [would({ changed: 1 }), would({ forgotten: 1 }), would({ kept: 2 }), would({ kept: 0 })]) {
        const made = await opened({ answers: [answer] });
        await made.give('Likes tea.');
        assert.deepEqual([made.said(), made.saves.length], ['Nothing was saved. Hatchling would change more than this one memory.', 1]);
    }
});
test('a memory that can’t be read, or a file with no room, stops it', async () => {
    const failed = await opened({ document: { kind: 'failed' } });
    await failed.give('Likes tea.');
    assert.equal(failed.said(), 'Nothing was saved. Hatchling couldn’t read your memory just now. Try again in a moment.');
    const full = await opened({ document: { kind: 'read', version: 'v1', text: `# Memory\n\n## About you\n\n${`- ${'w'.repeat(955)}\n`.repeat(51)}` } });
    await full.give('x'.repeat(500));
    assert.match(full.said(), /^Nothing was saved\. Your MEMORY file would be over the 48 KB/u);
    assert.deepEqual(full.saves, []);
});
test('a connection that comes back by itself is said in the form too, not under a press, and only once (#1497)', async () => {
    const made = await opened({ connection: 'offline' });
    await made.give('Likes tea.');
    made.connect('reconnecting');
    made.connect('offline');
    assert.match(made.said(), /isn’t connected.*Reconnect$/u, 'not yet');
    made.connect('ready');
    assert.deepEqual([made.said(), made.delivery.reconnects, made.listeners.size], ['Connected again. Nothing is saved yet.', 0, 0]);
    // The keyboard was on the way back, which goes; and nothing goes while it's pressed.
    const page = new EventTarget(), ends = watchPresses(page), pressed = await opened({ connection: 'offline' });
    try {
        await pressed.give('Likes tea.');
        pressed.reconnect().focus();
        page.dispatchEvent(new Event('pointerdown'));
        pressed.connect('ready');
        assert.match(pressed.said(), /Reconnect$/u);
        page.dispatchEvent(new Event('pointerup'));
        await new Promise(done => { setTimeout(done, 5); });
        assert.deepEqual([pressed.said(), document.activeElement === pressed.submit], ['Connected again. Nothing is saved yet.', true]);
    }
    finally {
        ends();
    }
});
test('not connected, nothing is sent, the words stay, and the way back is in the form', async () => {
    const made = await opened({ connection: 'offline', answers: [would(), saved('Likes tea.')] });
    await made.give('Likes tea.');
    assert.equal(made.said(), 'Nothing was saved. Hatchling isn’t connected. Your words stay here.Reconnect');
    assert.deepEqual([made.reads, made.named('body').value], [[], 'Likes tea.']);
    made.reconnect().fire('click');
    assert.equal(document.activeElement, made.submit, 'the button pressed goes, so the keyboard is on Save');
    assert.equal(made.said(), 'Connecting to Hatchling…');
    made.connect('reconnecting');
    await flush();
    assert.equal(made.said(), 'Connecting to Hatchling…');
    made.connect('offline');
    assert.match(made.said(), /isn’t connected/u);
    made.reconnect().fire('click');
    made.connect('reconnecting');
    await flush();
    made.connect('ready');
    assert.deepEqual([made.said(), made.delivery.reconnects, made.listeners.size], ['Connected again. Nothing is saved yet.', 2, 0]);
    made.form.fire('submit');
    await flush();
    assert.deepEqual([made.saves.length, made.dialog.closed], [2, true]);
});
test('lost while it’s read or asked about, nothing was saved, and that’s said', async () => {
    const reading = await opened();
    reading.port.readDocument = async () => { reading.connect('offline'); return { kind: 'failed' }; };
    await reading.give('Likes tea.');
    const asking = await opened();
    asking.port.saveDocument = async () => { asking.connect('offline'); return { kind: 'failed', message: 'Lost.' }; };
    await asking.give('Likes tea.');
    for (const made of [reading, asking])
        assert.match(made.said(), /^Nothing was saved\. Hatchling isn’t connected\./u);
});
test('while it’s saving the button keeps the keyboard, says so, and sends nothing twice', async () => {
    const made = await opened({ answers: [{ kind: 'failed', message: 'No.' }] });
    made.named('body').value = 'Likes tea.';
    made.form.fire('submit');
    assert.deepEqual([made.submit.getAttribute('aria-disabled'), made.submit.attributes.has('disabled'), said(made.submit)], ['true', false, 'Saving…']);
    made.form.fire('submit');
    await flush();
    assert.deepEqual([made.saves.length, made.submit.getAttribute('aria-disabled'), said(made.submit)], [1, null, 'Save note']);
});
test('closed before it was sent, nothing is saved or said; after, how it went is said', async () => {
    const early = await opened();
    early.port.readDocument = async () => { early.form.isConnected = false; return { kind: 'read', text: KEPT, version: 'v1' }; };
    await early.give('Likes tea.');
    assert.deepEqual([early.saves, early.toasts], [[], []]);
    const asked = await opened();
    asked.port.saveDocument = async (...given) => { asked.saves.push(given); asked.form.isConnected = false; return would(); };
    await asked.give('Likes tea.');
    assert.deepEqual([asked.saves.length, asked.toasts], [1, []]);
    for (const [answer, toast] of [[saved('Likes tea.'), ['Added to your memory.', false]], [{ kind: 'changed_since', text: '', version: 'v2' }, ['Your memory changed just now, so nothing was saved. Your words are kept: choose Add a note.', true]]]) {
        const late = await opened();
        late.port.saveDocument = async (text, version, confirm) => { late.form.isConnected = !confirm; return confirm ? answer : would(); };
        await late.give('Likes tea.');
        assert.deepEqual([late.toasts, document.activeElement], [[toast], null], 'the keyboard is wherever the owner took it');
    }
});
test('a memory is changed whole, in place of the old words, its reference kept', async () => {
    const made = await opened({ id: 'user/m2', answers: [would(changes), saved('Has three cats.', { id: 'user/m9', old: 'user/m2' })], listed: ['user/m9'] });
    assert.deepEqual([made.dialog.title, made.named('body').value, made.named('kind').value], ['Edit memory', 'Has two cats.\n\nThe black one is old.', 'About you']);
    await made.give('Has three cats.');
    const text = `${KEPT.replace('- Has two cats.\n  \n  The black one is old. <!-- m:user/m2 -->\n', '')}\n## About you\n\n- Has three cats. <!-- m:user/m2 -->\n`;
    assert.deepEqual(made.saves, [[text, 'v1', false], [text, 'v1', true]]);
    assert.deepEqual([made.toasts, document.activeElement.name], [[['Changed.', false]], 'user/m9']);
});
test('only its kind changed, its words are sent as they were, and it’s said to have moved', async () => {
    const made = await opened({ id: 'user/m2', answers: [would(changes), saved('Has two cats.\n\nThe black one is old.', { id: 'user/m2', kind: 'About your work', old: 'user/m2' })], listed: ['user/m2'] });
    await made.give('Has two cats.\n\nThe black one is old.', 'About your work');
    assert.ok(made.saves[0][0].endsWith('## About your work\n\n- Has two cats.\n  \n  The black one is old. <!-- m:user/m2 -->\n'), made.saves[0][0]);
    assert.deepEqual(made.toasts, [['Moved to “About your work”.', false]]);
});
test('nothing changed is nothing to save, and one with no kind asks for one', async () => {
    const same = await opened({ id: 'user/m1' });
    await same.give('Lives in York.');
    assert.deepEqual([same.said(), same.reads], ['It’s kept like that already, so there’s nothing to save.', ['file']]);
    const none = await opened({ id: 'user/m4', answers: [would(changes), saved('A new one.')] });
    assert.equal(none.named('kind').value, '');
    await none.give('A new one.');
    assert.equal(none.said(), 'Choose what kind of thing it is.');
    await none.give('A new one.', 'About you');
    assert.equal(none.dialog.closed, true);
});
test('a change that would add, forget or change another is never sent, and neither is one to another’s words', async () => {
    for (const answer of [would(), would({ kept: 0, changed: 2 }), would({ kept: 0, changed: 1, forgotten: 1 })]) {
        const made = await opened({ id: 'user/m1', answers: [answer] });
        await made.give('Lives in Hull.');
        assert.deepEqual([made.said(), made.saves.length], ['Nothing was saved. Hatchling would change more than this one memory.', 1]);
    }
    const twin = await opened({ id: 'user/m1' });
    await twin.give('Teaches maths.');
    assert.deepEqual([twin.saves, twin.dialog.closed], [[], false]);
});
test('Edit opens nothing it can’t read, or that’s gone, and says which', async () => {
    const gone = await opened({ id: 'user/m7' });
    assert.deepEqual([gone.form, gone.toasts, gone.reads], [null, [['That memory is no longer kept.', true]], ['file', 'list']]);
    // It isn't in the file when it can't be read, either (#1571).
    const unread = await opened({ id: 'user/m7', unreadable: 1 });
    assert.deepEqual([unread.form, unread.toasts], [null, [['That memory is no longer kept or can’t be read now.', true]]]);
    const failed = await opened({ id: 'user/m1', document: { kind: 'failed' } });
    assert.deepEqual([failed.form, failed.toasts], [null, [['Hatchling couldn’t read your memory just now. Try again in a moment.', true]]]);
    const offline = await opened({ id: 'user/m1', connection: 'offline' });
    assert.deepEqual([offline.form, offline.toasts, offline.reads], [null, [['Hatchling isn’t connected, so this can’t be changed now.', true]], []]);
});
test('taking one memory out of the file leaves every other line as it was', () => {
    assert.equal(withoutBullet(KEPT, 'user/m9'), KEPT);
    const left = withoutBullet(KEPT, 'user/m2');
    assert.equal(left, KEPT.replace('- Has two cats.\n  \n  The black one is old. <!-- m:user/m2 -->\n', ''));
    assert.deepEqual(documentBullets(left).map(bullet => bullet.id), ['user/m1', 'user/m3', 'user/m4']);
    assert.equal(withBullet('# Memory\n', 'About you', 'One.\nTwo.', null), '# Memory\n\n## About you\n\n- One.\n  Two.\n');
});
const LOST = { kind: 'failed', message: 'The connection closed.' };
/** The connection goes as the save is confirmed, which the broker did or didn't do. */
function loses(made, done) {
    made.port.saveDocument = async (...given) => {
        made.saves.push(given);
        if (!given[2])
            return would(made.changing);
        made.connect('offline');
        if (done !== null)
            made.port.file = { kind: 'read', text: done, version: 'v2' };
        return LOST;
    };
}
const back = (made) => { made.reconnect().fire('click'); made.connect('ready'); };
test('a save lost on its way is said to be unknown, and said to be saved once it’s found, not sent again', async () => {
    const made = await opened({ listed: ['user/new'] });
    loses(made, after('Likes tea.'));
    await made.give('Likes tea.');
    assert.equal(made.said(), 'Hatchling didn’t confirm it, so it may or may not be saved. The connection closed. Save again to find out: nothing is kept twice.Reconnect');
    back(made);
    assert.equal(made.said(), 'Connected again. What you saved before may or may not be kept. Save again to find out: nothing is kept twice.');
    await made.give('Likes  tea.');
    assert.deepEqual([made.saves.length, made.dialog.closed, made.toasts, document.activeElement.name], [2, true, [['It was saved the first time.', false]], 'user/new']);
    assert.equal(hasUnsavedNotes(made.ctx), false);
});
test('until it’s known, nothing is called unsaved: not when it can’t be read, nor when the words can’t be sent', async () => {
    const made = await opened();
    loses(made, after('Likes tea.'));
    await made.give('Likes tea.');
    await made.give('Likes tea.');
    assert.equal(made.said(), 'What you saved before may or may not be kept. Hatchling isn’t connected. Your words stay here.Reconnect');
    made.reconnect().fire('click');
    made.connect('offline');
    assert.match(made.said(), /^What you saved before may or may not be kept\. Hatchling isn’t connected\./u);
    back(made);
    made.port.file = { kind: 'failed' };
    await made.give('Likes tea.');
    assert.equal(made.said(), 'What you saved before may or may not be kept. Hatchling couldn’t read your memory just now. Try again in a moment.');
    await made.give('x'.repeat(1001));
    assert.equal(made.said(), 'What you saved before may or may not be kept. Too long by about 1 letter. Shorten it, or make it two notes.');
    assert.equal(made.saves.length, 2);
});
test('a lost save of a new kind alone, or of new words, is found by what it made', async () => {
    const moved = await opened({ id: 'user/m1', listed: ['user/m1'] });
    moved.changing = changes;
    loses(moved, after('Lives in York.', { id: 'user/m1', kind: 'About your work', old: 'user/m1' }));
    await moved.give('Lives in York.', 'About your work');
    back(moved);
    await moved.give('Lives in York.', 'About your work');
    assert.deepEqual([moved.saves.length, moved.toasts], [2, [['It was saved the first time.', false]]]);
    const never = await opened({ id: 'user/m1' });
    never.changing = changes;
    loses(never, null);
    await never.give('Lives in York.', 'About your work');
    back(never);
    await never.give('Lives in York.', 'About your work');
    assert.equal(never.saves.length, 4, 'not there, so it’s sent again');
});
test('changed after a save that was kept, the words are said to be a change of it, and kept as one', async () => {
    for (const id of [null, 'user/m1']) {
        const made = await opened({ id });
        made.changing = id === null ? {} : changes;
        loses(made, after('Likes tea.', { old: id }));
        await made.give('Likes tea.');
        back(made);
        await made.give('Likes green tea.');
        assert.deepEqual([made.saves.length, made.dialog.title, made.named('body').value], [2, 'Edit memory', 'Likes green tea.']);
        assert.equal(made.said(), 'What you saved before was kept: “Likes tea.”, under “About you”. Save again to change it to what’s here now.');
        made.changing = changes;
        await made.give('Likes green tea.');
        assert.ok(made.saves[2][0].endsWith('- Likes green tea. <!-- m:user/new -->\n'));
        assert.doesNotMatch(made.saves[2][0], /Likes tea\./u);
    }
});
test('with no answer and the connection there, the memory is read at once, and what’s found is said', async () => {
    const found = await opened({ answers: [would(), LOST] });
    found.port.readDocument = async () => ({ kind: 'read', version: 'v', text: found.saves.length === 2 ? after('Likes tea.') : KEPT });
    await found.give('Likes tea.');
    assert.match(found.toasts[0][0], /^Added to your memory\./u);
    const none = await opened({ answers: [would(), LOST, would(), saved('Likes tea.')] });
    await none.give('Likes tea.');
    assert.equal(none.said(), 'Hatchling didn’t confirm it, and it isn’t in your memory now. The connection closed. Save again to try once more: nothing is kept twice.');
    assert.deepEqual([none.reads, none.toasts], [['file', 'file', 'list'], []]);
    await none.give('Likes tea.');
    assert.equal(none.dialog.closed, true);
    const odd = await opened({ answers: [would(), would()] });
    await odd.give('Likes tea.');
    assert.match(odd.said(), /isn’t in your memory now\. Save again/u);
});
test('one that landed as another was asked for is found then too', async () => {
    const made = await opened({ answers: [would(), LOST, { kind: 'changed_since', text: after('Likes tea.'), version: 'v3' }] });
    await made.give('Likes tea.');
    await made.give('Likes tea.');
    assert.deepEqual(made.toasts.map(([words]) => words.slice(0, 28)), ['It was saved the first time.']);
});
test('Hatchling saying it couldn’t is no save, said once and plainly', async () => {
    const couldnt = { kind: 'failed', message: 'Hatchling couldn’t change your memory. Its log says why.', answered: true };
    const words = await opened({ answers: [would(), couldnt] });
    await words.give('Likes tea.');
    assert.equal(words.said(), 'Nothing was saved. Hatchling couldn’t change your memory. Its log says why.');
    const kind = await opened({ id: 'user/m1', answers: [would(changes), couldnt] });
    await kind.give('Lives in York.', 'About your work');
    assert.equal(kind.said(), 'Its kind wasn’t changed. Hatchling couldn’t change your memory. Its log says why. A memory kept before Hatchling recorded kinds can be given one only along with new words.');
    kind.close();
    await kind.edit('user/m1');
    assert.equal(kind.said(), '', 'nothing is left open about it');
});
test('kept twice over, the old words still there, is said', async () => {
    const made = await opened({ id: 'user/m1', answers: [would(changes), saved('Lives in Hull.')], listed: ['user/new'] });
    await made.give('Lives in Hull.');
    assert.deepEqual(made.toasts, [['Your new words are kept, and the old ones still are too. Forget those if you don’t need them.', false]]);
});
test('a memory from before kinds were recorded is offered one only along with new words', async () => {
    const made = await opened({ id: 'user/m4', details: { 'user/m4': { recorded: false } }, answers: [would(changes), saved('A new one.', { old: 'user/m4' })] });
    const kind = made.named('kind');
    assert.equal(kind.disabled, true);
    assert.match(said(find(made.form, element => element.id === kind.getAttribute('aria-describedby'))), /To give it one, change its words too\./u);
    made.type('A new one.');
    assert.equal(kind.disabled, false);
    kind.value = 'About you';
    kind.fire('change');
    made.type('An  old one.');
    assert.deepEqual([kind.disabled, made.ctx.dialogs === undefined], [true, false]);
    made.type('A new one.');
    await made.give('A new one.', 'About you');
    assert.equal(made.saves.length, 2);
    const recorded = await opened({ id: 'user/m4', details: { 'user/m4': { recorded: true } } });
    assert.deepEqual([recorded.named('kind').disabled, recorded.named('kind').getAttribute('aria-describedby')], [undefined, null]);
});
test('a new spacing alone is said to be that, and beside a new kind it isn’t left out unsaid', async () => {
    const made = await opened({ id: 'user/m2', answers: [would(changes), saved('Has two cats.\n\nThe black one is old.', { id: 'user/m2', kind: 'About your work', old: 'user/m2' })], listed: ['user/m2'] });
    await made.give('Has two cats. The black one is old.');
    assert.deepEqual([made.said(), made.saves], ['Only its spacing is different, and Hatchling keeps a memory as it was when only that changes. There’s nothing to save.', []]);
    await made.give('Has two cats. The black one is old.', 'About your work');
    assert.ok(made.saves[0][0].endsWith('- Has two cats.\n  \n  The black one is old. <!-- m:user/m2 -->\n'));
    assert.deepEqual(made.toasts, [['Moved to “About your work”. Its spacing stays as it was: Hatchling doesn’t change a memory for that alone.', false]]);
});
test('changed elsewhere while it was open, that’s said, and saving again puts these words in its place', async () => {
    for (const [text, now] of [
        [KEPT.replace('Lives in York.', 'Lives in Leeds.'), '“Lives in Leeds.”, under “About you”'],
        [KEPT.replace('## About you', '## About your work'), '“Lives in York.”, under “About your work”'],
        [KEPT.replace('## About you', '## Other'), '“Lives in York.”, under “Other”'],
    ]) {
        const made = await opened({ id: 'user/m1', answers: [would(changes), saved('Lives in Hull.', { old: 'user/m1' })] });
        made.port.file = { kind: 'read', text, version: 'v2' };
        await made.give('Lives in Hull.');
        assert.deepEqual([made.said(), made.saves, made.named('body').value], [`That memory changed meanwhile, so nothing was saved. It’s now ${now}. Save again to put these words in its place.`, [], 'Lives in Hull.']);
        await made.give('Lives in Hull.');
        assert.deepEqual([made.saves.length, made.dialog.closed], [2, true]);
    }
});
test('forgotten elsewhere while it was open, its words become a new note, and only when asked', async () => {
    const made = await opened({ id: 'user/m1', answers: [would(), saved('Lives in Hull.')] });
    made.port.file = { kind: 'read', text: withoutBullet(KEPT, 'user/m1'), version: 'v2' };
    await made.give('Lives in Hull.');
    assert.deepEqual([made.dialog.title, made.said(), made.saves], ['Add a note', 'That memory is no longer kept, so nothing was changed. Save again to add these words as a new note.', []]);
    await made.give('Lives in Hull.');
    assert.ok(made.saves[0][0].endsWith('- Lives in Hull.\n'));
});
test('one that can’t be read any more isn’t said to be gone (#1571)', async () => {
    const made = await opened({ id: 'user/m1', unreadable: 1 });
    made.port.file = { kind: 'read', text: withoutBullet(KEPT, 'user/m1'), version: 'v2' };
    await made.give('Lives in Hull.');
    assert.deepEqual([made.said(), made.saves], ['That memory is no longer kept or can’t be read now, so nothing was changed. Save again to add these words as a new note.', []]);
});
test('while it saves, the words can’t be changed, and nor can the kind', async () => {
    const made = await opened({ answers: [would(), saved('Likes tea.')] });
    made.type('Likes tea.');
    made.form.fire('submit');
    assert.equal(made.named('body').readOnly, true);
    made.named('kind').value = 'About your work';
    made.named('kind').fire('change');
    assert.equal(made.named('kind').value, 'About you');
    await flush();
    const failed = await opened({ document: { kind: 'failed' } });
    await failed.give('Likes tea.');
    assert.equal(failed.named('body').readOnly, false);
});
test('closed with words in it, the form has them again when it’s opened, until they’re saved or started over', async () => {
    const made = await opened({ answers: [would(), saved('Likes tea.')] });
    assert.equal(hasUnsavedNotes(made.ctx), false);
    made.type('Likes tea.');
    made.named('kind').value = 'About your work';
    made.named('kind').fire('change');
    assert.equal(hasUnsavedNotes(made.ctx), true);
    made.close();
    assert.equal(hasUnsavedNotes(made.ctx), true);
    made.add();
    assert.deepEqual([made.named('body').value, made.named('kind').value], ['Likes tea.', 'About your work']);
    assert.match(said(made.form), /Kept from before, and not saved yet\. Start over/u);
    made.button('Start over').fire('click');
    assert.deepEqual([made.named('body').value, made.button('Start over'), hasUnsavedNotes(made.ctx)], ['', null, false]);
    made.type('  \n');
    assert.equal(hasUnsavedNotes(made.ctx), false, 'nothing written');
    await made.give('Likes tea.');
    assert.equal(hasUnsavedNotes(made.ctx), false);
    made.add();
    assert.equal(made.named('body').value, '');
});
test('a change closed unsaved is there again under its own Edit, and nowhere else', async () => {
    const made = await opened({ id: 'user/m1', listed: ['user/m1', 'user/m3'] });
    made.type('Lives in Hull.');
    made.close();
    made.add();
    assert.equal(made.named('body').value, '');
    made.close();
    await made.edit('user/m3');
    assert.equal(made.named('body').value, 'Teaches maths.');
    assert.equal(made.button('Start over'), null);
    made.close();
    await made.edit('user/m1');
    assert.deepEqual([made.named('body').value, made.said()], ['Lives in Hull.', '']);
    made.close();
    made.port.file = { kind: 'read', text: KEPT.replace('Lives in York.', 'Lives in Leeds.'), version: 'v2' };
    await made.edit('user/m1');
    assert.deepEqual([made.named('body').value, made.said()], ['Lives in Hull.', 'That memory changed after you wrote this. It’s now “Lives in Leeds.”, under “About you”. Save to put these words in its place.']);
    made.button('Start over').fire('click');
    assert.equal(made.named('body').value, 'Lives in Leeds.');
    made.type('Lives in Leeds.');
    assert.equal(hasUnsavedNotes(made.ctx), false, 'as it’s kept');
});
test('the words for a memory that’s gone are given back by Add a note', async () => {
    const made = await opened({ id: 'user/m1' });
    made.type('Lives in Hull.');
    made.close();
    made.port.file = { kind: 'read', text: withoutBullet(KEPT, 'user/m1'), version: 'v2' };
    await made.edit('user/m1');
    assert.match(made.toasts[0][0], /^That memory is no longer kept\. The words you were writing are: choose Add a note/u);
    made.port.listed = () => 'failed';
    made.add();
    assert.equal(made.named('body').value, '', 'a list that wasn’t read doesn’t say it’s gone');
    made.port.listed = () => 'read';
    made.close();
    made.add();
    assert.deepEqual([made.dialog.title, made.named('body').value], ['Add a note', 'Lives in Hull.']);
});
test('closed as it was confirmed and the answer lost, the words are kept, and what can be done is said', async () => {
    for (const [id, does] of [[null, 'Add a note'], ['user/m1', 'Edit, or Add a note if it’s gone']]) {
        const made = await opened({ id, listed: ['user/m1'] });
        made.changing = id === null ? {} : changes;
        loses(made, after('Likes tea.', { old: id }));
        const send = made.port.saveDocument;
        made.port.saveDocument = (...given) => {
            if (given[2])
                made.close();
            return send(...given);
        };
        await made.give('Likes tea.');
        assert.deepEqual(made.toasts, [[`Hatchling didn’t confirm that save. Your words are kept: choose ${does}.`, true]]);
        assert.equal(hasUnsavedNotes(made.ctx), true);
        made.ctx.state.memory = [];
        made.add();
        assert.equal(made.named('body').value, 'Likes tea.');
        assert.match(made.said(), /^What you saved before may or may not be kept\. Save again to find out/u);
        assert.doesNotMatch(said(made.form), /not saved yet/u);
        made.connect('ready');
        await made.give('Likes tea.', 'About you');
        assert.match(made.toasts[1][0], /^It was saved the first time\./u);
    }
});
test('closed and opened again while it saves, how it went is said there', async () => {
    let answer;
    const made = await opened({ answers: [would()], listed: ['user/new'] });
    const first = made.port.saveDocument;
    made.port.saveDocument = (...given) => given[2] ? new Promise((resolve) => { answer = resolve; }) : first(...given);
    await made.give('Likes tea.');
    made.close();
    made.add();
    assert.deepEqual([made.named('body').readOnly, said(made.submit), made.said()], [true, 'Saving…', '']);
    made.button('Start over').fire('click');
    assert.equal(made.named('body').value, 'Likes tea.');
    answer({ kind: 'changed_since', text: KEPT, version: 'v2' });
    await flush();
    assert.deepEqual([made.named('body').readOnly, made.said(), made.toasts], [false, 'Your memory changed just now, so nothing was saved. Try again.', []]);
});
test('Edit says it’s opening, opens once, and gives way to another page, dialog or memory', async () => {
    const made = await opened();
    made.close();
    let forms = 0;
    const open = made.ctx.dialogs.open;
    made.ctx.dialogs.open = (...given) => { forms++; return open(...given); };
    const both = [made.edit('user/m1'), made.edit('user/m1')];
    assert.deepEqual([isOpening('user/m1'), made.renders], [true, [true]]);
    await Promise.all(both);
    assert.deepEqual([isOpening('user/m1'), made.renders, forms], [false, [true, false], 1]);
    made.close();
    const page = made.edit('user/m1');
    made.ctx.ui.route = 'chat';
    await page;
    made.ctx.ui.route = 'memory';
    const dialog = made.edit('user/m1');
    made.add();
    await dialog;
    assert.deepEqual([forms, made.dialog.title, isOpening('user/m1')], [2, 'Add a note', false]);
    made.close();
    await Promise.all([made.edit('user/m1'), made.edit('user/m3')]);
    assert.deepEqual([forms, made.named('body').value], [3, 'Teaches maths.']);
});
test('a change to a memory that’s gone doesn’t take the place of a new note being written', async () => {
    const made = await opened({ id: 'user/m1', answers: [would(), saved('Likes tea.')] });
    made.close();
    made.add();
    made.type('Likes tea.');
    made.close();
    await made.edit('user/m1');
    made.port.file = { kind: 'read', text: withoutBullet(KEPT, 'user/m1'), version: 'v2' };
    await made.give('Lives in Hull.');
    assert.equal(made.dialog.title, 'Add a note');
    made.close();
    made.add();
    assert.equal(made.named('body').value, 'Likes tea.');
    await made.give('Likes tea.');
    made.add();
    assert.equal(made.named('body').value, 'Lives in Hull.');
});
test('put back as it was after a save that was lost, it isn’t called unchanged: what was kept is said', async () => {
    const made = await opened({ id: 'user/m1' });
    made.changing = changes;
    loses(made, after('Lives in Hull.', { old: 'user/m1' }));
    await made.give('Lives in Hull.');
    back(made);
    await made.give('Lives in York.');
    assert.equal(made.said(), 'What you saved before was kept: “Lives in Hull.”, under “About you”. Save again to change it to what’s here now.');
});
test('saved when it was only asked about, it’s said to be saved', async () => {
    const made = await opened({ answers: [saved('Likes tea.')], listed: ['user/new'] });
    await made.give('Likes tea.');
    assert.deepEqual([made.saves.length, made.toasts], [1, [['Added to your memory.', false]]]);
});
test('words for a memory the owner forgot aren’t given back, and don’t ask before a reload', async () => {
    const made = await opened({ id: 'user/m1' });
    made.lists([['user/m1', 'Lives in York.'], ['user/m3', 'Teaches maths.']]);
    made.type('Lives in York. Secret bit.');
    made.close();
    await made.edit('user/m3');
    made.type('Teaches art.');
    made.close();
    await made.forget('user/m1', async () => { made.lists([['user/m3', 'Teaches maths.']]); return { ok: true, message: '' }; });
    made.add();
    assert.equal(made.named('body').value, '');
    made.close();
    made.lists([]);
    made.add();
    assert.equal(made.named('body').value, 'Teaches art.', 'one gone another way is');
});
test('forgotten and the list not read again, the words go too', async () => {
    const made = await opened({ id: 'user/m1' });
    made.lists([['user/m1', 'Lives in York.']]);
    made.type('Secret bit.');
    made.close();
    await made.forget('user/m1', async () => { made.port.listed = () => 'failed'; return { ok: true, message: '' }; });
    assert.equal(hasUnsavedNotes(made.ctx), false);
});
test('a forget that failed keeps the words under Edit, and they go once the memory is off the list', async () => {
    const made = await opened({ id: 'user/m1' });
    made.lists([['user/m1', 'Lives in York.']]);
    made.type('Secret bit.');
    made.close();
    const failed = { ok: false, message: 'The connection closed.' };
    assert.equal(await made.forget('user/m1', async () => failed), failed);
    await made.edit('user/m1');
    assert.equal(made.named('body').value, 'Secret bit.');
    made.close();
    made.lists([]);
    assert.equal(hasUnsavedNotes(made.ctx), false);
    made.add();
    assert.equal(made.named('body').value, '');
});
test('words written on after a forget that failed are given back when the memory goes', async () => {
    const made = await opened({ id: 'user/m1' });
    made.lists([['user/m1', 'Lives in York.']]);
    made.type('Lives in Leeds.');
    made.close();
    await made.forget('user/m1', async () => ({ ok: false, message: 'Not connected.' }));
    await made.edit('user/m1');
    made.type('Lives in Leeds, by the river.');
    made.close();
    made.lists([]);
    assert.equal(hasUnsavedNotes(made.ctx), true);
    made.add();
    assert.equal(made.named('body').value, 'Lives in Leeds, by the river.');
});
test('a change whose save was lost goes with the memory it was saved to', async () => {
    for (const id of [null, 'user/m1']) {
        const made = await opened({ id });
        made.changing = id === null ? {} : changes;
        loses(made, after('Secret.', { old: id }));
        await made.give('Secret.');
        made.type('Secret. And more.');
        made.close();
        made.lists([['user/new', 'Secret.']]);
        await made.forget('user/new', async () => { made.lists([]); return { ok: true, message: '' }; });
        assert.equal(hasUnsavedNotes(made.ctx), false);
        made.add();
        assert.equal(made.named('body').value, '');
    }
});
test('forgotten while a change to it was being saved, its words aren’t offered as a new note', async () => {
    let answer;
    const made = await opened({ id: 'user/m1' });
    made.lists([['user/m1', 'Lives in York.']]);
    made.port.saveDocument = () => new Promise((resolve) => { answer = resolve; });
    await made.give('Secret bit.');
    answer(would(changes));
    await flush();
    made.close();
    await made.forget('user/m1', async () => { made.lists([]); return { ok: true, message: '' }; });
    answer({ kind: 'changed_since', text: withoutBullet(KEPT, 'user/m1'), version: 'v2' });
    await flush();
    assert.deepEqual(made.toasts, [['Your memory changed just now, so nothing was saved.', true]]);
    made.add();
    assert.equal(made.named('body').value, '');
});
test('a save that was lost is settled by a list that has it: nothing asks, and nothing is given back', async () => {
    const made = await opened();
    loses(made, after('Likes tea.'));
    await made.give('Likes tea.');
    assert.equal(hasUnsavedNotes(made.ctx), true);
    made.lists([['project/x', 'Likes tea.']]);
    assert.equal(hasUnsavedNotes(made.ctx), true, 'not by one that isn’t the owner’s own');
    made.lists([['user/new', 'Likes tea.']]);
    assert.equal(hasUnsavedNotes(made.ctx), false, 'in the open form too');
    made.close();
    assert.equal(hasUnsavedNotes(made.ctx), false);
    made.add();
    assert.deepEqual([made.named('body').value, made.said()], ['', '']);
    const moved = await opened({ id: 'user/m1' });
    moved.changing = changes;
    loses(moved, null);
    await moved.give('Lives in York.', 'About your work');
    moved.close();
    moved.lists([['user/m1', 'Lives in York.']]);
    assert.equal(hasUnsavedNotes(moved.ctx), true, 'listed under its old kind');
    moved.lists([['user/m1', 'Lives in York.']], 'About your work');
    assert.equal(hasUnsavedNotes(moved.ctx), false);
});
test('what was written after a save that was lost is given back as a change of what the list has', async () => {
    const made = await opened();
    loses(made, after('Likes tea.'));
    await made.give('Likes tea.');
    made.type('Likes green tea.');
    made.close();
    made.lists([['user/new', 'Likes tea.']]);
    made.connect('ready');
    assert.equal(hasUnsavedNotes(made.ctx), true);
    made.add();
    assert.deepEqual([made.dialog.title, made.named('body').value, made.said()], ['Edit memory', 'Likes green tea.', 'What you saved before was kept: “Likes tea.”, under “About you”. Save again to change it to what’s here now.']);
    made.close();
    made.add();
    assert.equal(made.named('body').value, '', 'from then on it’s under that memory’s Edit');
    made.close();
    await made.edit('user/new');
    assert.deepEqual([made.named('body').value, made.said()], ['Likes green tea.', '']);
});
test('reading the file for Edit settles a lost save too', async () => {
    const made = await opened({ id: 'user/m1' });
    made.changing = changes;
    loses(made, after('Lives in York.', { id: 'user/m1', kind: 'About your work', old: 'user/m1' }));
    await made.give('Lives in York.', 'About your work');
    made.close();
    made.connect('ready');
    await made.edit('user/m1');
    assert.deepEqual([made.named('kind').value, made.said()], ['About your work', '']);
});
test('that a memory changed under the words is said each time, until they’re saved or started over', async () => {
    const WARNING = /^That memory changed after you wrote this\. It’s now “Lives in Leeds\.”/u;
    const made = await opened({ id: 'user/m1', listed: ['user/m1'] });
    made.type('Lives in Hull.');
    made.close();
    made.port.file = { kind: 'read', text: KEPT.replace('Lives in York.', 'Lives in Leeds.'), version: 'v2' };
    for (let time = 0; time < 3; time++) {
        await made.edit('user/m1');
        assert.match(made.said(), WARNING);
        made.type(`Lives in Hull. ${time}`);
        made.close();
    }
    await made.edit('user/m1');
    made.button('Start over').fire('click');
    made.type('Lives in Hull.');
    made.close();
    await made.edit('user/m1');
    assert.equal(made.said(), '');
    const saving = await opened({ id: 'user/m1' });
    saving.port.file = made.port.file;
    await saving.give('Lives in Hull.');
    assert.match(saving.said(), /^That memory changed meanwhile/u);
    saving.close();
    await saving.edit('user/m1');
    assert.match(saving.said(), WARNING);
});
test('closed and opened again before anything was sent, it’s said not to be saved', async () => {
    let read;
    const made = await opened();
    const file = made.port.file;
    made.port.readDocument = () => new Promise((resolve) => { read = resolve; });
    await made.give('Likes tea.');
    made.close();
    made.add();
    assert.equal(said(made.submit), 'Saving…');
    read(file);
    await flush();
    assert.deepEqual([said(made.submit), made.said(), made.named('body').value, made.saves, made.toasts], ['Save note', 'Nothing was saved, because the form was closed first. Your words are kept here.', 'Likes tea.', [], []]);
    const again = await opened();
    loses(again, null);
    await again.give('Likes tea.');
    again.connect('ready');
    again.port.readDocument = made.port.readDocument;
    await again.give('Likes tea.');
    again.close();
    again.add();
    read(file);
    await flush();
    assert.equal(again.said(), 'What you saved before may or may not be kept. Save again to find out: nothing is kept twice.');
});
test('Start over can’t be used while it’s being saved, and why is said with it', async () => {
    let read;
    const made = await opened();
    made.type('Likes tea.');
    made.close();
    made.add();
    const over = made.button('Start over');
    const why = () => said(find(made.form, element => element.id === over.getAttribute('aria-describedby')));
    assert.deepEqual([over.getAttribute('aria-disabled'), why()], [null, '']);
    made.port.readDocument = () => new Promise((resolve) => { read = resolve; });
    await made.give('Likes tea.');
    assert.deepEqual([over.getAttribute('aria-disabled'), why()], ['true', ' Not while it’s being saved.']);
    over.fire('click');
    assert.equal(made.named('body').value, 'Likes tea.');
    read({ kind: 'failed' });
    await flush();
    assert.deepEqual([over.getAttribute('aria-disabled'), why()], [null, '']);
    over.fire('click');
    assert.equal(made.named('body').value, '');
});
test('a change to what an earlier save here kept isn’t called a change by another', async () => {
    const made = await opened({ id: 'user/m1' });
    made.changing = changes;
    loses(made, after('Lives in Hull.', { old: 'user/m1' }));
    await made.give('Lives in Hull.');
    back(made);
    await made.give('Lives in Hull now.');
    assert.match(made.said(), /^What you saved before was kept/u);
    made.close();
    await made.edit('user/new');
    assert.deepEqual([made.named('body').value, made.said()], ['Lives in Hull now.', '']);
});
