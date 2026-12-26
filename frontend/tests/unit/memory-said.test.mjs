// "What you've said" on the Memory page (WO-081): the list with each day, the
// search, and what's asked before anything is deleted; and honest words for a
// list that's full, unreadable, off, empty or never read. Over a minimal DOM
// that records listeners.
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
    value = '';
    checked = false;
    classList = { add: name => this.setAttribute('class', `${this.getAttribute('class')} ${name}`) };
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) {
        this.attributes.set(name, value);
        if (name === 'value')
            this.value = value;
    }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    addEventListener(name, handler) { this.listeners.set(name, handler); }
    replaceChildren(...nodes) { this.childNodes = nodes.map(node => typeof node === 'string' ? new FakeText(node) : node); }
    querySelector() { return null; }
    set id(value) { this.setAttribute('id', value); }
    isConnected = false;
    fire(name, event = {}) { this.listeners.get(name)?.({ preventDefault() { }, stopPropagation() { }, ...event }); }
    get textContent() { return text(this); }
    set textContent(value) { this.childNodes = [new FakeText(value)]; }
    focus() { focused.push(this.getAttribute('id')); }
}
const focused = [];
let byId = () => null;
globalThis.Node = FakeNode;
globalThis.HTMLElement = FakeElement;
globalThis.requestAnimationFrame = () => 0;
globalThis.document = { createElement: tag => new FakeElement(tag), createElementNS: (namespace, tag) => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeElement('fragment'), querySelectorAll: () => [], activeElement: null, body: { classList: { contains: () => false } }, getElementById: id => byId(id), addEventListener() { } };
const { appendSaid, keepingSaid, saidLink, saidOpened, shortOf, SAID_ID } = await import('../../dist/app/features/memory/said.js');
const { renderChatHeader } = await import('../../dist/app/features/chat/chat-header.js');
const { conversationsFor } = await import('../../dist/app/features/chat/model-wait.js');
const text = node => node instanceof FakeText ? node.data : node.childNodes.map(text).join('');
const all = (node, wanted, out = []) => {
    if (node instanceof FakeElement && wanted(node))
        out.push(node);
    for (const child of node.childNodes)
        if (child instanceof FakeElement)
            all(child, wanted, out);
    return out;
};
const id = (root, wanted) => all(root, node => node.getAttribute('id') === wanted)[0];
const flush = () => new Promise(resolve => setImmediate(resolve));
const message = (n, words = `Words ${n}.`, more = {}) => ({ id: `said/${n}`, day: `Nov ${n}, 2026`, words, isPasted: false, isCut: false, chatId: 'main', ...more });
const keeping = (more = {}) => ({ isOn: true, count: 2, since: 'Nov 1, 2026', isFull: false, isSomeUnread: false, ...more });
const found = (messages, more = {}) => ({ find: '', count: messages.length, messages, hasMore: false, ...more });
/** A page over a port that says `says`: what's asked of it, what's asked of the owner, and what they're told. */
function page(says = {}) {
    const state = { listed: 'read', detail: '', keeping: keeping(), found: found([message(2), message(1)]), wanted: '', alike: null, isDownloading: false, answer: { ok: true, message: 'Done.' }, ...says };
    const asked = [], questions = [], toasts = [];
    const does = name => (...what) => { asked.push([name, ...what]); return Promise.resolve(state.answer); };
    const port = { listed: () => state.listed, detail: () => state.detail, keeping: () => state.keeping, found: () => state.found, wanted: () => state.wanted, alike: () => state.alike, isDownloading: () => state.isDownloading, opened: does('opened'), left: does('left'), measure: does('measure'), retry: does('retry'), find: does('find'), more: does('more'), forget: does('forget'), forgetAll: does('forget_all'), keep: does('keep'), download: does('download') };
    const ctx = {
        delivery: { connection: { kind: says.connection ?? 'ready', detail: '' } }, state: { mode: 'live', chats: [] }, ui: { saidFind: says.typed ?? '', navOpen: false }, whatYouSaid: port,
        render: () => { asked.push(['drawn']); }, toast: (words, isError) => { toasts.push([words, isError]); }, navigate() { },
        dialogs: { confirm: (title, body, yes, options) => questions.push({ title, body, yes, options }) },
        conversations: { start: (...what) => { asked.push(['start', ...what]); return Promise.resolve(state.answer); } },
    };
    const draw = () => { const root = new FakeElement('div'); appendSaid(ctx, root); return root; };
    return { state, asked, questions, toasts, ctx, draw, root: draw() };
}
const rows = root => all(root, node => (node.getAttribute('class') ?? '') === 'said-message');
test('each message has its day, its words and a way to delete it', () => {
    const { root } = page({ found: found([message(3, 'Said by me.'), message(2, 'From a page.', { isPasted: true, isCut: true, chatId: 'chat-9' })]) });
    assert.equal(text(id(root, SAID_ID)), 'What you’ve said');
    assert.deepEqual(rows(root).map(text), ['Nov 3, 2026Said by me.Delete', 'Nov 2, 2026 · In a side chat · Pasted, so perhaps someone else’s words · Only its start and end are keptFrom a page.Delete']);
    assert.equal(id(root, 'said-forget-said/3').getAttribute('aria-label'), 'Delete: Said by me.');
    assert.match(text(root), /2 messages, from Nov 1, 2026 on\./u);
    // A name that's long is cut between characters, and what's hidden in it shows.
    const long = page({ found: found([message(1, `${'x'.repeat(59)}🦉 and on\u202e`), message(2, 'a\u202eb\nc')]) }).root;
    assert.equal(id(long, 'said-forget-said/1').getAttribute('aria-label'), `Delete: ${'x'.repeat(59)}🦉…`);
    assert.match(id(long, 'said-forget-said/2').getAttribute('aria-label'), /^Delete: a⟨U\+202E⟩b c$/u);
});
test('with side chats, each message says which chat it was sent in, by the name the owner gave it', () => {
    const made = page({ found: found([message(3, 'c', { chatId: 'chat-2' }), message(2, 'b', { chatId: 'chat-1' }), message(1, 'a')]) });
    const said = () => rows(made.draw()).map(text);
    // One chat, as it was: nothing says so. One that can't be named is still not the main one.
    assert.deepEqual(said(), ['Nov 3, 2026 · In a side chatcDelete', 'Nov 2, 2026 · In a side chatbDelete', 'Nov 1, 2026aDelete']);
    assert.match(text(made.root), /Your own messages from the chat, kept/u);
    made.ctx.sideChats = {};
    made.ctx.state.chats = [{ id: 'main', title: 'Main chat' }, { id: 'chat-1', title: '<b>Taxes</b>' }];
    assert.deepEqual(said(), ['Nov 3, 2026 · In a side chatcDelete', 'Nov 2, 2026 · In “<b>Taxes</b>”bDelete', 'Nov 1, 2026 · In the main chataDelete']);
    assert.equal(all(made.draw(), node => node.tagName === 'b').length, 0);
    assert.match(text(made.draw()), /Your own messages from your chats, kept/u);
});
test('what Hatchling sent is only ever text on the page', () => {
    const { root } = page({ found: found([message(1, '<img src=x onerror=alert(1)>')]) });
    assert.equal(all(root, node => node.tagName === 'img').length, 0);
    assert.match(text(root), /<img src=x onerror=alert\(1\)>/u);
});
test('a message is deleted only once the owner says so, told what that can’t take back, and once', async () => {
    const made = page();
    const press = root => id(root, 'said-forget-said/2').fire('click');
    press(made.root);
    assert.deepEqual(made.asked, [], 'asked first');
    const { title, body, options, yes } = made.questions[0];
    assert.equal(title, 'Delete this message?');
    assert.equal(body, 'It’s deleted for good, and the agent can’t find it again. It can’t take back what the model already read in the conversation that’s open, or what’s in an older backup.');
    assert.deepEqual([options.danger, options.label, text(options.detail)], [true, 'Delete', 'Words 2.']);
    yes();
    assert.deepEqual(made.asked, [['drawn'], ['forget', 'said/2']]);
    assert.equal(id(made.draw(), 'said-forget-said/2').getAttribute('aria-disabled'), 'true');
    yes();
    assert.equal(made.asked.filter(([what]) => what === 'forget').length, 1, 'a second press sends no second one');
    await flush();
    assert.deepEqual(made.toasts, [['Done.', false]]);
    assert.equal(id(made.draw(), 'said-forget-said/2').getAttribute('aria-disabled'), 'false');
    // The keyboard goes on to the next, or the one before the last, or the heading.
    assert.equal(id(made.root, 'said-forget-said/2').getAttribute('data-focus-next'), `said-forget-said/1 ${SAID_ID}`);
    assert.equal(id(made.root, 'said-forget-said/1').getAttribute('data-focus-next'), `said-forget-said/2 ${SAID_ID}`);
    assert.equal(id(page({ found: found([message(1)]) }).root, 'said-forget-said/1').getAttribute('data-focus-next'), SAID_ID);
    // Not done, it's said as an error.
    const not = page({ answer: { ok: false, message: 'It may still be kept.' } });
    press(not.root);
    not.questions[0].yes();
    await flush();
    assert.deepEqual(not.toasts, [['It may still be kept.', true]]);
});
test('everything is deleted only after a question, which says it’s all of it', async () => {
    const made = page({ typed: 'wrench' });
    id(made.root, 'said-forget-all').fire('click');
    assert.deepEqual(made.asked, []);
    const { title, body, options, yes } = made.questions[0];
    assert.equal(title, 'Delete everything you’ve said?');
    assert.match(body, /^All of your messages kept here are deleted for good, not only those you see now\. It can’t take back what the model already read.*older backup\.$/u);
    assert.deepEqual([options.danger, options.label], [true, 'Delete everything']);
    yes();
    await flush();
    assert.deepEqual([made.asked, made.toasts, made.ctx.ui.saidFind], [[['forget_all'], ['drawn']], [['Done.', false]], '']);
    const not = page({ typed: 'wrench', answer: { ok: false, message: 'Some may still be kept.' } });
    id(not.root, 'said-forget-all').fire('click');
    not.questions[0].yes();
    await flush();
    assert.deepEqual([not.toasts, not.ctx.ui.saidFind], [[['Some may still be kept.', true]], 'wrench']);
});
const switchOf = root => all(root, node => node.getAttribute('role') === 'switch')[0];
test('the switch says it deletes before it does, and Cancel leaves it as it was', async () => {
    const made = page({ typed: 'x' });
    const toggle = switchOf(made.root);
    assert.match(text(made.root), /Off, everything listed here is deleted\./u);
    toggle.checked = false;
    toggle.fire('change');
    assert.deepEqual(made.asked, []);
    const { title, body, options, yes } = made.questions[0];
    assert.equal(title, 'Stop keeping what you write?');
    assert.match(body, /^Everything you’ve said is deleted for good, and what you write from now on isn’t kept for later\. It can’t take back/u);
    assert.deepEqual([options.label, options.danger], ['Turn off and delete', true]);
    options.cancelled();
    assert.deepEqual(made.asked, [['drawn']], 'drawn as it was, and nothing sent');
    yes();
    await flush();
    assert.deepEqual([made.asked.slice(1), made.ctx.ui.saidFind, made.toasts], [[['keep', false], ['drawn']], '', [['Done.', false]]]);
    // Turned on, there's nothing to ask.
    const off = page({ keeping: keeping({ isOn: false, count: 0 }), found: found([]) });
    const on = switchOf(off.root);
    on.checked = true;
    on.fire('change');
    await flush();
    assert.deepEqual([off.questions, off.asked[0]], [[], ['keep', true]]);
});
test('none, off, full and unreadable are each said as what they are', () => {
    const none = text(page({ keeping: keeping({ count: 0, since: null }), found: found([]) }).root);
    assert.match(none, /Nothing yet\.What you write in the chat from now on is listed here\./u);
    const off = page({ keeping: keeping({ isOn: false, count: 0, since: null }), found: found([]) });
    assert.match(text(off.root), /Nothing is kept\.It’s off\. Turn it on/u);
    assert.equal(id(off.root, 'said-forget-all'), undefined);
    // None can be read: they're there, and can only be deleted.
    const unread = page({ keeping: keeping({ count: 0, since: null, isSomeUnread: true }), found: found([]) });
    assert.match(text(unread.root), /Some may still be here that can’t be listed\. “Delete everything” deletes those too\./u);
    assert.doesNotMatch(text(unread.root), /Nothing yet/u);
    assert.ok(id(unread.root, 'said-forget-all'));
    assert.equal(id(unread.root, 'said-download'), undefined);
    assert.equal(keepingSaid(keeping({ isFull: true })), '2 messages, from Nov 1, 2026 on. There was no more room, so the oldest were deleted.');
    assert.equal(keepingSaid(keeping({ count: 1, since: null })), '1 message.');
    assert.equal(keepingSaid(keeping({ count: null, isSomeUnread: true }), false), 'Some may be there that can’t be listed.');
});
test('a deletion of all that wasn’t finished can be asked again, on and off', async () => {
    for (const isOn of [true, false]) {
        const made = page({ answer: { ok: false, message: 'Not all of it.' } });
        id(made.root, 'said-forget-all').fire('click');
        made.questions[0].yes();
        await flush();
        assert.deepEqual(made.toasts, [['Not all of it.', true]]);
        // What's read again then, and after a reload: none listed, and some may be left.
        Object.assign(made.state, { keeping: keeping({ isOn, count: 0, since: null, isSomeUnread: true }), found: found([]), answer: { ok: true, message: 'Done.' } });
        const again = made.draw();
        assert.doesNotMatch(text(again), /Nothing yet|Nothing is kept/u);
        assert.match(text(again), /Some may still be here that can’t be listed\./u);
        id(again, 'said-forget-all').fire('click');
        assert.equal(made.questions.length, 2);
        made.questions[1].yes();
        await flush();
        assert.deepEqual(made.asked.filter(([what]) => what === 'forget_all').length, 2);
        assert.deepEqual(made.toasts[1], ['Done.', false]);
    }
});
test('a list that wasn’t read is never said to be empty', async () => {
    const unread = text(page({ listed: 'unread', keeping: null, found: null }).root);
    assert.match(unread, /Loading your messages/u);
    const failed = page({ listed: 'failed', detail: 'No answer came.', keeping: null, found: null });
    assert.match(text(failed.root), /What you’ve said couldn’t be readNo answer came\./u);
    id(failed.root, 'said-retry').fire('click');
    await flush();
    assert.deepEqual(failed.asked[0], ['retry']);
    // What was read before stays, said to be that.
    const last = text(page({ listed: 'failed', detail: 'No answer came.' }).root);
    assert.match(last, /No answer came\. This is what was last read\./u);
    assert.match(last, /Words 2\./u);
    const none = page({ listed: 'off', keeping: null, found: null });
    assert.match(text(none.root), /Hatchling keeps nothing you’ve said on this install\./u);
    assert.equal(switchOf(none.root), undefined);
    for (const words of [unread, last, text(failed.root), text(none.root)])
        assert.doesNotMatch(words, /Nothing yet|Nothing is kept/u);
    // With no connection the top of the page says why, once.
    const lost = page({ connection: 'offline', listed: 'failed', detail: 'No answer came.' });
    assert.doesNotMatch(text(lost.root), /couldn’t be read/u);
    assert.equal(rows(lost.root).length, 2);
    // The demo keeps none, and says nothing of it.
    const demo = page();
    demo.ctx.whatYouSaid = undefined;
    assert.equal(text(demo.draw()), '');
});
test('what’s typed is looked for once the owner pauses, and what’s found is said', (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const made = page();
    const field = id(made.root, 'memory-said-find');
    assert.equal(field.getAttribute('aria-label'), 'Search what you’ve said');
    for (const typed of ['w', 'wr', 'wrench']) {
        field.value = typed;
        field.fire('input');
        t.mock.timers.tick(100);
    }
    assert.deepEqual([made.asked, made.ctx.ui.saidFind], [[], 'wrench']);
    // A word still being put together isn't looked for: the page drawn anew would lose it.
    field.value = 'wrenchか';
    field.fire('input', { isComposing: true });
    assert.equal(made.ctx.ui.saidFind, 'wrench');
    t.mock.timers.tick(250);
    assert.deepEqual(made.asked, [['find', 'wrench']]);
    field.fire('compositionend');
    t.mock.timers.tick(250);
    assert.deepEqual(made.asked.at(-1), ['find', 'wrenchか']);
    const status = root => all(root, node => node.getAttribute('role') === 'status' && node.getAttribute('class') === 'sr-only')[0];
    const shown = (says, root = Object.assign(made.state, says) && made.draw()) => { t.mock.timers.tick(100); return [text(all(root, node => node.getAttribute('class') === 'muted said-found')[0]), text(status(root))]; };
    assert.deepEqual(shown({ wanted: 'wrench' }), ['Searching…', ''], 'those of before aren’t said to have the words');
    assert.equal(all(made.draw(), node => node.getAttribute('class') === 'said-list')[0].getAttribute('aria-busy'), 'true');
    assert.deepEqual(shown({ found: found([message(1)], { find: 'wrench' }) }), ['1 message has these words.', '1 message has these words.']);
    assert.deepEqual(shown({ found: found([message(1)], { find: 'wrench', count: 40 }) }), ['40 messages have these words.', '40 messages have these words.']);
    assert.deepEqual(shown({ found: found([], { find: 'wrench' }) }), ['None of your messages has these words.', 'None of your messages has these words.']);
    assert.deepEqual(shown({ wanted: 'x', listed: 'failed' }), ['', ''], 'one that couldn’t be read isn’t still under way');
    // The same place each time: a new one with its words in it isn't read out.
    assert.equal(status(made.draw()), status(made.draw()));
});
test('a long message shows a part, around what was looked for, and all of it at a press', () => {
    const words = `${'a '.repeat(400)}torque wrench ${'b '.repeat(400)}`;
    assert.equal(shortOf('short', 'x'), 'short');
    assert.equal(shortOf(words, ''), `${words.slice(0, 420)}…`);
    const around = shortOf(words, 'nowhere WRENCH');
    assert.match(around, /^….*torque wrench.*…$/u);
    assert.equal(around.length, 422);
    assert.equal(shortOf(`${'a'.repeat(500)}🦉end`, 'end').at(-1), 'd', 'to the end, nothing is left out after it');
    // Never half a character.
    for (const text of [`${'a'.repeat(419)}🦉${'b'.repeat(50)}`, `${'a'.repeat(400)}🦉${'b'.repeat(119)}wrench${'c'.repeat(600)}`])
        assert.doesNotMatch(shortOf(text, 'wrench'), /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u);
    const made = page({ found: found([message(1, words)]) });
    const more = root => id(root, 'said-more-said/1');
    assert.deepEqual([text(more(made.root)), more(made.root).getAttribute('aria-expanded')], ['Show all of it', 'false']);
    more(made.root).fire('click');
    const open = made.draw();
    assert.ok(text(open).includes(words));
    assert.deepEqual([text(more(open)), more(open).getAttribute('aria-expanded')], ['Show less', 'true']);
    more(open).fire('click');
    assert.ok(!text(made.draw()).includes(words));
    // Opened, and the page opened again: short once more.
    more(made.root).fire('click');
    made.ctx.ui.saidFind = 'x';
    saidOpened(made.ctx);
    assert.deepEqual([made.asked.at(-1), made.ctx.ui.saidFind, text(made.draw()).includes(words)], [['opened'], '', false]);
});
test('the rest of the list is a press away, and a download says how it went', async () => {
    const made = page({ found: found([message(2)], { count: 2, hasMore: true }) });
    id(made.root, 'said-show-more').fire('click');
    await flush();
    assert.deepEqual([made.asked, made.toasts], [[['more']], []]);
    assert.equal(id(page().root, 'said-show-more'), undefined);
    const lost = page({ found: found([message(2)], { hasMore: true }), answer: { ok: false, message: 'Not read.' } });
    id(lost.root, 'said-show-more').fire('click');
    await flush();
    assert.deepEqual(lost.toasts, [['Not read.', true]]);
    id(made.root, 'said-download').fire('click');
    await flush();
    assert.deepEqual([made.asked.at(-1), made.toasts], [['download'], [['Done.', false]]]);
    const busy = page({ isDownloading: true, answer: { ok: true, message: '' } });
    const button = id(busy.root, 'said-download');
    assert.deepEqual([text(button), button.getAttribute('aria-disabled')], ['Getting it ready…', 'true']);
    button.fire('click');
    await flush();
    assert.deepEqual(busy.toasts, [], 'a second press says nothing');
});
test('what stayed when a memory was forgotten is said, with those Hatchling named to look at', () => {
    const said = alike => { const note = all(page({ alike }).root, node => (node.getAttribute('class') ?? '').includes('said-alike'))[0]; return text(note.childNodes[0]); };
    assert.equal(said({ count: 1, messages: [] }), '1 message that mentions what you just forgot, or a part of it, is still kept. Search for it below.');
    assert.equal(said({ count: 3, messages: [] }), '3 messages that mention what you just forgot, or a part of it, are still kept. Search for them below.');
    assert.equal(said({ count: 1, messages: [message(1)] }), '1 message that mentions what you just forgot, or a part of it, is still kept.');
    assert.equal(said({ count: 2, messages: [message(1)] }), '2 messages that mention what you just forgot, or a part of it, are still kept. The newest one is here: search for the other below.');
    assert.equal(said({ count: 12, messages: [message(2), message(1)] }), '12 messages that mention what you just forgot, or a part of it, are still kept. The newest 2 are here: search for the others below.');
    // Each can be deleted right there, and has a name of its own beside the same one in the list.
    const made = page({ alike: { count: 2, messages: [message(2), message(1)] } });
    assert.equal(rows(made.root).length, 4);
    const ids = all(made.root, node => node.getAttribute('id') !== null).map(node => node.getAttribute('id'));
    assert.equal(new Set(ids).size, ids.length);
    id(made.root, 'said-forget-alike-said/2').fire('click');
    made.questions[0].yes();
    assert.deepEqual(made.asked.at(-1), ['forget', 'said/2']);
});
test('the top of the page leads there, past a long list of memories', () => {
    const made = page();
    const link = saidLink(made.ctx);
    assert.equal(text(link), 'What you’ve said: 2 messages');
    byId = wanted => id(made.root, wanted) ?? null;
    link.fire('click');
    assert.deepEqual(focused.splice(0), [SAID_ID]);
    byId = () => null;
    assert.equal(text(saidLink(page({ keeping: null }).ctx)), 'What you’ve said');
    assert.equal(saidLink(page({ listed: 'off' }).ctx), null);
    assert.equal(saidLink({}), null);
});
const chat = { id: 'main', title: 'Main', channelId: null, archived: false };
const ways = root => all(id(root, 'chat-new-ways') ? root : new FakeElement('div'), node => node.getAttribute('class') === 'menu-item-label').map(text);
const way = (root, label) => all(root, node => node.tagName === 'button' && text(node) === label)[0];
test('a new conversation starts at a press, and one that deletes what was written in the last asks first', async () => {
    const made = page();
    const head = renderChatHeader(made.ctx, chat);
    id(head, 'chat-new-conversation').fire('click');
    assert.deepEqual([made.asked, made.questions], [[['start', 'main']], []]);
    assert.deepEqual(ways(head), ['New conversation', 'New, and delete what I wrote here']);
    way(head, 'New conversation').fire('click');
    assert.deepEqual(made.asked.splice(0), [['start', 'main'], ['start', 'main']]);
    way(head, 'New, and delete what I wrote here').fire('click');
    assert.deepEqual(made.asked, []);
    const { body, options, yes } = made.questions[0];
    assert.equal(body, 'What you wrote in this conversation is deleted for good, so the agent can’t find it later. What of it was waiting to be read for your memory tonight is dropped too. Memories already kept from it stay, and an older backup still has it.');
    assert.deepEqual([options.label, options.danger], ['Delete and start new', true]);
    yes();
    await flush();
    assert.deepEqual([made.asked, made.toasts], [[['start', 'main', undefined, true]], []]);
    const not = page({ answer: { ok: false, message: 'It may still be kept.' } });
    way(renderChatHeader(not.ctx, chat), 'New, and delete what I wrote here').fire('click');
    not.questions[0].yes();
    await flush();
    assert.deepEqual(not.toasts, [['It may still be kept.', true]]);
});
test('with no connection, what was asked is still told whole, so the answer can say what may still be kept', async () => {
    const asked = [];
    const port = conversationsFor({ delivery: { connection: { kind: 'offline' } } }, { start: async (...what) => { asked.push(what); return { ok: false, message: 'No.' }; } });
    await port.start('main', undefined, true);
    assert.deepEqual(asked, [['main', undefined, true]]);
});
test('the way that deletes isn’t offered where it’s known that nothing is kept', () => {
    for (const [says, count] of [[{ listed: 'unread', keeping: null }, 2], [{ listed: 'failed' }, 2], [{ listed: 'off', keeping: null }, 0], [{ keeping: keeping({ isOn: false, count: 0 }) }, 0]])
        assert.equal(ways(renderChatHeader(page(says).ctx, chat)).length, count, JSON.stringify(says));
    const demo = page();
    demo.ctx.whatYouSaid = undefined;
    assert.equal(ways(renderChatHeader(demo.ctx, chat)).length, 0);
});
