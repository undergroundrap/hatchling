// What happened while the owner was away, from what the broker already says:
// each source, what is left out and why, what counts as new, and that every
// line leads to something there is.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
let stored = new Map();
globalThis.window = { localStorage: { getItem: key => stored.get(key) ?? null, setItem: (key, value) => { stored.set(key, value); } } };
const { FILES_A_DAY, LiveHappenings, MAX_KEPT } = await import('../../dist/app/adapters/live/happenings.js');
const { LiveAdapter } = await import('../../dist/app/adapters/live/adapter.js');
const { SAMPLE_WELCOME } = await import('../../dist/app/adapters/live/fixtures.js');
const KEY = 'hatchling-notifications-shown';
/** Local noon and its hours, so that a day's lines are on one day wherever the test runs. */
const at = (hour, day = 10) => new Date(2026, 10, day, hour).toISOString();
const FILE = { id: 'f1', name: 'plan.pdf', bytes: 2048, keptAt: at(9) };
const FOLDER = { id: 'd1', name: 'site', files: 3, bytes: 4096, keptAt: at(8) };
const summary = (id, channel = 'local', task = `Do ${id}`) => ({ id, kind: 'task', when: { every: 'cron', expr: '0 8 * * *', tz: 'UTC' }, channel, grants: [], next_due: 1790000000, task });
/** Its sources, each empty but as `given`, with what this browser keeps. */
function stand(given = {}) {
    const from = { files: { kind: 'read', files: [], folders: [] }, feed: { kind: 'read' }, posts: [], summaries: [], named: 'read', fresh: undefined, hasKept: true, sides: [], ...given };
    const live = new LiveHappenings({ hasChat: chatId => from.sides.includes(chatId), files: () => from.files, feed: () => from.feed, posts: () => from.posts, summaries: () => from.summaries, named: () => from.named, fresh: () => from.fresh ?? { said: true, files: from.files.kind === 'read', feed: from.feed.kind === 'read' }, hasKept: () => from.hasKept });
    let seq = 0;
    return { from, live, ran: (outcome, schedule_id, when) => { live.scheduled({ outcome, schedule_id, detail: '' }, when, ++seq); } };
}
const act = (event, more = {}) => ({ event, event_id: `${event}-1`, run_id: 'run-1', ts: at(12), ...more });
const summed = more => act('run_summary', { chat: false, model_calls_refused: 1, ...more });
test.beforeEach(() => { stored = new Map(); });
/** What this browser keeps: a time for the events, the files and the posts, the hour of the tenth of November each. */
const time = hour => typeof hour === 'number' ? Date.parse(at(hour)) : hour === undefined ? null : Date.parse(hour);
const keeps = (said, files = said, feed = said) => JSON.stringify({ said: time(said), files: time(files), feed: time(feed) });
const kept = () => stored.get(KEY);
const newOnes = live => live.items().filter(item => live.isNew(item)).map(({ id }) => id);
test('scheduled runs: by the schedule’s name, where its result went, and none that only started', () => {
    const { from, live, ran } = stand({ summaries: [summary('a'), summary('b', 'ideas'), summary('c', 'signal'), summary('feed', 'feed'), summary('hidden', 'local', null)] });
    for (const [hour, id] of ['a', 'b', 'c', 'hidden', 'gone', 'feed'].entries())
        ran('completed', id, at(hour));
    ran('fired', 'a', at(20));
    ran('cancelled', 'a', at(21));
    // One that runs once is gone from the list as it ends: its name was known.
    from.summaries = [];
    assert.deepEqual(live.items().map(({ title, detail, kind, opens }) => [title, detail, kind, opens]), [
        ['Scheduled work ran', 'It isn’t in your list any more, so its name isn’t known.', 'ran', { page: 'schedule', item: '' }],
        ['Scheduled work ran', 'Scheduled work (its task isn’t shown: you didn’t write it here)', 'ran', { page: 'chat', item: '' }],
        ['Scheduled work ran', 'Do c', 'ran', { page: 'schedule', item: '' }],
        ['Scheduled work ran', 'Do b', 'ran', { page: 'ideas', item: '' }],
        ['Scheduled work ran', 'Do a', 'ran', { page: 'chat', item: '' }],
    ], 'the post a feed run wrote is its own line');
    // One that failed left something with the schedules, the feed’s own too.
    ran('failed', 'feed', at(22));
    const [failed] = live.items();
    assert.deepEqual([failed.title, failed.detail, failed.kind, failed.at, failed.opens], ['Scheduled work didn’t finish', 'Do feed', 'unfinished', at(22), { page: 'schedule', item: '' }]);
});
test('a script’s run says how it went, not that work ran, and leads to the chat only when there’s something new there (WO-079)', () => {
    const script = { path: '/workspace/rain.py', sha256: 'ab', bytes: 9, limit_secs: 120 };
    const { from, live, ran } = stand({ summaries: [{ ...summary('s', 'local', 'Rain check'), script }, summary('a')] });
    let seq = 0;
    const went = (hour, end, printed = 0, more = {}) => { live.activity(act('script_ran', { event_id: `s-${++seq}`, ts: at(hour), schedule_id: 's', sha256: 'ab', ran: { at: 1790000000, end, ran_ms: 5, printed }, ...more })); };
    went(1, { how: 'done' }, 40);
    ran('completed', 's', at(1));
    const [first, ...others] = live.items();
    assert.deepEqual([others.length, first.title, first.detail, first.kind, first.opens], [0, 'A script ran', 'Rain check · Ran and printed 40 bytes', 'ran', { page: 'chat', item: '' }]);
    // One that printed nothing and ended well said nothing in the chat.
    went(2, { how: 'done' });
    went(3, { how: 'exited', code: 2 });
    went(4, { how: 'lost' });
    went(5, { how: 'busy' });
    went(6, { how: 'not-started' });
    ran('completed', 's', at(6));
    assert.deepEqual(live.items().map(({ title, detail, kind, opens }) => [title, detail, kind, opens.page]), [
        ['A script didn’t run, 2 times', 'Rain check · Didn’t start, so it did nothing', 'unfinished', 'chat'],
        ['A script failed, 2 times', 'Rain check · Cut short: the agent’s computer stopped', 'unfinished', 'chat'],
        ['A script ran, 2 times', 'Rain check · Ran and printed nothing', 'ran', 'schedule'],
    ]);
    // A replay counts nothing twice, and what a pause ended is still told by the broker's own notice.
    seq = 0;
    went(1, { how: 'done' }, 40);
    ran('failed', 's', at(7));
    assert.deepEqual(live.items().map(({ title }) => title), ['Scheduled work didn’t finish', 'A script didn’t run, 2 times', 'A script failed, 2 times', 'A script ran, 2 times']);
    // Gone from the list, as one that ran once is, it's still a script's.
    from.summaries = [];
    went(8, { how: 'done' }, 3, { schedule_id: 'once' });
    ran('completed', 'once', at(8));
    const [once] = live.items();
    assert.deepEqual([once.title, once.detail], ['A script ran', 'It isn’t in your list any more, so its name isn’t known. · Ran and printed 3 bytes']);
    ran('completed', 'a', at(9));
    assert.equal(live.items()[0].title, 'Scheduled work ran');
});
test('a run whose schedule isn’t known says why, and never leads to the chat, as it may be the Feed’s', () => {
    const { from, live, ran } = stand();
    ran('completed', 'gone', at(1));
    for (const [named, says] of [['unread', 'Hatchling hasn’t read its name yet.'], ['failed', 'Hatchling couldn’t read its name.'], ['off', 'Scheduled work is off, so its name isn’t known.'], ['read', 'It isn’t in your list any more, so its name isn’t known.']]) {
        from.named = named;
        const [line] = live.items();
        assert.deepEqual([line.detail, line.opens], [says, { page: 'schedule', item: '' }], named);
    }
    // Listed as it starts, it's known once it ends.
    from.summaries = [summary('once', 'feed')];
    ran('fired', 'once', at(2));
    from.summaries = [];
    ran('completed', 'once', at(3));
    assert.equal(live.items().length, 1, 'the post it wrote is its own line');
});
test('a run turned away again says so, and work that starts on an event isn’t called one that left the list (#1444)', () => {
    const source = readFileSync('../crates/hatchling-broker/src/app_stream.rs', 'utf8');
    const [, again] = /const FAILED_AGAIN: &str = "([^"]+)";/u.exec(source);
    const { live, ran } = stand({ summaries: [summary('a')] });
    const details = () => live.items().map(({ title, detail, opens }) => [title, detail, opens.page]);
    ran('failed', 'a', at(1));
    assert.deepEqual(details(), [['Scheduled work didn’t finish', 'Do a', 'schedule']]);
    live.scheduled({ outcome: 'failed', schedule_id: 'a', detail: again }, at(2), 50);
    assert.deepEqual(details(), [['Scheduled work didn’t finish, 2 times', 'Do a · Its calls to the model were turned away again', 'schedule']]);
    // The last one's words are the line's.
    ran('failed', 'a', at(3));
    assert.deepEqual(details(), [['Scheduled work didn’t finish, 3 times', 'Do a', 'schedule']]);
    live.scheduled({ outcome: 'failed', schedule_id: 'hk-1', detail: again }, at(4), 51);
    ran('completed', 'hk-1', at(5));
    const hook = 'Work that starts on an event (its task isn’t shown: you didn’t write it here)';
    assert.deepEqual(details().slice(0, 2), [['Scheduled work ran', hook, 'schedule'], ['Scheduled work didn’t finish', `${hook} · Its calls to the model were turned away again`, 'schedule']]);
});
test('work that runs again and again in a day is one line, with how often and the last time', () => {
    const { live, ran } = stand({ summaries: [summary('a')] });
    for (const hour of [1, 3, 3])
        ran('completed', 'a', at(hour));
    // The same event again is the same run, however late it says it was.
    live.scheduled({ outcome: 'completed', schedule_id: 'a' }, at(9), 3);
    ran('failed', 'a', at(4));
    ran('completed', 'a', at(1, 11));
    assert.deepEqual(live.items().map(({ title, at: when }) => [title, when]), [['Scheduled work ran', at(1, 11)], ['Scheduled work didn’t finish', at(4)], ['Scheduled work ran, 3 times', at(3)]]);
    assert.equal(new Set(live.items().map(({ id }) => id)).size, 3);
});
test('the activity log: an answer cut short, files that didn’t come, and background work held back by a limit', () => {
    const { live } = stand();
    live.activity(act('run_interrupted', { lost: 1 }));
    live.activity(act('run_interrupted', { lost: 1 }));
    for (const [hour, ended] of ['withheld', 'unchecked', 'refused', 'offered'].entries())
        live.activity(act('file_out', { event_id: ended, ended, bytes: 1, ts: at(hour) }));
    live.activity(summed({ event_id: 'chat', chat: true }));
    live.activity(summed({ event_id: 'fine', model_calls_refused: 0 }));
    assert.deepEqual(live.items().map(({ title, detail, opens }) => [title, detail, opens.item]), [
        ['An answer was cut short', 'Hatchling stopped before it was done. Nothing was run again.', 'run_interrupted-1:stopped'],
        ['A file didn’t reach you', 'Hatchling didn’t give it, and told the agent why.', 'run-1:given'],
        ['A file didn’t reach you', 'Hatchling couldn’t check it for secrets, so it wasn’t given to you.', 'run-1:given'],
        ['A file didn’t reach you', 'It held a secret Hatchling keeps, so it wasn’t given to you.', 'run-1:given'],
    ]);
    // Told apart by their own ids: after a restart the log comes again, with new numbers and the same times.
    live.activity(act('file_out', { event_id: 'refused', ended: 'refused', bytes: 1, ts: at(2) }));
    assert.equal(live.items()[1].title, 'A file didn’t reach you');
    live.activity(act('file_out', { event_id: 'refused-0', run_id: 'run-0', ended: 'refused', bytes: 1, ts: at(1) }));
    const [, both] = live.items();
    assert.deepEqual([both.title, both.detail, both.at, both.opens.item], ['2 files didn’t reach you', 'Hatchling didn’t give them, and told the agent why.', at(2), 'run-1:given'], 'the last is the one it leads to');
    live.activity(summed({ event_id: 'held-1', ts: at(13) }));
    assert.equal(live.items()[0].detail, 'Hatchling held back calls to the model: a limit was reached, or couldn’t be read.');
    live.activity(summed({ event_id: 'held-2', ts: at(14) }));
    assert.deepEqual([live.items()[0].detail, live.items()[0].opens], ['Hatchling held back calls to the model in 2 runs: a limit was reached, or couldn’t be read.', { page: 'activity', item: 'held-2' }]);
});
test('an answer that stopped at a limit is a line that leads to it; any other answer is none', () => {
    const { live } = stand();
    const message = more => ({ chat_id: 'local', message_id: 'm1', author: 'agent', text: 'Half of it.', out_of_steps: true, ...more });
    live.chat(message({ out_of_steps: false }), at(1));
    live.chat(message({ out_of_steps: undefined }), at(1));
    assert.deepEqual(live.items(), []);
    live.chat(message(), at(1));
    assert.deepEqual(live.items(), [{ id: 'm1', at: at(1), kind: 'stopped', title: 'An answer stopped at a limit', detail: 'What you asked may not be finished.', opens: { page: 'chat', item: 'm1' } }]);
});
test('one in a side chat leads to that chat, and goes with it', () => {
    const { from, live } = stand({ sides: ['chat-a'] });
    live.opened();
    live.shown();
    const message = { chat_id: 'chat-a', message_id: 'm1', author: 'agent', text: 'Half of it.', out_of_steps: true };
    live.chat(message, at(1));
    assert.deepEqual(live.items().map(({ id, opens }) => [id, opens]), [['m1', { page: 'chat', item: 'm1', chat: 'chat-a' }]]);
    assert.equal(live.waiting(), true);
    from.sides = [];
    assert.deepEqual(live.items(), []);
    assert.equal(live.waiting(), false, 'nothing new is left of a chat that was deleted');
});
test('files, folders and posts come from their lists, the newest first, and one with no time isn’t placed', () => {
    const { from, live } = stand({ files: { kind: 'read', files: [FILE, { ...FILE, id: 'f2', keptAt: 'soon' }], folders: [FOLDER] }, posts: [{ post_id: 'p1', text: 'A title\n\nAnd more.', written_at: at(10) }] });
    assert.deepEqual(live.items().map(({ id, title, detail, opens }) => [id, title, detail, opens.page, opens.item]), [
        ['post:p1', 'A new post in your feed', 'A title', 'feed', 'p1'],
        ['given:f1', 'The agent gave you a file', 'plan.pdf · 2 KB', 'library', 'f1'],
        ['given:d1', 'The agent gave you a folder', 'site · 3 files, 4 KB', 'library', 'd1'],
    ]);
    assert.deepEqual([live.missing(), live.read()], [[], true]);
    [from.files, from.feed] = [{ kind: 'unread' }, { kind: 'read' }];
    assert.deepEqual([live.missing(), live.read()], [[], false]);
    [from.files, from.feed] = [{ kind: 'read', files: [], folders: [] }, { kind: 'unread' }];
    assert.equal(live.read(), false);
    [from.files, from.feed] = [{ kind: 'failed', detail: 'x' }, { kind: 'failed', detail: 'x' }];
    assert.deepEqual([live.missing(), live.read()], [['the files the agent gave you', 'your feed'], true]);
    from.named = 'failed';
    assert.deepEqual([live.missing().at(-1), live.read()], ['your schedules', true]);
    from.named = 'unread';
    assert.equal(live.read(), false);
});
test('after a reconnect no list is read until it’s read again; one that can’t be still says what it said', () => {
    const { from, live } = stand({ files: { kind: 'read', files: [FILE], folders: [] } });
    for (const fresh of [{ said: true, files: false, feed: true }, { said: true, files: true, feed: false }, { said: false, files: true, feed: true }]) {
        from.fresh = fresh;
        assert.equal(live.read(), false, JSON.stringify(fresh));
    }
    assert.equal(live.items().length, 1);
    from.fresh = { said: true, files: false, feed: true };
    // The list as it last was, with word that it couldn't be read since.
    from.files = { kind: 'read', files: [FILE], folders: [], unread: 'It said no.' };
    assert.deepEqual([live.read(), live.missing(), live.items().map(({ id }) => id)], [true, ['the files the agent gave you'], ['given:f1']]);
    // Never read at all.
    from.files = { kind: 'failed', detail: 'x' };
    assert.deepEqual([live.read(), live.missing(), live.items()], [true, ['the files the agent gave you'], []]);
});
test('a day with many files is one line, so the agent can’t push an answer cut short out of sight', () => {
    const files = Array.from({ length: 60 }, (_, one) => ({ id: `f${one}`, name: `file-${one}.txt`, bytes: 1, keptAt: new Date(Date.parse(at(9)) + one * 1000).toISOString() }));
    const { from, live } = stand({ files: { kind: 'read', files, folders: [] } });
    live.activity(act('run_interrupted', { event_id: 'cut', ts: at(8) }));
    for (let one = 0; one < MAX_KEPT + 50; one++)
        live.activity(act('file_out', { event_id: `lost-${one}`, ended: 'refused', bytes: 1, ts: at(10) }));
    assert.deepEqual(live.items().map(({ id, title }) => [id.split(':')[0], title]), [['not-given', '250 files didn’t reach you'], ['given', 'The agent gave you 60 files'], ['cut', 'An answer was cut short']]);
    const [, given] = live.items();
    assert.deepEqual([given.detail, given.at, given.opens], ['file-59.txt, file-58.txt, file-57.txt and 57 more', files[59].keptAt, { page: 'library', item: '' }]);
    from.files = { kind: 'read', files: files.slice(0, FILES_A_DAY), folders: [{ ...FOLDER, keptAt: at(1, 11) }] };
    assert.equal(live.items().filter(({ kind }) => kind === 'file').length, FILES_A_DAY + 1, 'a few are a line each');
    from.files = { kind: 'read', files: files.slice(0, FILES_A_DAY), folders: [FOLDER] };
    assert.equal(live.items().find(({ kind }) => kind === 'file').title, 'The agent gave you 4 files and folders');
});
test('no more is kept than there is room for: the oldest go first', () => {
    const { live } = stand();
    for (let one = 0; one <= MAX_KEPT; one++)
        live.activity(act('run_interrupted', { event_id: `e${one}`, ts: new Date(Date.parse(at(1)) + one * 1000).toISOString() }));
    const ids = live.items().map(({ id }) => id);
    assert.deepEqual([ids.length, ids[0], ids.at(-1)], [MAX_KEPT, `e${MAX_KEPT}`, 'e1']);
    // One that comes again is the last to go, not the first.
    live.activity(act('run_interrupted', { event_id: 'e1', ts: at(9) }));
    live.activity(act('run_interrupted', { event_id: 'last', ts: at(10) }));
    assert.deepEqual([live.items()[1].id, live.items().at(-1).id], ['e1', 'e3']);
});
test('new is what came after what this browser last showed, told as the page is opened', () => {
    const { from, live } = stand({ files: { kind: 'unread' } });
    live.activity(act('run_interrupted', { event_id: 'first', ts: at(1) }));
    const isNew = () => newOnes(live);
    // On a first visit there's nothing to go by, so nothing is said to be new.
    live.opened();
    assert.deepEqual([isNew(), live.waiting()], [[], false]);
    // Not everything was answered for: something older may come yet.
    live.shown();
    assert.equal(kept(), JSON.stringify({ said: null, files: null, feed: 0 }));
    from.files = { kind: 'read', files: [], folders: [] };
    live.shown();
    assert.equal(kept(), JSON.stringify({ said: Date.parse(at(1)), files: 0, feed: 0 }));
    live.activity(act('run_interrupted', { event_id: 'second', ts: at(2) }));
    assert.deepEqual([isNew(), live.waiting()], [[], true], 'the page was opened before there was a time to go by');
    live.opened();
    assert.deepEqual(isNew(), ['second']);
    live.shown();
    assert.deepEqual([isNew(), live.waiting()], [['second'], false], 'it stays marked while the page is open');
    live.opened();
    assert.deepEqual(isNew(), []);
    // What was removed since doesn't take the time back.
    const again = stand();
    again.live.shown();
    assert.equal(kept(), JSON.stringify({ said: Date.parse(at(2)), files: 0, feed: 0 }));
    // Another load of the page goes by what the browser kept.
    again.live.activity(act('run_interrupted', { event_id: 'third', ts: at(3) }));
    assert.equal(again.live.waiting(), true);
});
test('what was kept and is still to come isn’t new to who was never here, though it isn’t waited for any more', () => {
    const { from, live } = stand({ hasKept: false });
    live.activity(act('run_interrupted', { event_id: 'first', ts: at(1) }));
    live.shown();
    assert.deepEqual([live.read(), kept()], [true, JSON.stringify({ said: null, files: 0, feed: 0 })]);
    live.activity(act('run_interrupted', { event_id: 'late', ts: at(2) }));
    from.hasKept = true;
    live.opened();
    assert.deepEqual([newOnes(live), live.waiting()], [[], false]);
    live.shown();
    assert.equal(kept(), JSON.stringify({ said: Date.parse(at(2)), files: 0, feed: 0 }));
    // Who was here before has seen what's here: what comes after it is new to them, late or not.
    from.hasKept = false;
    live.activity(act('run_interrupted', { event_id: 'third', ts: at(3) }));
    live.shown();
    assert.equal(kept(), JSON.stringify({ said: Date.parse(at(3)), files: 0, feed: 0 }));
});
test('a list that always fails holds back what it would have, and nothing else', () => {
    for (const [name, failed, source] of [['feed', { feed: { kind: 'failed', detail: 'x' } }, 'feed'], ['files', { files: { kind: 'failed', detail: 'x' } }, 'files'], ['schedules', { named: 'failed' }, null]]) {
        stored.set(KEY, keeps(1));
        const { from, live } = stand(failed);
        live.activity(act('run_interrupted', { event_id: 'seen', ts: at(12) }));
        live.opened();
        assert.deepEqual([newOnes(live), live.waiting()], [['seen'], true], name);
        live.shown();
        assert.equal(live.waiting(), false, name);
        live.opened();
        assert.deepEqual(newOnes(live), [], `${name}: they looked, and nothing came since`);
        // What it says once it can be read wasn't shown, though it's older than what was.
        [from.feed, from.files] = [{ kind: 'read' }, { kind: 'read', files: [{ ...FILE, keptAt: at(5) }], folders: [] }];
        from.posts = [{ post_id: 'p1', text: 'A title', written_at: at(6) }];
        live.shown();
        live.opened();
        assert.deepEqual(newOnes(live), [], 'nor on a page that was up as they came');
        stored.set(KEY, JSON.stringify({ said: Date.parse(at(12)), files: Date.parse(at(source === 'files' ? 1 : 12)), feed: Date.parse(at(source === 'feed' ? 1 : 12)) }));
        const next = stand({ files: from.files, posts: from.posts });
        next.live.opened();
        assert.deepEqual(newOnes(next.live), { feed: ['post:p1'], files: ['given:f1'] }[source] ?? [], name);
    }
});
test('a time ahead of this device’s clock hides nothing that comes after it, kept or said', (t) => {
    const now = Date.parse(at(12));
    t.mock.timers.enable({ apis: ['Date'], now });
    const pass = hour => t.mock.timers.setTime(Date.parse(at(hour)));
    // A line dated next year: it's new as it comes, and seen once it was shown.
    const { live } = stand();
    live.shown();
    live.activity(act('run_interrupted', { event_id: 'ahead', ts: at(12, 300) }));
    assert.equal(live.waiting(), true);
    live.opened();
    assert.deepEqual(newOnes(live), ['ahead']);
    live.shown();
    live.opened();
    assert.deepEqual([newOnes(live), live.waiting(), JSON.parse(kept()).said], [[], false, now]);
    pass(13);
    assert.equal(live.waiting(), false, 'it isn’t new again as time goes on');
    live.activity(act('run_interrupted', { event_id: 'after', ts: at(13) }));
    assert.deepEqual([live.waiting(), newOnes(live)], [true, ['after']]);
    // What an earlier version kept, one time for them all, and later than now: it's now, and stays that.
    stored.set(KEY, String(Date.parse(at(12, 300))));
    stand();
    assert.equal(kept(), keeps(13));
    pass(15);
    const next = stand();
    next.live.activity(act('run_interrupted', { event_id: 'between', ts: at(14) }));
    next.live.opened();
    assert.deepEqual(newOnes(next.live), ['between']);
});
test('two tabs: the later time stands, whichever wrote last, and each hears of the other’s', () => {
    stored.set(KEY, keeps(1));
    const { live } = stand();
    live.activity(act('run_interrupted', { event_id: 'second', ts: at(2) }));
    assert.equal(live.waiting(), true);
    assert.equal(live.shownElsewhere(), false, 'nothing newer was kept');
    // The other tab showed something newer than this one has.
    stored.set(KEY, keeps(5));
    live.shown();
    assert.equal(kept(), keeps(5), 'it isn’t taken back');
    live.activity(act('run_interrupted', { event_id: 'sixth', ts: at(6) }));
    assert.equal(live.waiting(), true);
    stored.set(KEY, keeps(6, 5));
    assert.deepEqual([live.shownElsewhere(), live.waiting(), live.shownElsewhere()], [true, false, false]);
    // Opened here, what another tab showed isn't new.
    stored.set(KEY, keeps(8));
    live.activity(act('run_interrupted', { event_id: 'seventh', ts: at(7) }));
    live.opened();
    assert.equal(live.items().some(item => live.isNew(item)), false);
    stored.delete(KEY);
    assert.equal(live.shownElsewhere(), false);
});
test('whether something came is told from each kind’s newest, and not from a Feed run that has no line', () => {
    const { from, live, ran } = stand({ summaries: [summary('feed', 'feed'), summary('a')] });
    live.shown();
    ran('completed', 'feed', at(1));
    assert.equal(live.waiting(), false, 'its post is its line');
    for (const [hour, comes] of [
        () => ran('completed', 'a', at(2)), () => ran('failed', 'feed', at(3)),
        () => live.activity(act('file_out', { event_id: 'x', ended: 'refused', bytes: 1, ts: at(4) })), () => live.activity(summed({ event_id: 'y', ts: at(5) })), () => live.activity(act('run_interrupted', { ts: at(6) })),
        () => { from.files = { kind: 'read', files: [{ ...FILE, keptAt: at(7) }, { ...FILE, id: 'f2', keptAt: 'soon' }], folders: [] }; }, () => { from.files = { ...from.files, folders: [{ ...FOLDER, keptAt: at(8) }] }; },
        () => { from.posts = [{ post_id: 'p1', text: 'A title', written_at: at(9) }]; },
    ].entries()) {
        comes();
        assert.equal(live.waiting(), true, `the one of ${hour + 2}:00`);
        live.shown();
        assert.deepEqual([live.waiting(), Math.max(...Object.values(JSON.parse(kept())))], [false, Date.parse(at(hour + 2))]);
    }
});
test('shown with nothing on it, the first thing after is new', () => {
    const { live } = stand();
    live.shown();
    assert.equal(kept(), JSON.stringify({ said: 0, files: 0, feed: 0 }));
    live.activity(act('run_interrupted'));
    assert.equal(live.waiting(), true);
});
test('a browser that keeps nothing, or keeps something else, has no time to go by', () => {
    for (const kept of ['soon', '-1', 'null', '"1"', '[]', '{"said":"1","files":-1}', '']) {
        stored.set(KEY, kept);
        const { live } = stand();
        live.activity(act('run_interrupted'));
        assert.deepEqual([live.waiting(), live.isNew(live.items()[0])], [false, false], kept);
    }
    const kept = globalThis.window.localStorage;
    globalThis.window.localStorage = { getItem() { throw new Error('off'); }, setItem() { throw new Error('off'); } };
    const { live } = stand();
    live.shown();
    live.activity(act('run_interrupted'));
    assert.equal(live.waiting(), true, 'it goes by this visit’s until the page is loaded again');
    globalThis.window.localStorage = kept;
});
test('connected, every line that leads to Activity names a record that’s there', async () => {
    let handlers;
    const adapter = new LiveAdapter({ connect: given => { handlers = given; }, send() { }, close() { }, wait: () => () => undefined }, 'test-ui');
    handlers.opened();
    const deliver = frame => handlers.received(JSON.stringify(frame));
    deliver(SAMPLE_WELCOME);
    let seq = 0;
    const event = body => deliver({ type: 'event', seq: ++seq, ts: at(12), body });
    const activity = (state, more) => event({ kind: 'activity', state, event: { event_id: `e${seq}`, run_id: `r${seq}`, ts: at(12), ...more } });
    activity('interrupted', { event: 'run_interrupted', lost: 0 });
    activity('failed', { event: 'file_out', ended: 'refused', bytes: 1 });
    activity('success', { event: 'run_summary', cell_id: 'c1', chat: false, tools: [], model_calls: 1, model_calls_refused: 2, peak_input_tokens: 1, output_tokens: 1 });
    event({ kind: 'chat_message', chat_id: 'local', message_id: 'm1', author: 'agent', text: 'Half.', out_of_steps: true });
    event({ kind: 'schedule', outcome: 'completed', schedule_id: 's1' });
    const { threads, messages, notifications } = adapter.getSnapshot();
    const items = adapter.happenings.items();
    assert.equal(items.length, 5);
    const leads = items.filter(({ opens }) => opens.page === 'activity').map(({ opens }) => opens.item);
    assert.equal(leads.length, 3);
    for (const id of leads)
        assert.ok(threads.some(thread => thread.id === id), id);
    assert.ok(messages.some(({ id }) => id === 'm1'));
    assert.deepEqual(notifications, [], 'the demo’s own list stays empty');
    assert.equal(adapter.happenings.read(), false, 'no list was answered yet');
    adapter.dispose();
});
