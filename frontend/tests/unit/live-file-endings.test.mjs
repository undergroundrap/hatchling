// How a file that waited for the owner's yes ended (#1525), as the owner reads
// it: in Activity by whose word, in the chat again after a backup brought it
// back, and what a no that isn't whole yet, or a file that can't be kept to
// wait, comes to.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { SAMPLE_WELCOME, sampleEvent } from '../../dist/app/adapters/live/fixtures.js';
const flush = async () => {
    for (let turn = 0; turn < 40; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const ID = 'file-1';
const FILE = { upload_id: ID, name: 'key.txt', bytes: 3, since: 1790000000 };
let seq = 7000;
/** A live app whose broker's list has `waiting`, and which answers any other action as `answers` says. */
function app(answers = {}) {
    let handlers;
    const one = { waiting: [] };
    const deliver = frame => handlers.received(JSON.stringify(frame));
    const adapter = new LiveAdapter({
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
        send: text => {
            const frame = JSON.parse(text);
            if (frame.type !== 'action')
                return;
            const { action } = frame.action;
            const result = action === 'list_waiting' ? { result: 'waiting_files', files: one.waiting }
                : action === 'list_inbox' ? { result: 'inbox', files: [{ name: '0001-key.txt', bytes: 3 }] }
                    : answers[action] ?? { result: 'refused', reason: 'unavailable' };
            queueMicrotask(() => deliver({ type: 'action_result', request_id: frame.request_id, result }));
        },
    }, 'test-ui');
    const tell = body => deliver(sampleEvent(++seq, 30, body));
    const open = () => {
        handlers.opened();
        deliver(SAMPLE_WELCOME);
    };
    open();
    return Object.assign(one, {
        adapter, tell,
        held: state => tell({ kind: 'file_held', chat_id: 'local', message_id: ID, name: FILE.name, bytes: 3, since: FILE.since, state }),
        putIn: () => tell({ kind: 'file_in', chat_id: 'local', message_id: ID, name: FILE.name, placed_as: '0001-key.txt', bytes: 3, holds_secret: true }),
        again: () => {
            handlers.closed('The network went away.');
            void adapter.chatSession.reconnect();
            open();
        },
        words: () => adapter.getSnapshot().messages.map(message => message.text),
        ended: (id, ended, answered, name) => tell({ kind: 'activity', state: 'success', event: { event: 'file_in', event_id: `file-${id}:settled`, run_id: 'api', ts: '2026-12-27T10:00:00Z', bytes: 3, ended, ...(answered === undefined ? {} : { answered }), upload_id: `file-${id}`, ...(name === undefined ? {} : { name }) } }),
    });
}
test('Activity says by whose word a file that waited was given or wasn’t', () => {
    const one = app();
    one.ended(1, 'placed', 'yes', '0001-key.txt');
    one.ended(2, 'abandoned', 'no');
    one.ended(3, 'abandoned', 'nobody');
    one.ended(4, 'unknown', 'yes');
    // One that never waited reads as before.
    one.ended(5, 'placed', undefined, '0002-notes.txt');
    one.ended(6, 'abandoned');
    const [files] = one.adapter.getSnapshot().threads;
    assert.deepEqual(files.lanes[0].rows.map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon, row.report]), [
        ['A file was given, by your yes', '0001-key.txt, 3 bytes', 'success', false, 'file', '0001-key.txt, 3 bytes. It waited for you outside the agent’s inbox. The agent can read it there now, and can change none of it. The agent reads it at /workspace/inbox/0001-key.txt.'],
        ['A file wasn’t given, by your no', 'A file of 3 bytes', 'success', false, 'file', 'A file of 3 bytes. It wasn’t put in the agent’s inbox, and Hatchling’s copy is deleted.'],
        ['A file wasn’t given: nobody answered', 'A file of 3 bytes', 'interrupted', false, 'warning', 'A file of 3 bytes. It waited for your yes for at least seven days. It wasn’t put in the agent’s inbox, and Hatchling’s copy is deleted.'],
        ['Not known whether a file was given', 'A file of 3 bytes', 'interrupted', false, 'warning', 'A file of 3 bytes. You said yes, and Hatchling didn’t hear whether the inbox took it. It isn’t put there a second time. The inbox’s list says whether it is there.'],
        ['Put a file in the agent’s inbox', '0002-notes.txt, 3 bytes', 'success', false, 'file', '0002-notes.txt, 3 bytes. The agent can read it there, and can change none of it. The agent reads it at /workspace/inbox/0002-notes.txt.'],
        ['A file was let go before it was whole', 'A file of 3 bytes', 'interrupted', false, 'warning', 'A file of 3 bytes. It stopped part way: a part came out of order, its connection closed, or it waited too long. Nothing was put.'],
    ]);
    assert.equal(files.summary, '6 files sent to the agent: 2 put in its inbox, 4 not.');
});
test('a file given before a backup was put back is said to wait again in the chat, once the list has it', async () => {
    const WAITS = 'You gave Hatchling a file, and it asked for your yes before the agent gets it.';
    const GIVEN = 'You gave Hatchling a file. It was put in its inbox as 0001-key.txt, 3 bytes.';
    const one = app();
    one.held('waits');
    one.putIn();
    await flush();
    assert.deepEqual(one.words(), [GIVEN]);
    // Told again, with a list that doesn't have it: it's in, and stays said to be.
    one.again();
    one.held('waits');
    await flush();
    assert.deepEqual([one.words(), one.adapter.inbox.waiting()], [[GIVEN], []]);
    // Another word on it isn't said of one that's in, not even once the list has it.
    one.held('unconfirmed');
    one.waiting = [FILE];
    one.again();
    await flush();
    assert.deepEqual(one.words(), [WAITS]);
    // Hatchling started again from the backup: it tells of it, and the list has it.
    one.again();
    one.held('waits');
    await flush();
    assert.deepEqual([one.words(), one.adapter.inbox.waiting().map(file => file.id)], [[WAITS], [ID]]);
    // What comes of it then is said in its place, and an unsettled end told of one that's in changes nothing.
    one.waiting = [];
    one.putIn();
    one.held('unconfirmed');
    await flush();
    assert.deepEqual(one.words(), [GIVEN]);
});
test('a no whose copy isn’t deleted yet says so, and that the file waits is said only if the list has it', async () => {
    const said = 'your no is written down, so the agent never gets it, but Hatchling couldn’t delete its copy';
    const one = app({ answer_file: { result: 'file_in_refused', reason: { refusal: 'refused', said } } });
    one.waiting = [FILE];
    one.held('waits');
    await flush();
    const no = one.adapter.inbox.answer(ID, false);
    one.waiting = [];
    assert.deepEqual(await no, { ok: false, message: 'Your no is written down, so the agent never gets it, but Hatchling couldn’t delete its copy.' });
    await flush();
    assert.deepEqual([one.adapter.inbox.waiting(), one.adapter.inbox.held(ID).state], [[], 'over'], 'nothing says it’s deleted, or that it waits');
    one.held('let_go');
    assert.equal(one.adapter.inbox.held(ID).state, 'let_go');
    // One the list still has waits on.
    const two = app({ answer_file: { result: 'file_in_refused', reason: { refusal: 'refused', said: 'it can’t be read' } } });
    two.waiting = [FILE];
    two.held('waits');
    await flush();
    assert.deepEqual(await two.adapter.inbox.answer(ID, false), { ok: false, message: 'It can’t be read.' });
    await flush();
    assert.equal(two.adapter.inbox.held(ID).state, 'waits');
});
test('a file that can’t be kept to wait is refused with why, and can be sent again', async () => {
    const said = 'it, or its name, holds a secret you saved, or couldn’t be checked for one, so it has to wait for your yes, and Hatchling has nowhere to keep it until then: the Library is off';
    const one = app({
        begin_file_in: { result: 'file_in_begun', upload_id: ID, part_bytes: 4 },
        file_in_part: { result: 'file_in_part_taken', upload_id: ID, seq: 0 },
        end_file_in: { result: 'file_in_refused', reason: { refusal: 'refused', said } },
    });
    one.adapter.inbox.give('main', new File(['abc'], FILE.name));
    await flush();
    const [send] = one.adapter.inbox.sends('main');
    assert.deepEqual([send.state, send.detail, send.retry], ['refused', `It wasn’t taken: ${said}. Nothing was put.`, true]);
    assert.deepEqual([one.words(), one.adapter.inbox.waiting()], [[], []]);
});
