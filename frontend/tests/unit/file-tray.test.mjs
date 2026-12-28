// The files beside a message, and their going with it (#612): over the live
// adapter, its outbox and a stand-in broker that keeps the order of what it's
// told. Files first, then the message; what stops the files stops it.
import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.requestAnimationFrame = () => 0;
// The app's waits for an answer don't keep the test going once it's done.
const realTimeout = globalThis.setTimeout;
/** What's asked to run later, and after how long. */
const later = [];
globalThis.setTimeout = (run, ms, ...given) => {
    later.push({ run, ms });
    return realTimeout(run, ms, ...given).unref();
};
const { LiveAdapter } = await import('../../dist/app/adapters/live/adapter.js');
const { SAMPLE_WELCOME } = await import('../../dist/app/adapters/live/fixtures.js');
const { ChatDelivery } = await import('../../dist/app/features/chat/delivery.js');
const { trayFor, trayProgress, unsentMessages, waitingMessage } = await import('../../dist/app/features/chat/file-in.js');
const { conversationsFor, waitForModel, whySentBack } = await import('../../dist/app/features/chat/model-wait.js');
const { askForModel } = await import('../../dist/app/features/settings/model-asking.js');
const flush = async () => {
    for (let turn = 0; turn < 60; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const file = (name, words = 'abc') => new File([words], name);
/** A live app, as far as its composer, over a broker that answers as `options` say. */
function app(options = {}) {
    const order = [], toasts = [], held = [], inbox = [], told = [], waits = [];
    let handlers, seq = 0, uploads = 0, upload, said;
    const deliver = frame => handlers.received(JSON.stringify(frame));
    const tell = body => deliver({ type: 'event', seq: ++seq, ts: '2026-12-22T09:00:00Z', body });
    const tellHeld = (file, state) => tell({ kind: 'file_held', chat_id: 'local', message_id: file.upload_id, name: file.name, bytes: file.bytes, since: file.since, state });
    /** What the owner's answer for a file that waits comes to: here, or in another window. */
    const settle = (file, give, state = 'let_go') => {
        waits.splice(waits.indexOf(file), 1);
        order.push(`${give ? 'puts' : 'drops'} ${file.name}`);
        if (give) {
            inbox.push(`0009-${file.name}`);
            tell({ kind: 'file_in', chat_id: 'local', message_id: file.upload_id, name: file.name, placed_as: `0009-${file.name}`, bytes: file.bytes, holds_secret: true });
        }
        else
            tellHeld(file, state);
        return { result: 'file_answered', upload_id: file.upload_id, give };
    };
    /** The broker's word of a message it took, then that the agent is at work, then what it says and that it's done. */
    const begin = () => {
        const id = said;
        tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author: 'user', text: 'as it was sent' });
        if (options.isStatusLate === true)
            return;
        tell({ kind: 'agent_status', state: 'working', detail: '' });
        if (options.isLong !== true)
            queueMicrotask(() => {
                tell({ kind: 'chat_message', chat_id: 'local', message_id: `${id}-answer`, author: 'agent', text: 'Done.' });
                tell({ kind: 'agent_status', state: 'idle', detail: '' });
            });
    };
    const answer = action => {
        switch (action.action) {
            case 'begin_file_in':
                order.push(`begin ${action.name}`);
                upload = { id: `file-${++uploads}`, name: action.name, bytes: action.bytes };
                return options.begin?.(action) ?? { result: 'file_in_begun', upload_id: upload.id, part_bytes: 1024 };
            case 'file_in_part':
                return { result: 'file_in_part_taken', upload_id: action.upload_id, seq: action.seq };
            case 'end_file_in': {
                const placed = { chat_id: 'local', message_id: upload.id, name: upload.name, placed_as: `000${uploads}-${upload.name}`, bytes: upload.bytes, holds_secret: upload.name.startsWith('secret') };
                const other = options.end?.(upload);
                if (other !== undefined)
                    return other;
                // One the broker keeps outside the inbox till the owner's yes (#1525).
                if (upload.name.startsWith('waits')) {
                    const file = { upload_id: upload.id, name: upload.name, bytes: upload.bytes, since: 1790000000 };
                    waits.push(file);
                    order.push(`keeps ${upload.name}`);
                    tellHeld(file, 'waits');
                    return { result: 'file_in_waits', file };
                }
                order.push(`placed ${upload.name}`);
                inbox.push(placed.placed_as);
                tell({ kind: 'file_in', ...placed });
                return { result: 'file_in_placed', upload_id: upload.id, file: placed };
            }
            case 'answer_file': {
                const kept = waits.find(file => file.upload_id === action.upload_id);
                if (kept !== undefined)
                    return options.word?.(action) ?? settle(kept, action.give);
                // The broker's word on its order is asked for by the tests that are about it.
                told.push(action.upload_id);
                assert.ok(told.length < 20, 'told of it without end');
                if (options.isWordInOrder === true)
                    order.push(`tell of ${action.upload_id}`);
                return options.word?.(action) ?? { result: 'file_answered', upload_id: action.upload_id, give: true };
            }
            case 'remove_inbox_file':
                inbox.splice(inbox.indexOf(action.name), 1);
                return { result: 'inbox_file_removed', name: action.name };
            case 'list_inbox':
                return { result: 'inbox', files: inbox.map(name => ({ name, bytes: 3 })) };
            case 'list_waiting':
                return { result: 'waiting_files', files: waits };
            case 'keep_going':
            case 'start_call':
                order.push(action.action);
                return action.action === 'start_call' ? { result: 'call_started', call_id: 'call-1' } : { result: 'message_accepted', message_id: 'going' };
            case 'manage_chats':
                return options.side === undefined ? { result: 'refused', reason: 'unavailable' } : { result: 'chats', outcome: { result: 'listed', chats: [{ chat_id: options.side, title: 'Taxes', opened_at: 1790000000, memory: 'shared' }] } };
            case 'send_message':
                if (action.chat_id !== 'local') {
                    order.push(`${action.chat_id} ${action.text}`);
                    return { result: 'message_accepted', message_id: `side-${order.length}` };
                }
                if (options.message?.() !== undefined)
                    return options.message();
                order.push(`message ${action.text}`);
                said = `msg-${order.length}`;
                if (options.isLate !== true)
                    begin();
                return { result: 'message_accepted', message_id: said };
            default:
                return options.other?.(action, order) ?? { result: 'refused', reason: 'unavailable' };
        }
    };
    const reply = frame => deliver({ type: 'action_result', request_id: frame.request_id, result: answer(frame.action) });
    const adapter = new LiveAdapter({
        connect: given => { handlers = given; }, close() { }, wait: options.wait ?? (() => () => undefined),
        send: text => {
            const frame = JSON.parse(text);
            if (frame.type !== 'action')
                return;
            if (options.isHeld?.(frame.action))
                held.push(frame);
            else
                queueMicrotask(() => reply(frame));
        },
    }, 'test-ui');
    /** Opens the connection: `missed` more of what's said is still to come, and the welcome says so. */
    const open = (missed = 0) => {
        handlers.opened();
        deliver({ ...SAMPLE_WELCOME, ...seq + missed === 0 ? {} : { kept_to: seq + missed } });
    };
    open(options.missed);
    const delivery = new ChatDelivery(adapter, () => { });
    const ui = { route: 'chat', chatId: 'main', draft: '', attachmentNames: [] };
    const drafts = new Map();
    const saved = chatId => drafts.get(chatId) ?? '';
    const context = {
        ui, delivery, call: options.call, model: adapter.model, recoverComposer: (chatId, text) => {
            const both = [text, chatId === ui.chatId ? ui.draft : saved(chatId)].filter(Boolean).join('\n\n');
            if (chatId === ui.chatId)
                ui.draft = both;
            else
                drafts.set(chatId, both);
            // As the app does, which draws what's in the box.
            tray.step();
        }, toast: message => toasts.push(message), endOfChat() { },
        get state() { return adapter.getSnapshot(); },
        sideChats: options.side === undefined ? undefined : adapter.sideChats,
        completeQueuedDraft: (chatId, text) => {
            if (chatId === ui.chatId)
                ui.draft = ui.draft.trim() === text ? '' : ui.draft;
            else if (saved(chatId).trim() === text)
                drafts.delete(chatId);
        },
    };
    const tray = trayFor(context, adapter.inbox, saved, () => options.drawn?.());
    waitForModel(context, { textContent: '' }, () => { });
    adapter.subscribe(() => tray.step());
    delivery.subscribe(() => tray.step());
    return {
        adapter, delivery, tray, ui, order, context, toasts, drafts, held, told, tell, waits, settle, files: inbox, inbox: adapter.inbox,
        /** The page opened again over the same broker: nothing's left of what the last one kept. */
        again: () => trayFor(context, adapter.inbox, saved, () => { }),
        /** Answers what was held, and holds nothing more. */
        go: () => {
            options.isHeld = undefined;
            held.splice(0).forEach(reply);
        },
        /** Answers what's held that `which` says, and holds the rest. */
        letGo: which => held.splice(0).forEach(frame => {
            if (which(frame.action))
                reply(frame);
            else
                held.push(frame);
        }),
        drop: () => handlers.closed('The network went away.'),
        reconnect: missed => { void adapter.chatSession.reconnect(); open(missed); },
        names: () => tray.staged('main').map(one => one.name),
        /** Writes `words` and sends, as the composer does. */
        send: words => {
            ui.draft = words;
            return tray.send('main', words.trim());
        },
    };
}
test('nothing leaves the page before the owner sends; then the files go in order, and the message after them', async () => {
    const one = app();
    await flush();
    assert.equal(one.tray.add('main', [file('a.txt'), file('b.txt'), file('c.txt')]), true);
    await flush();
    assert.deepEqual([one.order, one.names(), one.tray.holds], [[], ['a.txt', 'b.txt', 'c.txt'], true]);
    one.tray.remove(one.tray.staged('main')[1].id);
    assert.equal(one.tray.count('main'), 2);
    assert.equal(one.send(' What’s in these? '), true);
    assert.deepEqual([one.tray.stage('main'), one.tray.withWords('main'), one.tray.count('main'), one.ui.draft], ['files', true, 2, ' What’s in these? '], 'the words stay in their box');
    assert.equal(one.tray.add('main', [file('late.txt')]), false, 'nothing more goes with a message on its way');
    assert.equal(one.send(' What’s in these? '), true, 'sent twice, it goes once');
    await flush();
    assert.deepEqual(one.order, ['begin a.txt', 'placed a.txt', 'begin c.txt', 'placed c.txt', 'message What’s in these?']);
    assert.deepEqual([one.ui.draft, one.tray.stage('main'), one.tray.holds, one.toasts], ['', null, false, []]);
    // In the chat they come as the broker told of them: above the message.
    assert.deepEqual(one.adapter.getSnapshot().messages.map(message => message.id), ['file-1', 'file-2', 'msg-5', 'msg-5-answer']);
    assert.equal(one.send('And now?'), false, 'with no file, the message is the outbox’s');
});
test('files go without words, and nothing is sent for them', async () => {
    const one = app();
    one.tray.add('main', [file('a.txt')]);
    assert.equal(one.tray.withWords('main'), false);
    one.send('');
    await flush();
    assert.deepEqual([one.order, one.tray.stage('main')], [['begin a.txt', 'placed a.txt'], null]);
});
test('a file that isn’t given stops the message, which stays in its box; Send tries again, or goes without it', async () => {
    let isFull = true;
    const one = app({ begin: action => isFull && action.name === 'b.txt' ? { result: 'file_in_refused', reason: { refusal: 'refused', said: 'the Room’s inbox is full: it holds 64 files' } } : undefined });
    one.tray.add('main', [file('a.txt'), file('b.txt')]);
    one.send('Read these');
    await flush();
    assert.deepEqual([one.order.at(-1), one.ui.draft, one.tray.stop('main'), one.tray.stage('main')], ['begin b.txt', 'Read these', 'failed', null]);
    assert.deepEqual(one.toasts, ['Your message hasn’t been sent: a file wasn’t given.']);
    assert.equal(one.tray.hasFiles('main'), true);
    isFull = false;
    one.send('Read these');
    assert.equal(one.tray.stop('main'), null);
    await flush();
    assert.deepEqual(one.order.slice(-3), ['begin b.txt', 'placed b.txt', 'message Read these'], 'only the one that failed goes again');
    // Taken away instead, the message goes alone.
    isFull = true;
    one.tray.add('main', [file('b.txt')]);
    one.send('Never mind it');
    await flush();
    assert.equal(one.tray.stop('main'), 'failed');
    one.tray.remove(one.tray.sends('main')[0].id);
    assert.deepEqual([one.tray.sends('main'), one.tray.stop('main'), one.send('Never mind it')], [[], null, false]);
    // With no words, nothing's said of a message.
    one.tray.add('main', [file('b.txt')]);
    one.send('');
    await flush();
    assert.equal(one.toasts.at(-1), 'A file wasn’t given. The chat says why.');
});
test('a file whose end wasn’t confirmed stops the message, and is never sent again', async () => {
    const one = app({ end: () => ({ result: 'file_in_refused', reason: { refusal: 'unknown' } }) });
    one.tray.add('main', [file('a.txt')]);
    one.send('Read it');
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.tray.sends('main')[0].state, one.tray.hasFiles('main')], ['failed', 'unknown', false]);
    assert.equal(one.send('Read it'), true, 'it may be in, and hold a secret: the owner’s word is waited for');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.secrets('main'), one.tray.unsure('main').map(send => send.name)], ['secret', [], ['a.txt']]);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order, one.tray.sends('main').length], [['begin a.txt', 'message Read it'], 1]);
    assert.equal(one.send('And this'), false, 'once said of it, it stops nothing');
});
test('a file too large is said at once, isn’t beside the message, and doesn’t stop it', async () => {
    const one = app();
    one.tray.add('main', [new File([new Uint8Array(one.inbox.limit + 1)], 'big.bin'), new File([new Uint8Array(one.inbox.limit)], 'fits.bin')]);
    assert.deepEqual([one.names(), one.tray.sends('main').map(send => [send.name, send.state, send.retry])], [['fits.bin'], [['big.bin', 'refused', false]]]);
    assert.equal(one.tray.add('chat-1', [file('a.txt')]), false, 'no file in a chat that takes none');
    assert.equal(one.tray.stop('main'), null);
    one.tray.remove(one.tray.staged('main')[0].id);
    assert.equal(one.send('Hello'), false);
    assert.deepEqual(one.order, []);
});
test('a message with files waits for the agent to finish what it’s doing, or goes at once if the owner says', async () => {
    for (const isNow of [false, true]) {
        const one = app();
        one.tell({ kind: 'agent_status', state: 'working', detail: '' });
        one.tray.add('main', [file('a.txt')]);
        one.send('Use this');
        await flush();
        assert.deepEqual([one.order, one.tray.stage('main'), one.ui.draft], [['begin a.txt', 'placed a.txt'], 'answer', 'Use this'], 'it would join a run that isn’t told of the file');
        if (isNow)
            one.tray.now();
        else
            one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
        await flush();
        assert.deepEqual([one.order.at(-1), one.tray.stage('main'), one.ui.draft], ['message Use this', null, '']);
    }
});
test('a message being sent already is waited for: it’s about to set the agent to work', async () => {
    const one = app({ isHeld: action => action.action === 'send_message' });
    one.delivery.enqueue('main', 'First', []);
    await flush();
    one.tray.add('main', [file('a.txt')]);
    one.send('Second');
    await flush();
    assert.equal(one.tray.stage('main'), 'answer');
});
test('a file that holds a secret stops the message till the owner removes it or says to go on', async () => {
    const one = app();
    one.tray.add('main', [file('secret-1.txt'), file('b.txt'), file('secret-2.txt')]);
    one.send('Read these');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.secrets('main').map(given => given.name), one.ui.draft], ['secret', ['secret-1.txt', 'secret-2.txt'], 'Read these']);
    assert.ok(!one.order.includes('message Read these'));
    await one.inbox.remove('0001-secret-1.txt');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.secrets('main').length], ['secret', 1], 'one left still stops it');
    await one.inbox.remove('0003-secret-2.txt');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), one.ui.draft, one.toasts], [null, 'removed', 'Read these', []], 'the owner sends it, or changes it');
    assert.equal(one.send('Read these'), false, 'and is asked nothing more');
    const two = app();
    two.tray.add('main', [file('secret-1.txt')]);
    two.send('Go on');
    await flush();
    two.tray.anyway();
    await flush();
    assert.deepEqual([two.order.at(-1), two.tray.stage('main'), two.ui.draft], ['message Go on', null, '']);
});
test('unconnected, the files and the message wait; lost once a file is in, the message stays and says why', async () => {
    const one = app();
    await flush();
    one.drop();
    one.tray.add('main', [file('a.txt')]);
    one.send('Read it');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.names(), one.order], ['connection', ['a.txt'], []]);
    one.reconnect();
    await flush();
    assert.deepEqual([one.order.at(-1), one.ui.draft], ['message Read it', '']);
    // Hatchling may have restarted, and forgotten it was to tell of the file.
    const two = app({ isHeld: action => action.action === 'begin_file_in' && action.name === 'b.txt' });
    two.tray.add('main', [file('a.txt'), file('b.txt')]);
    two.send('Read them');
    await flush();
    two.drop();
    await flush();
    assert.deepEqual([two.tray.stop('main'), two.ui.draft, two.order], ['lost', 'Read them', ['begin a.txt', 'placed a.txt']]);
    assert.match(two.toasts[0], /if Hatchling restarted, it isn’t told of that file.*name it in your message/u);
    // It's told of till it's sent, also once the connection's back: nobody else will say that it wasn't.
    const unsent = () => unsentMessages({ tray: two.tray }).map(({ chatId, title, detail }) => [chatId, title, detail]);
    two.reconnect();
    await flush();
    assert.deepEqual(unsent(), [['main', 'Your message hasn’t been sent', 'The connection was lost after a file went in, and if Hatchling restarted, it isn’t told of that file. It’s in the agent’s inbox, so name it in your message.']]);
    two.ui.draft = '';
    assert.deepEqual(unsent(), [], 'the owner let go of it');
    two.ui.draft = 'Read 0001-a.txt';
    assert.deepEqual([unsent(), two.tray.stop('main')], [[], null], 'these words were never sent');
    two.send('Read 0001-a.txt');
    assert.deepEqual(unsent(), [], 'it’s on its way');
    // Lost while it waits for the agent, the same.
    const three = app();
    three.tell({ kind: 'agent_status', state: 'working', detail: '' });
    three.tray.add('main', [file('a.txt')]);
    three.send('Then this');
    await flush();
    three.drop();
    three.reconnect();
    three.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    await flush();
    assert.deepEqual([three.tray.stop('main'), three.ui.draft, three.order.at(-1)], ['lost', 'Then this', 'placed a.txt']);
});
test('held back, files that haven’t begun are beside the message again, and one on its way is waited for next time', async () => {
    const one = app({ isHeld: action => action.action === 'end_file_in' });
    one.tray.add('main', [file('a.txt'), file('b.txt')]);
    one.send('Read these');
    await flush();
    one.tray.hold();
    assert.deepEqual([one.tray.stage('main'), one.names(), one.tray.sends('main').map(send => send.name), one.tray.stop('main'), one.toasts], [null, ['b.txt'], ['a.txt'], null, []]);
    one.tray.remove(one.tray.sends('main')[0].id);
    assert.equal(one.tray.sends('main').length, 1, 'one being sent can’t be taken away');
    one.send('Read these');
    assert.equal(one.tray.count('main'), 2);
    one.go();
    await flush();
    assert.deepEqual(one.order, ['begin a.txt', 'placed a.txt', 'begin b.txt', 'placed b.txt', 'message Read these']);
    // Before anything went, everything is still there.
    const two = app();
    await flush();
    two.drop();
    two.tray.add('main', [file('a.txt')]);
    two.send('Hello');
    two.tray.hold();
    assert.deepEqual([two.names(), two.tray.stage('main')], [['a.txt'], null]);
});
test('a message changed while its files go isn’t sent, and one from a chat that isn’t open is', async () => {
    const one = app({ isHeld: action => action.action === 'end_file_in' });
    await flush();
    one.tray.add('main', [file('a.txt')]);
    one.send('First words');
    one.ui.draft = 'First words\nAbout this post';
    await flush();
    one.go();
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.ui.draft, one.names(), one.order], ['changed', 'First words\nAbout this post', ['a.txt'], ['begin a.txt']], 'its file, not in yet, is beside it again');
    const two = app({ isHeld: action => action.action === 'end_file_in' });
    two.tray.add('main', [file('a.txt')]);
    two.send('From main');
    two.drafts.set('main', 'From main');
    Object.assign(two.ui, { chatId: 'other', draft: 'Something else' });
    await flush();
    two.go();
    await flush();
    assert.deepEqual([two.order.at(-1), two.ui.draft, two.drafts.has('main')], ['message From main', 'Something else', false]);
});
test('a message the outbox can’t take stays in its box', async () => {
    const one = app();
    one.delivery.enqueue = () => false;
    one.tray.add('main', [file('a.txt')]);
    one.send('Read it');
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.ui.draft, one.toasts], ['blocked', 'Read it', ['Your message can’t be sent right now. It’s still here.']]);
});
test('one message with files at a time, whatever chats take them', async () => {
    const one = app({ isHeld: action => action.action === 'end_file_in' });
    one.inbox.takes = () => true;
    one.tray.add('main', [file('a.txt')]);
    one.tray.add('other', [file('b.txt')]);
    one.send('One');
    assert.equal(one.tray.send('other', 'Two'), true, 'it doesn’t go without its file');
    assert.deepEqual([one.tray.stop('other'), one.tray.stage('other'), one.tray.staged('other').length, one.tray.secrets('other')], ['blocked', null, 1, []]);
});
/** A refusal the owner can send again after. */
const FULL = { result: 'file_in_refused', reason: { refusal: 'refused', said: 'the inbox is full' } };
test('a message that didn’t go is told of only when that wasn’t the owner’s doing, and it had words', async () => {
    const unsent = one => unsentMessages({ tray: one.tray }).map(({ id, detail }) => [id, detail]);
    const refused = async (words) => {
        const one = app({ begin: () => FULL });
        one.tray.add('main', [file('a.txt')]);
        one.send(words);
        await flush();
        assert.equal(one.tray.stop('main'), 'failed');
        return one;
    };
    const one = await refused('Read it');
    assert.deepEqual(unsent(one), [['unsent-main', 'A file wasn’t given. Send tries again, or take a file away to go on without it.']]);
    one.tray.remove(one.tray.sends('main')[0].id);
    assert.deepEqual(unsent(one), [], 'they took the file away');
    const wordless = await refused('');
    wordless.ui.draft = 'What I write now';
    assert.deepEqual(unsent(wordless), [], 'what’s in the box was never sent');
    const other = await refused('Read it');
    for (const [stop, count] of [['failed', 1], ['lost', 1], ['removed', 0], ['changed', 0], ['dismissed', 0], ['asked', 0], ['blocked', 0]]) {
        other.tray.stop = () => stop;
        assert.equal(unsent(other).length, count, stop);
    }
    assert.deepEqual(unsentMessages({ tray: undefined }), []);
});
// Each way a file with a secret comes to be in with no message on its way (a fresh review found the first seven).
// The next message goes past it only once the owner says so.
const WAYS = {
    'the file after it was refused': async () => {
        const one = app({ begin: action => action.name === 'b.txt' ? FULL : undefined });
        one.tray.add('main', [file('secret.txt'), file('b.txt')]);
        one.send('Read');
        await flush();
        one.tray.remove(one.tray.sends('main')[0].id);
        return one;
    },
    'the message was held back at the question': async () => {
        const one = app();
        one.tray.add('main', [file('secret.txt')]);
        one.send('Read');
        await flush();
        one.tray.hold();
        return one;
    },
    'the connection was lost at the question': async () => {
        const one = app();
        one.tray.add('main', [file('secret.txt')]);
        one.send('Read');
        await flush();
        one.drop();
        await flush();
        assert.equal(one.tray.stop('main'), 'lost');
        one.reconnect();
        await flush();
        return one;
    },
    'it was sent without words': async () => {
        const one = app();
        one.tray.add('main', [file('secret.txt')]);
        one.send('');
        await flush();
        return one;
    },
    'the message was held back while it was still going': async () => {
        const one = app({ isHeld: action => action.action === 'end_file_in' });
        one.tray.add('main', [file('secret.txt')]);
        one.send('Read');
        await flush();
        one.tray.hold();
        one.go();
        await flush();
        return one;
    },
    'its end wasn’t confirmed, and the broker then says it’s in': async () => {
        const one = app({ end: () => ({ result: 'file_in_refused', reason: { refusal: 'unknown' } }) });
        one.tray.add('main', [file('secret.txt')]);
        one.send('Read');
        await flush();
        one.files.push('0001-secret.txt');
        one.tell({ kind: 'file_in', chat_id: 'local', message_id: 'file-1', name: 'secret.txt', placed_as: '0001-secret.txt', bytes: 3, holds_secret: true });
        await flush();
        return one;
    },
    'the message was changed at the question': async () => {
        const one = app();
        one.tray.add('main', [file('secret.txt')]);
        one.send('Read');
        await flush();
        one.ui.draft = 'Read it all';
        one.tray.step();
        assert.equal(one.tray.stop('main'), 'changed');
        return one;
    },
    'the page was opened again since': async () => {
        const one = app();
        one.tray.add('main', [file('secret.txt')]);
        one.send('');
        await flush();
        const tray = one.again();
        one.adapter.subscribe(() => tray.step());
        return { ...one, tray, send: words => { one.ui.draft = words; return tray.send('main', words); } };
    },
};
for (const [way, get] of Object.entries(WAYS))
    test(`a file with a secret stops the next message: ${way}`, async () => {
        const one = await get();
        for (let time = 0; time < 2; time++) {
            assert.equal(one.send('Go on'), true, 'it isn’t the outbox’s to send');
            await flush();
            assert.deepEqual([one.tray.stage('main'), one.tray.secrets('main').map(given => given.name), one.ui.draft], ['secret', ['secret.txt'], 'Go on']);
            if (time === 0)
                one.tray.hold();
        }
        assert.ok(!one.order.some(what => what.startsWith('message')), one.order);
        one.tray.anyway();
        await flush();
        assert.deepEqual([one.order.at(-1), one.tray.stage('main')], ['message Go on', null]);
        assert.equal(one.send('And this'), false, 'once told of, it stops nothing');
    });
test('a second file refused, then Send again: the secret in the first still stops the message', async () => {
    let isFull = true;
    const one = app({ begin: action => isFull && action.name === 'b.txt' ? FULL : undefined });
    one.tray.add('main', [file('secret.txt'), file('b.txt')]);
    one.send('Read');
    await flush();
    isFull = false;
    one.send('Read');
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main')], ['placed b.txt', 'secret']);
});
test('Send anyway is kept for each file it was said of, and no other', async () => {
    const one = app({ isLong: true });
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    one.tray.add('main', [file('secret-1.txt')]);
    one.send('Read');
    await flush();
    one.tray.anyway();
    await flush();
    assert.equal(one.tray.stage('main'), 'answer');
    one.tray.hold();
    one.send('Read');
    assert.equal(one.tray.stage('main'), 'answer', 'it isn’t asked twice');
    one.tray.hold();
    one.tray.add('main', [file('secret-2.txt')]);
    one.send('Read');
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.secrets('main').map(given => given.name)], ['secret', ['secret-2.txt']]);
    // Sending now is no word on a secret.
    one.tray.now();
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.order.at(-1)], ['secret', 'placed secret-2.txt']);
});
test('a message in the outbox waits for the owner’s word too, and goes on by it', async () => {
    for (const end of ['anyway', 'removed', 'edited']) {
        let isRefused = true;
        const one = app({ message: () => isRefused ? { result: 'refused', reason: 'unavailable' } : undefined });
        one.delivery.enqueue('main', 'First', []);
        await flush();
        one.delivery.enqueue('main', 'Second', []);
        one.tray.add('main', [file('secret.txt')]);
        one.send('');
        await flush();
        isRefused = false;
        // The first is let go of, so the second is next: it was sent before the file, and would tell the agent of it.
        one.delivery.remove(one.delivery.entries('main')[0].id);
        await flush();
        const messages = () => one.order.filter(what => what.startsWith('message'));
        assert.deepEqual([one.tray.stage('main'), one.tray.holdsBox('main'), one.tray.holds, messages()], ['secret', false, false, []], 'what’s written next isn’t held');
        one.tray.hold();
        assert.equal(one.tray.stage('main'), 'secret', 'it’s held back in the outbox, not here');
        assert.equal(one.send('Third'), false, 'it goes after the one that waits');
        assert.equal(one.tray.add('main', [file('b.txt')]), true);
        assert.deepEqual([one.send('With a file'), one.tray.stop('main')], [true, 'asked']);
        assert.match(one.toasts.at(-1), /Answer the question above the message box first/u);
        if (end === 'anyway')
            one.tray.anyway();
        else if (end === 'removed')
            await one.inbox.remove('0001-secret.txt');
        else
            one.delivery.edit(one.delivery.entries('main').find(item => item.phase === 'queued').id);
        await flush();
        assert.deepEqual([one.tray.stage('main'), messages()], [null, end === 'edited' ? [] : ['message Second']]);
    }
});
test('a message that failed isn’t sent again past a secret given since', async () => {
    let isRefused = true;
    const one = app({ message: () => isRefused ? { result: 'refused', reason: 'unavailable' } : undefined });
    one.delivery.enqueue('main', 'First', []);
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    isRefused = false;
    assert.equal(one.tray.stage('main'), null, 'nothing waits');
    one.delivery.retry(one.delivery.entries('main')[0].id);
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.order.includes('message First'), one.delivery.entries('main')[0].phase], ['secret', false, 'queued']);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.order.at(-1)], [null, 'message First'], 'it’s let go on');
});
test('a connection lost after a file went in is said with the next message, once, though nothing was on its way', async () => {
    const one = app();
    one.tray.add('main', [file('a.txt')]);
    one.send('');
    await flush();
    one.drop();
    one.reconnect();
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.toasts], [null, []], 'nothing of the owner’s was stopped yet');
    assert.equal(one.send('Read it'), true);
    assert.deepEqual([one.tray.stop('main'), one.ui.draft, one.toasts.length], ['lost', 'Read it', 1]);
    assert.equal(one.send('Read a.txt'), false);
    // Lost while a file goes without words: nothing's stopped, so nothing's said.
    const two = app({ isHeld: action => action.action === 'begin_file_in' && action.name === 'b.txt' });
    two.tray.add('main', [file('a.txt'), file('b.txt')]);
    two.send('');
    await flush();
    two.drop();
    await flush();
    assert.deepEqual([two.tray.stop('main'), two.toasts], ['failed', ['A file wasn’t given. The chat says why.']]);
    const three = app();
    await flush();
    three.tray.add('main', [file('a.txt')]);
    three.send('');
    three.drop();
    await flush();
    assert.notEqual(three.tray.stop('main'), 'lost');
});
test('a file sent alone while the agent works has the next message wait for it', async () => {
    const one = app({ isLong: true });
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    one.tray.add('main', [file('a.txt')]);
    one.send('');
    await flush();
    assert.equal(one.send('Read it'), true);
    assert.deepEqual([one.tray.stage('main'), one.tray.count('main')], ['answer', 1]);
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    await flush();
    assert.equal(one.order.at(-1), 'message Read it');
    assert.equal(one.send('Go on'), false, 'with nothing in that isn’t told of, a message joins the run');
});
test('a message the broker just took is waited for, before the app hears that the agent is at work', async () => {
    const one = app({ isLate: true, isStatusLate: true });
    one.delivery.enqueue('main', 'First', []);
    await flush();
    one.tray.add('main', [file('a.txt')]);
    one.send('Second');
    await flush();
    assert.deepEqual([one.adapter.getSnapshot().turn, one.tray.stage('main')], ['idle', 'answer'], 'taken, and not in the chat yet');
    const late = app({ isStatusLate: true });
    late.tray.add('main', [file('a.txt')]);
    late.delivery.enqueue('main', 'First', []);
    await flush();
    late.send('Second');
    await flush();
    assert.deepEqual([late.adapter.getSnapshot().turn, late.tray.stage('main')], ['idle', 'answer'], 'in the chat, and nothing said after it');
    late.tell({ kind: 'agent_status', state: 'working', detail: '' });
    late.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'answer', author: 'agent', text: 'Done.' });
    late.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    await flush();
    assert.equal(late.order.at(-1), 'message Second');
});
test('a message waiting for its files doesn’t go into a new conversation, whoever starts it', async () => {
    for (const isHere of [true, false]) {
        const one = app();
        one.tell({ kind: 'agent_status', state: 'working', detail: '' });
        one.tray.add('main', [file('a.txt')]);
        one.send('Read it');
        await flush();
        if (isHere) {
            assert.equal(one.tray.newAsked('other'), null);
            assert.equal(one.tray.stage('main'), 'answer', 'another chat’s is no matter');
            one.context.tray = one.tray;
            void conversationsFor(one.context, one.adapter.conversations).start('main');
        }
        else
            one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'new-1', author: 'system', text: 'New conversation. The agent is given nothing said before this.' });
        one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
        await flush();
        assert.deepEqual([one.tray.stage('main'), one.ui.draft, one.order.at(-1), one.toasts], [null, 'Read it', 'placed a.txt', []]);
        assert.equal(whySentBack(one.context), `Your message is back here, unsent: ${isHere ? 'a new conversation was asked for before it went.' : 'the chat may be in another conversation now than when you sent it.'}`);
    }
});
test('leaving the page is warned of while a file would be lost with it', async () => {
    let isFull = true;
    const one = app({ begin: () => isFull ? FULL : undefined, isHeld: action => action.action === 'end_file_in' });
    assert.equal(one.tray.holds, false);
    one.tray.add('main', [file('a.txt')]);
    assert.equal(one.tray.holds, true, 'chosen');
    one.send('');
    await flush();
    assert.equal(one.tray.holds, true, 'refused, and can be tried again');
    isFull = false;
    one.send('');
    await flush();
    assert.equal(one.tray.holds, true, 'on its way');
    one.tray.hold();
    assert.equal(one.tray.holds, true, 'still going, held back');
    one.go();
    await flush();
    assert.equal(one.tray.holds, false, 'in');
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    one.send('Read it');
    assert.deepEqual([one.tray.stage('main'), one.tray.holds], ['answer', true], 'a message on its way');
});
test('the owner is told of the question when they aren’t looking at its chat, and only then', async () => {
    for (const [where, count] of [[{}, 0], [{ route: 'memory' }, 1], [{ chatId: 'other' }, 1]]) {
        const one = app();
        one.drafts.set('main', 'Read');
        one.tray.add('main', [file('secret-1.txt'), file('secret-2.txt')]);
        one.send('Read');
        Object.assign(one.ui, where);
        await flush();
        assert.equal(one.tray.stage('main'), 'secret');
        await one.inbox.remove('0001-secret-1.txt');
        assert.equal(one.toasts.length, count, JSON.stringify(where));
        assert.ok(one.toasts.every(words => /^Your message waits for your word, in the chat: a file/u.test(words)));
    }
});
const say = (one, id, author, text, fields = {}) => one.tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author, text, ...fields });
/** One with a file that holds a secret in, and nothing sent after it. */
async function held(options) {
    const one = app(options);
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    assert.equal(one.tray.waits('main'), 'secret');
    return one;
}
test('Keep going, a call, and a message sent any other way are held back like a message, and the owner is asked', async () => {
    const presses = {
        'keep_going': one => {
            say(one, 'a1', 'agent', 'Some of it.', { run: 'run-1', out_of_steps: true });
            const offer = one.adapter.getSnapshot().messages.find(message => message.kind === 'choice' && message.options.includes('Keep going'));
            return one.adapter.execute({ type: 'message.choose', id: offer.id, option: 'Keep going' });
        },
        'message By another way': one => one.adapter.execute({ type: 'chat.send', chatId: 'main', text: 'By another way' }),
    };
    for (const [what, press] of Object.entries(presses)) {
        const one = await held();
        const before = one.order.length;
        const refused = await press(one);
        assert.equal(refused.ok, false);
        assert.match(refused.message, /^Not yet: a file that may hold a secret waits for your word.*above the message box\.$/u);
        assert.deepEqual([one.order.length, one.tray.stage('main'), one.tray.asker('main'), one.tray.holdsBox('main')], [before, 'secret', 'press', false]);
        one.tray.hold();
        assert.equal(one.tray.stage('main'), null, 'not now');
        assert.equal((await press(one)).ok, false);
        assert.equal(one.tray.stage('main'), 'secret', 'asked again');
        one.tray.anyway();
        await flush();
        assert.equal(one.tray.stage('main'), null);
        assert.equal(one.order.length, before, 'the owner presses it again: nothing goes by itself');
        assert.equal((await press(one)).ok, true);
        assert.equal(one.order.at(-1), what);
    }
    // What was pressed gives way to a message, which is asked about instead.
    const one = await held();
    await presses['message By another way'](one);
    assert.equal(one.send('Read it'), true);
    assert.deepEqual([one.tray.asker('main'), one.tray.holdsBox('main')], ['message', true]);
});
test('while a file is still going, nothing starts the agent, and nothing is asked', async () => {
    const one = app({ isHeld: action => action.action === 'end_file_in' });
    await flush();
    one.delivery.enqueue('main', 'Zero', []);
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.delivery.enqueue('main', 'First', []);
    await flush();
    const refused = await one.adapter.execute({ type: 'chat.send', chatId: 'main', text: 'By another way' });
    assert.match(refused.message, /^Not yet: a file is still going/u);
    assert.equal(one.tray.stops('main', true), null, 'a call that’s on is still heard: a file that isn’t in is told to nobody');
    assert.deepEqual([one.order, one.delivery.entries('main').at(-1).phase, one.tray.stage('main')], [['message Zero', 'begin secret.txt'], 'queued', 'files']);
    one.go();
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main'), one.tray.asker('main')], ['placed secret.txt', 'secret', 'outbox'], 'then it’s asked about');
    one.tray.anyway();
    await flush();
    assert.equal(one.order.at(-1), 'message First');
});
test('a message sent again waits for a file still going, and goes by itself once it’s in and holds no secret', async () => {
    let isRefused = true;
    const one = app({ isHeld: action => action.action === 'end_file_in', message: () => isRefused ? { result: 'refused', reason: 'unavailable' } : undefined });
    one.delivery.enqueue('main', 'First', []);
    await flush();
    isRefused = false;
    one.tray.add('main', [file('a.txt')]);
    one.send('');
    await flush();
    one.delivery.retry(one.delivery.entries('main')[0].id);
    await flush();
    assert.deepEqual([one.order, one.delivery.entries('main')[0].phase], [['begin a.txt'], 'queued']);
    one.go();
    await flush();
    assert.deepEqual(one.order.slice(1), ['placed a.txt', 'message First']);
});
test('after a reconnect nothing goes until what was missed is in: a secret given elsewhere stops it', async () => {
    const options = {};
    const one = app(options);
    await flush();
    one.drop();
    await flush();
    one.delivery.enqueue('main', 'Queued here', []);
    options.isHeld = action => action.action === 'list_inbox';
    one.reconnect(1);
    await flush();
    assert.deepEqual([one.order, one.tray.waits('main')], [[], 'history']);
    assert.match((await one.adapter.execute({ type: 'chat.send', chatId: 'main', text: 'By another way' })).message, /^Not yet: the app is catching up/u);
    one.files.push('0009-secret.txt');
    one.tell({ kind: 'file_in', chat_id: 'local', message_id: 'file-9', name: 'secret.txt', placed_as: '0009-secret.txt', bytes: 3, holds_secret: true });
    one.go();
    await flush();
    assert.deepEqual([one.order, one.tray.asker('main')], [[], 'outbox']);
    one.tray.anyway();
    await flush();
    assert.deepEqual(one.order, ['message Queued here']);
    // One told of long ago is told again, before the message that followed it: nothing's asked meanwhile.
    const old = app(options);
    old.go();
    await flush();
    old.drop();
    await flush();
    old.delivery.enqueue('main', 'Queued here', []);
    options.isHeld = action => action.action === 'list_inbox';
    old.reconnect(2);
    old.files.push('0009-secret.txt');
    old.tell({ kind: 'file_in', chat_id: 'local', message_id: 'file-9', name: 'secret.txt', placed_as: '0009-secret.txt', bytes: 3, holds_secret: true });
    await flush();
    assert.deepEqual([old.tray.stage('main'), old.tray.waits('main')], [null, 'history']);
    say(old, 'after', 'user', 'Said after it');
    old.go();
    await flush();
    assert.deepEqual([old.order, old.toasts], [['message Queued here'], []]);
    // With nothing missed, it goes by itself.
    const two = app({ missed: 1 });
    two.delivery.enqueue('main', 'Early', []);
    await flush();
    assert.deepEqual(two.order, [], 'the list is in, and the last of what was said isn’t');
    say(two, 'last', 'agent', 'Said before');
    await flush();
    assert.deepEqual(two.order, ['message Early']);
});
/** One whose file with a secret had its end lost with the connection. */
async function unsure() {
    const options = { isHeld: action => action.action === 'end_file_in' };
    const one = app(options);
    one.tray.add('main', [file('secret.txt')]);
    one.send('Read');
    await flush();
    one.held.length = 0;
    one.drop();
    await flush();
    options.isHeld = undefined;
    assert.deepEqual([one.tray.sends('main')[0].state, one.tray.stop('main')], ['unknown', 'failed']);
    assert.equal(one.send('Read'), true, 'not the outbox’s to send');
    one.reconnect();
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.unsure('main').map(send => send.name), one.order], ['secret', ['secret.txt'], ['begin secret.txt']]);
    return one;
}
const isIn = (one, isSecret) => {
    one.files.push('0001-secret.txt');
    one.tell({ kind: 'file_in', chat_id: 'local', message_id: 'file-1', name: 'secret.txt', placed_as: '0001-secret.txt', bytes: 3, holds_secret: isSecret });
};
test('a file nobody knows is in is asked about, and then as what it turns out to be', async () => {
    const secret = await unsure();
    isIn(secret, true);
    await flush();
    assert.deepEqual([secret.tray.stage('main'), secret.tray.unsure('main'), secret.tray.secrets('main').length], ['secret', [], 1]);
    const plain = await unsure();
    isIn(plain, false);
    await flush();
    assert.equal(plain.order.at(-1), 'message Read', 'it holds none: there’s nothing to ask');
    const away = await unsure();
    away.tray.remove(away.tray.sends('main')[0].id);
    away.tray.step();
    await flush();
    assert.deepEqual([away.tray.stop('main'), away.ui.draft, away.order], ['dismissed', 'Read', ['begin secret.txt']], 'taking its card away is no word on it');
    // Allowed before it was known, it's the same file since.
    const allowed = await unsure();
    allowed.tray.anyway();
    allowed.tray.hold();
    await flush();
    isIn(allowed, true);
    await flush();
    assert.equal(allowed.tray.waits('main'), null);
});
test('a message sent elsewhere tells the agent of no file with a secret, whether it joins a run or starts one, till that’s allowed', async () => {
    const one = app({ isLong: true });
    one.delivery.enqueue('main', 'M1', []);
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    say(one, 't2', 'user', 'From a call, or another tab');
    await flush();
    assert.equal(one.tray.waits('main'), 'secret');
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    say(one, 't3', 'user', 'Another, that starts a run');
    await flush();
    assert.deepEqual([one.tray.waits('main'), one.inbox.untold('main')], ['secret', ['file-1']], 'the broker keeps it back');
    one.tray.stops('main', false);
    one.tray.anyway();
    await flush();
    say(one, 't4', 'user', 'And one after');
    await flush();
    assert.deepEqual([one.tray.waits('main'), one.inbox.untold('main')], [null, []]);
});
test('after a loss the chat’s order says nothing: what it tells again after a file isn’t a message sent since', async () => {
    const one = await held();
    one.drop();
    await flush();
    one.reconnect();
    say(one, 'r1', 'user', 'Said long before');
    say(one, 'r2', 'agent', 'And answered');
    await flush();
    assert.equal(one.tray.waits('main'), 'secret');
    one.send('Go on');
    assert.equal(one.tray.stop('main'), 'lost');
    one.send('Go on');
    await flush();
    assert.equal(one.tray.stage('main'), 'secret');
    one.tray.anyway();
    await flush();
    assert.equal(one.order.at(-1), 'message Go on');
});
test('once allowed, a file isn’t asked about again, after a loss either', async () => {
    const one = await held({ isLate: true });
    one.drop();
    await flush();
    one.reconnect();
    await flush();
    one.send('Read');
    one.send('Read');
    await flush();
    one.tray.anyway();
    await flush();
    one.delivery.enqueue('main', 'Next', []);
    await flush();
    assert.deepEqual([one.order.slice(-2), one.tray.stage('main')], [['message Read', 'message Next'], null]);
});
test('a message taken whose word never came is waited for a moment, not for good', async () => {
    const now = Date.now;
    try {
        for (const kind of ['chat.send', 'chat.attach']) {
            const one = app({ isLate: true });
            await flush();
            if (kind === 'chat.attach')
                one.delivery.port.send = () => {
                    one.tell({ kind: 'attachment', chat_id: 'local', message_id: 'att-1', author: 'user', text: 'Plan', artifact_id: 'art-1', revision: 1 });
                    say(one, 'since', 'agent', 'Got it.');
                    return Promise.resolve({ state: 'accepted', messageId: 'att-1' });
                };
            one.delivery.enqueue('main', kind === 'chat.send' ? 'First' : '', kind === 'chat.send' ? [] : ['art-1']);
            await flush();
            one.tray.add('main', [file('a.txt')]);
            later.length = 0;
            one.send('Second');
            await flush();
            if (kind === 'chat.attach') {
                assert.equal(one.tray.stage('main'), null, 'the chat shows it, and what was said after it');
                continue;
            }
            assert.equal(one.tray.stage('main'), 'answer');
            const wake = later.filter(({ ms }) => ms === 5000);
            assert.equal(wake.length, 1, 'once, however often it’s looked at');
            Date.now = () => now() + 5000;
            wake[0].run();
            await flush();
            assert.equal(one.order.at(-1), 'message Second');
            Date.now = now;
        }
    }
    finally {
        Date.now = now;
    }
});
test('files alone go on though a new conversation is asked for: they start nothing', async () => {
    const one = app({ isHeld: action => action.action === 'begin_file_in' });
    one.tray.add('main', [file('a.txt')]);
    one.send('');
    assert.deepEqual([one.tray.newAsked('main'), one.tray.stage('main')], [null, 'files']);
    one.go();
    await flush();
    assert.deepEqual(one.order, ['begin a.txt', 'placed a.txt']);
});
test('words that waited for the connection aren’t sent into another conversation (#1497)', async () => {
    // Sent as it was still there, but not gone yet, they waited for it just the same.
    const early = app({ isHeld: action => action.action === 'send_message' });
    early.delivery.enqueue('main', 'First', []);
    await flush();
    early.delivery.enqueue('main', 'Second', []);
    early.drop();
    await flush();
    assert.deepEqual(early.delivery.entries('main').map(item => [item.command.text, item.phase, item.hasWaited]), [['First', 'unconfirmed', false], ['Second', 'queued', true]]);
    for (const isAnother of [true, false]) {
        const one = app();
        const start = id => say(one, id, 'system', 'New conversation. The agent is given nothing said before this.');
        start('n1');
        await flush();
        one.drop();
        await flush();
        one.delivery.enqueue('main', 'Look', []);
        // It’s known at once: the next that’s heard may be that the app is in again.
        assert.equal(one.delivery.entries('main')[0].hasWaited, true);
        one.reconnect(isAnother ? 1 : undefined);
        if (isAnother)
            start('n2');
        await flush();
        assert.deepEqual([one.order, whySentBack(one.context) !== null], isAnother ? [[], true] : [['message Look'], false]);
    }
});
test('a message with a file isn’t sent when the chat may be in another conversation after the connection was lost', async () => {
    const one = app();
    const start = id => say(one, id, 'system', 'New conversation. The agent is given nothing said before this.');
    start('n1');
    await flush();
    one.drop();
    await flush();
    one.tray.add('main', [file('a.txt')]);
    one.send('Look');
    one.reconnect(1);
    start('n1-again');
    await flush();
    // An old one told again, or a new one: nothing says which.
    assert.deepEqual([one.order, one.toasts, one.ui.draft], [['begin a.txt', 'placed a.txt'], [], 'Look']);
    assert.match(whySentBack(one.context), /may be in another conversation now/u);
    // Sent again, it's for the one in view.
    if (!one.send('Look'))
        one.delivery.enqueue('main', 'Look', []);
    await flush();
    assert.equal(one.order.at(-1), 'message Look');
});
test('what the agent was doing before the connection was lost isn’t waited for once a broker that started again says it’s idle', async () => {
    const one = app({ isLong: true });
    one.delivery.enqueue('main', 'M1', []);
    await flush();
    assert.equal(one.adapter.getSnapshot().turn, 'working');
    one.drop();
    await flush();
    one.reconnect();
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    say(one, 'n', 'system', 'Hatchling started again.');
    say(one, 'since', 'agent', 'Kept.');
    await flush();
    one.tray.add('main', [file('a.txt')]);
    one.send('M2');
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main')], ['message M2', null]);
});
test('a run that was on when the connection was lost, and isn’t heard of since, is waited for: it would be told of no file', async () => {
    const one = app({ isLong: true });
    one.delivery.enqueue('main', 'M1', []);
    await flush();
    one.drop();
    await flush();
    one.reconnect();
    await flush();
    assert.equal(one.adapter.getSnapshot().turn, 'idle', 'nothing is heard of it yet');
    one.tray.add('main', [file('a.txt')]);
    one.send('Look at it');
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main')], ['placed a.txt', 'answer']);
    say(one, 'done', 'agent', 'Done.');
    assert.equal(one.tray.stage('main'), 'answer', 'its last words aren’t its end');
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main')], ['message Look at it', null]);
});
test('a message held back tells Hatchling of no other file, not even its name', async () => {
    const one = app({ isHeld: action => action.action === 'begin_file_in' });
    const names = ['a.txt', 'b.txt', 'c.txt', 'd.txt'];
    one.tray.add('main', names.map(name => file(name)));
    one.send('Read these');
    await flush();
    one.tray.hold();
    await flush();
    assert.deepEqual([one.held.map(frame => frame.action.name), one.names()], [['a.txt'], names]);
});
test('a step heard after a reconnect says the agent works still, and one heard late, after it was said to be done, doesn’t', async () => {
    const one = app();
    const turn = () => one.adapter.getSnapshot().turn;
    const step = () => one.tell({ kind: 'agent_step', tool: null, tokens: 9 });
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    step();
    assert.equal(turn(), 'idle');
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    one.drop();
    one.reconnect();
    assert.equal(turn(), 'idle');
    step();
    assert.equal(turn(), 'working');
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    step();
    assert.equal(turn(), 'idle');
});
test('a call that’s on is asked about, while it’s on', async () => {
    let view = { kind: 'on', phase: 'listening', muted: false, unsent: null };
    const one = app({ call: { takes: chatId => chatId === 'main', current: () => view } });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    assert.deepEqual([one.tray.asker('main'), one.tray.holds], ['call', false]);
    one.tray.hold();
    assert.equal(one.tray.asker('main'), 'call', 'its way out is ending the call');
    assert.equal(one.tray.stops('main', true), 'secret');
    view = { kind: 'none' };
    one.tray.step();
    assert.deepEqual([one.tray.stage('main'), one.tray.stops('main', true)], [null, 'secret']);
});
/** A file whose reading never comes to anything. */
const stuck = () => Object.assign(file('stuck.txt'), { slice: () => ({ arrayBuffer: () => new Promise(() => { }) }) });
test('a file that’s never read locks nobody out: its message is held back, or its card taken away, and another goes', async () => {
    const one = app();
    await flush();
    one.ui.draft = 'Read it';
    one.tray.add('main', [stuck()]);
    one.send('Read it');
    await flush();
    assert.equal(one.tray.stage('main'), 'files');
    one.tray.hold();
    assert.deepEqual([one.tray.stage('main'), one.names(), one.tray.waits('main')], [null, ['stuck.txt'], null]);
    one.send('Read it');
    await flush();
    one.tray.remove(one.tray.sends('main')[0].id);
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), one.ui.draft, one.order.includes('message Read it')], [null, 'dismissed', 'Read it', false], 'its message was about it');
    assert.equal(one.send('Read it'), false, 'nothing is waited for');
    // Sent with no words, the rest goes on.
    one.tray.add('main', [stuck(), file('a.txt')]);
    one.send('');
    await flush();
    one.tray.remove(one.tray.sends('main')[0].id);
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main'), one.tray.sends('main')], ['placed a.txt', null, []]);
    // One whose end was asked for is on its way still, whoever asks.
    const two = app({ isHeld: action => action.action === 'end_file_in' });
    await flush();
    two.tray.add('main', [file('a.txt')]);
    two.send('Go');
    await flush();
    two.tray.remove(two.tray.sends('main')[0].id);
    assert.deepEqual([two.tray.stage('main'), two.tray.sends('main').length], ['files', 1]);
});
test('a message held back during a call leaves the call’s question at once', async () => {
    const one = app({ call: { takes: chatId => chatId === 'main', current: () => ({ kind: 'on', phase: 'listening', muted: false, unsent: null }) } });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('Read');
    await flush();
    assert.equal(one.tray.asker('main'), 'message');
    one.tray.hold();
    assert.deepEqual([one.tray.asker('main'), one.tray.holdsBox('main')], ['call', false]);
    // Its message ended another way: the same.
    one.tray.anyway();
    one.tray.add('main', [file('secret2.txt')]);
    one.send('Read');
    await flush();
    one.ui.draft = 'Read this';
    one.tray.step();
    assert.deepEqual([one.tray.stop('main'), one.tray.asker('main')], ['changed', 'call']);
});
test('what was missed never told, a message waits ten seconds, and then for the owner’s word: it never goes by itself', async () => {
    const clock = [];
    const one = app({ missed: 1, wait: (run, ms) => { clock.push({ run, ms }); return () => undefined; } });
    one.delivery.enqueue('main', 'Early', []);
    await flush();
    assert.deepEqual([one.order, one.tray.waits('main')], [[], 'history']);
    clock.find(({ ms }) => ms === 10000).run();
    await flush();
    assert.deepEqual([one.order, one.tray.asker('main'), one.tray.mayMiss('main'), one.tray.secrets('main'), one.tray.unsure('main')], [[], 'outbox', true, [], []]);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order, one.tray.mayMiss('main')], [['message Early'], false]);
    one.delivery.enqueue('main', 'Next', []);
    await flush();
    assert.equal(one.order.at(-1), 'message Next', 'said once');
    // Heard after all, with nothing in it to ask about: it goes.
    clock.length = 0;
    const two = app({ missed: 1, wait: (run, ms) => { clock.push({ run, ms }); return () => undefined; } });
    clock.find(({ ms }) => ms === 10000).run();
    assert.equal(two.send('Typed'), true);
    await flush();
    assert.deepEqual([two.order, two.tray.asker('main')], [[], 'message']);
    say(two, 'last', 'agent', 'Said before');
    await flush();
    assert.deepEqual([two.order, two.tray.stop('main')], [['message Typed'], null]);
});
test('why a call was held back is let go of once the question is answered or put off, and not before', async () => {
    let view = { kind: 'none' }, isDismissed = false;
    const call = { takes: chatId => chatId === 'main', current: () => view, dismiss: () => { isDismissed = true; view = { kind: 'none' }; } };
    const over = { kind: 'over', detail: 'Not yet.', asked: false, held: true };
    for (const answer of ['hold', 'anyway']) {
        view = { kind: 'none' };
        const one = await held({ call });
        assert.equal(one.tray.stops('main', false), 'secret');
        view = over;
        isDismissed = false;
        one.tray.step();
        assert.equal(isDismissed, false, 'the question is there');
        one.tray[answer]();
        await flush();
        assert.equal(isDismissed, true, answer);
        // Why another call ended stays till the owner lets go of it.
        view = { kind: 'over', detail: 'The call ended.', asked: false };
        isDismissed = false;
        one.tray.step();
        assert.equal(isDismissed, false);
    }
});
test('while a file that holds a secret waits for a word, a message in a side chat waits too: its run uses the same computer', async () => {
    const one = app({ side: 'chat-taxes' });
    await flush();
    assert.deepEqual(one.adapter.getSnapshot().chats.map(chat => chat.id), ['main', 'chat-taxes']);
    one.delivery.enqueue('chat-taxes', 'Before', []);
    await flush();
    assert.deepEqual(one.order, ['chat-taxes Before'], 'nothing waits yet');
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.ui.chatId = 'chat-taxes';
    one.delivery.enqueue('chat-taxes', 'After', []);
    await flush();
    assert.deepEqual([one.order.filter(what => what.startsWith('chat-')), one.tray.waits('chat-taxes'), one.delivery.entries('chat-taxes').at(-1).phase], [['chat-taxes Before'], 'secret', 'queued']);
    // The question is the main chat's, and so is the answer.
    assert.equal(one.tray.stage('main'), 'secret');
    assert.equal(one.tray.stage('chat-taxes'), null);
    assert.equal(one.tray.send('chat-taxes', 'After'), false, 'it takes no files, so its words are the outbox’s');
    one.ui.chatId = 'main';
    one.tray.anyway();
    one.tray.step();
    await flush();
    assert.deepEqual(one.order.filter(what => what.startsWith('chat-')), ['chat-taxes Before', 'chat-taxes After']);
});
test('a button pressed in a side chat asks for the word in the main one, and what’s written meanwhile leaves the question there', async () => {
    const one = app({ side: 'chat-taxes' });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.tray.hold();
    assert.equal(one.tray.asker('main'), null);
    one.ui.chatId = 'chat-taxes';
    assert.equal(one.tray.stops('chat-taxes', false), 'secret');
    assert.deepEqual([one.tray.asker('main'), one.tray.asker('chat-taxes')], ['press', null]);
    assert.match(one.toasts.at(-1), /, in the main chat: a file/u);
    assert.equal(one.tray.send('chat-taxes', 'Meanwhile'), false);
    assert.equal(one.tray.asker('main'), 'press', 'still asked');
});
test('a message in a side chat waits till the broker is told of the file the owner allowed, and is asked about in the main one', async () => {
    const words = [{ result: 'refused', reason: 'unavailable' }, undefined];
    const one = app({ side: 'chat-taxes', isHeld: isWord, word: () => words.shift() });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.delivery.enqueue('chat-taxes', 'Sum these', []);
    await flush();
    assert.equal(one.tray.asker('main'), 'outbox');
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.tray.waits('chat-taxes'), one.delivery.entries('chat-taxes').at(-1).phase, one.held.length], ['telling', 'queued', 1]);
    const pressed = await one.adapter.execute({ type: 'chat.send', chatId: 'chat-taxes', text: 'By another way' });
    assert.match(pressed.message, /being told of the file you allowed/u);
    one.go();
    await flush();
    assert.deepEqual([one.toasts.at(-1), one.tray.asker('main'), one.tray.waits('chat-taxes')], ['Hatchling couldn’t be told of the file you allowed, so nothing has gone. The question is in the main chat again.', 'outbox', 'secret']);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order.filter(what => what.startsWith('chat-')), one.told], [['chat-taxes Sum these'], ['file-1', 'file-1']]);
    assert.deepEqual(one.inbox.untold('main'), ['file-1'], 'its run isn’t told: that’s for the main chat’s next');
});
const isWord = action => action.action === 'answer_file';
/** A page with a file with a secret in, and `Read it` waiting for the owner's word on it. */
async function asked(options = {}) {
    const one = app({ isWordInOrder: true, ...options });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('Read it');
    await flush();
    assert.equal(one.tray.stage('main'), 'secret');
    return one;
}
test('the owner’s word on a file is told to the broker, which answers before the message goes', async () => {
    const one = await asked({ isHeld: isWord });
    assert.deepEqual(one.held, [], 'nothing is said of it before the owner’s word');
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order, one.held.map(frame => frame.action), one.tray.stage('main'), one.tray.asker('main'), one.tray.waits('main')], [['begin secret.txt', 'placed secret.txt'], [{ action: 'answer_file', upload_id: 'file-1', give: true }], 'telling', null, 'telling']);
    assert.match(one.tray.withWords('main') ? trayProgress(one) : '', /^Letting Hatchling know of what you allowed\. Your message goes after\.$/u);
    // Looked at again meanwhile, it isn't asked twice; and nothing else starts the agent.
    one.tray.step();
    one.tray.step();
    const going = await one.adapter.execute({ type: 'chat.send', chatId: 'main', text: 'By another way' });
    assert.equal(one.held.length, 1);
    assert.match(going.message, /being told of the file you allowed/u);
    one.go();
    await flush();
    assert.deepEqual([one.order.slice(2), one.tray.stage('main'), one.toasts], [['tell of file-1', 'message Read it'], null, []]);
    one.send('And this');
    one.delivery.enqueue('main', 'And this', []);
    await flush();
    assert.deepEqual(one.told, ['file-1'], 'said once of each file');
});
test('each file asked about is told of, one the broker didn’t name by its name alone never', async () => {
    const one = app({ isWordInOrder: true });
    await flush();
    one.tray.add('main', [file('secret-1.txt'), file('b.txt'), file('secret-2.txt')]);
    one.send('Read them');
    await flush();
    await one.inbox.remove('0001-secret-1.txt');
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order.at(-1), one.told], ['message Read them', ['file-3']], 'neither the plain one nor the one taken out');
});
test('where the broker keeps nothing back of a file, the message goes, and the owner is told what that may mean', async () => {
    const one = await asked({ word: () => ({ result: 'file_in_refused', reason: { refusal: 'unknown_upload' } }) });
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order.at(-1), one.told, one.toasts], ['message Read it', ['file-1'], ['The file you allowed had been allowed already or taken out, or Hatchling restarted since. If Hatchling doesn’t know of it, name it in a message.']]);
});
test('a word the broker doesn’t take sends nothing: the owner is asked again', async () => {
    const answers = [{ result: 'refused', reason: 'unavailable' }, { result: 'file_answered', upload_id: 'file-1', give: true }];
    const one = await asked({ word: () => answers.shift() });
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main'), one.ui.draft, one.toasts], ['tell of file-1', 'secret', 'Read it', ['Hatchling couldn’t be told of the file you allowed, so nothing has gone. The question is in the chat again.']]);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.order.slice(2), one.toasts.length], [['tell of file-1', 'tell of file-1', 'message Read it'], 1]);
});
/** Has the wait for the broker's word on what the owner allowed run out. */
async function wentLate() {
    later.findLast(({ ms }) => ms === 60000).run();
    await flush();
}
test('where the broker hasn’t said in time, the app says that, and what it says later settles it', async () => {
    const asks = 'Hatchling didn’t say whether it was told of the file you allowed, so nothing has gone. The question is in the chat again.';
    for (const [word, order, toasts] of [
        [undefined, ['tell of file-1', 'message Read it'], [asks]],
        [{ result: 'refused', reason: 'unavailable' }, ['tell of file-1'], [asks, 'Hatchling couldn’t be told of the file you allowed, so nothing has gone. The question is in the chat again.']],
    ]) {
        const one = await asked({ isHeld: isWord, word: () => word });
        one.tray.anyway();
        await flush();
        await wentLate();
        assert.deepEqual([one.tray.stage('main'), one.toasts, one.ui.draft], ['secret', [asks], 'Read it']);
        one.go();
        await flush();
        assert.deepEqual([one.order.slice(2), one.toasts, one.tray.waits('main')], [order, toasts, word === undefined ? null : 'secret']);
    }
});
test('allowed again before the first answer came, a file is settled by that one, and nothing is said of the second', async () => {
    const words = [undefined, { result: 'file_in_refused', reason: { refusal: 'unknown_upload' } }];
    const one = await asked({ isHeld: isWord, word: () => words.shift() });
    one.tray.anyway();
    await flush();
    await wentLate();
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.held.length, one.tray.stage('main')], [2, 'telling']);
    one.go();
    await flush();
    assert.deepEqual([one.order.slice(2), one.toasts.length], [['tell of file-1', 'tell of file-1', 'message Read it'], 1]);
});
test('once the call that asked is over, a word not taken says of no question, as none is up', async () => {
    for (const [isLate, says] of [[false, 'Hatchling couldn’t be told of the file you allowed.'], [true, 'Hatchling didn’t say whether it was told of the file you allowed.']]) {
        let kind = 'on';
        const one = app({ call: { takes: chatId => chatId === 'main', current: () => ({ kind, phase: 'listening', muted: false, unsent: null }) }, isHeld: isWord, word: () => ({ result: 'refused', reason: 'unavailable' }) });
        await flush();
        one.tray.add('main', [file('secret.txt')]);
        one.send('');
        await flush();
        assert.equal(one.tray.asker('main'), 'call');
        one.tray.anyway();
        await flush();
        kind = 'over';
        if (isLate)
            await wentLate();
        else
            one.go();
        await flush();
        assert.deepEqual([one.tray.stage('main'), one.toasts], [null, [says]]);
        assert.equal(one.tray.waits('main'), 'secret', 'it’s asked about again by what would start the agent');
    }
});
test('the page is drawn again once the broker answered, where nothing waited for that', async () => {
    let drawn = 0;
    let upload;
    const one = app({ isHeld: isWord, drawn: () => { drawn += 1; }, end: which => { upload = which; return { result: 'file_in_refused', reason: { refusal: 'unknown' } }; } });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.send('Go on');
    one.tray.anyway();
    await flush();
    one.files.push('0001-secret.txt');
    one.tell({ kind: 'file_in', chat_id: 'local', message_id: upload.id, name: 'secret.txt', placed_as: '0001-secret.txt', bytes: 3, holds_secret: true });
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.waits('main')], [null, 'telling']);
    drawn = 0;
    one.go();
    await flush();
    assert.deepEqual([one.tray.waits('main'), drawn > 0], [null, true]);
});
test('a word lost with the connection is said again once it’s back, and not asked for again', async () => {
    const one = await asked({ isHeld: isWord });
    one.tray.anyway();
    await flush();
    one.drop();
    await flush();
    assert.equal(one.held.length, 1, 'nothing is said while it isn’t connected');
    one.go();
    one.told.length = 0;
    one.reconnect();
    await flush();
    assert.deepEqual([one.told, one.tray.secrets('main'), one.toasts.length], [['file-1'], [], 1]);
    assert.match(one.toasts[0], /The connection was lost after a file went in/u);
});
test('a file taken out as it’s allowed is said nothing of', async () => {
    const one = await asked({ isHeld: isWord, word: () => ({ result: 'file_in_refused', reason: { refusal: 'unknown_upload' } }) });
    one.tray.anyway();
    await one.inbox.remove('0001-secret.txt');
    one.go();
    await flush();
    assert.deepEqual([one.order.slice(2), one.toasts], [['message Read it', 'tell of file-1'], []], 'nothing’s left to wait for');
});
test('a file allowed before it was known to be in is told of once it is, and asked about again if that isn’t taken', async () => {
    for (const [isTaken, isSecret] of [[true, true], [false, true], [true, false]]) {
        let upload;
        const one = app({ isWordInOrder: true, word: () => isTaken ? undefined : { result: 'refused', reason: 'unavailable' }, end: which => { upload = which; return { result: 'file_in_refused', reason: { refusal: 'unknown' } }; } });
        await flush();
        one.tray.add('main', [file('secret.txt')]);
        one.send('');
        await flush();
        one.send('Go on');
        one.tray.anyway();
        await flush();
        assert.deepEqual([one.order.at(-1), one.told], ['message Go on', []], 'nobody knows yet that it’s in');
        one.files.push('0001-secret.txt');
        one.tell({ kind: 'file_in', chat_id: 'local', message_id: upload.id, name: 'secret.txt', placed_as: '0001-secret.txt', bytes: 3, holds_secret: isSecret });
        await flush();
        assert.deepEqual([one.told, one.tray.waits('main')], [isSecret ? ['file-1'] : [], isTaken ? null : 'secret'], 'a plain one was never kept back');
    }
});
test('what was under way as a file with a secret landed doesn’t end the question: no run is told of it yet', async () => {
    const one = app({ call: { takes: chatId => chatId === 'main', current: () => ({ kind: 'on', phase: 'listening', muted: false, unsent: null }) }, isHeld: isWord });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'spoken-1', author: 'user', text: 'as I was saying' });
    await flush();
    assert.deepEqual([one.tray.asker('main'), one.tray.stops('main', true)], ['call', 'secret']);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.stops('main', true)], ['telling', 'telling'], 'silent till the broker answered');
    one.go();
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.stops('main', true), one.told], [null, null, ['file-1']]);
    one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'spoken-2', author: 'user', text: 'read it' });
    await flush();
    assert.deepEqual([one.inbox.untold('main'), one.tray.waits('main')], [[], null]);
});
test('while the broker is told of what a call or the outbox waited for, a message can be sent', async () => {
    const one = app({ call: { takes: chatId => chatId === 'main', current: () => ({ kind: 'on', phase: 'listening', muted: false, unsent: null }) }, isHeld: isWord });
    await flush();
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    one.tray.anyway();
    await flush();
    assert.equal(one.tray.stage('main'), 'telling');
    assert.equal(one.send('Hello'), false, 'it’s the outbox’s');
    one.delivery.enqueue('main', 'Hello', []);
    await flush();
    assert.deepEqual([one.order.at(-1), one.toasts], ['placed secret.txt', []]);
    one.go();
    await flush();
    assert.equal(one.order.at(-1), 'message Hello');
});
test('a message in another chat doesn’t drop one that waits for the broker to be told', async () => {
    const one = await asked({ isHeld: isWord });
    one.inbox.takes = () => true;
    one.tray.anyway();
    one.tray.add('other', [file('b.txt')]);
    assert.equal(one.tray.send('other', 'Two'), true);
    assert.deepEqual([one.tray.stop('other'), one.tray.stage('main')], ['blocked', 'telling']);
});
test('a word lost with its connection is said again on the next one, never over and over on this one', async () => {
    const one = await asked();
    let said = 0;
    one.inbox.tell = () => {
        said += 1;
        assert.ok(said < 5, 'said without end');
        return Promise.resolve('lost');
    };
    one.tray.anyway();
    await flush();
    one.tray.step();
    await flush();
    assert.deepEqual([said, one.tray.stage('main')], [1, 'telling']);
    one.drop();
    one.reconnect();
    await flush();
    assert.equal(said, 2);
});
const MODEL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen'], server: 'first', servers: [] };
/** An app whose choice of a model waits for `choose`, which says whether it's taken. */
async function choosing(options = {}) {
    let settle = null;
    const asked = { ...options, other: action => action.action === 'read_model' ? { result: 'model', model: MODEL } : undefined };
    asked.isHeld = action => action.action === 'set_model' || options.holds?.(action) === true;
    const one = app(asked);
    await flush();
    const stop = waitForModel(one.context, { textContent: '' }, () => { });
    return Object.assign(one, {
        stop, why: () => whySentBack(one.context), stage: () => one.tray.stage('main'),
        pick: async () => { settle = askForModel(one.context, one.adapter.model, one.adapter.model.current().model, 'qwen', { button: 'pick', beside: false }); await flush(); },
        /** The broker's answer to the choice alone: what else is held still is. */
        choose: async (isTaken) => {
            asked.other = () => isTaken ? { result: 'model', model: { ...MODEL, chosen: 'qwen' } } : { result: 'refused', reason: 'bad_request' };
            one.letGo(action => action.action === 'set_model');
            asked.other = action => action.action === 'read_model' ? { result: 'model', model: MODEL } : undefined;
            await settle;
            await flush();
        },
    });
}
/** What a message with files waits for once it's sent, how it's brought there, and what ends that wait. */
const WAITS = [
    ['files', 'a.txt', { holds: action => action.action === 'begin_file_in' }, one => one.letGo(action => action.action !== 'set_model')],
    ['answer', 'a.txt', { isLong: true }, one => { one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'answer', author: 'agent', text: 'Done.' }); one.tell({ kind: 'agent_status', state: 'idle', detail: '' }); }],
    ['secret', 'secret.txt', {}, one => one.tray.anyway()],
];
/** A message with a file sent while a choice is on its way, as far as `stage`. */
async function sentFor(stage, name, options) {
    const one = await choosing(options);
    if (stage === 'answer') {
        one.delivery.enqueue('main', 'Earlier', []);
        await flush();
    }
    one.tray.add('main', [file(name)]);
    await one.pick();
    one.send('For qwen');
    await flush();
    assert.equal(one.stage(), stage);
    return one;
}
const messages = one => one.order.filter(said => said.startsWith('message ') && said !== 'message Earlier');
test('a message with a file is for the model chosen as Send was pressed: not taken, it isn\'t sent, whatever it still waits for', async () => {
    for (const [stage, name, options, end] of WAITS) {
        const one = await sentFor(stage, name, options);
        await one.choose(false);
        assert.deepEqual([messages(one), one.ui.draft, one.stage()], [[], 'For qwen', null], stage);
        assert.match(one.why(), /^Your message is back here, unsent: your change of model wasn’t confirmed\. /u);
        assert.deepEqual([one.toasts.length, one.tray.stop('main')], [1, null], 'said once');
        // One that wasn't in is beside its message again; one that was is in.
        assert.deepEqual([one.names(), one.files.length], stage === 'files' ? [['a.txt'], 0] : [[], 1]);
        end(one);
        await flush();
        assert.deepEqual([messages(one), one.ui.draft], [[], 'For qwen'], `${stage}: nor once that's over`);
        // Sent again, it's for the model there is.
        if (!one.send('For qwen'))
            one.delivery.enqueue('main', 'For qwen', []);
        await flush();
        end(one);
        await flush();
        assert.deepEqual(messages(one), ['message For qwen'], stage);
        one.stop();
    }
});
test('taken, a message with a file goes once, when what it waits for is over', async () => {
    for (const [stage, name, options, end] of WAITS)
        for (const isFirst of [true, false]) {
            const one = await sentFor(stage, name, options);
            if (isFirst)
                await one.choose(true);
            else {
                end(one);
                await flush();
            }
            assert.deepEqual([messages(one), one.why()], [[], null], stage);
            if (isFirst) {
                end(one);
                await flush();
            }
            else
                await one.choose(true);
            assert.deepEqual([messages(one), one.ui.draft], [['message For qwen'], ''], stage);
            one.stop();
        }
});
test('a message with a file sent before the choice, or for one that was taken, isn\'t held back by another\'s end', async () => {
    const [[, , options, end]] = WAITS;
    for (const isTaken of [null, true]) {
        const one = await choosing(options);
        one.tray.add('main', [file('a.txt')]);
        if (isTaken === true)
            await one.pick();
        one.send('Meant for now');
        await flush();
        if (isTaken === true)
            await one.choose(true);
        // Another choice, not taken, whether the message is still in its box or in the outbox by then.
        await one.pick();
        if (isTaken === true) {
            end(one);
            await flush();
            assert.deepEqual([messages(one), one.ui.draft, one.delivery.count('main')], [[], '', 1], 'it waits for that one too');
        }
        await one.choose(false);
        end(one);
        await flush();
        assert.deepEqual([messages(one), one.ui.draft, one.why()], [['message Meant for now'], '', null]);
        one.stop();
    }
});
test('files alone go on whatever becomes of the choice', async () => {
    const [[, , options, end]] = WAITS;
    const one = await choosing(options);
    one.tray.add('main', [file('a.txt')]);
    await one.pick();
    one.send('');
    await flush();
    await one.choose(false);
    assert.deepEqual([one.stage(), one.why()], ['files', null]);
    end(one);
    await flush();
    assert.deepEqual([one.order, one.names()], [['begin a.txt', 'placed a.txt'], []]);
    one.stop();
});
test('one in the outbox and one with a file come back together, in order, and the owner is told once wherever they are', async () => {
    const [[, , options]] = WAITS;
    for (const [route, told] of [['chat', 1], ['feed', 2]]) {
        const one = await choosing(options);
        await one.pick();
        one.delivery.enqueue('main', 'First', []);
        one.tray.add('main', [file('a.txt')]);
        one.send('Second');
        one.ui.route = route;
        await flush();
        await one.choose(false);
        assert.deepEqual([one.ui.draft, one.names(), messages(one), one.delivery.count('main'), one.toasts.length], ['First\n\nSecond', ['a.txt'], [], 0, told]);
        assert.match(one.why(), /change of model/u);
        // With a file alone, on another page, the owner is told of it as well.
        one.toasts.length = 0;
        await one.pick();
        one.send('Third');
        await flush();
        await one.choose(false);
        assert.deepEqual([one.toasts.length, one.toasts.includes('Your message wasn’t sent. It’s in its message box, with why.')], [told, route !== 'chat']);
        one.stop();
    }
});
test('a message with a file sent before all that was kept is in waits for that, and an old start in it stops nothing', async () => {
    for (const isSince of [false, true]) {
        const one = app({ missed: 2 });
        one.tray.add('main', [file('a.txt')]);
        one.send('Look');
        await flush();
        const start = id => { one.tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author: 'system', text: 'New conversation. The agent is given nothing said before this.' }); };
        start('old');
        await flush();
        assert.deepEqual([one.order, one.ui.draft, one.tray.stage('main')], [[], 'Look', 'connection'], 'more is to come');
        one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'said', author: 'agent', text: 'Hello.' });
        // Another one, once that's in, did come since.
        if (isSince)
            start('since');
        await flush();
        assert.deepEqual([one.order.at(-1), one.ui.draft], isSince ? ['placed a.txt', 'Look'] : ['message Look', '']);
        assert.match(whySentBack(one.context) ?? '', isSince ? /may be in another conversation now/u : /^$/u);
    }
});
test('words that come back above a message with a file hold it back too, and say so', async () => {
    const one = await choosing({ isLong: true });
    one.context.tray = one.tray;
    one.delivery.enqueue('main', 'Earlier', []);
    await flush();
    await one.pick();
    one.delivery.enqueue('main', 'For mine', []);
    await flush();
    one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'theirs', author: 'system', text: 'New conversation. The agent is given nothing said before this.' });
    one.tray.add('main', [file('a.txt')]);
    one.send('For theirs');
    await flush();
    assert.equal(one.stage(), 'answer');
    one.toasts.length = 0;
    await one.choose(true);
    assert.deepEqual([messages(one), one.ui.draft, one.stage(), one.tray.stop('main')], [[], 'For mine\n\nFor theirs', null, null]);
    assert.equal(one.why(), 'Your message is back here, unsent: the chat may be in another conversation now than when you sent it. What was on its way from this box wasn’t sent either.');
    assert.equal(one.toasts.length, 1, 'of the choice alone');
    one.stop();
});
test('a message with a file sent after a new conversation is asked for goes into it, and says no more why it was back', async () => {
    const notice = (one, id) => { one.tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author: 'system', text: 'New conversation. The agent is given nothing said before this.' }); return flush(); };
    for (const isElsewhere of [false, true]) {
        const one = await choosing({ holds: action => action.action === 'begin_file_in' });
        one.context.tray = one.tray;
        await one.pick();
        one.delivery.enqueue('main', 'Look at it', []);
        void conversationsFor(one.context, { start: () => Promise.resolve({ ok: true, message: '' }) }).start('main');
        assert.match(one.why(), /new conversation/u);
        one.tray.add('main', [file('a.txt')]);
        one.send('Look at it');
        await flush();
        assert.deepEqual([one.stage(), one.why()], ['files', null], 'on its way, it isn\'t back');
        await notice(one, 'new-1');
        assert.equal(one.stage(), 'files');
        // Another one, not asked for here, is none it was sent for.
        if (isElsewhere)
            await notice(one, 'new-2');
        one.letGo(action => action.action !== 'set_model');
        await one.choose(true);
        assert.deepEqual([messages(one), one.ui.draft, one.tray.stop('main')], isElsewhere ? [[], 'Look at it', null] : [['message Look at it'], '', null]);
        assert.match(one.why() ?? '', isElsewhere ? /more than one new conversation/u : /^$/u);
        one.stop();
    }
});
/** What went to the side chat. */
const aside = one => one.order.filter(said => said.startsWith('chat-taxes '));
const whyAside = one => whySentBack({ delivery: one.delivery, ui: { chatId: 'chat-taxes', draft: one.drafts.get('chat-taxes') ?? '', attachmentNames: [] } });
/** `Sum these`, sent in a side chat while a file waits for the owner's word and a choice of a model is on its way. */
async function sentAside() {
    const one = await choosing({ side: 'chat-taxes' });
    one.tray.add('main', [file('secret.txt')]);
    one.send('');
    await flush();
    await one.pick();
    one.delivery.enqueue('chat-taxes', 'Sum these', []);
    await flush();
    assert.deepEqual([aside(one), one.tray.asker('main'), one.tray.waits('chat-taxes')], [[], 'outbox', 'secret']);
    return one;
}
test('a message in a side chat waits for both the word on a file and the choice of a model, and goes once, whichever comes first', async () => {
    for (const isWordFirst of [true, false]) {
        const one = await sentAside();
        for (const isWordNow of [isWordFirst, !isWordFirst]) {
            assert.deepEqual([aside(one), one.delivery.entries('chat-taxes')[0].phase], [[], 'queued']);
            if (isWordNow)
                one.tray.anyway();
            else
                await one.choose(true);
            await flush();
        }
        one.tray.step();
        await flush();
        assert.deepEqual([aside(one), one.ui.draft, one.drafts.size, one.stage(), one.delivery.hasUnsent], [['chat-taxes Sum these'], '', 0, null, false]);
        one.stop();
    }
});
test('the model not taken, a side chat\'s message is back in its own box, and nothing is asked in the main one for it', async () => {
    for (const isAllowed of [true, false]) {
        const one = await sentAside();
        if (isAllowed)
            one.tray.anyway();
        await flush();
        await one.choose(false);
        assert.deepEqual([aside(one), one.ui.draft, one.drafts.get('chat-taxes'), one.delivery.hasUnsent], [[], '', 'Sum these', false]);
        assert.match(whyAside(one), /change of model/u);
        assert.deepEqual([one.stage(), one.why()], [null, null]);
        // The word given stands, and one not given is still waited for.
        assert.equal(one.tray.waits('chat-taxes'), isAllowed ? null : 'secret');
        one.stop();
    }
});
test('a message with a file in the main chat and one in a side chat, for a model not taken, are each back in their own box', async () => {
    const one = await choosing({ side: 'chat-taxes', holds: action => action.action === 'begin_file_in' });
    one.context.tray = one.tray;
    one.tray.add('main', [file('a.txt')]);
    await one.pick();
    one.send('Look at it');
    one.delivery.enqueue('chat-taxes', 'Sum these', []);
    await flush();
    assert.equal(one.stage(), 'files');
    await one.choose(false);
    assert.deepEqual([one.ui.draft, one.names(), one.drafts.get('chat-taxes'), one.stage()], ['Look at it', ['a.txt'], 'Sum these', null]);
    assert.match(one.why(), /change of model wasn’t confirmed\. (?!.*on its way from this box)/u);
    assert.match(whyAside(one), /change of model/u);
    one.letGo(action => action.action !== 'set_model');
    await flush();
    assert.deepEqual([messages(one), aside(one)], [[], []]);
    one.stop();
});
const YES = 'Your message waits for your yes to a file';
/** An app whose message `words` went with `names`, up to where it waits. */
const sentWith = async (names, words = 'Read it', options = {}) => {
    const one = app(options);
    await flush();
    one.tray.add('main', names.map(name => file(name)));
    one.send(words);
    await flush();
    return one;
};
const awaited = one => one.tray.awaiting('main').map(each => each.name);
test('a file that waits for the owner’s yes stops the message about it, and after the yes the message goes', async () => {
    const one = await sentWith(['a.txt', 'waits-1.txt', 'waits-2.txt']);
    assert.deepEqual([one.tray.stage('main'), awaited(one), one.tray.asker('main'), one.tray.holdsBox('main'), one.ui.draft], ['yes', ['waits-1.txt', 'waits-2.txt'], null, true, 'Read it']);
    assert.deepEqual([one.order.at(-1), one.tray.sends('main'), one.tray.stop('main')], ['keeps waits-2.txt', [], null]);
    await one.inbox.answer('file-2', true);
    await flush();
    assert.deepEqual([one.tray.stage('main'), awaited(one)], ['yes', ['waits-2.txt']], 'one left still stops it');
    await one.inbox.answer('file-3', true);
    await flush();
    assert.deepEqual([one.order.slice(-3), one.tray.stage('main'), one.ui.draft, one.toasts], [['puts waits-1.txt', 'puts waits-2.txt', 'message Read it'], null, '', []]);
    // They were allowed as they waited: nothing asks about them again, nor tells the broker again.
    assert.deepEqual([one.told, one.tray.waits('main'), one.send('And now?')], [[], null, false]);
});
test('with a file not given the message stays in its box and says so; sent again, it goes', async () => {
    for (const [last, state, stop] of [[false, 'let_go', 'ungiven'], [true, 'let_go', 'ungiven'], [false, 'unconfirmed', 'unconfirmed']]) {
        const one = await sentWith(['waits-1.txt', 'waits-2.txt']);
        one.settle(one.waits[0], false, state);
        await flush();
        assert.deepEqual([one.tray.stage('main'), one.tray.stop('main')], ['yes', null], 'the other is answered for first');
        one.settle(one.waits[0], last);
        await flush();
        assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), one.ui.draft, one.toasts.length], [null, stop, 'Read it', 1]);
        assert.ok(!one.order.includes('message Read it'));
        assert.deepEqual(one.tray.unsent(), [{ chatId: 'main', why: stop }], 'nobody pressed No here');
        assert.equal(one.send('Read it'), false, 'asked nothing more');
        assert.deepEqual(one.tray.unsent(), [], 'sent since');
    }
    // One nobody knows the end of stops it too: it's in no list, and nothing said why. Nor does the app say that it wasn't given.
    const gone = await sentWith(['waits-1.txt']);
    gone.waits.length = 0;
    await gone.inbox.refresh();
    await flush();
    assert.deepEqual([gone.tray.stop('main'), gone.ui.draft], ['unconfirmed', 'Read it']);
});
test('a message a file stopped is among what needs the owner till it’s sent, unless it was their own no, said here', async () => {
    const own = await sentWith(['waits-1.txt', 'waits-2.txt']);
    await own.inbox.answer('file-1', true);
    await own.inbox.answer('file-2', false);
    await flush();
    assert.deepEqual([own.tray.stop('main'), own.tray.unsent()], ['ungiven', []]);
    // The seven days are over, or it was a no in another window; the next one the owner's own no again.
    const one = await sentWith(['waits-1.txt']);
    one.settle(one.waits[0], false);
    await flush();
    assert.deepEqual(unsentMessages(one), [{ id: 'unsent-main', chatId: 'main', title: 'Your message hasn’t been sent', detail: 'The agent wasn’t given the file, so your message hasn’t been sent. It’s still in its box.' }]);
    one.tray.add('main', [file('waits-2.txt')]);
    one.send('Read it');
    await flush();
    await one.inbox.answer('file-2', false);
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.tray.unsent()], ['ungiven', []]);
    const lost = await sentWith(['waits-1.txt']);
    lost.settle(lost.waits[0], false, 'unconfirmed');
    await flush();
    assert.equal(unsentMessages(lost)[0].detail, 'It isn’t known whether the agent got the file, so your message hasn’t been sent. The Library, under Given to the agent, lists what it has.');
});
test('once the owner empties the box or changes its words, nothing is said of the message that was stopped', async () => {
    const stopped = async (state) => {
        const one = await sentWith(['waits-1.txt']);
        one.settle(one.waits[0], false, state);
        await flush();
        assert.equal(unsentMessages(one).length, 1);
        return one;
    };
    for (const state of ['let_go', 'unconfirmed'])
        for (const words of ['', 'Something else']) {
            const one = await stopped(state);
            one.ui.draft = ' Read it ';
            assert.notEqual(one.tray.stop('main'), null, 'the same words');
            one.ui.draft = words;
            assert.deepEqual([one.tray.stop('main'), unsentMessages(one)], [null, []]);
            // Nor again, whatever is written next: seen by the page, or by a step alone.
            one.ui.draft = 'Read it';
            assert.deepEqual([one.tray.stop('main'), unsentMessages(one)], [null, []]);
            const two = await stopped(state);
            two.ui.draft = words;
            two.tray.step();
            two.ui.draft = 'Read it';
            assert.equal(two.tray.stop('main'), null);
        }
    // A file that failed is still beside the box, and said to be: not that these words were sent.
    const failed = app({ begin: () => FULL });
    failed.tray.add('main', [file('a.txt')]);
    failed.send('Read it');
    await flush();
    failed.ui.draft = 'Something else';
    assert.deepEqual([failed.tray.stop('main'), unsentMessages(failed)], ['failed', []]);
});
test('a yes whose answer was lost: the message waits till Hatchling says, and never says that the agent wasn’t given the file', async () => {
    for (const [now, ends] of [
        [one => { one.files.push('0009-waits-1.txt'); one.waits.length = 0; }, one => assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), one.ui.draft, unsentMessages(one).length, one.toasts], [null, 'unconfirmed', 'Read it', 1, ['It isn’t known whether the agent got the file, so your message hasn’t been sent. The Library, under Given to the agent, lists what it has.']])],
        [() => undefined, one => assert.deepEqual([one.tray.stage('main'), awaited(one), one.tray.unsettled('main'), one.tray.stop('main')], ['yes', ['waits-1.txt'], [], null])],
    ]) {
        const one = await sentWith(['waits-1.txt'], 'Read it', { isHeld: action => action.action === 'answer_file' });
        const said = one.inbox.answer('file-1', true);
        await flush();
        now(one);
        one.drop();
        await said;
        await flush();
        assert.deepEqual([one.tray.stage('main'), awaited(one), one.tray.unsettled('main').map(each => each.name), one.tray.stop('main'), one.toasts], ['yes', [], ['waits-1.txt'], null, []]);
        assert.equal(trayProgress(one), 'Hatchling hasn’t said yet what came of your answer for your file. Your message waits until it does.');
        one.reconnect();
        await flush();
        ends(one);
        // A loss after that changes nothing of it.
        const was = [one.tray.stage('main'), one.tray.stop('main'), awaited(one)];
        one.drop();
        await flush();
        assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), awaited(one)], was);
    }
});
test('a file that waits again after an answer nobody heard of is asked about again, wherever the owner is', async () => {
    const one = await sentWith(['waits-1.txt'], 'Read it', { isHeld: action => action.action === 'answer_file' });
    const said = one.inbox.answer('file-1', true);
    await flush();
    one.ui.route = 'library';
    one.drop();
    await said;
    await flush();
    assert.deepEqual(one.toasts, [], 'nothing is asked while nobody knows');
    one.reconnect();
    await flush();
    assert.deepEqual([one.toasts.length, one.toasts[0]?.startsWith(YES)], [1, true]);
});
test('a file the broker said it put is no longer waited for, though its own event never came', async () => {
    const one = await sentWith(['waits-1.txt'], 'Read it', { word: () => { one.waits.length = 0; return { result: 'file_answered', upload_id: 'file-1', give: true }; } });
    await one.inbox.answer('file-1', true);
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.tray.stop('main'), one.order.at(-1)], [null, null, 'message Read it']);
});
test('a file in by the answer alone has the message wait for the run that’s going, as its own event would', async () => {
    const one = await sentWith(['waits-1.txt'], 'Read it', { word: () => { one.waits.length = 0; return { result: 'file_answered', upload_id: 'file-1', give: true }; } });
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    await one.inbox.answer('file-1', true);
    await flush();
    assert.deepEqual([one.inbox.held('file-1').state, one.tray.stage('main'), one.order.includes('message Read it')], ['given', 'answer', false]);
    one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
    await flush();
    assert.deepEqual([one.tray.stage('main'), one.order.at(-1)], [null, 'message Read it']);
    // The run was told of it: the next message waits for nothing.
    one.tell({ kind: 'agent_status', state: 'working', detail: '' });
    assert.deepEqual([one.inbox.untold('main'), one.send('And now?')], [[], false]);
});
test('while a file waits everything else goes on: a call, what’s pressed, and messages in other chats', async () => {
    const one = await sentWith(['waits-1.txt'], 'Read it', { side: 'chat-2' });
    assert.deepEqual([one.tray.waits('main'), one.tray.stops('main', true), one.tray.stops('main', false), one.tray.stops('chat-2', false)], [null, null, null, null]);
    one.delivery.enqueue('chat-2', 'Taxes?', []);
    await flush();
    assert.ok(one.order.includes('chat-2 Taxes?'));
    assert.deepEqual([one.tray.stage('main'), one.toasts], ['yes', []]);
});
test('files sent in another chat that takes them meanwhile are asked to wait for the same answer', async () => {
    const one = await sentWith(['waits-1.txt'], 'Read it', { side: 'chat-2' });
    one.inbox.takes = () => true;
    assert.equal(one.tray.send('chat-2', 'Words alone'), false, 'they aren’t about the file in the main chat');
    one.tray.add('chat-2', [file('b.txt')]);
    assert.equal(one.tray.send('chat-2', 'And this'), true);
    assert.deepEqual([one.tray.stop('chat-2'), one.tray.stage('main')], ['asked', 'yes']);
    assert.ok(!one.order.some(each => each.includes('b.txt')));
});
test('the owner can have the message go without the file, which waits on', async () => {
    const one = await sentWith(['waits-1.txt']);
    one.tray.without();
    await flush();
    assert.deepEqual([one.order.at(-1), one.tray.stage('main'), one.inbox.waiting().length], ['message Read it', null, 1]);
    assert.equal(one.send('Another'), false, 'nor does the next one wait for it');
    one.tray.without();
    assert.equal(one.inbox.waiting().length, 1, 'with nothing waiting it does nothing');
});
test('held back, the message waits for the same yes when it’s sent again; answered for meanwhile, it just goes', async () => {
    for (const [give, isIn] of [[null, false], [true, true], [false, false]]) {
        const one = await sentWith(['waits-1.txt']);
        one.tray.hold();
        assert.deepEqual([one.tray.stage('main'), one.ui.draft, one.tray.stop('main')], [null, 'Read it', null]);
        if (give !== null)
            one.settle(one.waits[0], give);
        await flush();
        assert.equal(one.send('Read it, please'), give === null);
        assert.equal(one.tray.stage('main'), give === null ? 'yes' : null);
        assert.equal(one.inbox.given('file-1') !== undefined, isIn);
    }
});
test('sent without words, a file that waits asks for no message, and the next one is about it', async () => {
    const one = await sentWith(['waits-1.txt'], '');
    assert.deepEqual([one.tray.stage('main'), one.inbox.waiting().length], [null, 1]);
    assert.equal(one.send('What’s in it?'), true);
    assert.deepEqual(awaited(one), ['waits-1.txt']);
    one.settle(one.waits[0], true);
    await flush();
    assert.equal(one.order.at(-1), 'message What’s in it?');
});
test('one that’s heard to wait only later stops the next message as well', async () => {
    const one = await sentWith(['b.txt'], 'Read it', { end: () => ({ result: 'file_in_refused', reason: { refusal: 'unknown' } }) });
    assert.deepEqual([one.tray.stage('main'), one.tray.stop('main')], [null, 'failed']);
    const late = { upload_id: 'file-1', name: 'b.txt', bytes: 3, since: 1790000000 };
    one.waits.push(late);
    await one.inbox.refresh();
    await flush();
    assert.deepEqual([one.tray.sends('main'), one.tray.stop('main'), one.send('Read it')], [[], null, true]);
    assert.deepEqual(awaited(one), ['b.txt']);
});
test('a file from before the page was opened holds no message, and can still be answered for', async () => {
    const one = app();
    await flush();
    one.waits.push({ upload_id: 'file-old', name: 'waits.txt', bytes: 3, since: 1790000000 });
    await one.inbox.refresh();
    assert.equal(one.inbox.waiting().length, 1);
    assert.equal(one.send('Hello'), false);
    assert.equal((await one.inbox.answer('file-old', false)).ok, true);
});
test('the owner is told of the yes a message waits for when they aren’t looking at its chat, and only then', async () => {
    const one = app();
    await flush();
    one.tray.add('main', [file('waits-1.txt')]);
    one.send('Read it');
    one.ui.route = 'memory';
    await flush();
    assert.deepEqual(one.toasts, [`${YES}, in the chat. The agent can’t reach the file until then.`]);
    assert.equal(waitingMessage({ tray: one.tray }).title, YES);
});
test('a file in the inbox that holds a secret is asked about first, then the yes to one that waits', async () => {
    const one = await sentWith(['secret-1.txt', 'waits-2.txt']);
    assert.deepEqual([one.tray.stage('main'), awaited(one)], ['secret', []]);
    one.tray.anyway();
    await flush();
    assert.deepEqual([one.tray.stage('main'), awaited(one)], ['yes', ['waits-2.txt']]);
    // Another comes in with a secret meanwhile, and is taken out: that's what's told of, not the one that waits.
    one.tell({ kind: 'file_in', chat_id: 'local', message_id: 'file-7', name: 'k.txt', placed_as: '0007-k.txt', bytes: 3, holds_secret: true });
    one.files.push('0007-k.txt');
    await flush();
    assert.equal(one.tray.stage('main'), 'secret');
    one.tray.anyway();
    await flush();
    assert.equal(one.tray.stage('main'), 'yes');
    one.settle(one.waits[0], true);
    await flush();
    assert.equal(one.order.at(-1), 'message Read it');
});
