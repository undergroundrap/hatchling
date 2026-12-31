// What a separate chat may use of the others (#1494), in the dialog where a
// chat's memory is chosen: what can be ticked and what it gives, what a change
// does, what's said of one that was kept, refused or lost, and a list that
// changes meanwhile. Over a minimal DOM; the browser tests press it for real.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    parentElement = null;
    append(...nodes) {
        for (const node of nodes) {
            this.childNodes.push(node);
            node.parentElement = this;
        }
    }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
/** Whether `node` is what one part of a selector asks for. */
const fits = (node, part) => [...part.matchAll(/\[([\w-]+)(?:=([\w-]+))?\]|#([\w-]+)|\.([\w-]+)|:(\w+)|^(\w+)/gu)].every(([, name, value, id, kind, state, tag]) => name !== undefined ? node.getAttribute(name) !== null && (value === undefined || node.getAttribute(name) === value) : id !== undefined ? node.id === id : kind !== undefined ? (node.getAttribute('class') ?? '').split(' ').includes(kind) : state !== undefined ? state === 'enabled' ? !node.disabled : node[state] : node.tagName === tag);
class FakeElement extends FakeNode {
    attributes = new Map();
    handlers = new Map();
    isLong = false;
    classList = { toggle: (name, isOn) => { assert.equal(name, 'is-long'); this.isLong = isOn; } };
    checked = false;
    disabled = false;
    hidden = false;
    seen = 0;
    constructor(tag) { super(); this.tagName = tag; }
    get id() { return this.getAttribute('id') ?? ''; }
    get value() { return this.getAttribute('value') ?? ''; }
    get textContent() { return words(this); }
    set textContent(said) { this.replaceChildren(new FakeText(said)); }
    get isConnected() { return page.contains(this); }
    setAttribute(name, value) {
        this.attributes.set(name, value);
        if (name === 'checked' || name === 'disabled')
            this[name] = true;
    }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    toggleAttribute(name, isOn) { this[name] = isOn; }
    addEventListener(name, run) { this.handlers.set(name, run); }
    contains(node) { return node === this || (node?.parentElement ?? null) !== null && this.contains(node.parentElement); }
    querySelectorAll(selector) {
        const [last, parent] = selector.split(' > ').reverse();
        return this.childNodes.filter(node => node instanceof FakeElement).flatMap(node => [...(fits(node, last) && (parent === undefined || fits(this, parent)) ? [node] : []), ...node.querySelectorAll(selector)]);
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
    replaceChildren(...nodes) {
        // What had the keyboard and goes lets go of it.
        if (this !== document.activeElement && this.contains(document.activeElement))
            document.activeElement = document.body;
        this.childNodes = [];
        this.append(...nodes);
    }
    focus() { document.activeElement = this; }
    scrollIntoView() { this.seen++; }
}
const page = new FakeElement('body');
Object.assign(globalThis, { Node: FakeNode, HTMLElement: FakeElement, CSS: { escape: text => text }, document: { createElement: tag => new FakeElement(tag), createTextNode: data => new FakeText(data), activeElement: page, body: page } });
const words = node => node instanceof FakeText ? node.data : node.childNodes.map(words).join('');
const { chatMemory, separateMark, sharingChoice } = await import('../../dist/app/features/chat/chat-memory.js');
const { inWords } = await import('../../dist/app/session/side-chats.js');
const flush = () => new Promise(resolve => setImmediate(resolve));
/** An app whose chats a test changes, with the dialog of one of them open; `keeps` answers a change. */
function open(id, chats, { keeps, turn = 'idle', own } = {}) {
    page.replaceChildren();
    document.activeElement = page;
    const title = of => chats.find(chat => chat.id === of)?.title;
    const asked = [], heard = new Set(), unsure = new Set();
    const port = {
        sharing: of => chats.find(chat => chat.id === of)?.memory ?? null,
        uses: of => chats.find(chat => chat.id === of)?.uses ?? [],
        usedBy: of => chats.filter(chat => chat.uses?.includes(of)).map(chat => chat.id),
        usedOthers: of => chats.find(chat => chat.id === of)?.used === true,
        called: of => of === 'shared' ? 'your shared chats' : of === 'main' ? 'the main chat' : `“${title(of)}”`,
        turn: () => turn,
        isUnsure: of => unsure.has(of),
        share: (...what) => { asked.push(what); return Promise.resolve(keeps(...what)); },
    };
    const ref = { element: new FakeElement('dialog'), closed: false, close() { this.closed = true; page.replaceChildren(); this.element.handlers.get('close')?.(); } };
    const reads = [];
    const ctx = {
        memoryDetails: { ofChat: of => { reads.push(of); return own === undefined ? new Promise(() => undefined) : Promise.resolve(own); } },
        sideChats: port,
        get state() { return { clock: '2026-12-27T12:00:00Z', chats: [{ id: 'main', title: 'Main' }, ...chats.map(chat => ({ id: chat.id, title: chat.title, updatedAt: chat.at }))] }; },
        adapter: { subscribe: run => { heard.add(run); return () => heard.delete(run); } },
        dialogs: { open: (_title, body) => { page.append(body); return ref; } },
        toast: (...said) => { asked.push(['toast', ...said]); },
    };
    chatMemory(ctx, { id, title: title(id) });
    const radio = value => page.querySelector(`.sharing-option > input[value=${value}]`);
    const box = of => page.querySelector(`#chat-pick-${of}`);
    const turnOn = (input, isOn) => { input.focus(); input.checked = isOn; input.handlers.get('change')({}); };
    return {
        ctx, asked, unsure, reads, ref, radio, box, heard,
        change: () => page.querySelector('#chat-memory-change'),
        choose: value => {
            for (const one of page.querySelectorAll('input[type=radio]'))
                one.checked = false;
            turnOn(radio(value), true);
        },
        tick: (of, isOn = true) => turnOn(box(of), isOn),
        list: () => page.querySelector('.chat-picks'),
        row: of => words(box(of).parentElement),
        does: () => words(page.querySelectorAll('.stack').find(one => one.getAttribute('role') === 'status')),
        did: () => page.querySelectorAll('[role] > .notice').map(one => [one.parentElement.getAttribute('role'), words(one)]),
        ticked: () => page.querySelectorAll('input[type=checkbox]').filter(one => one.checked).map(one => one.value),
        press: async () => { const change = page.querySelector('#chat-memory-change'); assert.equal(change.disabled, false, 'it can be pressed'); change.focus(); change.handlers.get('click')({}); await flush(); },
        now: change => {
            change(chats);
            for (const run of heard)
                run();
        },
    };
}
const TAXES = { id: 'chat-taxes', title: 'Taxes', memory: 'separate' };
const GARDEN = { id: 'chat-garden', title: 'Garden', memory: 'shared' };
const TRIP = { id: 'chat-trip', title: 'Trip', memory: 'separate' };
const WORK = { id: 'chat-work', title: 'Work', memory: 'separate', uses: ['main'], used: true };
const all = (...more) => [TAXES, GARDEN, TRIP, WORK].map(chat => ({ ...chat, ...more.find(one => one.id === chat.id) }));
/** Keeps what it's asked, as the broker does. */
const kept = chats => (id, memory, uses) => {
    const at = chats.findIndex(chat => chat.id === id);
    chats[at] = { ...chats[at], memory, uses };
    return { ok: true, message: `Kept: ${memory}, ${uses.join(' ')}.` };
};
test('what a chat keeps and can’t be read is said, and never “nothing yet” (#1571)', async () => {
    const entry = { id: 'chat-taxes/a', body: 'It’s a surprise.', date: 'Dec 20, 2026' };
    const forgotten = [{ id: 'chat-taxes/b', body: 'On Friday.', date: 'Forgotten Dec 21, 2026.' }];
    const says = async (own) => {
        open('chat-taxes', all(), { own });
        await flush();
        return words(page);
    };
    const none = await says({ kind: 'read', entries: [], forgotten, unreadable: 1 });
    assert.match(none, /1 memory can’t be read, so it isn’t shown here/);
    assert.match(none, /Forgotten by the agent.*On Friday\./su);
    assert.doesNotMatch(none, /Nothing yet/);
    const some = await says({ kind: 'read', entries: [entry], forgotten: [], unreadable: 2 });
    assert.match(some, /2 memories can’t be read.*It’s a surprise\./su);
    assert.doesNotMatch(some, /Forgotten by the agent/);
    assert.match(await says({ kind: 'read', entries: [], forgotten: [], unreadable: 0 }), /Nothing yet\./);
});
test('names in a sentence, and how many more there are', () => {
    assert.deepEqual([[], ['a'], ['a', 'b'], ['a', 'b', 'c'], ['a', 'b', 'c', 'd']].map(names => inWords(names)), ['', 'a', 'a and b', 'a, b and c', 'a, b, c and 1 more']);
});
test('a new chat is opened as one of two, and the third choice is where it’s changed later', () => {
    page.replaceChildren(sharingChoice('shared'));
    assert.deepEqual(page.querySelectorAll('input').map(({ value }) => value), ['shared', 'separate']);
    const at = open('chat-taxes', all());
    assert.deepEqual(page.querySelectorAll('input[type=radio]').map(({ value, checked }) => [value, checked]), [['shared', false], ['separate', true], ['uses', false]]);
    assert.equal(at.list().hidden, true);
    at.choose('uses');
    assert.equal(at.list().hidden, false);
});
test('each line says what a tick gives, and one that uses others stands there with why it can’t be', () => {
    const at = open('chat-taxes', all({ id: 'chat-trip', used: true }, { id: 'chat-garden', used: true }));
    assert.deepEqual(['shared', 'main', 'chat-garden', 'chat-trip', 'chat-work'].map(id => [at.row(id), at.box(id).disabled]), [
        ['What your shared chats rememberAnd what you wrote in all of them. Not your goals.', false],
        ['Main chatWhat you wrote there.', false],
        // Nothing it remembers comes with it, so what it used before doesn't either.
        ['GardenWhat you wrote there.', false],
        ['TripWhat you wrote there, and what’s remembered there. It may also know things from chats it used before.', false],
        ['WorkCan’t be ticked, as it uses other chats itself.', true],
    ]);
    assert.equal(at.box('chat-taxes'), null, 'not itself');
    const groups = page.querySelectorAll('.chat-picks-group').map(group => [words(page.querySelector(`#${group.getAttribute('aria-labelledby')}`)), group.querySelectorAll('input').map(({ value }) => value)]);
    assert.deepEqual(groups, [['Single shared chats', ['main', 'chat-garden']], ['Separate chats', ['chat-trip', 'chat-work']]]);
    // What it costs is there once, and read with the list.
    const costs = page.querySelector(`#${at.list().getAttribute('aria-describedby')}`);
    assert.equal(words(costs), 'A page this chat reads could have the agent look in a chat you ticked. Once it has read something from outside, or you pasted in a longer text, the agent asks you before it uses a site, even one you already allow. What this chat remembers from another stays here when you take the tick away.');
    // With no other separate chat, there's no heading for them.
    open('chat-taxes', [{ ...TAXES }, { ...GARDEN }]);
    assert.equal(page.querySelector('#chat-picks-separate'), null);
});
test('two chats of one name are told apart by when something was last said there', () => {
    const at = open('chat-taxes', [{ ...TAXES }, { ...GARDEN, at: '2026-12-25T12:00:00Z' }, { ...GARDEN, id: 'chat-other', at: '2026-12-27T12:00:00Z' }, { ...GARDEN, id: 'chat-new', title: 'New', at: '2026-12-27T12:00:00Z' }]);
    assert.deepEqual(['chat-garden', 'chat-other', 'chat-new'].map(at.row), ['GardenLast active 2d ago. What you wrote there.', 'GardenActive now. What you wrote there.', 'NewWhat you wrote there.']);
});
test('what’s ticked is kept, and what came of it is said and in sight', async () => {
    const chats = all();
    const at = open('chat-taxes', chats, { keeps: kept(chats) });
    at.choose('uses');
    assert.deepEqual([at.does(), at.change().disabled], ['Nothing is ticked, so this is the same as Separate.', true]);
    at.tick('chat-garden');
    at.tick('shared');
    assert.deepEqual([at.does(), at.change().disabled], ['From your next message, this chat may use what’s ticked.', false]);
    // Ticked and taken away again, there's nothing to change; and another choice leaves the ticks for when it's chosen again.
    at.tick('chat-garden', false);
    at.tick('shared', false);
    assert.equal(at.change().disabled, true);
    at.tick('chat-garden');
    at.choose('separate');
    assert.deepEqual([at.does(), at.change().disabled], ['', true]);
    at.choose('uses');
    await at.press();
    assert.deepEqual(at.asked, [['chat-taxes', 'separate', ['chat-garden']]]);
    assert.deepEqual([at.did(), at.does(), at.change().disabled, at.ticked()], [[['status', 'Kept: separate, chat-garden.']], '', true, ['chat-garden']]);
    assert.equal(page.querySelector('[role] > .notice').seen, 1);
    assert.equal(document.activeElement, at.radio('uses'));
    // One more, one less, none: what it took over stays, and that's said before.
    at.tick('chat-trip');
    assert.equal(at.does(), 'From your next message, this chat may use what’s ticked.');
    at.tick('chat-garden', false);
    const TAKEN = 'What it already read in what you took away stays in its conversation: start a new conversation to clear that. What it remembered from there stays in it too.';
    assert.equal(at.does(), `From your next message, this chat may use what’s ticked.${TAKEN}`);
    at.tick('chat-trip', false);
    assert.equal(at.does(), `Nothing is ticked, so this is the same as Separate.From your next message, this chat uses no other chat.${TAKEN}`);
    await at.press();
    assert.deepEqual(at.asked.at(-1), ['chat-taxes', 'separate', []]);
    // Nothing ticked is a separate chat like any other.
    assert.deepEqual([at.radio('separate').checked, at.radio('uses').checked, at.list().hidden], [true, false, true]);
});
test('a refusal is said there, and the ticks stay for the owner to mend', async () => {
    const at = open('chat-taxes', all(), { keeps: () => ({ ok: false, message: 'A chat you picked isn’t there any more.' }) });
    at.choose('uses');
    at.tick('chat-garden');
    at.tick('chat-trip');
    await at.press();
    assert.deepEqual([at.did(), at.ticked(), at.change().disabled, at.radio('uses').checked], [[['alert', 'A chat you picked isn’t there any more.']], ['chat-garden', 'chat-trip'], false, true]);
    assert.equal(document.activeElement, at.change());
    // The list is read again, and it's said which it was.
    at.now(chats => { chats.splice(2, 1); });
    assert.deepEqual([at.did(), at.ticked()], [[['alert', '“Trip” can’t be used any more, so the tick is gone.']], ['chat-garden']]);
    // One that isn't about ticks goes back to what holds.
    at.choose('shared');
    await at.press();
    assert.deepEqual([at.radio('separate').checked, document.activeElement], [true, at.radio('separate')]);
});
test('a lost answer is said as what isn’t known, till the list says what came of it', async () => {
    const LOST = 'It may still have been received.';
    const lost = async () => {
        const at = open('chat-taxes', all(), { keeps: id => { at.unsure.add(id); return { ok: false, message: LOST }; } });
        at.choose('uses');
        at.tick('chat-garden');
        await at.press();
        at.now(() => undefined);
        assert.deepEqual(at.did(), [['alert', LOST]], 'nothing is settled yet');
        return at;
    };
    const not = await lost();
    not.unsure.clear();
    const read = not.reads.length;
    not.now(() => undefined);
    assert.equal(not.reads.length, read + 1, 'what’s kept there couldn’t be read meanwhile');
    const NOT = [['alert', 'Hatchling is connected again, and this wasn’t changed. You can try again.']];
    assert.deepEqual([not.did(), not.ticked(), not.change().disabled], [NOT, ['chat-garden'], false]);
    // Said once: a refusal later stands.
    const was = page.querySelector('[role] > .notice');
    not.now(() => undefined);
    assert.equal(page.querySelector('[role] > .notice'), was);
    const done = await lost();
    done.unsure.clear();
    done.now(chats => { chats[0] = { ...chats[0], uses: ['chat-garden'] }; });
    assert.deepEqual([done.did(), done.change().disabled], [[['status', 'This chat is separate now, and may use what’s ticked.']], true]);
    done.now(() => undefined);
    assert.equal(done.did()[0][0], 'status');
    // One that was refused is known.
    const refused = open('chat-taxes', all(), { keeps: () => ({ ok: false, message: 'No.' }) });
    refused.choose('shared');
    await refused.press();
    refused.now(() => undefined);
    assert.deepEqual(refused.did(), [['alert', 'No.']]);
});
test('a long list says it is, so that only that scrolls by itself on a narrow screen', () => {
    const many = count => [{ ...TAXES }, ...Array.from({ length: count }, (_, at) => ({ ...GARDEN, id: `chat-${at}`, title: `${at}` }))];
    const isLong = () => page.querySelector('.chat-picks-list').isLong;
    open('chat-taxes', many(7));
    assert.equal(isLong(), false);
    const at = open('chat-taxes', many(8));
    assert.equal(isLong(), true);
    at.now(chats => { chats.pop(); });
    assert.equal(isLong(), false);
});
test('the list follows what happens while it’s open, and neither the ticks nor the keyboard go', () => {
    const at = open('chat-taxes', all());
    at.choose('uses');
    at.tick('chat-garden');
    const was = at.box('chat-garden');
    // Nothing of it changed, so nothing is drawn.
    at.now(() => undefined);
    assert.equal(at.box('chat-garden'), was);
    at.now(chats => { chats[1] = { ...chats[1], title: 'Yard' }; chats.push({ id: 'chat-new', title: 'New', memory: 'shared' }); });
    assert.deepEqual([at.row('chat-garden'), at.ticked(), document.activeElement.id, at.did(), at.row('chat-new')], ['YardWhat you wrote there.', ['chat-garden'], 'chat-pick-chat-garden', [], 'NewWhat you wrote there.']);
    // It uses others now, so it can't be ticked: the keyboard is at the list, as what it was on can't have it.
    at.now(chats => { chats[1] = { ...chats[1], memory: 'separate', uses: ['main'] }; });
    assert.deepEqual([at.did(), at.ticked(), document.activeElement.getAttribute('class')], [[['alert', '“Yard” can’t be used any more, so the tick is gone.']], [], 'chat-picks-list']);
    // Another window lets it use one, and another, and none.
    at.now(chats => { chats[0] = { ...chats[0], uses: ['chat-trip'] }; });
    assert.deepEqual([at.did(), at.ticked()], [[['status', 'This chat is separate now, and may use what’s ticked.']], ['chat-trip']]);
    at.now(chats => { chats[0] = { ...chats[0], uses: ['main'] }; });
    assert.deepEqual([at.did(), at.ticked()], [[['status', 'What this chat may use was changed.']], ['main']]);
    at.box('main').focus();
    at.now(chats => { chats[0] = { ...chats[0], uses: [] }; });
    assert.deepEqual([at.did(), at.list().hidden, document.activeElement], [[['status', 'This chat is separate now.']], true, at.radio('separate')]);
    at.now(chats => { chats.splice(0, 1); });
    assert.deepEqual([at.ref.closed, at.heard.size], [true, 0]);
});
test('a chat that’s used can’t use others, and one made separate says who loses it', () => {
    const used = open('chat-trip', all({ id: 'chat-work', uses: ['chat-trip'] }));
    const [why, uses] = [() => words(page.querySelector('#sharing-uses-said')), used.radio('uses')];
    assert.deepEqual([uses.disabled, why()], [true, 'You let “Work” use this chat, so it can’t use others itself. Take the tick away there first.']);
    used.now(chats => { chats[3] = { ...chats[3], uses: [] }; });
    assert.deepEqual([uses.disabled, why()], [false, 'Kept apart like a separate chat, and can look in the chats you tick. It only reads there: what it learns here stays here.']);
    // It comes to be used while the owner ticks: what holds is chosen again, and has the keyboard.
    used.choose('uses');
    used.tick('main');
    used.now(chats => { chats[3] = { ...chats[3], uses: ['chat-trip'] }; });
    assert.deepEqual([uses.disabled, uses.checked, used.ticked(), used.list().hidden, used.change().disabled, document.activeElement], [true, false, [], true, true, used.radio('separate')]);
    // One that shares is let go of as it's made separate, so it may.
    const at = open('chat-garden', all({ id: 'chat-work', uses: ['chat-garden'] }));
    assert.equal(at.radio('uses').disabled, false);
    at.choose('separate');
    assert.match(at.does(), /start a new conversation to clear that\.You let “Work” use this chat, and that ends\. You can tick this chat there again\.$/u);
    at.choose('uses');
    at.tick('main');
    assert.match(at.does(), /^From your next message, this chat is given only what’s kept in it and what’s ticked\. .*You let “Work” use this chat, and that ends\. A chat that uses others can’t be used by one\.$/u);
    // One that shares again is found from those that use the shared ones, not from itself.
    const shares = open('chat-taxes', all({ id: 'chat-taxes', uses: ['shared'] }, { id: 'chat-work', uses: ['shared'] }));
    assert.deepEqual([shares.radio('uses').checked, shares.ticked()], [true, ['shared']]);
    shares.choose('shared');
    assert.match(shares.does(), /stays in it\.You let “Work” use your shared chats, so what you write here can be found there too\.$/u);
    assert.doesNotMatch(open('chat-garden', all()).does(), /You let/u);
});
test('beside its name a chat that uses others says so, and it’s the way to which', () => {
    const { ctx } = open('chat-taxes', all());
    const mark = title => separateMark(ctx, ctx.state.chats.find(chat => chat.title === title));
    assert.deepEqual(['Main', 'Garden', 'Trip', 'Work'].map(title => { const at = mark(title); return at && [at.tagName, words(at), at.getAttribute('aria-label')]; }), [null, null, ['span', 'Separate', null], ['button', 'Uses others', 'Uses others: memory in “Work”']]);
    page.replaceChildren();
    mark('Work').handlers.get('click')({});
    assert.deepEqual(page.querySelectorAll('input[type=checkbox]').filter(one => one.checked).map(({ value }) => value), ['main']);
});
