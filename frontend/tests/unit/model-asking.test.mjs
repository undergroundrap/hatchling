// How a choice of a model is sent, from Settings and from the chat's chip
// alike, over the live model and a client whose answers wait to be given.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveModel } from '../../dist/app/adapters/live/model.js';
import { askForModel, askToSwitch, askToThink, forgetUnsent, modelAsked, modelUnsent, SETTLED_MS } from '../../dist/app/features/settings/model-asking.js';
import { chipChoices } from '../../dist/app/features/chat/model-chip.js';
const LOCAL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], server: 'first', servers: [{ label: 'first', endpoint: 'http://127.0.0.1:11434/v1', name: 'gemma4:12b' }, { label: 'router', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }] };
const ROUTER = { ...LOCAL, endpoint: 'https://openrouter.ai/api/v1', configured: 'glm', available: undefined, server: 'router', switched: true };
/** The buttons on the page now. */
const shownIds = new Set(['b']);
globalThis.document = { getElementById: id => shownIds.has(id) ? { id } : null };
const ROUTER_SERVER = LOCAL.servers[1];
const FIRST = { server: 'first', endpoint: LOCAL.endpoint };
/** How the broker refuses a choice it can't take: it doesn't say whether another server answers. */
const REFUSED = { kind: 'answered', result: { result: 'refused', reason: 'bad_request' } };
const settle = () => new Promise(resolve => setImmediate(resolve));
const answer = model => ({ kind: 'answered', result: { result: 'model', model } });
/** The live model, read once as `LOCAL`; each request waits in `asked` until it's answered. */
async function live() {
    const asked = [], toasts = [];
    const client = { subscribe() { }, connection: () => ({ kind: 'ready' }), hold: () => () => { }, request: (_id, action) => new Promise(resolve => { asked.push({ action, answer: resolve }); }) };
    const port = new LiveModel(client, () => { }, () => 'r');
    const ctx = { toast: (message, isFailed) => { toasts.push([message, isFailed]); }, render() { }, dialogs: { confirm: (title, description, confirmed) => { confirmed(); } } };
    const next = async (with_) => { asked.shift().answer(with_); await settle(); };
    void port.refresh();
    await next(answer(LOCAL));
    return { port, ctx, asked, toasts, next, shown: port.current().model, actions: () => asked.map(({ action }) => action) };
}
const from = { button: 'b', beside: true }, LET_GO = ['That wasn’t sent: another change to your model is still on its way. Choose again once it’s done.', true];
test('a switch agreed to while a choice is on its way isn\'t sent', async () => {
    const { port, ctx, shown, next, toasts, actions } = await live();
    const chosen = askForModel(ctx, port, shown, 'qwen3.5:9b', from);
    assert.equal(await askToSwitch(ctx, port, ROUTER_SERVER, { ...from, button: 's' }), false);
    assert.equal(await askToThink(ctx, port, shown, 'high', { ...from, button: 't' }), false);
    assert.deepEqual(toasts, [LET_GO, LET_GO]);
    assert.deepEqual(actions(), [{ action: 'set_model', name: 'qwen3.5:9b', ...FIRST }], 'it says which server it\'s for, so nothing is read before it');
    await next(answer({ ...LOCAL, chosen: 'qwen3.5:9b' }));
    assert.equal(await chosen, true);
    assert.equal(modelAsked(port), null);
});
test('nor is a choice sent while a switch is on its way', async () => {
    const { port, ctx, shown, next, toasts, actions } = await live();
    const switched = askToSwitch(ctx, port, ROUTER_SERVER, from);
    assert.equal(await askForModel(ctx, port, shown, 'qwen3.5:9b', { ...from, button: 'c' }), false);
    assert.deepEqual(toasts, [LET_GO]);
    assert.deepEqual(actions().map(({ action }) => action), ['switch_model_server']);
    await next(answer(ROUTER));
    assert.equal(await switched, true);
    // What was shown before the switch is another server's: it goes for that one, which the broker refuses.
    const late = askForModel(ctx, port, shown, 'qwen3.5:9b', from);
    assert.deepEqual(actions(), [{ action: 'set_model', name: 'qwen3.5:9b', ...FIRST }]);
    await next(REFUSED);
    await next(answer(ROUTER));
    assert.equal(await late, false);
    assert.match(toasts.at(-1)[0], /^Nothing was changed: another server answers now/u);
});
test('the chat\'s chip sends a choice the same way', async () => {
    const { port, ctx, shown, next, toasts, actions } = await live();
    const press = label => chipChoices(ctx, port, shown, 'gemma4:12b').find(row => row.label === label).action();
    press('qwen3.5:9b');
    press('High');
    press('glm, hosted at openrouter.ai');
    assert.deepEqual([toasts, actions()], [[LET_GO, LET_GO], [{ action: 'set_model', name: 'qwen3.5:9b', ...FIRST }]]);
    await next(REFUSED);
    await next(answer(ROUTER));
    assert.match(toasts.at(-1)[0], /^Nothing was changed: another server answers now/u);
    // How hard it thinks rests on the model there, so that's read first.
    press('High');
    await next(answer(ROUTER));
    assert.deepEqual(actions(), [], 'its server isn\'t the one the menu showed');
    assert.match(toasts.at(-1)[0], /^Nothing was sent: the model or its server was changed/u);
    // Nor when it can't be read first; the chip has nowhere beside it, so a toast says so.
    press('High');
    assert.deepEqual(actions().map(({ action }) => action), ['read_model']);
    await next({ kind: 'unsent', detail: 'Not connected.' });
    assert.deepEqual([actions(), toasts.at(-1), modelUnsent(port)], [[], ['Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.', true], null]);
});
const ELSEWHERE = 'Nothing was changed: another server answers now than the one you were shown. It’s glm, hosted at openrouter.ai. Choose again if you still want to.';
/** Each kind of choice, what it asks for once it's sent, whether the model is read before that, and what of the answer is as it asked. */
const CHOICES = [
    ['a model', (one, shown) => askForModel(one.ctx, one.port, shown, 'qwen3.5:9b', from), { action: 'set_model', name: 'qwen3.5:9b' }, false, { chosen: 'qwen3.5:9b' }],
    ['back to the one set up', (one, shown) => askForModel(one.ctx, one.port, shown, 'gemma4:12b', from), { action: 'set_model' }, true, {}],
    ['how hard it thinks', (one, shown) => askToThink(one.ctx, one.port, shown, 'high', from), { action: 'set_model_reasoning', reasoning: 'high' }, true, { reasoning_chosen: 'high' }],
];
/** Sends a choice as far as Hatchling's answer to it. */
async function sentOne(choose, action, isReadFirst) {
    const one = await live(), ended = choose(one, one.shown);
    if (isReadFirst)
        await one.next(answer(LOCAL));
    assert.deepEqual(one.actions(), [{ ...action, ...FIRST }]);
    return { ...one, ended };
}
test('refused as another server answers by then, the app says which, and shows it', async () => {
    for (const [what, choose, action, isReadFirst] of CHOICES)
        // By its name, or by its address alone.
        for (const now of [ROUTER, { ...ROUTER, server: 'first' }, { ...ROUTER, endpoint: LOCAL.endpoint }]) {
            const one = await sentOne(choose, action, isReadFirst);
            await one.next(REFUSED);
            assert.deepEqual([one.actions(), one.toasts], [[{ action: 'read_model' }], []], 'nothing is said before it\'s known');
            await one.next(answer(now));
            assert.equal(await one.ended, false, what);
            assert.equal(one.toasts.length, 1);
            assert.match(one.toasts[0][0], /^Nothing was changed: another server answers now than the one you were shown\. It’s glm, /u);
            assert.deepEqual([one.port.current().model.configured, one.port.current().model.server, one.port.current().model.endpoint], ['glm', now.server, now.endpoint]);
        }
    const one = await sentOne(...CHOICES[0].slice(1));
    await one.next(REFUSED);
    await one.next(answer(ROUTER));
    assert.deepEqual(one.toasts, [[ELSEWHERE, true]]);
    // With no model to name there.
    const bare = await sentOne(...CHOICES[0].slice(1));
    await bare.next(REFUSED);
    await bare.next(answer({ ...ROUTER, configured: undefined }));
    assert.match(bare.toasts[0][0], /It’s the model set up there, hosted at openrouter\.ai\./u);
});
test('refused while the same server still answers, the usual reason is said, and nothing of another server', async () => {
    for (const [what, choose, action, isReadFirst] of CHOICES) {
        const one = await sentOne(choose, action, isReadFirst);
        await one.next(REFUSED);
        // Another model on it isn't another server.
        await one.next(answer({ ...LOCAL, chosen: 'third' }));
        assert.equal(await one.ended, false, what);
        assert.match(one.toasts[0][0], action.action !== 'set_model' ? /^Hatchling couldn’t keep a choice for this model/u : action.name === undefined ? /^Hatchling didn’t take your choice to go back to the model set up\. Look again before you choose\.$/u : /^Hatchling didn’t take that model: its server has none by that name\.$/u);
    }
    // Refused for another reason, it's said at once: nothing is read for it.
    const one = await sentOne(...CHOICES[0].slice(1));
    await one.next({ kind: 'answered', result: { result: 'refused', reason: 'unavailable' } });
    assert.deepEqual([await one.ended, one.actions(), one.toasts.length], [false, [], 1]);
});
test('refused, and not known what answers now: it says both may be so, and that nothing was changed', async (t) => {
    const either = [['Hatchling refused your choice, and nothing was changed. Another server may answer now than the one you were shown: look again before you choose.', true]];
    for (const [, ...how] of CHOICES) {
        const one = await sentOne(...how);
        await one.next(REFUSED);
        await one.next({ kind: 'failed', detail: 'Not connected.' });
        assert.deepEqual([await one.ended, one.toasts], [false, either]);
    }
    // Nor when it isn't said in time.
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const one = await sentOne(...CHOICES[0].slice(1));
    await one.next(REFUSED);
    t.mock.timers.tick(SETTLED_MS);
    assert.deepEqual([await one.ended, one.toasts], [false, either]);
});
test('a choice whose answer is lost may have been taken: it isn\'t said that nothing was changed', async (t) => {
    for (const [, ...how] of CHOICES) {
        const one = await sentOne(...how);
        await one.next({ kind: 'failed', detail: 'The connection was lost before Hatchling answered.' });
        assert.deepEqual([await one.ended, one.actions()], [false, []], 'nor is anything read for it');
        assert.deepEqual(one.toasts, [['The connection was lost before Hatchling answered.', true]]);
    }
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const one = await sentOne(...CHOICES[0].slice(1));
    t.mock.timers.tick(SETTLED_MS);
    assert.equal(await one.ended, false);
    assert.match(one.toasts[0][0], /^Hatchling hasn’t said whether it took your choice/u);
});
test('taken, and another server answers by then: it\'s no choice of what answers, and the page shows that one', async () => {
    const SWITCH = ['a switch', one => askToSwitch(one.ctx, one.port, { ...LOCAL.servers[0], label: 'first' }, from), { action: 'switch_model_server', other: false }, false];
    for (const [what, choose, action, isReadFirst] of [...CHOICES, SWITCH]) {
        const one = await sentOne(choose, action, isReadFirst);
        await one.next(answer(ROUTER));
        assert.equal(await one.ended, false, what);
        assert.deepEqual(one.toasts, [['Hatchling took your choice for the server you were shown, but another server answers now. It’s glm, hosted at openrouter.ai.', true]], what);
        assert.deepEqual([one.port.current().model.server, one.actions()], ['router', []], 'and nothing is read for it');
    }
});
/** The same server as `LOCAL`, as the broker says it once it was written by its name, and was alone before. */
const BY_NAME = { ...LOCAL, endpoint: 'http://localhost:11434/v1', server: undefined, servers: undefined };
test('the same server spelled another way is the same: a choice is sent as it was shown, and refused, the usual reason is said', async () => {
    for (const [what, choose, action, isReadFirst, asAsked] of CHOICES) {
        const one = await live(), ended = choose(one, one.shown);
        if (isReadFirst)
            await one.next(answer(BY_NAME));
        assert.deepEqual(one.actions(), [{ ...action, ...FIRST }], `${what}: for the server shown, not the one read since`);
        await one.next(REFUSED);
        await one.next(answer(BY_NAME));
        assert.equal(await ended, false);
        assert.doesNotMatch(one.toasts[0][0], /another server/iu, what);
        const taken = await sentOne(choose, action, isReadFirst);
        await taken.next(answer({ ...BY_NAME, ...asAsked }));
        assert.equal(await taken.ended, true, what);
    }
});
test('a choice is for the server on the page the owner pressed, whatever was read since', async () => {
    const one = await live();
    void one.port.refresh();
    await one.next(answer(ROUTER));
    void askForModel(one.ctx, one.port, one.shown, 'qwen3.5:9b', from);
    assert.deepEqual(one.actions(), [{ action: 'set_model', name: 'qwen3.5:9b', ...FIRST }]);
});
test('going back isn\'t sent once another model was chosen on the same server', async () => {
    const one = await live(), ended = askForModel(one.ctx, one.port, one.shown, null, from);
    await one.next(answer({ ...LOCAL, chosen: 'third' }));
    assert.deepEqual([await ended, one.actions()], [false, []]);
    assert.match(one.toasts[0][0], /^Nothing was sent: the model or its server was changed/u);
});
test('refused after its time was over: the model is read again, so the page shows what is, and a toast says why', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const lateOne = async (choose, action, isReadFirst) => {
        const one = await sentOne(choose, action, isReadFirst);
        t.mock.timers.tick(SETTLED_MS);
        assert.equal(await one.ended, false);
        assert.match(one.toasts.shift()[0], /^Hatchling hasn’t said whether it took your choice/u);
        return one;
    };
    const REFUSED_OTHERWISE = { kind: 'answered', result: { result: 'refused', reason: 'unavailable' } };
    const lateSwitch = async () => {
        const one = await live(), ended = askToSwitch(one.ctx, one.port, ROUTER_SERVER, from);
        t.mock.timers.tick(SETTLED_MS);
        await ended;
        one.toasts.length = 0;
        return one;
    };
    for (const [what, ...how] of CHOICES) {
        const one = await lateOne(...how);
        await one.next(REFUSED);
        assert.deepEqual([one.actions(), one.toasts], [[{ action: 'read_model' }], []], what);
        await one.next(answer(ROUTER));
        assert.deepEqual([one.toasts, one.port.current().model.server], [[[`About your earlier choice. ${ELSEWHERE}`, true]], 'router'], what);
    }
    // For another reason, and of a switch: what's on the page is read again all the same.
    for (const [one, how, words] of [
        [await lateOne(...CHOICES[0].slice(1)), REFUSED_OTHERWISE, /^About your earlier choice\. Hatchling couldn’t keep your choice\./u],
        [await lateSwitch(), REFUSED, /^About your earlier choice\. That server isn’t set up to switch to/u],
    ]) {
        await one.next(how);
        assert.deepEqual([one.actions(), one.toasts], [[{ action: 'read_model' }], []]);
        await one.next(answer({ ...LOCAL, chosen: 'third' }));
        assert.equal(one.port.current().model.chosen, 'third');
        assert.deepEqual([one.toasts.length, one.toasts[0][1]], [1, true]);
        assert.match(one.toasts[0][0], words);
    }
    // The reading has an end too: what's known is said.
    for (const [how, words] of [[REFUSED, /^About your earlier choice\. Hatchling refused your choice, and nothing was changed\./u], [REFUSED_OTHERWISE, /^About your earlier choice\. Hatchling couldn’t keep/u]]) {
        const one = await lateOne(...CHOICES[0].slice(1));
        await one.next(how);
        t.mock.timers.tick(SETTLED_MS);
        await settle();
        assert.match(one.toasts[0][0], words);
    }
    // Taken, and overtaken by another server, model or level since: the page shows that one, and a toast says it.
    const TOOK = 'About your earlier choice. Hatchling took your choice';
    for (const [choice, now, said] of [
        [CHOICES[0], ROUTER, `${TOOK} for the server you were shown, but another server answers now. It’s glm, hosted at openrouter.ai.`],
        [CHOICES[0], { ...LOCAL, chosen: 'third' }, `${TOOK}, but another model answers now. It’s third, on this machine.`],
        [CHOICES[1], { ...LOCAL, chosen: 'third' }, `${TOOK}, but another model answers now. It’s third, on this machine.`],
        [CHOICES[2], { ...LOCAL, reasoning_chosen: 'low' }, `${TOOK}, but how hard the model thinks was changed again since. It thinks at low.`],
    ]) {
        const one = await lateOne(...choice.slice(1));
        await one.next(answer(now));
        assert.deepEqual([one.toasts, one.actions()], [[[said, true]], []]);
        assert.equal(one.port.current().model.chosen, now.chosen ?? null);
    }
    const switched = await lateSwitch();
    await switched.next(answer({ ...ROUTER, chosen: 'third' }));
    assert.deepEqual(switched.toasts, [['About your earlier choice. Hatchling uses that server, but not the model it’s set up with: another one is chosen there. It’s third, hosted at openrouter.ai.', true]]);
    // Taken, or its answer lost, nothing more is said: the page shows a model that was chosen by itself.
    for (const how of [answer({ ...LOCAL, chosen: 'qwen3.5:9b' }), { kind: 'failed', detail: 'The connection was lost before Hatchling answered.' }]) {
        const one = await lateOne(...CHOICES[0].slice(1));
        await one.next(how);
        assert.deepEqual([one.toasts, one.actions()], [[], []]);
    }
});
test('why nothing was sent is said until the model is read again, the next press, or Settings closes', async () => {
    for (const over of ['read', 'pressed', 'closed']) {
        const { port, ctx, shown, next } = await live();
        void askToThink(ctx, port, shown, 'high', from);
        await next({ kind: 'unsent', detail: 'Not connected.' });
        assert.match(modelUnsent(port, 'b'), /^Nothing was sent/u);
        assert.equal(modelUnsent(port, 'another'), null);
        if (over === 'read') {
            void port.refresh();
            await next(answer(LOCAL));
        }
        else if (over === 'pressed')
            void askToThink(ctx, port, shown, 'high', from);
        else
            forgetUnsent(port);
        assert.equal(modelUnsent(port), null, over);
        if (over === 'pressed')
            await next({ kind: 'unsent', detail: 'Not connected.' });
    }
    // Settings closed, or on another section, while it was being read: a toast says it, as nothing is beside the button any more.
    const { port, ctx, shown, next, toasts } = await live();
    void askToThink(ctx, port, shown, 'high', from);
    shownIds.delete('b');
    await next({ kind: 'unsent', detail: 'Not connected.' });
    shownIds.add('b');
    assert.deepEqual([modelUnsent(port), toasts], [null, [['Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.', true]]]);
    assert.deepEqual([modelAsked(undefined), modelUnsent(undefined)], [null, null]);
});
