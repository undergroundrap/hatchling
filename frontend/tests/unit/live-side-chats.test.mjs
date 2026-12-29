// The owner's side chats over the live adapter (WO-078): the list the broker
// keeps and what's done to it, what each chat is at, and that nothing said in
// one is shown, counted or stopped in another.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatWork } from '../../dist/app/adapters/live/chat-work.js';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { STARTS_AFRESH } from '../../dist/app/session/conversations.js';
import { SAMPLE_WELCOME, sampleEvent, sampleTime } from '../../dist/app/adapters/live/fixtures.js';
class FakeTransport {
    sent = [];
    connect(handlers) { this.handlers = handlers; }
    send(text) { this.sent.push(JSON.parse(text)); }
    close() { }
    wait() { return () => undefined; }
    deliver(frame) { this.handlers.received(JSON.stringify(frame)); }
    open(more = {}) {
        this.handlers.opened();
        this.deliver({ ...SAMPLE_WELCOME, ...more });
    }
}
const flush = () => new Promise(resolve => setImmediate(resolve));
const TAXES = { chat_id: 'chat-taxes', title: 'Taxes', opened_at: 1790000000, memory: 'shared' };
const GARDEN = { chat_id: 'chat-garden', title: 'Garden', opened_at: 1790000100, memory: 'shared' };
/** The app connected to a broker that this test is, with `lists` answered to what it reads first; none leaves that waiting. */
async function stand(...chats) {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    transport.open({ kept_to: 1 });
    let seq = 0;
    const asked = op => transport.sent.filter(frame => frame.action?.action === 'manage_chats' && (op === undefined || frame.action.op.op === op));
    const result = (frame, said) => { transport.deliver({ type: 'action_result', request_id: frame.request_id, result: said }); return flush(); };
    const outcome = (frame, said) => result(frame, { result: 'chats', outcome: said });
    const live = {
        transport, adapter, asked, result, outcome,
        state: () => adapter.getSnapshot(),
        port: adapter.sideChats,
        list: (...all) => outcome(asked('list').at(-1), { result: 'listed', chats: all }),
        seq: () => seq,
        event: body => { transport.deliver(sampleEvent(++seq, seq, body)); },
        said: (chat_id, message_id, more = {}) => live.event({ kind: 'chat_message', chat_id, message_id, author: 'agent', text: `Said in ${chat_id}.`, ...more }),
        status: (state, more = {}) => live.event({ kind: 'agent_status', state, detail: '', ...more }),
        ran: (cell_id, more = {}) => live.event({ kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `${cell_id}:summary`, run_id: cell_id, ts: sampleTime(seq), cell_id, chat: true, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 1, output_tokens: 1, ...more } }),
        changed: () => live.event({ kind: 'chats_changed' }),
        last: action => transport.sent.filter(frame => frame.action?.action === action).at(-1),
        do: async (command, answer) => {
            const before = asked().length;
            const doing = adapter.execute(command);
            await flush();
            assert.equal(asked().length, before + 1, 'asked once');
            const { op } = asked().at(-1).action;
            await answer(asked().at(-1));
            return { op, did: await doing };
        },
    };
    if (chats.length > 0)
        await live.list(...chats);
    return live;
}
const titles = live => live.state().chats.map(chat => chat.title);
test('the list is read as the app connects and as it changes, and shown with the chat opened last first', async () => {
    const live = await stand();
    assert.deepEqual([live.asked('list').length, live.port.list()], [1, { kind: 'unread' }]);
    assert.deepEqual(titles(live), ['Main']);
    await live.list(TAXES, GARDEN);
    assert.deepEqual(live.port.list(), { kind: 'read' });
    assert.deepEqual(live.state().chats.map(({ id, title, updatedAt }) => [id, title, updatedAt]), [
        ['main', 'Main', undefined],
        ['chat-garden', 'Garden', new Date(1790000100000).toISOString()],
        ['chat-taxes', 'Taxes', new Date(1790000000000).toISOString()],
    ]);
    live.changed();
    assert.equal(live.asked('list').length, 2);
    await live.list({ ...TAXES, title: 'Taxes 2026' }, GARDEN);
    assert.deepEqual(titles(live), ['Main', 'Garden', 'Taxes 2026']);
    // It's read anew after the connection was lost: what changed meanwhile isn't said.
    live.transport.handlers.closed('Gone.');
    assert.deepEqual(titles(live), ['Main', 'Garden', 'Taxes 2026'], 'kept while there’s no connection');
    assert.equal(live.port.mayHave('chat-taxes'), true);
    live.adapter.chatSession.reconnect();
    live.transport.open();
    assert.equal(live.asked('list').length, 3);
});
test('a list asked for before a change isn’t taken: it’s read once more, however often it changed', async () => {
    const live = await stand(TAXES);
    live.changed();
    const early = live.asked('list').at(-1);
    live.changed();
    live.changed();
    live.said('chat-garden', 'm1');
    assert.equal(live.asked('list').length, 2, 'one read at a time');
    // Answered from before the garden's chat was opened.
    await live.outcome(early, { result: 'listed', chats: [TAXES] });
    assert.equal(live.asked('list').length, 3);
    await live.list(TAXES, GARDEN);
    assert.deepEqual(live.state().messages.map(({ id }) => id), ['m1'], 'what was said in it is still here');
    assert.equal(live.asked('list').length, 3);
});
test('opening, renaming and deleting one is asked of the broker, and what it answers is here at once', async () => {
    const live = await stand(TAXES);
    const opened = await live.do({ type: 'chat.create', title: 'Garden' }, frame => live.outcome(frame, { result: 'opened', chat: GARDEN }));
    assert.deepEqual(opened, { op: { op: 'open', title: 'Garden', memory: 'shared' }, did: { ok: true, message: 'Side chat opened.', id: 'chat-garden' } });
    assert.deepEqual(titles(live), ['Main', 'Garden', 'Taxes']);
    // Told of it by the list first, it's there once all the same.
    await live.do({ type: 'chat.create', title: 'Garden' }, frame => live.outcome(frame, { result: 'opened', chat: GARDEN }));
    assert.deepEqual(titles(live), ['Main', 'Garden', 'Taxes']);
    const renamed = await live.do({ type: 'chat.rename', id: 'chat-taxes', title: 'Taxes 2026' }, frame => live.outcome(frame, { result: 'renamed', chat: { ...TAXES, title: 'Taxes 2026' } }));
    assert.deepEqual(renamed, { op: { op: 'rename', chat_id: 'chat-taxes', title: 'Taxes 2026' }, did: { ok: true, message: 'Chat renamed.', id: 'chat-taxes' } });
    assert.deepEqual(titles(live), ['Main', 'Garden', 'Taxes 2026']);
    live.said('chat-taxes', 'm1');
    const deleted = await live.do({ type: 'chat.delete', id: 'chat-taxes' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-taxes' }));
    assert.deepEqual(deleted, { op: { op: 'delete', chat_id: 'chat-taxes' }, did: { ok: true, message: 'Side chat deleted.' } });
    assert.deepEqual([titles(live), live.state().messages], [['Main', 'Garden'], []]);
    assert.deepEqual(live.port.gone(), [], 'the owner did it here, and isn’t told of it');
    assert.equal(live.port.mayHave('chat-taxes'), false);
});
test('what a chat shares is set as it’s opened and later, and a word the app doesn’t know is separate (WO-082)', async () => {
    const live = await stand(TAXES, { ...GARDEN, memory: 'borrows' });
    const shares = () => ['main', 'chat-garden', 'chat-taxes', 'chat-gone'].map(id => live.port.sharing(id));
    assert.deepEqual(shares(), [null, 'separate', 'shared', null]);
    const does = async (doing, answered) => {
        await flush();
        const { op } = live.asked().at(-1).action;
        await live.outcome(live.asked().at(-1), answered);
        return { op, did: await doing };
    };
    const set = (memory, now) => does(live.port.share('chat-taxes', memory), { result: 'memory_set', chat: { ...TAXES, memory: now } });
    assert.deepEqual(await set('separate', 'separate'), { op: { op: 'set_memory', chat_id: 'chat-taxes', memory: 'separate' }, did: { ok: true, message: 'This chat is separate now, from your next message.', id: 'chat-taxes' } });
    assert.equal(live.port.sharing('chat-taxes'), 'separate');
    // What's said is what it is now, not what was asked for.
    assert.equal((await set('separate', 'shared')).did.message, 'This chat is shared now, and the agent starts afresh in it. What was kept in it before stays in it.');
    assert.equal(live.port.sharing('chat-taxes'), 'shared');
    const trip = { ...GARDEN, chat_id: 'chat-trip', title: 'Trip', memory: 'separate' };
    const { op } = await does(live.port.open('Trip', 'separate'), { result: 'opened', chat: trip });
    assert.deepEqual(op, { op: 'open', title: 'Trip', memory: 'separate' });
    assert.equal(live.port.sharing('chat-trip'), 'separate');
    // Refused, or answered with something else, it's as it was.
    assert.deepEqual((await does(live.port.share('chat-taxes', 'separate'), { result: 'renamed', chat: TAXES })).did.ok, false);
    assert.equal(live.port.sharing('chat-taxes'), 'shared');
});
/** One kept separate that may use others (#1494). */
const TRIP = { chat_id: 'chat-trip', title: 'Trip', opened_at: 1790000200, memory: 'separate' };
const answers = live => async (doing, answered) => {
    await flush();
    const { op } = live.asked().at(-1).action;
    await live.outcome(live.asked().at(-1), answered);
    return { op, did: await doing };
};
test('a separate chat is let use others, and what’s said is what the broker made of it (#1494)', async () => {
    const live = await stand(TAXES, GARDEN, TRIP);
    const does = answers(live);
    const set = (uses, chat, more = {}) => does(live.port.share('chat-trip', 'separate', uses), { result: 'memory_set', chat: { ...TRIP, ...chat }, ...more });
    const some = await set(['shared', 'main', 'chat-garden'], { uses: ['shared', 'local', 'chat-garden'], used_others: true });
    assert.deepEqual(some, { op: { op: 'set_memory', chat_id: 'chat-trip', memory: 'separate', uses: ['shared', 'local', 'chat-garden'] }, did: { ok: true, message: 'This chat is separate now, and may use your shared chats, the main chat and “Garden”, from your next message.', id: 'chat-trip' } });
    assert.deepEqual(live.port.uses('chat-trip'), ['shared', 'main', 'chat-garden']);
    assert.deepEqual(['main', 'chat-garden', 'shared', 'chat-taxes'].map(id => live.port.usedBy(id)), [['chat-trip'], ['chat-trip'], ['chat-trip'], []]);
    assert.deepEqual(['chat-trip', 'chat-taxes', 'main'].map(id => live.port.usedOthers(id)), [true, false, false]);
    assert.deepEqual(['shared', 'main', 'chat-taxes', 'chat-gone'].map(id => live.port.called(id)), ['your shared chats', 'the main chat', '“Taxes”', 'a chat that’s gone']);
    // Asked for two, and it's one the broker has: that one is said.
    assert.match((await set(['chat-taxes', 'chat-garden'], { uses: ['chat-taxes'], used_others: true })).did.message, /may use “Taxes”, from/u);
    // With none, the ones it had go, and what it took over isn't said to.
    const none = await set([], { used_others: true });
    assert.deepEqual([none.op, none.did.message], [{ op: 'set_memory', chat_id: 'chat-trip', memory: 'separate' }, 'This chat is separate now, and uses no other, from your next message. What it remembered from another stays in it.']);
    assert.deepEqual([live.port.uses('chat-trip'), live.port.uses('chat-gone'), live.port.usedOthers('chat-trip')], [[], [], true]);
    // Shared, it uses none, whatever it did.
    assert.equal((await set([], { memory: 'shared', used_others: true })).did.message, 'This chat is shared now, and the agent starts afresh in it. What was kept in it before stays in it.');
    // Many are counted.
    const many = Array.from({ length: 5 }, (_, at) => `chat-gone-${at}`);
    assert.match((await set(many, { uses: many })).did.message, /may use a chat that’s gone, a chat that’s gone, a chat that’s gone and 2 more, from/u);
});
test('a chat made separate, or deleted, goes out of what the others use, and which is said (#1494)', async () => {
    const uses = { ...TRIP, uses: ['chat-taxes', 'chat-garden'], used_others: true }, work = { ...TRIP, chat_id: 'chat-work', title: 'Work', uses: ['chat-garden'], used_others: true };
    const live = await stand(TAXES, GARDEN, uses, work);
    assert.deepEqual(live.port.usedBy('chat-garden'), ['chat-work', 'chat-trip']);
    const { did } = await answers(live)(live.port.share('chat-garden', 'separate'), { result: 'memory_set', chat: { ...GARDEN, memory: 'separate' }, left: ['chat-trip', 'chat-work'] });
    assert.equal(did.message, 'This chat is separate now, from your next message. “Trip” and “Work” can’t use it any more.');
    // Known here at once, before the list is read again.
    assert.deepEqual(['chat-trip', 'chat-work', 'chat-garden', 'chat-taxes'].map(id => live.port.uses(id)), [['chat-taxes'], [], [], []]);
    await live.do({ type: 'chat.delete', id: 'chat-taxes' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-taxes' }));
    assert.deepEqual([live.port.uses('chat-trip'), live.port.usedBy('chat-taxes')], [[], []]);
});
test('a pick that can’t be is said in the broker’s words, and the list is read again; a lost answer says nothing is known (#1494)', async () => {
    for (const reason of ['no_such_pick', 'pick_uses_others', 'is_picked', 'unknown']) {
        const live = await stand(TAXES, TRIP);
        const { did } = await answers(live)(live.port.share('chat-trip', 'separate', ['chat-taxes']), { result: 'refused', reason, said: `No: ${reason}.` });
        assert.deepEqual(did, { ok: false, message: `No: ${reason}.` });
        assert.deepEqual([live.asked('list').length, live.port.uses('chat-trip')], [2, []]);
    }
    const live = await stand(TAXES, TRIP);
    const { did } = await answers(live)(live.port.share('chat-trip', 'separate', ['chat-taxes']), { result: 'refused', reason: 'failed', said: 'Not kept.' });
    assert.deepEqual([did.message, live.asked('list').length], ['Not kept.', 1]);
    const lost = live.port.share('chat-trip', 'separate', ['chat-taxes']);
    await flush();
    live.transport.handlers.closed();
    assert.deepEqual(await lost, { ok: false, message: 'The connection closed before Hatchling answered. It may still have been received.' });
    assert.deepEqual([live.port.uses('chat-trip'), live.port.isUnsure('chat-trip'), live.port.isUnsure('chat-taxes')], [[], true, false]);
    // Till the list, read again, says what came of it: one that can't be read doesn't.
    live.adapter.chatSession.reconnect();
    live.transport.open();
    await live.outcome(live.asked('list').at(-1), { result: 'refused', reason: 'unreadable', said: 'No.' });
    assert.equal(live.port.isUnsure('chat-trip'), true);
    void live.port.refresh();
    await live.list(TAXES, TRIP);
    assert.equal(live.port.isUnsure('chat-trip'), false);
    // Asked again and answered, it's known too.
    const again = live.port.share('chat-trip', 'separate', []);
    await flush();
    live.transport.handlers.closed();
    await again;
    live.adapter.chatSession.reconnect();
    live.transport.open();
    await answers(live)(live.port.share('chat-trip', 'separate', []), { result: 'memory_set', chat: TRIP });
    assert.equal(live.port.isUnsure('chat-trip'), false);
});
test('what a run was given from other chats is said by their names as they are now, and of one that’s gone, that (#1494)', async () => {
    const live = await stand();
    const answered = (run, more) => {
        live.said('local', `m-${run}`, { run });
        live.ran(run, more);
    };
    const line = run => live.state().messages.find(({ id }) => id === `m-${run}:trail`).text;
    const rows = run => live.state().threads.find(({ id }) => id === `${run}:summary`).lanes[0].rows.filter(({ title }) => title === 'Was given something from other chats').map(({ subtitle }) => subtitle);
    answered('some', { looked_in: ['chat-taxes', 'local', 'shared'], tools: [{ tool: 'memory_recall', done: 1, asked: 0, refused: 0, failed: 0 }], said: 1 });
    // The list isn't read yet, so nothing is known to be gone.
    assert.deepEqual(rows('some'), ['a side chat, the main chat and your shared chats']);
    await live.list(TAXES, { ...GARDEN, title: 'Taxes' });
    assert.deepEqual(rows('some'), ['“Taxes”, the main chat and your shared chats']);
    assert.equal(line('some'), 'Used: Looked in your memory, given 1 earlier message of yours. Given something from “Taxes”, the main chat and your shared chats.');
    // Two of one name are both named, and the line counts what it has no room for.
    answered('many', { looked_in: ['chat-taxes', 'chat-garden', 'local', 'shared', 'chat-none'], thinking_off: 1 });
    assert.deepEqual(rows('many'), ['“Taxes”, “Taxes”, the main chat, your shared chats and a chat that’s gone']);
    assert.equal(line('many'), 'Used no tools. Written with thinking off. Given something from “Taxes”, “Taxes”, the main chat and 2 more.');
    assert.equal(live.state().threads.find(({ id }) => id === 'many:summary').summary, 'Used no tools, and was given something from other chats.');
    // Its name changes, and it goes: so does what's said.
    live.changed();
    await live.list({ ...TAXES, title: 'Money' });
    assert.deepEqual([rows('some'), line('some')], [['“Money”, the main chat and your shared chats'], 'Used: Looked in your memory, given 1 earlier message of yours. Given something from “Money”, the main chat and your shared chats.']);
    live.changed();
    await live.list();
    assert.deepEqual(rows('some'), ['a chat that’s gone, the main chat and your shared chats']);
    // Its own answers there are counted apart (#1494).
    const looked = [{ tool: 'memory_recall', done: 1, asked: 0, refused: 0, failed: 0 }];
    answered('answer', { answers: 2, answered_in: ['chat-taxes', 'local'], tools: looked, said: 2 });
    assert.equal(line('answer'), 'Used: Looked in your memory, given 2 earlier messages of yours. Given 2 of its earlier answers, from a chat that’s gone and the main chat.');
    answered('both', { answers: 1, answered_in: ['local'], looked_in: ['shared'], tools: looked, said: 1 });
    assert.equal(line('both'), 'Used: Looked in your memory, given 1 earlier message of yours. Given something from your shared chats. Given 1 of its earlier answers, from the main chat.');
    // Of no other chat, nothing is said.
    for (const [run, more] of [['none', {}], ['empty', { looked_in: [] }]]) {
        answered(run, more);
        assert.deepEqual([rows(run), line(run)], [[], 'Used no tools: this answer came from the model alone.']);
    }
});
test('a list on its way from before the owner’s own change isn’t taken for another device’s', async () => {
    const live = await stand(TAXES);
    void live.port.refresh();
    const early = live.asked('list').at(-1);
    await live.do({ type: 'chat.create', title: 'Garden' }, frame => live.outcome(frame, { result: 'opened', chat: GARDEN }));
    await live.outcome(early, { result: 'listed', chats: [TAXES] });
    assert.deepEqual([titles(live), live.port.gone()], [['Main', 'Garden', 'Taxes'], []], 'the new one isn’t gone');
    await live.list(TAXES, GARDEN);
    void live.port.refresh();
    const later = live.asked('list').at(-1);
    await live.do({ type: 'chat.delete', id: 'chat-taxes' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-taxes' }));
    await live.outcome(later, { result: 'listed', chats: [TAXES, GARDEN] });
    assert.deepEqual(titles(live), ['Main', 'Garden'], 'nor back');
    await live.list(GARDEN);
    assert.deepEqual(live.port.gone(), []);
});
test('what isn’t done says why, in the broker’s words where it has some, and changes nothing', async () => {
    const live = await stand(TAXES);
    const command = { type: 'chat.delete', id: 'chat-taxes' };
    const full = 'You have 32 side chats, as many as there can be. Delete one to open another.';
    const cases = [
        [frame => live.outcome(frame, { result: 'refused', reason: 'full', said: full }), full],
        [frame => live.result(frame, { result: 'refused', reason: 'not_granted' }), 'This connection may not open, change or delete chats.'],
        [frame => live.result(frame, { result: 'refused', reason: 'unavailable' }), 'Hatchling can’t do that right now, so nothing changed.'],
        [frame => live.result(frame, { result: 'nothing_to_stop', chat_id: 'local' }), 'Hatchling answered with something else, so this isn’t confirmed.'],
        [frame => live.outcome(frame, { result: 'listed', chats: [] }), 'Hatchling answered with something else, so this isn’t confirmed.'],
    ];
    for (const [answer, message] of cases)
        for (const asks of [command, { type: 'chat.create', title: 'x' }, { type: 'chat.rename', id: 'chat-taxes', title: 'x' }])
            assert.deepEqual((await live.do(asks, answer)).did, { ok: false, message }, asks.type);
    assert.deepEqual(titles(live), ['Main', 'Taxes']);
    // One that's gone already: the list is read again, as it doesn't say so here.
    const reads = live.asked('list').length;
    const said = 'That chat isn’t there any more.';
    assert.deepEqual((await live.do(command, frame => live.outcome(frame, { result: 'refused', reason: 'unknown', said }))).did, { ok: false, message: said });
    assert.equal(live.asked('list').length, reads + 1);
    live.transport.handlers.closed('Gone.');
    assert.equal((await live.adapter.execute(command)).ok, false);
});
test('no side chats here, or a list that can’t be read, is said and is no empty list', async () => {
    const live = await stand();
    const refused = (reason, said) => live.outcome(live.asked('list').at(-1), { result: 'refused', reason, said });
    await refused('off', 'There’s only the main chat here.');
    assert.deepEqual(live.port.list(), { kind: 'none', why: 'There’s only the main chat here.' });
    assert.equal(live.port.mayHave('chat-taxes'), false);
    void live.port.refresh();
    await live.result(live.asked('list').at(-1), { result: 'refused', reason: 'not_granted' });
    assert.deepEqual(live.port.list(), { kind: 'none', why: '' });
    void live.port.refresh();
    await live.list(TAXES);
    live.said('chat-taxes', 'm1');
    // What was read before stays, and any chat may be there: one in the address isn't given up.
    void live.port.refresh();
    await refused('unreadable', 'Your list can’t be read.');
    assert.deepEqual(live.port.list(), { kind: 'failed', why: 'Your list can’t be read.' });
    assert.deepEqual([titles(live), live.state().messages.length], [['Main', 'Taxes'], 1]);
    assert.deepEqual(['chat-taxes', 'chat-other', 'main', 'reference'].map(id => live.port.mayHave(id)), [true, true, false, false]);
    for (const odd of [{ result: 'nothing_to_stop', chat_id: 'local' }, { result: 'refused', reason: 'unavailable' }, { result: 'chats', outcome: { result: 'deleted', chat_id: 'chat-taxes' } }]) {
        void live.port.refresh();
        await live.result(live.asked('list').at(-1), odd);
        assert.deepEqual(live.port.list(), { kind: 'failed', why: 'Hatchling couldn’t read your side chats.' });
    }
    // Lost on the way, it says nothing of the list.
    void live.port.refresh();
    await live.list(TAXES);
    void live.port.refresh();
    live.transport.handlers.closed('Gone.');
    await flush();
    assert.deepEqual(live.port.list(), { kind: 'read' });
});
test('a chat deleted on another device goes with all that was said in it, and is told once', async () => {
    const live = await stand(TAXES, GARDEN);
    live.said('chat-taxes', 'm1', { author: 'user' });
    live.said('chat-taxes', 'm2', { run: 'run-a', out_of_steps: true });
    live.said('chat-garden', 'm3');
    live.said('chat-taxes', 'm4', { author: 'user', text: 'One more thing' });
    live.status('working', { chat_id: 'chat-taxes', detail: 'One more thing' });
    live.event({ kind: 'agent_step', chat_id: 'chat-taxes', tokens: 12 });
    assert.equal(live.state().threads.length, 2);
    const stopped = () => live.adapter.happenings.items().map(({ opens }) => opens);
    assert.deepEqual(stopped(), [{ page: 'chat', item: 'm2', chat: 'chat-taxes' }]);
    live.changed();
    await live.list(GARDEN);
    assert.deepEqual(stopped(), []);
    assert.equal((await live.adapter.execute({ type: 'message.choose', id: 'm2:going', option: 'Keep going' })).ok, false, 'an offer that went with its chat');
    assert.deepEqual([titles(live), live.state().messages.map(({ id }) => id), live.state().threads, live.state().turn], [['Main', 'Garden'], ['m3'], [], 'idle']);
    assert.deepEqual([live.port.turn('chat-taxes'), live.adapter.usage.written('chat-taxes')], ['idle', null]);
    // The last word of its run, come after the list: shown nowhere.
    live.status('working', { chat_id: 'chat-taxes' });
    live.said('chat-taxes', 'm5', { run: 'run-b' });
    assert.deepEqual([live.state().turn, live.state().messages.length, live.adapter.ideas.current === undefined], ['idle', 1, false]);
    assert.deepEqual(live.port.gone(), [{ id: 'chat-taxes', title: 'Taxes', isOwn: false }]);
    assert.deepEqual(live.port.gone(), []);
    const sent = live.transport.sent.length;
    const outcome = await live.adapter.chatSession.send({ id: 's1', command: { type: 'chat.send', chatId: 'chat-taxes', text: 'Hello' } });
    assert.deepEqual([outcome, live.transport.sent.length], [{ state: 'rejected', detail: 'This chat was deleted, so nothing was sent.' }, sent]);
    // Back from a backup, it's as the broker says it from then on: nothing of it was kept here.
    live.changed();
    await live.list(TAXES, GARDEN);
    assert.deepEqual([titles(live), live.state().messages.map(({ id }) => id).filter(id => id !== 'm5'), live.state().threads], [['Main', 'Garden', 'Taxes'], ['m3'], []]);
});
test('what ended in a side chat isn’t taken for seen, or for news, before it’s known which chats there are', async () => {
    const live = await stand();
    const { happenings } = live.adapter;
    live.said('chat-taxes', 'm1', { run: 'run-a', out_of_steps: true });
    const others = async () => {
        for (const frame of live.transport.sent.filter(({ action }) => action !== undefined && action.action !== 'manage_chats'))
            await live.result(frame, { result: 'refused', reason: 'unavailable' });
    };
    await others();
    assert.deepEqual([happenings.items(), happenings.read()], [[], false]);
    happenings.shown();
    await live.list(TAXES);
    assert.deepEqual([happenings.items().length, happenings.read(), happenings.waiting()], [1, true, false], 'the first time the owner looks, nothing is news');
    happenings.shown();
    live.said('chat-taxes', 'm2', { run: 'run-b', out_of_steps: true });
    assert.equal(happenings.waiting(), true);
});
test('what the agent does is each chat’s own, with the chat a message waits for', async () => {
    const live = await stand(TAXES);
    const turns = () => ['main', 'chat-taxes'].map(id => [live.port.turn(id), live.port.waitsFor(id)]);
    live.said('chat-taxes', 'm1', { author: 'user', text: 'Sort these' });
    live.status('working', { chat_id: 'chat-taxes', detail: 'Sort these' });
    live.event({ kind: 'agent_step', chat_id: 'chat-taxes', tokens: 40, tool: 'memory_recall' });
    assert.deepEqual(turns(), [['idle', null], ['working', null]]);
    assert.equal(live.state().turn, 'working', 'it’s at work, whichever chat it’s in');
    assert.deepEqual(['main', 'chat-taxes'].map(id => live.adapter.usage.written(id)), [null, 40]);
    live.said('local', 'm2', { author: 'user', text: 'And this' });
    live.status('working', { detail: 'And this', waits_for: 'chat-taxes' });
    assert.deepEqual(turns(), [['working', 'chat-taxes'], ['working', null]]);
    const doing = () => live.state().threads.map(({ chatId, state, statusTitle }) => [chatId, state, statusTitle]);
    assert.deepEqual(doing(), [['main', 'running', 'Waiting its turn'], ['chat-taxes', 'running', live.state().threads[1].statusTitle]]);
    assert.notEqual(live.state().threads[1].statusTitle, 'Waiting its turn');
    // A run's end and its answer are its own chat's.
    live.said('chat-taxes', 'm3', { run: 'run-a' });
    live.ran('run-a', { chat_id: 'chat-taxes' });
    live.status('idle', { chat_id: 'chat-taxes' });
    live.status('working', { detail: 'And this' });
    assert.deepEqual(turns(), [['working', null], ['idle', null]]);
    assert.deepEqual(doing().map(([chatId, state]) => [chatId, state]), [['chat-taxes', 'completed'], ['main', 'running'], ['chat-taxes', 'completed']], 'the run’s own record is its chat’s too');
    live.status('working', { chat_id: 'chat-taxes', waits_for: 'local' });
    assert.deepEqual([turns(), live.state().turn], [[['working', null], ['working', 'main']], 'working']);
    // Messages that joined a run are of its chat.
    live.said('chat-taxes', 'm4', { author: 'user', text: 'One' });
    live.said('chat-taxes', 'm5', { author: 'user', text: 'Two' });
    live.event({ kind: 'messages_joined', chat_id: 'chat-taxes', count: 1 });
    assert.deepEqual(live.state().threads.filter(({ state }) => state === 'running').map(({ id }) => id), ['m4', 'm2']);
});
test('stopping, going on and a new conversation are for the chat they were pressed in', async () => {
    const live = await stand(TAXES);
    live.said('local', 'm1', { run: 'run-a', out_of_steps: true });
    live.said('chat-taxes', 'm2', { run: 'run-b', out_of_steps: true });
    const offers = () => live.state().messages.filter(({ id }) => id.endsWith(':going')).map(({ id }) => id);
    assert.deepEqual(offers(), ['m1:going', 'm2:going'], 'each chat’s last answer can be gone on from');
    assert.ok(live.state().messages.some(({ id }) => id === 'm2:keep'), 'and be kept for later');
    const going = live.adapter.execute({ type: 'message.choose', id: 'm2:going', option: 'Keep going' });
    await flush();
    assert.deepEqual(live.last('keep_going').action, { action: 'keep_going', chat_id: 'chat-taxes' });
    await live.result(live.last('keep_going'), { result: 'nothing_to_continue', chat_id: 'chat-taxes' });
    assert.equal((await going).ok, false);
    assert.deepEqual(offers(), ['m1:going']);
    const stopping = live.port.stop('chat-taxes');
    await flush();
    assert.deepEqual(live.last('stop_run').action, { action: 'stop_run', chat_id: 'chat-taxes' });
    await live.result(live.last('stop_run'), { result: 'run_stopped', chat_id: 'chat-taxes' });
    assert.deepEqual(await stopping, { ok: true, message: 'Stopped.' });
    void live.adapter.execute({ type: 'turn.interrupt' });
    await flush();
    assert.equal(live.last('stop_run').action.chat_id, 'local', 'the Command names no chat: it’s the main one’s');
    const files = () => live.transport.sent.filter(frame => frame.action?.action === 'list_library').length;
    const before = files();
    const starting = live.adapter.conversations.start('chat-taxes');
    await flush();
    await live.result(live.last('new_conversation'), { result: 'conversation_started', chat_id: 'chat-taxes' });
    assert.equal((await starting).ok, true);
    assert.deepEqual([offers(), files()], [['m1:going'], before], 'the main chat’s offer stays, and so do its files');
    // The broker's word of it, as another device sees it: that chat's alone.
    live.said('local', 'm3', { author: 'system', text: 'New conversation. The agent is given nothing said before.' });
    live.said('chat-taxes', 'm4', { run: 'run-c', out_of_steps: true });
    assert.ok(offers().includes('m4:going'));
    // So does deleting what they wrote in it (WO-081).
    void live.adapter.conversations.start('chat-taxes', undefined, true);
    await flush();
    assert.deepEqual(live.last('new_conversation').action, { action: 'new_conversation', chat_id: 'chat-taxes', forget: true });
});
test('“Keep going” is under each chat’s own last answer, whatever a schedule or another chat says after it (#1482)', async () => {
    const live = await stand(TAXES);
    const offers = () => live.state().messages.filter(({ id }) => id.endsWith(':going')).map(({ id }) => id);
    live.said('local', 'm1', { run: 'run-a', out_of_steps: true });
    live.said('chat-taxes', 'm2', { run: 'run-b', out_of_steps: true });
    live.ran('run-s', { chat: false });
    live.said('local', 's1', { run: 'run-s' });
    assert.deepEqual(offers(), ['m1:going', 'm2:going'], 'the schedule answered nobody');
    live.ran('run-c', { chat_id: 'chat-taxes' });
    live.said('chat-taxes', 'm3', { run: 'run-c' });
    assert.deepEqual(offers(), ['m1:going'], 'the later answer is that chat’s last');
    live.said('local', 'm4', { author: 'user', text: 'Something else' });
    assert.deepEqual(offers(), []);
});
test('a separate chat’s answer may be carried on from but not kept for later, and neither once the chat shares again (WO-082)', async () => {
    const live = await stand({ ...TAXES, memory: 'separate' }, GARDEN);
    for (const chat of ['chat-taxes', 'chat-garden'])
        live.said(chat, `${chat}-m`, { run: `run-${chat}`, out_of_steps: true });
    const offers = chat => live.state().messages.filter(entry => entry.kind === 'choice' && entry.chatId === chat).map(entry => entry.options[0]);
    assert.deepEqual([offers('chat-taxes'), offers('chat-garden')], [['Keep going'], ['Keep going', 'Keep for later']]);
    for (const answer of ['chat-taxes-m', 'one-that-went']) {
        const pressed = await live.adapter.execute({ type: 'message.choose', id: `${answer}:keep`, option: 'Keep for later' });
        assert.equal(pressed.ok, false, 'nor by a press from before');
    }
    assert.equal(live.transport.sent.some(frame => frame.action?.action === 'manage_suggestions' && frame.action.op.op !== 'list'), false);
    // It shares again, and the broker's line says where the agent starts from.
    live.said('chat-taxes', 'line', { author: 'system', text: `${STARTS_AFRESH} What's above stays in this chat.` });
    live.changed();
    await live.list(TAXES, GARDEN);
    assert.deepEqual([offers('chat-taxes'), offers('chat-garden')], [[], ['Keep going', 'Keep for later']]);
    live.said('chat-taxes', 'later', { run: 'run-later', out_of_steps: true });
    assert.deepEqual(offers('chat-taxes'), ['Keep going', 'Keep for later']);
});
test('“Bring the older one back” stays under its notice in the main chat, whatever other chat is opened, looked into or deleted (WO-081)', async () => {
    const live = await stand({ ...TAXES, memory: 'separate' }, GARDEN);
    const ops = op => live.transport.sent.filter(frame => frame.action?.action === 'manage_memory' && frame.action.op.op === op);
    const says = (op, outcome) => live.result(ops(op).at(-1), { result: 'memory', outcome });
    const newer = { id: 'user/kept-1', content: 'Answer in English.', kept_at: 1797595200, approved: true, from: { from: 'loop' }, replaces: 'Answer in German.', brings_back: 'user/kept-0' };
    const offers = () => live.state().messages.filter(({ id }) => id.endsWith(':back')).map(({ id, chatId, selected }) => [id, chatId, selected]);
    const offered = [['n-1:back', 'main', null]];
    live.event({ kind: 'chat_message', chat_id: 'local', message_id: 'n-1', author: 'system', text: 'From now on: “Answer in English.”', remembered: 'user/kept-1', brings_back: 'user/kept-0' });
    void live.adapter.memoryDetails.retry();
    await flush();
    await says('list', { result: 'listed', kept: [newer], in_chats: ['chat-taxes'] });
    assert.deepEqual(offers(), offered);
    // The separate chat is opened, with what it keeps for itself.
    await live.adapter.execute({ type: 'chat.read', id: 'chat-taxes' });
    live.said('chat-taxes', 'm-1');
    live.said('chat-garden', 'm-2');
    const looked = live.adapter.memoryDetails.ofChat('chat-taxes');
    await flush();
    assert.equal(ops('list').at(-1).action.op.chat_id, 'chat-taxes');
    await says('list', { result: 'listed', kept: [{ id: 'chat-taxes/kept-2', content: 'Its own.', kept_at: 1797595300, approved: true, from: { from: 'not_recorded' } }] });
    await says('recently_forgotten', { result: 'recently_forgotten', forgotten: [] });
    assert.equal((await looked).kind, 'read');
    assert.deepEqual(offers(), offered);
    // Another is deleted, and the main one is opened again.
    await live.do({ type: 'chat.delete', id: 'chat-garden' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-garden' }));
    await live.adapter.execute({ type: 'chat.read', id: 'main' });
    assert.deepEqual(offers(), offered);
    const choosing = live.adapter.execute({ type: 'message.choose', id: 'n-1:back', option: 'Bring the older one back' });
    await flush();
    assert.deepEqual(ops('restore').map(frame => frame.action.op), [{ op: 'restore', id: 'user/kept-0' }]);
    await says('restore', { result: 'restored' });
    await says('list', { result: 'listed', kept: [{ ...newer, brings_back: null }] });
    await says('recently_forgotten', { result: 'recently_forgotten', forgotten: [] });
    assert.equal((await choosing).ok, true);
    assert.deepEqual(offers(), [['n-1:back', 'main', 'Bring the older one back']]);
});
test('something new said in a chat the owner isn’t looking at is unread until they are', async () => {
    const live = await stand(TAXES);
    const unread = () => live.state().chats.filter(chat => chat.unread).map(({ id }) => id);
    // The first event is one the broker still keeps from before.
    live.said('chat-taxes', 'm1');
    assert.deepEqual([live.adapter.chatSession.caughtUp(), unread()], [true, []], 'what was said before the app was open isn’t news');
    live.said('chat-taxes', 'm1');
    live.said('chat-taxes', 'm2', { author: 'user' });
    assert.deepEqual(unread(), [], 'one told again, and the owner’s own from another device');
    live.said('chat-taxes', 'm3');
    live.said('local', 'm4');
    assert.deepEqual(unread(), ['main', 'chat-taxes']);
    assert.deepEqual(await live.adapter.execute({ type: 'chat.read', id: 'chat-taxes' }), { ok: true, message: 'Read.' });
    assert.deepEqual(unread(), ['main']);
    let told = 0;
    live.adapter.subscribe(() => { told++; });
    await live.adapter.execute({ type: 'chat.read', id: 'chat-taxes' });
    assert.equal(told, 0, 'nothing changed');
    // With no other chat there's none to go to, and nothing to mark.
    live.changed();
    await live.list();
    assert.deepEqual(unread(), []);
});
test('a decision made in a side chat is that chat’s', async () => {
    const live = await stand(TAXES);
    const record = (confirmation_id, more = {}) => ({ confirmation_id, summary: 'Remember this?', fields: [], decision: 'approve', decided_at: sampleTime(1), ...more });
    await live.result(live.last('list_decisions'), { result: 'decisions', decisions: [record('a'), record('b', { chat_id: 'chat-taxes' })] });
    assert.deepEqual(live.adapter.taskApprovals.getSnapshot().map(({ chatId }) => chatId).sort(), ['chat-taxes', 'main']);
});
test('a block ends what waits in a side chat there: the site’s own request is declined, one that names it is withdrawn, and nothing waits for the owner any more', async () => {
    const live = await stand(TAXES);
    const ask = (confirmation_id, chat_id, more = {}) => live.event({ kind: 'confirmation', confirmation_id, revision: 1, chat_id, summary: 'Let the agent open a site', expires_at: sampleTime(900), digest: 'd', fields: [], grant_key: null, scopes: ['once', 'task'], ...more });
    const cards = () => Object.fromEntries(live.adapter.taskApprovals.getSnapshot().map(({ id, chatId, status }) => [id, `${chatId}: ${status}`]));
    const asking = () => ['main', 'chat-taxes'].map(chat => live.adapter.usage.isAsking(chat));
    const listings = () => live.transport.sent.filter(frame => frame.action?.op?.op === 'list_blocked').length;
    live.status('working', { chat_id: 'chat-taxes' });
    ask('main-other', 'local');
    ask('site', 'chat-taxes', { grant_key: 'web.visit:https://shop.example' });
    ask('signed-in', 'chat-taxes');
    assert.deepEqual(cards(), { 'main-other': 'main: pending', site: 'chat-taxes: pending', 'signed-in': 'chat-taxes: pending' });
    assert.equal(asking()[1], true);
    const before = listings();
    live.event({ kind: 'confirmation_decided', confirmation_id: 'site', revision: 1, decision: 'deny' });
    assert.equal(asking()[1], true, 'the other still waits');
    live.event({ kind: 'confirmation_closed', confirmation_id: 'signed-in', revision: 1, reason: 'withdrawn' });
    assert.deepEqual(cards(), { 'main-other': 'main: pending', site: 'chat-taxes: denied', 'signed-in': 'chat-taxes: cancelled' });
    assert.equal(asking()[1], false);
    assert.equal(listings(), before + 1, 'what is blocked is read again');
});
const back = async (live) => { live.transport.handlers.closed('Gone.'); live.adapter.chatSession.reconnect(); live.transport.open({ kept_to: 1 }); await flush(); };
test('a chat opened or named here takes nothing from one the app doesn’t know yet', async () => {
    const live = await stand();
    const kept = () => live.state().messages.map(({ id }) => id);
    live.said('chat-taxes', 't1', { author: 'user' });
    await live.result(live.asked('list').at(-1), { result: 'refused', reason: 'unavailable' });
    await live.do({ type: 'chat.create', title: 'Garden' }, frame => live.outcome(frame, { result: 'opened', chat: GARDEN }));
    live.changed();
    await live.list(TAXES, GARDEN);
    assert.deepEqual([titles(live), kept()], [['Main', 'Garden', 'Taxes'], ['t1']]);
    // Another device opens one while this one names another.
    const naming = live.adapter.execute({ type: 'chat.rename', id: 'chat-garden', title: 'Plants' });
    await flush();
    live.said('chat-new', 'n1', { author: 'user' });
    await live.outcome(live.asked('rename').at(-1), { result: 'renamed', chat: { ...GARDEN, title: 'Plants' } });
    await naming;
    live.changed();
    const all = [TAXES, { ...GARDEN, title: 'Plants' }, { chat_id: 'chat-new', title: 'New', opened_at: 1790000200, memory: 'shared' }];
    await live.list(...all);
    assert.deepEqual(kept(), ['t1', 'n1']);
    // Deleted here, only that one goes: another may have been opened just then too.
    const deleting = live.adapter.execute({ type: 'chat.delete', id: 'chat-taxes' });
    await flush();
    live.said('chat-newer', 'n2', { author: 'user' });
    await live.outcome(live.asked('delete').at(-1), { result: 'deleted', chat_id: 'chat-taxes' });
    assert.equal((await deleting).ok, true);
    live.changed();
    await live.list(...all.slice(1), { chat_id: 'chat-newer', title: 'Newer', opened_at: 1790000300, memory: 'shared' });
    assert.deepEqual([kept(), live.port.gone()], [['n1', 'n2'], []]);
});
test('what was said in a chat deleted here is let go of then, not only out of sight', async () => {
    const live = await stand(TAXES);
    live.said('chat-taxes', 't1', { author: 'user' });
    await live.do({ type: 'chat.delete', id: 'chat-taxes' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-taxes' }));
    // Even a list that names it again, as after a backup was restored, brings none of it back.
    live.changed();
    await live.list(TAXES);
    assert.deepEqual([titles(live), live.state().messages.length], [['Main', 'Taxes'], 0]);
});
test('the schedules that answer in a chat are known by the list, and those named are cancelled as it’s deleted (#1494)', async () => {
    const live = await stand(TAXES);
    const when = { every: 'cron', expr: '0 9 * * *', tz: 'UTC' };
    assert.deepEqual([live.port.schedules('chat-taxes'), live.port.schedules('chat-gone')], [null, null], 'they couldn’t be read, or there’s no such chat');
    live.changed();
    await live.list({ ...TAXES, schedules: [{ id: 'sch-1', called: 'Call Ines', when }, { id: 'sch-2', when }] }, { ...GARDEN, schedules: [] });
    const daily = 'Every day at 09:00 (UTC)';
    assert.deepEqual(live.port.schedules('chat-taxes'), [{ id: 'sch-1', called: 'Call Ines', when: daily }, { id: 'sch-2', called: 'Scheduled work (its task isn’t shown: you didn’t write it here)', when: daily }]);
    assert.deepEqual(live.port.schedules('chat-garden'), []);
    const remove = async (id, cancel, answer) => {
        const before = live.last('schedule');
        const doing = live.port.remove(id, cancel);
        await flush();
        const { op } = live.asked('delete').at(-1).action;
        await live.outcome(live.asked('delete').at(-1), answer);
        return { op, did: await doing, isRead: live.last('schedule') !== before };
    };
    const gone = id => ({ result: 'deleted', chat_id: id });
    const did = { ok: true, message: 'Side chat deleted.' };
    assert.deepEqual(await remove('chat-garden', [], gone('chat-garden')), { op: { op: 'delete', chat_id: 'chat-garden' }, did, isRead: false });
    const said = 'That couldn’t be kept, so nothing changed.';
    assert.deepEqual((await remove('chat-taxes', ['sch-1'], { result: 'refused', reason: 'failed', said })).did, { ok: false, message: said });
    assert.deepEqual(titles(live), ['Main', 'Taxes']);
    assert.deepEqual((await remove('chat-taxes', ['sch-1', 'sch-2'], gone('chat-taxes'))).op, { op: 'delete', chat_id: 'chat-taxes', cancel: ['sch-1', 'sch-2'] });
    assert.deepEqual(titles(live), ['Main']);
});
test('a chat that comes back for a schedule is there with what was said in it (#1494)', async () => {
    const live = await stand(TAXES);
    live.said('chat-taxes', 'old', { author: 'user' });
    await live.do({ type: 'chat.delete', id: 'chat-taxes' }, frame => live.outcome(frame, { result: 'deleted', chat_id: 'chat-taxes' }));
    // It says so first, and what's said in it can come before the list does.
    live.changed();
    live.said('chat-new', 'n1', { author: 'system' });
    live.said('chat-new', 'n2');
    await live.list({ ...TAXES, chat_id: 'chat-new' });
    assert.deepEqual([titles(live), live.state().messages.map(({ id }) => id)], [['Main', 'Taxes'], ['n1', 'n2']]);
    assert.deepEqual(live.port.gone(), []);
});
test('a delete whose answer was lost with the connection is the owner’s own', async () => {
    const live = await stand(TAXES, GARDEN);
    const lose = async (id) => { const deleting = live.adapter.execute({ type: 'chat.delete', id }); await flush(); await back(live); return (await deleting).ok; };
    assert.equal(await lose('chat-taxes'), false);
    await live.list(GARDEN);
    assert.deepEqual(live.port.gone(), [{ id: 'chat-taxes', title: 'Taxes', isOwn: true }]);
    // It never got there: when that chat goes later, another device did it.
    assert.equal(await lose('chat-garden'), false);
    await live.list(GARDEN);
    live.changed();
    await live.list();
    assert.deepEqual(live.port.gone(), [{ id: 'chat-garden', title: 'Garden', isOwn: false }]);
});
test('a delete is told by its answer, though the list says it first', async () => {
    const live = await stand(TAXES, GARDEN);
    const first = async (id, ...left) => {
        const deleting = live.adapter.execute({ type: 'chat.delete', id });
        await flush();
        live.changed();
        await live.list(...left);
        assert.deepEqual(live.port.gone(), [], 'its answer is still to come');
        return { deleting, asked: live.asked('delete').at(-1) };
    };
    const one = await first('chat-taxes', GARDEN);
    await live.outcome(one.asked, { result: 'deleted', chat_id: 'chat-taxes' });
    assert.equal((await one.deleting).ok, true);
    assert.deepEqual(live.port.gone(), []);
    // Gone already as it was asked: another device was first.
    const two = await first('chat-garden');
    await live.outcome(two.asked, { result: 'refused', reason: 'unknown', said: 'That chat isn’t there any more.' });
    assert.equal((await two.deleting).ok, false);
    assert.deepEqual(live.port.gone(), [{ id: 'chat-garden', title: 'Garden', isOwn: false }]);
});
test('why a message waits is known again after a reconnect, once the run it waits for is heard of', async () => {
    const live = await stand(TAXES);
    live.said('local', 'm1', { author: 'user' });
    live.status('working');
    live.said('chat-taxes', 'm2', { author: 'user' });
    live.status('working', { chat_id: 'chat-taxes', waits_for: 'local' });
    await back(live);
    await live.list(TAXES);
    const at = () => [live.port.turn('main'), live.port.turn('chat-taxes'), live.port.waitsFor('chat-taxes')];
    assert.deepEqual(at(), ['idle', 'idle', null], 'Hatchling may have started again since');
    live.event({ kind: 'agent_step', tokens: 4 });
    assert.deepEqual(at(), ['working', 'working', 'main']);
    live.status('working', { chat_id: 'chat-taxes' });
    assert.deepEqual(at().slice(1), ['working', null]);
});
test('what went on as the connection ended is known while it’s away, and back again until its run is heard of (#1497)', async () => {
    const live = await stand(TAXES);
    live.said('local', 'm1', { author: 'user' });
    live.status('working');
    live.said('chat-taxes', 'm2', { author: 'user' });
    live.status('working', { chat_id: 'chat-taxes', waits_for: 'local' });
    const again = async (more = {}) => { live.adapter.chatSession.reconnect(); live.transport.open(more); await flush(); };
    const at = () => ['main', 'chat-taxes', 'chat-garden'].map(chatId => live.port.missed(chatId));
    const titles = () => live.adapter.getSnapshot().threads.map(thread => [thread.chatId, thread.statusTitle, thread.state]);
    assert.deepEqual(at(), [null, null, null], 'connected, it’s seen');
    assert.deepEqual(titles(), [['chat-taxes', 'Waiting its turn', 'running'], ['main', 'Working on it', 'running']]);
    live.transport.handlers.closed('Gone.');
    assert.deepEqual(at(), [{ waitedFor: null, at: 'away' }, { waitedFor: 'main', at: 'away' }, null]);
    assert.deepEqual(titles(), [['chat-taxes', 'Not known now', 'interrupted'], ['main', 'Not known now', 'interrupted']], 'the panel at the side doesn’t say what it can’t know');
    await again();
    assert.deepEqual(at(), [{ waitedFor: null, at: 'back' }, { waitedFor: 'main', at: 'back' }, null], 'Hatchling said nothing of its end');
    assert.deepEqual(titles(), [['chat-taxes', 'Not known now', 'interrupted'], ['main', 'Not known now', 'interrupted']]);
    // Gone a second time, before anything was heard.
    live.transport.handlers.closed('Gone.');
    assert.deepEqual(at()[0], { waitedFor: null, at: 'away' });
    await again();
    live.event({ kind: 'agent_step', tokens: 4 });
    assert.deepEqual(at(), [null, null, null], 'heard of: it’s shown as any other');
    assert.ok(titles().every(([, title, state]) => title !== 'Not known now' && state === 'running'));
    live.transport.handlers.closed('Gone.');
    await again();
    const stopping = live.port.stop('main');
    const drawn = [], ends = live.adapter.subscribe(() => { drawn.push(at()[0]); });
    await live.result(live.last('stop_run'), { result: 'nothing_to_stop', chat_id: 'local' });
    assert.equal((await stopping).ok, true);
    ends();
    assert.equal(drawn.at(-1), null, 'the page hears that it’s over');
    assert.deepEqual(at(), [null, { waitedFor: null, at: 'back' }, null], 'Hatchling says none is on, so nothing waits for it either');
    assert.deepEqual(titles(), [['chat-taxes', 'Not known now', 'interrupted'], ['main', 'Over', 'interrupted']], 'and what it did last isn’t shown as going on again');
    assert.ok(live.state().threads.find(({ chatId }) => chatId === 'main').endedAt);
    // What it said meanwhile is on its way: the end may be among it.
    live.status('working');
    const seq = live.seq();
    live.transport.handlers.closed('Gone.');
    await again({ kept_to: seq + 2 });
    assert.deepEqual(at()[0], { waitedFor: null, at: 'catching up' });
    live.changed();
    assert.deepEqual(at()[0], { waitedFor: null, at: 'catching up' });
    live.changed();
    assert.deepEqual(at()[0], { waitedFor: null, at: 'back' });
});
test('after a break nothing says who drives a browser, or that subagents work, until the agent is heard of', async () => {
    const live = await stand(TAXES);
    const session = (session_id, chat_id, state = 'running') => live.event({ kind: 'browser_session', session_id, title: 'Find a bag', site: 'shop.example.invalid', step: 'Searching', state, last_confirmed: '', chat_id });
    const at = id => { const { statusTitle, subtitle, state } = live.state().threads.find(thread => thread.id.endsWith(id)); return [statusTitle, subtitle, state]; };
    const all = () => ['web-main', 'web-taxes', 'web-none', 'web-over', 'run-1', 'run-0'].map(at);
    const child = (run_id, body) => live.event({ kind: 'activity', state: 'pending', event: { event_id: `${run_id}:${body.event}`, run_id, ts: sampleTime(5), child_id: `child-of-${run_id}`, parent_run_id: run_id, ...body } });
    const SPAWNED = { event: 'subagent_spawned', task_brief_hash: 'a'.repeat(64), budget_steps: 4, capabilities: [], depth: 1 };
    live.said('local', 'm1', { author: 'user' });
    live.status('working');
    session('web-main', 'local');
    session('web-taxes', 'chat-taxes');
    session('web-none', null);
    session('web-over', 'local', 'completed');
    child('run-0', SPAWNED);
    child('run-0', { event: 'subagent_killed', steps_spent: 1, reason: 'parent_killed' });
    child('run-1', SPAWNED);
    const seen = [
        ['Hatchling is driving', '0 actions logged · hatchling is driving', 'running'],
        ['Hatchling is driving', '0 actions logged · hatchling is driving', 'running'],
        ['Hatchling is driving', '0 actions logged · hatchling is driving', 'running'],
        ['Session ended', '0 actions logged · session ended', 'completed'],
        ['Subagents working', '1 subagent started · 1 still working', 'running'],
        ['Subagents ended', '1 subagent started · all have ended', 'completed'],
    ];
    assert.deepEqual(all(), seen);
    const unheard = ['Not known now', '0 actions logged · not known now', 'interrupted'];
    // Nothing went on in the other chat. What names no chat may be the main one's.
    const subagents = ['Not known now', '1 subagent started · not known now', 'interrupted'];
    const back = [unheard, seen[1], unheard, seen[3], subagents, seen[5]];
    const again = async () => { live.adapter.chatSession.reconnect(); live.transport.open(); await flush(); };
    const run = () => live.state().threads.find(({ id }) => id === 'run-1');
    assert.equal(run().pendingSteps.length, 1);
    live.transport.handlers.closed('Gone.');
    assert.deepEqual(all(), [unheard, unheard, unheard, seen[3], subagents, seen[5]], 'away, no browser is seen, whatever its chat does');
    assert.deepEqual([run().summary, run().pendingSteps], ['Nothing heard of it since the connection was lost.', []], 'nobody paused its step');
    await again();
    assert.deepEqual(all(), back);
    live.event({ kind: 'agent_step', tokens: 4 });
    assert.deepEqual(all(), seen);
    // A session that's heard of itself is known, before its chat's run is.
    const HEARD = {
        session: () => session('web-main', 'local'),
        action: () => live.event({ kind: 'browser_action', session_id: 'web-main', by: 'user', narration: 'x' }),
        handoff: () => live.event({ kind: 'browser_control', session_id: 'web-main', handoff: 'takeover', frame_sequence: 0 }),
    };
    for (const [what, hear] of Object.entries(HEARD)) {
        live.transport.handlers.closed('Gone.');
        await again();
        assert.equal(at('web-main')[0], 'Not known now', what);
        hear();
        assert.deepEqual([at('web-main')[2], at('web-none')[2]], ['running', 'interrupted'], what);
        live.event({ kind: 'agent_step', tokens: 4 });
    }
    // With no chat at work, what's done in the background isn't seen either while the app is away.
    live.status('idle');
    live.transport.handlers.closed('Gone.');
    assert.deepEqual([at('web-none')[0], at('run-1')[0]], ['Not known now', 'Not known now']);
    await again();
    assert.deepEqual([at('web-none')[0], at('run-1')[0]], ['Hatchling is driving', 'Subagents working']);
});
test('what was answered before the connection was lost stays answered', async () => {
    const live = await stand(TAXES);
    live.said('local', 'm1', { author: 'user' });
    live.status('working');
    live.said('local', 'm2', { run: 'run-a' });
    live.ran('run-a');
    live.status('idle');
    live.said('local', 'm3', { author: 'user' });
    live.status('working');
    live.transport.handlers.closed('Gone.');
    assert.deepEqual(live.adapter.getSnapshot().threads.filter(thread => /^m[13]$/u.test(thread.id)).map(thread => [thread.statusTitle, thread.state, thread.endedAt === null]), [['Not known now', 'interrupted', true], ['Answered', 'completed', false]]);
});
test('after a reconnect a chat that worked may still, until it’s heard of', () => {
    const work = new ChatWork();
    work.status('chat-a', 'working', null);
    work.status('chat-b', 'working', 'chat-a');
    work.status(null, 'idle', null);
    work.reopened();
    assert.deepEqual([work.turn('chat-a'), work.waitsFor('chat-b'), work.mayWork('chat-a'), work.mayWork('main')], ['idle', null, true, false]);
    work.step('chat-a');
    assert.deepEqual([work.turn('chat-a'), work.turn('main')], ['working', 'idle'], 'only a run that’s on takes a step');
    assert.deepEqual([work.turn('chat-b'), work.waitsFor('chat-b')], ['working', 'chat-a'], 'the end of a wait would have been said');
    work.status('chat-a', 'idle', null);
    work.step('chat-a');
    assert.equal(work.turn('chat-a'), 'idle', 'a status heard since counts for more than a step');
    work.step(null);
    assert.equal(work.turn('main'), 'working');
    // The connection goes twice before the run is heard of, by its status this time.
    work.reopened();
    work.reopened();
    work.status('chat-a', 'working', null);
    assert.equal(work.waitsFor('chat-b'), 'chat-a');
    // That run is over: whatever runs there next isn't what was waited for.
    work.reopened();
    work.status('chat-a', 'idle', null);
    work.status('chat-a', 'working', null);
    assert.deepEqual([work.turn('chat-b'), work.waitsFor('chat-b')], ['idle', null]);
    // What was said of the chat itself since counts.
    work.status('chat-b', 'working', 'chat-a');
    work.reopened();
    work.status('chat-b', 'working', null);
    work.step('chat-a');
    assert.equal(work.waitsFor('chat-b'), null);
});
