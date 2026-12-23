// What happened while the owner was away, from what the broker already says:
// each source, what is left out and why, what counts as new, and that every
// line leads to something there is.
import test from 'node:test';
import assert from 'node:assert/strict';
let stored = new Map();
globalThis.window = { localStorage: { getItem: key => stored.get(key) ?? null, setItem: (key, value) => { stored.set(key, value); } } };
const { LiveHappenings, MAX_KEPT } = await import('../../dist/app/adapters/live/happenings.js');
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
    const from = { files: { kind: 'read', files: [], folders: [] }, feed: { kind: 'read' }, posts: [], summaries: [], ...given };
    return { from, live: new LiveHappenings({ files: () => from.files, feed: () => from.feed, posts: () => from.posts, summaries: () => from.summaries }) };
}
const act = (event, more = {}) => ({ event, event_id: `${event}-1`, run_id: 'run-1', ts: at(12), ...more });
const summed = more => act('run_summary', { chat: false, model_calls_refused: 1, ...more });
test.beforeEach(() => { stored = new Map(); });
test('scheduled runs: by the schedule’s name, where its result went, and none that only started', () => {
    const { from, live } = stand({ summaries: [summary('a'), summary('b', 'ideas'), summary('c', 'signal'), summary('feed', 'feed'), summary('hidden', 'local', null)] });
    for (const [hour, id] of ['a', 'b', 'c', 'hidden', 'gone', 'feed'].entries())
        live.scheduled({ outcome: 'completed', schedule_id: id }, at(hour));
    live.scheduled({ outcome: 'fired', schedule_id: 'a' }, at(20));
    live.scheduled({ outcome: 'cancelled', schedule_id: 'a' }, at(21));
    // One that runs once is gone from the list as it ends: its name was known.
    from.summaries = [];
    assert.deepEqual(live.items().map(({ title, detail, kind, opens }) => [title, detail, kind, opens]), [
        ['Scheduled work ran', 'It isn’t in your list any more, so its name isn’t known.', 'ran', { page: 'chat', item: '' }],
        ['Scheduled work ran', 'Scheduled work (its task isn’t shown: you didn’t write it here)', 'ran', { page: 'chat', item: '' }],
        ['Scheduled work ran', 'Do c', 'ran', { page: 'schedule', item: '' }],
        ['Scheduled work ran', 'Do b', 'ran', { page: 'ideas', item: '' }],
        ['Scheduled work ran', 'Do a', 'ran', { page: 'chat', item: '' }],
    ], 'the post a feed run wrote is its own line');
    // One that failed left something with the schedules, the feed’s own too.
    live.scheduled({ outcome: 'failed', schedule_id: 'feed', detail: 'x' }, at(22));
    const [failed] = live.items();
    assert.deepEqual([failed.title, failed.detail, failed.kind, failed.at, failed.opens], ['Scheduled work didn’t finish', 'Do feed', 'unfinished', at(22), { page: 'schedule', item: '' }]);
});
test('work that runs again and again in a day is one line, with how often and the last time', () => {
    const { live } = stand({ summaries: [summary('a')] });
    for (const hour of [1, 2, 3])
        live.scheduled({ outcome: 'completed', schedule_id: 'a' }, at(hour));
    live.scheduled({ outcome: 'completed', schedule_id: 'a' }, at(2));
    live.scheduled({ outcome: 'failed', schedule_id: 'a', detail: '' }, at(4));
    live.scheduled({ outcome: 'completed', schedule_id: 'a' }, at(1, 11));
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
    live.chat(message({ chat_id: 'signal' }), at(1));
    assert.deepEqual(live.items(), []);
    live.chat(message(), at(1));
    assert.deepEqual(live.items(), [{ id: 'm1', at: at(1), kind: 'stopped', title: 'An answer stopped at a limit', detail: 'What you asked may not be finished.', opens: { page: 'chat', item: 'm1' } }]);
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
});
test('no more is kept than there is room for: the oldest go first', () => {
    const { live } = stand();
    for (let one = 0; one <= MAX_KEPT; one++)
        live.activity(act('run_interrupted', { event_id: `e${one}`, ts: new Date(Date.parse(at(1)) + one * 1000).toISOString() }));
    const ids = live.items().map(({ id }) => id);
    assert.deepEqual([ids.length, ids[0], ids.at(-1)], [MAX_KEPT, `e${MAX_KEPT}`, 'e1']);
});
test('new is what came after what this browser last showed, told as the page is opened', () => {
    const { from, live } = stand({ files: { kind: 'unread' } });
    live.activity(act('run_interrupted', { event_id: 'first', ts: at(1) }));
    const isNew = () => live.items().filter(item => live.isNew(item)).map(({ id }) => id);
    // On a first visit there's nothing to go by, so nothing is said to be new.
    live.opened();
    assert.deepEqual([isNew(), live.waiting()], [[], false]);
    // Not every list is in: one still to come may hold something older.
    live.shown();
    assert.equal(stored.has(KEY), false);
    from.files = { kind: 'read', files: [], folders: [] };
    live.shown();
    assert.equal(stored.get(KEY), String(Date.parse(at(1))));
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
    assert.equal(stored.get(KEY), String(Date.parse(at(2))));
    // Another load of the page goes by what the browser kept.
    again.live.activity(act('run_interrupted', { event_id: 'third', ts: at(3) }));
    assert.equal(again.live.waiting(), true);
});
test('shown with nothing on it, the first thing after is new', () => {
    const { live } = stand();
    live.shown();
    assert.equal(stored.get(KEY), '0');
    live.activity(act('run_interrupted'));
    assert.equal(live.waiting(), true);
});
test('a browser that keeps nothing, or keeps something else, has no time to go by', () => {
    for (const kept of ['soon', '-1', '1e9', '']) {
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
