// Giving the agent files, as the chat and the Library show it (WO-041, #612):
// the picker, each file's card and what it offers, what's said while they and
// the message go, a given file's card in the chat (its name inert, isolated,
// hidden characters shown), Remove behind a confirm, and the inbox's list on the Library page (#526). Over a minimal DOM that records
// listeners, so buttons can be pressed.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
const made = [];
class FakeElement extends FakeNode {
    attributes = new Map();
    listeners = new Map();
    dataset = {};
    classList = { add() { }, remove() { }, toggle() { }, contains: () => false };
    files = null;
    clicked = 0;
    focused = 0;
    dataset = {};
    constructor(tag) { super(); this.tagName = tag; made.push(this); }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    click() { this.clicked++; }
    fire(name) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { } }); }
    querySelector() { return null; }
    replaceChildren(...nodes) { this.childNodes = nodes.map(node => typeof node === 'string' ? new FakeText(node) : node); }
    focus() { this.focused++; }
    remove() { }
    get children() { return this.childNodes.filter(node => node instanceof FakeElement); }
    contains(node) { return node === this || this.children.some(child => child.contains(node)); }
    getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0 }; }
}
globalThis.Node = FakeNode;
globalThis.requestAnimationFrame = () => 0;
globalThis.window = { innerWidth: 1280 };
const messageBox = new FakeElement('textarea');
globalThis.document = { querySelector: () => null, querySelectorAll: () => [], getElementById: id => id === 'message-input' ? messageBox : null, createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment') };
const { FileTray } = await import('../../dist/app/features/chat/file-tray.js');
const { clock, dayWords } = await import('../../dist/app/presentation/format.js');
const { addFiles, fileTray, givenFileCard, givenFileDetail, offersFiles, pickFiles, takesFiles, waitingMessage, wordlessNote } = await import('../../dist/app/features/chat/file-in.js');
const { otherWaiting, waitingDetail } = await import('../../dist/app/features/chat/file-waits.js');
const { inboxSummary } = await import('../../dist/app/features/library/live-inbox.js');
const { WaitingCards } = await import('../../dist/app/features/approvals/waiting.js');
const { renderLibrary } = await import('../../dist/app/features/library/library.js');
const { streamEvent } = await import('../../dist/app/features/chat/stream-event.js');
const text = (node) => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const find = (node, predicate) => {
    if (node instanceof FakeElement && predicate(node))
        return node;
    for (const child of node.childNodes) {
        const found = child instanceof FakeElement ? find(child, predicate) : undefined;
        if (found)
            return found;
    }
    return undefined;
};
const buttonNamed = (node, label) => find(node, element => element.tagName === 'button' && (text(element) === label || element.attributes.get('aria-label') === label));
const flush = () => new Promise(resolve => setImmediate(resolve));
/** A stand-in inbox that records what it was asked. */
function stand(overrides = {}) {
    const asked = [];
    return {
        asked,
        takes: chatId => chatId === 'main',
        limit: 10,
        give: (chatId, file) => { asked.push(['give', chatId, file.name]); return `send-${asked.length}`; },
        takeBack: () => undefined,
        placed: () => undefined,
        sends: () => [],
        retry: id => asked.push(['retry', id]),
        dismiss: id => asked.push(['dismiss', id]),
        given: () => undefined,
        waiting: () => [], waitingUnread: () => 0, waitingFailed: () => false, held: () => undefined,
        answer: (id, give) => { asked.push(['answer', id, give]); return Promise.resolve({ ok: true, message: give ? 'It’s in the agent’s inbox now.' : 'The agent wasn’t given it. Hatchling’s copy is deleted.' }); },
        untold: () => [], mayWork: () => false, caughtUp: () => true, missed: () => null, guard() { },
        tell: id => { asked.push(['tell', id]); return Promise.resolve('told'); },
        current: () => ({ kind: 'unread' }),
        refresh: () => { asked.push(['refresh']); return Promise.resolve(); },
        remove: name => { asked.push(['remove', name]); return Promise.resolve({ ok: true, message: 'Removed from the agent’s inbox.' }); },
        ...overrides,
    };
}
/** An app context with `inbox`, recording what it was asked to show. */
function context(inbox, mode = 'live', tray = undefined) {
    const shown = { toasts: [], confirms: [], went: [] };
    return {
        shown,
        delivery: { connection: { kind: 'ready', detail: '' } }, state: { mode },
        ui: { chatId: 'main', draft: '' },
        inbox,
        tray,
        toast: (message, error) => shown.toasts.push([message, error === true]),
        navigate: (...to) => shown.went.push(to),
        render: () => undefined,
        dialogs: { confirm: (title, description, action, options) => shown.confirms.push({ title, description, action, options }) },
    };
}
test('only a live install offers a file, and only in the main chat', () => {
    const inbox = stand();
    const open = (chatId, mode = 'live', port = inbox) => {
        const ctx = context(port, mode);
        ctx.ui.chatId = chatId;
        return offersFiles(ctx);
    };
    assert.deepEqual([open('main'), open('chat-1'), open('chat-1', 'scripted'), open('main', 'live', null)], [true, false, true, false], 'the composer\'s + where a file can go, and the preview\'s own everywhere');
    assert.equal(takesFiles(context(inbox), 'main'), true);
    assert.equal(takesFiles(context(inbox), 'chat-1'), false);
    assert.equal(takesFiles(context(inbox, 'scripted'), 'main'), false);
    assert.equal(takesFiles(context(undefined), 'main'), false);
});
/** An app whose files go through a tray, over `inbox`: what the tray needs, as `needs` says, is changed as the test goes. */
function trayed(inbox = stand(), needs = {}) {
    const state = { connected: true, working: false, ...needs };
    const tray = new FileTray({ stepped() { }, caughtUp: () => state.caughtUp !== false, calling: () => state.calling === true, chats: () => ['main'], untold: () => state.untold ?? [], taken: () => 0, queued: () => state.queued === true, writtenFor: () => null, choosing: () => false, resume() { }, asks() { }, inbox, connected: () => state.connected, working: () => state.working, draft: () => ctx.ui.draft.trim(), deliver: ({ chatId, text: words }) => { inbox.asked.push(['message', chatId, words]); return true; }, changed() { }, stopped() { } });
    const ctx = context(inbox, 'live', tray);
    return { ctx, tray, inbox, state };
}
const all = (node, tag) => {
    const found = [];
    find(node, element => {
        if (element.tagName === tag)
            found.push(element);
        return false;
    });
    return found;
};
const words = node => node === undefined ? '' : text(node).trim();
/** The cards drawn, and the note under them. */
const drawn = ctx => {
    const parts = fileTray(ctx);
    const list = parts.find(part => part.attributes.get('id') === 'composer-files');
    const note = parts.find(part => part.attributes.get('id') === 'file-tray-note');
    return { list, note, cards: list === undefined ? [] : all(list, 'li'), presses: note === undefined ? [] : all(note, 'button').map(text) };
};
test('picked files are put beside the message of the chat they were picked in, several at once, and none is sent', () => {
    const { ctx, tray, inbox } = trayed();
    pickFiles(ctx);
    const input = made.at(-1);
    assert.deepEqual([input.tagName, input.attributes.get('type'), input.attributes.has('multiple'), input.clicked], ['input', 'file', true, 1]);
    assert.equal(input.attributes.has('accept'), false, 'any kind of file');
    ctx.ui.chatId = 'chat-1';
    input.fire('change');
    assert.deepEqual([tray.staged('main'), messageBox.focused], [[], 0], 'nothing picked, nothing done');
    input.files = [new File(['x'], 'notes.txt'), new File(['y'], 'more.txt')];
    input.fire('change');
    assert.deepEqual([tray.staged('main').map(file => file.name), messageBox.focused], [['notes.txt', 'more.txt'], 1]);
    // On a phone, the message box would bring its keyboard up over the page.
    window.innerWidth = 390;
    addFiles(ctx, 'main', [new File(['z'], 'third.txt')]);
    window.innerWidth = 1280;
    assert.deepEqual([tray.staged('main').length, messageBox.focused, inbox.asked, ctx.shown.toasts], [3, 1, [], []]);
    assert.doesNotThrow(() => addFiles(context(undefined), 'main', [new File(['x'], 'a.txt')]));
});
test('twenty files at a time, one too large said at once, and none added to a message on its way', () => {
    const { ctx, tray } = trayed(stand({ sends: () => [] }), { connected: false });
    addFiles(ctx, 'main', Array.from({ length: 21 }, (_, at) => new File(['x'], `${at}.txt`)));
    assert.equal(tray.staged('main').length, 20);
    assert.deepEqual(ctx.shown.toasts.splice(0), [['Choose up to 20 files at a time. Only the first 20 are here.', true]]);
    addFiles(ctx, 'main', [new File(['12345678901'], 'big.txt')]);
    assert.match(ctx.shown.toasts.splice(0)[0][0], /^A file is larger than Hatchling takes/u);
    addFiles(ctx, 'main', [new File(['12345678901'], 'big.txt'), new File(['12345678901'], 'big2.txt')]);
    assert.match(ctx.shown.toasts.splice(0)[0][0], /^2 files are larger/u);
    tray.send('main', '');
    addFiles(ctx, 'main', [new File(['x'], 'late.txt')]);
    assert.deepEqual(ctx.shown.toasts, [['Your message is on its way. Add more files once it has gone.', true]]);
});
test('each file is a card: its name inert, its size, how it goes, and taking it away while that can be done', async () => {
    const sends = [
        { id: 's1', chatId: 'main', name: '‮gpj.exe', bytes: 2048, state: 'waiting' },
        { id: 's2', chatId: 'main', name: 'b.txt', bytes: 1, state: 'sending', sent: 3, parts: 12 },
        { id: 's3', chatId: 'main', name: 'c.txt', bytes: 5, state: 'refused', detail: 'It didn’t arrive whole. Nothing was put.', retry: true },
        { id: 's4', chatId: 'main', name: 'd.txt', bytes: 5, state: 'sending', sent: 2, parts: 2 },
        { id: 's5', chatId: 'main', name: 'e.txt', bytes: 5, state: 'unknown', detail: 'Not confirmed.' },
    ];
    const { ctx, tray, inbox } = trayed(stand({ sends: () => sends }));
    tray.add('main', [new File(['abc'], '<b>new.txt')]);
    const { list, cards } = drawn(ctx);
    assert.deepEqual([list.attributes.get('aria-label'), list.attributes.has('tabindex')], ['Files with your message', true], 'the keyboard can be put on it');
    const [waiting, sending, again, ending, unknown, fresh] = cards;
    assert.ok(find(waiting, element => element.tagName === 'bdi'), 'the name is isolated');
    assert.match(text(waiting), /⟨U\+202E⟩gpj\.exe.*2 KB · Waiting its turn/u, 'a hidden character is shown');
    const progress = find(sending, element => element.tagName === 'progress');
    assert.deepEqual(['max', 'value', 'aria-label'].map(name => String(progress.attributes.get(name))), ['12', '3', 'b.txt, given so far']);
    assert.match(text(again), /5 bytes · Not given\. It didn’t arrive whole/u);
    assert.match(text(ending), /Waiting for the agent’s computer to take it/u, 'every part in, the put may wait its turn');
    assert.match(text(fresh), /<b>new\.txt3 bytes$/u, 'the name is text, and nothing is said of it before it goes');
    assert.deepEqual(cards.map(card => find(card, element => element.attributes.get('aria-label')?.startsWith('Take away')) !== undefined), [true, true, true, false, true, true], 'not once its last part is in: it may be put');
    assert.deepEqual(cards.map(card => card.attributes.get('class').includes('failed')), [false, false, true, false, true, false]);
    const remove = buttonNamed(fresh, 'Take away <b>new.txt');
    assert.equal(remove.dataset.focusNext, 'composer-files composer main', 'the keyboard never lands on Send or in the message');
    remove.fire('click');
    assert.equal(tray.staged('main').length, 0);
    tray.add('main', ['same.txt', 'other.txt', 'same.txt'].map(called => new File(['x'], called)));
    const labels = drawn(ctx).cards.slice(-3).map(card => find(card, element => element.attributes.get('aria-label')?.startsWith('Take away')).attributes.get('aria-label'));
    assert.deepEqual(labels, ['Take away same.txt, 1 of 2', 'Take away other.txt', 'Take away same.txt, 2 of 2'], 'two of one name are told apart');
    buttonNamed(again, 'Take away c.txt').fire('click');
    assert.deepEqual(inbox.asked.at(-1), ['dismiss', 's3']);
    inbox.asked.length = 0;
    buttonNamed(unknown, 'Check status').fire('click');
    assert.deepEqual([inbox.asked, ctx.shown.went], [[['refresh']], []], 'the list was shown before it was read again');
    await flush();
    assert.deepEqual(ctx.shown.went, [['library', 'inbox']]);
    assert.deepEqual([fileTray(context(undefined)), drawn(trayed().ctx)], [[], { list: undefined, note: undefined, cards: [], presses: [] }]);
});
test('the note under the cards says where the files and the message are, and what can be done', async () => {
    let sends = [];
    const placed = new Map(), given = new Map();
    const inbox = stand({ sends: () => sends, placed: id => placed.get(id), given: id => given.get(id), give: (chatId, file) => { sends = [...sends, { id: file.name, chatId, name: file.name, bytes: file.size, state: 'waiting' }]; return file.name; } });
    const { ctx, tray, state } = trayed(inbox, { connected: false, working: true });
    const said = () => words(find(drawn(ctx).note, element => element.tagName === 'p'));
    tray.add('main', [new File(['a'], 'a.txt'), new File(['b'], 'b.txt')]);
    assert.equal(drawn(ctx).note, undefined, 'nothing to say before Send');
    ctx.ui.draft = 'Read these';
    tray.send('main', 'Read these');
    assert.equal(said(), 'Not connected. Your files and message go once the connection is back.');
    state.connected = true;
    tray.step();
    assert.deepEqual([said(), drawn(ctx).presses], ['Giving Hatchling your files. Your message goes after.', ['Don’t send yet']]);
    // Both in, each holding a secret.
    sends = [];
    for (const [at, name] of ['a.txt', 'b.txt'].entries()) {
        placed.set(name, `file-${at}`);
        given.set(`file-${at}`, { name: `\u202e${name}`, placedAs: `000${at + 1}-${name}`, bytes: 1, holdsSecret: true, removed: false });
    }
    tray.step();
    assert.match(said(), /⟨U\+202E⟩a\.txt, ⟨U\+202E⟩b\.txt each hold a secret Hatchling keeps, or couldn’t be checked\. They’re in the agent’s inbox already, where Hatchling may come across them\. Your message hasn’t gone: once it does, Hatchling is told of the files, and may read them\./u);
    assert.deepEqual(drawn(ctx).presses, ['Remove 0001-a.txt', 'Remove 0002-b.txt', 'Send anyway', 'Don’t send yet']);
    buttonNamed(drawn(ctx).note, 'Remove 0001-a.txt').fire('click');
    buttonNamed(drawn(ctx).note, 'Remove 0002-b.txt').fire('click');
    assert.deepEqual(ctx.shown.confirms.map(asked => asked.title), ['Remove 0001-a.txt from the agent’s inbox?', 'Remove 0002-b.txt from the agent’s inbox?']);
    given.set('file-0', { ...given.get('file-0'), removed: true });
    assert.match(said(), /b\.txt holds a secret/u);
    assert.deepEqual(drawn(ctx).presses, ['Remove the file', 'Send anyway', 'Don’t send yet']);
    assert.equal(drawn(ctx).note.attributes.get('tabindex'), '-1', 'the Notifications page leads to it, and not on to an answer');
    assert.equal(buttonNamed(drawn(ctx).note, 'Send anyway').dataset.focusNext, 'composer main');
    buttonNamed(drawn(ctx).note, 'Send anyway').fire('click');
    assert.deepEqual([said(), drawn(ctx).presses, inbox.asked.at(-1)], ['Letting Hatchling know of what you allowed. Your message goes after.', ['Don’t send yet'], ['tell', 'file-1']]);
    await flush();
    assert.match(said(), /^Your file is in\. Your message waits until Hatchling has finished.*Sent now, it isn’t told until the message after\.$/u);
    assert.deepEqual(drawn(ctx).presses, ['Send now', 'Don’t send yet']);
    assert.ok(!inbox.asked.some(([what]) => what === 'message'));
    buttonNamed(drawn(ctx).note, 'Send now').fire('click');
    assert.deepEqual([inbox.asked.at(-1), drawn(ctx).note], [['message', 'main', 'Read these'], undefined]);
});
test('what waits says what it is: something pressed, and a call; and files nobody knows are in are said as that', () => {
    const file = { name: 'a.txt', placedAs: '0001-a.txt', bytes: 1, holdsSecret: true, removed: false };
    const lost = { id: 's1', chatId: 'main', name: 'b.txt', bytes: 1, state: 'unknown', detail: 'Not confirmed.' };
    let sends = [];
    const inbox = stand({ given: () => file, sends: () => sends });
    const { ctx, tray, state } = trayed(inbox, { untold: ['file-1'] });
    assert.equal(tray.stops('main', false), 'secret');
    assert.match(words(drawn(ctx).note), /a\.txt.* holds a secret.*Nothing was started\. If you go on, press it again: Hatchling is told of the file/u);
    assert.deepEqual(drawn(ctx).presses, ['Remove the file', 'Go on anyway', 'Not now']);
    sends = [lost];
    assert.match(words(drawn(ctx).note), /a\.txt.*b\.txt each hold a secret Hatchling keeps, or couldn’t be checked, or may be in the agent’s inbox without Hatchling having said so\./u);
    state.untold = [];
    file.removed = true;
    assert.match(words(drawn(ctx).note), /b\.txt may be in the agent’s inbox: Hatchling didn’t say, nor whether it holds a secret\./u);
    assert.deepEqual(drawn(ctx).presses, ['Go on anyway', 'Not now']);
    buttonNamed(drawn(ctx).note, 'Not now').fire('click');
    assert.equal(drawn(ctx).note, undefined);
    state.calling = true;
    tray.step();
    assert.match(words(drawn(ctx).note), /In your call it hears only silence till you say\. Once it hears you again, Hatchling is told/u);
    assert.deepEqual(drawn(ctx).presses, ['Go on anyway']);
});
test('where the app may have missed a file, the question says so, alone or after the files it knows', () => {
    const file = { name: 'a.txt', placedAs: '0001-a.txt', bytes: 1, holdsSecret: true, removed: false };
    const { ctx, tray, state } = trayed(stand({ given: () => file, missed: () => 'missed-1' }), {});
    tray.stops('main', false);
    assert.equal(words(find(drawn(ctx).note, element => element.tagName === 'p')), 'Hatchling hasn’t said what’s in the agent’s inbox. A file you don’t see here may be in it, and hold a secret. Nothing was started. If you go on, press it again: Hatchling may come across any that is, and read it.');
    assert.deepEqual([drawn(ctx).presses, waitingMessage(ctx).detail.startsWith('Hatchling hasn’t said')], [['Go on anyway', 'Not now'], true]);
    state.untold = ['file-1'];
    tray.step();
    assert.match(words(drawn(ctx).note), /a\.txt holds a secret.*may read it\. Others may be in it too/u);
});
test('while what was missed isn’t in yet, the message says it waits for that', () => {
    const { ctx, tray, state } = trayed(stand(), { caughtUp: false });
    tray.add('main', [new File(['a'], 'a.txt')]);
    tray.send('main', '');
    assert.equal(words(find(drawn(ctx).note, element => element.tagName === 'p')), 'Catching up with Hatchling. Your file goes once that’s done.');
    state.caughtUp = true;
    tray.step();
    assert.equal(tray.stage('main'), null);
});
test('a message in the outbox is asked about where files are, and held back in the outbox only', () => {
    const file = { name: 'a.txt', placedAs: '0001-a.txt', bytes: 1, holdsSecret: true, removed: false };
    const { ctx, tray } = trayed(stand({ given: () => file }), { queued: true, untold: ['file-1'] });
    tray.step();
    assert.match(words(drawn(ctx).note), /a\.txt.* holds a secret Hatchling keeps/u);
    assert.deepEqual(drawn(ctx).presses, ['Remove the file', 'Send anyway']);
});
test('where the files are is said aloud once for each change, outside what is drawn anew, and the question as a card that waits', async () => {
    let sends = [];
    const placed = new Map(), given = new Map();
    const inbox = stand({ sends: () => sends, placed: id => placed.get(id), given: id => given.get(id), give: (chatId, file) => { sends = [{ id: 's1', chatId, name: file.name, bytes: 1, state: 'waiting' }]; return 's1'; } });
    const { ctx, tray, state } = trayed(inbox, { connected: false, working: true });
    Object.assign(ctx, { approvals: { pending: () => [] }, state: { mode: 'live', chats: [{ id: 'main', title: 'Main' }], purchases: [], browserTasks: [], messages: [] } });
    ctx.ui.route = 'chat';
    const region = new WaitingCards();
    const heard = [];
    region.root.append = node => { heard.push(text(node)); };
    const say = () => {
        for (let time = 0; time < 3; time++) {
            region.say(ctx);
            const { note } = drawn(ctx);
            assert.ok(note === undefined || !note.attributes.has('role') && !note.attributes.has('aria-live'), 'what’s drawn anew isn’t said each time');
        }
        return heard.splice(0);
    };
    assert.deepEqual(say(), []);
    ctx.ui.draft = 'Read it';
    tray.add('main', [new File(['a'], 'a.txt')]);
    tray.send('main', 'Read it');
    assert.deepEqual(say(), ['Not connected. Your file and message go once the connection is back.']);
    state.connected = true;
    tray.step();
    assert.deepEqual(say(), ['Giving Hatchling your file. Your message goes after.']);
    sends = [];
    placed.set('s1', 'file-1');
    given.set('file-1', { name: '\u202ea.txt', placedAs: '0001-a.txt', bytes: 1, holdsSecret: true, removed: false });
    tray.step();
    assert.equal(waitingMessage(ctx).chatId, 'main');
    ctx.ui.route = 'memory';
    const [asked, ...more] = say();
    assert.deepEqual(more, []);
    assert.match(asked, /^Your message waits for your word\. ⟨U\+202E⟩a\.txt holds a secret Hatchling keeps.*may read it\. In Main\.$/u);
    ctx.ui.route = 'chat';
    tray.anyway();
    assert.deepEqual([say(), waitingMessage(ctx)], [['Letting Hatchling know of what you allowed. Your message goes after.'], null]);
    await flush();
    assert.match(say().join(), /^Your file is in\. Your message waits until Hatchling has finished/u);
    tray.now();
    assert.deepEqual([say(), waitingMessage(ctx), waitingMessage(context(undefined))], [[], null, null]);
});
test('a message held back or stopped says why, and what Send does then', () => {
    let sends = [];
    const inbox = stand({ sends: () => sends, give: (chatId, file) => { sends = [{ id: 's1', chatId, name: file.name, bytes: 1, state: 'refused', detail: 'Full.', retry: true }]; return 's1'; } });
    const { ctx, tray } = trayed(inbox);
    const note = () => words(drawn(ctx).note);
    ctx.ui.draft = 'Read it';
    tray.add('main', [new File(['a'], 'a.txt')]);
    tray.send('main', 'Read it');
    assert.equal(note(), 'Your message hasn’t been sent. Send tries again, or take a file away to go on without it.');
    ctx.ui.draft = '';
    assert.equal(note(), 'Send tries again, or take a file away to go on without it.');
    sends = [{ ...sends[0], retry: false }];
    assert.equal(note(), '');
    ctx.ui.draft = 'Read it';
    assert.equal(note(), 'Your message hasn’t been sent. Send it to go on without what’s marked here.');
    const other = trayed(stand(), { connected: false });
    other.tray.add('main', [new File(['a'], 'a.txt')]);
    other.tray.send('main', '');
    assert.equal(words(find(drawn(other.ctx).note, element => element.tagName === 'p')), 'Not connected. Your file goes once the connection is back.');
    buttonNamed(drawn(other.ctx).note, 'Don’t send yet').fire('click');
    assert.deepEqual([drawn(other.ctx).note, drawn(other.ctx).cards.length], [undefined, 1]);
    assert.deepEqual([1, 2].map(wordlessNote), ['Say what you’d like done with it. Without a message, Hatchling is told of the file with your next one.', 'Say what you’d like done with them. Without a message, Hatchling is told of the files with your next one.']);
});
test('a file given is a card in the chat: the owner\'s name, inert, and Remove behind a confirm', async () => {
    const files = {
        'file-1': { name: '‮txt.exe <b>', placedAs: '0003-txt.exe_b', bytes: 3, holdsSecret: true, removed: false },
        'file-2': { name: 'gone.txt', placedAs: '0004-gone.txt', bytes: 3, holdsSecret: false, removed: true },
        'file-3': { name: 'odd.txt', placedAs: '../odd', bytes: 3, holdsSecret: true, removed: false },
    };
    const inbox = stand({ given: id => files[id] });
    const ctx = context(inbox);
    const card = givenFileCard(ctx, { id: 'file-1', kind: 'notice', text: 'You gave Hatchling a file.' });
    assert.equal(card.attributes.get('aria-label'), 'You gave Hatchling ⟨U+202E⟩txt.exe <b>');
    assert.ok(find(card, element => element.tagName === 'bdi'));
    assert.match(text(card), /⟨U\+202E⟩txt\.exe <b>.*3 bytes.*In the agent’s inbox as 0003-txt\.exe_b/u, 'the name is text, its hidden character shown');
    assert.equal(find(card, element => ['img', 'a'].includes(element.tagName)), undefined, 'no picture of what\'s in it, and no link');
    buttonNamed(card, 'Remove').fire('click');
    const [asked] = ctx.shown.confirms;
    assert.equal(asked.title, 'Remove 0003-txt.exe_b from the agent’s inbox?');
    assert.match(asked.description, /already read or copied.*This can’t be undone\.$/u);
    assert.deepEqual(asked.options, { label: 'Remove file', danger: true });
    assert.deepEqual(inbox.asked, [], 'nothing removed before the confirm');
    asked.action();
    await flush();
    assert.deepEqual(inbox.asked, [['remove', '0003-txt.exe_b']]);
    assert.deepEqual(ctx.shown.toasts, [['Removed from the agent’s inbox.', false]]);
    const secret = { id: 'file-1:secret', kind: 'error', text: 'This file holds a secret…' };
    assert.equal(text(givenFileDetail(ctx, secret)), 'Remove it now');
    assert.equal(givenFileCard(ctx, secret), null, 'the warning stays a warning');
    assert.match(text(givenFileCard(ctx, { id: 'file-2', kind: 'notice', text: '' })), /Removed from the agent’s inbox since\.$/u);
    assert.equal(text(givenFileDetail(ctx, { id: 'file-2:secret', kind: 'error', text: '' })), 'Removed from the agent’s inbox since.');
    // A name the inbox never gives: the owner's name shown, nothing offered to remove.
    const odd = givenFileCard(ctx, { id: 'file-3', kind: 'notice', text: '' });
    assert.match(text(odd), /odd\.txt/u);
    assert.doesNotMatch(text(odd), /\.\.\/odd/u);
    assert.equal(buttonNamed(odd, 'Remove'), undefined);
    assert.equal(givenFileDetail(ctx, { id: 'file-3:secret', kind: 'error', text: '' }), null);
    for (const message of [
        { id: 'file-9', kind: 'notice', text: '' },
        { id: 'file-9:secret', kind: 'error', text: '' },
        { id: 'file-1', kind: 'error', text: '' },
        { id: 'file-1', kind: 'text', role: 'agent', text: '' },
    ])
        assert.deepEqual([givenFileCard(ctx, message), givenFileDetail(ctx, message)], [null, null], JSON.stringify(message));
    assert.equal(givenFileCard(context(undefined), { id: 'file-1', kind: 'notice', text: '' }), null);
    assert.equal(givenFileDetail(context(undefined), secret), null);
});
const FILES = [{ name: '0001-a.txt', bytes: 3 }, { name: '../bad', bytes: 1 }, { name: '0002-b.exe', bytes: 2048 }];
/** The Library's view of the inbox in `state`: its parts, what it was asked, and the app's context. */
const view = (state, ui = {}) => {
    const inbox = stand({ current: () => state });
    const ctx = context(inbox);
    Object.assign(ctx.ui, { libraryFilter: 'inbox', libraryLayout: 'grid', navSearch: '', ...ui });
    return { root: renderLibrary(ctx), inbox, ctx };
};
const cards = root => {
    const found = [];
    find(root, element => {
        if (element.tagName === 'article')
            found.push(element);
        return false;
    });
    return found;
};
test('the Library lists the inbox\'s files newest first, by the inbox\'s names, each removed behind a confirm', async () => {
    const { root, inbox, ctx } = view({ kind: 'read', files: FILES });
    assert.equal(text(find(root, element => element.tagName === 'h1')), 'Given to the agent');
    assert.match(text(root), /2 files, 2 KB\. Refresh/u, 'a name the inbox never gives is neither shown nor counted');
    assert.match(text(root), /The agent can read these, and can’t change them\./u);
    assert.deepEqual(cards(root).map(card => text(find(card, element => element.tagName === 'strong'))), ['0002-b.exe', '0001-a.txt']);
    assert.match(text(cards(root)[0]), /EXE · 2 KB/u);
    const remove = find(cards(root)[0], element => element.tagName === 'button' && text(element) === 'Remove');
    remove.fire('click');
    const [asked] = ctx.shown.confirms;
    assert.equal(asked.title, 'Remove 0002-b.exe from the agent’s inbox?');
    assert.match(asked.description, /can’t read it after this\..*This can’t be undone\.$/u);
    assert.deepEqual(asked.options, { label: 'Remove file', danger: true });
    assert.deepEqual(inbox.asked, [], 'nothing removed before the confirm');
    asked.action();
    await flush();
    assert.deepEqual(inbox.asked, [['remove', '0002-b.exe']]);
    assert.deepEqual(ctx.shown.toasts, [['Removed from the agent’s inbox.', false]]);
    find(root, element => element.attributes.get('id') === 'inbox-refresh').fire('click');
    assert.deepEqual(inbox.asked.at(-1), ['refresh']);
    // The page's search and its list layout are the inbox's too.
    assert.deepEqual(cards(view({ kind: 'read', files: FILES }, { navSearch: 'A.TX', libraryLayout: 'list' }).root).length, 1);
    assert.match(text(view({ kind: 'read', files: FILES }, { navSearch: 'none such' }).root), /No file here matches your search/u);
});
test('an inbox not read yet, not read, or empty says so, and offers what can be done', () => {
    assert.match(text(view({ kind: 'unread' }).root), /Loading your files…/u);
    const failed = view({ kind: 'failed', detail: 'The agent’s computer isn’t on, so its inbox can’t be read.' });
    assert.match(text(failed.root), /isn’t on/u);
    buttonNamed(failed.root, 'Try again').fire('click');
    assert.deepEqual(failed.inbox.asked, [['refresh']]);
    const empty = view({ kind: 'read', files: [] });
    assert.match(text(empty.root), /Nothing yet\.Files you give Hatchling in the main chat show here\./u);
    buttonNamed(empty.root, 'Go to the chat').fire('click');
    assert.deepEqual(empty.ctx.shown.went, [['chat', 'main']]);
});
test('choosing the agent\'s files ends where the inbox is shown', async () => {
    const inbox = stand({ current: () => ({ kind: 'read', files: FILES }) }), ctx = context(inbox);
    let cleared = 0;
    ctx.agentFiles = { clearChosen: () => { cleared++; } };
    Object.assign(ctx.ui, { libraryFilter: 'inbox', libraryLayout: 'grid', navSearch: '', selectionMode: true });
    renderLibrary(ctx);
    await flush();
    assert.deepEqual([ctx.ui.selectionMode, cleared], [false, 1]);
});
test('a chat notice shows each hidden character in it as its code point: a memory kept says its words', () => {
    const ctx = context(stand({ given: () => undefined }));
    const shown = text(streamEvent(ctx, { id: 'n', kind: 'notice', role: 'agent', text: `Remembered: “bus${String.fromCodePoint(0x200b)}”.`, evidenceId: null }));
    assert.match(shown, /Remembered: “bus⟨U\+200B⟩”\./u);
    assert.ok(![...shown].some(character => character.codePointAt(0) === 0x200b));
});
/** A file that waits for the owner's yes, as the app has it. */
const waiter = (fields = {}) => ({ id: 'file-1', chatId: 'main', name: 'key\u202e.txt', bytes: 2048, since: SINCE, state: 'waits', answering: null, answered: null, ...fields });
/** When it was given, and what the owner reads for it. */
const SINCE = 1790000000;
const givenAt = since => `given ${dayWords(new Date(since * 1000), new Date())} at ${clock(new Date(since * 1000))}`;
const GIVEN_AT = givenAt(SINCE);
/** What each button says to who hears it alone. */
const heard = node => all(node, 'button').map(each => each.attributes.get('aria-label'));
const WHY = 'It has one of your saved secrets in it, or couldn’t be checked. Yes puts it in the agent’s inbox, where the agent may read it, and with a hosted model, so may the model’s provider. No deletes Hatchling’s copy; your own file stays as it is. With no answer, it’s kept for at least seven days.';
const WHY_ALL = 'Each has one of your saved secrets in it, or couldn’t be checked. Yes puts them in the agent’s inbox, where the agent may read them, and with a hosted model, so may the model’s provider. No deletes Hatchling’s copies; your own files stay as they are. With no answer, they’re kept for at least seven days.';
const labels = node => all(node, 'button').map(text);
const lines = node => all(node, 'p').map(text);
const NOTICE = { id: 'file-1', kind: 'notice', role: 'agent', text: '' };
test('the chat’s card of a file that waits says first that it’s out of reach, then what each answer does', async () => {
    const inbox = stand({ held: id => id === 'file-1' ? waiter() : undefined });
    const ctx = context(inbox);
    const card = givenFileCard(ctx, NOTICE);
    assert.deepEqual(lines(card), [`Waiting for your yes. The agent can’t reach it until then. ${WHY}`]);
    assert.equal(card.attributes.get('aria-label'), 'key⟨U+202E⟩.txt, waiting for your yes');
    assert.ok(!text(card).includes('\u202e'), 'nothing in its name is hidden');
    assert.ok(text(card).includes(`TXT · 2 KB · ${GIVEN_AT}`));
    assert.deepEqual([labels(card), heard(card)], [['Give it to the agent', 'Don’t give it'], ['Give it to the agent: key⟨U+202E⟩.txt', 'Don’t give it: key⟨U+202E⟩.txt']]);
    buttonNamed(card, 'Give it to the agent').fire('click');
    buttonNamed(card, 'Don’t give it').fire('click');
    await flush();
    assert.deepEqual(inbox.asked, [['answer', 'file-1', true], ['answer', 'file-1', false]]);
    assert.deepEqual(ctx.shown.toasts, [['It’s in the agent’s inbox now. The agent is told of it when it next starts on a message of yours.', false], ['The agent wasn’t given it. Hatchling’s copy is deleted.', false]]);
    assert.equal(givenFileCard(ctx, { ...NOTICE, id: 'file-2' }), null);
});
test('its card says what became of it, and offers no answer once there’s nothing to answer', () => {
    for (const [fields, says, offers] of [
        [{ answering: true }, 'Giving it to the agent…', []],
        [{ answering: false }, 'Deleting Hatchling’s copy…', []],
        [{ state: 'unsure', answered: true }, 'You said yes, and Hatchling hasn’t said yet whether the agent got it.', []],
        [{ state: 'unsure', answered: false }, 'You said no, and Hatchling hasn’t said yet whether its copy is deleted.', []],
        [{ state: 'unsure' }, 'Hatchling hasn’t said yet whether it still waits for you.', []],
        [{ state: 'given' }, 'It’s in the agent’s inbox. Look in its inbox', ['Look in its inbox']],
        [{ state: 'given', removed: true }, 'It went into the agent’s inbox. Look in its inbox', ['Look in its inbox']],
        [{ state: 'let_go' }, 'Not given to the agent. Hatchling’s copy is deleted.', []],
        [{ state: 'unconfirmed' }, 'You said yes, and it isn’t known whether the agent got it. Look in its inbox', ['Look in its inbox']],
        [{ state: 'over' }, 'It no longer waits for you, and what became of it isn’t known here. Look in its inbox', ['Look in its inbox']],
    ]) {
        const ctx = context(stand({ held: () => waiter({ name: 'key', ...fields }) }));
        const card = givenFileCard(ctx, NOTICE);
        assert.deepEqual([lines(card), labels(card)], [[says], offers]);
        assert.equal(card.attributes.get('aria-label'), fields.state === undefined ? 'key, waiting for your yes' : 'key');
        if (offers.length > 0) {
            buttonNamed(card, 'Look in its inbox').fire('click');
            assert.deepEqual(ctx.shown.went, [['library', 'inbox']]);
        }
    }
});
/** An app whose message waits for a yes to `files`, by its tray. */
function asking(files, answer = undefined) {
    const inbox = stand({ held: id => files.find(file => file.id === id), waiting: () => files.filter(file => file.state === 'waits'), placed: id => id.replace('send', 'file'), give: () => `send-${++given}`, ...(answer === undefined ? {} : { answer }) });
    let given = 0;
    const { ctx, tray } = trayed(inbox);
    ctx.ui.draft = 'Read it';
    tray.add('main', files.map(file => new File(['a'], file.name)));
    tray.send('main', 'Read it');
    return { ctx, tray, inbox };
}
test('above the message box: one yes for all the files, a no for each, going without them, or not yet', async () => {
    const files = [waiter({ name: 'key.txt' }), waiter({ id: 'file-2', name: 'b.txt' }), waiter({ id: 'file-3', name: 'key.txt', since: SINCE + 7200 })];
    const later = givenAt(SINCE + 7200);
    const { ctx, tray, inbox } = asking(files);
    assert.equal(tray.stage('main'), 'yes');
    const { note, presses } = drawn(ctx);
    assert.equal(words(find(note, element => element.tagName === 'p')), `key.txt (${GIVEN_AT}), b.txt, key.txt (${later}) wait for your yes, and so does your message. The agent can’t reach them until then. ${WHY_ALL}`);
    assert.deepEqual(presses, ['Give them to the agent', `Don’t give key.txt (${GIVEN_AT})`, 'Don’t give b.txt', `Don’t give key.txt (${later})`, 'Send without it', 'Don’t send yet']);
    assert.deepEqual(heard(note).slice(0, 4), [`Give them to the agent: key.txt (${GIVEN_AT}); b.txt; key.txt (${later})`, undefined, undefined, undefined], 'the others say their file already');
    assert.ok(waitingMessage(ctx).detail.startsWith(`key.txt (${GIVEN_AT}), b.txt, key.txt (${later}) wait`));
    assert.match(note.attributes.get('class'), / attention$/u);
    // What the answers do is said once on the screen: on its card in the chat only when it isn't said here.
    assert.deepEqual(lines(givenFileCard(ctx, NOTICE)), ['Waiting for your yes. The agent can’t reach it until then.']);
    buttonNamed(note, 'Give them to the agent').fire('click');
    await flush();
    assert.deepEqual(inbox.asked.filter(([what]) => what === 'answer'), [['answer', 'file-1', true], ['answer', 'file-2', true], ['answer', 'file-3', true]]);
    assert.deepEqual(ctx.shown.toasts, [['They’re in the agent’s inbox now.', false]], 'said once');
    buttonNamed(drawn(ctx).note, 'Don’t give b.txt').fire('click');
    assert.deepEqual(inbox.asked.at(-1), ['answer', 'file-2', false]);
    // While it's done nothing is asked, and then it's said where the message is.
    files.forEach((file, at) => { files[at] = { ...file, answering: true }; });
    assert.deepEqual([words(drawn(ctx).note), drawn(ctx).presses], ['Giving the agent your files. Your message goes after.Don’t send yet', ['Don’t send yet']]);
    assert.equal(waitingMessage(ctx), null);
    files.splice(0, 2);
    files[0] = { ...files[0], answering: false };
    assert.match(words(drawn(ctx).note), /^Deleting Hatchling’s copy of your file\./u);
    files[0] = { ...files[0], answering: null };
    assert.deepEqual(drawn(ctx).presses, ['Give it to the agent', 'Don’t give it', 'Send without it', 'Don’t send yet']);
    buttonNamed(drawn(ctx).note, 'Send without it').fire('click');
    assert.deepEqual([inbox.asked.at(-1), tray.stage('main')], [['message', 'main', 'Read it'], null]);
});
test('of several, each answer that wasn’t taken is told by its file’s name, and that the others are in', async () => {
    const names = [waiter({ name: 'a.txt' }), waiter({ id: 'file-2' }), waiter({ id: 'file-3', name: 'c.txt' })];
    for (const [taken, says] of [
        [['file-1', 'file-3'], 'key⟨U+202E⟩.txt: No, file-2. The others are in the agent’s inbox now.'],
        [['file-1'], 'key⟨U+202E⟩.txt: No, file-2. c.txt: No, file-3. The other is in the agent’s inbox now.'],
        [[], 'a.txt: No, file-1. key⟨U+202E⟩.txt: No, file-2. c.txt: No, file-3.'],
    ]) {
        const { ctx } = asking([...names], id => Promise.resolve({ ok: taken.includes(id), message: `No, ${id}.` }));
        buttonNamed(drawn(ctx).note, 'Give them to the agent').fire('click');
        await flush();
        assert.deepEqual(ctx.shown.toasts, [[says, true]]);
    }
});
test('two files of one name are told apart wherever each is asked about, by when they were given, or their place', () => {
    const files = [waiter({ name: 'key.txt' }), waiter({ id: 'file-2', name: 'key.txt', since: SINCE + 7200 }), waiter({ id: 'file-3', name: 'key.txt' }), waiter({ id: 'file-4', name: 'b.txt' })];
    const ctx = context(stand({ current: () => ({ kind: 'read', files: [] }), waiting: () => files }));
    Object.assign(ctx.ui, { libraryFilter: 'inbox', libraryLayout: 'grid', navSearch: '' });
    const names = [`key.txt (${GIVEN_AT}, 1 of 2)`, `key.txt (${givenAt(SINCE + 7200)})`, `key.txt (${GIVEN_AT}, 2 of 2)`, 'b.txt'];
    const section = find(renderLibrary(ctx), element => element.attributes.get('aria-label') === 'Files waiting for your yes');
    assert.deepEqual(heard(section), names.flatMap(name => [`Give it to the agent: ${name}`, `Don’t give it: ${name}`]));
    assert.deepEqual(all(section, 'article').map(card => card.attributes.get('aria-label')), names.map(name => `${name}, waiting for your yes`));
    assert.deepEqual(otherWaiting(ctx).map(file => waitingDetail(ctx, file).split(': the agent')[0]), names);
    // One that no longer waits has no place among those that do.
    const over = waiter({ id: 'file-9', name: 'key.txt', state: 'over' });
    assert.equal(givenFileCard(context(stand({ held: () => over, waiting: () => files })), NOTICE).attributes.get('aria-label'), `key.txt (${GIVEN_AT})`);
});
test('while Hatchling hasn’t said what came of an answer, that’s what is said, with nothing to answer', () => {
    const files = [waiter({ name: 'key.txt' })];
    const { ctx, tray, inbox } = asking(files);
    files[0] = waiter({ name: 'key.txt', state: 'unsure', answered: true });
    tray.step();
    assert.deepEqual([tray.stage('main'), tray.unsettled('main').length, waitingMessage(ctx), otherWaiting(ctx)], ['yes', 1, null, []]);
    assert.deepEqual([words(drawn(ctx).note), drawn(ctx).presses], ['Hatchling hasn’t said yet what came of your answer for your file. Your message waits until it does.Send without itDon’t send yet', ['Send without it', 'Don’t send yet']]);
    buttonNamed(drawn(ctx).note, 'Send without it').fire('click');
    assert.deepEqual([inbox.asked.at(-1), tray.stage('main')], [['message', 'main', 'Read it'], null]);
});
test('the message that waits, and each other file that does, is told of once wherever what needs the owner is', () => {
    const files = [waiter({ name: 'key.txt' })];
    const { ctx, tray } = asking(files);
    assert.deepEqual(waitingMessage(ctx), { id: 'files-main', chatId: 'main', title: 'Your message waits for your yes to a file', detail: `key.txt waits for your yes, and so does your message. The agent can’t reach it until then. ${WHY}` });
    files.push(waiter({ id: 'file-8', name: 'old.txt' }), waiter({ id: 'file-9', answering: true }));
    assert.deepEqual(otherWaiting(ctx).map(file => file.id), ['file-8'], 'not the one asked about, nor the one answered for');
    Object.assign(ctx, { approvals: { pending: () => [] }, state: { mode: 'live', chats: [], purchases: [], browserTasks: [], messages: [] } });
    ctx.ui.route = 'chat';
    const region = new WaitingCards(), heard = [];
    region.root.append = node => { heard.push(text(node)); };
    region.say(ctx);
    assert.deepEqual(heard, [`Your message waits for your yes to a file. key.txt waits for your yes, and so does your message. The agent can’t reach it until then. ${WHY}`, `A file waits for your yes. old.txt: the agent can’t reach it until you say yes. ${WHY}`]);
    tray.hold();
    assert.deepEqual(otherWaiting(ctx).map(file => file.id), ['file-1', 'file-8']);
    assert.deepEqual(otherWaiting({ inbox: undefined, tray: undefined }), []);
});
test('the Library shows the files that wait first, whatever its search or its list says, and Settings how many', () => {
    const files = [waiter({ name: 'key.txt' }), waiter({ id: 'file-2', name: 'b.txt', answering: true })];
    const shown = (state, ui = {}, unread = 0, isFailed = false) => {
        const inbox = stand({ current: () => state, waiting: () => files, waitingUnread: () => unread, waitingFailed: () => isFailed });
        const ctx = context(inbox);
        Object.assign(ctx.ui, { libraryFilter: 'inbox', libraryLayout: 'grid', navSearch: '', ...ui });
        return { root: renderLibrary(ctx), inbox };
    };
    for (const [state, ui, more] of [[{ kind: 'read', files: FILES }, { navSearch: 'none such' }, /No file here matches/u], [{ kind: 'failed', detail: 'It’s off.' }, {}, /It’s off\./u], [{ kind: 'read', files: [] }, {}, /No files\./u]]) {
        const { root } = shown(state, ui);
        const section = find(root, element => element.attributes.get('aria-label') === 'Files waiting for your yes');
        assert.deepEqual([text(find(section, element => element.tagName === 'h2')), lines(section)], ['Waiting for your yes', [WHY_ALL, 'Waiting for your yes. The agent can’t reach it until then.', 'Giving it to the agent…']]);
        assert.deepEqual(labels(section), ['Give it to the agent', 'Don’t give it']);
        assert.ok(cards(root)[0].attributes.get('id') === 'waiting-file-1-in-library', 'the keyboard is led to it');
        assert.match(text(root), more);
        assert.doesNotMatch(text(root), /Nothing yet/u);
    }
    const { root, inbox } = shown({ kind: 'read', files: FILES }, {}, 1);
    const lost = 'One more file that waited for your yes can’t be read now. The agent can’t reach it.';
    assert.ok(text(root).includes(`${lost} You can give the file again. Look again`));
    assert.equal(inboxSummary(inbox), `2 files, 2 KB. 2 files wait for your yes, out of the agent’s reach. ${lost}`, 'none that can’t be answered for is said to need it');
    assert.ok(text(shown({ kind: 'read', files: FILES }, {}, 2).root).includes('2 more files that waited for your yes can’t be read now. The agent can’t reach them. You can give each again. '));
    // The list itself couldn't be read: what's shown is what was last known.
    const old = shown({ kind: 'read', files: FILES }, {}, 0, true);
    assert.ok(text(old.root).includes('Hatchling couldn’t say which files wait now. Look again'));
    const reads = () => old.inbox.asked.filter(([what]) => what === 'refresh').length;
    buttonNamed(old.root, 'Look again').fire('click');
    assert.equal(reads(), 1);
    files.length = 0;
    assert.ok(text(shown({ kind: 'read', files: FILES }, {}, 0, true).root).includes('Waiting for your yesHatchling couldn’t say whether any file waits. Look again'));
    assert.match(text(shown({ kind: 'read', files: FILES }, {}, 2).root), /Waiting for your yes2 files that waited for your yes can’t be read now\. The agent can’t reach them\./u);
    const none = shown({ kind: 'read', files: [] }, {}, 1);
    assert.doesNotMatch(text(none.root), /Nothing yet/u);
    assert.match(text(none.root), /One file that waited/u);
    assert.equal(inboxSummary(shown({ kind: 'unread' }, {}, 1).inbox), 'Reading the agent’s inbox… One file that waited for your yes can’t be read now. The agent can’t reach it.');
    assert.equal(find(shown({ kind: 'read', files: FILES }).root, element => element.attributes.get('aria-label') === 'Files waiting for your yes'), undefined);
});
