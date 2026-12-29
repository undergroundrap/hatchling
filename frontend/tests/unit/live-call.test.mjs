// A call with the agent (WO-049), end to end over a fake transport and a fake
// microphone: asked for in order, its sound sent in order, what the broker
// says of it shown and played, and each way it ends letting the microphone go.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { bytesOf, samplesOf } from '../../dist/app/adapters/live/call.js';
import { LiveClient } from '../../dist/app/adapters/live/client.js';
import { SAMPLE_WELCOME } from '../../dist/app/adapters/live/fixtures.js';
import { base64 } from '../../dist/app/adapters/live/inbox.js';
class FakeTransport {
    sent = [];
    respond = () => undefined;
    connect(handlers) { this.handlers = handlers; }
    send(text) {
        const frame = JSON.parse(text);
        this.sent.push(frame);
        if (frame.type !== 'action')
            return;
        const result = this.respond(frame.action);
        if (result !== undefined)
            queueMicrotask(() => this.deliver({ type: 'action_result', request_id: frame.request_id, result }));
    }
    close() { }
    wait() { return () => undefined; }
    deliver(frame) { this.handlers.received(JSON.stringify(frame)); }
    drop() { this.handlers.closed('The network went away.'); }
    actions() { return this.sent.filter(frame => frame.type === 'action' && /call|speaking/u.test(frame.action.action)).map(frame => frame.action); }
}
/** A microphone and loudspeaker that write down what's asked of them. */
class FakeSound {
    log = [];
    answer = Promise.resolve('open');
    open(heard, lost) {
        this.log.push('open');
        this.heard = heard;
        this.lost = lost;
        return this.answer;
    }
    play(samples) { this.log.push([...samples]); }
    mute() { this.log.push('mute'); }
    again = Promise.resolve('open');
    unmute() { this.log.push('unmute'); return this.again; }
    hush() { this.log.push('hush'); }
    name = 'Desk microphone';
    microphone() { return this.name; }
    level(of) { return of === 'played' ? 0.7 : 0.3; }
    close() { this.log.push('close'); }
}
const settle = async () => {
    for (let i = 0; i < 10; i++)
        await new Promise(resolve => setImmediate(resolve));
};
const broker = (action) => {
    switch (action.action) {
        case 'start_call': return { result: 'call_started', call_id: 'call-1' };
        case 'call_sound':
        case 'stop_speaking':
        case 'end_call': return { result: 'call_taken', call_id: action.call_id };
        default: return undefined;
    }
};
function connected(respond = broker, open = true) {
    const transport = new FakeTransport();
    transport.respond = respond;
    const sound = new FakeSound();
    const adapter = new LiveAdapter(transport, 'test-ui', undefined, sound);
    if (open) {
        transport.handlers.opened();
        transport.deliver(SAMPLE_WELCOME);
    }
    const told = (update, call_id = 'call-1') => transport.deliver({ type: 'call', call_id, update });
    return { transport, sound, call: adapter.call, adapter, told };
}
async function calling(respond) {
    const made = connected(respond);
    made.call.start();
    await settle();
    return made;
}
/** What the page is shown of the call, but for how long it takes to be ready. */
const shown = (call) => { const { ready, ...rest } = call.current(); return rest; };
const on = (fields) => ({ kind: 'on', phase: 'getting_ready', muted: false, unsent: null, ...fields });
const sound = (seq, samples) => ({ action: 'call_sound', call_id: 'call-1', seq, data: base64(bytesOf(Int16Array.from(samples))) });
test('a call is offered in the main chat alone, and only with a microphone to offer', () => {
    const { call } = connected();
    assert.equal(call.takes('main'), true);
    assert.equal(call.takes('chat-2'), false);
    assert.deepEqual(call.current(), { kind: 'none' });
    const transport = new FakeTransport();
    const bare = new LiveAdapter(transport).call;
    assert.equal(bare.takes('main'), false);
    bare.start();
    assert.deepEqual(bare.current(), { kind: 'none' });
});
test('the microphone is asked for first, then the broker, and one call is made however often it is asked', async () => {
    const { transport, sound: mic, call } = connected();
    let allow;
    mic.answer = new Promise(resolve => { allow = resolve; });
    call.start();
    call.start();
    assert.deepEqual(shown(call), on({ phase: 'microphone' }));
    await settle();
    assert.deepEqual(transport.actions(), []);
    mic.heard(Int16Array.of(9));
    transport.respond = () => undefined;
    allow('open');
    await settle();
    assert.deepEqual(shown(call), on({ phase: 'starting' }));
    mic.heard(Int16Array.of(9));
    const asked = transport.sent.at(-1);
    assert.deepEqual(transport.actions(), [{ action: 'start_call', chat_id: 'local' }], 'nothing heard before it started is sent');
    transport.deliver({ type: 'action_result', request_id: asked.request_id, result: { result: 'call_started', call_id: 'call-1' } });
    await settle();
    assert.deepEqual(shown(call), on({}));
    assert.deepEqual(mic.log, ['open']);
});
test('what is heard goes up in order, and silence while it is muted', async () => {
    const { transport, sound: mic, call } = await calling();
    mic.heard(Int16Array.of(1, -2, 32767, -32768));
    call.mute(true);
    assert.equal(call.current().muted, true);
    mic.heard(Int16Array.of(5, 6));
    call.mute(false);
    mic.heard(Int16Array.of(8));
    assert.equal(call.current().muted, true, 'until it’s open again');
    await settle();
    assert.equal(call.current().muted, false);
    mic.heard(Int16Array.of(7));
    await settle();
    assert.deepEqual(mic.log, ['open', 'mute', 'unmute']);
    assert.deepEqual(transport.actions().slice(1), [sound(0, [1, -2, 32767, -32768]), sound(1, [0, 0]), sound(2, [0]), sound(3, [7])]);
    assert.equal(call.current().kind, 'on');
});
test('the microphone is let go of once, asked for again once, and a call without it is over', async () => {
    for (const [answer, why] of [['refused', /didn’t let/u], ['missing', /wasn’t found again/u]]) {
        const { transport, sound: mic, call } = await calling();
        call.mute(false);
        call.mute(true);
        call.mute(true);
        let give;
        mic.again = new Promise(resolve => { give = resolve; });
        call.mute(false);
        call.mute(false);
        assert.deepEqual(mic.log, ['open', 'mute', 'unmute']);
        give(answer);
        await settle();
        assert.match(call.current().detail, why);
        assert.equal(transport.actions().at(-1).action, 'end_call');
    }
    // However often.
    const often = await calling();
    for (const muted of [true, false, true, false]) {
        often.call.mute(muted);
        await settle();
        assert.equal(often.call.current().muted, muted);
    }
    // One that ended meanwhile stays as it ended.
    const { sound: mic, call } = await calling();
    call.mute(true);
    call.mute(false);
    call.end();
    await settle();
    assert.deepEqual(call.current(), { kind: 'none' });
    // Nor is there one to let go of while it's being asked for.
    const asking = connected();
    asking.sound.answer = new Promise(() => undefined);
    asking.call.start();
    asking.call.mute(true);
    assert.deepEqual([asking.sound.log, asking.call.current().muted], [['open'], false]);
    assert.deepEqual(mic.log, ['open', 'mute', 'unmute', 'close']);
});
test('a connection too slow for the sound ends the call, and not one that is only behind', async () => {
    const { transport, sound: mic, call } = await calling(action => action.action === 'call_sound' ? undefined : broker(action) ?? { result: 'refused', reason: 'unavailable' });
    const answer = () => {
        const asked = transport.sent.find(frame => frame.action?.action === 'call_sound');
        transport.deliver({ type: 'action_result', request_id: asked.request_id, result: { result: 'call_taken', call_id: 'call-1' } });
    };
    for (let i = 0; i < 50; i++)
        mic.heard(Int16Array.of(1));
    answer();
    await settle();
    mic.heard(Int16Array.of(1));
    assert.equal(call.current().kind, 'on');
    mic.heard(Int16Array.of(1));
    assert.match(call.current().detail, /too slow/u);
    assert.equal(transport.actions().at(-1).action, 'end_call');
    assert.deepEqual(mic.log, ['open', 'close']);
});
test('a broker busy with something else of this page’s is waited for, though not for good', async () => {
    // What else the page asked for as it connected isn't answered here.
    const { transport, sound: mic, call } = await calling(action => action.action === 'start_call' ? broker(action) : undefined);
    for (let i = 0; i < 600; i++)
        mic.heard(Int16Array.of(1));
    assert.equal(call.current().kind, 'on');
    mic.heard(Int16Array.of(1));
    assert.match(call.current().detail, /too slow/u);
    assert.equal(transport.actions().at(-1).action, 'end_call');
});
test('what waited for something else may go on waiting once that is done, until it is few again', async () => {
    const { transport, sound: mic, call } = await calling(action => action.action === 'start_call' ? broker(action) : undefined);
    const answered = new Set();
    const answer = (is, count) => {
        for (const frame of transport.sent.filter(sent => sent.action !== undefined && sent.action.action !== 'start_call' && is(sent.action.action) && !answered.has(sent.request_id)).slice(0, count)) {
            answered.add(frame.request_id);
            transport.deliver({ type: 'action_result', request_id: frame.request_id, result: { result: 'call_taken', call_id: 'call-1' } });
        }
    };
    const says = (count) => {
        for (let i = 0; i < count; i++)
            mic.heard(Int16Array.of(1));
    };
    says(200);
    // What's asked because of an answer is answered too.
    for (let i = 0; i < 5; i++) {
        answer(name => name !== 'call_sound', Infinity);
        await settle();
    }
    says(1);
    assert.equal(call.current().kind, 'on', 'its answer came before the sound’s');
    answer(name => name === 'call_sound', 152);
    await settle();
    says(1);
    assert.equal(call.current().kind, 'on');
    says(1);
    assert.match(call.current().detail, /too slow/u);
});
test('samples travel 16-bit and little-endian', () => {
    assert.deepEqual([...bytesOf(Int16Array.of(1, -2))], [1, 0, 254, 255]);
    assert.deepEqual([...samplesOf(base64(Uint8Array.of(1, 0, 254, 255, 9)))], [1, -2]);
});
test('what the broker says of the call is shown and played', async () => {
    const { sound: mic, call, told } = await calling();
    for (const phase of ['listening', 'working', 'speaking']) {
        told({ told: 'state', now: { state: phase } });
        assert.deepEqual(shown(call), on({ phase }));
    }
    told({ told: 'speech', seq: 0, data: base64(bytesOf(Int16Array.of(3, -4))) });
    told({ told: 'hush' });
    assert.deepEqual(mic.log, ['open', [3, -4], 'hush']);
    told({ told: 'heard', words: 'and the other', became: 'spoken_over' });
    assert.equal(call.current().unsent, 'and the other');
    told({ told: 'heard', words: 'again', became: 'not_taken' });
    assert.equal(call.current().unsent, 'again');
    told({ told: 'heard', words: 'hello', became: 'sent' });
    assert.equal(call.current().unsent, null);
    told({ told: 'state', now: { state: 'over', why: 'ended' } }, 'call-other');
    assert.equal(call.current().kind, 'on', 'another call’s word changes nothing');
});
test('stopping the answer hushes it here at once and tells the broker', async () => {
    const { transport, sound: mic, call } = connected();
    call.hush();
    assert.deepEqual(mic.log, []);
    call.start();
    await settle();
    call.hush();
    assert.deepEqual(mic.log, ['open', 'hush']);
    assert.deepEqual(transport.actions().at(-1), { action: 'stop_speaking', call_id: 'call-1' });
    assert.equal(call.current().kind, 'on');
});
test('the level is of what’s played while it speaks, and of the open microphone while it listens', async () => {
    const { call, told } = await calling();
    const levels = {};
    const look = name => { levels[name] = call.level(); };
    look('getting ready');
    for (const phase of ['speaking', 'working', 'listening']) {
        told({ told: 'state', now: { state: phase } });
        look(phase);
    }
    call.mute(true);
    look('muted');
    told({ told: 'state', now: { state: 'speaking' } });
    look('speaking to a muted owner');
    call.end();
    look('over');
    assert.deepEqual(levels, { 'getting ready': 0.3, speaking: 0.7, working: 0, listening: 0.3, muted: 0, 'speaking to a muted owner': 0.7, over: 0 });
    assert.equal(new LiveAdapter(new FakeTransport()).call.level(), 0, 'nor without a microphone to offer');
});
/** What a browser keeps, for one test. */
function keeps(t, kept, set = value => { kept.value = value; }) {
    globalThis.window = { localStorage: { getItem: () => kept.value ?? null, setItem: (key, value) => { assert.equal(key, 'hatchling-call-ready-ms'); set(value); } } };
    t.after(() => { delete globalThis.window; });
}
const now = phase => ({ told: 'state', now: { state: phase } });
test('how long a call took to be ready is kept, and the next one is told of it', async (t) => {
    let clock = 5000;
    t.mock.method(performance, 'now', () => clock);
    const kept = {};
    keeps(t, kept);
    const first = await calling();
    assert.deepEqual(first.call.current().ready, { since: 5000, usual: null }, 'nothing is known, so nothing is made up');
    first.told(now('getting_ready'));
    assert.equal(kept.value, undefined, 'it isn’t ready yet');
    clock += 18400.4;
    first.told(now('listening'));
    assert.equal(kept.value, '18400');
    clock += 60000;
    first.told(now('working'));
    first.told(now('listening'));
    assert.equal(kept.value, '18400', 'only getting ready is timed');
    const second = await calling();
    assert.deepEqual(second.call.current().ready, { since: clock, usual: 18400 });
    second.told({ told: 'state', now: { state: 'over', why: 'listener_stopped' } });
    assert.equal(kept.value, '18400', 'one that never was ready says nothing of how long it takes');
});
test('a time that can’t be real is neither kept nor used, and a browser that keeps nothing does no harm', async (t) => {
    let clock = 0;
    t.mock.method(performance, 'now', () => clock);
    const kept = {};
    keeps(t, kept);
    for (const value of ['0', '-5', '120001', '"20000"', 'null', '{', '[3]']) {
        kept.value = value;
        assert.equal((await calling()).call.current().ready.usual, null, value);
    }
    kept.value = undefined;
    const slept = await calling();
    clock += 120001;
    slept.told(now('listening'));
    assert.equal(kept.value, undefined, 'a computer that slept meanwhile');
    keeps(t, kept, () => { throw new Error('full'); });
    const full = await calling();
    clock += 9000;
    full.told(now('listening'));
    assert.equal(full.call.current().phase, 'listening');
});
const quiet = Int16Array.from({ length: 1600 }, (_, at) => at % 2 ? 199 : -199), voice = quiet.map(sample => Math.sign(sample) * 200);
const gives = async (mic, samples, count) => {
    for (let i = 1; i <= count; i++) {
        mic.heard(samples);
        // The broker takes each as it comes.
        if (i % 20 === 0)
            await settle();
    }
};
test('a microphone that gave no voice for ten seconds is named, until it gives one', async () => {
    const { sound: mic, call } = await calling();
    await gives(mic, quiet, 99);
    assert.equal(call.current().quiet, undefined, 'not before');
    await gives(mic, quiet, 1);
    assert.equal(call.current().quiet, 'Desk microphone');
    await gives(mic, quiet, 200);
    assert.equal(call.current().quiet, 'Desk microphone');
    await gives(mic, voice, 2);
    await gives(mic, quiet, 1);
    assert.equal(call.current().quiet, 'Desk microphone', 'a click is no voice');
    await gives(mic, voice, 1);
    assert.equal(call.current().quiet, null);
    await gives(mic, quiet, 300);
    assert.equal(call.current().quiet, null, 'it works, and its owner says nothing');
    const talked = await calling();
    await gives(talked.sound, voice, 3);
    await gives(talked.sound, quiet, 300);
    assert.equal(talked.call.current().quiet, null);
    const clicked = await calling();
    await gives(clicked.sound, voice, 1);
    await gives(clicked.sound, quiet, 100);
    assert.equal(clicked.call.current().quiet, 'Desk microphone', 'its opening pop doesn’t hide that nothing came after it');
});
test('once Hatchling made words out of it, nothing is said against the microphone, however soft it is', async () => {
    const { sound: mic, call, told } = await calling();
    await gives(mic, quiet, 100);
    told({ told: 'heard', words: 'hello', became: 'sent' });
    assert.equal(call.current().quiet, null);
    await gives(mic, quiet, 200);
    assert.equal(call.current().quiet, null);
});
test('another microphone, chosen while it was muted, has to show anew that it works', async () => {
    const { sound: mic, call } = await calling();
    const again = async (name) => { call.mute(true); mic.name = name; call.mute(false); await settle(); };
    await gives(mic, quiet, 100);
    await again('Desk microphone');
    assert.equal(call.current().quiet, 'Desk microphone', 'the same one');
    await again('Headset');
    assert.equal(call.current().quiet, null);
    await gives(mic, voice, 3);
    await again('Virtual cable');
    await gives(mic, quiet, 100);
    assert.equal(call.current().quiet, 'Virtual cable');
});
test('silence the app itself put in for the tail of an answer isn’t the microphone’s', async () => {
    const { sound: mic, call } = await calling();
    for (let i = 0; i < 200; i++) {
        mic.heard(quiet, true);
        await Promise.resolve();
    }
    assert.equal(call.current().quiet, undefined);
});
test('silence that isn’t the microphone’s says nothing against it, and what comes before the call began counts', async () => {
    const { sound: mic, call, told } = await calling();
    call.mute(true);
    await gives(mic, quiet, 200);
    call.mute(false);
    await settle();
    told(now('speaking'));
    await gives(mic, quiet, 200);
    told(now('listening'));
    assert.equal(call.current().quiet, undefined);
    await gives(mic, quiet, 100);
    assert.equal(call.current().quiet, 'Desk microphone');
    const slow = await calling(() => undefined);
    await gives(slow.sound, quiet, 100);
    assert.deepEqual([slow.call.current().phase, slow.call.current().quiet], ['starting', 'Desk microphone']);
    assert.equal(slow.transport.actions().length, 1, 'and none of it is sent');
    slow.call.end();
    await gives(slow.sound, quiet, 100);
    assert.equal(slow.call.current().kind, 'none');
});
test('what was on its way when the owner stopped the answer isn’t played, and the next answer is', async () => {
    const { transport, sound: mic, call, told } = await calling(action => action.action === 'stop_speaking' ? undefined : broker(action));
    const speech = () => told({ told: 'speech', seq: 0, data: base64(bytesOf(Int16Array.of(3))) });
    const stopped = () => transport.sent.filter(frame => frame.action?.action === 'stop_speaking');
    const answer = (asked) => transport.deliver({ type: 'action_result', request_id: asked.request_id, result: { result: 'call_taken', call_id: 'call-1' } });
    call.hush();
    call.hush();
    speech();
    answer(stopped()[0]);
    await settle();
    speech();
    answer(stopped()[1]);
    await settle();
    speech();
    assert.deepEqual(mic.log, ['open', 'hush', 'hush', [3]]);
});
test('the owner ends it: the broker is told, the microphone is let go of, and nothing more is sent or shown', async () => {
    const { transport, sound: mic, call, told } = await calling();
    call.end();
    assert.deepEqual(call.current(), { kind: 'none' });
    assert.deepEqual(mic.log, ['open', 'close']);
    assert.deepEqual(transport.actions().at(-1), { action: 'end_call', call_id: 'call-1' });
    const sent = transport.sent.length;
    mic.heard(Int16Array.of(1));
    told({ told: 'state', now: { state: 'over', why: 'ended' } });
    mic.lost();
    call.mute(true);
    call.end();
    assert.equal(transport.sent.length, sent);
    assert.deepEqual(call.current(), { kind: 'none' });
    assert.deepEqual(mic.log, ['open', 'close']);
});
test('ended while the microphone is being asked for, it is closed once it opens, and no call is made', async () => {
    const { transport, sound: mic, call } = connected();
    let allow;
    mic.answer = new Promise(resolve => { allow = resolve; });
    call.start();
    call.end();
    allow('open');
    await settle();
    assert.deepEqual(mic.log, ['open', 'close', 'close']);
    assert.deepEqual(transport.actions(), []);
});
test('a second call begun meanwhile keeps its microphone', async () => {
    const { transport, sound: mic, call } = connected();
    let allow;
    mic.answer = new Promise(resolve => { allow = resolve; });
    call.start();
    call.end();
    mic.answer = Promise.resolve('open');
    call.start();
    await settle();
    allow('open');
    await settle();
    assert.deepEqual(mic.log, ['open', 'close', 'open']);
    assert.equal(transport.actions().length, 1);
    assert.deepEqual(shown(call), on({}));
});
test('ended before the broker answered, the call it made is ended too', async () => {
    for (const [result, last] of [[{ result: 'call_started', call_id: 'call-9' }, 'end_call'], [{ result: 'call_refused', reason: 'busy' }, 'start_call']]) {
        const { transport, call } = connected(() => undefined);
        call.start();
        await settle();
        const asked = transport.sent.at(-1);
        call.end();
        transport.deliver({ type: 'action_result', request_id: asked.request_id, result });
        await settle();
        assert.equal(transport.actions().at(-1).action, last);
        assert.deepEqual(call.current(), { kind: 'none' });
    }
});
test('a call asked for before the last one was answered waits for it, and for its end', async () => {
    const { transport, call } = connected(action => action.action === 'start_call' ? undefined : broker(action));
    const started = (asked, call_id) => transport.deliver({ type: 'action_result', request_id: asked.request_id, result: { result: 'call_started', call_id } });
    call.start();
    await settle();
    const first = transport.sent.at(-1);
    call.end();
    call.start();
    await settle();
    assert.deepEqual(transport.actions().map(action => action.action), ['start_call']);
    assert.deepEqual(shown(call), on({ phase: 'starting' }));
    started(first, 'call-1');
    await settle();
    assert.deepEqual(transport.actions().map(action => action.action), ['start_call', 'end_call', 'start_call']);
    started(transport.sent.at(-1), 'call-2');
    await settle();
    assert.deepEqual(shown(call), on({}));
    // One given up while it waited is never asked for.
    call.end();
    call.start();
    await settle();
    const third = transport.sent.at(-1);
    call.end();
    call.start();
    await settle();
    call.end();
    const sent = transport.actions().length;
    started(third, 'call-3');
    await settle();
    assert.deepEqual(transport.actions().slice(sent).map(action => action.action), ['end_call']);
});
test('a call that cannot start says why, until it is dismissed', async () => {
    const { call, sound: mic } = await calling(() => ({ result: 'call_refused', reason: 'no_room' }));
    assert.match(call.current().detail, /enough memory/u);
    assert.deepEqual(mic.log, ['open', 'close']);
    call.dismiss();
    assert.deepEqual(call.current(), { kind: 'none' });
    for (const [answer, words] of [
        [{ result: 'call_refused', reason: 'no_voice' }, /voice on\. On Windows, open Turn on voice/u],
        [{ result: 'call_refused', reason: 'busy' }, /another window/u],
        [{ result: 'refused', reason: 'unavailable' }, /can’t make calls.*doctor/u],
        [{ result: 'refused', reason: 'not_granted' }, /may not call/u],
        [{ result: 'message_accepted', chat_id: 'local', message_id: 'm' }, /something else/u],
    ])
        assert.match((await calling(() => answer)).call.current().detail, words);
    const alone = connected(broker, false);
    alone.call.start();
    await settle();
    assert.match(alone.call.current().detail, /Not connected/u);
});
test('without a microphone no call is made', async () => {
    for (const [answer, words] of [['refused', /Allow it/u], ['missing', /No microphone/u]]) {
        const { transport, sound: mic, call } = connected();
        mic.answer = Promise.resolve(answer);
        call.start();
        await settle();
        assert.match(call.current().detail, words);
        assert.deepEqual(mic.log, ['open', 'close']);
        assert.deepEqual(transport.actions(), []);
    }
});
test('the broker ends it, and the page says why', async () => {
    for (const [why, words] of [['listener_stopped', /listening stopped/u], ['speaker_stopped', /voice stopped/u], ['too_far_behind', /keep up/u], ['paused', /paused/u], ['long_silence', /ten minutes/u], ['too_long', /an hour/u], ['ended', /is over/u]]) {
        const { transport, sound: mic, call, told } = await calling();
        told({ told: 'state', now: { state: 'over', why } });
        assert.equal(transport.actions().length, 1, 'it knows');
        assert.match(call.current().detail, words);
        assert.equal(call.current().asked, why === 'ended');
        assert.deepEqual(mic.log, ['open', 'close']);
    }
});
test('one that ends by itself as it gets ready says that what was said may not have been sent', async () => {
    const over = why => ({ told: 'state', now: { state: 'over', why } });
    const says = async (...updates) => {
        const { call, told } = await calling();
        assert.equal(call.current().phase, 'getting_ready');
        updates.forEach(update => told(update));
        return /may not have been sent/u.test(call.current().detail);
    };
    assert.equal(await says(over('listener_stopped')), true);
    assert.equal(await says(over('ended')), false, 'the owner’s own words ended it');
    assert.equal(await says({ told: 'state', now: { state: 'listening' } }, over('listener_stopped')), false, 'as before, once it listens');
    const refused = connected(() => ({ result: 'call_refused', reason: 'no_room' }));
    refused.call.start();
    await settle();
    assert.doesNotMatch(refused.call.current().detail, /may not have been sent/u, 'nobody was told to talk');
    const cut = await calling();
    cut.transport.drop();
    cut.sound.heard(Int16Array.of(1));
    await settle();
    assert.match(cut.call.current().detail, /may not have been sent/u);
});
test('a piece out of step is let go of, and any other refusal ends the call', async () => {
    const { transport, sound: mic, call, told } = await calling();
    told({ told: 'state', now: { state: 'listening' } });
    transport.respond = () => ({ result: 'call_refused', reason: 'out_of_step' });
    mic.heard(Int16Array.of(1));
    await settle();
    assert.equal(call.current().kind, 'on');
    transport.respond = () => ({ result: 'call_refused', reason: 'unknown_call' });
    mic.heard(Int16Array.of(1));
    await settle();
    assert.deepEqual(call.current(), { kind: 'over', detail: 'The call is over.', asked: false });
});
test('the connection lost, or the microphone, ends the call', async () => {
    const lost = await calling();
    lost.transport.drop();
    lost.sound.heard(Int16Array.of(1));
    await settle();
    assert.match(lost.call.current().detail, /lost its connection/u);
    const starting = connected(() => undefined);
    starting.call.start();
    await settle();
    starting.transport.drop();
    await settle();
    assert.match(starting.call.current().detail, /lost its connection/u);
    const unplugged = await calling();
    unplugged.sound.lost();
    assert.match(unplugged.call.current().detail, /microphone stopped/u);
    assert.deepEqual(unplugged.sound.log, ['open', 'close']);
    assert.deepEqual(unplugged.transport.actions().at(-1), { action: 'end_call', call_id: 'call-1' }, 'or the broker keeps it on');
});
test('closing the app ends the call', async () => {
    const { adapter, transport, sound: mic } = await calling();
    adapter.dispose();
    assert.equal(transport.actions().at(-1).action, 'end_call');
    assert.deepEqual(mic.log, ['open', 'close']);
});
test('news of a call nobody here asked to hear is dropped, and the connection stays', () => {
    const transport = new FakeTransport();
    const heard = [];
    const client = new LiveClient(transport, 'test-ui', event => { heard.push(event); return undefined; });
    client.connect();
    transport.handlers.opened();
    transport.deliver(SAMPLE_WELCOME);
    const before = client.connection();
    transport.deliver({ type: 'call', call_id: 'call-1', update: { told: 'hush' } });
    assert.deepEqual([client.connection(), heard], [before, []]);
});
test('a call isn’t made while the app holds the agent back, and the microphone isn’t asked for; one that’s on goes silent', async () => {
    const made = connected();
    const { transport, sound: mic, call, adapter } = made;
    let why = 'Not yet: say first.';
    adapter.inbox.guard((chatId, isSound) => {
        assert.equal(chatId, 'main');
        return isSound || !why.endsWith('sound only') ? why : '';
    });
    call.start();
    await settle();
    assert.deepEqual([call.current(), mic.log, transport.actions()], [{ kind: 'over', detail: 'Not yet: say first.', asked: false, held: true }, [], []]);
    // Held back only once the microphone was given.
    why = '';
    mic.answer = Promise.resolve().then(() => { why = 'Not yet: say first.'; return 'open'; });
    call.start();
    await settle();
    assert.deepEqual([call.current(), mic.log, transport.actions()], [{ kind: 'over', detail: 'Not yet: say first.', asked: false, held: true }, ['open', 'close'], []]);
    why = '';
    mic.answer = Promise.resolve('open');
    call.start();
    await settle();
    mic.heard(Int16Array.of(1, 2, 3));
    why = 'sound only';
    mic.heard(Int16Array.of(1, 2, 3));
    why = '';
    mic.heard(Int16Array.of(4));
    await settle();
    assert.deepEqual(transport.actions().slice(1), [sound(0, [1, 2, 3]), sound(1, [0, 0, 0]), sound(2, [4])]);
});
