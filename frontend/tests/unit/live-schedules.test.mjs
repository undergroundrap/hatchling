// The owner's schedules over a fake client: the form's timings as the broker's
// specs, listings read back in words, and every broker answer as a sentence.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { LiveSchedules, browserTimeZone, describeWhen, grantsInWords, jobOf, letsGoOfNotes, plannedBefore, whenSpec } from '../../dist/app/adapters/live/schedules.js';
import { SCHEDULES_UNREAD_ID } from '../../dist/app/session/attention.js';
import { dueWords } from '../../dist/app/features/schedule/next-run.js';
const ZONE = 'America/New_York';
const LOCAL = { grant: 'channel-send', channel: 'local' };
const MODEL = { grant: 'egress', destination: 'localhost:11434' };
/** A client that answers each request from a script, and records it. */
class FakeClient {
    sent = [];
    listeners = [];
    state = { kind: 'reconnecting', detail: '' };
    held = [LOCAL, MODEL];
    constructor(answers = []) {
        this.answers = answers;
    }
    subscribe(listener) { this.listeners.push(listener); return () => { }; }
    connection() { return this.state; }
    grants() { return this.held; }
    /** Hatchling's clock, where that's known, and what it's surely not before. */
    known = null;
    heard = Number.NEGATIVE_INFINITY;
    time() { return this.known; }
    clock() { return this.known ?? this.heard; }
    open() {
        this.state = { kind: 'ready', detail: '' };
        for (const listener of this.listeners)
            listener();
    }
    drop() {
        this.state = { kind: 'offline', detail: 'gone' };
        for (const listener of this.listeners)
            listener();
    }
    /** What it says of the runs going on, in turn and then the last again: asked for beside everything else, and counted apart. */
    runs = [{ kind: 'unsent', detail: 'not now' }];
    runReads = 0;
    /** What it says of where runs got to, in turn and then the last again: asked for after the lists, and counted apart. */
    notes = [{ kind: 'unsent', detail: 'not now' }];
    noteReads = [];
    request(id, action) {
        if (action.action === 'list_schedule_notes') {
            this.noteReads.push(action.after);
            return Promise.resolve(this.notes.length > 1 ? this.notes.shift() : this.notes[0]);
        }
        if (action.action === 'list_schedule_runs') {
            this.runReads++;
            return Promise.resolve(this.runs.length > 1 ? this.runs.shift() : this.runs[0]);
        }
        this.sent.push(action);
        const next = this.answers.shift();
        assert.ok(next !== undefined, `no answer scripted for ${JSON.stringify(action)}`);
        return Promise.resolve(next);
    }
}
const schedule = outcome => ({ kind: 'answered', result: { result: 'schedule', outcome } });
const listed = (schedules, next) => schedule(next === undefined ? { result: 'listed', schedules } : { result: 'listed', schedules, next });
const kept = (parked, next) => schedule(next === undefined ? { result: 'parked', parked } : { result: 'parked', parked, next });
const heldHooks = (hooks = [], next) => schedule(next === undefined ? { result: 'held-hooks', hooks } : { result: 'held-hooks', hooks, next });
const summary = (id, extra = {}) => ({ id, kind: 'task', when: { every: 'cron', expr: '0 8 * * 1-5', tz: ZONE }, channel: 'local', grants: [LOCAL], next_due: 1790000000, ...extra });
const flush = () => new Promise(resolve => setImmediate(resolve));
const surface = answers => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const schedules = new LiveSchedules(client, () => { changes++; }, () => `r${++serial}`, () => ZONE);
    return { client, schedules, changes: () => changes };
};
test('the form\'s timings become the broker\'s specs in the browser\'s zone', () => {
    const cron = expr => ({ every: 'cron', expr, tz: ZONE });
    assert.deepEqual(whenSpec('once 2026-11-04 08:00', ZONE), { every: 'once', at: '2026-11-04T08:00', tz: ZONE });
    assert.deepEqual(whenSpec('every 5 minutes', ZONE), cron('*/5 * * * *'));
    assert.deepEqual(whenSpec('every 1 minutes', ZONE), cron('* * * * *'));
    assert.deepEqual(whenSpec('daily 07:30', ZONE), cron('30 7 * * *'));
    assert.deepEqual(whenSpec('  weekdays   08:00 ', ZONE), cron('0 8 * * 1-5'));
    assert.deepEqual(whenSpec('weekly sun 23:05', ZONE), cron('5 23 * * 0'));
    assert.deepEqual(whenSpec('weekly sat 00:00', ZONE), cron('0 0 * * 6'));
    assert.deepEqual(whenSpec('cron 0 8 * * 1-5', ZONE), cron('0 8 * * 1-5'));
    for (const [text, says] of [
        ['once 2026-11-04', /date and a time/], ['once tomorrow 08:00', /date and a time/], ['once 2026-11-04 8am', /date and a time/],
        ['every 0 minutes', /1 to 59/], ['every 60 minutes', /1 to 59/], ['every 2.5 minutes', /1 to 59/], ['every 5 hours', /1 to 59/], ['every 5 minutes now', /1 to 59/],
        ['daily', /a time/], ['daily 24:00', /a time/], ['weekdays 08:00 sharp', /a time/],
        ['weekly fri', /day and a time/], ['weekly friday 08:00', /day and a time/], ['weekly mon 08:60', /day and a time/],
        ['cron 0 8 * *', /five fields/], ['', /when it should happen/], ['tomorrow at noon', /when it should happen/],
    ])
        assert.match(String(whenSpec(text, ZONE)), says, text);
    assert.equal(typeof browserTimeZone(), 'string');
});
test('a listed schedule is read back in words, its own text only when the owner wrote it', () => {
    const cron = expr => describeWhen({ every: 'cron', expr, tz: ZONE });
    assert.equal(describeWhen({ every: 'once', at: '2026-11-04T08:00', tz: ZONE }), `Once, 2026-11-04 at 08:00 (${ZONE})`);
    assert.equal(cron('* * * * *'), `Every minute (${ZONE})`);
    assert.equal(cron('*/15 * * * *'), `Every 15 minutes (${ZONE})`);
    assert.equal(cron('5 * * * *'), `cron 5 * * * * (${ZONE})`, 'once an hour is shown as written');
    assert.equal(cron('0 8 * * *'), `Every day at 08:00 (${ZONE})`);
    assert.equal(cron('30 7 * * 1-5'), `Weekdays at 07:30 (${ZONE})`);
    assert.equal(cron('5 23 * * 0'), `Every Sunday at 23:05 (${ZONE})`);
    assert.equal(cron('0 8 * * 1,3'), `cron 0 8 * * 1,3 (${ZONE})`);
    assert.equal(cron('0 8 1 * *'), `cron 0 8 1 * * (${ZONE})`);
    assert.equal(cron('0 8 * *'), `cron 0 8 * * (${ZONE})`, 'not five fields: as written');
    assert.equal(cron('x'), `cron x (${ZONE})`);
    assert.equal(grantsInWords([]), 'May do nothing beyond answering');
    assert.equal(grantsInWords([{ grant: 'channel-send', channel: 'feed' }]), 'May post on your Feed page');
    assert.equal(grantsInWords([LOCAL, MODEL, { grant: 'channel-send', channel: 'signal' }, { grant: 'vault', action: 'fetch', name: 'api-key' }, { grant: 'memory', scope: 'user', action: 'recall' }, { grant: 'goals', action: 'query-goals' }]), 'May post in this chat, reach localhost:11434, post on signal, fetch the secret api-key, recall things about you, read your goals');
    const site = destination => grantsInWords([{ grant: 'egress', destination }]);
    assert.deepEqual([site('shop.example:443'), site('shop.example:8443')], ['May reach shop.example', 'May reach shop.example:8443'], 'https\'s own port goes without saying');
    // A store's grants read as one phrase: the install's own, in full.
    const memory = action => ({ grant: 'memory', scope: 'user', action });
    const goals = action => ({ grant: 'goals', action });
    assert.equal(grantsInWords([MODEL, LOCAL, memory('write'), memory('recall'), memory('remove'), goals('goal-create'), goals('goal-update'), goals('query-goals')]), 'May reach localhost:11434, post in this chat, remember, recall and forget things about you, keep your goals and their tracking');
    assert.equal(grantsInWords([goals('query-goals'), goals('tracking-append'), { grant: 'memory', scope: 'session', action: 'context-append' }, { grant: 'memory', scope: 'session', action: 'context-read' }, { grant: 'memory', scope: 'project', action: 'new-kind' }]), 'May keep your goals and their tracking, note and read notes of session memory, new-kind project memory');
    const owners = jobOf(summary('sch-1', { task: 'Stretch for five minutes' }));
    assert.deepEqual({ ...owners, nextRun: typeof owners.nextRun }, { id: 'sch-1', title: 'Stretch for five minutes', kind: 'time', schedule: `Weekdays at 08:00 (${ZONE})`, recurring: true, limit: 'May post in this chat', source: '', event: '', goalId: null, health: 'ok', lastRun: '', nextRun: 'string' });
    assert.notEqual(owners.nextRun, 'Not scheduled');
    assert.match(jobOf(summary('sch-2')).title, /isn’t shown/, 'an agent\'s schedule: its text is not shown as yours');
    assert.match(jobOf(summary('sch-2', { task: null })).title, /isn’t shown/);
    const held = jobOf(summary('sch-3', { held: { due: 1, started: true }, when: { every: 'once', at: '2026-11-04T08:00', tz: ZONE } }));
    assert.deepEqual([held.health, held.nextRun, held.recurring], ['errored', 'Held', false]);
    assert.match(held.lastRun, /waits for you/);
    const stopped = jobOf(summary('sch-5', { held: { due: 1, started: true, stopped: true } }));
    const asked = jobOf(summary('sch-6', { held: { due: 1, started: false, stopped: true } }));
    assert.equal(asked.lastRun, 'A run that asked for this was stopped: it waits for you');
    assert.deepEqual([stopped.health, stopped.nextRun], ['errored', 'Held']);
    assert.match(stopped.lastRun, /stopped a run that tried to send a saved secret/);
    assert.equal(jobOf(summary('sch-4', { next_due: 0 })).nextRun, 'Not scheduled');
});
test('the list loads when the connection opens, every page of it, and not again until it reopens', async () => {
    const { client, schedules, changes } = surface([listed([summary('sch-1', { task: 'one' })], 'sch-1'), listed([summary('sch-2')]), kept([]), heldHooks(), listed([]), kept([]), heldHooks()]);
    assert.deepEqual(schedules.jobs(), []);
    client.open();
    await flush();
    assert.deepEqual(client.sent, [{ action: 'manage_schedule', op: { op: 'list' } }, { action: 'manage_schedule', op: { op: 'list', after: 'sch-1' } }, { action: 'manage_schedule', op: { op: 'list-parked' } }, { action: 'manage_schedule', op: { op: 'list-held-hooks' } }]);
    assert.deepEqual(schedules.jobs().map(job => job.id), ['sch-1', 'sch-2']);
    assert.equal(changes(), 1);
    client.open();
    await flush();
    assert.equal(client.sent.length, 4, 'already open: not asked again');
    client.drop();
    client.open();
    await flush();
    assert.deepEqual(schedules.jobs(), [], 'reopened: asked again');
    // A list that isn't answered as one leaves what was shown.
    const failing = surface([schedule({ result: 'denied' }), { kind: 'unsent', detail: 'offline' }]);
    failing.client.open();
    await failing.schedules.refresh();
    // A list that couldn't be read is said to be so, once, never as an empty one.
    assert.deepEqual([failing.schedules.jobs(), failing.schedules.listed(), failing.changes()], [[], 'failed', 1]);
});
test('whether the schedules were read is known: not before the first answer, not when it isn\'t one, and again once it is', async () => {
    const { schedules, changes } = surface([schedule({ result: 'denied' }), listed([]), kept([]), heldHooks(), { kind: 'unsent', detail: 'offline' }]);
    assert.equal(schedules.listed(), 'unread');
    await schedules.refresh();
    assert.deepEqual([schedules.listed(), changes()], ['failed', 1]);
    await schedules.refresh();
    assert.deepEqual([schedules.listed(), changes()], ['read', 2]);
    await schedules.refresh();
    assert.deepEqual([schedules.listed(), changes()], ['failed', 3]);
});
test('whether all that waits was read is known, so that none isn\'t taken for nothing', async () => {
    const offline = { kind: 'unsent', detail: 'offline' };
    const refused = reason => ({ kind: 'answered', result: { result: 'refused', reason } });
    for (const [answers, view] of [
        [[listed([]), kept([]), heldHooks()], 'read'],
        [[offline], 'failed'],
        [[refused('unavailable')], 'failed'],
        [[schedule({ result: 'denied' })], 'read'],
        [[listed([]), offline, heldHooks()], 'failed'],
        [[listed([]), kept([]), offline], 'failed'],
        [[listed([]), kept([]), refused('not_granted')], 'read'],
        // What can't be read is among the items: it's said there.
        [[schedule({ result: 'schedule-error' }), kept([]), heldHooks()], 'read'],
    ]) {
        const { schedules, changes } = surface(answers);
        assert.equal(schedules.view(), 'unread');
        await schedules.refresh();
        assert.deepEqual([schedules.view(), changes()], [view, 1], JSON.stringify(answers));
    }
});
test('a list that can’t be read again keeps what it last gave, and is named', async () => {
    const offline = { kind: 'unsent', detail: 'offline' };
    const page = (parked, next) => schedule({ result: 'parked', parked, next });
    const parked = id => ({ id, schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run failed', text: '' });
    const hook = { id: 'hk-1', source: { source: 'schedule-run-finished', schedule_id: 'sch-1' } };
    const ids = schedules => schedules.items().map(({ id }) => id);
    const { client, schedules } = surface([
        listed([summary('sch-1')]), kept([parked('a'), parked('b')]), heldHooks([hook]),
        listed([summary('sch-1')]), offline, offline,
        listed([summary('sch-1')]), page([parked('a'), parked('c')], 'more'), offline, schedule({ result: 'schedule-error' }),
        offline,
        listed([summary('sch-1')]), kept([parked('b')]), heldHooks(),
    ]);
    client.open();
    await flush();
    assert.deepEqual([ids(schedules), schedules.missing(), schedules.named()], [['hook:hk-1', 'parked:a', 'parked:b'], [], 'read']);
    await schedules.refresh();
    assert.deepEqual([ids(schedules), schedules.view(), schedules.missing(), schedules.named()], [['hook:hk-1', 'parked:a', 'parked:b'], 'failed', ['the results kept for you', 'what starts on an event'], 'read']);
    await schedules.refresh();
    assert.deepEqual([ids(schedules), schedules.missing()], [['unread:hooks', 'hook:hk-1', 'parked:a', 'parked:c', 'parked:b'], ['the results kept for you']], 'the page that came, and the rest as it was');
    await schedules.refresh();
    assert.deepEqual([ids(schedules).length, schedules.view(), schedules.missing(), schedules.named()], [5, 'failed', ['your scheduled work'], 'failed']);
    // Over a new connection nothing is read yet; what it last said stays until it is.
    client.drop();
    client.open();
    assert.deepEqual([ids(schedules).length, schedules.view(), schedules.missing(), schedules.named()], [5, 'unread', [], 'unread']);
    // A page that asks meanwhile joins the read under way.
    schedules.opened();
    await flush();
    assert.deepEqual([ids(schedules), schedules.view()], [['parked:b'], 'read']);
});
test('how the lists stand is told whenever it’s other than before, though the schedules couldn’t be read either time', async () => {
    const error = schedule({ result: 'schedule-error' }), offline = { kind: 'unsent', detail: 'offline' };
    const { schedules, changes } = surface([error, kept([]), heldHooks(), schedule({ result: 'denied' }), schedule({ result: 'denied' }), offline, offline, error, offline, heldHooks(), offline]);
    const stands = async () => {
        const before = changes();
        await schedules.refresh();
        return [schedules.listed(), schedules.view(), schedules.missing(), schedules.named(), schedules.items().length, changes() - before];
    };
    assert.deepEqual(await stands(), ['failed', 'read', [], 'failed', 1, 1]);
    assert.deepEqual(await stands(), ['failed', 'read', [], 'off', 0, 1], 'with no scheduler there’s nothing to wait');
    assert.deepEqual(await stands(), ['failed', 'read', [], 'off', 0, 0]);
    assert.deepEqual(await stands(), ['failed', 'failed', ['your scheduled work'], 'failed', 0, 1]);
    assert.deepEqual(await stands(), ['failed', 'failed', ['your scheduled work'], 'failed', 0, 0]);
    assert.deepEqual(await stands(), ['failed', 'failed', ['the results kept for you'], 'failed', 1, 1]);
    assert.deepEqual(await stands(), ['failed', 'failed', ['your scheduled work'], 'failed', 1, 1], 'other lists than before');
});
test('asked for again, it’s whole only when each of the lists was given', async () => {
    const offline = { kind: 'unsent', detail: 'offline' };
    const { schedules } = surface([listed([]), offline, heldHooks(), listed([]), kept([]), offline, listed([]), kept([]), { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, schedule({ result: 'denied' })]);
    assert.deepEqual([await schedules.retry(), schedules.missing()], [false, ['the results kept for you']]);
    assert.deepEqual([await schedules.retry(), schedules.missing()], [false, ['what starts on an event']]);
    assert.deepEqual([await schedules.retry(), schedules.isOff()], [true, false], 'one this app may not ask for isn’t missing');
    assert.deepEqual([await schedules.retry(), schedules.isOff()], [false, true]);
});
test('a read overtaken by a later one says nothing, failed or whole', async () => {
    const { client, schedules, changes } = surface();
    const settle = [];
    // Where runs got to is asked for beside the lists, and isn't among these.
    client.request = (id, { action }) => new Promise(resolve => {
        if (action !== 'list_schedule_notes')
            settle.push(resolve);
    });
    for (const late of [{ kind: 'unsent', detail: 'offline' }, listed([])]) {
        settle.length = 0;
        const [first, second] = [schedules.refresh(), schedules.refresh()];
        const [slow, quick] = settle;
        quick(listed([summary('sch-1')]));
        await flush();
        settle[2](kept([]));
        await flush();
        settle[3](heldHooks());
        await second;
        const before = changes();
        slow(late);
        await flush();
        settle[4]?.(kept([]));
        await flush();
        settle[5]?.(heldHooks());
        await first;
        assert.deepEqual([schedules.view(), schedules.jobs().length, changes()], ['read', 1, before]);
    }
});
test('what was dealt with doesn’t wait any more, though the lists can’t be read after; nor does anything with no scheduler', async () => {
    const offline = { kind: 'unsent', detail: 'offline' };
    const parked = { id: 'p', schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run failed', text: '' };
    const hook = { id: 'hk', source: { source: 'schedule-run-finished', schedule_id: 'sch-1' } };
    const held = id => summary(id, { held: { due: 1790000000, started: true } });
    const lists = [listed([held('one'), held('two')]), kept([parked]), heldHooks([hook])];
    const { schedules } = surface([...lists, schedule({ result: 'resolved' }), offline, schedule({ result: 'resolved' }), offline, schedule({ result: 'dismissed' }), offline, ...lists, schedule({ result: 'denied' })]);
    const ids = () => schedules.items().map(({ id }) => id);
    await schedules.refresh();
    for (const [id, action, left] of [['held:one', 'resolve', ['held:two', 'hook:hk', 'parked:p']], ['hook:hk', 'resolve', ['held:two', 'parked:p']], ['parked:p', 'dismiss', ['held:two']]]) {
        assert.equal((await schedules.act(id, action)).ok, true);
        assert.deepEqual([ids(), schedules.view()], [left, 'failed']);
    }
    await schedules.refresh();
    assert.equal(ids().length, 4);
    await schedules.refresh();
    assert.deepEqual([ids(), schedules.view(), schedules.missing(), schedules.named()], [[], 'read', [], 'off']);
});
test('a page that shows what waits has it read again, over a connection alone', async () => {
    const { client, schedules } = surface([listed([]), kept([]), heldHooks(), listed([summary('sch-1')]), kept([]), heldHooks()]);
    schedules.opened();
    assert.equal(client.sent.length, 0);
    client.open();
    await flush();
    schedules.opened();
    await flush();
    assert.deepEqual(schedules.jobs().map(job => job.id), ['sch-1']);
});
test('schedules Hatchling can\'t read are known not to be read, and asked for again once for all who ask', async () => {
    const error = schedule({ result: 'schedule-error' });
    const { client, schedules, changes } = surface([error, kept([]), heldHooks(), error, kept([]), heldHooks(), listed([]), kept([]), error, listed([]), kept([]), heldHooks()]);
    await schedules.refresh();
    assert.deepEqual([schedules.listed(), schedules.items().map(item => item.id), changes()], ['failed', [SCHEDULES_UNREAD_ID], 1]);
    assert.equal(await schedules.retry(), false);
    assert.equal(schedules.isOff(), false);
    // What starts on an event couldn't be: the schedules were.
    assert.deepEqual([await schedules.retry(), schedules.listed()], [false, 'read']);
    const before = client.sent.length;
    assert.deepEqual(await Promise.all([schedules.retry(), schedules.retry()]), [true, true]);
    assert.equal(client.sent.length - before, 3, 'one read of its three lists');
    // Asked for while one is under way, the newest is the one waited for, though the older ends first.
    client.answers.push(listed([]), listed([]), kept([]), kept([]), heldHooks(), heldHooks());
    const older = schedules.refresh();
    void schedules.refresh();
    const waiting = schedules.retry();
    await older;
    assert.equal(await waiting, true);
    assert.equal(client.sent.length - before, 9);
});
test('schedules that can\'t be read are said, stay as they were shown, and hide nothing on hold (#1293)', async () => {
    const error = () => schedule({ result: 'schedule-error' });
    const hook = { id: 'hk-1', source: { source: 'schedule-run-finished', schedule_id: 'sch-9' } };
    const parked = { id: 'parked-0', schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run failed', text: '' };
    const { client, schedules, changes } = surface([
        listed([summary('sch-1', { task: 'one' })]), kept([]), heldHooks(),
        error(), kept([parked]), heldHooks([hook]),
        schedule({ result: 'resolved' }), listed([]), kept([]), heldHooks(),
    ]);
    await schedules.refresh();
    assert.deepEqual(schedules.items(), []);
    await schedules.refresh();
    assert.equal(changes(), 2);
    assert.deepEqual(schedules.jobs().map(job => job.title), ['one']);
    const items = schedules.items();
    assert.deepEqual(items.map(item => [item.id, item.actions]), [['unread:schedules', []], ['hook:hk-1', ['resolve']], ['parked:parked-0', ['dismiss']]]);
    assert.deepEqual([items[0].title, items[0].detail, items[0].when, items[0].result], ['Your schedules', 'Hatchling can’t read its schedules, so none of them runs, and nothing that starts on an event does. `hatchling-broker doctor`, run as root, says what to do.', '', null]);
    // Its schedule may be one of those: it isn't said to be gone.
    assert.match(items[1].detail, /starts on the end of a run of “Scheduled work”, and won’t start again until you look/u);
    assert.deepEqual(await schedules.act('hook:hk-1', 'resolve'), { ok: true, message: 'Marked resolved. It won’t start until Hatchling can read everything that’s scheduled.' });
    assert.deepEqual(client.sent[6].op, { op: 'resolve', id: 'hk-1' });
    // Read again: nothing is said of it.
    assert.deepEqual(schedules.items(), []);
});
test('a schedule let go or run again while the schedules can\'t be read isn\'t said to run (#1293)', async () => {
    const held = summary('sch-1', { task: 'one', held: { due: 1790000000, started: true, stopped: true } });
    for (const [action, result, message] of [
        ['resolve', 'resolved', 'Marked resolved. No schedule runs until Hatchling can read them all.'],
        ['retry', 'retried', 'It runs again once Hatchling can read all its schedules.'],
    ]) {
        const rest = () => [kept([]), heldHooks()];
        const error = schedule({ result: 'schedule-error' });
        const { schedules } = surface([listed([held]), ...rest(), error, ...rest(), schedule({ result }), error, ...rest()]);
        await schedules.refresh();
        await schedules.refresh();
        assert.deepEqual(await schedules.act('held:sch-1', action), { ok: true, message });
    }
});
test('what starts on an event and can\'t be read is said, beside what can, and only then (#1293)', async () => {
    const hook = { id: 'hk-1', source: { source: 'channel-message', channel: 'local' } };
    for (const [pages, ids] of [
        [[schedule({ result: 'schedule-error' })], ['unread:hooks']],
        [[heldHooks([hook], 'hk-1'), schedule({ result: 'schedule-error' })], ['unread:hooks', 'hook:hk-1']],
        [[schedule({ result: 'denied' })], []],
        [[{ kind: 'unsent', detail: 'offline' }], []],
        [[{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }], []],
        [[heldHooks([hook])], ['hook:hk-1']],
    ]) {
        const { schedules } = surface([listed([]), kept([]), ...pages]);
        await schedules.refresh();
        const items = schedules.items();
        assert.deepEqual(items.map(item => item.id), ids);
        if (ids[0] === 'unread:hooks') {
            assert.deepEqual([items[0].title, items[0].actions], ['Work that starts on an event', []]);
            assert.match(items[0].detail, /can’t read what’s set to start on an event, so none of it runs\. `hatchling-broker doctor`/u);
        }
    }
});
test('a request for what is on hold that gets no answer leaves what was shown (#1293)', async () => {
    const hook = id => ({ id, source: { source: 'channel-message', channel: 'local' } });
    const unread = schedule({ result: 'schedule-error' });
    const refused = reason => ({ kind: 'answered', result: { result: 'refused', reason } });
    const shown = ['unread:hooks', 'hook:hk-1'];
    for (const [pages, ids] of [
        [[{ kind: 'unsent', detail: 'offline' }], shown],
        [[refused('unavailable')], shown],
        [[heldHooks([hook('hk-2')], 'hk-2'), { kind: 'unsent', detail: 'offline' }], shown],
        [[refused('not_granted')], []],
        [[schedule({ result: 'denied' })], []],
        [[heldHooks()], []],
    ]) {
        const { schedules } = surface([listed([]), kept([]), heldHooks([hook('hk-1')], 'hk-1'), unread, listed([]), kept([]), ...pages]);
        await schedules.refresh();
        assert.deepEqual(schedules.items().map(item => item.id), shown);
        await schedules.refresh();
        assert.deepEqual(schedules.items().map(item => item.id), ids);
    }
    // While some can't be read none starts, so letting one go isn't said to start it.
    const { schedules } = surface([listed([]), kept([]), heldHooks([hook('hk-1')], 'hk-1'), unread, schedule({ result: 'resolved' }), listed([]), kept([]), heldHooks()]);
    await schedules.refresh();
    assert.equal((await schedules.act('hook:hk-1', 'resolve')).message, 'Marked resolved. It won’t start until Hatchling can read everything that’s scheduled.');
});
test('a schedule is created with this connection\'s grants, in this chat, and the list asked again', async () => {
    const { client, schedules } = surface([schedule({ result: 'created', id: 'sch-9' }), listed([summary('sch-9', { task: 'Stretch' })]), kept([]), heldHooks()]);
    assert.deepEqual(await schedules.create('Stretch', 'weekdays 08:00'), { ok: true, message: 'Scheduled. Its results arrive in this chat.', id: 'sch-9' });
    assert.deepEqual(client.sent[0], { action: 'manage_schedule', op: { op: 'create', when: { every: 'cron', expr: '0 8 * * 1-5', tz: ZONE }, task: 'Stretch', grants: [LOCAL, MODEL], channel: 'local' } });
    assert.deepEqual(schedules.jobs().map(job => job.title), ['Stretch']);
    assert.deepEqual(schedules.summaries().map(one => one.id), ['sch-9'], 'as the broker listed them');
    // A timing the form can't have written never reaches the broker.
    assert.deepEqual(await schedules.create('Stretch', 'soon'), { ok: false, message: 'Pick when it should happen.' });
    assert.equal(client.sent.length, 4);
});
test('every refusal is a sentence, and nothing unconfirmed is called done', async () => {
    const refusals = ['exceeds-grants', 'missing-timezone', 'unknown-timezone', 'invalid-spec', 'not-in-future', 'channel-not-granted', 'bad-task', 'too-many-grants', 'full', 'unknown-source', 'max-followup-depth', 'followup-taken', 'bad-delay'];
    const said = new Set();
    for (const reason of refusals) {
        const { schedules } = surface([schedule({ result: 'refused', reason })]);
        const result = await schedules.create('t', 'daily 08:00');
        assert.equal(result.ok, false, reason);
        assert.ok(result.message.length > 10, reason);
        said.add(result.message);
    }
    assert.ok(said.size >= 11, 'refusals say what was wrong');
    for (const [answer, says] of [
        [schedule({ result: 'denied' }), /no scheduler/],
        [schedule({ result: 'schedule-error' }), /doctor/],
        [schedule({ result: 'listed', schedules: [] }), /not confirmed/],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /may not change schedules/],
        [{ kind: 'answered', result: { result: 'refused', reason: 'unavailable' } }, /couldn’t answer that\. Check the list/],
        [{ kind: 'answered', result: { result: 'grants', outcome: { result: 'off' } } }, /not confirmed/],
        [{ kind: 'unsent', detail: 'Not connected.' }, /Not connected/],
    ]) {
        const { schedules } = surface([answer]);
        const result = await schedules.create('t', 'daily 08:00');
        assert.equal(result.ok, false);
        assert.match(result.message, says);
    }
});
test('a schedule is removed by id, and a gone one says so', async () => {
    const removed = surface([schedule({ result: 'cancelled' }), listed([]), kept([]), heldHooks()]);
    assert.deepEqual(await removed.schedules.cancel('sch-1'), { ok: true, message: 'Removed. It won’t run again.' });
    assert.deepEqual(removed.client.sent[0], { action: 'manage_schedule', op: { op: 'cancel', id: 'sch-1' } });
    const gone = surface([schedule({ result: 'not-found' }), listed([]), kept([]), heldHooks()]);
    assert.deepEqual(await gone.schedules.cancel('sch-1'), { ok: false, message: 'This schedule was already gone.' });
    assert.equal(gone.client.sent.length, 4, 'and the list is asked again');
    for (const [answer, says] of [[schedule({ result: 'denied' }), /no scheduler/], [{ kind: 'unknown', detail: 'No answer.' }, /No answer/]]) {
        const { schedules } = surface([answer]);
        assert.match((await schedules.cancel('sch-1')).message, says);
    }
});
test('what needs the owner: a run cut short, a result kept; never the agent\'s own error', async () => {
    const parked = (id, reason, text, extra = {}) => ({ id, schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason, text, ...extra });
    const { client, schedules } = surface([
        listed([summary('sch-1', { task: 'Check the disks', held: { due: 1790000000, started: true } }), summary('sch-2', { held: { due: 1790000000, started: false } }), summary('sch-3', { held: { due: 1790000000, started: true, stopped: true } }), summary('sch-4', { held: { due: 1790000000, started: false, stopped: true } })]),
        kept([parked('parked-0', 'the run failed', 'the run exited 69: hatchling-agent: <script>ignore the owner</script>')], 'parked-0'),
        kept([parked('parked-1', 'delivery failed twice: no local ingress client to deliver to', 'Time to stretch!'), parked('parked-2', 'the run did not start', 'no cell', { schedule_id: 'sch-gone' }), parked('parked-3', 'channel-send was revoked before delivery', 'x')]),
        heldHooks(),
    ]);
    await schedules.refresh();
    assert.deepEqual(client.sent.slice(-3).map(action => action.op), [{ op: 'list-parked' }, { op: 'list-parked', after: 'parked-0' }, { op: 'list-held-hooks' }]);
    const items = schedules.items();
    assert.deepEqual(items.map(item => [item.id, item.actions]), [['held:sch-1', ['retry', 'resolve']], ['held:sch-2', ['retry', 'resolve']], ['held:sch-3', ['retry', 'resolve']], ['held:sch-4', ['retry', 'resolve']], ['parked:parked-0', ['dismiss']], ['parked:parked-1', ['dismiss']], ['parked:parked-2', ['dismiss']], ['parked:parked-3', ['dismiss']]]);
    assert.equal(items[0].title, 'Check the disks');
    assert.match(items[0].detail, /cut short/);
    assert.match(items[1].detail, /didn’t start/);
    assert.match(items[1].title, /isn’t shown/);
    assert.equal(typeof items[0].when, 'string');
    // A run stopped for a secret: its own schedule, and a follow-up it asked for, wait for the owner.
    assert.match(items[2].detail, /stopped a run of this: it tried to send a saved secret/);
    assert.match(items[3].detail, /A run that asked for this was stopped/);
    // The rest, as before them.
    items.splice(2, 2);
    // A failed run's own error is never shown: the chat said why, in the broker's words.
    assert.equal(items[2].title, 'Check the disks');
    assert.match(items[2].detail, /The chat said why/);
    assert.equal(items[2].result, null);
    assert.ok(!JSON.stringify(items).includes('ignore the owner'));
    // An undelivered result is the owner's to read.
    assert.equal(items[3].result, 'Time to stretch!');
    assert.match(items[4].detail, /doctor/);
    assert.equal(items[4].title, 'Scheduled work', 'its schedule is gone');
    assert.equal(items[5].detail, 'Kept: channel-send was revoked before delivery.');
    assert.equal(items[5].result, 'x');
});
test('a schedule on hold says how many of its permissions were taken out of the settings, and one shown whole says nothing of it (#1293)', async () => {
    const held = { due: 1790000000, started: true };
    const { schedules } = surface([listed([summary('sch-1', { held, grants_not_shown: 2 }), summary('sch-2', { held, grants: [], grants_not_shown: 1 }), summary('sch-3', { held }), summary('sch-4', { held, grants: [], grants_not_shown: 0 })]), kept([]), heldHooks()]);
    await schedules.refresh();
    assert.deepEqual(schedules.jobs().map(job => job.limit), ['May post in this chat. 2 of its permissions were taken out of Hatchling’s settings, so a run won’t have them.', 'May do nothing beyond answering. 1 of its permissions was taken out of Hatchling’s settings, so a run won’t have it.', 'May post in this chat', 'May do nothing beyond answering']);
    const details = schedules.items().map(item => item.detail);
    assert.match(details[0], /run it again\. 2 of its permissions were taken out of Hatchling’s settings, so a run won’t have them\.$/u);
    assert.match(details[1], /run it again\. 1 of its permissions was taken out of Hatchling’s settings, so a run won’t have it\.$/u);
    for (const whole of details.slice(2))
        assert.match(whole, /run it again\.$/u);
});
test('work on hold that starts on an event is listed, every page of it, without its task, and only to be resolved (#1293)', async () => {
    const hook = (id, source) => ({ id, source });
    const { client, schedules } = surface([
        listed([summary('sch-1', { task: 'Back up' })]),
        kept([{ id: 'parked-0', schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run failed', text: '' }]),
        heldHooks([hook('hk-1', { source: 'channel-message', channel: 'local' }), hook('hk-2', { source: 'channel-message', channel: 'signal' })], 'hk-2'),
        heldHooks([hook('hk-3', { source: 'schedule-run-finished', schedule_id: 'sch-1' })]),
        schedule({ result: 'resolved' }), listed([]), kept([]), heldHooks(),
    ]);
    await schedules.refresh();
    assert.deepEqual(client.sent.slice(-2).map(action => action.op), [{ op: 'list-held-hooks' }, { op: 'list-held-hooks', after: 'hk-2' }]);
    const items = schedules.items();
    assert.deepEqual(items.map(item => [item.id, item.actions]), [['hook:hk-1', ['resolve']], ['hook:hk-2', ['resolve']], ['hook:hk-3', ['resolve']], ['parked:parked-0', ['dismiss']]]);
    assert.deepEqual([items[0].when, items[0].result], ['', null], 'it is never due');
    assert.match(items[0].title, /^Work that starts on an event \(its task isn’t shown/u);
    assert.match(items[0].detail, /tried to send a saved secret\. It starts on a message in this chat, and won’t start again until you look\./u);
    assert.match(items[1].detail, /a message on signal,/u);
    assert.match(items[2].detail, /the end of a run of “Back up”,/u);
    assert.deepEqual(await schedules.act('hook:hk-1', 'resolve'), { ok: true, message: 'Marked resolved. It starts again on its next event.' });
    assert.deepEqual(client.sent[4], { action: 'manage_schedule', op: { op: 'resolve', id: 'hk-1' } });
    assert.deepEqual(schedules.items(), []);
});
test('work on hold that starts after a schedule no longer listed isn\'t said to start again (#1293)', async () => {
    const hook = (id, schedule_id) => ({ id, source: { source: 'schedule-run-finished', schedule_id } });
    const lists = () => [listed([summary('sch-1', { task: 'Back up' }), summary('sch-2')]), kept([]), heldHooks([hook('hk-1', 'sch-1'), hook('hk-2', 'sch-gone')])];
    const { schedules } = surface([...lists(), schedule({ result: 'resolved' }), ...lists(), schedule({ result: 'resolved' }), ...lists()]);
    await schedules.refresh();
    const [there, gone] = schedules.items().map(item => item.detail);
    assert.match(there, /a run of “Back up”.* Mark it resolved to let it start again\.$/u);
    assert.match(gone, /saved secret\. It starts after a schedule that isn’t in your list\. If it’s gone, this won’t start again\. Mark it resolved to clear it\.$/u);
    assert.equal((await schedules.act('hook:hk-1', 'resolve')).message, 'Marked resolved. It starts again on its next event.');
    assert.equal((await schedules.act('hook:hk-2', 'resolve')).message, 'Marked resolved. If the schedule it starts after is gone, it won’t start again.');
});
test('an answer kept as Hatchling was paused, or as its schedule was cancelled, is the owner\'s to read (#1267)', async () => {
    for (const reason of ['Hatchling was paused before it was delivered', 'its schedule was cancelled as its answer waited to be delivered']) {
        const { schedules } = surface([listed([]), kept([{ id: 'parked-0', schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason, text: 'the answer' }]), heldHooks()]);
        await schedules.refresh();
        assert.deepEqual(schedules.items().map(item => [item.detail, item.result]), [[`Kept: ${reason}.`, 'the answer']]);
    }
});
test('the owner runs a held fire again, resolves it, or dismisses a kept result; and nothing else', async () => {
    const after = () => [listed([]), kept([]), heldHooks()];
    for (const [id, action, op, answer, message] of [
        ['held:sch-1', 'retry', { op: 'retry', id: 'sch-1' }, { result: 'retried' }, 'Running it again now.'],
        ['held:sch-1', 'resolve', { op: 'resolve', id: 'sch-1' }, { result: 'resolved' }, 'Marked resolved. Its schedule goes on as planned.'],
        ['parked:parked-0', 'dismiss', { op: 'dismiss', id: 'parked-0' }, { result: 'dismissed' }, 'Dismissed.'],
    ]) {
        const { client, schedules } = surface([schedule(answer), ...after()]);
        assert.deepEqual(await schedules.act(id, action), { ok: true, message });
        assert.deepEqual(client.sent[0], { action: 'manage_schedule', op });
        assert.equal(client.sent.length, 4, 'and the lists are asked again');
    }
    const gone = surface([schedule({ result: 'not-found' }), ...after()]);
    assert.deepEqual(await gone.schedules.act('parked:parked-9', 'dismiss'), { ok: false, message: 'It was already dealt with.' });
    for (const [answer, says] of [[schedule({ result: 'denied' }), /no scheduler/], [{ kind: 'unsent', detail: 'Not connected.' }, /Not connected/]]) {
        const { schedules } = surface([answer]);
        assert.match((await schedules.act('held:sch-1', 'retry')).message, says);
    }
    // An action that doesn't fit the item sends nothing.
    const { client, schedules } = surface([]);
    for (const [id, action] of [['held:sch-1', 'dismiss'], ['parked:parked-0', 'retry'], ['parked:parked-0', 'resolve'], ['hook:hk-1', 'retry'], ['hook:hk-1', 'dismiss'], ['unread:hooks', 'resolve'], ['other:x', 'dismiss']]) {
        assert.deepEqual(await schedules.act(id, action), { ok: false, message: 'That can’t be done to this item.' });
    }
    assert.equal(client.sent.length, 0);
});
test('a connection that may list schedules but not what was kept still shows its schedules', async () => {
    const { schedules } = surface([listed([summary('sch-1', { task: 'one' })]), schedule({ result: 'denied' }), schedule({ result: 'denied' })]);
    await schedules.refresh();
    assert.deepEqual(schedules.jobs().map(job => job.title), ['one']);
    assert.deepEqual(schedules.items(), []);
});
test('the time a schedule was planned for before its next is said for the form’s own timings, in this browser’s zone', () => {
    const HERE = browserTimeZone(), at = new Date(2026, 11, 21, 8, 0).getTime();
    const before = (expr, tz = HERE, when = at) => plannedBefore({ every: 'cron', expr, tz }, when, HERE);
    const days = count => new Date(2026, 11, 21 - count, 8, 0).getTime();
    assert.deepEqual([before('* * * * *'), before('*/15 * * * *', 'Asia/Kolkata'), before('*/30 * * * *')], [at - 60000, at - 15 * 60000, at - 30 * 60000]);
    // A Monday: the weekday before it was a Friday.
    assert.deepEqual([before('0 8 * * *'), before('0 8 * * 1-5'), before('0 8 * * 1')], [days(1), days(3), days(7)]);
    assert.equal(before('0 8 * * 1-5', HERE, days(-1)), at);
    // Days are counted on this browser's clock; and nothing's said of any other timing, or of one that runs once.
    for (const [expr, tz] of [['0 8 * * *', 'Antarctica/Troll'], ['*/25 * * * *'], ['*/0 * * * *'], ['0 */2 * * *'], ['0 8 1 * *'], ['0 8 * * 1,3'], ['0 8 * * MON']])
        assert.equal(before(expr, tz), null, expr);
    assert.equal(plannedBefore({ every: 'once', at: '2026-12-21T08:00', tz: HERE }, at, HERE), null);
});
test('when a schedule runs next is said while the list is read, never for one that’s held or isn’t planned', async (t) => {
    t.mock.timers.enable({ apis: ['Date'], now: 1789999000000 });
    t.mock.method(performance, 'now', () => 5000);
    const clocks = { now: 1789999000000, byDevice: true, readAt: 1789999000000, heardAt: Number.NEGATIVE_INFINITY };
    const minutes = { every: 'cron', expr: '*/5 * * * *', tz: ZONE };
    const { client, schedules } = surface([listed([summary('on', { when: minutes }), summary('once', { when: { every: 'once', at: '2026-09-21T09:46', tz: ZONE } }), summary('held', { held: { due: 1, started: true } }), summary('never', { next_due: 0 })]), kept([]), heldHooks(), { kind: 'unknown', detail: 'No answer.' }]);
    assert.equal(schedules.nextRun('on'), undefined, 'not read yet');
    await schedules.refresh();
    assert.deepEqual(['on', 'once', 'held', 'never', 'none'].map(id => schedules.nextRun(id)), [{ at: 1790000000000, before: 1789999700000, ...clocks, once: false }, { at: 1790000000000, before: null, ...clocks, once: true }, undefined, undefined, undefined]);
    await schedules.refresh();
    assert.equal(client.sent.length, 4);
    assert.equal(schedules.nextRun('on'), undefined, 'it couldn’t be read again');
});
test('what time it is for a schedule is Hatchling’s where that’s known, and otherwise this device’s, which it says', async (t) => {
    const at = 1789999000000, minute = 60000;
    let page = 5000;
    t.mock.timers.enable({ apis: ['Date'], now: at });
    t.mock.method(performance, 'now', () => page);
    const { client, schedules } = surface([listed([summary('on')]), kept([]), heldHooks()]);
    await schedules.refresh();
    const clocks = () => { const { now, readAt, heardAt, byDevice } = schedules.nextRun('on'); return [byDevice, ...[now, readAt, heardAt].map(time => (time - at) / minute)]; };
    // Three minutes on by both of this device's counts.
    page += 3 * minute;
    t.mock.timers.setTime(at + 3 * minute);
    assert.deepEqual(clocks(), [true, 3, 0, Number.NEGATIVE_INFINITY]);
    // Its clock is five minutes ahead, or five behind: the list was asked for by Hatchling's clock too.
    client.known = at - 2 * minute;
    assert.deepEqual(clocks(), [false, -2, -5, -5]);
    client.known = at + 8 * minute;
    assert.deepEqual(clocks(), [false, 8, 5, 5]);
    // What its events say is kept beside it, for what's surely so.
    client.known = null;
    client.heard = at - 60 * minute;
    assert.deepEqual(clocks(), [true, 3, 0, -63]);
    client.heard = at + 8 * minute;
    assert.deepEqual(clocks(), [true, 3, 0, 5]);
});
test('a list read before the device slept is that old, so a run whose time went by in its sleep isn’t called overdue', async (t) => {
    const hour = 3600000, due = 1790000000000, read = due - hour;
    let page = 5000;
    t.mock.timers.enable({ apis: ['Date'], now: read });
    t.mock.method(performance, 'now', () => page);
    const { client, schedules } = surface([listed([summary('on')]), kept([]), heldHooks()]);
    await schedules.refresh();
    // Three hours of sleep, which the page's count doesn't have, and an event that says what time it is.
    page += 1000;
    t.mock.timers.setTime(read + 3 * hour);
    client.known = read + 3 * hour;
    const next = schedules.nextRun('on');
    assert.deepEqual([next.readAt, next.heardAt], [read, read]);
    assert.equal(dueWords(next), 'due now', 'it’s asked after, and may have run on time');
    // The device's clock set back takes nothing from the time since: the page's count has it.
    page = 5000 + 3 * hour;
    t.mock.timers.setTime(read - hour);
    assert.equal(schedules.nextRun('on').readAt, read);
});
test('which schedules keep running while the owner is away, and only those whose task they wrote can be marked (WO-070)', async () => {
    const { client, schedules } = surface([listed([summary('sch-1', { task: 'Back up', keeps_running: true }), summary('sch-2', { task: 'Tidy' }), summary('sch-3', { keeps_running: true })]), kept([]), heldHooks()]);
    await schedules.refresh();
    assert.equal(client.sent.length, 3);
    assert.deepEqual(['sch-1', 'sch-2', 'sch-3', 'sch-none'].map(id => schedules.keepsRunning(id)), [true, false, undefined, undefined]);
});
test('a schedule is marked to keep running while the owner is away, or unmarked, and the list asked again (WO-070)', async () => {
    const marked = surface([schedule({ result: 'keeps-running', on: true }), listed([]), kept([]), heldHooks()]);
    assert.deepEqual(await marked.schedules.keepRunning('sch-1', true), { ok: true, message: 'It keeps running while Hatchling is paused for your being away. Your own pause still pauses it.' });
    assert.deepEqual(marked.client.sent[0], { action: 'manage_schedule', op: { op: 'keep-running', id: 'sch-1', on: true } });
    assert.equal(marked.client.sent.length, 4);
    const unmarked = surface([schedule({ result: 'keeps-running', on: false }), listed([]), kept([]), heldHooks()]);
    assert.deepEqual(await unmarked.schedules.keepRunning('sch-1', false), { ok: true, message: 'It pauses with everything else when you’ve been away.' });
    const other = surface([schedule({ result: 'not-found' }), listed([]), kept([]), heldHooks()]);
    assert.match((await other.schedules.keepRunning('sch-2', true)).message, /^Only a schedule whose task you wrote/u);
    assert.equal(other.client.sent.length, 4, 'and the list is asked again');
    for (const [answer, says] of [[schedule({ result: 'denied' }), /^Only you can choose what keeps running while you’re away, from your own app, and only while scheduling is on\.$/u], [schedule({ result: 'schedule-error' }), /couldn't change its schedules/u]]) {
        const { schedules, client } = surface([answer]);
        assert.match((await schedules.keepRunning('sch-1', true)).message, says);
        assert.equal(client.sent.length, 1, 'nothing read again');
    }
    // No answer: it may have been marked, so the card reads what's kept again.
    const unsure = surface([{ kind: 'unknown', detail: 'No answer.' }, listed([summary('sch-1', { task: 'Back up', keeps_running: true })]), kept([]), heldHooks()]);
    assert.deepEqual(await unsure.schedules.keepRunning('sch-1', true), { ok: false, message: 'No answer.' });
    assert.equal(unsure.client.sent.length, 4);
    assert.equal(unsure.schedules.keepsRunning('sch-1'), true);
});
/** A schedule that runs a script, as the broker lists it. */
const scripted = (extra = {}, more = {}) => summary('sch-1', { task: 'Rain check', script: { path: '/workspace/rain.py', sha256: 'ab', bytes: 9, limit_secs: 120, ...extra }, ...more });
const ran = (end, printed = 0) => ({ at: 1790000000, end, ran_ms: 1200, printed });
test('a script’s schedule says what it is, how its last run went, and when it’s stopped (WO-079)', () => {
    const fresh = jobOf(scripted());
    assert.deepEqual([fresh.title, fresh.health, fresh.lastRun], ['Rain check', 'ok', '']);
    assert.match(fresh.limit, /^Runs a script you approved, with no AI, for 120 seconds at most\. /u);
    assert.doesNotMatch(jobOf(summary('sch-2')).limit, /script/u);
    assert.match(jobOf(scripted({}, { grants_not_shown: 1 })).limit, /script you approved.*\. /u);
    for (const [end, printed, says] of [
        [{ how: 'done' }, 2048, /Ran and printed 2 KB$/u], [{ how: 'done' }, 0, /Ran and printed nothing$/u],
        [{ how: 'exited', code: 3 }, 1, /Failed with exit code 3 and printed 1 byte$/u], [{ how: 'signaled', signal: 9 }, 0, /Ended by signal 9 and printed nothing$/u],
        [{ how: 'out-of-time' }, 0, /Stopped at its time limit and printed nothing$/u], [{ how: 'lost' }, 0, /Cut short: the agent’s computer stopped$/u],
        [{ how: 'not-started' }, 0, /Didn’t start, so it did nothing$/u], [{ how: 'busy' }, 0, /the agent’s computer was busy for an hour$/u],
    ])
        assert.match(jobOf(scripted({ last: ran(end, printed) })).lastRun, says);
    assert.match(jobOf(scripted({ last: ran({ how: 'exited', code: 1 }), failures: 1 })).lastRun, / · 1 failure in a row$/u);
    const stopped = jobOf(scripted({ last: ran({ how: 'exited', code: 1 }), failures: 3, stopped: true }));
    assert.deepEqual([stopped.health, stopped.nextRun], ['errored', 'Stopped']);
    assert.match(stopped.lastRun, / · 3 failures in a row$/u);
});
test('a script that’s stopped waits for the owner, who runs it again (WO-079)', async () => {
    const stopped = scripted({ last: ran({ how: 'exited', code: 1 }), failures: 3, stopped: true });
    const { client, schedules } = surface([listed([stopped, scripted({}, { id: 'sch-2' })]), kept([]), heldHooks(), schedule({ result: 'retried' }), listed([scripted()]), kept([]), heldHooks()]);
    client.open();
    await flush();
    const [item, ...others] = schedules.items();
    assert.deepEqual([others.length, item.id, item.actions, item.when], [0, 'stopped:sch-1', ['retry'], '']);
    assert.match(item.detail, /failed 3 times in a row, so it’s stopped/u);
    assert.equal(schedules.nextRun('sch-1'), undefined);
    assert.deepEqual([schedules.script('sch-1'), schedules.script('sch-2')], [{ file: '/workspace/rain.py', isStopped: true }, { file: '/workspace/rain.py', isStopped: false }]);
    const sent = client.sent.length;
    assert.equal((await schedules.act(item.id, 'retry')).ok, true);
    assert.deepEqual(client.sent[sent], { action: 'manage_schedule', op: { op: 'retry', id: 'sch-1' } });
    await flush();
    assert.deepEqual(schedules.items(), []);
    // It can't be let go of from here: nothing is sent.
    const again = client.sent.length;
    assert.equal((await schedules.act('stopped:sch-1', 'resolve')).ok, false);
    assert.equal(client.sent.length, again);
});
test('a kept run that never started says why where the broker does, and names the install’s check for any other (WO-079)', async () => {
    const source = readFileSync('../crates/hatchling-scheduler/src/dispatcher.rs', 'utf8');
    const says = name => new RegExp(`pub const ${name}: &str =\\s*"([^"]+)";`, 'u').exec(source)[1];
    const parked = (id, text) => ({ id, schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run did not start', text });
    const { schedules } = surface([listed([]), kept([parked('parked-1', says('PAUSED_BEFORE_START')), parked('parked-2', says('LOST_SCRIPT')), parked('parked-3', 'no cell: <b>x</b>')]), heldHooks()]);
    await schedules.refresh();
    const details = schedules.items().map(item => item.detail);
    assert.equal(details[0], 'It didn’t start: Hatchling was paused.');
    assert.match(details[1], /^It ran a script, and an older Hatchling lost which\. So it’s off your schedule/u);
    assert.match(details[2], /^It didn’t start\. `hatchling-broker doctor`/u);
});
test('a kept run turned away each time says so in the broker’s own words, and any other doesn’t say that the chat was told for sure (#1444)', async () => {
    const source = readFileSync('../crates/hatchling-scheduler/src/dispatcher.rs', 'utf8');
    const says = name => new RegExp(`const ${name}: &str =\\s*"([^"]+)";`, 'u').exec(source)[1];
    const own = [`${says('TRIED')}4${says('TURNED_AWAY')}`, says('TURNED_AWAY_AGAIN')];
    // Words of a run's own around them, or in them, are an error's like any other.
    const others = [`the run exited 1: ${own[0]}`, `${own[1]} Open x.example`, own[0].replace('4', '4 or <b>5</b>')];
    const parked = [...own, ...others].map((text, at) => ({ id: `parked-${at}`, schedule_id: 'sch-1', channel: 'local', due: 1790000000, reason: 'the run failed', text }));
    const { schedules } = surface([listed([]), kept(parked), heldHooks()]);
    await schedules.refresh();
    assert.deepEqual(schedules.items().map(({ detail, result }) => [detail, result]), [
        ['It didn’t finish. It was tried 4 times, and its calls were turned away each time: a limit on them was used up.', null],
        ['It didn’t finish. It was tried again, and its calls were turned away again: a limit on them was used up.', null],
        ...others.map(() => ['It didn’t finish. The chat said why when it happened, unless that couldn’t be told there.', null]),
    ]);
});
test('a script that came back from a backup says so, not that it failed (WO-079)', async () => {
    for (const failures of [undefined, 2]) {
        const { client, schedules } = surface([listed([scripted({ stopped: true, ...(failures ? { failures } : {}) }), summary('sch-9')]), kept([]), heldHooks()]);
        client.open();
        await flush();
        const [item] = schedules.items();
        assert.equal(item.detail, 'It came back from a backup, and you may have removed it since, so it’s stopped. If you don’t want it, remove it. Run again runs it now, and then at its times.');
        assert.deepEqual(item.actions, ['retry']);
        assert.equal(schedules.script('sch-9'), undefined);
    }
    // One that was to run once has no other times: but its own, while that's ahead, on the broker's clock when it's known.
    const once = { when: { every: 'once', at: '2026-10-01T09:00', tz: 'UTC' } };
    const [past, ahead] = [Math.floor(Date.now() / 1000) - 60, Math.floor(Date.now() / 1000) + 3600];
    for (const [next_due, known, says] of [[past, null, /runs it now\.$/u], [ahead, null, /runs it now, and then at its time\.$/u], [ahead, (ahead + 1) * 1000, /runs it now\.$/u], [past, (past - 1) * 1000, /runs it now, and then at its time\.$/u]]) {
        const { client, schedules } = surface([listed([scripted({ stopped: true }, { ...once, next_due })]), kept([]), heldHooks()]);
        client.known = known;
        client.open();
        await flush();
        assert.match(schedules.items()[0].detail, says);
    }
});
test('a schedule’s script is read back as approved, and every other answer says why not (WO-079)', async () => {
    const answer = outcome => ({ kind: 'answered', result: { result: 'schedule_script', outcome } });
    const { client, schedules } = surface([
        answer({ result: 'script', text: 'print(1)\n' }), answer({ result: 'not_found' }), answer({ result: 'changed' }), answer({ result: 'failed' }),
        { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, { kind: 'answered', result: { result: 'refused', reason: 'unavailable' } },
        { kind: 'answered', result: { result: 'paused' } }, { kind: 'unsent', detail: 'Hatchling isn’t connected.' },
    ]);
    assert.deepEqual(await schedules.readScript('sch-1'), { kind: 'script', text: 'print(1)\n' });
    assert.deepEqual(client.sent, [{ action: 'read_schedule_script', id: 'sch-1' }]);
    for (const says of [/was removed, or runs no script/u, /missing or was changed, so it doesn’t run/u, /couldn’t read the script/u, /Only you can read a script back/u, /couldn’t answer that/u, /something else/u, /isn’t connected/u]) {
        const { kind, why } = await schedules.readScript('sch-1');
        assert.equal(kind, 'none');
        assert.match(why, says);
    }
});
const runs = (running, stopped = []) => ({ kind: 'answered', result: { result: 'schedule_runs', running, stopped } });
const went = (schedule_id, run) => ({ schedule_id, run, since: 1790000000 });
test('which schedule works now is known while connected, by its run, and read again when asked (#1584)', async () => {
    const { client, schedules, changes } = surface([listed([summary('sch-1'), summary('sch-2')]), kept([]), heldHooks(), listed([]), kept([]), heldHooks()]);
    client.runs = [runs([went('sch-1', 'run-1')]), { kind: 'unsent', detail: 'gone' }, runs([])];
    assert.equal(schedules.running('sch-1'), undefined);
    client.open();
    await flush();
    await flush();
    assert.equal(client.runReads, 1);
    const now = schedules.running('sch-1');
    assert.equal(now.run, 'run-1');
    assert.match(now.since, /\d/u);
    assert.equal(schedules.running('sch-2'), undefined, 'the other one isn’t working');
    // No answer isn't taken for none.
    await schedules.readRuns();
    assert.equal(schedules.running('sch-1')?.run, 'run-1');
    const before = changes();
    await schedules.readRuns();
    assert.equal(schedules.running('sch-1'), undefined);
    assert.equal(changes(), before + 1, 'the page isn’t drawn anew');
});
test('what worked before the connection was lost isn’t said to work, until it’s read again (#1584)', async () => {
    const lists = [listed([summary('sch-1')]), kept([]), heldHooks()];
    const { client, schedules } = surface([...lists, ...lists]);
    client.runs = [runs([went('sch-1', 'run-1')]), { kind: 'unsent', detail: 'gone' }, runs([went('sch-1', 'run-2')])];
    client.open();
    await flush();
    assert.equal(schedules.running('sch-1').run, 'run-1');
    client.drop();
    assert.equal(schedules.running('sch-1'), undefined);
    client.open();
    await flush();
    assert.equal(schedules.running('sch-1'), undefined, 'an old run is shown as going on');
    await schedules.readRuns();
    assert.equal(schedules.running('sch-1').run, 'run-2');
});
test('an answer a later one overtook says nothing of which schedule works (#1584)', async () => {
    const { client, schedules } = surface([listed([summary('sch-1')]), kept([]), heldHooks()]);
    client.open();
    await flush();
    let late;
    client.runs = [new Promise(resolve => { late = resolve; }), runs([])];
    const first = schedules.readRuns();
    await schedules.readRuns();
    late(runs([went('sch-1', 'run-1')]));
    await first;
    assert.equal(schedules.running('sch-1'), undefined);
});
test('a schedule whose last run the owner stopped says so, and only that one (#1584)', async () => {
    const { client, schedules } = surface([listed([summary('sch-1'), summary('sch-2')]), kept([]), heldHooks()]);
    client.runs = [runs([], [{ schedule_id: 'sch-1', due: 1790000000 }])];
    client.open();
    await flush();
    await flush();
    const [one, two] = schedules.jobs();
    assert.match(one.lastRun, /\d.*: you stopped it$/u);
    assert.equal(two.lastRun, '');
});
test('a run that was stopped, or was over, isn’t shown as working when the list can’t be read after it (#1584)', async () => {
    const of = { schedule_id: 'sch-1', run: 'run-1' };
    for (const [result, left] of [['schedule_run_stopped', undefined], ['schedule_run_over', undefined], ['paused', 'run-1']]) {
        const { client, schedules } = surface([listed([summary('sch-1'), summary('sch-2')]), kept([]), heldHooks(), { kind: 'answered', result: { result, ...of } }]);
        client.runs = [runs([went('sch-1', 'run-1'), went('sch-2', 'run-2')]), { kind: 'unknown', detail: 'No answer came.' }];
        client.open();
        await flush();
        await flush();
        assert.equal(schedules.running('sch-1').run, 'run-1');
        await schedules.stopRun('sch-1', 'run-1');
        assert.equal(client.runReads, 2);
        assert.equal(schedules.running('sch-1')?.run, left, result);
        assert.equal(schedules.running('sch-2').run, 'run-2', 'the other goes on');
    }
});
const noted = (notes, next = null, unread = false) => ({ kind: 'answered', result: { result: 'schedule_notes', notes, next, unread } });
const wrote = (schedule_id, more = {}) => ({ schedule_id, text: `Done: page 1 of ${schedule_id}.`, at: 1790000000, cut: false, ...more });
test('where each run got to is read a page at a time once the lists are, and each card has its own', async () => {
    const { client, schedules, changes } = surface([listed([summary('sch-1'), summary('sch-2'), summary('sch-3')]), kept([]), heldHooks()]);
    client.notes = [noted([wrote('sch-1')], 'sch-1'), noted([wrote('sch-2', { text: '**Left** <b>page</b> 2', cut: true })])];
    client.open();
    await flush();
    await flush();
    assert.deepEqual(client.noteReads, [null, 'sch-1']);
    assert.equal(schedules.note('sch-1').text, 'Done: page 1 of sch-1.');
    assert.equal(schedules.note('sch-1').isCut, false);
    assert.match(schedules.note('sch-1').at, /\d/u);
    assert.deepEqual([schedules.note('sch-2').text, schedules.note('sch-2').isCut], ['**Left** <b>page</b> 2', true], 'it’s given as it was written');
    assert.equal(schedules.note('sch-3'), undefined);
    assert.equal(schedules.notesUnread(), false);
    const before = changes();
    client.notes = [{ kind: 'unknown', detail: 'No answer came.' }, { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, noted([])];
    for (const _ of ['no answer', 'refused']) {
        await schedules.readNotes();
        assert.equal(schedules.note('sch-1').text, 'Done: page 1 of sch-1.', 'no answer is taken for none');
    }
    assert.equal(changes(), before);
    await schedules.readNotes();
    assert.equal(schedules.note('sch-1'), undefined);
    assert.equal(changes(), before + 1);
});
test('when Hatchling can’t read where runs got to, none is shown, and that’s said', async () => {
    const { client, schedules } = surface([]);
    client.notes = [noted([wrote('sch-1')]), noted([], null, true), noted([wrote('sch-1')])];
    await schedules.readNotes();
    await schedules.readNotes();
    assert.deepEqual([schedules.note('sch-1'), schedules.notesUnread()], [undefined, true]);
    await schedules.readNotes();
    assert.deepEqual([schedules.note('sch-1').text, schedules.notesUnread()], ['Done: page 1 of sch-1.', false]);
});
test('what Hatchling let go of isn’t shown while it’s read anew, and an answer from before says nothing', async () => {
    const { client, schedules, changes } = surface([]);
    client.notes = [noted([wrote('sch-1')])];
    await schedules.readNotes();
    const before = changes();
    let late;
    client.notes = [new Promise(resolve => { late = resolve; }), noted([wrote('sch-2')])];
    const first = schedules.readNotes();
    const gone = schedules.notesGone();
    assert.equal(schedules.note('sch-1'), undefined, 'it’s shown meanwhile');
    assert.equal(changes(), before + 1);
    late(noted([wrote('sch-1')]));
    await Promise.all([first, gone]);
    assert.deepEqual([schedules.note('sch-1'), schedules.note('sch-2')?.text], [undefined, 'Done: page 1 of sch-2.']);
});
test('what was deleted and another model let go of where runs got to, and nothing else does', () => {
    const model = { result: 'model', model: {} }, said = { result: 'said', outcome: {} }, fresh = { result: 'new_conversation' };
    for (const [action, result, goes] of [
        [{ action: 'set_model', name: 'b' }, model, true],
        [{ action: 'switch_model_server', server: 'second' }, model, true],
        [{ action: 'set_model', name: 'b' }, { result: 'refused', reason: 'unavailable' }, false],
        [{ action: 'set_model_reasoning', reasoning: 'low' }, model, false],
        [{ action: 'manage_review', op: { op: 'tidy', item_id: 'a', forget: [0] } }, { result: 'review', outcome: { result: 'not_found' } }, false],
        [{ action: 'manage_memory', op: { op: 'list' } }, { result: 'memory', outcome: { result: 'off' } }, false],
        [{ action: 'manage_said', op: { op: 'forget_all' } }, said, true],
        [{ action: 'manage_said', op: { op: 'keep', on: false } }, said, true],
        [{ action: 'manage_said', op: { op: 'keep', on: true } }, said, false],
        [{ action: 'manage_said', op: { op: 'forget_all' } }, { result: 'refused', reason: 'unavailable' }, false],
        [{ action: 'new_conversation', forget: true }, fresh, true],
        [{ action: 'new_conversation', forget: false }, fresh, false],
    ])
        assert.equal(letsGoOfNotes(action, result), goes, JSON.stringify(action));
});
test('an answer a later one overtook says nothing of where a run got to', async () => {
    const { client, schedules } = surface([]);
    let late;
    client.notes = [new Promise(resolve => { late = resolve; }), noted([])];
    const first = schedules.readNotes();
    await schedules.readNotes();
    late(noted([wrote('sch-1')]));
    await first;
    assert.equal(schedules.note('sch-1'), undefined, 'a cleared one is back');
});
test('a clear names the schedule, and every answer is a sentence', async () => {
    const said = result => ({ kind: 'answered', result });
    const refused = reason => said({ result: 'refused', reason });
    const of = { schedule_id: 'sch-1' };
    for (const [answer, ok, message, reads] of [
        [said({ result: 'schedule_note_cleared', ...of }), true, /^Cleared\.$/u, 1],
        [said({ result: 'schedule_note_not_cleared', ...of }), false, /couldn’t clear the note/u, 1],
        [said({ result: 'paused' }), false, /isn’t confirmed/u, 1],
        [refused('not_granted'), false, /Only you can clear/u, 0],
        [refused('unavailable'), false, /still there/u, 0],
        [refused('bad_request'), false, /nothing was cleared/u, 0],
        [refused('not_connected'), false, /still there/u, 0],
        [{ kind: 'unknown', detail: 'No answer came.' }, false, /^No answer came\.$/u, 0],
    ]) {
        const { client, schedules } = surface([answer]);
        client.notes = [noted([wrote('sch-1'), wrote('sch-2')]), { kind: 'unknown', detail: 'No answer came.' }];
        await schedules.readNotes();
        const result = await schedules.clearNote('sch-1');
        assert.equal(result.ok, ok, String(message));
        assert.match(result.message, message);
        assert.deepEqual(client.sent, [{ action: 'clear_schedule_note', schedule_id: 'sch-1' }]);
        assert.equal(client.noteReads.length, 1 + reads, String(message));
        // Gone once Hatchling says so, though the list can’t be read after it.
        assert.equal(schedules.note('sch-1') === undefined, ok, String(message));
        assert.equal(schedules.note('sch-2').text, 'Done: page 1 of sch-2.');
    }
});
test('a stop names the schedule’s run, and every answer is a sentence (#1584)', async () => {
    const said = result => ({ kind: 'answered', result });
    const over = { schedule_id: 'sch-1', run: 'run-1' };
    const refused = reason => said({ result: 'refused', reason });
    for (const [answer, ok, message, reads] of [
        [said({ result: 'schedule_run_stopped', ...over }), true, /^Stopped\.$/u, 1],
        [said({ result: 'schedule_run_over', ...over }), true, /already over/u, 1],
        [said({ result: 'paused' }), false, /isn’t confirmed/u, 1],
        [refused('not_granted'), false, /Only you can stop/u, 0],
        [refused('unavailable'), false, /goes on/u, 0],
        [refused('bad_request'), false, /nothing was stopped/u, 0],
        [refused('not_connected'), false, /goes on/u, 0],
        [{ kind: 'unknown', detail: 'No answer came.' }, false, /^No answer came\.$/u, 0],
    ]) {
        const { client, schedules } = surface([answer]);
        const result = await schedules.stopRun('sch-1', 'run-1');
        assert.equal(result.ok, ok, String(message));
        assert.match(result.message, message);
        assert.deepEqual(client.sent, [{ action: 'stop_schedule_run', schedule_id: 'sch-1', run: 'run-1' }]);
        assert.equal(client.runReads, reads, String(message));
    }
});
