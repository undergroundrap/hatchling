// What a run's model saw (WO-060), over a fake client: the run found by its
// cell, its calls read a page at a time and each body in parts, every turn as
// the page shows it, and every broker answer as a sentence.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveRuns, decoded, newSince, outcomeOf, parsed, replyOf, textOf } from '../../dist/app/adapters/live/runs.js';
import { ActivityBook } from '../../dist/app/adapters/live/activity.js';
/** A client that answers each request from a script, and records it. */
class FakeClient {
    sent = [];
    constructor(answers = []) {
        this.answers = answers;
    }
    request(id, action) {
        this.sent.push(action);
        const next = this.answers.shift();
        assert.ok(next !== undefined, `no answer scripted for ${JSON.stringify(action)}`);
        return Promise.resolve(next);
    }
}
const runs = outcome => ({ kind: 'answered', result: { result: 'runs', outcome } });
const listed = (...names) => runs({ result: 'listed', runs: names.map(run => ({ run, chat: 'local', started: 1, calls: 1, bytes: 1 })) });
const call = (position, kept = true, status = 200) => ({ position, started: 100, ended: 103, status, request_bytes: 1, reply_bytes: 1, kept });
const page = (calls, next = null) => runs({ result: 'trace', run: { run: 'run-a@1', chat: 'local', started: 1, calls: calls.length, bytes: 1 }, calls, next });
const b64 = text => Buffer.from(text).toString('base64');
const part = (text, at = 0, parts = 1) => runs({ result: 'part', part: at, parts, bytes: text.length, data: b64(text) });
const json = value => part(JSON.stringify(value));
const SYSTEM = { role: 'system', content: 'Be kind.' };
const ASK = { role: 'user', content: 'What is 37 * 41?' };
const RAN = { role: 'tool', content: '{"stdout":"1517"}' };
const CALLED = { role: 'assistant', content: null, tool_calls: [{ function: { name: 'run', arguments: '{"command":["python3"]}' } }] };
const reply = message => ({ choices: [{ message }] });
const surface = (answers, cells = { 't-1': 'run-a' }) => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const live = new LiveRuns(client, id => cells[id], () => { changes++; }, () => `r${++serial}`);
    return { client, live, changes: () => changes };
};
const flush = () => new Promise(resolve => setImmediate(resolve));
/** Read the thread's trace and wait for it to settle. */
async function read(live) {
    live.load('t-1');
    for (let tries = 0; tries < 50 && live.current('t-1').kind === 'loading'; tries++)
        await flush();
    return live.current('t-1');
}
test('bytes, JSON and a message\'s words read as they were sent', () => {
    assert.deepEqual([...decoded(b64('hi'))], [104, 105]);
    assert.equal(decoded('not base64!'), null);
    assert.deepEqual(parsed(Buffer.from('{"a":1}')), { a: 1 });
    assert.equal(parsed(Buffer.from('{nope')), undefined);
    assert.equal(parsed(Uint8Array.of(0xff, 0xfe)), undefined, 'not UTF-8');
    assert.equal(textOf('plain'), 'plain');
    assert.equal(textOf(null), '');
    assert.equal(textOf(undefined), '');
    assert.equal(textOf([{ type: 'text', text: 'one' }, { type: 'image_url', image_url: 'x' }]), 'one\n{"type":"image_url","image_url":"x"}');
    assert.equal(textOf(7), '7');
});
test('what a call sent that the one before didn\'t, the model\'s own replies left out', () => {
    assert.deepEqual(newSince([], [SYSTEM, ASK]), [{ role: 'system', text: 'Be kind.' }, { role: 'user', text: 'What is 37 * 41?' }]);
    assert.deepEqual(newSince([SYSTEM, ASK], [SYSTEM, ASK, CALLED, RAN]), [{ role: 'tool', text: '{"stdout":"1517"}' }]);
    assert.deepEqual(newSince([SYSTEM, ASK], [SYSTEM]), [], 'nothing new');
    assert.deepEqual(newSince([], ['odd', { content: 'no role' }]), [{ role: 'unknown', text: 'odd' }, { role: 'unknown', text: 'no role' }]);
});
test('a reply\'s thinking, answer and tool calls, whatever shape it came in', () => {
    assert.deepEqual(replyOf(reply({ content: 'It is 1517.', reasoning: 'Multiply.' })), { thinking: 'Multiply.', answer: 'It is 1517.', toolCalls: [] });
    assert.deepEqual(replyOf(reply({ content: '', reasoning_content: 'Hmm.' })).thinking, 'Hmm.');
    assert.deepEqual(replyOf(reply({ content: null, tool_calls: [
            { function: { name: 'run', arguments: '{"a":1}' } },
            { function: { name: 'read', arguments: { path: '/x' } } },
            { function: {} },
            'odd',
        ] })).toolCalls, [
        { name: 'run', arguments: '{"a":1}' },
        { name: 'read', arguments: '{"path":"/x"}' },
        { name: 'unnamed', arguments: '{}' },
        { name: 'unnamed', arguments: '{}' },
    ]);
    for (const odd of [undefined, {}, { choices: 'x' }, { choices: ['x'] }, { choices: [{ message: 'x' }] }])
        assert.deepEqual(replyOf(odd), { thinking: '', answer: '', toolCalls: [] }, JSON.stringify(odd));
});
test('how a call ended, in the page\'s words', () => {
    assert.equal(outcomeOf(null), 'No reply came');
    assert.equal(outcomeOf(undefined), 'No reply came');
    assert.equal(outcomeOf(200), 'Answered');
    assert.equal(outcomeOf(299), 'Answered');
    assert.equal(outcomeOf(300), 'Failed: the model’s server answered 300');
    assert.equal(outcomeOf(500), 'Failed: the model’s server answered 500');
    assert.equal(outcomeOf(199), 'Failed: the model’s server answered 199');
});
test('a run\'s trace is found by its cell, read a page at a time, each body in parts, and shown turn by turn', async () => {
    const first = { messages: [SYSTEM, ASK], tools: [{}, {}] };
    const second = { messages: [SYSTEM, ASK, CALLED, RAN] };
    const firstText = JSON.stringify(first);
    const { client, live, changes } = surface([
        listed('run-b@9', 'run-a@1'),
        page([call(0), call(1, false)], 2),
        page([call(2, true, null)]),
        // Call 0: its request in two parts, its reply whole.
        part(firstText.slice(0, 10), 0, 2),
        part(firstText.slice(10), 1, 2),
        json(reply({ content: null, reasoning: 'Run it.', tool_calls: [{ function: { name: 'run', arguments: '{"command":["python3"]}' } }] })),
        // Call 2: its request, and no reply came.
        json(second),
        runs({ result: 'not_kept' }),
    ]);
    assert.equal(live.has('t-1'), true);
    assert.equal(live.has('other'), false);
    assert.deepEqual(live.current('t-1'), { kind: 'unread' });
    const trace = await read(live);
    assert.deepEqual(client.sent.slice(0, 4), [
        { action: 'manage_runs', op: { op: 'list' } },
        { action: 'manage_runs', op: { op: 'trace', run: 'run-a@1', from: 0 } },
        { action: 'manage_runs', op: { op: 'trace', run: 'run-a@1', from: 2 } },
        { action: 'manage_runs', op: { op: 'call', run: 'run-a@1', position: 0, side: 'request', part: 0 } },
    ]);
    assert.deepEqual(client.sent.at(4), { action: 'manage_runs', op: { op: 'call', run: 'run-a@1', position: 0, side: 'request', part: 1 } });
    assert.deepEqual(trace, { kind: 'read', turns: [
            { number: 1, outcome: 'Answered', seconds: 3, kept: true, sent: [{ role: 'system', text: 'Be kind.' }, { role: 'user', text: 'What is 37 * 41?' }], tools: 2, thinking: 'Run it.', answer: '', toolCalls: [{ name: 'run', arguments: '{"command":["python3"]}' }], unread: '' },
            { number: 2, outcome: 'Answered', seconds: 3, kept: false, sent: [], tools: 0, thinking: '', answer: '', toolCalls: [], unread: '' },
            { number: 3, outcome: 'No reply came', seconds: 3, kept: true, sent: [{ role: 'tool', text: '{"stdout":"1517"}' }], tools: 0, thinking: '', answer: '', toolCalls: [], unread: '' },
        ] });
    assert.ok(changes() >= 5, 'each step redraws: finding, each turn, done');
});
test('a body that isn\'t base64 or JSON is said so on its turn, and the rest still reads', async () => {
    const { live } = surface([
        listed('run-a@1'),
        page([call(0), call(1), call(2)]),
        runs({ result: 'part', part: 0, parts: 1, bytes: 3, data: 'not base64!' }),
        part('{not json'),
        json({ messages: [SYSTEM] }),
        runs({ result: 'part', part: 0, parts: 0, bytes: 0, data: '' }),
        // JSON, but not a request: it sent nothing anyone can read as messages.
        json(42),
        json(reply({ content: 'Fine.' })),
    ]);
    const trace = await read(live);
    assert.equal(trace.kind, 'read');
    assert.equal(trace.turns[0].unread, 'What this call sent couldn’t be read. What the model answered couldn’t be read.');
    assert.deepEqual(trace.turns[0].sent, []);
    assert.equal(trace.turns[1].unread, 'What the model answered couldn’t be read.', 'an empty reply isn\'t JSON');
    assert.deepEqual(trace.turns[1].sent, [{ role: 'system', text: 'Be kind.' }], 'after an unread request, all of the next is new');
    assert.deepEqual([trace.turns[2].sent, trace.turns[2].answer, trace.turns[2].unread], [[], 'Fine.', '']);
});
test('a run with no trace, or a store that\'s off, gone or failing, says so', async () => {
    const cases = [
        [[listed('run-b@1')], { kind: 'none', detail: 'Hatchling kept no trace of this run. It keeps the last 7 days or 200 runs, and a new conversation forgets the runs before it.' }],
        [[runs({ result: 'off' })], { kind: 'none', detail: 'Hatchling keeps no traces here: tracing or scheduled work is off.' }],
        [[runs({ result: 'failed' })], { kind: 'failed', detail: 'Hatchling couldn’t read its traces. `hatchling-broker doctor`, run as root, checks the install.' }],
        [[runs({ result: 'not_found' })], { kind: 'none', detail: 'This run’s trace is no longer kept.' }],
        [[runs({ result: 'not_kept' })], { kind: 'failed', detail: 'Hatchling answered with something else, so nothing is shown. Try again.' }],
        [[listed('run-a@1'), runs({ result: 'not_found' })], { kind: 'none', detail: 'This run’s trace is no longer kept.' }],
        [[listed('run-a@1'), { kind: 'unknown', detail: 'The connection closed.' }], { kind: 'failed', detail: 'The connection closed.' }],
        [[{ kind: 'unsent', detail: 'Not connected.' }], { kind: 'failed', detail: 'Not connected.' }],
        [[{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }], { kind: 'failed', detail: 'This connection may not read what the model saw.' }],
        [[{ kind: 'answered', result: { result: 'review', outcome: {} } }], { kind: 'failed', detail: 'Hatchling answered with something else, so nothing is shown. Try again.' }],
        // A body read that fails fails the whole trace, saying why.
        [[listed('run-a@1'), page([call(0)]), { kind: 'unknown', detail: 'Lost.' }], { kind: 'failed', detail: 'Lost.' }],
        [[listed('run-a@1'), page([call(0)]), json({}), { kind: 'unknown', detail: 'Lost later.' }], { kind: 'failed', detail: 'Lost later.' }],
        [[listed('run-a@1'), page([call(0)]), runs({ result: 'off' })], { kind: 'failed', detail: 'Hatchling keeps no traces here: tracing or scheduled work is off.' }],
        [[listed('run-a@1'), page([call(0)]), runs({ result: 'failed' })], { kind: 'failed', detail: 'Hatchling couldn’t read its traces. `hatchling-broker doctor`, run as root, checks the install.' }],
        [[listed('run-a@1'), page([call(0)]), listed()], { kind: 'failed', detail: 'Hatchling answered with something else, so nothing is shown. Try again.' }],
    ];
    for (const [answers, expected] of cases) {
        const { live } = surface(answers);
        assert.deepEqual(await read(live), expected, JSON.stringify(answers[answers.length - 1]));
    }
});
test('an empty trace reads as no turns; a thread with no run, or one being read, isn\'t read again', async () => {
    const { client, live } = surface([listed('run-a@1'), page([])]);
    live.load('nobody');
    assert.equal(client.sent.length, 0, 'no run, nothing asked');
    live.load('t-1');
    live.load('t-1');
    assert.deepEqual(live.current('t-1'), { kind: 'loading', progress: 'Finding the run’s trace…' });
    for (let tries = 0; tries < 20 && live.current('t-1').kind === 'loading'; tries++)
        await flush();
    assert.deepEqual(live.current('t-1'), { kind: 'read', turns: [] });
    assert.equal(client.sent.length, 2, 'read once');
});
test('a run summary\'s thread knows its cell; no other thread does', () => {
    const book = new ActivityBook();
    book.apply({ event: 'run_summary', event_id: 's-1', run_id: 's-1', ts: '2026-12-01T00:00:00Z', cell_id: 'run-abc', chat: true, tools: [], model_calls: 2, model_calls_refused: 0, peak_input_tokens: 1, output_tokens: 1, context_window: 1 });
    assert.equal(book.cellOf('s-1'), 'run-abc');
    assert.equal(book.cellOf('s-2'), undefined);
});
