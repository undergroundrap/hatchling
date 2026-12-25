// What the owner sends while a choice of a model is on its way: over the whole
// live adapter, the outbox and a broker whose answers wait to be given.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME } from '../../dist/app/adapters/live/fixtures.js';
import { chipChoices, chipSays } from '../../dist/app/features/chat/model-chip.js';
import { ChatDelivery } from '../../dist/app/features/chat/delivery.js';
import { changingTo, conversationsFor, waitForModel, whySentBack } from '../../dist/app/features/chat/model-wait.js';
import { modelAsked, SETTLED_MS } from '../../dist/app/features/settings/model-asking.js';
const LOCAL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], server: 'first', servers: [{ label: 'first', endpoint: 'http://127.0.0.1:11434/v1', name: 'gemma4:12b' }, { label: 'router', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }] };
const model = more => ({ result: 'model', model: { ...LOCAL, ...more } }), REFUSED = { result: 'refused', reason: 'bad_request' };
const settle = async () => {
    for (let i = 0; i < 12; i++)
        await new Promise(resolve => setImmediate(resolve));
};
/** The actions that change the model, start the agent, or are a call's. */
const LOOKED_AT = /^(read_model|set_model|set_model_reasoning|switch_model_server|send_message|keep_going|start_call|call_sound|end_call|new_conversation)$/u;
async function connected(t, ...sides) {
    let handlers, seq = 0, told = 0;
    const asked = [], toasts = [], back = [], drafts = new Map();
    const transport = {
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
        send: (text) => {
            const frame = JSON.parse(text);
            if (frame.type === 'action' && LOOKED_AT.test(frame.action.action))
                asked.push(frame);
            else if (frame.action?.action === 'manage_chats')
                queueMicrotask(() => handlers.received(JSON.stringify({ type: 'action_result', request_id: frame.request_id, result: { result: 'chats', outcome: { result: 'listed', chats: sides.map(chat_id => ({ chat_id, title: chat_id.slice(5), opened_at: 1790000000, memory: 'shared' })) } } })));
        },
    };
    const sound = { open: heard => { sound.heard = heard; return Promise.resolve('open'); }, close() { }, play() { }, mute() { }, unmute: () => Promise.resolve('open'), hush() { }, level: () => 0 };
    const adapter = new LiveAdapter(transport, 'test-ui', undefined, sound);
    const open = () => { handlers.opened(); handlers.received(JSON.stringify(SAMPLE_WELCOME)); };
    /** Answers the first `action` that waits, which must be the first of all unless `isAnywhere`. */
    const answer = async (action, result) => {
        assert.equal(asked[0]?.action.action, action);
        handlers.received(JSON.stringify({ type: 'action_result', request_id: asked.shift().request_id, result }));
        await settle();
    };
    open();
    await settle();
    await answer('read_model', model());
    const delivery = new ChatDelivery(adapter, () => { });
    const ui = { route: 'chat', chatId: 'main', draft: '', attachmentNames: [] };
    const ctx = { adapter, delivery, ui, model: adapter.model, toast: (message, isFailed) => { toasts.push([message, isFailed]); }, render() { }, openSettings() { }, dialogs: { confirm: (title, description, confirmed) => { confirmed(); } },
        recoverComposer: (chatId, text, files) => {
            back.push([chatId, text, files]);
            drafts.set(chatId, text);
            if (chatId === ui.chatId) {
                ui.draft = text;
                ui.attachmentNames = files;
            }
        } };
    const event = body => { handlers.received(JSON.stringify({ type: 'event', seq: ++told, ts: '2026-12-23T09:00:00Z', body })); return settle(); };
    const said = { spoken: [], get textContent() { return this.spoken.at(-1) ?? ''; }, set textContent(words) { this.spoken.push(words); } };
    let draws = 0;
    const stop = waitForModel(ctx, said, () => { draws++; });
    t.after(() => { stop(); delivery.dispose(); adapter.dispose(); });
    return {
        adapter, delivery, ui, ctx, toasts, back, answer, said, event, sides, drafts,
        changed: (...now) => { sides.splice(0, sides.length, ...now); return event({ kind: 'chats_changed' }); },
        started: (chat_id = 'local') => event({ kind: 'chat_message', chat_id, message_id: `new-${told}`, author: 'system', text: 'New conversation. The agent is given nothing said before this.' }), sound, open, draws: () => draws,
        pick: label => chipChoices(ctx, adapter.model, adapter.model.current().model, 'gemma4:12b').find(row => row.label === label).action(),
        send: (text) => { assert.equal(delivery.enqueue(ui.chatId, text, []), true); ui.draft = ''; return settle(); },
        drop: async () => { asked.length = 0; handlers.closed('The network went away.'); await settle(); },
        went: () => asked.filter(({ action }) => action.action === 'send_message').map(({ action }) => [action.chat_id, action.text]),
        sent: () => asked.map(({ action }) => action.text ?? action.name ?? action.action),
        accept: () => answer('send_message', { result: 'message_accepted', message_id: `m-${++seq}` }),
    };
}
test('a message sent before the model is read waits for the choice, then goes by itself, once', async (t) => {
    const { pick, send, sent, answer, accept, delivery, said, adapter, draws } = await connected(t);
    pick('qwen3.5:9b');
    assert.equal(changingTo(modelAsked(adapter.model)), 'Changing to qwen3.5:9b…');
    assert.equal(draws(), 1, 'the chip shows it at once');
    const chip = () => chipSays(adapter.model.current().model, 'gemma4:12b', null, modelAsked(adapter.model));
    assert.deepEqual(chip(), { words: 'Changing to qwen3.5:9b…', title: 'Your next message waits until the model has changed.' });
    await send('Hello');
    assert.deepEqual(sent(), ['read_model']);
    assert.equal(delivery.entries('main')[0].phase, 'queued', 'it isn\'t said to be on its way');
    await answer('read_model', model());
    assert.deepEqual(sent(), ['qwen3.5:9b'], 'nor does it go before the choice is taken');
    await answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.deepEqual(sent(), ['Hello']);
    assert.equal(chip().words, 'gemma4:12b');
    await accept();
    delivery.sync();
    await settle();
    assert.deepEqual(sent(), []);
    assert.deepEqual(said.spoken, ['Changing to qwen3.5:9b… What you send meanwhile waits for it.', ''], 'said once');
});
test('two messages sent meanwhile go in order, once each, for a level and a switch too', async (t) => {
    for (const [label, asks, taken, words] of [['High', ['read_model', 'set_model_reasoning'], { reasoning_chosen: 'high' }, 'gemma4:12b · high'], ['glm, hosted at openrouter.ai', ['switch_model_server'], { server: 'router' }, 'glm']]) {
        const { pick, send, sent, answer, accept, adapter } = await connected(t);
        pick(label);
        assert.equal(changingTo(modelAsked(adapter.model)), `Changing to ${words}…`);
        await send('First');
        await send('Second');
        assert.deepEqual(sent(), [asks[0]]);
        for (const ask of asks)
            await answer(ask, ask === 'read_model' ? model() : model(taken));
        assert.deepEqual(sent(), ['First']);
        await accept();
        assert.deepEqual(sent(), ['Second']);
        await accept();
        assert.deepEqual(sent(), []);
    }
});
test('a choice that isn\'t taken sends nothing: the words are back in the box, in order, with why', async (t) => {
    const elsewhere = 'Nothing was sent: the model or its server was changed somewhere else. Settings shows how it is now.';
    for (const [answers, why] of [[[model(), REFUSED], /model/u], [[model({ server: 'router' })], elsewhere], [[REFUSED], /Nothing was sent\. This connection may not/u]]) {
        const { pick, send, sent, answer, back, ctx, ui, delivery, toasts, accept } = await connected(t);
        pick('qwen3.5:9b');
        await send('First');
        await send('Second');
        await answer('read_model', answers[0]);
        if (answers.length > 1)
            await answer('set_model', answers[1]);
        assert.deepEqual([sent(), back, delivery.count('main')], [[], [['main', 'First\n\nSecond', []]], 0]);
        const said = whySentBack(ctx);
        assert.ok(said.startsWith('Your message is back here, unsent: your change of model wasn’t confirmed. '));
        assert.ok(said.endsWith(toasts.at(-1)[0]));
        assert.match(said, why instanceof RegExp ? why : new RegExp(why, 'u'));
        // Sent again, it goes: and the box is empty, so there's nothing to say of it.
        await send(ui.draft);
        assert.deepEqual(sent(), ['First\n\nSecond']);
        assert.equal(whySentBack(ctx), null);
        ui.draft = 'Another';
        assert.equal(whySentBack(ctx), null, 'nor is it said of what\'s written next');
        await accept();
    }
});
test('a connection lost meanwhile ends the wait, and nothing goes by itself once it\'s back', async (t) => {
    for (const step of ['read_model', 'set_model']) {
        const { pick, send, sent, answer, back, drop, adapter, open, ctx, delivery } = await connected(t);
        pick('qwen3.5:9b');
        await send('Hello');
        if (step === 'set_model')
            await answer('read_model', model());
        await drop();
        assert.deepEqual([back, modelAsked(adapter.model)], [[['main', 'Hello', []]], null], step);
        assert.match(whySentBack(ctx), /^Your message is back here, unsent/u);
        await delivery.reconnect();
        open();
        await settle();
        assert.deepEqual(sent(), ['read_model']);
    }
});
test('an answer that never comes ends it too, and a late one sends nothing', async (t) => {
    const { pick, send, sent, answer, back, adapter, toasts } = await connected(t);
    t.mock.timers.enable({ apis: ['setTimeout'] });
    pick('qwen3.5:9b');
    await send('Hello');
    t.mock.timers.tick(SETTLED_MS - 1);
    await settle();
    assert.notEqual(modelAsked(adapter.model), null);
    t.mock.timers.tick(1);
    await settle();
    assert.deepEqual([modelAsked(adapter.model), back, toasts.length], [null, [['main', 'Hello', []]], 1]);
    await answer('read_model', model());
    assert.deepEqual(sent(), [], 'the choice isn\'t sent any more');
    // Sent, and not answered: it may have been taken, and the owner is told that it isn't known.
    pick('qwen3.5:9b');
    await answer('read_model', model());
    await send('Again');
    t.mock.timers.tick(SETTLED_MS);
    await settle();
    assert.equal(back.length, 2);
    assert.match(toasts.at(-1)[0], /^Hatchling hasn’t said whether it took your choice/u);
});
test('what was in the outbox before the choice stays there when it isn\'t taken, and one tried again meanwhile comes back', async (t) => {
    const { pick, send, sent, answer, back, accept, delivery } = await connected(t);
    await send('One');
    await send('Two');
    pick('qwen3.5:9b');
    await send('Three');
    assert.deepEqual(sent(), ['One', 'read_model']);
    await accept();
    assert.deepEqual(sent(), ['read_model'], 'all of it waits');
    await answer('read_model', REFUSED);
    assert.deepEqual([sent(), back], [['Two'], [['main', 'Three', []]]]);
    await answer('send_message', REFUSED);
    pick('qwen3.5:9b');
    delivery.retry(delivery.entries('main').find(item => item.phase === 'failed').id);
    await answer('read_model', REFUSED);
    assert.deepEqual([sent(), back.at(-1)], [[], ['main', 'Two', []]]);
    // A new choice says nothing of the last one's.
    assert.equal(delivery.count('main'), 0);
});
test('a call asked for meanwhile waits too; one that\'s on keeps every word said, before its end', async (t) => {
    const { pick, sent, answer, adapter, sound } = await connected(t);
    pick('qwen3.5:9b');
    adapter.call.start();
    await settle();
    assert.deepEqual(sent(), ['read_model']);
    await answer('read_model', REFUSED);
    assert.deepEqual([sent(), adapter.call.current()], [[], { kind: 'over', detail: 'Nothing was started, as your change of model wasn’t confirmed. Check the model, then try again.', asked: false }]);
    for (const isTaken of [true, false]) {
        adapter.call.start();
        await settle();
        await answer('start_call', { result: 'call_started', call_id: 'call-1' });
        pick('qwen3.5:9b');
        // More than would do for a connection that's too slow: they wait for the choice.
        for (let piece = 0; piece < 60; piece++)
            sound.heard(Int16Array.of(piece));
        assert.equal(adapter.call.current().kind, 'on');
        adapter.call.end();
        await settle();
        assert.deepEqual(sent(), ['read_model']);
        await answer('read_model', model());
        await answer('set_model', isTaken ? model() : REFUSED);
        assert.deepEqual(sent(), [...Array(60).fill('call_sound'), 'end_call'], String(isTaken));
        while (sent().length > 0)
            await answer(sent()[0], { result: 'call_taken', call_id: 'call-1' });
    }
    // With nothing said meanwhile, a call's end needn't wait.
    adapter.call.start();
    await settle();
    await answer('start_call', { result: 'call_started', call_id: 'call-1' });
    pick('qwen3.5:9b');
    adapter.call.end();
    assert.deepEqual(sent(), ['read_model', 'end_call']);
});
test('what comes back is each chat\'s own, words, files and why', async (t) => {
    const { pick, answer, back, ctx, ui, event, delivery, toasts } = await connected(t, 'chat-1');
    await event({ kind: 'chat_message', chat_id: 'chat-1', message_id: 'other', author: 'agent', text: 'Hello.' });
    pick('qwen3.5:9b');
    assert.equal(delivery.enqueue('main', 'For main', ['art-1', 'art-2']), true);
    assert.equal(delivery.enqueue('chat-1', 'For the other', ['art-3']), true);
    ui.route = 'feed';
    await answer('read_model', REFUSED);
    assert.deepEqual(back, [['main', 'For main', ['art-1', 'art-2']], ['chat-1', 'For the other', ['art-3']]]);
    const told = 'Your message wasn’t sent. It’s in its message box, with why.';
    assert.equal(toasts.filter(([words]) => words === told).length, 1, 'the other chat\'s box says so itself');
    assert.match(whySentBack(ctx), /change of model/u);
    // Read by the chat in view: each says its own, once.
    assert.match(whySentBack({ delivery, ui: { chatId: 'chat-1', draft: 'For the other', attachmentNames: [] } }), /change of model/u);
    assert.equal(whySentBack({ delivery, ui: { chatId: 'chat-2', draft: 'Another', attachmentNames: [] } }), null);
    // Files alone say why while there are any.
    Object.assign(ui, { draft: 'Something else', attachmentNames: [] });
    assert.equal(whySentBack(ctx), null);
    pick('qwen3.5:9b');
    assert.equal(delivery.enqueue('main', '', ['art-4']), true);
    await answer('read_model', REFUSED);
    ui.draft = 'Written since';
    assert.match(whySentBack(ctx), /change of model/u);
    ui.attachmentNames = [];
    assert.equal(whySentBack(ctx), null);
    // Only one chat's message comes back: the other's box says nothing.
    pick('qwen3.5:9b');
    assert.equal(delivery.enqueue('chat-1', 'Once more', []), true);
    await answer('read_model', REFUSED);
    assert.equal(whySentBack(ctx), null);
    assert.match(whySentBack({ delivery, ui: { chatId: 'chat-1', draft: 'Once more', attachmentNames: [] } }), /change of model/u);
});
const ELSEWHERE = 'Your message is back here, unsent: the chat may be in another conversation now than when you sent it.';
const MOVED = 'Your message is back here, unsent: a new conversation was asked for before it went.';
test('a message that waits as a new conversation is asked for is back in its box, and doesn\'t go into it', async (t) => {
    const { pick, send, sent, answer, back, ctx, ui, adapter, delivery, toasts, event, started, accept } = await connected(t, 'chat-1');
    await event({ kind: 'chat_message', chat_id: 'chat-1', message_id: 'other', author: 'agent', text: 'Hello.' });
    const stops = [];
    ctx.tray = { newAsked: (chatId) => {
            stops.push(chatId);
            return null;
        }, holdsBox: () => false, makeRoom: () => false };
    pick('qwen3.5:9b');
    await send('For the old one');
    assert.equal(delivery.enqueue('chat-1', 'Elsewhere', []), true);
    void conversationsFor(ctx, adapter.conversations).start('main');
    assert.deepEqual([stops, back, ui.draft, whySentBack(ctx)], [['main'], [['main', 'For the old one', []]], 'For the old one', MOVED]);
    await settle();
    assert.deepEqual(sent(), ['read_model', 'new_conversation'], 'with nothing asked for before it, it goes at once');
    assert.equal(toasts.length, 0);
    await started();
    // Sent again, it's written in the new one, and goes once the choice is taken.
    await send(ui.draft);
    await answer('read_model', model());
    await answer('new_conversation', { result: 'conversation_started', chat_id: 'local' });
    await answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.deepEqual(sent().toSorted(), ['Elsewhere', 'For the old one']);
    assert.equal(back.length, 1);
    await accept();
});
test('nor when it\'s started from somewhere else; without a connection nothing starts, and it stays', async (t) => {
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    await one.send('For the old one');
    await one.started();
    await one.send('For the new one');
    await one.answer('read_model', model());
    await one.answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.deepEqual([one.sent(), one.back, whySentBack(one.ctx)], [['For the new one'], [['main', 'For the old one', []]], ELSEWHERE]);
    // Not sent, and tried again in the conversation there is now: it's for that one.
    await one.answer('send_message', REFUSED);
    await one.started();
    one.pick('qwen3.5:9b');
    one.delivery.retry(one.delivery.entries('main').find(item => item.phase === 'failed').id);
    await one.answer('read_model', model());
    await one.answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.deepEqual([one.sent(), one.back.length], [['For the new one'], 1]);
    await one.accept();
    await one.drop();
    assert.equal(one.delivery.enqueue('main', 'Meanwhile', []), true);
    void conversationsFor(one.ctx, one.adapter.conversations).start('main');
    await settle();
    assert.deepEqual([one.back.length, one.delivery.count('main')], [1, 1]);
});
test('a message sent after a new conversation is asked for is for that one, though Hatchling hasn\'t said yet that it started', async (t) => {
    const STARTED = { result: 'conversation_started', chat_id: 'local' };
    for (const isToldLate of [false, true]) {
        const one = await connected(t);
        // One before it, so that where the open one starts is known.
        await one.started();
        one.pick('qwen3.5:9b');
        await one.send('For the old one');
        void conversationsFor(one.ctx, one.adapter.conversations).start('main');
        await one.send('For the new one');
        await one.answer('read_model', model());
        if (!isToldLate)
            await one.started();
        await one.answer('new_conversation', STARTED);
        // Taken, and it may still not be told in the chat.
        await one.send('And this');
        if (isToldLate)
            await one.started();
        await one.answer('set_model', model({ chosen: 'qwen3.5:9b' }));
        assert.deepEqual([one.sent(), one.back.map(([, text]) => text)], [['For the new one'], ['For the old one']]);
        await one.accept();
        assert.deepEqual(one.sent(), ['And this']);
        await one.accept();
        assert.deepEqual(one.sent(), []);
        // From then on it's the open one: started anew from somewhere else, a message for it comes back.
        one.pick('qwen3.5:9b');
        await one.send('For this one');
        await one.started();
        await one.answer('read_model', model());
        await one.answer('set_model', model({ chosen: 'qwen3.5:9b' }));
        assert.deepEqual([one.sent(), one.back.length], [[], 2]);
    }
    // Not started, the open one goes on, and what's sent is for that.
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    void conversationsFor(one.ctx, one.adapter.conversations).start('main');
    await settle();
    await one.answer('read_model', model());
    await one.answer('new_conversation', { result: 'refused', reason: 'unavailable' });
    await one.send('Still for this one');
    await one.started();
    await one.answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.deepEqual([one.sent(), one.back.length], [[], 1]);
});
const STARTED = { result: 'conversation_started', chat_id: 'local' }, NOT_STARTED = { result: 'refused', reason: 'unavailable' };
const TAKEN = model({ chosen: 'qwen3.5:9b' });
const pressNew = one => conversationsFor(one.ctx, one.adapter.conversations).start('main');
test('refused a new conversation, what was sent for it is back in its box, and doesn\'t go into the old one', async (t) => {
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    void pressNew(one);
    await one.send('For the new one');
    await one.answer('read_model', model());
    await one.answer('new_conversation', NOT_STARTED);
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.sent(), one.back], [[], [['main', 'For the new one', []]]]);
    assert.equal(whySentBack(one.ctx), 'Your message is back here, unsent: the new conversation it was for isn’t confirmed. Hatchling cannot start a new conversation right now, so the agent still has the last one.');
});
test('once another device starts one after yours, what was sent for yours is back in its box, and doesn\'t go into theirs', async (t) => {
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    void pressNew(one);
    await one.send('For mine');
    await one.answer('read_model', model());
    await one.started();
    await one.answer('new_conversation', STARTED);
    await one.started();
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.sent(), one.back], [[], [['main', 'For mine', []]]]);
    assert.match(whySentBack(one.ctx), /more than one new conversation has started since/u);
});
test('with New pressed twice, a message sent after both is for the second, and says why where it isn\'t clear which that is', async (t) => {
    for (const [first, isSent, why] of [[STARTED, false, /more than one new conversation has started since/u], [NOT_STARTED, true, null]]) {
        const one = await connected(t);
        one.pick('qwen3.5:9b');
        void pressNew(one);
        void pressNew(one);
        await settle();
        await one.answer('read_model', model());
        if (first === STARTED)
            await one.started();
        await one.answer('new_conversation', first);
        await one.send('For the second');
        await one.started();
        await one.answer('new_conversation', STARTED);
        await one.answer('set_model', TAKEN);
        assert.deepEqual([one.sent(), one.back], isSent ? [['For the second'], []] : [[], [['main', 'For the second', []]]]);
        if (why === null)
            assert.equal(whySentBack(one.ctx), null);
        else
            assert.match(whySentBack(one.ctx), why);
    }
});
test('one that waited for a choice that was taken isn\'t held back by the next one, which isn\'t', async (t) => {
    const { pick, send, sent, answer, back, accept } = await connected(t);
    pick('qwen3.5:9b');
    await send('First');
    await send('Second');
    await answer('read_model', model());
    await answer('set_model', TAKEN);
    pick('High');
    assert.deepEqual(sent(), ['First', 'read_model']);
    await accept();
    await answer('read_model', REFUSED);
    assert.deepEqual([sent(), back], [['Second'], []]);
});
test('what the agent or the owner writes is no start of a conversation', async (t) => {
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    await one.send('Hello');
    for (const author of ['agent', 'user'])
        await one.event({ kind: 'chat_message', chat_id: 'local', message_id: author, author, text: 'New conversation. That\'s what I\'d like.' });
    await one.answer('read_model', model());
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.sent(), one.back], [['Hello'], []]);
});
test('messages back together say each reason once, and one behind another that goes is looked at as it\'s up', async (t) => {
    const one = await connected(t);
    one.pick('qwen3.5:9b');
    await one.send('For the first');
    await one.send('And this');
    await one.started();
    await one.send('For the second');
    await one.send('For the second too');
    await one.answer('read_model', model());
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.sent(), one.back.map(([, text]) => text)], [['For the second'], ['For the first\n\nAnd this']]);
    assert.equal(whySentBack(one.ctx), ELSEWHERE, 'once for both');
    await one.started();
    await one.accept();
    assert.deepEqual([one.sent(), one.back.map(([, text]) => text)], [[], ['For the first\n\nAnd this', 'For the second too']]);
    // One for the open one that's over, and one for a new one that isn't confirmed.
    one.back.length = 0;
    one.pick('qwen3.5:9b');
    void pressNew(one);
    await settle();
    await one.answer('read_model', model());
    await one.answer('new_conversation', STARTED);
    await one.send('For one that hasn\'t shown');
    await one.started();
    await one.send('For the one in view');
    await one.started();
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.sent(), one.back.length], [[], 1]);
    assert.equal(one.back[0][1], 'For one that hasn\'t shown\n\nFor the one in view');
    assert.match(whySentBack(one.ctx), /more than one new conversation has started since.* Also: the chat may be in another conversation/u);
});
test('why a message is back stays until its words are changed or sent, whatever becomes of the choice', async (t) => {
    const { pick, send, answer, ctx, ui, adapter, toasts } = await connected(t);
    pick('qwen3.5:9b');
    await send('For the old one');
    void conversationsFor(ctx, adapter.conversations).start('main');
    await settle();
    await answer('read_model', model());
    assert.deepEqual([whySentBack(ctx), toasts.length], [MOVED, 0], 'as the choice goes from checked to sent');
    await answer('new_conversation', { result: 'conversation_started', chat_id: 'local' });
    await answer('set_model', model({ chosen: 'qwen3.5:9b' }));
    assert.equal(whySentBack(ctx), MOVED, 'and is taken');
    pick('High');
    assert.equal(whySentBack(ctx), MOVED, 'and another sets out');
    await answer('read_model', REFUSED);
    ui.draft = 'For the old one, and more';
    assert.equal(whySentBack(ctx), MOVED, 'what\'s written beside them changes nothing');
    ui.draft = 'For the new one';
    assert.equal(whySentBack(ctx), null);
    ui.draft = 'For the old one';
    assert.equal(whySentBack(ctx), null, 'once gone, it stays gone');
});
const TAXES = 'chat-taxes', GARDEN = 'chat-garden', FAILED = /^Your message is back here, unsent: your change of model wasn’t confirmed\. /u;
/** Why the box of `chatId` has its message again. */
const whyIn = (one, chatId) => whySentBack({ delivery: one.delivery, ui: { chatId, draft: one.drafts.get(chatId) ?? '', attachmentNames: [] } });
/** Two side chats and the main one, each with a message that waits for a choice on its way. */
async function three(t) {
    const one = await connected(t, TAXES, GARDEN);
    one.pick('qwen3.5:9b');
    for (const [chatId, text] of [[TAXES, 'Sum these'], ['main', 'Plan the week'], [GARDEN, 'What to sow'], [TAXES, 'And last year']])
        assert.equal(one.delivery.enqueue(chatId, text, []), true);
    await settle();
    assert.deepEqual([one.went(), one.delivery.count(TAXES), one.delivery.count(GARDEN)], [[], 2, 1], 'every chat waits');
    return one;
}
test('messages in several chats that wait for one choice each go to their own chat, in its order, once', async (t) => {
    const one = await three(t);
    await one.answer('read_model', model());
    assert.deepEqual(one.went(), []);
    await one.answer('set_model', TAKEN);
    assert.deepEqual(one.went(), [[TAXES, 'Sum these'], ['local', 'Plan the week'], [GARDEN, 'What to sow']]);
    await one.accept();
    await one.accept();
    await one.accept();
    assert.deepEqual(one.went(), [[TAXES, 'And last year']]);
    await one.accept();
    one.delivery.sync();
    await settle();
    assert.deepEqual([one.went(), one.back, one.delivery.hasUnsent], [[], [], false]);
});
test('not taken, unanswered or cut off, each chat has its own words back, with why, and nothing goes', async (t) => {
    for (const how of ['refused', 'late', 'lost', 'lost as it was sent']) {
        if (how === 'late')
            t.mock.timers.enable({ apis: ['setTimeout'] });
        const one = await three(t);
        if (how === 'refused')
            await one.answer('read_model', REFUSED);
        else if (how === 'late') {
            t.mock.timers.tick(SETTLED_MS);
            await settle();
            t.mock.timers.reset();
        }
        else {
            if (how === 'lost as it was sent')
                await one.answer('read_model', model());
            await one.drop();
        }
        assert.deepEqual(one.back, [[TAXES, 'Sum these\n\nAnd last year', []], ['main', 'Plan the week', []], [GARDEN, 'What to sow', []]], how);
        for (const chatId of [TAXES, 'main', GARDEN])
            assert.match(whyIn(one, chatId), FAILED);
        assert.equal(whyIn(one, 'chat-other'), null);
        if (how.startsWith('lost')) {
            await one.delivery.reconnect();
            one.open();
            await settle();
        }
        assert.deepEqual([one.went(), one.delivery.hasUnsent, one.back.length], [[], false, 3], how);
    }
});
test('New in one side chat takes back what waits there, and leaves what waits in the others', async (t) => {
    const one = await three(t);
    void conversationsFor(one.ctx, one.adapter.conversations).start(TAXES);
    await settle();
    assert.deepEqual(one.back, [[TAXES, 'Sum these\n\nAnd last year', []]]);
    assert.equal(whyIn(one, TAXES), MOVED);
    // What's sent there now is for the one it makes; a start there is none in the others.
    assert.equal(one.delivery.enqueue(TAXES, 'For the new one', []), true);
    await one.answer('read_model', model());
    await one.answer('new_conversation', { result: 'conversation_started', chat_id: TAXES });
    await one.started(TAXES);
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.went(), one.back.length], [[['local', 'Plan the week'], [GARDEN, 'What to sow'], [TAXES, 'For the new one']], 1]);
});
test('a conversation started in a side chat from somewhere else brings back what waits there alone', async (t) => {
    const one = await three(t);
    await one.started(GARDEN);
    await one.answer('read_model', model());
    await one.answer('set_model', TAKEN);
    assert.deepEqual([one.went(), one.back], [[[TAXES, 'Sum these'], ['local', 'Plan the week']], [[GARDEN, 'What to sow', []]]]);
    assert.equal(whyIn(one, GARDEN), ELSEWHERE);
});
test('a message for a side chat that\'s deleted as it waits goes nowhere, and stays till the app gives it to the owner', async (t) => {
    for (const isTaken of [true, false]) {
        const one = await three(t);
        await one.changed(GARDEN);
        assert.deepEqual(one.adapter.getSnapshot().chats.map(chat => chat.id), ['main', GARDEN]);
        await one.answer('read_model', isTaken ? model() : REFUSED);
        if (isTaken)
            await one.answer('set_model', TAKEN);
        assert.deepEqual([one.went(), one.back], isTaken ? [[['local', 'Plan the week'], [GARDEN, 'What to sow']], []] : [[], [['main', 'Plan the week', []], [GARDEN, 'What to sow', []]]]);
        const kept = one.delivery.entries(TAXES);
        assert.deepEqual(kept.map(item => [item.command.text, item.phase]), [['Sum these', isTaken ? 'queued' : 'failed'], ['And last year', isTaken ? 'queued' : 'failed']]);
        assert.match(kept[0].detail, isTaken ? /^$/u : /^Unsent: your change of model wasn’t confirmed\. /u);
        assert.deepEqual(one.delivery.edit(kept[0].id), [], 'it has no box to be changed in');
        assert.equal(one.delivery.count(TAXES), 2);
        // As the app does once it's let go of the chat: nothing of it goes to another.
        one.delivery.drop(TAXES);
        await settle();
        assert.equal(one.went().some(([chatId]) => chatId === TAXES), false);
    }
});
