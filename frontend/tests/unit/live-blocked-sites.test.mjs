// The sites the owner blocked for good (WO-077), over a fake transport: the
// broker's list, what's asked of it, and every answer told as what it is.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME, sampleEvent } from '../../dist/app/adapters/live/fixtures.js';
const SHOP = { host: 'shop.example', blocked_at: '2026-12-23T08:00:00Z' };
const flush = () => new Promise(resolve => setImmediate(resolve));
/** A live adapter, connected, and the requests it made of the grants, by op. */
function connected() {
    const sent = [];
    let handlers;
    const transport = { connect(given) { handlers = given; }, send(text) { sent.push(JSON.parse(text)); }, close() { }, wait: () => () => { } };
    const adapter = new LiveAdapter(transport, 'test-ui');
    const deliver = frame => handlers.received(JSON.stringify(frame));
    handlers.opened();
    deliver(SAMPLE_WELCOME);
    const asked = op => sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_grants' && frame.action.op.op === op);
    const answer = (frame, result) => deliver({ type: 'action_result', request_id: frame.request_id, result });
    const grants = (op, outcome) => answer(asked(op).at(-1), { result: 'grants', outcome });
    return { adapter, sent, deliver, asked, answer, grants, blocked: () => adapter.blocks.blocked() };
}
const set = (adapter, host, policy) => adapter.execute({ type: 'permission.website', host, policy });
test('the list is read on connecting, and what the broker says of it is what is shown', async () => {
    const live = connected();
    assert.equal(live.asked('list_blocked').length, 1, 'asked for on connecting');
    assert.deepEqual(live.blocked(), { kind: 'loading' }, 'nothing is known before');
    live.grants('list_blocked', { result: 'blocked_sites', sites: [SHOP] });
    await flush();
    const read = { kind: 'read', sites: [{ host: 'shop.example', blockedAt: '2026-12-23T08:00:00Z' }] };
    assert.deepEqual(live.blocked(), read);
    // Another answer leaves it as it was.
    live.deliver(sampleEvent(1, 1, { kind: 'confirmation_decided', confirmation_id: 'c', revision: 1, decision: 'deny' }));
    live.grants('list_blocked', { result: 'revoked' });
    await flush();
    assert.deepEqual(live.blocked(), read);
    for (const [result, kind] of [['off', 'off'], ['failed', 'unreadable']]) {
        const other = connected();
        other.grants('list_blocked', { result });
        await flush();
        assert.deepEqual(other.blocked(), { kind }, result);
    }
});
test('asked again, the list is what the broker says then, and what is known stays until it answers', async () => {
    const live = connected();
    live.grants('list_blocked', { result: 'failed' });
    await flush();
    const again = live.adapter.blocks.refresh();
    assert.equal(live.asked('list_blocked').length, 2);
    assert.deepEqual(live.blocked(), { kind: 'unreadable' });
    live.grants('list_blocked', { result: 'blocked_sites', sites: [] });
    await again;
    assert.deepEqual(live.blocked(), { kind: 'read', sites: [] }, 'mended');
});
test('a block made on another device decides its card no here, and the list is read again; a yes does not', async () => {
    const live = connected();
    const decided = (seq, decision) => live.deliver(sampleEvent(seq, seq, { kind: 'confirmation_decided', confirmation_id: 'c', revision: 1, decision }));
    decided(1, 'approve');
    assert.equal(live.asked('list_blocked').length, 1);
    decided(2, 'deny');
    assert.equal(live.asked('list_blocked').length, 2);
});
test('blocking sends the site as its card shows it, and reads both lists again', async () => {
    const live = connected();
    const allowed = live.asked('list').length;
    const blocking = set(live.adapter, 'https://www.shop.example', 'block');
    await flush();
    assert.deepEqual(live.asked('block').at(-1).action.op, { op: 'block', site: 'https://www.shop.example' });
    live.grants('block', { result: 'blocked', host: 'shop.example' });
    await flush();
    assert.equal(live.asked('list_blocked').length, 2);
    assert.equal(live.asked('list').length, allowed + 1, 'what was allowed there is gone');
    live.grants('list_blocked', { result: 'blocked_sites', sites: [SHOP] });
    live.grants('list', { result: 'listed', grants: [] });
    assert.deepEqual(await blocking, { ok: true, message: 'Blocked for good: shop.example and every name under it.' }, 'in the broker’s words for what is covered');
    assert.equal(live.blocked().sites.length, 1);
});
test('lifting names the host as listed, and an allowed site is still revoked by its address', async () => {
    const live = connected();
    const lifting = set(live.adapter, 'shop.example', 'ask');
    await flush();
    assert.deepEqual(live.asked('unblock').at(-1).action.op, { op: 'unblock', host: 'shop.example' });
    live.grants('unblock', { result: 'unblocked' });
    await flush();
    live.grants('list_blocked', { result: 'blocked_sites', sites: [] });
    assert.deepEqual(await lifting, { ok: true, message: 'Unblocked. The agent can ask you for it again.' });
    assert.deepEqual(live.blocked(), { kind: 'read', sites: [] });
    void set(live.adapter, 'https://shop.example', 'ask');
    await flush();
    assert.equal(live.asked('unblock').length, 1);
    assert.deepEqual(live.asked('revoke').at(-1).action.op, { op: 'revoke', key: 'web.visit:https://shop.example' });
});
test('every other answer is told as what it is, and none as done', async () => {
    const unsure = /not known whether this was done/;
    const cases = [
        ['block', 'https://shop.example', [
                [{ result: 'blocks_full' }, /100 blocked sites.*was not blocked\. Unblock one first/],
                [{ result: 'not_a_site' }, /isn't a website's address, so nothing was blocked/],
                [{ result: 'off' }, /has not given it a place to/],
                [{ result: 'failed' }, /couldn't block this site, or couldn't be sure of it\. Check the list/],
                [{ result: 'store_shut' }, /couldn't block this site: it can't open the store.*hatchling-broker doctor/],
                ...[{ result: 'listed', grants: [] }, { result: 'revoked' }, { result: 'not_found' }, { result: 'unblocked' }, { result: 'blocked_sites', sites: [] }].map(outcome => [outcome, unsure]),
            ]],
        ['unblock', 'shop.example', [
                [{ result: 'not_found' }, /no longer blocked/],
                [{ result: 'off' }, /has not given it a place to/],
                [{ result: 'failed' }, /couldn't unblock this site, or couldn't be sure of it\. Check the list/],
                ...[{ result: 'listed', grants: [] }, { result: 'revoked' }, { result: 'blocked', host: 'shop.example' }, { result: 'blocked_sites', sites: [] }, { result: 'blocks_full' }, { result: 'not_a_site' }, { result: 'store_shut' }].map(outcome => [outcome, unsure]),
            ]],
        ['revoke', 'https://shop.example', [{ result: 'blocked', host: 'shop.example' }, { result: 'unblocked' }, { result: 'blocked_sites', sites: [] }, { result: 'blocks_full' }, { result: 'not_a_site' }, { result: 'store_shut' }].map(outcome => [outcome, /revoke is not confirmed/])],
    ];
    for (const [op, host, answers] of cases)
        for (const [outcome, words] of answers) {
            const live = connected();
            const pending = set(live.adapter, host, op === 'block' ? 'block' : 'ask');
            await flush();
            live.grants(op, outcome);
            await flush();
            // What the lists say again doesn't change the answer.
            for (const list of ['list', 'list_blocked'])
                live.grants(list, { result: 'failed' });
            const settled = await pending;
            assert.equal(settled.ok, false, `${op}: ${outcome.result}`);
            assert.match(settled.message, words, `${op}: ${outcome.result}`);
        }
});
test('a refusal, another kind of answer and no connection: nothing is said to be done', async () => {
    for (const policy of ['block', 'ask']) {
        const host = policy === 'block' ? 'https://shop.example' : 'shop.example';
        for (const [result, words] of [[{ result: 'refused', reason: 'not_granted' }, /may not block or unblock sites, so nothing was changed/], [{ result: 'decided', confirmation_id: 'c', decision: 'approve' }, /not known whether this was done/]]) {
            const live = connected();
            const pending = set(live.adapter, host, policy);
            await flush();
            live.answer(live.asked(policy === 'block' ? 'block' : 'unblock').at(-1), result);
            const settled = await pending;
            assert.equal(settled.ok, false);
            assert.match(settled.message, words);
            assert.equal(live.asked('list_blocked').length, 1, 'nothing changed, so nothing is read again');
        }
        const gone = connected();
        gone.adapter.dispose();
        assert.equal((await set(gone.adapter, host, policy)).ok, false);
        assert.equal(gone.asked('block').length + gone.asked('unblock').length, 0, 'nothing was sent');
    }
});
