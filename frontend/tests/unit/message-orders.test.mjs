// A message that waits, for a choice of a model or for its file, while
// conversations are started here and on another device: every order of up to
// five or six things that may happen, and of some more after a longer start,
// over the whole live adapter, the outbox and the files beside a message. What the app is told is all it may go by, and it's
// held to exactly that (`fitOf` in `conversations.ts`); a stand-in broker
// knows which conversation is truly open, so the orders the app can't tell
// apart are found as well, and written down below.
import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.requestAnimationFrame = () => 0;
const { LiveAdapter } = await import('../../dist/app/adapters/live/adapter.js');
const { SAMPLE_WELCOME } = await import('../../dist/app/adapters/live/fixtures.js');
const { ChatDelivery } = await import('../../dist/app/features/chat/delivery.js');
const { trayFor } = await import('../../dist/app/features/chat/file-in.js');
const { conversationsFor, waitForModel, whySentBack } = await import('../../dist/app/features/chat/model-wait.js');
const { askForModel, SETTLED_MS } = await import('../../dist/app/features/settings/model-asking.js');
const MODEL = { endpoint: 'http://127.0.0.1:11434/v1', configured: 'gemma4:12b', available: ['gemma4:12b', 'qwen'], server: 'first', servers: [] };
/** Lets all that's been answered be heard: nothing here waits for more than that. */
const settle = async () => {
    for (let turn = 0; turn < 30; turn++)
        await Promise.resolve();
};
/** A live app, a broker that answers all but what an order is about at once, and which conversation is open there. `isComing`: what was kept, an old start in it, is still to come. */
async function begin(kind, isComing) {
    const isWithFile = kind !== 'words', starts = [], answers = [], notices = [], reached = [];
    let handlers, seq = 0, open = isComing ? 'old' : 'first', made = 0, choice, ended;
    const deliver = frame => { handlers.received(JSON.stringify(frame)); };
    const tell = body => { deliver({ type: 'event', seq: ++seq, ts: '2026-12-23T09:00:00Z', body }); };
    const reply = (frame, result) => { deliver({ type: 'action_result', request_id: frame.request_id, result }); };
    const placed = { chat_id: 'local', message_id: 'file-1', name: 'a.txt', placed_as: '0001-a.txt', bytes: 3, holds_secret: false };
    const answer = (frame) => {
        const { action } = frame;
        switch (action.action) {
            case 'new_conversation': return void starts.push(frame);
            case 'set_model': return void (choice = frame);
            case 'read_model': return reply(frame, { result: 'model', model: MODEL });
            case 'begin_file_in': return reply(frame, { result: 'file_in_begun', upload_id: 'file-1', part_bytes: 1024 });
            case 'file_in_part': return reply(frame, { result: 'file_in_part_taken', upload_id: action.upload_id, seq: action.seq });
            case 'end_file_in':
                ended = () => {
                    tell({ kind: 'file_in', ...placed });
                    reply(frame, { result: 'file_in_placed', upload_id: 'file-1', file: placed });
                };
                return kind === 'file' ? undefined : ended();
            case 'send_message':
                reached.push(open);
                return reply(frame, { result: 'message_accepted', message_id: `m-${reached.length}` });
            default: return reply(frame, { result: 'refused', reason: 'unavailable' });
        }
    };
    const adapter = new LiveAdapter({
        connect: given => { handlers = given; }, close() { }, wait: () => () => undefined,
        send: text => {
            const frame = JSON.parse(text);
            if (frame.type === 'action')
                queueMicrotask(() => answer(frame));
        },
    }, 'test-ui');
    handlers.opened();
    deliver({ ...SAMPLE_WELCOME, ...isComing ? { kept_to: 2 } : {} });
    await settle();
    const delivery = new ChatDelivery(adapter, () => { });
    const ui = { route: 'chat', chatId: 'main', draft: '', attachmentNames: [] };
    let back = 0;
    const ctx = {
        ui, delivery, model: adapter.model, toast() { }, endOfChat() { }, completeQueuedDraft: () => { ui.draft = ''; },
        recoverComposer: (_, text) => {
            back++;
            ui.draft = text;
        },
        get state() { return adapter.getSnapshot(); },
    };
    const tray = trayFor(ctx, adapter.inbox, () => '', () => { });
    ctx.tray = tray;
    const stops = [adapter.subscribe(() => tray.step()), delivery.subscribe(() => tray.step()), waitForModel(ctx, { textContent: '' }, () => { })];
    const conversations = conversationsFor(ctx, adapter.conversations);
    /** Starts one at the broker: its notice goes the chat's way, by itself. */
    const start = (by) => {
        open = `${by}-${++made}`;
        notices.push(open);
        return open;
    };
    const tellStart = id => { tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author: 'system', text: 'New conversation. The agent is given nothing said before this.' }); };
    const does = {
        history: () => {
            tellStart('old');
            tell({ kind: 'chat_message', chat_id: 'local', message_id: 'said', author: 'agent', text: 'Hello.' });
        },
        choose: () => { void askForModel(ctx, adapter.model, adapter.model.current().model, 'qwen', { button: 'pick', beside: false }); },
        new: () => { void conversations.start('main'); },
        starts: () => { answers.push([starts.shift(), true, start('ours')]); },
        refuses: () => { answers.push([starts.shift(), false, null]); },
        answer: () => {
            const [frame, isStarted] = answers.shift();
            reply(frame, isStarted ? { result: 'conversation_started', chat_id: 'local' } : { result: 'refused', reason: 'unavailable' });
        },
        other: () => { start('theirs'); },
        notice: () => { tellStart(notices.shift()); },
        send: () => {
            if (isWithFile)
                tray.add('main', [new File(['abc'], 'a.txt')]);
            ui.draft = 'Hello';
            if (!tray.send('main', 'Hello')) {
                assert.equal(delivery.enqueue('main', 'Hello', []), true);
                ui.draft = '';
            }
        },
        taken: () => { reply(choice, { result: 'model', model: { ...MODEL, chosen: 'qwen' } }); },
        'not taken': () => { reply(choice, { result: 'refused', reason: 'bad_request' }); },
        'timed out': clock => { clock.tick(SETTLED_MS); },
        'file in': () => { ended(); },
    };
    return {
        does, reached, starts, answers, notices, back: () => back, box: () => ui.draft, why: () => whySentBack(ctx), holds: () => tray.holdsBox('main'), count: () => delivery.count('main'),
        close: () => {
            stops.forEach(stop => stop());
            delivery.dispose();
            adapter.dispose();
        },
    };
}
/** Every order of up to `most` things that has a message sent once while something's waited for: that begins with `choose`, or with the message itself where its file is what's waited for. `from`: how all of them start. With `isComing`, what was kept may come at any time, and nothing shows before it. */
function* orders(most, isChoice, from, isComing) {
    const after = (left, next) => ({
        pressed: left.pressed + (next === 'new'), others: left.others + (next === 'other'), asked: left.asked + (next === 'new') - (next === 'starts' || next === 'refuses'),
        answers: left.answers + (next === 'starts' || next === 'refuses') - (next === 'answer'), notices: left.notices + (next === 'starts' || next === 'other') - (next === 'notice'),
    });
    const go = function* (order, left) {
        if (order.includes('send') && (!isChoice || order.indexOf('choose') < order.indexOf('send')))
            yield order;
        if (order.length === most)
            return;
        for (const [next, may] of [
            ['choose', isChoice && !order.includes('choose')], ['send', !order.includes('send') && (!isChoice || order.includes('choose'))],
            ['new', left.pressed < 2], ['other', left.others < 2], ['starts', left.asked > 0], ['refuses', left.asked > 0], ['answer', left.answers > 0], ['notice', left.notices > 0 && (!isComing || order.includes('history'))], ['history', isComing && !order.includes('history')],
        ])
            if (may)
                yield* go([...order, next], after(left, next));
    };
    yield* go(from, from.reduce(after, { pressed: 0, others: 0, asked: 0, answers: 0, notices: 0 }));
}
/**
 * What's promised of `order`, by nothing but what the app was told in it: the
 * reason a message is back, or null where it's sent; and the conversation it
 * was written for, as the broker has it.
 */
function promised(order, end, isComing) {
    const presses = [], starts = [], answers = [], notices = [], shown = ['first'];
    let made = 0, message = null, history = isComing ? null : shown.length;
    /** How many starts show now: null while what was kept, whose starts are history, isn't in. */
    const now = () => history === null ? null : shown.length;
    for (const next of order)
        if (next === 'new') {
            // What waits as New is pressed is back at once, whatever comes after.
            if (message !== null)
                message.why ??= /a new conversation was asked for before it went/u;
            const press = { shown: now(), answer: null, makes: null };
            presses.push(press);
            starts.push(press);
        }
        else if (next === 'starts' || next === 'refuses') {
            const press = starts.shift();
            answers.push([press, next]);
            if (next === 'starts')
                notices.push(press.makes = `ours-${++made}`);
        }
        else if (next === 'answer') {
            const [press, said] = answers.shift();
            press.answer = said;
        }
        else if (next === 'other')
            notices.push(`theirs-${++made}`);
        else if (next === 'notice')
            shown.push(notices.shift());
        else if (next === 'history')
            history = shown.push('old');
        else if (next === 'send') {
            const last = presses.at(-1);
            // Answered, and shown or refused, New is over: what's written now is for the conversation in view.
            const isOver = last === undefined || last.answer === 'refuses' || (last.answer === 'starts' && shown.length > (last.shown ?? history ?? shown.length));
            message = { press: isOver ? null : last, shown: now(), sees: history === null ? 'old' : shown.at(-1), why: null };
        }
    const { press, why, sees } = message;
    const since = shown.length - ((press ?? message).shown ?? history);
    const refusal = end === 'not taken' || end === 'timed out' ? /your change of model wasn’t confirmed/u
        : press === null ? since === 0 ? null : /may be in another conversation now/u
            : press.answer === 'refuses' ? /isn’t confirmed\. Hatchling cannot start a new conversation right now/u
                : press.answer === null ? /hasn’t said yet/u
                    : since === 0 ? /doesn’t show in the chat yet/u : since > 1 ? /more than one new conversation/u : null;
    return { why: why ?? refusal, writtenFor: () => press === null ? sees : press.makes };
}
/** Does `order` in a new app, then `end`. */
async function done(kind, order, end, clock, isComing = false) {
    const one = await begin(kind, isComing);
    for (const next of [...order, end]) {
        one.does[next](clock);
        await settle();
    }
    return one;
}
/**
 * The three races that stay (#1445). In each of the first two, the app is told
 * the same in both orders, so it does the same, and the broker alone knows
 * which it was. The message of the last two goes into a conversation it wasn't
 * written for: another device's, and your own.
 */
const RACES = {
    'another device’s start is taken for ours, which hasn’t shown': [['choose', 'new', 'send', 'starts', 'answer', 'notice'], ['choose', 'new', 'send', 'other', 'starts', 'answer', 'notice'], 'ours'],
    'one from another device hasn’t shown as the message goes': [['choose', 'send'], ['choose', 'send', 'other'], 'theirs'],
    'the first of two asked for hasn’t shown as the second is refused': [null, ['choose', 'new', 'new', 'starts', 'refuses', 'answer', 'answer', 'send'], 'ours'],
};
test('three races stay, and a message goes though it may be for another conversation', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    for (const [race, [plain, other, into]] of Object.entries(RACES)) {
        for (const order of [plain, other].filter(each => each !== null)) {
            const one = await done('words', order, 'taken', t.mock.timers);
            assert.deepEqual([one.reached.length, one.back(), one.why()], [1, 0, null], race);
            if (order === other)
                assert.ok(one.reached[0].startsWith(into), race);
            // Of the two that started, the one that shows isn't the one that's open.
            assert.equal(one.notices.length, order === other ? 1 : 0, race);
            one.close();
        }
    }
});
for (const [kind, most, ends, from = [], isComing = false] of [
    ['words', 6, ['taken']], ['words', 5, ['not taken', 'timed out']], ['words and a file', 5, ['taken', 'not taken']], ['file', 5, ['file in']],
    ['words', 8, ['taken'], ['choose', 'new', 'send', 'starts', 'answer']], ['words', 8, ['taken'], ['choose', 'new', 'new', 'starts', 'refuses']],
    ['words', 5, ['taken'], [], true], ['words and a file', 5, ['taken'], [], true],
])
    test(`a message is sent at most once, only as promised, and else is back with why, in every order${from.length > 0 ? ` after ${from.join(', ')}` : isComing ? ' while what was kept is coming' : ''}: ${kind}, ${ends.join(' or ')}`, async (t) => {
        t.mock.timers.enable({ apis: ['setTimeout'] });
        let looked = 0, races = 0;
        for (const order of orders(most, kind !== 'file', from, isComing))
            for (const end of ends) {
                const name = `${order.join(', ')}, ${end}`;
                const one = await done(kind, order, end, t.mock.timers, isComing);
                const isLast = isComing && !order.includes('history');
                const { why, writtenFor } = promised(isLast ? [...order, 'history'] : order, end, isComing);
                if (isLast) {
                    // Nothing's sent, or back but for New, before what was kept is in.
                    assert.deepEqual([one.reached.length, one.why() === null], [0, why === null || !why.source.includes('asked for before')], name);
                    one.does.history();
                    await settle();
                }
                const [into] = one.reached;
                assert.deepEqual([one.reached.length, one.back() + one.box().length > 0, one.count(), one.holds()], why === null ? [1, false, 0, false] : [0, true, 0, false], name);
                if (why === null) {
                    assert.equal(one.why(), null, name);
                    // Into the one it was written for, but where a later start hasn't shown yet: the last two races.
                    const isRace = one.notices.length > 0 && one.notices.at(-1) !== writtenFor();
                    assert.equal(into === writtenFor(), !isRace, name);
                    races += Number(isRace);
                }
                else {
                    assert.match(one.why() ?? '', why, name);
                    assert.equal(one.box(), 'Hello', name);
                }
                // Nothing that comes after has it sent, or put back again.
                const was = [one.reached.length, one.back()];
                for (const [next, left] of [['starts', one.starts], ['answer', one.answers], ['notice', one.notices]])
                    while (left.length > 0) {
                        one.does[next]();
                        await settle();
                    }
                assert.deepEqual([one.reached.length, one.back()], was, name);
                one.close();
                looked++;
            }
        t.diagnostic(`${looked} orders, ${races} of them the last two races`);
    });
