// What the app takes a file that waits for the owner's yes to have come to
// (#1525): each state it can be in, by each thing that can happen. The rule is
// at the top of src/adapters/live/inbox.ts: that the agent was given it, wasn't
// given it, or can't reach it is said only on the broker's own word, and what
// was concluded is kept till the broker's next one.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveClient } from '../../dist/app/adapters/live/client.js';
import { LiveInbox } from '../../dist/app/adapters/live/inbox.js';
import { SAMPLE_WELCOME, sampleEvent } from '../../dist/app/adapters/live/fixtures.js';
const flush = async () => {
    for (let turn = 0; turn < 20; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const ID = 'file-1', LIST_WAIT = 9000;
const FILE = { upload_id: ID, name: 'key.txt', bytes: 3, since: 1790000000 };
let seq = 5000;
/** An app that heard of a file that waits, over a broker that answers only when the test has it. */
async function app(waits = { step: 60000, end: 60000, list: LIST_WAIT }) {
    let handlers, asked = [], timers = [], serial = 0;
    const deliver = frame => handlers.received(JSON.stringify(frame));
    const client = new LiveClient({
        connect: given => { handlers = given; }, close() { },
        wait: (run, ms) => {
            timers.push({ run, ms });
            return () => { timers = timers.filter(timer => timer.run !== run); };
        },
        send: text => {
            const frame = JSON.parse(text);
            if (frame.type === 'action')
                asked.push(frame);
        },
    }, 'test-ui', event => {
        if (event.body.kind === 'file_held')
            inbox.observeHeld(event.body);
        else if (event.body.kind === 'file_in')
            inbox.observe(event.body);
        return undefined;
    });
    const inbox = new LiveInbox(client, () => undefined, () => `request-${++serial}`, waits);
    const one = {
        inbox,
        event: state => deliver(sampleEvent(++seq, 30, { kind: 'file_held', chat_id: 'local', message_id: ID, name: FILE.name, bytes: FILE.bytes, since: FILE.since, state })),
        putIn: () => deliver(sampleEvent(++seq, 30, { kind: 'file_in', chat_id: 'local', message_id: ID, name: FILE.name, placed_as: '0001-key.txt', bytes: 3, holds_secret: true })),
        /** Something the app has no part in, which ends the catching up. */
        news: () => deliver(sampleEvent(++seq, 30, { kind: 'agent_status', state: 'idle', detail: '' })),
        /** Answers what was asked by `action` till now, and not what's asked after. */
        answerOnce: async (action, result) => {
            const frames = asked.filter(frame => frame.action.action === action);
            asked = asked.filter(frame => !frames.includes(frame));
            for (const frame of frames)
                deliver({ type: 'action_result', request_id: frame.request_id, result });
            await flush();
        },
        /** Answers all that was asked by `action`, however often it's asked again. */
        answer: async (action, result) => {
            for (let frames = asked.filter(frame => frame.action.action === action); frames.length > 0; frames = asked.filter(frame => frame.action.action === action)) {
                asked = asked.filter(frame => !frames.includes(frame));
                for (const frame of frames)
                    deliver({ type: 'action_result', request_id: frame.request_id, result });
                await flush();
            }
        },
        list: async (result) => {
            void inbox.refresh();
            await one.answer('list_waiting', result);
        },
        drop: async () => {
            asked = [];
            handlers.closed('The network went away.');
            await flush();
        },
        open: (missed = 0) => {
            client.connect();
            handlers.opened();
            deliver({ ...SAMPLE_WELCOME, ...(missed === 0 ? {} : { kept_to: seq + missed }) });
        },
        waited: () => timers.filter(timer => timer.ms === LIST_WAIT).forEach(timer => timer.run()),
    };
    one.open();
    return one;
}
const listed = files => ({ result: 'waiting_files', files });
const refused = refusal => ({ result: 'file_in_refused', reason: { refusal } });
const done = give => ({ result: 'file_answered', upload_id: ID, give });
/** Another file is put in, whose name in the inbox is known. */
const deliverOther = one => one.inbox.observe({ kind: 'file_in', chat_id: 'local', message_id: 'file-8', name: 'other.txt', placed_as: '0001-other.txt', bytes: 3, holds_secret: false });
/** Has the owner answer, and the broker say `result` to it, or nothing. */
const answered = async (one, give, result = undefined) => {
    void one.inbox.answer(ID, give);
    await flush();
    if (result !== undefined)
        await one.answer('answer_file', result);
};
/** How each state comes about. */
const STATES = {
    'it waits': () => undefined,
    'a yes on its way': one => answered(one, true),
    'a no on its way': one => answered(one, false),
    'a yes done, its event to come': one => answered(one, true, done(true)),
    'a yes, and nobody knows': one => answered(one, true, refused('unknown')),
    'a no, and nobody knows': one => answered(one, false, refused('unknown')),
    'given, by the answer': async (one) => {
        await answered(one, true, done(true));
        await one.list(listed([]));
    },
    'in, by its event': one => one.putIn(),
    'let go of': one => one.event('let_go'),
    'not confirmed': one => one.event('unconfirmed'),
    'over': one => one.list(listed([])),
};
const again = async (one, missed = 0) => {
    await one.drop();
    one.open(missed);
    await flush();
};
/** What each thing makes of each of those, in their order. A dash: it can't happen then. */
const SAME = ['waits', 'yes…', 'no…', 'yes…', 'unsure', 'unsure', 'given', 'in', 'let_go', 'unconfirmed', 'over'];
const LOST = ['waits', 'unsure', 'unsure', 'given', 'unsure', 'unsure', 'given', 'in', 'let_go', 'unconfirmed', 'over'];
const all = state => SAME.map(was => was === 'in' ? 'in' : state);
const only = (yes, no = yes) => SAME.map((_, at) => at === 1 ? yes : at === 2 ? no : '-');
const THINGS = [
    ['nothing', () => undefined, SAME],
    ['the answer: done', (one, give) => one.answer('answer_file', done(give)), only('yes…', 'let_go')],
    ['the answer: the inbox is full', one => one.answer('answer_file', { result: 'file_in_refused', reason: { refusal: 'refused', said: 'the inbox is full' } }), only('waits')],
    ['the answer: none waits by that id', one => one.answer('answer_file', refused('unknown_upload')), only('over')],
    ['the answer: nobody knows', one => one.answer('answer_file', refused('unknown')), only('unsure')],
    ['its event: it waits', one => one.event('waits'), SAME.map(was => ['unsure', 'unconfirmed', 'over'].includes(was) ? 'waits' : was)],
    ['its event: let go of', one => one.event('let_go'), all('let_go')],
    ['its event: not confirmed', one => one.event('unconfirmed'), all('unconfirmed')],
    ['its event: it’s in', one => one.putIn(), SAME.map(() => 'in')],
    // Listed still as it's given or deleted, one it was said to be stays so.
    ['a list with it', one => one.list(listed([FILE])), ['waits', 'yes…', 'no…', 'given', 'waits', 'waits', 'given', 'in', 'let_go', 'waits', 'waits']],
    ['connected again, a list with it', async (one) => {
            await again(one);
            await one.list(listed([FILE]));
        }, SAME.map(() => 'waits')],
    ['a list without it', one => one.list(listed([])), ['over', 'yes…', 'no…', 'given', 'unconfirmed', 'over', 'given', 'in', 'let_go', 'unconfirmed', 'over']],
    ['a list that can’t be read', one => one.list(refused('no_room')), SAME],
    ['a list that’s refused', one => one.list({ result: 'refused', reason: 'unavailable' }), SAME],
    ['the connection lost', one => one.drop(), LOST],
    ['connected again', one => again(one), LOST],
    ['connected again, and no list', async (one) => {
            await again(one);
            await one.list(refused('no_room'));
        }, LOST],
    ['a restart, which tells it again', async (one) => {
            await again(one, 1);
            one.event('waits');
            await flush();
        }, LOST],
    ['connected again, a list without it before what was missed', async (one) => {
            await again(one, 1);
            await one.list(listed([]));
        }, LOST, 'its word may still come'],
    ['and then what was missed, which isn’t of it', async (one) => {
            await again(one, 1);
            await one.list(listed([]));
            one.news();
        }, ['over', 'unconfirmed', 'over', 'given', 'unconfirmed', 'over', 'given', 'in', 'let_go', 'unconfirmed', 'over']],
    ['or it’s waited for no more', async (one) => {
            await again(one, 1);
            await one.list(listed([]));
            one.waited();
        }, ['over', 'unconfirmed', 'over', 'given', 'unconfirmed', 'over', 'given', 'in', 'let_go', 'unconfirmed', 'over']],
];
/** What the app takes the file to have come to: `yes…` and `no…` while that answer is on its way. */
function state({ inbox }) {
    const held = inbox.held(ID);
    // It's offered to be answered where it waits, and no answer is on its way: nowhere else.
    assert.deepEqual(inbox.waiting().map(file => file.id).filter(id => id === ID), held?.state === 'waits' ? [ID] : []);
    if (held === undefined)
        return inbox.given(ID) === undefined ? 'unknown' : 'in';
    assert.ok(held.answering === null || held.state === 'waits');
    return held.answering === null ? held.state : held.answering ? 'yes…' : 'no…';
}
test('each state by each thing that can happen: only the broker’s word says what became of a file, and it’s kept', async () => {
    for (const [thing, happens, ends, isPending] of THINGS)
        for (const [at, [name, come]] of Object.entries(STATES).entries()) {
            const end = ends[at];
            if (end === '-')
                continue;
            const one = await app();
            one.event('waits');
            await one.list(listed([FILE]));
            await come(one);
            assert.equal(state(one), SAME[at], name);
            await happens(one, at !== 2);
            await flush();
            assert.equal(state(one), end, `${name}; then ${thing}`);
            // Kept: neither a loss nor a list that can't be read makes another of it.
            await one.drop();
            if (end.endsWith('…') || isPending !== undefined)
                continue;
            assert.equal(state(one), end, `${name}; then ${thing}; then a loss`);
            one.open();
            await one.list(refused('no_room'));
            assert.equal(state(one), end, `${name}; then ${thing}; then no list`);
        }
});
test('an answer that takes too long is one nobody knows of, till the broker says: by that answer, a list or its event', async () => {
    for (const [says, end] of [
        [one => one.answer('answer_file', done(true)), 'given'],
        [one => one.answer('answer_file', refused('busy')), 'waits'],
        [one => one.answer('answer_file', refused('unknown')), 'unsure'],
        [one => one.list(listed([FILE])), 'waits'],
        [one => one.list(listed([])), 'unconfirmed'],
        [one => one.putIn(), 'in'],
        [one => one.drop(), 'unsure'],
    ]) {
        const one = await app({ step: 5, end: 5, list: LIST_WAIT });
        one.event('waits');
        await one.list(listed([FILE]));
        assert.equal((await one.inbox.answer(ID, true)).message.slice(0, 13), 'Not confirmed');
        assert.equal(state(one), 'unsure');
        assert.deepEqual(await one.inbox.answer(ID, true), { ok: false, message: 'Hatchling hasn’t said yet what came of your answer.' });
        await says(one);
        await flush();
        assert.equal(state(one), end);
    }
});
test('what settled a file isn’t undone by an earlier answer that comes after it', async () => {
    // The list has it wait again, and the owner says no this time: the first answer, a yes, then turns out refused.
    const one = await app({ step: 900, end: 5, list: LIST_WAIT });
    one.event('waits');
    await one.list(listed([FILE]));
    await one.inbox.answer(ID, true);
    await one.list(listed([FILE]));
    void one.inbox.answer(ID, false);
    assert.equal(state(one), 'no…');
    one.event('let_go');
    await one.drop();
    assert.equal(state(one), 'let_go', 'lost answers say nothing of it');
    const two = await app({ step: 900, end: 5, list: LIST_WAIT });
    two.event('waits');
    await two.list(listed([FILE]));
    await two.inbox.answer(ID, true);
    two.event('unconfirmed');
    await two.answer('answer_file', refused('busy'));
    assert.equal(state(two), 'unconfirmed');
});
test('after a reload it’s what the broker tells: an old word that it waits asks for nothing till the list, or all that was missed, is in', async () => {
    const reloaded = async (tells) => {
        const one = await app();
        await one.drop();
        one.open(tells.length + 1);
        for (const tell of tells)
            tell(one);
        await flush();
        return one;
    };
    const waits = one => one.event('waits');
    for (const [tells, before, then, end] of [
        [[waits], 'unsure', one => one.list(listed([FILE])), 'waits'],
        [[waits], 'unsure', one => { one.news(); return one.list(listed([])); }, 'over'],
        [[waits], 'unsure', one => { one.news(); return one.list(refused('no_room')); }, 'waits'],
        [[waits], 'unsure', one => one.list(refused('no_room')), 'unsure'],
        [[waits], 'unsure', one => { one.news(); }, 'unsure'],
        [[waits], 'unsure', async (one) => { one.news(); await one.list(refused('no_room')); await one.list(listed([])); }, 'over'],
        [[waits, one => one.event('unconfirmed')], 'unconfirmed', one => one.list(listed([])), 'unconfirmed'],
        [[waits, one => one.event('let_go')], 'let_go', one => one.list(refused('no_room')), 'let_go'],
        [[waits, one => one.putIn()], 'in', one => one.list(listed([])), 'in'],
        [[], 'unknown', one => one.list(listed([FILE])), 'waits'],
    ]) {
        const one = await reloaded(tells);
        assert.equal(state(one), before);
        await then(one);
        await flush();
        assert.equal(state(one), end, `${tells.length} told, ${end}`);
    }
});
test('an answer that never went, as the app wasn’t connected, leaves the file waiting', async () => {
    const other = { ...FILE, upload_id: 'file-2' };
    const one = await app();
    one.event('waits');
    await one.list(listed([FILE, other]));
    // The second waits its turn behind the first, which the connection takes with it.
    const [first, second] = [one.inbox.answer(ID, true), one.inbox.answer('file-2', true)];
    await flush();
    await one.drop();
    const still = { ok: false, message: 'Not connected. The file still waits for your answer, and the agent can’t reach it.' };
    assert.equal((await first).message.slice(0, 13), 'Not confirmed');
    assert.deepEqual(await second, still);
    assert.deepEqual([state(one), one.inbox.held('file-2').state, one.inbox.held('file-2').answered], ['unsure', 'waits', null]);
    assert.deepEqual([await one.inbox.answer('file-2', false), one.inbox.held('file-2').state], [still, 'waits']);
});
test('a file that was in and waits again, by the list, is told of and answered for as any that waits', async () => {
    const one = await app();
    one.event('waits');
    await one.list(listed([FILE]));
    one.putIn();
    assert.deepEqual([one.inbox.given(ID).hasYes, one.inbox.untold('main')], [true, [ID]]);
    await again(one);
    await one.list(listed([FILE]));
    assert.deepEqual([state(one), one.inbox.given(ID), one.inbox.untold('main')], ['waits', undefined, []]);
    await answered(one, true, done(true));
    one.putIn();
    assert.deepEqual([state(one), one.inbox.given(ID).hasYes, one.inbox.untold('main')], ['in', true, [ID]]);
    // Put in from another window this time, with no answer sent from here: news again.
    await again(one);
    await one.list(listed([FILE]));
    one.putIn();
    assert.deepEqual([state(one), one.inbox.untold('main')], ['in', [ID]]);
});
test('a file put in from another window stays in, though the list has it still as it’s being given', async () => {
    const one = await app();
    one.event('waits');
    await one.list(listed([FILE]));
    one.putIn();
    await one.list(listed([FILE]));
    assert.deepEqual([state(one), one.inbox.waiting(), one.inbox.given(ID).hasYes, one.inbox.untold('main')], ['in', [], true, [ID]]);
    await one.list(listed([]));
    assert.deepEqual([state(one), one.inbox.untold('main')], ['in', [ID]]);
});
test('told again after a restart, how a file ended is no new word: the list that has it since is', async () => {
    for (const [tells, end] of [[one => one.putIn(), 'in'], [one => one.event('let_go'), 'let_go']]) {
        const one = await app();
        one.event('waits');
        tells(one);
        await again(one, 1);
        tells(one);
        assert.equal(state(one), end);
        await one.list(listed([FILE]));
        assert.equal(state(one), 'waits');
    }
});
test('one put in by the answer alone is untold of till a message starts a run, and waits as any where a later list has it', async () => {
    const one = await app();
    one.event('waits');
    await answered(one, true, done(true));
    await one.list(listed([]));
    assert.deepEqual([state(one), one.inbox.untold('main')], ['given', [ID]]);
    one.inbox.told('local', true);
    assert.deepEqual(one.inbox.untold('main'), [ID], 'one that joins a run tells it of no file');
    one.inbox.told('local', false);
    assert.deepEqual(one.inbox.untold('main'), []);
    const two = await app();
    two.event('waits');
    await answered(two, true, done(true));
    await two.list(listed([]));
    await again(two);
    await two.list(listed([FILE]));
    assert.deepEqual([state(two), two.inbox.untold('main')], ['waits', []]);
    // A no, or a file whose own event came first, adds nothing.
    const no = await app();
    no.event('waits');
    await answered(no, false, done(false));
    assert.deepEqual([state(no), no.inbox.untold('main')], ['let_go', []]);
});
test('of one put in by the answer alone, whether the inbox still has it is by its size: no other file’s, and once it’s gone it stays so', async () => {
    const inbox = files => ({ result: 'inbox', files });
    const there = { name: '0009-key.txt', bytes: 3 };
    for (const [files, removed] of [[[there], false], [[], true], [[{ ...there, bytes: 4 }], true], [[{ name: '0001-other.txt', bytes: 3 }], true]]) {
        const one = await app();
        one.event('waits');
        deliverOther(one);
        void one.inbox.refresh();
        await one.answer('list_inbox', inbox([]));
        assert.equal(one.inbox.held(ID).removed, false, 'it isn’t there while it waits');
        void one.inbox.answer(ID, true);
        await flush();
        // One asked for before the answer says nothing of it.
        void one.inbox.refresh();
        await one.answerOnce('answer_file', done(true));
        await one.answerOnce('list_inbox', inbox([]));
        assert.equal(one.inbox.held(ID).removed, false);
        await one.answer('list_inbox', inbox(files));
        await one.list(listed([]));
        assert.deepEqual([state(one), one.inbox.held(ID).removed], ['given', removed]);
        void one.inbox.refresh();
        await one.answer('list_inbox', inbox([]));
        void one.inbox.refresh();
        await one.answer('list_inbox', inbox([there]));
        assert.equal(one.inbox.held(ID).removed, true);
        await again(one);
        await one.list(listed([FILE]));
        assert.deepEqual([state(one), one.inbox.held(ID).removed], ['waits', false]);
    }
});
test('a list asked for before the last word on a file says nothing against it', async () => {
    for (const [comes, end] of [[one => one.putIn(), 'in'], [one => one.event('let_go'), 'let_go'], [one => one.event('unconfirmed'), 'unconfirmed']]) {
        const one = await app();
        one.event('waits');
        await one.list(listed([FILE]));
        void one.inbox.refresh();
        comes(one);
        await one.answerOnce('list_waiting', listed([FILE]));
        assert.equal(state(one), end);
    }
});
test('which files wait and what’s in the inbox are read by themselves: one that can’t be keeps nobody from the other', async () => {
    const one = await app();
    await one.answer('list_inbox', refused('no_room'));
    await one.list({ result: 'waiting_files', files: [FILE], unread: 1 });
    assert.deepEqual([one.inbox.current().kind, one.inbox.waiting().length, one.inbox.waitingUnread(), one.inbox.waitingFailed()], ['failed', 1, 1, false]);
    // The other way round, what was last listed stands, and it's said that it couldn't be read.
    await one.list(refused('no_room'));
    void one.inbox.refresh();
    await one.answer('list_inbox', { result: 'inbox', files: [{ name: '0001-a.txt', bytes: 1 }] });
    assert.deepEqual([one.inbox.current().kind, one.inbox.waiting().length, one.inbox.waitingUnread(), one.inbox.waitingFailed()], ['read', 1, 1, true]);
    await one.drop();
    one.open();
    assert.equal(one.inbox.waitingFailed(), false, 'not known of this connection yet');
});
test('a file taken out of the inbox stays taken out, though a later list can’t be read', async () => {
    const one = await app();
    one.putIn();
    void one.inbox.refresh();
    await one.answer('list_inbox', { result: 'inbox', files: [] });
    assert.equal(one.inbox.given(ID).removed, true);
    void one.inbox.refresh();
    await one.answer('list_inbox', refused('no_room'));
    assert.equal(one.inbox.given(ID).removed, true);
});
