// Changing a schedule over a stand-in broker (WO-076): one message, with the
// schedule as the form was given it and as the owner wants it, and what is
// said of each answer.
import test from 'node:test';
import assert from 'node:assert/strict';
import { whenSpec, whenText } from '../../dist/app/adapters/live/schedules.js';
import { ScheduleEdits } from '../../dist/app/adapters/live/schedule-edit.js';
const ZONE = 'Europe/Paris';
const send = channel => ({ grant: 'channel-send', channel });
const MODEL = { grant: 'egress', destination: 'localhost:11434' };
const cron = (expr, tz = ZONE) => ({ every: 'cron', expr, tz });
const WEEKDAYS = cron('0 8 * * 1-5');
const OLD = { id: 'sch-old', kind: 'task', when: WEEKDAYS, channel: 'local', grants: [send('local'), MODEL], next_due: 1790000000, task: 'Check the disks' };
const OTHER = { ...OLD, id: 'sch-other', task: 'Water the plants' };
const FORM = { task: 'Check the disks', when: 'weekdays 08:00', channel: 'local' };
const WAS = { when: WEEKDAYS, task: 'Check the disks', channel: 'local' };
/** The app with `list`, whose broker answers each change with the next of `outcomes`, and lists `then` once it's asked. */
function app({ list = [OLD, OTHER], held = [send('local'), MODEL], outcomes = [{ result: 'changed', owed: false }], then = list } = {}) {
    const it = { sent: [], reads: 0, list };
    const answers = [...outcomes];
    let serial = 0;
    it.edits = new ScheduleEdits({
        grants: () => held,
        request: (id, action) => {
            it.sent.push({ id, action });
            const outcome = answers.shift();
            return Promise.resolve(outcome.kind === undefined ? { kind: 'answered', result: { result: 'schedule_change', outcome } } : outcome);
        },
    }, { summaries: () => it.list, refresh: () => { it.reads++; it.list = then; return Promise.resolve(); } }, () => `r${++serial}`);
    return it;
}
/** Saves `change` over what the form was given. */
const save = (it, change) => it.edits.editing('sch-old').save({ ...FORM, ...change });
test('a timing is read back as the form writes it, and written the same again', () => {
    for (const text of ['every 1 minutes', 'every 20 minutes', 'daily 07:05', 'weekdays 08:00', 'weekly sun 23:05', 'weekly sat 00:00', 'cron 0 8 1 * *', 'cron 5 * * * *', 'cron 0 8 * * 1,3', 'once 2026-11-04 08:00'])
        assert.equal(whenText(whenSpec(text, ZONE)), text);
    assert.equal(whenText({ every: 'once', at: '2026-11-04T08:00:00', tz: ZONE }), 'once 2026-11-04 08:00', 'the form takes no seconds');
    assert.equal(whenText(cron('0 8 * *')), 'cron 0 8 * *', 'not five fields: as written');
});
test('the form is given the schedule as it is: its task, its timing in its own zone, and where its results may go', () => {
    const given = held => {
        const { save: saved, ...form } = app({ held }).edits.editing('sch-old');
        assert.equal(typeof saved, 'function');
        return form;
    };
    assert.deepEqual(given([send('local'), MODEL]), { kind: 'form', ...FORM, zone: ZONE, isScript: false, channels: [{ id: 'local', label: 'This chat' }] });
    assert.deepEqual(given([send('local'), send('signal'), send('feed'), send('ideas'), MODEL]).channels, [{ id: 'local', label: 'This chat' }, { id: 'signal', label: 'signal' }], 'a page is no place for another’s results');
});
test('one whose task isn’t told can’t be changed, a page’s own is changed on its page, and one that waits for the owner says so', () => {
    const { edits } = app({ list: [
            { ...OLD, id: 'hidden', task: null }, { ...OLD, id: 'older', task: undefined }, { ...OLD, id: 'daily', channel: 'feed' }, { ...OLD, id: 'post', channel: 'feed', when: { every: 'once', at: '2027-01-01T08:00', tz: ZONE } },
            { ...OLD, id: 'ideas', channel: 'ideas' }, { ...OLD, id: 'held', held: { due: 1, started: true } },
        ] });
    for (const id of ['hidden', 'older', 'post', 'ideas', 'nowhere'])
        assert.equal(edits.editing(id), undefined, id);
    assert.deepEqual(edits.editing('daily'), { kind: 'feed' });
    assert.deepEqual(edits.editing('held'), { kind: 'waits', why: 'A run of this waits for you. Run it again or mark it resolved, then change it.' });
});
test('a change is one message, with the schedule as it was and as it’s wanted, and the list is read again', async () => {
    const it = app({ held: [send('local'), send('signal')] });
    assert.deepEqual(await save(it, { task: 'Check them twice', when: 'daily 09:30', channel: 'signal' }), { ok: true, message: 'Changed.' });
    assert.deepEqual(it.sent, [{ id: 'r1', action: { action: 'change_schedule', id: 'sch-old', was: WAS, to: { when: cron('30 9 * * *'), task: 'Check them twice', channel: 'signal' } } }]);
    assert.equal(it.reads, 1);
});
test('a timing left alone is sent as it was, not as the form reads it', async () => {
    const when = { every: 'once', at: '2026-11-04T08:00:30', tz: 'Asia/Tokyo' };
    const it = app({ list: [{ ...OLD, when }] });
    await save(it, { when: 'once 2026-11-04 08:00', task: 'Check them twice' });
    assert.deepEqual(it.sent[0].action.to.when, when);
});
test('nothing changed sends nothing, and a timing the form can’t mean says so', async () => {
    const it = app();
    assert.deepEqual(await save(it, {}), { ok: true, message: 'You changed nothing, so it stays as it was.' });
    const said = await save(it, { when: 'cron 0 8' });
    assert.equal(said.ok, false);
    assert.match(said.message, /five fields/u);
    assert.deepEqual(it.sent, []);
});
test('a run that was due is said to happen with what was changed', async () => {
    assert.deepEqual(await save(app({ outcomes: [{ result: 'changed', owed: true }] }), { when: 'daily 09:30' }), { ok: true, message: 'Changed. A run of it was due, so that one happens now, with what you changed. The new times follow.' });
});
test('what isn’t changed says why, and that nothing was', async () => {
    for (const [outcome, says] of [
        [{ result: 'running' }, /^A run of it is going now\. What you typed stays here: save it again once that run has ended\. Nothing was changed\.$/u],
        [{ result: 'answer_waits' }, /answer isn’t delivered yet\. If Hatchling is paused, that waits until you resume\..*Nothing was changed\.$/u],
        [{ result: 'due_while_paused' }, /paused and a run of this is due, so its time can’t change until you resume\..*Nothing was changed\.$/u],
        [{ result: 'held' }, /^A run of this waits for you\..*Nothing was changed\.$/u],
        [{ result: 'not_found' }, /has run or was removed.*Nothing was changed\.$/u],
        [{ result: 'not_changeable' }, /can’t be changed here\. Nothing was changed\.$/u],
        [{ result: 'refused', reason: 'not-in-future' }, /^That time has passed.*Nothing was changed\.$/u],
        [{ result: 'refused', reason: 'unknown-timezone' }, /^Hatchling doesn’t know the time zone this schedule was made in, Europe\/Paris\. Nothing was changed\.$/u],
        [{ result: 'refused', reason: 'channel-not-granted' }, /^Hatchling may not post there\. Pick another place\. Nothing was changed\.$/u],
        [{ result: 'off' }, /no scheduler/u],
    ]) {
        const it = app({ outcomes: [outcome] });
        const said = await save(it, { when: 'daily 09:30' });
        assert.equal(said.ok, false, outcome.result);
        assert.match(said.message, says);
        assert.equal(it.reads, 1);
    }
});
test('after one that wasn’t changed, the form as it opened is known to be what it says', async () => {
    for (const outcome of [{ result: 'running' }, { kind: 'unsent', detail: 'Nothing was sent.' }]) {
        const it = app({ outcomes: [outcome] });
        const form = it.edits.editing('sch-old');
        await form.save({ ...FORM, when: 'daily 09:30' });
        assert.deepEqual(await form.save(FORM), { ok: true, message: 'You changed nothing, so it stays as it was.' });
        assert.equal(it.sent.length, 1);
    }
});
test('nothing is said to be changed when what may have changed it hadn’t', async () => {
    for (const outcome of [{ result: 'failed' }, { kind: 'unknown', detail: 'Lost.' }, { kind: 'answered', result: { result: 'accepted' } }]) {
        const it = app({ outcomes: [outcome, { result: 'changed', owed: false }] });
        const form = it.edits.editing('sch-old');
        await form.save({ ...FORM, when: 'daily 09:30' });
        assert.deepEqual(await form.save(FORM), { ok: true, message: 'You changed nothing, so it stays as it was.' });
        assert.equal(it.sent.length, 2, 'it’s asked, as it may have been');
    }
});
test('paused, a single run that was due isn’t told to wait for the resume that ends it', async () => {
    const said = await save(app({ list: [{ ...OLD, when: { every: 'once', at: '2026-11-04T08:00', tz: ZONE } }], outcomes: [{ result: 'due_while_paused' }] }), { when: 'daily 09:30' });
    assert.equal(said.ok, false);
    assert.match(said.message, /Give it a new date and time instead.*Nothing was changed\.$/u);
    assert.doesNotMatch(said.message, /resume/u);
});
test('one that may have been changed doesn’t say that nothing was, and may be saved again', async () => {
    for (const outcome of [{ result: 'failed' }, { kind: 'unknown', detail: 'The connection was lost.' }]) {
        const it = app({ outcomes: [outcome, { result: 'changed', owed: false }] });
        const form = it.edits.editing('sch-old');
        const first = await form.save({ ...FORM, when: 'daily 09:30' });
        assert.equal(first.ok, false);
        assert.match(first.message, /save it again/iu);
        assert.doesNotMatch(first.message, /Nothing was changed/u);
        assert.equal((await form.save({ ...FORM, when: 'daily 09:30' })).ok, true);
        assert.deepEqual(it.sent[1].action, it.sent[0].action, 'the same change: made once, however often it’s asked');
    }
});
test('after a change that may have been made, the form as it opened is asked for too', async () => {
    const it = app({ outcomes: [{ kind: 'unknown', detail: 'Lost.' }, { result: 'stale' }], then: [{ ...OLD, when: cron('30 9 * * *') }] });
    const form = it.edits.editing('sch-old');
    await form.save({ ...FORM, when: 'daily 09:30' });
    assert.match((await form.save(FORM)).message, /When: Every day at 09:30 \(Europe\/Paris\)\./u);
    assert.deepEqual(it.sent[1].action.to, WAS);
});
test('one not sent, refused, or answered with something else says that', async () => {
    for (const [reply, says] of [
        [{ kind: 'unsent', detail: 'Nothing was sent.' }, /^Nothing was sent\.$/u],
        [{ kind: 'answered', result: { result: 'refused', reason: 'not_granted' } }, /^This connection may not change schedules\.$/u],
        [{ kind: 'answered', result: { result: 'refused', reason: 'invalid' } }, /not confirmed/u],
        [{ kind: 'answered', result: { result: 'accepted' } }, /not confirmed/u],
    ]) {
        const it = app({ outcomes: [reply] });
        const said = await save(it, { when: 'daily 09:30' });
        assert.equal(said.ok, false);
        assert.match(said.message, says);
        assert.equal(it.reads, 0);
    }
});
test('one changed elsewhere since says what it says now, and a second save is made from that', async () => {
    const now = { ...OLD, task: 'x'.repeat(100), when: cron('0 7 * * *'), channel: 'signal' };
    const it = app({ outcomes: [{ result: 'stale' }, { result: 'changed', owed: false }], then: [now] });
    const form = it.edits.editing('sch-old');
    const said = await form.save({ ...FORM, when: 'daily 09:30' });
    assert.equal(said.ok, false);
    assert.equal(said.message, `This schedule was changed since you opened it. It says “${'x'.repeat(80)}…” now. When: Every day at 07:00 (Europe/Paris). Where its results go: signal. What you typed stays here: save it again to put it in place of that.`);
    assert.equal((await form.save({ ...FORM, when: 'daily 09:30' })).ok, true);
    assert.deepEqual(it.sent[1].action.was, { when: now.when, task: now.task, channel: 'signal' });
    assert.deepEqual(it.sent[1].action.to, it.sent[0].action.to);
    // Typed as it says now, there's nothing to change.
    const again = app({ outcomes: [{ result: 'stale' }], then: [{ ...now, task: 'Read the mail' }] });
    const other = again.edits.editing('sch-old');
    await other.save({ ...FORM, when: 'daily 09:30' });
    assert.deepEqual(await other.save({ task: 'Read the mail', when: 'daily 07:00', channel: 'signal' }), { ok: true, message: 'You changed nothing, so it stays as it was.' });
    assert.equal(again.sent.length, 1);
});
test('one changed elsewhere that is gone, or can’t be read, isn’t said to say anything', async () => {
    const gone = await save(app({ outcomes: [{ result: 'stale' }], then: [OTHER] }), { when: 'daily 09:30' });
    assert.match(gone.message, /has run or was removed/u);
    const unread = await save(app({ outcomes: [{ result: 'stale' }] }), { when: 'daily 09:30' });
    assert.equal(unread.ok, false);
    assert.match(unread.message, /couldn’t be read/u);
    assert.doesNotMatch(unread.message, /It says/u);
    // Either way what it says isn't known, so nothing changed since isn't said of it.
    for (const then of [[OTHER], [OLD]]) {
        const it = app({ outcomes: [{ result: 'stale' }, { result: 'stale' }], then });
        const form = it.edits.editing('sch-old');
        await form.save({ ...FORM, when: 'daily 09:30' });
        assert.equal((await form.save(FORM)).ok, false);
        assert.equal(it.sent.length, 2);
    }
});
test('a script posts in the chat it was approved for, so no other place is offered (WO-079)', () => {
    const script = { ...OLD, script: { path: '/workspace/rain.py', sha256: 'ab', bytes: 9, limit_secs: 120 } };
    const form = app({ list: [script], held: [send('local'), send('signal')] }).edits.editing('sch-old');
    assert.deepEqual(form.channels, [{ id: 'local', label: 'This chat' }]);
    assert.equal(form.isScript, true);
    assert.equal(app({}).edits.editing('sch-old').isScript, false);
});
test('a new time for a stopped script starts nothing, and it says so (WO-079)', async () => {
    const script = stopped => ({ ...OLD, script: { path: '/workspace/rain.py', sha256: 'ab', bytes: 9, limit_secs: 120, ...(stopped ? { stopped } : {}) } });
    for (const [stopped, says] of [[true, 'Changed. It’s still stopped, so it doesn’t run at that time yet: Run again starts it.'], [false, 'Changed.']]) {
        const form = app({ list: [script(stopped)] }).edits.editing('sch-old');
        assert.deepEqual(await form.save({ task: form.task, channel: form.channel, when: 'daily 09:30' }), { ok: true, message: says });
    }
});
