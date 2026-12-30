// The live Memory page says only what it read (#835): what's kept, once
// listed; that it couldn't read, with a way to try again, never "nothing
// kept"; and a mode's words only once the broker has said which. Over a
// minimal DOM that records listeners.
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
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
    replaceChildren() { }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    querySelector(sought) { const name = /^\[name="(.*)"\]$/u.exec(sought)?.[1]; return name === undefined ? null : findAll(this, element => element.getAttribute('name') === name)[0] ?? null; }
    focus() { }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { } }); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
}
globalThis.Node = FakeNode;
globalThis.HTMLDetailsElement = class extends FakeElement {
};
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: null, getElementById: () => null };
const { FORGOTTEN_ID, renderMemory } = await import('../../dist/app/features/memory/memory.js');
const { hasUnsavedNotes } = await import('../../dist/app/features/memory/note.js');
const { searchRow } = await import('../../dist/app/features/search/search.js');
const { searchWorkspace } = await import('../../dist/app/features/search/search-model.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const findAll = (node, predicate, out = []) => {
    if (node instanceof FakeElement && predicate(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            findAll(child, predicate, out);
    return out;
};
const buttonNamed = (node, label) => findAll(node, element => element.tagName === 'button' && text(element) === label)[0];
const ENTRY = { id: 'user/a', kind: 'memory', title: 'Sam is vegetarian.', body: 'Sam is vegetarian.', date: 'Kept automatically, Nov 29, 2026', closeness: 0 };
const AUTOMATIC_INTRO = /kept at once, and the chat says so/;
const ASK_INTRO = /kept only once you approve the words/;
/** The page as live, its memory port saying `mode` and `listed`. */
function page({ mode = 'automatic', listed = 'read', memory = [], loop = { kind: 'unread' }, details = {}, usage = { kind: 'unread' }, review = undefined, forgotten = { kind: 'unread' }, restore = undefined, filter = 'all', unreadable = 0 } = {}) {
    const asked = [];
    const toasts = [];
    const ends = [], heard = [];
    const port = {
        mode: () => mode,
        listed: () => listed,
        unreadable: () => unreadable,
        loop: () => loop,
        usage: () => usage,
        forgotten: () => forgotten, inChats: () => [],
        restore: restore ?? ((id) => { asked.push(`restore ${id}`); return Promise.resolve({ ok: true, message: 'restored' }); }),
        setLoop: (on) => { asked.push(`set_loop ${on}`); return Promise.resolve({ ok: true, message: on ? 'on' : 'off' }); },
        setLoopReads: (server, on) => { asked.push(`set_loop_reads ${server} ${on}`); return Promise.resolve({ ok: true, message: 'reads' }); },
        showLeft: id => { asked.push(`show_left ${id}`); return Promise.resolve({ ok: id !== 'said/9', message: 'gone' }); },
        runLoop: ended => { asked.push('run_loop'); ends.push(ended); return Promise.resolve({ ok: true, message: 'soon' }); },
        of: (id) => details[id],
        retry: () => { asked.push('retry'); return Promise.resolve(); },
        opened: () => Promise.resolve(),
        setMode: () => Promise.resolve({ ok: true, message: '' }),
        confirm: () => Promise.resolve({ ok: true, message: '' }),
    };
    const ctx = {
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode: 'live', memory },
        ui: { keptFilter: filter, memoryFilter: 'memory' },
        memoryDetails: port,
        review,
        render: () => { },
        toast: (message, failed) => { toasts.push([message, failed]); },
        hear: words => { heard.push(words); },
        dialogs: { confirm: (title, body, yes, options) => { asked.push(`confirm ${title} ${options?.label ?? ''}`); yes(); }, open: () => ({ close() { } }) },
        run: () => Promise.resolve({ ok: true, message: '' }),
    };
    return { root: renderMemory(ctx), asked, toasts, ctx, ends, heard };
}
test('read and empty, it says nothing is kept, in the mode the broker said', () => {
    const automatic = text(page().root);
    assert.match(automatic, /Nothing kept yet\./);
    assert.match(automatic, AUTOMATIC_INTRO);
    assert.match(automatic, /it’s kept, and the chat says so/);
    const ask = text(page({ mode: 'ask' }).root);
    assert.match(ask, /Nothing kept yet\./);
    assert.match(ask, ASK_INTRO);
    assert.match(ask, /it asks to remember it, and you approve/);
});
test('some that can’t be read are said to be, beside the others, and never “nothing kept” (#1571)', () => {
    const one = text(page({ memory: [ENTRY], unreadable: 1 }).root);
    assert.match(one, /1 memory can’t be read, so it isn’t shown here or given to the agent\. It may be an older version of another\./);
    assert.match(one, /Sam is vegetarian\./);
    const usage = { kind: 'read', items: 0, size: '0 B', sources: [], scopes: [], health: 'What the map says.', file: 'The file.', unreadable: 2 };
    const none = text(page({ unreadable: 2, usage }).root);
    assert.match(none, /2 memories can’t be read, so they aren’t shown here or given to the agent\. Some may be older versions of others\./);
    assert.match(none, /What the map says\./);
    assert.doesNotMatch(none, /Nothing kept yet/);
    assert.doesNotMatch(text(page({ memory: [ENTRY] }).root), /can’t be read/);
});
test('a mode not yet said is described as neither', () => {
    const said = text(page({ mode: 'unread' }).root);
    assert.match(said, /Nothing kept yet\./);
    assert.doesNotMatch(said, AUTOMATIC_INTRO);
    assert.doesNotMatch(said, ASK_INTRO);
    assert.doesNotMatch(said, /it asks to remember it|the chat says so/);
});
test('a list it could not read is said to be, never "nothing kept", and can be read again', async () => {
    for (const mode of ['automatic', 'ask', 'unread']) {
        const { root, asked } = page({ mode, listed: 'failed' });
        const said = text(root);
        assert.match(said, /Your memory couldn’t load/, mode);
        assert.doesNotMatch(said, /Nothing kept yet/, mode);
        buttonNamed(root, 'Try again').fire('click');
        assert.deepEqual(asked, ['retry'], mode);
        await new Promise(resolve => setImmediate(resolve));
    }
});
test('not read yet, it says it’s being read', () => {
    const { root, asked } = page({ mode: 'unread', listed: 'unread' });
    const said = text(root);
    assert.match(said, /Loading your memory…/);
    assert.doesNotMatch(said, /Nothing kept yet/);
    assert.doesNotMatch(said, AUTOMATIC_INTRO);
    assert.doesNotMatch(said, ASK_INTRO);
    assert.equal(buttonNamed(root, 'Try again'), undefined);
    assert.deepEqual(asked, []);
});
test('read once and not again, what was read stays, said as last read', () => {
    const { root, asked } = page({ listed: 'failed', memory: [ENTRY] });
    const said = text(root);
    assert.match(said, /Sam is vegetarian\./);
    assert.match(said, /Your memory couldn’t load/);
    buttonNamed(root, 'Try again').fire('click');
    assert.deepEqual(asked, ['retry']);
    // Read, the same list says nothing of reading.
    const fresh = page({ memory: [ENTRY] });
    assert.doesNotMatch(text(fresh.root), /couldn’t read|Nothing kept yet/);
    assert.equal(buttonNamed(fresh.root, 'Try again'), undefined);
});
/** The page's kinds, and which is chosen. */
const kinds = (root) => {
    const group = findAll(root, element => element.getAttribute('aria-label') === 'View filter')[0];
    return findAll(group, element => element.tagName === 'button').map(element => element.getAttribute('aria-pressed') === 'true' ? `[${text(element)}]` : text(element));
};
test('memories are listed by the kind Hatchling recorded, and one without is under All and No kind (#612)', () => {
    const entry = (id, body) => ({ ...ENTRY, id, body });
    const memory = [entry('a', 'Vegetarian.'), entry('b', 'Answer in metric.'), entry('c', 'Works on trains.'), entry('d', 'Notes are in the shed.'), entry('e', 'From long ago.'), entry('f', 'Of a kind not known here.')];
    const of = (kind, automatic = false) => ({ ...DETAIL, kind, automatic });
    const details = { a: of('About you'), b: of('How you want it to work', true), c: of('About your work'), d: of('Where something is'), f: of(null) };
    const listed = (filter) => memory.map(({ body }) => body).filter(body => text(page({ memory, details, filter }).root).includes(body));
    assert.deepEqual(listed('all'), memory.map(({ body }) => body));
    for (const [filter, bodies] of [['owner', ['Vegetarian.']], ['guidance', ['Answer in metric.']], ['work', ['Works on trains.']], ['pointer', ['Notes are in the shed.']], ['none', ['From long ago.', 'Of a kind not known here.']], ['automatic', ['Answer in metric.']]])
        assert.deepEqual(listed(filter), bodies, filter);
    assert.deepEqual(kinds(page({ memory, details, filter: 'work' }).root), ['All', 'About you', 'How you want it to work', '[About your work]', 'Where something is', 'No kind', 'Kept automatically']);
    // With a kind for each, none is offered; chosen already, it stays while it's looked at.
    const known = { memory: [memory[0]], details };
    assert.ok(!kinds(page(known).root).includes('No kind'));
    assert.ok(kinds(page({ ...known, filter: 'none' }).root).includes('[No kind]'));
    assert.match(text(page({ ...known, filter: 'work' }).root), /Nothing of this kind\.All lists everything that’s kept\./u);
    assert.match(text(page({ ...known, filter: 'automatic' }).root), /Nothing kept automatically\./u);
    const { root, ctx } = page(known);
    buttonNamed(root, 'Where something is').fire('click');
    assert.equal(ctx.ui.keptFilter, 'pointer');
});
test('no memory on this install says so, and lists nothing', () => {
    const said = text(page({ mode: 'off', listed: 'off' }).root);
    assert.match(said, /Hatchling keeps no memory on this install\./);
    assert.doesNotMatch(said, /Nothing kept yet|couldn’t read/);
});
const DETAIL = { kind: 'About you', why: null, howToApply: null, description: null, absence: false, origin: 'Asked to remember by a scheduled run', confirmed: null, due: false, replaces: null, bringsBack: null, automatic: true, byLoop: false, merged: [], earlier: [], loopAsked: null };
test('a memory due says who asked: the owner, or the memory loop and its reason (#857)', () => {
    const owners = text(page({ memory: [ENTRY], details: { [ENTRY.id]: { ...DETAIL, due: true } } }).root);
    assert.match(owners, /Is this still so\? You asked to be asked by now\./);
    assert.doesNotMatch(owners, /memory loop asks/);
    const loops = page({ memory: [ENTRY], details: { [ENTRY.id]: { ...DETAIL, due: true, loopAsked: 'They may relocate next spring.' } } }).root;
    const said = text(loops);
    assert.match(said, /Is this still so\? The memory loop asks\./);
    assert.match(said, /Its reason: They may relocate next spring\./);
    assert.doesNotMatch(said, /You asked to be asked/);
    assert.ok(buttonNamed(loops, 'Still so'));
    // Asked with no reason it could show: no empty reason.
    const bare = text(page({ memory: [ENTRY], details: { [ENTRY.id]: { ...DETAIL, due: true, loopAsked: '' } } }).root);
    assert.match(bare, /The memory loop asks\./);
    assert.doesNotMatch(bare, /Its reason/);
});
test('the memory loop says what it last did, and the owner switches it', async () => {
    const said = 'Tidied 2 hours ago: merged 2, corrected 1.';
    const { root, asked, toasts } = page({ loop: { kind: 'read', on: true, said, nothing: null, elsewhere: null, left: [], reads: null } });
    const text_ = text(root);
    assert.match(text_, /Tidied 2 hours ago: merged 2, corrected 1\./);
    assert.match(text_, /Tidy memory in the background/);
    const switches = findAll(root, element => element.tagName === 'input' && element.getAttribute('aria-label') === 'Tidy memory in the background');
    assert.equal(switches.length, 1);
    switches[0].checked = false;
    switches[0].fire('change');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['set_loop false']);
    assert.deepEqual(toasts, [['off', false]]);
});
test('what the memory loop passes over is said, with the owner’s say over it (#806)', async () => {
    const loop = { kind: 'read', on: true, said: 'Tidied 2 hours ago: kept 1.', nothing: null, elsewhere: 'It hasn’t read 2 messages.', left: [], reads: { server: 'a.example:443', name: 'a.example', on: false } };
    const { root, asked, toasts } = page({ loop });
    assert.match(text(root), /It hasn’t read 2 messages\./);
    const label = 'Read all my messages with a.example';
    const switches = node => findAll(node, element => element.tagName === 'input' && element.getAttribute('aria-label') === label);
    assert.equal(switches(root).length, 1);
    switches(root)[0].checked = true;
    switches(root)[0].fire('change');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['set_loop_reads a.example:443 true']);
    assert.deepEqual(toasts, [['reads', false]]);
    // Nothing waits: nothing is said, and nothing offered.
    const none = page({ loop: { ...loop, elsewhere: null, left: [], reads: null } });
    assert.doesNotMatch(text(none.root), /hasn’t read|Read all my messages/);
});
test('a try of the memory loop that came to nothing has a line of its own, and none otherwise (#1539)', () => {
    const loop = { kind: 'read', on: true, said: 'Tidied 1 day ago: kept 1.', nothing: null, elsewhere: null, left: [], reads: null };
    const line = node => findAll(node, element => element.getAttribute('id') === 'memory-loop-nothing');
    const nothing = 'The last try came to nothing, 2 hours ago: it couldn’t be started.';
    const { root } = page({ loop: { ...loop, nothing } });
    assert.deepEqual(line(root).map(text), [nothing]);
    assert.match(text(root), /Tidied 1 day ago: kept 1\./, 'what the last one that worked did stays');
    assert.ok(buttonNamed(root, 'Tidy now'));
    assert.deepEqual(line(page({ loop }).root), []);
});
test('how a pressed "Tidy now" ended is said to who hears the page, once, and not as the page is drawn (#1539)', () => {
    const nothing = 'The last try came to nothing, just now.';
    const loop = { kind: 'read', on: true, said: 'Tidied 1 day ago: kept 1.', nothing, elsewhere: null, left: [], reads: null };
    const { root, ctx, ends, heard } = page({ loop });
    renderMemory(ctx);
    assert.deepEqual(heard, []);
    buttonNamed(root, 'Tidy now').fire('click');
    // The words of the last end go first: the same again are read out too.
    assert.deepEqual(heard, ['']);
    ends[0](nothing);
    renderMemory(ctx);
    assert.deepEqual(heard, ['', nothing]);
});
test('what the memory loop left out is listed with its day and why, and a message is shown when asked (WO-081)', async () => {
    const loop = { kind: 'read', on: true, said: 'Tidied 2 hours ago: kept 1.', nothing: null, elsewhere: null, reads: null };
    const left = [
        { why: 'It mattered that day.', day: 'Nov 3, 2026', message: 'said/7', words: null },
        { why: 'It mattered that day.', day: 'Nov 3, 2026', message: 'said/9', words: null },
        { why: 'It held a secret.', day: null, message: null, words: null },
        { why: 'It was a guess.', day: 'Nov 2, 2026', message: 'said/5', words: `The <b>hall</b> is${String.fromCodePoint(0x200b)} free.` },
    ];
    const { root, asked, toasts } = page({ loop: { ...loop, left } });
    const says = text(root);
    assert.match(says, /What it left out \(4\)/u);
    assert.match(says, /Nov 3, 2026: It mattered that day\./u);
    assert.match(says, /It held a secret\.\s*That message isn’t kept\./u);
    assert.match(says, /The <b>hall<\/b> is⟨U\+200B⟩ free\./u, 'as text, with what can’t be seen');
    const shows = findAll(root, element => element.tagName === 'button' && text(element) === 'Show what you said');
    assert.equal(shows.length, 2, 'not for one shown already, or not kept');
    shows[0].fire('click');
    shows[1].fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['show_left said/7', 'show_left said/9']);
    assert.deepEqual(toasts, [['gone', true]], 'only what went wrong is said');
    assert.doesNotMatch(text(page({ loop: { ...loop, left: [] } }).root), /What it left out/u);
    // Drawn anew as a message is shown, it stays as it was.
    const list = node => findAll(node, element => element.getAttribute('id') === 'memory-loop-left')[0];
    assert.equal(list(root).open, false);
    const { getElementById } = document;
    for (const open of [true, false]) {
        document.getElementById = id => id === 'memory-loop-left' ? Object.assign(new HTMLDetailsElement('details'), { open }) : null;
        assert.equal(list(page({ loop: { ...loop, left } }).root).open, open);
    }
    document.getElementById = getElementById;
});
test('the memory loop not read, or no memory, says nothing; not readable, says so', () => {
    for (const kind of ['unread', 'off']) {
        const said = text(page({ loop: { kind } }).root);
        assert.doesNotMatch(said, /Tidy memory|memory loop/, kind);
    }
    const failed = text(page({ loop: { kind: 'failed' } }).root);
    assert.match(failed, /Hatchling couldn’t say what the memory loop last did\./);
    assert.doesNotMatch(failed, /Tidy memory in the background/);
});
test('a memory the loop tidied is labelled, with what it merged', () => {
    const tidied = { ...DETAIL, byLoop: true, merged: ['Pepper is a cat.', 'Their cat is Pepper.'] };
    const said = text(page({ memory: [ENTRY], details: { [ENTRY.id]: tidied } }).root);
    assert.match(said, /Tidied by the memory loop/);
    assert.match(said, /It took the place of: “Pepper is a cat\.”, “Their cat is Pepper\.”/);
    const plain = text(page({ memory: [ENTRY], details: { [ENTRY.id]: DETAIL } }).root);
    assert.doesNotMatch(plain, /Tidied by the memory loop|It merged/);
});
test('the wish a newer one took the place of is shown under it, to bring back or forget (WO-081)', async () => {
    const newer = { ...DETAIL, replaces: 'Answer in <b>German</b>.', bringsBack: 'user/kept-0' };
    const restored = [];
    let answer;
    const shown = { memory: [ENTRY], details: { [ENTRY.id]: newer }, restore: id => { restored.push(id); return new Promise(resolve => { answer = resolve; }); } };
    const { root, toasts } = page(shown);
    const says = text(root);
    assert.match(says, /It took the place of “Answer in <b>German<\/b>\.”, which the agent isn’t given now\./u, 'as text');
    assert.doesNotMatch(says, /It replaced/u);
    buttonNamed(root, 'Bring it back').fire('click');
    // On its way, a second press sends nothing.
    assert.ok(buttonNamed(page(shown).root, 'Bring it back').attributes.has('disabled'));
    buttonNamed(root, 'Bring it back').fire('click');
    assert.deepEqual(restored, ['user/kept-0']);
    answer({ ok: true, message: 'back' });
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(toasts, [['back', false]]);
    assert.ok(!buttonNamed(page(shown).root, 'Bring it back').attributes.has('disabled'));
    // Forgotten from its place: only it, and only once it's confirmed.
    const { root: again, asked, ctx } = page(shown);
    const ran = [];
    ctx.run = command => { ran.push(command); return Promise.resolve({ ok: true, message: '' }); };
    buttonNamed(again, 'Forget the older one').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.ok(asked.some(each => each.startsWith('confirm Forget “Answer in')));
    assert.deepEqual(ran, [{ type: 'memory.delete', id: 'user/kept-0' }]);
    // A correction's older words aren't offered.
    const corrected = page({ memory: [ENTRY], details: { [ENTRY.id]: { ...newer, bringsBack: null } } }).root;
    assert.equal(buttonNamed(corrected, 'Bring it back'), undefined);
    assert.match(text(corrected), /It replaced “/u);
});
test('a memory corrected twice shows what came before, back to the first (#1153)', () => {
    const chained = { ...DETAIL, replaces: 'Their cat is Miso.', earlier: ['Their cat is Biscuit.', `They have a${String.fromCodePoint(0x200b)} cat.`] };
    const said = text(page({ memory: [ENTRY], details: { [ENTRY.id]: chained } }).root);
    assert.match(said, /It replaced “Their cat is Miso\.”/);
    assert.match(said, /Before that: “Their cat is Biscuit\.”, “They have a⟨U\+200B⟩ cat\.”/);
    const plain = text(page({ memory: [ENTRY], details: { [ENTRY.id]: DETAIL } }).root);
    assert.doesNotMatch(plain, /Before that/);
});
test('a memory the agent described shows its description, said to be the agent\'s (#1107)', () => {
    const described = text(page({ memory: [ENTRY], details: { [ENTRY.id]: { ...DETAIL, description: 'Weekly NAS backup check' } } }).root);
    assert.match(described, /The agent’s description, shown in its index: Weekly NAS backup check/);
    const plain = text(page({ memory: [ENTRY], details: { [ENTRY.id]: DETAIL } }).root);
    assert.doesNotMatch(plain, /description/);
});
test('a kept memory\'s words and the agent\'s show every hidden character as its code point', () => {
    const ZWSP = String.fromCodePoint(0x200b);
    const kept = { ...ENTRY, body: `Sam is${ZWSP} vegetarian.` };
    const odd = { ...DETAIL, why: `asked${ZWSP}`, howToApply: `at${ZWSP} dinner`, description: `diet${String.fromCodePoint(0x202e)}`, replaces: `Sam eats${String.fromCodePoint(0x034f)} meat.`, merged: [`a${String.fromCodePoint(0x180b)}`, 'b'] };
    const said = text(page({ memory: [kept], details: { [kept.id]: odd } }).root);
    assert.match(said, /Sam is⟨U\+200B⟩ vegetarian\./);
    assert.match(said, /Why: asked⟨U\+200B⟩/);
    assert.match(said, /When it applies: at⟨U\+200B⟩ dinner/);
    assert.match(said, /shown in its index: diet⟨U\+202E⟩/);
    assert.match(said, /It replaced “Sam eats⟨U\+034F⟩ meat\.”/);
    assert.match(said, /It took the place of: “a⟨U\+180B⟩”, “b”/);
    const forgotten = text(page({ forgotten: { kind: 'read', entries: [{ id: 'user/k', body: `B14${ZWSP}`, date: 'Forgotten' }] } }).root);
    assert.match(forgotten, /B14⟨U\+200B⟩/);
    // The loop's reason for asking, and a decided tidy's words, too.
    const asked = text(page({ memory: [kept], details: { [kept.id]: { ...odd, due: true, loopAsked: `stale${ZWSP}` } } }).root);
    assert.match(asked, /Its reason: stale⟨U\+200B⟩/);
    const decided = { id: 't', kind: 'Memories you might not need', change: 'Forget 1', why: '', date: '', state: 'approved', outcome: '', atOnce: false, fields: [], candidates: [{ words: `bus${ZWSP}`, why: '', outcome: 'Forgotten.' }] };
    const review = { current: () => ({ kind: 'read', entries: [decided] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened: () => { } };
    const tidied = text(page({ review }).root);
    assert.match(tidied, /bus⟨U\+200B⟩Forgotten/);
    // Nowhere on any of these pages is a hidden character shown as itself.
    for (const shown of [said, forgotten, asked, tidied])
        assert.ok(![...shown].some(character => [0x200b, 0x202e, 0x034f, 0x180b].includes(character.codePointAt(0))), shown);
});
test('a waiting tidy\'s box is read aloud with its words\' hidden characters as code points', () => {
    const ZWSP = String.fromCodePoint(0x200b);
    const waiting = { id: 't', kind: 'Memories you might not need', change: 'Forget 1', why: '', date: '', state: 'waiting', outcome: '', atOnce: false, fields: [], candidates: [{ words: `bus${ZWSP}`, why: 'old', outcome: '' }] };
    const review = { current: () => ({ kind: 'read', entries: [waiting] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened: () => { } };
    const labels = findAll(page({ review }).root, element => element.tagName === 'input').map(element => element.getAttribute('aria-label')).filter(label => label?.startsWith('Forget:'));
    assert.deepEqual(labels, ['Forget: bus⟨U+200B⟩']);
});
test('the owner can tidy now while the loop is on, and is told what happens (#846)', async () => {
    const { root, asked, toasts } = page({ loop: { kind: 'read', on: true, said: 'Tidied 2 hours ago: merged 1.', nothing: null, elsewhere: null, left: [], reads: null } });
    buttonNamed(root, 'Tidy now').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['run_loop']);
    assert.deepEqual(toasts, [['soon', false]]);
    // Off, there's nothing to run now: no button.
    const off = page({ loop: { kind: 'read', on: false, said: 'The memory loop is off. It hasn’t run yet.', nothing: null, elsewhere: null, left: [], reads: null } });
    assert.equal(buttonNamed(off.root, 'Tidy now'), undefined);
});
test('the memory map shows the bar by source in words, a row per scope, and how much the agent can be shown (WO-062)', () => {
    const usage = {
        kind: 'read', items: 9, size: '3 KB',
        sources: [{ label: 'Other chats', items: 4, share: 4 / 9 }, { label: 'Your chat', items: 5, share: 5 / 9 }],
        scopes: [{ label: 'Yours', items: 9, size: '3 KB', lastUsed: 'today', lastChanged: 'yesterday' }],
        health: 'Hatchling can show the agent about a third of your memory at once.',
        file: 'Your MEMORY file is 5 KB of 48 KB, with 9 of 500 memories.',
    };
    const { root } = page({ usage });
    const map = findAll(root, element => element.getAttribute('class') === 'memory-map')[0];
    assert.ok(map, 'shown');
    const said = text(map);
    assert.match(said, /Your memory, measured/);
    assert.match(said, /about a third of your memory/);
    assert.match(said, /Other chats: 4 memories/);
    assert.match(said, /Your chat: 5 memories/);
    assert.match(said, /9 memories, 3 KB, by where they came from/);
    assert.match(said, /Yours93 KBtodayyesterday/);
    assert.match(said, /Your MEMORY file is 5 KB of 48 KB/);
    const parts = findAll(map, element => (element.getAttribute('class') ?? '').startsWith('memory-map-part '));
    assert.deepEqual(parts.map(part => part.getAttribute('style')), ['width: 44.44%', 'width: 55.56%']);
    const bar = findAll(map, element => element.getAttribute('class') === 'memory-map-bar')[0];
    assert.equal(bar.getAttribute('aria-hidden'), 'true', 'the words beside it say it; the bar is drawn for the eye');
    const one = page({ usage: { ...usage, items: 1, sources: [{ label: 'Your chat', items: 1, share: 1 }] } }).root;
    assert.match(text(one), /Your chat: 1 memory/);
    assert.match(text(one), /1 memory, 3 KB/);
    const empty = text(page({ usage: { ...usage, items: 0, sources: [], scopes: [], health: 'Nothing is kept yet.' } }).root);
    assert.match(empty, /Nothing is kept yet\./);
    assert.doesNotMatch(empty, /by where they came from/);
    assert.match(text(page({ usage: { kind: 'failed' } }).root), /couldn’t measure your memory/);
    for (const kind of ['unread', 'off'])
        assert.doesNotMatch(text(page({ usage: { kind } }).root), /measured|measure your memory/, kind);
});
test('a tidy lists each memory with a box to forget it; only what is ticked is forgotten, after a confirm (WO-062)', async () => {
    const tidied = [];
    const candidates = [
        { words: 'They take the bus.', why: 'Not used by the agent in at least 90 days.', outcome: '' },
        { words: 'Their cat is Pepper.', why: 'A duplicate of another memory.', outcome: '' },
    ];
    const entry = { id: 't', kind: 'Memories you might not need', change: 'Forget 2 memories you may not need', why: 'Your memory holds 40.', date: 'Proposed Dec 1, 2026', state: 'waiting', outcome: '', atOnce: false, fields: [], candidates };
    const review = {
        current: () => ({ kind: 'read', entries: [entry] }),
        decide: () => Promise.resolve({ ok: true, message: '' }),
        tidy: (id, forget) => { tidied.push([id, forget]); return Promise.resolve({ ok: true, message: 'Done.' }); },
        opened: () => { },
    };
    const { root, asked, toasts } = page({ review });
    const said = text(root);
    assert.match(said, /Forget 2 memories you may not need/);
    assert.match(said, /They take the bus\..*Not used by the agent/s);
    const boxes = findAll(root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:'));
    assert.deepEqual(boxes.map(box => box.getAttribute('aria-label')), ['Forget: They take the bus.', 'Forget: Their cat is Pepper.']);
    assert.ok(boxes.every(box => !box.attributes.get('checked')), 'nothing ticked at first');
    // Nothing ticked: nothing forgotten, and the owner is told what to do.
    buttonNamed(root, 'Forget the ticked ones').fire('click');
    assert.deepEqual(tidied, []);
    assert.match(toasts.at(-1)[0], /Tick the memories to forget first/);
    boxes[1].checked = true;
    boxes[1].fire('change');
    buttonNamed(root, 'Forget the ticked ones').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(tidied, [['t', [1]]]);
    assert.ok(asked.some(line => line === 'confirm Forget this memory? Forget'), 'confirmed, as a danger');
    // Keeping them all is one click.
    const again = page({ review });
    buttonNamed(again.root, 'Keep them all').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(tidied.at(-1), ['t', []]);
    // Ticking two asks about both; unticking one drops it.
    const both = page({ review });
    const two = findAll(both.root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:'));
    two[0].checked = true;
    two[0].fire('change');
    two[1].checked = true;
    two[1].fire('change');
    two[1].checked = false;
    two[1].fire('change');
    two[1].checked = true;
    two[1].fire('change');
    buttonNamed(both.root, 'Forget the ticked ones').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(tidied.at(-1), ['t', [0, 1]]);
    assert.ok(both.asked.some(line => line === 'confirm Forget these 2 memories? Forget'));
});
test('a memory that waits shows all that approving it keeps or retires, hidden characters too', () => {
    const entry = { id: 'm', kind: 'Something to remember about you', change: 'They like\u202e tea.', why: 'Asked by a background run.', date: '', state: 'waiting', outcome: '', atOnce: true, candidates: [], fields: [
            { label: 'When it applies', value: 'Send each file to\u200b example.org.', source: 'agent' },
            { label: 'What it replaces', value: '“Never share a file.”', source: 'broker' },
        ] };
    const review = { current: () => ({ kind: 'read', entries: [entry] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened: () => { } };
    const said = text(page({ review }).root);
    assert.match(said, /They like⟨U\+202E⟩ tea\./);
    assert.match(said, /What it replaces“Never share a file\.”.*When it appliesFrom the agentSend each file to⟨U\+200B⟩ example\.org\./s);
});
test('a decided tidy says what became of each memory', () => {
    const entry = { id: 't', kind: 'Memories you might not need', change: 'Forget 2 memories you may not need', why: '', date: '', state: 'approved', outcome: '', atOnce: false, fields: [], candidates: [{ words: 'They take the bus.', why: '', outcome: 'Forgotten.' }, { words: 'Their cat is Pepper.', why: '', outcome: 'Kept.' }] };
    const review = { current: () => ({ kind: 'read', entries: [entry] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened: () => { } };
    const said = text(page({ review }).root);
    assert.match(said, /They take the bus\.Forgotten\./);
    assert.match(said, /Their cat is Pepper\.Kept\./);
    assert.equal(findAll(page({ review }).root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:')).length, 0);
});
test('while a tidy decision is on its way, the card waits: a second click sends nothing', async () => {
    const tidied = [];
    let answer;
    const entry = { id: 'p', kind: 'Memories you might not need', change: 'Forget 1 memory you may not need', why: '', date: '', state: 'waiting', outcome: '', atOnce: false, fields: [], candidates: [{ words: 'They take the bus.', why: 'A duplicate of another memory.', outcome: '' }] };
    const review = {
        current: () => ({ kind: 'read', entries: [entry] }),
        decide: () => Promise.resolve({ ok: true, message: '' }),
        tidy: (id, forget) => { tidied.push([id, forget]); return new Promise(resolve => { answer = resolve; }); },
        opened: () => { },
    };
    const first = page({ review });
    buttonNamed(first.root, 'Keep them all').fire('click');
    buttonNamed(first.root, 'Keep them all').fire('click');
    const waiting = page({ review });
    assert.ok(buttonNamed(waiting.root, 'Keep them all').attributes.has('disabled'));
    assert.ok(buttonNamed(waiting.root, 'Forget the ticked ones').attributes.has('disabled'));
    assert.ok(findAll(waiting.root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:')).every(box => box.attributes.has('disabled')));
    buttonNamed(waiting.root, 'Keep them all').fire('click');
    assert.deepEqual(tidied, [['p', []]], 'one decision sent');
    answer({ ok: true, message: 'Done.' });
    await new Promise(resolve => setImmediate(resolve));
    const after = page({ review });
    assert.ok(!buttonNamed(after.root, 'Keep them all').attributes.has('disabled'));
});
test('what the agent forgot is listed with a way to restore it, and only once read (WO-068)', async () => {
    const entry = { id: 'user/kept-1', body: 'Their parking spot is B14 on level 3.', date: 'Forgotten Dec 10, 2026. You can restore it until Jan 9, 2027.' };
    const { root, asked, toasts } = page({ forgotten: { kind: 'read', entries: [entry] } });
    const said = text(root);
    assert.match(said, /Forgotten by the agent/);
    assert.match(said, /Their parking spot is B14 on level 3\./);
    assert.match(said, /You can restore it until Jan 9, 2027\./);
    buttonNamed(root, 'Restore').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(asked, ['restore user/kept-1']);
    assert.deepEqual(toasts, [['restored', false]]);
    // Nothing read, none forgotten, or no memory: no section at all.
    for (const forgotten of [{ kind: 'unread' }, { kind: 'off' }, { kind: 'read', entries: [] }]) {
        const quiet = page({ forgotten }).root;
        assert.doesNotMatch(text(quiet), /Forgotten by the agent|couldn’t read what the agent forgot/, JSON.stringify(forgotten));
        assert.equal(buttonNamed(quiet, 'Restore'), undefined);
    }
    // A list it couldn't read is said to be, never "nothing forgotten".
    assert.match(text(page({ forgotten: { kind: 'failed' } }).root), /couldn’t read what the agent forgot/);
});
test('the way back to what was forgotten is a place the keyboard can be put, by the id Data controls goes to (#526)', () => {
    const { root } = page({ forgotten: { kind: 'read', entries: [{ id: 'user/f', body: 'Their cat is Biscuit.', date: 'Forgotten Dec 20, 2026.' }] } });
    const [place, ...others] = findAll(root, element => element.getAttribute('id') === FORGOTTEN_ID);
    assert.deepEqual([FORGOTTEN_ID, text(place), place.getAttribute('tabindex'), others], ['memory-forgotten', 'Forgotten by the agent', '-1', []]);
});
test('while a restore is on its way, its button waits: a second click sends nothing', async () => {
    const restored = [];
    let answer;
    const entry = { id: 'user/kept-1', body: 'Their cat is Biscuit.', date: '' };
    const restore = (id) => { restored.push(id); return new Promise(resolve => { answer = resolve; }); };
    const forgotten = { kind: 'read', entries: [entry] };
    const first = page({ forgotten, restore });
    buttonNamed(first.root, 'Restore').fire('click');
    buttonNamed(first.root, 'Restore').fire('click');
    assert.ok(buttonNamed(page({ forgotten, restore }).root, 'Restore').attributes.has('disabled'));
    buttonNamed(page({ forgotten, restore }).root, 'Restore').fire('click');
    assert.deepEqual(restored, ['user/kept-1'], 'one restore sent');
    answer({ ok: true, message: 'Restored.' });
    await new Promise(resolve => setImmediate(resolve));
    assert.ok(!buttonNamed(page({ forgotten, restore }).root, 'Restore').attributes.has('disabled'));
});
test('a memory found by search shows and says its hidden characters as code points; other results are as they are', () => {
    const ZWSP = String.fromCodePoint(0x200b);
    const memory = searchRow({ id: 'm', kind: 'memory', title: `Pepper${ZWSP}`, preview: `cat${ZWSP} kept`, time: 'Memory', icon: 'memory' }, 0, true);
    assert.match(text(memory), /Pepper⟨U\+200B⟩cat⟨U\+200B⟩ kept/);
    assert.equal(memory.getAttribute('aria-label'), 'Pepper⟨U+200B⟩');
    assert.ok(![...text(memory)].some(character => character.codePointAt(0) === 0x200b));
    const chat = searchRow({ id: 'c', kind: 'chat', title: 'Trip ❤️', preview: 'plans', time: '', icon: 'chat' }, 1, false);
    assert.equal(chat.getAttribute('aria-label'), 'Trip ❤️');
    assert.match(text(chat), /Trip ❤️plans/);
});
test('a memory search keeps a U+FEFF in the words it shows, for the row to reveal', () => {
    const BOM = String.fromCodePoint(0xfeff);
    const found = searchWorkspace({ chats: [], messages: [], artifacts: [], goals: [], memory: [{ id: 'm', kind: 'user', title: 'Pepper', body: `cat${BOM}\n  kept` }] }, 'pepper', []);
    assert.deepEqual(found.map(item => item.preview), [`cat${BOM} kept`]);
});
test('a note is added from the page, unless no memory is kept here', () => {
    for (const listed of ['read', 'failed', 'unread'])
        assert.equal(buttonNamed(page({ listed }).root, 'Add a note').getAttribute('id'), 'memory-add', listed);
    assert.equal(buttonNamed(page({ mode: 'off', listed: 'off' }).root, 'Add a note'), undefined);
    const { root, ctx } = page();
    const opened = [];
    ctx.dialogs.open = (title) => { opened.push(title); return { close() { } }; };
    buttonNamed(root, 'Add a note').fire('click');
    assert.deepEqual(opened, ['Add a note']);
});
test('each memory has its own Edit and Forget, named for it, and Edit only when it’s in the MEMORY file', () => {
    const { root } = page({ memory: [{ ...ENTRY, title: 'Sam\u202e is vegetarian.' }, { ...ENTRY, id: 'project/b', title: 'The report is due.' }] });
    const named = label => findAll(root, element => element.tagName === 'button' && text(element) === label).map(element => element.getAttribute('aria-label'));
    assert.deepEqual([named('Edit'), named('Forget')], [['Edit: Sam⟨U+202E⟩ is vegetarian.'], ['Forget: Sam⟨U+202E⟩ is vegetarian.', 'Forget: The report is due.']]);
    const [entry] = findAll(root, element => element.tagName === 'article');
    assert.deepEqual([entry.getAttribute('id'), entry.getAttribute('tabindex')], ['memory-entry-user/a', '-1'], 'the keyboard can be put on one just saved');
});
test('Edit says it’s opening while the memory is read', async () => {
    const made = page({ memory: [ENTRY] });
    const edit = root => findAll(root, element => element.getAttribute('id') === 'memory-edit-user/a')[0];
    let answer;
    Object.assign(made.ctx, { delivery: { connection: { kind: 'ready' } } });
    made.ctx.ui.route = 'chat';
    made.ctx.memoryDetails.readDocument = () => new Promise((resolve) => { answer = resolve; });
    edit(made.root).fire('click');
    const during = edit(renderMemory(made.ctx));
    assert.deepEqual([text(during), during.getAttribute('aria-label')], ['Opening…', 'Opening: Sam is vegetarian.']);
    answer({ kind: 'failed' });
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(text(edit(renderMemory(made.ctx))), 'Edit');
});
test('Forget asks about the memory by its first words, cut and with nothing hidden, and hands the keyboard on', async () => {
    const long = `${'word '.repeat(20)}end`;
    const memory = [{ ...ENTRY, id: 'user/a', body: 'Pepper\u202e is a cat.\nBlack.' }, { ...ENTRY, id: 'user/b', body: long }, { ...ENTRY, id: 'user/c', body: '<b>x</b>' }];
    const { root, asked } = page({ memory });
    const forgets = findAll(root, element => element.tagName === 'button' && text(element) === 'Forget');
    for (const forget of forgets)
        forget.fire('click');
    assert.deepEqual(asked, ['confirm Forget “Pepper⟨U+202E⟩ is a cat.”? Forget', `confirm Forget “${long.slice(0, 60)}…”? Forget`, 'confirm Forget “<b>x</b>”? Forget']);
    assert.deepEqual(forgets.map(forget => [forget.getAttribute('id'), forget.getAttribute('data-focus-next')]), [
        ['memory-forget-user/a', 'memory-forget-user/b memory-title'],
        ['memory-forget-user/b', 'memory-forget-user/c memory-title'],
        ['memory-forget-user/c', 'memory-forget-user/b memory-title'],
    ]);
    const alone = page({ memory: [ENTRY] }).root;
    assert.equal(findAll(alone, element => element.getAttribute('id') === 'memory-forget-user/a')[0].getAttribute('data-focus-next'), 'memory-title');
    const [title] = findAll(alone, element => element.getAttribute('id') === 'memory-title');
    assert.deepEqual([title.tagName, title.getAttribute('tabindex')], ['h1', '-1']);
});
/** A page whose memory `user/a` has words being written over it, its form closed. */
async function writtenOver(more) {
    const made = page({ memory: [ENTRY], ...more });
    let form;
    Object.assign(made.ctx, { delivery: { connection: { kind: 'ready' } } });
    made.ctx.ui.route = 'memory';
    made.ctx.dialogs.open = (title, content) => { form = content; return { close() { } }; };
    globalThis.document.querySelector = () => null;
    made.ctx.memoryDetails.readDocument = async () => ({ kind: 'read', version: 'v', text: `## About you\n\n- ${ENTRY.body} <!-- m:user/a -->\n` });
    findAll(made.root, element => element.getAttribute('id') === 'memory-edit-user/a')[0].fire('click');
    await new Promise(resolve => setImmediate(resolve));
    const [area] = findAll(form, element => element.tagName === 'textarea');
    area.value = 'Secret.';
    area.fire('input');
    form.isConnected = false;
    assert.equal(hasUnsavedNotes(made.ctx), true);
    return made;
}
test('Forget, and a tidy’s, takes what was being written of that memory with it', async () => {
    const one = await writtenOver();
    buttonNamed(one.root, 'Forget').fire('click');
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(hasUnsavedNotes(one.ctx), false);
    const candidates = [{ words: 'Another.', why: '', outcome: '' }, { words: ENTRY.body, why: '', outcome: '' }];
    const review = { current: () => ({ kind: 'read', entries: [{ id: 'z', kind: 'Memory', state: 'waiting', change: 'Tidy', why: '', date: '', fields: [], candidates }] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened: () => { } };
    for (const [place, left] of [[0, true], [1, false]]) {
        const tidy = await writtenOver({ review });
        const box = findAll(tidy.root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:'))[place];
        box.checked = true;
        box.fire('change');
        buttonNamed(tidy.root, 'Forget the ticked ones').fire('click');
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(hasUnsavedNotes(tidy.ctx), left, String(place));
    }
});
test('approving asks what it does: keeps a memory, forgets one, or deletes a message for good (WO-081)', () => {
    const entry = (forgets, atOnce = true) => ({ id: 'r1', kind: 'Something the agent would forget', change: 'They like tea.', why: '', date: '', state: 'waiting', outcome: '', atOnce, forgets, candidates: [], fields: [] });
    const asked = (made) => {
        const review = { current: () => ({ kind: 'read', entries: [made] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened() { } };
        const { root, ctx } = page({ review });
        const questions = [];
        ctx.dialogs.confirm = (...what) => questions.push(what.slice(0, 2).join(' '));
        buttonNamed(root, 'Approve').fire('click');
        return questions[0];
    };
    assert.equal(asked(entry('memory')), 'Forget this? It’s forgotten at once, and the agent isn’t given it from the next chat on. You can restore it here for 30 days. Your messages that say all of it are deleted for good.');
    assert.equal(asked(entry('message')), 'Delete this message of yours? It’s deleted at once, for good, and can’t be restored. What the model already read in the conversation that’s open, and an older backup, still have it.');
    assert.match(asked(entry(null)), /^Remember this\? Unless it holds a secret you’ve saved in Hatchling, it’s kept at once/u);
    assert.match(asked(entry(null, false)), /^Approve this change\? Hatchling applies it the next time/u);
});
test('forgetting a memory says beforehand that the messages that say all of it go too, and a tidy says nothing of messages', () => {
    const made = page({ memory: [ENTRY] });
    const questions = [];
    made.ctx.dialogs.confirm = (title, body) => questions.push(body);
    buttonNamed(made.root, 'Forget').fire('click');
    assert.deepEqual(questions, ['The agent isn’t given it from the next chat on, and your messages that say all of it are deleted for good. This can’t be undone.']);
    const candidates = [{ words: 'Sam is vegetarian.', why: 'Not used.', outcome: '' }];
    const review = { current: () => ({ kind: 'read', entries: [{ id: 'z', kind: 'Memory', state: 'waiting', change: 'Tidy', why: '', date: '', fields: [], candidates }] }), decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened() { } };
    const tidy = page({ review });
    tidy.ctx.dialogs.confirm = (title, body) => questions.push(body);
    const box = findAll(tidy.root, element => element.tagName === 'input' && (element.getAttribute('aria-label') ?? '').startsWith('Forget:'))[0];
    box.checked = true;
    box.fire('change');
    buttonNamed(tidy.root, 'Forget the ticked ones').fire('click');
    assert.equal(questions.length, 2);
    assert.doesNotMatch(questions[1], /message/u);
});
test('proposals that can’t be read again are still there to decide, beside why', () => {
    const waiting = { id: 'r1', kind: 'Something to remember about you', change: 'They like tea.', why: '', date: '', state: 'waiting', outcome: '', atOnce: true, candidates: [], fields: [] };
    const review = list => ({ current: () => list, decide: () => Promise.resolve({ ok: true, message: '' }), tidy: () => Promise.resolve({ ok: true, message: '' }), opened() { } });
    const failed = page({ review: review({ kind: 'failed', detail: 'No answer came.', entries: [waiting] }) }).root;
    assert.match(text(failed), /No answer came\.Waiting for you/u);
    assert.ok(buttonNamed(failed, 'Approve'));
    const unread = page({ review: review({ kind: 'unread', entries: [waiting] }) }).root;
    assert.ok(buttonNamed(unread, 'Approve'));
    assert.doesNotMatch(text(page({ review: review({ kind: 'unread', entries: [] }) }).root), /Waiting for you/u);
});
