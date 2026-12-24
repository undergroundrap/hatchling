// What starts the agent, or gives it the owner's words, passes one check on its
// way to the broker (#612): every action of the protocol says whether it does,
// and there's one place where any is sent.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { LiveClient } from '../../dist/app/adapters/live/client.js';
import { SAMPLE_WELCOME } from '../../dist/app/adapters/live/fixtures.js';
import { WIRE_DEFINITIONS } from '../../dist/app/adapters/live/protocol/wire.js';
import { STARTS, silence } from '../../dist/app/adapters/live/starts.js';
const actions = WIRE_DEFINITIONS.UiAction.oneOf.map(({ properties }) => properties.action.const);
/** What each of the owner's ways to have the agent start sends: a new one is looked at here before it's let by. */
const KNOWN = { send_message: 'starts', keep_going: 'starts', attach_artifact: 'starts', start_call: 'starts', call_sound: 'sound' };
test('every action of the protocol is said to start the agent, or not to', () => {
    assert.deepEqual(Object.keys(STARTS).sort(), [...actions].sort());
    assert.deepEqual(Object.fromEntries(Object.entries(STARTS).filter(([, kind]) => kind !== 'no')), KNOWN);
    // One that carries the owner's words in a chat is more than it says, if it isn't known.
    const talks = WIRE_DEFINITIONS.UiAction.oneOf.filter(({ properties }) => 'chat_id' in properties && ('text' in properties || 'message_id' in properties)).map(({ properties }) => properties.action.const);
    assert.deepEqual(talks.filter(action => STARTS[action] === 'no'), []);
});
test('an action is sent from one place alone, which asks first', () => {
    const src = new URL('../../src/', import.meta.url);
    const senders = readdirSync(src, { recursive: true }).filter(path => path.endsWith('.ts') && !path.includes('generated')).filter(path => /encodeRequest\(|type: 'action'[,\s]/u.test(readFileSync(new URL(path.replaceAll('\\', '/'), src), 'utf8')) && !path.endsWith('decode.ts'));
    assert.deepEqual(senders.map(path => path.replaceAll('\\', '/')), ['adapters/live/client.ts']);
    assert.equal(readFileSync(new URL('adapters/live/client.ts', src), 'utf8').split("type: 'action'").length, 2);
});
test('each that starts the agent is held back while there’s a reason, a call’s sound is silence, and the rest go', async () => {
    const sent = [];
    let handlers;
    const client = new LiveClient({ connect: given => { handlers = given; }, close() { }, wait: () => () => undefined, send: frame => sent.push(JSON.parse(frame)) }, 'test-ui', () => undefined);
    client.connect();
    handlers.opened();
    handlers.received(JSON.stringify(SAMPLE_WELCOME));
    const asked = [];
    client.guard((chatId, isSound) => { asked.push([chatId, isSound]); return 'Not yet.'; });
    for (const action of actions) {
        sent.length = asked.length = 0;
        const reply = client.request(`r-${action}`, { action, chat_id: 'chat-7', data: 'AQID' });
        if (STARTS[action] === 'starts') {
            assert.deepEqual([await reply, sent, asked], [{ kind: 'unsent', detail: 'Not yet.', held: 'file' }, [], [['chat-7', false]]], action);
        }
        else {
            assert.deepEqual([sent.length, sent[0].action.data], [1, STARTS[action] === 'sound' ? 'AAAA' : 'AQID'], action);
            assert.deepEqual(asked, STARTS[action] === 'sound' ? [[null, true]] : []);
        }
    }
    // One that names no chat is asked about all the same.
    assert.equal(client.held({ action: 'keep_going' }), 'Not yet.');
    assert.deepEqual(asked.at(-1), [null, false]);
    client.guard(() => '');
    sent.length = 0;
    void client.request('again', { action: 'send_message', chat_id: 'chat-7', text: 'Go' });
    void client.request('sound', { action: 'call_sound', call_id: 'c', seq: 0, data: 'AQID' });
    assert.deepEqual([sent.length, sent[1].action.data], [2, 'AQID']);
    assert.equal(silence('AQIDBA=='), 'AAAAAA==');
});
test('what waits for a choice of a model is answered when the connection is lost, by the client itself', async () => {
    const sent = [];
    let handlers;
    const client = new LiveClient({ connect: given => { handlers = given; }, close() { }, wait: () => () => undefined, send: frame => sent.push(JSON.parse(frame)) }, 'test-ui', () => undefined);
    client.connect();
    handlers.opened();
    handlers.received(JSON.stringify(SAMPLE_WELCOME));
    sent.length = 0;
    const said = () => sent.splice(0).map(({ action }) => action.action);
    // Settled, it goes in order; a call's end after what was said in it, and at once when nothing was.
    for (const isTaken of [true, false]) {
        const settle = client.hold();
        const end = { action: 'end_call', call_id: 'c' };
        void client.request(`end-${isTaken}`, end);
        void client.request(`first-${isTaken}`, { action: 'new_conversation', chat_id: 'chat-7' });
        void client.request(`go-${isTaken}`, { action: 'keep_going', chat_id: 'chat-7' });
        void client.request(`sound-${isTaken}`, { action: 'call_sound', call_id: 'c', seq: 0, data: 'AQID' });
        void client.request(`later-${isTaken}`, end);
        // Asked to go on in the one that ends, the agent isn't in the new one.
        void client.request(`new-${isTaken}`, { action: 'new_conversation', chat_id: 'chat-7' });
        assert.deepEqual(said(), ['end_call', 'new_conversation']);
        settle(isTaken);
        assert.deepEqual(said(), [...(isTaken ? ['keep_going'] : []), 'call_sound', 'end_call', 'new_conversation']);
    }
    const before = client.waiting(), settled = client.hold();
    const replies = [client.request('go', { action: 'keep_going', chat_id: 'chat-7' }), client.request('go', { action: 'keep_going', chat_id: 'chat-7' }), client.request('sound', { action: 'call_sound', call_id: 'c', seq: 0, data: 'AQID' })];
    assert.deepEqual([sent, client.waiting(), replies[0] === replies[1]], [[], before + 2, true]);
    handlers.closed('Gone.');
    const [first, , sound] = await Promise.all(replies);
    assert.deepEqual([first.kind, first.held, sound.kind, sent, client.waiting()], ['unsent', 'choice', 'unsent', [], 0]);
    // The choice that ends after that has nothing left to let go of.
    settled(true);
    assert.deepEqual(sent, []);
});
