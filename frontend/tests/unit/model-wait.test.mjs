// What the owner sends while a choice of a model is on its way: over the whole
// live adapter, the outbox and a broker whose answers wait to be given.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME } from '../../dist/app/adapters/live/fixtures.js';
import { chipChoices, chipSays } from '../../dist/app/features/chat/model-chip.js';
import { ChatDelivery } from '../../dist/app/features/chat/delivery.js';
import { changingTo, waitForModel, whySentBack } from '../../dist/app/features/chat/model-wait.js';
import { modelAsked, SETTLED_MS } from '../../dist/app/features/settings/model-asking.js';
const LOCAL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], server: 'first', servers: [{ label: 'first', endpoint: 'http://127.0.0.1:11434/v1', name: 'gemma4:12b' }, { label: 'router', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }] };
const model = more => ({ result: 'model', model: { ...LOCAL, ...more } }), REFUSED = { result: 'refused', reason: 'bad_request' };
const settle = async () => {
    for (let i = 0; i < 12; i++)
        await new Promise(resolve => setImmediate(resolve));
};
/** The actions that change the model, start the agent, or are a call's. */
const LOOKED_AT = /^(read_model|set_model|set_model_reasoning|switch_model_server|send_message|keep_going|start_call|call_sound|end_call)$/u;
async function connected(t) {
    let handlers, seq = 0;
    const asked = [], toasts = [], back = [];
    const transport = {
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
        send: (text) => {
            const frame = JSON.parse(text);
            if (frame.type === 'action' && LOOKED_AT.test(frame.action.action))
                asked.push(frame);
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
    await answer('read_model', model());
    const delivery = new ChatDelivery(adapter, () => { });
    const ui = { chatId: 'main', draft: '', attachmentNames: [] };
    const ctx = { adapter, delivery, ui, model: adapter.model, toast: (message, isFailed) => { toasts.push([message, isFailed]); }, render() { }, openSettings() { }, dialogs: { confirm: (title, description, confirmed) => { confirmed(); } },
        recoverComposer: (chatId, text, files) => { back.push([chatId, text, files]); ui.draft = text; ui.attachmentNames = files; } };
    const said = { spoken: [], get textContent() { return this.spoken.at(-1) ?? ''; }, set textContent(words) { this.spoken.push(words); } };
    let draws = 0;
    const stop = waitForModel(ctx, said, () => { draws++; });
    t.after(() => { stop(); delivery.dispose(); adapter.dispose(); });
    return {
        adapter, delivery, ui, ctx, toasts, back, answer, said, sound, open, draws: () => draws,
        pick: label => chipChoices(ctx, adapter.model, adapter.model.current().model, 'gemma4:12b').find(row => row.label === label).action(),
        send: (text) => { assert.equal(delivery.enqueue(ui.chatId, text, []), true); ui.draft = ''; return settle(); },
        drop: async () => { asked.length = 0; handlers.closed('The network went away.'); await settle(); },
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
