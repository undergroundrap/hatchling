// What the agent is given from the owner's memory, over a fake client: listed on
// connecting and after a decision or Hatchling's notice, forgotten from the
// Memory page, and every broker answer as a sentence.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveMemory, agoOf, detailOf, elsewhereSaid, entryOf, forgottenOf, healthOf, loopSaid, nothingCameSaid, serverNamed, shareOf, since, sizeOf, titleOf, usageOf } from '../../dist/app/adapters/live/memory.js';
import { conforms } from '../../dist/app/adapters/live/protocol/conform.js';
import { WIRE_DEFINITIONS } from '../../dist/app/adapters/live/protocol/wire.js';
import { readable } from '../../dist/app/session/memory.js';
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
// Noon, 2026-11-03, UTC.
const AT = 1793707200;
const kept = (id, content, approved = true, extra = {}) => ({ id, content, kept_at: AT, approved, from: { from: 'not_recorded' }, ...extra });
const memory = outcome => ({ kind: 'answered', result: { result: 'memory', outcome } });
const listed = (...items) => memory({ result: 'listed', kept: items });
const moded = mode => memory({ result: 'mode', mode });
const flush = () => new Promise(resolve => setImmediate(resolve));
/** A memory map as `usage` answers (WO-062): nothing kept, unless `usage` says. */
const measured = (usage = {}) => ({ items: 0, bytes: 0, sources: [], scopes: [], shown: 0, shown_whole: 0, never_recalled: 0, idle: 0, document_bytes: 9, document_max_bytes: 49152, document_items: 0, document_max_items: 500, ...usage });
const used = (usage = {}) => memory({ result: 'usage', usage: measured(usage) });
const forgot = (...forgotten) => memory({ result: 'recently_forgotten', forgotten });
const looped = (report = {}) => memory({ result: 'loop', report: { on: true, last_run: null, merged: 0, corrected: 0, kept: 0, asked: 0, waiting: 0, ...report } });
const surface = answers => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const live = new LiveMemory(client, () => { changes++; }, () => `r${++serial}`, () => AT);
    return { client, live, changes: () => changes };
};
test('a kept thing reads as a Memory page entry, titled by its first words', () => {
    assert.deepEqual(entryOf(kept('user/kept-1', 'Their cat is Biscuit.')), {
        id: 'user/kept-1', kind: 'memory', title: 'Their cat is Biscuit.', body: 'Their cat is Biscuit.', date: 'Approved by you, Nov 3, 2026', closeness: 0,
    });
    assert.equal(entryOf(kept('project/note', 'A note.', false)).date, 'Kept Nov 3, 2026');
    assert.equal(titleOf('First line\nsecond line'), 'First line');
    assert.equal(titleOf(`${'word '.repeat(20)}end`), `${'word '.repeat(12).trim()}…`);
    assert.equal(titleOf('x'.repeat(80)), `${'x'.repeat(60)}…`);
    assert.equal(titleOf(''), '');
});
// The same words titled as the broker's `title_of` titles them, or a memory
// would be named one way on this page and another in the agent's index (#1188).
test('a title never splits an emoji, and counts it as one character', () => {
    // The 60th character is the emoji, whole; one more is cut, not halved.
    assert.equal(titleOf(`${'x'.repeat(59)}🦉`), `${'x'.repeat(59)}🦉`);
    assert.equal(titleOf(`${'x'.repeat(59)}🦉x`), `${'x'.repeat(59)}🦉…`);
    assert.equal(titleOf(`${'x'.repeat(60)}🦉`), `${'x'.repeat(60)}…`);
    assert.equal(titleOf('🦉'.repeat(60)), '🦉'.repeat(60));
    // Backed up to a space only past the 20th character, counted the same.
    assert.equal(titleOf(`${'🦉'.repeat(20)} ${'x'.repeat(60)}`), `${'🦉'.repeat(20)} ${'x'.repeat(39)}…`);
    assert.equal(titleOf(`${'🦉'.repeat(21)} ${'x'.repeat(60)}`), `${'🦉'.repeat(21)}…`);
});
test('a title ends at each line ending the broker ends one at', () => {
    for (const ending of ['\n', '\r', '\r\n', '\u2028', '\u2029'])
        assert.equal(titleOf(`First line${ending}second line`), 'First line', JSON.stringify(ending));
    // Another control character is a space, not an ending.
    assert.equal(titleOf('\tFirst\u0085line\u0007'), 'First line');
});
test('a title drops the hidden characters the broker drops, and no other', () => {
    // The first and last of each range `hidden` names, then a neighbour of each.
    const hidden = [0xAD, 0x34F, 0x61C, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x180B, 0x180F, 0x200B, 0x200F, 0x202A, 0x202E, 0x2060, 0x206F, 0x3164, 0xFE00, 0xFE0F, 0xFEFF, 0xFFA0, 0xFFF0, 0xFFFB, 0x13430, 0x1343F, 0x1BCA0, 0x1BCA3, 0x1D173, 0x1D17A, 0xE0000, 0xE0FFF];
    const shown = [0xAC, 0xAE, 0x34E, 0x350, 0x61B, 0x61D, 0x115E, 0x1161, 0x17B3, 0x17B6, 0x180A, 0x1810, 0x200A, 0x2010, 0x202F, 0x205F, 0x2070, 0x3163, 0x3165, 0xFDFF, 0xFE10, 0xFEFE, 0xFF9F, 0xFFA1, 0xFFEF, 0xFFFC, 0x1342F, 0x13440, 0x1BC9F, 0x1BCA4, 0x1D172, 0x1D17B, 0xDFFFF, 0xE1000];
    for (const point of hidden)
        assert.equal(titleOf(`a${String.fromCodePoint(point)}b`), 'ab', point.toString(16));
    for (const point of shown)
        assert.equal(titleOf(`a${String.fromCodePoint(point)}b`), `a${String.fromCodePoint(point)}b`, point.toString(16));
    // They don't count: 60 characters seen are a whole title.
    assert.equal(titleOf(`${'\u200b'.repeat(9)}${'x'.repeat(60)}`), 'x'.repeat(60));
});
test('what is kept is listed once each time the connection opens, and is empty until then', async () => {
    const { client, live, changes } = surface([listed(kept('user/a', 'A')), moded('automatic'), looped(), { kind: 'unsent', detail: 'Not connected.' }, memory({ result: 'failed' }), memory({ result: 'off' })]);
    assert.deepEqual(live.entries(), []);
    assert.equal(live.listed(), 'unread');
    client.set('ready');
    client.set('ready');
    await flush();
    // Then whether memory is automatic (WO-057), and what the memory loop did
    // (WO-058), so the page says them from the start, however it was opened.
    assert.deepEqual(client.sent.map(action => action.op.op), ['list', 'mode', 'loop']);
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/a']);
    assert.equal(live.listed(), 'read');
    assert.equal(live.mode(), 'automatic');
    assert.equal(live.loop().kind, 'read');
    assert.equal(changes(), 3);
    // A list that couldn't be read leaves what was read, said as such (#835),
    // and drawn again once: unsent, then refused.
    await live.refresh();
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/a']);
    assert.equal(live.listed(), 'failed');
    assert.equal(changes(), 4);
    await live.refresh();
    assert.equal(live.listed(), 'failed');
    assert.equal(changes(), 4);
    // No memory on this install: nothing is listed.
    await live.refresh();
    assert.deepEqual(live.entries(), []);
    assert.equal(live.listed(), 'off');
    assert.equal(changes(), 5);
});
test('what is kept is as this connection has it only once it’s read on it', async () => {
    const { client, live, changes } = surface([listed(kept('user/a', 'A')), moded('ask'), looped(), listed(kept('user/a', 'A')), moded('ask'), looped()]);
    assert.equal(live.fresh(), false);
    client.set('ready');
    await flush();
    assert.equal(live.fresh(), true);
    client.set('reconnecting');
    assert.deepEqual([live.listed(), live.fresh()], ['read', false]);
    const before = changes();
    client.set('ready');
    assert.equal(live.fresh(), false);
    await flush();
    assert.equal(live.fresh(), true);
    assert.ok(changes() > before, 'the pages are told, though nothing else is new');
});
test('trying again reads what is kept, then the mode and the memory loop, and says what was read', async () => {
    const { client, live } = surface([memory({ result: 'failed' }), moded('ask'), memory({ result: 'failed' }), listed(kept('user/b', 'B')), moded('ask'), looped()]);
    await live.retry();
    assert.deepEqual(client.sent.map(action => action.op.op), ['list', 'mode', 'loop']);
    assert.deepEqual(live.loop(), { kind: 'failed' });
    assert.equal(live.listed(), 'failed');
    assert.equal(live.mode(), 'ask');
    await live.retry();
    assert.equal(live.listed(), 'read');
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/b']);
    assert.deepEqual(live.loop(), { kind: 'read', on: true, said: 'The memory loop hasn’t run yet: it tidies your memory an hour after you last chat.', nothing: null, elsewhere: null, left: [], reads: null });
});
test('the memory loop is said in a few words: when it last ran and what it did, never what it read', () => {
    assert.deepEqual([0, 59, 60, 119, 3599, 3600, 7200, 86399, 86400, 3 * 86400].map(ago => since(AT - ago, AT)), [
        'just now', 'just now', '1 minute ago', '1 minute ago', '59 minutes ago', '1 hour ago', '2 hours ago', '23 hours ago', '1 day ago', '3 days ago',
    ]);
    assert.equal(since(AT + 60, AT), 'just now', 'a clock behind the broker\'s');
    const report = (fields) => ({ on: true, last_run: AT - 7200, merged: 0, corrected: 0, kept: 0, asked: 0, waiting: 0, ...fields });
    assert.equal(loopSaid(report({ merged: 2, corrected: 1, kept: 3, asked: 1, waiting: 1 }), AT), 'Tidied 2 hours ago: merged 2, corrected 1, kept 3, asked you about 1, 1 waiting for you.');
    assert.equal(loopSaid(report({ corrected: 1 }), AT), 'Tidied 2 hours ago: corrected 1.');
    assert.equal(loopSaid(report({}), AT), 'Tidied 2 hours ago: nothing changed.');
    // What it found and didn't keep is said by why, only as counts (#1458).
    assert.equal(loopSaid(report({ kept: 1, dropped: { not_theirs: 2, unsaid: 1, known: 0 } }), AT), 'Tidied 2 hours ago: kept 1. It left out 3: 2 not from your own messages, 1 your words don’t quite say.');
    assert.equal(loopSaid(report({ dropped: { known: 1, refused: 2, secret: 3, unfit: 4, tidying: 5 }, more: true }), AT), 'Tidied 2 hours ago: nothing changed. It left out 15: 1 remembered already, 2 you’d said no to, 3 with a secret in it, 4 not worded so it can be kept, 5 a tidying it may not do. It hasn’t read everything yet.');
    assert.equal(loopSaid(report({ dropped: { not_theirs: 0 }, more: false }), AT), 'Tidied 2 hours ago: nothing changed.');
    assert.equal(loopSaid(report({ on: false, kept: 1 }), AT), 'The memory loop is off. Tidied 2 hours ago: kept 1.');
    assert.equal(loopSaid(report({ last_run: null }), AT), 'The memory loop hasn’t run yet: it tidies your memory an hour after you last chat.');
    assert.equal(loopSaid(report({ last_run: undefined }), AT), 'The memory loop hasn’t run yet: it tidies your memory an hour after you last chat.');
    assert.equal(loopSaid(report({ on: false, last_run: null }), AT), 'The memory loop is off. It hasn’t run yet.');
});
test('a try of the memory loop that came to nothing is said: when, why and when it is tried again (#1539)', () => {
    const says = (failed, more) => nothingCameSaid({ on: true, last_run: AT - 86400, merged: 0, corrected: 0, kept: 1, asked: 0, waiting: 0, failed, more }, AT);
    const at = AT - 7200;
    assert.equal(says({ at, why: 'stopped', again: 'after_next_chat' }), 'The last try came to nothing, 2 hours ago: it broke off before it was done. It’s tried again an hour after you next chat.');
    assert.equal(says({ at, why: 'unfinished', again: 'after_last_chat' }), 'The last try came to nothing, 2 hours ago: it ended without handing anything back. It’s tried again an hour after your last chat.');
    assert.equal(says({ at, why: 'key_refused', again: 'soon' }), 'The last try came to nothing, 2 hours ago: the model’s provider refused Hatchling’s key. It’s tried again as soon as it can be.');
    const why = word => says({ at, why: word }).replace('The last try came to nothing, 2 hours ago: ', '');
    assert.deepEqual(['refused', 'unreadable', 'not_started', 'not_kept', 'unchecked', 'too_small', 'calls_used_up', 'interrupted'].map(why), [
        'what came of it didn’t pass Hatchling’s checks, so none of it was used.',
        'Hatchling couldn’t read what it needed for it.',
        'it couldn’t be started.',
        'what it found couldn’t be kept.',
        'Hatchling couldn’t check what it found for the secrets you’ve saved in it.',
        'the model in use then couldn’t take in enough at once for it.',
        'the model’s calls were used up.',
        'Hatchling was stopped in the middle of it.',
    ]);
    // The first part of a night worked, and the one after it didn't.
    assert.equal(says({ at, why: 'not_started' }, true), 'The try at the rest came to nothing, 2 hours ago: it couldn’t be started.');
    // Not known, or a word this app doesn't know: no reason, and no time.
    for (const word of ['unknown', 'moonlight', 'constructor', ''])
        assert.equal(says({ at, why: word, again: word }), 'The last try came to nothing, 2 hours ago.', word);
    assert.equal(says({ at: AT + 9000, why: 'unknown', again: null }), 'The last try came to nothing, just now.', 'the clock was put back');
    assert.equal(says(undefined), null);
    assert.equal(says(null), null);
});
test('a word of a later version doesn’t end the connection (#1539)', () => {
    const report = { on: true, last_run: null, merged: 0, corrected: 0, kept: 0, asked: 0, waiting: 0, failed: { at: AT, why: 'moonlight', again: 'at_dawn' } };
    assert.equal(conforms(report, { $ref: '#/$defs/LoopReport' }, WIRE_DEFINITIONS), true);
    assert.equal(conforms({ ...report, failed: { at: 'now', why: 'moonlight' } }, { $ref: '#/$defs/LoopReport' }, WIRE_DEFINITIONS), false);
});
test('a memory loop that never did anything but fail isn’t said not to have run, nor to have changed nothing (#1539)', () => {
    const failed = { at: AT - 60, why: 'stopped' };
    const report = { on: true, last_run: null, merged: 0, corrected: 0, kept: 0, asked: 0, waiting: 0, failed };
    assert.equal(loopSaid(report, AT), 'Your memory hasn’t been tidied yet.');
    assert.equal(loopSaid({ ...report, on: false }, AT), 'The memory loop is off. Your memory hasn’t been tidied yet.');
    assert.equal(loopSaid({ ...report, last_run: AT - 7200, kept: 1 }, AT), 'Tidied 2 hours ago: kept 1.', 'what the last one that worked did stays');
});
test('the memory loop is switched only by the owner, and every answer is said', async () => {
    const { client, live, changes } = surface([looped({ on: false }), looped({ on: true, last_run: AT - 60, kept: 1 }), memory({ result: 'failed' }), memory({ result: 'mode', mode: 'ask' }), { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, memory({ result: 'off' })]);
    assert.deepEqual(live.loop(), { kind: 'unread' });
    assert.deepEqual(await live.setLoop(false), { ok: true, message: 'The memory loop is off: nothing is tidied in the background.' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'set_loop', on: false } });
    assert.deepEqual(live.loop(), { kind: 'read', on: false, said: 'The memory loop is off. It hasn’t run yet.', nothing: null, elsewhere: null, left: [], reads: null });
    assert.equal(changes(), 1);
    assert.deepEqual(await live.setLoop(true), { ok: true, message: 'The memory loop is on: an hour after you last chat, it tidies your memory.' });
    assert.deepEqual(live.loop(), { kind: 'read', on: true, said: 'Tidied 1 minute ago: kept 1.', nothing: null, elsewhere: null, left: [], reads: null });
    // Not switched: it's as it was, and the owner is told why.
    assert.deepEqual(await live.setLoop(false), { ok: false, message: 'Hatchling couldn’t change your memory. Its log says why.' });
    assert.match((await live.setLoop(false)).message, /something else/);
    assert.equal((await live.setLoop(false)).message, 'This connection may not change your memory.');
    assert.match((await live.setLoop(false)).message, /HATCHLING_MEMORY_DIR/);
    assert.equal(live.loop().on, true);
    assert.equal(changes(), 2);
});
test('what the memory loop passes over is said, and the owner lets a server be given it (#806)', async () => {
    const waits = { elsewhere: 2, server: 'openrouter.ai:443', reads_all: false };
    const { client, live, changes } = surface([looped({ ...waits }), looped({ ...waits, elsewhere: 0, reads_all: true }), looped({ ...waits, elsewhere: 0 }), memory({ result: 'failed' }), memory({ result: 'mode', mode: 'ask' }), { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }]);
    assert.deepEqual(await live.setLoopReads('openrouter.ai:443', false), { ok: true, message: 'openrouter.ai is given only the messages you sent it: by the memory loop, and when the agent searches what you’ve said.' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'set_loop_reads', server: 'openrouter.ai:443', on: false } });
    assert.equal(live.loop().elsewhere, 'It hasn’t read 2 messages. As far as Hatchling knows, you didn’t send them to openrouter.ai, so the memory loop doesn’t either. They’re read once you switch back to where you sent them, or to a model on this computer.');
    assert.deepEqual(live.loop().reads, { server: 'openrouter.ai:443', name: 'openrouter.ai', on: false });
    assert.deepEqual(await live.setLoopReads('openrouter.ai:443', true), { ok: true, message: 'openrouter.ai may be given all your messages now: by the memory loop, and when the agent searches what you’ve said.' });
    assert.equal(live.loop().elsewhere, null);
    assert.equal(live.loop().reads.on, true, 'offered while it’s on');
    await live.setLoopReads('openrouter.ai:443', false);
    assert.equal(live.loop().reads, null, 'off, with nothing waiting: not offered');
    assert.deepEqual(await live.setLoopReads('openrouter.ai:443', true), { ok: false, message: 'Hatchling couldn’t change your memory. Its log says why.' });
    assert.match((await live.setLoopReads('openrouter.ai:443', true)).message, /something else/);
    assert.equal((await live.setLoopReads('openrouter.ai:443', true)).message, 'This connection may not change your memory.');
    assert.equal(changes(), 3);
    assert.equal(elsewhereSaid({ elsewhere: 1 }), 'It hasn’t read 1 message. As far as Hatchling knows, you didn’t send it to the model in use, so the memory loop doesn’t either. It’s read once you switch back to where you sent it, or to a model on this computer.');
    assert.equal(elsewhereSaid({}), null);
    assert.deepEqual(['a.example:443', 'a.example:8443'].map(serverNamed), ['a.example', 'a.example:8443']);
});
test('a read that was refused says which way, until one isn\'t', async () => {
    const no = reason => ({ kind: 'answered', result: { result: 'refused', reason } });
    const { live } = surface([no('not_granted'), no('unavailable'), { kind: 'failed', detail: 'Not connected.' }]);
    assert.equal(live.refused(), null);
    for (const [refused, listed] of [['may-not', 'failed'], ['could-not', 'failed'], [null, 'failed']]) {
        await live.refresh();
        assert.deepEqual([live.refused(), live.listed()], [refused, listed]);
    }
});
/** A press of "Tidy now" whose end isn't looked at. */
const quiet = () => { };
/** Lets the next look at the report come, and what it asks for be answered. */
const looks = async (t, times = 1) => {
    for (let look = 0; look < times; look++) {
        t.mock.timers.tick(20000);
        await flush();
        await flush();
    }
};
const asked = client => client.sent.map(action => action.op.op);
test('after "Tidy now" the page says what the run did, also when it kept nothing', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const before = { last_run: AT - 7200 };
    const { client, live, changes } = surface([looped(before), looped(before), { kind: 'unsent', detail: 'Not connected.' }, looped({ last_run: AT }), listed(kept('user/a', 'One.'))]);
    await live.runLoop(quiet);
    assert.equal(live.loop().said, 'Tidied 2 hours ago: nothing changed.');
    t.mock.timers.tick(19999);
    assert.deepEqual(asked(client), ['run_loop']);
    // Not over yet, then not connected: neither ends the wait, nor draws the page.
    await looks(t, 2);
    assert.deepEqual([asked(client), changes()], [['run_loop', 'loop', 'loop'], 1]);
    await looks(t);
    assert.equal(live.loop().said, 'Tidied just now: nothing changed.');
    assert.deepEqual(asked(client).slice(3), ['loop', 'list']);
    assert.equal(live.entries().length, 1);
    await looks(t, 3);
    assert.equal(client.sent.length, 5);
});
test('a run that never comes is asked for ten minutes, and only for the last press', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { client, live } = surface(Array.from({ length: 33 }, () => looped()));
    await live.runLoop(quiet);
    await live.runLoop(quiet);
    await looks(t, 40);
    assert.deepEqual(asked(client), ['run_loop', 'run_loop', ...Array.from({ length: 30 }, () => 'loop')]);
});
test('a run that left something is followed: the page says what the last one did', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const part = looped({ last_run: AT - 60, more: true });
    const { client, live } = surface([looped(), part, listed(), part, looped({ last_run: AT }), listed()]);
    await live.runLoop(quiet);
    await looks(t);
    assert.equal(live.loop().said, 'Tidied 1 minute ago: nothing changed. It hasn’t read everything yet.');
    await looks(t, 2);
    assert.equal(live.loop().said, 'Tidied just now: nothing changed.');
    await looks(t, 3);
    assert.deepEqual(asked(client), ['run_loop', 'loop', 'list', 'loop', 'loop', 'list']);
});
test('"Tidy now" ends with a try that came to nothing, and says so (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const before = { last_run: AT - 86400, kept: 1, failed: { at: AT - 7200, why: 'stopped' } };
    const now = { ...before, failed: { at: AT, why: 'unfinished', again: 'after_next_chat' } };
    const { client, live } = surface([looped(before), looped(before), looped(now), listed()]);
    await live.runLoop(quiet);
    await looks(t);
    assert.equal(live.loop().nothing, 'The last try came to nothing, 2 hours ago: it broke off before it was done.', 'the one before isn’t what’s waited for');
    await looks(t);
    assert.equal(live.loop().nothing, 'The last try came to nothing, just now: it ended without handing anything back. It’s tried again an hour after you next chat.');
    assert.equal(live.loop().said, 'Tidied 1 day ago: kept 1.');
    await looks(t, 3);
    assert.deepEqual(asked(client), ['run_loop', 'loop', 'loop', 'list'], 'nothing more is waited for');
});
test('an older try that came to nothing, said while the run goes, isn’t taken for its end (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const page = { last_run: AT - 9 * 86400, failed: { at: AT - 86400, why: 'interrupted' } };
    const older = { ...page, failed: { at: AT - 2 * 86400, why: 'stopped' } };
    const { client, live } = surface([looped(page), looped(older), looped(page), looped({ last_run: AT, kept: 1 }), listed()]);
    const heard = [];
    await live.runLoop(words => { heard.push(words); });
    await looks(t);
    assert.match(live.loop().nothing, /Hatchling was stopped/, 'the page goes on saying the newer one');
    await looks(t, 4);
    assert.deepEqual(asked(client), ['run_loop', 'loop', 'loop', 'loop', 'list']);
    assert.deepEqual(heard, ['Tidied just now: kept 1.']);
});
test('how a pressed "Tidy now" ended is told once: it worked, it came to nothing, or it isn’t waited for any longer (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const heardOf = async (...reports) => {
        const { live } = surface([looped(), ...reports.flatMap(report => [looped(report), ...(report.last_run || report.failed ? [listed()] : [])])]);
        const heard = [];
        await live.runLoop(words => { heard.push(words); });
        await looks(t, 40);
        return heard;
    };
    assert.deepEqual(await heardOf({}, { last_run: AT }), ['Tidied just now: nothing changed.']);
    assert.deepEqual(await heardOf({ failed: { at: AT, why: 'unfinished' } }), ['The last try came to nothing, just now: it ended without handing anything back.']);
    // The first part is no end of it: the rest is waited for.
    const part = { last_run: AT - 60, kept: 2, more: true };
    assert.deepEqual(await heardOf(part, { ...part, failed: { at: AT, why: 'stopped' } }), ['The try at the rest came to nothing, just now: it broke off before it was done.']);
    const never = Array.from({ length: 30 }, () => ({}));
    assert.deepEqual(await heardOf(...never), ['There’s no news of your memory being tidied yet. Open the Memory page again later to see.']);
    // Of a part that came, what it did is told once the rest is waited for no longer.
    const { live } = surface([looped(), looped(part), listed(), ...Array.from({ length: 29 }, () => looped(part))]);
    const heard = [];
    await live.runLoop(words => { heard.push(words); });
    await looks(t, 40);
    assert.deepEqual(heard, ['Tidied 1 minute ago: kept 2. It hasn’t read everything yet.']);
});
test('of a press before the last, or once the loop is off, no end is told (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { live } = surface([looped(), looped(), looped({ last_run: AT }), listed(), looped({ last_run: AT }), looped({ on: false }), looped({ on: false })]);
    const heard = [];
    const press = which => live.runLoop(() => { heard.push(which); });
    await press('first');
    await press('second');
    await looks(t);
    assert.deepEqual(heard, ['second']);
    await press('third');
    await live.setLoop(false);
    await looks(t, 3);
    await press('off');
    await looks(t, 3);
    assert.deepEqual(heard, ['second']);
});
test('a night whose first part worked and whose rest came to nothing says both, and one tried again at once is waited for (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const first = { last_run: AT - 60, kept: 2, more: true };
    const skipped = { ...first, failed: { at: AT - 40, why: 'refused', again: 'soon' } };
    const rest = { ...first, failed: { at: AT, why: 'stopped', again: 'after_next_chat' } };
    const { client, live } = surface([looped(), looped(first), listed(), looped(skipped), listed(), looped(rest), listed()]);
    await live.runLoop(quiet);
    await looks(t);
    assert.equal(live.loop().nothing, null);
    await looks(t, 2);
    assert.equal(live.loop().said, 'Tidied 1 minute ago: kept 2. It hasn’t read everything yet.');
    assert.equal(live.loop().nothing, 'The try at the rest came to nothing, just now: it broke off before it was done. It’s tried again an hour after you next chat.');
    await looks(t, 3);
    assert.deepEqual(asked(client), ['run_loop', 'loop', 'list', 'loop', 'list', 'loop', 'list']);
});
test('a night that works takes the line away (#1539)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { live } = surface([looped({ failed: { at: AT - 7200, why: 'stopped' } }), looped({ last_run: AT, kept: 1 }), listed()]);
    await live.runLoop(quiet);
    assert.notEqual(live.loop().nothing, null);
    await looks(t);
    assert.deepEqual([live.loop().said, live.loop().nothing], ['Tidied just now: kept 1.', null]);
});
test('turning the loop off ends the wait, and leaving it on doesn’t', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { client, live } = surface([looped(), looped(), looped(), looped({ on: false }), looped()]);
    await live.runLoop(quiet);
    await live.setLoop(true);
    await looks(t);
    await live.setLoop(false);
    await looks(t, 3);
    assert.deepEqual(asked(client), ['run_loop', 'set_loop', 'loop', 'set_loop']);
});
test('turned off, or pressed again as the report is on its way, nothing is waited for', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { client, live, changes } = surface([looped(), looped({ last_run: AT }), looped({ on: false })]);
    await live.runLoop(quiet);
    // The report is asked for, and its answer comes after that of the next press.
    const { request } = client;
    let answer = () => { };
    client.request = (id, action) => {
        client.request = request;
        return new Promise(resolve => { answer = () => { resolve(request.call(client, id, action)); }; });
    };
    t.mock.timers.tick(20000);
    client.answers.reverse();
    await live.runLoop(quiet);
    answer();
    await looks(t, 3);
    assert.deepEqual([asked(client), changes()], [['run_loop', 'run_loop', 'loop'], 2]);
    assert.equal(live.loop().on, false);
});
test('the memory loop is run now only by the owner, and every answer is said (#846)', async (t) => {
    t.mock.timers.enable({ apis: ['setTimeout'] });
    const { client, live, changes } = surface([looped({ on: true }), looped({ on: false }), memory({ result: 'failed' }), memory({ result: 'mode', mode: 'ask' }), { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }]);
    assert.deepEqual(await live.runLoop(quiet), { ok: true, message: 'The memory loop runs within a minute, once no chat is answering. Its report here says what it did.' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'run_loop' } });
    assert.equal(live.loop().kind, 'read');
    assert.equal(changes(), 1);
    // Off, it isn't run: the owner is told to turn it on.
    assert.deepEqual(await live.runLoop(quiet), { ok: false, message: 'The memory loop is off: turn it on to tidy now.' });
    assert.equal(live.loop().on, false);
    assert.deepEqual(await live.runLoop(quiet), { ok: false, message: 'Hatchling couldn’t change your memory. Its log says why.' });
    assert.match((await live.runLoop(quiet)).message, /something else/);
    assert.equal((await live.runLoop(quiet)).message, 'This connection may not change your memory.');
    assert.equal(changes(), 2);
});
test('the memory loop not read, or no memory, is said as such', async () => {
    const { live } = surface([listed(), moded('ask'), memory({ result: 'off' }), listed(), moded('ask'), { kind: 'unsent', detail: 'Not connected.' }]);
    await live.retry();
    assert.deepEqual(live.loop(), { kind: 'off' });
    await live.retry();
    assert.deepEqual(live.loop(), { kind: 'failed' });
});
test('a decision, or Hatchling\'s own word, reads it again; anything else does not', async () => {
    const { client, live } = surface([listed(), listed()]);
    const event = body => ({ seq: 1, ts: 't', body });
    live.observe(event({ kind: 'chat_message', author: 'agent', chat_id: 'local', message_id: 'm', text: 'hi' }));
    live.observe(event({ kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'c' }));
    assert.equal(client.sent.length, 0);
    live.observe(event({ kind: 'confirmation_decided', confirmation_id: 'c', revision: 1, decision: 'approve' }));
    live.observe(event({ kind: 'chat_message', author: 'system', chat_id: 'local', message_id: 'm', text: 'Remembered' }));
    await flush();
    assert.equal(client.sent.length, 2);
});
test('a long list is read by the page, and shown only once every page is read (#863)', async () => {
    const page = (next, ...items) => memory({ result: 'listed', kept: items, next });
    const { client, live } = surface([
        page('3/user/a', kept('user/a', 'A'), kept('user/b', 'B')), page('2/user/c', kept('user/c', 'C')), listed(kept('user/d', 'D')),
        page('3/user/a', kept('user/a', 'A')), memory({ result: 'failed' }),
        page('3/user/a'),
    ]);
    const ids = () => live.entries().map(entry => entry.id);
    await live.refresh();
    assert.deepEqual(client.sent.map(action => action.op), [{ op: 'list' }, { op: 'list', after: '3/user/a' }, { op: 'list', after: '2/user/c' }]);
    assert.deepEqual(ids(), ['user/a', 'user/b', 'user/c', 'user/d']);
    assert.equal(live.of('user/d') !== undefined, true);
    // A page that can't be read leaves the list as it was, said as such.
    await live.refresh();
    assert.equal(live.listed(), 'failed');
    assert.deepEqual(ids(), ['user/a', 'user/b', 'user/c', 'user/d']);
    // Nor does an empty one that says another comes after it: the broker's has a memory at least (#1602).
    await live.refresh();
    assert.equal(live.listed(), 'failed');
    assert.deepEqual(ids(), ['user/a', 'user/b', 'user/c', 'user/d']);
    assert.equal(client.sent.length, 6);
});
test('a list being read when another is asked for is left to the later one (#863)', async () => {
    const { client, live } = surface([memory({ result: 'listed', kept: [kept('user/old', 'Old')], next: '3/user/old' }), listed(kept('user/new', 'New'))]);
    const earlier = live.refresh();
    const later = live.refresh();
    await Promise.all([earlier, later]);
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/new']);
    assert.deepEqual(client.sent.map(action => action.op), [{ op: 'list' }, { op: 'list' }], 'the earlier one’s next page isn’t asked for');
});
test('forgetting reads the list again, and every answer is said', async () => {
    const { client, live } = surface([memory({ result: 'forgotten' }), listed()]);
    assert.deepEqual(await live.forget('user/a'), { ok: true, message: 'Forgotten. The agent isn’t given it any more.' });
    assert.deepEqual(client.sent[0], { action: 'manage_memory', op: { op: 'forget', id: 'user/a' } });
    assert.equal(client.sent.length, 2);
    const cases = [
        [{ kind: 'failed', detail: 'Not connected.' }, /Not connected/, false],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not change your memory/, false],
        [{ kind: 'answered', result: { result: 'goals', outcome: { result: 'off' } } }, /something else/, false],
        [listed(), /something else/, false],
        [memory({ result: 'not_found' }), /no longer kept/, true],
        [memory({ result: 'off' }), /HATCHLING_MEMORY_DIR/, false],
        [memory({ result: 'failed' }), /Its log says why/, false],
    ];
    for (const [reply, says, relists] of cases) {
        const { client, live } = surface(relists ? [reply, listed()] : [reply]);
        const result = await live.forget('user/a');
        assert.equal(result.ok, false);
        assert.match(result.message, says);
        assert.equal(client.sent.length, relists ? 2 : 1, JSON.stringify(reply));
    }
});
test('a kept memory\'s details read in the page\'s words', () => {
    assert.deepEqual(detailOf(kept('user/a', 'Use metric units.', true, {
        from: { from: 'chat', chat: 'local' }, kind: 'guidance', why: 'They live in Europe.', how_to_apply: 'Any measurement.',
        description: 'Units for measurements',
        confirmed_at: AT + 86400, check_by: '2000-01-01', due: true, replaces: 'They use miles.',
    })), {
        recorded: true, kind: 'How you want it to work', why: 'They live in Europe.', howToApply: 'Any measurement.', description: 'Units for measurements', absence: false,
        origin: 'Asked to remember in your chat', confirmed: 'Last confirmed Nov 4, 2026', due: true, replaces: 'They use miles.', bringsBack: null, automatic: false,
        byLoop: false, merged: [], earlier: [], loopAsked: null,
    });
    assert.deepEqual([{ from: 'not_recorded' }, { from: 'edit' }].map(from => detailOf(kept('user/b', 'x', true, { from })).recorded), [false, true]);
    const plain = detailOf(kept('user/b', 'x'));
    assert.deepEqual(plain, { recorded: false, kind: null, why: null, howToApply: null, description: null, absence: false, origin: 'Where it came from isn’t recorded', confirmed: null, due: false, replaces: null, bringsBack: null, automatic: false, byLoop: false, merged: [], earlier: [], loopAsked: null });
    // #1153: what a chain of corrections retired before, the nearest first.
    assert.equal(detailOf(kept('user/e', 'Answer in English.', true, { replaces: 'Answer in German.', brings_back: 'user/f' })).bringsBack, 'user/f');
    const chained = detailOf(kept('user/d', 'Their cat is Tofu.', false, { replaces: 'Their cat is Miso.', earlier: ['Their cat is Biscuit.', 'They have a cat.'] }));
    assert.deepEqual([chained.replaces, chained.earlier], ['Their cat is Miso.', ['Their cat is Biscuit.', 'They have a cat.']]);
    // #857: the loop asked, and why.
    const asked = detailOf(kept('user/c', 'The user lives in York.', false, { check_by: '2026-11-28', due: true, loop_asked: 'They may relocate next spring.' }));
    assert.deepEqual([asked.due, asked.loopAsked], [true, 'They may relocate next spring.']);
    // The memory loop's (WO-058): labelled so, with what it merged.
    const tidied = detailOf(kept('user/k', 'The owner\'s cat is Pepper.', false, { kept_by: 'automatic', from: { from: 'run' }, merged: ['Pepper is a cat.', 'Their cat is Pepper.'] }));
    assert.deepEqual([tidied.byLoop, tidied.merged, tidied.origin], [true, ['Pepper is a cat.', 'Their cat is Pepper.'], 'Asked to remember by a scheduled run']);
    // A chat's automatic keep, or one approved from a run, isn't the loop's.
    assert.equal(detailOf(kept('user/l', 'x', false, { kept_by: 'automatic', from: { from: 'chat', chat: 'local' } })).byLoop, false);
    assert.equal(detailOf(kept('user/m', 'x', true, { kept_by: 'owner', from: { from: 'run' } })).byLoop, false);
    assert.equal(detailOf(kept('user/n', 'x', false, { kept_by: 'automatic', from: undefined })).byLoop, false, 'from before records');
    // Since v28 (WO-062) the loop's says so, kept automatically or approved from its card.
    for (const kept_by of ['automatic', 'owner']) {
        const looped = detailOf(kept('user/o', 'x', kept_by === 'owner', { kept_by, from: { from: 'loop' } }));
        assert.deepEqual([looped.byLoop, looped.origin], [true, 'Kept by the memory loop'], kept_by);
    }
    // Kept automatically (WO-057): labelled so, on its line and in its details.
    const automatic = kept('user/i', 'Pepper is a cat.', false, { kept_by: 'automatic', from: { from: 'chat', chat: 'local' } });
    assert.equal(detailOf(automatic).automatic, true);
    assert.equal(entryOf(automatic).date, 'Kept automatically, Nov 3, 2026');
    assert.equal(detailOf(kept('user/j', 'x', true, { kept_by: 'owner' })).automatic, false);
    assert.equal(entryOf(kept('user/j', 'x', true, { kept_by: 'owner' })).date, 'Approved by you, Nov 3, 2026');
    for (const [kind, words] of [['owner', 'About you'], ['work', 'About your work'], ['pointer', 'Where something is'], ['other', null]])
        assert.equal(detailOf(kept('user/c', 'x', true, { kind })).kind, words, kind);
    for (const [from, words] of [[{ from: 'chat', chat: 'side-1' }, 'Asked to remember in a chat'], [{ from: 'run' }, 'Asked to remember by a scheduled run'], [{ from: 'approval' }, 'Approved by you']])
        assert.equal(detailOf(kept('user/d', 'x', true, { from })).origin, words);
    // Confirmed the day it was kept says nothing more.
    assert.equal(detailOf(kept('user/e', 'x', true, { confirmed_at: AT })).confirmed, null);
    assert.equal(detailOf(kept('user/f', 'x', true, { confirmed_at: null })).confirmed, null);
    assert.equal(detailOf(kept('user/g', 'x', true, { absence: true })).absence, true);
    // From an older broker, saying nothing of where it came from.
    const { from: _unsaid, ...older } = kept('user/h', 'x');
    assert.equal(detailOf(older).origin, 'Where it came from isn’t recorded');
    assert.equal(detailOf({ ...older, from: undefined }).recorded, true, 'a broker that doesn’t say isn’t taken to have said no');
});
test('a listed memory\'s details are kept beside it, and confirming reads the list again', async () => {
    const { client, live } = surface([listed(kept('user/a', 'A', true, { due: true, kind: 'owner' })), moded('automatic'), looped()]);
    client.set('ready');
    await flush();
    assert.equal(live.of('user/a')?.due, true);
    assert.equal(live.of('user/none'), undefined);
    const confirming = surface([memory({ result: 'confirmed' }), listed(kept('user/a', 'A'))]);
    assert.deepEqual(await confirming.live.confirm('user/a'), { ok: true, message: 'Confirmed: it’s still so, as of today.' });
    assert.deepEqual(confirming.client.sent[0], { action: 'manage_memory', op: { op: 'confirm', id: 'user/a' } });
    assert.equal(confirming.client.sent.length, 2);
    assert.equal(confirming.live.of('user/a')?.due, false);
    const cases = [
        [{ kind: 'failed', detail: 'Not connected.' }, /Not connected/, false],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not change your memory/, false],
        [memory({ result: 'not_found' }), /no longer kept/, true],
        [memory({ result: 'forgotten' }), /something else/, false],
        [memory({ result: 'off' }), /HATCHLING_MEMORY_DIR/, false],
    ];
    for (const [reply, says, relists] of cases) {
        const { client, live } = surface(relists ? [reply, listed()] : [reply]);
        const result = await live.confirm('user/a');
        assert.equal(result.ok, false);
        assert.match(result.message, says);
        assert.equal(client.sent.length, relists ? 2 : 1, JSON.stringify(reply));
    }
    // Forgetting answered with a confirmation is something else.
    const odd = surface([memory({ result: 'confirmed' })]);
    assert.match((await odd.live.forget('user/a')).message, /something else/);
});
test('whether memory is automatic is read as a page that says it opens, and set only by the owner', async () => {
    const { client, live, changes } = surface([listed(), moded('automatic'), looped(), listed(kept('user/a', 'A')), moded('automatic'), looped(), used(), forgot(), moded('ask'), memory({ result: 'off' }), memory({ result: 'off' }), memory({ result: 'off' }), memory({ result: 'off' }), memory({ result: 'off' })]);
    assert.equal(live.mode(), 'unread');
    // Not connected, opening reads nothing.
    await live.opened();
    assert.equal(client.sent.length, 0);
    client.set('ready');
    await flush();
    assert.equal(live.mode(), 'automatic');
    // Opened again, what's kept, the mode and the memory loop are read again
    // (#835, WO-058): what background work kept since is listed; the mode,
    // unchanged, isn't drawn again.
    const read = changes();
    await live.opened();
    // And the memory map (WO-062) and what the agent forgot (WO-068), only
    // for the page that shows them.
    assert.deepEqual(client.sent.slice(3).map(action => action.op.op), ['list', 'mode', 'loop', 'usage', 'recently_forgotten']);
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/a']);
    assert.equal(live.usage().kind, 'read');
    assert.deepEqual(live.forgotten(), { kind: 'read', entries: [] });
    assert.equal(changes(), read + 4);
    const drawn = changes();
    assert.deepEqual(await live.setMode(false), { ok: true, message: 'The agent asks you first now: nothing is kept until you approve its words.' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'set_mode', mode: 'ask' } });
    assert.equal(live.mode(), 'ask');
    assert.equal(changes(), drawn + 1);
    // Memory off on this install: nothing listed, no mode, and the setting isn't shown.
    await live.opened();
    assert.equal(live.listed(), 'off');
    assert.equal(live.mode(), 'off');
    assert.equal(live.usage().kind, 'off');
    assert.equal(live.forgotten().kind, 'off');
});
test('how much is kept, and what was forgotten, are read for a page that shows them, once connected (#526)', async () => {
    const { client, live } = surface([listed(), moded('ask'), looped(), used(), forgot(), used(), forgot()]);
    const asked = from => client.sent.slice(from).map(action => action.op.op);
    // Not connected, nothing is asked until it is.
    await live.measure();
    assert.deepEqual([client.sent.length, live.usage().kind], [0, 'unread']);
    client.set('ready');
    await flush();
    assert.deepEqual(asked(3), ['usage', 'recently_forgotten']);
    await live.measure();
    assert.deepEqual(asked(5), ['usage', 'recently_forgotten']);
    assert.deepEqual([live.usage().kind, live.forgotten().kind], ['read', 'read']);
});
test('an edit of the MEMORY file whose answer was too long is told apart: it may have been saved (#1602)', async () => {
    const { live } = surface([{ kind: 'unknown', detail: 'Too long.', tooLong: true }, { kind: 'unknown', detail: 'Lost.' }]);
    assert.deepEqual(await live.saveDocument('t', 'v1', true), { kind: 'failed', message: 'Too long.', tooLong: true });
    assert.deepEqual(await live.saveDocument('t', 'v1', true), { kind: 'failed', message: 'Lost.' });
});
test('how much is kept is measured again once the app changes a memory, where a page has shown it, and on connecting again (#526)', async () => {
    const done = result => memory({ result });
    const ops = (client, from) => client.sent.slice(from).map(action => action.op.op);
    const { client, live } = surface([listed(), moded('ask'), looped(), used(), forgot()]);
    client.set('ready');
    await flush();
    await live.measure();
    for (const [change, answers, asked] of [
        [() => live.forget('user/a'), [done('forgotten'), listed(), used({ items: 3 })], ['forget', 'list', 'usage']],
        [() => live.confirm('user/a'), [done('confirmed'), listed(), used()], ['confirm', 'list', 'usage']],
        [() => live.restore('user/a'), [done('restored'), listed(), used(), forgot()], ['restore', 'list', 'usage', 'recently_forgotten']],
        [() => live.saveDocument('# Memory', 'v1', true), [memory({ result: 'saved', kept: 1, changed: 0, forgotten: 0, text: '', version: 'v2' }), listed(), used()], ['save_document', 'list', 'usage']],
        [async () => { live.observe({ body: { kind: 'confirmation_decided' } }); await flush(); }, [listed(), used(), forgot()], ['list', 'usage', 'recently_forgotten']],
        // What was asked for while the connection was lost is read as it opens again.
        [async () => { client.set('reconnecting'); await live.measure(); client.set('ready'); await flush(); }, [listed(), moded('ask'), looped(), used({ items: 7 }), forgot()], ['list', 'mode', 'loop', 'usage', 'recently_forgotten']],
    ]) {
        const from = client.sent.length;
        client.answers.push(...answers);
        await change();
        assert.deepEqual(ops(client, from), asked);
    }
    assert.equal(live.usage().items, 7);
    // Never shown, it isn't measured.
    const quiet = surface([listed(), moded('ask'), looped(), done('forgotten'), listed()]);
    quiet.client.set('ready');
    await flush();
    await quiet.live.forget('user/a');
    assert.deepEqual([ops(quiet.client, 3), quiet.live.usage().kind], [['forget', 'list'], 'unread']);
});
test('what the agent forgot reads in the page\'s words, and restoring reads both lists again (WO-068)', async () => {
    const day = 86400;
    assert.deepEqual(forgottenOf({ id: 'user/kept-1', content: 'Their cat is Biscuit.', forgotten_at: AT, until: AT + 30 * day }), {
        id: 'user/kept-1', body: 'Their cat is Biscuit.', date: 'Forgotten Nov 3, 2026. You can restore it until Dec 3, 2026.',
    });
    const one = { id: 'user/kept-1', content: 'Their cat is Biscuit.', forgotten_at: AT, until: AT + 30 * day };
    const { client, live } = surface([memory({ result: 'restored' }), listed(kept('user/kept-1', 'Their cat is Biscuit.')), forgot()]);
    assert.deepEqual(await live.restore('user/kept-1'), { ok: true, message: 'Restored. The agent is given it again from the next chat.' });
    assert.deepEqual(client.sent.map(action => action.op), [{ op: 'restore', id: 'user/kept-1' }, { op: 'list' }, { op: 'recently_forgotten' }]);
    assert.deepEqual(live.entries().map(entry => entry.id), ['user/kept-1']);
    assert.deepEqual(live.forgotten(), { kind: 'read', entries: [] });
    // Once read, a decision reads what the agent forgot again with what's kept.
    client.answers.push(listed(kept('user/kept-1', 'Their cat is Biscuit.')), forgot(one));
    live.observe({ seq: 1, ts: 't', body: { kind: 'confirmation_decided', confirmation_id: 'c', revision: 1, decision: 'approve' } });
    await flush();
    assert.deepEqual(client.sent.slice(3).map(action => action.op), [{ op: 'list' }, { op: 'recently_forgotten' }]);
    assert.deepEqual(live.forgotten().entries.map(entry => entry.id), ['user/kept-1']);
    // Gone already, or past 30 days: said so, and both are read again.
    const gone = surface([memory({ result: 'not_found' }), listed(), forgot(one)]);
    const result = await gone.live.restore('user/kept-1');
    assert.equal(result.ok, false);
    assert.match(result.message, /can’t be restored any more/);
    assert.equal(gone.live.forgotten().kind, 'read');
    assert.equal(gone.client.sent.length, 3);
    // Anything else is said, and nothing is read again.
    const cases = [
        [{ kind: 'failed', detail: 'Not connected.' }, /Not connected/],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not change your memory/],
        [memory({ result: 'off' }), /HATCHLING_MEMORY_DIR/],
        [memory({ result: 'failed' }), /Its log says why/],
        [listed(), /something else/],
    ];
    for (const [reply, says] of cases) {
        const { client, live } = surface([reply]);
        const result = await live.restore('kept-1');
        assert.equal(result.ok, false, JSON.stringify(reply));
        assert.match(result.message, says);
        assert.equal(client.sent.length, 1, JSON.stringify(reply));
    }
    // A list of what was forgotten that couldn't be read is said to be.
    const unread = surface([listed(), moded('ask'), looped(), listed(), moded('ask'), looped(), used(), memory({ result: 'failed' })]);
    unread.client.set('ready');
    await flush();
    await unread.live.opened();
    assert.equal(unread.live.forgotten().kind, 'failed');
});
test('what a side chat keeps for itself is read whole, and which chats keep some is said with the list (WO-082)', async () => {
    const page = (next, ...items) => memory({ result: 'listed', kept: items, ...(next === null ? {} : { next }) });
    const { client, live } = surface([
        memory({ result: 'listed', kept: [], in_chats: ['chat-1'] }),
        page('10/chat-1/a', kept('chat-1/a', 'It’s a surprise.')), page(null, kept('chat-1/b', 'For Ines.')),
        forgot({ id: 'chat-1/c', content: 'On Friday.', forgotten_at: AT, until: AT + 30 * 86400 }),
        listed(), memory({ result: 'failed' }), memory({ result: 'off' }), memory({ result: 'off' }),
    ]);
    assert.deepEqual(live.inChats(), []);
    await live.refresh();
    assert.deepEqual([live.inChats(), live.entries()], [['chat-1'], []]);
    const own = await live.ofChat('chat-1');
    assert.deepEqual([own.kind, own.entries.map(({ id }) => id), own.forgotten.map(({ id }) => id)], ['read', ['chat-1/a', 'chat-1/b'], ['chat-1/c']]);
    assert.deepEqual(live.entries(), [], 'and none of it is on the Memory page');
    assert.deepEqual(client.sent.map(({ op }) => op), [{ op: 'list' }, { op: 'list', chat_id: 'chat-1' }, { op: 'list', after: '10/chat-1/a', chat_id: 'chat-1' }, { op: 'recently_forgotten', chat_id: 'chat-1' }]);
    assert.deepEqual(await live.ofChat('chat-1'), { kind: 'failed' });
    assert.deepEqual(await live.ofChat('chat-1'), { kind: 'off' });
    await live.refresh();
    assert.deepEqual(live.inChats(), [], 'memory is off: none');
});
test('how many can’t be read is said with the list they’re left out of, and with a side chat’s own (#1571)', async () => {
    const { live } = surface([
        memory({ result: 'listed', kept: [kept('user/a', 'A')], unread: 2, next: '10/user/a' }), listed(kept('user/b', 'B')),
        memory({ result: 'listed', kept: [], unread: 1 }), forgot(),
        listed(kept('user/a', 'A')), memory({ result: 'listed', kept: [], unread: 3 }), memory({ result: 'failed' }), memory({ result: 'off' }),
    ]);
    assert.equal(live.unreadable(), 0);
    await live.refresh();
    assert.deepEqual([live.entries().map(({ id }) => id), live.unreadable()], [['user/a', 'user/b'], 2]);
    const own = await live.ofChat('chat-1');
    assert.deepEqual([own.entries, own.unreadable, live.unreadable()], [[], 1, 2], 'a chat’s own isn’t counted with the rest');
    await live.refresh();
    assert.equal(live.unreadable(), 0, 'all can be read again');
    await live.refresh();
    await live.refresh();
    assert.deepEqual([live.listed(), live.unreadable()], ['failed', 3], 'as it was last read');
    await live.refresh();
    assert.deepEqual([live.listed(), live.unreadable()], ['off', 0]);
});
test('setting the mode says what it is now, or why it is not set', async () => {
    const { client, live } = surface([listed(), moded('ask'), looped(), moded('automatic'), memory({ result: 'failed' }), { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, memory({ result: 'forgotten' })]);
    client.set('ready');
    await flush();
    assert.equal(live.mode(), 'ask');
    assert.deepEqual(await live.setMode(true), { ok: true, message: 'Memory is automatic: what you tell the agent about yourself is kept at once, unless the conversation read something from outside or it repeats what a skill says. What you ask it to remember in so many words is kept in your own.' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'set_mode', mode: 'automatic' } });
    assert.deepEqual(await live.setMode(false), { ok: false, message: 'Hatchling couldn’t change your memory. Its log says why.' });
    assert.equal(live.mode(), 'automatic');
    assert.equal((await live.setMode(false)).ok, false);
    assert.match((await live.setMode(false)).message, /something else/);
    assert.equal(live.mode(), 'automatic');
});
test('a mode that does not read leaves what was read', async () => {
    const { client, live } = surface([listed(), moded('ask'), looped(), listed(), memory({ result: 'failed' }), looped(), memory({ result: 'failed' }), forgot()]);
    client.set('ready');
    await flush();
    assert.equal(live.usage().kind, 'unread', 'not read on connecting');
    await live.opened();
    assert.equal(client.sent.length, 8);
    assert.equal(live.usage().kind, 'failed');
    assert.equal(live.mode(), 'ask');
});
test('the memory loop\'s time is read from the computer\'s clock by default', async () => {
    const client = new FakeClient([looped({ last_run: Math.floor(Date.now() / 1000) - 7200, merged: 1 })]);
    const live = new LiveMemory(client, () => { }, () => 'r1');
    await live.setLoop(true);
    assert.deepEqual(live.loop(), { kind: 'read', on: true, said: 'Tidied 2 hours ago: merged 1.', nothing: null, elsewhere: null, left: [], reads: null });
});
test('the owner\'s memory is read as one document when asked, and each answer is said (WO-059)', async () => {
    const text = '# Memory\n\n## About you\n\n- Pepper is the owner\'s cat. <!-- m:user/m2 -->\n';
    const { client, live, changes } = surface([
        memory({ result: 'document', text, version: 'v1' }),
        memory({ result: 'off' }),
        memory({ result: 'failed' }),
        { kind: 'unsent', detail: 'Not connected.' },
    ]);
    assert.deepEqual(live.memoryDocument(), { kind: 'unread' });
    assert.deepEqual(await live.readDocument(), { kind: 'read', text, version: 'v1' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'document' } });
    assert.deepEqual(live.memoryDocument(), { kind: 'read', text, version: 'v1' });
    assert.deepEqual(await live.readDocument(), { kind: 'off' });
    assert.deepEqual(await live.readDocument(), { kind: 'failed' });
    assert.deepEqual(await live.readDocument(), { kind: 'failed' });
    assert.equal(changes(), 4);
});
test('the newest memory\'s day is the cover\'s date: none when nothing is kept, or memory is off (WO-059)', async () => {
    const { live } = surface([
        listed(kept('user/a', 'A', true, { kept_at: AT - 86400 * 3 }), kept('user/b', 'B', true, { kept_at: AT })),
        listed(),
        listed(kept('user/a', 'A')),
        memory({ result: 'off' }),
    ]);
    assert.equal(live.newest(), null);
    await live.refresh();
    assert.equal(live.newest(), 'Nov 3, 2026');
    await live.refresh();
    assert.equal(live.newest(), null);
    await live.refresh();
    assert.equal(live.newest(), 'Nov 3, 2026');
    await live.refresh();
    assert.equal(live.newest(), null);
});
test('a document too long to send is said as that, and any other answer lost isn’t', async () => {
    const { live } = surface([{ kind: 'unknown', detail: 'Too long.', tooLong: true }, { kind: 'unknown', detail: 'Lost.' }]);
    assert.deepEqual(await live.readDocument(), { kind: 'too_long' });
    assert.deepEqual(live.memoryDocument(), { kind: 'too_long' });
    assert.deepEqual(await live.readDocument(), { kind: 'failed' });
});
test('a change answered with the document is said as unexpected', async () => {
    const { live } = surface([memory({ result: 'document', text: '# Memory\n', version: 'v' })]);
    assert.match((await live.forget('user/a')).message, /answered with something else/);
});
test('the document reads without its references, and says when nothing is kept (WO-059)', () => {
    assert.equal(readable('# Memory\n\n## About you\n\n- Pepper is a cat. <!-- m:user/m2 -->\n- Two lines.\n  The second. <!-- m:user/m_3-x -->\n'), '# Memory\n\n## About you\n\n- Pepper is a cat.\n- Two lines.\n  The second.\n');
    // Only a reference's exact shape, at a line's end: anything else is the memory's words.
    for (const kept of ['- See <!-- m:user/a --> here.\n', '- <!-- m:user/a b -->\n', '- <!-- x:user/a -->\n', '- <!--m:user/a-->\n', `- <!-- m:user/${'a'.repeat(129)} -->\n`]) {
        assert.equal(readable(`# Memory\n\n${kept}`), `# Memory\n\n${kept}`, kept);
    }
    assert.equal(readable('# Memory\n'), '# Memory\n\nNothing kept yet.\n');
});
test('the MEMORY file is saved or previewed by the broker, and each answer is said (WO-059)', async () => {
    const after = '# Memory\n\n## About you\n\n- New. <!-- m:user/n -->\n';
    const { client, live, changes } = surface([
        memory({ result: 'would_save', kept: 1, changed: 2, forgotten: 3 }),
        memory({ result: 'saved', kept: 1, changed: 0, forgotten: 0, text: after, version: 'v2' }),
        listed(kept('user/n', 'New.')),
        memory({ result: 'changed_since', text: after, version: 'v3' }),
        listed(kept('user/n', 'New.')),
        memory({ result: 'changed_since', text: after, version: 'v3' }),
        memory({ result: 'not_saved', bullet: 2, reason: 'why' }),
        memory({ result: 'failed' }),
        { kind: 'unsent', detail: 'Not connected.' },
        memory({ result: 'listed', kept: [] }),
    ]);
    assert.deepEqual(await live.saveDocument('t', 'v1', false), { kind: 'would', kept: 1, changed: 2, forgotten: 3 });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'save_document', text: 't', version: 'v1', confirm: false } });
    const before = changes();
    assert.deepEqual(await live.saveDocument('t', 'v1', true), { kind: 'saved', kept: 1, changed: 0, forgotten: 0, text: after, version: 'v2' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'list' } }, 'saved, what is kept is read again');
    assert.deepEqual(live.memoryDocument(), { kind: 'read', text: after, version: 'v2' });
    assert.ok(changes() > before);
    assert.deepEqual(await live.saveDocument('t', 'v2', true), { kind: 'changed_since', text: after, version: 'v3' });
    assert.deepEqual(client.sent.at(-1), { action: 'manage_memory', op: { op: 'list' } }, 'some of it may be saved, so what is kept is read again');
    assert.deepEqual(live.memoryDocument(), { kind: 'read', text: after, version: 'v3' });
    await live.saveDocument('t', 'v2', false);
    assert.equal(client.sent.at(-1).op.op, 'save_document', 'a look at what it would do reads nothing more');
    assert.deepEqual(await live.saveDocument('t', 'v3', false), { kind: 'not_saved', bullet: 2, reason: 'why' });
    assert.deepEqual(await live.saveDocument('t', 'v3', false), { kind: 'failed', message: 'Hatchling couldn’t change your memory. Its log says why.', answered: true });
    assert.deepEqual(await live.saveDocument('t', 'v3', false), { kind: 'failed', message: 'Not connected.' });
    assert.match((await live.saveDocument('t', 'v3', false)).message, /answered with something else/);
});
/** The owner's messages beside their memories, as LiveSaid stands there: what it was told, and whether any is kept. */
const beside = (answers, isAny = false) => {
    const client = new FakeClient(answers);
    const told = [];
    const said = { stayed: (...what) => told.push(what), isAny: () => said.any, any: isAny, show: id => { told.push(id); return Promise.resolve(said.answer); }, shown: id => said.words.get(id) ?? null, answer: { ok: true, message: '' }, words: new Map() };
    return { client, told, said, live: new LiveMemory(client, () => { }, () => 'r', () => AT, said) };
};
test('a memory forgotten says how many of the owner’s messages went with it, and that some stayed (WO-081)', async () => {
    const STAYED = [{ id: 'said/4', at: AT, chat_id: 'local', text: 'x' }];
    for (const [went, words] of [
        [{}, ''],
        [{ messages: 1 }, ' One message of yours went too, for good.'],
        [{ messages: 3, alike: 1, stayed: STAYED }, ' 3 messages of yours went too, for good. One other mentions it or a part of it and is still kept: look under What you’ve said, on your Memory page.'],
        [{ alike: 2 }, ' 2 others mention it or a part of it and are still kept: look under What you’ve said, on your Memory page.'],
        [{ unread: true }, ' Some of your messages couldn’t be read, so one that says it may still be there.'],
    ]) {
        const { live, told } = beside([memory({ result: 'forgotten', ...went }), listed()]);
        assert.deepEqual(await live.forget('user/a'), { ok: true, message: `Forgotten. The agent isn’t given it any more.${words}` });
        assert.deepEqual(told, [[went.alike ?? 0, went.stayed ?? []]]);
        // The same of one taken out of the MEMORY file, beside what the save did.
        const file = beside([memory({ result: 'saved', kept: 0, changed: 0, forgotten: 1, text: '', version: 'v2', ...went }), listed()]);
        assert.deepEqual(await file.live.saveDocument('t', 'v1', true), { kind: 'saved', kept: 0, changed: 0, forgotten: 1, text: '', version: 'v2', ...(words === '' ? {} : { messages: words.trim() }) });
        assert.deepEqual(file.told, [[went.alike ?? 0, went.stayed ?? []]]);
    }
    // A save that forgot nothing leaves what's said of an earlier one.
    const kept = beside([memory({ result: 'saved', kept: 1, changed: 0, forgotten: 0, text: '', version: 'v2' }), listed(), memory({ result: 'failed' })]);
    await kept.live.saveDocument('t', 'v1', true);
    await kept.live.forget('user/a');
    assert.deepEqual(kept.told, []);
});
test('a hosted model’s say over all the messages is offered while any is kept for the agent to search (WO-081)', async () => {
    const { live, said } = beside([looped({ server: 'openrouter.ai:443' }), looped({})]);
    said.any = true;
    assert.deepEqual(live.loop(), { kind: 'unread' });
    await live.setLoop(true);
    assert.deepEqual(live.loop().reads, { server: 'openrouter.ai:443', name: 'openrouter.ai', on: false });
    said.any = false;
    assert.equal(live.loop().reads, null);
    said.any = true;
    await live.setLoop(true);
    assert.equal(live.loop().reads, null, 'a model on this computer needs no say');
});
test('any save answer to another change is said as unexpected, and a memory written in the file says so', async () => {
    const { live } = surface([
        memory({ result: 'would_save', kept: 0, changed: 0, forgotten: 0 }),
        memory({ result: 'saved', kept: 0, changed: 0, forgotten: 0, text: '', version: '' }),
        memory({ result: 'changed_since', text: '', version: '' }),
        memory({ result: 'not_saved', bullet: 0, reason: '' }),
    ]);
    for (let i = 0; i < 4; i++)
        assert.match((await live.forget('user/a')).message, /answered with something else/);
    assert.equal(detailOf(kept('user/e', 'Mine.', true, { from: { from: 'edit' } })).origin, 'Written by you in your MEMORY file');
    assert.equal(entryOf(kept('user/e', 'Mine.', true, { from: { from: 'edit' } })).date, 'Written by you, Nov 3, 2026');
});
test('the memory map says what is kept, where it came from, and how much the agent can be shown (WO-062)', () => {
    const map = usageOf(measured({
        items: 9,
        bytes: 3 * 1024,
        sources: [
            { from: { from: 'chat', chat: 'local' }, items: 3, bytes: 1000 },
            { from: { from: 'chat', chat: 'side-1' }, items: 1, bytes: 10 },
            { from: { from: 'chat', chat: 'side-2' }, items: 3, bytes: 10 },
            { from: { from: 'loop' }, items: 1, bytes: 10 },
            { from: { from: 'run' }, items: 1, bytes: 10 },
        ],
        scopes: [
            { scope: 'user', items: 8, bytes: 2048, last_recalled: AT - 3600, last_changed: AT - 86400 },
            { scope: 'project', items: 1, bytes: 10, last_recalled: null, last_changed: AT - 3 * 86400 },
            { scope: 'elsewhere', items: 0, bytes: 0 },
        ],
        shown: 3,
        never_recalled: 2,
        idle: 1,
        document_bytes: 5 * 1024,
        document_items: 9,
    }), AT);
    assert.deepEqual(map.sources, [
        { label: 'Other chats', items: 4, share: 4 / 9 },
        { label: 'Your chat', items: 3, share: 3 / 9 },
        { label: 'The memory loop', items: 1, share: 1 / 9 },
        { label: 'Scheduled runs', items: 1, share: 1 / 9 },
    ]);
    assert.deepEqual(map.scopes, [
        { label: 'Yours', items: 8, size: '2 KB', lastUsed: 'today', lastChanged: 'yesterday' },
        { label: 'This machine’s work', items: 1, size: '10 bytes', lastUsed: 'never', lastChanged: '3 days ago' },
        { label: 'elsewhere', items: 0, size: '0 bytes', lastUsed: 'never', lastChanged: 'never' },
    ]);
    assert.equal(map.size, '3 KB');
    assert.equal(map.health, 'Hatchling can show the agent about a third of your memory at once. 2 memories have never been used, and 1 hasn’t been used in 90 days.');
    assert.equal(map.file, 'Your MEMORY file is 5 KB of 48 KB, with 9 of 500 memories.');
    assert.deepEqual(usageOf(measured(), AT).sources, []);
    assert.equal(usageOf(measured(), AT).health, 'Nothing is kept yet.');
    assert.deepEqual(usageOf(measured({ items: 0, sources: [{ from: { from: 'edit' }, items: 0, bytes: 0 }] }), AT).sources, [{ label: 'Your MEMORY file', items: 0, share: 0 }]);
});
test('the map\'s words: sources, sizes, ages and shares', () => {
    const named = from => usageOf(measured({ items: 1, sources: [{ from, items: 1, bytes: 1 }] }), AT).sources[0].label;
    assert.deepEqual(['approval', 'edit', 'not_recorded'].map(from => named({ from })), ['Approved by you', 'Your MEMORY file', 'Not recorded']);
    assert.deepEqual([sizeOf(1), sizeOf(2), sizeOf(1024), sizeOf(1536 * 1024)], ['1 byte', '2 bytes', '1 KB', '1.5 MB']);
    assert.deepEqual([agoOf(undefined, AT), agoOf(AT + 50, AT), agoOf(AT - 59 * 86400, AT), agoOf(AT - 60 * 86400, AT)], ['never', 'today', '59 days ago', 'Sep 4, 2026']);
    assert.deepEqual([shareOf(5, 0), shareOf(9, 9), shareOf(3, 4), shareOf(2, 3), shareOf(1, 2), shareOf(1, 4), shareOf(1, 5), shareOf(1, 1000), shareOf(7, 100)], ['all', 'all', 'about three quarters', 'about two thirds', 'about half', 'about a quarter', 'about a fifth', 'less than one in a hundred', 'about 7 in a hundred']);
    assert.equal(healthOf(measured({ items: 4, shown: 4 })), 'Hatchling can show the agent all of your memory at once.');
    assert.equal(healthOf(measured({ items: 4, shown: 4, unread: 1 })), 'Of your memory that can be read, Hatchling can show the agent all at once.');
    assert.equal(healthOf(measured({ unread: 1 })), 'There’s nothing to show here, but some of what’s kept can’t be read.');
    assert.deepEqual([usageOf(measured(), AT).unreadable, usageOf(measured({ unread: 2 }), AT).unreadable], [0, 2]);
    assert.equal(healthOf(measured({ items: 4, shown: 2, never_recalled: 1, idle: 2 })), 'Hatchling can show the agent about half of your memory at once. 1 memory has never been used, and 2 haven’t been used in 90 days.');
    assert.equal(healthOf(measured({ items: 4, shown: 1, idle: 3 })), 'Hatchling can show the agent about a quarter of your memory at once. 3 haven’t been used in 90 days.');
});
test('what the memory loop left out is listed, the newest first, and what a message says only once it was asked for (WO-081)', async () => {
    const left = [
        { why: 'unanswered' }, { why: 'secret', at: AT - 86400 }, { why: 'only_that_day', at: AT, message: 'said/7' },
    ];
    const { live, told, said } = beside([looped({ left })]);
    await live.setLoop(true);
    assert.deepEqual(live.loop().left, [
        { why: 'It mattered that day, not later.', day: 'Nov 3, 2026', message: 'said/7', words: null },
        { why: 'It held a secret.', day: 'Nov 2, 2026', message: null, words: null },
        { why: 'It passed over this message twice.', day: null, message: null, words: null },
    ]);
    assert.deepEqual(await live.showLeft('said/7'), { ok: true, message: '' });
    assert.deepEqual(told, ['said/7']);
    said.words.set('said/7', 'The hall is free.');
    assert.deepEqual(live.loop().left.map(({ words }) => words), ['The hall is free.', null, null]);
    // Deleted since, it says nothing any more.
    said.words.clear();
    assert.equal(live.loop().left[0].words, null);
    said.answer = { ok: false, message: 'Gone.' };
    assert.deepEqual(await live.showLeft('said/7'), { ok: false, message: 'Gone.' });
    // Alone, with no messages beside it, there's none to show.
    const alone = surface([looped({ left })]).live;
    await alone.setLoop(true);
    assert.equal(alone.loop().left[0].words, null);
    assert.equal((await alone.showLeft('said/7')).ok, false);
});
test('the memory loop says which messages it passed over, once and twice (WO-081)', () => {
    const report = answers => ({ on: true, last_run: AT - 7200, merged: 0, corrected: 0, kept: 1, asked: 0, waiting: 0, answers });
    const says = answers => loopSaid(report(answers), AT).replace('Tidied 2 hours ago: kept 1.', '');
    assert.equal(says({ found: 3, nothing: 2, again: 0, unanswered: 0 }), '');
    assert.equal(says({ again: 1 }), ' It passed over 1 message, and reads it once more the next night.');
    assert.equal(says({ again: 2, unanswered: 1 }), ' It passed over 2 messages, and reads them once more the next night. It passed over 1 message twice, and doesn’t read it again.');
    assert.equal(says({ unanswered: 3 }), ' It passed over 3 messages twice, and doesn’t read them again.');
    assert.equal(says({ pasted: 1 }), ' 1 message was long, or in three or more parts, so it may be pasted text, and wasn’t read as your own words.');
    assert.equal(says({ again: 1, pasted: 2 }), ' It passed over 1 message, and reads it once more the next night. 2 messages were long, or in three or more parts, so they may be pasted text, and weren’t read as your own words.');
});
test('a lasting wish says when the owner said it, and another memory of the loop doesn’t (WO-081)', () => {
    const from = { from: 'loop' };
    const wish = kept('user/a', 'Write prices as 40 euros.', false, { from, said_at: AT });
    assert.equal(detailOf(wish).origin, 'Kept by the memory loop: you said so on Nov 3, 2026');
    assert.equal(detailOf({ ...wish, said_at: undefined }).origin, 'Kept by the memory loop');
});
