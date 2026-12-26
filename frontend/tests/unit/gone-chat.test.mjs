// What the owner had written in a side chat as it was deleted, by the app's own
// steps: it's given to them whatever they did before the page was drawn again.
import test from 'node:test';
import assert from 'node:assert/strict';
class FakeNode {
}
globalThis.innerWidth = 1400;
globalThis.Node = FakeNode;
globalThis.document = { getElementById: () => null, querySelector: () => null, activeElement: null, body: null };
const { App } = await import('../../dist/app/app/controller.js');
const { ComposerDrafts } = await import('../../dist/app/features/chat/drafts.js');
const { ChatDelivery } = await import('../../dist/app/features/chat/delivery.js');
const chat = (id, title) => ({ id, title, archived: false, channelId: null });
const MAIN = chat('main', 'Main'), TAXES = chat('chat-taxes', 'Taxes'), GARDEN = chat('chat-garden', 'Garden');
const settle = () => new Promise(resolve => setImmediate(resolve));
/** The app at "Taxes", with `draft` in its box, as far as its chats go. What's sent waits for `answer`. */
function app(t, { draft = '', isDemo = false } = {}) {
    let chats = [MAIN, TAXES, GARDEN], gone = [];
    const answers = [], ready = { kind: 'ready', detail: '' };
    const adapter = {
        getSnapshot: () => ({ chats, messages: [] }), subscribe: () => () => undefined,
        chatSession: { getSnapshot: () => ({ connection: ready, histories: {} }), subscribe: () => () => undefined, send: () => new Promise(resolve => { answers.push(resolve); }) },
        sideChats: isDemo ? undefined : { mayHave: () => false, gone: () => gone.splice(0) },
    };
    const delivery = new ChatDelivery(adapter, () => undefined);
    t.after(() => { delivery.dispose(); });
    const toasts = [], ui = { route: 'settings', chatId: TAXES.id, draft, attachmentNames: [], recentChatIds: [TAXES.id] };
    const made = Object.assign(Object.create(App.prototype), { adapter, delivery, drafts: new ComposerDrafts(), ui, toast: said => toasts.push(said) });
    made.saveComposer();
    return {
        made, ui, delivery, toasts,
        answer: async (outcome) => { answers.shift()(outcome); await settle(); },
        send: async (text) => { assert.equal(delivery.enqueue(TAXES.id, text, []), true); await settle(); },
        /** It isn't there any more, `isTold`: as another device deleted it. */
        goes: (isTold = true) => { chats = [MAIN, GARDEN]; gone = isTold ? [{ id: TAXES.id, title: TAXES.title, isOwn: false }] : []; },
    };
}
test('a draft in a chat deleted elsewhere is given back, whatever was pressed before the page was drawn', (t) => {
    const ways = {
        'nothing': () => undefined,
        'the main chat': ({ made }) => { made.selectChat('main'); },
        'another side chat, and then the main one': ({ made }) => { made.selectChat(GARDEN.id); made.selectChat('main'); },
        'its own name': ({ made }) => { made.selectChat(TAXES.id); },
        'another page': ({ made }) => { made.saveComposer(); },
        'a key': ({ made, ui }) => { ui.draft = 'And then'; made.saveComposer(); },
    };
    for (const [way, press] of Object.entries(ways)) {
        const it = app(t, { draft: way === 'a key' ? 'And the' : 'And then' });
        it.goes();
        press(it);
        assert.equal(it.delivery.hasDrafts, true, `${way}: leaving the page would lose it`);
        assert.deepEqual(it.made.letGo().map(({ title, left }) => [title, left]), [['Taxes', { unsent: 'And then', unsure: '' }]], way);
        assert.deepEqual([it.ui.draft, it.made.drafts.read(TAXES.id).text, it.delivery.hasDrafts], ['', '', false], `${way}: it's in the dialog alone now`);
        assert.notEqual(it.ui.chatId, TAXES.id);
        it.made.saveComposer();
        assert.deepEqual([it.made.letGo(), it.delivery.hasDrafts], [[], false], way);
    }
});
test('a chat the owner deleted takes what was written in it along, drawn before or after', (t) => {
    for (const isDrawn of [true, false]) {
        const it = app(t, { draft: 'And then' });
        it.goes(false);
        if (isDrawn)
            it.made.selectChat('main');
        assert.deepEqual(it.made.letGo(), []);
        it.made.forgetChat(TAXES.id);
        it.made.saveComposer();
        assert.deepEqual([it.ui.draft, it.made.drafts.read(TAXES.id).text, it.delivery.hasDrafts, it.ui.recentChatIds.includes(TAXES.id)], ['', '', false, false]);
    }
    // The demo doesn't say that one went.
    const demo = app(t, { draft: 'And then', isDemo: true });
    demo.goes();
    demo.made.letGo();
    demo.made.saveComposer();
    assert.deepEqual([demo.ui.draft, demo.delivery.hasDrafts], ['', false]);
});
test('what a chat that stays is written in is let go of by nothing', (t) => {
    for (const isDemo of [true, false]) {
        const it = app(t, { draft: 'And then', isDemo });
        assert.deepEqual([it.made.letGo(), it.ui.draft], [[], 'And then']);
        it.made.forgetChat(GARDEN.id);
        assert.equal(it.ui.draft, 'And then');
    }
});
test('a message on its way as its chat is deleted, or not confirmed, isn’t said to be unsent', async (t) => {
    for (const [outcome, unsent, unsure] of [
        [null, 'Then the rent\n\nAnd then', 'Pay the bill'],
        [{ state: 'unknown', detail: '' }, 'Then the rent\n\nAnd then', 'Pay the bill'],
        [{ state: 'rejected', detail: 'No.' }, 'Pay the bill\n\nThen the rent\n\nAnd then', ''],
        [{ state: 'accepted', messageId: 'm-1' }, 'And then', 'Then the rent'],
    ]) {
        const it = app(t, { draft: 'And then' });
        await it.send('Pay the bill');
        await it.send('Then the rent');
        if (outcome !== null)
            await it.answer(outcome);
        it.goes();
        assert.deepEqual(it.made.letGo().map(({ left }) => left), [{ unsent, unsure }], outcome?.state ?? 'on its way');
    }
});
