// What background work may not apply on its own, over a fake client: listed on
// connecting and when the Memory page opens, decided one at a time, and every
// broker answer as a sentence.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveReview, entryOf, tidyOf } from '../../dist/app/adapters/live/review.js';
import { waitingIn } from '../../dist/app/session/review.js';
process.env.TZ = 'UTC';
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
const item = (item_id, state = 'waiting', kind = 'replace') => ({
    item_id, proposed_by: 'memory', kind, target: 'pref/1', change: 'Say they prefer tea.', why: 'They said so twice.',
    evidence: ['chat/1'], proposed_at: '2026-11-26T12:00:00Z', state, decided_at: null,
});
const review = outcome => ({ kind: 'answered', result: { result: 'review', outcome } });
const listed = (...items) => review({ result: 'listed', items });
const flush = () => new Promise(resolve => setImmediate(resolve));
const surface = answers => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const live = new LiveReview(client, () => { changes++; }, () => `r${++serial}`);
    return { client, live, changes: () => changes };
};
test('a proposal reads as the page shows it, each kind and state in the page\'s words', () => {
    assert.deepEqual(entryOf(item('a')), {
        id: 'a', kind: 'Would change a preference, boundary or commitment', change: 'Say they prefer tea.', why: 'They said so twice.',
        date: 'Proposed Nov 26, 2026', state: 'waiting', outcome: '', atOnce: false, forgets: null, candidates: [], fields: [],
    });
    // All that approving a memory keeps or retires is on it.
    const fields = [{ label: 'When it applies', value: 'Always.', source: 'agent' }];
    assert.deepEqual(entryOf({ ...item('a', 'waiting', 'remember'), fields }).fields, fields);
    // Approving a memory keeps it at once; anything else waits for its work.
    assert.equal(entryOf(item('a', 'waiting', 'remember')).atOnce, true);
    for (const [kind, says] of [['remove', /remove/], ['identity', /who you are/], ['unresolved', /settle/], ['guidance', /guidance/], ['remember', /remember about you/], ['tidy', /might not need/], ['forget', /would forget/]])
        assert.match(entryOf(item('a', 'waiting', kind)).kind, says);
    // A memory approved is kept as it's approved (WO-057), not applied later, or the chat says why not.
    assert.equal(entryOf(item('a', 'approved', 'remember')).outcome, 'You approved it. The chat says whether it was kept; if it was, the agent is given it from now on.');
    assert.match(entryOf(item('a', 'rejected', 'remember')).outcome, /Nothing changed/);
    // A forget approved is forgotten as it's approved (WO-068), and may be restored.
    assert.equal(entryOf(item('a', 'waiting', 'forget')).atOnce, true);
    assert.equal(entryOf(item('a', 'approved', 'forget')).outcome, 'You approved it. The chat says whether it was forgotten; if it was, you can restore it from your Memory page for 30 days.');
    assert.match(entryOf(item('a', 'rejected', 'forget')).outcome, /Nothing changed/);
    assert.equal(entryOf(item('a', 'waiting', 'forget')).forgets, 'memory');
    assert.equal(entryOf({ ...item('a', 'waiting', 'forget'), target: 'memory:user/x' }).forgets, 'memory');
    // One of the owner's own messages (WO-081) is deleted for good: nothing says it can be restored.
    const message = state => entryOf({ ...item('a', state, 'forget'), target: 'said/7' });
    assert.deepEqual([message('waiting').forgets, message('waiting').kind], ['message', 'A message of yours the agent would delete']);
    assert.equal(message('approved').outcome, 'You approved it. The chat says whether it was deleted; if it was, it’s gone for good.');
    assert.match(message('rejected').outcome, /Nothing changed/);
    assert.match(entryOf(item('a', 'approved')).outcome, /approved it/);
    assert.match(entryOf(item('a', 'rejected')).outcome, /Nothing changed/);
    assert.equal(entryOf(item('a', 'stale')).outcome, 'This isn’t needed any more: it has been kept since, or what it would change has changed.');
    assert.equal(entryOf({ ...item('a'), proposed_at: 'not a time' }).date, '');
});
test('the list is read once each time the connection opens, and again as the Memory page opens', async () => {
    const { client, live, changes } = surface([listed(item('b'), item('a', 'approved')), listed()]);
    assert.deepEqual(live.current(), { kind: 'unread', entries: [] });
    // Not connected, opening the page reads nothing.
    live.opened();
    assert.equal(client.sent.length, 0);
    client.set('ready');
    client.set('ready');
    await flush();
    assert.deepEqual(client.sent, [{ action: 'manage_review', op: { op: 'list' } }]);
    const list = live.current();
    assert.equal(list.kind, 'read');
    assert.deepEqual(list.entries.map(entry => entry.id), ['b', 'a']);
    assert.equal(changes(), 1);
    live.opened();
    await flush();
    assert.equal(client.sent.length, 2);
    assert.deepEqual(live.current(), { kind: 'read', entries: [] });
});
test('one that can’t be read again still says what waits, and so does a new connection until it’s read', async () => {
    const off = { kind: 'unknown', detail: 'No answer came.' };
    const waiting = live => waitingIn(live.current()).map(entry => entry.id);
    const { client, live } = surface([listed(item('a'), item('b'), item('c', 'approved')), off, review({ result: 'failed' }), listed(item('b')), review({ result: 'decided', item: item('b', 'approved') }), off, review({ result: 'decided', item: item('t', 'approved') }), off]);
    client.set('ready');
    await flush();
    for (const says of [/No answer came/, /hatchling-broker doctor/]) {
        await live.refresh();
        assert.deepEqual([live.current().kind, waiting(live)], ['failed', ['a', 'b']]);
        assert.match(live.current().detail, says);
    }
    client.set('offline');
    assert.deepEqual([live.current().kind, waiting(live)], ['failed', ['a', 'b']]);
    client.set('ready');
    assert.deepEqual([live.current().kind, waiting(live)], ['unread', ['a', 'b']], 'nothing is read before it’s read over this connection');
    await flush();
    assert.deepEqual([live.current().kind, waiting(live)], ['read', ['b']]);
    // What the owner decided doesn't wait any more, though the list can't be read after.
    assert.equal((await live.decide('b', true)).ok, true);
    assert.deepEqual([live.current().kind, waiting(live)], ['failed', []]);
    assert.equal((await live.tidy('t', [])).ok, true);
});
test('a read under way is joined by a page that asks for one', async () => {
    const { client, live } = surface([listed(), listed()]);
    client.set('ready');
    live.opened();
    live.opened();
    await flush();
    assert.equal(client.sent.length, 1);
    live.opened();
    await flush();
    assert.equal(client.sent.length, 2);
});
test('a read overtaken by a later one says nothing', async () => {
    const { client, live, changes } = surface();
    const settle = [];
    client.request = () => new Promise(resolve => { settle.push(resolve); });
    const [first, second] = [live.refresh(), live.refresh()];
    settle[1](listed(item('b')));
    await second;
    settle[0]({ kind: 'unknown', detail: 'No answer came.' });
    await first;
    assert.deepEqual([live.current().kind, live.current().entries.map(({ id }) => id), changes()], ['read', ['b'], 1]);
});
test('with scheduled work off nothing waits; any other answer is said instead of a list', async () => {
    const { live } = surface([review({ result: 'off' })]);
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'read', entries: [] });
    const cases = [
        [{ kind: 'failed', detail: 'Not connected.' }, /Not connected/],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not read or decide/],
        [{ kind: 'answered', result: { result: 'memory', outcome: { result: 'off' } } }, /something else/],
        [review({ result: 'failed' }), /hatchling-broker doctor/],
        [review({ result: 'not_found' }), /no longer waiting/],
    ];
    for (const [reply, says] of cases) {
        const { live } = surface([reply]);
        await live.refresh();
        const list = live.current();
        assert.equal(list.kind, 'failed', JSON.stringify(reply));
        assert.match(list.detail, says);
    }
});
test('deciding sends the owner\'s choice and reads the list again, and every answer is said', async () => {
    const { client, live } = surface([review({ result: 'decided', item: item('a', 'approved') }), listed(item('a', 'approved'))]);
    assert.deepEqual(await live.decide('a', true), { ok: true, message: 'Approved. It’s applied the next time that work runs.' });
    const memory = surface([review({ result: 'decided', item: item('m', 'approved', 'remember') }), listed()]);
    assert.deepEqual(await memory.live.decide('m', true), { ok: true, message: 'Approved. The chat says whether it was kept.' });
    const forget = surface([review({ result: 'decided', item: item('f', 'approved', 'forget') }), listed()]);
    assert.deepEqual(await forget.live.decide('f', true), { ok: true, message: 'Approved. The chat says whether it was forgotten.' });
    assert.deepEqual(client.sent[0], { action: 'manage_review', op: { op: 'decide', item_id: 'a', approve: true } });
    assert.equal(client.sent.length, 2);
    assert.equal(live.current().entries[0].state, 'approved');
    const message = surface([review({ result: 'decided', item: { ...item('f', 'approved', 'forget'), target: 'said/7' } }), listed()]);
    assert.deepEqual(await message.live.decide('f', true), { ok: true, message: 'Approved. The chat says whether it was deleted.' });
    const rejected = surface([review({ result: 'decided', item: item('a', 'rejected') }), listed()]);
    assert.deepEqual(await rejected.live.decide('a', false), { ok: true, message: 'Rejected. Nothing changes.' });
    const cases = [
        [{ kind: 'unknown', detail: 'No answer came.' }, /No answer came/, false],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not read or decide/, false],
        [listed(), /something else/, false],
        [review({ result: 'not_found' }), /no longer waiting/, true],
        [review({ result: 'not_waiting', state: 'approved' }), /already decided/, true],
        [review({ result: 'off' }), /scheduled work is off/, false],
        [review({ result: 'failed' }), /still waits for you\. Try again.*hatchling-broker doctor/, false],
    ];
    for (const [reply, says, relists] of cases) {
        const { client, live } = surface(relists ? [reply, listed()] : [reply]);
        const result = await live.decide('a', true);
        assert.equal(result.ok, false);
        assert.match(result.message, says);
        assert.equal(client.sent.length, relists ? 2 : 1, JSON.stringify(reply));
    }
});
test('a tidy\'s memories read with why each is proposed, and what became of it (WO-062)', () => {
    const candidate = (why, choice) => ({ memory: 'user/a', words: 'They take the bus.', why, ...(choice ? { choice } : {}) });
    assert.deepEqual(tidyOf(candidate({ why: 'unused' })), { words: 'They take the bus.', why: 'Not used by the agent in at least 90 days.', outcome: '' });
    assert.equal(tidyOf(candidate({ why: 'unused', last_used: 1790000000 })).why, 'Last used Sep 21, 2026.');
    assert.equal(tidyOf(candidate({ why: 'due', check_by: '2026-01-01' })).why, 'Due to be checked again on 2026-01-01.');
    assert.equal(tidyOf(candidate({ why: 'duplicate' })).why, 'A duplicate of another memory.');
    assert.deepEqual(['kept', 'forgotten', 'changed'].map(choice => tidyOf(candidate({ why: 'duplicate' }, choice)).outcome), ['Kept.', 'Forgotten.', 'Not forgotten: it changed after this was proposed, or was already gone.']);
    const tidy = { ...item('t', 'waiting', 'tidy'), candidates: [candidate({ why: 'duplicate' })] };
    assert.equal(entryOf(tidy).candidates.length, 1);
});
test('a tidy sends the places to forget, reads the list again, and every answer is said (WO-062)', async () => {
    const decided = review({ result: 'decided', item: { ...item('t', 'approved', 'tidy'), candidates: [] } });
    const { client, live } = surface([decided, listed(), review({ result: 'bad_choice' }), review({ result: 'not_waiting', state: 'approved' }), listed(), { kind: 'unsent', detail: 'Not connected.' }]);
    assert.deepEqual(await live.tidy('t', [0, 2]), { ok: true, message: 'Done. Only what you chose was forgotten.' });
    assert.deepEqual(client.sent[0], { action: 'manage_review', op: { op: 'tidy', item_id: 't', forget: [0, 2] } });
    assert.deepEqual(client.sent[1], { action: 'manage_review', op: { op: 'list' } });
    assert.deepEqual(await live.tidy('t', []), { ok: false, message: 'That choice doesn’t fit what’s waiting. Open Memory again to check.' });
    assert.equal(client.sent.length, 3, 'a bad choice changes nothing, so nothing is read again');
    assert.deepEqual(await live.tidy('t', []), { ok: false, message: 'That was already decided.' });
    assert.deepEqual(await live.tidy('t', []), { ok: false, message: 'Not connected.' });
});
