// What the owner wrote in earlier conversations, over a fake client (WO-081):
// read a page at a time, searched, deleted, switched off and put in one file.
// What Hatchling didn't answer is never said to be done, and an answer that
// another overtook says nothing.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveSaid, messageOf, writtenOf } from '../../dist/app/adapters/live/said.js';
process.env.TZ = 'UTC';
/** A client that answers each request from a script, or as the test says when, and records it. */
class FakeClient {
    sent = [];
    listeners = [];
    state = { kind: 'reconnecting', detail: '' };
    constructor(answers) { this.answers = answers; }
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
// Noon, 2026-11-03, UTC.
const AT = 1793707200;
const kept = (id, text, extra = {}) => ({ id: `said/${id}`, at: AT, chat_id: 'local', text, ...extra });
const said = outcome => ({ kind: 'answered', result: { result: 'said', outcome } });
const listed = (messages, extra = {}) => said({ result: 'listed', on: true, messages, ...extra });
const first = (messages, extra = {}) => listed(messages, { count: messages.length, ...(messages.length ? { since: AT - 86400 } : {}), ...extra });
const LOST = { kind: 'unknown', detail: 'The connection closed before Hatchling answered. It may still have been received.' };
const REFUSED = { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } };
const flush = () => new Promise(resolve => setImmediate(resolve));
const surface = (answers = []) => {
    const client = new FakeClient(answers);
    const files = [];
    let changes = 0, serial = 0;
    const live = new LiveSaid(client, () => { changes++; }, () => `r${++serial}`, (parts, name) => files.push([name, parts.map(part => new TextDecoder().decode(part)).join('')]), () => AT);
    return { client, live, files, changes: () => changes, asked: () => client.sent.splice(0).map(({ action, op }) => { assert.equal(action, 'manage_said'); return op; }) };
};
/** The page is open, and `answers` came first: the rest are what a test asks. */
const open = async (...answers) => {
    const made = surface(answers);
    made.client.set('ready');
    await made.live.opened();
    made.asked();
    return made;
};
const system = { seq: 1, ts: '', body: { kind: 'chat_message', chat_id: 'local', message_id: 'n', author: 'system', text: 'Deleted the message you wrote.' } };
const words = live => live.found().messages.map(message => message.words);
test('a message reads as the page shows it, and as the file has it', () => {
    assert.deepEqual(messageOf(kept(7, 'Anselm has the wrench.')), { id: 'said/7', day: 'Nov 3, 2026', words: 'Anselm has the wrench.', isPasted: false, isCut: false, chatId: 'main' });
    assert.deepEqual(messageOf(kept(7, 'x', { chat_id: 'chat-2', pasted: true, cut: true })), { id: 'said/7', day: 'Nov 3, 2026', words: 'x', isPasted: true, isCut: true, chatId: 'chat-2' });
    assert.match(writtenOf(kept(7, 'Two\nlines.')), /^\n---- Nov 3, 2026, 12:00\sPM\n\nTwo\nlines\.\n$/u);
    assert.match(writtenOf(kept(7, 'x', { chat_id: 'chat-2', pasted: true, cut: true })), /PM · in a side chat · pasted, so perhaps someone else’s words · only its start and end were kept\n/u);
    // With more than one chat, each says its own, by the name the owner gave it.
    const chats = [{ id: 'chat-2', title: 'Taxes' }];
    assert.match(writtenOf(kept(7, 'x', { chat_id: 'chat-2' }), chats), /PM · in “Taxes”\n/u);
    assert.match(writtenOf(kept(7, 'x'), chats), /PM · in the main chat\n/u);
});
test('nothing is read until the page opens, and only while there’s a connection', async () => {
    const { live, client, asked } = surface([first([kept(2, 'b'), kept(1, 'a')])]);
    assert.deepEqual([live.listed(), live.detail(), live.keeping(), live.found(), live.wanted(), live.alike(), live.isDownloading(), live.isAny()], ['unread', '', null, null, '', null, false, false]);
    client.set('ready');
    live.observe(system);
    await flush();
    client.set('reconnecting');
    await live.opened();
    assert.deepEqual(asked(), [], 'not before it opens, nor without a connection');
    client.set('ready');
    await flush();
    assert.deepEqual(asked(), [{ op: 'list' }], 'read as the connection is there');
    client.set('ready');
    await flush();
    assert.deepEqual(asked(), [], 'once');
    assert.equal(live.listed(), 'read');
    assert.deepEqual(live.keeping(), { isOn: true, count: 2, since: 'Nov 2, 2026', isFull: false, isSomeUnread: false });
    assert.deepEqual([live.found().count, live.found().hasMore, live.found().find], [2, false, '']);
    assert.deepEqual(words(live), ['b', 'a']);
    assert.equal(live.isAny(), true);
});
test('what isn’t there is said: full, unreadable, off, none', async () => {
    const full = await open(first([kept(1, 'a')], { full: true, unread: true }));
    assert.deepEqual(full.live.keeping(), { isOn: true, count: 1, since: 'Nov 2, 2026', isFull: true, isSomeUnread: true });
    const none = await open(said({ result: 'listed', on: false, messages: [], count: null, since: null }));
    assert.deepEqual(none.live.keeping(), { isOn: false, count: 0, since: null, isFull: false, isSomeUnread: false });
    assert.equal(none.live.isAny(), false);
});
test('a list that couldn’t be read is never none: what was read stays, and an install that keeps none says so', async () => {
    const { live, client } = await open(first([kept(1, 'a')]), said({ result: 'failed' }), LOST, REFUSED, { kind: 'answered', result: { result: 'done' } }, said({ result: 'kept', on: true }), said({ result: 'off' }));
    for (const detail of [/couldn’t read what you’ve said\. Its log/u, /closed before Hatchling answered/u, /may not read or change/u, /something else/u, /something else/u]) {
        await live.retry();
        assert.equal(live.listed(), 'failed');
        assert.match(live.detail(), detail);
        assert.deepEqual(words(live), ['a']);
    }
    await live.retry();
    assert.deepEqual([live.listed(), live.keeping(), live.found()], ['off', null, null]);
    assert.equal(client.answers.length, 0);
});
test('a search asks for its words once, and counts apart from all there is', async () => {
    const { live, asked, client } = await open(first([kept(2, 'b'), kept(1, 'a wrench')]), first([kept(1, 'a wrench')], { count: 1 }), first([kept(2, 'b'), kept(1, 'a wrench')]));
    await live.find('  wrench ');
    await live.find('wrench');
    assert.deepEqual(asked(), [{ op: 'list', find: 'wrench' }]);
    assert.deepEqual([live.wanted(), live.found().find, live.found().count, live.keeping().count], ['wrench', 'wrench', 1, 2]);
    await live.opened();
    assert.deepEqual(asked(), [{ op: 'list' }], 'opened again, nothing is looked for');
    // Never counted before: how many there are in all isn't known.
    const fresh = surface([first([kept(1, 'a')])]);
    await fresh.live.find('a');
    assert.equal(fresh.live.keeping().count, null);
    assert.equal(fresh.live.isAny(), false);
    assert.equal(client.answers.length, 0);
});
test('an answer that a later search overtook says nothing', async () => {
    const { live, client } = await open(first([]));
    const waits = [];
    client.request = () => new Promise(resolve => waits.push(resolve));
    const slow = live.find('wrench'), quick = live.find('diary');
    waits[1](first([kept(3, 'diary')]));
    await quick;
    waits[0](first([kept(1, 'wrench')]));
    await slow;
    assert.deepEqual([live.found().find, words(live)], ['diary', ['diary']]);
    // Nor does one that's overtaken while it reads further down.
    client.request = async () => first([kept(3, 'c')], { count: 2, next: 'said/3' });
    await live.retry();
    client.request = async () => listed([kept(2, 'b')]);
    await live.more();
    waits.length = 0;
    client.request = () => new Promise(resolve => waits.push(resolve));
    const again = live.retry();
    waits[0](first([kept(3, 'c')], { count: 2, next: 'said/3' }));
    await flush();
    const later = live.find('');
    waits[2](first([]));
    await later;
    waits[1](listed([kept(2, 'late')]));
    await again;
    assert.deepEqual(words(live), []);
});
test('the next page comes after the last, once, and read again it goes as far down as before', async () => {
    const { live, asked, client } = await open(first([kept(4, 'd'), kept(3, 'c')], { count: 4, next: 'said/3' }), listed([kept(2, 'b')], { next: 'said/2' }), listed([kept(1, 'a')]));
    assert.equal(live.found().hasMore, true);
    const twice = [live.more(), live.more()];
    assert.deepEqual(await Promise.all(twice), [{ ok: true, message: '' }, { ok: true, message: '' }]);
    assert.deepEqual(asked(), [{ op: 'list', after: 'said/3' }], 'a second press asks for no second one');
    await live.more();
    assert.deepEqual([words(live), live.found().hasMore, live.found().count], [['d', 'c', 'b', 'a'], false, 4]);
    await live.more();
    assert.deepEqual(asked(), [{ op: 'list', after: 'said/2' }], 'nothing after the last');
    client.answers.push(first([kept(4, 'd'), kept(3, 'c')], { count: 4, next: 'said/3' }), listed([kept(2, 'b')], { next: 'said/2', unread: true }), listed([kept(1, 'a')]));
    live.observe(system);
    await flush();
    assert.deepEqual([asked().length, words(live), live.keeping().isSomeUnread], [3, ['d', 'c', 'b', 'a'], true]);
    // One that can't be read again is there to ask for.
    client.answers.push(first([kept(4, 'd'), kept(3, 'c')], { count: 4, next: 'said/3' }), said({ result: 'failed' }));
    await live.retry();
    assert.deepEqual([live.listed(), words(live), live.found().hasMore], ['read', ['d', 'c'], true]);
    client.answers.push(said({ result: 'failed' }));
    assert.equal((await live.more()).ok, false);
    assert.deepEqual(words(live), ['d', 'c']);
});
test('a page read as another search began isn’t put under it, and one deleted meanwhile stays gone', async () => {
    const { live, client } = await open(first([kept(4, 'd'), kept(3, 'c')], { count: 4, next: 'said/3' }));
    const waits = [];
    client.request = (id, action) => new Promise(resolve => waits.push([action.op, resolve]));
    const more = live.more();
    const gone = live.forget('said/4');
    waits[1][1](said({ result: 'forgotten' }));
    await gone;
    waits[0][1](listed([kept(2, 'b')]));
    await more;
    assert.deepEqual(words(live), ['c', 'b']);
    client.request = async () => first([kept(4, 'd')], { count: 2, next: 'said/4' });
    await live.retry();
    waits.length = 0;
    client.request = (id, action) => new Promise(resolve => waits.push([action.op, resolve]));
    const late = live.more(), other = live.find('x');
    waits[1][1](first([kept(9, 'x')]));
    await other;
    waits[0][1](listed([kept(2, 'b')]));
    assert.deepEqual(await late, { ok: true, message: '' });
    assert.deepEqual(words(live), ['x']);
});
test('one message is deleted at the owner’s word, and only once Hatchling says so is it gone', async () => {
    const { live, asked, client } = await open(first([kept(3, 'c'), kept(2, 'b'), kept(1, 'a')]), said({ result: 'forgotten' }), said({ result: 'not_found' }));
    assert.deepEqual(await live.forget('said/2'), { ok: true, message: 'Deleted for good.' });
    assert.deepEqual(asked(), [{ op: 'forget', id: 'said/2' }]);
    assert.deepEqual([words(live), live.found().count, live.keeping().count], [['c', 'a'], 2, 2]);
    assert.deepEqual(await live.forget('said/1'), { ok: false, message: 'That message was no longer kept.' });
    assert.deepEqual(words(live), ['c']);
    // Not done, or not known to be: said so, and what there is is read again.
    for (const [answer, message] of [[said({ result: 'failed' }), /couldn’t delete that message, so it may still be kept/u], [LOST, /may still have been received/u], [REFUSED, /may not read or change/u], [said({ result: 'off' }), /keeps nothing/u], [said({ result: 'kept', on: true }), /nothing is confirmed/u]]) {
        client.answers.push(answer, first([kept(3, 'c')]));
        const outcome = await live.forget('said/3');
        assert.equal(outcome.ok, false);
        assert.match(outcome.message, message);
        assert.deepEqual([words(live), asked().at(-1)], [['c'], { op: 'list' }]);
    }
    // Deleted from a search that never counted them all.
    const fresh = surface([first([kept(1, 'a')]), said({ result: 'forgotten' })]);
    await fresh.live.find('a');
    await fresh.live.forget('said/1');
    assert.deepEqual([fresh.live.keeping().count, fresh.live.found().count], [null, 0]);
    // Before anything was read, there's nothing to take it from.
    const bare = surface([said({ result: 'forgotten' })]);
    assert.equal((await bare.live.forget('said/1')).ok, true);
    assert.equal(bare.live.found(), null);
});
test('all of them are deleted, and the page says none only then', async () => {
    const { live, asked, client } = await open(first([kept(1, 'a')], { full: true, unread: true }), said({ result: 'failed' }), first([kept(1, 'a')]), LOST, first([kept(1, 'a')]), said({ result: 'forgotten' }));
    for (const message of [/couldn’t delete everything, so some of it may still be kept/u, /may still have been received/u]) {
        const outcome = await live.forgetAll();
        assert.equal(outcome.ok, false);
        assert.match(outcome.message, message);
        assert.deepEqual(words(live), ['a']);
    }
    // All that's listed went, and Hatchling says that some may be left: so does what's read.
    client.answers.unshift(said({ result: 'failed' }), first([], { unread: true }));
    assert.equal((await live.forgetAll()).ok, false);
    assert.deepEqual([live.keeping().count, live.keeping().isSomeUnread, words(live)], [0, true, []]);
    client.answers.unshift(said({ result: 'failed' }), listed([], { on: false, count: 0, unread: true }));
    assert.equal((await live.keep(false)).ok, false);
    assert.deepEqual([live.keeping().isOn, live.keeping().isSomeUnread], [false, true]);
    asked();
    client.answers.unshift(first([kept(1, 'a')]));
    await live.find('a');
    assert.deepEqual(await live.forgetAll(), { ok: true, message: 'Everything you’ve said is deleted for good.' });
    assert.deepEqual(asked().at(-1), { op: 'forget_all' });
    assert.deepEqual([live.keeping(), live.found(), live.wanted()], [{ isOn: true, count: 0, since: null, isFull: false, isSomeUnread: false }, { find: '', count: 0, messages: [], hasMore: false }, '']);
    // A list asked for before they went, and answered after, doesn't bring them back.
    const late = await open(first([kept(1, 'a')]));
    let answers;
    late.client.request = () => new Promise(resolve => { answers = resolve; });
    const reading = late.live.retry(), listing = answers;
    const deleting = late.live.forgetAll();
    answers(said({ result: 'forgotten' }));
    await deleting;
    listing(first([kept(1, 'a')]));
    await reading;
    assert.deepEqual([words(late.live), late.live.keeping().count], [[], 0]);
    // Asked before any was read, on is what they start as.
    const bare = surface([said({ result: 'forgotten' })]);
    await bare.live.forgetAll();
    assert.equal(bare.live.keeping().isOn, true);
});
test('switched off, what’s kept is gone; switched on, it’s read again; and neither is said when it isn’t so', async () => {
    const { live, asked, client } = await open(first([kept(1, 'a')]), said({ result: 'kept', on: false }), said({ result: 'kept', on: true }), first([]));
    const off = await live.keep(false);
    assert.deepEqual(off, { ok: true, message: 'Off: what was kept is deleted for good, and what you write from now on isn’t kept for later.' });
    assert.deepEqual([live.keeping().isOn, live.keeping().count, words(live)], [false, 0, []]);
    const on = await live.keep(true);
    assert.deepEqual(on, { ok: true, message: 'On: what you write from now on is kept, so the agent can find it later.' });
    assert.equal(live.keeping().isOn, true);
    assert.deepEqual(asked(), [{ op: 'keep', on: false }, { op: 'keep', on: true }, { op: 'list' }]);
    for (const [asks, answer, message] of [[false, said({ result: 'failed' }), /some of what you’ve said may still be kept/u], [true, said({ result: 'failed' }), /couldn’t turn this on/u], [false, LOST, /may still have been received/u]]) {
        client.answers.push(answer, first([kept(1, 'a')], { on: false }));
        const outcome = await live.keep(asks);
        assert.equal(outcome.ok, false);
        assert.match(outcome.message, message);
        assert.deepEqual([live.keeping().isOn, words(live)], [false, ['a']]);
    }
    // What Hatchling says it is now is what's said, whatever was asked.
    client.answers.push(said({ result: 'kept', on: true }), first([kept(1, 'a')]));
    assert.match((await live.keep(false)).message, /^On:/u);
    assert.deepEqual([live.keeping().isOn, words(live)], [true, ['a']]);
});
test('a download is all of them, page after page, in one file', async () => {
    const { live, asked, files, changes, client } = await open(first([kept(3, 'c')]), first([kept(3, 'c')]));
    await live.find('c');
    asked();
    client.answers.push(first([kept(3, 'Ünï')], { count: 3, next: 'said/3' }), listed([kept(2, 'b')], { next: 'said/2' }), listed([kept(1, 'a')]));
    const before = changes(), under = live.download();
    assert.equal(live.isDownloading(), true);
    assert.deepEqual(await live.download(), { ok: true, message: '' }, 'one at a time');
    const outcome = await under;
    assert.equal(outcome.ok, true);
    assert.match(outcome.message, /^Gave your browser hatchling-what-you-said-2026-11-03\.txt, 3 messages, \d+ bytes, to save\. It isn’t encrypted: keep it somewhere safe\.$/u);
    assert.deepEqual([live.isDownloading(), changes() - before], [false, 2]);
    assert.deepEqual(asked(), [{ op: 'list' }, { op: 'list', after: 'said/3' }, { op: 'list', after: 'said/2' }], 'whatever is looked for, it’s all of them');
    assert.equal(files.length, 1);
    const [name, text] = files[0];
    assert.equal(name, 'hatchling-what-you-said-2026-11-03.txt');
    assert.match(text, /^What you’ve said to Hatchling: 3 messages, the newest first, as of Nov 3, 2026, 12:00\sPM\.\n\n---- [^\n]+\n\nÜnï\n\n---- [^\n]+\n\nb\n\n---- [^\n]+\n\na\n$/u);
});
test('the file says of each message which chat it was sent in, once there’s more than one', async () => {
    const parts = [];
    const client = new FakeClient([first([kept(2, 'b', { chat_id: 'chat-2' }), kept(1, 'a')])]);
    const live = new LiveSaid(client, () => { }, () => 'r', all => parts.push(...all), () => AT, () => [{ id: 'chat-2', title: 'Taxes' }]);
    assert.equal((await live.download()).ok, true);
    const file = parts.map(part => new TextDecoder().decode(part)).join('');
    assert.match(file, /· in “Taxes”\n\nb\n\n---- [^\n]+ · in the main chat\n\na\n$/u);
});
test('the file is named by the day it’s saved on', async () => {
    const names = [];
    const live = new LiveSaid(new FakeClient([first([kept(1, 'a')])]), () => { }, () => 'r', (parts, name) => names.push(name));
    const days = [new Date().toISOString().slice(0, 10)];
    assert.equal((await live.download()).ok, true);
    days.push(new Date().toISOString().slice(0, 10));
    assert.ok(days.some(day => names[0] === `hatchling-what-you-said-${day}.txt`), names[0]);
});
test('a part of them is never saved as if it were all', async () => {
    const { live, files, client } = await open(first([]));
    for (const [answers, message] of [
        [[first([kept(2, 'b')], { count: 2, next: 'said/2' }), LOST], /closed before Hatchling answered.*Nothing was saved\./u],
        [[said({ result: 'failed' })], /couldn’t read what you’ve said.*Nothing was saved\./u],
        [[first([], { next: 'said/2' })], /something else.*Nothing was saved\./u],
        [[first([kept(2, 'b')], { next: 'said/2' }), listed([kept(2, 'b')], { next: 'said/2' })], /something else.*Nothing was saved\./u],
        [[first([])], /There’s nothing to download\. Nothing was saved\./u],
        [[first([], { unread: true })], /couldn’t read any of it\. Nothing was saved\./u],
    ]) {
        client.answers.push(...answers);
        const outcome = await live.download();
        assert.equal(outcome.ok, false);
        assert.match(outcome.message, message);
        assert.deepEqual([files.length, live.isDownloading(), client.answers.length], [0, false, 0]);
    }
    // Those that can't be read are said to be missing, there and here.
    client.answers.push(first([kept(2, 'b')], { next: 'said/2' }), listed([kept(1, 'a')], { unread: true }));
    const some = await live.download();
    assert.match(some.message, /Some of your messages couldn’t be read, so they aren’t in it\.$/u);
    assert.match(files[0][1], /\nSome of your messages couldn’t be read, so they aren’t in it\.\n/u);
});
test('what stayed when a memory was forgotten is shown until it’s deleted or the page is left', async () => {
    const { live, client, asked } = await open(first([kept(9, 'i')], { count: 9, next: 'said/9' }), first([kept(9, 'i')], { count: 9, next: 'said/9' }));
    live.stayed(3, [kept(9, 'i'), kept(4, 'd')]);
    await flush();
    assert.deepEqual([asked().length, live.alike().count, live.alike().messages.map(({ id }) => id)], [1, 3, ['said/9', 'said/4']]);
    client.answers.push(said({ result: 'forgotten' }));
    await live.forget('said/9');
    assert.deepEqual([live.alike().count, live.alike().messages.map(({ id }) => id)], [2, ['said/4']]);
    // One further down than was read is counted anew.
    client.answers.push(said({ result: 'forgotten' }), first([kept(8, 'h')], { count: 7 }));
    await live.forget('said/4');
    await flush();
    assert.deepEqual([live.alike(), live.keeping().count], [{ count: 1, messages: [] }, 7]);
    // The last of them deleted, or none this time: there's nothing to say.
    client.answers.push(first([kept(4, 'd')]), said({ result: 'forgotten' }), first([]));
    live.stayed(1, [kept(4, 'd')]);
    await flush();
    await live.forget('said/4');
    assert.equal(live.alike(), null);
    live.stayed(0, []);
    await flush();
    assert.equal(live.alike(), null);
    // Left, it's gone, and nothing is read for a page that isn't open.
    client.answers.push(first([]));
    live.stayed(2, []);
    await flush();
    live.left();
    assert.equal(live.alike(), null);
    asked();
    live.observe(system);
    live.stayed(2, []);
    await flush();
    assert.deepEqual(asked(), []);
    assert.equal(live.alike().count, 2, 'one forgotten in the chat shows once the page opens');
});
test('only Hatchling’s own word in the chat has the open page read again', async () => {
    const { live, asked, client } = await open(first([]));
    live.observe({ ...system, body: { ...system.body, author: 'agent' } });
    live.observe({ ...system, body: { kind: 'confirmation_decided' } });
    await flush();
    assert.deepEqual(asked(), []);
    client.answers.push(first([kept(1, 'a')]));
    live.observe(system);
    await flush();
    assert.deepEqual(asked(), [{ op: 'list' }]);
    assert.deepEqual(words(live), ['a']);
});
test('one message is read by itself when asked for, and gone from the page with it', async () => {
    const { live, client, asked, changes } = await open(first([]));
    const shows = async (id, ...answers) => { client.answers.push(...answers); return await live.show(id); };
    assert.equal(live.shown('said/7'), null);
    const before = changes();
    assert.deepEqual(await shows('said/7', listed([kept(7, 'The hall is free.'), kept(6, 'x')])), { ok: true, message: '' });
    assert.deepEqual(asked(), [{ op: 'list', after: 'said/8' }]);
    assert.equal(live.shown('said/7'), 'The hall is free.');
    assert.equal(live.shown('said/6'), null, 'only what was asked for');
    assert.ok(changes() > before);
    // One that's gone, one that was never one, and no answer.
    assert.equal((await shows('said/5', listed([kept(4, 'x')]))).ok, false);
    asked();
    for (const id of ['7', 'said/', 'said/7x', 'user/a', `said/${'9'.repeat(20)}`])
        assert.equal((await live.show(id)).ok, false);
    assert.deepEqual(asked(), [], 'nothing is asked for those');
    assert.deepEqual(await shows('said/7', LOST), { ok: false, message: LOST.detail });
    // However it's deleted, its words go from the page.
    const again = async () => { await shows('said/7', listed([kept(7, 'The hall is free.')])); assert.notEqual(live.shown('said/7'), null); };
    for (const deletes of [
        async () => { client.answers.push(said({ result: 'forgotten' }), first([])); await live.forget('said/7'); },
        async () => { client.answers.push(said({ result: 'forgotten' })); await live.forgetAll(); },
        async () => { client.answers.push(said({ result: 'kept', on: false })); await live.keep(false); },
        async () => { client.answers.push(first([])); live.stayed(0, []); },
        async () => { client.answers.push(first([])); live.observe(system); },
    ]) {
        await again();
        await deletes();
        await flush();
        assert.equal(live.shown('said/7'), null);
    }
});
