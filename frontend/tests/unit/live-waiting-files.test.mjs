// A file the owner gave that holds a secret, or couldn't be checked for one,
// waits for their yes outside the agent's inbox (#1525): over a fake
// transport, how the app hears that one waits, what a yes and a no each come
// to, and what the broker's list says of those it knew.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveAdapter } from '../../dist/app/adapters/live/adapter.js';
import { LiveClient } from '../../dist/app/adapters/live/client.js';
import { LiveInbox } from '../../dist/app/adapters/live/inbox.js';
import { SAMPLE_WELCOME, sampleEvent } from '../../dist/app/adapters/live/fixtures.js';
const flush = async () => {
    for (let turn = 0; turn < 60; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
let seq = 900;
const ID = 'file-1';
const NAME = 'key.txt';
/** What the broker says of a file that waits. */
const waiter = (upload_id = ID, name = NAME) => ({ upload_id, name, bytes: 3, since: 1790000000 });
/** An answer of another kind. */
const OTHER = { result: 'file_in_begun', upload_id: 'file-1', part_bytes: 4 };
const refused = reason => ({ result: 'file_in_refused', reason });
/** A live app over a broker that holds every file it's given till the owner answers: `answers` replaces what it says to an action, and `null` has it say nothing. */
function app(answers = {}, waits = undefined) {
    const store = [], inbox = [], sent = [], held = [];
    let handlers, uploads = 0, upload;
    const deliver = frame => handlers.received(JSON.stringify(frame));
    const tell = body => deliver(sampleEvent(++seq, 30, body));
    const event = (file, state) => tell({ kind: 'file_held', chat_id: 'local', message_id: file.upload_id, name: file.name, bytes: file.bytes, since: file.since, state });
    const putIn = file => {
        inbox.push(`0001-${file.name}`);
        tell({ kind: 'file_in', chat_id: 'local', message_id: file.upload_id, name: file.name, placed_as: `0001-${file.name}`, bytes: file.bytes, holds_secret: true });
    };
    const settle = action => {
        const at = store.findIndex(file => file.upload_id === action.upload_id);
        if (at === -1)
            return refused({ refusal: 'unknown_upload' });
        const [file] = store.splice(at, 1);
        if (action.give)
            putIn(file);
        else
            event(file, 'let_go');
        return { result: 'file_answered', upload_id: action.upload_id, give: action.give };
    };
    const answer = action => {
        const other = answers[action.action]?.(action, settle);
        if (other !== undefined)
            return other;
        switch (action.action) {
            case 'begin_file_in':
                upload = waiter(`file-${++uploads}`, action.name);
                return { result: 'file_in_begun', upload_id: upload.upload_id, part_bytes: 4 };
            case 'file_in_part':
                return { result: 'file_in_part_taken', upload_id: action.upload_id, seq: action.seq };
            case 'end_file_in':
                store.push(upload);
                event(upload, 'waits');
                return { result: 'file_in_waits', file: upload };
            case 'answer_file':
                return settle(action);
            case 'list_inbox':
                return { result: 'inbox', files: inbox.map(name => ({ name, bytes: 3 })) };
            case 'list_waiting':
                return { result: 'waiting_files', files: store };
            default:
                return { result: 'refused', reason: 'unavailable' };
        }
    };
    const reply = (frame, result) => deliver({ type: 'action_result', request_id: frame.request_id, result });
    const transport = {
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
        send: text => {
            const frame = JSON.parse(text);
            if (frame.type !== 'action')
                return;
            sent.push(frame.action);
            queueMicrotask(() => {
                const result = answer(frame.action);
                if (result === null)
                    held.push(frame);
                else
                    reply(frame, result);
            });
        },
    };
    const open = (kept_to = undefined) => {
        handlers.opened();
        deliver({ ...SAMPLE_WELCOME, ...(kept_to === undefined ? {} : { kept_to }) });
    };
    let adapter, port, client;
    if (waits === undefined) {
        adapter = new LiveAdapter(transport, 'test-ui');
        port = adapter.inbox;
    }
    else {
        client = new LiveClient(transport, 'test-ui', () => undefined);
        let serial = 0;
        port = new LiveInbox(client, () => undefined, () => `request-${++serial}`, waits);
        client.connect();
    }
    open();
    return {
        adapter, inbox: port, store, files: inbox, sent, held, event, putIn, settle, reply,
        said: name => sent.filter(action => action.action === name),
        drop: () => handlers.closed('The network went away.'),
        reconnect: kept => { void adapter.chatSession.reconnect(); open(kept); },
        /** What the chat's messages say. */
        words: () => adapter.getSnapshot().messages.map(message => message.text),
        give: async (name = NAME) => {
            const id = port.give('main', new File(['abc'], name));
            await flush();
            return id;
        },
    };
}
const states = inbox => inbox.waiting().map(file => [file.id, file.name, file.answering]);
const WORDS = 'You gave Hatchling a file, and it asked for your yes before the agent gets it.';
test('a file that waits is never shown as given, nor as one that didn’t arrive', async () => {
    const one = app();
    await flush();
    const send = await one.give();
    assert.deepEqual([one.inbox.sends('main'), one.inbox.placed(send), one.inbox.given(ID), one.inbox.untold('main')], [[], ID, undefined, []]);
    assert.deepEqual(one.inbox.held(ID), { id: ID, chatId: 'main', name: NAME, bytes: 3, since: 1790000000, state: 'waits', answering: null, answered: null, removed: false });
    assert.deepEqual([states(one.inbox), one.inbox.waitingUnread()], [[[ID, NAME, null]], 0]);
    assert.deepEqual(one.words(), [WORDS], 'its name isn’t in the app’s own words');
    assert.equal(one.inbox.held('file-2'), undefined);
});
test('an end that wasn’t answered is settled by the word that the file waits, or by the list', async () => {
    for (const [by, say] of [['event', one => { one.store.push(waiter()); one.event(waiter(), 'waits'); }], ['list', one => { one.store.push(waiter()); return one.inbox.refresh(); }]]) {
        const one = app({ end_file_in: () => (OTHER) });
        const send = await one.give();
        assert.deepEqual([one.inbox.sends('main').map(each => each.state), one.inbox.waiting()], [['unknown'], []], by);
        await say(one);
        await flush();
        assert.deepEqual([one.inbox.sends('main'), one.inbox.placed(send), states(one.inbox)], [[], ID, [[ID, NAME, null]]], by);
    }
});
test('the answer for another file settles no send, and says nothing waits', async () => {
    const one = app({ end_file_in: () => ({ result: 'file_in_waits', file: waiter('file-9') }) });
    await one.give();
    assert.deepEqual([one.inbox.sends('main').map(each => each.state), one.inbox.held(ID), one.inbox.held('file-9')], [['unknown'], undefined, undefined]);
});
test('one said not to be kept that the list has all the same waits: the list is what holds', async () => {
    const one = app({ end_file_in: () => { one.store.push(waiter()); return refused({ refusal: 'refused', said: 'the disk is full' }); } });
    const send = await one.give();
    assert.deepEqual([one.inbox.sends('main'), one.inbox.placed(send), states(one.inbox)], [[], ID, [[ID, NAME, null]]]);
    // One it doesn't have was refused, and can be tried again.
    const other = app({ end_file_in: () => refused({ refusal: 'refused', said: 'the disk is full' }) });
    await other.give();
    assert.deepEqual([other.inbox.sends('main').map(each => [each.state, each.retry]), other.inbox.waiting()], [[['refused', true]], []]);
});
test('a yes puts the file in: it’s the agent’s from then, is asked about no more, and nothing warns of it again', async () => {
    const one = app();
    await one.give();
    const said = one.inbox.answer(ID, true);
    assert.deepEqual(states(one.inbox), [[ID, NAME, true]], 'the answer is on its way');
    assert.deepEqual(await one.inbox.answer(ID, false), { ok: false, message: 'Your answer is on its way already.' });
    assert.deepEqual(await said, { ok: true, message: 'It’s in the agent’s inbox now.' });
    await flush();
    assert.deepEqual(one.said('answer_file'), [{ action: 'answer_file', upload_id: ID, give: true }]);
    assert.deepEqual([one.inbox.waiting(), one.inbox.held(ID), one.inbox.untold('main')], [[], undefined, [ID]]);
    assert.deepEqual(one.inbox.given(ID), { name: NAME, placedAs: '0001-key.txt', bytes: 3, holdsSecret: true, hasYes: true, removed: false });
    assert.deepEqual(one.words(), ['You gave Hatchling a file. It was put in its inbox as 0001-key.txt, 3 bytes.'], 'in the place of the one before');
    // Told again from its start, as after a restart, the chat doesn't say of one that's in that it was asked about.
    one.event(waiter(), 'waits');
    assert.deepEqual(one.words(), ['You gave Hatchling a file. It was put in its inbox as 0001-key.txt, 3 bytes.']);
    // The next run is told of it, with nothing kept back.
    one.adapter.getSnapshot();
    one.putIn(waiter('file-7', 'other.txt'));
    assert.ok(one.words().at(-1).startsWith('This file holds a secret'), 'one that never waited is warned of, as before');
    assert.deepEqual(await one.inbox.answer(ID, true), { ok: false, message: 'That file no longer waits for you.' });
});
test('a no lets go of it, and it never reads as given', async () => {
    const one = app();
    await one.give();
    assert.deepEqual(await one.inbox.answer(ID, false), { ok: true, message: 'The agent wasn’t given it. Hatchling’s copy is deleted.' });
    await flush();
    assert.deepEqual([one.said('answer_file').at(-1).give, one.inbox.waiting(), one.inbox.held(ID).state, one.inbox.held(ID).answering, one.inbox.given(ID)], [false, [], 'let_go', null, undefined]);
    assert.deepEqual(one.words(), ['The agent wasn’t given a file of yours. Hatchling’s copy is deleted.']);
    // The answer alone says it too, where its event is late.
    const late = app({ answer_file: action => ({ result: 'file_answered', upload_id: action.upload_id, give: false }) });
    await late.give();
    await late.inbox.answer(ID, false);
    assert.equal(late.inbox.held(ID).state, 'let_go');
});
test('an answer that isn’t taken says why, and that the file still waits out of the agent’s reach', async () => {
    const still = 'The file still waits for your answer, and the agent can’t reach it.';
    for (const [result, message] of [
        [refused({ refusal: 'refused', said: 'the inbox is full.' }), `The inbox is full. ${still}`],
        [refused({ refusal: 'no_room' }), `The agent’s computer isn’t on, so it can’t take a file. ${still}`],
        [refused({ refusal: 'busy' }), `Another file is being given to Hatchling. Try again when it’s done. ${still}`],
        [refused({ refusal: 'too_large', limit: 3 }), `Hatchling answered with something else. ${still}`],
        [refused({ refusal: 'out_of_step' }), `Hatchling answered with something else. ${still}`],
        [{ result: 'refused', reason: 'not_granted' }, `This connection may not answer for files. ${still}`],
        [{ result: 'refused', reason: 'bad_request' }, `Hatchling answered with something else. ${still}`],
        [{ result: 'refused', reason: 'unavailable' }, `Hatchling couldn’t do that now. ${still}`],
        [{ result: 'refused', reason: 'not_connected' }, `Not connected. ${still}`],
    ]) {
        const one = app({ answer_file: () => result });
        await one.give();
        assert.deepEqual(await one.inbox.answer(ID, true), { ok: false, message });
        await flush();
        assert.deepEqual(states(one.inbox), [[ID, NAME, null]], message);
    }
});
test('where nobody knows what came of an answer, that’s said, and the list says whether it waits', async () => {
    const unheard = 'Not confirmed: Hatchling didn’t say what came of your answer. The Library, under Given to the agent, lists what waits and what the agent has.';
    for (const [result, end, message] of [
        [refused({ refusal: 'unknown' }), 'unconfirmed', unheard],
        [OTHER, 'waits', unheard],
        [{ result: 'file_answered', upload_id: 'file-2', give: true }, 'waits', unheard],
        [{ result: 'file_answered', upload_id: ID, give: false }, 'waits', unheard],
        [refused({ refusal: 'unknown_upload' }), 'over', 'That file no longer waits for you. The Library, under Given to the agent, lists what the agent has.'],
    ]) {
        const one = app({ answer_file: () => {
                if (end !== 'waits')
                    one.store.length = 0;
                return result;
            } });
        await one.give();
        assert.deepEqual(await one.inbox.answer(ID, true), { ok: false, message });
        await flush();
        assert.equal(one.inbox.held(ID).state, end, JSON.stringify(result));
    }
    // Done, by the broker's answer, though the file's own event never came: it's in.
    const taken = app({ answer_file: action => { taken.store.length = 0; return { result: 'file_answered', upload_id: action.upload_id, give: true }; } });
    await taken.give();
    assert.equal((await taken.inbox.answer(ID, true)).ok, true);
    await flush();
    assert.deepEqual([taken.inbox.held(ID).state, taken.inbox.held(ID).answering, taken.inbox.waiting()], ['given', null, []]);
    taken.putIn(waiter());
    assert.deepEqual([taken.inbox.held(ID), taken.inbox.given(ID).placedAs], [undefined, '0001-key.txt'], 'its own word holds, whenever it comes');
});
test('a yes the connection took with it is no yes that’s known: the file waits, or it’s in', async () => {
    for (const wasPut of [false, true]) {
        const one = app({ answer_file: () => null });
        await one.give();
        const said = one.inbox.answer(ID, true);
        await flush();
        one.drop();
        assert.equal((await said).message.slice(0, 13), 'Not confirmed');
        // It may be in: nobody says the agent can't reach it, and nothing is asked, till the broker says.
        assert.deepEqual([states(one.inbox), one.inbox.held(ID).state, one.inbox.held(ID).answered], [[], 'unsure', true]);
        assert.deepEqual(await one.inbox.answer(ID, true), { ok: false, message: 'Hatchling hasn’t said yet what came of your answer.' });
        if (wasPut)
            one.store.length = 0;
        // What was missed is still to come: till it's in, a list without it ends nothing.
        one.reconnect(wasPut ? seq + 1 : undefined);
        await flush();
        assert.equal(one.inbox.held(ID).state, wasPut ? 'unsure' : 'waits', 'the list has it: it’s asked again');
        if (wasPut)
            one.putIn(waiter());
        assert.deepEqual([one.inbox.waiting().length, one.inbox.given(ID)?.placedAs], wasPut ? [0, '0001-key.txt'] : [1, undefined]);
    }
});
test('a yes that was done holds though the list still has the file: only one of a later connection has it asked for again', async () => {
    const one = app({ answer_file: ({ upload_id, give }) => ({ result: 'file_answered', upload_id, give }) });
    await one.give();
    assert.equal((await one.inbox.answer(ID, true)).ok, true);
    await flush();
    assert.deepEqual([states(one.inbox), one.inbox.held(ID).state], [[], 'given']);
    one.drop();
    one.reconnect();
    await flush();
    assert.deepEqual([states(one.inbox), one.inbox.given(ID)], [[[ID, NAME, null]], undefined]);
});
test('an answer that comes late is heard all the same', async () => {
    const one = app({ answer_file: () => null }, { step: 5, end: 5, list: 9 });
    await one.give();
    assert.equal((await one.inbox.answer(ID, true)).message.slice(0, 13), 'Not confirmed');
    assert.deepEqual([one.inbox.held(ID).answering, one.inbox.held(ID).answered], [null, true], 'it may be under way still');
    one.reply(one.held[0], { result: 'refused', reason: 'unavailable' });
    await flush();
    assert.deepEqual(states(one.inbox), [[ID, NAME, null]]);
});
test('a yes is waited for as long as a file’s end is, and one that’s over is asked for no more', async () => {
    const one = app({ answer_file: () => null }, { step: 5, end: 3000, list: 9 });
    await one.give();
    const said = one.inbox.answer(ID, true);
    await new Promise(resolve => setTimeout(resolve, 40));
    one.reply(one.held.shift(), one.settle(one.said('answer_file')[0]));
    assert.equal((await said).ok, true);
    const other = app();
    await other.give();
    await other.inbox.answer(ID, false);
    assert.deepEqual([other.inbox.held(ID).state, await other.inbox.answer(ID, true)], ['let_go', { ok: false, message: 'That file no longer waits for you.' }]);
    assert.equal(other.said('answer_file').length, 1);
});
test('several yeses go one at a time, as one file is put at a time; a no waits for none', async () => {
    const one = app({ answer_file: (action, settle) => action.give ? null : settle(action) });
    for (const name of ['a.txt', 'b.txt', 'c.txt'])
        await one.give(name);
    const all = [one.inbox.answer('file-1', true), one.inbox.answer('file-2', true), one.inbox.answer('file-3', false)];
    await flush();
    assert.deepEqual(one.said('answer_file').map(action => action.upload_id), ['file-3', 'file-1']);
    assert.deepEqual(states(one.inbox).map(([id, , give]) => [id, give]), [['file-1', true], ['file-2', true]]);
    one.reply(one.held.shift(), one.settle(one.said('answer_file')[1]));
    await flush();
    assert.deepEqual(one.said('answer_file').map(action => action.upload_id), ['file-3', 'file-1', 'file-2']);
    one.reply(one.held.shift(), one.settle(one.said('answer_file')[2]));
    assert.deepEqual((await Promise.all(all)).map(each => each.ok), [true, true, true]);
});
test('a page opened later knows what waits by the list, the oldest first, and how many can’t be read', async () => {
    const one = app({ list_waiting: () => ({ result: 'waiting_files', files: [waiter('file-b', 'old.txt'), waiter('file-a', 'new.txt')], unread: 2 }) });
    await flush();
    assert.deepEqual([states(one.inbox), one.inbox.waitingUnread(), one.words()], [[['file-b', 'old.txt', null], ['file-a', 'new.txt', null]], 2, []]);
    // One heard of since the list was asked for comes after those in it.
    one.event(waiter('file-c', 'newest.txt'), 'waits');
    assert.deepEqual(one.inbox.waiting().map(file => file.id), ['file-b', 'file-a', 'file-c']);
    assert.equal(one.inbox.held('file-b').chatId, 'main');
    // The list's order is what counts, not when each was heard of.
    const later = app();
    await flush();
    later.store.push(waiter('file-b', 'old.txt'), waiter('file-a', 'new.txt'));
    later.event(waiter('file-a', 'new.txt'), 'waits');
    await flush();
    assert.deepEqual(later.inbox.waiting().map(file => file.id), ['file-b', 'file-a']);
});
test('a file let go of elsewhere, or put in from another window, is heard of here', async () => {
    const one = app();
    await one.give('a.txt');
    await one.give('b.txt');
    one.settle({ upload_id: 'file-1', give: false });
    one.settle({ upload_id: 'file-2', give: true });
    assert.deepEqual([one.inbox.held('file-1').state, one.inbox.given('file-2').hasYes, one.inbox.waiting()], ['let_go', true, []]);
    // Said again, as after a restart, what's settled stays so.
    one.event(waiter('file-1', 'a.txt'), 'waits');
    one.event(waiter('file-2', 'b.txt'), 'waits');
    assert.deepEqual([one.inbox.held('file-1').state, one.inbox.held('file-2')], ['let_go', undefined]);
    one.event(waiter('file-3', 'c.txt'), 'unconfirmed');
    assert.equal(one.inbox.held('file-3').state, 'unconfirmed');
    assert.equal(one.words().at(-1), 'You said yes to a file, and it isn’t known whether the agent got it. The Library, under Given to the agent, lists what it has.');
});
