// The files beside a message, and their going with it (#612): over the live
// adapter, its outbox and a stand-in broker that keeps the order of what it's
// told. Files first, then the message; what stops the files stops it.
import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.requestAnimationFrame = () => 0;
// The app's waits for an answer don't keep the test going once it's done.
const realTimeout = globalThis.setTimeout;
globalThis.setTimeout = (...given) => realTimeout(...given).unref();
const { LiveAdapter } = await import('../../dist/app/adapters/live/adapter.js');
const { SAMPLE_WELCOME } = await import('../../dist/app/adapters/live/fixtures.js');
const { ChatDelivery } = await import('../../dist/app/features/chat/delivery.js');
const { trayFor } = await import('../../dist/app/features/chat/file-in.js');
const flush = async () => {
    for (let turn = 0; turn < 60; turn++)
        await new Promise(resolve => setImmediate(resolve));
};
const file = (name, words = 'abc') => new File([words], name);
/** A live app, as far as its composer, over a broker that answers as `options` say. */
function app(options = {}) {
    const order = [], toasts = [], held = [], inbox = [];
    let handlers, seq = 0, uploads = 0, upload, said;
    const deliver = frame => handlers.received(JSON.stringify(frame));
    const tell = body => deliver({ type: 'event', seq: ++seq, ts: '2026-12-22T09:00:00Z', body });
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
                order.push(`placed ${upload.name}`);
                inbox.push(placed.placed_as);
                tell({ kind: 'file_in', ...placed });
                return { result: 'file_in_placed', upload_id: upload.id, file: placed };
            }
            case 'remove_inbox_file':
                inbox.splice(inbox.indexOf(action.name), 1);
                return { result: 'inbox_file_removed', name: action.name };
            case 'list_inbox':
                return { result: 'inbox', files: inbox.map(name => ({ name, bytes: 3 })) };
            case 'send_message':
                if (options.message?.() !== undefined)
                    return options.message();
                order.push(`message ${action.text}`);
                said = `msg-${order.length}`;
                if (options.isLate !== true)
                    begin();
                return { result: 'message_accepted', message_id: said };
            default:
                return { result: 'refused', reason: 'unavailable' };
        }
    };
    const reply = frame => deliver({ type: 'action_result', request_id: frame.request_id, result: answer(frame.action) });
    const adapter = new LiveAdapter({
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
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
    const open = () => {
        handlers.opened();
        deliver(SAMPLE_WELCOME);
    };
    open();
    const delivery = new ChatDelivery(adapter, () => { });
    const ui = { route: 'chat', chatId: 'main', draft: '' };
    const drafts = new Map();
    const saved = chatId => drafts.get(chatId) ?? '';
    const context = {
        ui, delivery, toast: message => toasts.push(message), endOfChat() { },
        get state() { return adapter.getSnapshot(); },
        completeQueuedDraft: (chatId, text) => {
            if (chatId === ui.chatId)
                ui.draft = ui.draft.trim() === text ? '' : ui.draft;
            else if (saved(chatId).trim() === text)
                drafts.delete(chatId);
        },
    };
    const tray = trayFor(context, adapter.inbox, saved, () => { });
    adapter.subscribe(() => tray.step());
    delivery.subscribe(() => tray.step());
    return {
        adapter, delivery, tray, ui, order, toasts, drafts, held, tell, files: inbox, inbox: adapter.inbox,
        /** The page opened again over the same broker: nothing's left of what the last one kept. */
        again: () => trayFor(context, adapter.inbox, saved, () => { }),
        /** Answers what was held, and holds nothing more. */
        go: () => {
            options.isHeld = undefined;
            held.splice(0).forEach(reply);
        },
        drop: () => handlers.closed('The network went away.'),
        reconnect: () => { void adapter.chatSession.reconnect(); open(); },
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
    assert.equal(one.send('Read it'), false, 'the message goes by itself');
    await flush();
    assert.deepEqual(one.order, ['begin a.txt']);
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
    one.tray.add('main', [file('a.txt')]);
    one.send('First words');
    one.ui.draft = 'First words\nAbout this post';
    await flush();
    one.go();
    await flush();
    assert.deepEqual([one.tray.stop('main'), one.ui.draft, one.order.at(-1)], ['changed', 'First words\nAbout this post', 'placed a.txt']);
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
        assert.deepEqual([one.send('With a file'), one.tray.stop('main')], [true, 'blocked']);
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
    assert.deepEqual([one.tray.stage('main'), one.delivery.entries('main')[0].phase === 'queued'], [null, false], 'it’s let go on');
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
            one.tray.moved('other');
            assert.equal(one.tray.stage('main'), 'answer', 'another chat’s is no matter');
            one.tray.moved('main');
        }
        else
            one.tell({ kind: 'chat_message', chat_id: 'local', message_id: 'new-1', author: 'system', text: 'New conversation. The agent is given nothing said before this.' });
        one.tell({ kind: 'agent_status', state: 'idle', detail: '' });
        await flush();
        assert.deepEqual([one.tray.stop('main'), one.ui.draft, one.order.at(-1), one.toasts], ['conversation', 'Read it', 'placed a.txt', ['You asked for a new conversation, so your message hasn’t been sent. It’s still here.']]);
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
        assert.ok(one.toasts.every(words => /waits in the chat for your word/u.test(words)));
    }
});
