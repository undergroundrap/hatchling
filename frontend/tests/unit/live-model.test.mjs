// The model Hatchling uses, over a fake client: read when the connection opens
// and on refresh, chosen by the owner, and every broker answer as a state or
// message the view can say.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveModel, modelOf } from '../../dist/app/adapters/live/model.js';
import { fitLine, inUse, sourceLine, switchAsk, whereLine } from '../../dist/app/features/settings/model.js';
import { hostOf, isSameServer, onThisMachine, whereShort } from '../../dist/app/session/model.js';
/** A client that answers each request from a script, and records it. */
class FakeClient {
    sent = [];
    listeners = [];
    state = { kind: 'reconnecting', detail: '' };
    constructor(answers = []) {
        this.answers = answers;
    }
    subscribe(listener) { this.listeners.push(listener); return () => { }; }
    connection() { return this.state; }
    set(kind) {
        this.state = { kind, detail: '' };
        for (const listener of this.listeners)
            listener();
    }
    request(id, action) {
        this.sent.push(action);
        const next = this.answers.shift();
        assert.ok(next !== undefined, `no answer scripted for ${JSON.stringify(action)}`);
        return Promise.resolve(next);
    }
}
const WIRE = { endpoint: 'http://localhost:11434/v1', configured: 'qwen3.5:9b', available: ['gemma4:12b', 'qwen3.5:9b'], window: 32768, size: 6600000000, on_cpu: 0 };
const model = wire => ({ kind: 'answered', result: { result: 'model', model: wire } });
const refused = reason => ({ kind: 'answered', result: { result: 'refused', reason } });
/** The server a choice is made for, as it was shown; and one alone, with no name to tell it by. */
const SHOWN = { server: 'anthropic', endpoint: 'https://api.anthropic.com/v1' }, ALONE = { server: null, endpoint: WIRE.endpoint }, NOWHERE = { server: null, endpoint: null };
const flush = () => new Promise(resolve => setImmediate(resolve));
const surface = answers => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const live = new LiveModel(client, () => { changes++; }, () => `r${++serial}`);
    return { client, live, changes: () => changes };
};
test('the broker\'s word reads in the app\'s, each part absent as none', () => {
    assert.deepEqual(modelOf({ ...WIRE, chosen: 'gemma4:12b' }), { endpoint: 'http://localhost:11434/v1', configured: 'qwen3.5:9b', chosen: 'gemma4:12b', available: ['gemma4:12b', 'qwen3.5:9b'], window: 32768, size: 6600000000, onCpu: 0, other: null, switched: false, servers: [], server: null, reasoningConfigured: 'provider-default', reasoningChosen: null });
    assert.deepEqual(modelOf({}), { endpoint: null, configured: null, chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false, servers: [], server: null, reasoningConfigured: 'provider-default', reasoningChosen: null });
    const thinking = modelOf({ reasoning_configured: 'disabled', reasoning_chosen: 'high' });
    assert.deepEqual([thinking.reasoningConfigured, thinking.reasoningChosen], ['disabled', 'high']);
    assert.deepEqual(modelOf({ other: { endpoint: 'https://openrouter.ai/api/v1', name: 'n' }, switched: true }).other, { label: null, endpoint: 'https://openrouter.ai/api/v1', name: 'n' });
    // Every server, by its name, and the one in use (WO-066).
    const listed = modelOf({ servers: [{ label: 'first', endpoint: 'http://localhost:11434/v1', name: 'qwen3.5:9b' }, { label: 'anthropic' }], server: 'anthropic' });
    assert.deepEqual(listed.servers, [{ label: 'first', endpoint: 'http://localhost:11434/v1', name: 'qwen3.5:9b' }, { label: 'anthropic', endpoint: null, name: null }]);
    assert.equal(listed.server, 'anthropic');
    assert.equal(modelOf({ switched: true }).switched, true);
    assert.deepEqual(modelOf({ other: {} }).other, { label: null, endpoint: null, name: null });
});
test('the model is read once each time the connection opens, and on refresh', async () => {
    const { client, live, changes } = surface([model(WIRE), model({ ...WIRE, window: 65536 }), { kind: 'failed', detail: 'Not connected.' }, refused('not_granted'), { kind: 'answered', result: { result: 'usage', usage: {} } }]);
    assert.deepEqual(live.current(), { kind: 'unread' });
    client.set('ready');
    client.set('ready');
    await flush();
    assert.deepEqual(client.sent, [{ action: 'read_model' }], 'once while it stays open');
    assert.equal(live.current().kind, 'read');
    assert.equal(live.current().model.window, 32768);
    await live.refresh();
    assert.equal(live.current().model.window, 65536);
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'Not connected.' });
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'This connection may not read the model.', refused: 'may-not' });
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'Hatchling answered with something else.' });
    assert.equal(changes(), 5);
});
test('checked before a choice is sent, the model is as it\'s answered, and what was read stays when it isn\'t', async () => {
    const { live, changes } = surface([model(WIRE), model({ ...WIRE, window: 65536 }), { kind: 'unsent', detail: 'Not connected.' }, refused('not_granted')]);
    await live.refresh();
    assert.equal((await live.check()).model.window, 65536);
    const now = live.current();
    assert.equal(now.model.window, 65536);
    assert.deepEqual(await live.check(), { kind: 'failed', detail: 'Not connected.' });
    assert.deepEqual(await live.check(), { kind: 'failed', detail: 'This connection may not read the model.', refused: 'may-not' });
    assert.equal(live.current(), now);
    assert.equal(changes(), 2);
});
test('a choice is answered with the model as it stands, and none goes back to the installed one', async () => {
    const { client, live, changes } = surface([model({ ...WIRE, ...SHOWN, chosen: 'gemma4:12b' }), model(WIRE), model({ available: [] })]);
    assert.deepEqual(await live.choose('gemma4:12b', SHOWN), { ok: true, message: 'Hatchling uses gemma4:12b from your next message.' });
    assert.equal(live.current().model.chosen, 'gemma4:12b');
    assert.deepEqual(await live.choose(null, ALONE), { ok: true, message: 'Back to qwen3.5:9b, from your next message.' });
    assert.deepEqual(await live.choose(null, NOWHERE), { ok: true, message: 'Back to the installed model, from your next message.' });
    assert.deepEqual(client.sent, [{ action: 'set_model', name: 'gemma4:12b', ...SHOWN }, { action: 'set_model', endpoint: WIRE.endpoint }, { action: 'set_model' }], 'each says which server it\'s for, as far as one was shown');
    assert.equal(changes(), 3);
});
test('a choice not kept says why, and changes nothing', async () => {
    const { live, changes } = surface([refused('bad_request'), refused('unavailable'), refused('not_granted'), refused('not_connected'), { kind: 'failed', detail: 'Not connected.' }, { kind: 'answered', result: { result: 'usage', usage: {} } }]);
    assert.deepEqual(await live.choose('mistral', SHOWN), { ok: false, message: 'Hatchling didn’t take that model: its server has none by that name.', refused: 'as-asked' });
    const unavailable = await live.choose('m', SHOWN);
    assert.match(unavailable.message, /spending limit, the main chat says so\. If not, scheduling may be off/);
    assert.equal(unavailable.refused, 'otherwise', 'only a choice it can\'t take may be for another server');
    assert.equal((await live.choose('m', SHOWN)).message, 'This connection may not choose the model.');
    assert.equal((await live.choose('m', SHOWN)).message, 'Not connected.');
    assert.deepEqual(await live.choose('m', SHOWN), { ok: false, message: 'Not connected.' });
    assert.deepEqual(await live.choose('m', SHOWN), { ok: false, message: 'Hatchling answered with something else.' });
    assert.deepEqual(live.current(), { kind: 'unread' });
    assert.equal(changes(), 0);
});
test('going back refused says that, and nothing of a name the server doesn\'t have', async () => {
    const { live } = surface([refused('bad_request'), refused('not_granted')]);
    assert.deepEqual(await live.choose(null, SHOWN), { ok: false, message: 'Hatchling didn’t take your choice to go back to the model set up. Look again before you choose.', refused: 'as-asked' });
    assert.equal((await live.choose(null, SHOWN)).message, 'This connection may not choose the model.');
});
const ANOTHER = 'Hatchling took your choice, but another model answers now.';
const CHOSEN_THERE = 'Hatchling uses that server, but not the model it’s set up with: another one is chosen there.';
/** Each choice for the server shown, where `claude-opus-5-5` is set up, and what of the answer is as it asked. */
const THERE = { ...SHOWN, configured: 'claude-opus-5-5', chosen: null };
const CHOICES = [
    [live => live.choose('gemma4:12b', SHOWN), { chosen: 'gemma4:12b' }],
    [live => live.choose(null, SHOWN), {}],
    [live => live.chooseReasoning('high', THERE), { reasoning_chosen: 'high' }],
    [live => live.chooseReasoning(null, THERE), {}],
    // It may have been in use already, with that model chosen on it: nothing says which came first.
    [live => live.switchServer(SHOWN.server, SHOWN.endpoint), {}, CHOSEN_THERE],
];
test('a choice taken, as another model was chosen on the same server by the time it\'s answered: it names the one that answers, never the one that doesn\'t', async () => {
    for (const [choose, taken, said = ANOTHER] of CHOICES) {
        const { live, changes } = surface([model({ ...WIRE, ...SHOWN, configured: 'claude-opus-5-5', ...taken, chosen: 'third' })]);
        const { ok, message, overtaken } = await choose(live);
        assert.deepEqual([ok, overtaken, changes(), live.current().model.chosen], [false, true, 1, 'third']);
        assert.ok(message.startsWith(`${said} It’s third, hosted at api.anthropic.com.`));
    }
    // The model set up there, as the one chosen was let go of since.
    const { live } = surface([model({ ...WIRE, ...SHOWN })]);
    assert.equal((await live.choose('gemma4:12b', SHOWN)).message, 'Hatchling took your choice, but another model answers now. It’s qwen3.5:9b, hosted at api.anthropic.com.');
    // How hard a model thinks is chosen for the one shown: on another, it's said of that one.
    const thinks = surface([model({ ...WIRE, ...SHOWN, chosen: 'third', reasoning_chosen: 'high' })]);
    assert.equal((await thinks.live.chooseReasoning('high', THERE)).message, 'Hatchling took your choice, but another model answers now. It’s third, hosted at api.anthropic.com. It thinks at high.');
    const off = surface([model({ ...WIRE, ...SHOWN, chosen: 'third', reasoning_chosen: 'disabled' })]);
    assert.equal((await off.live.chooseReasoning('high', THERE)).message, `${ANOTHER} It’s third, hosted at api.anthropic.com. It answers with thinking off.`);
    // The one that was chosen, by its name, is the one set up: that's no other.
    const same = surface([model({ ...WIRE, ...SHOWN })]);
    assert.equal((await same.live.choose('qwen3.5:9b', SHOWN)).ok, true);
});
test('a level taken, as another was chosen by the time it\'s answered: it says the one that\'s in use', async () => {
    const at = async (reasoning, wire) => surface([model({ ...WIRE, ...SHOWN, configured: 'claude-opus-5-5', ...wire })]).live.chooseReasoning(reasoning, THERE);
    for (const [reasoning, wire, says] of [
        ['high', { reasoning_chosen: 'low' }, 'It thinks at low.'], ['high', { reasoning_configured: 'disabled' }, 'It answers with thinking off.'], [null, { reasoning_configured: 'disabled', reasoning_chosen: 'low' }, 'It thinks at low.'],
    ])
        assert.deepEqual(await at(reasoning, wire), { ok: false, message: `Hatchling took your choice, but how hard the model thinks was changed again since. ${says}`, overtaken: true });
    // Back to the setting, kept as a choice of the same level: it's what was asked for.
    assert.equal((await at(null, { reasoning_configured: 'low', reasoning_chosen: 'low' })).ok, true);
});
test('a choice taken for the server that was shown, as another answers by the time it\'s answered: it says which, and that it isn\'t what was chosen', async () => {
    const there = { ...WIRE, ...SHOWN, configured: 'claude-opus-5-5' };
    for (const [choose, taken] of CHOICES) {
        assert.equal((await choose(surface([model({ ...there, ...taken })]).live)).ok, true, 'the one shown answers');
        // By its name, or by its address alone.
        for (const now of [{ ...there, server: 'router' }, { ...there, endpoint: 'https://openrouter.ai/api/v1' }]) {
            const { live, changes } = surface([model(now)]);
            const { ok, message, refused: why, overtaken } = await choose(live);
            assert.deepEqual([ok, why, overtaken, changes(), live.current().model.server, live.current().model.endpoint], [false, undefined, true, 1, now.server, now.endpoint]);
            assert.match(message, /^Hatchling took your choice for the server you were shown, but another server answers now\. It’s claude-opus-5-5, hosted at /u);
        }
    }
    const { live } = surface([model({ ...WIRE, server: 'local', chosen: 'gemma4:12b' })]);
    assert.equal((await live.choose('m', SHOWN)).message, 'Hatchling took your choice for the server you were shown, but another server answers now. It’s gemma4:12b, on this machine.');
});
test('one server is told from another as the broker tells them', () => {
    const at = (server, endpoint) => ({ server, endpoint });
    const here = 'http://localhost:11434/v1';
    for (const [one, other] of [
        [at('a', here), at('a', here)], [at(null, null), at(null, null)],
        // One that was alone had no name: it's the first, once there's a second.
        [at(null, here), at('first', here)],
        // This machine, by its number and by its name.
        [at('a', 'http://127.0.0.1:11434/v1'), at('a', here)], [at('a', 'http://127.0.0.1'), at('a', 'http://localhost')], [at('a', 'http://127.0.0.1/v1'), at('a', 'http://localhost/v1')],
    ])
        assert.deepEqual([isSameServer(one, other), isSameServer(other, one)], [true, true], JSON.stringify([one, other]));
    for (const [one, other] of [
        [at('a', here), at('b', here)], [at(null, here), at('other', here)], [at('a', here), at('a', null)],
        [at('a', here), at('a', 'http://localhost:11435/v1')], [at('a', 'https://127.0.0.1:11434/v1'), at('a', 'https://localhost:11434/v1')],
        [at('a', 'http://127.0.0.1.example/v1'), at('a', 'http://localhost.example/v1')],
    ])
        assert.deepEqual([isSameServer(one, other), isSameServer(other, one)], [false, false], JSON.stringify([one, other]));
});
test('the section says the model in use, where it came from, and how it fits', () => {
    const view = { endpoint: 'http://localhost:11434/v1', configured: 'qwen3.5:9b', chosen: null, available: ['qwen3.5:9b'], window: 32768, size: 6600000000, onCpu: 0 };
    assert.equal(inUse(view), 'qwen3.5:9b');
    assert.equal(inUse({ ...view, chosen: 'gemma4:12b' }), 'gemma4:12b');
    assert.equal(sourceLine(view), 'The model Hatchling was installed with.');
    assert.equal(sourceLine({ ...view, chosen: 'gemma4:12b' }), 'You chose it; Hatchling was installed with qwen3.5:9b.');
    assert.equal(sourceLine({ ...view, chosen: 'gemma4:12b', configured: null }), 'You chose it.');
    assert.equal(fitLine(view), 'A 32,768-token window. All on the GPU (6.6 GB).');
    assert.equal(fitLine({ ...view, size: 10700000000, onCpu: 900000000, window: 131072 }), 'A 131,072-token window. 0.9 GB of its 10.7 GB runs on the CPU, more slowly: free the GPU’s memory, or give it a smaller window.');
    assert.equal(fitLine({ ...view, window: null, size: null, onCpu: null }), 'Its window is known once the model has loaded.');
    assert.equal(fitLine({ ...view, onCpu: null }), 'A 32,768-token window.');
});
test('a switch is answered with the model as it stands, and says where it answers', async () => {
    const hosted = { endpoint: 'https://openrouter.ai/api/v1', configured: 'nemotron', other: { endpoint: 'http://localhost:11434/v1', name: 'qwen3.5:9b' }, switched: true, server: 'other' };
    const { client, live, changes } = surface([model(hosted), model(WIRE), model({})]);
    assert.deepEqual(await live.switchServer('other', 'https://openrouter.ai/api/v1'), { ok: true, message: 'Hatchling uses nemotron, hosted at openrouter.ai, from your next message.' });
    assert.equal(live.current().model.switched, true);
    assert.deepEqual(await live.switchServer('first', 'http://localhost:11434/v1'), { ok: true, message: 'Hatchling uses qwen3.5:9b, on this machine, from your next message.' });
    assert.deepEqual(await live.switchServer('first', null), { ok: true, message: 'Hatchling uses the other model, on its server, from your next message.' });
    assert.equal(changes(), 3);
    // Each by its name, with where the owner was told it answers when there's somewhere.
    assert.deepEqual(client.sent, [
        { action: 'switch_model_server', other: true, server: 'other', endpoint: 'https://openrouter.ai/api/v1' },
        { action: 'switch_model_server', other: false, server: 'first', endpoint: 'http://localhost:11434/v1' },
        { action: 'switch_model_server', other: false, server: 'first' },
    ]);
});
test('a switch to a server by its name sends the name, and where it was shown', async () => {
    const named = { endpoint: 'https://api.anthropic.com/v1', configured: 'claude-opus-5-5', switched: true, server: 'anthropic', servers: [{ label: 'first' }, { label: 'anthropic' }] };
    const { client, live } = surface([model(named)]);
    assert.deepEqual(await live.switchServer('anthropic', 'https://api.anthropic.com/v1'), { ok: true, message: 'Hatchling uses claude-opus-5-5, hosted at api.anthropic.com, from your next message.' });
    assert.equal(live.current().model.server, 'anthropic');
    assert.deepEqual(client.sent, [{ action: 'switch_model_server', other: true, server: 'anthropic', endpoint: 'https://api.anthropic.com/v1' }]);
});
test('a switch refused says why, and changes nothing', async () => {
    const { live, changes } = surface([refused('bad_request'), refused('unavailable'), refused('not_granted'), refused('not_connected'), { kind: 'failed', detail: 'Not connected.' }, { kind: 'answered', result: { result: 'usage', usage: {} } }]);
    assert.match((await live.switchServer('other', null)).message, /isn’t set up to switch to, or it changed since you were shown it/);
    assert.match((await live.switchServer('other', null)).message, /no spending limit could be set\. The main chat says if it was the limit\. If not, `hatchling-broker doctor`, run as root, or its log says which/);
    assert.equal((await live.switchServer('other', null)).message, 'This connection may not switch the model.');
    assert.equal((await live.switchServer('other', null)).message, 'Not connected.');
    assert.deepEqual(await live.switchServer('other', null), { ok: false, message: 'Not connected.' });
    assert.deepEqual(await live.switchServer('other', null), { ok: false, message: 'Hatchling answered with something else.' });
    assert.deepEqual(live.current(), { kind: 'unread' });
    assert.equal(changes(), 0);
});
test("the section says where the owner's words go, and asks before a switch sends them elsewhere", () => {
    const view = { endpoint: 'http://localhost:11434/v1', configured: 'qwen3.5:9b', chosen: null, available: null, window: null, size: null, onCpu: null, other: null, switched: false };
    assert.equal(whereLine(view), 'It answers on this machine: your words stay here.');
    assert.equal(whereLine({ ...view, endpoint: 'https://openrouter.ai/api/v1' }), 'It answers at openrouter.ai: your words go to its provider.');
    assert.equal(whereLine({ ...view, endpoint: null }), 'No server is set for it.');
    assert.equal(sourceLine({ ...view, switched: true }), 'The model set up on this server.');
    assert.equal(sourceLine({ ...view, switched: true, chosen: 'm' }), 'You chose it; this server was set up with qwen3.5:9b.');
    const away = switchAsk({ endpoint: 'https://openrouter.ai/api/v1', name: 'nemotron' });
    assert.equal(away.title, 'Send your words to openrouter.ai?');
    assert.match(away.description, /go to openrouter.ai for nemotron to answer/);
    assert.match(away.description, /what you’ve already said to it/);
    assert.match(away.description, /switch back here any time/);
    const home = switchAsk({ endpoint: 'http://127.0.0.1:11434/v1', name: null });
    assert.equal(home.title, 'Switch to the other model, on this machine?');
    assert.match(home.description, /your words stay here/);
    assert.equal(switchAsk({ endpoint: null, name: 'm' }).title, 'Send your words to its server?');
});
test("a server on this machine is localhost's, in plain HTTP", () => {
    for (const endpoint of ['http://localhost:11434/v1', 'http://127.0.0.1:8080', 'http://localhost/'])
        assert.ok(onThisMachine(endpoint), endpoint);
    for (const endpoint of [null, 'https://localhost:11434/v1', 'http://localhost.evil.example/v1', 'http://127.0.0.1.nip.io/v1', 'http://models.lan:11434/v1'])
        assert.ok(!onThisMachine(endpoint), String(endpoint));
    assert.equal(hostOf('https://openrouter.ai/api/v1'), 'openrouter.ai');
    assert.equal(hostOf('not a url'), 'not a url');
    assert.equal(whereShort(null), 'on its server');
});
test('how hard the model thinks is chosen for it, answered with the model as it stands; none goes back to the setting (WO-063)', async () => {
    const { client, live, changes } = surface([
        model({ ...WIRE, ...SHOWN, chosen: 'gemma4:12b', reasoning_chosen: 'high' }),
        model({ ...WIRE, reasoning_configured: 'disabled' }),
        model({ reasoning_chosen: 'low' }),
    ]);
    assert.deepEqual(await live.chooseReasoning('high', { ...THERE, chosen: 'gemma4:12b' }), { ok: true, message: 'gemma4:12b thinks at high from your next message.' });
    assert.equal(live.current().model.reasoningChosen, 'high');
    assert.deepEqual(await live.chooseReasoning(null, { ...ALONE, configured: WIRE.configured, chosen: null }), { ok: true, message: 'Back to Hatchling’s setting, off, from your next message.' });
    assert.deepEqual(await live.chooseReasoning('low', { ...NOWHERE, configured: null, chosen: null }), { ok: true, message: 'The model thinks at low from your next message.' });
    assert.deepEqual(client.sent, [{ action: 'set_model_reasoning', reasoning: 'high', ...SHOWN }, { action: 'set_model_reasoning', endpoint: WIRE.endpoint }, { action: 'set_model_reasoning', reasoning: 'low' }]);
    assert.equal(changes(), 3);
});
test('a thinking choice not kept says why, and changes nothing', async () => {
    const { live, changes } = surface([refused('bad_request'), refused('unavailable'), refused('not_granted'), refused('not_connected'), { kind: 'failed', detail: 'Not connected.' }, { kind: 'answered', result: { result: 'usage', usage: {} } }]);
    assert.deepEqual(await live.chooseReasoning('max', SHOWN), { ok: false, message: 'Hatchling couldn’t keep a choice for this model: its server’s address and name are too long to keep.', refused: 'as-asked' });
    assert.match((await live.chooseReasoning('max', SHOWN)).message, /scheduling is on and a model is set/);
    assert.equal((await live.chooseReasoning('max', SHOWN)).message, 'This connection may not choose how hard the model thinks.');
    assert.equal((await live.chooseReasoning('max', SHOWN)).message, 'Not connected.');
    assert.deepEqual(await live.chooseReasoning(null, SHOWN), { ok: false, message: 'Not connected.' });
    assert.deepEqual(await live.chooseReasoning('max', SHOWN), { ok: false, message: 'Hatchling answered with something else.' });
    assert.deepEqual(live.current(), { kind: 'unread' });
    assert.equal(changes(), 0);
});
