// How a choice of a model is sent, from Settings and from the chat's chip
// alike, over the live model and a client whose answers wait to be given.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveModel } from '../../dist/app/adapters/live/model.js';
import { askForModel, askToSwitch, askToThink, forgetUnsent, modelAsked, modelUnsent } from '../../dist/app/features/settings/model-asking.js';
import { chipChoices } from '../../dist/app/features/chat/model-chip.js';
const LOCAL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], server: 'first', servers: [{ label: 'first', endpoint: 'http://127.0.0.1:11434/v1', name: 'gemma4:12b' }, { label: 'router', endpoint: 'https://openrouter.ai/api/v1', name: 'glm' }] };
const ROUTER = { ...LOCAL, endpoint: 'https://openrouter.ai/api/v1', configured: 'glm', available: undefined, server: 'router', switched: true };
/** The buttons on the page now. */
const shownIds = new Set(['b']);
globalThis.document = { getElementById: id => shownIds.has(id) ? { id } : null };
const ROUTER_SERVER = LOCAL.servers[1];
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
test('a switch agreed to while a choice is being checked isn\'t sent, so the choice never lands on the new server', async () => {
    const { port, ctx, shown, next, toasts, actions } = await live();
    const chosen = askForModel(ctx, port, shown, 'qwen3.5:9b', from);
    assert.equal(await askToSwitch(ctx, port, ROUTER_SERVER, { ...from, button: 's' }), false);
    assert.equal(await askToThink(ctx, port, shown, 'high', { ...from, button: 't' }), false);
    assert.deepEqual(toasts, [LET_GO, LET_GO]);
    assert.deepEqual(actions(), [{ action: 'read_model' }]);
    await next(answer(LOCAL));
    assert.deepEqual(actions(), [{ action: 'set_model', name: 'qwen3.5:9b' }]);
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
    // What was shown before the switch is another server's.
    const late = askForModel(ctx, port, shown, 'qwen3.5:9b', from);
    await next(answer(ROUTER));
    assert.equal(await late, false);
    assert.deepEqual(actions(), []);
    assert.match(toasts.at(-1)[0], /^Nothing was sent: the model or its server was changed somewhere else/u);
});
test('the chat\'s chip sends a choice the same way', async () => {
    const { port, ctx, shown, next, toasts, actions } = await live();
    const press = label => chipChoices(ctx, port, shown, 'gemma4:12b').find(row => row.label === label).action();
    press('qwen3.5:9b');
    press('High');
    press('glm, hosted at openrouter.ai');
    assert.deepEqual([toasts, actions()], [[LET_GO, LET_GO], [{ action: 'read_model' }]]);
    await next(answer(ROUTER));
    assert.deepEqual(actions(), [], 'its server isn\'t the one the menu showed');
    assert.match(toasts.at(-1)[0], /^Nothing was sent: the model or its server was changed/u);
    // Nor when it can't be read first; the chip has nowhere beside it, so a toast says so.
    for (const [label, sent] of [['qwen3.5:9b', 'read_model'], ['High', 'read_model']]) {
        press(label);
        assert.deepEqual(actions().map(({ action }) => action), [sent]);
        await next({ kind: 'unsent', detail: 'Not connected.' });
        assert.deepEqual([actions(), toasts.at(-1), modelUnsent(port)], [[], ['Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.', true], null]);
    }
});
test('why nothing was sent is said until the model is read again, the next press, or Settings closes', async () => {
    for (const over of ['read', 'pressed', 'closed']) {
        const { port, ctx, shown, next } = await live();
        void askForModel(ctx, port, shown, 'qwen3.5:9b', from);
        await next({ kind: 'unsent', detail: 'Not connected.' });
        assert.match(modelUnsent(port, 'b'), /^Nothing was sent/u);
        assert.equal(modelUnsent(port, 'another'), null);
        if (over === 'read') {
            void port.refresh();
            await next(answer(LOCAL));
        }
        else if (over === 'pressed')
            void askForModel(ctx, port, shown, 'qwen3.5:9b', from);
        else
            forgetUnsent(port);
        assert.equal(modelUnsent(port), null, over);
        if (over === 'pressed')
            await next({ kind: 'unsent', detail: 'Not connected.' });
    }
    // Settings closed, or on another section, while it was being read: a toast says it, as nothing is beside the button any more.
    const { port, ctx, shown, next, toasts } = await live();
    void askForModel(ctx, port, shown, 'qwen3.5:9b', from);
    shownIds.delete('b');
    await next({ kind: 'unsent', detail: 'Not connected.' });
    shownIds.add('b');
    assert.deepEqual([modelUnsent(port), toasts], [null, [['Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.', true]]]);
    assert.deepEqual([modelAsked(undefined), modelUnsent(undefined)], [null, null]);
});
